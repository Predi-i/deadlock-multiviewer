"""Audit fixed offers against the last pre-death bins and manual intervention."""

import sys
from pathlib import Path

import numpy as np
import pandas as pd
from dlns_compare import contest, pressure
from dlns_geometry import visible
from dlns_plan import count, delayed, event_windows


def transitions(lane):
    return (
        np.flatnonzero((lane[1:] >= 0) & (lane[:-1] >= 0) & (lane[1:] != lane[:-1])) + 1
    )


def cuts_outcomes(route, ticks, d, active_contact):
    # All adjacent known-to-known switches, including simulated returns.
    # Outcome is neither required to define the switch nor inferred from camera orientation.
    cuts = transitions(route)
    cuts = cuts[cuts + 24 < len(route)]
    delta = d.tick.to_numpy()[None, :] - ticks[cuts, None]
    soon = (delta > 0) & (delta <= 384)
    player = route[cuts, None] + 1
    win = (soon & (player == d.killer.to_numpy())).any(1)
    loss = (soon & (player == d.victim.to_numpy())).any(1)
    quiet = ~active_contact[cuts, route[cuts]]
    return {
        "test_cuts": len(cuts),
        "kill6": win.sum(),
        "death6": loss.sum(),
        "quiet_cuts": quiet.sum(),
        "quiet_kill6": (quiet & win).sum(),
    }


def until_input(path, offers, active, delay=4):
    # Recorded changes proxy an operator input. Never override a pending manual
    # cut, bridge an unknown sample, or assume a four-second automatic return.
    route = path.copy()
    accepted = 0
    for t, k in offers:
        j = t + delay
        if path[t] < 0 or (path[t : j + 1] != path[t]).any() or not active[j, k]:
            continue
        accepted += 1
        for q in range(j, len(path)):
            if path[q] != path[t] or not active[q, k]:
                break
            route[q] = k
    return route, accepted


def close_view(pair, lane, at):
    slots = lane[at]
    same = (slots == slots[:, -1, None]).all(1)
    framed = (slots >= 0) & np.take_along_axis(pair, slots[..., None], axis=2)[..., 0]
    return framed[:, -1], same & framed.all(1)


def role_of_shot(t, k, active, times, pair, d):
    # First directly credited death the shot itself could frame for >=1 s.
    # No condition on future operator recognition or net improvement.
    start = t + 4
    end = start + np.logical_and.accumulate(active[start : start + 16, k]).sum()
    seen = (pair[:, :, k] & (times >= start) & (times < end)).sum(1)
    matches = np.flatnonzero((seen >= 4) & d.direct.to_numpy())
    if not len(matches):
        return "none", 0
    row = d.iloc[matches[0]]
    role = (
        "killer"
        if k + 1 == row.killer
        else "victim"
        if k + 1 == row.victim
        else "other"
    )
    return role, int(row.tick)


