use super::links::EffectLink;
use super::particles::ParticleCue;
use super::world_effects::WorldEffect;
use super::{Effect, EffectKind, Frame, Objective, Player};
use crate::{SLOT_COUNT, TICKS_PER_SECOND, spatial::world};
use std::{collections::VecDeque, sync::Arc};

const DEATH_VIEW_TICKS: f64 = 5. * TICKS_PER_SECOND;

struct Death {
    tick: i32,
    player: Player,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Demo,
    Live,
}

pub(crate) struct Timeline {
    replay: Vec<Frame>,
    buffer: VecDeque<Frame>,
    pub(crate) shown: [Option<Player>; SLOT_COUNT],
    pub(crate) objectives: Vec<Objective>,
    pub(super) links: Vec<EffectLink>,
    pub(crate) particles: Vec<ParticleCue>,
    pub(super) world_effects: Vec<WorldEffect>,
    pub(crate) threats: [f32; SLOT_COUNT],
    action_scores: [f32; SLOT_COUNT],
    pub(crate) ult_glow: [f32; SLOT_COUNT],
    deaths: [Option<Death>; SLOT_COUNT],
    pub(crate) last_melee: [Option<i32>; SLOT_COUNT],
    last_shot: [Option<i32>; SLOT_COUNT],
    last_ability: [Option<(i32, Arc<str>)>; SLOT_COUNT],
    pub(crate) recommended: Option<usize>,
    pending_effects: VecDeque<Effect>,
    effects: Vec<Effect>,
    pub(crate) clock: f64,
    replay_index: usize,
    pub(crate) last_tick: Option<i32>,
    pub(crate) source: Source,
    pub(crate) roster_valid: bool,
}

impl Timeline {
    pub(crate) fn new(replay: Vec<Frame>) -> Self {
        Self {
            replay,
            buffer: VecDeque::new(),
            shown: std::array::from_fn(|_| None),
            objectives: Vec::new(),
            links: Vec::new(),
            particles: Vec::new(),
            world_effects: Vec::new(),
            threats: [0.; SLOT_COUNT],
            action_scores: [0.; SLOT_COUNT],
            ult_glow: [0.; SLOT_COUNT],
            deaths: std::array::from_fn(|_| None),
            last_melee: [None; SLOT_COUNT],
            last_shot: [None; SLOT_COUNT],
            last_ability: std::array::from_fn(|_| None),
            recommended: None,
            pending_effects: VecDeque::new(),
            effects: Vec::new(),
            clock: 0.,
            replay_index: 0,
            last_tick: None,
            source: Source::Demo,
            roster_valid: false,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.replay.is_empty()
    }

    pub(crate) fn reset(&mut self, source: Source) {
        self.buffer.clear();
        self.shown.fill(None);
        self.objectives.clear();
        self.links.clear();
        self.particles.clear();
        self.world_effects.clear();
        self.threats.fill(0.);
        self.action_scores.fill(0.);
        self.ult_glow.fill(0.);
        self.deaths.fill_with(|| None);
        self.last_melee.fill(None);
        self.last_shot.fill(None);
        self.last_ability.fill(None);
        self.recommended = None;
        self.pending_effects.clear();
        self.effects.clear();
        self.clock = 0.;
        self.replay_index = 0;
        self.last_tick = None;
        self.roster_valid = false;
        self.source = source;
    }

    pub(crate) fn push_live(&mut self, frame: Frame) {
        let oldest = frame.tick - 20 * TICKS_PER_SECOND as i32;
        while self.buffer.front().is_some_and(|old| old.tick < oldest) {
            self.buffer.pop_front();
        }
        self.buffer.push_back(frame);
    }

    pub(crate) fn clear_live(&mut self) {
        self.buffer.clear();
        self.pending_effects.clear();
        self.links.clear();
        self.particles.clear();
        self.world_effects.clear();
    }

    pub(crate) fn drain_effects(&mut self) -> impl Iterator<Item = Effect> + '_ {
        self.effects.drain(..)
    }

