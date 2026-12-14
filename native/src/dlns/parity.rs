//! Independent, test-only comparison with the frozen Python research, at the
//! planner boundary. Observer choices and labels are never part of a Sample.
//! Refresh the small checked-in case from stdout of python -B parity_reference.py.
//! Recorded: set DLNS_PARITY_DIR (fitted edition), DLNS_PARITY_MATCH and optionally
//! DLNS_PARITY_SCORES (cuts scores.csv), then cargo test --bins dlns::parity::recorded
//! -- --ignored --nocapture. Requires the research Python dependencies.

use super::{
    Budget,
    planner::{Hit, Kill, Mode, Sample, decide},
};
use serde::Deserialize;
use std::{env, process::Command, time::Instant};

const MODES: [Mode; 3] = [Mode::Window, Mode::Mix, Mode::Muted];

#[derive(Deserialize)]
struct Plan {
    proposed: Vec<i32>, // pre-budget; -1 is no offer
    sent: Vec<(usize, usize)>,
}

#[derive(Deserialize)]
struct Reference {
    scores: Vec<[f64; 12]>,
    plans: [Plan; 2], // 40 / 28
}

#[derive(Deserialize)]
struct Case {
    match_id: u64,
    start: i32,
    frames: Vec<(usize, u16, [u16; 12], u16)>,
    hits: Vec<Hit>,
    kills: Vec<Kill>,
    current: Vec<i32>, // -1 for a gap in observer identification
    valid: Vec<u16>,
    methods: [Reference; 3],
}

fn flags(bits: u16) -> [bool; 12] {
    assert!(bits < 1 << 12);
    std::array::from_fn(|i| bits & (1 << i) != 0)
}

impl Case {
    fn samples(&self) -> Vec<Sample> {
        let mut samples = Vec::new();
        for &(repeat, active, views, objective) in &self.frames {
            for _ in 0..repeat {
                samples.push(Sample {
                    tick: self.start + 16 * samples.len() as i32,
                    active: flags(active),
                    framed: views.map(flags),
                    objective: flags(objective),
                });
            }
        }
        assert_eq!(samples.len(), self.current.len() + 79);
        samples
    }

