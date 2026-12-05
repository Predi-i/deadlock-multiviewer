use bevy::prelude::*;

use super::{BombVisual, Kind, custom_mesh, recipe};
use crate::director::Director;

const QUAD: [(usize, usize); 6] = [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)];

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
    count: usize,
) {
    if !director.assets.join(recipe::WARNING_TEXTURE).is_file() {
        return;
    }
    let mesh = meshes.add(rope());
    let material = materials.add(StandardMaterial {
        base_color_texture: Some(assets.load(recipe::WARNING_TEXTURE)),
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        unlit: true,
        ..default()
    });
    let detail = director
        .assets
        .join(recipe::WARNING_DETAIL_TEXTURE)
        .is_file()
        .then(|| {
            let detail = meshes.add(swoops());
            let shader = materials.add(StandardMaterial {
                base_color: Color::srgba_u8(37, 236, 186, 212),
                base_color_texture: Some(assets.load(recipe::WARNING_DETAIL_TEXTURE)),
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                unlit: true,
                ..default()
            });
            (detail, shader)
        });
    for _ in 0..count {
        let mut ring = commands.spawn((
            BombVisual(Kind::Warning),
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::default(),
            Visibility::Hidden,
        ));
        if let Some((mesh, material)) = &detail {
            ring.with_child((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(0., 0.004, 0.),
            ));
        }
    }
}

fn direction(index: usize, segments: usize) -> Vec3 {
    let theta = index as f32 * std::f32::consts::TAU / segments as f32;
    Vec3::new(theta.cos(), 0., theta.sin())
}

fn rope() -> Mesh {
    // Keep the readable contour centered exactly on the recorded CP2 radius.
    // Both colors come from the rope's authored color gradient.
    let bright = Color::srgb_u8(37, 236, 186).to_linear();
    let dark = Color::srgb_u8(28, 85, 66).to_linear();
    let tracks = [
        (0.970, dark, 0.),
        (0.978, dark, 0.92),
        (0.988, dark, 0.98),
        (0.992, bright, 0.99),
        (1.008, bright, 0.99),
        (1.012, dark, 0.98),
        (1.022, dark, 0.92),
        (1.030, dark, 0.),
    ];
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    for segment in 0..64 {
        for pair in tracks.windows(2) {
            for (along, across) in QUAD {
                let (radius, rgb, alpha) = pair[across];
                positions.push((direction(segment + along, 64) * radius).to_array());
                uvs.push([0.5 + (radius - 1.) * 10., along as f32]);
                colors.push([rgb.red, rgb.green, rgb.blue, alpha]);
            }
        }
    }
    custom_mesh(positions, uvs).with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

fn swoops() -> Mesh {
    // The authored detail spawns sixteen ground-aligned sprites at 88% of CP2.
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for mark in 0..16 {
        let radial = direction(mark, 16);
        let tangent = Vec3::new(-radial.z, 0., radial.x);
        for (side, depth) in QUAD {
            let u = side as f32;
            let v = depth as f32;
            let point = radial * (0.88 + (v - 0.5) * 0.12) + tangent * ((u - 0.5) * 0.23);
            positions.push(point.to_array());
            uvs.push([u, v]);
        }
    }
    custom_mesh(positions, uvs)
}
