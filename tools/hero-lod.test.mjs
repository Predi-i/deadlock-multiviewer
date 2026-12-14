import test from 'node:test';
import assert from 'node:assert/strict';
import { skinSupportLocks, simplifySkin } from './hero-lod.mjs';

test('skin support is spatial, local to the primitive, and bounded per moving role', () => {
  for (const n of [1, 3, 30, 120]) {
    const count = 30000;
    const pos = new Float32Array(3 * (count + 1));
    const input = Uint32Array.from({ length: count }, (_, i) => i);
    const influence = Array.from({ length: count + 1 }, (_, i) => {
      pos.set([i % 137, i % 127, i % 113], i * 3);
      return [[(n - 1 - i % n) * 2, 1]];
    });
    const locks = skinSupportLocks(input, pos, influence);
    const pins = locks.reduce((a, b) => a + b, 0);
    assert.ok(pins <= n * 6);
    assert.equal(locks[count], 0);
    if (n === 1) {
      assert.equal(pins, 0);
      continue;
    }
    const bounds = (onlyLocks) => {
      const byRole = new Map();
      for (const i of input) {
        if (onlyLocks && !locks[i]) continue;
        const id = influence[i][0][0];
        const p = pos.subarray(i * 3, i * 3 + 3);
        if (!byRole.has(id)) byRole.set(id, [...p, ...p]);
        const b = byRole.get(id);
        p.forEach((v, k) => {
          b[k] = Math.min(b[k], v);
          b[3 + k] = Math.max(b[3 + k], v);
        });
      }
      return byRole;
    };
    assert.deepEqual(bounds(true), bounds(false));
  }
});

test('preserves secondary-only support and does not silently drop it on a looser retry', () => {
  const pos = new Float32Array(27);
  const input = Uint32Array.from({ length: 9 }, (_, i) => i);
  const influence = Array.from(input, (_, i) => [[1, 1 - .04 * i], [17, .04 * i]]);
  const locks = skinSupportLocks(input, pos, influence);
  assert.deepEqual([...locks], [1, 0, 0, 0, 0, 0, 0, 0, 1]);
  const first = new Uint32Array([0, 1, 2, 0, 2, 8]);
  const second = new Uint32Array([0, 1, 2]);
  const calls = [];
  const simplifier = {
    simplifyWithAttributes(idx, p, stride, attrs, attrStride, weights, held, target, error, flags) {
      if (held[6]) assert.deepEqual([...held], [1, 0, 0, 0, 0, 0, 1, 1, 1]);
      else assert.deepEqual(held, locks);
      assert.equal(target, 3);
      assert.deepEqual(flags, ['LockBorder']);
      calls.push(error);
      return [calls.length === 1 ? first : second, error];
    },
  };
  assert.equal(simplifySkin(simplifier, input, pos, influence, 3), first);
  assert.deepEqual(calls, [.025, .05, .05]);
  assert.throws(() => simplifySkin(simplifier, input, pos, influence, 3), /removed indexed skin support/);
});

// Run with DM_MESHOPT_SIMPLIFIER pointing to the same module as hero preparation.
test('offline meshopt keeps limb extrema, chart edges, open borders, coverage and budget', {
  skip: !process.env.DM_MESHOPT_SIMPLIFIER,
  timeout: 5000,
}, async () => {
  const { pathToFileURL } = await import('node:url');
  const { MeshoptSimplifier: opt } = await import(pathToFileURL(process.env.DM_MESHOPT_SIMPLIFIER));
  await opt.ready;
  const side = 64, area = side * side;
  const points = [], indices = [], influence = [], uv = [], edges = new Set();
  for (let chart = 0; chart < 2; chart++) {
    for (let y = 0; y <= side; y++) for (let x = 0; x <= side; x++) {
      const row = points.length / 3;
      points.push(x + chart * side, 0, y);
      uv.push([chart ? 1 - x / side : x / side, y / side]);
      const patch = x >= 9 && x <= 12 && y >= 31 && y <= 34;
      influence.push([[patch ? chart + 20 : 2, 1]]);
      if (x === chart * side || y === 0 || y === side) edges.add(row);
      if (x < side && y < side) {
        const b = row + side + 1;
        indices.push(row, b, row + 1, row + 1, b, b + 1);
      }
    }
  }
  const pos = Float32Array.from(points), input = Uint32Array.from(indices);
  const target = 3000 * 3;
  const [unprotected] = opt.simplify(input, pos, 3, target, 0.025, ['LockBorder']);
  const result = simplifySkin(opt, input, pos, influence, target);
  const locks = skinSupportLocks(input, pos, influence);
  const missing = (out) => {
    const rows = new Set(out);
    return locks.reduce((n, lock, i) => n + (lock && !rows.has(i) ? 1 : 0), 0);
  };
  console.log({ source: input.length / 3, old: unprotected.length / 3, now: result.length / 3,
    oldMissing: missing(unprotected), nowMissing: missing(result) });
  assert.ok(missing(unprotected) > 0);
  assert.equal(missing(result), 0);
  assert.ok(result.length <= target * 1.01);
  const kept = new Set(result);
  for (const row of edges) assert.ok(kept.has(row));
  // The shared seam is not an open border. It may shrink, but the
  // duplicate charts must retain exactly the same ordered seam points.
  for (let y = 0; y <= side; y++) {
    assert.equal(kept.has(y * (side + 1) + side), kept.has((side + 1) ** 2 + y * (side + 1)));
  }
  let covered = 0;
  const chart = i => Math.floor(i / ((side + 1) ** 2));
  for (let i = 0; i < result.length; i += 3) {
    const [a, b, c] = result.subarray(i, i + 3);
    const dx = (u, v) => pos[u * 3] - pos[v * 3];
    const dz = (u, v) => pos[u * 3 + 2] - pos[v * 3 + 2];
    covered += Math.abs(dx(a, b) * dz(a, c) - dx(a, c) * dz(a, b)) / 2;
    for (const [u, v] of [[a, b], [b, c], [c, a]]) {
      assert.equal(chart(u), chart(v));
      const d = Math.hypot(dx(u, v), dz(u, v));
      const dt = Math.hypot(uv[u][0] - uv[v][0], uv[u][1] - uv[v][1]);
      assert.ok(Math.abs(dt * side - d) < 1e-6);
    }
  }
  assert.equal(covered, area * 2);
});

