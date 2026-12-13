use bevy::{
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    math::Vec3A,
    prelude::*,
    transform::TransformSystems,
};

/// Bind-pose bounds are local to the primitive. DirectorPoseRoot cancels the
/// clip's baked travel, which moves the primitive but leaves the skinned body
/// near the replay position.
#[derive(Component)]
pub(crate) struct HeroPoseBounds {
    pub(super) pose_root: Entity,
    pub(super) bind: Aabb,
}

pub(super) fn register(app: &mut App) {
    app.add_systems(
        PostUpdate,
        update
            .after(TransformSystems::Propagate)
            .after(VisibilitySystems::VisibilityPropagate)
            .before(VisibilitySystems::CheckVisibility),
    );
}

fn update(
    roots: Query<(&Transform, &ChildOf)>,
    globals: Query<&GlobalTransform>,
    mut parts: Query<(
        &HeroPoseBounds,
        &GlobalTransform,
        &InheritedVisibility,
        &mut Aabb,
    )>,
) {
    for (part, mesh, visibility, mut bounds) in &mut parts {
        if !visibility.get() {
            continue;
        }
        let Ok((pose, parent)) = roots.get(part.pose_root) else {
            continue;
        };
        let updated = if pose.translation == Vec3::ZERO {
            part.bind
        } else {
            let Ok(parent) = globals.get(parent.parent()) else {
                continue;
            };
            cover_replay_position(part.bind, mesh, parent, pose.translation)
        };
        bounds.set_if_neq(updated);
    }
}

fn cover_replay_position(
    bind: Aabb,
    mesh: &GlobalTransform,
    pose_parent: &GlobalTransform,
    compensation: Vec3,
) -> Aabb {
    let world_offset = pose_parent
        .affine()
        .transform_vector3a(Vec3A::from(compensation));
    let offset_in_mesh = mesh.affine().matrix3.inverse() * -world_offset;
    if !offset_in_mesh.is_finite() {
        return bind;
    }
    // Keep the original bounds as well for accessories that do follow the
    // compensated root. This remains a normal bound for every camera.
    Aabb {
        center: bind.center + offset_in_mesh * 0.5,
        half_extents: bind.half_extents + offset_in_mesh.abs() * 0.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::CameraProjection;

    #[test]
    fn dash_root_correction_keeps_the_skinned_body_in_the_frustum() {
        let camera = GlobalTransform::from(
            Transform::from_xyz(0., 1., -1.5).looking_at(Vec3::Y * 0.72, Vec3::Y),
        );
        let frustum = PerspectiveProjection::default().compute_frustum(&camera);
        let bind = Aabb::from_min_max(Vec3::new(-0.4, 0., -0.3), Vec3::new(0.4, 1.8, 0.3));
        let parent = GlobalTransform::from(Transform::from_scale(Vec3::splat(0.3937)));
        let offset = Vec3::new(-0.15, 0., -6.5);
        let mesh = parent.mul_transform(Transform::from_translation(offset));
        assert!(frustum.intersects_obb(&bind, &parent.affine(), true, false));
        assert!(!frustum.intersects_obb(&bind, &mesh.affine(), true, false));
        let corrected = cover_replay_position(bind, &mesh, &parent, offset);
        assert!(frustum.intersects_obb(&corrected, &mesh.affine(), true, false));
        assert_eq!(
            cover_replay_position(bind, &parent, &parent, Vec3::ZERO),
            bind
        );
    }
}
