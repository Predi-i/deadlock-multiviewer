use super::particle_material::{ParticleCard, ParticleMaterial};
use bevy::prelude::*;
use bevy::scene::SceneInstanceReady;

#[derive(Component)]
pub(crate) struct PickupVisual;

#[derive(Component, Clone)]
pub(crate) struct OverrideSceneMaterial(pub(crate) Handle<StandardMaterial>);

pub(super) fn find_attachment(
    root: Entity,
    name: &str,
    children: &Query<&Children>,
    names: &Query<&Name>,
) -> Option<Entity> {
    children
        .iter_descendants(root)
        .find(|&entity| names.get(entity).is_ok_and(|node| node.as_str() == name))
}

#[derive(Resource)]
pub(crate) struct PickupCommonArt {
    pub(crate) unit_quad: Handle<Mesh>,
    pub(crate) unit_sphere: Handle<Mesh>,
}

pub(super) fn register(app: &mut App) {
    app.add_observer(apply_scene_material_override);
}

pub(crate) fn init_common_art(meshes: &mut Assets<Mesh>) -> PickupCommonArt {
    PickupCommonArt {
        unit_quad: meshes.add(Rectangle::new(1.0, 1.0)),
        unit_sphere: meshes.add(Sphere::new(0.5)),
    }
}

fn apply_scene_material_override(
    event: On<SceneInstanceReady>,
    overrides: Query<&OverrideSceneMaterial>,
    children: Query<&Children>,
    has_mat: Query<(), With<MeshMaterial3d<StandardMaterial>>>,
    mut commands: Commands,
) {
    let Ok(override_mat) = overrides.get(event.entity) else {
        return;
    };
    for descendant in children.iter_descendants(event.entity) {
        if has_mat.contains(descendant) {
            commands
                .entity(descendant)
                .insert(MeshMaterial3d(override_mat.0.clone()));
        }
    }
}

pub(crate) fn srgb_color(rgb: [u8; 3], alpha: f32) -> Color {
    Color::srgba(
        f32::from(rgb[0]) / 255.0,
        f32::from(rgb[1]) / 255.0,
        f32::from(rgb[2]) / 255.0,
        alpha,
    )
}

pub(crate) fn linear_emissive(rgb: [u8; 3], boost: f32) -> LinearRgba {
    let c = Color::srgb(
        f32::from(rgb[0]) / 255.0,
        f32::from(rgb[1]) / 255.0,
        f32::from(rgb[2]) / 255.0,
    )
    .to_linear();
    LinearRgba::new(c.red * boost, c.green * boost, c.blue * boost, 1.0)
}

pub(crate) fn team_rgb(team: u8) -> [u8; 3] {
    match team {
        2 => [245, 175, 58], // Amber
        3 => [68, 160, 255], // Sapphire
        _ => [30, 238, 214], // Neutral/Soul teal
    }
}

pub(crate) fn make_card_material(
    materials: &mut Assets<ParticleMaterial>,
    texture: Option<Handle<Image>>,
    rgb: [u8; 3],
    alpha: f32,
    emissive_boost: f32,
    card_mode: f32,
    additive: bool,
) -> Handle<ParticleMaterial> {
    materials.add(ParticleMaterial {
        base: StandardMaterial {
            base_color: srgb_color(rgb, alpha),
            base_color_texture: texture,
            emissive: linear_emissive(rgb, emissive_boost),
            alpha_mode: if additive {
                AlphaMode::Add
            } else {
                AlphaMode::Blend
            },
            unlit: true,
            cull_mode: None,
            depth_bias: 2.0,
            ..default()
        },
        extension: ParticleCard {
            params: Vec4::new(card_mode, 0.0, 0.0, 0.0),
        },
    })
}

pub(crate) fn make_glow_model_material(
    materials: &mut Assets<StandardMaterial>,
    texture: Option<Handle<Image>>,
    rgb: [u8; 3],
    alpha: f32,
    emissive_boost: f32,
    additive: bool,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: srgb_color(rgb, alpha),
        base_color_texture: texture,
        emissive: linear_emissive(rgb, emissive_boost),
        alpha_mode: if additive {
            AlphaMode::Add
        } else if alpha < 0.999 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        unlit: true,
        cull_mode: None,
        ..default()
    })
}
