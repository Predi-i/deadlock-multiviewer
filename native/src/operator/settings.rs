//! Persistent broadcast settings (`settings.json`), global hotkey state, and alert audio playback.

use crate::{
    director::Director,
    dlns::radar::{CuePhase, RadarMode, RadarState},
    perf::{PerformanceSettings, TileCadence},
    platform,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsTab {
    #[default]
    Alerts,
    Hotkeys,
    Graphics,
    Dev,
}

impl SettingsTab {
    pub(super) const ALL: [Self; 4] = [Self::Alerts, Self::Hotkeys, Self::Graphics, Self::Dev];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Alerts => "Alerts",
            Self::Hotkeys => "Hotkeys",
            Self::Graphics => "Graphics",
            Self::Dev => "Dev",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SoundPreset {
    Off,
    #[default]
    #[serde(alias = "minimap_ping")]
    Ping,
    #[serde(alias = "bridge_buff")]
    Chime,
    Custom,
}

impl SoundPreset {
    pub(super) const ALL: [Self; 4] = [Self::Off, Self::Ping, Self::Chime, Self::Custom];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Ping => "Ping",
            Self::Chime => "Chime",
            Self::Custom => "Custom",
        }
    }

    pub(super) fn resolve_path(self, assets: &Path, custom: Option<&str>) -> Option<PathBuf> {
        let candidate = match self {
            Self::Off => return None,
            Self::Ping => assets.join("sounds").join("ping.wav"),
            Self::Chime => assets.join("sounds").join("chime.wav"),
            Self::Custom => PathBuf::from(custom?.trim()),
        };
        candidate.is_file().then_some(candidate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HotkeyAction {
    JumpCue,
    BackCamera,
    DismissCue,
    ToggleMute,
}

impl HotkeyAction {
    pub(super) const ALL: [Self; 4] = [
        Self::JumpCue,
        Self::BackCamera,
        Self::DismissCue,
        Self::ToggleMute,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::JumpCue => "Jump to Alert",
            Self::BackCamera => "Previous Camera",
            Self::DismissCue => "Dismiss Alert",
            Self::ToggleMute => "Toggle Alerts",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::JumpCue => "Switch Deadlock camera to the highlighted tile",
            Self::BackCamera => "Return to the camera you were watching before",
            Self::DismissCue => "Clear the active highlight immediately",
            Self::ToggleMute => "Mute or unmute switch alerts",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PersistedConfig {
    pub radar_calm: bool,
    pub radar_muted: bool,
    pub sound_preset: SoundPreset,
    pub sound_volume: u8,
    pub custom_sound_path: Option<String>,
    pub global_hotkeys: bool,
    pub jump_cue_vk: u16,
    pub back_camera_vk: u16,
    pub dismiss_cue_vk: u16,
    pub toggle_mute_vk: u16,
    pub hotkeys_notice_dismissed: bool,
    pub show_fps: bool,
    pub cadence: String,
    pub fps_cap: Option<u32>,
    pub bloom_override: Option<bool>,
    pub tile_max_width_override: Option<u32>,
    pub draw_distance_override: Option<f32>,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            radar_calm: false,
            radar_muted: false,
            sound_preset: SoundPreset::Ping,
            sound_volume: 75,
            custom_sound_path: None,
            global_hotkeys: true,
            jump_cue_vk: 0,
            back_camera_vk: 0,
            dismiss_cue_vk: 0,
            toggle_mute_vk: 0,
            hotkeys_notice_dismissed: false,
            show_fps: false,
            cadence: "full".to_owned(),
            fps_cap: Some(crate::perf::DEFAULT_FPS_CAP),
            bloom_override: None,
            tile_max_width_override: None,
            draw_distance_override: None,
        }
    }
}

impl PersistedConfig {
    pub(super) fn has_any_hotkey(&self) -> bool {
        self.jump_cue_vk != 0
            || self.back_camera_vk != 0
            || self.dismiss_cue_vk != 0
            || self.toggle_mute_vk != 0
    }
    pub(super) fn vk_for(&self, action: HotkeyAction) -> u16 {
        match action {
            HotkeyAction::JumpCue => self.jump_cue_vk,
            HotkeyAction::BackCamera => self.back_camera_vk,
            HotkeyAction::DismissCue => self.dismiss_cue_vk,
            HotkeyAction::ToggleMute => self.toggle_mute_vk,
        }
    }

    pub(super) fn set_vk(&mut self, action: HotkeyAction, vk: u16) {
        match action {
            HotkeyAction::JumpCue => self.jump_cue_vk = vk,
            HotkeyAction::BackCamera => self.back_camera_vk = vk,
            HotkeyAction::DismissCue => self.dismiss_cue_vk = vk,
            HotkeyAction::ToggleMute => self.toggle_mute_vk = vk,
        }
    }
}

#[derive(Resource)]
pub(crate) struct UiSettings {
    pub open: bool,
    pub tab: SettingsTab,
    pub rebinding: Option<HotkeyAction>,
    pub phone_copied_until: Option<std::time::Instant>,
    pub previous_slot: Option<usize>,
    pub last_live_slot: Option<usize>,
    pub config: PersistedConfig,
    pub config_path: PathBuf,
    prev_global_down: [bool; 4],
    rebind_wait_release: bool,
    last_alerted_cue: Option<(usize, CuePhase)>,
}

impl Default for UiSettings {
    fn default() -> Self {
        let config_path = default_config_path();
        let config = load_config(&config_path).unwrap_or_default();
        let open_env = std::env::var("DM_OPEN_SETTINGS").ok();
        let tab = match open_env.as_deref() {
            Some("hotkeys") => SettingsTab::Hotkeys,
            Some("graphics") => SettingsTab::Graphics,
            Some("dev") => SettingsTab::Dev,
            _ => SettingsTab::Alerts,
        };
        Self {
            open: open_env.is_some(),
            tab,
            rebinding: None,
            phone_copied_until: None,
            previous_slot: None,
            last_live_slot: None,
            config,
            config_path,
            prev_global_down: [false; 4],
            rebind_wait_release: false,
            last_alerted_cue: None,
        }
    }
}

impl UiSettings {
    pub(super) fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.config) {
            let _ = std::fs::write(&self.config_path, json);
        }
    }

    pub(super) fn play_cue_sound(&self, assets: &Path) {
        if let Some(path) = self
            .config
            .sound_preset
            .resolve_path(assets, self.config.custom_sound_path.as_deref())
        {
            platform::play_sound_file(&path, self.config.sound_volume);
        }
    }

    pub(super) fn start_rebind(&mut self, action: HotkeyAction) {
        self.rebinding = Some(action);
        self.rebind_wait_release = true;
    }

    /// Polls rebind capture (when waiting for user key press) and global hotkeys
    /// (works even while Deadlock is focused in fullscreen).
    pub(super) fn poll_hotkeys(&mut self, window_focused: bool, text_focused: bool) -> [bool; 4] {
        let mut fired = [false; 4];
        if let Some(action) = self.rebinding {
            if let Some(vk) = platform::poll_any_bindable_vk() {
                if !self.rebind_wait_release {
                    if vk == 0x1B {
                        self.rebinding = None;
                    } else {
                        self.config.set_vk(action, vk);
                        self.rebinding = None;
                        self.save();
                    }
                    // Sync edge detector so the freshly bound key does not immediately trigger.
                    for (i, act) in HotkeyAction::ALL.iter().enumerate() {
                        self.prev_global_down[i] =
                            platform::is_global_vk_down(self.config.vk_for(*act));
                    }
                }
            } else {
                self.rebind_wait_release = false;
            }
            return fired;
        }

        if text_focused {
            for (i, act) in HotkeyAction::ALL.iter().enumerate() {
                self.prev_global_down[i] = platform::is_global_vk_down(self.config.vk_for(*act));
            }
            return fired;
        }

        if !window_focused && !self.config.global_hotkeys {
            self.prev_global_down = [false; 4];
            return fired;
        }

        for (i, act) in HotkeyAction::ALL.iter().enumerate() {
            let vk = self.config.vk_for(*act);
            let down = platform::is_global_vk_down(vk);
            if down && !self.prev_global_down[i] {
                fired[i] = true;
            }
            self.prev_global_down[i] = down;
        }
        fired
    }
}

pub(super) fn apply_saved_settings_on_startup(
    settings: Res<UiSettings>,
    mut radar: ResMut<RadarState>,
    mut perf: ResMut<PerformanceSettings>,
    mut fps_input: ResMut<super::input::FpsInput>,
) {
    // Preserve explicit CLI overrides (`--uncapped`, `--fps-cap`, `--cadence`)
    // while applying saved alert, audio, hotkey, and graphics preferences.
    let cli_args: Vec<String> = std::env::args().collect();
    let has_cli_fps = cli_args
        .iter()
        .any(|a| a == "--uncapped" || a == "--fps-cap" || a.starts_with("--fps-cap="));
    let has_cli_cadence = cli_args
        .iter()
        .any(|a| a == "--cadence" || a.starts_with("--cadence="));

    radar.muted = settings.config.radar_muted;
    let desired_mode = if settings.config.radar_calm {
        RadarMode::Calm
    } else {
        RadarMode::Balanced
    };
    if radar.mode != desired_mode {
        radar.toggle_mode();
    }
    if !has_cli_cadence
        && let Some(cad) = TileCadence::parse_cli(&settings.config.cadence)
    {
        perf.set_cadence(cad);
    }
    if !has_cli_fps {
        perf.fps_cap = settings.config.fps_cap;
    }
    fps_input.sync_from_cap(perf.fps_cap);

    if settings.config.bloom_override.is_some() {
        perf.bloom_override = settings.config.bloom_override;
    }
    if settings.config.tile_max_width_override.is_some() {
        perf.tile_max_width_override = settings.config.tile_max_width_override;
    }
    if settings.config.draw_distance_override.is_some() {
        perf.draw_distance_override = settings.config.draw_distance_override;
    }
}

/// Fires the configured alert sound once when a cue enters `Prime` (or starts cold in `Active`).
pub(super) fn play_cue_audio_on_transition(
    director: Res<Director>,
    radar: Res<RadarState>,
    mut settings: ResMut<UiSettings>,
) {
    let cur_key = radar.primary.map(|c| (c.slot, c.phase));
    if cur_key != settings.last_alerted_cue {
        if let Some((slot, phase)) = cur_key {
            let entering_prime = phase == CuePhase::Prime;
            let entering_cold_active = phase == CuePhase::Active
                && settings
                    .last_alerted_cue
                    .is_none_or(|(prev_slot, prev_phase)| {
                        prev_slot != slot || prev_phase == CuePhase::HeadsUp
                    });
            if (entering_prime || entering_cold_active) && !radar.muted {
                settings.play_cue_sound(&director.assets);
            }
        }
        settings.last_alerted_cue = cur_key;
    }
}

fn default_config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("settings.json")))
        .unwrap_or_else(|| PathBuf::from("settings.json"))
}

fn load_config(path: &Path) -> Option<PersistedConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}
