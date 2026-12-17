//! Only the two geometry-backed health indicators should face the observer.
//! Keep the anchor at the original world height and keep the depth test.
use crate::cameras::Preview;
use bevy::{prelude::*, transform::TransformSystems};

pub(crate) const HALF_WIDTH: f32 = 0.28;
pub(crate) const HEIGHT: f32 = 0.92;
pub(crate) const HALF_DEPTH: f32 = 0.0275;
pub(super) const BACKGROUND: Vec3 = Vec3::new(1.06, 1.25, 1.06);
pub(super) const FILL: Vec3 = Vec3::new(1., 1., 1.12);

// Limit only the near-field size. Account for the front face of the deeper
// fill so a nearly coincident opponent cannot cover the spectator's view.
fn near_scale(depth: f32, actor_scale: f32, tan_x: f32) -> f32 {
    let fraction = 0.125 * tan_x;
    let extent = HALF_WIDTH * BACKGROUND.x + fraction * HALF_DEPTH * FILL.z;
    (fraction * depth.max(0.1) / (extent * actor_scale.max(1e-6))).min(1.)
}

#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bar {
    Background,
    Fill,
}

impl Bar {
    // The fill's Y scale is the actor scale, X is actor scale times health.
    // Move its centre while preserving the original left edge of the fill.
    fn offset(self, x: f32, y: f32) -> f32 {
        match self {
            Self::Background => 0.,
            Self::Fill => HALF_WIDTH * (x - y),
        }
    }

    pub(super) fn local(self, scale: Vec3, rotation: Quat) -> Transform {
        let shift = self.offset(scale.x, scale.y);
        Transform {
            translation: Vec3::Y * HEIGHT + rotation * (Vec3::X * shift),
            rotation,
            scale,
        }
    }

    fn layout(self, part: &Mat4, x: f32, y: f32) -> (Vec4, f32, f32) {
        let shift = self.offset(x, y);
        let anchor = part.w_axis - part.x_axis * (shift / x.max(1e-6));
        let actor_scale = match self {
            Self::Background => y / BACKGROUND.y,
            Self::Fill => y,
        };
        (anchor, shift, actor_scale)
    }

    /// Keep a full and a nearly-depleted bar at the same range. Per-part
    /// radii or shifted centres could otherwise cull the fill before the
    /// background and show an apparently empty bar. The sphere encloses both
    /// pieces, including the deeper fill, from any view. The per-view OBB
    /// still clips them individually to the edge of the screen.
    pub(crate) fn range_bounds(self, part: &Mat4) -> (Vec3, f32) {
        let (anchor, _, scale) = self.layout(part, part.x_axis.length(), part.y_axis.length());
        let extent = Vec3::new(
            HALF_WIDTH * BACKGROUND.x,
            HALF_DEPTH * BACKGROUND.y,
            HALF_DEPTH * FILL.z,
        );
        (anchor.truncate(), scale * extent.length())
    }

    /// The Grid has several simultaneous views. A single shared Transform
    /// would turn the bars toward only one of them. Recover the common anchor
    /// from the positively scaled child, then face each view independently.
    pub(crate) fn for_view(self, part: &Mat4, camera: &Mat4, tan_x: f32) -> Mat4 {
        let x = part.x_axis.length();
        let y = part.y_axis.length();
        let z = part.z_axis.length();
        let (anchor, shift, actor_scale) = self.layout(part, x, y);
        let depth = (camera.w_axis - anchor).dot(camera.z_axis);
        let factor = near_scale(depth, actor_scale, tan_x);
        Mat4::from_cols(
            camera.x_axis * (x * factor),
            camera.y_axis * (y * factor),
            camera.z_axis * (z * factor),
            anchor + camera.x_axis * (shift * factor),
        )
    }
}

pub(crate) fn register(app: &mut App) {
    app.add_systems(PostUpdate, face_focus.before(TransformSystems::Propagate));
}

