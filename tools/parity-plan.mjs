// Planning aid only. No game files, replay data or application settings are written.
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const owners = [...'ABCDEF'];
const planDir = fileURLToPath(new URL('../docs/parity/', import.meta.url));
const tasks = owners.flatMap(owner => Array.from({length: 14}, (_, i) => owner + String(i + 1).padStart(2, '0')));
const scopeDigest = 'dd5f3b994dfd55d8af60b3664946582664a743cb60928657aa05b00b5257588f';
const migrationDigest = '26159d90af888683a3fd41428357dd6b00bad52519d2a11f2be4303b4bbf0fd1';
const states = ['OPEN', 'ACTIVE', 'PARTIAL', 'BLOCKED', 'REVIEW', 'DONE'];
const outcomes = ['OPEN', 'PARTIAL', 'BLOCKED', 'VERIFIED', 'NONVISUAL'];
const hash = data => createHash('sha256').update(JSON.stringify(data)).digest('hex');
const read = path => readFileSync(path, 'utf8');
function check(ok, message) {
  if (!ok) throw new Error(message);
}

export function readWork(load = owner => read(join(planDir, owner + '.md'))) {
  const found = new Map();
  const baseline = [];
  const migrations = [];
  for (const owner of owners) {
    let nextFinding = 1;
    for (const line of load(owner).split(/\r?\n/)) {
      if (!/^\s*\|\s*[A-Z][+\d]/.test(line)) continue;
      const fields = line.trim().split('|').map(s => s.trim());
      const [, id, wave, state, work, proof, record] = fields;
      check(fields.length === 8 && fields.at(-1) === '' && id[0] === owner, 'Malformed or misplaced task ' + id);
      check(!found.has(id), 'Duplicate task ' + id);
      if (tasks.includes(id)) baseline.push([id, wave, work, proof]);
      else {
        const expected = owner + '+' + String(nextFinding++).padStart(3, '0');
        check(id === expected, 'Unexpected finding ' + id + ', expected ' + expected);
        if (id === owner + '+001') migrations.push([id, wave, work, proof]);
      }
      check(['1', '2', '3'].includes(wave) && work && proof && states.includes(state) && record, 'Incomplete task ' + id);
      if (state !== 'OPEN') check(record !== '-', 'Missing record ' + id);
      if (state === 'BLOCKED' || state === 'PARTIAL') check(/next=\S/.test(record), 'Missing next action ' + id);
      if (state === 'REVIEW' || state === 'DONE') check(/test=\S/.test(record) && /result=\S/.test(record), 'Missing test or result ' + id);
      if (state === 'DONE') check(/review=\S/.test(record), 'Missing independent review ' + id);
      found.set(id, {id, wave, state});
    }
  }
  for (const id of tasks) check(found.has(id), 'Missing task ' + id);
  check(hash(baseline) === scopeDigest, 'Baseline scope or evidence criteria changed. Preserve the 84 rows and append findings separately.');
  check(hash(migrations) === migrationDigest, 'Mandatory migration changed or missing. Preserve A+001 through F+001.');
  return [...found.values()];
}

// Historical report only. Section order and row contents are pinned, including the translated labels.
const inputDigest = 'ca6a57f4d44313bd5eb0b6ed3115586209e4f634e96c8a9173305f0147e4caea';
const sections = ['hero', 'development', 'observed', 'operation', 'item', 'projectile', 'neutral', 'network', 'state', 'message', 'animation', 'particle-message', 'ability', 'archive'];
const messageTasks = {
  A03: [312,314,315,316,317,334,339,352,354,364,366,367,368,369,370,371,373],
  A11: [340,341,342,343,344,358],
  B05: [325,327],
  B09: [309,336,337,345,356,360,374],
  B10: [306,318,330,338,361,365],
  B13: [303,304,310,311,313,322,324,331,346,351,353,357,362,363,375,459],
  C02: [300,319,323,329,450,461,466],
  C10: [355],
  D01: [458],
  E05: [451],
  E06: [347,348,349],
  E09: [372],
  E10: [320,350],
  F12: [321,326,333],
  F13: [308,332,462,463,464,465],
};
function operationTask(name) {
  if (name === 'C_OP_RenderSound') return 'A11';
  if (/^C_OP_Render(StandardLight|Omni2Light)$/.test(name)) return 'F02';
  if (/^C_OP_Render(Cables|LightBeam)$/.test(name)) return 'F04';
  if (/^C_OP_Render(ScreenShake|ScreenVelocityRotate)$/.test(name)) return 'F13';
  if (/^C_OP_Render/.test(name)) return 'F01';
  if (/SetCPOrientationToPointAtCP|SetPerChildControlPoint/.test(name)) return 'D04';
  if (name === 'C_INIT_RandomSecondSequence') return 'D05';
  if (/Snapshot|Hitbox|CreateOnModel/.test(name)) return 'D08';
  if (/WorldTrace|PlaceOnGround/.test(name)) return 'D09';
  if (/PinParticle|RopeSpring/.test(name)) return 'D10';
  return 'D12';
}
function route(section, row) {
  if (section === 'operation') return operationTask(row[0]);
  if (section === 'message') {
    const matches = Object.keys(messageTasks).filter(id => messageTasks[id].includes(Number(row[1])));
    check(matches.length === 1, 'Unassigned or ambiguous message ' + row[1]);
    return matches[0];
  }
  return {
    hero: 'B01', development: 'B01', observed: 'D12', item: 'B09',
    projectile: 'C01', neutral: 'E01', network: 'C01', state: 'B06',
    animation: 'E04', 'particle-message': 'D01', ability: 'B10', archive: 'D12',
  }[section];
}