// Each raised patch has a different dominant joint, and two local neighbors
// which are not themselves extrema of the surrounding base.
function migratingSupport(patches, mock) {
  const pos = [-10,-10,-1, 10,-10,1, 0,10,0];
  const influence = [[[0,1]], [[0,1]], [[0,1]]];
  for (let k = 1; k <= patches; k++) {
    pos.push(k,1,0, k,.5,0, k+.25,.5,0);
    influence.push([[k,1]], [[0,1]], [[0,1]]);
  }
  // One extra face made redundant by reduction.
  pos.push(-1,1,0, -1,0,0, 0,0,0);
  influence.push([[0,1]], [[0,1]], [[0,1]]);
  const input = Uint32Array.from(influence, (_, i) => i);
  const target = 3 * (patches + 1);
  const complete = input.slice(0, target);
  const log = [];
  const simplifier = {
    simplifyWithAttributes(i, p, s, a, b, w, held, limit, error, flags) {
      assert.equal(limit, target);
      assert.deepEqual(flags, ['LockBorder']);
      const free = [];
      for (let k = 1; k <= patches; k++) {
        assert.equal(held[k*3], 1);
        assert.equal(held[k*3+1], held[k*3+2]);
        if (!held[k*3+1]) free.push(k);
      }
      log.push([error, free.join(',')]);
      const omit = mock(free[0], error);
      if (omit === 'oversized') return [Uint32Array.from([...complete, ...complete])];
      if (!omit) return [complete];
      return [complete.filter(i => Math.floor(i / 3) !== omit)];
    },
  };
  return { log, complete, run: () => simplifySkin(simplifier, input, Float32Array.from(pos), influence, target) };
}

test('migrating loss grows only the newly missing local fan after both normal passes fail', () => {
  const two = migratingSupport(2, free => free);
  assert.strictEqual(two.run(), two.complete);
  assert.deepEqual(two.log, [
    [.025, '1,2'], [.025, '2'], [.05, '1,2'], [.05, '2'], [.025, ''],
  ]);
  const three = migratingSupport(3, free => free);
  assert.strictEqual(three.run(), three.complete);
  assert.equal(three.log.length, 6);
  assert.deepEqual(three.log.slice(-2), [[.025, '3'], [.025, '']]);
});

test('a valid original reduction wins byte-for-byte, even after a stalled tighter pass', () => {
  const first = migratingSupport(2, () => 0);
  assert.strictEqual(first.run(), first.complete);
  assert.deepEqual(first.log, [[.025, '1,2']]);
  const second = migratingSupport(2, (free, error) => error === .05 ? 0 : free);
  assert.strictEqual(second.run(), second.complete);
  assert.deepEqual(second.log, [[.025, '1,2'], [.025, '2'], [.05, '1,2']]);
});

test('stationary, over-budget and unresolved migrating losses remain hard failures', () => {
  const stuck = migratingSupport(2, () => 1);
  assert.throws(stuck.run, /removed indexed skin support/);
  assert.equal(stuck.log.length, 4);
  const many = migratingSupport(4, free => free);
  assert.throws(many.run, /removed indexed skin support/);
  assert.equal(many.log.length, 6);
  const large = migratingSupport(2, free => free || 'oversized');
  assert.throws(large.run, /removed indexed skin support/);
  assert.equal(large.log.length, 5);
});
