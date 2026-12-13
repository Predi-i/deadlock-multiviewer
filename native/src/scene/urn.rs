use super::actors::Actor;
use super::particle_material::ParticleMaterial;
use super::pickup_visuals::{
    OverrideSceneMaterial, PickupCommonArt, PickupVisual, find_attachment, make_card_material,
    make_glow_model_material, team_rgb,
};
use crate::{
    content::pickups::{MODEL_UNIT_SCALE, PickupCatalog},
    director::Director,
    match_state::pickups::{UrnItem, UrnPhase},
    spatial::{model_rotation, world},
};
use bevy::prelude::*;
use std::{collections::HashMap, f32::consts::FRAC_PI_2};

// idol_carry_model initializes the model renderer's radius to 0.7.
const CARRIED_MODEL_SCALE: f32 = 0.7;

#[derive(Resource)]
struct UrnMaterials {
    carry_pillar: Handle<ParticleMaterial>,
    carry_ring: Handle<ParticleMaterial>,
    carry_ring_amber: Handle<ParticleMaterial>,
    carry_ring_sapphire: Handle<ParticleMaterial>,
    drop_beam: Handle<ParticleMaterial>,
    drop_ring: Handle<ParticleMaterial>,
    holo_urn: Handle<StandardMaterial>,
    return_beam: Handle<ParticleMaterial>,
    return_ring: Handle<ParticleMaterial>,
    return_zone: Handle<ParticleMaterial>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UrnTag {
    Dropping,
    OnGround,
    PickingUp,
    Carried,
}

impl From<UrnPhase> for UrnTag {
    fn from(value: UrnPhase) -> Self {
        match value {
            UrnPhase::Dropping => Self::Dropping,
            UrnPhase::OnGround => Self::OnGround,
            UrnPhase::PickingUp { .. } => Self::PickingUp,
            UrnPhase::Carried { .. } => Self::Carried,
        }
    }
}

struct SpawnedUrn {
    root: Entity,
    serial: u32,
    tag: UrnTag,
    urn_child: Option<Entity>,
    carried_model: Option<Entity>,
    attached_parent: Option<Entity>,
    seen: bool,
}

impl SpawnedUrn {
    fn despawn(&mut self, commands: &mut Commands) {
        if let Some(model) = self.carried_model.take()
            && let Ok(mut ec) = commands.get_entity(model)
        {
            ec.despawn();
        }
        commands.entity(self.root).despawn();
    }
}

#[derive(Resource, Default)]
struct UrnPool {
    items: HashMap<i32, SpawnedUrn>,
    return_altar: Option<(Entity, [f32; 3], Option<Entity>)>,
}

pub(super) fn register(app: &mut App) {
    app.init_resource::<UrnPool>()
        .add_systems(Update, update_urns.after(crate::director::read_feed));
}

pub(super) fn spawn(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    std_mats: &mut Assets<StandardMaterial>,
    card_mats: &mut Assets<ParticleMaterial>,
) {
    let beam = catalog.texture("beam_generic_2.png");
    let ring = catalog.texture("particle_ring_wave.png");
    let zone = catalog.texture("generic_rangefinder.png");

    commands.insert_resource(UrnMaterials {
        carry_pillar: make_card_material(
            card_mats,
            beam.clone(),
            [73, 242, 255],
            0.7,
            2.6,
            2.0,
            true,
        ),
        carry_ring: make_card_material(
            card_mats,
            ring.clone(),
            [73, 242, 255],
            0.85,
            2.2,
            3.0,
            true,
        ),
        carry_ring_amber: make_card_material(
            card_mats,
            ring.clone(),
            team_rgb(2),
            0.85,
            2.2,
            3.0,
            true,
        ),
        carry_ring_sapphire: make_card_material(
            card_mats,
            ring.clone(),
            team_rgb(3),
            0.85,
            2.2,
            3.0,
            true,
        ),
        drop_beam: make_card_material(
            card_mats,
            beam.clone(),
            [69, 255, 251],
            0.70,
            2.4,
            2.0,
            true,
        ),
        drop_ring: make_card_material(
            card_mats,
            ring.clone(),
            [69, 255, 251],
            0.85,
            2.0,
            3.0,
            true,
        ),
        holo_urn: make_glow_model_material(std_mats, None, [245, 95, 78], 0.48, 2.8, true),
        return_beam: make_card_material(
            card_mats,
            beam,
            [237, 42, 42],
            0.72,
            2.6,
            2.0,
            true,
        ),
        return_ring: make_card_material(
            card_mats,
            ring,
            [237, 82, 82],
            0.9,
            2.4,
            3.0,
            true,
        ),
        return_zone: make_card_material(
            card_mats,
            zone,
            [237, 68, 68],
            0.55,
            1.6,
            3.0,
            true,
        ),
    });
}

#[allow(clippy::too_many_arguments)]
fn update_urns(
    mut commands: Commands,
    time: Res<Time>,
    director: Res<Director>,
    catalog: Option<Res<PickupCatalog>>,
    common: Option<Res<PickupCommonArt>>,
    mats: Option<Res<UrnMaterials>>,
    mut pool: ResMut<UrnPool>,
    actors: Query<&Actor>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut transforms: Query<&mut Transform>,
) {
    let (Some(catalog), Some(common), Some(mats)) = (catalog, common, mats) else {
        return;
    };
    let timeline = &director.timeline;
    let next = timeline.next_frame();
    let blend = timeline.blend();
    let elapsed = time.elapsed_secs();

    for entry in pool.items.values_mut() {
        entry.seen = false;
    }

    for urn in &timeline.urns {
        let tag = UrnTag::from(urn.phase);
        let needs_spawn = pool
            .items
            .get(&urn.entity_index)
            .is_none_or(|e| e.serial != urn.serial || e.tag != tag);
        if needs_spawn {
            if let Some(mut old) = pool.items.remove(&urn.entity_index) {
                old.despawn(&mut commands);
            }
            let spawned = spawn_urn(&mut commands, &catalog, &common, &mats, urn, tag);
            pool.items.insert(urn.entity_index, spawned);
        }

        let Some(entry) = pool.items.get_mut(&urn.entity_index) else {
            continue;
        };
        entry.seen = true;

        let (pos, yaw) = interpolate_urn_pose(urn, timeline, next, blend);
        if let Ok(mut tf) = transforms.get_mut(entry.root) {
            let mut next_tf = *tf;
            next_tf.translation = world(pos);
            next_tf.rotation = match tag {
                UrnTag::Carried | UrnTag::PickingUp => {
                    Quat::from_rotation_y((yaw - 90.0).to_radians())
                }
                UrnTag::Dropping | UrnTag::OnGround => model_rotation(urn.rotation),
            };
            tf.set_if_neq(next_tf);
        }

        if let Some(urn_child) = entry.urn_child
            && let Ok(mut tf) = transforms.get_mut(urn_child)
        {
            let mut next_tf = *tf;
            next_tf.scale = Vec3::splat(MODEL_UNIT_SCALE * urn.scale);
            match tag {
                UrnTag::OnGround => {
                    next_tf.translation.y = 0.20 + (elapsed * 2.2).sin() * 0.08;
                    next_tf.rotation = Quat::from_rotation_y(elapsed * 0.9);
                }
                UrnTag::PickingUp => {
                    let progress = interpolate_pick_progress(urn, next, blend);
                    let lift = (progress * std::f32::consts::PI).sin() * 0.32;
                    next_tf.translation.y = lift;
                    next_tf.rotation = Quat::from_rotation_y(progress * std::f32::consts::TAU);
                }
                UrnTag::Dropping => {
                    next_tf.rotation = Quat::from_rotation_y(elapsed * 0.7);
                }
                UrnTag::Carried => {}
            }
            tf.set_if_neq(next_tf);
        }

        if let UrnPhase::Carried { carrier_slot, .. } = urn.phase {
            sync_carried_attachment(
                &mut commands,
                &catalog,
                entry,
                carrier_slot,
                &actors,
                &children,
                &names,
            );
        }
    }

    pool.items.retain(|_, entry| {
        if entry.seen {
            true
        } else {
            entry.despawn(&mut commands);
            false
        }
    });

    update_return_altar(
        &mut commands,
        &catalog,
        &common,
        &mats,
        &mut pool,
        timeline.urn_return,
        elapsed,
        &mut transforms,
    );
}

fn sync_carried_attachment(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    entry: &mut SpawnedUrn,
    carrier_slot: Option<u8>,
    actors: &Query<&Actor>,
    children: &Query<&Children>,
    names: &Query<&Name>,
) {
    let appearance = carrier_slot
        .and_then(|s| s.checked_sub(1))
        .and_then(|idx| actors.iter().find(|a| a.slot == usize::from(idx)))
        .and_then(|actor| actor.appearance);
    let socket = appearance.and_then(|root| find_attachment(root, "attachment_idol", children, names));
    let (desired_parent, transform) = if let Some(socket) = socket {
        // The socket uses Source bone-local axes. VRF converts the standalone model's root to glTF.
        (socket, Transform::from_rotation(Quat::from_xyzw(0.5, 0.5, 0.5, 0.5))
            .with_scale(Vec3::splat(CARRIED_MODEL_SCALE)))
    } else if let Some(bone) = appearance.and_then(|root| find_idol_bone(root, children, names)) {
        (bone, Transform::from_xyz(-0.08, -0.36, 0.0)
            .with_rotation(Quat::from_rotation_z(-FRAC_PI_2 - 0.14))
            .with_scale(Vec3::splat(CARRIED_MODEL_SCALE)))
    } else {
        (entry.root, Transform::from_xyz(0.0, 1.32, -0.34)
            .with_scale(Vec3::splat(MODEL_UNIT_SCALE * CARRIED_MODEL_SCALE)))
    };
    if entry.attached_parent == Some(desired_parent) {
        return;
    }

    if let Some(old_model) = entry.carried_model.take()
        && let Ok(mut ec) = commands.get_entity(old_model)
    {
        ec.despawn();
    }
    let Some(scene) = catalog.scene("idol_urn") else {
        return;
    };
    let model_entity = commands
        .spawn((PickupVisual, Visibility::Visible, SceneRoot(scene), transform))
        .id();
    commands.entity(desired_parent).add_child(model_entity);
    entry.carried_model = Some(model_entity);
    entry.attached_parent = Some(desired_parent);
}

fn find_idol_bone(
    appearance_root: Entity,
    children: &Query<&Children>,
    names: &Query<&Name>,
) -> Option<Entity> {
    for target in ["spine_3", "spine_2", "spine_1", "pelvis"] {
        if let Some(found) = find_attachment(appearance_root, target, children, names)
        {
            return Some(found);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn update_return_altar(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    common: &PickupCommonArt,
    mats: &UrnMaterials,
    pool: &mut UrnPool,
    urn_return: Option<crate::match_state::pickups::UrnReturnAltar>,
    elapsed: f32,
    transforms: &mut Query<&mut Transform>,
) {
    match urn_return {
        Some(altar) => {
            let needs_respawn = pool
                .return_altar
                .as_ref()
                .is_none_or(|(_, prev_pos, _)| *prev_pos != altar.position);
            if needs_respawn {
                if let Some((old, _, _)) = pool.return_altar.take() {
                    commands.entity(old).despawn();
                }
                let mut spin_child = None;
                let root = commands
                    .spawn((
                        PickupVisual,
                        Visibility::Visible,
                        Transform::from_translation(world(altar.position)),
                    ))
                    .with_children(|parent| {
                        if let Some(scene) = catalog.scene("idol_urn") {
                            spin_child = Some(
                                parent
                                    .spawn((
                                        SceneRoot(scene),
                                        OverrideSceneMaterial(mats.holo_urn.clone()),
                                        Transform::from_xyz(0.0, 0.30, 0.0)
                                            .with_scale(Vec3::splat(MODEL_UNIT_SCALE * 1.45)),
                                    ))
                                    .id(),
                            );
                        }
                        parent.spawn((
                            Mesh3d(common.unit_quad.clone()),
                            MeshMaterial3d(mats.return_zone.clone()),
                            Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(4.4)),
                        ));
                        parent.spawn((
                            Mesh3d(common.unit_quad.clone()),
                            MeshMaterial3d(mats.return_ring.clone()),
                            Transform::from_xyz(0.0, 0.06, 0.0).with_scale(Vec3::splat(3.4)),
                        ));
                        parent.spawn((
                            Mesh3d(common.unit_quad.clone()),
                            MeshMaterial3d(mats.return_beam.clone()),
                            Transform::from_xyz(0.0, 5.0, 0.0)
                                .with_scale(Vec3::new(0.75, 10.0, 1.0)),
                        ));
                    })
                    .id();
                pool.return_altar = Some((root, altar.position, spin_child));
            }
            if let Some((_, _, Some(spin))) = pool.return_altar
                && let Ok(mut tf) = transforms.get_mut(spin)
            {
                tf.translation.y = 0.35 + (elapsed * 2.4).sin() * 0.12;
                tf.rotation = Quat::from_rotation_y(elapsed * 1.1);
            }
        }
        None => {
            if let Some((old, _, _)) = pool.return_altar.take() {
                commands.entity(old).despawn();
            }
        }
    }
}

fn interpolate_pick_progress(
    urn: &UrnItem,
    next: Option<&crate::match_state::Frame>,
    blend: f32,
) -> f32 {
    let UrnPhase::PickingUp { progress, .. } = urn.phase else {
        return 0.0;
    };
    let next_prog = next
        .and_then(|f| {
            let idx = f
                .urns
                .binary_search_by_key(&urn.entity_index, |u| u.entity_index)
                .ok()?;
            match f.urns[idx].phase {
                UrnPhase::PickingUp { progress: p, .. } if f.urns[idx].serial == urn.serial => {
                    Some(p)
                }
                _ => None,
            }
        })
        .unwrap_or(progress);
    (progress + (next_prog - progress) * blend).clamp(0.0, 1.0)
}

fn interpolate_urn_pose(
    urn: &UrnItem,
    timeline: &crate::match_state::Timeline,
    next: Option<&crate::match_state::Frame>,
    blend: f32,
) -> ([f32; 3], f32) {
    match urn.phase {
        UrnPhase::Carried {
            carrier_slot: Some(slot),
            ..
        } => live_player_pose(timeline, next, blend, slot)
            .unwrap_or((urn.position, urn.rotation[1])),
        UrnPhase::PickingUp {
            picker_slot,
            target_position,
            progress,
        } => {
            let (mut target, yaw) = picker_slot
                .and_then(|s| live_player_pose(timeline, next, blend, s))
                .unwrap_or((target_position, urn.rotation[1]));
            target[2] += 54.0;
            let p = interpolate_pick_progress(urn, next, blend).max(progress * 0.0);
            let pull = p * p * (3.0 - 2.0 * p);
            let pos = Vec3::from_array(urn.position)
                .lerp(Vec3::from_array(target), pull)
                .to_array();
            (pos, yaw)
        }
        _ => {
            if let Some(next) = next
                && let Ok(idx) =
                    next.urns.binary_search_by_key(&urn.entity_index, |u| u.entity_index)
            {
                let target = &next.urns[idx];
                if target.serial == urn.serial {
                    let pos = Vec3::from_array(urn.position)
                        .lerp(Vec3::from_array(target.position), blend)
                        .to_array();
                    return (pos, urn.rotation[1]);
                }
            }
            (urn.position, urn.rotation[1])
        }
    }
}

fn live_player_pose(
    timeline: &crate::match_state::Timeline,
    next: Option<&crate::match_state::Frame>,
    blend: f32,
    slot: u8,
) -> Option<([f32; 3], f32)> {
    let cur = timeline
        .shown
        .get(usize::from(slot.saturating_sub(1)))
        .and_then(|p| p.as_ref())?;
    let next_player = next.and_then(|f| f.players.iter().find(|p| p.slot == slot));
    if let Some(np) = next_player {
        let pos = Vec3::from_array(cur.position)
            .lerp(Vec3::from_array(np.position), blend)
            .to_array();
        let diff = ((np.body_yaw - cur.body_yaw + 180.0).rem_euclid(360.0)) - 180.0;
        Some((pos, cur.body_yaw + diff * blend))
    } else {
        Some((cur.position, cur.body_yaw))
    }
}

fn spawn_urn(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    common: &PickupCommonArt,
    mats: &UrnMaterials,
    urn: &UrnItem,
    tag: UrnTag,
) -> SpawnedUrn {
    let mut urn_child = None;
    let pose = Transform::from_translation(world(urn.position));

    let root = match tag {
        UrnTag::Dropping => commands
            .spawn((PickupVisual, Visibility::Visible, pose))
            .with_children(|parent| {
                if let Some(scene) = catalog.scene("idol_urn") {
                    urn_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE * urn.scale)),
                            ))
                            .id(),
                    );
                }
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.drop_beam.clone()),
                    Transform::from_xyz(0.0, 5.0, 0.0).with_scale(Vec3::new(0.70, 10.0, 1.0)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.drop_ring.clone()),
                    Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(2.6)),
                ));
            })
            .id(),
        UrnTag::OnGround | UrnTag::PickingUp => commands
            .spawn((PickupVisual, Visibility::Visible, pose))
            .with_children(|parent| {
                if let Some(scene) = catalog.scene("idol_urn") {
                    urn_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                Transform::from_xyz(0.0, 0.20, 0.0)
                                    .with_scale(Vec3::splat(MODEL_UNIT_SCALE * urn.scale)),
                            ))
                            .id(),
                    );
                }
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.carry_pillar.clone()),
                    Transform::from_xyz(0.0, 4.5, 0.0).with_scale(Vec3::new(0.55, 9.0, 1.0)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.carry_ring.clone()),
                    Transform::from_xyz(0.0, 0.06, 0.0).with_scale(Vec3::splat(2.4)),
                ));
            })
            .id(),
        UrnTag::Carried => commands
            .spawn((PickupVisual, Visibility::Visible, pose))
            .with_children(|parent| {
                let ring = match urn.team_bias {
                    2 => mats.carry_ring_amber.clone(),
                    3 => mats.carry_ring_sapphire.clone(),
                    _ => mats.carry_ring.clone(),
                };
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.carry_pillar.clone()),
                    Transform::from_xyz(0.0, 5.2, 0.0).with_scale(Vec3::new(0.60, 10.4, 1.0)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(ring),
                    Transform::from_xyz(0.0, 0.08, 0.0).with_scale(Vec3::splat(2.3)),
                ));
            })
            .id(),
    };

    SpawnedUrn {
        root,
        serial: urn.serial,
        tag,
        urn_child,
        carried_model: None,
        attached_parent: None,
        seen: true,
    }
}
