//! A quiet, past-tense observation for the selected camera. This never
//! enters the policy score, forecasts an outcome, or requests a camera cut.
use super::{Scene, window::Recording};
use crate::{SLOT_COUNT as N, match_state::Frame, spatial::world};

const STEP: usize = 16;
const HISTORY: usize = STEP * 8;
const CONTACT_PRIORITY: i32 = 5 * 64;
const DISPLAY: i32 = 2 * 64;
const REPEAT: i32 = 8 * 64;

#[derive(Default)]
pub(super) struct Tracker {
    last: Option<(i32, usize, u16)>,
    last_contact: Option<i32>,
    shown: Option<(usize, i32)>,
    issued: [[Option<i32>; N]; N],
}

struct Snapshot {
    tick: i32,
    pov: usize,
    contact: Option<i32>,
    distances: [f32; N],
    candidates: u16,
    keep: u16,
}

fn position(frame: &Frame, slot: usize) -> Option<bevy::prelude::Vec3> {
    let actor = frame
        .players
        .iter()
        .find(|p| usize::from(p.slot) == slot + 1)?;
    let v = world(actor.position);
    v.is_finite().then_some(v)
}

impl Snapshot {
    /// The caller has already checked roster, clock continuity and geometry
    /// through the displayed sample. Nothing past that sample is requested.
    fn read(data: &Recording, frames: &[Frame], index: usize, scene: Scene) -> Option<Self> {
        let start = index.checked_sub(HISTORY)?;
        let pov = scene.slot;
        let old = frames.get(start)?;
        let frame = frames.get(index)?;
        let rows = data.samples.get(start / STEP..=index / STEP)?;
        let now = rows.last()?.as_ref()?;
        if pov >= N || !now.active[pov] || rows.len() != 9 || frame.tick != now.tick {
            return None;
        }
        let start_position = position(old, pov)?;
        let current_position = position(frame, pov)?;
        let first = data.events.hits.partition_point(|h| h.tick <= old.tick);
        let last = data.events.hits.partition_point(|h| h.tick <= now.tick);
        let hits = data.events.hits.get(first..last)?;
        let mut result = Self {
            tick: now.tick,
            pov,
            contact: (scene.participants != 0).then_some(scene.last_seen_tick),
            distances: [f32::INFINITY; N],
            candidates: 0,
            keep: 0,
        };
        for other in 0..N {
            if (other < N / 2) == (pov < N / 2)
                || !now.active[other]
                || hits.iter().any(|h| {
                    (h.attacker == pov && h.victim == other)
                        || (h.victim == pov && h.attacker == other)
                })
            {
                continue;
            }
            let distance = current_position.distance(position(frame, other)?);
            if distance > 23. {
                continue;
            }
            result.keep |= 1 << other;
            if distance > 20.
                || !now.framed[pov][other]
                || rows
                    .iter()
                    .any(|sample| sample.is_none_or(|s| !s.active[pov] || !s.active[other]))
            {
                continue;
            }
            if start_position.distance(position(old, other)?) - distance >= 6. {
                result.candidates |= 1 << other;
                result.distances[other] = distance;
            }
        }
        Some(result)
    }
}

impl Tracker {
    pub fn clear(&mut self) {
        self.shown = None;
        self.last_contact = None;
        self.last = None;
    }

    pub fn available(&mut self, view: [bool; N]) {
        if self.last.is_some_and(|(_, p, _)| !view[p]) || self.shown.is_some_and(|(p, _)| !view[p])
        {
            self.clear();
        }
    }

    pub fn current(&self) -> Option<usize> {
        self.shown.map(|(p, _)| p)
    }

    pub fn observe(
        &mut self,
        data: &Recording,
        frames: &[Frame],
        index: usize,
        scene: Option<Scene>,
    ) {
        if let Some(snapshot) = scene.and_then(|s| Snapshot::read(data, frames, index, s)) {
            self.step(snapshot);
        } else {
            self.clear();
        }
    }

