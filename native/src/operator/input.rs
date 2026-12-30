//! Input handling:
//! - Left-click any tile -> switch Deadlock camera (`spec_target`)
//! - Right-click any tile -> instant Dismiss (15s)
//! - Zero hardcoded keyboard shortcuts: Jump / Previous Camera / Dismiss / Toggle Alerts
//!   are fully rebindable in `Settings -> Hotkeys` and work globally even while Deadlock is focused.

use super::{
    phone::PhoneMirror,
    settings::{SoundPreset, UiSettings},
    *,
};
use crate::{
    SLOT_COUNT,
    app_update::AppUpdater,
    bridge::DeadlockBridge,
    director::Director,
    dlns::radar::{RadarMode, RadarState},
    ingest::Relay,
    mod_install::ModInstaller,
    perf::{PerformanceSettings, parse_fps_cap},
    platform,
    scene::map::{AsyncMapLoader, MidtownReady, PendingStartSource},
};
use bevy::{
    app::AppExit,
    ecs::system::SystemParam,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    input_focus::InputFocus,
    prelude::*,
    window::{PrimaryWindow, WindowLevel},
};
use std::{
    path::PathBuf,
    sync::{Mutex, mpsc::Receiver},
    time::Instant,
};

const DOUBLE_CLICK_WINDOW_MS: u128 = 500;

#[derive(Default)]
pub(super) struct InputLocalState {
    synced_match: Option<u64>,
    volume_dragging: bool,
    demo_pick_rx: Option<Mutex<Receiver<anyhow::Result<Option<PathBuf>>>>>,
    audio_pick_rx: Option<Mutex<Receiver<anyhow::Result<Option<PathBuf>>>>>,
}

#[derive(Resource, Default)]
pub(super) struct Search {
    pub(super) value: String,
    pub(super) caret: usize,
    pub(super) select_all: bool,
    pub(super) error: Option<&'static str>,
    pub(super) relay: Option<Relay>,
}

#[derive(Resource)]
pub(super) struct FpsInput {
    pub(super) value: String,
    pub(super) caret: usize,
    pub(super) select_all: bool,
    pub(super) error: Option<&'static str>,
    pub(super) dirty: bool,
}

impl Default for FpsInput {
    fn default() -> Self {
        Self {
            value: crate::perf::DEFAULT_FPS_CAP.to_string(),
            caret: 2,
            select_all: false,
            error: None,
            dirty: false,
        }
    }
}

impl FpsInput {
    pub(super) fn sync_from_cap(&mut self, cap: Option<u32>) {
        self.value = cap.map_or_else(|| "0".to_owned(), |c| c.to_string());
        self.caret = self.value.len();
        self.select_all = false;
        self.error = None;
        self.dirty = false;
    }

    fn commit(&mut self, perf: &mut PerformanceSettings, settings: &mut UiSettings) -> bool {
        match parse_fps_cap(&self.value) {
            Ok(cap) => {
                perf.fps_cap = cap;
                settings.config.fps_cap = cap;
                settings.save();
                self.sync_from_cap(cap);
                true
            }
            Err(err) => {
                self.error = Some(err);
                false
            }
        }
    }
}

