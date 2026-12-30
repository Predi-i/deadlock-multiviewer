mod options;
pub(crate) use options::default_assets;

use crate::{
    animation,
    bridge::{self, DeadlockBridge},
    camera_clip, cameras, diagnostics,
    director::{Director, read_feed},
    dlns::radar,
    ingest, map_vpk, operator, perf,
    scene::{self, actors, effects, map, objectives},
};
use bevy::{
    app::{AppExit, TaskPoolThreadAssignmentPolicy},
    asset::AssetPlugin,
    prelude::*,
    window::{PresentMode, WindowResolution},
};

#[derive(Resource)]
pub(crate) struct BoundedDemo {
    pub(crate) cue_audit: Option<CueAudit>,
}

pub(crate) struct CueAudit {
    pub(crate) slots: u16,
    pub(crate) focus_slot: Option<usize>,
    pub(crate) end_tick: i32,
}

fn no_focus_requested(eligible: bool, flag: Option<&str>) -> bool {
    eligible && flag == Some("1")
}

fn detached_benchmark(report: bool, explicit_replay: bool, follow_watch: bool) -> bool {
    report && explicit_replay && !follow_watch
}

// Startup may fail before Options::parse returns.
pub(crate) fn skip_startup_dialog(arg: &str, flag: Option<&str>) -> bool {
    arg == "--benchmark"
        || no_focus_requested(matches!(arg, "--follow-watch" | "--replay-file"), flag)
}

fn configure_startup_window(
    window: &mut Window,
    eligible: bool,
    flag: Option<&str>,
    maximize: bool,
) {
    if no_focus_requested(eligible, flag) {
        // A separate maximize request can activate a window even after an unfocused show.
        window.focused = false;
    } else if maximize {
        window.set_maximized(true);
    }
}

