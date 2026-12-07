use bevy::animation::{AnimationPlayer, graph::AnimationNodeIndex};

#[derive(Clone, Copy)]
pub(super) enum Sample {
    Loop(f32),
    Once(f32),
    At(f32),
    Stride { time: f32, rate: f32 },
}

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) node: AnimationNodeIndex,
    pub(super) weight: f32,
    pub(super) sample: Sample,
}

#[derive(Default)]
pub(super) struct PoseBlend(Vec<Pose>);

impl PoseBlend {
    pub(super) fn clear(&mut self, player: &mut AnimationPlayer) {
        for pose in self.0.drain(..) {
            player.stop(pose.node);
        }
    }

    pub(super) fn update(&mut self, player: &mut AnimationPlayer, target: &[Pose], alpha: f32) {
        let alpha = if self.0.is_empty() { 1. } else { alpha };
        for pose in &mut self.0 {
            let next = target.iter().find(|next| next.node == pose.node);
            let weight = next.map_or(0., |next| next.weight);
            pose.weight += (weight - pose.weight) * alpha;
            if let Some(next) = next {
                pose.sample = next.sample;
            }
        }
        for &pose in target {
            if pose.weight > 0. && self.0.iter().all(|old| old.node != pose.node) {
                self.0.push(Pose {
                    weight: pose.weight * alpha,
                    ..pose
                });
            }
        }
        self.0.retain(|pose| {
            let selected = target.iter().any(|next| next.node == pose.node);
            if pose.weight < 0.001 && !selected {
                player.stop(pose.node);
                return false;
            }
            let active = player.play(pose.node).set_weight(pose.weight);
            match pose.sample {
                Sample::Loop(speed) => {
                    active.repeat().set_speed(speed);
                }
                Sample::Once(speed) => {
                    active.set_speed(speed);
                }
                Sample::At(time) => {
                    active.set_speed(0.).set_seek_time(time);
                }
                Sample::Stride { time, rate } => {
                    active.repeat();
                    if selected {
                        active.set_speed(0.).set_seek_time(time);
                    } else {
                        active.set_speed(rate);
                    }
                }
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_blend_keeps_an_animation_that_was_still_fading() {
        let a = AnimationNodeIndex::new(1);
        let b = AnimationNodeIndex::new(2);
        let pose = |node| {
            [Pose {
                node,
                weight: 1.,
                sample: Sample::Loop(1.),
            }]
        };
        let mut player = AnimationPlayer::default();
        let mut blend = PoseBlend::default();
        blend.update(&mut player, &pose(a), 0.1);
        player.animation_mut(a).unwrap().set_seek_time(0.37);
        blend.update(&mut player, &pose(b), 0.2);
        assert!((player.animation(a).unwrap().weight() - 0.8).abs() < 1e-5);
        blend.update(&mut player, &pose(a), 0.1);
        let active = player.animation(a).unwrap();
        assert!((active.weight() - 0.82).abs() < 1e-5);
        assert_eq!(active.seek_time(), 0.37);
        assert!((active.weight() + player.animation(b).unwrap().weight() - 1.).abs() < 1e-5);
    }
}
