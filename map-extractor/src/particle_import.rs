mod graph;
mod rerl;

use graph::Graph;

use crate::{ability_effects, source2_resource::resource_id};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use source2_model::{kv3::KvValue, vpk_extract::VpkArchive};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

const USAGE: &str = "Usage: import-particle-effects <game.vpk> <observations.json> <new-output-dir> \
    [--archive map.vpk]... [--definition name]... [--all-definitions] [--all-particle-assets] \
    [--extract particle.vpcf]... [--extract-all]";

struct Archive {
    path: PathBuf,
    vpk: VpkArchive,
}

impl Archive {
    fn open(path: &str) -> Result<Self> {
        Ok(Self {
            path: path.into(),
            vpk: VpkArchive::open(Path::new(path))?,
        })
    }
}

fn visual_asset(name: &str) -> Option<String> {
    let path = name.replace('\\', "/").to_ascii_lowercase();
    let path = path.strip_suffix("_c").unwrap_or(&path);
    let (stem, extension) = path.rsplit_once('.')?;
    let safe_path = path.split('/').all(|segment| {
        !segment.is_empty()
            && !segment.ends_with(['.', ' '])
            && !segment
                .chars()
                .any(|c| matches!(c, ':' | '?' | '*' | '<' | '>' | '|' | '"') || c.is_control())
    });
    (safe_path
        && stem.contains('/')
        && matches!(
            extension,
            "vpcf"
                | "vmat"
                | "vtex"
                | "vmdl"
                | "vsnap"
                | "vmesh"
                | "vagrp"
                | "vanim"
                | "vseq"
                | "vsnd"
        ))
    .then(|| path.to_owned())
}

fn catalog(archives: &[Archive]) -> BTreeMap<String, BTreeSet<String>> {
    let mut ids = BTreeMap::<_, BTreeSet<_>>::new();
    for archive in archives {
        for entry in archive
            .vpk
            .list_entries()
            .into_iter()
            .filter(|entry| entry.ends_with(".vpcf_c"))
        {
            if let Some(path) = visual_asset(&entry) {
                ids.entry(format!("{:016x}", resource_id(&path)))
                    .or_default()
                    .insert(path);
            }
        }
    }
    ids
}

fn authored_roots(
    archive: &VpkArchive,
    selected: &BTreeSet<&str>,
    all_definitions: bool,
) -> Result<BTreeMap<String, Vec<Value>>> {
    let mut roots = BTreeMap::<_, Vec<_>>::new();
    if selected.is_empty() && !all_definitions {
        return Ok(roots);
    }
    let KvValue::Object(definitions) = ability_effects::data(archive, ability_effects::ABILITIES)?
    else {
        bail!("ability and item definitions must be a KV3 object");
    };
    for &name in selected {
        if !definitions.contains_key(name) {
            bail!("Definition {name} was not found");
        }
    }
    for (name, definition) in &definitions {
        if !all_definitions && !selected.contains(name.as_str()) {
            continue;
        }
        for (field, asset) in ability_effects::effect_fields(definition) {
            if let Some(asset) = visual_asset(&asset).filter(|path| path.ends_with(".vpcf")) {
                roots
                    .entry(asset)
                    .or_default()
                    .push(json!({"definition": name, "field": field}));
            }
        }
    }
    Ok(roots)
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [base, observations, output, rest @ ..] = args else {
        bail!("{USAGE}");
    };
    let mut archives = vec![Archive::open(base)?];
    let mut selected = BTreeSet::new();
    let mut extracted_roots = BTreeSet::new();
    let mut extract_all = false;
    let mut all_definitions = false;
    let mut all_particle_assets = false;
    let mut options = rest.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--archive" => archives.push(Archive::open(options.next().context(USAGE)?)?),
            "--definition" => {
                selected.insert(options.next().context(USAGE)?.as_str());
            }
            "--all-definitions" => all_definitions = true,
            "--all-particle-assets" => all_particle_assets = true,
            "--extract" => {
                let path = options.next().context(USAGE)?;
                extracted_roots.insert(
                    visual_asset(path)
                        .filter(|path| path.ends_with(".vpcf"))
                        .with_context(|| format!("Expected a particle path, got {path}"))?,
                );
            }
            "--extract-all" => extract_all = true,
            _ => bail!("Unknown option {option}. {USAGE}"),
        }
    }

    let audit: Value = serde_json::from_reader(BufReader::new(File::open(observations)?))?;
    let resources = audit
        .get("resources")
        .and_then(Value::as_object)
        .context("Missing resources in particle audit")?;
    let catalog = catalog(&archives);
    let definitions = authored_roots(&archives[0].vpk, &selected, all_definitions)?;
    let mut roots: BTreeSet<_> = definitions.keys().cloned().collect();
    let mut observed = BTreeMap::new();
    let mut unresolved = BTreeMap::new();
    let mut replay_references = BTreeMap::new();
    for (id, evidence) in resources {
        let matching = catalog
            .get(id)
            .filter(|paths| paths.len() == 1)
            .and_then(|paths| paths.first());
        if let Some(path) = matching {
            roots.insert(path.clone());
            let references: BTreeSet<_> = evidence["runtime_assets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(visual_asset)
                .collect();
            replay_references.insert(path, references);
            observed.insert(path, json!({"id": id, "evidence": evidence}));
        } else {
            unresolved.insert(
                id,
                json!({"candidates": catalog.get(id), "evidence": evidence}),
            );
        }
    }
    for path in &extracted_roots {
        let compiled = format!("{path}_c");
        if !archives
            .iter()
            .any(|archive| archive.vpk.contains_entry(&compiled))
        {
            bail!("Requested particle {path} is absent from the archives");
        }
    }
    if extract_all {
        extracted_roots.extend(roots.iter().cloned());
    }
    let mut to_extract = extracted_roots.clone();
    for (path, references) in replay_references {
        if extracted_roots.contains(path) {
            to_extract.extend(references.iter().cloned());
        }
        roots.extend(references);
    }

    let destination = Path::new(output);
    fs::create_dir(destination)
        .with_context(|| format!("Creating a new package directory at {output}"))?;
    let compiled = destination.join("compiled");
    let mut graph = Graph::default();
    graph.collect(&archives, to_extract, Some(compiled.as_path()))?;
    let extracted_files = graph.assets.len();
    if all_particle_assets {
        roots.extend(catalog.values().flatten().cloned());
    }
    graph.collect(&archives, roots, None)?;
    let sources: Vec<_> = archives
        .iter()
        .map(|archive| archive.path.file_name())
        .collect();
    let manifest = json!({
        "archives": sources,
        "extracted_roots": extracted_roots,
        "extracted_files": extracted_files,
        "catalog_paths": catalog.values().map(BTreeSet::len).sum::<usize>(),
        "particle_messages": audit["particle_messages"],
        "undecodable_messages": audit["undecodable_messages"],
        "creates_without_resource": audit["creates_without_resource"],
        "observed": observed,
        "authored_roots": definitions,
        "unresolved": unresolved,
        "assets": graph.assets,
        "missing_dependencies": graph.missing,
        "incomplete_dependencies": graph.incomplete,
        "operator_asset_counts": graph.operator_assets,
    });
    let mut writer = BufWriter::new(File::create(destination.join("manifest.json"))?);
    serde_json::to_writer_pretty(&mut writer, &manifest)?;
    writer.flush()?;
    println!(
        "{} observed resource IDs resolved, {} unresolved; {} dependencies present, {} missing",
        observed.len(),
        unresolved.len(),
        graph.assets.len(),
        graph.missing.len()
    );
    Ok(())
}
