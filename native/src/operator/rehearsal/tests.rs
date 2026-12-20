use super::*;
use crate::bridge::DeadlockBridge;
use bevy::{input::keyboard::KeyboardInput, input_focus::InputFocus};

fn app(program: Option<usize>, cue: Option<(usize, f32)>) -> App {
    let mut director = Director::new(default(), vec![], None);
    for (i, player) in director.timeline.shown.iter_mut().enumerate() {
        *player = Some(Player {
            slot: (i + 1) as u8,
            controller_index: i as i32 + 10,
            pawn_index: i as i32 + 500,
            hero: i as u32 + 20,
            name: format!("Player{}", i + 1),
            team: if i < 6 { 2 } else { 3 },
            hp: 100,
            max_hp: 100,
            hidden: false,
            scale: 1.,
            flags: default(),
            position: [0.; 3],
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            animation: default(),
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            pose_recipe: None,
            soul_bag: None,
        });
    }
    director.timeline.last_tick = Some(0);
    director.timeline.roster_valid = true;
    let mut app = App::new();
    app.init_resource::<input::Search>()
        .init_resource::<Time>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(director)
        .insert_resource(DeadlockBridge::disconnected_for_test())
        .insert_resource(Desk::for_test(Mode::Mix, program, cue))
        .add_message::<KeyboardInput>()
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn(Node::default()).with_children(|header| {
                let font = TextFont::default();
                controls(header, &font);
                context_strip(header, &font, true);
                context_strip(header, &font, false);
                for slot in 0..crate::SLOT_COUNT {
                    signal(header, slot, &font);
                }
            });
        })
        .add_systems(Update, (input::input, hud::refresh_tiles, refresh).chain());
    app.world_mut().spawn((MatchField, Interaction::None));
    app.update();
    app
}

fn click(app: &mut App, entity: Entity) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    *app.world_mut().get_mut::<Interaction>(entity).unwrap() = Interaction::Pressed;
    app.update();
    app.world_mut()
        .insert_resource(ButtonInput::<MouseButton>::default());
    *app.world_mut().get_mut::<Interaction>(entity).unwrap() = Interaction::None;
}

fn status(world: &mut World) -> String {
    world
        .query::<(&Label, &Text)>()
        .iter(world)
        .find(|(label, _)| matches!(label, Label::Status))
        .unwrap()
        .1
        .0
        .clone()
}

#[test]
fn cue_never_becomes_program_and_skip_has_no_camera_effect() {
    let mut app = app(Some(1), Some((10, 1.25)));
    let sim = app
        .world_mut()
        .spawn((Label::Program, Text::new("GAME")))
        .id();
    let current = app
        .world_mut()
        .spawn((TileOnAir(1), Visibility::Hidden))
        .id();
    let proposed = app
        .world_mut()
        .spawn((TileOnAir(10), Visibility::Hidden))
        .id();
    let bar = app
        .world_mut()
        .spawn((ResponseBar(10), Node::default()))
        .id();
    let rim = app
        .world_mut()
        .spawn((Signal(10), BackgroundColor::default(), Visibility::Hidden))
        .id();
    app.update();
    let world = app.world_mut();
    assert_eq!(world.get::<Text>(sim).unwrap().0, "SIM");
    assert_eq!(
        world.get::<Visibility>(current),
        Some(&Visibility::Inherited)
    );
    assert_eq!(world.get::<Visibility>(proposed), Some(&Visibility::Hidden));
    assert_eq!(world.get::<Node>(bar).unwrap().width, percent(62.5));
    assert_eq!(world.get::<Visibility>(rim), Some(&Visibility::Inherited));
    assert_eq!(status(world), "#11 Player11 | Decide: 1.2s");
    let skip = world
        .query::<(Entity, &Control)>()
        .iter(world)
        .find(|(_, c)| matches!(c, Control::Skip))
        .unwrap()
        .0;
    click(&mut app, skip);
    let desk = app.world().resource::<Desk>();
    assert!(desk.cue().is_none());
    assert_eq!(desk.program(), Some(1));
    assert_eq!(
        app.world().get::<Visibility>(rim),
        Some(&Visibility::Hidden)
    );
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    app.update();
    assert_eq!(app.world().get::<Text>(sim).unwrap().0, "GAME");
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Demo;
    app.update();
    assert_eq!(app.world().get::<Text>(sim).unwrap().0, "SIM");
}

#[test]
fn strong_rim_and_a_single_soft_pulse_no_flashing() {
    fn luminance(c: Color) -> f32 {
        let c = c.to_linear();
        0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue
    }
    assert!((luminance(SIGNAL_GOLD) + 0.05) / (luminance(KEYLINE) + 0.05) > 10.);
    assert!(wash(2.) > 0.22 && wash(2.) <= 0.25);
    assert_eq!(wash(1.5), 0.);
    let mut before = wash(2.);
    for n in 1..=128 {
        let now = wash(2. - n as f32 / 64.);
        assert!((0.0..=before).contains(&now));
        before = now;
    }
}

