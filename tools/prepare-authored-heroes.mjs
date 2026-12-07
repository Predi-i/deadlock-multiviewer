import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { attachHeroSockets } from './hero-attachments.mjs';
import { readActionLayers } from './hero-action-layers.mjs';
import { prepareHeroPoseBasis } from './hero-pose-basis.mjs';

const args = process.argv.slice(2);
let lodDir = null;
let stancesPath = null;
let graphDumps = null;
let lodOnly = false;
const positional = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--lod' && args[i + 1]) lodDir = args[++i];
  else if (args[i] === '--stances' && args[i + 1]) stancesPath = args[++i];
  else if (args[i] === '--graph-dumps' && args[i + 1]) graphDumps = args[++i];
  else if (args[i] === '--lod-only') lodOnly = true;
  else positional.push(args[i]);
}
const [source, destination, dependencies, metadata, ...only] = positional;
if (!source || !destination || !dependencies || !metadata) {
  throw new Error('Usage: node tools/prepare-authored-heroes.mjs <VRF GLB folder> <output folder> <npm folder with gl-matrix, sharp, meshoptimizer> <VRF model DATA dumps> [hero ids...] [--lod <lod folder>] [--stances <json path>] [--graph-dumps <folder>]');
}
const require = createRequire(join(resolve(dependencies), 'package.json'));
const { mat4, quat, vec3 } = require('gl-matrix');
const sharp = require('sharp');
const { MeshoptSimplifier } = await import(pathToFileURL(require.resolve('meshoptimizer/simplifier')));
const heroActions = JSON.parse(await readFile(new URL('./hero-action-clips.json', import.meta.url), 'utf8'));
const actionLayer = graphDumps ? await readActionLayers(graphDumps) : () => null;
const isWeaponPoseBone = (name = '') =>
  /^(?:spine(?:_[0-9]+|[0-9]+)?|clavicle_[lr]|arm_(?:upper|lower)_[lr]|hand_[lr]|neck(?:_[0-9]+|[0-9]+)?|head)$/i.test(name);
await MeshoptSimplifier.ready;
await mkdir(destination, { recursive: true });
if (lodDir) await mkdir(lodDir, { recursive: true });

const widths = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 };
const sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
const vertexReaders = {
  5121: 'readUInt8', 5123: 'readUInt16LE', 5125: 'readUInt32LE', 5126: 'readFloatLE',
};
const vertexWriters = { 5123: 'writeUInt16LE', 5125: 'writeUInt32LE', 5126: 'writeFloatLE' };
const maxJoints = 256;

