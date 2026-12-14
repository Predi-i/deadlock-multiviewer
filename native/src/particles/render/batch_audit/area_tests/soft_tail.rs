//! A+002: ordinary native soft-stop progression in isolated production CPU batches.
//! The archived particle row is copied verbatim before, at and after Destroy;
//! unrelated simulated inputs are deliberately omitted, not called "unfiltered".
use super::*;

const BIRTH: i32 = 112247;
const STOP: i32 = 112631;
const HORIZON: i32 = STOP + 96;
const GRAPH: &str = "particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf";

fn present(app: &mut App, recorded: &Frame, instance: u64) {
    let mut isolated = recorded.clone();
    isolated.native_particles.retain(|p| p.id == instance);
    isolated.projectiles.clear();
    isolated.pickups.clear();
    {
        let mut director = app.world_mut().resource_mut::<Director>();
        director.timeline.clock = f64::from(recorded.tick);
        director.timeline.latch(&isolated);
    }
    app.update();
    let engine = app.world().resource::<NativeParticleEngine>();
    assert!(
        engine.batch_matches(&app.world().resource::<Director>().timeline),
        "test did not see the correct rebuilt stamp at t{}",
        recorded.tick
    );
}

fn sampled<'a>(
    frame: &'a Frame,
    instance: u64,
    resource: u64,
    stopped: bool,
) -> Option<&'a NativeParticleInstance> {
    let mut selected = frame.native_particles.iter().filter(|p| p.id == instance);
    let sample = selected.next()?;
    assert!(
        selected.next().is_none()
            && (sample.resource, sample.start_tick, sample.released) == (resource, BIRTH, false),
        "expected the same ordinary recorded lifetime at t{}",
        frame.tick
    );
    assert_eq!(sample.stop_tick, stopped.then_some(STOP));
    Some(sample)
}

fn ages(app: &App, instance: u64) -> BTreeMap<(usize, u32), f32> {
    let mut result = BTreeMap::new();
    if let Some(inst) = app
        .world()
        .resource::<NativeParticleEngine>()
        .sim
        .instances
        .get(&instance)
    {
        for (subsystem, sub) in inst.subsystems.iter().enumerate() {
            for p in &sub.particles {
                assert!(p.age.is_finite() && p.age >= 0.0 && p.lifetime.is_finite());
                assert!(result.insert((subsystem, p.seq_index), p.age).is_none());
            }
        }
    }
    result
}

fn owned_indices(app: &App, instance: u64, resource: u64, tick: i32) -> u32 {
    app.world()
        .resource::<NativeParticleEngine>()
        .batch_draws()
        .flat_map(|(_, spans)| spans)
        .filter(|span| span.instance == instance)
        .map(|span| {
            assert_eq!((span.resource, span.pose_tick), (resource, tick));
            span.index_count
        })
        .sum()
}

fn require_sim_soft_stop(app: &App, instance: u64) {
    let engine = app.world().resource::<NativeParticleEngine>();
    if let Some(inst) = engine.sim.instances.get(&instance) {
        assert!(inst.stopped && !inst.destroy_on_missing);
    }
}

