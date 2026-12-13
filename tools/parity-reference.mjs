// Compare bounded, offline simulation traces, not images. A trace describes
// measured particles from a reference runner; it cannot represent unsupported
// control points, seeds or child lifetimes as zero particles.
import assert from 'node:assert/strict';
import {readFileSync, statSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const measurements = {
  min: {width: 3, nonnegative: false},
  max: {width: 3, nonnegative: false},
  age: {width: 2, nonnegative: true},
  radius: {width: 2, nonnegative: true},
  rgba: {width: 4, nonnegative: true},
};

const int = (x, max) => Number.isSafeInteger(x) && x >= 0 && x <= max;
const vec = (v, width, pos) =>
  Array.isArray(v) && v.length === width && v.every(x => Number.isFinite(x) && (!pos || x >= 0));

function parseTrace(t) {
  assert(t.meta && typeof t.meta.runner === 'string' && t.meta.runner.length, 'missing runner provenance');
  assert(typeof t.meta.version === 'string' && t.meta.version.length && typeof t.meta.graph === 'string' &&
    t.meta.graph.endsWith('.vpcf'), 'missing graph or version');
  assert(/^[a-f0-9]{64}$/.test(t.meta.input), 'missing replay/setup digest');
  assert(Array.isArray(t.meta.unsupported) && t.meta.unsupported.length === 0 && t.meta.fixedSeed === true &&
    t.meta.initialBeforeStart === true && int(t.meta.seed, 0xffffffff), 'unsupported runner state');
  assert(int(t.meta.hz, 1000) && t.meta.hz > 0, 'unbounded or invalid cadence');
  const {start, until} = t.meta;
  assert(int(start, 0x7fffffff) && int(until, 0x7fffffff) && start < until && until - start <= 8192);
  assert(Array.isArray(t.steps) && t.steps.length === until - start, 'truncated samples');
  let active = 0;
  const intervals = new Map();
  for (const [i, step] of t.steps.entries()) {
    assert(step.tick === start + i && int(step.count, 1000000), 'missing tick or particle count');
    active += step.count;
    // Empty simulation must be observed explicitly, not synthesized from NaNs.
    for (const [field, {width, nonnegative}] of Object.entries(measurements)) {
      if (!step.count) assert(step[field] === null, field + ': empty step must have null metrics');
      else assert(vec(step[field], width, nonnegative), field + ': invalid metric');
    }
    if (step.count) {
      assert(step.min.every((x,j) => x <= step.max[j]), 'inverted bounds');
      for (const field of ['age', 'radius']) assert(step[field][0] <= step[field][1], 'inverted ' + field);
    }
    assert(Array.isArray(step.children) && step.children.length <= 2048);
    const distinct = new Set(step.children);
    assert(distinct.size === step.children.length, 'duplicate child lifetime');
    for (const child of distinct) {
      assert(typeof child === 'string' && /^[a-z0-9/._:-]{1,200}$/i.test(child), 'invalid child identity');
      if (!intervals.has(child)) intervals.set(child, [step.tick, step.tick + 1]);
      else {
        const interval = intervals.get(child);
        assert.equal(interval[1], step.tick, child + ': reused child lifetime, need distinct IDs');
        interval[1]++;
      }
    }
    assert(intervals.size <= 8192);
  }
  assert(active > 0, 'missing positive control');
  return {active, intervals};
}

export function compare(reference, replay, candidate, tolerance) {
  for (const field of Object.keys(measurements)) {
    assert(Number.isFinite(tolerance[field]) && tolerance[field] >= 0, 'missing tolerance ' + field);
  }
  const ref = parseTrace(reference);
  const retry = parseTrace(replay);
  const actual = parseTrace(candidate);
  assert.deepEqual(replay, reference, 'reference rewind is not deterministic');
  for (const field of ['graph','input','start','until','seed','hz']) {
    assert.equal(candidate.meta[field], reference.meta[field], 'different inputs: ' + field);
  }
  assert.deepEqual(actual.intervals, ref.intervals, 'different child intervals');
  const maxima = Object.fromEntries(Object.keys(measurements).map(k => [k, 0]));
  for (const [i, r] of reference.steps.entries()) {
    const a = candidate.steps[i];
    assert.equal(a.count, r.count, 'different count at ' + r.tick);
    if (!r.count) continue;
    for (const field of Object.keys(measurements)) {
      const gap = Math.max(...r[field].map((x,j) => Math.abs(x - a[field][j])));
      maxima[field] = Math.max(maxima[field], gap);
      assert(gap <= tolerance[field], field + ' outside tolerance at ' + r.tick);
    }
  }
  return {graph: reference.meta.graph, from: reference.meta.start, until: reference.meta.until,
    particleSamples: retry.active, childLifetimes: ref.intervals.size, maxima};
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const paths = process.argv.slice(2);
  assert(paths.length === 4, 'usage: node tools/parity-reference.mjs reference.json after-rewind.json candidate.json tolerances.json');
  function read(path) {
    assert(statSync(path).size <= 64 * 1024 * 1024, 'trace bound');
    return JSON.parse(readFileSync(path, 'utf8'));
  }
  console.log(JSON.stringify(compare(...paths.map(read))));
}
