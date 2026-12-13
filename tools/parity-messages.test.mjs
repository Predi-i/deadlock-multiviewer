import assert from 'node:assert/strict';
import test from 'node:test';
import {census, fields, inflate, packet} from './parity-messages.mjs';

test('fields keep exact unsigned IDs and never invent a value for a missing tag', () => {
  const row = fields(Buffer.from('09ffaafffffffffffe10ff01', 'hex'));
  assert.equal(row[1], 'feffffffffffaaff');
  assert.equal(row[2], 255);
  assert.equal(row[3], undefined);
});

test('literal and overlapping copy decode exactly; bad offsets and lengths stop', () => {
  assert.equal(inflate(Buffer.from([5, 0, 97, 1, 1])).toString(), 'aaaaa');
  for (const data of [[5, 0, 97, 1, 3], [3, 0, 97], [2, 8, 1, 2, 3]]) {
    assert.throws(() => inflate(Buffer.from(data)));
  }
});

test('missing input and malformed packet cannot count as absence', () => {
  assert.throws(() => census('missing-fixture.dem', new Set([145])), /ENOENT/);
  assert.throws(() => fields(Buffer.from([10, 4, 1])));
  assert.throws(() => packet(Buffer.from([0x41, 0]), new Set([1]), () => {}), /truncated/);
});

test('ordered non-byte-aligned messages skip unselected bodies and count the chosen one', () => {
  const bits = [];
  const append = (value, n) => {
    for (let i = 0; i < n; i++) bits.push((value >>> i) & 1);
  };
  append(1, 6);
  append(1, 8);
  append(255, 8);
  append(17, 6);
  append(9, 4);
  append(2, 8);
  append(8, 8);
  append(9, 8);
  const bytes = Buffer.alloc(Math.ceil(bits.length / 8));
  bits.forEach((v, i) => { bytes[i >> 3] |= v << (i & 7); });
  const result = [];
  packet(bytes, new Set([145]), (id, order, p) => result.push([id, order, p?.[1]]));
  assert.deepEqual(result, [[1, 0, undefined], [145, 1, 9]]);
});
