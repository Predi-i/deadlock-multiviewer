//! Bounded raw selector proof. Keep packet positions, not an inferred render order.
mod b001_lash;
mod b001_silver;
mod generic;

use super::super::{
    demo_window::InspectionComplete,
    entities::{PAWN, entity_index, scene_model, scene_rotation, world_object_drawn},
    events::{FIRE_BULLETS, IMPORTANT_ABILITY_USED, ImportantAbilityUsed},
    particles::{PARTICLE_MANAGER, ParticleMessage},
};
use super::deadlock_replay;
use crate::source2_resource::resource_id;
use anyhow::{Context as _, Result, ensure};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity},
    parser::{Context, Parser, Visitor},
};
use prost::Message as _;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
};

const BYTE_CAP: u64 = 24 * 1024 * 1024;
const ROW_CAP: usize = 512;
const KELVIN_BURST: u64 = 0xbcb0_6bba_ea11_ce64;
const BURN: u64 = 0x8d42_848f_7c53_d345;
const READY: u64 = 0x4336_7457_9349_7e93;
const BURST: u64 = 0xabda_40db_2cdc_c1e6;
const BARREL_MODEL: u64 = resource_id("models/abilities/astro_explosive.vmdl");
const BARREL: i32 = 2918;
const BARREL_OWNER: u32 = 12_389_222;

// A reader cap, not a byte count checked after a body has been decompressed.
struct PrefixFile {
    file: File,
    pos: u64,
    end: u64,
}

impl Read for PrefixFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min((self.end - self.pos) as usize);
        let got = self.file.read(&mut buf[..n])?;
        self.pos += got as u64;
        Ok(got)
    }
}

impl Seek for PrefixFile {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let next = match from {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(n) => i128::from(self.pos) + i128::from(n),
            SeekFrom::End(n) => i128::from(self.end) + i128::from(n),
        };
        if !(0..=i128::from(self.end)).contains(&next) {
            return Err(io::Error::other("A04 prefix seek past cap"));
        }
        self.pos = self.file.seek(SeekFrom::Start(next as u64))?;
        Ok(self.pos)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
struct Stamp {
    // 1-based outer command and nested message ordinals; zero delta denotes
    // the message itself. Entity callback ordinals are local to PacketEntities.
    command: u32,
    message: u32,
    delta: u32,
    tick: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Actor {
    edict: i32,
    full_serial: u32,
}

impl Actor {
    fn read(entity: &Entity) -> Self {
        Self {
            edict: entity.index(),
            full_serial: entity.serial(),
        }
    }
}

fn owner_is(expected: Actor, observed: Option<Actor>, handle: Option<u32>) -> bool {
    let Some(handle) = handle else { return false };
    observed == Some(expected)
        && entity_index(handle) == Some(expected.edict)
        && (handle >> 14) == (expected.full_serial & 0x3ff)
}

fn follows(start: Stamp, later: Stamp) -> bool {
    later.tick >= start.tick && later > start
}

fn entity_at<'a>(ctx: &'a Context, index: i32) -> Option<&'a Entity> {
    ctx.entities()?.get(&index)
}

fn pawn_at(ctx: &Context, index: i32) -> Option<Actor> {
    let entity = entity_at(ctx, index)?;
    entity
        .serializer_name_heq(PAWN)
        .then(|| Actor::read(entity))
}

fn packed_actor(ctx: &Context, handle: Option<u32>) -> Option<Actor> {
    let handle = handle?;
    let actor = Actor::read(entity_at(ctx, entity_index(handle)?)?);
    owner_is(actor, Some(actor), Some(handle)).then_some(actor)
}

#[derive(prost::Message)]
struct FireWire {
    #[prost(int32, optional, tag = "5")]
    shooter: Option<i32>,
    #[prost(int32, optional, tag = "7")]
    ability: Option<i32>,
    #[prost(float, optional, tag = "18")]
    range: Option<f32>,
    #[prost(uint32, optional, tag = "19")]
    shot: Option<u32>,
    #[prost(bool, optional, tag = "25")]
    ability_as_bullet: Option<bool>,
}

#[derive(Debug)]
struct Shot {
    stamp: Stamp,
    who: Option<Actor>,
    ability: Option<Actor>,
    pawn_create: Option<(Stamp, Actor)>,
    wire: FireWire,
}

