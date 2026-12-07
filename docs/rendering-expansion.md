# Midtown world reconstruction

Reconstruct as much of the Midtown match as the installed game assets and recorded signals support. Preserve placement, scale, lifecycle, motion and gameplay-relevant visual cues. Keep one Bevy process and one evaluated scene shared by all twelve cameras. The official spectator client supplies the visual reference and the program video for OBS.

## Current boundaries

Live and recorded SourceTV share a decoder. The binary path recognizes Guardians, Walkers, Patrons, Mid Boss and the Urn. The shared visibility tracker uses the serial and leave delta from the local Haste checkout for these objectives, Blood Bomb and tracked neutrals. Blood Bomb's observed area effects still come from particle messages. Some combat events remain filtered through the roster. Additional actors, variant mappings and the ordered transition handling below are the next expansion.

## Target layout

Keep modules in the existing crate. The timeline accepts elapsed time and decoded frames, so tests can apply ticks without starting Bevy or a window. The layout below includes planned catalog and fixture directories. See [the architecture guide](architecture.md) for implemented paths.

```text
native/src/
  ingest/       SourceTV decoding and rehearsal adapters
  match_state/  entity lifetimes, snapshots, events, interpolation and seeking
  content/      catalog loading, validation and game asset handles
  scene/        map, rigs, actors, objectives, materials and effects
  cameras/      framing, collision, visibility and render scheduling
  operator/     grid, UI, roster, recommendations and program cuts
  diagnostics/  check coverage, capture ticks and measure frame times
content/        type definitions, map bindings and effect recipes
tools/          inspect demos, import local resources and validate the catalog
fixtures/       short traces with expected entity and event timelines
```

**One timeline.** Preserve serial and visibility transitions from the binary decoder and key entities by session, index and serial. Where only an index is available, bound its validity with the observed lifecycle and record unresolved references. A player slot links a controller to its current pawn. Publish world state independently of the roster. Keep unknown fields unknown. Interpolate sampled poses within each lifetime, and preserve discrete transitions with a tick and within-tick order. Treat leaving visibility, confirmed impact, destruction and session reset as separate cases. On live catch-up, restore persistent state and apply one-shot effects only while their useful display window is active.

**One catalog.** Associate a decoded class and variant with its model, materials, semantic animation roles, attachment points, effect references and detail levels. Track the map build, game build, export tool revision, source asset and applicable capture for each entry. Separate map-authored placement from replicated state for objects that have both. Record the source of each phase and which behavior is inferred. A lane trooper or neutral that follows an existing behavior should require a catalog entry and a short trace. Add behavior code for mechanics such as a staged boss or a projectile attached to its owner.

**One scene evaluation.** Resolve entities, animate rigs, follow attachments and advance effects once for the current replay time. Each camera applies its own visibility and detail budget. Keep the batched Midtown path for the grid and the detailed path for Focus. Share models and materials for repeated objects, update visual handles when the profile changes, and batch compatible VFX using shared instance data. Keep NPC events and entity lifetimes independent of these budgets.

## Fidelity targets

| Evidence available | What the preview can reproduce |
| --- | --- |
| Replicated entities, fields and events | Positions, health, life cycles and action phases for the supported source. Tracers can use observed origins and impacts where the association is known. |
| Local game resources and partial state | Original silhouettes, materials, clips and effect components. Document which clip or effect parameters the preview derives from movement, flags or events. |
| Client-only behavior or additional signals | Exact AnimGraph transitions, IK, ragdolls, camera shake, post-processing, lighting and particle simulation require a client reference or additional captured data. |

For Sinner’s Sacrifice, first find a recording with the interaction and identify which placement, phase and hit signals are recorded. Combine the map placement, verified observations and available assets. A capture showing only a hit or reward cannot specify every particle or its timing.

## Delivery order

