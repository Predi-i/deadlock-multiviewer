import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {pairWithInventory, readPinnedPlan, FOCUS_CAMERA_SCHEMA} from './parity-receipts-planned.mjs';

const run = 'a08-camera-exact', capture = '7a'.repeat(32), seq = '9007199254740997';
const focusWorld='35'.repeat(32);
const active = {
  seq, main: '9007199254741001', render: '9007199254741005',
  retainedMain: '9007199254741001', retainedAux: '18446744073709551615', retainedSubview: 0,
};
const expected = (view, batch, total = 6, at = seq) => ({
  view, batch, total, seq: at, tick: 100, slots: 2, status: 'expect-encoded',
});
const plan = {
  run, captureId: capture, schema: FOCUS_CAMERA_SCHEMA, focusWorld, focusCameras: [active],
  decisions: [expected('Grid', 3), expected('Focus', 3), expected('Focus', 4, 12)],
};
const resource = '0000000000000111';
const config = {
  run, inventorySchema: FOCUS_CAMERA_SCHEMA,
  cases: [{name:'adjacent positive', instance:'101', resource, slots:'0x002', from:100, until:101, expect:'encoded'}],
};
const shape = c => ({
  focus_world:focusWorld, camera_main: c.main, camera_render: c.render, camera_retained_main: c.retainedMain,
  camera_retained_aux: c.retainedAux, camera_retained_subview: c.retainedSubview,
});
function row(view, opt={}) {
  const part = {run, view, seq, batch:3, tick:100, pose_tick:100, slots:'0x002', encoded:1,
    mesh:'same-prepared-mesh', instance:'101', resource, subsystem:0, renderer:0,
    first:0, count:6, batch_total:6, ...(view === 'Focus' ? shape(active) : {}), ...opt};
  return '[DM_PARTICLE_AUDIT] '+Object.entries(part).filter(([,v])=>v!==undefined)
    .map(([k,v])=>k+'='+v).join(' ');
}
const make = () => pairWithInventory(config,plan,capture);
function controls(g) {
  g.add(row('Grid'), 'Grid');
  g.add(row('Focus'), 'Focus');
}
const required = (opt={}) => row('Focus',{batch:4,instance:'102',batch_total:12,...opt});
function acquired(g, opt={}) {
  g.add(required(opt), 'Focus');
  g.add(required({...opt, first:6}), 'Focus');
}

