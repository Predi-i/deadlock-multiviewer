// The prepared clips cannot solve client-side leg cloth. Keep the existing
// supported bilateral skirt-like binding in its rest pose using model flags
// and actual rig topology, never a hero label or the deformer's name stem.
const CLOTH = 8;
const PROCEDURAL = 4194304;
const DYNAMIC_CLOTH = CLOTH | PROCEDURAL;
const normalized = (name) => typeof name === 'string' ? name.toLowerCase() : '';

function skeleton(data) {
  const block = data.match(/^\s*m_modelSkeleton\s*=\s*\{([^{}]*)\}/m)?.[1];
  if (!block) return null;
  const array = (key) => block.match(new RegExp(`^\\s*${key}\\s*=\\s*\\[([^\\]]*)\\]`, 'm'))?.[1];
  const numbers = (key) => array(key)?.split(/[\s,]+/).filter(Boolean).map(Number);
  const names = [...(array('m_boneName') ?? '').matchAll(/"([^"\r\n]+)"/g)].map((s) => normalized(s[1]));
  const parents = numbers('m_nParent');
  const flags = numbers('m_nFlag');
  if (!names.length || !parents || !flags || names.length !== flags.length ||
      names.length !== parents.length || new Set(names).size !== names.length ||
      !parents.every((id) => Number.isInteger(id) && id >= -1 && id < names.length) ||
      !flags.every((f) => Number.isInteger(f) && f >= 0 && f <= 0xffff_ffff)) return null;
  return {names, parents, flags};
}

export function proceduralLegClothNodes(data, nodes) {
  const rig = skeleton(data), result = new Set();
  if (!rig) return result;
  const {names, parents, flags} = rig;
  const procedural = (id) => id >= 0 && (flags[id] & DYNAMIC_CLOTH) === DYNAMIC_CLOTH &&
    !names[id].startsWith('$cloth'); // Already handled by the weighted cloth path.
  const groups = new Map();
  for (const [id] of names.entries()) {
    if (!procedural(id)) continue;
    let root = id, depth = 0;
    while (procedural(parents[root]) && depth < names.length) {
      root = parents[root];
      depth++;
    }
    const parent = parents[root];
    const role = /^(leg_(?:upper|lower))_([lr])$/.exec(names[parent] ?? '');
    if (!role) continue;
    if (!groups.has(root)) groups.set(root, {segment: role[1], side: role[2], links: [], depth});
    const group = groups.get(root);
    group.depth = Math.max(group.depth, depth);
    group.links.push(id);
  }

  // Distinguish paired leg cloth covering both joints from isolated knee
  // ornaments or an asymmetric cable attached to just one leg.
  const coherent = [...groups.values()].filter((group) => group.depth >= 2 &&
    group.links.every((id) => names[id].endsWith('_' + group.side)));
  const anchors = new Set(coherent.map((g) => g.segment + '_' + g.side));
  if (anchors.size !== 4) return result;

  const sources = new Map();
  for (const group of coherent) for (const id of group.links) sources.set(names[id], names[parents[id]]);
  const actualParents = new Map();
  for (const [i, node] of nodes.entries()) for (const c of node.children ?? []) {
    actualParents.set(c, actualParents.has(c) ? -1 : i);
  }
  const unique = new Map();
  for (const [i, node] of nodes.entries()) {
    const name = normalized(node.name);
    if (!sources.has(name)) continue;
    unique.set(name, unique.has(name) ? -1 : i);
  }
  for (const [name, i] of unique) {
    if (i >= 0 && sources.get(name) === normalized(nodes[actualParents.get(i)]?.name)) {
      result.add(i);
    }
  }
  return result;
}