#[test]
fn all_five_modes_are_session_local_and_need_manual_selection() {
    let mut app = app(None, None);
    for mode in [
        Mode::Window,
        Mode::Muted,
        Mode::Alerts,
        Mode::Scenes,
        Mode::Mix,
    ] {
        let world = app.world_mut();
        let button = world
            .query::<(Entity, &Control)>()
            .iter(world)
            .find_map(|(id, c)| matches!(*c, Control::Mode(m) if m == mode).then_some(id))
            .unwrap();
        click(&mut app, button);
        let desk = app.world().resource::<Desk>();
        assert!(desk.mode() == mode);
        assert!(desk.program().is_none());
    }
    assert_eq!(status(app.world_mut()), "Double-click a POV");
}

#[test]
fn only_a_deliberate_double_click_takes_the_slot_and_never_uses_the_bridge() {
    let mut app = app(Some(3), Some((10, 1.)));
    let tile = app
        .world_mut()
        .spawn((
            TileFrame(10),
            Interaction::None,
            Node::default(),
            BorderColor::default(),
        ))
        .id();
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(10));
    assert!(app.world().resource::<Desk>().cue().is_none());
    assert!(
        app.world()
            .resource::<DeadlockBridge>()
            .switch_notice()
            .is_none()
    );

    // A click spanning the transition to live must not send a command either.
    click(&mut app, tile);
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    click(&mut app, tile);
    assert!(
        app.world()
            .resource::<DeadlockBridge>()
            .switch_notice()
            .is_none()
    );
    click(&mut app, tile);
    assert!(
        app.world()
            .resource::<DeadlockBridge>()
            .switch_notice()
            .is_some()
    );
}

#[test]
fn tile_gestures_cannot_cross_match_or_player_boundaries() {
    use std::time::{Duration, Instant};
    let mut app = app(Some(3), None);
    let tile = app.world_mut().spawn((TileFrame(10), Interaction::None)).id();
    // A disconnected bridge produces a notice on any attempted command.
    let silent = |a: &App| a.world().resource::<DeadlockBridge>().switch_notice().is_none();
    app.world_mut().remove_resource::<Desk>();
    click(&mut app, tile);
    click(&mut app, tile);
    assert!(silent(&app), "no desk does not make a recording live");
    let origin = Instant::now();
    {
        let mut d = app.world_mut().resource_mut::<Director>();
        d.timeline.source = Source::Live;
        d.active_match = Some(10);
        d.opened_at = Some(origin);
    }
    click(&mut app, tile);
    app.world_mut().resource_mut::<Director>().active_match = Some(11);
    click(&mut app, tile);
    assert!(silent(&app), "same hero and name, different match");
    app.world_mut().resource_mut::<Director>().opened_at =
        Some(origin + Duration::from_millis(1));
    click(&mut app, tile);
    assert!(silent(&app), "same match reopened");
    app.world_mut().resource_mut::<Director>().timeline.shown[10]
        .as_mut().unwrap().controller_index += 1;
    click(&mut app, tile);
    assert!(silent(&app), "different player occupying this tile");
    click(&mut app, tile);
    assert!(!silent(&app), "one valid double-click reaches the manual control");
}

#[test]
fn no_take_survives_a_reconnect_since_the_first_click() {
    let mut app = app(Some(3), None);
    app.init_resource::<crate::alerts::AlertDirector>()
        .add_systems(Update, crate::bridge::poll_bridge.before(input::input));
    app.world_mut().remove_resource::<Desk>();
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    let tile = app.world_mut().spawn((TileFrame(10), Interaction::None)).id();
    click(&mut app, tile);
    app.world_mut()
        .resource_mut::<DeadlockBridge>()
        .queue_connection_changes(&[1, 0]);
    click(&mut app, tile);
    let bridge = app.world().resource::<DeadlockBridge>();
    assert_eq!(bridge.client_count, 0);
    assert!(bridge.switch_notice().is_none());
    click(&mut app, tile);
    assert!(app.world().resource::<DeadlockBridge>().switch_notice().is_some());
}

#[test]
fn motion_between_identical_tile_clicks_starts_a_new_gesture() {
    let mut app = app(Some(3), None);
    let mut tile = app
        .world_mut()
        .spawn((TileFrame(10), Node::default(), Interaction::None))
        .id();
    click(&mut app, tile);
    for step in [1., 0.] {
        *app.world_mut().get_mut::<UiGlobalTransform>(tile).unwrap() =
            UiGlobalTransform::from_xy(step, 0.);
        app.update();
    }
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    for width in [1., 0.] {
        app.world_mut().get_mut::<ComputedNode>(tile).unwrap().size.x = width;
        app.update();
    }
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    app.world_mut().despawn(tile);
    tile = app
        .world_mut()
        .spawn((TileFrame(10), Node::default(), Interaction::None))
        .id();
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(10));
    assert!(app.world().resource::<DeadlockBridge>().switch_notice().is_none());
}

