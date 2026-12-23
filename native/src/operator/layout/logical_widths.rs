//! Numerical CPU probes; no renderer, Winit, client, capture or network.
//! Synthetic text/strokes in the production setup tree. Not a test of cue eligibility.
use super::*;
use crate::{operator::replay_picker as picker, scene::map::MidtownReady};
use bevy::{
    app::{HierarchyPropagatePlugin, PropagateSet, SubApp, TaskPoolOptions, TaskPoolPlugin},
    asset::AssetPlugin,
    camera::RenderTargetInfo,
    input_focus::InputFocus,
    text::{ComputedTextBlock, TextLayoutInfo, TextPlugin, detect_text_needs_rerender},
    ui::{
        CalculatedClip, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, IsDefaultUiCamera,
        UiGlobalTransform, UiScale, ui_layout_system,
        ui_surface::UiSurface,
        update::{propagate_ui_target_cameras, update_clipping_system},
        widget::{measure_text_system, text_system},
    },
    window::PrimaryWindow,
};
use rehearsal::{Control, Label as Tag};
use std::time::{Duration, Instant};

fn mount(focus: bool) -> App {
    // The donor only supplies a normally initialized SceneWarmup and never runs.
    let mut donor = App::new();
    donor.insert_sub_app(bevy::render::RenderApp, SubApp::new());
    warmup::register(&mut donor, Instant::now(), false);
    let warmup_state = donor
        .world_mut()
        .remove_resource::<warmup::SceneWarmup>()
        .unwrap();
    drop(donor);

    let mut director = Director::new(default(), vec![], None);
    director.focus = focus;
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin {
            task_pool_options: TaskPoolOptions::with_num_threads(1),
        },
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
            watch_for_changes_override: Some(false),
            ..default()
        },
        TextPlugin,
        HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
        HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
    ))
    .init_resource::<UiScale>()
    .init_resource::<UiSurface>()
    .init_resource::<Assets<Image>>()
    .init_resource::<Assets<TextureAtlasLayout>>()
    .init_resource::<InputFocus>()
    .init_resource::<input::Search>()
    .init_resource::<input::FpsInput>()
    .init_resource::<picker::Picker>()
    .insert_resource(MidtownReady::ready_for_camera_test())
    .insert_resource(warmup_state)
    .insert_resource(Fixture {
        sim: None,
        border: [1.; crate::SLOT_COUNT],
    })
    .insert_resource(PerformanceSettings::new(Some(1000), TileCadence::Balanced))
    .insert_resource(director)
    .add_systems(Startup, setup)
    .add_systems(
        PostStartup,
        |mut q: Query<&mut Camera, With<IsDefaultUiCamera>>| {
            q.single_mut().unwrap().computed.target_info = Some(RenderTargetInfo {
                physical_size: UVec2::new(1280, 720),
                scale_factor: 1.,
            });
        },
    )
    .add_systems(Update, (hud::refresh, captions, fit_grids).chain())
    .add_systems(
        PostUpdate,
        (
            propagate_ui_target_cameras,
            detect_text_needs_rerender::<Text>,
            measure_text_system,
            ui_layout_system,
            text_system,
            update_clipping_system,
        )
            .chain(),
    )
    .configure_sets(
        PostUpdate,
        (
            PropagateSet::<ComputedUiTargetCamera>::default()
                .after(propagate_ui_target_cameras)
                .before(measure_text_system),
            PropagateSet::<ComputedUiRenderTargetInfo>::default()
                .after(propagate_ui_target_cameras)
                .before(measure_text_system),
        ),
    );
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    app.finish();
    app.cleanup();
    app.update();
    size(&mut app, 1280, 720, 1.);
    let start = Instant::now();
    loop {
        app.update();
        let world = app.world_mut();
        let mut q = world.query::<&TextFont>();
        let fonts = world.resource::<Assets<Font>>();
        if q.iter(world).next().is_some() && q.iter(world).all(|f| fonts.get(&f.font).is_some()) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Barlow faces failed to load"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    app
}

