"""Offline shadow planner. No feedback into the recorded director or native app."""

import argparse
import json
from pathlib import Path

import numpy as np
import pandas as pd
from dlns_compare import contest, pressure, propose
from dlns_geometry import visible

# Quarter-second bins. One 4 s shot cannot share a 3 s event with another
# shot whose start is >=8 s away. That makes marginal event gains additive.
REACTION = 4
HOLD = 16
GAP = 32
WINDOW = 12
FUTURE = 80
# Reserve the whole event window plus 1 s for a death timestamp.
LAST = FUTURE - REACTION - HOLD - WINDOW - 4


def ceiling(gains, budget, gap=GAP):
    """Exact cardinality-constrained weighted interval scheduling."""
    times = np.flatnonzero(gains > 0)
    prior = np.searchsorted(times, times - gap, side="right")
    dp = np.zeros(len(times) + 1, int)
    curve = [0]
    for _ in range(budget):
        dp[1:] = np.maximum.accumulate(dp[prior] + gains[times])
        curve.append(int(dp[-1]))
    return curve


def schedule(values, limit=LAST, gap=GAP):
    """Rolling two-shot horizon. At most two starts fit in 11 seconds."""
    if limit >= gap * 2:
        raise ValueError("horizon exceeds two actions")
    values = np.maximum(0, values)
    table = np.lib.stride_tricks.sliding_window_view(
        np.pad(values, (0, limit)), limit + 1
    )
    result = table.copy()
    if limit >= gap:
        tail = np.maximum.accumulate(table[:, ::-1], axis=1)[:, ::-1]
        result[:, : limit - gap + 1] += tail[:, gap:]
    return (values > 0) & (result.argmax(axis=1) == 0)


def event_windows(tick, deaths, framed):
    ends = tick.searchsorted(deaths.tick.to_numpy() - 32)
    ix = ends[:, None] + np.arange(-WINDOW, 0)
    if ix.min() < 0 or ix.max() >= len(tick):
        raise ValueError("unbracketed event")
    a, b = deaths.killer.to_numpy() - 1, deaths.victim.to_numpy() - 1
    return ix, framed[ix, :, a[:, None]] & framed[ix, :, b[:, None]]


def count(times, pair, lane):
    pick = lane[times]
    return (
        np.take_along_axis(pair, pick[..., None], axis=-1)[..., 0] & (pick >= 0)
    ).sum(1)


def sustained(times, pair, lane):
    # One uninterrupted second on a single POV, ending in the last two bins.
    pick = lane[times]
    seen = np.take_along_axis(pair, pick[..., None], axis=-1)[..., 0] & (pick >= 0)
    return np.logical_or.reduce(
        [
            seen[:, i : i + 4].all(1) & (pick[:, i : i + 4] == pick[:, i, None]).all(1)
            for i in [WINDOW - 5, WINDOW - 4]
        ]
    )


def delayed(path, offers, active, delay, hold=HOLD):
    result = path.copy()
    for t, k in offers:
        j = t + delay
        for q in range(j, min(j + hold, len(path))):
            if not active[q, k]:
                break
            result[q] = k
    return result


def replace_mask(active):
    # First inactive bin releases the cut for good.
    return np.logical_and.accumulate(
        np.lib.stride_tricks.sliding_window_view(active[REACTION:], HOLD, axis=0),
        axis=-1,
    )


def covered_bins(delta, shot):
    # Rows are the 12 time bins, columns the 12 possible cameras.
    inside = (delta >= 0) & (delta < HOLD)
    return inside[:, None] & shot[:, delta.clip(0, HOLD - 1)].T


def oracle(times, pair, path, active, mask, known):
    """Offline hindsight alone can use the actual operator's future path."""
    gains = np.zeros(mask.shape[:2], int)
    for x, view in zip(times[known], pair[known]):
        before = view[np.arange(WINDOW), path[x]]
        for t in range(
            max(0, x[0] - REACTION - HOLD + 1), min(len(mask), x[-1] - REACTION + 1)
        ):
            if path[t] < 0:
                continue
            delta = x - t - REACTION
            use = covered_bins(delta, mask[t])
            after = np.where(use, view, before[:, None]).sum(0)
            gains[t] += (after >= 4).astype(int) - int(before.sum() >= 4)
    gains[np.arange(len(gains)), path[: len(gains)]] = 0
    return np.where(active[: len(gains)], gains, 0).max(1)