#[cfg(windows)]
#[test]
fn play_setup_layout_changes_interrupt_only_the_crossing_gesture() {
    use crate::operator::replay_picker::MixPanel;
    let mut app = app(Some(3), None);
    let tile = app.world_mut().spawn((TileFrame(10), Interaction::None)).id();
    let panel = app.world_mut().spawn((MixPanel, Node::default())).id();
    let state = |app: &mut App, display, height| {
        let w = app.world_mut();
        w.get_mut::<Node>(panel).unwrap().display = display;
        w.get_mut::<ComputedNode>(panel).unwrap().size.y = height;
    };
    state(&mut app, Display::None, 0.);
    click(&mut app, tile);
    state(&mut app, Display::Flex, 0.);
    click(&mut app, tile);
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    state(&mut app, Display::Flex, 90.);
    click(&mut app, tile);
    state(&mut app, Display::None, 90.);
    click(&mut app, tile);
    state(&mut app, Display::None, 0.);
    click(&mut app, tile);
    state(&mut app, Display::Flex, 90.);
    app.update(); // no mouse event; same slot and closed state at both clicks
    state(&mut app, Display::None, 0.);
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    state(&mut app, Display::Flex, 90.);
    click(&mut app, tile);
    assert_eq!(app.world().resource::<Desk>().program(), Some(3));
    click(&mut app, tile); // stable panel, manual control still works
    assert_eq!(app.world().resource::<Desk>().program(), Some(10));
    assert!(app.world().resource::<DeadlockBridge>().switch_notice().is_none());
}

#[test]
fn unavailable_current_pov_does_not_hide_a_valid_way_out() {
    let mut app = app(Some(1), Some((10, 0.01)));
    app.world_mut().resource_mut::<Director>().timeline.shown[1]
        .as_mut()
        .unwrap()
        .hp = 0;
    app.update();
    assert_eq!(status(app.world_mut()), "#11 | #2 out | Decide: <0.1s");
    app.world_mut().resource_mut::<Director>().timeline.shown[10]
        .as_mut()
        .unwrap()
        .hidden = true;
    app.update();
    assert!(!status(app.world_mut()).contains("Decide"));
    let world = app.world_mut();
    let (_, skip) = world
        .query::<(&Control, &Node)>()
        .iter(world)
        .find(|(ctrl, _)| matches!(ctrl, Control::Skip))
        .unwrap();
    assert_eq!(skip.display, Display::None);
}

#[test]
fn monitoring_silence_is_not_a_promise_or_a_fault() {
    let app = app(Some(2), None);
    let mut p = target(app.world().resource::<Director>(), 2)
        .unwrap()
        .clone();
    let mut message = String::new();
    let mut show = |phase: Phase, lead, player: Option<&Player>| {
        let color = write_status(
            &mut message,
            Indication {
                phase,
                usable_lead_s: lead,
            },
            Some(2),
            player,
            None,
        );
        assert_ne!(color, SIGNAL_GOLD);
        message.clone()
    };
    for (phase, expected) in [
        (Phase::Warming, "Warming up"),
        (Phase::AwaitPov, "Double-click a POV"),
        (Phase::LostSync, "Clock out of sync"),
        (Phase::StaticClock, "Game clock still | Try later start"),
        (Phase::Stalled, "Playback stalled"),
        (Phase::ShortLead, "Lead too short"),
        (Phase::ClipEnd, "Clip ending"),
        (Phase::TooLate, "Late decision"),
        (Phase::Alerts, "Alerts"),
    ] {
        // Never repeat a previous good horizon in an ineligible state.
        assert_eq!(
            show(phase, Some(19.75), Some(&p)),
            format!("SIM #3 | {expected}")
        );
    }
    for (phase, expected) in [
        (Phase::Monitoring, "Monitoring"),
        (Phase::ShortWindow, "Short window"),
        (Phase::Cooldown, "Cooldown"),
        (Phase::NoTarget, "Target out"),
    ] {
        assert_eq!(
            show(phase, Some(16.754), Some(&p)),
            format!("SIM #3 | Lead 16.75s | {expected}")
        );
    }
    for lead in [None, Some(f32::NAN), Some(f32::INFINITY), Some(-1.)] {
        assert_eq!(
            show(Phase::Monitoring, lead, Some(&p)),
            "SIM #3 | Monitoring"
        );
    }
    assert_eq!(
        show(Phase::Monitoring, Some(19.75), None),
        "SIM #3 | Out: choose another POV"
    );
    p.flags.ziplining = true;
    assert!(show(Phase::Monitoring, None, Some(&p)).ends_with("On zipline"));
    p.flags.in_combat = true;
    assert!(show(Phase::Monitoring, None, Some(&p)).ends_with("In combat"));
    p.flags.ult_active = true;
    assert!(show(Phase::Monitoring, None, Some(&p)).ends_with("Ult active"));
    assert!(show(Phase::Stalled, None, Some(&p)).ends_with("Playback stalled"));
}

#[test]
fn legacy_status_never_reuses_previous_session_text() {
    let mut message = "#10 | Decide: 1.2s".to_owned();
    write_review_status(&mut message, Some(11), true);
    assert_eq!(message, "Legacy replay | SIM #12");
    write_review_status(&mut message, Some(11), false);
    assert_eq!(message, "Legacy replay | SIM #12 out");
    write_review_status(&mut message, None, false);
    assert_eq!(message, "Legacy replay");
}

