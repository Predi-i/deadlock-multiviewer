//! Original 32cef34 Multiviewer UI layout:
//! - Familiar header (`Deadlock Multiviewer`, Radar/Phone/.dem chips, Cadence, FPS, Match ID)
//! - `Hidden King` (left) & `Archmother` (right) headings with adaptive `fit_grids` (`2x3` / `3x2`)
//! - Clean tiles in IDLE (no empty HP slivers or clutter), calm Spotlight UX when a cue fires.

use super::*;
use crate::{
    cameras,
    director::Director,
    perf::{PerformanceSettings, TileCadence},
};
use bevy::{a11y::AccessibilityNode, render::render_resource::Extent3d, ui::FocusPolicy};

#[derive(Component)]
pub(super) struct GridBanks;

#[allow(clippy::too_many_arguments)]
pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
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
            // === Original Header Bar ===
            root.spawn(Node {
                align_items: AlignItems::FlexStart,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(16),
                flex_shrink: 0.,
                ..default()
            })
            .with_children(|header| {
                let mut title = accesskit::Node::new(accesskit::Role::Heading);
                title.set_level(1);
                title.set_label(crate::APP_NAME);
                header.spawn((
                    text(crate::APP_NAME, &semibold, 26., TEXT),
                    AccessibilityNode(title),
                ));

                header
                    .spawn(Node {
                        align_items: AlignItems::FlexStart,
                        column_gap: px(10),
                        ..default()
                    })
                    .with_children(|controls| {
                        if !director.focus {
                            radar_tools(controls, &regular);
                            cadence_presets(controls, &regular, perf.cadence);
                        }
                        fps_limiter(controls, &regular, perf.fps_cap);
                        match_search(controls, &regular);
                    });
            });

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
                        Node {
                            max_width: px(1152),
                            aspect_ratio: Some(16. / 9.),
                            ..default()
                        },
                    );
                });
                return;
            }

            // === Original Two Team Banks: Hidden King & Archmother ===
            root.spawn((
                GridBanks,
                Node {
                    flex_grow: 1.,
                    min_height: px(0),
                    column_gap: px(16),
                    ..default()
                },
            ))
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

fn radar_tools(header: &mut ChildSpawnerCommands, regular: &TextFont) {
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
                    tool_chip(bar, RadarModeButton, HudLabel::RadarMode, "Radar: Balanced", regular, true);
                    tool_chip(bar, PhoneButton, HudLabel::Phone, "Phone", regular, false);
                    #[cfg(windows)]
                    bar.spawn((
                        OpenDemoButton,
                        Interaction::None,
                        Node {
                            height: percent(100),
                            padding: UiRect::horizontal(px(9)),
                            border_radius: BorderRadius::all(px(3)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                    ))
                    .with_children(|btn| {
                        btn.spawn((FocusPolicy::Pass, text(".dem", regular, 14., MUTED)));
                    });
                    demo_tool_chip(bar, DemoPauseButton, HudLabel::DemoPause, "Pause", regular);
                    demo_tool_chip(bar, DemoSpeedButton, HudLabel::DemoSpeed, "1x", regular);
                    bar.spawn((
                        DemoStopButton,
                        DemoControlChip,
                        Interaction::None,
                        Node {
                            display: Display::None,
                            height: percent(100),
                            padding: UiRect::horizontal(px(8)),
                            border_radius: BorderRadius::all(px(3)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                    ))
                    .with_children(|btn| {
                        btn.spawn((FocusPolicy::Pass, text("Stop", regular, 14., STATUS_WARN)));
                    });
                });

            group
                .spawn((
                    ToolsStatusButton,
                    Interaction::None,
                    Node {
                        align_items: AlignItems::Center,
                        ..default()
                    },
                ))
                .with_children(|st| {
                    st.spawn((
                        FocusPolicy::Pass,
                        HudLabel::ToolsStatus,
                        Text::new("Bridge: Offline"),
                        regular.clone().with_font_size(14.),
                        TextColor(MUTED),
                    ));
                });
        });
}

fn tool_chip(
    bar: &mut ChildSpawnerCommands,
    marker: impl Component,
    label: HudLabel,
    initial: &str,
    regular: &TextFont,
    active: bool,
) {
    bar.spawn((
        marker,
        Interaction::None,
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
            label,
            text(initial, regular, 14., if active { TEXT } else { MUTED }),
        ));
    });
}