#[derive(Resource)]
struct Fixture {
    sim: Option<usize>,
    border: [f32; crate::SLOT_COUNT],
}

fn captions(
    active: Res<Fixture>,
    mut actors: Query<(&HeroName, &Children, &mut Visibility)>,
    mut text: Query<&mut Text>,
    mut badges: Query<(&TileOnAir, &mut Visibility), Without<HeroName>>,
    mut frames: Query<(&TileFrame, &mut Node)>,
) {
    // The empty HUD must not undo the active fixture on subsequent updates.
    for (frame, mut node) in &mut frames {
        let border = UiRect::all(px(active.border[frame.0]));
        if node.border != border {
            node.border = border;
        }
    }
    for (tile, mut visibility) in &mut badges {
        visibility.set_if_neq(if active.sim == Some(tile.0) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    if active.sim.is_none() {
        return;
    }
    for (actor, children, mut visible) in &mut actors {
        visible.set_if_neq(Visibility::Inherited);
        if let Some(&label) = children.first() {
            let value = match actor.0 {
                9 => "Deadman Danny",
                10 => "Holliday",
                _ => "Infernus",
            };
            text.get_mut(label).unwrap().set_if_neq(Text::new(value));
        }
    }
}

fn size(app: &mut App, width: u32, height: u32, scale: f32) {
    let world = app.world_mut();
    let pixels = (Vec2::new(width as f32, height as f32) * scale)
        .round()
        .as_uvec2();
    let mut window = world
        .query_filtered::<&mut Window, With<PrimaryWindow>>()
        .single_mut(world)
        .unwrap();
    window.resolution.set_scale_factor_override(Some(scale));
    window
        .resolution
        .set_physical_resolution(pixels.x, pixels.y);
    let mut camera = world
        .query_filtered::<&mut Camera, With<IsDefaultUiCamera>>()
        .single_mut(world)
        .unwrap();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: pixels,
        scale_factor: scale,
    });
}

const LONG_ID: &str = "18446744073709551615";
const STATIC: &str = "SIM #10 | Game clock still | Try later start";
const CUE: &str = "#10 Deadman Dan | Decide: <0.1s";
const END: &str = "SIM #10 | Clip ending";
const SHORT: &str = "SIM #10 | Lead too short";
const LOST: &str = "SIM #10 | Clock out of sync";
const ESTIMATE: &str = "SIM #10 | Lead 19.75s | Monitoring";
const NORMAL: &str = "SIM #10 | Lead 18.88s | Short window";
const ORDINARY: &str = "Press Play replay to start | 00:12 - 01:31 | SIM #12 PlayerOne\n141230379.dem | Total 42:27 | Ticks 769-5888 | Double-click a camera to switch locally.";
const LONG: &str = "Press Play replay to start | 00:12 - 01:31 | SIM #12 Мультипросмотр №12\nШирокая тестовая запись.dem | Total 99:59 | Ticks 111111-116230 | Preset | Double-click a camera to switch locally.";

