//! Test-only E07 join of a saved success cue to the current source actor.
use crate::{
    ingest::source2::{
        demo_window::InspectionComplete,
        entities::{scene_model, signed, world_object_drawn},
        particles::{PARTICLE_MANAGER, ParticleMessage},
    },
    source2_resource::resource_id,
};
use anyhow::{Result, ensure};
use haste::{
    demofile::{DEMO_RECORD_BUFFER_SIZE, DemoFile},
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity, fkey_from_path},
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::common::EDemoCommands,
};
use prost::Message as _;
use std::{
    cell::Cell, fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    rc::Rc,
};

// Saved 141230379 FullPacket and exact archived PM index, not runtime recognition.
const BYTES: u64 = 32 * 1024 * 1024;
const FILE_LEN: u64 = 457_844_934;
const FROM: i32 = 30_721;
const THROUGH: i32 = 32_496;
const CUE: i32 = 32_358;
const PM_INDEX: u32 = 30_710;
const OWNER: u32 = 10_276_318;
const INDEX: i32 = (OWNER & 0x3fff) as i32;
const SINNER: u64 = fxhash::hash_bytes(b"CNPC_Neutral_SinnersSacrifice");
const SUCCESS: u64 = resource_id("particles/environment/sinners_sacrifice_bonus_round_success.vpcf");
const VAULT_STATE: u64 = fkey_from_path(&["m_iVaultState"]);
const GOLD_ON_HIT: u64 = fkey_from_path(&["m_nGoldToGiveOnDamage"]);
const HP: u64 = fkey_from_path(&["m_iHealth"]);
const LIFE_STATE: u64 = fkey_from_path(&["m_lifeState"]);

struct BudgetFile(File, Rc<Cell<u64>>);
impl Read for BudgetFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = (BYTES - self.1.get()) as usize;
        if remaining == 0 && !buf.is_empty() {
            return Err(io::Error::other("Sinner fixture physical read budget exhausted"));
        }
        let max = remaining.min(buf.len());
        let n = self.0.read(&mut buf[..max])?;
        self.1.set(self.1.get() + n as u64);
        Ok(n)
    }
}
impl Seek for BudgetFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Life { serial: u32, enter_tick: i32, generation: u32 }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Sample {
    life: Life,
    model: Option<u64>,
    class: u64,
    raw: [Option<i32>; 4],
    drawn: bool,
}

impl Sample {
    fn read(life: Life, ent: &Entity) -> Self {
        Self {
            life, model: scene_model(ent), class: ent.serializer().serializer_name.hash,
            raw: [VAULT_STATE, GOLD_ON_HIT, HP, LIFE_STATE].map(|key| signed(ent, key)),
            drawn: world_object_drawn(ent),
        }
    }
}

