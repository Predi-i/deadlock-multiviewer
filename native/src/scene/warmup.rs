use bevy::{
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        mesh::RenderMesh,
        render_asset::{RenderAssetBytesPerFrame, RenderAssetBytesPerFrameLimiter, RenderAssets},
        render_resource::PipelineCache,
        texture::GpuImage,
    },
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use super::{actors::Actor, map::MidtownReady};
use crate::{
    SLOT_COUNT,
    animation::Motion,
    app::BoundedDemo,
    cameras,
    director::{Director, Source},
};

pub(crate) const ALL_RIGS: u16 = (1 << SLOT_COUNT) - 1;
const UPLOAD_BYTES: usize = 32 * 1024 * 1024;
const STABLE_FRAMES: u8 = 4;

#[derive(Default)]
struct Work {
    request: Option<Request>,
    rendered_frames: u8,
    previous_counts: Option<(usize, usize)>,
    pending_pipelines: usize,
    missing_images: usize,
    missing_meshes: usize,
}

struct Request {
    images: Vec<AssetId<Image>>,
    meshes: Vec<Handle<Mesh>>,
}

#[derive(Resource, Clone, Default)]
struct RenderWarmup(Arc<Mutex<Work>>);

impl RenderWarmup {
    fn work(&self) -> std::sync::MutexGuard<'_, Work> {
        // Time acquisition only, not the work performed under the lock.
        let _acquire = crate::perf::Phase::UploadLock.enter();
        self.0.lock().unwrap()
    }
}

#[derive(Default)]
struct UploadClock {
    first: Option<f64>,
    current: Option<f64>,
}

impl UploadClock {
    fn submitted(&mut self, now: f64) {
        self.first.get_or_insert(now);
        self.current = Some(now);
    }

    fn timed_out(&self, now: f64) -> bool {
        self.current.is_some_and(|then| now - then >= 20.)
    }
}

#[derive(Resource)]
pub(crate) struct SceneWarmup {
    render: RenderWarmup,
    ready_modes: [bool; 2],
    mode: usize,
    requested: bool,
    preparation: crate::particles::render::replay_warmup::ReplayWarmup,
    launched_at: Instant,
    capture_stats: bool,
    initial_ready: bool,
    main_at: Option<f64>,
    map_at: Option<f64>,
    upload: UploadClock,
    gpu_at: Option<f64>,
    timeout_at: Option<f64>,
    frames: Vec<f32>,
    max_pending: usize,
}

impl SceneWarmup {
    pub(crate) fn waiting_for_replay_effects(&self) -> bool {
        !self.initial_ready && !self.preparation.ready()
    }

    pub(crate) fn hold_initial_rehearsal(&self) -> bool {
        !self.initial_ready
    }

    pub(crate) fn show_preview(&self, director: &Director) -> bool {
        self.initial_ready || self.capture_ready(director)
    }

    pub(crate) fn capture_ready(&self, director: &Director) -> bool {
        self.ready_modes[usize::from(director.focus)]
    }

    #[cfg(windows)]
    pub(crate) fn restart_for_local_rehearsal(&mut self) {
        self.ready_modes = [false; 2];
        self.preparation = default();
        self.requested = false;
        self.launched_at = Instant::now();
        self.initial_ready = false;
        self.main_at = None;
        self.map_at = None;
        self.upload = default();
        self.gpu_at = None;
        self.timeout_at = None;
        self.frames.clear();
        self.max_pending = 0;
        *self.render.work() = Work::default();
    }

    pub(crate) fn report(&self) -> serde_json::Value {
        let mut frames = self.frames.clone();
        frames.sort_by(f32::total_cmp);
        serde_json::json!({
            "firstUpdateSeconds": self.main_at,
            "mapAssetsSeconds": self.map_at, "gpuRequestSeconds": self.upload.first,
            "gpuReadySeconds": self.gpu_at, "timedOutSeconds": self.timeout_at,
            "samples": frames.len(), "p95FrameMs": frames.get(frames.len() * 95 / 100),
            "worstFrameMs": frames.last(), "framesOver50Ms": frames.iter().filter(|&&ms| ms > 50.).count(),
            "framesOver250Ms": frames.iter().filter(|&&ms| ms > 250.).count(),
            "peakPendingPipelines": self.max_pending,
        })
    }
}

