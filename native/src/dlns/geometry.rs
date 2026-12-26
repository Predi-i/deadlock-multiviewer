//! Static 4 Hz POV opportunities, not a reconstruction of OBS or the render rig.
//! See tools/dlns_geometry.py, dlns_views.py and the camera portion of dlns_probe.py.
use super::Sample;
use crate::{
    SLOT_COUNT,
    camera_clip::CameraClip,
    cameras,
    match_state::{Frame, Player},
    spatial::{aim, world},
};
use bevy::prelude::Vec3;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct Criterion {
    half_fov: f32,
    points: usize,
    reach: f32,
}

const STANDARD: Criterion = Criterion {
    half_fov: 63. / 2.,
    points: 2,
    reach: 25.,
};

fn norm(v: Vec3) -> Vec3 {
    v / v.length().max(1e-7)
}

// Only when the hero has no authored profile. The research camera looks at
// the aim point from the displaced eye; the raw aim is a separate ablation.
fn fallback(base: Vec3, pitch: f32, yaw: f32) -> (Vec3, Vec3) {
    let flat = aim(0., yaw);
    let forward = aim(pitch, yaw);
    let eye = base + Vec3::Y * 0.72;
    let origin =
        eye - 1.45 * norm(flat * 0.6 + forward * 0.4) + Vec3::Y * 0.38 + flat.cross(Vec3::Y) * 0.24;
    let cos_pitch = Vec3::new(forward.x, 0., forward.z).length();
    let look = norm(eye + forward * 6. * cos_pitch.max(0.35) - origin);
    (origin, look)
}

struct Camera {
    origin: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}

impl Camera {
    fn new(origin: Vec3, forward: Vec3) -> Option<Self> {
        let right = norm(forward.cross(Vec3::Y));
        if !origin.is_finite() || !forward.is_normalized() || !right.is_normalized() {
            return None;
        }
        Some(Self {
            origin,
            forward,
            right,
            up: right.cross(forward),
        })
    }

    fn visible(&self, clip: &CameraClip, centre: Vec3, rule: Criterion) -> bool {
        let q = centre - self.origin;
        let length = q.length();
        if length > rule.reach || q.dot(self.forward) < length * 0.42 - 0.6 {
            return false;
        }
        let lateral = norm(q.cross(Vec3::Y)) * 0.15;
        let offsets = [
            Vec3::ZERO,
            -0.32 * Vec3::Y,
            0.21 * Vec3::Y,
            0.018 * Vec3::Y + lateral,
            0.018 * Vec3::Y - lateral,
        ];
        let mut clear = 0;
        for (i, offset) in offsets.into_iter().enumerate() {
            let ray = q + offset;
            let depth = ray.dot(self.forward);
            let width = ray.dot(self.right).abs() * 9. / 16.;
            let height = ray.dot(self.up).abs();
            // Frustum before BVH. The reference uses 16:9 even on the 16:10 grid.
            if depth > 0.10
                && width.max(height).atan2(depth).to_degrees() <= rule.half_fov
                && clear_segment(clip, self.origin, ray)
            {
                clear += 1;
                if clear >= rule.points {
                    return true;
                }
            }
            if clear + offsets.len() - i - 1 < rule.points {
                return false;
            }
        }
        false
    }
}

fn clear_segment(clip: &CameraClip, origin: Vec3, ray: Vec3) -> bool {
    // Embree's t is relative to the whole ray. The existing static BVH
    // returns metres and includes t=0 (unlike the camera clearance ray).
    clip.static_contact(origin, origin + ray)
        .is_none_or(|hit| hit.distance >= (1. - 1e-5) * ray.length())
}

pub(crate) fn sample(frame: &Frame, clip: &CameraClip) -> Option<Sample> {
    evaluate(frame, clip, STANDARD, cameras::dlns_pose)
}

fn evaluate(
    frame: &Frame,
    clip: &CameraClip,
    rule: Criterion,
    profile: impl Fn(&Player, &CameraClip) -> Option<(Vec3, Vec3)>,
) -> Option<Sample> {
    if !clip.has_geometry() || frame.players.is_empty() || frame.players.len() > SLOT_COUNT {
        return None;
    }
    let mut pawns = [0; SLOT_COUNT];
    let mut centres = [Vec3::ZERO; SLOT_COUNT];
    let mut active = [false; SLOT_COUNT];
    for p in &frame.players {
        let slot = usize::from(p.slot.checked_sub(1)?);
        // The native ingest has already removed the Source cell origin.
        // Only .frames in the Python extractor needs the extra -16384.
        let base = world(p.position);
        if *pawns.get(slot)? != 0
            || p.pawn_index <= 0
            || pawns.contains(&p.pawn_index)
            || !base.is_finite()
            || !p.pitch.is_finite()
            || !p.yaw.is_finite()
        {
            return None;
        }
        pawns[slot] = p.pawn_index;
        centres[slot] = base + Vec3::Y * 0.55;
        active[slot] = p.alive() && !p.hidden;
    }

    let mut framed = [[false; SLOT_COUNT]; SLOT_COUNT];
    for p in &frame.players {
        let i = usize::from(p.slot - 1);
        if !active[i] {
            continue;
        }
        let (origin, forward) =
            profile(p, clip).unwrap_or_else(|| fallback(world(p.position), p.pitch, p.yaw));
        let camera = Camera::new(origin, forward)?;
        for j in 0..SLOT_COUNT {
            // Include the active POV owner and both teams: a third slot
            // may frame either or both endpoints of any encounter.
            framed[i][j] = active[j] && (i == j || camera.visible(clip, centres[j], rule));
        }
    }
    Some(Sample {
        tick: frame.tick,
        active,
        framed,
        objective: [false; SLOT_COUNT],
    })
}
