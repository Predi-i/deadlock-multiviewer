use bevy::{camera::primitives::Aabb, prelude::*};
use std::collections::BTreeMap;

use super::particle_geometry::{load_texture, material, quad_mesh, rope_pose, sample, tint};
use super::particle_material::{ParticleCard, ParticleMaterial};
use crate::{
    TICKS_PER_SECOND,
    content::particle_programs::{Layer, Shape, Trigger},
    director::{self, Director},
    match_state::particles::{ParticleCue, Placement},
    spatial::{SCALE, aim, world},
};

const AGE_STEPS: usize = 16;

#[derive(Component)]
pub(crate) struct ImportedParticle(pub(crate) u64);

#[derive(Resource, Default)]
struct Pools(BTreeMap<u64, Vec<Pool>>);

struct Pool {
    layer: Layer,
    mesh: Handle<Mesh>,
    entities: Vec<Entity>,
    materials: Vec<Vec<Handle<ParticleMaterial>>>,
    shown: usize,
    used: usize,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<ParticleMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    let mut pools = Pools::default();
    if director
        .particle_catalog
        .0
        .values()
        .all(|program| program.trigger == Trigger::Link)
    {
        return;
    }
    for (&id, program) in &director.particle_catalog.0 {
        if program.trigger == Trigger::Link {
            continue;
        }
        let layers = program
            .layers
            .iter()
            .map(|layer| {
                let rope = layer.rope_profile.as_ref();
                let material_params = if let Some(rope) = rope {
                    Vec4::new(4., rope.texture_world_size * SCALE, layer.uv[1], 0.)
                } else {
                    Vec4::new(
                        f32::from(layer.sprite_facing),
                        layer.max_screen_size,
                        layer.size_fade[0],
                        layer.size_fade[1],
                    )
                };
                let variants = layer
                    .textures
                    .iter()
                    .map(|frames| {
                        (0..AGE_STEPS)
                            .map(|step| {
                                let age = (step as f32 + 0.5) / AGE_STEPS as f32;
                                let frame = step * frames.len() / AGE_STEPS;
                                let sampler_uv =
                                    if rope.is_some_and(|rope| rope.texture_world_size > 0.) {
                                        [2., 0.]
                                    } else {
                                        layer.uv
                                    };
                                let texture =
                                    load_texture(assets, frames[frame].clone(), sampler_uv);
                                let fade = sample(&layer.alpha_curve, age, 1. - age).clamp(0., 1.);
                                let color = tint(&layer.gradient, age);
                                let gain = layer.gain;
                                let base = material(
                                    texture,
                                    Color::linear_rgba(
                                        color.red * gain,
                                        color.green * gain,
                                        color.blue * gain,
                                        fade,
                                    ),
                                    layer.additive,
                                );
                                materials.add(ParticleMaterial {
                                    base,
                                    extension: ParticleCard {
                                        params: material_params,
                                    },
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                let (segments, sprite) = match layer.shape {
                    Shape::Rope => (5, false),
                    Shape::Trail => (1, false),
                    Shape::Sprite => (1, true),
                };
                let mesh = meshes.add(quad_mesh(
                    rope.map_or(segments, |rope| rope.segments),
                    sprite,
                    &[],
                    layer.uv,
                    &layer.path_alpha,
                    rope,
                ));
                Pool {
                    layer: layer.clone(),
                    mesh,
                    entities: Vec::new(),
                    materials: variants,
                    shown: 0,
                    used: 0,
                }
            })
            .collect();
        pools.0.insert(id, layers);
    }
    commands.insert_resource(pools);
}

pub(super) fn register(app: &mut App) {
    app.add_systems(Update, update.after(director::read_feed));
}

fn update(
    mut commands: Commands,
    director: Res<Director>,
    pools: Option<ResMut<Pools>>,
    mut appearances: Query<
        (
            &mut Transform,
            &mut Visibility,
            &mut MeshMaterial3d<ParticleMaterial>,
        ),
        With<ImportedParticle>,
    >,
) {
    let Some(mut pools) = pools else { return };
    let clock = director.timeline.clock;
    for cue in &director.timeline.particles {
        let Some(layers) = pools.0.get_mut(&cue.resource) else {
            continue;
        };
        let targeted = match cue.placement {
            Placement::EmittedSprites { layer, .. } | Placement::TrackedRope { layer, .. } => {
                Some(layer)
            }
            _ => None,
        };
        let layers = match targeted {
            Some(layer) => layers
                .get_mut(layer)
                .map(std::slice::from_mut)
                .unwrap_or_default(),
            None => layers.as_mut_slice(),
        };
        for pool in layers {
            if targeted.is_none() && pool.layer.stream_only {
                continue;
            }
            let delay = if targeted.is_some() {
                0.
            } else {
                pool.layer.delay
            };
            let age = (((clock - f64::from(cue.start_tick)) / TICKS_PER_SECOND) as f32 - delay)
                / pool.layer.seconds;
            if !(0. ..1.).contains(&age) {
                continue;
            }
            let step = (age * AGE_STEPS as f32) as usize;
            let (count, sequence_offset) = match cue.placement {
                Placement::EmittedSprites { first, count, .. } => {
                    (count.min(if director.focus { 12 } else { 6 }), first)
                }
                Placement::World { .. } | Placement::WorldBurst { .. } => {
                    (pool.layer.count.min(if director.focus { 12 } else { 6 }), 0)
                }
                _ if director.focus && pool.layer.shape != Shape::Rope => {
                    (pool.layer.count.min(3), 0)
                }
                _ => (1, 0),
            };
            let capacity = if pool.layer.shape == Shape::Rope {
                8
            } else {
                32
            };
            for particle in 0..count {
                if pool.used == capacity {
                    break;
                }
                let Some(pose) = pose(cue, &pool.layer, age, particle, count) else {
                    continue;
                };
                let sequence = (cue
                    .index
                    .wrapping_add(sequence_offset)
                    .wrapping_add(particle) as usize)
                    % pool.materials.len();
                let material = MeshMaterial3d(pool.materials[sequence][step].clone());
                if let Some(&entity) = pool.entities.get(pool.used) {
                    let Ok((mut transform, mut visibility, mut current)) =
                        appearances.get_mut(entity)
                    else {
                        continue;
                    };
                    transform.set_if_neq(pose);
                    visibility.set_if_neq(Visibility::Visible);
                    current.set_if_neq(material);
                } else {
                    let mut entity = commands.spawn((
                        ImportedParticle(cue.resource),
                        Mesh3d(pool.mesh.clone()),
                        material,
                        pose,
                        Visibility::Visible,
                    ));
                    if pool.layer.shape == Shape::Sprite {
                        entity.insert(Aabb::from_min_max(Vec3::splat(-0.71), Vec3::splat(0.71)));
                    } else if pool.layer.rope_profile.is_some() {
                        let extent = Vec3::new(1., 1., 0.5);
                        entity.insert(Aabb::from_min_max(-extent, extent));
                    }
                    pool.entities.push(entity.id());
                }
                pool.used += 1;
            }
        }
    }
    for pool in pools.0.values_mut().flatten() {
        for &entity in pool.entities.iter().take(pool.shown).skip(pool.used) {
            if let Ok((_, mut visibility, _)) = appearances.get_mut(entity) {
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
        pool.shown = pool.used;
        pool.used = 0;
    }
}

fn pose(
    cue: &ParticleCue,
    layer: &Layer,
    age: f32,
    particle: u32,
    count: u32,
) -> Option<Transform> {
    let radius = layer.radius
        * SCALE
        * sample(&layer.scale_curve, age, 1.).max(0.)
        * sample(&layer.renderer_scale, age, 1.).max(0.);
    match (cue.placement, layer.shape) {
        (
            Placement::Rope([start, end])
            | Placement::TrackedRope {
                endpoints: [start, end],
                ..
            },
            Shape::Rope,
        ) => rope_pose(world(start), world(end), radius * 2.),
        (Placement::EmittedSprites { origin, first, .. }, Shape::Sprite) => {
            let ordinal = first.wrapping_add(particle);
            let seed = ordinal
                .wrapping_mul(0x9e37_79b9)
                .wrapping_add(cue.index.rotate_left(13));
            let vertical = f32::from((seed >> 16) as u16) / 32767.5 - 1.;
            let horizontal = (1. - vertical * vertical).sqrt();
            let theta = f32::from(seed as u16) * std::f32::consts::TAU / 65536.;
            let (sin, cos) = theta.sin_cos();
            let direction = Vec3::new(cos * horizontal, vertical, sin * horizontal);
            let offset = direction * (layer.scatter * 0.75 + layer.speed * age * layer.seconds);
            Some(
                Transform::from_translation(world(origin) + offset * SCALE)
                    .with_scale(Vec3::splat(radius * 2.)),
            )
        }
        (Placement::World { origin }, Shape::Sprite) => {
            let theta = cue.index as f32 * 0.429 + particle as f32 * 2.399963;
            let vertical = 1. - 2. * (particle as f32 + 0.5) / count as f32;
            let horizontal = (1. - vertical * vertical).sqrt();
            let (sin, cos) = theta.sin_cos();
            let direction = Vec3::new(cos * horizontal, vertical, sin * horizontal);
            let offset = direction * (layer.scatter * 0.75 + layer.speed * age * layer.seconds);
            Some(
                Transform::from_translation(world(origin) + offset * SCALE)
                    .with_scale(Vec3::splat(radius * 2.)),
            )
        }
        (
            Placement::WorldBurst {
                origin,
                radius: effect_radius,
            },
            Shape::Sprite,
        ) => {
            let theta = cue.index as f32 * 0.429 + particle as f32 * 2.399963;
            let vertical = (particle as f32 + 0.5) / count as f32;
            let horizontal = (1. - vertical * vertical).sqrt();
            let (sin, cos) = theta.sin_cos();
            let direction = Vec3::new(cos * horizontal, vertical, sin * horizontal);
            let spread = if layer.radius_from_point {
                effect_radius
            } else {
                layer.scatter
            };
            let spawn_distance = if count == 1 {
                0.
            } else {
                spread * vertical.cbrt()
            };
            let traveled = (layer.speed * age * layer.seconds).min(effect_radius);
            let size = if layer.radius_from_point {
                radius.max(effect_radius * SCALE * 0.12)
            } else {
                radius
            };
            Some(
                Transform::from_translation(
                    world(origin) + direction * (spawn_distance + traveled) * SCALE,
                )
                .with_rotation(Quat::from_rotation_y(theta))
                .with_scale(Vec3::splat(size * 2.)),
            )
        }
        (Placement::Shot { origin, angles }, shape) => {
            let spread = (particle as f32 - (count - 1) as f32 / 2.) * 2.5;
            let forward = aim(angles[0] + spread, angles[1] + spread * 0.6);
            let at = world(origin);
            if shape == Shape::Trail {
                let length = layer.length * SCALE * (age / 0.15).clamp(0.2, 1.);
                rope_pose(at, at + forward * length, radius * 2.)
            } else {
                Some(
                    Transform::from_translation(at + forward * radius * 0.45)
                        .with_scale(Vec3::splat(radius * 2.)),
                )
            }
        }
        _ => None,
    }
}
