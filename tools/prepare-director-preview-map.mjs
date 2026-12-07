import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, open, readFile, readdir, rmdir, unlink, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';
import { promisify } from 'node:util';

const [input, pngFolder, output, texconv] = process.argv.slice(2);
if (!input || !pngFolder || !output || !texconv) {
  throw new Error('Usage: node tools/prepare-director-preview-map.mjs <Midtown glTF> <original PNG folder> <preview folder> <texconv.exe>');
}

const run = promisify(execFile);
const size = 512;
const pageCapacity = 256;
const cellDimensions = [12, 24, 12];
const headerSize = 148;
const mipLevels = Math.log2(size) + 1;
const bc7Srgb = 99;
const componentTypes = { 5121: Uint8Array, 5123: Uint16Array, 5125: Uint32Array, 5126: Float32Array };
const components = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 };

const original = JSON.parse(await readFile(input, 'utf8'));
const scene = original.scenes[original.scene ?? 0];
const buffers = await Promise.all(original.buffers.map((buffer) => readFile(join(dirname(input), buffer.uri))));
const result = {
  asset: { version: '2.0', generator: 'Deadlock Multiviewer' },
  scene: 0,
  scenes: [{ name: 'Midtown preview', nodes: [] }],
  nodes: [], meshes: [], accessors: [], bufferViews: [], materials: [], buffers: [],
};
const pages = [];
const slices = new Map();
const knownBlocks = new Map();
const materialPages = new Map();
const batches = new Map();
let originalPrimitives = 0;
let originalTriangles = 0;
let offset = 0;

function accessor(id) {
  const entry = original.accessors[id];
  const view = original.bufferViews[entry.bufferView];
  const buffer = buffers[view.buffer];
  const Type = componentTypes[entry.componentType];
  const count = components[entry.type];
  if (!Type || entry.sparse || (view.byteStride && view.byteStride !== count * Type.BYTES_PER_ELEMENT)) {
    throw new Error(`Unsupported preview accessor ${id}`);
  }
  return new Type(buffer.buffer, buffer.byteOffset + (view.byteOffset ?? 0) + (entry.byteOffset ?? 0), count * entry.count);
}

function ddsInfo(dds, path) {
  if (dds.length < headerSize || dds.toString('ascii', 0, 4) !== 'DDS '
      || dds.toString('ascii', 84, 88) !== 'DX10' || dds.readUInt32LE(128) !== bc7Srgb
      || dds.readUInt32LE(132) !== 3 || dds.readUInt32LE(136) !== 0 || dds.readUInt32LE(140) !== 1) {
    throw new Error(`Expected a single BC7 sRGB 2D texture in ${path}`);
  }
  return { width: dds.readUInt32LE(16), height: dds.readUInt32LE(12), mips: dds.readUInt32LE(28) };
}

async function convert(paths, dimension, mips, destination) {
  await run(resolve(texconv), [
    '-nologo', '-nogpu', '-f', 'BC7_UNORM_SRGB', '-srgb', '-bc', 'q',
    '-w', String(dimension), '-h', String(dimension), '-m', String(mips),
    '-y', '-o', destination, ...paths,
  ], { windowsHide: true });
}

function pixelBlockData(dds) {
  const block = dds.subarray(headerSize, headerSize + 16);
  const length = mipSizes.reduce((sum, bytes) => sum + bytes, 0);
  const data = Buffer.allocUnsafe(length);
  data.fill(block);
  return data;
}

function addSlice(key, data, header) {
  let page = pages.at(-1);
  if (!page || page.slices.length === pageCapacity) {
    page = { index: pages.length, header, slices: [], uri: `albedo-${pages.length}.dds` };
    pages.push(page);
  }
  const address = { page, layer: page.slices.length };
  page.slices.push(data);
  slices.set(key, address);
  return address;
}

const mipSizes = Array.from({ length: mipLevels }, (_, level) =>
  16 * Math.ceil(Math.max(1, size >> level) / 4) ** 2);
const sliceSize = mipSizes.reduce((sum, bytes) => sum + bytes, 0);
const target = resolve(output);
await mkdir(target, { recursive: true });
const staging = await mkdtemp(join(dirname(target), '.preview-work-'));
const packed = join(staging, 'packed');
const flat = join(staging, 'flat');
await mkdir(packed);
await mkdir(flat);

