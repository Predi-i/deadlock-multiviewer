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
| Early recording + five minutes | 19969:25088 | Grid / Mix #1 | 79 | verify all 12 slots move on the same input without a preset |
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
  interval to the current display tick **after** the advance, not the tick that
  triggered the stall. A long `Time<Real>` interval may exceed the virtual
  replay step (normally clamped at 250 ms). `DM_RIG_COVERAGE` reports alive frames
  and observed diagnostic joints (up to four per sampled slot per frame).
  An unchanged pose on a frozen replay does not establish a broken rig.
- `DM_PREP` reports per-selection background preparation. `elapsed_us` is wall
  time, not time blocking Update. `scan_us` is included in `max_schedule_us`
  when the first scheduling pass is the slowest. These do not include
  draining the decoder replies; check the particles scope as well. A fallback
  or a negative cache entry is not proof of a drawable asset. A warm repeated
  selection should not issue new requests for already resolved keys.
- `DM_OBJECTIVES` splits VPK metadata access, first Grid model baking and
  breakable-cell finalization inside the objectives scope. It reports resets
  or at least 2 ms **combined** in these subintervals, not every frame. Match
  tick, epoch and source to separate playback loops from real source changes.
  This is wall time on the system thread, not deferred ECS or GPU time.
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

From `native/`, first run `cargo test --bins`. These Windows fixture tests
expect the following inputs. The variable names describe **roles**, not
arbitrary interchangeable recordings.

- `DM_MIX_KNOWN_REPLAY`: the active control, 19361:24481, POV 10.
- `DM_MIX_UNPROFILED_REPLAY`: the alternate active recording, 769:5888.
- `DM_MIX_SECOND_REPLAY`: the early recording with no adjacent preset,
  769:5888 shifting to active play at 19969:25088 with one +5 min action.
- `DM_MIX_COLLISION`: the matching map cache's `collision.bin`.
- `DEADLOCK_DIR`: the installed client's root for read-only particle data.

Use the same test profile for relative measurements. Never compare debug wall
time with production FPS.

```text
cargo test --bins real_picker_five_minutes_then_play_has_movement_in_all_slots -- --ignored --nocapture --test-threads=1
cargo test --bins compare_latch_on_the_same_recording -- --ignored --nocapture --test-threads=1
cargo test --bins real_rehearsal_effects_match_independent_prewarm -- --ignored --nocapture --test-threads=1
cargo test --bins repeated_real_play_prepares_geometry_on_the_worker -- --ignored --nocapture --test-threads=1
cargo test --bins recorded_feed_delivery_costs_match_the_same_ingress_order -- --ignored --nocapture --test-threads=1
```

The latch probe compares duplicate-copy versus borrowed snapshots in both
orders and checks output equivalence. Reported backing storage is a bounded
structural estimate, not the allocator's total bytes or call count. The particle
probe compares empty launch, three selections and repeated preparation against
fresh CPU inventories, including projectile models not named by particle
systems. Check the explicit synthetic timeout separately from real clips.
The opening test separates worker work, handoff and scene/desk destruction.
The picker test exercises the actual panel, time shift, loader, SIM camera and
per-tick movement. It supplies the file instead of opening the Windows dialog
and does not run the renderer. These checks do not prove image fidelity or
end-to-end user-input latency.

The recorded-feed test uses the local SourceTV fixture and collision data,
an offline bridge, a bounded 512-message channel and the actual ECS reader.
It decodes each burst before draining it in one update. It checks all 2,304
ticks, including the last usable sample, and separately exercises a deliberately
full channel with a 12 ms consumer pause. The 20 s spectator offset, 60 Hz
steps and phase sweep are simulated. Verification means a camera can be
evaluated, not that a switch was recommended or sent. No client, HTTP feed,
OBS, compositor or renderer is running in this test.

## Limits of encoder load

A local test-pattern encoder writing to the null muxer can exercise an NVENC
session without recording anyone. Compare the same dense replay without
and with the encoder. Check that the encoder survives the whole replay,
report encoded frame count, observed rate, and whether it exited normally
or was explicitly stopped with the isolated job. No personal footage, audio
or network destination is needed. This is **not**
OBS compositing, a second game renderer, an end-to-end live test or a guarantee
against stutter on an occupied PC. Never launch either app to fabricate that result.

## Scenes startup continuity (144508467)

Use `tools/observer_warmup.py STEPS.ndjson` on a Full/Grid Scenes recording
of ticks 19873:23073 with simulated POV 4. It does not open a client.
It checks the **first pass**, not a later loop: all 24 consecutive 4 Hz bins
from 20001 through 20369 must show Preparing, with the reserved camera #2
delivered at 20385 (6 s later). A raw planner suggestion #3 at delivery is
normal; check `offer_slot`, not `recommended_slot`. A hold, a missing or
duplicated bin, a different POV or a later successful loop cannot pass it.
This regression fixture is not a general rating of recommendation quality.

