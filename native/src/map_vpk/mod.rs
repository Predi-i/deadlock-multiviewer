pub(crate) mod materials;
pub(crate) mod physics;
pub(crate) mod vis;
pub(crate) mod world;
pub(crate) mod ziplines;

#[cfg(test)]
mod volume_audit;

use crate::{
    preview_clusters_format::{PreviewClustersArchive, PreviewClustersRaw},
    voxel_vis::VoxelVisibility,
};
use anyhow::{Context, Result};
use bevy::prelude::Vec3;
use materials::{LightmapData, SkyboxData, TextureArrayData};
use serde::{Deserialize, Serialize};
use source2_model::vpk_extract::VpkArchive;
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};
use ziplines::ZiplineRoute;

const CACHE_VERSION: u32 = 14;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct MapCacheFingerprint {
    version: u32,
    map_vpk_len: u64,
    map_vpk_mtime_ns: u128,
    pak_vpk_len: u64,
    pak_vpk_mtime_ns: u128,
    core_vpk_stamp: Option<(u64, u128)>,
    albedo_page_count: usize,
}

pub(crate) struct LoadedMapCache {
    pub(crate) clusters: PreviewClustersRaw,
    pub(crate) vis: VoxelVisibility,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) lightmap: LightmapData,
    pub(crate) skybox: Option<SkyboxData>,
    pub(crate) collision_tris: Vec<[Vec3; 3]>,
    pub(crate) ziplines: Vec<ZiplineRoute>,
}

pub(crate) fn midtown_vpk_paths() -> Result<(PathBuf, PathBuf)> {
    crate::vpk::midtown_vpk_paths()
}

fn file_stamp(path: &Path) -> Result<(u64, u128)> {
    let meta = fs::metadata(path).with_context(|| format!("Reading metadata of {}", path.display()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

fn local_appdata_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|local| {
        PathBuf::from(local)
            .join("DeadlockMultiviewer")
            .join("cache")
            .join("dl_midtown")
    })
}

fn cache_write_dir(assets_dir: &Path) -> PathBuf {
    if let Some(local) = local_appdata_cache_dir()
        && fs::create_dir_all(&local).is_ok()
    {
        return local;
    }
    let fallback = assets_dir.join("cache").join("dl_midtown");
    let _ = fs::create_dir_all(&fallback);
    fallback
}

fn cache_search_dirs(assets_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::with_capacity(2);
    if let Some(local) = local_appdata_cache_dir() {
        dirs.push(local);
    }
    let sibling = assets_dir.join("cache").join("dl_midtown");
    if !dirs.contains(&sibling) {
        dirs.push(sibling);
    }
    dirs
}

/// Only a missing local Deadlock install prevents resolving map VPKs.
#[derive(Debug)]
pub(crate) struct MissingGameResources;
impl std::fmt::Display for MissingGameResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Deadlock map files were not found. Install Deadlock through Steam or set DEADLOCK_DIR to your Deadlock install folder.")
    }
}
impl std::error::Error for MissingGameResources {}

fn current_vpk_stamp() -> Result<(PathBuf, PathBuf, MapCacheFingerprint)> {
    let (map_path, pak_path) = midtown_vpk_paths().context(MissingGameResources)?;
    let (map_len, map_mtime) = file_stamp(&map_path)?;
    let (pak_len, pak_mtime) = file_stamp(&pak_path)?;
    let core_vpk_stamp = pak_path
        .parent()
        .and_then(Path::parent)
        .map(|game| game.join("core/pak01_dir.vpk"))
        .filter(|core| core.is_file())
        .map(|core| file_stamp(&core))
        .transpose()?;
    let fp = MapCacheFingerprint {
        version: CACHE_VERSION,
        map_vpk_len: map_len,
        map_vpk_mtime_ns: map_mtime,
        pak_vpk_len: pak_len,
        pak_vpk_mtime_ns: pak_mtime,
        core_vpk_stamp,
        albedo_page_count: 0,
    };
    Ok((map_path, pak_path, fp))
}

