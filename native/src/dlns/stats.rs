//! Manual, advisory check for a five-second graphics insert. No output to
//! OBS. "Low" means no qualifying pressure was observed, never "safe".
//! The operator still decides whether to show anything.
use super::{
    ingest::ObjectiveObservation,
    window::{RESERVE, Recording, clock_ok, lineup},
};
use crate::{SLOT_COUNT, match_state::Frame, spatial::world};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StatsReply {
    Low,
    Busy,
    Unknown,
}

const GRID: usize = 16;
const HISTORY: usize = 17 * GRID;
// One second of on-screen validity plus one extra second to return to
// the production controls. The graphics insert itself lasts five seconds.
const FUTURE: usize = 28 * GRID;

/// Require the full lead *inside* the displayed clip; unseen availability
/// from the picker tail cannot attest events omitted from that tail.
pub(super) fn stats_bounds(
    len: usize,
    index: usize,
    received: usize,
) -> Option<(usize, usize, usize)> {
    if index >= len {
        return None;
    }
    // A click can fall just after a sample. Round up the far boundary,
    // never the elapsed time available to the operator.
    let anchor = index.checked_next_multiple_of(GRID)?;
    let first = anchor.checked_sub(HISTORY)?;
    let end = anchor.checked_add(FUTURE)?;
    let seal = end.checked_add(RESERVE as usize)?;
    (seal < len && seal <= received).then_some((first, anchor, end))
}

impl Recording {
    pub(super) fn stats(&self, frames: &[Frame], index: usize, received: usize) -> StatsReply {
        use StatsReply::*;
        let Some((first, anchor, end)) = stats_bounds(frames.len(), index, received) else {
            return Unknown;
        };
        if !clock_ok(frames, &[], first, end) {
            return Unknown;
        }
        let Some(identity) = lineup(&frames[anchor]) else {
            return Unknown;
        };
        if lineup(&frames[index]) != Some(identity) {
            return Unknown;
        }
        if (first..=end).step_by(GRID).any(|n| {
            self.samples
                .get(n / GRID)
                .and_then(Option::as_ref)
                .is_none_or(|s| s.tick != frames[n].tick)
                || self.lineups.get(n / GRID) != Some(&Some(identity))
                || lineup(&frames[n]) != Some(identity)
        }) {
            return Unknown;
        }
        let t = frames[anchor].tick;
        let display = frames[index].tick;
        let upper = frames[end].tick;
        // A base guardian can disappear between two snapshots without a
        // low-health sample. Use only a delivered anonymous timestamp, in
        // addition to pressure. Disappearance by itself is not a destruction.
        let range = display.saturating_sub(128)..=upper;
        let mut interrupted = false;
        for &(tick, valid) in &self.events.boss_stamps {
            if range.contains(&tick) {
                if !valid {
                    return Unknown;
                }
                interrupted = true;
            }
        }
        if interrupted {
            return Busy;
        }
        // No post-match kills or future winner/loser IDs. A raw loss of
        // life in either team is also a reason not to cover the play, even
        // if the hit arrived in the same display bin as the final HP drop.
        let alive = |frame: &Frame| {
            frame
                .players
                .iter()
                .filter(|p| p.alive())
                .fold(0_u16, |mask, p| mask | (1 << (p.slot - 1)))
        };
        // The last 250 ms before the end of the insert is sealed by
        // the sample at end, not by end - GRID. Include that boundary
        // for every pressure source, not just for losses of life.
        for n in (anchor - 8 * GRID..=end).step_by(GRID) {
            if alive(&frames[n - GRID]) & !alive(&frames[n]) != 0 {
                return Busy;
            }
        }
        if self
            .events
            .kills
            .iter()
            .any(|k| (display.saturating_sub(128)..=display).contains(&k.tick))
        {
            return Busy;
        }
        if self.events.towers.iter().any(|(tick, pulse)| {
            (t.saturating_sub(15 * 16)..=upper).contains(tick) && pulse.recent_hit
        }) {
            return Busy;
        }
        // The general planner's objective mask includes the urn. Carrying
        // it in isolation is not a veto for a manual statistics request.
        for n in (first + GRID..=end).step_by(GRID) {
            if major_objective(&frames[n - GRID], &frames[n]) {
                return Busy;
            }
        }
        for n in (anchor..=end).step_by(GRID) {
            let frame = &frames[n];
            let past = frame.tick.saturating_sub(12 * 16);
            let hits = &self.events.hits;
            let nearby = &hits[hits.partition_point(|h| h.tick <= past)
                ..hits.partition_point(|h| h.tick <= frame.tick)];
            let mut accumulated = [[0f64; SLOT_COUNT]; SLOT_COUNT];
            for hit in nearby {
                let (a, b) = (hit.attacker, hit.victim);
                if a >= SLOT_COUNT
                    || b >= SLOT_COUNT
                    || a == b
                    || hit.max_hp <= 0
                    || hit.damage <= 0
                {
                    return Unknown;
                }
                accumulated[a.min(b)][a.max(b)] += f64::from(hit.damage) / f64::from(hit.max_hp);
            }
            for (i, p) in frame.players.iter().enumerate() {
                if !p.alive() || p.hidden {
                    continue;
                }
                let a = usize::from(p.slot - 1);
                for q in &frame.players[i + 1..] {
                    if !q.alive() || q.hidden || p.team == q.team {
                        continue;
                    }
                    let b = usize::from(q.slot - 1);
                    if accumulated[a.min(b)][a.max(b)] >= 0.1
                        && world(p.position).distance(world(q.position)) <= 25.
                    {
                        return Busy;
                    }
                }
            }
        }
        Low
    }
}

