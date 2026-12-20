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

type ActorKeys = [(i32, u32, u8); SLOT_COUNT];

/// Lives on the existing decode worker. No second decoder or copy of the map.
pub(crate) struct Tap {
    clip: CameraClip,
    arrival: Option<Instant>,
    previous: Option<i32>,
    actors: Vec<Player>,
    history: ObjectiveHistory,
    packets: Vec<CombatPacket>,
    bad: bool,
    lane: Vec<crate::ingest::PawnId>,
    objectives: Vec<crate::match_state::Objective>,
}

#[derive(Clone, Debug)]
pub(crate) struct Observation {
    tick: i32,
    clock: Option<f64>,
    pub(crate) arrived: Option<Instant>,
    valid: bool,
    eligible: u16,
    lane_hit: u16,
    grid: Option<Box<Sample>>,
    // The operator's presented roster may lag the actual observation.
    // Bind the controller and hero only at the reference samples.
    actor_keys: Option<Box<ActorKeys>>,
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
            lane: Vec::new(),
            objectives: Vec::new(),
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

    #[cfg(test)]
    pub(crate) fn seal(&mut self, frame: &Frame, pose_known: bool) -> Observation {
        self.seal_with_lane(frame, pose_known, Vec::new())
    }

    pub(crate) fn seal_with_lane(
        &mut self, frame: &Frame, pose_known: bool, lane: Vec<crate::ingest::PawnId>,
    ) -> Observation {
        let mut lane_hit = 0;
        let tick = frame.tick;
        if self.previous.and_then(|t| t.checked_add(1)) != Some(tick) {
            self.actors.clear();
            self.lane.clear();
            self.objectives.clear();
            self.history = ObjectiveHistory::default();
        }
        self.previous = Some(tick);
        let mut valid = !std::mem::take(&mut self.bad);
        let mut grid = None;
        let mut actor_keys = None;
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
            lane_hit = super::guardian::facing_objectives(&self.objectives, frame, &self.lane, &lane);
            self.lane = lane;
            self.objectives.clone_from(&frame.objectives);
            let pulse = self.history.sample(frame);
            if pose_known && let Some(ids) = super::window::lineup(frame) {
                actor_keys = Some(Box::new(ids));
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
            lane_hit,
            eligible: eligible_slots(&self.actors, &frame.players),
            grid,
            actor_keys,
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

    pub(crate) fn spectator_tick(&self) -> f64 {
        self.cursor
    }

    pub(crate) fn matches_actor(&self, slot: usize, controller: i32, hero: u32) -> bool {
        slot == self.slot
            && controller > 0
            && hero > 0
            && self.rows[self.begin + HISTORY as usize]
                .actor_keys
                .as_ref()
                .and_then(|keys| keys.get(slot))
                .is_some_and(|id| (id.0, id.1) == (controller, hero))
    }

    pub(super) fn base_tick(&self) -> i32 {
        self.rows[self.begin + HISTORY as usize].tick
    }

    pub(crate) fn available(&self, slot: usize, controller: i32, hero: u32) -> bool {
        let base = self.begin + HISTORY as usize;
        let row = &self.rows[base];
        let current = base + (self.cursor.floor() as i32 - row.tick) as usize;
        row.actor_keys.as_ref().and_then(|keys| keys.get(slot))
            .is_some_and(|id| (id.0, id.1) == (controller, hero))
            && self.rows[current].eligible & (1 << slot) != 0
            && row.grid.as_ref().is_some_and(|s| s.active[slot])
    }

    /// Copy only the validated 4 Hz prefix. The tail beyond the spectator
    /// horizon, receipt timestamps and full 64 Hz render frames stay private.
    pub(super) fn snapshot(&self) -> super::window::Recording {
        let mut recording = super::window::Recording::default();
        for row in self.rows.range(self.begin..=self.last) {
            let events = &mut recording.events;
            events.hits.extend_from_slice(&row.hits);
            events.kills.extend_from_slice(&row.kills);
            if let Some(raw) = row.grid.as_deref() {
                let mut sample = *raw;
                if sample.objective.contains(&true) {
                    events.objectives.push((row.tick, sample.objective));
                }
                if row.lane_hit != 0 {
                    events.lane_hits.push((row.tick, row.lane_hit));
                }
                sample.objective.fill(false);
                recording.samples.push(Some(sample));
                recording.lineups.push(row.actor_keys.as_deref().copied());
            }
        }
        recording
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
impl Monitor {
    /// Re-deliver only the prefix made available by a serial decoder. Keep
    /// arrival and publication time separate. This is a timing experiment
    /// over recorded ticks, not a live spectator or a count of operator cues.
    pub(crate) fn audit_publication(&self, schedule: &[(Instant, Duration, Option<i32>)]) {
        let start = schedule[0].0;
        let reference = schedule.iter().find_map(|r| r.2).unwrap();
        for (label, lead, measured, stall) in [
            ("instant", 20, false, false),
            ("serial", 20, true, false),
            ("serial", 25, true, false),
            ("instant_stall", 20, false, true),
            ("serial_stall", 20, true, true),
        ] {
            let mut available = start;
            let mut publications = VecDeque::new();
            for &(at, cost, last) in schedule {
                available = available.max(at);
                if stall && at - start == Duration::from_secs(24) {
                    available += Duration::from_secs(6);
                }
                if measured {
                    available += cost;
                }
                if let Some(head) = last {
                    publications.push_back((available, head));
                }
            }
            let mut published = Monitor::default();
            let mut next = self.observations.iter().peekable();
            let mut tiers = [0usize; 4];
            let mut stale = 0;
            let mut phases = [0usize; STEP as usize];
            let mut phase_eligible = phases;
            let mut attempts = phases;
            let mut no_history = 0;
            let mut no_camera = 0;
            let mut other_block = 0;
            let mut recovered = false;
            let mut blocked = false;
            // Each offset is an independent hypothetical 4 Hz display.
            // Process one 64 Hz stream, with no reset of that display clock
            // when a late batch arrives or the cursor loses its history.
            for elapsed in 0..36 * 64 {
                let now = start + Duration::from_micros(elapsed as u64 * 15625);
                while let Some(&(stamp, latest)) = publications.front() {
                    if stamp > now {
                        break;
                    }
                    publications.pop_front();
                    while let Some(row) = next.next_if(|row| row.tick <= latest) {
                        assert!(row.arrived.is_some_and(|arrival| arrival <= now));
                        published.push(row.clone());
                    }
                    assert_eq!(published.observations.back().unwrap().tick, latest);
                }
                let tick = reference + elapsed - lead * 64;
                let phase = (tick - 1).rem_euclid(STEP) as usize;
                attempts[phase] += 1;
                let rows = &published.observations;
                let Some(head) = rows.back() else {
                    no_history += 1;
                    continue;
                };
                let Some(current) = usize::try_from(tick - rows[0].tick)
                    .ok()
                    .and_then(|index| rows.get(index))
                else {
                    no_history += 1;
                    continue;
                };
                // Any available viewpoint suffices for this timing assay.
                // Do not assume a camera remains alive in future snapshots.
                let Some(slot) = (0..SLOT_COUNT).find(|&s| current.eligible & (1u16 << s) != 0)
                else {
                    no_camera += 1;
                    continue;
                };
                let proof = match published.verify(f64::from(tick), Some(slot), now) {
                    Ok(p) => p,
                    Err(Block::WaitingForFeed) => {
                        assert!(now.duration_since(head.arrived.unwrap()) >= STALE);
                        blocked = true;
                        stale += 1;
                        continue;
                    }
                    Err(reason) => {
                        match reason {
                            Block::Buffering => no_history += 1,
                            Block::UnknownCamera => no_camera += 1,
                            _ => other_block += 1,
                        }
                        continue;
                    }
                };
                assert!(now.duration_since(head.arrived.unwrap()) < STALE);
                recovered |= blocked;
                let base = tick - (tick - 1).rem_euclid(STEP);
                let last = proof.rows[proof.last].tick;
                assert!(last + RESERVE <= head.tick);
                let depth = (last - base) / STEP;
                let tier = [39, 55, 67, 79].iter().position(|&n| n == depth).unwrap();
                assert_eq!(phase, (tick - base) as usize);
                phases[phase] += 1;
                if phase == 0 {
                    tiers[tier] += 1;
                }
                let verdict = proof.decide(super::Mode::Scenes);
                assert_eq!(verdict.is_some(), phase < RESERVE as usize);
                if let Some(d) = verdict {
                    assert!(d.gain.is_finite());
                    phase_eligible[phase] += 1;
                }
            }
            println!(
                "publication={label} lead={lead} grid_39_55_67_79={tiers:?} stale_ticks={stale} \
                missing_history={no_history} no_camera={no_camera} other={other_block} \
                phases={phases:?} phase_eligible={phase_eligible:?}"
            );
            assert_eq!(attempts, [144; STEP as usize]);
            let proofs = phases.iter().sum::<usize>();
            assert_eq!(proofs + stale + no_history + no_camera + other_block, 2304);
            assert!(proofs > 0, "no verified data after {label} delivery");
            // A long decode can publish the final batch outside this
            // 36-second exercise. Never count that batch as shown on time.
            println!("published_in_time={} retained={}", published.observations.len(), self.observations.len());
            assert_eq!(self.observations.len(), 2304);
            if !measured {
                assert_eq!(published.observations.len(), self.observations.len());
                assert!(phases.iter().all(|n| *n > 0));
                assert_eq!(stale > 0, stall);
                assert_eq!(recovered, stall);
            }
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
            lane_hit: 0,
            eligible: 0xfff,
            actor_keys: (i % 16 == 1).then(|| Box::new(std::array::from_fn(|s| {
                (s as i32 + 11, s as u32 + 31, if s < 6 { 2 } else { 3 })
            }))),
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
    fn client_identity_must_match_the_measured_roster_not_a_newer_shown_frame() {
        let now = Instant::now();
        let mut m = trace(now, 2000);
        let proof = m.verify(132., Some(0), now).unwrap();
        assert!(proof.matches_actor(0, 11, 31));
        assert!(!proof.matches_actor(1, 12, 32));
        assert!(!proof.matches_actor(0, 11, 32));
        assert!(!proof.matches_actor(0, 12, 31));
        // A missing actor map must not turn a slot into an identity.
        m.observations[128].actor_keys = None;
        assert!(!m.verify(132., Some(0), now).unwrap().matches_actor(0, 11, 31));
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
    fn live_offer_uses_one_clock_domain_but_cpu_deadlines_still_use_elapsed_work() {
        use crate::dlns::{LiveScenes, Notice};
        // Accelerated rehearsal can legitimately be many minutes ahead of
        // the machine. A freshly published cue must not expire on its next frame.
        let now = Instant::now() + Duration::from_secs(3600);
        let mut monitor = trace(now, 129 + 79*STEP + 128 + RESERVE);
        for (i,row) in monitor.observations.iter_mut().step_by(16).enumerate() {
            let g = row.grid.as_mut().unwrap();
            for (p, view) in g.framed.iter_mut().enumerate() { view[p]=true; }
            if (12..26).contains(&i) {
                for q in [0,2,6] { g.framed[q][0]=true; g.framed[q][6]=true; }
            }
        }
        monitor.observations[26*16].kills.push(Kill{tick:417,killer:0,victim:6});
        let available = [true;12];
        let first = monitor.verify(129.,Some(4),now).unwrap();
        let mut late = LiveScenes::default();
        assert_eq!(late.step_on_frame(&first, available, now, Instant::now()-Duration::from_secs(1)), Notice::Hold);
        assert_eq!(late.reason, "late_decision", "accelerated time must not bypass real compute deadline");
        let mut live = LiveScenes::default();
        for n in 0..16 {
            let at = now + Duration::from_millis(n*125);
            let proof = monitor.verify(129.+(n*8) as f64,Some(4),at).unwrap();
            let cue = live.step(&proof,available,at);
            assert!(matches!(cue,Notice::Switch(2,left) if left>0. && left<=2.),
                    "lost stable ignored cue at {} ms: {cue:?}, {}", n*125, live.reason);
        }
        let at = now+Duration::from_secs(2);
        let proof = monitor.verify(257.,Some(4),at).unwrap();
        assert_eq!(live.step(&proof,available,at),Notice::Hold, "must not extend past two seconds");
    }

    #[test]
    fn scenes_live_uses_the_checked_prefix_and_never_promotes_a_stale_offer() {
        use crate::dlns::{LiveScenes, Notice};
        let now=Instant::now();
        for depth in [39,55,67,79] {
            let mut monitor=trace(now,129 + depth * STEP + RESERVE);
            for i in 0..=8+depth {
                let grid=monitor.observations[i as usize * 16].grid.as_mut().unwrap();
                for (p,row) in grid.framed.iter_mut().enumerate() { row[p]=true; }
                if (12..26).contains(&i) {
                    for q in [0,2,6] { grid.framed[q][0]=true; grid.framed[q][6]=true; }
                }
            }
            monitor.observations[26*16].kills.push(Kill{tick:417,killer:0,victim:6});
            let proof=monitor.verify(129.,Some(4),now).unwrap();
            let mut live=LiveScenes::default();
            let available=[true;12];
            assert_eq!(live.step(&proof,available,now),Notice::Switch(2,2.));
            // An unplayable target disappears even on the same grid tick.
            let mut gone=available;
            gone[2]=false;
            assert_eq!(live.step(&proof,gone,now),Notice::Hold);
            assert_eq!(live.step(&proof,available,now),Notice::Hold);
            live.interrupt();
            assert_eq!(live.step(&proof,available,now),Notice::Hold,"retain quota");
            let late=monitor.verify(137.,Some(4),now).unwrap();
            assert_eq!(LiveScenes::default().step(&late,available,now),Notice::Hold);
            let mut frozen=LiveScenes::default();
            assert!(matches!(frozen.step(&proof,available,now),Notice::Switch(..)));
            assert_eq!(frozen.step(&proof,available,now+Duration::from_secs(3)),Notice::Hold);
            let mut unavailable=LiveScenes::default();
            assert_eq!(unavailable.step(&proof,gone,now),Notice::Hold);
            // Change the team on one row without invalidating the clock.
            monitor.observations[16*10].actor_keys.as_mut().unwrap()[2].2=3;
            let bad=monitor.verify(129.,Some(4),now).unwrap();
            assert_eq!(LiveScenes::default().step(&bad,available,now),Notice::Hold);
        }
    }
    #[test]
    fn scenes_live_preview_survives_partial_bursts_but_never_pads_a_short_feed() {
        use crate::dlns::{LiveScenes, Notice};
        let now = Instant::now();
        for depth in [39, 55, 67, 79] {
            let mut monitor = Monitor::default();
            let mut live = LiveScenes::default();
            let mut shown = false;
            let mut offered = false;
            for k in 0..=45 {
                let t = 129 + k * STEP;
                let end = t + depth * STEP + RESERVE;
                let start = monitor.observations.back().map_or(1, |r| r.tick + 1);
                for i in start..=end {
                    let mut r = tick(i, now);
                    if let Some(s) = &mut r.grid {
                        for (p, row) in s.framed.iter_mut().enumerate() { row[p] = true; }
                        if (129 + 36 * STEP..129 + 50 * STEP).contains(&i) {
                            for q in [0, 2, 6] {
                                s.framed[q][0] = true;
                                s.framed[q][6] = true;
                            }
                        }
                    }
                    if i == 129 + 50 * STEP {
                        r.kills.push(Kill { tick:i, killer:0, victim:6 });
                    }
                    monitor.push(r);
                }
                let proof = monitor.verify(t as f64, Some(4), now).unwrap();
                match live.step(&proof, [true; 12], Instant::now()) {
                    Notice::Possible(2, n) => {
                        assert!((1..=3).contains(&n));
                        shown = true;
                    }
                    Notice::Switch(2, _) => { offered = true; break; }
                    Notice::Hold => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            assert!(offered, "depth {depth}");
            assert_eq!(shown, depth >= 55, "depth {depth}");
        }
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

#[cfg(test)]
impl Observation {
    /// Test-only owned data from the sealed live tap; no synthetic inputs or predictions.
    pub(crate) fn offline_numeric(self) -> (i32, Option<f64>, bool, u16, u16, Option<Box<Sample>>, Vec<Hit>, Vec<Kill>) {
        (self.tick, self.clock, self.valid, self.eligible, self.lane_hit, self.grid, self.hits, self.kills)
    }
}
