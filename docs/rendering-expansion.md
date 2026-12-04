# Expanding the replay renderer

Keep one Rust/Bevy process and one reconstructed match world for all twelve cameras. The preview should preserve recognizable game assets, positions, action phases and effects. Compare it with the official spectator client at the same match event. The official client also supplies the program video to OBS.

## Current boundaries

The native crate separates ingestion, the match timeline, operator controls, cameras and scene features. Live and recorded SourceTV share the same decoder. The binary path already recognizes Guardians, Walkers, Patrons, MidBoss and the Urn. The hosted and NDJSON paths currently produce empty objective lists. Shot decoding can also discard shots from outside the player roster. Scene objectives have their own setup and update code, which is the entry point for the Guardian slice.

## Target layout

Keep modules in the existing crate. The timeline accepts elapsed time and decoded frames, so tests can apply ticks without starting Bevy or a window. The layout below includes planned catalog and fixture directories. See [the architecture guide](architecture.md) for implemented paths.

```text
native/src/
  ingest/       SourceTV decoding, compatibility feed and rehearsal adapters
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

**One timeline.** Key an entity by match session, entity index and handle serial where available. For index-only sources, track generations from creation and removal. A player slot links a controller to the current pawn. State carries position, velocity, team, health, phase, ownership and any known model or pose parameters. An absent field stays unknown. Store event ticks, order within the tick and entity references so shots, impacts and casts survive interpolation, skipped render frames, and replay seeking. Use the same decoder for live and recorded SourceTV and report coverage for each source.

**One catalog.** Associate a decoded class and variant with a model, materials, semantic animation roles, attachment points, effect references and available detail levels. Preserve game build and exporter provenance for assets prepared from a local game installation. A new lane trooper or neutral should usually require a catalog entry and a short trace. Write scene code when a new mechanic needs behavior, such as a staged boss or a projectile that stays attached to its owner. Track unrecognized classes so actual recordings can guide the next additions.

**One scene evaluation.** Resolve entities, animate rigs, follow attachments and advance effects once for the current replay time. Each camera consumes the same result with its own visibility and detail budget. Keep the batched Midtown path for the grid and the detailed path for Focus. Share materials, instance repeated NPCs, pool short-lived effects and spatially cull entities before drawing. Decode NPC shots regardless of display budgets so those budgets can change without altering the underlying match state.

## Fidelity targets

| Evidence available | What the preview can reproduce |
| --- | --- |
| Replicated entities, fields and events | Positions, health, life cycles and action phases for the supported source. Tracers can use observed origins and impacts where the association is known. |
| Local game resources and partial state | Original silhouettes, materials, clips and effect components. Document which clip or effect parameters the preview derives from movement, flags or events. |
| Client-only behavior or additional signals | Exact AnimGraph transitions, IK, ragdolls, camera shake, post-processing, lighting and particle simulation require a client reference or additional captured data. |

For Sinner’s Sacrifice, first find a recording with the interaction and identify which placement, phase and hit signals are recorded. Combine the map placement, verified observations and available assets. A capture showing only a hit or reward cannot specify every particle or its timing.

## Migration and acceptance

1. **Start with one Guardian.** Use a short binary trace covering position, HP changes and removal. Give the Guardian a lifetime key and a catalog entry, render its authored model, and attach one observed attack or impact if the trace identifies it. Keep the existing marker available while comparing. Verify seek and loop behavior and capture two views at the same tick.
2. **Grow the timeline contract.** Run the same traces through the current projection and the proposed entity lifecycle model while the operator continues to use the current roster projection. Cover incomplete baselines, reconnects, reused indices and late events before switching additional classes to the new model.
3. **Expand from the same contracts.** Add lane troopers and neutrals using the generic actor profile. Add Sinner’s Sacrifice and boss phases from observed lifecycle data. Add projectile and particle recipes for frequent combat events and fixtures for their start, attachment and termination.

Keep both lightweight model checks and a dense reference fight with a map. Record camera refresh per tile, p95 frame time, readiness time and simultaneous OBS load. Compare synchronized frames against the official client for body orientation, hand and weapon alignment, effect identity and map visibility. Track actual joint movement across multiple cold starts. Those checks cover different failures than a count of loaded models or a single screenshot.

See [current architecture](architecture.md), [telemetry](telemetry.md), [game assets](game-assets.md), [the ability-effects plan](ability-effects.md) and [verification](verification.md).
