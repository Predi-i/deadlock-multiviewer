"""Shadow cuts for DLNS #68. Replay positions and forecast windows, no UI changes."""

from pathlib import Path

import numpy as np
import pandas as pd
from dlns_geometry import visible
from dlns_join import IDS, spans


def pressure(hits, ticks, radius):
    # Seven dozen seconds can contain thousands of hits. Aggregate once per pair.
    t, a, b, amount, _maximum = hits.T
    left = ticks.searchsorted(t - radius, side="right")
    right = ticks.searchsorted(t + radius, side="right")
    counters = np.zeros((len(ticks) + 1, 12, 12), "f")
    np.add.at(counters, (left, a, b), amount)
    np.add.at(counters, (right, a, b), -amount)
    return counters.cumsum(axis=0)[:-1]


def contest(views, active, dmg, data):
    # Opposite directions share a confrontation. Give neither endpoint a bonus.
    attended = views.copy()
    attended[:, np.arange(12), np.arange(12)] = active
    a, b = np.triu_indices(12, k=1)
    engaged = (dmg[:, a, b] + dmg[:, b, a]) > 0
    weight = dmg[:, a, b] / np.maximum(data[:, b, 7], 1) + dmg[:, b, a] / np.maximum(
        data[:, a, 7], 1
    )
    # A contact matters even when one side does little damage. Cap burst influence.
    quality = np.minimum(1, weight * 3.0 + 0.45) * engaged
    cover = attended[:, :, a] & attended[:, :, b]
    opportunity = (cover * quality[:, None, :]).max(axis=2)
    return opportunity, attended


def cuts(path):
    earlier = None
    for start, stop, slot in spans(path):
        if slot < 0:
            continue
        if earlier is not None and start - earlier[0] <= 8 and slot != earlier[1]:
            yield start, earlier[1], slot
        earlier = (stop, slot)


def propose(score, active, path, objects, old, reaction=4):
    # Old red onsets and new opportunities are separate what-ifs against the
    # same recorded operator. Neither feeds back into the detector.
    n = len(path)
    paths = [path.copy(), path.copy()]
    decisions = []
    onsets = old & ~np.vstack((np.zeros((1, 12), bool), old[:-1]))
    for version in [0, 1]:
        busy = 0
        for t in range(n - reaction - 16):
            p = path[t]
            if t < busy or p < 0 or (not version and not onsets[t].any()):
                continue
            start = t + reaction
            if version:
                if objects[t, p].any():
                    continue
                prefix = score[start : start + 8].sum(0)
                usable = active[t] & active[start : start + 8].all(0)
                pick = int(np.argmax(np.where(usable, prefix, -1)))
                if not usable[pick] or prefix[pick] - prefix[p] < 4:
                    continue
            else:
                pick = int(np.flatnonzero(onsets[t])[0])
            if pick == p or not active[t, pick]:
                continue
            busy = start + 16
            # Hold the proposed angle for at most 4 s. Release on death.
            for j in range(start, busy):
                if not active[j, pick]:
                    break
                paths[version][j] = pick
            decisions.append((version, t, start, pick))
    return paths, decisions


def same_triggers(score, active, path, objects, decisions):
    # Exactly the baseline's signal times. Either keep the operator, retain
    # the proposed slot or rerank; this test cannot create more invitations.
    output = path.copy()
    tests = []
    for version, t, j, old in decisions:
        if version:
            continue
        current = path[t]
        weight = score[j : j + 8].sum(0)
        usable = active[t] & active[j : j + 8].all(0)
        top = np.argmax(np.where(usable, weight, -1))
        pick = old
        if objects[t, current].any() or (
            weight[current] > 0 and weight[current] >= weight[top] - 1
        ):
            pick = current
        elif usable[top] and weight[top] >= weight[old] + 2:
            pick = top
        if pick != current:
            for q in range(j, j + 16):
                if not active[q, pick]:
                    break
                output[q] = pick
        tests.append((t, j, old, pick, current))
    return output, tests