export function inventory(html) {
  const raw = html.match(/<script id="data" type="application\/json">([\s\S]*?)<\/script>/)?.[1];
  check(raw, 'Expected the original Deadlock-6913.html data block');
  const tables = JSON.parse(raw).map(section => section[3]);
  check(hash(tables) === inputDigest, 'Historical inventory changed. Preserve 6913 and review the new build separately.');
  const result = new Map(owners.map(owner => [owner, []]));
  tables.forEach((rows, i) => rows.forEach((row, j) => {
    const section = sections[i];
    const task = route(section, row);
    check(tasks.includes(task), 'Unassigned row ' + section + ' ' + j);
    const key = section === 'message' ? row.slice(0, 3).join(' ') :
      ['hero', 'development', 'item', 'projectile', 'state'].includes(section) ? row[0] + ' / ' + row[1] : row[0];
    result.get(task[0]).push({id: section + '-' + (j + 1), task, key, status: 'OPEN', evidence: ''});
  }));
  return result;
}

export function review(expected, actual) {
  const remaining = new Map(expected.map(row => [row.id, row]));
  let open = 0;
  for (const row of actual) {
    const ref = remaining.get(row.id);
    check(ref && ref.key === row.key && ref.task === row.task, 'Unknown, duplicated or reassigned row ' + row.id);
    remaining.delete(row.id);
    check(outcomes.includes(row.status) && typeof row.evidence === 'string', 'Invalid state ' + row.id);
    if (row.status !== 'OPEN') check(row.evidence.trim().length > 0, 'No evidence ' + row.id);
    if (['PARTIAL','BLOCKED'].includes(row.status)) check(/next=\S/.test(row.evidence), 'Missing next action ' + row.id);
    if (!['VERIFIED','NONVISUAL'].includes(row.status)) open++;
  }
  check(!remaining.size, 'Missing inventory row ' + remaining.keys().next().value);
  return open;
}

function main() {
  const {values: args} = parseArgs({options: {
    audit: {type: 'string'}, init: {type: 'string'}, review: {type: 'string'}, strict: {type: 'boolean'},
  }});
  check(!(args.init && args.review), 'Choose either --init or --review');
  check(!(args.init || args.review) || args.audit, 'Supply --audit Deadlock-6913.html');
  check(!args.strict || args.review, '--strict requires --audit and --review');
  const work = readWork();
  const lists = args.audit && inventory(read(args.audit));
  if (args.init) mkdirSync(args.init); // Only a new directory. Never replace previous evidence.
  let pending = 0;
  for (const owner of owners) {
    const jobs = work.filter(job => job.id[0] === owner);
    const unfinished = jobs.filter(j => j.state !== 'DONE');
    const counts = states.map(state => state + '=' + jobs.filter(j => j.state === state).length);
    console.log(owner, counts.join(' '), 'remaining', unfinished.map(j => j.id).join(' '));
    if (!lists) continue;
    const rows = lists.get(owner);
    const name = owner + '.ndjson';
    if (args.init) writeFileSync(join(args.init, name), rows.map(row => JSON.stringify(row)).join('\n') + '\n', {flag: 'wx'});
    const open = args.review ? review(rows, read(join(args.review, name)).trim().split(/\r?\n/).map(line => JSON.parse(line))) : rows.length;
    pending += open;
    console.log('  ' + name, rows.length, 'rows,', open, args.review ? 'unresolved' : 'in initial scope');
  }
  if (args.strict) check(!pending && work.every(job => job.state === 'DONE'), 'Incomplete plan or historical evidence. See remaining IDs above.');
  console.log('Structure checked. This command does not execute tests or certify the evidence.');
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
