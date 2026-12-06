import assert from 'node:assert/strict';
import { mkdtemp, rmdir, unlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { detectChildCycles, inspectMaterial, inspectNode, resourceId, summarizeRoot } from './catalog-inspection.mjs';
import { inspectTrace, mergeObservations } from './replay-evidence.mjs';

const functionEntry = (name, group = 'renderer') => ({ class: name, group, disabled: false });
const edge = (definition) => ({ definition, enabled: true });

test('canonical resource IDs match the SourceTV fixtures', () => {
  assert.equal(resourceId('particles/abilities/frank/frank_painaura_aura.vpcf'), 'b523d1a73db66483');
  assert.equal(resourceId('particles/abilities/ghost/ghost_life_drain.vpcf'), '1b51ddd94e1f0c48');
  assert.equal(resourceId('particles/abilities/ghost/ghost_blood_bomb_explode.vpcf'), 'e6e98cb841bce467');
});

test('enabled repeated child branches contribute metadata without duplicating root coverage', () => {
  const raw = { m_Children: [{ m_ChildRef: 'child', m_flDelay: 0.1 }, { m_ChildRef: 'child', m_bEndCap: true }],
    m_Renderers: [{ m_vecTexturesInput: [{ m_hTexture: 'primary' }, { m_hTexture: 'disabled', m_bEnabled: false }],
      m_nPerParticleAlphaReference: 'SPRITECARD_TEXTURE_PP_SCALE_SHADER_EXTRA_DATA1' }],
    m_Initializers: [{ input: { m_nType: 'PF_TYPE_CONTROL_POINT_COMPONENT', m_nControlPoint: 2, m_nVectorComponent: 1 } },
      { m_bDisableOperator: true, input: { m_nType: 'PF_TYPE_CONTROL_POINT_COMPONENT', m_nControlPoint: 9 } }],
  };
  const root = inspectNode(raw, { children: [edge('child'), edge('child')], functions: [functionEntry('C_OP_RenderSprites')] });
  const child = inspectNode({}, { children: [edge('root')], functions: [functionEntry('C_OP_RenderProjected')] });
  const nodes = new Map([['root', root], ['child', child]]);
  const material = inspectMaterial({ m_shaderName: 'projected', m_dynamicParams: [{}] });
  const assets = { root: { references: [['field', 'ground.vmat']] }, 'ground.vmat': { references: [['RERL', 'absent.vtex']] } };
  const summary = summarizeRoot('root', nodes, assets, new Map([['ground.vmat', material]]));
  assert.equal(summary.graphNodes, 2);
  assert.equal(summary.gate, 'plus_models_and_projection');
  assert.deepEqual(summary.scalarControlReads, ['2.1']);
  assert.deepEqual(summary.missingAssets, ['absent.vtex']);
  assert(summary.features.includes('repeated_child_edges'));
  assert(summary.features.includes('child_delay'));
  assert(summary.features.includes('child_endcap'));
  assert(summary.features.includes('particle_alpha_reference'));
  assert(!summary.features.includes('multiple_texture_inputs'));
  assert.deepEqual(detectChildCycles(nodes), [['child', 'root']]);
});

test('a same-tick release closes a network index and its next create stays distinct', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'particle-catalog-test-'));
  const trace = join(dir, 'test.ndjson');
  try {
    const events = [
      { tick: 20, index: 4, kind: 0, create: { id: 'a', owner: 81 } },
      { tick: 20, index: 4, kind: 5, binding: { handle: 81, attach_type: 5, fallback: [1, 2, 3] } },
      { tick: 20, index: 4, kind: 9 },
      { tick: 21, index: 4, kind: 0, create: { id: 'b' } },
      { tick: 21, index: 4, kind: 27, transform: { position: [1, 2, 3], orientation: [0, 0, 0, 1], interpolation_interval: 0.2 } },
      { tick: 22, index: 4, kind: 7, destroy: { immediate: true } },
    ];
    await writeFile(trace, events.map((event) => JSON.stringify(event)).join('\n'));
    const report = await inspectTrace(trace, new Map([['a', 'known']]));
    assert.equal(report.resources.a.source, 'known');
    assert.equal(report.resources.a.inputEvidence.released_on_create_tick, 1);
    assert.equal(report.resources.b.inputEvidence.explicit_rotation, 1);
    assert.equal(report.resources.b.inputEvidence.transform_interpolation_interval, 1);
    assert.equal(report.resources.b.inputEvidence.destroy_immediate, 1);
    assert.equal(report.totals.index_reused, undefined);
  } finally {
    await unlink(trace).catch((error) => { if (error.code !== 'ENOENT') throw error; });
    await rmdir(dir);
  }
});

test('multiple replays add creates without inflating the distinct root count', () => {
  const report = { resources: { a: { creates: 12, entity_bindings: 6, transforms: 12, destroys: 5, releases: 7 } } };
  const observed = mergeObservations([['first', report], ['second', report]]);
  assert.equal(observed.size, 1);
  assert.equal(observed.get('a').creates, 24);
  assert.deepEqual(observed.get('a').recordings, { first: 12, second: 12 });
});
