//! Opt-in diagnostics for DM_PROFILE. Measured scopes may overlap, so they
//! are never summed as a replacement for a real inter-frame interval.
use std::{
    sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
    time::Instant,
};

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Phase {
    Feed,
    Actors,
    Cameras,
    Animate,
    Objectives,
    Particles,
    UploadLock,
    Warmup,
}
const COUNT: usize = Phase::Warmup as usize + 1;
const PHASES: [&str; COUNT] = [
    "feed",
    "actors",
    "cameras",
    "animate",
    "objectives",
    "particles",
    "upload_lock",
    "prewarm",
];
// Only one viewer app exists per process. Update may run on different worker
// threads; Last consumes the values after the schedule barrier. This is purely
// observation: no locks, shared timers or scheduling changes in the hot path.
static US: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];
static EDGE: AtomicU8 = AtomicU8::new(0);
const BEGIN: u8 = 1;
const END: u8 = 2;

pub(crate) struct Scope(Phase, Instant);

impl Phase {
    #[inline]
    pub(crate) fn enter(self) -> Option<Scope> {
        super::dm_profile_enabled().then(|| Scope(self, Instant::now()))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let us = self.1.elapsed().as_micros() as u64;
        US[self.0 as usize].fetch_add(us, Relaxed);
    }
}

pub(crate) fn start() {
    EDGE.fetch_or(BEGIN, Relaxed);
}

pub(crate) fn finish(sorted_frames_ms: &[f32]) {
    EDGE.fetch_or(END, Relaxed);
    if let Some(max) = sorted_frames_ms.last() {
        let over = |ms| sorted_frames_ms.len() - sorted_frames_ms.partition_point(|&v| v <= ms);
        eprintln!(
            "[DM_STEADY] frames={} p999_ms={:.3} max_ms={:.3} gt33={} gt50={} gt125={} gt250={}",
            sorted_frames_ms.len(),
            sorted_frames_ms[sorted_frames_ms.len() * 999 / 1000],
            max,
            over(1000. / 30.),
            over(50.),
            over(125.),
            over(250.)
        );
    }
}

pub(crate) fn checkpoint(stage: &str, from: Instant) {
    if super::dm_profile_enabled() {
        eprintln!(
            "[DM_START] {stage} cumulative_us={}",
            from.elapsed().as_micros()
        );
    }
}

const EXTRA: [&str; 7] = [
    "update",
    "post_anim",
    "xform",
    "visibility",
    "late",
    "pace",
    "interval",
];
const COLS: usize = COUNT + EXTRA.len();
// Bounded even if an uncapped benchmark never returns. A split is reported
// explicitly; no percentiles of percentiles across blocks.
const MAX_ROWS: usize = 32_768;

#[derive(Default)]
pub(super) struct Trace {
    measuring: bool,
    rows: Vec<[u32; COLS]>,
    frame: usize,
    startup: [u64; COUNT],
}

impl Trace {
    pub(super) fn record(&mut self, extra_us: [u64; EXTRA.len()]) {
        let edge = EDGE.swap(0, Relaxed);
        self.measuring |= edge & BEGIN != 0;
        self.frame += 1;
        let row: [u32; COLS] = std::array::from_fn(|i| {
            let value = if i < COUNT {
                let value = US[i].swap(0, Relaxed);
                if !self.measuring {
                    self.startup[i] += value;
                }
                value
            } else {
                extra_us[i - COUNT]
            };
            value.min(u32::MAX as u64) as u32
        });
        if edge & BEGIN != 0 {
            for (i, phase) in PHASES.into_iter().enumerate() {
                let total_us = std::mem::take(&mut self.startup[i]);
                eprintln!("[DM_BEFORE_STEADY] {phase} total_us={total_us}");
            }
        }
        if row[COLS - 1] > 33_333 {
            eprintln!(
                "[DM_SPIKE] frame={} steady={} us={row:?}",
                self.frame, self.measuring
            );
        }
        if self.measuring {
            self.rows.push(row);
        }
        if self.rows.len() == MAX_ROWS || edge & END != 0 {
            self.report();
        }
        if edge & END != 0 {
            self.measuring = false;
        }
    }

    fn report(&mut self) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let mut col = Vec::with_capacity(n);
        for (i, label) in PHASES.into_iter().chain(EXTRA).enumerate() {
            col.clear();
            col.extend(self.rows.iter().map(|row| row[i]));
            let [p50, p95, p99, max] = stats(&mut col);
            eprintln!(
                "[DM_COST] {label} n={n} p50_us={p50} p95_us={p95} p99_us={p99} max_us={max}"
            );
        }
        self.rows.clear();
    }
}

fn stats(samples: &mut [u32]) -> [u32; 4] {
    samples.sort_unstable();
    let n = samples.len();
    [
        samples[n / 2],
        samples[n * 95 / 100],
        samples[n * 99 / 100],
        samples[n - 1],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantiles_match_benchmark_indexing_and_keep_single_hitch() {
        assert_eq!(stats(&mut [19]), [19; 4]);
        let mut values: Vec<_> = (0..1000).rev().collect();
        values[0] = 8_000_000;
        assert_eq!(stats(&mut values), [500, 950, 990, 8_000_000]);
    }
}
