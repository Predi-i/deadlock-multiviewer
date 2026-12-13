"""Join a DLNS recording to Source 2 deaths, preserving unknown camera samples."""

import argparse
import csv
import itertools
import json
from pathlib import Path

import numpy as np
from dlns_watch import detect
from scipy.optimize import linear_sum_assignment
from scipy.signal import correlate

IDS = [151515556, 151543724, 151564134, 151593353, 151622057, 151652821]
HZ = 4


def read_track(folder, key):
    tracks = []
    for path in sorted(folder.glob("*.npz")):
        with np.load(path) as data:
            if int(data["hz"]) != HZ or int(data["start"]) * HZ != sum(
                map(len, tracks)
            ):
                raise ValueError(f"non-contiguous samples: {path}")
            tracks.append(data[key])
    return np.concatenate(tracks)


def events(root, mid):
    info = json.loads((root / f"{mid}.metadata.json").read_bytes())["match_info"]
    raw = json.loads((root / f"{mid}.kills").read_bytes())
    # Entity IDs and lobby slots are different namespaces. Pair by temporal
    # order, resolving simultaneous seconds by maximum victim agreement.
    records = sorted(
        (
            e["game_time_s"],
            p["player_slot"],
            e["killer_player_slot"],
            e["death_duration_s"],
            e["time_to_kill_s"],
        )
        for p in info["players"]
        for e in p["death_details"]
    )
    if len(records) != len(raw) or info["match_id"] != mid:
        raise ValueError("wrong match or missing deaths")
    counts = np.zeros((max(r[1] for r in raw) + 1, 13))
    for (tick, entity, _), (t, slot, *_) in zip(raw, records):
        pauses = sum(
            p["pause_duration_s"] for p in info["match_pauses"] if p["game_time_s"] < t
        )
        if abs(tick / 64 - t - pauses) > 3.1:
            raise ValueError("game clock discontinuity")
        counts[entity, slot] += 1
    remap = dict(zip(*linear_sum_assignment(-counts)))
    joined = []
    for tick, entity, _ in raw:
        i = next(i for i, e in enumerate(records) if e[1] == remap[entity])
        t, slot, killer, duration, ttk = records.pop(i)
        joined.append((tick / 64, slot, killer, duration, ttk, t))
    pauses = sum(p["pause_duration_s"] for p in info["match_pauses"])
    return joined, info["duration_s"] + pauses


def align(roi, deaths, duration):
    # No selected-camera information enters the sync or slot fit.
    dead = (roi[:, :, 2] > 0.13) & (roi[:, :, 1] < 0.35)
    ref = np.zeros((duration * HZ, 12))
    for t, slot, _, span, *_ in deaths:
        ref[round(t * HZ) : round((t + span) * HZ), slot - 1] = 1
    a, b = dead.sum(1).astype(float), ref.sum(1)
    # Minimum squared error on simultaneous deaths, including zeroes.
    score = correlate(a, b, mode="valid") - 0.5 * correlate(
        a * a, np.ones(len(b)), mode="valid"
    )
    offset = int(score.argmax())
    active = dead[offset : offset + len(ref)]
    sim = 2 * (active.T @ ref) / (1e-8 + active.sum(0)[:, None] + ref.sum(0)[None, :])
    across_team = np.kron(1 - np.eye(2), np.ones((6, 6)))
    order = linear_sum_assignment(-sim + 3 * across_team)[1]
    strength = sim[np.arange(12), order]
    # Two players on the same team with no deaths cannot be disambiguated
    # using timers. Exclude both unless a separate identity source exists.
    order = np.where(strength >= 0.45, order + 1, 0)
    return offset, order, strength, np.corrcoef(active.sum(1), b)[0, 1]


def label_scores(sig, colors, margin, hud):
    # Learn per-game text shapes on even 20-second blocks and evaluate on
    # odd blocks, and vice versa. A blank or ambiguous label must abstain.
    sig = sig.astype("f")
    norm = np.linalg.norm(sig, axis=1)
    sig /= np.maximum(1, norm[:, None])
    scores = np.zeros((len(sig), 12), dtype="f")
    folds = np.arange(len(sig)) // (20 * HZ) % 2
    for fold in (0, 1):
        bank = np.zeros((12, sig.shape[1]), dtype="f")
        for s in range(1, 13):
            train = sig[
                (folds != fold) & (colors == s) & (margin > 0.65) & (norm > 250)
            ]
            if len(train) >= 8:
                center = train.mean(0)
                bank[s - 1] = center / max(0.001, np.linalg.norm(center))
        scores[folds == fold] = sig[folds == fold] @ bank.T
    best = np.sort(scores, axis=1)
    return np.where(
        hud & (best[:, -1] >= 0.62) & (best[:, -1] - best[:, -2] >= 0.08),
        scores.argmax(1) + 1,
        0,
    )


