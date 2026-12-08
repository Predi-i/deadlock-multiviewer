pub(crate) mod apply;
pub(crate) mod archive;
pub(crate) mod decoder;
pub(crate) mod eval;

use self::{
    archive::{Ag2Archive, Ag2Graph, Ag2Skeleton},
    decoder::decode_v3_recipe,
    eval::{Ag2Pose, evaluate_tasks, interpolate_poses},
};
use crate::{
    SLOT_COUNT,
    match_state::{Timeline, pose_recipe::PoseRecipe},
};
use bevy::prelude::*;
use std::sync::Arc;

#[derive(Clone)]
struct EvaluatedSample {
    tick: i32,
    graph_id: u64,
    skeleton: Arc<Ag2Skeleton>,
    pose: Ag2Pose,
}

struct SlotState {
    hero: u32,
    graph_id: u64,
    graph_iteration: i32,
    serialization_iteration: i32,
    last_eval_tick: Option<i32>,
    cached_poses: [Option<Ag2Pose>; 64],
    prev_sample: Option<EvaluatedSample>,
    next_sample: Option<EvaluatedSample>,
    blended: Ag2Pose,
    blended_skeleton: Option<Arc<Ag2Skeleton>>,
    has_blended: bool,
}

impl Default for SlotState {
    fn default() -> Self {
        Self {
            hero: u32::MAX,
            graph_id: 0,
            graph_iteration: 0,
            serialization_iteration: 0,
            last_eval_tick: None,
            cached_poses: std::array::from_fn(|_| None),
            prev_sample: None,
            next_sample: None,
            blended: Ag2Pose {
                transforms: Vec::new(),
                additive: false,
            },
            blended_skeleton: None,
            has_blended: false,
        }
    }
}

impl SlotState {
    fn reset(&mut self) {
        self.last_eval_tick = None;
        for entry in &mut self.cached_poses {
            *entry = None;
        }
        self.prev_sample = None;
        self.next_sample = None;
        self.blended_skeleton = None;
        self.has_blended = false;
    }

    fn sync_identity(&mut self, hero: u32, recipe: &PoseRecipe, tick: i32) {
        let seek_back = self
            .last_eval_tick
            .is_some_and(|prev| tick < prev || tick - prev > 128);
        if self.hero != hero
            || self.graph_id != recipe.graph_id
            || self.graph_iteration != recipe.graph_iteration
            || self.serialization_iteration != recipe.serialization_iteration
            || seek_back
        {
            self.reset();
            self.hero = hero;
            self.graph_id = recipe.graph_id;
            self.graph_iteration = recipe.graph_iteration;
            self.serialization_iteration = recipe.serialization_iteration;
        }
    }
}

/// Evaluates Deadlock AnimGraph2 v3 serialized pose recipes directly from the game's VPK.
#[derive(Resource)]
pub(crate) struct Ag2Runtime {
    archive: Option<Ag2Archive>,
    slots: [SlotState; SLOT_COUNT],
}

impl Ag2Runtime {
    pub(crate) fn init() -> Self {
        let archive = Ag2Archive::open_default();
        if archive.is_some() {
            eprintln!("AG2 pose evaluator initialized from Deadlock VPK");
        }
        Self {
            archive,
            slots: std::array::from_fn(|_| SlotState::default()),
        }
    }

    pub(crate) fn available(&self) -> bool {
        self.archive.is_some()
    }

