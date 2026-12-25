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
    match_state::{EffectKind, Frame, LIVE_HISTORY_SECS, Player},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_BINS: usize = (LIVE_HISTORY_SECS * 4.0) as usize + 8;
const STALE: Duration = Duration::from_secs(8);
const BURST_CAP: usize = 1024;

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
    pending_parries: u16,
}

/// One sealed 4 Hz (0.25 s) snapshot of world visibility + combat/objective signals.
#[derive(Clone, Debug)]
pub(crate) struct Observation {
    pub tick: i32,
    pub clock: Option<f64>,
    pub arrived: Option<Instant>,
    pub grid: Option<Box<Sample>>,
    pub hits: Vec<Hit>,
    pub kills: Vec<Kill>,
    pub ult_mask: u16,
    pub low_hp_mask: u16,
    pub parry_mask: u16,
    pub midboss_damage: i32,
    pub midboss_contested: bool,
    pub midboss_slots: u16,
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
            pending_parries: 0,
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
            self.pending_parries = 0;
        }
        self.previous = Some(tick);

        // Track ultimates and parries on every 64 Hz tick so short casts are never missed.
        for eff in &frame.effects {
            if eff.kind == EffectKind::Ultimate
                && let Some(slot) = eff.slot.and_then(|s| s.checked_sub(1)).map(usize::from)
                && slot < SLOT_COUNT
            {
                self.pending_ults |= 1u16 << slot;
            }
        }
        for p in &frame.players {
            if let Some(slot) = p.slot.checked_sub(1).map(usize::from)
                && slot < SLOT_COUNT
                && p.alive()
                && !p.hidden
            {
                if p.flags.ult_active {
                    self.pending_ults |= 1u16 << slot;
                }
                if p.animation.parried_by.is_some() {
                    self.pending_parries |= 1u16 << slot;
                }
            }
        }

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
        for p in &frame.players {
            if let Some(slot) = p.slot.checked_sub(1).map(usize::from)
                && slot < SLOT_COUNT
            {
                if p.alive() && p.max_hp > 0 {
                    let pct = ((p.hp.max(0) as i64 * 100) / p.max_hp as i64).clamp(0, 100) as u8;
                    hp_pct[slot] = pct;
                    if pct < 30 {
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
            midboss_damage: obj.midboss_damage,
            midboss_contested: obj.midboss_contested,
            midboss_slots: obj.midboss_slots,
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

    pub(crate) fn is_fresh(&self, now: Instant) -> bool {
        self.bins.back().is_some_and(|head| {
            head.arrived
                .and_then(|at| now.checked_duration_since(at))
                .is_some_and(|age| age < STALE)
        })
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