def finish(
    path,
    offers,
    active,
    ticks,
    times,
    pair,
    d,
    last,
    final,
    prefer_third=False,
    respect_input=False,
):
    """Same signal times. Extend to 0.5 s after the target, capped at 7 s.
    Never use a future recorded slot to choose the target or length."""
    route = path.copy()
    choices = []
    for t, k in offers:
        _, death = role_of_shot(t, k, active, times, pair, d)
        j = t + 4
        if respect_input and (path[t : j + 1] != path[t]).any():
            continue
        stop = j + 16
        if death:
            i = np.flatnonzero(d.tick.to_numpy() == death)
            # Resolve simultaneous deaths by the first pair covered by this shot.
            i = next(
                i
                for i in i
                if d.direct[i]
                and (
                    pair[i, :, k]
                    & (times[i] >= j)
                    & (
                        times[i]
                        < j + np.logical_and.accumulate(active[j : j + 16, k]).sum()
                    )
                ).sum()
                >= 4
            )
            stop = min(j + 28, max(stop, ticks.searchsorted(death + 32)))
            if prefer_third:
                # Only substitute if coverage is comparable and the last bin
                # remains framed. Prefer neither member of the pair.
                u = times[i]
                release = j + np.logical_and.accumulate(active[j:stop], axis=0).sum(0)
                seen = (pair[i] & (u[:, None] >= j) & (u[:, None] < release)).sum(0)
                end = final[i] & (last[i, :, None] >= j) & (last[i, :, None] < release)
                ok = (
                    active[t]
                    & end[-1]
                    & (seen >= max(4, seen[k] - 1))
                    & (end.sum(0) >= end[:, k].sum())
                )
                ok[[d.killer[i] - 1, d.victim[i] - 1, path[t]]] = False
                if ok.any() and k in (d.killer[i] - 1, d.victim[i] - 1):
                    k = int(np.where(ok, seen + end.sum(0), -1).argmax())
        choices.append((t, k))
        for q in range(j, min(stop, len(path))):
            if not active[q, k] or (respect_input and path[q] != path[t]):
                break
            route[q] = k
    return route, choices


