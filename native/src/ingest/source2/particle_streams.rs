mod layer;
mod points;
#[cfg(test)]
mod tests;

use bevy::math::{Quat, Vec3};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use self::{
    layer::LayerState,
    points::{Point, WORLD_ORIGIN, position},
};
use super::{entities::entity_index, particles::ParticleMessage};
use crate::{
    content::particle_programs::{PointTransform, StreamLayer, StreamPlans},
    match_state::particles::ParticleCue,
};

struct Instance {
    resource: u64,
    index: u32,
    created: i32,
    owner: Option<u32>,
    world_origin: bool,
    points: BTreeMap<u8, Point>,
    rotations: BTreeMap<u8, Quat>,
    layers: Vec<LayerState>,
    visible: bool,
    stopped: bool,
    released: bool,
}

impl Instance {
    fn involves(&self, handle: u32) -> bool {
        self.owner == Some(handle)
            || self
                .points
                .values()
                .any(|point| point.handle() == Some(handle))
    }

    fn stop(&mut self, immediate: bool) {
        self.stopped = true;
        if immediate {
            self.layers.clear();
        }
    }

    fn advance(
        &mut self,
        tick: i32,
        origin: &mut impl FnMut(u32) -> Option<[f32; 3]>,
        output: &mut Vec<ParticleCue>,
    ) {
        let elapsed = (i64::from(tick) - i64::from(self.created)) as f32;
        let mut points = [PointTransform::default(); 64];
        if !self.stopped {
            for (&index, point) in &mut self.points {
                points[index as usize].position = point.resolve(origin).map(Vec3::from_array);
            }
            for (&index, &rotation) in &self.rotations {
                points[index as usize].rotation = rotation;
            }
        }
        let context = layer::Step {
            tick,
            elapsed,
            points: &points,
            resource: self.resource,
            index: self.index,
            stopped: self.stopped,
            released: self.released,
            visible: self.visible,
            world_origin: self.world_origin,
        };
        self.layers
            .retain_mut(|layer| layer.advance(&context, output));
    }
}

#[derive(Default)]
pub(super) struct ParticleStreams {
    plans: StreamPlans,
    indexed: BTreeMap<u32, Instance>,
    detached: Vec<Instance>,
}

impl ParticleStreams {
    pub(super) fn new(plans: StreamPlans) -> Self {
        Self {
            plans,
            ..Self::default()
        }
    }

    pub(super) fn add_plan(&mut self, resource: u64, plan: Arc<[StreamLayer]>) {
        self.plans.insert(resource, plan);
    }

    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        if self.plans.is_empty() {
            return;
        }
        match packet.kind {
            8 => {
                if let Some(event) = &packet.destroy_involving
                    && let Some(handle) = event
                        .handle
                        .filter(|&handle| entity_index(handle).is_some())
                {
                    self.stop_matching(event.immediate, |instance| instance.involves(handle));
                }
                return;
            }
            23 => {
                if let Some(event) = &packet.destroy_named
                    && let Some(owner) =
                        event.owner.filter(|&handle| entity_index(handle).is_some())
                {
                    self.stop_matching(event.immediate, |instance| {
                        instance.owner == Some(owner) && instance.resource == event.resource
                    });
                }
                return;
            }
            _ => {}
        }

        let Some(index) = packet.index else { return };
        match packet.kind {
            0 => {
                if let Some(mut old) = self.indexed.remove(&index) {
                    old.stop(false);
                    self.detached.push(old);
                }
                let Some(create) = &packet.create else { return };
                let Some(plan) = self.plans.get(&create.resource) else {
                    return;
                };
                let world_origin = create.attach_type == Some(WORLD_ORIGIN);
                let layers = plan.iter().cloned().map(LayerState::new).collect();
                self.indexed.insert(
                    index,
                    Instance {
                        resource: create.resource,
                        index,
                        created: tick,
                        owner: create.owner,
                        world_origin,
                        points: Point::attached(create.attach_type, create.owner, None)
                            .into_iter()
                            .map(|point| (0, point))
                            .collect(),
                        rotations: BTreeMap::new(),
                        layers,
                        visible: true,
                        stopped: false,
                        released: false,
                    },
                );
            }
            7 | 9 => {
                if let Some(mut instance) = self.indexed.remove(&index) {
                    if packet.kind == 7 {
                        instance.stop(packet.destroy.as_ref().is_some_and(|event| event.immediate));
                    } else {
                        instance.released = true;
                    }
                    if !instance.layers.is_empty() {
                        self.detached.push(instance);
                    }
                }
            }
            _ => {
                let Some(instance) = self.indexed.get_mut(&index) else {
                    return;
                };
                match packet.kind {
                    5 => {
                        if let Some(bind) = &packet.bind
                            && (0..64).contains(&bind.point)
                        {
                            let point = bind.point as u8;
                            instance.rotations.remove(&point);
                            if let Some(anchor) =
                                Point::attached(bind.attach_type, bind.handle, bind.fallback)
                            {
                                instance.points.insert(point, anchor);
                            } else {
                                instance.points.remove(&point);
                            }
                            if point == 0 {
                                instance.world_origin = false;
                            }
                        }
                    }
                    11 => {
                        if let Some(state) = &packet.visibility {
                            instance.visible = state.draw;
                        }
                    }
                    27 => {
                        if let Some(update) = &packet.transform
                            && (0..64).contains(&update.point)
                        {
                            let point = update.point as u8;
                            if let Some(origin) = update.position.and_then(position) {
                                instance.points.insert(point, Point::World(origin));
                            }
                            if let Some(q) = &update.orientation {
                                let q = Quat::from_xyzw(q.x(), q.y(), q.z(), q.w());
                                let length = q.length_squared();
                                if length.is_finite() && length > f32::MIN_POSITIVE {
                                    instance.rotations.insert(point, q.normalize());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn stop_matching(&mut self, immediate: bool, matches: impl Fn(&Instance) -> bool) {
        for instance in self.indexed.values_mut().chain(&mut self.detached) {
            if matches(instance) {
                instance.stop(immediate);
            }
        }
    }

    pub(super) fn entity_deleted(&mut self, index: i32) {
        self.stop_matching(false, |instance| {
            instance.owner.and_then(entity_index) == Some(index)
                || instance
                    .points
                    .values()
                    .any(|point| point.handle().and_then(entity_index) == Some(index))
        });
    }

    pub(super) fn sample(
        &mut self,
        tick: i32,
        mut origin: impl FnMut(u32) -> Option<[f32; 3]>,
        output: &mut Vec<ParticleCue>,
    ) {
        if self.indexed.is_empty() && self.detached.is_empty() {
            return;
        }
        let mut resolved = HashMap::new();
        let mut cached = |handle| *resolved.entry(handle).or_insert_with(|| origin(handle));
        self.indexed.retain(|_, instance| {
            instance.advance(tick, &mut cached, output);
            !instance.layers.is_empty()
        });
        self.detached.retain_mut(|instance| {
            instance.advance(tick, &mut cached, output);
            !instance.layers.is_empty()
        });
    }
}
