# Replay and rendering acceptance

Use this with the [six assignments](README.md). Every track needs positive, negative, reset and adverse cases. Begin with a failing observation, add the smallest fix, then repeat the exact case. Keep signal, simulation, draw submission and reference equivalence as distinct results.

## What was measured on 2026-12-12

The source snapshot included the pending native, extractor and bridge work on top of `abf8612`. The installed client and server reported 6913, SourceRevision 11337474. Tracking was at `f01138fa`. The Citadel, Core and Midtown **directory tree** hashes matched the [6912 inventory](../parity-audit.md). Check them again before using that inventory. A directory hash does not identify a replay build.

- 18,022 Citadel and 57 Core particle definitions. All 18,079 parsed read-only with ValveResourceFormat 21.2.7894. Traverse enabled child edges, ignore disabled operators, count each reachable class once per root. There were 237 different classes and 69 matching names among the native branches. 8,596 roots had at least one unmatched class. This includes debug, child and inactive resources.
- 15 historical demos and one bundled broadcast supplied 834 root IDs and 1,454,216 direct creates. Resolve canonical uncompiled paths with `shared/source2_resource.rs`. Check the known Geist hash tests and reject collisions. Never count the reference trace with interpolated origins as an additional demo. 596 roots had an unmatched operation, including three on dedicated paths. The 593 remaining rows in the planner have 911,148 starts. Seven observed graphs had no enabled renderer. The four with only unhandled renderer types were both Lash lock/throw cables, Vortex Web tether and heavy melee activation light.
- 42 non-disabled, non-development heroes excluding base and target dummy supplied 168 signature slots. Both GLB sets were present. Violet and Baba were counted separately. 135 slots referenced a distinct observed graph with a missing operation after filtering shared slots, generic paths, preview names and five special render paths. Verify ownership by packet before attributing a bug to a cast. The other 33 still need fixtures.
- 173 upgrade definitions without an explicit disabled value, including 50 non-passives. 63 referenced at least one observed graph with a dependency gap. Test current availability separately. Inspect all 850 ability blocks including helpers. Preserve unresolved references such as the two Solomon weapon tracers. Check for build changes before classifying a resource as absent.
- Treat old batch figures such as 310 admitted graphs as historical. The new importer, projectile logic, world props, camera profiles and AG2 evaluation already exist. Reproduce current behaviour before porting any old recommendation.

## Local checkpoint on 2026-12-13

The WIP at `e0fbe20` passed the native binary tests with four test threads, 368 passed and six ignored. The extractor binary tests passed all three with local protoc. The four existing Node suites passed 17 tests. These totals describe the test harness result. Some tests return early without local inputs. Repeat the checks against the actual inputs when starting a new pass.

The six ignored cases cover full-demo alerts, the mounted first-form rebind, the recorded Grid AG2 window and three mounted socket pose checks. Record prerequisites and run those explicitly for the affected work. Keep client equivalence and performance open until separately measured.

## Repeatable short test loop

1. Reproduce the smallest adverse case first. Run focused unit checks together, then the shortlist of relevant recorded windows or mounted cases. For local Rust checks, use one compiler job and one test thread at below-normal priority; do not start a second compiler or reader while the guarded test tree is active.
2. Keep the fixture identity, tick boundary, mode and expected result unchanged. Retain one immutable bounded decode when several checks need identical frames. Report compiler and linker time separately from the tests. A fixture skipped due to missing input, a different range and an isolated positive are not replacements for a failing recorded integration case.
3. Group shared-runtime changes at a single verified revision for independent follow-up. Run the expensive full suite at the integrated acceptance stage, not after every isolated edit. Keep strict inputs and evidence checks intact. Record CPU geometry, command submission, GPU visibility and pixel comparison as separate stages; headless tests cannot supply the last three by inference.

For scale, the historical full-9 had a cached Cargo preparation of 1.77 seconds and 1206.64 seconds of tests (457 passed, four failed, 21 ignored). The reviewed P17 focused series had 26.85 seconds of tests and one 61-second compilation/link; P17b had 10.58 seconds of tests and one 32.80-second compilation/link. These were different scopes, not a comparable speed-up of the full suite.

