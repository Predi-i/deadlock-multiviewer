//! One shared lookup for the base model's camera settings and AG2 skeleton.
//! Keep only the parsed fields, never the complete VMDL DATA tree.
use crate::{spatial::SCALE, vpk};
use source2_model::kv3::KvValue;
use std::{collections::HashMap, sync::OnceLock};

pub(crate) struct ModelData {
    pub(crate) camera: Option<CameraProfile>,
    pub(crate) skeleton: Option<String>,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Signatures([Option<String>; 4]);

impl Signatures {
    fn read(entry: &KvValue) -> Self {
        let map = entry.get("m_mapBoundAbilities");
        Self(std::array::from_fn(|i| {
            map?.get(&format!("ESlot_Signature_{}", i + 1))?
                .as_string()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }))
    }

    fn resolve(&self, name: &str) -> Option<usize> {
        let mut slots = self
            .0
            .iter()
            .enumerate()
            .filter(|(_, key)| key.as_ref().is_some_and(|k| k.eq_ignore_ascii_case(name)));
        let (slot, _) = slots.next()?;
        slots.next().is_none().then_some(slot)
    }
}

struct Model {
    signatures: Option<Signatures>,
    path: String,
    ambiguous: bool,
    data: OnceLock<Option<ModelData>>,
}

fn read(path: &str) -> Option<KvValue> {
    let pak = vpk::shared_pak01()?;
    vpk::read_kv3(&pak, path).ok()
}

fn resource(path: &str, suffix: &str) -> Option<String> {
    let path = vpk::normalize_canonical(path);
    let stem = path.strip_prefix("models/")?.strip_suffix(suffix)?;
    if stem
        .split('/')
        .any(|s| matches!(s, "" | "." | "..") || s.contains(':'))
    {
        return None;
    }
    Some(path)
}

fn catalog(root: KvValue) -> HashMap<u32, Model> {
    let mut models: HashMap<u32, Model> = HashMap::new();
    let KvValue::Object(entries) = root else {
        return models;
    };
    for entry in entries.into_values() {
        let Some(hero) = entry.get("m_HeroID").and_then(KvValue::as_u32) else {
            continue;
        };
        let Some(path) = entry.get("m_strModelName").and_then(KvValue::as_string) else {
            continue;
        };
        let path = vpk::normalize_canonical(path);
        if hero == 0 || !path.starts_with("models/") || !path.ends_with(".vmdl") {
            continue;
        }
        // Keep the camera's prior last-entry behavior but never use a
        // conflicting hero -> model association as skeleton evidence.
        let ambiguous = models
            .get(&hero)
            .is_some_and(|m| m.ambiguous || m.path != path);
        // A model alias must not silently overwrite a different set of bindings.
        let signatures = Signatures::read(&entry);
        let signatures = models
            .get(&hero)
            .is_none_or(|m| m.signatures.as_ref() == Some(&signatures))
            .then_some(signatures);
        models.insert(
            hero,
            Model {
                signatures,
                path,
                ambiguous,
                data: OnceLock::new(),
            },
        );
    }
    models
}

impl Model {
    fn skeleton(&self, data: &KvValue) -> Option<String> {
        if self.ambiguous || resource(data.get("m_name")?.as_string()?, ".vmdl")? != self.path {
            return None;
        }
        let [one] = data.get("m_vecNmSkeletonRefs")?.as_array()? else {
            return None;
        };
        resource(one.as_string()?, ".vnmskel")
    }

    fn load(&self, fetch: impl FnOnce(&str) -> Option<KvValue>) -> Option<&ModelData> {
        self.data
            .get_or_init(|| {
                let data = fetch(&self.path)?;
                let camera = data
                    .get("m_modelInfo")
                    .and_then(|info| info.get("m_keyValueText"))
                    .and_then(KvValue::as_string)
                    .and_then(CameraProfile::parse);
                Some(ModelData {
                    camera,
                    skeleton: self.skeleton(&data),
                })
            })
            .as_ref()
    }
}

/// Read the catalog once and at most one VMDL per requested hero, including misses.
fn heroes() -> &'static HashMap<u32, Model> {
    static HEROES: OnceLock<HashMap<u32, Model>> = OnceLock::new();
    HEROES.get_or_init(|| {
        read("scripts/heroes.vdata")
            .map(catalog)
            .unwrap_or_default()
    })
}

/// A unique canonical hero/base-model association; do not load VMDL/skeleton here.
pub(crate) fn catalog_base_model(hero: u32) -> Option<u64> {
    let model = heroes().get(&hero)?;
    (!model.ambiguous).then_some(())?;
    // The ingest visitor caches this once per hero, not once per tick.
    Some(crate::source2_resource::resource_id(&resource(
        &model.path,
        ".vmdl",
    )?))
}

