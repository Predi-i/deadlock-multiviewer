import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';

const [source, destination, dependencies, metadata, ...only] = process.argv.slice(2);
if (!source || !destination || !dependencies || !metadata) {
  throw new Error('Usage: node tools/prepare-authored-heroes.mjs <VRF GLB folder> <output folder> <npm folder with gl-matrix and sharp> <VRF model DATA dumps by hero ID>');
}
const require = createRequire(join(resolve(dependencies), 'package.json'));
const { mat4, quat, vec3 } = require('gl-matrix');
const sharp = require('sharp');
await mkdir(destination, { recursive: true });

const widths = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 };
const sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
const vertexReaders = {
  5121: 'readUInt8', 5123: 'readUInt16LE', 5125: 'readUInt32LE', 5126: 'readFloatLE',
};
const vertexWriters = { 5123: 'writeUInt16LE', 5125: 'writeUInt32LE', 5126: 'writeFloatLE' };
const maxJoints = 256;

const clipNames = {
  idle: ['primary_stand_idle', 'weapon_stand_idle', 'item_stand_idle', 'primary_idle', 'stand_idle', 'hideout_stand_idle'],
  forward: ['primary_run_n', 'weapon_run_n', 'item_run_n', 'run_n', 'primary_run_center', 'weapon_run_center', 'item_run_center'],
  back: ['primary_run_s', 'weapon_run_s', 'item_run_s', 'run_s'],
  left: ['primary_run_w', 'weapon_run_w', 'item_run_w', 'run_w'],
  right: ['primary_run_e', 'weapon_run_e', 'item_run_e', 'run_e'],
  zipline: ['zipline_attached_loop', 'zipline_ride', 'zipline_loop', 'zipline_attached_boosted_loop'],
};

function anchorCloth(nodes) {
  const parents = new Map(nodes.flatMap((node, id) => (node.children ?? []).map((child) => [child, id])));
  const rest = new Map();
  function transform(id) {
    if (rest.has(id)) return rest.get(id);
    const node = nodes[id];
    const local = node.matrix ?? mat4.fromRotationTranslationScale(
      mat4.create(), node.rotation ?? [0, 0, 0, 1], node.translation ?? [0, 0, 0], node.scale ?? [1, 1, 1],
    );
    const parent = parents.get(id);
    const world = parent == null ? local : mat4.mul(mat4.create(), transform(parent), local);
    rest.set(id, world);
    return world;
  }
  const cloth = nodes.flatMap((node, i) => node.name?.startsWith('$cloth') ? [i] : []);
  if (!cloth.length) return 0;
  const torso = nodes.flatMap((node, i) =>
    /^(pelvis|hips|spine_\d+|clavicle_[LR]|neck_0|head)$/i.test(node.name) ? [i] : []);
  if (!torso.length) throw new Error('Cannot anchor cloth without an anatomical joint');
  const legs = nodes.flatMap((node, i) => /^leg_(upper|lower)_[LR]$/i.test(node.name) ? [i] : []);
  for (const id of cloth) {
    const node = nodes[id];
    const world = transform(id);
    const at = mat4.getTranslation(vec3.create(), world);
    const chest = torso.filter((i) => /^(pelvis|hips|spine_\d+)$/i.test(nodes[i].name));
    const legCloth = nodes[parents.get(id)].name === 'bebop' && legs.length;
    const candidates = legCloth ? legs : chest.length ? chest : torso;
    const anchor = [...candidates].sort((a, b) => distance(a) - distance(b))[0];
    function distance(i) {
      const joint = mat4.getTranslation(vec3.create(), transform(i));
      // Cloth below the hips hangs from the torso. It must not be pulled apart by stride.
      if (legCloth) return vec3.squaredDistance(at, joint);
      return Math.abs(at[1] - joint[1]);
    }
    const parent = parents.get(id);
    nodes[parent].children = nodes[parent].children.filter((child) => child !== id);
    (nodes[anchor].children ??= []).push(id);
    const inverse = mat4.invert(mat4.create(), transform(anchor));
    const local = mat4.mul(mat4.create(), inverse, world);
    node.rotation = Array.from(mat4.getRotation(quat.create(), local));
    node.translation = Array.from(mat4.getTranslation(vec3.create(), local));
    node.scale = Array.from(mat4.getScaling(vec3.create(), local));
    delete node.matrix;
  }
  return cloth.length;
}