    fn step(&mut self, input: Snapshot) {
        let Snapshot {
            tick,
            pov,
            contact,
            distances,
            candidates,
            keep,
        } = input;
        if self
            .last
            .is_none_or(|(t, p, _)| p != pov || t.checked_add(STEP as i32) != Some(tick))
        {
            self.clear();
        }
        if let Some(at) = contact {
            self.last_contact = Some(at);
        }
        if self
            .last_contact
            .is_some_and(|t| tick.saturating_sub(t) < CONTACT_PRIORITY)
        {
            self.shown = None;
            self.last = Some((tick, pov, 0));
            return;
        }
        let common = self.last.map_or(0, |(_, _, mask)| mask & candidates);
        self.last = Some((tick, pov, candidates));
        if self
            .shown
            .is_some_and(|(p, s)| tick.saturating_sub(s) < DISPLAY && keep & (1 << p) != 0)
        {
            return;
        }
        self.shown = None;
        let chosen = (0..N)
            .filter(|&p| {
                common & (1 << p) != 0
                    && self.issued[pov][p].is_none_or(|s| tick.saturating_sub(s) >= REPEAT)
            })
            .min_by(|&a, &b| {
                distances[a]
                    .total_cmp(&distances[b])
                    .then_with(|| a.cmp(&b))
            });
        if let Some(p) = chosen {
            self.shown = Some((p, tick));
            self.issued[pov][p] = Some(tick);
            self.issued[p][pov] = Some(tick);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(t: i32, mask: u16) -> Snapshot {
        Snapshot {
            tick: t,
            pov: 0,
            contact: None,
            distances: [15.; N],
            candidates: mask,
            keep: mask,
        }
    }
    #[test]
    fn only_the_intersection_counts_and_turning_away_does_not_change_the_past() {
        let mut s = Tracker::default();
        s.step(at(129, 1 << 7));
        assert_eq!(s.current(), None);
        s.step(at(145, 1 << 6 | 1 << 7));
        assert_eq!(s.current(), Some(7));
        for n in 1..8 {
            let mut off = at(145 + n * 16, 0);
            off.keep = 1 << 7;
            s.step(off);
            assert_eq!(s.current(), Some(7));
        }
        for n in 8..32 {
            s.step(at(145 + n * 16, 1 << 7));
            assert_eq!(s.current(), None);
        }
        s.step(at(145 + 32 * 16, 1 << 7));
        assert_eq!(s.current(), Some(7));
        let mut view = [true; N];
        view[7] = false;
        s.available(view);
        assert_eq!(s.current(), None);
    }

    #[test]
    fn direct_contact_has_priority_and_a_new_approach_needs_two_fresh_observations() {
        let mut s = Tracker::default();
        s.step(at(129, 1 << 8 | 1 << 9));
        s.step(at(145, 1 << 8 | 1 << 9));
        assert_eq!(s.current(), Some(8));
        let mut hit = at(161, 1 << 9);
        hit.contact = Some(161);
        s.step(hit);
        assert_eq!(s.current(), None);
        for n in 1..=20 {
            s.step(at(161 + n * 16, 1 << 9));
            assert_eq!(s.current(), None);
        }
        s.step(at(161 + 21 * 16, 1 << 9));
        assert_eq!(s.current(), Some(9));
        s.step(at(161 + 23 * 16, 1 << 9));
        assert_eq!(s.current(), None);
    }

    #[test]
    fn distance_uses_world_metres_and_never_uses_a_later_hit_or_position() {
        use crate::{
            dlns::{
                planner::{Hit, Sample},
                window::lineup,
            },
            ingest::sparse_demo_frame,
        };
        let seed = sparse_demo_frame(1);
        let mut frames = vec![seed.clone(); 161];
        for (i, f) in frames.iter_mut().enumerate() {
            f.tick = i as i32 + 1;
            f.players = (1u8..=12)
                .map(|id| {
                    let mut p = seed.players[0].clone();
                    p.slot = id;
                    p.controller_index = id.into();
                    p.hero = id.into();
                    p.team = if id <= 6 { 2 } else { 3 };
                    p.position = if id == 7 {
                        [if i < 128 { 2600. } else { 2000. }, 0., 0.]
                    } else {
                        [0.; 3]
                    };
                    p
                })
                .collect();
        }
        let mut r = Recording {
            events: Default::default(),
            tail_clock: Vec::new(),
            lineups: frames.iter().step_by(16).map(lineup).collect(),
            samples: frames
                .iter()
                .step_by(16)
                .map(|f| {
                    let mut row = Sample {
                        tick: f.tick,
                        active: [true; 12],
                        ..Default::default()
                    };
                    row.framed[0][6] = true;
                    Some(row)
                })
                .collect(),
        };
        let mut tr = Tracker::default();
        r.events.hits.push(Hit {
            tick: 146,
            attacker: 0,
            victim: 6,
            damage: 12,
            max_hp: 100,
        });
        for i in [128, 144] {
            tr.observe(&r, &frames, i, Some(Scene::default()));
        }
        assert_eq!(tr.current(), Some(6));
        tr.observe(&r, &frames, 160, Some(Scene::default()));
        assert_eq!(tr.current(), None);
        r.events.hits[0].tick = 145;
        assert_eq!(
            Snapshot::read(&r, &frames, 144, Scene::default())
                .unwrap()
                .candidates,
            0
        );
        r.events.hits[0].tick = 17;
        assert_eq!(
            Snapshot::read(&r, &frames, 144, Scene::default())
                .unwrap()
                .candidates,
            1 << 6
        );
        r.samples[3].as_mut().unwrap().active[6] = false;
        assert_eq!(
            Snapshot::read(&r, &frames, 144, Scene::default())
                .unwrap()
                .candidates,
            0
        );
    }
}
