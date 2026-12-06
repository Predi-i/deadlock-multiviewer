import { readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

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

async function save(path) {
  const binPadding = (4 - length % 4) % 4;
  doc.buffers[0].byteLength = length;
  const json = Buffer.from(JSON.stringify(doc));
  const jsonPadding = (4 - json.length % 4) % 4;
  const header = Buffer.alloc(20);
  header.writeUInt32LE(0x46546c67, 0);
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(28 + json.length + jsonPadding + length + binPadding, 8);
  header.writeUInt32LE(json.length + jsonPadding, 12);
  header.writeUInt32LE(0x4e4f534a, 16);
  const binHeader = Buffer.alloc(8);
  binHeader.writeUInt32LE(length + binPadding, 0);
  binHeader.writeUInt32LE(0x004e4942, 4);
  await writeFile(path, Buffer.concat([
    header, json, Buffer.alloc(jsonPadding, 32), binHeader, ...chunks, Buffer.alloc(binPadding),
  ]));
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
await save(full);
for (const image of originalImages) {
  if (image.uri && !image.uri.startsWith('data:')) image.uri = 'grid-' + image.uri;
}
for (const mesh of visibleMeshes) {
  for (const primitive of doc.meshes[mesh].primitives) {
    if (primitive.indices == null || (primitive.mode ?? 4) !== 4) continue;
    const indexCount = doc.accessors[primitive.indices].count;
    if (indexCount < 900) continue;
    const positions = primitive.attributes.POSITION;
    const vertexCount = doc.accessors[positions].count;
    const vertices = Float32Array.from({ length: vertexCount * 3 }, (_, i) => row(positions, Math.floor(i / 3), i % 3, 3));
    const indices = Uint32Array.from({ length: indexCount }, (_, i) => row(primitive.indices, i, 0, 1));
    const target = 3 * Math.min(1400, Math.max(180, Math.floor(indexCount / 3 * 0.12)));
    if (target >= indexCount) continue;
    const [simplified] = MeshoptSimplifier.simplify(indices, vertices, 3, target, 0.04, []);
    if (simplified.length >= indexCount) continue;
    const bytes = Buffer.alloc(simplified.length * 4);
    for (const [i, index] of simplified.entries()) bytes.writeUInt32LE(index, i * 4);
    primitive.indices = append(bytes, 5125, 'SCALAR', simplified.length, 34963);
  }
}
await save(grid);
