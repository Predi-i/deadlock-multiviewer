use std::collections::BTreeMap;

use super::{entities::entity_index, particles::ParticleMessage};
use crate::{
    content::particle_programs::{FeedPlans, FeedTrigger, Plan},
    match_state::{
        Effect, EffectKind,
        particles::{ParticleCue, Placement},
    },
};

struct Pending {
    index: u32,
    resource: u64,
    start_tick: i32,
    plan: Plan,
    owner: Option<u32>,
    points: [Option<[f32; 3]>; 2],
    emitted: bool,
}

#[derive(Clone, Copy)]
struct GunShot {
    tick: i32,
    shooter: i32,
    origin: [f32; 3],
    angles: [f32; 2],
}

#[derive(Default)]
pub(super) struct ParticleCues {
    plans: FeedPlans,
    pending: BTreeMap<u32, Pending>,
    released: Vec<Pending>,
    shots: Vec<GunShot>,
    active: Vec<(ParticleCue, i32)>,
}

impl ParticleCues {
    pub(super) fn new(plans: FeedPlans) -> Self {
        Self {
            plans,
            ..Self::default()
        }
    }

    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        let Some(index) = packet.index else { return };
        if self.plans.is_empty() {
            return;
        }
        match packet.kind {
            0 => {
                self.pending.remove(&index);
                let Some(create) = &packet.create else { return };
                let Some(&plan) = self.plans.get(&create.resource) else {
                    return;
                };
                self.pending.insert(
                    index,
                    Pending {
                        index,
                        resource: create.resource,
                        start_tick: tick,
                        plan,
                        owner: create.owner,
                        points: [None; 2],
                        emitted: false,
                    },
                );
            }
            5 => {
                if let Some((pending, bind)) =
                    self.pending.get_mut(&index).zip(packet.bind.as_ref())
                    && pending.plan.trigger == FeedTrigger::GunShot
                    && bind.point == 0
                {
                    pending.owner = bind.handle.or(pending.owner);
                }
            }
            7 => {
                if let Some(pending) = self.pending.remove(&index) {
                    self.active.retain(|(cue, _)| {
                        cue.index != index || cue.start_tick != pending.start_tick
                    });
                }
            }
            9 => {
                if let Some(pending) = self.pending.remove(&index)
                    && !pending.emitted
                {
                    self.released.push(pending);
                }
            }
            27 => {
                if let Some((pending, transform)) =
                    self.pending.get_mut(&index).zip(packet.transform.as_ref())
                    && let Some(points) = match pending.plan.trigger {
                        FeedTrigger::Rope(points) => Some(points),
                        FeedTrigger::WorldBurst => Some([0, 1]),
                        FeedTrigger::GunShot => None,
                    }
                    && let Some(slot) = points.iter().position(|&point| point == transform.point)
                    && let Some(position) = transform.position
                {
                    let position = [position.x(), position.y(), position.z()];
                    if position.iter().all(|value| value.is_finite()) {
                        pending.points[slot] = Some(position);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn shot(&mut self, shot: &Effect) {
        if !self.plans.is_empty()
            && shot.kind == EffectKind::Shot
            && let Some(shooter) = shot.shot.shooter
        {
            self.shots.push(GunShot {
                tick: shot.tick,
                shooter,
                origin: shot.position,
                angles: shot.angles,
            });
        }
    }

    pub(super) fn finish_tick(&mut self, tick: i32) {
        self.active.retain(|(_, end)| tick < *end);
        let mut emit = |pending: &mut Pending| {
            let end = pending.start_tick.saturating_add(pending.plan.ticks);
            if pending.emitted || tick >= end {
                return;
            }
            let placement = match pending.plan.trigger {
                FeedTrigger::Rope(_) => {
                    let [Some(from), Some(to)] = pending.points else {
                        return;
                    };
                    Placement::Rope([from, to])
                }
                FeedTrigger::WorldBurst => {
                    let [Some(origin), Some([radius, ..])] = pending.points else {
                        return;
                    };
                    if radius <= 0. || radius > 4000. {
                        return;
                    }
                    Placement::WorldBurst { origin, radius }
                }
                FeedTrigger::GunShot => {
                    let Some(shooter) = pending.owner.and_then(entity_index) else {
                        return;
                    };
                    let mut matches = self
                        .shots
                        .iter()
                        .filter(|shot| shot.tick == pending.start_tick && shot.shooter == shooter);
                    let Some(shot) = matches.next() else { return };
                    if matches
                        .any(|other| other.origin != shot.origin || other.angles != shot.angles)
                    {
                        return;
                    }
                    Placement::Shot {
                        origin: shot.origin,
                        angles: shot.angles,
                    }
                }
            };
            pending.emitted = true;
            self.active.push((
                ParticleCue {
                    resource: pending.resource,
                    index: pending.index,
                    start_tick: pending.start_tick,
                    placement,
                },
                end,
            ));
        };
        self.released.iter_mut().for_each(&mut emit);
        self.pending.values_mut().for_each(emit);
        self.pending
            .retain(|_, pending| tick < pending.start_tick.saturating_add(pending.plan.ticks));
        self.released.clear();
        self.shots.clear();
    }

    pub(super) fn snapshot(&self) -> Vec<ParticleCue> {
        self.active.iter().map(|(cue, _)| *cue).collect()
    }
}
