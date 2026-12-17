//! Passive SourceTV observations. The producer owns the BVH handle and
//! samples only sealed ticks. There are deliberately no camera/OBS commands
//! here. Observed feed lead is relative to the game client, not OBS output.
use super::{
    geometry,
    ingest::{Attribution, Events, ObjectiveHistory},
    planner::{Hit, Kill, Sample},
    window::{RESERVE, STEP},
};
use crate::{
    SLOT_COUNT,
    camera_clip::CameraClip,
    ingest::CombatPacket,
    match_state::{Frame, LIVE_HISTORY_SECS, Player},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const HISTORY: i32 = 8 * STEP;
const MAX_TICKS: usize = (LIVE_HISTORY_SECS * 64.) as usize + 1;
const STALE: Duration = Duration::from_secs(6);
const BURST_CAP: usize = 1024;

/// Lives on the existing decode worker. No second decoder or copy of the map.
pub(crate) struct Tap {
    clip: CameraClip,
    arrival: Option<Instant>,
    previous: Option<i32>,
    actors: Vec<Player>,
    history: ObjectiveHistory,
    packets: Vec<CombatPacket>,
    bad: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Observation {
    tick: i32,
    clock: Option<f64>,
    pub(crate) arrived: Option<Instant>,
    valid: bool,
    eligible: u16,
    grid: Option<Box<Sample>>,
    hits: Vec<Hit>,
    kills: Vec<Kill>,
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
            bad: false,
        }
    }

    pub(crate) fn received(&mut self, now: Instant) {
        self.arrival = Some(now);
    }

    pub(crate) fn packet(&mut self, packet: anyhow::Result<Option<CombatPacket>>) {
        match packet {
            Ok(Some(p)) if self.packets.len() < BURST_CAP => self.packets.push(p),
            Ok(None) => {}
            _ => self.bad = true,
        }
    }

    pub(crate) fn seal(&mut self, frame: &Frame, pose_known: bool) -> Observation {
        let tick = frame.tick;
        if self.previous.and_then(|t| t.checked_add(1)) != Some(tick) {
            self.actors.clear();
            self.history = ObjectiveHistory::default();
        }
        self.previous = Some(tick);
        let mut valid = !std::mem::take(&mut self.bad);
        let mut grid = None;
        if tick.rem_euclid(STEP) == 1 {
            // Roster changes break the semantic continuity of any advice.
            // Respawns may legitimately replace a pawn, but not a player.
            if !self.actors.is_empty()
                && (self.actors.len() != frame.players.len()
                    || self.actors.iter().zip(&frame.players).any(|(a, b)| {
                        !a.same_player(b) || a.controller_index != b.controller_index
                    }))
            {
                valid = false;
            }
            self.actors.clone_from(&frame.players);
            let pulse = self.history.sample(frame);
            if pose_known && super::window::lineup(frame).is_some() {
                grid = geometry::sample(frame, &self.clip).map(|mut row| {
                    row.objective = pulse; // raw, not yet dilated
                    Box::new(row)
                });
            }
        }
        let mut events = Events::default();
        for packet in self.packets.drain(..) {
            if events.record_sealed(&self.actors, frame, packet) == Attribution::Unresolved {
                valid = false;
            }
        }
        Observation {
            tick,
            clock: frame.match_time_secs.filter(|s| s.is_finite()),
            arrived: self.arrival,
            valid,
            eligible: eligible_slots(&self.actors, &frame.players),
            grid,
            hits: events.hits,
            kills: events.kills,
        }
    }
}

/// A spectator can still be looking at a dead, hidden or replaced pawn.
/// Preserve that manual POV, but do not validate its old viewing geometry.
fn eligible_slots(sample: &[Player], players: &[Player]) -> u16 {
    let mut eligible = 0;
    let mut seen = 0;
    for p in players {
        if !(1..=SLOT_COUNT as u8).contains(&p.slot) {
            continue;
        }
        let bit = 1u16 << (p.slot - 1);
        if seen & bit != 0 {
            eligible &= !bit;
            continue;
        }
        seen |= bit;
        if p.alive()
            && !p.hidden
            && p.pawn_serial.is_some()
            && let Some(s) = sample.iter().find(|s| s.slot == p.slot)
            && p.controller_index == s.controller_index
            && p.pawn_index == s.pawn_index
            && s.same_pawn(p)
        {
            eligible |= bit;
        }
    }
    eligible
}

#[derive(Default)]
pub(crate) struct Monitor {
    observations: VecDeque<Observation>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Block {
    Buffering,
    WaitingForFeed,
    MissingClock,
    MissingEvent,
    MissingView,
    UnknownCamera,
    ShortLead,
}

impl Block {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Buffering => "Buffering history",
            Self::WaitingForFeed => "Waiting for SourceTV",
            Self::MissingClock => "Clock paused or out of sync",
            Self::MissingEvent => "Incomplete events",
            Self::MissingView => "Incomplete views",
            Self::UnknownCamera => "POV unconfirmed",
            Self::ShortLead => "Short lead",
        }
    }
}

