# Verification and performance

These are measurements from the Windows test machine using an NVIDIA GeForce RTX 3070 on Vulkan. Rates are for the observed package, asset revision and captured scene. Verify the same program and asset version on the host computer.

## Startup and preview readiness

`--benchmark` reports startup separately from its steady-state frame statistics. The `startup` object includes seconds from process launch to the first update, map assets, GPU readiness and any readiness timeout. It records startup frame p95, the longest frame, and the number of frames exceeding 50 or 250 ms. The time before the window starts updating is reported as a launch interval. `--legacy-startup` provides a comparison with the same renderer, early presentation and unrestricted uploads.

Multiviewer keeps the initial camera frames empty while it prepares their render targets. It checks the required map images and scene meshes in the render world, pending pipelines, and four consecutive settled render frames before revealing the new view. The initial rehearsal clock stays at the first pose while this happens. Uploads use a soft 32 MiB per-frame budget; single large assets can exceed it. Focus can still take time to load and spawn the detailed scene. Startup telemetry counts those long frames even when they occur while previews are preparing.

Two process launches per path used the same release build, packaged replay and a 1440 × 900 window. The runs did not flush the operating-system asset cache. The twelve-camera grid revealed the preview at 1.87–2.06 s, with a longest frame of 0.31–0.34 s. The grid's steady p95 was 10.20–10.33 ms. Focus revealed at 5.60–5.67 s. Its longest startup frame was 1.41 s in both legacy runs and 1.21–1.22 s with the new path. Those long Focus frames still occur during preparation. The repeated legacy launch with warm file caches reached GPU readiness at 5.72 s. Its first run was substantially slower to reach readiness, and is retained in the raw results.

## Imported particles

The recorded particle regression checks two Warp Stone casts, 201 lane trooper muzzle flashes and 70 neutral muzzle flashes using exact same-tick shot matches. The particle export regression checks alpha-only texture conversion against known pixel values. The native renderer's `--screenshot-tick` capture holds the requested rehearsal tick through scene warm-up before taking the image.

A local release A/B run covered ticks 112104–112872 at 1440 × 900 in the twelve-camera preview-atlas grid, with full-rate playback and no particle diagnostics. The previous effect path measured 145.45 FPS and 9.27 ms p95. The imported particle path measured 144.47 FPS and 9.22 ms p95. These runs cover the recorded fight's concurrent effects. There is no official-client visual comparison in this measurement.

## Packaged rehearsal evidence

The promoted package was tested using the recorded Midtown match **147950421**. Full rate and Holliday Single view were uncapped. The three recorded runs used the authored map assets and twelve animated rigs. Historical reports and screenshots were saved under `dist/Verification/Midtown`.

| Run and report | UI FPS | Camera refresh | p95 frame | First steady render |
| --- | ---: | ---: | ---: | ---: |
| `Full.json`, twelve atlas cameras | 48.88 | 48.88 Hz minimum across 12 | 26.95 ms | 16.90 s |
| `Balanced.json`, staggered grid | 100.40 | 46.92 Hz minimum across 12 | 14.78 ms | 7.65 s |
| `Holliday.json`, one detailed camera on a recorded zipline section | 246.31 | 246.31 Hz | 4.66 ms | 17.34 s |

Full rate measured 1,468 frames after readiness. Asset readiness was 14.39 s on that run. It cleared the observed twelve-camera target of 30 Hz with a p95 below 33.33 ms. The grid target of 200 FPS would require a 5 ms frame budget with all twelve views; the measured 246.31 FPS applies to one focused camera. Holliday's selected zipline state was active on 2,465 sampled frames in that trimmed playback. The report's ticks can wrap when the trim loops.

