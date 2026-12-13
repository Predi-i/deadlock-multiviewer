import test from 'node:test';
import assert from 'node:assert/strict';
import {pair} from './parity-receipts.mjs';

const run = 'fixture-06';
const flight = {name: 'launch', instance: '18446744073709551615', resource: '0000000000000abc',
  slots: '0x002', from: 4229, until: 4231, expect: 'encoded'};
const config = {run, cases: [flight, {...flight, name: 'retired', from: 4231, until: 4233, refresh: 4231, expect: 'absent'}]};
const line = (view, tick = 4230) => '[DM_PARTICLE_AUDIT] run=' + run + ' view=' + view +
  ' seq=' + tick + ' batch=4 tick=' + tick + ' slots=0x002 instance=' + flight.instance + ' resource=' + flight.resource +
  ' subsystem=1 renderer=0 pose_tick=' + tick + ' first=6 count=6 encoded=1';

test('adjacent short windows require fresh submissions in both views; preserve u64 IDs', () => {
  const p = pair(config);
  p.add('unrelated log', 'Grid');
  p.add(line('Grid', 4229).replace('0x002', '0x0ff'), 'Grid');
  p.add(line('Focus'), 'Focus');
  assert.throws(() => p.finish(), /no Grid refreshed-slot control/);
  p.add(line('Grid', 4232).replace(flight.instance, '4'), 'Grid');
  assert.throws(() => p.finish(), /no Grid refreshed-slot control/);
  for (const view of ['Grid', 'Focus']) p.add(line(view, 4231).replace(flight.instance, '4'), view);
  assert.deepEqual(p.finish().indexCounts[0], {name: 'launch', Grid: 6, Focus: 6});
  assert.throws(() => p.add(line('Grid', 4231).replace('batch=4', 'batch=5'), 'Grid'), /unexpected/);
});

test('missing the two-tick launch, wrong slots, another instance or another graph cannot pass', () => {
  for (const grid of ['', line('Grid', 4228), line('Grid').replace('0x002', '0x008'),
    line('Grid').replace(flight.instance, '18446744073709551614'),
    line('Grid').replace('abc', 'abb')]) {
    const p = pair(config);
    p.add(grid, 'Grid');
    p.add(line('Focus'), 'Focus');
    assert.throws(() => p.finish(), /no Grid/);
  }
  assert.throws(() => pair({run, cases: [config.cases[1]]}), /control/);
});

test('truncated, stale, empty, ambiguous and unencoded logs fail closed', () => {
  for (const s of ['truncated=1', 'run=earlier-run', 'count=0', 'pose_tick=1', 'encoded=0',
    'first=4294967295', 'slots=0x000', 'slots=0x005']) {
    const field = s.split('=')[0];
    const raw = s.startsWith('truncated') ? line('Focus') + ' ' + s :
      line('Focus').replace(new RegExp(field + '=\\S+'), s);
    assert.throws(() => pair(config).add(raw, 'Focus'));
  }
  assert.throws(() => pair(config).add(line('Grid') + ' count=6', 'Grid'));
  assert.throws(() => pair(config).add(line('Grid'), 'Focus'));
  const check = pair(config);
  check.add(line('Grid'), 'Grid');
  assert.throws(() => check.add(line('Grid'), 'Grid'), /duplicate receipt/);
  assert.throws(() => check.add(line('Grid', 4231).replace('seq=4231 batch=4', 'seq=4230 batch=5'), 'Grid'),
    /one extraction cannot publish several ticks/);
  assert.throws(() => check.add(line('Grid').replace('0x002', '0x00a').replace('first=6', 'first=12'), 'Grid'),
    /batch changed visible slots/);
  check.add(line('Focus'), 'Focus');
  assert.throws(() => check.add(line('Focus').replace('batch=4', 'batch=5').replace('0x002', '0x008'), 'Focus'),
    /Focus changed slot/);
  // An actual separate extraction during pause is still valid.
  check.add(line('Focus').replace('seq=4230', 'seq=4240'), 'Focus');
});
