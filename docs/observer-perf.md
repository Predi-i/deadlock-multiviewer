# Observer performance checks

A usable recording, a responsive operator window and a smooth measured interval are
different requirements. The benchmark's `passed` flag is **not** evidence that the
selected interval contains real play, that Mix offered a useful camera, or that the
machine has enough headroom to run a game and an encoder at the same time.

## Run an offline pair

Use the same release profile, cache bytes (not only the cache version), renderer,
resolution, FPS cap, cadence, replay, interval and confirmed POV for both sides.
Record the executable and assets-manifest SHA-256 digests, driver, hardware,
foreground load, order and whether the file cache was already warm. Do not clear
player caches or change device settings. Log startup separately from steady state.
Compare repeated pairs in alternating order; one run is a measurement, not a trend.

The commands below are for a dedicated Windows test session, **not** a
headless launcher: the viewer creates its own window. Run only on an unused
desktop. For unattended probes use a separate Win32 desktop, never switch to it,
bind children to a memory-limited kill-on-close job, and abort on a newly active
game, viewer, recorder or resource pressure. No watch command, client, OBS,
network service, capture flag or live stream is required.

PowerShell example with absolute paths supplied by the tester. Use a fresh output
directory per run. Leave the existing viewer defaults and packaged assets alone.

```powershell
$env:DM_PROFILE = '1'
New-Item -ItemType Directory -Path $run -ErrorAction Stop | Out-Null
& $viewer --assets $assets --replay-file $recording --dlns-window 19361:24481 `
  --dlns-mode mix --dlns-pov 10 --dlns-log "$run\steps.ndjson" `
  --fps-cap 60 --cadence full --benchmark "$run\benchmark.json" `
  --seconds 52 > "$run\console.log" 2>&1
