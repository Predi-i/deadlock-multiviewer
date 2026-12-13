import { inspectActorEvents } from './actor-events.mjs';
import * as wire from './parity-messages.mjs';

const [path, through] = process.argv.slice(2);
if (!path || !/^\d+$/.test(through)) {
  throw Error('Usage: node tools/audit-actor-events.mjs recording.dem throughTick');
}
console.log(JSON.stringify(inspectActorEvents(path, Number(through), wire)));
