mod dash_audit;
mod live;
mod particle_audit;

pub(crate) use live::run_live_command;
pub(crate) use particle_audit::run_particle_report;

use crate::{
    SLOT_COUNT, animation,
    cameras::{GridExperiment, Preview},
    director::{Director, Source},
    scene::{
        actors::Actor,
        map::MidtownReady,
        warmup::{self, SceneWarmup},
    },
    ziplines,
};
use bevy::{
    app::{AnimationSystems, AppExit},
    camera::visibility::{VisibilitySystems, VisibleEntities},
    diagnostic::DiagnosticsStore,
    prelude::*,
    render::{Render, RenderApp, RenderSystems, diagnostic::RenderDiagnosticsPlugin},
    transform::TransformSystems,
};
use std::{
    any::TypeId,
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::Instant,
};

#[derive(Resource, Clone)]
struct CpuProfileState(Arc<CpuProfileInner>);

struct CpuProfileInner {
    sampling: AtomicBool,
    main: Mutex<MainCpuTimings>,
    render: Mutex<RenderCpuTimings>,
}

#[derive(Default)]
struct MainCpuTimings {
    frame_start: Option<Instant>,
    last_end: Option<Instant>,
    post_start: Option<Instant>,
    anim_start: Option<Instant>,
    anim_end: Option<Instant>,
    transform_start: Option<Instant>,
    transform_end: Option<Instant>,
    vis_start: Option<Instant>,
    vis_end: Option<Instant>,
    samples: BTreeMap<&'static str, Vec<f64>>,
}

#[derive(Default)]
struct RenderCpuTimings {
    prepare_start: Option<Instant>,
    render_start: Option<Instant>,
    render_end: Option<Instant>,
    samples: BTreeMap<&'static str, Vec<f64>>,
}

fn push_ms(
    samples: &mut BTreeMap<&'static str, Vec<f64>>,
    key: &'static str,
    a: Option<Instant>,
    b: Option<Instant>,
) {
    if let (Some(a), Some(b)) = (a, b)
        && let Some(dur) = b.checked_duration_since(a)
    {
        samples.entry(key).or_default().push(dur.as_secs_f64() * 1000.0);
    }
}

fn cpu_first(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut main = state.0.main.lock().unwrap();
    let prev_end = main.last_end.take();
    push_ms(&mut main.samples, "main/frame_gap", prev_end, Some(now));
    main.frame_start = Some(now);
}

fn cpu_post_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().post_start = Some(Instant::now());
}

fn cpu_anim_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().anim_start = Some(Instant::now());
}

fn cpu_anim_end(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().anim_end = Some(Instant::now());
}

fn cpu_transform_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().transform_start = Some(Instant::now());
}

fn cpu_transform_end(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().transform_end = Some(Instant::now());
}

fn cpu_vis_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().vis_start = Some(Instant::now());
}

fn cpu_vis_end(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.main.lock().unwrap().vis_end = Some(Instant::now());
}

fn cpu_last(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut main = state.0.main.lock().unwrap();
    let frame_start = main.frame_start;
    let post_start = main.post_start;
    let anim_start = main.anim_start;
    let anim_end = main.anim_end;
    let transform_start = main.transform_start;
    let transform_end = main.transform_end;
    let vis_start = main.vis_start;
    let vis_end = main.vis_end;
    push_ms(&mut main.samples, "main/pre_and_update", frame_start, post_start);
    push_ms(&mut main.samples, "main/anim", anim_start, anim_end);
    push_ms(&mut main.samples, "main/transform", transform_start, transform_end);
    push_ms(&mut main.samples, "main/visibility", vis_start, vis_end);
    push_ms(&mut main.samples, "main/post_total", post_start, Some(now));
    push_ms(&mut main.samples, "main/total", frame_start, Some(now));
    main.last_end = Some(now);
}

fn render_prepare_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.render.lock().unwrap().prepare_start = Some(Instant::now());
}

fn render_exec_start(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.render.lock().unwrap().render_start = Some(Instant::now());
}

fn render_exec_end(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    state.0.render.lock().unwrap().render_end = Some(Instant::now());
}

