mod a04_order;
mod c04_frames;
mod tier3_wire;

use super::demo_window::{self, scan_stream};
use crate::{
    match_state::{BossPhase, Frame, ObjectiveKind, particles::is_world_particle_system_id},
    source2_resource::resource_id,
};
use anyhow::{Context as _, Result};
use haste::broadcast::BroadcastFile;
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

fn scan_broadcast(path: &Path, inspect: impl FnMut(&Frame) -> bool + Send + 'static) -> Result<()> {
    let file = File::open(path).with_context(|| format!("Opening {}", path.display()))?;
    let stream = BroadcastFile::start_reading(BufReader::new(file));
    scan_stream(path, stream, i32::MAX, inspect)
}

pub(crate) fn scan_demo(
    path: &Path,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    demo_window::scan_demo(path, i32::MAX, inspect)
}

pub(crate) fn scan_demo_through(
    path: &Path,
    through: i32,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    demo_window::scan_demo(path, through, inspect)
}

fn deadlock_replay(name: &str) -> Option<PathBuf> {
    let root = crate::vpk::find_deadlock_root().ok()?;
    let p = root.join("game/citadel/replays").join(name);
    p.is_file().then_some(p)
}

#[test]
fn world_cell_baselines_are_available_on_world_creation() -> Result<()> {
    use haste::{
        demofile::DemoFile,
        demostream::DemoStream,
        entities::{DeltaHeader, Entity, fkey_from_path},
        fxhash,
        parser::{Context, Parser, Visitor},
    };

    #[derive(Debug, PartialEq)]
    struct OriginFields {
        cells: [Option<u16>; 3],
        offsets: [Option<f32>; 3],
    }

    impl OriginFields {
        fn read(world: &Entity) -> Self {
            let key = |field| {
                fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", field])
            };
            Self {
                cells: ["m_cellX", "m_cellY", "m_cellZ"].map(|a| world.get_value(&key(a))),
                offsets: ["m_vecX", "m_vecY", "m_vecZ"].map(|a| world.get_value(&key(a))),
            }
        }
    }

    #[derive(Default)]
    struct Probe {
        world: Option<(i32, OriginFields)>,
        baseline: Option<OriginFields>,
    }

    impl Visitor for &mut Probe {
        fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
            const WORLD: u64 = fxhash::hash_bytes(b"CWorld");
            if self.world.is_none()
                && delta == DeltaHeader::CREATE
                && entity.serializer_name_heq(WORLD)
            {
                self.world = Some((entity.index(), OriginFields::read(entity)));
                self.baseline = ctx.entities().and_then(|entities| {
                    entities.iter_baselines()
                        .find(|(_, e)| e.serializer_name_heq(WORLD))
                        .map(|(_, e)| OriginFields::read(e))
                });
            }
            Ok(())
        }

        fn on_tick_end(&mut self, _: &Context) -> Result<()> {
            if self.world.is_some() {
                return Err(anyhow::Error::msg(demo_window::InspectionComplete));
            }
            Ok(())
        }
    }

    fn check(stream: impl DemoStream, expected_cell: u16) -> Result<()> {
        let mut probe = Probe::default();
        let err = Parser::from_stream_with_visitor(stream, &mut probe)?
            .run_to_end()
            .expect_err("missing CWorld CREATE");
        assert!(err.is::<demo_window::InspectionComplete>(), "{err:#}");
        let (index, live) = probe.world.expect("CWorld CREATE");
        let expected = OriginFields {
            cells: [Some(expected_cell); 3],
            offsets: [Some(0.0); 3],
        };
        assert_eq!(index, 0);
        assert_eq!(&live, &expected, "CWorld CREATE origin");
        assert_eq!(probe.baseline, Some(expected), "CWorld instance baseline");
        Ok(())
    }

    for (name, cell) in [("90433228.dem", 32), ("115804130.dem", 64)] {
        if let Some(path) = deadlock_replay(name) {
            let reader = BufReader::new(File::open(path)?);
            check(DemoFile::start_reading(reader)?, cell)?;
        }
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    if path.is_file() {
        let reader = BufReader::new(File::open(path)?);
        check(BroadcastFile::start_reading(reader), 64)?;
    }
    Ok(())
}

#[test]
fn world_cell_barrel_matches_recorded_spawn_transform() {
    use bevy::math::Vec3;

    let Some(path) = deadlock_replay("90433228.dem") else {
        eprintln!("skipping legacy world cell: need 90433228.dem and Deadlock VPKs");
        return;
    };
    let (frames, _) = crate::ingest::replay_cue_audit_window(&path, "2195:2195", None)
        .expect("barrel sample immediately before fuse creation");
    let barrel = frames[0]
        .projectiles
        .iter()
        .find(|p| p.entity_index == 2918 && p.serial & 0x3ff == 756)
        .expect("t2195: missing barrel 2918:756");
    // At t2196 ParticleManager 452/453 supply the previous sample's world-space
    // CP0 for this owner. Use the wire value, not the resolved follower position.
    let recorded = Vec3::new(7563.2505, -94.90587, 521.1709);
    let actual = Vec3::from_array(barrel.position);
    assert!(
        actual.distance(recorded) < 0.02,
        "t2195: barrel {actual:?}, t2196 wire CP0 {recorded:?}"
    );
}

