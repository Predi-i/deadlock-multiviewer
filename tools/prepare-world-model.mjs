import { readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { compactGridModel, encodeGlb, pruneWorldAnimations, simplifyGridMeshes, stripGridMaps } from './compact-grid-model.mjs';

const [input, metadata, full, grid, dependencies] = process.argv.slice(2);
if (!dependencies) throw new Error('Usage: prepare-world-model <input.glb> <model-data.txt> <full.glb> <grid.glb> <npm directory>');
const require = createRequire(join(resolve(dependencies), 'package.json'));
const sharp = require('sharp');
const { MeshoptSimplifier } = await import(pathToFileURL(require.resolve('meshoptimizer/simplifier')));
await MeshoptSimplifier.ready;

const source = await readFile(input);
const jsonSize = source.readUInt32LE(12);
const doc = JSON.parse(source.toString('utf8', 20, 20 + jsonSize));
const binary = source.subarray(28 + jsonSize);
const data = await readFile(metadata, 'utf8');
const mask = data.match(/m_nDefaultMeshGroupMask\s*=\s*(\d+)/)?.[1];
const masks = (name) => data.match(new RegExp(`${name}\\s*=\\s*\\[([^\\]]*)\\]`))?.[1]
  .match(/\d+/g)?.map(BigInt) ?? [];
const groups = masks('m_refMeshGroupMasks');
const lods = masks('m_refLODGroupMasks');
const exported = groups.filter((_, index) => (lods[index] & 1n) !== 0n);
if (mask != null && groups.length === lods.length && exported.length === doc.meshes.length) {
  for (const node of doc.nodes) {
    const group = node.mesh == null ? 0n : exported[node.mesh];
    if (group !== 0n && (BigInt(mask) & group) === 0n) {
      delete node.mesh;
      delete node.skin;
      delete node.weights;
    }
  }
}

const sizes = { 5121: 1, 5123: 2, 5125: 4, 5126: 4 };
const readers = { 5121: 'readUInt8', 5123: 'readUInt16LE', 5125: 'readUInt32LE', 5126: 'readFloatLE' };
const chunks = [binary];
let length = binary.length;
function row(index, vertex, channel, width) {
  const accessor = doc.accessors[index];
  const view = doc.bufferViews[accessor.bufferView];
  const size = sizes[accessor.componentType];
  const value = binary[readers[accessor.componentType]](
    (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0)
      + vertex * (view.byteStride ?? width * size) + channel * size,
  );
  return accessor.normalized ? value / (2 ** (size * 8) - 1) : value;
}

function append(bytes, componentType, type, count, target) {
  const padding = (4 - length % 4) % 4;
  if (padding) chunks.push(Buffer.alloc(padding));
  length += padding;
  const bufferView = doc.bufferViews.push({ buffer: 0, byteOffset: length, byteLength: bytes.length, target }) - 1;
  chunks.push(bytes);
  length += bytes.length;
  return doc.accessors.push({ bufferView, componentType, count, type }) - 1;
}

const visibleMeshes = new Set(doc.nodes.map((node) => node.mesh).filter((mesh) => mesh != null));
for (const mesh of doc.meshes) {
  for (const primitive of mesh.primitives) {
    const attributes = primitive.attributes;
    delete attributes._COLOR_1;
    delete attributes._TEXCOORD_4;
    if (attributes.JOINTS_1 == null || attributes.WEIGHTS_1 == null) continue;
    const count = doc.accessors[attributes.POSITION].count;
    const joints = Buffer.alloc(count * 8);
    const weights = Buffer.alloc(count * 16);
    for (let vertex = 0; vertex < count; vertex++) {
      const byJoint = new Map();
      for (const suffix of [0, 1]) {
        for (let channel = 0; channel < 4; channel++) {
          const joint = row(attributes[`JOINTS_${suffix}`], vertex, channel, 4);
          const weight = row(attributes[`WEIGHTS_${suffix}`], vertex, channel, 4);
          if (weight > 0) byJoint.set(joint, (byJoint.get(joint) ?? 0) + weight);
        }
      }
      const top = [...byJoint].sort((a, b) => b[1] - a[1]).slice(0, 4);
      if (!top.length) throw new Error(`Missing skin influences at vertex ${vertex} in ${input}`);
      const sum = top.reduce((total, [, weight]) => total + weight, 0);
      for (const [channel, [joint, weight]] of top.entries()) {
        joints.writeUInt16LE(joint, vertex * 8 + channel * 2);
        weights.writeFloatLE(weight / sum, vertex * 16 + channel * 4);
      }
    }
    attributes.JOINTS_0 = append(joints, 5123, 'VEC4', count, 34962);
    attributes.WEIGHTS_0 = append(weights, 5126, 'VEC4', count, 34962);
    delete attributes.JOINTS_1;
    delete attributes.WEIGHTS_1;
  }
}

for (const node of doc.nodes) {
  if (node.mesh == null || node.skin == null) continue;
  const skin = doc.skins[node.skin];
  if (skin.joints.length <= 256) continue;
  const used = new Set();
  for (const primitive of doc.meshes[node.mesh]?.primitives ?? []) {
    const jAttr = primitive.attributes.JOINTS_0;
    const wAttr = primitive.attributes.WEIGHTS_0;
    if (jAttr == null || wAttr == null) continue;
    const count = doc.accessors[primitive.attributes.POSITION].count;
    for (let v = 0; v < count; v++) {
      for (let c = 0; c < 4; c++) {
        if (row(wAttr, v, c, 4) > 0) used.add(row(jAttr, v, c, 4));
      }
    }
  }
  if (used.size > 256) throw new Error(`${input} mesh ${node.mesh} uses ${used.size} joints (>256)`);
  const palette = [...used].sort((a, b) => a - b);
  const remap = new Map(palette.map((j, i) => [j, i]));
  for (const primitive of doc.meshes[node.mesh]?.primitives ?? []) {
    const jAttr = primitive.attributes.JOINTS_0;
    const wAttr = primitive.attributes.WEIGHTS_0;
    if (jAttr == null || wAttr == null) continue;
    const count = doc.accessors[primitive.attributes.POSITION].count;
    const joints = Buffer.alloc(count * 8);
    for (let v = 0; v < count; v++) {
      for (let c = 0; c < 4; c++) {
        const w = row(wAttr, v, c, 4);
        const mapped = w > 0 ? remap.get(row(jAttr, v, c, 4)) : 0;
        joints.writeUInt16LE(mapped, v * 8 + c * 2);
      }
    }
    primitive.attributes.JOINTS_0 = append(joints, 5123, 'VEC4', count, 34962);
  }
  const nextSkin = { ...skin, joints: palette.map((j) => skin.joints[j]) };
  if (skin.inverseBindMatrices != null) {
    const ibmBytes = Buffer.alloc(palette.length * 64);
    for (const [i, oldJoint] of palette.entries()) {
      for (let k = 0; k < 16; k++) ibmBytes.writeFloatLE(row(skin.inverseBindMatrices, oldJoint, k, 16), i * 64 + k * 4);
    }
    nextSkin.inverseBindMatrices = append(ibmBytes, 5126, 'MAT4', palette.length);
  }
  node.skin = doc.skins.push(nextSkin) - 1;
}
if (doc.skins?.length) {
  const usedSkins = [...new Set(doc.nodes.filter((n) => n.skin != null).map((n) => n.skin))];
  const skinRemap = new Map(usedSkins.map((s, i) => [s, i]));
  doc.skins = usedSkins.map((s) => doc.skins[s]);
  for (const node of doc.nodes) {
    if (node.skin != null) node.skin = skinRemap.get(node.skin);
  }
}

// Source 2 multiplies these cutoffs by boosted/animated translucency layers that do not exist in static glTF exports.
const PATRON_ALPHA_CUTOFF = { patron_amber_body: 0.3, patron_amber_coat: 0.2 };
for (const material of doc.materials ?? []) {
  const cutoff = PATRON_ALPHA_CUTOFF[material.name];
  if (cutoff != null) {
    material.alphaMode = 'MASK';
    material.alphaCutoff = cutoff;
  }
}

const originalImages = doc.images ?? [];
for (const image of originalImages) {
  if (!image.uri || image.uri.startsWith('data:')) continue;
  const filename = decodeURIComponent(image.uri);
  if (filename !== basename(filename)) throw new Error(`Unexpected texture path ${image.uri}`);
  const texture = sharp(join(dirname(input), filename));
  for (const [prefix, limit, destination] of [['', 1024, full], ['grid-', 512, grid]]) {
    await texture.clone().resize({
      width: limit, height: limit, fit: 'inside', withoutEnlargement: true,
    }).png().toFile(join(dirname(destination), prefix + filename));
  }
}
await writeFile(full, encodeGlb(doc, Buffer.concat(chunks, length)));
for (const image of originalImages) {
  if (image.uri && !image.uri.startsWith('data:')) image.uri = 'grid-' + image.uri;
}
stripGridMaps(doc);
const stem = basename(input, '.glb');
const breakable = /^(?:item_|.*crate|.*urn|.*box)/i.test(stem);
const boss = /^(?:boss_|patron_|effigy_|core_|shrine_|t3_watcher_|midboss)/i.test(stem);
const totalTriBudget = breakable ? 400 : boss ? 8000 : 3500;
const minPrimTris = breakable ? 60 : boss ? 400 : 180;
pruneWorldAnimations(doc, { breakable });
const simplifiedBinary = simplifyGridMeshes(
  doc,
  Buffer.concat(chunks, length),
  { totalTriBudget, minPrimTris },
  MeshoptSimplifier,
);
await writeFile(grid, encodeGlb(doc, compactGridModel(doc, simplifiedBinary)));
