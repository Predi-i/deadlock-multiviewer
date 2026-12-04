use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use bevy::{
    animation::{AnimationPlayer, graph::AnimationGraphHandle, transition::AnimationTransitions},
    gltf::Gltf,
    math::Affine3A,
    prelude::*,
};
use serde::Deserialize;

use super::Director;

pub(super) const SOURCE_INCHES_PER_METER: f32 = 1. / 0.0254;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Gait {
    Idle = 0,
    Forward,
    Back,
    Left,
    Right,
    CrouchIdle,
    CrouchForward,
    CrouchBack,
    CrouchLeft,
    CrouchRight,
    Zipline,
    ZiplineBoosted,
    Slide,
    WallForward,
    WallLeft,
    WallRight,
    DashGround,
    DashAirForward,
    DashAirBack,
    DashAirLeft,
    DashAirRight,
    Air,
    Melee,
    Cast,
    Ult,
    Stun,
    Death,
}

const CLIPS: [&str; 27] = [
    "idle",
    "forward",
    "back",
    "left",
    "right",
    "crouch_idle",
    "crouch_forward",
    "crouch_back",
    "crouch_left",
    "crouch_right",
    "zipline",
    "zipline_boosted",
    "slide",
    "wall_forward",
    "wall_left",
    "wall_right",
    "dash_ground",
    "dash_air_forward",
    "dash_air_back",
    "dash_air_left",
    "dash_air_right",
    "air",
    "melee",
    "cast",
    "ult",
    "stun",
    "death",
];

#[derive(Deserialize, Default, Clone, Copy)]
pub(super) struct StanceEntry {
    #[serde(default)]
    pub(super) idle: f32,
    #[serde(default)]
    pub(super) forward: f32,
}

#[derive(Resource, Default)]
pub(super) struct HeroStances(pub(super) HashMap<u32, StanceEntry>);

impl HeroStances {
    pub(super) fn load(assets: &Path) -> Self {
        let Ok(bytes) = std::fs::read(assets.join("hero-stances.json")) else {
            return Self::default();
        };
        let Ok(raw) = serde_json::from_slice::<HashMap<String, StanceEntry>>(&bytes) else {
            return Self::default();
        };
        Self(
            raw.into_iter()
                .filter_map(|(k, v)| k.parse::<u32>().ok().map(|id| (id, v)))
                .collect(),
        )
    }
}

struct AimBoneChain {
    bone: Entity,
    ancestors: Vec<Entity>,
    weight: f32,
    animated_rotation: Option<Quat>,
}

#[derive(Component)]
pub(super) struct Motion {
    model: Handle<Gltf>,
    hero: u32,
    velocity: Vec3,
    gait: Gait,
    rig: Option<Entity>,
    melee_tick: Option<i32>,
    aim_bones: Vec<AimBoneChain>,
    muzzle: Option<Entity>,
    pose_joints: [Option<Entity>; 4],
    hands: Vec<Vec<Entity>>,
    cable_grip: Option<Vec3>,
    cable_offset: Vec3,
    pose_height: f32,
    aim_yaw_offset: f32,
    aim_pitch: f32,
    motion_yaw: f32,
    lean_angles: Vec2,
    base_scale: Vec3,
}

impl Motion {
    pub(super) fn new(model: Handle<Gltf>, hero: u32, base_scale: Vec3) -> Self {
        Self {
            model,
            hero,
            velocity: Vec3::ZERO,
            gait: Gait::Idle,
            rig: None,
            melee_tick: None,
            aim_bones: Vec::new(),
            muzzle: None,
            pose_joints: [None; 4],
            hands: Vec::new(),
            cable_grip: None,
            cable_offset: Vec3::ZERO,
            pose_height: 0.,
            aim_yaw_offset: 0.,
            aim_pitch: 0.,
            motion_yaw: 0.,
            lean_angles: Vec2::ZERO,
            base_scale,
        }
    }

    pub(super) fn ready(&self, assets: &AssetServer) -> bool {
        self.rig.is_some() && assets.is_loaded_with_dependencies(self.model.id())
    }

    pub(super) fn riding(&self) -> bool {
        self.gait.is_zipline()
    }

