// Check encoded geometry only. Presence cannot prove GPU completion, depth
// visibility, the right blend or pixel parity. Input windows are half-open.
// Use a fresh shared DM_CUE_AUDIT_RUN for Grid and Focus on the same input.
import assert from 'node:assert/strict';
import {createReadStream, readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createInterface} from 'node:readline';

const tag = '[DM_PARTICLE_AUDIT] ';
const mask = s => /^0x[0-9a-f]{3}$/.test(s) && Number(s) > 0;
const uint = (x, max = 0xffffffff) =>
  /^(?:0|[1-9]\d*)$/.test(x) && Number.isSafeInteger(+x) && +x <= max;
const instance = id => typeof id === 'string' && /^(?:0|[1-9]\d{0,19})$/.test(id) &&
  BigInt(id) <= 0xffffffffffffffffn;
const resource = id => typeof id === 'string' && /^[a-f0-9]{16}$/.test(id);
const inSequence = (c, view, seq) => {
  const range = c.sequence?.[view];
  return !range || (BigInt(seq) >= BigInt(range[0]) && BigInt(seq) < BigInt(range[1]));
};

export function receipt(line, run, view) {
  const pos = line.indexOf(tag);
  if (pos < 0) return;
  const r = Object.create(null);
  for (const token of line.slice(pos + tag.length).trim().split(/\s+/)) {
    const pair = token.split('=');
    assert(pair.length === 2 && !(pair[0] in r), 'malformed field');
    r[pair[0]] = pair[1];
  }
  assert(!('truncated' in r), 'truncated audit');
  assert(r.run === run && r.view === view, 'mismatched run or view');
  assert(r.encoded === '1' && uint(r.tick, 0x7fffffff) && r.tick === r.pose_tick, 'stale or unencoded pose');
  assert(mask(r.slots), 'empty or invalid mask');
  const slots = Number(r.slots);
  assert(view !== 'Focus' || !(slots & (slots - 1)), 'non-exclusive Focus');
  assert(instance(r.instance) && resource(r.resource), 'invalid instance');
  assert(instance(r.seq) && uint(r.batch), 'missing extraction or batch identity');
  assert(uint(r.subsystem) && uint(r.renderer), 'invalid renderer');
  assert(uint(r.batch_total) && +r.batch_total > 0 &&
    uint(r.count) && +r.count > 0 && uint(r.first) &&
    +r.count + +r.first <= +r.batch_total, 'empty, overflowing or unbounded range');
  assert([r.first, r.count, r.batch_total].every(n => Number(n) % 6 === 0),
    'receipt splits a quad primitive');
  return {...r, tick: +r.tick, slots, count: +r.count};
}