#[test]
fn game_clock_still_is_not_a_stalled_player_or_a_cut() {
    let frozen = Indication {
        phase: Phase::StaticClock,
        usable_lead_s: Some(19.75),
    };
    assert!(!stats_coverage(frozen));
    let mut message = String::new();
    let mut expected = String::new();
    let muted = write_status(
        &mut expected,
        Indication { phase: Phase::LostSync, ..frozen },
        Some(11),
        None,
        None,
    );
    let stale = Suggestion { slot: 1, seconds: 1., name: "Old" };
    assert_eq!(
        write_status(&mut message, frozen, Some(11), None, Some(stale)),
        muted
    );
    assert_eq!(message, "SIM #12 | Game clock still | Try later start");
    assert_ne!(muted, SIGNAL_GOLD);
    write_status(
        &mut message,
        Indication { phase: Phase::Stalled, ..frozen },
        Some(11),
        None,
        None,
    );
    assert_eq!(message, "SIM #12 | Playback stalled");
}

#[test]
fn decision_label_is_slot_first_and_bounded_even_for_odd_aliases() {
    let app = app(Some(2), None);
    let player = target(app.world().resource::<Director>(), 2);
    let mut out = String::new();
    for (name, expected) in [
        (" \n ", "POV"),
        ("\u{202e}Ник", "POV"),
        ("123456789012345", "12345678901"),
        ("V\nie\tw", "View"),
    ] {
        let color = write_status(
            &mut out,
            Indication {
                phase: Phase::Cooldown,
                usable_lead_s: Some(19.75),
            },
            Some(2),
            player,
            Some(Suggestion {
                slot: 9,
                seconds: 2.,
                name,
            }),
        );
        assert_eq!(color, SIGNAL_GOLD);
        assert_eq!(out, format!("#10 {expected} | Decide: 2.0s"));
    }
}

#[test]
fn emphasis_only_changes_the_badge_of_the_proposed_tile() {
    fn check(world: &mut World, visible: bool, emphasis: bool) {
        let mut count = 0;
        for (control, node, bg, focus) in world
            .query::<(&Control, &Node, &BackgroundColor, &FocusPolicy)>()
            .iter(world)
        {
            let Control::Number(slot) = control else {
                continue;
            };
            count += 1;
            assert_eq!(node.position_type, PositionType::Absolute);
            assert_eq!((node.top, node.right), (px(21), px(10)));
            assert_eq!(node.display == Display::Flex, visible);
            assert_eq!(*focus, FocusPolicy::Pass);
            assert_eq!(bg.0 == SIGNAL_GOLD, emphasis && *slot == 10);
        }
        assert_eq!(count, crate::SLOT_COUNT);
        let mut numbers = 0;
        for (label, text, ink, focus) in world
            .query::<(&Label, &Text, &TextColor, &FocusPolicy)>()
            .iter(world)
        {
            let Label::Number { slot, .. } = label else {
                continue;
            };
            numbers += 1;
            assert_eq!(*focus, FocusPolicy::Pass);
            if *slot == 10 && emphasis {
                assert_eq!(text.0, "Decide: 1.2s  #11");
                assert_eq!(ink.0, KEYLINE);
            } else {
                assert_eq!(text.0, format!("#{}", slot + 1));
            }
        }
        assert_eq!(numbers, crate::SLOT_COUNT);
    }
    let mut app = app(Some(1), Some((10, 1.25)));
    let world = app.world_mut();
    check(world, true, true);
    let toggle = world
        .query::<(Entity, &Control)>()
        .iter(world)
        .find(|(_, control)| matches!(control, Control::Emphasis))
        .unwrap()
        .0;
    let before = status(world);
    click(&mut app, toggle);
    check(app.world_mut(), true, false);
    assert_eq!(status(app.world_mut()), before);
    click(&mut app, toggle);
    check(app.world_mut(), true, true);
    assert_eq!(app.world().resource::<Desk>().cue(), Some((10, 1.25)));
    assert_eq!(app.world().resource::<Desk>().program(), Some(1));
    assert!(
        app.world()
            .resource::<DeadlockBridge>()
            .switch_notice()
            .is_none()
    );
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    app.update();
    check(app.world_mut(), false, false);
    assert_eq!(status(app.world_mut()), "");
}

#[test]
fn scene_lanes_are_passive_and_never_part_of_grid_sizing() {
    fn panels(world: &mut World, visible: bool) {
        let mut count = 0;
        for (c, node, policy) in world.query::<(&Control, &Node, &FocusPolicy)>().iter(world) {
            if !matches!(c, Control::ScenePanel) {
                continue;
            }
            count += 1;
            assert_eq!(node.position_type, PositionType::Absolute);
            // Barlow SemiBold at 20 px: Hidden King 105.26 px, Archmother
            // 106.38 px (summed advances). Leave >5 px before the strip;
            // both insets, not another flex child, determine its width.
            const HEADING_GUTTER_PX: f32 = 112.;
            assert_eq!(node.top, px(0));
            assert_eq!(node.left, px(HEADING_GUTTER_PX));
            assert_eq!(node.right, px(0));
            assert_eq!(node.width, Val::Auto);
            assert_eq!(node.height, px(24));
            assert_eq!(node.overflow, Overflow::clip());
            let display = if visible { Display::Flex } else { Display::None };
            assert_eq!(node.display, display);
            assert_eq!(*policy, FocusPolicy::Pass);
        }
        assert_eq!(count, 2);
    }
    let mut app = app(Some(6), None);
    let w = app.world_mut();
    panels(w, false);
    let id = w
        .query::<(Entity, &Control)>()
        .iter(w)
        .find(|(_, c)| matches!(c, Control::Mode(Mode::Scenes)))
        .unwrap()
        .0;
    click(&mut app, id);
    panels(app.world_mut(), true);
    let desk = app.world().resource::<Desk>();
    assert!(desk.mode() == Mode::Scenes);
    assert_eq!(desk.program(), Some(6));
    assert!(desk.cue().is_none());
    assert!(
        app.world()
            .resource::<DeadlockBridge>()
            .switch_notice()
            .is_none()
    );
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    app.update();
    panels(app.world_mut(), false);
}

