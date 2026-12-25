pub(crate) mod full_replay;
mod render_clock;
mod dash_audit;
mod focus_cue;
pub(crate) mod model_cue;
pub(crate) mod particle_cue;
mod live;

pub(crate) use live::run_live_command;

use crate::{
    SLOT_COUNT, animation,
    app::BoundedDemo,
    cameras::Preview,
    director::{Director, Source},
    grid_atlas::AtlasBenchmarkCounters,
    scene::{
        actors::Actor,
        map::MidtownReady,
        warmup::{self, SceneWarmup},
    },
    ziplines,
};
use bevy::{app::AppExit, prelude::*, render::RenderApp};
use std::path::PathBuf;

pub(crate) fn register(
    app: &mut App,
    report: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    capture_tick: Option<i32>,
    seconds: f32,
) {
    dash_audit::register(app);
    focus_cue::register(app);
    if let Some(path) = report {
        let counters = AtlasBenchmarkCounters::default();
        app.insert_resource(counters.clone());
        app.sub_app_mut(RenderApp).insert_resource(counters);
        let render_clock=crate::perf::dm_profile_enabled().then(||render_clock::install(app));
        app.insert_resource(Benchmark {
            render_clock,
            seconds,
            path,
            elapsed: 0.,
            frames: Vec::new(),
            first_tick: None,
            audit_last_sampled_tick: None,
            screenshot,
            capture_tick,
            captured_tick: None,
            snapshot_taken: false,
            capture_complete: false,
            ready_at: None,
            sample_start: None,
            thirds: Default::default(),
            third_coverage: Default::default(),
            steady_seconds: 0.,
            rendered_slots: [0; SLOT_COUNT],
            last_atlas_counts: [0; SLOT_COUNT],
            focused_frames: 0,
            selected_zipline_frames: 0,
            previous_pose: [[None; 4]; SLOT_COUNT],
            animated_pose_frames: [0; SLOT_COUNT],
            profile: crate::perf::dm_profile_enabled().then(RigCoverage::default),
        })
        .add_systems(Update, benchmark.after(warmup::progress));
    } else if let Some(path) = screenshot {
        app.insert_resource(ReadyCapture {
            path,
            ready_seconds: 0.,
            cue_seconds: 0.,
            saved: false,
            done: false,
            wait_for_cue: std::env::var_os("DM_CAPTURE_ON_CUE").is_some(),
        })
        .add_systems(Update, capture_when_ready);
    }
}

#[derive(Resource)]
struct Benchmark {
    render_clock: Option<render_clock::Shared>,
    seconds: f32,
    path: PathBuf,
    elapsed: f32,
    frames: Vec<f32>,
    first_tick: Option<i32>,
    audit_last_sampled_tick: Option<i32>,
    screenshot: Option<PathBuf>,
    capture_tick: Option<i32>,
    captured_tick: Option<i32>,
    snapshot_taken: bool,
    capture_complete: bool,
    ready_at: Option<f32>,
    sample_start: Option<f32>,
    thirds: [Vec<f32>;3],
    third_coverage: [ThirdCoverage;3],
    steady_seconds: f32,
    rendered_slots: [u32; SLOT_COUNT],
    last_atlas_counts: [u32; SLOT_COUNT],
    focused_frames: u32,
    selected_zipline_frames: u32,
    previous_pose: [[Option<(Entity, Quat)>; 4]; SLOT_COUNT],
    animated_pose_frames: [u32; SLOT_COUNT],
    profile: Option<RigCoverage>,
}

#[derive(Default)]
struct ThirdCoverage {
    first_tick: Option<i32>,
    last_tick: Option<i32>,
    map_ready_frames: usize,
    roster_frames: usize,
    all_rig_frames: usize,
    encoded_slots: [u64;SLOT_COUNT],
}

#[derive(Default)]
struct RigCoverage {
    alive: [u32; SLOT_COUNT],
    sampled_joints: [u32; SLOT_COUNT],
}