def score_shots(score, objects, active, mask, times, pair, stake, third=None):
    # For every possible held slot p, compare a fixed shot against continuing
    # to show p. Never read the future observed slot or future HUD confidence.
    n = len(mask)
    ix = np.arange(n)[:, None] + REACTION + np.arange(HOLD)
    action = score[ix].transpose(0, 2, 1)
    change = (action * mask).sum(-1)[:, None, :] - action @ mask.transpose(
        0, 2, 1
    ).astype("f")
    # One unit per second of pressure, subtract an interruption cost.
    value = change / 4 - 2.25
    value -= objects[:n].any(-1)[:, :, None] * 3
    for event, (x, view, weight) in enumerate(zip(times, pair, stake)):
        for t in range(
            max(0, x[0] - REACTION - HOLD + 1), min(n, x[-1] - REACTION + 1)
        ):
            delta = x - t - REACTION
            use = covered_bins(delta, mask[t])
            # Ignore all pre-cut visibility for planning. No credit for a
            # return to an operator slot whose future selection is unknown.
            seen = (use & view).sum(0)
            stay = view[delta >= 0].sum(0)
            bonus = np.minimum(seen / 6, 1) * (seen >= 4)
            held = np.minimum(stay / 6, 1) * (stay >= 4)
            value[t] += weight * (bonus[None, :] - held[:, None])
            if third is not None:
                # Prefer a neutral angle only where it captures the exchange.
                value[t] += 1.5 * third[event, None, :] * bonus[None, :]
    value[:, np.arange(12), np.arange(12)] = -np.inf
    value = np.where((active[:n] & (mask.sum(2) >= 4))[:, None, :], value, -np.inf)
    return value


def choose(value, path, mask, limit):
    best = value.max(axis=-1)
    take = np.stack([schedule(v, limit) for v in best.T], axis=1)
    out = path.copy()
    offers = []
    next_free = 0
    for t, p in enumerate(path[: len(mask)]):
        if t < next_free or p < 0 or not take[t, p]:
            continue
        k = value[t, p].argmax()
        j = t + REACTION
        out[j : j + mask[t, k].sum()] = k
        next_free = t + GAP
        offers.append((t, k))
    return out, offers


def stakes(times, data, pos, active, deaths):
    # Symmetric importance. The identity of the eventual winner has no weight.
    t = times[:, 0]
    a, b = deaths.killer.to_numpy() - 1, deaths.victim.to_numpy() - 1
    midpoint = (pos[t, a] + pos[t, b]) / 2
    near = active[t] & (np.linalg.norm(pos[t] - midpoint[:, None], axis=2) <= 16)
    souls = data[t, :, 9]
    share = np.abs(souls[:, :6].sum(1) - souls[:, 6:].sum(1)) / np.maximum(
        1, souls.sum(1)
    )
    return 7 + np.minimum(4, near.sum(1) / 2) + np.minimum(1, share * 3)


