//! Mounted Core and Midtown inventory to complement the Citadel audit.
use super::{KvValue, enabled_items};
use crate::vpk::{midtown_vpk_paths, normalize_canonical, read_kv3, shared_core_pak01};
use anyhow::{Context, Result};
use serde_json::json;
use source2_model::vpk_extract::VpkArchive;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
};

#[test]
#[ignore = "read only exact mounted Core particle definitions and Midtown directory"]
fn mounted_auxiliary_graph_inventory() -> Result<()> {
    let core = shared_core_pak01().context("missing Core archive")?;
    let (map, _) = midtown_vpk_paths()?;
    let map = VpkArchive::open(&map)?;
    let dest = std::env::var_os("DM_A05_MOUNTED_AUX").context("DM_A05_MOUNTED_AUX")?;
    let mut out = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(dest)?);
    let mut counts = Vec::new();
    for (name, archive) in [("core", core.as_ref()), ("map", &map)] {
        let mut entries: Vec<_> = archive
            .list_entries()
            .into_iter()
            .filter(|p| p.ends_with(".vpcf_c"))
            .collect();
        entries.sort_unstable();
        counts.push((name, entries.len()));
        for path in entries {
            let kv = read_kv3(archive, &path).with_context(|| format!("{name}:{path}"))?;
            let key = normalize_canonical(&path);
            let operations: Vec<_> = [
                "m_PreEmissionOperators",
                "m_Emitters",
                "m_Initializers",
                "m_Operators",
                "m_ForceGenerators",
                "m_Constraints",
                "m_Renderers",
            ]
            .into_iter()
            .flat_map(|group| {
                enabled_items(&kv, group)
                    .into_iter()
                    .map(move |op| (group, op.get("_class").and_then(KvValue::as_string)))
            })
            .collect();
            let edges: Vec<_> = kv
                .get("m_Children")
                .and_then(KvValue::as_array)
                .into_iter()
                .flatten()
                .filter(|ch| ch.get("m_bDisableChild").and_then(KvValue::as_bool) != Some(true))
                .map(|ch| {
                    (
                        ch.get("m_ChildRef")
                            .and_then(KvValue::as_string)
                            .map(normalize_canonical),
                        ch.get("m_flDelay").and_then(super::kv_f32).unwrap_or(0.0),
                        ch.get("m_bEndCap")
                            .and_then(KvValue::as_bool)
                            .unwrap_or(false),
                    )
                })
                .collect();
            writeln!(
                out,
                "{}",
                json!({"mount":name, "key":key, "id":format!("{:016x}", crate::source2_resource::resource_id(&key)), "ops":operations, "edges":edges})
            )?;
        }
    }
    out.flush()?;
    println!("[A05_AUXILIARY_GRAPHS] {counts:?}");
    assert_eq!(counts, [("core", 57), ("map", 0)]);
    Ok(())
}
