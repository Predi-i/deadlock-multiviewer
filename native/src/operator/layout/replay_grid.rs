//! The normal probe validates the planner. Here also exercise the clock, loop,
//! actual tile components and desk controls, without creating a GPU window.
use super::*;
use crate::{
    camera_clip::CameraClip,
    dlns::{self, Desk},
};
use std::{fs::File, io::BufReader, path::PathBuf};

#[test]
#[ignore = "requires DLNS_TEST_REPLAY, camera profiles and collision cache"]
fn mix_apac_grid() -> anyhow::Result<()> {
    let path = PathBuf::from(std::env::var("DLNS_TEST_REPLAY")?);
    let mut opts = dlns::Options::default();
    for (flag, value) in [
        ("--dlns-window", "19361:24481"),
        ("--dlns-mode", "mix"),
        ("--dlns-pov", "10"),
    ] {
        opts.parse(flag, Some(value.into()))?;
    }
    let (frames, config) = opts.load(Some(&path))?;
    let mut reader = BufReader::new(File::open("assets/cache/dl_midtown/collision.bin")?);
    let clip =
        CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut reader)?);
    let desk = Desk::new(config, &frames, &clip)?;
    drop(clip);
    let mut app = App::new();
    app.init_resource::<Time>()
        .insert_resource(Director::new(default(), frames, None))
        .insert_resource(desk)
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn(Node::default()).with_children(|root| {
                let font = TextFont::default();
                rehearsal::controls(root, &font);
                for i in 0..crate::SLOT_COUNT {
                    camera_tile(root, i, default(), None, &font, true, Node::default());
                }
            });
        })
        .add_systems(
            Update,
            (dlns::update, hud::refresh_tiles, rehearsal::refresh).chain(),
        );
    let mut runs: [Vec<(i32, usize, usize)>; 2] = Default::default();
    let mut lap = 0;
    let mut previous = 0;
    let mut active = None;
    // 32 simulated render frames/s, two complete loops, never accept.
    for _ in 0..5200 {
        app.world_mut()
            .resource_mut::<Director>()
            .timeline
            .advance(1. / 32., true);
        app.update();
        let w = app.world_mut();
        let tick = w.resource::<Director>().timeline.last_tick.unwrap();
        if tick < previous {
            lap += 1;
            if lap == 2 {
                break;
            }
        }
        previous = tick;
        let desk = w.resource::<Desk>();
        assert_eq!(desk.program(), Some(9));
        let cue = desk.cue().map(|(slot, _)| slot);
        for (tile, node) in w.query::<(&TileFrame, &Node)>().iter(w) {
            let width = if tile.0 == 9 { 2 } else { 1 };
            assert_eq!(node.border, UiRect::all(px(width)), "tile size at {tick}");
        }
        let mut signals = 0;
        for (s, node, color, vis, bg, focus) in w
            .query::<(
                &rehearsal::Signal,
                &Node,
                &BorderColor,
                &Visibility,
                &BackgroundColor,
                &FocusPolicy,
            )>()
            .iter(w)
        {
            signals += 1;
            assert_eq!(
                *vis == Visibility::Inherited,
                cue == Some(s.0),
                "rim at {tick}"
            );
            assert_eq!(node.border, UiRect::all(px(7)));
            assert_eq!(*color, BorderColor::all(rehearsal::SIGNAL_GOLD));
            assert_eq!(*focus, FocusPolicy::Pass);
            if cue == Some(s.0) {
                let age = runs[lap]
                    .last()
                    .filter(|_| active == cue)
                    .map_or(0, |r| r.2);
                assert_eq!(bg.0.alpha() > 0., age < 15, "pulse age {age}");
            }
        }
        assert_eq!(signals, 12);
        let mut bars = 0;
        for (bar, node) in w.query::<(&rehearsal::ResponseBar, &Node)>().iter(w) {
            bars += 1;
            if cue == Some(bar.0) {
                let left = w.resource::<Desk>().cue().unwrap().1;
                assert_eq!(node.width, percent(50. * left), "timer at {tick}");
            }
        }
        assert_eq!(bars, 12);
        let skip = w
            .query::<(&rehearsal::Control, &Node)>()
            .iter(w)
            .find(|(ctrl, _)| matches!(ctrl, rehearsal::Control::Skip))
            .unwrap()
            .1
            .display;
        assert_eq!(skip == Display::Flex, cue.is_some(), "Skip at {tick}");
        if let Some(slot) = cue {
            let line = &w
                .query::<(&rehearsal::Label, &Text)>()
                .iter(w)
                .find(|(label, _)| matches!(label, rehearsal::Label::Status))
                .unwrap()
                .1
                .0;
            assert!(line.starts_with(&format!("#{} ", slot + 1)), "{line}");
            if cue != active {
                runs[lap].push((tick, slot + 1, 0));
            }
            runs[lap].last_mut().unwrap().2 += 1;
        }
        active = cue;
    }
    println!("APAC Mix Grid (tick, slot, 32-Hz frames): {runs:?}");
    assert_eq!(lap, 2);
    assert_eq!(runs[0], runs[1]);
    assert!(runs[0].starts_with(&[(19697, 9, 64), (20865, 3, 64)]));
    Ok(())
}

