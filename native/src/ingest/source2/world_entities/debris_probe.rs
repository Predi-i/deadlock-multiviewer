//! Test-only observation of packet 500 at its actual parser callback position.
//! A matching 24-bit target supplies a current candidate, not an attacker or a death.
mod containers;

use super::valid_model;
use crate::ingest::source2::{
    demo_window::InspectionComplete,
    entities::{entity_index, scene_mesh_group_mask, scene_model, signed, world_object_drawn},
    particles::{PARTICLE_MANAGER, ParticleMessage},
};
use haste::{
    broadcast::BroadcastFile,
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity, fkey_from_path},
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::common::CMsgVector,
};
use prost::Message as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::BufReader,
    path::Path,
    sync::OnceLock,
};

const THROUGH: i32 = 114_245;
const SINNER: u64 = fxhash::hash_bytes(b"CNPC_Neutral_SinnersSacrifice");
const VAULT_STATE: u64 = fkey_from_path(&["m_iVaultState"]);
const GOLD_ON_HIT: u64 = fkey_from_path(&["m_nGoldToGiveOnDamage"]);
const HP: u64 = fkey_from_path(&["m_iHealth"]);
const LIFE_STATE: u64 = fkey_from_path(&["m_lifeState"]);

#[derive(prost::Message)]
struct EntityMsg {
    #[prost(uint32, optional, tag = "1")]
    target: Option<u32>,
}

#[derive(prost::Message)]
struct Debris {
    #[prost(message, optional, tag = "1")]
    entity: Option<EntityMsg>,
    #[prost(message, optional, tag = "2")]
    position: Option<CMsgVector>,
    #[prost(float, optional, tag = "3")]
    damage: Option<f32>,
    // Pinned Haste's generated schema may omit this authored vector.
    #[prost(message, optional, tag = "4")]
    force: Option<CMsgVector>,
    #[prost(float, optional, tag = "5")]
    radial_force: Option<f32>,
}

fn finite_vector(v: Option<CMsgVector>) -> Option<[f32; 3]> {
    let v = v?;
    let out = [v.x?, v.y?, v.z?];
    out.into_iter().all(f32::is_finite).then_some(out)
}

