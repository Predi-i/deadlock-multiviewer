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
            commands
                .spawn(Node::default())
                .with_children(|header| controls(header, &TextFont::default()));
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
        .spawn((Label::Program, Text::new("LIVE")))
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
    assert_eq!(status(world), "#11 Player11 1.3s");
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
fn all_four_modes_are_session_local_and_need_manual_selection() {
    let mut app = app(None, None);
    for mode in [Mode::Window, Mode::Muted, Mode::Alerts, Mode::Mix] {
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
