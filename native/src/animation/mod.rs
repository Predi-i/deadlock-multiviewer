pub(crate) mod ag2;
mod blend;
mod clips;
mod gait;
mod layers;
mod overlay;
mod playback;
mod stride;
mod update;

use self::gait::Gait;
use crate::{cameras, scene::effects};
use bevy::{
    ecs::{schedule::ScheduleConfigs, system::ScheduleSystem},
    gltf::Gltf,
    prelude::*,
};
pub(crate) use clips::HeroStances;

fn with_current_tile_cadence<M>(
    system: impl IntoScheduleConfigs<ScheduleSystem, M>,
) -> ScheduleConfigs<ScheduleSystem> {
    // Cameras advance the tile mask. Evaluate now so it matches the mask used by PostUpdate
    // pose application and render extraction, not the previous Balanced/Low group.
    system
        .after(cameras::update_cameras)
        .before(effects::update_effects)
}

pub(crate) fn register(app: &mut App) {
    app.insert_resource(ag2::Ag2Runtime::init())
        .add_systems(Update, with_current_tile_cadence(update::animate))
        .add_systems(
            PostUpdate,
            (
                layers::restore_aim_layer.before(bevy::app::AnimationSystems),
                update::apply_ag2_poses
                    .after(bevy::app::AnimationSystems)
                    .before(layers::apply_aim_layer)
                    .before(bevy::transform::TransformSystems::Propagate),
                layers::apply_aim_layer
                    .after(bevy::app::AnimationSystems)
                    .before(bevy::transform::TransformSystems::Propagate),
            ),
        );
}

#[cfg(test)]
mod cadence_tests {
    use super::*;
    use crate::{
        camera_clip::CameraClip,
        cameras::{CameraRigs, GridAtlasTarget},
        director::Director,
        perf::{ALL_SLOTS_MASK, PerformanceSettings, TileCadence},
        scene::map::MidtownReady,
        ziplines::Tracks,
    };

    #[derive(Resource, Default)]
    struct ObservedMasks {
        evaluated: u16,
        applied: u16,
    }

    fn observe_evaluation(perf: Res<PerformanceSettings>, mut observed: ResMut<ObservedMasks>) {
        observed.evaluated = perf.dirty_slot_mask();
    }

    fn observe_application(perf: Res<PerformanceSettings>, mut observed: ResMut<ObservedMasks>) {
        observed.applied = perf.dirty_slot_mask();
    }

    #[test]
    fn pose_evaluation_and_application_share_current_tile_mask() {
        for cadence in [TileCadence::Balanced, TileCadence::Low] {
            let mut app = App::new();
            app.insert_resource(Director::new(
                "__cadence_test_no_assets__".into(),
                Vec::new(),
                None,
            ))
            .insert_resource(PerformanceSettings::new(Some(60), cadence))
            .insert_resource(MidtownReady::ready_for_camera_test())
            .insert_resource(GridAtlasTarget {
                image: Handle::default(),
                tile_size: UVec2::new(384, 240),
            })
            .init_resource::<Time<Real>>()
            .init_resource::<CameraClip>()
            .init_resource::<Tracks>()
            .init_resource::<CameraRigs>()
            .init_resource::<ObservedMasks>()
            .add_systems(
                Update,
                (cameras::update_cameras, effects::update_effects).chain(),
            )
            .add_systems(Update, with_current_tile_cadence(observe_evaluation))
            .add_systems(PostUpdate, observe_application);

            for frame in 0..16 {
                if frame == 10 {
                    app.world_mut()
                        .resource_mut::<PerformanceSettings>()
                        .request_full_refresh();
                }
                app.update();
                let expected = if frame < 4 || (10..12).contains(&frame) {
                    ALL_SLOTS_MASK
                } else {
                    cadence.dirty_mask_for_frame(frame)
                };
                let observed = app.world().resource::<ObservedMasks>();
                assert_eq!(
                    (observed.evaluated, observed.applied),
                    (expected, expected),
                    "{cadence:?} frame {frame}"
                );
            }
        }
    }
}

pub(crate) const SOURCE_INCHES_PER_METER: f32 = 1. / 0.0254;

struct AimBoneChain {
    bone: Entity,
    ancestors: Vec<Entity>,
    weight: f32,
    animated_rotation: Option<Quat>,
}

#[derive(Component)]
pub(crate) struct Motion {
    model: Handle<Gltf>,
    hero: u32,
    velocity: Vec3,
    gait: Gait,
    rig: Option<Entity>,
    pose_blend: blend::PoseBlend,
    weapon_blend: blend::PoseBlend,
    pose_clock: Option<f64>,
    stride_phase: f32,
    aim_weight: f32,
    aim_bones: Vec<AimBoneChain>,
    muzzle: Option<Entity>,
    pose_joints: [Option<Entity>; 4],
    hands: Vec<Vec<Entity>>,
    cable_grip: Option<Vec3>,
    cable_offset: Vec3,
    cable_blend: f32,
    pose_height: f32,
    aim_yaw_offset: f32,
    aim_pitch: f32,
    motion_yaw: f32,
    lean_angles: Vec2,
    base_scale: Vec3,
    pub(crate) ag2_driven: bool,
    pub(crate) ag2_slot: usize,
}

impl Motion {
    pub(crate) fn new(model: Handle<Gltf>, hero: u32, base_scale: Vec3) -> Self {
        Self {
            model,
            hero,
            velocity: Vec3::ZERO,
            gait: Gait::Idle,
            rig: None,
            pose_blend: blend::PoseBlend::default(),
            weapon_blend: blend::PoseBlend::default(),
            pose_clock: None,
            stride_phase: 0.,
            aim_weight: 1.,
            aim_bones: Vec::new(),
            muzzle: None,
            pose_joints: [None; 4],
            hands: Vec::new(),
            cable_grip: None,
            cable_offset: Vec3::ZERO,
            cable_blend: 0.,
            pose_height: 0.,
            aim_yaw_offset: 0.,
            aim_pitch: 0.,
            motion_yaw: 0.,
            lean_angles: Vec2::ZERO,
            base_scale,
            ag2_driven: false,
            ag2_slot: 0,
        }
    }

    pub(crate) fn ready(&self, assets: &AssetServer) -> bool {
        self.rig.is_some() && assets.is_loaded_with_dependencies(self.model.id())
    }

    pub(crate) fn riding(&self) -> bool {
        self.gait.is_zipline()
    }

    pub(crate) fn muzzle(&self) -> Option<Entity> {
        self.muzzle
    }

    pub(crate) fn pose_joints(&self) -> [Option<Entity>; 4] {
        self.pose_joints
    }

    pub(crate) fn right_hand(&self) -> Option<Entity> {
        self.pose_joints[1]
    }
}
