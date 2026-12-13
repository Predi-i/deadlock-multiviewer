import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { Script } from 'node:vm';

// Run the actual scalar WGSL size block and its output alpha, not a second
// implementation of the fade curve. Cameras face -Z; only clip.w is needed.
function sizeStep(file) {
  const shader = readFileSync(new URL(`../native/src/${file}`, import.meta.url), 'utf8');
  const [block] = shader.match(/let mode = in\.tangent\.x;[\s\S]*?(?=(?:var world_pos|vcolor) =)/);
  const [, alpha] = shader.match(/vec4<f32>\([^,\n]+, (.+size_fade)\);/);
  const script = new Script(`${block}\n[half_w, half_h, ${alpha}]`
    .replace('view.clip_from_world * vec4<f32>(in.position, 1.0)', 'position_world_to_clip(in.position)')
    .replaceAll('in.', 'vertex.')
    .replace(/if (.+) \{/g, 'if ($1) {'), { filename: file });

  return ({ mode = 4, w = 0.75, h = 0.75, a = 1, position = [0, 0, -10], camera = [0, 0, 0],
    fov = 67, cap = 0, start = 0, end = 0.15 }, expected) => {
    const tan = Math.tan(fov * Math.PI / 360);
    const params = { x: cap, y: start, z: end };
    const actual = script.runInNewContext({
      vertex: { position, tangent: { x: mode, y: w, z: h, w: 0 }, color: { a } },
      uniforms: { size_params: params }, inst: { emissive: params }, vcolor: { a },
      view: {
        world_position: file === 'grid_atlas.wgsl' ? { xyz: camera } : camera,
        sky_params: { y: tan }, clip_from_view: [[], [0, 1 / tan]],
      },
      position_world_to_clip: p => ({ w: camera[2] - p[2] }),
      distance: (p, q) => Math.hypot(p[0] - q[0], p[1] - q[1], p[2] - q[2]),
      max: Math.max, abs: Math.abs, clamp: (x, lo, hi) => Math.min(hi, Math.max(x, lo)),
    });
    assert.ok(expected.every((x, i) => Math.abs(x - actual[i]) < 1e-6),
      `expected [half_w, half_h, alpha] = [${expected}], got [${actual}]`);
  };
}

for (const file of ['particles/particle_s2.wgsl', 'grid_atlas.wgsl']) {
  const check = sizeStep(file);
  // zipline_bullet_safe_buff_symbol: ParticleNormal rings, fade from 0 to 0.15.
  for (const fov of [63, 67]) {
    for (const position of [[0, 0, -10], [6, 0, -8]]) {
      test(`${file}: ring at [${position}], ${fov}° uses unclamped radius / distance`, () => {
        check({ fov, position }, [0.75, 0.75, 0.5]);
        check({ fov, position, cap: 0.05 }, [0.5, 0.5, 0.5]);
      });
    }
  }
  test(`${file}: preserve aspect and input alpha, including disabled limits`, () => {
    const card = { mode: 0, w: 0.375, a: 0.4, camera: [2, 1, 4], position: [8, 1, -4] };
    check({ ...card, cap: 0.05 }, [0.25, 0.5, 0.2]);
    check({ ...card, cap: 0.05, end: 0 }, [0.25, 0.5, 0.4]);
    check({ ...card, end: 0 }, [0.375, 0.75, 0.4]);
  });
  test(`${file}: trail ribbons keep projected sizing`, () => {
    check({ mode: 2, cap: 0.05 }, [0.33094278, 0.33094278, 0.2445824]);
  });
}
