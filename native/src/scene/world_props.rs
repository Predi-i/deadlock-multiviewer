//! Renders dynamic Source 2 world props, deployables, summons, Patron effigies, and hero
//! model transform overrides (e.g., Kelvin Ice Dome, McGinnis Spectral Wall & Medicinal
//! Specter, Holliday Bounce Pad, Sinclair Assistant, Graves Gravestone/Skulls/Shamblers,
//! Rat King Rats/Standard, Nurse Leeches, Solomon Chess Pieces, Calico Cat Form, Baba Pigeon).
//!
//! Resolution order per model resource ID:
//! 1. Pre-exported GLB in `ObjectiveArt` (`tools/world-models.json`), when available (e.g.,
//!    `effigy_amber_model`, `effigy_sapphire_model`).
//! 2. Automatic on-demand `.vmdl_c` decode directly from `pak01_dir.vpk` via `VpkModelCache`.

use super::{
    objectives::ObjectiveArt,
    vpk_model_cache::{DecodedVpkPart, VpkModelCache, VpkSkeletonData},
};
use crate::{
    animation::{
        SOURCE_INCHES_PER_METER,
        ag2::apply::{Ag2DirectNode, Ag2DirectSkin, Ag2RigBinding},
    },
    director::{self, Director},
    grid_material::{GridActorMaterial, fog_range_for},
    spatial::{SCALE, model_rotation, world},
};
use bevy::{
    camera::visibility::VisibilityRange,
    ecs::system::SystemParam,
    gltf::Gltf,
    mesh::skinning::SkinnedMeshInverseBindposes,
    prelude::*,
    scene::{SceneInstance, SceneSpawner},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Component)]
pub(crate) struct DynamicWorldProp;

