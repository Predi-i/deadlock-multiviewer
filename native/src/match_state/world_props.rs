use bevy::prelude::*;

use super::Timeline;
use crate::spatial::{model_rotation, world};

#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldProp {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) visible_since: i32,
    pub(crate) model: u64,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: Option<[f32; 3]>,
    pub(crate) scale: f32,
    #[allow(dead_code)]
    pub(crate) team: u8,
    pub(crate) render_color: [u8; 4],
    pub(crate) translucent: bool,
    pub(crate) mesh_group_mask: u64,
}

impl WorldProp {
    fn interpolate(&self, next: &[Self], blend: f32) -> (Vec3, Quat, f32) {
        let position = world(self.position);
        let rotation = model_rotation(self.rotation.unwrap_or_default());
        let Some(next) = next
            .binary_search_by_key(&self.entity_index, |sample| sample.entity_index)
            .ok()
            .map(|index| &next[index])
            .filter(|next| {
                next.serial == self.serial
                    && next.visible_since == self.visible_since
                    && next.model == self.model
            })
        else {
            return (position, rotation, self.scale);
        };
        let next_rotation = next.rotation.map_or(rotation, model_rotation);
        let scale = self.scale + (next.scale - self.scale) * blend;
        (
            position.lerp(world(next.position), blend),
            rotation.slerp(next_rotation, blend),
            scale,
        )
    }
}

impl Timeline {
    pub(crate) fn world_prop_poses(&self) -> impl Iterator<Item = (WorldProp, Vec3, Quat, f32)> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick)
            .map_or(&[][..], |frame| frame.world_props.as_slice());
        let blend = self.blend();
        self.world_props.iter().map(move |&prop| {
            let (position, rotation, scale) = prop.interpolate(next, blend);
            (prop, position, rotation, scale)
        })
    }
}