#[test]
fn inspection_reports_truncated_packet_with_fixture_path() {
    use haste::{demostream::ReadCmdError, valveprotos::common::EDemoCommands};
    use std::io::{Cursor, ErrorKind};

    // Complete broadcast header for a one-byte packet, with the body missing.
    let mut header = [0u8; 10];
    header[0] = EDemoCommands::DemPacket as u8;
    header[6] = 1;
    let stream = BroadcastFile::start_reading(Cursor::new(header));
    let path = Path::new("fixtures/truncated.bin");
    let error = scan_stream(path, stream, i32::MAX, |_| true).expect_err("missing packet body");
    assert!(error.to_string().contains(&path.display().to_string()));
    assert!(matches!(
        error.downcast_ref::<ReadCmdError>(),
        Some(ReadCmdError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof
    ));
}

#[test]
fn inspection_can_stop_after_the_first_broadcast_frame() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    if !path.is_file() {
        return;
    }
    let seen = Arc::new(AtomicBool::new(false));
    let inspected = Arc::clone(&seen);
    scan_broadcast(&path, move |_| {
        assert!(
            !inspected.swap(true, Ordering::Relaxed),
            "unexpected second frame"
        );
        false
    })
    .expect("an explicit early stop must succeed");
    assert!(seen.load(Ordering::Relaxed));
}

#[test]
fn broadcast_ingests_world_props_and_air_vent_particle_systems() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    if !path.is_file() {
        return;
    }

    let fan_wind_id = resource_id("particles/environment/fan_wind.vpcf");
    let effigy_amber = resource_id("models/npc/effigy_amber/effigy_amber_model.vmdl");
    let effigy_sapphire = resource_id("models/npc/effigy_sapphire/effigy_sapphire_model.vmdl");
    let bounce_pad = resource_id("models/particle/cowboy_launchpad.vmdl");

    #[derive(Default)]
    struct Seen {
        frames: usize,
        fan_wind: bool,
        effigy: bool,
        bounce_pad: bool,
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Seen::default()));
    let seen_cb = std::sync::Arc::clone(&seen);
    scan_broadcast(&path, move |f| {
        let mut s = seen_cb.lock().unwrap();
        s.frames += 1;
        if f.native_particles
            .iter()
            .any(|p| is_world_particle_system_id(p.id) && p.resource == fan_wind_id)
        {
            s.fan_wind = true;
        }
        if f.world_props
            .iter()
            .any(|w| w.model == effigy_amber || w.model == effigy_sapphire)
        {
            s.effigy = true;
        }
        if f.world_props.iter().any(|w| w.model == bounce_pad) {
            s.bounce_pad = true;
        }
        !(s.fan_wind && s.effigy && s.bounce_pad)
    })
    .expect("scan broadcast for world props and air vents");

    let s = seen.lock().unwrap();
    assert!(s.frames > 0, "broadcast.bin must produce frames");
    assert!(
        s.fan_wind,
        "CParticleSystem ingestion must emit air vent particles/environment/fan_wind.vpcf"
    );
    assert!(
        s.effigy,
        "WorldProps must ingest Patron effigies (CBaseAnimGraph -> effigy_*_model.vmdl)"
    );
    assert!(
        s.bounce_pad,
        "WorldProps must ingest Holliday bounce pads (cowboy_launchpad.vmdl)"
    );
}

#[test]
fn real_demo_verifies_patron_phase2_core_and_dynamo_wave_projectile() {
    let Some(demo) = deadlock_replay("118405647.dem") else {
        return;
    };

    let core_sapphire = resource_id("models/npc/core_sapphire/core_sapphire.vmdl");
    let patron_sapphire = resource_id("models/npc/patron_sapphire/patron_sapphire.vmdl");
    let dynamo_wave = resource_id("particles/abilities/dynamo/dynamo_gravity_wave.vpcf");

    #[derive(Default)]
    struct Seen {
        frames: usize,
        phase1: bool,
        phase2: bool,
        core_off: bool,
        core_on: bool,
        dynamo_proj: bool,
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Seen::default()));
    let seen_cb = std::sync::Arc::clone(&seen);
    scan_demo(&demo, move |f| {
        let mut s = seen_cb.lock().unwrap();
        s.frames += 1;
        for obj in &f.objectives {
            if obj.kind == ObjectiveKind::Patron && obj.model == Some(patron_sapphire) {
                if obj.phase == BossPhase::First {
                    s.phase1 = true;
                } else if obj.phase == BossPhase::Second {
                    s.phase2 = true;
                }
            }
            if obj.model == Some(core_sapphire) {
                if (obj.mesh_group_mask & 1) != 0 {
                    s.core_on = true;
                } else {
                    s.core_off = true;
                }
            }
        }
        if f.projectiles.iter().any(|p| {
            p.appearance.particle.fallback() == Some(dynamo_wave)
                && p.radius.is_some_and(|r| r > 100.0)
                && p.width.is_some_and(|w| w > 100.0)
        }) {
            s.dynamo_proj = true;
        }
        !(s.phase1 && s.phase2 && s.core_on && s.core_off && s.dynamo_proj)
    })
    .expect("scan demo for Patron and Dynamo");

    let s = seen.lock().unwrap();
    assert!(s.frames > 100);
    assert!(s.phase1, "Patron must start in Phase 1 (m_ePhase=0)");
    assert!(s.phase2, "Patron must transition to Phase 2 (m_ePhase=1)");
    assert!(
        s.core_on,
        "CNPC_Boss_Tier3Core must be ingested in Phase 2 despite hp=0/max_hp=0 and flip to core_on (mg=1)"
    );
    assert!(
        s.core_off,
        "CNPC_Boss_Tier3Core must capture core_off mesh_group_mask (mg=2) before/after Phase 2"
    );
    assert!(
        s.dynamo_proj,
        "CProjectile_Stomp_Projectile (Dynamo Kinetic Pulse) must be ingested with particle, radius, and width"
    );
}

