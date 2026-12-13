// Join measured counts without treating a declaration as a replay event or
// a decoded graph as a draw. Reuse the pinned ledger validator before counting.
import assert from 'node:assert/strict';
import {createReadStream, readFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {fileURLToPath} from 'node:url';
import {inventory, review} from './parity-plan.mjs';

const counter = () => Object.create(null);
const key = k => typeof k === 'string' && k.length > 0;
const increment = (m, k, n = 1) => { m[k] = (m[k] ?? 0) + n; };
const count = n => Number.isSafeInteger(n) && n >= 0;

export async function summarize({expected, actual, sources, graphs}) {
  const families = counter(), refGraph = new Set(), abilities = counter(), classSources = counter();
  const bySource = [], seenSource = new Set();
  for (const [lane, rows] of expected) {
    const updated = actual.get(lane);
    review(rows, updated);
    for (const row of updated) {
      const family = row.id.split('-')[0];
      const header = families[family] ??= {rows: 0, states: counter(), records: []};
      header.rows++;
      increment(header.states, row.status);
      if (family === 'archive') {
        assert(!refGraph.has(row.key), 'duplicate historical graph path: ' + row.key);
        refGraph.add(row.key);
      }
      if (['hero','development','item','projectile','network','neutral'].includes(family)) {
        header.records.push({id: row.id, key: row.key, task: row.task, evidence: row.evidence, status: row.status});
      }
    }
  }
  assert(sources.length && sources.length <= 32);
  let starts = 0;
  for (const source of sources) {
    assert(/^(?:[0-9]+\.dem|broadcast\.bin)$/.test(source.name) && !seenSource.has(source.name),
      'ambiguous source identity');
    assert(source.prefix === false, 'source census must cover its complete input');
    seenSource.add(source.name);
    const classes = new Set(Object.values(source.classes));
    for (const cls of classes) increment(classSources, cls);
    assert(count(source.pmKinds[0]), 'missing PM CREATE total');
    starts += source.pmKinds[0];
    bySource.push({name: source.name, build: source.build, classes: classes.size, creates: source.pmKinds[0]});
    for (const [a, n] of Object.entries(source.abilityKeys)) {
      assert(/^[a-z0-9_]+$/i.test(a) && count(n));
      increment(abilities, a, n);
    }
  }
  const graphStates = counter(), rendererRoots = counter(), observedGaps = counter();
  let joinedCreates = 0, observedGraphs = 0;
  for await (const graph of graphs) {
    assert(refGraph.delete(graph.key), 'unmatched or duplicate graph: ' + graph.key);
    assert(count(graph.creates) && key(graph.availability), 'invalid graph count');
    increment(graphStates, graph.availability);
    joinedCreates += graph.creates;
    if (graph.creates) observedGraphs++;
    for (const renderer of new Set(graph.renderers)) {
      const r = rendererRoots[renderer] ??= {roots: 0, observedRoots: 0, creates: 0};
      r.roots++;
      r.observedRoots += Number(graph.creates > 0);
      r.creates += graph.creates;
    }
    for (const operation of new Set(graph.direct_gaps)) {
      if (graph.creates) increment(observedGaps, operation, graph.creates);
    }
  }
  assert(!refGraph.size, 'unjoined graph: ' + refGraph.values().next().value);
  assert.equal(joinedCreates, starts, 'recorded CREATE total differs from the graph census');
  return {note: 'Rows overlap. Class and ability counts are sources/notifications, not confirmed casts. Graph use is not simulation or rendering.',
    families, bySource, distinctClasses: Object.keys(classSources).length, classSources,
    abilities, graphStates, observedGraphs, creates: starts, rendererRoots, observedGaps};
}

const ndjson = path => readFileSync(path,'utf8').trim().split(/\r?\n/).map(line => JSON.parse(line));
async function* streamed(path) {
  const stream = createInterface({input:createReadStream(path),crlfDelay:Infinity});
  for await (const line of stream) {
    assert(line.length && line.length <= 1024 * 1024, 'invalid graph row');
    yield JSON.parse(line);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [audit, ledger, sourceFile, graphFile] = process.argv.slice(2);
  assert(graphFile, 'usage: node tools/parity-summary.mjs audit.html ledgerDir sources.ndjson graph.ndjson');
  const expected = inventory(readFileSync(audit,'utf8'));
  const actual = new Map([...expected.keys()].map(lane => [lane, ndjson(join(ledger, lane + '.ndjson'))]));
  const result = await summarize({expected, actual, sources: ndjson(sourceFile), graphs: streamed(graphFile)});
  console.log(JSON.stringify(result));
}
