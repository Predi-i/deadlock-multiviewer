use bevy::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use super::{
    particle_geometry::{material, quad_mesh},
    particle_material::{ParticleCard, ParticleMaterial},
};
use crate::{
    animation::SOURCE_INCHES_PER_METER,
    cameras::GridExperiment,
    content::projectiles::{DIRECTORY, ParticleVisual, ProjectileCatalog},
    director::{self, Director},
    match_state::projectiles::ProjectileAppearance,
    spatial::SCALE,
};

pub(super) fn register(app: &mut App) {
    app.add_systems(Update, update.after(director::read_feed));
}

#[derive(Clone)]
enum Visual {
    Model(Handle<Scene>),
    Sprite(Handle<ParticleMaterial>, f32),
}

struct Instance {
    entity: Entity,
    appearance: ProjectileAppearance,
}

#[derive(Component)]
struct ProjectileVisual;

#[derive(Default)]
struct Projectiles {
    catalog: Option<ProjectileCatalog>,
    visuals: HashMap<ProjectileAppearance, Option<Visual>>,
    instances: HashMap<(i32, u32), Instance>,
    seen: HashSet<(i32, u32)>,
    sprite: Option<Handle<Mesh>>,
    last_prefetch: Option<i32>,
}

fn model(assets: &AssetServer, root: &Path, id: u64) -> Option<Visual> {
    let path = format!("{DIRECTORY}/{id:016x}.glb");
    root.join(&path)
        .is_file()
        .then(|| Visual::Model(assets.load(GltfAssetLabel::Scene(0).from_asset(path))))
}

fn load_visual(
    appearance: ProjectileAppearance,
    catalog: &ProjectileCatalog,
    director: &Director,
    assets: &AssetServer,
    materials: &mut Assets<ParticleMaterial>,
) -> Option<Visual> {
    if let Some(visual) = appearance
        .model
        .and_then(|id| model(assets, &director.assets, id))
    {
        return Some(visual);
    }
    match catalog.get(appearance.particle?)? {
        ParticleVisual::Model { asset } => model(
            assets,
            &director.assets,
            u64::from_str_radix(asset, 16).ok()?,
        ),
        ParticleVisual::Sprite {
            asset,
            radius,
            tint,
            additive,
        } => {
            let id = u64::from_str_radix(asset, 16).ok()?;
            let path = format!("{DIRECTORY}/{id:016x}.png");
            if !radius.is_finite() || *radius <= 0. || !director.assets.join(&path).is_file() {
                return None;
            }
            let [r, g, b, a] = *tint;
            Some(Visual::Sprite(
                materials.add(ParticleMaterial {
                    base: material(assets.load(path), Color::srgba_u8(r, g, b, a), *additive),
                    extension: ParticleCard { params: Vec4::X },
                }),
                2. * radius * SCALE,
            ))
        }
    }
}

fn update(
    mut commands: Commands,
    director: Res<Director>,
    experiment: Res<GridExperiment>,
    native_engine: Option<Res<crate::particles::NativeParticleEngine>>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ParticleMaterial>>,
    mut transforms: Query<&mut Transform, With<ProjectileVisual>>,
    mut state: Local<Projectiles>,
) {
    if native_engine.is_some_and(|e| e.is_available()) {
        return;
    }
    let Projectiles {
        catalog,
        visuals,
        instances,
        seen,
        sprite,
        last_prefetch,
    } = &mut *state;
    let catalog = catalog.get_or_insert_with(|| {
        ProjectileCatalog::load(&director.assets).unwrap_or_else(|error| {
            eprintln!("Projectile assets: {error:#}");
            ProjectileCatalog::default()
        })
    });
    let mut prepare = |appearance| {
        visuals
            .entry(appearance)
            .or_insert_with(|| load_visual(appearance, catalog, &director, &assets, &mut materials))
            .clone()
    };
    if let Some(tick) = director.timeline.last_tick
        && last_prefetch.is_none_or(|last| tick < last || tick.saturating_sub(last) >= 16)
    {
        *last_prefetch = Some(tick);
        for appearance in director.timeline.upcoming_projectile_appearances() {
            prepare(appearance);
        }
    }
    seen.clear();
    for (sample, position, rotation) in director.timeline.projectile_poses() {
        if experiment.no_effects && !director.focus {
            break;
        }
        let Some(visual) = prepare(sample.appearance) else {
            continue;
        };
        let key = sample.identity();
        seen.insert(key);
        let (rotation, scale) = match &visual {
            Visual::Model(_) => (rotation, SCALE * SOURCE_INCHES_PER_METER),
            Visual::Sprite(_, width) => (Quat::IDENTITY, *width),
        };
        let pose = Transform::from_translation(position)
            .with_rotation(rotation)
            .with_scale(Vec3::splat(scale * sample.scale.unwrap_or(1.)));
        if let Some(instance) = instances.get(&key)
            && instance.appearance == sample.appearance
            && let Ok(mut transform) = transforms.get_mut(instance.entity)
        {
            transform.set_if_neq(pose);
            continue;
        }
        let entity = match visual {
            Visual::Model(scene) => commands
                .spawn((ProjectileVisual, SceneRoot(scene), pose))
                .id(),
            Visual::Sprite(material, _) => {
                let mesh = sprite.get_or_insert_with(|| {
                    meshes.add(quad_mesh(1, true, &[], [1., 0.], &[], None))
                });
                commands
                    .spawn((
                        ProjectileVisual,
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material),
                        pose,
                    ))
                    .id()
            }
        };
        if let Some(old) = instances.insert(
            key,
            Instance {
                entity,
                appearance: sample.appearance,
            },
        ) {
            commands.entity(old.entity).despawn();
        }
    }
    instances.retain(|key, instance| {
        let keep = seen.contains(key);
        if !keep {
            commands.entity(instance.entity).despawn();
        }
        keep
    });
}
