import test from 'node:test';
import assert from 'node:assert/strict';
import {pair} from './parity-receipts.mjs';

const run = 'fixture-06';
const flight = {name: 'launch', instance: '18446744073709551615', resource: '0000000000000abc',
  slots: '0x002', from: 4229, until: 4231, expect: 'encoded'};
const config = {run, cases: [flight, {...flight, name: 'retired', from: 4231, until: 4233, refresh: 4231, expect: 'absent'}]};
const line = (view, tick = 4230) => '[DM_PARTICLE_AUDIT] run=' + run + ' view=' + view +
  ' seq=' + tick + ' batch=4 tick=' + tick + ' slots=0x002 instance=' + flight.instance + ' resource=' + flight.resource +
  ' subsystem=1 renderer=0 pose_tick=' + tick + ' first=0 count=6 batch_total=6 encoded=1';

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
  assert.throws(() => check.add(line('Grid'), 'Grid'), /duplicate, overlapping or missing receipt/);
  assert.throws(() => check.add(line('Grid', 4231).replace('seq=4231 batch=4', 'seq=4230 batch=5'), 'Grid'),
    /one extraction cannot publish several ticks/);
  assert.throws(() => check.add(line('Grid').replace('0x002', '0x00a').replace('first=0', 'first=6').replace('batch_total=6', 'batch_total=12'), 'Grid'),
    /batch changed visible slots/);
  check.add(line('Focus'), 'Focus');
  assert.throws(() => check.add(line('Focus').replace('batch=4', 'batch=5').replace('0x002', '0x008'), 'Focus'),
    /Focus changed slot/);
  // An actual separate extraction during pause is still valid.
  check.add(line('Focus').replace('seq=4230', 'seq=4240'), 'Focus');
});

test('requires a complete ordered partition even when the earlier span is unrelated', () => {
  const p = pair(config);
  for (const view of ['Grid', 'Focus']) {
    const target = line(view).replace('first=0','first=6').replace('batch_total=6','batch_total=12');
    const earlier = target.replace('first=6','first=0').replace(flight.instance,'4');
    const standalone = pair(config);
    assert.throws(() => standalone.add(target,view), /missing receipt range/);
    const wrongTail = pair(config);
    wrongTail.add(earlier,view);
    assert.throws(() => wrongTail.finish(), /missing final/);
    assert.throws(() => wrongTail.add(target.replace('first=6','first=0'),view), /overlapping/);
    assert.throws(() => wrongTail.add(target.replace('batch_total=12','batch_total=18'),view), /changed index count/);
    const tooBig = pair(config);
    assert.throws(() => tooBig.add(target.replace('batch_total=12','batch_total=11'),view), /unbounded range/);
    p.add(earlier,view);
    p.add(target,view);
    p.add(line(view,4231).replace(flight.instance,'4'),view);
  }
  assert.deepEqual(p.finish().indexCounts[0], {name:'launch',Grid:6,Focus:6});
});

test('contiguous receipts still need complete quad primitives for every instance', () => {
  for (const view of ['Grid', 'Focus']) {
    for (let split = 1; split < 6; split++) {
      const first = line(view).replace(flight.instance, '4').replace('count=6', 'count=' + split);
      const last = line(view).replace('first=0 count=6', 'first=' + split + ' count=' + (6 - split));
      assert.throws(() => pair(config).add(first, view), /splits a quad/);
      assert.throws(() => pair(config).add(last, view), /splits a quad/);
    }
    assert.throws(() => pair(config).add(line(view).replace('batch_total=6', 'batch_total=7'), view),
      /splits a quad/);
  }
});

test('same-tick wrong extraction supplies neither a positive nor a negative repeat control', () => {
  const seq = {Grid:['7000','7002'],Focus:['9000','9002']};
  const p = pair({run,cases:config.cases.map(c=>({...c,sequence:seq}))});
  p.add(line('Grid'),'Grid');
  p.add(line('Focus'),'Focus');
  assert.throws(() => p.finish(), /no Grid submission/);
  p.add(line('Grid').replace('seq=4230','seq=7000'),'Grid');
  p.add(line('Focus').replace('seq=4230','seq=9000'),'Focus');
  for (const view of ['Grid','Focus']) p.add(line(view,4231).replace(flight.instance,'4'),view);
  assert.throws(() => p.finish(), /no Grid refreshed-slot control/);
  p.add(line('Grid',4231).replace('seq=4231','seq=7001').replace(flight.instance,'4'),'Grid');
  assert.throws(() => p.finish(), /no Focus refreshed-slot control/);
  p.add(line('Focus',4231).replace('seq=4231','seq=9001').replace(flight.instance,'4'),'Focus');
  assert.deepEqual(p.finish().indexCounts[0], {name:'launch',Grid:6,Focus:6});
});