    pub(crate) fn has_effects(&self) -> bool {
        !self.effects.is_empty()
    }

    pub(crate) fn decay_alerts(&mut self, dt: f32) {
        for threat in &mut self.threats {
            *threat = (*threat - dt).max(0.);
        }
        for score in &mut self.action_scores {
            *score = (*score * (-0.65 * dt).exp()).max(0.);
        }
        for glow in &mut self.ult_glow {
            *glow = (*glow - dt).max(0.);
        }
    }

    pub(crate) fn advance(
        &mut self,
        delta_seconds: f64,
        map_ready: bool,
        damage_threshold: i32,
        mut on_frame: impl FnMut(&Self),
    ) {
        match self.source {
            Source::Demo => {
                let (Some(first), Some(last)) = (self.replay.first(), self.replay.last()) else {
                    return;
                };
                if !map_ready {
                    if self.last_tick.is_none() {
                        let frame = first.clone();
                        self.clock = f64::from(frame.tick);
                        self.latch(&frame, damage_threshold);
                        on_frame(self);
                        self.replay_index = 1;
                    }
                    return;
                }
                if self.clock < f64::from(first.tick) || self.clock > f64::from(last.tick) {
                    self.clock = f64::from(first.tick);
                    self.replay_index = 0;
                    self.pending_effects.clear();
                    self.shown.fill(None);
                    self.deaths.fill_with(|| None);
                    self.last_melee.fill(None);
                    self.last_shot.fill(None);
                    self.last_ability.fill(None);
                } else {
                    self.clock += delta_seconds * TICKS_PER_SECOND;
                }
                while let Some(frame) = self
                    .replay
                    .get(self.replay_index)
                    .filter(|f| f64::from(f.tick) <= self.clock)
                {
                    let frame = frame.clone();
                    self.latch(&frame, damage_threshold);
                    on_frame(self);
                    self.replay_index += 1;
                }
            }
            Source::Live => {
                let (Some(first), Some(last)) = (self.buffer.front(), self.buffer.back()) else {
                    return;
                };
                let first_tick = f64::from(first.tick);
                let last_tick = f64::from(last.tick);
                // SourceTV HTTP fragments arrive every 3 seconds; keep a 3.5s jitter buffer with gentle rate control.
                let target_lag = 3.5 * TICKS_PER_SECOND;
                if self.clock == 0. || self.clock < first_tick - 5. * TICKS_PER_SECOND {
                    self.clock = (last_tick - target_lag).max(first_tick);
                }
                if last_tick - self.clock > 6.8 * TICKS_PER_SECOND {
                    let recover_at = last_tick - target_lag;
                    while self
                        .buffer
                        .front()
                        .is_some_and(|frame| f64::from(frame.tick) < recover_at)
                    {
                        self.buffer.pop_front();
                    }
                    self.clock = recover_at;
                }
                let lag = last_tick - self.clock;
                let rate = if lag > target_lag + 40. {
                    1.05
                } else if lag < target_lag - 48. && lag > 0. {
                    0.95
                } else {
                    1.0
                };
                // Allow up to 7.5 ticks (~117ms) of smooth damped extrapolation if a 3s HTTP fragment arrives late.
                self.clock =
                    (self.clock + delta_seconds * TICKS_PER_SECOND * rate).min(last_tick + 7.5);
                while self
                    .buffer
                    .front()
                    .is_some_and(|f| f64::from(f.tick) <= self.clock)
                {
                    if let Some(frame) = self.buffer.pop_front() {
                        self.latch(&frame, damage_threshold);
                        on_frame(self);
                    }
                }
            }
        }
        let clock_tick = self.clock.ceil() as i32;
        while self
            .pending_effects
            .front()
            .is_some_and(|effect| effect.tick <= clock_tick)
        {
            if let Some(effect) = self.pending_effects.pop_front() {
                self.effects.push(effect);
            }
        }
    }