    /// Evaluates (or retrieves cached) Source-space AG2 pose for `slot` at the current timeline clock,
    /// smoothly interpolating between the `shown` and `next` ticks.
    pub(crate) fn update_slot(&mut self, slot: usize, timeline: &Timeline) -> bool {
        let Some(archive) = self.archive.as_mut() else {
            return false;
        };
        if slot >= SLOT_COUNT {
            return false;
        }
        let Some(shown_player) = timeline.shown[slot].as_ref() else {
            self.slots[slot].has_blended = false;
            return false;
        };
        // Deadlock transitions dead heroes to client-side ragdolls and stops updating AG2 recipes;
        // let dead corpses fall through to the authored death animation instead of freezing upright.
        if !shown_player.alive() {
            self.slots[slot].has_blended = false;
            return false;
        }
        let Some(shown_tick) = timeline.last_tick else {
            self.slots[slot].has_blended = false;
            return false;
        };
        let Some(shown_recipe) = shown_player.pose_recipe.as_ref() else {
            self.slots[slot].has_blended = false;
            return false;
        };
        if shown_recipe.algorithm != 2 || shown_recipe.version != 3 {
            self.slots[slot].has_blended = false;
            return false;
        }

        let state = &mut self.slots[slot];
        state.sync_identity(shown_player.hero, shown_recipe, shown_tick);

        // Reuse next_sample as prev_sample when advancing by one tick!
        if state
            .prev_sample
            .as_ref()
            .is_none_or(|s| s.tick != shown_tick || s.graph_id != shown_recipe.graph_id)
        {
            if state
                .next_sample
                .as_ref()
                .is_some_and(|s| s.tick == shown_tick && s.graph_id == shown_recipe.graph_id)
            {
                state.prev_sample = state.next_sample.take();
            } else {
                state.prev_sample = evaluate_one(
                    archive,
                    shown_tick,
                    shown_recipe,
                    &mut state.cached_poses,
                );
                state.last_eval_tick = Some(shown_tick);
            }
        }

        if state.prev_sample.is_none() {
            state.has_blended = false;
            return false;
        }

        // Optionally evaluate the next tick for smooth sub-tick interpolation (64Hz -> display FPS).
        let blend = timeline.blend();
        let next_info = timeline.next_frame().and_then(|frame| {
            let next_p = frame
                .players
                .iter()
                .find(|p| p.same_player(shown_player))?;
            let recipe = next_p.pose_recipe.as_ref()?;
            (recipe.algorithm == 2
                && recipe.version == 3
                && recipe.graph_id == shown_recipe.graph_id
                && recipe.graph_iteration == shown_recipe.graph_iteration
                && recipe.serialization_iteration == shown_recipe.serialization_iteration)
                .then_some((frame.tick, recipe))
        });

        if let Some((next_tick, next_recipe)) = next_info {
            if state
                .next_sample
                .as_ref()
                .is_none_or(|s| s.tick != next_tick || s.graph_id != next_recipe.graph_id)
            {
                state.next_sample = evaluate_one(
                    archive,
                    next_tick,
                    next_recipe,
                    &mut state.cached_poses,
                );
                state.last_eval_tick = Some(next_tick);
            }
        } else {
            state.next_sample = None;
        }

        let prev = state.prev_sample.as_ref().unwrap();
        if let Some(next) = state.next_sample.as_ref()
            && next.skeleton.path == prev.skeleton.path
        {
            interpolate_poses(&prev.pose, &next.pose, blend, &mut state.blended);
        } else {
            state.blended = prev.pose.clone();
        }
        state.blended_skeleton = Some(Arc::clone(&prev.skeleton));
        state.has_blended = true;
        true
    }

    pub(crate) fn slot_pose(&self, slot: usize) -> Option<(&Ag2Pose, &Ag2Skeleton)> {
        let state = self.slots.get(slot)?;
        if !state.has_blended {
            return None;
        }
        let skeleton = state.blended_skeleton.as_deref()?;
        Some((&state.blended, skeleton))
    }
}