/// Proof that a contiguous section of raw data exists. The monitor owns
/// the backing ring. Never cache this selection past a mutation of the ring.
pub(crate) struct Verified<'a> {
    rows: &'a VecDeque<Observation>,
    begin: usize,
    last: usize,
    cursor: f64,
    slot: usize,
}

impl Monitor {
    pub(crate) fn clear(&mut self) {
        self.observations.clear();
    }

    pub(crate) fn push(&mut self, sample: Observation) {
        let rows = &mut self.observations;
        if rows
            .back()
            .is_some_and(|p| p.tick.checked_add(1) != Some(sample.tick))
        {
            rows.clear(); // seek, dropped tick, or new epoch
        }
        if rows.len() == MAX_TICKS {
            rows.pop_front();
        }
        rows.push_back(sample);
    }

    pub(crate) fn verify(
        &self,
        cursor: f64,
        slot: Option<usize>,
        now: Instant,
    ) -> Result<Verified<'_>, Block> {
        let rows = &self.observations;
        let head = rows.back().ok_or(Block::Buffering)?;
        let age = head.arrived.and_then(|at| now.checked_duration_since(at));
        if age.is_none_or(|age| age >= STALE) {
            return Err(Block::WaitingForFeed);
        }
        if !cursor.is_finite() || cursor < 1. || cursor > f64::from(head.tick) {
            return Err(Block::Buffering);
        }
        let Some(slot) = slot.filter(|&s| s < SLOT_COUNT) else {
            return Err(Block::UnknownCamera);
        };
        let tick = cursor.floor() as i32;
        let base = tick - (tick - 1).rem_euclid(STEP);
        let begin_tick = base - HISTORY;
        let offset = begin_tick
            .checked_sub(rows[0].tick)
            .and_then(|n| usize::try_from(n).ok());
        let Some(begin) = offset else {
            return Err(Block::Buffering);
        };
        let first = rows.get(begin).ok_or(Block::Buffering)?;
        let clock = first
            .clock
            .filter(|s| s.is_finite())
            .ok_or(Block::MissingClock)?;
        if head.tick - base < 39 * STEP + RESERVE {
            return Err(Block::ShortLead);
        }
        // The current slot must still match that camera at the actual
        // spectator tick, not at an older grid tick or the feed head.
        let current = begin + HISTORY as usize + (tick - base) as usize;
        if rows
            .get(current)
            .is_none_or(|r| r.eligible & (1u16 << slot) == 0)
        {
            return Err(Block::UnknownCamera);
        }
        // A far-away pause must not invalidate a shorter intact prefix.
        // Conversely a hole on any intervening 64 Hz tick is never silence.
        let mut last = None;
        let mut why = Block::ShortLead;
        let limit = base.saturating_add(79 * STEP);
        for (i, row) in rows.range(begin..).enumerate() {
            if row.tick > limit || row.tick > head.tick - RESERVE {
                break;
            }
            if row
                .clock
                .is_none_or(|s| !s.is_finite() || (s - clock - i as f64 / 64.).abs() > 2. / 64.)
            {
                why = Block::MissingClock;
                break;
            }
            if !row.valid {
                why = Block::MissingEvent;
                break;
            }
            if i % STEP as usize != 0 {
                continue;
            }
            let Some(sample) = row.grid.as_deref().filter(|s| s.tick == row.tick) else {
                why = Block::MissingView;
                break;
            };
            if row.tick == base && !sample.active[slot] {
                return Err(Block::UnknownCamera);
            }
            if matches!((row.tick - base) / STEP, 39 | 55 | 67 | 79) {
                last = Some(begin + i);
            }
        }
        Ok(Verified {
            rows,
            begin,
            last: last.ok_or(why)?,
            cursor,
            slot,
        })
    }
}

