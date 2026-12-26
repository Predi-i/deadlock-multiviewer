//! Lazy hero portrait icon loader backed directly by Deadlock's `pak01_dir.vpk`.
//!
//! Resolves `hero_id -> compiled .vtex_c` dynamically from `scripts/heroes.vdata`
//! (`m_strIconImageSmall`, falling back to `m_strMinimapImage`) with zero hardcoded
//! hero name tables.

use crate::vpk;
use bevy::{
    asset::RenderAssetUsages,
    image::{Image, ImageSampler},
    prelude::{Assets, Handle, Resource},
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use source2_model::{
    Resource as S2Resource,
    kv3::KvValue,
    vpk_extract::VpkArchive,
    vtex::{DecodedTexture, VtexHeader},
};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

/// Lazily decoded hero small portrait icons (`[icon] Hero Name` in HUD tiles).
#[derive(Resource, Default)]
pub(crate) struct HeroIcons {
    cache: HashMap<u32, Option<Handle<Image>>>,
}

impl HeroIcons {
    /// Returns a cached Bevy `Image` handle for `hero_id`, lazily extracting and
    /// decoding the hero's small portrait from `pak01_dir.vpk` on first request.
    ///
    /// Misses are cached so unavailable hero IDs do not re-hit the VPK each frame.
    pub(crate) fn get(
        &mut self,
        hero_id: u32,
        images: &mut Assets<Image>,
    ) -> Option<Handle<Image>> {
        if hero_id == 0 {
            return None;
        }
        if let Some(cached) = self.cache.get(&hero_id) {
            return cached.clone();
        }
        let handle = decode_hero_icon(hero_id).map(|decoded| {
            let mut img = Image::new(
                Extent3d {
                    width: decoded.width,
                    height: decoded.height,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                decoded.rgba,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            img.sampler = ImageSampler::linear();
            images.add(img)
        });
        self.cache.insert(hero_id, handle.clone());
        handle
    }
}

/// Process-wide `hero_id -> compiled VPK path` catalog read once from `scripts/heroes.vdata`.
fn hero_icon_catalog() -> &'static HashMap<u32, String> {
    static CATALOG: OnceLock<HashMap<u32, String>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let Some(pak) = vpk::shared_pak01() else {
            return HashMap::new();
        };
        vpk::read_kv3(&pak, "scripts/heroes.vdata")
            .map(parse_icon_catalog)
            .unwrap_or_default()
    })
}

/// Lazily cached list of `panorama/images/heroes/*.vtex_c` entries for hashed-name fallback.
fn hero_vtex_entries(pak: &Arc<VpkArchive>) -> &'static [String] {
    static ENTRIES: OnceLock<Vec<String>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut entries: Vec<String> = pak
            .list_entries()
            .into_iter()
            .filter_map(|entry| {
                let norm = entry.replace('\\', "/").to_ascii_lowercase();
                (norm.starts_with("panorama/images/heroes/") && norm.ends_with(".vtex_c"))
                    .then_some(norm)
            })
            .collect();
        entries.sort();
        entries
    })
}

fn parse_icon_catalog(root: KvValue) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    let KvValue::Object(entries) = root else {
        return map;
    };
    for entry in entries.into_values() {
        let Some(hero_id) = entry.get("m_HeroID").and_then(KvValue::as_u32) else {
            continue;
        };
        if hero_id == 0 {
            continue;
        }
        let raw_path = entry
            .get("m_strIconImageSmall")
            .and_then(KvValue::as_string)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .get("m_strMinimapImage")
                    .and_then(KvValue::as_string)
                    .filter(|s| !s.is_empty())
            });
        if let Some(vtex_path) = raw_path.and_then(panorama_image_to_vtex_path) {
            map.insert(hero_id, vtex_path);
        }
    }
    map
}

