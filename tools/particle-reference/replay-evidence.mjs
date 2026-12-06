import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';

const bump = (counts, key, amount = 1) => { counts[key] = (counts[key] ?? 0) + amount; };
const vector = (value, dimensions) => Array.isArray(value) && value.length === dimensions && value.every(Number.isFinite);
const handle = (value) => Number.isInteger(value) && value >= 0 && value !== 0xffffff && value !== 0xffffffff;

export function mergeObservations(replays) {
  const resources = new Map();
  for (const [label, report] of replays) {
    for (const [id, resource] of Object.entries(report.resources)) {
      const merged = resources.get(id) ?? { creates: 0, binds: 0, transforms: 0, destroys: 0, releases: 0, recordings: {} };
      merged.creates += resource.creates;
      merged.binds += resource.entity_bindings;
      merged.transforms += resource.transforms;
      merged.destroys += resource.destroys;
      merged.releases += resource.releases;
      merged.recordings[label] = resource.creates;
      resources.set(id, merged);
    }
  }
  return resources;
}

export async function inspectTrace(path, idToPath) {
  const active = new Map();
  const resources = new Map();
  const totals = {};
  const kinds = {};
  const payloads = {};
  const attachModes = {};
  let firstTick;
  let lastTick;
  const lines = createInterface({ input: createReadStream(path), crlfDelay: Infinity });
  const finish = (entry, tick, reason) => {
    const flags = [];
    if (entry.owner) flags.push('creation_owner');
    if (entry.bound) flags.push('bound_to_entity');
    if (entry.position) flags.push('explicit_position');
    if (entry.fallback) flags.push('binding_fallback_position');
    if (entry.rotation) flags.push('explicit_rotation');
    if (entry.interpolated) flags.push('transform_interpolation_interval');
    if (!entry.position && !entry.fallback && (entry.owner || entry.bound)) flags.push('entity_only_in_trace');
    if (!entry.position && !entry.fallback && !entry.owner && !entry.bound) flags.push('no_position_or_entity_in_trace');
    flags.push(reason);
    if (reason === 'released' && entry.tick === tick) flags.push('released_on_create_tick');
    const result = resources.get(entry.id) ?? { source: idToPath.get(entry.id) ?? null, creates: 0, inputEvidence: {} };
    result.creates++;
    for (const flag of flags) {
      bump(totals, flag);
      bump(result.inputEvidence, flag);
    }
    resources.set(entry.id, result);
  };
  for await (const line of lines) {
    const event = JSON.parse(line);
    const { tick, index, kind } = event;
    if (!Number.isInteger(tick) || tick < (lastTick ?? tick)) throw new Error(`Unordered trace ${path} at tick ${tick}`);
    firstTick ??= tick;
    lastTick = tick;
    bump(kinds, kind);
    if (event.create || event.transform || event.binding || event.destroy) bump(payloads, kind);
    if (kind === 0) {
      if (active.has(index)) finish(active.get(index), tick, 'index_reused');
      if (!event.create?.id) { active.delete(index); bump(totals, 'create_without_id'); continue; }
      active.set(index, { id: event.create.id, tick, owner: handle(event.create.owner) });
    } else if (active.has(index)) {
      const entry = active.get(index);
      if (kind === 5 && event.binding) {
        entry.bound ||= handle(event.binding.handle);
        entry.fallback ||= vector(event.binding.fallback, 3);
        bump(attachModes, event.binding.attach_type ?? 'unspecified');
      } else if (kind === 27 && event.transform) {
        entry.position ||= vector(event.transform.position, 3);
        entry.rotation ||= vector(event.transform.orientation, 4);
        entry.interpolated ||= event.transform.interpolation_interval > 0;
      } else if (kind === 7 || kind === 9) {
        finish(entry, tick, kind === 9 ? 'released' : event.destroy?.immediate ? 'destroy_immediate' : 'destroy_other');
        active.delete(index);
      }
    }
  }
  for (const entry of active.values()) finish(entry, lastTick, 'no_index_close_in_trace');
  return { firstTick, lastTick, kinds, payloads, attachModes, totals, resources: Object.fromEntries([...resources].sort()) };
}