The historical December 19 reports are diagnostic, **not an optimization
comparison**. Full Grid, cap 30, same recording and tick window, different
background load/file-cache histories; the measured steady intervals also
started at different ticks. During concurrent tests, inter-step wall gap
peaked at 1167.7 ms in the cue, two `playhead_jump` holds (20084, 20120)
reset context, and only 7/24 bins showed Preparing. The actually offered
slot was #3. A quieter repeat had no hold in the cue, a maximum 268.2 ms
between 4 Hz steps, 24/24 bins Preparing and an actual #2. The largest
startup frame was 767.6 vs 293.2 ms; first update 13.15 vs 5.11 s; steady
p99 36.83 vs 36.21 ms despite this difference. The log shows cached map load
4.69 vs 0.23 s. It does not attribute the exact frame stalls to one subsystem.
A step interval is **not** a frame time. Never relax the stale/hold logic to
obtain a green replay trace.

For guarded probes, first run the narrow analyzer/runner unit tests. On
Windows, `tools/observer_bench_guard.py --safety-selftest --out NEW_FOLDER`
tests containment with a sleeping Python, **not** a renderer. The child
attests its separate inactive desktop; on scope exit the job kills it. Fail
closed if desktop/job creation or WDDM activity collection is unavailable.
Use a scratch **copy** of staged assets to avoid modifying installed caches.
With an idle consented test PC and no other work running:

```text
python -B tools/observer_bench_guard.py --kind warmup --viewer VIEWER.exe --sha256 EXPECTED_EXE_SHA --replay .../144508467.dem --assets PRIVATE_COPIED_ASSETS --installed-root KNOWN_INSTALLED_ROOT --out NEW_RUN
python -B tools/observer_perf.py NEW_RUN
python -B tools/observer_warmup.py NEW_RUN/steps.ndjson
```

A fresh process is not a cold machine. Do not clear the player's drivers or
disk caches to create a cold run. Hash the test assets/replay once before a
paired series and report that this warms the OS cache. Compare two equal
windows on each build in alternating order; record cold-looking outliers
rather than removing them. The 30 FPS profile tests stability, startup and
unchanged content, not sustainable 60 FPS. Do not start a player client or
OBS to manufacture evidence; this is a detached, recorded playback result.

## Dec 21 matched fixture: sealed inputs and old build

An unchanged map VPK and core index were **not** enough to accept the old
distribution. The installed Citadel index differed by 308 bytes (8,457,348
versus 8,457,040) *and* its write time. Do not edit the stamp to bypass it.
An ordinary offline viewer regenerated the private cache from the installed
assets in 142.72 s. All 15,589 files (3,235,720,265 bytes) were hashed:
the generated fingerprint was the only changed file. Cluster geometry, the
3 albedo pages, lightmap, visibility, ziplines and collision bytes matched.
The old input seal remains alongside the fresh one, both independently
checkable. Fresh distribution SHA-256:
`fc9acab47919cbbcb4f7cbcdc821c52f9c6bb928865926c78aab84f2234bc28d`.
The original test install was untouched.

For this **cache rebuild**, the old viewer first updated at 148.94 s and
reached GPU readiness at 156.95 s, peaking at 3,413 MiB working set and
4,518 MiB commit. Do not compare this as an EXE improvement to a run with
a valid cache. The time does explain a possible "nothing opened" report.

Two fresh old-viewer processes then used the same valid cache in series.
Ordinary replay 144508467, Scenes POV 4, ticks 19873:23073, Full 12-tile
Grid, cap 30, 52 s measured per process; no game, encoder or stream.
The guard rehashes the recording/fingerprint/manifest before startup. OS
file caches and drivers were not reset; this is a warm-file-cache test.

| Old release | Run 1 | Run 2 |
|---|---:|---:|
| First update / GPU ready (s) | 4.75 / 12.35 | 5.03 / 12.66 |
| Startup worst frame (ms) | 282.92 | 255.41 |
| Measured frames / Hz | 1,561 / 29.98 | 1,561 / 29.99 |
| Steady p99 / p99.9 / max (ms) | 39.50 / 62.48 / 62.70 | 38.88 / 62.62 / 62.69 |
| Steady frames over 50 / 125 / 250 ms | 12 / 0 / 0 | 10 / 0 / 0 |
| CPU p95 (logical cores) | 0.57 | 0.52 |
| Busiest own GPU engine p95 | 46.1% | 44.9% |
| Maximum sampled dedicated GPU memory (MiB) | 919 | 919 |
| Process peak working set / commit (MiB) | 2,237 / 3,169 | 2,159 / 3,092 |

