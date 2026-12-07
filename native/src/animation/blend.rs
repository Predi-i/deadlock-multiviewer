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

    pub(super) fn update(
        &mut self,
        player: &mut AnimationPlayer,
        target: &[Pose],
        alpha: f32,
        clock_rate: f32,
    ) {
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
                    active.resume().repeat().set_speed(speed * clock_rate);
                }
                Sample::Once(speed) => {
                    active.resume().set_speed(speed * clock_rate);
                }
                Sample::At(time) => {
                    // A running Bevy player wraps an exact end-of-clip seek to
                    // frame zero, even when its playback speed is zero.
                    active.pause().set_seek_time(time);
                }
                Sample::Stride { time, rate } => {
                    active.repeat();
                    if selected {
                        active.pause().set_seek_time(time);
                    } else {
                        active.resume().set_speed(rate * clock_rate);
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
        blend.update(&mut player, &pose(a), 0.1, 1.);
        player.animation_mut(a).unwrap().set_seek_time(0.37);
        blend.update(&mut player, &pose(b), 0.2, 1.);
        assert!((player.animation(a).unwrap().weight() - 0.8).abs() < 1e-5);
        blend.update(&mut player, &pose(a), 0.1, 1.);
        let active = player.animation(a).unwrap();
        assert!((active.weight() - 0.82).abs() < 1e-5);
        assert_eq!(active.seek_time(), 0.37);
        assert!((active.weight() + player.animation(b).unwrap().weight() - 1.).abs() < 1e-5);
    }

    #[test]
    fn sampled_end_pose_holds_and_elapsed_clips_follow_replay_rate() {
        let held = AnimationNodeIndex::new(1);
        let looped = AnimationNodeIndex::new(2);
        let mut player = AnimationPlayer::default();
        let mut blend = PoseBlend::default();
        let poses = [
            Pose {
                node: held,
                weight: 0.5,
                sample: Sample::At(0.35),
            },
            Pose {
                node: looped,
                weight: 0.5,
                sample: Sample::Loop(1.),
            },
        ];
        blend.update(&mut player, &poses, 1., 0.5);
        let animation = player.animation(held).unwrap();
        assert!(animation.is_paused());
        assert_eq!(animation.seek_time(), 0.35);
        assert_eq!(player.animation(looped).unwrap().speed(), 0.5);
        blend.update(&mut player, &poses, 1., 0.);
        assert_eq!(player.animation(looped).unwrap().speed(), 0.);
    }
}
