import { openSync, readSync, closeSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { strict as assert } from 'node:assert';
import { legSupportedCloth } from './hero-cloth.mjs';

const [source, metadata, assets] = process.argv.slice(2);
if (!assets) throw new Error('Usage: node tools/audit-hero-cloth.mjs <raw GLB exports> <model DATA folder> <assets>');
function glb(path) {
  const fd = openSync(path, 'r');
  const bytes = (at, size) => {
    const b = Buffer.alloc(size);
    assert.equal(readSync(fd, b, 0, size, at), size);
    return b;
  };
  const header = bytes(0, 20);
  assert.equal(header.readUInt32LE(0), 0x46546c67);
  const size = header.readUInt32LE(12);
  const doc = JSON.parse(bytes(20, size));
  function table(id) {
    const accessor = doc.accessors[id];
    const view = doc.bufferViews[accessor.bufferView];
    assert.ok(!accessor.sparse && view && accessor.type === 'VEC4');
    const read = ({ 5121: 'readUInt8', 5123: 'readUInt16LE', 5126: 'readFloatLE' })[accessor.componentType];
    const width = ({ 5121: 1, 5123: 2, 5126: 4 })[accessor.componentType];
    const data = bytes(28 + size + (view.byteOffset ?? 0), view.byteLength);
    // Only the sign and presence of weights matter, including normalized integers.
    const value = (i, c) => data[read]((accessor.byteOffset ?? 0) + (view.byteStride ?? 4 * width) * i + c * width);
    return { accessor, value };
  }
  return { doc, table, close: () => closeSync(fd) };
}
function parents(nodes) {
  return new Map(nodes.flatMap((node, id) => (node.children ?? []).map((child) => [child, id])));
}
function clothBindings(nodes) {
  const parentOf = parents(nodes);
  return nodes.flatMap(({ name }, i) => name?.startsWith('$cloth') ? [[name, nodes[parentOf.get(i)]?.name]] : []);
}
function audit(name) {
  const raw = glb(join(source, name));
  const { nodes, skins, meshes } = raw.doc;
  const data = readFileSync(join(metadata, name.replace('.glb', '.txt')), 'utf8');
  const mask = BigInt(data.match(/m_nDefaultMeshGroupMask\s*=\s*(\d+)/)[1]);
  const values = (key) => data.match(new RegExp(key + '\\s*=\\s*\\[([^\\]]*)\\]'))[1].match(/\d+/g).map(BigInt);
  const lods = values('m_refLODGroupMasks');
  const visible = values('m_refMeshGroupMasks').filter((_, i) => lods[i] & 1n).map((m) => !m || (m & mask) !== 0n);
  assert.equal(visible.length, meshes.length);
  const leg = legSupportedCloth(nodes, skins, meshes, visible, raw.table);
  const parentOf = parents(nodes);
  const expected = nodes.flatMap(({ name }, i) => name?.startsWith('$cloth') ? [[name, leg.has(parentOf.get(i))]] : []);
  raw.close();
  const variants = ['heroes', 'heroes-lod'].map((directory) => {
    const prepared = glb(join(assets, directory, name));
    const bindings = clothBindings(prepared.doc.nodes);
    prepared.close();
    return bindings;
  });
  assert.deepEqual(variants[0], variants[1], name + ' LOD bindings');
  assert.deepEqual(variants[0].map(([key, parent]) => [key, /^leg_(upper|lower)_[LR]$/i.test(parent)]),
    expected, name + ' changed support family');
  return { name, cloth: expected.length, legs: expected.filter(([, leg]) => leg).length };
}
for (const name of readdirSync(join(assets, 'heroes')).filter((n) => /^\d+\.glb$/.test(n))) {
  const prepared = glb(join(assets, 'heroes', name));
  const relevant = clothBindings(prepared.doc.nodes).length > 0;
  prepared.close();
  if (relevant) console.log(JSON.stringify(audit(name)));
}