Both first passes delivered POV 2 following all 24 Preparing bins; neither
had a discontinuity inside that cue. Replays logged startup holds outside
the cue. The 12 model slots and pose-frame counters were active; that tests
animation, not appearance or camera composition. This quiet baseline already
passes; it does not prove that the earlier interruption under load was fixed.

### Collision cache reader, isolated CPU check

The file-backed reader first checks the count against the file length and now
reads little-endian records into their final aligned triangle storage instead
of holding the full raw byte file alongside the decoded map. Malformed counts,
short/fragmented reads, trailing data and non-finite float bit patterns have
separate regression tests. No collision position, simplification or LOD was
changed to obtain these readings.

Four independent processes of the **same debug-test executable**, in
old/new/new/old order, read fresh file handles over the same OS-cached 75.7 MiB
collision payload (SHA-256 `27147a6630e353d6e2544263a1fb4e1a451943f81bae927c32370865c3a6c5cc`).
All four obtained 2,204,191 triangles and the same ordered float-bit digest
`a11cc1e65782dc28`. Measured loader time was 862.0/869.3 ms old and
44.6/46.1 ms new; peak process working set 164.3/164.3 vs 88.7/88.7 MiB,
peak commit 157.7 vs 81.9 MiB. This isolates an unnecessary buffer and
scalar decode; it is **not** release-process startup time or game/OBS FPS.

## Final release offline rendering: what changed, and what did not

The final renderer SHA-256 was
`B32558C7DECF95FB838B7AD359CF31E492D102CE79D21E10575FCB58EFBAD7F1`.
Two baseline processes were run first, then two final processes (AABB, **not**
counterbalanced). The exact build, resource-manifest hash, replay hash, Full
cadence, 30 Hz cap and coordinates are recorded per process. Changes of OS,
driver or device cache warmth were not ruled out. No pixel capture or OBS.

| Warmup trial | Old 1 | Old 2 | Final 1 | Final 2 |
|---|---:|---:|---:|---:|
| Startup: reading the existing map cache (s) | 0.21 | 0.19 | 4.39 | 0.16 |
| First update / GPU ready (s) | 4.75/12.35 | 5.03/12.66 | 10.22/18.31 | 4.60/12.07 |
| Worst startup frame (ms) | 282.9 | 255.4 | 624.9 | 318.5 |
| Steady p99 / p99.9 / max (ms) | 39.50/62.48/62.70 | 38.88/62.62/62.69 | 60.20/63.73/67.17 | 40.12/62.92/63.96 |
| Frames >50 / >125 (of 1,561 each) | 12 / 0 | 10 / 0 | 16 / 0 | 11 / 0 |
| First pass: all 24 Preparing bins; offered POV 2 | yes | yes | yes | yes |

Neither a general startup speedup nor a repaired-under-load cue follows from
these runs. The first final map load took 4.39 s, but the next identical
process needed 0.16 s; the files had not changed. The 60 ms p99 in the first
final run is genuine: 16/1,561 (just over 1%) frames exceeded 50 ms, against
10–12/1,561 in the old runs; the final p95s were both 35.21 ms.

| Dense recorded fight, Grid POV 10 | Old 78s | Final 78s | Final 180s loop |
|---|---:|---:|---:|
| First update / GPU ready (s) | 23.27/34.80 | 23.64/34.70 | 23.28/33.98 |
| Worst startup frame (ms) | 335.4 | 399.1 | 353.4 |
| Measured frames / Hz | 2,341/29.99 | 2,341/29.99 | 5,400/29.99 |
| Steady p99 / p99.9 / max (ms) | 56.51/63.14/78.63 | 59.73/63.37/78.09 | 42.07/63.11/92.52 |
| Steady frames >50 / >125 / >250 ms | 24/0/0 | 24/0/0 | 49/0/0 |
| Process peak working set / commit (MiB) | 2,662/3,734 | 2,559/3,612 | 2,659/3,651 |
| CPU p95 (logical cores) | 0.47 | 0.49 | 0.46 |
| Busiest own GPU engine p95 | 47.1% | 43.9% | 43.8% |
| Maximum sampled dedicated GPU memory (MiB) | 934 | 934 | 964 |

All three used ticks 98673 through 103792. All 320 unique decision samples
were present on the first pass, 12/12 rigs animated and each tile reported
~30 Hz. No >125ms frames **after** the measurement gate; startup is separate.
The short paired fight did not show a frame-time tail improvement. The 180s
test rewound twice; not a full match. Median private memory by 30s bins was
2,505/2,507/2,507/2,582/2,581/2,581 MiB while sampled dedicated GPU memory
shifted from 934 to 964 MiB. One step then a short plateau does not establish
a leak or a leak-free 40–60 minute broadcast. WDDM busiest engine is not
total adapter occupancy; no game, encoder or concurrent stream was measured.
