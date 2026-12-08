pub(crate) mod actors;
mod carried_souls;
pub(crate) mod effects;
mod essence_bomb;
mod grid_objectives;
mod hero_bounds;
pub(crate) mod map;
pub(crate) mod objectives;
pub(crate) mod particle_material;
mod pickup_visuals;
mod pickups;
mod rift;
mod urn;
pub(crate) mod warmup;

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
    hero_bounds::register(app);
    essence_bomb::register(app);
    crate::particles::register(app);
    pickup_visuals::register(app);
    carried_souls::register(app);
    pickups::register(app);
    rift::register(app);
    urn::register(app);
    particle_material::register(app);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut card_materials: ResMut<Assets<particle_material::ParticleMaterial>>,
    mut pending_map: ResMut<map::PendingMapData>,
) {
    let zipline_routes = map::spawn(&mut commands, &mut images, pending_map.0.take());
    crate::ziplines::spawn(&mut commands, &mut meshes, &mut materials, zipline_routes);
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
        false,
    );
    essence_bomb::spawn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &assets,
        &director,
    );
    objectives::spawn(&mut commands, &mut meshes, &mut materials, &director);
    let pickup_catalog = crate::content::pickups::PickupCatalog::load(
        &director.assets,
        director.focus,
        &assets,
    );
    let pickup_common = pickup_visuals::init_common_art(&mut meshes);
    pickups::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    urn::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    rift::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    commands.insert_resource(pickup_catalog);
    commands.insert_resource(pickup_common);
    commands.insert_resource(glow);
}
