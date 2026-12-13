use bevy::prelude::*;

use super::Timeline;
use crate::spatial::model_rotation;

// Reserved for projected single-tracer ability bullets, above all 14-bit network edicts.
pub(crate) const ABILITY_BULLET_INDICES: std::ops::Range<i32> = 0x4000..0x4040;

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
    pub(crate) radius: Option<f32>,
    pub(crate) width: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectileKey((i32, u32), i32, ProjectileAppearance);

#[derive(Clone, Copy)]
pub(crate) struct ProjectilePose {
    pub(crate) source_position: [f32; 3],
    start_angles: [f32; 3],
    end_angles: Option<[f32; 3]>,
    blend: f32,
}

impl ProjectilePose {
    pub(crate) fn model_rotation(self) -> Quat {
        self.rotation(model_rotation)
    }

    pub(crate) fn source_rotation(self) -> Quat {
        self.rotation(|[pitch, yaw, roll]| {
            Quat::from_euler(
                EulerRot::ZYX,
                yaw.to_radians(),
                pitch.to_radians(),
                roll.to_radians(),
            )
        })
    }

    fn rotation(self, convert: impl Fn([f32; 3]) -> Quat) -> Quat {
        let start = convert(self.start_angles);
        match self.end_angles {
            Some(end) if end != self.start_angles && self.blend > 0.0 => {
                start.slerp(convert(end), self.blend)
            }
            _ => start,
        }
    }
}

impl Projectile {
    pub(crate) fn identity(&self) -> (i32, u32) {
        (self.entity_index, self.serial)
    }

    fn interpolate(&self, next: &[Self], blend: f32) -> ProjectilePose {
        let mut pose = ProjectilePose {
            source_position: self.position,
            start_angles: self.rotation.unwrap_or_default(),
            end_angles: None,
            blend,
        };
        if let Some(next) = next
            .binary_search_by_key(&self.entity_index, |sample| sample.entity_index)
            .ok()
            .map(|index| &next[index])
            .filter(|next| {
                next.identity() == self.identity()
                    && next.visible_since == self.visible_since
                    && next.appearance == self.appearance
            })
        {
            pose.source_position = Vec3::from_array(self.position)
                .lerp(Vec3::from_array(next.position), blend)
                .to_array();
            pose.end_angles = next.rotation;
        }
        pose
    }
}

impl Timeline {
    pub(crate) fn upcoming_projectile_appearances(
        &self,
    ) -> impl Iterator<Item = ProjectileAppearance> + '_ {
        self.upcoming_frames()
            .flat_map(|frame| frame.projectiles.iter().map(|sample| sample.appearance))
    }

    pub(crate) fn projectile_keys(&self) -> impl Iterator<Item = ProjectileKey> + '_ {
        self.projectiles
            .iter()
            .map(|p| ProjectileKey(p.identity(), p.visible_since, p.appearance))
    }

    pub(crate) fn projectile_poses(&self) -> impl Iterator<Item = (Projectile, ProjectilePose)> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick)
            .map_or(&[][..], |frame| frame.projectiles.as_slice());
        let blend = self.blend();
        self.projectiles
            .iter()
            .map(move |&projectile| (projectile, projectile.interpolate(next, blend)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projectile_trail_and_model_follow_shortest_turn_over_yaw_wrap() {
        let start = Projectile {
            entity_index: 19,
            serial: 5,
            visible_since: 10,
            appearance: ProjectileAppearance::default(),
            position: [10., 0., 0.],
            rotation: Some([0., 170., 0.]),
            scale: None,
            radius: None,
            width: None,
        };
        let turned = Projectile {
            position: [20., 0., 0.],
            rotation: Some([0., -170., 0.]),
            ..start
        };
        let middle = start.interpolate(&[turned], 0.5);
        assert_eq!(middle.source_position, [15., 0., 0.]);
        assert!((middle.source_rotation() * Vec3::X + Vec3::X).length() < 1e-5);
        assert!(
            middle
                .model_rotation()
                .dot(model_rotation([0., 180., 0.]))
                .abs()
                > 1.0 - 1e-5
        );
        let reentered = Projectile {
            visible_since: 11,
            ..turned
        };
        let no_blend = start.interpolate(&[reentered], 0.5);
        assert_eq!(no_blend.source_position, start.position);
        assert!(
            no_blend.source_rotation().dot(middle.source_rotation()).abs() < 0.999
        );
    }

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
            radius: None,
            width: None,
        };
        let end = Projectile {
            position: [20., 0., 0.],
            ..start
        };
        assert_eq!(start.interpolate(&[end], 0.5).source_position, [15., 0., 0.]);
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
                start.interpolate(&[unrelated], 0.5).source_position,
                start.position
            );
        }
        assert_eq!(start.interpolate(&[], 0.5).source_position, start.position);
    }
}
