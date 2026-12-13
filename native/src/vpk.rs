use crate::source2_resource::resource_id;
use anyhow::{Context, Result, anyhow};
use source2_model::{
    Resource as S2Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

static SHARED_PAK01: OnceLock<Option<Arc<VpkArchive>>> = OnceLock::new();
static SHARED_PAK01_PATHS: OnceLock<Arc<ResourcePaths>> = OnceLock::new();
static SHARED_CORE_PAK01: OnceLock<Option<Arc<VpkArchive>>> = OnceLock::new();

#[derive(Default)]
pub(crate) struct ResourcePaths {
    pub(crate) models: HashMap<u64, String>,
    pub(crate) particles: HashMap<u64, String>,
    pub(crate) ag2: HashMap<u64, String>,
}

#[derive(PartialEq, Eq)]
pub(crate) enum PathScope {
    All,
    Particles,
    Ag2,
}

impl ResourcePaths {
    /// Only the viewer's default archive is shared. Ingest can open it without
    /// indexing, and a caller-supplied archive never initializes the default.
    pub(crate) fn for_archive(vpk: &Arc<VpkArchive>, scope: PathScope) -> Arc<Self> {
        if let Some(Some(default)) = SHARED_PAK01.get()
            && Arc::ptr_eq(default, vpk)
        {
            return Arc::clone(SHARED_PAK01_PATHS.get_or_init(|| {
                #[cfg(test)]
                let start = std::time::Instant::now();
                let paths = Self::index(vpk.list_entries(), PathScope::All);
                #[cfg(test)]
                tests::record_shared_scan(start.elapsed());
                Arc::new(paths)
            }));
        }
        Arc::new(Self::index(vpk.list_entries(), scope))
    }

    fn index(entries: Vec<String>, scope: PathScope) -> Self {
        let mut paths = Self::default();
        for entry in entries {
            let Some((_, ext)) = entry.rsplit_once('.') else {
                continue;
            };
            // Filter before allocating a canonical string. Keep archive order
            // and the original per-family last-insert-wins resource ID rules.
            let by_id = if scope != PathScope::Ag2 && ext.eq_ignore_ascii_case("vmdl_c") {
                &mut paths.models
            } else if scope != PathScope::Ag2 && ext.eq_ignore_ascii_case("vpcf_c") {
                &mut paths.particles
            } else if scope != PathScope::Particles
                && (ext.eq_ignore_ascii_case("vnmgraph_c") || ext.eq_ignore_ascii_case("vnmclip_c"))
            {
                &mut paths.ag2
            } else {
                continue;
            };
            let canonical = normalize_canonical(&entry);
            by_id.insert(resource_id(&canonical), canonical);
        }
        paths
    }
}

/// Locate the Deadlock installation root directory (containing `game/citadel/...`).
pub(crate) fn find_deadlock_root() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("DEADLOCK_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("game/citadel/pak01_dir.vpk").is_file() {
            return Ok(p);
        }
    }
    if let Some(env_vpk) = std::env::var_os("DEADLOCK_VPK") {
        let p = PathBuf::from(env_vpk);
        if let Some(root) = p.parent().and_then(Path::parent).and_then(Path::parent)
            && root.join("game/citadel/pak01_dir.vpk").is_file()
        {
            return Ok(root.to_path_buf());
        }
    }
    #[cfg(windows)]
    if let Ok(root) = crate::ingest::find_deadlock()
        && root.join("game/citadel/pak01_dir.vpk").is_file()
    {
        return Ok(root);
    }
    anyhow::bail!(
        "Could not locate Deadlock installation (game/citadel/pak01_dir.vpk). \
         Install Deadlock via Steam or set DEADLOCK_DIR / DEADLOCK_VPK."
    )
}

pub(crate) fn pak01_path() -> Option<PathBuf> {
    if let Some(env_vpk) = std::env::var_os("DEADLOCK_VPK") {
        let p = PathBuf::from(env_vpk);
        if p.is_file() {
            return Some(p);
        }
    }
    let root = find_deadlock_root().ok()?;
    let pak = root.join("game/citadel/pak01_dir.vpk");
    pak.is_file().then_some(pak)
}

pub(crate) fn midtown_vpk_paths() -> Result<(PathBuf, PathBuf)> {
    let root = find_deadlock_root()?;
    let map_vpk = root.join("game/citadel/maps/dl_midtown.vpk");
    let pak_vpk = root.join("game/citadel/pak01_dir.vpk");
    anyhow::ensure!(map_vpk.is_file(), "Missing {}", map_vpk.display());
    anyhow::ensure!(pak_vpk.is_file(), "Missing {}", pak_vpk.display());
    Ok((map_vpk, pak_vpk))
}

