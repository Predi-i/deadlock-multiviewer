use super::*;
use crate::{
    director::ViewRate,
    ingest::replay_frames,
    match_state::{Frame, Player},
};
use std::{path::Path, time::Duration};

#[test]
fn fixed_grid_views_select_evenly_spaced_slots() {
    for views in [1, 3, 6, 12] {
        let experiment = GridExperiment {
            views: Some(views),
            ..default()
        };
        let slots: Vec<_> = (0..SLOT_COUNT)
            .filter(|&slot| experiment.includes_slot(slot))
            .collect();
        assert_eq!(
            slots,
            (0..SLOT_COUNT)
                .step_by(SLOT_COUNT / views)
                .collect::<Vec<_>>()
        );
    }
}

fn camera_app(assets: &Path) -> App {
    let mut director = Director::new(assets.to_owned(), Vec::new(), None);
    director.view_rate = ViewRate::Full;
    let mut time = Time::<Real>::default();
    time.advance_by(Duration::from_secs_f64(1. / crate::TICKS_PER_SECOND));
    let mut app = App::new();
    app.insert_resource(director)
        .insert_resource(time)
        .insert_resource(MidtownReady::ready_for_camera_test())
        .insert_resource(crate::camera_clip::CameraClip::from_triangles(
            crate::map_vpk::load_or_build_collision(assets).unwrap(),
        ))
        .init_resource::<crate::ziplines::Tracks>()
        .init_resource::<CameraRigs>()
        .init_resource::<CameraBudget>()
        .add_systems(Update, update_cameras);
    for slot in (0..SLOT_COUNT).map(Some).chain([None]) {
        app.world_mut().spawn((
            Preview { slot },
            Camera::default(),
            Transform::default(),
            RenderLayers::default(),
        ));
    }
    app
}

fn frame(app: &mut App, frame: &Frame) {
    let mut director = app.world_mut().resource_mut::<Director>();
    director.timeline.latch(frame);
    director.timeline.clock = f64::from(frame.tick);
    app.update();
}

fn draws_body(
    camera: &Camera,
    transform: &Transform,
    layers: &RenderLayers,
    player: &Player,
    focus: bool,
) -> bool {
    let fov: f32 = if focus { 63. } else { 67. };
    let vertical = (fov.to_radians() * 0.5).tan();
    let aspect = if focus { 1280. / 720. } else { 384. / 240. };
    let chest = world(player.position) + Vec3::Y * 0.52;
    let local = transform.rotation.inverse() * (chest - transform.translation);
    let depth = -local.z;
    camera.is_active
        && layers.intersects(&RenderLayers::layer(usize::from(player.slot)))
        && depth > 0.1
        && local.x.abs() < depth * vertical * aspect + 0.20
        && local.y.abs() < depth * vertical + 0.20
}

#[test]
fn recorded_dash_keeps_live_heroes_in_their_camera_layers() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let replay = assets.join("demo/broadcast.bin");
    if !replay.is_file() || crate::map_vpk::midtown_vpk_paths().is_err() {
        return;
    }
    let frames = replay_frames(&replay).unwrap();
    let mut app = camera_app(&assets);
    let mut coverage = std::collections::BTreeMap::new();
    for selected in (0..SLOT_COUNT).map(Some).chain([None]) {
        *app.world_mut().resource_mut::<CameraRigs>() = CameraRigs::default();
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            director.focus = selected.is_some();
            director.selected = selected.unwrap_or_default();
        }
        for snapshot in &frames {
            frame(&mut app, snapshot);
            let world = app.world_mut();
            let mut cameras = world.query::<(&Preview, &Camera, &Transform, &RenderLayers)>();
            for (preview, camera, transform, layers) in cameras.iter(world) {
                let slot = match (preview.slot, selected) {
                    (Some(slot), None) | (None, Some(slot)) => slot,
                    _ => continue,
                };
                let Some(p) = snapshot
                    .players
                    .iter()
                    .find(|p| usize::from(p.slot) == slot + 1)
                else {
                    continue;
                };
                if p.alive()
                    && (p.flags.ground_dashing || p.flags.air_dashing)
                    && !p.flags.ziplining
                {
                    let counts = coverage
                        .entry((selected.is_some(), p.hero))
                        .or_insert((0usize, Vec::new()));
                    counts.0 += 1;
                    if !draws_body(camera, transform, layers, p, selected.is_some()) {
                        counts.1.push(snapshot.tick);
                    }
                }
            }
        }
    }
    for (&(focus, hero), (samples, missing)) in &coverage {
        eprintln!(
            "focus={focus}, hero={hero}, dash ticks={samples}, hidden={}, first={:?}",
            missing.len(),
            missing.first()
        );
    }
    assert!(
        coverage.contains_key(&(true, 4)),
        "the recording must exercise Geist's dash"
    );
    assert!(
        coverage.values().all(|(_, missing)| missing.is_empty()),
        "a live dashing hero was suppressed by its camera"
    );
}

#[test]
fn tight_wall_dash_keeps_every_packaged_hero_framed() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let replay = assets.join("demo/broadcast.bin");
    if !replay.is_file() || crate::map_vpk::midtown_vpk_paths().is_err() {
        return;
    }
    let snapshots: Vec<_> = replay_frames(&replay)
        .unwrap()
        .into_iter()
        .filter(|frame| (112067..=112091).contains(&frame.tick))
        .collect();
    assert!(!snapshots.is_empty());
    let slot = 5;
    let roster: Vec<u32> = std::fs::read_dir(assets.join("heroes"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension()?.to_str()? == "glb")
                .then(|| path.file_stem()?.to_str()?.parse().ok())
                .flatten()
        })
        .collect();
    assert!(!roster.is_empty());
    let mut app = camera_app(&assets);
    for hero in roster {
        for focus in [false, true] {
            *app.world_mut().resource_mut::<CameraRigs>() = CameraRigs::default();
            {
                let mut director = app.world_mut().resource_mut::<Director>();
                director.focus = focus;
                director.selected = slot;
            }
            for snapshot in &snapshots {
                let mut snapshot = snapshot.clone();
                let p = snapshot
                    .players
                    .iter_mut()
                    .find(|p| usize::from(p.slot) == slot + 1)
                    .unwrap();
                p.hero = hero;
                frame(&mut app, &snapshot);
                let p = snapshot
                    .players
                    .iter()
                    .find(|p| usize::from(p.slot) == slot + 1)
                    .unwrap();
                if p.alive()
                    && (p.flags.ground_dashing || p.flags.air_dashing)
                    && !p.flags.ziplining
                {
                    let world = app.world_mut();
                    let mut cameras =
                        world.query::<(&Preview, &Camera, &Transform, &RenderLayers)>();
                    let (_, camera, transform, layers) = cameras
                        .iter(world)
                        .find(|(preview, _, _, _)| preview.slot == (!focus).then_some(slot))
                        .unwrap();
                    assert!(
                        draws_body(camera, transform, layers, p, focus),
                        "hero {hero}, focus {focus}, tick {}",
                        snapshot.tick
                    );
                }
            }
        }
    }
}
