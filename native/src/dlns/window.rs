//! Bound every planner input to the simulated, fully received prefix.
//! Geometry is deterministic per 4 Hz snapshot, not per rendering frame.
use super::{
    Mode, geometry,
    ingest::Events,
    planner::{self, Decision, Sample},
};
use crate::{camera_clip::CameraClip, match_state::Frame};

pub(super) const STEP: i32 = 16;
// Explicit 125 ms reserve for delivery and processing. If the measured
// decision itself misses this deadline, the desk also suppresses it.
pub(super) const RESERVE: i32 = 8;

type Lineup = [(i32, u32, u8); crate::SLOT_COUNT];

/// The Scenes model distinguishes teams by the two six-slot banks. A
/// shuffled lineup must not silently turn an ally into an opponent.
pub(super) fn lineup(frame: &Frame) -> Option<Lineup> {
    let mut ids = [(0, 0, 0); crate::SLOT_COUNT];
    if frame.players.len() != crate::SLOT_COUNT {
        return None;
    }
    for p in &frame.players {
        let slot = usize::from(p.slot.checked_sub(1)?);
        if p.controller_index <= 0
            || p.hero == 0
            || !matches!(p.team, 2 | 3)
            || ids.get(slot)?.0 != 0
            || ids.iter().any(|id| id.0 == p.controller_index)
        {
            return None;
        }
        ids[slot] = (p.controller_index, p.hero, p.team);
    }
    ids.iter()
        .enumerate()
        .all(|(i, id)| (id.2 == ids[0].2) == (i < 6))
        .then_some(ids)
}

#[derive(Clone, Copy)]
pub(super) enum Span<'a> {
    Demo(&'a [Frame]),
    // Only issued from Monitor::verify after checking every intervening tick.
    Sealed { start: i32, end: i32 },
}

impl Span<'_> {
    pub fn end(self) -> i32 {
        match self {
            Self::Demo(frames) => frames.last().map_or(0, |f| f.tick),
            Self::Sealed { end, .. } => end,
        }
    }
}

#[derive(Default)]
pub(super) struct Recording {
    pub events: Events,
    pub samples: Vec<Option<Sample>>,
    pub lineups: Vec<Option<Lineup>>,
    // The local picker discards full frames after the chosen playback range.
    // Keep only verified 64 Hz times; all continuity tests still run.
    pub tail_clock: Vec<Option<f64>>,
}

impl Recording {
    pub fn new(frames: &[Frame], events: Events, clip: &CameraClip) -> Self {
        let samples = frames
            .iter()
            .step_by(16)
            .map(|frame| geometry::sample(frame, clip))
            .collect();
        Self {
            events,
            samples,
            lineups: frames.iter().step_by(16).map(lineup).collect(),
            tail_clock: Vec::new(),
        }
    }

    /// Present-time evidence has no right-hand halo, even if the replay
    /// already supplied extra packets or the forecast is unavailable.
    pub fn observe(
        &self,
        frames: &[Frame],
        index: usize,
        current: Option<usize>,
        tracker: &mut super::policy_context::DeskContext,
    ) -> super::SceneContext {
        let first = index / 16;
        if first >= 8
            && clock_ok(frames, &[], (first - 8) * 16, first * 16)
            && let Some(ids) = self.lineups.get(first - 8..=first)
            && ids[0].is_some()
            && ids.iter().all(|id| *id == ids[0])
            && let Some(s) = self.samples.get(first - 8..=first)
            && let Some(rows) = s.iter().copied().collect::<Option<Vec<_>>>()
        {
            let t = rows[8].tick;
            let hits = &self.events.hits;
            let start = hits.partition_point(|h| h.tick < t - 64);
            let stop = hits.partition_point(|h| h.tick <= t);
            return tracker.update(&rows, &hits[start..stop], current);
        }
        tracker.reset();
        super::SceneContext::default()
    }

