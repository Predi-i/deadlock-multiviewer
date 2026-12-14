"""Paired manual cuts and reveal risk on the recorded DLNS tracks."""

import argparse
from pathlib import Path

import numpy as np
import pandas as pd
from dlns_operator import close_view, transitions
from dlns_plan import count
from dlns_rank import run_length
from dlns_window import SCENARIOS, exchanges, grade, maps, select, sources
from threadpoolctl import threadpool_limits

# One preparation and one follow-up, three seconds apart. No extension
# of the original exposure just for requesting a second angle.
GAP = 12
BEFORE = 22
DELAYS = (2, 4, 6, 8)


def potential(ctx):
    """Cases that no one POV could carry, even before applying cue constraints."""
    for x, p, y, f in zip(
        ctx["times"], ctx["pair"], ctx["last"], ctx["final"], strict=True
    ):
        if not f[-1].any() or ((p.sum(0) >= 4) & f[-1]).any():
            continue
        t = int(y[-1] + 1 - BEFORE)
        if t < 0 or t + 32 > len(ctx["path"]):
            continue
        yield t, x, p, y, f


def chains(ctx):
    """Require both POVs to be useful and credit only their actual exposure."""
    result = {}
    life = run_length(ctx["active"])
    for t, x, p, y, f in potential(ctx):
        start = ctx["path"][t]
        if start < 0 or ctx["obj"][t, start]:
            continue
        # A first take at +2s still precedes every setup bin. A second at
        # +3.5..5s precedes the final sample. Enforce continuous availability.
        eligible = life[t] >= BEFORE
        candidates = (p.sum(0) >= 1) & eligible
        second = f[-1] & eligible
        if not candidates.any() or not second.any():
            continue
        success = np.zeros((12, 12), int)
        for delay in DELAYS:
            split = t + GAP + delay
            early = p[x < split].sum(0)
            late = p[x >= split].sum(0)
            success += (early[:, None] + late[None, :] >= 4) & (early[:, None] >= 1)
        valid = candidates[:, None] & second[None, :] & (success >= 3)
        score = success * 10 + f.sum(0)[None, :] + (np.arange(12) == start)[:, None] * 2
        if valid.any():
            a, b = np.unravel_index(np.where(valid, score, -1).argmax(), valid.shape)
            if a != start and ctx["contact"][t, start]:
                continue
            result[t] = (int(a), int(b))
    return result


def insert(ctx, offers):
    """Reserve room at cue time. Never use future decisions from the recording."""
    actions = dict(offers)
    pairs = chains(ctx)
    out = []
    free = 0
    for t in sorted(actions.keys() | pairs.keys()):
        if t < free:
            continue
        recent = sum(i > t - 240 for i, _, _ in out)
        if recent >= 3:
            continue
        if t in actions:
            out.append((t, actions[t], False))
            free = t + 32
        else:
            a, b = pairs[t]
            first = ctx["path"][t] != a
            if recent + 1 + int(first) > 3:
                continue
            if first:
                out.append((t, a, False))
            out.append((t + GAP, b, True))
            free = t + 32
    return out


def play(ctx, seq, d, h, d2, *, manual=False):
    """Two independent reaction times. The original slot returns at the old deadline."""
    lane = ctx["path"].copy()
    executed = []
    for i, (t, k, follow) in enumerate(seq):
        origin = t - GAP if follow else t
        j = t + (d2 if follow else d)
        end = min(len(lane), origin + d + h)
        if manual:
            p = ctx["path"][origin]
            changes = np.flatnonzero(ctx["path"][origin:end] != p)
            if p < 0:
                continue
            if len(changes):
                end = origin + int(changes[0])
        if follow:
            prev = seq[i - 1] if i else None
            if prev is not None and prev[0] == origin:
                required = prev[1]
            else:
                required = ctx["path"][origin]
            check = t if prev is not None and prev[0] == origin else origin
            if j >= end or np.any(lane[check:j] != required):
                continue
        if j >= end or not ctx["active"][j, k]:
            continue
        if lane[j] != k:
            executed.append((j, k))
        for q in range(j, end):
            if not ctx["active"][q, k]:
                break
            lane[q] = k
    return lane, executed


def offers(ctx, base):
    r, ok = grade(ctx, neutral=4)
    q = exchanges(ctx)

    def single(a):
        return [(t, k, False) for t, k in a]

    window = select(ctx, r, ok, 6)
    mix = select(ctx, r + 6 * q, ok, 8)
    # Discount predictable switches onto a scorer before contact. Preserve
    # either endpoint if it has the only usable angle. No made-up decoys.
    discount = np.zeros_like(r)
    for y, k in zip(ctx["last"], ctx["killer"], strict=True):
        ids = np.arange(max(0, y[-1] - 27), min(len(r), y[-1] - 3))
        discount[ids, k] = 2 + 2 * (~ctx["contact"][ids + 4, k])
    muted = select(ctx, r + 5 * q - discount, ok, 7)
    return {
        "recorded": [],
        "old": single(base["old"]),
        "plan": single(base["plan"]),
        "window": single(window),
        "two": insert(ctx, window),
        "mix": single(mix),
        "muted": single(muted),
        "both": insert(ctx, muted),
    }


