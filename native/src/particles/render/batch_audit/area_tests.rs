//! Mounted graph controls, deliberately independent of gameplay attribution.
//! CPU batches only: neither an encoded command nor a depth/visibility test.
use super::*;
use crate::{
    match_state::particles::NativeParticleInstance,
    perf::{PerformanceSettings, TileCadence},
};
use std::collections::BTreeMap;

fn cp(index: u8, position: [f32; 3]) -> ControlPointSample {
    ControlPointSample {
        binding_current: true,
        index,
        position,
        orientation: [0., 0., 0., 1.],
    }
}

fn probe(app: &mut App, sample: NativeParticleInstance, focus: bool, wanted: &str) {
    let mut positive = BTreeMap::<String, usize>::new();
    let mut rejected = sample.clone();
    rejected.id += 1 << 20;
    rejected.visible = false;
    for dt in [0, 5, 10] {
        let tick = sample.start_tick + dt;
        let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
        timeline.clock = f64::from(tick);
        timeline.native_particles = vec![sample.clone(), rejected.clone()];
        app.update();
        let engine = app.world().resource::<NativeParticleEngine>();
        for (mesh, spans) in engine.batch_draws() {
            let slot = engine
                .batches
                .values()
                .find(|slot| slot.mesh.id() == mesh)
                .unwrap();
            assert!(slot.was_visible);
            let geo = &slot.geo;
            let mut end = 0;
            for span in spans {
                assert_eq!(span.instance, sample.id, "hidden or stale source");
                assert_eq!(span.pose_tick, tick);
                assert_eq!(span.resource, sample.resource);
                assert_eq!(span.first_index as usize, end);
                end += span.index_count as usize;
                let inst = &engine.sim.instances[&span.instance];
                let sub = &inst.subsystems[span.subsystem as usize];
                let indices = &geo.indices[span.first_index as usize..end];
                for quad in indices.chunks_exact(6) {
                    if quad.iter().any(|&v| {
                        let i = v as usize;
                        let p = Vec3::from_array(geo.positions[i]);
                        let t = geo.tangents[i];
                        let c = geo.colors[i];
                        assert!(p.is_finite() && t.iter().chain(&c).all(|x| x.is_finite()));
                        t[1] > 0. && c[3] > 0. && c[..3].iter().any(|&x| x > 0.)
                    }) {
                        *positive.entry(sub.def.path.clone()).or_default() += quad.len();
                    }
                }
            }
            assert_eq!(end, geo.indices.len());
        }
    }
    eprintln!(
        "[CPU_BATCH] focus={focus} resource={:016x} tick={} positive={positive:?}",
        sample.resource, sample.start_tick
    );
    assert!(
        positive.contains_key(wanted),
        "missing {wanted} in {positive:?}"
    );
    let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
    timeline.clock -= 20.;
    timeline.native_particles.clear();
    app.update();
    assert!(
        app.world()
            .resource::<NativeParticleEngine>()
            .batch_draws()
            .next()
            .is_none()
    );
}

#[test]
#[ignore = "requires installed VPKs"]
fn area_and_parry_graphs_in_grid_and_focus() {
    // First bundled bomb. CP2/CP1 are dimensions, not scene positions.
    let center = [-6180.51367, -4645.4873, 386.07611];
    let radius = 460.62988;
    let fixtures = [
        (
            82681,
            112196,
            true,
            "particles/abilities/ghost/ghost_blood_bomb_warning.vpcf",
            vec![
                cp(0, [-6181.36475, -4644.25195, 386.07611]),
                cp(2, [radius; 3]),
            ],
            "particles/abilities/ghost/ghost_blood_bomb_warning_aoe.vpcf",
        ),
        (
            82701,
            112247,
            true,
            "particles/abilities/ghost/ghost_blood_bomb_explode.vpcf",
            vec![cp(0, center), cp(1, [radius; 3])],
            "particles/abilities/ghost/ghost_blood_bomb_explode_core.vpcf",
        ),
        (
            82710,
            112247,
            false,
            "particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf",
            vec![cp(0, center), cp(1, [radius, radius, 80.])],
            "particles/abilities/ghost/ghost_blood_bomb_spilled_blood_aoe.vpcf",
        ),
        // Replay 141230379, CP1 literal from the trace, synthetic owner position.
        (
            1930,
            3698,
            false,
            "particles/abilities/melee/melee_parry.vpcf",
            vec![cp(0, [100., 50., 20.]), cp(1, [0.75, 0., 0.])],
            "particles/abilities/melee/melee_parry_symbol.vpcf",
        ),
    ];
    for focus in [false, true] {
        let mut app = mounted(focus, fixtures.iter().map(|f| resource_id(f.3)));
        for (id, start_tick, released, path, points, wanted) in fixtures.clone() {
            probe(
                &mut app,
                NativeParticleInstance {
                    id,
                    start_tick,
                    released,
                    resource: resource_id(path),
                    points,
                    visible: true,
                    tint: None,
                    stop_tick: None,
                },
                focus,
                wanted,
            );
        }
    }
}

