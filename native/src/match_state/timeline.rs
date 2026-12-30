use super::animation::{AbilityPlayback, AnimationPlayback};
use super::links::EffectLink;
use super::particles::NativeParticleInstance;
use super::pickups::{UrnItem, UrnReturnAltar, WorldPickup};
use super::projectiles::Projectile;
use super::rift::RiftState;
use super::world_effects::WorldEffect;
use super::world_props::WorldProp;
use super::{Effect, EffectKind, Frame, Objective, Player};
use crate::{SLOT_COUNT, TICKS_PER_SECOND, spatial::world};
use std::{collections::VecDeque, sync::atomic::{AtomicU64, Ordering::Relaxed}};

const DEATH_VIEW_TICKS: f64 = 5. * TICKS_PER_SECOND;
pub(crate) const LIVE_HISTORY_SECS: f64 = 45.;
const LIVE_BUFFER_TICKS: i32 = (LIVE_HISTORY_SECS * TICKS_PER_SECOND) as i32;
// Hold the playhead briefly when HUD sync drops out, then fall back to autonomous
// SourceTV pacing instead of freezing all 12 cameras indefinitely.
const MISSING_CLIENT_HOLD_SECS: f64 = 8.0;

#[derive(Clone, Copy)]
struct ClientPhase {
    secs: f64,
    target: f64,
    cap: Option<f64>,
}

struct Death {
    tick: i32,
    player: Player,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Demo,
    Live,
}

/// Identity of a presentation snapshot, never part of Frame, replay or wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParticleStamp {
    pub(crate) epoch: u64,
    pub(crate) latch: u64,
    pub(crate) source: Source,
}

fn next_presentation_epoch() -> u64 {
    static EPOCH: AtomicU64 = AtomicU64::new(0);
    EPOCH.fetch_add(1, Relaxed)
}

pub(crate) struct Timeline {
    particle_epoch: u64,
    particle_latch: u64,
    replay: Vec<Frame>,
    buffer: VecDeque<Frame>,
    live_clock_samples: VecDeque<(f64, i32)>,
    client_phase: Option<ClientPhase>,
    client_target_high_water: Option<f64>,
    missing_client_secs: f64,
    pub(crate) following_client: bool,
    pub(crate) shown: [Option<Player>; SLOT_COUNT],
    pub(crate) objectives: Vec<Objective>,
    pub(super) projectiles: Vec<Projectile>,
    pub(super) world_props: Vec<WorldProp>,
    pub(super) links: Vec<EffectLink>,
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
    combat_events: Vec<Effect>,
    pub(crate) match_time_sample: Option<(i32, f64)>,
    pub(crate) clock: f64,
    replay_index: usize,
    pub(crate) last_tick: Option<i32>,
    pub(crate) source: Source,
    pub(crate) roster_valid: bool,
}

impl Timeline {
    /// Only the explicit full-match benchmark calls these two methods. Keep the
    /// last consumed frame for interpolation and a bounded lookahead for normal
    /// animation/particles. No zeroing, source transition, or faux replay loop.
    pub(crate) fn profile_window_compact(&mut self, every: usize) -> (usize,usize) {
        let n=self.replay_index.saturating_sub(1);
        if n>=every && n>0 {self.replay.drain(..n); self.replay_index-=n;}
        (self.replay.len(), self.replay.len()-self.replay_index)
    }
    pub(crate) fn profile_window_push(&mut self, f: Frame) { self.replay.push(f); }
    pub(crate) fn rehearsal_frames(&self) -> &[Frame] {
        &self.replay
    }

    pub(crate) fn new(replay: Vec<Frame>) -> Self {
        Self {
            particle_epoch: next_presentation_epoch(),
            particle_latch: 0,
            replay,
            buffer: VecDeque::new(),
            live_clock_samples: VecDeque::new(),
            client_phase: None,
            client_target_high_water: None,
            missing_client_secs: 0.0,
            following_client: false,
            shown: std::array::from_fn(|_| None),
            objectives: Vec::new(),
            projectiles: Vec::new(),
            world_props: Vec::new(),
            links: Vec::new(),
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
            combat_events: Vec::new(),
            match_time_sample: None,
            clock: 0.,
            replay_index: 0,
            last_tick: None,
            source: Source::Demo,
            roster_valid: false,
        }
    }

    pub(crate) fn reset(&mut self, source: Source) {
        self.buffer.clear();
        self.live_clock_samples.clear();
        self.following_client = false;
        self.missing_client_secs = 0.0;
        self.reset_presentation();
        self.replay_index = 0;
        self.source = source;
    }

    pub(crate) fn particle_stamp(&self) -> ParticleStamp {
        ParticleStamp {
            epoch: self.particle_epoch,
            latch: self.particle_latch,
            source: self.source,
        }
    }

    fn reset_presentation(&mut self) {
        if self.particle_latch != 0 {
            self.particle_epoch = next_presentation_epoch();
            self.particle_latch = 0;
        }
        self.client_phase = None;
        self.client_target_high_water = None;
        self.shown.fill(None);
        self.objectives.clear();
        self.projectiles.clear();
        self.world_props.clear();
        self.links.clear();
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
        self.combat_events.clear();
        self.match_time_sample = None;
        self.clock = 0.;
        self.last_tick = None;
        self.roster_valid = false;
    }

