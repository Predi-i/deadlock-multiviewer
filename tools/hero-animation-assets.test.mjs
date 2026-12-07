import assert from 'node:assert/strict';
import { closeSync, existsSync, openSync, readFileSync, readdirSync, readSync } from 'node:fs';
import test from 'node:test';
import { attachHeroSockets } from './hero-attachments.mjs';
import { resolveBoneMask } from './hero-action-layers.mjs';

const assets = new URL('../native/assets/', import.meta.url);
const authored = JSON.parse(readFileSync(new URL('./hero-action-clips.json', import.meta.url), 'utf8'));

test('authored bone weights feather intermediate joints and preserve excluded branches', () => {
  const bones = ['root', 'pelvis', 'leg', 'ankle', 'spine', 'chest', 'hand'];
  const parents = [-1, 0, 1, 2, 1, 4, 5];
  const weights = resolveBoneMask(bones, parents, new Map([
    ['pelvis', 0.25], ['leg', 0], ['chest', 1],
  ]));
  assert.deepEqual([...weights.values()], [0, 0.25, 0, 0, 0.625, 1, 1]);
});

function modelJson(path) {
  const file = openSync(path, 'r');
  try {
    const header = Buffer.alloc(20);
    assert.equal(readSync(file, header), header.length);
    assert.equal(header.readUInt32LE(0), 0x46546c67);
    const json = Buffer.alloc(header.readUInt32LE(12));
    assert.equal(readSync(file, json), json.length);
    const model = JSON.parse(json);
    const binaryOffset = 28 + json.length;
    const roots = new Map(model.nodes.flatMap((node, id) =>
      node.name?.toLowerCase() === 'root_motion' ? [[id, node.rotation ?? [0, 0, 0, 1]]] : []));
    for (const clip of model.animations) {
      if (clip.name.startsWith('add/')) continue;
      for (const { target, sampler } of clip.channels) {
        const base = roots.get(target.node);
        if (target.path !== 'rotation' || !base) continue;
        const accessor = model.accessors[clip.samplers[sampler].output];
        const view = model.bufferViews[accessor.bufferView];
        const stride = view.byteStride ?? 16;
        const start = binaryOffset + (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0);
        const bytes = Buffer.alloc((accessor.count - 1) * stride + 16);
        assert.equal(readSync(file, bytes, 0, bytes.length, start), bytes.length);
        for (let i = 0; i < accessor.count; i++) {
          const dot = base.reduce((sum, axis, j) => sum + axis * bytes.readFloatLE(i * stride + j * 4), 0);
          assert.ok(Math.abs(dot) > 0.99999, `${path.pathname} ${clip.name} has a different root basis`);
        }
      }
    }
    return model;
  } finally {
    closeSync(file);
  }
}

const animations = (model) => new Map(model.animations.map((clip) => [
  clip.name,
  clip.channels.map(({ target }) => ({ bone: model.nodes[target.node].name, path: target.path })),
]));

const attachments = (model) => ['idol', 'carry', 'ability_apply'].map((name) => {
  const index = model.nodes.findIndex((node) => node.name === `attachment_${name}`);
  const parent = model.nodes.find((node) => node.children?.includes(index));
  assert.ok(parent, `missing parent for ${name}`);
  return { ...model.nodes[index], parent: parent.name };
});

test('expanded hero clips and attachments match between Grid and detailed models', {
  skip: !existsSync(new URL('heroes/', assets)) && 'requires the locally exported hero assets',
}, () => {
  const heroes = readdirSync(new URL('heroes/', assets)).filter((name) => /^\d+\.glb$/.test(name));
  assert.ok(heroes.length > 0);
  for (const name of heroes) {
    const detailedModel = modelJson(new URL(`heroes/${name}`, assets));
    const gridModel = modelJson(new URL(`heroes-lod/${name}`, assets));
    const detailed = animations(detailedModel);
    const grid = animations(gridModel);
    assert.deepEqual(grid, detailed, `${name} Grid clips`);
    assert.deepEqual(attachments(gridModel), attachments(detailedModel), `${name} Grid attachments`);
    const abilityClips = [...detailed].filter(([key]) => key.startsWith('action/'));
    const hero = name.replace('.glb', '');
    const expected = Object.entries(authored[hero] ?? {}).flatMap(([slot, phases]) =>
      Object.keys(phases).filter((phase) => phase !== 'ability').map((phase) =>
        `action/${slot}/${phases.ability}/${phase}`));
    assert.deepEqual(abilityClips.map(([key]) => key).sort(), expected.sort(), name);
    for (const [key, targets] of detailed) {
      if (key.startsWith('add/')) {
        assert.ok(targets.every(({ bone, path }) => path === 'rotation'
          && !/(?:^root_motion$|^pelvis$|IKTARGET)/i.test(bone)), `${name} ${key}`);
      }
      assert.ok(!key.startsWith('reload_'), `${name} ${key} could replace the leg pose`);
      if (key.startsWith('upper/reload_')) {
        assert.ok(targets.every(({ bone }) => !/^(?:leg_|foot_|ankle_|pelvis$|root_motion$)/i.test(bone)), `${name} ${key}`);
      }
    }
  }
});

test('model attachments preserve the authored parent and local transform', () => {
  const model = { nodes: [{ name: 'pelvis' }, { name: 'spine_2' }] };
  attachHeroSockets(model, `
    key = "idol"
    value =
    {
      m_influenceNames = [ "spine_2", "", "" ]
      m_vInfluenceRotations = [ [ 0.5, 0.5, 0.5, 0.5 ], [ 0, 0, 0, 1 ] ]
      m_vInfluenceOffsets = [ [ 10, -20, 0 ], [ 0, 0, 0 ] ]
      m_bInfluenceRootTransform = [ false, false, false ]
      m_nInfluences = 1
    }
  `);
  assert.deepEqual(model.nodes[1].children, [2]);
  assert.deepEqual(model.nodes[2], {
    name: 'attachment_idol',
    translation: [0.254, -0.508, 0],
    rotation: [0.5, 0.5, 0.5, 0.5],
  });
});
