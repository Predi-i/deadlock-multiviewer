import assert from 'node:assert/strict';
import test from 'node:test';
import { legSupportedCloth } from './hero-cloth.mjs';

function support(parent, rows, { visible = true, incomplete = false } = {}) {
  const nodes = [
    { name: parent, children: [1, 2, 3, 4] }, { name: '$cloth_1' },
    { name: 'leg_upper_R' }, { name: 'leg_upper_L_TWIST1' }, { name: 'pelvis' },
    { skin: 0, mesh: 0 },
  ];
  const skins = [{ joints: [4, 3, 2, 1] }];
  const attributes = { JOINTS_0: 0, WEIGHTS_0: 1, JOINTS_1: 2 };
  if (!incomplete) attributes.WEIGHTS_1 = 3;
  const inputs = [
    rows.map(() => [3]), rows.map(() => [0.4]),
    rows, rows.map((r) => r.map(() => 0.6 / r.length)),
  ];
  return [...legSupportedCloth(nodes, skins, [{ primitives: [{ attributes }] }], [visible],
    (index) => ({ accessor: { count: rows.length }, value: (i, c) => inputs[index][i][c] ?? 0 }))];
}

test('independent left and right skin support survives rig renames', () => {
  for (const parent of ['bebop', 'renamed-root']) {
    assert.deepEqual(support(parent, [[1], [2], [0], [1, 0], [2, 0]]), [0]);
    assert.deepEqual(support(parent, [[1], [2], [0], [0], [0]]), []);
  }
});

test('one-sided, ambiguous, missing or hidden bindings cannot split hanging cloth', () => {
  for (const rows of [[], [[2]], [[1, 2]], [[1, 0], [2, 0]], [[1], [2], [0], [0]], [[1], [9]]]) {
    assert.deepEqual(support('bebop', rows), []);
  }
  assert.deepEqual(support('other', [[1], [2]], { visible: false }), []);
  assert.deepEqual(support('other', [[1], [2]], { incomplete: true }), []);
});
