// Read-only Source 2 message census. Count packet and signon traffic once;
// a seek snapshot (DEM_FullPacket) is not another activation. Never retain
// message bodies, player names, account IDs, UI strings or chat.
import assert from 'node:assert/strict';
import {closeSync, fstatSync, openSync, readFileSync, readSync} from 'node:fs';
import {basename, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {inventory} from './parity-plan.mjs';

const MAX = 64 * 1024 * 1024;
const read = bytes => {
  let pos = 0;
  function take(n) {
    assert(Number.isSafeInteger(n) && n >= 0 && pos + n <= bytes.length, 'truncated payload');
    const start = pos;
    pos += n;
    return bytes.subarray(start, pos);
  }
  function variable() {
    let n = 0, scale = 1;
    for (let i = 0; i < 10; i++) {
      const c = bytes[pos++];
      assert(c !== undefined && (i !== 9 || c <= 1), 'invalid varint');
      n += scale * (c & 127);
      if (!(c & 128)) return Number.isSafeInteger(n) ? n : null;
      scale *= 128;
    }
  }
  return {take, variable, get remaining() { return bytes.length - pos; }};
};

// Only the first value of a repeated numeric field is used for selectors.
// Counts are messages containing that tag, never occurrences of the value.
export function fields(bytes, visit) {
  const b = read(bytes), result = Object.create(null);
  while (b.remaining) {
    const key = b.variable();
    assert(key >= 8 && key <= 0xffffffff, 'invalid protobuf key');
    const tag = key >>> 3;
    let value;
    switch (key & 7) {
      case 0: value = b.variable(); break;
      case 1: value = b.take(8).readBigUInt64LE().toString(16).padStart(16, '0'); break;
      case 2: value = b.take(b.variable()); break;
      case 5: value = b.take(4).readUInt32LE(); break;
      default: throw Error('unsupported wire type');
    }
    visit?.(tag, value);
    result[tag] ??= value;
  }
  return result;
}

export function inflate(bytes) {
  const b = read(bytes);
  const size = b.variable();
  assert(size > 0 && size <= MAX, 'invalid Snappy length');
  const out = Buffer.alloc(size);
  let pos = 0;
  while (b.remaining) {
    const h = b.take(1)[0], type = h & 3, n = h >> 2;
    if (!type) {
      const len = 1 + (n < 60 ? n : b.take(n - 59).readUIntLE(0, n - 59));
      assert(pos + len <= size, 'invalid literal');
      b.take(len).copy(out, pos);
      pos += len;
    } else {
      const width = type === 2 ? 2 : 4;
      const back = type === 1 ? ((h & 224) << 3) + b.take(1)[0] : b.take(width).readUIntLE(0, width);
      const len = type === 1 ? (n & 7) + 4 : n + 1;
      assert(back > 0 && back <= pos && pos + len <= size, 'invalid copy');
      for (let i = 0; i < len; i++, pos++) out[pos] = out[pos - back];
    }
  }
  assert.equal(pos, size, 'truncated Snappy stream');
  return out;
}

export function packet(bytes, wanted, consume) {
  let pos = 0, order = 0;
  function bits(n) {
    assert(pos + n <= bytes.length * 8, 'truncated bit field');
    const i = pos >> 3, shift = pos & 7;
    const word = bytes[i] | bytes[i + 1] << 8 | bytes[i + 2] << 16 | bytes[i + 3] << 24;
    let result = word >>> shift;
    if (n + shift > 32) result |= bytes[i + 4] << (32 - shift);
    pos += n;
    return result & ((1 << n) - 1);
  }
  while (bytes.length * 8 - pos >= 14) {
    const word = bits(6);
    const id = ((word & 15) | (bits([0, 4, 8, 28][word >> 4]) << 4)) >>> 0;
    let len = 0;
    for (let shift = 0; ; shift += 7) {
      assert(shift < 35, 'invalid packet length');
      const c = bits(8);
      len += (c & 127) * 2 ** shift;
      if (!(c & 128)) break;
    }
    assert(len <= MAX && pos + 8 * len <= bytes.length * 8, 'truncated packet');
    if (wanted.has(id)) {
      const part = Buffer.alloc(len);
      for (let i = 0; i < len; i++) part[i] = bits(8);
      consume(id, order, fields(part), part);
    } else {
      pos += 8 * len;
      consume(id, order, null);
    }
    order++;
  }
}

export function* commands(path, through, meta) {
  const broadcast = path.endsWith('.bin');
  assert(broadcast || path.endsWith('.dem'), 'expected .dem or .bin');
  const fd = openSync(path, 'r');
  try {
    let pos = broadcast ? 0 : 16;
    const size = fstatSync(fd).size, header = Buffer.alloc(24);
    if (!broadcast) {
      assert(readSync(fd, header, 0, 16, 0) === 16 &&
        header.toString('ascii', 0, 7) === 'PBDEMS2', 'invalid replay header');
    }
    while (pos < size) {
      const got = readSync(fd, header, 0, header.length, pos);
      assert(got > 0 && (!broadcast || got >= 10), 'truncated header');
      const b = read(header.subarray(0, got));
      const cmd = broadcast ? header[0] : b.variable();
      const tick = broadcast ? header.readInt32LE(1) : b.variable() | 0;
      const len = broadcast ? header.readUInt32LE(6) : b.variable();
      pos += broadcast ? 10 : got - b.remaining;
      assert(Number.isInteger(cmd) && Number.isSafeInteger(len) && pos + len <= size, 'truncated command');
      if (tick > through) {
        meta.prefix = true;
        break;
      }
      const offset = pos;
      pos += len;
      if (![1, 5, 7, 8].includes(cmd & 63)) continue;
      assert(len <= MAX, 'oversize command');
      const data = Buffer.alloc(len);
      assert.equal(readSync(fd, data, 0, len, offset), len);
      yield {cmd: cmd & 63, tick, data: cmd & 64 ? inflate(data) : data};
    }
  } finally {
    closeSync(fd);
  }
}

export function catalog(html) {
  const rows = [...inventory(html).values()].flat().filter(row => row.id.startsWith('message-'));
  const wanted = new Set([145, 500, ...rows.map(row => Number(row.key.split(' ')[1]))]);
  assert.equal(wanted.size, 81);
  return wanted;
}

export function census(file, wanted, through = 0x7fffffff) {
  const name = basename(file);
  const report = {name: /^(\d+\.dem|broadcast\.bin)$/.test(name) ? name : 'redacted',
    through, build: null, patch: null, prefix: false, classes: {}, ids: {}, other: {}, pmKinds: {},
    packetCommands: 0, lastPacketCommandTick: null,
    abilityKeys: Object.create(null), notifications: Object.create(null),
    sounds: {withSource: 0, matchedStop: 0, unmatchedStop: 0, changed: 0, evicted: 0}};
  for (const id of wanted) report.ids[id] = {count: 0, fields: {}};
  const sounds = new Map();
  let ordinal = 0;
  for (const {cmd, tick, data} of commands(file, through, report)) {
    if (cmd === 1) {
      const header = fields(data);
      for (const [k, tag] of [['build', 13], ['patch', 2]]) {
        if (Number.isInteger(header[tag])) report[k] = header[tag];
      }
    } else if (cmd === 5) {
      fields(data, (tag, row) => {
        if (tag !== 1) return;
        const h = fields(row), name = h[2]?.toString();
        if (Number.isInteger(h[1]) && /^[A-Za-z0-9_]{1,200}$/.test(name ?? '')) report.classes[h[1]] = name;
      });
    } else {
      report.packetCommands++;
      report.lastPacketCommandTick = tick;
      const bytes = file.endsWith('.bin') ? data : fields(data)[3];
      if (!bytes) continue;
      report.lastTick = tick;
      packet(bytes, wanted, (id, order, msg) => {
        if (!msg) {
          report.other[id] = (report.other[id] ?? 0) + 1;
          return;
        }
        const item = report.ids[id];
        const stamp = {tick, packet: ordinal, order};
        item.first ??= stamp;
        item.last = stamp;
        item.count++;
        for (const k in msg) item.fields[k] = (item.fields[k] ?? 0) + 1;
        if (id === 145 && Number.isInteger(msg[1])) {
          report.pmKinds[msg[1]] = (report.pmKinds[msg[1]] ?? 0) + 1;
        }
        if (id === 365 && Buffer.isBuffer(msg[3])) {
          const key = msg[3].toString();
          if (/^[A-Za-z0-9_]{1,160}$/.test(key)) {
            report.abilityKeys[key] = (report.abilityKeys[key] ?? 0) + 1;
          }
        }
        if (id === 338) {
          const serials = [msg[1], msg[2]].every(v => Number.isInteger(v) && v >= 16384 && v < 0xffffff);
          const fresh = msg[5] === 0 ? 'no' : msg[5] === 1 ? 'yes' : 'unknown';
          const stun = msg[4] == null ? 'unknown' : String(!!(msg[4] & 1));
          const key = 'serials=' + serials + ';refresh=' + fresh + ';stun=' + stun;
          report.notifications[key] = (report.notifications[key] ?? 0) + 1;
        }
        // Participant lists can be partial. A GUID pair only establishes
        // ordered requests, not audibility or termination at every listener.
        if ([340, 341, 343].includes(id) && Buffer.isBuffer(msg[1])) {
          const event = fields(msg[1]), guid = event[1];
          if (!Number.isInteger(guid)) return;
          const s = report.sounds;
          if (id === 340) {
            if (Number.isInteger(event[3])) s.withSource++;
            sounds.delete(guid);
            if (sounds.size >= 8192) {
              sounds.delete(sounds.keys().next().value);
              s.evicted++;
            }
            sounds.set(guid, stamp);
          } else if (id === 341) {
            if (sounds.has(guid)) {
              s.firstPair ??= [sounds.get(guid), stamp];
              s.matchedStop++;
              sounds.delete(guid);
            } else s.unmatchedStop++;
          } else if (sounds.has(guid) && event[5]?.length) s.changed++;
        }
      });
      ordinal++;
    }
  }
  assert(ordinal > 0 && Object.values(report.ids).some(x => x.count), 'no selected packets');
  return report;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [audit, ...files] = process.argv.slice(2);
  assert(files.length, 'usage: node tools/parity-messages.mjs Deadlock-6913.html <inputs...>');
  const wanted = catalog(readFileSync(audit, 'utf8'));
  for (const file of files) console.log(JSON.stringify(census(file, wanted)));
}
