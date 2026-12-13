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
  const census = () => ({ids: {145: {count: 1}, 500: {count: 0}}, prefix: false, other: {}});
  const execute = (_, [job, a, b, flag, trace]) => {
    const write = (target, row) => writeFileSync(target, JSON.stringify(row) + '\n');
    if (job === 'audit-particles') {
      assert.equal(flag, '--reference-trace');
      assert.equal(a, file);
      const id = 'a0be4358f0023331';
      write(b, {particle_messages: 1, undecodable_messages: 0, creates_without_resource: 0,
        resources: {[id]: {creates: 1}}});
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
    return {status: 0};
  };
  return {file, out, binary: process.execPath, first: 20, last: 22, census, execute};
}

test('five ordered calls with independent wire check; do not reuse old output', async t => {
  const f = fixture(t);
  const r = await batch(f);
  assert.equal(r.ok, true);
  assert.deepEqual(r.results.map(x => x.stage), jobs(f.file, f.out, 20, 22).map(x => x[0]));
  assert(r.results.every(x => x.validated && !x.exit));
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
