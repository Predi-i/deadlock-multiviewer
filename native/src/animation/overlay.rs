use bevy::{
    animation::{
        AnimationEvaluationError, AnimationTargetId,
        animation_curves::{AnimationCurve, AnimationCurveEvaluator, EvaluatorId},
        graph::AnimationNodeIndex,
    },
    math::curve::Interval,
    prelude::*,
};
use std::collections::HashMap;

pub(super) fn masked_clip(
    source: &AnimationClip,
    weights: Option<&[(Vec<Box<str>>, f32)]>,
) -> Option<AnimationClip> {
    let weights = weights.map(|rows| {
        rows.iter()
            .filter(|(_, weight)| (0. ..=1.).contains(weight) && *weight > 0.)
            .map(|(path, weight)| (path.iter().collect::<AnimationTargetId>(), *weight))
            .collect::<HashMap<_, _>>()
    });
    let mut clip = source.clone();
    clip.curves_mut().retain(|target, curves| {
        let weight = weights
            .as_ref()
            .map_or(Some(1.), |map| map.get(target).copied());
        let Some(weight) = weight else {
            return false;
        };
        for curve in curves {
            *curve = bevy::animation::VariableCurve::new(MaskedCurve {
                source: curve.0.clone_value(),
                weight,
            });
        }
        true
    });
    (!clip.curves().is_empty()).then_some(clip)
}

#[derive(Debug)]
struct MaskedCurve {
    source: Box<dyn AnimationCurve>,
    weight: f32,
}

impl AnimationCurve for MaskedCurve {
    fn clone_value(&self) -> Box<dyn AnimationCurve> {
        Box::new(Self {
            source: self.source.clone_value(),
            weight: self.weight,
        })
    }

    fn domain(&self) -> Interval {
        self.source.domain()
    }

    fn evaluator_id(&self) -> EvaluatorId<'_> {
        self.source.evaluator_id()
    }

    fn create_evaluator(&self) -> Box<dyn AnimationCurveEvaluator> {
        self.source.create_evaluator()
    }

    fn apply(
        &self,
        evaluator: &mut dyn AnimationCurveEvaluator,
        time: f32,
        layer_weight: f32,
        node: AnimationNodeIndex,
    ) -> Result<(), AnimationEvaluationError> {
        // The base pose keeps unit weight. Bevy normalizes ordinary blends, so
        // convert the desired per-joint fraction to a weight relative to it.
        let fraction = (self.weight * layer_weight).clamp(0., 0.999);
        self.source
            .apply(evaluator, time, fraction / (1. - fraction), node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::blend::{Pose, PoseBlend, Sample};
    use bevy::{
        animation::{
            AnimatedBy, AnimationPlugin,
            animation_curves::{AnimatableCurve, AnimatedField},
            graph::AnimationGraphHandle,
        },
        asset::AssetPlugin,
        math::curve::FunctionCurve,
    };

    #[test]
    fn authored_mask_keeps_stride_and_uses_the_fractional_weight_at_clip_end() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), AnimationPlugin));
        let leg = AnimationTargetId::from_iter(["rig", "leg"]);
        let spine = AnimationTargetId::from_iter(["rig", "spine"]);
        let mut movement = AnimationClip::default();
        let mut action = AnimationClip::default();
        for joint in [leg, spine] {
            for (clip, end) in [(&mut movement, 2.), (&mut action, 6.)] {
                clip.add_curve_to_target(
                    joint,
                    AnimatableCurve::new(
                        AnimatedField::new_unchecked("translation", |t: &mut Transform| {
                            &mut t.translation
                        }),
                        FunctionCurve::new(Interval::new(0., 1.).unwrap(), move |t| {
                            Vec3::X * t * end
                        }),
                    ),
                );
            }
        }
        let mask = [(vec!["rig".into(), "spine".into()], 0.25)];
        let action = masked_clip(&action, Some(&mask)).unwrap();
        let mut clips = app.world_mut().resource_mut::<Assets<AnimationClip>>();
        let movement = clips.add(movement);
        let action = clips.add(action);
        let mut graph = AnimationGraph::new();
        let movement = graph.add_clip(movement, 1., graph.root);
        let action = graph.add_clip(action, 1., graph.root);
        let graph = app
            .world_mut()
            .resource_mut::<Assets<AnimationGraph>>()
            .add(graph);
        let mut player = AnimationPlayer::default();
        PoseBlend::default().update(
            &mut player,
            &[movement, action].map(|node| Pose {
                node,
                weight: 1.,
                sample: Sample::At(1.),
            }),
            1.,
            0.,
        );
        let player = app
            .world_mut()
            .spawn((player, AnimationGraphHandle(graph)))
            .id();
        let targets = [leg, spine].map(|joint| {
            app.world_mut()
                .spawn((joint, AnimatedBy(player), Transform::default()))
                .id()
        });
        app.update();
        app.update();
        let actual = targets.map(|id| app.world().get::<Transform>(id).unwrap().translation.x);
        assert_eq!(actual, [2., 3.]);
    }
}
