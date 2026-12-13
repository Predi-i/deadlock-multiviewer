//! Main-world ECS checks, not per-camera extraction or GPU submission.
use super::{projectile_cadence_tests::frame, *};
use crate::{
    match_state::{
        EffectKind,
        projectiles::{Projectile, ProjectileAppearance},
    },
    perf::{PerformanceSettings, TileCadence},
};
use std::sync::Arc;

const KELVIN: u64 = 0x343d_7aa4_58bd_6b29;
const BOMB: &str = "models/abilities/kelvin_fx_bomb_model.vmdl";

fn check_flight(frames: &[Frame], model: &str) {
    for focus in [false, true] {
        let mode = if focus { "Focus" } else { "Grid Low" };
        let mut director = Director::new(default(), frames.to_vec(), None);
        director.focus = focus;
        let mut engine = NativeParticleEngine::default();
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        engine.prewarm_replay(
            director.timeline.all_replay_particles(),
            &mut meshes,
            &mut images,
        );
        let parts = engine
            .model_meshes
            .get(model)
            .and_then(Option::as_ref)
            .unwrap_or_else(|| panic!("prewarm failed to decode {model}"));
        assert!(!parts.is_empty());
        let mut expected = HashSet::new();
        for part in parts {
            let mesh = meshes.get(&part.mesh).unwrap();
            assert!(mesh.count_vertices() >= 3 && mesh.indices().is_some_and(|i| i.len() >= 3));
            expected.insert(part.mesh.id());
        }

        let mut app = App::new();
        app.insert_resource(director)
            .insert_resource(PerformanceSettings::new(Some(60), TileCadence::Low))
            .insert_resource(engine)
            .insert_resource(meshes)
            .insert_resource(images)
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<S2ParticleMaterial>>()
            .add_systems(Update, update_native_particles);
        let mut query = app.world_mut().query_filtered::<(
            &Visibility,
            &Mesh3d,
            &MeshMaterial3d<StandardMaterial>,
            &Transform,
        ), With<NativeParticleModel>>();
        let mut previous = frames[0].tick;
        let mut active = false;
        for f in frames {
            let tick = f.tick;
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.advance(f64::from(tick - previous) / TICKS_PER_SECOND, true);
                assert_eq!(timeline.last_tick, Some(tick));
                assert!(
                    !timeline.has_effects(),
                    "{mode} t{tick}: duplicate generic tracer"
                );
            }
            previous = tick;
            app.update();

            let sample = f.projectiles.first();
            let materials = app.world().resource::<Assets<StandardMaterial>>();
            let mut visible = HashSet::new();
            for (vis, mesh, mat, tf) in query.iter(app.world()) {
                if *vis != Visibility::Visible || !expected.contains(&mesh.0.id()) {
                    continue;
                }
                let p = sample.unwrap_or_else(|| {
                    panic!(
                        "{mode} t{tick}: {model} visible outside flight at {:?}",
                        tf.translation
                    )
                });
                assert!(
                    visible.insert(mesh.0.id()),
                    "{mode} t{tick}: duplicate {model} part"
                );
                assert!(materials.get(&mat.0).unwrap().base_color.to_linear().alpha > 0.);
                assert!(tf.scale.is_finite() && tf.scale.min_element() > 0.);
                // Both child models use PositionLock. Grid may hold the launch
                // pose between rebuilds; Focus must track each moving sample.
                if focus || !active {
                    assert!(
                        tf.translation.distance(world(p.position)) < 1e-4,
                        "{mode} t{tick}: {model} at {:?}, expected {:?}",
                        tf.translation,
                        world(p.position)
                    );
                }
            }
            active = sample.is_some();
            if active {
                assert_eq!(visible, expected, "{mode} t{tick}: {model} parts");
            }
        }
    }
}