/// Converts a Panorama image reference from `heroes.vdata` (such as
/// `file://{images}/heroes/archer_sm.psd` or `panorama/images/heroes/hornet_sm.png`)
/// into its compiled VPK entry path (`panorama/images/heroes/archer_sm_psd.vtex_c`).
fn panorama_image_to_vtex_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix("panorama:").unwrap_or(trimmed).trim();
    let trimmed = trimmed.trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let path = if let Some(rest) = lower.strip_prefix("file://{images}/") {
        format!("panorama/images/{rest}")
    } else if let Some(rest) = lower.strip_prefix("s2r://panorama/images/") {
        format!("panorama/images/{rest}")
    } else if let Some(rest) = lower.strip_prefix("{images}/") {
        format!("panorama/images/{rest}")
    } else if let Some(rest) = lower.strip_prefix("s2r://") {
        rest.to_owned()
    } else {
        lower
    };

    if path.ends_with(".vtex_c") {
        Some(path)
    } else if path.ends_with(".vtex") {
        Some(format!("{path}_c"))
    } else if let Some((stem, ext)) = path.rsplit_once('.')
        && !ext.contains('/')
        && !ext.is_empty()
    {
        Some(format!("{stem}_{ext}.vtex_c"))
    } else {
        Some(format!("{path}.vtex_c"))
    }
}

fn resolve_vtex_bytes(pak: &Arc<VpkArchive>, expected_path: &str) -> Option<Vec<u8>> {
    if let Ok(bytes) = pak.extract_entry(expected_path) {
        return Some(bytes);
    }
    // Fallback for hashed Panorama compiled variants (`*_sm_psd_<hash>.vtex_c`)
    // or extension changes (`.psd` <-> `.png`).
    let without_vtex = expected_path.strip_suffix(".vtex_c")?;
    let hashed_prefix = format!("{without_vtex}_");
    let entries = hero_vtex_entries(pak);
    if let Some(found) = entries.iter().find(|e| e.starts_with(&hashed_prefix))
        && let Ok(bytes) = pak.extract_entry(found)
    {
        return Some(bytes);
    }
    if let Some((base, _)) = without_vtex.rsplit_once('_') {
        let base_prefix = format!("{base}_");
        if let Some(found) = entries.iter().find(|e| e.starts_with(&base_prefix))
            && let Ok(bytes) = pak.extract_entry(found)
        {
            return Some(bytes);
        }
    }
    None
}