fn scenario(world: &mut World, status: &str, panel: &str, id: &str, narrow: bool) {
    let match_id = world
        .query_filtered::<Entity, With<MatchField>>()
        .single(world)
        .unwrap();
    world.resource_mut::<InputFocus>().0 = (!id.is_empty()).then_some(match_id);
    let mut search = world.resource_mut::<input::Search>();
    search.value = id.to_owned();
    search.caret = id.len();
    search.error = Some(if id.is_empty() {
        "Type a match ID or paste a SourceTV link"
    } else {
        "Press Enter to open"
    });
    let display = |on| if on { Display::Flex } else { Display::None };
    let sim = !status.is_empty();
    let cue = status == CUE;
    let mut fixture = world.resource_mut::<Fixture>();
    fixture.sim = sim.then_some(if cue { 10 } else { 9 });
    fixture.border.fill(1.);
    if let Some(slot) = fixture.sim {
        fixture.border[slot] = 2.;
    }
    let scenes = sim && status != STATIC;
    let context_valid = scenes && status != LOST;
    let reply = status == ESTIMATE;
    for (c, mut node) in world.query::<(&Control, &mut Node)>().iter_mut(world) {
        let on = match c {
            Control::Title => !sim,
            Control::Panel | Control::Number(_) => sim,
            Control::ScenePanel => scenes,
            Control::OtherPanel => scenes && !reply,
            Control::Stats => status == NORMAL,
            Control::StatsMessage => reply,
            Control::Skip => cue,
            _ => continue,
        };
        node.display = display(on);
    }
    for (label, mut text) in world.query::<(&Tag, &mut Text)>().iter_mut(world) {
        text.0 = match label {
            Tag::Status => status.to_owned(),
            Tag::Program => "SIM".into(),
            Tag::Number { slot: 9, .. } if cue => "Decide: <0.1s  #10".into(),
            Tag::Number { plain, .. } => plain.clone(),
            Tag::Current if !context_valid => "No confirmed view".into(),
            Tag::Other(_) if !context_valid => "-".into(),
            Tag::Current => {
                let slot = if cue { 11 } else { 10 };
                if narrow {
                    format!("SIM #{slot}  |  Selected 8888s  |  Hits: P4vP8,{slot}")
                } else {
                    format!("SIM #{slot}  |  Selected 8888s  |  Hits: P4 vs P8+P{slot}")
                }
            }
            Tag::Other(0) => {
                let slot = if cue { 10 } else { 11 };
                if narrow {
                    format!("#{slot} P2vP7,{slot}")
                } else {
                    format!("#{slot}: P2 vs P7+P{slot}")
                }
            }
            Tag::Other(_) => if narrow {
                "#12 P3vP9,12"
            } else {
                "#12: P3 vs P9+P12"
            }
            .into(),
            Tag::Reply => if reply { "Low pressure (estimate)" } else { "" }.into(),
        };
    }
    for mut n in world
        .query_filtered::<&mut Node, With<picker::MixPanel>>()
        .iter_mut(world)
    {
        n.display = display(!panel.is_empty());
    }
    for mut text in world
        .query_filtered::<&mut Text, With<picker::MixSummary>>()
        .iter_mut(world)
    {
        text.0 = panel.to_owned();
    }
}

fn bounds(w: &World, e: Entity) -> Rect {
    let size = w.get::<ComputedNode>(e).unwrap().size();
    let center = w.get::<UiGlobalTransform>(e).unwrap().translation;
    Rect::from_center_size(center, size)
}

fn is_below(world: &World, mut e: Entity, ancestor: Entity) -> bool {
    while let Some(p) = world.get::<ChildOf>(e) {
        e = p.parent();
        if e == ancestor {
            return true;
        }
    }
    false
}

fn shown(w: &World, mut e: Entity) -> bool {
    loop {
        if w.get::<Node>(e).is_some_and(|n| n.display == Display::None)
            || w.get::<Visibility>(e) == Some(&Visibility::Hidden)
        {
            return false;
        }
        let Some(link) = w.get::<ChildOf>(e) else {
            return true;
        };
        e = link.parent();
    }
}

