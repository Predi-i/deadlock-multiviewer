use bevy::prelude::*;

pub(crate) const SCALE: f32 = 0.01;

pub(crate) fn world(position: [f32; 3]) -> Vec3 {
    Vec3::new(position[0], position[2], -position[1]) * SCALE
}

pub(crate) fn model_rotation(angles: [f32; 3]) -> Quat {
    let [pitch, yaw, roll] = angles.map(f32::to_radians);
    Quat::from_euler(
        EulerRot::YXZ,
        yaw - std::f32::consts::FRAC_PI_2,
        pitch,
        roll,
    )
}

pub(crate) fn aim(pitch: f32, yaw: f32) -> Vec3 {
    let pitch = ((pitch + 180.).rem_euclid(360.) - 180.)
        .clamp(-86., 86.)
        .to_radians();
    let yaw = yaw.to_radians();
    Vec3::new(
        pitch.cos() * yaw.cos(),
        -pitch.sin(),
        -pitch.cos() * yaw.sin(),
    )
}
