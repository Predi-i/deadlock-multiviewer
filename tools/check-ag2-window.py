"""Check recorded Grid AG2 weighted triangles, not rasterization or scene visibility.

Opt-in only. Needs Python 3.10+ and NumPy 1.24+, local Deadlock VPK, replay
115804130.dem, and corresponding heroes-lod/*.glb. From native/ in PowerShell:
  $env:DM_AG2_WINDOW_DUMP = Join-Path $env:TEMP ("ag2-" + [guid]::NewGuid() + ".bin")
  cargo test --bins recorded_grid_ag2_window -- --ignored --nocapture --test-threads=1
  python -B ../tools/check-ag2-window.py $env:DM_AG2_WINDOW_DUMP --lod-dir assets/heroes-lod
Use a new dump filename per run. --expect-red verifies the original unfixed fixture only.
The diagnostic dump is local test output, not an asset format or a demo reader.
"""
import argparse
import json
import os
import struct
from collections import defaultdict
from pathlib import Path

for variable in ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "OMP_NUM_THREADS", "BLIS_NUM_THREADS"):
    os.environ[variable] = "1"
import numpy as np

HEROES = [85, 12, 16, 27, 88, 67, 77, 19]
# (tick, GLB mesh, local edge, contributing joint) for this recorded LOD export.
TARGETS = {85: (3778, 7, (8548, 8555), "sleeve_outer_twk_5_L"),
           88: (3918, 1, (184, 185), "scarfB_1_R")}
I = np.eye(4, dtype='f4')


def samples(path):
    groups, active = defaultdict(list), {}
    with path.open('rb') as f:
        while line := f.readline():
            if line.startswith(b'['):
                hero, bones, skeleton = json.loads(line)
                assert hero in HEROES and bones and skeleton
                active[hero] = (skeleton, tuple(bones))
                continue
            fps, hero, tick, clock, override = line.split()
            fps, hero, tick, clock = int(fps), int(hero), int(tick), float(clock)
            assert fps in (64, 60, 480) and 3740 <= tick <= 4232 and tick <= clock <= tick+1
            skeleton, bones = active[hero]
            m = np.frombuffer(f.read(64*len(bones)), '<f4').reshape(-1, 4, 4).transpose(0, 2, 1)
            assert m.shape[0] == len(bones) and np.isfinite(m).all() and (m[:, 3] == I[3]).all(), (hero, tick)
            groups[hero, fps, skeleton, bones, int(override)].append((clock, m))
    return groups


def coverage(groups, hero, fps, *, baseline=False):
    keys = [k for k in groups if k[:2] == (hero, fps)]
    clocks = [t for k in keys for t, _ in groups[k]]
    assert clocks and clocks[0] == 3740 and clocks[-1] >= 4225 and np.all(np.diff(clocks) > 0), (hero, fps)
    if fps == 64:
        # Only the pre-fix dump has Kelvin decoder failures. The cat-to-hero
        # transition really has no recipe, in both recordings.
        allowed = set()
        if baseline and hero == 12:
            for a, b in [(4021, 4028), (4068, 4076), (4083, 4117), (4139, 4150), (4221, 4221), (4229, 4229)]:
                allowed.update(range(a, b+1))
        if hero == 16:
            allowed.add(4005)
        missing = set(range(3740, 4233)) - set(clocks)
        assert missing <= allowed and len(clocks) == 493-len(missing), (hero, sorted(missing))
    else:
        floor = (71 if fps == 60 else 121) if baseline and hero == 12 else (78 if fps == 60 else 137)
        assert len(clocks) >= floor, (hero, fps, len(clocks))
    if hero == 16:
        assert len(keys) == 2 and keys[0][2].endswith('/nano_cat.vnmskel') and keys[0][4]
        assert keys[1][2].endswith('/nano.vnmskel') and not keys[1][4]
    return keys


# Compare both absolute span and local stretch. A ratio alone overflags tiny
# seams and a world-meter cutoff alone would depend on the hero's size.
def limit(rest, diagonal):
    return np.maximum(diagonal, 8 * rest)


def trs(node):
    assert 'matrix' not in node
    if node.get('name') == 'DirectorPoseRoot':
        return I
    x, y, z, w = node.get('rotation', [0, 0, 0, 1])
    m = I.copy()
    m[:3, :3] = [[1-2*(y*y+z*z), 2*(x*y-z*w), 2*(x*z+y*w)],
                 [2*(x*y+z*w), 1-2*(x*x+z*z), 2*(y*z-x*w)],
                 [2*(x*z-y*w), 2*(y*z+x*w), 1-2*(x*x+y*y)]]
    m[:3, :3] *= node.get('scale', [1]*3)
    m[:3, 3] = node.get('translation', [0]*3)
    return m


def norm(v):
    return np.sqrt(np.einsum('...i,...i->...', v, v))


# A single accessory can intentionally compress. Whole-rig contraction or a
# majority of non-tiny edges collapsing together is not an accessory effect.
def collapse(diag_ratio, short_fraction):
    return (diag_ratio < .25) | (short_fraction > .50)