fn evaluate_one(
    archive: &mut Ag2Archive,
    tick: i32,
    recipe: &PoseRecipe,
    cached_poses: &mut [Option<Ag2Pose>; 64],
) -> Option<EvaluatedSample> {
    let graph: Arc<Ag2Graph> = archive.graph(
        recipe.graph_id,
        recipe.external_graphs.as_deref(),
        recipe.external_clips.as_deref(),
    )?;
    let tasks = decode_v3_recipe(&graph, &recipe.topology, &recipe.dynamic).ok()?;
    let pose = evaluate_tasks(&tasks, &graph, archive, cached_poses)?;
    Some(EvaluatedSample {
        tick,
        graph_id: recipe.graph_id,
        skeleton: Arc::clone(&graph.skeleton),
        pose,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::replay_frames;
    use std::path::Path;

    #[test]
    fn two_bone_ik_hits_target_and_preserves_bone_lengths() {
        let skeleton = Ag2Skeleton {
            path: "test".into(),
            bone_names: vec!["root".into(), "upper".into(), "lower".into(), "hand".into()],
            parent_indices: vec![-1, 0, 1, 2],
            reference_pose: vec![
                archive::SourceTransform::default(),
                archive::SourceTransform {
                    pos: Vec3::new(0.0, 0.0, 50.0),
                    scale: 1.0,
                    rot: Quat::IDENTITY,
                },
                archive::SourceTransform {
                    pos: Vec3::new(10.0, 2.0, 0.0),
                    scale: 1.0,
                    rot: Quat::IDENTITY,
                },
                archive::SourceTransform {
                    pos: Vec3::new(10.0, -2.0, 0.0),
                    scale: 1.0,
                    rot: Quat::IDENTITY,
                },
            ],
            masks: Vec::new(),
            bone_by_lower: Default::default(),
        };
        let mut pose = Ag2Pose::from_reference(&skeleton);
        let mut before = Vec::new();
        pose.to_model_space(&skeleton, &mut before);
        let l1 = (before[2].pos - before[1].pos).length();
        let l2 = (before[3].pos - before[2].pos).length();

        let target_pos = Vec3::new(12.0, 5.0, 54.0);
        let target_rot = Quat::from_rotation_z(0.5);
        eval::apply_two_bone_ik(
            &mut pose,
            &skeleton,
            3,
            &decoder::IkTarget::Transform {
                pos: target_pos,
                rot: target_rot,
            },
            decoder::IkBlendMode::Effector,
            1.0,
            0.0,
        );
        let mut after = Vec::new();
        pose.to_model_space(&skeleton, &mut after);
        assert!(
            (after[3].pos - target_pos).length() < 0.05,
            "effector {:?} missed target {:?}",
            after[3].pos,
            target_pos
        );
        let l1_after = (after[2].pos - after[1].pos).length();
        let l2_after = (after[3].pos - after[2].pos).length();
        assert!((l1_after - l1).abs() < 1e-3, "l1 changed: {l1} -> {l1_after}");
        assert!((l2_after - l2).abs() < 1e-3, "l2 changed: {l2} -> {l2_after}");
        assert!(after[3].rot.dot(target_rot).abs() > 0.999);
    }

    #[test]
    fn packaged_broadcast_evaluates_all_hero_ag2_recipes() {
        let Some(mut archive) = Ag2Archive::open_default() else {
            // Skip cleanly on machines without Deadlock installed.
            return;
        };
        let broadcast = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !broadcast.is_file() {
            return;
        }
        let frames = replay_frames(&broadcast).expect("replay packaged broadcast");
        let mut cached: [_; SLOT_COUNT] =
            std::array::from_fn(|_| std::array::from_fn(|_| None));
        let mut evaluated = 0usize;
        let mut failures = 0usize;
        let mut victor_113173_checked = false;

        for frame in &frames {
            for player in &frame.players {
                let Some(recipe) = player.pose_recipe.as_ref() else {
                    continue;
                };
                if recipe.algorithm != 2 || recipe.version != 3 {
                    continue;
                }
                let slot_idx = usize::from(player.slot.saturating_sub(1)).min(SLOT_COUNT - 1);
                match evaluate_one(&mut archive, frame.tick, recipe, &mut cached[slot_idx]) {
                    Some(sample) => {
                        assert!(
                            sample
                                .pose
                                .transforms
                                .iter()
                                .all(|t| t.pos.is_finite() && t.rot.is_finite() && t.scale.is_finite()),
                            "non-finite bone transform at tick {} hero {}",
                            frame.tick,
                            player.hero
                        );
                        if frame.tick == 113173 && player.hero == 66 {
                            // Verify Victor's pelvis height and weapon attached to attachHand_R
                            let mut ms = Vec::new();
                            sample.pose.to_model_space(&sample.skeleton, &mut ms);
                            let pelvis_idx = sample.skeleton.bone_by_lower["pelvis"];
                            let weapon_idx = sample.skeleton.bone_by_lower["weapon"];
                            let attach_r_idx = sample.skeleton.bone_by_lower["attachhand_r"];
                            assert!(
                                (55.0..=75.0).contains(&ms[pelvis_idx].pos.z),
                                "unexpected Victor pelvis Z: {:?}",
                                ms[pelvis_idx].pos
                            );
                            let weapon_hand_dist =
                                (ms[weapon_idx].pos - ms[attach_r_idx].pos).length();
                            assert!(
                                weapon_hand_dist < 0.05,
                                "FollowBone weapon->attachHand_R mismatch: {weapon_hand_dist}"
                            );
                            victor_113173_checked = true;
                        }
                        evaluated += 1;
                    }
                    None => failures += 1,
                }
            }
        }
        assert!(evaluated > 10_000, "expected >10k evaluated recipes, got {evaluated}");
        assert_eq!(failures, 0, "AG2 evaluation failures on packaged broadcast");
        assert!(victor_113173_checked, "did not verify Victor tick 113173");
    }

    #[test]
    fn bone_mask_interpolates_authored_gradients_independent_of_sibling_order() {
        // Hierarchy: 0 (root) -> 1 (pelvis=0.0) -> 2 (spine0) -> 3 (spine1=0.5) -> 4 (spine2) -> 5 (spine3=1.0)
        // Plus sibling 6 (extra_branch) parented to 4 (spine2) to verify sibling order does not clobber gradient.
        let parents = [-1, 0, 1, 2, 3, 4, 4];
        let mut authored = std::collections::HashMap::new();
        authored.insert(1, 0.0);
        authored.insert(3, 0.5);
        authored.insert(5, 1.0);
        let weights = archive::resolve_bone_mask(&parents, &authored);
        assert_eq!(weights.len(), 7);
        assert!((weights[0] - 0.0).abs() < 1e-5);
        assert!((weights[1] - 0.0).abs() < 1e-5);
        assert!((weights[2] - 0.25).abs() < 1e-5);
        assert!((weights[3] - 0.5).abs() < 1e-5);
        assert!((weights[4] - 0.75).abs() < 1e-5);
        assert!((weights[5] - 1.0).abs() < 1e-5);
        assert!((weights[6] - 0.75).abs() < 1e-5);
    }

    #[test]
    fn all_hero_graphs_and_skeletons_load_cleanly_from_vpk() {
        let Some(mut archive) = Ag2Archive::open_default() else {
            return;
        };
        let hero_graphs = archive.hero_graph_ids();
        assert!(
            hero_graphs.len() >= 45,
            "expected >= 45 shipped hero AG2 graphs in Deadlock VPK, found {}",
            hero_graphs.len()
        );
        let mut loaded_graphs = 0usize;
        let mut sampled_clips = 0usize;
        for (graph_id, path) in &hero_graphs {
            let graph = archive
                .graph(*graph_id, None, None)
                .unwrap_or_else(|| panic!("failed to load hero AG2 graph {path}"));
            assert!(
                !graph.skeleton.bone_names.is_empty(),
                "empty skeleton for {path}"
            );
            assert!(
                !graph.resources.is_empty(),
                "empty resource table for {path}"
            );
            // Sample the first available .vnmclip in every hero graph to prove clip decoding across all heroes.
            if let Some((idx, _)) = graph
                .resources
                .iter()
                .enumerate()
                .find(|(_, r)| r.ends_with(".vnmclip"))
            {
                let tasks = [decoder::PoseTask {
                    deps: [0, 0],
                    dep_count: 0,
                    kind: decoder::PoseTaskKind::Sample {
                        resource_idx: idx,
                        normalized_time: 0.5,
                    },
                }];
                let mut cached = std::array::from_fn(|_| None);
                let pose = evaluate_tasks(&tasks, &graph, &mut archive, &mut cached)
                    .unwrap_or_else(|| panic!("failed to sample clip for {path}"));
                assert_eq!(pose.transforms.len(), graph.skeleton.bone_names.len());
                assert!(
                    pose.transforms
                        .iter()
                        .all(|t| t.pos.is_finite() && t.rot.is_finite() && t.scale.is_finite()),
                    "non-finite transform sampled for {path}"
                );
                sampled_clips += 1;
            }
            loaded_graphs += 1;
        }
        assert_eq!(loaded_graphs, hero_graphs.len());
        assert_eq!(sampled_clips, hero_graphs.len());
    }
}
