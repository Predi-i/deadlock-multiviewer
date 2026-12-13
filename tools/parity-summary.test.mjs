import assert from 'node:assert/strict';
import test from 'node:test';
import {summarize} from './parity-summary.mjs';

const base = [{id:'archive-1', task:'D12', key:'some.vpcf', status:'OPEN', evidence:''},
  {id:'archive-2', task:'D12', key:'other.vpcf', status:'OPEN', evidence:''}];
const args = options => ({
  expected: new Map([['D',base]]), actual: new Map([['D',base]]),
  sources: [{name:'12.dem', prefix:false, build:100, classes:{0:'Proj',1:'Proj'}, pmKinds:{0:7}, abilityKeys:{ability_a:2}},
    {name:'13.dem', prefix:false, build:200, classes:{0:'Proj',1:'Actor'}, pmKinds:{0:0}, abilityKeys:{ability_a:3}}],
  graphs: [{key:'some.vpcf', creates:7, availability:'mounted', renderers:['sprite','sprite'], direct_gaps:['gain','gain']},
    {key:'other.vpcf', creates:0, availability:'unmounted', renderers:[], direct_gaps:[]}], ...options,
});
test('count per-source observations and once per resource, not once per child edge', async () => {
  const report = await summarize(args());
  assert.equal(report.creates,7);
  assert.equal(report.observedGraphs,1);
  assert.equal(report.abilities.ability_a,5);
  assert.equal(report.classSources.Proj,2);
  assert.equal(report.rendererRoots.sprite.roots,1);
  assert.equal(report.observedGaps.gain,7);
});
test('unknown, repeated and missing graph keys and partial sources fail closed', async () => {
  const {graphs,sources} = args();
  await assert.rejects(summarize(args({graphs:[graphs[0],graphs[0]]})), /duplicate/);
  await assert.rejects(summarize(args({graphs:[graphs[0]]})), /unjoined/);
  await assert.rejects(summarize(args({sources:[{...sources[0],prefix:true}]})), /complete input/);
  await assert.rejects(summarize(args({sources:[{...sources[0],pmKinds:{0:8}}]})), /CREATE total/);
});
