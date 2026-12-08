pub(crate) mod materials;
pub(crate) mod physics;
pub(crate) mod vis;
pub(crate) mod world;
pub(crate) mod ziplines;

use crate::{
    preview_clusters_format::{PreviewClustersArchive, PreviewClustersRaw},
    voxel_vis::VoxelVisibility,
};
use anyhow::{Context, Result};
use bevy::prelude::Vec3;
use materials::{LightmapData, TextureArrayData};
use serde::{Deserialize, Serialize};
use source2_model::vpk_extract::VpkArchive;
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};
use ziplines::ZiplineRoute;

const CACHE_VERSION: u32 = 7;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct MapCacheFingerprint {
    version: u32,
    map_vpk_len: u64,
    map_vpk_mtime_ns: u128,
    pak_vpk_len: u64,
    pak_vpk_mtime_ns: u128,
    albedo_page_count: usize,
}

pub(crate) struct LoadedMapCache {
    pub(crate) clusters: PreviewClustersRaw,
    pub(crate) vis: VoxelVisibility,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) lightmap: LightmapData,
    pub(crate) collision_tris: Vec<[Vec3; 3]>,
    pub(crate) ziplines: Vec<ZiplineRoute>,
}

/// Locate the Deadlock installation root directory (containing `game/citadel/...`).
pub(crate) fn find_deadlock_root() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("DEADLOCK_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("game/citadel/maps/dl_midtown.vpk").is_file() {
            return Ok(p);
        }
    }
    if let Some(env_vpk) = std::env::var_os("DEADLOCK_VPK") {
        let p = PathBuf::from(env_vpk);
        if let Some(root) = p.parent().and_then(Path::parent).and_then(Path::parent)
            && root.join("game/citadel/maps/dl_midtown.vpk").is_file()
        {
            return Ok(root.to_path_buf());
        }
    }
    #[cfg(windows)]
    if let Ok(root) = crate::ingest::find_deadlock()
        && root.join("game/citadel/maps/dl_midtown.vpk").is_file()
    {
        return Ok(root);
    }
    let fallback = PathBuf::from(r"E:\Program Files (x86)\Steam\steamapps\common\Deadlock");
    if fallback.join("game/citadel/maps/dl_midtown.vpk").is_file() {
        return Ok(fallback);
    }
    anyhow::bail!(
        "Could not locate Deadlock installation (game/citadel/maps/dl_midtown.vpk). \
         Install Deadlock via Steam or set DEADLOCK_DIR."
    )
}

