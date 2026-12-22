//! Direct, time-local observations for the planner. No post-match metadata,
//! recorded camera path, or screen-space damage effects enter this module.
use super::planner::{Hit, Kill};
use crate::{
    SLOT_COUNT,
    ingest::{CombatKind, CombatPacket, DemoReadControl, PawnId, scan_combat_window_controlled},
    match_state::{Frame, Objective, ObjectiveKind, Player, pickups::UrnPhase},
    spatial::world,
};
use anyhow::Result;
use std::{collections::HashMap, path::Path};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) fn check_apac(events: &Events) {
    tests::check_apac(events);
}

#[derive(Default)]
pub(crate) struct Events {
    /// Raw replay playback remains possible without time-local scoring.
    pub(super) review_only: bool,
    pub hits: Vec<Hit>,
    pub kills: Vec<Kill>,
    /// Separate data, not a feature of the frozen comparison policies.
    pub towers: Vec<(i32, super::guardian::Pulse)>,
    /// Camera-specific lane pressure for replay pacing only, independent of the low-HP HUD.
    pub lane_hits: Vec<(i32, u16)>,
    /// Anonymous event tick and validity. Never used to score a camera.
    pub(super) boss_stamps: Vec<(i32, bool)>,
    /// Sparse, undilated 4 Hz objective pulses. Apply +/-8 only within the
    /// caller's measured ingress horizon, never over the entire recording.
    pub objectives: Vec<(i32, [bool; SLOT_COUNT])>,
    /// Diagnostic only. Do not assign a ranking weight or impute missing values.
    pub net_worth: Vec<(i32, [Option<i32>; SLOT_COUNT])>,
}

pub(crate) fn load(
    path: &Path,
    start: i32,
    end: i32,
    preview_end: i32,
    control: Option<DemoReadControl>,
) -> Result<(Vec<Frame>, Events)> {
    let window = scan_combat_window_controlled(path, start, end, preview_end, control)?;
    if window.review_only {
        // Preserve the actual timestamps and visual effects once. Do not feed
        // a sparse vector into the tick-indexed event or objective trackers.
        return Ok((
            window.frames,
            Events {
                review_only: true,
                ..Default::default()
            },
        ));
    }
    let mut events = Events {
        net_worth: window.net_worth,
        boss_stamps: window.boss_stamps,
        ..Default::default()
    };
    // The operator cannot see an outcome after the last displayed tick.
    // Read-ahead supplies geometry, clock and continuity, not off-screen scores.
    for packet in window.packets.into_iter().take_while(|p| p.tick <= end) {
        events.record(&window.frames, packet);
    }
    events.net_worth.retain(|(tick, _)| *tick <= end);
    let mut history = ObjectiveHistory::default();
    // CombatWindow fills these only from exactly start - STEP; a missing
    // earlier sample must not manufacture a pulse on the first visible frame.
    if let Some(prior_tick) = window
        .frames
        .first()
        .and_then(|f| f.tick.checked_sub(super::window::STEP))
    {
        for objective in &window.prior_objectives {
            history.damaged(prior_tick, objective);
        }
    }
    let mut watch = super::guardian::Pressure::default();
    for (i, frame) in window
        .frames
        .iter()
        .step_by(16)
        .take_while(|f| f.tick <= end)
        .enumerate()
    {
        let lane = window
            .lane_guardians
            .get(i)
            .filter(|(tick, _)| *tick == frame.tick)
            .map_or(&[] as &[PawnId], |(_, ids)| ids.as_slice());
        let uninterrupted =
            i > 0 && super::window::clock_ok(&window.frames, &[], i * 16 - 16, i * 16);
        let barracks = window
            .barracks
            .get(i)
            .filter(|(tick, _)| *tick == frame.tick)
            .map_or(&[] as &[PawnId], |(_, ids)| ids.as_slice());
        let tower = watch.observe(frame, lane, barracks, uninterrupted);
        if uninterrupted
            && let Some((prev_tick, previous)) = window.lane_guardians.get(i - 1)
            && *prev_tick == frame.tick - 16
        {
            let mask =
                super::guardian::facing_damage(&window.frames[(i - 1) * 16], frame, previous, lane);
            if mask != 0 {
                events.lane_hits.push((frame.tick, mask));
            }
        }
        if tower.team.is_some() || tower.recent_hit {
            events.towers.push((frame.tick, tower));
        }
        let mask = history.sample(frame);
        if mask.iter().any(|&active| active) {
            events.objectives.push((frame.tick, mask));
        }
    }
    Ok((window.frames, events))
}

fn owner(players: &[Player], id: PawnId) -> Option<&Player> {
    let mut matches = players.iter().filter(|p| p.pawn_index == id.index);
    let p = matches.next()?;
    (matches.next().is_none()
        && p.pawn_serial == Some(id.serial)
        && (1..=SLOT_COUNT as u8).contains(&p.slot)
        && players.iter().filter(|q| q.slot == p.slot).count() == 1
        && matches!(p.team, 2 | 3))
    .then_some(p)
}

