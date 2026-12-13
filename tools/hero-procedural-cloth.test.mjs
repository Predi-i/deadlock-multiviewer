import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { proceduralLegClothNodes } from './hero-procedural-cloth.mjs';

const FLAG_CLOTH = 8, FLAG_PROC = 4194304, FLAGS = FLAG_CLOTH | FLAG_PROC;
function fixture(root, tail, segments = ['upper', 'lower'], flag = FLAGS) {
  const names = [root], parents = [-1], flags = [128];
  const add = (n, p, f) => {
    const id = names.length;
    names.push(n); parents.push(p); flags.push(f);
    return id;
  };
  const expected = new Set();
  for (const s of ['L','R']) for (const a of segments) {
    let parent = add('leg_' + a + '_' + s, 0, FLAG_CLOTH);
    for (let j = 0; j < 3; j++) {
      parent = add([tail, a, j, s].join('_'), parent, flag);
      expected.add(parent);
    }
  }
  add('procedural_sash', 0, FLAGS);
  add('cloth_only', 0, FLAG_CLOTH);
  const nodes = names.map(name => ({name, children:[]}));
  for (let i=1;i<parents.length;i++) nodes[parents[i]].children.push(i);
  const data = [
    'm_modelSkeleton = {',
    ' m_boneName = [' + names.map(n=>JSON.stringify(n)).join(',') + ']',
    ' m_nParent = [' + parents.join(',') + ']',
    ' m_nFlag = [' + flags.join(',') + ']',
    '}',
  ].join('\n');
  return {data,nodes,expected};
}

test('flags plus paired upper/lower leg chains, not root or garment stem', () => {
  for (const [root, tail] of [['ordinaryActor','attachment'],['otherRig','garment']]) {
    const {data,nodes,expected} = fixture(root, tail);
    assert.deepEqual(proceduralLegClothNodes(data, nodes), expected);
  }
});

test('missing flags or joints, one segment, and non-procedural cloth do not qualify', () => {
  for (const f of [fixture('rig','single', ['lower']), fixture('rig','tail', ['upper','lower'], FLAG_CLOTH)]) {
    assert.equal(proceduralLegClothNodes(f.data, f.nodes).size, 0);
  }
  const f = fixture('rig','tail');
  assert.equal(proceduralLegClothNodes(f.data.replace('m_nFlag','otherFlags'), f.nodes).size, 0);
  assert.equal(proceduralLegClothNodes(f.data.replace('-1','400'), f.nodes).size, 0);
});

test('do not classify a same-named node attached to an unrelated rig parent', () => {
  const {data,nodes,expected} = fixture('rig','attachment');
  const wrongIndex = [...expected][1];
  const old = nodes.find(n => n.children.includes(wrongIndex));
  old.children = old.children.filter(c => c !== wrongIndex);
  nodes[0].children.push(wrongIndex);
  expected.delete(wrongIndex);
  assert.deepEqual(proceduralLegClothNodes(data, nodes), expected);
});

test('duplicate deformer identity and reparented names are not trusted', () => {
  const {data,nodes,expected} = fixture('any','attachment');
  const i = [...expected][1];
  nodes.push({name:nodes[i].name});
  expected.delete(i);
  assert.deepEqual(proceduralLegClothNodes(data, nodes), expected);
});
