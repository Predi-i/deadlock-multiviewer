"""Build local Midtown 4 Hz fixtures for the paired Scenes preview test."""
import argparse
import csv
import json
import math
from pathlib import Path

import numpy as np


def masks(flags):
    return flags.astype(np.int32) @ (1 << np.arange(12))


def pressure(path, active):
    # The archived probe lacked lane serializer IDs. Restrict this approximation
    # to recordings with the same six initial Midtown outer Guardians.
    result = []
    previous = {}
    lanes = None
    with path.open("rb") as stream:
        for line in stream:
            if not line.startswith(b'["frame"'):
                continue
            _, tick, players, objects, *_ = json.loads(line)
            i = (tick - 1) // 16
            if i >= len(active):
                break
            if lanes is None:
                lanes = {k for kind, k, p, hp, _ in objects
                         if kind == "Guardian" and abs(p[1]) <= 2600 and hp == 5500}
                if tick != 1 or len(lanes) != 6:
                    raise ValueError(f"Unknown initial lane layout in {path}")
            current = {}
            mask = 0
            for kind, key, pos, hp, _ in objects:
                if key not in lanes or kind != "Guardian":
                    continue
                current[key] = hp
                if hp < 0 or hp >= previous.get(key, hp):
                    continue
                for player in players:
                    slot = player[0] - 1
                    if not active[i, slot]:
                        continue
                    x, y, z = (u - v for u, v in zip(pos, player[3]))
                    angle = math.radians(player[5])
                    distance = math.hypot(x, y)
                    if (0 < distance and distance**2 + z*z <= 2000**2
                            and x*math.cos(angle) + y*math.sin(angle) >= 0.8*distance):
                        mask |= 1 << slot
            if mask:
                result.append((tick, mask))
            previous = current
            if not current:
                break
    if lanes is None:
        raise ValueError(f"No archived frames in {path}")
    return result


def export(root, cache, mid, slots, edition):
    info = json.loads((root / f"{mid}.metadata.json").read_bytes())["match_info"]
    n = len(slots)
    paused = np.zeros(n, bool)
    accumulated = 0
    for p in sorted(info["match_pauses"], key=lambda a: a["game_time_s"]):
        duration = int(p["pause_duration_s"])
        if duration:
            start = accumulated + int(p["game_time_s"])
            paused[max(0, 4*(start-3)):4*(start+duration+3)] = True
            accumulated += duration
    if n != 4 * (int(info["duration_s"]) + accumulated):
        raise ValueError(f"Clock extent mismatch in {mid}")
    with np.load(cache / f"{mid}.views.npz") as v:
        ticks = v["tick"][:n]
        if not np.array_equal(ticks, 1 + np.arange(n)*16):
            raise ValueError(f"Missing samples in {mid}")
        active = (v["active"] & ~v["hidden"])[:n]
        view = ((v["need"][:n] <= 31.5).sum(-1) >= 2) & (v["dist"][:n] <= 25)
        view[:, np.arange(12), np.arange(12)] = active
        view &= active[:, None, :] & active[:, :, None]
        objectives = v["objects"][:n].any(axis=2)
        hits = v["pvp"]
        pawn = v["pawn"]
    kills = []
    for tick, victim, killer, *_ in json.loads((root / f"{mid}.kills").read_bytes()):
        if not 1 <= tick <= ticks[-1]:
            continue
        row = pawn[(tick-1)//16]
        a, b = np.flatnonzero(row == killer), np.flatnonzero(row == victim)
        if len(a) == len(b) == 1 and (a[0] < 6) != (b[0] < 6):
            kills.append([tick, int(a[0]), int(b[0])])
    frames = list(zip(masks(active).tolist(), masks(view).tolist(),
                      masks(objectives).tolist(), paused.tolist(), slots))
    return dict(mid=mid, edition=edition, frames=frames,
                lane_hits=pressure(cache / f"{mid}.ndjson", active),
                hits=hits[hits[:, 0] <= ticks[-1]].astype(int).tolist(), kills=kills)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--edition", type=int, required=True)
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    groups = {}
    with (args.root / "rerun" / "samples.csv").open(encoding="utf-8-sig") as file:
        for row in csv.DictReader(file):
            groups.setdefault(int(row["match"]), []).append(int(row["slot"]))
    for mid, slots in groups.items():
        data = export(args.root, args.cache or args.root, mid, slots, args.edition)
        with (args.out / f"{mid}.fixture").open("x", encoding="utf-8") as file:
            json.dump(data, file, separators=(",", ":"))


if __name__ == "__main__":
    main()
