pub(crate) mod health;

use super::{AMBER, BLUE, TeamGlow, hero_bounds::HeroPoseBounds};
use crate::{
    SLOT_COUNT,
    director::Director,
    grid_material::{GridActorMaterial, fog_range_for},
    match_state::{
        PlayerFlags,
        pose::{Pose, pose},
    },
    spatial::{SCALE, aim, world},
};
use bevy::{
    camera::{
        primitives::Aabb,
        visibility::{RenderLayers, VisibilityRange},
    },
    gltf::GltfMaterialExtras,
    mesh::skinning::SkinnedMesh,
    prelude::*,
    scene::SceneInstanceReady,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
struct HeroMaterialExtras {
    vmat: HeroMaterialSource,
}

#[derive(Deserialize)]
struct HeroMaterialSource {
    #[serde(rename = "FloatParams")]
    floats: HashMap<String, f32>,
}

#[derive(Resource, Default)]
struct HeroMaterials {
    adjusted: HashSet<AssetId<StandardMaterial>>,
    grid: HashMap<AssetId<StandardMaterial>, Handle<GridActorMaterial>>,
}

/// Marks a hero's grid LOD appearance when a separate Focus model exists, allowing
/// `Ag2RigBinding` to prune ~240 dead ECS bone entities and strip `SkinnedMesh` so
/// `TransformPropagate` and `bevy_pbr::skin::extract_skins` skip them completely.
#[derive(Component)]
pub(crate) struct GridOnlyRig;

#[derive(Component)]
pub(crate) struct Actor {
    pub(crate) slot: usize,
    hero: u32,
    pub(crate) appearance: Option<Entity>,
    grid_appearance: Option<Entity>,
    focus_appearance: Option<Entity>,
    focus_model: Option<String>,
    hp_fill: Option<Entity>,
    hp_root: Option<Entity>,
    pub(crate) velocity: Vec3,
    pub(crate) aim_pitch: f32,
    pub(crate) aim_yaw: f32,
    pub(crate) body_yaw: f32,
    pub(crate) flags: PlayerFlags,
    pub(crate) death_age: Option<f32>,
}

impl Actor {
    pub(crate) fn preferred_appearance(&self, focused: bool) -> Option<Entity> {
        if focused {
            self.focus_appearance.or(self.grid_appearance)
        } else {
            self.grid_appearance
        }
    }
}

#[derive(Resource)]
pub(crate) struct ActorArt {
    silhouette: Handle<Mesh>,
    amber: Handle<StandardMaterial>,
    blue: Handle<StandardMaterial>,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    glow: &TeamGlow,
) {
    commands.init_resource::<HeroMaterials>();
    let art = ActorArt {
        silhouette: meshes.add(Capsule3d::new(0.15, 0.48)),
        amber: materials.add(StandardMaterial {
            base_color: AMBER,
            perceptual_roughness: 0.7,
            ..default()
        }),
        blue: materials.add(StandardMaterial {
            base_color: BLUE,
            perceptual_roughness: 0.7,
            ..default()
        }),
    };
    let bar_mesh = meshes.add(Cuboid::new(
        2. * health::HALF_WIDTH,
        2. * health::HALF_DEPTH,
        2. * health::HALF_DEPTH,
    ));
    let hp_bg = materials.add(StandardMaterial {
        base_color: Color::srgb_u8(20, 24, 30),
        unlit: true,
        ..default()
    });
    for slot in 0..SLOT_COUNT {
        let hp_bg_ent = commands
            .spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(hp_bg.clone()),
                health::Bar::Background,
                health::Bar::Background.local(health::BACKGROUND, Quat::IDENTITY),
                RenderLayers::layer(slot + 1 + SLOT_COUNT),
            ))
            .id();
        let hp_fill_ent = commands
            .spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(glow.amber.clone()),
                health::Bar::Fill,
                health::Bar::Fill.local(health::FILL, Quat::IDENTITY),
                RenderLayers::layer(slot + 1 + SLOT_COUNT),
            ))
            .id();
        commands
            .spawn((
                Actor {
                    slot,
                    hero: u32::MAX,
                    appearance: None,
                    grid_appearance: None,
                    focus_appearance: None,
                    focus_model: None,
                    hp_fill: Some(hp_fill_ent),
                    hp_root: Some(hp_bg_ent),
                    velocity: Vec3::ZERO,
                    aim_pitch: 0.,
                    aim_yaw: 0.,
                    body_yaw: 0.,
                    flags: PlayerFlags::default(),
                    death_age: None,
                },
                Transform::default(),
                Visibility::Hidden,
            ))
            .add_children(&[hp_bg_ent, hp_fill_ent]);
    }
    commands.insert_resource(art);
}

