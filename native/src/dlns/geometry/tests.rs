use super::*;
use std::{fs::File, io::BufReader, time::Instant};

const STRICT: Criterion = Criterion {
    half_fov: 53. / 2.,
    points: 4,
    reach: 20.,
};

fn wall(x: f32, top: f32) -> CameraClip {
    CameraClip::from_triangles(vec![[
        Vec3::new(x, top, -20.),
        Vec3::new(x, top, 20.),
        Vec3::new(x, top - 20., 0.),
    ]])
}

#[test]
fn segment_has_relative_tolerance_and_includes_origin() {
    let origin = Vec3::ZERO;
    let clip = wall(1., 1.);
    for (length, expected) in [(0.5, true), (1., true), (1.000005, true), (1.00002, false)] {
        assert_eq!(clear_segment(&clip, origin, Vec3::X * length), expected);
    }
    assert!(clear_segment(&wall(20., 1.), origin, Vec3::X * 20.0001));
    assert!(!clear_segment(&clip, Vec3::X, Vec3::X));
}

#[test]
fn five_points_distinguish_partial_and_total_cover() {
    let cam = Camera::new(Vec3::ZERO, Vec3::X).unwrap();
    let centre = Vec3::X * 4.;
    // Halfway to the target, ray heights are -0.16, 0, 0.009, 0.009 and 0.105.
    assert!(cam.visible(&wall(2., -0.01), centre, STRICT));
    assert!(cam.visible(&wall(2., 0.005), centre, STANDARD));
    assert!(!cam.visible(&wall(2., 0.005), centre, STRICT));
    assert!(!cam.visible(&wall(2., 0.015), centre, STANDARD));
    assert!(!cam.visible(&wall(2., 1.), centre, STANDARD));
}

#[test]
fn frustum_is_rectangular_with_a_hard_depth_and_centre_range() {
    let clip = wall(-1., 1.);
    let cam = Camera::new(Vec3::ZERO, Vec3::X).unwrap();
    assert!(cam.visible(&clip, Vec3::X * 25., STANDARD));
    assert!(!cam.visible(&clip, Vec3::X * 25.001, STANDARD));
    assert!(cam.visible(&clip, Vec3::X * 20., STRICT));
    assert!(!cam.visible(&clip, Vec3::X * 20.001, STRICT));
    assert!(!cam.visible(&clip, Vec3::X * 0.10, STANDARD));
    assert!(!cam.visible(&clip, -Vec3::X, STANDARD));
    assert!(cam.visible(&clip, Vec3::new(10., 6., 10.), STANDARD));
    assert!(!cam.visible(&clip, Vec3::new(10., 6., 10.), STRICT));
    assert!(!cam.visible(&clip, Vec3::new(10., 7., 0.), STANDARD));
    assert!(!cam.visible(&clip, Vec3::new(10., 0., 11.5), STANDARD));
}

#[test]
fn native_axes_and_unprofiled_pose_match_the_probe_fallback() {
    let base = world([100., 200., -300.]);
    assert_eq!(base, Vec3::new(1., -3., -2.));
    let (eye, look) = fallback(base, 0., 90.);
    assert!(eye.abs_diff_eq(base + Vec3::new(0.24, 1.10, 1.45), 1e-5));
    assert!(look.abs_diff_eq(Vec3::new(-0.24, -0.38, -7.45).normalize(), 1e-5));
    assert_eq!(fallback(base, 270., 90.), fallback(base, -86., 90.));
    assert!(Camera::new(base, Vec3::Y).is_none());
}

#[test]
fn third_pov_sees_both_teams_regardless_of_roster_order() {
    let mut f = roster(65);
    f.players[0].position = [500., 200., 0.];
    f.players[6].position = [500., -200., 0.];
    f.players[1].hidden = true;
    f.players[2].hp = 0;
    f.players[3].flags.alive = false;
    f.players.reverse();
    let s = evaluate(&f, &wall(-3., 1.), STANDARD, |_, _| None).unwrap();
    assert_eq!(s.tick, 65);
    assert!(s.framed[11][0] && s.framed[11][6]);
    for i in 0..SLOT_COUNT {
        assert_eq!(s.framed[i][i], s.active[i]);
        if (1..=3).contains(&i) {
            assert!(!s.active[i]);
            assert!(s.framed.iter().all(|row| !row[i]));
            assert!(s.framed[i].iter().all(|seen| !seen));
        }
    }
}

#[test]
fn unavailable_map_or_unbound_and_malformed_rosters_are_unknown() {
    let clip = wall(-3., 1.);
    let mut f = roster(1);
    assert!(sample(&f, &CameraClip::default()).is_none());
    for bad in [0, 2, 13] {
        f.players[0].slot = bad;
        assert!(sample(&f, &clip).is_none());
    }
    f.players[0].slot = 1;
    f.players[0].pawn_index = f.players[1].pawn_index;
    assert!(sample(&f, &clip).is_none());
    f.players[0].pawn_index = 0;
    assert!(sample(&f, &clip).is_none());
    f.players[0].pawn_index = 101;
    f.players[0].yaw = f32::NAN;
    assert!(sample(&f, &clip).is_none());
    f.players[0].yaw = 0.;
    f.players[0].position[0] = f32::INFINITY;
    assert!(sample(&f, &clip).is_none());
    f.players.clear();
    assert!(sample(&f, &clip).is_none());
}

