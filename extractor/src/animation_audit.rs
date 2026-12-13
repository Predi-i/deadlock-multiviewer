use crate::audit_coverage::AuditCoverage;
use anyhow::{bail, Context as _, Result};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{fkey_from_path, DeltaHeader, Entity},
    fieldvalue::FieldValue,
    fxhash,
    parser::{Context, Parser, Visitor},
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, BufWriter, Write},
    ops::RangeInclusive,
    path::Path,
};

const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");

const fn controller_key(field: &str) -> u64 {
    fkey_from_path(&["CBodyComponent", "m_animationController", field])
}

const ALGORITHM: u64 = controller_key("m_nAnimationAlgorithm");
const VERSION: u64 = controller_key("m_nSerializePoseRecipeVersionAG2");
const GRAPH: u64 = controller_key("m_primaryGraphId");
const SLOTS: u64 = controller_key("m_SerializePoseRecipeAG2Slots");
const ACTIVE_SLOT: u64 = controller_key("m_nSerializePoseRecipeAG2ActiveSlot");
const DYNAMIC: u64 = controller_key("m_SerializePoseRecipeAG2Dynamic");
const GRAPH_ITERATION: u64 = controller_key("m_nServerGraphInstanceIteration");
const SERIALIZATION_ITERATION: u64 = controller_key("m_nServerSerializationContextIteration");
const EXTERNAL_GRAPHS: u64 = controller_key("m_vecExternalGraphIds");
const EXTERNAL_CLIPS: u64 = controller_key("m_vecExternalClipIds");
const TOPOLOGY: u64 = fxhash::hash_bytes(b"m_topology");

fn array_element(key: u64, index: u32) -> u64 {
    fxhash::add_u64_to_hash(key, fxhash::add_u64_to_hash(0, u64::from(index)))
}

fn resource_ids(entity: &Entity, array: u64) -> Option<Vec<String>> {
    let len = entity.get_value::<u32>(&array)?;
    (0..len)
        .map(|index| {
            entity
                .get_value::<u64>(&array_element(array, index))
                .map(|id| format!("{id:016x}"))
        })
        .collect()
}

#[derive(PartialEq, Serialize)]
struct Recipe {
    algorithm: u32,
    version: i32,
    graph_id: String,
    graph_iteration: Option<i32>,
    serialization_iteration: Option<i32>,
    external_graph_ids: Option<Vec<String>>,
    external_clip_ids: Option<Vec<String>>,
    active_slot: u32,
    topology: Box<[u8]>,
    dynamic: Vec<u8>,
}

impl Recipe {
    fn read(entity: &Entity) -> Option<Self> {
        let version = entity.get_value::<i32>(&VERSION).filter(|&n| n > 0)?;
        let graph_id = entity.get_value::<u64>(&GRAPH).filter(|&id| id != 0)?;
        let active_slot = entity.get_value::<u32>(&ACTIVE_SLOT)?;
        let slots = entity.get_value::<u32>(&SLOTS)?;
        if active_slot >= slots {
            return None;
        }
        let topology_key = fxhash::add_u64_to_hash(array_element(SLOTS, active_slot), TOPOLOGY);
        let (_, FieldValue::BinaryBlock(topology)) =
            entity.iter().find(|&(key, _)| *key == topology_key)?
        else {
            return None;
        };
        let len = entity.get_value::<u32>(&DYNAMIC)?;
        let dynamic: Vec<u8> = (0..len)
            .map(|index| entity.get_value::<u8>(&array_element(DYNAMIC, index)))
            .collect::<Option<_>>()?;
        if dynamic.is_empty() || topology.is_empty() {
            return None;
        }
        Some(Self {
            algorithm: entity.get_value(&ALGORITHM)?,
            version,
            graph_id: format!("{graph_id:016x}"),
            graph_iteration: entity.get_value(&GRAPH_ITERATION),
            serialization_iteration: entity.get_value(&SERIALIZATION_ITERATION),
            external_graph_ids: resource_ids(entity, EXTERNAL_GRAPHS),
            external_clip_ids: resource_ids(entity, EXTERNAL_CLIPS),
            active_slot,
            topology: topology.clone(),
            dynamic,
        })
    }
}

#[derive(Serialize)]
struct Sample<'a> {
    tick: i32,
    pawn: i32,
    serial: u32,
    #[serde(flatten)]
    recipe: &'a Recipe,
}

struct Audit {
    coverage: AuditCoverage,
    writer: BufWriter<File>,
    ticks: RangeInclusive<i32>,
    pending: BTreeSet<i32>,
    last: BTreeMap<i32, (u32, Recipe)>,
    samples: usize,
    incomplete: usize,
}

impl Visitor for &mut Audit {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
        self.coverage.observe(header);
        Ok(())
    }

    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if entity.serializer_name_heq(PAWN) {
            if delta == DeltaHeader::DELETE {
                self.pending.remove(&entity.index());
                self.last.remove(&entity.index());
            } else {
                self.pending.insert(entity.index());
            }
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, _: &Context, index: i32) -> Result<()> {
        self.pending.remove(&index);
        self.last.remove(&index);
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        if !self.ticks.contains(&ctx.tick()) {
            self.pending.clear();
            return Ok(());
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        for pawn in std::mem::take(&mut self.pending) {
            let Some(entity) = entities.get(&pawn) else {
                continue;
            };
            let Some(recipe) = Recipe::read(entity) else {
                self.last.remove(&pawn);
                self.incomplete += 1;
                continue;
            };
            let serial = entity.serial();
            if self
                .last
                .get(&pawn)
                .is_some_and(|(previous_serial, previous)| {
                    *previous_serial == serial && previous == &recipe
                })
            {
                continue;
            }
            serde_json::to_writer(
                &mut self.writer,
                &Sample {
                    tick: ctx.tick(),
                    pawn,
                    serial,
                    recipe: &recipe,
                },
            )?;
            self.writer.write_all(b"\n")?;
            self.last.insert(pawn, (serial, recipe));
            self.samples += 1;
        }
        Ok(())
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let (input, output, ticks) = match args {
        [input, output] => (input, output, i32::MIN..=i32::MAX),
        [input, output, first, last] => {
            let first = first.parse().context("Invalid first tick")?;
            let last = last.parse().context("Invalid last tick")?;
            if first > last {
                bail!("First tick must be at or before last tick");
            }
            (input, output, first..=last)
        }
        _ => bail!(
            "Usage: audit-animation <replay.dem|broadcast.bin> <trace.ndjson> [first_tick last_tick]"
        ),
    };
    let extension = Path::new(input).extension().and_then(|ext| ext.to_str());
    if !matches!(extension, Some("bin" | "dem")) {
        bail!("Expected a .bin or .dem recording");
    }
    let reader = BufReader::new(File::open(input).with_context(|| format!("Opening {input}"))?);
    let mut audit = Audit {
        coverage: AuditCoverage::default(),
        writer: BufWriter::new(File::create_new(output)?),
        ticks,
        pending: BTreeSet::new(),
        last: BTreeMap::new(),
        samples: 0,
        incomplete: 0,
    };
    if extension == Some("bin") {
        Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut audit)?
            .run_to_end()?;
    } else {
        Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut audit)?
            .run_to_end()?;
    }
    audit.writer.flush()?;
    eprintln!(
        "Wrote {} changed pose recipes to {output} ({} pawn updates without a complete recipe)",
        audit.samples, audit.incomplete
    );
    audit.coverage.emit("audit-animation")
}
