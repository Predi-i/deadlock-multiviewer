use super::*;
use crate::{
    cameras,
    director::Director,
    perf::{PerformanceSettings, TileCadence},
};
use bevy::{a11y::AccessibilityNode, render::render_resource::Extent3d, ui::FocusPolicy};

#[derive(Component)]
pub(super) struct GridBanks;

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    desk: Option<Res<crate::dlns::Desk>>,
    trial: Option<Res<live_scenes::Trial>>,
    #[cfg(windows)] picker: Option<Res<super::replay_picker::Picker>>,
    perf: Res<PerformanceSettings>,
    mut search: ResMut<input::Search>,
    mut fps_input: ResMut<input::FpsInput>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
) {
    commands.spawn((
        Camera2d,
        bevy::ui::IsDefaultUiCamera,
        bevy::camera::visibility::RenderLayers::layer(31),
    ));
    let (atlas, focus) = cameras::spawn(
        &mut commands,
        &mut images,
        director.preview_distance,
        director.focus,
    );
    let regular = TextFont::default().with_font(assets.load("fonts/Barlow-Regular.ttf"));
    let semibold = TextFont::default().with_font(assets.load("fonts/Barlow-SemiBold.ttf"));
    if let Some(id) = director.active_match {
        search.value = id.to_string();
        search.caret = search.value.len();
        search.relay = director.active_relay.clone();
    }
    fps_input.sync_from_cap(perf.fps_cap);
    #[cfg(windows)]
    let show_picker = picker.is_some();
    #[cfg(not(windows))]
    let show_picker = false;
    let rehearsal_ui = desk.is_some() || show_picker;

    commands
        .spawn((
            Node {
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(14)),
                row_gap: px(12),
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|root| {
            if trial.is_some() && !director.focus { live_scenes::spawn(root, &semibold); }
            if rehearsal_ui && !director.focus {
                desk_view::spawn(root, &semibold);
            }
            root.spawn((desk_view::Toolbar, Node {
                align_items: AlignItems::FlexStart,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(16),
                ..default()
            }))
            .with_children(|header| {
                let mut title = accesskit::Node::new(accesskit::Role::Heading);
                title.set_level(1);
                title.set_label(crate::APP_NAME);
                header.spawn((
                    rehearsal::Control::Title,
                    text(crate::APP_NAME, &semibold, 26., TEXT),
                    AccessibilityNode(title),
                ));
                if rehearsal_ui && !director.focus {
                    rehearsal::controls(header, &semibold);
                }
                header
                    .spawn(Node {
                        align_items: AlignItems::FlexStart,
                        column_gap: px(10),
                        ..default()
                    })
                    .with_children(|controls| {
                        if !director.focus {
                            cadence_presets(controls, &regular, perf.cadence);
                        }
                        fps_limiter(controls, &regular, perf.fps_cap);
                        match_search(controls, &regular);
                        #[cfg(windows)]
                        if show_picker && !director.focus {
                            super::replay_picker::button(controls, &regular);
                        }
                    });
            });

            #[cfg(windows)]
            if show_picker && !director.focus {
                super::replay_picker::panel(root, &regular);
                super::source_start::spawn(root, &regular);
            }

            if director.focus {
                root.spawn(Node {
                    width: percent(100),
                    align_items: AlignItems::Center,
                    flex_direction: FlexDirection::Column,
                    ..default()
                })
                .with_children(|audit| {
                    camera_tile(
                        audit,
                        director.selected,
                        focus,
                        None,
                        &semibold,
                        false,
                        Node {
                            max_width: px(1152),
                            aspect_ratio: Some(16. / 9.),
                            ..default()
                        },
                    );
                });
                return;
            }

            root.spawn((GridBanks, Node {
                flex_grow: 1.,
                min_height: px(0),
                column_gap: px(16),
                ..default()
            }))
            .with_children(|banks| {
                for team in 0..2 {
                    banks
                        .spawn(Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(8),
                            ..default()
                        })
                        .with_children(|bank| {
                            let name = ["Hidden King", "Archmother"][team];
                            let mut heading = accesskit::Node::new(accesskit::Role::Heading);
                            heading.set_level(2);
                            heading.set_label(name);
                            bank.spawn((
                                text(name, &semibold, 20., TEXT),
                                AccessibilityNode(heading),
                            ));
                            if rehearsal_ui {
                                rehearsal::context_strip(bank, &semibold, team == 0);
                            }
                            bank.spawn((
                                CameraGrid,
                                Node {
                                    display: Display::Grid,
                                    flex_grow: 1.,
                                    min_height: px(0),
                                    grid_template_columns: RepeatedGridTrack::flex(2, 1.),
                                    grid_template_rows: RepeatedGridTrack::flex(3, 1.),
                                    row_gap: px(6),
                                    column_gap: px(6),
                                    ..default()
                                },
                            ))
                            .with_children(|cells| {
                                for i in 0..6 {
                                    let slot = team * 6 + i;
                                    let col = (slot as u32 % cameras::ATLAS_COLS) as f32
                                        * cameras::ATLAS_TILE_W as f32;
                                    let row = (slot as u32 / cameras::ATLAS_COLS) as f32
                                        * cameras::ATLAS_TILE_H as f32;
                                    let tile_rect = Some(Rect::from_corners(
                                        Vec2::new(col, row),
                                        Vec2::new(
                                            col + cameras::ATLAS_TILE_W as f32,
                                            row + cameras::ATLAS_TILE_H as f32,
                                        ),
                                    ));
                                    camera_tile(
                                        cells,
                                        slot,
                                        atlas.clone(),
                                        tile_rect,
                                        &semibold,
                                        rehearsal_ui,
                                        Node {
                                            height: percent(100),
                                            ..default()
                                        },
                                    );
                                }
                            });
                        });
                }
            });
        });
}

