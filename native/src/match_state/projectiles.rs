use bevy::prelude::*;

use super::Timeline;
use crate::spatial::{model_rotation, world};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ProjectileAppearance {
    pub(crate) model: Option<u64>,
    pub(crate) particle: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Projectile {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) visible_since: i32,
    pub(crate) appearance: ProjectileAppearance,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: Option<[f32; 3]>,
    pub(crate) scale: Option<f32>,
}

impl Projectile {
    pub(crate) fn identity(&self) -> (i32, u32) {
        (self.entity_index, self.serial)
    }

    fn interpolate(&self, next: &[Self], blend: f32) -> (Vec3, Quat) {
        let position = world(self.position);
        let rotation = model_rotation(self.rotation.unwrap_or_default());
        let Some(next) = next
            .binary_search_by_key(&self.entity_index, |sample| sample.entity_index)
            .ok()
            .map(|index| &next[index])
            .filter(|next| {
                next.serial == self.serial
                    && next.visible_since == self.visible_since
                    && next.appearance == self.appearance
            })
        else {
            return (position, rotation);
        };
        let next_rotation = next.rotation.map_or(rotation, model_rotation);
        (
            position.lerp(world(next.position), blend),
            rotation.slerp(next_rotation, blend),
        )
    }
}

impl Timeline {
    pub(crate) fn upcoming_projectile_appearances(
        &self,
    ) -> impl Iterator<Item = ProjectileAppearance> + '_ {
        self.upcoming_frames()
            .flat_map(|frame| frame.projectiles.iter().map(|sample| sample.appearance))
    }

    pub(crate) fn projectile_poses(&self) -> impl Iterator<Item = (Projectile, Vec3, Quat)> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick)
            .map_or(&[][..], |frame| frame.projectiles.as_slice());
        let blend = self.blend();
        self.projectiles.iter().map(move |&projectile| {
            let (position, rotation) = projectile.interpolate(next, blend);
            (projectile, position, rotation)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_stays_within_the_same_visible_instance_and_appearance() {
        let start = Projectile {
            entity_index: 19,
            serial: 5,
            visible_since: 10,
            appearance: ProjectileAppearance {
                model: Some(1),
                particle: None,
            },
            position: [10., 0., 0.],
            rotation: None,
            scale: Some(1.),
        };
        let end = Projectile {
            position: [20., 0., 0.],
            ..start
        };
        assert_eq!(start.interpolate(&[end], 0.5).0, world([15., 0., 0.]));
        for unrelated in [
            Projectile { serial: 6, ..end },
            Projectile {
                visible_since: 11,
                ..end
            },
            Projectile {
                appearance: ProjectileAppearance::default(),
                ..end
            },
        ] {
            assert_eq!(
                start.interpolate(&[unrelated], 0.5).0,
                world(start.position)
            );
        }
        assert_eq!(start.interpolate(&[], 0.5).0, world(start.position));
    }
}