    pub(super) fn muzzle(&self) -> Option<Entity> {
        self.muzzle
    }

    pub(super) fn pose_joints(&self) -> [Option<Entity>; 4] {
        self.pose_joints
    }
}

pub(super) struct AnimationSet {
    graph: Handle<AnimationGraph>,
    indices: [AnimationNodeIndex; CLIPS.len()],
    clips: [Handle<AnimationClip>; CLIPS.len()],
    present: [bool; CLIPS.len()],
}

impl AnimationSet {
    fn new(model: &Gltf, graphs: &mut Assets<AnimationGraph>) -> Option<Self> {
        let idle = model.named_animations.get("idle")
            .or_else(|| model.named_animations.get("crouch_idle"))
            .or_else(|| model.named_animations.get("forward"))?;
        let forward = model.named_animations.get("forward").unwrap_or(idle);
        let get = |names: &[&str], default: &Handle<AnimationClip>| {
            names
                .iter()
                .find_map(|n| model.named_animations.get(*n))
                .unwrap_or(default)
                .clone()
        };
        let mut present = [false; CLIPS.len()];
        let clips = std::array::from_fn::<Handle<AnimationClip>, { CLIPS.len() }, _>(|idx| {
            let name = CLIPS[idx];
            present[idx] = model.named_animations.contains_key(name);
            match name {
                "idle" => idle.clone(),
                "forward" => forward.clone(),
                "back" | "left" | "right" => get(&[name, "forward"], forward),
                "crouch_idle" => get(&["crouch_idle", "idle"], idle),
                "crouch_forward" => get(&["crouch_forward", "forward"], forward),
                "crouch_back" | "crouch_left" | "crouch_right" => {
                    get(&[name, "crouch_forward", "forward"], forward)
                }
                "zipline" => get(&["zipline", "air", "idle"], idle),
                "zipline_boosted" => get(&["zipline_boosted", "zipline", "air"], idle),
                "slide" => get(&["slide", "crouch_forward", "crouch_idle", "forward"], forward),
                "wall_forward" => get(&["wall_forward", "air", "idle"], idle),
                "wall_left" => get(&["wall_left", "wall_forward", "air"], idle),
                "wall_right" => get(&["wall_right", "wall_forward", "air"], idle),
                "dash_ground" => get(&["dash_ground", "forward"], forward),
                "dash_air_forward" => get(&["dash_air_forward", "dash_ground", "air"], forward),
                "dash_air_back" => get(&["dash_air_back", "dash_air_forward", "back"], forward),
                "dash_air_left" => get(&["dash_air_left", "dash_air_forward", "left"], forward),
                "dash_air_right" => get(&["dash_air_right", "dash_air_forward", "right"], forward),
                "air" => get(&["air", "dash_air_forward", "idle"], idle),
                "melee" => get(&["melee", "dash_ground", "forward"], forward),
                "cast" => get(&["cast", "ult", "idle"], idle),
                "ult" => get(&["ult", "cast", "idle"], idle),
                "stun" => get(&["stun", "idle"], idle),
                "death" => get(&["death", "stun", "idle"], idle),
                _ => idle.clone(),
            }
        });
        let (graph, indices) = AnimationGraph::from_clips(clips.iter().cloned());
        Some(Self {
            graph: graphs.add(graph),
            indices: indices.try_into().ok()?,
            clips,
            present,
        })
    }
}

impl Gait {
    fn is_zipline(self) -> bool {
        matches!(self, Self::Zipline | Self::ZiplineBoosted)
    }

    fn is_stride(self) -> bool {
        matches!(self, Self::Forward | Self::Back | Self::Left | Self::Right
            | Self::CrouchForward | Self::CrouchBack | Self::CrouchLeft | Self::CrouchRight)
    }
}

