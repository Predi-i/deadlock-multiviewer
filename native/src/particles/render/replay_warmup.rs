//! Bound replay preparation without changing particle simulation or live ingestion.
//! Only the loading state owns this cursor; the engine's immutable VPK caches
//! remain useful on the next Open Mix. Asset uploads stay in the main world.
use super::*;
use std::time::{Duration, Instant};

pub(super) type TextureJob = (String, Option<Vec<GradientStop>>, bool);

#[derive(Default)]
pub(super) struct Dependencies {
    pub textures: Vec<TextureJob>,
    pub models: Vec<String>,
    pub overrides: Vec<String>,
    pub unknown_systems: usize,
    pub failed_systems: usize,
}

pub(super) fn roots(resources: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut seen = HashSet::new();
    resources
        .chain([
            SOUL_ORB_AMBER,
            SOUL_ORB_SAPPHIRE,
            DROPPED_SOUL_AMBER,
            DROPPED_SOUL_SAPPHIRE,
        ])
        .filter(|&id| seen.insert(id))
        .collect()
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[default]
    Start,
    Systems,
    Textures,
    Models,
    Overrides,
    Ready,
}

#[derive(Default)]
pub(crate) struct ReplayWarmup {
    stage: Stage,
    roots: Vec<u64>,
    direct_models: Vec<String>,
    deps: Dependencies,
    next: usize,
    progress: Option<((Stage, usize, usize), Instant)>,
    started: Option<Instant>,
    requests: [usize; 4],
    unknown_models: usize,
    scan_us: u128,
    max_step_us: u128,
    slowest: Stage,
    fallback_us: u128,
    #[cfg(test)]
    used_fallback: bool,
}

impl ReplayWarmup {
    fn transition(&mut self, stage: Stage) {
        self.stage = stage;
        self.next = 0;
    }

    fn queued(&self, engine: &NativeParticleEngine) -> usize {
        match self.stage {
            Stage::Systems => engine.pending_systems.len(),
            Stage::Textures => engine.pending_textures.len(),
            Stage::Models => engine.pending_models.len(),
            Stage::Overrides => engine.pending_overrides.len() + engine.deferred_overrides.len(),
            _ => 0,
        }
    }

    fn stalled(&mut self, engine: &NativeParticleEngine, now: Instant) -> bool {
        self.stalled_at((self.stage, self.next, self.queued(engine)), now)
    }

    fn stalled_at(&mut self, marker: (Stage, usize, usize), now: Instant) -> bool {
        let (previous, last) = self.progress.get_or_insert((marker, now));
        if *previous != marker {
            *previous = marker;
            *last = now;
        }
        now.saturating_duration_since(*last) >= Duration::from_secs(10)
    }

    pub(crate) fn ready(&self) -> bool {
        self.stage == Stage::Ready
    }