#[test]
fn real_demo_verifies_pocket_cloak_satchel_nodraw_barrage_and_infernus_trail() {
    let Some(demo) = deadlock_replay("90440376.dem") else {
        return;
    };

    let cloak_proj = resource_id("particles/abilities/pocket/pocket_flying_cloak_projectile.vpcf");
    let satchel = resource_id("particles/abilities/pocket/pocket_satchel.vpcf");
    let affliction = resource_id("particles/abilities/pocket/pocket_affliction_aoe.vpcf");
    let inferno_trail = resource_id("particles/abilities/inferno/inferno_incendiary_debug.vpcf");

    #[derive(Default)]
    struct Seen {
        cloak: bool,
        hidden_during_satchel: bool,
        affliction: bool,
        inferno_trail: bool,
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Seen::default()));
    let seen_cb = std::sync::Arc::clone(&seen);
    scan_demo(&demo, move |f| {
        let mut s = seen_cb.lock().unwrap();
        if f.projectiles.iter().any(|p| {
            p.appearance.particle.fallback() == Some(cloak_proj) && p.radius.is_some_and(|r| r > 100.0)
        }) {
            s.cloak = true;
        }
        let satchel_active = f.native_particles.iter().any(|p| p.resource == satchel);
        if satchel_active && f.players.iter().any(|p| p.alive() && p.hidden) {
            s.hidden_during_satchel = true;
        }
        if f.native_particles.iter().any(|p| p.resource == affliction) {
            s.affliction = true;
        }
        if f.native_particles.iter().any(|p| p.resource == inferno_trail) {
            s.inferno_trail = true;
        }
        !(s.cloak && s.hidden_during_satchel && s.affliction && s.inferno_trail)
    })
    .expect("scan demo for Pocket and Infernus");

    let s = seen.lock().unwrap();
    assert!(
        s.cloak,
        "CProjectile_Synth_PlasmaFlux (Pocket Flying Cloak) must be ingested via m_sParticleName"
    );
    assert!(
        s.hidden_during_satchel,
        "Pocket pawn must report hidden=true (EF_NODRAW) while inside Enchanter's Satchel"
    );
    assert!(s.affliction, "Pocket Affliction AoE particle must be present");
    assert!(
        s.inferno_trail,
        "Infernus Flame Dash ground trail particle must be present"
    );
}

#[test]
fn real_demos_verify_kelvin_ice_dome_cheat_death_mcginnis_deployables_and_hero_model_overrides() {
    let cheat_death_id = resource_id("particles/upgrades/cheat_death_buff.vpcf");

    if let Some(demo) = deadlock_replay("115804130.dem") {
        let ice_dome = resource_id("models/abilities/ice_dome.vmdl");
        let seen = std::sync::Arc::new(std::sync::Mutex::new((false, false, false)));
        let seen_cb = std::sync::Arc::clone(&seen);
        scan_demo(&demo, move |f| {
            let mut s = seen_cb.lock().unwrap();
            if f.world_props
                .iter()
                .any(|w| w.model == ice_dome && w.translucent && w.scale > 2.0)
            {
                s.0 = true;
            }
            if f.players.iter().any(|p| p.model_override.is_some()) {
                s.1 = true;
            }
            if f.native_particles
                .iter()
                .any(|p| p.resource == cheat_death_id)
            {
                s.2 = true;
            }
            !(s.0 && s.1 && s.2)
        })
        .expect("scan demo for Kelvin and hero model overrides");
        let s = *seen.lock().unwrap();
        assert!(
            s.0,
            "Kelvin Ice Dome (CCitadel_Ice_Dome_Blocker) must be ingested as translucent scaled WorldProp"
        );
        assert!(
            s.1,
            "Hero transform abilities (e.g. Calico Cat Form / Baba Pigeon) must populate Player.model_override"
        );
        assert!(
            s.2,
            "Cheat Death buff (cheat_death_buff.vpcf) must be ingested in native_particles"
        );
    }

    if let Some(demo) = deadlock_replay("116596729.dem") {
        let wall = resource_id("models/abilities/engineer_wall_physics.vmdl");
        let canister =
            resource_id("models/heroes_wip/mcginnis/healing_canister/healing_canister.vmdl");
        let turret = resource_id("models/heroes_wip/mcginnis/turret/turret.vmdl");
        let seen = std::sync::Arc::new(std::sync::Mutex::new((false, false, false)));
        let seen_cb = std::sync::Arc::clone(&seen);
        scan_demo(&demo, move |f| {
            let mut s = seen_cb.lock().unwrap();
            if f.world_props.iter().any(|w| w.model == wall) {
                s.0 = true;
            }
            if f.world_props.iter().any(|w| w.model == canister) {
                s.1 = true;
            }
            if f.objectives.iter().any(|o| o.model == Some(turret)) {
                s.2 = true;
            }
            !(s.0 && s.1 && s.2)
        })
        .expect("scan demo for McGinnis deployables");
    let s = *seen.lock().unwrap();
    assert!(s.0, "McGinnis Spectral Wall must be ingested as WorldProp");
    assert!(
        s.1,
        "McGinnis Medicinal Specter canister must be ingested as WorldProp"
    );
    assert!(s.2, "McGinnis Turret must be ingested as Objective");
}
}

