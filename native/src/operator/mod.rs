//! Original Multiviewer UI (32cef34 layout & visual identity) paired with
//! the new calm Interest Radar cue UX (Cyan LIVE + Amber-Gold Spotlight CUE +
//! selective dimming during active cues + spatial progress bar) and built-in
//! LAN Phone Mirror.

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

// Original 32cef34 palette
pub(crate) const BACKGROUND: Color = Color::srgb_u8(24, 25, 28);
const FEED: Color = Color::srgb_u8(16, 17, 19);
const EDGE: Color = Color::srgb_u8(63, 65, 72);
const ACTIVE_CHIP: Color = Color::srgb_u8(52, 56, 66);
const TEXT: Color = Color::srgb_u8(240, 240, 242);
const MUTED: Color = Color::srgb_u8(172, 174, 182);
const INPUT_EDGE: Color = Color::srgb_u8(117, 120, 130);
const ON_AIR_BLUE: Color = Color::srgb_u8(56, 189, 248);

// High-salience 2-color cue semantics (Cyan LIVE + Broadcast Spotlight Gold CUE)
const CUE_AMBER: Color = Color::srgb_u8(255, 160, 0);
const CUE_PRIME: Color = Color::srgb_u8(255, 218, 26);
const CUE_BLOOM: Color = Color::srgb_u8(255, 255, 255);
const CUE_GLOW_INNER: Color = Color::srgba_u8(255, 176, 0, 145);
const CUE_SECONDARY: Color = Color::srgba_u8(255, 176, 32, 210);
const STATUS_WARN: Color = Color::srgb_u8(245, 158, 11);

#[derive(Resource, Default)]
pub(crate) struct UiSettings {
    pub phone_copied_until: Option<std::time::Instant>,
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
        .add_systems(Update, (layout::fit_grids, layout::fit_targets).chain());
}

// Header controls
#[derive(Component)]
struct MatchField;
#[derive(Component)]
struct FpsField;
#[derive(Component, Clone, Copy)]
struct CadencePreset(crate::perf::TileCadence);
#[derive(Component)]
struct RadarModeButton;
#[derive(Component)]
struct PhoneButton;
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
struct ToolsStatusButton;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum HudLabel {
    MatchValue,
    MatchStatus,
    FpsValue,
    FpsStatus,
    CadenceStatus,
    RadarMode,
    Phone,
    DemoPause,
    DemoSpeed,
    ToolsStatus,
}

// Grid & tile components
#[derive(Component)]
struct CameraGrid;
#[derive(Component)]
struct PreviewImage(usize);
#[derive(Component, Clone, Copy)]
struct TileFrame(usize);
#[derive(Component, Clone, Copy)]
struct TileScrim(usize);
#[derive(Component, Clone, Copy)]
struct TileCueRing(usize);
#[derive(Component, Clone, Copy)]
struct TileCueInnerGlow(usize);
#[derive(Component, Clone, Copy)]
struct TileTimerTrack(usize);
#[derive(Component, Clone, Copy)]
struct TileTimerBar(usize);
#[derive(Component, Clone, Copy)]
struct TileOnAir(usize);
#[derive(Component, Clone, Copy)]
struct TileCueBadge(usize);
#[derive(Component, Clone, Copy)]
struct TileCueText(usize);
#[derive(Component, Clone, Copy)]
struct TileSecondaryDot(usize);
#[derive(Component, Clone, Copy)]
struct HeroCaption(usize);
#[derive(Component, Clone, Copy)]
struct HeroName(usize);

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
        let mut s3 = bevy::ecs::system::IntoSystem::into_system(layout::fit_grids);
        s3.initialize(&mut world);
        let mut s4 = bevy::ecs::system::IntoSystem::into_system(layout::fit_targets);
        s4.initialize(&mut world);
        let mut s5 = bevy::ecs::system::IntoSystem::into_system(hud::refresh_tiles);
        s5.initialize(&mut world);
        let mut s6 = bevy::ecs::system::IntoSystem::into_system(phone::sync_phone);
        s6.initialize(&mut world);
    }
}
