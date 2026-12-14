"""Reaction-tolerant shot selection on recorded DLNS timelines (4 Hz)."""

import argparse
from pathlib import Path

import numpy as np
import pandas as pd
from dlns_compare import pressure
from dlns_geometry import visible
from dlns_operator import close_view, until_input
from dlns_plan import GAP, count, delayed, schedule
from dlns_rank import candidates, prepare, run_length
from threadpoolctl import threadpool_limits

# At planning time the longest shot ends at +31. A future contact can
# depend on a hit 2 bins later and a nearby objective on 8 bins later.
# Allow +40 for the second invitation, leaving the total below +80.
LOOK = 40
SCENARIOS = [(d, h) for d in (2, 4, 6, 8) for h in (16, 24)]
TESTS = [*SCENARIOS, (5, 20), (10, 18)]


def exchanges(ctx):
    """Reward sustained coverage of a damaging hit cluster followed by survival."""
    hits, tick, framed = (ctx[k] for k in ("hits", "tick", "framed"))
    life = run_length(ctx["active"])
    amounts = hits.copy()
    amounts[:, 3] = np.rint(10000.0 * hits[:, 3] / np.maximum(hits[:, 4], 1))
    dmg = pressure(amounts, tick, 64)
    amount = dmg.sum(1)
    i, v = np.nonzero(amount >= 2500)
    a = dmg[i, :, v].argmax(1)
    keep = (life[i, a] > 20) & (life[i, v] > 20)
    i, a, v = i[keep], a[keep], v[keep]
    pulse = np.zeros_like(life, dtype=float)
    visible = framed[i, :, a] & framed[i, :, v]
    np.maximum.at(pulse, i, visible * np.minimum(1, amount[i, v, None] / 4500))
    # Up to +19 bins for sampling, +20 bins for survival.
    prefix = np.vstack((np.zeros((1, 12)), pulse.cumsum(0)))
    j = np.arange(len(tick) - GAP + 1) + 4
    end = j[:, None] + np.minimum(16, life[j])
    return np.minimum(1, (prefix[end, np.arange(12)] - prefix[j]) / 5)


def grade(ctx, trials=SCENARIOS, neutral=0):
    """Credit only what the shot itself could show. No future observer input."""
    active = ctx["active"]
    n = len(active) - GAP + 1
    life = run_length(active)
    scores = np.zeros((n, 12), dtype="f")
    stable = np.zeros_like(scores)
    # Integrate the whole response interval without allocating an array per frame.
    for x, view, y, ending, k, v in zip(
        *(ctx[key] for key in ("times", "pair", "last", "final", "killer", "victim"))
    ):
        ids = np.arange(max(0, x[0] - GAP + 1, y[-1] + 1 - 39), min(n, x[-1] + 1))
        if not len(ids):
            continue
        actor = (np.arange(12) == k) | (np.arange(12) == v)
        j = ids[:, None] + np.array([d for d, h in trials])
        duration = np.minimum(life[j], np.array([h for d, h in trials])[None, :, None])
        stop = j[:, :, None] + duration

        def see(bins, image, j=j, stop=stop):
            at = bins[None, None, :, None]
            return (
                image[None, None]
                & (j[:, :, None, None] <= at)
                & (at < stop[:, :, None, :])
            )

        intro = see(x, view).sum(2)
        finish = see(y, ending)
        joint = (intro >= 4) & finish[:, :, -1]
        held = finish.all(2)
        utility = 8 * joint + 3 * held + 2 * np.minimum(intro / 8, 1) + finish.mean(2)
        utility -= neutral * actor * joint
        scores[ids] += utility.mean(1)
        stable[ids] += joint.all(1)
    # Reward live pressure independently of the death log. Use a central
    # four-second exposure. Stop counting it permanently on loss of the POV.
    contact = ctx["contact"]
    j = np.arange(n) + 4
    prefix = np.vstack((np.zeros((1, 12), int), contact.cumsum(0)))
    stop = j[:, None] + np.minimum(16, life[j])
    pvp = prefix[stop, np.arange(12)] - prefix[j]
    return scores + 1.5 * stable + 0.25 * pvp, life[:n] >= 12