#[test]
fn broadcast_populates_pawn_index_and_advancing_match_time() {
    let bpath = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    if !bpath.is_file() {
        return;
    }
    let times = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(i32, f64)>::new()));
    let valid_pawns = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let saw_players = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let times_cb = std::sync::Arc::clone(&times);
    let pawns_cb = std::sync::Arc::clone(&valid_pawns);
    let seen_cb = std::sync::Arc::clone(&saw_players);
    scan_broadcast(&bpath, move |f| {
        if !f.players.is_empty() {
            seen_cb.store(true, std::sync::atomic::Ordering::Relaxed);
            if f.players.iter().any(|p| p.pawn_index <= 0) {
                pawns_cb.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if let Some(secs) = f.match_time_secs {
            times_cb.lock().unwrap().push((f.tick, secs));
        }
        true
    })
    .expect("scan complete broadcast for pawn indices and match time");
    assert!(
        saw_players.load(std::sync::atomic::Ordering::Relaxed),
        "broadcast.bin must contain players"
    );
    assert!(
        valid_pawns.load(std::sync::atomic::Ordering::Relaxed),
        "all ingested players must carry positive m_hHeroPawn entity indices"
    );
    let times = times.lock().unwrap();
    let &(first_tick, first_secs) = times.first().expect("expected match_time_secs samples");
    let &(last_tick, last_secs) = times.last().expect("expected match_time_secs samples");
    assert!(first_secs > 0.0 && last_secs > first_secs);
    let dt_ticks = f64::from(last_tick - first_tick) / crate::TICKS_PER_SECOND;
    let dt_secs = last_secs - first_secs;
    assert!(
        (dt_secs - dt_ticks).abs() < 0.25,
        "match_time_secs delta ({dt_secs}) should match tick delta ({dt_ticks})"
    );
}

#[test]
fn benchmark_window_retains_both_recorded_kelvin_casts() {
    let Some(demo) = deadlock_replay("115804130.dem") else {
        eprintln!("skipping benchmark window: need 115804130.dem and Deadlock VPKs");
        return;
    };
    let (frames, slots) = crate::ingest::recorded_kelvin_cue_window(&demo, Some(1))
        .expect("load the full cue audit window through Kelvin's second Frost Grenade");
    let absent = crate::ingest::recorded_kelvin_cue_window(&demo, Some(11))
        .expect_err("the shared decode must still reject an absent Focus slot");
    assert!(absent.to_string().contains("Requested Focus camera is absent"));
    // 4v4 replay normalized into left bank (slots 1..4) and right bank (slots 7..10): 0x3CF.
    assert_eq!(slots, 0x3cf);
    assert_eq!(frames.len(), 493);
    assert!(frames.iter().map(|f| f.tick).eq(3740..=4232));
    let kelvin = frames[0]
        .players
        .iter()
        .find(|p| p.hero == 12 && p.pawn_index == 76)
        .expect("Kelvin's recorded pawn");
    assert_eq!(kelvin.slot, 2, "Kelvin --focus 2");
    for (launch, impact) in [(3761, 3765), (4229, 4231)] {
        let frame = &frames[(launch - 3740) as usize];
        assert!(frame.effects.iter().any(|e| {
            e.tick == launch
                && e.slot == Some(kelvin.slot)
                && e.ability_name.as_deref() == Some("ability_ice_grenade")
        }));
        for f in &frames[(launch - 3740) as usize..=(impact - 3740) as usize] {
            assert_eq!(
                f.projectiles.iter().any(|p| {
                    p.visible_since == launch
                        && p.appearance.particle.fallback() == Some(0x343d_7aa4_58bd_6b29)
                }),
                f.tick < impact,
                "t{}: unexpected Kelvin flight state",
                f.tick
            );
        }
    }
}

#[test]
fn real_demo_kelvin_grenade_flights_end_at_recorded_explosions() {
    use crate::match_state::EffectKind;
    use bevy::math::Vec3;
    use std::sync::{Arc, Mutex};

    // deadlock_replay also requires a discoverable installation with pak01_dir.vpk.
    let Some(demo) = deadlock_replay("115804130.dem") else {
        eprintln!("skipping Kelvin cast fixture: need 115804130.dem and Deadlock VPKs");
        return;
    };
    const FLIGHT: u64 = 0x343d_7aa4_58bd_6b29;
    const EXPLOSION: u64 = 0xbcb0_6bba_ea11_ce64;

    // Keep only the two short cast windows and the same pawn's gun shot in between.
    let frames = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&frames);
    scan_demo(&demo, move |f| {
        if matches!(f.tick, 3760..=3766 | 4228..=4232)
            || f.effects.iter().any(|e| e.tick == 3853)
        {
            captured.lock().unwrap().push(f.clone());
        }
        f.tick < 4232
    })
    .expect("inspect 115804130.dem through Kelvin's second Frost Grenade");

    let frames = frames.lock().unwrap();
    let effects = || frames.iter().flat_map(|f| &f.effects);
    let check_cast = |launch: i32, impact: i32, origin: Vec3, burst: Vec3| {
        let named = effects()
            .find(|e| e.tick == launch && e.ability_name.as_deref() == Some("ability_ice_grenade"))
            .unwrap_or_else(|| panic!("115804130.dem t{launch}: missing Frost Grenade cast"));
        let mut shots = effects().filter(|e| {
            e.tick == launch
                && e.ability_name.is_none()
                && Vec3::from_array(e.position).distance(origin) < 0.01
        });
        let shot = shots
            .next()
            .unwrap_or_else(|| panic!("t{launch}: missing FireBullets effect"));
        assert!(shots.next().is_none(), "t{launch}: duplicate shot");
        assert_eq!(shot.kind, EffectKind::Ability);
        assert_eq!(shot.slot, named.slot);
        assert_eq!(shot.shot.range, Some(8192.0));
        assert_eq!(shot.shot.shooter, None, "t{launch}: duplicate generic tracer");

        let mut identity = None;
        let mut previous = (launch, origin);
        let mut samples = 0;
        let mut exploded = false;
        for f in frames
            .iter()
            .filter(|f| (launch - 1..=impact + 1).contains(&f.tick))
        {
            let tick = f.tick;
            let mut flights = f
                .projectiles
                .iter()
                .filter(|p| p.appearance.particle.fallback() == Some(FLIGHT));
            if !(launch..impact).contains(&tick) {
                assert!(flights.next().is_none(), "t{tick}: flight outside cast");
                exploded |= f.native_particles.iter().any(|p| {
                    p.resource == EXPLOSION
                        && p.start_tick == impact
                        && p.released
                        && p.points.iter().any(|cp| {
                            cp.index == 0 && Vec3::from_array(cp.position).distance(burst) < 0.01
                        })
                });
                continue;
            }

            let p = flights.next().unwrap_or_else(|| {
                panic!("115804130.dem t{tick}: missing Kelvin flight; check primary weapon VData")
            });
            assert!(flights.next().is_none(), "t{tick}: duplicate grenade");
            assert!(p.entity_index >= 0x4000);
            assert_eq!(p.visible_since, launch);
            assert_eq!(*identity.get_or_insert(p.identity()), p.identity());
            // Compare observed samples, not frame ordinals. 1600 units/s at 64 Hz.
            let position = Vec3::from_array(p.position);
            let dt = (tick - previous.0) as f32;
            let delta = position - previous.1;
            assert!(
                (delta.length() - 25.0 * dt).abs() < 0.01 + dt
                    && (dt == 0.0 || delta.dot(burst - origin) > 0.0),
                "t{tick}: expected ~25 units/tick toward impact, got {delta:?} in {dt} ticks"
            );
            previous = (tick, position);
            samples += 1;
        }
        if launch == 3761 {
            assert!(samples >= 2, "t3761: need two observed flight positions");
        }
        assert!(
            exploded,
            "t{impact}: missing released grenade explosion at {burst:?}"
        );
        identity.unwrap_or_else(|| panic!("115804130.dem t{launch}: no flight samples"))
    };

    // Recorded FireBullets origins and ParticleManager CP0, not predicted collision points.
    let first = check_cast(
        3761,
        3765,
        Vec3::new(-346.17416, -439.3432, 320.33542),
        Vec3::new(-271.42615, -406.69623, 249.53125),
    );
    let second = check_cast(
        4229,
        4231,
        Vec3::new(184.43413, 543.14624, 321.21756),
        Vec3::new(195.90733, 612.16974, 306.25323),
    );
    assert_ne!(first, second, "shots 106672 and 114160 reused one identity");
    let gun = frames
        .iter()
        .find(|f| {
            f.effects.iter().any(|e| {
                e.tick == 3853
                    && e.kind == EffectKind::Shot
                    && e.shot.shooter == Some(76)
                    && e.shot.range == Some(7000.0)
            })
        })
        .expect("t3853: ordinary shot 108144 must retain its generic tracer");
    assert!(
        !gun.projectiles
            .iter()
            .any(|p| p.appearance.particle.fallback() == Some(FLIGHT)),
        "t3853: ordinary fire must not spawn another grenade"
    );
}

