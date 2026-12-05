use super::{Archive, rerl, visual_asset};
use crate::ability_effects;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

fn json_data(value: &KvValue) -> Value {
    match value {
        KvValue::Null => Value::Null,
        KvValue::Bool(value) => json!(value),
        KvValue::Int(value) => json!(value),
        KvValue::UInt(value) => json!(value),
        KvValue::Float(value) if !value.is_finite() => json!({"float": value.to_string()}),
        KvValue::Float(value) => json!(value),
        KvValue::String(value) => json!(value),
        KvValue::Binary(bytes) => json!({"bytes": bytes}),
        KvValue::Array(items) => Value::Array(items.iter().map(json_data).collect()),
        KvValue::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), json_data(value)))
                .collect(),
        ),
    }
}

#[derive(Default)]
pub(super) struct Graph {
    pub(super) assets: BTreeMap<String, Value>,
    pub(super) missing: BTreeSet<String>,
    pub(super) incomplete: BTreeMap<String, Vec<String>>,
    pub(super) operator_assets: BTreeMap<String, usize>,
}

impl Graph {
    pub(super) fn collect(
        &mut self,
        archives: &[Archive],
        roots: BTreeSet<String>,
        destination: Option<&Path>,
    ) -> Result<()> {
        let mut pending = roots;
        while let Some(path) = pending.pop_first() {
            if self.assets.contains_key(&path) || self.missing.contains(&path) {
                continue;
            }
            let compiled = format!("{path}_c");
            let Some((source, archive)) = archives
                .iter()
                .enumerate()
                .find(|(_, archive)| archive.vpk.contains_entry(&compiled))
            else {
                self.missing.insert(path);
                continue;
            };
            // Textures complete the visual dependency walk. A report only needs to
            // verify that their archive entries exist, without loading the mip data.
            let unread = || {
                json!({
                    "archive": source,
                    "bytes": null,
                    "references": [],
                    "preview_references": [],
                    "classes": [],
                    "control_points": [],
                })
            };
            if destination.is_none() && path.ends_with(".vtex") {
                self.assets.insert(path, unread());
                continue;
            }
            let bytes = match archive.vpk.extract_entry(&compiled) {
                Ok(bytes) => bytes,
                Err(error) if destination.is_none() => {
                    self.issue(
                        &path,
                        format!("Reading {compiled} from archive {source}: {error:#}"),
                    );
                    self.assets.insert(path, unread());
                    continue;
                }
                Err(error) => return Err(error).with_context(|| format!("Reading {compiled}")),
            };
            if let Some(directory) = destination {
                let output = directory.join(&compiled);
                fs::create_dir_all(output.parent().expect("resource has a directory"))?;
                fs::write(output, &bytes)?;
            }
            let size = bytes.len();
            let mut dependencies = BTreeSet::<(String, String)>::new();
            let mut preview_references = BTreeSet::<(String, String)>::new();
            let mut classes = BTreeSet::<String>::new();
            let mut inputs = BTreeSet::<(String, i64)>::new();
            match Resource::parse(bytes) {
                Ok(resource) => {
                    if let Some(block) = resource.block_bytes("RERL") {
                        match rerl::names(block) {
                            Ok(names) => dependencies.extend(
                                names
                                    .into_iter()
                                    .filter_map(visual_asset)
                                    .map(|name| ("RERL".to_owned(), name)),
                            ),
                            Err(error) => self.issue(&path, format!("RERL: {error:#}")),
                        }
                    }
                    if path.ends_with(".vpcf") || path.ends_with(".vmat") {
                        let data = resource
                            .block_bytes("DATA")
                            .context("missing DATA block")
                            .and_then(|block| Ok(kv3::parse(block)?));
                        match data {
                            Ok(data) => {
                                if let Some(directory) = destination {
                                    let output = directory.join(format!("{path}.json"));
                                    let mut writer = BufWriter::new(File::create(output)?);
                                    serde_json::to_writer(&mut writer, &json_data(&data))?;
                                    writer.flush()?;
                                }
                                ability_effects::visit(&data, "", &mut |field, value| {
                                    if let Some(name) = value.as_string().and_then(visual_asset) {
                                        // Control-point editor previews can name a whole hero model.
                                        // They are metadata for previewing a particle in isolation.
                                        let references = if field
                                            .split('.')
                                            .any(|key| key == "m_previewState")
                                        {
                                            &mut preview_references
                                        } else {
                                            &mut dependencies
                                        };
                                        references.insert((field.to_owned(), name));
                                    }
                                    if !path.ends_with(".vpcf") {
                                        return;
                                    }
                                    if let Some(class) = field
                                        .ends_with("._class")
                                        .then(|| value.as_string())
                                        .flatten()
                                    {
                                        classes.insert(class.to_owned());
                                    }
                                    if let Some(point) = field
                                        .rsplit('.')
                                        .next()
                                        .is_some_and(|key| key.contains("ControlPoint"))
                                        .then(|| value.as_i64())
                                        .flatten()
                                    {
                                        inputs.insert((field.to_owned(), point));
                                    }
                                });
                            }
                            Err(error) => self.issue(&path, format!("DATA: {error:#}")),
                        }
                    }
                }
                Err(error) => self.issue(&path, format!("Resource header: {error:#}")),
            }
            for class in &classes {
                *self.operator_assets.entry(class.clone()).or_default() += 1;
            }
            pending.extend(dependencies.iter().map(|(_, asset)| asset.clone()));
            self.assets.insert(
                path,
                json!({
                    "archive": source,
                    "bytes": size,
                    "references": dependencies,
                    "preview_references": preview_references,
                    "classes": classes,
                    "control_points": inputs,
                }),
            );
        }
        Ok(())
    }

    fn issue(&mut self, path: &str, message: String) {
        self.incomplete
            .entry(path.to_owned())
            .or_default()
            .push(message);
    }
}
