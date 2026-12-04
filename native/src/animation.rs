use std::collections::HashMap;
use std::time::Duration;

use bevy::{
    animation::{AnimationPlayer, graph::AnimationGraphHandle, transition::AnimationTransitions},
    gltf::Gltf,
    prelude::*,
};

use super::Director;

pub(super) const SOURCE_INCHES_PER_METER: f32 = 1. / 0.0254;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gait {
    Idle = 0,
    Forward,
    Back,
    Left,
    Right,
    Zipline,
}

const CLIPS: [&str; 6] = ["idle", "forward", "back", "left", "right", "zipline"];

#[derive(Component)]
pub(super) struct Motion {
    model: Handle<Gltf>,
    velocity: Vec3,
    gait: Gait,
    rig: Option<(Entity, [AnimationNodeIndex; CLIPS.len()])>,
}

impl Motion {
    pub(super) fn new(model: Handle<Gltf>) -> Self {
        Self {
            model,
            velocity: Vec3::ZERO,
            gait: Gait::Idle,
            rig: None,
        }
    }

    pub(super) fn ready(&self, assets: &AssetServer) -> bool {
        self.rig.is_some() && assets.is_loaded_with_dependencies(self.model.id())
    }

    pub(super) fn riding(&self) -> bool {
        self.gait == Gait::Zipline
    }
}

pub(super) struct AnimationSet {
    graph: Handle<AnimationGraph>,
    indices: [AnimationNodeIndex; CLIPS.len()],
}

impl AnimationSet {
    fn new(model: &Gltf, graphs: &mut Assets<AnimationGraph>) -> Option<Self> {
        let idle = model.named_animations.get("idle")?;
        let forward = model.named_animations.get("forward").unwrap_or(idle);
        let (graph, indices) = AnimationGraph::from_clips(CLIPS.map(|name| {
            let fallback = if name == "idle" || name == "zipline" {
                idle
            } else {
                forward
            };
            model.named_animations.get(name).unwrap_or(fallback).clone()
        }));
        Some(Self {
            graph: graphs.add(graph),
            indices: indices.try_into().ok()?,
        })
    }
}

fn gait(velocity: Vec3, speed: f32, forward: Vec3, previous: Gait) -> Gait {
    let move_threshold = if previous == Gait::Idle { 0.55 } else { 0.32 };
    if speed < move_threshold {
        return Gait::Idle;
    }
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    if along.abs() >= sideways.abs() {
        if along > 0. {
            Gait::Forward
        } else {
            Gait::Back
        }
    } else if sideways > 0. {
        Gait::Right
    } else {
        Gait::Left
    }
}

pub(super) fn animate(
    mut commands: Commands,
    director: Res<Director>,
    tracks: Res<crate::ziplines::Tracks>,
    time: Res<Time>,
    mut instances: Query<(Entity, &ChildOf, &mut Motion)>,
    actors: Query<(&crate::view::Actor, &Transform)>,
    children: Query<&Children>,
    models: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut sets: Local<HashMap<AssetId<Gltf>, AnimationSet>>,
    mut players: Query<(&mut AnimationPlayer, Option<&mut AnimationTransitions>)>,
) {
    let dt = time.delta_secs().clamp(0.0001, 0.1);
    for (root, parent, mut motion) in &mut instances {
        let Ok((actor, transform)) = actors.get(parent.parent()) else {
            continue;
        };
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
            motion.rig = Some((animation_root, set.indices));
            continue;
        }

        let Some((entity, indices)) = motion.rig else {
            continue;
        };
        let Ok((mut player, Some(mut transitions))) = players.get_mut(entity) else {
            continue;
        };
        let position = transform.translation;
        if director.paused {
            player.pause_all();
            continue;
        }
        player.resume_all();
        motion.velocity = motion.velocity.lerp(actor.velocity, 1. - (-12. * dt).exp());
        let ground_velocity = motion.velocity.with_y(0.);
        let speed = ground_velocity.length();
        let wanted = if tracks.riding(position, actor.velocity, motion.riding()) {
            Gait::Zipline
        } else {
            gait(
                ground_velocity,
                speed,
                transform.rotation * Vec3::Z,
                motion.gait,
            )
        };
        let node = indices[wanted as usize];
        if wanted != motion.gait {
            transitions
                .play(&mut player, node, Duration::from_millis(140))
                .repeat();
            motion.gait = wanted;
        }
        if let Some(active) = player.animation_mut(node) {
            active.set_speed(if wanted == Gait::Idle || wanted == Gait::Zipline {
                1.
            } else {
                (speed / 3.2).clamp(0.65, 1.6)
            });
        }
    }
}
