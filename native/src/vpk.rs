use anyhow::{Context, Result, anyhow};
use source2_model::{
    Resource as S2Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

static SHARED_PAK01: OnceLock<Option<Arc<VpkArchive>>> = OnceLock::new();
static SHARED_CORE_PAK01: OnceLock<Option<Arc<VpkArchive>>> = OnceLock::new();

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