#[derive(Resource)]
struct ReadyCapture {
    path: PathBuf,
    ready_seconds: f32,
    cue_seconds: f32,
    saved: bool,
    done: bool,
    wait_for_cue: bool,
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

#[allow(clippy::too_many_arguments)]
fn capture_when_ready(
    mut commands: Commands,
    time: Res<Time<Real>>,
    assets: Res<AssetServer>,
    mut director: ResMut<Director>,
    radar: Res<crate::dlns::radar::RadarState>,
    map: Res<MidtownReady>,
    warmup: Res<SceneWarmup>,
    rigs: Query<&animation::Motion>,
    actors: Query<&Actor>,
    mut capture: ResMut<ReadyCapture>,
    mut exit: MessageWriter<AppExit>,
) {
    if capture.done {
        exit.write(AppExit::Success);
        return;
    }
    if capture.saved
        || !map.ready_for_capture(&director)
        || !warmup.capture_ready(&director)
        || warmup::ready_rig_mask(&director, &assets, &actors, &rigs) != warmup::ALL_RIGS
    {
        return;
    }
    capture.ready_seconds = steady_elapsed(capture.ready_seconds, time.delta_secs());
    let trigger = if capture.wait_for_cue {
        let on_cue = radar
            .primary
            .is_some_and(|c| matches!(c.phase, crate::dlns::radar::CuePhase::Prime | crate::dlns::radar::CuePhase::Active));
        if on_cue {
            director.demo_speed = 1.0;
            capture.cue_seconds += time.delta_secs();
            capture.cue_seconds >= 0.45
        } else {
            if director.demo_stream.is_some() {
                director.demo_speed = 4.0;
            }
            capture.cue_seconds = 0.;
            capture.ready_seconds >= 90.
        }
    } else {
        capture.ready_seconds >= 4.
    };
    if trigger {
        let shot = capture_window(&mut commands, capture.path.clone());
        commands.entity(shot).observe(
            |_ev: On<bevy::render::view::screenshot::ScreenshotCaptured>,
             mut cap: ResMut<ReadyCapture>| {
                cap.done = true;
            },
        );
        capture.saved = true;
    }
}

fn steady_elapsed(previous: f32, delta: f32) -> f32 {
    if delta < 0.25 { previous + delta } else { 0. }
}

#[allow(clippy::too_many_arguments)]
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
    cameras: Query<(&Preview, &Camera)>,
    atlas_counts: Res<AtlasBenchmarkCounters>,
    bounded_demo: Option<Res<BoundedDemo>>,
    full: Option<Res<full_replay::FullReplay>>,
) {
    // The main world samples the render world's cumulative encode counts. Snapshot during
    // warm-up too, so no warm-up updates can inflate the measured preview rate.
    let encoded = atlas_counts.snapshot();
    let previous = std::mem::replace(&mut benchmark.last_atlas_counts, encoded);
    benchmark.elapsed += time.delta_secs();
    let audit = bounded_demo
        .as_deref()
        .and_then(|demo| demo.cue_audit.as_ref());
    let required = audit.map_or(warmup::ALL_RIGS, |a| a.slots);
    let ready_mask = warmup::ready_rig_mask(&director, &assets, &actors, &rigs) & required;
    let ready = director.timeline.last_tick.is_some()
        && map.ready_for_capture(&director)
        && warmup.capture_ready(&director)
        && ready_mask == required;
    let audit_frame = audit.is_some_and(|a| {
        ready
            && director.timeline.source == Source::Demo
            && director.focus.then_some(director.selected) == a.focus_slot
    });
    if ready && (audit.is_none() || audit_frame) {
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
        if audit_frame {
            // Sample from the first ready tick, not after a steady-state delay:
            // the cue may already be over by then. Demo playback loops.
            benchmark.sample_start.get_or_insert(elapsed);
            benchmark.audit_last_sampled_tick = benchmark
                .audit_last_sampled_tick
                .max(director.timeline.last_tick);
        } else if benchmark.sample_start.is_none() {
            benchmark.steady_seconds = steady_elapsed(benchmark.steady_seconds, time.delta_secs());
            if benchmark.steady_seconds >= 2.5 {
                benchmark.sample_start = Some(elapsed);
            }
        }
    }
    if let Some(start) = benchmark.sample_start
        && (audit.is_none() || audit_frame)
    {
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
        if benchmark.profile.is_some() {
            if benchmark.frames.is_empty() {
                crate::perf::phase::start();
            }
            if time.delta_secs() > 1. / 30. {
                eprintln!(
                    "[DM_FRAME_GAP] previous_ms={:.3} display_tick={:?} index={}",
                    time.delta_secs() * 1000.,
                    director.timeline.last_tick, benchmark.frames.len()
                );
            }
        }
        benchmark.frames.push(time.delta_secs() * 1000.);
        if let Some(s)=full.as_deref() && let Some(tick)=director.timeline.last_tick {
            let part=(i64::from(tick)*3/i64::from(s.expected_last.max(1))).clamp(0,2) as usize;
            benchmark.thirds[part].push(time.delta_secs()*1000.);
            let c=&mut benchmark.third_coverage[part];
            c.first_tick.get_or_insert(tick); c.last_tick=Some(tick);
            c.map_ready_frames+=usize::from(map.ready_for_capture(&director));
            c.roster_frames+=usize::from(director.timeline.roster_valid);
            c.all_rig_frames+=usize::from(ready_mask==warmup::ALL_RIGS);
            for (dst,(now,old)) in c.encoded_slots.iter_mut().zip(encoded.into_iter().zip(previous)) {
                *dst+=u64::from(now.wrapping_sub(old));
            }
        }
        for actor in &actors {
            if !actor.flags.alive || (director.focus && actor.slot != director.selected) {
                benchmark.previous_pose[actor.slot] = [None; 4];
                continue;
            }
            if let Some(profile) = &mut benchmark.profile {
                profile.alive[actor.slot] += 1;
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
            if let Some(profile) = &mut benchmark.profile {
                profile.sampled_joints[actor.slot] += pose.iter().flatten().count() as u32;
            }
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
        if director.focus {
            for (preview, camera) in &cameras {
                if preview.slot.is_none() && camera.is_active {
                    benchmark.focused_frames += 1;
                }
            }
        } else {
            for (total, (current, before)) in benchmark
                .rendered_slots
                .iter_mut()
                .zip(encoded.into_iter().zip(previous))
            {
                *total += current.wrapping_sub(before);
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
    // Audit playback advances by at most one tick per frame. A slow machine
    // may need longer than --seconds to cover the full validated window.
    let awaiting_end = audit.is_some_and(|a| benchmark.audit_last_sampled_tick != Some(a.end_tick));
    let waiting = if let Some(series)=full.as_deref() {
        // Only a sealed EOF and its final displayed snapshot finish the offline
        // run normally; the external job has a firmer wall/commit guard too.
        !series.at_end(&director) && benchmark.elapsed < series.expected_last as f32/64.+180.
    } else { benchmark.elapsed < finish || ((awaiting_capture || awaiting_end) && benchmark.elapsed < 180.) };
    if waiting
    {
        return;
    }
    benchmark.frames.sort_by(f32::total_cmp);
    let sample = &benchmark.frames;
    if let Some(profile) = &benchmark.profile {
        crate::perf::phase::finish(sample);
        eprintln!(
            "[DM_RIG_COVERAGE] alive={:?} sampled_joints={:?}",
            profile.alive, profile.sampled_joints
        );
    }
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
        grid_preview_hz(&benchmark.rendered_slots, required, seconds)
    };
    let active_live = director.timeline.source == Source::Demo
        || director.signal_ok()
            && benchmark
                .first_tick
                .zip(director.timeline.last_tick)
                .is_some_and(|(first, last)| last > first + 32);
    let previews_ready = sample.len() >= 10
        && !preview_hz.is_empty()
        && preview_hz.iter().all(|hz| *hz >= 0.5)
        && ziplines.iter().count() > 0
        && map.ready_for_capture(&director)
        && !awaiting_capture;
    let passed = audit.is_none()
        && previews_ready
        && director.timeline.roster_valid
        && active_live
        && ready_mask == warmup::ALL_RIGS;
    // Readiness is neither a 12-player performance result nor a draw receipt.
    let audit_ready = audit_frame && previews_ready && !awaiting_end;
    let mut report = serde_json::json!({
        "fps": fps,
        "p50FrameMs": p50,
        "p95FrameMs": p95,
        "p99FrameMs": p99,
        "samples": sample.len(),
        "passed": passed,
        "players": players,
        "firstTick": benchmark.first_tick,
        "latestTick": director.timeline.last_tick,
        "matchId": director.active_match,
        "animatedRigs": ready_mask.count_ones(),
        "ziplineRoutes": ziplines.iter().count(),
        "animatedPoseFrames": benchmark.animated_pose_frames,
        "mapReady": map.ready_for_capture(&director),
        "assetsReadySeconds": benchmark.ready_at,
        "steadyRenderSeconds": benchmark.sample_start,
        "previewHz": preview_hz,
        "previewDistance": director.preview_distance,
        "selectedZiplineFrames": benchmark.selected_zipline_frames,
        "screenshotTick": benchmark.captured_tick,
        "view": if director.focus { "Focus" } else { "Grid" },
        "status": director.status,
        "startup": warmup.report(),
    });
    report["p999FrameMs"] = serde_json::json!(sample.get(sample.len()*999/1000));
    report["maxFrameMs"] = serde_json::json!(sample.last());
    report["frameCountsOverMs"] = serde_json::json!({"thresholds":[33,50,100,125,250], "counts":([33.,50.,100.,125.,250.].map(|cut|sample.len()-sample.partition_point(|v|*v<=cut)))});
    if let Some(clock)=&benchmark.render_clock {report["cpuRenderClock"]=clock.report();}
    if let Some(series)=full.as_deref() {
        report["fullMatch"]=series.evidence(&director);
        report["steadyThirds"]=serde_json::Value::Array(benchmark.thirds.iter().zip(&benchmark.third_coverage).map(|(rows,c)| {
            let mut rows=rows.clone(); rows.sort_by(f32::total_cmp);
            let at=|num:usize,den:usize|rows.get(rows.len()*num/den);
            serde_json::json!({"frames":rows.len(),"p50Ms":at(50,100),"p95Ms":at(95,100),"p99Ms":at(99,100),"p999Ms":at(999,1000),"maxMs":rows.last(),
                "firstTick":c.first_tick,"lastTick":c.last_tick,"mapReadyFrames":c.map_ready_frames,"rosterValidFrames":c.roster_frames,
                "all12RigsReadyFrames":c.all_rig_frames,"encodedPerSlot":c.encoded_slots,
                "gtMs":([33.,50.,100.,125.,250.].map(|cut|rows.iter().filter(|v| **v>cut).count()))})
        }).collect());
        report["passed"]=(passed && series.complete(&director)).into();
    }
    if let Some(audit) = audit {
        report["auditReady"] = audit_ready.into();
        report["auditSlotMask"] = audit.slots.into();
        report["auditLastSampledTick"] = benchmark.audit_last_sampled_tick.into();
    }
    if let Err(error) = std::fs::write(&benchmark.path, format!("{report:#}\n")) {
        error!("{error}");
        exit.write(AppExit::error());
    } else {
        exit.write(if report["passed"].as_bool().unwrap_or(false) || audit_ready {
            AppExit::Success
        } else {
            AppExit::error()
        });
    }
}

fn grid_preview_hz(counts: &[u32; SLOT_COUNT], slots: u16, seconds: f32) -> Vec<f32> {
    counts
        .iter()
        .enumerate()
        .filter(|&(index, _)| slots & (1u16 << index) != 0)
        .map(|(_, count)| *count as f32 / seconds)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_preview_rates_include_each_required_slot_even_when_silent() {
        let mut counts = [0; SLOT_COUNT];
        counts[0] = 90;
        counts[1] = 40;
        counts[11] = 60;
        assert_eq!(grid_preview_hz(&counts, 0x806, 2.), [20., 0., 30.]);
        assert_eq!(
            grid_preview_hz(&counts, warmup::ALL_RIGS, 2.).len(),
            SLOT_COUNT
        );
    }
}
