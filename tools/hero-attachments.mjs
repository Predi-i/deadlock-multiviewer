const attachmentKeys = ['idol', 'carry', 'ability_apply'];

export function attachHeroSockets(doc, data) {
  for (const key of attachmentKeys) {
    const name = `attachment_${key}`;
    if (doc.nodes.some((node) => node.name === name)) continue;
    const block = data.match(new RegExp(`key = "${key}"\\s+value =\\s+\\{([^}]+)\\}`))?.[1];
    if (!block || !/m_nInfluences\s*=\s*1\b/.test(block)) continue;
    if (/m_bInfluenceRootTransform\s*=\s*\[\s*true\b/.test(block)) continue;
    const bone = block.match(/m_influenceNames\s*=\s*\[\s*"([^"]+)"/)?.[1];
    const offsets = vector(block, 'm_vInfluenceOffsets', 3);
    const rotation = vector(block, 'm_vInfluenceRotations', 4);
    const parent = bone && doc.nodes.find((node) => node.name === bone);
    if (!parent || !offsets || !rotation) continue;

    // VRF changes axes at roots and scales the child-local translations to meters.
    const index = doc.nodes.push({
      name,
      translation: offsets.map((axis) => axis * 0.0254),
      rotation,
    }) - 1;
    (parent.children ??= []).push(index);
  }
}

function vector(text, key, size) {
  const raw = text.match(new RegExp(`${key}\\s*=\\s*\\[\\s*\\[([^\\]]+)\\]`))?.[1];
  if (!raw) return null;
  const values = raw.split(',').map(Number);
  return values.length === size && values.every(Number.isFinite) ? values : null;
}
