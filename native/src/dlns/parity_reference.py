"""In-memory oracles for the ignored Rust DLNS comparison. No research file writes."""

import argparse
import json
import sys
from pathlib import Path

import numpy as np
import pandas as pd
from threadpoolctl import threadpool_limits

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools"))

from dlns_cuts import benchmark, offers, play, reveal
from dlns_plan import event_windows, schedule
from dlns_rank import features, prepare
from dlns_window import exchanges, grade, select


def synthetic():
    """Overlapping deaths, a broken shot, a current objective and a separate trade."""
    tick = 1 + np.arange(94) * 16
    active = np.ones((len(tick), 12), bool)
    active[10, 2] = False
    active[23:, 7] = False
    active[26:, 8] = False
    active[57:, 11] = False
    frame = np.broadcast_to(np.eye(12, dtype=bool), (len(tick), 12, 12)).copy()
    frame[8:26, 1, [7, 8]] = True
    frame[8:26, 2:4, 1] = True
    frame[8:26, 2:4, 7:9] = True
    frame[10:20, 4, [5, 9]] = True
    frame[40:57, 6, [0, 11]] = True
    frame &= active[:, :, None] & active[:, None, :]
    obj = np.zeros_like(active)
    obj[:3, 0] = True
    path = np.zeros(len(tick), int)
    path[2] = -1
    path[4:6] = 3
    hits = np.array([
        [161, 1, 7, 120, 1000],
        [200, 5, 9, 301, 1000],
        [349, 1, 7, 352, 1000],
        [514, 4, 11, 99, 1500],
    ])
    # The reference DataFrame uses one-based slots and the raw event tick.
    deaths = pd.DataFrame(dict(tick=[358, 417, 901], killer=[2, 2, 1], victim=[8, 9, 12]))
    killer, victim = deaths.killer.to_numpy() - 1, deaths.victim.to_numpy() - 1
    times, pair = event_windows(tick, deaths, frame)
    last = tick.searchsorted(deaths.tick.to_numpy())[:, None] + np.arange(-4, 0)
    final = frame[last, :, killer[:, None]] & frame[last, :, victim[:, None]]
    direct = np.ones(len(deaths), bool)
    _, _, contact = features(
        tick, np.ones((len(tick), 12, 10)), hits, active, frame,
        np.zeros((len(tick), 12, 3)), obj, deaths, direct, times, pair, last, final
    )
    ctx = dict(tick=tick, active=active, path=path, hits=hits, obj=obj, framed=frame,
               times=times, pair=pair, last=last, final=final,
               killer=killer, victim=victim, contact=contact)
    return ctx, deaths.tick.to_numpy()


def ratings(ctx):
    """Expose the score just before select(). Cross-check against unmodified offers()."""
    r, valid = grade(ctx, neutral=4)
    q = exchanges(ctx)
    discount = np.zeros_like(r)
    for y, k in zip(ctx["last"], ctx["killer"], strict=True):
        ids = np.arange(max(0, y[-1] - 27), min(len(r), y[-1] - 3))
        discount[ids, k] = 2 + 2 * (~ctx["contact"][ids + 4, k])
    return ((r, 6), (r + 6 * q, 8), (r + 5 * q - discount, 7)), valid


def selection(ctx, scores, valid, cost, horizon):
    """Report the pre-budget action too, including deferred and rejected starts."""
    values = np.where(valid, scores, -1e6)
    best = values.argmax(1)
    i = np.arange(len(scores))
    gain = values[i, best, None] - scores - cost - 4 * ctx["obj"][i]
    take = np.stack([schedule(v, horizon) for v in gain.T], axis=1)
    path = ctx["path"][i]
    proposed = np.where((path >= 0) & take[i, path], best, -1)
    dispatched = select(ctx, scores, valid, cost, horizon=horizon)
    return proposed, dict(dispatched)


def masks(matrix):
    return matrix.astype(int) @ (1 << np.arange(12))



