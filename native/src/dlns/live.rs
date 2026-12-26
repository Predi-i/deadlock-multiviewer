//! Full-lead (up to 45 s) live 4 Hz observation ring buffer.
//! Runs on the existing SourceTV/demo decode worker with zero second decoder,
//! capturing 3D BVH frustum visibility (`geometry::sample`) alongside rich
//! game signals (PvP hits/kills, ultimates, low-HP, MidBoss, Urn, parries).

use super::{
    Hit, Kill, STEP, Sample, geometry,
    ingest::{Events, ObjectiveHistory},
};
use crate::{
    SLOT_COUNT,
    camera_clip::CameraClip,
    ingest::CombatPacket,
    match_state::{EffectKind, Frame, LIVE_HISTORY_SECS, Player, animation::ParryResult},
};
use std::{
    collections::VecDeque,
    time::Instant,
};

const MAX_BINS: usize = (LIVE_HISTORY_SECS * 4.0) as usize + 8;
const BURST_CAP: usize = 1024;

/// Confirmed hero-vs-hero parry (melee stun deflection or reflected ability).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParryEvent {
    /// Slot (0..11) of the defender who executed the parry.
    pub defender: usize,
    /// Slot (0..11) of the stunned melee attacker (`None` for reflected-ability parries).
    pub victim: Option<usize>,
    /// True for Spellbreaker / reflected-ability parries (`ParryResult::ReflectedAbility`).
    pub reflected: bool,
}

/// Lives on the existing decode worker. Aggregates 16-tick (0.25 s) windows
/// into rich 4 Hz `Observation` bins without dropping the full 19–25 s lead.
pub(crate) struct Tap {
    clip: CameraClip,
    arrival: Option<Instant>,
    previous: Option<i32>,
    actors: Vec<Player>,
    history: ObjectiveHistory,
    packets: Vec<CombatPacket>,
    pending_hits: Vec<Hit>,
    pending_kills: Vec<Kill>,
    pending_ults: u16,
    prev_ult_active: u16,
    pending_parries: u16,
    pending_parry_events: Vec<ParryEvent>,
}

/// One sealed 4 Hz (0.25 s) snapshot of world visibility + combat/objective signals.
#[derive(Clone, Debug)]
pub(crate) struct Observation {
    pub tick: i32,
    #[allow(dead_code)]
    pub clock: Option<f64>,
    pub arrived: Option<Instant>,
    pub grid: Option<Box<Sample>>,
    pub hits: Vec<Hit>,
    pub kills: Vec<Kill>,
    pub ult_mask: u16,
    pub low_hp_mask: u16,
    pub parry_mask: u16,
    pub parries: Vec<ParryEvent>,
    pub positions: [[f32; 3]; SLOT_COUNT],
    pub pos_valid: u16,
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
    pub hp_pct: [u8; SLOT_COUNT],
}

impl Tap {
    pub(crate) fn new(clip: CameraClip) -> Self {
        Self {
            clip,
            arrival: None,
            previous: None,
            actors: Vec::new(),
            history: ObjectiveHistory::default(),
            packets: Vec::new(),
            pending_hits: Vec::new(),
            pending_kills: Vec::new(),
            pending_ults: 0,
            prev_ult_active: 0,
            pending_parries: 0,
            pending_parry_events: Vec::new(),
        }
    }

    pub(crate) fn received(&mut self, now: Instant) {
        self.arrival = Some(now);
    }

    pub(crate) fn packet(&mut self, packet: anyhow::Result<Option<CombatPacket>>) {
        if let Ok(Some(p)) = packet
            && self.packets.len() < BURST_CAP
        {
            self.packets.push(p);
        }
    }

