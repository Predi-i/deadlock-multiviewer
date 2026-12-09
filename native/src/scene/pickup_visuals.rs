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
    // Fold emissive boost into HDR base_color instead of setting StandardMaterial::emissive
    // without an emissive_texture. Luminance-keyed textures like glow07.png have alpha=255
    // everywhere with black corners, so an unmasked emissive turns every glow card into a
    // solid glowing square in grid_atlas.wgsl (ATLAS_UNLIT).
    let lin = srgb_color(rgb, alpha).to_linear();
    let boost = 1.0 + emissive_boost.max(0.0);
    materials.add(ParticleMaterial {
        base: StandardMaterial {
            base_color: Color::linear_rgba(
                lin.red * boost,
                lin.green * boost,
                lin.blue * boost,
                alpha,
            ),
            base_color_texture: texture,
            emissive: LinearRgba::BLACK,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_card_material_folds_boost_into_base_color_without_unmasked_emissive() {
        let mut mats = Assets::<ParticleMaterial>::default();
        let h = make_card_material(&mut mats, None, [90, 240, 130], 0.75, 1.8, 1.0, true);
        let mat = mats.get(&h).expect("card material created");
        assert_eq!(mat.base.emissive, LinearRgba::BLACK);
        let lin = mat.base.base_color.to_linear();
        assert!(lin.green > 1.0, "HDR boost should be folded into base_color");
        assert!((lin.alpha - 0.75).abs() < 1e-4);
    }
}