#[test]
fn real_demo_baba_brew_replacements_preview_fire_and_barrier_before_native_bursts() {
    use crate::match_state::{EffectKind, projectiles::ABILITY_BULLET_INDICES};
    use bevy::math::{Vec2, Vec3};
    use std::sync::{Arc, Mutex};

    let Some(demo) = deadlock_replay("116596729.dem") else {
        eprintln!("skipping Baba brew fixture: need 116596729.dem and Deadlock VPKs");
        return;
    };

    // Recorded msg 450: pawn 74, entity 2895, subclass 1169498311
    // (ability_baba_hexing_brew_throw). Each shot has one unmasked tag 12,
    // matching a different 6912 VData trail, not primary's silence tracer.
    const SILENCE: u64 = 0xf5fb_7377_4b02_ea27;
    const FIRE: u64 = 0x9f98_8abd_a329_0663;
    const BARRIER: u64 = 0x8d89_8de7_d73d_6b41;
    struct Cast {
        launch: i32,
        origin: Vec3,
        angles: [f32; 2],
        trail: u64,
        burst: i32,
        explosion: u64,
        cp0: Vec3,
    }
    const CASTS: [Cast; 2] = [
        Cast {
            launch: 3849, // shot 109280
            origin: Vec3::new(106.60886, 75.12480, 801.53241),
            angles: [348.0625, 90.53125],
            trail: FIRE,
            burst: 3908,
            explosion: 0x6160_7fcb_47f7_575c,
            cp0: Vec3::new(95.59130, 1263.33118, 396.03125),
        },
        Cast {
            launch: 6199, // shot 146880
            origin: Vec3::new(-109.39003, 917.80371, 426.95328),
            angles: [359.375, 86.0],
            trail: BARRIER,
            burst: 6212,
            explosion: 0xff6d_0eeb_7a8f_7982,
            cp0: Vec3::new(-90.70102, 1185.06873, 396.03125),
        },
    ];

    #[derive(Clone, Copy, Default)]
    struct Seen {
        shots: usize,
        flight: Option<(i32, u32)>,
        samples: usize,
        explosion: Option<u64>,
    }
    let seen = Arc::new(Mutex::new([Seen::default(); CASTS.len()]));
    let observed = Arc::clone(&seen);
    scan_demo(&demo, move |f| {
        let tick = f.tick;
        let keep_scanning = tick < CASTS[1].burst;
        let Some((i, cast)) = CASTS
            .iter()
            .enumerate()
            .find(|(_, c)| (c.launch..=c.burst + 1).contains(&tick))
        else {
            return keep_scanning;
        };
        let mut records = observed.lock().unwrap();
        let s = &mut records[i];
        for shot in f.effects.iter().filter(|e| {
            e.tick == cast.launch
                && e.ability_name.is_none()
                && Vec3::from_array(e.position).distance(cast.origin) < 0.01
        }) {
            let pawn = f.players.iter().find(|p| p.pawn_index == 74).expect("Baba");
            assert_eq!(shot.slot, Some(pawn.slot));
            assert_eq!(shot.kind, EffectKind::Ability);
            assert_eq!(shot.angles, cast.angles);
            assert_eq!(shot.shot.shooter, None, "t{tick}: duplicate generic tracer");
            s.shots += 1;
        }

        // Gravity scale 1.85: only a bounded linear launch preview (first 10
        // ticks), not a measured arc or hit. Check horizontal motion at actual
        // sample ticks; neither 59 nor 13 ticks of flight is reconstructed.
        let mut flights = f
            .projectiles
            .iter()
            .filter(|p| matches!(p.appearance.particle.fallback(), Some(SILENCE | FIRE | BARRIER)));
        let age = tick - cast.launch;
        if age < 10 {
            let p = flights
                .next()
                .unwrap_or_else(|| panic!("t{tick}: missing brew preview"));
            assert!(flights.next().is_none(), "t{tick}: duplicate brew preview");
            assert!(ABILITY_BULLET_INDICES.contains(&p.entity_index));
            assert_eq!(p.visible_since, cast.launch);
            assert_eq!(p.appearance.particle.fallback(), Some(cast.trail), "t{tick}");
            assert_eq!(*s.flight.get_or_insert(p.identity()), p.identity());
            let [pitch, yaw] = cast.angles;
            let horizontal = 1300.0 * pitch.to_radians().cos() * age as f32 / 64.0;
            let expected = Vec2::from_angle(yaw.to_radians()) * horizontal;
            let offset = Vec3::from_array(p.position) - cast.origin;
            assert!(
                offset.is_finite() && offset.truncate().distance(expected) < 0.01,
                "t{tick}: {offset:?}"
            );
            s.samples += 1;
        } else {
            assert!(
                flights.next().is_none(),
                "t{tick}: preview outlived its bound"
            );
        }

        // Independent ParticleManager CREATE, UPDATE_TRANSFORM CP0 and RELEASE
        // records (wire owner 9142346). Preview expiry must not manufacture a burst.
        for p in &f.native_particles {
            assert!(
                !matches!(p.resource, FIRE | BARRIER | SILENCE),
                "t{tick}: duplicate trail"
            );
            if p.start_tick >= cast.launch && CASTS.iter().any(|c| c.explosion == p.resource) {
                assert!(tick >= cast.burst, "t{tick}: premature explosion");
                assert_eq!(p.start_tick, cast.burst);
                assert_eq!(p.resource, cast.explosion);
                assert!(!is_world_particle_system_id(p.id));
                assert!(p.released, "t{tick}: missing recorded release");
                assert_eq!(
                    *s.explosion.get_or_insert(p.id),
                    p.id,
                    "t{tick}: duplicate burst"
                );
                assert!(
                    p.points.iter().any(|cp| {
                        cp.index == 0 && Vec3::from_array(cp.position).distance(cast.cp0) < 0.01
                    }),
                    "t{tick}: missing recorded CP0"
                );
            }
        }
        keep_scanning
    })
    .expect("inspect 116596729.dem through the barrier explosion");

    let seen = seen.lock().unwrap();
    for (s, cast) in seen.iter().zip(CASTS) {
        let tick = cast.launch;
        assert_eq!(s.shots, 1, "t{tick}: expected one FireBullets effect");
        assert!(s.samples >= 2, "t{tick}: need two observed positions");
        assert!(s.explosion.is_some(), "t{tick}: missing later native burst");
    }
    assert_ne!(seen[0].flight, seen[1].flight);
    assert_ne!(seen[0].explosion, seen[1].explosion);
}

