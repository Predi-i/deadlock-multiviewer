//! Compact broadcast header, team-colored 2x6 camera banks, Spotlight tile overlays,
//! and a clean two-pane desktop Settings dialog (left sidebar + right content pane).

use super::{
    settings::{HotkeyAction, SettingsTab, SoundPreset},
    *,
};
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
        Msaa::Off,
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
                padding: UiRect::axes(px(12), px(8)),
                row_gap: px(8),
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|root| {
            // === Compact Single-Row Broadcast Header ===
            root.spawn(Node {
                height: px(32),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(12),
                flex_shrink: 0.,
                ..default()
            })
            .with_children(|header| {
                // Left: Title + compact live status + optional FPS readout
                header
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(12),
                        min_width: px(0),
                        flex_shrink: 1.,
                        overflow: Overflow::clip_x(),
                        ..default()
                    })
                    .with_children(|left| {
                        left.spawn(Node {
                            align_items: AlignItems::Center,
                            column_gap: px(8),
                            flex_shrink: 0.,
                            ..default()
                        })
                        .with_children(|brand| {
                            brand.spawn((
                                ImageNode::new(assets.load("app-icon.png")),
                                Node {
                                    width: px(20),
                                    height: px(20),
                                    flex_shrink: 0.,
                                    ..default()
                                },
                            ));
                            let mut title = accesskit::Node::new(accesskit::Role::Heading);
                            title.set_level(1);
                            title.set_label(crate::APP_NAME);
                            brand.spawn((
                                text(crate::APP_NAME, &semibold, 19., TEXT),
                                AccessibilityNode(title),
                            ));
                        });
                        left.spawn((
                            HudLabel::HeaderStatus,
                            text("IDLE", &regular, 13., MUTED),
                        ));
                        left.spawn((
                            HudLabel::HeaderFps,
                            Visibility::Hidden,
                            text("", &regular, 13., MUTED),
                        ));
                    });

                // Right: active .dem playback chips (hidden when not in demo) + Match ID + Settings
                header
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(8),
                        flex_shrink: 0.,
                        ..default()
                    })
                    .with_children(|right| {
                        if !director.focus {
                            right
                                .spawn((
                                    DemoControlChip,
                                    Node {
                                        display: Display::None,
                                        height: px(28),
                                        padding: UiRect::all(px(2)),
                                        border: UiRect::all(px(1)),
                                        border_radius: BorderRadius::all(px(4)),
                                        align_items: AlignItems::Center,
                                        column_gap: px(2),
                                        ..default()
                                    },
                                    BorderColor::all(EDGE),
                                    BackgroundColor(PANEL_BG),
                                ))
                                .with_children(|bar| {
                                    small_chip(
                                        bar,
                                        DemoPauseButton,
                                        Some(HudLabel::DemoPause),
                                        "Pause",
                                        &regular,
                                        TEXT,
                                    );
                                    small_chip(
                                        bar,
                                        DemoSpeedButton,
                                        Some(HudLabel::DemoSpeed),
                                        "1x",
                                        &regular,
                                        MUTED,
                                    );
                                    small_chip(
                                        bar,
                                        DemoStopButton,
                                        None,
                                        "Stop",
                                        &regular,
                                        STATUS_WARN,
                                    );
                                });
                        }

                        // One-click Retry chip shown when a live SourceTV stream stops/errors
                        right
                            .spawn((
                                RetryFeedButton,
                                Interaction::None,
                                Node {
                                    display: Display::None,
                                    height: px(28),
                                    padding: UiRect::horizontal(px(10)),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    ..default()
                                },
                                BorderColor::all(Color::srgba_u8(245, 158, 11, 130)),
                                BackgroundColor(Color::srgba_u8(245, 158, 11, 24)),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    FocusPolicy::Pass,
                                    text("Retry", &semibold, 12.5, STATUS_WARN),
                                ));
                            });

                        // Dismissible app update pill (only shown when idle and a newer GitHub Release exists)
                        right
                            .spawn((
                                AppUpdateNoticeGroup,
                                Node {
                                    display: Display::None,
                                    height: px(28),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BorderColor::all(Color::srgba_u8(56, 189, 248, 110)),
                                BackgroundColor(Color::srgba_u8(56, 189, 248, 22)),
                            ))
                            .with_children(|pill| {
                                pill.spawn((
                                    AppUpdateNoticeButton,
                                    Interaction::None,
                                    Node {
                                        height: percent(100),
                                        padding: UiRect::new(px(10), px(6), px(0), px(0)),
                                        align_items: AlignItems::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        HudLabel::AppUpdatePillLabel,
                                        text("Update available", &semibold, 12.5, Color::srgb_u8(186, 230, 253)),
                                    ));
                                });
                                pill.spawn((
                                    AppUpdateDismissButton,
                                    Interaction::None,
                                    Node {
                                        width: px(22),
                                        height: percent(100),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        text("×", &regular, 14., Color::srgb_u8(186, 230, 253)),
                                    ));
                                });
                            });

                        // One-click Bridge / Deadlock-Mod setup pill (auto-hides once installed & mounted)
                        right
                            .spawn((
                                SetupBridgeButton,
                                Interaction::None,
                                Node {
                                    display: Display::None,
                                    height: px(28),
                                    padding: UiRect::horizontal(px(10)),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    ..default()
                                },
                                BorderColor::all(Color::srgba_u8(56, 189, 248, 120)),
                                BackgroundColor(Color::srgba_u8(56, 189, 248, 28)),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    FocusPolicy::Pass,
                                    HudLabel::SetupBridgeLabel,
                                    text("Setup Bridge", &semibold, 12.5, ON_AIR_BLUE),
                                ));
                            });

                        // Dismissible `-condebug` pill shown only when Deadlock bridge is connected
                        // while `console.log` is missing/stale and no match is open.
                        right
                            .spawn((
                                CondebugNoticeGroup,
                                Node {
                                    display: Display::None,
                                    height: px(28),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BorderColor::all(Color::srgba_u8(245, 158, 11, 95)),
                                BackgroundColor(Color::srgba_u8(245, 158, 11, 20)),
                            ))
                            .with_children(|pill| {
                                pill.spawn((
                                    CondebugNoticeButton,
                                    Interaction::None,
                                    Node {
                                        height: percent(100),
                                        padding: UiRect::new(px(10), px(6), px(0), px(0)),
                                        align_items: AlignItems::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        text("Add -condebug", &regular, 12.5, STATUS_WARN),
                                    ));
                                });
                                pill.spawn((
                                    CondebugNoticeDismissButton,
                                    Interaction::None,
                                    Node {
                                        width: px(22),
                                        height: percent(100),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        text("×", &regular, 14., STATUS_WARN),
                                    ));
                                });
                            });

                        // Subtle clickable notice when no hotkeys have been configured yet
                        // (Left-click text opens Hotkeys tab; click × or Right-click to hide)
                        right
                            .spawn((
                                HotkeysNoticeGroup,
                                Node {
                                    display: Display::None,
                                    height: px(28),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BorderColor::all(Color::srgba_u8(245, 158, 11, 95)),
                                BackgroundColor(Color::srgba_u8(245, 158, 11, 20)),
                            ))
                            .with_children(|pill| {
                                pill.spawn((
                                    HotkeysNoticeButton,
                                    Interaction::None,
                                    Node {
                                        height: percent(100),
                                        padding: UiRect::new(px(10), px(6), px(0), px(0)),
                                        align_items: AlignItems::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        text("Set up hotkeys", &regular, 12.5, STATUS_WARN),
                                    ));
                                });
                                pill.spawn((
                                    HotkeysNoticeDismissButton,
                                    Interaction::None,
                                    Node {
                                        width: px(22),
                                        height: percent(100),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        FocusPolicy::Pass,
                                        text("×", &regular, 14., STATUS_WARN),
                                    ));
                                });
                            });

                        // Compact Match ID input
                        let mut field = accesskit::Node::new(accesskit::Role::TextInput);
                        field.set_label("Match ID");
                        right
                            .spawn((
                                MatchField,
                                Interaction::None,
                                AccessibilityNode(field),
                                Node {
                                    width: px(168),
                                    height: px(28),
                                    padding: UiRect::horizontal(px(10)),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    overflow: Overflow::clip_x(),
                                    ..default()
                                },
                                BorderColor::all(EDGE),
                                BackgroundColor(FEED),
                            ))
                            .with_children(|box_node| {
                                box_node.spawn((
                                    FocusPolicy::Pass,
                                    HudLabel::MatchValue,
                                    text("Match ID", &regular, 13., MUTED),
                                ));
                            });

                        // Settings button
                        right
                            .spawn((
                                SettingsOpenButton,
                                Interaction::None,
                                Node {
                                    height: px(28),
                                    padding: UiRect::horizontal(px(12)),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(px(4)),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    ..default()
                                },
                                BorderColor::all(EDGE),
                                BackgroundColor(PANEL_BG),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    FocusPolicy::Pass,
                                    text("Settings", &semibold, 13., TEXT),
                                ));
                            });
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
                spawn_settings_modal(root, &regular, &semibold);
                return;
            }

            // Centered map-loading / first-launch cache progress banner (hidden once Midtown is ready)
            root.spawn((
                MapLoadingBanner,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    left: percent(0),
                    right: percent(0),
                    top: px(46),
                    bottom: px(10),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                ZIndex(40),
            ))
            .with_children(|overlay| {
                overlay
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: px(8),
                            padding: UiRect::axes(px(24), px(18)),
                            border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(8)),
                            ..default()
                        },
                        BorderColor::all(EDGE),
                        BackgroundColor(Color::srgba_u8(20, 22, 26, 238)),
                    ))
                    .with_children(|card| {
                        card.spawn((
                            HudLabel::MapLoadingText,
                            text("Loading Midtown…", &semibold, 15., TEXT),
                        ));
                        card.spawn(text(
                            "Midtown caches from your local Deadlock install automatically on first launch.",
                            &regular,
                            12.5,
                            MUTED,
                        ));
                    });
            });

            // === Two Team Banks: Hidden King (#D4870C) & Archmother (#4E76C4) ===
            root.spawn((
                GridBanks,
                Node {
                    flex_grow: 1.,
                    min_height: px(0),
                    column_gap: px(14),
                    ..default()
                },
            ))
            .with_children(|banks| {
                let team_meta = [
                    ("Hidden King", TEAM_HIDDEN_KING, Color::srgb_u8(245, 206, 148)),
                    ("Archmother", TEAM_ARCHMOTHER, Color::srgb_u8(168, 198, 245)),
                ];
                for (team, (name, bar_col, title_col)) in team_meta.into_iter().enumerate() {
                    banks
                        .spawn(Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            min_height: px(0),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(6),
                            ..default()
                        })
                        .with_children(|bank| {
                            bank.spawn(Node {
                                align_items: AlignItems::Center,
                                column_gap: px(8),
                                ..default()
                            })
                            .with_children(|row| {
                                row.spawn((
                                    Node {
                                        width: px(4),
                                        height: px(16),
                                        border_radius: BorderRadius::all(px(2)),
                                        ..default()
                                    },
                                    BackgroundColor(bar_col),
                                ));
                                let mut heading = accesskit::Node::new(accesskit::Role::Heading);
                                heading.set_level(2);
                                heading.set_label(name);
                                row.spawn((
                                    text(name, &semibold, 16., title_col),
                                    AccessibilityNode(heading),
                                ));
                            });

                            bank.spawn((
                                CameraGrid(team),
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

            // === Two-Pane Desktop Settings Dialog ===
            spawn_settings_modal(root, &regular, &semibold);
        });
}

fn spawn_settings_modal(
    root: &mut ChildSpawnerCommands,
    regular: &TextFont,
    semibold: &TextFont,
) {
    root.spawn((
        SettingsBackdrop,
        Interaction::None,
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            top: px(0),
            bottom: px(0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        ZIndex(100),
        BackgroundColor(Color::srgba_u8(6, 8, 12, 190)),
    ))
    .with_children(|backdrop| {
        backdrop
            .spawn((
                SettingsPanel,
                Interaction::None,
                Node {
                    width: px(760),
                    max_width: percent(94),
                    height: px(536),
                    max_height: percent(92),
                    flex_direction: FlexDirection::Row,
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BorderColor::all(EDGE),
                BackgroundColor(PANEL_BG),
            ))
            .with_children(|panel| {
                // === LEFT SIDEBAR NAVIGATION ===
                panel
                    .spawn((
                        Node {
                            width: px(176),
                            height: percent(100),
                            flex_shrink: 0.,
                            flex_direction: FlexDirection::Column,
                            padding: UiRect::new(px(0), px(0), px(18), px(16)),
                            border: UiRect::right(px(1)),
                            row_gap: px(2),
                            ..default()
                        },
                        BorderColor::all(DIVIDER),
                        BackgroundColor(SIDEBAR_BG),
                    ))
                    .with_children(|nav| {
                        nav.spawn(Node {
                            padding: UiRect::new(px(18), px(12), px(0), px(10)),
                            ..default()
                        })
                        .with_children(|hdr| {
                            hdr.spawn(text("SETTINGS", semibold, 11., SUBTLE));
                        });

                        for tab in SettingsTab::ALL {
                            nav.spawn((
                                SettingsTabButton(tab),
                                Interaction::None,
                                Node {
                                    width: percent(100),
                                    height: px(36),
                                    padding: UiRect::new(px(0), px(14), px(0), px(0)),
                                    align_items: AlignItems::Center,
                                    column_gap: px(14),
                                    ..default()
                                },
                                BackgroundColor(Color::NONE),
                            ))
                            .with_children(|item| {
                                item.spawn((
                                    FocusPolicy::Pass,
                                    SettingsTabRail(tab),
                                    Node {
                                        width: px(2),
                                        height: px(18),
                                        border_radius: BorderRadius::all(px(1)),
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ));
                                item.spawn((
                                    FocusPolicy::Pass,
                                    HudLabel::TabLabel(tab),
                                    text(tab.label(), semibold, 13.5, MUTED),
                                ));
                            });
                        }
                    });

                // === RIGHT CONTENT PANE ===
                panel
                    .spawn(Node {
                        flex_grow: 1.,
                        min_width: px(0),
                        height: percent(100),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::new(px(24), px(24), px(18), px(18)),
                        ..default()
                    })
                    .with_children(|content| {
                        // Top section header + borderless close button
                        content
                            .spawn((
                                Node {
                                    height: px(34),
                                    padding: UiRect::bottom(px(10)),
                                    margin: UiRect::bottom(px(4)),
                                    border: UiRect::bottom(px(1)),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::SpaceBetween,
                                    flex_shrink: 0.,
                                    ..default()
                                },
                                BorderColor::all(DIVIDER),
                            ))
                            .with_children(|top| {
                                top.spawn((
                                    HudLabel::SettingsSectionTitle,
                                    text("General", semibold, 16., TEXT),
                                ));
                                top.spawn((
                                    SettingsCloseButton,
                                    Interaction::None,
                                    Node {
                                        width: px(26),
                                        height: px(26),
                                        border_radius: BorderRadius::all(px(4)),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((FocusPolicy::Pass, text("×", regular, 18., MUTED)));
                                });
                            });

                        // === TAB 1: GENERAL ===
                        content
                            .spawn((
                                SettingsTabBody(SettingsTab::General),
                                Node {
                                    display: Display::Flex,
                                    flex_direction: FlexDirection::Column,
                                    flex_grow: 1.,
                                    ..default()
                                },
                            ))
                            .with_children(|body| {
                                flat_row(
                                    body,
                                    "Deadlock Mod",
                                    None,
                                    Some(HudLabel::ModInstallStatus),
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        ctrl.spawn((
                                            ModInstallButton,
                                            Interaction::None,
                                            Node {
                                                height: px(28),
                                                padding: UiRect::horizontal(px(11)),
                                                border: UiRect::all(px(1)),
                                                border_radius: BorderRadius::all(px(4)),
                                                align_items: AlignItems::Center,
                                                justify_content: JustifyContent::Center,
                                                ..default()
                                            },
                                            BorderColor::all(EDGE),
                                            BackgroundColor(BUTTON_BG),
                                        ))
                                        .with_children(|btn| {
                                            btn.spawn((
                                                FocusPolicy::Pass,
                                                HudLabel::ModInstallBtnLabel,
                                                text("Install", regular, 12.5, TEXT),
                                            ));
                                        });
                                        ctrl.spawn((
                                            ModUninstallButton,
                                            Interaction::None,
                                            Node {
                                                display: Display::None,
                                                height: px(28),
                                                padding: UiRect::horizontal(px(10)),
                                                border: UiRect::all(px(1)),
                                                border_radius: BorderRadius::all(px(4)),
                                                align_items: AlignItems::Center,
                                                justify_content: JustifyContent::Center,
                                                ..default()
                                            },
                                            BorderColor::all(EDGE),
                                            BackgroundColor(BUTTON_BG),
                                        ))
                                        .with_children(|btn| {
                                            btn.spawn((
                                                FocusPolicy::Pass,
                                                text("Remove", regular, 12.5, MUTED),
                                            ));
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Click to Switch",
                                    Some("Switch Deadlock camera on single or double tile click"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(
                                                seg,
                                                TileClickModeButton(false),
                                                "Single",
                                                regular,
                                            );
                                            segment(
                                                seg,
                                                TileClickModeButton(true),
                                                "Double",
                                                regular,
                                            );
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Always on Top",
                                    Some("Keep Multiviewer above other windows"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, AlwaysOnTopButton(false), "Off", regular);
                                            segment(seg, AlwaysOnTopButton(true), "On", regular);
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Auto-Attach (-condebug)",
                                    None,
                                    Some(HudLabel::AutoAttachStatus),
                                    regular,
                                    semibold,
                                    true,
                                    |_| {},
                                );

                                flat_row(
                                    body,
                                    "App Updates",
                                    None,
                                    Some(HudLabel::AppUpdateStatus),
                                    regular,
                                    semibold,
                                    false,
                                    |ctrl| {
                                        ctrl.spawn((
                                            AppUpdateActionButton,
                                            Interaction::None,
                                            Node {
                                                height: px(28),
                                                padding: UiRect::horizontal(px(11)),
                                                border: UiRect::all(px(1)),
                                                border_radius: BorderRadius::all(px(4)),
                                                align_items: AlignItems::Center,
                                                justify_content: JustifyContent::Center,
                                                ..default()
                                            },
                                            BorderColor::all(EDGE),
                                            BackgroundColor(BUTTON_BG),
                                        ))
                                        .with_children(|btn| {
                                            btn.spawn((
                                                FocusPolicy::Pass,
                                                HudLabel::AppUpdateBtnLabel,
                                                text("Check", regular, 12.5, TEXT),
                                            ));
                                        });
                                    },
                                );
                            });

                        // === TAB 2: ALERTS ===
                        content
                            .spawn((
                                SettingsTabBody(SettingsTab::Alerts),
                                Node {
                                    display: Display::None,
                                    flex_direction: FlexDirection::Column,
                                    flex_grow: 1.,
                                    ..default()
                                },
                            ))
                            .with_children(|body| {
                                flat_row(
                                    body,
                                    "Switch Alerts",
                                    Some("Highlight off-camera fights on the camera grid"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, AlertsEnableButton(true), "On", regular);
                                            segment(seg, AlertsEnableButton(false), "Off", regular);
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Alert Types",
                                    Some("Fights and objectives that trigger highlights"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(
                                                seg,
                                                AlertFilterButton(AlertFilterKind::Fights),
                                                "Fights",
                                                regular,
                                            );
                                            segment(
                                                seg,
                                                AlertFilterButton(AlertFilterKind::Urn),
                                                "Urn",
                                                regular,
                                            );
                                            segment(
                                                seg,
                                                AlertFilterButton(AlertFilterKind::Patron),
                                                "Patron",
                                                regular,
                                            );
                                            segment(
                                                seg,
                                                AlertFilterButton(AlertFilterKind::MidBoss),
                                                "Mid Boss",
                                                regular,
                                            );
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "During Live Fights",
                                    None,
                                    Some(HudLabel::FightBehaviorDesc),
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, FightBehaviorButton(false), "Escalate", regular);
                                            segment(
                                                seg,
                                                FightBehaviorButton(true),
                                                "Never Interrupt",
                                                regular,
                                            );
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Alert Sound",
                                    Some("Audio cue played when an alert is ready"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            for preset in SoundPreset::ALL {
                                                segment(
                                                    seg,
                                                    SoundPresetButton(preset),
                                                    preset.label(),
                                                    regular,
                                                );
                                            }
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Sound Volume",
                                    Some("Playback volume for alert audio"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        ctrl.spawn((
                                            VolumeSliderTrack,
                                            Interaction::None,
                                            Node {
                                                width: px(152),
                                                height: px(28),
                                                align_items: AlignItems::Center,
                                                ..default()
                                            },
                                            BackgroundColor(Color::NONE),
                                        ))
                                        .with_children(|slider| {
                                            slider
                                                .spawn((
                                                    FocusPolicy::Pass,
                                                    Node {
                                                        width: percent(100),
                                                        height: px(5),
                                                        border_radius: BorderRadius::all(px(3)),
                                                        overflow: Overflow::clip(),
                                                        ..default()
                                                    },
                                                    BackgroundColor(Color::srgb_u8(42, 46, 56)),
                                                ))
                                                .with_children(|bar| {
                                                    bar.spawn((
                                                        FocusPolicy::Pass,
                                                        VolumeSliderFill,
                                                        Node {
                                                            width: percent(75),
                                                            height: percent(100),
                                                            border_radius: BorderRadius::all(px(3)),
                                                            ..default()
                                                        },
                                                        BackgroundColor(ON_AIR_BLUE),
                                                    ));
                                                });
                                            slider.spawn((
                                                FocusPolicy::Pass,
                                                VolumeSliderThumb,
                                                Node {
                                                    position_type: PositionType::Absolute,
                                                    left: percent(75),
                                                    margin: UiRect::left(px(-6)),
                                                    width: px(12),
                                                    height: px(12),
                                                    border: UiRect::all(px(1)),
                                                    border_radius: BorderRadius::all(px(6)),
                                                    ..default()
                                                },
                                                BorderColor::all(BACKGROUND),
                                                BackgroundColor(TEXT),
                                            ));
                                        });
                                        ctrl.spawn(Node {
                                            width: px(36),
                                            justify_content: JustifyContent::FlexEnd,
                                            align_items: AlignItems::Center,
                                            ..default()
                                        })
                                        .with_children(|val| {
                                            val.spawn((
                                                FocusPolicy::Pass,
                                                HudLabel::VolumeValue,
                                                text("75%", regular, 12.5, TEXT),
                                            ));
                                        });
                                        flat_button(ctrl, SoundTestButton, "Test", regular);
                                    },
                                );

                                // Custom audio file row (only visible when Custom sound is selected)
                                body.spawn((
                                    CustomSoundRow,
                                    Node {
                                        display: Display::None,
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::SpaceBetween,
                                        column_gap: px(16),
                                        padding: UiRect::vertical(px(12)),
                                        ..default()
                                    },
                                ))
                                .with_children(|row| {
                                    row.spawn(Node {
                                        flex_direction: FlexDirection::Column,
                                        row_gap: px(2),
                                        min_width: px(0),
                                        flex_shrink: 1.,
                                        overflow: Overflow::clip_x(),
                                        ..default()
                                    })
                                    .with_children(|lhs| {
                                        lhs.spawn(text("Custom File", semibold, 13.5, TEXT));
                                        lhs.spawn((
                                            HudLabel::CustomSoundName,
                                            text("No file selected", regular, 12., SUBTLE),
                                        ));
                                    });
                                    flat_button(
                                        row,
                                        CustomSoundPickButton,
                                        "Choose .mp3 / .wav",
                                        regular,
                                    );
                                });
                            });

                        // === TAB 2: HOTKEYS ===
                        content
                            .spawn((
                                SettingsTabBody(SettingsTab::Hotkeys),
                                Node {
                                    display: Display::None,
                                    flex_direction: FlexDirection::Column,
                                    flex_grow: 1.,
                                    ..default()
                                },
                            ))
                            .with_children(|body| {
                                flat_row(
                                    body,
                                    "Global Hotkeys",
                                    Some("Work even while Deadlock is focused"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, GlobalHotkeysButton(true), "On", regular);
                                            segment(seg, GlobalHotkeysButton(false), "Off", regular);
                                        });
                                    },
                                );

                                let total = HotkeyAction::ALL.len();
                                for (idx, action) in HotkeyAction::ALL.into_iter().enumerate() {
                                    flat_row(
                                        body,
                                        action.label(),
                                        Some(action.description()),
                                        None,
                                        regular,
                                        semibold,
                                        idx + 1 < total,
                                        |ctrl| {
                                            ctrl.spawn((
                                                HotkeyBindButton(action),
                                                Interaction::None,
                                                Node {
                                                    min_width: px(96),
                                                    height: px(28),
                                                    padding: UiRect::horizontal(px(10)),
                                                    border: UiRect::all(px(1)),
                                                    border_radius: BorderRadius::all(px(4)),
                                                    align_items: AlignItems::Center,
                                                    justify_content: JustifyContent::Center,
                                                    ..default()
                                                },
                                                BorderColor::all(EDGE),
                                                BackgroundColor(SEGMENT_WELL),
                                            ))
                                            .with_children(|btn| {
                                                btn.spawn((
                                                    FocusPolicy::Pass,
                                                    HudLabel::HotkeyValue(action),
                                                    text("Unbound", semibold, 12.5, SUBTLE),
                                                ));
                                            });
                                            ctrl.spawn((
                                                HotkeyClearButton(action),
                                                Interaction::None,
                                                Node {
                                                    height: px(28),
                                                    padding: UiRect::horizontal(px(8)),
                                                    border_radius: BorderRadius::all(px(4)),
                                                    align_items: AlignItems::Center,
                                                    ..default()
                                                },
                                                BackgroundColor(Color::NONE),
                                            ))
                                            .with_children(|btn| {
                                                btn.spawn((
                                                    FocusPolicy::Pass,
                                                    text("Clear", regular, 12., SUBTLE),
                                                ));
                                            });
                                        },
                                    );
                                }

                                body.spawn(Node {
                                    padding: UiRect::top(px(8)),
                                    ..default()
                                })
                                .with_children(|note| {
                                    note.spawn(text_wrap(
                                        "Tip: global keys also pass through to Deadlock — prefer Mouse4/5, F1–F4, or Numpad (avoid Space).",
                                        regular,
                                        11.5,
                                        SUBTLE,
                                    ));
                                });
                            });

                        // === TAB 3: GRAPHICS ===
                        content
                            .spawn((
                                SettingsTabBody(SettingsTab::Graphics),
                                Node {
                                    display: Display::None,
                                    flex_direction: FlexDirection::Column,
                                    flex_grow: 1.,
                                    ..default()
                                },
                            ))
                            .with_children(|body| {
                                flat_row(
                                    body,
                                    "Quality Preset",
                                    None,
                                    Some(HudLabel::GraphicsDesc),
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            for preset in TileCadence::ALL {
                                                segment(
                                                    seg,
                                                    CadencePreset(preset),
                                                    preset.label(),
                                                    regular,
                                                );
                                            }
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "FPS Limit",
                                    Some("Default 60 FPS leaves GPU headroom for Deadlock"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            for (label, cap) in [
                                                ("30", Some(30)),
                                                ("60", Some(60)),
                                                ("120", Some(120)),
                                                ("Max", None),
                                            ] {
                                                segment(seg, FpsPresetButton(cap), label, regular);
                                            }
                                        });
                                        ctrl.spawn((
                                            FpsField,
                                            Interaction::None,
                                            Node {
                                                width: px(52),
                                                height: px(28),
                                                padding: UiRect::horizontal(px(8)),
                                                border: UiRect::all(px(1)),
                                                border_radius: BorderRadius::all(px(4)),
                                                align_items: AlignItems::Center,
                                                justify_content: JustifyContent::FlexEnd,
                                                ..default()
                                            },
                                            BorderColor::all(EDGE),
                                            BackgroundColor(SEGMENT_WELL),
                                        ))
                                        .with_children(|inp| {
                                            inp.spawn((
                                                FocusPolicy::Pass,
                                                HudLabel::FpsValue,
                                                text("60", regular, 12.5, TEXT),
                                            ));
                                        });
                                    },
                                );

                                body.spawn((
                                    HudLabel::FpsError,
                                    Visibility::Hidden,
                                    Node {
                                        display: Display::None,
                                        padding: UiRect::top(px(4)),
                                        ..default()
                                    },
                                    text("", regular, 12., STATUS_WARN),
                                ));

                                flat_row(
                                    body,
                                    "Tile Resolution",
                                    Some("Max render width per camera tile"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            for (label, w) in [
                                                ("640p", 640),
                                                ("512p", 512),
                                                ("384p", 384),
                                                ("256p", 256),
                                            ] {
                                                segment(seg, TileResButton(w), label, regular);
                                            }
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "HDR Bloom",
                                    Some("Glow post-processing on camera tiles"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, BloomOverrideButton(true), "On", regular);
                                            segment(seg, BloomOverrideButton(false), "Off", regular);
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Particles",
                                    Some("Ability effects and soul orbs"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, ParticlesButton(true), "On", regular);
                                            segment(seg, ParticlesButton(false), "Off", regular);
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Draw Distance",
                                    Some("World visibility cutoff per camera"),
                                    None,
                                    regular,
                                    semibold,
                                    false,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            for (label, d) in [
                                                ("56m", 56.0),
                                                ("72m", 72.0),
                                                ("95m", 95.0),
                                                ("120m", 120.0),
                                            ] {
                                                segment(seg, DrawDistButton(d), label, regular);
                                            }
                                        });
                                    },
                                );
                            });

                        // === TAB 4: DEV ===
                        content
                            .spawn((
                                SettingsTabBody(SettingsTab::Dev),
                                Node {
                                    display: Display::None,
                                    flex_direction: FlexDirection::Column,
                                    flex_grow: 1.,
                                    ..default()
                                },
                            ))
                            .with_children(|body| {
                                #[cfg(windows)]
                                flat_row(
                                    body,
                                    "Local Replay (.dem)",
                                    Some("Stream a recorded Deadlock match offline"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        flat_button(ctrl, OpenDemoButton, "Open .dem...", regular);
                                    },
                                );

                                flat_row(
                                    body,
                                    "Phone Mirror (LAN)",
                                    Some("Tap cameras from a phone on the same Wi-Fi"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, PhoneToggleButton(true), "On", regular);
                                            segment(seg, PhoneToggleButton(false), "Off", regular);
                                        });
                                    },
                                );

                                body.spawn((
                                    PhoneUrlRow,
                                    Node {
                                        display: Display::None,
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::SpaceBetween,
                                        padding: UiRect::vertical(px(10)),
                                        border: UiRect::bottom(px(1)),
                                        ..default()
                                    },
                                    BorderColor::all(DIVIDER),
                                ))
                                .with_children(|row| {
                                    row.spawn(text("LAN Address", semibold, 13., MUTED));
                                    row.spawn((
                                        PhoneUrlCopyButton,
                                        Interaction::None,
                                        Node {
                                            align_items: AlignItems::Center,
                                            ..default()
                                        },
                                    ))
                                    .with_children(|u| {
                                        u.spawn((
                                            FocusPolicy::Pass,
                                            HudLabel::PhoneStatus,
                                            text("", regular, 12.5, ON_AIR_BLUE),
                                        ));
                                    });
                                });

                                flat_row(
                                    body,
                                    "Header FPS Counter",
                                    Some("Show render framerate next to match status"),
                                    None,
                                    regular,
                                    semibold,
                                    true,
                                    |ctrl| {
                                        segmented_group(ctrl, |seg| {
                                            segment(seg, ShowFpsButton(true), "On", regular);
                                            segment(seg, ShowFpsButton(false), "Off", regular);
                                        });
                                    },
                                );

                                flat_row(
                                    body,
                                    "Session Logs",
                                    Some("Diagnostics for radar cues, alert audio, and bridge events"),
                                    None,
                                    regular,
                                    semibold,
                                    false,
                                    |ctrl| {
                                        flat_button(ctrl, OpenLogsButton, "Open Folder", regular);
                                    },
                                );
                            });
                    });
            });
    });
}

#[allow(clippy::too_many_arguments)]
fn flat_row(
    parent: &mut ChildSpawnerCommands,
    title: &str,
    static_desc: Option<&str>,
    dynamic_desc: Option<HudLabel>,
    regular: &TextFont,
    semibold: &TextFont,
    divider: bool,
    controls: impl FnOnce(&mut ChildSpawnerCommands),
) {
    let mut node = Node {
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        column_gap: px(16),
        padding: UiRect::vertical(px(12)),
        ..default()
    };
    if divider {
        node.border = UiRect::bottom(px(1));
    }
    parent
        .spawn((node, BorderColor::all(DIVIDER)))
        .with_children(|row| {
            row.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                flex_grow: 1.,
                flex_shrink: 1.,
                min_width: px(0),
                ..default()
            })
            .with_children(|lhs| {
                lhs.spawn(text(title, semibold, 13.5, TEXT));
                if let Some(lbl) = dynamic_desc {
                    lhs.spawn((lbl, text_wrap("", regular, 12., SUBTLE)));
                } else if let Some(desc) = static_desc {
                    lhs.spawn(text_wrap(desc, regular, 12., SUBTLE));
                }
            });
            row.spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(6),
                flex_shrink: 0.,
                ..default()
            })
            .with_children(controls);
        });
}

