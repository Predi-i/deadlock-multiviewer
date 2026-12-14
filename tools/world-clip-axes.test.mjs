import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { classifyWorldClips, previewClips } from './world-clips.mjs';

const clips = (...names) => names.map((name) => ({name}));

test('classifier vocabulary contains only atomic lexemes, not clip aliases', () => {
  const axes = JSON.parse(readFileSync(new URL('./world-clip-roles.json', import.meta.url), 'utf8'));
  const check = (v) => {
    if (typeof v === 'string') return assert.match(v, /^[a-z]+$/);
    for (const word of Object.values(v)) check(word);
  };
  check(axes);
});

test('targeting, locomotion, phase and activity are independent of actor names and delimiters', () => {
  for (const actor of ['test_actor', 'a', 'unknown47', 'stage/other']) {
    for (const separator of ['_', '-', '.', ' ']) {
      const phrase = (parts) => [actor, ...parts].join(separator);
      const a = clips(
        phrase(['stand','PRIMARY','idle']),
        phrase(['phase','two','stand','idle']),
        phrase(['n','run']),
        phrase(['run','e']),
        phrase(['idle','02']),
        phrase(['death','idle']),
      );
      assert.deepEqual(previewClips(a), [a[0], a[2], a[1]]);
      assert.deepEqual(previewClips(a.slice().reverse()), [a[0], a[2], a[1]]);
    }
  }
  const action = clips('idle', 'deploy_01', 'primary_shoot', 'flinch', 'stagger_n', 'shielded', 'transition', 'death');
  const result = classifyWorldClips(action);
  for (const [i, role] of ['idle','deploy','attack','hit','stagger','shield','transition','death'].entries()) {
    assert.deepEqual(result[role], [i]);
  }
});

test('loop classification is independent of targeting and moving directional stems', () => {
  const a = clips('primary_run_n', 'has_target_run_n', 'run_no_target_n', 'walk_n', 'run_nw');
  assert.deepEqual(previewClips(a), [a[2]]);
  const b = clips('fly_n', 'fly_s', 'fly_left', 'fly_e', 'run_reverse');
  assert.deepEqual(previewClips(b), [b[0]]);
  const c = clips('primary_crouch_idle_no_target', 'other_stand_idle', 'primary_run_n');
  assert.deepEqual(previewClips(c), c.slice(1));
  const d = clips('idle', 'run_n', 'transformed_idle', 'alt/phase_two_idle');
  assert.deepEqual(previewClips(d), [d[0], d[1], d[3]]);
});

test('avoid cross-phase, non-loop, additive, ambiguous or invalid substitutes', () => {
  for (const a of [
    clips('a/idle', 'b/idle'),
    clips('bind_idle', 'reference_idle'),
    clips('phase1_phase2_idle', 'idle_unknown'),
    clips('attack_idle', 'death_idle', 'idle_65536', 'phase3_idle'),
    clips('phase_two_run', 'shoot_idle', 'reference_run', 'stagger_run'),
    clips('run_idle', 'run_walk', 'fly_run'),
    [{name: 'walk_n', extras: {additive: true}}, {name: 'idle', extras: {additive_composed: true}}],
  ]) assert.deepEqual(previewClips(a), []);
  const a = clips('a/idle', 'b/idle', 'idle');
  assert.deepEqual(previewClips(a), [a[2]]);
});

test('inventory reports multiple strong action candidates but they do not activate loops', () => {
  const a = clips('actor_shoot', 'actor_primary_shoot', 'other_attack_03','notshoot');
  assert.deepEqual(classifyWorldClips(a).attack, [0,1,2]);
  assert.deepEqual(previewClips(a), []);
});

test('phase markers never count as variants or resolve otherwise equal axes', () => {
  const match = clips('idle_phase2', 'phase_two_idle', 'idle_phase_2');
  assert.deepEqual(classifyWorldClips(match).phase2, [0,1,2]);
  assert.deepEqual(previewClips(match), []);
  const neutral = clips('idle_phase_1','idle_phase1_2','idle_02_phase_one');
  assert.deepEqual(previewClips(neutral), [neutral[0]]);
  assert.deepEqual(previewClips(clips('idle_01_01', 'idle_phase_8')), []);
});

test('unqualified loops beat state variants; do not loop transition-to clips', () => {
  const match = clips('idle', 'another_idle', 'deep_sleep_to_active_idle', 'orb_drop_level_01_idle');
  assert.deepEqual(classifyWorldClips(match).transition, [2]);
  assert.deepEqual(previewClips(match), [match[0]]);
  assert.deepEqual(previewClips(clips('guard_stand_idle', 'dormant_to_active_idle')), [{name:'guard_stand_idle'}]);
  assert.deepEqual(previewClips(clips('first_actor_idle', 'second_actor_idle')), []);
});
