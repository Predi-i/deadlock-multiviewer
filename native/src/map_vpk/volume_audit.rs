//! Mounted authored counts, not a reconstruction of current game activation.
use super::*;
use source2_model::kv3::KvValue;
use std::collections::BTreeMap;

mod postprocess_data;

#[derive(Default, Debug)]
struct EntryCount {
    authored: usize,
    template: usize,
    explicitly_disabled: usize,
    explicitly_not_disabled: usize,
    missing_flag: usize,
    invalid_or_conflicting_flag: usize,
}

fn consider_class(s: &str) -> bool {
    if !s
        .bytes()
        .all(|c| c == b'_' || c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return false;
    }
    s.starts_with("env_")
        || s.starts_with("light")
        || s.starts_with("sky")
        || s.contains("probe")
        || s.contains("postprocess")
        // Authored classname from the current PostProcessingVolume FGD.
        || s == "post_processing_volume"
        || s.contains("fog")
        || s.contains("exposure")
        || s.contains("tonemap")
        || s.contains("color_correction")
        || s.contains("particle")
        || s.contains("wind")
}

fn decode_flag(v: &KvValue) -> Option<bool> {
    match v {
        KvValue::Bool(b) => Some(*b),
        KvValue::Int(0) | KvValue::UInt(0) => Some(false),
        KvValue::Int(1) | KvValue::UInt(1) => Some(true),
        _ => None,
    }
}

fn observe(values: &KvValue, counts: &mut BTreeMap<String, EntryCount>) {
    let Some(class) = values
        .get("classname")
        .and_then(KvValue::as_string)
        .filter(|s| consider_class(s))
    else {
        return;
    };
    let count = counts.entry(class.to_owned()).or_default();
    if values.get("_template_lump_ent_index").is_some() {
        count.template += 1;
        return;
    }
    count.authored += 1;
    let mut flags = ["StartDisabled", "startdisabled"]
        .into_iter()
        .filter_map(|field| values.get(field))
        .map(decode_flag);
    match (flags.next(), flags.next()) {
        (None, None) => count.missing_flag += 1,
        (Some(Some(disabled)), rest) if rest.is_none_or(|b| b == Some(disabled)) => {
            if disabled {
                count.explicitly_disabled += 1;
            } else {
                // Template membership, map I/O and lifetime are independent.
                count.explicitly_not_disabled += 1;
            }
        }
        _ => count.invalid_or_conflicting_flag += 1,
    }
}

