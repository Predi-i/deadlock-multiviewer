//! Persistent broadcast settings (`settings.json`), global hotkey state, and alert audio playback.

use crate::{
    SLOT_COUNT,
    director::Director,
    dlns::radar::{CueKind, CuePhase, RadarMode, RadarState},
    perf::{PerformanceSettings, TileCadence},
    platform,
};
use bevy::{
    prelude::*,
    window::{PrimaryWindow, WindowLevel},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsTab {
    #[default]
    General,
    Alerts,
    Hotkeys,
    Graphics,
    Dev,
}

impl SettingsTab {
    pub(super) const ALL: [Self; 5] = [
        Self::General,
        Self::Alerts,
        Self::Hotkeys,
        Self::Graphics,
        Self::Dev,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::General => "General",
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
    pub alert_fights: bool,
    pub alert_urn: bool,
    pub alert_patron: bool,
    pub alert_midboss: bool,
    pub sound_preset: SoundPreset,
    pub sound_volume: u8,
    pub custom_sound_path: Option<String>,
    pub global_hotkeys: bool,
    pub jump_cue_vk: u16,
    pub back_camera_vk: u16,
    pub dismiss_cue_vk: u16,
    pub toggle_mute_vk: u16,
    pub hotkeys_notice_dismissed: bool,
    pub condebug_notice_dismissed: bool,
    pub double_click_switch: bool,
    pub always_on_top: bool,
    pub show_fps: bool,
    pub cadence: String,
    pub fps_cap: Option<u32>,
    pub bloom_override: Option<bool>,
    pub particles_enabled: bool,
    pub tile_max_width_override: Option<u32>,
    pub draw_distance_override: Option<f32>,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            radar_calm: false,
            radar_muted: false,
            alert_fights: true,
            alert_urn: true,
            alert_patron: true,
            alert_midboss: false,
            sound_preset: SoundPreset::Ping,
            sound_volume: 75,
            custom_sound_path: None,
            global_hotkeys: true,
            jump_cue_vk: 0,
            back_camera_vk: 0,
            dismiss_cue_vk: 0,
            toggle_mute_vk: 0,
            hotkeys_notice_dismissed: false,
            condebug_notice_dismissed: false,
            double_click_switch: false,
            always_on_top: false,
            show_fps: false,
            cadence: "full".to_owned(),
            fps_cap: Some(crate::perf::DEFAULT_FPS_CAP),
            bloom_override: None,
            particles_enabled: true,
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
        if vk != 0 {
            // Prevent duplicate bindings across actions.
            if self.jump_cue_vk == vk {
                self.jump_cue_vk = 0;
            }
            if self.back_camera_vk == vk {
                self.back_camera_vk = 0;
            }
            if self.dismiss_cue_vk == vk {
                self.dismiss_cue_vk = 0;
            }
            if self.toggle_mute_vk == vk {
                self.toggle_mute_vk = 0;
            }
        }
        match action {
            HotkeyAction::JumpCue => self.jump_cue_vk = vk,
            HotkeyAction::BackCamera => self.back_camera_vk = vk,
            HotkeyAction::DismissCue => self.dismiss_cue_vk = vk,
            HotkeyAction::ToggleMute => self.toggle_mute_vk = vk,
        }
    }
}

pub(super) struct HotkeyPoll {
    pub fired: [bool; 4],
    pub consumed_escape: bool,
}

#[derive(Resource)]
pub(crate) struct UiSettings {
    pub(crate) open: bool,
    pub(super) tab: SettingsTab,
    pub(super) rebinding: Option<HotkeyAction>,
    pub(super) phone_copied_until: Option<std::time::Instant>,
    pub(super) previous_slot: Option<usize>,
    pub(super) last_live_slot: Option<usize>,
    pub(super) last_back_trigger: Option<std::time::Instant>,
    pub(super) pending_double_click: Option<(usize, std::time::Instant)>,
    pub(super) config: PersistedConfig,
    pub(super) config_path: PathBuf,
    prev_global_down: [bool; 4],
    rebind_wait_release: bool,
    last_sound_cue_id: Option<u64>,
    last_sound_at: Option<std::time::Instant>,
    last_slot_sound_at: [Option<std::time::Instant>; SLOT_COUNT],
    last_fight_sound: Option<(u16, std::time::Instant)>,
}

impl Default for UiSettings {
    fn default() -> Self {
        let config_path = default_config_path();
        let config = load_config(&config_path).unwrap_or_default();
        let open_env = std::env::var("DM_OPEN_SETTINGS").ok();
        let tab = match open_env.as_deref() {
            Some("alerts") => SettingsTab::Alerts,
            Some("hotkeys") => SettingsTab::Hotkeys,
            Some("graphics") => SettingsTab::Graphics,
            Some("dev") => SettingsTab::Dev,
            _ => SettingsTab::General,
        };
        Self {
            open: open_env.is_some(),
            tab,
            rebinding: None,
            phone_copied_until: None,
            previous_slot: None,
            last_live_slot: None,
            last_back_trigger: None,
            pending_double_click: None,
            config,
            config_path,
            prev_global_down: [false; 4],
            rebind_wait_release: false,
            last_sound_cue_id: None,
            last_sound_at: None,
            last_slot_sound_at: [None; SLOT_COUNT],
            last_fight_sound: None,
        }
    }
}

impl UiSettings {
    pub(super) fn clear_camera_history(&mut self) {
        self.previous_slot = None;
        self.last_live_slot = None;
        self.last_back_trigger = None;
        self.pending_double_click = None;
        self.last_sound_cue_id = None;
        self.last_sound_at = None;
        self.last_slot_sound_at = [None; SLOT_COUNT];
        self.last_fight_sound = None;
    }

    pub(super) fn save(&self) {
        let Ok(json) = serde_json::to_string_pretty(&self.config) else {
            return;
        };
        if let Some(parent) = self.config_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = self.config_path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            if std::fs::rename(&tmp, &self.config_path).is_err() {
                let _ = std::fs::write(&self.config_path, &json);
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::write(&self.config_path, &json);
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
    pub(super) fn poll_hotkeys(&mut self, window_focused: bool, text_focused: bool) -> HotkeyPoll {
        let mut out = HotkeyPoll {
            fired: [false; 4],
            consumed_escape: false,
        };
        if let Some(action) = self.rebinding {
            // Only capture rebind keys while Multiviewer itself has focus (don't bind LAlt on Alt+Tab).
            if !window_focused {
                self.rebind_wait_release = true;
                return out;
            }
            if let Some(vk) = platform::poll_any_bindable_vk() {
                if !self.rebind_wait_release {
                    if vk == 0x1B {
                        self.rebinding = None;
                        out.consumed_escape = true;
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
            return out;
        }

        if text_focused || (!window_focused && !self.config.global_hotkeys) {
            for (i, act) in HotkeyAction::ALL.iter().enumerate() {
                self.prev_global_down[i] = platform::is_global_vk_down(self.config.vk_for(*act));
            }
            return out;
        }

        for (i, act) in HotkeyAction::ALL.iter().enumerate() {
            let vk = self.config.vk_for(*act);
            let down = platform::is_global_vk_down(vk);
            if down && !self.prev_global_down[i] {
                out.fired[i] = true;
            }
            self.prev_global_down[i] = down;
        }
        out
    }
}

pub(super) fn apply_saved_settings_on_startup(
    settings: Res<UiSettings>,
    mut radar: ResMut<RadarState>,
    mut perf: ResMut<PerformanceSettings>,
    mut fps_input: ResMut<super::input::FpsInput>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    if let Ok(mut window) = windows.single_mut() {
        window.window_level = if settings.config.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
    }
    // Preserve explicit CLI overrides (`--benchmark`, `--uncapped`, `--fps-cap`, `--cadence`,
    // `--preview-distance`) while applying saved alert, audio, hotkey, and graphics preferences.
    let cli_args: Vec<String> = std::env::args().collect();
    let is_benchmark = cli_args.iter().any(|a| a == "--benchmark");
    let has_cli_fps = is_benchmark
        || cli_args
            .iter()
            .any(|a| a == "--uncapped" || a == "--fps-cap" || a.starts_with("--fps-cap="));
    let has_cli_cadence = cli_args
        .iter()
        .any(|a| a == "--cadence" || a.starts_with("--cadence="));
    let has_cli_distance = cli_args
        .iter()
        .any(|a| a == "--preview-distance" || a.starts_with("--preview-distance="));

    radar.muted = settings.config.radar_muted;
    radar.filters = crate::dlns::radar::AlertFilters {
        fights: settings.config.alert_fights,
        urn: settings.config.alert_urn,
        patron: settings.config.alert_patron,
        midboss: settings.config.alert_midboss,
    };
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

    if !is_benchmark {
        if settings.config.bloom_override.is_some() {
            perf.bloom_override = settings.config.bloom_override;
        }
        perf.particles_enabled = settings.config.particles_enabled;
        if settings.config.tile_max_width_override.is_some() {
            perf.tile_max_width_override = settings.config.tile_max_width_override;
        }
        if !has_cli_distance && settings.config.draw_distance_override.is_some() {
            perf.draw_distance_override = settings.config.draw_distance_override;
        }
    }
}

const AUDIO_GLOBAL_COOLDOWN_SECS: f32 = 5.0;
const AUDIO_SAME_SLOT_OR_FIGHT_COOLDOWN_SECS: f32 = 12.0;

/// Fires the configured alert sound at most once per `Cue::id`, with unconditional
/// global (5s) and per-slot / overlapping-fight (12s) deduplication so clock jitter,
/// low-lead dips, or mid-fight camera replacements can never double- or triple-beep.
pub(super) fn play_cue_audio_on_transition(
    director: Res<Director>,
    radar: Res<RadarState>,
    mut settings: ResMut<UiSettings>,
) {
    let Some(cue) = radar.primary else {
        return;
    };
    if !matches!(cue.phase, CuePhase::Prime | CuePhase::Active) {
        return;
    }
    if settings.last_sound_cue_id == Some(cue.id) {
        return;
    }
    // Record cue id on first Prime/Active sighting so we evaluate/log each cue once.
    settings.last_sound_cue_id = Some(cue.id);

    if radar.muted || settings.config.sound_preset == SoundPreset::Off || settings.config.sound_volume == 0 {
        return;
    }

    let now = std::time::Instant::now();
    if let Some(last) = settings.last_sound_at
        && now.duration_since(last).as_secs_f32() < AUDIO_GLOBAL_COOLDOWN_SECS
    {
        crate::session_log::info(
            "AUDIO",
            &format!(
                "SUPPRESSED(global_cooldown) id={} slot={} kind={} phase={:?}",
                cue.id,
                cue.slot + 1,
                cue.kind.label(),
                cue.phase
            ),
        );
        return;
    }

    let is_major_objective = matches!(cue.kind, CueKind::Boss | CueKind::Patron);
    if !is_major_objective {
        if let Some(slot_last) = settings.last_slot_sound_at.get(cue.slot).and_then(|t| *t)
            && now.duration_since(slot_last).as_secs_f32() < AUDIO_SAME_SLOT_OR_FIGHT_COOLDOWN_SECS
        {
            crate::session_log::info(
                "AUDIO",
                &format!(
                    "SUPPRESSED(same_slot_12s) id={} slot={} kind={} phase={:?}",
                    cue.id,
                    cue.slot + 1,
                    cue.kind.label(),
                    cue.phase
                ),
            );
            return;
        }
        if let Some((prev_mask, fight_last)) = settings.last_fight_sound
            && (prev_mask & cue.participants) != 0
            && now.duration_since(fight_last).as_secs_f32() < AUDIO_SAME_SLOT_OR_FIGHT_COOLDOWN_SECS
        {
            crate::session_log::info(
                "AUDIO",
                &format!(
                    "SUPPRESSED(same_fight_12s) id={} slot={} kind={} mask=0x{:03x}",
                    cue.id,
                    cue.slot + 1,
                    cue.kind.label(),
                    cue.participants
                ),
            );
            return;
        }
    }

    settings.play_cue_sound(&director.assets);
    settings.last_sound_at = Some(now);
    if cue.slot < SLOT_COUNT {
        settings.last_slot_sound_at[cue.slot] = Some(now);
    }
    settings.last_fight_sound = Some((cue.participants, now));
    crate::session_log::info(
        "AUDIO",
        &format!(
            "PLAYED id={} slot={} kind={} phase={:?} preset={} vol={}",
            cue.id,
            cue.slot + 1,
            cue.kind.label(),
            cue.phase,
            settings.config.sound_preset.label(),
            settings.config.sound_volume
        ),
    );
}

fn default_config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("settings.json");
        if sibling.is_file() {
            return sibling;
        }
        // Check if sibling directory is writable (avoid silent write failure in Program Files).
        let probe = dir.join(".dmv_write_probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return sibling;
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("DeadlockMultiviewer")
            .join("settings.json");
    }
    PathBuf::from("settings.json")
}

fn load_config(path: &Path) -> Option<PersistedConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}
