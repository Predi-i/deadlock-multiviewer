import { readFileSync, writeFileSync } from 'node:fs';

const [action, rootIndexFile, catalogOrBefore, reportOrAfter, output, ...extra] = process.argv.slice(2);
const read = (file) => JSON.parse(readFileSync(file, 'utf8').replace(/^\uFEFF/, ''));
const write = (file, value) => writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, { flag: 'wx' });
const gates = new Set(['cards_and_ribbons', 'plus_models_and_projection']);

if (extra.length || !reportOrAfter || (action === 'catalog' && output) || (action === 'compare' && !output) ||
    !['catalog', 'compare'].includes(action)) {
  throw new Error('Usage: first-batch.mjs catalog <roots.json> <archive-catalog.json> <new-catalog.json>\n' +
    '       first-batch.mjs compare <roots.json> <before.json> <after.json> <new-coverage.json>');
}

const roots = Object.entries(read(rootIndexFile));
const recorded = roots.filter(([, root]) => root.observed?.creates > 0);
const batch = recorded.filter(([, root]) => gates.has(root.gate));
if (!batch.length || new Set(batch.map(([, root]) => root.id)).size !== batch.length) {
  throw new Error('The audit has no first-batch roots or contains duplicate resource IDs.');
}

if (action === 'catalog') {
  const catalog = read(catalogOrBefore);
  const bySource = new Map(catalog.map((entry) => [entry.source, entry]));
  if (bySource.size !== catalog.length) throw new Error('The archive catalog contains duplicate roots.');
  const entries = batch.map(([path]) => {
    const entry = bySource.get(path);
    if (!entry) throw new Error(`The archive catalog is missing ${path}`);
    return entry;
  });
  write(reportOrAfter, entries);
  console.log(`Staged ${entries.length} recorded roots for playback.`);
} else {
  const before = read(catalogOrBefore);
  const after = read(reportOrAfter);
  const counts = (report) => {
    let admitted = 0;
    let withOmissions = 0;
    let layers = 0;
    for (const [, root] of batch) {
      const current = report[root.id];
      if (!current) continue;
      admitted++;
      withOmissions += Number(current.unsupported.length > 0);
      layers += current.layers.length;
    }
    return { admitted, withOmissions, layers };
  };
  const added = [];
  const removed = [];
  const changedLayerCount = [];
  const missingLayerKeys = [];
  const remainingOmissions = {};
  const rejected = [];
  const layerKey = (layer) => JSON.stringify([layer.shape, layer.source_texture, layer.delay]);
  for (const [path, { id, gate, renderers, features, observed }] of batch) {
    const old = before[id];
    const current = after[id];
    if (!current) rejected.push({ path, gate, renderers, features, creates: observed.creates });
    if (current?.unsupported.length) remainingOmissions[path] = current.unsupported;
    if (!old && current) added.push(path);
    else if (old && !current) removed.push(path);
    else if (old && current) {
      if (old.layers.length !== current.layers.length) {
        changedLayerCount.push({ path, before: old.layers.length, after: current.layers.length });
      }
      const available = new Map();
      for (const layer of current.layers) {
        const key = layerKey(layer);
        available.set(key, (available.get(key) ?? 0) + 1);
      }
      for (const layer of old.layers) {
        const key = layerKey(layer);
        const count = available.get(key) ?? 0;
        if (count > 0) available.set(key, count - 1);
        else missingLayerKeys.push({ path, shape: layer.shape, texture: layer.source_texture, delay: layer.delay });
      }
    }
  }
  const totalCreates = recorded.reduce((total, [, root]) => total + root.observed.creates, 0);
  const batchCreates = batch.reduce((total, [, root]) => total + root.observed.creates, 0);
  rejected.sort((left, right) => right.creates - left.creates);
  write(output, {
    scope: { roots: batch.length, creates: batchCreates, shareOfRecordedCreates: batchCreates / totalCreates },
    before: counts(before), after: counts(after), added, removed, changedLayerCount, missingLayerKeys, remainingOmissions, rejected,
  });
  if (removed.length || missingLayerKeys.length) {
    console.error('First-batch native layer coverage regressed. See the coverage report.');
    process.exitCode = 1;
  }
}
