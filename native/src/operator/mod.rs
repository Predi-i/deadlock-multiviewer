mod hud;
mod input;
mod layout;

use crate::{
    director::read_feed,
    scene::{self, map, objectives},
};
use bevy::prelude::*;

pub(crate) fn register(app: &mut App) {
    app.add_systems(Startup, layout::setup.after(scene::setup))
        .add_systems(
            Update,
            input::input.after(read_feed).before(map::check_midtown),
        )
        .add_systems(
            Update,
            (hud::refresh_screen, hud::style_fonts)
                .chain()
                .after(objectives::update_objectives)
                .after(crate::scene::warmup::progress),
        );
}

const INK: Color = Color::srgb_u8(33, 37, 43);
const PANEL: Color = Color::srgb_u8(46, 51, 59);
const EDGE: Color = Color::srgb_u8(65, 72, 81);
const MUTED: Color = Color::srgb_u8(169, 180, 191);
const TEXT: Color = Color::srgb_u8(239, 242, 245);
const AMBER: Color = Color::srgb_u8(240, 178, 100);
const BLUE: Color = Color::srgb_u8(144, 178, 226);
const DANGER: Color = Color::srgb_u8(255, 153, 135);
const READY: Color = Color::srgb_u8(146, 217, 171);

#[derive(Component, Clone, Copy)]
enum Action {
    Edit,
    Connect,
    Demo,
    Focus,
    Quality,
    Pause,
    Take,
    Pick(usize),
    TakeSlot(usize),
    Setup,
    CopySetup,
    Arm,
}

#[derive(Component, Clone, Copy)]
enum Label {
    Input,
    Status,
    Selected,
    Cut,
    Fps,
    Mode,
    Quality,
    Focus,
    Pause,
    Hero(usize),
    Health(usize),
    FocusHero,
    Arm,
}

#[derive(Component)]
struct Health(usize);

#[derive(Component)]
struct Grid;

#[derive(Component)]
struct Focus;

#[derive(Component)]
struct WarmupPanel;

#[derive(Component)]
struct Setup;

#[derive(Component)]
struct PreviewImage(Option<usize>);

#[derive(Resource)]
struct Typeface {
    regular: Handle<Font>,
    semibold: Handle<Font>,
}
