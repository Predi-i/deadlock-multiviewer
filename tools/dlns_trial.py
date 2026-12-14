"""Pack anonymous projected POV traces into a standalone operator rehearsal."""

import argparse
import json
from pathlib import Path

import numpy as np
from dlns_cuts import offers, play
from dlns_geometry import norm
from dlns_operator import transitions
from dlns_rank import prepare
from threadpoolctl import threadpool_limits


def project(z, ctx):
    n = len(ctx["path"])
    forward = norm(z["look"][:n])
    origin = z["cam"][:n]
    right = norm(np.cross(forward, [0, 1, 0]))
    up = np.cross(right, forward)
    pos = z["pos"][:n].copy()
    pos[:, :, 1] += 0.55
    delta = pos[:, None] - origin[:, :, None]

    def dot(axis):
        return np.einsum("nkij,nkj->nki", delta, axis)

    depth = dot(forward)
    scale = np.maximum(0.1, depth) * np.tan(np.deg2rad(31.5))
    x = 0.5 + dot(right) / scale * 9 / 32
    y = 0.5 - dot(up) / scale / 2
    mask = ctx["framed"].copy() & (depth > 0)
    mask[:, np.arange(12), np.arange(12)] = False
    table = [[[] for _ in range(12)] for _ in range(n)]
    for i, k, a in zip(*np.nonzero(mask), strict=True):
        table[i][k].append(
            [
                int(a),
                int(np.clip(round(1000 * x[i, k, a]), 0, 1000)),
                int(np.clip(round(1000 * y[i, k, a]), 0, 1000)),
                round(depth[i, k, a]),
            ]
        )
    return table


def samples(folder, mid, rng):
    c = {}
    _, _, _, base, n = prepare(folder, folder, mid, context=c)
    methods = offers(c, base)
    with np.load(folder / f"{mid}.views.npz") as z:
        projection = project(z, c)
        health = np.where(c["active"], z["data"][:n, :, 6], -1).astype(int).tolist()
    d = c["audit_inputs"][0]
    clips = []
    for mode in ["window", "muted", "recorded"]:
        if mode == "recorded":
            picks = [(i - 4, c["path"][i]) for i in transitions(c["path"])]
        else:
            _, takes = play(c, methods[mode], 4, 24, 4)
            picks = [(j - 4, k) for j, k in takes]
        rng.shuffle(picks)
        for t, k in picks:
            p = c["path"][t]
            if (
                t < 12
                or t + 32 >= n
                or p < 0
                or p == k
                or not c["active"][t - 8 : t + 1, p].all()
            ):
                continue
            if not c["active"][t + 4, k]:
                continue
            at = c["tick"][t + 4]
            win = bool(
                ((d.tick > at) & (d.tick <= at + 384) & (d.killer == k + 1)).any()
            )
            start, stop = t - 8, t + 28
            clips.append(
                {
                    "match": int(mid),
                    "at": float(c["zero"] + t / 4),
                    "edition": folder.name,
                    "mode": mode,
                    "old": int(p),
                    "target": int(k),
                    "win": win,
                    "points": projection[start:stop],
                    "hp": health[start:stop],
                    "contact": c["contact"][start:stop].astype(int).tolist(),
                }
            )
    return clips


def pack(folders, output):
    rng = np.random.default_rng(42)
    groups = []
    for f in folders:
        import pandas as pd

        for mid in pd.read_csv(f / "rerun/maps.csv").match:
            groups.append(samples(f, mid, rng))
    used = []

    def choose(modes, rounds):
        batch = []
        for _ in range(rounds):
            order = list(modes)
            rng.shuffle(order)
            for mode in order:
                for i in rng.permutation(len(groups)):
                    clip = next(
                        (
                            x
                            for x in groups[i]
                            if x["mode"] == mode
                            and not any(
                                x["match"] == m and abs(x["at"] - s) < 12
                                for m, s in used
                            )
                        ),
                        None,
                    )
                    if clip:
                        used.append((clip["match"], clip["at"]))
                        batch.append(clip)
                        break
        rng.shuffle(batch)
        return batch

    data = {
        "operate": choose(["window", "muted"], 4),
        "predict": choose(["window", "muted", "recorded"], 5),
    }
    if len(data["operate"]) != 8 or len(data["predict"]) != 15:
        raise ValueError("insufficient disjoint clips")
    template = Path(__file__).with_name("dlns_trial.html").read_text(encoding="utf-8")
    marker = "/*DATA*/ null"
    if template.count(marker) != 1:
        raise ValueError("trial payload marker missing")
    output.write_text(
        template.replace(marker, json.dumps(data, separators=(",", ":"))),
        encoding="utf-8",
    )
    print(output, output.stat().st_size, "bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("folders", type=Path, nargs="+")
    args = parser.parse_args()
    with threadpool_limits(limits=1):
        pack(args.folders, args.output)
