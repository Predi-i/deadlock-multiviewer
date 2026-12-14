//! Temporal regressions, not visibility tests. No VPK, game, GPU or wall clock.
use super::*;
use crate::{
    camera_clip::CameraClip,
    match_state::Source,
    perf::{PerformanceSettings, TileCadence},
};

fn fixture(focus: bool, hz: u32) -> App {
    let mut app = open_field(focus);
    let mut time = Time::<Real>::default();
    time.advance_by(Duration::from_secs_f64(1. / f64::from(hz)));
    app.insert_resource(time)
        .insert_resource(PerformanceSettings::new(None, TileCadence::Low));
    let mut d = app.world_mut().resource_mut::<Director>();
    let p = d.timeline.shown[0].as_mut().unwrap();
    p.position = [0.; 3];
    let subject = (0, p.pawn_index, p.hero, p.pawn_handle, p.pawn_serial);
    // Preseed the same active subject so update_cameras never mounts a catalog.
    // Measured standing/crouch/aim dimensions with a nonzero synthetic cable delta.
    let rig = if focus { SLOT_COUNT } else { 0 };
    app.world_mut().resource_mut::<CameraRigs>().0[rig] = CameraRig {
        following: Some(subject),
        aim_dir: Vec3::X,
        profile: Some(profiles::Profile {
            standing: 0.90,
            crouching: 0.60,
            back: 1.07,
            aiming: 0.73,
            right: 0.38,
            zip_right: 0.10,
            zip_height: -0.50,
        }),
        ..default()
    };
    app
}

#[test]
fn stationary_hero_does_not_jump_on_stance_lens_or_cable_changes() {
    for focus in [false, true] {
        for hz in [30, 60, 120] {
            let mut app = fixture(focus, hz);
            let mut prev = sample_camera(&mut app, |_| {}).translation;
            assert!(prev.abs_diff_eq(Vec3::new(-1.07, 0.90, 0.38), 1e-5));
            for (duck, zoom, zip, x, y, z) in [
                (true, false, false, -1.07, 0.60, 0.38),
                (true, true, false, -0.73, 0.60, 0.38),
                (false, false, false, -1.07, 0.90, 0.38),
                (false, false, true, -1.07, 0.40, 0.48),
                (false, false, false, -1.07, 0.90, 0.38),
            ] {
                let goal = Vec3::new(x, y, z);
                for i in 0..2 * hz {
                    let t = sample_camera(&mut app, |p| {
                        p.flags.ducked = duck;
                        p.animation.zoomed = zoom;
                        p.flags.ziplining = zip;
                    });
                    let step = prev.distance(t.translation);
                    // Existing boom release speed, not an FPS-dependent threshold.
                    assert!(
                        step <= 5. / hz as f32 + 1e-4,
                        "focus={focus} hz={hz} i={i} step={step} {prev:?} -> {:?}",
                        t.translation
                    );
                    assert!(t.translation.distance(goal) <= prev.distance(goal) + 1e-5);
                    assert!((t.rotation * Vec3::NEG_Z).abs_diff_eq(Vec3::X, 1e-5));
                    prev = t.translation;
                }
                assert!(prev.abs_diff_eq(goal, 1e-4), "{prev:?} never reached {goal:?}");
            }
        }
    }
}

