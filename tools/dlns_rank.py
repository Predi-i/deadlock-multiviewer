"""Offline multi-objective POV search. All times are 4 Hz display samples."""

import argparse
import json
from pathlib import Path

import numpy as np
import pandas as pd
from dlns_compare import contest, pressure, propose
from dlns_geometry import visible
from dlns_operator import close_view, transitions
from dlns_plan import (
    LAST,
    choose,
    count,
    delayed,
    event_windows,
    replace_mask,
    score_shots,
    stakes,
)
from scipy.stats import qmc
from threadpoolctl import threadpool_limits

DELAY = 4
HOLD = 24
REST = 32
WAIT = 28
FEATURES = (
    "setup",
    "finish",
    "brawl",
    "burst",
    "escape",
    "reversal",
    "witness",
    "contact",
    "duration",
    "objective",
    "quiet",
)
COSTS = ("cut", "recent", "busy", "protect")
BOUNDS = np.array(
    [
        (3, 10),
        (2, 10),
        (0, 5),
        (0, 6),
        (0, 8),
        (0, 3),
        (0, 3),
        (0, 5),
        (0, 3),
        (0, 3),
        (0, 2),
        (4, 10),
        (0, 3),
        (0, 3),
        (0, 5),
    ],
    float,
)


def candidates(power):
    draws = qmc.Sobol(len(BOUNDS), seed=68067).random_base2(power)
    return np.round(qmc.scale(draws, *BOUNDS.T), 2).astype("f")


def run_length(mask):
    """Samples until the first inactive sample, exclusive."""
    i = np.arange(len(mask))[:, None]
    return np.minimum.accumulate(np.where(mask, len(mask), i)[::-1], axis=0)[::-1] - i


def block(x, start, stop):
    pref = np.concatenate(
        [np.zeros_like(x[:1], dtype=float), x.cumsum(axis=0, dtype=float)]
    )
    ix = np.arange(x.shape[1])
    return pref[stop, ix] - pref[start[:, None], ix]


def pressure_cases(hits, tick, active, data):
    # Independent evaluation target. Peak actual damaging exchange per recipient,
    # no known death of either endpoint within six seconds. Exclude short pokes.
    damage = pressure(hits, tick, 96)
    events = []
    for b in range(12):
        rows = hits[hits[:, 2] == b]
        if not len(rows):
            continue
        incoming = damage[:, :, b].sum(1)
        ix = np.clip(rows[:, 0].searchsorted(tick, "right") - 1, 0, len(rows) - 1)
        mx = rows[ix, 4]
        frac = incoming / np.maximum(mx, 1)
        used = []
        for i in np.argsort(-frac, kind="stable"):
            if frac[i] < 0.25:
                break
            if (
                i < 24
                or i + 24 >= len(tick)
                or incoming[i] < 300
                or any(abs(i - k) < 40 for k in used)
            ):
                continue
            a = damage[i, :, b].argmax()
            if not active[i - 24 : i + 25, [a, b]].all():
                continue
            if (rows[:, 0] > tick[i] - 96).astype(int).dot(
                rows[:, 0] <= tick[i] + 96
            ) < 2:
                continue
            low = data[i - 6 : i + 7, b, 6].min() <= 0.2 * mx[i]
            events.append((i, a, b, low))
            used.append(i)
    return sorted(events)