class Rig:
    def __init__(self, hero, directory):
        with (directory/f'{hero}.glb').open('rb') as f:
            magic, version, _, n, typ = struct.unpack('<5I', f.read(20))
            assert (magic, version, typ) == (0x46546C67, 2, 0x4E4F534A)
            d = json.loads(f.read(n))
            n, typ = struct.unpack('<2I', f.read(8))
            assert typ == 0x004E4942
            buf = f.read(n)

        def arr(i):
            a = d['accessors'][i]
            v = d['bufferViews'][a['bufferView']]
            assert not a.get('sparse') and not a.get('normalized') and v['buffer'] == 0
            offset = a.get('byteOffset', 0) + v.get('byteOffset', 0)
            dt = np.dtype({5123:'<u2', 5126:'<f4'}[a['componentType']])
            w = {'SCALAR':1, 'VEC3':3, 'VEC4':4, 'MAT4':16}[a['type']]
            return np.ndarray((a['count'], w), dt, buf, offset, (v.get('byteStride', dt.itemsize*w), dt.itemsize))

        ns = d['nodes']
        self.hero, self.names = hero, [n.get('name', '') for n in ns]
        self.local = [trs(n) for n in ns]
        self.order = [(i, -1) for i in d['scenes'][0]['nodes']]
        for i, _ in self.order:
            assert len(self.order) <= len(ns), 'cyclic or duplicated GLB hierarchy'
            self.order.extend((j, i) for j in ns[i].get('children', []))
        assert sorted(i for i, _ in self.order) == list(range(len(ns)))
        pos, weights, joints, tris, sj, ibp = [], [], [], [], [], []
        self.starts = {}
        for node in ns:
            if 'mesh' not in node:
                continue
            mi, sk = node['mesh'], d['skins'][node['skin']]
            p, = d['meshes'][mi]['primitives']
            a = p['attributes']
            assert p.get('mode', 4) == 4 and 'WEIGHTS_1' not in a
            j = arr(a['JOINTS_0']).astype('i4')
            idx = arr(p['indices']).reshape(-1, 3).astype('i4')
            x = arr(a['POSITION'])
            assert j.max() < len(sk['joints']) and idx.max() < len(x)
            start = sum(map(len, pos))
            self.starts[mi] = start
            pos.append(x)
            joints.append(j + len(sj))
            weights.append(arr(a['WEIGHTS_0']))
            tris.append(idx + start)
            sj.extend(sk['joints'])
            ibp.append(arr(sk['inverseBindMatrices']).reshape(-1,4,4).transpose(0,2,1))
        self.sj, self.ibp = np.array(sj), np.concatenate(ibp)
        self.x, self.w, self.j, self.tris = map(np.concatenate, (pos, weights, joints, tris))
        self.x4 = np.c_[self.x, np.ones(len(self.x), 'f4')]
        assert np.isfinite(self.x).all() and np.isfinite(self.ibp).all()
        assert np.isfinite(self.w).all() and self.w.min() >= 0
        self.weight_err = abs(self.w.sum(1)-1).max()
        self.edges = np.unique(np.sort(np.vstack([self.tris[:, [0,1]], self.tris[:, [1,2]], self.tris[:, [2,0]]]), 1), axis=0)
        self.rest = norm(self.x[self.edges[:,0]] - self.x[self.edges[:,1]])
        check = self.skin(self.globals([], np.empty((0,1,4,4))))[:,0]
        self.err = np.abs(check - self.x).max()
        assert self.err < 1e-4 and self.weight_err < 1e-5, (hero, self.err, self.weight_err)
        self.diagonal = norm(np.ptp(self.x, axis=0))
        assert np.isfinite(self.diagonal) and self.diagonal > 0

    def globals(self, bones, matrices):
        lut = {n.lower(): i for i, n in enumerate(bones)}
        out = np.empty((len(self.names), matrices.shape[1], 4, 4), 'f4')
        for i, p in self.order:
            j = lut.get(self.names[i].lower())
            out[i] = matrices[j] if j is not None else (I if p < 0 else out[p]) @ self.local[i]
        return out

    def skin(self, g):
        b = g[self.sj, :, :3] @ self.ibp[:, None]
        m = b[self.j[:,0]] * self.w[:,0,None,None,None]
        for k in range(1,4):
            m += b[self.j[:,k]] * self.w[:,k,None,None,None]
        return np.einsum('vtij,vj->vti', m, self.x4)

    def label(self, v):
        start, mi = max((s, mi) for mi, s in self.starts.items() if s <= v)
        bones = '+'.join(f'{self.sj[j]}:{self.names[self.sj[j]]}:{w:.3f}' for j,w in zip(self.j[v],self.w[v]) if w)
        return f'm{mi}/v{v-start}({bones})'

    def describe(self, i, t, length):
        u, v = self.edges[i]
        return (f't={t:.3f} {self.label(u)}-{self.label(v)} '
                f'bind={self.rest[i]:.6f}m posed={length:.6f}m')

    def scan(self, key, rows):
        hero, fps, skeleton, bones, override = key
        clocks = [t for t, _ in rows]
        g = self.globals(bones, np.stack([m for _, m in rows], axis=1))
        assert np.isfinite(g).all(), (hero, fps, skeleton)
        bound = len(set(b.lower() for b in bones) & set(b.lower() for b in self.names))
        assert bound > 1, (hero, skeleton)
        a, b = self.edges.T
        fail = limit(self.rest, self.diagonal)
        warn = limit(self.rest, self.diagonal/2)
        substantial = self.rest > .001*self.diagonal
        assert substantial.any()
        bad = warnings = shrink = compressed = 0
        min_size, max_short = (float('inf'), None), (-1., None)
        worst = (-1., '')
        target_failed = False
        first_pose, moved = None, False
        for start in range(0, len(rows), 12):
            x = self.skin(g[:, start:start+12])
            assert np.isfinite(x).all(), (hero, fps, clocks[start])
            if first_pose is None:
                first_pose = x[:, :1].copy()
            moved |= np.abs(x-first_pose).max() > 1e-4
            dist = norm(x[a]-x[b])
            assert np.isfinite(dist).all(), (hero, fps, clocks[start])
            bad += int((dist > fail[:, None]).any(0).sum())
            warnings += int((dist > warn[:, None]).any(0).sum())
            shrink += int((substantial[:, None] & (dist < self.rest[:, None]*.01)).any(0).sum())
            short = (substantial[:, None] & (dist < self.rest[:, None]*.1)).sum(0) / substantial.sum()
            size = norm(np.ptp(x, axis=0)) / self.diagonal
            compressed += int(collapse(size, short).sum())
            min_size = min(min_size, (size.min(), clocks[start+size.argmin()]))
            max_short = max(max_short, (short.max(), clocks[start+short.argmax()]))
            score = dist/fail[:, None]
            i, t = np.unravel_index(score.argmax(), score.shape)
            if score[i,t] > worst[0]:
                worst = (score[i,t], self.describe(i, clocks[start+t], dist[i,t]))
            if hero in TARGETS and fps == 64:
                tick, mesh, pair, joint = TARGETS[hero]
                if tick in clocks[start:start+x.shape[1]]:
                    vertices = self.starts[mesh] + np.array(pair)
                    i, = np.flatnonzero((self.edges == vertices).all(1))
                    length = dist[i, clocks.index(tick)-start]
                    assert joint in self.label(vertices[0]) and joint in bones
                    target_failed = length > fail[i]
                    print(f'anchor hero={hero} {self.describe(i, tick, length)} limit={fail[i]:.5f}m')
        assert moved, (hero, fps, 'no animated vertex motion')
        print(f'hero={hero} fps={fps} skeleton={Path(skeleton).name} override={override} '
              f'bound={bound}/{len(bones)} samples={len(rows)} range={clocks[0]:.2f}:{clocks[-1]:.2f} '
              f'rig={self.diagonal:.4f}m failed={bad} warn_or_worse={warnings} shrink99={shrink} '
              f'collapse={compressed} min_size={min_size[0]:.4f}@{min_size[1]:.3f} '
              f'max_short_fraction={max_short[0]:.4f}@{max_short[1]:.3f} '
              f'worst={worst[0]:.5f}x {worst[1]}', flush=True)
        return bad, compressed, target_failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('dump', type=Path)
    parser.add_argument('--lod-dir', type=Path, required=True)
    parser.add_argument('--expect-red', action='store_true', help='require both original spikes, all cadences')
    args = parser.parse_args()
    if not __debug__:
        parser.error('run without -O: this checker uses assertions')
    np.seterr(over='raise', invalid='raise', divide='raise')
    # Unchanged, tiny and coincident edges; an ordinary large animated edge; a true spike.
    assert np.array_equal(np.array([0., .05, .6, 3., 12.]) > limit(np.array([0., 1e-8, .03, 1., 0.]), 3.),
                          [False, False, False, False, True])
    assert np.array_equal(collapse(np.array([1., .45, .2, .5]), np.array([0., .01, 0., .8])),
                          [False, False, True, True])
    groups = samples(args.dump)
    failures, collapses, anchors = set(), set(), set()
    for hero in HEROES:
        rig = Rig(hero, args.lod_dir)
        for fps in (64, 60, 480):
            for key in coverage(groups, hero, fps, baseline=args.expect_red):
                count, compressed, target = rig.scan(key, groups[key])
                if compressed:
                    collapses.add((hero, fps))
                if count:
                    failures.add((hero, fps))
                if target:
                    anchors.add(hero)
    if args.expect_red:
        assert anchors == set(TARGETS)
        assert failures == {(hero, fps) for hero in TARGETS for fps in (64, 60, 480)}, failures
        print('Reproduced original spikes in Full and both Low cadences.')
    elif failures or collapses:
        raise SystemExit(f'Hero/fps failures: overlong edges {sorted(failures)}, whole-rig collapse {sorted(collapses)}')
    else:
        print('No catastrophic skinned edge spans or whole-rig collapse. Check warnings separately.')


if __name__ == '__main__':
    main()