/// Process-wide shared `pak01_dir.vpk` handle so map, AG2, and particles don't parse it thrice.
pub(crate) fn shared_pak01() -> Option<Arc<VpkArchive>> {
    SHARED_PAK01
        .get_or_init(|| {
            let path = pak01_path()?;
            VpkArchive::open(&path).ok().map(Arc::new)
        })
        .clone()
}

/// Process-wide shared `game/core/pak01_dir.vpk` handle for Valve shared particle textures
/// (e.g. `materials/particles/light_flare/light_glow_01.vtex`, `point_spotlight_cone.vtex`).
pub(crate) fn shared_core_pak01() -> Option<Arc<VpkArchive>> {
    SHARED_CORE_PAK01
        .get_or_init(|| {
            let root = find_deadlock_root().ok()?;
            let core_pak = root.join("game/core/pak01_dir.vpk");
            if !core_pak.is_file() {
                return None;
            }
            VpkArchive::open(&core_pak).ok().map(Arc::new)
        })
        .clone()
}

pub(crate) fn normalize_canonical(path: &str) -> String {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    lower.strip_suffix("_c").unwrap_or(&lower).to_owned()
}

pub(crate) fn compiled_path(path: &str) -> String {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    if lower.ends_with("_c") {
        lower
    } else {
        format!("{lower}_c")
    }
}