// A source may legitimately have no receipt when occluded. Require a second
// positive control in that case: an empty or truncated log proves nothing.
export function pair({run, cases}) {
  assert(typeof run === 'string' && /^[A-Za-z0-9_-]{8,64}$/.test(run), 'missing unique run id');
  assert(Array.isArray(cases) && cases.length && cases.length <= 2048);
  const names = new Set(), byInstance = new Map(), stats = [];
  let positive = false;
  for (const c of cases) {
    assert(typeof c.name === 'string' && c.name && !names.has(c.name), 'duplicate or unnamed case');
    names.add(c.name);
    assert(instance(c.instance) && resource(c.resource), 'invalid instance selector');
    assert(Number.isInteger(c.from) && Number.isInteger(c.until) && c.from >= 0 &&
      c.from < c.until && c.until <= 0x80000000, 'empty or invalid window');
    assert(c.expect === 'encoded' || c.expect === 'absent', 'unknown expectation');
    positive ||= c.expect === 'encoded';
    if (c.expect === 'absent') {
      assert(Number.isInteger(c.refresh) && c.refresh >= c.from && c.refresh < c.until,
        'specify the actual refreshed tick in each absent window');
    }
    assert(mask(c.slots) && !(Number(c.slots) & (Number(c.slots) - 1)), 'choose one target slot per case');
    for (const field of ['renderer', 'subsystem']) {
      if (field in c) assert(Number.isInteger(c[field]) && uint(c[field]), 'invalid filter');
    }
    if ('sequence' in c) {
      assert(c.sequence && typeof c.sequence === 'object' &&
        Object.keys(c.sequence).length === 2, 'expected sequence ranges for both views');
      for (const view of ['Grid', 'Focus']) {
        const range = c.sequence[view];
        assert(Array.isArray(range) && range.length === 2 && range.every(instance) &&
          BigInt(range[0]) < BigInt(range[1]), 'invalid extraction sequence range');
      }
    }
    const row = {name: c.name, Grid: 0, Focus: 0};
    stats.push(row);
    if (!byInstance.has(c.instance)) byInstance.set(c.instance, []);
    byInstance.get(c.instance).push({c, row});
  }
  assert(positive, 'need an encoded control');
  const totals = {Grid: 0, Focus: 0};
  const extractions = new Map();
  const negatives = cases.filter(c => c.expect === 'absent').map(c => ({c, Grid: false, Focus: false}));
  return {
    add(line, view) {
      assert(Object.hasOwn(totals, view), 'invalid view');
      const r = receipt(line, run, view);
      if (!r) return;
      assert(++totals[view] <= 32768, 'unbounded or concatenated audit');
      const frameKey = view + '/' + r.seq;
      if (!extractions.has(frameKey)) {
        extractions.set(frameKey, {tick: r.tick, slots: r.slots, batches: new Map()});
      }
      const frame = extractions.get(frameKey);
      assert(r.tick === frame.tick, 'one extraction cannot publish several ticks');
      if (view === 'Focus') assert(r.slots === frame.slots, 'Focus changed slot within one extraction');
      if (!frame.batches.has(r.batch)) {
        frame.batches.set(r.batch, {slots: r.slots, total: +r.batch_total, end: 0});
      }
      const batch = frame.batches.get(r.batch);
      assert(r.slots === batch.slots, 'batch changed visible slots within one extraction');
      assert(+r.batch_total === batch.total, 'batch changed index count within one extraction');
      assert(+r.first === batch.end, 'duplicate, overlapping or missing receipt range');
      batch.end = +r.first + r.count;
      for (const neg of negatives) {
        const {c} = neg;
        if (r.tick === c.refresh && (r.slots & Number(c.slots)) &&
          inSequence(c, view, r.seq)) neg[view] = true;
      }
      for (const {c, row} of byInstance.get(r.instance) ?? []) {
        if (r.tick < c.from || r.tick >= c.until || !(r.slots & Number(c.slots)) ||
          !inSequence(c, view, r.seq)) continue;
        if (r.resource !== c.resource) continue;
        if (('renderer' in c && +r.renderer !== c.renderer) ||
          ('subsystem' in c && +r.subsystem !== c.subsystem)) continue;
        assert(c.expect !== 'absent', c.name + ': unexpected ' + view + ' draw at ' + r.tick);
        row[view] += r.count; // Index totals across sampled extractions, not logical onsets.
      }
    },
    finish() {
      for (const frame of extractions.values()) for (const batch of frame.batches.values()) {
        assert(batch.end === batch.total, 'missing final receipt range');
      }
      for (const [i, c] of cases.entries()) {
        if (c.expect === 'encoded') {
          for (const view of ['Grid', 'Focus']) assert(stats[i][view] > 0, c.name + ': no ' + view + ' submission');
        }
      }
      for (const neg of negatives) for (const view of ['Grid', 'Focus']) {
        assert(neg[view], neg.c.name + ': no ' + view + ' refreshed-slot control in absent window');
      }
      return {run, stage: 'encoded', receipts: totals, indexCounts: stats,
        negativeWindowControls: negatives.map(({c, ...result}) => ({name: c.name, ...result}))};
    },
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [config, Grid, Focus] = process.argv.slice(2);
  assert(Focus && resolve(Grid) !== resolve(Focus), 'usage: node tools/parity-receipts.mjs cases.json Grid.log Focus.log');
  const check = pair(JSON.parse(readFileSync(config, 'utf8')));
  for (const [view, file] of Object.entries({Grid, Focus})) {
    const lines = createInterface({input: createReadStream(file), crlfDelay: Infinity});
    for await (const line of lines) check.add(line, view);
  }
  console.log(JSON.stringify(check.finish()));
}
