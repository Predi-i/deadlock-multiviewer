import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { detectChildCycles, inspectMaterial, inspectNode, resourceId, summarizeRoot } from './catalog-inspection.mjs';
import { inspectTrace, mergeObservations } from './replay-evidence.mjs';

const argv = process.argv.slice(2);
const [compiled, manifestFile, referenceFile, nativeReport, output, ...options] = argv;
if (!output || options.length % 2 !== 0) {
  throw new Error('Usage: node audit-catalog.mjs <compiled-dir> <manifest.json> <reference.json> <native-report.json> <new-output-dir> [--observations label=report.json]... [--trace label=commands.ndjson]...');
}
const inputs = { '--observations': new Map(), '--trace': new Map() };
for (let index = 0; index < options.length; index += 2) {
  const kind = options[index];
  const token = options[index + 1];
  const split = token.indexOf('=');
  const label = token.slice(0, split);
  if (!Object.hasOwn(inputs, kind) || split < 1 || split === token.length - 1 || !/^[a-zA-Z0-9_-]+$/.test(label) || inputs[kind].has(label)) {
    throw new Error(`Invalid option ${kind} ${token}`);
  }
  inputs[kind].set(label, token.slice(split + 1));
}

const read = (file) => JSON.parse(readFileSync(file, 'utf8').replace(/^\uFEFF/, ''));
const hash = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const manifest = read(manifestFile);
const reference = read(referenceFile);
const native = read(nativeReport);
const { assets, authored_roots: authored } = manifest;
const rootPaths = Object.keys(assets).filter((path) => path.endsWith('.vpcf'));
const referencePaths = Object.keys(reference.graph_inventory);
if (rootPaths.length !== manifest.catalog_paths || referencePaths.length !== rootPaths.length ||
    rootPaths.some((path) => !Object.hasOwn(reference.graph_inventory, path))) {
  throw new Error('The manifest and reference inventory must cover the same complete archive set.');
}
const readCompiled = (path) => {
  if (path.split('/').some((part) => !/^[a-z0-9_.-]+$/i.test(part) || part.endsWith('.'))) throw new Error(`Invalid archive resource path ${path}`);
  return read(join(compiled, `${path}.json`));
};

const nodes = new Map();
const materials = new Map();
const failures = {};
const idToPath = new Map();
for (const path of rootPaths) {
  const id = resourceId(path);
  if (idToPath.has(id)) throw new Error(`Canonical resource ID collision at ${path}`);
  idToPath.set(id, path);
  try {
    const upgraded = reference.graph_inventory[path];
    if (upgraded.error) throw new Error(upgraded.error);
    nodes.set(path, inspectNode(readCompiled(path), upgraded));
  } catch (error) { failures[path] = error.message; }
}
for (const path of Object.keys(assets).filter((path) => path.endsWith('.vmat'))) {
  try { materials.set(path, inspectMaterial(readCompiled(path))); }
  catch (error) { failures[path] = error.message; }
}
const observations = new Map([...inputs['--observations']].map(([label, path]) => [label, read(path)]));
const evidence = mergeObservations(observations);
const traceEvidence = {};
for (const [label, path] of inputs['--trace']) traceEvidence[label] = await inspectTrace(path, idToPath);

const sections = ['archive', 'authored', 'observed'];
const init = () => ({ roots: 0, creates: 0, nativeWithLayers: 0, nativeWithReportedOmissions: 0,
  nativeWithoutReportedOmissions: 0, gates: {}, features: {}, renderers: {}, providers: {}, mappings: {}, operations: {}, unregistered: {}, shaders: {}, dependencyKinds: {} });
const overview = Object.fromEntries(sections.map((key) => [key, init()]));
const rootIndex = {};
const increase = (table, key, creates) => {
  const row = table[key] ??= { roots: 0, creates: 0 };
  row.roots++;
  row.creates += creates;
};
for (const [id, path] of idToPath) {
  const root = summarizeRoot(path, nodes, assets, materials);
  const observed = evidence.get(id);
  const creates = observed?.creates ?? 0;
  const compiledLayers = native[id]?.layers?.length ?? 0;
  const omissions = native[id]?.unsupported?.length ?? 0;
  rootIndex[path] = { id, ...root, compiledLayers, omissions, observed, authored: authored[path] };
  const scope = ['archive'];
  if (authored[path]) scope.push('authored');
  if (observed) scope.push('observed');
  for (const key of scope) {
    const counts = overview[key];
    counts.roots++;
    counts.creates += creates;
    if (compiledLayers) {
      counts.nativeWithLayers++;
      if (omissions) counts.nativeWithReportedOmissions++;
      else counts.nativeWithoutReportedOmissions++;
    }
    increase(counts.gates, root.gate, creates);
    for (const field of ['features', 'renderers', 'providers', 'mappings', 'operations', 'unregistered', 'shaders']) {
      for (const value of root[field]) increase(counts[field], value, creates);
    }
    for (const kind of Object.keys(root.assetKinds)) increase(counts.dependencyKinds, kind, creates);
  }
}

const unresolved = [...evidence].filter(([id]) => !idToPath.has(id)).sort(([a], [b]) => a.localeCompare(b));
const report = {
  provenance: { archives: reference.archives, source2Viewer: reference.source2_viewer,
    files: { manifest: hash(manifestFile), reference: hash(referenceFile), native: hash(nativeReport) } },
  catalog: { parsedGraphs: nodes.size, parsedMaterials: materials.size, failures, childCycleEdges: detectChildCycles(nodes),
    missingArchiveDependencies: manifest.missing_dependencies },
  recordings: Object.fromEntries([...observations].map(([label, item]) => [label, {
    particleMessages: item.particle_messages, undecodable: item.undecodable_messages, rootIds: Object.keys(item.resources).length,
  }])),
  unresolvedRecorded: { rootIds: unresolved.length, creates: unresolved.reduce((total, [, row]) => total + row.creates, 0), resources: Object.fromEntries(unresolved) },
  authoredMissingFromArchive: Object.keys(authored).filter((path) => !nodes.has(path)),
  overview,
  traceSummary: Object.fromEntries(Object.entries(traceEvidence).map(([label, { resources: _resources, ...summary }]) => [label, summary])),
};

mkdirSync(output);
const write = (filename, value, pretty = true) => writeFileSync(join(output, filename), `${JSON.stringify(value, null, pretty ? 2 : 0)}\n`, { flag: 'wx' });
write('summary.json', report);
write('roots.json', rootIndex, false);
write('trace-evidence.json', traceEvidence, false);
console.log(`Audited ${nodes.size}/${rootPaths.length} graphs and ${materials.size} materials. Resolved ${overview.observed.roots} recorded roots and left ${unresolved.length} unresolved.`);
