//! Tournament Broadcast UI:
//! - Compact single-row header (Match ID + Settings, zero dev clutter)
//! - Team banks with Deadlock team accent bars (Hidden King `#D4870C` / Archmother `#4E76C4`)
//! - High-salience Broadcast Spotlight cues + Hero portrait icons & respawn countdown overlays
//! - Two-pane desktop Settings dialog (left sidebar navigation + clean flat controls on right).

mod hud;
mod input;
mod layout;
pub(crate) mod phone;
mod settings;
mod watch;

pub(crate) use settings::UiSettings;
pub(crate) use watch::register as register_watch;

use crate::{
    bridge,
    director::read_feed,
    dlns::radar,
    scene::{self, warmup},
};
use bevy::prelude::*;

// Core dark broadcast palette (OBS / Deadlock neutral slate)
pub(crate) const BACKGROUND: Color = Color::srgb_u8(18, 19, 22);
const SIDEBAR_BG: Color = Color::srgb_u8(20, 22, 26);
const PANEL_BG: Color = Color::srgb_u8(26, 28, 33);
const SEGMENT_WELL: Color = Color::srgb_u8(17, 19, 23);
const SEGMENT_HOVER: Color = Color::srgb_u8(30, 34, 42);
const SEGMENT_PRESSED: Color = Color::srgb_u8(44, 49, 60);
const SEGMENT_ACTIVE: Color = Color::srgb_u8(52, 57, 69);
const SEGMENT_ACTIVE_HOVER: Color = Color::srgb_u8(62, 68, 82);
const BUTTON_BG: Color = Color::srgb_u8(36, 39, 47);
const BUTTON_HOVER: Color = Color::srgb_u8(48, 53, 64);
const BUTTON_PRESSED: Color = Color::srgb_u8(60, 66, 79);
const FEED: Color = Color::srgb_u8(14, 15, 18);
const DIVIDER: Color = Color::srgb_u8(38, 42, 51);
const EDGE: Color = Color::srgb_u8(48, 52, 62);
const INPUT_EDGE: Color = Color::srgb_u8(78, 84, 98);
const NAV_HOVER_BG: Color = Color::srgb_u8(28, 31, 38);
const NAV_ACTIVE_BG: Color = Color::srgb_u8(35, 39, 48);
const NAV_ACCENT: Color = Color::srgb_u8(232, 235, 242);
const TEXT: Color = Color::srgb_u8(238, 240, 244);
const TEXT_HOVER: Color = Color::srgb_u8(204, 209, 220);
const MUTED: Color = Color::srgb_u8(136, 142, 156);
const SUBTLE: Color = Color::srgb_u8(108, 114, 128);
const ON_AIR_BLUE: Color = Color::srgb_u8(56, 189, 248);

// Exact Deadlock in-game team colors sampled from user screenshots
const TEAM_HIDDEN_KING: Color = Color::srgb_u8(212, 135, 12); // #D4870C
const TEAM_ARCHMOTHER: Color = Color::srgb_u8(78, 118, 196); // #4E76C4

// High-salience 2-color cue semantics (Cyan LIVE + Broadcast Spotlight Gold CUE)
const CUE_AMBER: Color = Color::srgb_u8(255, 160, 0);
const CUE_PRIME: Color = Color::srgb_u8(255, 218, 26);
const CUE_BLOOM: Color = Color::srgb_u8(255, 255, 255);
const CUE_GLOW_INNER: Color = Color::srgba_u8(255, 176, 0, 145);
const CUE_SECONDARY: Color = Color::srgba_u8(255, 176, 32, 210);
const STATUS_WARN: Color = Color::srgb_u8(245, 158, 11);

