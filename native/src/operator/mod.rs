mod desk_view;
mod hud;
mod live_scenes;
#[cfg(test)]
pub(crate) use live_scenes::Trial;
mod input;
mod layout;
mod rehearsal;
#[cfg(windows)]
mod replay_picker;
#[cfg(windows)]
mod source_start;
mod watch;

pub(crate) use watch::register as register_watch;

use crate::{
    bridge,
    director::read_feed,
    scene::{self, warmup},
};
use bevy::prelude::*;

pub(crate) const BACKGROUND: Color = Color::srgb_u8(24, 25, 28);
const FEED: Color = Color::srgb_u8(16, 17, 19);
const EDGE: Color = Color::srgb_u8(63, 65, 72);
const ACTIVE_CHIP: Color = Color::srgb_u8(52, 56, 66);
const TEXT: Color = Color::srgb_u8(240, 240, 242);
const MUTED: Color = Color::srgb_u8(172, 174, 182);
const INPUT_EDGE: Color = Color::srgb_u8(117, 120, 130);
const ON_AIR_BLUE: Color = Color::srgb_u8(56, 189, 248);

const TAKE_AMBER: Color = Color::srgb_u8(245, 158, 11);
const TAKE_RED: Color = Color::srgb_u8(239, 34, 49);
const TAKE_FLASH: Color = Color::srgb_u8(255, 115, 115);

pub(crate) fn register(app: &mut App, allow_local_mix: bool) {
    live_scenes::register(app);
    app.init_resource::<desk_view::View>()
        .add_systems(Update, desk_view::refresh.after(rehearsal::refresh));
    #[cfg(windows)]
    if allow_local_mix {
        app.insert_non_send_resource(replay_picker::WindowThread);
        app.init_resource::<replay_picker::Picker>().add_systems(
            Update,
            (replay_picker::update, replay_picker::refresh, source_start::refresh).chain().after(input::input).before(crate::dlns::update).before(warmup::progress),
        );
    }
    #[cfg(not(windows))]
    let _ = allow_local_mix;
    app.init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<input::Search>()
        .init_resource::<input::FpsInput>()
        .add_systems(Startup, layout::setup.after(scene::setup))
        .add_systems(
            Update,
            input::input
                .after(read_feed)
                // Apply all reconnects before matching the second click.
                .after(bridge::poll_bridge)
                .before(crate::dlns::update)
                .before(crate::scene::actors::update_actors),
        )
        .add_systems(
            Update,
            (hud::refresh, hud::refresh_tiles, rehearsal::refresh)
                .chain()
                .after(input::input)
                .after(crate::dlns::update)
                .after(bridge::poll_bridge)
                .after(warmup::progress),
        )
        .add_systems(Update, (layout::fit_grids, layout::fit_targets).chain());
}

#[derive(Component)]
struct MatchField;

#[derive(Component)]
struct MatchValue;

#[derive(Component)]
struct MatchStatus;

#[derive(Component)]
struct FpsField;

#[derive(Component)]
struct FpsValue;

#[derive(Component)]
struct FpsStatus;

#[derive(Component, Clone, Copy)]
struct CadencePreset(crate::perf::TileCadence);

#[derive(Component)]
struct CadenceStatus;

#[derive(Component)]
struct PreviewImage(usize);

#[derive(Component)]
struct CameraGrid;

#[derive(Component)]
struct HeroName(usize);

#[derive(Component, Clone, Copy)]
struct TileFrame(usize);

#[derive(Component, Clone, Copy)]
struct TileTimerBar(usize);

#[derive(Component, Clone, Copy)]
struct TileOnAir(usize);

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
        let mut s6 = bevy::ecs::system::IntoSystem::into_system(rehearsal::refresh);
        s6.initialize(&mut world);
    }
}
