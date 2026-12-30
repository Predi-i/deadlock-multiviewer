use bevy::prelude::*;

use crate::camera_clip::CameraClip;

// Circumscribe the *whole* near rectangle about the camera centre, so a
// change of look direction can't invalidate the contact. At near = 0.1,
// near * sqrt(1 + tan(fov/2)^2 * (1 + aspect^2)) rounds up to 0.161 for
// both Grid (67 deg, 16:10) and Focus (63 deg, 16:9).
pub(super) const HULL: f32 = 0.161;
pub(super) const NEAR: f32 = 0.1;
const INNER_CONE: f32 = 27_f32.to_radians();

// For a tip within HULL of the pivot, its distance to the chest is at least
// eye.distance(chest) - HULL. Inside the framing cone, even the edge of that
// cone must leave more than NEAR of forward depth. Gate the whole redirect,
// not just its endpoint: repeated partial moves also change the next start.
static MIN_PIVOT_TO_CHEST: std::sync::LazyLock<f32> =
    std::sync::LazyLock::new(|| HULL + NEAR / INNER_CONE.cos());

#[derive(Clone, Copy)]
pub(super) struct Boom {
    eye: Vec3,
    primary: Vec3,
    target: Vec3,
    pub(super) resolved: Vec3,
}

fn constrained(clip: &CameraClip, eye: Vec3, primary: Vec3) -> Vec3 {
    let safe = clip.slide(eye, primary, HULL);
    if safe == primary {
        return primary;
    }
    // A horizontal authored boom can be pushed into the character. Replace
    // lost reach continuously with headroom, subject to the same ceiling and
    // corner checks. A short *authored* zoom is not itself an obstruction.
    let lift = eye.distance(primary).min(0.65) - eye.distance(safe);
    if lift > 0. {
        clip.slide(eye, safe + Vec3::Y * lift, HULL)
    } else {
        safe
    }
}

// Carry only the collision correction into the current authored boom frame.
// World up fixes the roll even for a half-turn. Without a usable frame,
// discard the history and use this frame's already constrained endpoint.
fn contact_offset(last: Boom, arm: Vec3) -> Option<Vec3> {
    let old = last.primary - last.eye;
    let offset = last.resolved - last.primary;
    if old == arm {
        return (arm != Vec3::ZERO).then_some(offset);
    }
    let frame = |v: Vec3| {
        let back = v.try_normalize()?;
        let right = Vec3::Y.cross(back).try_normalize()?;
        Some(Mat3::from_cols(right, back.cross(right), back))
    };
    let local = frame(old)?.transpose() * offset;
    // Keep at most the same fraction of lost reach on zoom-in, without
    // amplifying a graze on zoom-out.
    let scale = (arm.length() / old.length()).min(1.);
    Some(frame(arm)? * local * scale)
}

// Both endpoints can clear the chest while the release between them clips it.
// Check this frame's straight segment with the full, look-independent near hull.
fn release_overlaps_chest(tip: Vec3, target: Vec3, chest: Vec3) -> bool {
    let path = target - tip;
    let offset = chest - tip;
    let len_sq = path.length_squared();
    let t = if len_sq > 0. {
        (offset.dot(path) / len_sq).clamp(0., 1.)
    } else {
        0.
    };
    (offset - path * t).length_squared() <= HULL * HULL
}

