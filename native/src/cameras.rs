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

mod profiles;
mod shoulder;
#[cfg(test)]
mod tests;

/// One independent 4 Hz observation, as in the DLNS native probe. Never feed
/// the render rig's history (or the operator's current POV) into the forecast.
pub(crate) fn dlns_pose(
    player: &crate::match_state::Player,
    clip: &crate::camera_clip::CameraClip,
) -> Option<(Vec3, Vec3)> {
    let offsets = profiles::for_hero(player.hero)?.offsets(
        player.flags.ducked,
        player.animation.zoomed,
        player.flags.ziplining,
    );
    let forward = aim(player.pitch, player.yaw);
    let right = forward.cross(Vec3::Y).normalize_or_zero();
    let base = world(player.position);
    let eye = base + Vec3::Y * offsets.height;
    let target = eye - forward * offsets.back + right * offsets.right;
    let chest = base + Vec3::Y * 0.52;
    let pose = shoulder::follow(clip, None, eye, target, chest, 0.25).frame(forward, chest);
    Some((pose.translation, *pose.forward()))
}

pub(crate) const ATLAS_TILE_W: u32 = 640;
pub(crate) const ATLAS_TILE_H: u32 = 400;
pub(crate) const ATLAS_COLS: u32 = 4;
pub(crate) const ATLAS_ROWS: u32 = 3;

/// Picks the smallest lossless 16:10 tile tier (exact multiples of 64x16 so 1/4 & 1/8 bloom
/// remain tile-border-aligned) that is >= the on-screen tile width, capped by `max_tile`.
pub(crate) fn select_atlas_tile_size_for(tile_pixel_width: f32, max_tile: UVec2) -> UVec2 {
    let tier = if tile_pixel_width <= 0.0 {
        UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H)
    } else if tile_pixel_width <= 256.0 {
        UVec2::new(256, 160)
    } else if tile_pixel_width <= 320.0 {
        UVec2::new(320, 200)
    } else if tile_pixel_width <= 384.0 {
        UVec2::new(384, 240)
    } else if tile_pixel_width <= 448.0 {
        UVec2::new(448, 280)
    } else if tile_pixel_width <= 512.0 {
        UVec2::new(512, 320)
    } else {
        UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H)
    };
    if tier.x > max_tile.x { max_tile } else { tier }
}

pub(crate) fn select_atlas_tile_size(tile_pixel_width: f32) -> UVec2 {
    select_atlas_tile_size_for(tile_pixel_width, UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H))
}

#[derive(Resource)]
pub(crate) struct GridAtlasTarget {
    pub(crate) image: Handle<Image>,
    pub(crate) tile_size: UVec2,
}

#[derive(Component, Default)]
pub(crate) struct AtlasSlotActive(pub(crate) bool);

#[derive(Component)]
pub(crate) struct Preview {
    pub(crate) slot: Option<usize>,
}

#[derive(Clone)]
struct CameraRig {
    last_position: Vec3,
    boom: Option<shoulder::Boom>,
    aim_dir: Vec3,
    following: Option<(usize, i32, u32, Option<u32>, Option<u32>)>,
    owner: Option<(i32, u8, String)>,
    profile: Option<profiles::Profile>,
    offsets: profiles::OffsetMotion,
    dead_camera: Option<(DeadView, Transform)>,
}

#[derive(Clone, Copy, PartialEq)]
enum DeadView {
    // A fully enclosed body falls back to the selected team's base.
    Body { position: Vec3, yaw: f32, team: u8 },
    Base(u8),
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            last_position: Vec3::ZERO,
            boom: None,
            aim_dir: Vec3::Z,
            following: None,
            owner: None,
            profile: None,
            offsets: default(),
            dead_camera: None,
        }
    }
}

#[derive(Clone, Copy)]
struct Presentation {
    epoch: u64,
    match_id: Option<u64>,
    source: crate::match_state::Source,
    focus: bool,
    clock: f64,
    tick: Option<i32>,
}

impl Presentation {
    fn cuts_from(self, last: Self) -> bool {
        // Match pose_elapsed's continuous playback window. Sparse snapshots
        // can span more ticks than a display frame: apply AG2's seek guard to
        // the latched tick separately. Repeating either value is not a cut.
        let elapsed = (self.clock - last.clock) / crate::TICKS_PER_SECOND;
        let seek = match (last.tick, self.tick) {
            (Some(a), Some(b)) => !(0..=128).contains(&b.saturating_sub(a)),
            (None, None) => false,
            _ => true,
        };
        self.epoch != last.epoch
            || self.match_id != last.match_id
            || self.source != last.source
            || self.focus != last.focus
            || !(0. ..=0.25).contains(&elapsed)
            || seek
    }
}

#[derive(Resource, Default)]
pub(crate) struct CameraRigs([CameraRig; SLOT_COUNT + 1], Option<Presentation>);