const clipNames = {
  idle: ['primary_stand_idle', 'weapon_stand_idle', 'item_stand_idle', 'primary_idle', 'stand_idle', 'hideout_stand_idle'],
  forward: ['primary_run_n', 'weapon_run_n', 'item_run_n', 'run_n', 'out_of_combat_run_n', 'primary_run_center', 'weapon_run_center', 'item_run_center'],
  back: ['primary_run_s', 'weapon_run_s', 'item_run_s', 'run_s', 'out_of_combat_run_s'],
  left: ['primary_run_w', 'weapon_run_w', 'item_run_w', 'run_w', 'out_of_combat_run_w'],
  right: ['primary_run_e', 'weapon_run_e', 'item_run_e', 'run_e', 'out_of_combat_run_e'],
  crouch_idle: ['weapon_crouch_idle', 'primary_crouch_idle', 'item_crouch_idle', 'crouch_idle'],
  crouch_forward: ['weapon_crouch_run_n', 'item_crouch_run_n', 'weapon_crouch_run_cartoony_n', 'primary_crouch_walk_n', 'weapon_crouch_run_center'],
  crouch_back: ['weapon_crouch_run_s', 'item_crouch_run_s', 'weapon_crouch_run_cartoony_s', 'primary_crouch_walk_s'],
  crouch_left: ['weapon_crouch_run_w', 'item_crouch_run_w', 'weapon_crouch_run_cartoony_w', 'primary_crouch_walk_w'],
  crouch_right: ['weapon_crouch_run_e', 'item_crouch_run_e', 'weapon_crouch_run_cartoony_e', 'primary_crouch_walk_e'],
  zipline: ['zipline_attached_loop', 'zipline_latched_loop', 'zipline_crossbow_attached_loop',
    'zipline_ride', 'zipline_loop', 'zipline_attached_start'],
  zipline_boosted: ['zipline_attached_boosted_loop', 'zipline_boosted_loop'],
  slide: ['slide_loop', 'slide_forward', 'slide_start', 'slide_intro', 'slide_getup'],
  wall_forward: ['wall_attach_forward', 'wallattach_forward'],
  wall_left: ['wall_attach_left', 'wallattach_left'],
  wall_right: ['wall_attach_right', 'wallattach_right'],
  dash_ground: ['dash_ground', 'ground_dash'],
  dash_air_forward: ['dash_air_forward', 'air_dash_forward', 'primary_airdash_n', 'primary_airdash'],
  dash_air_back: ['dash_air_back', 'dash_air_backward', 'air_dash_back', 'primary_airdash_s', 'primary_airdash_bkward'],
  dash_air_left: ['dash_air_left', 'air_dash_left', 'primary_airdash_w', 'primary_airdash_left'],
  dash_air_right: ['dash_air_right', 'air_dash_right', 'primary_airdash_e', 'primary_airdash_right'],
  air: ['in_air_loop_apex', 'jump_apex_loop', 'jump_in_air_loop', 'in_air_loop', 'in_air_loop_down', 'jump_downwards_loop', 'jump_air', 'jump_ground'],
  melee: ['melee_dash', 'melee_quick_1', 'melee_start', 'melee_in_air_dash'],
  cast: ['cast_loop', 'cast_start', 'generic_cast_loop', 'generic_cast_start', 'cast_channeling_loop', 'generic_cast_channeling_loop', 'cast_end'],
  ult: [
    'ability_ult_loop', 'ability_ult_start', 'ability_ult_intro', 'ability_ult_level_flight', 'ability_ult_fly_up_loop', 'ability_ult_fly_towards_ground_loop',
    'ability_heavybarrage_fire', 'ability_heavybarrage_idle',
    'ability_ult_throw', 'ability_ult_windup', 'airdrop_pitch_center', 'stone_form_cast', 'ability_bearer_idle',
    'ability_superslash_ult_dash', 'ability_superslash_ult_start', 'ability_pigeon_assault_channeling_loop',
    'ability_last_stand_casting_loop', 'ability_last_stand_idle', 'ability_vacuum_alt_loop', 'ability_vacuum_alt_start',
    'ability_bullet_flurry', 'ability_bullet_flurry_intro', 'ability_goo_ball_intro',
    'lasso_cast', 'lasso_idle', 'ability_paradoxical_swap_cast',
    'ability_guided_arrow_missile_channel',
  ],
  stun: ['knockdown_large_loop', 'knockdown_large_loop_on_ground', 'knockdown_medium_loop', 'sleep_idle', 'sleep_stand_idle'],
  death: ['death_01', 'death_static_1', 'death_generic', 'death_in_air', 'death_running_2', 'death_idle_01',
    'knockdown_large_intro', 'knockdown_large_start', 'knockdown_large', 'knockdown_large_loop', 'knockdown_large_loop_on_ground'],
};

const readyClips = {
  sprint: ['primary_sprint_n', 'weapon_sprint_n', 'out_of_combat_run_n', 'sprint_n'],
  jump: ['jump_ground', 'primary_jump', 'jump_start'],
  rise: ['in_air_loop_up', 'jump_upwards_loop', 'in_air_loop_apex'],
  fall: ['in_air_loop_down', 'jump_downwards_loop', 'in_air_loop_apex'],
  land: ['land_from_jump', 'land_light', 'land_n', 'land'],
  reload_idle: ['reload_idle', 'reload_stand_idle', 'primary_stand_reload'],
  reload_run: ['reload_run', 'primary_run_reload'],
  reload_crouch: ['reload_crouch_idle', 'primary_crouch_reload'],
  reload_air: ['reload_in_air', 'reload_air'],
};