pub(crate) fn for_hero(hero: u32) -> Option<&'static ModelData> {
    heroes().get(&hero)?.load(read)
}

/// Zero-based static slot for a recording without bound ability entities.
/// A missing key, foreign signature or ambiguous hero is not an ultimate.
pub(crate) fn signature_slot(hero: u32, name: Option<&str>) -> Option<usize> {
    heroes().get(&hero)?.signatures.as_ref()?.resolve(name?)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CameraProfile {
    pub(crate) right: f32,
    pub(crate) back: f32,
    pub(crate) aiming: f32,
    pub(crate) standing: f32,
    pub(crate) crouching: f32,
    pub(crate) zip_right: f32,
    pub(crate) zip_height: f32,
}

impl CameraProfile {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        // Only accept the flat, line-oriented block emitted by the model
        // compiler. Never source missing values from an adjacent block.
        let mut lines = text.lines().map(str::trim);
        let start = lines.find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == "CitadelCameraSettings_t").then(|| value.trim())
        })?;
        let brace = if start.is_empty() {
            lines.next()?
        } else {
            start
        };
        if brace != "{" {
            return None;
        }
        let mut fields = HashMap::new();
        loop {
            let line = lines.next()?;
            if line == "}" {
                break;
            }
            if line.contains(['{', '}']) {
                return None;
            }
            if let Some((name, value)) = line.split_once('=')
                && name.trim().starts_with("m_flCamera")
                && fields.insert(name.trim(), value.trim()).is_some()
            {
                return None;
            }
        }
        let scalar = |key: &str| {
            let value = fields.get(key)?.parse::<f32>().ok()?;
            // Reject non-finite/outsize corrupt data before any vector math.
            (value.is_finite() && value.abs() <= 1024.).then_some(value * SCALE)
        };
        let profile = Self {
            // Source positive Y points left; the rig uses a right-facing axis.
            right: -scalar("m_flCameraSideOffset")?,
            back: scalar("m_flCameraBackOffset")?,
            aiming: scalar("m_flCameraBackOffsetAiming")?,
            standing: scalar("m_flCameraHeightStanding")?,
            crouching: scalar("m_flCameraHeightCrouching")?,
            zip_right: -scalar("m_flCameraSideOffsetZiplining")?,
            zip_height: scalar("m_flCameraHeightOffsetZiplining")?,
        };
        (profile.back > 0.
            && profile.aiming > 0.
            && profile.standing > 0.
            && profile.crouching > 0.)
            .then_some(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn hero(id: u64, name: &str) -> KvValue {
        KvValue::Object(BTreeMap::from([
            ("m_HeroID".into(), KvValue::UInt(id)),
            ("m_strModelName".into(), KvValue::String(name.into())),
        ]))
    }

    fn data(name: &str, paths: &[&str]) -> KvValue {
        KvValue::Object(BTreeMap::from([
            ("m_name".into(), KvValue::String(name.into())),
            (
                "m_vecNmSkeletonRefs".into(),
                KvValue::Array(paths.iter().map(|&s| KvValue::String(s.into())).collect()),
            ),
        ]))
    }

    #[test]
    fn catalog_resolves_unknown_ids_without_name_tables_and_caches_misses() {
        let entries = catalog(KvValue::Object(BTreeMap::from([
            ("generic_data_type".into(), KvValue::Null),
            ("hero_fixture".into(), hero(701, "Models/701.VMDL")),
            ("hero_broken".into(), hero(702, "models/702.vmdl")),
        ])));
        assert_eq!(entries.len(), 2);
        let mut reads = 0;
        for _ in 0..3 {
            let model = entries[&701]
                .load(|path| {
                    reads += 1;
                    assert_eq!(path, "models/701.vmdl");
                    let info = KvValue::Object(BTreeMap::from([(
                        "m_keyValueText".into(),
                        KvValue::String(
                            "CitadelCameraSettings_t = {
                        m_flCameraBackOffsetAiming = 77
                        m_flCameraSideOffsetZiplining = -10
                        m_flCameraHeightOffsetZiplining = -25
                        m_flCameraBackOffset = 94
                        m_flCameraHeightCrouching = 50
                        m_flCameraHeightStanding = 79
                        m_flCameraSideOffset = -31
                    }"
                            .into(),
                        ),
                    )]));
                    let KvValue::Object(mut obj) = data(path, &[r"Models\Other\Rig.VNMSKEL_C"])
                    else {
                        unreachable!()
                    };
                    obj.insert("m_modelInfo".into(), info);
                    Some(KvValue::Object(obj))
                })
                .unwrap();
            assert!(model.camera.is_some());
            assert_eq!(model.skeleton.as_deref(), Some("models/other/rig.vnmskel"));
            let missing = entries[&702].load(|_| {
                reads += 1;
                None
            });
            assert!(missing.is_none());
        }
        assert_eq!(reads, 2);
    }

    #[test]
    fn a_single_verified_reference_does_not_require_camera_settings() {
        let model = "models/a.vmdl";
        let rig = "models/b.vnmskel";
        let entries = catalog(KvValue::Object(BTreeMap::from([
            ("base".into(), hero(1, model)),
            ("dup1".into(), hero(2, "models/other.vmdl")),
            ("dup2".into(), hero(2, model)),
        ])));
        let good = data(model, &[rig]);
        let result = entries[&1].load(|_| Some(good.clone())).unwrap();
        assert_eq!(result.skeleton.as_deref(), Some(rig));
        assert!(result.camera.is_none());
        assert!(entries[&2].skeleton(&good).is_none());
        for malformed in [
            KvValue::Null,
            data("models/other.vmdl", &[rig]),
            data(model, &[]),
            data(model, &[rig, "models/c.vnmskel"]),
            data(model, &["models/../b.vnmskel"]),
            data(model, &["models/.vnmskel"]),
            data(model, &["models/b.vmdl"]),
            data(model, &[""]),
        ] {
            assert!(entries[&1].skeleton(&malformed).is_none(), "{malformed:?}");
        }
    }
}

