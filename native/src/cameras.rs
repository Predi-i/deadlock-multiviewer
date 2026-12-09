use crate::{
    SLOT_COUNT,
    director::Director,
    match_state::pose::{Pose, pose},
    scene::map::MidtownReady,
    spatial::{aim, world},
};
use bevy::{
    anti_alias::fxaa::Fxaa,
    camera::{RenderTarget, visibility::RenderLayers},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter},
    prelude::*,
    render::{
        render_resource::TextureFormat,
        view::{Hdr, NoIndirectDrawing},
    },
};

mod shoulder;
#[cfg(test)]
mod tests;

pub(crate) const ATLAS_TILE_W: u32 = 640;
pub(crate) const ATLAS_TILE_H: u32 = 400;
pub(crate) const ATLAS_COLS: u32 = 4;
pub(crate) const ATLAS_ROWS: u32 = 3;

#[derive(Resource)]
pub(crate) struct GridAtlasTarget {
    pub(crate) image: Handle<Image>,
}

#[derive(Component, Default)]
pub(crate) struct AtlasSlotActive(pub(crate) bool);

#[derive(Component)]
pub(crate) struct Preview {
    pub(crate) slot: Option<usize>,
}

#[derive(Clone, Copy)]
struct CameraRig {
    dist: f32,
    shoulder_sign: f32,
    shoulder_timer: f32,
    aim_dir: Vec3,
    following: Option<usize>,
    dead_camera: Option<(DeadView, Transform)>,
}

#[derive(Clone, Copy, PartialEq)]
enum DeadView {
    Body { position: Vec3, yaw: f32 },
    Base(u8),
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            dist: 2.0,
            shoulder_sign: 1.0,
            shoulder_timer: 0.0,
            aim_dir: Vec3::Z,
            following: None,
            dead_camera: None,
        }
    }
}

#[derive(Resource)]
pub(crate) struct CameraRigs([CameraRig; SLOT_COUNT + 1]);

impl Default for CameraRigs {
    fn default() -> Self {
        Self([CameraRig::default(); SLOT_COUNT + 1])
    }
}