pub(crate) fn midtown_vpk_paths() -> Result<(PathBuf, PathBuf)> {
    let root = find_deadlock_root()?;
    let map_vpk = root.join("game/citadel/maps/dl_midtown.vpk");
    let pak_vpk = root.join("game/citadel/pak01_dir.vpk");
    anyhow::ensure!(map_vpk.is_file(), "Missing {}", map_vpk.display());
    anyhow::ensure!(pak_vpk.is_file(), "Missing {}", pak_vpk.display());
    Ok((map_vpk, pak_vpk))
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

fn cache_dir(assets_dir: &Path) -> PathBuf {
    let preferred = assets_dir.join("cache").join("dl_midtown");
    if fs::create_dir_all(&preferred).is_ok() {
        return preferred;
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let fallback = PathBuf::from(local)
            .join("DeadlockMultiviewer")
            .join("cache")
            .join("dl_midtown");
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    preferred
}

fn current_vpk_stamp() -> Result<(PathBuf, PathBuf, MapCacheFingerprint)> {
    let (map_path, pak_path) = midtown_vpk_paths()?;
    let (map_len, map_mtime) = file_stamp(&map_path)?;
    let (pak_len, pak_mtime) = file_stamp(&pak_path)?;
    let fp = MapCacheFingerprint {
        version: CACHE_VERSION,
        map_vpk_len: map_len,
        map_vpk_mtime_ns: map_mtime,
        pak_vpk_len: pak_len,
        pak_vpk_mtime_ns: pak_mtime,
        albedo_page_count: 0,
    };
    Ok((map_path, pak_path, fp))
}

fn read_cached_fingerprint(dir: &Path) -> Option<MapCacheFingerprint> {
    let bytes = fs::read(dir.join("fingerprint.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn fingerprint_matches(cached: &MapCacheFingerprint, expected: &MapCacheFingerprint) -> bool {
    cached.version == expected.version
        && cached.map_vpk_len == expected.map_vpk_len
        && cached.map_vpk_mtime_ns == expected.map_vpk_mtime_ns
        && cached.pak_vpk_len == expected.pak_vpk_len
        && cached.pak_vpk_mtime_ns == expected.pak_vpk_mtime_ns
        && cached.albedo_page_count > 0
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
    let collision_tris = physics::read_collision_cache(&mut BufReader::with_capacity(
        4 * 1024 * 1024,
        File::open(dir.join("collision.bin"))?,
    ))?;
    let ziplines: Vec<ZiplineRoute> =
        serde_json::from_slice(&fs::read(dir.join("ziplines.json"))?)?;

    eprintln!(
        "Loaded dl_midtown disk cache in {:.2}s ({} mats, {} clusters, {} albedo pages, {} collision tris, {} ziplines)",
        t0.elapsed().as_secs_f64(),
        clusters.materials.len(),
        clusters.clusters.len(),
        albedo_pages.len(),
        collision_tris.len(),
        ziplines.len()
    );
    Ok(Some(LoadedMapCache {
        clusters,
        vis,
        albedo_pages,
        lightmap,
        collision_tris,
        ziplines,
    }))
}

fn write_atomic(path: &Path, write_fn: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let f = File::create(&tmp).with_context(|| format!("Creating {}", tmp.display()))?;
        let mut w = BufWriter::with_capacity(4 * 1024 * 1024, f);
        write_fn(&mut w)?;
    }
    let _ = fs::remove_file(path);
    fs::rename(&tmp, path).with_context(|| format!("Renaming to {}", path.display()))?;
    Ok(())
}

/// Load Midtown map, visibility, lightmap, albedo pages, camera collision, and ziplines.
/// Uses an auto-invalidating disk cache keyed on `dl_midtown.vpk` + `pak01_dir.vpk`.
pub(crate) fn load_or_build_map(assets_dir: &Path) -> Result<LoadedMapCache> {
    let (map_path, pak_path, mut fp) = current_vpk_stamp()?;
    let dir = cache_dir(assets_dir);

    if let Ok(Some(cached)) = try_load_from_cache(&dir, &fp) {
        return Ok(cached);
    }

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
    let built = world::build_world_clusters(&map_vpk, &pak_vpk, &vis)?;

    eprintln!(
        "Built dl_midtown from VPK in {:.2}s: {:?}",
        t0.elapsed().as_secs_f64(),
        built.stats
    );

    // Save cache atomically (fingerprint.json written last).
    let _ = fs::remove_file(dir.join("fingerprint.json"));
    write_atomic(&dir.join("vis.bin"), |w| Ok(vis.write_to(w)?))?;
    write_atomic(&dir.join("clusters.bin"), |w| Ok(built.archive.write_to(w)?))?;
    for (i, page) in built.albedo_pages.iter().enumerate() {
        write_atomic(&dir.join(format!("albedo-{i}.bin")), |w| page.write_to(w))?;
    }
    write_atomic(&dir.join("lightmap.bin"), |w| lightmap.write_to(w))?;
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
    let mut vertex_bytes = Vec::with_capacity(built.archive.vertices.len() * 48);
    for v in &built.archive.vertices {
        for f in v.position {
            vertex_bytes.extend_from_slice(&f.to_le_bytes());
        }
        for f in v.normal {
            vertex_bytes.extend_from_slice(&f.to_le_bytes());
        }
        for f in v.uv0 {
            vertex_bytes.extend_from_slice(&f.to_le_bytes());
        }
        for f in v.uv1 {
            vertex_bytes.extend_from_slice(&f.to_le_bytes());
        }
        vertex_bytes.extend_from_slice(&v.color);
        vertex_bytes.extend_from_slice(&v.surface);
    }
    let mut index_bytes = Vec::with_capacity(built.archive.indices.len() * 4);
    for &idx in &built.archive.indices {
        index_bytes.extend_from_slice(&idx.to_le_bytes());
    }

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
        collision_tris,
        ziplines,
    })
}

/// Fast collision-only loader for unit tests (uses cache if valid, else extracts from VPK).
#[cfg(test)]
pub(crate) fn load_or_build_collision(assets_dir: &Path) -> Result<Vec<[Vec3; 3]>> {
    let (map_path, _pak_path, expected) = current_vpk_stamp()?;
    let dir = cache_dir(assets_dir);
    if let Some(cached_fp) = read_cached_fingerprint(&dir)
        && fingerprint_matches(&cached_fp, &expected)
        && let Ok(f) = File::open(dir.join("collision.bin"))
        && let Ok(tris) = physics::read_collision_cache(&mut BufReader::with_capacity(4 * 1024 * 1024, f))
    {
        return Ok(tris);
    }
    let map_vpk = VpkArchive::open(&map_path)?;
    physics::extract_camera_collision(&map_vpk)
}

#[cfg(test)]
mod tests {
    use super::*;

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
