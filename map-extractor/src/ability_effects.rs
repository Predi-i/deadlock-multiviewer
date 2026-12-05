use crate::source2_resource::resource_id;
use anyhow::{Context, Result, ensure};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) const ABILITIES: &str = "scripts/abilities.vdata_c";

type References = BTreeSet<(String, String)>;

pub(super) fn data(archive: &VpkArchive, path: &str) -> Result<KvValue> {
    let resource = Resource::parse(archive.extract_entry(path)?)?;
    Ok(kv3::parse(
        resource.block_bytes("DATA").context("missing DATA block")?,
    )?)
}

pub(super) fn visit(value: &KvValue, path: &str, inspect: &mut impl FnMut(&str, &KvValue)) {
    inspect(path, value);
    match value {
        KvValue::Object(entries) => {
            for (key, value) in entries {
                let path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                visit(value, &path, inspect);
            }
        }
        KvValue::Array(entries) => {
            for (index, value) in entries.iter().enumerate() {
                visit(value, &format!("{path}[{index}]"), inspect);
            }
        }
        _ => {}
    }
}

fn asset_name(value: &KvValue) -> Option<String> {
    let path = value.as_string()?.replace('\\', "/").to_ascii_lowercase();
    let path = path.strip_suffix("_c").unwrap_or(&path);
    let (folder, _) = path.split_once('/')?;
    let extension = path.rsplit_once('.')?.1;
    (matches!(folder, "particles" | "materials" | "models")
        && matches!(extension, "vpcf" | "vmat" | "vtex" | "vmdl" | "vsnap"))
    .then(|| path.to_owned())
}

pub(super) fn effect_fields(value: &KvValue) -> References {
    let mut references = BTreeSet::new();
    visit(value, "", &mut |field, value| {
        if let Some(asset) = asset_name(value) {
            references.insert((field.to_owned(), asset));
        }
    });
    references
}

fn properties(ability: &KvValue) {
    visit(ability, "", &mut |field, value| {
        if (field.ends_with(".m_strValue")
            && (field.contains("Radius") || field.contains("Duration")))
            || field.ends_with(".m_eSpecificStatScaleType")
            || field.ends_with(".m_flSpeed")
            || field.ends_with(".m_nBehaviors")
            || field.ends_with(".m_strAbilityPropertyUpgradeRequired")
        {
            println!("  {field} = {value:?}");
        }
        if let (Some(property), Some(bonus)) = (
            value.get("m_strPropertyName").and_then(KvValue::as_string),
            value.get("m_strBonus"),
        ) {
            println!("  {field} upgrades {property} by {bonus:?}");
        }
    });
}

#[derive(Default)]
struct Inventory {
    operators: BTreeMap<String, usize>,
    visited: BTreeSet<String>,
    unreadable: BTreeMap<String, String>,
}

impl Inventory {
    fn inspect(&mut self, archive: &VpkArchive, roots: References, detailed: bool) {
        let mut pending = roots;
        // Each asset is parsed once even if multiple abilities share its child effects.
        while let Some((_, asset)) = pending.pop_first() {
            if !self.visited.insert(asset.clone()) {
                continue;
            }
            if !(asset.ends_with(".vpcf") || asset.ends_with(".vmat")) {
                continue;
            }
            let resource = match data(archive, &format!("{asset}_c")) {
                Ok(resource) => resource,
                Err(error) => {
                    self.unreadable.insert(asset, format!("{error:#}"));
                    continue;
                }
            };
            if detailed {
                println!("{asset}  {:#018x}", resource_id(&asset));
            }
            visit(&resource, "", &mut |field, value| {
                if let Some(class) = field
                    .ends_with("._class")
                    .then(|| value.as_string())
                    .flatten()
                {
                    *self.operators.entry(class.to_owned()).or_default() += 1;
                }
                let key = field.rsplit('.').next().unwrap_or(field);
                if detailed
                    && key.starts_with("m_")
                    && key.contains("ControlPoint")
                    && let Some(point) = value.as_i64()
                {
                    println!("  {field} = {point}");
                }
            });
            let references = effect_fields(&resource);
            if detailed {
                for (field, child) in &references {
                    println!("  {field} -> {child}");
                }
            }
            pending.extend(references);
        }
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let (archive, selected) = args
        .split_first()
        .context("Usage: inventory-ability-effects <pak01_dir.vpk> [ability_name ...]")?;
    let archive = VpkArchive::open(Path::new(archive))?;
    let resource = data(&archive, ABILITIES).context("reading ability definitions")?;
    let KvValue::Object(definitions) = &resource else {
        anyhow::bail!("ability definitions must be a KV3 object");
    };
    for name in selected {
        ensure!(
            definitions.contains_key(name),
            "ability {name} was not found"
        );
    }
    let detailed = !selected.is_empty();
    let mut roots = References::new();
    let mut abilities = 0;
    let mut with_assets = 0;
    for (name, value) in definitions {
        let included = if detailed {
            selected.contains(name)
        } else {
            name.starts_with("ability_")
        };
        if !included {
            continue;
        }
        abilities += 1;
        let references = effect_fields(value);
        with_assets += usize::from(!references.is_empty());
        if detailed {
            println!("{name}");
            properties(value);
            for (field, asset) in &references {
                println!("  {field} -> {asset}");
            }
        }
        roots.extend(references);
    }
    let mut inventory = Inventory::default();
    inventory.inspect(&archive, roots, detailed);
    println!("{abilities} ability definitions, {with_assets} with direct asset references");
    println!(
        "{} distinct referenced assets, {} unreadable particle or material definitions",
        inventory.visited.len(),
        inventory.unreadable.len()
    );
    for (asset, error) in &inventory.unreadable {
        println!("  unavailable {asset}: {error}");
    }
    let mut classes: Vec<_> = inventory.operators.iter().collect();
    classes.sort_by_key(|(name, count)| (std::cmp::Reverse(**count), *name));
    for (name, count) in classes {
        println!("{count:6} {name}");
    }
    Ok(())
}
