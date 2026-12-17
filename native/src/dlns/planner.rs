//! Rolling, single-offer port of dlns_window.py / dlns_cuts.py.
//! Ticks are 64 Hz; indices and durations below are 4 Hz display samples.
//! There is deliberately no observer timeline: each start assumes the same
//! confirmed camera. The caller budgets offers, not predicted acceptances.

use serde::{Deserialize, Serialize};

const SLOTS: usize = 12;
const STEP: i32 = 16;
const LOOK: usize = 40;
const SHORT_LOOK: usize = 28;
const GAP: usize = 32;
const MAX_OFFSET: usize = 39; // Last exchange bin +19, survival through +20.
const DELAYS: [usize; 4] = [2, 4, 6, 8];
const HOLDS: [usize; 2] = [16, 24];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Mode {
    Alerts,
    Window,
    Mix,
    Scenes,
    Muted,
}

/// Complete grid sample; all slot indices are zero-based, never entity IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub tick: i32,
    pub active: [bool; SLOTS],
    /// [camera][actor], including the active owner on the diagonal.
    pub framed: [[bool; SLOTS]; SLOTS],
    /// Already dilated by +/-8 samples, as in dlns_views.py.
    pub objective: [bool; SLOTS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hit {
    pub tick: i32,
    pub attacker: usize,
    pub victim: usize,
    pub damage: i32,
    pub max_hp: i32,
}

/// Directly resolved events only, not post-match credit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kill {
    pub tick: i32,
    pub killer: usize,
    pub victim: usize,
}

/// Diagnostics only. The operator cue receives the slot, not the forecast.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Decision {
    pub slot: Option<usize>,
    pub scores: [f64; SLOTS],
    pub valid: [bool; SLOTS],
    pub reason: &'static str,
    /// Best legal score minus current score minus cost (before scheduling).
    pub gain: f64,
    pub cost: f64,
    pub deferred_by: Option<usize>,
}

impl Decision {
    fn abstain(reason: &'static str) -> Self {
        Self {
            reason,
            ..Self::default()
        }
    }
}

type Life = [usize; SLOTS];

fn run_lengths(samples: &[Sample]) -> Vec<Life> {
    let mut life = vec![[0; SLOTS]; samples.len() + 1];
    for i in (0..samples.len()).rev() {
        for (slot, &active) in samples[i].active.iter().enumerate() {
            if active {
                life[i][slot] = 1 + life[i + 1][slot];
            }
        }
    }
    life
}

#[derive(Clone, Default)]
struct Pressure {
    contact: [bool; SLOTS],
    pulse: [f64; SLOTS],
}

/// dlns_rank.features contact and dlns_window.exchanges use different radii.
/// pressure()'s two right insertions give sample-R <= hit < sample+R.
/// Inputs are the bounded slice of mapped PvP hits, in any packet order.
fn pressure(sample: &Sample, life: &Life, hits: &[Hit], with_exchanges: bool) -> Pressure {
    let mut out = Pressure::default();
    let mut incoming = [[0.0_f32; SLOTS]; SLOTS];
    for hit in hits {
        let dt = i64::from(hit.tick) - i64::from(sample.tick);
        if !(-64..64).contains(&dt) {
            continue;
        }
        let (a, v) = (hit.attacker, hit.victim);
        if (-32..32).contains(&dt) {
            // Contact uses at least one unit per hit even when rint gives 0.
            for (contact, view) in out.contact.iter_mut().zip(&sample.framed) {
                *contact |= view[a] && view[v];
            }
        }
        if with_exchanges {
            let ratio = 10_000.0 * f64::from(hit.damage) / f64::from(hit.max_hp);
            incoming[v][a] += ratio.round_ties_even() as f32;
        }
    }
    if with_exchanges {
        for (v, damage) in incoming.iter().enumerate() {
            let amount: f32 = damage.iter().sum();
            if amount < 2500.0 || life[v] <= 20 {
                continue;
            }
            // NumPy argmax keeps the first attacker on equal damage.
            let mut a = 0;
            for k in 1..SLOTS {
                if damage[k] > damage[a] {
                    a = k;
                }
            }
            if life[a] <= 20 {
                continue;
            }
            let strength = f64::from((amount / 4500.0).min(1.0));
            for (pulse, view) in out.pulse.iter_mut().zip(&sample.framed) {
                if view[a] && view[v] {
                    *pulse = pulse.max(strength);
                }
            }
        }
    }
    out
}

