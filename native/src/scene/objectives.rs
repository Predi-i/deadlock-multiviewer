use super::TeamGlow;
use crate::{director::Director, match_state::ObjectiveKind, spatial::world};
use bevy::prelude::*;

#[derive(Component)]
pub(crate) struct ObjectiveMarker(usize);

#[derive(Resource)]
pub(crate) struct ObjectiveArt {
    pillar: Handle<Mesh>,
    spark_sphere: Handle<Mesh>,
    obj_boss: Handle<StandardMaterial>,
    obj_urn: Handle<StandardMaterial>,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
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
    });
    for i in 0..24 {
        commands.spawn((ObjectiveMarker(i), Transform::default(), Visibility::Hidden));
    }
}

pub(crate) fn update_objectives(
    mut commands: Commands,
    director: Res<Director>,
    art: Res<ObjectiveArt>,
    glow: Res<TeamGlow>,
    mut markers: Query<(Entity, &ObjectiveMarker, &mut Transform, &mut Visibility)>,
) {
    for (entity, marker, mut transform, mut visibility) in &mut markers {
        let Some(obj) = director.timeline.objectives.get(marker.0) else {
            *visibility = Visibility::Hidden;
            continue;
        };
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
        *transform = Transform::from_translation(pos + Vec3::Y * (1.2 * scale.y * hp_scale))
            .with_scale(Vec3::new(scale.x, scale.y * hp_scale, scale.z));
        *visibility = Visibility::Visible;
        commands
            .entity(entity)
            .insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone())));
    }
}
