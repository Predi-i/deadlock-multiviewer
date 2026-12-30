//! Header status refresh, two-pane Settings dialog refresh, and Broadcast Spotlight tile HUD.

use super::{
    input::{FpsInput, Search},
    phone::PhoneMirror,
    settings::{SoundPreset, UiSettings},
    watch::{CondebugStatus, WatchHealth},
    *,
};
use crate::{
    SLOT_COUNT,
    app_update::{AppUpdater, UpdateStatusTone},
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::radar::{CuePhase, RadarMode, RadarState},
    hero_icons::HeroIcons,
    mod_install::{ModInstaller, ModStatusTone},
    perf::PerformanceSettings,
    platform,
    scene::map::MidtownReady,
};
use bevy::{
    ecs::system::{NonSendMarker, SystemParam},
    input_focus::InputFocus,
    window::{CursorIcon, PrimaryWindow, SystemCursorIcon},
};

/// Installs the Windows `MA_NOACTIVATE` subclass once and keeps its header split synced
/// so clicks on camera tiles never steal focus from Borderless Windowed Deadlock.
pub(super) fn sync_window_behavior(
    _main_thread: NonSendMarker,
    settings: Res<UiSettings>,
    focus: Res<InputFocus>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut installed: Local<bool>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    if !*installed {
        *installed = platform::install_grid_no_activate(&window.title);
    }
    let header_bottom_px = (46.0 * window.scale_factor()).round() as i32;
    let no_activate = !settings.open && focus.0.is_none();
    platform::set_grid_no_activate(no_activate, header_bottom_px);
}