fn render_cleanup_end(state: Res<CpuProfileState>) {
    if !state.0.sampling.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut render = state.0.render.lock().unwrap();
    let prepare_start = render.prepare_start;
    let render_start = render.render_start;
    let render_end = render.render_end;
    push_ms(&mut render.samples, "render_cpu/prepare_queue", prepare_start, render_start);
    push_ms(&mut render.samples, "render_cpu/render_node", render_start, render_end);
    push_ms(&mut render.samples, "render_cpu/cleanup", render_end, Some(now));
    push_ms(&mut render.samples, "render_cpu/total", prepare_start, Some(now));
}

pub(crate) fn register(
    app: &mut App,
    report: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    capture_tick: Option<i32>,
    seconds: f32,
    render_profile: bool,
) {
    dash_audit::register(app);
    particle_audit::register(app);
    let cpu_profile = if render_profile {
        app.add_plugins(RenderDiagnosticsPlugin);
        let state = CpuProfileState(Arc::new(CpuProfileInner {
            sampling: AtomicBool::new(false),
            main: Mutex::new(MainCpuTimings::default()),
            render: Mutex::new(RenderCpuTimings::default()),
        }));
        app.insert_resource(state.clone())
            .add_systems(First, cpu_first)
            .add_systems(
                PostUpdate,
                (
                    cpu_post_start
                        .before(AnimationSystems)
                        .before(TransformSystems::Propagate),
                    cpu_anim_start.before(AnimationSystems),
                    cpu_anim_end.after(AnimationSystems),
                    cpu_transform_start.before(TransformSystems::Propagate),
                    cpu_transform_end.after(TransformSystems::Propagate),
                    cpu_vis_start.before(VisibilitySystems::CheckVisibility),
                    cpu_vis_end.after(VisibilitySystems::CheckVisibility),
                ),
            )
            .add_systems(Last, cpu_last);
        app.sub_app_mut(RenderApp)
            .insert_resource(state.clone())
            .add_systems(
                Render,
                (
                    render_prepare_start.before(RenderSystems::ManageViews),
                    render_exec_start
                        .in_set(RenderSystems::Render)
                        .before(bevy::render::renderer::render_system),
                    render_exec_end
                        .in_set(RenderSystems::Render)
                        .after(bevy::render::renderer::render_system),
                    render_cleanup_end.in_set(RenderSystems::Cleanup),
                ),
            );
        Some(state)
    } else {
        None
    };
    if let Some(path) = report {
        app.insert_resource(Benchmark {
            seconds,
            path,
            elapsed: 0.,
            frames: Vec::new(),
            first_tick: None,
            screenshot,
            capture_tick,
            captured_tick: None,
            snapshot_taken: false,
            capture_complete: false,
            ready_at: None,
            sample_start: None,
            steady_seconds: 0.,
            rendered_slots: [0; SLOT_COUNT],
            focused_frames: 0,
            selected_zipline_frames: 0,
            previous_pose: [[None; 4]; SLOT_COUNT],
            animated_pose_frames: [0; SLOT_COUNT],
            render_profile: render_profile.then(RenderProfile::default),
            cpu_profile,
        })
        .add_systems(Update, benchmark.after(warmup::progress));
    } else if let Some(path) = screenshot {
        app.insert_resource(ReadyCapture {
            path,
            ready_seconds: 0.,
            saved: false,
        })
        .add_systems(Update, capture_when_ready);
    }
}

#[derive(Resource)]
struct Benchmark {
    seconds: f32,
    path: PathBuf,
    elapsed: f32,
    frames: Vec<f32>,
    first_tick: Option<i32>,
    screenshot: Option<PathBuf>,
    capture_tick: Option<i32>,
    captured_tick: Option<i32>,
    snapshot_taken: bool,
    capture_complete: bool,
    ready_at: Option<f32>,
    sample_start: Option<f32>,
    steady_seconds: f32,
    rendered_slots: [u32; SLOT_COUNT],
    focused_frames: u32,
    selected_zipline_frames: u32,
    previous_pose: [[Option<(Entity, Quat)>; 4]; SLOT_COUNT],
    animated_pose_frames: [u32; SLOT_COUNT],
    render_profile: Option<RenderProfile>,
    cpu_profile: Option<CpuProfileState>,
}

