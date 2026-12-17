//! Presentation microbenchmark. Count backing stores from the actual cloned
//! values, not from OS page faults or estimates of the system allocator.
use crate::{
    dlns::{Options, selection::Span},
    ingest::DemoReadControl,
    match_state::{Frame, Timeline},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default, Debug)]
struct Stores {
    count: usize,
    bytes: usize,
    payload: usize,
}

impl Stores {
    fn record<T>(&mut self, data: &Vec<T>) {
        self.items::<T>(data.len(), data.capacity());
    }

    fn items<T>(&mut self, len: usize, capacity: usize) {
        self.bytes += capacity * size_of::<T>();
        self.payload += len * size_of::<T>();
        self.count += usize::from(capacity > 0 && size_of::<T>() > 0);
    }

    fn add(&mut self, frame: &Frame) {
        self.record(&frame.players);
        self.record(&frame.effects);
        self.record(&frame.objectives);
        self.record(&frame.projectiles);
        self.record(&frame.world_props);
        self.record(&frame.links);
        self.record(&frame.native_particles);
        self.record(&frame.world_effects);
        self.record(&frame.pickups);
        self.record(&frame.urns);
        self.record(&frame.rifts);
        for actor in &frame.players {
            self.items::<u8>(actor.name.len(), actor.name.capacity());
            if let Some(pose) = &actor.pose_recipe {
                self.items::<u8>(pose.dynamic.len(), pose.dynamic.len());
            }
        }
        for effect in &frame.native_particles {
            self.record(&effect.points);
        }
    }
}

fn one_lap(frames: Vec<Frame>, copy: bool) -> (u64, Vec<u64>, Vec<Frame>) {
    let mut scene = Timeline::new(frames);
    let mut observed = DefaultHasher::new();
    let mut times = Vec::with_capacity(scene.replay.len());
    for index in 0..scene.replay.len() {
        let start = Instant::now();
        if copy {
            let item = std::hint::black_box(scene.replay[index].clone());
            scene.latch(&item);
        } else {
            // Measure the exact production borrow, including move out and restore.
            scene.latch_from_replay(index);
        }
        times.push(start.elapsed().as_nanos() as u64);
        assert_eq!(scene.last_tick, Some(scene.replay[index].tick));
        scene.last_tick.hash(&mut observed);
        scene.pending_effects.len().hash(&mut observed);
        scene
            .match_time_sample
            .map(|(t, s)| (t, s.to_bits()))
            .hash(&mut observed);
        for p in scene.shown.iter().flatten() {
            (p.slot, p.team, p.hero, p.hp, p.position.map(f32::to_bits)).hash(&mut observed);
        }
        scene.native_particles.len().hash(&mut observed);
        for particle in &scene.native_particles {
            (particle.id, particle.resource, particle.points.len()).hash(&mut observed);
        }
        scene.projectiles.len().hash(&mut observed);
        scene.objectives.len().hash(&mut observed);
        scene.drain_effects().count().hash(&mut observed);
        scene.drain_combat_events().count().hash(&mut observed);
    }
    (observed.finish(), times, scene.replay)
}

fn report(which: &str, values: &mut [u64]) {
    values.sort_unstable();
    let n = values.len();
    let us = |i: usize| values[i] as f64 / 1000.;
    let ms = values.iter().sum::<u64>() as f64 / 1e6;
    println!(
        "{which} ticks={n}, total={ms:.2}ms median={:.3}us p95={:.3}us p99={:.3}us max={:.3}us",
        us(n / 2),
        us(n * 95 / 100),
        us(n * 99 / 100),
        us(n - 1)
    );
}

#[test]
#[ignore = "CPU only: two caller-supplied DEMs; use --test-threads=1"]
fn compare_latch_on_the_same_recording() -> anyhow::Result<()> {
    for (name, start, end) in [
        ("DM_MIX_KNOWN_REPLAY", 19361, 24481),
        ("DM_MIX_UNPROFILED_REPLAY", 769, 5888),
    ] {
        let path = PathBuf::from(std::env::var_os(name).expect("provide the local demo"));
        let (frames, _) = Options::load_local(
            &path,
            Span { start, end },
            Some(1),
            DemoReadControl::new(Duration::from_secs(100)),
        )?;
        let mut original = Stores::default();
        let mut transient = Stores::default();
        let mut jumps = Vec::new();
        for frame in &frames {
            let clone = frame.clone();
            let before = transient.bytes;
            original.add(frame);
            transient.add(&clone);
            jumps.push(transient.bytes - before);
        }
        assert_eq!(original.payload, transient.payload);
        assert!(transient.count >= frames.len());
        jumps.sort_unstable();
        println!(
            "{name} source={original:?} discarded_clone={transient:?} p95_capacity={}B max_capacity={}B",
            jumps[jumps.len() * 95 / 100],
            jumps[jumps.len() - 1]
        );
        let mut times = [Vec::new(), Vec::new()];
        let mut expected = None;
        let mut frames = frames;
        let owner = frames.as_ptr();
        for copy in [true, false, false, true] {
            let (digest, samples, retained) = one_lap(frames, copy);
            assert_eq!(retained.as_ptr(), owner, "replay backing store changed");
            frames = retained;
            assert_eq!(digest, *expected.get_or_insert(digest));
            times[usize::from(copy)].extend(samples);
        }
        report("with clone", &mut times[1]);
        report("borrowed", &mut times[0]);
    }
    Ok(())
}