#[test]
fn real_demo_holliday_barrel_tracks_the_owned_fuse_until_the_recorded_burst() {
    use crate::match_state::particles::NativeParticleInstance;
    use bevy::math::Vec3;
    use std::sync::{Arc, Mutex};

    let Some(demo) = deadlock_replay("90433228.dem") else {
        eprintln!("skipping Holliday barrel: need 90433228.dem and Deadlock VPKs");
        return;
    };
    const MODEL: u64 = resource_id("models/abilities/astro_explosive.vmdl");
    const BURN: u64 = 0x8d42_848f_7c53_d345;
    const READY: u64 = 0x4336_7457_9349_7e93;
    const BURST: u64 = 0xabda_40db_2cdc_c1e6;
    const CAST: i32 = 2192;
    const FUSE: i32 = 2196;
    const END: i32 = 2220;
    const THROUGH: i32 = 2224;
    // PM 452 + 453: CUSTOMORIGIN_FOLLOW with the same barrel handle.
    // PM 490: independent WORLDORIGIN, created and released at detonation.
    const OWNER: u32 = 12_389_222;
    let last_tick = Arc::new(Mutex::new(CAST - 2));
    let observed = Arc::clone(&last_tick);
    let mut flight = None;
    let mut ids = [None; 3];
    let mut fuse_origin = None;
    let mut latest_position = None;
    demo_window::scan_demo(&demo, THROUGH, move |f| {
        let tick = f.tick;
        if tick < CAST - 1 {
            return true;
        }
        let mut last_tick = observed.lock().unwrap();
        assert_eq!(tick, *last_tick + 1, "incomplete barrel window");
        *last_tick = tick;

        let casts = f.effects.iter().filter(|e| {
            e.ability_name.as_deref() == Some("ability_explosive_barrel")
                && e.tick == tick
                && f.players
                    .iter()
                    .any(|p| p.hero == 14 && p.pawn_index == 84 && Some(p.slot) == e.slot)
        });
        assert_eq!(
            casts.count(),
            usize::from(tick == CAST),
            "t{tick}: Holliday pawn 84"
        );

        let mut barrels = f
            .projectiles
            .iter()
            .filter(|p| p.appearance.model == Some(MODEL));
        let barrel = barrels.next();
        assert!(barrels.next().is_none(), "t{tick}: duplicate barrel");
        assert_eq!(
            barrel.is_some(),
            (CAST..END).contains(&tick),
            "t{tick}: barrel lifetime"
        );

        if let Some(p) = barrel {
            assert_eq!(*flight.get_or_insert(p.identity()), p.identity());
            assert_eq!(p.entity_index as u32, OWNER & 0x3fff);
            assert_eq!(p.serial & 0x3ff, OWNER >> 14);
            assert_eq!(p.visible_since, CAST);
            assert!(p.scale.is_some_and(|s| (s - 1.3).abs() < 0.001));
            latest_position = Some(Vec3::from_array(p.position));
            if tick == FUSE {
                fuse_origin = latest_position;
                assert!(p.rotation.is_some(), "t{tick}: no exact barrel rotation; ownership is unresolved");
                eprintln!("barrel t{tick} network rotation={:?}", p.rotation);
            }
            if tick >= FUSE {
                assert!(matches!(p.appearance.particle, crate::match_state::projectiles::ProjectileParticle::Native(_)),
                    "t{tick}: duplicate burn input or unavailable matching phase");
            }
        }

        let cp = |p: &NativeParticleInstance, index| {
            let point = p
                .points
                .iter()
                .find(|c| c.index == index)
                .unwrap_or_else(|| panic!("t{tick}: missing CP{index} on {:x}", p.resource));
            Vec3::from_array(point.position)
        };
        for (i, resource) in [BURN, READY, BURST].into_iter().enumerate() {
            let burst = resource == BURST;
            let launch = if burst { END } else { FUSE };
            let mut matching = f.native_particles.iter().filter(|p| p.resource == resource);
            let one = matching.next();
            assert!(matching.next().is_none(), "t{tick}: duplicate {resource:x}");
            assert_eq!(
                one.is_some(),
                tick >= launch,
                "t{tick}: {resource:x} lifetime"
            );
            let Some(p) = one else { continue };
            assert_eq!(p.start_tick, launch);
            assert_eq!(
                *ids[i].get_or_insert(p.id),
                p.id,
                "t{tick}: replaced {resource:x}"
            );
            assert!(p.visible && !is_world_particle_system_id(p.id));
            assert_eq!(p.released, burst);
            assert_eq!(p.stop_tick, (!burst && tick >= END).then_some(END));
            assert!(cp(p, 1).distance(Vec3::new(236.22, 1., 1.)) < 0.02);
            // After the owner disappears, keep the last attached sample for
            // endcaps. The separately released burst uses its wire CP0.
            let expected = if burst {
                Vec3::new(7545.9595, -766.03674, 156.6813)
            } else {
                latest_position.expect("barrel sampled before its fuse")
            };
            let actual = cp(p, 0);
            assert!(
                actual.distance(expected) < 0.02,
                "t{tick}: {resource:x} CP0 {actual:?}, expected {expected:?}"
            );
        }
        if tick == END {
            assert!(
                latest_position.unwrap().distance(fuse_origin.unwrap()) > 100.,
                "barrel must move"
            );
        }
        tick < THROUGH
    })
    .expect("inspect 90433228.dem through the barrel explosion");
    assert_eq!(*last_tick.lock().unwrap(), THROUGH);
}