def reveal(ctx, cuts, lane):
    """Proxies on real or simulated changes. The incoming player may also die."""
    d = ctx["audit_inputs"][0]
    time = d.tick.to_numpy()
    seen = ctx["contact"]
    # A possible episode must actually be framed from the incoming camera.
    times, pair = ctx["audit_inputs"][2:4]
    for j, k in cuts:
        if j + 24 >= len(seen):
            continue
        hit = (time > ctx["tick"][j]) & (time <= ctx["tick"][j + 24])
        won = ((d.killer.to_numpy() == k + 1) & hit).any()
        lost = ((d.victim.to_numpy() == k + 1) & hit).any()
        # Stop at the next actual program change or unknown sample.
        switches = np.flatnonzero(lane[j : j + 24] != k)
        end = j + (int(switches[0]) if len(switches) else 24)
        framed = (pair[hit, :, k] & (times[hit] >= j) & (times[hit] < end)).sum(1) >= 4
        yield (j, k, won, lost, framed.any(), not seen[j, k])


def benchmark(ctx, seq, evaluate):
    fixed = [(t, k) for t, k, _ in seq]
    _, full, times, pair, last, final, *_ = ctx["audit_inputs"]
    rows = []
    hits = []
    for d, h in SCENARIOS:
        paired = any(f for _, _, f in seq)
        for d2 in DELAYS if paired else [4]:
            lane, taken = play(ctx, seq, d, h, d2)
            result = evaluate(fixed, d, h, route=lane)
            for key in ["matched", "offers"]:
                del result[key]
            hits.append(
                (count(times, pair, lane) >= 4) & close_view(final, lane, last)[0]
            )
            rows.append(
                dict(
                    delay=d / 4,
                    hold=h / 4,
                    second=d2 / 4,
                    offers=len(seq),
                    follow=sum(int(f) for _, _, f in seq),
                    taken=len(taken),
                    **result,
                )
            )
            if not paired:
                for other in (2, 6, 8):
                    rows.append({**rows[-1], "second": other / 4})
                    hits.append(hits[-1])
    return rows, np.sum(hits, 0)[full]


def split_possible(times, pair, last, final):
    """Generous ceiling: arbitrary cut time, ignoring reaction, availability and cost."""
    finish = final[:, -1]
    best = np.zeros(len(pair), int)
    for delta in range(14):
        prefix = times < (last[:, -1, None] - delta)
        early = (pair & prefix[:, :, None]).sum(1).max(1)
        late = (pair & ~prefix[:, :, None]).sum(1)
        best = np.maximum(best, early + np.where(finish, late, 0).max(1))
    return (best >= 4) & finish.any(1)


def study(folders, out):
    out.mkdir(exist_ok=True, parents=True)
    stats, actions, events, overrides = [], [], [], []
    for edition, mid, c, ev, base, n in maps(folders):
        d, full, times, pair, last, final, *_ = c["audit_inputs"]
        possible = split_possible(times, pair, last, final)
        for name, seq in offers(c, base).items():
            meta = {"edition": edition, "match": mid, "method": name}
            rows, hits = benchmark(c, seq, ev)
            stats.extend({**meta, **r} for r in rows)
            strict, used = play(c, seq, 4, 24, 4, manual=True)
            overrides.append(
                dict(
                    **meta,
                    taken=len(used),
                    **ev([(t, k) for t, k, _ in seq], route=strict),
                )
            )
            lane, takes = play(c, seq, 4, 24, 4)
            program = [(j, lane[j]) for j in transitions(lane)]
            for source, changes in [("take", takes), ("program", program)]:
                for j, k, won, lost, framed, quiet in reveal(c, changes, lane):
                    actions.append(
                        dict(
                            **meta,
                            source=source,
                            tick=c["tick"][j],
                            vod_s=c["zero"] + j / 4,
                            slot=k + 1,
                            scored=won,
                            died=lost,
                            death_setup=framed,
                            quiet=quiet,
                        )
                    )
            for ix, num in zip(np.flatnonzero(full), hits, strict=True):
                events.append(
                    dict(
                        **meta,
                        tick=d.tick[ix],
                        victim=d.victim[ix],
                        split=possible[ix],
                        vod_s=d.vod_s[ix],
                        joint32=num,
                        single=((pair[ix].sum(0) >= 4) & final[ix, -1]).any(),
                        end=final[ix, -1].any(),
                    )
                )
    for name, rows in [
        ("scores", stats),
        ("actions", actions),
        ("events", events),
        ("manual", overrides),
    ]:
        pd.DataFrame(rows).to_csv(out / (name + ".csv"), index=False)
    print(
        pd.DataFrame(stats)
        .groupby("method")[
            ["offers", "follow", "full", "joint", "held", "trade", "lost", "kill6"]
        ]
        .sum()
        / 32
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("folders", nargs="+", type=Path)
    parser.add_argument("--development", action="store_true")
    args = parser.parse_args()
    folders = args.folders
    prepared = []
    if args.development:
        prepared = sources(*folders[:3])
        folders = folders[3:]
    prepared.extend((int(f.name), f, f) for f in folders)
    with threadpool_limits(limits=1):
        study(prepared, args.out)
