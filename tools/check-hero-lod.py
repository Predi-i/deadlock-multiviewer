"""Paired prepared GLB skin check. No renderer/VPK, no texture or morph reads.

python -B tools/check-hero-lod.py native/assets 13 --max-mb 16

Measure the same joints (full named ancestry + bind matrix, not palette index)
in bind pose and at the first key of shared clips. This does not evaluate AG2
or the second reduction at Grid load. Needs Python 3.10+ and NumPy.
"""
import argparse
import hashlib
import json
import os
import struct
import time
from pathlib import Path

for variable in ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "OMP_NUM_THREADS"):
    os.environ[variable] = "1"
import numpy as np


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def local_matrix(node):
    if "matrix" in node:
        return np.array(node["matrix"]).reshape(4, 4).T
    q = np.array(node.get("rotation", [0, 0, 0, 1]))
    require(abs(np.linalg.norm(q) - 1) < .001, "non-unit rotation")
    x, y, z, w = q
    m = np.eye(4)
    m[:3, :3] = [[1-2*(y*y+z*z), 2*(x*y-z*w), 2*(x*z+y*w)],
                 [2*(x*y+z*w), 1-2*(x*x+z*z), 2*(y*z-x*w)],
                 [2*(x*z-y*w), 2*(y*z+x*w), 1-2*(x*x+y*y)]]
    m[:3, :3] *= node.get("scale", [1, 1, 1])
    m[:3, 3] = node.get("translation", [0, 0, 0])
    return m


class ReadBudget:
    def __init__(self, limit):
        self.limit, self.used, self.reads = limit, 0, 0
        self.digest = hashlib.sha256()

    def read(self, file, n):
        require(0 < n <= self.limit - self.used, f"read limit after {self.used} bytes")
        data = file.read(n)
        self.used += len(data)
        self.reads += 1
        require(len(data) == n, "truncated input")
        self.digest.update(struct.pack("<QQ", file.tell()-n, n))
        self.digest.update(data)
        return data


