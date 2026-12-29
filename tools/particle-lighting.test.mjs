import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { Script } from 'node:vm';

const read = f => readFileSync(new URL('../native/src/' + f, import.meta.url), 'utf8');
const wgsl = read('particles/render/particle_lights.wgsl');
const [, body] = wgsl.match(/fn light_weight\([^{]+\{([\s\S]*?)\n\}/);
const weight = new Script('(d,radius,falloff,omni,exposure)=>{' + body + '}').runInNewContext({
  max: Math.max, clamp: (x, lo, hi) => Math.min(hi, Math.max(x, lo)),
});

test('Standard light: quadratic/linear, additive overlap, clipped range and zero radius', () => {
  const standard = (d, r = 2, t = 0) => weight(d, r, t, false, 1);
  assert.deepEqual([0, 1, 2, 4].map(d => standard(d)), [1, 0.25, 0, 0]);
  assert.equal(standard(1, 2, 1), 0.5);
  assert.equal(standard(0, 0), 0);
  assert.equal(standard(0.5) + standard(1.5), 0.625);
});

test('Omni2: inverse square, near regularization, far skirt and exposure', () => {
  const omni = (d, exposure = 1) => weight(d, 4, 0.5, true, exposure);
  assert.deepEqual([0, 1, 2, 3, 4].map(d => omni(d)), [100, 1, 0.25, 0.5 / 9, 0]);
  assert.equal(omni(2, 2), 0.5);
  assert.equal(omni(2, 0), 0);
  for (const skirt of [0, 0.1, 0.5, 1]) {
    let last = Infinity;
    for (let i = 0; i <= 4096; ++i) {
      const current = weight(i / 1024, 4, skirt, true, 1);
      assert.ok(Number.isFinite(current) && current >= 0 && current <= last);
      last = current;
    }
  }
});

test('Grid and Focus use the same local light math on lit surfaces before fog', () => {
  const grid = read('grid_atlas.wgsl');
  const focus = read('midtown_clusters.wgsl');
  assert.match(grid, /if is_unlit == 0u \{[^}]*illumination \+= particle_diffuse/);
  assert.ok(grid.indexOf('particle_diffuse(') < grid.indexOf('let linear = source_rgb * illumination'));
  assert.match(focus, /if in\.surface\.w == 0u \{[^}]*illumination \+= particle_diffuse/);
  assert.ok(focus.indexOf('particle_diffuse(') < focus.indexOf('let linear = source.rgb * illumination'));
  assert.match(grid, /key_light \+= particle_diffuse\(view\.lights\.sources\[i\], in\.world_position, n, view\.fog_range\.z\)/);
  assert.match(focus, /particle_diffuse\(scene\.lights\.sources\[i\], in\.world_position, n, view\.exposure\)/);
});
