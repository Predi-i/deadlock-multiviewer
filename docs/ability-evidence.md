# Ability evidence: what the spectator feed proves

This is a release checklist for the [6912 parity audit](parity-audit.md), not a coverage percentage.
**P0** = reported missing gameplay cue with a confirmed pipeline gap.
**P1** = unproved gameplay state or visible result; **P2** = incomplete fixture or secondary behavior.
The installed **6912** archives establish authored definitions. Local historical replays exercise the decoder, not a 6912 match. A build match must be proven independently. Test names refer to the local working tree, including pending integration changes; the ledger itself does not ship those tests.

A row closes only with a recorded cast/identity, motion or placement, hit/expiry, the resulting behavior and **separate per-cue submissions for Grid and Focus**. Where a stage does not apply, explain why. Runtime smoke, renderer compilation, resource existence and CPU simulation do not establish that a specific drawable reached either camera. All camera results below remain open. The previous Grid cadence gate could skip a whole short launch: on Low at cap 60, rebuilding at 3760 can suppress every update in [3761, 3765); at 4228, both Balanced and Low can skip [4229, 4231). The new lifecycle gate separates launch/retirement from ordinary movement. Its test is not a GPU submission check. No screenshots were used to certify output.

## First release blockers

| Priority / cue | Captured identity | Travel or placement | End and behavior | Next test |
|---|---|---|---|---|
| P0 Kelvin #1, Frost Grenade | Replay 115804130, ticks 3761 and 4229; ability and bullet messages agree | No ParticleManager create was observed for the flight. The authored tracer yields a moving preview and a decoded bomb mesh in Grid Low and Focus ECS. | Damage and owned explosion 3765 and 4231. Explosion alone is not a unique identifier. | Verify actual draw commands before each explosion in both modes. |
| P1 Independent ability bullet | 6912 Chrono pulse grenade, ability token 58655583, separate authored tracer | Decoded 6912 model in synthetic ECS samples, no cast established here | Unknown | Exercise a recorded non-Kelvin primary; dual projectile/weapon, explicit replacements and ordinary bullets must not be double-drawn. |
| P1 Baba, Fire / Barrier | Replay 116596729, same pawn and subclass, explicit replacements 3849 and 6199 | Verified launch and samples within the first 10 ticks of projected flight only. Different trail IDs, neither is primary. | Owned explosions at 3908 and 6212. No direct impact or removal ties either shot to a hit. | Verify continuity across the missing interval and the actual model draw per camera. |
| P1 Lady Geist, Essence Bomb | Bundled broadcast starts 112141, 112597, 113909 | Moving identities; warnings 112196, 112605, 113924 | Launch gone at 112247, 112656, 113975, with explosion and residue. First residue retained through 112630, gone at 112631. | Check pooled IDs on rewind and individual submissions for each phase. |
| P1 Lady Geist, Life Drain | Bundled broadcast 114037, link 84005 to a neutral | Source and target attachment samples, CP4 bright | Active over multiple ticks; rewind tested | Assert both endpoint transforms at draw and verified end. |
| P1 Warden, flask | Bundled broadcast, authored particle ID | Same neighboring identity with different position | No matching hit/expiry assertion yet | Pin a caster, start and terminal tick. |
| P1 Tier-2 boss, barrage | Bundled broadcast, fireball particle ID | Same neighboring identity with different position | No matched impact asserted | Distinguish simultaneous launches and retirement. |
| P1 Pocket #1, Barrage | Simulated channel/tracer/explosion only | No recorded assertion in the named Pocket demo test | Unknown | Find packet evidence; the test name alone is not coverage. |
| P1 Pocket #2, Flying Cloak | 90440376, CProjectile_Synth_PlasmaFlux by authored particle | Ingested radius; simulation emits cloak model | No verified recast or expiry | Pin launch and optional teleport separately. |
| P1 Pocket #3, Enchanter’s Satchel | 90440376, satchel particle | Hidden pawn recorded during effect; briefcase model simulated | Unhide at exit unverified | Assert visible → hidden → visible and both camera masks. |
| P1 Pocket #4, Affliction | 90440376, AoE particle | Simulated frog model | Targets and lifetime unverified | Verify owner, attached effects and expiry. |
| P1 Infernus, Flame Dash | 90440376, ground trail | Native trail observed | End/cleanup unverified | Assert trail survival and expiry after movement stops. |
| P1 Kelvin #4, Frozen Shelter | 115804130, Ice Dome blocker | Translucent scaled world prop | Lifetime and interaction unverified | Test spawn/vanish independently; this is **not** evidence for #1. |
| P1 McGinnis, wall / canister / turret | 116596729, independent model IDs | Wall and canister ingest as world props, turret as objective | No cast-specific lifetime asserted | Pin each deployment, transitions, destruction and camera masks separately. |
| P1 Holliday, Bounce Pad | Bundled broadcast resolves `models/particle/cowboy_launchpad.vmdl` | World-prop ingest; a separate mounted test checks nonempty mesh, not slot visibility | No matched bounce or retirement here | Verify placement, vertical motion and despawn before claiming presentation. |
| P1 Holliday, barrel | Historical 90433228 t2192: cast and `CItemExplosiveBarrel` 2918:756, model `faaacdda91b7b45d`, scale 1.3 | Model through 2219. Two FOLLOW effects from 2196 track the object's position after the binding fix. | Object removed and effects stopped 2220; separate world burst at 2220. | Check whether the duplicate burn requests reach two live effects; verify both cameras. |
| P1 Grey Talon, trap | 6912 ability token 512733154 | Authored body `cd2d9f8955774545` and trail `62a1ba09aa35f354` available when wire fields are missing | No matching active sample found in the bundled 111943–113442 window | Find a cast and prove moving, placed and spent states; resource references alone are insufficient. |
| P1 Patron / core | Bundled broadcast covers effigy world models, not the Patron phase switch | Mounted model metadata and mesh masks are independently testable | The large 118405647 test checks presence of both phase states and core mask bit 0 set/clear, not their order | Preserve separate phase-1, phase-2, core-on and core-off controls. |
| P2 Dynamo, Kinetic Pulse | 118405647 test targets CProjectile_Stomp_Projectile | Test requires particle, width and radius; independent simulation checks wave model | Large full-demo gate not rerun under current memory limits | Extract a bounded interval before claiming recorded verification. |