# Additional identities from the submitted top bars and extracted rosters.
# Match 4 has only one unmatched player. The final has a weak timer trace
# for Calc. Never silently guess an absent timer from a zero-cost tie.
EXTRA = {151543724: {9: 9, 12: 11}, 151593353: {9: 12}, 151652821: {8: 8}}


def fuse(color, name):
    agree = (color > 0) & (color == name)
    conflict = (color > 0) & (name > 0) & ~agree
    chosen = np.where(conflict, 0, np.maximum(color, name))
    mode = np.select(
        [conflict, agree, name > 0, color > 0],
        ["conflict", "both", "label", "color"],
        "unknown",
    )
    # Drop isolated 250 ms spikes, never carry a stale selection over a gap.
    spike = (chosen != np.r_[0, chosen[:-1]]) & (chosen != np.r_[chosen[1:], 0])
    mode[spike & (chosen > 0)] = "spike"
    return np.where(spike, 0, chosen), mode


def spans(values):
    borders = np.r_[0, np.flatnonzero(values[1:] != values[:-1]) + 1, len(values)]
    return [(int(a), int(b), int(values[a])) for a, b in itertools.pairwise(borders)]


def at(track, t):
    """Two consistent bins ending no later than t. Zero means unknown."""
    i = int(np.floor(t * HZ))
    if i < 2 or i > len(track) or track[i - 1] != track[i - 2]:
        return 0
    return int(track[i - 1])