def load(path, budget, probe=None, omitted=None):
    with path.open("rb", buffering=0) as f:
        read = lambda n: budget.read(f, n)
        magic, version, size, n, typ = struct.unpack("<4sIII4s", read(20))
        require((magic, version, typ) == (b"glTF", 2, b"JSON"), "not glTF 2")
        d = json.loads(read(n))
        n, typ = struct.unpack("<I4s", read(8))
        start = f.tell()
        require(typ == b"BIN\0" and size == start+n == os.fstat(f.fileno()).st_size, "bad BIN")
        cache = {}

        def arr(idx, first=False):
            if (idx, first) in cache:
                return cache[idx, first]
            a = d["accessors"][idx]
            v = d["bufferViews"][a["bufferView"]]
            require(not a.get("sparse") and not a.get("normalized") and v["buffer"] == 0,
                    "unsupported accessor")
            dt = np.dtype({5121: "u1", 5123: "<u2", 5125: "<u4", 5126: "<f4"}[a["componentType"]])
            w = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[a["type"]]
            stride = v.get("byteStride", dt.itemsize*w)
            count = 1 if first else a["count"]
            base, off = v.get("byteOffset", 0), a.get("byteOffset", 0)
            length = (count-1)*stride + dt.itemsize*w
            require(count > 0 and stride >= dt.itemsize*w and min(base, off) >= 0 and
                    off + length <= v["byteLength"] <= n-base, "invalid view")
            f.seek(start+base+off)
            data = np.ndarray((count, w), dt, read(length), 0, (stride, dt.itemsize))
            cache[idx, first] = data
            return data

        nodes = d["nodes"]
        order = [(i, None) for i in d["scenes"][d.get("scene", 0)]["nodes"]]
        paths = {}
        for i, p in order:
            require(i not in paths, "cycle or repeated node")
            paths[i] = paths.get(p, ()) + (nodes[i].get("name", "").lower(),)
            order.extend((j, i) for j in nodes[i].get("children", []))
        transforms = {}
        clips = {a["name"]: a for a in d.get("animations", [])}
        for name in ["bind", "idle", "forward", "crouch_idle"]:
            if name != "bind" and name not in clips:
                continue
            pose = [dict(node) for node in nodes]
            clip = clips.get(name, {})
            for c in clip.get("channels", []):
                t, s = c["target"], clip["samplers"][c["sampler"]]
                if t["path"] == "weights":
                    continue
                require(s.get("interpolation", "LINEAR") in ("LINEAR", "STEP"), "unsupported spline")
                require(arr(s["input"], True)[0, 0] >= 0, "negative first key")
                pose[t["node"]][t["path"]] = arr(s["output"], True)[0]
            m = np.zeros((len(nodes), 4, 4))
            for i, p in order:
                x = local_matrix(pose[i])
                m[i] = x if p is None else m[p] @ x
            transforms[name] = m
        meshes, binds, tri_counts = [], {}, []
        for i, _ in order:
            node = nodes[i]
            if "skin" not in node:
                continue
            skin = d["skins"][node["skin"]]
            palette = np.array(skin["joints"], dtype=int)
            ibp = arr(skin["inverseBindMatrices"]).reshape(-1, 4, 4).transpose(0, 2, 1)
            require(len(ibp) == len(palette), "bad skin length")
            for joint, matrix in zip(palette, ibp):
                key = paths[joint]
                require(key[-1] and np.array_equal(binds.get(key, matrix), matrix), "ambiguous bind")
                binds[key] = matrix
            for part in d["meshes"][node["mesh"]]["primitives"]:
                a = part["attributes"]
                require(part.get("mode", 4) == 4 and "JOINTS_1" not in a, "unsupported part")
                pos, j, w = (arr(a[key]) for key in ["POSITION", "JOINTS_0", "WEIGHTS_0"])
                idx = arr(part["indices"]).ravel()
                require(len(idx) % 3 == 0 and idx.max() < len(pos) and len(pos) == len(j) == len(w)
                        and j.max() < len(palette) and w.min() >= 0 and np.isfinite(pos).all()
                        and abs(w.sum(1)-1).max() < 1e-4, "invalid triangles or skin")
                keep = np.unique(idx)
                tri_counts.append(len(idx)//3)
                meshes.append((np.c_[pos[keep], np.ones(len(keep))], j[keep], w[keep], palette, ibp))
                if probe is not None and len(idx) > 9000 and "TEXCOORD_1" not in a:
                    emitted = 16 + len(pos) * (36 + 8 * ("TEXCOORD_0" in a)) + len(idx) * 4
                    if len(probe) + emitted > 2_000_000:
                        omitted.append([node["mesh"], len(idx)//3, emitted])
                        continue
                    uv = arr(a["TEXCOORD_0"]) if "TEXCOORD_0" in a else None
                    require(uv is None or uv.shape == (len(pos), 2), "bad UVs")
                    probe.extend(struct.pack("<IIII", node["mesh"], len(pos), len(idx), int(uv is not None)))
                    for values, dtype in [(pos, "<f4"), (j, "<u2"), (w, "<f4"), (uv, "<f4"), (idx, "<u4")]:
                        if values is not None:
                            probe.extend(values.astype(dtype, copy=False).tobytes())
                    require(len(probe) <= 2_000_000, "probe size limit")
    by_joint = []
    points = {}
    for name, matrices in transforms.items():
        rows = []
        for x, j, w, palette, ibp in meshes:
            bones = matrices[palette] @ ibp
            out = np.zeros((len(x), 3))
            for k in range(4):
                out += np.einsum("ijk,ik->ij", bones[j[:, k], :3], x) * w[:, k, None]
            require(np.isfinite(out).all(), "non-finite skin")
            if name == "bind":
                require(abs(out - x[:, :3]).max() < 1e-4, "bind is not identity")
                by_joint.extend(paths[t] for t in palette[j[np.arange(len(x)), w.argmax(1)]])
            rows.append(out)
        points[name] = np.concatenate(rows)
    groups = {}
    for i, key in enumerate(by_joint):
        groups.setdefault(key, []).append(i)
    return points, groups, binds, tri_counts


def radius(points):
    return float(np.linalg.norm(np.ptp(points, axis=0)))


def compare(full, lod, selected=()):
    fp, fg, fb, ft = full
    gp, gg, gb, gt = lod
    common = fg.keys() & gg.keys()
    require(common and all(np.array_equal(fb[key], gb[key]) for key in common), "unpaired binds")
    result = {"triangles": [sum(ft), sum(gt)], "grid_parts_over_3000": [x for x in gt if x > 3000],
              "matched_roles": len(common), "poses": {}, "collapsed": [],
              "support_loss": sorted((key[-1], len(fg[key]), len(gg[key])) for key in common
                                     if len(fg[key]) >= 8 and len(gg[key]) < 3),
              "full_only": sorted((key[-1], len(fg[key])) for key in fg.keys()-gg.keys())}
    if selected:
        # A name alone is not a join key. Keep the ancestry in the result,
        # and distinguish absent support from a zero-sized supported region.
        result["measured"] = {}
        for key in sorted(fg.keys() | gg.keys()):
            if key[-1] not in selected:
                continue
            result["measured"]["/".join(key)] = {
                "rows": [len(groups.get(key, ())) for groups in (fg, gg)],
                "diameter": {
                    name: [round(radius(points[name][groups[key]]), 6) if key in groups else None
                           for points, groups in ((fp, fg), (gp, gg))]
                    for name in sorted(fp.keys() & gp.keys())
                },
            }
    # Require side-specific named chains. Crossing legs is not collapse:
    # compare the size of both clouds against the same posed reference.
    legs = []
    for side in ("l", "r"):
        chain = ("pelvis", f"leg_upper_{side}", f"leg_lower_{side}", f"ankle_{side}")
        matches = [key for key in common if key[-4:] == chain]
        if len(matches) == 1 and all(matches[0][:-n] in common for n in (1, 2)):
            legs.append([matches[0][:-2], matches[0][:-1], matches[0]])
    for name in sorted(fp.keys() & gp.keys()):
        ratios = {}
        for k in sorted(common):
            x, y = fp[name][fg[k]], gp[name][gg[k]]
            if len(x) < 8 or radius(x) <= 1e-6:
                continue
            fraction = radius(y) / radius(x)
            ratios["/".join(k)] = fraction
            if fraction < .05:
                result["collapsed"].append([name, k[-1], fraction])
        require(ratios, "no supported roles")
        worst = min(ratios, key=ratios.get)
        pose = {"roles": len(ratios), "smallest_ratio": [worst.split("/")[-1], round(ratios[worst], 4)]}
        if len(legs) == 2:
            leg_stats = []
            for coords, groups in [(fp[name], fg), (gp[name], gg)]:
                left, right = [coords[sum((groups[key] for key in keys), [])] for keys in legs]
                separation = np.linalg.norm(left.mean(0)-right.mean(0))
                leg_stats.append([radius(left), radius(right), float(separation)])
            pose["legs_L_R_distance"] = np.round(leg_stats, 5).tolist()
            if min(leg_stats[0]) > 1e-6 and all(b < .05*a for a, b in zip(*leg_stats)):
                result["collapsed"].append([name, "paired legs"])
        else:
            pose["legs_L_R_distance"] = None
        result["poses"][name] = pose
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("assets", type=Path)
    parser.add_argument("hero", type=int)
    parser.add_argument("--max-mb", type=int, required=True)
    parser.add_argument("--probe", type=Path, help="new local file for the opt-in Grid compaction test")
    parser.add_argument("--lod-dir", type=Path, help="candidate directory; defaults to assets/heroes-lod")
    parser.add_argument("--measure", action="append", default=[], help="report named support, repeatable")
    args = parser.parse_args()
    budget = ReadBudget(args.max_mb * 1_000_000)
    start_time = time.monotonic()
    filename = f"{args.hero}.glb"
    probe = bytearray() if args.probe else None
    omitted = []
    pair = [load(args.assets / "heroes" / filename, budget),
            load((args.lod_dir or args.assets / "heroes-lod") / filename, budget, probe, omitted)]
    if probe:
        with args.probe.open("xb") as f:
            f.write(probe)
    report = compare(*pair, selected=args.measure)
    print(json.dumps({"hero": args.hero, "bytes": budget.used, "reads": budget.reads,
                      "read_spans_sha256": budget.digest.hexdigest(),
                      "probe_bytes": len(probe or b""),
                      "probe_skipped_for_size": omitted,
                      "probe_sha256": hashlib.sha256(probe).hexdigest() if probe else None,
                      "seconds": round(time.monotonic() - start_time, 3), **report}))
    if report["collapsed"]:
        raise SystemExit(1)
