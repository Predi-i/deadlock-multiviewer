use bevy::prelude::*;

use crate::camera_clip::CameraClip;

pub(super) fn close_shoulder(
    clip: &CameraClip,
    eye: Vec3,
    forward: Vec3,
    right: Vec3,
    side: f32,
) -> Option<Vec3> {
    let chest = eye - Vec3::Y * 0.26;
    let raised = eye - forward * 0.47 + Vec3::Y * 0.88;
    let side_step = right * side * 0.86;
    let side_base = eye - forward * 0.36 + Vec3::Y * 0.38;
    for desired in [raised, side_base + side_step, side_base - side_step] {
        let camera = clip.camera_position(eye, desired);
        let toward_body = chest - camera;
        let distance = toward_body.length();
        if camera.distance_squared(eye) >= 0.62_f32.powi(2)
            && clip.cast_ray(camera, toward_body / distance, distance) >= distance - 0.06
        {
            return Some(camera);
        }
    }
    None
}
