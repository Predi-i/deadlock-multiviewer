use bevy::{camera::visibility::VisibilitySystems, prelude::*, transform::TransformSystems};

use super::actors::Actor;
use super::particle_geometry::{load_texture, material, quad_mesh, rope_pose};
use crate::{
    SLOT_COUNT,
    animation::Motion,
    content::life_drain,
    content::particle_programs::Knot,
    director::Director,
    match_state::links::{LinkEndpoint, LinkKind},
    spatial::SCALE,
};

#[derive(Component)]
struct Ribbon {
    layer: usize,
    slot: usize,
}

#[derive(Resource)]
struct DrainMaterials(Vec<DrainLayer>);

struct DrainLayer {
    glow: [Handle<StandardMaterial>; 2],
    width: f32,
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    director: &Director,
) {
    let captured =
        crate::source2_resource::resource_id("particles/abilities/ghost/ghost_life_drain.vpcf");
    let imported = director
        .particle_catalog
        .0
        .get(&captured)
        .filter(|program| program.trigger == crate::content::particle_programs::Trigger::Link)
        .map(|program| program.layers.as_slice());
    let legacy_gradient = [life_drain::TARGET_COLOR, life_drain::SOURCE_COLOR];
    let mut art = Vec::new();
    let mut spawn_layer =
        |path: &str, gradient: &[(f32, [u8; 3])], width, uv, additive, path_alpha: &[Knot]| {
            if !director.assets.join(path).is_file() {
                return;
            }
            let mesh = meshes.add(quad_mesh(
                life_drain::POINTS - 1,
                false,
                gradient,
                uv,
                path_alpha,
                None,
            ));
            let texture = load_texture(assets, path.to_owned(), uv);
            let glow = life_drain::INTENSITY.map(|intensity| {
                let gain = if additive { intensity } else { 1. };
                materials.add(material(
                    texture.clone(),
                    Color::linear_rgb(gain, gain, gain),
                    additive,
                ))
            });
            for slot in 0..SLOT_COUNT {
                commands.spawn((
                    Ribbon {
                        layer: art.len(),
                        slot,
                    },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(glow[0].clone()),
                    Transform::default(),
                    Visibility::Hidden,
                ));
            }
            art.push(DrainLayer { glow, width });
        };
    if let Some(layers) = imported {
        for layer in layers {
            spawn_layer(
                &layer.textures[0][0],
                &layer.gradient,
                layer.radius,
                layer.uv,
                layer.additive,
                &layer.path_alpha,
            );
        }
    } else {
        spawn_layer(
            life_drain::TEXTURE,
            &legacy_gradient,
            life_drain::WIDTH_INCHES,
            [1., 0.],
            true,
            &[],
        );
    }
    commands.insert_resource(DrainMaterials(art));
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
            &Ribbon,
            &mut GlobalTransform,
            &mut Visibility,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        With<Ribbon>,
    >,
) {
    let Some(art) = art else { return };
    let mut links = [None; SLOT_COUNT];
    let endpoints = director.timeline.effect_links().map(|(link, [from, to])| {
        let LinkKind::LifeDrain = link.kind;
        let start = anchor(link.source, from, true, &actors, &motions, &joints);
        let end = anchor(link.target, to, false, &actors, &motions, &joints);
        (start, end, usize::from(link.bright))
    });
    for (stored, link) in links.iter_mut().zip(endpoints) {
        *stored = Some(link);
    }
    for (ribbon, mut transform, mut visibility, mut material) in &mut ribbons {
        let layer = &art.0[ribbon.layer];
        if let Some((start, end, level)) = links[ribbon.slot]
            && let Some(pose) = rope_pose(start, end, layer.width * SCALE)
        {
            // These pooled ribbons are roots, updated after the current rig pose propagates.
            *transform = GlobalTransform::from(pose);
            visibility.set_if_neq(Visibility::Visible);
            if material.0 != layer.glow[level] {
                material.0 = layer.glow[level].clone();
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
