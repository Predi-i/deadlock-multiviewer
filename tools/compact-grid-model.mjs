import { readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const widths = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 };
const sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
const readers = { 5120: 'readInt8', 5121: 'readUInt8', 5122: 'readInt16LE', 5123: 'readUInt16LE', 5125: 'readUInt32LE', 5126: 'readFloatLE' };

const IDLE_CLIPS = [
  'primary_idle_no_target',
  'idle_no_target',
  'primary_idle',
  'boss_tier1_stand_idle',
  'unshielded_idle',
  'patron_sapphire_phase1_idle',
  'idle',
  'idle_01',
  'stand_idle',
  'bookmoth_idle',
  'underhand_hover_idle',
  'chinatown_bell_tower_sign_02_idle',
];
const WALK_CLIPS = ['no_target_run_n', 'run_n', 'has_target_run_n', 'primary_run_n', 'walk_n'];

export function stripGridMaps(doc) {
  for (const material of doc.materials ?? []) {
    delete material.normalTexture;
    delete material.occlusionTexture;
    delete material.pbrMetallicRoughness?.metallicRoughnessTexture;
  }
}

export function pruneWorldAnimations(doc, { breakable = false } = {}) {
  const animations = doc.animations ?? [];
  if (!animations.length) return;
  if (breakable) {
    doc.animations = [];
    return;
  }
  const pickClip = (names) => {
    for (const candidate of names) {
      const exact = animations.find((a) => a.name === candidate);
      if (exact) return exact;
      const suffix = animations
        .filter((a) => a.name && a.name.split('/').pop() === candidate)
        .sort((a, b) => a.name.localeCompare(b.name))[0];
      if (suffix) return suffix;
    }
    return null;
  };
  const idle = pickClip(IDLE_CLIPS);
  const walk = pickClip(WALK_CLIPS);
  const kept = [];
  if (idle) kept.push(idle);
  if (walk && walk !== idle) kept.push(walk);
  if (kept.length) doc.animations = kept;
}

export function pruneUnusedResources(doc) {
  const usedTextureIndices = new Set();
  const collectTex = (ref) => {
    if (ref?.index != null) usedTextureIndices.add(ref.index);
  };
  for (const material of doc.materials ?? []) {
    collectTex(material.pbrMetallicRoughness?.baseColorTexture);
    collectTex(material.pbrMetallicRoughness?.metallicRoughnessTexture);
    collectTex(material.normalTexture);
    collectTex(material.occlusionTexture);
    collectTex(material.emissiveTexture);
  }
  if (doc.textures?.length) {
    const texRemap = new Map();
    const newTextures = [];
    const oldTextures = doc.textures;
    for (let i = 0; i < oldTextures.length; i++) {
      if (!usedTextureIndices.has(i)) continue;
      texRemap.set(i, newTextures.length);
      newTextures.push({ ...oldTextures[i] });
    }
    doc.textures = newTextures;
    const remapRef = (ref) => {
      if (ref?.index != null) ref.index = texRemap.get(ref.index);
    };
    for (const material of doc.materials ?? []) {
      remapRef(material.pbrMetallicRoughness?.baseColorTexture);
      remapRef(material.pbrMetallicRoughness?.metallicRoughnessTexture);
      remapRef(material.normalTexture);
      remapRef(material.occlusionTexture);
      remapRef(material.emissiveTexture);
    }
  }
  const usedImages = new Set();
  const usedSamplers = new Set();
  for (const tex of doc.textures ?? []) {
    if (tex.source != null) usedImages.add(tex.source);
    if (tex.sampler != null) usedSamplers.add(tex.sampler);
  }
  if (doc.images?.length) {
    const imgRemap = new Map();
    const newImages = [];
    for (let i = 0; i < doc.images.length; i++) {
      if (!usedImages.has(i)) continue;
      imgRemap.set(i, newImages.length);
      newImages.push(doc.images[i]);
    }
    doc.images = newImages;
    for (const tex of doc.textures ?? []) {
      if (tex.source != null) tex.source = imgRemap.get(tex.source);
    }
  }
  if (doc.samplers?.length) {
    const sampRemap = new Map();
    const newSamplers = [];
    for (let i = 0; i < doc.samplers.length; i++) {
      if (!usedSamplers.has(i)) continue;
      sampRemap.set(i, newSamplers.length);
      newSamplers.push(doc.samplers[i]);
    }
    doc.samplers = newSamplers;
    for (const tex of doc.textures ?? []) {
      if (tex.sampler != null) tex.sampler = sampRemap.get(tex.sampler);
    }
  }
}

export function simplifyGridMeshes(doc, binary, { totalTriBudget, minPrimTris = 60, sloppyError = 0.14 }, MeshoptSimplifier) {
  const chunks = [binary];
  let length = binary.length;
  function readVal(index, vertex, channel, width) {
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

  const visibleMeshes = new Set((doc.nodes ?? []).map((n) => n.mesh).filter((m) => m != null));
  let totalTris = 0;
  for (const meshIdx of visibleMeshes) {
    for (const prim of doc.meshes[meshIdx]?.primitives ?? []) {
      if ((prim.mode ?? 4) !== 4 || prim.indices == null) continue;
      totalTris += doc.accessors[prim.indices].count / 3;
    }
  }
  if (totalTris <= totalTriBudget) return binary;

  const scale = totalTriBudget / totalTris;
  for (const meshIdx of visibleMeshes) {
    for (const primitive of doc.meshes[meshIdx]?.primitives ?? []) {
      if (primitive.indices == null || (primitive.mode ?? 4) !== 4) continue;
      const indexCount = doc.accessors[primitive.indices].count;
      const primTris = indexCount / 3;
      const targetTris = Math.max(Math.min(primTris, minPrimTris), Math.floor(primTris * scale));
      const target = targetTris * 3;
      if (target >= indexCount) continue;

      const positions = primitive.attributes.POSITION;
      const vertexCount = doc.accessors[positions].count;
      const vertices = Float32Array.from({ length: vertexCount * 3 }, (_, i) => readVal(positions, Math.floor(i / 3), i % 3, 3));
      const indices = Uint32Array.from({ length: indexCount }, (_, i) => readVal(primitive.indices, i, 0, 1));

      let [simplified] = MeshoptSimplifier.simplify(indices, vertices, 3, target, 0.04, []);
      if (simplified.length > target * 1.15) {
        [simplified] = MeshoptSimplifier.simplifySloppy(simplified, vertices, 3, undefined, target, sloppyError);
      }
      if (simplified.length === 0 || simplified.length >= indexCount) continue;
      const bytes = Buffer.alloc(simplified.length * 4);
      for (const [i, index] of simplified.entries()) bytes.writeUInt32LE(index, i * 4);
      primitive.indices = append(bytes, 5125, 'SCALAR', simplified.length, 34963);
    }
  }
  return Buffer.concat(chunks, length);
}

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
  pruneUnusedResources(doc);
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