    pub(crate) fn cancel(
        &mut self,
        engine: &mut NativeParticleEngine,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> bool {
        if self.stage == Stage::Start {
            return false;
        }
        engine.cancel_replay_work(meshes, images);
        *self = default();
        true
    }

    pub(crate) fn prepare(
        &mut self,
        engine: &mut NativeParticleEngine,
        resources: impl Iterator<Item = u64>,
        model_ids: impl Iterator<Item = u64>,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> bool {
        if self.ready() {
            return true;
        }
        if !engine.is_available() {
            self.stage = Stage::Ready;
            if crate::perf::dm_profile_enabled() {
                eprintln!("[DM_PREP] archive=0");
            }
            return true;
        }
        let step = (cfg!(test) || crate::perf::dm_profile_enabled()).then(Instant::now);
        let stage = self.stage;
        if self.stage == Stage::Start {
            // A second selection may supersede an unfinished preparation.
            engine.cancel_replay_work(meshes, images);
            engine.loading_replay = true;
            self.started = Some(Instant::now());
            self.roots = roots(resources);
            // These models are drawn directly, not by a particle renderer.
            // They do not appear in the system graph.
            let archive = engine.archive.as_ref().unwrap();
            let mut seen = HashSet::new();
            self.direct_models = model_ids
                .filter(|&id| seen.insert(id))
                .filter_map(|id| archive.model_path_for_id(id))
                .map(str::to_owned)
                .collect();
            self.unknown_models = seen.len() - self.direct_models.len();
            self.transition(Stage::Systems);
            self.scan_us = step.map_or(0, |time| time.elapsed().as_micros());
        }
        // update_native_particles already drains the existing decoder's responses.
        // Never block this schedule on a send/receive, and never drop a request when full.
        let completed = self.schedule(engine, images);
        if let Some(time) = step {
            let spent = time.elapsed().as_micros();
            if spent >= self.max_step_us {
                self.max_step_us = spent;
                self.slowest = stage;
            }
        }
        if !completed {
            if !self.stalled(engine, Instant::now()) {
                return false;
            }
            let emergency = step.map(|_| Instant::now());
            // A disconnected decoder must neither strand the operator nor
            // silently discard any layer. Reuse the complete CPU path on failure.
            warn!(
                "Particle warmup stopped advancing at {:?}; finishing synchronously",
                self.stage
            );
            #[cfg(test)]
            {
                self.used_fallback = true;
            }
            // A dead receiver cannot serve a later recording either. Finish
            // this replay using the same decoders, then start fresh on demand.
            // Dropping the receiver also disconnects any stale pending replies.
            engine.cancel_replay_work(meshes, images);
            engine.prewarm_replay(self.roots.iter().copied(), meshes, images);
            // Recover even when the queue stopped before the dependency scan.
            self.deps = engine.replay_dependencies(&self.roots);
            self.deps.models.extend(self.direct_models.iter().cloned());
            let mut unlimited = usize::MAX;
            for path in &self.direct_models {
                engine.ensure_model_meshes(path, meshes, images, &mut unlimited);
            }
            self.fallback_us = emergency.map_or(0, |time| time.elapsed().as_micros());
        }
        engine.loading_replay = false;
        if cfg!(test) || crate::perf::dm_profile_enabled() {
            eprintln!(
                concat!(
                    "[DM_PREP] archive=1 roots={} textures={} models={} direct_models={} overrides={} elapsed_us={} ",
                    "sent_systems={} sent_textures={} sent_models={} sent_overrides={} unknown_systems={} ",
                    "failed_systems={} unknown_direct_models={} fallback_timeout={} ",
                    "scan_us={} max_schedule_us={} slowest={:?} fallback_us={}"
                ),
                self.roots.len(),
                self.deps.textures.len(),
                self.deps.models.len(),
                self.direct_models.len(),
                self.deps.overrides.len(),
                self.started.unwrap().elapsed().as_micros(),
                self.requests[0],
                self.requests[1],
                self.requests[2],
                self.requests[3],
                self.deps.unknown_systems,
                self.deps.failed_systems,
                self.unknown_models,
                usize::from(!completed),
                self.scan_us,
                self.max_step_us,
                self.slowest,
                self.fallback_us,
            );
        }
        // Retain just the current recording's model paths for the GPU gate.
        let mut models = std::mem::take(&mut self.deps.models);
        models.sort_unstable();
        models.dedup();
        *self = Self {
            stage: Stage::Ready,
            requests: self.requests,
            deps: Dependencies {
                models,
                ..default()
            },
            #[cfg(test)]
            used_fallback: self.used_fallback,
            ..default()
        };
        true
    }

    pub(crate) fn append_model_uploads(
        &self,
        engine: &NativeParticleEngine,
        images: &mut Vec<AssetId<Image>>,
        meshes: &mut Vec<Handle<Mesh>>,
    ) {
        for path in &self.deps.models {
            if let Some(Some(parts)) = engine.model_meshes.get(path) {
                for part in parts {
                    meshes.push(part.mesh.clone());
                    if let Some(base) = &part.base_tex {
                        images.push(base.id());
                    }
                }
            }
        }
    }

    fn schedule(&mut self, engine: &mut NativeParticleEngine, images: &mut Assets<Image>) -> bool {
        if self.stage == Stage::Systems {
            while let Some(&id) = self.roots.get(self.next) {
                if !engine.archive.as_ref().unwrap().has_cached_system_id(id)
                    && !engine.pending_systems.contains(&id)
                {
                    if engine.pending_systems.len() >= 32 || !engine.queue_async_system(id) {
                        return false;
                    }
                    self.requests[0] += 1;
                }
                self.next += 1;
            }
            if self.queued(engine) != 0 {
                return false;
            }
            self.deps = engine.replay_dependencies(&self.roots);
            self.deps.models.extend(self.direct_models.iter().cloned());
            self.transition(Stage::Textures);
        }
        if self.stage == Stage::Textures {
            while let Some((path, stops, repeat)) = self.deps.textures.get(self.next) {
                if engine.lookup_tex_id(path, *repeat).is_none() {
                    let key = (path.clone(), *repeat);
                    if !engine.pending_textures.contains(&key) {
                        if let Some(stops) = stops {
                            // Procedural ramps never require a VPK read.
                            let mut no_disk_reads = 0;
                            engine.ensure_texture_or_gradient(
                                path,
                                Some(stops),
                                *repeat,
                                images,
                                &mut no_disk_reads,
                            );
                        } else {
                            if engine.pending_textures.len() >= MAX_NEW_TEXTURES_PER_FRAME {
                                return false;
                            }
                            engine.queue_async_texture(path, *repeat);
                            if !engine.pending_textures.contains(&key) {
                                return false;
                            }
                            self.requests[1] += 1;
                        }
                    }
                }
                self.next += 1;
            }
            if self.queued(engine) != 0 {
                return false;
            }
            self.transition(Stage::Models);
        }
        if self.stage == Stage::Models {
            while let Some(path) = self.deps.models.get(self.next) {
                if !engine.model_meshes.contains_key(path) && !engine.pending_models.contains(path)
                {
                    if engine.pending_models.len() >= MAX_NEW_MODELS_PER_FRAME
                        || !engine.queue_async_model(path)
                    {
                        return false;
                    }
                    self.requests[2] += 1;
                }
                self.next += 1;
            }
            if self.queued(engine) != 0 {
                return false;
            }
            self.transition(Stage::Overrides);
        }
        while let Some(path) = self.deps.overrides.get(self.next) {
            if !engine.override_mats.contains_key(path)
                && !engine.pending_overrides.contains(path)
                && !engine.deferred_overrides.contains_key(path)
            {
                if self.queued(engine) >= MAX_NEW_TEXTURES_PER_FRAME {
                    return false;
                }
                engine.queue_async_override_mat(path);
                if !engine.pending_overrides.contains(path) {
                    return false;
                }
                self.requests[3] += 1;
            }
            self.next += 1;
        }
        self.queued(engine) == 0
    }

    #[cfg(test)]
    pub(super) fn requests(&self) -> [usize; 4] {
        self.requests
    }

    #[cfg(test)]
    pub(super) fn used_fallback(&self) -> bool {
        self.used_fallback
    }
}

#[cfg(test)]
pub(super) fn check_stalled_recovery(
    engine: &mut NativeParticleEngine,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
) {
    // A prior decoder died with a request still counted as pending.
    let now = Instant::now();
    let mut job = ReplayWarmup {
        stage: Stage::Systems,
        roots: vec![SOUL_ORB_AMBER],
        next: 1,
        progress: Some(((Stage::Systems, 1, 1), now - Duration::from_secs(11))),
        started: Some(now),
        ..default()
    };
    engine.loading_replay = true;
    assert!(engine.pending_systems.insert(SOUL_ORB_AMBER));
    assert!(job.prepare(
        engine,
        std::iter::empty(),
        std::iter::empty(),
        meshes,
        images
    ));
    assert!(job.used_fallback());
    assert!(engine.pending_systems.is_empty());
    assert!(engine.async_worker.is_none());
}

#[cfg(test)]
pub(super) fn check_source_handoff(
    engine: &mut NativeParticleEngine,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
) {
    // Place a real reply and an unresolved item on opposite sides of the
    // handoff. No files or actual live session are needed for this test.
    fn stage_reply(engine: &mut NativeParticleEngine, path: &str) -> mpsc::Receiver<AsyncLoadReq> {
        let (tx, reqs) = mpsc::sync_channel(2);
        let (replies, rx) = mpsc::sync_channel(2);
        assert!(engine.pending_models.insert(path.into()));
        assert!(
            replies
                .try_send(AsyncLoadResp::Model {
                    path: path.into(),
                    decoded: None,
                })
                .is_ok()
        );
        engine.async_worker = Some(ParticleAsyncWorker {
            tx,
            rx: Mutex::new(rx),
        });
        reqs
    }
    // Both systems own ResMut<NativeParticleEngine>, so either can run
    // first. The second cancellation must not discard a new Live request.
    for render_first in [false, true] {
        let mut job = ReplayWarmup {
            stage: Stage::Systems,
            ..default()
        };
        engine.loading_replay = true;
        let old = stage_reply(engine, "test/old");
        assert!(engine.pending_systems.insert(SOUL_ORB_AMBER));
        if render_first {
            engine.cancel_replay_work(meshes, images);
        } else {
            assert!(job.cancel(engine, meshes, images));
        }
        assert!(engine.pending_systems.is_empty());
        assert!(matches!(
            old.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert!(matches!(engine.model_meshes.remove("test/old"), Some(None)));

        let live = stage_reply(engine, "test/live");
        assert!(engine.pending_systems.insert(SOUL_ORB_SAPPHIRE));
        if render_first {
            assert!(job.cancel(engine, meshes, images));
        } else {
            engine.cancel_replay_work(meshes, images);
        }
        assert_eq!(job.stage, Stage::Start);
        assert!(engine.pending_systems.remove(&SOUL_ORB_SAPPHIRE));
        assert!(!job.cancel(engine, meshes, images));
        assert!(!engine.loading_replay);
        assert!(matches!(live.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(engine.drain_async_responses(meshes, images));
        assert!(matches!(
            engine.model_meshes.remove("test/live"),
            Some(None)
        ));
        engine.async_worker = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_roots_keep_first_use_order_and_do_not_lose_ambient_layers() {
        let ids = [8, 8, SOUL_ORB_SAPPHIRE, 6, 8, 6, 4];
        assert_eq!(
            roots(ids.into_iter()),
            [
                8,
                SOUL_ORB_SAPPHIRE,
                6,
                4,
                SOUL_ORB_AMBER,
                DROPPED_SOUL_AMBER,
                DROPPED_SOUL_SAPPHIRE
            ]
        );
        assert_eq!(roots([].into_iter()).len(), 4);
    }

    #[test]
    fn slow_work_is_not_stalled_when_requests_or_responses_advance() {
        let mut job = ReplayWarmup::default();
        let start = Instant::now();
        let check = |job: &mut ReplayWarmup, seconds, stage, next, queued| {
            job.stalled_at((stage, next, queued), start + Duration::from_secs(seconds))
        };
        assert!(!check(&mut job, 0, Stage::Systems, 5, 5));
        assert!(!check(&mut job, 7, Stage::Systems, 6, 5));
        assert!(!check(&mut job, 14, Stage::Systems, 6, 4));
        assert!(!check(&mut job, 21, Stage::Textures, 6, 4));
        assert!(!check(&mut job, 30, Stage::Textures, 6, 4));
        assert!(check(&mut job, 31, Stage::Textures, 6, 4));
    }
}