    pub(crate) fn push_live(&mut self, frame: Frame) {
        let oldest = frame.tick.saturating_sub(LIVE_BUFFER_TICKS);
        while self.buffer.front().is_some_and(|old| old.tick < oldest) {
            self.buffer.pop_front();
        }
        while self
            .live_clock_samples
            .front()
            .is_some_and(|&(_, tick)| tick < oldest)
        {
            self.live_clock_samples.pop_front();
        }
        if let Some(secs) = frame.match_time_secs.filter(|secs| secs.is_finite())
            && self
                .live_clock_samples
                .back()
                .is_none_or(|&(previous, _)| secs >= previous)
        {
            self.live_clock_samples.push_back((secs, frame.tick));
        }
        self.buffer.push_back(frame);
    }

    pub(crate) fn live_first_tick(&self) -> Option<f64> {
        self.buffer.front().map(|frame| f64::from(frame.tick))
    }

    pub(crate) fn live_head_tick(&self) -> Option<f64> {
        self.buffer.back().map(|frame| f64::from(frame.tick))
    }

    /// Current head only. An earlier valid clock can still support historical
    /// interpolation, but must never be reported as a measurement of a newer frame.
    #[cfg(test)]
    pub(crate) fn exact_live_head_time(&self) -> Option<f64> {
        let frame = self.buffer.back()?;
        let &(secs, tick) = self.live_clock_samples.back()?;
        (frame.tick == tick).then_some(secs)
    }

    pub(crate) fn live_earliest_time(&self) -> Option<f64> {
        self.live_clock_samples.front().map(|&(secs, _)| secs)
    }

    pub(crate) fn live_head_time(&self) -> Option<f64> {
        self.live_clock_samples.back().map(|&(secs, _)| secs)
    }

    pub(crate) fn live_tick_at(&self, client_secs: f64) -> Option<f64> {
        let &(earliest_secs, _) = self.live_clock_samples.front()?;
        if client_secs < earliest_secs {
            return None;
        }
        let at = self
            .live_clock_samples
            .partition_point(|&(secs, _)| secs < client_secs);
        let &(after_secs, after_tick) = self
            .live_clock_samples
            .get(at)
            .or_else(|| self.live_clock_samples.back())?;
        if at == 0 || after_secs <= client_secs {
            return Some(f64::from(after_tick));
        }
        let (before_secs, before_tick) = self.live_clock_samples[at - 1];
        let fraction = (client_secs - before_secs) / (after_secs - before_secs);
        // A paused game may advance stream ticks without advancing match time.
        // Use the last tick before interpolation once the match clock resumes.
        Some(f64::from(before_tick) + fraction * f64::from(after_tick - before_tick))
    }

    // Presentation may hold against the most recent snapshot. A take cue
    // must not use that clamped value as the spectator's actual playhead.
    pub(crate) fn live_cue_tick_at(&self, client_secs: f64) -> Option<f64> {
        if !client_secs.is_finite() || client_secs > self.live_head_time()? {
            return None;
        }
        self.live_tick_at(client_secs)
    }

    // The bridge interpolates the last whole HUD second up to its +1 cap.
    // If a poll arrives early, pace only the already-confirmed interval. A late
    // next poll drains that debt during the cap; uninterrupted progress after
    // the cap pays it back over one more HUD second. Never pace the cue clock.
    fn paced_client_tick(&mut self, secs: f64, target: f64, dt: f64) -> f64 {
        // POLL_INTERVAL_SEC in multiviewer_bridge.js, not a playback delay.
        const POLL: f64 = 0.25;
        const MAX_DEBT: f64 = POLL * TICKS_PER_SECOND;

        let prior = self.client_phase.take();
        if !self.live_head_time().is_some_and(|head| secs < head) {
            // Only the current target needs coverage. A clamp cancels pacing.
            return target;
        }
        let sample = ClientPhase {
            secs,
            target,
            cap: None,
        };
        let Some(prev) = prior else {
            self.client_phase = Some(sample);
            return target;
        };
        if target < prev.target
            || (target == prev.target && (prev.cap != Some(secs) || dt <= 0.))
        {
            // A small rewind or a repeated non-cap sample doesn't pay debt.
            self.client_phase = Some(prev);
            return self.clock;
        }
        let elapsed = secs - prev.secs;
        let excess = (elapsed - dt) * TICKS_PER_SECOND;
        if !(dt > 0. && dt < POLL)
            || (target - prev.target - elapsed * TICKS_PER_SECOND).abs() > 1.
            || self.buffer.front().is_some_and(|f| f64::from(f.tick) > self.clock)
        {
            // No cadence evidence, a pause in stream time, or expired history.
            return target;
        }
        let cap = if excess > 1. {
            // Validate each early edge, even if the last one still has debt.
            // Poll rounding can cost a full frame in addition to clock-sample skew.
            let edge = secs.floor();
            let max_elapsed = 2. * dt + POLL + 1. / TICKS_PER_SECOND;
            if (prev.cap.is_none() && self.clock != prev.target)
                || edge != prev.secs.floor() + 1.
                || secs > edge + dt + 1. / TICKS_PER_SECOND
                || secs > prev.secs + max_elapsed
            {
                return target;
            }
            edge + 1.
        } else if let Some(cap) = prev.cap.filter(|&cap| secs < cap + 1.) {
            cap
        } else {
            self.client_phase = Some(sample);
            return target;
        };

        let fresh = secs.max(cap) - prev.secs.max(cap);
        let paced = self.clock + dt * TICKS_PER_SECOND + fresh * MAX_DEBT;
        let next = paced.max(target - MAX_DEBT);
        self.client_phase = Some(ClientPhase {
            cap: (next < target).then_some(cap),
            ..sample
        });
        next.min(target)
    }

