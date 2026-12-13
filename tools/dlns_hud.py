"""Cross-check player HUD persistence, not a free-camera classifier."""

import subprocess
import sys
from pathlib import Path

import numpy as np
import pandas as pd


def get(path, start, length):
    cmd = [
        "ffmpeg",
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-ss",
        str(start),
        "-i",
        str(path),
        "-an",
        "-t",
        str(length),
        "-vf",
        "fps=4,scale=854:480,crop=160:32:348:440,format=gray",
        "-f",
        "rawvideo",
        "pipe:1",
    ]
    p = np.frombuffer(subprocess.check_output(cmd), np.uint8).reshape(-1, 32, 160)
    # Derivative around four bottom keycaps. Use no score or top-bar pixels.
    f = p[:, 14:31].astype("f")
    diff = np.diff(f, axis=1).reshape(len(p), -1)
    return diff / np.maximum(np.linalg.norm(diff, axis=1)[:, None], 1.0e-6)


def audit(root, work):
    m = pd.read_csv(root / "rerun/maps.csv")
    s = pd.read_csv(root / "rerun/samples.csv")
    for row in m.itertuples():
        mid = row.match
        chunks = [
            get(root / "shift.mp4", row.offset_s + j, min(600, row.duration - j))
            for j in range(0, row.duration, 600)
        ]
        vals = np.concatenate(chunks)
        assert len(vals) == row.samples
        src = s[s.match == mid].source.to_numpy()
        strong = src == "both"
        score = np.zeros(len(src))
        for phase in [0, 1]:
            test = np.arange(len(src)) // 120 % 2 == phase
            template = vals[strong & ~test].mean(0)
            score[test] = vals[test] @ (template / np.linalg.norm(template))
        print(
            mid,
            "positive",
            np.percentile(score[strong], [5, 10, 50, 90]).round(3),
            "unknown",
            np.percentile(score[src == "unknown"], [5, 10, 50, 90]).round(3),
            flush=True,
        )
        np.save(work / f"{mid}.hud.npy", score)


if __name__ == "__main__":
    audit(*map(Path, sys.argv[1:]))
