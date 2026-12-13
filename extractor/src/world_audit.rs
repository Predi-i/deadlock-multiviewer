use crate::audit_coverage::AuditCoverage;
use crate::source2_projectiles::{particle_def, ProjectileClasses, NULL_MODEL};
use anyhow::{bail, Context as _, Result};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{fkey_from_path, DeltaHeader, Entity},
    fxhash,
    parser::{Context, Parser, Visitor},
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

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
struct Audit {
    coverage: AuditCoverage,
    observations: BTreeMap<(String, Option<u64>, Option<u32>), Observation>,
    projectiles: Option<ProjectileClasses>,
}

#[derive(Default, Serialize)]
struct Observation {
    enters: usize,
    updates: usize,
    deletes: usize,
    scale_samples: BTreeMap<String, usize>,
    sequences: BTreeMap<i32, usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    particle_defs: BTreeMap<String, usize>,
}

impl Visitor for &mut Audit {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.coverage.observe(header);
        if let Some(classes) = &mut self.projectiles {
            classes.read_command(header, data)?;
        }
        Ok(())
    }

    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        let name = if let Some(classes) = &self.projectiles {
            classes.class(entity)
        } else {
            [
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
            .find(|name| entity.serializer_name_heq(fxhash::hash_bytes(name.as_bytes())))
        };
        let Some(name) = name else {
            return Ok(());
        };
        let key = (
            name.to_string(),
            entity
                .get_value::<u64>(&MODEL)
                .filter(|&id| self.projectiles.is_none() || id != NULL_MODEL),
            entity.get_value::<u32>(&SUBCLASS),
        );
        let obs = self.observations.entry(key).or_default();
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
        if let Some(id) = self.projectiles.as_ref().and_then(|_| particle_def(entity)) {
            *obs.particle_defs.entry(format!("{id:016x}")).or_default() += 1;
        }
        Ok(())
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [input, output] = args else {
        bail!("Usage: audit-world <replay.dem|broadcast.bin> <report.json>");
    };
    let mut audit = Audit::default();
    scan(input, &mut audit)?;
    write("audit-world", output, audit)
}

pub(super) fn projectiles(args: &[String]) -> Result<()> {
    let [output, inputs @ ..] = args else {
        bail!("Usage: audit-projectiles <report.json> <replay.dem|broadcast.bin> [...]");
    };
    anyhow::ensure!(!inputs.is_empty(), "Provide at least one recording");
    AuditCoverage::require_single_input(inputs.len())?;
    let mut audit = Audit {
        projectiles: Some(ProjectileClasses::default()),
        ..Audit::default()
    };
    for input in inputs {
        scan(input, &mut audit)?;
    }
    write("audit-projectiles", output, audit)
}

fn scan(input: &str, audit: &mut Audit) -> Result<()> {
    // Network class numbers are local to each stream, even in a combined report.
    if let Some(classes) = &mut audit.projectiles {
        *classes = ProjectileClasses::default();
    }
    let reader = BufReader::new(File::open(input).with_context(|| format!("Opening {input}"))?);
    match Path::new(input).extension().and_then(|ext| ext.to_str()) {
        Some("bin") => {
            Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), audit)?
                .run_to_end()?
        }
        Some("dem") => Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, audit)?
            .run_to_end()?,
        _ => bail!("Expected a .bin or .dem recording"),
    }
    Ok(())
}

fn write(stage: &str, output: &str, audit: Audit) -> Result<()> {
    let result: Vec<_> = audit
        .observations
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
    let mut writer = BufWriter::new(File::create_new(output)?);
    serde_json::to_writer_pretty(&mut writer, &result)?;
    writer.flush()?;
    audit.coverage.emit(stage)
}