pub(crate) fn register(app: &mut App, start_phone: bool, enable_update_check: bool) {
    let mut phone_mirror = phone::PhoneMirror::default();
    if start_phone {
        phone_mirror.start();
    }
    app.init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<GridBankColumns>()
        .init_resource::<settings::UiSettings>()
        .init_resource::<watch::WatchHealth>()
        .insert_resource(crate::mod_install::ModInstaller::spawn_initial_scan())
        .insert_resource(crate::app_update::AppUpdater::spawn_startup(enable_update_check))
        .insert_resource(phone_mirror)
        .init_resource::<input::Search>()
        .init_resource::<input::FpsInput>()
        .add_systems(
            Startup,
            (
                settings::apply_saved_settings_on_startup,
                layout::setup.after(scene::setup),
            )
                .chain(),
        )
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
            (
                settings::play_cue_audio_on_transition,
                hud::sync_window_behavior,
                hud::refresh,
                hud::refresh_settings_modal,
                hud::refresh_settings_general,
                hud::refresh_settings_graphics,
                hud::refresh_interactive_chrome,
                hud::refresh_tiles,
                phone::sync_phone,
            )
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
struct RetryFeedButton;
#[derive(Component)]
struct AppUpdateNoticeGroup;
#[derive(Component)]
struct AppUpdateNoticeButton;
#[derive(Component)]
struct AppUpdateDismissButton;
#[derive(Component)]
struct SetupBridgeButton;
#[derive(Component)]
struct CondebugNoticeGroup;
#[derive(Component)]
struct CondebugNoticeButton;
#[derive(Component)]
struct CondebugNoticeDismissButton;
#[derive(Component)]
struct HotkeysNoticeGroup;
#[derive(Component)]
struct HotkeysNoticeButton;
#[derive(Component)]
struct HotkeysNoticeDismissButton;
#[derive(Component)]
struct SettingsOpenButton;
#[derive(Component)]
struct DemoControlChip;
#[derive(Component)]
struct DemoPauseButton;
#[derive(Component)]
struct DemoSpeedButton;
#[derive(Component)]
struct DemoStopButton;

// Settings dialog & sidebar navigation
#[derive(Component)]
struct SettingsBackdrop;
#[derive(Component)]
struct SettingsPanel;
#[derive(Component)]
struct SettingsCloseButton;
#[derive(Component, Clone, Copy)]
struct SettingsTabButton(settings::SettingsTab);
#[derive(Component, Clone, Copy)]
struct SettingsTabRail(settings::SettingsTab);
#[derive(Component, Clone, Copy)]
struct SettingsTabBody(settings::SettingsTab);

// General controls
#[derive(Component)]
struct ModInstallButton;
#[derive(Component)]
struct ModUninstallButton;
#[derive(Component)]
struct AppUpdateActionButton;
#[derive(Component, Clone, Copy)]
struct TileClickModeButton(bool); // false=Single, true=Double
#[derive(Component, Clone, Copy)]
struct AlwaysOnTopButton(bool); // false=Off, true=On

// Alerts & Audio controls
#[derive(Component, Clone, Copy)]
struct AlertsEnableButton(bool); // true=On, false=Off
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum AlertFilterKind {
    Fights,
    Urn,
    Patron,
    MidBoss,
}
#[derive(Component, Clone, Copy)]
struct AlertFilterButton(AlertFilterKind);
#[derive(Component, Clone, Copy)]
struct FightBehaviorButton(bool); // false=Escalate, true=Never Interrupt
#[derive(Component, Clone, Copy)]
struct SoundPresetButton(settings::SoundPreset);
#[derive(Component)]
struct VolumeSliderTrack;
#[derive(Component)]
struct VolumeSliderFill;
#[derive(Component)]
struct VolumeSliderThumb;
#[derive(Component)]
struct CustomSoundRow;
#[derive(Component)]
struct CustomSoundPickButton;
#[derive(Component)]
struct SoundTestButton;

// Hotkeys controls
#[derive(Component, Clone, Copy)]
struct GlobalHotkeysButton(bool); // true=On, false=Off
#[derive(Component, Clone, Copy)]
struct HotkeyBindButton(settings::HotkeyAction);
#[derive(Component, Clone, Copy)]
struct HotkeyClearButton(settings::HotkeyAction);

// Graphics controls
#[derive(Component, Clone, Copy)]
struct CadencePreset(crate::perf::TileCadence);
#[derive(Component, Clone, Copy)]
struct FpsPresetButton(Option<u32>);
#[derive(Component)]
struct FpsField;
#[derive(Component, Clone, Copy)]
struct TileResButton(u32);
#[derive(Component, Clone, Copy)]
struct BloomOverrideButton(bool);
#[derive(Component, Clone, Copy)]
struct ParticlesButton(bool);
#[derive(Component, Clone, Copy)]
struct DrawDistButton(f32);

// Dev controls
#[derive(Component)]
struct OpenDemoButton;
#[derive(Component, Clone, Copy)]
struct PhoneToggleButton(bool); // true=On, false=Off
#[derive(Component)]
struct PhoneUrlRow;
#[derive(Component)]
struct PhoneUrlCopyButton;
#[derive(Component, Clone, Copy)]
struct ShowFpsButton(bool); // true=On, false=Off
#[derive(Component)]
struct OpenLogsButton;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum HudLabel {
    HeaderStatus,
    HeaderFps,
    MatchValue,
    AppUpdatePillLabel,
    SetupBridgeLabel,
    DemoPause,
    DemoSpeed,
    // Settings labels
    SettingsSectionTitle,
    TabLabel(settings::SettingsTab),
    ModInstallStatus,
    ModInstallBtnLabel,
    AppUpdateStatus,
    AppUpdateBtnLabel,
    AutoAttachStatus,
    FightBehaviorDesc,
    VolumeValue,
    CustomSoundName,
    HotkeyValue(settings::HotkeyAction),
    FpsValue,
    FpsError,
    GraphicsDesc,
    PhoneStatus,
    MapLoadingText,
}

// Grid & tile components
#[derive(Resource)]
pub(super) struct GridBankColumns(pub(super) [usize; 2]);

impl Default for GridBankColumns {
    fn default() -> Self {
        Self([2, 2])
    }
}

#[derive(Component)]
struct MapLoadingBanner;
#[derive(Component, Clone, Copy)]
struct CameraGrid(usize);
#[derive(Component)]
struct PreviewImage(usize);
#[derive(Component, Clone, Copy)]
struct TileFrame(usize);
#[derive(Component, Clone, Copy)]
struct TileScrim(usize);
#[derive(Component, Clone, Copy)]
struct TileCueRing(usize);
#[derive(Component)]
struct TileCueInnerGlow;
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
struct TileNumberText(usize);
#[derive(Component, Clone, Copy)]
struct HeroIconNode(usize);
#[derive(Component, Clone, Copy)]
struct HeroName(usize);
#[derive(Component, Clone, Copy)]
struct TileRespawnBadge(usize);
#[derive(Component, Clone, Copy)]
struct TileRespawnText(usize);

/// Computes active team size for the grid layout (6 for standard 6v6, 3 for 3v3 Street Brawl, 4 for 4v4).
pub(super) fn effective_per_team(
    shown: &[Option<crate::match_state::Player>; crate::SLOT_COUNT],
) -> usize {
    let c0 = shown[0..6].iter().filter(|p| p.is_some()).count();
    let c1 = shown[6..12].iter().filter(|p| p.is_some()).count();
    let m = c0.max(c1);
    if m == 0 || m > 4 {
        6
    } else if m <= 3 {
        3
    } else {
        4
    }
}

/// Computes each internal slot's visual rank (`0..6` within its team bank) to match
/// Deadlock's TopBar left-to-right order (`1..6` Hidden King, `7..12` Archmother).
///
/// Uses live TopBar cards reported by `Deadlock-Mod` (sorted by visual screen X in Panorama,
/// matched by hero ID, player name, or hero name) when connected, falling back to ascending
/// assigned lane (`1=Yellow`, `4=Blue`, `6=Green`) then lobby slot.
pub(super) fn compute_topbar_ranks<'a, F>(
    shown: &'a [Option<crate::match_state::Player>; crate::SLOT_COUNT],
    topbar_team2: &[crate::bridge::TopBarEntry],
    topbar_team3: &[crate::bridge::TopBarEntry],
    hero_name_for: F,
) -> [usize; crate::SLOT_COUNT]
where
    F: Fn(&'a crate::match_state::Player) -> &'a str,
{
    let mut ranks = [0usize; crate::SLOT_COUNT];
    for team in 0..2 {
        let base = team * 6;
        let topbar = if team == 0 { topbar_team2 } else { topbar_team3 };
        let mut used = [false; 6];
        let mut ordered = Vec::with_capacity(6);

        // 1. Exact TopBar left-to-right order reported by Deadlock Panorama HUD.
        for entry in topbar {
            let matched = if entry.id > 0 {
                (0..6).find(|&i| {
                    !used[i] && shown[base + i].as_ref().is_some_and(|p| p.hero == entry.id)
                })
            } else {
                None
            }
            .or_else(|| {
                let target = entry.name.trim();
                (!target.is_empty()).then(|| {
                    (0..6).find(|&i| {
                        !used[i]
                            && shown[base + i]
                                .as_ref()
                                .is_some_and(|p| p.name.trim().eq_ignore_ascii_case(target))
                    })
                })?
            })
            .or_else(|| {
                let target = entry.hero.trim();
                (!target.is_empty()).then(|| {
                    (0..6).find(|&i| {
                        !used[i]
                            && shown[base + i]
                                .as_ref()
                                .is_some_and(|p| hero_name_for(p).trim().eq_ignore_ascii_case(target))
                    })
                })?
            });
            if let Some(local) = matched {
                used[local] = true;
                ordered.push(local);
            }
        }

        // 2. Remaining occupied slots sorted by Deadlock lane order (Yellow=1, Blue=4, Green=6) then lobby slot.
        let mut remaining: Vec<usize> = (0..6)
            .filter(|&i| !used[i] && shown[base + i].is_some())
            .collect();
        remaining.sort_by_key(|&i| {
            let p = shown[base + i].as_ref().expect("filtered Some");
            let lane_key = if p.lane > 0 { p.lane } else { u8::MAX };
            (lane_key, p.slot, i)
        });
        for local in remaining {
            used[local] = true;
            ordered.push(local);
        }

        // 3. Unoccupied slots trail at the end in slot order.
        for local in 0..6 {
            if !used[local] {
                ordered.push(local);
            }
        }

        for (rank, local) in ordered.into_iter().enumerate() {
            ranks[base + local] = rank;
        }
    }
    ranks
}

/// TopBar left-to-right 1-based player number (`1..6` & `7..12` in 6v6; `1..3` & `4..6` in 3v3).
pub(super) fn display_slot_number(team: usize, rank: usize, per_team: usize) -> usize {
    if team == 0 {
        rank + 1
    } else {
        per_team + rank + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_player(slot: u8, hero: u32, team: u8, lane: u8) -> crate::match_state::Player {
        crate::match_state::Player {
            slot,
            controller_index: i32::from(slot),
            pawn_index: i32::from(slot) + 100,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            hero,
            team,
            lane,
            name: format!("P{slot}"),
            position: [0.0; 3],
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            eye_angles: [0.0; 2],
            body_yaw: 0.0,
            hp: 500,
            max_hp: 500,
            respawn_secs: None,
            hidden: false,
            scale: 1.0,
            model_override: None,
            flags: Default::default(),
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    #[test]
    fn topbar_ranks_follow_bridge_order_and_fall_back_to_lane_order() {
        let mut shown: [Option<crate::match_state::Player>; crate::SLOT_COUNT] =
            std::array::from_fn(|_| None);
        // Lobby slots scrambled across lanes:
        // slot 0 -> hero 13 (Green=6), slot 1 -> hero 15 (Yellow=1), slot 2 -> hero 27 (Blue=4)
        shown[0] = Some(test_player(1, 13, 2, 6));
        shown[1] = Some(test_player(2, 15, 2, 1));
        shown[2] = Some(test_player(3, 27, 2, 4));
        shown[6] = Some(test_player(7, 2, 3, 4));
        shown[7] = Some(test_player(8, 10, 3, 1));
        shown[8] = Some(test_player(9, 17, 3, 6));

        let no_hero_name = |_: &crate::match_state::Player| "";

        // Without bridge: sorts by lane Yellow(1) -> Blue(4) -> Green(6)
        let lane_ranks = compute_topbar_ranks(&shown, &[], &[], no_hero_name);
        assert_eq!(lane_ranks[1], 0); // hero 15 (Yellow) -> #1
        assert_eq!(lane_ranks[2], 1); // hero 27 (Blue)   -> #2
        assert_eq!(lane_ranks[0], 2); // hero 13 (Green)  -> #3
        assert_eq!(lane_ranks[7], 0); // hero 10 (Yellow) -> #4 (3v3) / #7 (6v6)
        assert_eq!(lane_ranks[6], 1); // hero 2  (Blue)   -> #5 / #8
        assert_eq!(lane_ranks[8], 2); // hero 17 (Green)  -> #6 / #9
        assert_eq!(effective_per_team(&shown), 3);
        assert_eq!(display_slot_number(0, lane_ranks[1], 3), 1);
        assert_eq!(display_slot_number(1, lane_ranks[7], 3), 4);
        assert_eq!(display_slot_number(1, lane_ranks[7], 6), 7);

        // With live Panorama TopBar entries (matching by hero ID OR player name when id=0):
        let e = |id: u32, name: &str| crate::bridge::TopBarEntry {
            id,
            name: name.to_owned(),
            hero: String::new(),
        };
        let bridge_ranks = compute_topbar_ranks(
            &shown,
            &[e(0, "P3"), e(13, ""), e(0, "P2")],
            &[e(17, ""), e(0, "P7"), e(10, "")],
            no_hero_name,
        );
        assert_eq!(bridge_ranks[2], 0); // P3 (hero 27) -> #1
        assert_eq!(bridge_ranks[0], 1); // hero 13 -> #2
        assert_eq!(bridge_ranks[1], 2); // P2 (hero 15) -> #3
        assert_eq!(bridge_ranks[8], 0); // hero 17 -> first on team 3
        assert_eq!(bridge_ranks[6], 1); // P7 (hero 2) -> second on team 3
        assert_eq!(bridge_ranks[7], 2); // hero 10 -> third on team 3
    }

    #[test]
    fn operator_systems_have_no_ecs_query_conflicts() {
        let mut world = World::new();
        let mut s1 = bevy::ecs::system::IntoSystem::into_system(input::input);
        s1.initialize(&mut world);
        let mut s2 = bevy::ecs::system::IntoSystem::into_system(hud::refresh);
        s2.initialize(&mut world);
        let mut s2b = bevy::ecs::system::IntoSystem::into_system(hud::refresh_settings_modal);
        s2b.initialize(&mut world);
        let mut s2g = bevy::ecs::system::IntoSystem::into_system(hud::refresh_settings_general);
        s2g.initialize(&mut world);
        let mut s2c = bevy::ecs::system::IntoSystem::into_system(hud::refresh_settings_graphics);
        s2c.initialize(&mut world);
        let mut s2d = bevy::ecs::system::IntoSystem::into_system(hud::refresh_interactive_chrome);
        s2d.initialize(&mut world);
        let mut s2w = bevy::ecs::system::IntoSystem::into_system(hud::sync_window_behavior);
        s2w.initialize(&mut world);
        let mut s3 = bevy::ecs::system::IntoSystem::into_system(layout::fit_grids);
        s3.initialize(&mut world);
        let mut s4 = bevy::ecs::system::IntoSystem::into_system(layout::fit_targets);
        s4.initialize(&mut world);
        let mut s5 = bevy::ecs::system::IntoSystem::into_system(hud::refresh_tiles);
        s5.initialize(&mut world);
        let mut s6 = bevy::ecs::system::IntoSystem::into_system(phone::sync_phone);
        s6.initialize(&mut world);
        let mut s7 =
            bevy::ecs::system::IntoSystem::into_system(settings::play_cue_audio_on_transition);
        s7.initialize(&mut world);
    }
}