## Parry trace selectors

These are ordered particle commands from the historical `*-commands.ndjson` files in the local `2026-12-07-full-vfx-audit` directory. They can also be regenerated using `audit-particles` with `--trace` below. Reconcile resource IDs, owner handles and packet order before interpreting a changed trace. A handle here identifies the raw owner in the recording. Verify the pawn and hero using the entity stream.

| Match | Owner handle | Active index and first tick | Success index and first tick | Soft destroy of active | What to test |
| --- | ---: | --- | --- | ---: | --- |
| 141230379 | 16646235 | 1930 at 3698 | 1932 at 3706 | 3707 | Eight-tick separation, independent active and success lifetimes |
| 141230379 | 10666063 | 4485 at 6433 | 4486 at 6433 | 6434 | Same-tick ordering, neither phase suppressed by the other |
| 50403789 | 3000474 | 282 at 2961 | No direct success in the interval | 3009 | A direct active start alone must not emit a synthetic success. The first recorded success in this match is at 10275. |
| 90440376 | Resolve from trace | First Counterspell start at 4010 | First Counterspell success at 4011 | Resolve from trace | Summary only, 30 starts and 19 successes across the match. Confirm owner and instance pairing before using this as a positive. |

For both successes in 141230379 the order is create, bind point 1 to attachment 3 on the same handle, then release the index, all at the success tick. The active effect has point 1 set to `[0.75, 0, 0]` at creation in all three raw cases. Preserve this input unchanged until its authored meaning is established. The destroy packet has `immediate=false`. Test the lifetime of the tail separately. Replay the same window a second time after seek and reject duplicate onsets.

The canonical uncompiled resource hashes are `ea4556457abca994` for active, `591a05be92c523b1` for success, `095e6f8f8f5d94bf` for victim debuff, `6b4f505eb46ba97f` for Counterspell and `5db9233343422aeb` for its success. Use hexadecimal strings to avoid rounding in JavaScript. Historical SHA-256 digests of the **trace files** are below.

- `141230379-commands.ndjson` — `216deee528a626d0e0621b3f9821d97f2c597c3dff45c0cf6ce9b763d397f936`
- `50403789-commands.ndjson` — `bae359df6ee7e70164140bcb2158f28ad1b84c21e60fbf79303fab309f950d69`

## Fixture matrix

Ticks are per source. Reopen timing if the input digest changes. Use explicit serials and slot maps from the recording. Counts of observations are controls for extraction only.