def select(ctx, rating, ok, cost, horizon=LOOK, cap=3, extra=None, floor=8.5):
    """Future starts compare to the slot known now, including if it goes dark."""
    n = len(rating)
    path = ctx["path"][:n]
    values = np.where(ok, rating, -1e6)
    best = values.argmax(1)
    gain = values[np.arange(n), best, None] - rating - cost - 4 * ctx["obj"][:n]
    take = np.stack([schedule(v, horizon) for v in gain.T], axis=1)
    allowed = (path >= 0) & take[np.arange(n), path]
    quiet = np.zeros(n, bool)
    if extra is not None:
        # A separate opportunity can only fill a lull. Reserve the next
        # ten seconds for primary action even when the operator is on it.
        score = np.where(ok, extra, -1e6)
        other = score.argmax(1)
        i = np.arange(n)
        diff = score[i, other, None] - extra
        peaks = np.stack([schedule(v, 28) for v in diff.T], axis=1)
        ends = np.sort(ctx["last"][:, -1] + 1)
        clear = ends.searchsorted(i + 40, side="right") == ends.searchsorted(
            i, side="right"
        )
        quiet = (
            (path >= 0)
            & clear
            & ~allowed
            & ~ctx["obj"][i, path]
            & ~ctx["contact"][i, path]
        )
        quiet &= peaks[i, path] & (diff[i, path] > floor)
        best[quiet] = other[quiet]
    times = np.flatnonzero(allowed | quiet)
    offers = []
    free = 0
    optional_free = 0
    for t in times:
        if t >= free and (len(offers) < cap or t - offers[-cap][0] >= 240):
            if quiet[t]:
                if t < optional_free or (len(offers) >= 2 and t - offers[-2][0] < 240):
                    continue
                optional_free = t + 360
            offers.append((int(t), int(best[t])))
            free = t + GAP
    return offers


def same(ctx, rating, ok, plan):
    offers = []
    for t, k in plan:
        if t < len(rating):
            allow = ok[t].copy()
            allow[ctx["path"][t]] = False
            if allow.any():
                top = np.where(allow, rating[t], -np.inf).argmax()
                if rating[t, top] > rating[t, k]:
                    k = int(top)
        offers.append((t, k))
    return offers


def sources(root, cache, other):
    return [(68, root, cache), (67, other, other)]


def maps(folders):
    for edition, root, cache in folders:
        for mid in pd.read_csv(root / "rerun/maps.csv").match:
            ctx = {}
            evaluate, rate, _, methods, n = prepare(root, cache, mid, context=ctx)
            methods["ranked"] = rate(candidates(9)[72])[0]
            yield edition, mid, ctx, evaluate, methods, n


def versions(ctx, methods):
    rating, ok = grade(ctx, neutral=4)
    pulse = exchanges(ctx)
    methods["same"] = same(ctx, rating, ok, methods["plan"])
    methods["window"] = select(ctx, rating, ok, 6)
    methods["mix"] = select(ctx, rating + 6 * pulse, ok, 8)
    methods["lull"] = select(ctx, rating, ok, 6, extra=rating + 6 * pulse)
    methods["one"] = select(ctx, rating, ok, 6, horizon=28)
    fixed, _ = grade(ctx, [(4, 24)], neutral=4)
    methods["fixed"] = select(ctx, fixed, ok, 6)
    raw, _ = grade(ctx)
    methods["raw"] = select(ctx, raw, ok, 6)
    return methods


def outcomes(ctx, offers):
    for t, k in offers:
        # This is an outcome flag only. Use all directly mapped deaths.
        ends = ctx["last"][:, -1] + 1
        future = (ends > t + 4) & (ends <= t + 28)
        yield {
            "at_tick": ctx["tick"][t],
            "incoming_kill": bool((future & (ctx["killer"] == k)).any()),
            "incoming_death": bool((future & (ctx["victim"] == k)).any()),
            "active_start": ctx["contact"][t + 4, k],
        }


def matched(methods, mid, key, repeats=32):
    rng = np.random.default_rng(mid)
    budget = min(len(methods[m]) for m in ["plan", key])
    for trial in range(repeats):
        for method in ["plan", key]:
            a = methods[method]
            ix = sorted(rng.choice(len(a), budget, replace=False))
            yield trial, method, [a[j] for j in ix]