pub(super) fn follow(
    clip: &CameraClip,
    previous: Option<Boom>,
    eye: Vec3,
    primary: Vec3,
    chest: Vec3,
    dt: f32,
) -> Boom {
    let target = match previous {
        Some(last) if last.eye == eye && last.primary == primary => last.target,
        _ => constrained(clip, eye, primary),
    };
    let mut resolved = target;
    if let Some(last) = previous
        && last.resolved != last.primary
        && let Some(offset) = contact_offset(last, primary - eye)
    {
        let start = primary + offset;
        let distance = start.distance(target);
        if distance.is_finite() && distance > 0.00005 {
            let release = 5. * dt;
            let gain = (1. - (-7.5 * dt).exp()).min(release / distance);
            let request = start.lerp(target, gain);
            resolved = clip.slide(eye, request, HULL);

            // Sliding a stale offset can carry the boom around the wrong face.
            // Within one release step of the hull, even slower compression
            // can leave a large sideways error relative to the remaining arm.
            let forced = start.distance(resolved);
            let reach = start.distance(eye);
            let near = reach < HULL + release && eye.distance(chest) > *MIN_PIVOT_TO_CHEST;
            if resolved != request && target != primary && (forced > release || near) {
                let direct = clip.stop(eye, primary, HULL);
                // A stop at an overlapped pivot cannot carry the shoulder.
                // Consider the tangent only if the wall alone moves the tip
                // farther than one release step. Otherwise keep the eased slide.
                let carried = (direct == eye && !near)
                    .then(|| clip.slide(eye, start, HULL))
                    .filter(|&tip| start.distance(tip) > release);
                if direct != eye
                    || carried.is_some_and(|tip| {
                        // A wall push as long as the remaining boom can swap shoulders.
                        start.distance(tip) >= reach || release_overlaps_chest(tip, target, chest)
                    })
                {
                    // Near the chest, redirecting a growing boom can reverse
                    // shoulder travel. A graze plus voluntary release can exceed
                    // the budget even when the wall alone barely moves the tip.
                    let releasing = direct != eye
                        && !near
                        && start.distance(chest) <= *MIN_PIVOT_TO_CHEST
                        && resolved.distance(eye) >= reach
                        && start.distance(clip.slide(eye, start, HULL)) <= release;
                    let delta = direct - start;
                    // Ignore roundoff in reach so a resting contact can release.
                    let shorter = direct.distance(eye) < HULL.min(reach - 1e-5);
                    if near && shorter && delta.length_squared() <= release * release {
                        // Ease the smaller of the forced step and target gap.
                        // Otherwise a growing gap can spend the entire forced
                        // step again on recentering each tick of a slow push.
                        let extra = gain * forced.min(distance);
                        let cost = delta.length() - forced;
                        resolved = if cost <= extra {
                            direct
                        } else {
                            // Blending the two endpoints also bounds the step
                            // by the same blend of their distances from start.
                            let partial = resolved.lerp(direct, extra / cost);
                            clip.slide(eye, partial, HULL)
                        };
                    } else if forced > release && !releasing {
                        // Redirect at most the forced distance. Re-sweep partial moves.
                        resolved = if delta.length_squared() <= forced * forced {
                            direct
                        } else {
                            clip.slide(eye, start + delta.clamp_length_max(forced), HULL)
                        };
                    }
                } else if let Some(carried) = carried {
                    resolved = carried;
                }
            }
        }
    }
    Boom {
        eye,
        primary,
        target,
        resolved,
    }
}

impl Boom {
    #[cfg(test)]
    pub(super) fn eye(self) -> Vec3 {
        self.eye
    }

    pub(super) fn frame(self, aim: Vec3, chest: Vec3) -> Transform {
        let mut pose = Transform::from_translation(self.resolved).looking_to(aim, Vec3::Y);
        if self.resolved != self.primary {
            // Correct only the excess angle outside an inner cone of both
            // frusta. No discrete overhead shot, no disappearing hero layer.
            let forward = pose.rotation * Vec3::NEG_Z;
            let body = (chest - self.resolved).normalize_or(forward);
            let angle = forward.angle_between(body);
            if angle > INNER_CONE {
                let arc = Quat::from_rotation_arc(forward, body);
                let amount =
                    (1. - INNER_CONE / angle).min(self.primary.distance(self.resolved) / NEAR);
                pose.rotation = Quat::IDENTITY.slerp(arc, amount) * pose.rotation;
            }
        }
        pose
    }
}

#[cfg(test)]
mod collision_regression {
    use super::*;
    use crate::{
        SLOT_COUNT,
        cameras::{CameraRigs, Preview, update_cameras},
        director::Director,
        match_state::Player,
        scene::map::MidtownReady,
        spatial::world,
        ziplines::Tracks,
    };
    use bevy::camera::visibility::RenderLayers;
    use std::time::Duration;

    fn wall(p: Vec3, along: Vec3) -> [[Vec3; 3]; 2] {
        let a = along * 8.;
        let b = Vec3::Y * 8.;
        [
            [p - a - b, p + a - b, p + a + b],
            [p - a - b, p + a + b, p - a + b],
        ]
    }

    fn app(focus: bool, triangles: Vec<[Vec3; 3]>) -> App {
        let mut director = Director::new("__camera_test__".into(), vec![], None);
        director.focus = focus;
        let mut time = Time::<Real>::default();
        time.advance_by(Duration::from_secs_f64(1. / 60.));
        let mut app = App::new();
        app.insert_resource(director)
            .insert_resource(time)
            .insert_resource(MidtownReady::ready_for_camera_test())
            .insert_resource(CameraClip::from_triangles(triangles))
            .init_resource::<Tracks>()
            .init_resource::<CameraRigs>()
            .add_systems(Update, update_cameras);
        app.world_mut().spawn((
            Preview {
                slot: (!focus).then_some(0),
            },
            Camera::default(),
            Transform::default(),
            RenderLayers::default(),
        ));
        app
    }

