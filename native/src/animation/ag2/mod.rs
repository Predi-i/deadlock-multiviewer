pub(crate) mod apply;
pub(crate) mod archive;
pub(crate) mod decoder;
pub(crate) mod eval;

use self::{
    archive::{Ag2Archive, Ag2Graph, Ag2Skeleton},
    decoder::{PoseTask, decode_v3_recipe},
    eval::{Ag2Pose, evaluate_tasks, evaluate_tasks_cached, interpolate_poses, prefetch_task_clips},
};
use crate::{
    SLOT_COUNT, TICKS_PER_SECOND,
    match_state::{ParticleStamp, Player, Timeline, pose_recipe::PoseRecipe},
};
use bevy::{prelude::*, tasks::ComputeTaskPool};
use std::sync::Arc;

#[derive(Clone)]
struct EvaluatedSample {
    tick: i32,
    graph_id: u64,
    skeleton: Arc<Ag2Skeleton>,
    pose: Ag2Pose,
}

// Pose ownership is stricter than scoreboard identity. A recycled pawn or
// a new model must not inherit the previous rig's cached pose bank.
// Normalized legacy feeds keep both optional keys absent.
struct PoseOwner {
    pawn_handle: Option<u32>,
    pawn_serial: Option<u32>,
    scene_model: Option<u64>,
    slot: u8,
    hero: u32,
    team: u8,
    name: String,
}

struct SlotState {
    owner: Option<PoseOwner>,
    graph_id: u64,
    graph_iteration: i32,
    serialization_iteration: i32,
    presentation: Option<ParticleStamp>,
    last_shown_tick: Option<i32>,
    cached_poses: [Option<Ag2Pose>; 64],
    prev_sample: Option<EvaluatedSample>,
    next_sample: Option<EvaluatedSample>,
    blended: Ag2Pose,
    blended_skeleton: Option<Arc<Ag2Skeleton>>,
    has_blended: bool,
    last_blend_clock: f64,
}

impl Default for SlotState {
    fn default() -> Self {
        Self {
            owner: None,
            graph_id: 0,
            graph_iteration: 0,
            serialization_iteration: 0,
            presentation: None,
            last_shown_tick: None,
            cached_poses: std::array::from_fn(|_| None),
            prev_sample: None,
            next_sample: None,
            blended: Ag2Pose {
                transforms: Vec::new(),
                additive: false,
            },
            blended_skeleton: None,
            has_blended: false,
            last_blend_clock: f64::NEG_INFINITY,
        }
    }
}

impl SlotState {
    fn reset(&mut self) {
        self.presentation = None;
        self.last_shown_tick = None;
        for entry in &mut self.cached_poses {
            *entry = None;
        }
        self.prev_sample = None;
        self.next_sample = None;
        self.blended_skeleton = None;
        self.has_blended = false;
        self.last_blend_clock = f64::NEG_INFINITY;
    }