#[test]
fn authored_map_counts_never_promote_templates_or_missing_flags_to_active() {
    fn row(fields: &[(&str, KvValue)]) -> KvValue {
        KvValue::Object(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }
    let mut m = BTreeMap::new();
    let class = || ("classname", KvValue::String("env_fog_controller".into()));
    for fields in [
        vec![class()],
        vec![class(), ("StartDisabled", KvValue::Bool(true))],
        vec![class(), ("startdisabled", KvValue::Bool(false))],
        vec![class(), ("startdisabled", KvValue::UInt(0))],
        vec![
            class(),
            ("StartDisabled", KvValue::Int(1)),
            ("startdisabled", KvValue::Bool(true)),
        ],
        vec![class(), ("StartDisabled", KvValue::Int(2))],
        vec![class(), ("startdisabled", KvValue::String("0".into()))],
        vec![
            class(),
            ("StartDisabled", KvValue::Bool(true)),
            ("startdisabled", KvValue::Bool(false)),
        ],
        vec![class(), ("_template_lump_ent_index", KvValue::Int(0))],
    ] {
        observe(&row(&fields), &mut m);
    }
    let n = &m["env_fog_controller"];
    assert_eq!(
        (
            n.authored,
            n.template,
            n.explicitly_disabled,
            n.explicitly_not_disabled,
            n.missing_flag,
            n.invalid_or_conflicting_flag,
        ),
        (8, 1, 2, 2, 1, 3),
    );
}

#[test]
fn post_processing_volume_is_counted_without_inheriting_nested_flags() {
    let v = KvValue::Object(
        [
            (
                "classname".into(),
                KvValue::String("post_processing_volume".into()),
            ),
            ("enableexposure".into(), KvValue::Bool(true)),
            (
                "nested".into(),
                KvValue::Object([("StartDisabled".into(), KvValue::Bool(true))].into()),
            ),
        ]
        .into(),
    );
    let mut counts = BTreeMap::new();
    observe(&v, &mut counts);
    let entry = &counts["post_processing_volume"];
    assert_eq!(
        (
            entry.authored,
            entry.missing_flag,
            entry.explicitly_disabled,
            entry.explicitly_not_disabled
        ),
        (1, 1, 0, 0),
    );
}

fn postprocess_asset_ref(value: &KvValue) -> Option<String> {
    let path = value.as_string()?;
    if path.len() > 256 {
        return None;
    }
    let mut path = path.replace('\\', "/").to_ascii_lowercase();
    if path.split('/').any(|part| {
        part.is_empty()
            || matches!(part, "." | "..")
            || !part.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-' | b'.')
            })
    }) {
        return None;
    }
    // Resource type from InfoForResourceTypeCPostProcessingResource.
    if path.ends_with(".vpost") {
        path.push_str("_c");
    }
    (path.ends_with(".vpost_c")).then_some(path)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum AuthoredFlag {
    Missing,
    Invalid,
    False,
    True,
}

fn authored_flag(value: Option<&KvValue>) -> AuthoredFlag {
    match (value.is_some(), value.and_then(decode_flag)) {
        (false, _) => AuthoredFlag::Missing,
        (true, None) => AuthoredFlag::Invalid,
        (_, Some(true)) => AuthoredFlag::True,
        (_, Some(false)) => AuthoredFlag::False,
    }
}

#[test]
fn postprocess_asset_names_never_guess_a_missing_extension_or_accept_an_external_path() {
    let name = |s: &str| postprocess_asset_ref(&KvValue::String(s.into()));
    assert_eq!(
        name(r"Materials\Lighting/Zone-A.VPOST").as_deref(),
        Some("materials/lighting/zone-a.vpost_c"),
    );
    for malformed in [
        "world/no_ext",
        "../secret.vpost",
        "/zone.vpost",
        "d:/zone.vpost",
        "materials//brief.vpost",
        "https://example.test/zone.vpost",
        "zone.vmat_c",
        "",
    ] {
        assert_eq!(name(malformed), None, "{malformed}");
    }
    assert_eq!(authored_flag(None), AuthoredFlag::Missing);
    assert_eq!(authored_flag(Some(&KvValue::Int(2))), AuthoredFlag::Invalid);
    assert_eq!(authored_flag(Some(&KvValue::Int(0))), AuthoredFlag::False);
    assert_eq!(
        authored_flag(Some(&KvValue::Bool(true))),
        AuthoredFlag::True
    );
}