## Reproduce the first missing cue

1. Inspect `scripts/abilities.vdata` and hero signature mappings from the 6912 archives. Kelvin (hero 12), signature slot 1 → `ability_ice_grenade`; primary `m_szBulletTravelTracerParticle` → `particles/abilities/kelvin/kelvin_ice_grenade_projectile.vpcf` (ID `343d7aa458bd6b29`). Its child, not the root, owns the bomb model. Authored speed 1600 and gravity scale 1 do not by themselves establish the engine integration rule.
2. On local `115804130.dem`, read packets until tick 4232. At 3761, message 365 names the ability. Message 450 has shooter 76, ability entity 2991, weapon subclass 18921423 (field 15), shot 106672, ability-as-bullet true. Origin: (-346.17416, -439.34320, 320.33542); pitch/yaw: (40.0625, 23.59375). The reported range 8192 is not a hit distance.
3. At 3765, message 300 confirms shooter, ability entity and subclass. Particle message 145 creates explosion `bcb06bbaea11ce64`, instance 966, owner handle 8880204; CP0 = (-271.42615, -406.69623, 249.53125); release appears in the same tick. The second launch is shot 114160 (tick 4229), followed by instance 1271, CP0 = (195.90733, 612.16974, 306.25323) at 4231. Ordinary shot 108144 by the same pawn at tick 3853 is a negative control. An explosion also referenced by another ability cannot alone identify a grenade.
4. Replay `116596729.dem`, ticks 3849 and 6199, is a negative control for the **default** tracer. Both have subclass 1169498311 and field 25 set. Their single unmasked field 12 values match distinct 6912 trail fields: Fire `9f988abda3290663` and Barrier `8d898de7d73d6b41`. At ticks 3908 and 6212 respectively, owner 9142346 emitted native effects `61607fcb47f7575c` and `ff6d0eeb7a8f7982` with explicit CP0 and index release. Release is not an impact message. Unknown, multiply assigned or masked tracers retain the generic cue.
5. Require the previous generic shot to remain available for unsupported or incomplete records. A successful presentation needs resource identity, nonzero draw count and the correct camera/layer **at a tick within flight**, not merely after the explosion. Preserve old and new results per replay/build and mode.

## What has been exercised

The historical Kelvin fixture verifies two distinct projectile identities and ordinary fire. On a mounted 6912 archive, `bullet_visibility_tests` checks the matching model parts in the ECS, including retirement at the first missing sample. This first failed at tick 3765: the bomb model remained ECS-visible after the flight ended. The correction retires model rendering only for missing synthetic flights, not ordinary projectile trails. `grid_atlas::projectile_tests` checks slot eligibility including the last held simulation pose. None of these assertions measures GPU completion or image identity.

Gravity scale is not a recorded acceleration. Without an explicit terminal in range, the viewer limits a gravity-affected reconstruction to a ten-tick linear preview. Do not equate this with a continuous arc: Fire has 59 ticks and Barrier 13 between the observed events. A separate `real_demo_baba_brew_replacements` fixture checks the short previews and later emissions, not the intervening positions.

### World-space checks

Historical replay 90433228 showed two independent errors. The barrel moved while both burn and ready effects were pinned to their initial CP0. The bounded `real_demo_holliday_barrel` test now checks owner-relative motion until removal, frozen endcap samples through 2224, CP1 invariance, and the independent release of the burst. At tick 2196 the appearance also requests the very same burn as ParticleManager (`8d42848f7c53d345`). That is duplicate input, not a count of rendered meshes.

