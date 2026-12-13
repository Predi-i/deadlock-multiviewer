use super::actors::Actor;
use crate::{
    director::Director,
    match_state::EffectKind,
    spatial::{SCALE, aim, world},
};
use bevy::{
    asset::RenderAssetUsages, camera::primitives::Aabb, mesh::PrimitiveTopology, prelude::*,
};

const CAPACITY: usize = 160;

#[derive(Component, Default)]
pub(crate) struct Spark {
    until: f64,
    flash: bool,
}

#[derive(Resource)]
pub(crate) struct TracerBatches {
    meshes: [Option<(Entity, Handle<Mesh>)>; 2],
    active: [Vec<(f64, Transform)>; 2],
    dirty: [bool; 2],
}

impl TracerBatches {
    fn push(&mut self, kind: usize, until: f64, transform: Transform) {
        if self.meshes[kind].is_some() && self.active[kind].len() < CAPACITY {
            self.active[kind].push((until, transform));
            self.dirty[kind] = true;
        }
    }

    fn expire(&mut self, clock: f64, reset: bool) {
        for (active, dirty) in self.active.iter_mut().zip(&mut self.dirty) {
            let count = active.len();
            active.retain(|(until, _)| !reset && *until > clock);
            *dirty |= active.len() != count;
        }
    }
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
    batch: bool,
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
    let mut batch_handles = [None, None];
    for flash in [false, true] {
        let material = if flash {
            muzzle_flash.as_ref()
        } else {
            Some(&shot)
        };
        let Some(material) = material else { continue };
        if batch {
            let mesh = meshes.add(trail_mesh());
            let entity = commands
                .spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                    Visibility::Hidden,
                    Aabb::default(),
                ))
                .id();
            batch_handles[usize::from(flash)] = Some((entity, mesh));
            continue;
        }
        for _ in 0..CAPACITY {
            commands.spawn((
                Spark { flash, ..default() },
                Mesh3d(tracer.clone()),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
            ));
        }
    }
    if batch {
        commands.insert_resource(TracerBatches {
            meshes: batch_handles,
            active: std::array::from_fn(|_| Vec::with_capacity(CAPACITY)),
            dirty: [false; 2],
        });
    }
}

fn trail_mesh() -> Mesh {
    ribbon_mesh(std::iter::once(Transform::IDENTITY)).0
}