#[derive(Debug)]
struct Cast {
    stamp: Stamp,
    who: Option<Actor>,
    packed: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Edge {
    BindCp0,
    WriteCp0,
    IndexedDestroy(bool),
    DestroyInvolving(bool),
    DestroyNamed(bool),
    Release,
    Replaced,
}

#[derive(Debug)]
struct Life {
    start: Stamp,
    index: u32,
    resource: u64,
    packed: Option<u32>,
    who: Option<Actor>,
    attach: Option<i32>,
    edges: Vec<(Stamp, Edge)>,
}

#[derive(Debug)]
struct Boundary {
    completed_tick: i32,
    sealing_command: u32,
    occupant: Option<Actor>,
    barrel_drawn: bool,
    rotation: Option<[f32; 3]>,
}

#[derive(Clone, Copy)]
struct Source {
    name: &'static str,
    manifest_sha256: &'static str,
    length: u64,
    pawn: i32,
    ability: &'static str,
    first: i32,
    through: i32,
    boundaries: &'static [i32],
    resources: &'static [u64],
}

const KELVIN: Source = Source {
    name: "115804130.dem",
    manifest_sha256: "91f06f3c0709afe5988b349d471b963cebb6308f041556b05b691bc0db6fd056",
    length: 129_017_307,
    pawn: 76,
    ability: "ability_ice_grenade",
    first: 3740,
    through: 4232,
    boundaries: &[3740, 3760, 3765, 3853, 4228, 4231, 4232],
    resources: &[KELVIN_BURST],
};
const HOLLIDAY: Source = Source {
    name: "90433228.dem",
    manifest_sha256: "69620f23a37672a9c0e6593be9c2607922aef52aaca754ecf6a4d6aac3666b5b",
    length: 467_021_379,
    pawn: 84,
    ability: "ability_explosive_barrel",
    first: 2191,
    through: 2224,
    boundaries: &[2191, 2192, 2195, 2196, 2219, 2220, 2224],
    resources: &[BURN, READY, BURST],
};

struct Probe {
    source: Source,
    stamp: Stamp,
    previous_tick: Option<i32>,
    rows: usize,
    pawn_create: Option<(Stamp, Actor)>,
    barrel_left: bool,
    casts: Vec<Cast>,
    shots: Vec<Shot>,
    // Only selected live addresses. A new CREATE always invalidates the old
    // address, including unrelated assets. RELEASE ends addressing, not tails.
    live: BTreeMap<u32, usize>,
    lifetimes: Vec<Life>,
    boundaries: Vec<Boundary>,
    // 1 CREATE, 2 UPDATE, 3 DELETE, 4 PVS leave; never conflated with PM.
    entities: Vec<(Stamp, Actor, u8)>,
}

impl Probe {
    fn new(source: Source) -> Self {
        Self {
            source,
            stamp: Stamp::default(),
            previous_tick: None,
            rows: 0,
            pawn_create: None,
            barrel_left: false,
            casts: vec![],
            shots: vec![],
            live: BTreeMap::new(),
            lifetimes: vec![],
            boundaries: vec![],
            entities: vec![],
        }
    }

    fn retain_row(&mut self) -> Result<()> {
        self.rows += 1;
        ensure!(self.rows <= ROW_CAP, "A04 retained-row cap");
        Ok(())
    }

    fn edge(&mut self, row: usize, edge: Edge) -> Result<()> {
        self.retain_row()?;
        let life = &mut self.lifetimes[row];
        ensure!(follows(life.start, self.stamp), "edge before its CREATE");
        life.edges.push((self.stamp, edge));
        Ok(())
    }