#[test]
fn short_bullet_models_with_installed_vpks_in_grid_and_focus() {
    if crate::vpk::pak01_path().is_none() {
        eprintln!("skipping bullet models: need Deadlock VPKs");
        return;
    }
    // Synthetic moving samples, not a reconstruction of ballistics or a recorded Chrono cast.
    for (particle, model, start, end) in [
        (KELVIN, BOMB, 3761, 3765),
        (
            0xcca2_4305_4bb9_f082,
            "models/heroes_staging/chrono/chrono_projectile_fx_model.vmdl",
            4229,
            4231,
        ),
    ] {
        let frames: Vec<_> = (start - 1..=end)
            .map(|tick| {
                let shot = Projectile {
                    entity_index: 0x4000,
                    serial: 1,
                    visible_since: start,
                    appearance: ProjectileAppearance {
                        model: None,
                        particle: Some(particle),
                    },
                    position: [100. + 25. * (tick - start) as f32, 200., 300.],
                    rotation: None,
                    scale: None,
                    radius: None,
                    width: None,
                };
                frame(tick, (start..end).contains(&tick).then_some(shot))
            })
            .collect();
        check_flight(&frames, model);
    }
}

#[test]
fn recorded_kelvin_bullet_models_in_grid_and_focus() {
    let Ok(root) = crate::vpk::find_deadlock_root() else {
        eprintln!("skipping recorded Kelvin models: need Deadlock VPKs");
        return;
    };
    let demo = root.join("game/citadel/replays/115804130.dem");
    if !demo.is_file() {
        eprintln!("skipping recorded Kelvin models: need 115804130.dem");
        return;
    }
    // Keep only the flight and its FireBullets effect. Neither the explosion
    // nor unrelated combat can satisfy the mesh check or queue a generic shot.
    let frames = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&frames);
    crate::ingest::scan_demo(&demo, move |f| {
        if matches!(f.tick, 3760..=3766 | 4228..=4232) {
            let flight = f
                .projectiles
                .iter()
                .find(|p| p.appearance.particle == Some(KELVIN));
            let mut isolated = frame(f.tick, flight.copied());
            isolated.effects.extend(
                f.effects
                    .iter()
                    .filter(|e| {
                        matches!(e.tick, 3761 | 4229)
                            && e.kind == EffectKind::Ability
                            && e.ability_name.is_none()
                    })
                    .cloned(),
            );
            captured.lock().unwrap().push(isolated);
        }
        f.tick < 4232
    })
    .unwrap();
    let frames = frames.lock().unwrap();
    for (start, end) in [(3761, 3765), (4229, 4231)] {
        assert!(
            frames
                .iter()
                .any(|f| f.effects.iter().any(|e| e.tick == start))
        );
        assert!(
            frames
                .iter()
                .any(|f| (start..end).contains(&f.tick) && !f.projectiles.is_empty())
        );
        assert!(
            frames
                .iter()
                .any(|f| (end..=end + 1).contains(&f.tick) && f.projectiles.is_empty())
        );
    }
    check_flight(&frames, BOMB);
}

fn unfiltered_kelvin_window() -> Option<Vec<Frame>> {
    let Ok(root) = crate::vpk::find_deadlock_root() else {
        eprintln!("skipping Kelvin cue audit: need Deadlock VPKs");
        return None;
    };
    let demo = root.join("game/citadel/replays/115804130.dem");
    if !demo.is_file() {
        eprintln!("skipping Kelvin cue audit: missing {}", demo.display());
        return None;
    }
    let (frames, slots) = crate::ingest::replay_cue_audit_window(&demo, "3740:4232", Some(1))
        .expect("decode 115804130.dem ticks 3740:4232, Focus 2");
    assert_eq!(slots, 0x0ff);
    assert!(frames.iter().map(|f| f.tick).eq(3740..=4232));
    Some(frames)
}