    pub(crate) fn seal_with_lane(
        &mut self,
        frame: &Frame,
        pose_known: bool,
        _lane: Vec<crate::ingest::PawnId>,
    ) -> Option<Observation> {
        let tick = frame.tick;
        if self.previous.and_then(|t| t.checked_add(1)) != Some(tick) {
            self.actors.clear();
            self.history = ObjectiveHistory::default();
            self.pending_hits.clear();
            self.pending_kills.clear();
            self.pending_ults = 0;
            self.prev_ult_active = 0;
            self.pending_parries = 0;
            self.pending_parry_events.clear();
        }
        self.previous = Some(tick);

        // Track ultimates (rising edge or Ultimate effect) and parries on every 64 Hz tick.
        for eff in &frame.effects {
            if eff.kind == EffectKind::Ultimate
                && let Some(slot) = eff.slot.and_then(|s| s.checked_sub(1)).map(usize::from)
                && slot < SLOT_COUNT
            {
                self.pending_ults |= 1u16 << slot;
            }
        }
        let mut cur_ult_active = 0u16;
        for p in &frame.players {
            if let Some(slot) = p.slot.checked_sub(1).map(usize::from)
                && slot < SLOT_COUNT
                && p.alive()
                && !p.hidden
            {
                if p.flags.ult_active {
                    let bit = 1u16 << slot;
                    cur_ult_active |= bit;
                    if (self.prev_ult_active & bit) == 0 {
                        self.pending_ults |= bit;
                    }
                }
                if let Some(def_handle) = p.animation.parried_by {
                    let def_slot = frame
                        .players
                        .iter()
                        .find(|q| q.pawn_handle == Some(def_handle) && q.alive() && !q.hidden)
                        .and_then(|q| q.slot.checked_sub(1).map(usize::from))
                        .filter(|&s| s < SLOT_COUNT && s != slot);
                    if let Some(defender) = def_slot {
                        self.pending_parries |= (1u16 << defender) | (1u16 << slot);
                        let ev = ParryEvent {
                            defender,
                            victim: Some(slot),
                            reflected: false,
                        };
                        if !self.pending_parry_events.contains(&ev) {
                            self.pending_parry_events.push(ev);
                        }
                    } else {
                        self.pending_parries |= 1u16 << slot;
                    }
                }
                if let Some(guard) = p.animation.guard
                    && let Some((res_tick, ParryResult::ReflectedAbility)) = guard.result
                    && res_tick == tick
                {
                    self.pending_parries |= 1u16 << slot;
                    let ev = ParryEvent {
                        defender: slot,
                        victim: None,
                        reflected: true,
                    };
                    if !self.pending_parry_events.contains(&ev) {
                        self.pending_parry_events.push(ev);
                    }
                }
            }
        }
        self.prev_ult_active = cur_ult_active;

        // Resolve combat packets against current roster.
        if self.actors.is_empty() {
            self.actors.clone_from(&frame.players);
        }
        let mut events = Events::default();
        for packet in self.packets.drain(..) {
            events.record_sealed(&self.actors, frame, packet);
        }
        self.pending_hits.extend(events.hits);
        self.pending_kills.extend(events.kills);

        if tick.rem_euclid(STEP) != 1 {
            return None;
        }

        self.actors.clone_from(&frame.players);
        let obj = self.history.sample(frame);
        let grid = if pose_known {
            geometry::sample(frame, &self.clip).map(|mut row| {
                row.objective = obj.objective_mask;
                Box::new(row)
            })
        } else {
            None
        };

        let mut low_hp_mask = 0u16;
        let mut hp_pct = [0u8; SLOT_COUNT];
        let mut positions = [[0.0f32; 3]; SLOT_COUNT];
        let mut pos_valid = 0u16;
        for p in &frame.players {
            if let Some(slot) = p.slot.checked_sub(1).map(usize::from)
                && slot < SLOT_COUNT
            {
                if p.alive() && !p.hidden {
                    let wp = crate::spatial::world(p.position);
                    positions[slot] = [wp.x, wp.y, wp.z];
                    pos_valid |= 1u16 << slot;
                }
                if p.alive() && p.max_hp > 0 {
                    let pct = ((p.hp.max(0) as i64 * 100) / p.max_hp as i64).clamp(0, 100) as u8;
                    hp_pct[slot] = pct;
                    if pct < 25 && p.flags.in_combat {
                        low_hp_mask |= 1u16 << slot;
                    }
                }
            }
        }

        Some(Observation {
            tick,
            clock: frame.match_time_secs.filter(|s| s.is_finite()),
            arrived: self.arrival.or_else(|| Some(Instant::now())),
            grid,
            hits: std::mem::take(&mut self.pending_hits),
            kills: std::mem::take(&mut self.pending_kills),
            ult_mask: std::mem::take(&mut self.pending_ults),
            low_hp_mask,
            parry_mask: std::mem::take(&mut self.pending_parries),
            parries: std::mem::take(&mut self.pending_parry_events),
            positions,
            pos_valid,
            midboss_hp_pct: obj.midboss_hp_pct,
            midboss_damage: obj.midboss_damage,
            midboss_pit_slots: obj.midboss_pit_slots,
            midboss_pit_both_teams: obj.midboss_pit_both_teams,
            rejuv_active: obj.rejuv_active,
            rejuv_slots: obj.rejuv_slots,
            patron_under_attack: obj.patron_under_attack,
            patron_slots: obj.patron_slots,
            patron_contested_slots: obj.patron_contested_slots,
            walker_contested_slots: obj.walker_contested_slots,
            walker_falling: obj.walker_falling,
            urn_slots: obj.urn_slots,
            hp_pct,
        })
    }
}