impl Verified<'_> {
    pub(crate) fn slot(&self) -> usize {
        self.slot
    }

    pub(crate) fn verified_secs(&self) -> f64 {
        (f64::from(self.rows[self.last].tick) - self.cursor) / 64.
    }

    /// Only the one camera and the one source prefix actually checked can
    /// be scored. A late display update still permits lead diagnostics, but
    /// cannot produce a retrospective take recommendation.
    #[cfg(test)]
    pub(crate) fn decide(&self, mode: super::Mode) -> Option<super::planner::Decision> {
        use super::Mode;
        let base = self.begin + HISTORY as usize;
        let t = self.rows[base].tick;
        if self.cursor - f64::from(t) >= f64::from(RESERVE) {
            return None;
        }
        let depth = (self.last - base) / STEP as usize;
        let (from, horizon) = match mode {
            Mode::Mix if depth == 79 || depth == 67 => (base, depth - 39),
            Mode::Scenes => (self.begin, depth - 8),
            _ => return None,
        };
        let mut samples: Vec<_> = self
            .rows
            .range(from..=self.last)
            .step_by(STEP as usize)
            .map(|r| **r.grid.as_ref().unwrap())
            .collect();
        let zero = (base - from) / STEP as usize;
        let mut hits = Vec::new();
        let mut kills = Vec::new();
        for row in self.rows.range(self.begin..=self.last) {
            if row.tick >= t - 64 {
                hits.extend_from_slice(&row.hits);
            }
            if row.tick >= t {
                kills.extend_from_slice(&row.kills);
            }
        }
        for row in &mut samples {
            row.objective.fill(false);
        }
        for raw in self
            .rows
            .range(self.begin..=self.last)
            .step_by(STEP as usize)
        {
            let raw = raw.grid.as_deref().unwrap();
            if raw.objective.contains(&true) {
                for sample in &mut samples[zero..=zero + horizon] {
                    if sample.tick.abs_diff(raw.tick) <= HISTORY as u32 {
                        for (out, src) in sample.objective.iter_mut().zip(raw.objective) {
                            *out |= src;
                        }
                    }
                }
            }
        }
        if mode == Mode::Scenes {
            let latest = self.rows[self.last].tick.checked_add(RESERVE)?;
            Some(super::policy::decide(
                &samples, &hits, &kills, self.slot, latest,
            ))
        } else {
            Some(super::planner::decide(
                &samples, &hits, &kills, self.slot, mode, horizon,
            ))
        }
    }
}