fn ribbon_mesh(transforms: impl IntoIterator<Item = Transform>) -> (Mesh, Aabb) {
    // Crossed ribbons keep the original trail texture readable from every preview.
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for pose in transforms {
        for (width, normal) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::X)] {
            for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 0.), (1., 1.), (0., 1.)] {
                let position = pose.transform_point(width * (u - 0.5) + Vec3::Z * (v - 0.5));
                min = min.min(position);
                max = max.max(position);
                positions.push(position.to_array());
                normals.push((pose.rotation * normal).to_array());
                uvs.push([u, v]);
            }
        }
    }
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    (mesh, Aabb::from_min_max(min, max))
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn update_effects(
    mut director: ResMut<Director>,
    clip: Res<crate::camera_clip::CameraClip>,
    actors: Query<&Actor>,
    motions: Query<&crate::animation::Motion>,
    ag2_bindings: Query<&crate::animation::ag2::apply::Ag2RigBinding>,
    transforms: Query<&GlobalTransform>,
    mut sparks: Query<(&mut Spark, &mut Transform, &mut Visibility)>,
    mut previous_clock: Local<f64>,
    batches: Option<ResMut<TracerBatches>>,
) {
    let clock = director.timeline.clock;
    let reset = clock < *previous_clock;
    *previous_clock = clock;
    let mut batches = batches;
    if let Some(batches) = &mut batches {
        batches.expire(clock, reset);
    }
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
        let is_bullet = shot.kind == EffectKind::Shot
            || (shot.kind == EffectKind::Ability && shot.shot.shooter.is_some());
        if !is_bullet || clock - tick > 10. {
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
        // A static proxy can bound a visual tracer, not establish a hit or
        // supply a victim. Keep the packet endpoint on a miss.
        let distance = clip
            .static_contact(at, at + direction * limit)
            .map_or(limit, |contact| contact.distance);
        let muzzle = shot
            .slot
            .and_then(|slot| {
                let actor = actors
                    .iter()
                    .find(|actor| actor.slot + 1 == usize::from(slot) && actor.flags.alive)?;
                let appearance = actor.appearance?;
                if let Ok(binding) = ag2_bindings.get(appearance)
                    && binding.direct_active
                    && let Ok(root_gt) = transforms.get(appearance)
                    && let Some(pos) = binding.muzzle_world_pos(root_gt)
                {
                    return Some(pos);
                }
                let motion = motions.get(appearance).ok()?;
                Some(transforms.get(motion.muzzle()?).ok()?.translation())
            })
            .filter(|muzzle| muzzle.distance_squared(at) < 1.6);
        let start = muzzle.unwrap_or(at);
        let travel = at + direction * distance - start;
        if travel.length_squared() > 0.01 {
            let pose = Transform::from_translation(start + travel * 0.5)
                .looking_to(travel, Vec3::Y)
                .with_scale(Vec3::new(0.04, 0.04, travel.length()));
            if let Some(batches) = &mut batches {
                batches.push(0, tick + 10., pose);
            } else if let Some((mut effect, mut transform, mut visibility)) = trails.pop() {
                *transform = pose;
                effect.until = tick + 10.;
                *visibility = Visibility::Visible;
            }
        }
        if clock - tick < 5. {
            let pose = Transform::from_translation(start + direction * 0.13)
                .looking_to(direction, Vec3::Y)
                .with_scale(Vec3::new(0.19, 0.19, 0.38));
            if let Some(batches) = &mut batches {
                batches.push(1, tick + 5., pose);
            } else if let Some((mut effect, mut transform, mut visibility)) = flashes.pop() {
                *transform = pose;
                effect.until = tick + 5.;
                *visibility = Visibility::Visible;
            }
        }
    }
}

pub(crate) fn update_batches(
    mut commands: Commands,
    batches: Option<ResMut<TracerBatches>>,
    mut assets: ResMut<Assets<Mesh>>,
) {
    let Some(mut batches) = batches else { return };
    for kind in 0..batches.meshes.len() {
        if !std::mem::take(&mut batches.dirty[kind]) {
            continue;
        }
        let Some((entity, handle)) = &batches.meshes[kind] else {
            continue;
        };
        let active = &batches.active[kind];
        if active.is_empty() {
            commands.entity(*entity).insert(Visibility::Hidden);
        } else {
            let (mesh, bounds) = ribbon_mesh(active.iter().map(|(_, pose)| *pose));
            if let Some(target) = assets.get_mut(handle) {
                *target = mesh;
                commands
                    .entity(*entity)
                    .insert((Visibility::Inherited, bounds));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_bounds_cover_both_transformed_ribbons() {
        use bevy::mesh::VertexAttributeValues;

        let poses = [
            Transform::from_xyz(3., 1., 2.).with_scale(Vec3::new(1., 1., 4.)),
            Transform::from_xyz(-4., 1., -2.).with_rotation(Quat::from_rotation_y(1.)),
        ];
        let (mesh, bounds) = ribbon_mesh(poses);
        let Some(VertexAttributeValues::Float32x3(vertices)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("shot ribbons need position data")
        };
        assert_eq!(vertices.len(), 24);
        for &vertex in vertices {
            let offset = (Vec3::from_array(vertex) - Vec3::from(bounds.center)).abs();
            assert!(
                offset
                    .cmple(Vec3::from(bounds.half_extents) + Vec3::splat(1e-5))
                    .all()
            );
        }
    }
}