def run(root, work, mid):
    df = pd.read_csv(root / "rerun/samples.csv")
    df = df[df.match == mid]
    start = df.vod_s.iloc[0]
    path = df.slot.to_numpy() - 1
    n = len(path)
    d = pd.read_csv(root / "rerun/deaths.csv")
    d = d[d.match == mid].copy().reset_index(drop=True)
    with np.load(work / f"{mid}.views.npz") as tr:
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
        if len(tr["tick"]) < n + FUTURE:
            raise ValueError("insufficient lead")
    active = active & ~hidden
    score, framed = contest(visible(need, dist), active, pressure(hits, tick, 32), data)
    cover = score > 0
    times, pair = event_windows(tick, d, framed)
    # Future kill messages available in the relay. Do not rely on post-match
    # credit for damage from a turret, NPC or other unresolved entity.
    raw = np.array(json.loads((root / f"{mid}.kills").read_bytes()))
    owner = pawn[(raw[:, 0] - 1) // 16]
    ix = np.arange(len(d))
    if not np.array_equal(raw[:, 0], d.tick) or not np.array_equal(
        owner[ix, d.victim.to_numpy() - 1], raw[:, 1]
    ):
        raise ValueError("inconsistent victim alignment")
    direct = owner[ix, d.killer.to_numpy() - 1] == raw[:, 2]
    d["direct"] = direct
    known = (path[times] >= 0).all(1)
    actual = count(times, pair, path)
    (old, _), signals = propose(score, active, path, objects, cue)
    reds = [(t, k) for v, t, j, k in signals if not v]
    mask = replace_mask(active)
    gains = oracle(times, pair, path, active, mask, known)
    base = int((known & (actual >= 4)).sum())
    bounds = np.array(ceiling(gains, len(d))) + base
    paths = {"obs": (path, []), "old": (old, reds)}
    weight = stakes(times, data, pos, active, d)
    value = score_shots(
        score, objects, active, mask, times[direct], pair[direct], weight[direct]
    )
    paths["now"] = choose(value - 4, path, mask, 0)
    paths["plan"] = choose(value - 4, path, mask, LAST)
    paths["ten"] = choose(value - 4, path, mask, 4)
    paths["sparse"] = choose(value - 6, path, mask, LAST)
    simple = score_shots(
        score,
        objects,
        active,
        mask,
        times[direct],
        pair[direct],
        np.full(direct.sum(), 9),
    )
    paths["flat"] = choose(simple - 4, path, mask, LAST)
    third = np.ones((len(d), 12), bool)
    third[np.arange(len(d)), d.killer.to_numpy() - 1] = False
    third[np.arange(len(d)), d.victim.to_numpy() - 1] = False
    neutral = score_shots(
        score,
        objects,
        active,
        mask,
        times[direct],
        pair[direct],
        weight[direct],
        third[direct],
    )
    paths["neutral"] = choose(neutral - 4, path, mask, LAST)
    rows = []
    proposals = []
    budgets = []
    timing = []
    d["known"] = known
    d["fixed"] = pair.sum(1).max(1) / 4
    d["any"] = pair.any(2).sum(1) / 4
    d["near_object"] = (objects[times, path[times]].any(2) & (path[times] >= 0)).any(1)
    d["priority"] = weight
    d["fixed_slot"] = np.where(pair.any((1, 2)), pair.sum(1).argmax(1) + 1, 0)
    d["other_pvp_s"] = ((cover[times, path[times]]) & (path[times] >= 0)).sum(1) / 4
    d["red_overlap"] = [
        sum((t + 4 <= x[-1] and t + 19 >= x[0]) for t, _ in reds) for x in times
    ]
    for per_min in [0.25, 0.5, 1, 2]:
        budget = int(n * per_min / 240)
        budgets.append(
            {
                "match": mid,
                "rate": per_min,
                "budget": budget,
                "max_hits": bounds[min(budget, len(d))],
            }
        )
    valid = path >= 0
    ii = np.arange(n)
    alternatives = {}
    for key, fov, points in [("strict", 53, 3), ("wide", 73, 1)]:
        views = visible(need, dist, degrees=fov, points=points)
        views[:, np.arange(12), np.arange(12)] = active
        alternatives[key] = event_windows(tick, d, views)[1]
    for name, (lane, offers) in paths.items():
        seen = count(times, pair, lane)
        if not np.array_equal(lane, delayed(path, offers, active, REACTION)):
            raise ValueError("offer replay mismatch")
        jitter = [
            (known & (count(times, pair, delayed(path, offers, active, r)) >= 4)).sum()
            for r in (2, 6, 8)
        ]
        if name in ("old", "flat", "plan"):
            for delay in (2, 4, 6, 8, 10, 12, 16):
                for hold in (12, 16, 24, 32):
                    route = delayed(path, offers, active, delay, hold)
                    timing.append(
                        {
                            "match": mid,
                            "method": name,
                            "delay": delay / 4,
                            "hold": hold / 4,
                            "hits": (known & (count(times, pair, route) >= 4)).sum(),
                            "sustained": (known & sustained(times, pair, route)).sum(),
                            "seconds": (cover[ii, route] & valid).sum() / 4,
                            "gained": (
                                known & (actual < 4) & (count(times, pair, route) >= 4)
                            ).sum(),
                            "lost": (
                                known & (actual >= 4) & (count(times, pair, route) < 4)
                            ).sum(),
                        }
                    )
        d[name] = seen / 4
        d[name + "_sustained"] = sustained(times, pair, lane)
        d[name + "_slot"] = lane[times[:, -1]] + 1
        hits = known & (seen >= 4)
        handoff = lane[times[:, 0]]
        cuts = (lane[1:] != lane[:-1]) & (lane[1:] >= 0) & (lane[:-1] >= 0)
        rows.append(
            {
                "match": mid,
                "method": name,
                "offers": len(offers),
                "cuts": cuts.sum(),
                "deaths": len(d),
                "known": known.sum(),
                "hits": hits.sum(),
                **{
                    key: (known & (count(times, test, lane) >= 4)).sum()
                    for key, test in alternatives.items()
                },
                "gained": (hits & (actual < 4)).sum(),
                "lost": (known & ~hits & (actual >= 4)).sum(),
                "sustained": (known & d[name + "_sustained"]).sum(),
                "delay05": jitter[0],
                "delay15": jitter[1],
                "delay20": jitter[2],
                "seconds": (cover[ii, lane] & valid).sum() / 4,
                "oracle_max": bounds[-1],
                "oracle_at_budget": bounds[min(len(offers), len(d))],
                "open_killer": (hits & (handoff == d.killer.to_numpy() - 1)).sum(),
                "open_victim": (hits & (handoff == d.victim.to_numpy() - 1)).sum(),
                "fixed_limit": (known & (d.fixed >= 1)).sum(),
                "any_limit": (known & (d["any"] >= 1)).sum(),
            }
        )
        for t, k in offers:
            j = t + REACTION
            ix = np.arange(j, j + HOLD)
            complete = bool(valid[ix].all())
            u = cover[ix, path[ix]].sum()
            v = cover[ix, lane[ix]].sum()
            related = (times[:, -1] >= j) & (times[:, 0] < j + HOLD) & known
            cur = path[t]
            proposals.append(
                {
                    "match": mid,
                    "method": name,
                    "vod_s": start + t / 4,
                    "initial": cur + 1,
                    "proposed": k + 1,
                    "complete": complete,
                    "diff": (int(v) - int(u)) / 4 if complete else None,
                    "original_s": u / 4 if complete else None,
                    "simulated_s": v / 4 if complete else None,
                    "initial_s": cover[ix, cur].sum() / 4,
                    "observed_changed": (path[ix] != cur).any() if complete else None,
                    "released": (~active[ix, k]).any(),
                    "target_s": cover[ix, k].sum() / 4,
                    "late_s": cover[j + HOLD : j + HOLD + 8, k].sum() / 4,
                    "other_s": cover[ix].sum(0).max() / 4,
                    "objective": objects[t, cur].any(),
                    "current_pvp": cover[t, cur],
                    "gained": (related & hits & (actual < 4)).sum(),
                    "lost": (related & ~hits & (actual >= 4)).sum(),
                    "early_best": max(
                        cover[j + z : j + z + HOLD, k].sum() for z in range(1, 9)
                    )
                    / 4,
                    "late_best": max(
                        cover[j - z : j - z + HOLD, k].sum()
                        for z in range(1, min(8, j) + 1)
                    )
                    / 4,
                }
            )
    return rows, d, proposals, budgets, timing


def main():
    parser = argparse.ArgumentParser()
    for arg in ["root", "work", "out"]:
        parser.add_argument(arg, type=Path)
    opt = parser.parse_args()
    ids = pd.read_csv(opt.root / "rerun/samples.csv").match.unique()
    rows, events, signals, budgets, timing = zip(
        *(run(opt.root, opt.work, mid) for mid in ids)
    )
    opt.out.mkdir(exist_ok=True, parents=True)
    for name, parts in [
        ("results", rows),
        ("cases", events),
        ("signals", signals),
        ("budgets", budgets),
        ("timing", timing),
    ]:
        tab = pd.concat(list(map(pd.DataFrame, parts)), ignore_index=True)
        tab.to_csv(opt.out / (name + ".csv"), index=False)
        if name == "results":
            print(tab.groupby("method").sum().drop(columns="match").to_string())


if __name__ == "__main__":
    main()
