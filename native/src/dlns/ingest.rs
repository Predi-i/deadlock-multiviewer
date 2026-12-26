//! Direct combat & objective event extraction for the live 4 Hz observation ring.
use super::{Hit, Kill, STEP};
use crate::{
    SLOT_COUNT,
    ingest::{CombatKind, CombatPacket, PawnId},
    match_state::{
        BossPhase, Frame, Objective, ObjectiveKind, Player,
        pickups::{PickupVisualKind, UrnPhase},
    },
    spatial::world,
};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Events {
    pub hits: Vec<Hit>,
    pub kills: Vec<Kill>,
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

impl Events {
    pub(super) fn record_sealed(&mut self, sample: &[Player], at: &Frame, packet: CombatPacket) {
        if at.tick != packet.tick {
            return;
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
            return;
        };
        if a == b || attacker == victim {
            return;
        }
        let tick = packet.tick;
        match packet.kind {
            CombatKind::Damage { damage, max_hp } if damage > 0 && max_hp > 0 => {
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
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct ObjectiveObservation {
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

    fn read(tick: i32, o: &Objective) -> Option<Self> {
        (Self::tracks(o.kind) && o.max_hp > 1 && (0..=o.max_hp).contains(&o.hp)).then_some(Self {
            tick,
            entity_index: o.entity_index,
            serial: o.serial,
            kind: o.kind,
            hp: o.hp,
            max_hp: o.max_hp,
        })
    }

    fn damaged_delta(self, prev: Self) -> i32 {
        if prev.tick.checked_add(STEP) == Some(self.tick)
            && prev.entity_index == self.entity_index
            && prev.serial == self.serial
            && prev.kind == self.kind
            && prev.max_hp == self.max_hp
            && prev.hp > self.hp
        {
            prev.hp - self.hp
        } else {
            0
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ObjectiveSample {
    pub objective_mask: [bool; SLOT_COUNT],
    pub midboss_hp_pct: u8,
    pub midboss_damage: i32,
    pub midboss_pit_slots: u16,
    pub midboss_pit_both_teams: bool,
    pub rejuv_active: bool,
    pub rejuv_slots: u16,
    pub patron_under_attack: bool,
    pub patron_slots: u16,
    pub patron_contested_slots: u16,
    pub walker_contested_slots: u16,
    pub walker_falling: bool,
    pub urn_slots: u16,
}

impl Default for ObjectiveSample {
    fn default() -> Self {
        Self {
            objective_mask: [false; SLOT_COUNT],
            midboss_hp_pct: u8::MAX,
            midboss_damage: 0,
            midboss_pit_slots: 0,
            midboss_pit_both_teams: false,
            rejuv_active: false,
            rejuv_slots: 0,
            patron_under_attack: false,
            patron_slots: 0,
            patron_contested_slots: 0,
            walker_contested_slots: 0,
            walker_falling: false,
            urn_slots: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct ObjectiveHistory(HashMap<i32, ObjectiveObservation>);

impl ObjectiveHistory {
    pub(super) fn sample(&mut self, frame: &Frame) -> ObjectiveSample {
        let mut out = ObjectiveSample::default();
        for objective in &frame.objectives {
            let Some(now) = ObjectiveObservation::read(frame.tick, objective) else {
                if ObjectiveObservation::tracks(objective.kind) {
                    self.0.remove(&objective.entity_index);
                }
                continue;
            };
            let delta = self
                .0
                .insert(objective.entity_index, now)
                .map_or(0, |prev| now.damaged_delta(prev));
            let point = world(objective.position);
            if objective.kind == ObjectiveKind::MidBoss {
                if delta > 0 {
                    out.midboss_damage = out.midboss_damage.saturating_add(delta);
                }
                if objective.max_hp > 0 {
                    let pct = ((objective.hp.max(0) as i64 * 100) / objective.max_hp as i64)
                        .clamp(0, 100) as u8;
                    out.midboss_hp_pct = out.midboss_hp_pct.min(pct);
                }
                // Only inspect the MidBoss pit when the boss is actually taking damage or noticeably hurt (<92% HP).
                let boss_engaged = delta > 0
                    || (objective.max_hp > 0 && objective.hp <= objective.max_hp * 92 / 100);
                if boss_engaged {
                    let mut team2 = false;
                    let mut team3 = false;
                    for player in &frame.players {
                        if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                            && slot < SLOT_COUNT
                            && player.alive()
                            && !player.hidden
                        {
                            let p = world(player.position);
                            let dx = p.x - point.x;
                            let dz = p.z - point.z;
                            let dy = (p.y - point.y).abs();
                            // Actual MidBoss pit bounds (exclude mid-lane bridge/rooftops above).
                            if dy <= 6.5 && (dx * dx + dz * dz) <= 18.0 * 18.0 {
                                if delta > 0 {
                                    out.objective_mask[slot] = true;
                                }
                                out.midboss_pit_slots |= 1u16 << slot;
                                if player.team == 2 {
                                    team2 = true;
                                } else if player.team == 3 {
                                    team3 = true;
                                }
                            }
                        }
                    }
                    if team2 && team3 {
                        out.midboss_pit_both_teams = true;
                    }
                }
            } else if objective.kind == ObjectiveKind::Patron && delta > 0 {
                let hp_pct = ((objective.hp.max(0) as i64 * 100) / objective.max_hp.max(1) as i64)
                    .clamp(0, 100);
                let weakened_threat = objective.phase == BossPhase::Second && hp_pct <= 70;
                let mut nearby = 0u16;
                let mut team2 = false;
                let mut team3 = false;
                for player in &frame.players {
                    if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                        && slot < SLOT_COUNT
                        && player.alive()
                        && !player.hidden
                        && world(player.position).distance(point) <= 24.0
                    {
                        out.objective_mask[slot] = true;
                        nearby |= 1u16 << slot;
                        if player.team == 2 {
                            team2 = true;
                        } else if player.team == 3 {
                            team3 = true;
                        }
                        if weakened_threat {
                            out.patron_slots |= 1u16 << slot;
                        }
                    }
                }
                if weakened_threat && out.patron_slots != 0 {
                    out.patron_under_attack = true;
                } else if !weakened_threat && hp_pct <= 60 && team2 && team3 {
                    // Phase-1 Patron or Shrine actively contested by both teams.
                    out.patron_contested_slots |= nearby;
                }
            } else if objective.kind == ObjectiveKind::Walker && delta > 0 {
                let hp_pct = ((objective.hp.max(0) as i64 * 100) / objective.max_hp.max(1) as i64)
                    .clamp(0, 100);
                let mut nearby = 0u16;
                let mut team2 = false;
                let mut team3 = false;
                for player in &frame.players {
                    if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                        && slot < SLOT_COUNT
                        && player.alive()
                        && !player.hidden
                    {
                        let wp = world(player.position);
                        if wp.distance(point) <= 20.0 {
                            out.objective_mask[slot] = true;
                        }
                        if hp_pct <= 55 {
                            let dx = wp.x - point.x;
                            let dz = wp.z - point.z;
                            let dy = (wp.y - point.y).abs();
                            if dy <= 10.0 && (dx * dx + dz * dz) <= 22.0 * 22.0 {
                                nearby |= 1u16 << slot;
                                if player.team == 2 {
                                    team2 = true;
                                } else if player.team == 3 {
                                    team3 = true;
                                }
                            }
                        }
                    }
                }
                // Only flag contested Walker fights (both teams present, never solo splitpush).
                if hp_pct <= 55 && team2 && team3 {
                    out.walker_contested_slots |= nearby;
                    if hp_pct <= 25 {
                        out.walker_falling = true;
                    }
                }
            } else if delta > 0 {
                for player in &frame.players {
                    if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                        && slot < SLOT_COUNT
                        && player.alive()
                        && !player.hidden
                        && world(player.position).distance(point) <= 20.0
                    {
                        out.objective_mask[slot] = true;
                    }
                }
            }
        }
        self.0.retain(|_, o| o.tick == frame.tick);

        // Rejuvenator crystal drop/contest after MidBoss kill — top-priority tournament highlight!
        for pickup in &frame.pickups {
            if matches!(pickup.kind, PickupVisualKind::Rejuvenator { .. }) {
                let wp = world(pickup.position);
                let mut nearby = 0u16;
                for player in &frame.players {
                    if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                        && slot < SLOT_COUNT
                        && player.alive()
                        && !player.hidden
                    {
                        let p = world(player.position);
                        let dx = p.x - wp.x;
                        let dz = p.z - wp.z;
                        let dy = (p.y - wp.y).abs();
                        if dy <= 10.0 && (dx * dx + dz * dz) <= 22.0 * 22.0 {
                            out.objective_mask[slot] = true;
                            nearby |= 1u16 << slot;
                        }
                    }
                }
                if nearby != 0 {
                    out.rejuv_active = true;
                    out.rejuv_slots |= nearby;
                }
            }
        }

        for urn in &frame.urns {
            let (handle, active_phase) = match urn.phase {
                UrnPhase::Carried { carrier_handle } => (Some(carrier_handle), true),
                UrnPhase::PickingUp { picker_handle, .. } => (Some(picker_handle), true),
                _ => (None, false),
            };
            let point = handle
                .and_then(|h| frame.players.iter().find(|p| p.pawn_handle == Some(h)))
                .map_or(urn.position, |p| p.position);
            let wp = world(point);
            let near_altar = frame
                .urn_return
                .as_ref()
                .is_some_and(|altar| world(altar.position).distance(wp) <= 22.0);
            let mut team2 = false;
            let mut team3 = false;
            let mut nearby = 0u16;
            for player in &frame.players {
                if let Some(slot) = player.slot.checked_sub(1).map(usize::from)
                    && slot < SLOT_COUNT
                    && player.alive()
                    && !player.hidden
                    && world(player.position).distance(wp) <= 18.0
                {
                    out.objective_mask[slot] = true;
                    nearby |= 1u16 << slot;
                    if player.team == 2 {
                        team2 = true;
                    } else if player.team == 3 {
                        team3 = true;
                    }
                }
            }
            if active_phase && (near_altar || (team2 && team3)) {
                out.urn_slots |= nearby;
            }
        }
        out
    }
}