#[test]
#[ignore = "mounted Midtown 6913 DATA-only map lighting and status fixture"]
fn mounted_authoring_census_counts_map_volumes_and_static_fx_without_launching_client() {
    let (path, _) = midtown_vpk_paths().expect("installed Midtown");
    let archive = VpkArchive::open(&path).expect("open map tree");
    let mut counts = BTreeMap::new();
    let mut lumps = 0usize;
    let mut rows = 0usize;
    let mut missing_values = 0usize;
    let mut postprocess_placements = 0usize;
    let mut postprocess_setting_refs = 0usize;
    let mut postprocess_assets = BTreeMap::<String, usize>::new();
    let mut postprocess_unrecognized_refs = 0usize;
    let mut postprocess_flags = BTreeMap::new();
    for lump in archive
        .list_entries()
        .into_iter()
        .filter(|p| p.ends_with(".vents_c"))
    {
        let root = crate::vpk::read_kv3(&archive, &lump).expect("parse map entity lump DATA");
        lumps += 1;
        for row in root
            .get("m_entityKeyValues")
            .and_then(KvValue::as_array)
            .unwrap_or(&[])
        {
            rows += 1;
            let Some(values) = row.get("keyValues3Data").and_then(|v| v.get("values")) else {
                missing_values += 1;
                continue;
            };
            if values.get("_template_lump_ent_index").is_none()
                && values.get("classname").and_then(KvValue::as_string)
                    == Some("post_processing_volume")
            {
                postprocess_placements += 1;
                // Record presence of a settings reference; do not recurse into
                // the resource or interpret projection/exposure as active.
                let reference = values.get("postprocessing");
                if reference
                    .and_then(KvValue::as_string)
                    .is_some_and(|s| !s.is_empty())
                {
                    postprocess_setting_refs += 1;
                    if let Some(path) = reference.and_then(postprocess_asset_ref) {
                        *postprocess_assets.entry(path).or_default() += 1;
                    } else {
                        postprocess_unrecognized_refs += 1;
                    }
                }
                let pair = (
                    authored_flag(values.get("master")),
                    authored_flag(values.get("enableexposure")),
                );
                *postprocess_flags.entry(pair).or_insert(0usize) += 1;
            }
            observe(values, &mut counts);
        }
    }
    // Pinned mounted fixture: seeing rows at all cannot prove the classname
    // filter or flag decoder accepted a single relevant row.
    assert_eq!(
        (lumps, rows, missing_values),
        (11, 6_140, 0),
        "Midtown 6913 fixture"
    );
    for (class, authored, disabled, not_disabled, missing) in [
        ("env_combined_light_probe_volume", 174, 0, 174, 0),
        ("env_volumetric_fog_volume", 127, 0, 127, 0),
        ("env_fog_controller", 2, 0, 0, 2),
        ("env_sky", 2, 1, 1, 0),
        ("info_particle_system", 281, 0, 0, 281),
        ("light_omni2", 2_008, 0, 0, 2_008),
    ] {
        let n = counts
            .get(class)
            .unwrap_or_else(|| panic!("missing class {class}"));
        assert_eq!(
            (
                n.authored,
                n.template,
                n.explicitly_disabled,
                n.explicitly_not_disabled,
                n.missing_flag,
                n.invalid_or_conflicting_flag
            ),
            (authored, 0, disabled, not_disabled, missing, 0),
            "Midtown 6913 {class}"
        );
    }
    assert!(counts.values().all(|n| n.authored
        == n.explicitly_disabled
            + n.explicitly_not_disabled
            + n.missing_flag
            + n.invalid_or_conflicting_flag));
    assert_eq!(
        counts
            .get("post_processing_volume")
            .map_or(0, |row| row.authored),
        postprocess_placements,
        "outer post_processing_volume rows must reach the class census",
    );
    eprintln!(
        "[MAP_POSTPROCESS_AUTHORING] placements={postprocess_placements} settings_refs={postprocess_setting_refs}"
    );
    // Pinned observation of outer placements and references, never active layers.
    assert_eq!((postprocess_placements, postprocess_setting_refs), (5, 5));
    assert_eq!(
        postprocess_assets.values().sum::<usize>() + postprocess_unrecognized_refs,
        postprocess_setting_refs,
    );
    assert_eq!(
        postprocess_flags.values().sum::<usize>(),
        postprocess_placements
    );
    eprintln!(
        "[MAP_POSTPROCESS_REFS] assets={postprocess_assets:?} unrecognized_refs={postprocess_unrecognized_refs} authored_master_exposure={postprocess_flags:?}"
    );
    eprintln!(
        "[MAP_ENV_AUTHORING] lumps={lumps} rows={rows} missing_values={missing_values} classes={counts:?}"
    );
}
