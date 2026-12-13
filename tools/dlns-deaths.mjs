// Extract only HeroKilled timing and entity indices. No chat or player names.
import {join} from 'node:path';
import {writeFileSync} from 'node:fs';
import {commands, packet, fields} from './parity-messages.mjs';

const [root, ...matches] = process.argv.slice(2);
if (!root || !matches.length || matches.some(m => !/^\d+$/.test(m))) {
  throw new Error('Usage: node tools/dlns-deaths.mjs <input-dir> <match-id> ...');
}
for (const match of matches) {
  const ticks = [], wanted = new Set([319]);
  for (const {cmd, tick, data} of commands(join(root, match + '.dem'), 2147483647, {})) {
    if (cmd !== 7 && cmd !== 8) continue;
    const bytes = fields(data)[3];
    if (!bytes) continue;
    packet(bytes, wanted, (_id, _order, f) => {
      if (f) ticks.push([tick, f[1], f[3]]);
    });
  }
  writeFileSync(join(root, match + '.kills'), JSON.stringify(ticks));
  console.log(match, ticks.length);
}