fn target_index(target: u32) -> Option<i32> {
    (target < (1 << 24)).then(|| entity_index(target)).flatten()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Life {
    index: i32,
    serial: u32,
    entered_at: i32,
    entered_order: u64,
}

impl Life {
    fn accepts(self, target: u32, current: &Self, at: i32) -> bool {
        // CEntityMsg.target_entity = 14-bit index + 10-bit serial suffix.
        // Haste's CREATE header provides 17 bits. We can compare current
        // full identities, but the packet never identifies the upper bits.
        self == *current
            && at >= self.entered_at
            && target_index(target) == Some(self.index)
            && target >> 14 == self.serial & 0x3ff
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Join {
    MissingEntity,
    OutsideVisibility,
    SerialMismatch,
    Hidden,
    NoModel,
    Candidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Current {
    life: Life,
    class: u64,
    model: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Vault {
    raw: [Option<i32>; 4],
    drawn: bool,
    model: Option<u64>,
}

#[derive(Default)]
struct Probe {
    order: u64,
    containers: containers::Evidence,
    seen: usize,
    incomplete: usize,
    explicit_damage: usize,
    explicit_radial: usize,
    ticks: BTreeSet<i32>,
    wire_targets: BTreeSet<u32>,
    visible: BTreeMap<i32, Life>,
    joins: BTreeMap<Join, usize>,
    // Store first example and aggregate count for each actual serializer.
    candidates: BTreeMap<u64, (usize, i32, u32, Life, u64)>,
    latest: BTreeMap<Life, i32>,
    deletes_after_packet: usize,
    leaves_after_packet: usize,
    // Preserve raw states, not guessed stage names. First tick for each observed
    // state, keyed by current visible lifetime: never carry across a PVS gap.
    vaults: BTreeMap<Life, BTreeMap<Vault, i32>>,
}

impl Probe {
    fn retire(&mut self, life: Life, at: i32) -> bool {
        self.latest
            .remove(&life)
            .is_some_and(|prior| at.checked_sub(prior).is_some_and(|dt| (0..=128).contains(&dt)))
    }

    fn current(&self, ctx: &Context, target: u32) -> Result<Current, Join> {
        let index = target_index(target).ok_or(Join::MissingEntity)?;
        let Some(entity) = ctx.entities().and_then(|entities| entities.get(&index)) else {
            return Err(Join::MissingEntity);
        };
        let Some(life) = self.visible.get(&index).copied() else {
            return Err(Join::OutsideVisibility);
        };
        let actual = Life { serial: entity.serial(), ..life };
        if !life.accepts(target, &actual, ctx.tick()) {
            return Err(Join::SerialMismatch);
        }
        if !world_object_drawn(entity) || scene_mesh_group_mask(entity) == 0 {
            return Err(Join::Hidden);
        }
        let Some(model) = scene_model(entity).filter(|&id| valid_model(id)) else {
            return Err(Join::NoModel);
        };
        Ok(Current { life, class: entity.serializer().serializer_name.hash, model })
    }
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> anyhow::Result<()> {
        if header.tick > THROUGH {
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> anyhow::Result<()> {
        self.order += 1;
        let index = entity.index();
        let serial = entity.serial();
        if delta == DeltaHeader::CREATE {
            let life = Life { index, serial, entered_at: ctx.tick(), entered_order: self.order };
            if let Some(old) = self.visible.insert(index, life) {
                self.latest.remove(&old);
            }
        } else if delta == DeltaHeader::DELETE {
            if let Some(life) = self.visible.get(&index).copied().filter(|v| v.serial == serial) {
                self.visible.remove(&index);
                if self.retire(life, ctx.tick()) {
                    self.deletes_after_packet += 1;
                }
            }
            return Ok(());
        }
        if entity.serializer_name_heq(SINNER)
            && let Some(life) = self.visible.get(&index).copied().filter(|v| v.serial == serial)
        {
            let raw = [VAULT_STATE, GOLD_ON_HIT, HP, LIFE_STATE].map(|key| signed(entity, key));
            let view = Vault {
                raw,
                drawn: world_object_drawn(entity) && scene_mesh_group_mask(entity) != 0,
                model: scene_model(entity),
            };
            self.vaults.entry(life).or_default().entry(view).or_insert(ctx.tick());
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> anyhow::Result<()> {
        self.order += 1;
        if let Some(life) = self.visible.remove(&index)
            && self.retire(life, ctx.tick())
        {
            self.leaves_after_packet += 1;
        }
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> anyhow::Result<()> {
        self.order += 1;
        let case = containers::case_at(ctx.tick());
        if kind == PARTICLE_MANAGER && let Some(case) = case {
            let pm = ParticleMessage::decode(data)?;
            if pm.index == Some(case.index) {
                let current = pm.create.as_ref().and_then(|c| c.owner)
                    .map(|owner| self.current(ctx, owner));
                self.containers.particle(case, self.order, pm, current);
            }
        }
        if kind != 500 {
            return Ok(());
        }
        self.seen += 1;
        let event = Debris::decode(data)?;
        let (Some(target), Some(position), Some(_)) = (
            event.entity.and_then(|m| m.target).filter(|&v| target_index(v).is_some()),
            finite_vector(event.position),
            finite_vector(event.force),
        ) else {
            self.incomplete += 1;
            return Ok(());
        };
        if [event.damage, event.radial_force].into_iter().flatten().any(|d| !d.is_finite()) {
            self.incomplete += 1;
            return Ok(());
        }
        self.explicit_damage += usize::from(event.damage.is_some());
        self.explicit_radial += usize::from(event.radial_force.is_some());
        self.ticks.insert(ctx.tick());
        self.wire_targets.insert(target);
        let current = self.current(ctx, target);
        if let Some(case) = case {
            self.containers.debris(case, self.order, target, position, current);
        }
        let join = match current {
            Ok(Current { life, class, model }) => {
                self.candidates.entry(class).or_insert((0, ctx.tick(), target, life, model)).0 += 1;
                self.latest.insert(life, ctx.tick());
                Join::Candidate
            }
            Err(reason) => reason,
        };
        *self.joins.entry(join).or_default() += 1;
        Ok(())
    }
}

#[test]
fn debris_wire_projection_keeps_full_current_identity_and_visibility_epoch() {
    let life = Life { index: 247, serial: 6859, entered_at: 20, entered_order: 1 };
    let target = ((life.serial & 0x3ff) << 14) | life.index as u32;
    assert!(life.accepts(target, &life, 22));
    assert!(!life.accepts(target, &life, 19));
    assert!(!life.accepts(target ^ (1 << 14), &life, 22));
    assert!(!life.accepts(target ^ 1, &life, 22));
    assert!(!life.accepts(target | (1 << 24), &life, 22));
    assert!(target_index(0x00ff_ffff).is_none());
    let alias = Life { serial: life.serial + 1024, ..life };
    // Two full lifetimes can project to one wire handle. That does not
    // allow reuse of the earlier accepted join.
    assert!(alias.accepts(target, &alias, 22));
    assert!(!life.accepts(target, &alias, 22));
    let reentry = Life { entered_at: 23, entered_order: 2, ..life };
    assert!(!life.accepts(target, &reentry, 23));
    assert!(reentry.accepts(target, &reentry, 23));
    assert!(!life.accepts(target, &Life { entered_order: 4, ..life }, 22));
    let mut probe = Probe::default();
    probe.latest.insert(life, 22);
    assert!(!probe.retire(reentry, 23));
    assert!(probe.retire(life, 23));
    assert!(!probe.retire(life, 23));
}

fn scan_bundled_probe() -> anyhow::Result<Probe> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    let file = File::open(path)?;
    anyhow::ensure!(file.metadata()?.len() == 6_389_803, "unexpected bundled fixture length");
    let stream = BroadcastFile::start_reading(BufReader::new(file));
    let mut probe = Probe::default();
    let result = Parser::from_stream_with_visitor(stream, &mut probe)?.run_to_end();
    match result {
        Err(err) if err.is::<InspectionComplete>() => {}
        other => anyhow::bail!("bounded fixture did not reach command past {THROUGH}: {other:?}"),
    }
    Ok(probe)
}

// Separate assertions share one bounded decode when both gate filters run.
fn bundled_probe() -> anyhow::Result<&'static Probe> {
    static PROBE: OnceLock<Result<Probe, String>> = OnceLock::new();
    PROBE.get_or_init(|| scan_bundled_probe().map_err(|err| format!("{err:#}")))
        .as_ref().map_err(|err| anyhow::anyhow!("{err}"))
}

#[test]
#[ignore = "bounded bundled broadcast prefix, opt-in with serialized desktop gate"]
fn bundled_debris_packets_join_current_targets_without_inferred_death() -> anyhow::Result<()> {
    let probe = bundled_probe()?;
    assert_eq!((probe.seen, probe.wire_targets.len(), probe.ticks.len()), (84, 81, 67));
    assert_eq!((probe.ticks.first(), probe.ticks.last()), (Some(&111_966), Some(&THROUGH)));
    assert_eq!((probe.incomplete, probe.explicit_damage, probe.explicit_radial), (0, 37, 0));
    assert_eq!(probe.joins.values().sum::<usize>(), probe.seen);
    eprintln!("joins={:?} first by serializer (count,tick,wire_target,life,model)={:?}",
        probe.joins, probe.candidates);
    eprintln!("nearby deletes={} PVS leaves={} (no inferred death)", probe.deletes_after_packet,
        probe.leaves_after_packet);
    eprintln!("visible Sinner raw [vaultState,goldOnHit,hp,lifeState]={:?}", probe.vaults);
    assert!(probe.joins.contains_key(&Join::Candidate), "no current modeled 500 target in this prefix");
    Ok(())
}
