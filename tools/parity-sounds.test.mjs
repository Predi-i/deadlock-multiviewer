import assert from 'node:assert/strict';
import test from 'node:test';
import {decodeAudience,evidence} from './parity-sounds.mjs';

const a = evidence => (id,audience,wire,tick) => evidence.add({id,audience,wire,stamp:{tick}});
test('audience is an explicit subset, repeats are not new voice lifetimes', () => {
  const x = evidence(), add = a(x);
  add(340,[3,7,3],{1:8,2:0x100,3:32},17);
  add(341,[],{1:8},18);
  add(341,[5],{1:8},18);
  add(341,[3],{1:8},19);
  add(343,[3,7],{1:8,5:Buffer.from([1])},20);
  assert.equal(x.finish().pairedStops,1);
  assert.equal(x.finish().pairedParams,1);
  assert.equal(x.finish().noAudience,1);
  assert.equal(x.finish().unmatched,2);
  assert.equal(x.finish().firstParams.slot,7);
  assert.equal(x.finish().pendingRequests,1);
  assert.equal(x.finish().firstStop.sourceIndex,32);
});

test('decode repeated recipients independently, legacy missing speaker stays null', () => {
  const event = decodeAudience(Buffer.from([0x0a,0x07,0x08,0x21,0x15,0x34,0x12,0,0,0x10,0x04,0x10,0x07]));
  assert.deepEqual(event.audience,[4,7]);
  const x = evidence(), add = a(x);
  add(340,event.audience,event.wire,1);
  add(340,[4],{1:0x21,2:4},2);
  add(341,[4],{1:0x21},3);
  assert.equal(x.finish().firstStop.sourceIndex,null);
  assert.equal(x.finish().firstStop.stamp.tick,2);
  assert.equal(x.finish().reused,1);
});
