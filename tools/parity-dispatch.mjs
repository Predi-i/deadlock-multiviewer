// Conservative review queue, not proof of data-driven behavior.
// Compare whole sources, not just "+" lines: cfg(test), split expressions and
// unchanged entries in a modified dispatch table need context.
import {execFileSync} from 'node:child_process';
import {readFileSync, existsSync} from 'node:fs';
import {parseArgs} from 'node:util';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const git = (...args) => execFileSync('git', args, {cwd: root, encoding: 'utf8', maxBuffer: 128 << 20});
const source = /^(?:native\/src|shared|tools|extractor\/src)\/.*\.(?:rs|wgsl|cjs|js|mjs|ts|ps1|py|json)$/;
const fixture = /(?:^|\/)(?:[^/]*_)?tests?(?:\.|\/)|\.test\.|(?:^|\/)fixtures?\//;
const semantic = /\b(?:hero(?:_?id)?|ability(?:_?(?:id|name|key))?|pawn|model(?:_?(?:id|name))?|resource(?:_?id)?|hash|clip|animation|parent(?:_?name)?|tick|effect|key|name|asset(?:_?id)?|id)\b/i;
const branch = /(?:===?|!==?|=>|\b(?:if|unless|match|case|switch|matches!|eq_ignore_ascii_case)\b|\.(?:contains|includes|ends_?with|starts_?with|find|test|match)\s*\(|-(?:eq|like|match)\b)/i;
const identity = /(?:0x[0-9a-f_]{8,}|["'][a-f\d]{16}["']|\b\d[\d_]{12,}\b)/i;
const marker = /(?:\b(?:ability_|citadel_ability_|hero_)|\.v(?:pcf|mdl|anim|mat)(?:_c)?\b|\.glb\b|(?:ABILITY|LIFE_DRAIN|BOMB|BEBOP|SOUL_BAG|HERO)_?[A-Z_]*\b)/;
const quoted = /["'][^'"\n]+["']/;
// Do not let a real serializer/property test on the same line exempt an
// independent, explicit identity comparison.
const literalIdentityComparison = /\b(?:hero(?:_?id)?|ability(?:_?(?:id|name|key))?|pawn|model(?:_?(?:id|name))?|resource(?:_?id)?|hash|clip|animation|parent(?:_?name)?|tick|effect|key|name|asset(?:_?id)?|id)\s*(?:===?|!==?)\s*(?:0x[\da-f_]+\b|\d[\d_]*[a-z\d]*\b|["'][^'"\n]+["']\s*(?=[)&|{;,]|$))/i;
const owner = path =>
  /ingest\/source2\/(?:particles|native_particles)|match_state\/links|particles\/(?:archive|expr|sim)/.test(path) ? 'D' :
  /particles\/render|\.wgsl$|grid_atlas|export-director-combat|cameras/.test(path) ? 'F' :
  /bullet|projectile|essence_bomb|events\.rs/.test(path) ? 'C' :
  /prepare-|animation\/|scene\/|world_|pickup|carried_soul/.test(path) ? 'E' :
  /hero|alerts|operator|ingest\/(?:mod|source2\/(?:animation|entities))/.test(path) ? 'B' : 'A';

export function scan(path, text) {
  const out = [];
  const lines = text.split(/\r?\n/);
  const isFixture = fixture.test(path);
  let test = false, depth = 0, opened = false;
  let previous = '';
  for (const [i, raw] of lines.entries()) {
    const line = raw.trim();
    if (!line || /^(?:\/\/|# |\/\*|\*)/.test(line)) continue;
    if (/^#\[(?:cfg\(test\)|test)\]/.test(line)) test = true;
    const context = previous + ' ' + line;
    // Ignore braces inside strings/comments when tracking test-only modules.
    const code = line.replace(/"(?:\\.|[^"\\])*"|\/\/.*/g, '');
    const inTest = isFixture || test;
    if (test) {
      for (const c of code) {
        if (c === '{') { opened = true; depth++; }
        if (c === '}') depth--;
      }
      if ((opened && depth <= 0) || (!opened && code.endsWith(';'))) {
        test = opened = false;
        depth = 0;
      }
    }
    const candidate = identity.test(line) || marker.test(line) ||
      (semantic.test(context) && (quoted.test(line) || /\b\d[\d_]*\b/.test(line))) ||
      (/["'][^"']+["']\s*(?:=>|:)/.test(line) && /ability|hero|model|clip|animation|vpcf/i.test(context));
    if (candidate) {
      const table = /(?:["']\s*:\s*["']|\[\s*["'][^'"]+["']\s*,|=>)/.test(line);
      const protocol = /(?:^const \w+\s*:.*=\s*fkey_from_path|\.serializer_name_heq\(|^#\[prost\(|\bm_[a-zA-Z]+[A-Z]|^["'](?:C_OP_|C_INIT_|C_EMIT_))/.test(line);
      const lookup = /(?:vdata|catalog|definitions?)\s*\.\s*(?:get|lookup|entry)\s*\(/i.test(line);
      const kind = inTest ? 'fixture' :
        ((branch.test(context) || table) && !protocol || literalIdentityComparison.test(context)) ? 'dispatch' :
        protocol ? 'protocol' :
        lookup ? 'lookup' :
        identity.test(line) || /(?:\.vpcf|\.vmdl|\.glb)/.test(line) ? 'asset' : 'review';
      const review = ['dispatch', 'asset', 'review'].includes(kind);
      out.push({path, line: i + 1, kind, review, task: owner(path) + '+001',
        code: line, when: branch.test(previous) ? previous : ''});
    }
    previous = /[;{}]$/.test(code) ? '' : line;
  }
  return out;
}

// Multiplicity matters: a second copy of an existing bypass is still new.
export function additions(before, after) {
  const counts = new Map();
  const key = row => JSON.stringify([row.path, row.kind, row.code, row.when]);
  for (const row of before) counts.set(key(row), (counts.get(key(row)) ?? 0) + 1);
  return after.filter(row => {
    const n = counts.get(key(row)) ?? 0;
    if (!n) return true;
    counts.set(key(row), n - 1);
    return false;
  });
}

function collect(base) {
  const tracked = git('ls-files', '-z', '--cached', '--others', '--exclude-standard').split('\0');
  const current = tracked.filter(path => source.test(path) && existsSync(resolve(root, path)))
    .flatMap(path => scan(path, readFileSync(resolve(root, path), 'utf8')));
  if (!base) return {current};
  const rev = git('rev-parse', '--verify', '--end-of-options', base + '^{commit}').trim();
  const changed = new Set(git('diff', '--name-only', '--no-renames', '-z', rev, '--').split('\0'));
  for (const name of git('ls-files', '--others', '--exclude-standard', '-z').split('\0')) changed.add(name);
  const old = git('ls-tree', '--name-only', '-r', '-z', rev).split('\0')
    .filter(path => changed.has(path) && source.test(path))
    .flatMap(path => scan(path, git('show', rev + ':' + path)));
  const touched = current.filter(row => changed.has(row.path));
  return {base: rev, current, added: additions(old, touched), removed: additions(touched, old)};
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const {values} = parseArgs({options: {base: {type: 'string'}}});
  const result = collect(values.base);
  const pending = result.added?.filter(row => row.review) ?? [];
  console.log(JSON.stringify({...result, pending: pending.length}, null, 2));
  if (pending.length) process.exitCode = 1;
}
