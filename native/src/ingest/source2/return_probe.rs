//! Opt-in data audit, never the source of a label, recommendation or verdict
//! about delivery. Inspect the same closed ticks as the normal feed. An absent
//! boolean, a trigger outside PVS or a recycled entity is not a destination.
use super::super::{FrameSink, MatchVisitor, demo_window};
use super::*;
use crate::{match_state::Frame, spatial::world};
use anyhow::{Result, ensure};
use haste::{
    demostream::CmdHeader,
    entities::DeltaHeader,
    parser::{Context, Parser, Visitor},
};
use prost::Message as _;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Role {
    slot: u8,
    controller: i32,
    team: u32,
    controller_serial: u32,
    pawn: u32,
    pawn_serial: u32,
    item: i32,
    item_serial: u32,
}

fn carrier(frame: &Frame) -> Option<(Role, [f32; 3])> {
    let [item] = frame.urns.as_slice() else {
        return None;
    };
    let UrnPhase::Carried { carrier_handle } = item.phase else {
        return None;
    };
    let mut owners = frame
        .players
        .iter()
        .filter(|p| p.pawn_handle == Some(carrier_handle));
    let p = owners.next()?;
    let serial = p.pawn_serial?;
    if owners.next().is_some()
        || !p.alive()
        || p.hidden
        || p.controller_index <= 0
        || !(1..=12).contains(&p.slot)
        || p.pawn_index <= 0
        || entity_index(carrier_handle) != Some(p.pawn_index)
        || serial & 0x3ff != carrier_handle >> 14
        || !p.position.into_iter().all(f32::is_finite)
        || item.position != p.position
    {
        return None;
    }
    Some((
        Role {
            slot: p.slot,
            controller: p.controller_index,
            team: p.team as u32,
            controller_serial: 0, // filled from the same closed entity table before comparison
            pawn: carrier_handle,
            pawn_serial: serial,
            item: item.entity_index,
            item_serial: item.serial,
        },
        p.position,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Destination {
    index: i32,
    serial: u32,
    team: u32,
    position: [f32; 3],
}

#[derive(Default)]
struct Log {
    at: Option<i32>,
    clock: Option<f64>,
    actor: Option<(Role, [f32; 3])>,
    urns: usize,
    checked: Vec<i32>,
    prior: Option<(Role, Destination, f64, f32)>,
    stable: usize,
    near: usize,
}

struct Probe {
    inner: MatchVisitor,
    from: i32,
    through: i32,
    triggers: HashMap<i32, u32>,
    state: Arc<Mutex<Log>>,
}

impl Probe {
    fn inspect(&mut self, ctx: &Context, tick: i32) -> Result<()> {
        let table = ctx
            .entities()
            .ok_or_else(|| anyhow::anyhow!("entity table missing"))?;
        let mut log = self.state.lock().unwrap();
        ensure!(log.at == Some(tick), "the frame and entity ticks differ");
        let mut list = Vec::new();
        let mut candidates = Vec::new();
        let mut indices: Vec<_> = self.triggers.iter().collect();
        indices.sort_unstable_by_key(|(i, _)| **i);
        let mut complete = !indices.is_empty();
        for (&idx, &serial) in indices {
            let item = table.get(&idx).filter(|e| {
                e.serial() == serial && e.serializer().serializer_name.hash == IDOL_RETURN_TRIGGER
            });
            let in_view = item.is_some() && !self.inner.outside_pvs.contains(&idx);
            let disabled = item.and_then(|e| boolean(e, fkey_from_path(&["m_bDisabled"])));
            let team = item.and_then(|e| unsigned(e, TEAM_NUM));
            let pos = item
                .and_then(|e| self.inner.world_origin.position(e))
                .filter(|xyz| xyz.iter().all(|v| v.is_finite()));
            list.push((idx, serial, in_view, disabled, team, pos));
            if !in_view || disabled.is_none() {
                complete = false;
            } else if disabled == Some(false) {
                if let (Some(team), Some(position)) = (team.filter(|&t| t != 0), pos) {
                    candidates.push(Destination {
                        index: idx,
                        serial,
                        team,
                        position,
                    });
                } else {
                    complete = false;
                }
            }
        }
        let actor = log.actor.and_then(|(mut role, position)| {
            use super::super::entities::{CONTROLLER, HANDLE};
            let controller = table.get(&role.controller)?;
            if !controller.serializer_name_heq(CONTROLLER)
                || unsigned(controller, HANDLE) != Some(role.pawn)
                || self.inner.outside_pvs.contains(&role.controller)
            {
                return None;
            }
            role.controller_serial = controller.serial();
            table
                .get(&role.item)
                .is_some_and(|e| {
                    e.serial() == role.item_serial
                        && e.serializer().serializer_name.hash == ABILITY_GOLDEN_IDOL
                        && unsigned(e, OWNER_ENTITY) == Some(role.pawn)
                        && !self.inner.outside_pvs.contains(&role.item)
                })
                .then_some((role, position))
        });
        let mut distance = None;
        let old = log.prior.take();
        if let (true, [dest], Some((role, pos)), Some(clock)) = (
            complete,
            candidates.as_slice(),
            actor,
            log.clock.filter(|v| v.is_finite()),
        ) {
            let metres = world(pos).distance(world(dest.position));
            distance = Some(metres);
            if let Some((r, previous, prior_clock, previous_metres)) = old
                && r == role
                && previous == *dest
                && log.checked.last().copied() == Some(tick - 16)
                && (clock - prior_clock - 0.25).abs() <= 2. / 64.
            {
                log.stable += 1;
                if metres <= 12. && previous_metres <= 12. {
                    log.near += 1;
                }
            }
            log.prior = Some((role, *dest, clock, metres));
        }
        println!(
            "t={tick} urns={} carrier={actor:?} triggers={list:?} distance_m={distance:?}",
            log.urns
        );
        log.checked.push(tick);
        Ok(())
    }
}

impl Visitor for Probe {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        let last = self.inner.last_tick;
        let result = self.inner.on_cmd(ctx, header, data);
        if last != self.inner.last_tick
            && let Some(tick) = self.inner.last_tick
            && (self.from..=self.through).contains(&tick)
            && tick % 16 == 1
        {
            self.inspect(ctx, tick)?;
        }
        result
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, e: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            self.triggers.remove(&e.index());
            if delta == DeltaHeader::CREATE
                && e.serializer().serializer_name.hash == IDOL_RETURN_TRIGGER
            {
                self.triggers.insert(e.index(), e.serial());
            }
        }
        self.inner.on_entity(ctx, delta, e)
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.inner.on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if kind == RETURN_IDOL_MSG {
            let msg = ReturnIdolMsg::decode(data).ok();
            println!(
                "return_idol t={} enabled={:?} index={:?} position={:?}",
                ctx.tick(),
                msg.as_ref().and_then(|m| m.location_enabled),
                msg.as_ref().and_then(|m| m.location_index),
                msg.and_then(|m| m.return_location).map(|p| (p.x, p.y, p.z))
            );
        }
        self.inner.on_packet(ctx, kind, data)
    }
}

#[test]
#[ignore = "set DM_URN_REPLAY and DM_URN_TICK=1+16k for an isolated availability audit"]
fn inspect_return_trigger_at_a_closed_urn_frame() -> Result<()> {
    let path = std::path::PathBuf::from(
        std::env::var_os("DM_URN_REPLAY")
            .ok_or_else(|| anyhow::anyhow!("DM_URN_REPLAY is missing"))?,
    );
    let at = std::env::var("DM_URN_TICK")?.parse::<i32>()?;
    ensure!((129..=1_000_000).contains(&at) && at % 16 == 1);
    let (from, through) = (at - 128, at + 128);
    let state = Arc::<Mutex<Log>>::default();
    let seen = state.clone();
    let inner = MatchVisitor::new(FrameSink::Inspect {
        through,
        inspect: Box::new(move |frame| {
            if frame.tick >= from && frame.tick % 16 == 1 {
                let mut log = seen.lock().unwrap();
                log.at = Some(frame.tick);
                log.clock = frame.match_time_secs;
                log.actor = carrier(frame);
                log.urns = frame.urns.len();
            }
            true
        }),
    });
    let visitor = Probe {
        inner,
        from,
        through,
        triggers: HashMap::new(),
        state: state.clone(),
    };
    let mut parser = Parser::from_stream_with_visitor(demo_window::open_demo(&path)?, visitor)?;
    if let Err(e) = parser.run_to_end()
        && !e.is::<demo_window::InspectionComplete>()
    {
        return Err(e);
    }
    let log = state.lock().unwrap();
    assert_eq!(
        log.checked,
        (from..=through).step_by(16).collect::<Vec<_>>()
    );
    println!(
        "closed={} stable={} near={} (not a delivery)",
        log.checked.len(),
        log.stable,
        log.near
    );
    Ok(())
}
