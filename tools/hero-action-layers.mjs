import { readFile } from 'node:fs/promises';
import { join } from 'node:path';

function resources(dump) {
  const rows = dump.split(/^\[\d+\/\d+\] (.+?)_c\s*$/m);
  const data = new Map();
  for (let i = 1; i < rows.length; i += 2) {
    const body = rows[i + 1].split('--- Data for block "DATA" ---')[1];
    if (body) data.set(rows[i], body);
  }
  return data;
}

function array(data, name, depth = 1) {
  const indent = '\t'.repeat(depth);
  return data.match(new RegExp(
    `^${indent}${name} = *(?:\n${indent})?\\[([\\s\\S]*?)^${indent}\\]`, 'm',
  ))?.[1] ?? '';
}

function strings(data) {
  return Array.from(data.matchAll(/"([^"]*)"/g), (match) => match[1]);
}

function numbers(data) {
  return Array.from(data.matchAll(/-?\d+(?:\.\d+)?(?:e[+-]?\d+)?/gi), (match) => +match[0]);
}

function field(data, name) {
  return data.match(new RegExp(`^\\s*${name} = ([^\n]+)`, 'm'))?.[1].trim();
}

function objects(data) {
  return Array.from(data.matchAll(/^\t\t\{\n([\s\S]*?)^\t\t\}/gm), (match) => match[1]);
}

// Unspecified joints inherit along the skeleton. Preserve authored intermediate weights.
export function resolveBoneMask(bones, parents, authored) {
  if (!authored.size) return new Map(bones.map((name) => [name, 1]));
  const source = bones.map((name) => authored.get(name));
  const result = [...source];
  for (let bone = bones.length - 1; bone > 0; bone--) {
    if (result[bone] !== undefined && result[parents[bone]] !== undefined) continue;
    const chain = [];
    for (let parent = parents[bone]; parent >= 0; parent = parents[parent]) {
      if (source[parent] !== undefined) {
        const from = source[parent];
        const to = result[bone];
        for (const [step, index] of chain.entries()) {
          result[index] = to === undefined ? from : to + (from - to) * (step + 1) / (chain.length + 1);
        }
        result[bone] ??= from;
        break;
      }
      chain.push(parent);
    }
    if (result[bone] === undefined || chain.includes(0)) {
      for (const index of chain) result[index] ??= 0;
      result[bone] ??= 0;
    }
  }
  result[0] ??= 0;
  return new Map(bones.map((name, i) => [name.toLowerCase(), result[i]]));
}

export async function readActionLayers(directory) {
  const [graphs, skeletons] = await Promise.all(['animgraph-data.txt', 'animgraph-skeletons.txt']
    .map(async (name) => resources((await readFile(join(directory, name), 'utf8')).replaceAll('\r\n', '\n'))));
  const masks = new Map();
  for (const [path, data] of skeletons) {
    const bones = strings(array(data, 'm_boneIDs'));
    const parents = numbers(array(data, 'm_parentIndices'));
    if (bones.length !== parents.length) continue;
    for (const mask of objects(array(data, 'm_maskDefinitions'))) {
      const id = strings(field(mask, 'm_ID') ?? '')[0];
      const joints = strings(array(mask, 'm_boneIDs', 4));
      const weights = numbers(array(mask, 'm_weights', 4));
      if (!id || joints.length !== weights.length || weights.some((weight) => weight < 0 || weight > 1)) continue;
      masks.set(`${path}/${id}`, resolveBoneMask(bones, parents,
        new Map(joints.map((name, i) => [name, weights[i]]))));
    }
  }

  const usages = new Map();
  for (const [, data] of graphs) {
    const skeleton = strings(field(data, 'm_skeleton') ?? '')[0];
    const paths = strings(array(data, 'm_nodePaths'));
    const clips = strings(array(data, 'm_resources'));
    const nodes = new Map(objects(array(data, 'm_nodes')).map((node) => [+field(node, 'm_nNodeIdx'), node]));
    const layeredStates = [...nodes].flatMap(([index, node]) => {
      const mask = +field(node, 'm_nLayerBoneMaskNodeIdx');
      return mask >= 0 && paths[index] ? [[`${paths[index]}/`, mask]] : [];
    }).sort(([a], [b]) => b.length - a.length);
    for (const [index, node] of nodes) {
      if (field(node, '_class') !== '"CNmClipNode::CDefinition"') continue;
      const clip = clips[+field(node, 'm_nDataSlotIdx')];
      if (!clip?.endsWith('.vnmclip') || !paths[index]) continue;
      const state = layeredStates.find(([path]) => paths[index].startsWith(path));
      const id = state && strings(field(nodes.get(state[1]) ?? '', 'm_boneMaskID') ?? '')[0];
      const row = { mask: id ? `${skeleton}/${id}` : null, speed: +(field(node, 'm_flSpeedMultiplier') ?? 1) };
      if (!usages.has(clip)) usages.set(clip, []);
      usages.get(clip).push(row);
    }
  }
  return (source) => {
    const rows = usages.get(`${source}.vnmclip`);
    if (!rows) return null;
    const { mask, speed } = rows[0];
    const weights = mask && rows.every((row) => row.mask === mask) ? masks.get(mask) : null;
    const pace = speed > 0 && rows.every((row) => row.speed === speed) ? speed : 1;
    return { weights: weights && [...weights.values()].some((weight) => weight < 1) ? weights : null, pace };
  };
}
