use super::{AimBoneChain, Motion, gait::Gait};
use bevy::{math::Affine3A, prelude::*};

pub(super) fn find_aim_bones(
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

pub(super) fn parents_to_root(
    entity: Entity,
    root: Entity,
    parents: &Query<&ChildOf>,
) -> Vec<Entity> {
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

pub(super) fn restore_aim_layer(
    mut motions: Query<&mut Motion>,
    mut transforms: Query<&mut Transform>,
) {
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
    mut motions: Query<(Entity, &mut Motion, &Visibility)>,
    mut transforms: Query<&mut Transform>,
) {
    for (root, mut motion, visibility) in &mut motions {
        if *visibility == Visibility::Hidden {
            continue;
        }
        let target = motion
            .cable_grip
            .and_then(|contact| {
                motion
                    .hands
                    .iter()
                    .filter_map(|path| {
                        let mut pose = Affine3A::IDENTITY;
                        for &joint in path {
                            pose *= transforms.get(joint).ok()?.compute_affine();
                        }
                        let wrist = Vec3::from(pose.translation);
                        (wrist.y > 0.65).then_some(wrist)
                    })
                    .min_by(|a, b| {
                        a.distance_squared(contact)
                            .total_cmp(&b.distance_squared(contact))
                    })
                    .map(|wrist| (contact - wrist).clamp_length_max(0.45))
            })
            .unwrap_or_default();
        motion.cable_offset = motion
            .cable_offset
            .lerp(target, 1. - (-20. * time.delta_secs()).exp());
        if let Ok(mut transform) = transforms.get_mut(root) {
            transform.translation = Vec3::Y * motion.pose_height + motion.cable_offset;
        }
        if motion.rig.is_none() || motion.aim_bones.is_empty() || motion.authored_action {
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
