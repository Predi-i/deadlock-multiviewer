import assert from 'node:assert/strict';
import test from 'node:test';
import {families, OfflineCueMixer} from './parity-listener-family.mjs';

const origin = [0, 0, 0], right = [1, 0, 0];
const assets = families.map((family, i) => ({key: 'fixture/'+family, family, rate: 48000,
  clips: [new Float32Array([0.75, 0.25])], priority: i, gain: 0.5,
  loop: family === 'environment' || family === 'music'}));
const cue = (p, asset, i, over = {}) => ({asset: asset.key, family: asset.family,
  audience: [7], guid: 900 + i, generation: 1, epoch: p.epoch, frame: p.frame,
  ...(i < 5 ? {source: 'world', position: [5, 0, 0], reach: 10} : {source: 'nonspatial'}),
  ...over});
const make = settings => {
  const p = new OfflineCueMixer({assets, ...settings});
  p.listen(7, origin, right);
  return p;
};

test('seven declared family envelopes, loops, finite cleanup and silent default', () => {
  const off = make();
  assert.equal(off.start(cue(off, assets[0], 0)), undefined);
  assert(off.render(1).every(x => x === 0));
  for (const [i, asset] of assets.entries()) {
    const p = make({enabled: true});
    assert(p.start(cue(p, asset, i)), asset.family);
    const out = p.render(3);
    if (i < 5) assert.equal(out[0], 0);
    else assert.equal(out[0], out[1]);
    assert(out[1] > 0);
    if (asset.loop) {
      assert.equal(out[5], out[1]);
      assert.equal(p.active, 1);
    } else {
      assert.equal(out[5], 0);
      assert.equal(p.active, 0);
    }
  }
});

test('wrong audience, old frame, unknown asset, reassigned actor and wrong family are silent', () => {
  const p = make({enabled: true});
  const q = cue(p, assets[0], 0);
  for (const over of [{audience: []}, {audience: [8]}, {audience: [7, 12]}, {frame: 2},
    {asset: 'fixture/unknown'}, {family: 'item'}, {source: 'nonspatial'},
    {position: [0, NaN, 0]}, {source: 'actor', actor: {index: 17, serial: 3}}]) {
    assert.equal(p.start({...q, ...over}), undefined);
  }
  const actor = {index: 17, serial: 1031};
  assert.equal(p.start({...q, source: 'actor', actor}, () => ({index: 17, serial: 2055})), undefined);
  assert(p.start({...q, source: 'actor', actor}, () => actor));
  assert.equal(p.start({...q, source: 'actor', actor}, () => actor), undefined);
  assert.equal(p.start(cue(p, assets[6], 6, {position: [1, 2, 3]})), undefined);
  assert.equal(p.active, 1);
});

test('one slot, pause, rewind guard, priority and deterministic asset data', () => {
  const asset = assets[6];
  const changed = {...asset, clips: [new Float32Array([0.5]), new Float32Array([0.25])]};
  const p = make({enabled: true, limit: 1, assets: [...assets.slice(0, -1), changed]});
  const q = cue(p, changed, 6);
  const a = p.start(cue(p, assets[0], 0));
  const b = p.start(q);
  assert(b && !p.stop(a));
  assert.equal(p.start(cue(p, assets[1], 1)), undefined);
  changed.clips[b.selected][0] = NaN;
  p.pause(true);
  assert.equal(p.start(cue(p, assets[2], 2)), undefined);
  assert(p.render(2).every(x => x === 0));
  assert.equal(p.frame, 0);
  p.pause(false);
  assert(p.render(2).every(x => Number.isFinite(x) && x > 0));
  p.seek(0);
  assert.equal(p.stop(b), false);
  assert.equal(p.start(q), undefined);
  const fresh = p.start(cue(p, changed, 6));
  assert.equal(fresh.selected, b.selected);
  p.listen(8, origin, right);
  assert.equal(p.active, 0);
  assert(!p.stop(fresh));
  assert(p.render(1).every(x => x === 0));
  assert.throws(() => make({assets: [{...asset, rate: 44100}]}), /Assertion/);
});

test('active actor loops stop on a full-generation swap without waiting for a new cue', () => {
  const p = make({enabled: true});
  const actor = {index: 17, serial: 1031};
  let current = actor;
  const q = cue(p, assets[4], 4, {source: 'actor', actor});
  const t = p.start(q, () => current);
  assert(t && p.active === 1 && p.render(1)[1] > 0);
  current = {index: 17, serial: 2055}; // equal low bits, different full lifetime
  assert(p.render(2).every(x => x === 0));
  assert.equal(p.active, 0);
  assert.equal(p.stop(t), false);
  assert.equal(p.start({...q, frame: p.frame}, () => current), undefined);
});

test('one live generation per GUID, late lower generations and stale stops cannot revive it', () => {
  const p = make({enabled: true});
  const base = cue(p, assets[6], 6);
  const old = p.start(base);
  const first = p.render(1);
  const newer = p.start({...base, frame: p.frame, generation: 2});
  assert(newer && p.active === 1);
  assert.deepEqual(p.render(1), first);
  assert.equal(p.start({...base, frame: p.frame}), undefined);
  assert(!p.stop(old) && p.stop(newer) && p.active === 0);
  assert.equal(p.start({...base, frame: p.frame}), undefined);
});

test('extreme points cannot overflow spatial math or advance the clock on invalid length', () => {
  const p = make({enabled: true});
  assert.throws(() => p.listen(7, [-Number.MAX_VALUE, 0, 0], right), /invalid physical/);
  assert.equal(p.start(cue(p, assets[0], 0, {position: [Number.MAX_VALUE, 0, 0]})), undefined);
  assert.throws(() => p.render(0), /invalid render interval/);
  assert.equal(p.frame, 0);
});