| Stage | Work | Evidence to advance |
| --- | --- | --- |
| 0. Inventory and reference | Pin the game and map build, the actual Haste checkout revision, and the package and asset revisions. Inventory map geometry and placements, model and ability definitions, and classes and variants observed in SourceTV. Establish the map and scale checks below. | An inventory with a disposition for each discovered item, pinned captures, and a dense-fight baseline in Grid and Focus. Every reported Midtown gap has a reference location or a specific capture request. |
| 1. Shared lifecycle | Move Blood Bomb and one `CNPC_TrooperNeutral` under the same world contract. Start with match 147950421, Blood Bomb detonations at ticks 112247, 112656 and 113975, and Life Drain on a neutral at 114037. Retain the existing roster projection. | Both entities keep their observed timing and placement. Tests cover partial baselines, index reuse, leaving and re-entering visibility, reconnect, late updates, playback loop and replay reconstruction from a chosen tick. The beam resolves the same live target across two views. The Bomb preserves landing, warning, detonation and residue as separate phases, with one explosion per confirmed detonation. |
| 2. World and NPC roster | Fill Midtown geometry gaps and validate world scale. Add destructible boxes and their observed break and reward phases, map interactables and pickups, lane creeps and neutral variants, all tower families and variants including Guardians, Walkers and Patrons, and Mid Boss. | Each observed variant has an authored model or a verified appearance mapping, an instance count or placement check where applicable, and a trace of its visible behavior. Verify destruction, neutral replacement and boss phases including their observed transitions. |
| 3. Projectiles and spawned objects | Cover ability and item projectiles and deployables by behavior family. Include grenades, bounces, attached and guided projectiles, persistent objects, and Holliday's barrel. Use recorded pose samples and event timing. Apply extrapolation only over a bounded interval when the observed fields justify it. | Capture each observed variant. Exercise concurrent instances, a bounce or change of direction where supported, impact, expiry and disappearance without impact. For barrels include placement, movement, destruction, and a confirmed single and chain detonation. |
| 4. Effects and load | Expand the particle catalog against the tested world. Preserve start and end, attachment, impact and persistent cues. Use shared instance buffers for compatible draw batches where profiling justifies them. | Validate common effects and dense overlap in both views. The coverage ledger has no untriaged visible variants, and the staged package clears the visual, lifecycle and performance checks below. |

Build the first inventory from map entity placements and referenced models, game definitions for heroes, abilities, items and NPCs, and encountered network classes and resources. Use targeted captures to close holes from ordinary match coverage. Inspect early and late game, both teams' structures, each lane and neutral camp, and a contested Mid Boss. Record class or map identifier, variant, location or match and tick range, available signals, expected phases, Grid and Focus results, and remaining gaps. Keep separate totals for known, observed and verified entries.

## Midtown geometry and scale

Check the source export, detailed map, tactical preview, camera collision, and runtime entity rendering independently. For each reported gap, record the Source position and view direction, game build, expected objects or surfaces, and reference screenshots. Start with the Mid Boss model and room, the small tunnels, and the bottom-level parkour route reported by the operator. Mark the precise spans and entrances on the reference. Verify stable camera placement and visibility along the route in both preview modes. Check apertures, ramps, ledges and sightlines, where a coarse bounds or triangle-count comparison can miss missing geometry. Extend the survey to bases, lanes, rooftops and other traversable underground and side routes.

### Confirmed gaps in the current package

Offline vertical probes through the current packaged assets gave these starting checks. Heights in this table use scene units. Route acceptance still requires entrance, floor, ceiling, exit and same-view client comparisons.

| Location | Detailed geometry | Grid geometry | Camera collision |
| --- | --- | --- | --- |
| Mid Boss spawn at Source `[0, 0, -832]` | Floor at `Y = -8.32` | Floor absent at the probe | Floor present |
| Two central Small Tunnels soundscape markers at Source `[1068.57, -385.77, -562.84]` and `[-1104.69, 382.59, -566.65]` | Surface at `Y = -6.40` | No nearby surface at either probe | Surface present at both |
| Doorman route start at Source `[-792.375, 4549, -1728]` | Floor at `Y = -17.28` | Floor absent at the probe | Nearest sampled surface is above the floor, near `Y = -14.43` |
| `doorman_victim_exit` | Surfaces near `Y = -15.17` and `-11.35` | No nearby surface at the probe | Surface near `Y = -11.35` |

The [tactical preparation](../tools/prepare-authored-midtown.mjs) drops triangle centroids below scene `Y = -2`. Preserve the surfaces needed for verified underground routes before simplification, then compare their packaged apertures and sightlines. The [physics export](../map-extractor/src/main.rs) applies its own bounds, including Source `Z >= -1500` for a vertex to qualify. Verify the physics export and camera behavior at the Doorman route independently.

Mid Boss requires a runtime actor as well as an arena. The checked game data maps `npc_super_neutral` to `models/npc/midboss/midboss.vmdl`. Run [the model export](../tools/export-midboss.ps1) with the compatible viewer, main game archive and a work directory to stage the GLB and its textures in `combat/midboss`. The [objective renderer](../native/src/scene/objectives.rs) attaches this scene to a recognized living `CNPC_MidBoss` and uses the existing marker while the model is unavailable. Use a binary recording with the boss during its lifecycle to verify model placement, heading, HP and visible transitions. Keep the model check independent of the arena floor probe.

