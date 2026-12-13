import assert from 'node:assert/strict';
import {test} from 'node:test';
import {compareDraw, MAX_DRAW_TRIANGLES} from './parity-geometry.mjs';
const bind={frame:'bind',winding:'as-authored',positionError:0};
const key={
  content:'1'.repeat(64),mesh:'synthetic root A',lod:0,
  sceneObject:1,draw:2,vertexBlock:11,indexBlock:12,start:3,count:9,base:2,topology:'triangle-list'
};
const reference={
  key, // Two disjoint authored shapes; one valid authored duplicate; huge natural edge.
  positions:[[7,0,0],[7,1,1],[0,0,0],[8000,0,0],[8000,1,0],[5,20,0],[7,20,0],[5,22,0]],
  indices:[41,42,43, 0,1,2, 0,1,2, 3,4,5, 37,38,39],
};
function candidate() {
  const order=[5,2,6,3,7,4];
  return {key:{...key},
          vertices:order.map(i=>({sourceVertexBlock:11,sourceIndex:i,position:[...reference.positions[i]]})),
          // Reordered draw, cyclic permutation, output compaction and repeated authored face.
          triangles:[[2,4,0],[5,1,3],[5,1,3]]};
}
test('matches authored long edge, duplicate face, compact indices and cyclic winding',()=>{
  assert.equal(reference.positions[3][0]-reference.positions[2][0],8000);
  assert.deepEqual(compareDraw(reference,candidate(),bind),
    {status:'match',reason:'exact-directed-topology-and-qualified-bind-positions',detail:{triangles:3,vertexSamples:6}});
});
test('reflected face has the same edge lengths but is a real oriented topology mismatch',()=>{
  const changed=candidate();
  [changed.triangles[0][1],changed.triangles[0][2]]=[changed.triangles[0][2],changed.triangles[0][1]];
  assert.equal(compareDraw(reference,changed,bind).reason,'authored-directed-triangle-missing');
  const converted=candidate();
  for(const face of converted.triangles) [face[1],face[2]]=[face[2],face[1]];
  assert.equal(compareDraw(reference,converted,{...bind,winding:'known-reflection'}).status,'match');
});
test('detects an in-bounds foreign vertex and a regrouped bridge across separate authored faces',()=>{
  const foreign=candidate();
  foreign.vertices[4].sourceVertexBlock=999; // same position and valid local ID: not the declared VB
  assert.equal(compareDraw(reference,foreign,bind).reason,'foreign-vertex-buffer');
  const bridged=candidate();
  bridged.triangles[0][1]=3; // same VB, in bounds, but no such authored tuple
  assert.equal(compareDraw(reference,bridged,bind).reason,'authored-directed-triangle-missing');
});
test('detects a displaced vertex with unchanged correct topology; pose without ground truth is topology only',()=>{
  const stretched=candidate();
  stretched.vertices[1].position[0]=80000;
  assert.equal(compareDraw(reference,stretched,bind).reason,'source-vertex-displaced');
  const genuineMovedPose=candidate();
  genuineMovedPose.vertices[1].position=[25,80,40];
  assert.deepEqual(compareDraw(reference,genuineMovedPose,{frame:'posed',winding:'as-authored'}),
    {status:'topology-only',reason:'no-independent-posed-positions'});
  for(const bad of [[NaN,0,0],new Array(3)]) {
    genuineMovedPose.vertices[1].position=bad;
    assert.equal(compareDraw(reference,genuineMovedPose,{frame:'posed',winding:'as-authored'}).reason,'nonfinite-candidate-position');
  }
});
test('a different valid LOD requires and passes its own reference; mismatch in provenance is unknown',()=>{
  const lodKey={...key,lod:1,vertexBlock:104,indexBlock:105,start:0,count:3,base:0};
  const lodPositions=[[0,0,0],[10,0,0],[10,3,0]];
  const lodReference={key:lodKey,positions:lodPositions,indices:[0,1,2]};
  const lodCandidate={key:lodKey,vertices:lodPositions.map((position,sourceIndex)=>({position,sourceIndex,sourceVertexBlock:104})),
                      triangles:[[0,1,2]]};
  assert.deepEqual(compareDraw(reference,lodCandidate,bind),
    {status:'unqualified',reason:'different-asset-draw-or-lod'});
  assert.equal(compareDraw(lodReference,lodCandidate,bind).status,'match');
  assert.equal(compareDraw({...reference,indices:[0]},candidate(),bind).status,'unqualified');
  assert.equal(compareDraw({...reference,positions:undefined},candidate(),bind).reason,'missing-indexed-positions-or-topology');
});


test('missing precision, claimed reflection without topology conversion, and untrusted pose are not geometry clearance',()=>{
  assert.equal(compareDraw(reference,candidate(),null).status,'unqualified');
  assert.equal(compareDraw(reference,candidate(),{frame:'bind',winding:'as-authored'}).reason,'no-bind-precision-contract');
  assert.equal(compareDraw(reference,candidate(),{...bind,winding:'known-reflection'}).reason,'authored-directed-triangle-missing');
  assert.equal(compareDraw(reference,candidate(),{frame:'posed',winding:'as-authored',positionError:0}).status,'topology-only');
});

test('rejects an oversized selected draw without scanning the candidate or accepting a prefix',()=>{
  const largeKey={...key,count:(MAX_DRAW_TRIANGLES+1)*3};
  assert.equal(compareDraw({...reference,key:largeKey},{...candidate(),key:largeKey},bind).reason,'selected-draw-exceeds-offline-budget');
  const oversize={...candidate(),triangles:new Array(MAX_DRAW_TRIANGLES+1)};
  assert.equal(compareDraw(reference,oversize,bind).reason,'selected-draw-exceeds-offline-budget');
});
