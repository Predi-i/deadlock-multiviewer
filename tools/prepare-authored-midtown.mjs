import { access, mkdir, readFile, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

const flags = new Set(process.argv.slice(2).filter((arg) => arg.startsWith('--')));
const positional = process.argv.slice(2).filter((arg) => !arg.startsWith('--'));
const [input, output, dependencies] = positional;
const tactical = flags.has('--tactical');
const skipTextures = flags.has('--skip-textures');
if (!input || !output || !dependencies) {
  throw new Error('Usage: node tools/prepare-authored-midtown.mjs <VRF .gltf> <output folder> <folder with sharp and meshoptimizer installed> [--tactical] [--skip-textures]');
}
const require = createRequire(join(resolve(dependencies), 'package.json'));
const sharp = require('sharp');
const { MeshoptSimplifier } = await import(pathToFileURL(require.resolve('meshoptimizer/simplifier')));
await MeshoptSimplifier.ready;

const original = JSON.parse(await readFile(input, 'utf8'));
const geometry = await Promise.all(original.buffers.map((b) => readFile(join(dirname(input), b.uri))));
const result = {
  asset: { version: '2.0', generator: original.asset.generator + ' / Deadlock Multiviewer' },
  scene: 0, scenes: [{ name: 'Midtown', nodes: [] }],
  nodes: [], meshes: [], accessors: [], bufferViews: [], materials: [],
  samplers: [{ magFilter: 9729, minFilter: 9987, wrapS: 10497, wrapT: 10497 }],
  images: [], textures: [], buffers: [],
};

const componentTypes = { 5121: Uint8Array, 5123: Uint16Array, 5125: Uint32Array, 5126: Float32Array };
const components = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 };
const cache = new Map();
function readAccessor(id) {
  if (!cache.has(id)) {
    const a = original.accessors[id];
    const v = original.bufferViews[a.bufferView];
    const binary = geometry[v.buffer];
    const Type = componentTypes[a.componentType];
    const width = components[a.type];
    if (!Type || (v.byteStride && v.byteStride !== width * Type.BYTES_PER_ELEMENT) || a.sparse) {
      throw new Error(`Unsupported map accessor ${id}`);
    }
    const offset = binary.byteOffset + (v.byteOffset ?? 0) + (a.byteOffset ?? 0);
    cache.set(id, new Type(binary.buffer, offset, a.count * width));
  }
  return cache.get(id);
}

const parts = new Map();
const materials = new Map();
const imageIds = new Map();
function packTexture(reference, color) {
  if (!reference) return undefined;
  const image = original.images[original.textures[reference.index].source];
  const size = color ? 512 : 128;
  const key = `${image.uri}:${size}`;
  if (!imageIds.has(key)) {
    const name = `${size}-${basename(image.uri)}`;
    const source = result.images.push({ uri: `textures/${name}` }) - 1;
    const index = result.textures.push({ source, sampler: 0 }) - 1;
    imageIds.set(key, { name, uri: image.uri, size, index });
  }
  return { ...reference, index: imageIds.get(key).index };
}