// One bit per sample strictly before death. Bit 0 is the last one.
// Setup is [end-14, end-2); finish is [end-4, end). They overlap.
const SETUP: u16 = ((1 << 12) - 1) << 2;
const FINISH: u16 = 0b1111;

fn grade(end: usize, t: usize, slot: usize, life: &[Life], visible: u16, actor: bool) -> f64 {
    let before = |i| (1_u16 << end.saturating_sub(i).min(14)) - 1;
    let mut score = 0.0;
    let mut stable = true;
    for delay in DELAYS {
        let start = t + delay;
        for hold in HOLDS {
            let stop = start + hold.min(life[start][slot]);
            let seen = visible & before(start) & !before(stop);
            let intro = (seen & SETUP).count_ones();
            let finish = seen & FINISH;
            let joint = intro >= 4 && finish & 1 != 0;
            stable &= joint;
            if joint {
                score += if actor { 8.0 - 4.0 } else { 8.0 };
            }
            if finish == FINISH {
                score += 3.0;
            }
            score += 2.0 * f64::from(intro.min(8)) / 8.0 + f64::from(finish.count_ones()) / 4.0;
        }
    }
    score / (DELAYS.len() * HOLDS.len()) as f64 + if stable { 1.5 } else { 0.0 }
}

#[derive(Clone, Default)]
struct Rating {
    scores: [f64; SLOTS],
    discount: [bool; SLOTS],
}

fn grade_events(samples: &[Sample], life: &[Life], kills: &[Kill], rows: &mut [Rating]) {
    for kill in kills {
        let end = samples.partition_point(|s| s.tick < kill.tick);
        if end < 3 || end == samples.len() {
            continue;
        }
        let mut visible = [0_u16; SLOTS];
        for (bit, sample) in samples[..end].iter().rev().take(14).enumerate() {
            for (mask, view) in visible.iter_mut().zip(&sample.framed) {
                if view[kill.killer] && view[kill.victim] {
                    *mask |= 1 << bit;
                }
            }
        }
        // Equivalent to grade()'s ids on an uninterrupted 16-tick grid.
        let first = end.saturating_sub(MAX_OFFSET);
        for (t, row) in rows.iter_mut().enumerate().take(end - 2).skip(first) {
            for (slot, &mask) in visible.iter().enumerate() {
                if mask != 0 {
                    let actor = slot == kill.killer || slot == kill.victim;
                    row.scores[slot] += grade(end, t, slot, life, mask, actor);
                }
            }
            // offers(): assign, do not accumulate on multi-kills.
            if (5..=28).contains(&(end - t)) {
                row.discount[kill.killer] = true;
            }
        }
    }
}

/// dlns_plan.schedule: compare up to two spaced opportunities, never plan
/// a second cut in a single scene. Ties go to the earliest start.
fn schedule(gains: &[f64]) -> usize {
    let mut best = 0;
    let mut value = 0.0;
    for (i, &gain) in gains.iter().enumerate() {
        let tail = gains.get(i + GAP..).unwrap_or_default();
        let second = tail.iter().copied().fold(0.0, f64::max);
        let total = gain.max(0.0) + second;
        if total > value {
            value = total;
            best = i;
        }
    }
    best
}