def save_csv(path, rows):
    with path.open("w", newline="", encoding="utf-8-sig") as file:
        writer = csv.DictWriter(file, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


def positions(players):
    return np.asarray([[p[k] for k in ("x", "y", "z")] for p in players])


def context(frames, t, victim, killer, camera):
    # Use the last sample strictly before t. No extrapolation across gaps.
    i = np.searchsorted(frames[0], t * 64) - 1
    if i < 0 or t * 64 - frames[0][i] > 17:
        return {}
    players = sorted(frames[1][i]["players"], key=lambda p: p["slot"])
    if [p["slot"] for p in players] != list(range(1, 13)):
        return {}
    xyz = positions(players)
    alive = np.array([p["alive"] for p in players])
    souls = np.array([p["souls"] for p in players])
    side = (np.arange(12) < 6) == (killer <= 6)
    dist = np.linalg.norm(xyz - xyz[victim - 1], axis=1)
    near = alive & (dist <= 1600)
    out = {
        "killer_soul_lead": int(souls[killer - 1] - souls[victim - 1]),
        "team_soul_lead": int(souls[side].sum() - souls[~side].sum()),
        "killer_side_near": int(near[side].sum()),
        "victim_side_near": int(near[~side].sum()),
    }
    if camera and alive[camera - 1]:
        out["cam_to_victim"] = round(float(dist[camera - 1]))
        out["cam_to_killer"] = round(
            float(np.linalg.norm(xyz[camera - 1] - xyz[killer - 1]))
        )
        out["cam_recent_dmg"] = players[camera - 1]["recent_dmg"]
    return out


def scene(frames, t, victim, killer, camera):
    # A proximity proxy, with no inference about visibility or intent.
    a, b = np.searchsorted(frames[0], [(t - 2) * 64, t * 64])
    samples = frames[1][a:b]
    if len(samples) != 8:
        return {}
    out = {}
    opponents = []
    ranges = []
    for frame in samples:
        players = sorted(frame["players"], key=lambda p: p["slot"])
        if [p["slot"] for p in players] != list(range(1, 13)):
            return {}
        xyz = positions(players)
        if not camera or not players[camera - 1]["alive"]:
            return {}
        distances = np.linalg.norm(xyz - xyz[camera - 1], axis=1)
        opponents.append(
            sum(
                p["alive"] and (p["slot"] <= 6) != (camera <= 6) and dist <= 1600
                for p, dist in zip(players, distances)
            )
        )
        ranges.append(min(distances[victim - 1], distances[killer - 1]))
    out["enemies_max_2s"] = max(opponents)
    out["min_pair_2s"] = round(float(min(ranges)))
    return out


def evaluate(root, output):
    output.mkdir(exist_ok=True, parents=True)
    roi = read_track(root / "sample", "roi")
    sig = read_track(root / "names", "signature")
    if len(roi) != len(sig) or len(roi) != 106418:
        raise ValueError("expected full #68 recording at 4 Hz")
    cuts, rows, maps, all_samples = [], [], [], []
    for mid in IDS:
        deaths, duration = events(root, mid)
        off, order, quality, rho = align(roi, deaths, duration)
        if rho < 0.85:
            raise ValueError("weak temporal fit")
        for hud_slot, slot in EXTRA.get(mid, {}).items():
            order[hud_slot - 1] = slot
        if sorted(order) != list(range(1, 13)):
            raise ValueError("incomplete slot assignment")
        slice_ = slice(off, off + duration * HZ)
        colors, hud, margin = detect(roi[slice_])
        names = label_scores(sig[slice_], colors, margin, hud)
        picks, mode = fuse(colors, names)
        lookup = np.r_[0, order]
        live = lookup[picks]
        n = len(live)
        spans_ = spans(live)
        for a, b, slot in spans_:
            cuts.append(
                {
                    "match": mid,
                    "start_s": (off + a) / HZ,
                    "end_s": (off + b) / HZ,
                    "slot": slot,
                    "seconds": (b - a) / HZ,
                    "both": int((mode[a:b] == "both").sum()),
                }
            )
        for j in range(n):
            all_samples.append(
                {
                    "match": mid,
                    "vod_s": (off + j) / HZ,
                    "slot": int(live[j]),
                    "source": mode[j],
                    "color": int(colors[j]),
                    "name": int(names[j]),
                }
            )
        overlap = colors * names > 0
        maps.append(
            {
                "match": mid,
                "offset_s": off / HZ,
                "duration": duration,
                "timer_correlation": round(rho, 4),
                "order": " ".join(map(str, order)),
                "dice": " ".join(f"{v:.2f}" for v in quality),
                "samples": n,
                "known": int((live > 0).sum()),
                "overlap": int(overlap.sum()),
                "conflicts": int((overlap & (colors != names)).sum()),
            }
        )
        frames = json.loads((root / f"{mid}.frames").read_bytes())["frames"]
        frames = np.asarray([f["tick"] for f in frames]), frames
        for t, victim, killer, _, ttk, game_s in deaths:
            cam = at(live, t)
            category = (
                "unknown"
                if not cam
                else "killer"
                if cam == killer
                else "victim"
                if cam == victim
                else "other"
            )
            detail = context(frames, t, victim, killer, cam)
            idx = np.searchsorted(frames[0], t * 64)

            def living(k, frames=frames, victim=victim):
                return next(
                    p["alive"] for p in frames[1][k]["players"] if p["slot"] == victim
                )

            if not living(idx - 1) or living(idx):
                raise ValueError(f"victim life mismatch at {mid} {t}")
            bins = int(np.floor(t * HZ))
            held = 0
            while cam and bins > held and live[bins - held - 1] == cam:
                held += 1
            near = scene(frames, t, victim, killer, cam)
            item = dict(
                match=mid,
                game_s=game_s,
                tick=round(t * 64),
                vod_s=t + off / HZ,
                victim=victim,
                killer=killer,
                ttk_s=round(ttk, 3) if ttk > 0 else "",
                pov=cam,
                group=category,
                before2=at(live, t - 2),
                before1=at(live, t - 1),
                after1=at(live, t + 1),
                held_s=held / HZ,
                nearby_deaths=sum(abs(u - t) <= 3 for u, *_ in deaths) - 1,
                enemies_max_2s=near.get("enemies_max_2s", ""),
                min_pair_2s=near.get("min_pair_2s", ""),
                **{
                    k: detail.get(k, "")
                    for k in [
                        "cam_to_victim",
                        "cam_to_killer",
                        "cam_recent_dmg",
                        "killer_soul_lead",
                        "team_soul_lead",
                        "killer_side_near",
                        "victim_side_near",
                    ]
                },
            )
            rows.append(item)
    for name, entries in [
        ("maps", maps),
        ("deaths", rows),
        ("spans", cuts),
        ("samples", all_samples),
    ]:
        save_csv(output / f"{name}.csv", entries)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    evaluate(args.root, args.output)
