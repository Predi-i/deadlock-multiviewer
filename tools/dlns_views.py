"""Evaluate the indexed DLNS replays. Only the six fitted game windows are scored."""

import json
from pathlib import Path

import numpy as np
from dlns_geometry import body, fallback, load_scene, world
from dlns_join import IDS
from scipy.ndimage import maximum_filter1d


def extract(root, work, mid, scene):
    # Bridge the native player/observer namespaces using the actual pawn IDs.
    frames = json.loads((root / f"{mid}.frames").read_bytes())["frames"]
    tick = np.array([f["tick"] for f in frames])
    assert tick[0] == 1 and (np.diff(tick) == 16).all()
    fields = [
        "x",
        "y",
        "z",
        "pitch",
        "yaw",
        "alive",
        "hp",
        "max_hp",
        "recent_dmg",
        "souls",
    ]
    data = np.array(
        [[[p[k] for k in fields] for p in f["players"]] for f in frames], np.float32
    )
    assert all([p["slot"] for p in f["players"]] == list(range(1, 13)) for f in frames)
    del frames
    n = len(tick)
    pos = world(data[:, :, :3] - 16384)
    active = data[:, :, 5].astype(bool)
    cam, _, look = fallback(data)
    valid = np.zeros_like(active)
    pawn = np.zeros((n, 12), int)
    hidden = np.zeros_like(active)
    cue = np.zeros((n, 12), bool)
    obj = np.zeros((n, 12, 4), bool)
    history = {}
    arrived = np.zeros(n, bool)
    motion = []
    with (work / f"{mid}.ndjson").open() as source:
        for line in source:
            r = json.loads(line)
            i = r[1] // 16
            if r[0] == "cue":
                cue[i, np.asarray(r[2]) - 1] = True
                continue
            if r[0] != "frame":
                continue
            assert tick[i] == r[1] and not arrived[i]
            arrived[i] = True
            for (
                slot,
                entity,
                hero,
                xyz,
                pitch,
                yaw,
                living,
                duck,
                zoom,
                zipline,
                pose,
                invisible,
            ) in r[2]:
                j = slot - 1
                pawn[i, j] = entity
                hidden[i, j] = invisible
                if pose:
                    valid[i, j] = True
                    cam[i, j], look[i, j], _offsets = pose
                    motion.append((hero, duck, zoom, zipline))
            for kind, key, xyz, hp, team in r[3]:
                if kind not in ("Walker", "MidBoss", "Patron"):
                    continue
                k = ("Walker", "MidBoss", "Patron").index(kind)
                # Damage on this same entity while close to the camera owner.
                if 0 <= hp < history.get((key, kind), hp):
                    obj[i, :, k] |= (
                        np.linalg.norm(pos[i] - world(np.array(xyz)), axis=-1) <= 20
                    )
                history[(key, kind)] = hp
            for slot, xyz in r[4]:
                point = pos[i, slot - 1] if slot else world(np.array(xyz))
                obj[i, :, 3] |= np.linalg.norm(pos[i] - point, axis=-1) <= 12
    if not arrived.all() or (pawn == 0).any():
        raise ValueError(f"Incomplete native trace {mid}")
    # Actors must be simultaneously bound to opposing slots.
    hits = np.array(json.loads((root / f"{mid}.hits").read_bytes()))
    owner = pawn[np.clip((hits[:, 0] - 1) // 16, 0, n - 1)]
    a = owner == hits[:, 1, None]
    b = owner == hits[:, 2, None]
    ix = (a.sum(1) == 1) & (b.sum(1) == 1) & ((a.argmax(1) < 6) != (b.argmax(1) < 6))
    pvp = np.stack(
        (hits[:, 0], a.argmax(1), b.argmax(1), hits[:, 3], hits[:, 4]), axis=1
    )[ix]
    objects = maximum_filter1d(obj, size=17, axis=0, mode="constant")
    need, dist, _ = body(scene, cam, look, pos, active & ~hidden)
    # Distinct geometry ablation with the fallback used by the earlier report.
    fb, aim, _ = fallback(data)
    _, _, cone = body(scene, fb, aim, pos, active)
    print(
        mid,
        "frames",
        n,
        "profiles",
        valid.sum(),
        "native pawns",
        np.unique(pawn, axis=0).shape,
        "hidden",
        hidden.sum(),
        "PvP",
        len(pvp),
        "status",
        np.sum(np.array(motion)[:, 1:], axis=0),
        flush=True,
    )
    np.savez(
        work / f"{mid}.views.npz",
        tick=tick,
        data=data,
        cam=cam,
        look=look,
        hidden=hidden,
        pawn=pawn,
        pos=pos,
        active=active,
        valid=valid,
        need=need,
        dist=dist,
        cone=cone,
        pvp=pvp,
        cue=cue,
        objects=objects,
    )


if __name__ == "__main__":
    import sys

    root, work, cache = map(Path, sys.argv[1:])
    scene = load_scene(cache)
    for mid in IDS:
        extract(root, work, mid, scene)