### Scale and instance transforms

Validate the project mapping `[x, z, -y] * 0.01` against known positions in Source units and compare the authored model dimensions after conversion. Account for the exporter's basis and unit conversion on each asset path, including map nodes, model pivots, collision, network positions and attachments. Use standalone model bounds and several internal anchors in bind pose, then compare in-world placement, orientation, ground contact and animated attachments. Check non-uniform transforms and the scale of repeated placements. Detailed scale should match the authored dimensions within measured export and coordinate precision. Grid LOD may simplify silhouettes while preserving the same world scale, pivot, ground plane and critical anchors. Cover at least a hero in both LODs, a box, a lane creep, a neutral, each tower family, Mid Boss and a projectile before expanding the catalog.

The audit found a consistent base unit factor for the map and sampled hero exports. Track authored placement scale, subclass scale and state-dependent scale independently. The checked game data includes neutral subclass factors of `0.28`, `0.375` and `0.6` and Walker upgrade factors of `0.85`, `1.0` and `1.15`. Confirm the applicable variant and state before using a factor. Compare visible mesh and gameplay collision bounds separately. Keep health-indicator sizing independent of model scale.

Use the same match event and camera framing for official-client screenshots. For motion capture, compare start, representative intermediate poses and end. Align replay ticks before judging timing. If a location, phase or asset is missing, record where it first disappears along the export, package, decode or render path.

## Completion and release checks

- **Coverage**. Track each discovered class or variant by build, observed lifecycle and asset source. Record its state as verified, approximation, awaiting capture or blocked by unavailable data. Count observed variants, phases and successful checks separately from imported assets. Finish the pinned Midtown milestone when all required areas and observable variants in the inventory are verified, no required phase is missing or unresolved, and every remaining approximation or unavailable signal has evidence and a stated effect on the preview. Keep newly discovered variants visible in the ledger as the inventory grows.
- **Determinism**. Given the same capture and tick, linear playback and replay reconstruction must resolve the same active identities, observed discrete states and attachments. Tests assert recorded ticks and order, and check positions within capture and export precision. Cover entity reuse, same-tick transitions, roster gaps, reconnect and replay loop boundary. Compare at least two active cameras at the same tick and keep checks readable at tile size.
- **Visual parity**. Keep source and Multiviewer views together, and verify start, motion or phase transitions, end, scale and attachment anchors. Compare every required map location in Grid and Focus. Accept cheaper secondary detail in Grid after confirming that identity, placement, traversal geometry, and gameplay-relevant cues remain visible.
- **Performance**. Pin the capture, tick range, resolution, camera settings, executable and asset revision. Use the current fast twelve-camera Grid as the baseline. Compare at least three Full rate runs per candidate with verbose diagnostics off. Include the same short and dense fights before and after the change, then run a separate expanded workload with the full catalog under Deadlock and OBS. Record throughput, CPU update and per-view submission, GPU times, p95/p99, the slowest tile refresh, longest tile gap, memory, startup and OBS drops. A 180 FPS throughput target has an average frame budget of about 5.56 ms. Report sustained throughput and frame-time tails separately. Investigate regressions above the existing +2 ms p95 experiment gate on matched stress runs and use the measured expanded workload to set its own budget.

### Starting checks

The existing rehearsal tests establish the Blood Bomb and neutral-link baselines if `native/assets/demo/broadcast.bin` is present. Verify that file before running them because they return early when it is absent. Add world lifecycle assertions to the same trace. The asset test checks the current hero exports and catches regressions while changing transform handling.

```powershell
cargo test --release --locked --manifest-path native/Cargo.toml projectiles_replay_recorded_poses_and_resolve_visuals_from_particle_ids
cargo test --release --locked --manifest-path native/Cargo.toml essence_bomb_replays_recorded_warning_explosion_and_residue
cargo test --release --locked --manifest-path native/Cargo.toml life_drain_tracks_the_recorded_neutral_target_and_rewinds
node --test tools/hero-dash-assets.test.mjs
```

Use the existing [package smoke test](build-and-release.md#package-and-smoke-test) for packaged rehearsal readiness. Its historical 30 Hz check is a smoke threshold. Use `--replay-file`, `--screenshot` and `--screenshot-tick` to capture matching Grid and Focus reference frames. Keep the coverage table and screenshots alongside the benchmark reports. Run the matched performance workload and the booth check separately.

See [current architecture](architecture.md), [telemetry](telemetry.md), [game assets](game-assets.md), [the ability-effects plan](ability-effects.md) and [verification](verification.md).