def features(
    tick, data, hits, active, framed, pos, obj, d, direct, times, pair, last, final
):
    n = len(tick)
    t = np.arange(n - DELAY - HOLD + 1)
    j = t + DELAY
    span = np.minimum(HOLD, run_length(active)[j])
    stop = j[:, None] + span
    ok = active[t] & (span >= 4)
    f = np.zeros((len(t), 12, len(FEATURES)), dtype="f")
    # The message's own maximum HP travels with the hit. Damage uses integer
    # aggregation to avoid leaving tiny positive residues in empty intervals.
    relative = hits.copy()
    relative[:, 3] = np.maximum(
        1, np.rint(hits[:, 3] * 10000 / np.maximum(1, hits[:, 4]))
    )
    dmg = pressure(relative, tick, 32) / 10000
    a, b = np.triu_indices(12, k=1)
    exchange = dmg[:, a, b] + dmg[:, b, a]
    in_view = framed[:, :, a] & framed[:, :, b]
    burst = np.minimum(1, exchange / 0.22)
    focus = (burst[:, None] * in_view).max(2)
    contact = focus > 0
    f[:, :, 3] = np.minimum(1, block(focus, j, stop) / 7)
    f[:, :, 7] = np.minimum(1, block(contact, j, stop) / 16)
    f[:, :, 8] = np.minimum(
        1,
        np.maximum.reduce(
            [np.minimum(run_length(contact)[j + u], span - u) for u in range(0, 20, 2)]
        )
        / 14,
    )
    f[:, :, 9] = np.minimum(1, block(obj, j, stop) / 12)
    f[:, :, 10] = -np.maximum(
        0, (8 - block(contact, j, np.minimum(stop, j[:, None] + 8))) / 8
    )
    # A visible pair with at least two active participants from each team
    # within 16 m of that exchange.
    participants = (dmg.sum(1) + dmg.sum(2)) > 0
    clash = np.zeros_like(focus)
    fi, ki = np.nonzero(exchange > 0)
    center = (pos[fi, a[ki]] + pos[fi, b[ki]]) / 2
    near = (
        (np.linalg.norm(pos[fi] - center[:, None], axis=-1) <= 16)
        & participants[fi]
        & active[fi]
    )
    group = (near[:, :6].sum(1) >= 2) & (near[:, 6:].sum(1) >= 2)
    np.maximum.at(clash, fi[group], in_view[fi[group], :, ki[group]])
    f[:, :, 2] = np.minimum(1, block(clash, j, stop) / 8)
    # Low HP while being hit, then alive for four seconds. This is a survival
    # proxy and cannot establish whether a team-mate caused the escape.
    escape = np.zeros_like(focus)
    i = tick.searchsorted(hits[:, 0])
    valid = i + 16 < n
    i = i[valid]
    attacker, victim, _, maximum = hits[valid, 1:].T
    lows = (
        (data[i, victim, 6] <= 0.20 * maximum)
        & (data[i, victim, 6] > 0)
        & (run_length(active)[i, victim] > 16)
    )
    np.maximum.at(
        escape,
        i[lows],
        framed[i[lows], :, attacker[lows]] & framed[i[lows], :, victim[lows]],
    )
    f[:, :, 4] = np.minimum(1, block(escape, j, stop) / 2)
    # Credit both sides identically for a visible pair. No reward for taking
    # the winner's camera. The kill feed is only used for resolvable pawn IDs.
    for h in np.flatnonzero(direct):
        x = times[h]
        k, v = int(d.killer[h] - 1), int(d.victim[h] - 1)
        own = np.arange(12) < 6
        if k >= 6:
            own = ~own
        wealth = data[x[0], :, 9]
        deficit = max(0, wealth[~own].sum() - wealth[own].sum()) / max(1, wealth.sum())
        side = active[x[0]] & (np.linalg.norm(pos[x[0]] - pos[x[0], v], axis=1) <= 16)
        disadvantage = max(0, int(side[~own].sum()) - int(side[own].sum()))
        reversal = min(1, deficit * 5 + disadvantage / 4)
        ids = t[(j <= x[-1]) & (j + HOLD > x[0])]

        def capture(bins, matrix, ids=ids):
            bins = bins[None, :, None]
            return (
                (j[ids, None, None] <= bins)
                & (bins < stop[ids, None, :])
                & matrix[None]
            ).sum(1)

        seen = capture(x, pair[h])
        ending = capture(last[h], final[h])
        # Do not recommend a 6 s shot whose only attraction starts on exit.
        good = np.minimum(1, seen / 6) * (seen >= 4)
        climax = ending / 4 * (seen >= 2)
        f[ids, :, 0] += good
        f[ids, :, 1] += climax
        f[ids, :, 5] += good * reversal
        f[ids, :, 6] += good * ((np.arange(12) != k) & (np.arange(12) != v))
    return f, ok, contact