const additiveClips = {
  shoot_idle: ['shoot_idle', 'idle_shoot', 'shoot_idle_r', 'shoot_idle_l', 'shoot_idle_additive'],
  shoot_run: ['shoot_run', 'shoot_run_r', 'shoot_run_l', 'shoot_run_additive'],
  shoot_crouch: ['shoot_crouch_idle', 'shoot_crouch'],
  shoot_air: ['shoot_in_air', 'shoot_air'],
  aim_idle: ['aim_weapon_idle', 'aim_idle'],
  aim_idle_up: ['aim_weapon_idle_up', 'aim_idle_up'],
  aim_idle_down: ['aim_weapon_idle_down', 'aim_idle_down'],
  aim_run: ['aim_weapon_run', 'aim_run'],
  aim_run_up: ['aim_weapon_run_up', 'aim_run_up'],
  aim_run_down: ['aim_weapon_run_down', 'aim_run_down'],
  aim_crouch: ['aim_weapon_crouch', 'aim_weapon_crouch_idle', 'aim_crouch'],
  aim_crouch_up: ['aim_weapon_crouch_up', 'aim_weapon_crouch_idle_up', 'aim_crouch_up'],
  aim_crouch_down: ['aim_weapon_crouch_down', 'aim_weapon_crouch_idle_down', 'aim_crouch_down'],
};

const diagonalClips = Object.fromEntries(['ne', 'nw', 'se', 'sw'].flatMap((direction) => [
  [`run_${direction}`, ['primary_run', 'weapon_run', 'item_run', 'run', 'out_of_combat_run'].map((name) => `${name}_${direction}`)],
  [`crouch_${direction}`, ['weapon_crouch_run', 'item_crouch_run', 'primary_crouch_walk', 'weapon_crouch_run_cartoony'].map((name) => `${name}_${direction}`)],
]));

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

