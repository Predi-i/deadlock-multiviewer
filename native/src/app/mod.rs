mod options;

use crate::{
    animation, camera_clip, cameras, diagnostics,
    director::{Director, ViewRate, read_feed},
    ingest, map_vpk, operator,
    scene::{self, actors, effects, map, objectives},
};
use bevy::{
    app::AppExit,
    asset::AssetPlugin,
    prelude::*,
    window::{PresentMode, WindowResolution},
};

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
        visual_audit,
        no_imported_particles,
        legacy_startup,
        preview_distance,
        preview_atlas,
        uncapped,
        focus_slot,
        view_rate,
        seconds,
        grid_experiment,
        render_profile,
    } = options::Options::parse()?;
    let preview_atlas = preview_atlas.unwrap_or(true);
    anyhow::ensure!(
        !visual_audit || replay_file.is_some(),
        "Visual audit requires a replay file"
    );
    let default_replay = {
        let broadcast = assets.join("demo/broadcast.bin");
        if broadcast.is_file() {
            broadcast
        } else {
            assets.join("demo/player-poses.ndjson")
        }
    };
    // Recorded input is opt-in. The regular app opens with an empty camera grid.
    let replay_path = if live.is_some() || relay.is_some() || follow_watch {
        None
    } else {
        replay_file.or_else(|| {
            (report.is_some() || screenshot.is_some() || focus_slot.is_some())
                .then_some(default_replay)
        })
    };
    let catalog = if no_imported_particles {
        Default::default()
    } else {
        crate::content::particle_programs::Catalog::load(&assets).unwrap_or_else(|error| {
            eprintln!("Particle package: {error:#}");
            Default::default()
        })
    };
    if let Some(path) = std::env::var_os("DEADLOCK_PARTICLE_MANIFEST")
        && let Err(error) = catalog.write_report(std::path::Path::new(&path))
    {
        eprintln!("Particle manifest: {error:#}");
    }
    let (replay, replay_error) = replay_path.map_or_else(
        || (Vec::new(), None),
        |path| match ingest::replay_with_particles(&path, catalog.plans()) {
            Ok(frames) => (frames, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        },
    );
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
    let loaded_map = map_vpk::load_or_build_map(&assets)?;
    let camera_clip = camera_clip::CameraClip::from_triangles(loaded_map.collision_tris);
    let pending_map = map::PendingMapData(Some(map::PendingMapPayload {
        clusters: loaded_map.clusters,
        vis: loaded_map.vis,
        albedo_pages: loaded_map.albedo_pages,
        lightmap: loaded_map.lightmap,
        ziplines: loaded_map.ziplines,
    }));
    let hero_stances = animation::HeroStances::load(&assets);
    let mut director = Director::new(assets.clone(), replay, replay_error);
    director.particle_catalog = catalog;
    director.capture_tick = capture_tick;
    director.view_rate = view_rate.unwrap_or(if preview_atlas {
        ViewRate::Full
    } else {
        ViewRate::Balanced
    });
    director.focus = focus_slot.is_some();
    director.visual_audit = visual_audit;
    director.preview_distance = preview_distance;
    director.preview_atlas = preview_atlas;
    director.selected = focus_slot.unwrap_or(0);
    if let Some(relay) = relay {
        director.open_relay(relay);
    } else if let Some(match_id) = live {
        director.open_match(match_id);
    }

    let mut window = Window {
        title: crate::APP_NAME.into(),
        present_mode: if uncapped || preview_atlas {
            PresentMode::AutoNoVsync
        } else {
            PresentMode::Fifo
        },
        resolution: WindowResolution::new(1440, 900),
        resize_constraints: bevy::window::WindowResizeConstraints {
            min_width: 850.,
            min_height: 550.,
            ..default()
        },
        ..default()
    };
    if report.is_none() && screenshot.is_none() && focus_slot.is_none() {
        window.set_maximized(true);
    }

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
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
    .insert_resource(ClearColor(operator::BACKGROUND))
    .insert_resource(camera_clip)
    .insert_resource(pending_map)
    .insert_resource(hero_stances)
    .insert_resource(grid_experiment)
    .insert_resource(director)
    .add_systems(
        Update,
        (
            read_feed,
            actors::update_actors,
            cameras::update_cameras,
            effects::update_effects,
            effects::update_batches,
            objectives::update_objectives,
        )
            .chain(),
    );
    scene::register(&mut app);
    scene::warmup::register(&mut app, launched_at, legacy_startup, report.is_some());
    animation::register(&mut app);
    operator::register(&mut app);
    if follow_watch {
        operator::register_watch(&mut app, ingest::watch_log::path()?);
    }
    diagnostics::register(
        &mut app,
        report,
        screenshot,
        capture_tick,
        seconds,
        render_profile,
    );
    Ok(app.run())
}
