use super::{
    Motion,
    ag2::{Ag2Runtime, apply::Ag2RigBinding, archive::Ag2Skeleton},
    blend::{Pose, Sample},
    clips::{AnimationSet, HeroStances},
    gait::{Gait, air_dash_gait, directional_gait, wall_gait},
    layers::{find_aim_bones, parents_to_root},
    playback, stride,
};
use crate::{
    SLOT_COUNT, TICKS_PER_SECOND,
    director::Director,
    grid_material::GridActorMaterial,
    match_state::Player,
    scene::{
        actors::{Actor, GridOnlyRig},
        pickup_visuals::PickupVisual,
        world_props::VpkSkinnedOverride,
    },
    ziplines::Tracks,
};
use bevy::{
    animation::{AnimationPlayer, graph::AnimationGraphHandle},
    ecs::system::SystemParam,
    gltf::Gltf,
    mesh::skinning::SkinnedMesh,
    prelude::*,
};
use std::collections::HashMap;

#[derive(SystemParam)]
pub(super) struct RigHierarchy<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    names: Query<'w, 's, &'static Name>,
    parents: Query<'w, 's, &'static ChildOf>,
    node_transforms: Query<'w, 's, &'static Transform, (Without<Motion>, Without<Actor>)>,
    skinned_meshes: Query<
        'w,
        's,
        (
            Option<&'static SkinnedMesh>,
            Has<Mesh3d>,
            Has<MeshMaterial3d<GridActorMaterial>>,
            Has<PickupVisual>,
        ),
    >,
}

pub(super) fn base_rig_skeleton<'a>(
    ag2: &'a Ag2Runtime,
    slot: usize,
    shown: Option<&Player>,
    existing: Option<&Ag2RigBinding>,
) -> Option<&'a Ag2Skeleton> {
    base_rig_skeleton_with(ag2, slot, shown, existing, |hero| {
        crate::content::hero_models::for_hero(hero)?.skeleton.as_deref()
    })
}

pub(super) fn base_rig_skeleton_with<'a>(
    ag2: &'a Ag2Runtime,
    slot: usize,
    shown: Option<&Player>,
    existing: Option<&Ag2RigBinding>,
    expected: impl FnOnce(u32) -> Option<&'static str>,
) -> Option<&'a Ag2Skeleton> {
    let shown = shown?;
    let skeleton = ag2.slot_skeleton_for(slot, shown)?;
    // A pruned rig cannot rebuild its flat indices from the surviving nodes.
    // The usual held-pose path needs no catalog lookup.
    if let Some(binding) = existing {
        if binding.matches_skeleton(skeleton) {
            return Some(skeleton);
        }
        if binding.pruned {
            return None;
        }
    }
    // Ingest treats the first observed model as base. A cold alternate form
    // can therefore have no override and the true base can have one. Prefer
    // the model's unique explicit reference, otherwise keep the old fallback.
    match expected(shown.hero) {
        Some(path) => (path == skeleton.path).then_some(skeleton),
        None => shown.model_override.is_none().then_some(skeleton),
    }
}

fn angle_diff_deg(target: f32, current: f32) -> f32 {
    (target - current + 180.).rem_euclid(360.) - 180.
}

