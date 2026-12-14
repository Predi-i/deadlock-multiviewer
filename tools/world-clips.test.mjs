import { strict as assert } from 'node:assert';
import test from 'node:test';
import { classifyWorldClips, previewClips } from './world-clips.mjs';
import { pruneWorldAnimations } from './compact-grid-model.mjs';

const clips = (...names) => names.map((name) => ({ name }));

test('same token families bind phases across unrelated rigs', () => {
  for (const prefix of ['patron_sapphire', 'renamed']) {
    const animations = clips(prefix + '_phase1_idle', 'path/' + prefix + '_phase2_idle', 'death');
    assert.deepEqual(previewClips(animations), animations.slice(0, 2));
    const doc = { animations };
    pruneWorldAnimations(doc);
    assert.deepEqual(doc.animations, animations.slice(0, 2));
  }
  const actor = clips('primary_crouch_idle_no_target', 'boss_tier1_stand_idle', 'primary_run_n');
  assert.deepEqual(previewClips(actor), actor.slice(1));
  const motion = clips('idle', 'run_n', 'transformed_idle', 'alt/phase_two_idle');
  assert.deepEqual(previewClips(motion), [motion[0], motion[1], motion[3]]);
});

test('reject ambiguous leaves, partial words and bind poses without lexical tie breaks', () => {
  for (const animations of [
    clips('a/idle', 'b/idle'), clips('b/idle', 'a/idle'),
    clips('bind_idle', 'reference_idle'), clips('notidle', 'inactive'),
  ]) assert.deepEqual(previewClips(animations), []);
  const doc = { animations: clips('b/idle', 'a/idle', 'run_n') };
  pruneWorldAnimations(doc);
  assert.equal(doc.animations.length, 3, 'keep original resources on unresolved ties');
});

test('phase inventory is independent of action activation', () => {
  const a = clips('idle', 'deploy_01', 'primary_shoot', 'flinch', 'stagger_n', 'shielded', 'transition', 'death');
  const result = classifyWorldClips(a);
  for (const [i, role] of ['idle', 'deploy', 'attack', 'hit', 'stagger', 'shield', 'transition', 'death'].entries()) {
    assert.deepEqual(result[role], [i]);
  }
  assert.deepEqual(previewClips(a), [a[0]]);
});
