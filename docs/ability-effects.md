# Replaying ability effects

Render the same match effects in one shared world for all twelve cameras. Preserve the observed timing, source, target, visible extent and lifetime. Use local Deadlock assets for the appearance. The official spectator client supplies reference frames for each supported effect.

## Evidence from match 147950421

An offline probe of the packaged binary fragment found **10,005 `ParticleManager` messages**, including 1,530 decoded creates and 1,218 entity-binding updates. At tick **114037**, `ability_life_drain` and particle instance `84005` appeared together with resource key `0x1b51ddd94e1f0c48`. Control points 0 and 2 referenced Geist's pawn and points 1 and 3 referenced a `CNPC_TrooperNeutral`. At tick 114039 the combat log records damage from Geist to the same neutral. The local `abilities.vdata` names `ghost_life_drain.vpcf` as the drain particle, and the compiled particle loads `ghost_life_drain_beam.vpcf`. The current renderer uses this mapping for the recorded build. The offline resolver below also identifies this asset by ID. A game-client comparison remains open. The fragment contained the ability entities for Holliday and Abrams but no live `CItemExplosiveBarrel` and no updates on the Abrams ability entity. Capture active uses before treating either as a completed replay fixture.

Resource names and gameplay properties below were checked against [Valve's game data mirrored at revision `39b80b69`](https://github.com/SteamTracking/GameTracking-Deadlock/blob/39b80b69e0c36139faef4cceb71abf2f9303db44/game/citadel/pak01_dir/scripts/abilities.vdata). Use the capture's game revision when resolving properties. [The particle protocol](https://github.com/SteamTracking/GameTracking-Deadlock/blob/39b80b69e0c36139faef4cceb71abf2f9303db44/Protobufs/usermessages.proto) defines messages for creation, entity attachment, transforms, visibility and destruction. The protocol is a discovery map for each feed, since some source modes and client-only effects will have incomplete coverage.

## Data flow

| Module | Responsibility |
| --- | --- |
| `ingest/source2` | Decode particle commands, ability events and selected replicated entities. Resolve resource IDs through verified game metadata. Preserve tick and packet order, full handles, control-point indices and any supplied attachment or transform. |
| `match_state` | Apply ordered changes to effect lifetimes. Key instances by source session, ID and lifetime, and resolve entity handles with their serials. Keep active effects through a seek or reconnect when a baseline is available. |
| `content` | Describe the asset, semantic control points, parameter sources, attachment roles, model or effect variants, and levels of detail. Keep the game revision and source paths with each recipe. |
| `scene/effects` | Evaluate shared projectile, aura, link, attachment and impact behavior. Pool render resources and provide bounds and render data to the cameras. The scene animator exposes world-space attachment transforms from the current rig pose. |
| `diagnostics` | Measure per-effect coverage and cost. Capture matching ticks and record whether a parameter was observed, reconstructed or unavailable. |

Use recorded values first. Derive a value only when the necessary inputs and game-revision rules are available. An effect that can identify its caster but lacks a trustworthy target can still show its cast cue. A late position update should correct a projectile within its active lifetime. Destroy stops the tracked instance. Release frees the network index. Authored one-shots may finish playing after release as independent lifetimes. On replay seek, restore the active instances and age them to the new tick. Where exact state is unavailable, choose a bounded visual fallback documented in the recipe.

Import supported `.vpcf` components offline from the installed game. Resolve child definitions, materials, textures, meshes, flipbooks and control-point usages. Implement the supported emitter, sprite, ribbon, mesh, curve and blend operations as reusable code. Require the importer to identify unsupported operations so a recipe can receive a limited approximation and a reference check. Keep custom Rust for genuinely new behaviors such as chained bounces or branching links. Start with internal data structures and local fixtures.

## Automating coverage

### Import particles from a recording

Run the packet audit and then resolve its resources against a local installation. Use the archive revision for the recording where available. `--archive` may be repeated for map or supplemental archives, in lookup order after the base archive. The audit accepts a complete `.dem` or an assembled broadcast `.bin` containing its baseline and deltas. Both tools expect new output paths.

```powershell
cargo run --release --locked --manifest-path extractor/Cargo.toml -- `
  audit-particles $recording $observations --trace $events
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- `
  import-particle-effects $gameArchive $observations $package `
  --archive $mapArchive --definition upgrade_warp_stone `
  --extract particles/upgrades/warp_stone_travel_beam.vpcf
```

The audit reads particle creates without any hero or item allowlist. It counts attachment, transform, destroy and release updates associated with the observed network index. The optional `--trace` writes ordered packet kinds and recorded create, attachment and transform data with raw tick, handle and Source-space values. The original recording is required for packet fields outside this diagnostic trace.

The importer indexes every compiled particle path in the supplied archives, then resolves the observed IDs. The manifest separates observed effects, authored roots selected by `--definition`, and unresolved IDs. `--definition` accepts item and ability keys from `abilities.vdata` and preserves the referring fields, including ability UI previews. The dependency walk follows KV3 references and external resource lists. Particle editor preview state is recorded separately so changing a preview hero does not pull that hero into a package. Control-point fields in the graph are candidates. The graph records their authored values without inferring which provider mode consumes them. [Source 2 external reference list implementation](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/master/ValveResourceFormat/Resource/Blocks/ResourceExtRefList.cs)

Omit `--extract` to generate only the manifest. Use repeated `--extract` for the graphs you intend to use, or `--extract-all` for a local copy of all reported roots and their dependencies. An extracted graph includes original compiled assets and parsed KV3 data for particles and materials as JSON next to those assets. Particle textures remain compiled with their original data. The manifest records operator counts for prioritization, plus missing resources and unparsed graphs.

### Build a replay render package

See [Automating Source 2 effects](vfx-automation.md) for the batch coverage plan, authoring rules and native-reference workflow.

Extract the roots in `tools/particle-programs.json` and pass their package to the texture exporter. `-Sources` accepts other extracted roots to try the same path without editing a catalog file. The exporter follows the entire child tree from each root and uses Source 2 Viewer to decode the original texture sheets.

```powershell
$roots = (Get-Content tools/particle-programs.json -Raw | ConvertFrom-Json).source
$extract = foreach ($root in $roots) { '--extract'; $root }
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- `
  import-particle-effects $gameArchive $observations $package --archive $coreArchive @extract
./tools/export-director-particles.ps1 -Viewer $viewer -GameArchive $gameArchive `
  -AdditionalArchives $coreArchive -Imported $package -WorkMultiviewery $work -Assets $assets
```

At startup Multiviewer compiles a subset of the imported render graphs. Sequential rope paths use recorded positions. Muzzle bursts use the particle owner's exact same-tick `FireBullets` sample; an ambiguous pairing is left out. A moving link and a world burst carry an explicit binding because the engine defines their control-point semantics outside the graph. The Essence Bomb explosion uses its recorded world center and CP1 radius. The warning still uses the dedicated ground contour.

The renderer accepts textured sprites, trails and ropes with alpha or additive blending, authored sequence frames, gradients, size and age parameters. The exporter applies the first texture input's authored channel mask, including alpha-only layers whose source RGB carries unrelated data. It derives masks using the [Source 2 Viewer SpriteCard shader reference](https://github.com/ValveResourceFormat/ValveResourceFormat/blob/master/Renderer/Shaders/common/spritecard_channels.slang). Sprite geometry uses the authored screen, upright or ground orientation, with distance-relative fade and size limits. Trails and ropes use intersecting planes. Asset preparation runs offline. The shared world updates each active effect once and the grid reduces the number of short burst particles. A full Source 2 implementation still needs exact per-particle simulation, more blend modes, projected materials, bloom passes, multi-texture inputs and official-client comparisons.

Set `DEADLOCK_PARTICLE_MANIFEST` to a new JSON path to see the loaded render layers and omitted renderer features. Set `DEADLOCK_PARTICLE_AUDIT` to a new text path to count imported meshes in each camera's visibility set. The lines contain tick, one-based slot, hex resource ID, and mesh count. Disable both diagnostics when comparing frame time. `--no-imported-particles` gives an equivalent run with the previous effect rendering paths.

Match 147950421 resolved all 94 observed resource IDs. Warp Stone's travel beam and caster modifier effect both create at ticks 111990 and 112855. The trace carries CP0 and CP1 world positions for each travel beam. The item's cast-delay particle also appears as an authored child of the beam. The same scan found 201 trooper muzzle flashes and 70 neutral muzzle flashes. The first report found 12 missing texture paths. Adding the installed `game/core` archive resolved all 12, including the flare texture shared by the Warp Stone child and the Essence Bomb core. The coverage is for particle events present in this recording. Entity-driven visuals and effects emitted only by the game client need their own evidence.

Victor's third slot is **Aura of Suffering** (`ability_frank_painaura`). The same recording has ability events at ticks 113403 and 113821 and creates `frank_painaura_aura.vpcf` at tick 113403. This is a fixture for sustained character-bound auras. The effect graph includes model and projected ground material dependencies beyond the current particle renderer's support.

### Inventory definitions without a recording

The [ability inventory](../map-extractor/src/ability_effects.rs) reads the installed archive without changing it:

```powershell
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- inventory-ability-effects $gameArchive ability_blood_bomb ability_life_drain
```

Omit the ability names to inventory every `ability_` definition. The December 5 test archive yielded 297 entries, 280 with direct asset references, and a dependency graph of 5,969 distinct assets. One particle definition was absent in the full scan. This measures discoverability, including shared and preview effects. Runtime coverage requires an observed binding, executable operators and a checked replay. The combined Blood Bomb and Life Drain inventory resolved 139 asset paths. The detailed report includes the canonical MurmurHash64B resource IDs, verified against an installed RERL reference and the broadcast particle messages.

1. **Compile authored data offline.** Walk ability fields and the transitive VPCF and material graph. Preserve the field that referenced each asset and distinguish cast previews from in-world warnings. Parse operator classes, providers, curves, render states, model dependencies and control-point reads. Compute a support report through all child systems and retain build provenance. Use ValveResourceFormat's particle parser and operator implementations as a reference for semantics and preview comparisons. The inventory implemented here is the discovery step.
2. **Capture replay evidence independently.** Index casts, projectile entity changes and particle messages by lifetime. Preserve position, velocity, rotations, attachment handles, control-point values, start and stop ticks, and explicit impact events. Generate traces and candidate resource bindings automatically from repeated casts. Promote a binding when verified archive IDs or independent trace evidence establish it. Treat coincident combat particles and intermittent UI events as ambiguous. Record whether each dependency was observed, reconstructed or unavailable.
3. **Share the runtime.** Evaluate model or sprite projectiles, surface warnings, impacts, persistent decals, beams and auras once per world. Lower common operator and provider combinations into reusable evaluators and renderer batches. Define a new evaluator when an operator or game interaction earns its reuse across assets. Keep CP semantics, trigger selection, units and optional visual branches in declarative recipes. A build revision with more operator coverage should improve every dependent ability.
4. **Gate visual variants and release by evidence.** Prefer a recorded spawned puddle or its particle lifetime. Derive a gameplay upgrade branch only when the replay reliably exposes the upgrade and the corresponding rules. Track radius scaling separately from lifetime, opacity and particle density. Test unupgraded and upgraded casts, simultaneous instances, interrupted casts, seek, loop, and entity ID reuse. Use verified captures to detect missing projectile, warning, explosion and residue phases. Keep unknown branches visible in the coverage report.

### Essence Bomb as the compiler fixture

`ability_blood_bomb` provides distinct inputs for the projectile, in-world warning, explosion and spilled blood:

| Phase | Authored input | Replay input |
| --- | --- | --- |
| Flight | `ghost_blood_bomb_projectile.vpcf`, projectile speed and behavior | Projectile transform and its impact or detach. Use a short predicted arc only while packets do not supply a better sample. |
| Ground warning | `ghost_blood_bomb_warning.vpcf`, 0.8 s arming duration, 7 m base radius, `ETechRadius` and +2 m from the second upgrade | Resolve the surface and prefer the warning's observed center, radius and lifetime. Use a verified build-specific radius derivation when the necessary stats are present. |
| Explosion | `ghost_blood_bomb_explode.vpcf` and its model, gas, light, edge and projected-material children | Emit a single impact on recorded detonation. The flight entity disappearing alone is insufficient to identify an explosion. |
| Residue | `ghost_blood_bomb_spilled_blood.vpcf` gets its branch from `BloodSpillDuration`. The last upgrade grants six seconds in the inspected archive. | Follow the recorded area and lifetime. The replay's damage events remain the source of truth for who got hurt. |

Match 147950421 records casts at ticks 112141, 112597 and 113909. The caster-owned particle at each cast tick hashes to the authored self-damage effect. The projectile itself is a `CCitadel_Projectile_BloodBomb` entity with replicated transforms. The three warning and explosion pairs are 112196 → 112247, 112605 → 112656 and 113924 → 113975. Warning CP2 and explosion or residue CP1 carry a radius of 460.63 Source inches in these casts. Warning and explosion immediately release their indices. The first two residue instances receive Destroy 384 ticks after the explosion.

Multiviewer interpolates the recorded projectile entity, shows its authored mine model, draws the warning with the rope texture and sixteen authored swoop marks, and applies the residue material's texture on a ground plane. With an imported package it draws the compatible authored explosion sprite layers at CP0 with the recorded CP1 scale. The earlier gas sprite remains the fallback for a package without that root. The warning uses a dark rim and the brighter stop from the authored gradient to keep the CP2 boundary readable on lit surfaces. It renders in world space with normal depth testing. Dynamic projected materials, full animated children, terrain conformance, sounds and official-client parity remain open. The runtime displays the residue when the replay sends the residue resource, so the visual branch follows the actual match upgrade without reconstructing the player's build.

## The first three recipes

### Lady Geist's Life Drain

Use the recorded effect instance and control-point assignments to form a link from Geist to the selected entity. The sample already contains a neutral endpoint. Cover enemy heroes, enemy troopers, neutrals and an ally-hero alt-cast in reference captures. Ally alt-cast gives health in the opposite direction and uses the observed visual variant when the feed provides it. Resolve the endpoints on animated attachments and interpolate their motion on each rendered frame. If only the entity origin is available, a per-model chest offset gives a bounded fallback. Follow recorded detach, stop and end-cap signals. Correlate damage as secondary evidence by source, ability and tick. A single nearby hit or proximity check is insufficient to identify the target in a fight. Use `ghost_life_drain.vpcf` and its verified child components for the link's appearance.

The first implementation decodes the particle messages in [particles.rs](../native/src/ingest/source2/particles.rs), interpolates the sampled endpoints in [match_state/links.rs](../native/src/match_state/links.rs) and renders the documented additive electric rope in [scene/links.rs](../native/src/scene/links.rs). [The content recipe](../native/src/content/life_drain.rs) records the source texture, width, colors and the two authored intensity levels selected by CP4. Geist's hand is sampled after rig propagation. The neutral's initial point comes from the packet attachment sample and follows its recorded entity position. A shared mesh and two materials serve a pool of twelve world-space ribbons, with view visibility handled by Bevy. The replay has 210 active ticks up to the end of the fragment. Lifecycle tests cover destroy, release, entity deletion, recycled indices and a rehearsal rewind.

An offline trace of local match **141230379** found 47 `ability_life_drain` casts and 47 matching lifetimes closed by recorded `Destroy` messages. Remaining visual coverage includes the neutral model, animated target attachments, rope scrolling, the softer second rope and the start, debuff and end-cap particles. Verify additional target types and the ending visually before marking this recipe complete.

### Holliday's Powder Keg

Render each `CItemExplosiveBarrel` as an independent instance of `models/abilities/astro_explosive.vmdl`. Use observed positions and angles between entity updates. `CCitadelProjectile` also defines initial position, initial velocity and projectile metadata that can guide interpolation or short extrapolation when delivered. Let observed updates take over at a bounce, melee kick, landing or premature detonation. The model, rotation, fuse, arming and explosion have separate tracks. Distinguish an alt-cast placed barrel, timer expiry, observed detonation and an entity leaving visibility. Only a confirmed explosion should play `astro_barrel_explode.vpcf`. Fixture coverage should include two active barrels and a chain detonation, so ownership and disappearance can be checked independently for each instance.

### Abrams's Siphon Life

Keep the aura attached to Abrams for the observed active lifetime. Prefer the actual effect radius control point after verifying its semantic meaning against reference frames. A build-specific derivation uses the ability's base radius, upgrade state and range-related stat inputs that the capture actually supplies. The checked game data defines an `ETechRadius` scale function and a radius upgrade. `ETechPower` appears separately on DPS. Compare the ordinary and upgraded or range-modified cast in the official client before assuming how the input combines in the active game build. When only the base value is known, label that development result as an approximation. Use `abrams_siphon_life_buff.vpcf` for the aura and `abrams_siphon_life_debuff.vpcf` for confirmed affected units. The aura can grow without increasing its emitter count. Let the recipe declare visual size, emission and the short-lived cast cue separately.

## Scaling and attachments

Keep world positions, metre-valued distances and dimensionless multipliers distinct. A game metre converts to render units through the existing Source-inch conversion and `spatial::SCALE`. Convert it once at the rendering boundary. A particle control point can encode a position, a rotation, an attachment, a radius or a scalar packed into a vector. Decode it according to the recipe before applying an axis or unit conversion. Track gameplay radius, visible radius, model scale, ribbon width, duration, emission density and opacity as separate parameters. Apply the observed start and end values at their recorded ticks. Whether a value snapshots at cast time or updates during the cast belongs in the individual recipe and fixture.

Compute attachment transforms once after the rig pose is available and reuse them across cameras. Replace expired entity references with recorded fallback transforms when available. End an unresolved link after its bounded lifetime rather than letting it follow an unrelated entity that reused the same index.

## Frame-time budget

1. **Evaluate once.** Apply incoming mutations on match ticks and interpolate from the shared active set on render frames. Cache persistent state by instance identity. Preload roster recipes and use bounded pools of instances, vertices and draw data. Keep per-particle allocation and per-camera simulation off the frame path.
2. **Cull before expansion.** Index active bounds spatially. Find per-camera candidates using the view bounds and projected extent. Keep states ticking even when invisible, while skipping draw work. A burst can age analytically until it enters a camera's view.
3. **Batch by render state.** Share materials and atlases and instance compatible sprites and meshes. Submit compatible ribbons through shared geometry storage. Profile alpha-sorted effects separately from additive effects because fill rate and sorting can dominate even when draw calls are low.
4. **Degrade in order.** Protect the main object, link endpoints, ability boundary, onset and ending. In small tiles reduce secondary child emissions, ribbon segments, glow layers and long accumulated trails first. Preserve a detailed Focus tier. Bound work by projected translucent area, draw batches and live instances as well as particle count. Use stable selection so overload produces gradual changes.

Use a pinned fight replay with effects off and on at identical resolution, camera mode, tick range and warm-up. Measure median, p95 and p99 frame time, per-tile refresh, effect CPU update, GPU pass cost, upload volume, visible instances and estimated translucent coverage. Compare cold loads separately and repeat with OBS. The current twelve-camera reference run measured **8.07 ms p95** on its existing scene. Treat **+2 ms p95** as an initial experiment gate for a matched stress comparison. Confirm realistic peak load with a recorded fight and a synthetic overlap scene before adopting a permanent budget or capacity.

## Delivery order

1. **Life Drain first.** Turn the neutral endpoint at tick 114037 into a reproducible fixture. Resolve the particle resource and bindings, show the original effect on both moving endpoints, and verify an enemy hero and an allied hero in additional captures. Check start and stop, then seek through the active link.
2. **Powder Keg and Siphon Life.** Add a capture of barrel flight, landing and detonation and a pair of Abrams casts at different radii. These exercise the projectile, aura and parameter paths without baking hero-specific conditions into camera code.
3. **Budget the three recipes together.** Concentrate many overlapping effects in several views and verify that the grid still shows the source, target and end of each important action. Exercise single view, twelve full-rate views, seek, loop, late events and entity-ID reuse.
4. **Expand by behavior family.** Group remaining abilities into projectiles, tethers, auras, attached effects, instant impacts and persistent world objects. A new ability is usually an asset recipe plus a few observed traces. Maintain coverage by ability, source and variant. Add a reusable evaluator when a recipe exposes a new behavior. Start with common, visually important skills, then grow coverage across heroes, NPCs and map interactions.

See [rendering expansion](rendering-expansion.md), [current architecture](architecture.md), [asset preparation](game-assets.md) and [verification](verification.md).
