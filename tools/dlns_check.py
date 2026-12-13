"""Resample uncertain or distant selections from DLNS #68 at source cadence."""

import argparse
import csv
from pathlib import Path

import numpy as np
from dlns_join import fuse, read_track, save_csv
from dlns_watch import detect, sample, signatures


def classify(r, candidate, stable):
    if not int(r["pov"]) or candidate != int(r["pov"]) or not stable:
        return "unresolved"
    if float(r["held_s"]) < 2 or float(r["min_pair_2s"] or 0) <= 3000:
        return "short_or_near"
    if (
        r["cam_recent_dmg"]
        and float(r["cam_recent_dmg"]) == 0
        and r["enemies_max_2s"] == "0"
        and r["nearby_deaths"] == "0"
    ):
        return "review"
    return "competing_context"


def check30(root, folder):
    roi = read_track(root / "sample", "roi")
    sig = read_track(root / "names", "signature").astype("f")
    sig /= np.maximum(1, np.linalg.norm(sig, axis=1)[:, None])
    maps = {
        int(row["match"]): row
        for row in csv.DictReader((folder / "maps.csv").open(encoding="utf-8-sig"))
    }
    data = list(csv.DictReader((folder / "deaths.csv").open(encoding="utf-8-sig")))
    result = []
    for mid, m in maps.items():
        offset = round(float(m["offset_s"]) * 4)
        section = slice(offset, offset + int(m["samples"]))
        mapping = np.r_[0, np.fromstring(m["order"], sep=" ", dtype=int)]
        c, _h, g = detect(roi[section])
        # Do not train on the four seconds being checked.
        for r in data:
            if int(r["match"]) != mid:
                continue
            far = min(int(r["cam_to_victim"] or 0), int(r["cam_to_killer"] or 0)) > 3000
            if not far and int(r["pov"]):
                continue
            t = float(r["vod_s"])
            start = t - 2.5
            v = root / "shift.mp4"
            rr, _ = sample(v, start, 4, 30)
            labels = signatures(v, start, 4, 30).astype("f")
            labels /= np.maximum(1, np.linalg.norm(labels, axis=1)[:, None])
            bank = np.zeros((12, sig.shape[1]), "f")
            for i in range(12):
                mask = (
                    (c == i + 1)
                    & (g > 0.65)
                    & (np.abs(np.arange(len(c)) + offset - t * 4) > 20)
                )
                if mask.sum() >= 8:
                    b = sig[section][mask].mean(0)
                    bank[i] = b / max(0.001, np.linalg.norm(b))
            sim = labels @ bank.T
            a, hud, _ = detect(rr)
            b = np.where(
                hud
                & (sim.max(1) >= 0.62)
                & (np.diff(np.sort(sim, axis=1)[:, -2:], axis=1)[:, 0] >= 0.08),
                sim.argmax(1) + 1,
                0,
            )
            p, mode = fuse(a, b)
            pov = mapping[p]
            live = pov[60:75]
            common = np.bincount(live, minlength=13)
            candidate = int(common.argmax()) if max(common) >= 12 else 0
            stable = int(candidate > 0 and (pov[15:105] == candidate).sum() >= 81)
            result.append(
                {
                    "match": mid,
                    "tick": r["tick"],
                    "vod_s": t,
                    "original": int(r["pov"]),
                    "far": int(far),
                    "stable_30hz": candidate,
                    "agree_30hz": int((mode[60:75] == "both").sum()),
                    "stable_3s": stable,
                    "flag": classify(r, candidate, stable),
                }
            )
        print(mid, len(result), flush=True)
    save_csv(folder / "check30.csv", result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    check30(args.root, args.output)
