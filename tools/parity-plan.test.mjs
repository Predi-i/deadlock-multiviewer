import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { inventory, readWork, review } from './parity-plan.mjs';

const load = owner => readFileSync(new URL('../docs/parity/' + owner + '.md', import.meta.url), 'utf8');
const mutate = edit => () => readWork(owner => owner === 'A' ? edit(load(owner)) : load(owner));
const replaceFirst = (state, record) => mutate(text => text.replace(/^\| A01 .*$/m, line => {
  const cells = line.split('|');
  cells[3] = ' ' + state + ' ';
  cells[6] = ' ' + record + ' ';
  return cells.join('|');
}));

test('six assignments stay complete, unique and in their own file', () => {
  assert.equal(readWork().filter(row => !row.id.includes('+')).length, 84);
  assert.throws(mutate(t => t.replace(/^\| A01 .*$/m, '')), /Missing task/);
  assert.throws(mutate(t => t.replace('| A02 |', '| A01 |')), /Duplicate/);
  assert.throws(mutate(t => t.replace('| A02 |', '| B02 |')), /misplaced/);
  assert.throws(mutate(t => t.replace('Record commit,', 'Omit commit,')), /Baseline scope/);
});

test('all six migrations retain their work and acceptance requirements', () => {
  assert.equal(readWork().filter(row => row.id.endsWith('+001')).length, 6);
  assert.throws(mutate(t => t.replace(/^\| A\+\d+ .*$/gm, '')), /Mandatory migration/);
  assert.throws(mutate(t => t.replace('Inventory production branches', 'Ignore production branches')), /Mandatory migration/);
});

test('additional findings stay in the queue and use the same evidence rules', () => {
  const fresh = owner => load(owner).replace(/^\s*\|\s*[A-F]\+(?!001\s).*$/gm, '');
  const append = (id, state) => () => readWork(owner => fresh(owner) + (owner === 'A'
    ? '\n| ' + id + ' | 2 | ' + state + ' | New cue | Replay twice | test=fixture result=pass |' : ''));
  assert.equal(append('A+002', 'REVIEW')().find(row => row.id === 'A+002').state, 'REVIEW');
  assert.throws(append('A+003', 'OPEN'), /expected A\+002/);
  assert.throws(append('A+002', 'DONE'), /independent review/);
});

test('open work needs a next action when blocked and closed work needs a review', () => {
  assert.throws(replaceFirst('BLOCKED', 'missing demo'), /next action/);
  assert.throws(replaceFirst('REVIEW', 'progress'), /test or result/);
  assert.throws(replaceFirst('DONE', 'test=baseline result=passed'), /independent review/);
  assert.equal(replaceFirst('DONE', 'test=baseline result=passed review=lead')()[0].state, 'DONE');
});

test('historical input is parsed as data and rejects other reports', () => {
  assert.throws(() => inventory(''), /data block/);
  assert.throws(() => inventory('<script id="data" type="application/json">[]</script>'), /changed/);
});

test('missing, duplicate, reassigned and undocumented decisions fail', () => {
  const x = {id: 'state-1', task: 'B06', key: '0 / MATERIAL_OVERRIDE', status: 'OPEN', evidence: ''};
  const y = {...x, id: 'hero-1', task: 'B01', key: 'Infernus'};
  const rows = [x, y];
  assert.equal(review(rows, [y, x]), 2);
  assert.throws(() => review(rows, [x]), /Missing inventory/);
  assert.throws(() => review(rows, [x, x]), /duplicated/);
  assert.throws(() => review(rows, [x, {...y, task: 'B02'}]), /reassigned/);
  assert.throws(() => review(rows, [x, {...y, status: 'VERIFIED'}]), /No evidence/);
  assert.throws(() => review(rows, [x, {...y, status: 'PARTIAL', evidence: 'case'}]), /next action/);
  assert.equal(review(rows, [x, {...y, status: 'VERIFIED', evidence: 'fixture 1'}]), 1);
});
