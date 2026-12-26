//! Synthetic regressions for a shot whose pivot is inside derived hull padding.
use super::*;
use crate::camera_clip::CameraClip;

fn wall(target: Vec3, normal: Vec3, distance: f32) -> [[Vec3; 3]; 2] {
    let origin = target - normal * distance;
    let a = normal.cross(Vec3::Y).normalize() * 8.;
    let b = normal.cross(a).normalize() * 8.;
    [
        [origin - a - b, origin + a - b, origin + a + b],
        [origin - a - b, origin + a + b, origin - a + b],
    ]
}

fn geometry() -> (Vec3, Vec3, [Vec3; 2]) {
    let target = Vec3::Y * 0.27;
    let normal = Vec3::new(0.46, 0., (1.0_f32 - 0.46 * 0.46).sqrt());
    let arms = [Vec3::new(-2.25, 1.35, 0.9), Vec3::new(-2.25, 1.35, -0.9)];
    (target, normal, arms)
}

#[test]
fn overlapped_death_pose_recovers_full_hull_in_grid_and_focus() {
    let (target, normal, arms) = geometry();
    let clip = CameraClip::from_triangles(wall(target, normal, 0.14).to_vec());
    assert!(!clip.has_camera_clearance(target, shoulder::HULL));
    for (arm, old_distance) in arms.into_iter().zip([0.47042_f32, 0.06050]) {
        let desired = target + arm;
        let old = clip.camera_position(target, desired);
        assert!((old.distance(target) - old_distance).abs() < 0.001);
        assert!(
            clip.stop(target, desired, shoulder::HULL)
                .abs_diff_eq(target, 1e-5)
        );
    }

    let pose = death_camera(Vec3::ZERO, 0., &clip).expect("valid full-radius slide");
    assert!(pose.translation.is_finite() && pose.rotation.is_finite());
    assert!((pose.translation.distance(target) - 2.764).abs() < 0.01);
    assert!(clip.has_camera_clearance(pose.translation, shoulder::HULL));
    let forward = pose.rotation * Vec3::NEG_Z;
    assert!(forward.dot((target - pose.translation).normalize()) > 0.99999);
    for (fov, aspect) in [(67.0_f32, 1.6), (63.0_f32, 1280. / 720.)] {
        let half_h = shoulder::NEAR * (fov.to_radians() * 0.5).tan();
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                let v = Vec3::new(x * half_h * aspect, y * half_h, -shoulder::NEAR);
                let corner = pose.translation + pose.rotation * v;
                assert!((corner - target).dot(normal) + 0.14 > 0.04);
            }
        }
    }
}

fn enclosed_pivot() -> CameraClip {
    let (target, normal, _) = geometry();
    CameraClip::from_triangles(
        wall(target, normal, 0.14)
            .into_iter()
            .chain(wall(target, -normal, 0.14))
            .collect(),
    )
}

#[test]
fn enclosed_death_pose_uses_finite_team_base_instead_of_the_corpse_pivot() {
    let (target, _, _) = geometry();
    let clip = enclosed_pivot();
    let body = DeadView::Body {
        position: Vec3::ZERO,
        yaw: 0.,
        team: 2,
    };
    assert!(death_camera(Vec3::ZERO, 0., &clip).is_none());
    assert!(death_camera(Vec3::ZERO, f32::NAN, &clip).is_none());
    let camera = dead_view_camera(body, &clip).expect("valid base fallback");
    assert_eq!(camera, respawn_camera(2, &clip));
    assert!(camera.translation.distance(target) > shoulder::NEAR);
    assert!(clip.has_camera_clearance(camera.translation, shoulder::HULL));
}

