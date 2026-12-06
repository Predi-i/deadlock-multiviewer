use bevy::math::Vec3;
use std::collections::VecDeque;

use crate::{
    content::particle_programs::{Emission, PointTransform, StreamLayer, StreamShape},
    match_state::particles::{ParticleCue, Placement},
};

pub(super) struct Step<'a> {
    pub(super) tick: i32,
    pub(super) elapsed: f32,
    pub(super) points: &'a [PointTransform; 64],
    pub(super) resource: u64,
    pub(super) index: u32,
    pub(super) stopped: bool,
    pub(super) released: bool,
    pub(super) visible: bool,
    pub(super) world_origin: bool,
}

struct Batch {
    tick: i32,
    origin: [f32; 3],
    first: u32,
    count: u32,
}

pub(super) struct LayerState {
    spec: StreamLayer,
    produced: u32,
    particles: VecDeque<Batch>,
    live_count: u32,
    last_origin: Option<[f32; 3]>,
    last_rope: Option<[[f32; 3]; 2]>,
    rope_stop_tick: Option<i32>,
    initial_writes: Vec<Option<Vec3>>,
}

impl LayerState {
    pub(super) fn new(spec: StreamLayer) -> Self {
        let initial_writes = vec![None; spec.writes.len()];
        Self {
            spec,
            produced: 0,
            particles: VecDeque::new(),
            live_count: 0,
            last_origin: None,
            last_rope: None,
            rope_stop_tick: None,
            initial_writes,
        }
    }

    pub(super) fn advance(&mut self, step: &Step, output: &mut Vec<ParticleCue>) -> bool {
        let age = step.elapsed - self.spec.delay;
        let duration = self.spec.emission.duration();
        let allowed = !step.stopped && (!step.released || duration.is_some());
        if self.spec.attached_only && step.world_origin {
            return allowed && age < self.spec.lifetime;
        }
        let mut updated;
        let points = if allowed && !self.spec.writes.is_empty() {
            updated = *step.points;
            let seed = step.index ^ step.tick.saturating_sub(step.elapsed as i32) as u32;
            for (index, (write, once)) in self
                .spec
                .writes
                .iter()
                .zip(&mut self.initial_writes)
                .enumerate()
            {
                write.apply(
                    step.elapsed,
                    seed ^ (index as u32).wrapping_mul(0x9e37_79b9),
                    &mut updated,
                    once,
                );
            }
            &updated
        } else {
            step.points
        };
        if age < 0. {
            return allowed;
        }

        match self.spec.shape {
            StreamShape::Sprite {
                point,
                offset,
                locked,
            } => {
                let origin = points[point as usize]
                    .position
                    .map(|p| (p + Vec3::from_array(offset)).to_array());
                if origin.is_some() {
                    self.last_origin = origin;
                }
                self.expire(step.tick);
                if allowed {
                    match self.spec.emission {
                        Emission::Burst(count)
                            if self.produced == 0 && age < self.spec.lifetime =>
                        {
                            if let Some(origin) = origin {
                                self.emit(step.tick, count, Some(origin));
                            }
                        }
                        Emission::Continuous { per_tick, duration } => {
                            let time = (age + 1.).min(duration.unwrap_or(f32::INFINITY));
                            let target =
                                (f64::from(time) * f64::from(per_tick) + 1e-6).floor() as u32;
                            self.emit(step.tick, target, origin);
                        }
                        _ => {}
                    }
                }
                if step.visible {
                    let follow = if step.stopped || (step.released && duration.is_none()) {
                        self.last_origin
                    } else {
                        origin
                    };
                    for batch in self.particles.iter().rev() {
                        let at = if locked { follow } else { Some(batch.origin) };
                        if let Some(origin) = at {
                            output.push(ParticleCue {
                                resource: step.resource,
                                index: step.index,
                                start_tick: batch.tick,
                                placement: Placement::EmittedSprites {
                                    layer: self.spec.layer,
                                    origin,
                                    first: batch.first,
                                    count: batch.count,
                                },
                            });
                        }
                    }
                }
                let future = match self.spec.emission {
                    Emission::Burst(_) => self.produced == 0 && age < self.spec.lifetime,
                    Emission::Continuous { duration, .. } => {
                        duration.is_none_or(|end| age + 1. < end)
                    }
                };
                !self.particles.is_empty() || (allowed && future)
            }
            StreamShape::Rope([from, to]) => {
                if duration.is_some_and(|end| age >= end + self.spec.lifetime) {
                    return false;
                }
                let middle = self.spec.lifetime * 0.5;
                let mut sample_age = match self.spec.emission {
                    Emission::Burst(_) => age,
                    Emission::Continuous { .. } => {
                        age.min(middle) + duration.map_or(0., |end| (age - end).max(0.))
                    }
                };
                let endpoints = if allowed {
                    let endpoints = points[from as usize]
                        .position
                        .zip(points[to as usize].position)
                        .map(|(a, b)| [a.to_array(), b.to_array()]);
                    self.last_rope = endpoints;
                    endpoints
                } else {
                    let Some(endpoints) = self.last_rope else {
                        return false;
                    };
                    let stop_tick = *self.rope_stop_tick.get_or_insert(step.tick);
                    sample_age = sample_age
                        .max(middle + (i64::from(step.tick) - i64::from(stop_tick)) as f32);
                    Some(endpoints)
                };
                if sample_age >= self.spec.lifetime {
                    return false;
                }
                if step.visible
                    && let Some(endpoints) = endpoints
                {
                    output.push(ParticleCue {
                        resource: step.resource,
                        index: step.index,
                        start_tick: step.tick.saturating_sub(sample_age.floor() as i32),
                        placement: Placement::TrackedRope {
                            layer: self.spec.layer,
                            endpoints,
                        },
                    });
                }
                true
            }
        }
    }

    fn expire(&mut self, tick: i32) {
        while self.particles.front().is_some_and(|batch| {
            (i64::from(tick) - i64::from(batch.tick)) as f32 >= self.spec.lifetime
        }) {
            self.live_count -= self.particles.pop_front().unwrap().count;
        }
    }

    fn emit(&mut self, tick: i32, target: u32, origin: Option<[f32; 3]>) {
        let count = target.saturating_sub(self.produced).min(self.spec.max_live);
        self.produced = self.produced.max(target);
        if let Some(origin) = origin
            && count != 0
        {
            self.particles.push_back(Batch {
                origin,
                tick,
                count,
                first: target - count,
            });
            self.live_count += count;
            // Keep the newest particles when the shared draw budget is saturated.
            while self.live_count > self.spec.max_live {
                let oldest = self.particles.front_mut().unwrap();
                let trim = (self.live_count - self.spec.max_live).min(oldest.count);
                self.live_count -= trim;
                oldest.count -= trim;
                oldest.first += trim;
                if oldest.count == 0 {
                    self.particles.pop_front();
                }
            }
        }
    }
}
