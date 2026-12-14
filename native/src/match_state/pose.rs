use crate::{
    TICKS_PER_SECOND,
    match_state::{PlayerFlags, Timeline},
    spatial::world,
};
use bevy::prelude::*;

fn angle(start: f32, end: f32, blend: f32) -> f32 {
    start + ((end - start + 180.).rem_euclid(360.) - 180.) * blend
}

pub(crate) struct Pose {
    pub(crate) position: Vec3,
    pub(crate) pitch: f32,
    pub(crate) yaw: f32,
    pub(crate) eye_angles: [f32; 2],
    pub(crate) body_yaw: f32,
    pub(crate) velocity: Vec3,
    pub(crate) flags: PlayerFlags,
}

pub(crate) fn pose(d: &Timeline, slot: usize) -> Option<Pose> {
    let p = d.shown[slot].as_ref()?;
    let start = world(p.position);
    let v0 = world(p.velocity);
    let Some((tick, next)) = d.next_frame().and_then(|frame| {
        frame
            .players
            .iter()
            .find(|f| f.same_actor(p) && f.hidden == p.hidden && f.alive() == p.alive())
            .map(|player| (frame.tick, player))
    }) else {
        let extra = d.extrapolate_secs();
        let pos = if extra > 0. && v0.length_squared() > 0.01 {
            start + v0 * extra * 0.75
        } else {
            start
        };
        return Some(Pose {
            position: pos,
            pitch: p.pitch,
            yaw: p.yaw,
            eye_angles: p.eye_angles,
            body_yaw: p.body_yaw,
            velocity: v0,
            flags: p.flags,
        });
    };
    let end = world(next.position);
    let v1 = world(next.velocity);
    let movement = end - start;
    let continuous = movement.length_squared() <= 144.;
    let blend = if continuous { d.blend() } else { 0. };
    let ticks = d.last_tick.map_or(0, |previous| tick - previous);
    let dt = if ticks > 0 {
        ticks as f32 / TICKS_PER_SECOND as f32
    } else {
        0.
    };
    let measured_velocity = if continuous && dt > 0. {
        movement / dt
    } else {
        Vec3::ZERO
    };
    // Keep interpolation on the recorded segment when a stale velocity disagrees
    // with the observed motion. Repeating positions must never swing backwards.
    let velocity_tolerance = (measured_velocity.length() * 0.6).max(0.9);
    let use_velocity = continuous
        && dt > 0.
        && movement.length_squared() > 0.000001
        && v0.distance(measured_velocity) <= velocity_tolerance
        && v1.distance(measured_velocity) <= velocity_tolerance;
    let position = if !continuous {
        start
    } else if use_velocity {
        // Cubic Hermite spline interpolation using 64Hz velocity vectors.
        let t = blend;
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2. * t3 - 3. * t2 + 1.;
        let h10 = t3 - 2. * t2 + t;
        let h01 = -2. * t3 + 3. * t2;
        let h11 = t3 - t2;
        start * h00 + (v0 * dt) * h10 + end * h01 + (v1 * dt) * h11
    } else {
        start.lerp(end, blend)
    };
    let velocity = if use_velocity {
        v0.lerp(v1, blend)
    } else {
        measured_velocity
    };
    Some(Pose {
        position,
        pitch: angle(p.pitch, next.pitch, blend),
        yaw: angle(p.yaw, next.yaw, blend),
        eye_angles: std::array::from_fn(|axis| {
            angle(p.eye_angles[axis], next.eye_angles[axis], blend)
        }),
        body_yaw: angle(p.body_yaw, next.body_yaw, blend),
        velocity,
        flags: if blend >= 0.5 { next.flags } else { p.flags },
    })
}
