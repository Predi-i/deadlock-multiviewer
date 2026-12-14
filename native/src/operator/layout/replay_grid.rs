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