fn cadence_presets(
    header: &mut ChildSpawnerCommands,
    regular: &TextFont,
    initial: TileCadence,
) {
    header
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(5),
            ..default()
        })
        .with_children(|group| {
            group
                .spawn((
                    Node {
                        height: px(36),
                        padding: UiRect::all(px(3)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        align_items: AlignItems::Center,
                        column_gap: px(3),
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|bar| {
                    for preset in TileCadence::ALL {
                        let active = preset == initial;
                        let mut a11y = accesskit::Node::new(accesskit::Role::Button);
                        a11y.set_label(preset.label());
                        bar.spawn((
                            CadencePreset(preset),
                            Interaction::None,
                            AccessibilityNode(a11y),
                            Node {
                                height: percent(100),
                                padding: UiRect::horizontal(px(9)),
                                border_radius: BorderRadius::all(px(3)),
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BackgroundColor(if active { ACTIVE_CHIP } else { Color::NONE }),
                        ))
                        .with_children(|btn| {
                            btn.spawn((
                                FocusPolicy::Pass,
                                text(
                                    preset.label(),
                                    regular,
                                    14.,
                                    if active { TEXT } else { MUTED },
                                ),
                            ));
                        });
                    }
                });
            group.spawn((
                CadenceStatus,
                Text::new(format!("Tiles · {}", initial.subtitle())),
                regular.clone().with_font_size(14.),
                TextColor(MUTED),
            ));
        });
}

fn fps_limiter(header: &mut ChildSpawnerCommands, regular: &TextFont, initial_cap: Option<u32>) {
    let mut field = accesskit::Node::new(accesskit::Role::TextInput);
    field.set_label("FPS limit");
    field.set_description("Type a frame rate limit (10-1000) or 0 for uncapped, then press Enter.");
    let initial_text = initial_cap.map_or_else(|| "0".to_owned(), |c| c.to_string());
    header
        .spawn(Node {
            width: px(124),
            flex_direction: FlexDirection::Column,
            row_gap: px(5),
            ..default()
        })
        .with_children(|limiter| {
            limiter
                .spawn((
                    FpsField,
                    Interaction::None,
                    AccessibilityNode(field),
                    Node {
                        height: px(36),
                        padding: UiRect::horizontal(px(10)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: px(8),
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|field| {
                    field.spawn((FocusPolicy::Pass, text("FPS", regular, 15., MUTED)));
                    field.spawn((
                        FocusPolicy::Pass,
                        FpsValue,
                        text(&initial_text, regular, 16., TEXT),
                    ));
                });
            limiter.spawn((
                FpsStatus,
                Text::new("0 = uncapped"),
                regular.clone().with_font_size(14.),
                TextColor(MUTED),
            ));
        });
}

fn match_search(header: &mut ChildSpawnerCommands, regular: &TextFont) {
    let mut field = accesskit::Node::new(accesskit::Role::SearchInput);
    field.set_label("Match ID");
    field.set_description("Type a match ID or paste a Valve SourceTV link, then press Enter.");
    header
        .spawn(Node {
            width: px(300),
            flex_direction: FlexDirection::Column,
            row_gap: px(5),
            ..default()
        })
        .with_children(|search| {
            search
                .spawn((
                    MatchField,
                    Interaction::None,
                    AccessibilityNode(field),
                    Node {
                        height: px(36),
                        padding: UiRect::horizontal(px(10)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: px(8),
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|field| {
                    field.spawn((FocusPolicy::Pass, text("Match ID", regular, 15., MUTED)));
                    field.spawn((FocusPolicy::Pass, MatchValue, text("", regular, 16., TEXT)));
                });
            let mut status = accesskit::Node::new(accesskit::Role::Status);
            status.set_live(accesskit::Live::Polite);
            status.set_label("Type a match ID or paste a SourceTV link");
            search.spawn((
                MatchStatus,
                AccessibilityNode(status),
                Text::new("Type a match ID or paste a SourceTV link"),
                regular.clone().with_font_size(14.),
                TextColor(MUTED),
            ));
        });
}

fn camera_tile(
    bank: &mut ChildSpawnerCommands,
    slot: usize,
    image: Handle<Image>,
    rect: Option<Rect>,
    font: &TextFont,
    trial: bool,
    mut frame: Node,
) {
    frame.width = percent(100);
    frame.min_width = px(0);
    frame.min_height = px(0);
    frame.border = UiRect::all(px(1));
    frame.border_radius = BorderRadius::all(px(4));
    frame.overflow = Overflow::clip();
    bank.spawn((
        TileFrame(slot),
        Interaction::None,
        frame,
        BackgroundColor(FEED),
        BorderColor::all(EDGE),
    ))
    .with_children(|frame| {
        // The image has its own radius so it stays inside the independently colored frame.
        frame.spawn((
            FocusPolicy::Pass,
            PreviewImage(slot),
            ImageNode {
                image,
                rect,
                ..default()
            },
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: px(1),
                right: px(1),
                top: px(1),
                bottom: px(1),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
        ));
        if trial {
            rehearsal::signal(frame, slot, font);
        }
        // Keep the camera label and player caption above any transient tint.
        frame
            .spawn((
                FocusPolicy::Pass,
                TileOnAir(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(7),
                    top: px(6),
                    padding: UiRect::axes(px(6), px(2)),
                    border_radius: BorderRadius::all(px(2)),
                    ..default()
                },
                BackgroundColor(ON_AIR_BLUE),
            ))
            .with_children(|tag| {
                tag.spawn((
                    FocusPolicy::Pass,
                    rehearsal::Label::Program,
                    text("GAME", font, 12., FEED),
                ));
            });
        frame
            .spawn((
                FocusPolicy::Pass,
                HeroName(slot),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(7),
                    bottom: px(11),
                    padding: UiRect::axes(px(7), px(3)),
                    border_radius: BorderRadius::all(px(2)),
                    ..default()
                },
                Visibility::Hidden,
                BackgroundColor(FEED.with_alpha(0.58)),
            ))
            .with_children(|caption| {
                caption.spawn((
                    FocusPolicy::Pass,
                    text("", font, 16., TEXT),
                    TextShadow {
                        offset: Vec2::ONE,
                        color: Color::BLACK,
                    },
                ));
            });
        // The only advance cue: one amber countdown along the bottom edge.
        frame.spawn((
            FocusPolicy::Pass,
            TileTimerBar(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: px(1),
                bottom: px(1),
                width: percent(0),
                height: px(5),
                ..default()
            },
            BackgroundColor(TAKE_AMBER),
        ));
    });
}

pub(super) fn fit_grids(
    mut grids: Query<(&ComputedNode, &mut Node), (With<CameraGrid>, Changed<ComputedNode>)>,
) {
    for (layout, mut grid) in &mut grids {
        let size = layout.size();
        let columns = if size.x >= size.y * 1.125 && size.y > 0. {
            3
        } else {
            2
        };
        let tracks = RepeatedGridTrack::flex(columns, 1.);
        if grid.grid_template_columns != tracks {
            grid.grid_template_columns = tracks;
            grid.grid_template_rows = RepeatedGridTrack::flex(6 / columns, 1.);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fit_targets(
    director: Res<Director>,
    mut perf: ResMut<PerformanceSettings>,
    mut last_cadence: Local<Option<crate::perf::TileCadence>>,
    mut grid_atlas: Option<ResMut<cameras::GridAtlasTarget>>,
    mut previews: Query<(Ref<ComputedNode>, &PreviewImage, &mut ImageNode)>,
    mut cameras: Query<(&cameras::Preview, &mut bevy::camera::RenderTarget, &mut Projection)>,
    mut images: ResMut<Assets<Image>>,
) {
    if director.focus {
        return;
    }
    let cadence_changed = *last_cadence != Some(perf.cadence);
    *last_cadence = Some(perf.cadence);
    let max_tile = perf.cadence.max_tile_size();
    let mut panel_sizes = [None; crate::SLOT_COUNT];
    let mut desired_tile_size: Option<UVec2> = None;
    for (layout, PreviewImage(slot), preview) in &previews {
        if !layout.is_changed() && !cadence_changed {
            continue;
        }
        let size = layout.size();
        if size.min_element() <= 0. {
            continue;
        }
        if preview.rect.is_some() {
            panel_sizes[*slot] = Some(size.round().as_uvec2().max(UVec2::ONE));
            if (perf.tile_pixel_width - size.x).abs() > 1.0 {
                perf.tile_pixel_width = size.x;
                perf.request_full_refresh();
            }
            desired_tile_size = Some(cameras::select_atlas_tile_size_for(size.x, max_tile));
            continue;
        }
        // Keep the existing render pixel budget as the window changes shape.
        let scale = ((cameras::ATLAS_TILE_W as f32 * cameras::ATLAS_TILE_H as f32)
            / (size.x * size.y))
            .sqrt()
            .min(1.);
        let size = ((size * scale / 4.).round() * 4.).max(Vec2::splat(4.));
        let extent = Extent3d {
            width: size.x as u32,
            height: size.y as u32,
            depth_or_array_layers: 1,
        };
        if images
            .get(&preview.image)
            .is_some_and(|image| image.texture_descriptor.size != extent)
            && let Some(image) = images.get_mut(&preview.image)
        {
            image.resize(extent);
        }
    }
    let Some(desired_tile) = desired_tile_size else {
        return;
    };
    if let Some(atlas_target) = grid_atlas.as_mut()
        && atlas_target.tile_size != desired_tile
    {
        let extent = Extent3d {
            width: desired_tile.x * cameras::ATLAS_COLS,
            height: desired_tile.y * cameras::ATLAS_ROWS,
            depth_or_array_layers: 1,
        };
        if let Some(image) = images.get_mut(&atlas_target.image) {
            image.resize(extent);
            atlas_target.tile_size = desired_tile;
            for (_, PreviewImage(slot), mut img_node) in &mut previews {
                if img_node.rect.is_some() {
                    let col = (*slot as u32 % cameras::ATLAS_COLS) as f32 * desired_tile.x as f32;
                    let row = (*slot as u32 / cameras::ATLAS_COLS) as f32 * desired_tile.y as f32;
                    img_node.rect = Some(Rect::from_corners(
                        Vec2::new(col, row),
                        Vec2::new(col + desired_tile.x as f32, row + desired_tile.y as f32),
                    ));
                }
            }
            perf.request_full_refresh();
        }
    }
    for (preview, mut target, mut projection) in &mut cameras {
        if let Some(panel) = preview.slot.and_then(|slot| panel_sizes[slot])
            && let bevy::camera::RenderTarget::None { size } = target.as_mut()
            && *size != panel
        {
            *size = panel;
            // Bevy recomputes from the target in PostUpdate but doesn't detect None resizes.
            projection.set_changed();
            perf.request_full_refresh();
        }
    }
}

pub(super) fn text(value: &str, font: &TextFont, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        font.clone().with_font_size(size),
        TextColor(color),
        TextLayout::new_with_no_wrap(),
    )
}

#[cfg(all(test, windows))]
mod logical_widths;

#[cfg(test)]
mod replay_grid;

#[cfg(test)]
mod preview_aspect {
    use super::*;
    use bevy::{
        render::{camera::camera_system, texture::ManualTextureViews},
        window::{PrimaryWindow, WindowCreated, WindowResized, WindowScaleFactorChanged},
    };

    fn check(focus: bool, cadence: TileCadence) {
        let mut director = Director::new(default(), vec![], None);
        director.focus = focus;
        let mut app = App::new();
        app.insert_resource(director)
            .insert_resource(PerformanceSettings::new(None, cadence))
            .init_resource::<Assets<Image>>()
            .init_resource::<ManualTextureViews>()
            .add_message::<AssetEvent<Image>>()
            .add_message::<WindowCreated>()
            .add_message::<WindowResized>()
            .add_message::<WindowScaleFactorChanged>()
            .add_systems(
                Startup,
                move |mut cmd: Commands, mut images: ResMut<Assets<Image>>| {
                    cameras::spawn(&mut cmd, &mut images, 95., focus);
                },
            )
            .add_systems(PostStartup, camera_system)
            .add_systems(Update, fit_targets)
            .add_systems(PostUpdate, camera_system);

        let world = app.world_mut();
        let mut window = Window::default();
        window.resolution.set_physical_resolution(1920, 1080);
        let window = world.spawn((window, PrimaryWindow)).id();
        let panel = world
            .spawn((
                PreviewImage(0),
                ImageNode {
                    rect: (!focus).then_some(Rect::default()),
                    ..default()
                },
            ))
            .id();
        app.update(); // Layout isn't available at startup.

        for (frame, height) in [300., 240., 240.].into_iter().enumerate() {
            let world = app.world_mut();
            if frame == 2 {
                world
                    .get_mut::<Window>(window)
                    .unwrap()
                    .resolution
                    .set_physical_resolution(1280, 1024);
                world.write_message(WindowResized {
                    window,
                    width: 1280.,
                    height: 1024.,
                });
            } else {
                world.get_mut::<ComputedNode>(panel).unwrap().size = Vec2::new(320., height);
            }
            app.update();

            let world = app.world_mut();
            let (_, camera, projection) = world
                .query::<(&cameras::Preview, &Camera, &Projection)>()
                .iter(world)
                .find(|(preview, _, _)| preview.slot == (!focus).then_some(0))
                .unwrap();
            let clip = projection.get_clip_from_view();
            assert_eq!(camera.clip_from_view(), clip);
            let pixels = if focus {
                Vec2::new(1280., 720.)
            } else {
                Vec2::new(320., height)
            };
            // Same depth and world length must cover equal pixels after atlas -> panel scaling.
            let project = |p| clip.project_point3(p).truncate() * pixels * 0.5;
            let center = Vec3::new(0., 0., -5.);
            let x = project(center + Vec3::X).distance(project(center));
            let y = project(center + Vec3::Y).distance(project(center));
            assert!(
                (x - y).abs() < 0.001,
                "{cadence:?} frame {frame}: X={x}px Y={y}px"
            );
        }
    }

    #[test]
    fn grid_low() {
        check(false, TileCadence::Low);
    }

    #[test]
    fn grid_full() {
        check(false, TileCadence::Full);
    }

    #[test]
    fn focus_uses_image() {
        check(true, TileCadence::Full);
    }
}