def supplement(score, active, path, objects, baseline, signals, reaction):
    """Keep red cues. Fill quiet gaps, yielding immediately to any new red cue."""
    out = baseline.copy()
    blocked = np.zeros(len(path), bool)
    for version, t, j, _ in signals:
        if not version:
            blocked[t : j + 16] = True
    available = 7
    extra = []
    for t, p in enumerate(path):
        j = t + reaction
        if t < available or p < 0 or j + 16 > len(path) or blocked[t]:
            continue
        if (path[t - 7 : t + 1] != p).any() or objects[t, p].any():
            continue
        if score[t - 7 : j + 12, p].any():
            continue
        # Give comparable third-party views the same chance as a participant.
        weight = score[j : j + 12].sum(0)
        usable = active[t] & active[j : j + 12].all(0)
        pick = int(np.argmax(np.where(usable, weight, -1)))
        if not usable[pick] or weight[pick] < 6:
            continue
        extra.append((2, t, j, pick))
        available = j + 32
        for q in range(j, j + 16):
            if blocked[t : q + 1].any() or not active[q, pick]:
                break
            out[q] = pick
    return out, extra


def match(root, work, mid):
    trace = np.load(work / f"{mid}.views.npz")
    df = pd.read_csv(root / "rerun/samples.csv")
    df = df[df.match == mid]
    start = df.vod_s.iloc[0]
    path = df.slot.to_numpy() - 1
    n = len(path)
    hud = np.load(work / f"{mid}.hud.npy")
    deaths = pd.read_csv(root / "rerun/deaths.csv")
    deaths = deaths[deaths.match == mid].copy()
    check = pd.read_csv(root / "rerun/check30.csv")
    review = set(check[(check.match == mid) & (check.flag == "review")].tick)
    data, need, dist, objects, active, tick, cue, pos, hidden = [
        trace[k][:n]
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
    hits = trace["pvp"]
    active = active & ~hidden
    view = visible(need, dist)
    # Score the same pair on camera only when both sides are geometrically framed.
    dmg = pressure(hits, tick, 32)
    score, framed = contest(view, active, dmg, data)
    coverage = score > 0
    old = cue.astype(bool)
    eligible = np.arange(n) < min(n, len(trace["tick"]) - 80)  # 20 s ingest lead
    paths, decisions = propose(score, active, path, objects, old)
    rerank, checks = same_triggers(score, active, path, objects, decisions)
    plus, extra = supplement(score, active, path, objects, paths[0], decisions, 4)
    tracks = [path, *paths, rerank, plus]
    labels = ["obs", "old", "new", "rerank", "plus"]
    ind = np.arange(n)
    good = (path >= 0) & eligible
    rolls = []
    for delay in (2, 4, 8):
        sim, signals = (
            (paths, decisions)
            if delay == 4
            else propose(score, active, path, objects, old, delay)
        )
        other, _ = same_triggers(score, active, path, objects, signals)
        augmented, _ = supplement(score, active, path, objects, sim[0], signals, delay)
        for tag, lane in zip(labels, [path, *sim, other, augmented]):
            rolls.append(
                {
                    "match": mid,
                    "delay": delay / 4,
                    "method": tag,
                    "known": good.sum(),
                    "paired": (coverage[ind, lane] & good).sum(),
                    "changes": ((lane != path) & good).sum(),
                    "lost": (coverage[ind, path] & ~coverage[ind, lane] & good).sum(),
                    "gained": (~coverage[ind, path] & coverage[ind, lane] & good).sum(),
                }
            )
    paired = []
    for t, j, first, second, current in checks:
        row = {
            "match": mid,
            "signal": start + t / 4,
            "initial": current + 1,
            "baseline": first + 1,
            "picked": second + 1,
        }
        for tag, lane in zip(labels, tracks):
            for suffix, a in [("full", 0), ("late", 10)]:
                # Last 1.5 s has no hits or geometry in the reranker input.
                times = np.arange(j + a, j + 16)
                row[tag + "_" + suffix] = (
                    coverage[times, lane[times]].sum() / 4
                    if good[times].all()
                    else None
                )
        paired.append(row)
    proposal = []
    for version, t, j, k in decisions + extra:

        def diff(a, b, j=j, version=version):
            times = np.arange(j + a, j + b)
            if not (good[times]).all():
                return None
            lane = plus if version == 2 else paths[version]
            ref = paths[0] if version == 2 else path
            return (
                int(coverage[times, lane[times]].sum())
                - int(coverage[times, ref[times]].sum())
            ) / 4

        proposal.append(
            {
                "match": mid,
                "version": ["old", "new", "extra"][version],
                "time": start + t / 4,
                "slot": k + 1,
                "recorded": path[t] + 1,
                "difference": diff(0, 16),
                "future": diff(10, 16),
                "existing_action": bool(coverage[t, path[t]]),
            }
        )
    switch = []
    for t, before, after in cuts(path):
        ix = np.arange(t, min(n, t + 16))
        if len(ix) != 16:
            continue
        gain = float(coverage[ix, after].mean() - coverage[ix, before].mean()) * 4
        switch.append(
            {
                "match": mid,
                "vod_s": start + t / 4,
                "before": before + 1,
                "after": after + 1,
                "gain": gain,
                "before_alive": active[t, before],
                "new_object": objects[t, after].any(),
                "old_slot_near": bool(old[max(t - 8, 0) : t + 9, after].any()),
                "new_slot_near": any(
                    version == 1 and k == after and abs(j - t) <= 8
                    for version, _, j, k in decisions
                ),
            }
        )
    drows = []
    for r in deaths.itertuples():
        i = int(tick.searchsorted(r.tick - 32)) - 1
        k, v, p = r.killer - 1, r.victim - 1, r.pov - 1
        times = np.arange(i - 11, i + 1)
        both = framed[times, :, k] & framed[times, :, v]
        third = both.copy()
        third[:, [k, v]] = False
        half = framed[i, :, k] & framed[i, :, v]
        others = framed[i, :, k] | framed[i, :, v]
        start_index = max(0, i - 8)
        out = {
            "match": mid,
            "vod_s": r.vod_s,
            "tick": r.tick,
            "group": r.group,
            "killer": r.killer,
            "victim": r.victim,
            "selected": p + 1,
            "actual_half": path[i] + 1,
            "close": r.group == "other" and r.cam_to_victim <= 1600,
            "review": r.tick in review,
            "selected_any": bool(p >= 0 and others[p]),
            "selected_both": bool(p >= 0 and half[p]),
            "killer_sees": half[k],
            "victim_sees": half[v],
            "third_half": third[-1].any(),
            "third_one": third[-3].any(),
            "third_duration": third.sum(0).max() / 4,
            "third_hold": bool(np.all(third[-8:], axis=0).any()),
            "hud": float(np.median(hud[start_index : i + 3])),
            "gap": int((path[start_index : i + 3] < 0).sum()),
            "fixed_both_s": both.sum(0).max() / 4,
            "third_best": third.sum(0).argmax() + 1 if third.any() else 0,
            "advantage": r.team_soul_lead,
            "personal": r.killer_soul_lead,
            "numbers": r.killer_side_near - r.victim_side_near,
            "nearby": r.nearby_deaths,
        }
        for tag, lane in zip(labels, tracks):
            observed = lane[times]
            index = observed >= 0
            out[tag + "_slot"] = lane[i] + 1
            out[tag + "_pair"] = bool(lane[i] >= 0 and half[lane[i]])
            out[tag + "_time"] = (
                index & (path[times] >= 0) & both[np.arange(len(times)), observed]
            ).sum() / 4
        out["eligible"] = bool(path[i] >= 0)
        out["known3"] = int((path[times] >= 0).sum())
        out["obj"] = objective_labels(objects, path, start_index, min(n, i + 3))
        out["action"] = int((coverage[times, path[times]] & (path[times] >= 0)).sum())
        for fov in (53, 63, 73):
            for count in (1, 2, 3):
                test = (need[i, p, [k, v], :] <= fov / 2).sum(-1)
                out[f"v{fov}_{count}"] = bool(
                    p >= 0 and ((test >= count) & (dist[i, p, [k, v]] <= 25)).any()
                )
        for delta in [-4, -2, 0, 2, 4]:
            actual = path[i + delta] if 0 <= i + delta < n else -1
            out[f"shift{delta}"] = bool(actual >= 0 and others[actual])
        drows.append(out)
    # Local pressure includes both ends. Distant pressure counts damage RECEIVED,
    # never the same exchange twice. Preserve the threshold used for sensitivity.
    wide = pressure(hits, tick, 128)
    incoming = wide.sum(1)
    outgoing = wide.sum(2)
    delta = np.linalg.norm(pos - pos[ind, path, None], axis=-1)
    foes = (path[:, None] < 6) != (np.arange(12) < 6)
    quiet = (path >= 0) & (
        ~active[ind, path]
        | ~(((delta <= 16) & (((incoming + outgoing) > 0) | (active & foes))).any(1))
    )
    quietrows = []
    for variant, amount, threshold, fraction in [
        ("received", incoming, 400, 0.2),
        ("either", np.maximum(incoming, outgoing), 400, 0.2),
        ("light", incoming, 300, 0.15),
        ("heavy", incoming, 500, 0.25),
    ]:
        far = (
            (delta > 30) & (amount >= threshold) & (amount >= data[:, :, 7] * fraction)
        )
        for a, b, yes in spans(quiet & far.any(axis=1)):
            if not yes or b - a < 8:
                continue
            j = (a + b) // 2
            focus = (amount[j] * far[j]).argmax()
            pair = wide[j, :, focus] + wide[j, focus, :]
            partner = pair.argmax()
            nearby = deaths[np.abs(deaths.tick - tick[j]) <= 384]
            lethal = any(
                np.linalg.norm(pos[j, focus] - pos[j, v - 1]) <= 16
                for v in nearby.victim
            )
            involved = any(v - 1 in (focus, partner) for v in nearby.victim)
            ix = np.arange(a, b)
            pair_frames = framed[ix, :, focus] & framed[ix, :, partner]
            best = pair_frames.sum(0).argmax()
            quietrows.append(
                {
                    "match": mid,
                    "variant": variant,
                    "vod_s": start + a / 4,
                    "seconds": (b - a) / 4,
                    "camera": path[j] + 1,
                    "slot": focus + 1,
                    "other": partner + 1,
                    "damage": int(amount[j, focus]),
                    "ratio": round(
                        float(amount[j, focus] / max(1, data[j, focus, 7])), 3
                    ),
                    "lethal": lethal,
                    "involved": involved,
                    "obj": objective_labels(objects, path, a, b),
                    "hud": float(np.median(hud[ix])),
                    "gap": int((path[max(0, a - 4) : b + 4] < 0).sum()),
                    "stable": len(set(path[ix])) == 1,
                    "available": pair_frames.sum(0).max() / 4,
                    "best": best + 1 if pair_frames.any() else 0,
                    "actual": (pair_frames[np.arange(len(ix)), path[ix]]).sum() / 4,
                    "old": (pair_frames[np.arange(len(ix)), paths[0][ix]]).sum() / 4,
                    "new": (pair_frames[np.arange(len(ix)), paths[1][ix]]).sum() / 4,
                    "plus": (pair_frames[np.arange(len(ix)), plus[ix]]).sum() / 4,
                }
            )
    return rolls, proposal, switch, drows, quietrows, paired


def objective_labels(objects, path, a, b):
    ix = np.arange(a, b)
    found = (objects[ix, path[ix]] & (path[ix, None] >= 0)).any(0)
    return (
        "+".join(
            tag
            for tag, yes in zip(["Walker", "MidBoss", "Patron", "Urn"], found)
            if yes
        )
        or "-"
    )


def run(root, work):
    out = []
    for mid in IDS:
        out.append(match(root, work, mid))
    for name, packs in zip(
        ["rolls", "proposals", "switches", "events", "pressure", "paired"], zip(*out)
    ):
        pd.DataFrame([item for pack in packs for item in pack]).to_csv(
            work / f"{name}.csv", index=False
        )


if __name__ == "__main__":
    import sys

    run(*map(Path, sys.argv[1:]))