    fn step(app: &mut App, x: f32, z: f32) -> Transform {
        // Deliberately use the unprofiled fallback so changing the roster
        // can't silently change the repro geometry.
        let position = [x * 100., -z * 100., 0.];
        let player = Player {
            slot: 1,
            controller_index: 1,
            pawn_index: 11,
            hero: u32::MAX,
            team: 2,
            lane: 0,
            name: String::new(),
            position,
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            hp: 100,
            max_hp: 100,
            respawn_secs: None,
            hidden: false,
            scale: 1.,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: default(),
            animation: default(),
            pose_recipe: None,
            soul_bag: None,
        };
        app.world_mut().resource_mut::<Director>().timeline.shown[0] = Some(player);
        app.update();
        let state = app.world_mut();
        let mut query = state.query::<(&Camera, &RenderLayers, &Transform)>();
        let (camera, layers, transform) = query.single(state).unwrap();
        assert!(camera.is_active);
        assert!(
            layers.intersects(&RenderLayers::layer(1)),
            "hero hidden at {x},{z}"
        );
        assert!(!layers.intersects(&RenderLayers::layer(1 + SLOT_COUNT)));
        let mut relative = *transform;
        relative.translation -= world(position);
        relative
    }

    fn full(focus: bool) -> Vec3 {
        if focus {
            Vec3::new(-1.45, 1.10, 0.24)
        } else {
            Vec3::new(-1.90, 1.50, 0.19)
        }
    }

