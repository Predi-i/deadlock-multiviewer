use super::*;

fn assert_shot_frustum_clearance(
    get: impl Fn(&crate::camera_clip::CameraClip) -> Transform,
    expected: Vec3,
    target: Vec3,
    tilt: f32,
) {
    use crate::camera_clip::CameraClip;

    let clear = get(&CameraClip::default());
    assert!(clear.translation.abs_diff_eq(expected, 1e-5));
    let right = clear.rotation * Vec3::X;
    let up = clear.rotation * Vec3::Y;
    let direction = clear.rotation * Vec3::NEG_Z;
    let normal = (right * 0.85 + up * 0.53 + direction * tilt).normalize();
    // The old camera sphere (0.10m) clears this wall at the desired centre;
    // a corner of the actual near rectangle passes through it in both views.
    let origin = clear.translation - normal * 0.112;
    let a = normal.cross(Vec3::Y).normalize() * 8.;
    let b = normal.cross(a).normalize() * 8.;
    let wall = CameraClip::from_triangles(vec![
        [origin - a - b, origin + a - b, origin + a + b],
        [origin - a - b, origin + a + b, origin - a + b],
    ]);
    // The former 0.10m sweep really keeps the unclipped centre here.
    assert!(
        wall.camera_position(target, clear.translation)
            .abs_diff_eq(clear.translation, 1e-5)
    );
    let constrained = get(&wall);
    assert!(constrained.translation.distance(target) > shoulder::NEAR);
    assert!(constrained.translation.distance(clear.translation) > 0.01);

    let min_clearance = |pose: Transform, fov: f32, aspect: f32| {
        let half_h = shoulder::NEAR * (fov.to_radians() * 0.5).tan();
        let mut min = f32::INFINITY;
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                let v = Vec3::new(x * half_h * aspect, y * half_h, -shoulder::NEAR);
                let corner = pose.translation + pose.rotation * v;
                min = min.min((corner - origin).dot(normal));
            }
        }
        min
    };
    for (fov, aspect) in [(67., 1.6), (63., 1280. / 720.)] {
        assert!(min_clearance(clear, fov, aspect) < -0.003);
        assert!(min_clearance(constrained, fov, aspect) > 0.02);
    }
}

#[test]
fn death_shot_near_plane_clears_an_oblique_wall_in_both_modes() {
    let target = Vec3::Y * 0.27;
    assert_shot_frustum_clearance(
        |clip| death_camera(Vec3::ZERO, 0., clip).expect("framed corpse"),
        target + Vec3::new(-2.25, 1.35, 0.9),
        target,
        0.036,
    );
}

#[test]
fn respawn_shot_near_plane_clears_an_oblique_wall_in_both_modes() {
    let target = world([-1280., -10016., 1230.73]) + Vec3::Y * 0.32;
    assert_shot_frustum_clearance(
        |clip| respawn_camera(2, clip),
        target + Vec3::new(0., 2.35, 3.8),
        target,
        0.08,
    );
}
use crate::{
    ingest::replay_frames,
    match_state::{Frame, Player},
};
use std::{path::Path, time::Duration};

mod death_overlap;
mod watch_motion;

fn camera_app(assets: &Path) -> App {
    let clip = crate::camera_clip::CameraClip::from_triangles(
        crate::map_vpk::load_or_build_collision(assets).unwrap(),
    );
    camera_harness(assets, clip)
}

fn camera_setup(assets: &Path, clip: crate::camera_clip::CameraClip) -> App {
    let director = Director::new(assets.to_owned(), Vec::new(), None);
    let mut time = Time::<Real>::default();
    time.advance_by(Duration::from_secs_f64(1. / crate::TICKS_PER_SECOND));
    let mut app = App::new();
    app.insert_resource(director)
        .insert_resource(time)
        .insert_resource(MidtownReady::ready_for_camera_test())
        .insert_resource(clip)
        .init_resource::<crate::ziplines::Tracks>()
        .init_resource::<CameraRigs>()
        .add_systems(Update, update_cameras);
    app
}