const rgbaTga = Buffer.alloc(18 + 4);
rgbaTga[2] = 2;
rgbaTga.writeUInt16LE(1, 12);
rgbaTga.writeUInt16LE(1, 14);
rgbaTga[16] = 32;
rgbaTga[17] = 0x28;
rgbaTga.fill(255, 18);
const whiteSource = join(staging, 'white.tga');
await writeFile(whiteSource, rgbaTga);

const albedo = new Map([[null, { source: whiteSource, flat: true }]]);
const albedoUri = (material) => {
  const reference = material.pbrMetallicRoughness?.baseColorTexture;
  return reference ? original.images[original.textures[reference.index].source].uri : null;
};
for (const material of original.materials) {
  if (material.pbrMetallicRoughness?.baseColorFactor?.some((value) => value !== 1)) {
    throw new Error(`Preview expects material tint baked into COLOR_0: ${material.name}`);
  }
  const key = albedoUri(material);
  if (albedo.has(key)) continue;
  const current = join(dirname(input), key);
  const ddsCandidate = resolve(pngFolder, basename(key, '.png').replace(/\.dds$/i, '') + '.dds');
  let dds = null;
  for (const path of [current, current.replace(/\.png$/i, '.dds'), ddsCandidate]) {
    try {
      dds = await readFile(path);
      break;
    } catch {
      // Fall back to preconverted DDS or raw PNG in pngFolder.
    }
  }
  if (dds) {
    const info = ddsInfo(dds, current);
    if (info.width === size && info.height === size && info.mips === mipLevels) {
      albedo.set(key, { dds });
    } else {
      const source = resolve(pngFolder, basename(key, '.dds').replace(/\.png$/i, '').replace(/^\d+-/, '') + '.png');
      albedo.set(key, { source, flat: info.width === 1 && info.height === 1 });
    }
  } else {
    const source = resolve(pngFolder, basename(key, '.dds').replace(/\.png$/i, '').replace(/^\d+-/, '') + '.png');
    albedo.set(key, { source, flat: false });
  }
}

for (const dimension of [4, size]) {
  const paths = [...albedo.values()]
    .filter((entry) => entry.source && entry.flat === (dimension === 4)).map((entry) => entry.source);
  const location = dimension === 4 ? flat : packed;
  for (let i = 0; i < paths.length; i += 24) {
    await convert(paths.slice(i, i + 24), dimension, dimension === 4 ? 1 : mipLevels, location);
  }
}
const arrayHeader = Buffer.from((await readFile(join(flat, 'white.dds'))).subarray(0, headerSize));
arrayHeader.writeUInt32LE(arrayHeader.readUInt32LE(8) | 0x20000, 8);
arrayHeader.writeUInt32LE(size, 12);
arrayHeader.writeUInt32LE(size, 16);
arrayHeader.writeUInt32LE(mipSizes[0], 20);
arrayHeader.writeUInt32LE(mipLevels, 28);
arrayHeader.writeUInt32LE(arrayHeader.readUInt32LE(108) | 0x400008, 108);
for (const [key, { source, flat: constant, dds }] of albedo) {
  const converted = dds ?? await readFile(join(constant ? flat : packed, basename(source).replace(/\.[^.]+$/, '.dds')));
  const info = ddsInfo(converted, source ?? key);
  if (constant) {
    if (info.width !== 4 || info.height !== 4 || converted.length !== headerSize + 16) {
      throw new Error(`Invalid constant preview slice ${key}`);
    }
    const blockKey = converted.toString('hex', headerSize);
    if (knownBlocks.has(blockKey)) {
      slices.set(key, knownBlocks.get(blockKey));
    } else {
      knownBlocks.set(blockKey, addSlice(key, pixelBlockData(converted), arrayHeader));
    }
  } else {
    if (info.width !== size || info.height !== size || info.mips !== mipLevels || converted.length !== headerSize + sliceSize) {
      throw new Error(`Invalid preview mip chain ${key}`);
    }
    addSlice(key, converted.subarray(headerSize), arrayHeader);
  }
}

