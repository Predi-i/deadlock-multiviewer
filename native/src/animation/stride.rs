use super::{
    blend::{Pose, Sample},
    clips::{AnimationSet, StrideEntry},
    gait::Gait,
};
use bevy::{animation::graph::AnimationNodeIndex, prelude::*};
use std::{collections::HashMap, f32::consts::TAU};

#[derive(Clone, Copy)]
struct Direction {
    name: &'static str,
    node: AnimationNodeIndex,
    duration: f32,
    weight: f32,
}

const RUN: [(Gait, &str, &str); 4] = [
    (Gait::Forward, "forward", "run_ne"),
    (Gait::Right, "right", "run_se"),
    (Gait::Back, "back", "run_sw"),
    (Gait::Left, "left", "run_nw"),
];

const CROUCH: [(Gait, &str, &str); 4] = [
    (Gait::CrouchForward, "crouch_forward", "crouch_ne"),
    (Gait::CrouchRight, "crouch_right", "crouch_se"),
    (Gait::CrouchBack, "crouch_back", "crouch_sw"),
    (Gait::CrouchLeft, "crouch_left", "crouch_nw"),
];

pub(super) struct StrideInput {
    pub(super) velocity: Vec3,
    pub(super) forward: Vec3,
    pub(super) crouched: bool,
    pub(super) sprinting: bool,
    pub(super) elapsed: f32,
}

pub(super) fn mix(
    set: &AnimationSet,
    clips: &Assets<AnimationClip>,
    calibration: Option<&HashMap<Box<str>, StrideEntry>>,
    phase: &mut f32,
    input: StrideInput,
    poses: &mut Vec<Pose>,
) -> bool {
    let speed = input.velocity.length();
    let speed_weight = ((speed - 0.25) / 0.95).clamp(0., 1.);
    if speed_weight <= 0. {
        return false;
    }
    let ring = if input.crouched { CROUCH } else { RUN };
    let directions = ring.map(|(gait, name, diagonal)| {
        let index = gait as usize;
        let cardinal = set.present[index].then(|| Direction {
            name,
            node: set.indices[index],
            duration: clips
                .get(&set.clips[index])
                .map_or(0., AnimationClip::duration),
            weight: 0.,
        });
        let diagonal = set.extras.get(diagonal).map(|clip| Direction {
            name: diagonal,
            node: clip.node,
            duration: clip.duration(clips),
            weight: 0.,
        });
        [cardinal, diagonal].map(|clip| clip.filter(|c| c.duration > 0.))
    });
    let directions = std::array::from_fn(|i| directions[i / 2][i % 2]);
    let along = input.velocity.dot(input.forward);
    let sideways = input.velocity.dot(input.forward.cross(Vec3::Y));
    let index = (sideways.atan2(along) * (8. / TAU)).rem_euclid(8.);
    let Some((lower, upper, factor)) = neighbors(&directions, index) else {
        return false;
    };

    let mut lower = directions[lower].unwrap();
    let mut upper = directions[upper].unwrap();
    lower.weight = if lower.node == upper.node {
        1.
    } else {
        1. - factor
    };
    upper.weight = if lower.node == upper.node { 0. } else { factor };
    let sprint = set
        .extras
        .get("sprint")
        .map(|clip| Direction {
            name: "sprint",
            node: clip.node,
            duration: clip.duration(clips),
            weight: (1. - index.min(8. - index)).clamp(0., 1.),
        })
        .filter(|c| !input.crouched && input.sprinting && c.weight > 0. && c.duration > 0.);
    if let Some(sprint) = sprint {
        lower.weight *= 1. - sprint.weight;
        upper.weight *= 1. - sprint.weight;
    }
    let active = [Some(lower), Some(upper), sprint];
    let active = || active.iter().flatten().filter(|c| c.weight > 0.);
    let metric = |name: &str| {
        calibration
            .and_then(|m| m.get(name))
            .filter(|m| m.distance > 0. && m.distance.is_finite() && m.phase.is_finite())
    };
    let cycles_per_second = active()
        .map(|clip| {
            let nominal = if input.crouched { 2.1 } else { 3.2 };
            let distance = metric(clip.name).map_or(clip.duration * nominal, |m| m.distance);
            let rate = (speed * clip.duration / distance).clamp(0.55, 1.75);
            clip.weight * rate / clip.duration
        })
        .sum::<f32>();
    *phase = (*phase + cycles_per_second * input.elapsed).rem_euclid(1.);
    for clip in active() {
        let t = (*phase + metric(clip.name).map_or(0., |m| m.phase)).rem_euclid(1.);
        poses.push(Pose {
            node: clip.node,
            weight: clip.weight * speed_weight,
            sample: Sample::Stride {
                time: t * clip.duration,
                rate: cycles_per_second * clip.duration,
            },
        });
    }
    if speed_weight < 1. {
        let idle = if input.crouched {
            Gait::CrouchIdle
        } else {
            Gait::Idle
        };
        poses.push(Pose {
            node: set.indices[idle as usize],
            weight: 1. - speed_weight,
            sample: Sample::Loop(1.),
        });
    }
    true
}

fn neighbors<T>(directions: &[Option<T>; 8], index: f32) -> Option<(usize, usize, f32)> {
    let floor = index.floor() as usize;
    let ceil = index.ceil() as usize;
    let before = (0..8).find(|offset| directions[(floor + 8 - offset) % 8].is_some())?;
    let after = (0..8).find(|offset| directions[(ceil + offset) % 8].is_some())?;
    let a = (floor + 8 - before) % 8;
    let b = (ceil + after) % 8;
    let left = floor as f32 - before as f32;
    let right = (ceil + after) as f32;
    if right - left > 2. {
        return None;
    }
    let weight = if right > left {
        (index - left) / (right - left)
    } else {
        0.
    };
    Some((a, b, weight))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_and_missing_directions_blend_without_switching_at_diagonals() {
        let mut ring = [Some(()); 8];
        assert_eq!(neighbors(&ring, 0.5), Some((0, 1, 0.5)));
        assert_eq!(neighbors(&ring, 7.5), Some((7, 0, 0.5)));
        ring[1] = None;
        assert_eq!(neighbors(&ring, 1.), Some((0, 2, 0.5)));
        ring[2] = None;
        assert_eq!(neighbors(&ring, 1.), None);
        ring.fill(None);
        assert_eq!(neighbors(&ring, 0.), None);
    }
}
