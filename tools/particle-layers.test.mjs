import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { Script } from 'node:vm';

// Evaluate the same scalar operations separately per colour component so that
// this test follows the actual WGSL rather than a copy of the shader formula.
const mix = (a,b,t) => a*(1-t) + b*t;
function blend(file) {
  const shader = readFileSync(new URL('../native/src/' + file, import.meta.url), 'utf8');
  const [block] = shader.match(/let lower_rgb = rgb;[\s\S]*?a = mix\(lower_alpha, a, layer_weight\);/);
  const script = new Script(block
    .replaceAll('vec3<f32>(1.0)', '1.0')
    .replace(/if (.+) \{/g, 'if ($1) {')
    .replaceAll('uniforms.size_params.w', 'weight')
    .replaceAll('inst.emissive.w', 'weight') + '\n[rgb, a]', { filename:file });
  return (weight, blend_op, m1=1) => script.runInNewContext({
    rgb:0.6, a:0.5, t1:{rgb:0.3,a:0.2,r:0.1,g:0.4,b:0.8}, weight, blend_op,m1,
    clamp:(v,lo,hi) => Math.min(hi,Math.max(v,lo)), max:Math.max, mix,
  });
}
for (const file of ['particles/particle_s2.wgsl','grid_atlas.wgsl']) {
  const run = blend(file);
  test(file + ': authored partial weight blends both colour and opacity', () => {
    const expected = [[0.18,0.1],[0.6,0.3],[0.9,0.7],[0.36,0.2],[0.3,0.2]];
    for (const [op,[c,a]] of expected.entries()) {
      for (const w of [0,0.2,0.7,1]) {
        const [rgb,alpha] = run(w,op);
        assert.ok(Math.abs(rgb-mix(0.6,c,w)) < 1e-6);
        assert.ok(Math.abs(alpha-mix(0.5,a,w)) < 1e-6);
      }
    }
  });
  test(file + ': alpha-only masks do not replace the original RGB', () => {
    for (const [channel,value] of [[2,0.2],[3,0.1],[5,0.8],[6,0.4],[8,0.8]]) {
      const [rgb,alpha] = run(0.7,4,channel);
      assert.ok(Math.abs(rgb-0.6) < 1e-6 && Math.abs(alpha-mix(0.5,value,0.7)) < 1e-6);
    }
  });
}