    fn check_frustum(t: Transform, focus: bool, rear: f32, side: f32) {
        let (fov, aspect): (f32, f32) = if focus { (63., 16. / 9.) } else { (67., 1.6) };
        let tan = (0.5 * fov.to_radians()).tan();
        let chest = t.rotation.inverse() * (Vec3::Y * 0.52 - t.translation);
        assert!(
            -chest.z > 0.1
                && chest.y.abs() < -chest.z * tan
                && chest.x.abs() < -chest.z * tan * aspect,
            "chest outside frustum {chest:?} from {t:?}"
        );
        let safe = |p: Vec3| p.x > -rear && p.z < side;
        assert!(safe(t.translation));
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                let p = t.transform_point(Vec3::new(x * tan * aspect, y * tan, -1.) * 0.1);
                assert!(safe(p), "near-plane corner {p:?} crossed {rear}, {side}");
            }
        }
    }

    fn no_jump(a: Transform, b: Transform) {
        assert!(
            a.translation.distance(b.translation) < 0.025
                && a.rotation.angle_between(b.rotation) < 2.0_f32.to_radians(),
            "a 0.4 Source unit step snapped the camera: {a:?} to {b:?}"
        );
    }

    #[test]
    fn profiled_boom_grazes_finite_wall_without_snapping_or_swapping() {
        let edge = Vec3::new(-0.4, 0., 0.314);
        let clip = CameraClip::from_triangles(wall(edge + Vec3::Z * 4., Vec3::Z * 0.5).to_vec());
        // Hero 27 at zero yaw and pitch, independent of mounted assets.
        let eye = Vec3::Y * 0.9;
        let primary = eye + Vec3::new(-1.07, 0., 0.38);
        let chest = Vec3::Y * 0.52;
        let mut last = follow(&clip, None, eye, primary, chest, 1. / 60.);
        assert_eq!(last.resolved, primary);
        let mut pose = last.frame(Vec3::X, chest);
        for i in (0..=15).chain(std::iter::repeat_n(15, 120)) {
            let pos = Vec3::Z * (0.004 * i as f32);
            last = follow(&clip, Some(last), eye + pos, primary + pos, chest + pos, 1. / 60.);
            let mut next = last.frame(Vec3::X, chest + pos);
            next.translation -= pos;
            no_jump(pose, next);
            // Signed XZ distance to the boom line is smallest at the leading edge.
            let arm = next.translation - eye;
            let clearance = (edge - pos).dot(Vec3::new(arm.z, 0., -arm.x).normalize());
            assert!(clearance >= HULL, "step {i}: clearance {clearance}");
            assert!(next.translation.z >= -0.001, "swapped shoulders: {next:?}");
            pose = next;
        }
    }

    #[test]
    fn release_half_turn_keeps_the_same_shoulder_and_lift() {
        let clip = CameraClip::from_triangles(wall(-Vec3::X * 0.4, Vec3::Z).to_vec());
        let eye = Vec3::Y * 0.9;
        let arm = Vec3::new(-1.07, 0., 0.38);
        let dt = 1. / 60.;
        let chest = Vec3::Y * 0.52;
        let pressed = follow(&clip, None, eye, eye + arm, chest, dt);
        let turned = follow(&clip, Some(pressed), eye, eye - arm, chest, dt);
        let rotated = (pressed.resolved - pressed.primary) * Vec3::new(-1., 1., -1.);
        let remaining = turned.resolved - turned.primary;
        assert!(rotated.y > 0. && turned.resolved.z < 0.);
        assert!(remaining.length() > 0. && remaining.length() < rotated.length());
        assert!(remaining.normalize().abs_diff_eq(rotated.normalize(), 1e-5));
        check_frustum(turned.frame(-Vec3::X, chest), true, 0.4, 10.);
    }

    #[test]
    fn zoom_during_release_cannot_cross_the_eye_or_amplify_contact() {
        let clip = CameraClip::from_triangles(wall(-Vec3::X * 0.9, Vec3::Z).to_vec());
        let dt = 1. / 60.;
        let chest_offset = -Vec3::Y * 0.38;
        let pressed = follow(&clip, None, Vec3::ZERO, -Vec3::X * 2., chest_offset, dt);
        let loss = pressed.resolved.distance(pressed.primary);
        assert!(loss > 1.);
        let eye = Vec3::X * 3.;
        for length in [0.5, 3.] {
            let primary = eye - Vec3::X * length;
            let released = follow(&clip, Some(pressed), eye, primary, eye + chest_offset, dt);
            let remaining = released.resolved.x - primary.x;
            assert!(remaining > 0. && remaining < loss);
            assert!(remaining / length < loss / 2.);
        }
    }

    #[test]
    fn unusable_contact_history_falls_back_to_the_current_safe_target() {
        let clip = CameraClip::from_triangles(wall(-Vec3::X * 0.9, Vec3::Z).to_vec());
        let eye = Vec3::ZERO;
        let primary = -Vec3::X * 2.;
        let chest = eye - Vec3::Y * 0.38;
        let expected = constrained(&clip, eye, primary);
        assert_ne!(expected, primary);
        for (old, resolved) in [
            (Vec3::ZERO, Vec3::X),
            (Vec3::Y, Vec3::X),
            (Vec3::Z, Vec3::splat(f32::INFINITY)),
        ] {
            let last = Boom {
                eye,
                primary: old,
                target: resolved,
                resolved,
            };
            let next = follow(&clip, Some(last), eye, primary, chest, 1. / 60.);
            assert_eq!(next.resolved, expected);
        }
    }

    #[test]
    fn profiled_boom_hits_a_solid_wall_immediately() {
        let clip = CameraClip::from_triangles(wall(-Vec3::X * 0.4, Vec3::Z).to_vec());
        let eye = Vec3::Y * 0.9;
        let primary = eye + Vec3::new(-1.07, 0., 0.38);
        let chest = Vec3::Y * 0.52;
        let dt = 1. / 60.;
        let clear = follow(&clip, None, eye + Vec3::X, primary + Vec3::X, chest + Vec3::X, dt);
        assert_eq!(clear.resolved, primary + Vec3::X);
        let pressed = follow(&clip, Some(clear), eye, primary, chest, dt).resolved;
        assert!((0.4 + pressed.x - HULL).abs() < 0.0002, "{pressed:?}");
        assert!((pressed.z - primary.z).abs() < 1e-5);
    }

    #[test]
    fn rear_wall_threshold_and_corner_remain_continuous() {
        for (focus, rear) in [(false, 0.633), (true, 0.643)] {
            let triangles = wall(-Vec3::X * rear, Vec3::Z);
            let mut view = app(focus, triangles.to_vec());
            let a = step(&mut view, 0., 0.);
            let b = step(&mut view, -0.004, 0.);
            no_jump(a, b);
            check_frustum(a, focus, rear, 10.);
            check_frustum(b, focus, rear - 0.004, 10.);
            let mut corner = triangles.to_vec();
            corner.extend(wall(Vec3::Z * 0.22, Vec3::X));
            let mut view = app(focus, corner);
            let mut last = step(&mut view, 0., 0.);
            for i in 1..=107 {
                let x = -0.004 * i as f32;
                let next = step(&mut view, x, 0.);
                no_jump(last, next);
                check_frustum(next, focus, rear + x, 0.22);
                last = next;
            }
        }
    }

    #[test]
    fn lateral_wall_does_not_swap_shoulders_or_cut_the_near_plane() {
        for focus in [false, true] {
            let mut view = app(focus, wall(Vec3::Z * 0.70, Vec3::X).to_vec());
            for _ in 0..120 {
                step(&mut view, 0., 0.);
            }
            let mut last = step(&mut view, 0., 0.);
            for i in 1..=125 {
                let z = 0.004 * i as f32;
                let next = step(&mut view, 0., z);
                no_jump(last, next);
                check_frustum(next, focus, 10., 0.70 - z);
                assert!(next.translation.z >= -0.001);
                last = next;
            }
        }
    }

    #[test]
    fn contact_is_immediate_release_is_eased_and_clear_space_is_unchanged() {
        for focus in [false, true] {
            let mut view = app(focus, wall(-Vec3::X * 0.22, Vec3::Z).to_vec());
            let target = full(focus);
            for _ in 0..120 {
                step(&mut view, 3., 0.);
            }
            let clear = step(&mut view, 3., 0.);
            assert!(clear.translation.abs_diff_eq(target, 0.0001));
            let pressed = step(&mut view, 0., 0.);
            check_frustum(pressed, focus, 0.22, 10.);
            let first = step(&mut view, 3., 0.);
            let delta = first.translation.distance(pressed.translation);
            assert!(delta > 0.01 && delta < 0.25, "first release delta {delta}");
            let mut error = first.translation.distance(target);
            for _ in 0..120 {
                let next = step(&mut view, 3., 0.);
                check_frustum(next, focus, 10., 10.);
                let next_error = next.translation.distance(target);
                assert!(next_error <= error + 0.0001);
                error = next_error;
            }
            assert!(error < 0.0001, "never recovered: {error}");
        }
    }

    #[test]
    fn teleport_and_absent_slot_do_not_inherit_the_last_wall() {
        for focus in [false, true] {
            let mut view = app(focus, wall(-Vec3::X * 0.63, Vec3::Z).to_vec());
            step(&mut view, 0., 0.);
            let reset = step(&mut view, 15., 0.);
            assert!(
                reset.translation.abs_diff_eq(full(focus), 0.0001),
                "teleport {reset:?}"
            );
            step(&mut view, 0., 0.);
            view.world_mut().resource_mut::<Director>().timeline.shown[0] = None;
            view.update();
            let reset = step(&mut view, 3., 0.);
            assert!(
                reset.translation.abs_diff_eq(full(focus), 0.0001),
                "gap {reset:?}"
            );
        }
    }
}

