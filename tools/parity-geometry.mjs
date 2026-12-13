// Exact per-draw offline reference comparison, not a threshold or a renderer.
//
// A separate trusted exporter supplies geometry in canonical Source bind coordinates.
// A posed candidate is topology-only until there is an independently sampled pose reference.
// This runs on a selected draw, never every scene/model automatically.
export const MAX_DRAW_TRIANGLES = 32768;
const keyFields=['content','mesh','lod','sceneObject','draw','vertexBlock','indexBlock','start','count','base','topology'];
const verdict=(status,reason,detail)=>({status,reason,...(detail===undefined?{}:{detail})});
const natural=x=>Number.isSafeInteger(x)&&x>=0;
const point=x=>Array.isArray(x)&&x.length===3
  && Number.isFinite(x[0])&&Number.isFinite(x[1])&&Number.isFinite(x[2]);
function keyValid(k) {
  return k && typeof k.content==='string' && /^[a-f0-9]{64}$/.test(k.content)
    && typeof k.mesh==='string' && k.mesh.length!==0
    && ['lod','sceneObject','draw','vertexBlock','indexBlock','start','count'].every(f=>natural(k[f]))
    && Number.isSafeInteger(k.base) && k.topology==='triangle-list';
}
function sameDraw(a,b) { return keyFields.every(k=>a[k]===b[k]); }
function oriented([a,b,c]) {
  // A cyclic rotation is the same winding. Reflection is not.
  return [[a,b,c],[b,c,a],[c,a,b]].map(t=>t.join('/')).sort()[0];
}
export function compareDraw(source,candidate,policy={}) {
  const unknown=(why,detail)=>verdict('unqualified',why,detail);
  const mismatch=(why,detail)=>verdict('different',why,detail);
  if (!keyValid(source?.key)||!keyValid(candidate?.key)) return unknown('missing-exact-draw-key');
  if (!sameDraw(source.key,candidate.key)) return unknown('different-asset-draw-or-lod');
  if (!policy || typeof policy !== 'object') return unknown('unqualified-coordinate-or-winding-policy');
  const {frame,winding,positionError}=policy;
  if (!['bind','posed'].includes(frame)||!['as-authored','known-reflection'].includes(winding))
    return unknown('unqualified-coordinate-or-winding-policy');
  if (frame==='bind'&&(!Number.isFinite(positionError)||positionError<0))
    return unknown('no-bind-precision-contract');
  if (!Array.isArray(source.positions)||!Array.isArray(source.indices)
    || !Array.isArray(candidate.vertices)||!Array.isArray(candidate.triangles))
    return unknown('missing-indexed-positions-or-topology');

  const {count,start,base,vertexBlock}=source.key;
  if (count > MAX_DRAW_TRIANGLES * 3 || candidate.triangles.length > MAX_DRAW_TRIANGLES)
    return unknown('selected-draw-exceeds-offline-budget');
  if (count===0||count%3!==0||start+count>source.indices.length||!Number.isSafeInteger(start+count))
    return unknown('invalid-authored-draw-range');
  const expected=new Map();
  for(let i=start;i<start+count;i+=3) {
    const raw=[source.indices[i],source.indices[i+1],source.indices[i+2]];
    const tri=raw.map(x=>x+base);
    if(!raw.every(natural)||!tri.every(x=>natural(x)&&x<source.positions.length&&point(source.positions[x])))
      return unknown('invalid-authored-corner',i);
    const name=oriented(tri);
    expected.set(name,(expected.get(name)??0)+1);
  }

  if(candidate.triangles.length!==count/3) return mismatch('triangle-count');
  const uniqueUsed=new Set();
  for(const [primitive,indices] of candidate.triangles.entries()) {
    if(!Array.isArray(indices)||indices.length!==3
       || ![indices[0],indices[1],indices[2]].every(x=>natural(x)&&x<candidate.vertices.length))
      return mismatch('candidate-index-out-of-range',primitive);
    const mapped=[];
    for(const slot of indices) {
      const row=candidate.vertices[slot];
      if (!row || row.sourceVertexBlock!==vertexBlock)
        return mismatch('foreign-vertex-buffer',{primitive,slot});
      if(!natural(row.sourceIndex)||row.sourceIndex>=source.positions.length)
        return mismatch('bad-source-vertex-index',{primitive,slot});
      if(!point(row.position)) return mismatch('nonfinite-candidate-position',{primitive,slot});
      mapped.push(row.sourceIndex);
      uniqueUsed.add(slot);
    }
    // This is a declared exporter basis parity, never fitted to this candidate.
    if(winding==='known-reflection') [mapped[1],mapped[2]]=[mapped[2],mapped[1]];
    const k=oriented(mapped), remaining=expected.get(k)??0;
    if(remaining===0) return mismatch('authored-directed-triangle-missing',{primitive,sourceIndices:mapped});
    if(remaining===1) expected.delete(k);
    else expected.set(k,remaining-1);
  }
  if(expected.size) return mismatch('omitted-authored-triangles');
  if(frame==='posed') return verdict('topology-only','no-independent-posed-positions');
  for(const slot of uniqueUsed) {
    const {sourceIndex,position}=candidate.vertices[slot], reference=source.positions[sourceIndex];
    const maxAxisError=Math.max(...position.map((x,i)=>Math.abs(x-reference[i])));
    if(!Number.isFinite(maxAxisError)||maxAxisError>positionError)
      return mismatch('source-vertex-displaced',{slot,sourceIndex,maxAxisError});
  }
  return verdict('match','exact-directed-topology-and-qualified-bind-positions',{
    triangles:count/3,vertexSamples:uniqueUsed.size
  });
}
