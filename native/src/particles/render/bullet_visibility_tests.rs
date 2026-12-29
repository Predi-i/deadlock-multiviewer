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
                        particle: ProjectileParticle::Fallback(particle),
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
                .find(|p| p.appearance.particle.fallback() == Some(KELVIN));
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

fn unfiltered_kelvin_window() -> Option<&'static [Frame]> {
    let Ok(root) = crate::vpk::find_deadlock_root() else {
        eprintln!("skipping Kelvin cue audit: need Deadlock VPKs");
        return None;
    };
    let demo = root.join("game/citadel/replays/115804130.dem");
    if !demo.is_file() {
        eprintln!("skipping Kelvin cue audit: missing {}", demo.display());
        return None;
    }
    let (frames, slots) = crate::ingest::recorded_kelvin_cue_window(&demo, Some(1))
        .expect("decode 115804130.dem ticks 3740:4232, Focus 2");
    // 4v4 replay normalized into left bank (slots 1..4) and right bank (slots 7..10): 0x3CF.
    assert_eq!(slots, 0x3cf);
    assert!(frames.iter().map(|f| f.tick).eq(3740..=4232));
    Some(frames)
}

#[test]
fn unfiltered_kelvin_roster_pose_continuity() {
    // Follow the same slot lookup and interpolator as playback, not vector order.
    let Some(frames) = unfiltered_kelvin_window() else {
        return;
    };
    let active_indices = [0usize, 1, 2, 3, 6, 7, 8, 9];
    let mut timeline = Timeline::new(frames.to_vec());
    let mut previous = [None; 12];
    let mut max_step = [(0.0_f32, 3740); 12];
    let mut hidden = [0; 12];
    let mut dead = [0; 12];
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
        for index in active_indices {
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
    unfiltered_particle_app_with_cadence(frames, focus, selected, TileCadence::Low)
}

fn unfiltered_particle_app_with_cadence(
    frames: &[Frame],
    focus: bool,
    selected: usize,
    cadence: TileCadence,
) -> App {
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
        .insert_resource(PerformanceSettings::new(None, cadence))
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
    check_unfiltered_kelvin_models(&[
        (false, TileCadence::Low, "Grid Low"),
        (true, TileCadence::Low, "Focus 2"),
    ]);
}

#[test]
#[ignore = "requires installed VPKs and historical replay; use the same local gate as Low/Focus"]
fn unfiltered_kelvin_models_in_grid_full_and_balanced() {
    check_unfiltered_kelvin_models(&[
        (false, TileCadence::Full, "Grid Full"),
        (false, TileCadence::Balanced, "Grid Balanced"),
    ]);
}

fn check_unfiltered_kelvin_models(modes: &[(bool, TileCadence, &str)]) {
    // Unlike check_flight, keep every competing effect, pickup and player and
    // run the whole lead-in between casts. Accumulate failures across both modes.
    let Some(frames) = unfiltered_kelvin_window() else {
        return;
    };
    let mut failures = Vec::new();
    for &(focus, cadence, mode) in modes {
        let mut app = unfiltered_particle_app_with_cadence(frames, focus, 1, cadence);
        let engine = app.world().resource::<NativeParticleEngine>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let expected: Vec<_> = engine.cached_model_mesh_ids(BOMB).collect();
        assert!(!expected.is_empty(), "{mode}: failed to prewarm {BOMB}");
        let cache_ready = engine.archive.as_ref().and_then(|a| a.cached_system_by_id(KELVIN)).is_some();
        assert!(cache_ready, "{mode}: expected exact game graph in synchronous replay cache");
        eprintln!("budget {mode}: graph_cached={cache_ready} model_parts={}", expected.len());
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
        for f in frames {
            let tick = f.tick;
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.advance(f64::from(tick - previous) / TICKS_PER_SECOND, true);
                assert_eq!(timeline.last_tick, Some(tick));
            }
            previous = tick;
            let traced = matches!(tick, 3761..=3765 | 4229..=4231);
            let budget_target = traced.then(|| f.projectiles.iter().find(|p| {
                p.appearance.particle.fallback() == Some(KELVIN)
            })).flatten().map(|p| {
                0x4000_0000_0000_0000u64 | (u64::from(p.entity_index as u32) << 32)
                    | u64::from(p.serial)
            });
            app.world_mut().resource_mut::<NativeParticleEngine>()
                .sim.watch_emission_budget(budget_target);
            app.update();
            if traced && let Some(trace) = app.world().resource::<NativeParticleEngine>()
                .sim.emission_budget_trace()
            {
                if trace.before_sync.is_some() {
                    eprintln!("budget {mode} t{tick} {trace:?}");
                } else {
                    eprintln!("budget {mode} t{tick} cadence held (no rebuild)");
                }
            }

            let (launch, impact) = match tick {
                3760..=3766 => (3761, 3765),
                4228..=4232 => (4229, 4231),
                _ => continue,
            };
            let flying = (launch..impact).contains(&tick);
            let shot = f
                .projectiles
                .iter()
                .find(|p| p.visible_since == launch && p.appearance.particle.fallback() == Some(KELVIN));
            assert_eq!(shot.is_some(), flying, "{mode} t{tick} recorded input");
            let engine = app.world().resource::<NativeParticleEngine>();
            // Grid may hold the last rebuild's sampled position between updates.
            let present = shot.and_then(|p| {
                let timeline = &app.world().resource::<Director>().timeline;
                let key = timeline
                    .projectile_keys()
                    .zip(timeline.projectile_poses())
                    .find_map(|(key, (sample, _))| {
                        (sample.identity() == p.identity() && sample.visible_since == launch)
                            .then_some(key)
                    })?;
                let (_, consumed) = engine.presented_projectiles().find(|(k, _)| *k == key)?;
                assert_eq!(
                    consumed.source_radius,
                    p.radius.unwrap_or(0.).max(p.width.unwrap_or(0.)),
                    "{mode} t{tick}: held radius from another lifetime"
                );
                Some(world(consumed.source_position))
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
            // The owned admitted graph can emit a model with its own rotation,
            // scale and radius. Checking finite values alone admits transforms
            // from another model that happens to use the same pooled geometry.
            let mut transforms = Vec::new();
            if let Some(inst) = admitted {
                for sub in &inst.subsystems {
                    let local_age = (sub.age - sub.delay).max(0.);
                    for rend in &sub.def.renderers {
                        let RendererDef::Models {
                            models,
                            ignore_radius,
                            alpha_scale,
                            scale_multiplier,
                            component_scale,
                            ..
                        } = rend
                        else {
                            continue;
                        };
                        if models.first().is_none_or(|p| p != BOMB) {
                            continue;
                        }
                        emitted += u64::from(sub.emitted_total);
                        live += sub.particles.len();
                        for p in &sub.particles {
                            assert!(
                                p.radius.is_finite(),
                                "{mode} t{tick}: nonfinite owned model radius"
                            );
                            let ctx = p.eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let mut rng = Rng::new(p.seq_index ^ 0x19d4_82b3);
                            let _ = alpha_scale.eval(&ctx, &mut rng);
                            let base = if *ignore_radius {
                                inst.scale_override * SCALE
                            } else {
                                p.radius
                                    * scale_multiplier.eval(&ctx, &mut rng).max(0.01)
                                    * inst.scale_override
                                    * SCALE
                            }
                            .clamp(0.0005, 4.);
                            let cs = component_scale.eval(&ctx, &mut rng);
                            let scale =
                                Vec3::new(cs.x, cs.z, cs.y).abs().max(Vec3::splat(0.01)) * base;
                            let scale = scale.clamp(Vec3::splat(0.0005), Vec3::splat(4.));
                            let rotation = if p.rotation_3d.length_squared() > 1e-4 {
                                model_rotation(p.rotation_3d.to_array())
                            } else {
                                Quat::from_rotation_y(p.rotation_deg.to_radians())
                            };
                            transforms.push((world(p.pos.to_array()), scale, rotation));
                        }
                    }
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
                valid &= present.is_some_and(|pos| tf.translation.distance(pos) < 1e-4)
                    && transforms.iter().any(|(pos, scale, rotation)| {
                        tf.translation.distance(*pos) < 1e-4
                            && tf.scale.distance(*scale) < 1e-5
                            && tf.rotation.dot(*rotation).abs() >= 0.99999
                    })
                    && materials
                        .get(&mat.0)
                        .is_some_and(|m| m.base_color.to_linear().alpha > 0.);
            }
            let ok = parts.iter().all(|&count| count == usize::from(flying))
                && valid
                && (!flying || (drawable && live > 0 && present.is_some()));
            eprintln!(
                "{mode} t{tick} launch={launch} flying={flying} inputs(native,pickups,effects)={:?} \
                 presented={present:?} admitted={} drawable={drawable} active_instances={} \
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
    const BURN: u64 = resource_id("particles/abilities/astro/astro_barrel_rope_burn.vpcf");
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
        app.world_mut()
            .resource_mut::<NativeParticleEngine>()
            .batch_audit = Some(Box::default());
        let mut fallback_receipts = 0;
        let mut burn_receipts = 0;
        let mut burn_identity = None;
        let mut models = app
            .world_mut()
            .query_filtered::<(&Visibility, &Mesh3d, &Transform), With<NativeParticleModel>>();
        for f in &frames {
            let tick = f.tick;
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.advance(
                    if tick == 2150 {
                        0.
                    } else {
                        1. / TICKS_PER_SECOND
                    },
                    true,
                );
                assert_eq!(timeline.last_tick, Some(tick));
            }
            let expected = f
                .native_particles
                .iter()
                .find(|p| p.resource == BURN && p.visible && p.start_tick == 2196);
            let budget_target = expected.filter(|_| matches!(tick, 2196..=2204 | 2213 | 2219 | 2220 | 2224));
            app.world_mut().resource_mut::<NativeParticleEngine>()
                .sim.watch_emission_budget(budget_target.map(|p| p.id));
            app.update();
            let shot = f
                .projectiles
                .iter()
                .find(|p| p.appearance.model == Some(resource_id(MODEL)));
            let flying = (2192..2220).contains(&tick);
            assert_eq!(shot.is_some(), flying, "t{tick}: recorded barrel");
            let engine = app.world().resource::<NativeParticleEngine>();
            let parts: HashSet<_> = engine.cached_model_mesh_ids(MODEL).collect();
            // Track actual CPU geometry spans, not just duplicate ingest inputs.
            // Late authored tails may still draw, but only on the owned PM ID.
            if let Some(p) = budget_target {
                let sim = engine.sim.instances.get(&p.id);
                let mut live_renderers = Vec::new();
                if let Some(inst) = sim {
                    for sub in inst.subsystems.iter().filter(|sub| !sub.particles.is_empty()) {
                        for renderer in &sub.def.renderers {
                            let (textures, tiled) = match renderer {
                                RendererDef::Sprites { textures, .. } => (textures, false),
                                RendererDef::Ropes { textures, .. } | RendererDef::Trails { textures, .. } => (textures, true),
                                _ => continue,
                            };
                            let (t0, t1) = select_active_textures(textures);
                            let slots: Vec<_> = [t0, t1].into_iter().flatten().map(|t| {
                                let key = engine.lookup_tex_id(&t.path, tiled && t.gradient_stops.is_none());
                                (t.path.as_str(), key)
                            }).collect();
                            live_renderers.push((sub.def.path.as_str(), sub.particles.len(),
                                inst.has_pinned_endpoints(&sub.def), slots));
                        }
                    }
                }
                let index_count: u32 = engine.batch_draws().flat_map(|(_, spans)| spans)
                    .filter(|s| s.instance == p.id && s.resource == BURN)
                    .map(|s| s.index_count).sum();
                if let Some(trace) = engine.sim.emission_budget_trace().filter(|t| t.before_sync.is_some()) {
                    eprintln!("barrel budget focus={focus} t{tick} sim={:?} indices={index_count} live={live_renderers:?} {trace:?}",
                        sim.map(|inst| (inst.visible, inst.stopped)));
                } else {
                    eprintln!("barrel budget focus={focus} t{tick} cadence held indices={index_count}");
                }
            }
            if let Some(p) = expected {
                if let Some(shot) = shot {
                    assert_eq!(
                        shot.appearance.particle,
                        ProjectileParticle::Native(p.id),
                        "t{tick}: exact published native receipt",
                    );
                }
                assert_eq!(
                    *burn_identity.get_or_insert(p.id),
                    p.id,
                    "t{tick}: burn changed lifetime"
                );
            }
            if (2192..=2224).contains(&tick) {
                for span in engine
                    .batch_draws()
                    .flat_map(|(_, spans)| spans)
                    .filter(|s| s.resource == BURN)
                {
                    assert!(span.index_count > 0);
                    if tick < 2196 {
                        let p = shot.expect("fallback barrel before PM create");
                        let fallback = 0x4000_0000_0000_0000 | (u64::from(p.entity_index as u32) << 32)
                            | u64::from(p.serial);
                        assert_eq!(span.instance, fallback, "focus={focus} t{tick}: pre-PM phase");
                        fallback_receipts += 1;
                        continue;
                    }
                    assert_eq!(
                        Some(span.instance),
                        burn_identity,
                        "focus={focus} t{tick}: second burn producer"
                    );
                    if tick < 2220 && span.pose_tick >= 2196 {
                        burn_receipts += 1;
                    }
                }
            }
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
        assert!(fallback_receipts > 0, "focus={focus}: no pre-PM fallback geometry");
        assert!(
            burn_receipts > 0,
            "focus={focus}: no owned burn geometry while the barrel moves"
        );
        eprintln!("focus={focus}: barrel pre-PM spans={fallback_receipts}, native burn id={burn_identity:?} spans={burn_receipts}");
    }
}
