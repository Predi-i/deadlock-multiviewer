import assert from 'node:assert/strict';
import test from 'node:test';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {checkScope, countTests, inputs, runRequired, step} from './parity-gate.mjs';

function temp(t) {
  const dir = mkdtempSync(join(tmpdir(), 'parity-gate-'));
  t.after(() => rmSync(dir, {recursive: true, force: true}));
  return dir;
}

test('do not pass missing fixtures, empty summaries or skipped tests', () => {
  const good = '# tests 2\n# pass 2\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n';
  assert.equal(countTests('node', good).pass, 2);
  assert.throws(() => countTests('node', good.replace('skipped 0', 'skipped 1')));
  assert.equal(countTests('python', 'Ran 2 tests in 0.02s\n\nOK\n').pass, 2);
  assert.throws(() => countTests('python', 'Ran 3 tests in 0.02s\n\nOK (skipped=1)\n'));
  assert.throws(() => countTests('rust', 'test result: ok. 0 passed; 0 failed; 1 ignored'));
  assert.deepEqual(countTests('rust', 'test result: ok. 4 passed; 0 failed; 3 ignored'), {pass: 4, ignored: 3});
});

test('missing resources and patch drift block acceptance', async t => {
  const out = temp(t), path = join(out, 'input'), pins = join(out, 'manifest');
  const digest = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
  writeFileSync(pins, JSON.stringify([{id: 'fixture', path, sha256: digest}]));
  await assert.rejects(inputs(pins), /ENOENT/);
  writeFileSync(path, 'abc');
  assert.equal((await inputs(pins)).fixture, digest);
  writeFileSync(path, 'abd');
  await assert.rejects(inputs(pins), /drift/);
});

test('child failures, ignored exits and stale log files never yield a green step', t => {
  const out = temp(t);
  const run = (name, status, mode = 'check') =>
    step(out, name, 'test', [], mode, out, () => ({status, stdout: ''}));
  assert.equal(run('renderer', 1).ok, false);
  assert.equal(run('empty', 0, 'node').ok, false);
  assert.equal(run('timeout', null).ok, false);
  assert.throws(() => run('renderer', 0), /EEXIST/);
});

test('failed receipts cannot start Rust even when requested', () => {
  const stages = [['node'], ['receipts'], ['review'], ['strict'], ['native']];
  for (const failure of ['receipts', null]) {
    const report = {omitted: []}, seen = [];
    const result = runRequired(stages, label => {
      seen.push(label);
      return {ok: label !== failure};
    }, report);
    if (failure) {
      assert.equal(result, false);
      assert.equal(report.failure, 'receipts');
      assert.deepEqual(seen, ['node', 'receipts']);
      assert.deepEqual(report.omitted, ['review: prerequisite failed', 'strict: prerequisite failed',
        'native: prerequisite failed']);
    } else {
      assert.equal(result, true);
      assert.deepEqual(seen, stages.map(stage => stage[0]));
      assert.deepEqual(report.omitted, []);
    }
  }
});

test('do not accept matching pins for files different from the chosen receipts', async t => {
  const out = temp(t), path = join(out, 'fresh.log'), stale = join(out, 'stale.log');
  const pins = join(out, 'pins.json'), digest = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
  writeFileSync(path, 'abc'); writeFileSync(stale, 'abc');
  writeFileSync(pins, JSON.stringify([{id: 'receipt', path, sha256: digest}]));
  assert.equal((await inputs(pins, [path])).receipt, digest);
  await assert.rejects(inputs(pins, [stale]), /scope file is not pinned/);
});

test('reject old code, another receipt run or another recording pin', () => {
  const code = 'a'.repeat(64), sha = 'b'.repeat(64), pins = {demo: sha};
  const cases = {run: 'chosen-run'};
  const scope = {run: cases.run, code, recordingPin: 'demo', recordingSha256: sha};
  checkScope(scope, cases, pins, code);
  assert.throws(() => checkScope({...scope, code: 'c'.repeat(64)}, cases, pins, code), /code drift/);
  assert.throws(() => checkScope({...scope, run: 'other'}, cases, pins, code), /receipt run/);
  assert.throws(() => checkScope({...scope, recordingPin: 'constructor'}, cases, pins, code), /recording/);
  assert.throws(() => checkScope(scope, cases, {demo: 'd'.repeat(64)}, code), /recording/);
});