#[test]
#[ignore = "requires 104462978.dem and the mounted ability data"]
fn recorded_chrono_preview_expires_before_later_related_damage() {
    use crate::match_state::{EffectKind, projectiles::ABILITY_BULLET_INDICES};
    use bevy::math::Vec3;
    use std::sync::{Arc, Mutex};

    let demo = deadlock_replay("104462978.dem").expect("mount Deadlock and replay 104462978");
    // C12-window-9500, build 10854: t8647 net packet order 9 has UM365
    // caster 12763223, order 16 GE450 edict 87/ability 2616/shot 222848.
    // The t8693 packets have the same caster and ability, not a shot ID.
    const LAUNCH: i32 = 8647;
    const DAMAGE: i32 = 8693;
    const OWNER: u32 = 12_763_223;
    const FLIGHT: u64 = resource_id("particles/abilities/chrono/chrono_time_bomb_projectile.vpcf");
    const KEY: &str = "citadel_ability_chrono_pulse_grenade";

    let frames = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&frames);
    demo_window::scan_demo(&demo, DAMAGE + 1, move |f| {
        if (LAUNCH - 1..=DAMAGE + 1).contains(&f.tick) {
            output.lock().unwrap().push(f.clone());
        }
        f.tick < DAMAGE + 1
    })
    .expect("read the bounded Chrono witness");
    let frames = frames.lock().unwrap();
    let launch = frames.iter().find(|f| f.tick == LAUNCH).expect("cast tick");
    let slot = launch
        .players
        .iter()
        .find(|p| p.pawn_index == 87 && p.pawn_handle == Some(OWNER))
        .expect("recorded living caster handle")
        .slot;
    assert_eq!(
        launch
            .effects
            .iter()
            .filter(|e| e.slot == Some(slot) && e.ability_name.as_deref() == Some(KEY))
            .count(),
        1
    );
    let mut shots = launch.effects.iter().filter(|e| {
        e.tick == LAUNCH
            && e.kind == EffectKind::Ability
            && e.ability_name.is_none()
            && e.slot == Some(slot)
            && e.shot.range == Some(8192.)
    });
    let shot = shots
        .next()
        .expect("recorded projected launch instead of fallback");
    assert!(shots.next().is_none() && shot.shot.shooter.is_none());

    let mut sampled = 0;
    let mut seen = None;
    let mut prev = None;
    for frame in frames.iter() {
        let tick = frame.tick;
        let mut travel = frame.projectiles.iter().filter(|p| {
            p.appearance.particle.fallback() == Some(FLIGHT)
                && p.visible_since == LAUNCH
                && ABILITY_BULLET_INDICES.contains(&p.entity_index)
        });
        if (LAUNCH..LAUNCH + 10).contains(&tick) {
            let p = travel.next().expect("active bounded preview");
            assert!(travel.next().is_none());
            assert_eq!(p.identity(), *seen.get_or_insert(p.identity()));
            let pos = Vec3::from_array(p.position);
            assert!(pos.is_finite());
            if let Some(old) = prev {
                assert!(pos.distance(old) > 0.);
            }
            prev = Some(pos);
            sampled += 1;
        } else {
            assert!(
                travel.next().is_none(),
                "t{tick}: preview leaked beyond its valid window"
            );
        }
    }
    assert!(sampled >= 2, "need actual pairs of sample ticks");
    let frame = frames
        .iter()
        .find(|f| f.tick == DAMAGE)
        .expect("later damage tick");
    for (amount, point) in [
        (35, Vec3::new(8054.65625, 376.71875, 128.125)),
        (36, Vec3::new(7890.182129, 458.777496, 127.568527)),
    ] {
        assert_eq!(
            frame
                .effects
                .iter()
                .filter(|e| e.slot == Some(slot)
                    && e.kind == EffectKind::Hit
                    && e.amount == amount
                    && Vec3::from_array(e.position).distance(point) < 0.02)
                .count(),
            1
        );
    }
}