#[cfg(test)]
mod corner_history_tests {
    use super::*;
    use crate::spatial::aim;

    fn pass(sign: f32, corner: bool, speed: f32, phase: f32) {
        let mirror = Vec3::new(sign, 1., 1.);
        let forward = aim(20.6, 215.15);
        let right = forward.cross(Vec3::Y).normalize() * mirror;
        let forward = forward * mirror;
        let arm = -forward * 1.11 + right * 0.35;
        let edge = Vec3::new(0.38058, 0., -0.49844);
        let mut triangles = Vec::new();
        let mut face = |from: Vec3, to: Vec3| {
            let a = from * mirror;
            let b = to * mirror;
            let h = Vec3::Y * 4.;
            triangles.extend([[a - h, b - h, b + h], [a - h, b + h, a + h]]);
        };
        if corner {
            face(edge, edge + Vec3::X * 4.);
            face(edge, edge - Vec3::Z * 4.);
        } else {
            face(edge - Vec3::X * 4., edge + Vec3::X * 4.);
        }

        let clip = CameraClip::from_triangles(triangles);
        let mut last = None;
        let mut prior: Option<Transform> = None;
        let mut peak_step = 0_f32;
        let mut peak_turn = 0_f32;
        let mut min_side = f32::INFINITY;
        let turn = if corner { 11 } else { 0 };
        for i in (-12..=turn)
            .chain((-12..turn).rev())
            .chain(std::iter::repeat_n(-12, 120))
        {
            let pos = Vec3::new(0.008, 0., -speed) * (i as f32 + phase) * mirror;
            let eye = pos + Vec3::Y * 1.07;
            let chest = pos + Vec3::Y * 0.52;
            let boom = follow(&clip, last, eye, eye + arm, chest, 1. / 64.);
            let mut pose = boom.frame(forward, chest);

            // Independent swept-sphere oracle in XZ. The minimum distance
            // to the solid quadrant occurs at an endpoint or the projection
            // of the corner (the face regions have linear clearance).
            let gap = |p: Vec3| {
                let v = p * mirror - edge;
                let x = if corner { (-v.x).max(0.) } else { 0. };
                x.hypot(v.z.max(0.))
            };
            let ray = (boom.resolved - eye).with_y(0.);
            let t = (ray.dot(edge * mirror - eye) / ray.length_squared()).clamp(0., 1.);
            for p in [eye, eye + ray * t, boom.resolved] {
                assert!(gap(p) >= HULL - 1e-5, "step {i}: hull at {p:?}");
            }
            for (fov, aspect) in [(63_f32, 16. / 9.), (67., 1.6)] {
                let tan = (0.5 * fov.to_radians()).tan();
                let c = pose.rotation.inverse() * (chest - pose.translation);
                assert!(
                    -c.z > 0.1 && c.y.abs() < -c.z * tan && c.x.abs() < -c.z * tan * aspect,
                    "step {i}: chest at {c:?}"
                );
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        let p = pose.transform_point(Vec3::new(x * tan * aspect, y * tan, -1.) * 0.1);
                        assert!(gap(p) > 0., "step {i}: near plane at {p:?}");
                    }
                }
            }

