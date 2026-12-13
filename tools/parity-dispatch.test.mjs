import test from 'node:test';
import assert from 'node:assert/strict';
import {scan, additions} from './parity-dispatch.mjs';

const review = (s, path = 'native/src/helper.rs') => scan(path, s).filter(r => r.review);
test('name, hash, hero identity, tick and table overrides require review', () => {
  for (const text of [
    'if name.contains("nova") { special(); }',
    'if resource == 0x28cf_5bb9_104d_80ab { special(); }',
    'if hero_id == 7 { special(); }',
    'if tick == 114037 { special(); }',
    'if ability ==\n "nova" { special(); }',
    'const KEY: u64 = 1839328857712233;',
    'const MODEL: u64 = resource_id("particles/fx/test.vpcf");',
    '{"hero_nova": "play_ultimate"}',
    'match clip {\n "ability_2" => 3,\n _ => 0,\n}',
    'if (parentName === "helper") { attach(); }',
  ]) assert.ok(review(text).length > 0, text);
  assert.ok(review('if (hero_id == 2u) { return; }','native/src/fx.wgsl').length > 0);
});

test('protocol, test resources and authored lookups are not dispatch', () => {
  assert.deepEqual(review('let x = vdata.get("ability_fire_bomb");'), []);
  assert.deepEqual(review('const HP: u64 = fkey_from_path(&["m_iHealth"]);'), []);
  assert.deepEqual(review('if hero == 7 {}', 'tools/replay.test.mjs'), []);
  const rows = scan('native/src/scene/mod.rs', [
    '#[cfg(test)]','mod fixtures {','fn scenario() { if hero == 7 {} }','}',
    'if hero == 7 {}',
  ].join('\n'));
  assert.deepEqual(rows.map(r => [r.kind,r.line]), [['fixture',3],['dispatch',5]]);
});

test('a wire field or serializer guard cannot hide a separate literal identity check', () => {
  for (const text of [
    'if resource == 0x28cf_5bb9_104d_80ab && entity.serializer_name_heq(CLASS) { special(); }',
    'if hero_id == 7 && m_bIsCrashingDown { special(); }',
    'if entity.serializer_name_heq(CLASS) && ability_key === "copied" { special(); }',
    'if entity.serializer_name_heq(CLASS) &&\n    model_id == 1849286448059815 { special(); }',
  ]) {
    assert.ok(review(text).some(row => row.kind === 'dispatch'), text);
    assert.deepEqual(review(text, 'tools/replay.test.mjs'), []);
  }
  assert.deepEqual(review('if m_nItemID == 7 && entity.serializer_name_heq(CLASS) { consume(); }'), []);
  assert.deepEqual(review('if resource == current && entity.serializer_name_heq(CLASS) { consume(); }'), []);
});

test('duplicating an exception and changing its selector are both changes', () => {
  const old = review('if hero == 7 {}');
  assert.equal(additions(old, [...old,...old]).length, 1);
  assert.equal(additions(old, review('if hero == 8 {}')).length, 1);
  assert.equal(additions(old, review('\nif hero == 7 {}')).length, 0);
});
