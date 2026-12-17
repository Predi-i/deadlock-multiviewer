//! Strictly present-time secondary context. Not a take request.
//!
//! No kills, clocks from the future, external camera commands or objective
//! flags (those may already include two seconds of future dilation). Supply
//! exactly nine complete samples ending at the displayed tick, and direct,
//! identity-checked cross-team hits from the previous second.

use super::planner::{Hit, Sample};

const N: usize = 12;
const STEP: i32 = 16;
const WINDOW: i32 = 64;
const SETTLE: u8 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Scene {
    pub slot: usize,
    /// Currently visible players, including the POV owner.
    pub visible: u16,
    /// Participants in directly supported, still-visible contacts only.
    pub participants: u16,
    /// Time of the newest matching direct hit. For a quiet current POV
    /// only, this is the current view confirmation and participants=0.
    pub last_seen_tick: i32,
    /// Start of a continuous confirmed scene, not camera selection time.
    pub since_tick: i32,
    pub id: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Context {
    pub current: Option<Scene>,
    pub alternatives: [Option<Scene>; 2],
}

#[derive(Clone, Copy, Debug)]
struct Track {
    scene: Scene,
    held: u8,
}

#[derive(Default)]
pub(crate) struct DeskContext {
    previous: [Option<Track>; 2],
    last: Option<i32>,
    current: Option<Scene>,
    next_id: u64,
}

struct Evidence {
    shots: [Scene; N],
    score: [u32; N],
}

impl Evidence {
    fn new(samples: &[Sample], hits: &[Hit]) -> Option<Self> {
        if samples.len() != 9
            || samples
                .windows(2)
                .any(|s| s[0].tick.checked_add(STEP) != Some(s[1].tick))
        {
            return None;
        }
        let now = &samples[8];
        let mut shots = std::array::from_fn(|slot| {
            let visible = now.framed[slot]
                .iter()
                .enumerate()
                .fold(0_u16, |mask, (p, &on)| mask | (u16::from(on) << p));
            Scene {
                slot,
                visible,
                since_tick: now.tick,
                last_seen_tick: now.tick,
                ..Scene::default()
            }
        });
        let mut score = [0_u32; N];
        for h in hits {
            let age = i64::from(now.tick) - i64::from(h.tick);
            if !(0..=i64::from(WINDOW)).contains(&age) {
                continue;
            }
            let (a, b) = (h.attacker, h.victim);
            if a >= N || b >= N || a == b || h.damage <= 0 || h.max_hp <= 0 {
                return None;
            }
            // Sample at or immediately before the hit; never a future frame.
            let i = (h.tick - samples[0].tick) / STEP;
            let at = &samples[i as usize];
            let weight = (10_000 * i64::from(h.damage) / i64::from(h.max_hp)).clamp(1, 1000) as u32;
            for (cam, s) in shots.iter_mut().enumerate() {
                if now.active[cam]
                    && at.active[cam]
                    && at.framed[cam][a]
                    && at.framed[cam][b]
                    && now.framed[cam][a]
                    && now.framed[cam][b]
                {
                    if s.participants == 0 || s.last_seen_tick < h.tick {
                        s.last_seen_tick = h.tick;
                    }
                    s.participants |= (1 << a) | (1 << b);
                    score[cam] = score[cam].saturating_add(weight);
                }
            }
        }
        for (c, s) in shots.iter().enumerate() {
            score[c] = score[c].saturating_add(100 * s.participants.count_ones());
        }
        Some(Self { shots, score })
    }
}

impl DeskContext {
    pub(crate) fn reset(&mut self) {
        self.previous = [None; 2];
        self.current = None;
        self.last = None;
    }

    fn fresh(&mut self, mut s: Scene) -> Scene {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        s.id = self.next_id;
        s
    }

    fn visible(&self) -> Context {
        Context {
            current: self.current,
            alternatives: self
                .previous
                .map(|x| x.filter(|v| v.held >= SETTLE).map(|a| a.scene)),
        }
    }

    pub(crate) fn update(
        &mut self,
        samples: &[Sample],
        hits: &[Hit],
        current: Option<usize>,
    ) -> Context {
        let Some(now) = samples.last() else {
            self.reset();
            return Context::default();
        };
        let Some(p) = current.filter(|&c| c < N && now.active[c]) else {
            self.reset();
            return Context::default();
        };
        let Some(input) = Evidence::new(samples, hits) else {
            self.reset();
            return Context::default();
        };
        if self.current.is_some_and(|s| s.slot != p) {
            self.reset();
        }
        if let Some(t) = self.last {
            if t == now.tick {
                return self.visible();
            }
            if t.checked_add(STEP) != Some(now.tick) {
                self.reset();
            }
        }
        self.last = Some(now.tick);
        let mut anchor = input.shots[p];
        if let Some(old) = self.current.filter(|s| {
            s.participants & anchor.participants != 0
                || (s.participants == 0 && anchor.participants == 0)
        }) {
            anchor.id = old.id;
            anchor.since_tick = old.since_tick;
        } else {
            anchor = self.fresh(anchor);
        }
        self.current = Some(anchor);
        let mut occupied = anchor.participants;
        let mut updated = [None; 2];
        // Keep the address of a confirmed source, then any pending source.
        // Never displace a settled scene with an unconfirmed candidate.
        for established in [true, false] {
            for (address, previous) in self.previous.iter().copied().enumerate() {
                let Some(old) = previous.filter(|t| (t.held >= SETTLE) == established) else {
                    continue;
                };
                let mut s = input.shots[old.scene.slot];
                if s.slot == p
                    || s.participants & occupied != 0
                    || s.participants & old.scene.participants == 0
                {
                    continue;
                }
                occupied |= s.participants;
                s.id = old.scene.id;
                s.since_tick = old.scene.since_tick;
                updated[address] = Some(Track {
                    scene: s,
                    held: old.held.saturating_add(1),
                });
            }
        }
        for position in &mut updated {
            if position.is_some() {
                continue;
            }
            let mut best = None::<usize>;
            for (slot, s) in input.shots.iter().enumerate() {
                if slot != p
                    && s.participants != 0
                    && s.participants & occupied == 0
                    && best.is_none_or(|k| input.score[slot] > input.score[k])
                {
                    best = Some(slot);
                }
            }
            if let Some(slot) = best {
                let s = self.fresh(input.shots[slot]);
                occupied |= s.participants;
                *position = Some(Track { scene: s, held: 1 });
            }
        }
        self.previous = updated;
        self.visible()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(t: i32) -> [Sample; 9] {
        std::array::from_fn(|i| {
            let mut s = Sample {
                tick: t + (i as i32 - 8) * 16,
                active: [true; N],
                ..Sample::default()
            };
            for (p, row) in s.framed.iter_mut().enumerate() {
                row[p] = true;
            }
            for (cam, a, b) in [(0, 0, 6), (2, 0, 6), (3, 1, 7), (4, 1, 7), (5, 5, 11)] {
                s.framed[cam][a] = true;
                s.framed[cam][b] = true;
            }
            s
        })
    }

    fn pulses(t: i32) -> [Hit; 3] {
        [(0, 6, 40), (1, 7, 30), (5, 11, 20)].map(|(attacker, victim, damage)| Hit {
            tick: t,
            attacker,
            victim,
            damage,
            max_hp: 1000,
        })
    }

    #[test]
    fn same_scene_never_appears_in_an_alternate_and_same_tick_does_not_confirm() {
        let mut desk = DeskContext::default();
        for t in [321, 321, 321, 337] {
            let ctx = desk.update(&strip(t), &pulses(t), Some(0));
            assert_eq!(ctx.current.unwrap().participants, 65);
            assert_eq!(ctx.alternatives, [None; 2]);
        }
        let ctx = desk.update(&strip(353), &pulses(353), Some(0));
        assert_eq!(ctx.alternatives.map(|s| s.unwrap().slot), [3, 5]);
        let a = ctx.alternatives[0].unwrap();
        assert_eq!(a.since_tick, 321);
        assert_eq!(a.last_seen_tick, 353);
        let mut h = pulses(369);
        h[2].damage = 1000;
        let next = desk.update(&strip(369), &h, Some(0));
        assert_eq!(next.alternatives[0].unwrap().id, a.id);
        assert_eq!(next.alternatives[1].unwrap().slot, 5);
    }

    #[test]
    fn past_geometry_is_required_and_no_future_or_expired_hit_is_consulted() {
        let mut desk = DeskContext::default();
        for t in [321, 337, 353] {
            let mut x = strip(t);
            x[8].objective = [true; N];
            x[7].framed[3][7] = false;
            x[7].framed[4][7] = false;
            let mut h = pulses(t - 1);
            h[0].tick = t + 1;
            h[2].tick = t - 65;
            let ctx = desk.update(&x, &h, Some(0));
            assert_eq!(ctx.current.unwrap().participants, 0);
            assert_eq!(ctx.alternatives, [None; 2]);
        }
    }

    #[test]
    fn no_stale_targets_after_manual_change_clock_loss_or_disappearance() {
        let mut desk = DeskContext::default();
        for t in [321, 337, 353] {
            desk.update(&strip(t), &pulses(t), Some(0));
        }
        let mut x = strip(369);
        x[8].framed[3][7] = false;
        let ctx = desk.update(&x, &pulses(369), Some(0));
        assert!(ctx.alternatives[0].is_none());
        assert_eq!(ctx.alternatives[1].unwrap().slot, 5);
        let changed = desk.update(&strip(385), &pulses(385), Some(3));
        assert_eq!(changed.alternatives, [None; 2]);
        assert_eq!(changed.current.unwrap().slot, 3);
        assert_eq!(desk.update(&strip(401), &[], None), Context::default());
        let mut broken = strip(417);
        broken[5].tick += 1;
        assert_eq!(desk.update(&broken, &[], Some(0)), Context::default());
        assert_eq!(desk.update(&strip(433), &[], Some(N)), Context::default());
    }

    #[test]
    fn source_age_is_bounded_even_while_the_same_geometry_remains() {
        let mut desk = DeskContext::default();
        let hits = pulses(321);
        for t in [321, 337, 353, 369, 385] {
            desk.update(&strip(t), &hits, Some(0));
        }
        assert_eq!(desk.visible().alternatives[0].unwrap().last_seen_tick, 321);
        let ctx = desk.update(&strip(401), &hits, Some(0));
        assert_eq!(ctx.alternatives, [None; 2]);
        assert_eq!(ctx.current.unwrap().participants, 0);
    }
}