def recommend(rating, ok, path, penalty, wait=WAIT):
    # Max over legal future starts against the SAME current camera, never
    # against future operator choices. Only the first move is executed.
    n = len(rating)
    idx = np.arange(n)
    target = np.where(ok, rating, -1e6)
    best = target.argmax(1)
    gain = target[idx, best, None] - rating
    # Right-looking maximum at fixed p. Equality favors the earliest start.
    from scipy.ndimage import maximum_filter1d

    peak = maximum_filter1d(
        gain, size=wait + 1, axis=0, origin=-(wait // 2), mode="constant", cval=-1e6
    )
    p = path[:n]
    now = gain[idx, p]
    allowed = (p >= 0) & (now > penalty) & (now >= peak[idx, p]) & (best != p)
    starts = []
    next_free = 0
    for i in np.flatnonzero(allowed):
        if i >= next_free:
            starts.append((int(i), int(best[i])))
            next_free = i + REST
    return starts


def prepare(root, cache, mid, *, context=None):
    def read(name):
        s = pd.read_csv(root / "rerun" / (name + ".csv"))
        return s[s.match == mid].reset_index(drop=True)

    s = read("samples")
    d = read("deaths")
    path = s.slot.to_numpy() - 1
    n = len(path)
    with np.load(cache / f"{mid}.views.npz") as tr:
        data, need, dist, objects, active, tick, cue, pos, hidden = [
            tr[k][:n]
            for k in (
                "data",
                "need",
                "dist",
                "objects",
                "active",
                "tick",
                "cue",
                "pos",
                "hidden",
            )
        ]
        hits = tr["pvp"]
        pawn = tr["pawn"]
        if len(tr["tick"]) < n + 80:
            raise ValueError("incomplete lead")
    if np.any(np.diff(hits[:, 0]) < 0):
        raise ValueError("unsorted damage")
    active = active & ~hidden
    pressure_score, framed = contest(
        visible(need, dist), active, pressure(hits, tick, 32), data
    )
    times, pair = event_windows(tick, d, framed)
    raw = np.array(json.loads((root / f"{mid}.kills").read_bytes()))
    owner = pawn[(raw[:, 0] - 1) // 16]
    ix = np.arange(len(d))
    if not np.array_equal(raw[:, 0], d.tick) or not np.array_equal(
        owner[ix, d.victim.to_numpy() - 1], raw[:, 1]
    ):
        raise ValueError("victim mismatch")
    direct = owner[ix, d.killer.to_numpy() - 1] == raw[:, 2]
    known = (path[times] >= 0).all(1)
    last = tick.searchsorted(d.tick.to_numpy())[:, None] + np.arange(-4, 0)
    final = (
        framed[last, :, d.killer.to_numpy()[:, None] - 1]
        & framed[last, :, d.victim.to_numpy()[:, None] - 1]
    )
    full = known & (path[last] >= 0).all(1)
    obj = objects.any(2)
    f, ok, contact = features(
        tick, data, hits, active, framed, pos, obj, d, direct, times, pair, last, final
    )
    cases = pressure_cases(hits, tick, active, data)
    windows = np.array([i for i, *_ in cases], dtype=int)[:, None] + np.arange(-8, 8)
    attackers = np.array([a for _, a, _, _ in cases], int)
    victims = np.array([b for _, _, b, _ in cases], int)
    near = framed[windows, :, attackers[:, None]] & framed[windows, :, victims[:, None]]
    usable = (path[windows] >= 0).all(1)
    critical = np.array([lo for *_, lo in cases], bool)
    idx = np.arange(len(f))
    recent = (
        np.lib.stride_tricks.sliding_window_view(
            np.pad(path, (8, 0), constant_values=-1), 9
        )[: len(idx)]
        != path[idx, None]
    ).any(1)
    guard = np.column_stack(
        [np.ones(len(f)), recent, contact[idx, path[idx]], obj[idx, path[idx]]]
    ).astype("f")
    (_old, _), signals = propose(pressure_score, active, path, objects, cue)
    reds = [(t, k) for v, t, j, k in signals if not v]
    mask = replace_mask(active)
    weight = stakes(times, data, pos, active, d)
    value = score_shots(
        pressure_score,
        objects,
        active,
        mask,
        times[direct],
        pair[direct],
        weight[direct],
    )
    _, base = choose(value - 4, path, mask, LAST)
    methods = {"recorded": [], "old": reds, "plan": base}
    ii = np.arange(n)
    valid = path >= 0
    before = contact[ii, path] & valid
    at_obj = obj[ii, path] & valid
    actual_cuts = transitions(path)
    # Independent evaluation uses unweighted late visibility, pressure cases
    # and future incoming kills. No ranking score is itself a label.
    soon = np.zeros_like(active)
    for row in d.itertuples():
        soon[(tick < row.tick) & (tick >= row.tick - 384), row.killer - 1] = True
    zero = float(s.vod_s.iloc[0])
    if context is not None:
        context.update(
            path=path,
            active=active,
            obj=obj,
            contact=contact,
            zero=zero,
            tick=tick,
            hits=hits,
            framed=framed,
            times=times[direct],
            pair=pair[direct],
            last=last[direct],
            final=final[direct],
            killer=d.killer.to_numpy()[direct] - 1,
            victim=d.victim.to_numpy()[direct] - 1,
            audit_inputs=(d, full, times, pair, last, final, need, dist, direct),
        )

    def evaluate(offers, delay=DELAY, hold=HOLD, details=None, *, route=None):
        lane = delayed(path, offers, active, delay, hold) if route is None else route
        intro = count(times, pair, lane) >= 4
        end, held = close_view(final, lane, last)
        action = contact[ii, lane]
        trade = count(windows, near, lane) >= 6
        cuts = transitions(lane)
        cuts = cuts[cuts + 24 < len(lane)]
        real = actual_cuts
        extra = np.array([t + delay for t, k in offers], int)
        target = np.array([k for t, k in offers], int)
        coincide = (
            (np.abs(extra[:, None] - real) <= 8) & (target[:, None] == path[real])
        ).any(1)
        if details is not None:
            for i, (t, k) in enumerate(offers):
                j = t + delay
                sl = slice(j, j + hold)
                covered = (
                    pair[:, :, k]
                    & (times >= j)
                    & (times < j + hold)
                    & (lane[times] == k)
                ).sum(1) >= 4
                flags = (
                    near[:, :, k]
                    & (windows >= j)
                    & (windows < j + hold)
                    & (lane[windows] == k)
                ).sum(1) >= 6
                details.append(
                    {
                        "match": mid,
                        "vod_s": zero + t / 4,
                        "initial": path[t] + 1,
                        "picked": k + 1,
                        "matched": coincide[i],
                        "close_death": covered.any(),
                        "exchange": flags.any(),
                        "low_escape": (flags & critical).any(),
                        "recorded_change": bool((path[sl] != path[t]).any()),
                        "complete": bool(valid[sl].all()),
                        "delta_s": ((action[sl].sum() - before[sl].sum()) / 4)
                        if valid[sl].all()
                        else None,
                    }
                )
        return {
            "offers": len(offers),
            "comparable": known.sum(),
            "intro": (intro & known).sum(),
            "full": full.sum(),
            "joint": (intro & end & full).sum(),
            "ending": (end & full).sum(),
            "held": (held & full).sum(),
            "trades": usable.sum(),
            "trade": (trade & usable).sum(),
            "critical": (critical & usable).sum(),
            "saved": (trade & usable & critical).sum(),
            "cuts": len(cuts),
            "kill6": soon[cuts, lane[cuts]].sum(),
            "matched": coincide.sum(),
            "lost": (before & ~action).sum() / 4,
            "gained": (~before & action & valid).sum() / 4,
            "obj_loss": (at_obj & ~obj[ii, lane]).sum() / 4,
        }

    def rate(weights):
        values = (f.reshape(-1, len(FEATURES)) @ weights[: len(FEATURES)]).reshape(
            ok.shape
        )
        offers = recommend(values, ok, path, guard @ weights[len(FEATURES) :])
        return offers, values

    def audit(weights, folder):
        offers, values = rate(weights)
        diff = values - values[np.arange(len(values)), path[: len(values)], None]
        trace = pd.DataFrame(
            {
                "match": mid,
                "vod_s": zero + np.arange(len(values)) / 4,
                "initial": path[: len(values)] + 1,
                "cost": guard @ weights[len(FEATURES) :],
                "picked": 0,
            }
        )
        for k in range(12):
            trace[f"slot{k + 1}"] = np.where(ok[:, k], values[:, k], np.nan)
        notes = []
        for t, k in offers:
            trace.loc[t, "picked"] = k + 1
            effects = (f[t, k] - f[t, path[t]]) * weights[: len(FEATURES)]
            notes.append(
                dict(
                    match=mid,
                    vod_s=zero + t / 4,
                    slot=k + 1,
                    reason=FEATURES[effects.argmax()],
                    advantage=diff[t, k],
                    **dict(zip(FEATURES, effects)),
                )
            )
        trace.to_csv(folder / f"{mid}.csv", index=False, float_format="%.3f")
        return notes

    return evaluate, rate, audit, methods, n


def utility(metrics):
    # Editorial preferences, not inferred labels. Penalize workload above 1.15
    # offers per game minute. One point for a setup AND a closing sample.
    return (
        metrics["joint"]
        + 0.5 * metrics["held"]
        + 0.55 * metrics["trade"]
        + 0.45 * metrics["saved"]
        - 0.10 * metrics["offers"]
        - 0.18 * metrics["kill6"]
        - 0.07 * metrics["lost"]
        - 0.15 * metrics["obj_loss"]
        - 2 * np.maximum(0, metrics["offers"] - 1.15 * metrics["minutes"])
    )


def select(results):
    totals = results.groupby("candidate").sum(numeric_only=True)
    return int(utility(totals).idxmax())


def equal_budget(methods, evaluate, mid, repeats=32):
    """Uniform thinning for a paired cost diagnostic, never used to fit."""
    rng = np.random.default_rng(mid)
    budget = min(len(methods[m]) for m in ["plan", "ranked"])
    result = []
    for seed in range(repeats):
        for key in ["plan", "ranked"]:
            offers = methods[key]
            picks = sorted(rng.choice(len(offers), budget, replace=False))
            result.append(
                dict(
                    match=mid,
                    trial=seed,
                    method=key,
                    **evaluate([offers[i] for i in picks]),
                )
            )
    return result


def fit(sources, out, power):
    weights = candidates(power)
    rows = []
    for root, cache in sources:
        for mid in pd.read_csv(root / "rerun/maps.csv").match.unique():
            evaluate, rate, _, _, n = prepare(root, cache, mid)
            for i, w in enumerate(weights):
                offers, _ = rate(w)
                rows.append(
                    dict(match=mid, candidate=i, minutes=n / 240, **evaluate(offers))
                )
            print(mid, len(weights), flush=True)
    table = pd.DataFrame(rows)
    table.to_csv(out / "search.csv", index=False)
    grid = pd.DataFrame(weights, columns=FEATURES + COSTS)
    grid.to_csv(out / "grid.csv", index=False)
    folds = []
    for mid in table.match.unique():
        winner = select(table[table.match != mid])
        folds.append(table[(table.match == mid) & (table.candidate == winner)])
    pd.concat(folds).to_csv(out / "crossvalidation.csv", index=False)
    best = select(table)
    record = {
        "candidate": best,
        "weights": grid.iloc[best].astype(float).round(2).to_dict(),
        "training": table.match.unique().tolist(),
    }
    (out / "weights.json").write_text(json.dumps(record, indent=2))
    print(record)


def report(root, cache, out, edition, holdout):
    record = json.loads((out / "weights.json").read_text())
    weights = np.array([record["weights"][k] for k in FEATURES + COSTS], "f")
    data = []
    decisions = []
    notes = []
    budget = []
    folder = out / edition
    folder.mkdir(exist_ok=True)
    for mid in pd.read_csv(root / "rerun/maps.csv").match.unique():
        if holdout and mid in record["training"]:
            raise ValueError("holdout overlap")
        evaluate, rate, audit, methods, n = prepare(root, cache, mid)
        methods["ranked"] = rate(weights)[0]
        budget.extend(equal_budget(methods, evaluate, mid))
        notes.extend(audit(weights, folder))
        for method, offers in methods.items():
            for delay, hold in [(4, 24), (4, 16), (2, 24), (8, 24)]:
                detail = [] if (delay, hold) == (4, 24) else None
                data.append(
                    dict(
                        match=mid,
                        method=method,
                        delay=delay / 4,
                        hold=hold / 4,
                        minutes=n / 240,
                        **evaluate(offers, delay, hold, detail),
                    )
                )
                if detail is not None:
                    decisions.extend(dict(method=method, **r) for r in detail)
    table = pd.DataFrame(data)
    for key, rows in [
        ("summary", data),
        ("decisions", decisions),
        ("reasons", notes),
        ("budget", budget),
    ]:
        pd.DataFrame(rows).to_csv(
            folder / (key + ".csv"), index=False, float_format="%.4f"
        )
    print(
        edition,
        table[(table.delay == 1) & (table.hold == 6)]
        .groupby("method")
        .sum()
        .drop(columns="match")
        .to_string(),
    )


def main():
    parser = argparse.ArgumentParser()
    for arg in ["root", "cache", "finals", "output"]:
        parser.add_argument(arg, type=Path)
    parser.add_argument("--power", type=int, default=9)
    parser.add_argument("--holdout", type=Path, nargs="+")
    opts = parser.parse_args()
    out = opts.output
    out.mkdir(exist_ok=True, parents=True)
    with threadpool_limits(limits=1):
        if opts.holdout:
            for src in opts.holdout:
                report(src, src, out, src.name, True)
        else:
            src = [(opts.root, opts.cache), (opts.finals, opts.finals)]
            fit(src, out, opts.power)
            for edition, (root, cache) in zip(["68", "67"], src):
                report(root, cache, out, edition, False)


if __name__ == "__main__":
    main()