// Focus has a single Bevy camera. Read the current frame's local rotation,
// not the previous GlobalTransform: an abrupt cut must not flip HP for a frame.
fn face_focus(
    views: Query<(&Preview, &Camera, &Transform, &Projection), Without<Bar>>,
    parents: Query<&Transform, Without<Bar>>,
    mut bars: Query<(&Bar, &ChildOf, &mut Transform)>,
) {
    let Some((_, _, eye, projection)) = views
        .iter()
        .find(|(preview, camera, _, _)| preview.slot.is_none() && camera.is_active)
    else {
        return;
    };
    let tan_x = 1. / projection.get_clip_from_view().x_axis.x.max(0.0001);
    for (&bar, owner, mut local) in &mut bars {
        let Ok(parent) = parents.get(owner.parent()) else {
            continue;
        };
        let rotation = parent.rotation.inverse() * eye.rotation;
        let center = parent.transform_point(Vec3::Y * HEIGHT);
        let depth = (center - eye.translation).dot(*eye.forward());
        let factor = near_scale(depth, parent.scale.y, tan_x);
        // Recreate the natural size, never scale an already limited frame.
        let scale = match bar {
            Bar::Background => BACKGROUND,
            Bar::Fill => FILL.with_x(local.scale.x / local.scale.y.max(1e-6)),
        };
        let aligned = bar.local(scale * factor, rotation);
        local.set_if_neq(aligned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        camera::{CameraProjection, primitives::Aabb},
        math::Affine3A,
    };
    use std::f32::consts::{FRAC_PI_2, PI};

    fn assert_same(a: Mat4, b: Mat4) {
        for (lhs, rhs) in a.to_cols_array().into_iter().zip(b.to_cols_array()) {
            assert!((lhs - rhs).abs() < 2e-5, "{lhs} != {rhs}");
        }
    }

    #[test]
    fn hp_faces_each_camera_and_keeps_left_edge_even_from_behind() {
        let local = |part: Bar, scale| part.local(scale, Quat::IDENTITY).to_matrix();
        for yaw in [0., FRAC_PI_2, PI, 1.31] {
            for pitch in [-1.57, 0., 1.57] {
                let view = Mat4::from_quat(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.));
                for factor in [0.1, 1., 4.] {
                    let center = view.transform_vector3(-Vec3::Z * 10.);
                    let actor = Mat4::from_scale_rotation_translation(
                        Vec3::splat(factor),
                        Quat::from_rotation_y(1.05),
                        center - Vec3::Y * HEIGHT * factor,
                    );
                    let camera = |part: Bar, scale| {
                        view.inverse() * part.for_view(&(actor * local(part, scale)), &view, 1.)
                    };
                    let bg = camera(Bar::Background, Vec3::new(1.06, 1.25, 1.06));
                    let bg_front = bg.transform_point3(Vec3::Z * HALF_DEPTH).z;
                    for hp in [0.02, 0.25, 0.5, 1.] {
                        let fill = camera(Bar::Fill, Vec3::new(hp, 1., 1.12));
                        let left = fill.transform_point3(Vec3::new(-HALF_WIDTH, 0., HALF_DEPTH));
                        let right = fill.transform_point3(Vec3::new(HALF_WIDTH, 0., HALF_DEPTH));
                        assert!((left.x + HALF_WIDTH * factor).abs() < 1e-5);
                        assert!((right.x - left.x - 2. * HALF_WIDTH * hp * factor).abs() < 1e-5);
                        assert!((right.z - left.z).abs() < 1e-5);
                        // In front of its frame, but still behind a wall 20 cm nearer.
                        assert!(left.z > bg_front && left.z < -9.8);
                    }
                }
            }
        }
    }

    #[test]
    fn hp_focus_cut_uses_current_camera_and_matches_independent_atlas_pose() {
        let mut app = App::new();
        app.add_plugins(TransformPlugin);
        register(&mut app);
        let owner = Transform::from_xyz(-3., 1., 7.)
            .with_rotation(Quat::from_rotation_y(1.2))
            .with_scale(Vec3::splat(1.3));
        let local = Bar::Fill.local(Vec3::new(0.25, 1., 1.12), Quat::IDENTITY);
        let fill = app.world_mut().spawn((Bar::Fill, local)).id();
        app.world_mut().spawn(owner).add_child(fill);
        let projection = PerspectiveProjection::default();
        let tan_x = 1. / projection.get_clip_from_view().x_axis.x;
        let camera = app
            .world_mut()
            .spawn((
                Preview { slot: None },
                Camera::default(),
                Transform::IDENTITY,
                Projection::Perspective(projection),
            ))
            .id();
        let base = owner.to_matrix() * local.to_matrix();
        let center = owner.transform_point(Vec3::Y * HEIGHT);
        for (yaw, distance) in [(0., 10.), (PI, 0.5), (FRAC_PI_2, 0.5), (0., 10.)] {
            let mut view = Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, yaw, 0.29, 0.));
            view.translation = center + view.rotation * (Vec3::Z * distance);
            *app.world_mut().get_mut::<Transform>(camera).unwrap() = view;
            app.update();
            let pose = app
                .world()
                .get::<GlobalTransform>(fill)
                .unwrap()
                .to_matrix();
            assert_same(pose, Bar::Fill.for_view(&base, &view.to_matrix(), tan_x));
            assert_same(pose, Bar::Fill.for_view(&pose, &view.to_matrix(), tan_x));
        }
    }

    #[test]
    fn hp_culling_follows_the_drawn_box_at_either_screen_edge() {
        let extents = Vec3::new(HALF_WIDTH, HALF_DEPTH, HALF_DEPTH);
        let bounds = Aabb::from_min_max(-extents, extents);
        for (angle, aspect) in [
            (67_f32, 1.6),
            (63., 16. / 9.),
            (63., 9. / 16.),
            (63., 21. / 9.),
        ] {
            let projection = PerspectiveProjection {
                fov: angle.to_radians(),
                aspect_ratio: aspect,
                ..default()
            };
            let edge = (projection.fov * 0.5).tan() * aspect * 10.;
            let frustum = projection.compute_frustum(&GlobalTransform::IDENTITY);
            let visible = |m| frustum.intersects_obb(&bounds, &Affine3A::from_mat4(m), true, false);
            for sign in [-1., 1.] {
                for (offset, should_draw) in [(0.16, true), (0.6, false)] {
                    let side_on = Mat4::from_rotation_translation(
                        Quat::from_rotation_y(FRAC_PI_2),
                        Vec3::new((edge + offset) * sign, 0., -10.),
                    );
                    let part = Bar::Fill.for_view(&side_on, &Mat4::IDENTITY, edge / 10.);
                    assert_eq!(visible(part), should_draw);
                    if aspect < 1.0 && should_draw {
                        assert!(
                            !visible(side_on),
                            "old unrotated bounds would reject a visible strip"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hp_fill_and_frame_share_range_even_at_grid_cutoff() {
        let identity = Quat::IDENTITY;
        let half = Vec3::new(HALF_WIDTH, HALF_DEPTH, HALF_DEPTH);
        let distance = 45. + 1.5;
        let old_fill = (half * FILL.with_x(0.5)).length();
        let old_frame = (half * BACKGROUND).length();
        assert!(distance + old_fill < 46.74 && distance + old_frame > 46.74);

        for scale in [0.1, 1., 4.] {
            for yaw in [0., FRAC_PI_2, PI, 0.67] {
                for depth in [0.25, 10., 46.74, 46.95, 48.] {
                    let center = Vec3::new(0., 0., -depth);
                    let actor = Mat4::from_scale_rotation_translation(
                        Vec3::splat(scale),
                        Quat::from_rotation_y(yaw),
                        center - Vec3::Y * HEIGHT * scale,
                    );
                    let frame = actor * Bar::Background.local(BACKGROUND, identity).to_matrix();
                    let (origin, radius) = Bar::Background.range_bounds(&frame);
                    let inside = origin.length() <= distance + radius;
                    if scale == 1. && depth == 46.74 {
                        assert!(inside);
                    }
                    for hp in [0.02, 0.25, 0.5, 0.95, 1.] {
                        let fill = actor * Bar::Fill.local(FILL.with_x(hp), identity).to_matrix();
                        let (pos, r) = Bar::Fill.range_bounds(&fill);
                        assert!(pos.distance(origin) < 1e-5 && (r - radius).abs() < 1e-5);
                        assert_eq!(pos.length() <= distance + r, inside);
                        let view = Bar::Fill.for_view(&fill, &Mat4::IDENTITY, 1.06);
                        for sign in [-1., 1.] {
                            let point = view.transform_point3(half * sign);
                            assert!(point.distance(pos) <= r + 1e-5);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hp_near_limit_respects_fraction_and_preserves_normal_distance() {
        for tan_x in [0.34, 1.06, 1.09, 2.36] {
            for depth in [0.12, 0.18, 0.5, 1., 2.4, 10., 40.] {
                for scale in [0.1, 1., 4.] {
                    let k = near_scale(depth, scale, tan_x);
                    assert!(k > 0. && k <= 1.);
                    if depth >= 2.4 && scale == 1. && tan_x >= 1. {
                        assert_eq!(k, 1.);
                    }
                    let front = depth - HALF_DEPTH * scale * k * FILL.z;
                    assert!(front > 0.1);
                    let width = HALF_WIDTH * BACKGROUND.x * scale * k / (front * tan_x);
                    assert!(width <= 0.125001);
                }
            }
        }
    }
}