    fn sync_shown<'a>(
        &mut self,
        slot: usize,
        timeline: &'a Timeline,
    ) -> Option<(i32, &'a PoseRecipe, bool)> {
        let shown = timeline.shown[slot].as_ref().filter(|p| p.alive() && !p.hidden);
        let recipe = shown.and_then(|p| p.pose_recipe.as_ref())
            .filter(|r| r.algorithm == 2 && r.version == 3);
        let (Some(player), Some(tick), Some(recipe)) = (shown, timeline.last_tick, recipe) else {
            // A corpse, a missing actor or an unsupported sample ends continuity.
            // Do not repeatedly walk the pose bank for an already empty slot.
            if self.last_shown_tick.is_some() {
                self.reset();
            }
            return None;
        };

        // A replay reset or a correction can keep the same actor, graph and tick.
        // Holding the same snapshot on pause still reuses the evaluated pose.
        let stamp = timeline.particle_stamp();
        if self.presentation.is_some_and(|prior| {
            prior.epoch != stamp.epoch || prior.source != stamp.source
                || (prior.latch != stamp.latch && self.last_shown_tick == Some(tick))
        }) {
            self.reset();
        }
        let same_tick = self.sync_identity(player, recipe, tick);
        self.presentation = Some(stamp);
        Some((tick, recipe, same_tick))
    }

    fn belongs_to(&self, player: &Player) -> bool {
        self.owner.as_ref().is_some_and(|owner| {
            owner.pawn_handle == player.pawn_handle
                && owner.pawn_serial == player.pawn_serial
                && owner.scene_model == player.scene_model
                && owner.slot == player.slot
                && owner.hero == player.hero
                && owner.team == player.team
                && owner.name == player.name
        })
    }

    /// Returns true for another presentation of the same player, tick and graph identity.
    fn sync_identity(&mut self, player: &Player, recipe: &PoseRecipe, tick: i32) -> bool {
        // Lookahead may have evaluated a later recipe without advancing the playhead.
        let seek = self.last_shown_tick.is_some_and(|prev| {
            tick.checked_sub(prev)
                .is_none_or(|delta| !(0..=128).contains(&delta))
        });
        let same_player = self.belongs_to(player);
        if !same_player
            || self.graph_id != recipe.graph_id
            || self.graph_iteration != recipe.graph_iteration
            || self.serialization_iteration != recipe.serialization_iteration
            || seek
        {
            self.reset();
            if !same_player {
                self.owner = Some(PoseOwner {
                    pawn_handle: player.pawn_handle,
                    pawn_serial: player.pawn_serial,
                    scene_model: player.scene_model,
                    slot: player.slot,
                    hero: player.hero,
                    team: player.team,
                    name: player.name.clone(),
                });
            }
            self.graph_id = recipe.graph_id;
            self.graph_iteration = recipe.graph_iteration;
            self.serialization_iteration = recipe.serialization_iteration;
        }
        self.last_shown_tick.replace(tick) == Some(tick)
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

    /// Evaluates all dirty & due hero slots in parallel on `ComputeTaskPool` after prefetching
    /// any newly seen graphs/clips on the calling thread.
    pub(crate) fn update_all_slots(
        &mut self,
        timeline: &Timeline,
        dirty_mask: u16,
        anim_min_step: f64,
        last_clocks: &mut [f64; SLOT_COUNT],
        slot_ready: &mut [bool; SLOT_COUNT],
    ) -> [bool; SLOT_COUNT] {
        let mut active = [false; SLOT_COUNT];
        let Some(archive) = self.archive.as_mut() else {
            return active;
        };
        let clock_sec = timeline.clock / TICKS_PER_SECOND;
        let blend = timeline.blend();
        let next_frame = timeline.next_frame();

        struct EvalJob {
            tick: i32,
            graph_id: u64,
            graph: Arc<Ag2Graph>,
            tasks: Vec<PoseTask>,
        }
        struct SlotWork {
            prev_job: Option<EvalJob>,
            next_job: Option<EvalJob>,
            clear_next: bool,
            run_blend: bool,
        }

        let mut work: [Option<SlotWork>; SLOT_COUNT] = std::array::from_fn(|_| None);
        let mut parallel_count = 0usize;

        for slot in 0..SLOT_COUNT {
            let slot_dirty = (dirty_mask & (1u16 << slot)) != 0;
            let due = anim_min_step <= 0.0 || (clock_sec - last_clocks[slot]).abs() >= anim_min_step;
            let state = &mut self.slots[slot];
            if slot_ready[slot] && (!slot_dirty || !due) && state.has_blended && state.blended_skeleton.is_some() {
                active[slot] = true;
                continue;
            }
            let Some((shown_tick, shown_recipe, same_tick)) = state.sync_shown(slot, timeline) else {
                slot_ready[slot] = false;
                continue;
            };
            if same_tick && state.has_blended && (timeline.clock - state.last_blend_clock).abs() < 0.25 {
                active[slot] = true;
                slot_ready[slot] = true;
                last_clocks[slot] = clock_sec;
                continue;
            }

            let mut prev_job = None;
            let mut has_prev = true;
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
                } else if let Some(graph) = archive.graph(
                    shown_recipe.graph_id,
                    shown_recipe.external_graphs.as_deref(),
                    shown_recipe.external_clips.as_deref(),
                ) && let Ok(tasks) =
                    decode_v3_recipe(&graph, &shown_recipe.topology, &shown_recipe.dynamic)
                {
                    prefetch_task_clips(&tasks, &graph, archive);
                    prev_job = Some(EvalJob {
                        tick: shown_tick,
                        graph_id: shown_recipe.graph_id,
                        graph,
                        tasks,
                    });
                } else {
                    state.prev_sample = None;
                    state.has_blended = false;
                    has_prev = false;
                }
            }
            if !has_prev {
                slot_ready[slot] = false;
                continue;
            }

            let mut next_job = None;
            let mut clear_next = false;
            let next_info = next_frame.and_then(|frame| {
                let next_p = frame
                    .players
                    .iter()
                    .find(|p| p.alive() && !p.hidden && state.belongs_to(p))?;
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
                    if let Some(graph) = archive.graph(
                        next_recipe.graph_id,
                        next_recipe.external_graphs.as_deref(),
                        next_recipe.external_clips.as_deref(),
                    ) && let Ok(tasks) =
                        decode_v3_recipe(&graph, &next_recipe.topology, &next_recipe.dynamic)
                    {
                        prefetch_task_clips(&tasks, &graph, archive);
                        next_job = Some(EvalJob {
                            tick: next_tick,
                            graph_id: next_recipe.graph_id,
                            graph,
                            tasks,
                        });
                    } else {
                        clear_next = true;
                    }
                }
            } else {
                clear_next = true;
            }

            if prev_job.is_some() || next_job.is_some() {
                parallel_count += 1;
            }
            work[slot] = Some(SlotWork {
                prev_job,
                next_job,
                clear_next,
                run_blend: true,
            });
        }

        let archive_ref: &Ag2Archive = self.archive.as_ref().unwrap();
        let clock = timeline.clock;
        let run_slot = |state: &mut SlotState, sw: SlotWork| -> bool {
            if let Some(job) = sw.prev_job {
                state.prev_sample = evaluate_tasks_cached(
                    &job.tasks,
                    &job.graph,
                    archive_ref,
                    &mut state.cached_poses,
                )
                .map(|pose| EvaluatedSample {
                    tick: job.tick,
                    graph_id: job.graph_id,
                    skeleton: Arc::clone(&job.graph.skeleton),
                    pose,
                });
            }
            if state.prev_sample.is_none() {
                state.has_blended = false;
                return false;
            }
            if let Some(job) = sw.next_job {
                state.next_sample = evaluate_tasks_cached(
                    &job.tasks,
                    &job.graph,
                    archive_ref,
                    &mut state.cached_poses,
                )
                .map(|pose| EvaluatedSample {
                    tick: job.tick,
                    graph_id: job.graph_id,
                    skeleton: Arc::clone(&job.graph.skeleton),
                    pose,
                });
            } else if sw.clear_next {
                state.next_sample = None;
            }
            if sw.run_blend {
                let prev = state.prev_sample.as_ref().unwrap();
                if let Some(next) = state.next_sample.as_ref()
                    && next.skeleton.path == prev.skeleton.path
                {
                    interpolate_poses(&prev.pose, &next.pose, blend, &mut state.blended);
                } else {
                    state.blended.additive = prev.pose.additive;
                    state.blended.transforms.clear();
                    state.blended.transforms.extend_from_slice(&prev.pose.transforms);
                }
                state.blended_skeleton = Some(Arc::clone(&prev.skeleton));
                state.has_blended = true;
                state.last_blend_clock = clock;
            }
            true
        };

        if parallel_count >= 2 {
            let results: Vec<(usize, bool)> = ComputeTaskPool::get().scope(|scope| {
                for (slot, (state, sw_opt)) in
                    self.slots.iter_mut().zip(work.into_iter()).enumerate()
                {
                    let Some(sw) = sw_opt else {
                        continue;
                    };
                    scope.spawn(async move { (slot, run_slot(state, sw)) });
                }
            });
            for (slot, updated) in results {
                active[slot] = updated;
                slot_ready[slot] = updated;
                if updated {
                    last_clocks[slot] = clock_sec;
                }
            }
        } else {
            for (slot, (state, sw_opt)) in
                self.slots.iter_mut().zip(work.into_iter()).enumerate()
            {
                let Some(sw) = sw_opt else {
                    continue;
                };
                let updated = run_slot(state, sw);
                active[slot] = updated;
                slot_ready[slot] = updated;
                if updated {
                    last_clocks[slot] = clock_sec;
                }
            }
        }
        active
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
        let state = &mut self.slots[slot];
        let Some((shown_tick, shown_recipe, same_tick)) = state.sync_shown(slot, timeline) else {
            return false;
        };

        if same_tick && state.has_blended && (timeline.clock - state.last_blend_clock).abs() < 0.25 {
            return true;
        }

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
                .find(|p| p.alive() && !p.hidden && state.belongs_to(p))?;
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
        state.last_blend_clock = timeline.clock;
        true
    }

    /// Cadence may hold a pose across ticks, but not across players or graphs.
    /// Check the shown identities even when update_slot was deferred.
    pub(super) fn slot_skeleton_for(&self, slot: usize, shown: &Player) -> Option<&Ag2Skeleton> {
        let state = self.slots.get(slot)?;
        let recipe = shown.pose_recipe.as_ref()?;
        if usize::from(shown.slot) != slot + 1
            || !shown.alive()
            || shown.hidden
            || recipe.algorithm != 2
            || recipe.version != 3
            || !state.belongs_to(shown)
            || recipe.graph_id != state.graph_id
            || recipe.graph_iteration != state.graph_iteration
            || recipe.serialization_iteration != state.serialization_iteration
        {
            return None;
        }
        self.slot_pose(slot).map(|(_, skeleton)| skeleton)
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
    use crate::{ingest::replay_frames, match_state::Frame};
    use std::path::Path;

    fn cached_read(slot: u8) -> PoseRecipe {
        PoseRecipe {
            algorithm: 2,
            version: 3,
            graph_id: 0xfb5a_3d4f_8f2a_2566, // Kelvin
            graph_iteration: 1,
            serialization_iteration: 1,
            active_slot: 0,
            // One CachedPoseRead (kind 5), with a 32-bit header and six-bit cache index.
            topology: Arc::from([0xb1, 0]),
            dynamic: Box::new([0, 0, 0, 0, slot]),
            external_graphs: None,
            external_clips: None,
        }
    }

    #[test]
    fn shown_tick_cache_resets_on_seeks_and_identity_changes() {
        let recipe = cached_read(0);
        let retained = |from, to, hero, next: &PoseRecipe| {
            let mut slot = SlotState::default();
            let mut player = cached_frame(0).players.pop().unwrap();
            slot.sync_identity(&player, &recipe, from);
            slot.cached_poses[63] = Some(Ag2Pose::zero_additive(1));
            player.hero = hero;
            slot.sync_identity(&player, next, to);
            slot.cached_poses[63].is_some()
        };
        assert!(retained(1, 1, 12, &recipe));
        assert!(retained(1, 129, 12, &recipe));
        assert!(!retained(1, 130, 12, &recipe));
        assert!(!retained(1, 0, 12, &recipe));
        assert!(!retained(i32::MIN, i32::MAX, 12, &recipe));
        assert!(!retained(i32::MAX, i32::MIN, 12, &recipe));
        assert!(!retained(1, 1, 13, &recipe));
        let mut next = recipe.clone();
        next.graph_id += 1;
        assert!(!retained(1, 1, 12, &next));
        let mut next = recipe.clone();
        next.graph_iteration += 1;
        assert!(!retained(1, 1, 12, &next));
        let mut next = recipe.clone();
        next.serialization_iteration += 1;
        assert!(!retained(1, 1, 12, &next));
    }

    fn cached_read_runtime() -> Option<(Ag2Runtime, Arc<Ag2Graph>)> {
        let mut runtime = Ag2Runtime::init();
        let Some(archive) = runtime.archive.as_mut() else {
            assert!(
                std::env::var_os("DM_CAMERA_TEST_ASSETS").is_none(),
                "need Deadlock VPK"
            );
            return None;
        };
        let graph = archive.graph(cached_read(0).graph_id, None, None).unwrap();
        Some((runtime, graph))
    }

    fn cached_frame(index: u8) -> Frame {
        Frame {
            tick: 10 + i32::from(index),
            players: vec![Player {
                slot: 1,
                controller_index: 1,
                pawn_index: 76,
                hero: 12,
                team: 2,
                lane: 0,
                name: "test".into(),
                position: [0.; 3],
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
                flags: Default::default(),
                animation: Default::default(),
                pose_recipe: Some(cached_read(index)),
                soul_bag: None,
            }],
            effects: vec![],
            objectives: vec![],
            projectiles: vec![],
            world_props: vec![],
            links: vec![],
            native_particles: vec![],
            world_effects: vec![],
            pickups: vec![],
            urns: vec![],
            urn_return: None,
            rifts: vec![],
            match_time_secs: None,
        }
    }

    #[test]
    fn pose_owner_reuses_name_storage_for_the_same_player() {
        let player = cached_frame(0).players.pop().unwrap();
        let mut next = player.clone();
        next.pawn_index += 1;
        next.controller_index += 1;
        next.model_override = Some(42);
        assert!(player.same_player(&next));

        let mut slot = SlotState::default();
        let mut recipe = cached_read(0);
        assert!(!slot.belongs_to(&player));
        assert!(!slot.sync_identity(&player, &recipe, 10));
        let name = slot.owner.as_ref().unwrap().name.as_ptr();
        slot.cached_poses[63] = Some(Ag2Pose::zero_additive(1));
        assert!(slot.sync_identity(&next, &recipe, 10));
        assert!(slot.cached_poses[63].is_some());
        assert_eq!(slot.owner.as_ref().unwrap().name.as_ptr(), name);
        assert!(!slot.sync_identity(&next, &recipe, 11));
        assert!(slot.cached_poses[63].is_some());
        assert_eq!(slot.owner.as_ref().unwrap().name.as_ptr(), name);
        recipe.graph_iteration += 1;
        assert!(!slot.sync_identity(&next, &recipe, 12));
        assert!(slot.cached_poses[63].is_none());
        assert_eq!(slot.owner.as_ref().unwrap().name.as_ptr(), name);
    }

    #[test]
    fn pose_bank_cannot_follow_a_recycled_handle_or_replaced_rig() {
        let recipe = cached_read(0);
        let mut player = cached_frame(0).players.pop().unwrap();
        for (index, serial, model) in [(76, 11, 42), (127, 62, 200)] {
            player.pawn_index = index;
            let handle = index as u32 | serial << 14;
            player.pawn_handle = Some(handle);
            player.scene_model = Some(model);
            for (next_handle, next_model) in [
                (Some(handle ^ (1 << 14)), Some(model)),
                (Some(handle), Some(model + 1)),
                (None, Some(model)),
                (Some(handle), None),
            ] {
                let mut slot = SlotState::default();
                slot.sync_identity(&player, &recipe, 10);
                slot.cached_poses[63] = Some(Ag2Pose::zero_additive(1));
                assert!(slot.sync_identity(&player, &recipe, 10));
                assert!(slot.cached_poses[63].is_some());
                let mut changed = player.clone();
                changed.pawn_handle = next_handle;
                changed.scene_model = next_model;
                assert!(changed.same_player(&player));
                assert!(!slot.belongs_to(&changed));
                assert!(!slot.sync_identity(&changed, &recipe, 10));
                assert!(slot.cached_poses[63].is_none());
            }
        }
    }

    #[test]
    fn pose_bank_respects_actor_gaps_and_same_clock_corrections() {
        let mut frame = cached_frame(0);
        let player = &mut frame.players[0];
        player.pawn_handle = Some((1016 << 14) | player.pawn_index as u32);
        player.pawn_serial = Some(1016);
        let mut timeline = Timeline::new(vec![]);
        let mut state = SlotState::default();
        let prime = |state: &mut SlotState, timeline: &mut Timeline| {
            timeline.latch(&frame);
            state.sync_shown(0, timeline).unwrap();
            state.cached_poses[63] = Some(Ag2Pose::zero_additive(1));
            assert!(state.sync_shown(0, timeline).unwrap().2);
            assert!(state.cached_poses[63].is_some());
        };
        let gaps: [fn(&mut Frame); 4] = [
            |f| f.players.clear(),
            |f| f.players[0].hp = 0,
            |f| f.players[0].hidden = true,
            |f| f.players[0].pose_recipe = None,
        ];
        for gap in gaps {
            prime(&mut state, &mut timeline);
            let mut interrupted = frame.clone();
            gap(&mut interrupted);
            timeline.latch(&interrupted);
            assert!(state.sync_shown(0, &timeline).is_none());
            assert!(state.cached_poses[63].is_none());
        }

        prime(&mut state, &mut timeline);
        let mut next = frame.clone();
        next.tick += 1;
        timeline.latch(&next);
        assert!(!state.sync_shown(0, &timeline).unwrap().2);
        assert!(state.cached_poses[63].is_some(), "normal forward sample");
        next.tick += 1;
        next.players[0].pawn_serial = Some(2040); // Same packed handle, different full serial.
        timeline.latch(&next);
        assert!(!state.sync_shown(0, &timeline).unwrap().2);
        assert!(state.cached_poses[63].is_none());

        for replace_timeline in [false, true] {
            timeline = Timeline::new(vec![]);
            prime(&mut state, &mut timeline);
            if replace_timeline {
                timeline = Timeline::new(vec![]);
            }
            timeline.latch(&frame);
            assert!(!state.sync_shown(0, &timeline).unwrap().2);
            assert!(state.cached_poses[63].is_none());
        }
    }

    #[test]
    fn pose_owner_change_drops_cached_reads_and_lookahead_at_the_same_tick() {
        let Some((mut runtime, graph)) = cached_read_runtime() else {
            return;
        };
        let edits: [fn(&mut Player); 4] = [
            |p| p.name.make_ascii_uppercase(),
            |p| p.team += 1,
            |p| p.pawn_handle = Some((11 << 14) | p.pawn_index as u32),
            |p| p.scene_model = Some(42),
        ];
        for edit in edits {
            let mut timeline = Timeline::new((0..2).map(cached_frame).collect());
            timeline.advance(0., true);
            let player = timeline.shown[0].as_ref().unwrap();
            let slot = &mut runtime.slots[0];
            slot.sync_identity(player, player.pose_recipe.as_ref().unwrap(), 10);
            let mut marker = Ag2Pose::from_reference(&graph.skeleton);
            let reference = marker.transforms[0].pos.x;
            marker.transforms[0].pos.x += 8.;
            slot.cached_poses[0] = Some(marker);
            assert!(runtime.update_slot(0, &timeline));
            assert_eq!(runtime.slot_pose(0).unwrap().0.transforms[0].pos.x, reference + 8.);
            assert!(runtime.slots[0].next_sample.is_some());

            // Same hero, graph, iterations and clock. Do not return the held blend,
            // reuse the shown sample, or let CachedPoseRead see the previous player.
            edit(timeline.shown[0].as_mut().unwrap());
            assert!(runtime.update_slot(0, &timeline));
            assert!(runtime.slots[0].cached_poses[0].is_none());
            assert!(runtime.slots[0].next_sample.is_none());
            assert_eq!(runtime.slot_pose(0).unwrap().0.transforms[0].pos.x, reference);
            let shown = timeline.shown[0].as_ref().unwrap();
            assert!(runtime.slot_skeleton_for(0, shown).is_some());
        }
    }

    #[test]
    fn shown_tick_reuses_lookahead_and_promotes_it_at_the_tick_boundary() {
        let Some((mut runtime, graph)) = cached_read_runtime() else {
            return;
        };
        let recipe = cached_read(0);
        let mut timeline = Timeline::new((0..3).map(cached_frame).collect());
        timeline.advance(0., true);
        let slot = &mut runtime.slots[0];
        slot.sync_identity(timeline.shown[0].as_ref().unwrap(), &recipe, 10);
        for i in 0..3 {
            let mut pose = Ag2Pose::from_reference(&graph.skeleton);
            pose.transforms[0].pos.x = i as f32 * 8.;
            slot.cached_poses[i] = Some(pose);
        }
        assert!(runtime.update_slot(0, &timeline));
        // A fresh read instead of reusing either evaluated sample would now produce -1.
        for pose in runtime.slots[0].cached_poses[..2].iter_mut().flatten() {
            pose.transforms[0].pos.x = -1.;
        }
        for (clock, blended_at, x) in [
            (10., 10., 0.),
            (10.125, 10., 0.),
            (10.25, 10.25, 2.),
            (10.5, 10.5, 4.),
            (10.875, 10.875, 7.),
            (11., 11., 8.),
            (11.5, 11.5, 12.),
            (12., 12., 16.),
            (12.125, 12., 16.),
        ] {
            timeline.advance((clock - timeline.clock) / crate::TICKS_PER_SECOND, true);
            assert!(runtime.update_slot(0, &timeline));
            let slot = &runtime.slots[0];
            assert!(slot.cached_poses[2].is_some(), "cache reset at {clock}");
            assert_eq!(slot.prev_sample.as_ref().map(|s| s.tick), timeline.last_tick);
            assert_eq!(
                slot.next_sample.as_ref().map(|s| s.tick),
                timeline.next_frame().map(|f| f.tick)
            );
            assert_eq!(slot.last_blend_clock, blended_at);
            assert_eq!(runtime.slot_pose(0).unwrap().0.transforms[0].pos.x, x);
        }

        // Wrap back to the first tick. A failed decode must hide the old pose and allow retry.
        timeline.advance(0., true);
        assert_eq!(timeline.last_tick, Some(10));
        timeline.shown[0].as_mut().unwrap().pose_recipe = Some(PoseRecipe {
            dynamic: Box::default(),
            ..recipe.clone()
        });
        assert!(!runtime.update_slot(0, &timeline));
        assert!(runtime.slot_pose(0).is_none());
        assert!(runtime.slots[0].cached_poses[2].is_none());
        timeline.shown[0].as_mut().unwrap().pose_recipe = Some(recipe);
        assert!(runtime.update_slot(0, &timeline));
        assert_eq!(runtime.slots[0].prev_sample.as_ref().unwrap().tick, 10);
    }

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