/// Evaluate exactly one quarter-second invitation. A full horizon is 40+39
/// bins beyond now, the single-opportunity fallback is 28+39. Never pad
/// missing bins or inspect a recorded future camera selection.
pub(crate) fn decide(
    samples: &[Sample],
    hits: &[Hit],
    kills: &[Kill],
    current: usize,
    mode: Mode,
    horizon: usize,
) -> Decision {
    let (exchange_weight, base_cost) = match mode {
        Mode::Alerts => return Decision::abstain("legacy_alerts"),
        Mode::Scenes => return Decision::abstain("history_required"),
        Mode::Window => (0.0, 6.0),
        Mode::Mix => (6.0, 8.0),
        Mode::Muted => (5.0, 7.0),
    };
    if current >= SLOTS {
        return Decision::abstain("unknown_current");
    }
    if !matches!(horizon, LOOK | SHORT_LOOK) {
        return Decision::abstain("invalid_horizon");
    }
    let Some(samples) = samples.get(..=horizon + MAX_OFFSET) else {
        return Decision::abstain("insufficient_lead");
    };
    if samples
        .windows(2)
        .any(|s| s[0].tick.checked_add(STEP) != Some(s[1].tick))
    {
        return Decision::abstain("discontinuous_samples");
    }
    let first = samples[0].tick;
    let last = samples[horizon + MAX_OFFSET].tick;
    if hits.iter().any(|h| {
        (first..samples[horizon + 23].tick).contains(&h.tick)
            && (h.attacker >= SLOTS
                || h.victim >= SLOTS
                || h.attacker == h.victim
                || h.damage <= 0
                || h.max_hp <= 0)
    }) || kills
        .iter()
        .any(|k| k.tick > first && k.tick <= last && (k.killer >= SLOTS || k.victim >= SLOTS))
    {
        return Decision::abstain("invalid_event");
    }

    let life = run_lengths(samples);
    let mut rows = vec![Rating::default(); horizon + 1];
    grade_events(samples, &life, kills, &mut rows);
    let exposure: Vec<_> = (4..=horizon + 19)
        .map(|i| pressure(&samples[i], &life[i], hits, exchange_weight > 0.0))
        .collect();
    let mut gains = [0.0; LOOK + 1];
    let mut decision = Decision::default();
    for (t, row) in rows.iter_mut().enumerate() {
        let mut best: Option<usize> = None;
        let mut valid = [false; SLOTS];
        for slot in 0..SLOTS {
            let span = life[t + 4][slot].min(16);
            let mut contact = 0.0;
            let mut pulse = 0.0;
            for p in &exposure[t..t + span] {
                contact += if p.contact[slot] { 0.25 } else { 0.0 };
                pulse += p.pulse[slot];
            }
            let discount = if mode == Mode::Muted && row.discount[slot] {
                if exposure[t].contact[slot] { 2.0 } else { 4.0 }
            } else {
                0.0
            };
            row.scores[slot] += contact;
            row.scores[slot] += exchange_weight * (pulse / 5.0).min(1.0);
            row.scores[slot] -= discount;
            valid[slot] = life[t][slot] >= 12;
            if valid[slot] && best.is_none_or(|k| row.scores[slot] > row.scores[k]) {
                best = Some(slot);
            }
        }
        // Even when the current slot goes dark, compare its actual score;
        // validity filters possible destinations, not this fixed baseline.
        let protected = samples[t].objective[current];
        let cost = base_cost + if protected { 4.0 } else { 0.0 };
        let gain = best.map_or(0.0, |k| row.scores[k] - row.scores[current] - cost);
        gains[t] = gain;
        if t == 0 {
            decision = Decision {
                slot: best.filter(|_| gain > 0.0),
                scores: row.scores,
                valid,
                cost,
                gain,
                deferred_by: None,
                reason: match best {
                    None => "no_valid_camera",
                    Some(_) if gain > 0.0 => "offer",
                    Some(k) if k == current => "keep_current",
                    Some(_) if protected && gain > -4.0 => "protect_objective",
                    _ => "below_threshold",
                },
            };
        }
    }
    if decision.slot.is_some() {
        let start = schedule(&gains[..=horizon]);
        if start != 0 {
            decision.slot = None;
            decision.deferred_by = Some(start);
            decision.reason = "better_window";
        }
    }
    decision
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Vec<Sample> {
        (0..80)
            .map(|i| {
                let mut s = Sample {
                    tick: 1201 + i * STEP,
                    active: [true; SLOTS],
                    ..Sample::default()
                };
                for (slot, view) in s.framed.iter_mut().enumerate() {
                    view[slot] = true;
                }
                for camera in [1, 2, 3, 7] {
                    s.framed[camera][1] = true;
                    s.framed[camera][7] = true;
                }
                s
            })
            .collect()
    }

    fn kill(tick: i32) -> Kill {
        Kill {
            tick,
            killer: 1,
            victim: 7,
        }
    }

    fn hit(tick: i32) -> Hit {
        Hit {
            tick,
            attacker: 1,
            victim: 7,
            damage: 500,
            max_hp: 1000,
        }
    }

    #[test]
    fn stable_third_view_and_fixed_baseline() {
        let s = scene();
        let k = kill(s[18].tick);
        let d = decide(&s, &[], &[k], 0, Mode::Window, LOOK);
        assert_eq!(d.slot, Some(2)); // Earliest equal slot; actors do not win ties here.
        assert_eq!(d.scores[2], 15.5);
        assert_eq!(d.scores[1], 11.5);
        assert_eq!(d.scores[7], d.scores[1]);
        assert_eq!(d.gain, 9.5);
        for current in [1, 2, 3, 7] {
            assert_eq!(
                decide(&s, &[], &[k], current, Mode::Window, LOOK).slot,
                None
            );
        }
        let same = decide(&s, &[], &[kill(k.tick - 15)], 0, Mode::Window, LOOK);
        assert_eq!(same, d);
        // Just beyond the bin, one of eight timings misses the last sample.
        let late = decide(&s, &[], &[kill(k.tick + 1)], 0, Mode::Window, LOOK);
        assert_eq!(late.scores[2], (7.0 * 14.0 + 2.75) / 8.0);
        assert_eq!((late.slot, late.deferred_by), (None, Some(1)));
    }

    #[test]
    fn no_credit_after_camera_loss_and_no_masked_baseline() {
        let mut s = scene();
        s[11].active[2] = false;
        s[12].active[3] = false;
        let d = decide(&s, &[], &[kill(s[18].tick)], 2, Mode::Window, LOOK);
        assert!(!d.valid[2]);
        assert!(d.valid[3]);
        assert_eq!(d.scores[2], (7.0 + 7.0 + 5.0 + 3.0) / 16.0);
        assert_eq!(d.scores[3], (8.0 + 8.0 + 6.0 + 4.0) / 16.0);
        assert_eq!(d.gain, d.scores[1] - d.scores[2] - 6.0);
    }

    #[test]
    fn sustained_exchange_strict_threshold_and_objective() {
        let mut s = scene();
        let hits = [5, 9, 13, 17].map(|i| hit(s[i].tick));
        let window = decide(&s, &hits, &[], 0, Mode::Window, LOOK);
        assert_eq!((window.scores[2], window.slot), (4.0, None));
        for mode in [Mode::Mix, Mode::Muted] {
            let at_cost = decide(&s, &hits[..2], &[], 0, mode, LOOK);
            assert_eq!((at_cost.gain, at_cost.slot), (0.0, None));
            let take = decide(&s, &hits, &[], 0, mode, LOOK);
            assert_eq!((take.gain, take.slot), (2.0, Some(1)));
            s[0].objective[0] = true;
            let hold = decide(&s, &hits, &[], 0, mode, LOOK);
            assert_eq!((hold.gain, hold.slot), (-2.0, None));
            assert_eq!(hold.reason, "protect_objective");
            s[0].objective[0] = false;
        }
    }

    #[test]
    fn pressure_half_open_edges_round_even_and_survival() {
        let s = scene()[10];
        let life = [21; SLOTS];
        let at = |dt| pressure(&s, &life, &[hit(s.tick + dt)], true);
        assert!(!at(-33).contact[2] && at(-32).contact[2]);
        assert!(at(31).contact[2] && !at(32).contact[2]);
        assert_eq!((at(-65).pulse[2], at(-64).pulse[2]), (0.0, 1.0));
        assert_eq!((at(63).pulse[2], at(64).pulse[2]), (1.0, 0.0));
        let rounded = |damage| {
            let h = Hit {
                damage,
                max_hp: 20_000,
                ..hit(s.tick)
            };
            pressure(&s, &life, &[h], true).pulse[2]
        };
        assert_eq!(rounded(4998), 0.0);
        assert_eq!(rounded(4999), f64::from(2500.0_f32 / 4500.0));
        assert_eq!(rounded(5001), rounded(4999));
        for lost in [1, 7] {
            let mut short = life;
            short[lost] = 20;
            let p = pressure(&s, &short, &[hit(s.tick)], true);
            assert_eq!(p.pulse[2], 0.0);
            assert!(p.contact[2]);
        }
    }

    #[test]
    fn exchanges_use_main_attacker_and_max_not_sum() {
        let mut s = scene()[10];
        s.framed[2][8] = true;
        s.framed[4][3] = true;
        s.framed[4][7] = true;
        let a = Hit {
            damage: 150,
            ..hit(s.tick)
        };
        let b = Hit { attacker: 3, ..a };
        let c = Hit {
            victim: 8,
            damage: 250,
            ..a
        };
        let p = pressure(&s, &[21; SLOTS], &[b, a, c], true);
        assert_eq!(p.pulse[2], f64::from(3000.0_f32 / 4500.0));
        assert_eq!(p.pulse[4], 0.0);
        assert!(p.contact[4]);
    }

    #[test]
    fn muted_discount_applies_once_only_in_entry_window() {
        let s = scene();
        for (end, expected) in [(4, 0.0), (5, 4.0), (28, 4.0), (29, 0.0)] {
            let k = kill(s[end].tick);
            let events = [k, Kill { victim: 8, ..k }];
            let w = decide(&s, &[], &events, 0, Mode::Window, LOOK);
            let m = decide(&s, &[], &events, 0, Mode::Muted, LOOK);
            assert_eq!(w.scores[1] - m.scores[1], expected);
            assert_eq!(w.scores[7], m.scores[7]);
        }
        let events = [kill(s[18].tick)];
        let hits = [Hit {
            damage: 1,
            ..hit(s[4].tick)
        }];
        let w = decide(&s, &hits, &events, 0, Mode::Window, LOOK);
        let m = decide(&s, &hits, &events, 0, Mode::Muted, LOOK);
        assert_eq!(w.scores[1] - m.scores[1], 2.0);
    }

    #[test]
    fn compare_two_opportunities_without_promising_a_followup() {
        let mut gains = [0.0; LOOK + 1];
        gains[0] = 4.0;
        gains[15] = 6.0;
        gains[32] = 2.0;
        assert_eq!(schedule(&gains), 0); // Equal totals favor now.
        assert_eq!(schedule(&gains[..=SHORT_LOOK]), 15);
        gains[32] = 1.0;
        assert_eq!(schedule(&gains), 15);
        gains[31] = 3.0;
        assert_eq!(schedule(&gains), 15); // Too close to combine with now.
        gains[40] = 4.0;
        assert_eq!(schedule(&gains), 0);
    }

    #[test]
    fn clip_to_lead_and_fail_closed_on_gaps_or_bad_input() {
        for horizon in [SHORT_LOOK, LOOK] {
            let mut s = scene();
            let n = horizon + MAX_OFFSET + 1;
            let k = kill(s[18].tick);
            let run = |s: &[Sample]| decide(s, &[], &[k], 0, Mode::Mix, horizon);
            let expected = run(&s[..n]);
            assert_eq!(expected.slot, Some(2));
            assert_eq!(run(&s[..n - 1]).reason, "insufficient_lead");
            let later = s[n - 1].tick + 1;
            s.resize(n + 1, Sample::default());
            let extra = decide(&s, &[hit(later)], &[k, kill(later)], 0, Mode::Mix, horizon);
            assert_eq!(extra, expected);
            let bad = Hit {
                max_hp: 0,
                ..hit(s[5].tick)
            };
            assert_eq!(
                decide(&s, &[bad], &[k], 0, Mode::Mix, horizon).reason,
                "invalid_event"
            );
            assert_eq!(
                decide(&s, &[], &[k], 12, Mode::Mix, horizon).reason,
                "unknown_current"
            );
            s[n - 1].tick -= 1;
            assert_eq!(run(&s).reason, "discontinuous_samples");
        }
    }
}