/// Only unresolved direct pawn evidence invalidates a sealed source tick.
/// Non-PvP input is expected and must not interrupt a valid observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Attribution {
    Recorded,
    NonPvp,
    Unresolved,
}

impl Events {
    fn record(&mut self, frames: &[Frame], packet: CombatPacket) {
        // dlns_views.py and dlns_rank.py resolve entity IDs against the last
        // 1 + 16k sample, not the next sample. Also reject an intervening
        // transfer, leave or entity reuse at the packet's actual sealed tick.
        let Some(first) = frames.first() else { return };
        let Some(i) = packet
            .tick
            .checked_sub(first.tick)
            .and_then(|i| usize::try_from(i).ok())
        else {
            return;
        };
        let Some(at) = frames.get(i).filter(|f| f.tick == packet.tick) else {
            return;
        };
        let sample = &frames[i / 16 * 16];
        self.record_sealed(&sample.players, at, packet);
    }

    pub(super) fn record_sealed(
        &mut self,
        sample: &[Player],
        at: &Frame,
        packet: CombatPacket,
    ) -> Attribution {
        if at.tick != packet.tick {
            return Attribution::Unresolved;
        }
        let resolve = |pawn| {
            let p = owner(sample, pawn)?;
            let current = owner(&at.players, pawn)?;
            (p.same_pawn(current) && p.controller_index == current.controller_index)
                .then_some((usize::from(p.slot - 1), p.team))
        };
        let (Some((attacker, a)), Some((victim, b))) =
            (resolve(packet.attacker), resolve(packet.victim))
        else {
            return Attribution::Unresolved;
        };
        if a == b || attacker == victim {
            return Attribution::NonPvp;
        }
        let tick = packet.tick;
        match packet.kind {
            CombatKind::Damage { damage, max_hp } => {
                self.hits.push(Hit {
                    tick,
                    attacker,
                    victim,
                    damage,
                    max_hp,
                });
            }
            CombatKind::Kill => self.kills.push(Kill {
                tick,
                killer: attacker,
                victim,
            }),
        }
        Attribution::Recorded
    }
}

#[derive(Clone, Copy)]
pub(super) struct ObjectiveObservation {
    tick: i32,
    entity_index: i32,
    serial: u32,
    kind: ObjectiveKind,
    hp: i32,
    max_hp: i32,
}

impl ObjectiveObservation {
    fn tracks(kind: ObjectiveKind) -> bool {
        matches!(
            kind,
            ObjectiveKind::Walker | ObjectiveKind::MidBoss | ObjectiveKind::Patron
        )
    }

    pub(super) fn read(tick: i32, o: &Objective) -> Option<Self> {
        // Normalized healthless geometry carries 1/1 as a rendering sentinel.
        // No measured HP pool means no evidence of damage.
        (Self::tracks(o.kind) && o.max_hp > 1 && (0..=o.max_hp).contains(&o.hp))
            .then_some(Self {
                tick,
                entity_index: o.entity_index,
                serial: o.serial,
                kind: o.kind,
                hp: o.hp,
                max_hp: o.max_hp,
            })
    }

    pub(super) fn damaged_since(self, prev: Self) -> bool {
        prev.tick.checked_add(super::window::STEP) == Some(self.tick)
            && prev.entity_index == self.entity_index
            && prev.serial == self.serial
            && prev.kind == self.kind
            && prev.max_hp == self.max_hp
            && prev.hp > self.hp
    }
}

#[derive(Default)]
pub(super) struct ObjectiveHistory(HashMap<i32, ObjectiveObservation>);

impl ObjectiveHistory {
    fn damaged(&mut self, tick: i32, o: &Objective) -> bool {
        let Some(now) = ObjectiveObservation::read(tick, o) else {
            if ObjectiveObservation::tracks(o.kind) {
                self.0.remove(&o.entity_index);
            }
            return false;
        };
        self.0
            .insert(o.entity_index, now)
            .is_some_and(|prev| now.damaged_since(prev))
    }

    pub(super) fn sample(&mut self, frame: &Frame) -> [bool; SLOT_COUNT] {
        let mut mask = [false; SLOT_COUNT];
        let mut mark = |position, metres, require_active_pawn: bool| {
            let point = world(position);
            for player in &frame.players {
                if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                    && slot < SLOT_COUNT
                    && (!require_active_pawn || (player.alive() && !player.hidden))
                    && world(player.position).distance(point) <= metres
                {
                    mask[slot] = true;
                }
            }
        };
        for objective in &frame.objectives {
            if self.damaged(frame.tick, objective) {
                // Proximity of an inactive pawn/corpse is not a camera measurement.
                mark(objective.position, 20., true);
            }
        }
        self.0.retain(|_, o| o.tick == frame.tick);
        for urn in &frame.urns {
            let handle = match urn.phase {
                UrnPhase::Carried { carrier_handle } => Some(carrier_handle),
                UrnPhase::PickingUp { picker_handle, .. } => Some(picker_handle),
                _ => None,
            };
            let point = handle
                .and_then(|h| frame.players.iter().find(|p| p.pawn_handle == Some(h)))
                .map_or(urn.position, |p| p.position);
            mark(point, 12., false);
        }
        mask
    }
}
