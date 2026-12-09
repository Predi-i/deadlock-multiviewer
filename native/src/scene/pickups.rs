use super::actors::Actor;
use super::particle_material::ParticleMaterial;
use super::pickup_visuals::{
    OverrideSceneMaterial, PickupCommonArt, PickupVisual, find_attachment, linear_emissive, make_card_material,
    make_glow_model_material,
};
use crate::{
    content::pickups::{MODEL_UNIT_SCALE, PickupCatalog},
    director::Director,
    match_state::pickups::{BridgeBuffKind, PickupVisualKind, WorldPickup},
    spatial::{model_rotation, world},
};
use bevy::prelude::*;
use std::collections::HashMap;

#[derive(Resource)]
struct PickupVisualMaterials {
    spawner_ring: Handle<ParticleMaterial>,
    rejuv_outer: Handle<StandardMaterial>,
    rejuv_inner: Handle<StandardMaterial>,
    rejuv_ring: Handle<ParticleMaterial>,
    soul_orb_amber: Handle<StandardMaterial>,
    soul_orb_sapphire: Handle<StandardMaterial>,
    soul_glow_amber: Handle<ParticleMaterial>,
    soul_glow_sapphire: Handle<ParticleMaterial>,
    health_mat: Handle<StandardMaterial>,
    health_glow: Handle<ParticleMaterial>,
    assigned_mat: Handle<StandardMaterial>,
    assigned_glow: Handle<ParticleMaterial>,
    buff_crystals: HashMap<BridgeBuffKind, Handle<StandardMaterial>>,
    buff_icons: HashMap<BridgeBuffKind, Handle<ParticleMaterial>>,
    buff_rings: HashMap<BridgeBuffKind, Handle<ParticleMaterial>>,
    buff_beams: HashMap<BridgeBuffKind, Handle<ParticleMaterial>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VariantTag {
    Spawner,
    BridgeBuff(BridgeBuffKind),
    Tome(&'static str),
    GoldIdol(bool),
    SoulBag,
    Rejuvenator,
    SoulOrb(u8),
    HealthOrb,
    AssignedOrb,
}

impl VariantTag {
    fn from_kind(kind: PickupVisualKind, team: u8) -> Self {
        match kind {
            PickupVisualKind::BridgeSpawner { .. } => Self::Spawner,
            PickupVisualKind::BridgeBuff(b) => Self::BridgeBuff(b),
            PickupVisualKind::Tome(k) => Self::Tome(k),
            PickupVisualKind::GoldIdol { big } => Self::GoldIdol(big),
            PickupVisualKind::SoulBag => Self::SoulBag,
            PickupVisualKind::Rejuvenator { .. } => Self::Rejuvenator,
            PickupVisualKind::SoulOrb { .. } => Self::SoulOrb(team),
            PickupVisualKind::HealthOrb => Self::HealthOrb,
            PickupVisualKind::AssignedSoulOrb => Self::AssignedOrb,
        }
    }
}

struct SpawnedPickup {
    root: Entity,
    serial: u32,
    tag: VariantTag,
    ring_child: Option<Entity>,
    spinner_child: Option<Entity>,
    seen: bool,
}

#[derive(Resource, Default)]
struct PickupPool {
    items: HashMap<i32, SpawnedPickup>,
}

pub(super) fn register(app: &mut App) {
    app.init_resource::<PickupPool>()
        .add_systems(Update, update_pickups.after(crate::director::read_feed));
}

pub(super) fn spawn(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    std_mats: &mut Assets<StandardMaterial>,
    card_mats: &mut Assets<ParticleMaterial>,
) {
    let ring_tex = catalog.texture("particle_ring_wave.png");
    let beam_tex = catalog.texture("beam_generic_2.png");
    let glow_tex = catalog.texture("glow07.png");

    let mut buff_crystals = HashMap::new();
    let mut buff_icons = HashMap::new();
    let mut buff_rings = HashMap::new();
    let mut buff_beams = HashMap::new();
    for kind in [
        BridgeBuffKind::Gun,
        BridgeBuffKind::Survival,
        BridgeBuffKind::Casting,
        BridgeBuffKind::Movement,
        BridgeBuffKind::Refresh,
        BridgeBuffKind::ChangeTeam,
        BridgeBuffKind::Souls,
    ] {
        let rgb = kind.color_srgb();
        // Extracted rejuv_pyramid_crystal.png is a 1x1 alpha=0 flat swatch; omit it so
        // AlphaMode::Blend renders the tinted crystal mesh instead of discarding alpha=0.
        buff_crystals.insert(
            kind,
            make_glow_model_material(std_mats, None, rgb, 0.92, 2.2, false),
        );
        buff_icons.insert(
            kind,
            make_card_material(
                card_mats,
                catalog.powerup_icon(kind.icon_seq()),
                [255, 255, 255],
                0.98,
                1.8,
                1.0,
                false,
            ),
        );
        buff_rings.insert(
            kind,
            make_card_material(card_mats, ring_tex.clone(), rgb, 0.85, 2.0, 3.0, true),
        );
        buff_beams.insert(
            kind,
            make_card_material(card_mats, beam_tex.clone(), rgb, 0.55, 2.2, 2.0, true),
        );
    }

    let mats = PickupVisualMaterials {
        spawner_ring: make_card_material(
            card_mats,
            ring_tex.clone(),
            [110, 145, 165],
            0.35,
            0.7,
            3.0,
            true,
        ),
        rejuv_outer: make_glow_model_material(
            std_mats,
            None,
            [13, 182, 114],
            0.78,
            2.1,
            false,
        ),
        rejuv_inner: make_glow_model_material(std_mats, None, [255, 183, 49], 1.0, 3.0, false),
        rejuv_ring: make_card_material(card_mats, ring_tex, [81, 200, 95], 0.9, 2.4, 3.0, true),
        soul_orb_amber: make_glow_model_material(
            std_mats,
            None,
            [245, 185, 72],
            0.95,
            2.5,
            false,
        ),
        soul_orb_sapphire: make_glow_model_material(
            std_mats,
            None,
            [82, 188, 255],
            0.95,
            2.5,
            false,
        ),
        soul_glow_amber: make_card_material(
            card_mats,
            glow_tex.clone(),
            [245, 185, 72],
            0.7,
            2.0,
            1.0,
            true,
        ),
        soul_glow_sapphire: make_card_material(
            card_mats,
            glow_tex.clone(),
            [82, 188, 255],
            0.7,
            2.0,
            1.0,
            true,
        ),
        health_mat: std_mats.add(StandardMaterial {
            base_color: Color::srgb(0.35, 0.94, 0.52),
            emissive: linear_emissive([90, 240, 130], 2.5),
            unlit: true,
            ..default()
        }),
        health_glow: make_card_material(
            card_mats,
            glow_tex.clone(),
            [90, 240, 130],
            0.75,
            1.8,
            1.0,
            true,
        ),
        assigned_mat: std_mats.add(StandardMaterial {
            base_color: Color::srgb(0.28, 0.92, 0.78),
            emissive: linear_emissive([68, 232, 198], 2.5),
            unlit: true,
            ..default()
        }),
        assigned_glow: make_card_material(
            card_mats,
            glow_tex,
            [68, 232, 198],
            0.75,
            1.8,
            1.0,
            true,
        ),
        buff_crystals,
        buff_icons,
        buff_rings,
        buff_beams,
    };

    commands.insert_resource(mats);
}

fn update_pickups(
    mut commands: Commands,
    time: Res<Time>,
    director: Res<Director>,
    native_engine: Option<Res<crate::particles::NativeParticleEngine>>,
    catalog: Option<Res<PickupCatalog>>,
    common: Option<Res<PickupCommonArt>>,
    mats: Option<Res<PickupVisualMaterials>>,
    mut pool: ResMut<PickupPool>,
    mut transforms: Query<&mut Transform>,
    mut visibilities: Query<&mut Visibility>,
    actors: Query<&Actor>,
    children: Query<&Children>,
    names: Query<&Name>,
    globals: Query<&GlobalTransform>,
) {
    let (Some(catalog), Some(common), Some(mats)) = (catalog, common, mats) else {
        return;
    };
    let native_orbs = native_engine.is_some_and(|e| e.is_available());
    let timeline = &director.timeline;
    let next = timeline.next_frame();
    let blend = timeline.blend();
    let elapsed = time.elapsed_secs();

    for entry in pool.items.values_mut() {
        entry.seen = false;
    }

    for pickup in &timeline.pickups {
        if native_orbs
            && matches!(
                pickup.kind,
                PickupVisualKind::SoulOrb { .. } | PickupVisualKind::AssignedSoulOrb
            )
        {
            continue;
        }
        let tag = VariantTag::from_kind(pickup.kind, pickup.team);
        let needs_spawn = pool
            .items
            .get(&pickup.entity_index)
            .is_none_or(|e| e.serial != pickup.serial || e.tag != tag);
        if needs_spawn {
            if let Some(old) = pool.items.remove(&pickup.entity_index) {
                commands.entity(old.root).despawn();
            }
            let spawned = spawn_pickup(
                &mut commands,
                &catalog,
                &common,
                &mats,
                pickup,
                tag,
            );
            pool.items.insert(pickup.entity_index, spawned);
        }

        let Some(entry) = pool.items.get_mut(&pickup.entity_index) else {
            continue;
        };
        entry.seen = true;

        let next_pickup = next
            .and_then(|frame| {
                let index = frame.pickups.binary_search_by_key(&pickup.entity_index, |p| p.entity_index).ok()?;
                frame.pickups.get(index)
            })
            .filter(|next| next.serial == pickup.serial);
        let soul_bag = matches!(pickup.kind, PickupVisualKind::SoulBag);
        let socket = if soul_bag {
            pickup.vacuum.and_then(|vacuum| vacuum.target_slot)
                .and_then(|slot| slot.checked_sub(1))
                .and_then(|slot| actors.iter().find(|actor| actor.slot == usize::from(slot)))
                .and_then(|actor| actor.appearance)
                .and_then(|root| find_attachment(root, "attachment_ability_apply", &children, &names))
                .and_then(|socket| globals.get(socket).ok())
                .map(GlobalTransform::translation)
        } else {
            None
        };
        let (position, vacuum_progress) = interpolate_pickup_pos(pickup, next_pickup, timeline, next, blend, socket);
        if let Ok(mut tf) = transforms.get_mut(entry.root) {
            tf.translation = position;
            let scale = if soul_bag {
                next_pickup.map_or(pickup.scale, |next| pickup.scale + (next.scale - pickup.scale) * blend)
            } else {
                1.0
            };
            tf.scale = Vec3::splat(scale * (1.0 - vacuum_progress * 0.45));
            if matches!(pickup.kind, PickupVisualKind::BridgeSpawner { .. }) {
                tf.rotation = model_rotation(pickup.rotation);
            }
        }
        if let Some(spinner) = entry.spinner_child
            && let Ok(mut tf) = transforms.get_mut(spinner)
        {
            tf.rotation = Quat::from_rotation_y(elapsed * 1.6);
        }
        if let Some(ring) = entry.ring_child {
            let show_ring = match pickup.kind {
                PickupVisualKind::BridgeSpawner { active } => !active,
                PickupVisualKind::Rejuvenator { falling, .. } => !falling,
                _ => true,
            };
            if let Ok(mut vis) = visibilities.get_mut(ring) {
                vis.set_if_neq(if show_ring {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
    }

    pool.items.retain(|_, entry| {
        if entry.seen {
            true
        } else {
            commands.entity(entry.root).despawn();
            false
        }
    });
}

fn interpolate_pickup_pos(
    pickup: &WorldPickup,
    next_pickup: Option<&WorldPickup>,
    timeline: &crate::match_state::Timeline,
    next: Option<&crate::match_state::Frame>,
    blend: f32,
    socket: Option<Vec3>,
) -> (Vec3, f32) {
    let base = world(pickup.position);
    let base_pos = next_pickup.map_or(base, |next| base.lerp(world(next.position), blend));

    let Some(vac) = pickup.vacuum else {
        return (base_pos, 0.0);
    };
    let next_elapsed = next_pickup.and_then(|next| next.vacuum)
        .filter(|next| next.target_slot == vac.target_slot && next.elapsed >= vac.elapsed)
        .map_or(vac.elapsed, |next| next.elapsed);
    let elapsed = vac.elapsed + (next_elapsed - vac.elapsed) * blend;
    let t = (elapsed / 0.50).clamp(0.0, 1.0);
    let pull = t * t * (3.0 - 2.0 * t);

    let lift = Vec3::Y * ((t * std::f32::consts::PI).sin().max(0.0) * 0.42);
    let shrink_progress = (elapsed / 0.55).clamp(0.0, 1.0);
    if let Some(socket) = socket {
        return (base_pos.lerp(socket, pull) + lift, shrink_progress);
    }
    let mut target = vac.target_position;
    if let Some(slot) = vac.target_slot
        && let Some(cur_p) = timeline
            .shown
            .get(usize::from(slot.saturating_sub(1)))
            .and_then(|p| p.as_ref())
    {
        let np = next.and_then(|f| f.players.iter().find(|p| p.slot == slot));
        target = if let Some(np) = np {
            Vec3::from_array(cur_p.position)
                .lerp(Vec3::from_array(np.position), blend)
                .to_array()
        } else {
            cur_p.position
        };
    }
    target[2] += 48.0;
    (base_pos.lerp(world(target), pull) + lift, shrink_progress)
}

fn spawn_pickup(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    common: &PickupCommonArt,
    mats: &PickupVisualMaterials,
    pickup: &WorldPickup,
    tag: VariantTag,
) -> SpawnedPickup {
    let base_pose = Transform::from_translation(world(pickup.position));
    let mut ring_child = None;
    let mut spinner_child = None;

    let root = match pickup.kind {
        PickupVisualKind::BridgeSpawner { .. } => {
            let mut entity = commands.spawn((
                PickupVisual,
                Visibility::Visible,
                base_pose.with_rotation(model_rotation(pickup.rotation)),
            ));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene("sewer") {
                    parent.spawn((
                        SceneRoot(scene),
                        Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE * pickup.scale)),
                    ));
                }
                ring_child = Some(
                    parent
                        .spawn((
                            Mesh3d(common.unit_quad.clone()),
                            MeshMaterial3d(mats.spawner_ring.clone()),
                            Transform::from_xyz(0.0, 0.04, 0.0).with_scale(Vec3::splat(2.1)),
                        ))
                        .id(),
                );
            });
            entity.id()
        }
        PickupVisualKind::BridgeBuff(buff) => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene("powerup_01")
                    && let Some(mat) = mats.buff_crystals.get(&buff)
                {
                    spinner_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                OverrideSceneMaterial(mat.clone()),
                                Transform::from_xyz(0.0, 0.70, 0.0)
                                    .with_scale(Vec3::splat(MODEL_UNIT_SCALE * 0.375)),
                            ))
                            .id(),
                    );
                }
                if let Some(icon) = mats.buff_icons.get(&buff) {
                    parent.spawn((
                        Mesh3d(common.unit_quad.clone()),
                        MeshMaterial3d(icon.clone()),
                        Transform::from_xyz(0.0, 0.75, 0.0).with_scale(Vec3::splat(0.56)),
                    ));
                }
                if let Some(ring) = mats.buff_rings.get(&buff) {
                    parent.spawn((
                        Mesh3d(common.unit_quad.clone()),
                        MeshMaterial3d(ring.clone()),
                        Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(2.0)),
                    ));
                }
                if let Some(beam) = mats.buff_beams.get(&buff) {
                    parent.spawn((
                        Mesh3d(common.unit_quad.clone()),
                        MeshMaterial3d(beam.clone()),
                        Transform::from_xyz(0.0, 2.2, 0.0).with_scale(Vec3::new(0.45, 4.4, 1.0)),
                    ));
                }
            });
            entity.id()
        }
        PickupVisualKind::Tome(key) => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene(key) {
                    spinner_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE * pickup.scale)),
                            ))
                            .id(),
                    );
                }
            });
            entity.id()
        }
        PickupVisualKind::GoldIdol { big } => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                let mult = if big { 1.25 } else { 1.0 };
                if let Some(scene) = catalog.scene("powerup_idol") {
                    spinner_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                Transform::from_scale(Vec3::splat(
                                    MODEL_UNIT_SCALE * pickup.scale * mult,
                                )),
                            ))
                            .id(),
                    );
                }
            });
            entity.id()
        }
        PickupVisualKind::SoulBag => {
            let mut entity = commands.spawn((
                PickupVisual,
                Visibility::Visible,
                base_pose.with_scale(Vec3::splat(pickup.scale)),
            ));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene("soul_container") {
                    parent.spawn((
                        SceneRoot(scene),
                        Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE)),
                    ));
                }
            });
            entity.id()
        }
        PickupVisualKind::Rejuvenator { .. } => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene("rejuv_crystal") {
                    parent.spawn((
                        SceneRoot(scene),
                        OverrideSceneMaterial(mats.rejuv_outer.clone()),
                        Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE * 1.4)),
                    ));
                }
                if let Some(scene) = catalog.scene("rejuv") {
                    spinner_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                OverrideSceneMaterial(mats.rejuv_inner.clone()),
                                Transform::from_xyz(0.0, 0.50, 0.0)
                                    .with_scale(Vec3::splat(MODEL_UNIT_SCALE * 0.6)),
                            ))
                            .id(),
                    );
                }
                ring_child = Some(
                    parent
                        .spawn((
                            Mesh3d(common.unit_quad.clone()),
                            MeshMaterial3d(mats.rejuv_ring.clone()),
                            Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(2.4)),
                        ))
                        .id(),
                );
            });
            entity.id()
        }
        PickupVisualKind::SoulOrb { radius_scale, .. } => {
            let is_sapphire = pickup.team == 3;
            let (mat, glow) = if is_sapphire {
                (mats.soul_orb_sapphire.clone(), mats.soul_glow_sapphire.clone())
            } else {
                (mats.soul_orb_amber.clone(), mats.soul_glow_amber.clone())
            };
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                if let Some(scene) = catalog.scene("sphere") {
                    parent.spawn((
                        SceneRoot(scene),
                        OverrideSceneMaterial(mat),
                        Transform::from_scale(Vec3::splat(MODEL_UNIT_SCALE * 0.85 * radius_scale)),
                    ));
                } else {
                    parent.spawn((
                        Mesh3d(common.unit_sphere.clone()),
                        MeshMaterial3d(mat),
                        Transform::from_scale(Vec3::splat(0.32 * radius_scale)),
                    ));
                }
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(glow),
                    Transform::from_scale(Vec3::splat(0.65 * radius_scale)),
                ));
            });
            entity.id()
        }
        PickupVisualKind::HealthOrb => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                parent.spawn((
                    Mesh3d(common.unit_sphere.clone()),
                    MeshMaterial3d(mats.health_mat.clone()),
                    Transform::from_xyz(0.0, 0.25, 0.0).with_scale(Vec3::splat(0.28)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.health_glow.clone()),
                    Transform::from_xyz(0.0, 0.25, 0.0).with_scale(Vec3::splat(0.62)),
                ));
            });
            entity.id()
        }
        PickupVisualKind::AssignedSoulOrb => {
            let mut entity = commands.spawn((PickupVisual, Visibility::Visible, base_pose));
            entity.with_children(|parent| {
                parent.spawn((
                    Mesh3d(common.unit_sphere.clone()),
                    MeshMaterial3d(mats.assigned_mat.clone()),
                    Transform::from_xyz(0.0, 0.30, 0.0).with_scale(Vec3::splat(0.26)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(mats.assigned_glow.clone()),
                    Transform::from_xyz(0.0, 0.30, 0.0).with_scale(Vec3::splat(0.58)),
                ));
            });
            entity.id()
        }
    };

    SpawnedPickup {
        root,
        serial: pickup.serial,
        tag,
        ring_child,
        spinner_child,
        seen: true,
    }
}