#[test]
fn historical_hits_never_become_live_orders_or_follow_the_operator() {
    use crate::dlns::{Scene, SceneContext};
    use scene_strip::Observed;
    let mut lines = scene_strip::Lines::default();
    let scene = |slot: usize, pair: u16, tick: i32| Scene {
        slot,
        visible: pair | (1 << slot),
        participants: pair,
        last_seen_tick: tick,
        since_tick: tick,
        id: 1,
    };
    let context = |t, slot, mask| SceneContext {
        current: Some(scene(slot, mask, t)),
        alternatives: [
            Some(scene(2, 0b100000100, t)),
            Some(scene(3, 0b100001000, t)),
        ],
    };
    let observe = |lines: &mut scene_strip::Lines, t, slot, mask, phase| {
        lines.describe(
            t,
            Some(slot),
            Observed::default(),
            phase,
            0xfff,
            context(t, slot, mask),
        );
    };
    let pair = 0b1000001;
    observe(&mut lines, 1, 0, pair, Phase::ShortLead);
    assert_eq!(lines.current, "SIM #1  |  Hits: P1 vs P7");
    assert_eq!(lines.other[0], "#3: P3 vs P9");
    assert_eq!(lines.other[1], "-"); // shares #9 with slot 3
    for t in (17..=129).step_by(16) {
        observe(&mut lines, t, 0, 0, Phase::Monitoring);
    }
    assert!(lines.current.ends_with("Contact 2s ago"));
    observe(&mut lines, 145, 3, 0, Phase::Monitoring);
    assert_eq!(lines.current, "SIM #4  |  Solo view");
    observe(&mut lines, 161, 0, pair, Phase::Monitoring);
    observe(&mut lines, 177, 0, 0, Phase::Stalled);
    assert_eq!(lines.current, "No confirmed view");
    assert_eq!(lines.other, ["-", "-"]);
    observe(&mut lines, 193, 0, 0, Phase::Monitoring);
    assert_eq!(lines.current, "SIM #1  |  Solo view");
    observe(&mut lines, 209, 0, pair, Phase::Monitoring);
    observe(&mut lines, 225, 0, pair, Phase::StaticClock);
    assert_eq!(lines.current, "No confirmed view");
    assert_eq!(lines.other, ["-", "-"]);
    observe(&mut lines, 241, 0, 0, Phase::Monitoring);
    assert_eq!(lines.current, "SIM #1  |  Solo view");
    observe(&mut lines, 257, 0, pair, Phase::Monitoring);
    observe(&mut lines, 17, 0, 0, Phase::Monitoring);
    assert_eq!(lines.current, "SIM #1  |  Solo view");

    let mut at = context(33, 0, 0);
    at.alternatives = [Some(scene(12, pair, 33)), Some(scene(5, pair, 34))];
    lines.describe(
        33,
        Some(0),
        Observed {
            selected: Some(7.99),
            ..default()
        },
        Phase::Monitoring,
        0xfff,
        at,
    );
    assert_eq!(lines.current, "SIM #1  |  Selected 7s  |  Solo view");
    for (team, label) in [
        (2, "HK Guardian hit"),
        (3, "AM Guardian hit"),
        (0, "Selected 7s"),
    ] {
        lines.describe(
            33,
            Some(0),
            Observed {
                selected: Some(7.99),
                tower: Some(team),
                ..default()
            },
            Phase::Monitoring,
            0xfff,
            at,
        );
        assert!(lines.current.contains(label));
    }
    lines.describe(
        33,
        None,
        Observed {
            selected: Some(7.99),
            tower: Some(3),
            ..default()
        },
        Phase::AwaitPov,
        0xfff,
        at,
    );
    assert_eq!(lines.current, "No confirmed view");
    assert_eq!(lines.other, ["-", "-"]);

    // The camera is distinct from the contact. Do not invent pairs in a group.
    let mut group = context(49, 0, 0);
    group.alternatives = [
        Some(scene(7, (1 << 3) | (1 << 9), 49)),
        Some(scene(11, (1 << 1) | (1 << 6) | (1 << 7), 49)),
    ];
    lines.describe(
        49,
        Some(0),
        Observed::default(),
        Phase::Monitoring,
        0xfff,
        group,
    );
    assert_eq!(lines.other, ["#8: P4 vs P10", "#12: P2 vs P7+P8"]);
    lines.narrow = true;
    lines.describe(
        49,
        Some(0),
        Observed::default(),
        Phase::Monitoring,
        0xfff,
        group,
    );
    assert_eq!(lines.other, ["#8 P4vP10", "#12 P2vP7,8"]);

    // The operator's own view can contain the shared contact. A group
    // with more than three unique players must not be presented as a star.
    let mut peers = context(49, 0, (1 << 2) | (1 << 4) | (1 << 11));
    peers.alternatives = [
        Some(scene(7, (1 << 1) | (1 << 3) | (1 << 7) | (1 << 8), 49)),
        None,
    ];
    lines.describe(
        49,
        Some(0),
        Observed::default(),
        Phase::Monitoring,
        0xfff,
        peers,
    );
    assert_eq!(lines.current, "SIM #1  |  Hits: P3,5vP12");
    assert_eq!(lines.other, ["#8 4 players", "-"]);
    lines.narrow = false;
    group.alternatives = [
        Some(scene(7, (1 << 3) | (1 << 5), 49)),
        Some(scene(11, (1 << 1) | (1 << 7), 49)),
    ];
    lines.describe(
        49,
        Some(0),
        Observed::default(),
        Phase::Monitoring,
        0xf7f,
        group,
    );
    assert_eq!(lines.other, ["-", "-"]);

    let approach = |slot| Observed {
        approach: Some(slot),
        ..default()
    };
    // The local three-player contact at tick 49 wins even on a same-tick
    // refresh with an eligible approach but no longer an active hit.
    lines.describe(
        49,
        Some(0),
        approach(6),
        Phase::Monitoring,
        0xfff,
        context(49, 0, 0),
    );
    assert_eq!(lines.current, "SIM #1  |  Contact <1s ago");

    // Evaluate approach eligibility independently of the preceding history.
    let mut lines = scene_strip::Lines::default();
    for (available, other, expected) in [
        (0xfff, 6, true),
        (0xfbf, 6, false),
        (0xfff, 0, false),
        (0xfff, 3, false),
        (0xfff, 12, false),
    ] {
        lines.describe(
            49,
            Some(0),
            approach(other),
            Phase::Monitoring,
            available,
            context(49, 0, 0),
        );
        assert_eq!(lines.current.ends_with("Just closed in"), expected);
    }
    for t in (65..=385).step_by(16) {
        let mask = if t == 65 { pair } else { 0 };
        lines.describe(
            t,
            Some(0),
            approach(6),
            Phase::Monitoring,
            0xfff,
            context(t, 0, mask),
        );
        assert_eq!(lines.current.ends_with("Just closed in"), t == 385);
    }
    lines.describe(
        401,
        Some(0),
        approach(6),
        Phase::LostSync,
        0xfff,
        context(401, 0, 0),
    );
    assert_eq!(lines.current, "No confirmed view");
}