fn major_objective(before: &Frame, now: &Frame) -> bool {
    now.objectives.iter().any(|obj| {
        let Some(current) = ObjectiveObservation::read(now.tick, obj) else {
            return false;
        };
        // Share the HP evidence, not the policy for which POV to recommend.
        before.objectives.iter().any(|p| {
            p.entity_index == obj.entity_index
                && ObjectiveObservation::read(before.tick, p)
                    .is_some_and(|prev| current.damaged_since(prev))
        }) && now
            .players
            .iter()
            .any(|p| world(p.position).distance(world(obj.position)) <= 20.)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dlns::{
            guardian::Pulse,
            ingest::Events,
            planner::{Hit, Kill, Sample},
        },
        ingest::sparse_demo_frame,
        match_state::{Objective, ObjectiveKind},
    };

    fn example() -> (Vec<Frame>, Recording) {
        let f = sparse_demo_frame(1);
        let mut frames = vec![f.clone(); 801];
        for (i, frame) in frames.iter_mut().enumerate() {
            frame.tick = i as i32 + 1;
            frame.match_time_secs = Some(f64::from(frame.tick) / 64.);
            frame.players = (1u8..=12)
                .map(|id| {
                    let mut p = f.players[0].clone();
                    p.slot = id;
                    p.controller_index = i32::from(id);
                    p.pawn_index = 100 + i32::from(id);
                    p.hero = u32::from(id);
                    p.team = if id <= 6 { 2 } else { 3 };
                    p.flags.alive = true;
                    p
                })
                .collect();
        }
        let r = Recording {
            events: Events::default(),
            samples: frames
                .iter()
                .step_by(GRID)
                .map(|f| {
                    Some(Sample {
                        tick: f.tick,
                        ..Default::default()
                    })
                })
                .collect(),
            lineups: frames.iter().step_by(GRID).map(lineup).collect(),
            tail_clock: Vec::new(),
        };
        (frames, r)
    }

    #[test]
    #[ignore = "real delayed double base destruction and collision geometry"]
    fn anonymous_objective_notice_covers_a_missed_pressure_window() -> anyhow::Result<()> {
        use crate::camera_clip::CameraClip;
        use std::{fs::File, io::BufReader, path::PathBuf};
        let path = PathBuf::from(std::env::var("DM_MIX_KNOWN_REPLAY")?);
        let mut reader = BufReader::with_capacity(
            4 * 1024 * 1024,
            File::open(std::env::var("DM_MIX_COLLISION")?)?,
        );
        let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(
            &mut reader,
        )?);
        let first = 135425 - HISTORY as i32;
        let end = 135425 + FUTURE as i32 + RESERVE;
        let (frames, events) = crate::dlns::ingest::load(&path, first, end, end, None)?;
        assert_eq!(frames[HISTORY].tick, 135425);
        for at in [135684, 135854] {
            assert!(events.boss_stamps.contains(&(at, true)), "missing {at}");
        }
        let mut r = Recording::new(&frames, events, &clip);
        assert_eq!(r.stats(&frames, HISTORY, frames.len() - 1), StatsReply::Busy);
        r.events.boss_stamps.clear();
        println!("same window without notices: {:?}", r.stats(&frames, HISTORY, frames.len() - 1));
        Ok(())
    }

    #[test]
    fn graphics_check_uses_only_visible_delivered_objective_events() {
        use StatsReply::*;
        let (f, mut r) = example();
        let now = HISTORY;
        let min = now + FUTURE + RESERVE as usize;
        let lo = f[now].tick - 128;
        let hi = f[now + FUTURE].tick;
        r.events.boss_stamps = vec![(lo - 1, false), (hi + 1, true)];
        assert_eq!(r.stats(&f, now, min), Low);
        for at in [lo, lo + 1, hi - 1, hi] {
            r.events.boss_stamps = vec![(at, true)];
            assert_eq!(r.stats(&f, now, min - 1), Unknown);
            assert_eq!(r.stats(&f, now, min), Busy);
            r.events.boss_stamps.push((at, false));
            assert_eq!(r.stats(&f, now, min), Unknown);
        }
        r.events.boss_stamps = vec![(lo, false), (hi + 1, true)];
        // Between 4 Hz snapshots, use the button time for the lower bound,
        // and seal the entire insert with the next snapshot at the far end.
        assert_eq!(r.stats(&f, now + 1, min + GRID), Busy);
        r.events.boss_stamps.clear();
        assert_eq!(r.stats(&f, now + 1, min + GRID), Low);
    }

    #[test]
    fn stats_graphic_requires_a_valid_contiguous_objective_hp_drop() {
        let (mut frames, r) = example();
        let now = HISTORY;
        let prior = now - GRID;
        let min = now + FUTURE + RESERVE as usize;
        let shell = Objective {
            entity_index: 99,
            serial: 12,
            kind: ObjectiveKind::Patron,
            team: 2,
            position: frames[now].players[0].position,
            hp: 900,
            max_hp: 1000,
            model: None,
            rotation: None,
            scale: None,
            phase: Default::default(),
            mesh_group_mask: u64::MAX,
        };
        frames[prior].objectives = vec![shell];
        frames[now].objectives = vec![Objective {
            hp: 1,
            max_hp: 1,
            ..shell
        }];
        assert_eq!(
            r.stats(&frames, now, min),
            StatsReply::Low,
            "1/1 is not a measured health pool"
        );
        frames[now].objectives[0] = Objective { hp: 0, ..shell };
        assert_eq!(
            r.stats(&frames, now, min),
            StatsReply::Busy,
            "explicit terminal zero on a valid pool is evidence"
        );
        frames[now].objectives[0].serial += 1;
        assert_eq!(r.stats(&frames, now, min), StatsReply::Low);
        frames[now].objectives[0].serial = shell.serial;
        frames[prior - GRID].objectives = vec![shell];
        frames[prior].objectives.clear();
        assert_eq!(
            r.stats(&frames, now, min),
            StatsReply::Low,
            "cannot span an absent objective sample"
        );
        assert!(!major_objective(&frames[prior - GRID], &frames[now]));
    }

    #[test]
    fn graphics_use_real_coverage_not_future_death_or_an_urn_mask() {
        use StatsReply::*;
        let (mut f, mut r) = example();
        let now = HISTORY; // tick 273
        let min = now + FUTURE + RESERVE as usize;
        assert_eq!(r.stats(&f, now, min - 1), Unknown);
        assert_eq!(r.stats(&f, now + 1, min), Unknown);
        assert_eq!(r.stats(&f, now, min), Low);
        r.events.kills.push(Kill {
            tick: 274,
            killer: 1,
            victim: 7,
        });
        r.events.objectives.push((273, [true; 12]));
        assert_eq!(r.stats(&f, now, min), Low);
        f[now + 27 * GRID].players[1].hidden = true;
        assert_eq!(r.stats(&f, now, min), Low);
        f[now + 27 * GRID].players[1].hp = 0;
        assert_eq!(r.stats(&f, now, min), Busy);
        f[now + 27 * GRID].players[1].hp = 100;
        r.events.kills[0].tick = 273;
        assert_eq!(r.stats(&f, now, min), Busy);
        r.events.kills.clear();
        r.events.towers.push((
            273 + 27 * 16,
            Pulse {
                team: Some(2),
                recent_hit: true,
            },
        ));
        assert_eq!(r.stats(&f, now, min), Busy);
        r.events.towers[0].0 += 16;
        assert_eq!(r.stats(&f, now, min), Busy);
        r.events.towers[0].0 += 16;
        assert_eq!(r.stats(&f, now, min), Low);
        f[now + FUTURE].players[1].hp = 0;
        assert_eq!(r.stats(&f, now, min), Busy, "the last partially elapsed bin is covered");
        f[now + FUTURE].players[1].hp = 100;
        f[now + 26 * GRID].players[1].hp = 0;
        assert_eq!(
            r.stats(&f, now, min),
            Busy,
            "allow a delayed return from OBS"
        );
        f[now + 26 * GRID].players[1].hp = 100;
        r.events.hits.push(Hit {
            tick: 273 + 28 * 16 - 12,
            attacker: 0,
            victim: 6,
            damage: 100,
            max_hp: 100,
        });
        assert_eq!(r.stats(&f, now, min), Busy);
        r.events.hits.clear();
        f[now + 7].match_time_secs = None;
        assert_eq!(r.stats(&f, now, min), Unknown);
    }

    /// Independent counterexample found in the early session audit:
    /// a base structure disappears just inside a proposed 5 s overlay.
    /// The identifiers below are a private replay fixture, not runtime
    /// thresholds or special handling of this recording.
    #[test]
    #[ignore = "DLNS #68 recording, verified Midtown cache; no graphics or game"]
    fn a_real_barrack_pressure_window_is_not_a_lane_announcement() -> anyhow::Result<()> {
        use crate::camera_clip::CameraClip;
        use std::{fs::File, io::BufReader, path::PathBuf};
        let path = PathBuf::from(std::env::var("DM_MIX_BARRACK_REPLAY")?);
        let mut reader = BufReader::with_capacity(
            4 * 1024 * 1024,
            File::open(std::env::var("DM_MIX_COLLISION")?)?,
        );
        let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(
            &mut reader,
        )?);
        let first = 112001 - HISTORY as i32;
        let end = 112001 + FUTURE as i32 + RESERVE;
        let (frames, events) = crate::dlns::ingest::load(&path, first, end, end, None)?;
        assert_eq!(frames[HISTORY].tick, 112001);
        assert!(frames[HISTORY].objectives.iter().any(|o| {
            o.kind == ObjectiveKind::Guardian && o.entity_index == 1797 && o.hp > 0
        }));
        let pulses = events.towers.iter()
            .filter(|(at, p)| (112001 - 15 * 16..=end).contains(at) && p.recent_hit)
            .collect::<Vec<_>>();
        println!("protected base hits in window: {}", pulses.len());
        assert!(!pulses.is_empty());
        assert!(pulses.iter().all(|(_, p)| p.team.is_none()));
        let mut r = Recording::new(&frames, events, &clip);
        assert_eq!(r.stats(&frames, HISTORY, frames.len() - 1), StatsReply::Busy);
        r.events.towers.clear();
        println!("same window without tower veto: {:?}", r.stats(&frames, HISTORY, frames.len() - 1));
        Ok(())
    }

    #[test]
    fn bidirectional_damage_requires_a_nearby_visible_pair() {
        use StatsReply::*;
        let (mut f, mut r) = example();
        r.events.hits = vec![
            Hit {
                tick: 273,
                attacker: 0,
                victim: 6,
                damage: 5,
                max_hp: 100,
            },
            Hit {
                tick: 273 + 11 * 16,
                attacker: 6,
                victim: 0,
                damage: 50,
                max_hp: 1000,
            },
        ];
        assert_eq!(r.stats(&f, HISTORY, 800), Busy);
        r.events.hits[1].tick += 1;
        assert_eq!(r.stats(&f, HISTORY, 800), Low);
        r.events.hits[1].tick -= 1;
        for row in &mut f {
            row.players[0].hidden = true;
        }
        assert_eq!(r.stats(&f, HISTORY, 800), Low);
        for row in &mut f {
            row.players[0].hidden = false;
            row.players[0].position = [2501., 0., 0.];
        }
        assert_eq!(r.stats(&f, HISTORY, 800), Low);
    }
}
