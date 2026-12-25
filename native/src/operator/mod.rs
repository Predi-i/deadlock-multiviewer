//! Dark Cockpit Spotlight operator UI.
//! 2 semantic colors only (Ice-Cyan LIVE + Luminous Amber CUE), selective
//! dimming scrim instead of rainbow borders, spatial bottom progress bar
//! without stressful countdown digits, and a 30 px chrome bar leaving ~95%
//! of the monitor for the 12 static 3D camera tiles.

mod hud;
mod input;
mod layout;
pub(crate) mod phone;
mod watch;

pub(crate) use watch::register as register_watch;

use crate::{
    bridge,
    director::read_feed,
    dlns::radar,
    scene::{self, warmup},
};
use bevy::prelude::*;

// Dark Cockpit palette
pub(crate) const BACKGROUND: Color = Color::srgb_u8(8, 10, 15); // #080A0F
const TOP_BAR_BG: Color = Color::srgb_u8(11, 14, 20); // #0B0E14
const PANEL_BG: Color = Color::srgb_u8(17, 21, 29); // #11151D
const FEED: Color = Color::srgb_u8(14, 17, 23);
const EDGE: Color = Color::srgb_u8(26, 32, 44); // #1A202C (fixed 3px idle frame)
const CHROME_EDGE: Color = Color::srgb_u8(30, 36, 48); // #1E2430
const ACTIVE_CHIP: Color = Color::srgb_u8(42, 50, 66);
const TEXT: Color = Color::srgb_u8(248, 250, 252); // #F8FAFC
const TEXT_SOFT: Color = Color::srgba_u8(226, 232, 240, 184);
const MUTED: Color = Color::srgb_u8(148, 163, 184); // #94A3B8
const DIM_TEXT: Color = Color::srgb_u8(100, 116, 139); // #64748B
const INPUT_EDGE: Color = Color::srgb_u8(71, 85, 105);

// Semantic colors (strictly 2!)
const LIVE_CYAN: Color = Color::srgb_u8(125, 211, 252); // #7DD3FC
const LIVE_CYAN_BG: Color = Color::srgba_u8(125, 211, 252, 46);
const LIVE_CYAN_BORDER: Color = Color::srgba_u8(125, 211, 252, 128);
const CUE_AMBER: Color = Color::srgb_u8(255, 176, 32); // #FFB020
const CUE_PRIME: Color = Color::srgb_u8(255, 209, 102); // #FFD166
const CUE_BLOOM: Color = Color::srgb_u8(255, 243, 196); // #FFF3C4
const CUE_SECONDARY: Color = Color::srgba_u8(255, 176, 32, 102);
const STATUS_GREEN: Color = Color::srgb_u8(34, 197, 94);
const STATUS_WARN: Color = Color::srgb_u8(245, 158, 11);
const HP_LOW_RED: Color = Color::srgb_u8(239, 68, 68);
const HP_NEUTRAL: Color = Color::srgba_u8(203, 213, 225, 115);

// Subtle team accents (3px outer edge only)
const TEAM_HK: Color = Color::srgba_u8(217, 155, 56, 115);
const TEAM_AM: Color = Color::srgba_u8(74, 144, 217, 115);

#[derive(Resource)]
pub(crate) struct UiSettings {
    pub settings_open: bool,
    pub show_cue_tags: bool,
    pub double_click_guard: bool,
    pub phone_copied_until: Option<std::time::Instant>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            settings_open: false,
            show_cue_tags: true,
            double_click_guard: false, // Single-click default for 0ms tournament switching
            phone_copied_until: None,
        }
    }
}

pub(crate) fn register(app: &mut App, start_phone: bool) {
    let mut phone_mirror = phone::PhoneMirror::default();
    if start_phone {
        phone_mirror.start();
    }
    app.init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<UiSettings>()
        .insert_resource(phone_mirror)
        .init_resource::<input::Search>()
        .init_resource::<input::FpsInput>()
        .add_systems(Startup, layout::setup.after(scene::setup))
        .add_systems(
            Update,
            input::input
                .after(read_feed)
                .after(bridge::poll_bridge)
                .after(radar::update_radar)
                .before(crate::scene::actors::update_actors),
        )
        .add_systems(
            Update,
            (hud::refresh, hud::refresh_tiles, phone::sync_phone)
                .chain()
                .after(input::input)
                .after(radar::update_radar)
                .after(bridge::poll_bridge)
                .after(warmup::progress),
        )
        .add_systems(Update, layout::fit_targets);
}

// Top bar & settings components
#[derive(Component)]
struct StatusDot;
#[derive(Component)]
struct MatchField;
#[derive(Component)]
struct MuteCueButton;
#[derive(Component)]
struct PhoneButton;
#[derive(Component)]
struct SettingsButton;
#[derive(Component)]
struct SettingsDrawer;
#[derive(Component)]
struct FpsField;
#[derive(Component, Clone, Copy)]
struct CadencePreset(crate::perf::TileCadence);
#[derive(Component)]
struct ToggleRadarModeButton;
#[derive(Component)]
struct ToggleTagsButton;
#[derive(Component)]
struct ToggleClickButton;
#[derive(Component)]
struct OpenDemoButton;
#[derive(Component)]
struct DemoControlChip;
#[derive(Component)]
struct DemoPauseButton;
#[derive(Component)]
struct DemoSpeedButton;
#[derive(Component)]
struct DemoStopButton;
#[derive(Component)]
struct CopyPhoneUrlButton;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum HudLabel {
    Status,
    Clock,
    Lead,
    MatchValue,
    MatchNotice,
    MuteCue,
    Phone,
    FpsValue,
    FpsStatus,
    RadarMode,
    Tags,
    Click,
    DemoPause,
    DemoSpeed,
    BridgeHealth,
    PhoneUrl,
}

// Tile components (5 Z-layers)
#[derive(Component)]
struct PreviewImage(usize);
#[derive(Component, Clone, Copy)]
struct TileFrame(usize);
#[derive(Component, Clone, Copy)]
struct TileScrim(usize);
#[derive(Component, Clone, Copy)]
struct TileProgressTrack(usize);
#[derive(Component, Clone, Copy)]
struct TileProgressFill(usize);
#[derive(Component, Clone, Copy)]
struct TileSlotPill(usize);
#[derive(Component, Clone, Copy)]
struct TileSlotText(usize);
#[derive(Component, Clone, Copy)]
struct TileRightBadge(usize);
#[derive(Component, Clone, Copy)]
struct TileRightText(usize);
#[derive(Component, Clone, Copy)]
struct TileSecondaryDot(usize);
#[derive(Component, Clone, Copy)]
struct HeroName(usize);
#[derive(Component, Clone, Copy)]
struct TileHpFill(usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_systems_have_no_ecs_query_conflicts() {
        let mut world = World::new();
        let mut s1 = bevy::ecs::system::IntoSystem::into_system(input::input);
        s1.initialize(&mut world);
        let mut s2 = bevy::ecs::system::IntoSystem::into_system(hud::refresh);
        s2.initialize(&mut world);
        let mut s3 = bevy::ecs::system::IntoSystem::into_system(layout::fit_targets);
        s3.initialize(&mut world);
        let mut s4 = bevy::ecs::system::IntoSystem::into_system(hud::refresh_tiles);
        s4.initialize(&mut world);
        let mut s5 = bevy::ecs::system::IntoSystem::into_system(phone::sync_phone);
        s5.initialize(&mut world);
    }
}