#[test]
fn past_hits_require_the_same_view_and_all_three_visible() {
    use crate::dlns::{Scene, SceneContext};
    use scene_strip::Observed;
    const PAIR: u16 = (1 << 3) | (1 << 7);
    const THIRD: u16 = 1 << 9;
    const TRIO: u16 = PAIR | THIRD;
    let view = |t: i32, mask, visible, id| SceneContext {
        current: Some(Scene {
            slot: 0,
            visible: 1,
            since_tick: 141,
            last_seen_tick: t,
            id: 8,
            ..default()
        }),
        alternatives: [
            Some(Scene {
                slot: 7,
                visible,
                participants: mask,
                since_tick: 141,
                last_seen_tick: t - 64,
                id,
            }),
            None,
        ],
    };
    let mut lines = scene_strip::Lines::default();
    let push = |lines: &mut scene_strip::Lines, tick, roster, views| {
        lines.describe(
            tick,
            Some(0),
            Observed::default(),
            Phase::Monitoring,
            roster,
            views,
        );
        lines.other[0].clone()
    };
    let three = "#8: P4 vs P8+P10";
    let two = "#8: P4 vs P8";
    // Start at an offset real sample lattice and first render late in it.
    assert_eq!(push(&mut lines, 155, 0xfff, view(141, TRIO, TRIO, 3)), three);
    for t in [157, 173, 189] {
        assert_eq!(push(&mut lines, t, 0xfff, view(t, PAIR, TRIO, 3)), three);
    }
    assert_eq!(push(&mut lines, 204, 0xfff, view(189, PAIR, TRIO, 3)), three);
    assert_eq!(push(&mut lines, 205, 0xfff, view(205, PAIR, TRIO, 3)), two);

    for (available, smaller) in [
        (0xfff, view(157, PAIR, PAIR, 3)),
        (0xfff ^ THIRD, view(157, PAIR, TRIO, 3)),
        (0xfff, view(157, PAIR, TRIO, 4)),
    ] {
        push(&mut lines, 141, 0xfff, view(141, TRIO, TRIO, 3));
        assert_eq!(push(&mut lines, 157, available, smaller), two);
        assert_eq!(push(&mut lines, 173, 0xfff, view(173, PAIR, TRIO, 3)), two);
    }
    push(&mut lines, 141, 0xfff, view(141, TRIO, TRIO, 3));
    assert_eq!(push(&mut lines, 173, 0xfff, view(173, PAIR, TRIO, 3)), two);

    // A real concurrent contact using the former third player wins.
    let mut split = view(157, PAIR, TRIO, 3);
    split.alternatives[1] = Some(Scene {
        slot: 9,
        visible: THIRD | 2,
        participants: THIRD | 2,
        since_tick: 125,
        last_seen_tick: 156,
        id: 7,
    });
    push(&mut lines, 141, 0xfff, view(141, TRIO, TRIO, 3));
    assert_eq!(push(&mut lines, 157, 0xfff, split), two);
    assert_eq!(lines.other[1], "#10: P2 vs P10");

    let mut gone = view(157, PAIR, TRIO, 3);
    gone.alternatives[0] = None;
    push(&mut lines, 141, 0xfff, view(141, TRIO, TRIO, 3));
    assert_eq!(push(&mut lines, 157, 0xfff, gone), "-");
    assert_eq!(push(&mut lines, 173, 0xfff, view(173, PAIR, TRIO, 3)), two);
}