/// The diagnostic decisions alone do not prove that the operator sees an
/// update. Drive the real ECS controls and inspect only component values:
/// this is neither a GPU benchmark nor a judgement of rendered pixels.
#[cfg(windows)]
#[test]
#[ignore = "local early-lane replay and matching collision geometry"]
fn owner_scenes_grid() -> anyhow::Result<()> {
    use crate::{
        bridge::DeadlockBridge,
        dlns::{Mode, selection::ReplayRange},
        ingest::{DemoReadControl, inspect_local_replay},
    };
    use bevy::{input::keyboard::KeyboardInput, input_focus::InputFocus};
    use rehearsal::{Control, Label};
    use std::time::Duration;

    let path = PathBuf::from(std::env::var("DM_MIX_UNPROFILED_REPLAY")?);
    let collision = PathBuf::from(std::env::var("DM_MIX_COLLISION")?);
    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, File::open(collision)?);
    let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(
        &mut reader,
    )?);
    let guard = DemoReadControl::new(Duration::from_secs(120));
    let info = inspect_local_replay(&path, &guard)?;
    let range = ReplayRange::new(info.first_tick, info.last_tick).unwrap();
    let span = range.default_span();
    let initial = info.players.first().unwrap().slot;
    let (frames, desk) = Desk::open_local(&path, span, range.last, Some(initial), guard, &clip)?;
    drop(clip);
    assert_eq!(desk.mode(), Mode::Mix);
    assert_eq!(desk.program(), Some(initial - 1));
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<input::Search>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_message::<KeyboardInput>()
        .insert_resource(DeadlockBridge::disconnected_for_test())
        .insert_resource(Director::new(default(), frames, None))
        .insert_resource(desk)
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn((MatchField, Interaction::None));
            commands.spawn(Node::default()).with_children(|root| {
                let font = TextFont::default();
                rehearsal::controls(root, &font);
                rehearsal::context_strip(root, &font, true);
                rehearsal::context_strip(root, &font, false);
                for i in 0..crate::SLOT_COUNT {
                    camera_tile(root, i, default(), None, &font, true, Node::default());
                }
            });
        })
        .add_systems(
            Update,
            (input::input, dlns::update, hud::refresh_tiles, rehearsal::refresh).chain(),
        );
    app.world_mut().resource_mut::<Director>().timeline.advance(0., true);
    app.update();
    let button = |w: &mut World, check: fn(&Control) -> bool| {
        w.query::<(Entity, &Control)>().iter(w)
            .find_map(|(id, c)| check(c).then_some(id)).unwrap()
    };
    let select = button(app.world_mut(), |c| matches!(c, Control::Mode(Mode::Scenes)));
    let ask = button(app.world_mut(), |c| matches!(c, Control::Stats));
    let response = button(app.world_mut(), |c| matches!(c, Control::StatsMessage));
    let click = |app: &mut App, id: Entity| {
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        *app.world_mut().get_mut::<Interaction>(id).unwrap() = Interaction::Pressed;
        app.update();
        app.world_mut().insert_resource(ButtonInput::<MouseButton>::default());
        *app.world_mut().get_mut::<Interaction>(id).unwrap() = Interaction::None;
    };
    click(&mut app, select);
    assert_eq!(app.world().resource::<Desk>().mode(), Mode::Scenes);
    let mut counts = [0usize; 6];
    let mut queries = Vec::new();
    let mut steps = 0;
    let mut angle_samples = [0usize; crate::SLOT_COUNT];
    let mut shown = Vec::<(i32, String, Vec<String>)>::new();
    for frame in 0..(span.len() as usize).div_ceil(4) {
        if frame > 0 {
            app.world_mut().resource_mut::<Director>().timeline.advance(1. / 16., true);
            app.update();
        }
        let tick = app.world().resource::<Director>().timeline.last_tick.unwrap();
        assert_eq!(tick, span.start + frame as i32 * 4);
        assert_eq!(app.world().resource::<Desk>().program(), Some(initial - 1));
        if frame % 320 == 160 && app.world().get::<Node>(ask).unwrap().display == Display::Flex {
            click(&mut app, ask);
            let result = app.world().resource::<Desk>().stats_reply().unwrap();
            assert_eq!(app.world().get::<Node>(response).unwrap().display, Display::Flex);
            assert_eq!(app.world().get::<Node>(ask).unwrap().display, Display::None);
            let w = app.world_mut();
            let line = w.query::<(&Label, &Text)>().iter(w)
                .find_map(|(label,t)| matches!(label, Label::Reply).then_some(t.0.clone())).unwrap();
            assert!(!line.is_empty());
            queries.push((tick, result, line));
        }
        if frame % 4 != 0 {
            continue;
        }
        steps += 1;
        let w = app.world_mut();
        let other_visible = w.get::<Node>(response).unwrap().display != Display::Flex;
        let count = w.query::<(&Control, &Node)>().iter(w)
            .filter(|(c, n)| matches!(c, Control::Number(_)) && n.display == Display::Flex)
            .count();
        assert_eq!(count, crate::SLOT_COUNT);
        let mut current = String::new();
        let mut other = Vec::new();
        for (label, text) in w.query::<(&Label,&Text)>().iter(w) {
            match label {
                Label::Current => current.clone_from(&text.0),
                Label::Other(_) if other_visible && text.0.starts_with('#') => {
                    let slot: usize = text.0[1..].split(':').next().unwrap().parse()?;
                    assert!((1..=crate::SLOT_COUNT).contains(&slot) && slot != initial);
                    angle_samples[slot - 1] += 1;
                    other.push(text.0.clone());
                }
                Label::Program => assert_eq!(text.0, "SIM"),
                _ => {}
            }
        }
        other.sort();
        assert!(!current.is_empty() && other.len() <= 2);
        counts[0] += usize::from(current.contains("Hits:"));
        counts[1] += usize::from(current.contains("Contact "));
        counts[2] += usize::from(current.contains("Just closed in"));
        counts[3] += usize::from(!other.is_empty());
        counts[4] += usize::from(current.contains("Solo view"));
        counts[5] += usize::from(current.contains("No confirmed view"));
        if std::env::var_os("DM_MIX_HUD_TRACE").is_some() {
            shown.push((tick, current, other));
        }
    }
    assert!(counts[0] > 0 && counts[3] > 0);
    assert!(!queries.is_empty());
    assert!(app.world().resource::<DeadlockBridge>().switch_notice().is_none());
    if let Some(output) = std::env::var_os("DM_MIX_HUD_TRACE") {
        let writer = std::io::BufWriter::new(File::create_new(output)?);
        serde_json::to_writer(writer, &shown)?;
    }
    println!("Scenes controls: initial #{initial}, 4Hz steps={steps}, hits/recap/approach/other/solo/no_view={counts:?}, angles={angle_samples:?}, stats={queries:?}");
    Ok(())
}