A previous packaged smoke run connected to active public match **148006448** via the API compatibility path. Its `dist/Verification/Live.json` report recorded 59.24 UI FPS in Balanced, p95 30.74 ms, twelve animated rigs and advancing demo ticks 64576–68608. That report predates the final atlas-grid comparison. Treat it as evidence of public live functionality and the compatibility path. See [Telemetry](telemetry.md#measure-preview-lead) for how the separate roughly 20-second terminal lead was measured.

The native Steam lookup resolved match **149061849** with Steam running and Deadlock closed. The local SourceTV reader rendered all twelve rigs and advanced from tick 36976 to 38302. With Deadlock open on the same Steam session, the separate lookup timed out. Opening the SourceTV link directly worked alongside the game in match **149064836**, with twelve rigs and advancing ticks 30118–31482. The running game process remained responsive.

## Steam reply routing with Deadlock open

On December 6, 2026, three runs of the release lookup timed out waiting for the coordinator welcome while Deadlock was running. The game's console recorded all fifteen replies to the helper's five welcome requests per run. In a separate probe, the helper sent one `SpectateLobby` request for an unused match ID. Steam accepted the send, and Deadlock logged the `9110` reply in the same second. The helper's receive queue stayed empty. This reproduces the failure before SourceTV access, with the VPN configuration held constant.

An explicitly created Steam IPC pipe with manual dispatch sometimes received the matching job reply. In six alternating trials on that pipe, the helper received all three replies while polling at 1 ms and two of three while polling at 30 ms. Deadlock received the remaining reply. A separate pipe therefore did not guarantee isolation. The exact dispatch rule inside Steam was not established.

To reproduce the welcome timeout, run `deadlock-multiviewer.exe --resolve-broadcast 999999999` while Deadlock is open and compare its timing with the game's `console.log` when console logging is enabled. A normally routed lookup for that fixture reports that no live broadcast was found. A coordinator timeout with matching `4004` entries in the game's log identifies the reply-delivery problem. Valve documents the shared Steam connection and coordinator receive API separately. [Steamworks IPC](https://partner.steamgames.com/doc/sdk/api) · [ISteamGameCoordinator](https://partner.steamgames.com/doc/api/ISteamGameCoordinator)

For private match **149111745**, the coordinator returned a SourceTV address. The same address returned HTTP 404 on `/sync` over HTTP and HTTPS, with Valve reporting that the broadcast had not started. The release lookup also showed the separate Steam reply-routing failure on another attempt. The app now retains the resolved address for the selected match across feed restarts and reports the HTTP status when opening Valve SourceTV fails. This fixture establishes the missing feed for that match at the time of testing. Testing other bot lobbies requires independently confirming whether each server publishes a broadcast.

In the current Deadlock build, a successful Watch connection to public match **149152836** logged its keyed Valve relay URL in the client connection message. That address returned HTTP 200 on `/sync` at tick 107717 and delivered two subsequent delta fragments through tick 112516. After Deadlock was closed, the packaged executable returned the same address for that ID and decoded live tick 136710. Neither command started a Steam lookup worker. The raw address is omitted from this record. The Watch log parser uses the connection message and SourceTV stop marker to identify the current stream. An explicitly requested Match ID can also reuse its previously logged address after the game leaves Watch.

## Performance experiments

### Grid renderer profiling

Use the same executable, replay, physical window size and asset tree for each comparison. Run throughput samples with profiling disabled. Add `--render-profile` to a separate `--benchmark` run for CPU and GPU render pass timings, shader and clipping counters where supported, and the number of submitted visibility entries across active views. Each pass statistic sums measurements with the same diagnostic sample time before calculating p50 and p95. CPU and GPU pass times can overlap. The visibility count samples Bevy's completed visibility lists and camera activation counts describe scheduled views.

| Option | Experiment |
| --- | --- |
| `--grid-views 1\|3\|6\|12` | Select a fixed, evenly spaced subset of the twelve Grid cameras. Hero and world evaluation continue for the whole match. |
| `--grid-far-cull` | Reject preview map bounds beyond the fog distance for each camera. The conservative bound keeps intersecting cells visible. |
| `--grid-indirect` | Allow the Bevy GPU preprocessing and indirect draw path for Grid cameras on supported adapters. |
| `--grid-rigid-props` | Submit eligible opaque or masked, single-primitive breakables with shared mesh and material handles and a composed root transform. Other objects continue through GLTF scene instancing. |
| `--grid-batched-tracers` | Group legacy shot ribbons and flashes into one dynamic mesh per material. Imported sprites, ropes and other particle draws keep their existing paths. |

Use paired captures at identical ticks to compare the skyline, tunnels, silhouettes and effect visibility. Record minimum tile refresh along with frame p50, p95 and p99. Keep options explicit when comparing the experimental rendering paths.

On the bundled replay segment starting at tick 112103, an RTX 3070 with Vulkan at 1440 × 900 ran 1, 3, 6 and 12 active Grid cameras at 211, 175, 140 and 95 FPS with profiling enabled, distance culling and compact Grid models. The 12-view opaque pass fell from 8.45 to 5.27 ms GPU after both changes. Enabling indirect draws lowered CPU recording for that pass from 5.26 to 1.09 ms but reduced total throughput to 89 FPS. In separate throughput samples, the two unbatched controls reached 98–100 FPS and the two combined breakable and tracer batch runs reached 93–95 FPS. These were five-second samples from one replay. Use longer captures of active fights and underground routes to qualify defaults. A 180 FPS target gives the complete frame a 5.56 ms budget.

### Earlier renderer experiments

| Experiment | Observation |
| --- | --- |
| Display detailed PBR Midtown from twelve cameras | A comparison reached about 16.25 FPS with p95 around 84.96 ms. Too expensive for the observed grid target. |
| Batch the same prepared geometry and sample shared albedo arrays | Draw groups fell from 5,851 to 1,898. It improved the twelve-view hot path without a second aggressive geometry simplification stage. |
| Compare atlas spatial cells on the same captured workload | 18 × unbounded height × 18 yielded about 44.60 FPS and 29.8 ms p95. 12 × 24 × 12 yielded about 49.10 FPS and 27.19 ms p95 and was selected. |
| Test a shorter draw distance | 36 scene units did not improve the tested material throughput sufficiently. Default remains 45. |
| Experiment with extra occlusion checks | One previous stage dropped preview refresh from about 6.7 Hz to 5.5 Hz while UI changed little. The tested implementation was left out. |
| Try a DX12 backend | A local sample stalled and could not provide a comparable steady benchmark. Vulkan is the verified backend for these results. |

Compare equivalent time spans, camera count, output size, present mode and package. Capture warm-up, actual tile refresh and frame-time tails. A UI at 60 FPS can coexist with a much slower tile rate if updates are staggered or the scene is still loading. A simplified or empty-map sample measures a different workload.

## Acceptance checks

- `cargo test --release --locked --manifest-path native/Cargo.toml cameras::tests` replays recorded dashes through the production camera system. It checks active cameras, the hero's render layer and body framing in both modes. The wall scenario repeats with every exported hero ID.
- `node --test tools/hero-dash-assets.test.mjs` checks the exported regular and LOD hero meshes and scale tracks on shared skeleton roots in dash and fallback clips. Both checks use locally prepared assets.
- `cargo test --release --locked --manifest-path native/Cargo.toml dash_root_correction` checks the actual frustum intersection after a representative dash root correction.
- The automated package test checks startup outside the source directory, scene and rig readiness, twelve players, screenshot output and optionally a throughput floor.
- Use the actual host's installed archives and build a package with both map paths. Inspect the base, lanes, decals, foliage and hero silhouettes after warm-up. Check animation while standing, turning, running and riding a zipline. Inspect missing, rejoining and eliminated slots.
- With the intended game client and OBS recording on the target hardware, run Full rate for a representative interval and record minimum per-camera rate, frame-time p95, warm-up, OBS dropped frames and operator input response.
- Look up the tournament match on the event network. Check the roster in both grids, feed loss and retry. Measure preview lead against the game client and the OBS output.
- Keep a fresh package build and its local reports together. Compare after game updates because models, materials, map resources and the relay protocol can change.

Open gaps include layered materials, matching some base lighting and foliage, complete hero animation states and exact Source 2 ability effects. The measured grid rate is local, with no combined tournament-network and OBS performance certification. The private or event-lobby feed still needs an end-to-end booth test.

## Dash render audit

Set `DEADLOCK_DASH_TRACE` to an output directory and `DEADLOCK_DASH_SLOT` to a one-based player slot on a normal rehearsal run. For Single view, open the same slot. The audit samples the selected camera's visible-entity list after Bevy's visibility pass and captures a sequence of frames. Run frame-time comparisons separately with the audit disabled.

Run `tools/check-director-dash-trace.ps1 -Trace $tracePath -RequireTick 113372` to fail when every mesh is culled on a frame where a loaded dashing hero's torso is inside the view. Omit the required tick when exercising another clip or camera.

Match 147950421 reproduces the former Geist disappearance around tick 113372 in slot 10. The pre-fix camera submitted zero of fourteen skinned meshes while the head and pelvis projected well inside the viewport. The animated pose root canceled authored travel on the skin, but carried the static mesh bounds backward. The bounds now include the replay-centered projection of the bind pose, while retaining the original bounds for accessories.