#[test]
fn stats_estimate_is_advisory_and_does_not_override_a_cue_or_switch_camera() {
    use crate::dlns::StatsReply;
    assert_eq!(scene_strip::estimate(None), "");
    assert_eq!(
        scene_strip::estimate(Some(StatsReply::Low)),
        "Low pressure (estimate)"
    );
    assert_eq!(
        scene_strip::estimate(Some(StatsReply::Busy)),
        "Busy (estimate)"
    );
    assert_eq!(
        scene_strip::estimate(Some(StatsReply::Unknown)),
        "Estimate unavailable"
    );
    let ready = |phase, lead| {
        stats_coverage(Indication {
            phase,
            usable_lead_s: lead,
        })
    };
    assert!(ready(Phase::Monitoring, Some(19.75)));
    assert!(ready(Phase::ShortWindow, Some(7.)));
    assert!(ready(Phase::Cooldown, Some(10.)));
    for phase in [
        Phase::Warming,
        Phase::Stalled,
        Phase::StaticClock,
        Phase::TooLate,
        Phase::ShortLead,
        Phase::NoTarget,
        Phase::AwaitPov,
        Phase::LostSync,
        Phase::Alerts,
        Phase::ClipEnd,
    ] {
        assert!(!ready(phase, Some(19.75)));
    }
    for lead in [None, Some(6.99), Some(f32::NAN), Some(f32::INFINITY)] {
        assert!(!ready(Phase::Monitoring, lead));
    }
    let mut app = app(Some(3), None);
    let world = app.world_mut();
    let id = world
        .query::<(Entity, &Control)>()
        .iter(world)
        .find(|(_, c)| matches!(c, Control::Stats))
        .unwrap()
        .0;
    assert_eq!(world.get::<Node>(id).unwrap().display, Display::None);
    for (mode, cue, visible) in [
        (Mode::Scenes, None, false), // warming: no verified signal
        (Mode::Scenes, Some((8, 1.25)), false),
        (Mode::Mix, None, false),
    ] {
        app.insert_resource(Desk::for_test(mode, Some(3), cue));
        app.update();
        assert_eq!(
            app.world().get::<Node>(id).unwrap().display == Display::Flex,
            visible
        );
        click(&mut app, id);
        let desk = app.world().resource::<Desk>();
        assert!(desk.mode() == mode);
        assert_eq!(desk.program(), Some(3));
        assert_eq!(desk.cue(), cue);
        assert!(
            app.world()
                .resource::<DeadlockBridge>()
                .switch_notice()
                .is_none()
        );
    }
    app.insert_resource(Desk::for_test(Mode::Scenes, Some(3), None));
    app.world_mut().resource_mut::<Director>().timeline.source = Source::Live;
    app.update();
    assert_eq!(app.world().get::<Node>(id).unwrap().display, Display::None);
}

fn compact_replay() -> App {
    let mut a = app(Some(1), Some((10, 1.25)));
    a.init_resource::<desk_view::View>()
        .add_systems(Update, desk_view::refresh.after(refresh));
    a.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
    a.world_mut().spawn((desk_view::Toolbar, Node::default()));
    a.world_mut().commands().spawn(Node::default()).with_children(|row| {
        desk_view::spawn(row, &TextFont::default());
    });
    a.world_mut().flush();
    a.update();
    a
}

fn desk_key(a: &mut App, key_code: KeyCode, repeat: bool) {
    a.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key: bevy::input::keyboard::Key::Space,
        state: bevy::input::ButtonState::Pressed,
        text: None,
        repeat,
        window: Entity::PLACEHOLDER,
    });
    a.update();
}

#[test]
fn desk_view_preview_cannot_accept_even_a_previously_visible_offer() {
    let mut a = compact_replay();
    desk_key(&mut a, KeyCode::F2, false);
    a.world_mut().insert_resource(Desk::preview_test_desk());
    desk_key(&mut a, KeyCode::Space, false);
    let w = a.world_mut();
    let lines: Vec<_> = w.query::<(&desk_view::Field, &Text)>().iter(w)
        .map(|(_, t)| t.0.as_str()).collect();
    assert!(lines.contains(&"POSSIBLE SWITCH"), "{lines:?}");
    assert!(lines.contains(&"Wait for cue"));
    assert!(lines.iter().any(|s| s.starts_with("#3") && s.ends_with("~3s")));
    assert!(!lines.iter().any(|s| s.contains("SPACE")));
    assert!(status(w).starts_with("Possible #3"));
    assert_eq!(w.resource::<Desk>().program(), Some(1));
    assert!(w.resource::<Desk>().cue().is_none());
    w.resource_mut::<Director>().timeline.shown[2].as_mut().unwrap().hidden = true;
    a.update();
    assert!(!status(a.world_mut()).contains("Possible"));
}

