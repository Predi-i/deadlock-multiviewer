use super::{
    Motion,
    clips::{AnimationSet, HeroStances},
    gait::{Gait, air_dash_gait, directional_gait, wall_gait},
    layers::{find_aim_bones, parents_to_root},
    playback,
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
            motion.playback_tick = None;
            motion.playback_duration = 0.;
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
        if *actor_vis == Visibility::Hidden || *visibility == Visibility::Hidden {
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
            .and_then(|player| {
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
            });
        let movement = if wanted == Gait::Air {
            set.extras.get(if actor.velocity.y > 0.6 {
                "rise"
            } else {
                "fall"
            })
        } else if wanted == Gait::Forward && flags.sprinting {
            set.extras.get("sprint")
        } else if wanted.is_stride() {
            let along = ground_velocity.dot(forward);
            let sideways = ground_velocity.dot(forward.cross(Vec3::Y));
            let ratio = along.abs() / sideways.abs().max(0.001);
            if (0.50..=2.0).contains(&ratio) {
                let direction = match (along >= 0., sideways >= 0.) {
                    (true, true) => "ne",
                    (true, false) => "nw",
                    (false, true) => "se",
                    (false, false) => "sw",
                };
                let prefix = if flags.ducked { "crouch" } else { "run" };
                set.extras.get(format!("{prefix}_{direction}").as_str())
            } else {
                None
            }
        } else {
            None
        };
        let node = timed.map_or_else(
            || movement.map_or(indices[wanted as usize], |clip| clip.node),
            |pose| pose.node,
        );
        motion.authored_action =
            timed.is_some_and(|pose| pose.action) || matches!(wanted, Gait::Cast | Gait::Ult);
        motion.cable_grip = if wanted.is_zipline() {
            contact.map(|point| actor_transform.rotation.inverse() * (point - position))
        } else {
            None
        };
        let melee_tick = melee.map(|(tick, _)| tick);
        let playback_tick = timed.map(|pose| pose.tick);
        let old_node = transitions.get_main_animation();
        let new_duration = movement.map_or_else(|| duration(wanted), |clip| clip.duration(&clips));
        if old_node != Some(node)
            || playback_tick != motion.playback_tick
            || (wanted == Gait::Melee && motion.melee_tick != melee_tick)
        {
            let stride_time = (motion.gait.is_stride()
                && wanted.is_stride()
                && motion.playback_tick.is_none()
                && timed.is_none())
            .then(|| {
                let old_duration = motion.playback_duration;
                let current = player.animation(old_node?)?;
                (old_duration > 0.).then(|| current.seek_time() / old_duration * new_duration)
            })
            .flatten();
            let fade_ms = match wanted {
                _ if timed.is_some() => 45,
                Gait::Slide | Gait::DashGround | Gait::Melee | Gait::Ult => 75,
                Gait::Air
                | Gait::DashAirForward
                | Gait::WallForward
                | Gait::WallLeft
                | Gait::WallRight => 90,
                _ => 125,
            };
            let anim = transitions.play(&mut player, node, Duration::from_millis(fade_ms));
            if timed.is_none()
                && !matches!(
                    wanted,
                    Gait::Death
                        | Gait::DashGround
                        | Gait::Melee
                        | Gait::DashAirForward
                        | Gait::DashAirBack
                        | Gait::DashAirLeft
                        | Gait::DashAirRight
                        | Gait::Cast
                        | Gait::Ult
                )
            {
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
            motion.melee_tick = melee_tick;
            motion.playback_tick = playback_tick;
            motion.playback_duration = new_duration;
        }
        motion.gait = wanted;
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
            if let Some(pose) = timed {
                active.set_speed(0.).set_seek_time(pose.time);
            } else {
                active.set_speed(rate);
            }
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
        let target_pitch = if drive_additive(
            &mut player,
            set,
            &clips,
            wanted,
            motion.authored_action,
            target_pitch,
            playback::shot_age(director.timeline.clock, playback),
        ) {
            0.
        } else {
            target_pitch
        };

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
            _ if timed.is_some() || movement.is_some() => (0., 0., 0.),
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

fn drive_additive(
    player: &mut AnimationPlayer,
    set: &AnimationSet,
    clips: &Assets<AnimationClip>,
    gait: Gait,
    full_body: bool,
    pitch: f32,
    shot: Option<f32>,
) -> bool {
    let weapon_pose = !full_body
        && (gait.is_stride() || matches!(gait, Gait::Idle | Gait::CrouchIdle | Gait::Air));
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
    let overlay = |prefix| set.additive.get(format!("{prefix}_{stance}").as_str());
    let aim = overlay("aim").or_else(|| set.additive.get("aim_idle"));
    let signed = if pitch < 0. { "up" } else { "down" };
    let extreme = set
        .additive
        .get(format!("aim_{stance}_{signed}").as_str())
        .or_else(|| set.additive.get(format!("aim_idle_{signed}").as_str()));
    let aim_pose = weapon_pose && aim.is_some() && extreme.is_some();
    let aim_weight = (pitch.abs() / 60_f32.to_radians()).min(1.);
    let shot_clip = overlay("shoot").or_else(|| set.additive.get("shoot_idle"));
    for (name, clip) in &set.additive {
        let weight_and_time = if aim_pose && aim.is_some_and(|aim| aim.node == clip.node) {
            Some((1. - aim_weight, 0.))
        } else if aim_pose && extreme.is_some_and(|aim| aim.node == clip.node) {
            Some((aim_weight, 0.))
        } else if weapon_pose
            && name.starts_with("shoot_")
            && shot_clip.is_some_and(|shot_clip| shot_clip.node == clip.node)
        {
            shot.filter(|&t| t < clip.duration(clips)).map(|t| (1., t))
        } else {
            None
        };
        if let Some((weight, time)) = weight_and_time.filter(|(weight, _)| *weight > 0.) {
            player
                .play(clip.node)
                .set_weight(weight)
                .set_speed(0.)
                .set_seek_time(time);
        } else {
            player.stop(clip.node);
        }
    }
    aim_pose
}
