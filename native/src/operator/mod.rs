mod hud;
mod input;
mod layout;
mod watch;

pub(crate) use watch::register as register_watch;

use crate::{
    director::read_feed,
    scene::{self, warmup},
};
use bevy::prelude::*;

pub(crate) const BACKGROUND: Color = Color::srgb_u8(24, 25, 28);
const FEED: Color = Color::srgb_u8(16, 17, 19);
const EDGE: Color = Color::srgb_u8(63, 65, 72);
const TEXT: Color = Color::srgb_u8(240, 240, 242);
const MUTED: Color = Color::srgb_u8(172, 174, 182);
const INPUT_EDGE: Color = Color::srgb_u8(117, 120, 130);

pub(crate) fn register(app: &mut App) {
    app.init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<input::Search>()
        .add_systems(Startup, layout::setup.after(scene::setup))
        .add_systems(
            Update,
            input::input.after(read_feed).before(crate::scene::actors::update_actors),
        )
        .add_systems(
            Update,
            hud::refresh.after(input::input).after(warmup::progress),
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
struct PreviewImage(usize);

#[derive(Component)]
struct CameraGrid;

#[derive(Component)]
struct HeroName(usize);