function defaultMeshes(data, meshes) {
  const mask = data.match(/m_nDefaultMeshGroupMask\s*=\s*(\d+)/)?.[1];
  if (mask == null) throw new Error('Missing model default mesh group');
  const values = (name) => data.match(new RegExp(`${name}\\s*=\\s*\\[([^\\]]*)\\]`))?.[1]
    .match(/\d+/g)?.map(BigInt) ?? [];
  const groups = values('m_refMeshGroupMasks');
  const lods = values('m_refLODGroupMasks');
  if (groups.length !== lods.length) throw new Error('Mesh group and LOD mask lengths differ');
  const chosen = groups.filter((_, index) => (lods[index] & 1n) !== 0n);
  if (chosen.length !== meshes.length) throw new Error('The model export does not match the model LOD0 mesh list');
  const visible = chosen.map((group) => group === 0n || (BigInt(mask) & group) !== 0n);
  if (!visible.some(Boolean)) throw new Error('No meshes in the default group');
  return visible;
}

async function prepare(file, data) {
  const jsonLength = file.readUInt32LE(12);
  const doc = JSON.parse(file.toString('utf8', 20, 20 + jsonLength));
  const binary = file.subarray(28 + jsonLength);
  const originalViews = doc.bufferViews;
  const originalAccessors = doc.accessors;
  const originalMeshes = doc.meshes;
  const visibleMeshes = defaultMeshes(data, originalMeshes);
  const originalSkins = doc.skins;
  const originalNodes = doc.nodes.slice();
  const clothJoints = anchorCloth(originalNodes);
  const nodeParents = new Map(
    originalNodes.flatMap((node, id) => (node.children ?? []).map((child) => [child, id])),
  );
  doc.bufferViews = [];
  doc.accessors = [];
  doc.meshes = [];
  doc.skins = [];
  const views = new Map();
  const accessors = new Map();
  const staticMeshes = new Map();
  const buffers = [];
  let length = 0;
  let maxPalette = 0;
  let lostWeight = 0;
  let weightedVertices = 0;
  const alignment = Buffer.alloc(3);

  function addView(data, properties = {}) {
    const padding = (4 - (length % 4)) % 4;
    if (padding) buffers.push(alignment.subarray(0, padding));
    length += padding;
    const id = doc.bufferViews.push({
      ...properties, buffer: 0, byteOffset: length, byteLength: data.length,
    }) - 1;
    buffers.push(data);
    length += data.length;
    return id;
  }

  function copyView(id) {
    if (!views.has(id)) {
      const view = originalViews[id];
      const offset = view.byteOffset ?? 0;
      views.set(id, addView(binary.subarray(offset, offset + view.byteLength), view));
    }
    return views.get(id);
  }

  function copyAccessor(id) {
    if (!accessors.has(id)) {
      const accessor = { ...originalAccessors[id] };
      if (accessor.bufferView != null) accessor.bufferView = copyView(accessor.bufferView);
      if (accessor.sparse) {
        accessor.sparse.indices.bufferView = copyView(accessor.sparse.indices.bufferView);
        accessor.sparse.values.bufferView = copyView(accessor.sparse.values.bufferView);
      }
      accessors.set(id, doc.accessors.push(accessor) - 1);
    }
    return accessors.get(id);
  }

  function table(id) {
    const accessor = originalAccessors[id];
    const view = originalViews[accessor.bufferView];
    const start = (view?.byteOffset ?? 0) + (accessor.byteOffset ?? 0);
    const size = sizes[accessor.componentType];
    const width = widths[accessor.type];
    const rowSize = size * width;
    const stride = view?.byteStride ?? rowSize;
    const sparse = new Map();
    if (accessor.sparse) {
      const { count, indices, values } = accessor.sparse;
      const indexStart = (originalViews[indices.bufferView].byteOffset ?? 0) + (indices.byteOffset ?? 0);
      const valueStart = (originalViews[values.bufferView].byteOffset ?? 0) + (values.byteOffset ?? 0);
      for (let i = 0; i < count; ++i) {
        const index = binary[vertexReaders[indices.componentType]](indexStart + i * sizes[indices.componentType]);
        sparse.set(index, binary.subarray(valueStart + i * rowSize, valueStart + (i + 1) * rowSize));
      }
    }
    const zero = Buffer.alloc(rowSize);
    const row = (i) => sparse.get(i) ?? (view ? binary.subarray(start + i * stride, start + i * stride + rowSize) : zero);
    return {
      accessor, rowSize, row,
      value: (i, c = 0) => {
        const value = row(i)[vertexReaders[accessor.componentType]](c * size);
        return accessor.normalized ? value / ((2 ** (size * 8)) - 1) : value;
      },
    };
  }

  function addAccessor(data, componentType, type, count, properties = {}) {
    const accessor = { ...properties, bufferView: addView(data), byteOffset: 0, componentType, type, count };
    return doc.accessors.push(accessor) - 1;
  }

  function gather(id, indices) {
    const data = table(id);
    return addAccessor(
      Buffer.concat(indices.map(data.row)), data.accessor.componentType,
      data.accessor.type, indices.length, { ...data.accessor, sparse: undefined },
    );
  }

  function inPlacePelvis(sampler) {
    const values = table(sampler.output);
    const time = table(sampler.input);
    const count = values.accessor.count;
    if (count < 2 || count !== time.accessor.count) return copyAccessor(sampler.output);
    const last = count - 1;
    const x = values.value(last, 0) - values.value(0, 0);
    const z = values.value(last, 2) - values.value(0, 2);
    const duration = time.value(last) - time.value(0);
    if (duration <= 0 || Math.hypot(x, z) < 0.30) return copyAccessor(sampler.output);
    const output = Buffer.alloc(count * 12);
    for (let i = 0; i < count; ++i) {
      const progress = (time.value(i) - time.value(0)) / duration;
      output.writeFloatLE(values.value(i, 0) - x * progress, i * 12);
      output.writeFloatLE(values.value(i, 1), i * 12 + 4);
      output.writeFloatLE(values.value(i, 2) - z * progress, i * 12 + 8);
    }
    return addAccessor(output, 5126, 'VEC3', count);
  }

  function influenceTables(attributes, vertexCount, jointCount) {
    const sets = [0, 1].filter((i) => attributes[`JOINTS_${i}`] != null).map((i) => [
      table(attributes[`JOINTS_${i}`]), table(attributes[`WEIGHTS_${i}`]),
    ]);
    if (!sets.length) throw new Error('Skinned primitive has no weights');
    return Array.from({ length: vertexCount }, (_, index) => {
      const weights = new Map();
      for (const [joints, amounts] of sets) {
        for (let c = 0; c < 4; ++c) {
          const weight = amounts.value(index, c);
          if (!Number.isFinite(weight) || weight < 0) throw new Error('Invalid skin weight');
          if (weight === 0) continue;
          const joint = joints.value(index, c);
          if (joint >= jointCount) throw new Error('Skin weight references an invalid joint');
          weights.set(joint, (weights.get(joint) ?? 0) + weight);
        }
      }
      const ranked = [...weights].sort((a, b) => b[1] - a[1]);
      const retained = ranked.slice(0, 4);
      const total = retained.reduce((sum, [, w]) => sum + w, 0);
      if (total === 0) throw new Error('Vertex has no positive skin weights');
      lostWeight += ranked.slice(4).reduce((sum, [, w]) => sum + w, 0);
      weightedVertices++;
      return retained.map(([joint, weight]) => [joint, weight / total]);
    });
  }

  function batches(primitive, influence) {
    if ((primitive.mode ?? 4) !== 4) throw new Error('Expected triangle lists');
    const indices = primitive.indices == null ? null : table(primitive.indices);
    const count = indices?.accessor.count ?? influence.length;
    if (count % 3 !== 0) throw new Error('Incomplete triangle');
    const output = [];
    let palette = new Set();
    let triangles = [];
    for (let n = 0; n < count; n += 3) {
      const triangle = [0, 1, 2].map((c) => indices?.value(n + c) ?? n + c);
      const joints = new Set(triangle.flatMap((vertex) => influence[vertex].map(([joint]) => joint)));
      const additions = [...joints].filter((joint) => !palette.has(joint)).length;
      if (palette.size + additions > maxJoints) {
        output.push({ palette: [...palette], triangles });
        palette = new Set();
        triangles = [];
      }
      for (const joint of joints) palette.add(joint);
      triangles.push(...triangle);
    }
    if (triangles.length) output.push({ palette: [...palette], triangles });
    return output;
  }

  function appendPart(parent, primitive, skin, influence, { palette, triangles }) {
    const jointSlots = new Map(palette.map((joint, i) => [joint, i]));
    const vertices = [...new Set(triangles)];
    const vertexSlots = new Map(vertices.map((vertex, i) => [vertex, i]));
    const attrs = Object.fromEntries(Object.entries(primitive.attributes)
      .filter(([name]) => !/^(?:JOINTS|WEIGHTS)_/.test(name))
      .map(([name, id]) => [name, gather(id, vertices)]));
    const jointData = Buffer.alloc(vertices.length * 8);
    const weightData = Buffer.alloc(vertices.length * 16);
    for (const [i, vertex] of vertices.entries()) {
      for (const [c, [joint, weight]] of influence[vertex].entries()) {
        jointData.writeUInt16LE(jointSlots.get(joint), i * 8 + c * 2);
        weightData.writeFloatLE(weight, i * 16 + c * 4);
      }
    }
    attrs.JOINTS_0 = addAccessor(jointData, 5123, 'VEC4', vertices.length);
    attrs.WEIGHTS_0 = addAccessor(weightData, 5126, 'VEC4', vertices.length);

    const indexType = vertices.length <= 65_536 ? 5123 : 5125;
    const indexSize = sizes[indexType];
    const indexData = Buffer.alloc(triangles.length * indexSize);
    triangles.forEach((v, i) => indexData[vertexWriters[indexType]](vertexSlots.get(v), i * indexSize));
    const part = {
      ...primitive, attributes: attrs,
      indices: addAccessor(indexData, indexType, 'SCALAR', triangles.length),
    };
    if (part.targets) part.targets = part.targets.map((target) => Object.fromEntries(
      Object.entries(target).map(([name, id]) => [name, gather(id, vertices)]),
    ));
    const paletteSkin = { ...skin, joints: palette.map((joint) => skin.joints[joint]) };
    if (skin.inverseBindMatrices != null) paletteSkin.inverseBindMatrices = gather(skin.inverseBindMatrices, palette);
    maxPalette = Math.max(maxPalette, palette.length);
    const mesh = doc.meshes.push({ name: originalMeshes[parent.mesh].name, primitives: [part] }) - 1;
    const skinId = doc.skins.push(paletteSkin) - 1;
    const child = doc.nodes.push({ mesh, skin: skinId, weights: parent.weights }) - 1;
    (parent.children ??= []).push(child);
  }

  for (const node of originalNodes) {
    if (node.mesh == null) continue;
    if (!visibleMeshes[node.mesh]) {
      delete node.mesh;
      delete node.skin;
      delete node.weights;
      continue;
    }
    const inputMesh = originalMeshes[node.mesh];
    if (node.skin == null) {
      if (!staticMeshes.has(node.mesh)) {
        const primitives = inputMesh.primitives.map((primitive) => ({
          ...primitive,
          attributes: Object.fromEntries(Object.entries(primitive.attributes)
            .map(([name, id]) => [name, copyAccessor(id)])),
          indices: primitive.indices == null ? undefined : copyAccessor(primitive.indices),
          targets: primitive.targets?.map((target) => Object.fromEntries(
            Object.entries(target).map(([name, id]) => [name, copyAccessor(id)]),
          )),
        }));
        staticMeshes.set(node.mesh, doc.meshes.push({ ...inputMesh, primitives }) - 1);
      }
      node.mesh = staticMeshes.get(node.mesh);
      continue;
    }
    const skin = originalSkins[node.skin];
    for (const primitive of inputMesh.primitives) {
      if (/border_jitter|^viscous_outline$/i.test(doc.materials[primitive.material]?.name)) continue;
      const vertexCount = originalAccessors[primitive.attributes.POSITION].count;
      const influence = influenceTables(primitive.attributes, vertexCount, skin.joints.length);
      for (const batch of batches(primitive, influence)) appendPart(node, primitive, skin, influence, batch);
    }
    delete node.mesh;
    delete node.skin;
    delete node.weights;
  }

  const originalClips = doc.animations ?? [];
  const used = new Set();
  doc.animations = Object.entries(clipNames).flatMap(([state, choices]) => {
    const clip = choices.map((name) => originalClips.find((clip) => clip.name.split('/').at(-1) === name))
      .find(Boolean);
    if (!clip) return [];
    used.add(state);
    const channels = [];
    const samplers = [];
    for (const c of clip.channels) {
      if (c.target.path === 'weights') continue;
      const s = clip.samplers[c.sampler];
      const target = doc.nodes[c.target.node];
      if (target.name?.startsWith('$cloth')) continue;
      if (originalNodes[0].name === 'priest' && /^skirt/i.test(target.name)) continue;
      // The replay owns world translation. Keep the root's basis rotation from the
      // clip because external Source clips express the pelvis in that local basis.
      const root = target.name?.toLowerCase() === 'root_motion';
      if (root && c.target.path === 'translation') continue;
      const parent = nodeParents.get(c.target.node);
      const embeddedTrajectory = c.target.path === 'translation' && target.name === 'pelvis'
        && doc.scenes[0].nodes.includes(parent);
      const sampler = samplers.push({
        ...s, input: copyAccessor(s.input),
        output: embeddedTrajectory ? inPlacePelvis(s) : copyAccessor(s.output),
      }) - 1;
      channels.push({ ...c, sampler });
    }
    return [{ name: state, channels, samplers }];
  });
  const detail = new Set((doc.materials ?? []).flatMap((material) => [
    material.pbrMetallicRoughness?.baseColorTexture,
    material.emissiveTexture,
  ]).filter(Boolean).map(({ index }) => doc.textures[index].source));
  for (const [index, img] of (doc.images ?? []).entries()) {
    if (img.bufferView != null) img.bufferView = copyView(img.bufferView);
    if (img.uri) {
      const size = detail.has(index) ? 768 : 384;
      const png = await sharp(join(source, decodeURIComponent(img.uri)))
        .resize({ width: size, height: size, fit: 'inside', withoutEnlargement: true })
        .png({ compressionLevel: 5 })
        .toBuffer();
      img.bufferView = addView(png);
      img.mimeType = 'image/png';
      delete img.uri;
    }
  }
  doc.buffers = [{ byteLength: length }];
  const gltf = Buffer.from(JSON.stringify(doc));
  const jsonPadding = Buffer.alloc((4 - gltf.length % 4) % 4, 0x20);
  const binaryPadding = alignment.subarray(0, (4 - length % 4) % 4);
  const header = Buffer.alloc(20);
  header.write('glTF');
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(28 + gltf.length + jsonPadding.length + length + binaryPadding.length, 8);
  header.writeUInt32LE(gltf.length + jsonPadding.length, 12);
  header.write('JSON', 16);
  const binHeader = Buffer.alloc(8);
  binHeader.writeUInt32LE(length + binaryPadding.length);
  binHeader.write('BIN\0', 4);
  return {
    output: Buffer.concat([header, gltf, jsonPadding, binHeader, ...buffers, binaryPadding]),
    stats: {
      maxPalette, partitions: doc.skins.length, clothJoints,
      hiddenMeshes: visibleMeshes.filter((visible) => !visible).length,
      meanDiscardedWeight: lostWeight / weightedVertices, clips: [...used],
    },
  };
}

const audit = {};
for (const name of (await readdir(source)).filter((name) =>
  /^\d+\.glb$/.test(name) && (!only.length || only.includes(name.replace(/\.glb$/, ''))))) {
  try {
    const [file, data] = await Promise.all([
      readFile(join(source, name)), readFile(join(metadata, name.replace(/\.glb$/, '.txt')), 'utf8'),
    ]);
    const { output, stats } = await prepare(file, data);
    await writeFile(join(destination, name), output);
    audit[name] = stats;
    console.log(name, stats.maxPalette, stats.partitions, stats.clips.join(','));
  } catch (error) {
    console.error(name, error.message);
    audit[name] = { error: error.message };
    process.exitCode = 1;
  }
}
const auditPath = join(destination, 'audit.json');
const previous = only.length ? await readFile(auditPath, 'utf8').then(JSON.parse, () => ({})) : {};
await writeFile(auditPath, JSON.stringify({ ...previous, ...audit }, null, 2));