pub(crate) fn run() -> anyhow::Result<AppExit> {
    let launched_at = std::time::Instant::now();
    let options::Options {
        assets,
        live,
        relay,
        follow_watch,
        report,
        screenshot,
        capture_tick,
        replay_file,
        phone,
        preview_distance,
        uncapped,
        fps_cap_override,
        cadence,
        focus_slot,
        seconds,
        profile_full_replay,
    } = options::Options::parse()?;
    let explicit_replay = replay_file.is_some() && live.is_none() && relay.is_none();
    let auto_watch = !follow_watch
        && live.is_none()
        && relay.is_none()
        && replay_file.is_none()
        && report.is_none()
        && screenshot.is_none()
        && focus_slot.is_none();
    let allow_no_focus = follow_watch || explicit_replay || report.is_some();
    let no_focus = std::env::var("DM_NO_FOCUS").ok();
    let default_replay = {
        let broadcast = assets.join("demo/broadcast.bin");
        if broadcast.is_file() {
            broadcast
        } else {
            assets.join("demo/player-poses.ndjson")
        }
    };
    // Recorded input is opt-in. The regular app opens with an empty camera grid.
    let demo_window = std::env::var_os("DM_DEMO_WINDOW");
    if profile_full_replay {
        anyhow::ensure!(report.is_some() && explicit_replay && !follow_watch
            && screenshot.is_none() && capture_tick.is_none() && demo_window.is_none() && focus_slot.is_none()
            && replay_file.as_ref().and_then(|p| p.extension()).is_some_and(|e| e.eq_ignore_ascii_case("dem")),
            "--profile-full-replay requires only a local .dem, --benchmark and the normal Grid; no live source or capture");
    }
    let replay_path = if live.is_some() || relay.is_some() || follow_watch {
        None
    } else if demo_window.is_some() {
        replay_file
    } else {
        replay_file.or_else(|| {
            (report.is_some() || screenshot.is_some() || focus_slot.is_some())
                .then_some(default_replay)
        })
    };
    let stream_dem_path = if !profile_full_replay
        && demo_window.is_none()
        && report.is_none()
        && replay_path
            .as_ref()
            .and_then(|p| p.extension())
            .is_some_and(|e| e.eq_ignore_ascii_case("dem"))
    {
        replay_path.clone()
    } else {
        None
    };
    perf::phase::checkpoint("options", launched_at);
    let mut cue_audit = None;
    let full_match = if profile_full_replay {
        Some(diagnostics::full_replay::FullReplay::open(replay_path.as_deref().expect("checked local replay"))?)
    } else {None};
    let (replay, replay_error) = if full_match.is_some() || stream_dem_path.is_some() {
        (Vec::new(), None)
    } else if let Some(window) = &demo_window {
        let Some(path) = replay_path.as_deref().filter(|_| report.is_some()) else {
            anyhow::bail!(
                "DM_DEMO_WINDOW requires --benchmark and --replay-file <file.dem> without live input"
            );
        };
        let spec = window
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("DM_DEMO_WINDOW requires START:END"))?;
        if crate::particles::render::cue_audit_model().is_some()
            || crate::particles::render::cue_audit_particles()
        {
            anyhow::ensure!(
                screenshot.is_none() && capture_tick.is_none(),
                "A bounded cue audit cannot be combined with a screenshot"
            );
            let (frames, slots) = ingest::replay_cue_audit_window(path, spec, focus_slot)?;
            cue_audit = Some(CueAudit {
                slots,
                focus_slot,
                end_tick: frames.last().expect("validated nonempty demo window").tick,
            });
            (frames, None)
        } else {
            (ingest::replay_demo_window(path, spec)?, None)
        }
    } else {
        replay_path.map_or_else(
            || (Vec::new(), None),
            |path| match ingest::replay_frames(&path) {
                Ok(frames) => (frames, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            },
        )
    };
    if let Some(tick) = capture_tick {
        anyhow::ensure!(
            report.is_some()
                && screenshot.is_some()
                && live.is_none()
                && relay.is_none()
                && !follow_watch,
            "Screenshot tick requires a rehearsal benchmark and screenshot"
        );
        anyhow::ensure!(
            replay
                .first()
                .zip(replay.last())
                .is_some_and(|(first, last)| (first.tick..=last.tick).contains(&tick)),
            "Screenshot tick is outside the rehearsal"
        );
    }
    perf::phase::checkpoint("replay", launched_at);
    // Validate Deadlock VPK presence immediately (<1ms), then load/build Midtown asynchronously
    // so the window opens immediately even after a Deadlock map update.
    let _ = map_vpk::midtown_vpk_paths()?;
    let pending_source = if let Some(relay) = relay {
        Some(map::PendingStartSource::Relay(relay))
    } else if let Some(match_id) = live {
        Some(map::PendingStartSource::Match(match_id))
    } else if let Some(dem) = stream_dem_path {
        Some(map::PendingStartSource::DemoStream(dem))
    } else {
        None
    };
    let map_loader = map::AsyncMapLoader::spawn_background(assets.clone(), pending_source);
    let camera_clip = camera_clip::CameraClip::default();
    let hero_stances = animation::HeroStances::load(&assets);
    let mut director = Director::new(assets.clone(), replay, replay_error);
    director.capture_tick = capture_tick;
    director.focus = focus_slot.is_some();
    director.preview_distance = preview_distance;
    director.selected = focus_slot.unwrap_or(0);

    let initial_fps_cap = if let Some(explicit) = fps_cap_override {
        explicit
    } else if uncapped || report.is_some() {
        None
    } else {
        Some(perf::DEFAULT_FPS_CAP)
    };
    let mut window = Window {
        title: crate::APP_NAME.into(),
        // Use Mailbox (`Present(0, 0)` on DX12 without `ALLOW_TEARING`) by default:
        // - never contends with Deadlock for Independent Flip / tearing (avoids QueuePresentAndWait stalls),
        // - never quantizes missed 60 Hz VBlanks down to 30/20 FPS while Deadlock loads the GPU in teamfights,
        // - lets `perf::pace_frame` pace smoothly at 60 FPS with tear-free DWM composition.
        present_mode: if uncapped || fps_cap_override == Some(None) {
            PresentMode::AutoNoVsync
        } else {
            PresentMode::Mailbox
        },
        // 3 frames of swapchain latency (= 4 DXGI buffers) prevents the waitable object
        // from stalling CPU submission while Deadlock holds foreground GPU priority.
        desired_maximum_frame_latency: std::num::NonZero::new(3),
        resolution: WindowResolution::new(1440, 900),
        resize_constraints: bevy::window::WindowResizeConstraints {
            min_width: 850.,
            min_height: 550.,
            ..default()
        },
        ..default()
    };
    configure_startup_window(
        &mut window,
        allow_no_focus,
        no_focus.as_deref(),
        report.is_none() && screenshot.is_none() && focus_slot.is_none(),
    );

    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let compute_threads = (cores / 4).clamp(2, 4);

    let mut app = App::new();
    if let Some(full)=full_match { full.register(&mut app); }
    app.init_resource::<radar::RadarState>();
    app.init_resource::<crate::hero_icons::HeroIcons>();
    if demo_window.is_some() {
        app.insert_resource(BoundedDemo { cue_audit });
    }
    app.add_plugins(
        DefaultPlugins
            .set(bevy::render::RenderPlugin {
                render_creation: bevy::render::settings::RenderCreation::Automatic(
                    bevy::render::settings::WgpuSettings {
                        // Disable `VALIDATION_INDIRECT_CALL` in release: all indirect buffers are
                        // generated internally by our bounded Hi-Z compute shader, saving 2 GPU
                        // validation compute passes + CPU draw validation loops every frame.
                        instance_flags: if cfg!(debug_assertions) {
                            bevy::render::settings::InstanceFlags::debugging().with_env()
                        } else {
                            bevy::render::settings::InstanceFlags::empty().with_env()
                        },
                        // Prefer minimal VRAM heap retention so Deadlock keeps maximum VRAM on 8 GB GPUs.
                        memory_hints: bevy::render::settings::MemoryHints::MemoryUsage,
                        ..default()
                    },
                ),
                ..default()
            })
            .set(TaskPoolPlugin {
                task_pool_options: TaskPoolOptions {
                    min_total_threads: 2,
                    max_total_threads: compute_threads + 2,
                    io: TaskPoolThreadAssignmentPolicy {
                        min_threads: 1,
                        max_threads: 1,
                        percent: 0.15,
                        on_thread_spawn: None,
                        on_thread_destroy: None,
                    },
                    async_compute: TaskPoolThreadAssignmentPolicy {
                        min_threads: 1,
                        max_threads: 1,
                        percent: 0.15,
                        on_thread_spawn: None,
                        on_thread_destroy: None,
                    },
                    compute: TaskPoolThreadAssignmentPolicy {
                        min_threads: 2,
                        max_threads: compute_threads,
                        percent: 0.70,
                        on_thread_spawn: None,
                        on_thread_destroy: None,
                    },
                },
            })
            .set(AssetPlugin {
                file_path: assets.to_string_lossy().into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(window),
                ..default()
            }),
    )
    .add_plugins((
        crate::preview_clusters::PreviewClustersPlugin,
        crate::grid_material::GridMaterialPlugin,
        crate::grid_atlas::GridAtlasPlugin,
    ))
    // FramePacer (`perf::pace_frame`) owns pacing with a high-res waitable timer and
    // 10 FPS empty-idle throttling. Keeping winit in Continuous mode prevents Bevy's
    // default unfocused ReactiveLowPower(16.67ms) timer from double-sleeping and halving
    // Multiviewer FPS whenever Deadlock has foreground focus.
    .insert_resource(bevy::winit::WinitSettings::continuous())
    .insert_resource(ClearColor(operator::BACKGROUND))
    .insert_resource(camera_clip)
    .insert_resource(map_loader)
    .insert_resource(hero_stances)
    .insert_resource(director)
    // No bridge port, commands or client state for an offline benchmark.
    // Keep the normal viewer and watched/live benchmarks unchanged.
    .insert_resource(if detached_benchmark(report.is_some(), explicit_replay, follow_watch) {
        DeadlockBridge::detached()
    } else {
        DeadlockBridge::start()
    })
    .add_systems(
        Update,
        (
            read_feed,
            bridge::poll_bridge,
            radar::update_radar,
            actors::update_actors,
            cameras::update_cameras,
            effects::update_effects,
            effects::update_batches,
            objectives::update_objectives,
        )
            .chain(),
    );
    perf::register(&mut app, initial_fps_cap, cadence);
    if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
        render_app.insert_resource(bevy::render::mesh::allocator::MeshAllocatorSettings {
            min_slab_size: 256 * 1024,
            max_slab_size: 128 * 1024 * 1024,
            large_threshold: 8 * 1024 * 1024,
            growth_factor: 1.15,
        });
    }
    scene::register(&mut app);
    scene::warmup::register(&mut app, launched_at, report.is_some());
    animation::register(&mut app);
    operator::register(&mut app, phone, report.is_none() && screenshot.is_none());
    if follow_watch {
        operator::register_watch(&mut app, ingest::watch_log::path()?);
    } else if auto_watch && let Ok(path) = ingest::watch_log::path() {
        operator::register_watch(&mut app, path);
    }
    diagnostics::register(&mut app, report, screenshot, capture_tick, seconds);
    perf::phase::checkpoint("plugins", launched_at);
    Ok(app.run())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_offline_replay_benchmarks_skip_the_bridge() {
        for report in [false, true] {
            for replay in [false, true] {
                for watch in [false, true] {
                    assert_eq!(
                        detached_benchmark(report, replay, watch),
                        (report, replay, watch) == (true, true, false)
                    );
                }
            }
        }
    }

    #[test]
    fn only_opted_in_test_windows_skip_focus_and_maximization() {
        let startup = |eligible, flag: Option<&str>, maximize| {
            let mut window = Window::default();
            configure_startup_window(&mut window, eligible, flag, maximize);
            assert!(window.visible);
            (window.focused, window.internal.take_maximize_request())
        };

        // Watch and replay normally maximize; a benchmark never does.
        assert_eq!(startup(true, None, true), (true, Some(true)));
        assert_eq!(startup(true, Some("0"), true), (true, Some(true)));
        assert_eq!(startup(true, Some("1"), true), (false, None));
        assert_eq!(startup(true, None, false), (true, None));
        assert_eq!(startup(true, Some("1"), false), (false, None));
        assert_eq!(startup(false, Some("1"), true), (true, Some(true)));
        assert_eq!(startup(false, Some("1"), false), (true, None));
    }

    #[test]
    fn startup_errors_stay_nonmodal_only_for_benchmarks_or_opted_in_sources() {
        assert!(skip_startup_dialog("--benchmark", None));
        for arg in ["--follow-watch", "--replay-file"] {
            assert!(skip_startup_dialog(arg, Some("1")));
            assert!(!skip_startup_dialog(arg, None));
            assert!(!skip_startup_dialog(arg, Some("true")));
        }
        for arg in [
            "--focus",
            "--assets",
            "--screenshot",
            "--match",
            "--broadcast-url",
        ] {
            assert!(!skip_startup_dialog(arg, Some("1")));
        }
    }
}
