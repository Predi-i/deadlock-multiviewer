import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const tool = fileURLToPath(new URL('./first-batch.mjs', import.meta.url));

test('batch staging preserves explicit triggers and detects a dropped repeated layer', () => {
  const directory = mkdtempSync(join(tmpdir(), 'particle-batch-'));
  const file = (name) => join(directory, name);
  const put = (name, value) => writeFileSync(file(name), JSON.stringify(value));
  const read = (name) => JSON.parse(readFileSync(file(name)));
  const run = (action, ...files) => spawnSync(process.execPath, [tool, action, ...files.map(file)], { encoding: 'utf8' });
  try {
    put('roots.json', {
      'particles/card.vpcf': { id: 'card', gate: 'cards_and_ribbons', observed: { creates: 8 } },
      'particles/model.vpcf': { id: 'model', gate: 'plus_models_and_projection', observed: { creates: 3 } },
      'particles/light.vpcf': { id: 'light', gate: 'additional_renderers', observed: { creates: 4 } },
      'particles/unused.vpcf': { id: 'unused', gate: 'cards_and_ribbons' },
    });
    const card = { source: 'particles/card.vpcf', trigger: 'world_burst' };
    const model = { source: 'particles/model.vpcf' };
    put('archive.json', [model, { source: 'particles/light.vpcf' }, card]);
    const stage = run('catalog', 'roots.json', 'archive.json', 'batch.json');
    assert.equal(stage.status, 0, stage.stderr);
    assert.deepEqual(read('batch.json'), [card, model]);

    const sprite = { shape: 'sprite', source_texture: 'card.png', delay: 0.25 };
    put('before.json', { card: { layers: [sprite, sprite], unsupported: [] } });
    put('after.json', { card: { layers: [sprite, { ...sprite, delay: 0.5 }], unsupported: [] } });
    const compare = run('compare', 'roots.json', 'before.json', 'after.json', 'coverage.json');
    assert.equal(compare.status, 1, compare.stderr);
    const coverage = read('coverage.json');
    assert.deepEqual(coverage.scope, { roots: 2, creates: 11, shareOfRecordedCreates: 11 / 15 });
    assert.deepEqual(coverage.changedLayerCount, []);
    assert.deepEqual(coverage.missingLayerKeys, [
      { path: card.source, shape: 'sprite', texture: 'card.png', delay: 0.25 },
    ]);
  } finally {
    rmSync(directory, { recursive: true });
  }
});
