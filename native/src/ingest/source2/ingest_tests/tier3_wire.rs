//! Opt-in raw replay evidence. No renderer or MatchVisitor, and no new fields.
//! Run with an actual indexed DEM_FullPacket tick and a bounded continuous window.
use crate::ingest::source2::{
    demo_window::InspectionComplete,
    entities::{HP, MAX_HP, TEAM, scene_model, signed, unsigned_u64, world_object_drawn},
};
use anyhow::{Context as _, Result, ensure};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity, fkey_from_path},
    fieldvalue::FieldValue,
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::common::EDemoCommands,
};
use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

const SHELL: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3");
const CORE: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3Core");
const PHASE: u64 = fkey_from_path(&["m_ePhase"]);
const ALIVE: u64 = fkey_from_path(&["m_eAliveState"]);
const GROUP: u64 = fkey_from_path(&[
    "CBodyComponent",
    "m_skeletonInstance",
    "m_modelState",
    "m_MeshGroupMask",
]);
const MAX_SPAN: i32 = 3_839;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Shell,
    Core,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    index: i32,
    serial: u32,
    model: u64,
    team: u8,
    role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sample {
    id: Identity,
    phase: Option<u64>,
    state: Option<u64>,
    mask: Option<u64>,
    hp: Option<i32>,
    maximum_hp: Option<i32>,
    drawable: bool,
}

#[derive(Clone, Copy, Debug)]
struct AtTick {
    tick: i32,
    sample: Sample,
}

#[derive(Default)]
struct Sequence {
    latest: Option<AtTick>,
    first: Option<AtTick>,
    changing: Option<AtTick>,
    core_hidden: Option<AtTick>,
}

#[derive(Default)]
struct Trace {
    slots: BTreeMap<i32, Sequence>,
    transitions: Vec<[AtTick; 3]>,
    masks: Vec<[AtTick; 2]>,
    visits: usize,
}

impl Trace {
    fn remove(&mut self, index: i32) {
        self.slots.remove(&index);
    }

    fn observe(&mut self, tick: i32, sample: Sample) {
        self.visits += 1;
        let seq = self.slots.entry(sample.id.index).or_default();
        if seq.latest.is_some_and(|last| last.sample.id != sample.id || last.tick > tick) {
            *seq = Sequence::default();
        }
        let current = AtTick { tick, sample };
        if seq.latest.is_some_and(|last| last.sample == sample) {
            return;
        }
        seq.latest = Some(current);
        match (sample.id.role, sample.phase) {
            (Role::Shell, Some(0)) => {
                seq.first.get_or_insert(current);
                seq.changing = None;
            }
            (Role::Shell, Some(2)) => {
                if seq.first.is_some_and(|first| first.tick < tick) {
                    seq.changing.get_or_insert(current);
                }
            }
            (Role::Shell, Some(1)) => {
                if let (Some(first), Some(changing)) = (seq.first.take(), seq.changing.take())
                    && first.tick < changing.tick
                    && changing.tick < tick
                {
                    if self.transitions.len() < 64 {
                        self.transitions.push([first, changing, current]);
                    }
                }
            }
            (Role::Shell, _) => {
                seq.first = None;
                seq.changing = None;
            }
            (Role::Core, _) => {
                // Capture only explicit network zero health, never normalized 1/1.
                let healthless = sample.hp == Some(0) && sample.maximum_hp == Some(0);
                if !healthless || !sample.drawable {
                    seq.core_hidden = None;
                    return;
                }
                match sample.mask {
                    Some(2) => { seq.core_hidden.get_or_insert(current); }
                    Some(1) => {
                        if let Some(hidden) = seq.core_hidden.take()
                            && hidden.tick < tick
                            && self.masks.len() < 64
                        {
                            self.masks.push([hidden, current]);
                        }
                    }
                    _ => seq.core_hidden = None,
                }
            }
        }
    }
}

// Observational only: distinguish an absent field from a wrong payload variant
// and from an out-of-domain integer. None alone can't explain a red window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawTag {
    Missing,
    U(u64),
    I(i64),
    Other(&'static str),
}

