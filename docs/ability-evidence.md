# Ability evidence: what the spectator feed proves

This is a release checklist for the [6912 parity audit](parity-audit.md), not a coverage percentage.
**P0** = reported missing gameplay cue with a confirmed pipeline gap.
**P1** = unproved gameplay state or visible result; **P2** = incomplete fixture or secondary behavior.
The installed **6912** archives establish authored definitions. Local historical replays exercise the decoder, not a 6912 match. A build match must be proven independently.

A row closes only with a recorded cast/identity, motion or placement, hit/expiry, the resulting behavior and **separate per-cue submissions for Grid and Focus**. Where a stage does not apply, explain why. Runtime smoke, renderer compilation, resource existence and CPU simulation do not establish that a specific drawable reached either camera. All camera results below remain open. The previous Grid cadence gate could skip a whole short launch: on Low at cap 60, rebuilding at 3760 can suppress every update in [3761, 3765); at 4228, both Balanced and Low can skip [4229, 4231). The new lifecycle gate separates launch/retirement from ordinary movement. Its test is not a GPU submission check. No screenshots were used to certify output.

## First release blockers

| Priority / cue | Captured identity | Travel or placement | End and behavior | Next test |
|---|---|---|---|---|
| P0 Kelvin #1, Frost Grenade | Replay 115804130, ticks 3761 and 4229; ability and bullet messages agree | No ParticleManager create for flight. Tracer must be recovered from the authored weapon, not a projectile entity. | Damage and owned explosion 3765 and 4231. Explosion alone is not a unique identifier. | Check the flight fixture below, then actual model submission before each explosion in both modes. |
| P1 Independent ability bullet | 6912 Chrono pulse grenade, primary token 58655583, separate authored tracer | Definition only, no cast established here | Unknown | Exercise a recorded non-Kelvin primary; dual projectile/weapon, explicit replacements and ordinary bullets must not be double-drawn. |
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
| P2 Dynamo, Kinetic Pulse | 118405647 test targets CProjectile_Stomp_Projectile | Test requires particle, width and radius; independent simulation checks wave model | Large full-demo gate not rerun under current memory limits | Extract a bounded interval before claiming recorded verification. |

## Reproduce the first missing cue

1. Inspect `scripts/abilities.vdata` and hero signature mappings from the 6912 archives. Kelvin (hero 12), signature slot 1 → `ability_ice_grenade`; primary `m_szBulletTravelTracerParticle` → `particles/abilities/kelvin/kelvin_ice_grenade_projectile.vpcf` (ID `343d7aa458bd6b29`). Its child, not the root, owns the bomb model. Authored speed 1600 and gravity scale 1 do not by themselves establish the engine integration rule.
2. On local `115804130.dem`, read packets until tick 4232. At 3761, message 365 names the ability. Message 450 has shooter 76, ability entity 2991, weapon subclass 18921423 (field 15), shot 106672, ability-as-bullet true. Origin: (-346.17416, -439.34320, 320.33542); pitch/yaw: (40.0625, 23.59375). The reported range 8192 is not a hit distance.
3. At 3765, message 300 confirms shooter, ability entity and subclass. Particle message 145 creates explosion `bcb06bbaea11ce64`, instance 966, owner handle 8880204; CP0 = (-271.42615, -406.69623, 249.53125); release appears in the same tick. The second launch is shot 114160 (tick 4229), followed by instance 1271, CP0 = (195.90733, 612.16974, 306.25323) at 4231. Ordinary shot 108144 by the same pawn at tick 3853 is a negative control. An explosion also referenced by another ability cannot alone identify a grenade.
4. A separate negative control is replay `116596729.dem`, ticks 3849 and 6199. Both have subclass 1169498311 and field 25 set, but a field 12 tracer replacement. Neither is sufficient proof of the authored default path.
5. Require the previous generic shot to remain available for unsupported or incomplete records. A successful presentation needs resource identity, nonzero draw count and the correct camera/layer **at a tick within flight**, not merely after the explosion. Preserve old and new results per replay/build and mode.

## Test entry points

From `native/`, with `DEADLOCK_DIR` pointing to the installation, run small filters separately, e.g.
`cargo test --bins --locked -j 1 -- projectiles_replay_recorded_poses --test-threads=1`.
Other bundled filters: `essence_bomb_replays`, `life_drain_tracks`. Lifecycle scheduler: `short_shot_rebuilds_on_launch_and_retirement_not_motion`. Historical fixtures: `real_demo_kelvin_grenade_flights_end_at_recorded_explosions` (flight and ordinary fire), `real_demo_verifies_pocket`, `real_demos_verify_kelvin` (Ice Dome, not grenade). Particle-only controls: `pocket_all_four`, `dynamo_all_four`. Verify fixture files exist before interpreting a pass: optional-fixture tests may return early. Do not copy replays into Git.
