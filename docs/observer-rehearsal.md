# Camera recommendations: local 3D rehearsal

From **native/** in PowerShell, with the usual native assets and a local Deadlock installation. This is the Multiviewer itself, not the web trial. There is no need to run Deadlock or OBS.

```powershell
$cuts = Resolve-Path '..\..\temp\deadlock-multiviewer\2026-12-14-cuts'
$demo = Join-Path $cuts '4\144508467.dem'
.\target\release\deadlock-multiviewer.exe --replay-file $demo --dlns-window 19361:24481 --dlns-pov 10 --dlns-mode mix
```

If the release binary has not been built from this checkout, first run `cargo build --release` in the same folder. The first launch can spend time scanning the demo prefix, preparing the map, and warming up the renderer.

- Blue **SIM** means your local choice, not a confirmed broadcast. With no `--dlns-pov`, double-click a live, visible tile to choose it. No selection is inferred from focus, a forecast, or the recorded operator's future actions.
- A single soft gold pulse and a steady bright rim mark **one** suggestion. Double-click its tile to accept, another to override, or press **Skip**. The shrinking bar at the top is the remaining response window (up to two seconds), not a countdown to a kill. Ignoring a suggestion does not switch the camera. No automatic return. No commands to the game from rehearsal tile clicks.
- Switch between **Alerts** (existing control, including its original multi-cue behavior), **Window**, **Mix**, and **Muted** without rebuilding. Normal startup is unchanged. For a fair comparison, relaunch with the same window and POV, changing just the mode: switching in place preserves the quota. Stay on the replay; opening live input disables this experiment.
- The example starts ~302.5 seconds into the demo, not necessarily 5:02 on the game clock. Start with #10; a first prompt for #9 is expected ~5.25 s into playback. Take it manually. Look for a prompt for #3 ~23.5 s in. Waiting or choosing a different tile changes the baseline and can change later prompts. The clip loops. The current simulated camera is retained across laps; the offer budget resets.
- Windows are inclusive 64 Hz ticks, aligned to `1 + 16k` at the start, up to 7,680 ticks. Use numbered local files. Other available recordings: APAC #4 144525386; #5 148439288, 148454807 and 148469221. These are not assumed to have the same camera sequence.
- Try `--dlns-lead 18` for the short horizon or `--dlns-lead 15` for no new suggestions. These are simulated ingress delays, not live lead measurements. Allow two seconds of objective history. At each 4 Hz start we cap the available prefix by the actual last tick, reserve 125 ms and require 19.75 or 16.75 more seconds of complete samples. No padding missing data. At the end of the clip the window shortens, then no further recommendation is made. Clock gaps, stale data and ambiguous cameras cause abstention.
- For private diagnostics append `--dlns-log .\target\trial-01.ndjson`. Use a new file each time. **Do not show this file on air**. It records confirmed SIM input, timing, losses of synchronization, effective horizon, proposed score and eligibility vectors, recommendation, budget/decline reason, expiry and reaction. Public slots are 1–12; the nested planner decision uses zero-based indices. No log is created by default.

## Recheck the comparison

The documented rehearsal is independent of Python. The following **test-only** commands are for an existing research checkout. From **native/**, set `$cuts` and `$demo` as above, and provide `PROTOC` and `DEADLOCK_DIR` if not detected. Do not run these concurrently with another native job or the viewer.

```powershell
$env:PYTHONPATH = (Resolve-Path '..\..\temp\deadlock-multiviewer\2026-12-14-angles\lib').Path
$env:RUST_TEST_THREADS = '1'
$env:DLNS_TEST_REPLAY = $demo
$env:DLNS_PARITY_DIR = Join-Path $cuts '4'
$env:DLNS_PARITY_MATCH = '144508467'
$env:DLNS_PARITY_SCORES = Join-Path $cuts 'test\scores.csv'
$env:DLNS_GEOMETRY_FIXTURE = (Resolve-Path '..\..\temp\deadlock-multiviewer\2026-12-14-dlns-integration\geometry-144508467.json').Path
cargo test --bins
cargo test --bins dlns:: -- --ignored --nocapture
cargo test --bins mix_apac_grid -- --ignored --nocapture
```

The last check plays this 80-second Mix clip twice with no clicks at 32 simulated frames per second. It checks all twelve border and timer states, the slot label and Skip in the actual HUD components, not GPU pixels or human perception. With #10 kept throughout, expect #9 at 5.25 s, #3 at 23.50 s and #4 at 48.50 s, two seconds each.

Only the separate 64-frame camera comparison needs the private geometry fixture (SHA-256 `a441838e9954a4e024f33b9b4587913999e485c0af21024b4861e70f7f760e9b`). If it is unavailable, omit its variable and use `cargo test --bins dlns:: -- --ignored --nocapture --skip matches_reference_frames`, noting the skipped test. Neither the recording nor the fixture is bundled.

The recorded planner comparison uses `.views.npz` and synchronized 4 Hz labels; only the **current** recorded slot is passed to Rust. All three profiles and both horizons share a common prefix with 79 complete future samples. The offline research scheduler can pad the end with zeros. Its own complete results must still match the saved CSV, but any out-of-prefix cues are listed separately, not called matched. Short-horizon operation near the end is covered separately by runtime tests. The simulated rehearsal never reads those labels. The APAC end-to-end test instead decodes 3,601 actual 64 Hz frames, verifies the direct event stream, message-time health denominators and recorded net worth, and exercises the manual selection state machine.

Static visibility uses the native camera profile and collision BVH, not the actual pixels OBS receives. The renderer and exported research data can differ on edge frames (including hero life state). The trial does not measure observer preference, change live controls, infer a live lead from the replay, or certify an on-air feed.