#[test]
fn focus_changes_team_base_for_identical_enclosed_corpses() {
    let mut app = open_field(true);
    app.insert_resource(enclosed_pivot());
    let mut director = app.world_mut().resource_mut::<Director>();
    let mut player = director.timeline.shown[0].clone().unwrap();
    player.position = [0.; 3];
    let mut opponent = player.clone();
    opponent.slot = 7;
    opponent.team = 3;
    opponent.pawn_index += 1;
    opponent.controller_index += 1;
    let mut players = vec![player, opponent];
    for p in &mut players {
        director.timeline.shown[usize::from(p.slot) - 1] = Some(p.clone());
        p.flags.alive = false;
        p.hp = 0;
    }
    director.timeline.latch(&Frame {
        tick: 100,
        players,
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
        match_time_secs: None,
    });
    director.timeline.clock = 100.;
    for (slot, team) in [(0, 2), (6, 3)] {
        app.world_mut().resource_mut::<Director>().selected = slot;
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<Director>().timeline.corpse(slot).is_some());
        let expected = respawn_camera(team, world.resource::<CameraClip>());
        let mut cameras = world.query::<(&Preview, &Camera, &Transform)>();
        let (_, camera, pose) = cameras.iter(world).find(|(p, ..)| p.slot.is_none()).unwrap();
        assert!(camera.is_active);
        assert_eq!(*pose, expected);
    }
}

#[test]
fn enclosed_team_base_is_not_a_safe_corpse_fallback() {
    let (target, normal, _) = geometry();
    let base_target = world([-1280., -10016., 1230.73]) + Vec3::Y * 0.32;
    let clip = CameraClip::from_triangles(
        wall(target, normal, 0.14)
            .into_iter()
            .chain(wall(target, -normal, 0.14))
            .chain(wall(base_target, Vec3::Z, 0.14))
            .chain(wall(base_target, Vec3::NEG_Z, 0.14))
            .collect(),
    );
    let regular_base = respawn_camera(2, &clip);
    assert!(!clip.has_camera_clearance(regular_base.translation, shoulder::HULL));
    let body = DeadView::Body {
        position: Vec3::ZERO,
        yaw: 0.,
        team: 2,
    };
    assert!(dead_view_camera(body, &clip).is_none());
    // The existing ordinary respawn presentation is outside this new fallback.
    assert_eq!(
        dead_view_camera(DeadView::Base(2), &clip),
        Some(regular_base)
    );
}

#[test]
fn valid_death_shoulders_keep_the_authored_choice_before_trying_slide() {
    let (target, normal, arms) = geometry();
    let clear = CameraClip::default();
    let open = death_camera(Vec3::ZERO, 0., &clear).expect("authored clear shot");
    assert!(open.translation.abs_diff_eq(target + arms[0], 1e-5));
    let ordinary = CameraClip::from_triangles(wall(target, normal, 0.26).to_vec());
    let front = ordinary.stop(target, target + arms[0], shoulder::HULL);
    assert!(front.distance(target) > shoulder::NEAR);
    let live = death_camera(Vec3::ZERO, 0., &ordinary).expect("ordinary clipped shot");
    assert!(live.translation.abs_diff_eq(front, 1e-5));
}

#[test]
fn dead_player_jumps_immediately_to_team_respawn_camera_without_corpse_delay() {
    for focus in [false, true] {
        let mut app = open_field(focus);
        let mut director = app.world_mut().resource_mut::<Director>();
        let mut player = director.timeline.shown[0].clone().unwrap();
        player.position = [400., -300., 100.];
        let mut opponent = player.clone();
        opponent.slot = 7;
        opponent.team = 3;
        opponent.pawn_index += 1;
        opponent.controller_index += 1;
        let mut players = vec![player, opponent];
        for p in &mut players {
            director.timeline.shown[usize::from(p.slot) - 1] = Some(p.clone());
            p.flags.alive = false;
            p.hp = 0;
        }
        director.timeline.latch(&Frame {
            tick: 100,
            players,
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
            match_time_secs: None,
        });
        director.timeline.clock = 100.;
        for (slot, team) in [(0, 2), (6, 3)] {
            app.world_mut().resource_mut::<Director>().selected = slot;
            app.update();
            let world = app.world_mut();
            // Even on the exact death tick when timeline.corpse(slot) is still Some,
            // both Grid and Focus immediately frame the team's respawn camera.
            assert!(world.resource::<Director>().timeline.corpse(slot).is_some());
            let expected = respawn_camera(team, world.resource::<CameraClip>());
            let mut cameras =
                world.query::<(&Preview, &Camera, &Transform, &AtlasSlotActive)>();
            let (_, camera, pose, atlas) = cameras
                .iter(world)
                .find(|(p, ..)| p.slot == (!focus).then_some(slot))
                .unwrap();
            assert_eq!((camera.is_active, atlas.0), (focus, !focus));
            assert_eq!(*pose, expected);
        }
    }
}
