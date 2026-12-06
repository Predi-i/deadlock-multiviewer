use super::{
    Motion,
    clips::{AnimationSet, HeroStances},
    gait::{Gait, air_dash_gait, directional_gait, wall_gait},
    layers::{find_aim_bones, parents_to_root},
};
use crate::{TICKS_PER_SECOND, director::Director, scene::actors::Actor, ziplines::Tracks};
use bevy::{
    animation::{AnimationPlayer, graph::AnimationGraphHandle, transition::AnimationTransitions},
    gltf::Gltf,
    prelude::*,
};
use std::{collections::HashMap, time::Duration};

fn angle_diff_deg(target: f32, current: f32) -> f32 {
    (target - current + 180.).rem_euclid(360.) - 180.
}

pub(super) fn animate(
    mut commands: Commands,
    director: Res<Director>,
    tracks: Res<Tracks>,
    stances: Res<HeroStances>,
    time: Res<Time>,
    mut instances: Query<(
        Entity,
        &ChildOf,
        &mut Motion,
        &mut Transform,
        &Visibility,
        Has<SceneRoot>,
    )>,
    actors: Query<(&Actor, &Transform, &Visibility), Without<Motion>>,
    children: Query<&Children>,
    names: Query<&Name>,
    parents: Query<&ChildOf>,
    models: Res<Assets<Gltf>>,
    clips: Res<Assets<AnimationClip>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut sets: Local<HashMap<AssetId<Gltf>, AnimationSet>>,
    mut players: Query<(&mut AnimationPlayer, Option<&mut AnimationTransitions>)>,
) {
    let dt = time.delta_secs().clamp(0.0001, 0.1);
    for (root, parent, mut motion, mut root_transform, visibility, has_scene) in &mut instances {
        let Ok((actor, actor_transform, actor_vis)) = actors.get(parent.parent()) else {
            continue;
        };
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
                let Some(set) = models
                    .get(model_id)
                    .and_then(|model| AnimationSet::new(model, &mut graphs))
                else {
                    continue;
                };
                entry.insert(set);
            }
            let set = &sets[&model_id];
            let Ok((mut player, _)) = players.get_mut(animation_root) else {
                continue;
            };
            let mut transitions = AnimationTransitions::new();
            transitions
                .play(
                    &mut player,
                    set.indices[Gait::Idle as usize],
                    Duration::ZERO,
                )
                .repeat();
            commands
                .entity(animation_root)
                .insert((AnimationGraphHandle(set.graph.clone()), transitions));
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
            continue;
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
        let Ok((mut player, Some(mut transitions))) = players.get_mut(entity) else {
            continue;
        };
        if director.paused || *actor_vis == Visibility::Hidden || *visibility == Visibility::Hidden {
            player.pause_all();
            continue;
        }
        player.resume_all();

        let position = actor_transform.translation;
        motion.velocity = motion.velocity.lerp(actor.velocity, 1. - (-18. * dt).exp());
        let ground_velocity = motion.velocity.with_y(0.);
        let speed = ground_velocity.length();
        let forward = actor_transform.rotation * Vec3::Z;
        let flags = actor.flags;
        let contact = tracks.grip(position, actor.velocity, motion.riding() || flags.ziplining);
        let riding_zip = flags.ziplining || contact.is_some();
        let melee = director.timeline.last_melee[actor.slot].and_then(|tick| {
            let elapsed =
                ((director.timeline.clock - f64::from(tick)) / TICKS_PER_SECOND) as f32 * 1.05;
            (present[Gait::Melee as usize] && (0. ..duration(Gait::Melee)).contains(&elapsed))
                .then_some((tick, elapsed))
        });

        let locomotion =
            directional_gait(ground_velocity, speed, forward, motion.gait, flags.ducked);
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
        } else if (flags.ult_active || director.timeline.ult_glow[actor.slot] > 0.4)
            && present[Gait::Ult as usize]
        {
            Gait::Ult
        } else if melee.is_some() {
            Gait::Melee
        } else if flags.sliding {
            Gait::Slide
        } else if flags.wall_sliding {
            wall_gait(ground_velocity, forward)
        } else if (flags.channeling || flags.casting) && present[Gait::Cast as usize] {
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

        let node = indices[wanted as usize];
        motion.cable_grip = if wanted.is_zipline() {
            contact.map(|point| actor_transform.rotation.inverse() * (point - position))
        } else {
            None
        };
        let melee_tick = melee.map(|(tick, _)| tick);
        if wanted != motion.gait || (wanted == Gait::Melee && motion.melee_tick != melee_tick) {
            let stride_time = (motion.gait.is_stride() && wanted.is_stride())
                .then(|| {
                    let old_duration = duration(motion.gait);
                    let current = player.animation(indices[motion.gait as usize])?;
                    (old_duration > 0.)
                        .then(|| current.seek_time() / old_duration * duration(wanted))
                })
                .flatten();
            let fade_ms = match wanted {
                Gait::Slide | Gait::DashGround | Gait::Melee | Gait::Ult => 75,
                Gait::Air
                | Gait::DashAirForward
                | Gait::WallForward
                | Gait::WallLeft
                | Gait::WallRight => 90,
                _ => 125,
            };
            let anim = transitions.play(&mut player, node, Duration::from_millis(fade_ms));
            if !matches!(
                wanted,
                Gait::Death
                    | Gait::DashGround
                    | Gait::Melee
                    | Gait::DashAirForward
                    | Gait::DashAirBack
                    | Gait::DashAirLeft
                    | Gait::DashAirRight
            ) {
                anim.repeat();
            }
            let start_time = match wanted {
                Gait::Death => actor
                    .death_age
                    .map(|age| (age * 1.05).min(duration(wanted))),
                Gait::Melee => melee.map(|(_, age)| age),
                _ => stride_time,
            };
            if let Some(start_time) = start_time {
                anim.seek_to(start_time);
            }
            motion.gait = wanted;
            motion.melee_tick = melee_tick;
        }
        if let Some(active) = player.animation_mut(node) {
            let rate = match wanted {
                Gait::Forward | Gait::Back | Gait::Left | Gait::Right => {
                    (speed / 3.2).clamp(0.7, 1.7)
                }
                Gait::CrouchForward | Gait::CrouchBack | Gait::CrouchLeft | Gait::CrouchRight => {
                    (speed / 2.1).clamp(0.65, 1.5)
                }
                Gait::Slide
                | Gait::Zipline
                | Gait::ZiplineBoosted
                | Gait::Idle
                | Gait::CrouchIdle
                | Gait::Air => 1.0,
                _ => 1.05,
            };
            active.set_speed(rate);
        }

        // Keep the gun stance in the clip and steer the spine only for gameplay aim.
        let stance = stances.0.get(&motion.hero).copied().unwrap_or_default();
        let clip_stance_deg = match wanted {
            Gait::Idle => stance.idle,
            Gait::Forward | Gait::Back | Gait::Left | Gait::Right => stance.forward,
            Gait::Zipline
            | Gait::ZiplineBoosted
            | Gait::Slide
            | Gait::WallForward
            | Gait::WallLeft
            | Gait::WallRight => 0.,
            _ => stance.forward * 0.5,
        };
        let aim_delta_deg = angle_diff_deg(actor.aim_yaw, actor.body_yaw).clamp(-55., 55.);
        let target_yaw_offset =
            (aim_delta_deg - clip_stance_deg.clamp(-30., 30.) * 0.22).to_radians();
        let target_pitch = ((actor.aim_pitch + 180.).rem_euclid(360.) - 180.)
            .clamp(-65., 65.)
            .to_radians();

        let missing_direction = !present[wanted as usize]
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
        let blend = 1. - (-16. * dt).exp();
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
