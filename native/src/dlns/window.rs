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

pub(super) struct Recording {
    pub events: Events,
    pub samples: Vec<Option<Sample>>,
}

impl Recording {
    pub fn new(frames: &[Frame], events: Events, clip: &CameraClip) -> Self {
        let samples = frames
            .iter()
            .step_by(16)
            .map(|frame| geometry::sample(frame, clip))
            .collect();
        Self { events, samples }
    }

    pub fn evaluate(
        &self,
        frames: &[Frame],
        index: usize,
        received: usize,
        current: usize,
        mode: Mode,
    ) -> Result<(Decision, usize), &'static str> {
        let first = index / 16;
        if first < 8 {
            return Err("warming_up");
        }
        let mut reason = "insufficient_lead";
        for horizon in [40usize, 28] {
            let last = first + horizon + 39;
            if last * 16 + RESERVE as usize > received {
                continue;
            }
            let Some(grid) = self.samples.get(first..=last) else {
                continue;
            };
            let Some(slice) = frames.get((first - 8) * 16..=last * 16) else {
                continue;
            };
            // Missing clocks, freeze, seek or drift: do not treat absent
            // future as a quiet fight. A shorter complete prefix can still work.
            if !clock_ok(slice) {
                reason = "unsynced_clock";
                continue;
            }
            if self.samples[first - 8..first].iter().any(Option::is_none) {
                reason = "incomplete_history";
                continue;
            }
            let Some(mut rows) = grid.iter().copied().collect::<Option<Vec<_>>>() else {
                reason = "incomplete_grid";
                continue;
            };
            let t = rows[0].tick;
            let end = rows.last().unwrap().tick;
            // Each candidate start needs a +/-2 s objective guard only.
            // No dilation of the unavailable right-hand tail.
            for &(tick, mask) in &self.events.objectives {
                if tick < t - 8 * STEP || tick > t + (horizon as i32 + 8) * STEP {
                    continue;
                }
                for row in &mut rows[..=horizon] {
                    if row.tick.abs_diff(tick) <= 8 * STEP as u32 {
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
            return Ok((
                planner::decide(&rows, hits, kills, current, mode, horizon),
                horizon,
            ));
        }
        Err(reason)
    }
}

fn clock_ok(frames: &[Frame]) -> bool {
    let Some(origin) = frames.first().and_then(|f| f.match_time_secs) else {
        return false;
    };
    frames.iter().enumerate().all(|(i, f)| {
        f.match_time_secs
            .is_some_and(|s| (s - origin - i as f64 / 64.).abs() <= 2. / 64.)
    })
}