fn geometry(w: &mut World, scale: f32, focus: bool, issues: &mut Vec<String>) -> String {
    let mut cells: Vec<_> = w
        .query::<(&PreviewImage, &ComputedNode, &ChildOf)>()
        .iter(w)
        .map(|(p, n, c)| (p.0, n.size(), bounds(w, c.parent()).min.y))
        .collect();
    if focus {
        assert_eq!(cells.len(), 1);
        return format!("Focus panel={:?}", cells[0].1 / scale);
    }
    cells.sort_by_key(|r| r.0);
    assert_eq!(cells.len(), 12);
    let columns: Vec<_> = cells
        .chunks(6)
        .map(|a| a.iter().take_while(|r| (r.2 - a[0].2).abs() <= 1.).count())
        .collect();
    if !matches!(columns.as_slice(), [2, 2] | [3, 3]) {
        issues.push("different bank shapes".into());
    }
    let mut ratios = Vec::new();
    let mut tiers = Vec::new();
    for (_, v, _) in &cells {
        if v.min_element() <= 0. || !v.is_finite() {
            issues.push("empty camera panel".into());
            return "Grid degenerate".into();
        }
        ratios.push(v.x / v.y);
        tiers.push(cameras::select_atlas_tile_size_for(v.x, UVec2::new(640, 400)).x);
    }
    tiers.sort_unstable();
    tiers.dedup();
    ratios.sort_by(f32::total_cmp);
    let v = cells[0].1 / scale;
    format!(
        "cols={columns:?} p1={:.1}x{:.1} aspect={:.3}..{:.3} full={tiers:?}",
        v.x, v.y, ratios[0], ratios[11]
    )
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.intersect(b).size().min_element() > 1.
}
fn beyond(a: Rect, b: Rect) -> Vec2 {
    (a.max - b.max).max(b.min - a.min)
}

fn measure(w: &mut World, screen: Rect, scale: f32, id: &str) -> (f32, f32, Vec<String>) {
    let field = w
        .query_filtered::<Entity, With<MatchField>>()
        .single(w)
        .unwrap();
    let field = bounds(w, field);
    let t = w
        .query_filtered::<&Text, With<MatchValue>>()
        .single(w)
        .unwrap();
    let mut issues = Vec::new();
    if t.0.trim_end_matches('|') != id || (!id.is_empty() && !t.0.ends_with('|')) {
        issues.push("ID changed".into());
    }
    let mut hot: Vec<(Entity, String, Rect)> = Vec::new();
    for (e, children) in w
        .query_filtered::<(Entity, &Children), (With<Interaction>, Without<TileFrame>)>()
        .iter(w)
    {
        if !shown(w, e) {
            continue;
        }
        let name = children
            .first()
            .and_then(|id| w.get::<Text>(*id))
            .map_or("field", |t| t.0.as_str());
        let r = bounds(w, e);
        if r.is_empty() || beyond(r, screen).max_element() > 1. {
            issues.push(format!("hit outside {name}"));
        }
        for (_, prev, other) in &hot {
            if intersects(*other, r) {
                issues.push(format!("hit {name} / {prev}"));
            }
        }
        hot.push((e, name.to_owned(), r));
    }

    // Glyph atlas rectangles, not sampled alpha. Separate clipping from
    // overflow beyond an unclipped parent. Keep one physical pixel tolerance.
    let mut labels: Vec<(String, Vec<Rect>, Rect)> = Vec::new();
    for (e, t, info, block, p) in w
        .query::<(Entity, &Text, &TextLayoutInfo, &ComputedTextBlock, &ChildOf)>()
        .iter(w)
    {
        if t.0.is_empty() || !shown(w, e) {
            continue;
        }
        let name = t.0.chars().take(24).collect::<String>().replace('\n', " ");
        let origin = bounds(w, e).min;
        let cells: Vec<_> = info
            .glyphs
            .iter()
            .map(|g| Rect::from_center_size(origin + g.position, g.size))
            .collect();
        let Some(area) = cells.iter().copied().reduce(|a, b| a.union(b)) else {
            issues.push(format!("empty {name}"));
            continue;
        };
        if block
            .buffer()
            .layout_runs()
            .any(|r| r.glyphs.iter().any(|g| g.glyph_id == 0))
        {
            issues.push(format!("unresolved glyph {name}"));
        }
        let clip = w
            .get::<CalculatedClip>(e)
            .map_or(screen, |c| screen.intersect(c.clip));
        let excess = beyond(area, clip);
        let edge = beyond(area, bounds(w, p.parent())).x;
        if excess.x > 1. {
            issues.push(format!("clipped X {:.1}px {name}", excess.x / scale));
        } else if edge > 1. {
            issues.push(format!("outside parent {:.1}px {name}", edge / scale));
        }
        if excess.y > 1. {
            issues.push(format!("clipped Y {:.1}px {name}", excess.y / scale));
        }
        for (target, label, r) in &hot {
            if intersects(area, *r)
                && !is_below(w, e, *target)
                && cells.iter().any(|c| intersects(*r, *c))
            {
                issues.push(format!("cells {name} cover hit {label}"));
            }
        }
        for (other, bs, b) in &labels {
            if intersects(*b, area) && cells.iter().any(|a| bs.iter().any(|r| intersects(*a, *r))) {
                issues.push(format!("cells {name} / {other}"));
            }
        }
        labels.push((name, cells, area));
    }
    assert!(labels.len() >= 6, "no usable Barlow layout");
    issues.sort();
    issues.dedup();
    (field.min.x / scale, field.width() / scale, issues)
}

