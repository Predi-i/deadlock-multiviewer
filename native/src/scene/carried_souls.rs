use super::{
    actors::{self, Actor},
    pickup_visuals::{PickupVisual, find_attachment},
};
use crate::{SLOT_COUNT, content::pickups::PickupCatalog, director::Director};
use bevy::prelude::*;

#[derive(Clone, Copy)]
struct Spawned {
    entity: Entity,
    appearance: Entity,
    particle: u32,
}

pub(super) fn register(app: &mut App) {
    app.add_systems(Update, update_bags.after(actors::update_actors));
}

fn update_bags(
    mut commands: Commands,
    director: Res<Director>,
    catalog: Option<Res<PickupCatalog>>,
    actors: Query<&Actor>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut transforms: Query<&mut Transform>,
    mut spawned: Local<[Option<Spawned>; SLOT_COUNT]>,
) {
    let Some(scene) = catalog.and_then(|catalog| catalog.scene("soul_container")) else {
        return;
    };
    let timeline = &director.timeline;
    let next = timeline.next_frame();
    let blend = timeline.blend();
    for actor in &actors {
        let current = &mut spawned[actor.slot];
        let bag = timeline.shown[actor.slot]
            .as_ref()
            .filter(|player| player.alive())
            .and_then(|player| {
                player
                    .soul_bag
                    .zip(actor.appearance)
                    .map(|(bag, appearance)| (player, bag, appearance))
            });
        if let Some((player, bag, appearance)) = bag {
            let next_bag = next
                .and_then(|frame| {
                    frame
                        .players
                        .iter()
                        .find(|candidate| candidate.same_actor(player) && candidate.hidden == player.hidden)
                })
                .filter(|player| player.alive())
                .and_then(|player| player.soul_bag)
                .filter(|next| next.particle == bag.particle);
            let scale = Vec3::splat(next_bag.map_or(bag.scale, |next| {
                bag.scale + (next.scale - bag.scale) * blend
            }));
            if let Some(old) = current
                && old.particle == bag.particle
                && old.appearance == appearance
                && let Ok(mut transform) = transforms.get_mut(old.entity)
            {
                let mut next_tf = *transform;
                next_tf.scale = scale;
                transform.set_if_neq(next_tf);
                continue;
            }
            despawn(&mut commands, current);
            let Some(socket) = find_attachment(appearance, "attachment_carry", &children, &names)
            else {
                continue;
            };
            // Cancel the standalone model's glTF axis conversion after the effect's local roll.
            let rotation =
                Quat::from_rotation_x(std::f32::consts::PI) * Quat::from_xyzw(0.5, 0.5, 0.5, 0.5);
            let entity = commands
                .spawn((
                    PickupVisual,
                    SceneRoot(scene.clone()),
                    Transform::from_rotation(rotation).with_scale(scale),
                    ChildOf(socket),
                ))
                .id();
            *current = Some(Spawned {
                entity,
                appearance,
                particle: bag.particle,
            });
        } else {
            despawn(&mut commands, current);
        }
    }
}

fn despawn(commands: &mut Commands, spawned: &mut Option<Spawned>) {
    if let Some(old) = spawned.take()
        && let Ok(mut entity) = commands.get_entity(old.entity)
    {
        entity.despawn();
    }
}