function packMaterial(id) {
  const source = original.materials[id];
  const pbr = source.pbrMetallicRoughness ?? {};
  const vmat = source.extras?.vmat;
  const params = vmat?.IntParams;
  const depthBias = vmat?.ShaderName === 'citadel_overlay.vfx'
    || params?.F_DEPTHBIAS === 1 || params?.F_DEPTH_BIAS === 1;
  const effectiveAlphaMode = tactical && source.alphaMode === 'BLEND' ? 'MASK' : source.alphaMode;
  const effectiveCutoff = tactical && source.alphaMode === 'BLEND'
    ? 0.25
    : (effectiveAlphaMode === 'MASK' && source.alphaCutoff !== 0.5 ? source.alphaCutoff : undefined);
  const data = {
    ...(effectiveAlphaMode && effectiveAlphaMode !== 'OPAQUE' ? {
      alphaMode: effectiveAlphaMode,
      alphaCutoff: effectiveCutoff,
    } : {}),
    ...(source.doubleSided ? { doubleSided: true } : {}),
    ...(source.emissiveFactor ? { emissiveFactor: source.emissiveFactor } : {}),
    ...(source.extensions?.KHR_materials_unlit ? { extensions: { KHR_materials_unlit: {} } } : {}),
    ...(depthBias ? { extras: { directorDepthBias: 64 } } : {}),
    normalTexture: tactical ? undefined : packTexture(source.normalTexture, false),
    emissiveTexture: packTexture(source.emissiveTexture, true),
    pbrMetallicRoughness: {
      ...pbr,
      baseColorFactor: undefined,
      baseColorTexture: packTexture(pbr.baseColorTexture, true),
      metallicRoughnessTexture: tactical ? undefined : packTexture(pbr.metallicRoughnessTexture, false),
    },
  };
  // Keep the existing sort boundaries for transparent surfaces.
  const key = JSON.stringify([data, effectiveAlphaMode === 'BLEND' ? source.name : null]);
  if (!materials.has(key)) materials.set(key, result.materials.push({ name: source.name, ...data }) - 1);
  return materials.get(key);
}

const linearColor = Float32Array.from({ length: 256 }, (_, value) => {
  const srgb = value / 255;
  return srgb <= 0.04045 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
});

function packVertexColors(primitive, vertices, material) {
  const vmat = material.extras?.vmat;
  const shader = vmat?.ShaderName ?? '';
  const environment = shader.startsWith('environment_');
  const paintedObjectTint = shader === 'environment_simple.vfx';
  const params = vmat?.IntParams;
  const pbrVertexColor = shader === 'pbr.vfx' && (params?.F_VERTEX_COLOR || params?.F_PAINT_VERTEX_COLORS);
  const colorId = primitive.attributes.COLOR_0;
  const color = (environment || pbrVertexColor) && colorId != null ? readAccessor(colorId) : null;
  const blendId = primitive.attributes._TEXCOORD_4;
  const blend = paintedObjectTint && blendId != null ? readAccessor(blendId) : null;
  const tint = material.pbrMetallicRoughness?.baseColorFactor ?? [1, 1, 1, 1];
  if (!color && tint.every((channel) => channel === 1)) return null;
  const strength = vmat?.FloatParams?.g_fVertexColorStrength1 ?? 1;
  const colors = new Uint8Array(vertices.length * 4);
  for (let vertex = 0; vertex < vertices.length; vertex++) {
    const source = vertices[vertex] * 4;
    const target = vertex * 4;
    const alpha = color ? color[source + 3] / 255 : 0;
    const paint = environment ? alpha * strength : pbrVertexColor && color ? strength : 0;
    const objectTint = blend ? Math.min(1, Math.max(0, blend[source + 3])) : 1;
    for (let channel = 0; channel < 3; channel++) {
      const painted = color ? 1 + (linearColor[color[source + channel]] - 1) * paint : 1;
      const tinted = 1 + (tint[channel] - 1) * objectTint;
      colors[target + channel] = Math.round(Math.min(1, Math.max(0, tinted * painted)) * 255);
    }
    const opacity = 1 + (tint[3] - 1) * objectTint;
    colors[target + 3] = Math.round(opacity * (pbrVertexColor && color ? alpha : 1) * 255);
  }
  return colors;
}

const groups = new Map();
function include(node, primitive) {
  if (primitive.indices == null || primitive.attributes.POSITION == null) return;
  const material = original.materials[primitive.material];
  const shader = material?.extras?.vmat?.ShaderName ?? '';
  // These volumes require the game's own shaders and obscure solid geometry as generic PBR.
  if (!material || /^(cosmic_veil|fog|volumetric|particle|sprite|water_depth)/.test(shader)) return;
  if (tactical && material.alphaMode === 'BLEND') {
    return;
  }
  if (tactical && /^(ghosts_passive|pigeon|candle_1_simple|chimney_smoke|ivy_wall_leaves|park_tree_leaves|hideout_vertex_color|backdrop_building_facade)/i.test(material.name ?? '')) {
    return;
  }
  const key = JSON.stringify([
    primitive.attributes, primitive.material, primitive.extras?.directorLightmapTexCoord, node.matrix,
  ]);
  if (!groups.has(key)) groups.set(key, { node, primitive, indices: new Set() });
  groups.get(key).indices.add(primitive.indices);
}