    fn compare(&self) {
        let samples = self.samples();
        let mid = self.match_id;
        assert!(self.hits.windows(2).all(|p| p[0].tick <= p[1].tick));
        assert!(self.kills.windows(2).all(|p| p[0].tick <= p[1].tick));
        let mut budgets: [[Budget; 2]; 3] = Default::default();
        let mut durations: [[Vec<u128>; 2]; 3] = Default::default();
        let mut offers = [[0; 2]; 3];
        let mut max_error = 0.0_f64;
        for (i, &current) in self.current.iter().enumerate() {
            let tick = samples[i].tick;
            let known = (0..12).contains(&current);
            let slot = if known { current as usize } else { 12 };
            let first_hit = self.hits.partition_point(|h| h.tick < tick);
            let first_kill = self.kills.partition_point(|k| k.tick < tick);
            for (p, horizon) in [40, 28].into_iter().enumerate() {
                let window = &samples[i..i + horizon + 40];
                let end = window.last().unwrap().tick;
                let hits = &self.hits[first_hit..self.hits.partition_point(|h| h.tick <= end)];
                let kills = &self.kills[first_kill..self.kills.partition_point(|k| k.tick <= end)];
                for (m, mode) in MODES.into_iter().enumerate() {
                    let before = Instant::now();
                    let actual = decide(window, hits, kills, slot, mode, horizon);
                    let elapsed = before.elapsed().as_nanos();
                    let reference = &self.methods[m];
                    let plan = &reference.plans[p];
                    if known {
                        durations[m][p].push(elapsed);
                        let valid = flags(self.valid[i]);
                        for k in 0..12 {
                            let expected = reference.scores[i][k];
                            let got = actual.scores[k];
                            let error = (got - expected).abs();
                            max_error = max_error.max(error);
                            assert_eq!(
                                actual.valid[k], valid[k],
                                "{mid} tick={tick} {mode:?} h={horizon} slot={k} validity"
                            );
                            assert!(
                                error < 1e-7,
                                "{mid} tick={tick} {mode:?} h={horizon} slot={k} \
                                 Rust={got} Python={expected} proposal={:?} oracle={} ",
                                actual.slot,
                                plan.proposed[i]
                            );
                        }
                    } else {
                        assert_eq!(actual.reason, "unknown_current");
                    }
                    assert_eq!(
                        actual.slot.map_or(-1, |s| s as i32),
                        plan.proposed[i],
                        "{mid} tick={tick} {mode:?} h={horizon} before budget: {actual:?}"
                    );
                    let sent = actual.slot.filter(|_| known && budgets[m][p].allow(tick));
                    let expected = plan.sent.get(offers[m][p]).filter(|(t, _)| *t == i);
                    assert_eq!(
                        sent,
                        expected.map(|&(_, k)| k),
                        "{mid} tick={tick} {mode:?} h={horizon} after budget"
                    );
                    offers[m][p] += usize::from(sent.is_some());
                }
            }
        }
        for (m, mode) in MODES.into_iter().enumerate() {
            for (p, horizon) in [40, 28].into_iter().enumerate() {
                let sent = offers[m][p];
                assert_eq!(sent, self.methods[m].plans[p].sent.len());
                let d = &mut durations[m][p];
                d.sort_unstable();
                let n = d.len();
                let us = |percent: usize| d[(n - 1) * percent / 100] as f64 / 1000.;
                eprintln!(
                    "{mid} {mode:?} h={horizon}: {sent} offers, {n}/{} known starts, \
                     12-slot planner only, p50/p95/max us: {:.2}/{:.2}/{:.2}",
                    self.current.len(),
                    us(50),
                    us(95),
                    us(100)
                );
            }
        }
        eprintln!("{mid}: maximum absolute score error {max_error:e}");
    }
}

fn seed() -> Case {
    serde_json::from_str(include_str!("parity_case.json")).unwrap()
}

#[test]
fn synthetic() {
    seed().compare();
}

#[test]
fn the_offer_cannot_consume_future_observer_choices_or_an_unavailable_tail() {
    let mut case = seed();
    let mut frames = case.samples();
    let t = 8; // This bin has a real offer in the synthetic oracle.
    let before = decide(
        &frames[t..t + 80],
        &case.hits,
        &case.kills,
        case.current[t] as usize,
        Mode::Mix,
        40,
    );
    assert_eq!(before.slot, Some(3));
    case.current[t + 1..].fill(3);
    frames[t + 80..].fill(Sample::default());
    case.kills.push(Kill {
        tick: frames[t + 79].tick + 1,
        killer: 3,
        victim: 10,
    });
    let after = decide(
        &frames[t..],
        &case.hits,
        &case.kills,
        case.current[t] as usize,
        Mode::Mix,
        40,
    );
    assert_eq!(before, after);
}

#[test]
#[ignore = "requires local DLNS traces and the reference Python dependencies"]
fn recorded() {
    let root = env::var_os("DLNS_PARITY_DIR").expect("DLNS_PARITY_DIR");
    let id = env::var("DLNS_PARITY_MATCH").expect("DLNS_PARITY_MATCH");
    let mut cmd = Command::new("python");
    cmd.env("OPENBLAS_NUM_THREADS", "1")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/dlns/parity_reference.py"
        ))
        .arg("--root")
        .arg(root)
        .arg("--match")
        .arg(&id);
    if let Some(scores) = env::var_os("DLNS_PARITY_SCORES") {
        cmd.arg("--scores").arg(scores);
    }
    let output = cmd.output().expect("launch Python reference");
    let metrics = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{metrics}");
    let case: Case = serde_json::from_slice(&output.stdout).expect("Python oracle");
    assert_eq!(case.match_id.to_string(), id);
    case.compare();
    eprint!("{metrics}");
}
