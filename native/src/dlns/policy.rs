//! Experimental one-shot editorial planner; this module never changes the
//! observed camera or talks to an external application. Discrete design
//! frozen in program.py. Unit = a 4 Hz display bin (16 game ticks).
//!
//! The caller verifies the display clock, received extent, all 12 slots
//! in conventional team order, direct event identities and human budget.
//! It then supplies [t-8, t+depth] inclusive. The present is *always*
//! index 8. Dilate raw objective pulses by +/-8 only within this prefix.
//! Last eight objective samples are deliberately not consumed.

use super::planner::{Decision, Hit, Kill, Sample};

const N: usize = 12;
const HISTORY: usize = 8;
const GRID: i32 = 16;
const RESERVE: i32 = 8;
const MAX_DEPTH: usize = 79;
const CAPACITY: usize = HISTORY + 1 + MAX_DEPTH;
const MAX_STAGES: usize = 14;
const REFRACTORY_STAGES: usize = 8; // successive possible invitations are a second apart
const REACTION: [usize; 4] = [2, 4, 6, 8];

type Lane = [i32; N];

#[derive(Default, Clone, Copy)]
struct Features {
    pairs: [u64; N],
    pressure: Lane,
    ending: Lane,
}

fn price(depth: usize) -> Option<i32> {
    Some(match depth {
        79 => 525,
        67 => 590,
        55 => 535,
        39 => 430,
        _ => return None,
    })
}

fn hold(reason: &'static str) -> Decision {
    Decision {
        reason,
        ..Decision::default()
    }
}

// Integer basis points, rounded to nearest, ties to even. A tiny direct
// hit is still a contact. Saturating before aggregation does not affect a
// capped severity of 9, and keeps arbitrary valid hit amounts bounded.
fn amount(hit: &Hit) -> i32 {
    let n = 10_000 * i64::from(hit.damage);
    let d = i64::from(hit.max_hp);
    let (a, b) = (n / d, n % d);
    let inc = (2 * b > d) || (2 * b == d && a % 2 == 1);
    (a + i64::from(inc)).clamp(1, 1350) as i32
}

fn pair(a: usize, b: usize) -> Option<usize> {
    let u = a.min(b);
    let v = a.max(b);
    if u < 6 && (6..12).contains(&v) {
        Some(6 * u + v - 6)
    } else {
        None
    }
}

fn contacts(samples: &[Sample], hits: &[Hit], out: &mut [Features]) -> bool {
    let origin = i64::from(samples[0].tick);
    let first = i64::from(samples[HISTORY].tick) - 64;
    let last = i64::from(samples[samples.len() - 1].tick);
    let mut damage = [[0_i32; 36]; CAPACITY];
    for h in hits {
        let t = i64::from(h.tick);
        if t < first || t > last {
            continue;
        }
        let Some(p) = pair(h.attacker, h.victim) else {
            return false;
        };
        if h.damage <= 0 || h.max_hp <= 0 {
            return false;
        }
        // h - 32 < sample <= h + 32, exactly four possible 4 Hz bins.
        let end = ((t + 32 - origin) / i64::from(GRID)) as usize;
        let q = amount(h);
        for lane in damage.iter_mut().take(end + 1).skip(end.saturating_sub(3)) {
            lane[p] = (lane[p] + q).min(1350);
        }
    }
    for (i, s) in samples.iter().enumerate().skip(HISTORY - 2) {
        for (p, &q) in damage[i].iter().enumerate() {
            if q == 0 {
                continue;
            }
            for (cam, view) in s.framed.iter().enumerate() {
                if view[p / 6] && view[6 + p % 6] {
                    out[i].pairs[cam] |= 1_u64 << p;
                    out[i].pressure[cam] = out[i].pressure[cam].max(6 + q / 150);
                }
            }
        }
        for cam in 0..N {
            let count = out[i].pairs[cam].count_ones();
            out[i].pressure[cam] += 3 * i32::from(count >= 2) + 2 * i32::from(count >= 4);
        }
    }
    true
}