fn segmented_group(
    parent: &mut ChildSpawnerCommands,
    segments: impl FnOnce(&mut ChildSpawnerCommands),
) {
    parent
        .spawn((
            Node {
                padding: UiRect::all(px(2)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(5)),
                align_items: AlignItems::Center,
                column_gap: px(2),
                ..default()
            },
            BorderColor::all(EDGE),
            BackgroundColor(SEGMENT_WELL),
        ))
        .with_children(segments);
}

fn segment(
    parent: &mut ChildSpawnerCommands,
    marker: impl Component,
    label: &str,
    font: &TextFont,
) {
    parent
        .spawn((
            marker,
            Interaction::None,
            Node {
                height: px(24),
                padding: UiRect::horizontal(px(9)),
                border_radius: BorderRadius::all(px(3)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(Color::NONE),
        ))
        .with_children(|btn| {
            btn.spawn((FocusPolicy::Pass, text(label, font, 12.5, TEXT)));
        });
}

fn flat_button(
    parent: &mut ChildSpawnerCommands,
    marker: impl Component,
    label: &str,
    font: &TextFont,
) {
    parent
        .spawn((
            marker,
            Interaction::None,
            Node {
                height: px(28),
                padding: UiRect::horizontal(px(11)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(EDGE),
            BackgroundColor(BUTTON_BG),
        ))
        .with_children(|btn| {
            btn.spawn((FocusPolicy::Pass, text(label, font, 12.5, TEXT)));
        });
}

fn small_chip(
    bar: &mut ChildSpawnerCommands,
    marker: impl Component,
    label: Option<HudLabel>,
    initial: &str,
    font: &TextFont,
    color: Color,
) {
    bar.spawn((
        marker,
        Interaction::None,
        Node {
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
        if let Some(lbl) = label {
            btn.spawn((FocusPolicy::Pass, lbl, text(initial, font, 13., color)));
        } else {
            btn.spawn((FocusPolicy::Pass, text(initial, font, 13., color)));
        }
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
        // Selective dimming scrim (0% IDLE, 34% HeadsUp, 58% Prime/Active, 82% dead hero)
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
        // Zero-jitter absolute inner border ring (3px LIVE cyan, 4px HeadsUp amber, 6px Prime gold + bloom)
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
        // Secondary inner luminous halo (kept hidden for a clean single-border tally)
        frame.spawn((
            FocusPolicy::Pass,
            TileCueInnerGlow,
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
        // Top-left LIVE badge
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
        // Top-right high-contrast broadcast cue pill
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
        // Bottom-left TopBar Number + Hero Icon + Name caption
        frame
            .spawn((
                FocusPolicy::Pass,
                HeroCaption(slot),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(10),
                    bottom: px(14),
                    max_width: percent(74),
                    padding: UiRect::axes(px(7), px(3)),
                    border_radius: BorderRadius::all(px(3)),
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    overflow: Overflow::clip_x(),
                    ..default()
                },
                Visibility::Hidden,
                BackgroundColor(FEED.with_alpha(0.72)),
            ))
            .with_children(|caption| {
                // Crisp keycap number badge matching Deadlock TopBar left-to-right order (1..12)
                caption
                    .spawn((
                        FocusPolicy::Pass,
                        Node {
                            min_width: px(20),
                            height: px(20),
                            padding: UiRect::horizontal(px(4)),
                            border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(3)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            flex_shrink: 0.,
                            ..default()
                        },
                        BorderColor::all(if slot < 6 {
                            TEAM_HIDDEN_KING.with_alpha(0.78)
                        } else {
                            TEAM_ARCHMOTHER.with_alpha(0.78)
                        }),
                        BackgroundColor(Color::srgba_u8(12, 14, 18, 225)),
                    ))
                    .with_children(|num| {
                        num.spawn((
                            FocusPolicy::Pass,
                            TileNumberText(slot),
                            text(&(slot + 1).to_string(), font, 12.5, TEXT),
                        ));
                    });
                caption.spawn((
                    FocusPolicy::Pass,
                    HeroIconNode(slot),
                    ImageNode::default(),
                    Visibility::Hidden,
                    Node {
                        display: Display::None,
                        width: px(22),
                        height: px(22),
                        border_radius: BorderRadius::all(px(2)),
                        ..default()
                    },
                ));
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
        // Bottom-right respawn countdown pill (shown when hero is dead)
        frame
            .spawn((
                FocusPolicy::Pass,
                TileRespawnBadge(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    right: px(10),
                    bottom: px(14),
                    padding: UiRect::axes(px(8), px(3)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
                BorderColor::all(EDGE),
                BackgroundColor(Color::srgba_u8(12, 13, 16, 220)),
            ))
            .with_children(|badge| {
                badge.spawn((
                    FocusPolicy::Pass,
                    TileRespawnText(slot),
                    text("", font, 15., TEXT),
                ));
            });
        // Clean inner cue progress bar tucked strictly inside the 5px cue border on all sides
        frame
            .spawn((
                FocusPolicy::Pass,
                TileTimerTrack(slot),
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(5),
                    right: px(5),
                    bottom: px(5),
                    height: px(4),
                    border_radius: BorderRadius::all(px(2)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::srgba_u8(10, 11, 14, 150)),
            ))
            .with_children(|track| {
                track.spawn((
                    FocusPolicy::Pass,
                    TileTimerBar(slot),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(0),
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
    director: Res<Director>,
    mut bank_cols: ResMut<GridBankColumns>,
    mut last_per_team: Local<usize>,
    mut banks_q: Query<(&ComputedNode, &mut Node), (With<GridBanks>, Without<CameraGrid>)>,
    mut grids: Query<(&CameraGrid, &ComputedNode, &mut Node), Without<GridBanks>>,
) {
    // Stack team banks vertically on portrait monitors (e.g. 1080x1920 vertical 2nd display)
    // so tiles stay landscape instead of crushing into narrow vertical strips.
    if let Ok((banks_layout, mut banks_node)) = banks_q.single_mut() {
        let bsize = banks_layout.size();
        if bsize.y > 0.0 {
            let portrait = bsize.x < bsize.y * 0.85;
            let want_dir = if portrait {
                FlexDirection::Column
            } else {
                FlexDirection::Row
            };
            if banks_node.flex_direction != want_dir {
                banks_node.flex_direction = want_dir;
                banks_node.column_gap = if portrait { px(0) } else { px(14) };
                banks_node.row_gap = if portrait { px(10) } else { px(0) };
            }
        }
    }

    let per_team = effective_per_team(&director.timeline.shown);
    let team_changed = *last_per_team != per_team;
    *last_per_team = per_team;

    for (CameraGrid(team), layout, mut grid) in &mut grids {
        let size = layout.size();
        if size.y <= 0. && !team_changed {
            continue;
        }
        let (cols, rows) = match per_team {
            3 => {
                // Street Brawl 3v3: 1x3 on standard/21:9 screens, 3x1 on super-ultrawide.
                if size.x >= size.y * 1.75 {
                    (3, 1)
                } else {
                    (1, 3)
                }
            }
            4 => (2, 2),
            _ => {
                // Keep 2x3 landscape tiles on 4:3, 16:9, 21:9, and portrait; switch to 3x2 on super-ultrawide.
                if size.x >= size.y * 1.65 && size.y > 0. {
                    (3, 2)
                } else {
                    (2, 3)
                }
            }
        };
        if let Some(slot) = bank_cols.0.get_mut(*team) {
            *slot = cols as usize;
        }
        let col_tracks = RepeatedGridTrack::flex(cols, 1.);
        let row_tracks = RepeatedGridTrack::flex(rows, 1.);
        if grid.grid_template_columns != col_tracks || grid.grid_template_rows != row_tracks {
            grid.grid_template_columns = col_tracks;
            grid.grid_template_rows = row_tracks;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fit_targets(
    director: Res<Director>,
    mut perf: ResMut<PerformanceSettings>,
    mut last_max_tile: Local<Option<UVec2>>,
    mut grid_atlas: Option<ResMut<cameras::GridAtlasTarget>>,
    mut previews: Query<(Ref<ComputedNode>, &PreviewImage, &mut ImageNode)>,
    mut cameras: Query<(&cameras::Preview, &mut bevy::camera::RenderTarget, &mut Projection)>,
    mut images: ResMut<Assets<Image>>,
) {
    if director.focus {
        return;
    }
    let max_tile = perf.effective_max_tile_size();
    let max_changed = *last_max_tile != Some(max_tile);
    *last_max_tile = Some(max_tile);
    let mut panel_sizes = [None; crate::SLOT_COUNT];
    let mut desired_tile_size: Option<UVec2> = None;
    for (layout, PreviewImage(slot), preview) in &previews {
        if !layout.is_changed() && !max_changed {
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
            // Sync aspect ratio directly so 4:3, 16:9, 21:9, 32:9, and portrait tiles
            // render with zero horizontal/vertical stretching even while `Camera::is_active` is false.
            if let Projection::Perspective(persp) = projection.as_mut() {
                persp.aspect_ratio = panel.x as f32 / panel.y.max(1) as f32;
            }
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

pub(super) fn text_wrap(value: &str, font: &TextFont, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        font.clone().with_font_size(size),
        TextColor(color),
        TextLayout::new_with_linebreak(LineBreak::WordBoundary),
    )
}
