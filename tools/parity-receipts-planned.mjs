
import assert from 'node:assert/strict';
import {pair,receipt} from './parity-receipts.mjs';
import {createHash} from 'node:crypto';
import {readFileSync,createReadStream,statSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {resolve} from 'node:path';
import {createInterface} from 'node:readline';

const VIEWS = ['Grid','Focus'];
const u32 = n => Number.isInteger(n) && n >= 0 && n <= 0xffffffff;
const id = s => typeof s === 'string' && /^(?:0|[1-9]\d{0,19})$/.test(s) && BigInt(s) <= 0xffffffffffffffffn;
const reasons = new Set(['not-current','not-visible','budget','empty-geometry','prepare-skip']);
const key = (view,seq,batch) => JSON.stringify([view,seq,batch]);

// Development-only contract. A plan must be independently captured before
// receipt writing; synthesizing it from surviving receipts defeats coverage.
// The ordinary "pair" validator still owns contiguous per-instance partition
// validation. This adds inventory across *entire* prepare/extract omissions.
export function pairWithInventory(config, plan, frozenCaptureId) {
  assert(/^[a-f0-9]{64}$/.test(frozenCaptureId), 'missing upstream capture id');
  assert(config.run === plan.run && plan.captureId === frozenCaptureId, 'unexpected plan capture');
  assert(Array.isArray(plan.decisions) && plan.decisions.length > 0 && plan.decisions.length <= 32768,
    'empty or oversized plan');
  const entries = new Map(), seen = new Set(), views = new Set(), summaries = {};
  const paired = pair(config);
  for (const e of plan.decisions) {
    assert(VIEWS.includes(e.view) && id(e.seq) && u32(e.batch) && u32(e.tick) && e.tick <= 0x7fffffff,
      'invalid upstream batch identity');
    assert(Number.isInteger(e.slots) && e.slots > 0 && e.slots <= 4095 &&
      (e.view !== 'Focus' || (e.slots & (e.slots - 1)) === 0), 'invalid upstream slots');
    if(e.status === 'expect-encoded') {
      assert(u32(e.total) && e.total > 0 && e.total % 6 === 0 && e.reason === undefined, 'invalid expected geometry');
      views.add(e.view);
    } else {
      assert(e.status === 'skip' && reasons.has(e.reason) && e.total === 0, 'unknown skipped reason');
      summaries[e.reason] = (summaries[e.reason] ?? 0) + 1;
    }
    const token = key(e.view,e.seq,e.batch);
    assert(!entries.has(token), 'duplicate upstream batch decision');
    entries.set(token,{...e});
  }
  assert(views.size === 2, 'missing upstream positive control in one view');
  return {
    add(line, view) {
      assert(VIEWS.includes(view), 'invalid view');
      const row = receipt(line, config.run, view);
      if (!row) return;
      const token = key(view,row.seq,Number(row.batch)), e = entries.get(token);
      assert(e && e.status === 'expect-encoded', 'unplanned or explicitly skipped batch');
      assert(row.tick === e.tick && row.slots === e.slots && Number(row.batch_total) === e.total,
        'stale or different prepared batch result');
      paired.add(line,view);
      seen.add(token);
    },
    finish() {
      const result = paired.finish();
      for (const [token,e] of entries)
        if (e.status === 'expect-encoded') assert(seen.has(token), 'whole planned batch missing: ' + token);
      return {...result, independentPlannedGeometry: seen.size, plannedSkipped: summaries};
    },
  };
}

export {pair};

// Hash binding is necessary but does not certify the producer: this plan
// must come from an independently checked extraction/decision capture.
export function readPinnedPlan(config, bytes) {
  assert(Buffer.isBuffer(bytes) && bytes.length > 0 && bytes.length <= 4 * 1024 * 1024, 'invalid plan bytes');
  assert(/^[a-f0-9]{64}$/.test(config.planSha256), 'missing verified plan SHA');
  assert(createHash('sha256').update(bytes).digest('hex') === config.planSha256, 'plan does not match pinned bytes');
  return pairWithInventory(config, JSON.parse(bytes.toString('utf8')), config.captureId);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [config, plan, Grid, Focus, ...extra] = process.argv.slice(2);
  assert(Focus && !extra.length && new Set([config, plan, Grid, Focus].map(p=>resolve(p))).size === 4,
    'usage: node tools/parity-receipts-planned.mjs config.json prepared.json Grid.log Focus.log');
  const bounded = (p, max) => {
    const stat = statSync(p);
    assert(stat.isFile() && stat.size <= max, 'unbounded or non-file input');
    return p;
  };
  const gate = readPinnedPlan(JSON.parse(readFileSync(bounded(config, 1024 * 1024), 'utf8')),
    readFileSync(bounded(plan, 4 * 1024 * 1024)));
  for (const [view,file] of Object.entries({Grid, Focus})) {
    const lines = createInterface({input:createReadStream(bounded(file, 16 * 1024 * 1024)), crlfDelay:Infinity});
    for await (const line of lines) gate.add(line,view);
  }
  console.log(JSON.stringify(gate.finish()));
}