pub(crate) fn register(app: &mut App, launched_at: Instant, capture_stats: bool) {
    let render = RenderWarmup::default();
    app.sub_app_mut(RenderApp)
        .insert_resource(render.clone())
        .add_systems(
            Render,
            render_progress
                .in_set(RenderSystems::Render)
                .after(bevy::render::renderer::render_system),
        );
    app.insert_resource(RenderAssetBytesPerFrame::new(UPLOAD_BYTES));
    app.insert_resource(SceneWarmup {
        render,
        ready_modes: [false; 2],
        mode: 0,
        requested: false,
        preparation: default(),
        launched_at,
        capture_stats,
        initial_ready: false,
        main_at: None,
        map_at: None,
        upload: default(),
        gpu_at: None,
        timeout_at: None,
        frames: Vec::new(),
        max_pending: 0,
    })
    .add_systems(Update, progress.after(cameras::update_cameras));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn progress(
    mut state: ResMut<SceneWarmup>,
    director: Res<Director>,
    map: Res<MidtownReady>,
    assets: Res<AssetServer>,
    mut particle_engine: Option<ResMut<crate::particles::NativeParticleEngine>>,
    mut mesh_assets: ResMut<Assets<Mesh>>,
    mut image_assets: ResMut<Assets<Image>>,
    meshes: Query<&Mesh3d>,
    rigs: Query<&Motion>,
    actors: Query<&Actor>,
    time: Res<Time<Real>>,
    bounded_demo: Option<Res<BoundedDemo>>,
) {
    let now = state.launched_at.elapsed().as_secs_f64();
    state.main_at.get_or_insert(now);
    if state.capture_stats && !state.initial_ready && time.delta_secs() > 0. {
        state.frames.push(time.delta_secs() * 1000.);
    }
    let demo = director.timeline.source == Source::Demo;
    if !demo
        && let Some(engine) = particle_engine.as_deref_mut()
        && state
            .preparation
            .cancel(engine, &mut mesh_assets, &mut image_assets)
    {
        state.requested = false;
        *state.render.work() = Work::default();
    }
    let mode = usize::from(director.focus);
    if state.mode != mode {
        state.mode = mode;
        state.requested = false;
        *state.render.work() = Work::default();
    }
    if state.ready_modes[mode] {
        return;
    }
    if map.failed() {
        state.initial_ready = true;
        state.ready_modes[mode] = true;
        return;
    }
    if !map.ready_for_capture(&director) {
        return;
    }
    state.map_at.get_or_insert(now);
    // Decode the replay on the existing VPK worker while the rigs load.
    // The timeline remains held; do not mark a partial effect set as ready.
    if demo
        && !state.requested
        && let Some(engine) = particle_engine.as_deref_mut()
    {
        let _warmup_timing = crate::perf::Phase::Warmup.enter();
        if !state.preparation.prepare(
            engine,
            director.timeline.all_replay_particles(),
            director
                .timeline
                .rehearsal_frames()
                .iter()
                .flat_map(|frame| frame.projectiles.iter().filter_map(|p| p.appearance.model)),
            &mut mesh_assets,
            &mut image_assets,
        ) {
            return;
        }
        // On startup the timeline is held. A previous clip or the pre-latch
        // frame cannot certify that this tick's native batch has been built.
        // Subsequent Grid/Focus switches are not held and must not wait for
        // an exact stamp: their normal cadence can skip moving ticks.
        if !state.initial_ready
            && engine.is_available()
            && !director.timeline.rehearsal_frames().is_empty()
            && (director.timeline.last_tick.is_none() || !engine.batch_matches(&director.timeline))
        {
            return;
        }
    }
    // Audits hold the first tick for every recorded rig. Only normal playback
    // can fall back to placeholders after the usual load window.
    let audit = bounded_demo
        .as_deref()
        .and_then(|demo| demo.cue_audit.as_ref())
        .filter(|_| director.timeline.source == Source::Demo);
    let wait_for_full = director.timeline.roster_valid && now - state.map_at.unwrap_or(now) < 12.;
    if let Some(required) = audit.map(|a| a.slots).or(wait_for_full.then_some(ALL_RIGS))
        && ready_rig_mask(&director, &assets, &actors, &rigs) & required != required
    {
        return;
    }
    if !state.requested {
        let mut required_images: Vec<AssetId<Image>> = map.required_images().collect();
        if let Some(engine) = particle_engine.as_deref_mut() {
            if demo {
                required_images.extend(engine.replay_image_ids());
            } else {
                let _warmup_timing = crate::perf::Phase::Warmup.enter();
                required_images.extend(engine.prewarm_replay(
                    // Live can retain a previous local recording. Its assets
                    // must not be synchronously loaded on a source switch.
                    std::iter::empty(),
                    &mut mesh_assets,
                    &mut image_assets,
                ));
            }
        }
        // Keep startup meshes alive if a rig or particle changes its render entity
        // after the request is captured but before the render-world upload.
        let mut ids: Vec<_> = meshes.iter().map(|mesh| mesh.0.clone()).collect();
        if demo && let Some(engine) = particle_engine.as_deref() {
            state
                .preparation
                .append_model_uploads(engine, &mut required_images, &mut ids);
        }
        ids.sort_unstable_by_key(Handle::id);
        ids.dedup_by_key(|mesh| mesh.id());
        let mut work = state.render.work();
        *work = Work {
            request: Some(Request {
                images: required_images,
                meshes: ids,
            }),
            ..default()
        };
        drop(work);
        state.requested = true;
        // CPU decode is not a GPU upload. Start its timeout only after submission.
        let submitted = state.launched_at.elapsed().as_secs_f64();
        state.upload.submitted(submitted);
        return;
    }
    let (rendered_frames, pending) = {
        let work = state.render.work();
        (work.rendered_frames, work.pending_pipelines)
    };
    state.max_pending = state.max_pending.max(pending);
    if rendered_frames >= STABLE_FRAMES {
        state.initial_ready = true;
        state.ready_modes[mode] = true;
        state.gpu_at.get_or_insert(now);
        state.render.work().request = None;
    } else if state.upload.timed_out(now) {
        state.timeout_at.get_or_insert(now);
        state.initial_ready = true;
        state.ready_modes[mode] = true;
        let mut work = state.render.work();
        work.request = None;
        warn!(
            missing_images = work.missing_images,
            missing_meshes = work.missing_meshes,
            pending_pipelines = work.pending_pipelines,
            "Midtown render preparation timed out"
        );
    }
}

pub(crate) fn ready_rig_mask(
    director: &Director,
    assets: &AssetServer,
    actors: &Query<&Actor>,
    rigs: &Query<&Motion>,
) -> u16 {
    actors
        .iter()
        .filter(|actor| {
            let focused = director.focus && director.selected == actor.slot;
            actor.preferred_appearance(focused) == actor.appearance
                && actor
                    .appearance
                    .and_then(|entity| rigs.get(entity).ok())
                    .is_some_and(|rig| rig.ready(assets))
        })
        .fold(0, |mask, actor| mask | (1u16 << actor.slot))
}

fn render_progress(
    shared: Res<RenderWarmup>,
    images: Res<RenderAssets<GpuImage>>,
    meshes: Res<RenderAssets<RenderMesh>>,
    pipelines: Res<PipelineCache>,
    upload: Res<RenderAssetBytesPerFrameLimiter>,
) {
    let mut work = shared.work();
    let Some(request) = work.request.as_ref() else {
        return;
    };
    let missing_images = request
        .images
        .iter()
        .filter(|id| images.get(**id).is_none())
        .count();
    let missing_meshes = request
        .meshes
        .iter()
        .filter(|mesh| meshes.get(mesh.id()).is_none())
        .count();
    work.missing_images = missing_images;
    work.missing_meshes = missing_meshes;
    let counts = (images.iter().count(), meshes.iter().count());
    work.pending_pipelines = pipelines.waiting_pipelines().count();
    let uploading = upload
        .bytes_written
        .load(std::sync::atomic::Ordering::Relaxed)
        != 0;
    work.rendered_frames =
        if missing_images == 0 && missing_meshes == 0 && work.pending_pipelines == 0 {
            work.rendered_frames.saturating_add(1)
        } else {
            0
        };
    let _ = (counts, uploading);
    work.previous_counts = Some(counts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_modes_gets_a_new_upload_timeout_not_a_new_startup_measurement() {
        let mut clock = UploadClock::default();
        assert!(!clock.timed_out(999.));
        clock.submitted(1.25);
        assert!(clock.timed_out(21.25));
        clock.submitted(180.);
        assert_eq!(clock.first, Some(1.25));
        assert!(!clock.timed_out(180.));
        assert!(!clock.timed_out(199.999));
        assert!(clock.timed_out(200.));
    }
}
