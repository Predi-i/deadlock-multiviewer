import test from 'node:test';
import { strict as assert } from 'node:assert';
import { inspectActorEvents, matchEventOwner, projectActorEvent } from './actor-events.mjs';

const asBits = (v) => new Uint32Array(new Float32Array([v]).buffer)[0];
const a = (7 << 14) | 19;
const b = (300 << 14) | 41;

// Inject only decoded submessages so tests need neither demos nor another wire reader.
const decoded = new Map();
const nested = (f) => {
  const ref = new Uint8Array();
  decoded.set(ref, f);
  return ref;
};
const fields = (ref) => {
  if (!decoded.has(ref)) throw Error('malformed nested message');
  return decoded.get(ref);
};
const vector = (...xyz) => nested(Object.fromEntries(xyz.map((v, i) => [i+1, asBits(v)])));
const debris = (h) => ({1: nested({1: h}), 2: vector(1, -2, 0), 4: vector(12, 0.25, 4)});

test('debris is not a destruction event, with and without explicit damage', () => {
  for (const target of [a, b]) {
    const event = projectActorEvent(500, debris(target), fields);
    assert.deepEqual(event, {role: 'debris', target, position: [1, -2, 0], force: [12, .25, 4], damage: null, radial: null});
    const raw = {...debris(target), 3: asBits(0), 5: asBits(0.5)};
    assert.equal(projectActorEvent(500, raw, fields).damage, 0);
    assert.equal(projectActorEvent(500, raw, fields).radial, 0.5);
  }
  assert.equal(projectActorEvent(500, null, fields), null);
  assert.equal(projectActorEvent(501, debris(a), fields), null);
});

test('a stale, hidden or absent entity is never a matching actor', () => {
  for (const target of [a, b]) {
    const serial = target >>> 14;
    const index = target & 0x3fff;
    const actor = {serial, visible:true};
    const at = (i) => i === index ? actor : null;
    assert.equal(matchEventOwner(target, at), actor);
    assert.equal(matchEventOwner(target ^ (1 << 14), at), null);
    assert.equal(matchEventOwner(target + 1, at), null);
    actor.visible = false;
    assert.equal(matchEventOwner(target, at), null);
    assert.equal(matchEventOwner(target, () => undefined), null);
  }
  for (const h of [null, 0, -1, 0xff_ffff, 0xffff_ffff, NaN, 2.5]) {
    assert.equal(matchEventOwner(h, () => { throw Error('invalid handle queried'); }), null);
  }
});

test('invalid vectors and handles remain absent, including a partial nested vector', () => {
  const x = projectActorEvent(500, {1: new Uint8Array(), 2: vector(0, 0), 4: vector(1, 2, NaN), 3: asBits(Infinity)}, fields);
  for (const key of ['target','position','force','damage']) assert.equal(x[key], null);
  for (const h of [0, -1, 0xff_ffff, 0xffff_ffff]) {
    assert.equal(projectActorEvent(500, debris(h), fields).target, null);
  }
});

test('objective, rejuv and pickup messages stay distinct; a damage edge is not a kill', () => {
  const death = projectActorEvent(347, {1:2, 3:a, 5:b, 7:0, 8:vector(3,4,5)}, fields);
  assert.equal(death.role, 'bossKilled');
  assert.equal(death.remaining, 0);
  assert.deepEqual(death.position, [3,4,5]);
  assert.deepEqual(projectActorEvent(348, {1:3, 2:5, 3:b}, fields),
    {role:'bossDamaged', target:b, team:3, objective:5});
  assert.deepEqual(projectActorEvent(349, {}, fields), {role:'midBossSpawned'});
  assert.deepEqual(projectActorEvent(350, {1:2, 2:b, 3:3, 4:0}, fields),
    {role:'rejuvenatorStatus', killingTeam:2, pawn:b, team:3, event:0});
  assert.deepEqual(projectActorEvent(372, {1:a, 2:b, 3:15}, fields),
    {role:'bagPickup', pickup:a, victim:b, gold:15});
});

test('bounded inspection keeps simultaneous targets and repeated observations without synthesizing death', () => {
  for (const file of ['test.bin','test.dem']) {
    const events = [];
    const wire = {
      fields,
      *commands() {
        for (const tick of [3,4,5]) {
          const rows = tick === 3 ? [a, a, b] : [b];
          yield {cmd:7, tick, data:file.endsWith('.bin') ? rows : nested({3:rows})};
        }
      },
      packet(rows, wanted, consume) {
        assert(wanted.has(500));
        rows.forEach((v, i) => consume(500, i, debris(v)));
      },
    };
    const result = inspectActorEvents(file, 4, wire, (event) => events.push(event));
    assert.deepEqual(result.debris, {events:4, pairs:3, ticks:2, targets:2, finiteVectors:4, damage:0, radial:0});
    assert.equal(result.prefix, true);
    assert.equal(events.length, 4);
    assert.deepEqual(events.map((e) => e.order), [0,1,2,0]);
    assert.deepEqual(result.counts, {debris:4});
    assert.throws(() => inspectActorEvents(file, NaN, wire));
  }
});
