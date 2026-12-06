use std::collections::BTreeMap;

use super::{entities::entity_index, particles::ParticleMessage};
use crate::{
    content::particle_programs::{CuePlans, FeedTrigger, Plan},
    match_state::{
        Effect, EffectKind,
        particles::{ParticleCue, Placement},
    },
};

const WORLD_ORIGIN_ATTACHMENT: i32 = 8;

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
    plans: CuePlans,
    capture_shots: bool,
    pending: BTreeMap<u32, Pending>,
    released: Vec<Pending>,
    shots: Vec<GunShot>,
    active: Vec<(ParticleCue, i32)>,
}

impl ParticleCues {
    pub(super) fn new(plans: CuePlans, deferred_programs: bool) -> Self {
        Self {
            capture_shots: deferred_programs || !plans.is_empty(),
            plans,
            ..Self::default()
        }
    }

    pub(super) fn add_plan(&mut self, resource: u64, plan: Plan) {
        self.capture_shots |= plan.trigger == FeedTrigger::GunShot;
        self.plans.insert(resource, plan);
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
                if plan.trigger == FeedTrigger::World
                    && create.attach_type != Some(WORLD_ORIGIN_ATTACHMENT)
                {
                    return;
                }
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
                    && bind.point == 0
                {
                    match pending.plan.trigger {
                        FeedTrigger::GunShot => pending.owner = bind.handle.or(pending.owner),
                        FeedTrigger::World => {
                            self.pending.remove(&index);
                        }
                        _ => {}
                    }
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
                    && let Some(slot) = match pending.plan.trigger {
                        FeedTrigger::Rope(points) => {
                            points.iter().position(|&point| point == transform.point)
                        }
                        FeedTrigger::WorldBurst => {
                            [0, 1].iter().position(|&point| point == transform.point)
                        }
                        FeedTrigger::World => (transform.point == 0).then_some(0),
                        FeedTrigger::GunShot => None,
                    }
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
        if self.capture_shots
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
                FeedTrigger::World => {
                    let Some(origin) = pending.points[0] else {
                        return;
                    };
                    Placement::World { origin }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::particles::{Bind, ControlPointTransform, Create};
    use crate::match_state::ShotDetails;
    use haste::valveprotos::common::CMsgVector;

    #[test]
    fn a_deferred_muzzle_keeps_the_shot_before_its_first_particle_create() {
        let mut cues = ParticleCues::new(CuePlans::new(), true);
        let origin = [14., 25., 36.];
        let angles = [5., 30.];
        cues.shot(&Effect {
            tick: 20,
            kind: EffectKind::Shot,
            team: 2,
            slot: Some(12),
            target_slot: None,
            amount: 0,
            position: origin,
            angles,
            ability_name: None,
            shot: ShotDetails {
                shooter: Some(81),
                ..Default::default()
            },
        });
        cues.add_plan(
            1,
            Plan {
                trigger: FeedTrigger::GunShot,
                ticks: 8,
            },
        );
        cues.apply(
            20,
            &ParticleMessage {
                index: Some(12),
                kind: 0,
                create: Some(Create {
                    resource: 1,
                    owner: Some(81),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        cues.finish_tick(20);
        assert!(matches!(cues.snapshot().as_slice(), [cue]
            if matches!(cue.placement, Placement::Shot { origin: at, angles: aim } if at == origin && aim == angles)));
    }

    #[test]
    fn world_sprites_use_the_recorded_origin_and_survive_release() {
        let mut cues = ParticleCues::new(
            BTreeMap::from([(
                1,
                Plan {
                    trigger: FeedTrigger::World,
                    ticks: 8,
                },
            )]),
            false,
        );
        let packet = |kind| {
            let mut packet = ParticleMessage::default();
            packet.index = Some(12);
            packet.kind = kind;
            packet
        };
        let create = |attach_type| {
            let mut packet = packet(0);
            packet.create = Some(Create {
                resource: 1,
                attach_type,
                ..Default::default()
            });
            packet
        };
        let point = |point: i32, x: f32| {
            let mut packet = packet(27);
            packet.transform = Some(ControlPointTransform {
                point,
                position: Some(CMsgVector {
                    x: Some(x),
                    y: Some(30.),
                    ..Default::default()
                }),
                orientation: None,
            });
            packet
        };
        let release = packet(9);

        // An entity attachment and a world effect with only a parameter CP produce no sprite.
        cues.apply(9, &create(Some(2)));
        cues.apply(9, &point(0, -1.));
        cues.apply(9, &release);
        cues.apply(9, &create(Some(WORLD_ORIGIN_ATTACHMENT)));
        cues.apply(9, &point(1, -2.));
        cues.apply(9, &release);
        cues.finish_tick(9);
        assert!(cues.snapshot().is_empty());

        let mut bind = Bind::default();
        bind.handle = Some(20);
        let mut rebind = packet(5);
        rebind.bind = Some(bind);
        cues.apply(10, &create(Some(WORLD_ORIGIN_ATTACHMENT)));
        cues.apply(10, &point(0, -3.));
        cues.apply(10, &rebind);
        cues.apply(10, &release);
        cues.finish_tick(10);
        assert!(cues.snapshot().is_empty());

        for (tick, x) in [(11, 42.), (12, 44.)] {
            cues.apply(tick, &create(Some(WORLD_ORIGIN_ATTACHMENT)));
            cues.apply(tick, &point(0, x));
            cues.apply(tick, &release);
            cues.finish_tick(tick);
        }
        let snapshot = cues.snapshot();
        assert_eq!(snapshot.len(), 2);
        for (cue, x) in snapshot.iter().zip([42., 44.]) {
            assert!(matches!(cue.placement, Placement::World { origin } if origin == [x, 30., 0.]));
        }
        cues.finish_tick(20);
        assert!(cues.snapshot().is_empty());
    }
}
