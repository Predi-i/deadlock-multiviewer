use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology, prelude::*};

use crate::{
    content::essence_bomb as recipe, director::Director,
    match_state::world_effects::WorldEffectKind as Kind, spatial::SCALE,
};

const POOL_PER_PHASE: usize = 12;

#[derive(Component)]
struct BombVisual(Kind);

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    if director.assets.join(recipe::MODEL).is_file() {
        let scene = assets.load(GltfAssetLabel::Scene(0).from_asset(recipe::MODEL));
        for _ in 0..POOL_PER_PHASE {
            commands.spawn((
                BombVisual(Kind::EssenceBomb),
                SceneRoot(Handle::clone(&scene)),
                Transform::default(),
                Visibility::Hidden,
            ));
        }
    }

    for (kind, path, color) in [
        (
            Kind::Warning,
            recipe::WARNING_TEXTURE,
            Color::srgb_u8(43, 151, 107),
        ),
        (
            Kind::Explosion,
            recipe::EXPLOSION_TEXTURE,
            Color::srgb_u8(67, 242, 209),
        ),
        (
            Kind::Residue,
            recipe::RESIDUE_TEXTURE,
            Color::srgba_u8(42, 230, 183, 166),
        ),
    ] {
        if !director.assets.join(path).is_file() {
            continue;
        }
        let mesh = match kind {
            Kind::Warning => meshes.add(warning_ring()),
            Kind::Explosion => meshes.add(burst_planes()),
            _ => meshes.add(Plane3d::default().mesh().size(2., 2.)),
        };
        let material = materials.add(StandardMaterial {
            base_color: color,
            base_color_texture: Some(assets.load(path)),
            alpha_mode: if kind == Kind::Residue {
                AlphaMode::Blend
            } else {
                AlphaMode::Add
            },
            cull_mode: None,
            unlit: true,
            ..default()
        });
        for _ in 0..POOL_PER_PHASE {
            commands.spawn((
                BombVisual(kind),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
            ));
        }
    }
}

pub(super) fn register(app: &mut App) {
    app.add_systems(Update, update.after(crate::director::read_feed));
}

fn update(
    director: Res<Director>,
    mut visuals: Query<(&BombVisual, &mut Transform, &mut Visibility)>,
) {
    let active = director.timeline.world_effects();
    let mut effects = [None; POOL_PER_PHASE * 4];
    let mut counts = [0; 4];
    for (effect, position) in active {
        let kind = effect.kind as usize;
        if counts[kind] < POOL_PER_PHASE {
            effects[kind * POOL_PER_PHASE + counts[kind]] = Some((effect, position));
            counts[kind] += 1;
        }
    }
    counts.fill(0);
    for (visual, mut transform, mut visibility) in &mut visuals {
        let kind = visual.0 as usize;
        let sample = effects[kind * POOL_PER_PHASE + counts[kind]];
        counts[kind] += 1;
        let Some((effect, position)) = sample else {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        let radius = effect.radius * SCALE;
        let age = (director.timeline.clock - f64::from(effect.start_tick)).max(0.) as f32;
        let pose = match effect.kind {
            Kind::EssenceBomb => Transform::from_translation(position).with_scale(Vec3::splat(
                SCALE * crate::animation::SOURCE_INCHES_PER_METER,
            )),
            Kind::Explosion => {
                let progress = (age / recipe::FLASH_TICKS as f32).clamp(0., 1.);
                Transform::from_translation(position + Vec3::Y * (0.25 + 0.65 * progress))
                    .with_scale(Vec3::splat(radius * (0.28 + progress * 0.62)))
            }
            _ => Transform::from_translation(position + Vec3::Y * 0.045)
                .with_scale(Vec3::splat(radius)),
        };
        transform.set_if_neq(pose);
        visibility.set_if_neq(Visibility::Inherited);
    }
}

fn custom_mesh(positions: Vec<[f32; 3]>, uvs: Vec<[f32; 2]>) -> Mesh {
    let normals = vec![Vec3::Y.to_array(); positions.len()];
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

fn warning_ring() -> Mesh {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for segment in 0..64 {
        for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] {
            let theta = (segment + u) as f32 * std::f32::consts::TAU / 64.;
            let radius = 0.982 + v as f32 * 0.036;
            positions.push([theta.cos() * radius, 0., theta.sin() * radius]);
            uvs.push([v as f32, u as f32 * 0.5 + 0.25]);
        }
    }
    custom_mesh(positions, uvs)
}

fn burst_planes() -> Mesh {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for (right, up) in [(Vec3::X, Vec3::Y), (Vec3::Z, Vec3::Y), (Vec3::X, Vec3::Z)] {
        for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 0.), (1., 1.), (0., 1.)] {
            positions.push((right * (2. * u - 1.) + up * (2. * v - 1.)).to_array());
            uvs.push([u, v]);
        }
    }
    custom_mesh(positions, uvs)
}
