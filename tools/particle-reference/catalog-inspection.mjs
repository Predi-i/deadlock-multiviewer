const operationGroups = [
  'm_PreEmissionOperators', 'm_Emitters', 'm_Initializers', 'm_Operators',
  'm_ForceGenerators', 'm_Constraints', 'm_Renderers',
];

const cardRenderers = new Set(['C_OP_RenderSprites', 'C_OP_RenderRopes', 'C_OP_RenderTrails']);
const firstBatchRenderers = new Set([...cardRenderers, 'C_OP_RenderModels', 'C_OP_RenderProjected']);

export function resourceId(path) {
  const bytes = Buffer.from(path);
  const multiply = (value) => Math.imul(value, 0x5bd1e995);
  const mix = (word) => {
    const value = multiply(word);
    return multiply(value ^ (value >>> 24));
  };
  let high = 0xedabcdef ^ bytes.length;
  let low = 0;
  let offset = 0;
  for (; offset + 8 <= bytes.length; offset += 8) {
    high = multiply(high) ^ mix(bytes.readUInt32LE(offset));
    low = multiply(low) ^ mix(bytes.readUInt32LE(offset + 4));
  }
  if (offset + 4 <= bytes.length) {
    high = multiply(high) ^ mix(bytes.readUInt32LE(offset));
    offset += 4;
  }
  if (offset < bytes.length) low = multiply(low ^ bytes.readUIntLE(offset, bytes.length - offset));
  high = multiply(high ^ (low >>> 18));
  low = multiply(low ^ (high >>> 22));
  high = multiply(high ^ (low >>> 17));
  low = multiply(low ^ (high >>> 19));
  return [high, low].map((word) => (word >>> 0).toString(16).padStart(8, '0')).join('');
}

function inspectProviders(value, info) {
  if (!value || typeof value !== 'object') return;
  if (Array.isArray(value)) {
    for (const element of value) inspectProviders(element, info);
    return;
  }
  const { m_nType: type, m_nControlPoint: point, m_nVectorComponent: component = 0, m_nMapType: mapping } = value;
  if (typeof type === 'string' && /^(?:PF|PVEC|PT)_TYPE_/.test(type)) {
    info.providers.add(type);
    if (typeof mapping === 'string') info.mappings.add(mapping);
    if (type === 'PF_TYPE_CONTROL_POINT_COMPONENT' && Number.isInteger(point)) {
      info.scalarControlReads.add(`${point}.${component}`);
    }
  }
  for (const child of Object.values(value)) inspectProviders(child, info);
}

function inspectRenderer(renderer, info) {
  const textures = (renderer.m_vecTexturesInput ?? []).filter((texture) => texture.m_bEnabled !== false && texture.m_hTexture);
  if (textures.length > 1) info.features.add('multiple_texture_inputs');
  if (textures.some((texture) => texture.m_TextureControls?.m_bRandomizeOffsets)) info.features.add('randomized_texture_offsets');
  if (renderer.m_bRefract) info.features.add('refraction');
  if (renderer.m_bOnlyRenderInEffectsBloomPass) info.features.add('bloom_only');
  if (renderer.m_bDisableZBuffering) info.features.add('depth_test_disabled');
  if (renderer.m_bReverseZBuffering) info.features.add('reverse_depth_test');
  if (renderer.m_flDepthBias != null) info.features.add('authored_depth_bias');
  if (renderer.m_bAnimated) info.features.add('animated_model');
  if (renderer.m_bAnimateInFPS) info.features.add('animation_in_fps');
  if (renderer.m_bBlendFramesSeq0 || renderer.m_bBlendFramesSeq1) info.features.add('flipbook_frame_blend');
  const reference = renderer.m_nPerParticleAlphaReference;
  if (reference && reference !== 'SPRITECARD_TEXTURE_PP_SCALE_NONE') info.features.add('particle_alpha_reference');
  if (renderer.m_nFeatheringMode && renderer.m_nFeatheringMode !== 'PARTICLE_DEPTH_FEATHERING_OFF') info.features.add('depth_feathering');
  for (const texture of textures) {
    for (const [field, prefix] of [['m_nTextureChannels', 'texture_channels'], ['m_nTextureBlendMode', 'texture_blend']]) {
      if (texture[field] != null) info.features.add(`${prefix}:${texture[field]}`);
    }
  }
  for (const [field, prefix] of [['m_nOrientationType', 'orientation'], ['m_nOutputBlendMode', 'blend'],
    ['m_nAnimationType', 'animation'], ['m_nSortMethod', 'sort']]) {
    if (renderer[field] != null) info.features.add(`${prefix}:${renderer[field]}`);
  }
}

