import assert from 'node:assert/strict';
import test from 'node:test';
import {selectors} from './parity-fixtures.mjs';

const source = 'd'.repeat(64), resource = '723456789abcd080';
// Deliberately fictitious enum values. Real ones come from the pinned protocol.
const kinds = {create: [31], update: [40], release: [27], destroy: [91], group: [92], other: []};
const make = (tick, index, kind, owner = null) => ({tick, index, kind,
  ...(kind === 31 ? {create: {owner, id: resource}} : {}),
  ...(kind === 91 ? {destroy: {immediate: true}} : {})});

test('same-index reuse never transfers bindings, group events do not fabricate stops', () => {
  const s = selectors({source, expected: 10, kinds});
  [
    make(14, 17, 31, 0x4005), {...make(14, 17, 40), binding: {handle: 49156, point: 0}},
    make(15, 17, 31, 0x8005), make(15, 98, 31, 5), make(15, 98, 91),
    make(16, 98, 27), make(17, 98, 40), make(18, 17, 92), make(18, 17, 100),
    make(19, 17, 27),
  ].forEach(x => s.add(x));
  const result = s.finish(), r = result.resources[resource];
  assert.equal(result.reused, 1);
  assert.equal(result.afterRelease, 1);
  assert.equal(result.groupRequests, 1);
  assert.equal(result.unknown[100], 1);
  assert.equal(result.openIndices, 0);
  assert.equal(r.first.firstBinding.handle, 49156);
  assert.equal(r.first.end.type, 'reused');
  assert.equal(r.repeated.firstBinding, undefined);
  assert.equal(r.repeated.serial, 2);
  assert.equal(r.overlap.serial, null);
  assert.equal(r.repeated.end.type, 'release');
  assert.equal(r.shortest.index, 98);
  assert.equal(r.immediateStop.end.pmOrder, 4);
  assert.equal(r.peak, 2);
  assert.equal(r.live, 0);
});

test('incomplete data, timing drift and an ambiguous schema require explicit review', () => {
  assert.throws(() => selectors({source, expected: 8, kinds: {...kinds, update: [31]}}));
  const s = selectors({source, expected: 3, kinds});
  s.add(make(14, 1, 31));
  assert.throws(() => s.finish(), /truncated/);
  assert.throws(() => s.add(make(10, 1, 91)), /order/);
});
