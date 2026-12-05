use super::{AMBER, BLUE, TeamGlow, hero_bounds::HeroPoseBounds};
use crate::{
    SLOT_COUNT,
    director::Director,
    match_state::{
        PlayerFlags,
        pose::{Pose, pose},
    },
    spatial::{SCALE, aim, world},
};
use bevy::{
    camera::{primitives::Aabb, visibility::RenderLayers},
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
struct HeroMaterials(HashSet<AssetId<StandardMaterial>>);

#[derive(Component)]
pub(crate) struct Actor {
    pub(crate) slot: usize,
    hero: u32,
    pub(super) appearance: Option<Entity>,
    low_detail: bool,
    hp_fill: Option<Entity>,
    hp_root: Option<Entity>,
    pub(crate) velocity: Vec3,
    pub(crate) aim_pitch: f32,
    pub(crate) aim_yaw: f32,
    pub(crate) body_yaw: f32,
    pub(crate) flags: PlayerFlags,
    pub(crate) death_age: Option<f32>,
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
    let bar_mesh = meshes.add(Cuboid::new(0.56, 0.055, 0.055));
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
                Transform::from_xyz(0., 0.92, 0.).with_scale(Vec3::new(1.06, 1.25, 1.06)),
                RenderLayers::layer(slot + 1 + SLOT_COUNT),
            ))
            .id();
        let hp_fill_ent = commands
            .spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(glow.amber.clone()),
                Transform::from_xyz(0., 0.92, 0.).with_scale(Vec3::new(1.0, 1.0, 1.12)),
                RenderLayers::layer(slot + 1 + SLOT_COUNT),
            ))
            .id();
        commands
            .spawn((
                Actor {
                    slot,
                    hero: u32::MAX,
                    appearance: None,
                    low_detail: false,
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
    glow: Res<TeamGlow>,
    tracks: Res<crate::ziplines::Tracks>,
    mut actors: Query<(Entity, &mut Actor, &mut Transform, &mut Visibility)>,
    mut child_transforms: Query<&mut Transform, Without<Actor>>,
    mut child_visibility: Query<&mut Visibility, Without<Actor>>,
) {
    for (entity, mut actor, mut transform, mut visibility) in &mut actors {
        let Some(p) = &director.timeline.shown[actor.slot] else {
            *visibility = Visibility::Hidden;
            continue;
        };
        let alive = p.alive();
        let corpse = director.timeline.corpse(actor.slot);
        actor.death_age = corpse.map(|(_, age)| age);
        *visibility = if alive || corpse.is_some() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        for bar in [actor.hp_fill, actor.hp_root].into_iter().flatten() {
            if let Ok(mut visibility) = child_visibility.get_mut(bar) {
                visibility.set_if_neq(if alive {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
        let low_detail = !director.focus || director.selected != actor.slot;
        if actor.hero != p.hero || actor.low_detail != low_detail {
            if let Some(old) = actor.appearance.take() {
                commands.entity(old).despawn();
            }
            let lod_model = format!("heroes-lod/{}.glb", p.hero);
            let model = if low_detail && director.assets.join(&lod_model).is_file() {
                lod_model
            } else {
                format!("heroes/{}.glb", p.hero)
            };
            let layer = RenderLayers::layer(actor.slot + 1);
            let base_scale = Vec3::splat(SCALE * crate::animation::SOURCE_INCHES_PER_METER);
            let appearance = if director.assets.join(&model).is_file() {
                commands
                    .spawn((
                        Transform::from_scale(base_scale),
                        crate::animation::Motion::new(assets.load(model), p.hero, base_scale),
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
                              mut corrected: ResMut<HeroMaterials>| {
                            let pose_root = children.iter_descendants(event.entity).find(|&node| {
                                names
                                    .get(node)
                                    .is_ok_and(|name| name.as_str() == "DirectorPoseRoot")
                            });
                            for entity in children.iter_descendants(event.entity) {
                                let Ok((material, extras, bounds, skinned)) = parts.get(entity)
                                else {
                                    continue;
                                };
                                commands.entity(entity).insert(layer.clone());
                                if skinned
                                    && let Some((pose_root, bind)) = pose_root.zip(bounds.copied())
                                {
                                    commands
                                        .entity(entity)
                                        .insert(HeroPoseBounds { pose_root, bind });
                                }
                                if !corrected.0.insert(material.0.id()) {
                                    continue;
                                }
                                if let Some(scale) = extras
                                    .and_then(|extras| {
                                        serde_json::from_str::<HeroMaterialExtras>(&extras.value)
                                            .ok()
                                    })
                                    .and_then(|source| {
                                        source.vmat.floats.get("g_flSelfIllumScale1").copied()
                                    })
                                    .filter(|value| value.is_finite() && *value >= 0.)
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
                        layer,
                    ))
                    .id()
            };
            if let Some(hp_fill) = actor.hp_fill {
                commands
                    .entity(hp_fill)
                    .insert(MeshMaterial3d(if p.team == 2 {
                        glow.amber.clone()
                    } else {
                        glow.blue.clone()
                    }));
            }
            commands.entity(entity).add_child(appearance);
            actor.appearance = Some(appearance);
            actor.hero = p.hero;
            actor.low_detail = low_detail;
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
            let body_offset = (pose.body_yaw - eye_yaw + 180.).rem_euclid(360.) - 180.;
            let body_yaw = eye_yaw + body_offset.clamp(-28., 28.);
            let body_fwd =
                if pose.flags.ziplining && pose.velocity.with_y(0.).length_squared() > 0.5 {
                    pose.velocity.with_y(0.).normalize()
                } else {
                    aim(0., body_yaw)
                };
            transform.translation = pose.position;
            transform.rotation = Quat::from_rotation_y(body_fwd.x.atan2(body_fwd.z));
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
            bar_tf.scale.x = hp_frac;
            bar_tf.translation.x = -0.28 * (1.0 - hp_frac);
        }
    }
}
