// Rebuild ONE prepared Grid GLB from the matching prepared Full geometry.
// Keep Grid's original animation, textures and material data. Never overwrite.
// DM_MESHOPT_SIMPLIFIER=<path/to/meshopt_simplifier.js>
// node tools/rebuild-hero-lod.mjs <assets> <numeric-id> <new-output-folder> <input-MB> <output-MB>
import assert from 'node:assert/strict';
import { closeSync, fstatSync, openSync, readSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { simplifySkin } from './hero-lod.mjs';

const [assets, id, out, readMB, writeMB] = process.argv.slice(2);
assert(/^\d+$/.test(id) && Number.isSafeInteger(+readMB) && Number.isSafeInteger(+writeMB));
const { MeshoptSimplifier } = await import(pathToFileURL(process.env.DM_MESHOPT_SIMPLIFIER));
await MeshoptSimplifier.ready;
const start = performance.now();
let readBytes = 0;
const digest = createHash('sha256');

function openGlb(path) {
  const fd = openSync(path, 'r');
  const read = (offset, length) => {
    assert(Number.isSafeInteger(length) && length > 0 && readBytes + length <= +readMB * 1e6,
      'input exceeds the explicit byte budget');
    const data = Buffer.allocUnsafe(length);
    assert.equal(readSync(fd, data, 0, length, offset), length);
    readBytes += length;
    digest.update(offset + ':' + length + ':').update(data);
    return data;
  };
  const header = read(0, 20);
  assert.equal(header.toString('ascii', 0, 4), 'glTF');
  assert.equal(header.readUInt32LE(4), 2);
  assert.equal(header.readUInt32LE(8), fstatSync(fd).size);
  assert.equal(header.toString('ascii', 16, 20), 'JSON');
  const n = header.readUInt32LE(12);
  const doc = JSON.parse(read(20, n));
  const bin = read(20 + n, 8);
  assert.equal(bin.toString('ascii', 4), 'BIN\0');
  assert.equal(n + 28 + bin.readUInt32LE(), header.readUInt32LE(8));
  assert.equal(doc.buffers.length, 1);
  assert(!doc.buffers[0].uri);
  const view = (i) => {
    const v = doc.bufferViews[i], offset = v.byteOffset ?? 0;
    assert(v.buffer === 0 && offset >= 0 && offset + v.byteLength <= doc.buffers[0].byteLength);
    return read(n + 28 + offset, v.byteLength);
  };
  return { fd, doc, view, bin: () => read(n + 28, doc.buffers[0].byteLength) };
}

const full = openGlb(join(assets, 'heroes', id + '.glb'));
const grid = openGlb(join(assets, 'heroes-lod', id + '.glb'));
const f = full.doc, g = grid.doc;
const layout = doc => doc.nodes.map(({ weights, ...rest }) => rest);
assert.deepEqual(layout(f), layout(g), 'different rig, attachment or part layout');
assert.deepEqual(f.materials.map(m => m.name), g.materials.map(m => m.name), 'material order');
assert.deepEqual(f.animations.map(a => a.name), g.animations.map(a => a.name), 'different clips');
const gridBinary = grid.bin();
const changes = new Map();

function accessor(src, dst) {
  const a = f.accessors[src], b = g.accessors[dst];
  const v = f.bufferViews[a.bufferView], w = g.bufferViews[b.bufferView];
  assert(!a.sparse && !b.sparse && !v.byteStride && !w.byteStride && !a.byteOffset && !b.byteOffset);
  const data = full.view(a.bufferView);
  const stride = data.length / a.count;
  assert(Number.isSafeInteger(stride) && stride > 0);
  const write = (value, count, componentType = a.componentType) => {
    assert(!changes.has(b.bufferView), 'shared destination accessor');
    assert.equal(b.type, a.type);
    assert.equal(b.normalized, a.normalized);
    assert.equal(g.accessors.filter(x => x.bufferView === b.bufferView).length, 1);
    changes.set(b.bufferView, value);
    Object.assign(b, {count, componentType});
    delete b.min;
    delete b.max;
  };
  return { data, a, b, stride, write };
}

const parts = g.nodes.filter(n => n.skin != null).map(n => {
  const source = f.meshes[n.mesh], target = g.meshes[n.mesh];
  assert.equal(source.name, target.name);
  assert.equal(source.primitives.length, 1);
  assert.equal(target.primitives.length, 1);
  const p = source.primitives[0], q = target.primitives[0];
  assert.equal(p.material, q.material);
  assert(!q.targets && (p.mode ?? 4) === 4 && (q.mode ?? 4) === 4);
  return { p, q, skin: n.skin };
});
assert(parts.length);
const total = parts.reduce((n, { p }) => n + f.accessors[p.indices].count / 3, 0);
const previous = parts.reduce((n, { q }) => n + g.accessors[q.indices].count / 3, 0);
const scale = Math.min(1, 14000 / total);
let tris = 0;
for (const { p, q, skin } of parts) {
  const src = f.skins[skin], dst = g.skins[skin];
  assert.equal(src.skeleton, dst.skeleton);
  const inv = accessor(src.inverseBindMatrices, dst.inverseBindMatrices);
  assert.equal(inv.a.count, src.joints.length);
  assert.equal(inv.stride, 64);
  const oldInv = g.bufferViews[inv.b.bufferView];
  for (const [i, joint] of dst.joints.entries()) {
    const j = src.joints.indexOf(joint);
    assert(j >= 0, 'unpaired joint');
    const start = (oldInv.byteOffset ?? 0) + i * 64;
    assert(inv.data.subarray(64*j, 64*j+64).equals(gridBinary.subarray(start, start+64)), 'unpaired bind');
  }
  dst.joints = src.joints;
  inv.write(inv.data, inv.a.count);

  const streams = Object.fromEntries(Object.entries(q.attributes)
    .map(([name, dst]) => [name, accessor(p.attributes[name], dst)]));
  const { POSITION: position, JOINTS_0: joint, WEIGHTS_0: weight } = streams;
  assert(position.a.componentType === 5126 && position.stride === 12 &&
    weight.a.componentType === 5126 && weight.stride === 16 &&
    joint.a.componentType === 5123 && joint.stride === 8);
  const count = position.a.count;
  const xyz = new Float32Array(position.data.buffer, position.data.byteOffset, count * 3);
  assert(xyz.every(Number.isFinite));
  const influence = Array.from({ length: count }, (_, i) => {
    const ranked = [];
    for (let k = 0; k < 4; k++) {
      const row = i * 4 + k;
      const slot = joint.data.readUInt16LE(2 * row), amount = weight.data.readFloatLE(4 * row);
      assert(slot < src.joints.length && Number.isFinite(amount) && amount >= 0);
      if (amount > 0) ranked.push([slot, amount]);
    }
    assert(Math.abs(ranked.reduce((n, [, w]) => n + w, 0) - 1) < 1e-4);
    return ranked.sort((a, b) => b[1] - a[1]);
  });
  const idx = accessor(p.indices, q.indices);
  assert([5123, 5125].includes(idx.a.componentType) && idx.a.count % 3 === 0);
  const input = Uint32Array.from({ length: idx.a.count }, (_, i) =>
    idx.data.readUIntLE(i * idx.stride, idx.stride));
  assert(input.every(i => i < count));
  const target = 3 * Math.max(500, Math.floor(input.length / 3 * scale));
  const output = target < input.length
    ? simplifySkin(MeshoptSimplifier, input, xyz, influence, target) : input;
  tris += output.length / 3;
  const rows = [...new Set(output)];
  const map = new Map(rows.map((value, i) => [value, i]));
  const small = rows.length <= 65536;
  const remap = (small ? Uint16Array : Uint32Array).from(output, i => map.get(i));
  idx.write(Buffer.from(remap.buffer), output.length, small ? 5123 : 5125);
  for (const stream of Object.values(streams)) {
    assert.equal(stream.a.count, count);
    const { data, stride } = stream;
    const gathered = Buffer.alloc(rows.length * stride);
    rows.forEach((v, i) => data.copy(gathered, i * stride, v * stride, (v + 1) * stride));
    stream.write(gathered, rows.length);
  }
  const min = [Infinity, Infinity, Infinity], max = min.map(v => -v);
  for (const i of rows) for (let k = 0; k < 3; k++) {
    min[k] = Math.min(min[k], xyz[i * 3 + k]);
    max[k] = Math.max(max[k], xyz[i * 3 + k]);
  }
  Object.assign(position.b, { min, max });
}
closeSync(full.fd);
closeSync(grid.fd);

const summary = { id, readBytes, readSpansSha256: digest.digest('hex'), parts: parts.length,
  full: total, grid: previous, candidate: tris };
console.log(JSON.stringify(summary));
assert(tris <= previous * 1.1 && (previous === total || tris < total), 'candidate exceeds Grid budget');
const buffers = [];
let length = 0;
for (const [i, v] of g.bufferViews.entries()) {
  const start = v.byteOffset ?? 0;
  const data = changes.get(i) ?? gridBinary.subarray(start, start + v.byteLength);
  const padding = Buffer.alloc((4 - length % 4) % 4);
  buffers.push(padding, data);
  length += padding.length;
  Object.assign(v, {byteOffset: length, byteLength: data.length});
  length += data.length;
}
g.buffers[0].byteLength = length;
const json = Buffer.from(JSON.stringify(g));
const jsonPad = Buffer.alloc((4 - json.length % 4) % 4, 0x20);
const binPad = Buffer.alloc((4 - length % 4) % 4);
const size = 28 + json.length + jsonPad.length + length + binPad.length;
assert(size <= +writeMB * 1e6, 'output exceeds the explicit byte budget');
const header = Buffer.alloc(20), binHeader = Buffer.alloc(8);
header.write('glTF'); header.writeUInt32LE(2, 4); header.writeUInt32LE(size, 8);
header.writeUInt32LE(json.length + jsonPad.length, 12); header.write('JSON', 16);
binHeader.writeUInt32LE(length + binPad.length); binHeader.write('BIN\0', 4);
const result = Buffer.concat([header, json, jsonPad, binHeader, ...buffers, binPad]);
writeFileSync(join(out, id + '.glb'), result, { flag: 'wx' });
console.log(JSON.stringify({ bytes: result.length, sha256: createHash('sha256').update(result).digest('hex'),
  ms: Math.round(performance.now() - start) }));
