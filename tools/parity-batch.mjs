// Run an already approved extractor, not a build. Independent wire totals
// prevent a truncated trace or an older extractor's early exit passing as a
// complete run. A report is an extraction check, never a rendering result.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {createReadStream, mkdirSync, readFileSync, statSync, writeFileSync} from 'node:fs';
import {basename, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const maxLine = 1024 * 1024;
const maxAggregate = 64 * maxLine;
const key = s => /^[0-9a-f]{16}$/.test(s);
const positive = x => Number.isSafeInteger(x) && x > 0;
const digest = async file => {
  const sha = createHash('sha256');
  for await (const chunk of createReadStream(file)) sha.update(chunk);
  return sha.digest('hex');
};

function aggregate(file) {
  const n = statSync(file).size;
  assert(n && n <= maxAggregate, 'missing, empty or oversized report');
  return JSON.parse(readFileSync(file, 'utf8'));
}

async function rows(file, consume) {
  let left = '', count = 0;
  for await (const chunk of createReadStream(file, {encoding: 'utf8'})) {
    const lines = (left + chunk).split('\n');
    left = lines.pop();
    assert(left.length <= maxLine, 'oversized trace');
    for (const line of lines) {
      assert(line.length && line.length <= maxLine, 'malformed row');
      consume(JSON.parse(line), count++);
    }
  }
  assert(!left && count, 'empty or truncated trace');
  return count;
}

export function jobs(file, out, first, last) {
  const path = name => join(out, name);
  return [
    ['audit-particles', file, path('particles.json'), '--reference-trace', path('events.ndjson')],
    ['audit-projectiles', path('projectiles.json'), file],
    ['audit-world', file, path('world.json')],
    ['audit-animation', file, path('animation.ndjson'), String(first), String(last)],
    ['audit-pickups', path('pickups.json'), file],
  ];
}

export async function inspect([job, a, b, opt, trace], expected) {
  switch (job) {
    case 'audit-particles': {
      const report = aggregate(b);
      assert.equal(report.undecodable_messages, 0, 'malformed PM bodies');
      assert.equal(report.creates_without_resource, 0, 'CREATE without graph');
      const resources = Object.entries(report.resources);
      assert(resources.length && resources.every(([id, x]) => key(id) && positive(x.creates)), 'bad resources');
      assert(positive(expected) && report.particle_messages === expected, 'PM count differs from wire');
      let creates = 0;
      const events = await rows(trace, row => {
        assert(Number.isInteger(row.tick) && Number.isInteger(row.index) && Number.isInteger(row.kind), 'bad PM event');
        if (row.create) {
          assert(Object.hasOwn(report.resources, row.create.id), 'unreported create');
          creates++;
        }
      });
      assert.equal(events, expected, 'partial trace');
      assert.equal(creates, resources.reduce((s, [, r]) => s + r.creates, 0), 'partial create coverage');
      return {events, creates, resources: resources.length};
    }
    case 'audit-animation': {
      const changes = await rows(b, row => {
        assert(Number.isInteger(row.tick) && row.tick >= +opt && row.tick <= +trace &&
          Number.isInteger(row.pawn) && row.pawn >= 0 &&
          Number.isInteger(row.serial) && row.serial >= 0 && key(row.graph_id) &&
          Number.isInteger(row.algorithm) && Number.isInteger(row.version) &&
          Array.isArray(row.topology) && Array.isArray(row.dynamic) &&
          row.topology.length + row.dynamic.length > 0 &&
          row.topology.every(x => Number.isInteger(x) && x >= 0 && x <= 255) &&
          row.dynamic.every(x => Number.isInteger(x) && x >= 0 && x <= 255), 'bad animation sample');
      });
      return {changes};
    }
    case 'audit-world':
    case 'audit-projectiles': {
      const samples = aggregate(job === 'audit-world' ? b : a);
      assert(Array.isArray(samples) && samples.length, 'no entity observations');
      let observations = 0;
      for (const {class: cls, observation} of samples) {
        const {enters, updates, deletes} = observation;
        assert(cls && [enters, updates, deletes].every(n => Number.isSafeInteger(n) && n >= 0));
        observations += enters + updates + deletes;
      }
      assert(positive(observations));
      return {classes: new Set(samples.map(x => x.class)).size, observations};
    }
    case 'audit-pickups': {
      const report = aggregate(a)[b];
      assert(report && Object.keys(report.observed).length, 'no pickups');
      return {classes: Object.keys(report.observed).length};
    }
    default: throw Error('unknown audit');
  }
}

export async function batch({binary, file, out, first, last, census, execute = spawnSync}) {
  assert(Number.isInteger(first) && Number.isInteger(last) && first <= last &&
    first >= 0 && last <= 0x7fffffff, 'invalid bounds');
  assert(/\.(?:dem|bin)$/.test(file) && statSync(file).isFile(), 'missing recording');
  assert(statSync(binary).isFile(), 'missing executable');
  mkdirSync(out); // Deliberately refuse to mix earlier results with fresh output.
  const source = await digest(file);
  const exe = await digest(binary);
  const report = {source, exe, first, last, ok: false, results: []};
  const save = () => writeFileSync(join(out, 'status.json'), JSON.stringify(report, null, 2) + '\n');
  try {
    const wire = census(file);
    assert(!wire.prefix && positive(wire.ids[145].count), 'incomplete recording');
    report.unselected = wire.other;
    report.absent = Object.keys(wire.ids).filter(id => !wire.ids[id].count);
    writeFileSync(join(out, 'wire.json'), JSON.stringify(wire) + '\n', {flag: 'wx'});
    for (const args of jobs(file, out, first, last)) {
      const step = {stage: args[0], validated: false};
      report.results.push(step);
      const start = performance.now();
      const p = execute(binary, args, {shell: false, windowsHide: true,
        timeout: 900000, maxBuffer: 1024 * 1024, encoding: 'utf8'});
      step.exit = p.status;
      step.ms = Math.round(performance.now() - start);
      if (p.error) throw p.error;
      assert.equal(p.status, 0, args[0] + ' failed, unsupported, or timed out');
      step.counts = await inspect(args, wire.ids[145].count);
      step.validated = true;
      save();
    }
    assert.equal(await digest(file), source, 'recording changed');
    assert.equal(await digest(binary), exe, 'extractor changed');
    report.ok = true;
    return report;
  } finally {
    save();
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [binary, audit, file, out, first, last] = process.argv.slice(2);
  assert(last, 'usage: node tools/parity-batch.mjs extractor audit.html replay outDir first last');
  const {census, catalog} = await import('./parity-messages.mjs');
  const wanted = catalog(readFileSync(audit, 'utf8'));
  const r = await batch({binary: resolve(binary), file: resolve(file), out: resolve(out),
    first: Number(first), last: Number(last), census: file => census(file, wanted)});
  console.log(basename(out), JSON.stringify(r));
}