pub(super) fn mounted(focus: bool, resources: impl Iterator<Item = u64>) -> App {
    let mut director = Director::new(default(), vec![], None);
    director.focus = focus;
    let mut engine = NativeParticleEngine::default();
    engine.batch_audit = Some(Box::default());
    let mut meshes = Assets::<Mesh>::default();
    let mut images = Assets::<Image>::default();
    engine.prewarm_replay(resources, &mut meshes, &mut images);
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

// Only called for the recorded warning, not other graphs or frames. Track
// atlas lookup and populated slots separately from live particles and indices.
fn trace_recorded_area(engine: &NativeParticleEngine, frame: &Frame, id: u64, slots_before_cut: usize, focus: bool, pass: i32) {
    let input = frame.native_particles.iter().enumerate().find(|(_, p)| p.id == id)
        .map(|(ordinal, p)| (ordinal, p.visible, p.released, p.stop_tick,
            p.points.iter().filter(|cp| matches!(cp.index, 0 | 2 | 60 | 61))
                .map(|cp| (cp.index, cp.position, cp.binding_current)).collect::<Vec<_>>()));
    let inst = engine.sim.instances.get(&id);
    let subsystems: Vec<_> = inst.into_iter().flat_map(|i| &i.subsystems).map(|sub| {
        let textures: Vec<_> = sub.def.renderers.iter().filter_map(|renderer| {
            let (inputs, repeat) = match renderer {
                RendererDef::Sprites { textures, .. } => (textures, false),
                RendererDef::Trails { textures, .. } | RendererDef::Ropes { textures, .. } => (textures, true),
                _ => return None,
            };
            let (first, second) = select_active_textures(inputs);
            Some([first, second].into_iter().flatten().map(|t| {
                let key = engine.lookup_tex_id(&t.path, repeat && t.gradient_stops.is_none());
                let populated = key.and_then(|key| engine.tex_slots.get(key as usize)).is_some_and(Option::is_some);
                (t.path.as_str(), key, populated)
            }).collect::<Vec<_>>())
        }).collect();
        (sub.def.path.as_str(), sub.age, sub.emitted_total, sub.particles.len(), textures)
    }).collect();
    let ranges: Vec<_> = engine.batch_draws().flat_map(|(_, spans)| spans).filter(|span| span.instance == id)
        .map(|s| (s.subsystem, s.renderer, s.pose_tick, s.index_count)).collect();
    if let Some(trace) = engine.sim.emission_budget_trace()
        && !trace.capacity_incumbents.is_empty()
    {
        #[derive(Default, Debug)]
        struct Inventory {
            refreshed: usize,
            hard_missing: Vec<u64>,
            world_namespace: usize,
            projectile: usize,
            hidden: usize,
            with_live_particles: usize,
            deferred_prewarm: usize,
            explicit_pm_stops: usize,
            runtime_spent: Vec<(u64, u64)>,
        }
        let mut inventory = Inventory::default();
        for row in &trace.capacity_incumbents {
            inventory.refreshed += usize::from(row.refreshed);
            if row.hard_missing { inventory.hard_missing.push(row.id); }
            inventory.world_namespace += usize::from(crate::match_state::particles::is_world_particle_system_id(row.id));
            inventory.projectile += usize::from(row.projectile);
            inventory.hidden += usize::from(!row.visible);
            inventory.with_live_particles += usize::from(row.particles != 0);
            inventory.deferred_prewarm += usize::from(row.deferred_prewarm);
            let stop = row.id >> 60 == 0 && row.refreshed && row.stopped
                && frame.native_particles.iter().any(|p| p.id == row.id && p.resource == row.resource
                    && p.stop_tick.is_some_and(|stop| stop <= frame.tick));
            inventory.explicit_pm_stops += usize::from(stop);
            if stop && !row.projectile && row.visible && row.particles == 0
                && !row.pending_endcap && !row.deferred_prewarm
            {
                // A simulation candidate, not an authored disposability claim.
                inventory.runtime_spent.push((row.id, row.resource));
            }
        }
        eprintln!("[AREA_CAPACITY_INVENTORY] focus={focus} pass={pass} tick={} id={id} slots={} {inventory:?}",
            frame.tick, trace.capacity_incumbents.len());
    }
    eprintln!("[AREA_LIVE_TRACE] focus={focus} pass={pass} tick={} id={id} native_count={} input={input:?} cleared_by_cut={} slots_before_cut={slots_before_cut} after={} instance={:?} atlas_and_emission={subsystems:?} ranges={ranges:?} budget={:?}",
        frame.tick, frame.native_particles.len(), engine.cadence.cut, engine.sim.instances.len(),
        inst.map(|i| (i.resource, i.visible, i.stopped, i.destroy_on_missing)), engine.sim.emission_budget_trace());
}

// Relatch actual frames into the timeline; no edited input or manually cleared
// particle list. The original source includes unrelated graphs in both views.
fn recorded_area_relatch(app: &mut App, frames: &[Frame], focus: bool) {
    use crate::match_state::world_effects::WorldEffectKind as Kind;
    use std::collections::BTreeSet;

    let at = |tick| frames.iter().find(|f| f.tick == tick).expect("exact recorded tick");
    let phases = [
        (112196, 0x8707_d24d_71c9_0747, Kind::Warning, true),
        (112247, 0xe6e9_8cb8_41bc_e467, Kind::Explosion, true),
        (112247, 0x21cb_3352_d414_e798, Kind::Residue, false),
    ].map(|(start, resource, kind, released)| {
        let f = at(start);
        let mut active = f.native_particles.iter().filter(|p| p.start_tick == start && p.resource == resource);
        let p = active.next().expect("recorded area phase");
        assert!(active.next().is_none());
        assert_eq!((p.released, p.stop_tick), (released, None));
        assert_eq!(f.world_effects.iter().filter(|w| w.start_tick == start && w.kind == kind).count(), 1);
        (start, resource, kind, p.id)
    });
    let no_later_area = |tick, (start, _, kind, _)| {
        assert!(!at(tick).world_effects.iter().any(|w| w.start_tick == start && w.kind == kind));
    };
    no_later_area(112247, phases[0]);
    no_later_area(112248, phases[1]);
    let (birth, resource, kind, id) = phases[2];
    for (tick, stop) in [(112630, None), (112631, Some(112631))] {
        let f = at(tick);
        let p = f.native_particles.iter().find(|p| p.id == id).expect("same recorded residue and soft tail");
        assert_eq!((p.start_tick, p.resource, p.stop_tick, p.released), (birth, resource, stop, false));
        assert_eq!(f.world_effects.iter().filter(|w| w.start_tick == birth && w.kind == kind).count(), usize::from(stop.is_none()));
    }

    // At 64Hz each adjacent source tick can actually rebuild; absence cannot
    // be a later sample or a held Low-cadence texture.
    app.insert_resource(PerformanceSettings::new(None, TileCadence::Full));
    for onset in [112196, 112247] {
        let selected: Vec<_> = phases.iter().filter(|p| p.0 == onset).collect();
        for replay in 0..2 {
            let mut shown = BTreeSet::new();
            // Some authored children need time to first emit. Use the same
            // recorded onset and +5 frames on both traversals, then rewind.
            for tick in [onset - 1, onset, onset + 5] {
                let f = at(tick);
                let stamp = {
                    let mut director = app.world_mut().resource_mut::<Director>();
                    director.timeline.clock = f64::from(tick);
                    director.timeline.latch(f);
                    assert_eq!(director.timeline.last_tick, Some(tick));
                    director.timeline.particle_stamp()
                };
                let watch = (onset == phases[0].0).then_some(phases[0].3);
                let slots_before_cut = {
                    let mut engine = app.world_mut().resource_mut::<NativeParticleEngine>();
                    engine.sim.watch_emission_budget(watch);
                    engine.sim.instances.len()
                };
                app.update();
                let engine = app.world().resource::<NativeParticleEngine>();
                if let Some(id) = watch {
                    trace_recorded_area(engine, f, id, slots_before_cut, focus, replay);
                }
                assert_eq!(engine.cadence.rebuild_stamp, Some(stamp), "stale CPU mesh at t{tick}");
                for &&(_, resource, _, id) in &selected {
                    let inputs = f.native_particles.iter().filter(|p| p.id == id).count();
                    if tick <= onset { assert_eq!(inputs, usize::from(tick == onset)); }
                    let mut positive = false;
                    for span in engine.batch_draws().flat_map(|(_, spans)| spans).filter(|span| span.resource == resource) {
                        if span.instance != id {
                            assert!(f.native_particles.iter().any(|other| other.id == span.instance
                                && other.resource == resource && other.id != id), "unrecorded area producer");
                            continue;
                        }
                        assert!(tick >= onset, "pre-onset retained area: focus={focus} replay={replay} t{tick}");
                        assert_eq!((span.instance, span.pose_tick), (id, tick), "duplicate or stale area producer");
                        assert!(span.index_count > 0);
                        positive = true;
                    }
                    if positive { shown.insert(id); }
                }
            }
            assert_eq!(shown, selected.iter().map(|p| p.3).collect::<BTreeSet<_>>(), "missing recorded CPU phase after relatch focus={focus} pass={replay}");
            eprintln!("[AREA_RELATCH] focus={focus} onset={onset} pass={replay} owned_cpu_instances={shown:?}");
        }
    }
}

fn recorded_area_frames() -> &'static [Frame] {
    static FRAMES: std::sync::OnceLock<Vec<Frame>> = std::sync::OnceLock::new();
    FRAMES.get_or_init(|| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        // Both ignored controls share one immutable decode per process, but
        // only keep the exact inspected frames rather than pinning the replay.
        crate::ingest::replay_frames(&path).expect("decode recorded broadcast").into_iter()
            .filter(|f| matches!(f.tick, 112195 | 112196 | 112201 | 112246 | 112247 | 112248 | 112252
                | 112605 | 112630 | 112631 | 112656)).collect()
    })
}