    fn particle(&mut self, ctx: &Context, data: &[u8]) -> Result<()> {
        let p = ParticleMessage::decode(data)?;
        // Scoped messages do not advertise a single particle index.
        if p.kind == 8 || p.kind == 23 {
            let mut selected = Vec::new();
            for &row in self.live.values() {
                let life = &self.lifetimes[row];
                // Owner-only is a lower bound, not an invented CP membership.
                let edge = if p.kind == 8 {
                    p.destroy_involving.as_ref().and_then(|d| {
                        (d.handle.is_some() && d.handle == life.packed)
                            .then_some(Edge::DestroyInvolving(d.immediate))
                    })
                } else {
                    p.destroy_named.as_ref().and_then(|d| {
                        (d.resource == life.resource
                            && (d.owner.is_none() || d.owner == life.packed))
                            .then_some(Edge::DestroyNamed(d.immediate))
                    })
                };
                if let Some(edge) = edge {
                    selected.push((row, edge));
                }
            }
            for (row, edge) in selected {
                self.edge(row, edge)?;
                if matches!(
                    edge,
                    Edge::DestroyInvolving(true) | Edge::DestroyNamed(true)
                ) {
                    self.live.remove(&self.lifetimes[row].index);
                }
            }
            return Ok(());
        }
        let Some(index) = p.index else { return Ok(()) };
        if p.kind == 0 {
            if let Some(old) = self.live.remove(&index) {
                self.edge(old, Edge::Replaced)?;
            }
            if let Some(c) = p.create
                && self.source.resources.contains(&c.resource)
            {
                self.retain_row()?;
                self.live.insert(index, self.lifetimes.len());
                self.lifetimes.push(Life {
                    start: self.stamp,
                    index,
                    resource: c.resource,
                    packed: c.owner,
                    who: packed_actor(ctx, c.owner),
                    attach: c.attach_type,
                    edges: vec![],
                });
            }
            return Ok(());
        }
        let Some(&row) = self.live.get(&index) else {
            return Ok(());
        };
        let edge = match p.kind {
            1 if p
                .update_pos
                .as_ref()
                .is_some_and(|cp| cp.point == 0 && cp.position.is_some()) =>
            {
                Some(Edge::WriteCp0)
            }
            5 if p.bind.as_ref().is_some_and(|cp| cp.point == 0) => Some(Edge::BindCp0),
            27 if p
                .transform
                .as_ref()
                .is_some_and(|cp| cp.point == 0 && cp.position.is_some()) =>
            {
                Some(Edge::WriteCp0)
            }
            7 => p.destroy.map(|d| Edge::IndexedDestroy(d.immediate)),
            9 => Some(Edge::Release),
            _ => None,
        };
        if let Some(edge) = edge {
            self.edge(row, edge)?;
            if matches!(edge, Edge::Release | Edge::IndexedDestroy(true)) {
                self.live.remove(&index);
            }
        }
        Ok(())
    }

    fn at(&self, tick: i32) -> &Boundary {
        let boundary = self
            .boundaries
            .iter()
            .find(|row| row.completed_tick == tick)
            .expect("sealed boundary");
        assert!(boundary.sealing_command > 0);
        boundary
    }

    fn pm(&self, resource: u64, tick: i32) -> &Life {
        let mut selected = self
            .lifetimes
            .iter()
            .filter(|row| row.resource == resource && row.start.tick == tick);
        let row = selected.next().expect("missing exact PM CREATE");
        assert!(selected.next().is_none(), "ambiguous exact PM CREATE");
        row
    }