#[test]
#[ignore = "CPU-only Barlow and production first-run layout; no window or GPU"]
fn first_run_source_paths_fit_on_screen_before_and_after_game_bridge() {
    use crate::{bridge::DeadlockBridge, operator::source_start};
    let mut app = mount(false);
    app.insert_resource(DeadlockBridge::disconnected_for_test())
        .add_systems(Update, source_start::refresh);
    for (width, height, dpi) in [(960, 540, 1.), (1280, 720, 1.), (1280, 720, 1.25)] {
        size(&mut app, width, height, dpi);
        for count in [0, 1] {
            app.world_mut().resource_mut::<DeadlockBridge>().client_count = count;
            for _ in 0..4 { app.update(); }
            let w = app.world_mut();
            let card = w.query_filtered::<Entity, With<source_start::StartCard>>().single(w).unwrap();
            assert!(shown(w,card));
            let container = bounds(w,card);
            let screen = Rect::new(0.,0.,width as f32 * dpi,height as f32 * dpi);
            let mut lines = 0;
            for (e,t,info,block) in w.query::<(Entity,&Text,&TextLayoutInfo,&ComputedTextBlock)>().iter(w) {
                if !is_below(w,e,card) { continue; }
                assert!(shown(w,e));
                let origin = bounds(w,e).min;
                let glyphs = info.glyphs.iter().map(|g| Rect::from_center_size(origin+g.position,g.size))
                    .reduce(|a,b|a.union(b)).expect("visible start copy must have actual shaped glyphs");
                assert!(beyond(glyphs,container).max_element() <= 1. && beyond(glyphs,screen).max_element() <= 1.,
                        "{width} {height} {dpi}: {:?} exceeds {:?}; {}", glyphs,container,t.0);
                assert!(block.buffer().layout_runs().all(|r| r.glyphs.iter().all(|g|g.glyph_id != 0)));
                lines += 1;
            }
            assert_eq!(lines, 2);
        }
    }
}

#[test]
#[ignore = "CPU-only Barlow and production Bevy layout audit; run separately"]
fn operator_logical_widths() {
    examine(&[
        (850, 550, 1.),
        (850, 550, 1.25),
        (1000, 620, 1.),
        (1024, 640, 1.),
        (1024, 640, 1.5),
        (1280, 720, 1.),
        (1920, 1080, 1.),
    ]);
}

