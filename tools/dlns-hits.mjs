// Retain the indices needed to disambiguate pressure on the current camera.
import {join} from 'node:path';
import {writeFileSync} from 'node:fs';
import {commands, packet, fields} from './parity-messages.mjs';

const [root, ...matches] = process.argv.slice(2);
if (!root || !matches.length || matches.some(m => !/^\d+$/.test(m))) {
  throw new Error('Usage: node tools/dlns-hits.mjs <input-dir> <match-id> ...');
}
for (const match of matches) {
  const ticks = [], wanted = new Set([300]);
  for (const {cmd, tick, data} of commands(join(root, match + '.dem'), 2147483647, {})) {
    if (cmd !== 7 && cmd !== 8) continue;
    const bytes = fields(data)[3];
    if (!bytes) continue;
    packet(bytes, wanted, (_id, _order, f) => {
      if (f && f[1] > 0 && f[1] < 0x80000000 && f[6] > 0 && f[6] < 16383
          && f[8] > 0 && f[8] < 16383 && f[6] !== f[8] && f[11] > 0) {
        ticks.push([tick, f[8], f[6], f[1], f[11]]);
      }
    });
  }
  writeFileSync(join(root, match + '.hits'), JSON.stringify(ticks));
  console.log(match, ticks.length);
}