#[test]
fn unfiltered_kelvin_roster_pose_continuity() {
    // Follow the same slot lookup and interpolator as playback, not vector order.
    let Some(frames) = unfiltered_kelvin_window() else {
        return;
    };
    let mut timeline = Timeline::new(frames);
    let mut previous = [None; 8];
    let mut max_step = [(0.0_f32, 3740); 8];
    let mut hidden = [0; 8];
    let mut dead = [0; 8];
    let mut jumps = Vec::new();
    for tick in 3740..=4232 {
        timeline.advance(
            if tick == 3740 {
                0.
            } else {
                1. / TICKS_PER_SECOND
            },
            true,
        );
        assert_eq!(timeline.last_tick, Some(tick));
        assert_eq!(timeline.shown.iter().flatten().count(), 8);
        let mut pawns = HashSet::new();
        for index in 0..8 {
            let slot = index + 1;
            let p = timeline.shown[index]
                .as_ref()
                .unwrap_or_else(|| panic!("missing slot {slot} at t{tick}"));
            assert_eq!(usize::from(p.slot), slot);
            assert!(
                p.pawn_index > 0 && pawns.insert(p.pawn_index),
                "slot {slot} t{tick}: invalid or duplicate pawn {}",
                p.pawn_index
            );
            let id = (p.hero, p.pawn_index);
            if slot == 2 {
                assert_eq!(id, (12, 76));
            }
            let pose =
                crate::match_state::pose::pose(&timeline, index).expect("occupied camera pose");
            assert!(
                pose.position.is_finite()
                    && pose.velocity.is_finite()
                    && pose
                        .eye_angles
                        .into_iter()
                        .chain([pose.pitch, pose.yaw, pose.body_yaw])
                        .all(f32::is_finite)
                    && p.scale > 0.,
                "invalid pose slot {slot} t{tick}"
            );
            assert!(
                pose.position.distance(world(p.position)) < 1e-4,
                "slot {slot} t{tick}: pose drift"
            );
            if let Some((old_id, old_position, alive)) = previous[index] {
                assert_eq!(id, old_id, "slot {slot} identity changed at t{tick}");
                // Ignore death/observer transitions. pose() considers a live segment
                // discontinuous above 144 squared scene units.
                if alive && p.alive() {
                    let d2 = pose.position.distance_squared(old_position);
                    if d2 > max_step[index].0 {
                        max_step[index] = (d2, tick);
                    }
                    if d2 > 144. {
                        jumps.push((slot, tick, old_position, pose.position));
                    }
                }
            }
            previous[index] = Some((id, pose.position, p.alive()));
            hidden[index] += usize::from(p.hidden);
            dead[index] += usize::from(!p.alive());
            if matches!(tick, 3740 | 3761 | 4229 | 4232) {
                eprintln!(
                    "roster t{tick} slot={slot} hero={} pawn_index={} source={:?} alive={} hidden={}",
                    p.hero,
                    p.pawn_index,
                    p.position,
                    p.alive(),
                    p.hidden
                );
            }
        }
    }
    for (i, (d2, tick)) in max_step.into_iter().enumerate() {
        eprintln!(
            "roster slot={} samples=493 max_live_step_world={:.4} at=t{tick} hidden_ticks={} dead_ticks={}",
            i + 1,
            d2.sqrt(),
            hidden[i],
            dead[i]
        );
    }
    assert!(
        jumps.is_empty(),
        "live discontinuities (slot,tick,from,to): {jumps:?}"
    );
}

fn unfiltered_particle_app(frames: &[Frame], focus: bool, selected: usize) -> App {
    let mut director = Director::new(default(), frames.to_vec(), None);
    director.focus = focus;
    director.selected = if focus { selected } else { 0 };
    let mut engine = NativeParticleEngine::default();
    assert!(engine.is_available(), "failed to open installed VPKs");
    let mut meshes = Assets::<Mesh>::default();
    let mut images = Assets::<Image>::default();
    engine.prewarm_replay(
        director.timeline.all_replay_particles(),
        &mut meshes,
        &mut images,
    );
    let mut app = App::new();
    app.insert_resource(director)
        .insert_resource(PerformanceSettings::new(None, TileCadence::Low))
        .insert_resource(engine)
        .insert_resource(meshes)
        .insert_resource(images)
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<S2ParticleMaterial>>()
        .add_systems(Update, update_native_particles);
    app
}