fn examine(sizes: &[(u32, u32, f32)]) {
    let mut seen = 0;
    let mut warnings = 0;
    for focus in [false, true] {
        let mut app = mount(focus);
        for &(w, h, dpi) in sizes {
            size(&mut app, w, h, dpi);
            let mut reference = None;
            let cases = [
                ("landing", "", "", ""),
                ("id-focus", "", "", LONG_ID),
                ("picker", "", ORDINARY, ""),
                ("picker-ru", "", LONG, LONG_ID),
                ("short-window", NORMAL, "", ""),
                ("estimate", ESTIMATE, "", ""),
                ("skip", CUE, "", ""),
                ("end", END, "", ""),
                ("no-coverage", SHORT, "", ""),
                ("out-of-sync", LOST, "", ""),
                ("game-still", STATIC, "", ""),
                ("skip-id", CUE, "", LONG_ID),
                ("sim-picker", NORMAL, LONG, LONG_ID),
                ("skip-picker", CUE, LONG, LONG_ID),
            ];
            for (name, status, panel, id) in cases {
                if focus && (!status.is_empty() || !panel.is_empty()) {
                    continue;
                }
                scenario(app.world_mut(), status, panel, id, w < 1000);
                for _ in 0..3 {
                    app.update();
                }
                let screen = Rect::new(0., 0., w as f32 * dpi, h as f32 * dpi);
                let (x, width, mut issues) = measure(app.world_mut(), screen, dpi, id);
                let grid = geometry(app.world_mut(), dpi, focus, &mut issues);
                if name == "short-window" {
                    reference = Some(x);
                }
                if let Some(baseline) = reference
                    && status == CUE
                    && id.is_empty()
                    && (x - baseline).abs() > 1.
                {
                    issues.push(format!("field shifted {:.1}px on Skip", x - baseline));
                }
                seen += 1;
                warnings += usize::from(!issues.is_empty());
                println!(
                    "D11 {w}x{h}@{dpi} focus={focus} {name} MatchX={x:.1} MatchW={width:.1} {grid} issues={issues:?}"
                );
            }
        }
    }
    assert_eq!(seen, sizes.len() * 16);
    println!(
        "D11 {warnings}/{seen} states with a text/field signal; inspect classification before changing layout"
    );
}

#[test]
#[ignore = "CPU-only integration: real UI strokes and shared tile allocation"]
fn operator_logical_widths_bank_atlas() {
    let mut app = mount(false);
    scenario(app.world_mut(), "", "", "", false);
    let full = TileCadence::Full;
    let cap = full.max_tile_size();
    // setup already created all twelve previews and the shared atlas.
    // Keep only its description. No image content or render pass is needed.
    let world = app.world_mut();
    let handle = world.resource::<cameras::GridAtlasTarget>().image.clone();
    world
        .resource_mut::<Assets<Image>>()
        .get_mut(&handle)
        .unwrap()
        .data = None;
    app.insert_resource(PerformanceSettings::new(Some(60), full))
        .add_systems(Update, fit_targets.after(fit_grids));

    // 0/1 same logical width. 0/2 same physical width with different logical
    // padding. Remaining sweeps cross physical 320/321 and 384/385 seams.
    let mut base = Vec::new();
    let (mut jumps, mut wrong, mut seams) = (0, 0, 0);
    for (w, h, dpi) in [
        (1360, 900, 1.),
        (1360, 900, 1.25),
        (1088, 720, 1.25),
        (1352, 900, 1.),
        (1353, 900, 1.),
        (1354, 900, 1.),
        (1355, 900, 1.),
        (1356, 900, 1.),
        (1608, 900, 1.),
        (1609, 900, 1.),
        (1610, 900, 1.),
        (1612, 900, 1.),
    ] {
        size(&mut app, w, h, dpi);
        let mut previous = None;
        let (mut wide, mut small) = (0, 11);
        for case in [
            "base",
            "one-game",
            "one-alert",
            "restored",
            "narrow-alert",
            "narrow-normal",
            "all-thick",
        ] {
            let mut f = app.world_mut().resource_mut::<Fixture>();
            f.border.fill(1.);
            match case {
                "one-game" => f.border[wide] = 2.,
                "one-alert" => f.border[wide] = 4.,
                "narrow-alert" => f.border[small] = 4.,
                "all-thick" => f.border.fill(2.),
                _ => {}
            }
            for _ in 0..3 {
                app.update();
            }
            let world = app.world_mut();
            let mut x = [0; crate::SLOT_COUNT];
            for (p, n) in world.query::<(&PreviewImage, &ComputedNode)>().iter(world) {
                x[p.0] = n.size().x.round() as u32;
            }
            let hi = *x.iter().max().unwrap();
            let lo = *x.iter().min().unwrap();
            assert!(lo > 0, "missing preview in {case}");
            let actual = world.resource::<cameras::GridAtlasTarget>().tile_size.x;
            let tier = |x: u32| cameras::select_atlas_tile_size_for(x as f32, cap).x;
            let expected = tier(hi);
            let image = world.resource::<Assets<Image>>().get(&handle).unwrap();
            assert!(image.data.is_none());
            assert_eq!(
                image.texture_descriptor.size.width,
                actual * cameras::ATLAS_COLS
            );
            if case == "base" {
                wide = x.iter().position(|v| *v == hi).unwrap();
                small = x.iter().rposition(|v| *v == lo).unwrap();
                seams += usize::from(hi - lo == 1 && tier(lo) != expected);
                base.push((hi, expected));
            }
            let jump = previous.is_some_and(|(a, b)| a != actual && b == expected);
            previous = Some((actual, expected));
            jumps += usize::from(jump);
            wrong += usize::from(actual != expected);
            println!(
                "D11 bank {w}x{h}@{dpi} {case} widths={x:?} tier={actual} widest_tier={expected} jump={jump}"
            );
        }
    }
    let dpi_ok = (base[0].0 as f32 * 1.25 - base[1].0 as f32).abs() < 2.;
    let padding_matters = base[0].1 != base[2].1;
    println!(
        "D11 bank scale={dpi_ok} padding={padding_matters} seams={seams} mismatches={wrong} jumps={jumps}"
    );
}