def fixture(ctx, direct_ticks, match):
    tick = ctx["tick"]
    if len(tick) < 80 or not (np.diff(tick) == 16).all():
        raise ValueError("need uninterrupted 4 Hz samples")
    n = len(tick) - 79
    rows, valid = ratings(ctx)
    oracle = offers(ctx, {"old": [], "plan": []})
    methods = []
    for name, (scores, cost) in zip(("window", "mix", "muted"), rows, strict=True):
        plans = []
        for horizon in (40, 28):
            raw, budgeted = selection(ctx, scores, valid, cost, horizon)
            if horizon == 40 and list(budgeted.items()) != [
                (i, k) for i, k, _ in oracle[name]
            ]:
                raise ValueError(f"{name}: instrumentation changed the oracle")
            # Research schedule() pads the right edge with zeros. Never
            # treat a proposal outside the common, fully observable prefix
            # as a successful comparison (or make Rust synthesize a tail).
            tail = [(int(tick[t]), int(k + 1)) for t, k in budgeted.items() if t >= n]
            if match and tail:
                print(f"{match} {name} h={horizon}: outside common prefix "
                      f"(tick, 1-based slot): {tail}", file=sys.stderr)
            dispatch = [[t, k] for t, k in budgeted.items() if t < n]
            plans.append(dict(proposed=raw[:n].tolist(), sent=dispatch))
        methods.append(dict(scores=scores[:n].tolist(), plans=plans))
    # Lossless run-length encoding relative to the 16-tick grid. No observer
    # selections appear in the samples or events.
    frames = []
    for a, f, o in zip(
        masks(ctx["active"]), masks(ctx["framed"]), masks(ctx["obj"]), strict=True
    ):
        row = [int(a), f.tolist(), int(o)]
        if frames and frames[-1][1:] == row:
            frames[-1][0] += 1
        else:
            frames.append([1, *row])
    kills = np.column_stack((direct_ticks, ctx["killer"], ctx["victim"]))
    return dict(
        match_id=match,
        start=int(tick[0]),
        frames=frames,
        hits=ctx["hits"].tolist(),
        kills=kills.tolist(),
        current=ctx["path"][:n].tolist(),
        valid=masks(valid)[:n].tolist(),
        methods=methods,
    )


def summarize(ctx, evaluate, data, score_file):
    """Grade the exact emitted vectors Rust must reproduce against separate labels."""
    mid = data["match_id"]
    saved = pd.read_csv(score_file) if score_file else None
    oracle = offers(ctx, {"old": [], "plan": []})
    for name, method in zip(("window", "mix", "muted"), data["methods"], strict=True):
        seq = [(i, k, False) for i, k in method["plans"][0]["sent"]]
        complete = oracle[name]
        if seq != [event for event in complete if event[0] < len(data["current"])]:
            raise ValueError(f"{name}: mismatch on the complete-input prefix")
        rows, _ = benchmark(ctx, seq, evaluate)
        scores = pd.DataFrame(rows)
        if saved is not None:
            # The frozen CSV measures the entire original oracle, including
            # any padded tail. Keep that cross-check independent and strict;
            # metrics printed below are ONLY for the Rust-tested prefix.
            baseline = scores
            if len(complete) != len(seq):
                full_rows, _ = benchmark(ctx, complete, evaluate)
                baseline = pd.DataFrame(full_rows)
            expected = saved[(saved.match == mid) & (saved.method == name)]
            fields = ["delay", "hold", "second"]
            a = expected.set_index(fields).sort_index()
            b = baseline.set_index(fields).sort_index()
            pd.testing.assert_frame_equal(
                a[b.columns], b, check_dtype=False, check_exact=True
            )
        lane, taken = play(ctx, seq, 4, 24, 4)
        switches = list(reveal(ctx, taken, lane))
        won = sum(int(s[2]) for s in switches)
        print(
            f"{mid} {name}: compared offers={len(seq)}/{len(complete)}; "
            f"joint={scores.joint.mean()}/{scores.full.iloc[0]}; "
            f"trade={scores.trade.mean()}/{scores.trades.iloc[0]}; "
            f"scorer at nominal take={won}/{len(switches)}",
            file=sys.stderr,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, help="fitted edition folder")
    parser.add_argument("--match", type=int)
    parser.add_argument("--scores", type=Path, help="optional frozen cuts scores.csv")
    args = parser.parse_args()
    with threadpool_limits(limits=1):
        if args.root is not None and args.match:
            ctx = {}
            evaluate, *_ = prepare(args.root, args.root, args.match, context=ctx)
            deaths, *_, direct = ctx["audit_inputs"]
            data = fixture(ctx, deaths.tick.to_numpy()[direct], args.match)
            summarize(ctx, evaluate, data, args.scores)
        elif args.root is None and args.match is None:
            data = fixture(*synthetic(), 0)
        else:
            parser.error("supply both --root and --match, or neither for synthetic")
        print(json.dumps(data, separators=(",", ":"), allow_nan=False))


if __name__ == "__main__":
    main()