fn directional_gait(
    velocity: Vec3,
    speed: f32,
    forward: Vec3,
    previous: Gait,
    crouched: bool,
) -> Gait {
    let was_idle = matches!(previous, Gait::Idle | Gait::CrouchIdle);
    let move_threshold = if was_idle { 0.48 } else { 0.28 };
    if speed < move_threshold {
        return if crouched { Gait::CrouchIdle } else { Gait::Idle };
    }
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    // Apply 12-degree angular hysteresis at diagonals to avoid rapid gait flickering.
    let was_lateral = matches!(
        previous,
        Gait::Left | Gait::Right | Gait::CrouchLeft | Gait::CrouchRight
    );
    let bias = if was_lateral { 0.80 } else { 1.25 };
    let pick_along = along.abs() * bias >= sideways.abs();
    match (crouched, pick_along, along >= 0., sideways >= 0.) {
        (false, true, true, _) => Gait::Forward,
        (false, true, false, _) => Gait::Back,
        (false, false, _, true) => Gait::Right,
        (false, false, _, false) => Gait::Left,
        (true, true, true, _) => Gait::CrouchForward,
        (true, true, false, _) => Gait::CrouchBack,
        (true, false, _, true) => Gait::CrouchRight,
        (true, false, _, false) => Gait::CrouchLeft,
    }
}

fn air_dash_gait(velocity: Vec3, forward: Vec3) -> Gait {
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    if along.abs() >= sideways.abs() {
        if along >= 0. {
            Gait::DashAirForward
        } else {
            Gait::DashAirBack
        }
    } else if sideways >= 0. {
        Gait::DashAirRight
    } else {
        Gait::DashAirLeft
    }
}

fn wall_gait(velocity: Vec3, forward: Vec3) -> Gait {
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    if sideways.abs() > along.abs() * 0.7 {
        if sideways >= 0. {
            Gait::WallRight
        } else {
            Gait::WallLeft
        }
    } else {
        Gait::WallForward
    }
}

fn find_aim_bones(
    root: Entity,
    children: &Query<&Children>,
    names: &Query<&Name>,
    parents: &Query<&ChildOf>,
) -> Vec<AimBoneChain> {
    let targets = [
        ("spine_0", 0.12_f32),
        ("spine_1", 0.22),
        ("spine_2", 0.31),
        ("spine_3", 0.24),
        ("head", 0.11),
    ];
    let mut found = Vec::new();
    for entity in children.iter_descendants(root) {
        let Ok(name) = names.get(entity) else {
            continue;
        };
        let lower = name.as_str().to_ascii_lowercase();
        let Some(&(_, weight)) = targets.iter().find(|(t, _)| lower == *t) else {
            continue;
        };
        found.push(AimBoneChain {
            bone: entity,
            ancestors: parents_to_root(entity, root, parents),
            weight,
            animated_rotation: None,
        });
    }
    found.sort_by_key(|chain| chain.ancestors.len());
    let total: f32 = found.iter().map(|chain| chain.weight).sum();
    for chain in &mut found {
        chain.weight /= total;
    }
    found
}

fn parents_to_root(entity: Entity, root: Entity, parents: &Query<&ChildOf>) -> Vec<Entity> {
    let mut chain = Vec::new();
    let mut child = entity;
    while let Ok(parent) = parents.get(child) {
        child = parent.parent();
        chain.push(child);
        if child == root {
            break;
        }
    }
    chain.reverse();
    chain
}

fn angle_diff_deg(target: f32, current: f32) -> f32 {
    (target - current + 180.).rem_euclid(360.) - 180.
}

