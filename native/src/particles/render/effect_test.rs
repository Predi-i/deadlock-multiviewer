//! Direct CPU parity checks, not render readiness or game output.
use super::*;
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Fixture {
    engine: NativeParticleEngine,
    meshes: Assets<Mesh>,
    images: Assets<Image>,
}

type AssetMap = BTreeMap<(char, String), u64>;

impl Fixture {
    fn inventory(&self) -> AssetMap {
        let engine = &self.engine;
        let mut map = BTreeMap::new();
        let pixels = |handle: &Handle<Image>| {
            let image = self.images.get(handle).expect("decoded image");
            let mut h = DefaultHasher::new();
            image.width().hash(&mut h);
            image.height().hash(&mut h);
            image.data.hash(&mut h);
            h.finish()
        };
        for (kind, table) in [
            ('c', &engine.tex_index_clamp),
            ('r', &engine.tex_index_repeat),
        ] {
            for (key, &idx) in table {
                let mut h = DefaultHasher::new();
                if let Some(slot) = &engine.tex_slots[idx as usize] {
                    pixels(&slot.handle).hash(&mut h);
                    slot.sequences.len().hash(&mut h);
                    slot.hard_u_edges.hash(&mut h);
                    slot.opaque_alpha.hash(&mut h);
                }
                map.insert((kind, key.clone()), h.finish());
            }
        }
        for (path, parts) in &engine.model_meshes {
            let mut h = DefaultHasher::new();
            for part in parts.iter().flatten() {
                let mesh = self.meshes.get(&part.mesh).expect("decoded mesh");
                mesh.count_vertices().hash(&mut h);
                let indices = mesh.indices().expect("indexed effect model");
                indices.len().hash(&mut h);
                for index in indices.iter() {
                    index.hash(&mut h);
                }
                for attribute in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_UV_0,
                ] {
                    match mesh.attribute(attribute).expect("effect vertex stream") {
                        VertexAttributeValues::Float32x3(data) => {
                            for vertex in data {
                                vertex.map(f32::to_bits).hash(&mut h);
                            }
                        }
                        VertexAttributeValues::Float32x2(data) => {
                            for uv in data {
                                uv.map(f32::to_bits).hash(&mut h);
                            }
                        }
                        _ => panic!("unexpected effect mesh format"),
                    }
                }
                part.base_tex.as_ref().map(pixels).hash(&mut h);
                part.is_blend.hash(&mut h);
                part.is_mask.map(f32::to_bits).hash(&mut h);
                part.base_color_factor.map(f32::to_bits).hash(&mut h);
            }
            map.insert(('m', path.clone()), h.finish());
        }
        for (path, mat) in &engine.override_mats {
            let mut h = DefaultHasher::new();
            mat.tex.as_ref().map(pixels).hash(&mut h);
            mat.color
                .map(|c| c.to_array().map(f32::to_bits))
                .hash(&mut h);
            mat.additive.hash(&mut h);
            mat.translucent.hash(&mut h);
            mat.double_sided.hash(&mut h);
            mat.alpha_test.map(f32::to_bits).hash(&mut h);
            map.insert(('o', path.clone()), h.finish());
        }
        map
    }

    fn legacy(&mut self, data: &[u64]) -> Duration {
        let now = Instant::now();
        self.engine
            .prewarm_replay(data.iter().copied(), &mut self.meshes, &mut self.images);
        now.elapsed()
    }

    fn direct_models(
        &mut self,
        ids: &[u64],
        first_ticks: &BTreeMap<u64, i32>,
    ) -> (usize, usize, Duration) {
        let start = Instant::now();
        let mut budget = usize::MAX;
        let mut missing = 0;
        let mut known = 0;
        for &id in ids {
            let Some(name) = self.engine.archive.as_ref().unwrap().model_path_for_id(id) else {
                continue;
            };
            known += 1;
            if !self.engine.model_meshes.contains_key(name) {
                let name = name.to_owned();
                missing += 1;
                let cold = Instant::now();
                let ok = self.engine.ensure_model_meshes(
                    &name,
                    &mut self.meshes,
                    &mut self.images,
                    &mut budget,
                );
                println!(
                    "direct first_tick={} id={id} cold_us={} ready={ok}",
                    first_ticks[&id],
                    cold.elapsed().as_micros()
                );
            }
        }
        (known, missing, start.elapsed())
    }

    fn prepare(&mut self, data: &[u64], models: &[u64]) -> (Duration, [usize; 4]) {
        let mut job = replay_warmup::ReplayWarmup::default();
        let start = Instant::now();
        let mut samples = Vec::new();
        loop {
            let frame = Instant::now();
            self.engine
                .drain_async_responses(&mut self.meshes, &mut self.images);
            let ready = job.prepare(
                &mut self.engine,
                data.iter().copied(),
                models.iter().copied(),
                &mut self.meshes,
                &mut self.images,
            );
            samples.push(frame.elapsed());
            if ready {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(120), "stuck loading");
            std::thread::sleep(Duration::from_millis(1));
        }
        let elapsed = start.elapsed();
        let mut uploaded_images = Vec::new();
        let mut uploaded_meshes = Vec::new();
        job.append_model_uploads(&self.engine, &mut uploaded_images, &mut uploaded_meshes);
        for id in uploaded_images {
            assert!(self.images.get(id).is_some());
        }
        for mesh in &uploaded_meshes {
            assert!(self.meshes.get(mesh).is_some());
        }
        for &id in models {
            let Some(name) = self.engine.archive.as_ref().unwrap().model_path_for_id(id) else {
                continue;
            };
            for mesh_id in self.engine.cached_model_mesh_ids(name) {
                assert!(uploaded_meshes.iter().any(|m| m.id() == mesh_id));
            }
        }
        assert!(
            !job.used_fallback(),
            "unexpected fallback to synchronous decoding"
        );
        assert_eq!(self.engine.pending_systems.len(), 0);
        assert_eq!(self.engine.pending_textures.len(), 0);
        assert_eq!(self.engine.pending_models.len(), 0);
        assert_eq!(self.engine.pending_overrides.len(), 0);
        assert_eq!(self.engine.deferred_overrides.len(), 0);
        samples.sort_unstable();
        println!(
            "worker-poll calls={} main_sum={:?} p95={:?} p99={:?} max={:?}",
            samples.len(),
            samples.iter().sum::<Duration>(),
            samples[samples.len() * 95 / 100],
            samples[samples.len() * 99 / 100],
            samples.last().unwrap()
        );
        println!(
            "worker staged requests (systems/textures/models/overrides) {:?}",
            job.requests()
        );
        let archive = self.engine.archive.as_ref().unwrap();
        let missing: Vec<_> = data
            .iter()
            .copied()
            .filter(|id| archive.path_for_id(*id).is_some() && !archive.has_cached_system_id(*id))
            .collect();
        assert!(missing.is_empty(), "roots not requested: {:?}", missing);
        let unknown = data
            .iter()
            .filter(|&&id| archive.path_for_id(id).is_none())
            .count();
        let failed = data
            .iter()
            .filter(|&&id| {
                archive.path_for_id(id).is_some() && archive.cached_system_by_id(id).is_none()
            })
            .count();
        let failed_textures = self
            .engine
            .tex_slots
            .iter()
            .filter(|slot| slot.is_none())
            .count();
        let failed_models = self
            .engine
            .model_meshes
            .values()
            .filter(|slot| slot.is_none())
            .count();
        println!(
            "requested roots={} unknown={unknown} failed={failed} cumulative failed textures={failed_textures} models={failed_models}",
            data.len()
        );
        (elapsed, job.requests())
    }

    fn missing_systems(&self, ids: &[u64]) -> usize {
        let archive = self
            .engine
            .archive
            .as_ref()
            .expect("installed particle archive");
        ids.iter()
            .filter(|&&id| !archive.has_cached_system_id(id))
            .count()
    }
}