def audit(ctx, methods, mid, edition):
    """Regrade frozen decisions with tighter visibility and a different target."""
    d, full, times, pair, last, final, need, dist, direct = ctx["audit_inputs"]
    available = (pair.sum(1) >= 4) & final[:, -1]
    at = last[:, -1, None] + np.arange(-5, 1)
    view = visible(need[at], dist[at], degrees=53, points=4, reach=20)
    slots = np.arange(12)
    view[:, :, slots, slots] = ctx["active"][at]
    i, j = np.indices(at.shape)
    strict = (
        view[i, j, :, d.killer.to_numpy()[:, None] - 1]
        & view[i, j, :, d.victim.to_numpy()[:, None] - 1]
    )
    result = []
    for method, offers in methods.items():
        hits = []
        tests = []
        for delay, hold in SCENARIOS:
            lane = delayed(ctx["path"], offers, ctx["active"], delay, hold)
            end, _ = close_view(final, lane, last)
            hits.append((count(times, pair, lane) >= 4) & end)
            tests.append(close_view(strict, lane, at)[1])
        for k in np.flatnonzero(full):
            result.append(
                {
                    "edition": edition,
                    "match": mid,
                    "method": method,
                    "death_tick": d.tick[k],
                    "vod_s": d.vod_s[k],
                    "killer": d.killer[k],
                    "victim": d.victim[k],
                    "direct": direct[k],
                    "end_slots": int(final[k, -1].sum()),
                    "single_slots": int(available[k].sum()),
                    "joint": sum(int(x[k]) for x in hits),
                    "strict": sum(int(x[k]) for x in tests),
                }
            )
    return result


def study(folders, out, grid=False):
    out.mkdir(parents=True, exist_ok=True)
    records, decisions, budget, controls = [], [], [], []
    events = []
    seen = set()
    for edition, mid, ctx, evaluate, methods, n in maps(folders):
        if mid in seen:
            raise ValueError("duplicate match")
        seen.add(mid)
        versions(ctx, methods)
        events.extend(audit(ctx, methods, mid, edition))
        if grid:
            if edition not in (67, 68):
                raise ValueError("training only")
            r, ok = grade(ctx, neutral=4)
            q = exchanges(ctx)
            for intensity in (0, 4, 6, 8, 10):
                for cost in range(5, 10):
                    options = select(ctx, r + intensity * q, ok, cost)
                    for d, h in SCENARIOS:
                        controls.append(
                            dict(
                                edition=edition,
                                match=mid,
                                intensity=intensity,
                                cost=cost,
                                delay=d / 4,
                                hold=h / 4,
                                **evaluate(options, d, h),
                            )
                        )
        for method, a in methods.items():
            meta = {"edition": edition, "match": mid, "method": method}
            for d, h in TESTS:
                details = [] if (d, h) == (4, 24) else None
                records.append(
                    dict(**meta, delay=d / 4, hold=h / 4, **evaluate(a, d, h, details))
                )
                if details is not None:
                    for note, more in zip(details, outcomes(ctx, a), strict=True):
                        decisions.append({**meta, **note, **more})
            route, accepted = until_input(ctx["path"], a, ctx["active"])
            records.append(
                dict(
                    **meta,
                    delay=1,
                    hold="manual",
                    accepted=accepted,
                    **evaluate(a, route=route),
                )
            )
        for key in ["window", "mix", "ranked", "lull"]:
            # Offers span at most eight seconds. Reuse an identical draw for
            # every reaction to avoid changing two variables at once.
            for trial, method, a in matched(methods, mid, key):
                for d, h in SCENARIOS:
                    budget.append(
                        dict(
                            edition=edition,
                            match=mid,
                            vs=key,
                            method=method,
                            trial=trial,
                            delay=d / 4,
                            hold=h / 4,
                            **evaluate(a, d, h),
                        )
                    )
    for name, rows in [
        ("summary", records),
        ("decisions", decisions),
        ("budget", budget),
        ("grid", controls),
        ("events", events),
    ]:
        if rows:
            pd.DataFrame(rows).to_csv(out / (name + ".csv"), index=False)
    table = pd.DataFrame(records)
    print(
        table[table.hold.isin([4, 6])]
        .groupby("method")[
            ["offers", "full", "joint", "held", "trade", "lost", "obj_loss", "kill6"]
        ]
        .sum()
        / len(SCENARIOS)
    )


def main():
    parser = argparse.ArgumentParser()
    for arg in ("root", "cache", "finals", "output"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--test", nargs="+", type=Path)
    parser.add_argument("--grid", action="store_true")
    args = parser.parse_args()
    folders = sources(args.root, args.cache, args.finals)
    if args.test:
        folders = [(int(f.name), f, f) for f in args.test]
    with threadpool_limits(limits=1):
        study(folders, args.output, args.grid)


if __name__ == "__main__":
    main()