fn camera_harness(assets: &Path, clip: crate::camera_clip::CameraClip) -> App {
    let mut app = camera_setup(assets, clip);
    for slot in (0..SLOT_COUNT).map(Some).chain([None]) {
        app.world_mut().spawn((
            Preview { slot },
            AtlasSlotActive(false),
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

fn mounted_camera_vpk() -> bool {
    if crate::vpk::pak01_path().is_none() {
        assert!(
            std::env::var_os("DEADLOCK_VPK").is_none()
                && std::env::var_os("DEADLOCK_DIR").is_none(),
            "a Deadlock install was requested but pak01_dir.vpk is missing"
        );
        eprintln!("SKIP mounted hero camera fixture: no Deadlock install");
        return false;
    }
    assert!(crate::vpk::shared_pak01().is_some(), "unreadable pak01");
    true
}

fn open_field(focus: bool) -> App {
    let mut app = camera_harness(Path::new("__camera_fixture__"), Default::default());
    app.insert_resource(GridAtlasTarget {
        image: Handle::default(),
        tile_size: UVec2::new(384, 240),
    });
    let mut director = app.world_mut().resource_mut::<Director>();
    director.focus = focus;
    director.timeline.shown[0] = Some(Player {
        slot: 1,
        controller_index: 5,
        pawn_index: 17,
        hero: 27,
        team: 2,
        lane: 0,
        name: "camera fixture".into(),
        position: [300., -200., 100.],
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
        pose_recipe: None,
        soul_bag: None,
    });
    app
}

fn sample_camera(app: &mut App, change: impl FnOnce(&mut Player)) -> Transform {
    let mut director = app.world_mut().resource_mut::<Director>();
    let focus = director.focus;
    change(director.timeline.shown[0].as_mut().unwrap());
    app.update();
    let world = app.world_mut();
    let mut cameras =
        world.query::<(&Preview, &Camera, &Transform, &RenderLayers, &AtlasSlotActive)>();
    let (_, camera, transform, layers, slot) = cameras
        .iter(world)
        .find(|(preview, ..)| preview.slot == (!focus).then_some(0))
        .unwrap();
    assert_eq!((camera.is_active, slot.0), (focus, !focus));
    assert!(layers.intersects(&RenderLayers::layer(1)));
    *transform
}

#[test]
fn recycled_pawn_serial_clears_camera_history_in_grid_and_focus() {
    fn sample(
        focus: bool,
        old: (Option<u32>, Option<u32>),
        next: (Option<u32>, Option<u32>),
        warm: bool,
    ) -> Transform {
        let mut app = open_field(focus);
        if warm {
            sample_camera(&mut app, |p| {
                p.hero = u32::MAX; // No catalog or VPK-backed profile.
                (p.pawn_handle, p.pawn_serial) = old;
            });
        }
        sample_camera(&mut app, |p| {
            p.hero = u32::MAX;
            (p.pawn_handle, p.pawn_serial) = next;
            p.yaw = 75.;
            p.pitch = 23.;
        })
    }

    for focus in [false, true] {
        let recycled = (Some(17 | (24 << 14)), Some(24));
        let current = (Some(17 | (23 << 14)), Some(23));
        let alias = (recycled.0, Some(24 + (1 << 10)));
        let legacy_identity = (None, None);
        let fresh = sample(focus, legacy_identity, recycled, false);
        let same = sample(focus, recycled, recycled, true);
        assert!(same.translation.distance(fresh.translation) > 0.1);
        assert!(same.rotation.dot(fresh.rotation).abs() < 0.99);
        for old in [legacy_identity, current, alias] {
            let replaced = sample(focus, old, recycled, true);
            assert!(replaced.translation.abs_diff_eq(fresh.translation, 1e-5));
            assert!(replaced.rotation.dot(fresh.rotation).abs() > 0.99999);
        }
        let legacy = sample(focus, legacy_identity, legacy_identity, true);
        assert!(legacy.translation.abs_diff_eq(same.translation, 1e-5));
        assert!(legacy.rotation.dot(same.rotation).abs() > 0.99999);
    }
}

#[test]
fn same_clock_replacement_source_cuts_camera_without_changing_normal_turns() {
    fn sample(focus: bool, warm: bool, replace: bool) -> Transform {
        let mut app = open_field(focus);
        let tag = |p: &mut Player| {
            p.hero = u32::MAX; // Hold operator fallback and avoid profile variance.
            p.pawn_handle = Some(17 | (24 << 14));
            p.pawn_serial = Some(24);
        };
        {
            let mut d=app.world_mut().resource_mut::<Director>();
            d.timeline.clock=6400.;
            d.timeline.last_tick=Some(6400);
        }
        if warm {
            sample_camera(&mut app, tag);
        }
        if replace {
            let mut d=app.world_mut().resource_mut::<Director>();
            let shown=d.timeline.shown[0].clone();
            let mut timeline=crate::match_state::Timeline::new(Vec::new());
            timeline.shown[0]=shown;
            timeline.clock=d.timeline.clock;
            timeline.last_tick=d.timeline.last_tick;
            d.timeline=timeline;
        }
        sample_camera(&mut app, |p|{
            tag(p);
            p.yaw=75.;
            p.pitch=23.;
        })
    }

    for focus in [false,true] {
        let fresh=sample(focus,false,false);
        let held=sample(focus,true,false);
        let cut=sample(focus,true,true);
        assert!(held.translation.distance(fresh.translation)>0.1);
        assert!(held.rotation.dot(fresh.rotation).abs()<0.99);
        assert!(cut.translation.abs_diff_eq(fresh.translation,1e-5));
        assert!(cut.rotation.dot(fresh.rotation).abs()>0.99999);
    }
}

fn assert_view(t: Transform, offset: Vec3, forward: Vec3) {
    // Source [300, -200, 100] maps to [3, 1, 2]. Independent of spatial::world.
    let actual = t.translation - Vec3::new(3., 1., 2.);
    assert!(actual.abs_diff_eq(offset, 1e-5), "{actual:?} != {offset:?}");
    assert!((t.rotation * Vec3::NEG_Z).abs_diff_eq(forward, 1e-5));
}

#[test]
fn mounted_6912_hero_camera_geometry_grid_and_focus() {
    if !mounted_camera_vpk() {
        return;
    }
    for focus in [false, true] {
        let mut app = open_field(focus);
        // Same slot and pawn handle: replacing a hero must invalidate its camera.
        for (hero, offset) in [
            (27, [-1.07, 0.90, 0.38]),
            (88, [-1.11, 1.07, 0.35]),
            (77, [-1.03, 0.89, 0.38]),
            (65, [-1.00, 0.83, 0.35]),
            (18, [-1.11, 0.93, 0.32]),
            (85, [-0.9476, 0.7912, 0.3128]),
        ] {
            let t = sample_camera(&mut app, |p| p.hero = hero);
            assert_view(t, Vec3::from_array(offset), Vec3::X);
        }
        // New pawn, same hero: no residual angle smoothing or stale ray.
        let t = sample_camera(&mut app, |p| {
            p.pawn_index += 1;
            p.yaw = 90.;
            p.pitch = 30.;
        });
        let cos = 3.0_f32.sqrt() * 0.5;
        assert_view(
            t,
            Vec3::new(0.3128, 0.7912 + 0.4738, 0.9476 * cos),
            Vec3::new(0., -0.5, -cos),
        );
    }
    eprintln!("mounted hero camera: 6 identities, 2 modes, full-pitch ray");
}

#[test]
fn mounted_6912_hero_camera_state_grid_and_focus() {
    if !mounted_camera_vpk() {
        return;
    }

    // Hold the same snapshot: the rig must keep settling on display time,
    // without snapping on the first frame or overshooting on any axis.
    fn settle(
        app: &mut App,
        before: Transform,
        delta: Vec3,
        change: impl FnOnce(&mut Player),
    ) -> Transform {
        let target = before.translation + delta;
        let mut previous = before.translation;
        let mut t = sample_camera(app, change);
        for i in 0..2 * crate::TICKS_PER_SECOND as usize {
            if i > 0 {
                t = sample_camera(app, |_| {});
            }
            let p = t.translation;
            assert!(p.is_finite() && t.rotation.is_normalized());
            assert!((t.rotation * Vec3::NEG_Z).abs_diff_eq(Vec3::X, 1e-5));
            let step = p.distance(previous);
            if i == 0 && delta != Vec3::ZERO {
                assert!(step > 0. && p.distance(target) > 1e-5, "first step {step}");
            }
            assert!(step <= 5. / crate::TICKS_PER_SECOND as f32 + 1e-5, "{step}");
            let bounded = p.clamp(previous.min(target), previous.max(target));
            assert!(
                p.abs_diff_eq(bounded, 1e-5),
                "{previous:?} -> {p:?} -> {target:?}"
            );
            previous = p;
        }
        assert!(t.translation.abs_diff_eq(target, 1e-5));
        t
    }

    // Compare the same 125 ms of a combined transition, then reverse both
    // controls before it settles. Only the display timestep differs.
    fn interrupted(focus: bool, hz: usize) -> [Vec3; 2] {
        let mut app = open_field(focus);
        let standing = sample_camera(&mut app, |_| {}).translation;
        let crouched_zoom = standing + Vec3::new(0.34, -0.30, 0.);
        let mut previous = standing;
        let mut advance = |active: bool, frames: usize| {
            let target = if active { crouched_zoom } else { standing };
            for _ in 0..frames {
                app.world_mut()
                    .resource_mut::<Time<Real>>()
                    .advance_by(Duration::from_secs_f64(1. / hz as f64));
                let p = sample_camera(&mut app, |p| {
                    p.flags.ducked = active;
                    p.animation.zoomed = active;
                })
                .translation;
                assert!(p.is_finite() && p.distance(target) < previous.distance(target));
                assert!(p.distance(previous) <= 5. / hz as f32 + 1e-5);
                previous = p;
            }
            previous
        };
        let samples = [advance(true, hz / 8), advance(false, hz / 8)];
        for i in 0..hz {
            advance(i % 2 == 0, 1);
        }
        samples
    }

    for focus in [false, true] {
        let mut app = open_field(focus);
        let standing = sample_camera(&mut app, |p| {
            p.flags.in_combat = true;
            p.flags.casting = true;
            p.animation.reloading = true;
        });
        assert_view(standing, Vec3::new(-1.07, 0.90, 0.38), Vec3::X);
        let crouch = settle(&mut app, standing, -Vec3::Y * 0.30, |p| {
            p.flags.ducked = true
        });
        assert_view(crouch, Vec3::new(-1.07, 0.60, 0.38), Vec3::X);
        let zoom = settle(&mut app, crouch, Vec3::X * 0.34, |p| {
            p.animation.zoomed = true
        });
        assert_view(zoom, Vec3::new(-0.73, 0.60, 0.38), Vec3::X);
        let released = settle(&mut app, zoom, Vec3::new(-0.34, 0.30, 0.), |p| {
            p.animation.zoomed = false;
            p.flags.ducked = false;
        });
        assert_view(released, Vec3::new(-1.07, 0.90, 0.38), Vec3::X);
        for (hero, delta) in [(27, Vec3::ZERO), (81, Vec3::new(0., -0.50, 0.10))] {
            let before = sample_camera(&mut app, |p| {
                p.hero = hero;
                p.flags.ziplining = false;
            });
            let riding = settle(&mut app, before, delta, |p| p.flags.ziplining = true);
            assert!((riding.translation - before.translation).abs_diff_eq(delta, 1e-5));
            settle(&mut app, riding, -delta, |p| p.flags.ziplining = false);
        }
        let reference = interrupted(focus, 64);
        for hz in [32, 128] {
            for (p, expected) in interrupted(focus, hz).into_iter().zip(reference) {
                assert!(
                    p.abs_diff_eq(expected, 1e-5),
                    "{hz} Hz: {p:?} vs {expected:?}"
                );
            }
        }
    }
    eprintln!("mounted hero camera: crouch, primary zoom, release and zip in both modes");
}

#[test]
fn unknown_hero_retains_operator_framing_grid_and_focus() {
    assert!(profiles::for_hero(u32::MAX).is_none());
    for focus in [false, true] {
        let mut app = open_field(focus);
        let t = sample_camera(&mut app, |p| p.hero = u32::MAX);
        let ray = t.translation - Vec3::new(3., 1.72, 2.);
        let expected = if focus {
            Vec3::new(-1.45, 0.38, 0.24)
        } else {
            Vec3::new(-1.90, 0.78, 0.19)
        };
        assert!(ray.normalize().abs_diff_eq(expected.normalize(), 1e-5));
    }
}

#[test]
fn mounted_6912_hero_camera_profiles_cover_the_packaged_roster() {
    if !mounted_camera_vpk() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/heroes");
    let mut count = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("glb") {
            continue;
        }
        let hero = path.file_stem().unwrap().to_str().unwrap().parse().unwrap();
        assert!(profiles::for_hero(hero).is_some(), "missing hero {hero}");
        count += 1;
    }
    assert!(count >= 50, "incomplete 6912 roster: {count}");
    eprintln!("mounted hero camera profiles: {count}/{count} packaged IDs");
}

#[test]
fn mounted_recorded_camera_window_grid_low_and_focus() {
    use crate::{
        camera_clip::CameraClip,
        perf::{PerformanceSettings, TileCadence},
    };
    use bevy::camera::CameraProjection;
    use source2_model::vpk_extract::VpkArchive;

    // A hit strictly before the endpoint blocks the camera-to-chest segment.
    fn blocked(clip: &CameraClip, from: Vec3, to: Vec3) -> bool {
        let ray = to - from;
        let len = ray.length();
        assert!(len.is_finite() && len > 0.);
        let hit = clip.cast_ray(from, ray / len, len);
        assert!((0. ..=len).contains(&hit));
        hit < len
    }

    #[derive(Clone, Copy, Default)]
    struct Track {
        last: Option<(Vec3, Vec3, f32, f32)>,
        peaks: [(f32, i32); 7],
        samples: usize,
        scheduled: usize,
        outside: usize,
        blocked: usize,
        contacts: usize,
    }

    const ROSTER: [(u32, i32); 8] = [
        (85, 73),
        (12, 76),
        (16, 69),
        (27, 70),
        (88, 72),
        (67, 67),
        (77, 66),
        (19, 75),
    ];
    let assets = std::env::var_os("DM_CAMERA_TEST_ASSETS");
    let fixture = || {
        let (map, pak) = crate::map_vpk::midtown_vpk_paths().ok()?;
        let info = std::fs::read_to_string(pak.with_file_name("steam.inf")).ok()?;
        let demo = pak.parent()?.join("replays/115804130.dem");
        let build = info.lines().find_map(|line| line.trim().strip_prefix("ClientVersion="))?;
        let pinned = matches!(build, "6912" | "6913");
        (pinned && demo.is_file()).then(|| (map, demo, build.to_owned()))
    };
    let Some((map, demo, build)) = fixture() else {
        assert!(
            assets.is_none(),
            "DM_CAMERA_TEST_ASSETS requires 6912/6913 and 115804130.dem"
        );
        eprintln!("SKIP recorded camera window: need 115804130.dem and mounted build 6912/6913");
        return;
    };
    let (frames, slots) = crate::ingest::recorded_kelvin_cue_window(&demo, None)
        .expect("decode recorded eight-camera window");
    assert_eq!(slots, 0xff);
    assert!(frames.iter().map(|f| f.tick).eq(3740..=4232));

    // Extract the mounted collision directly, without opening or rebuilding any map cache.
    let map = VpkArchive::open(&map).unwrap();
    let tris = crate::map_vpk::physics::extract_camera_collision(&map).unwrap();
    assert_eq!(tris.len(), 2_204_191, "unexpected mounted collision: {build}");
    eprintln!(
        "camera window: build={build} ticks=3740:4232 collision_tris={}",
        tris.len()
    );
    let assets = assets
        .as_deref()
        .map(Path::new)
        .unwrap_or(Path::new("__camera_fixture__"));
    let mut app = camera_setup(assets, CameraClip::from_triangles(tris));
    let distance = app.world().resource::<Director>().preview_distance;
    {
        let mut commands = app.world_mut().commands();
        for index in 0..SLOT_COUNT {
            create_grid_slot(&mut commands, index, distance);
        }
        let _ = create_focus_camera(&mut commands, &mut Assets::default());
        if frames
            .iter()
            .flat_map(|f| &f.players)
            .any(|p| p.flags.ziplining)
        {
            let routes = crate::map_vpk::ziplines::extract_ziplines(&map).unwrap();
            assert!(!routes.is_empty());
            crate::ziplines::spawn(
                &mut commands,
                &mut Assets::default(),
                &mut Assets::default(),
                routes,
            );
        }
    }
    app.world_mut().flush();
    app.insert_resource(GridAtlasTarget {
        image: Handle::default(),
        tile_size: TileCadence::Low.max_tile_size(),
    });
    let mut cameras = app.world_mut().query::<(
        &Preview,
        &Camera,
        &Transform,
        &Projection,
        &RenderLayers,
        &AtlasSlotActive,
    )>();
    let mut misses = 0;
    let mut blocked_by_mode = [0; 2];
    for selected in std::iter::once(None).chain((0..8).map(Some)) {
        let focus = selected.is_some();
        let mode = if focus { "Focus" } else { "GridLow" };
        let expected = selected.map_or(slots, |i| 1u16 << i);
        app.insert_resource(PerformanceSettings::new(None, TileCadence::Low));
        app.insert_resource(CameraRigs::default());
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            director.focus = focus;
            director.selected = selected.unwrap_or_default();
            director.timeline = crate::match_state::Timeline::new(Vec::new());
        }
        let mut tracks = [Track::default(); 8];
        for snapshot in frames {
            frame(&mut app, snapshot);
            let tick = snapshot.tick;
            let state = app.world();
            let clip = state.resource::<CameraClip>();
            let perf = state.resource::<PerformanceSettings>();
            let mut seen = 0u16;
            for (preview, camera, t, proj, layers, atlas) in cameras.iter(state) {
                let index = match (preview.slot, selected) {
                    (Some(i), None) if i < 8 => i,
                    (None, Some(i)) => i,
                    _ => {
                        assert!(
                            !camera.is_active && !atlas.0,
                            "unexpected camera at t{tick}"
                        );
                        continue;
                    }
                };
                let slot = index + 1;
                let bit = 1u16 << index;
                assert_eq!(seen & bit, 0, "duplicate {mode} camera {slot} t{tick}");
                seen |= bit;
                let p = snapshot
                    .players
                    .iter()
                    .find(|p| usize::from(p.slot) == slot)
                    .unwrap();
                assert_eq!((p.hero, p.pawn_index), ROSTER[index]);
                assert!(p.alive() && !p.hidden);
                let rig = &state.resource::<CameraRigs>().0[if focus { SLOT_COUNT } else { index }];
                assert_eq!(
                    rig.following,
                    Some((index, p.pawn_index, p.hero, p.pawn_handle, p.pawn_serial))
                );
                assert!(rig.profile.is_some());
                assert_eq!(
                    (camera.is_active, atlas.0),
                    (focus, !focus),
                    "{mode} {slot} t{tick}"
                );
                assert!(
                    layers.intersects(&RenderLayers::layer(slot)),
                    "{mode} {slot} t{tick}"
                );
                assert!(!layers.intersects(&RenderLayers::layer(slot + SLOT_COUNT)));

                let track = &mut tracks[index];
                let pos = world(p.position);
                let chest = pos + Vec3::Y * 0.52;
                let cam = t.translation;
                assert!(t.rotation.is_normalized() && cam.is_finite());
                let Projection::Perspective(lens) = proj else {
                    panic!("expected perspective")
                };
                let project = lens.get_clip_from_view() * t.to_matrix().inverse();
                let c = project * chest.extend(1.);
                let far = if focus {
                    lens.far
                } else {
                    perf.effective_preview_distance(distance)
                };
                let in_frame = |c: Vec4| {
                    c.x.abs() <= c.w && c.y.abs() <= c.w && c.z > 0. && c.z <= c.w && c.w <= far
                };
                let inside = in_frame(c);
                let hit = blocked(clip, cam, chest);
                if tick == 3740 {
                    // Same cast, same BVH: past the real floor vs halfway to it.
                    let floor = clip.cast_ray(chest, Vec3::NEG_Y, 100.);
                    assert!(
                        blocked(clip, chest, chest - Vec3::Y * 100.),
                        "no floor {slot}"
                    );
                    assert!(!blocked(clip, chest, chest - Vec3::Y * (0.5 * floor)));
                }
                if hit {
                    let count = &mut blocked_by_mode[usize::from(focus)];
                    *count += 1;
                    // Bound the detailed triangle checks as well as allowed
                    // contacts: at most two recorded samples in each mode.
                    if *count <= 2 {
                        // Use the pivot the active rig actually swept from,
                        // including any in-flight authored offset transition.
                        let eye = rig.boom.unwrap().eye();
                        let h = (0.5 * lens.fov).tan();
                        let hull = lens.near * Vec3::new(h * lens.aspect_ratio, h, 1.).length();
                        if in_frame(project * eye.extend(1.))
                            && !blocked(clip, cam, eye)
                            && clip.shared_endpoint_contact(cam, eye, chest, lens.near, hull)
                        {
                            track.contacts += 1;
                        }
                    }
                }
                if (!inside && track.outside == 0) || hit {
                    eprintln!(
                        "camera miss {mode} slot={slot} t{tick} inside={inside} blocked={hit} cam={cam:?} chest={chest:?} clip={c:?}"
                    );
                }
                track.samples += 1;
                track.scheduled += usize::from(perf.dirty_slot_mask() & bit != 0);
                track.outside += usize::from(!inside);
                track.blocked += usize::from(hit);
                let pitch = |v: Vec3| (-v.y).clamp(-1., 1.).asin().to_degrees();
                let view = pitch(t.rotation * Vec3::NEG_Z);
                let input = pitch(aim(p.pitch, p.yaw));
                let now = (pos, cam, view, input);
                let (prev, old_cam, old_view, old_input) = track.last.replace(now).unwrap_or(now);
                let values = [
                    pos.distance(prev),
                    cam.distance(old_cam),
                    (cam - pos).distance(old_cam - prev),
                    cam.distance(pos),
                    view.abs(),
                    (view - old_view).abs(),
                    (input - old_input).abs(),
                ];
                for (peak, value) in track.peaks.iter_mut().zip(values) {
                    assert!(value.is_finite());
                    if tick == 3740 || value > peak.0 {
                        *peak = (value, tick);
                    }
                }
            }
            assert_eq!(
                seen, expected,
                "{mode} incomplete camera coverage at t{tick}"
            );
        }
        for (i, track) in tracks.iter().enumerate() {
            if expected & (1 << i) == 0 {
                continue;
            }
            assert_eq!(track.samples, 493);
            assert_eq!(track.scheduled, if focus { 493 } else { 167 });
            let [
                player,
                camera,
                relative,
                range,
                pitch,
                pitch_step,
                input_step,
            ] = track.peaks;
            eprintln!(
                "camera {mode} slot={} hero={} samples={} scheduled={} outside={} blocked={} contacts={} \
                 peak_world_t player_step={player:?} camera_step={camera:?} relative_step={relative:?} range={range:?} \
                 peak_deg_t pitch={pitch:?} pitch_step={pitch_step:?} input_pitch_step={input_step:?}",
                i + 1,
                ROSTER[i].0,
                track.samples,
                track.scheduled,
                track.outside,
                track.blocked,
                track.contacts,
            );
            misses += track.outside + track.blocked - track.contacts;
        }
    }
    assert!(
        blocked_by_mode.iter().all(|&n| n <= 2),
        "new blocked samples: {blocked_by_mode:?}"
    );
    assert_eq!(
        misses, 0,
        "chest frustum or collision failures; see per-slot counts"
    );
}

#[test]
fn hero_health_layers_omit_exactly_the_watched_player() {
    for own in 0..SLOT_COUNT {
        for hide_mesh in [false, true] {
            let layers = preview_layers(Some(own), hide_mesh);
            for slot in 0..SLOT_COUNT {
                let hp = RenderLayers::layer(slot + 1 + SLOT_COUNT);
                assert_eq!(layers.intersects(&hp), own != slot);
            }
        }
    }
}