#[test]
#[ignore = "read-only test: caller provides two DEMs and installed particle archive"]
fn real_rehearsal_effects_match_independent_prewarm() -> anyhow::Result<()> {
    use crate::{
        dlns::{Options, selection::Span},
        ingest::DemoReadControl,
    };
    use std::path::PathBuf;
    let mut warm = Fixture::default();
    let (idle, _) = warm.prepare(&[], &[]);
    let unknown = {
        let archive = warm.engine.archive.as_ref().unwrap();
        (0..4096u64)
            .find(|&id| archive.path_for_id(id).is_none())
            .expect("unmapped system")
    };
    let (_, jobs) = warm.prepare(&[unknown], &[]);
    assert_eq!(jobs, [0; 4], "unmapped resource enqueued");
    let unreachable = warm.engine.replay_dependencies(&[unknown]);
    assert_eq!(
        (unreachable.unknown_systems, unreachable.failed_systems),
        (1, 0)
    );
    let mut expected = warm.inventory();
    let mut materially_missing = 0;
    println!("empty launch: idle={idle:?} assets={}", expected.len());
    for (name, start, end) in [
        ("DM_MIX_KNOWN_REPLAY", 19361, 24481),
        ("DM_MIX_UNPROFILED_REPLAY", 769, 5888),
        ("DM_MIX_SECOND_REPLAY", 19969, 25088),
    ] {
        let path = PathBuf::from(std::env::var_os(name).expect("provide the local demo"));
        let parse = Instant::now();
        let (frames, _) = Options::load_local(
            &path,
            Span { start, end },
            Some(1),
            DemoReadControl::new(Duration::from_secs(100)),
        )?;
        let parse = parse.elapsed();
        let timeline = Timeline::new(frames);
        let scan = Instant::now();
        let ordered = replay_warmup::roots(timeline.all_replay_particles());
        let mut known = HashSet::new();
        let model_ids = timeline
            .rehearsal_frames()
            .iter()
            .flat_map(|frame| frame.projectiles.iter().filter_map(|p| p.appearance.model))
            .filter(|&id| known.insert(id))
            .collect::<Vec<_>>();
        let scan = scan.elapsed();
        println!("{name} ordered_roots={} scan={scan:?}", ordered.len());
        let mut first_ticks = BTreeMap::new();
        for f in timeline.rehearsal_frames() {
            for id in f.projectiles.iter().filter_map(|p| p.appearance.model) {
                first_ticks.entry(id).or_insert(f.tick);
            }
        }
        let mut ids = timeline.all_replay_particles().collect::<Vec<_>>();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        let mut models = timeline
            .rehearsal_frames()
            .iter()
            .flat_map(|frame| frame.projectiles.iter().filter_map(|p| p.appearance.model))
            .collect::<Vec<_>>();
        models.sort_unstable();
        models.dedup();
        let mut first_use_models = model_ids.clone();
        first_use_models.sort_unstable();
        assert_eq!(first_use_models, models);
        let mut first_use_ids = ordered.clone();
        first_use_ids.sort_unstable();
        let mut reference_ids = replay_warmup::roots(ids.iter().copied());
        reference_ids.sort_unstable();
        assert_eq!(first_use_ids, reference_ids);
        // Matching a saved stamp is insufficient: a later choice starts a new epoch.
        let mut cadence = ParticleCadence::default();
        let mut timeline = timeline;
        timeline.advance(0., false);
        assert!(timeline.last_tick.is_some());
        assert!(cadence.begin_rebuild(&timeline, 1. / 64., false).is_some());
        let first = timeline.particle_stamp();
        assert_eq!(cadence.rebuild_stamp, Some(first));
        timeline.advance(0.25, false);
        assert_eq!(timeline.particle_stamp(), first);
        assert!(cadence.begin_rebuild(&timeline, 1. / 64., false).is_none());
        assert_ne!(
            Timeline::new(Vec::new()).particle_stamp().epoch,
            first.epoch
        );
        drop(timeline);
        assert!(ids.len() > 4);
        let isolated = {
            let mut fresh = Fixture::default();
            let elapsed = fresh.legacy(&ordered);
            assert_eq!(fresh.missing_systems(&ids), 0);
            let (known, missing, elapsed_direct) = fresh.direct_models(&model_ids, &first_ticks);
            println!(
                "{name} direct_known={known}/{} direct_cold={missing} direct_load={elapsed_direct:?}",
                models.len()
            );
            let keys = fresh.engine.model_meshes.len();
            println!("{name} cold_model_lookups={keys}");
            let fresh_inventory = fresh.inventory();
            println!(
                "{name} parse={parse:?} refs={count} unique={} isolated={elapsed:?} keys={}",
                ids.len(),
                fresh_inventory.len()
            );
            fresh_inventory
        };
        expected.extend(isolated);
        for repeat in 0..2 {
            let before = warm.missing_systems(&ids);
            let (elapsed, requests) = warm.prepare(&ordered, &model_ids);
            if repeat == 1 {
                assert_eq!(requests, [0; 4], "redecoding warm data");
            }
            if before != 0 {
                assert!(requests[0] > 0, "cold clip skipped");
            }
            let missing = warm.missing_systems(&ids);
            let loaded = warm.inventory();
            let absent = expected.keys().filter(|k| !loaded.contains_key(*k)).count();
            let changed = expected
                .iter()
                .filter(|(k, v)| loaded.get(*k).is_some_and(|x| x != *v))
                .count();
            println!(
                "{name} pass={repeat} prewarm={elapsed:?} missing_roots={before}->{missing} missing_keys={absent} mismatches={changed} loaded={}",
                loaded.len()
            );
            let extra = loaded.keys().filter(|k| !expected.contains_key(*k)).count();
            materially_missing += missing + changed + absent + extra;
        }
    }
    replay_warmup::check_stalled_recovery(&mut warm.engine, &mut warm.meshes, &mut warm.images);
    replay_warmup::check_source_handoff(&mut warm.engine, &mut warm.meshes, &mut warm.images);
    assert_eq!(warm.inventory(), expected);
    assert_eq!(
        materially_missing, 0,
        "preparation misses after empty launch"
    );
    Ok(())
}