fn recorded_area_samples(frames: &[Frame]) -> Vec<(&NativeParticleInstance, &'static str)> {
    let cases = [
        (
            "particles/abilities/ghost/ghost_blood_bomb_warning.vpcf",
            "particles/abilities/ghost/ghost_blood_bomb_warning_aoe.vpcf",
            [112196, 112605],
        ),
        (
            "particles/abilities/ghost/ghost_blood_bomb_explode.vpcf",
            "particles/abilities/ghost/ghost_blood_bomb_explode_core.vpcf",
            [112247, 112656],
        ),
        (
            "particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf",
            "particles/abilities/ghost/ghost_blood_bomb_spilled_blood_aoe.vpcf",
            [112247, 112656],
        ),
    ];
    let mut samples = Vec::new();
    for (phase, (graph, expected, ticks)) in cases.into_iter().enumerate() {
        let resource = resource_id(graph);
        for tick in ticks {
            let frame = frames.iter().find(|f| f.tick == tick).unwrap();
            let mut matching = frame
                .native_particles
                .iter()
                .filter(|p| p.resource == resource && p.start_tick == tick);
            let sample = matching.next().expect(graph);
            assert!(sample.visible && matching.next().is_none(), "{graph} t{tick}");
            assert!(
                frame
                    .native_particles
                    .iter()
                    .filter(|p| p.id == sample.id)
                    .count() == 1
            );
            if phase == 0 && tick == ticks[0] {
                for (cp, expected) in [(60, [0., 255., 0.]), (61, [1., 0., 0.])] {
                    assert!(
                        sample.points.iter().any(|p| p.index == cp && p.position == expected),
                        "recorded warning UV/color control point {cp}"
                    );
                }
            }
            samples.push((sample, expected));
        }
    }
    samples
}

