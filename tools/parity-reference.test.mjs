import assert from 'node:assert/strict';
import test from 'node:test';
import {compare} from './parity-reference.mjs';

const tolerance = {min: 0.02, max: 0.02, age: 0.001, radius: 0.1, rgba: 0.005};
const reference = {
  meta: {input: '0'.repeat(64), runner: 'fixture', version: 'v1', graph: 'another/ring.vpcf',
    hz: 64, seed: 1458, start: 411, until: 414, unsupported: [], fixedSeed: true, initialBeforeStart: true},
  steps: [
    {tick: 411, count: 6, min: [-1,0,1], max: [1,2,3], age: [0,0.015625], radius: [0.2,0.4],
      rgba: [0.1,0.5,0.8,0.9], children: ['main/child:1']},
    {tick: 412, count: 3, min: [0,0,1], max: [1,2,3], age: [0.015625,0.03125], radius: [0.2,0.4],
      rgba: [0.1,0.5,0.8,0.4], children: ['main/child:1']},
    {tick: 413, count: 0, min: null,max: null,age: null,radius: null,rgba: null,children: []},
  ],
};

test('separate counts, bounds, lifetime, appearance and child timing', () => {
  const actual = structuredClone(reference);
  actual.meta.runner = 'candidate';
  actual.steps[0].min[0] += 0.01;
  assert.equal(compare(reference, structuredClone(reference), actual, tolerance).particleSamples, 9);
  actual.steps[1].rgba[3] = 0.3;
  assert.throws(() => compare(reference, reference, actual, tolerance), /rgba outside tolerance at 412/);
  actual.steps[1].children = [];
  assert.throws(() => compare(reference, reference, actual, tolerance), /different child intervals/);
});

test('missing seed support, incomplete traces and a stale rewind cannot pass', () => {
  const candidate = structuredClone(reference);
  candidate.meta.fixedSeed = false;
  assert.throws(() => compare(reference, reference, candidate, tolerance), /unsupported/);
  candidate.meta.fixedSeed = true;
  candidate.steps.pop();
  assert.throws(() => compare(reference, reference, candidate, tolerance), /truncated/);
  const rewind = structuredClone(reference);
  rewind.steps[1].count--;
  assert.throws(() => compare(reference, rewind, reference, tolerance), /not deterministic/);
});

test('only an explicitly empty unsupported-feature list certifies a runnable trace', () => {
  for (const invalid of ['', {length: 0}, null, ['unresolved_control_point_type']]) {
    for (const index of [2, 0, 1]) {
      const trio = [reference, reference, reference].map(x => structuredClone(x));
      trio[index].meta.unsupported = invalid;
      assert.throws(() => compare(...trio, tolerance), /unsupported runner state/);
    }
  }
  assert.equal(compare(reference, structuredClone(reference), reference, tolerance).particleSamples, 9);
});