test('exact selected camera preserves both view controls and the complete planned partition', () => {
  const g=make();
  controls(g); acquired(g);
  assert.equal(g.finish().focusedCameraBoundExtractions, 1);
  assert.equal(g.finish().independentPlannedGeometry, 3);
});
test('whole command omission fails even with neighboring Focus and Grid positives', () => {
  const g=make();
  controls(g);
  assert.throws(()=>g.finish(), /whole planned batch missing/);
});
test('different full camera or render generation cannot satisfy the same live mesh and slot', () => {
  // Same low 32 bits for the first alternative; never compare entity index only.
  const other = String(BigInt(active.main) + (1n<<32n));
  for (const change of [
    {camera_main:other, camera_retained_main:other},
    {camera_render:String(BigInt(active.render) + (1n<<32n))},
    {camera_retained_main:other},
    {camera_retained_aux:'0'},
    {camera_retained_subview:1},
    {camera_main:undefined},
    {camera_retained_subview:'00'},
    {camera_main:'09007199254741001'},
  ]) {
    const g=make();
    controls(g);
    assert.throws(()=>g.add(required(change),'Focus'), /different or unproven Focus camera/);
    assert.throws(()=>g.finish(), /whole planned batch missing/);
  }
});
test('same IDs, extraction, mesh and slot from another render world leave the command missing', () => {
  const localCapture={...plan};
  const g=pairWithInventory(config,localCapture,capture);
  controls(g);
  localCapture.focusWorld='78'.repeat(32); // A later config mutation cannot change the frozen world.
  for (const foreign of [localCapture.focusWorld, undefined]) {
    assert.throws(()=>g.add(required({focus_world:foreign}),'Focus'), /different or unproven Focus render world/);
  }
  assert.throws(()=>g.finish(), /whole planned batch missing/);
  acquired(g); // Only the original associated world closes the debt.
  assert.equal(g.finish().independentPlannedGeometry,3);
  assert.throws(()=>pairWithInventory(config,{...plan,focusWorld:undefined},capture), /missing exact Focus render-world identity/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusWorld:9},capture), /missing exact Focus render-world identity/);
});
test('camera capture is frozen per extraction rather than accepting a camera from another sequence', () => {
  const seq2 = String(BigInt(seq) + 1n);
  const b={...active,seq:seq2,main:'9007199254741011',retainedMain:'9007199254741011',render:'9007199254741015'};
  const g=pairWithInventory(config,{
    ...plan,focusCameras:[active,b],decisions:[...plan.decisions,expected('Focus',8,6,seq2)],
  },capture);
  controls(g); acquired(g);
  const emit = c => row('Focus',{...shape(c),seq:seq2,batch:8,instance:'103'});
  assert.throws(()=>g.add(emit(active),'Focus'), /different or unproven Focus camera/);
  g.add(emit(b),'Focus');
  assert.equal(g.finish().focusedCameraBoundExtractions,2);
});
test('identity version, uniqueness and render sequence scope fail closed', () => {
  const {schema,focusCameras,focusWorld:_world,...bare}=plan;
  assert.throws(()=>pairWithInventory(config,bare,capture), /camera schema must match/);
  const {inventorySchema,...oldConfig}=config;
  assert.throws(()=>pairWithInventory(oldConfig,plan,capture), /camera schema must match/);
  assert.throws(()=>pairWithInventory(oldConfig,{...bare,focusCameras},capture), /camera schema must match/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusCameras:[active,active]},capture), /duplicate selected camera/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusCameras:[{...active,retainedMain:'1'}]},capture), /invalid selected Focus camera/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusCameras:[{...active,main:9007199254740992}]},capture), /invalid selected Focus camera/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusCameras:[{...active,seq:'11'}]},capture), /missing selected camera/);
  assert.throws(()=>pairWithInventory(config,{...plan,focusCameras:[active,{...active,seq:'11'}]},capture), /unexpected Focus camera extraction/);
  assert.throws(()=>pairWithInventory(config,{...plan,schema:'future'},capture), /camera schema must match/);
});
test('strict plans require exact quad partitions on current and older legacy dependencies', () => {
  const g=make(); controls(g);
  assert.throws(()=>g.add(required({first:6}),'Focus'), /noncontiguous planned/);
  assert.throws(()=>g.add(required({count:5}),'Focus'), /quad/);
  g.add(required(),'Focus');
  assert.throws(()=>g.finish(), /(?:incomplete planned batch|missing final receipt range)/);
});
test('pinned new inventory binds exact bytes including the captured camera', () => {
  const bytes=Buffer.from(JSON.stringify(plan)), planSha256=createHash('sha256').update(bytes).digest('hex');
  const params={...config,captureId:capture,planSha256};
  const b=Buffer.from(JSON.stringify({...plan,focusCameras:[{...active,retainedSubview:1}]}));
  assert.throws(()=>readPinnedPlan(params,b), /plan does not match pinned bytes/);
  const g=readPinnedPlan(params,bytes);
  controls(g); acquired(g);
  assert.equal(g.finish().focusedCameraBoundExtractions, 1);
});
test('legacy format remains parseable but cannot claim selected camera proof', () => {
  const {inventorySchema,...oldConfig}=config;
  const {schema,focusCameras,focusWorld:_world,...oldPlan}=plan;
  const g=pairWithInventory(oldConfig,oldPlan,capture);
  controls(g); acquired(g,{camera_render:'3'});
  assert.equal(g.finish().focusedCameraBoundExtractions, undefined);
});