fn raw_tag(value: Option<&FieldValue>) -> RawTag {
    use FieldValue::*;
    match value {
        None => RawTag::Missing,
        Some(U64(v)) => RawTag::U(*v),
        Some(I64(v)) => RawTag::I(*v),
        Some(F32(_)) => RawTag::Other("F32"),
        Some(Bool(_)) => RawTag::Other("Bool"),
        Some(Vector2(_)) => RawTag::Other("Vector2"),
        Some(Vector3(_)) => RawTag::Other("Vector3"),
        Some(Vector4(_)) => RawTag::Other("Vector4"),
        Some(QAngle(_)) => RawTag::Other("QAngle"),
        Some(String(_)) => RawTag::Other("String"),
        Some(BinaryBlock(_)) => RawTag::Other("BinaryBlock"),
    }
}

fn wire_field(entity: &Entity, key: u64) -> RawTag {
    raw_tag(entity.iter().find(|entry| *entry.0 == key).map(|(_, v)| v))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawHealth {
    Missing,
    Zero,
    Nonzero,
    WrongType(&'static str),
}

fn health(value: RawTag) -> RawHealth {
    match value {
        RawTag::Missing => RawHealth::Missing,
        RawTag::U(0) | RawTag::I(0) => RawHealth::Zero,
        RawTag::U(_) | RawTag::I(_) => RawHealth::Nonzero,
        RawTag::Other(kind) => RawHealth::WrongType(kind),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WireShape {
    role: Role,
    model: Option<u64>,
    team: RawTag,
    phase: RawTag,
    phase_read: Option<u64>,
    state: RawTag,
    mask: RawTag,
    hp: RawHealth,
    maximum_hp: RawHealth,
    drawable: bool,
}

#[derive(Default)]
struct ActorLog {
    enters: usize,
    deletes: usize,
    leaves: usize,
    updates: usize,
    clipped_changes: usize,
    last_tick: Option<i32>,
    last_shape: Option<WireShape>,
    changes: Vec<(i32, &'static str, WireShape)>,
}

#[derive(Default)]
struct Diagnostics {
    // At most a small roster of raw shell/core identities and changes;
    // no per-tick log, no players or names, no runtime allocation.
    known: BTreeMap<(i32, u32), ActorLog>,
    active: BTreeMap<i32, u32>,
    skipped_lifetimes: usize,
    shell_observations: usize,
    core_observations: usize,
}

impl Diagnostics {
    fn observe(&mut self, tick: i32, delta: DeltaHeader, ent: &Entity, role: Role) {
        let ident = (ent.index(), ent.serial());
        match role {
            Role::Shell => self.shell_observations += 1,
            Role::Core => self.core_observations += 1,
        }
        if !self.known.contains_key(&ident) && self.known.len() >= 16 {
            self.skipped_lifetimes += 1;
            return;
        }
        let log = self.known.entry(ident).or_default();
        let kind = if delta == DeltaHeader::CREATE {
            log.enters += 1;
            self.active.insert(ident.0, ident.1);
            "create"
        } else if delta == DeltaHeader::DELETE {
            log.deletes += 1;
            self.active.remove(&ident.0);
            "delete"
        } else {
            log.updates += 1;
            self.active.entry(ident.0).or_insert(ident.1);
            "update"
        };
        let shape = WireShape {
            role, model: scene_model(ent), team: wire_field(ent, TEAM),
            phase: wire_field(ent, PHASE), phase_read: unsigned_u64(ent, PHASE),
            state: wire_field(ent, ALIVE), mask: wire_field(ent, GROUP),
            hp: health(wire_field(ent, HP)), maximum_hp: health(wire_field(ent, MAX_HP)),
            drawable: world_object_drawn(ent),
        };
        log.last_tick = Some(tick);
        if log.last_shape == Some(shape) && kind == "update" {
            return;
        }
        log.last_shape = Some(shape);
        if log.changes.len() < 32 {
            log.changes.push((tick, kind, shape));
        } else {
            log.clipped_changes += 1;
        }
    }

    fn leave(&mut self, tick: i32, index: i32) {
        let Some(serial) = self.active.remove(&index) else { return };
        let Some(log) = self.known.get_mut(&(index, serial)) else { return };
        log.leaves += 1;
        log.last_tick = Some(tick);
        if let Some(shape) = log.last_shape {
            if log.changes.len() < 32 {
                log.changes.push((tick, "leave", shape));
            } else {
                log.clipped_changes += 1;
            }
        }
    }

    fn print(&self) {
        eprintln!("tier3 raw role visits shell={} core={}, capped observations={}",
            self.shell_observations, self.core_observations, self.skipped_lifetimes);
        for (&(index, serial), log) in &self.known {
            eprintln!("tier3 raw eid={} serial={} create={} update={} leave={} delete={} last={:?} clipped={}",
                index, serial, log.enters, log.updates, log.leaves, log.deletes, log.last_tick, log.clipped_changes);
            for (tick, delta, shape) in &log.changes {
                eprintln!("  tick={} delta={} role={:?} model={:?} team={:?} phase={:?} phase_read={:?} state={:?} mask={:?} hp={:?}/{:?} drawable={}",
                    tick, delta, shape.role, shape.model, shape.team, shape.phase, shape.phase_read,
                    shape.state, shape.mask, shape.hp, shape.maximum_hp, shape.drawable);
            }
        }
    }
}

#[test]
fn phase_diagnostic_distinguishes_missing_unusable_and_out_of_domain() {
    assert_eq!(raw_tag(None), RawTag::Missing);
    assert_eq!(raw_tag(Some(&FieldValue::U64(0))), RawTag::U(0));
    assert_eq!(raw_tag(Some(&FieldValue::U64(2))), RawTag::U(2));
    assert_eq!(raw_tag(Some(&FieldValue::I64(-1))), RawTag::I(-1));
    assert_eq!(raw_tag(Some(&FieldValue::U64(257))), RawTag::U(257));
    assert_eq!(raw_tag(Some(&FieldValue::Bool(true))), RawTag::Other("Bool"));
    assert_eq!(health(RawTag::Missing), RawHealth::Missing);
    assert_eq!(health(RawTag::I(0)), RawHealth::Zero);
    assert_eq!(health(RawTag::U(10)), RawHealth::Nonzero);
}

struct Probe {
    from: i32,
    through: i32,
    snapshot: bool,
    saw_end: bool,
    trace: Trace,
    diag: Diagnostics,
}

fn qualified_team(role: Role, team: Option<u64>) -> Option<u8> {
    let team = u8::try_from(team?).ok()?;
    // The healthless Core can genuinely carry neutral team 0. Keep it
    // raw, but never invent a shell/team relation from that value.
    (matches!(team, 2 | 3) || (role == Role::Core && team == 0)).then_some(team)
}

#[test]
fn raw_core_can_have_neutral_team_without_becoming_a_shell() {
    assert_eq!(qualified_team(Role::Core, Some(0)), Some(0));
    assert_eq!(qualified_team(Role::Shell, Some(0)), None);
    assert_eq!(qualified_team(Role::Core, None), None);
    assert_eq!(qualified_team(Role::Core, Some(256)), None);
    assert_eq!(qualified_team(Role::Shell, Some(2)), Some(2));
    assert_eq!(qualified_team(Role::Shell, Some(3)), Some(3));
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, _ctx: &Context, header: &CmdHeader, _data: &[u8]) -> Result<()> {
        if header.tick > self.through {
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        if header.tick == self.from && header.cmd == EDemoCommands::DemFullPacket {
            self.snapshot = true;
        }
        self.saw_end |= header.tick == self.through;
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.diag.leave(ctx.tick(), index);
        self.trace.remove(index);
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, ent: &Entity) -> Result<()> {
        if !(self.from..=self.through).contains(&ctx.tick()) {
            return Ok(());
        }
        let role = if ent.serializer_name_heq(SHELL) {
            Role::Shell
        } else if ent.serializer_name_heq(CORE) {
            Role::Core
        } else {
            return Ok(());
        };
        self.diag.observe(ctx.tick(), delta, ent, role);
        let index = ent.index();
        if delta == DeltaHeader::CREATE || delta == DeltaHeader::DELETE {
            self.trace.remove(index);
            if delta == DeltaHeader::DELETE {
                return Ok(());
            }
        }
        let Some(model) = scene_model(ent) else {
            self.trace.remove(index);
            return Ok(());
        };
        let Some(team) = qualified_team(role, unsigned_u64(ent, TEAM)) else {
            self.trace.remove(index);
            return Ok(());
        };
        self.trace.observe(ctx.tick(), Sample {
            id: Identity { index, serial: ent.serial(), model, team, role },
            phase: unsigned_u64(ent, PHASE),
            state: unsigned_u64(ent, ALIVE),
            mask: unsigned_u64(ent, GROUP),
            hp: signed(ent, HP),
            maximum_hp: signed(ent, MAX_HP),
            drawable: world_object_drawn(ent),
        });
        Ok(())
    }
}

fn scan(path: &Path, from: i32, through: i32) -> Result<Probe> {
    ensure!(from > 0 && through >= from && through - from <= MAX_SPAN,
        "Need a real FullPacket tick and a bounded continuous window");
    let stream = DemoFile::start_reading(BufReader::new(File::open(path)?))?;
    let mut probe = Probe { from, through, snapshot: false, saw_end: false, trace: Trace::default(), diag: Diagnostics::default() };
    {
        let mut parser = Parser::from_stream_with_visitor(stream, &mut probe)?;
        parser.run_to_tick(from).context("Decode seek baseline")?;
        ensure!(parser.context().tick() == from && parser.context().entities().is_some(),
            "Snapshot did not initialize a decoded entity table at {from}");
        match parser.run_to_end() {
            Err(error) if error.is::<InspectionComplete>() => {}
            result => result.context("Decode continuous entity deltas")?,
        }
    }
    ensure!(probe.snapshot && probe.saw_end && probe.trace.visits > 0,
        "No qualifying baseline, end or raw NPC fields at {from}..={through}");
    Ok(probe)
}

#[test]
#[ignore = "opt-in after indexing replay snapshots; single guarded replay worker"]
fn real_tier3_exact_wire_witness() -> Result<()> {
    let path = std::env::var("DM_TIER3_WITNESS_DEM")
        .context("Set local replay path from the verified input inventory")?;
    let from = std::env::var("DM_TIER3_WITNESS_FROM")?.parse()?;
    let through = std::env::var("DM_TIER3_WITNESS_THROUGH")?.parse()?;
    let probe = scan(Path::new(&path), from, through)?;
    probe.diag.print();
    let trace = probe.trace;
    eprintln!("tier3 wire visits={} stages={:?} core={:?}",
        trace.visits, trace.transitions, trace.masks);
    ensure!(!trace.transitions.is_empty(),
        "Not a phase witness: did not see same-lifetime 0 -> 2 -> 1 in this candidate window.");
    Ok(())
}

#[test]
fn rejects_stale_identity_and_same_tick_before_accepting_exact_transform() {
    let base = Sample {
        id: Identity { index: 10, serial: 1, model: 20, team: 2, role: Role::Shell },
        phase: Some(0), state: Some(0), mask: None, hp: Some(11),
        maximum_hp: Some(11), drawable: true,
    };
    let phase = |n| Sample { phase: Some(n), ..base };
    let mut trace = Trace::default();
    trace.observe(1, base);
    trace.observe(2, phase(2));
    trace.observe(2, phase(1));
    assert!(trace.transitions.is_empty());
    trace.observe(3, base);
    trace.observe(4, phase(2));
    trace.remove(base.id.index); // PVS leave or recreated slot
    trace.observe(5, phase(1));
    assert!(trace.transitions.is_empty());
    trace.observe(6, base);
    trace.observe(7, phase(2));
    trace.observe(8, Sample { id: Identity { serial: 1 + 1024, ..base.id }, ..phase(1) });
    assert!(trace.transitions.is_empty());
    trace.observe(9, base);
    trace.observe(10, phase(257));
    trace.observe(11, phase(1));
    assert!(trace.transitions.is_empty());
    trace.observe(12, base);
    trace.observe(13, phase(2));
    trace.observe(14, phase(1));
    assert_eq!(trace.transitions[0].map(|entry| entry.tick), [12, 13, 14]);
}

#[test]
fn requires_raw_healthless_mask_and_stable_core_identity() {
    let base = Sample {
        id: Identity { index: 42, serial: 700, model: 21, team: 3, role: Role::Core },
        phase: None, state: None, mask: Some(2), hp: Some(0),
        maximum_hp: Some(0), drawable: true,
    };
    let show = Sample { mask: Some(1), ..base };
    let mut trace = Trace::default();
    trace.observe(2, base);
    trace.observe(3, Sample { maximum_hp: None, ..show });
    trace.observe(4, Sample { maximum_hp: Some(1), ..show });
    trace.observe(5, Sample { drawable: false, ..show });
    assert!(trace.masks.is_empty());
    trace.observe(6, base);
    trace.observe(7, show);
    assert_eq!(trace.masks[0].map(|entry| entry.tick), [6, 7]);
}