for (const node of original.nodes) {
  if (node.mesh == null || node.skin != null) continue;
  if (node.translation || node.rotation || node.scale) throw new Error(`Unexpected transform on ${node.name}`);
  for (const primitive of original.meshes[node.mesh].primitives) include(node, primitive);
}

const cellSize = tactical ? 24 : 18;
const transformScale = 0.01 / 0.0254;
const underground = tactical
  ? Object.values(JSON.parse(await readFile(new URL('../shared/midtown-underground.json', import.meta.url))))
    .map(([[minX, minY, minZ], [maxX, maxY, maxZ]]) => [
      [minX * 0.01, minZ * 0.01, -maxY * 0.01],
      [maxX * 0.01, maxZ * 0.01, -minY * 0.01],
    ])
  : [];

function overlapsUnderground(a, b, c) {
  return underground.some(([min, max]) => min.every((value, axis) =>
    Math.max(a[axis], b[axis], c[axis]) >= value
      && Math.min(a[axis], b[axis], c[axis]) <= max[axis]));
}

// VRF writes [Source Y, Source Z, Source X] in meters. Multiviewer uses [X,Z,-Y].
function frame(data, vertex, matrix, direction = false) {
  const i = vertex * 3;
  const x = data[i], y = data[i + 1], z = data[i + 2];
  const scale = direction ? 1 : transformScale;
  if (!matrix) return [z * scale, y * scale, -x * scale];
  const w = direction ? 0 : 1;
  const result = [
    (matrix[2]*x + matrix[6]*y + matrix[10]*z + w*matrix[14]) * scale,
    (matrix[1]*x + matrix[5]*y + matrix[9]*z + w*matrix[13]) * scale,
    -(matrix[0]*x + matrix[4]*y + matrix[8]*z + w*matrix[12]) * scale,
  ];
  if (!direction) return result;
  const length = Math.hypot(...result) || 1;
  return result.map((a) => a / length);
}