            min_side = min_side.min((boom.resolved - eye).dot(right));
            pose.translation -= pos;
            if let Some(old) = prior {
                peak_step = peak_step.max(pose.translation.distance(old.translation));
                peak_turn = peak_turn.max(pose.rotation.angle_between(old.rotation).to_degrees());
            }
            prior = Some(pose);
            last = Some(boom);
        }
        let end = last.unwrap();
        assert_eq!(end.resolved, end.primary, "release did not settle");
        assert!(
            peak_step < 0.18 && peak_turn < 6. && min_side > -0.1,
            "step={peak_step}, turn={peak_turn}, shoulder={min_side}"
        );
    }

    #[test]
    fn slow_compression_cannot_spend_a_full_release_step_on_recentering() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        let dt = 1. / 64.;
        let eye = Vec3::X * (HULL + 0.152);
        let forward = Vec3::new(1., 0.32, 0.).normalize();
        for side in [0.08, -0.08] {
            let arm = Vec3::new(-1., -0.32, side);
            for step in [0.004, 0.002] {
                let before = eye + Vec3::X * step;
                let old_chest = before - Vec3::Y * 0.38;
                let chest = eye - Vec3::Y * 0.38;
                let last = follow(&clip, None, before, before + arm, old_chest, dt);
                let old = last.frame(forward, old_chest);
                let next = follow(&clip, Some(last), eye, eye + arm, chest, dt);
                let pose = next.frame(forward, chest);
                let travel = (pose.translation - eye).distance(old.translation - before);
                let turn = pose.rotation.angle_between(old.rotation).to_degrees();
                assert!(next.resolved.x >= HULL - 1e-5);
                assert!(travel <= 2. * step && turn < 2., "travel={travel}, turn={turn}");
                // Make partial progress toward the boom line, without crossing it.
                let z = next.resolved.z * side.signum();
                assert!(z < last.resolved.z.abs() && z > side.abs() * (eye.x - HULL));
            }
        }
    }

    #[test]
    fn overlapped_pivot_does_not_carry_the_camera_inside_the_near_plane() {
        check_overlapped_pivot(aim(-25.3, -21.), &[0.26], 0.14);
    }

    #[test]
    fn overlapped_pivot_keeps_chest_depth_while_easing_in_place() {
        // Both the carried tip and the target clear the near plane.
        check_overlapped_pivot(aim(-29.9, -13.7), &[0.50, 0.38, 0.26], 0.14);
    }

    #[test]
    fn overlapped_pivot_keeps_chest_depth_while_backing_away() {
        let path = [
            0.36, 0.24, 0.14, 0.14, 0.14, 0.14, // press and hold
            0.26, 0.38, 0.50, 0.62, 0.74, 0.86, 0.98, 1.10, 1.22, 1.34,
        ];
        check_overlapped_pivot(aim(-27.5, -25.), &path, 1.34);
    }

    fn check_overlapped_pivot(forward: Vec3, path: &[f32], hold: f32) {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        let arm = -forward * 1.07 + forward.cross(Vec3::Y).normalize() * 0.38;
        for sign in [1., -1.] {
            let mirror = Vec3::new(1., 1., sign);
            let mut last = None;
            let steps = path.iter().copied().chain(std::iter::repeat_n(hold, 121));
            for (i, x) in steps.enumerate() {
                let eye = Vec3::X * x;
                let chest = eye - Vec3::Y * 0.38;
                let next = follow(&clip, last, eye, eye + arm * mirror, chest, 1. / 64.);
                let pose = next.frame(forward * mirror, chest);
                let body = pose.rotation.inverse() * (chest - pose.translation);
                assert!(-body.z > NEAR, "step={i}, side={sign}, chest={body:?}");
                assert!(next.resolved.x >= HULL - 1e-5);
                last = Some(next);
            }
            let held = last.unwrap();
            assert!(held.resolved.abs_diff_eq(held.target, 1e-4));
        }
    }

    #[test]
    fn overlapped_pivot_does_not_swap_shoulders_on_a_fast_push() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        // Hero 27's standing zoom. Mirror the shoulder with the aim.
        let forward = aim(-26.7, -33.8);
        let right = forward.cross(Vec3::Y).normalize();
        let arm = -forward * 0.73 + right * 0.38;
        for sign in [1., -1.] {
            let mirror = Vec3::new(1., 1., sign);
            let mut last = None;
            let path = [0.465, 0.103, 0.465, 0.827];
            let steps = path.into_iter().chain(std::iter::repeat_n(1.189, 121));
            for (i, x) in steps.enumerate() {
                let eye = Vec3::X * x;
                let chest = eye - Vec3::Y * 0.38;
                let next = follow(&clip, last, eye, eye + arm * mirror, chest, 1. / 30.);
                let side = (next.resolved - eye).dot(right * mirror);
                assert!(side >= -1e-5, "step={i}, mirror={sign}, shoulder={side}");
                let pose = next.frame(forward * mirror, chest);
                let body = pose.rotation.inverse() * (chest - pose.translation);
                assert!(-body.z > NEAR, "step={i}, mirror={sign}, chest={body:?}");
                assert!(next.resolved.x >= HULL.min(x) - 1e-5);
                last = Some(next);
            }
            let held = last.unwrap();
            assert_eq!(held.resolved, held.primary);
        }
    }

    #[test]
    fn overlapped_pivot_keeps_the_shoulder_then_resumes_release() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        let dt = 1. / 64.;
        for side in [0.23, -0.23] {
            let arm = Vec3::new(-1., -0.32, side);
            let step = |last, x: f32| {
                let eye = Vec3::X * x;
                let chest = eye - Vec3::Y * 0.38;
                follow(&clip, last, eye, eye + arm, chest, dt)
            };
            let before = step(None, 0.24);
            let hit = step(Some(before), 0.14);
            assert!(before.resolved.distance(before.eye) > HULL + 5. * dt);
            assert_eq!(clip.stop(hit.eye, hit.primary, HULL), hit.eye);
            // The wall alone forces 0.10 m of travel, more than one release
            // step. It requires no change in either tangential coordinate.
            assert!(hit.resolved.x >= HULL - 1e-5);
            assert!(hit.resolved.distance(before.resolved) < 1e-5, "{:?}", hit.resolved);

            let mut held = step(Some(hit), 0.14);
            assert!(held.resolved.distance(held.target) < hit.resolved.distance(hit.target));
            for _ in 0..120 {
                held = step(Some(held), 0.14);
            }
            assert_eq!(held.resolved, held.target);
            for _ in 0..120 {
                held = step(Some(held), 1.3);
            }
            assert_eq!(held.resolved, held.primary);
        }
    }

    #[test]
    fn grazing_release_does_not_redirect_voluntary_shoulder_travel() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        let dt = 1. / 64.;
        let release = 5. * dt;
        for side in [-1., 1.] {
            let arm = Vec3::new(-1.2, -0.6, side * 0.9);
            let forward = Vec3::new(1., 0.5, -side * 0.4).normalize();
            let step = |last, gap: f32| {
                let eye = Vec3::X * (HULL + gap);
                let chest = eye - Vec3::Y * 0.2;
                let boom = follow(&clip, last, eye, eye + arm, chest, dt);
                let pose = boom.frame(forward, chest);
                assert!(boom.resolved.x >= HULL - 1e-5);
                assert!((pose.rotation.inverse() * (chest - pose.translation)).z < -NEAR);
                boom
            };
            // Build real compression history, then ease off or keep pushing.
            let mut pressed = step(None, 1.06);
            for i in (1..=9).rev() {
                pressed = step(Some(pressed), 0.06 + 0.1 * i as f32);
            }
            for (gap, hard) in [(0.14, false), (0.06, true)] {
                let mut next = step(Some(pressed), gap);
                let start = next.eye + (pressed.resolved - pressed.eye);
                assert!(start.distance(next.eye - Vec3::Y * 0.2) < *MIN_PIVOT_TO_CHEST);
                // Both slides extend the boom and exceed the release step,
                // but the wall alone pushes by only 2 cm in the first case.
                let request = start + (next.target - start).clamp_length_max(release);
                let slide = request.with_x(pressed.resolved.x);
                assert!(slide.distance(next.eye) > start.distance(next.eye));
                assert!(slide.distance(start) > release);
                assert_eq!(HULL - start.x > release, hard);
                if hard {
                    assert!(next.resolved.z.abs() < start.z.abs());
                } else {
                    assert!(next.resolved.distance(slide) < 1e-5, "{:?}", next.resolved);
                }
                for _ in 0..120 {
                    next = step(Some(next), gap);
                }
                assert_eq!(next.resolved, next.target);
            }
        }
    }

    #[test]
    fn short_boom_recenters_only_within_the_release_budget() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        let dt = 1. / 64.;
        let before = Vec3::X * (HULL + 0.12);
        let eye = Vec3::X * (HULL + 0.05);
        // Both approaches force 0.07 of travel, just under one release step.
        // Only the narrower shoulder can afford to return to the boom line.
        // The authored ray reaches the padded plane at 5% of its length.
        for (side, expected) in [(0.08, 0.08), (0.03, 0.03 * 0.05)] {
            let arm = Vec3::new(-1., -0.32, side);
            let old_chest = before - Vec3::Y * 0.38;
            let chest = eye - Vec3::Y * 0.38;
            let last = follow(&clip, None, before, before + arm, old_chest, dt);
            let next = follow(&clip, Some(last), eye, eye + arm, chest, dt);
            let start = eye + (last.resolved - before);
            assert!(next.resolved.distance(start) <= 5. * dt);
            assert!(next.resolved.x >= HULL - 1e-5);
            assert!((next.resolved.z - expected).abs() < 1e-5, "{:?}", next.resolved);
        }
    }

    #[test]
    fn corner_crossing_does_not_drag_the_camera_around_the_old_face() {
        pass(1., true, 0.106, 0.);
    }

    #[test]
    fn reflected_corner_crossing_keeps_the_same_continuity() {
        pass(-1., true, 0.106, 0.);
    }

    #[test]
    fn shoulder_release_does_not_depend_on_the_first_contact_frame() {
        // The same corner can land on either face between successive samples.
        for sign in [-1., 1.] {
            for speed in [0.096, 0.106, 0.110, 0.118] {
                for phase in [0., 0.25, 0.5, 0.75] {
                    pass(sign, true, speed, phase);
                }
            }
        }
    }

    #[test]
    fn flat_wall_contact_and_release_remain_continuous() {
        pass(1., false, 0.106, 0.);
    }

    #[test]
    fn crouched_zoom_keeps_the_chest_in_frame_through_sustained_compression() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(0., -2., -2.),
            Vec3::new(0., -2., 2.),
            Vec3::new(0., 2., 0.),
        ]]);
        // Hero 27's crouched zoom, translated to eye height zero. Mirror
        // the aim and shoulder together so both see the same wall contact.
        for sign in [1., -1.] {
            let mirror = Vec3::new(1., 1., sign);
            for (pitch, yaw, step, end) in [
                (-24., -25., 0.004_f32, 40),
                (-24., -25., 0.002, 80),
                (-26., -24., 0.004, 40),
                (-24., -25., 0.020, 8),
                (-24., -25., 0.040, 4),
            ] {
                let forward = aim(pitch, yaw);
                let right = forward.cross(Vec3::Y).normalize() * mirror;
                let forward = forward * mirror;
                let arm = -forward * 0.73 + right * 0.38;
                let mut last = None;
                let mut prior: Option<Transform> = None;
                let mut peak_turn = 0_f32;
                let mut peak_step = 0_f32;
                let mut min_depth = f32::INFINITY;
                // Compress from 0.20 to 0.04 beyond padding, pause, then
                // back away until the authored boom clears and settles.
                let clear = -4 * end;
                for i in (0..=end)
                    .chain(std::iter::repeat_n(end, 120))
                    .chain((clear..end).rev())
                    .chain(std::iter::repeat_n(clear, 120))
                {
                    let eye = Vec3::X * (HULL + 0.200 - step * i as f32);
                    let chest = eye - Vec3::Y * 0.08;
                    let boom = follow(&clip, last, eye, eye + arm, chest, 1. / 64.);
                    let mut pose = boom.frame(forward, chest);
                    assert!(boom.resolved.x >= HULL - 1e-5);
                    let c = pose.rotation.inverse() * (chest - pose.translation);
                    min_depth = min_depth.min(-c.z);
                    for (fov, aspect) in [(63_f32, 16. / 9.), (67., 1.6)] {
                        let y = -c.z * (0.5 * fov.to_radians()).tan();
                        assert!(c.y.abs() < y && c.x.abs() < y * aspect, "i={i}: {c:?}");
                    }
                    pose.translation -= eye;
                    assert!(pose.translation.dot(right) > 0.);
                    if let Some(old) = prior {
                        peak_step = peak_step.max(pose.translation.distance(old.translation));
                        let turn = pose.rotation.angle_between(old.rotation).to_degrees();
                        peak_turn = peak_turn.max(turn);
                    }
                    prior = Some(pose);
                    last = Some(boom);
                }
                let released = last.unwrap();
                assert_eq!(released.resolved, released.primary);
                // Keep the 2 degree bound through 0.004, then allow the
                // same turn per unit of travel for larger displacements.
                let turn_limit = 2. * (step / 0.004).max(1.);
                assert!(
                    min_depth > 0.1 && peak_step <= 2. * step && peak_turn < turn_limit,
                    "aim=({pitch},{yaw}), side={sign}, step={step}, depth={min_depth}, \
                     travel={peak_step}, turn={peak_turn}"
                );
            }
        }
    }
}