| Case and owner | Source and selector | Required assertions |
| --- | --- | --- |
| Parry B, D, F | Search the 16 inputs by resource ID and full handle. Historical active 639, success 206, Counterspell active 35 and success 21, victim debuff zero direct starts. | Find owner state before, during and after plus success or miss. Test cancelled dash and simultaneous heroes. A missing direct victim start is a missing source case. Never infer 206 unique successful duels. |
| Ultimates B | Resolve VData slots and actual 365 names. Legacy raw key substitution missed 29 fourth slots and matched 3 other slots. | Compare per-key confusion matrix and observed events separately. Verify copy, renamed key, empty channel, duplicate completion and alert timing. |
| NPC fire C, E | Bundled 111943–114246. `tools/check-npc-fire.py` takes shots then raw PM trace. Two boss muzzles at 111956 and 111963. | Assert 126 standard and 75 medic primary plus two boss variants and 56/10/4 drain neutral joins. Reject 155 controls and shifts by a tick. Flight requires separate evidence. |
| Kelvin C, D, F | 115804130, inclusive 3740–4232, slot 2, pawn 76, eight slots, mask 0x0ff. Launches 3761 and 4229, impacts 3765 and 4231. Ordinary negative shot 3853. | Both 493-frame window and half-open flights [3761,3765) and [4229,4231). Require nonempty draws before impact for eligible views, check retirement on next refreshed tile. Ice Dome is separate. |
| Baba C | 116596729. Fire 3849 to 3908. Barrier 6199 to 6212. | Distinct replacements, no default silence projectile. Check unobserved intervals after the initial segment and unique termination. Mark predicted positions explicitly. |
| Barrel C, D | 90433228. Entity 2918, serial 756, t2192–2224. Origin control t2195. Burn and ready follow t2196. | Verify world cell, absolute alignment, follow through 2219, independent frozen endcaps and one burst at 2220. Rewind and count duplicate burn requests versus submissions. |
| Geist C, D, F | Bundled Essence Bomb launch 112141/112597/113909, warnings 112196/112605/113924, bursts 112247/112656/113975. Life Drain instance 84005 at 114037. | Separate launch, warning radius, burst and residue. First residue present through 112630, gone 112631. Beam endpoints include a neutral, CP4 bright, expiry and rewind. |
| Victor B, D, E | Bundled 113403–113821 and 86 historical aura starts. | Check owner motion, CP2.X radius and CP2.Y time divisor separately. Compare surface layer, boundary, body samples, stop and owner-only screen state. |
| Abrams B, D | Look for Siphon Life with no, one and several victims. Historical debuff 1,109 direct starts, buff zero. | Confirm caster activation and CP1.X source. Vary radius modifier. No fictitious targets and no caster effect per victim. |
| Pocket and Infernus B, C, D, E | 90440376 and recorded particle corpus. | Prove each ability independently. Barrage cast, Flying Cloak radius and recast, Satchel visible–hidden–visible, Affliction target interval, Flame Dash trail expiry. |
| Objectives and summons E | Bundled effigies, Bounce Pad, air vents and bridge spawners. 115804130 Dome, 116596729 McGinnis and overrides. | Distinguish model, mesh mask, spawn, lifetime, animation, visibility and retirement. Test allied and enemy material, missing GLB and cold async decode. |
| Patron and Dynamo E, C | 118405647. Stream to locate transitions. Test `real_demo_verifies_patron_phase2_core_and_dynamo_wave_projectile`. | Bound memory. Test ordered phase and core masks including healthless entity. Independently validate the wave width, radius, model and submitted draws. |
| Remaining projectiles C | Bundled Warden and Walker. Locate Grey Talon trap and owl, Paradox, Pocket and airborne McGinnis by token and event. | Require placement and terminal evidence, miss, removal and two concurrent launches. A deployment fixture cannot prove flight. |
| Rigs E, F | `tools/check-ag2-window.py`, `recorded_grid_ag2_window` and camera tests. | Test real rig and LOD mappings, transforms, attachment continuity, movement, dash, zipline, crouch, aim, zoom, model switch and respawn in every cadence. |
| Map C, F | Midtown, Core black, `sigil_markings_01`, `drip_a`, overlays, Mid Boss, tunnel and Doorman probes. | Confirm retained ordered decals, coverage and occlusion, zero invalid all-zero tint masks, layer and material substitutions, volumes and dynamic prop inclusion. |
| Data gap A | A current-build subject absent from all recordings. | Return needed source, world state, participant and tick range. Classify as missing fixture. No green test from a conditional early return. |

## Commands that exist at the WIP baseline

Run from the root unless a directory is indicated. These examples assume a writable, unique local report directory in `$Run`. Set `$Demo` to the input being tested, `$KelvinDemo` to 115804130.dem, `$KelvinModel` to the exact model cache key resolved in this build. Never point output at user captures. Use approved local binaries where builds are outside scope. Only use plain `cargo build --release` for a requested release.

```powershell
Push-Location native
try { cargo test --bins } finally { Pop-Location }
Push-Location extractor
try { cargo test --bins } finally { Pop-Location }
node --test tools/hero-animation-assets.test.mjs tools/hero-dash-assets.test.mjs tools/multiviewer-bridge.test.mjs tools/particle-sprite-size.test.mjs tools/parity-plan.test.mjs
```

Check each exit code. For memory pressure set `RUST_TEST_THREADS=1` in the process. Use a valid local `PROTOC` if absent from PATH. Record all skipped, ignored and failed cases. A focused rerun does not replace the required native suite. On OOM stream the relevant prefix or build an isolated bounded fixture, keep the full failure in the report.

