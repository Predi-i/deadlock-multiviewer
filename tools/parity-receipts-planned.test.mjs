
import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {pair,pairWithInventory,readPinnedPlan} from './parity-receipts-planned.mjs';
const run = 'a08-pair-demo', captureId = '20'.repeat(32), id = '166', resource = '0000000000000001';
const config = {run, cases:[{name:'main', instance:id, resource, slots:'0x002', from:100, until:102, expect:'encoded'}]};
const VIEWS=['Grid','Focus'];
const writes=(view,{seq='700',batch=4,tick=100,instance=id,slots='0x002',first=0,count=6,batch_total=6}={})=>
  '[DM_PARTICLE_AUDIT] '+Object.entries({run,view,seq,batch,tick,slots,instance,resource,subsystem:1,renderer:0,pose_tick:tick,first,count,batch_total,encoded:1})
    .map(([k,v])=>k+'='+v).join(' ');
const decisions=VIEWS.flatMap(view=>[
  {view,seq:'700',batch:4,tick:100,slots:2,total:6,status:'expect-encoded'},
  {view,seq:'700',batch:8,tick:100,slots:2,total:12,status:'expect-encoded'},
  {view,seq:'700',batch:10,tick:100,slots:2,total:0,status:'skip',reason:'budget'},
]);
const plan={run,captureId,decisions};
const mk=()=>pairWithInventory(config,plan,captureId);
function fillBase(p) { for(const view of VIEWS) p.add(writes(view),view); }
function fillExtra(p, view) {
  p.add(writes(view,{batch:8,instance:'900',batch_total:12}),view);
  p.add(writes(view,{batch:8,instance:'901',first:6,batch_total:12}),view);
}
test('legacy accepts a lost entire batch; the inventory rejects missing Grid or Focus independently',()=>{
  const old=pair(config); fillBase(old); assert.equal(old.finish().indexCounts[0].Grid,6);
  for(const view of VIEWS) { const p=mk(); fillBase(p); fillExtra(p,view); assert.throws(()=>p.finish(),/whole planned batch missing/); }
});
test('all batch partitions and explicit skip retained when independently planned',()=>{
  const p=mk(); fillBase(p); for(const v of VIEWS) fillExtra(p,v);
  const proof=p.finish(); assert.equal(proof.independentPlannedGeometry,4); assert.deepEqual(proof.plannedSkipped,{budget:2});
});
test('wrong prepared batch tick, slots and total never satisfy inventory at same count/clock',()=>{
  for(const patch of [{tick:101},{batch_total:12},{slots:'0x004'}]) assert.throws(()=>mk().add(writes('Grid',patch),'Grid'),/different prepared/);
  assert.throws(()=>mk().add(writes('Focus',{seq:'701'}),'Focus'),/unplanned/);
});
test('only actual partition counts, not receipt existence, and skipped rows may not produce ranges',()=>{
  const p=mk(); fillBase(p); p.add(writes('Grid',{batch:8,batch_total:12}),'Grid');
  assert.throws(()=>p.finish(),/missing final receipt range/);
  assert.throws(()=>mk().add(writes('Grid',{batch:10}),'Grid'),/explicitly skipped batch/);
});
test('unknown, repeated and wrong capture decisions fail before receipt admission',()=>{
  assert.throws(()=>pairWithInventory(config,plan,'13'.repeat(32)),/unexpected plan capture/);
  assert.throws(()=>pairWithInventory(config,{...plan,decisions:[...decisions,decisions[0]]},captureId),/duplicate upstream/);
  assert.throws(()=>pairWithInventory(config,{...plan,decisions:decisions.map(x=>x.reason?{...x,reason:'other'}:x)},captureId),/unknown skipped/);
});

test('the exact independent plan bytes, not a byte-compatible capture ID, must be pinned',()=>{
  const bytes=Buffer.from(JSON.stringify(plan)), planSha256=createHash('sha256').update(bytes).digest('hex');
  assert.throws(()=>readPinnedPlan({...config,captureId},bytes),/missing verified plan SHA/);
  const c={...config,captureId,planSha256};
  assert.throws(()=>readPinnedPlan(c,Buffer.concat([bytes,Buffer.from(' ')])),/plan does not match pinned bytes/);
  const right=readPinnedPlan(c,bytes);
  fillBase(right); for(const v of VIEWS) fillExtra(right,v);
  assert.equal(right.finish().independentPlannedGeometry,4);
});