async function prepare(file, data, { lod = false, actions = {} } = {}) {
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
  let totalTriangles = 0;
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

  function inPlaceOffset(sampler, basisRotation, state) {
    const values = table(sampler.output);
    const time = table(sampler.input);
    const count = values.accessor.count;
    if (count < 2 || count !== time.accessor.count) return null;
    const toWorld = (i) => {
      const v = vec3.fromValues(values.value(i, 0), values.value(i, 1), values.value(i, 2));
      if (basisRotation) vec3.transformQuat(v, v, basisRotation);
      return v;
    };
    const w0 = toWorld(0);
    const wLast = toWorld(count - 1);
    const dx = wLast[0] - w0[0];
    const dz = wLast[2] - w0[2];
    const duration = time.value(count - 1) - time.value(0);
    const action = state === 'death' || state === 'melee';
    const removeTravel = duration > 0 && Math.hypot(dx, dz) >= 0.30
      && (action || Math.hypot(w0[0], w0[2]) <= 0.25);
    const moving = /^(forward|back|left|right|crouch_(forward|back|left|right|[ns][ew])|run_|sprint|zipline|wall_|dash_|air)/.test(state);
    if (!removeTravel && !moving) return null;
    const output = Buffer.alloc(count * 12);
    for (let i = 0; i < count; ++i) {
      const w = toWorld(i);
      const sourceX = w[0];
      const sourceZ = w[2];
      if (removeTravel) {
        const progress = (time.value(i) - time.value(0)) / duration;
        w[0] -= dx * progress;
        w[2] -= dz * progress;
      }
      if (moving) {
        // Match telemetry owns travel, including on boosted zipline clips that keep it on the hips.
        // Preserve the stride and stance offsets within the actor's footprint.
        const horizontal = Math.hypot(w[0], w[2]);
        const limit = state.startsWith('zipline') ? 0.45 : 0.60;
        if (horizontal > limit) {
          w[0] *= limit / horizontal;
          w[2] *= limit / horizontal;
        }
      }
      output.writeFloatLE(w[0] - sourceX, i * 12);
      output.writeFloatLE(w[2] - sourceZ, i * 12 + 8);
    }
    return { input: copyAccessor(sampler.input), output: addAccessor(output, 5126, 'VEC3', count) };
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

  function simplifyIndices(primitive, vertexCount, scale = 1) {
    const rawIndices = primitive.indices == null
      ? Uint32Array.from({ length: vertexCount }, (_, i) => i)
      : (() => {
          const idxTable = table(primitive.indices);
          const out = new Uint32Array(idxTable.accessor.count);
          for (let i = 0; i < out.length; i++) out[i] = idxTable.value(i);
          return out;
        })();
    if (!lod || scale >= 1) return rawIndices;
    const srcTris = rawIndices.length / 3;
    const targetTris = Math.max(Math.min(srcTris, 500), Math.floor(srcTris * scale));
    const targetCount = targetTris * 3;
    if (targetCount >= rawIndices.length) return rawIndices;
    const posTable = table(primitive.attributes.POSITION);
    const pos = new Float32Array(vertexCount * 3);
    for (let i = 0; i < vertexCount; i++) {
      pos[i * 3] = posTable.value(i, 0);
      pos[i * 3 + 1] = posTable.value(i, 1);
      pos[i * 3 + 2] = posTable.value(i, 2);
    }
    let [simplified] = MeshoptSimplifier.simplify(rawIndices, pos, 3, targetCount, 0.025, ['LockBorder']);
    if (simplified.length > targetCount * 1.35) {
      [simplified] = MeshoptSimplifier.simplify(rawIndices, pos, 3, targetCount, 0.05, ['LockBorder']);
    }
    return simplified;
  }

  function batches(primitive, influence, overrideIndices = null) {
    if ((primitive.mode ?? 4) !== 4) throw new Error('Expected triangle lists');
    const indices = overrideIndices ? null : (primitive.indices == null ? null : table(primitive.indices));
    const count = overrideIndices ? overrideIndices.length : (indices?.accessor.count ?? influence.length);
    if (count % 3 !== 0) throw new Error('Incomplete triangle');
    const output = [];
    let palette = new Set();
    let triangles = [];
    for (let n = 0; n < count; n += 3) {
      const triangle = [0, 1, 2].map((c) => overrideIndices ? overrideIndices[n + c] : (indices?.value(n + c) ?? n + c));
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
      .filter(([name]) => !/^(?:JOINTS|WEIGHTS)_/.test(name) && (!lod || /^(?:POSITION|NORMAL|TEXCOORD_0|COLOR_0)$/.test(name)))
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
    if (lod) delete part.targets;
    else if (part.targets) part.targets = part.targets.map((target) => Object.fromEntries(
      Object.entries(target).map(([name, id]) => [name, gather(id, vertices)]),
    ));
    totalTriangles += triangles.length / 3;
    const paletteSkin = { ...skin, joints: palette.map((joint) => skin.joints[joint]) };
    if (skin.inverseBindMatrices != null) paletteSkin.inverseBindMatrices = gather(skin.inverseBindMatrices, palette);
    maxPalette = Math.max(maxPalette, palette.length);
    const mesh = doc.meshes.push({ name: originalMeshes[parent.mesh].name, primitives: [part] }) - 1;
    const skinId = doc.skins.push(paletteSkin) - 1;
    const child = doc.nodes.push({ mesh, skin: skinId, weights: lod ? undefined : parent.weights }) - 1;
    (parent.children ??= []).push(child);
  }

  let heroSrcTris = 0;
  if (lod) {
    for (const node of originalNodes) {
      if (node.mesh == null || !visibleMeshes[node.mesh] || node.skin == null) continue;
      for (const primitive of originalMeshes[node.mesh].primitives) {
        if (/border_jitter|^viscous_outline$/i.test(doc.materials[primitive.material]?.name)) continue;
        const idxCount = primitive.indices == null
          ? originalAccessors[primitive.attributes.POSITION].count
          : originalAccessors[primitive.indices].count;
        heroSrcTris += idxCount / 3;
      }
    }
  }
  const heroLodScale = lod && heroSrcTris > 14000 ? 14000 / heroSrcTris : 1;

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
            .filter(([name]) => !lod || /^(?:POSITION|NORMAL|TEXCOORD_0|COLOR_0)$/.test(name))
            .map(([name, id]) => [name, copyAccessor(id)])),
          indices: primitive.indices == null ? undefined : copyAccessor(primitive.indices),
          targets: lod ? undefined : primitive.targets?.map((target) => Object.fromEntries(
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
      const overrideIndices = lod ? simplifyIndices(primitive, vertexCount, heroLodScale) : null;
      for (const batch of batches(primitive, influence, overrideIndices)) {
        appendPart(node, primitive, skin, influence, batch);
      }
    }
    delete node.mesh;
    delete node.skin;
    delete node.weights;
  }

  const originalClips = doc.animations ?? [];
  const used = new Set();
  const stance = {};
  const actionSources = new Map();
  function samplePose(clip, progress) {
    const pose = originalNodes.map((n) => ({
      t: n.translation ? [...n.translation] : [0, 0, 0],
      r: n.rotation ? [...n.rotation] : [0, 0, 0, 1],
      s: n.scale ? [...n.scale] : [1, 1, 1],
    }));
    for (const c of clip.channels) {
      if (c.target.path === 'weights') continue;
      const target = originalNodes[c.target.node];
      if (target?.name?.toLowerCase() === 'root_motion' && c.target.path === 'translation') continue;
      const s = clip.samplers[c.sampler];
      const val = table(s.output);
      const time = table(s.input);
      const at = progress * time.value(time.accessor.count - 1, 0);
      let end = 0;
      while (end + 1 < time.accessor.count && time.value(end, 0) < at) end++;
      const start = Math.max(0, end - 1);
      const span = time.value(end, 0) - time.value(start, 0);
      const blend = span > 0 ? (at - time.value(start, 0)) / span : 0;
      const w = widths[val.accessor.type];
      const first = Array.from({ length: w }, (_, k) => val.value(start, k));
      const last = Array.from({ length: w }, (_, k) => val.value(end, k));
      const row = c.target.path === 'rotation'
        ? quat.slerp(quat.create(), first, last, blend)
        : first.map((value, k) => value + (last[k] - value) * blend);
      if (c.target.path === 'translation') pose[c.target.node].t = row;
      else if (c.target.path === 'rotation') pose[c.target.node].r = row;
      else if (c.target.path === 'scale') pose[c.target.node].s = row;
    }
    const world = new Map();
    const getW = (id) => {
      if (world.has(id)) return world.get(id);
      const node = originalNodes[id];
      const local = node.matrix
        ? mat4.clone(node.matrix)
        : mat4.fromRotationTranslationScale(mat4.create(), pose[id].r, pose[id].t, pose[id].s);
      const par = nodeParents.get(id);
      const res = par == null ? local : mat4.mul(mat4.create(), getW(par), local);
      world.set(id, res);
      return res;
    };
    return getW;
  }
  function computeStanceYaw(clip) {
    const getW = samplePose(clip, 0);
    const leftId = originalNodes.findIndex((n) => /^clavicle_L$/i.test(n.name))
      >= 0 ? originalNodes.findIndex((n) => /^clavicle_L$/i.test(n.name))
      : originalNodes.findIndex((n) => /^arm_upper_L$/i.test(n.name));
    const rightId = originalNodes.findIndex((n) => /^clavicle_R$/i.test(n.name))
      >= 0 ? originalNodes.findIndex((n) => /^clavicle_R$/i.test(n.name))
      : originalNodes.findIndex((n) => /^arm_upper_R$/i.test(n.name));
    if (leftId < 0 || rightId < 0) return 0;
    const pL = mat4.getTranslation(vec3.create(), getW(leftId));
    const pR = mat4.getTranslation(vec3.create(), getW(rightId));
    const lx = pL[0] - pR[0], lz = pL[2] - pR[2];
    const fx = -lz, fz = lx;
    return Number((Math.atan2(fx, fz) * 180 / Math.PI).toFixed(2));
  }

  const head = originalNodes.findIndex((node) => /^head$/i.test(node.name));
  const pelvis = originalNodes.findIndex((node) => /^pelvis$/i.test(node.name));
  const knees = originalNodes.flatMap((node, id) => /^leg_lower_[LR]$/i.test(node.name) ? [id] : []);
  function endsOnGround(clip) {
    if (head < 0 || pelvis < 0) return false;
    const start = samplePose(clip, 0);
    const end = samplePose(clip, 1);
    const height = start(head)[13];
    return height > 0.1 && end(pelvis)[13] <= height * 0.32
      && start(pelvis)[13] - end(pelvis)[13] >= height * 0.14
      && Math.max(...[head, ...knees].map((joint) => end(joint)[13])) <= height * 0.46;
  }

  const clipsByName = new Map();
  for (const clip of originalClips) {
    const name = clip.name.split('/').at(-1).toLowerCase();
    if (!clipsByName.has(name)) clipsByName.set(name, []);
    clipsByName.get(name).push(clip);
  }
  const prefix = originalNodes[0].name.toLowerCase();
  // Apply travel correction above the entire rig so separately animated props follow the body.
  const sceneRoots = doc.scenes[0].nodes;
  const actorRoot = doc.nodes.push({ name: 'DirectorPoseRoot', children: sceneRoots }) - 1;
  doc.scenes[0].nodes = [actorRoot];
  const zeroOffset = {
    input: addAccessor(Buffer.alloc(4), 5126, 'SCALAR', 1, { min: [0], max: [0] }),
    output: addAccessor(Buffer.alloc(12), 5126, 'VEC3', 1),
  };
  const roles = [
    ...Object.entries(clipNames),
    ...Object.entries(readyClips),
    ...Object.entries(diagonalClips),
    ...Object.entries(additiveClips).map(([name, choices]) => [`add/${name}`, choices]),
    ...Object.entries(actions).flatMap(([slot, { ability, ...phases }]) =>
      Object.entries(phases).map(([phase, choices]) => [`action/${slot}/${ability}/${phase}`, choices])),
  ];
  doc.animations = roles.flatMap(([state, choices]) => {
    const additive = state.startsWith('add/');
    const preferGraphClip = state.includes('/') || /^(?:idle$|forward$|back$|left$|right$|crouch_|run_|sprint$|reload_)/.test(state);
    const candidates = choices.flatMap((name) => {
      const matches = [...(clipsByName.get(name) ?? []), ...(clipsByName.get(`${prefix}_${name}`) ?? [])]
        .filter((clip) => Boolean(clip.extras?.additive) === additive && !clip.extras?.additive_composed);
      if (preferGraphClip) matches.sort((a, b) => Number(b.name.includes('/')) - Number(a.name.includes('/')));
      return matches;
    });
    if (preferGraphClip) candidates.sort((a, b) => Number(b.name.includes('/')) - Number(a.name.includes('/')));
    const clip = state === 'death' ? candidates.find(endsOnGround) ?? candidates[0] : candidates[0];
    if (!clip) return [];
    used.add(state);
    if (state.startsWith('action/')) {
      const recipe = actionLayer(clip.name);
      if (recipe?.weights || (recipe && recipe.pace !== 1)) actionSources.set(state, recipe);
    }
    if (state === 'idle' || state === 'forward') {
      stance[state] = computeStanceYaw(clip);
    }
    let rootBasis = null;
    for (const c of clip.channels) {
      if (c.target.path === 'rotation' && doc.nodes[c.target.node]?.name?.toLowerCase() === 'root_motion') {
        const s = clip.samplers[c.sampler];
        const v = table(s.output);
        if (v.accessor.count > 0) {
          rootBasis = quat.fromValues(v.value(0, 0), v.value(0, 1), v.value(0, 2), v.value(0, 3));
        }
        break;
      }
    }
    const channels = [];
    const samplers = [];
    let actorOffset = null;
    for (const c of clip.channels) {
      if (c.target.path === 'weights') continue;
      const s = clip.samplers[c.sampler];
      const target = doc.nodes[c.target.node];
      if (target.name?.startsWith('$cloth')) continue;
      if (originalNodes[0].name === 'priest' && /^skirt/i.test(target.name)) continue;
      // The replay owns world translation. Keep the root's basis rotation from the
      // clip because external Source clips express the pelvis in that local basis.
      const root = target.name?.toLowerCase() === 'root_motion';
      // These controls require the game's pose graph and IK. In VRF 21.2 some
      // root-space delta tracks also contain a full basis change and bind offset.
      // Layer only local rotations on the deforming upper-body chain we can evaluate.
      if (additive && (c.target.path !== 'rotation' || !isWeaponPoseBone(target.name))) continue;
      if (root && c.target.path === 'translation') continue;
      const parent = nodeParents.get(c.target.node);
      const underRootMotion = parent != null && doc.nodes[parent]?.name?.toLowerCase() === 'root_motion';
      const isPelvis = c.target.path === 'translation' && target.name === 'pelvis'
        && (sceneRoots.includes(parent) || underRootMotion);
      if (isPelvis && !additive) actorOffset = inPlaceOffset(s, underRootMotion ? rootBasis : null, state);
      const sampler = samplers.push({
        ...s, input: copyAccessor(s.input),
        output: copyAccessor(s.output),
      }) - 1;
      channels.push({ ...c, sampler });
    }
    if (!channels.length) return [];
    if (!additive) {
      const sampler = samplers.push(actorOffset ?? zeroOffset) - 1;
      channels.push({ sampler, target: { node: actorRoot, path: 'translation' } });
    }
    return [{ name: state, channels, samplers }];
  });
  if (lod) {
    for (const material of doc.materials ?? []) {
      delete material.normalTexture;
      delete material.occlusionTexture;
      if (material.pbrMetallicRoughness) {
        delete material.pbrMetallicRoughness.metallicRoughnessTexture;
        material.pbrMetallicRoughness.metallicFactor = 0;
        material.pbrMetallicRoughness.roughnessFactor = 0.82;
      }
    }
  }
  const detail = new Set((doc.materials ?? []).flatMap((material) => [
    material.pbrMetallicRoughness?.baseColorTexture,
    material.emissiveTexture,
  ]).filter(Boolean).map(({ index }) => doc.textures[index].source));
  const usedImages = new Set((doc.materials ?? []).flatMap((material) => [
    material.pbrMetallicRoughness?.baseColorTexture,
    material.pbrMetallicRoughness?.metallicRoughnessTexture,
    material.normalTexture,
    material.occlusionTexture,
    material.emissiveTexture,
  ]).filter(Boolean).map(({ index }) => doc.textures[index].source));
  const tinyPng = lod
    ? await sharp({ create: { width: 4, height: 4, channels: 4, background: { r: 255, g: 255, b: 255, alpha: 1 } } }).png().toBuffer()
    : null;
  for (const [index, img] of (doc.images ?? []).entries()) {
    if (lod && !usedImages.has(index)) {
      img.bufferView = addView(tinyPng);
      img.mimeType = 'image/png';
      delete img.uri;
      continue;
    }
    const maxDim = lod ? (detail.has(index) ? 192 : 96) : (detail.has(index) ? 768 : 384);
    if (img.bufferView != null) {
      if (lod) {
        const view = originalViews[img.bufferView];
        const off = view.byteOffset ?? 0;
        const resized = await sharp(binary.subarray(off, off + view.byteLength))
          .resize({ width: maxDim, height: maxDim, fit: 'inside', withoutEnlargement: true })
          .png({ compressionLevel: 7 })
          .toBuffer();
        img.bufferView = addView(resized);
      } else {
        img.bufferView = copyView(img.bufferView);
      }
    } else if (img.uri) {
      const png = await sharp(join(source, decodeURIComponent(img.uri)))
        .resize({ width: maxDim, height: maxDim, fit: 'inside', withoutEnlargement: true })
        .png({ compressionLevel: lod ? 7 : 5 })
        .toBuffer();
      img.bufferView = addView(png);
      img.mimeType = 'image/png';
      delete img.uri;
    }
  }
  attachHeroSockets(doc, data);
  const pose = prepareHeroPoseBasis(doc, Buffer.concat(buffers, length), { mat4, quat, vec3 });
  length = pose.binary.length;
  stance.stride = pose.stride;
  if (actionSources.size) {
    const parents = new Map(doc.nodes.flatMap((node, id) => (node.children ?? []).map((child) => [child, id])));
    const path = (node) => {
      const names = [];
      for (let id = node; id !== undefined; id = parents.get(id)) names.push(doc.nodes[id].name ?? `GltfNode${id}`);
      return names.reverse();
    };
    stance.actions = Object.fromEntries(doc.animations.flatMap((clip) => {
      const recipe = actionSources.get(clip.name);
      if (!recipe) return [];
      const weights = recipe.weights && [...new Set(clip.channels.map(({ target }) => target.node))].flatMap((node) => {
        const weight = recipe.weights.get(doc.nodes[node].name?.toLowerCase());
        return weight > 0 ? [[path(node), weight]] : [];
      });
      return [[clip.name, { speed: recipe.pace, ...(weights?.length ? { weights } : {}) }]];
    }));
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
    output: Buffer.concat([header, gltf, jsonPadding, binHeader, pose.binary, binaryPadding]),
    stats: {
      maxPalette, partitions: doc.skins.length, clothJoints,
      triangles: totalTriangles,
      hiddenMeshes: visibleMeshes.filter((visible) => !visible).length,
      meanDiscardedWeight: lostWeight / weightedVertices, clips: [...used],
      stance,
    },
  };
}

const audit = {};
const stances = {};
for (const name of (await readdir(source)).filter((name) =>
  /^\d+\.glb$/.test(name) && (!only.length || only.includes(name.replace(/\.glb$/, ''))))) {
  try {
    const heroId = name.replace(/\.glb$/, '');
    const [file, data] = await Promise.all([
      readFile(join(source, name)), readFile(join(metadata, name.replace(/\.glb$/, '.txt')), 'utf8'),
    ]);
    const { output, stats } = lodOnly
      ? { output: null, stats: { clips: [], stance: {} } }
      : await prepare(file, data, { lod: false, actions: heroActions[heroId] });
    if (!lodOnly) {
      await writeFile(join(destination, name), output);
      stances[heroId] = stats.stance;
    }
    if (lodDir) {
      const lodRes = await prepare(file, data, { lod: true, actions: heroActions[heroId] });
      await writeFile(join(lodDir, name), lodRes.output);
      stats.lodTriangles = lodRes.stats.triangles;
      if (lodOnly) stats.clips = lodRes.stats.clips;
    }
    audit[name] = stats;
    console.log(name, stats.triangles ?? 'lod-only', lodDir ? `-> ${stats.lodTriangles} lod` : '', stats.clips.length, 'clips');
  } catch (error) {
    console.error(name, error.message);
    audit[name] = { error: error.message };
    process.exitCode = 1;
  }
}
if (!lodOnly) {
  const auditPath = join(destination, 'audit.json');
  const previous = only.length ? await readFile(auditPath, 'utf8').then(JSON.parse, () => ({})) : {};
  await writeFile(auditPath, JSON.stringify({ ...previous, ...audit }, null, 2));
  if (stancesPath) {
    const prevStances = only.length ? await readFile(stancesPath, 'utf8').then(JSON.parse, () => ({})) : {};
    await writeFile(stancesPath, JSON.stringify({ ...prevStances, ...stances }, null, 2));
  }
}