/// Rolling 4 Hz ring buffer (~45 s) holding all decoded observations up to the
/// live SourceTV head. Never clips lead at 19.75 s or discrete horizon cliffs.
#[derive(Default)]
pub(crate) struct Monitor {
    bins: VecDeque<Observation>,
}

impl Monitor {
    pub(crate) fn clear(&mut self) {
        self.bins.clear();
    }

    pub(crate) fn push(&mut self, bin: Observation) {
        if let Some(back) = self.bins.back()
            && bin.tick <= back.tick
        {
            self.bins.clear();
        }
        if self.bins.len() >= MAX_BINS {
            self.bins.pop_front();
        }
        self.bins.push_back(bin);
    }

    pub(crate) fn bins(&self) -> &VecDeque<Observation> {
        &self.bins
    }

    /// Index of the 4 Hz bin closest to (and `<=`) `cursor_tick`.
    pub(crate) fn index_at(&self, cursor_tick: i32) -> Option<usize> {
        if self.bins.is_empty() {
            return None;
        }
        let pos = self.bins.partition_point(|b| b.tick <= cursor_tick);
        pos.checked_sub(1)
    }

    /// Available future lead in seconds ahead of `cursor_tick`.
    pub(crate) fn lead_secs(&self, cursor_tick: i32) -> Option<f32> {
        let head = self.bins.back()?;
        let diff = head.tick - cursor_tick;
        (diff >= 0).then_some(diff as f32 / 64.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_obs(tick: i32) -> Observation {
        Observation {
            tick,
            clock: Some(tick as f64 / 64.0),
            arrived: Some(Instant::now()),
            grid: None,
            hits: Vec::new(),
            kills: Vec::new(),
            ult_mask: 0,
            low_hp_mask: 0,
            parry_mask: 0,
            parries: Vec::new(),
            positions: [[0.0; 3]; SLOT_COUNT],
            pos_valid: 0,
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
            hp_pct: [100; SLOT_COUNT],
        }
    }

    #[test]
    fn monitor_retains_full_25s_plus_lookahead_without_old_79_bin_cliff() {
        let mut mon = Monitor::default();
        // Push 140 bins = 35 seconds at 4 Hz (STEP = 16 ticks).
        for i in 0..140 {
            mon.push(blank_obs(1001 + i * STEP));
        }
        assert_eq!(mon.bins().len(), 140);
        // Cursor at t = 10s (bin 40) -> 24.75s of lookahead remaining.
        let cursor = 1001 + 40 * STEP;
        assert_eq!(mon.index_at(cursor), Some(40));
        let lead = mon.lead_secs(cursor).expect("lead");
        assert!((lead - 24.75).abs() < 1e-3, "expected 24.75s lead, got {lead}");
    }

    #[test]
    fn monitor_resets_cleanly_on_non_monotonic_tick() {
        let mut mon = Monitor::default();
        mon.push(blank_obs(5001));
        mon.push(blank_obs(5017));
        assert_eq!(mon.bins().len(), 2);
        mon.push(blank_obs(1001));
        assert_eq!(mon.bins().len(), 1);
        assert_eq!(mon.bins()[0].tick, 1001);
    }
}