#[derive(Default)]
struct RenderProfile {
    frames: BTreeMap<String, (Instant, Vec<f64>)>,
    visible_meshes: Vec<f64>,
}

impl RenderProfile {
    fn sample(&mut self, store: &DiagnosticsStore) {
        for diagnostic in store
            .iter()
            .filter(|item| item.path().as_str().starts_with("render/"))
        {
            let Some(latest) = diagnostic.measurement() else {
                continue;
            };
            let (time, samples) = self
                .frames
                .entry(diagnostic.path().as_str().to_owned())
                .or_insert_with(|| (latest.time, Vec::new()));
            if latest.time == *time && !samples.is_empty() {
                continue;
            }
            *time = latest.time;
            samples.push(
                diagnostic
                    .measurements()
                    .filter(|item| item.time == latest.time)
                    .map(|item| item.value)
                    .sum(),
            );
        }
    }

    fn report(&self, cpu_profile: Option<&CpuProfileState>) -> serde_json::Value {
        fn stats(values: &[f64]) -> serde_json::Value {
            let mut sorted = values.to_vec();
            sorted.sort_by(f64::total_cmp);
            serde_json::json!({"samples": sorted.len(), "p50": sorted.get(sorted.len() / 2),
                "p95": sorted.get(sorted.len() * 95 / 100)})
        }
        let passes: BTreeMap<_, _> = self
            .frames
            .iter()
            .map(|(path, (_, samples))| (path, stats(samples)))
            .collect();
        let mut cpu_phases = BTreeMap::new();
        if let Some(cpu) = cpu_profile {
            for (path, samples) in &cpu.0.main.lock().unwrap().samples {
                cpu_phases.insert(*path, stats(samples));
            }
            for (path, samples) in &cpu.0.render.lock().unwrap().samples {
                cpu_phases.insert(*path, stats(samples));
            }
        }
        serde_json::json!({"passes": passes, "cpuPhases": cpu_phases, "visibleMeshesAcrossViews": stats(&self.visible_meshes)})
    }
}

#[derive(Resource)]
struct ReadyCapture {
    path: PathBuf,
    ready_seconds: f32,
    saved: bool,
}

fn capture_window(commands: &mut Commands, path: PathBuf) -> Entity {
    use bevy::render::view::screenshot::{Screenshot, save_to_disk};
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path))
        .id()
}

fn capture_benchmark(commands: &mut Commands, path: PathBuf) {
    let screenshot = capture_window(commands, path);
    commands.entity(screenshot).observe(
        |capture: On<bevy::render::view::screenshot::ScreenshotCaptured>,
         mut benchmark: ResMut<Benchmark>,
         mut director: ResMut<Director>| {
            // A minimized window can return a 1x1 surface instead of the scene.
            benchmark.capture_complete = capture.image.width() > 1 && capture.image.height() > 1;
            if !benchmark.capture_complete {
                benchmark.snapshot_taken = false;
                benchmark.captured_tick = None;
            } else {
                director.capture_tick = None;
            }
        },
    );
}

fn capture_when_ready(
    mut commands: Commands,
    time: Res<Time<Real>>,
    assets: Res<AssetServer>,
    director: Res<Director>,
    map: Res<MidtownReady>,
    warmup: Res<SceneWarmup>,
    rigs: Query<&animation::Motion>,
    actors: Query<&Actor>,
    mut capture: ResMut<ReadyCapture>,
) {
    if capture.saved
        || !map.ready_for_capture(&director)
        || !warmup.capture_ready(&director)
        || warmup::ready_rigs(&director, &assets, &actors, &rigs) != SLOT_COUNT
    {
        return;
    }
    capture.ready_seconds = steady_elapsed(capture.ready_seconds, time.delta_secs());
    if capture.ready_seconds >= 4. {
        capture_window(&mut commands, capture.path.clone());
        capture.saved = true;
    }
}

fn steady_elapsed(previous: f32, delta: f32) -> f32 {
    if delta < 0.25 { previous + delta } else { 0. }
}

