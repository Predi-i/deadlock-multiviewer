use anyhow::{bail, Context as _, Result};
use haste::{
    demofile::DemoFile,
    entities::{fkey_from_path, DeltaHeader, Entity},
    fxhash,
    parser::{Context, Parser, Visitor},
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

const MODEL: u64 = fkey_from_path(&[
    "CBodyComponent",
    "m_skeletonInstance",
    "m_modelState",
    "m_hModel",
]);
const SCALE: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_flScale"]);
const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
const SEQUENCE: u64 = fkey_from_path(&["m_baseLayer", "m_hSequence"]);

#[derive(Default)]
struct Audit(BTreeMap<(String, Option<u64>, Option<u32>), Observation>);

#[derive(Default, Serialize)]
struct Observation {
    enters: usize,
    updates: usize,
    deletes: usize,
    scale_samples: BTreeMap<String, usize>,
    sequences: BTreeMap<i32, usize>,
}

impl Visitor for &mut Audit {
    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        let Some(name) = [
            "CNPC_Trooper",
            "CNPC_TrooperNeutral",
            "CNPC_TrooperBoss",
            "CNPC_Boss_Tier2",
            "CNPC_Boss_Tier3",
            "CNPC_Boss_Tier3Core",
            "CNPC_MidBoss",
            "CCitadel_BreakableProp",
        ]
        .into_iter()
        .find(|name| entity.serializer_name_heq(fxhash::hash_bytes(name.as_bytes()))) else {
            return Ok(());
        };
        let key = (
            name.to_string(),
            entity.get_value::<u64>(&MODEL),
            entity.get_value::<u32>(&SUBCLASS),
        );
        let obs = self.0.entry(key).or_default();
        match delta {
            DeltaHeader::CREATE => obs.enters += 1,
            DeltaHeader::DELETE => obs.deletes += 1,
            _ => obs.updates += 1,
        }
        if let Some(scale) = entity.get_value::<f32>(&SCALE) {
            *obs.scale_samples.entry(format!("{scale:.5}")).or_default() += 1;
        }
        if let Some(sequence) = entity.get_value::<i32>(&SEQUENCE) {
            *obs.sequences.entry(sequence).or_default() += 1;
        }
        Ok(())
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [input, output] = args else {
        bail!("Usage: audit-world <replay.dem|broadcast.bin> <report.json>");
    };
    let reader = BufReader::new(File::open(input).with_context(|| format!("Opening {input}"))?);
    let mut audit = Audit::default();
    match Path::new(input).extension().and_then(|ext| ext.to_str()) {
        Some("bin") => {
            Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut audit)?
                .run_to_end()?
        }
        Some("dem") => {
            Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut audit)?
                .run_to_end()?
        }
        _ => bail!("Expected a .bin or .dem recording"),
    }
    let result: Vec<_> = audit
        .0
        .into_iter()
        .map(|((class, model, subclass), observation)| {
            serde_json::json!({
                "class": class,
                "model": model.map(|id| format!("{id:016x}")),
                "subclass": subclass,
                "observation": observation,
            })
        })
        .collect();
    serde_json::to_writer_pretty(File::create_new(output)?, &result)?;
    Ok(())
}