for (const page of pages) {
  const header = Buffer.from(page.header);
  header.writeUInt32LE(page.slices.length, 140);
  // Repeat a single slice once so even a short final page has a 2D-array view.
  if (page.slices.length === 1) {
    header.writeUInt32LE(2, 140);
    page.slices.push(page.slices[0]);
  }
  await writeFile(join(target, page.uri), [header, ...page.slices]);
}
console.log(`${albedo.size} albedo bindings packed into arrays with ${pages.map((page) => page.slices.length).join(', ')} layers`);

for (const nodeId of scene.nodes) {
  const node = original.nodes[nodeId];
  if (node.matrix || node.translation || node.rotation || node.scale || node.children || node.skin != null) {
    throw new Error(`Preview expects pretransformed geometry: ${node.name}`);
  }
  if (node.mesh == null) continue;
  for (const primitive of original.meshes[node.mesh].primitives) {
    const source = original.materials[primitive.material];
    const { page, layer } = slices.get(albedoUri(source));
    const alphaClass = source.alphaMode ?? 'OPAQUE';
    const depthBias = source.extras?.directorDepthBias;
    const materialKey = JSON.stringify([page.index, alphaClass, !!source.doubleSided, depthBias]);
    if (!materialPages.has(materialKey)) {
      materialPages.set(materialKey, result.materials.push({
        name: `Midtown ${page.index} ${alphaClass}`,
        alphaMode: alphaClass,
        doubleSided: !!source.doubleSided,
        extras: {
          directorPreviewAtlas: page.uri,
          directorAlphaClass: alphaClass,
          directorDepthBias: depthBias,
        },
      }) - 1);
    }
    const position = original.accessors[primitive.attributes.POSITION];
    const cell = cellDimensions.map((size, axis) =>
      Math.floor((position.min[axis] + position.max[axis]) / (2 * size)));
    const key = alphaClass === 'BLEND' ? `blend:${originalPrimitives}` : `${cell.join(',')}:${materialKey}`;
    if (!batches.has(key)) batches.set(key, []);
    batches.get(key).push({
      primitive,
      layer,
      cutoff: alphaClass === 'MASK' ? source.alphaCutoff ?? 0.5 : 0,
      lightmapped: primitive.extras?.directorLightmap === true,
      unlit: source.extensions?.KHR_materials_unlit != null,
      material: materialPages.get(materialKey),
    });
    originalPrimitives++;
    originalTriangles += original.accessors[primitive.indices].count / 3;
  }
}

const binary = await open(join(target, 'preview.bin'), 'w');
function addStream(data, type, componentType, pending, details = {}) {
  const sized = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
  const bufferView = result.bufferViews.push({
    buffer: 0, byteLength: sized.length, byteOffset: offset, target: type === 'SCALAR' ? 34963 : 34962,
  }) - 1;
  offset += sized.length;
  pending.push(sized);
  const padding = (4 - sized.length % 4) % 4;
  if (padding) {
    pending.push(Buffer.alloc(padding));
    offset += padding;
  }
  return result.accessors.push({
    bufferView, type, componentType, count: data.length / components[type], ...details,
  }) - 1;
}

