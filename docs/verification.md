# Verification and performance

These are measurements from the Windows test machine using an NVIDIA GeForce RTX 3070 on Vulkan. Rates are for the observed package, asset revision and captured scene. Verify the same program and asset version on the host computer.

## Startup and preview readiness

`--benchmark` reports startup separately from its steady-state frame statistics. The `startup` object includes seconds from process launch to the first update, map assets, GPU readiness and any readiness timeout. It records startup frame p95, the longest frame, and the number of frames exceeding 50 or 250 ms. The time before the window starts updating is reported as a launch interval. `--legacy-startup` provides a comparison with the same renderer, early presentation and unrestricted uploads.

Director keeps the loading panel visible while it renders the initial camera targets. It checks the required map images and scene meshes in the render world, pending pipelines, and four consecutive settled render frames before revealing the new view. The initial rehearsal clock stays at the first pose while this happens. Uploads use a soft 32 MiB per-frame budget; single large assets can exceed it. Focus can still take time to load and spawn the detailed scene. Startup telemetry counts those long frames even when they occur behind the loading panel.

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

## Performance experiments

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
- Connect to the tournament relay with the actual observer account and network. Check roster slots, all binding cuts, feed loss and reconnection. Measure preview lead against the game client and the OBS output.
- Keep a fresh package build and its local reports together. Compare after game updates because models, materials, map resources and the relay protocol can change.

Open gaps include layered materials, matching some base lighting and foliage, complete hero animation states and exact Source 2 ability effects. The measured grid rate is local, with no combined tournament-network and OBS performance certification. The private or event-lobby feed still needs an end-to-end booth test.

## Dash render audit

Set `DEADLOCK_DASH_TRACE` to an output directory and `DEADLOCK_DASH_SLOT` to a one-based player slot on a normal rehearsal run. For Single view, open the same slot. The audit samples the selected camera's visible-entity list after Bevy's visibility pass and captures a sequence of frames. Run frame-time comparisons separately with the audit disabled.

Run `tools/check-director-dash-trace.ps1 -Trace $tracePath -RequireTick 113372` to fail when every mesh is culled on a frame where a loaded dashing hero's torso is inside the view. Omit the required tick when exercising another clip or camera.

Match 147950421 reproduces the former Geist disappearance around tick 113372 in slot 10. The pre-fix camera submitted zero of fourteen skinned meshes while the head and pelvis projected well inside the viewport. The animated pose root canceled authored travel on the skin, but carried the static mesh bounds backward. The bounds now include the replay-centered projection of the bind pose, while retaining the original bounds for accessories.
