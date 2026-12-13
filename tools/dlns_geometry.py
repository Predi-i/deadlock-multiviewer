"""Numerical camera comparisons for DLNS 68. Positions are Bevy xyz in metres."""

import numpy as np
from embreex import rtcore_scene
from embreex.mesh_construction import TriangleMesh


def load_scene(path):
    with path.open("rb") as f:
        if f.read(4) != b"DLC2":
            raise ValueError("Expected DLC2")
        count = int.from_bytes(f.read(4), "little")
        if path.stat().st_size != count * 36 + 8:
            raise ValueError("Invalid collision cache")
        triangles = np.fromfile(f, "<f4").reshape(-1, 3, 3)
    return make_scene(triangles)


def make_scene(triangles):
    scene = rtcore_scene.EmbreeScene()
    TriangleMesh(scene, np.ascontiguousarray(triangles, dtype="f"))
    return scene


def line(scene, origin, delta):
    # Finite segments. Embree returns the parameter t on origin + t * delta.
    if not len(origin):
        return np.empty(0, dtype=bool)
    t = scene.run(
        np.ascontiguousarray(origin, dtype="f"),
        np.ascontiguousarray(delta, dtype="f"),
        query="DISTANCE",
    )
    return t >= 1 - 1.0e-5


def world(src):
    return src[..., [0, 2, 1]] * np.array([0.01, 0.01, -0.01], "f")


def norm(v):
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1.0e-7)


def fallback(d):
    yaw = np.radians(d[:, :, 4])
    pitch = np.radians(np.clip((d[:, :, 3] + 180) % 360 - 180, -86, 86))
    flat = np.stack((np.cos(yaw), np.zeros_like(yaw), -np.sin(yaw)), axis=-1)
    up = np.array([0, 1, 0], "f")
    aim = flat * np.cos(pitch[..., None]) - up * np.sin(pitch[..., None])
    eye = world(d[:, :, :3] - 16384) + 0.72 * up
    cam = (
        eye
        - 1.45 * norm(flat * 0.6 + aim * 0.4)
        + up * 0.38
        + np.cross(flat, up) * 0.24
    )
    look = norm(eye + aim * 6 * np.maximum(np.cos(pitch[..., None]), 0.35) - cam)
    return cam, aim, look


def body(scene, cam, forward, pos, alive):
    """Minimum half vertical FoV needed to cover each unobstructed body sample."""
    up = np.array([0, 1, 0], "f")
    right = norm(np.cross(forward, up))
    vertical = np.cross(right, forward)
    delta = pos[:, None] + up * 0.55 - cam[:, :, None]
    length = np.linalg.norm(delta, axis=-1)
    depth = (delta * forward[:, :, None]).sum(-1)
    valid = alive[:, :, None] & alive[:, None] & ~np.eye(12, dtype=bool)[None]
    # Include the 55 degree cone and a margin for partial cover, no range cull.
    f, i, j = np.nonzero(valid & (depth >= length * 0.42 - 0.6))
    origins = cam[f, i]
    x, y, z = right[f, i], vertical[f, i], forward[f, i]
    q = delta[f, i, j]
    lateral = norm(np.cross(q, up))
    offsets = [
        0 * up,
        -0.32 * up,
        0.21 * up,
        0.018 * up + 0.15 * lateral,
        0.018 * up - 0.15 * lateral,
    ]
    need = np.full((*length.shape, len(offsets)), np.inf, "f")
    cone = np.full(length.shape, np.inf, "f")
    for k, off in enumerate(offsets):
        v = q + off
        free = line(scene, origins, v)
        dz = (v * z).sum(1)
        if not k:
            cone[f, i, j] = np.where(
                free,
                np.degrees(
                    np.arccos(
                        np.clip(
                            dz / np.maximum(np.linalg.norm(v, axis=1), 1.0e-6), -1, 1
                        )
                    )
                ),
                np.inf,
            )
        width = np.abs((v * x).sum(1)) * 9 / 16
        height = np.abs((v * y).sum(1))
        angle = np.degrees(np.arctan2(np.maximum(width, height), dz))
        need[f, i, j, k] = np.where(free & (dz > 0.10), angle, np.inf)
    return need, length, cone


def visible(need, dist, degrees=63, points=2, reach=25):
    pair = ((need <= degrees / 2).sum(-1) >= points) & (dist <= reach)
    return pair
