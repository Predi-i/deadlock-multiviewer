pub(crate) mod actors;
pub(crate) mod effects;
mod essence_bomb;
mod hero_bounds;
mod links;
pub(crate) mod map;
pub(crate) mod objectives;
mod particle_geometry;
pub(crate) mod particles;

use crate::director::Director;
use bevy::prelude::*;

const AMBER: Color = Color::srgb_u8(240, 178, 100);
const BLUE: Color = Color::srgb_u8(144, 178, 226);

#[derive(Resource)]
pub(crate) struct TeamGlow {
    amber: Handle<StandardMaterial>,
    blue: Handle<StandardMaterial>,
}

pub(crate) fn register(app: &mut App) {
    app.add_systems(Startup, setup);
    links::register(app);
    hero_bounds::register(app);
    essence_bomb::register(app);
    particles::register(app);
}

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    map::spawn(&mut commands, &assets, &director);
    crate::ziplines::spawn(&mut commands, &mut meshes, &mut materials, &director.assets);
    let glow = TeamGlow {
        amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(1.8, 0.9, 0.15, 1.),
            unlit: true,
            ..default()
        }),
        blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.25, 0.95, 2.1, 1.),
            unlit: true,
            ..default()
        }),
    };
    actors::spawn(&mut commands, &mut meshes, &mut materials, &glow);
    effects::spawn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &assets,
        &director,
    );
    links::spawn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &assets,
        &director,
    );
    essence_bomb::spawn(&mut commands, &mut meshes, &mut materials, &assets, &director);
    particles::spawn(&mut commands, &mut meshes, &mut materials, &assets, &director);
    objectives::spawn(&mut commands, &mut meshes, &mut materials);
    commands.insert_resource(glow);
}
