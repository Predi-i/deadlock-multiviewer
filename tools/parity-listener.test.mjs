import assert from 'node:assert/strict';
import test from 'node:test';
import {ListenerProbe} from './parity-listener.mjs';

const origin = [0, 0, 0], right = [1, 0, 0];
const request = (p, other = {}) => ({slot: 7, guid: 107, generation: 1, epoch: p.epoch,
  clips: [new Float32Array([1, 0.5])], loop: true, source: [5, 0, 0], reach: 10, ...other});
const make = settings => {
  const p = new ListenerProbe(settings);
  p.listen(7, origin, right);
  return p;
};

test('silent default, finite samples, only one listener, pause and loop continuity', () => {
  const disabled = make();
  assert.equal(disabled.start(request(disabled)), undefined);
  assert(disabled.render(5).every(x => x === 0));
  const p = make({enabled: true});
  assert.equal(p.start(request(p, {slot: 8})), undefined);
  assert.throws(() => p.start(request(p, {clips: [new Float32Array([NaN])]})));
  const handle = p.start(request(p));
  assert.equal(p.start(request(p)), undefined);
  assert.deepEqual([...p.render(1)], [0, 0.5]);
  p.pause(true);
  assert(p.render(256).every(x => x === 0));
  assert.equal(p.frame, 1);
  p.pause(false);
  assert.deepEqual([...p.render(3)], [0, 0.25, 0, 0.5, 0, 0.25]);
  p.listen(7, [10, 0, 0], right);
  assert.deepEqual([...p.render(1)], [0.5, 0]);
  p.listen(7, [15, 0, 0], right);
  assert.deepEqual([...p.render(1)], [0, 0]);
  p.listen(8, origin, right);
  assert.equal(p.active, 0);
  assert.equal(p.stop(handle), false);
});

test('one-shot cleanup, GUID reuse, stale stop after rewind, deterministic variants', () => {
  const p = make({enabled: true});
  const variants = {loop: false, clips: [1, 0.25, -0.5].map(x => new Float32Array([x]))};
  const old = p.start(request(p, variants));
  const samples = p.render(8);
  assert.equal(p.active, 0);
  assert.equal(p.start(request(p, variants)), undefined);
  assert(p.start(request(p, {...variants, generation: 2})));
  assert(!p.stop(old));
  const stale = request(p);
  p.seek(0);
  assert.equal(p.start(stale), undefined);
  const fresh = p.start(request(p, variants));
  assert.equal(fresh.selected, old.selected);
  assert(!p.stop(old));
  assert.deepEqual(p.render(8), samples);
});

test('priority bound and normalized non-spatial sums', () => {
  const p = make({enabled: true, limit: 2});
  const voices = [0, 1, 0, 2].map((priority, guid) => p.start(request(p, {priority, guid, source: null})));
  assert.equal(voices[2], undefined);
  assert.equal(p.active, 2);
  assert(!p.stop(voices[0]));
  assert.deepEqual([...p.render(1)], [1, 1]);
  assert(p.stop(voices[1]) && p.stop(voices[3]));
  assert.equal(p.active, 0);
});