#[test]
fn sparse_live_flags_do_not_snap_at_midpoint_or_latch() {
    fn snapshot(tick: i32, p: Player) -> Frame {
        Frame {
            tick,
            players: vec![p],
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
            match_time_secs: Some(f64::from(tick) / crate::TICKS_PER_SECOND),
        }
    }
    for focus in [false, true] {
        let mut app = fixture(focus, 60);
        let mut d = app.world_mut().resource_mut::<Director>();
        let mut p = d.timeline.shown[0].clone().unwrap();
        d.timeline.reset(Source::Live);
        d.timeline.push_live(snapshot(6400, p.clone()));
        p.flags.ducked = true;
        p.animation.zoomed = true;
        d.timeline.push_live(snapshot(6408, p));
        let mut prev = Vec3::new(-1.07, 0.90, 0.38);
        // Pose flags change at halfway; animation changes at the packet.
        // Include a stale sample and a temporary missing HUD clock.
        for (i, offset) in [Some(0), Some(3), Some(4), Some(3), None, Some(7), Some(8)]
            .into_iter()
            .enumerate()
        {
            let t = offset.map(|n| 100. + f64::from(n) / crate::TICKS_PER_SECOND);
            app.world_mut()
                .resource_mut::<Director>()
                .timeline
                .advance_with_client_clock(1. / 60., true, t);
            let now = sample_camera(&mut app, |_| {}).translation;
            assert!(
                now.distance(prev) <= 5. / 60. + 1e-4,
                "focus={focus} offset={offset:?}: {prev:?} -> {now:?}"
            );
            if offset == Some(8) {
                assert!(now.x > -1.07 && now.x < -0.73, "zoom on latch: {now:?}");
            } else {
                assert!((now.x + 1.07).abs() < 1e-6, "early zoom: {now:?}");
            }
            if i < 2 {
                assert!((now.y - 0.90).abs() < 1e-6, "early crouch: {now:?}");
            } else {
                assert!(
                    now.y < prev.y && now.y > 0.60,
                    "crouch at offset={offset:?}: {prev:?} -> {now:?}"
                );
            }
            prev = now;
        }
    }
}

#[test]
fn presentation_cut_guard_distinguishes_holds_and_discontinuities() {
    // Exercise the guard directly: a cut through update_cameras would fetch
    // the new hero's profile from the mounted game.
    let last = Presentation {
        epoch: 11,
        match_id: Some(1),
        source: Source::Live,
        focus: false,
        clock: 6400.,
        tick: Some(6400),
    };
    for delta in [0, 1, 16] {
        let now = Presentation {
            clock: last.clock + f64::from(delta),
            tick: Some(6400 + delta),
            ..last
        };
        assert!(!now.cuts_from(last), "continuous +{delta} ticks");
    }
    assert!(!Presentation { tick: Some(6528), ..last }.cuts_from(last));
    for (reason, now) in [
        ("forward seek", Presentation { clock: 6417., ..last }),
        ("clock rewind", Presentation { clock: 6399., ..last }),
        ("latched rewind", Presentation { tick: Some(6399), ..last }),
        ("large latched rewind", Presentation { tick: Some(6271), ..last }),
        ("latched jump", Presentation { tick: Some(6529), ..last }),
        ("lost tick", Presentation { tick: None, ..last }),
        ("focus switch", Presentation { focus: true, ..last }),
        ("new feed at the same clock", Presentation { epoch: 12, ..last }),
        ("match switch", Presentation { match_id: Some(2), ..last }),
        ("source switch", Presentation { source: Source::Demo, ..last }),
    ] {
        assert!(now.cuts_from(last), "{reason}");
    }
}

#[test]
fn grazing_a_wall_must_not_steer_the_next_clear_turn() {
    fn shot(focus: bool, z: f32) -> [Transform; 2] {
        let mut app = fixture(focus, 60);
        let a = Vec3::new(-1.15, -8., z);
        let b = Vec3::new(-0.75, -8., z);
        let up = Vec3::Y * 16.;
        app.insert_resource(CameraClip::from_triangles(vec![
            [a, b, b + up],
            [a, b + up, a + up],
        ]));
        [
            sample_camera(&mut app, |_| {}),
            sample_camera(&mut app, |p| p.yaw = -90.),
        ]
    }
    for focus in [false, true] {
        // Only the first ray at .540 touches the .161 hull (by .001).
        // Both second rays turn away into free space. A release must ease
        // contact error, not the entire angular motion of the boom.
        let [a, turn_a] = shot(focus, 0.540);
        let [b, turn_b] = shot(focus, 0.542);
        assert!(a.translation.distance(b.translation) <= 0.0021);
        assert!(turn_b.translation.distance(b.translation) > 0.5);
        let drift = turn_a.translation.distance(turn_b.translation);
        let angle = turn_a.rotation.angle_between(turn_b.rotation).to_degrees();
        assert!(
            drift <= 0.0021 && angle < 0.25,
            "focus={focus} contact amplified: position={drift}, degrees={angle}"
        );
    }
}