    fn check(&self) {
        if self.source.pawn == KELVIN.pawn {
            assert_eq!(self.casts.len(), 2);
            assert!(self.shots.len() >= 3);
            for (launch, impact, number) in [(3761, 3765, 106_672), (4229, 4231, 114_160)] {
                let cast = self
                    .casts
                    .iter()
                    .find(|row| row.stamp.tick == launch)
                    .expect("named cast");
                let fire = self
                    .shots
                    .iter()
                    .filter(|row| row.stamp.tick == launch && row.wire.shot == Some(number));
                let mut fire_rows = fire;
                let fire = fire_rows.next().expect("raw tracer launch");
                assert!(fire_rows.next().is_none(), "duplicate exact 450 launch");
                let owner = fire.who.expect("PacketEntities pawn at raw fire");
                let (owner_born, born_actor) = fire
                    .pawn_create
                    .expect("retained pawn PacketEntities CREATE");
                assert_eq!(owner, born_actor);
                assert!(follows(owner_born, fire.stamp));
                assert_eq!(owner.edict, KELVIN.pawn);
                assert_eq!(self.at(launch - 1).occupant, Some(owner));
                assert!(owner_is(owner, cast.who, Some(cast.packed)));
                // Retain which occurred first, rather than inventing a required
                // same-command order for 365 versus 450.
                assert_ne!(cast.stamp, fire.stamp);
                assert_eq!(fire.wire.shot, Some(number));
                assert_eq!(fire.wire.ability_as_bullet, Some(true));
                assert_eq!(fire.wire.range, Some(8192.));
                if let Some(ability) = fire.ability {
                    assert_eq!(Some(ability.edict), fire.wire.ability);
                }
                let terminal = self.pm(KELVIN_BURST, impact);
                assert!(owner_is(owner, terminal.who, terminal.packed));
                assert!(follows(fire.stamp, terminal.start));
                assert!(
                    terminal
                        .edges
                        .iter()
                        .any(|&(stamp, edge)| edge == Edge::Release
                            && (impact..=impact + 1).contains(&stamp.tick)
                            && follows(terminal.start, stamp))
                );
                assert_eq!(self.at(impact).occupant, Some(owner));
            }
            let ordinary = self
                .shots
                .iter()
                .find(|row| row.stamp.tick == 3853 && row.wire.shot == Some(108_144))
                .expect("ordinary fire negative");
            assert_eq!(ordinary.wire.shot, Some(108_144));
            assert_eq!(ordinary.wire.range, Some(7000.));
            assert_ne!(ordinary.wire.ability_as_bullet, Some(true));
            assert!(ordinary.who.is_some() && self.at(3853).occupant == ordinary.who);
            return;
        }

        let owner = Actor {
            edict: BARREL,
            full_serial: 756,
        };
        assert_eq!(self.casts.len(), 1);
        let cast = &self.casts[0];
        let caster = cast.who.expect("PacketEntities pawn at cast");
        assert_eq!(cast.stamp.tick, 2192);
        assert_eq!(caster.edict, HOLLIDAY.pawn);
        assert!(owner_is(caster, cast.who, Some(cast.packed)));
        for (tick, model) in [
            (2191, false),
            (2192, true),
            (2195, true),
            (2196, true),
            (2219, true),
            (2220, false),
            (2224, false),
        ] {
            let at = self.at(tick);
            assert_eq!(at.barrel_drawn, model, "barrel t{tick}");
            if model {
                assert_eq!(at.occupant, Some(owner));
            }
        }
        assert!(self.at(2196).rotation.is_some());
        let burn = self.pm(BURN, 2196);
        let ready = self.pm(READY, 2196);
        assert_ne!(burn.index, ready.index);
        let start = self
            .entities
            .iter()
            .find(|(stamp, who, kind)| stamp.tick == 2192 && *who == owner && *kind == 1)
            .expect("barrel PacketEntities CREATE");
        let burst = self.pm(BURST, 2220);
        assert_eq!(burst.attach, Some(8));
        assert!(
            burst
                .packed
                .is_none_or(|h| h == 0 || entity_index(h).is_none())
        );
        let retired = self
            .entities
            .iter()
            .any(|(stamp, who, kind)| stamp.tick == 2220 && *who == owner && *kind == 3);
        for life in [burn, ready] {
            assert_eq!(life.attach, Some(3));
            assert_eq!(life.packed, Some(BARREL_OWNER));
            assert!(owner_is(owner, life.who, life.packed));
            assert!(follows(start.0, life.start) && follows(life.start, burst.start));
            let explicit_stop = life.edges.iter().any(|&(stamp, edge)| {
                stamp.tick == 2220
                    && matches!(
                        edge,
                        Edge::IndexedDestroy(_) | Edge::DestroyInvolving(_) | Edge::DestroyNamed(_)
                    )
            });
            assert!(
                retired || explicit_stop,
                "no raw owner DELETE or witnessed stop for {life:?}"
            );
        }
        assert!(
            burst
                .edges
                .iter()
                .any(|&(stamp, edge)| edge == Edge::Release
                    && (2220..=2224).contains(&stamp.tick)
                    && follows(burst.start, stamp))
        );
    }
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
        self.stamp.command += 1;
        // The entity container here still reflects the entire previous tick,
        // including packets after Haste's first on_tick_end callback for it.
        if let Some(tick) = self.previous_tick {
            ensure!(header.tick >= tick, "out-of-order demo command");
            if tick < header.tick && self.source.boundaries.contains(&tick) {
                let index = if self.source.pawn == HOLLIDAY.pawn {
                    BARREL
                } else {
                    self.source.pawn
                };
                let entity = entity_at(ctx, index);
                self.boundaries.push(Boundary {
                    completed_tick: tick,
                    sealing_command: self.stamp.command,
                    occupant: entity.map(Actor::read),
                    barrel_drawn: !self.barrel_left
                        && entity.is_some_and(|e| {
                            scene_model(e) == Some(BARREL_MODEL) && world_object_drawn(e)
                        }),
                    rotation: entity.and_then(scene_rotation),
                });
            }
        }
        if header.tick > self.source.through {
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        self.previous_tick = Some(header.tick);
        self.stamp.message = 0;
        self.stamp.delta = 0;
        self.stamp.tick = header.tick;
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        self.stamp.message += 1;
        self.stamp.delta = 0;
        if self.stamp.tick < self.source.first {
            return Ok(());
        }
        if kind == PARTICLE_MANAGER {
            return self.particle(ctx, data);
        }
        match (kind, self.stamp.tick) {
            (FIRE_BULLETS, 3761 | 3853 | 4229) if self.source.pawn == KELVIN.pawn => {
                let wire = FireWire::decode(data)?;
                if wire.shooter == Some(self.source.pawn) {
                    self.retain_row()?;
                    self.shots.push(Shot {
                        stamp: self.stamp,
                        who: pawn_at(ctx, self.source.pawn),
                        ability: wire
                            .ability
                            .and_then(|id| entity_at(ctx, id))
                            .map(Actor::read),
                        pawn_create: self.pawn_create,
                        wire,
                    });
                }
            }
            (IMPORTANT_ABILITY_USED, _) => {
                let wire = ImportantAbilityUsed::decode(data)?;
                let packed = wire
                    .caster
                    .filter(|&h| entity_index(h).is_some())
                    .or(wire.player);
                if wire.ability_name.as_deref() == Some(self.source.ability)
                    && let Some(packed) = packed
                    && entity_index(packed) == Some(self.source.pawn)
                {
                    self.retain_row()?;
                    self.casts.push(Cast {
                        stamp: self.stamp,
                        who: packed_actor(ctx, Some(packed)),
                        packed,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        self.stamp.delta += 1;
        if entity.index() == self.source.pawn {
            if delta == DeltaHeader::CREATE {
                self.pawn_create = entity
                    .serializer_name_heq(PAWN)
                    .then(|| (self.stamp, Actor::read(entity)));
            } else if delta == DeltaHeader::DELETE {
                self.pawn_create = None;
            }
        }
        if self.stamp.tick < self.source.first
            || entity.index() != BARREL
            || self.source.pawn != HOLLIDAY.pawn
        {
            return Ok(());
        }
        let code = if delta == DeltaHeader::CREATE {
            self.barrel_left = false;
            1
        } else if delta == DeltaHeader::DELETE {
            self.barrel_left = true;
            3
        } else {
            2
        };
        self.retain_row()?;
        self.entities.push((self.stamp, Actor::read(entity), code));
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.stamp.delta += 1;
        if index == self.source.pawn {
            self.pawn_create = None;
        }
        if index == BARREL && self.source.pawn == HOLLIDAY.pawn {
            self.barrel_left = true;
        }
        if self.stamp.tick >= self.source.first
            && index == BARREL
            && self.source.pawn == HOLLIDAY.pawn
            && let Some(entity) = entity_at(ctx, index)
        {
            self.retain_row()?;
            self.entities.push((self.stamp, Actor::read(entity), 4));
        }
        Ok(())
    }
}

#[test]
fn a04_identity_and_same_tick_order_never_alias() {
    let actor = Actor {
        edict: BARREL,
        full_serial: 756,
    };
    let reused = Actor {
        full_serial: actor.full_serial + 1024,
        ..actor
    };
    assert!(owner_is(actor, Some(actor), Some(BARREL_OWNER)));
    assert!(!owner_is(actor, Some(reused), Some(BARREL_OWNER)));
    assert!(!owner_is(actor, None, Some(BARREL_OWNER)));
    assert!(!owner_is(actor, Some(actor), None));
    let first = Stamp {
        tick: 2196,
        command: 55,
        message: 9,
        delta: 0,
    };
    let second = Stamp {
        command: 56,
        message: 1,
        ..first
    };
    assert!(follows(first, second));
    assert!(!follows(second, first));
    assert!(!follows(first, first));
}

#[test]
#[ignore = "requires two archived exact demo files; reads at most two 24 MiB prefixes serially"]
fn recorded_a04_kelvin_barrel_wire_order_and_full_serials() -> Result<()> {
    for source in [KELVIN, HOLLIDAY] {
        let path = deadlock_replay(source.name).context("A04 exact archived demo absent")?;
        let file = File::open(path)?;
        assert_eq!(
            file.metadata()?.len(),
            source.length,
            "wrong A04 recording size"
        );
        let prefix = PrefixFile {
            file,
            pos: 0,
            end: BYTE_CAP.min(source.length),
        };
        let stream = DemoFile::start_reading(BufReader::new(prefix))?;
        let mut probe = Probe::new(source);
        let end = Parser::from_stream_with_visitor(stream, &mut probe)?
            .run_to_end()
            .expect_err("A04 EOF before a strictly later command sealed the window");
        assert!(
            end.is::<InspectionComplete>(),
            "A04 parse error within capped prefix: {end:#}"
        );
        eprintln!(
            "[A04_WIRE] {} manifest_sha256={} bytes={} cap={} commands={} shots={:?} casts={:?} lifetimes={:?} boundaries={:?} entity_edges={:?}",
            source.name,
            source.manifest_sha256,
            source.length,
            BYTE_CAP,
            probe.stamp.command,
            probe.shots,
            probe.casts,
            probe.lifetimes,
            probe.boundaries,
            probe.entities
        );
        probe.check();
    }
    Ok(())
}