#[derive(SystemParam)]
pub(super) struct HeaderQueries<'w, 's> {
    match_field: Query<'w, 's, (Entity, &'static Interaction, &'static mut BorderColor), With<MatchField>>,
    settings_btn: Query<
        'w,
        's,
        (&'static Interaction, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<SettingsOpenButton>,
            Without<MatchField>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
        ),
    >,
    retry_btn: Query<
        'w,
        's,
        (&'static Interaction, &'static mut Node, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<RetryFeedButton>,
            Without<MatchField>,
            Without<SettingsOpenButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
            Without<DemoControlChip>,
            Without<MapLoadingBanner>,
            Without<HudLabel>,
        ),
    >,
    app_update_group: Query<
        'w,
        's,
        (&'static mut Node, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<AppUpdateNoticeGroup>,
            Without<MatchField>,
            Without<SettingsOpenButton>,
            Without<RetryFeedButton>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
            Without<DemoControlChip>,
            Without<MapLoadingBanner>,
            Without<HudLabel>,
        ),
    >,
    app_update_notice_interaction: Query<'w, 's, &'static Interaction, With<AppUpdateNoticeButton>>,
    setup_bridge: Query<
        'w,
        's,
        (&'static Interaction, &'static mut Node, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<SetupBridgeButton>,
            Without<MatchField>,
            Without<SettingsOpenButton>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
            Without<DemoControlChip>,
            Without<MapLoadingBanner>,
            Without<HudLabel>,
        ),
    >,
    condebug_group: Query<
        'w,
        's,
        (&'static mut Node, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<CondebugNoticeGroup>,
            Without<MatchField>,
            Without<SettingsOpenButton>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<HotkeysNoticeGroup>,
            Without<DemoControlChip>,
            Without<MapLoadingBanner>,
            Without<HudLabel>,
        ),
    >,
    condebug_notice_interaction: Query<'w, 's, &'static Interaction, With<CondebugNoticeButton>>,
    hotkeys_group: Query<
        'w,
        's,
        (&'static mut Node, &'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<HotkeysNoticeGroup>,
            Without<MatchField>,
            Without<SettingsOpenButton>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<DemoControlChip>,
            Without<MapLoadingBanner>,
            Without<HudLabel>,
        ),
    >,
    hotkeys_notice_interaction: Query<'w, 's, &'static Interaction, With<HotkeysNoticeButton>>,
    tab_interactions: Query<'w, 's, (&'static SettingsTabButton, &'static Interaction)>,
    demo_chips: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<DemoControlChip>,
            Without<HudLabel>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
            Without<MapLoadingBanner>,
        ),
    >,
    map_banner: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<MapLoadingBanner>,
            Without<HudLabel>,
            Without<RetryFeedButton>,
            Without<AppUpdateNoticeGroup>,
            Without<SetupBridgeButton>,
            Without<CondebugNoticeGroup>,
            Without<HotkeysNoticeGroup>,
            Without<DemoControlChip>,
        ),
    >,
    labels: Query<
        'w,
        's,
        (
            &'static HudLabel,
            &'static mut Text,
            &'static mut TextColor,
            &'static mut Visibility,
            &'static mut Node,
        ),
    >,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh(
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    radar: Res<RadarState>,
    settings: Res<UiSettings>,
    mod_installer: Res<ModInstaller>,
    app_updater: Res<AppUpdater>,
    watch_health: Option<Res<WatchHealth>>,
    phone: Res<PhoneMirror>,
    perf: Res<PerformanceSettings>,
    map: Res<MidtownReady>,
    search: Res<Search>,
    fps_input: Res<FpsInput>,
    focus: Res<InputFocus>,
    mut header: HeaderQueries,
    mut feeds: Query<(&PreviewImage, &mut Visibility), Without<HudLabel>>,
) {
    let is_demo = director.demo_stream.is_some();
    let now = std::time::Instant::now();

    let match_focused = header
        .match_field
        .single_mut()
        .ok()
        .is_some_and(|(entity, interaction, mut border)| {
            let focused = focus.0 == Some(entity);
            let col = if focused {
                ON_AIR_BLUE
            } else if matches!(*interaction, Interaction::Hovered | Interaction::Pressed) {
                INPUT_EDGE
            } else {
                EDGE
            };
            border.set_if_neq(BorderColor::all(col));
            focused
        });

    if let Ok((interaction, mut bg, mut border)) = header.settings_btn.single_mut() {
        let (bg_col, bdr_col) = if settings.open {
            match *interaction {
                Interaction::Hovered => (SEGMENT_ACTIVE_HOVER, INPUT_EDGE),
                _ => (SEGMENT_ACTIVE, INPUT_EDGE),
            }
        } else {
            match *interaction {
                Interaction::Pressed => (BUTTON_PRESSED, INPUT_EDGE),
                Interaction::Hovered => (BUTTON_HOVER, INPUT_EDGE),
                Interaction::None => (PANEL_BG, EDGE),
            }
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    let bridge_connected = bridge.as_deref().is_some_and(|b| b.connected);
    let watch_status = watch_health
        .as_deref()
        .map_or(CondebugStatus::Unknown, |w| w.status);
    let show_retry =
        !is_demo && director.active_match.is_some() && !director.receiving() && map.ready();
    if let Ok((interaction, mut node, mut bg, mut border)) = header.retry_btn.single_mut() {
        let want = if show_retry {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
        let (bg_col, bdr_col) = match *interaction {
            Interaction::Pressed => (
                Color::srgba_u8(245, 158, 11, 58),
                Color::srgba_u8(245, 158, 11, 185),
            ),
            Interaction::Hovered => (
                Color::srgba_u8(245, 158, 11, 40),
                Color::srgba_u8(245, 158, 11, 155),
            ),
            Interaction::None => (
                Color::srgba_u8(245, 158, 11, 22),
                Color::srgba_u8(245, 158, 11, 115),
            ),
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    let app_update_pill = if !is_demo && director.active_match.is_none() {
        app_updater.header_pill()
    } else {
        None
    };
    if let Ok((mut node, mut bg, mut border)) = header.app_update_group.single_mut() {
        let want = if app_update_pill.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
        let interaction = header
            .app_update_notice_interaction
            .single()
            .copied()
            .unwrap_or(Interaction::None);
        let (bg_col, bdr_col) = match interaction {
            Interaction::Pressed => (
                Color::srgba_u8(56, 189, 248, 60),
                Color::srgba_u8(56, 189, 248, 185),
            ),
            Interaction::Hovered => (
                Color::srgba_u8(56, 189, 248, 40),
                Color::srgba_u8(56, 189, 248, 150),
            ),
            Interaction::None => (
                Color::srgba_u8(56, 189, 248, 22),
                Color::srgba_u8(56, 189, 248, 110),
            ),
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    let in_synced_live_match = !is_demo
        && director.active_match.is_some()
        && director.signal_ok()
        && director.timeline.following_client;
    let bridge_pill = mod_installer.header_pill(bridge_connected, in_synced_live_match);
    if let Ok((interaction, mut node, mut bg, mut border)) = header.setup_bridge.single_mut() {
        let want = if bridge_pill.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
        let is_warn = bridge_pill.is_some_and(|(_, t)| t == ModStatusTone::Warn);
        let (bg_col, bdr_col) = if is_warn {
            match *interaction {
                Interaction::Pressed => (
                    Color::srgba_u8(239, 68, 68, 66),
                    Color::srgba_u8(248, 113, 113, 200),
                ),
                Interaction::Hovered => (
                    Color::srgba_u8(239, 68, 68, 44),
                    Color::srgba_u8(248, 113, 113, 165),
                ),
                Interaction::None => (
                    Color::srgba_u8(239, 68, 68, 24),
                    Color::srgba_u8(248, 113, 113, 115),
                ),
            }
        } else {
            match *interaction {
                Interaction::Pressed => (
                    Color::srgba_u8(56, 189, 248, 64),
                    Color::srgba_u8(56, 189, 248, 190),
                ),
                Interaction::Hovered => (
                    Color::srgba_u8(56, 189, 248, 42),
                    Color::srgba_u8(56, 189, 248, 155),
                ),
                Interaction::None => (
                    Color::srgba_u8(56, 189, 248, 24),
                    Color::srgba_u8(56, 189, 248, 110),
                ),
            }
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    // Show all relevant onboarding pills side-by-side immediately instead of popping up one after another.
    // `Add -condebug` only shows when `console.log` is actually missing, or when Deadlock is
    // connected right now yet `console.log` hasn't been written recently.
    let condebug_needs_setup = match watch_status {
        CondebugStatus::Missing => true,
        CondebugStatus::Stale => bridge_connected,
        CondebugStatus::Active | CondebugStatus::Ready | CondebugStatus::Unknown => false,
    };
    let show_condebug_pill = !is_demo
        && director.active_match.is_none()
        && !settings.config.condebug_notice_dismissed
        && condebug_needs_setup;
    if let Ok((mut node, mut bg, mut border)) = header.condebug_group.single_mut() {
        let want = if show_condebug_pill {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
        let interaction = header
            .condebug_notice_interaction
            .single()
            .copied()
            .unwrap_or(Interaction::None);
        let (bg_col, bdr_col) = match interaction {
            Interaction::Pressed => (
                Color::srgba_u8(245, 158, 11, 52),
                Color::srgba_u8(245, 158, 11, 170),
            ),
            Interaction::Hovered => (
                Color::srgba_u8(245, 158, 11, 36),
                Color::srgba_u8(245, 158, 11, 145),
            ),
            Interaction::None => (
                Color::srgba_u8(245, 158, 11, 18),
                Color::srgba_u8(245, 158, 11, 90),
            ),
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    if let Ok((mut node, mut bg, mut border)) = header.hotkeys_group.single_mut() {
        let want = !settings.config.has_any_hotkey() && !settings.config.hotkeys_notice_dismissed;
        let want = if want {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
        let interaction = header
            .hotkeys_notice_interaction
            .single()
            .copied()
            .unwrap_or(Interaction::None);
        let (bg_col, bdr_col) = match interaction {
            Interaction::Pressed => (
                Color::srgba_u8(245, 158, 11, 52),
                Color::srgba_u8(245, 158, 11, 170),
            ),
            Interaction::Hovered => (
                Color::srgba_u8(245, 158, 11, 36),
                Color::srgba_u8(245, 158, 11, 145),
            ),
            Interaction::None => (
                Color::srgba_u8(245, 158, 11, 18),
                Color::srgba_u8(245, 158, 11, 90),
            ),
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }

    let demo_disp = if is_demo { Display::Flex } else { Display::None };
    for mut node in &mut header.demo_chips {
        if node.display != demo_disp {
            node.display = demo_disp;
        }
    }

    let banner_disp = if !map.ready() && !map.status.is_empty() && !settings.open {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut header.map_banner {
        if node.display != banner_disp {
            node.display = banner_disp;
        }
    }

    let (match_shown, match_col) = if match_focused {
        let (a, b) = search.value.split_at(search.caret.min(search.value.len()));
        (format!("{a}|{b}"), TEXT)
    } else if search.value.is_empty() {
        ("Match ID".to_owned(), MUTED)
    } else {
        (search.value.clone(), TEXT)
    };

    let (header_status, status_col) = if !map.ready() && !map.status.is_empty() {
        (map.status.clone(), STATUS_WARN)
    } else if map.failed() && !map.status.is_empty() {
        (map.status.clone(), STATUS_WARN)
    } else if let Some(err) = search.error {
        (err.to_owned(), STATUS_WARN)
    } else if let Some(msg) = bridge.as_deref().and_then(|b| b.switch_notice()) {
        let col = if bridge.as_deref().is_some_and(|b| b.switch_notice_is_error()) {
            STATUS_WARN
        } else {
            ON_AIR_BLUE
        };
        (msg.to_owned(), col)
    } else if is_demo {
        if !director.receiving() && !director.status.is_empty() {
            (director.status.clone(), STATUS_WARN)
        } else {
            let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
            let lead = radar
                .lead_secs
                .filter(|&l| l >= 0.5)
                .map_or_else(String::new, |l| format!(" · +{:.0}s", l.round()));
            let state = if director.demo_paused { "PAUSED" } else { "DEMO" };
            let suffix = if radar.muted { " · Alerts Off" } else { "" };
            (
                format!("{state} {:02}:{:02}{lead}{suffix}", secs / 60, secs % 60),
                if radar.muted { STATUS_WARN } else { ON_AIR_BLUE },
            )
        }
    } else if director.timeline.source == Source::Live && director.active_match.is_some() {
        let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
        let lead = radar
            .lead_secs
            .filter(|&l| l >= 0.5)
            .map_or_else(String::new, |l| format!(" · +{:.0}s", l.round()));
        if director.signal_ok() {
            if director.timeline.following_client && director.timeline.last_tick.is_none() {
                let wait = bridge
                    .as_deref()
                    .and_then(|b| b.client_match_time(director.active_match, now))
                    .zip(director.timeline.live_earliest_time())
                    .map(|(client, earliest)| (earliest - client).ceil().max(0.0) as u64)
                    .filter(|&w| w > 0);
                let msg = match wait {
                    Some(w) => format!("Syncing with Deadlock (~{w}s)…"),
                    None => "Syncing with Deadlock…".to_owned(),
                };
                (msg, ON_AIR_BLUE)
            } else {
                let unsynced = bridge_connected
                    && bridge.as_deref().is_some_and(|b| b.is_spectator)
                    && !director.timeline.following_client
                    && secs >= 5;
                let suffix = if radar.muted {
                    " · Alerts Off"
                } else if !bridge_connected {
                    " · Bridge offline"
                } else if unsynced {
                    " · Unsynced"
                } else if bridge.as_deref().is_some_and(|b| b.connected && b.is_freecam) {
                    " · Freecam"
                } else {
                    ""
                };
                let warn = radar.muted || !bridge_connected || unsynced;
                (
                    format!("LIVE {:02}:{:02}{lead}{suffix}", secs / 60, secs % 60),
                    if warn { STATUS_WARN } else { ON_AIR_BLUE },
                )
            }
        } else if !director.status.is_empty() {
            let col = if !director.receiving() { STATUS_WARN } else { MUTED };
            (director.status.clone(), col)
        } else {
            ("Connecting...".to_owned(), MUTED)
        }
    } else if !director.status.is_empty() {
        (director.status.clone(), MUTED)
    } else {
        ("IDLE".to_owned(), MUTED)
    };

    let fps_header = if settings.config.show_fps && perf.live_fps > 0.5 {
        Some(format!("{:.0} fps", perf.live_fps))
    } else {
        None
    };

    let fight_desc = if radar.mode == RadarMode::Calm {
        "Never interrupt when a fight is active on your live camera"
    } else {
        "Only alert over light poke for major fights or objectives"
    };

    let custom_sound_name = settings
        .config
        .custom_sound_path
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "No file selected".to_owned());

    let tile_w = perf.effective_max_tile_size().x;
    let bloom_str = if perf.effective_bloom() {
        if perf.cadence.fxaa_allowed() {
            "Bloom + FXAA"
        } else {
            "Bloom"
        }
    } else if perf.cadence.fxaa_allowed() {
        "FXAA"
    } else {
        "No bloom"
    };
    let draw_m = perf.effective_preview_distance(director.preview_distance).round() as u32;
    let particles_suffix = if perf.particles_enabled {
        ""
    } else {
        " · Particles Off"
    };
    let graphics_desc = format!(
        "{} cams/frame · {}p · {bloom_str} · {draw_m}m draw{particles_suffix}",
        perf.cadence.slots_per_frame(),
        tile_w
    );

    let (auto_attach_text, auto_attach_col) = match watch_status {
        CondebugStatus::Active => (
            "Active — auto-attaches when you spectate in Deadlock".to_owned(),
            ON_AIR_BLUE,
        ),
        CondebugStatus::Ready => (
            "Ready (console.log found) — open a match in Deadlock Watch".to_owned(),
            ON_AIR_BLUE,
        ),
        CondebugStatus::Stale if !bridge_connected => (
            "Ready (console.log found) — open a match in Deadlock Watch".to_owned(),
            ON_AIR_BLUE,
        ),
        CondebugStatus::Stale => (
            "Deadlock is running without -condebug — add -condebug to Steam Launch Options"
                .to_owned(),
            STATUS_WARN,
        ),
        CondebugStatus::Missing => (
            "Not detected — add -condebug to Deadlock Steam Launch Options (or paste Match ID)"
                .to_owned(),
            STATUS_WARN,
        ),
        CondebugStatus::Unknown => (
            "Waiting for Deadlock console.log (-condebug)".to_owned(),
            SUBTLE,
        ),
    };

    let (phone_status, phone_col) = if settings.phone_copied_until.is_some_and(|t| now < t) {
        ("Copied to clipboard".to_owned(), TEXT)
    } else if let Some(url) = phone.url.as_deref() {
        (format!("{url} (click to copy)"), ON_AIR_BLUE)
    } else {
        (String::new(), MUTED)
    };

    let (mod_status_text, mod_status_tone) = mod_installer.status_display(bridge_connected);
    let mod_status_col = match mod_status_tone {
        ModStatusTone::Normal => SUBTLE,
        ModStatusTone::Accent => ON_AIR_BLUE,
        ModStatusTone::Warn => STATUS_WARN,
    };
    let (setup_bridge_text, setup_bridge_col) = match bridge_pill {
        Some((lbl, ModStatusTone::Warn)) => (lbl, Color::srgb_u8(252, 165, 165)),
        Some((lbl, _)) => (lbl, Color::srgb_u8(186, 230, 253)),
        None => ("Setup Bridge", Color::srgb_u8(186, 230, 253)),
    };
    let mod_btn_label = mod_installer.action_button_label();
    let mod_btn_col = if mod_installer.is_busy() { MUTED } else { TEXT };
    let (app_update_status_text, app_update_tone) = app_updater.status_display();
    let app_update_status_col = match app_update_tone {
        UpdateStatusTone::Normal => SUBTLE,
        UpdateStatusTone::Accent => ON_AIR_BLUE,
        UpdateStatusTone::Warn => STATUS_WARN,
    };
    let app_update_btn_label = app_updater.action_button_label();
    let app_update_btn_col = if app_updater.is_busy() { MUTED } else { TEXT };
    let app_update_pill_text = app_update_pill
        .as_deref()
        .unwrap_or("Update available");

    let fps_shown = if fps_input.dirty {
        let (a, b) = fps_input.value.split_at(fps_input.caret.min(fps_input.value.len()));
        format!("{a}|{b}")
    } else {
        fps_input.value.clone()
    };

    for (label, mut txt, mut col, mut vis, mut node) in &mut header.labels {
        match *label {
            HudLabel::HeaderStatus => {
                if txt.0 != header_status {
                    txt.0 = header_status.clone();
                }
                col.set_if_neq(TextColor(status_col));
            }
            HudLabel::HeaderFps => {
                if let Some(ref s) = fps_header {
                    vis.set_if_neq(Visibility::Inherited);
                    if txt.0 != *s {
                        txt.0 = s.clone();
                    }
                } else {
                    vis.set_if_neq(Visibility::Hidden);
                }
            }
            HudLabel::MatchValue => {
                if txt.0 != match_shown {
                    txt.0 = match_shown.clone();
                }
                col.set_if_neq(TextColor(match_col));
            }
            HudLabel::AppUpdatePillLabel => {
                if txt.0 != app_update_pill_text {
                    txt.0 = app_update_pill_text.into();
                }
            }
            HudLabel::SetupBridgeLabel => {
                if txt.0 != setup_bridge_text {
                    txt.0 = setup_bridge_text.into();
                }
                col.set_if_neq(TextColor(setup_bridge_col));
            }
            HudLabel::DemoPause => {
                let s = if director.demo_paused { "Resume" } else { "Pause" };
                if txt.0 != s {
                    txt.0 = s.into();
                }
            }
            HudLabel::DemoSpeed => {
                let s = if director.demo_speed > 1.5 { "2x" } else { "1x" };
                if txt.0 != s {
                    txt.0 = s.into();
                }
                col.set_if_neq(TextColor(if director.demo_speed > 1.5 {
                    ON_AIR_BLUE
                } else {
                    MUTED
                }));
            }
            HudLabel::SettingsSectionTitle => {
                let s = settings.tab.label();
                if txt.0 != s {
                    txt.0 = s.into();
                }
            }
            HudLabel::TabLabel(tab) => {
                let active = tab == settings.tab;
                let hovered = header
                    .tab_interactions
                    .iter()
                    .any(|(SettingsTabButton(t), i)| {
                        *t == tab && matches!(*i, Interaction::Hovered | Interaction::Pressed)
                    });
                col.set_if_neq(TextColor(if active {
                    TEXT
                } else if hovered {
                    TEXT_HOVER
                } else {
                    MUTED
                }));
            }
            HudLabel::ModInstallStatus => {
                if txt.0 != mod_status_text {
                    txt.0 = mod_status_text.clone();
                }
                col.set_if_neq(TextColor(mod_status_col));
            }
            HudLabel::ModInstallBtnLabel => {
                if txt.0 != mod_btn_label {
                    txt.0 = mod_btn_label.into();
                }
                col.set_if_neq(TextColor(mod_btn_col));
            }
            HudLabel::AppUpdateStatus => {
                if txt.0 != app_update_status_text {
                    txt.0 = app_update_status_text.clone();
                }
                col.set_if_neq(TextColor(app_update_status_col));
            }
            HudLabel::AppUpdateBtnLabel => {
                if txt.0 != app_update_btn_label {
                    txt.0 = app_update_btn_label.into();
                }
                col.set_if_neq(TextColor(app_update_btn_col));
            }
            HudLabel::AutoAttachStatus => {
                if txt.0 != auto_attach_text {
                    txt.0 = auto_attach_text.clone();
                }
                col.set_if_neq(TextColor(auto_attach_col));
            }
            HudLabel::FightBehaviorDesc => {
                if txt.0 != fight_desc {
                    txt.0 = fight_desc.into();
                }
            }
            HudLabel::VolumeValue => {
                let s = format!("{}%", settings.config.sound_volume);
                if txt.0 != s {
                    txt.0 = s;
                }
            }
            HudLabel::CustomSoundName => {
                if txt.0 != custom_sound_name {
                    txt.0 = custom_sound_name.clone();
                }
            }
            HudLabel::HotkeyValue(action) => {
                let (s, c) = if settings.rebinding == Some(action) {
                    ("Press key...".to_owned(), CUE_PRIME)
                } else {
                    let vk = settings.config.vk_for(action);
                    (
                        platform::vk_display_name(vk),
                        if vk == 0 { SUBTLE } else { TEXT },
                    )
                };
                if txt.0 != s {
                    txt.0 = s;
                }
                col.set_if_neq(TextColor(c));
            }
            HudLabel::FpsValue => {
                if txt.0 != fps_shown {
                    txt.0 = fps_shown.clone();
                }
            }
            HudLabel::FpsError => {
                if let Some(err) = fps_input.error {
                    vis.set_if_neq(Visibility::Inherited);
                    if node.display != Display::Flex {
                        node.display = Display::Flex;
                    }
                    if txt.0 != err {
                        txt.0 = err.into();
                    }
                } else {
                    vis.set_if_neq(Visibility::Hidden);
                    if node.display != Display::None {
                        node.display = Display::None;
                    }
                }
            }
            HudLabel::GraphicsDesc => {
                if txt.0 != graphics_desc {
                    txt.0 = graphics_desc.clone();
                }
            }
            HudLabel::PhoneStatus => {
                if txt.0 != phone_status {
                    txt.0 = phone_status.clone();
                }
                col.set_if_neq(TextColor(phone_col));
            }
            HudLabel::MapLoadingText => {
                if !map.status.is_empty() && txt.0 != map.status {
                    txt.0 = map.status.clone();
                }
                col.set_if_neq(TextColor(if map.failed() { STATUS_WARN } else { TEXT }));
            }
        }
    }

    for (PreviewImage(slot), mut vis) in &mut feeds {
        let has_player = director.timeline.shown.get(*slot).and_then(|p| p.as_ref()).is_some();
        vis.set_if_neq(if has_player {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

type SettingsLayoutNodes<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, &'static mut Node, With<SettingsBackdrop>>,
        Query<'static, 'static, (&'static SettingsTabBody, &'static mut Node)>,
        Query<'static, 'static, &'static mut Node, With<CustomSoundRow>>,
        Query<'static, 'static, &'static mut Node, With<PhoneUrlRow>>,
        Query<'static, 'static, &'static mut Node, With<VolumeSliderFill>>,
        Query<'static, 'static, &'static mut Node, With<VolumeSliderThumb>>,
    ),
>;

type SettingsAlertsParam<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, (&'static SettingsTabButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static SettingsTabRail, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static AlertsEnableButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static FightBehaviorButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static SoundPresetButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static GlobalHotkeysButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<
            'static,
            'static,
            (
                &'static HotkeyBindButton,
                &'static Interaction,
                &'static mut BackgroundColor,
                &'static mut BorderColor,
            ),
        >,
    ),
>;

type SettingsGraphicsParam<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, (&'static CadencePreset, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static FpsPresetButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static TileResButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static BloomOverrideButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static DrawDistButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (Entity, &'static Interaction, &'static mut BorderColor), With<FpsField>>,
        Query<'static, 'static, (&'static PhoneToggleButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static ShowFpsButton, &'static Interaction, &'static mut BackgroundColor)>,
    ),
>;

type SettingsGeneralParam<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, &'static mut Node, With<ModUninstallButton>>,
        Query<'static, 'static, (&'static TileClickModeButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static AlwaysOnTopButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static AlertFilterButton, &'static Interaction, &'static mut BackgroundColor)>,
        Query<'static, 'static, (&'static ParticlesButton, &'static Interaction, &'static mut BackgroundColor)>,
    ),
>;

type ChromeButtonsParam<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, (&'static Interaction, &'static mut BackgroundColor), With<SettingsCloseButton>>,
        Query<
            'static,
            'static,
            (&'static Interaction, &'static mut BackgroundColor, &'static mut BorderColor),
            Or<(
                With<SoundTestButton>,
                With<CustomSoundPickButton>,
                With<OpenDemoButton>,
                With<OpenLogsButton>,
                With<ModInstallButton>,
                With<ModUninstallButton>,
                With<AppUpdateActionButton>,
            )>,
        >,
        Query<
            'static,
            'static,
            (&'static Interaction, &'static mut BackgroundColor),
            Or<(
                With<HotkeyClearButton>,
                With<AppUpdateDismissButton>,
                With<HotkeysNoticeDismissButton>,
                With<CondebugNoticeDismissButton>,
            )>,
        >,
        Query<
            'static,
            'static,
            (&'static Interaction, &'static mut BackgroundColor),
            Or<(With<DemoPauseButton>, With<DemoSpeedButton>, With<DemoStopButton>)>,
        >,
        Query<'static, 'static, &'static Interaction, Or<(With<MatchField>, With<FpsField>)>>,
        Query<
            'static,
            'static,
            &'static Interaction,
            (
                Without<SettingsBackdrop>,
                Without<SettingsPanel>,
                Without<MatchField>,
                Without<FpsField>,
                Without<TileFrame>,
            ),
        >,
        Query<'static, 'static, (&'static TileFrame, &'static Interaction)>,
    ),
>;

fn style_segment(active: bool, interaction: Interaction, bg: &mut Mut<BackgroundColor>) {
    let col = if active {
        match interaction {
            Interaction::Hovered | Interaction::Pressed => SEGMENT_ACTIVE_HOVER,
            Interaction::None => SEGMENT_ACTIVE,
        }
    } else {
        match interaction {
            Interaction::Pressed => SEGMENT_PRESSED,
            Interaction::Hovered => SEGMENT_HOVER,
            Interaction::None => Color::NONE,
        }
    };
    bg.set_if_neq(BackgroundColor(col));
}

pub(super) fn refresh_settings_modal(
    settings: Res<UiSettings>,
    radar: Res<RadarState>,
    phone: Res<PhoneMirror>,
    mut nodes: SettingsLayoutNodes,
    mut p1: SettingsAlertsParam,
) {
    let want_disp = if settings.open { Display::Flex } else { Display::None };
    if let Ok(mut node) = nodes.p0().single_mut()
        && node.display != want_disp
    {
        node.display = want_disp;
    }
    if !settings.open {
        return;
    }

    for (SettingsTabBody(tab), mut node) in &mut nodes.p1() {
        let d = if *tab == settings.tab { Display::Flex } else { Display::None };
        if node.display != d {
            node.display = d;
        }
    }

    let custom_disp = if settings.config.sound_preset == SoundPreset::Custom {
        Display::Flex
    } else {
        Display::None
    };
    if let Ok(mut node) = nodes.p2().single_mut()
        && node.display != custom_disp
    {
        node.display = custom_disp;
    }

    let phone_url_disp = if phone.enabled && phone.url.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if let Ok(mut node) = nodes.p3().single_mut()
        && node.display != phone_url_disp
    {
        node.display = phone_url_disp;
    }

    let vol_pct = percent(f32::from(settings.config.sound_volume.min(100)));
    if let Ok(mut node) = nodes.p4().single_mut()
        && node.width != vol_pct
    {
        node.width = vol_pct;
    }
    if let Ok(mut node) = nodes.p5().single_mut()
        && node.left != vol_pct
    {
        node.left = vol_pct;
    }

    for (SettingsTabButton(tab), interaction, mut bg) in &mut p1.p0() {
        let col = if *tab == settings.tab {
            NAV_ACTIVE_BG
        } else {
            match *interaction {
                Interaction::Pressed => SEGMENT_PRESSED,
                Interaction::Hovered => NAV_HOVER_BG,
                Interaction::None => Color::NONE,
            }
        };
        bg.set_if_neq(BackgroundColor(col));
    }
    for (SettingsTabRail(tab), mut bg) in &mut p1.p1() {
        bg.set_if_neq(BackgroundColor(if *tab == settings.tab {
            NAV_ACCENT
        } else {
            Color::NONE
        }));
    }

    let alerts_on = !radar.muted;
    for (AlertsEnableButton(val), interaction, mut bg) in &mut p1.p2() {
        style_segment(*val == alerts_on, *interaction, &mut bg);
    }
    let calm = radar.mode == RadarMode::Calm;
    for (FightBehaviorButton(is_calm), interaction, mut bg) in &mut p1.p3() {
        style_segment(*is_calm == calm, *interaction, &mut bg);
    }
    for (SoundPresetButton(preset), interaction, mut bg) in &mut p1.p4() {
        style_segment(*preset == settings.config.sound_preset, *interaction, &mut bg);
    }
    for (GlobalHotkeysButton(val), interaction, mut bg) in &mut p1.p5() {
        style_segment(*val == settings.config.global_hotkeys, *interaction, &mut bg);
    }
    for (HotkeyBindButton(action), interaction, mut bg, mut border) in &mut p1.p6() {
        let rebinding = settings.rebinding == Some(*action);
        let (bg_col, bdr_col) = if rebinding {
            (SEGMENT_HOVER, CUE_PRIME)
        } else {
            match *interaction {
                Interaction::Pressed => (BUTTON_BG, INPUT_EDGE),
                Interaction::Hovered => (SEGMENT_HOVER, INPUT_EDGE),
                Interaction::None => (SEGMENT_WELL, EDGE),
            }
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }
}

pub(super) fn refresh_settings_general(
    settings: Res<UiSettings>,
    mod_installer: Res<ModInstaller>,
    radar: Res<RadarState>,
    perf: Res<PerformanceSettings>,
    mut p: SettingsGeneralParam,
) {
    if !settings.open {
        return;
    }
    let show_remove = mod_installer.installed_name().is_some() && !mod_installer.is_busy();
    let remove_disp = if show_remove { Display::Flex } else { Display::None };
    if let Ok(mut node) = p.p0().single_mut()
        && node.display != remove_disp
    {
        node.display = remove_disp;
    }
    for (TileClickModeButton(double_click), interaction, mut bg) in &mut p.p1() {
        style_segment(*double_click == settings.config.double_click_switch, *interaction, &mut bg);
    }
    for (AlwaysOnTopButton(topmost), interaction, mut bg) in &mut p.p2() {
        style_segment(*topmost == settings.config.always_on_top, *interaction, &mut bg);
    }
    for (AlertFilterButton(kind), interaction, mut bg) in &mut p.p3() {
        let on = match kind {
            AlertFilterKind::Fights => radar.filters.fights,
            AlertFilterKind::Urn => radar.filters.urn,
            AlertFilterKind::Patron => radar.filters.patron,
            AlertFilterKind::MidBoss => radar.filters.midboss,
        };
        style_segment(on, *interaction, &mut bg);
    }
    for (ParticlesButton(want), interaction, mut bg) in &mut p.p4() {
        style_segment(*want == perf.particles_enabled, *interaction, &mut bg);
    }
}

pub(super) fn refresh_settings_graphics(
    director: Res<Director>,
    settings: Res<UiSettings>,
    perf: Res<PerformanceSettings>,
    phone: Res<PhoneMirror>,
    focus: Res<InputFocus>,
    mut p2: SettingsGraphicsParam,
) {
    if !settings.open {
        return;
    }
    for (CadencePreset(preset), interaction, mut bg) in &mut p2.p0() {
        style_segment(*preset == perf.cadence, *interaction, &mut bg);
    }
    for (FpsPresetButton(cap), interaction, mut bg) in &mut p2.p1() {
        style_segment(*cap == perf.fps_cap, *interaction, &mut bg);
    }
    let eff_tile_w = perf.effective_max_tile_size().x;
    for (TileResButton(w), interaction, mut bg) in &mut p2.p2() {
        style_segment(*w == eff_tile_w, *interaction, &mut bg);
    }
    let eff_bloom = perf.effective_bloom();
    for (BloomOverrideButton(v), interaction, mut bg) in &mut p2.p3() {
        style_segment(*v == eff_bloom, *interaction, &mut bg);
    }
    let eff_dist = perf.effective_preview_distance(director.preview_distance);
    for (DrawDistButton(d), interaction, mut bg) in &mut p2.p4() {
        style_segment((*d - eff_dist).abs() < 0.5, *interaction, &mut bg);
    }
    if let Ok((entity, interaction, mut border)) = p2.p5().single_mut() {
        let focused = focus.0 == Some(entity);
        let col = if focused {
            ON_AIR_BLUE
        } else if matches!(*interaction, Interaction::Hovered | Interaction::Pressed) {
            INPUT_EDGE
        } else {
            EDGE
        };
        border.set_if_neq(BorderColor::all(col));
    }
    for (PhoneToggleButton(val), interaction, mut bg) in &mut p2.p6() {
        style_segment(*val == phone.enabled, *interaction, &mut bg);
    }
    for (ShowFpsButton(val), interaction, mut bg) in &mut p2.p7() {
        style_segment(*val == settings.config.show_fps, *interaction, &mut bg);
    }
}

/// Applies subtle desktop hover/pressed states to action buttons and updates the native OS cursor.
pub(super) fn refresh_interactive_chrome(
    mut commands: Commands,
    director: Res<Director>,
    windows: Query<Entity, With<PrimaryWindow>>,
    mut last_cursor: Local<Option<SystemCursorIcon>>,
    mut p: ChromeButtonsParam,
) {
    for (interaction, mut bg) in &mut p.p0() {
        let col = match *interaction {
            Interaction::Pressed => BUTTON_PRESSED,
            Interaction::Hovered => BUTTON_HOVER,
            Interaction::None => Color::NONE,
        };
        bg.set_if_neq(BackgroundColor(col));
    }
    for (interaction, mut bg, mut border) in &mut p.p1() {
        let (bg_col, bdr_col) = match *interaction {
            Interaction::Pressed => (BUTTON_PRESSED, INPUT_EDGE),
            Interaction::Hovered => (BUTTON_HOVER, INPUT_EDGE),
            Interaction::None => (BUTTON_BG, EDGE),
        };
        bg.set_if_neq(BackgroundColor(bg_col));
        border.set_if_neq(BorderColor::all(bdr_col));
    }
    for (interaction, mut bg) in &mut p.p2() {
        let col = match *interaction {
            Interaction::Pressed => BUTTON_HOVER,
            Interaction::Hovered => NAV_ACTIVE_BG,
            Interaction::None => Color::NONE,
        };
        bg.set_if_neq(BackgroundColor(col));
    }
    for (interaction, mut bg) in &mut p.p3() {
        let col = match *interaction {
            Interaction::Pressed => SEGMENT_ACTIVE,
            Interaction::Hovered => BUTTON_HOVER,
            Interaction::None => Color::NONE,
        };
        bg.set_if_neq(BackgroundColor(col));
    }

    let text_hover = p
        .p4()
        .iter()
        .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed));
    let tile_hover = p.p6().iter().any(|(TileFrame(slot), i)| {
        matches!(*i, Interaction::Hovered | Interaction::Pressed)
            && director
                .timeline
                .shown
                .get(*slot)
                .and_then(|p| p.as_ref())
                .is_some()
    });
    let pointer_hover = !text_hover
        && (tile_hover
            || p.p5()
                .iter()
                .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed)));
    let desired_cursor = if text_hover {
        SystemCursorIcon::Text
    } else if pointer_hover {
        SystemCursorIcon::Pointer
    } else {
        SystemCursorIcon::Default
    };
    if *last_cursor != Some(desired_cursor)
        && let Ok(win_entity) = windows.single()
    {
        *last_cursor = Some(desired_cursor);
        commands
            .entity(win_entity)
            .insert(CursorIcon::System(desired_cursor));
    }
}

#[derive(Default)]
pub(super) struct TileAnimState {
    scrim_alpha: [f32; SLOT_COUNT],
    last_cue_key: Option<(usize, CuePhase)>,
    bloom_timer: f32,
}

#[derive(SystemParam)]
pub(super) struct TileQueries<'w, 's> {
    frames: Query<
        'w,
        's,
        (&'static TileFrame, &'static Interaction, &'static mut BorderColor, &'static mut Node),
        (
            (
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    scrims: Query<
        'w,
        's,
        (&'static TileScrim, &'static mut BackgroundColor),
        (
            (
                Without<TileFrame>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    rings: Query<
        'w,
        's,
        (
            &'static TileCueRing,
            &'static mut Visibility,
            &'static mut Node,
            &'static mut BorderColor,
            &'static mut BackgroundColor,
        ),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    inner_glows: Query<
        'w,
        's,
        (&'static TileCueInnerGlow, &'static mut Visibility, &'static mut BorderColor),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    tracks: Query<
        'w,
        's,
        (&'static TileTimerTrack, &'static mut Visibility),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    bars: Query<
        'w,
        's,
        (&'static TileTimerBar, &'static mut Node, &'static mut BackgroundColor),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    on_air: Query<
        'w,
        's,
        (&'static TileOnAir, &'static mut Visibility),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    cue_badges: Query<
        'w,
        's,
        (&'static TileCueBadge, &'static mut Visibility, &'static mut BackgroundColor),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    cue_texts: Query<
        'w,
        's,
        (&'static TileCueText, &'static mut Text),
        (Without<HeroName>, Without<TileRespawnText>, Without<TileNumberText>),
    >,
    sec_dots: Query<
        'w,
        's,
        (&'static TileSecondaryDot, &'static mut Visibility),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    captions: Query<
        'w,
        's,
        (&'static HeroCaption, &'static mut Visibility),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<TileRespawnBadge>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    heroes: Query<
        'w,
        's,
        (&'static HeroName, &'static mut Text),
        (Without<TileCueText>, Without<TileRespawnText>, Without<TileNumberText>),
    >,
    number_texts: Query<
        'w,
        's,
        (&'static TileNumberText, &'static mut Text),
        (Without<TileCueText>, Without<HeroName>, Without<TileRespawnText>),
    >,
    hero_icons: Query<
        'w,
        's,
        (
            &'static HeroIconNode,
            &'static mut ImageNode,
            &'static mut Visibility,
            &'static mut Node,
        ),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<TileRespawnBadge>,
            ),
        ),
    >,
    respawn_badges: Query<
        'w,
        's,
        (&'static TileRespawnBadge, &'static mut Visibility),
        (
            (
                Without<TileFrame>,
                Without<TileScrim>,
                Without<TileCueRing>,
                Without<TileCueInnerGlow>,
                Without<TileTimerTrack>,
                Without<TileTimerBar>,
            ),
            (
                Without<TileOnAir>,
                Without<TileCueBadge>,
                Without<TileSecondaryDot>,
                Without<HeroCaption>,
                Without<HeroIconNode>,
            ),
        ),
    >,
    respawn_texts: Query<
        'w,
        's,
        (&'static TileRespawnText, &'static mut Text),
        (Without<TileCueText>, Without<HeroName>, Without<TileNumberText>),
    >,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh_tiles(
    time: Res<Time>,
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    radar: Res<RadarState>,
    settings: Res<UiSettings>,
    bank_cols: Res<GridBankColumns>,
    mut icons: Option<ResMut<HeroIcons>>,
    mut images: Option<ResMut<Assets<Image>>>,
    mut last_icon_hero: Local<[u32; SLOT_COUNT]>,
    mut anim: Local<TileAnimState>,
    mut q: TileQueries,
) {
    let dt = time.delta_secs().clamp(0.0, 0.1);

    let live_slot = if director.demo_stream.is_some() {
        director.demo_pov
    } else {
        bridge.as_deref().and_then(|b| {
            if !b.connected || !b.is_spectator || b.is_freecam {
                return None;
            }
            b.unique_target(&director)
        })
    };

    let primary = radar.primary;
    let secondary = radar.secondary;

    let cue_key = primary.map(|c| (c.slot, c.phase));
    if cue_key != anim.last_cue_key {
        if let Some((_, phase)) = cue_key {
            match phase {
                CuePhase::Prime => anim.bloom_timer = 0.36,
                CuePhase::HeadsUp => anim.bloom_timer = 0.24,
                CuePhase::Active => {}
            }
        }
        anim.last_cue_key = cue_key;
    }
    if anim.bloom_timer > 0.0 {
        anim.bloom_timer = (anim.bloom_timer - dt).max(0.0);
    }
    let bloom_t = (anim.bloom_timer / 0.36).clamp(0.0, 1.0);
    let bloom_ease = bloom_t * bloom_t;

    let bg_dim = match primary.map(|c| c.phase) {
        None => 0.0,
        Some(CuePhase::HeadsUp) => 0.34,
        Some(CuePhase::Prime | CuePhase::Active) => 0.58,
    };

    let alpha_step = 1.0 - (-dt / 0.11).exp();
    for slot in 0..SLOT_COUNT {
        let player = director.timeline.shown[slot].as_ref();
        let is_live = live_slot == Some(slot);
        let is_cue = primary.is_some_and(|c| c.slot == slot);
        let target = if let Some(p) = player {
            if !p.alive() {
                // Dead-tile grading (contrast + cool desaturation + vignette) is handled purely
                // in the GPU tonemap shader so no muddy flat UI quad washes out shadow depth.
                0.0
            } else if is_cue || is_live {
                0.0
            } else {
                bg_dim
            }
        } else {
            0.0
        };
        let next = anim.scrim_alpha[slot] + (target - anim.scrim_alpha[slot]) * alpha_step;
        anim.scrim_alpha[slot] = if (next - target).abs() < 0.004 {
            target
        } else {
            next
        };
    }

    for (TileScrim(slot), mut bg) in &mut q.scrims {
        bg.set_if_neq(BackgroundColor(Color::srgba(
            0.02,
            0.025,
            0.035,
            anim.scrim_alpha[*slot],
        )));
    }

    let (topbar_t2, topbar_t3) = if director.demo_stream.is_none()
        && let Some(b) = bridge.as_deref()
        && b.connected
        && b.is_spectator
    {
        (b.topbar_team2.as_slice(), b.topbar_team3.as_slice())
    } else {
        (&[][..], &[][..])
    };
    let ranks = compute_topbar_ranks(&director.timeline.shown, topbar_t2, topbar_t3, |p| {
        director.hero_name(p)
    });
    let max_per_team = effective_per_team(&director.timeline.shown);

    for (TileFrame(slot), interaction, mut border, mut node) in &mut q.frames {
        let team = *slot / 6;
        let rank = ranks[*slot];
        let desired_disp = if rank < max_per_team {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != desired_disp {
            node.display = desired_disp;
        }
        if !director.focus {
            let cols = bank_cols.0.get(team).copied().unwrap_or(2).max(1);
            let want_col = GridPlacement::start((rank % cols) as i16 + 1);
            let want_row = GridPlacement::start((rank / cols) as i16 + 1);
            if node.grid_column != want_col {
                node.grid_column = want_col;
            }
            if node.grid_row != want_row {
                node.grid_row = want_row;
            }
        }
        let is_live = live_slot == Some(*slot);
        let is_sec = secondary == Some(*slot);
        let is_pending_dbl = !settings.open
            && settings
                .pending_double_click
                .is_some_and(|(s, at)| s == *slot && at.elapsed().as_millis() <= 500);
        let is_hovered = !settings.open
            && director.timeline.shown[*slot].is_some()
            && matches!(*interaction, Interaction::Hovered | Interaction::Pressed);
        let color = if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let base = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else {
                CUE_PRIME
            };
            if bloom_ease > 0.01 {
                base.mix(&CUE_BLOOM, bloom_ease * 0.85)
            } else {
                base
            }
        } else if is_live {
            ON_AIR_BLUE
        } else if is_pending_dbl {
            ON_AIR_BLUE.with_alpha(0.85)
        } else if is_sec {
            CUE_SECONDARY
        } else if is_hovered {
            INPUT_EDGE
        } else {
            EDGE
        };
        border.set_if_neq(BorderColor::all(color));
    }

    for (TileCueRing(slot), mut vis, mut node, mut border, mut bg) in &mut q.rings {
        let is_live = live_slot == Some(*slot);
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            vis.set_if_neq(Visibility::Inherited);
            let (thick, base, flash_alpha) = if cue.phase == CuePhase::HeadsUp {
                (4.0, CUE_AMBER, bloom_ease * 0.10)
            } else {
                (5.0, CUE_PRIME, bloom_ease * 0.22)
            };
            let desired_border = UiRect::all(px(thick));
            if node.border != desired_border {
                node.border = desired_border;
            }
            let ring_col = if bloom_ease > 0.01 {
                base.mix(&CUE_BLOOM, bloom_ease * 0.90)
            } else {
                base
            };
            border.set_if_neq(BorderColor::all(ring_col));
            let tint = if flash_alpha > 0.005 {
                Color::srgba(1.0, 0.92, 0.55, flash_alpha)
            } else {
                Color::NONE
            };
            bg.set_if_neq(BackgroundColor(tint));
        } else if is_live && director.timeline.shown[*slot].is_some() {
            vis.set_if_neq(Visibility::Inherited);
            let desired_border = UiRect::all(px(3.0));
            if node.border != desired_border {
                node.border = desired_border;
            }
            border.set_if_neq(BorderColor::all(ON_AIR_BLUE));
            bg.set_if_neq(BackgroundColor(Color::NONE));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    // Keep a single crisp broadcast cue border (no double orange-inside-yellow halo).
    for (_, mut vis, _) in &mut q.inner_glows {
        vis.set_if_neq(Visibility::Hidden);
    }

    for (TileTimerTrack(slot), mut vis) in &mut q.tracks {
        let show = primary.is_some_and(|c| c.slot == *slot);
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    for (TileTimerBar(slot), mut node, mut bg) in &mut q.bars {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let w = percent((cue.progress.clamp(0.0, 1.0) * 100.0).max(2.0));
            if node.width != w {
                node.width = w;
            }
            let col = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else if bloom_ease > 0.01 {
                CUE_PRIME.mix(&CUE_BLOOM, bloom_ease * 0.70)
            } else {
                CUE_PRIME
            };
            bg.set_if_neq(BackgroundColor(col));
        }
    }

    for (TileOnAir(slot), mut vis) in &mut q.on_air {
        let show = live_slot == Some(*slot) && director.timeline.shown[*slot].is_some();
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    for (TileCueBadge(slot), mut vis, mut bg) in &mut q.cue_badges {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            vis.set_if_neq(Visibility::Inherited);
            let col = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else if bloom_ease > 0.01 {
                CUE_PRIME.mix(&CUE_BLOOM, bloom_ease * 0.65)
            } else {
                CUE_PRIME
            };
            bg.set_if_neq(BackgroundColor(col));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    let jump_vk = settings.config.jump_cue_vk;
    for (TileCueText(slot), mut txt) in &mut q.cue_texts {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let desired = if cue.phase == CuePhase::HeadsUp || jump_vk == 0 {
                cue.kind.label().to_owned()
            } else if jump_vk == 0x20 {
                cue.kind.prime_label().to_owned()
            } else {
                format!(
                    "{} · {}",
                    cue.kind.label(),
                    platform::vk_display_name(jump_vk).to_ascii_uppercase()
                )
            };
            if txt.0 != desired {
                txt.0 = desired;
            }
        }
    }

    for (TileSecondaryDot(slot), mut vis) in &mut q.sec_dots {
        let show = secondary == Some(*slot)
            && live_slot != Some(*slot)
            && primary.is_none_or(|c| c.slot != *slot);
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    for (HeroCaption(slot), mut vis) in &mut q.captions {
        let show = director.timeline.shown[*slot].is_some();
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    for (HeroName(slot), mut txt) in &mut q.heroes {
        let name = director.timeline.shown[*slot]
            .as_ref()
            .map_or("", |p| director.hero_name(p));
        if txt.0 != name {
            txt.0 = name.to_owned();
        }
    }
    for (TileNumberText(slot), mut txt) in &mut q.number_texts {
        let team = *slot / 6;
        let num = display_slot_number(team, ranks[*slot], max_per_team);
        let desired = num.to_string();
        if txt.0 != desired {
            txt.0 = desired;
        }
    }

    // Hero small portrait icon from pak01_dir.vpk (`<hero>_sm_psd.vtex_c`) left of hero name.
    if let (Some(icons), Some(images)) = (icons.as_deref_mut(), images.as_deref_mut()) {
        for (HeroIconNode(slot), mut img_node, mut vis, mut node) in &mut q.hero_icons {
            let hero_id = director.timeline.shown[*slot].as_ref().map_or(0, |p| p.hero);
            if hero_id != last_icon_hero[*slot] {
                last_icon_hero[*slot] = hero_id;
                if let Some(handle) = icons.get(hero_id, images) {
                    img_node.image = handle;
                    vis.set_if_neq(Visibility::Inherited);
                    if node.display != Display::Flex {
                        node.display = Display::Flex;
                    }
                } else {
                    vis.set_if_neq(Visibility::Hidden);
                    if node.display != Display::None {
                        node.display = Display::None;
                    }
                }
            } else if hero_id == 0 {
                vis.set_if_neq(Visibility::Hidden);
                if node.display != Display::None {
                    node.display = Display::None;
                }
            }
        }
    }

    // Respawn countdown pill in the bottom-right corner when a hero is dead.
    for (TileRespawnBadge(slot), mut vis) in &mut q.respawn_badges {
        let dead = director.timeline.shown[*slot]
            .as_ref()
            .is_some_and(|p| !p.alive());
        vis.set_if_neq(if dead {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    for (TileRespawnText(slot), mut txt) in &mut q.respawn_texts {
        let label = director.timeline.shown[*slot]
            .as_ref()
            .filter(|p| !p.alive())
            .map_or_else(String::new, |p| match p.respawn_secs {
                Some(s) if s >= 0.5 => format!("{}s", s.ceil() as u32),
                Some(_) => "1s".to_owned(),
                None => "DEAD".to_owned(),
            });
        if txt.0 != label {
            txt.0 = label;
        }
    }
}