function cross(a, b) {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

function normalTransform(matrix) {
  if (!matrix) return { matrix: undefined, sign: 1 };
  const [a, b, c] = [matrix.slice(0, 3), matrix.slice(4, 7), matrix.slice(8, 11)];
  const x = cross(b, c);
  const y = cross(c, a);
  const z = cross(a, b);
  const determinant = a.reduce((sum, v, i) => sum + v * x[i], 0);
  const sign = Math.sign(determinant);
  const columns = [...x, 0, ...y, 0, ...z, 0].map((v) => v * sign);
  return { matrix: columns, sign };
}

function repairNormals(positions, indices, normals) {
  const missing = new Uint8Array(normals.length / 3);
  let count = 0;
  for (let i = 0; i < normals.length; i += 3) {
    if (!(Math.hypot(normals[i], normals[i + 1], normals[i + 2]) > 0.1)) {
      missing[i / 3] = 1;
      normals.fill(0, i, i + 3);
      count++;
    }
  }
  if (!count) return 0;
  for (let i = 0; i < indices.length; i += 3) {
    const [a, b, c] = indices.subarray(i, i + 3);
    if (!missing[a] && !missing[b] && !missing[c]) continue;
    const p = a * 3, q = b * 3, r = c * 3;
    const ab = positions.subarray(q, q + 3).map((v, axis) => v - positions[p + axis]);
    const ac = positions.subarray(r, r + 3).map((v, axis) => v - positions[p + axis]);
    const face = cross(ab, ac);
    for (const vertex of [a, b, c]) {
      if (!missing[vertex]) continue;
      for (let axis = 0; axis < 3; axis++) normals[vertex * 3 + axis] += face[axis];
    }
  }
  for (let vertex = 0; vertex < missing.length; vertex++) {
    if (!missing[vertex]) continue;
    const offset = vertex * 3;
    const vector = normals.subarray(offset, offset + 3);
    const length = Math.hypot(...vector);
    normals.set(length > 0 ? vector.map((v) => v / length) : [0, 1, 0], offset);
  }
  return count;
}

let originalCount = 0, kept = 0, repairedNormals = 0;
const opaqueSimplifyFlags = ['LockBorder', 'Permissive', 'RegularizeLight', 'ErrorAbsolute'];
for (const { node, primitive, indices } of groups.values()) {
  const attr = primitive.attributes;
  const position = readAccessor(attr.POSITION);
  const matrix = node.matrix;
  const normalsMatrix = normalTransform(matrix);
  if (normalsMatrix.sign === 0) continue;
  const triangles = [];
  const undergroundTriangles = [];
  const unique = new Map();
  const normal = attr.NORMAL == null ? null : readAccessor(attr.NORMAL);
  const tex = attr.TEXCOORD_0 == null ? null : readAccessor(attr.TEXCOORD_0);
  const tangent = attr.TANGENT == null ? null : readAccessor(attr.TANGENT);
  const m = original.materials[primitive.material];
  const lightmapKey = primitive.extras?.directorLightmapTexCoord;
  const pbr = m.pbrMetallicRoughness;
  const secondaryTexture = [
    m.normalTexture, m.occlusionTexture, m.emissiveTexture, pbr?.baseColorTexture, pbr?.metallicRoughnessTexture,
  ].some((reference) => reference?.texCoord === 1 || reference?.extensions?.KHR_texture_transform?.texCoord === 1);
  const lightmapped = lightmapKey != null && attr[lightmapKey] != null
    && (!secondaryTexture || lightmapKey === 'TEXCOORD_1');
  const uv1Id = lightmapped ? attr[lightmapKey] : attr.TEXCOORD_1;
  const uv1 = uv1Id == null ? null : readAccessor(uv1Id);
  const withTangent = !tactical && !!(tangent && m.normalTexture);
  const vertices = new Map();
  function point(index) {
    if (!vertices.has(index)) vertices.set(index, frame(position, index, matrix));
    return vertices.get(index);
  }
  for (const accessor of indices) {
    const sourceIndices = readAccessor(accessor);
    for (let i = 0; i < sourceIndices.length; i += 3) {
      originalCount++;
      let a = sourceIndices[i], b = sourceIndices[i + 1], c = sourceIndices[i + 2];
      if (a === b || b === c || a === c) continue;
      if (b < a && b < c) [a, b, c] = [b, c, a];
      else if (c < a) [a, b, c] = [c, a, b];
      const p = point(a), q = point(b), r = point(c);
      const x = (p[0] + q[0] + r[0]) / 3;
      const y = (p[1] + q[1] + r[1]) / 3;
      const z = (p[2] + q[2] + r[2]) / 3;
      // Keep the playable world and its skyline. Discard geometry from separate distant rooms.
      let destination = triangles;
      if (tactical) {
        if (Math.abs(x) > 135 || Math.abs(z) > 125 || y > 44) continue;
        if (y < -2) {
          if (!overlapsUnderground(p, q, r)) continue;
          destination = undergroundTriangles;
        }
      } else if (Math.abs(x) > 160 || Math.abs(z) > 145 || y < -28 || y > 115) {
        continue;
      }
      if (!unique.has(a)) unique.set(a, new Set());
      const pair = b * 16_777_216 + c;
      const edges = unique.get(a);
      if (edges.has(pair)) continue;
      edges.add(pair);
      if (normalsMatrix.sign < 0) destination.push(a, c, b);
      else destination.push(a, b, c);
    }
  }
  if (!triangles.length && !undergroundTriangles.length) continue;
  const material = packMaterial(primitive.material);
  const remap = new Map();
  const list = [];
  function localIndex(id) {
    if (!remap.has(id)) {
      remap.set(id, list.length);
      list.push(id);
    }
    return remap.get(id);
  }
  const localIndices = Uint32Array.from(triangles, localIndex);
  const preservedIndices = Uint32Array.from(undergroundTriangles, localIndex);
  const pos = Float32Array.from(list.flatMap(point));
  const normals = normal
    ? Float32Array.from(list.flatMap((id) => frame(normal, id, normalsMatrix.matrix, true)))
    : new Float32Array(pos.length);
  let normalIndices = localIndices;
  if (preservedIndices.length) {
    normalIndices = new Uint32Array(localIndices.length + preservedIndices.length);
    normalIndices.set(localIndices);
    normalIndices.set(preservedIndices, localIndices.length);
  }
  repairedNormals += repairNormals(pos, normalIndices, normals);
  if (tactical && normals && result.materials[material]?.extras?.directorDepthBias) {
    for (let v = 0; v < list.length; v++) {
      pos[v * 3] += normals[v * 3] * 0.025;
      pos[v * 3 + 1] += normals[v * 3 + 1] * 0.025;
      pos[v * 3 + 2] += normals[v * 3 + 2] * 0.025;
    }
  }
  const uv = tex ? Float32Array.from(list.flatMap((id) => [tex[id*2], tex[id*2+1]])) : null;
  const colors = packVertexColors(primitive, list, m);
  const surfaces = [localIndices, preservedIndices];
  // Simplify each source surface before partitioning it for culling.
  // Independent simplification of cells can pull shared triangles apart.
  const minimumIndices = tactical ? 120 : 240;
  const isOpaque = (m.alphaMode ?? 'OPAQUE') === 'OPAQUE';
  if (uv && normals && surfaces.some((indices) => indices.length >= minimumIndices) && isOpaque) {
    const weights = tactical ? [0.25, 0.25, 0.25, 0.25, 0.25] : [0.15, 0.15, 0.2, 0.2, 0.2];
    if (lightmapped) weights.push(...(tactical ? [4, 4] : [8, 8]));
    if (colors) weights.push(0.35, 0.35, 0.35);
    const stride = weights.length;
    const attrib = new Float32Array(list.length * stride);
    for (let v = 0; v < list.length; v++) {
      const offset = v * stride;
      attrib.set(uv.subarray(v * 2, v * 2 + 2), offset);
      attrib.set(normals.subarray(v * 3, v * 3 + 3), offset + 2);
      let next = offset + 5;
      if (lightmapped) {
        attrib.set(uv1.subarray(list[v] * 2, list[v] * 2 + 2), next);
        next += 2;
      }
      if (colors) {
        attrib[next] = colors[v * 4] / 255;
        attrib[next + 1] = colors[v * 4 + 1] / 255;
        attrib[next + 2] = colors[v * 4 + 2] / 255;
      }
    }
    for (const [index, indices] of surfaces.entries()) {
      if (indices.length < minimumIndices) continue;
      const isUnderground = index === 1;
      const ratio = isUnderground ? 0.25 : tactical ? 0.12 : 0.10;
      const error = isUnderground ? 0.025 : tactical ? 0.045 : 0.065;
      const target = Math.max(24, Math.floor(indices.length * ratio / 3) * 3);
      const flags = tactical
        ? ['LockBorder', 'RegularizeLight', 'ErrorAbsolute']
        : [...opaqueSimplifyFlags];
      // The seam shared by the two partitions must stay fixed.
      if (preservedIndices.length && !flags.includes('LockBorder')) flags.push('LockBorder');
      [surfaces[index]] = MeshoptSimplifier.simplifyWithAttributes(
        indices, pos, 3, attrib, stride, weights, null, target, error, flags,
      );
    }
  }
  const cells = new Map();
  for (const indices of surfaces) {
    for (let i = 0; i < indices.length; i += 3) {
      const a = indices[i] * 3, b = indices[i + 1] * 3, c = indices[i + 2] * 3;
      const x = (pos[a] + pos[b] + pos[c]) / 3;
      const z = (pos[a + 2] + pos[b + 2] + pos[c + 2]) / 3;
      const key = `${Math.floor(x / cellSize)},${Math.floor(z / cellSize)}`;
      if (!cells.has(key)) cells.set(key, []);
      cells.get(key).push(indices[i], indices[i + 1], indices[i + 2]);
    }
    kept += indices.length / 3;
  }
  for (const [cell, cellTriangles] of cells) {
    const key = `${cell}:${material}:${!!normals}:${!!uv}:${!!uv1}:${withTangent}:${lightmapped}`;
    if (!parts.has(key)) parts.set(key, []);
    const cellIndices = Uint32Array.from(cellTriangles);
    const [move, count] = MeshoptSimplifier.compactMesh(cellIndices);
    const ids = new Uint32Array(count);
    for (let i = 0; i < move.length; i++) if (move[i] !== 0xffffffff) ids[move[i]] = i;
    const p = {
      indices: cellIndices, material, lightmapped,
      attributes: {
        POSITION: Float32Array.from(Array.from(ids).flatMap((i) => [
          pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2],
        ])),
      },
    };
    if (colors) {
      p.colors = new Uint8Array(count * 4);
      for (let i = 0; i < count; i++) p.colors.set(colors.subarray(ids[i] * 4, ids[i] * 4 + 4), i * 4);
    }
    if (normals) p.attributes.NORMAL = Float32Array.from(Array.from(ids).flatMap((i) => [normals[i*3], normals[i*3+1], normals[i*3+2]]));
    if (uv) p.attributes.TEXCOORD_0 = Float32Array.from(Array.from(ids).flatMap((i) => [uv[i*2], uv[i*2+1]]));
    if (uv1) p.attributes.TEXCOORD_1 = Float32Array.from(Array.from(ids).flatMap((i) => [uv1[list[i]*2], uv1[list[i]*2+1]]));
    if (withTangent) {
      p.attributes.TANGENT = Float32Array.from(Array.from(ids).flatMap((i) => {
        const id = list[i];
        const at = id * 4;
        const t = frame(tangent.subarray(at, at + 3), 0, matrix, true);
        return [...t, tangent[at + 3] * normalsMatrix.sign];
      }));
    }
    parts.get(key).push(p);
  }
}
console.log(`${groups.size} source groups, ${originalCount} input triangles, ${kept} retained triangles, ${parts.size} material cells, ${repairedNormals} repaired normals`);