pub(crate) fn spawn(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    preview_distance: f32,
) -> (Handle<Image>, Handle<Image>) {
    commands.insert_resource(CameraRigs::default());
    let atlas = images.add(Image::new_target_texture(
        ATLAS_TILE_W * ATLAS_COLS,
        ATLAS_TILE_H * ATLAS_ROWS,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    commands.insert_resource(GridAtlasTarget {
        image: atlas.clone(),
    });
    for slot in 0..SLOT_COUNT {
        create_grid_slot(commands, slot, preview_distance);
    }
    let focus = create_focus_camera(commands, images);
    (atlas, focus)
}

fn create_grid_slot(commands: &mut Commands, slot: usize, preview_distance: f32) {
    let fov_deg: f32 = 67.0;
    let aspect_ratio = ATLAS_TILE_W as f32 / ATLAS_TILE_H as f32;
    commands.spawn((
        Preview { slot: Some(slot) },
        AtlasSlotActive(false),
        Camera3d::default(),
        Camera {
            order: -1,
            is_active: false,
            ..default()
        },
        preview_layers(Some(slot), false),
        Projection::Perspective(PerspectiveProjection {
            fov: fov_deg.to_radians(),
            aspect_ratio,
            near: 0.1,
            far: preview_distance,
            ..default()
        }),
        Msaa::Off,
        Tonemapping::None,
        DebandDither::Disabled,
        NoIndirectDrawing,
    ));
}

fn create_focus_camera(commands: &mut Commands, images: &mut Assets<Image>) -> Handle<Image> {
    let (width, height) = (1280, 720);
    let image = images.add(Image::new_target_texture(
        width,
        height,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let distance = 180.;
    let fov_deg: f32 = 63.0;
    let aspect_ratio = width as f32 / height as f32;
    commands.spawn((
        Preview { slot: None },
        AtlasSlotActive(false),
        Camera3d::default(),
        Camera {
            order: -1,
            is_active: false,
            clear_color: ClearColorConfig::Custom(Color::srgb(0.06, 0.09, 0.145)),
            ..default()
        },
        RenderTarget::Image(image.clone().into()),
        preview_layers(None, false),
        Projection::Perspective(PerspectiveProjection {
            fov: fov_deg.to_radians(),
            aspect_ratio,
            near: 0.1,
            far: distance,
            ..default()
        }),
        Msaa::Off,
        DistanceFog {
            color: Color::srgb(0.085, 0.115, 0.165),
            falloff: FogFalloff::Linear {
                start: distance * 0.62,
                end: distance * 0.98,
            },
            ..default()
        },
        NoIndirectDrawing,
        Hdr,
        Tonemapping::AcesFitted,
        Bloom {
            intensity: 0.12,
            low_frequency_boost: 0.28,
            low_frequency_boost_curvature: 0.75,
            high_pass_frequency: 1.0,
            prefilter: BloomPrefilter {
                threshold: 1.25,
                threshold_softness: 0.40,
            },
            composite_mode: BloomCompositeMode::EnergyConserving,
            ..default()
        },
        Fxaa::default(),
        DebandDither::Disabled,
    ));
    image
}

fn preview_layers(own_slot: Option<usize>, hide_hero: bool) -> RenderLayers {
    let active = (0..=2 * SLOT_COUNT).filter(|layer| {
        own_slot.is_none_or(|slot| {
            *layer != slot + 1 + SLOT_COUNT && (!hide_hero || *layer != slot + 1)
        })
    });
    active.fold(RenderLayers::none(), |layers, layer| layers.with(layer))
}

fn respawn_camera(team: u8, clip: &crate::camera_clip::CameraClip) -> Transform {
    // Middle of each six-point info_team_spawn group in Midtown's default_ents lump.
    let (position, yaw) = if team == 2 {
        ([-1280., -10016., 1230.73], 90.)
    } else {
        ([1280., 10208., 1218.], 270.)
    };
    let target = world(position) + Vec3::Y * 0.32;
    let forward = aim(0., yaw);
    let location = clip.camera_position(target, target - forward * 3.8 + Vec3::Y * 2.35);
    Transform::from_translation(location).looking_at(target + forward, Vec3::Y)
}

fn death_camera(position: Vec3, yaw: f32, clip: &crate::camera_clip::CameraClip) -> Transform {
    let target = position + Vec3::Y * 0.27;
    let forward = aim(0., yaw);
    let back = -forward * 2.25 + Vec3::Y * 1.35;
    let side = forward.cross(Vec3::Y) * 0.9;
    let first = clip.camera_position(target, target + back + side);
    let second = clip.camera_position(target, target + back - side);
    let location = if first.distance_squared(target) >= second.distance_squared(target) {
        first
    } else {
        second
    };
    Transform::from_translation(location).looking_at(target, Vec3::Y)
}

pub(crate) fn update_cameras(
    director: Res<Director>,
    grid_atlas: Option<Res<GridAtlasTarget>>,
    map: Res<MidtownReady>,
    time: Res<Time<Real>>,
    clip: Res<crate::camera_clip::CameraClip>,
    tracks: Res<crate::ziplines::Tracks>,
    mut rigs: ResMut<CameraRigs>,
    mut previews: Query<(
        &mut Preview,
        &mut Camera,
        &mut Transform,
        &mut RenderLayers,
        Option<&mut AtlasSlotActive>,
    )>,
) {
    let use_atlas = grid_atlas.is_some() && !director.focus;
    if !map.ready() {
        for (_, mut camera, _, _, atlas_slot) in &mut previews {
            camera.is_active = false;
            if let Some(mut s) = atlas_slot {
                s.0 = false;
            }
        }
        return;
    }
    let dt = time.delta_secs().clamp(0.0001, 0.1);
    for (preview, mut camera, mut transform, mut layers, atlas_slot) in &mut previews {
        let set_active = |active: bool| {
            if use_atlas && preview.slot.is_some() {
                camera.is_active = false;
                if let Some(mut s) = atlas_slot {
                    s.0 = active;
                }
            } else {
                camera.is_active = active;
                if let Some(mut s) = atlas_slot {
                    s.0 = false;
                }
            }
        };
        let (slot, rig_idx, is_grid) = match preview.slot {
            Some(pool_slot) if !director.focus => (pool_slot, pool_slot, true),
            None if director.focus => (director.selected, SLOT_COUNT, false),
            _ => {
                set_active(false);
                continue;
            }
        };
        let Some(own_player) = director.timeline.shown[slot].as_ref() else {
            set_active(false);
            continue;
        };
        let rig = &mut rigs.0[rig_idx];
        if !own_player.alive() {
            rig.following = None;
            set_active(true);
            layers.set_if_neq(preview_layers(Some(slot), false));
            let view = director.timeline.corpse(slot).map_or(
                DeadView::Base(own_player.team),
                |(dead, _)| DeadView::Body {
                    position: world(dead.position),
                    yaw: dead.yaw,
                },
            );
            let camera_pose = match rig.dead_camera {
                Some((previous, pose)) if previous == view => pose,
                _ => match view {
                    DeadView::Base(team) => respawn_camera(team, &clip),
                    DeadView::Body { position, yaw } => death_camera(position, yaw, &clip),
                },
            };
            rig.dead_camera = Some((view, camera_pose));
            transform.set_if_neq(camera_pose);
            continue;
        }
        let Some(Pose {
            position,
            pitch,
            yaw,
            flags,
            ..
        }) = pose(&director.timeline, slot)
        else {
            set_active(false);
            continue;
        };
        set_active(true);
        let raw_forward = aim(pitch, yaw);
        if rig.following != Some(slot) {
            *rig = CameraRig::default();
            rig.aim_dir = raw_forward;
            rig.dist = if is_grid { 2.05 } else { 1.45 };
            rig.following = Some(slot);
        } else {
            rig.aim_dir = rig
                .aim_dir
                .lerp(raw_forward, 1. - (-26. * dt).exp())
                .normalize_or(raw_forward);
        }
        let forward = rig.aim_dir;
        let flat_forward = Vec3::new(forward.x, 0., forward.z).normalize_or(Vec3::Z);
        let right = flat_forward.cross(Vec3::Y);
        let eye = position + Vec3::Y * 0.72;
        let (back_dist, up_offset, shoulder_offset, look_ahead) = if is_grid {
            // Elevate the smaller tiles to keep movement and nearby players visible.
            (1.90, 0.78, 0.19_f32, 3.65)
        } else {
            (1.45, 0.38, 0.24, 6.0)
        };
        let (up_offset, shoulder_offset) = if flags.ziplining && tracks.near_cable(position) {
            (up_offset * 0.48, shoulder_offset.max(0.52))
        } else {
            (up_offset, shoulder_offset)
        };
        let camera_back = flat_forward.lerp(forward, 0.4).normalize() * back_dist;
        let shoulder = right * (shoulder_offset * rig.shoulder_sign);
        let raised = eye - camera_back + Vec3::Y * up_offset;
        let primary = raised + shoulder;
        let alternate = raised - shoulder;
        let primary_pos = clip.camera_position(eye, primary);
        let primary_dist = primary_pos.distance(eye);
        let mut chosen = primary_pos;
        if primary_dist < 1.15 {
            let alt_pos = clip.camera_position(eye, alternate);
            let alt_dist = alt_pos.distance(eye);
            if alt_dist > primary_dist + 0.35 {
                rig.shoulder_timer += dt;
                if rig.shoulder_timer >= 0.35 {
                    rig.shoulder_sign = -rig.shoulder_sign;
                    rig.shoulder_timer = 0.;
                }
            } else {
                rig.shoulder_timer = (rig.shoulder_timer - dt * 2.0).max(0.);
            }
            if alt_dist > primary_dist + 0.45 && primary_dist < 0.85 {
                chosen = alt_pos;
            }
        } else {
            rig.shoulder_timer = (rig.shoulder_timer - dt * 2.0).max(0.);
        }
        let target_dist = chosen.distance(eye);
        if target_dist < rig.dist {
            // Pull in immediately on wall collision.
            rig.dist = target_dist;
        } else {
            // Ease back out smoothly so doorways/pillars don't snap.
            rig.dist += (target_dist - rig.dist) * (1. - (-7.5 * dt).exp());
        }
        let dir_to_cam = (chosen - eye).normalize_or(-forward);
        // Ease all the way to the eye in tight spaces without escaping the collision ray.
        let near_eye = (rig.dist / 0.85).clamp(0., 1.);
        chosen = eye + dir_to_cam * (rig.dist * near_eye * near_eye * (3. - 2. * near_eye));
        let use_eye = rig.dist < 0.55;
        if use_eye
            && let Some(location) =
                shoulder::close_shoulder(&clip, eye, flat_forward, right, rig.shoulder_sign)
        {
            let target = eye - Vec3::Y * 0.25 + forward * 0.22;
            *transform = Transform::from_translation(location).looking_at(target, Vec3::Y);
            layers.set_if_neq(preview_layers(Some(slot), false));
            continue;
        }
        layers.set_if_neq(preview_layers(Some(slot), use_eye));
        let look_ahead = look_ahead * flat_forward.dot(forward).max(0.35);
        let focus_point = if is_grid {
            eye + forward * look_ahead - Vec3::Y * 0.14
        } else {
            eye + forward * look_ahead
        };
        *transform = Transform::from_translation(chosen).looking_at(focus_point, Vec3::Y);
    }
}
