use super::animation::{AbilityPlayback, AnimationPlayback};
use super::links::EffectLink;
use super::particles::{NativeParticleInstance, ParticleCue};
use super::pickups::{UrnItem, UrnReturnAltar, WorldPickup};
use super::projectiles::Projectile;
use super::rift::RiftState;
use super::world_effects::WorldEffect;
use super::{Effect, EffectKind, Frame, Objective, Player};
use crate::{SLOT_COUNT, TICKS_PER_SECOND, spatial::world};
use std::collections::VecDeque;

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
    pub(super) projectiles: Vec<Projectile>,
    pub(super) links: Vec<EffectLink>,
    pub(crate) particles: Vec<ParticleCue>,
    pub(crate) native_particles: Vec<NativeParticleInstance>,
    pub(crate) world_effects: Vec<WorldEffect>,
    pub(crate) pickups: Vec<WorldPickup>,
    pub(crate) urns: Vec<UrnItem>,
    pub(crate) urn_return: Option<UrnReturnAltar>,
    pub(crate) rifts: Vec<RiftState>,
    deaths: [Option<Death>; SLOT_COUNT],
    pub(crate) last_melee: [Option<i32>; SLOT_COUNT],
    pub(crate) animation: [AnimationPlayback; SLOT_COUNT],
    pub(crate) ult_glow: [f32; SLOT_COUNT],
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
            projectiles: Vec::new(),
            links: Vec::new(),
            particles: Vec::new(),
            native_particles: Vec::new(),
            world_effects: Vec::new(),
            pickups: Vec::new(),
            urns: Vec::new(),
            urn_return: None,
            rifts: Vec::new(),
            deaths: std::array::from_fn(|_| None),
            last_melee: [None; SLOT_COUNT],
            animation: std::array::from_fn(|_| AnimationPlayback::default()),
            ult_glow: [0.; SLOT_COUNT],
            pending_effects: VecDeque::new(),
            effects: Vec::new(),
            clock: 0.,
            replay_index: 0,
            last_tick: None,
            source: Source::Demo,
            roster_valid: false,
        }
    }

    pub(crate) fn reset(&mut self, source: Source) {
        self.buffer.clear();
        self.shown.fill(None);
        self.objectives.clear();
        self.projectiles.clear();
        self.links.clear();
        self.particles.clear();
        self.native_particles.clear();
        self.world_effects.clear();
        self.pickups.clear();
        self.urns.clear();
        self.urn_return = None;
        self.rifts.clear();
        self.deaths.fill_with(|| None);
        self.last_melee.fill(None);
        self.animation.fill_with(AnimationPlayback::default);
        self.ult_glow.fill(0.);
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

    pub(crate) fn drain_effects(&mut self) -> impl Iterator<Item = Effect> + '_ {
        self.effects.drain(..)
    }

    pub(crate) fn has_effects(&self) -> bool {
        !self.effects.is_empty()
    }

    pub(crate) fn upcoming_particles(&self) -> impl Iterator<Item = u64> + '_ {
        self.upcoming_frames()
            .flat_map(|frame| frame.particles.iter().map(|cue| cue.resource))
    }

    pub(super) fn upcoming_frames(&self) -> impl Iterator<Item = &Frame> + '_ {
        let replay = match self.source {
            Source::Demo => &self.replay[self.replay_index..],
            Source::Live => &[],
        };
        let buffered = self.buffer.iter().filter(|_| self.source == Source::Live);
        let until = self
            .last_tick
            .or_else(|| replay.first().map(|frame| frame.tick))
            .map(|tick| tick.saturating_add(2 * TICKS_PER_SECOND as i32));
        replay
            .iter()
            .chain(buffered)
            .take_while(move |frame| until.is_none_or(|tick| frame.tick <= tick))
    }

    pub(crate) fn advance(&mut self, delta_seconds: f64, map_ready: bool) {
        for glow in &mut self.ult_glow {
            *glow = (*glow - delta_seconds as f32).max(0.);
        }
        match self.source {
            Source::Demo => {
                let (Some(first), Some(last)) = (self.replay.first(), self.replay.last()) else {
                    return;
                };
                if !map_ready {
                    if self.last_tick.is_none() {
                        let frame = first.clone();
                        self.clock = f64::from(frame.tick);
                        self.latch(&frame);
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
                    self.animation.fill_with(AnimationPlayback::default);
                } else {
                    self.clock += delta_seconds * TICKS_PER_SECOND;
                }
                while let Some(frame) = self
                    .replay
                    .get(self.replay_index)
                    .filter(|f| f64::from(f.tick) <= self.clock)
                {
                    let frame = frame.clone();
                    self.latch(&frame);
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
                        self.latch(&frame);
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

    pub(crate) fn latch(&mut self, frame: &Frame) {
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
                self.animation[index] = AnimationPlayback::default();
            }
            if player.alive() {
                let playback = &mut self.animation[index];
                let previous = current.filter(|old| old.alive());
                for (slot, (ability, action)) in player
                    .animation
                    .abilities
                    .iter()
                    .zip(&mut playback.abilities)
                    .enumerate()
                {
                    *action = ability.and_then(|sample| {
                        AbilityPlayback::update(
                            previous.and_then(|old| old.animation.abilities[slot]),
                            sample,
                            *action,
                            frame.tick,
                            player.flags.on_ground,
                        )
                    });
                }
                if player.animation.reloading {
                    playback.reload_tick.get_or_insert(frame.tick);
                } else {
                    playback.reload_tick = None;
                }
                if !player.flags.on_ground {
                    playback.airborne_tick.get_or_insert(frame.tick);
                    playback.landed_tick = None;
                } else if playback.airborne_tick.take().is_some() {
                    playback.landed_tick = Some(frame.tick);
                }
            }
            if player.alive()
                && player.flags.melee
                && current.is_none_or(|current| !current.alive() || !current.flags.melee)
            {
                self.last_melee[index] = Some(frame.tick);
            }
            if let Some(current) = current {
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
            if let Some(playback) = effect
                .slot
                .and_then(|slot| slot.checked_sub(1))
                .map(usize::from)
                .filter(|&index| next.get(index).is_some_and(|p| p.as_ref().is_some_and(Player::alive)))
                .and_then(|index| self.animation.get_mut(index))
            {
                if effect.kind == EffectKind::Shot {
                    playback.shot_tick = Some(effect.tick);
                }
                if matches!(effect.kind, EffectKind::Ability | EffectKind::Ultimate)
                    && let Some(name) = &effect.ability_name
                {
                    playback.last_cast = Some((effect.tick, name.clone()));
                }
            }
            if effect.kind == EffectKind::Shot {
                self.pending_effects.push_back(effect.clone());
            }
            if effect.kind == EffectKind::Ultimate
                && let Some(glow) = effect
                    .slot
                    .and_then(|slot| slot.checked_sub(1))
                    .and_then(|slot| self.ult_glow.get_mut(usize::from(slot)))
            {
                *glow = 1.6;
            }
        }
        for (pose, player) in self.animation.iter_mut().zip(&next) {
            if player.is_none() {
                *pose = AnimationPlayback::default();
            }
        }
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
        self.objectives.clone_from(&frame.objectives);
        self.projectiles.clone_from(&frame.projectiles);
        self.links.clone_from(&frame.links);
        self.particles.clone_from(&frame.particles);
        self.native_particles.clone_from(&frame.native_particles);
        self.world_effects.clone_from(&frame.world_effects);
        self.pickups.clone_from(&frame.pickups);
        self.urns.clone_from(&frame.urns);
        self.urn_return = frame.urn_return;
        self.rifts.clone_from(&frame.rifts);
        self.last_tick = Some(frame.tick);
    }
    pub(crate) fn corpse(&self, slot: usize) -> Option<(&Player, f32)> {
        let death = self.deaths[slot].as_ref()?;
        let age = self.clock - f64::from(death.tick);
        (0. ..DEATH_VIEW_TICKS)
            .contains(&age)
            .then_some((&death.player, (age / TICKS_PER_SECOND) as f32))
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
}
