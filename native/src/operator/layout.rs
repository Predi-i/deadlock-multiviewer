//! Dark Cockpit Spotlight layout: 30 px top bar + 12 static 3D camera tiles
//! arranged as two 2x3 team banks (left: Hidden King #1..#6, right: Archmother #7..#12)
//! giving optimal ~4:3 tile aspect on 16:9 monitors and ~95% screen area for video.

use super::*;
use crate::{
    cameras,
    director::Director,
    perf::{PerformanceSettings, TileCadence},
};
use bevy::{render::render_resource::Extent3d, ui::FocusPolicy};

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    perf: Res<PerformanceSettings>,
    settings: Res<UiSettings>,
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
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|root| {
            // === 30 px Minimal Top Chrome Bar ===
            root.spawn((
                Node {
                    width: percent(100),
                    height: px(32),
                    padding: UiRect::horizontal(px(10)),
                    border: UiRect::bottom(px(1)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: px(12),
                    flex_shrink: 0.,
                    ..default()
                },
                BackgroundColor(TOP_BAR_BG),
                BorderColor::all(CHROME_EDGE),
            ))
            .with_children(|bar| {
                // Left: status dot + LIVE + 18:42 + +21s + compact Match ID input
                bar.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                })
                .with_children(|left| {
                    left.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        ..default()
                    })
                    .with_children(|status| {
                        status.spawn((
                            StatusDot,
                            Node {
                                width: px(8),
                                height: px(8),
                                border_radius: BorderRadius::all(px(4)),
                                ..default()
                            },
                            BackgroundColor(DIM_TEXT),
                        ));
                        status.spawn((HudLabel::Status, text("IDLE", &semibold, 12., MUTED)));
                    });
                    left.spawn((HudLabel::Clock, text("00:00", &semibold, 13., TEXT)));
                    left.spawn((HudLabel::Lead, text("", &regular, 12., DIM_TEXT)));

                    // Compact Match ID / SourceTV URL field
                    left.spawn((
                        MatchField,
                        Interaction::None,
                        Node {
                            width: px(185),
                            height: px(22),
                            padding: UiRect::horizontal(px(7)),
                            border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(3)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            column_gap: px(6),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(CHROME_EDGE),
                        BackgroundColor(BACKGROUND),
                    ))
                    .with_children(|field| {
                        field.spawn((FocusPolicy::Pass, text("ID", &semibold, 11., DIM_TEXT)));
                        field.spawn((FocusPolicy::Pass, HudLabel::MatchValue, text("", &regular, 12., TEXT)));
                    });

                    left.spawn((HudLabel::MatchNotice, text("", &regular, 12., MUTED)));
                });

                // Right: quiet icon-style action chips [Cues] [Phone] [Settings]
                bar.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|right| {
                    bar_chip(right, MuteCueButton, HudLabel::MuteCue, "Cues ON", &semibold);
                    bar_chip(right, PhoneButton, HudLabel::Phone, "Phone", &semibold);
                    right
                        .spawn((
                            SettingsButton,
                            Interaction::None,
                            Node {
                                height: px(22),
                                padding: UiRect::horizontal(px(8)),
                                border: UiRect::all(px(1)),
                                border_radius: BorderRadius::all(px(3)),
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BorderColor::all(CHROME_EDGE),
                            BackgroundColor(Color::NONE),
                        ))
                        .with_children(|btn| {
                            btn.spawn((FocusPolicy::Pass, text("Settings", &semibold, 11., MUTED)));
                        });
                });
            });

            // === Collapsible Settings Drawer (hidden by default) ===
            spawn_settings_drawer(root, &regular, &semibold, perf.cadence, perf.fps_cap, &settings);

            // === Focus view (--focus N CLI debug) ===
            if director.focus {
                root.spawn(Node {
                    width: percent(100),
                    flex_grow: 1.,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::all(px(8)),
                    ..default()
                })
                .with_children(|audit| {
                    camera_tile(
                        audit,
                        director.selected,
                        focus,
                        None,
                        &regular,
                        &semibold,
                        Node {
                            width: percent(100),
                            max_width: px(1280),
                            aspect_ratio: Some(16. / 9.),
                            ..default()
                        },
                    );
                });
                return;
            }

            // === 12 Static 3D Camera Tiles (~95% screen area) ===
            // Left bank: Hidden King (#1..#6, 2x3). Right bank: Archmother (#7..#12, 2x3).
            root.spawn(Node {
                width: percent(100),
                flex_grow: 1.,
                min_height: px(0),
                padding: UiRect::all(px(6)),
                column_gap: px(8),
                ..default()
            })
            .with_children(|banks| {
                for team in 0..2 {
                    let accent = if team == 0 { TEAM_HK } else { TEAM_AM };
                    banks
                        .spawn(Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            height: percent(100),
                            column_gap: px(5),
                            ..default()
                        })
                        .with_children(|bank| {
                            // Subtle 3px team identity bar on outer left edge of each bank
                            bank.spawn((
                                Node {
                                    width: px(3),
                                    height: percent(100),
                                    border_radius: BorderRadius::all(px(2)),
                                    flex_shrink: 0.,
                                    ..default()
                                },
                                BackgroundColor(accent),
                            ));

                            bank.spawn(Node {
                                display: Display::Grid,
                                flex_grow: 1.,
                                min_width: px(0),
                                min_height: px(0),
                                height: percent(100),
                                grid_template_columns: RepeatedGridTrack::flex(2, 1.),
                                grid_template_rows: RepeatedGridTrack::flex(3, 1.),
                                row_gap: px(6),
                                column_gap: px(6),
                                ..default()
                            })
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
                                        &regular,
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

fn bar_chip(
    parent: &mut ChildSpawnerCommands,
    btn_marker: impl Component,
    label_marker: impl Component,
    initial: &str,
    font: &TextFont,
) {
    parent
        .spawn((
            btn_marker,
            Interaction::None,
            Node {
                height: px(22),
                padding: UiRect::horizontal(px(8)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(3)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(CHROME_EDGE),
            BackgroundColor(Color::NONE),
        ))
        .with_children(|btn| {
            btn.spawn((
                FocusPolicy::Pass,
                label_marker,
                text(initial, font, 11., MUTED),
            ));
        });
}

fn spawn_settings_drawer(
    root: &mut ChildSpawnerCommands,
    regular: &TextFont,
    semibold: &TextFont,
    initial_cadence: TileCadence,
    initial_fps: Option<u32>,
    settings: &UiSettings,
) {
    let fps_str = initial_fps.map_or_else(|| "0".to_owned(), |c| c.to_string());
    root.spawn((
        SettingsDrawer,
        Node {
            display: Display::None,
            width: percent(100),
            padding: UiRect::axes(px(12), px(8)),
            border: UiRect::bottom(px(1)),
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            column_gap: px(16),
            row_gap: px(6),
            flex_shrink: 0.,
            ..default()
        },
        BackgroundColor(PANEL_BG),
        BorderColor::all(CHROME_EDGE),
    ))
    .with_children(|drawer| {
        // Group 1: Render cadence + FPS cap
        drawer
            .spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(8),
                ..default()
            })
            .with_children(|g| {
                g.spawn(text("Cadence", semibold, 11., MUTED));
                for preset in TileCadence::ALL {
                    let active = preset == initial_cadence;
                    g.spawn((
                        CadencePreset(preset),
                        Interaction::None,
                        Node {
                            height: px(22),
                            padding: UiRect::horizontal(px(8)),
                            border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(3)),
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BorderColor::all(CHROME_EDGE),
                        BackgroundColor(if active { ACTIVE_CHIP } else { Color::NONE }),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            FocusPolicy::Pass,
                            text(preset.label(), regular, 11., if active { TEXT } else { MUTED }),
                        ));
                    });
                }

                g.spawn((
                    FpsField,
                    Interaction::None,
                    Node {
                        width: px(82),
                        height: px(22),
                        padding: UiRect::horizontal(px(6)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(3)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|f| {
                    f.spawn((FocusPolicy::Pass, text("FPS", regular, 11., DIM_TEXT)));
                    f.spawn((FocusPolicy::Pass, HudLabel::FpsValue, text(&fps_str, regular, 12., TEXT)));
                });
                g.spawn((HudLabel::FpsStatus, text("", regular, 11., DIM_TEXT)));
            });

        // Group 2: Radar mode + UX toggles + Quick .dem test
        drawer
            .spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(8),
                ..default()
            })
            .with_children(|g| {
                bar_chip(
                    g,
                    ToggleRadarModeButton,
                    HudLabel::RadarMode,
                    "Radar: Balanced",
                    semibold,
                );
                bar_chip(
                    g,
                    ToggleTagsButton,
                    HudLabel::Tags,
                    if settings.show_cue_tags { "Tags: ON" } else { "Tags: OFF" },
                    semibold,
                );
                bar_chip(
                    g,
                    ToggleClickButton,
                    HudLabel::Click,
                    if settings.double_click_guard {
                        "Click: Double"
                    } else {
                        "Click: Single"
                    },
                    semibold,
                );
                #[cfg(windows)]
                g.spawn((
                    OpenDemoButton,
                    Interaction::None,
                    Node {
                        height: px(22),
                        padding: UiRect::horizontal(px(8)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(3)),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(ACTIVE_CHIP),
                ))
                .with_children(|btn| {
                    btn.spawn((FocusPolicy::Pass, text("Test .dem…", semibold, 11., TEXT)));
                });
                demo_chip(g, DemoPauseButton, HudLabel::DemoPause, "Pause", semibold);
                demo_chip(g, DemoSpeedButton, HudLabel::DemoSpeed, "1x", semibold);
                g.spawn((
                    DemoStopButton,
                    DemoControlChip,
                    Interaction::None,
                    Node {
                        display: Display::None,
                        height: px(22),
                        padding: UiRect::horizontal(px(8)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(3)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BorderColor::all(CHROME_EDGE),
                    BackgroundColor(Color::NONE),
                ))
                .with_children(|btn| {
                    btn.spawn((FocusPolicy::Pass, text("Stop", semibold, 11., STATUS_WARN)));
                });
            });

        // Group 3: Bridge health + clickable Phone LAN URL
        drawer
            .spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(12),
                ..default()
            })
            .with_children(|g| {
                g.spawn((HudLabel::BridgeHealth, text("Bridge: Offline", regular, 11., MUTED)));
                g.spawn((
                    CopyPhoneUrlButton,
                    Interaction::None,
                    Node {
                        height: px(22),
                        padding: UiRect::horizontal(px(6)),
                        border_radius: BorderRadius::all(px(3)),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        FocusPolicy::Pass,
                        HudLabel::PhoneUrl,
                        text("Phone: Off", regular, 11., DIM_TEXT),
                    ));
                });
                g.spawn(text(
                    "Keys: Space=Jump · RMB/Esc=Dismiss · 1-6/F1-F12=Slot",
                    regular,
                    11.,
                    DIM_TEXT,
                ));
            });
    });
}

fn demo_chip(
    parent: &mut ChildSpawnerCommands,
    btn_marker: impl Component,
    label_marker: HudLabel,
    initial: &str,
    font: &TextFont,
) {
    parent
        .spawn((
            btn_marker,
            DemoControlChip,
            Interaction::None,
            Node {
                display: Display::None,
                height: px(22),
                padding: UiRect::horizontal(px(8)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(3)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(CHROME_EDGE),
            BackgroundColor(Color::NONE),
        ))
        .with_children(|btn| {
            btn.spawn((FocusPolicy::Pass, label_marker, text(initial, font, 11., MUTED)));
        });
}

fn camera_tile(
    bank: &mut ChildSpawnerCommands,
    slot: usize,
    image: Handle<Image>,
    rect: Option<Rect>,
    regular: &TextFont,
    semibold: &TextFont,
    mut frame: Node,
) {
    frame.width = percent(100);
    frame.min_width = px(0);
    frame.min_height = px(0);
    frame.border = UiRect::all(px(3));
    frame.border_radius = BorderRadius::all(px(4));
    frame.overflow = Overflow::clip();
    bank.spawn((
        TileFrame(slot),
        Interaction::None,
        frame,
        BackgroundColor(FEED),
        BorderColor::all(EDGE),
    ))
    .with_children(|tile| {
        // Layer 0: 3D Camera Viewport
        tile.spawn((
            FocusPolicy::Pass,
            PreviewImage(slot),
            ImageNode {
                image,
                rect,
                ..default()
            },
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

        // Layer 1: Selective Dimming Scrim (0% idle/live/cue, 16% HeadsUp, 34% Prime, 58% dead)
        tile.spawn((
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
            BackgroundColor(Color::srgba_u8(6, 8, 12, 0)),
        ));

        // Layer 3: Spatial Progress Clock (bottom edge, ONLY visible on active Primary CUE)
        tile.spawn((
            FocusPolicy::Pass,
            TileProgressTrack(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                bottom: px(0),
                height: px(4),
                ..default()
            },
            BackgroundColor(Color::srgba_u8(0, 0, 0, 120)),
        ))
        .with_children(|track| {
            track.spawn((
                FocusPolicy::Pass,
                TileProgressFill(slot),
                Node {
                    width: percent(0),
                    height: percent(100),
                    ..default()
                },
                BackgroundColor(CUE_AMBER),
            ));
        });

        // Layer 4a: Top-Left Slot Number (#1..#12 ALWAYS visible!)
        tile.spawn((
            FocusPolicy::Pass,
            TileSlotPill(slot),
            Node {
                position_type: PositionType::Absolute,
                left: px(6),
                top: px(6),
                padding: UiRect::axes(px(6), px(2)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BackgroundColor(Color::srgba_u8(11, 14, 20, 200)),
        ))
        .with_children(|pill| {
            pill.spawn((
                FocusPolicy::Pass,
                TileSlotText(slot),
                text(&format!("{}", slot + 1), semibold, 15., TEXT),
            ));
        });

        // Layer 4b: Top-Right Micro-Badge (ONLY on LIVE or Primary CUE)
        tile.spawn((
            FocusPolicy::Pass,
            TileRightBadge(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                right: px(6),
                top: px(6),
                padding: UiRect::axes(px(7), px(2)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BackgroundColor(CUE_AMBER),
            BorderColor::all(Color::NONE),
        ))
        .with_children(|badge| {
            badge.spawn((
                FocusPolicy::Pass,
                TileRightText(slot),
                text("", semibold, 11., TOP_BAR_BG),
            ));
        });

        // Layer 4c: Top-Right Secondary Dot (quiet amber dot for simultaneous secondary fight)
        tile.spawn((
            FocusPolicy::Pass,
            TileSecondaryDot(slot),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                right: px(8),
                top: px(8),
                width: px(7),
                height: px(7),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(Color::srgba_u8(255, 176, 32, 190)),
        ));

        // Layer 4d: Bottom-Left Hero Name + ultra-thin 2px HP indicator
        tile.spawn((
            FocusPolicy::Pass,
            Node {
                position_type: PositionType::Absolute,
                left: px(7),
                bottom: px(7),
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                padding: UiRect::axes(px(5), px(2)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BackgroundColor(Color::srgba_u8(8, 10, 15, 160)),
        ))
        .with_children(|caption| {
            caption.spawn((
                FocusPolicy::Pass,
                HeroName(slot),
                text("", regular, 12., TEXT_SOFT),
            ));
            // Quiet 2px HP sliver (neutral steel, turns red ONLY below 25% HP)
            caption
                .spawn((
                    FocusPolicy::Pass,
                    Node {
                        width: percent(100),
                        min_width: px(48),
                        height: px(2),
                        ..default()
                    },
                    BackgroundColor(Color::srgba_u8(255, 255, 255, 24)),
                ))
                .with_children(|hp_bg| {
                    hp_bg.spawn((
                        FocusPolicy::Pass,
                        TileHpFill(slot),
                        Node {
                            width: percent(100),
                            height: percent(100),
                            ..default()
                        },
                        BackgroundColor(HP_NEUTRAL),
                    ));
                });
        });
    });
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