#[test]
fn unfiltered_kelvin_models_in_grid_low_and_focus_2() {
    // Unlike check_flight, keep every competing effect, pickup and player and
    // run the whole lead-in between casts. Accumulate failures across both modes.
    let Some(frames) = unfiltered_kelvin_window() else {
        return;
    };
    let mut failures = Vec::new();
    for focus in [false, true] {
        let mode = if focus { "Focus 2" } else { "Grid Low" };
        let mut app = unfiltered_particle_app(&frames, focus, 1);
        let engine = app.world().resource::<NativeParticleEngine>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let expected: Vec<_> = engine.cached_model_mesh_ids(BOMB).collect();
        assert!(!expected.is_empty(), "{mode}: failed to prewarm {BOMB}");
        for &id in &expected {
            let mesh = meshes.get(id).expect("prewarmed Kelvin model part");
            assert!(
                mesh.count_vertices() >= 3 && mesh.indices().is_some_and(|i| i.len() >= 3),
                "{mode}: empty {BOMB} part {id:?}"
            );
        }
        let mut models = app.world_mut().query_filtered::<(
            &Visibility,
            &Mesh3d,
            &MeshMaterial3d<StandardMaterial>,
            &Transform,
        ), With<NativeParticleModel>>();
        let mut previous = frames[0].tick;
        for f in &frames {
            let tick = f.tick;
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.advance(f64::from(tick - previous) / TICKS_PER_SECOND, true);
                assert_eq!(timeline.last_tick, Some(tick));
            }
            previous = tick;
            app.update();

            let (launch, impact) = match tick {
                3760..=3766 => (3761, 3765),
                4228..=4232 => (4229, 4231),
                _ => continue,
            };
            let flying = (launch..impact).contains(&tick);
            let shot = f
                .projectiles
                .iter()
                .find(|p| p.visible_since == launch && p.appearance.particle == Some(KELVIN));
            assert_eq!(shot.is_some(), flying, "{mode} t{tick} recorded input");
            let engine = app.world().resource::<NativeParticleEngine>();
            // Grid may hold the last rebuild's sampled position between updates.
            let presented = shot.and_then(|p| {
                engine
                    .presented_projectiles()
                    .find(|(_, pose)| pose.entity_index == p.entity_index)
                    .map(|(_, pose)| world(pose.source_position))
            });
            let sim = &engine.sim;
            let admitted = shot.and_then(|p| {
                // Same key as sync_projectile_instance, excluding any lingering
                // explosion or unrelated system using the same mesh path.
                let id = 0x4000_0000_0000_0000u64
                    | ((p.entity_index as u32 as u64) << 32)
                    | u64::from(p.serial);
                sim.instances
                    .get(&id)
                    .filter(|inst| inst.resource == KELVIN)
            });
            let drawable =
                admitted.is_some_and(|inst| inst.visible && sim.should_draw_models(inst));
            let (mut emitted, mut live) = (0u64, 0usize);
            for sub in admitted.into_iter().flat_map(|i| &i.subsystems) {
                if sub.def.renderers.iter().any(|r| {
                    matches!(r, RendererDef::Models { models, .. }
                    if models.first().is_some_and(|path| path == BOMB))
                }) {
                    emitted += u64::from(sub.emitted_total);
                    live += sub.particles.len();
                }
            }
            // step_all's emission budget is local. Post-retirement population
            // cannot recover it: deaths do not refund budget during the step.
            let particles: usize = sim
                .instances
                .values()
                .flat_map(|i| &i.subsystems)
                .map(|s| s.particles.len())
                .sum();
            let materials = app.world().resource::<Assets<StandardMaterial>>();
            let mut parts = vec![0usize; expected.len()];
            let mut valid = true;
            let mut visible_models = 0;
            for (vis, mesh, mat, tf) in models.iter(app.world()) {
                if *vis != Visibility::Visible {
                    continue;
                }
                visible_models += 1;
                let Some(index) = expected.iter().position(|&id| id == mesh.0.id()) else {
                    continue;
                };
                parts[index] += 1;
                valid &= presented.is_some_and(|pos| tf.translation.distance(pos) < 1e-4)
                    && tf.scale.is_finite()
                    && tf.scale.min_element() > 0.
                    && tf.rotation.is_finite()
                    && materials
                        .get(&mat.0)
                        .is_some_and(|m| m.base_color.to_linear().alpha > 0.);
            }
            let ok = parts.iter().all(|&count| count == usize::from(flying))
                && valid
                && (!flying || (drawable && live > 0 && presented.is_some()));
            eprintln!(
                "{mode} t{tick} launch={launch} flying={flying} inputs(native,pickups,effects)={:?} \
                 presented={presented:?} admitted={} drawable={drawable} active_instances={} \
                 particles_after={} budget_remaining=unavailable bomb_emitted={emitted} bomb_live={live} \
                 visible_models={visible_models} bomb_part_counts={parts:?} valid={valid} ok={ok}",
                (f.native_particles.len(), f.pickups.len(), f.effects.len()),
                usize::from(admitted.is_some()),
                sim.instances.len(),
                particles,
            );
            if !ok {
                failures.push((mode, tick, parts));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{BOMB} main-world failures (mode,tick,parts): {failures:?}"
    );
}

#[test]
fn unfiltered_holliday_projectile_admission_control() {
    const MODEL: &str = "models/abilities/astro_explosive.vmdl";
    let Ok(root) = crate::vpk::find_deadlock_root() else {
        eprintln!("skipping Holliday cue audit: need Deadlock VPKs");
        return;
    };
    let demo = root.join("game/citadel/replays/90433228.dem");
    if !demo.is_file() {
        eprintln!("skipping Holliday cue audit: missing {}", demo.display());
        return;
    }
    let (frames, slots) = crate::ingest::replay_cue_audit_window(&demo, "2150:2260", Some(4))
        .expect("decode 90433228.dem ticks 2150:2260, Focus 5");
    assert_eq!(slots, 0xfff);
    assert!(frames.iter().map(|f| f.tick).eq(2150..=2260));
    for focus in [false, true] {
        let mut app = unfiltered_particle_app(&frames, focus, 4);
        let mut models = app
            .world_mut()
            .query_filtered::<(&Visibility, &Mesh3d, &Transform), With<NativeParticleModel>>();
        for f in &frames {
            let tick = f.tick;
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.advance(if tick == 2150 { 0. } else { 1. / TICKS_PER_SECOND }, true);
                assert_eq!(timeline.last_tick, Some(tick));
            }
            app.update();
            let shot = f
                .projectiles
                .iter()
                .find(|p| p.appearance.model == Some(resource_id(MODEL)));
            let flying = (2192..2220).contains(&tick);
            assert_eq!(shot.is_some(), flying, "t{tick}: recorded barrel");
            let engine = app.world().resource::<NativeParticleEngine>();
            let parts: HashSet<_> = engine.cached_model_mesh_ids(MODEL).collect();
            let mut shown = HashSet::new();
            for (vis, mesh, tf) in models.iter(app.world()) {
                if *vis != Visibility::Visible || !parts.contains(&mesh.0.id()) {
                    continue;
                }
                let p = shot.unwrap_or_else(|| panic!("t{tick}: barrel outside flight"));
                let (_, pose) = engine
                    .presented_projectiles()
                    .find(|(_, pose)| pose.entity_index == p.entity_index)
                    .expect("barrel presentation");
                assert!(tf.translation.distance(world(pose.source_position)) < 1e-4);
                assert!(shown.insert(mesh.0.id()), "t{tick}: duplicate barrel part");
            }
            if flying {
                assert!(!parts.is_empty(), "t{tick}: no barrel mesh");
                assert_eq!(shown, parts, "focus={focus} t{tick}: barrel parts");
            }
        }
    }
}