fn closings(samples: &[Sample], kills: &[Kill], out: &mut [Features]) -> bool {
    for k in kills {
        if k.tick <= samples[HISTORY].tick || k.tick > samples[samples.len() - 1].tick {
            continue;
        }
        let (u, v) = (k.killer, k.victim);
        if pair(u, v).is_none() {
            return false;
        }
        let end = samples.partition_point(|s| s.tick < k.tick);
        for c in 0..N {
            let seen = |i: usize| samples[i].framed[c][u] && samples[i].framed[c][v];
            let setup = (end.saturating_sub(10)..end - 2)
                .filter(|&j| seen(j))
                .count();
            let finish = (end - 4..end).filter(|&j| seen(j)).count();
            let third = c != u && c != v && setup >= 4 && finish >= 2 && seen(end - 1);
            for (j, f) in out
                .iter_mut()
                .enumerate()
                .take(end)
                .skip(end.saturating_sub(12))
            {
                if seen(j) {
                    let shape = match end - j {
                        1 => 15,
                        2..=3 => 4,
                        4..=8 => 2,
                        _ => 1,
                    };
                    f.ending[c] = f.ending[c].max(shape + i32::from(third));
                }
            }
        }
    }
    true
}

fn reward(s: &Sample, f: &Features, c: usize) -> i32 {
    if !s.active[c] {
        return 0;
    }
    let v = &s.framed[c];
    let both = v[..6].iter().any(|&a| a) && v[6..].iter().any(|&a| a);
    f.pressure[c] + 2 * i32::from(both) + 5 * i32::from(s.objective[c]) + 28 * f.ending[c]
}

fn imminent(f: &[Features], c: usize) -> u64 {
    f[4..15].iter().fold(0, |mask, s| mask | s.pairs[c])
}

fn opens(samples: &[Sample], f: &[Features], cam: usize) -> bool {
    // Recurring visible activity, a supported closing or a visible co-star
    // who will reappear in contact. The POV owner alone never counts.
    if (3..14)
        .filter(|&j| f[j].pressure[cam] > 0 || samples[j].objective[cam])
        .count()
        >= 2
        || (3..13).filter(|&j| f[j].ending[cam] > 0).count() >= 2
    {
        return true;
    }
    for at in [12, 16, 20, 24] {
        let mut bits = f[at].pairs[cam];
        while bits != 0 {
            let p = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let (a, b) = (p / 6, p % 6 + 6);
            let views = [3, 6, 9]
                .into_iter()
                .filter(|&j| {
                    let v = &samples[j].framed[cam];
                    (a != cam && v[a]) || (b != cam && v[b])
                })
                .count();
            if views >= 2 {
                return true;
            }
        }
    }
    false
}

fn penalty(s: &Sample, f: &Features, c: usize, base: i32) -> i32 {
    4 * (base + 5 * f.pressure[c].min(14) + 60 * i32::from(s.objective[c]))
}