#[cfg(test)]
mod signature_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn hero(keys: [&str; 4]) -> KvValue {
        let bindings = keys
            .into_iter()
            .enumerate()
            .map(|(i, k)| {
                (
                    format!("ESlot_Signature_{}", i + 1),
                    KvValue::String(k.into()),
                )
            })
            .collect();
        KvValue::Object(BTreeMap::from([
            ("m_HeroID".into(), KvValue::UInt(9001)),
            (
                "m_strModelName".into(),
                KvValue::String("models/fixture.vmdl".into()),
            ),
            ("m_mapBoundAbilities".into(), KvValue::Object(bindings)),
        ]))
    }

    #[test]
    fn exact_key_and_slot_not_substrings_or_alias_order() {
        for (false_key, true_key, slot) in [
            ("ability_afterburn", "ability_fire_bomb", 2),
            ("synth_barrage", "synth_affliction", 0),
            ("ability_punkgoat_ult", "ability_punkgoat_tether", 0),
            ("new_ultimate", "new_name", 1),
        ] {
            let mut keys = ["", "", "", true_key];
            keys[slot] = false_key;
            let slots = Signatures::read(&hero(keys));
            assert_eq!(slots.resolve(false_key), Some(slot));
            assert_eq!(slots.resolve(&true_key.to_uppercase()), Some(3));
            assert_eq!(slots.resolve("ultimate"), None);
            assert_eq!(slots.resolve(""), None);
            keys.swap(slot, 3);
            assert_eq!(Signatures::read(&hero(keys)).resolve(true_key), Some(slot));
            keys[slot] = false_key;
            assert_eq!(Signatures::read(&hero(keys)).resolve(false_key), None);
        }
        let entries = catalog(KvValue::Object(BTreeMap::from([
            ("a".into(), hero(["a", "b", "c", "d"])),
            ("b".into(), hero(["a", "d", "c", "b"])),
        ])));
        assert!(entries[&9001].signatures.is_none());
        assert_eq!(signature_slot(0, None), None);
    }

    #[test]
    fn mounted_signature_catalog_matches_pinned_main_and_development_rows() {
        if vpk::shared_pak01().is_none() {
            return;
        }
        let mut seen = [0; 2];
        for line in include_str!("../../../docs/parity/roster.md").lines() {
            let group = if line.starts_with("| hero-") {
                0
            } else if line.starts_with("| development-") {
                1
            } else {
                continue;
            };
            let mut keys = line.split('`').skip(1).step_by(2);
            let expected: [&str; 4] = std::array::from_fn(|_| keys.next().unwrap());
            let matching = heroes()
                .keys()
                .filter(|&&hero| {
                    expected
                        .iter()
                        .enumerate()
                        .all(|(i, k)| signature_slot(hero, Some(k)) == Some(i))
                })
                .count();
            assert!(matching >= 1, "missing or ambiguous bindings: {expected:?}");
            seen[group] += 4;
        }
        assert_eq!(seen, [168, 8]);
    }
}