pub(crate) fn update_actors(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    art: Res<ActorArt>,
    overrides: Res<super::world_props::HeroOverrides>,
    glow: Res<TeamGlow>,
    tracks: Res<crate::ziplines::Tracks>,
    mut actors: Query<(Entity, &mut Actor, &mut Transform, &mut Visibility)>,
    mut child_transforms: Query<&mut Transform, Without<Actor>>,
    mut child_visibility: Query<&mut Visibility, Without<Actor>>,
    motions: Query<&crate::animation::Motion>,
) {
    let _timing_scope = crate::perf::Phase::Actors.enter();
    for (entity, mut actor, mut transform, mut visibility) in &mut actors {
        let player = director.timeline.shown[actor.slot].as_ref();
        // Replacement roots start hidden. Commit both sides of the handoff here, after
        // world prop spawns have flushed, even if the feed was cleared in between.
        let matching_override = overrides.0[actor.slot].is_some_and(|candidate| {
            let Ok(mut root) = child_visibility.get_mut(candidate.root) else {
                return false;
            };
            let show = candidate.ready_model.is_some_and(|id| {
                player.is_some_and(|p| p.alive() && !p.hidden && p.model_override == Some(id))
            });
            root.set_if_neq(if show {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
            show
        });
        let Some(p) = player else {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        let alive = p.alive();
        let hide_mesh = alive && (p.hidden || matching_override);
        let corpse = director.timeline.corpse(actor.slot);
        actor.death_age = corpse.map(|(_, age)| age);
        visibility.set_if_neq(if alive || corpse.is_some() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
        for bar in [actor.hp_fill, actor.hp_root].into_iter().flatten() {
            if let Ok(mut visibility) = child_visibility.get_mut(bar) {
                visibility.set_if_neq(if alive && !p.hidden {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
        let focused = director.focus && director.selected == actor.slot;
        if actor.hero != p.hero {
            for old in [actor.grid_appearance.take(), actor.focus_appearance.take()]
                .into_iter()
                .flatten()
            {
                commands.entity(old).despawn();
            }
            let detailed = format!("heroes/{}.glb", p.hero);
            let lod = format!("heroes-lod/{}.glb", p.hero);
            let has_detail = director.assets.join(&detailed).is_file();
            let has_lod = director.assets.join(&lod).is_file();
            let layer = RenderLayers::layer(actor.slot + 1);
            // A new child cannot be updated through child_visibility until Commands flush.
            let initial_visibility = if hide_mesh || (focused && has_lod && has_detail) {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
            let appearance = if has_lod || has_detail {
                let entity = spawn_model(
                    &mut commands,
                    &assets,
                    if has_lod { lod } else { detailed.clone() },
                    p.hero,
                    layer,
                    initial_visibility,
                    has_lod.then(|| fog_range_for(director.preview_distance)),
                    director.preview_distance + 1.5,
                );
                if !director.focus && has_lod && has_detail {
                    commands.entity(entity).insert(GridOnlyRig);
                }
                entity
            } else {
                commands
                    .spawn((
                        Mesh3d(art.silhouette.clone()),
                        MeshMaterial3d(if p.team == 2 {
                            art.amber.clone()
                        } else {
                            art.blue.clone()
                        }),
                        Transform::from_xyz(0., 0.40, 0.),
                        initial_visibility,
                        layer,
                    ))
                    .id()
            };
            commands.entity(entity).add_child(appearance);
            actor.grid_appearance = Some(appearance);
            actor.appearance = Some(appearance);
            actor.focus_model = (has_lod && has_detail).then_some(detailed);
            actor.hero = p.hero;
            if let Some(hp_fill) = actor.hp_fill {
                commands
                    .entity(hp_fill)
                    .insert(MeshMaterial3d(if p.team == 2 {
                        glow.amber.clone()
                    } else {
                        glow.blue.clone()
                    }));
            }
        }
        if focused && let Some(model) = actor.focus_model.take() {
            let appearance = spawn_model(
                &mut commands,
                &assets,
                model,
                p.hero,
                RenderLayers::layer(actor.slot + 1),
                Visibility::Hidden,
                None,
                director.preview_distance + 1.5,
            );
            commands.entity(entity).add_child(appearance);
            actor.focus_appearance = Some(appearance);
        }
        let next = actor
            .preferred_appearance(focused)
            .filter(|&entity| {
                Some(entity) == actor.grid_appearance
                    || motions
                        .get(entity)
                        .is_ok_and(|motion| motion.ready(&assets))
            })
            .or_else(|| {
                // Never fall back to a pruned GridOnlyRig when Focus camera is loading its
                // dedicated high-detail GLB (GridOnlyRig has SkinnedMesh stripped for GridAtlas).
                if focused && actor.focus_appearance.is_some() {
                    None
                } else {
                    actor.grid_appearance
                }
            });
        if actor.appearance != next {
            if let Some(old) = actor.appearance
                && let Ok(mut visibility) = child_visibility.get_mut(old)
            {
                visibility.set_if_neq(Visibility::Hidden);
            }
            actor.appearance = next;
        }
        if let Some(current) = actor.appearance
            && let Ok(mut visibility) = child_visibility.get_mut(current)
        {
            visibility.set_if_neq(if hide_mesh {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
        }
        let actor_pose = if let Some((dead, _)) = corpse {
            Some(Pose {
                position: world(dead.position),
                pitch: 0.,
                yaw: dead.yaw,
                eye_angles: dead.eye_angles,
                body_yaw: dead.body_yaw,
                velocity: Vec3::ZERO,
                flags: dead.flags,
            })
        } else {
            pose(&director.timeline, actor.slot)
        };
        if let Some(mut pose) = actor_pose {
            pose.flags.ziplining &= pose.flags.alive && tracks.near_cable(pose.position);
            let [eye_pitch, eye_yaw] = pose.eye_angles;
            let body_yaw = pose.body_yaw;
            let body_fwd =
                if pose.flags.ziplining && pose.velocity.with_y(0.).length_squared() > 0.5 {
                    pose.velocity.with_y(0.).normalize()
                } else {
                    aim(0., body_yaw)
                };
            let mut actor_transform = *transform;
            actor_transform.translation = pose.position;
            actor_transform.rotation = Quat::from_rotation_y(body_fwd.x.atan2(body_fwd.z));
            actor_transform.scale = Vec3::splat(if alive {
                p.scale.clamp(0.1, 4.0)
            } else {
                1.0
            });
            transform.set_if_neq(actor_transform);
            actor.velocity = pose.velocity;
            actor.aim_pitch = eye_pitch;
            actor.aim_yaw = eye_yaw;
            actor.body_yaw = body_yaw;
            actor.flags = pose.flags;
        }
        let hp_frac = (p.hp as f32 / p.max_hp.max(1) as f32).clamp(0.02, 1.0);
        if let Some(hp_fill) = actor.hp_fill
            && let Ok(mut bar_tf) = child_transforms.get_mut(hp_fill)
        {
            let mut scale = bar_tf.scale;
            scale.x = hp_frac * scale.y;
            let bar = health::Bar::Fill.local(scale, bar_tf.rotation);
            bar_tf.set_if_neq(bar);
        }
    }
}

fn spawn_model(
    commands: &mut Commands,
    assets: &AssetServer,
    model: String,
    hero: u32,
    layer: RenderLayers,
    visibility: Visibility,
    grid_fog_range: Option<Vec4>,
    visibility_range_end: f32,
) -> Entity {
    let base_scale = Vec3::splat(SCALE * crate::animation::SOURCE_INCHES_PER_METER);
    commands
        .spawn((
            Transform::from_scale(base_scale),
            visibility,
            crate::animation::Motion::new(assets.load(model), hero, base_scale),
        ))
        .observe(
            move |event: On<SceneInstanceReady>,
                  mut commands: Commands,
                  children: Query<&Children>,
                  names: Query<&Name>,
                  parts: Query<
                (
                    &MeshMaterial3d<StandardMaterial>,
                    Option<&GltfMaterialExtras>,
                    Option<&Aabb>,
                    Has<SkinnedMesh>,
                ),
                With<Mesh3d>,
            >,
                  mut materials: ResMut<Assets<StandardMaterial>>,
                  mut grid_materials: ResMut<Assets<GridActorMaterial>>,
                  mut corrected: ResMut<HeroMaterials>| {
                let pose_root = children.iter_descendants(event.entity).find(|&node| {
                    names
                        .get(node)
                        .is_ok_and(|name| name.as_str() == "DirectorPoseRoot")
                });
                for entity in children.iter_descendants(event.entity) {
                    let Ok((material, extras, bounds, skinned)) = parts.get(entity) else {
                        continue;
                    };
                    let mut cmds = commands.entity(entity);
                    cmds.insert(layer.clone());
                    if skinned && let Some((pose_root, bind)) = pose_root.zip(bounds.copied()) {
                        cmds.insert(HeroPoseBounds { pose_root, bind });
                    }
                    let self_illum_scale = || {
                        extras
                            .and_then(|extras| {
                                serde_json::from_str::<HeroMaterialExtras>(&extras.value).ok()
                            })
                            .and_then(|source| source.vmat.floats.get("g_flSelfIllumScale1").copied())
                            .filter(|value| value.is_finite() && *value >= 0.)
                    };
                    if let Some(fog_range) = grid_fog_range {
                        let mut range = VisibilityRange::abrupt(0., visibility_range_end);
                        range.use_aabb = true;
                        cmds.insert(range);
                        if let Some(grid_handle) = corrected.grid.get(&material.0.id()) {
                            cmds.remove::<MeshMaterial3d<StandardMaterial>>()
                                .insert(MeshMaterial3d(grid_handle.clone()));
                            continue;
                        }
                        if let Some(std_mat) = materials.get(&material.0) {
                            let mut grid_mat = GridActorMaterial::from_standard(std_mat, fog_range);
                            if let Some(scale) = self_illum_scale() {
                                grid_mat.uniforms.emissive.x *= scale;
                                grid_mat.uniforms.emissive.y *= scale;
                                grid_mat.uniforms.emissive.z *= scale;
                            }
                            let handle = grid_materials.add(grid_mat);
                            corrected.grid.insert(material.0.id(), handle.clone());
                            cmds.remove::<MeshMaterial3d<StandardMaterial>>()
                                .insert(MeshMaterial3d(handle));
                        }
                        continue;
                    }
                    if !corrected.adjusted.insert(material.0.id()) {
                        continue;
                    }
                    if let Some(scale) = self_illum_scale()
                        && let Some(material) = materials.get_mut(&material.0)
                    {
                        material.emissive.red *= scale;
                        material.emissive.green *= scale;
                        material.emissive.blue *= scale;
                    }
                }
            },
        )
        .id()
}