export function inspectNode(raw, upgraded) {
  const info = {
    features: new Set(), providers: new Set(), mappings: new Set(), scalarControlReads: new Set(),
    renderers: new Set(), operations: new Set(), unregistered: new Set(), children: [], childReferences: new Set(),
  };
  if (raw.m_bScreenSpaceEffect) info.features.add('screen_space');
  if (raw.m_nGroupID) info.features.add('collection_group');
  if (raw.m_flNoDrawTimeToGoToSleep > 0) info.features.add('no_draw_sleep');
  if (raw.m_controlPointConfigurations?.some((config) => config.m_drivers?.length)) info.features.add('named_attachment_drivers');
  for (const group of operationGroups) {
    for (const operation of raw[group] ?? []) {
      if (operation.m_bDisableOperator) continue;
      inspectProviders(operation, info);
      if (group === 'm_Renderers') inspectRenderer(operation, info);
    }
  }
  for (const fn of upgraded.functions) {
    if (fn.disabled || !fn.class) continue;
    (fn.group === 'renderer' ? info.renderers : info.operations).add(fn.class);
    if (fn.registered === false) info.unregistered.add(fn.class);
  }
  const authoredChildren = raw.m_Children ?? [];
  info.childReferences = new Set([...authoredChildren.map((child) => child.m_ChildRef), ...upgraded.children.map((child) => child.definition)]);
  info.children = upgraded.children.flatMap((child, index) => {
    if (!child.enabled || !child.definition) return [];
    const authored = authoredChildren[index];
    if (authored?.m_ChildRef !== child.definition) {
      info.features.add('child_metadata_unmatched');
      return [{ definition: child.definition }];
    }
    return [{ definition: child.definition, group: authored.m_nGroupID ?? 0,
      delay: authored.m_flDelay ?? 0, endcap: authored.m_bEndCap === true }];
  });
  if (info.children.length !== new Set(info.children.map((child) => child.definition)).size) info.features.add('repeated_child_edges');
  if (info.children.some((child) => child.group)) info.features.add('child_group');
  if (info.children.some((child) => child.delay)) info.features.add('child_delay');
  if (info.children.some((child) => child.endcap)) info.features.add('child_endcap');
  return info;
}

export function inspectMaterial(raw) {
  const features = new Set();
  if (raw.m_dynamicParams?.length) features.add('dynamic_material_parameters');
  if (raw.m_dynamicTextureParams?.length) features.add('dynamic_material_textures');
  if (raw.m_renderAttributesUsed?.length) features.add('material_render_attributes');
  for (const param of raw.m_intParams ?? []) {
    if (param.m_nValue && typeof param.m_name === 'string' && param.m_name.startsWith('F_')) {
      features.add(`material_flag:${param.m_name}`);
    }
  }
  return { shader: raw.m_shaderName, features };
}

export function summarizeRoot(root, nodes, assets, materials) {
  const included = new Set();
  const missingChildren = new Set();
  const output = {
    features: new Set(), providers: new Set(), mappings: new Set(), scalarControlReads: new Set(),
    renderers: new Set(), operations: new Set(), unregistered: new Set(), shaders: new Set(),
  };
  const merge = (field, values) => { for (const value of values) output[field].add(value); };
  const addedAssets = new Set();
  const indirectParticles = new Set();
  const seenEdges = new Set();
  const referencedAssets = [];
  const pending = [root];
  while (pending.length) {
    const path = pending.pop();
    if (included.has(path)) continue;
    included.add(path);
    const node = nodes.get(path);
    if (!node) { missingChildren.add(path); continue; }
    for (const field of Object.keys(output)) if (node[field]) merge(field, node[field]);
    for (const child of node.children) {
      if (seenEdges.has(child.definition)) output.features.add('shared_child_paths');
      seenEdges.add(child.definition);
      pending.push(child.definition);
    }
    for (const [, target] of assets[path]?.references ?? []) {
      if (!target.endsWith('.vpcf')) referencedAssets.push(target);
      else if (target !== path && !node.childReferences.has(target)) indirectParticles.add(target);
    }
  }
  const missingAssets = new Set();
  const assetKinds = {};
  while (referencedAssets.length) {
    const path = referencedAssets.pop();
    if (addedAssets.has(path)) continue;
    addedAssets.add(path);
    const source = assets[path];
    if (!source) { missingAssets.add(path); continue; }
    const extension = path.split('.').at(-1);
    assetKinds[extension] = (assetKinds[extension] ?? 0) + 1;
    const material = materials.get(path);
    if (material) {
      if (material.shader) output.shaders.add(material.shader);
      merge('features', material.features);
    }
    for (const [, target] of source.references ?? []) if (!target.endsWith('.vpcf')) referencedAssets.push(target);
  }
  if (indirectParticles.size) output.features.add('particle_references_outside_children');
  const gate = output.renderers.size === 0 ? 'no_renderer' :
    [...output.renderers].every((renderer) => cardRenderers.has(renderer)) ? 'cards_and_ribbons' :
    [...output.renderers].every((renderer) => firstBatchRenderers.has(renderer)) ? 'plus_models_and_projection' : 'additional_renderers';
  return { gate, graphNodes: included.size, assetDependencies: addedAssets.size, assetKinds, indirectParticles: [...indirectParticles].sort(),
    missingChildren: [...missingChildren].sort(), missingAssets: [...missingAssets].sort(),
    ...Object.fromEntries(Object.entries(output).map(([field, values]) => [field, [...values].sort()])),
  };
}

export function detectChildCycles(nodes) {
  const visited = new Set();
  const active = new Set();
  const edges = [];
  function visit(path) {
    if (visited.has(path) || !nodes.has(path)) return;
    visited.add(path);
    active.add(path);
    for (const { definition } of nodes.get(path).children) {
      if (active.has(definition)) edges.push([path, definition]);
      else visit(definition);
    }
    active.delete(path);
  }
  for (const path of nodes.keys()) visit(path);
  return edges;
}