if ($LASTEXITCODE) { throw "Viewer exited with $LASTEXITCODE" }
python -B tools/observer_perf.py $run
```

Use PowerShell 7 or UTF-8 output redirection. The one-time CPU and stage probes
are opt-in. Repeat with no `DM_PROFILE` to quantify observer overhead. The profiler
does not change cadence, assets, algorithms or the benchmark JSON.

| Probe | Window (inclusive ticks) | Mode | Measured seconds | Purpose |
| --- | --- | --- | ---: | --- |
| Active control | 19361:24481 | Grid / Mix #10 | 52 | camera moves and real offers |
| Early recording | 769:5888 | Grid / Mix #1, then no POV | 16 | separate stalled match clock from unconfirmed camera |
| Alternate active recording | 769:5888 | Grid / Mix #1 | 79 | full first cycle at 4 Hz, including start and tail |
| Focus control | 13313:14336 | Focus #10 | 10 | separate renderer and full-detail rig |
| Dense sequence | 98673:103792 | Grid / Mix #10 | 60 or 180 | short matched pair, then loop and check high-water marks |

Windows refer to specific recordings; 769:5888 alone does not imply active play.
Use the known active recording for Focus and dense scenes. In the Focus probe
**omit all** `--dlns-*` options, set `DM_DEMO_WINDOW=13313:14336` in the
child environment and add `--focus 10`. No step trace is expected there.
CLI timing is not a measurement of clicking Open Mix: the latter also performs
selection, asynchronous loading and may use a bounded lookahead.

## What to read

- `benchmark.json` is required. Separate `startup` (including worst frame,
  timeout, first update, map and GPU gates) from p50/p95/p99 of steady
  `Time<Real>` frames. The ordinary benchmark waits an additional 2.5 seconds
  after readiness. A short capture may not play the full selected interval.
  Earlier builds timestamped GPU request before synchronous prewarming.
  Do not attribute that entire gap to GPU work.
- `console.log` is optional. `DM_START` reports cumulative microseconds from app
  launch. Difference successive values for costs. `DM_BEFORE_STEADY` includes
  loading and the settle period. `DM_STEADY` adds p99.9, maximum and counts
  strictly above 33⅓, 50, 125 and 250 ms. `DM_FRAME_GAP` ties the previous
  interval to the current display tick. `DM_RIG_COVERAGE` reports alive frames
  and observed diagnostic joints (up to four per sampled slot per frame).
  An unchanged pose on a frozen replay does not establish a broken rig.
- `DM_COST` reports elapsed microseconds of individual CPU scopes. The scheduler
  can overlap systems. Never sum them as a frame duration. Upload-lock time
  measures acquisition, not time holding the mutex. Pacing includes intentional
  sleep. `DM_SPIKE` uses Last-to-Last intervals rather than the earlier
  `Time<Real>` sample, so do not equate the two by index. The map cull timer
  starts **after** the per-slot visibility mask query. None of these CPU scopes
  is a GPU timestamp. Diagnostics flush separately at 32,768 rows.
- `steps.ndjson` is optional. Track `geometry_us` once per open, planner
  microseconds only for evaluated decisions, hold reasons, offers and
  internal holes in the 4 Hz trace before the first rewind. The first step
  can be emitted before the initial readiness wait. Its following wall-time
  gap is reported separately. Unplayed tail bins are not skipped decisions.
- Optional `run.json` fields: `exe_hash`, `span`, `pov`, `seconds`, `profile`,
  `code`. Optional `samples.ndjson` fields per monotonic sample:
  `elapsed` (s from process launch), `cpu_secs` (user + kernel),
  `working_mib`, `private_mib`, `peak_working_mib`, `peak_commit_mib`, `handles`;
  optional `gpu_busiest_engine_pct`, `gpu_dedicated_mib`, `gpu_shared_mib`.
  CPU is in core equivalents, not percent of the whole computer. WDDM reports
  the busiest single engine for this PID, not additive utilization or GPU
  frame time. Missing counters stay absent. The process-sample window is an
  estimate: GPU ready + 2.5 s, then trim 1 s from the start and 0.5 s from
  the end. Use only with ordinary benchmark mode, never cue audit. Compare
  first and last quarter medians; one increase is not proof of a leak.
- Keep raw logs private. The analyzer is read-only and needs Python 3.10+.
  Run its unit tests from the project root:
  `python -B -m unittest discover -s tools -p test_observer_perf.py`.

## Opt-in CPU checks

From `native/`, first run `cargo test --bins`. Windows fixture tests read
`DM_MIX_KNOWN_REPLAY`, `DM_MIX_SECOND_REPLAY`, `DM_MIX_COLLISION`
(the matching cache's `collision.bin`) and the local installation's read-only
particle archive via `DEADLOCK_DIR`. The first file must contain the active
control window; use a different recording with effects for the second window.
Use the same test profile for relative measurements, never compare debug
wall time with production FPS.

```text
cargo test --bins compare_latch_on_the_same_recording -- --ignored --nocapture --test-threads=1
cargo test --bins real_rehearsal_effects_match_independent_prewarm -- --ignored --nocapture --test-threads=1
cargo test --bins repeated_real_play_prepares_geometry_on_the_worker -- --ignored --nocapture --test-threads=1
```

The latch probe compares duplicate-copy versus borrowed snapshots in both
orders and checks output equivalence. Reported backing storage is a bounded
structural estimate, not the allocator's total bytes or call count. The particle
probe compares empty launch, two different selections and repeated preparation
against fresh CPU inventories. The opening test separates worker work from the
handoff. These checks do not prove presentation or user-input latency.

## Limits of encoder load

A local test-pattern encoder writing to the null muxer can exercise an NVENC
session without recording anyone. Compare the same dense replay without
and with the encoder. Check that the encoder survives the whole replay,
report encoded frame count, observed rate, and whether it exited normally
or was explicitly stopped with the isolated job. No personal footage, audio
or network destination is needed. This is **not**
OBS compositing, a second game renderer, an end-to-end live test or a guarantee
against stutter on an occupied PC. Never launch either app to fabricate that result.
