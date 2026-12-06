# Particle reference replay

Run the Source 2 Viewer particle simulation directly against local compiled definitions. The tool reads the archives in the supplied order and leaves the installation untouched. Its output is a diagnostic report of replay events, simulation snapshots and gaps. It does not produce render assets or require the Multiviewer renderer.

Use PowerShell 7, .NET SDK 11 and the existing Rust extractor toolchain. The runner uses Source 2 Viewer library version `21.2.7894`, with dependencies pinned in `packages.lock.json`. The [Source 2 Viewer API](https://s2v.app/ValveResourceFormat/api/ValveResourceFormat.Particles.ParticleSystemSimulation.html) describes its headless simulation.

## Run a recording

```powershell
./tools/audit-particle-reference.ps1 -Recording $recording -GameArchive $gameArchive `
  -AdditionalArchives @($mapArchive, $coreArchive) -Output $newOutputDirectory `
  -TickRate 64 -Ticks @(111990, 111952, 112658, 113405, 114037, 115937)
```

Use the tick rate of the recording and absolute ticks in its packet trace. These sample ticks are for the packaged match fragment. The script accepts paths to already built extractors through `-Extractor` and `-MapExtractor`, or uses locked Cargo builds. Use `-Dotnet` for a .NET 11 SDK outside `PATH`.

The output directory holds the packet audit, an ordered `--reference-trace`, the existing dependency manifest and `reference.json`. `-AllDefinitions` adds every particle referenced by the installed ability and item definitions, including definitions absent from the replay. `-AllParticleAssets` adds every `.vpcf` indexed in the supplied archives to the inventory. Both switches extend the report without creating extracted assets. Particles absent from the recording have static inventory entries only. Supply `-NativeProgramReport` with a report created by `DEADLOCK_PARTICLE_MANIFEST` to cross-check each observed resource against the native renderer's compiled layers and omitted features.

The runner can also reuse a previous manifest and trace. Pass the same archives in the same order as the inventory run.

```powershell
dotnet run --project tools/particle-reference --configuration Release -- `
  $manifest $events $newReport 64 '112658,113405' $gameArchive $mapArchive $coreArchive
```

Pass `--catalog $batchCatalog` to simulate only the selected roots and retain the whole trace's packet counts. Pass `--root-index $roots` to resolve IDs from the complete audit when the manifest's `observed` section came from a different recording. The index and manifest must come from the same archive inventory. A root outside the selected catalog can appear in the report's packet coverage with zero started instances.

For entity-bound fixtures, the extractor can resolve additional position samples from the same recording.

```powershell
& $extractor audit-particles $recording $newObservations --reference-trace-with-origins $newTrace
```

Use the resulting trace as input to the reference runner. It includes absolute origins for indexed particle lifetimes with matching entity serials. A named following attachment uses its recorded world sample and follows the entity's translation. Bone movement, orientation and following after network release remain unresolved. Keep the original `--reference-trace` for packet inspection and archive auditing. The augmented trace contains derived transform commands alongside the original packets.

## What the report records

- `source_audit` carries full-recording decode counters and dependency omissions from the manifest. `event_counts`, `resources` and `commands_outside_known_lifetime` describe the replay prefix through the last requested tick. `last_event_tick` identifies its last applied packet. The archive list records file length and SHA-256 for each supplied VPK file in lookup order. Directory archive hashes identify the tables; external shard files are not hashed.
- `graph_inventory` shows the upgraded authored function lists and their positions, child entries and their enabled status. For simulation functions, `registered` means the pinned library supplies an implementation. It does not attest to each function's providers, parameters or fidelity. Renderer rows have no registration result because the runner does not invoke a graphics backend. Runtime library warnings can be deduplicated across effects. Use the inventory to see every occurrence of an unregistered class. The optional `native_coverage` records the separately supplied compile report and its SHA-256. A compiled program can still lack visible layers or replay inputs.
- `samples` identify simulation lifetimes by serial, network index and create tick. They include particles and child systems, simulated age, requested age, Source-space positions and CP0-relative bounds. A released network index can still have particles alive, even after its reuse. The reference trace carries destroy modes. Legacy `--trace` omits those flags, so indexed destroys are treated as immediate and counted under `destroys_without_mode`. Scoped destroys are matched using recorded owners and most recent bindings. This approximates the client where attachment or owner histories are incomplete.
- The audit reports bind packets without fallback positions, interpolated transforms applied as individual samples, and commands whose payload is not available in the trace. An augmented trace can resolve a bind that was originally missing its position. Exact game collision, official client lighting and render passes are outside the headless runner. Visual comparison still requires the renderer and compatible game footage.

To compare repeatability, run the same input twice and compare the `samples`. To reproduce a single tick, request that tick alone. The runner reconstructs its state from the beginning of the trace in both cases. This checks replay from the beginning and supplies a baseline for a future cached seek implementation.

## Stage all observed graphs for the native renderer

Use the observations file from the audit to stage graphs in a separate local asset directory. All paths refer to the archives the operator supplies.

```powershell
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- `
  import-particle-effects $gameArchive $observations $newImport `
  --archive $mapArchive --archive $coreArchive --extract-all
./tools/export-director-particles.ps1 -Viewer $viewer -GameArchive $gameArchive `
  -AdditionalArchives @($mapArchive, $coreArchive) -Imported $newImport `
  -WorkDirectory $workDirectory -Assets $assetDirectory -AllImported
```

`-AllImported` stages each extracted root and keeps explicit bindings for the roots already in `tools/particle-programs.json`. The native loader admits supported layers and prints rejected root diagnostics. It recognizes compatible instantaneous world-space sprite layers from the graph. Those layers activate only for a world-origin create with a recorded CP0 position. A same-tick release frees the network index and lets the burst run for its layer lifetime. Pooled draw entities are allocated only when a cue is used. Draw order, depth feathering, lifetime variation and movement use the current native approximation. Scene refraction, multiple active textures, screen-space graphs and conditional children require further renderer support.

Add `--all-definitions` to include ability and item references. Add `--all-particle-assets` alongside `--extract-all` to stage every indexed particle graph, including definitions absent from the recording. The exporter reports archive-declared missing roots and stages the rest. Use the native executable's `--particle-program-report <assets-directory> <new-report.json> [new-runtime-catalog.json]` to compile a staged catalog without starting a GPU or a replay. The report lists admitted layers and omissions within their graphs. Rejected roots are written to standard error. The optional runtime catalog contains the admitted entries in the same format as the exported catalog, preserving their explicit triggers. Use it as `combat/particles/catalog.json` in a playback package after verifying the staged assets. During playback, graphics resources are prepared from current and upcoming effect instances, so a large catalog does not upload all of its textures during scene startup.

Compatible sprite and linear rope layers can also consume live control points. Absolute origins come from the entity stream. A named attachment needs a recorded world sample. For a following attachment, Multiviewer translates that recorded offset with the entity; bone deformation and rotation are not reconstructed by this path. A transform packet can also supply a point directly. Literal continuous-emitter rates and delays produce sprite batches at replay tick cadence. Particles without a position lock retain their spawn point. For a finite release, the original lifetime can emit until its authored end without occupying the network index. An indefinite stream stops emission when it loses its index and lets existing sprites age out. Immediate destroy clears the instance. Tracked ropes draw a camera-facing strip with the supported authored width, opacity, and tint curves along its length. The renderer shares the resulting cues across cameras and keeps the existing per-layer sprite budget.

World graph layers evaluate `C_OP_SetSingleControlPointPosition` in authored order. The supported inputs are literal vectors, scaled control-point vectors, and vectors made from literal or direct control-point components. The operator can write an absolute point or transform its input by a recorded point and quaternion. `m_bSetOnce` keeps the first result for the instance, once its required inputs are available. Child layers receive the parent writes before their own writes. Other pre-emission operators and unavailable inputs remain visible as coverage gaps. [Source 2 Viewer operator](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/d0318ae048dcf36a670268c5ed0005b9bd764f2b/ValveResourceFormat/Particles/PreEmissionOperators/SetSingleControlPointPosition.cs)

`C_OP_SetControlPointToVectorExpression` can also build a point from two vector providers. The point evaluator understands delta and relative-position vectors, direct collection age, and uniform scalar draws. Constant draws are stable for a replay instance and varying draws are stable for its tick. The seed is reconstructed from recorded instance identity and operation order. The demo does not supply the internal client random stream. [Source 2 Viewer vector expressions](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/d0318ae048dcf36a670268c5ed0005b9bd764f2b/ValveResourceFormat/Particles/PreEmissionOperators/SetControlPointToVectorExpression.cs)

`C_OP_SetControlPointFieldToScalarExpression` can write one component from the elapsed system age and recorded control-point values. The native evaluator preserves the other components. Stateful interpolation and unsupported mappings remain in the compiler's omissions. Repeated child definitions keep their authored delays and inherited parent writes. Recursion into an ancestor is reported as a cycle.

For cards with multiple enabled textures and an authored alpha reference, the compiler reports the layer as unsupported until the corresponding blend pass is implemented. Drawing only the noise input can expose the rectangular card, as in the gas layer of Abrams's muzzle flash. Other layers in the same graph are compiled independently.

## Prioritize shared gaps

Run the catalog audit after generating a full archive import, a reference inventory with `-AllParticleAssets`, and a native program report from the staged archive. Pass one observation file per recording and add ordered traces for recordings that can establish the inputs to a rendering family.

```powershell
node tools/particle-reference/audit-catalog.mjs `
  "$import/compiled" "$import/manifest.json" $reference $nativePrograms $auditOutput `
  --observations "match=$observations" --trace "match=$events"
node --test tools/particle-reference/catalog-inspection.test.mjs
```

`summary.json` ranks capabilities by candidate roots and by recorded create count. `roots.json` maps each archive root to its enabled graph closure, raw providers and scalar control-point reads, material shaders, external asset references, recorded creates, and native admission. `trace-evidence.json` records packet kinds and association of inputs through the packet that closes each network index. `Release` frees the index while the visual can continue. A position payload can carry scalar data and an authored control-point read can be satisfied by a graph write. Treat both as evidence to interpret with the graph and capture. The trace summary explicitly counts kinds that appeared without a decoded payload. Run these checks against the target game revision before promoting a family.

Compare the compiler report with the graph inventory and camera visibility log. Count affected roots and replay instances separately. A root with a compiled layer can still miss a projected material or have zero usable replay anchors. A renderer class appearing in a rejected tree only measures a candidate for that class.

Use the first-batch tool to materialize the recorded sprite, ribbon, trail, model and projection candidates and compare their compiler results across builds.

```powershell
node tools/particle-reference/first-batch.mjs catalog $roots $archiveCatalog $newBatchCatalog
node tools/particle-reference/first-batch.mjs compare $roots $beforePrograms $afterPrograms $newCoverage
```

Place the generated catalog at `combat/particles/catalog.json` in a separate staged asset directory and keep the exported dependencies available there. It retains existing explicit triggers. Generate both program reports from the same staged assets with the respective native builds. The comparison lists added and removed roots and changes to layer counts. Missing roots and decreases exit with an error after writing the report. Treat the results as compiler coverage. Check replay bindings and compare rendered output against compatible game footage before marking an effect complete.

Implement control-point writes and authored value providers ahead of additional sprite geometry. Many rejected trees already name sprite, rope or trail renderers and depend on operators that compute positions, scales or orientations. Use the headless reference snapshots to verify those calculations. Cover projected materials, model particles and scene-color effects as shared renderer features. Keep missing recorded attachment data distinct in the coverage report so an unsupported renderer and an absent input can be investigated independently.