try {
  for (const [key, groupChunks] of batches) {
    // Split oversized cells so every preview batch stays within Uint16 index limits.
    const subBatches = [];
    let currentChunks = [];
    let currentVerts = 0;
    for (const chunk of groupChunks) {
      const count = original.accessors[chunk.primitive.attributes.POSITION].count;
      if (currentChunks.length && currentVerts + count > 65535) {
        subBatches.push(currentChunks);
        currentChunks = [];
        currentVerts = 0;
      }
      currentChunks.push(chunk);
      currentVerts += count;
    }
    if (currentChunks.length) subBatches.push(currentChunks);

    for (const [subIndex, chunks] of subBatches.entries()) {
      const vertexCount = chunks.reduce((sum, { primitive }) => sum + original.accessors[primitive.attributes.POSITION].count, 0);
      const indexCount = chunks.reduce((sum, { primitive }) => sum + original.accessors[primitive.indices].count, 0);
      const position = new Float32Array(vertexCount * 3);
      const normals = new Float32Array(vertexCount * 3);
      const uv = new Float32Array(vertexCount * 2);
      const lightUv = new Float32Array(vertexCount * 2);
      const colors = new Uint8Array(vertexCount * 4).fill(255);
      const surfaces = new Uint8Array(vertexCount * 4);
      const range = { min: [Infinity, Infinity, Infinity], max: [-Infinity, -Infinity, -Infinity] };
      const short = vertexCount <= 65535;
      const indices = new (short ? Uint16Array : Uint32Array)(indexCount);
      let vertex = 0;
      let index = 0;
      for (const { primitive, layer, cutoff, lightmapped, unlit } of chunks) {
        const { POSITION, NORMAL, TEXCOORD_0, TEXCOORD_1, COLOR_0 } = primitive.attributes;
        const geometry = original.accessors[POSITION];
        position.set(accessor(POSITION), vertex * 3);
        if (NORMAL != null) normals.set(accessor(NORMAL), vertex * 3);
        else for (let i = vertex * 3 + 1; i < (vertex + geometry.count) * 3; i += 3) normals[i] = 1;
        if (TEXCOORD_0 != null) uv.set(accessor(TEXCOORD_0), vertex * 2);
        if (TEXCOORD_1 != null) lightUv.set(accessor(TEXCOORD_1), vertex * 2);
        if (COLOR_0 != null) {
          const color = original.accessors[COLOR_0];
          if (color.componentType !== 5121 || !color.normalized || color.type !== 'VEC4') {
            throw new Error(`Preview expected normalized RGBA8 for accessor ${COLOR_0}`);
          }
          colors.set(accessor(COLOR_0), vertex * 4);
        }
        for (let corner = 0; corner < 3; corner++) {
          range.min[corner] = Math.min(range.min[corner], geometry.min[corner]);
          range.max[corner] = Math.max(range.max[corner], geometry.max[corner]);
        }
        const cutoffByte = Math.round(Math.min(1, Math.max(0, cutoff)) * 255);
        const lightByte = lightmapped ? 1 : 0;
        const unlitByte = unlit ? 1 : 0;
        for (let i = vertex * 4; i < (vertex + geometry.count) * 4; i += 4) {
          surfaces[i] = layer;
          surfaces[i + 1] = cutoffByte;
          surfaces[i + 2] = lightByte;
          surfaces[i + 3] = unlitByte;
        }
        const sourceIndices = accessor(primitive.indices);
        if ((primitive.mode ?? 4) !== 4 || sourceIndices.length % 3 !== 0) {
          throw new Error(`Invalid triangles for preview primitive ${primitive.indices}`);
        }
        for (const sourceIndex of sourceIndices) {
          if (sourceIndex >= geometry.count) throw new Error(`Out-of-bounds index in primitive ${primitive.indices}`);
          indices[index++] = sourceIndex + vertex;
        }
        vertex += geometry.count;
      }
      const pending = [];
      const primitive = {
        material: chunks[0].material,
        attributes: {
          POSITION: addStream(position, 'VEC3', 5126, pending, range),
          NORMAL: addStream(normals, 'VEC3', 5126, pending),
          TEXCOORD_0: addStream(uv, 'VEC2', 5126, pending),
          TEXCOORD_1: addStream(lightUv, 'VEC2', 5126, pending),
          COLOR_0: addStream(colors, 'VEC4', 5121, pending, { normalized: true }),
          _DIRECTOR_SURFACE: addStream(surfaces, 'VEC4', 5121, pending),
        },
        indices: addStream(indices, 'SCALAR', short ? 5123 : 5125, pending),
      };
      const mesh = result.meshes.push({ primitives: [primitive] }) - 1;
      const nodeName = subBatches.length > 1 ? `${key}:${subIndex}` : key;
      result.scenes[0].nodes.push(result.nodes.push({ mesh, name: nodeName }) - 1);
      await binary.writeFile(pending);
    }
  }
} finally {
  await binary.close();
}

result.buffers = [{ byteLength: offset, uri: 'preview.bin' }];
await writeFile(join(target, 'preview.gltf'), JSON.stringify(result));
for (const location of [flat, packed]) {
  for (const name of await readdir(location)) await unlink(join(location, name));
  await rmdir(location);
}
await unlink(whiteSource);
await rmdir(staging);
console.log(`${originalPrimitives} → ${batches.size} render batches, ${originalTriangles} triangles, ${result.materials.length} materials, ${Math.round(offset / 1e6)} MB geometry`);