pub(crate) fn spawn(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    preview_distance: f32,
    focus_mode: bool,
) -> (Handle<Image>, Handle<Image>) {
    commands.insert_resource(CameraRigs::default());
    let atlas = if focus_mode {
        Handle::default()
    } else {
        let img = images.add(Image::new_target_texture(
            ATLAS_TILE_W * ATLAS_COLS,
            ATLAS_TILE_H * ATLAS_ROWS,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        commands.insert_resource(GridAtlasTarget {
            image: img.clone(),
            tile_size: UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H),
        });
        for slot in 0..SLOT_COUNT {
            create_grid_slot(commands, slot, preview_distance);
        }
        img
    };
    let focus = if focus_mode {
        create_focus_camera(commands, images)
    } else {
        Handle::default()
    };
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
        // The atlas renders this inactive camera, not Bevy's primary window.
        RenderTarget::None {
            size: UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H),
        },
        preview_layers(Some(slot), false),
        Projection::Perspective(PerspectiveProjection {
            fov: fov_deg.to_radians(),
            aspect_ratio,
            near: shoulder::NEAR,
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
            near: shoulder::NEAR,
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
    let location = clip.stop(target, target - forward * 3.8 + Vec3::Y * 2.35, shoulder::HULL);
    Transform::from_translation(location).looking_at(target + forward, Vec3::Y)
}

fn death_camera(
    position: Vec3,
    yaw: f32,
    clip: &crate::camera_clip::CameraClip,
) -> Option<Transform> {
    let target = position + Vec3::Y * 0.27;
    let forward = aim(0., yaw);
    if !target.is_finite() || !forward.is_finite() {
        return None;
    }
    let back = -forward * 2.25 + Vec3::Y * 1.35;
    let side = forward.cross(Vec3::Y) * 0.9;
    let shoulders = [target + back + side, target + back - side];
    let [first, second] = shoulders.map(|desired| clip.stop(target, desired, shoulder::HULL));
    let preferred = if first.distance_squared(target) >= second.distance_squared(target) {
        first
    } else {
        second
    };
    let min_distance_sq = shoulder::NEAR * shoulder::NEAR;
    let location = if preferred.distance_squared(target) > min_distance_sq {
        preferred
    } else {
        // Both straight shoulders can collapse when the corpse target starts
        // inside the clearance padding. Recover a part of the authored arm
        // along the contact rather than shrinking the near-plane hull.
        let mut best: Option<(Vec3, f32)> = None;
        for desired in shoulders {
            let alternative = clip.slide(target, desired, shoulder::HULL);
            let d2 = alternative.distance_squared(target);
            let bound = desired.distance(target) + shoulder::HULL;
            if d2 > min_distance_sq
                && d2 <= bound * bound
                && best.is_none_or(|(_, previous)| d2 > previous)
                && clip.has_camera_clearance(alternative, shoulder::HULL)
            {
                best = Some((alternative, d2));
            }
        }
        best?.0
    };
    Some(Transform::from_translation(location).looking_at(target, Vec3::Y))
}

fn dead_view_camera(view: DeadView, clip: &crate::camera_clip::CameraClip) -> Option<Transform> {
    let pose = match view {
        DeadView::Base(team) => respawn_camera(team, clip),
        DeadView::Body { position, yaw, team } => match death_camera(position, yaw, clip) {
            Some(pose) => pose,
            None => {
                let base = respawn_camera(team, clip);
                if !clip.has_camera_clearance(base.translation, shoulder::HULL) {
                    return None;
                }
                base
            }
        },
    };
    (pose.translation.is_finite() && pose.rotation.is_finite()).then_some(pose)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn update_cameras(
    director: Res<Director>,
    mut perf: Option<ResMut<crate::perf::PerformanceSettings>>,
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
    let _timing_scope = crate::perf::Phase::Cameras.enter();
    let use_atlas = grid_atlas.is_some() && !director.focus;
    if let Some(perf) = perf.as_deref_mut() {
        perf.advance_cadence(!use_atlas || !map.ready());
    }
    if !map.ready() {
        for rig in &mut rigs.0 {
            rig.following = None;
        }
        for (_, mut camera, _, _, atlas_slot) in &mut previews {
            if camera.is_active {
                camera.is_active = false;
            }
            if let Some(mut s) = atlas_slot
                && s.0
            {
                s.0 = false;
            }
        }
        return;
    }
    let now = Presentation {
        epoch: director.timeline.particle_stamp().epoch,
        match_id: director.active_match,
        source: director.timeline.source,
        focus: director.focus,
        clock: director.timeline.clock,
        tick: director.timeline.last_tick,
    };
    if rigs.1.replace(now).is_some_and(|last| now.cuts_from(last)) {
        rigs.0 = default();
    }
    let dt = time.delta_secs().clamp(0.0001, 0.1);
    for (preview, mut camera, mut transform, mut layers, atlas_slot) in &mut previews {
        let set_active = |active: bool| {
            let (desired_cam, desired_slot) = if use_atlas && preview.slot.is_some() {
                (false, active)
            } else {
                (active, false)
            };
            if camera.is_active != desired_cam {
                camera.is_active = desired_cam;
            }
            if let Some(mut s) = atlas_slot
                && s.0 != desired_slot
            {
                s.0 = desired_slot;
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
        let rig = &mut rigs.0[rig_idx];
        let Some(own_player) = director.timeline.shown[slot].as_ref() else {
            *rig = CameraRig::default();
            set_active(false);
            continue;
        };
        if !own_player.alive() {
            rig.following = None;
            let view = director.timeline.corpse(slot).map_or(
                DeadView::Base(own_player.team),
                |(dead, _)| DeadView::Body {
                    position: world(dead.position),
                    yaw: dead.yaw,
                    team: own_player.team,
                },
            );
            let camera_pose = match rig.dead_camera {
                Some((previous, pose)) if previous == view => Some(pose),
                _ => dead_view_camera(view, &clip),
            };
            let Some(camera_pose) = camera_pose else {
                set_active(false);
                continue;
            };
            set_active(true);
            layers.set_if_neq(preview_layers(Some(slot), false));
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
            rig.following = None;
            set_active(false);
            continue;
        };
        set_active(true);
        let raw_forward = aim(pitch, yaw);
        let subject = (
            slot,
            own_player.pawn_index,
            own_player.hero,
            own_player.pawn_handle,
            own_player.pawn_serial,
        );
        // Full handles cut the shot on a recycled pawn index. Also check the
        // player identity for recordings that do not carry the full handle.
        let changed_owner = rig.owner.as_ref().is_some_and(|(controller, team, name)| {
            *controller != own_player.controller_index
                || *team != own_player.team
                || name != &own_player.name
        });
        // Match pose interpolation: a >12 world-unit step cuts the shot.
        if rig.following != Some(subject)
            || changed_owner
            || rig.last_position.distance_squared(position) > 144.
        {
            *rig = CameraRig::default();
            rig.aim_dir = raw_forward;
            rig.following = Some(subject);
            rig.profile = profiles::for_hero(own_player.hero);
        } else {
            rig.aim_dir = rig
                .aim_dir
                .lerp(raw_forward, 1. - (-26. * dt).exp())
                .normalize_or(raw_forward);
        }
        rig.owner.get_or_insert_with(|| {
            (
                own_player.controller_index,
                own_player.team,
                own_player.name.clone(),
            )
        });
        rig.last_position = position;
        let forward = rig.aim_dir;
        let flat_forward = Vec3::new(forward.x, 0., forward.z).normalize_or(Vec3::Z);
        let right = flat_forward.cross(Vec3::Y);
        let on_cable = flags.ziplining && tracks.near_cable(position);
        let (eye, raised, shoulder_offset) = if let Some(profile) = rig.profile {
            // Blend only the authored dimensions, never the tracked position,
            // aim or a previously clipped camera. The hull gets a fresh sweep
            // from the moving pivot even on a held presentation tick.
            let target = profile.offsets(flags.ducked, own_player.animation.zoomed, on_cable);
            let offsets = rig.offsets.advance(target, dt);
            // Height is the full pivot, not an addition to the generic eye. Use
            // the sampled view axis for the boom: no separate pitch was authored.
            let eye = position + Vec3::Y * offsets.height;
            (eye, eye - forward * offsets.back, offsets.right)
        } else {
            // No valid model data: preserve the operator's previous framing.
            let eye = position + Vec3::Y * 0.72;
            let (back_dist, up_offset, shoulder_offset) = if is_grid {
                (1.90, 0.78, 0.19_f32)
            } else {
                (1.45, 0.38, 0.24)
            };
            let (up_offset, shoulder_offset) = if on_cable {
                (up_offset * 0.48, shoulder_offset.max(0.52))
            } else {
                (up_offset, shoulder_offset)
            };
            let camera_back = flat_forward.lerp(forward, 0.4).normalize() * back_dist;
            (eye, eye - camera_back + Vec3::Y * up_offset, shoulder_offset)
        };
        let primary = raised + right * shoulder_offset;
        let previous = if clip.is_changed() { None } else { rig.boom };
        let chest = position + Vec3::Y * 0.52;
        let boom = shoulder::follow(&clip, previous, eye, primary, chest, dt);
        rig.boom = Some(boom);
        let aim = if rig.profile.is_some() {
            // Looking back toward the pivot would introduce a second yaw offset.
            forward
        } else {
            let look_ahead = if is_grid { 3.65 } else { 6.0 };
            let look_ahead = look_ahead * flat_forward.dot(forward).max(0.35);
            let drop = if is_grid { 0.14 } else { 0. };
            eye + forward * look_ahead - Vec3::Y * drop - boom.resolved
        };
        layers.set_if_neq(preview_layers(Some(slot), false));
        transform.set_if_neq(boom.frame(aim, chest));
    }
}
