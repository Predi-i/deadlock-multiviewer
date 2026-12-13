import assert from 'node:assert/strict';
import test from 'node:test';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {batch, jobs} from './parity-batch.mjs';

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'demo-audit-'));
  t.after(() => rmSync(dir, {recursive: true, force: true}));
  const file = join(dir, 'fixture.dem'), out = join(dir, 'reports');
  writeFileSync(file, 'placeholder');
  const census = () => ({ids: {145: {count: 1}, 500: {count: 0}}, prefix: false, other: {},
    packetCommands: 5, lastPacketCommandTick: 25});
  const execute = (_, [job, a, b, flag, trace]) => {
    const write = (target, row) => writeFileSync(target, JSON.stringify(row) + '\n');
    if (job === 'audit-particles') {
      assert.equal(flag, '--reference-trace');
      assert.equal(a, file);
      const id = 'a0be4358f0023331';
      write(b, {particle_messages: 1, undecodable_messages: 0, creates_without_resource: 0,
        resources: {[id]: {creates: 1}}, unknown_particle_kinds: {}, index_retirement: {
          releases_seen: 0, retired_after_known_create: 0, release_without_observed_create: 0,
          reused_without_release: 0, immediate_destroy_requests: 0, soft_destroy_requests: 0,
          destroy_requests_without_payload: 0,
        }});
      write(trace, {index: 17, tick: 20, kind: 0, create: {id}});
    } else if (job === 'audit-animation') {
      assert.equal(a, file);
      write(b, {tick: 22, pawn: 511, serial: 32, graph_id: 'a0be4358f0023331',
        algorithm: 2, version: 3, topology: [0, 3], dynamic: [4, 87, 255]});
    } else if (job === 'audit-pickups') {
      assert.equal(b, file);
      write(a, {[file]: {observed: {pickup: {}}}});
    } else {
      const world = job === 'audit-world';
      assert.equal(world ? a : b, file);
      write(world ? b : a, [{class: 'arbitrary', observation: {enters: 1, updates: 0, deletes: 0}}]);
    }
    return {status: 0, stderr: '[DM_AUDIT_END] ' + JSON.stringify({
      stage: job, packet_commands: 5, last_packet_command_tick: 25,
    }) + '\n'};
  };
  return {file, out, binary: process.execPath, first: 20, last: 22, census, execute};
}

test('five ordered calls with independent wire check; do not reuse old output', async t => {
  const f = fixture(t);
  const r = await batch(f);
  assert.equal(r.ok, true);
  assert.deepEqual(r.results.map(x => x.stage), jobs(f.file, f.out, 20, 22).map(x => x[0]));
  assert(r.results.every(x => x.validated && !x.exit && x.coverage.packet_commands === 5));
  assert.deepEqual(r.absent, ['500']);
  await assert.rejects(batch(f), /EEXIST/);
});

test('missing input, a truncated packet, early exit and silently shortened trace cannot pass', async t => {
  const f = fixture(t);
  await assert.rejects(batch({...f, file: f.file + '.dem'}), /ENOENT/);
  const cases = [
    {census: () => { throw Error('truncated packet'); }},
    {execute: () => ({status: 0})},
    {execute: () => ({status: 3})},
    {execute: (bin, args) => {
      const done = f.execute(bin, args);
      writeFileSync(args[4], '{"index":4');
      return done;
    }},
    {census: () => ({ids: {145: {count: 2}}})},
  ];
  for (const [i, override] of cases.entries()) {
    const out = f.out + i;
    await assert.rejects(batch({...f, out, ...override}));
    assert.equal(JSON.parse(readFileSync(join(out, 'status.json'))).ok, false);
  }
});

test('valid-looking shorter entity report cannot pass with exit zero', async t => {
  const f = fixture(t);
  const execute = (bin, args) => {
    const done = f.execute(bin, args);
    if (args[0] !== 'audit-projectiles') return done;
    // This report is valid JSON and includes a real-looking row. It is not
    // sufficient when the producer stopped before the independently read scope.
    return {...done, stderr: done.stderr.replace('"packet_commands":5', '"packet_commands":4')
      .replace('"last_packet_command_tick":25', '"last_packet_command_tick":24')};
  };
  await assert.rejects(batch({...f, execute}), /partial packet-command coverage/);
  const report = JSON.parse(readFileSync(join(f.out, 'status.json')));
  assert.equal(report.ok, false);
  assert.equal(report.results[0].validated, true);
  assert.equal(report.results[1].validated, false);
});

test('malformed, unknown PM kinds, and observed release retirements stay distinct', async t => {
  const f = fixture(t), id = 'a0be4358f0023331';
  const event = (kind, index, create) => ({tick: 20, kind, index, ...(create ? {create: {id}} : {})});
  const events = [event(0, 17, true), event(0, 17, true), event(777, 17),
    event(9, 55), event(9, 17)];
  const index_retirement = {releases_seen: 2, retired_after_known_create: 1,
    release_without_observed_create: 1, reused_without_release: 1,
    immediate_destroy_requests: 0, soft_destroy_requests: 0, destroy_requests_without_payload: 0};
  const census = () => ({...f.census(), ids: {145: {count: events.length}}});
  function rewrite(bin, args, over = {}) {
    const done = f.execute(bin, args);
    if (args[0] === 'audit-particles') {
      writeFileSync(args[2], JSON.stringify({particle_messages: events.length,
        undecodable_messages: 0, creates_without_resource: 0,
        resources: {[id]: {creates: 2}}, unknown_particle_kinds: {777: 1},
        index_retirement, ...over}));
      writeFileSync(args[4], events.map(row => JSON.stringify(row)).join('\n') + '\n');
    }
    return done;
  }
  const ok = await batch({...f, census, execute: rewrite});
  assert.deepEqual(ok.results[0].counts.index_retirement, index_retirement);
  assert.deepEqual(ok.results[0].counts.unknown_particle_kinds, {777: 1});
  await assert.rejects(batch({...f, out: f.out + '-bad', census,
    execute: (bin, args) => rewrite(bin, args, {undecodable_messages: 1})}), /malformed PM bodies/);
  await assert.rejects(batch({...f, out: f.out + '-bad-lifecycle', census,
    execute: (bin, args) => rewrite(bin, args, {index_retirement: {...index_retirement,
      retired_after_known_create: 2}})}), /retirements differ/);
});