// The historical report deliberately aggregates CREATE counts. This opt-in
// probe keeps the first PacketEntities identity; ParticleManager alone only
// carries the low ten serial bits and does not provide a class at that edict.
#[test]
#[ignore = "requires 50403789.dem; bounded historical PacketEntities prefix and mounted VData"]
fn recorded_talon_first_packet_entity_witness() -> Result<()> {
    use super::{abilities_vdata::lookup_ability_projectile, entities::{WorldOrigin, scene_model, world_object_drawn}};
    use crate::source2_projectiles::{NULL_MODEL, ProjectileClasses, ability_id, particle_def};
    use haste::{
        demofile::DemoFile,
        demostream::CmdHeader,
        entities::{DeltaHeader, Entity},
        fxhash,
        parser::{Context, Parser, Visitor},
    };

    const THROUGH: i32 = 36_776;
    const TRAP: &str = "CCitadelProjectile_ImmobilizeTrap";
    const OWL: &str = "CCitadel_Projectile_Guided_Arrow";

    #[derive(Debug)]
    #[allow(dead_code)]
    struct Sample {
        tick: i32,
        entity: i32,
        serial: u32,
        class: Option<&'static str>,
        recognized: bool,
        drawn: bool,
        position: Option<[f32; 3]>,
        ability: Option<u32>,
        model_on_wire: Option<u64>,
        particle_on_wire: Option<u64>,
        model_after_lookup: Option<u64>,
        particle_after_lookup: Option<u64>,
    }

    #[derive(Default)]
    struct Probe {
        classes: ProjectileClasses,
        origin: Option<WorldOrigin>,
        first: [Option<Sample>; 2],
        first_move: [Option<Sample>; 2],
        first_end: [Option<(i32, i32, u32)>; 2],
        anchors: Vec<Sample>,
    }

    impl Probe {
        fn class(&self, entity: &Entity) -> Option<&'static str> {
            [TRAP, OWL].into_iter().find(|class| entity.serializer_name_heq(fxhash::hash_bytes(class.as_bytes())))
        }

        fn sample(&self, tick: i32, entity: &Entity) -> Sample {
            let model_on_wire = scene_model(entity);
            let particle_on_wire = particle_def(entity);
            let ability = ability_id(entity);
            let fallback = ability.and_then(|id| lookup_ability_projectile(id, particle_on_wire));
            Sample {
                tick,
                entity: entity.index(),
                serial: entity.serial(),
                class: self.class(entity),
                recognized: self.classes.class(entity).is_some(),
                drawn: world_object_drawn(entity),
                position: self.origin.and_then(|origin| origin.position(entity)),
                ability,
                model_on_wire,
                particle_on_wire,
                model_after_lookup: model_on_wire.filter(|&model| model != NULL_MODEL)
                    .or_else(|| fallback.and_then(|candidate| candidate.model)),
                particle_after_lookup: particle_on_wire.or_else(|| fallback.and_then(|candidate| candidate.particle)),
            }
        }
    }

    impl Visitor for &mut Probe {
        fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
            if header.tick > THROUGH {
                return Err(anyhow::Error::msg(demo_window::InspectionComplete));
            }
            self.classes.read_command(header, data)?;
            Ok(())
        }

        fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
            if delta == DeltaHeader::CREATE {
                self.origin = self.origin.or_else(|| WorldOrigin::from_world(entity));
            }
            let Some(kind) = self.class(entity) else { return Ok(()) };
            let row = usize::from(kind == OWL);
            let now = ctx.tick();
            if delta == DeltaHeader::CREATE && self.first[row].is_none() {
                self.first[row] = Some(self.sample(now, entity));
            } else if let Some(first) = self.first[row].as_ref()
                && first.entity == entity.index() && first.serial == entity.serial()
            {
                if delta == DeltaHeader::DELETE {
                    self.first_end[row] = Some((now, entity.index(), entity.serial()));
                } else if delta == DeltaHeader::UPDATE && self.first_move[row].is_none() {
                    let later = self.sample(now, entity);
                    if later.position.is_some() && later.position != first.position {
                        self.first_move[row] = Some(later);
                    }
                }
            }
            Ok(())
        }

        fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
            let index = match ctx.tick() {
                15_994 | 16_122 => 2437,
                36_140 | 36_774 => 2121,
                _ => return Ok(()),
            };
            if let Some(entity) = ctx.entities().and_then(|entities| entities.get(&index)) {
                self.anchors.push(self.sample(ctx.tick(), entity));
            }
            Ok(())
        }
    }

    let replay = deadlock_replay("50403789.dem").context("mount the exact historical replay")?;
    let file = File::open(&replay)?;
    assert_eq!(file.metadata()?.len(), 228_898_222, "not the archived recording length");
    let stream = DemoFile::start_reading(BufReader::new(file))?;
    let mut probe = Probe::default();
    let err = Parser::from_stream_with_visitor(stream, &mut probe)?.run_to_end()
        .expect_err("prefix ended before the explicit tick bound");
    assert!(err.is::<demo_window::InspectionComplete>(), "{err:#}");
    for row in 0..2 {
        eprintln!("talon entity raw first={:#?} first_move={:#?} first_end={:?}",
            probe.first[row], probe.first_move[row], probe.first_end[row]);
    }
    eprintln!("talon saved PM anchors, packet-entity lookup={:#?}", probe.anchors);
    assert!(probe.first.iter().all(Option::is_some), "missing an exact recorded PacketEntities CREATE");
    Ok(())
}