def audit(root, cache, folder, mid, edition):
    def read(file):
        tab = pd.read_csv(file)
        return tab[tab.match == mid].reset_index(drop=True)

    s = read(root / "rerun/samples.csv")
    d = read(folder / "cases.csv").sort_values("tick").reset_index(drop=True)
    g = read(folder / "signals.csv")
    path = s.slot.to_numpy() - 1
    n = len(s)
    zero = s.vod_s.iloc[0]
    with np.load(cache / f"{mid}.views.npz") as tr:
        active = (tr["active"] & ~tr["hidden"])[:n]
        ticks = tr["tick"][:n]
        dmg = pressure(tr["pvp"], ticks, 32)
        score, framed = contest(
            visible(tr["need"][:n], tr["dist"][:n]), active, dmg, tr["data"][:n]
        )
        obj = tr["objects"][:n].any(2)
    times, pair = event_windows(ticks, d, framed)
    last = ticks.searchsorted(d.tick.to_numpy())[:, None] + np.arange(-4, 0)
    final = (
        framed[last, :, d.killer.to_numpy()[:, None] - 1]
        & framed[last, :, d.victim.to_numpy()[:, None] - 1]
    )
    full = d.known.to_numpy() & (path[last] >= 0).all(1)
    ii = np.arange(n)
    valid = path >= 0
    rows = []
    items = []
    events = []
    for tag in ["obs", "old", "plan", "neutral", "sparse"]:
        shots = g[g.method == tag].sort_values("vod_s")
        offers = [
            (round((r.vod_s - zero) * 4), r.proposed - 1) for r in shots.itertuples()
        ]
        baseline = delayed(path, offers, active, 4)
        measured = count(times, pair, baseline)
        np.testing.assert_array_equal(measured, d[tag].to_numpy() * 4)
        other, accepted = until_input(path, offers, active)
        modes = [("fixed", baseline, len(offers))]
        if tag in ("plan", "old"):
            modes += [
                ("manual", other, accepted),
                ("long", delayed(path, offers, active, 4, 24), len(offers)),
            ]
        if tag == "plan":
            for label, third, respect in [
                ("finish", False, False),
                ("witness", True, False),
                ("override", True, True),
            ]:
                route, choices = finish(
                    path,
                    offers,
                    active,
                    ticks,
                    times,
                    pair,
                    d,
                    last,
                    final,
                    third,
                    respect,
                )
                modes.append((label, route, len(choices)))
                if label == "witness":
                    witness = dict(choices)
            # Suppress only offers during sustained local PvP or a tracked objective.
            for guard in ["fight", "object", "recent"]:
                keep = [
                    (t, k) for t, k in offers if not veto(guard, t, path, score, obj)
                ]
                modes.append((guard, delayed(path, keep, active, 4), len(keep)))
        stamps = np.array([t for t, k in offers])
        for z, (t, k) in enumerate(offers):
            role, death = role_of_shot(t, k, active, times, pair, d)
            alt = witness[t] if tag == "plan" else k
            j = t + 4
            items.append(
                {
                    "edition": edition,
                    "match": mid,
                    "method": tag,
                    "vod_s": zero + t / 4,
                    "slot": k + 1,
                    "source": path[t] + 1,
                    "role": role,
                    "alternative": alt + 1,
                    "target_tick": death,
                    "lead": (death / 64 - t / 4) if death else None,
                    "pending_change": bool(
                        (path[t : j + 1] != path[t]).any()
                        and (path[t : j + 1] >= 0).all()
                    ),
                    "pending_gap": (path[t : j + 1] < 0).any(),
                    "immediate": score[j, k] > 0,
                    "local": veto("fight", t, path, score, obj),
                    "objective": veto("object", t, path, score, obj),
                    "recent": veto("recent", t, path, score, obj),
                    "gap": (t - stamps[z - 1]) / 4 if z else None,
                    "minute": int(((stamps >= t) & (stamps < t + 240)).sum()),
                    "bounced": (
                        baseline[j + 15] == k
                        and baseline[j + 16] >= 0
                        and baseline[j + 16] != k
                        and path[j + 15] == path[j + 16]
                    ),
                }
            )
        original = score[ii, path] > 0
        for mode, route, qty in modes:
            hits = count(times, pair, route) >= 4
            end, one = close_view(final, route, last)
            cuts = transitions(route)
            action = score[ii, route] > 0
            rows.append(
                dict(
                    edition=edition,
                    match=mid,
                    method=tag,
                    mode=mode,
                    offers=qty,
                    cuts=len(cuts),
                    **cuts_outcomes(route, ticks, d, score > 0),
                    comparable=d.known.sum(),
                    hits=(hits & d.known).sum(),
                    full=full.sum(),
                    last=(end & full).sum(),
                    held=(one & full).sum(),
                    both=(hits & end & full).sum(),
                    lost=(valid & original & ~action).sum() / 4,
                    gained=(valid & ~original & action).sum() / 4,
                    off_object=(obj[ii, path] & ~obj[ii, route] & valid).sum() / 4,
                )
            )
            if mode == "fixed" or (
                tag == "plan" and mode in ("witness", "finish", "override", "long")
            ):
                for i in np.flatnonzero(full):
                    events.append(
                        {
                            "edition": edition,
                            "match": mid,
                            "method": tag,
                            "mode": mode,
                            "vod_s": d.vod_s[i],
                            "hit": hits[i],
                            "last": end[i],
                            "held": one[i],
                            "possible_last": final[i, -1].any(),
                            "possible_held": final[i].all(axis=0).any(),
                            "slot": route[last[i, -1]] + 1,
                            "killer": d.killer[i],
                            "victim": d.victim[i],
                        }
                    )
    return rows, items, events


def veto(guard, t, path, score, obj):
    p = path[t]
    if guard == "object":
        return obj[t, p]
    if guard == "recent":
        return bool((path[max(0, t - 8) : t] != p).any())
    if guard != "fight":
        raise ValueError(guard)
    return bool(
        t >= 3
        and (path[t - 3 : t + 1] == p).all()
        and (score[t - 3 : t + 1, p] > 0).sum() >= 3
    )


def main(root, cache, other, out):
    results = []
    for folder, work, edition in [(root, cache, 68), (other, other, 67)]:
        src = out / str(edition)
        for mid in pd.read_csv(src / "cases.csv").match.unique():
            results.append(audit(folder, work, src, mid, edition))
    for name, packs in zip(["policies", "offers", "endings"], zip(*results)):
        pd.DataFrame([row for pack in packs for row in pack]).to_csv(
            out / f"{name}.csv", index=False
        )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
