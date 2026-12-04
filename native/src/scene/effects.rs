use super::actors::Actor;
use crate::{
    director::Director,
    match_state::EffectKind,
    spatial::{SCALE, aim, world},
};
use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology, prelude::*};

#[derive(Component, Default)]
pub(crate) struct Spark {
    until: f64,
    flash: bool,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    let tracer = meshes.add(trail_mesh());
    let shot = trail_material(
        director,
        assets,
        materials,
        "combat/tracer.png",
        Color::srgb(1., 0.76, 0.44),
    );
    let muzzle_flash = director
        .assets
        .join("combat/muzzle.png")
        .is_file()
        .then(|| {
            trail_material(
                director,
                assets,
                materials,
                "combat/muzzle.png",
                Color::srgb(1., 0.65, 0.24),
            )
        });
    for flash in [false, true] {
        let material = if flash {
            muzzle_flash.as_ref()
        } else {
            Some(&shot)
        };
        let Some(material) = material else { continue };
        for _ in 0..160 {
            commands.spawn((
                Spark { flash, ..default() },
                Mesh3d(tracer.clone()),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
            ));
        }
    }
}

fn trail_mesh() -> Mesh {
    // Crossed ribbons keep the original trail texture readable from every preview.
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    for (width, normal) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::X)] {
        for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 0.), (1., 1.), (0., 1.)] {
            positions.push((width * (u - 0.5) + Vec3::Z * (v - 0.5)).to_array());
            normals.push(normal.to_array());
            uvs.push([u, v]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

fn trail_material(
    director: &Director,
    assets: &AssetServer,
    materials: &mut Assets<StandardMaterial>,
    path: &'static str,
    color: Color,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: color,
        base_color_texture: director
            .assets
            .join(path)
            .is_file()
            .then(|| assets.load(path)),
        alpha_mode: AlphaMode::Add,
        cull_mode: None,
        unlit: true,
        ..default()
    })
}

pub(crate) fn update_effects(
    mut director: ResMut<Director>,
    clip: Res<crate::camera_clip::CameraClip>,
    actors: Query<&Actor>,
    motions: Query<&crate::animation::Motion>,
    transforms: Query<&GlobalTransform>,
    mut sparks: Query<(&mut Spark, &mut Transform, &mut Visibility)>,
    mut previous_clock: Local<f64>,
) {
    let clock = director.timeline.clock;
    let reset = clock < *previous_clock;
    *previous_clock = clock;
    let has_shots = director.timeline.has_effects();
    let mut trails = Vec::new();
    let mut flashes = Vec::new();
    for (mut spark, transform, mut visibility) in &mut sparks {
        if spark.until != 0. && (reset || spark.until <= clock) {
            spark.until = 0.;
            *visibility = Visibility::Hidden;
        }
        if has_shots && spark.until == 0. {
            if spark.flash {
                flashes.push((spark, transform, visibility));
            } else {
                trails.push((spark, transform, visibility));
            }
        }
    }
    for shot in director.timeline.drain_effects() {
        let tick = f64::from(shot.tick);
        if shot.kind != EffectKind::Shot || clock - tick > 10. {
            continue;
        }
        let at = world(shot.position);
        let direction = aim(shot.angles[0], shot.angles[1]);
        let limit = shot
            .shot
            .range
            .map_or(24., |range| (range * SCALE).clamp(0.05, 48.));
        let end = shot.shot.target.map(world).filter(|target| {
            let offset = *target - at;
            offset.length_squared() <= limit * limit
                && offset.normalize_or_zero().dot(direction) > 0.96
        });
        let (direction, limit) = end.map_or((direction, limit), |target| {
            let offset = target - at;
            (offset.normalize(), offset.length())
        });
        let distance = clip.cast_ray(at, direction, limit);
        let muzzle = shot
            .slot
            .and_then(|slot| {
                let actor = actors
                    .iter()
                    .find(|actor| actor.slot + 1 == usize::from(slot) && actor.flags.alive)?;
                let motion = motions.get(actor.appearance?).ok()?;
                Some(transforms.get(motion.muzzle()?).ok()?.translation())
            })
            .filter(|muzzle| muzzle.distance_squared(at) < 1.6);
        let start = muzzle.unwrap_or(at);
        let travel = at + direction * distance - start;
        if travel.length_squared() > 0.01
            && let Some((mut effect, mut transform, mut visibility)) = trails.pop()
        {
            *transform = Transform::from_translation(start + travel * 0.5)
                .looking_to(travel, Vec3::Y)
                .with_scale(Vec3::new(0.04, 0.04, travel.length()));
            effect.until = tick + 10.;
            *visibility = Visibility::Visible;
        }
        if clock - tick < 5.
            && let Some((mut effect, mut transform, mut visibility)) = flashes.pop()
        {
            *transform = Transform::from_translation(start + direction * 0.13)
                .looking_to(direction, Vec3::Y)
                .with_scale(Vec3::new(0.19, 0.19, 0.38));
            effect.until = tick + 5.;
            *visibility = Visibility::Visible;
        }
    }
}
