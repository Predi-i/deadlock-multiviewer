// Audio request evidence only. A GUID and an audience slot identify a request
// in one source, not a speaker lifetime, wave file, heard sample or permission
// to play that event in another slot. Never persist embedded messages or strings.
import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {commands, fields, packet} from './parity-messages.mjs';

const start = 340, stop = 341, params = 343;
const wanted = new Set([start, stop, 342, params, 344, 358]);
const validSlot = n => Number.isSafeInteger(n) && n >= 0 && n < 32;
const validGuid = n => Number.isSafeInteger(n) && n > 0 && n <= 0x7fffffff;

export function decodeAudience(body) {
  const audience = new Set();
  const event = fields(body, (tag, v) => {
    if (tag === 2 && validSlot(v)) audience.add(v);
  });
  return {audience: [...audience], wire: Buffer.isBuffer(event[1]) ? fields(event[1]) : null};
}

export function evidence() {
  const active = new Map();
  const stats = {messages:{}, unmatched:0, noAudience:0, invalid:0, reused:0, evicted:0,
    pairedStops:0, pairedParams:0, sourceIndexes:0};
  return {
    add({id, stamp, audience, wire}) {
      assert(wanted.has(id));
      stats.messages[id] = (stats.messages[id] ?? 0) + 1;
      if (id !== start && id !== stop && id !== params) return;
      if (!wire || !validGuid(wire[1])) {stats.invalid++;return;}
      if (!audience.length) {stats.noAudience++;return;}
      for (const slot of new Set(audience)) {
        assert(validSlot(slot));
        const key = slot + ':' + wire[1];
        const existing = active.get(key);
        if (id === start) {
          if (!Number.isInteger(wire[2])) {stats.invalid++;continue;}
          const sourceIndex = Number.isInteger(wire[3]) && wire[3] >= 0 && wire[3] < 16384 ? wire[3] : null;
          if (sourceIndex !== null) stats.sourceIndexes++;
          if (existing) {stats.reused++;active.delete(key);}
          if (active.size >= 32768) {
            active.delete(active.keys().next().value);
            stats.evicted++;
          }
          active.set(key,{stamp, sourceIndex, resource:wire[2].toString(16).padStart(8,'0')});
        } else if (!existing) {
          stats.unmatched++;
        } else if (id === stop) {
          stats.firstStop ??= {slot, ...existing, stop:stamp};
          stats.pairedStops++;
          active.delete(key);
        } else if (Buffer.isBuffer(wire[5]) && wire[5].length) {
          stats.firstParams ??= {slot, ...existing, params:stamp};
          stats.pairedParams++;
        } else stats.invalid++;
      }
    },
    finish() {return {...stats, pendingRequests:active.size};},
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [file, through] = process.argv.slice(2);
  assert(through && Number.isSafeInteger(+through) && +through > 0, 'usage: node tools/parity-sounds.mjs input.bin last_tick');
  const result = evidence(), meta = {};
  let ordinal = 0;
  for (const {cmd,tick,data} of commands(file,+through,meta)) {
    if (cmd !== 7 && cmd !== 8) continue;
    const bytes = file.endsWith('.bin') ? data : fields(data)[3];
    assert(bytes);
    packet(bytes,wanted,(id,order,wire,raw) => {
      if (!wire) return;
      result.add({id, stamp:{tick,packet:ordinal,order}, ...decodeAudience(raw)});
    });
    ordinal++;
  }
  console.log(JSON.stringify({scannedPackets:ordinal, ...result.finish()}));
}
