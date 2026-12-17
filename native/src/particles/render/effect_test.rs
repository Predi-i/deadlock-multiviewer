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
                mesh.indices().map(Indices::len).hash(&mut h);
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
    let idle = warm.legacy(&[]);
    let mut expected = warm.inventory();
    let mut materially_missing = 0;
    println!("empty launch: idle={idle:?} assets={}", expected.len());
    for (name, start, end) in [
        ("DM_MIX_KNOWN_REPLAY", 19361, 24481),
        ("DM_MIX_SECOND_REPLAY", 769, 5888),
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
        let mut ids = timeline.all_replay_particles().collect::<Vec<_>>();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        drop(timeline);
        assert!(ids.len() > 4);
        let isolated = {
            let mut fresh = Fixture::default();
            let elapsed = fresh.legacy(&ids);
            assert_eq!(fresh.missing_systems(&ids), 0);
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
            let elapsed = warm.legacy(&ids);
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
            materially_missing += missing + changed + absent;
        }
    }
    assert_eq!(
        materially_missing, 0,
        "preparation misses after empty launch"
    );
    Ok(())
}