/// Return only the first action. Long-term utility is recomputed from
/// the actual next program, not a prewritten shot list. A hypothetical later
/// action is not a request and cannot bypass the caller's rolling budget.
pub(crate) fn decide(
    samples: &[Sample],
    hits: &[Hit],
    kills: &[Kill],
    current: usize,
    latest_tick: i32,
) -> Decision {
    if current >= N {
        return hold("unknown_current");
    }
    let Some(depth) = samples.len().checked_sub(HISTORY + 1) else {
        return hold("warming_up");
    };
    let Some(base) = price(depth) else {
        return hold("invalid_horizon");
    };
    if samples
        .windows(2)
        .any(|s| s[0].tick.checked_add(GRID) != Some(s[1].tick))
    {
        return hold("discontinuous_samples");
    }
    if samples[samples.len() - 1]
        .tick
        .checked_add(RESERVE)
        .is_none_or(|t| t > latest_tick)
    {
        return hold("insufficient_lead");
    }
    if !samples[HISTORY].active[current] {
        return hold("inactive_current");
    }
    let mut features = [Features::default(); CAPACITY];
    if !contacts(samples, hits, &mut features) || !closings(samples, kills, &mut features) {
        return hold("invalid_event");
    }
    let s = &samples[HISTORY..];
    let f = &features[HISTORY..];
    let terminal = depth + 1 - 12;
    let mut prefix = [[0_i32; N]; CAPACITY + 1];
    for i in 0..terminal {
        for c in 0..N {
            prefix[i + 1][c] = prefix[i][c] + reward(&s[i], &f[i], c);
        }
    }
    let mut after = [[0_i32; N]; MAX_STAGES + REFRACTORY_STAGES];
    let mut when = [0_usize; N];
    for stage in (0..=(terminal - 16) / 4).rev() {
        let j = stage * 4;
        let mut valid = [false; N];
        let mut unit = [0_i32; N];
        let mut total = [0_i32; N];
        let mut top = None::<usize>;
        for c in 0..N {
            valid[c] = s[j..j + 12].iter().all(|q| q.active[c]);
            let entry = REACTION
                .into_iter()
                .map(|delay| prefix[j + delay][c])
                .sum::<i32>();
            unit[c] = 4 * prefix[terminal][c] - entry;
            total[c] = unit[c] + after[stage + REFRACTORY_STAGES][c];
            if valid[c] && top.is_none_or(|k| total[c] > total[k]) {
                top = Some(c);
            }
        }
        if stage == 0 {
            let Some(k) = top else {
                return hold("no_valid_camera");
            };
            let cost = penalty(&s[0], &f[0], current, base);
            let gain = total[k] - unit[current] - cost;
            let old = features[HISTORY - 2..=HISTORY]
                .iter()
                .fold(0, |bits, row| bits | row.pairs[current]);
            let protected = old & imminent(f, current);
            let reason = if k == current {
                "keep_current"
            } else if gain <= 0 {
                "below_threshold"
            } else if gain < after[1][current] {
                "better_window"
            } else if !opens(s, f, k) {
                "no_setup"
            } else if protected & !imminent(f, k) != 0 {
                "protect_scene"
            } else {
                "offer"
            };
            return Decision {
                slot: (reason == "offer").then_some(k),
                scores: std::array::from_fn(|c| f64::from(total[c]) / 4.0),
                valid,
                cost: f64::from(cost) / 4.0,
                gain: f64::from(gain) / 4.0,
                reason,
                deferred_by: (reason == "better_window").then_some(when[current]),
            };
        }
        for c in 0..N {
            let wait = after[stage + 1][c];
            let now = top.map_or(0, |q| total[q] - unit[c] - penalty(&s[j], &f[j], c, base));
            if now > 0 && now >= wait {
                when[c] = j;
            }
            after[stage][c] = wait.max(now);
        }
    }
    hold("no_valid_camera")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(h: usize) -> Vec<Sample> {
        (0..=HISTORY + h)
            .map(|i| {
                let mut s = Sample {
                    tick: 1201 + i as i32 * GRID,
                    active: [true; N],
                    ..Sample::default()
                };
                for (p, row) in s.framed.iter_mut().enumerate() {
                    row[p] = true;
                }
                // Two actors and a third equally complete angle.
                if (HISTORY + 4..HISTORY + 18).contains(&i) {
                    for c in [0, 2, 6] {
                        s.framed[c][0] = true;
                        s.framed[c][6] = true;
                    }
                }
                s
            })
            .collect()
    }

    fn result(s: &[Sample], hits: &[Hit], kills: &[Kill], p: usize) -> Decision {
        decide(s, hits, kills, p, s.last().unwrap().tick + RESERVE)
    }

    #[test]
    fn neutral_camera_requires_honest_coverage_no_winner_identity() {
        for h in [39, 55, 67, 79] {
            let s = scene(h);
            let tick = s[HISTORY + 18].tick;
            let a = Kill {
                tick,
                killer: 0,
                victim: 6,
            };
            let b = Kill {
                tick,
                killer: 6,
                victim: 0,
            };
            let r = result(&s, &[], &[a], 4);
            assert_eq!(r.slot, Some(2), "{h} {r:?}");
            assert_eq!(r, result(&s, &[], &[b], 4));
            assert_eq!(result(&s, &[], &[a], 2).slot, None);
            assert_eq!(result(&s, &[], &[], 4).slot, None);
        }
    }

    #[test]
    fn protect_an_observed_pair_and_retain_shared_coverage() {
        let mut s = scene(79);
        let kill = Kill {
            tick: s[HISTORY + 18].tick,
            killer: 0,
            victim: 6,
        };
        let hits = [0, 5].map(|d| Hit {
            tick: s[HISTORY + d].tick,
            attacker: 1,
            victim: 7,
            damage: 100,
            max_hp: 1000,
        });
        for row in &mut s {
            row.framed[4][1] = true;
            row.framed[4][7] = true;
        }
        assert_eq!(result(&s, &hits, &[kill], 4).reason, "protect_scene");
        for row in &mut s[HISTORY + 3..] {
            row.framed[2][1] = true;
            row.framed[2][7] = true;
        }
        assert_eq!(result(&s, &hits, &[kill], 4).slot, Some(2));
    }

    #[test]
    fn no_recommendation_before_setup_and_no_short_lead_fallback() {
        let mut s = scene(79);
        let k = Kill {
            tick: s[HISTORY + 53].tick,
            killer: 0,
            victim: 6,
        };
        for r in &mut s {
            for c in [0, 2, 6] {
                r.framed[c][0] = c == 0;
                r.framed[c][6] = c == 6;
            }
        }
        for r in &mut s[HISTORY + 41..HISTORY + 53] {
            r.framed[2][0] = true;
            r.framed[2][6] = true;
        }
        assert!(result(&s, &[], &[k], 1).slot.is_none());
        assert_eq!(result(&scene(31), &[], &[], 1).reason, "invalid_horizon");
        assert_eq!(result(&s[..HISTORY], &[], &[], 1).reason, "warming_up");
        assert_eq!(result(&s, &[], &[], 12).reason, "unknown_current");
        let last = s.last().unwrap().tick;
        assert_eq!(
            decide(&s, &[], &[k], 1, last + 7).reason,
            "insufficient_lead"
        );
        s[HISTORY].active[1] = false;
        assert_eq!(result(&s, &[], &[], 1).reason, "inactive_current");
        s[3].tick += 1;
        assert_eq!(result(&s, &[], &[], 1).reason, "discontinuous_samples");
    }

    #[test]
    fn poison_unavailable_suffix_cannot_affect_any_exposed_decision_field() {
        let mut s = scene(67);
        let k = Kill {
            tick: s[HISTORY + 18].tick,
            killer: 0,
            victim: 6,
        };
        let baseline = result(&s, &[], &[k], 1);
        let end = s.last().unwrap().tick;
        for r in s.iter_mut().rev().take(8) {
            r.objective = [true; N];
        }
        let mut x = Hit {
            tick: end + 1,
            attacker: 80,
            victim: 0,
            damage: 0,
            max_hp: 0,
        };
        let y = Kill {
            tick: end + 1,
            killer: usize::MAX,
            victim: 999,
        };
        assert_eq!(result(&s, &[x], &[k, y], 1), baseline);
        x.tick = s[HISTORY].tick;
        assert_eq!(result(&s, &[x], &[k], 1).reason, "invalid_event");
        assert_eq!(
            result(
                &s,
                &[],
                &[Kill {
                    tick: x.tick + 1,
                    ..y
                }],
                1
            )
            .reason,
            "invalid_event"
        );
    }

    #[test]
    fn hit_range_is_left_closed_and_right_open() {
        let s = scene(39);
        let i = HISTORY + 10;
        let mut f = [Features::default(); CAPACITY];
        let h = Hit {
            tick: s[i].tick,
            attacker: 0,
            victim: 6,
            damage: 1,
            max_hp: 32,
        };
        assert_eq!(amount(&h), 312); // 312.5 ties down
        assert_eq!(amount(&Hit { damage: 3, ..h }), 938); // 937.5 ties up
        assert!(contacts(&s, &[h], &mut f));
        assert_eq!(f[i - 2].pairs[2], 0);
        assert!(f[i - 1..=i + 2].iter().all(|v| v.pairs[2] == 1));
        assert_eq!(f[i + 3].pairs[2], 0);
    }
}