fn read_cached_fingerprint(dir: &Path) -> Option<MapCacheFingerprint> {
    let bytes = fs::read(dir.join("fingerprint.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn fingerprint_matches(cached: &MapCacheFingerprint, expected: &MapCacheFingerprint) -> bool {
    if std::env::var_os("DM_REBUILD_MAP").is_some() {
        return false;
    }
    // Only invalidate when `dl_midtown.vpk` itself changes (or cache version bumps).
    // Daily Deadlock hotfixes frequently touch `pak01_dir.vpk` by a few KB without changing Midtown.
    cached.version == expected.version
        && cached.map_vpk_len == expected.map_vpk_len
        && cached.map_vpk_mtime_ns == expected.map_vpk_mtime_ns
        && cached.albedo_page_count > 0
}

pub(crate) fn is_cache_warm(assets_dir: &Path) -> bool {
    let Ok((_, _, expected)) = current_vpk_stamp() else {
        return false;
    };
    cache_search_dirs(assets_dir).into_iter().any(|dir| {
        read_cached_fingerprint(&dir).is_some_and(|cached| fingerprint_matches(&cached, &expected))
    })
}

fn try_load_from_cache(dir: &Path, expected: &MapCacheFingerprint) -> Result<Option<LoadedMapCache>> {
    let Some(cached_fp) = read_cached_fingerprint(dir) else {
        return Ok(None);
    };
    if !fingerprint_matches(&cached_fp, expected) {
        return Ok(None);
    }

    let t0 = Instant::now();
    let vis = VoxelVisibility::read_from(&mut BufReader::with_capacity(
        1024 * 1024,
        File::open(dir.join("vis.bin"))?,
    ))?;
    let clusters = PreviewClustersArchive::read_raw_from(&mut BufReader::with_capacity(
        4 * 1024 * 1024,
        File::open(dir.join("clusters.bin"))?,
    ))?;
    let mut albedo_pages = Vec::with_capacity(cached_fp.albedo_page_count);
    for i in 0..cached_fp.albedo_page_count {
        albedo_pages.push(TextureArrayData::read_from(&mut BufReader::with_capacity(
            4 * 1024 * 1024,
            File::open(dir.join(format!("albedo-{i}.bin")))?,
        ))?);
    }
    let lightmap = LightmapData::read_from(&mut BufReader::with_capacity(
        4 * 1024 * 1024,
        File::open(dir.join("lightmap.bin"))?,
    ))?;
    let skybox = match File::open(dir.join("skybox.bin"))
        .ok()
        .and_then(|f| SkyboxData::read_from(&mut BufReader::with_capacity(1024 * 1024, f)).ok())
    {
        Some(sky) => Some(sky),
        None => {
            // Backfill skybox.bin lazily for warm v14 caches (~15 ms from VPK).
            let extracted = midtown_vpk_paths().ok().and_then(|(map_p, pak_p)| {
                let map_vpk = VpkArchive::open(&map_p).ok()?;
                let pak_vpk = VpkArchive::open(&pak_p).ok()?;
                materials::extract_skybox(&map_vpk, &pak_vpk).ok().flatten()
            });
            if let Some(sky) = &extracted {
                let _ = write_atomic(&dir.join("skybox.bin"), |w| sky.write_to(w));
            }
            extracted
        }
    };
    let collision_tris = physics::read_collision_file(File::open(dir.join("collision.bin"))?)?;
    let ziplines: Vec<ZiplineRoute> =
        serde_json::from_slice(&fs::read(dir.join("ziplines.json"))?)?;

    eprintln!(
        "Loaded dl_midtown disk cache in {:.2}s ({} mats, {} clusters, {} albedo pages, skybox={}, {} collision tris, {} ziplines)",
        t0.elapsed().as_secs_f64(),
        clusters.materials.len(),
        clusters.clusters.len(),
        albedo_pages.len(),
        skybox.is_some(),
        collision_tris.len(),
        ziplines.len()
    );
    Ok(Some(LoadedMapCache {
        clusters,
        vis,
        albedo_pages,
        lightmap,
        skybox,
        collision_tris,
        ziplines,
    }))
}

// Keep the previous complete bytes until same-directory replacement succeeds.
// std::fs::rename replaces an existing regular file on Windows and Unix; no
// pre-delete. Handle the buffered writer's final flush error, not only write_fn.
fn write_atomic(path: &Path, write_fn: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<()> {
    use std::{io::Write, sync::atomic::{AtomicU64, Ordering}};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (tmp, file) = loop {
        let tmp = path.with_extension(format!("{}.{}.tmp",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        match File::create_new(&tmp) {
            Ok(f) => break (tmp,f),
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("Creating {}",tmp.display())),
        }
    };
    let result = (|| {
        let mut writer=BufWriter::with_capacity(4*1024*1024,file);
        write_fn(&mut writer)?;
        writer.flush().with_context(||format!("Flushing {}",tmp.display()))?;
        drop(writer);
        fs::rename(&tmp,path).with_context(||format!("Publishing {}",path.display()))
    })();
    if result.is_err() { let _=fs::remove_file(&tmp); }
    result
}

fn invalidate_fingerprint(dir:&Path) -> Result<()> {
    let path=dir.join("fingerprint.json");
    match fs::remove_file(&path) {
        Ok(())=>Ok(()),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(e)=>Err(e).with_context(||format!("Invalidating {}",path.display())),
    }
}

/// Load Midtown map, visibility, lightmap, albedo pages, camera collision, and ziplines.
/// Uses an auto-invalidating disk cache keyed by `dl_midtown.vpk` size/mtime and cache version.
pub(crate) fn load_or_build_map(assets_dir: &Path) -> Result<LoadedMapCache> {
    let (map_path, pak_path, mut fp) = current_vpk_stamp()?;

    for candidate in cache_search_dirs(assets_dir) {
        if let Ok(Some(cached)) = try_load_from_cache(&candidate, &fp) {
            return Ok(cached);
        }
    }

    let dir = cache_write_dir(assets_dir);

    let t0 = Instant::now();
    eprintln!(
        "Building dl_midtown cache from {} + {} ...",
        map_path.display(),
        pak_path.display()
    );
    let map_vpk = VpkArchive::open(&map_path)
        .with_context(|| format!("Opening {}", map_path.display()))?;
    let pak_vpk = VpkArchive::open(&pak_path)
        .with_context(|| format!("Opening {}", pak_path.display()))?;

    let vis = vis::parse_visibility(&map_vpk)?;
    let ziplines = ziplines::extract_ziplines(&map_vpk)?;
    let collision_tris = physics::extract_camera_collision(&map_vpk)?;
    let lightmap = materials::extract_lightmap(&map_vpk)?;
    let skybox = materials::extract_skybox(&map_vpk, &pak_vpk).unwrap_or_else(|err| {
        eprintln!("Warning: skybox extraction skipped: {err:#}");
        None
    });
    let built = world::build_world_clusters(&map_vpk, &pak_vpk, &vis)?;

    eprintln!(
        "Built dl_midtown from VPK in {:.2}s: {:?}",
        t0.elapsed().as_secs_f64(),
        built.stats
    );

    // Save cache atomically (fingerprint.json written last).
    invalidate_fingerprint(&dir)?;
    write_atomic(&dir.join("vis.bin"), |w| Ok(vis.write_to(w)?))?;
    write_atomic(&dir.join("clusters.bin"), |w| Ok(built.archive.write_to(w)?))?;
    for (i, page) in built.albedo_pages.iter().enumerate() {
        write_atomic(&dir.join(format!("albedo-{i}.bin")), |w| page.write_to(w))?;
    }
    // Remove stale extra albedo pages or skybox files from previous map builds.
    for extra in built.albedo_pages.len()..32 {
        let stale = dir.join(format!("albedo-{extra}.bin"));
        if stale.exists() {
            let _ = fs::remove_file(stale);
        } else {
            break;
        }
    }
    write_atomic(&dir.join("lightmap.bin"), |w| lightmap.write_to(w))?;
    if let Some(sky) = &skybox {
        write_atomic(&dir.join("skybox.bin"), |w| sky.write_to(w))?;
    } else {
        let _ = fs::remove_file(dir.join("skybox.bin"));
    }
    write_atomic(&dir.join("collision.bin"), |w| {
        physics::write_collision_cache(w, &collision_tris)
    })?;
    let zip_bytes = serde_json::to_vec(&ziplines)?;
    write_atomic(&dir.join("ziplines.json"), |w| {
        use std::io::Write;
        w.write_all(&zip_bytes)?;
        Ok(())
    })?;

    fp.albedo_page_count = built.albedo_pages.len();
    let fp_bytes = serde_json::to_vec_pretty(&fp)?;
    write_atomic(&dir.join("fingerprint.json"), |w| {
        use std::io::Write;
        w.write_all(&fp_bytes)?;
        Ok(())
    })?;

    // Convert built archive into raw bytes directly (no extra disk read needed).
    let mut vertex_bytes = Vec::with_capacity(
        built.archive.vertices.len() * crate::preview_clusters_format::CLUSTER_VERTEX_BYTES,
    );
    for v in &built.archive.vertices {
        vertex_bytes.extend_from_slice(&v.to_le_bytes());
    }
    let raw_idx_len = built.archive.indices.len() * 2;
    let padded_idx_len = (raw_idx_len + 3) & !3;
    let mut index_bytes = Vec::with_capacity(padded_idx_len);
    for &idx in &built.archive.indices {
        index_bytes.extend_from_slice(&idx.to_le_bytes());
    }
    index_bytes.resize(padded_idx_len, 0);

    let clusters = PreviewClustersRaw {
        materials: built.archive.materials,
        macro_blocks: built.archive.macro_blocks,
        clusters: built.archive.clusters,
        vis_masks: built.archive.vis_masks,
        vertex_bytes,
        index_bytes,
    };

    Ok(LoadedMapCache {
        clusters,
        vis,
        albedo_pages: built.albedo_pages,
        lightmap,
        skybox,
        collision_tris,
        ziplines,
    })
}

/// Fast collision-only loader for unit tests (uses cache if valid, else extracts from VPK).
#[cfg(test)]
pub(crate) fn load_or_build_collision(assets_dir: &Path) -> Result<Vec<[Vec3; 3]>> {
    let (map_path, _pak_path, expected) = current_vpk_stamp()?;
    for dir in cache_search_dirs(assets_dir) {
        if let Some(cached_fp) = read_cached_fingerprint(&dir)
            && fingerprint_matches(&cached_fp, &expected)
            && let Ok(f) = File::open(dir.join("collision.bin"))
            && let Ok(tris) = physics::read_collision_file(f)
        {
            return Ok(tris);
        }
    }
    let map_vpk = VpkArchive::open(&map_path)?;
    physics::extract_camera_collision(&map_vpk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_cache_component_never_replaces_previous_complete_bytes() {
        use std::{io::Write,time::SystemTime};
        let stamp=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("dmv-w2-publish-{}-{stamp}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        let p=dir.join("cache.bin");
        fs::write(&p,b"old complete cache").unwrap();
        let r=write_atomic(&p,|w|{w.write_all(b"partial candidate")?;anyhow::bail!("interrupted encoder")});
        assert!(r.is_err());
        assert_eq!(fs::read(&p).unwrap(),b"old complete cache");
        assert_eq!(fs::read_dir(&dir).unwrap().count(),1);
        write_atomic(&p,|w| Ok(w.write_all(b"replacement")?)).unwrap();
        assert_eq!(fs::read(&p).unwrap(),b"replacement");
        assert_eq!(fs::read_dir(&dir).unwrap().count(),1);
        invalidate_fingerprint(&dir).unwrap();
        fs::create_dir(dir.join("fingerprint.json")).unwrap();
        assert!(invalidate_fingerprint(&dir).is_err(),"an unremovable stamp cannot be silently retained");
        fs::remove_dir(dir.join("fingerprint.json")).unwrap();
        fs::remove_file(p).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn cache_invalidation_checks_core_vpk_when_present() {
        let cached = MapCacheFingerprint {
            version: CACHE_VERSION,
            map_vpk_len: 1,
            map_vpk_mtime_ns: 2,
            pak_vpk_len: 3,
            pak_vpk_mtime_ns: 4,
            core_vpk_stamp: Some((5, 6)),
            albedo_page_count: 1,
        };
        let mut expected = cached.clone();
        assert!(fingerprint_matches(&cached, &expected));
        // Steam micro-patches to core/pak01_dir.vpk do NOT invalidate the dl_midtown geometry cache.
        expected.core_vpk_stamp = Some((5, 7));
        assert!(fingerprint_matches(&cached, &expected));
        expected.core_vpk_stamp = None;
        assert!(fingerprint_matches(&cached, &expected));
        // Updating dl_midtown.vpk or CACHE_VERSION DOES invalidate the cache.
        expected.map_vpk_len += 1;
        assert!(!fingerprint_matches(&cached, &expected));
        expected.map_vpk_len = cached.map_vpk_len;
        expected.version -= 1;
        assert!(!fingerprint_matches(&cached, &expected));
    }

    #[test]
    fn vpk_ziplines_and_visibility_extract_cleanly() {
        let Ok((map_path, _)) = midtown_vpk_paths() else {
            return;
        };
        let map_vpk = VpkArchive::open(&map_path).expect("open dl_midtown.vpk");
        let routes = ziplines::extract_ziplines(&map_vpk).expect("extract ziplines");
        assert!(routes.len() >= 3, "expected >= 3 zipline routes, got {}", routes.len());
        let vis = vis::parse_visibility(&map_vpk).expect("parse visibility");
        assert!(vis.base_cluster_count > 100, "expected > 100 PVS clusters");
        let lm = materials::extract_lightmap(&map_vpk).expect("extract lightmap");
        assert_eq!(lm.width, 8192);
        assert_eq!(lm.height, 8192);
        assert_eq!(lm.data.len(), 67_108_864);
    }
}
