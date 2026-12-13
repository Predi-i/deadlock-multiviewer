// Index the extractor's --reference-trace only (no sampled origins).
// This is an index-lifetime audit, not a simulator: release closes a control
// address, not necessarily the child effects or their visible endcaps.
import assert from 'node:assert/strict';
import {createReadStream, readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createInterface} from 'node:readline';

export function selectors({source, expected, kinds}) {
  assert(/^[a-f0-9]{64}$/.test(source), 'need a source digest');
  assert(Number.isSafeInteger(expected) && expected > 0);
  const known = new Map();
  for (const action of ['create', 'destroy', 'release', 'update', 'group', 'other']) {
    assert(Array.isArray(kinds[action]) && (kinds[action].length || ['group', 'other'].includes(action)));
    for (const wire of kinds[action]) {
      assert(Number.isSafeInteger(wire) && wire >= 0 && !known.has(wire), 'ambiguous PM schema');
      known.set(wire, action);
    }
  }
  const slots = new Map(), graphs = new Map(), unknown = new Map();
  let events = 0, last = -Infinity, creates = 0, stops = 0, releases = 0;
  let reused = 0, orphans = 0, afterRelease = 0, groupRequests = 0;
  // Only a bounded set of recently released addresses is needed to
  // distinguish late traffic from an altogether unobserved lifetime.
  const retired = new Set();
  function end(index, type, stamp) {
    const item = slots.get(index);
    const graph = graphs.get(item.resource);
    if (!item.end) {
      item.end = {...stamp, type};
      graph.live--;
      const duration = stamp.tick - item.start.tick;
      if (type !== 'reused' && duration < graph.minObserved) {
        graph.shortest = item;
        graph.minObserved = duration;
      }
    }
    if (type !== 'stop') slots.delete(index);
  }
  return {
    add(row) {
      assert(events < expected && Number.isInteger(row.tick) && Number.isInteger(row.index) &&
        row.index >= 0 && Number.isInteger(row.kind), 'bad event');
      assert(row.tick >= last, 'new segment or out-of-order trace');
      last = row.tick;
      const stamp = {tick: row.tick, pmOrder: events++};
      const index = row.index;
      const type = known.get(row.kind);
      if (!type) {
        unknown.set(row.kind, (unknown.get(row.kind) ?? 0) + 1);
        assert(unknown.size <= 1024, 'unknown schema bound');
        return;
      }
      if (type === 'group') { groupRequests++; return; }
      if (type === 'other') return;
      if (type === 'create') {
        assert(row.create && /^[a-f0-9]{16}$/.test(row.create.id), 'missing resource');
        if (slots.has(index)) {
          reused++;
          end(index, 'reused', stamp);
        }
        retired.delete(index);
        const resource = row.create.id;
        const owner = row.create.owner ?? null;
        assert(owner === null || (Number.isSafeInteger(owner) && owner >= 0 && owner <= 0xffffffff));
        const full = owner !== null && owner >= 16384 && owner < 0xffffff;
        const item = {resource, index, owner, serial: full ? owner >>> 14 : null, start: stamp};
        if (!graphs.has(resource)) {
          graphs.set(resource, {creates: 0, first: item, live: 0, peak: 0, minObserved: Infinity});
        }
        const graph = graphs.get(resource);
        if (graph.creates) graph.repeated ??= item;
        if (graph.live) graph.overlap ??= item;
        graph.creates++;
        graph.peak = Math.max(graph.peak, ++graph.live);
        creates++;
        slots.set(index, item);
        assert(slots.size <= 131072 && graphs.size <= 65536, 'index bound');
        return;
      }
      const item = slots.get(index);
      if (!item) {
        if (retired.has(index)) afterRelease++;
        else orphans++;
        return;
      }
      if (type === 'release') {
        releases++;
        end(index, 'release', stamp);
        if (retired.size >= 8192) retired.delete(retired.values().next().value);
        retired.add(index);
      } else if (type === 'destroy') {
        assert(typeof row.destroy?.immediate === 'boolean', 'wrong trace format');
        if (item.end) return;
        stops++;
        item.immediate = row.destroy.immediate;
        const graph = graphs.get(item.resource);
        if (item.immediate) graph.immediateStop ??= item;
        else graph.softStop ??= item;
        end(index, 'stop', stamp);
      } else if (row.binding && row.binding.point === 0) {
        // CP0 may identify a different entity than the create owner.
        item.firstBinding ??= {handle: row.binding.handle, ...stamp};
      }
    },
    finish() {
      assert.equal(events, expected, 'truncated trace');
      assert(creates > 0, 'no starts or unsupported schema');
      const resources = {};
      for (const [id, {minObserved, ...entry}] of graphs) resources[id] = entry;
      return {source, events, creates, stops, releases, reused, orphans, afterRelease,
        groupRequests, unknown: Object.fromEntries(unknown), openIndices: slots.size, resources};
    },
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [trace, schema, statusFile] = process.argv.slice(2);
  assert(statusFile, 'usage: node tools/parity-fixtures.mjs events.ndjson kinds.json status.json');
  const status = JSON.parse(readFileSync(statusFile, 'utf8'));
  assert(status.ok);
  const expected = status.results.find(x => x.stage === 'audit-particles' && x.validated)?.counts.events;
  const scan = selectors({source: status.source, expected, kinds: JSON.parse(readFileSync(schema, 'utf8'))});
  const lines = createInterface({input: createReadStream(trace), crlfDelay: Infinity});
  for await (const line of lines) {
    assert(line.length <= 1048576, 'oversize trace record');
    scan.add(JSON.parse(line));
  }
  console.log(JSON.stringify(scan.finish()));
}