    pub(crate) fn newest_live_player(&self, slot: usize) -> Option<&Player> {
        self.buffer
            .back()?
            .players
            .iter()
            .find(|p| usize::from(p.slot) == slot + 1)
    }

    pub(crate) fn drain_effects(&mut self) -> impl Iterator<Item = Effect> + '_ {
        self.effects.drain(..)
    }

    pub(crate) fn drain_combat_events(&mut self) -> impl Iterator<Item = Effect> + '_ {
        self.combat_events.drain(..)
    }

    pub(crate) fn match_time_secs(&self) -> Option<f64> {
        let (sample_tick, sample_secs) = self.match_time_sample?;
        let dt = (self.clock - f64::from(sample_tick)) / TICKS_PER_SECOND;
        Some((sample_secs + dt).max(0.0))
    }

    pub(crate) fn has_effects(&self) -> bool {
        !self.effects.is_empty()
    }

    pub(crate) fn all_replay_particles(&self) -> impl Iterator<Item = u64> + '_ {
        self.replay.iter().flat_map(|frame| {
            frame.native_particles.iter().map(|p| p.resource).chain(
                frame
                    .projectiles
                    .iter()
                    .filter_map(|p| p.appearance.particle.fallback()),
            )
        })
    }

    pub(super) fn upcoming_frames(&self) -> impl Iterator<Item = &Frame> + '_ {
        let replay = match self.source {
            Source::Demo => &self.replay[self.replay_index..],
            Source::Live => &[],
        };
        let buffered = self
            .buffer
            .iter()
            .skip(self.live_next_frame_index())
            .filter(|_| self.source == Source::Live);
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
        self.advance_with_client_clock(delta_seconds, map_ready, None);
    }

    pub(crate) fn advance_with_client_clock(
        &mut self,
        delta_seconds: f64,
        map_ready: bool,
        client_secs: Option<f64>,
    ) {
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
                        self.clock = f64::from(first.tick);
                        self.latch_from_replay(0);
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
                while self
                    .replay
                    .get(self.replay_index)
                    .is_some_and(|f| f64::from(f.tick) <= self.clock)
                {
                    self.latch_from_replay(self.replay_index);
                    self.replay_index += 1;
                }
            }
            Source::Live => {
                let (Some(first), Some(last)) = (self.buffer.front(), self.buffer.back()) else {
                    return;
                };
                let first_tick = f64::from(first.tick);
                let last_tick = f64::from(last.tick);
                let was_replaying = self.last_tick.is_some();
                if let Some(client_secs) = client_secs {
                    self.missing_client_secs = 0.0;
                    if !self.following_client {
                        self.reset_presentation();
                        self.following_client = true;
                    }
                    let Some(target) = self.live_tick_at(client_secs) else {
                        // Joining a match may require waiting for the client to
                        // reach the first frame we received.
                        self.reset_presentation();
                        return;
                    };
                    // Keep the accepted raw rewind boundary even if the HUD
                    // disappears while presentation is still paying phase debt.
                    let high_water = self
                        .clock
                        .max(self.client_target_high_water.unwrap_or(self.clock));
                    let next = if target + 2. * TICKS_PER_SECOND < high_water {
                        self.reset_presentation();
                        target
                    } else {
                        self.client_target_high_water = Some(high_water.max(target));
                        self.paced_client_tick(client_secs, target, delta_seconds)
                    };
                    self.clock = self.clock.max(next);
                } else {
                    if self.following_client {
                        self.client_phase = None;
                        self.missing_client_secs += delta_seconds.max(0.0);
                        if self.missing_client_secs < MISSING_CLIENT_HOLD_SECS {
                            return;
                        }
                        self.following_client = false;
                        self.client_target_high_water = None;
                        self.missing_client_secs = 0.0;
                    }
                    // SourceTV HTTP fragments arrive in bursts before the HUD
                    // connects (or after it disconnects). Keep the 3.5s jitter buffer.
                    let target_lag = 3.5 * TICKS_PER_SECOND;
                    if self.clock < first_tick || last_tick - self.clock > 6.8 * TICKS_PER_SECOND {
                        self.reset_presentation();
                        self.clock = (last_tick - target_lag).max(first_tick);
                    }
                    let lag = last_tick - self.clock;
                    let rate = if lag > target_lag + 40. {
                        1.05
                    } else if lag < target_lag - 48. && lag > 0. {
                        0.95
                    } else {
                        1.0
                    };
                    self.clock =
                        (self.clock + delta_seconds * TICKS_PER_SECOND * rate).min(last_tick + 7.5);
                }
                if was_replaying
                    && self
                        .last_tick
                        .is_some_and(|tick| f64::from(tick) < first_tick - 1.)
                {
                    let target = self.clock;
                    self.reset_presentation();
                    self.clock = target;
                }
                let first_index = if self.last_tick.is_none() {
                    // Reconstruct recent animation and effect state after a seek.
                    let warmup_at = self.clock - 2. * TICKS_PER_SECOND;
                    self.buffer
                        .partition_point(|frame| f64::from(frame.tick) < warmup_at)
                } else {
                    self.live_next_frame_index()
                };
                let end_index = self
                    .buffer
                    .partition_point(|frame| f64::from(frame.tick) <= self.clock);
                if first_index < end_index {
                    let frames = std::mem::take(&mut self.buffer);
                    for frame in frames.range(first_index..end_index) {
                        self.latch(frame);
                    }
                    self.buffer = frames;
                    self.combat_events.clear();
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

    /// Tick-driven playback for streamed local `.dem` files with a fixed lookahead
    /// behind the decoded head (`lead_secs`). Unlike `advance_with_client_clock`,
    /// this never deadlocks during pre-game (`00:00`) or in-game pauses where match
    /// clock freezes, and plays all remaining frames once the decoder hits EOF.
    pub(crate) fn advance_demo_stream(
        &mut self,
        delta_seconds: f64,
        map_ready: bool,
        eof: bool,
        lead_secs: f64,
    ) {
        for glow in &mut self.ult_glow {
            *glow = (*glow - delta_seconds as f32).max(0.);
        }
        if !map_ready {
            return;
        }
        let (Some(first), Some(last)) = (self.buffer.front(), self.buffer.back()) else {
            return;
        };
        let first_tick = f64::from(first.tick);
        let last_tick = f64::from(last.tick);
        let desired = if eof {
            last_tick
        } else {
            (last_tick - lead_secs * TICKS_PER_SECOND).max(first_tick)
        };
        if self.last_tick.is_none() || self.clock < first_tick {
            self.reset_presentation();
            self.clock = desired.min(first_tick).max(first_tick);
        } else {
            self.clock = (self.clock + delta_seconds * TICKS_PER_SECOND).min(desired);
        }
        let first_index = if self.last_tick.is_none() {
            let warmup_at = self.clock - 2. * TICKS_PER_SECOND;
            self.buffer
                .partition_point(|frame| f64::from(frame.tick) < warmup_at)
        } else {
            self.live_next_frame_index()
        };
        let end_index = self
            .buffer
            .partition_point(|frame| f64::from(frame.tick) <= self.clock);
        if first_index < end_index {
            let frames = std::mem::take(&mut self.buffer);
            for frame in frames.range(first_index..end_index) {
                self.latch(frame);
            }
            self.buffer = frames;
            self.combat_events.clear();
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

    fn latch_from_replay(&mut self, index: usize) {
        // Like the live queue, detach the owner for the duration of the borrow.
        // latch only mutates presentation state and already reuses its own buffers.
        let frames = std::mem::take(&mut self.replay);
        self.latch(&frames[index]);
        self.replay = frames;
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
                    .is_some_and(|death| !death.player.same_pawn(player))
            {
                self.deaths[index] = None;
            }
            let current = self.shown[index]
                .as_ref()
                .filter(|current| {
                    if current.alive() && player.alive() {
                        current.same_actor(player)
                    } else {
                        current.same_pawn(player)
                    }
                });
            if !player.alive() || current.is_none_or(|current| !current.alive()) {
                self.ult_glow[index] = 0.;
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
                .filter(|&index| {
                    next.get(index)
                        .is_some_and(|p| p.as_ref().is_some_and(Player::alive))
                })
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
            if effect.kind == EffectKind::Shot
                || (effect.kind == EffectKind::Ability && effect.shot.shooter.is_some())
            {
                self.pending_effects.push_back(effect.clone());
            }
            if matches!(
                effect.kind,
                EffectKind::Kill | EffectKind::Hit | EffectKind::Ultimate
            ) {
                self.combat_events.push(effect.clone());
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
        for (index, (pose, player)) in self.animation.iter_mut().zip(&next).enumerate() {
            // The final sample wins over effects arriving on the death tick.
            if !player.as_ref().is_some_and(Player::alive) {
                self.ult_glow[index] = 0.;
                self.last_melee[index] = None;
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
        self.world_props.clone_from(&frame.world_props);
        self.links.clone_from(&frame.links);
        self.native_particles.clone_from(&frame.native_particles);
        self.particle_latch = self.particle_latch.wrapping_add(1);
        self.world_effects.clone_from(&frame.world_effects);
        self.pickups.clone_from(&frame.pickups);
        self.urns.clone_from(&frame.urns);
        self.urn_return = frame.urn_return;
        self.rifts.clone_from(&frame.rifts);
        if let Some(secs) = frame.match_time_secs {
            self.match_time_sample = Some((frame.tick, secs));
        }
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
            Source::Live => self.buffer.get(self.live_next_frame_index()),
        }
    }

    fn live_next_frame_index(&self) -> usize {
        self.last_tick.map_or(0, |tick| {
            self.buffer.partition_point(|frame| frame.tick <= tick)
        })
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

#[cfg(all(test, windows))]
mod replay_measure;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_offline_window_latches_every_tick_once_across_eviction_and_starvation() {
        let mut t = Timeline::new(Vec::new());
        for tick in 1..=513 {
            let (retained,ahead)=t.profile_window_compact(8);
            assert!(retained<=9 && ahead==0);
            t.profile_window_push(frame(tick, tick as f64/64.));
            // First is a readiness/presentation frame, then slower/faster updates
            // can exhaust the horizon. Never wrap to an older snapshot on the
            // second update with no new input.
            for _ in 0..2 {
                t.clock=t.clock.min(tick as f64);
                t.advance(2./64., tick!=1);
            }
            assert_eq!(t.last_tick,Some(tick));
            assert_eq!(t.particle_stamp().latch,tick as u64);
        }
    }
    fn frame(tick: i32, secs: f64) -> Frame {
        Frame {
            tick,
            players: Vec::new(),
            effects: Vec::new(),
            objectives: Vec::new(),
            projectiles: Vec::new(),
            world_props: Vec::new(),
            links: Vec::new(),
            native_particles: Vec::new(),
            world_effects: Vec::new(),
            pickups: Vec::new(),
            urns: Vec::new(),
            urn_return: None,
            rifts: Vec::new(),
            match_time_secs: Some(secs),
        }
    }

    #[test]
    fn raw_lead_wont_attribute_an_older_clock_to_a_later_head() {
        let mut t = Timeline::new(Vec::new());
        t.reset(Source::Live);
        t.push_live(frame(100, 11.));
        assert_eq!(t.exact_live_head_time(), Some(11.));
        let mut missing = frame(101, 12.);
        missing.match_time_secs = None;
        t.push_live(missing);
        assert_eq!(t.live_head_time(), Some(11.)); // older sample retained for normal interpolation
        assert_eq!(t.exact_live_head_time(), None);
        t.push_live(frame(102, 10.)); // diagnosed clock reversal
        assert_eq!(t.exact_live_head_time(), None);
        t.push_live(frame(103, 12.));
        assert_eq!(t.exact_live_head_time(), Some(12.));
    }

    #[test]
    fn demo_holds_first_tick_then_catches_up_and_rewinds_without_losing_frames() {
        let frames = (101..=104)
            .map(|tick| frame(tick, f64::from(tick) / 64.))
            .collect::<Vec<_>>();
        let owner = frames.as_ptr();
        let mut t = Timeline::new(frames);
        for _ in 0..3 {
            t.advance(0.5, false);
            assert_eq!(t.last_tick, Some(101));
            assert_eq!(t.particle_latch, 1);
            assert_eq!(t.next_frame().map(|f| f.tick), Some(102));
            assert_eq!(t.replay.as_ptr(), owner);
        }
        t.advance(3. / 64., true);
        assert_eq!(t.last_tick, Some(104));
        assert_eq!(t.particle_latch, 4);
        assert!(t.next_frame().is_none());
        t.advance(1. / 64., true);
        t.advance(0., true);
        assert_eq!(t.last_tick, Some(101));
        assert_eq!(t.particle_latch, 5);
        assert_eq!(t.next_frame().map(|f| f.tick), Some(102));
        assert_eq!(t.replay.len(), 4);
        assert_eq!(t.replay.as_ptr(), owner);
    }

    fn phase_fixture(end: i32, stride: usize) -> Timeline {
        let mut t = Timeline::new(Vec::new());
        t.reset(Source::Live);
        for tick in (6400..=end).step_by(stride) {
            t.push_live(frame(tick, f64::from(tick) / TICKS_PER_SECOND));
        }
        t
    }

    #[test]
    fn live_clock_phase_alternating_hud_edges_do_not_jump_or_hold() {
        // Whole seconds polled at 250 ms, bridge interpolation capped at +1.
        // Six early/late pairs. Round delivery up to the first render frame.
        for hz in [30, 60, 120] {
            for stride in [1, 8, 64] {
                let mut t = phase_fixture(7962, stride);
                let dt = 1. / f64::from(hz);
                let nominal = dt * TICKS_PER_SECOND;
                let early = (3 * hz + 3) / 4;
                let mut peak: f64 = 0.;
                let mut flat = 0;
                let mut bias: f64 = 0.;
                let mut debt: f64 = 0.;
                for n in 0..=12 * hz {
                    let k = n % (2 * hz);
                    let base = 100. + f64::from(n - k) * dt;
                    let raw = if k < early {
                        base + f64::from(k) * dt
                    } else {
                        base + 1. + (f64::from(k - early) * dt).min(1.)
                    };
                    let prior = t.clock;
                    t.advance_with_client_clock(dt, true, Some(raw));
                    let target = raw * TICKS_PER_SECOND;
                    assert_eq!(t.live_cue_tick_at(raw), Some(target));
                    assert!(t.clock <= target && t.clock <= t.live_head_tick().unwrap());
                    if n > 0 {
                        let step = t.clock - prior;
                        assert!(step >= 0.);
                        peak = peak.max(step);
                        flat += i32::from(step < 1e-8);
                    }
                    debt = debt.max(target - t.clock);
                    bias = bias.max((t.clock - (6400. + f64::from(n) * nominal)).abs());
                }
                assert!(
                    peak <= nominal + 1e-7 && flat == 0 && bias < 1e-7 && debt <= 16. + 1e-7,
                    "hz={hz} stride={stride} peak={peak} flat={flat} bias={bias} debt={debt}"
                );
            }
        }
    }

    #[test]
    fn live_clock_phase_one_early_edge_does_not_leave_a_fixed_delay() {
        for hz in [30, 60, 120] {
            let dt = 1. / f64::from(hz);
            let early = (3 * hz + 3) / 4;
            let mut t = phase_fixture(7962, 8);
            for n in 0..=6 * hz {
                let raw = if n < early {
                    100. + f64::from(n) * dt
                } else {
                    101. + f64::from(n - early) * dt
                };
                let prior = t.clock;
                t.advance_with_client_clock(dt, true, Some(raw));
                let lag = raw * TICKS_PER_SECOND - t.clock;
                assert!((0.0..=16.0000001).contains(&lag), "n={n} lag={lag}");
                if n > 0 {
                    let speed = (t.clock - prior) / (dt * TICKS_PER_SECOND);
                    assert!((0.999999..=1.250001).contains(&speed), "n={n} rate={speed}");
                }
                if n >= early + 2 * hz {
                    assert!(lag < 1e-7, "fixed lag at {hz} Hz, frame {n}: {lag}");
                }
            }
        }
    }

    #[test]
    fn live_clock_phase_preserves_exact_inputs_stalls_and_cuts() {
        let mut t = phase_fixture(7962, 64);
        for n in 0..=240 {
            let raw = 100. + f64::from(n) / 60.;
            t.advance_with_client_clock(1. / 60., true, Some(raw));
            assert_eq!(t.clock, raw * TICKS_PER_SECOND);
        }
        for raw in [Some(104.), Some(104.), None, Some(103.8)] {
            t.advance_with_client_clock(1. / 60., true, raw);
            assert_eq!(t.clock, 6656.);
        }
        for (dt, raw) in [(0., 108.), (1., 109.), (1., 110.), (0.01, 102.), (0.01, 115.)] {
            t.advance_with_client_clock(dt, true, Some(raw));
            assert_eq!(t.clock, raw * TICKS_PER_SECOND);
        }
        t.advance_with_client_clock(0., true, Some(99.));
        assert!(t.last_tick.is_none());
        t.advance_with_client_clock(0., true, Some(100.749));
        assert_eq!(t.clock, 100.749 * TICKS_PER_SECOND);
        t.advance(1. / 60., true);
        t.advance_with_client_clock(1. / 60., true, Some(101.));
        assert_eq!(t.clock, 6464., "no phase history across absent HUD");
    }

    #[test]
    fn live_clock_phase_never_smooths_a_refill_or_seek() {
        let dt = 1. / 60.;
        let mut t = phase_fixture(6408, 1);
        t.advance_with_client_clock(dt, true, Some(100.749));
        assert_eq!(t.clock, 6408.);
        assert_eq!(t.live_cue_tick_at(100.749), None);
        for tick in 6409..=7962 {
            t.push_live(frame(tick, f64::from(tick) / TICKS_PER_SECOND));
        }
        t.advance_with_client_clock(dt, true, Some(101.015667));
        assert_eq!(t.clock, 101.015667 * TICKS_PER_SECOND);
        for raw in [101.75, 103., 103.75, 104.1, 100.75] {
            t.advance_with_client_clock(dt, true, Some(raw));
            assert_eq!(t.clock, raw * TICKS_PER_SECOND, "seek to {raw}");
        }
        t.advance_with_client_clock(dt, true, Some(101.));
        t.advance_with_client_clock(dt, true, Some(115.));
        assert_eq!(t.clock, 7360., "seek during correction");
        t.advance_with_client_clock(dt, true, Some(150.));
        assert_eq!(t.clock, 7962., "head exhaustion");
    }

    #[test]
    fn live_clock_phase_debt_stops_at_pause_cap_or_missing_clock() {
        let dt = 1. / 60.;
        let mut t = phase_fixture(7962, 1);
        t.advance_with_client_clock(dt, true, Some(100. + 44. / 60.));
        for n in 0..=180 {
            let raw = 101. + (f64::from(n) * dt).min(1.);
            t.advance_with_client_clock(dt, true, Some(raw));
            assert!(t.clock <= raw * TICKS_PER_SECOND);
            if n >= 76 {
                assert_eq!(t.clock, 6528.);
            }
        }
        t.advance_with_client_clock(dt, true, Some(102. + 44. / 60.));
        t.advance_with_client_clock(dt, true, Some(103.));
        let before = t.clock;
        t.advance(1., true);
        assert_eq!(t.clock, before);
        t.advance_with_client_clock(dt, true, Some(103.));
        assert_eq!(t.clock, 6592., "relock immediately after missing HUD");
    }

    #[test]
    fn live_clock_phase_first_render_tolerates_subtick_bridge_poll_skew() {
        let dt = 1. / 60.;
        let mut t = phase_fixture(7936, 1);
        // read_feed samples the raw estimate before poll_bridge, and its
        // frame dt is measured on a separate clock. Give each side a 100 us
        // shift around a real 750 ms delivery interval.
        t.advance_with_client_clock(dt, true, Some(100.7499));
        let before = t.clock;
        let raw = 101. + dt + 0.0001;
        t.advance_with_client_clock(dt, true, Some(raw));
        let raw_tick = raw * TICKS_PER_SECOND;
        assert_eq!(t.live_cue_tick_at(raw), Some(raw_tick));
        assert!(
            (t.clock - before - (dt + 0.0002) * TICKS_PER_SECOND).abs() < 1e-8,
            "first render stepped {} ticks instead of {:.8}",
            t.clock - before,
            (dt + 0.0002) * TICKS_PER_SECOND
        );
        assert_eq!(raw_tick - t.clock, 16., "never exceed the phase-debt bound");

        // Matching elapsed-time excess alone isn't rollover evidence when
        // the phase is older than frame dt plus one source tick.
        let mut t = phase_fixture(7936, 1);
        t.advance_with_client_clock(dt, true, Some(100.767));
        let seek = 101.034;
        t.advance_with_client_clock(dt, true, Some(seek));
        assert_eq!(t.clock, seek * TICKS_PER_SECOND);
    }

    #[test]
    fn live_clock_phase_accounts_for_30hz_poll_rounding() {
        let dt = 1. / 30.;
        let mut t = phase_fixture(7936, 1);
        let mut peak: f64 = 0.;
        let mut bias: f64 = 0.;
        // Wire edges at -30, +720, +1970 ms; poll consumes frames 0, 22,
        // 60. read_feed observes each new edge on the following frame.
        for n in 1..=361 {
            let k = (n - 1) % 60 + 1;
            let base = 100. + 2. * f64::from((n - 1) / 60);
            let raw = if k <= 22 {
                base + f64::from(k) * dt - 0.0001
            } else {
                base + 1. + (f64::from(k - 22) * dt - 0.0001).min(1.)
            };
            let before = t.clock;
            t.advance_with_client_clock(dt, true, Some(raw));
            if n > 1 {
                let step = t.clock - before;
                assert!(step > 1e-8, "flat or backward at frame {n}");
                peak = peak.max(step);
            }
            let target = raw * TICKS_PER_SECOND;
            assert!((0. ..=16.0000001).contains(&(target - t.clock)));
            if k == 60 {
                assert_eq!(t.clock, target, "must repay in this cycle");
            }
            let ideal = (100. + f64::from(n) * dt - 0.0001) * TICKS_PER_SECOND;
            bias = bias.max((t.clock - ideal).abs());
        }
        // Hard 16-tick lag means up to one half-frame extra at this cadence.
        assert!((peak - 3.2).abs() < 1e-8, "peak was {peak}");
        assert!(bias <= 0.5 * dt * TICKS_PER_SECOND + 1e-8, "bias was {bias}");
    }

    #[test]
    fn live_clock_phase_missing_hud_preserves_raw_rewind_boundary() {
        let dt = 1. / 60.;
        for shallow_rewind_first in [false, true] {
            let mut t = phase_fixture(7936, 1);
            t.advance_with_client_clock(dt, true, Some(106. + 44. / 60.));
            t.advance_with_client_clock(dt, true, Some(107.));
            let before = t.clock;
            assert!((before - 106.75 * TICKS_PER_SECOND).abs() < 1e-8);
            for _ in 0..2 {
                t.advance(1., true);
                assert_eq!(t.clock, before, "missing HUD must hold");
            }
            if shallow_rewind_first {
                t.advance_with_client_clock(dt, true, Some(105.));
                assert_eq!(t.clock, before, "exactly 2 seconds is not a seek");
            }
            t.advance_with_client_clock(dt, true, Some(104.9));
            assert_eq!(t.clock, 104.9 * TICKS_PER_SECOND);
            assert_eq!(t.last_tick, Some(6713), "rewind must relatch older frames");
            t.advance_with_client_clock(dt, true, Some(105.));
            assert_eq!(t.clock, 105. * TICKS_PER_SECOND, "do not retain pre-rewind high water");
        }
    }

    #[test]
    fn live_clock_phase_ignores_hud_during_demo_playback() {
        let mut t = Timeline::new(vec![frame(6400, 100.), frame(6464, 101.)]);
        t.advance_with_client_clock(0., true, Some(124.));
        assert_eq!(t.clock, 6400.);
        t.advance_with_client_clock(0.25, true, Some(81.));
        assert_eq!(t.clock, 6416.);
        assert_eq!(t.last_tick, Some(6400));
    }

    #[test]
    fn live_clock_phase_rearms_on_successive_early_hud_edges() {
        for hz in [30, 60, 120] {
            let dt = 1. / f64::from(hz);
            let mut t = phase_fixture(7680, 1);
            let mut wire = [1.25, 2.125, 3., 4., 5.].into_iter().peekable();
            let (mut edge, mut poll) = (100., 0.);
            for n in 1..=6 * hz {
                let now = f64::from(n) / f64::from(hz);
                // read_feed samples 100 us before poll_bridge sees the next edge.
                let raw = edge + (now - 0.0001 - poll).min(1.);
                let before = t.clock;
                t.advance_with_client_clock(dt, true, Some(raw));
                let target = raw * TICKS_PER_SECOND;
                assert_eq!(t.live_cue_tick_at(raw), Some(target));
                assert!((0. ..=16.0000001).contains(&(target - t.clock)));
                if edge == 100. && now > 1. {
                    assert_eq!(t.clock, 6464., "no progress beyond a genuinely late cap");
                } else if edge > 100. {
                    let step = t.clock - before;
                    // At 30 Hz rounding can spill half a frame past the 16-tick budget.
                    assert!(
                        step > 0. && step <= 1.5 * dt * TICKS_PER_SECOND + 1e-8,
                        "hz={hz} frame={n} step={step}"
                    );
                }
                if wire.next_if(|&at| at <= now).is_some() {
                    edge += 1.;
                    poll = now;
                }
            }
            assert!((t.clock - (106. - 0.0001) * TICKS_PER_SECOND).abs() < 1e-8);
        }
    }

    #[test]
    fn live_clock_phase_accounts_for_a_full_poll_frame_of_rounding() {
        for extra_read_skew in [0., 0.0005] {
            // The hard debt bound allows the read skew on top of two render steps.
            let max_step = 2. * TICKS_PER_SECOND / 60.
                + if extra_read_skew == 0. {
                    0.
                } else {
                    extra_read_skew * TICKS_PER_SECOND + 1e-8
                };
            let mut t = phase_fixture(7680, 1);
            // Wire at .0001, .7501 and 2.0001 s lands on polls 1, 45 and 120.
            let mut prev = 1. / 60.;
            for n in 2..=121 {
                let now = f64::from(n) / 60. + if n >= 10 { 0.0002 } else { 0. };
                let (edge, poll) = match n {
                    ..=45 => (100., 1. / 60.),
                    46..=120 => (101., 0.7502),
                    _ => (102., 2.0002),
                };
                let skew = if n == 45 { extra_read_skew } else { 0. };
                let raw = edge + (now - 0.0001 - skew - poll).min(1.);
                let before = t.clock;
                t.advance_with_client_clock(now - prev, true, Some(raw));
                let target = raw * TICKS_PER_SECOND;
                assert_eq!(t.live_cue_tick_at(raw), Some(target));
                assert!((0. ..=16.0000001).contains(&(target - t.clock)));
                if n > 2 {
                    let step = t.clock - before;
                    assert!(
                        step > 0. && step <= max_step,
                        "extra_read_skew={extra_read_skew} n={n} step={step}"
                    );
                }
                prev = now;
            }
        }
    }

    #[test]
    fn live_clock_phase_paces_with_continuous_short_coverage() {
        let mut t = phase_fixture(6496, 1);
        for n in 0..=240 {
            let k = n % 120;
            let base = 100. + 2. * f64::from(n / 120);
            let raw = if k < 45 {
                base + f64::from(k) / 60.
            } else {
                base + 1. + (f64::from(k - 45) / 60.).min(1.)
            };
            let head = ((raw + 1.5) * TICKS_PER_SECOND).floor() as i32;
            for tick in t.live_head_tick().unwrap() as i32 + 1..=head {
                t.push_live(frame(tick, f64::from(tick) / TICKS_PER_SECOND));
            }
            t.advance_with_client_clock(1. / 60., true, Some(raw));
            let ideal = (100. + f64::from(n) / 60.) * TICKS_PER_SECOND;
            assert!((t.clock - ideal).abs() < 1e-8, "n={n} clock={}", t.clock);
            assert_eq!(t.live_cue_tick_at(raw), Some(raw * TICKS_PER_SECOND));
        }
    }

    #[test]
    fn live_clock_phase_does_not_arm_from_a_seek_or_a_clamp() {
        let dt = 1. / 60.;
        for start in [100., 109.] {
            let mut t = phase_fixture(7680, 1);
            for raw in [start, 104.9, 105.] {
                t.advance_with_client_clock(dt, true, Some(raw));
                assert_eq!(t.clock, raw * TICKS_PER_SECOND, "start={start} raw={raw}");
            }
        }

        let mut t = phase_fixture(6472, 1);
        t.advance_with_client_clock(dt, true, Some(100. + 44. / 60.));
        for n in 0..=8 {
            t.advance_with_client_clock(dt, true, Some(101. + f64::from(n) * dt));
        }
        assert_eq!(t.clock, 6472., "a real clamp during debt must reset pacing");
        for tick in 6473..=6656 {
            t.push_live(frame(tick, f64::from(tick) / TICKS_PER_SECOND));
        }
        t.advance_with_client_clock(dt, true, Some(102.));
        assert_eq!(t.clock, 6528., "relock on refill");
    }

    #[test]
    fn client_clock_rewinds_rendered_frames_without_moving_the_feed_head() {
        let mut timeline = Timeline::new(Vec::new());
        timeline.reset(Source::Live);
        for sec in 80..=125 {
            timeline.push_live(frame(sec * 64, f64::from(sec)));
        }
        timeline.advance(0., true);
        assert!(timeline.clock > 120. * TICKS_PER_SECOND);

        timeline.advance_with_client_clock(0., true, Some(100.));
        assert_eq!(timeline.last_tick, Some(6400));
        assert_eq!(timeline.clock, 6400.);
        assert_eq!(timeline.live_head_tick(), Some(8000.));
        assert_eq!(timeline.next_frame().map(|frame| frame.tick), Some(6464));
        assert_eq!(timeline.match_time_secs(), Some(100.));

        timeline.advance_with_client_clock(1., true, Some(101.25));
        assert_eq!(timeline.clock, 6480.);
        assert_eq!(timeline.blend(), 0.25);
        timeline.advance_with_client_clock(1., true, Some(101.1));
        assert_eq!(timeline.clock, 6480.);
        timeline.advance(1., true);
        assert_eq!(timeline.clock, 6480., "hold briefly when client timing goes away");
        // After sustained HUD loss (>= 8s), recover to autonomous SourceTV pacing
        // instead of freezing all 12 cameras forever.
        for _ in 0..8 {
            timeline.advance(1., true);
        }
        assert!(!timeline.following_client);
        assert!(timeline.clock > 7600., "clock should resume autonomous live pacing");
    }

    #[test]
    fn cue_uses_only_a_playhead_inside_live_buffer() {
        let mut timeline = Timeline::new(Vec::new());
        timeline.reset(Source::Live);
        for secs in [100, 101, 102] {
            timeline.push_live(frame(secs * 64, f64::from(secs)));
        }
        assert_eq!(timeline.live_cue_tick_at(99.9), None);
        assert_eq!(timeline.live_cue_tick_at(f64::NAN), None);
        assert_eq!(timeline.live_cue_tick_at(101.25), Some(6480.0));
        assert_eq!(timeline.live_cue_tick_at(102.0), Some(6528.0));
        assert_eq!(
            timeline.live_tick_at(105.0),
            Some(6528.0),
            "presentation still holds at head"
        );
        assert_eq!(
            timeline.live_cue_tick_at(105.0),
            None,
            "no cue from a stale head"
        );
    }

    #[test]
    fn live_clock_waits_for_matching_frames_and_handles_a_paused_clock() {
        let mut timeline = Timeline::new(Vec::new());
        timeline.reset(Source::Live);
        for (tick, secs) in [(6400, 100.), (6464, 101.), (6528, 101.), (6592, 102.)] {
            timeline.push_live(frame(tick, secs));
        }
        timeline.advance_with_client_clock(0., true, Some(81.));
        assert!(timeline.last_tick.is_none());
        assert_eq!(timeline.live_head_tick(), Some(6592.));
        assert_eq!(timeline.live_tick_at(101.), Some(6464.));
        assert_eq!(timeline.live_tick_at(101.5), Some(6560.));
        timeline.advance_with_client_clock(0., true, Some(102.));
        assert_eq!(timeline.last_tick, Some(6592));
    }
}
