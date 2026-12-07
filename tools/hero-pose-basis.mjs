const IDENTITY = [0, 0, 0, 1];
const ZERO = [0, 0, 0];
const ONE = [1, 1, 1];
const SAMPLE_RATE = 60;
const STRIDE = /^(?:forward|back|left|right|sprint|run_[ns][ew]|crouch_(?:forward|back|left|right|[ns][ew]))$/;

export function prepareHeroPoseBasis(doc, binary, { mat4, quat, vec3 }) {
  const parents = new Map(doc.nodes.flatMap((node, id) => (node.children ?? []).map((child) => [child, id])));
  const roots = doc.nodes.flatMap((node, index) => node.name?.toLowerCase() === 'root_motion' ? [index] : []);
  const byName = new Map(doc.nodes.map((node, index) => [node.name?.toLowerCase(), index]));
  const pelvis = byName.get('pelvis');
  const poseRoot = byName.get('directorposeroot');
  const feet = ['l', 'r'].map((side) => byName.get(`ankle_${side}`) ?? byName.get(`foot_${side}`));
  const chunks = [binary];
  let length = binary.length;
  const data = new Map();
  const constants = new Map();

  function readAccessor(index) {
    if (data.has(index)) return data.get(index);
    const accessor = doc.accessors[index];
    const view = doc.bufferViews[accessor.bufferView];
    const width = { SCALAR: 1, VEC3: 3, VEC4: 4 }[accessor.type];
    const stride = view.byteStride ?? width * 4;
    const start = (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0);
    const rows = Array.from({ length: accessor.count }, (_, i) =>
      Array.from({ length: width }, (_, axis) => binary.readFloatLE(start + i * stride + axis * 4)));
    data.set(index, rows);
    return rows;
  }

  function store(rows, type) {
    const key = rows.length === 1 ? `${type}:${rows[0].join(',')}` : null;
    if (key !== null && constants.has(key)) return constants.get(key);
    const bytes = Buffer.alloc(rows.length * rows[0].length * 4);
    let offset = 0;
    for (const row of rows) for (const x of row) { bytes.writeFloatLE(x, offset); offset += 4; }
    const view = doc.bufferViews.push({ buffer: 0, byteOffset: length, byteLength: bytes.length }) - 1;
    length += bytes.length;
    chunks.push(bytes);
    const accessor = { bufferView: view, componentType: 5126, count: rows.length, type };
    if (type === 'SCALAR') { accessor.min = rows[0]; accessor.max = rows.at(-1); }
    const id = doc.accessors.push(accessor) - 1;
    data.set(id, rows);
    if (key !== null) constants.set(key, id);
    return id;
  }

  function animation(clip) {
    const tracks = new Map(clip.channels.map((channel) => [`${channel.target.node}/${channel.target.path}`, channel]));
    return {
      read(bone, path) {
        const channel = tracks.get(`${bone}/${path}`);
        if (!channel) return null;
        const sampler = clip.samplers[channel.sampler];
        return { times: readAccessor(sampler.input).map(([time]) => time), values: readAccessor(sampler.output), step: sampler.interpolation === 'STEP' };
      },
      write(bone, path, times, values) {
        const key = `${bone}/${path}`;
        const sampler = clip.samplers.push({
          input: store(times.map((time) => [time]), 'SCALAR'),
          output: store(values, path === 'rotation' ? 'VEC4' : 'VEC3'),
        }) - 1;
        const channel = tracks.get(key);
        if (channel) channel.sampler = sampler;
        else {
          const entry = { sampler, target: { node: bone, path } };
          tracks.set(key, entry);
          clip.channels.push(entry);
        }
      },
    };
  }

  function read(track, time, fallback, rotation = false) {
    if (!track) return fallback;
    const { times, values, step } = track;
    let lo = 0;
    let hi = times.length - 1;
    if (time <= times[lo]) return values[lo];
    if (time >= times[hi]) return values[hi];
    while (hi - lo > 1) {
      const mid = (hi + lo) >> 1;
      if (times[mid] <= time) lo = mid;
      else hi = mid;
    }
    if (step) return values[lo];
    const weight = (time - times[lo]) / (times[hi] - times[lo]);
    return rotation ? quat.slerp(quat.create(), values[lo], values[hi], weight)
      : values[lo].map((value, i) => value + (values[hi][i] - value) * weight);
  }

  function timesFor(duration, ...tracks) {
    const count = Math.max(1, Math.ceil(duration * SAMPLE_RATE));
    return [...new Set([
      ...Array.from({ length: count + 1 }, (_, i) => Math.fround(duration * i / count)),
      ...tracks.flatMap((track) => track?.times ?? []),
    ])].sort((a, b) => a - b);
  }

  function boneWorld(clip, indices) {
    const rest = new Map();
    function add(i) {
      if (rest.has(i)) return;
      const node = doc.nodes[i];
      rest.set(i, { node, t: clip.read(i, 'translation'), r: clip.read(i, 'rotation'), s: clip.read(i, 'scale') });
      const parent = parents.get(i);
      if (parent != null) add(parent);
    }
    indices.forEach(add);
    return (at) => {
      const world = new Map();
      function get(i) {
        if (world.has(i)) return world.get(i);
        const { node, t, r, s } = rest.get(i);
        const local = node.matrix ?? mat4.fromRotationTranslationScale(mat4.create(),
          read(r, at, node.rotation ?? IDENTITY, true), read(t, at, node.translation ?? ZERO), read(s, at, node.scale ?? ONE));
        const parent = parents.get(i);
        const matrix = parent == null ? local : mat4.mul(mat4.create(), get(parent), local);
        world.set(i, matrix);
        return matrix;
      }
      return indices.map((bone) => mat4.getTranslation(vec3.create(), get(bone)));
    };
  }

  function rebase(clip, duration) {
    for (const root of roots) {
      const track = clip.read(root, 'rotation');
      const bind = doc.nodes[root].rotation ?? IDENTITY;
      if (!track || track.values.every((q) => Math.abs(quat.dot(q, bind)) > 0.999999)) continue;
      const inverse = quat.invert(quat.create(), bind);
      const varying = track.values.some((q) => Math.abs(quat.dot(q, track.values[0])) < 0.999999);
      for (const bone of doc.nodes[root].children ?? []) {
        const node = doc.nodes[bone];
        for (const path of ['translation', 'rotation']) {
          const child = clip.read(bone, path);
          const rotation = path === 'rotation';
          const rest = node[path] ?? (rotation ? IDENTITY : ZERO);
          const times = varying ? timesFor(duration, track, child) : child?.times ?? [0];
          const values = times.map((time) => {
            const change = quat.mul(quat.create(), inverse, read(track, time, bind, true));
            const old = read(child, time, rest, rotation);
            return rotation ? quat.normalize(quat.create(), quat.mul(quat.create(), change, old))
              : vec3.transformQuat(vec3.create(), old, change);
          });
          clip.write(bone, path, times, values);
        }
      }
      clip.write(root, 'rotation', [0], [bind]);
    }
  }

  const lowerNodes = new Set(doc.nodes.flatMap((node, i) => /^(?:leg_|ankle_|foot_|toe_)/i.test(node.name ?? '') ? [i] : []));
  function upperBody(i) {
    for (let bone = i; bone !== undefined; bone = parents.get(bone)) {
      const name = doc.nodes[bone].name ?? '';
      if (lowerNodes.has(bone) || /IKTARGET|^\$cloth/i.test(name)) return false;
      if (/^(?:spine[_0-9]|clavicle_|neck|head$|weapon)/i.test(name)) return true;
    }
    return false;
  }

  const stride = {};
  const overlays = new Map();
  for (const source of doc.animations) {
    const clip = animation(source);
    if (source.name.startsWith('add/')) {
      overlays.set(source.name, { source, clip });
      continue;
    }
    const duration = Math.max(0, ...source.samplers.map((s) => readAccessor(s.input).at(-1)[0]));
    rebase(clip, duration);
    if (source.name.startsWith('reload_')) {
      source.name = `upper/${source.name}`;
      source.channels = source.channels.filter(({ target }) => upperBody(target.node));
    }
    if (!(duration > 0 && STRIDE.test(source.name))) continue;
    if (pelvis !== undefined && poseRoot !== undefined) {
      const world = boneWorld(clip, [pelvis]);
      const drift = vec3.sub(vec3.create(), world(duration)[0], world(0)[0]);
      drift[1] = 0;
      // The replay owns travel. Remove any remaining endpoint drift from loops.
      if (vec3.length(drift) > 0.01) {
        const offset = clip.read(poseRoot, 'translation');
        const times = timesFor(duration, offset);
        clip.write(poseRoot, 'translation', times, times.map((time) =>
          vec3.scaleAndAdd(vec3.create(), read(offset, time, ZERO), drift, -time / duration)));
      }
    }
    if (feet.every((foot) => foot !== undefined)) {
      const contacts = strideMetrics(boneWorld(clip, feet), duration);
      if (contacts) stride[source.name] = contacts;
    }
  }

  for (const [name, { source, clip }] of overlays) {
    if (!name.startsWith('add/aim_') || !/_(?:up|down)$/.test(name)) continue;
    const center = overlays.get(name.replace(/_(?:up|down)$/, ''))?.clip;
    if (!center) continue;
    for (const { target } of source.channels) {
      const track = clip.read(target.node, 'rotation');
      const neutral = read(center.read(target.node, 'rotation'), 0, IDENTITY, true);
      const inverse = quat.invert(quat.create(), neutral);
      clip.write(target.node, 'rotation', track.times, track.values.map((q) =>
        quat.normalize(quat.create(), quat.mul(quat.create(), inverse, q))));
    }
  }
  for (const [name, { source, clip }] of overlays) {
    if (name.startsWith('add/aim_') && !/_(?:up|down)$/.test(name)) {
      for (const { target } of source.channels) clip.write(target.node, 'rotation', [0], [IDENTITY]);
    }
    if (name.startsWith('add/shoot_')) {
      for (const { target } of source.channels) {
        const track = clip.read(target.node, 'rotation');
        const inverse = quat.invert(quat.create(), track.values.at(-1));
        clip.write(target.node, 'rotation', track.times, track.values.map((q) =>
          quat.normalize(quat.create(), quat.mul(quat.create(), inverse, q))));
      }
    }
  }

  doc.animations = doc.animations.filter((clip) => clip.channels.length > 0);
  for (const clip of doc.animations) {
    const used = [...new Set(clip.channels.map((channel) => channel.sampler))];
    const index = new Map(used.map((sampler, i) => [sampler, i]));
    clip.samplers = used.map((sampler) => clip.samplers[sampler]);
    for (const channel of clip.channels) channel.sampler = index.get(channel.sampler);
  }
  return { binary: Buffer.concat(chunks, length), stride };
}

function strideMetrics(pose, duration) {
  const samples = 48;
  const feet = Array.from({ length: samples + 1 }, (_, i) => pose(duration * i / samples));
  const speed = [];
  let phase = 0;
  for (const foot of [0, 1]) {
    const heights = feet.map((p) => p[foot][1]);
    const low = Math.min(...heights);
    const high = Math.max(...heights);
    if (high - low < 0.03) continue;
    const floor = low + (high - low) * 0.22;
    for (let i = 1; i <= samples; i++) {
      const a = feet[i - 1][foot];
      const b = feet[i][foot];
      if (foot === 0 && a[1] > floor && b[1] <= floor) phase = (i / samples) % 1;
      if (a[1] <= floor && b[1] <= floor) speed.push(Math.hypot(b[0] - a[0], b[2] - a[2]));
    }
  }
  if (speed.length < 4) return null;
  speed.sort((a, b) => a - b);
  // The GLB is in meters and the viewer draws one Source inch as 0.01 units.
  const distance = speed[Math.floor(speed.length / 2)] * samples * (0.01 / 0.0254);
  return distance > 0.1 && Number.isFinite(distance) ? { distance, phase } : null;
}