fn warm_area_control(focus: bool, samples: &[(&NativeParticleInstance, &str)]) -> App {
    let mut app = mounted(focus, samples.iter().map(|(p, _)| p.resource));
    for &(instance, expected) in samples {
        probe(&mut app, instance.clone(), focus, expected);
    }
    app
}

#[test]
#[ignore = "requires bundled broadcast data and installed VPKs"]
fn recorded_area_phases_reach_shared_batches_without_duplicate_inputs() {
    let samples = recorded_area_samples(recorded_area_frames());
    for focus in [false, true] {
        drop(warm_area_control(focus, &samples));
    }
}

#[test]
#[ignore = "requires bundled broadcast data and installed VPKs; unfiltered CPU pressure"]
fn unfiltered_recorded_area_relatch_owns_rebuilt_geometry() {
    let frames = recorded_area_frames();
    let samples = recorded_area_samples(frames);
    for focus in [false, true] {
        // Keep the exact warm state from the initial failing unfiltered gate.
        let mut app = warm_area_control(focus, &samples);
        recorded_area_relatch(&mut app, frames, focus);
    }
}

#[test]
#[ignore = "requires installed VPKs and DM_PARTICLE_CABLES=1"]
fn mounted_cable_surfaces_in_grid_and_focus() {
    assert!(particle_cables_enabled());
    let paths = [
        "particles/abilities/lash/lash_ultimate_lock_on_cable.vpcf",
        "particles/abilities/lash/lash_ultimate_throw_target_cable.vpcf",
    ];
    for focus in [false, true] {
        let mut app = mounted(focus, paths.into_iter().map(resource_id));
        for (i, path) in paths.into_iter().enumerate() {
            let resource = resource_id(path);
            let id = 100 + i as u64;
            let tick = 100 + i as i32 * 25;
            for dt in [0, 5, 10, 15, 20] {
                let start = [dt as f32, 1., 25.];
                let end = [dt as f32 + 300., 1., 25.];
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.clock = f64::from(tick + dt);
                let mut points = vec![cp(0, start)];
                if dt != 10 {
                    points.push(cp(1, end));
                }
                timeline.native_particles = vec![NativeParticleInstance {
                    id,
                    resource,
                    points,
                    start_tick: tick,
                    released: false,
                    visible: dt != 20,
                    tint: None,
                    stop_tick: None,
                }];
                app.update();
                let engine = app.world().resource::<NativeParticleEngine>();
                let mut n = 0;
                for (mesh, spans) in engine.batch_draws() {
                    let slot = engine
                        .batches
                        .values()
                        .find(|s| s.mesh.id() == mesh)
                        .unwrap();
                    for span in spans {
                        assert_eq!(span.instance, id);
                        assert_eq!(span.pose_tick, tick + dt);
                        let sub = &engine.sim.instances[&id].subsystems[span.subsystem as usize];
                        if !matches!(
                            &sub.def.renderers[span.renderer as usize],
                            RendererDef::Ropes { cable: Some(_), .. }
                        ) {
                            continue;
                        }
                        let r = span.first_index as usize;
                        let geo = &slot.geo;
                        let indices = &geo.indices[r..r + span.index_count as usize];
                        assert!(slot.was_visible && indices.len().is_multiple_of(48));
                        let first = *indices.iter().min().unwrap() as usize;
                        let last = *indices.iter().max().unwrap() as usize;
                        let p = |i| Vec3::from_array(geo.positions[i]);
                        assert!(p(first).distance(world(start)) < 1e-4);
                        assert!(p(last).distance(world(end)) < 1e-4);
                        assert!((first..=last).all(|i| {
                            p(i).is_finite()
                                && geo.normals[i]
                                    .iter()
                                    .chain(&geo.tangents[i])
                                    .all(|x| x.is_finite())
                        }));
                        assert!(
                            (first..=last)
                                .any(|i| geo.colors[i][3] > 0. && geo.tangents[i][1] > 0.)
                        );
                        n += indices.len();
                    }
                }
                eprintln!("[CPU_CABLE] focus={focus} graph={path} dt={dt} indices={n}");
                if dt == 10 || dt == 20 {
                    assert_eq!(n, 0);
                } else if dt != 0 {
                    assert!(n > 0);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires installed VPKs and DM_PARTICLE_LIGHTS=1"]
fn mounted_light_sources_in_grid_and_focus() {
    assert!(particle_lights_enabled());
    let paths = [
        "particles/abilities/melee/melee_parry_light.vpcf",
        "particles/abilities/melee/melee_heavy_activate_light.vpcf",
        "particles/weapon_fx/haze/haze_muzzle_flash_light.vpcf",
    ];
    for focus in [false, true] {
        let mut app = mounted(focus, paths.into_iter().map(resource_id));
        for (i, path) in paths.into_iter().enumerate() {
            let start_tick = 100 + i as i32 * 100;
            let mut positive = 0;
            for dt in [0, 5, 10, 15, 20, 80] {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.clock = f64::from(start_tick + dt);
                timeline.native_particles = vec![NativeParticleInstance {
                    id: 77 + i as u64,
                    resource: resource_id(path),
                    points: vec![cp(0, [100., 50., 20.])],
                    start_tick,
                    released: false,
                    visible: dt != 15,
                    tint: None,
                    stop_tick: None,
                }];
                if dt == 80 {
                    timeline.native_particles.clear();
                }
                app.update();
                let engine = app.world().resource::<NativeParticleEngine>();
                let n = engine.lights.len();
                eprintln!("[CPU_LIGHT] focus={focus} graph={path} dt={dt} sources={n}");
                if dt == 15 || dt == 80 {
                    assert_eq!(n, 0);
                }
                positive += n;
            }
            assert!(positive > 0, "{path}");
        }
    }
}

mod soft_tail;