    pub fn evaluate(
        &self,
        frames: &[Frame],
        index: usize,
        received: usize,
        current: usize,
        mode: Mode,
    ) -> Result<(Decision, usize), &'static str> {
        self.evaluate_span(Span::Demo(frames), index, received, current, mode)
    }

    pub fn evaluate_span(
        &self, span: Span<'_>, index: usize, received: usize, current: usize, mode: Mode,
    ) -> Result<(Decision, usize), &'static str> {
        let first = index / 16;
        if first < 8 {
            return Err("warming_up");
        }
        let mut reason = "insufficient_lead";
        // The returned horizon remains depth minus 39 samples. This
        // preserves the old logs and gives all modes one lead calculation.
        let horizons: &[usize] = if mode == Mode::Scenes {
            &[40, 28, 16, 0]
        } else {
            &[40, 28]
        };
        for &horizon in horizons {
            let last = first + horizon + 39;
            if last * 16 + RESERVE as usize > received {
                continue;
            }
            let Some(grid) = self.samples.get(first..=last) else {
                continue;
            };
            // Missing clocks, freeze, seek or drift: do not treat absent
            // future as a quiet fight. A shorter complete prefix can still work.
            if let Span::Demo(frames) = span
                && !clock_ok(frames, &self.tail_clock, (first - 8) * 16, last * 16) {
                reason = "unsynced_clock";
                continue;
            }
            if self.samples[first - 8..first].iter().any(Option::is_none) {
                reason = "incomplete_history";
                continue;
            }
            if mode == Mode::Scenes {
                let Some(lineups) = self.lineups.get(first - 8..=last) else {
                    reason = "incomplete_grid";
                    continue;
                };
                if lineups[0].is_none() || lineups.iter().any(|id| *id != lineups[0]) {
                    reason = "invalid_lineup";
                    continue;
                }
            }
            let Some(mut rows) = grid.iter().copied().collect::<Option<Vec<_>>>() else {
                reason = "incomplete_grid";
                continue;
            };
            let t = rows[0].tick;
            let visible = span.end();
            // Keep continuity/health for the normal survival guard. No POV
            // can earn credit for shots seen only beyond the visible clip.
            for row in rows.iter_mut().rev().take_while(|row| row.tick > visible) {
                row.framed.fill([false; crate::SLOT_COUNT]);
                row.objective.fill(false);
            }
            let end = rows.last().unwrap().tick.min(visible);
            // Scenes uses all but the last +/-2 s halo. The four control
            // policies retain their original dilation bounds.
            let stop = if mode == Mode::Scenes {
                rows.len() - 9
            } else {
                horizon
            };
            for &(tick, mask) in &self.events.objectives {
                if tick < t - 8 * STEP || tick > end || tick > t + (stop as i32 + 8) * STEP {
                    continue;
                }
                for row in &mut rows[..=stop] {
                    if row.tick <= visible && row.tick.abs_diff(tick) <= 8 * STEP as u32 {
                        for (v, on) in row.objective.iter_mut().zip(mask) {
                            *v |= on;
                        }
                    }
                }
            }
            let hits = &self.events.hits;
            let hits = &hits[hits.partition_point(|h| h.tick < t - 64)
                ..hits.partition_point(|h| h.tick <= end)];
            let kills = &self.events.kills;
            let kills = &kills
                [kills.partition_point(|k| k.tick < t)..kills.partition_point(|k| k.tick <= end)];
            let decision = if mode == Mode::Scenes {
                let mut history: Vec<_> = self.samples[first - 8..first]
                    .iter()
                    .flatten()
                    .copied()
                    .collect();
                history.extend(rows);
                let start = match span {
                    Span::Demo(frames) => frames[0].tick,
                    Span::Sealed { start, .. } => start,
                };
                let latest = start.saturating_add(received as i32);
                super::policy::decide(&history, hits, kills, current, latest)
            } else {
                planner::decide(&rows, hits, kills, current, mode, horizon)
            };
            return Ok((decision, horizon));
        }
        Err(reason)
    }
}

pub(super) fn clock_ok(frames: &[Frame], tail: &[Option<f64>], begin: usize, end: usize) -> bool {
    let Some(origin) = frames.get(begin).and_then(|f| f.match_time_secs) else {
        return false;
    };
    if end >= frames.len() + tail.len() || end < begin {
        return false;
    }
    frames[begin..=end.min(frames.len() - 1)]
        .iter()
        .map(|f| f.match_time_secs)
        .chain(
            tail.iter()
                .copied()
                .take((end + 1).saturating_sub(frames.len())),
        )
        .enumerate()
        .all(|(i, time)| time.is_some_and(|s| (s - origin - i as f64 / 64.).abs() <= 2. / 64.))
}