#[derive(Default)]
struct Probe {
    baseline: bool,
    logical: u64,
    era: u32,
    life: Option<Life>,
    samples: Vec<(i32, Sample)>,
    transitions: Vec<(i32, &'static str, Option<Life>)>,
    birth: Option<Sample>,
    rows: Vec<i32>,
    point: Option<[f32; 3]>,
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        // Reserve the fixed maximum one command can decompress to before
        // this callback, so even a rejected command cannot cross 32 MiB logical.
        self.logical += data.len() as u64;
        ensure!(self.logical <= BYTES - DEMO_RECORD_BUFFER_SIZE as u64,
            "Sinner fixture logical body budget exhausted");
        self.baseline |= header.tick == FROM && header.cmd == EDemoCommands::DemFullPacket;
        if header.tick > THROUGH {
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, ent: &Entity) -> Result<()> {
        if ctx.tick() < FROM || ent.index() != INDEX {
            return Ok(());
        }
        if delta == DeltaHeader::CREATE {
            self.era += 1;
            self.life = Some(Life { serial: ent.serial(), enter_tick: ctx.tick(), generation: self.era });
            self.transitions.push((ctx.tick(), "enter", self.life));
        } else if delta == DeltaHeader::DELETE {
            self.transitions.push((ctx.tick(), "delete", self.life.take()));
            return Ok(());
        }
        if let Some(life) = self.life.filter(|l| l.serial == ent.serial()) {
            let at = Sample::read(life, ent);
            if self.samples.last().is_none_or(|(_, last)| *last != at) {
                self.samples.push((ctx.tick(), at));
            }
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        if ctx.tick() >= FROM && index == INDEX {
            self.transitions.push((ctx.tick(), "PVS leave", self.life.take()));
        }
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if kind != PARTICLE_MANAGER || ctx.tick() != CUE {
            return Ok(());
        }
        let pm = ParticleMessage::decode(data)?;
        if pm.index != Some(PM_INDEX) {
            return Ok(());
        }
        self.rows.push(pm.kind);
        if pm.kind == 0 {
            let create = pm.create.expect("exact saved CREATE payload");
            ensure!(create.resource == SUCCESS && create.owner == Some(OWNER) && create.attach_type == Some(2));
            if let Some(life) = self.life
                && let Some(ent) = ctx.entities().and_then(|ents| ents.get(&INDEX))
                && life.serial == ent.serial() && (life.serial & 0x3ff) == OWNER >> 14
            {
                self.birth = Some(Sample::read(life, ent));
            }
        } else if pm.kind == 27
            && let Some(cp) = pm.transform.filter(|cp| cp.point == 0)
            && let Some(vec) = cp.position
            && let (Some(x), Some(y), Some(z)) = (vec.x, vec.y, vec.z)
        {
            self.point = Some([x,y,z]);
        }
        Ok(())
    }
}

#[test]
#[ignore = "one guarded local 141230379 FullPacket window; no feature/default changes"]
fn real_sinner_success_cue_has_exact_current_vault_candidate() -> Result<()> {
    let path = std::env::var("DM_SINNER_WITNESS_DEM")?;
    let file = File::open(path)?;
    ensure!(file.metadata()?.len() == FILE_LEN, "not the indexed 141230379 fixture");
    let physical = Rc::new(Cell::new(0));
    // Haste seeks over skipped command bodies. A normal BufReader refills and
    // then discards up to 8 KiB of read-ahead per header during this bootstrap.
    // 64 bytes cover the three u32 varints; read_exact handles larger bodies.
    let stream = DemoFile::start_reading(BufReader::with_capacity(
        64,
        BudgetFile(file, Rc::clone(&physical)),
    ))?;
    let mut probe = Probe::default();
    {
        let mut parser = Parser::from_stream_with_visitor(stream, &mut probe)?;
        parser.run_to_tick(FROM)?;
        ensure!(parser.context().tick() == FROM && parser.context().entities().is_some());
        match parser.run_to_end() {
            Err(err) if err.is::<InspectionComplete>() => {}
            other => anyhow::bail!("missing bounded end at {THROUGH}: {other:?}"),
        }
    }
    eprintln!("Sinner success physical={} logical={} rows={:?} point={:?} birth={:?} transitions={:?} owner samples [vaultState,goldOnHit,hp,lifeState]={:?}",
        physical.get(), probe.logical, probe.rows, probe.point, probe.birth, probe.transitions, probe.samples);
    ensure!(probe.baseline && probe.rows == [0, 27, 9], "saved exact CREATE/CP0/RELEASE not reproduced");
    let point = probe.point.expect("same-tick exact CP0 payload");
    ensure!(point.into_iter().zip([5760.000_5, -1136., 256.031_25])
        .all(|(got, want)| (got - want).abs() <= 0.001), "wrong CP0 payload {point:?}");
    ensure!(probe.birth.is_some_and(|s| s.class == SINNER && s.model.is_some()),
        "exact owner was not a current modeled Sinner at CREATE, no class/lifetime attribution");
    Ok(())
}