#[derive(SystemParam)]
pub(super) struct ButtonQueries<'w, 's> {
    tiles: Query<'w, 's, (&'static TileFrame, &'static Interaction)>,
    match_field: Query<'w, 's, (Entity, &'static Interaction), With<MatchField>>,
    retry_feed_btn: Query<'w, 's, &'static Interaction, With<RetryFeedButton>>,
    app_update_notice_btn: Query<'w, 's, &'static Interaction, With<AppUpdateNoticeButton>>,
    app_update_dismiss_btn: Query<'w, 's, &'static Interaction, With<AppUpdateDismissButton>>,
    setup_bridge_btn: Query<'w, 's, &'static Interaction, With<SetupBridgeButton>>,
    condebug_notice_btn: Query<'w, 's, &'static Interaction, With<CondebugNoticeButton>>,
    condebug_dismiss_btn: Query<'w, 's, &'static Interaction, With<CondebugNoticeDismissButton>>,
    hotkeys_notice_btn: Query<'w, 's, &'static Interaction, With<HotkeysNoticeButton>>,
    hotkeys_dismiss_btn: Query<'w, 's, &'static Interaction, With<HotkeysNoticeDismissButton>>,
    settings_open_btn: Query<'w, 's, &'static Interaction, With<SettingsOpenButton>>,
    settings_backdrop: Query<'w, 's, &'static Interaction, With<SettingsBackdrop>>,
    settings_panel: Query<'w, 's, &'static Interaction, With<SettingsPanel>>,
    settings_close_btn: Query<'w, 's, &'static Interaction, With<SettingsCloseButton>>,
    tab_btns: Query<'w, 's, (&'static SettingsTabButton, &'static Interaction)>,
    demo_pause_btn: Query<'w, 's, &'static Interaction, With<DemoPauseButton>>,
    demo_speed_btn: Query<'w, 's, &'static Interaction, With<DemoSpeedButton>>,
    demo_stop_btn: Query<'w, 's, &'static Interaction, With<DemoStopButton>>,
}

#[derive(SystemParam)]
pub(super) struct AlertsHotkeyQueries<'w, 's> {
    mod_install_btn: Query<'w, 's, &'static Interaction, With<ModInstallButton>>,
    mod_uninstall_btn: Query<'w, 's, &'static Interaction, With<ModUninstallButton>>,
    app_update_action_btn: Query<'w, 's, &'static Interaction, With<AppUpdateActionButton>>,
    tile_click_btns: Query<'w, 's, (&'static TileClickModeButton, &'static Interaction)>,
    always_on_top_btns: Query<'w, 's, (&'static AlwaysOnTopButton, &'static Interaction)>,
    alerts_enable: Query<'w, 's, (&'static AlertsEnableButton, &'static Interaction)>,
    alert_filters: Query<'w, 's, (&'static AlertFilterButton, &'static Interaction)>,
    fight_behavior: Query<'w, 's, (&'static FightBehaviorButton, &'static Interaction)>,
    sound_presets: Query<'w, 's, (&'static SoundPresetButton, &'static Interaction)>,
    volume_slider: Query<
        'w,
        's,
        (&'static Interaction, &'static ComputedNode, &'static UiGlobalTransform),
        With<VolumeSliderTrack>,
    >,
    custom_sound_btn: Query<'w, 's, &'static Interaction, With<CustomSoundPickButton>>,
    sound_test_btn: Query<'w, 's, &'static Interaction, With<SoundTestButton>>,
    global_hk_btns: Query<'w, 's, (&'static GlobalHotkeysButton, &'static Interaction)>,
    hk_bind_btns: Query<'w, 's, (&'static HotkeyBindButton, &'static Interaction)>,
    hk_clear_btns: Query<'w, 's, (&'static HotkeyClearButton, &'static Interaction)>,
}

#[derive(SystemParam)]
pub(super) struct GraphicsDevQueries<'w, 's> {
    cadence_btns: Query<'w, 's, (&'static CadencePreset, &'static Interaction)>,
    fps_presets: Query<'w, 's, (&'static FpsPresetButton, &'static Interaction)>,
    fps_field: Query<'w, 's, (Entity, &'static Interaction), With<FpsField>>,
    tile_res_btns: Query<'w, 's, (&'static TileResButton, &'static Interaction)>,
    bloom_btns: Query<'w, 's, (&'static BloomOverrideButton, &'static Interaction)>,
    particles_btns: Query<'w, 's, (&'static ParticlesButton, &'static Interaction)>,
    draw_dist_btns: Query<'w, 's, (&'static DrawDistButton, &'static Interaction)>,
    open_demo_btn: Query<'w, 's, &'static Interaction, With<OpenDemoButton>>,
    phone_btns: Query<'w, 's, (&'static PhoneToggleButton, &'static Interaction)>,
    phone_copy_btn: Query<'w, 's, &'static Interaction, With<PhoneUrlCopyButton>>,
    show_fps_btns: Query<'w, 's, (&'static ShowFpsButton, &'static Interaction)>,
    open_logs_btn: Query<'w, 's, &'static Interaction, With<OpenLogsButton>>,
}

#[derive(SystemParam)]
pub(super) struct InputStateParams<'w> {
    focus: ResMut<'w, InputFocus>,
    search: ResMut<'w, Search>,
    fps_input: ResMut<'w, FpsInput>,
    director: ResMut<'w, Director>,
    bridge: Option<ResMut<'w, DeadlockBridge>>,
    radar: ResMut<'w, RadarState>,
    settings: ResMut<'w, UiSettings>,
    mod_installer: ResMut<'w, ModInstaller>,
    app_updater: ResMut<'w, AppUpdater>,
    app_exit: MessageWriter<'w, AppExit>,
    phone: ResMut<'w, PhoneMirror>,
    perf: Option<ResMut<'w, PerformanceSettings>>,
    map: Res<'w, MidtownReady>,
    map_loader: Option<ResMut<'w, AsyncMapLoader>>,
}

fn switch_to_slot(slot: usize, director: &mut Director, bridge: Option<&mut DeadlockBridge>) {
    if slot >= SLOT_COUNT {
        return;
    }
    if director.demo_stream.is_some() {
        director.demo_pov = Some(slot);
        return;
    }
    if let (Some(player), Some(bridge)) = (director.timeline.shown[slot].as_ref(), bridge) {
        // Prefer the current client-time pawn_index (`shown`) so `spec_target` matches
        // the live Deadlock client even if the pawn index changes in the +20s lookahead.
        let target = if player.pawn_index > 0 {
            player
        } else {
            director
                .timeline
                .newest_live_player(slot)
                .filter(|newest| player.same_player(newest) && newest.pawn_index > 0)
                .unwrap_or(player)
        };
        bridge.spectate_player(slot, target, director.hero_name(target));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn input(
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut st: InputStateParams,
    btns: ButtonQueries,
    ah: AlertsHotkeyQueries,
    gd: GraphicsDevQueries,
    mut local: Local<InputLocalState>,
) {
    let focus = &mut st.focus;
    let search = &mut st.search;
    let fps_input = &mut st.fps_input;
    let director = &mut st.director;
    let bridge = &mut st.bridge;
    let radar = &mut st.radar;
    let settings = &mut st.settings;
    let mod_installer = &mut st.mod_installer;
    let app_updater = &mut st.app_updater;
    let phone = &mut st.phone;
    let perf = &mut st.perf;
    let map = &st.map;
    let map_loader = &mut st.map_loader;

    mod_installer.poll();
    app_updater.poll();
    if app_updater.exit_requested {
        st.app_exit.write(AppExit::Success);
        return;
    }

    // Poll non-blocking file picker dialogs so live feeds & bridge never freeze.
    if let Some(rx) = &local.demo_pick_rx
        && let Some(res) = rx.lock().ok().and_then(|r| r.try_recv().ok())
    {
        local.demo_pick_rx = None;
        if let Ok(Some(path)) = res {
            crate::session_log::info("FEED", &format!("opening demo {}", path.display()));
            radar.clear();
            settings.clear_camera_history();
            if map.ready() {
                director.open_demo_stream(path);
            } else if let Some(loader) = map_loader.as_deref_mut() {
                loader.set_pending_source(PendingStartSource::DemoStream(path));
                director.status = "Queued replay (waiting for Midtown map…)".into();
            }
            settings.open = false;
            focus.0 = None;
        }
    }
    if let Some(rx) = &local.audio_pick_rx
        && let Some(res) = rx.lock().ok().and_then(|r| r.try_recv().ok())
    {
        local.audio_pick_rx = None;
        if let Ok(Some(path)) = res {
            settings.config.custom_sound_path = Some(path.to_string_lossy().into_owned());
            settings.config.sound_preset = SoundPreset::Custom;
            settings.save();
            settings.play_cue_sound(&director.assets);
        }
    }

    let now = Instant::now();
    if settings
        .pending_double_click
        .is_some_and(|(_, at)| now.duration_since(at).as_millis() > DOUBLE_CLICK_WINDOW_MS)
    {
        settings.pending_double_click = None;
    }

    let window_focused = windows.single().ok().is_some_and(|w| w.focused);
    let match_entry = btns.match_field.iter().next();
    let fps_entry = gd.fps_field.iter().next();
    let match_entity = match_entry.map(|(e, _)| e);
    let fps_entity = fps_entry.map(|(e, _)| e);

    // Clear text focus immediately when Alt-Tabbing to Deadlock so global hotkeys
    // and non-activating tile clicks (`MA_NOACTIVATE`) stay active!
    if !window_focused && focus.0.is_some() {
        if fps_entity.is_some()
            && focus.0 == fps_entity
            && let Some(perf) = perf.as_deref_mut()
            && fps_input.dirty
            && !fps_input.commit(perf, settings)
        {
            fps_input.sync_from_cap(perf.fps_cap);
        }
        focus.0 = None;
    }

    // Keep the Match ID field populated when a match was opened via CLI (--match / --broadcast-url).
    if director.active_match != local.synced_match {
        local.synced_match = director.active_match;
        if let Some(id) = director.active_match
            && focus.0 != match_entity
            && search.value.is_empty()
        {
            search.value = id.to_string();
            search.caret = search.value.len();
            search.relay = director.active_relay.clone();
            search.error = None;
        }
    }

    // Track live POV changes so `Previous Camera` returns to the prior watched camera.
    let current_live = if director.demo_stream.is_some() {
        director.demo_pov
    } else {
        bridge.as_deref().and_then(|b| {
            if !b.connected || !b.is_spectator || b.is_freecam {
                return None;
            }
            b.unique_target(director)
        })
    };
    if let Some(cur) = current_live
        && settings.last_live_slot != Some(cur)
    {
        if let Some(prev) = settings.last_live_slot {
            settings.previous_slot = Some(prev);
        }
        settings.last_live_slot = Some(cur);
    }

    // 1. Poll user-configured global hotkeys (works even when Deadlock is focused!) & rebind capture
    let hk = settings.poll_hotkeys(window_focused, focus.0.is_some());
    let [jump_fired, back_fired, dismiss_fired, mute_fired] = hk.fired;
    if !settings.open {
        if jump_fired && let Some(cue) = radar.primary {
            if let Some(cur) = current_live
                && cur != cue.slot
            {
                settings.previous_slot = Some(cur);
            }
            switch_to_slot(cue.slot, director, bridge.as_deref_mut());
        }
        if back_fired
            && settings
                .last_back_trigger
                .is_none_or(|t| now.duration_since(t).as_millis() >= 350)
            && let Some(prev) = settings.previous_slot
        {
            settings.last_back_trigger = Some(now);
            if let Some(cur) = current_live
                && cur != prev
            {
                settings.previous_slot = Some(cur);
            }
            switch_to_slot(prev, director, bridge.as_deref_mut());
        }
        if dismiss_fired {
            radar.dismiss_active(now);
        }
        if mute_fired {
            radar.muted = !radar.muted;
            settings.config.radar_muted = radar.muted;
            settings.save();
        }
    }

    if !settings.open || settings.tab != settings::SettingsTab::Alerts {
        local.volume_dragging = false;
    }

    // 2. Right-click handling (when settings closed):
    //    - RMB on `Add -condebug` or `Set up hotkeys` notice -> never show again (persisted)
    //    - RMB on any hovered camera tile -> instant Dismiss (15s)
    if !settings.open && mouse.just_pressed(MouseButton::Right) {
        if btns
            .condebug_notice_btn
            .iter()
            .chain(btns.condebug_dismiss_btn.iter())
            .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed))
        {
            settings.config.condebug_notice_dismissed = true;
            settings.save();
        } else if btns
            .hotkeys_notice_btn
            .iter()
            .chain(btns.hotkeys_dismiss_btn.iter())
            .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed))
        {
            settings.config.hotkeys_notice_dismissed = true;
            settings.save();
        } else {
            for (TileFrame(slot), interaction) in &btns.tiles {
                if matches!(*interaction, Interaction::Hovered | Interaction::Pressed) {
                    radar.dismiss_slot(*slot, now);
                    break;
                }
            }
        }
    }

