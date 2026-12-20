//! Opt-in CPU wall times around the shipped Bevy renderer, never GPU execution times.
//! Registered only when the caller supplied BOTH a benchmark report and DM_PROFILE.
//! Bounded histograms and event-only slow-frame logs; no GPU query or blocking readback.
use super::Benchmark;
use crate::director::Director;
use bevy::{
    prelude::*,
    render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems, renderer::render_system},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default, Clone)]
pub(super) struct Shared(Arc<Mutex<Summary>>);
#[derive(Default)]
struct Summary {
    rounds: u64,
    columns: [Hist; 4],
}
#[derive(Default)]
struct Hist {
    bins: Vec<u32>,
    max: u64,
    gt: [u64; 5],
}
impl Hist {
    fn push(&mut self, us: u64) {
        if self.bins.is_empty() {
            self.bins.resize(10001, 0);
        }
        self.bins[((us / 100).min(10000)) as usize] += 1;
        self.max = self.max.max(us);
        for (c, t) in self
            .gt
            .iter_mut()
            .zip([33_000, 50_000, 100_000, 125_000, 250_000])
        {
            *c += u64::from(us > t);
        }
    }
    fn quant(&self, n: u64, permille: u64) -> Option<f64> {
        if n == 0 {
            return None;
        }
        let rank = n.saturating_mul(permille).div_ceil(1000).max(1);
        let mut acc = 0u64;
        for (i, &bin) in self.bins.iter().enumerate() {
            acc += bin as u64;
            if acc >= rank {
                return Some(i as f64 / 10.);
            }
        }
        None
    }
    fn json(&self, n: u64) -> serde_json::Value {
        serde_json::json!({"p50Ms":self.quant(n,500),
        "p95Ms":self.quant(n,950),"p99Ms":self.quant(n,990),"p999Ms":self.quant(n,999),
        "maxMs": self.max as f64/1000., "gtMs":self.gt})
    }
}
impl Shared {
    pub(super) fn report(&self) -> serde_json::Value {
        let s = self.0.lock().unwrap();
        serde_json::json!({"samples":s.rounds,"clock":"CPU Instant; 0.1ms floor bins; quantiles capped at 1000ms; max uncapped; not GPU times",
            "scope":"end of previous render_system -> render schedule begin -> render_system start -> render_system end; first steady frame excluded",
            "gtThresholdsMs":[33,50,100,125,250],
            "betweenRenderSchedules":s.columns[0].json(s.rounds),"beforeRenderSystem":s.columns[1].json(s.rounds),
            "renderSubmitPresent":s.columns[2].json(s.rounds),"endToEnd":s.columns[3].json(s.rounds)})
    }
}
#[derive(Resource)]
struct Clock {
    shared: Shared,
    epoch: Option<Instant>,
    begin: Option<Instant>,
    draw: Option<Instant>,
    tag: Option<(Option<i32>, usize)>,
}
pub(super) fn install(app: &mut App) -> Shared {
    let shared = Shared::default();
    let r = app.sub_app_mut(RenderApp);
    r.insert_resource(Clock {
        shared: shared.clone(),
        epoch: None,
        begin: None,
        draw: None,
        tag: None,
    })
    .add_systems(ExtractSchedule, extract)
    .add_systems(Render, begin.before(RenderSystems::ExtractCommands))
    .add_systems(
        Render,
        draw.in_set(RenderSystems::Render).before(render_system),
    )
    .add_systems(
        Render,
        end.in_set(RenderSystems::Render).after(render_system),
    );
    shared
}
fn extract(
    benchmark: Extract<Res<Benchmark>>,
    director: Extract<Res<Director>>,
    mut c: ResMut<Clock>,
) {
    c.tag = benchmark
        .sample_start
        .map(|_| (director.timeline.last_tick, benchmark.frames.len()));
}
fn begin(mut c: ResMut<Clock>) {
    c.begin = Some(Instant::now());
}
fn draw(mut c: ResMut<Clock>) {
    c.draw = Some(Instant::now());
}
fn end(mut c: ResMut<Clock>) {
    let now = Instant::now();
    if c.tag.is_none() {
        c.epoch = None;
        return;
    }
    let (Some(prev), Some(begin), Some(draw), Some((tick, index))) =
        (c.epoch.replace(now), c.begin.take(), c.draw.take(), c.tag)
    else {
        return;
    };
    let us = |d: Duration| d.as_micros().min(u128::from(u64::MAX)) as u64;
    let values = [
        us(begin - prev),
        us(draw - begin),
        us(now - draw),
        us(now - prev),
    ];
    {
        let mut s = c.shared.0.lock().unwrap();
        s.rounds += 1;
        for (col, val) in s.columns.iter_mut().zip(values) {
            col.push(val);
        }
    }
    if values[3] > 50_000 || values[1] > 25_000 || values[2] > 25_000 {
        eprintln!(
            "[DM_RENDER_CLOCK] extract_samples={index} tick={tick:?} between_us={} before_render_us={} submit_present_us={} interval_us={}",
            values[0], values[1], values[2], values[3]
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn histogram_tails_are_bounded_max_is_not_and_exact_threshold_is_excluded() {
        let mut h = Hist::default();
        assert_eq!(h.quant(0, 999), None);
        for val in [1000, 33000, 50001, 250000, 10000000] {
            h.push(val);
        }
        assert_eq!(h.bins.len(), 10001);
        assert_eq!(h.gt, [3, 3, 2, 2, 1]);
        assert_eq!(h.quant(5, 500), Some(50.0));
        assert_eq!(h.quant(5, 999), Some(1000.0));
        assert_eq!(h.max, 10000000);
    }
}