const batches = new Map();
for (const [key, chunks] of parts) {
  const [cell, ...layout] = key.split(':');
  const material = result.materials[chunks[0].material];
  const triangles = chunks.reduce((sum, chunk) => sum + chunk.indices.length / 3, 0);
  let batch = key;
  // Combine small batches from neighboring cells while retaining tight bounds on larger surfaces.
  if (triangles <= 512 && material.alphaMode !== 'BLEND') {
    const [x, z] = cell.split(',').map(Number);
    batch = [`small-${Math.floor(x / 2)},${Math.floor(z / 2)}`, ...layout].join(':');
  }
  if (!batches.has(batch)) batches.set(batch, []);
  batches.get(batch).push(...chunks);
}

const buffers = [];
let length = 0;
function addAccessor(data, name, componentType) {
  const type = name === 'INDICES' ? 'SCALAR' : name.startsWith('TEXCOORD_') ? 'VEC2'
    : name === 'TANGENT' || name === 'COLOR_0' ? 'VEC4' : 'VEC3';
  const count = data.length / components[type];
  const bufferView = result.bufferViews.push({
    buffer: 0, byteLength: data.byteLength, byteOffset: length,
    target: name === 'INDICES' ? 34963 : 34962,
  }) - 1;
  buffers.push(Buffer.from(data.buffer, data.byteOffset, data.byteLength));
  const pad = (4 - (data.byteLength % 4)) % 4;
  if (pad) buffers.push(Buffer.alloc(pad));
  length += data.byteLength + pad;
  const accessor = { bufferView, componentType, type, count };
  if (name === 'COLOR_0') accessor.normalized = true;
  if (name === 'POSITION') {
    accessor.min = [Infinity, Infinity, Infinity];
    accessor.max = [-Infinity, -Infinity, -Infinity];
    for (let index = 0; index < data.length; index += 3) {
      for (let c = 0; c < 3; c++) {
        accessor.min[c] = Math.min(accessor.min[c], data[index + c]);
        accessor.max[c] = Math.max(accessor.max[c], data[index + c]);
      }
    }
  }
  return result.accessors.push(accessor) - 1;
}

