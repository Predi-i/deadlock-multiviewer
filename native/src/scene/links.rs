use bevy::{
    asset::RenderAssetUsages, camera::visibility::VisibilitySystems, mesh::PrimitiveTopology,
    prelude::*, transform::TransformSystems,
};

use super::actors::Actor;
use crate::{
    SLOT_COUNT,
    animation::Motion,
    content::life_drain,
    director::Director,
    match_state::links::{LinkEndpoint, LinkKind},
    spatial::SCALE,
};

#[derive(Component)]
struct Ribbon;

#[derive(Resource)]
struct DrainMaterials([Handle<StandardMaterial>; 2]);

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    if !director.assets.join(life_drain::TEXTURE).is_file() {
        return;
    }
    let mesh = meshes.add(ribbon_mesh());
    let texture = assets.load(life_drain::TEXTURE);
    let glow = life_drain::INTENSITY.map(|intensity| {
        materials.add(StandardMaterial {
            base_color: Color::linear_rgb(intensity, intensity, intensity),
            base_color_texture: Some(texture.clone()),
            alpha_mode: AlphaMode::Add,
            cull_mode: None,
            unlit: true,
            ..default()
        })
    });
    for _ in 0..SLOT_COUNT {
        commands.spawn((
            Ribbon,
            Mesh3d(mesh.clone()),
            MeshMaterial3d(glow[0].clone()),
            Transform::default(),
            Visibility::Hidden,
        ));
    }
    commands.insert_resource(DrainMaterials(glow));
}

pub(crate) fn register(app: &mut App) {
    app.add_systems(
        PostUpdate,
        update
            .after(TransformSystems::Propagate)
            .before(VisibilitySystems::VisibilityPropagate),
    );
}

fn update(
    director: Res<Director>,
    art: Option<Res<DrainMaterials>>,
    actors: Query<(&Actor, &GlobalTransform), Without<Ribbon>>,
    motions: Query<&Motion>,
    joints: Query<&GlobalTransform, Without<Ribbon>>,
    mut ribbons: Query<
        (
            &mut GlobalTransform,
            &mut Visibility,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        With<Ribbon>,
    >,
) {
    let Some(art) = art else { return };
    let mut links = director
        .timeline
        .effect_links()
        .filter_map(|(link, [from, to])| {
            let LinkKind::LifeDrain = link.kind;
            let start = anchor(link.source, from, true, &actors, &motions, &joints);
            let end = anchor(link.target, to, false, &actors, &motions, &joints);
            let travel = end - start;
            let distance = travel.length();
            (distance > 0.02).then(|| {
                let pose = Transform::from_translation(start + travel * 0.5)
                    .looking_to(travel, Vec3::Y)
                    .with_scale(Vec3::new(
                        life_drain::WIDTH_INCHES * SCALE,
                        life_drain::WIDTH_INCHES * SCALE,
                        distance,
                    ));
                (pose, &art.0[usize::from(link.bright)])
            })
        });
    for (mut transform, mut visibility, mut material) in &mut ribbons {
        if let Some((pose, glow)) = links.next() {
            // These pooled ribbons are roots, updated after the current rig pose propagates.
            *transform = GlobalTransform::from(pose);
            visibility.set_if_neq(Visibility::Visible);
            if material.0 != *glow {
                material.0 = glow.clone();
            }
        } else {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }
}

fn anchor(
    endpoint: LinkEndpoint,
    position: Vec3,
    source: bool,
    actors: &Query<(&Actor, &GlobalTransform), Without<Ribbon>>,
    motions: &Query<&Motion>,
    joints: &Query<&GlobalTransform, Without<Ribbon>>,
) -> Vec3 {
    if let Some(slot) = endpoint.slot
        && let Some((actor, origin)) = actors
            .iter()
            .find(|(actor, _)| actor.slot + 1 == usize::from(slot) && actor.flags.alive)
    {
        if source
            && let Some(appearance) = actor.appearance
            && let Ok(motion) = motions.get(appearance)
            // Geist's authored ability_apply attachment has zero offset on hand_R.
            && let Some(hand) = motion.right_hand()
            && let Ok(transform) = joints.get(hand)
        {
            return transform.translation();
        }
        if !endpoint.attachment_sample {
            return origin.translation() + Vec3::Y * 0.48;
        }
    }
    if endpoint.attachment_sample {
        position
    } else {
        position + Vec3::Y * 0.35
    }
}

fn ribbon_mesh() -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let (near_stop, near_color) = life_drain::TARGET_COLOR;
    let (far_stop, far_color) = life_drain::SOURCE_COLOR;
    let [r, g, b] = near_color;
    let near_color = Color::srgb_u8(r, g, b).to_linear();
    let [r, g, b] = far_color;
    let far_color = Color::srgb_u8(r, g, b).to_linear();
    let segments = life_drain::POINTS - 1;
    for (across, normal) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::X)] {
        for segment in 0..segments {
            for strip in 0..2 {
                for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] {
                    let u = (strip + u) as f32 * 0.5;
                    let v = (segment + v) as f32 / segments as f32;
                    positions.push((across * (u - 0.5) + Vec3::Z * (v - 0.5)).to_array());
                    normals.push(normal.to_array());
                    uvs.push([u, v]);
                    let mix = ((v - near_stop) / (far_stop - near_stop)).clamp(0., 1.);
                    let alpha = if u == 0.5 { 1. } else { 0. };
                    colors.push([
                        near_color.red.lerp(far_color.red, mix),
                        near_color.green.lerp(far_color.green, mix),
                        near_color.blue.lerp(far_color.blue, mix),
                        alpha,
                    ]);
                }
            }
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}
