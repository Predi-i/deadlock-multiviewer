import assert from 'node:assert/strict';
import test from 'node:test';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {countTests, inputs, step} from './parity-gate.mjs';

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