for (const [key, chunks] of batches) {
  const names = Object.keys(chunks[0].attributes);
  const arrays = Object.fromEntries(names.map((name) => [
    name, new Float32Array(chunks.reduce((sum, p) => sum + p.attributes[name].length, 0)),
  ]));
  const vertexCount = arrays.POSITION.length / 3;
  const tinted = chunks.some((chunk) => chunk.colors);
  const colors = tinted ? new Uint8Array(vertexCount * 4).fill(255) : null;
  const short = vertexCount <= 65_535;
  const outIndices = new (short ? Uint16Array : Uint32Array)(
    chunks.reduce((sum, p) => sum + p.indices.length, 0),
  );
  let indexOffset = 0;
  let vertexOffset = 0;
  for (const p of chunks) {
    for (const name of names) {
      const step = p.attributes[name].length * 3 / p.attributes.POSITION.length;
      arrays[name].set(p.attributes[name], vertexOffset * step);
    }
    for (let n = 0; n < p.indices.length; n++) outIndices[indexOffset + n] = p.indices[n] + vertexOffset;
    if (p.colors) colors.set(p.colors, vertexOffset * 4);
    indexOffset += p.indices.length;
    vertexOffset += p.attributes.POSITION.length / 3;
  }
  const attributes = Object.fromEntries(names.map((name) => [name, addAccessor(arrays[name], name, 5126)]));
  if (colors) attributes.COLOR_0 = addAccessor(colors, 'COLOR_0', 5121);
  const indices = addAccessor(outIndices, 'INDICES', short ? 5123 : 5125);
  const material = chunks[0].material;
  const extras = chunks[0].lightmapped ? { directorLightmap: true } : undefined;
  const mesh = result.meshes.push({ primitives: [{ attributes, indices, material, extras }] }) - 1;
  result.scenes[0].nodes.push(result.nodes.push({ mesh, name: `${key} ${result.materials[material].name}` }) - 1);
}
if (result.materials.some((m) => m.extensions)) result.extensionsUsed = ['KHR_materials_unlit'];
result.buffers = [{ byteLength: length, uri: 'midtown.bin' }];
await mkdir(join(output, 'textures'), { recursive: true });
await writeFile(join(output, 'midtown.gltf'), JSON.stringify(result));
await writeFile(join(output, 'midtown.bin'), buffers);
const images = [...imageIds.values()];
if (!skipTextures) {
  for (let i = 0; i < images.length; i += 12) {
    await Promise.all(images.slice(i, i + 12).map(async ({ name, uri, size }) => {
      const path = join(output, 'textures', name);
      if (await access(path).then(() => true, () => false)) return;
      await sharp(join(dirname(input), decodeURIComponent(uri))).resize({
        width: size, height: size, fit: 'inside', withoutEnlargement: true,
      }).png({ compressionLevel: 5 }).toFile(path);
    }));
  }
}
console.log(`${batches.size} render batches, ${result.materials.length} materials, ${images.length} actual texture bindings, ${Math.round(length / 1e6)} MB geometry`);
