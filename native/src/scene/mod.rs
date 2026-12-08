pub(crate) mod actors;
mod carried_souls;
pub(crate) mod effects;
mod essence_bomb;
mod grid_objectives;
mod hero_bounds;
mod links;
pub(crate) mod map;
pub(crate) mod objectives;
mod particle_geometry;
pub(crate) mod particle_material;
pub(crate) mod particles;
mod pickup_visuals;
mod pickups;
mod projectiles;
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
    app.add_systems(
        PostUpdate,
        (
            apply_grid_isolation.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
            map::set_preview_ranges
                .after(bevy::transform::TransformSystems::Propagate)
                .after(bevy::camera::visibility::VisibilitySystems::CalculateBounds)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        ),
    );
    links::register(app);
    hero_bounds::register(app);
    essence_bomb::register(app);
    particles::register(app);
    crate::particles::register(app);
    pickup_visuals::register(app);
    carried_souls::register(app);
    pickups::register(app);
    projectiles::register(app);
    rift::register(app);
    urn::register(app);
    particle_material::register(app);
}

#[allow(clippy::too_many_arguments)]
fn apply_grid_isolation(
    director: Res<Director>,
    experiment: Res<crate::cameras::GridExperiment>,
    warmup: Res<warmup::SceneWarmup>,
    mut maps: Query<&mut Visibility, With<map::MapScene>>,
    mut objectives: Query<
        &mut Visibility,
        (
            Or<(
                With<objectives::WorldModel>,
                With<objectives::ObjectiveMarker>,
                With<pickup_visuals::PickupVisual>,
            )>,
            Without<map::MapScene>,
        ),
    >,
    mut actors: Query<
        &mut Visibility,
        (
            With<actors::Actor>,
            Without<map::MapScene>,
            Without<objectives::WorldModel>,
            Without<objectives::ObjectiveMarker>,
            Without<pickup_visuals::PickupVisual>,
        ),
    >,
    mut effects: Query<
        &mut Visibility,
        (
            Or<(With<effects::Spark>, With<particles::ImportedParticle>)>,
            Without<map::MapScene>,
            Without<objectives::WorldModel>,
            Without<objectives::ObjectiveMarker>,
            Without<pickup_visuals::PickupVisual>,
            Without<actors::Actor>,
        ),
    >,
) {
    if !warmup.show_preview(&director) {
        return;
    }
    if experiment.no_map {
        for mut vis in &mut maps {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if experiment.no_objectives {
        for mut vis in &mut objectives {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if experiment.no_actors {
        for mut vis in &mut actors {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if experiment.no_effects {
        for mut vis in &mut effects {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
}

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut card_materials: ResMut<Assets<particle_material::ParticleMaterial>>,
    experiment: Res<crate::cameras::GridExperiment>,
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
        experiment.batched_tracers && !director.focus,
    );
    links::spawn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &assets,
        &director,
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