pub(crate) fn read_kv3(vpk: &VpkArchive, canonical_path: &str) -> Result<KvValue> {
    let compiled = compiled_path(canonical_path);
    let bytes = vpk
        .extract_entry(&compiled)
        .with_context(|| format!("Extracting {compiled} from VPK"))?;
    let res = S2Resource::parse(bytes)
        .with_context(|| format!("Parsing Source 2 resource {compiled}"))?;
    let data = res
        .block_bytes("DATA")
        .ok_or_else(|| anyhow!("Resource {compiled} missing DATA block"))?;
    kv3::parse(data).with_context(|| format!("Decoding KV3 DATA in {compiled}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        animation::ag2::archive::Ag2Archive, particles::archive::VpkParticleArchive,
        scene::vpk_model_cache::VpkModelCache,
    };
    use std::{
        collections::HashSet,
        sync::atomic::{AtomicUsize, Ordering},
        time::{Duration, Instant},
    };

    static SHARED_SCANS: AtomicUsize = AtomicUsize::new(0);
    static SHARED_TIME: OnceLock<Duration> = OnceLock::new();

    pub(super) fn record_shared_scan(elapsed: Duration) {
        SHARED_SCANS.fetch_add(1, Ordering::Relaxed);
        let _ = SHARED_TIME.set(elapsed);
    }

    #[test]
    fn resource_paths_filter_compiled_suffixes_and_keep_custom_scopes() {
        let entries = [
            r"MODELS\Hero.VMDL_C",
            "models/hero.vmdl_c",
            r"Particles\Ä.X.Vpcf_C",
            r"Anim\Main.VNMGRAPH_c",
            "anim/run.VnmClip_C",
            "ignored.vnmclip",
            "ignored.vpcf_c_c",
            "ignored.vmdl_c.bak",
            "ignored.vmat_c",
            "ignored",
        ];
        let index = |scope| ResourcePaths::index(Vec::from(entries.map(String::from)), scope);
        let all = index(PathScope::All);
        let expected = |paths: &[&str]| {
            paths
                .iter()
                .map(|&path| (resource_id(path), path.to_owned()))
                .collect::<HashMap<_, _>>()
        };
        assert_eq!(all.models, expected(&["models/hero.vmdl"]));
        assert_eq!(all.particles, expected(&["particles/Ä.x.vpcf"]));
        assert_eq!(
            all.ag2,
            expected(&["anim/main.vnmgraph", "anim/run.vnmclip"])
        );
        let particles = index(PathScope::Particles);
        assert_eq!(particles.models, all.models);
        assert_eq!(particles.particles, all.particles);
        assert!(particles.ag2.is_empty());
        let ag2 = index(PathScope::Ag2);
        assert_eq!(ag2.ag2, all.ag2);
        assert!(ag2.particles.is_empty() && ag2.models.is_empty());
    }

    // Sum live UTF-8 payloads once per actual allocation, not once per owner.
    // This excludes hash buckets, String headers, allocator overhead and slack.
    fn retained_path_bytes(maps: &[&HashMap<u64, String>]) -> usize {
        let mut allocations = HashSet::new();
        maps.iter()
            .flat_map(|map| map.values())
            .filter(|s| allocations.insert(s.as_ptr()))
            .map(String::len)
            .sum()
    }

    #[test]
    fn resource_paths_match_legacy_scans_and_share_worker_on_mounted_pak() {
        let Some(vpk) = shared_pak01() else {
            assert!(VpkParticleArchive::open_default().is_none());
            assert!(Ag2Archive::open_default().is_none());
            assert!(VpkModelCache::default().resource_paths().models.is_empty());
            return;
        };
        let particles = VpkParticleArchive::open_default().unwrap();
        let mut worker = particles.clone_for_worker();
        let scene = VpkModelCache::default();
        let ag2 = Ag2Archive::open_default().unwrap();
        let paths = particles.resource_paths();
        assert!(Arc::ptr_eq(paths, worker.resource_paths()));
        assert!(Arc::ptr_eq(paths, scene.resource_paths()));
        assert!(Arc::ptr_eq(paths, ag2.resource_paths()));
        let shared_scans = SHARED_SCANS.load(Ordering::Relaxed);
        assert_eq!(shared_scans, 1);
        let shared_time = SHARED_TIME.get().unwrap();

        // Independent legacy controls. Each owned directory listing is consumed
        // and dropped before the next, just as in the original constructors.
        let mut legacy_scans = 0;
        let mut list = || {
            legacy_scans += 1;
            vpk.list_entries()
        };
        let start = Instant::now();
        let mut old_particles = HashMap::new();
        let mut old_particle_models = HashMap::new();
        for entry in list() {
            let lower = entry.replace('\\', "/").to_ascii_lowercase();
            if let Some(path) = lower.strip_suffix("_c") {
                if path.ends_with(".vpcf") {
                    old_particles.insert(resource_id(path), path.to_owned());
                } else if path.ends_with(".vmdl") {
                    old_particle_models.insert(resource_id(path), path.to_owned());
                }
            }
        }
        let mut old_scene_models = HashMap::new();
        for entry in list() {
            let lower = entry.replace('\\', "/").to_ascii_lowercase();
            if let Some(stem) = lower.strip_suffix(".vmdl_c") {
                let path = format!("{stem}.vmdl");
                old_scene_models.insert(resource_id(&path), path);
            }
        }
        let mut old_ag2 = HashMap::new();
        for entry in list() {
            let lower = entry.replace('\\', "/").to_ascii_lowercase();
            if let Some(path) = lower
                .strip_suffix("_c")
                .filter(|p| p.ends_with(".vnmgraph") || p.ends_with(".vnmclip"))
            {
                old_ag2.insert(resource_id(path), path.to_owned());
            }
        }
        let legacy_time = start.elapsed();
        assert_eq!(legacy_scans, 3);
        assert!(paths.particles == old_particles);
        assert!(paths.models == old_particle_models);
        assert!(paths.models == old_scene_models);
        assert!(paths.ag2 == old_ag2);

        let old_worker_particles = old_particles.clone();
        let old_worker_models = old_particle_models.clone();
        let before = retained_path_bytes(&[
            &old_particles,
            &old_particle_models,
            &old_scene_models,
            &old_ag2,
            &old_worker_particles,
            &old_worker_models,
        ]);
        let after = retained_path_bytes(&[
            &paths.particles,
            &paths.models,
            &scene.resource_paths().models,
            &ag2.resource_paths().ag2,
            &worker.resource_paths().particles,
            &worker.resource_paths().models,
        ]);
        eprintln!(
            "pak01 index: particles={} models={} ag2={} legacy_scans={legacy_scans} \
             shared_scans={shared_scans} legacy_index={legacy_time:?} shared_index={shared_time:?} \
             retained_path_bytes_with_worker={before}->{after}",
            paths.particles.len(),
            paths.models.len(),
            paths.ag2.len(),
        );
        assert_eq!(
            before - after,
            retained_path_bytes(&[&old_worker_particles, &old_worker_models, &old_scene_models])
        );
        if let Some(&id) = paths.particles.keys().next() {
            worker.insert_compiled_system(id, None);
            assert!(worker.has_cached_system_id(id));
            assert!(!particles.has_cached_system_id(id));
        }
        if let Some(core) = shared_core_pak01() {
            let custom = Ag2Archive::from_vpk(core);
            assert!(!Arc::ptr_eq(paths, custom.resource_paths()));
            assert!(custom.resource_paths().models.is_empty());
            assert!(custom.resource_paths().particles.is_empty());
        }
    }
}
