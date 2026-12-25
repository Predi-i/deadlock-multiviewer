//! Fast tournament interaction:
//! - Single-click (or optional double-click in Settings) on any tile -> spec_target
//! - Right-click on cue tile / Esc -> instant Dismiss (15s)
//! - Space -> Jump to Active Cue (works in both Live and .dem quick-test!)
//! - 1-6 / F1-F12 -> direct camera jump
//! - Settings drawer & quick .dem file picker for offline testing

use super::{phone::PhoneMirror, *};
use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::Director,
    dlns::radar::RadarState,
    ingest::Relay,
    perf::{PerformanceSettings, parse_fps_cap},
};
use bevy::{
    ecs::system::SystemParam,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    input_focus::InputFocus,
    prelude::*,
};
use std::time::Instant;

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

    fn commit(&mut self, perf: &mut PerformanceSettings) -> bool {
        match parse_fps_cap(&self.value) {
            Ok(cap) => {
                perf.fps_cap = cap;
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
    fps_field: Query<'w, 's, (Entity, &'static Interaction), With<FpsField>>,
    mute_btn: Query<'w, 's, &'static Interaction, With<MuteCueButton>>,
    phone_btn: Query<'w, 's, &'static Interaction, With<PhoneButton>>,
    settings_btn: Query<'w, 's, &'static Interaction, With<SettingsButton>>,
    cadence_btns: Query<'w, 's, (&'static CadencePreset, &'static Interaction)>,
    radar_mode_btn: Query<'w, 's, &'static Interaction, With<ToggleRadarModeButton>>,
    tags_btn: Query<'w, 's, &'static Interaction, With<ToggleTagsButton>>,
    click_btn: Query<'w, 's, &'static Interaction, With<ToggleClickButton>>,
    demo_btn: Query<'w, 's, &'static Interaction, With<OpenDemoButton>>,
    demo_pause_btn: Query<'w, 's, &'static Interaction, With<DemoPauseButton>>,
    demo_speed_btn: Query<'w, 's, &'static Interaction, With<DemoSpeedButton>>,
    demo_stop_btn: Query<'w, 's, &'static Interaction, With<DemoStopButton>>,
    copy_phone_btn: Query<'w, 's, &'static Interaction, With<CopyPhoneUrlButton>>,
}

fn switch_to_slot(
    slot: usize,
    director: &mut Director,
    bridge: Option<&mut DeadlockBridge>,
) {
    if slot >= SLOT_COUNT {
        return;
    }
    if director.demo_stream.is_some() {
        director.demo_pov = Some(slot);
        return;
    }
    if let (Some(player), Some(bridge)) = (director.timeline.shown[slot].as_ref(), bridge) {
        let target = director
            .timeline
            .newest_live_player(slot)
            .filter(|newest| player.same_player(newest))
            .unwrap_or(player);
        bridge.spectate_player(slot, target, director.hero_name(target));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn input(
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
    mut focus: ResMut<InputFocus>,
    mut search: ResMut<Search>,
    mut fps_input: ResMut<FpsInput>,
    mut director: ResMut<Director>,
    mut bridge: Option<ResMut<DeadlockBridge>>,
    mut radar: ResMut<RadarState>,
    mut settings: ResMut<UiSettings>,
    mut phone: ResMut<PhoneMirror>,
    mut perf: Option<ResMut<PerformanceSettings>>,
    mut last_click: Local<Option<(usize, Instant)>>,
    btns: ButtonQueries,
) {
    let now = Instant::now();
    let match_entry = btns.match_field.iter().next();
    let fps_entry = btns.fps_field.iter().next();
    let match_entity = match_entry.map(|(e, _)| e);
    let fps_entity = fps_entry.map(|(e, _)| e);

    // Right-click on any hovered tile -> instant Dismiss of that cue!
    if mouse.just_pressed(MouseButton::Right) {
        for (TileFrame(slot), interaction) in &btns.tiles {
            if matches!(*interaction, Interaction::Hovered | Interaction::Pressed) {
                radar.dismiss_slot(*slot, now);
                break;
            }
        }
    }

    if mouse.just_pressed(MouseButton::Left) {
        let was_fps = fps_entity.is_some() && focus.0 == fps_entity;
        let mut handled_ui = false;

        if btns.mute_btn.iter().any(|i| *i == Interaction::Pressed) {
            radar.muted = !radar.muted;
            handled_ui = true;
        } else if btns.phone_btn.iter().any(|i| *i == Interaction::Pressed) {
            phone.toggle();
            handled_ui = true;
        } else if btns.settings_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.settings_open = !settings.settings_open;
            handled_ui = true;
        } else if btns.radar_mode_btn.iter().any(|i| *i == Interaction::Pressed) {
            radar.toggle_mode();
            handled_ui = true;
        } else if btns.tags_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.show_cue_tags = !settings.show_cue_tags;
            handled_ui = true;
        } else if btns.click_btn.iter().any(|i| *i == Interaction::Pressed) {
            settings.double_click_guard = !settings.double_click_guard;
            *last_click = None;
            handled_ui = true;
        } else if btns.demo_pause_btn.iter().any(|i| *i == Interaction::Pressed) {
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
                director.stop_demo_stream();
            }
            handled_ui = true;
        } else if btns.copy_phone_btn.iter().any(|i| *i == Interaction::Pressed) {
            if let Some(url) = phone.url.as_deref()
                && crate::platform::set_clipboard_text(url)
            {
                settings.phone_copied_until = Some(now + std::time::Duration::from_secs(2));
            }
            handled_ui = true;
        } else if btns.demo_btn.iter().any(|i| *i == Interaction::Pressed) {
            #[cfg(windows)]
            if let Ok(Some(path)) = crate::platform::pick_rehearsal_demo() {
                radar.clear();
                director.open_demo_stream(path);
                settings.settings_open = false;
            }
            handled_ui = true;
        } else if let Some(perf) = perf.as_deref_mut() {
            for (CadencePreset(preset), interaction) in &btns.cadence_btns {
                if *interaction == Interaction::Pressed {
                    perf.set_cadence(*preset);
                    handled_ui = true;
                    break;
                }
            }
        }

        // Camera tile click (Single-click by default for 0ms latency, optional Double-click guard)
        let mut clicked_tile = false;
        if !handled_ui {
            for (TileFrame(slot), interaction) in &btns.tiles {
                if *interaction == Interaction::Pressed {
                    clicked_tile = true;
                    let fire = if settings.double_click_guard {
                        let is_double = last_click.is_some_and(|(prev, at)| {
                            prev == *slot && now.saturating_duration_since(at).as_millis() <= 380
                        });
                        if is_double {
                            *last_click = None;
                            true
                        } else {
                            *last_click = Some((*slot, now));
                            false
                        }
                    } else {
                        true
                    };
                    if fire {
                        switch_to_slot(*slot, &mut director, bridge.as_deref_mut());
                    }
                    break;
                }
            }
        }

        if handled_ui || clicked_tile {
            focus.0 = None;
        } else if let Some((entity, interaction)) = match_entry
            && *interaction == Interaction::Pressed
        {
            focus.0 = Some(entity);
            search.caret = search.value.len();
            search.select_all = false;
        } else if let Some((entity, interaction)) = fps_entry
            && *interaction == Interaction::Pressed
        {
            focus.0 = Some(entity);
            fps_input.caret = fps_input.value.len();
            fps_input.select_all = !fps_input.value.is_empty();
        } else {
            focus.0 = None;
        }

        if was_fps
            && focus.0 != fps_entity
            && let Some(perf) = perf.as_deref_mut()
            && fps_input.dirty
        {
            if !fps_input.commit(perf) {
                fps_input.sync_from_cap(perf.fps_cap);
            }
        }
    }

    // Keyboard shortcuts when NOT typing in an input field
    if focus.0.is_none() {
        if keys.just_pressed(KeyCode::Space) {
            if let Some(cue) = radar.primary {
                switch_to_slot(cue.slot, &mut director, bridge.as_deref_mut());
            }
        }
        if keys.just_pressed(KeyCode::Escape) {
            if settings.settings_open {
                settings.settings_open = false;
            } else {
                radar.dismiss_active(now);
            }
        }
        // Direct slot hotkeys: F1..F12 (and 1..6 for quick Team 1 access)
        const FKEYS: [KeyCode; SLOT_COUNT] = [
            KeyCode::F1,
            KeyCode::F2,
            KeyCode::F3,
            KeyCode::F4,
            KeyCode::F5,
            KeyCode::F6,
            KeyCode::F7,
            KeyCode::F8,
            KeyCode::F9,
            KeyCode::F10,
            KeyCode::F11,
            KeyCode::F12,
        ];
        for (slot, code) in FKEYS.iter().enumerate() {
            if keys.just_pressed(*code) {
                switch_to_slot(slot, &mut director, bridge.as_deref_mut());
            }
        }
        const DIGITS: [KeyCode; 6] = [
            KeyCode::Digit1,
            KeyCode::Digit2,
            KeyCode::Digit3,
            KeyCode::Digit4,
            KeyCode::Digit5,
            KeyCode::Digit6,
        ];
        for (slot, code) in DIGITS.iter().enumerate() {
            if keys.just_pressed(*code) {
                switch_to_slot(slot, &mut director, bridge.as_deref_mut());
            }
        }
        keyboard.clear();
        return;
    }

    // Text field editing (Match ID or FPS)
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let in_match = focus.0 == match_entity && match_entity.is_some();
    let in_fps = focus.0 == fps_entity && fps_entity.is_some();

    for msg in keyboard.read() {
        if msg.state != ButtonState::Pressed {
            continue;
        }
        if in_match {
            match &msg.logical_key {
                Key::Escape => focus.0 = None,
                Key::Enter => {
                    submit_match(&mut search, &mut director, &mut radar);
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
                    search.error = None;
                    search.relay = None;
                }
                Key::Character(s) if ctrl && s.eq_ignore_ascii_case("a") => {
                    search.select_all = true;
                }
                Key::Character(s) if ctrl && s.eq_ignore_ascii_case("v") => {
                    if let Some(clip) = crate::platform::clipboard_text() {
                        apply_match_paste(&clip, &mut search);
                    }
                }
                Key::Character(s) if !ctrl => {
                    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
                    if !digits.is_empty() {
                        if search.select_all {
                            search.value.clear();
                            search.caret = 0;
                            search.select_all = false;
                        }
                        if search.value.len() + digits.len() <= 20 {
                            let pos = search.caret;
                            search.value.insert_str(pos, &digits);
                            search.caret += digits.len();
                            search.error = None;
                            search.relay = None;
                        }
                    }
                }
                _ => {}
            }
        } else if in_fps {
            match &msg.logical_key {
                Key::Escape => {
                    if let Some(perf) = perf.as_deref() {
                        fps_input.sync_from_cap(perf.fps_cap);
                    }
                    focus.0 = None;
                }
                Key::Enter => {
                    if let Some(perf) = perf.as_deref_mut() {
                        if fps_input.commit(perf) {
                            focus.0 = None;
                        }
                    }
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
                Key::Character(s) if !ctrl => {
                    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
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
                _ => {}
            }
        }
    }
}

fn apply_match_paste(raw: &str, search: &mut Search) {
    let trimmed = raw.trim();
    if let Ok(relay) = trimmed.parse::<Relay>() {
        search.value = relay.match_id.to_string();
        search.caret = search.value.len();
        search.relay = Some(relay);
        search.error = None;
        search.select_all = false;
    } else if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        search.value = trimmed.chars().take(20).collect();
        search.caret = search.value.len();
        search.relay = None;
        search.error = None;
        search.select_all = false;
    } else {
        search.error = Some("Paste a match ID or Valve SourceTV link");
    }
}

fn submit_match(search: &mut Search, director: &mut Director, radar: &mut RadarState) {
    if let Some(relay) = search.relay.clone() {
        radar.clear();
        director.open_relay(relay);
        search.error = None;
        return;
    }
    if let Ok(id) = search.value.trim().parse::<u64>()
        && id > 0
    {
        radar.clear();
        director.open_match(id);
        search.error = None;
    } else {
        search.error = Some("Enter a valid match ID");
    }
}