```powershell
$Extract = '.\extractor\target\release\deadlock-multiviewer-extractor.exe'
$Broadcast = '.\native\assets\demo\broadcast.bin'
& $Extract audit-particles $Broadcast "$Run\broadcast.json" --trace "$Run\pm.ndjson"
python -B tools/check-npc-fire.py native/assets/demo/shots.ndjson "$Run\pm.ndjson"
& $Extract audit-projectiles "$Run\projectiles.json" $Broadcast $Demo
& $Extract audit-world $Broadcast "$Run\world.json"
& $Extract audit-animation $Demo "$Run\poses.ndjson" 3740 4232
& $Extract audit-pickups "$Run\pickups.json" $Broadcast $Demo
```

Use a fresh shell for the following scoped diagnostic example. A general benchmark with the cue variables set cannot establish a full-grid baseline. `DM_DEMO_WINDOW` currently accepts .dem only, inclusive 1–16384, at most 1,024 ticks. A normal window requires a full starting roster. A model cue audit accepts stable partial rosters. For later ticks use a streaming inspector with a bounded retained interval. Decode the preceding packet state. Never feed an arbitrary binary slice to Haste.

```powershell
$Viewer = '.\native\target\release\deadlock-multiviewer.exe'
$env:DM_DEMO_WINDOW = '3740:4232'
$env:DM_CUE_AUDIT_MODEL = $KelvinModel
$env:DM_NO_FOCUS = '1'
foreach ($Mode in 'full','balanced','low') {
    & $Viewer --assets native/assets --replay-file $KelvinDemo --cadence $Mode --benchmark "$Run\kelvin-$Mode.json" 2> "$Run\kelvin-$Mode.err"
    if ($LASTEXITCODE -ne 0) { throw "Grid audit failed for $Mode" }
}
& $Viewer --assets native/assets --replay-file $KelvinDemo --focus 2 --benchmark "$Run\kelvin-focus.json" 2> "$Run\kelvin-focus.err"
if ($LASTEXITCODE -ne 0) { throw "Focus audit failed" }
```

Inspect machine-readable results and `DM_CUE_AUDIT` entries. Current model-key logging is limited to matching mesh submissions. Use A07 to resolve shared meshes and sprite or ribbon attribution. Fail the affected case if there is no recorded positive or expected retirement. Never request screenshots for these runs.

## Final integrated checks

1. **Replay stability.** Compare a clean run, pause/resume, loop, rewind, match replacement, duplicate tick and reconnect. Verify byte-stable identities and tolerances fixed before each numerical experiment. Preserve old normalized input and reject invalid data safely.
2. **Geometry.** For any mesh decoding, geometry or LOD work test synthetic UV0 seams, UV1 chart splits, coplanar trim folds, open borders and real VPK models. Require zero bridges between disjoint original UV/topology components, bounded UV0 and UV1 edge density against the original, preserved area, boundary and per-axis AABB. Include degenerate inputs. Reject unexplained missing trims. Exercise existing `map_vpk/world.rs` tests and add missing invariants.
3. **Views.** Compare culling, PVS, indirect coalescing, live slot masks and range checks to a reference implementation, including empty and stale tiles. Test all 12 slots, wrong-team and hidden controls, visibility changes, resize and Focus switch. Distinguish per-view draw submission from client equivalence.
4. **Cost.** Run isolated `--benchmark` reports for identical complete 12-player sources and settings in all cadences and separate Focus. Measure at least a cold start and repeated warm runs, retain run order, p95/p99, worst refreshed tile interval, CPU, GPU and memory where instrumented. Compare against same-machine baseline variance. Investigate regressions or keep the feature experimental. Do not mix capped, uncapped, eight-player and live samples.
5. **Compatibility.** Account for unchanged cache, wire, package, settings and version markers. Test stale or missing archives without overwriting existing caches. Keep scripts, diagnostics, documentation and tests in source control. Keep VPKs, generated game assets, captures, personal paths and raw reports local.
6. **Client boundary.** If parity depends on game-only poses, effects, timing, audio or spectator state, record the missing reference and exact scenario needed. No visual inspection by agents. Use deterministic client telemetry or a separately authorized numerical comparison. Keep the case open until evidence exists.