fn benchmark(
    mut commands: Commands,
    time: Res<Time<Real>>,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut benchmark: ResMut<Benchmark>,
    mut exit: MessageWriter<AppExit>,
    rigs: Query<&animation::Motion>,
    actors: Query<&Actor>,
    transforms: Query<&Transform>,
    ziplines: Query<&ziplines::Zipline>,
    map: Res<MidtownReady>,
    warmup: Res<SceneWarmup>,
    cameras: Query<(
        &Preview,
        &Camera,
        &VisibleEntities,
        Option<&crate::cameras::AtlasSlotActive>,
    )>,
    atlas_stats: Option<Res<crate::grid_atlas::GridAtlasStats>>,
    experiment: Res<GridExperiment>,
    diagnostics: Option<Res<DiagnosticsStore>>,
) {
    benchmark.elapsed += time.delta_secs();
    let rigs_ready = warmup::ready_rigs(&director, &assets, &actors, &rigs);
    if director.timeline.last_tick.is_some()
        && map.ready_for_capture(&director)
        && warmup.capture_ready(&director)
        && rigs_ready == SLOT_COUNT
    {
        let elapsed = benchmark.elapsed;
        let ready_at = *benchmark.ready_at.get_or_insert(elapsed);
        if !benchmark.snapshot_taken
            && elapsed - ready_at >= 1.25
            && benchmark
                .capture_tick
                .zip(director.timeline.last_tick)
                .is_some_and(|(target, actual)| actual >= target)
            && let Some(path) = benchmark.screenshot.clone()
        {
            benchmark.captured_tick = director.timeline.last_tick;
            benchmark.snapshot_taken = true;
            capture_benchmark(&mut commands, path);
        }
        if benchmark.sample_start.is_none() {
            benchmark.steady_seconds = steady_elapsed(benchmark.steady_seconds, time.delta_secs());
            if benchmark.steady_seconds >= 2.5 {
                benchmark.sample_start = Some(elapsed);
                if let Some(cpu) = &benchmark.cpu_profile {
                    cpu.0.sampling.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    if let Some(start) = benchmark.sample_start {
        let selected_riding = director.focus
            && actors
                .iter()
                .find(|actor| actor.slot == director.selected)
                .and_then(|actor| rigs.get(actor.appearance?).ok())
                .is_some_and(animation::Motion::riding);
        if selected_riding {
            benchmark.selected_zipline_frames += 1;
        }
        if benchmark.first_tick.is_none() {
            benchmark.first_tick = director.timeline.last_tick;
        }
        benchmark.frames.push(time.delta_secs() * 1000.);
        for actor in &actors {
            if !actor.flags.alive || (director.focus && actor.slot != director.selected) {
                benchmark.previous_pose[actor.slot] = [None; 4];
                continue;
            }
            let Some(rig) = actor.appearance.and_then(|entity| rigs.get(entity).ok()) else {
                benchmark.previous_pose[actor.slot] = [None; 4];
                continue;
            };
            let pose = rig.pose_joints().map(|joint| {
                let entity = joint?;
                transforms
                    .get(entity)
                    .ok()
                    .map(|transform| (entity, transform.rotation))
            });
            if pose
                .iter()
                .zip(benchmark.previous_pose[actor.slot])
                .any(|(now, old)| {
                    let (Some((entity, rotation)), Some((previous, before))) = (now, old) else {
                        return false;
                    };
                    *entity == previous && rotation.dot(before).abs() < 0.999_999
                })
            {
                benchmark.animated_pose_frames[actor.slot] += 1;
            }
            benchmark.previous_pose[actor.slot] = pose;
        }
        if let Some(profile) = &mut benchmark.render_profile {
            if let Some(diagnostics) = &diagnostics {
                profile.sample(diagnostics);
            }
            let camera_meshes: usize = cameras
                .iter()
                .filter(|(_, camera, _, _)| camera.is_active)
                .map(|(_, _, visible, _)| visible.get(TypeId::of::<Mesh3d>()).len())
                .sum();
            let atlas_meshes = atlas_stats.as_ref().map_or(0, |s| s.drawn_items());
            profile
                .visible_meshes
                .push((camera_meshes + atlas_meshes) as f64);
        }
        for (preview, camera, _, atlas) in &cameras {
            if camera.is_active || atlas.is_some_and(|s| s.0) {
                if let Some(slot) = preview.slot {
                    benchmark.rendered_slots[slot] += 1;
                } else {
                    benchmark.focused_frames += 1;
                }
            }
        }
        if !benchmark.snapshot_taken
            && benchmark.capture_tick.is_none()
            && benchmark.elapsed >= start + 2.
            && (!director.focus || selected_riding || benchmark.elapsed >= start + 3.)
        {
            if let Some(path) = benchmark.screenshot.clone() {
                benchmark.captured_tick = director.timeline.last_tick;
                capture_benchmark(&mut commands, path);
            }
            benchmark.snapshot_taken = true;
        }
    }
    let finish = benchmark
        .sample_start
        .map_or(180., |start| start + benchmark.seconds);
    let awaiting_capture = benchmark.screenshot.is_some() && !benchmark.capture_complete;
    if benchmark.elapsed < finish || (awaiting_capture && benchmark.elapsed < 180.) {
        return;
    }
    benchmark.frames.sort_by(f32::total_cmp);
    let sample = &benchmark.frames;
    let p95 = sample.get(sample.len() * 95 / 100).copied();
    let p50 = sample.get(sample.len() / 2).copied();
    let p99 = sample.get(sample.len() * 99 / 100).copied();
    let fps = if sample.is_empty() {
        0.
    } else {
        1000. * sample.len() as f32 / sample.iter().sum::<f32>()
    };
    let players = director
        .timeline
        .shown
        .iter()
        .filter(|p| p.is_some())
        .count();
    let seconds = sample.iter().sum::<f32>() * 0.001;
    let preview_hz = if seconds == 0. {
        vec![]
    } else if director.focus {
        vec![benchmark.focused_frames as f32 / seconds]
    } else {
        benchmark
            .rendered_slots
            .iter()
            .enumerate()
            .filter(|(slot, _)| experiment.includes_slot(*slot))
            .map(|(_, count)| *count as f32 / seconds)
            .collect()
    };
    let active_live = director.timeline.source == Source::Demo
        || director.signal_ok()
            && benchmark
                .first_tick
                .zip(director.timeline.last_tick)
                .is_some_and(|(first, last)| last > first + 32);
    let passed = sample.len() >= 10
        && preview_hz.iter().all(|hz| *hz >= 0.5)
        && director.timeline.roster_valid
        && ziplines.iter().count() > 0
        && active_live
        && map.ready_for_capture(&director)
        && rigs_ready == SLOT_COUNT
        && !awaiting_capture;
    if let Some(cpu) = &benchmark.cpu_profile {
        cpu.0.sampling.store(false, Ordering::Relaxed);
    }
    let report = serde_json::json!({"fps": fps, "p50FrameMs": p50, "p95FrameMs": p95, "p99FrameMs": p99,
        "samples": sample.len(), "passed": passed,
        "players": players, "firstTick": benchmark.first_tick, "latestTick": director.timeline.last_tick, "matchId": director.active_match,
        "animatedRigs": rigs_ready, "ziplineRoutes": ziplines.iter().count(),
        "animatedPoseFrames": benchmark.animated_pose_frames,
        "mapReady": map.ready_for_capture(&director), "assetsReadySeconds": benchmark.ready_at,
        "steadyRenderSeconds": benchmark.sample_start, "previewHz": preview_hz,
        "previewDistance": director.preview_distance,
        "gridViews": experiment.views, "gridFarCull": experiment.cull_distant_map, "gridIndirect": experiment.indirect,
        "gridRigidProps": experiment.rigid_props, "gridBatchedTracers": experiment.batched_tracers,
        "gridNoMap": experiment.no_map, "gridNoObjectives": experiment.no_objectives,
        "gridNoActors": experiment.no_actors, "gridNoEffects": experiment.no_effects,
        "renderProfile": benchmark.render_profile.as_ref().map(|p| p.report(benchmark.cpu_profile.as_ref())),
        "previewAtlas": director.preview_atlas,
        "selectedZiplineFrames": benchmark.selected_zipline_frames, "screenshotTick": benchmark.captured_tick,
        "view": if director.focus { "Single view" } else { director.view_rate.label() },
        "status": director.status, "startup": warmup.report()});
    if let Err(error) = std::fs::write(&benchmark.path, format!("{report:#}\n")) {
        error!("{error}");
        exit.write(AppExit::error());
    } else {
        exit.write(if passed {
            AppExit::Success
        } else {
            AppExit::error()
        });
    }
}
