// A preview binding, not a cloth solver. Infer the support of each set of
// sibling cloth controls from visible skin vertices before palette splitting.
// Ignore cloth-only vertices and seams shared by legs and torso. Require
// independent support on both sides; ambiguous or missing data keeps the
// existing torso anchor (a hanging coat must not split with each stride).
export function legSupportedCloth(nodes, skins, meshes, visible, table) {
  const parentOf = new Map(nodes.flatMap((node, id) =>
    (node.children ?? []).map((child) => [child, id])));
  const groups = new Map();
  const cloth = new Map();
  for (const [id, node] of nodes.entries()) {
    if (!node.name?.startsWith('$cloth') || !parentOf.has(id)) continue;
    const parent = parentOf.get(id);
    if (!groups.has(parent)) groups.set(parent, { left: 0, right: 0, other: 0 });
    cloth.set(id, groups.get(parent));
  }
  if (!cloth.size) return new Set();
  for (const { skin, mesh } of nodes) {
    if (skin == null || mesh == null || !visible[mesh]) continue;
    const palette = skins[skin]?.joints;
    if (!palette?.some((id) => cloth.has(id))) continue;
    for (const { attributes } of meshes[mesh].primitives) {
      const sets = Object.keys(attributes).filter((key) => /^JOINTS_\d+$/.test(key))
        .map((key) => [attributes[key], attributes[key.replace('JOINTS_', 'WEIGHTS_')]]);
      if (!sets.length || sets.some(([, weights]) => weights == null)) continue;
      const inputs = sets.map(([j, w]) => [table(j), table(w)]);
      const count = inputs[0][0].accessor.count;
      if (inputs.some((pair) => pair.some((input) => input.accessor.count !== count))) continue;
      for (let row = 0; row < count; row++) {
        let group;
        let support = 0;
        for (const [joints, weights] of inputs) {
          for (let i = 0; i < 4; i++) {
            const weight = weights.value(row, i);
            if (!(weight > 0) || !Number.isFinite(weight)) continue;
            const id = palette[joints.value(row, i)];
            const here = cloth.get(id);
            if (here) {
              if (group && group !== here) support |= 8;
              group = here;
            } else {
              const leg = /^leg_(?:upper|lower)_([LR])(?:_|$)/i.exec(nodes[id]?.name);
              support |= !nodes[id] ? 8 : !leg ? 4 : leg[1].toUpperCase() === 'L' ? 1 : 2;
            }
          }
        }
        if (group && support === 1) group.left++;
        if (group && support === 2) group.right++;
        if (group && support === 4) group.other++;
      }
    }
  }
  return new Set([...groups].filter(([, { left, right, other }]) =>
    left && right && left + right > other).map(([id]) => id));
}