/// Marks a VPK-decoded hero transform override (e.g. Silver Wolf Form, Calico Cat Form)
/// driven directly by live AG2 poses via `Ag2RigBinding::apply_vpk_direct`.
#[derive(Component)]
pub(crate) struct VpkSkinnedOverride {
    pub(crate) slot: usize,
    pub(crate) skeleton: Arc<VpkSkeletonData>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PropKey {
    World {
        index: i32,
        serial: u32,
        // A PVS re-entry can occur between rendered snapshots without a new serial.
        visible_since: i32,
    },
    Hero { slot: usize, hero: u32, pawn: i32 },
}

#[derive(Clone, Copy)]
pub(super) struct HeroOverride {
    pub(super) root: Entity,
    pub(super) ready_model: Option<u64>,
}

/// Rebuilt from the current frame. A pending root must stay hidden even if it
/// finishes spawning between Update and visibility propagation.
#[derive(Resource, Default)]
pub(crate) struct HeroOverrides(pub(super) [Option<HeroOverride>; crate::SLOT_COUNT]);

#[derive(Default)]
struct PropVisual {
    root: Option<Entity>,
    model_id: u64,
    used_glb: bool,
    translucent: bool,
    render_color: [u8; 4],
    mesh_group_mask: u64,
    part_entities: Vec<(Entity, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PropMatKey {
    model_id: u64,
    part_idx: usize,
    render_color: [u8; 4],
    translucent: bool,
}

#[derive(Default)]
struct WorldPropState {
    last_tick: Option<i32>,
    entities: HashMap<PropKey, PropVisual>,
    seen: HashSet<PropKey>,
    gltfs: HashMap<u64, Handle<Gltf>>,
    vpk_materials: HashMap<PropMatKey, Handle<StandardMaterial>>,
    vpk_actor_materials: HashMap<PropMatKey, Handle<GridActorMaterial>>,
}

#[derive(SystemParam)]
struct PropAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    actor_materials: ResMut<'w, Assets<GridActorMaterial>>,
    inv_bindposes: ResMut<'w, Assets<SkinnedMeshInverseBindposes>>,
}

pub(crate) fn register(app: &mut App) {
    app.init_resource::<VpkModelCache>()
        .init_resource::<HeroOverrides>()
        .add_systems(
            Update,
            update_world_props
                .after(director::read_feed)
                .before(super::actors::update_actors),
        );
}

fn standard_material_for_vpk_part(
    part: &DecodedVpkPart,
    render_color: [u8; 4],
    translucent: bool,
) -> StandardMaterial {
    let tint = [
        f32::from(render_color[0]) / 255.0,
        f32::from(render_color[1]) / 255.0,
        f32::from(render_color[2]) / 255.0,
        f32::from(render_color[3]) / 255.0,
    ];
    let r = (part.base_color_factor[0] * tint[0]).clamp(0.0, 1.0);
    let g = (part.base_color_factor[1] * tint[1]).clamp(0.0, 1.0);
    let b = (part.base_color_factor[2] * tint[2]).clamp(0.0, 1.0);
    let a = (part.base_color_factor[3] * tint[3]).clamp(0.0, 1.0);

    let alpha_mode = if translucent || tint[3] < 0.98 {
        AlphaMode::Blend
    } else {
        part.alpha_mode
    };
    let effective_alpha = if translucent && a > 0.85 { 0.45 } else { a };

    let emissive = part
        .emissive_factor
        .map(|e| LinearRgba::new(e[0] * tint[0], e[1] * tint[1], e[2] * tint[2], 1.0))
        .unwrap_or(LinearRgba::BLACK);

    StandardMaterial {
        base_color: Color::srgba(r, g, b, effective_alpha),
        base_color_texture: part.base_tex.clone(),
        emissive,
        emissive_texture: part.emissive_tex.clone(),
        alpha_mode,
        cull_mode: if matches!(alpha_mode, AlphaMode::Blend) {
            None
        } else {
            Some(bevy::render::render_resource::Face::Back)
        },
        double_sided: matches!(alpha_mode, AlphaMode::Blend),
        perceptual_roughness: 0.72,
        metallic: 0.08,
        ..default()
    }
}

pub(super) fn material_for_vpk_part(
    part: &DecodedVpkPart,
    render_color: [u8; 4],
    translucent: bool,
    materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    materials.add(standard_material_for_vpk_part(
        part,
        render_color,
        translucent,
    ))
}

#[allow(clippy::too_many_arguments)]
fn update_world_props(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    art: Res<ObjectiveArt>,
    mut vpk_cache: ResMut<VpkModelCache>,
    mut prop_assets: PropAssets,
    spawner: Res<SceneSpawner>,
    mut state: Local<WorldPropState>,
    mut overrides: ResMut<HeroOverrides>,
    mut roots: Query<
        (&mut Transform, Option<&SceneInstance>, Option<&SceneRoot>),
        With<DynamicWorldProp>,
    >,
    mut vis_q: Query<&mut Visibility, (With<Mesh3d>, Without<DynamicWorldProp>)>,
) {
    overrides.0.fill(None);
    vpk_cache.poll_decoded(
        &mut prop_assets.meshes,
        &mut prop_assets.images,
        &mut prop_assets.inv_bindposes,
        4,
    );

    let state = &mut *state;
    let timeline = &director.timeline;
    if timeline.last_tick < state.last_tick {
        for (_, visual) in state.entities.drain() {
            if let Some(root) = visual.root {
                commands.entity(root).despawn();
            }
        }
    }
    state.last_tick = timeline.last_tick;
    state.seen.clear();

    // Collect dynamic world props plus any active hero model overrides (e.g. Calico Cat Form, Baba Pigeon).
    let mut active_items: Vec<(
        PropKey,
        u64,
        Vec3,
        Quat,
        f32,
        [u8; 4],
        bool,
        u64,
    )> = Vec::new();

    for (prop, pos, rot, scale) in timeline.world_prop_poses() {
        active_items.push((
            PropKey::World {
                index: prop.entity_index,
                serial: prop.serial,
                visible_since: prop.visible_since,
            },
            prop.model,
            pos,
            rot,
            scale,
            prop.render_color,
            prop.translucent,
            prop.mesh_group_mask,
        ));
    }

    for (slot_idx, player) in timeline.shown.iter().enumerate() {
        let Some(player) = player else {
            continue;
        };
        if !player.alive() || player.hidden {
            continue;
        }
        let Some(override_model) = player.model_override else {
            continue;
        };
        // Interpolate position and yaw with `pose()` (same 60 FPS Hermite path as `actors.rs`
        // and `cameras.rs`) so transform forms (Calico Cat, Silver Wolf, etc.) glide smoothly
        // instead of snapping at raw network tick cadence.
        let (pos, body_yaw) = match crate::match_state::pose::pose(timeline, slot_idx) {
            Some(p) => (p.position, p.body_yaw),
            None => (world(player.position), player.body_yaw),
        };
        // GLB overrides use VRF axes (facing +Z, requiring model_rotation); VPK RenderModel
        // hero overrides already face +X in `R_S2G` space, so they rotate directly by `body_yaw`.
        let rot = if art.model_path(override_model).is_some() {
            model_rotation([0.0, body_yaw, 0.0])
        } else {
            Quat::from_rotation_y(body_yaw.to_radians())
        };
        active_items.push((
            PropKey::Hero {
                slot: slot_idx,
                hero: player.hero,
                pawn: player.pawn_index,
            },
            override_model,
            pos,
            rot,
            player.scale,
            [255, 255, 255, 255],
            false,
            u64::MAX,
        ));
    }

    let range = (!director.focus).then(|| {
        let mut r = VisibilityRange::abrupt(0.0, director.preview_distance + 4.0);
        r.use_aabb = true;
        r
    });

    let vpk_materials = &mut state.vpk_materials;
    let vpk_actor_materials = &mut state.vpk_actor_materials;
    let gltfs_cache = &mut state.gltfs;
    let entities = &mut state.entities;
    let seen = &mut state.seen;
    let grid_fog = fog_range_for(director.preview_distance);

    for (key, model_id, pos, rot, scale, render_color, translucent, mesh_group_mask) in active_items
    {
        if !seen.insert(key) {
            continue;
        }
        let glb_path = art.model_path(model_id);
        let use_glb = glb_path.is_some();

        let visual = entities.entry(key).or_default();
        if visual.root.is_some()
            && (visual.model_id != model_id
                || visual.used_glb != use_glb
                || (!use_glb
                    && (visual.translucent != translucent
                        || visual.render_color != render_color)))
        {
            if let Some(root) = visual.root.take() {
                commands.entity(root).despawn();
            }
            visual.part_entities.clear();
        }

        let is_override = matches!(key, PropKey::Hero { .. });
        let initial_visibility = if is_override {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let mut ready = false;
        if let Some(path) = glb_path {
            let pose = Transform::from_translation(pos)
                .with_rotation(rot)
                .with_scale(Vec3::splat(SCALE * SOURCE_INCHES_PER_METER * scale));
            let handle = gltfs_cache
                .entry(model_id)
                .or_insert_with(|| assets.load(path.to_owned()))
                .clone();
            if let Some(gltf) = gltfs.get(handle.id())
                && let Some(scene) = gltf.scenes.first()
                && assets.is_loaded_with_dependencies(handle.id())
            {
                let root = *visual.root.get_or_insert_with(|| {
                    visual.model_id = model_id;
                    visual.used_glb = true;
                    visual.mesh_group_mask = mesh_group_mask;
                    commands
                        .spawn((DynamicWorldProp, SceneRoot(scene.clone()), pose, initial_visibility))
                        .id()
                });
                if let Ok((mut tf, instance, scene_root)) = roots.get_mut(root) {
                    tf.set_if_neq(pose);
                    if is_override && scene_root.is_none_or(|old| old.0.id() != scene.id()) {
                        // A reloaded GLB can point at a different scene for the same model.
                        commands.entity(root).despawn();
                        visual.root = None;
                    } else if is_override && let Some(instance) = instance {
                        ready = spawner.instance_is_ready(**instance)
                            && spawner.iter_instance_entities(**instance).any(|e| {
                                vis_q.get(e).is_ok_and(|v| *v != Visibility::Hidden)
                            });
                    }
                }
            }
        } else if let Some(decoded) = vpk_cache.get_or_queue(model_id) {
            // RenderModel vertices are in Source inches; SCALE (0.01) converts inches -> Bevy meters.
            let pose = Transform::from_translation(pos)
                .with_rotation(rot)
                .with_scale(Vec3::splat(SCALE * scale));
            if visual.root.is_none() {
                let hero_slot = match key {
                    PropKey::Hero { slot, .. } => Some(slot),
                    PropKey::World { .. } => None,
                };
                let skinned_skel = (!director.focus)
                    .then_some(hero_slot)
                    .flatten()
                    .and_then(|slot| {
                        let skel = decoded.skeleton.as_ref()?;
                        decoded
                            .parts
                            .iter()
                            .any(|p| p.has_skinning)
                            .then_some((slot, Arc::clone(skel)))
                    });
                let root = if let Some((slot, ref skel)) = skinned_skel {
                    commands
                        .spawn((
                            DynamicWorldProp,
                            pose,
                            initial_visibility,
                            VpkSkinnedOverride {
                                slot,
                                skeleton: Arc::clone(skel),
                            },
                            Ag2RigBinding::for_vpk_skeleton(skel),
                        ))
                        .id()
                } else {
                    commands
                        .spawn((DynamicWorldProp, pose, initial_visibility))
                        .id()
                };
                let mut part_entities = Vec::with_capacity(decoded.parts.len());
                commands.entity(root).with_children(|parent| {
                    for (part_idx, part) in decoded.parts.iter().enumerate() {
                        let mat_key = PropMatKey {
                            model_id,
                            part_idx,
                            render_color,
                            translucent,
                        };
                        let visible = (part.mesh_group_mask & mesh_group_mask) != 0;
                        ready |= visible;
                        let child_vis = if visible {
                            Visibility::Inherited
                        } else {
                            Visibility::Hidden
                        };
                        if let Some((_, ref skel)) = skinned_skel {
                            if vpk_actor_materials.len() > 256 {
                                vpk_actor_materials.clear();
                            }
                            let mat_handle = vpk_actor_materials
                                .entry(mat_key)
                                .or_insert_with(|| {
                                    let std_mat = standard_material_for_vpk_part(
                                        part,
                                        render_color,
                                        translucent,
                                    );
                                    prop_assets
                                        .actor_materials
                                        .add(GridActorMaterial::from_standard(&std_mat, grid_fog))
                                })
                                .clone();
                            let mut child = parent.spawn((
                                Mesh3d(part.mesh.clone()),
                                MeshMaterial3d(mat_handle),
                                child_vis,
                            ));
                            if part.has_skinning {
                                let bone_count = skel.bone_names_lower.len();
                                child.insert(Ag2DirectSkin {
                                    root,
                                    inverse_bindposes: skel.inverse_bindposes.clone(),
                                    joint_nodes: (1..=bone_count).map(Some).collect(),
                                    cached_skin_mats: vec![Mat4::IDENTITY; bone_count],
                                    cached_version: 0,
                                    has_missing_joint: false,
                                });
                            } else {
                                child.insert(Ag2DirectNode { root, node_idx: 0 });
                            }
                            if let Some(r) = &range {
                                child.insert(r.clone());
                            }
                            part_entities.push((child.id(), part.mesh_group_mask));
                        } else {
                            if vpk_materials.len() > 256 {
                                vpk_materials.clear();
                            }
                            let mat_handle = vpk_materials
                                .entry(mat_key)
                                .or_insert_with(|| {
                                    material_for_vpk_part(
                                        part,
                                        render_color,
                                        translucent,
                                        &mut prop_assets.materials,
                                    )
                                })
                                .clone();
                            let mut child = parent.spawn((
                                Mesh3d(part.mesh.clone()),
                                MeshMaterial3d(mat_handle),
                                child_vis,
                            ));
                            if let Some(r) = &range {
                                child.insert(r.clone());
                            }
                            part_entities.push((child.id(), part.mesh_group_mask));
                        }
                    }
                });
                visual.root = Some(root);
                visual.model_id = model_id;
                visual.used_glb = false;
                visual.translucent = translucent;
                visual.render_color = render_color;
                visual.mesh_group_mask = mesh_group_mask;
                visual.part_entities = part_entities;
            } else {
                if let Some(root) = visual.root
                    && let Ok((mut tf, _, _)) = roots.get_mut(root)
                {
                    tf.set_if_neq(pose);
                }
                if visual.mesh_group_mask != mesh_group_mask {
                    visual.mesh_group_mask = mesh_group_mask;
                    for &(child, part_mask) in &visual.part_entities {
                        if let Ok(mut vis) = vis_q.get_mut(child) {
                            let target = if (part_mask & mesh_group_mask) != 0 {
                                Visibility::Inherited
                            } else {
                                Visibility::Hidden
                            };
                            vis.set_if_neq(target);
                        }
                    }
                }
                if is_override {
                    ready = visual.part_entities.iter().any(|&(child, mask)| {
                        mask & mesh_group_mask != 0
                            && vis_q.get(child).is_ok_and(|v| *v != Visibility::Hidden)
                    });
                }
            }
        }
        if let PropKey::Hero { slot, .. } = key
            && let Some(root) = visual.root
        {
            overrides.0[slot] = Some(HeroOverride {
                root,
                ready_model: (ready && visual.model_id == model_id).then_some(model_id),
            });
        }
    }

    entities.retain(|key, visual| {
        if seen.contains(key) {
            return true;
        }
        if let Some(root) = visual.root {
            commands.entity(root).despawn();
        }
        false
    });
}
