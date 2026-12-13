// Repeatable local gate, not a build or a live test. Results record omitted
// stages explicitly. Never infer that a successful smoke run proves parity.
import assert from 'node:assert/strict';
import {execFileSync, spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {createReadStream, mkdirSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync} from 'node:fs';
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

const digest = async path => {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
};
const real = path => {
  const result = realpathSync.native(path);
  return process.platform === 'win32' ? result.toLowerCase() : result;
};

export async function inputs(file, requiredPaths = []) {
  const manifest = JSON.parse(readFileSync(file, 'utf8'));
  assert(Array.isArray(manifest) && manifest.length && manifest.length <= 256, 'empty input manifest');
  const map = new Map(), paths = new Set();
  for (const {id, path, sha256} of manifest) {
    assert(typeof id === 'string' && /^[a-z0-9._-]{1,80}$/i.test(id) && !map.has(id), 'ambiguous input');
    assert(typeof path === 'string' && /^[a-f0-9]{64}$/i.test(sha256), 'missing digest');
    const canonical = real(path);
    assert(!paths.has(canonical), 'pinned file is ambiguous');
    const actual = await digest(path);
    assert.equal(actual, sha256.toLowerCase(), id + ': drift, reopen dependent checks');
    map.set(id, actual);
    paths.add(canonical);
  }
  for (const path of requiredPaths) assert(paths.has(real(path)), 'receipt or scope file is not pinned');
  return Object.fromEntries(map);
}

// Hash current code and local untracked source, not the last commit alone.
// Paths are selected by Git, and deleted tracked files get an explicit marker.
export async function sourceFingerprint() {
  const tracked = execFileSync('git', ['ls-files', '-z', '--cached', '--others',
    '--exclude-standard', '--', 'native/src', 'extractor/src', 'shared', 'tools',
    'native/Cargo.toml', 'native/Cargo.lock', 'extractor/Cargo.toml', 'extractor/Cargo.lock'],
    {encoding: 'utf8', windowsHide: true, timeout: 5000, maxBuffer: 8 * 1024 * 1024});
  const paths = [...new Set(tracked.split('\0').filter(Boolean))].sort();
  assert(paths.length && paths.length < 32768, 'missing or excessive code inventory');
  const root = real('.');
  const aggregate = createHash('sha256');
  for (const path of paths) {
    const stat = statSync(path, {throwIfNoEntry: false});
    assert(!stat || (stat.isFile() && stat.size <= 64 * 1024 * 1024 &&
      real(path).startsWith(root + (process.platform === 'win32' ? '\\' : '/'))),
    'invalid or escaped code path');
    aggregate.update(JSON.stringify([path, stat ? await digest(path) : null]) + '\n');
  }
  return aggregate.digest('hex');
}

export function checkScope(metadata, cases, pins, code) {
  assert(/^[a-f0-9]{64}$/.test(code) && metadata.code === code, 'code drift, reopen dependent checks');
  assert(typeof metadata.run === 'string' && metadata.run.length && metadata.run === cases.run,
    'scope does not match receipt run');
  assert(typeof metadata.recordingPin === 'string' && metadata.recordingPin.length &&
    typeof metadata.recordingSha256 === 'string' && /^[a-f0-9]{64}$/.test(metadata.recordingSha256) &&
    Object.hasOwn(pins, metadata.recordingPin) &&
    pins[metadata.recordingPin] === metadata.recordingSha256, 'scope recording does not match pins');
}

export function step(out, label, cmd, args, mode, cwd, run = spawnSync) {
  const start = performance.now();
  const p = run(cmd, args, {cwd, encoding: 'utf8', windowsHide: true, shell: false,
    env: {...process.env, RUST_TEST_THREADS: process.env.RUST_TEST_THREADS ?? '1', CARGO_BUILD_JOBS: '1'},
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

// Run cheap rejection checks first; an unrelated failure must not trigger the
// optional Rust lane. Report the exact blocked stages, not successful skips.
export function runRequired(stages, invoke, report) {
  for (let i = 0; i < stages.length; i++) {
    const current = stages[i];
    if (invoke(...current).ok) continue;
    report.failure = current[0];
    report.omitted.push(...stages.slice(i + 1).map(stage => stage[0] + ': prerequisite failed'));
    return false;
  }
  return true;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const str = {type: 'string'}, flag = {type: 'boolean'};
  const {values: opts} = parseArgs({options: {out: str, audit: str, review: str,
    pins: str, cases: str, grid: str, focus: str, sourceScope: str, fingerprint: flag,
    rust: flag, strict: flag}});
  if (opts.fingerprint) {
    assert(Object.keys(opts).length === 1, '--fingerprint is a read-only standalone operation');
    console.log(await sourceFingerprint());
    process.exit(0);
  }
  assert(opts.out && opts.audit && opts.review,
    'required: --out NEW_DIR --audit HISTORICAL.html --review LEDGER_DIR');
  const withReceipts = [opts.cases, opts.grid, opts.focus].filter(Boolean).length;
  assert(withReceipts === 0 || withReceipts === 3, 'both views and their manifest are required');
  assert(!opts.strict || (opts.pins && withReceipts && opts.sourceScope && opts.rust),
    'strict needs --pins --cases --grid --focus --sourceScope --rust');
  const out = resolve(opts.out);
  mkdirSync(out);
  const report = {ok: false, level: opts.strict ? 'strict' : 'offline subset', steps: [], omitted: []};
  const save = () => writeFileSync(join(out, 'status.json'), JSON.stringify(report, null, 2) + '\n');
  const invoke = (...args) => {
    const result = step(out, ...args);
    report.steps.push(result);
    console.log(result.label, result.ok ? 'ok' : 'FAILED', result.ms, 'ms');
    save();
    return result;
  };
  try {
    const requiredPaths = [opts.cases, opts.grid, opts.focus, opts.sourceScope].filter(Boolean);
    let code;
    if (opts.pins) report.inputs = await inputs(opts.pins, requiredPaths);
    else report.omitted.push('external input drift');
    if (opts.strict) {
      assert(statSync(opts.cases).size <= 1024 * 1024 && statSync(opts.sourceScope).size <= 1024 * 1024,
        'oversized scope or case manifest');
      code = await sourceFingerprint();
      checkScope(JSON.parse(readFileSync(opts.sourceScope)), JSON.parse(readFileSync(opts.cases)),
        report.inputs, code);
      report.code = code;
    }
    const tools = readdirSync('tools').sort();
    const tests = tools.filter(s => s.endsWith('.test.mjs')).map(s => join('tools', s));
    assert(tests.includes(join('tools', 'parity-plan.test.mjs')) && tests.includes(join('tools', 'parity-receipts.test.mjs')));
    const stages = [['node', process.execPath,
      ['--test', '--test-reporter=tap', '--test-concurrency=2', ...tests], 'node']];
    const py = tools.filter(s => /^.*parity.*\.py$/i.test(s) && /test/i.test(s));
    assert(py.length > 0, 'missing input audit tests');
    for (const name of py) stages.push([basename(name, '.py'), 'python', ['-B', join('tools', name)], 'python']);
    report.omitted.push('ignored mounted cases (invoke explicitly), GPU resolution and throughput');
    if (withReceipts) stages.push(['receipts', process.execPath,
      ['tools/parity-receipts.mjs', opts.cases, opts.grid, opts.focus], 'check']);
    else report.omitted.push('paired submissions');
    const args = ['tools/parity-plan.mjs', '--audit', opts.audit, '--review', opts.review];
    stages.push(['review', process.execPath, args, 'check']);
    if (opts.strict) stages.push(['strict', process.execPath, [...args, '--strict'], 'check']);
    else report.omitted.push('strict closure');
    if (opts.rust) {
      for (const dir of ['extractor', 'native']) stages.push([dir, 'cargo',
        ['test', '--offline', '--locked', '--bins', '-j', '1'], 'rust', dir]);
    } else report.omitted.push('Rust unit and mounted checks');
    const passed = runRequired(stages, invoke, report);
    if (passed && opts.pins) {
      assert.deepEqual(await inputs(opts.pins, requiredPaths), report.inputs, 'input manifest changed');
      if (code) assert.equal(await sourceFingerprint(), code, 'code changed during the gate');
    }
    report.ok = passed;
  } catch (error) {
    report.failure = error.message;
    throw error;
  } finally {
    save();
  }
  if (!report.ok) process.exitCode = 1;
}
