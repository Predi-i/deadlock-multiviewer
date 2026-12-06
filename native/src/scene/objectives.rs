use super::TeamGlow;
use crate::{
    animation::SOURCE_INCHES_PER_METER,
    director::Director,
    match_state::ObjectiveKind,
    spatial::{SCALE, aim, world},
};
use bevy::{
    gltf::GltfAssetLabel,
    prelude::*,
    scene::{SceneInstance, SceneSpawner},
};
use std::collections::{HashMap, HashSet};

#[derive(Component)]
pub(crate) struct ObjectiveMarker;

#[derive(Component)]
pub(crate) struct MidBossModel;

pub(crate) struct Visual {
    marker: Entity,
    model: Option<Entity>,
}

const MID_BOSS: &str = "combat/midboss/midboss.glb";

#[derive(Resource)]
pub(crate) struct ObjectiveArt {
    pillar: Handle<Mesh>,
    spark_sphere: Handle<Mesh>,
    obj_boss: Handle<StandardMaterial>,
    obj_urn: Handle<StandardMaterial>,
    mid_boss: Option<Handle<Scene>>,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    commands.insert_resource(ObjectiveArt {
        pillar: meshes.add(Cylinder::new(0.30, 3.6)),
        spark_sphere: meshes.add(Sphere::new(0.24)),
        obj_boss: materials.add(StandardMaterial {
            base_color: Color::srgb(0.85, 0.45, 1.0),
            emissive: LinearRgba::new(2.2, 0.6, 3.2, 1.),
            unlit: true,
            ..default()
        }),
        obj_urn: materials.add(StandardMaterial {
            base_color: Color::srgb(0.35, 1.0, 0.65),
            emissive: LinearRgba::new(0.4, 2.8, 1.2, 1.),
            unlit: true,
            ..default()
        }),
        mid_boss: director
            .assets
            .join(MID_BOSS)
            .is_file()
            .then(|| assets.load(GltfAssetLabel::Scene(0).from_asset(MID_BOSS))),
    });
}

pub(crate) fn update_objectives(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    spawner: Res<SceneSpawner>,
    art: Res<ObjectiveArt>,
    glow: Res<TeamGlow>,
    mut entities: Local<HashMap<(i32, u32), Visual>>,
    mut seen: Local<HashSet<(i32, u32)>>,
    mut markers: Query<
        (
            &mut Mesh3d,
            &mut MeshMaterial3d<StandardMaterial>,
            &mut Transform,
            &mut Visibility,
        ),
        (With<ObjectiveMarker>, Without<MidBossModel>),
    >,
    mut models: Query<(&mut Transform, Option<&SceneInstance>), With<MidBossModel>>,
) {
    seen.clear();
    for obj in &director.timeline.objectives {
        let key = (obj.entity_index, obj.serial);
        if !seen.insert(key) {
            continue;
        }
        let pos = world(obj.position);
        let (mesh, material, scale) = match obj.kind {
            ObjectiveKind::Guardian => (
                &art.pillar,
                if obj.team == 2 {
                    &glow.amber
                } else {
                    &glow.blue
                },
                Vec3::new(0.85, 0.55, 0.85),
            ),
            ObjectiveKind::Walker => (
                &art.pillar,
                if obj.team == 2 {
                    &glow.amber
                } else {
                    &glow.blue
                },
                Vec3::new(1.35, 0.85, 1.35),
            ),
            ObjectiveKind::Patron => (
                &art.pillar,
                if obj.team == 2 {
                    &glow.amber
                } else {
                    &glow.blue
                },
                Vec3::new(1.8, 1.15, 1.8),
            ),
            ObjectiveKind::MidBoss => (&art.pillar, &art.obj_boss, Vec3::new(1.5, 1.1, 1.5)),
            ObjectiveKind::Urn => (&art.spark_sphere, &art.obj_urn, Vec3::splat(1.3)),
        };
        let hp_scale = if obj.kind == ObjectiveKind::Urn {
            1.0
        } else {
            (obj.hp as f32 / obj.max_hp.max(1) as f32).clamp(0.15, 1.0)
        };
        let transform = Transform::from_translation(pos + Vec3::Y * (1.2 * scale.y * hp_scale))
            .with_scale(Vec3::new(scale.x, scale.y * hp_scale, scale.z));
        let visual = entities.entry(key).or_insert_with(|| Visual {
            marker: commands
                .spawn((
                    ObjectiveMarker,
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                    transform,
                ))
                .id(),
            model: None,
        });
        let mut model_ready = false;
        if obj.kind == ObjectiveKind::MidBoss
            && let Some(scene) = &art.mid_boss
            && assets.is_loaded_with_dependencies(scene.id())
        {
            let heading = aim(0., obj.heading.unwrap_or_default());
            let pose = Transform::from_translation(pos)
                .with_rotation(Quat::from_rotation_y(heading.x.atan2(heading.z)))
                .with_scale(Vec3::splat(SCALE * SOURCE_INCHES_PER_METER));
            let model = *visual.model.get_or_insert_with(|| {
                commands
                    .spawn((MidBossModel, SceneRoot(scene.clone()), pose))
                    .id()
            });
            if let Ok((mut current_pose, instance)) = models.get_mut(model) {
                current_pose.set_if_neq(pose);
                model_ready =
                    instance.is_some_and(|instance| spawner.instance_is_ready(**instance));
            }
        }
        if let Ok((mut current_mesh, mut current_material, mut current_pose, mut visibility)) =
            markers.get_mut(visual.marker)
        {
            if current_mesh.0 != *mesh {
                current_mesh.0 = mesh.clone();
            }
            if current_material.0 != *material {
                current_material.0 = material.clone();
            }
            current_pose.set_if_neq(transform);
            visibility.set_if_neq(if model_ready {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
        }
    }
    entities.retain(|index, visual| {
        if seen.contains(index) {
            return true;
        }
        commands.entity(visual.marker).despawn();
        if let Some(model) = visual.model {
            commands.entity(model).despawn();
        }
        false
    });
}