#[test]
fn street_brawl_3v3_roster_computes_visibility_cleanly() {
    let clip = wall(-3., 1.);
    let mut f = roster(42);
    // Street Brawl 3v3: slots 1..=3 (Hidden King) and 7..=9 (Archmother).
    f.players.retain(|p| matches!(p.slot, 1..=3 | 7..=9));
    f.players[0].position = [500., 200., 0.];
    f.players[3].position = [500., -200., 0.];
    let s = evaluate(&f, &clip, STANDARD, |_, _| None).expect("3v3 sample");
    assert!(s.active[0] && s.active[1] && s.active[2]);
    assert!(!s.active[3] && !s.active[4] && !s.active[5]);
    assert!(s.active[6] && s.active[7] && s.active[8]);
    assert!(!s.active[9] && !s.active[10] && !s.active[11]);
    assert!(s.framed[8][0] && s.framed[8][6]);
}

fn roster(tick: i32) -> Frame {
    let players = (1..=SLOT_COUNT as u8)
        .map(|slot| Player {
            slot,
            controller_index: i32::from(slot),
            pawn_index: 100 + i32::from(slot),
            hero: u32::from(slot),
            team: if slot <= 6 { 2 } else { 3 },
            name: String::new(),
            position: [0.; 3],
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            hp: 100,
            max_hp: 100,
            lane: 0,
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
        })
        .collect();
    Frame {
        tick,
        players,
        effects: Vec::new(),
        objectives: Vec::new(),
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    }
}

#[derive(serde::Deserialize)]
struct Snapshot {
    tick: i32,
    players: [ProbePlayer; SLOT_COUNT],
    active: [bool; SLOT_COUNT],
    framed: [[bool; SLOT_COUNT]; SLOT_COUNT],
    strict: [[bool; SLOT_COUNT]; SLOT_COUNT],
}

// Verbatim player arrays from dlns_probe.py, including the measured camera.
#[derive(serde::Deserialize)]
struct ProbePlayer {
    slot: u8,
    entity: i32,
    hero: u32,
    xyz: [f32; 3],
    pitch: f32,
    yaw: f32,
    living: bool,
    duck: bool,
    zoom: bool,
    zipline: bool,
    pose: Option<[[f32; 3]; 3]>,
    invisible: bool,
}

#[test]
#[ignore = "DLNS_GEOMETRY_FIXTURE, native hero profiles and an existing DLC2 cache"]
fn matches_reference_frames() {
    let path = std::env::var_os("DLNS_GEOMETRY_FIXTURE").expect("missing geometry fixture");
    let snapshots: Vec<Snapshot> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(!snapshots.is_empty());
    let file = File::open("assets/cache/dl_midtown/collision.bin").unwrap();
    let triangles =
        crate::map_vpk::physics::read_collision_cache(&mut BufReader::new(file)).unwrap();
    let count = triangles.len();
    let clip = CameraClip::from_triangles(triangles);
    let mut timings = Vec::new();
    let mut profiles = 0;
    for s in &snapshots {
        let mut frame = roster(s.tick);
        for (p, r) in frame.players.iter_mut().zip(&s.players) {
            p.slot = r.slot;
            p.pawn_index = r.entity;
            p.hero = r.hero;
            p.position = r.xyz;
            p.pitch = r.pitch;
            p.yaw = r.yaw;
            p.flags.alive = r.living;
            p.flags.ducked = r.duck;
            p.animation.zoomed = r.zoom;
            p.flags.ziplining = r.zipline;
            p.hidden = r.invisible;
            let pose = cameras::dlns_pose(p, &clip);
            assert_eq!(pose.is_some(), r.pose.is_some(), "profile hero {}", p.hero);
            if let (Some((origin, look)), Some([eye, forward, _])) = (pose, r.pose) {
                profiles += 1;
                for (v, expected) in [(origin, eye), (look, forward)] {
                    assert!(
                        v.abs_diff_eq(Vec3::from_array(expected), 2e-5),
                        "tick {} POV {}: {v:?} vs {expected:?}",
                        s.tick,
                        p.slot,
                    );
                }
            }
        }
        let start = Instant::now();
        let normal = sample(&frame, &clip).unwrap();
        timings.push(start.elapsed().as_secs_f64() * 1_000.);
        let strict = evaluate(&frame, &clip, STRICT, cameras::dlns_pose).unwrap();
        assert_eq!(normal.active, s.active, "tick {} active", s.tick);
        for i in 0..SLOT_COUNT {
            assert_eq!(
                normal.framed[i],
                s.framed[i],
                "tick {} POV {}",
                s.tick,
                i + 1
            );
            assert_eq!(
                strict.framed[i],
                s.strict[i],
                "tick {} strict POV {}",
                s.tick,
                i + 1
            );
        }
    }
    timings.sort_by(f64::total_cmp);
    let n = timings.len();
    eprintln!(
        "DLNS geometry: {count} triangles, {n} x {SLOT_COUNT} POV, {profiles} native poses, \
         warmed standard mean {:.3} ms p95 {:.3} ms max {:.3} ms (debug={})",
        timings.iter().sum::<f64>() / n as f64,
        timings[(95 * n).div_ceil(100) - 1],
        timings[n - 1],
        cfg!(debug_assertions),
    );
}
