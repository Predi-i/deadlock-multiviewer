# Replaying ability effects

Render the same match effects in one shared world for all twelve cameras. Preserve the observed timing, source, target, visible extent and lifetime. Use local Deadlock assets for the appearance. The official spectator client supplies reference frames for each supported effect.

## Evidence from match 147950421

An offline probe of the packaged binary fragment found **10,005 `ParticleManager` messages**, including 1,530 decoded creates and 1,218 entity-binding updates. At tick **114037**, `ability_life_drain` and particle instance `84005` appeared together with resource key `0x1b51ddd94e1f0c48`. Control points 0 and 2 referenced Geist's pawn and points 1 and 3 referenced a `CNPC_TrooperNeutral`. At tick 114039 the combat log records damage from Geist to the same neutral. The local `abilities.vdata` names `ghost_life_drain.vpcf` as the drain particle, and the compiled particle loads `ghost_life_drain_beam.vpcf`. The current recipe uses this mapping for the recorded build. A general resource-key resolver and a game-client comparison are still open. The fragment contained the ability entities for Holliday and Abrams but no live `CItemExplosiveBarrel` and no updates on the Abrams ability entity. Capture active uses before treating either as a completed replay fixture.

Resource names and gameplay properties below were checked against [Valve's game data mirrored at revision `39b80b69`](https://github.com/SteamTracking/GameTracking-Deadlock/blob/39b80b69e0c36139faef4cceb71abf2f9303db44/game/citadel/pak01_dir/scripts/abilities.vdata). Use the capture's game revision when resolving properties. [The particle protocol](https://github.com/SteamTracking/GameTracking-Deadlock/blob/39b80b69e0c36139faef4cceb71abf2f9303db44/Protobufs/usermessages.proto) defines messages for creation, entity attachment, transforms, visibility and destruction. The protocol is a discovery map for each feed, since some source modes and client-only effects will have incomplete coverage.

## Data flow

| Module | Responsibility |
| --- | --- |
| `ingest/source2` | Decode particle commands, ability events and selected replicated entities. Resolve resource IDs through verified game metadata. Preserve tick and packet order, full handles, control-point indices and any supplied attachment or transform. |
| `match_state` | Apply ordered changes to effect lifetimes. Key instances by source session, ID and lifetime, and resolve entity handles with their serials. Keep active effects through a seek or reconnect when a baseline is available. |
| `content` | Describe the asset, semantic control points, parameter sources, attachment roles, model or effect variants, and levels of detail. Keep the game revision and source paths with each recipe. |
| `scene/effects` | Evaluate shared projectile, aura, link, attachment and impact behavior. Pool render resources and provide bounds and render data to the cameras. The scene animator exposes world-space attachment transforms from the current rig pose. |
| `diagnostics` | Measure per-effect coverage and cost. Capture matching ticks and record whether a parameter was observed, reconstructed or unavailable. |

Use recorded values first. Derive a value only when the necessary inputs and game-revision rules are available. An effect that can identify its caster but lacks a trustworthy target can still show its cast cue. A late position update should correct a projectile within its active lifetime. A destroy or release closes that lifetime, including when a later particle reuses the same index. On replay seek, restore the active instances and age them to the new tick. Where exact state is unavailable, choose a bounded visual fallback documented in the recipe.

Import supported `.vpcf` components offline from the installed game. Resolve child definitions, materials, textures, meshes, flipbooks and control-point usages. Implement the supported emitter, sprite, ribbon, mesh, curve and blend operations as reusable code. Require the importer to identify unsupported operations so a recipe can receive a limited approximation and a reference check. Keep custom Rust for genuinely new behaviors such as chained bounces or branching links. Start with internal data structures and local fixtures.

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
