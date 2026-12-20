//! Layout-only, independent from cue eligibility. Uses actual production nodes, Barlow,
//! Bevy computed clipping and shape geometry, no screenshots/game/client/display.
use super::*;
use crate::operator::live_scenes::{self, Glance};

#[test]
#[ignore = "CPU-only real Bevy production Live header text/layout"]
fn live_header_fixed_glance_fields_fit() {
    let mut app = mount(false);
    let world = app.world_mut();
    let bank = world
        .query_filtered::<&ChildOf, With<GridBanks>>()
        .single(world)
        .unwrap()
        .parent();
    let font = TextFont::default().with_font(
        world
            .resource::<AssetServer>()
            .load("fonts/Barlow-SemiBold.ttf"),
    );
    world.commands().entity(bank).with_children(|c| live_scenes::spawn(c, &font));
    world.flush();
    let panel = world
        .query_filtered::<Entity, With<live_scenes::Panel>>()
        .single(world)
        .unwrap();
    world.entity_mut(panel).get_mut::<Node>().unwrap().display = Display::Flex;
    for (width, height, dpi) in [
        (850, 550, 1.),
        (850, 550, 1.25),
        (1024, 640, 1.5),
        (1280, 720, 1.),
        (1920, 1080, 1.),
    ] {
        size(&mut app, width, height, dpi);
        let mut anchors = None;
        for (now, phase, advice) in [
            ("#1 Bebop", "ADVICE", "No switch suggested"),
            (
                "#12 Deadman Danny",
                "POSSIBLE / NO CUT",
                "#11 The Doorman   ~19s",
            ),
            (
                "#12 Deadman Danny",
                "HOLD GUARDIAN / POSSIBLE NEXT",
                "#11 Deadman Danny   in 19s",
            ),
            (
                "#12 Deadman Danny",
                "OPTIONAL SWITCH NOW   |   LOG OFF",
                "#11 Deadman Danny   <0.1s left",
            ),
            (
                "Unconfirmed",
                "VERIFY MATCH / DOUBLE-CLICK A TILE TO SWITCH IN GAME   |   LOG OFF",
                "Match 18446744073709551615   #12 Deadman Danny",
            ),
            (
                "Unconfirmed",
                "STATUS   |   LOG OFF",
                "Clock paused or out of sync",
            ),
        ] {
            let w = app.world_mut();
            for (role, mut text) in w.query::<(&Glance, &mut Text)>().iter_mut(w) {
                text.0 = match role {
                    Glance::Camera => now,
                    Glance::Phase => phase,
                    Glance::Advice => advice,
                }
                .into();
            }
            for _ in 0..4 {
                app.update();
            }
            let w = app.world_mut();
            let outer = bounds(w, panel);
            let mut origins = [Vec2::ZERO; 2];
            let mut roles = 0;
            for (e, role, t, info, block, parent) in w
                .query::<(
                    Entity,
                    &Glance,
                    &Text,
                    &TextLayoutInfo,
                    &ComputedTextBlock,
                    &ChildOf,
                )>()
                .iter(w)
            {
                assert!(shown(w, e));
                let origin = bounds(w, e).min;
                let glyphs = info
                    .glyphs
                    .iter()
                    .map(|g| Rect::from_center_size(origin + g.position, g.size))
                    .reduce(|a, b| a.union(b))
                    .expect("visible glance label shaped");
                for container in [
                    outer,
                    bounds(w, parent.parent()),
                    Rect::new(0., 0., width as f32 * dpi, height as f32 * dpi),
                ] {
                    assert!(
                        beyond(glyphs, container).max_element() <= 1.1,
                        "{width} {height} {dpi} {glyphs:?} outside {container:?}: {}",
                        t.0
                    );
                }
                assert!(
                    block
                        .buffer()
                        .layout_runs()
                        .all(|r| r.glyphs.iter().all(|g| g.glyph_id != 0))
                );
                match role {
                    Glance::Camera => origins[0] = origin,
                    Glance::Advice => origins[1] = origin,
                    _ => {}
                }
                roles += 1;
            }
            assert_eq!(roles, 3);
            // Slots and names vary, but the camera/action fields never change role or position.
            assert!(origins[1].x > origins[0].x + 170. * dpi);
            if let Some(prev) = anchors {
                assert_eq!(origins, prev, "unstable fields at {width} {dpi}");
            }
            anchors = Some(origins);
        }
    }
}