#[cfg(test)]
impl Observation {
    pub(crate) fn audit(&self, tick: i32) -> (usize, usize, bool) {
        assert_eq!(self.tick, tick);
        assert!(self.hits.iter().all(|h| h.tick == tick && h.max_hp > 0));
        assert!(self.kills.iter().all(|k| k.tick == tick));
        (self.hits.len(), self.kills.len(), self.grid.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(i: i32, now: Instant) -> Observation {
        Observation {
            tick: i,
            clock: Some(f64::from(i) / 64.),
            arrived: Some(now),
            valid: true,
            eligible: 0xfff,
            grid: (i % 16 == 1).then(|| {
                Box::new(Sample {
                    tick: i,
                    active: [true; SLOT_COUNT],
                    ..Default::default()
                })
            }),
            hits: Vec::new(),
            kills: Vec::new(),
        }
    }

    fn trace(now: Instant, count: i32) -> Monitor {
        let mut m = Monitor::default();
        for i in 1..=count {
            m.push(tick(i, now));
        }
        m
    }

    #[test]
    fn only_observed_prefix_and_valid_camera_allow_any_claim_of_coverage() {
        let now = Instant::now();
        let mut m = trace(now, 129 + 39 * STEP + RESERVE - 1);
        assert_eq!(m.verify(129., Some(0), now).err(), Some(Block::ShortLead));
        for n in 129 + 39 * STEP + RESERVE..=129 + 79 * STEP + RESERVE {
            m.push(tick(n, now));
            let proof = m.verify(129., Some(0), now).unwrap();
            let depth = [79, 67, 55, 39]
                .into_iter()
                .find(|&d| 129 + d * STEP + RESERVE <= n)
                .unwrap();
            assert_eq!(proof.verified_secs(), f64::from(depth) / 4.);
            assert_eq!(proof.decide(super::super::Mode::Mix).is_some(), depth >= 67);
            assert!(proof.decide(super::super::Mode::Scenes).is_some());
        }
        for unavailable in [None, Some(12), Some(usize::MAX)] {
            assert_eq!(
                m.verify(129., unavailable, now).err(),
                Some(Block::UnknownCamera)
            );
        }
        for cursor in [0., f64::NAN, f64::MAX, 3000.] {
            assert_eq!(m.verify(cursor, Some(0), now).err(), Some(Block::Buffering));
        }
        assert_eq!(
            m.verify(129., Some(0), now + STALE).err(),
            Some(Block::WaitingForFeed)
        );
        m.observations[128].grid.as_mut().unwrap().active[1] = false;
        assert_eq!(
            m.verify(129., Some(1), now).err(),
            Some(Block::UnknownCamera)
        );
        m.clear();
        assert_eq!(m.verify(129., Some(0), now).err(), Some(Block::Buffering));
    }

    #[test]
    fn a_fault_at_any_tick_shortens_the_proof_or_blocks_it_until_recovery() {
        let now = Instant::now();
        let mut m = trace(now, 2100);
        // Long window rejected. An intact shorter prefix remains observable.
        m.observations[1255].clock = None;
        assert_eq!(m.verify(129., Some(0), now).unwrap().verified_secs(), 16.75);
        m.observations[1255] = tick(1256, now);
        for bad in [None, Some(f64::NAN), Some(0.), Some(30.)] {
            m.observations[181].clock = bad;
            assert_eq!(
                m.verify(129., Some(0), now).err(),
                Some(Block::MissingClock)
            );
        }
        m.observations[181] = tick(182, now);
        m.observations[22].valid = false;
        assert_eq!(
            m.verify(129., Some(0), now).err(),
            Some(Block::MissingEvent)
        );
        m.observations[22].valid = true;
        m.observations[96].grid = None;
        assert_eq!(m.verify(129., Some(0), now).err(), Some(Block::MissingView));
        assert_eq!(m.verify(257., Some(0), now).unwrap().verified_secs(), 19.75);
        m.push(tick(2102, now));
        assert_eq!(m.verify(257., Some(0), now).err(), Some(Block::Buffering));
        for i in 2103..=7000 {
            m.push(tick(i, now));
        }
        assert_eq!(m.observations.len(), MAX_TICKS);
        assert_eq!(
            m.verify(5217., Some(0), now).unwrap().verified_secs(),
            19.75
        );
        m.push(tick(129, now));
        assert_eq!(m.observations.len(), 1);
    }

    #[test]
    fn planning_respects_the_late_display_limit_and_a_physically_cropped_prefix() {
        use super::super::Mode;
        let now = Instant::now();
        let mut m = trace(now, 129 + 79 * STEP + RESERVE);
        for mode in [Mode::Scenes, Mode::Mix] {
            let late = m.verify(137., Some(0), now).unwrap();
            assert!(late.verified_secs() > 19.);
            assert!(late.decide(mode).is_none());
        }
        let before = m
            .verify(136.99, Some(0), now)
            .unwrap()
            .decide(Mode::Scenes)
            .unwrap();
        for t in (129 + 79 * STEP + RESERVE + 1)..2000 {
            let mut row = tick(t, now);
            row.valid = false;
            m.push(row);
        }
        assert_eq!(
            m.verify(136.99, Some(0), now).unwrap().decide(Mode::Scenes),
            Some(before)
        );
    }

    #[test]
    fn proof_tracks_the_current_source_tick_and_only_its_active_camera() {
        let now = Instant::now();
        let mut m = trace(now, 2000);
        m.observations[139].eligible &= !1;
        m.observations[149].eligible &= !1;
        for t in [139.99, 141., 132.] {
            assert!(m.verify(t, Some(0), now).is_ok());
        }
        for t in [140., 140.9] {
            assert_eq!(m.verify(t, Some(0), now).err(), Some(Block::UnknownCamera));
            assert!(m.verify(t, Some(1), now).is_ok());
        }
    }

    #[test]
    fn the_4hz_view_cannot_be_reused_after_a_mid_sample_pawn_change() {
        let mut p = crate::ingest::sparse_demo_frame(1).players[0].clone();
        p.hp = 100;
        p.flags.alive = true;
        p.hidden = false;
        p.pawn_serial = Some(3);
        let sample = vec![p.clone()];
        let mask = |p: &Player| eligible_slots(&sample, std::slice::from_ref(p));
        assert_eq!(mask(&p), 1 << (p.slot - 1));
        assert_eq!(eligible_slots(&sample, &[p.clone(), p.clone()]), 0);
        p.hidden = true;
        assert_eq!(mask(&p), 0);
        p.hidden = false;
        p.pawn_serial = Some(4);
        assert_eq!(mask(&p), 0);
    }

    #[test]
    fn corrupt_observation_is_bounded_and_non_fatal() {
        use crate::ingest::{CombatKind, PawnId, sparse_demo_frame};
        let now = Instant::now();
        let mut tap = Tap::new(CameraClip::default());
        tap.received(now);
        tap.packet(Err(anyhow::anyhow!("malformed packet")));
        assert!(!tap.seal(&sparse_demo_frame(1), false).valid);
        let packet = CombatPacket {
            tick: 2,
            attacker: PawnId {
                index: 1,
                serial: 2,
            },
            victim: PawnId {
                index: 3,
                serial: 4,
            },
            kind: CombatKind::Kill,
        };
        for _ in 0..=BURST_CAP {
            tap.packet(Ok(Some(packet)));
        }
        assert_eq!(tap.packets.len(), BURST_CAP);
        let burst = tap.seal(&sparse_demo_frame(2), false);
        assert!(!burst.valid);
        assert_eq!(burst.arrived, Some(now));
        assert!(burst.kills.is_empty());
        assert!(tap.seal(&sparse_demo_frame(3), false).valid);
    }
}
