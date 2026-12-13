// Strict source-event audit. This is observation, not playback or an award.
// Pass the wire reader from parity-messages.mjs; no second packet implementation.
const MAX_HANDLE = 0xff_ffff;
const ENTITY_MASK = 0x3fff;
export const actorMessages = [347, 348, 349, 350, 372, 500];

const uint = (x) => Number.isInteger(x) && x >= 0 && x <= 0xffff_ffff ? x : null;
const handle = (h) => uint(h) !== null && h > 0 && h < MAX_HANDLE ? h : null;
const bits = new DataView(new ArrayBuffer(4));
function scalar(x) {
  if (uint(x) === null) return null;
  bits.setUint32(0, x, true);
  const number = bits.getFloat32(0, true);
  return Number.isFinite(number) ? number : null;
}

function submessage(fields, value) {
  if (!(value instanceof Uint8Array)) return null;
  try { return fields(value); } catch { return null; }
}

function vector(fields, bytes) {
  const values = submessage(fields, bytes);
  if (!values) return null;
  const xyz = [scalar(values[1]), scalar(values[2]), scalar(values[3])];
  // Missing coordinates are a gap in the witness, not a measured zero.
  return xyz.every(Number.isFinite) ? xyz : null;
}

export function projectActorEvent(id, f, fields) {
  if (!f) return null;
  switch (id) {
    case 347: return {
      role: 'bossKilled', target: handle(f[3]), team: uint(f[1]), maskChange: uint(f[2]),
      classId: uint(f[4]), killer: handle(f[5]), time: scalar(f[6]),
      remaining: uint(f[7]), position: vector(fields, f[8]), gold: uint(f[9]), ability: uint(f[10]),
    };
    case 348: return {
      role: 'bossDamaged', target: handle(f[3]), team: uint(f[1]), objective: uint(f[2]),
    };
    case 349: return { role: 'midBossSpawned' };
    case 350: return {
      role: 'rejuvenatorStatus', killingTeam: uint(f[1]), pawn: handle(f[2]),
      team: uint(f[3]), event: uint(f[4]),
    };
    case 372: return {
      role: 'bagPickup', pickup: handle(f[1]), victim: handle(f[2]), gold: uint(f[3]),
    };
    case 500: {
      const entity = submessage(fields, f[1]);
      return {
        role: 'debris', target: handle(entity?.[1]), position: vector(fields, f[2]),
        damage: scalar(f[3]), force: vector(fields, f[4]), radial: scalar(f[5]),
      };
    }
    default: return null;
  }
}

// A message at a lifetime boundary needs an independent entity witness before
// it may be attached. A missing witness never means that the entity died.
export function matchEventOwner(target, entityAt) {
  if (handle(target) === null) return null;
  const index = target & ENTITY_MASK;
  const actor = entityAt(index);
  if (!actor || !actor.visible || !Number.isInteger(actor.serial) || actor.serial < 0 ||
      actor.serial > 0xffff_ffff || (actor.serial & 1023) !== (target >>> 14)) return null;
  return actor;
}

export function inspectActorEvents(file, through, {commands, packet, fields}, emit = () => {}) {
  if (!Number.isInteger(through) || through < 0 || through > 0x7fff_ffff) {
    throw Error('A non-negative upper tick bound is required');
  }
  const wanted = new Set(actorMessages);
  const result = {
    through, prefix: false, lastTick: null, counts: {}, incompleteHandles: 0,
    debris: {events: 0, pairs: 0, ticks: 0, targets: 0, finiteVectors: 0, damage: 0, radial: 0},
  };
  const handles = new Set(), ticks = new Set(), pairs = new Set();
  for (const {cmd, tick, data} of commands(file, through, result)) {
    if (tick > through) {
      result.prefix = true;
      break;
    }
    if (cmd !== 7 && cmd !== 8) continue;
    const bytes = file.endsWith('.bin') ? data : fields(data)[3];
    if (!bytes) continue;
    result.lastTick = tick;
    packet(bytes, wanted, (id, order, f) => {
      const event = projectActorEvent(id, f, fields);
      if (!event) return;
      result.counts[event.role] = (result.counts[event.role] ?? 0) + 1;
      if (event.target === null) result.incompleteHandles++;
      if (event.role === 'debris') {
        result.debris.events++;
        ticks.add(tick);
        if (event.target !== null) {
          handles.add(event.target);
          pairs.add(tick + ':' + event.target);
        }
        if (event.position && event.force) result.debris.finiteVectors++;
        if (event.damage !== null) result.debris.damage++;
        if (event.radial !== null) result.debris.radial++;
      }
      emit({tick, order, id, ...event});
    });
  }
  result.debris.targets = handles.size;
  result.debris.ticks = ticks.size;
  result.debris.pairs = pairs.size;
  return result;
}