pub(super) fn animate(
    mut commands: Commands,
    director: Res<Director>,
    tracks: Res<crate::ziplines::Tracks>,
    stances: Res<HeroStances>,
    time: Res<Time>,
    mut instances: Query<(Entity, &ChildOf, &mut Motion, &mut Transform, Has<SceneRoot>)>,
    actors: Query<(&crate::view::Actor, &Transform, &Visibility), Without<Motion>>,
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
    for (root, parent, mut motion, mut root_transform, has_scene) in &mut instances {
        let Ok((actor, actor_transform, actor_vis)) = actors.get(parent.parent()) else {
            continue;
        };
        if !has_scene {
            // Loading a GLTF label separately can reload the file and replace the scene's entities.
            if let Some(scene) = models.get(motion.model.id()).and_then(|model| model.scenes.first()) {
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
                names.get(entity).is_ok_and(|name| name.as_str() == "muzzle_fx")
            });
            let pose_joints = ["hand_L", "hand_R", "leg_lower_L", "leg_lower_R"];
            for entity in children.iter_descendants(root) {
                if let Ok(name) = names.get(entity)
                    && let Some(index) = pose_joints.iter().position(|joint| name.eq_ignore_ascii_case(joint))
                {
                    motion.pose_joints[index] = Some(entity);
                }
            }
            motion.hands = children.iter_descendants(root).filter_map(|entity| {
                let name = names.get(entity).ok()?;
                if !matches!(name.as_str(), "hand_L" | "hand_R") {
                    return None;
                }
                let mut path = parents_to_root(entity, root, &parents);
                path.push(entity);
                Some(path)
            }).collect();
            motion.rig = Some(animation_root);
            continue;
        }

        let Some(entity) = motion.rig else {
            continue;
        };
        let set = &sets[&motion.model.id()];
        let duration = |gait: Gait| clips.get(&set.clips[gait as usize]).map_or(0., AnimationClip::duration);
        let present = &set.present;
        let indices = &set.indices;
        let Ok((mut player, Some(mut transitions))) = players.get_mut(entity) else {
            continue;
        };
        if director.paused || *actor_vis == Visibility::Hidden {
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
        let melee = director.last_melee[actor.slot].and_then(|tick| {
            let elapsed = ((director.clock - f64::from(tick)) / super::TICKS_PER_SECOND) as f32 * 1.05;
            (present[Gait::Melee as usize] && (0. ..duration(Gait::Melee)).contains(&elapsed))
                .then_some((tick, elapsed))
        });

        let locomotion = directional_gait(ground_velocity, speed, forward, motion.gait, flags.ducked);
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
        } else if (flags.ult_active || director.ult_glow[actor.slot] > 0.4) && present[Gait::Ult as usize] {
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
                    (old_duration > 0.).then(|| current.seek_time() / old_duration * duration(wanted))
                })
                .flatten();
            let fade_ms = match wanted {
                Gait::Slide | Gait::DashGround | Gait::Melee | Gait::Ult => 75,
                Gait::Air | Gait::DashAirForward | Gait::WallForward | Gait::WallLeft | Gait::WallRight => 90,
                _ => 125,
            };
            let anim = transitions.play(&mut player, node, Duration::from_millis(fade_ms));
            if !matches!(wanted, Gait::Death | Gait::DashGround | Gait::Melee
                | Gait::DashAirForward | Gait::DashAirBack | Gait::DashAirLeft | Gait::DashAirRight) {
                anim.repeat();
            }
            let start_time = match wanted {
                Gait::Death => actor.death_age.map(|age| (age * 1.05).min(duration(wanted))),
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
                Gait::Forward | Gait::Back | Gait::Left | Gait::Right => (speed / 3.2).clamp(0.7, 1.7),
                Gait::CrouchForward | Gait::CrouchBack | Gait::CrouchLeft | Gait::CrouchRight => {
                    (speed / 2.1).clamp(0.65, 1.5)
                }
                Gait::Slide | Gait::Zipline | Gait::ZiplineBoosted | Gait::Idle | Gait::CrouchIdle | Gait::Air => 1.0,
                _ => 1.05,
            };
            active.set_speed(rate);
        }

        // Keep the gun stance in the clip and steer the spine only for gameplay aim.
        let stance = stances.0.get(&motion.hero).copied().unwrap_or_default();
        let clip_stance_deg = match wanted {
            Gait::Idle => stance.idle,
            Gait::Forward | Gait::Back | Gait::Left | Gait::Right => stance.forward,
            Gait::Zipline | Gait::ZiplineBoosted | Gait::Slide | Gait::WallForward | Gait::WallLeft | Gait::WallRight => 0.,
            _ => stance.forward * 0.5,
        };
        let aim_delta_deg = angle_diff_deg(actor.aim_yaw, actor.body_yaw).clamp(-55., 55.);
        let target_yaw_offset = (aim_delta_deg - clip_stance_deg.clamp(-30., 30.) * 0.22).to_radians();
        let target_pitch = ((actor.aim_pitch + 180.).rem_euclid(360.) - 180.)
            .clamp(-65., 65.)
            .to_radians();

        let missing_direction = !present[wanted as usize]
            && matches!(wanted, Gait::Back | Gait::Left | Gait::Right
                | Gait::CrouchBack | Gait::CrouchLeft | Gait::CrouchRight)
            && speed > 0.3;
        let target_motion_yaw = if missing_direction {
            let local = actor_transform.rotation.inverse() * ground_velocity;
            local.x.atan2(local.z)
        } else { 0. };
        let (target_lean_x, target_lean_z, target_drop_y) = match wanted {
            Gait::Death if !present[Gait::Death as usize] => {
                let fall = (actor.death_age.unwrap_or_default() / 0.65).clamp(0., 1.);
                (-1.47 * fall * fall, 0.15 * fall, 0.22 * fall)
            }
            Gait::Death => (0., 0., 0.),
            _ if present[wanted as usize] => (0., 0., 0.),
            Gait::CrouchIdle | Gait::CrouchForward | Gait::CrouchBack
            | Gait::CrouchLeft | Gait::CrouchRight => {
                let crouch = if wanted == Gait::CrouchIdle {
                    present[Gait::CrouchIdle as usize]
                } else {
                    present[Gait::CrouchForward as usize]
                };
                (0., 0., if crouch { 0. } else { -0.10 })
            }
            Gait::Slide => {
                // Tilt back aggressively so slides read clearly even at 384x240.
                let fallback_drop = if present[Gait::Slide as usize] { 0.0 } else { -0.22 };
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
            .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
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

pub(super) fn restore_aim_layer(mut motions: Query<&mut Motion>, mut transforms: Query<&mut Transform>) {
    for mut motion in &mut motions {
        for chain in &mut motion.aim_bones {
            if let Some(rotation) = chain.animated_rotation.take()
                && let Ok(mut transform) = transforms.get_mut(chain.bone)
            {
                transform.rotation = rotation;
            }
        }
    }
}

pub(super) fn apply_aim_layer(
    time: Res<Time>,
    mut motions: Query<(Entity, &mut Motion)>,
    mut transforms: Query<&mut Transform>,
) {
    for (root, mut motion) in &mut motions {
        let target = motion.cable_grip.and_then(|contact| {
            motion.hands.iter().filter_map(|path| {
                let mut pose = Affine3A::IDENTITY;
                for &joint in path {
                    pose *= transforms.get(joint).ok()?.compute_affine();
                }
                let wrist = Vec3::from(pose.translation);
                (wrist.y > 0.65).then_some(wrist)
            }).min_by(|a, b| a.distance_squared(contact).total_cmp(&b.distance_squared(contact)))
                .map(|wrist| (contact - wrist).clamp_length_max(0.45))
        }).unwrap_or_default();
        motion.cable_offset = motion.cable_offset.lerp(target, 1. - (-20. * time.delta_secs()).exp());
        if let Ok(mut transform) = transforms.get_mut(root) {
            transform.translation = Vec3::Y * motion.pose_height + motion.cable_offset;
        }
        if motion.rig.is_none() || motion.aim_bones.is_empty() {
            continue;
        }
        if matches!(
            motion.gait,
            Gait::Death | Gait::Stun | Gait::Zipline | Gait::ZiplineBoosted | Gait::Slide
        ) {
            continue;
        }
        let yaw = motion.aim_yaw_offset;
        let pitch = motion.aim_pitch;
        for chain in &mut motion.aim_bones {
            let mut parent_rot = Quat::IDENTITY;
            for &ancestor in &chain.ancestors {
                if let Ok(t) = transforms.get(ancestor) {
                    parent_rot *= t.rotation;
                }
            }
            let actor_delta = Quat::from_rotation_y(yaw * chain.weight)
                * Quat::from_rotation_x(pitch * chain.weight * 0.72);
            let local_delta = parent_rot.inverse() * actor_delta * parent_rot;
            if let Ok(mut bone_transform) = transforms.get_mut(chain.bone) {
                chain.animated_rotation = Some(bone_transform.rotation);
                bone_transform.rotation = (local_delta * bone_transform.rotation).normalize();
            }
        }
    }
}