#[test]
fn desk_view_preparation_is_read_only_until_an_action_is_presented() {
    let mut a = compact_replay();
    a.world_mut().insert_resource(Desk::prepared_test_desk());
    desk_key(&mut a, KeyCode::F2, false);
    let w = a.world_mut();
    use desk_view::Field;
    let fields = w.query::<(&Field, &Text)>().iter(w)
        .map(|(f, t)| (*f, t.0.clone())).collect::<Vec<_>>();
    assert!(fields.iter().any(|(f,t)| matches!(f, Field::State) && t == "HOLD REPLAY POV   /   T1"));
    assert!(fields.iter().any(|(f,t)| matches!(f, Field::Action) && t.starts_with("#2")));
    assert!(fields.iter().any(|(f,t)| matches!(f, Field::Aside) && t == "POSSIBLE NEXT POV"));
    assert!(fields.iter().any(|(f,t)| matches!(f, Field::Alternative) && t.starts_with("#3") && t.ends_with("in 6s")));
    assert!(!fields.iter().any(|(_,t)| t.contains("SPACE") || t.contains("FIGHT")));
    assert!(status(w).starts_with("SIM #2: hold T1 | Possible #3"));
    desk_key(&mut a, KeyCode::Space, false);
    assert_eq!(a.world().resource::<Desk>().program(), Some(1));
    assert!(a.world().resource::<Desk>().cue().is_none());
}

#[test]
fn desk_view_shows_one_local_take_and_returns_to_setup() {
    let mut a = compact_replay();
    desk_key(&mut a, KeyCode::Space, false);
    assert_eq!(a.world().resource::<Desk>().program(), Some(1));
    desk_key(&mut a, KeyCode::F2, false);
    {
        let w = a.world_mut();
        assert_eq!(w.query_filtered::<&Node, With<desk_view::Toolbar>>().single(w).unwrap().display, Display::None);
        assert_eq!(w.query_filtered::<&Node, With<desk_view::Panel>>().single(w).unwrap().display, Display::Flex);
        let lines: Vec<_> = w.query::<(&desk_view::Field, &Text)>().iter(w)
            .map(|(_, t)| t.0.as_str()).collect();
        assert!(lines.contains(&"SPACE TO SWITCH"), "{lines:?}");
        assert!(lines.iter().any(|t| t.starts_with("#11") && t.ends_with("1.2s")), "{lines:?}");
    }
    desk_key(&mut a, KeyCode::Tab, false);
    assert!(a.world().resource::<InputFocus>().0.is_none());
    desk_key(&mut a, KeyCode::Space, true);
    assert_eq!(a.world().resource::<Desk>().program(), Some(1));
    desk_key(&mut a, KeyCode::Space, false);
    assert_eq!(a.world().resource::<Desk>().program(), Some(10));
    assert!(a.world().resource::<Desk>().cue().is_none());
    assert!(a.world().resource::<DeadlockBridge>().switch_notice().is_none());
    desk_key(&mut a, KeyCode::Escape, false);
    assert!(!a.world().resource::<desk_view::View>().open);
}

#[test]
fn desk_view_space_rejects_unseen_stale_hidden_changed_or_live_targets() {
    let mut a = compact_replay();
    desk_key(&mut a, KeyCode::F2, false);
    for fault in 0..7 {
        let w = a.world_mut();
        w.insert_resource(Desk::for_test(Mode::Mix, Some(1), Some((10, 1.))));
        let mut d = w.resource_mut::<Director>();
        d.timeline.source = Source::Demo;
        d.timeline.roster_valid = true;
        d.timeline.shown[10].as_mut().unwrap().hidden = false;
        d.timeline.shown[10].as_mut().unwrap().controller_index = 20;
        w.resource_mut::<InputFocus>().0 = None;
        w.query::<&mut Window>().single_mut(w).unwrap().focused = true;
        w.resource_mut::<desk_view::View>().open = true;
        a.update();
        let w = a.world_mut();
        match fault {
            0 => w.resource_mut::<Director>().timeline.roster_valid = false,
            1 => w.resource_mut::<Director>().timeline.shown[10].as_mut().unwrap().hidden = true,
            2 => w.resource_mut::<Director>().timeline.shown[10].as_mut().unwrap().controller_index += 1,
            3 => w.query::<&mut Window>().single_mut(w).unwrap().focused = false,
            4 => w.insert_resource(Desk::for_test(Mode::Mix, Some(1), Some((2, 1.)))),
            5 => {
                let field = w.query_filtered::<Entity, With<MatchField>>().single(w).unwrap();
                w.resource_mut::<InputFocus>().0 = Some(field);
            }
            _ => w.resource_mut::<Director>().timeline.source = Source::Live,
        }
        desk_key(&mut a, KeyCode::Space, false);
        assert_eq!(a.world().resource::<Desk>().program(), Some(1), "fault {fault}");
        assert!(a.world().resource::<DeadlockBridge>().switch_notice().is_none());
    }
    assert!(!a.world().resource::<desk_view::View>().open);
}

