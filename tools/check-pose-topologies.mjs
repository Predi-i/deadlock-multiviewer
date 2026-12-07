import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';

const arities = new Map([
  [0, 1], [1, 0], [4, 1], [5, 0], [6, 2],
  [7, 2], [8, 2], [9, 2], [11, 1], [12, 0],
]);

function decodeTopology(bytes) {
  let bit = 0;
  const end = bytes.length * 8;
  const read = (width) => {
    if (bit + width > end) throw new Error('truncated topology');
    let value = 0;
    for (let shift = 0; shift < width; shift++, bit++) {
      value |= ((bytes[bit >> 3] >> (bit & 7)) & 1) << shift;
    }
    return value;
  };
  const width = read(4);
  const count = read(width);
  if (!count || 32 - Math.clz32(count) !== width) throw new Error('invalid task count');
  const tasks = [];
  for (let index = 0; index < count; index++) {
    const type = read(4);
    const arity = arities.get(type);
    if (arity === undefined) throw new Error(`unverified task type ${type}`);
    const inputs = [];
    for (let input = 0; input < arity; input++) {
      const dependency = read(width);
      if (dependency >= index) throw new Error('dependency does not refer to an earlier task');
      inputs.push(dependency);
    }
    tasks.push([type, inputs]);
  }
  const padding = end - bit;
  if (padding >= 8 || read(padding) !== 0) throw new Error('unexpected trailing bits');
  return tasks;
}

if (process.argv.length < 3) throw new Error('Usage: node tools/check-pose-topologies.mjs <audit.ndjson> [...]');
for (const path of process.argv.slice(2)) {
  const topologies = new Map();
  let rows = 0;
  let skipped = 0;
  for await (const line of createInterface({ input: createReadStream(path), crlfDelay: Infinity })) {
    if (!line.trim()) continue;
    const { algorithm, version, topology, tick, pawn } = JSON.parse(line);
    if (algorithm !== 2 || version !== 3) {
      skipped++;
      continue;
    }
    if (!Array.isArray(topology) || topology.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) {
      throw new Error(`${path}, tick ${tick}, pawn ${pawn}: invalid topology bytes`);
    }
    const key = Buffer.from(topology).toString('hex');
    if (!topologies.has(key)) {
      try {
        topologies.set(key, decodeTopology(topology));
      } catch (error) {
        throw new Error(`${path}, tick ${tick}, pawn ${pawn}: ${error.message}`, { cause: error });
      }
    }
    rows++;
  }
  console.log(`${path}: ${rows} v3 rows, ${topologies.size} distinct topologies, ${skipped} rows from other versions`);
}
