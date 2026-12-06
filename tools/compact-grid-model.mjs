import { readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const widths = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 };
const sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
const readers = { 5120: 'readInt8', 5121: 'readUInt8', 5122: 'readInt16LE', 5123: 'readUInt16LE', 5125: 'readUInt32LE', 5126: 'readFloatLE' };

export function encodeGlb(doc, binary) {
  doc.buffers[0].byteLength = binary.length;
  const json = Buffer.from(JSON.stringify(doc));
  const jsonPadding = (4 - json.length % 4) % 4;
  const binPadding = (4 - binary.length % 4) % 4;
  const header = Buffer.alloc(20);
  header.writeUInt32LE(0x46546c67, 0);
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(28 + json.length + jsonPadding + binary.length + binPadding, 8);
  header.writeUInt32LE(json.length + jsonPadding, 12);
  header.writeUInt32LE(0x4e4f534a, 16);
  const binHeader = Buffer.alloc(8);
  binHeader.writeUInt32LE(binary.length + binPadding, 0);
  binHeader.writeUInt32LE(0x004e4942, 4);
  return Buffer.concat([header, json, Buffer.alloc(jsonPadding, 32), binHeader, binary, Buffer.alloc(binPadding)]);
}

export function compactGridModel(doc, binary) {
  if (doc.extensionsUsed?.some((name) => name !== 'KHR_materials_unlit')
      || doc.buffers.length !== 1 || doc.accessors.some((item) => item.sparse)) {
    throw new Error('Expected an uncompressed, single-buffer GLB without sparse accessors');
  }
  const sourceAccessors = doc.accessors;
  const sourceViews = doc.bufferViews;
  const sourceMeshes = doc.meshes;
  doc.accessors = [];
  doc.bufferViews = [];
  doc.meshes = [];

  const chunks = [];
  let length = 0;
  function appendView(bytes, properties = {}) {
    const padding = (4 - length % 4) % 4;
    if (padding) chunks.push(Buffer.alloc(padding));
    length += padding;
    const view = doc.bufferViews.push({ ...properties, buffer: 0, byteOffset: length, byteLength: bytes.length }) - 1;
    chunks.push(bytes);
    length += bytes.length;
    return view;
  }

  const copiedViews = new Map();
  function copyView(id) {
    if (!copiedViews.has(id)) {
      const { byteOffset = 0, byteLength, byteStride, target } = sourceViews[id];
      copiedViews.set(id, appendView(binary.subarray(byteOffset, byteOffset + byteLength), { byteStride, target }));
    }
    return copiedViews.get(id);
  }

  const copiedAccessors = new Map();
  function copyAccessor(id) {
    if (!copiedAccessors.has(id)) {
      const source = sourceAccessors[id];
      const bufferView = source.bufferView == null ? undefined : copyView(source.bufferView);
      copiedAccessors.set(id, doc.accessors.push({ ...source, bufferView }) - 1);
    }
    return copiedAccessors.get(id);
  }

  function vertexAccessor(id, vertices) {
    const source = sourceAccessors[id];
    if (!vertices) return copyAccessor(id);
    const view = sourceViews[source.bufferView];
    const componentSize = sizes[source.componentType];
    const width = widths[source.type];
    const size = componentSize * width;
    const stride = view.byteStride ?? size;
    // Vertex attribute elements need four-byte alignment even for byte/short attributes.
    const outputStride = Math.ceil(size / 4) * 4;
    const start = (view.byteOffset ?? 0) + (source.byteOffset ?? 0);
    const packed = Buffer.alloc(outputStride * vertices.length);
    const min = source.min?.map(() => Infinity);
    const max = source.max?.map(() => -Infinity);
    for (const [index, vertex] of vertices.entries()) {
      const offset = start + vertex * stride;
      binary.copy(packed, index * outputStride, offset, offset + size);
      if (min || max) {
        for (let channel = 0; channel < width; channel++) {
          const value = binary[readers[source.componentType]](offset + channel * componentSize);
          if (min) min[channel] = Math.min(min[channel], value);
          if (max) max[channel] = Math.max(max[channel], value);
        }
      }
    }
    const bufferView = appendView(packed, { target: 34962, byteStride: outputStride === size ? undefined : outputStride });
    return doc.accessors.push({ ...source, bufferView, byteOffset: 0, count: vertices.length, min, max }) - 1;
  }

  for (const image of doc.images ?? []) {
    if (image.bufferView != null) image.bufferView = copyView(image.bufferView);
  }
  for (const skin of doc.skins ?? []) {
    if (skin.inverseBindMatrices != null) skin.inverseBindMatrices = copyAccessor(skin.inverseBindMatrices);
  }
  for (const animation of doc.animations ?? []) {
    for (const sampler of animation.samplers) {
      sampler.input = copyAccessor(sampler.input);
      sampler.output = copyAccessor(sampler.output);
    }
  }

  const meshes = new Map();
  for (const node of doc.nodes) {
    if (node.mesh == null) continue;
    const oldMesh = node.mesh;
    if (!meshes.has(oldMesh)) {
      const mesh = sourceMeshes[oldMesh];
      for (const primitive of mesh.primitives) {
        let vertices;
        if (primitive.indices != null) {
          const index = sourceAccessors[primitive.indices];
          const view = sourceViews[index.bufferView];
          const sourceOffset = (view.byteOffset ?? 0) + (index.byteOffset ?? 0);
          const stride = sizes[index.componentType];
          const oldCount = sourceAccessors[primitive.attributes.POSITION].count;
          const remap = new Int32Array(oldCount).fill(-1);
          vertices = [];
          const reader = { 1: 'readUInt8', 2: 'readUInt16LE', 4: 'readUInt32LE' }[stride];
          const indices = Uint32Array.from({ length: index.count }, (_, i) => {
            const old = binary[reader](sourceOffset + i * stride);
            if (old >= oldCount) throw new Error('Index points outside the vertex data');
            if (remap[old] === -1) {
              remap[old] = vertices.length;
              vertices.push(old);
            }
            return remap[old];
          });
          const short = vertices.length <= 65535;
          const output = Buffer.alloc(indices.length * (short ? 2 : 4));
          for (const [i, index] of indices.entries()) {
            if (short) output.writeUInt16LE(index, i * 2);
            else output.writeUInt32LE(index, i * 4);
          }
          const bufferView = appendView(output, { target: 34963 });
          primitive.indices = doc.accessors.push({ bufferView, componentType: short ? 5123 : 5125, type: 'SCALAR', count: indices.length }) - 1;
        }
        for (const attributes of [primitive.attributes, ...(primitive.targets ?? [])]) {
          for (const [name, id] of Object.entries(attributes)) attributes[name] = vertexAccessor(id, vertices);
        }
      }
      meshes.set(oldMesh, doc.meshes.push(mesh) - 1);
    }
    node.mesh = meshes.get(oldMesh);
  }
  return Buffer.concat(chunks, length);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [input, output] = process.argv.slice(2);
  if (!input || !output || resolve(input) === resolve(output)) {
    throw new Error('Usage: compact-grid-model <input.glb> <output.glb>');
  }
  const bytes = await readFile(input);
  const jsonSize = bytes.readUInt32LE(12);
  const doc = JSON.parse(bytes.toString('utf8', 20, 20 + jsonSize));
  const binary = compactGridModel(doc, bytes.subarray(28 + jsonSize));
  await writeFile(output, encodeGlb(doc, binary));
}