fn demo_tool_chip(
    bar: &mut ChildSpawnerCommands,
    marker: impl Component,
    label: HudLabel,
    initial: &str,
    regular: &TextFont,
) {
    bar.spawn((
        marker,
        DemoControlChip,
        Interaction::None,
        Node {
            display: Display::None,
            height: percent(100),
            padding: UiRect::horizontal(px(8)),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(Color::NONE),
    ))
    .with_children(|btn| {
        btn.spawn((FocusPolicy::Pass, label, text(initial, regular, 14., MUTED)));
    });
}

fn cadence_presets(header: &mut ChildSpawnerCommands, regular: &TextFont, initial: TileCadence) {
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
                                text(preset.label(), regular, 14., if active { TEXT } else { MUTED }),
                            ));
                        });
                    }
                });
            group.spawn((
                HudLabel::CadenceStatus,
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
                        HudLabel::FpsValue,
                        text(&initial_text, regular, 16., TEXT),
                    ));
                });
            limiter.spawn((
                HudLabel::FpsStatus,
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
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|field| {
                    field.spawn((FocusPolicy::Pass, text("Match ID", regular, 15., MUTED)));
                    field.spawn((
                        FocusPolicy::Pass,
                        HudLabel::MatchValue,
                        text("", regular, 16., TEXT),
                    ));
                });
            let mut status = accesskit::Node::new(accesskit::Role::Status);
            status.set_live(accesskit::Live::Polite);
            status.set_label(hud::NO_SOURCE_STATUS);
            search.spawn((
                HudLabel::MatchStatus,
                AccessibilityNode(status),
                Text::new(hud::NO_SOURCE_STATUS),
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
    mut frame: Node,
) {
    frame.width = percent(100);
    frame.min_width = px(0);
    frame.min_height = px(0);
    // Fixed 2px border so 3D viewports never shift or re-trigger `fit_targets` when a cue appears.
    frame.border = UiRect::all(px(2));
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
                left: px(0),
                right: px(0),
                top: px(0),
                bottom: px(0),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
        ));
        // Selective dimming scrim (0% in IDLE, 34% HeadsUp, 58% Prime/Active, 56% dead)
        frame.spawn((
            FocusPolicy::Pass,
            TileScrim(slot),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                bottom: px(0),
                ..default()
            },
            BackgroundColor(Color::srgba_u8(8, 10, 14, 0)),
        ));
        // Zero-jitter absolute inner border ring (3px LIVE cyan, 4px HeadsUp amber, 6px Prime gold + bloom flash)
        frame.spawn((
            FocusPolicy::Pass,
            TileCueRing(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                bottom: px(0),
                border: UiRect::all(px(6)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BorderColor::all(CUE_PRIME),
            BackgroundColor(Color::NONE),
        ));
        // Secondary inner luminous halo shown during Prime/Active for instant peripheral detection
        frame.spawn((
            FocusPolicy::Pass,
            TileCueInnerGlow(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: px(6),
                right: px(6),
                top: px(6),
                bottom: px(6),
                border: UiRect::all(px(3)),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            BorderColor::all(CUE_GLOW_INNER),
        ));
        // Top-left LIVE badge (current Deadlock spectator POV)
        frame
            .spawn((
                FocusPolicy::Pass,
                TileOnAir(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(10),
                    top: px(10),
                    padding: UiRect::axes(px(8), px(3)),
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
                BackgroundColor(ON_AIR_BLUE),
            ))
            .with_children(|tag| {
                tag.spawn((FocusPolicy::Pass, text("LIVE", font, 13., FEED)));
            });
        // Top-right high-contrast broadcast cue pill (BOSS · SPACE, 1v1 · SPACE, GANK, KILL, TEAM, URN)
        frame
            .spawn((
                FocusPolicy::Pass,
                TileCueBadge(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    right: px(10),
                    top: px(10),
                    padding: UiRect::axes(px(10), px(4)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                BorderColor::all(Color::srgba_u8(12, 13, 16, 220)),
                BackgroundColor(CUE_PRIME),
            ))
            .with_children(|badge| {
                badge.spawn((FocusPolicy::Pass, TileCueText(slot), text("", font, 15., FEED)));
            });
        // Top-right amber beacon for simultaneous secondary fight
        frame.spawn((
            FocusPolicy::Pass,
            TileSecondaryDot(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                right: px(10),
                top: px(10),
                width: px(12),
                height: px(12),
                border: UiRect::all(px(2)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BorderColor::all(Color::srgba_u8(16, 17, 19, 230)),
            BackgroundColor(CUE_AMBER),
        ));
        // Original bottom-left Hero Name caption (hidden when tile is empty!)
        frame
            .spawn((
                FocusPolicy::Pass,
                HeroCaption(slot),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(10),
                    bottom: px(15),
                    padding: UiRect::axes(px(7), px(3)),
                    border_radius: BorderRadius::all(px(2)),
                    ..default()
                },
                Visibility::Hidden,
                BackgroundColor(FEED.with_alpha(0.62)),
            ))
            .with_children(|caption| {
                caption.spawn((
                    FocusPolicy::Pass,
                    HeroName(slot),
                    text("", font, 16., TEXT),
                    TextShadow {
                        offset: Vec2::ONE,
                        color: Color::BLACK,
                    },
                ));
            });
        // High-visibility bottom spatial progress bar (0%->65% HeadsUp, 65%->100% Prime, 100% Active)
        frame
            .spawn((
                FocusPolicy::Pass,
                TileTimerTrack(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    right: px(0),
                    bottom: px(0),
                    height: px(9),
                    ..default()
                },
                BackgroundColor(Color::srgba_u8(10, 11, 14, 210)),
            ))
            .with_children(|track| {
                track.spawn((
                    FocusPolicy::Pass,
                    TileTimerBar(slot),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(1),
                        bottom: px(0),
                        width: percent(0),
                        ..default()
                    },
                    BackgroundColor(CUE_PRIME),
                ));
            });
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