    // 3. Left-click handling
    if mouse.just_pressed(MouseButton::Left) {
        let was_fps = fps_entity.is_some() && focus.0 == fps_entity;
        let mut handled_ui = false;

        if btns.retry_feed_btn.iter().any(|i| *i == Interaction::Pressed) {
            focus.0 = None;
            radar.clear();
            settings.clear_camera_history();
            director.retry_active();
        } else if btns.app_update_dismiss_btn.iter().any(|i| *i == Interaction::Pressed) {
            if !app_updater.is_busy() {
                app_updater.dismissed_header = true;
            }
            focus.0 = None;
        } else if btns.app_update_notice_btn.iter().any(|i| *i == Interaction::Pressed) {
            focus.0 = None;
            if app_updater.is_busy() {
                settings.open = true;
                settings.tab = settings::SettingsTab::General;
                settings.rebinding = None;
            } else {
                // One-click update directly from the header notification pill.
                app_updater.trigger_primary_action();
            }
        } else if btns.setup_bridge_btn.iter().any(|i| *i == Interaction::Pressed) {
            focus.0 = None;
            if mod_installer.is_busy() {
                settings.open = true;
                settings.tab = settings::SettingsTab::General;
                settings.rebinding = None;
            } else if mod_installer.needs_repair()
                || mod_installer.needs_update()
                || mod_installer.installed_name().is_none()
            {
                // One-click install/repair/update straight from the header pill.
                mod_installer.start_primary_action();
            } else {
                settings.open = true;
                settings.tab = settings::SettingsTab::General;
                settings.rebinding = None;
                mod_installer.refresh_scan();
            }
        } else if btns.condebug_dismiss_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.config.condebug_notice_dismissed = true;
            settings.save();
            focus.0 = None;
        } else if btns.condebug_notice_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.open = true;
            settings.tab = settings::SettingsTab::General;
            settings.rebinding = None;
            focus.0 = None;
        } else if btns.hotkeys_dismiss_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.config.hotkeys_notice_dismissed = true;
            settings.save();
            focus.0 = None;
        } else if btns.hotkeys_notice_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.open = true;
            settings.tab = settings::SettingsTab::Hotkeys;
            settings.rebinding = None;
            focus.0 = None;
        } else if btns.settings_open_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.open = !settings.open;
            if settings.open {
                mod_installer.refresh_scan();
            }
            settings.rebinding = None;
            focus.0 = None;
        } else if settings.open {
            let panel_hit = btns
                .settings_panel
                .iter()
                .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed));
            if btns.settings_close_btn.iter().any(|i| *i == Interaction::Pressed)
                || (!panel_hit && btns.settings_backdrop.iter().any(|i| *i == Interaction::Pressed))
            {
                settings.open = false;
                settings.rebinding = None;
                focus.0 = None;
            } else {
                for (SettingsTabButton(tab), i) in &btns.tab_btns {
                    if *i == Interaction::Pressed {
                        settings.tab = *tab;
                        settings.rebinding = None;
                        handled_ui = true;
                        break;
                    }
                }

                // General controls
                if !handled_ui && ah.mod_install_btn.iter().any(|i| *i == Interaction::Pressed) {
                    mod_installer.start_primary_action();
                    handled_ui = true;
                }
                if !handled_ui && ah.mod_uninstall_btn.iter().any(|i| *i == Interaction::Pressed) {
                    mod_installer.start_uninstall();
                    handled_ui = true;
                }
                if !handled_ui && ah.app_update_action_btn.iter().any(|i| *i == Interaction::Pressed) {
                    app_updater.trigger_primary_action();
                    handled_ui = true;
                }
                if !handled_ui {
                    for (TileClickModeButton(double_click), i) in &ah.tile_click_btns {
                        if *i == Interaction::Pressed {
                            settings.config.double_click_switch = *double_click;
                            settings.pending_double_click = None;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (AlwaysOnTopButton(topmost), i) in &ah.always_on_top_btns {
                        if *i == Interaction::Pressed {
                            settings.config.always_on_top = *topmost;
                            if let Ok(mut window) = windows.single_mut() {
                                window.window_level = if *topmost {
                                    WindowLevel::AlwaysOnTop
                                } else {
                                    WindowLevel::Normal
                                };
                            }
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }

                // Alerts & Audio controls
                if !handled_ui {
                    for (AlertsEnableButton(enable), i) in &ah.alerts_enable {
                        if *i == Interaction::Pressed {
                            radar.muted = !*enable;
                            settings.config.radar_muted = radar.muted;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (AlertFilterButton(kind), i) in &ah.alert_filters {
                        if *i == Interaction::Pressed {
                            match kind {
                                AlertFilterKind::Fights => {
                                    radar.filters.fights = !radar.filters.fights;
                                    settings.config.alert_fights = radar.filters.fights;
                                }
                                AlertFilterKind::Urn => {
                                    radar.filters.urn = !radar.filters.urn;
                                    settings.config.alert_urn = radar.filters.urn;
                                }
                                AlertFilterKind::Patron => {
                                    radar.filters.patron = !radar.filters.patron;
                                    settings.config.alert_patron = radar.filters.patron;
                                }
                                AlertFilterKind::MidBoss => {
                                    radar.filters.midboss = !radar.filters.midboss;
                                    settings.config.alert_midboss = radar.filters.midboss;
                                }
                            }
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (FightBehaviorButton(is_calm), i) in &ah.fight_behavior {
                        if *i == Interaction::Pressed {
                            let target = if *is_calm {
                                RadarMode::Calm
                            } else {
                                RadarMode::Balanced
                            };
                            if radar.mode != target {
                                radar.toggle_mode();
                            }
                            settings.config.radar_calm = *is_calm;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (SoundPresetButton(preset), i) in &ah.sound_presets {
                        if *i == Interaction::Pressed {
                            settings.config.sound_preset = *preset;
                            settings.save();
                            if *preset != SoundPreset::Off {
                                settings.play_cue_sound(&director.assets);
                            }
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui
                    && ah
                        .volume_slider
                        .iter()
                        .any(|(i, _, _)| *i == Interaction::Pressed)
                {
                    local.volume_dragging = true;
                    handled_ui = true;
                }
                if !handled_ui && ah.sound_test_btn.iter().any(|i| *i == Interaction::Pressed) {
                    settings.play_cue_sound(&director.assets);
                    handled_ui = true;
                }
                if !handled_ui && ah.custom_sound_btn.iter().any(|i| *i == Interaction::Pressed) {
                    if local.audio_pick_rx.is_none() {
                        local.audio_pick_rx = Some(Mutex::new(platform::pick_audio_file_async()));
                    }
                    handled_ui = true;
                }

                // Hotkeys controls
                if !handled_ui {
                    for (GlobalHotkeysButton(enable), i) in &ah.global_hk_btns {
                        if *i == Interaction::Pressed {
                            settings.config.global_hotkeys = *enable;
                            settings.rebinding = None;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (HotkeyBindButton(action), i) in &ah.hk_bind_btns {
                        if *i == Interaction::Pressed {
                            settings.start_rebind(*action);
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui {
                    for (HotkeyClearButton(action), i) in &ah.hk_clear_btns {
                        if *i == Interaction::Pressed {
                            settings.config.set_vk(*action, 0);
                            settings.rebinding = None;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }

                // Graphics controls
                if !handled_ui && let Some(perf) = perf.as_deref_mut() {
                    for (CadencePreset(preset), i) in &gd.cadence_btns {
                        if *i == Interaction::Pressed {
                            perf.set_cadence(*preset);
                            perf.tile_max_width_override = None;
                            perf.bloom_override = None;
                            perf.draw_distance_override = None;
                            perf.request_full_refresh();
                            settings.config.cadence = preset.label().to_ascii_lowercase();
                            settings.config.tile_max_width_override = None;
                            settings.config.bloom_override = None;
                            settings.config.draw_distance_override = None;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                    if !handled_ui {
                        for (FpsPresetButton(cap), i) in &gd.fps_presets {
                            if *i == Interaction::Pressed {
                                perf.fps_cap = *cap;
                                fps_input.sync_from_cap(*cap);
                                settings.config.fps_cap = *cap;
                                settings.save();
                                handled_ui = true;
                                break;
                            }
                        }
                    }
                    if !handled_ui {
                        for (TileResButton(w), i) in &gd.tile_res_btns {
                            if *i == Interaction::Pressed {
                                perf.tile_max_width_override = Some(*w);
                                perf.request_full_refresh();
                                settings.config.tile_max_width_override = Some(*w);
                                settings.save();
                                handled_ui = true;
                                break;
                            }
                        }
                    }
                    if !handled_ui {
                        for (BloomOverrideButton(v), i) in &gd.bloom_btns {
                            if *i == Interaction::Pressed {
                                perf.bloom_override = Some(*v);
                                perf.request_full_refresh();
                                settings.config.bloom_override = Some(*v);
                                settings.save();
                                handled_ui = true;
                                break;
                            }
                        }
                    }
                    if !handled_ui {
                        for (ParticlesButton(want), i) in &gd.particles_btns {
                            if *i == Interaction::Pressed {
                                perf.particles_enabled = *want;
                                perf.request_full_refresh();
                                settings.config.particles_enabled = *want;
                                settings.save();
                                handled_ui = true;
                                break;
                            }
                        }
                    }
                    if !handled_ui {
                        for (DrawDistButton(d), i) in &gd.draw_dist_btns {
                            if *i == Interaction::Pressed {
                                perf.draw_distance_override = Some(*d);
                                perf.request_full_refresh();
                                settings.config.draw_distance_override = Some(*d);
                                settings.save();
                                handled_ui = true;
                                break;
                            }
                        }
                    }
                }

                // Dev controls
                if !handled_ui && gd.open_demo_btn.iter().any(|i| *i == Interaction::Pressed) {
                    #[cfg(windows)]
                    if local.demo_pick_rx.is_none() {
                        local.demo_pick_rx =
                            Some(Mutex::new(platform::pick_rehearsal_demo_async()));
                    }
                    handled_ui = true;
                }
                if !handled_ui && gd.open_logs_btn.iter().any(|i| *i == Interaction::Pressed) {
                    platform::open_folder_in_explorer(&crate::session_log::log_dir());
                    handled_ui = true;
                }
                if !handled_ui {
                    for (PhoneToggleButton(want_on), i) in &gd.phone_btns {
                        if *i == Interaction::Pressed {
                            if *want_on && !phone.enabled {
                                phone.start();
                            } else if !*want_on && phone.enabled {
                                phone.toggle();
                            }
                            handled_ui = true;
                            break;
                        }
                    }
                }
                if !handled_ui && gd.phone_copy_btn.iter().any(|i| *i == Interaction::Pressed) {
                    if let Some(url) = phone.url.as_deref()
                        && platform::set_clipboard_text(url)
                    {
                        settings.phone_copied_until =
                            Some(now + std::time::Duration::from_secs(2));
                    }
                    handled_ui = true;
                }
                if !handled_ui {
                    for (ShowFpsButton(want_on), i) in &gd.show_fps_btns {
                        if *i == Interaction::Pressed {
                            settings.config.show_fps = *want_on;
                            settings.save();
                            handled_ui = true;
                            break;
                        }
                    }
                }

                // Focus FPS text input if clicked
                if !handled_ui
                    && let Some((entity, interaction)) = fps_entry
                    && *interaction == Interaction::Pressed
                {
                    focus.0 = Some(entity);
                    fps_input.caret = fps_input.value.len();
                    fps_input.select_all = !fps_input.value.is_empty();
                    fps_input.dirty = true;
                } else if handled_ui {
                    focus.0 = None;
                }
            }
        } else {
            // Modal closed: header demo controls, Match ID, or clicking any camera tile
            if btns.demo_pause_btn.iter().any(|i| *i == Interaction::Pressed) {
                if director.demo_stream.is_some() {
                    director.demo_paused = !director.demo_paused;
                }
                handled_ui = true;
            } else if btns.demo_speed_btn.iter().any(|i| *i == Interaction::Pressed) {
                if director.demo_stream.is_some() {
                    director.toggle_demo_speed();
                }
                handled_ui = true;
            } else if btns.demo_stop_btn.iter().any(|i| *i == Interaction::Pressed) {
                if director.demo_stream.is_some() {
                    radar.clear();
                    settings.clear_camera_history();
                    director.stop_demo_stream();
                }
                handled_ui = true;
            }

            let mut clicked_tile = false;
            if !handled_ui {
                for (TileFrame(slot), interaction) in &btns.tiles {
                    if *interaction == Interaction::Pressed {
                        clicked_tile = true;
                        let has_player = director
                            .timeline
                            .shown
                            .get(*slot)
                            .and_then(|p| p.as_ref())
                            .is_some();
                        if !settings.config.double_click_switch {
                            settings.pending_double_click = None;
                            switch_to_slot(*slot, director, bridge.as_deref_mut());
                        } else if has_player {
                            let is_double =
                                settings.pending_double_click.is_some_and(|(prev_slot, prev_at)| {
                                    prev_slot == *slot
                                        && now.duration_since(prev_at).as_millis()
                                            <= DOUBLE_CLICK_WINDOW_MS
                                });
                            if is_double {
                                settings.pending_double_click = None;
                                switch_to_slot(*slot, director, bridge.as_deref_mut());
                            } else {
                                settings.pending_double_click = Some((*slot, now));
                            }
                        } else {
                            settings.pending_double_click = None;
                        }
                        break;
                    }
                }
            }
            if !clicked_tile {
                settings.pending_double_click = None;
            }

            if handled_ui || clicked_tile {
                focus.0 = None;
            } else if let Some((entity, interaction)) = match_entry
                && *interaction == Interaction::Pressed
            {
                focus.0 = Some(entity);
                search.caret = search.value.len();
                search.select_all = false;
            } else {
                focus.0 = None;
            }
        }

        if was_fps
            && focus.0 != fps_entity
            && let Some(perf) = perf.as_deref_mut()
            && fps_input.dirty
            && !fps_input.commit(perf, settings)
        {
            fps_input.sync_from_cap(perf.fps_cap);
        }
    }

    // Continuous smooth drag for the Alert Volume slider (`0%..=100%`).
    if local.volume_dragging {
        if let Ok((_, computed, ui_gt)) = ah.volume_slider.single()
            && let Ok(window) = windows.single()
            && let Some(cursor) = window.physical_cursor_position()
            && let Some(norm) = computed.normalize_point(*ui_gt, cursor)
        {
            let vol = ((norm.x + 0.5).clamp(0.0, 1.0) * 100.0).round() as u8;
            settings.config.sound_volume = vol;
        }
        if !mouse.pressed(MouseButton::Left) {
            local.volume_dragging = false;
            settings.save();
            if settings.config.sound_volume > 0
                && settings.config.sound_preset != SoundPreset::Off
            {
                settings.play_cue_sound(&director.assets);
            }
        }
    }

    // Release mouse buttons if the user pressed on an unfocused MA_NOACTIVATE window
    // and released outside the window (where Win32 SetCapture cannot receive WM_*BUTTONUP).
    if !window_focused {
        if mouse.pressed(MouseButton::Left)
            && !mouse.just_pressed(MouseButton::Left)
            && !platform::is_logical_mouse_button_down(false)
        {
            mouse.release(MouseButton::Left);
        }
        if mouse.pressed(MouseButton::Right)
            && !mouse.just_pressed(MouseButton::Right)
            && !platform::is_logical_mouse_button_down(true)
        {
            mouse.release(MouseButton::Right);
        }
    }

    // 4. Close settings dialog on Esc (unless actively rebinding a key or Esc just cancelled rebind)
    if settings.open
        && settings.rebinding.is_none()
        && !hk.consumed_escape
        && focus.0.is_none()
        && keys.just_pressed(KeyCode::Escape)
    {
        settings.open = false;
        keyboard.clear();
        return;
    }

    // 4b. Global Enter retry when a live feed stopped/failed and no input is focused
    if !settings.open
        && focus.0.is_none()
        && !director.receiving()
        && director.demo_stream.is_none()
        && director.active_match.is_some()
        && keys.just_pressed(KeyCode::Enter)
    {
        radar.clear();
        director.retry_active();
        keyboard.clear();
        return;
    }

    // 5. Text input editing for Match ID or FPS field
    let Some(focused_entity) = focus.0 else {
        keyboard.clear();
        return;
    };

    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);

    if Some(focused_entity) == fps_entity {
        let Some(perf) = perf.as_deref_mut() else {
            keyboard.clear();
            return;
        };
        for event in keyboard.read() {
            if event.state != ButtonState::Pressed {
                continue;
            }
            if ctrl
                && matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("a"))
            {
                fps_input.select_all = true;
                fps_input.caret = fps_input.value.len();
                continue;
            }
            match &event.logical_key {
                Key::Enter => {
                    if fps_input.commit(perf, settings) {
                        focus.0 = None;
                    }
                }
                Key::Escape => {
                    fps_input.sync_from_cap(perf.fps_cap);
                    focus.0 = None;
                }
                Key::Backspace => {
                    if fps_input.select_all {
                        fps_input.value.clear();
                        fps_input.caret = 0;
                        fps_input.select_all = false;
                    } else if fps_input.caret > 0 {
                        fps_input.caret -= 1;
                        let pos = fps_input.caret;
                        fps_input.value.remove(pos);
                    }
                    fps_input.dirty = true;
                    fps_input.error = None;
                }
                Key::Delete => {
                    if fps_input.select_all {
                        fps_input.value.clear();
                        fps_input.caret = 0;
                        fps_input.select_all = false;
                    } else if fps_input.caret < fps_input.value.len() {
                        let pos = fps_input.caret;
                        fps_input.value.remove(pos);
                    }
                    fps_input.dirty = true;
                    fps_input.error = None;
                }
                Key::ArrowLeft => {
                    fps_input.select_all = false;
                    fps_input.caret = fps_input.caret.saturating_sub(1);
                }
                Key::ArrowRight => {
                    fps_input.select_all = false;
                    fps_input.caret = (fps_input.caret + 1).min(fps_input.value.len());
                }
                _ => {
                    if let Some(raw) = event.text.as_deref() {
                        let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
                        if !digits.is_empty() {
                            if fps_input.select_all {
                                fps_input.value.clear();
                                fps_input.caret = 0;
                                fps_input.select_all = false;
                            }
                            if fps_input.value.len() + digits.len() <= 4 {
                                let pos = fps_input.caret;
                                fps_input.value.insert_str(pos, &digits);
                                fps_input.caret += digits.len();
                                fps_input.dirty = true;
                                fps_input.error = None;
                            }
                        }
                    }
                }
            }
        }
        return;
    }

    if Some(focused_entity) != match_entity {
        keyboard.clear();
        return;
    }

    for event in keyboard.read() {
        if event.state != ButtonState::Pressed {
            continue;
        }
        if ctrl {
            if matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("a")) {
                search.select_all = true;
                search.caret = search.value.len();
                continue;
            }
            if matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("v")) {
                if let Some(clip) = platform::clipboard_text() {
                    if search.select_all {
                        search.value.clear();
                        search.caret = 0;
                        search.select_all = false;
                    }
                    apply_match_paste(search, &clip);
                }
                continue;
            }
        }
        match &event.logical_key {
            Key::Enter => {
                if let Some(relay) = search.relay.clone() {
                    search.error = None;
                    focus.0 = None;
                    radar.clear();
                    settings.clear_camera_history();
                    if map.ready() {
                        director.open_relay(relay);
                    } else if let Some(loader) = map_loader.as_deref_mut() {
                        let id = relay.match_id;
                        loader.set_pending_source(PendingStartSource::Relay(relay));
                        director.status = format!("Queued match {id} (waiting for Midtown map…)");
                    }
                } else if let Ok(relay) = search.value.trim().parse::<Relay>() {
                    search.value = relay.match_id.to_string();
                    search.caret = search.value.len();
                    search.relay = Some(relay.clone());
                    search.error = None;
                    focus.0 = None;
                    radar.clear();
                    settings.clear_camera_history();
                    if map.ready() {
                        director.open_relay(relay);
                    } else if let Some(loader) = map_loader.as_deref_mut() {
                        let id = relay.match_id;
                        loader.set_pending_source(PendingStartSource::Relay(relay));
                        director.status = format!("Queued match {id} (waiting for Midtown map…)");
                    }
                } else if let Ok(id) = search.value.trim().parse::<u64>()
                    && id > 0
                {
                    search.error = None;
                    focus.0 = None;
                    radar.clear();
                    settings.clear_camera_history();
                    if map.ready() {
                        director.open_match(id);
                    } else if let Some(loader) = map_loader.as_deref_mut() {
                        loader.set_pending_source(PendingStartSource::Match(id));
                        director.status = format!("Queued match {id} (waiting for Midtown map…)");
                    }
                } else if !search.value.trim().is_empty() {
                    search.error = Some("Enter a Match ID or SourceTV URL");
                }
            }
            Key::Escape => {
                focus.0 = None;
            }
            Key::Backspace => {
                if search.select_all {
                    search.value.clear();
                    search.caret = 0;
                    search.select_all = false;
                } else if search.caret > 0 {
                    search.caret -= 1;
                    let pos = search.caret;
                    search.value.remove(pos);
                }
                search.relay = None;
                search.error = None;
            }
            Key::Delete => {
                if search.select_all {
                    search.value.clear();
                    search.caret = 0;
                    search.select_all = false;
                } else if search.caret < search.value.len() {
                    let pos = search.caret;
                    search.value.remove(pos);
                }
                search.relay = None;
                search.error = None;
            }
            Key::ArrowLeft => {
                search.select_all = false;
                search.caret = search.caret.saturating_sub(1);
            }
            Key::ArrowRight => {
                search.select_all = false;
                search.caret = (search.caret + 1).min(search.value.len());
            }
            _ => {
                if let Some(raw) = event.text.as_deref() {
                    let clean: String = raw
                        .chars()
                        .filter(|c| c.is_ascii_graphic() && !c.is_control())
                        .collect();
                    if !clean.is_empty() {
                        if search.select_all {
                            search.value.clear();
                            search.caret = 0;
                            search.select_all = false;
                        }
                        if clean.len() > 1 {
                            apply_match_paste(search, &clean);
                        } else if search.value.len() < 160 {
                            let pos = search.caret;
                            search.value.insert_str(pos, &clean);
                            search.caret += clean.len();
                            search.relay = None;
                            search.error = None;
                        }
                    }
                }
            }
        }
    }
}

fn apply_match_paste(search: &mut Search, raw: &str) {
    if let Ok(relay) = raw.trim().parse::<Relay>() {
        search.value = relay.match_id.to_string();
        search.caret = search.value.len();
        search.relay = Some(relay);
        search.error = None;
        return;
    }
    let remaining = 32usize.saturating_sub(search.value.len());
    let digits: String = raw
        .chars()
        .filter(|c| c.is_ascii_digit())
        .take(remaining)
        .collect();
    if !digits.is_empty() {
        search.value.insert_str(search.caret, &digits);
        search.caret += digits.len();
        search.relay = None;
        search.error = None;
    }
}