fn decode_hero_icon(hero_id: u32) -> Option<DecodedTexture> {
    let pak = vpk::shared_pak01()?;
    let expected_path = hero_icon_catalog().get(&hero_id)?;
    let bytes = resolve_vtex_bytes(&pak, expected_path)?;
    let res = S2Resource::parse(bytes).ok()?;
    let hdr = VtexHeader::parse(&res).ok()?;
    let decoded = hdr.decode(&res.data).ok()?;
    let expected_len = (decoded.width as usize)
        .checked_mul(decoded.height as usize)?
        .checked_mul(4)?;
    if decoded.width == 0 || decoded.height == 0 || decoded.rgba.len() != expected_len {
        return None;
    }
    let has_visible_pixels = decoded
        .rgba
        .chunks_exact(4)
        .any(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0));
    has_visible_pixels.then_some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn panorama_path_normalization_handles_psd_png_and_compiled_paths() {
        assert_eq!(
            panorama_image_to_vtex_path("file://{images}/heroes/archer_sm.psd").as_deref(),
            Some("panorama/images/heroes/archer_sm_psd.vtex_c")
        );
        assert_eq!(
            panorama_image_to_vtex_path("file://{images}/heroes/hornet_sm.png").as_deref(),
            Some("panorama/images/heroes/hornet_sm_png.vtex_c")
        );
        assert_eq!(
            panorama_image_to_vtex_path(r#"panorama:"file://{images}/heroes/bull_sm.psd""#)
                .as_deref(),
            Some("panorama/images/heroes/bull_sm_psd.vtex_c")
        );
        assert_eq!(
            panorama_image_to_vtex_path("s2r://panorama/images/heroes/astro_sm.psd").as_deref(),
            Some("panorama/images/heroes/astro_sm_psd.vtex_c")
        );
        assert_eq!(
            panorama_image_to_vtex_path("panorama/images/heroes/haze_sm_psd.vtex").as_deref(),
            Some("panorama/images/heroes/haze_sm_psd.vtex_c")
        );
    }

    #[test]
    fn mounted_vpk_resolves_and_decodes_all_shipped_hero_icons() {
        let Some(_pak) = vpk::shared_pak01() else {
            eprintln!("SKIP hero icon VPK test: no Deadlock install mounted");
            return;
        };
        let names_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/hero-names.json");
        let names: HashMap<String, String> =
            serde_json::from_slice(&std::fs::read(&names_path).expect("read hero-names.json"))
                .expect("parse hero-names.json");

        let mut icons = HeroIcons::default();
        let mut images = Assets::<Image>::default();
        let mut decoded_count = 0usize;
        let mut missing = Vec::new();
        let mut dimensions = std::collections::BTreeSet::new();

        let mut ordered: Vec<(u32, String)> = names
            .into_iter()
            .map(|(k, v)| (k.parse::<u32>().expect("hero id"), v))
            .collect();
        ordered.sort_by_key(|(id, _)| *id);

        for (hero_id, hero_name) in &ordered {
            if let Some(handle) = icons.get(*hero_id, &mut images) {
                let img = images.get(&handle).expect("cached Bevy image asset");
                let w = img.width();
                let h = img.height();
                let data = img.data.as_deref().expect("RGBA pixel data");
                assert_eq!(
                    data.len(),
                    (w * h * 4) as usize,
                    "hero {hero_id} ({hero_name}) byte length mismatch"
                );
                let nonzero_pixels = data
                    .chunks_exact(4)
                    .filter(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0))
                    .count();
                assert!(
                    nonzero_pixels > 100,
                    "hero {hero_id} ({hero_name}) decoded empty/black icon ({w}x{h}, nonzero={nonzero_pixels})"
                );
                // Second call returns the exact cached handle without re-adding.
                let cached = icons.get(*hero_id, &mut images).expect("cached handle");
                assert_eq!(cached.id(), handle.id());
                dimensions.insert((w, h));
                decoded_count += 1;
            } else {
                missing.push((*hero_id, hero_name.clone()));
            }
        }

        eprintln!(
            "hero_icons: decoded {decoded_count}/{} from pak01_dir.vpk, dims={dimensions:?}, missing={missing:?}",
            ordered.len()
        );
        // Every playable/requested hero must resolve cleanly.
        for must_have in [
            1,  // Infernus
            2,  // Seven
            3,  // Vindicta (hornet_sm_png)
            4,  // Lady Geist (spectre_sm_psd)
            6,  // Abrams (bull_sm_psd)
            7,  // Wraith
            8,  // McGinnis
            10, // Paradox
            11, // Dynamo
            12, // Kelvin
            13, // Haze
            14, // Holliday (astro_sm_psd)
            15, // Bebop
            16, // Calico
            17, // Grey Talon (archer_sm_psd)
            18, // Mo & Krill
            19, // Shiv
            20, // Ivy
            25, // Warden
            27, // Yamato
            31, // Lash
            35, // Viscous
            50, // Pocket
            52, // Mirage
            58, // Vyper
            60, // Sinclair
            63, // Mina
            64, // Drifter
            65, // Venator
            66, // Victor
            67, // Paige
            69, // The Doorman
            72, // Billy
            76, // Graves
            77, // Apollo
            79, // Rem
            80, // Silver
            81, // Celeste
            86, // Violet
        ] {
            assert!(
                icons.get(must_have, &mut images).is_some(),
                "required hero {must_have} missing icon"
            );
        }
        assert!(
            decoded_count >= 50,
            "expected >= 50 decoded hero icons, got {decoded_count} (missing: {missing:?})"
        );
        assert!(icons.get(0, &mut images).is_none());
        assert!(icons.get(999_999, &mut images).is_none());
    }
}
