// Repeatable local gate, not a build or a live test. Results record omitted
// stages explicitly. Never infer that a successful smoke run proves parity.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {createReadStream, mkdirSync, readdirSync, readFileSync, writeFileSync} from 'node:fs';
import {basename, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs} from 'node:util';

export function countTests(mode, text) {
  if (mode === 'node') {
    const n = name => Number(text.match(new RegExp('^# ' + name + ' (\\d+)\\s*$', 'm'))?.[1]);
    assert(n('tests') > 0 && n('pass') === n('tests') && n('fail') === 0 &&
      n('skipped') === 0 && n('todo') === 0 && n('cancelled') === 0, 'missing, skipped or failed Node test');
    return {pass: n('pass')};
  }
  if (mode === 'python') {
    const pass = Number(text.match(/^Ran (\d+) tests? in /m)?.[1]);
    assert(pass > 0 && /^OK\s*$/m.test(text), 'missing, skipped or failed Python test');
    return {pass};
  }
  if (mode === 'rust') {
    let pass = 0, ignored = 0;
    for (const [, p, f, i] of text.matchAll(/test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored/g)) {
      pass += +p;
      ignored += +i;
      assert.equal(+f, 0);
    }
    assert(pass > 0 && !/^test result: FAILED/m.test(text), 'no successful test set');
    // Ignored tests are never included in the pass count or advertised as
    // mounted coverage. Record their count, even for the plain project gate.
    return {pass, ignored};
  }
  assert.equal(mode, 'check');
}

export async function inputs(file) {
  const manifest = JSON.parse(readFileSync(file, 'utf8'));
  assert(Array.isArray(manifest) && manifest.length && manifest.length <= 256, 'empty input manifest');
  const map = new Map();
  for (const {id, path, sha256} of manifest) {
    assert(typeof id === 'string' && /^[a-z0-9._-]{1,80}$/i.test(id) && !map.has(id), 'ambiguous input');
    assert(typeof path === 'string' && /^[a-f0-9]{64}$/i.test(sha256), 'missing digest');
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(path)) hash.update(chunk);
    const actual = hash.digest('hex');
    assert.equal(actual, sha256.toLowerCase(), id + ': drift, reopen dependent checks');
    map.set(id, actual);
  }
  return Object.fromEntries(map);
}

export function step(out, label, cmd, args, mode, cwd, run = spawnSync) {
  const start = performance.now();
  const p = run(cmd, args, {cwd, encoding: 'utf8', windowsHide: true, shell: false,
    env: {...process.env, RUST_TEST_THREADS: process.env.RUST_TEST_THREADS ?? '1'},
    timeout: mode === 'rust' ? 3600000 : 300000, maxBuffer: 8 * 1024 * 1024});
  const text = (p.stdout ?? '') + '\n' + (p.stderr ?? '');
  // Keep the output in the private run directory, never in the ledger.
  writeFileSync(join(out, label + '.log'), text, {flag: 'wx'});
  const audit = {label, exit: p.status, ms: Math.round(performance.now() - start), ok: false};
  if (p.error || p.status !== 0) return {...audit, reason: p.error?.code ?? 'nonzero exit'};
  try {
    audit.count = countTests(mode, text);
    audit.ok = true;
  } catch (e) {
    audit.reason = e.message;
  }
  return audit;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const str = {type: 'string'}, flag = {type: 'boolean'};
  const {values: opts} = parseArgs({options: {out: str, audit: str, review: str,
    pins: str, cases: str, grid: str, focus: str, rust: flag, strict: flag}});
  assert(opts.out && opts.audit && opts.review,
    'required: --out NEW_DIR --audit HISTORICAL.html --review LEDGER_DIR');
  const withReceipts = [opts.cases, opts.grid, opts.focus].filter(Boolean).length;
  assert(withReceipts === 0 || withReceipts === 3, 'both views and their manifest are required');
  assert(!opts.strict || (opts.pins && withReceipts && opts.rust), 'strict needs --pins --cases --grid --focus --rust');
  const out = resolve(opts.out);
  mkdirSync(out);
  const report = {ok: false, level: opts.strict ? 'strict' : 'offline subset', steps: [], omitted: []};
  const save = () => writeFileSync(join(out, 'status.json'), JSON.stringify(report, null, 2) + '\n');
  const invoke = (...args) => {
    const result = step(out, ...args);
    report.steps.push(result);
    console.log(result.label, result.ok ? 'ok' : 'FAILED', result.ms, 'ms');
    save();
  };
  try {
    if (opts.pins) report.inputs = await inputs(opts.pins);
    else report.omitted.push('external input drift');
    const tools = readdirSync('tools').sort();
    const tests = tools.filter(s => s.endsWith('.test.mjs')).map(s => join('tools', s));
    assert(tests.includes(join('tools', 'parity-plan.test.mjs')) && tests.includes(join('tools', 'parity-receipts.test.mjs')));
    invoke('node', process.execPath, ['--test', '--test-reporter=tap', '--test-concurrency=2', ...tests], 'node');
    const py = tools.filter(s => /^.*parity.*\.py$/i.test(s) && /test/i.test(s));
    assert(py.length > 0, 'missing input audit tests');
    for (const name of py) invoke(basename(name, '.py'), 'python', ['-B', join('tools', name)], 'python');
    if (opts.rust) {
      for (const dir of ['extractor', 'native']) invoke(dir, 'cargo', ['test', '--bins', '-j', '1'], 'rust', dir);
    } else report.omitted.push('Rust unit and mounted checks');
    report.omitted.push('ignored mounted cases (invoke explicitly), GPU resolution and throughput');
    if (withReceipts) invoke('receipts', process.execPath,
      ['tools/parity-receipts.mjs', opts.cases, opts.grid, opts.focus], 'check');
    else report.omitted.push('paired submissions');
    const args = ['tools/parity-plan.mjs', '--audit', opts.audit, '--review', opts.review];
    invoke('review', process.execPath, args, 'check');
    if (opts.strict) invoke('strict', process.execPath, [...args, '--strict'], 'check');
    else report.omitted.push('strict closure');
    if (opts.pins) assert.deepEqual(await inputs(opts.pins), report.inputs, 'input manifest changed');
    report.ok = report.steps.every(s => s.ok);
  } finally {
    save();
  }
  if (!report.ok) process.exitCode = 1;
}