#[path = "live_glance_probe.rs"]
mod live_glance_probe;

#[test]
#[ignore = "CPU-only Barlow and production status geometry; no window or GPU"]
fn source_status_line_fits_without_a_second_row() {
    let mut app = mount(false);
    for (width, height, dpi) in [(938, 570, 1.), (1280, 720, 1.), (1280, 720, 1.25)] {
        size(&mut app, width, height, dpi);
        for copy in [
            hud::NO_SOURCE_STATUS,
            "SIM · Preparing replay views",
            "SIM · Double-click a view",
            "Feed lost · Click Match ID, then Enter",
            "Live feed · Multiple clients",
            "Live feed · Game camera unconfirmed",
            "Live feed · Clock paused or out of sync",
            "Live feed · Waiting for match ID",
            "Live feed · Game camera #12",
        ] {
            // Paint wording in the shipped status control. Proof of source
            // identity and actual Windows interaction are independent gates.
            app.world_mut().resource_mut::<input::Search>().error = Some(copy);
            for _ in 0..4 {
                app.update();
            }
            let w = app.world_mut();
            let (entity, t, info, block) = w.query_filtered::<
                (Entity, &Text, &TextLayoutInfo, &ComputedTextBlock), With<MatchStatus>
            >().single(w).unwrap();
            assert_eq!(t.0, copy);
            assert!(shown(w, entity));
            assert_eq!(block.buffer().layout_runs().count(), 1, "{width} {height} {dpi}: {copy}");
            let origin = bounds(w, entity).min;
            let glyphs = info.glyphs.iter().map(|g| Rect::from_center_size(origin + g.position, g.size))
                .reduce(|a, b| a.union(b)).expect("visible match status must have shaped glyphs");
            let screen = Rect::new(0., 0., width as f32 * dpi, height as f32 * dpi);
            let parent = w.get::<ChildOf>(entity).unwrap().parent();
            assert!(beyond(glyphs, bounds(w, parent)).max_element() <= 1.
                && beyond(glyphs, screen).max_element() <= 1., "{width} {height} {dpi}: {copy}");
            assert!(block.buffer().layout_runs().all(|r| r.glyphs.iter().all(|g| g.glyph_id != 0)));
        }
    }
}