#[test]
#[ignore = "mounted VPK and exact bundled broadcast.bin; isolated recorded soft tail, never a viewer"]
fn recorded_soft_destroy_tail_ages_only_when_replay_advances() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    assert_eq!(
        path.metadata().expect("bounded bundled fixture").len(),
        6_389_803
    );
    let mut ticks = vec![STOP - 1, STOP, STOP + 1];
    ticks.extend((STOP + 8..=HORIZON).step_by(8));
    let mut frames = BTreeMap::new();
    for frame in crate::ingest::replay_frames(&path)
        .expect("decode unchanged bundled broadcast")
        .into_iter()
        .filter(|f| ticks.binary_search(&f.tick).is_ok())
    {
        let tick = frame.tick;
        assert!(
            frames.insert(tick, frame).is_none(),
            "duplicated exact t{tick}"
        );
    }
    let at = |tick| {
        frames
            .get(&tick)
            .unwrap_or_else(|| panic!("missing recorded t{tick}"))
    };
    let resource = resource_id(GRAPH);
    let mut candidates = at(STOP - 1)
        .native_particles
        .iter()
        .filter(|p| p.resource == resource && p.start_tick == BIRTH);
    let initial = candidates
        .next()
        .expect("recorded residue before ordinary soft stop");
    let instance = initial.id;
    assert!(initial.visible && candidates.next().is_none());
    assert!(!crate::match_state::particles::is_world_particle_system_id(
        instance
    ));
    sampled(at(STOP - 1), instance, resource, false).unwrap();
    sampled(at(STOP), instance, resource, true).expect("authoritative soft Destroy, not Release");

    for focus in [false, true] {
        let mut app = mounted(focus, std::iter::once(resource));
        // At exact 64Hz the one-tick control is not hidden by Low cadence;
        // continuous Low scheduling is covered separately in Grid tests.
        app.insert_resource(PerformanceSettings::new(None, TileCadence::Full));
        present(&mut app, at(STOP - 1), instance);
        let before = ages(&app, instance);
        assert!(!before.is_empty() && owned_indices(&app, instance, resource, STOP - 1) > 0);

        present(&mut app, at(STOP), instance);
        require_sim_soft_stop(&app, instance);
        let paused = ages(&app, instance);
        assert!(
            paused.keys().any(|key| before.contains_key(key)),
            "stop lost every pre-existing particle"
        );
        // Relatch the identical archived stop row at the exact same clock;
        // rebuild current ownership without advancing any live particle age.
        present(&mut app, at(STOP), instance);
        assert_eq!(ages(&app, instance), paused);
        require_sim_soft_stop(&app, instance);

        sampled(at(STOP + 1), instance, resource, true)
            .expect("stopped source survives the first positive tick");
        present(&mut app, at(STOP + 1), instance);
        require_sim_soft_stop(&app, instance);
        let next = ages(&app, instance);
        let continued = next
            .iter()
            .filter(|(key, age)| {
                paused
                    .get(*key)
                    .is_some_and(|previous| (**age - *previous - 1.0 / 64.0).abs() < 1e-5)
            })
            .count();
        assert!(
            continued > 0 && owned_indices(&app, instance, resource, STOP + 1) > 0,
            "no progressing owned tail after recorded soft Destroy focus={focus}"
        );

        // Bounded positive steps allow authored endcaps and prove disappearance;
        // do not assert instantaneous stop or suppress legitimate new endcap births.
        let mut first_wire_absent = None;
        let mut first_particle_empty = None;
        for &tick in &ticks[3..] {
            let frame = at(tick);
            if sampled(frame, instance, resource, true).is_none() {
                first_wire_absent.get_or_insert(tick);
            } else {
                assert!(
                    first_wire_absent.is_none(),
                    "retired lifetime reappeared at {tick}"
                );
            }
            present(&mut app, frame, instance);
            require_sim_soft_stop(&app, instance);
            if ages(&app, instance).is_empty() {
                first_particle_empty.get_or_insert(tick);
            }
        }
        let engine = app.world().resource::<NativeParticleEngine>();
        assert!(
            first_wire_absent.is_some() && first_particle_empty.is_some(),
            "bounded tail did not expire"
        );
        assert!(
            !engine.sim.instances.contains_key(&instance)
                && owned_indices(&app, instance, resource, HORIZON) == 0,
            "stale CPU instance or batch after soft tail"
        );
        eprintln!(
            "[RECORDED_SOFT_TAIL] focus={focus} lifetime={instance} resource={resource:016x} stop={STOP} continued={continued} paused_ages_equal=1 sampled_wire_absent={first_wire_absent:?} sampled_particles_empty={first_particle_empty:?} final={HORIZON} scope=isolated_cpu"
        );
    }
}
