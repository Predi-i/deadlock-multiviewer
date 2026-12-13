"""Fit a contiguous VOD excerpt to the two DLNS #67 NA finals replays."""

import sys
from pathlib import Path

import numpy as np
from dlns_join import align, detect, events, fuse, label_scores, save_csv


def read(folder, key):
    blocks = []
    first = None
    length = 0
    for p in sorted(folder.glob("*.npz")):
        with np.load(p) as part:
            if first is None:
                first = int(part["start"])
            if int(part["hz"]) != 4 or int(part["start"]) * 4 != first * 4 + length:
                raise ValueError("missing block")
            blocks.append(part[key])
            length += len(blocks[-1])
    return first, np.concatenate(blocks)


def fit(root):
    first, roi = read(root / "sample", "roi")
    other, sig = read(root / "names", "signature")
    if first != other or len(sig) != len(roi):
        raise ValueError("incomplete name track")
    samples = []
    deaths = []
    maps = []
    for mid in [147787526, 147812257]:
        rows, duration = events(root, mid)
        start, order, strength, rho = align(roi, rows, duration)
        if rho < 0.85:
            raise ValueError("weak timer agreement")
        for side in [0, 6]:
            slots = order[side : side + 6]
            if (slots == 0).sum() == 1:
                slots[slots == 0] = next(
                    iter(set(range(side + 1, side + 7)) - set(slots))
                )
        if sorted(order) != list(range(1, 13)):
            raise ValueError("ambiguous slots")
        span = slice(start, start + duration * 4)
        colors, hud, margin = detect(roi[span])
        names = label_scores(sig[span], colors, margin, hud)
        picks, mode = fuse(colors, names)
        live = np.r_[0, order][picks]
        zero = first + start / 4
        maps.append(
            {
                "match": mid,
                "offset_s": zero,
                "duration": duration,
                "rho": rho,
                "slots": " ".join(map(str, order)),
                "weak": int((strength < 0.45).sum()),
                "known": (live > 0).sum(),
            }
        )
        samples.extend(
            {"match": mid, "vod_s": zero + i / 4, "slot": slot, "source": mode[i]}
            for i, slot in enumerate(live)
        )
        deaths.extend(
            {
                "match": mid,
                "tick": round(t * 64),
                "vod_s": zero + t,
                "killer": k,
                "victim": v,
            }
            for t, v, k, *_ in rows
        )
    out = root / "rerun"
    out.mkdir(exist_ok=True)
    for name, rows in [("maps", maps), ("samples", samples), ("deaths", deaths)]:
        save_csv(out / (name + ".csv"), rows)


if __name__ == "__main__":
    fit(Path(sys.argv[1]))