    pub(crate) fn latch(&mut self, frame: &Frame, damage_threshold: i32) {
        let mut next = std::array::from_fn(|_| None);
        for player in &frame.players {
            let Some(index) = player
                .slot
                .checked_sub(1)
                .map(usize::from)
                .filter(|i| *i < SLOT_COUNT)
            else {
                continue;
            };
            if player.alive()
                || self.deaths[index]
                    .as_ref()
                    .is_some_and(|death| !death.player.same_player(player))
            {
                self.deaths[index] = None;
            }
            let current = self.shown[index]
                .as_ref()
                .filter(|current| current.same_player(player));
            if !player.alive() || current.is_none_or(|current| !current.alive()) {
                self.last_melee[index] = None;
            }
            if player.alive()
                && player.flags.melee
                && current.is_none_or(|current| !current.alive() || !current.flags.melee)
            {
                self.last_melee[index] = Some(frame.tick);
            }
            if let Some(current) = current {
                let drop = current.hp - player.hp;
                if drop >= damage_threshold {
                    self.threats[index] = 1.6;
                    self.action_scores[index] += 2.2;
                } else if drop > 5 {
                    self.action_scores[index] += (drop as f32 / 120.0).min(1.0);
                }
                if !player.alive() && current.alive() {
                    let mut corpse = current.clone();
                    // A dead pawn can jump to an observer target on the same tick.
                    if world(current.position).distance_squared(world(player.position)) < 4. {
                        corpse.position = player.position;
                    }
                    corpse.flags.alive = false;
                    self.deaths[index] = Some(Death {
                        tick: frame.tick,
                        player: corpse,
                    });
                }
            }
            next[index] = Some(player.clone());
        }
        for effect in &frame.effects {
            if let Some(target_slot) = effect
                .target_slot
                .and_then(|s| s.checked_sub(1))
                .map(usize::from)
                .filter(|&i| i < SLOT_COUNT)
            {
                match effect.kind {
                    EffectKind::Hit => {
                        let score = (effect.amount as f32 / 140.0).clamp(0.1, 1.5);
                        self.action_scores[target_slot] += score;
                        if effect.amount >= 30 {
                            self.threats[target_slot] = self.threats[target_slot].max(0.85);
                        }
                    }
                    EffectKind::Kill => {
                        self.action_scores[target_slot] += 1.5;
                        if let Some(killer) = effect
                            .slot
                            .and_then(|s| s.checked_sub(1))
                            .map(usize::from)
                            .filter(|&i| i < SLOT_COUNT)
                        {
                            self.action_scores[killer] += 2.5;
                            self.threats[killer] = self.threats[killer].max(1.2);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(src_slot) = effect
                .slot
                .and_then(|s| s.checked_sub(1))
                .map(usize::from)
                .filter(|&i| i < SLOT_COUNT)
            {
                if let Some(name) = &effect.ability_name {
                    self.last_ability[src_slot] = Some((effect.tick, name.clone()));
                }
                match effect.kind {
                    EffectKind::Shot => self.last_shot[src_slot] = Some(effect.tick),
                    EffectKind::Ultimate => {
                        self.ult_glow[src_slot] = 1.6;
                        self.action_scores[src_slot] += 3.0;
                        self.threats[src_slot] = self.threats[src_slot].max(1.6);
                    }
                    EffectKind::Ability | EffectKind::Melee => {
                        self.action_scores[src_slot] += 0.45;
                    }
                    EffectKind::Hit => {
                        self.action_scores[src_slot] +=
                            (effect.amount as f32 / 180.0).clamp(0.05, 1.0);
                    }
                    _ => {}
                }
            }
            if effect.kind == EffectKind::Shot {
                self.pending_effects.push_back(effect.clone());
            }
        }
        for (index, player) in next.iter().enumerate() {
            let Some(player) = player.as_ref().filter(|p| p.hp > 0 && p.flags.alive) else {
                continue;
            };
            let pos = world(player.position);
            let vel = world(player.velocity);
            let mut nearby_enemies = 0.0_f32;
            let mut predictive_closing = false;
            for other in next
                .iter()
                .flatten()
                .filter(|o| o.team != player.team && o.hp > 0 && o.flags.alive)
            {
                let opos = world(other.position);
                let delta = opos - pos;
                let dist_sq = delta.length_squared();
                if dist_sq < 12.0 * 12.0 {
                    let dist = dist_sq.sqrt();
                    nearby_enemies += (1.0 - dist / 14.0).max(0.25);
                    if dist < 5.5 {
                        self.threats[index] = self.threats[index].max(0.45);
                    }
                }
                if dist_sq < 16.0 * 16.0 && dist_sq > 1.0 {
                    let rel_vel = vel - world(other.velocity);
                    if rel_vel.dot(delta.normalize()) > 2.0 {
                        predictive_closing = true;
                    }
                }
            }
            if nearby_enemies > 0.0 {
                let hp_frac = player.hp as f32 / player.max_hp.max(1) as f32;
                let clutch = if hp_frac < 0.35 { 1.35 } else { 0.0 };
                let ult_bonus = if player.flags.ult_active { 1.4 } else { 0.0 };
                self.action_scores[index] +=
                    (nearby_enemies * 0.14 + clutch * 0.06 + ult_bonus * 0.08).min(0.6);
                if predictive_closing || nearby_enemies >= 1.2 {
                    self.threats[index] = self.threats[index].max(0.35);
                }
            }
        }
        self.recommended = next
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                p.as_ref()
                    .filter(|p| p.hp > 0 && p.flags.alive)
                    .map(|_| (i, self.action_scores[i]))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, score)| *score > 0.4)
            .map(|(i, _)| i);

        self.roster_valid = frame.players.len() == SLOT_COUNT
            && next.iter().enumerate().all(|(index, player)| {
                player.as_ref().is_some_and(|player| {
                    player.hero != 0
                        && !player.name.is_empty()
                        && player.team == if index < 6 { 2 } else { 3 }
                        && player.position.iter().all(|axis| axis.is_finite())
                })
            });
        self.shown = next;
        self.objectives = frame.objectives.clone();
        self.links.clone_from(&frame.links);
        self.particles.clone_from(&frame.particles);
        self.world_effects.clone_from(&frame.world_effects);
        self.last_tick = Some(frame.tick);
    }
    pub(crate) fn corpse(&self, slot: usize) -> Option<(&Player, f32)> {
        let death = self.deaths[slot].as_ref()?;
        let age = self.clock - f64::from(death.tick);
        (0. ..DEATH_VIEW_TICKS)
            .contains(&age)
            .then_some((&death.player, (age / TICKS_PER_SECOND) as f32))
    }

    pub(crate) fn shooting(&self, slot: usize) -> bool {
        self.last_shot[slot].is_some_and(|tick| self.clock - f64::from(tick) < 15.)
    }

    pub(crate) fn next_frame(&self) -> Option<&Frame> {
        match self.source {
            Source::Demo => self.replay.get(self.replay_index),
            Source::Live => self.buffer.front(),
        }
    }

    pub(crate) fn blend(&self) -> f32 {
        let Some(last) = self.last_tick else {
            return 0.;
        };
        let Some(next) = self.next_frame().filter(|item| item.tick > last) else {
            return 0.;
        };
        ((self.clock - f64::from(last)) / f64::from(next.tick - last)).clamp(0., 1.) as f32
    }

    pub(crate) fn extrapolate_secs(&self) -> f32 {
        if self.next_frame().is_some() {
            return 0.;
        }
        let Some(last) = self.last_tick else {
            return 0.;
        };
        ((self.clock - f64::from(last)).clamp(0., 7.5) / TICKS_PER_SECOND) as f32
    }
    pub(crate) fn ability_name(&self, slot: usize) -> Option<&str> {
        let (tick, name) = self.last_ability[slot].as_ref()?;
        (self.clock - f64::from(*tick) < 1.5 * TICKS_PER_SECOND).then_some(name.as_ref())
    }
}
