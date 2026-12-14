// Palette IDs are categorical. A distance between joint numbers has no
// physical meaning, and a flat bind-pose surface may flex in play. Keep
// each dominant bone's spatial extent and one strongest witness for bones
// that only contribute through secondary weights. Use indexed rows only.
export function skinSupportLocks(indices, positions, influence) {
  const locks = new Uint8Array(influence.length);
  const primary = new Map(), strongest = new Map();
  for (const i of indices) {
    if (locks[i]) continue;
    locks[i] = 1; // scratch visited set
    const ranked = influence[i];
    const role = ranked[0][0]; // influenceTables has ranked and normalized the top four
    if (!primary.has(role)) primary.set(role, new Array(6).fill(i));
    const bounds = primary.get(role);
    for (let axis = 0; axis < 3; axis++) {
      const v = positions[i * 3 + axis];
      if (v < positions[bounds[axis] * 3 + axis]) bounds[axis] = i;
      if (v > positions[bounds[axis + 3] * 3 + axis]) bounds[axis + 3] = i;
    }
    for (const [joint, weight] of ranked) {
      if (weight > (strongest.get(joint)?.weight ?? 0)) strongest.set(joint, { i, weight });
    }
  }
  locks.fill(0);
  if (strongest.size > 1) {
    for (const rows of primary.values()) for (const i of rows) locks[i] = 1;
    for (const [joint, { i }] of strongest) if (!primary.has(joint)) locks[i] = 1;
  }
  return locks;
}

// Keep the original error ladder and border policy. Never silently publish
// Full in the LOD directory or discard a weighted part after simplification.
export function simplifySkin(simplifier, indices, positions, influence, target) {
  const locks = skinSupportLocks(indices, positions, influence);
  if (typeof simplifier.simplifyWithAttributes !== 'function') {
    throw new Error('Hero LOD requires meshoptimizer with simplifyWithAttributes');
  }
  let best, stalled;
  const kept = new Uint8Array(locks.length);
  const reduce = (held, error) => {
    const [result] = simplifier.simplifyWithAttributes(
      indices, positions, 3, new Float32Array(0), 0, [], held, target, error, ['LockBorder'],
    );
    kept.fill(0);
    for (const i of result) kept[i] = 1;
    return result;
  };
  const missing = i => locks[i] && !kept[i];
  const grow = ring => {
    let changed = false;
    for (let t = 0; t < indices.length; t += 3) {
      if (!missing(indices[t]) && !missing(indices[t + 1]) && !missing(indices[t + 2])) continue;
      for (let k = 0; k < 3; k++) {
        const row = indices[t + k];
        if (!ring[row]) {
          ring[row] = 1;
          changed = true;
        }
      }
    }
    return changed;
  };
  for (const error of [0.025, 0.05]) {
    let result = reduce(locks, error);
    if (locks.some((_, i) => missing(i))) {
      const ring = locks.slice();
      grow(ring);
      result = reduce(ring, error);
      const lost = locks.reduce((n, _, i) => n + (missing(i) ? 1 : 0), 0);
      if (lost) {
        if (!stalled || lost < stalled.lost) stalled = { lost, ring, error, kept: kept.slice() };
        continue;
      }
    }
    if (!result.length) continue;
    if (!best || result.length < best.length) best = result;
    if (best.length <= target * 1.35) break;
  }
  if (best) return best;

  // A protected seam can move the last missing support to another face.
  // Resume only after BOTH original passes failed. Keep the error and all
  // previous pins; retry at most twice in total, never on a stationary set.
  if (stalled) {
    kept.set(stalled.kept);
    for (let retry = 0; retry < 2 && grow(stalled.ring); retry++) {
      const result = reduce(stalled.ring, stalled.error);
      if (!locks.some((_, i) => missing(i)) && result.length && result.length <= target * 1.35) {
        return result;
      }
    }
  }
  throw new Error('LOD simplification removed indexed skin support');
}