fn pose_elapsed(previous: Option<f64>, clock: f64) -> Option<f32> {
    let seconds = (clock - previous?) / TICKS_PER_SECOND;
    (0. ..=0.25).contains(&seconds).then_some(seconds as f32)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn animate(
    mut commands: Commands,
    director: Res<Director>,
    perf: Option<Res<crate::perf::PerformanceSettings>>,
    tracks: Res<Tracks>,
    stances: Res<HeroStances>,
    time: Res<Time>,
    mut ag2: ResMut<Ag2Runtime>,
    mut ag2_slot_state: Local<([f64; SLOT_COUNT], [bool; SLOT_COUNT])>,
    mut instances: Query<(
        Entity,
        &ChildOf,
        &mut Motion,
        &mut Transform,
        &Visibility,
        Has<SceneRoot>,
        Has<GridOnlyRig>,
        Option<&Ag2RigBinding>,
    )>,
    actors: Query<(&Actor, &Transform, &Visibility), Without<Motion>>,
    hierarchy: RigHierarchy,
    models: Res<Assets<Gltf>>,
    mut clips: ResMut<Assets<AnimationClip>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut sets_cache: Local<(HashMap<AssetId<Gltf>, AnimationSet>, Option<std::time::Instant>)>,
    mut players: Query<&mut AnimationPlayer>,
) {
    let _timing_scope = crate::perf::Phase::Animate.enter();
    let (sets, last_opened) = &mut *sets_cache;
    if *last_opened != director.opened_at {
        *last_opened = director.opened_at;
        sets.clear();
    }
    let RigHierarchy {
        children,
        names,
        parents,
        node_transforms,
        skinned_meshes,
    } = hierarchy;
    let ag2_active = if ag2.available() {
        let (dirty_mask, anim_min_step) = if director.focus {
            (crate::perf::ALL_SLOTS_MASK, 0.0)
        } else {
            perf.as_ref().map_or((crate::perf::ALL_SLOTS_MASK, 0.0), |p| {
                (p.dirty_slot_mask(), p.anim_min_step())
            })
        };
        let (last_clocks, slot_ready) = &mut *ag2_slot_state;
        ag2.update_all_slots(
            &director.timeline,
            dirty_mask,
            anim_min_step,
            last_clocks,
            slot_ready,
        )
    } else {
        [false; SLOT_COUNT]
    };

    let mut targets = Vec::with_capacity(5);
    for (
        root,
        parent,
        mut motion,
        mut root_transform,
        visibility,
        has_scene,
        is_grid_only,
        existing_binding,
    ) in &mut instances
    {
        motion.cable_blend = 0.;
        let Ok((actor, actor_transform, actor_vis)) = actors.get(parent.parent()) else {
            continue;
        };
        motion.ag2_slot = actor.slot;
        if !has_scene {
            // Loading a GLTF label separately can reload the file and replace the scene's entities.
            if let Some(scene) = models
                .get(motion.model.id())
                .and_then(|model| model.scenes.first())
            {
                commands.entity(root).insert(SceneRoot(scene.clone()));
            }
            continue;
        }
        if motion.rig.is_some_and(|entity| !players.contains(entity)) {
            motion.rig = None;
            motion.gait = Gait::Idle;
            motion.pose_joints = [None; 4];
            motion.pose_blend = Default::default();
            motion.weapon_blend = Default::default();
            motion.pose_clock = None;
            motion.stride_phase = 0.;
        }
        if motion.rig.is_none() {
            let Some(animation_root) = children
                .iter_descendants(root)
                .find(|&entity| players.contains(entity))
            else {
                continue;
            };
            let model_id = motion.model.id();
            if let std::collections::hash_map::Entry::Vacant(entry) = sets.entry(model_id) {
                let Some(set) = models.get(model_id).and_then(|model| {
                    AnimationSet::new(model, &mut graphs, &mut clips, stances.0.get(&motion.hero))
                }) else {
                    continue;
                };
                entry.insert(set);
            }
            let set = &sets[&model_id];
            {
                let Ok(mut player) = players.get_mut(animation_root) else {
                    continue;
                };
                motion.pose_blend.update(
                    &mut player,
                    &[Pose {
                        node: set.indices[Gait::Idle as usize],
                        weight: 1.,
                        sample: Sample::Loop(1.),
                    }],
                    1.,
                    0.,
                );
            }
            commands
                .entity(animation_root)
                .insert(AnimationGraphHandle(set.graph.clone()));
            motion.aim_bones = find_aim_bones(root, &children, &names, &parents);
            motion.muzzle = children.iter_descendants(root).find(|&entity| {
                names
                    .get(entity)
                    .is_ok_and(|name| name.as_str() == "muzzle_fx")
            });
            let pose_joints = ["hand_L", "hand_R", "leg_lower_L", "leg_lower_R"];
            for entity in children.iter_descendants(root) {
                if let Ok(name) = names.get(entity)
                    && let Some(index) = pose_joints
                        .iter()
                        .position(|joint| name.eq_ignore_ascii_case(joint))
                {
                    motion.pose_joints[index] = Some(entity);
                }
            }
            motion.hands = children
                .iter_descendants(root)
                .filter_map(|entity| {
                    let name = names.get(entity).ok()?;
                    if !matches!(name.as_str(), "hand_L" | "hand_R") {
                        return None;
                    }
                    let mut path = parents_to_root(entity, root, &parents);
                    path.push(entity);
                    Some(path)
                })
                .collect();
            motion.rig = Some(animation_root);
        }

        let Some(entity) = motion.rig else {
            continue;
        };
        let set = &sets[&motion.model.id()];
        let duration = |gait: Gait| {
            clips
                .get(&set.clips[gait as usize])
                .map_or(0., AnimationClip::duration)
        };
        let present = &set.present;
        let indices = &set.indices;
        let Ok(mut player) = players.get_mut(entity) else {
            continue;
        };
        if *actor_vis == Visibility::Hidden || *visibility == Visibility::Hidden {
            player.pause_all();
            continue;
        }
        if ag2_active.get(actor.slot).copied().unwrap_or(false)
            && let Some(skeleton) = base_rig_skeleton(
                &ag2,
                actor.slot,
                director.timeline.shown[actor.slot].as_ref(),
                existing_binding,
            )
        {
            if !motion.ag2_driven {
                player.stop_all();
            }
            motion.ag2_driven = true;
            motion.aim_weight = 0.;
            motion.cable_grip = None;
            motion.cable_offset = Vec3::ZERO;
            motion.pose_height = 0.;
            motion.gait = if actor.flags.ziplining {
                if actor.flags.zipline_boosted {
                    Gait::ZiplineBoosted
                } else {
                    Gait::Zipline
                }
            } else {
                Gait::Idle
            };
            root_transform.set_if_neq(Transform::from_scale(motion.base_scale));
            if existing_binding.is_none_or(|binding| !binding.matches_skeleton(skeleton)) {
                let binding = Ag2RigBinding::build(
                    &mut commands,
                    root,
                    entity,
                    is_grid_only && !director.focus,
                    skeleton,
                    &children,
                    &names,
                    &parents,
                    &node_transforms,
                    &skinned_meshes,
                );
                commands.entity(root).insert(binding);
            }
            continue;
        }
        motion.ag2_driven = false;
        let clock = director.timeline.clock;
        let step = pose_elapsed(motion.pose_clock.replace(clock), clock);
        if step == Some(0.) {
            player.pause_all();
            continue;
        }
        if step.is_none() {
            motion.pose_blend.clear(&mut player);
            motion.weapon_blend.clear(&mut player);
            motion.gait = Gait::Idle;
            motion.stride_phase = 0.;
        }
        let elapsed = step.unwrap_or(0.);
        let smoothing = |rate: f32| step.map_or(1., |dt| 1. - (-rate * dt).exp());
        let clock_rate = if time.delta_secs() > 0. {
            elapsed / time.delta_secs()
        } else {
            0.
        };

        let position = actor_transform.translation;
        motion.velocity = motion.velocity.lerp(actor.velocity, smoothing(18.));
        let ground_velocity = motion.velocity.with_y(0.);
        let speed = ground_velocity.length();
        let forward = actor_transform.rotation * Vec3::Z;
        let flags = actor.flags;
        let contact = tracks.grip(position, actor.velocity, motion.riding() || flags.ziplining);
        let riding_zip = flags.ziplining || (!flags.on_ground && contact.is_some());
        let melee = director.timeline.last_melee[actor.slot].and_then(|tick| {
            let elapsed =
                ((director.timeline.clock - f64::from(tick)) / TICKS_PER_SECOND) as f32 * 1.05;
            (present[Gait::Melee as usize] && (0. ..duration(Gait::Melee)).contains(&elapsed))
                .then_some((tick, elapsed))
        });

        let locomotion =
            directional_gait(ground_velocity, speed, forward, motion.gait, flags.ducked);
        let legacy = set.actions.iter().all(Option::is_none);
        let wanted = if !flags.alive {
            Gait::Death
        } else if riding_zip {
            if flags.zipline_boosted && present[Gait::ZiplineBoosted as usize] {
                Gait::ZiplineBoosted
            } else {
                Gait::Zipline
            }
        } else if flags.stunned && present[Gait::Stun as usize] {
            Gait::Stun
        } else if legacy
            && (flags.ult_active || director.timeline.ult_glow[actor.slot] > 0.4)
            && present[Gait::Ult as usize]
        {
            Gait::Ult
        } else if melee.is_some() {
            Gait::Melee
        } else if flags.sliding {
            Gait::Slide
        } else if flags.wall_sliding {
            wall_gait(ground_velocity, forward)
        } else if legacy && (flags.channeling || flags.casting) && present[Gait::Cast as usize] {
            Gait::Cast
        } else if flags.air_dashing {
            air_dash_gait(ground_velocity, forward)
        } else if flags.ground_dashing {
            Gait::DashGround
        } else if !flags.on_ground && (actor.velocity.y.abs() > 0.25 || motion.gait == Gait::Air) {
            Gait::Air
        } else {
            locomotion
        };

        let playback = &director.timeline.animation[actor.slot];
        let timed = director.timeline.shown[actor.slot]
            .as_ref()
            .map(|player| {
                playback::select(
                    set,
                    &clips,
                    wanted,
                    player,
                    playback,
                    flags.on_ground,
                    speed,
                    director.timeline.clock,
                )
            })
            .unwrap_or_default();
        let movement = (wanted == Gait::Air)
            .then(|| {
                set.extras.get(if actor.velocity.y > 0.6 {
                    "rise"
                } else {
                    "fall"
                })
            })
            .flatten();
        let stance = stances.0.get(&motion.hero);
        targets.clear();
        let full_body =
            timed.body.is_some_and(|pose| pose.action) || matches!(wanted, Gait::Cast | Gait::Ult);
        let stride_active = wanted.is_stride()
            && timed.body.is_none()
            && stride::mix(
                set,
                &clips,
                stance.map(|entry| &entry.stride),
                &mut motion.stride_phase,
                stride::StrideInput {
                    velocity: ground_velocity,
                    forward,
                    crouched: flags.ducked,
                    sprinting: flags.sprinting,
                    elapsed,
                },
                &mut targets,
            );
        if !stride_active {
            if let Some(pose) = timed.body {
                targets.push(Pose {
                    node: pose.node,
                    weight: 1.,
                    sample: Sample::At(pose.time),
                });
            } else {
                let node = movement.map_or(indices[wanted as usize], |clip| clip.node);
                let sample = match wanted {
                    Gait::Death => actor.death_age.map_or(Sample::Once(1.05), |age| {
                        Sample::At((age * 1.05).min(duration(wanted)))
                    }),
                    Gait::Melee => {
                        melee.map_or(Sample::Once(1.05), |(_, elapsed)| Sample::At(elapsed))
                    }
                    Gait::DashGround => Sample::Once(1.05),
                    _ if wanted.is_air_dash() => Sample::Once(1.05),
                    Gait::Cast | Gait::Ult => Sample::Once(1.05),
                    _ if wanted.is_stride() => {
                        let nominal = if flags.ducked { 2.1 } else { 3.2 };
                        Sample::Loop((speed / nominal).clamp(0.55, 1.75))
                    }
                    _ => Sample::Loop(1.),
                };
                targets.push(Pose {
                    node,
                    weight: 1.,
                    sample,
                });
            }
        }
        if let Some(pose) = timed.overlay {
            targets.push(Pose {
                node: pose.node,
                weight: 1.,
                sample: Sample::At(pose.time),
            });
        }
        let fade = if full_body { 24. } else { 15. };
        motion
            .pose_blend
            .update(&mut player, &targets, smoothing(fade), clock_rate);
        motion.gait = wanted;
        motion.cable_blend = smoothing(20.);
        motion.cable_grip = if wanted.is_zipline() {
            contact.map(|point| actor_transform.rotation.inverse() * (point - position))
        } else {
            None
        };
        let idle_basis = stance.map_or(0., |entry| entry.idle);
        let stride_basis = stance.map_or(0., |entry| entry.forward);
        let clip_stance_deg = match wanted {
            Gait::Idle => idle_basis,
            Gait::Forward | Gait::Back | Gait::Left | Gait::Right => stride_basis,
            Gait::Zipline
            | Gait::ZiplineBoosted
            | Gait::Slide
            | Gait::WallForward
            | Gait::WallLeft
            | Gait::WallRight => 0.,
            _ => stride_basis * 0.5,
        };
        let aim_delta_deg = angle_diff_deg(actor.aim_yaw, actor.body_yaw).clamp(-55., 55.);
        let target_yaw_offset =
            (aim_delta_deg - clip_stance_deg.clamp(-30., 30.) * 0.22).to_radians();
        let target_pitch = ((actor.aim_pitch + 180.).rem_euclid(360.) - 180.)
            .clamp(-65., 65.)
            .to_radians();
        let weapon_pose = !full_body
            && timed.overlay.is_none()
            && (wanted.is_stride() || matches!(wanted, Gait::Idle | Gait::CrouchIdle | Gait::Air));
        let target_pitch = if drive_additive(
            &mut player,
            &mut motion.weapon_blend,
            set,
            &clips,
            wanted,
            weapon_pose,
            target_pitch,
            playback::shot_age(clock, playback),
            smoothing(24.),
            clock_rate,
        ) {
            0.
        } else {
            target_pitch
        };
        let apply_procedural = !full_body
            && timed.overlay.is_none()
            && !matches!(
                wanted,
                Gait::Death | Gait::Stun | Gait::Zipline | Gait::ZiplineBoosted | Gait::Slide
            );
        motion.aim_weight += (f32::from(apply_procedural) - motion.aim_weight) * smoothing(18.);

        let missing_direction = !stride_active
            && !present[wanted as usize]
            && matches!(
                wanted,
                Gait::Back
                    | Gait::Left
                    | Gait::Right
                    | Gait::CrouchBack
                    | Gait::CrouchLeft
                    | Gait::CrouchRight
            )
            && speed > 0.3;
        let target_motion_yaw = if missing_direction {
            let local = actor_transform.rotation.inverse() * ground_velocity;
            local.x.atan2(local.z)
        } else {
            0.
        };
        let (target_lean_x, target_lean_z, target_drop_y) = match wanted {
            _ if stride_active || timed.body.is_some() || movement.is_some() => (0., 0., 0.),
            Gait::Death if !present[Gait::Death as usize] => {
                let fall = (actor.death_age.unwrap_or_default() / 0.65).clamp(0., 1.);
                (-1.47 * fall * fall, 0.15 * fall, 0.22 * fall)
            }
            Gait::Death => (0., 0., 0.),
            _ if present[wanted as usize] => (0., 0., 0.),
            Gait::CrouchIdle
            | Gait::CrouchForward
            | Gait::CrouchBack
            | Gait::CrouchLeft
            | Gait::CrouchRight => {
                let crouch = if wanted == Gait::CrouchIdle {
                    present[Gait::CrouchIdle as usize]
                } else {
                    present[Gait::CrouchForward as usize]
                };
                (0., 0., if crouch { 0. } else { -0.10 })
            }
            Gait::Slide => {
                // Tilt back aggressively so slides read clearly even at 384x240.
                let fallback_drop = if present[Gait::Slide as usize] {
                    0.0
                } else {
                    -0.22
                };
                (-0.42, 0.0, fallback_drop)
            }
            Gait::WallLeft => (0.0, -0.28, 0.0),
            Gait::WallRight => (0.0, 0.28, 0.0),
            Gait::WallForward => (0.22, 0.0, 0.0),
            Gait::DashGround | Gait::DashAirForward => (0.24, 0.0, 0.0),
            Gait::DashAirLeft => (0.0, -0.24, 0.0),
            Gait::DashAirRight => (0.0, 0.24, 0.0),
            Gait::DashAirBack => (-0.22, 0.0, 0.0),
            Gait::Zipline | Gait::ZiplineBoosted => {
                let bank = (ground_velocity.dot(forward.cross(Vec3::Y)) * 0.03).clamp(-0.22, 0.22);
                (0.08, bank, 0.0)
            }
            _ => {
                let strafe_bank =
                    (ground_velocity.dot(forward.cross(Vec3::Y)) * 0.022).clamp(-0.14, 0.14);
                let fwd_lean = (ground_velocity.dot(forward) * 0.018).clamp(-0.10, 0.14);
                (fwd_lean, strafe_bank, 0.0)
            }
        };
        let blend = smoothing(16.);
        let yaw_delta = (target_motion_yaw - motion.motion_yaw + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        motion.motion_yaw += yaw_delta * blend;
        motion.aim_yaw_offset += (target_yaw_offset - motion.aim_yaw_offset) * blend;
        motion.aim_pitch += (target_pitch - motion.aim_pitch) * blend;
        motion.lean_angles = motion
            .lean_angles
            .lerp(Vec2::new(target_lean_x, target_lean_z), blend);
        root_transform.rotation = Quat::from_euler(
            EulerRot::YXZ,
            motion.motion_yaw,
            motion.lean_angles.x,
            motion.lean_angles.y,
        );
        motion.pose_height += (target_drop_y - motion.pose_height) * blend;
        root_transform.translation = Vec3::Y * motion.pose_height;
        root_transform.scale = motion.base_scale;
    }
}

pub(super) fn apply_ag2_poses(
    director: Res<Director>,
    perf: Option<Res<crate::perf::PerformanceSettings>>,
    ag2: Res<Ag2Runtime>,
    inv_bindposes: Option<Res<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>>,
    mut rigs: Query<(
        Option<&Motion>,
        Option<&VpkSkinnedOverride>,
        &Visibility,
        &mut Ag2RigBinding,
    )>,
    mut direct_skins: Query<&mut super::ag2::apply::Ag2DirectSkin>,
    mut transforms: Query<&mut Transform>,
) {
    let clock = director.timeline.clock;
    let use_direct = !director.focus;
    let dirty_mask = if use_direct {
        perf.as_ref()
            .map_or(crate::perf::ALL_SLOTS_MASK, |p| p.dirty_slot_mask())
    } else {
        crate::perf::ALL_SLOTS_MASK
    };
    for (motion_opt, vpk_opt, visibility, mut binding) in &mut rigs {
        if let Some(motion) = motion_opt {
            if *visibility == Visibility::Hidden || !motion.ag2_driven {
                // Pruned GridOnlyRig meshes have `SkinnedMesh` removed and rely on `Ag2DirectSkin`;
                // keep `direct_active = true` with their last valid `node_globals` so dead hero
                // corpses or non-AG2 fallback states stay visible instead of vanishing.
                if !binding.pruned {
                    binding.direct_active = false;
                }
                continue;
            }
            // In Grid mode under Balanced/Low cadence, skip bone matrix updates for slots not rendered this frame.
            if use_direct
                && motion.ag2_slot < 16
                && (dirty_mask & (1u16 << motion.ag2_slot)) == 0
            {
                continue;
            }
            if let Some((pose, skeleton)) = ag2.slot_pose(motion.ag2_slot)
                && binding.matches_skeleton(skeleton)
            {
                if use_direct || binding.pruned {
                    binding.apply_direct(pose, skeleton, clock, &mut transforms);
                } else {
                    binding.apply_ecs(pose, skeleton, clock, &mut transforms);
                }
            }
        } else if let Some(vpk_override) = vpk_opt {
            if *visibility == Visibility::Hidden {
                continue;
            }
            if use_direct
                && vpk_override.slot < 16
                && (dirty_mask & (1u16 << vpk_override.slot)) == 0
            {
                continue;
            }
            if let Some((pose, skeleton)) = ag2.slot_pose(vpk_override.slot) {
                binding.apply_vpk_direct(pose, skeleton, &vpk_override.skeleton, clock);
            }
        }
    }
    // Refresh cached root-space skinning palettes ONLY for rigs whose pose actually changed
    // (<=64Hz), so `extract_grid_atlas` can memcpy palettes directly at 200-400+ FPS.
    if use_direct && let Some(inv_bindposes) = inv_bindposes.as_deref() {
        for mut skin in &mut direct_skins {
            if skin.has_missing_joint {
                continue;
            }
            let Ok((_, _, _, binding)) = rigs.get(skin.root) else {
                continue;
            };
            if !binding.direct_active || skin.cached_version == binding.pose_version {
                continue;
            }
            let Some(ibp) = inv_bindposes.get(&skin.inverse_bindposes) else {
                continue;
            };
            let skin = &mut *skin;
            let n = skin.joint_nodes.len();
            skin.cached_skin_mats.clear();
            skin.cached_skin_mats.reserve(n);
            let nodes = &binding.node_globals;
            for (j, &node_opt) in skin.joint_nodes.iter().enumerate() {
                let ng = node_opt
                    .and_then(|idx| nodes.get(idx))
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let inv = ibp.get(j).copied().unwrap_or(Mat4::IDENTITY);
                skin.cached_skin_mats.push(ng * inv);
            }
            skin.cached_version = binding.pose_version;
        }
    }
}

fn drive_additive(
    player: &mut AnimationPlayer,
    blend: &mut super::blend::PoseBlend,
    set: &AnimationSet,
    clips: &Assets<AnimationClip>,
    gait: Gait,
    weapon_pose: bool,
    pitch: f32,
    shot: Option<f32>,
    alpha: f32,
    clock_rate: f32,
) -> bool {
    let stance = match gait {
        Gait::CrouchIdle
        | Gait::CrouchForward
        | Gait::CrouchBack
        | Gait::CrouchLeft
        | Gait::CrouchRight => "crouch",
        Gait::Air => "air",
        _ if gait.is_stride() => "run",
        _ => "idle",
    };
    let aim = set
        .additive
        .get(format!("aim_{stance}").as_str())
        .or_else(|| set.additive.get("aim_idle"));
    let signed = if pitch < 0. { "up" } else { "down" };
    let extreme = set
        .additive
        .get(format!("aim_{stance}_{signed}").as_str())
        .or_else(|| set.additive.get(format!("aim_idle_{signed}").as_str()));
    let aim_pose = weapon_pose && aim.is_some() && extreme.is_some();
    let weight = if aim_pose {
        (pitch.abs() / 60_f32.to_radians()).min(1.)
    } else {
        0.
    };
    let mut poses = Vec::with_capacity(3);
    if let Some(aim) = aim {
        // The exported neutral track is identity. Keep it active to fade the absolute blend group out.
        poses.push(Pose {
            node: aim.node,
            weight: 1. - weight,
            sample: Sample::At(0.),
        });
    }
    if let Some(extreme) = extreme.filter(|_| weight > 0.) {
        poses.push(Pose {
            node: extreme.node,
            weight,
            sample: Sample::At(0.),
        });
    }
    let recoil = set
        .additive
        .get(format!("shoot_{stance}").as_str())
        .or_else(|| set.additive.get("shoot_idle"));
    if let Some(recoil) = recoil.filter(|_| weapon_pose)
        && let Some(time) = shot.filter(|&time| time < recoil.duration(clips))
    {
        poses.push(Pose {
            node: recoil.node,
            weight: 1.,
            sample: Sample::At(time),
        });
    }
    blend.update(player, &poses, alpha, clock_rate);
    aim_pose
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_time_stays_still_at_the_same_tick_and_keeps_late_frames() {
        assert_eq!(pose_elapsed(Some(112100.), 112100.), Some(0.));
        assert_eq!(pose_elapsed(Some(112100.), 112112.), Some(0.1875));
        assert_eq!(pose_elapsed(Some(112100.), 112099.), None);
        assert_eq!(pose_elapsed(Some(112100.), 112117.), None);
        assert_eq!(pose_elapsed(None, 112100.), None);
    }
}