Relative tracking alone does not establish absolute placement. At 2195 the original decoder returned (−8820.75, −16478.906, −15862.844). The next packet's initial CP0 was (7563.2505, −94.90587, 521.1709), a difference of 16384 per axis within quantization. CWorld has zero offsets and center cells (32,32,32) in ten older local recordings, (64,64,64) in the other five and in the bundled broadcast. The [per-stream decoder](telemetry.md#what-was-extracted) now aligns the t2195 barrel position with that independently recorded CP0 to within 0.02 Source units (`world_cell_barrel_matches_recorded_spawn_transform`). It leaves absolute packet vectors unchanged. The `world_cell_baselines_are_available_on_world_creation` probe checks 90433228, 115804130 and the bundled broadcast when present; `world_cell_requires_a_complete_symmetric_zero_anchor` checks malformed anchors without local recordings.

In the 6912 archive, a sole primary may carry `m_customModel` independently of a trail. Grey Talon's trap and the airborne McGinnis canister now resolve their authored models via this fallback. The latter is not proof of the flight in the deployment-only observation above. Particle-only, null-model, conflicting wire-trail and ambiguous primary tests guard against borrowing unrelated geometry.

### NPC fire: recorded muzzle identity only

From the repository root, with the extractor on PATH and two unused local output names:

```powershell
deadlock-multiviewer-extractor audit-particles native/assets/demo/broadcast.bin "$env:TEMP/npc-audit.json" --trace "$env:TEMP/npc-pm.ndjson"
python -B tools/check-npc-fire.py native/assets/demo/shots.ndjson "$env:TEMP/npc-pm.ndjson"
```

The [fixture check](../tools/check-npc-fire.py) compares 428 historical shots (ticks 111943-114246) with 10,005 ParticleManager messages. The archived reference trace adds 14,092 sampled origins, not additional wire messages. It uses the 6913 `npc_units.m_mapWeaponInfos` muzzle and travel IDs as a lookup, not as evidence of the recording's build. All 273 NPC shots have a unique Create at the same tick and shooter (owner's low 14 bits). Each index has one Create, CP0 binding and Release in that order on that tick. Create and CP0 agree on the **full handle** and attach type 5. Neither the 155 other shots nor the one-tick shifts in either direction match these muzzle IDs.

| Subclass | CP0 attachment | Primary | Boss muzzle tick |
|---|---:|---:|---:|
| `trooper_normal` | 16 | 126 | 111963 |
| `trooper_medic` | 19 | 75 | 111956 |
| `neutral_drain_creature_normal` / `strong` / `weak` | 11 | 56 / 10 / 4 | none |

Subclass alone cannot select the trooper variant. None of the three referenced travel roots appears as a direct ParticleManager Create. That does not exclude nested or client-generated effects or prove flight, impact, missing pixels or submission in either camera.

### What the controls do not establish

- `benchmark_window_retains_both_recorded_kelvin_casts` checks all 493 ticks of 115804130 in [3740, 4232]. The same eight slots appear throughout. A cue audit may use those slots; it cannot represent a 12-view benchmark. A positive readiness flag does not certify a single effect was submitted.
- In `bullet_travel::tests`, reordering a matching removal before its launch formerly left a phantom cue, and an ambiguous pair could lose one cue. Same-tick retirement now considers every candidate before deciding uniqueness. Controls cover wrong identities, rewind, pawn deletion and malformed order. These are synthetic ordering checks, not a claim about a specific historical cast.
- A synthetic soul-orb fixture with mounted assets previously produced seven nonempty sprite/ribbon batches but no visible ECS batches on the first Grid Low rebuild. After deferred insertion of visibility and final bounds, the test checks first visibility at tick 8, retirement at 16, and reuse at 24 in both camera modes. This proves ECS state, not final pixels.
- The SpriteCard size test evaluates the two shader expressions for controls at a fixed radius/distance ratio. It is not a GPU execution test. A nonzero computed opacity says nothing about whether an effect batch entered the render pass.

## Test entry points

From `native/`, with `DEADLOCK_DIR` pointing to the installation, run small filters separately, e.g.
`cargo test --bins --locked -j 1 -- projectiles_replay_recorded_poses --test-threads=1`.
Other bundled filters: `essence_bomb_replays`, `life_drain_tracks`. Lifecycle scheduler: `short_shot_rebuilds_on_launch_and_retirement_not_motion`. Historical fixtures: `real_demo_kelvin_grenade_flights_end_at_recorded_explosions` (flight and ordinary fire), `real_demo_verifies_pocket`, `real_demos_verify_kelvin` (Ice Dome, not grenade). Particle-only controls: `pocket_all_four`, `dynamo_all_four`. Verify fixture files exist before interpreting a pass: optional-fixture tests may return early. Do not copy replays into Git.
