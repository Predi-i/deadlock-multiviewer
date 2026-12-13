use crate::grid_material::{GridActorMaterial, GridUnitMaterial, fog_range_for};
use bevy::{
    animation::{
        AnimationClip, AnimationEntityMut, AnimationTargetId, graph::AnimationNodeIndex,
    },
    asset::RenderAssetUsages,
    camera::visibility::VisibilityRange,
    gltf::{Gltf, GltfAssetLabel},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    prelude::*,
    render::storage::ShaderStorageBuffer,
};
use std::collections::{HashMap, HashSet};

pub(super) const BAKED_FRAMES: usize = 16;
const BREAKABLE_CELL_SIZE: f32 = 32.0;

#[derive(Clone)]
pub(super) struct BakedStaticPart {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    material: Handle<GridActorMaterial>,
}

pub(super) struct BakedBreakableModel {
    parts: Vec<BakedStaticPart>,
}

pub(super) enum BakedUnitPart {
    Skinned {
        mesh: Handle<Mesh>,
        idle_frames: Vec<Handle<GridUnitMaterial>>,
        phase2_frames: Vec<Handle<GridUnitMaterial>>,
        walk_frames: Vec<Handle<GridUnitMaterial>>,
        mesh_group_mask: u64,
    },
    Static {
        mesh: Handle<Mesh>,
        material: Handle<GridActorMaterial>,
        local: Transform,
        mesh_group_mask: u64,
    },
}

pub(super) struct BakedUnitModel {
    pub(super) parts: Vec<BakedUnitPart>,
    pub(super) idle_duration: f32,
    pub(super) phase2_duration: f32,
    pub(super) walk_duration: f32,
}

pub(super) enum BakedGridModel {
    Breakable(BakedBreakableModel),
    Unit(BakedUnitModel),
}

struct SceneNode {
    parent: Option<usize>,
    bind: Transform,
    target_id: Option<AnimationTargetId>,
}

fn find_clip(gltf: &Gltf, names: &[&str]) -> Option<Handle<AnimationClip>> {
    names
        .iter()
        .find_map(|&candidate| {
            gltf.named_animations.get(candidate).or_else(|| {
                gltf.named_animations
                    .iter()
                    .filter(|(name, _)| name.rsplit('/').next() == Some(candidate))
                    .min_by(|(a, _), (b, _)| a.cmp(b))
                    .map(|(_, clip)| clip)
            })
        })
        .cloned()
}

fn compute_globals(locals: &[Transform], parents: &[Option<usize>]) -> Vec<Mat4> {
    let mut globals = vec![None; locals.len()];
    fn resolve(
        idx: usize,
        locals: &[Transform],
        parents: &[Option<usize>],
        globals: &mut [Option<Mat4>],
    ) -> Mat4 {
        if let Some(m) = globals[idx] {
            return m;
        }
        let local = locals[idx].to_matrix();
        let m = match parents[idx] {
            Some(p) => resolve(p, locals, parents, globals) * local,
            None => local,
        };
        globals[idx] = Some(m);
        m
    }
    for i in 0..locals.len() {
        resolve(i, locals, parents, &mut globals);
    }
    globals.into_iter().map(|m| m.unwrap_or(Mat4::IDENTITY)).collect()
}

fn scene_entities(scene: &Scene) -> impl Iterator<Item = EntityRef<'_>> {
    scene
        .world
        .archetypes()
        .iter()
        .flat_map(|arch| arch.entities())
        .map(|ae| scene.world.entity(ae.id()))
}

fn sample_clip_globals(
    nodes: &[SceneNode],
    clip: Option<&AnimationClip>,
    frame_count: usize,
) -> Vec<Vec<Mat4>> {
    let parents: Vec<Option<usize>> = nodes.iter().map(|n| n.parent).collect();
    let Some(clip) = clip.filter(|_| frame_count > 1) else {
        let locals: Vec<Transform> = nodes.iter().map(|n| n.bind).collect();
        return vec![compute_globals(&locals, &parents)];
    };

    let mut scratch = World::new();
    let dummy = scratch.spawn(Transform::default()).id();
    let mut query = scratch.query::<AnimationEntityMut>();
    let duration = clip.duration();

    let mut frames = Vec::with_capacity(frame_count);
    for f in 0..frame_count {
        let t = duration * (f as f32 / frame_count as f32);
        let mut locals = Vec::with_capacity(nodes.len());
        for node in nodes {
            let mut tf = node.bind;
            if let Some(target_id) = node.target_id
                && let Some(curves) = clip.curves_for_target(target_id)
            {
                *scratch.get_mut::<Transform>(dummy).unwrap() = tf;
                for curve in curves {
                    let mut eval = curve.0.create_evaluator();
                    if curve
                        .0
                        .apply(&mut *eval, t, 1.0, AnimationNodeIndex::default())
                        .is_ok()
                        && let Ok(entity_mut) = query.get_mut(&mut scratch, dummy)
                    {
                        let _ = eval.commit(entity_mut);
                    }
                }
                tf = *scratch.get::<Transform>(dummy).unwrap();
            }
            locals.push(tf);
        }
        frames.push(compute_globals(&locals, &parents));
    }
    frames
}

fn extract_node_graph(scene: &Scene) -> (Vec<SceneNode>, HashMap<Entity, usize>) {
    let mut entities = Vec::new();
    let mut index_by_entity = HashMap::new();
    for er in scene_entities(scene) {
        let idx = entities.len();
        index_by_entity.insert(er.id(), idx);
        entities.push(er.id());
    }
    let nodes = entities
        .into_iter()
        .map(|entity| {
            let er = scene.world.entity(entity);
            let parent = er
                .get::<ChildOf>()
                .and_then(|c| index_by_entity.get(&c.parent()).copied());
            let bind = er.get::<Transform>().copied().unwrap_or_default();
            let target_id = er.get::<AnimationTargetId>().copied();
            SceneNode {
                parent,
                bind,
                target_id,
            }
        })
        .collect();
    (nodes, index_by_entity)
}

fn mat4s_to_bytes(mats: &[Mat4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(mats.len() * 64);
    for m in mats {
        for f in m.to_cols_array() {
            bytes.extend_from_slice(&f.to_le_bytes());
        }
    }
    bytes
}

fn extract_static_part(
    mesh: &Mesh,
    material: Handle<GridActorMaterial>,
    node_mat: Mat4,
    skin_mats: Option<&[Mat4]>,
) -> Option<BakedStaticPart> {
    let Some(VertexAttributeValues::Float32x3(raw_pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let raw_norm = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(n)) if n.len() == raw_pos.len() => Some(n.as_slice()),
        _ => None,
    };
    let raw_uv = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(uv)) if uv.len() == raw_pos.len() => Some(uv.as_slice()),
        _ => None,
    };

    let joints_u16: Option<Vec<[u16; 4]>> = if skin_mats.is_some() {
        match mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX) {
            Some(VertexAttributeValues::Uint16x4(v)) => Some(v.clone()),
            Some(VertexAttributeValues::Uint8x4(v)) => {
                Some(v.iter().map(|j| j.map(|x| x as u16)).collect())
            }
            _ => None,
        }
    } else {
        None
    };
    let weights_f32 = if joints_u16.is_some() {
        match mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT) {
            Some(VertexAttributeValues::Float32x4(v)) => Some(v.as_slice()),
            _ => None,
        }
    } else {
        None
    };

    let mut positions = Vec::with_capacity(raw_pos.len());
    let mut normals = Vec::with_capacity(raw_pos.len());
    let mut uvs = Vec::with_capacity(raw_pos.len());

    let node_norm = Mat3::from_mat4(node_mat);
    for i in 0..raw_pos.len() {
        let p = Vec3::from_array(raw_pos[i]);
        let n = raw_norm.map_or(Vec3::Y, |arr| Vec3::from_array(arr[i]));
        let (wp, wn) = if let (Some(sm), Some(j_arr), Some(w_arr)) =
            (skin_mats, joints_u16.as_deref(), weights_f32)
        {
            let j = j_arr[i];
            let w = w_arr[i];
            let mut m = Mat4::ZERO;
            for k in 0..4 {
                if w[k] != 0.0
                    && let Some(&jm) = sm.get(j[k] as usize)
                {
                    m += jm * w[k];
                }
            }
            if m == Mat4::ZERO {
                m = node_mat;
            }
            (
                m.transform_point3(p),
                Mat3::from_mat4(m).mul_vec3(n).normalize_or(Vec3::Y),
            )
        } else {
            (
                node_mat.transform_point3(p),
                node_norm.mul_vec3(n).normalize_or(Vec3::Y),
            )
        };
        positions.push(wp.to_array());
        normals.push(wn.to_array());
        uvs.push(raw_uv.map_or([0.0, 0.0], |arr| arr[i]));
    }

    let indices: Vec<u32> = match mesh.indices() {
        Some(Indices::U16(v)) => v.iter().map(|&x| x as u32).collect(),
        Some(Indices::U32(v)) => v.clone(),
        None => (0..positions.len() as u32).collect(),
    };

    let (positions, normals, uvs, indices) =
        simplify_breakable_part(positions, normals, uvs, indices);

    Some(BakedStaticPart {
        positions,
        normals,
        uvs,
        indices,
        material,
    })
}

/// Simplifies each breakable prototype (crates, vases, statues) once at bake time before it is
/// stamped across hundreds of world instances into `BreakableChunks`, cutting `vb(32B)` by ~5-6x
/// while preserving silhouettes and UV seams on Grid tiles.
fn simplify_breakable_part(
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    const MIN_TRIS: usize = 160;
    let tris = indices.len() / 3;
    let vcount = positions.len();
    if tris <= MIN_TRIS || vcount == 0 || normals.len() != vcount || uvs.len() != vcount {
        return (positions, normals, uvs, indices);
    }
    let target_tris = (tris * 20 / 100).max(120);
    let pos_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(
            positions.as_ptr().cast::<u8>(),
            positions.len() * std::mem::size_of::<[f32; 3]>(),
        )
    };
    let Ok(adapter) = meshopt::VertexDataAdapter::new(pos_bytes, 12, 0) else {
        return (positions, normals, uvs, indices);
    };
    let mut attrs = Vec::with_capacity(vcount * 2);
    for uv in &uvs {
        attrs.extend_from_slice(uv);
    }
    let locks = vec![false; vcount];
    let simplified = meshopt::simplify_with_attributes_and_locks(
        &indices,
        &adapter,
        &attrs,
        &[0.5, 0.5],
        8,
        &locks,
        target_tris * 3,
        0.025,
        meshopt::SimplifyOptions::LockBorder,
        None,
    );
    if simplified.len() < 3 || simplified.len() * 10 >= indices.len() * 9 {
        return (positions, normals, uvs, indices);
    }
    let mut old_to_new = vec![u32::MAX; vcount];
    let mut new_pos = Vec::with_capacity(vcount / 3);
    let mut new_norm = Vec::with_capacity(vcount / 3);
    let mut new_uv = Vec::with_capacity(vcount / 3);
    let mut new_idx = Vec::with_capacity(simplified.len());
    for &old_i in &simplified {
        let oi = old_i as usize;
        let mapped = if old_to_new[oi] == u32::MAX {
            let ni = new_pos.len() as u32;
            old_to_new[oi] = ni;
            new_pos.push(positions[oi]);
            new_norm.push(normals[oi]);
            new_uv.push(uvs[oi]);
            ni
        } else {
            old_to_new[oi]
        };
        new_idx.push(mapped);
    }
    (new_pos, new_norm, new_uv, new_idx)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bake_gltf(
    gltf: &Gltf,
    is_breakable: bool,
    mesh_group_masks: &HashMap<AssetId<Mesh>, u64>,
    scenes: &Assets<Scene>,
    clips: &Assets<AnimationClip>,
    inv_bindposes: &Assets<SkinnedMeshInverseBindposes>,
    meshes: &Assets<Mesh>,
    std_materials: &Assets<StandardMaterial>,
    actor_materials: &mut Assets<GridActorMaterial>,
    unit_materials: &mut Assets<GridUnitMaterial>,
    buffers: &mut Assets<ShaderStorageBuffer>,
    preview_distance: f32,
) -> Option<BakedGridModel> {
    let scene = scenes.get(gltf.scenes.first()?)?;
    let (nodes, index_by_entity) = extract_node_graph(scene);
    let fog_range = fog_range_for(preview_distance);

    let mut actor_cache: HashMap<AssetId<StandardMaterial>, Handle<GridActorMaterial>> =
        HashMap::new();
    let get_actor_mat = |handle: &Handle<StandardMaterial>,
                         cache: &mut HashMap<AssetId<StandardMaterial>, Handle<GridActorMaterial>>,
                         std_materials: &Assets<StandardMaterial>,
                         actor_materials: &mut Assets<GridActorMaterial>|
     -> Option<Handle<GridActorMaterial>> {
        if let Some(h) = cache.get(&handle.id()) {
            return Some(h.clone());
        }
        let std_mat = std_materials.get(handle)?;
        let h = actor_materials.add(GridActorMaterial::from_standard(std_mat, fog_range));
        cache.insert(handle.id(), h.clone());
        Some(h)
    };

    if is_breakable {
        let parents: Vec<Option<usize>> = nodes.iter().map(|n| n.parent).collect();
        let locals: Vec<Transform> = nodes.iter().map(|n| n.bind).collect();
        let globals = compute_globals(&locals, &parents);
        let mut parts = Vec::new();
        for er in scene_entities(scene) {
            let Some(mesh_3d) = er.get::<Mesh3d>() else {
                continue;
            };
            let Some(std_handle) = er.get::<MeshMaterial3d<StandardMaterial>>() else {
                continue;
            };
            let Some(mesh) = meshes.get(&mesh_3d.0) else {
                continue;
            };
            let Some(mat) = get_actor_mat(
                &std_handle.0,
                &mut actor_cache,
                std_materials,
                actor_materials,
            ) else {
                continue;
            };
            let node_idx = index_by_entity.get(&er.id()).copied().unwrap_or(0);
            let skin_mats = er.get::<SkinnedMesh>().and_then(|skin| {
                let ibp = inv_bindposes.get(&skin.inverse_bindposes)?;
                Some(
                    skin.joints
                        .iter()
                        .enumerate()
                        .map(|(j, je)| {
                            let jg = index_by_entity
                                .get(je)
                                .and_then(|&idx| globals.get(idx))
                                .copied()
                                .unwrap_or(Mat4::IDENTITY);
                            jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY)
                        })
                        .collect::<Vec<_>>(),
                )
            });
            if let Some(part) =
                extract_static_part(mesh, mat, globals[node_idx], skin_mats.as_deref())
            {
                parts.push(part);
            }
        }
        return Some(BakedGridModel::Breakable(BakedBreakableModel { parts }));
    }

    let idle_handle = find_clip(
        gltf,
        &[
            "primary_idle_no_target",
            "idle_no_target",
            "primary_idle",
            "boss_tier1_stand_idle",
            "unshielded_idle",
            "patron_sapphire_phase1_idle",
            "turret_idle",
            "idle",
            "idle_01",
            "stand_idle",
            "bookmoth_idle",
            "underhand_hover_idle",
            "chinatown_bell_tower_sign_02_idle",
        ],
    );
    let phase2_handle = find_clip(
        gltf,
        &[
            "patron_sapphire_phase2_idle",
            "phase_two_idle",
            "transformed_idle",
        ],
    );
    let walk_handle = find_clip(
        gltf,
        &[
            "no_target_run_n",
            "run_n",
            "has_target_run_n",
            "primary_run_n",
            "walk_n",
        ],
    );

    let idle_clip = idle_handle.as_ref().and_then(|h| clips.get(h));
    let phase2_clip = phase2_handle
        .as_ref()
        .filter(|h| Some(*h) != idle_handle.as_ref())
        .and_then(|h| clips.get(h));
    let walk_clip = walk_handle
        .as_ref()
        .filter(|h| Some(*h) != idle_handle.as_ref())
        .and_then(|h| clips.get(h));

    let idle_dur = idle_clip.map_or(0.0, |c| c.duration());
    let phase2_dur = phase2_clip.map_or(idle_dur, |c| c.duration());
    let walk_dur = walk_clip.map_or(idle_dur, |c| c.duration());
    let idle_count = if idle_dur > 0.01 { BAKED_FRAMES } else { 1 };
    let phase2_count = if phase2_clip.is_some() && phase2_dur > 0.01 {
        BAKED_FRAMES
    } else {
        0
    };
    let walk_count = if walk_clip.is_some() && walk_dur > 0.01 {
        BAKED_FRAMES
    } else {
        0
    };

    let idle_globals = sample_clip_globals(&nodes, idle_clip, idle_count);
    let phase2_globals = if phase2_count > 0 {
        sample_clip_globals(&nodes, phase2_clip, phase2_count)
    } else {
        Vec::new()
    };
    let walk_globals = if walk_count > 0 {
        sample_clip_globals(&nodes, walk_clip, walk_count)
    } else {
        Vec::new()
    };

    // Pack all joint matrices for all skinned parts of this glTF into one storage buffer.
    struct PendingSkinnedPart {
        mesh: Handle<Mesh>,
        std_mat: StandardMaterial,
        idle_offset: u32,
        phase2_offset: Option<u32>,
        walk_offset: Option<u32>,
        joint_count: u32,
        mesh_group_mask: u64,
    }
    let mut all_mats: Vec<Mat4> = Vec::new();
    let mut pending_skinned = Vec::new();
    let mut static_parts = Vec::new();

    for er in scene_entities(scene) {
        let Some(mesh_3d) = er.get::<Mesh3d>() else {
            continue;
        };
        let Some(std_handle) = er.get::<MeshMaterial3d<StandardMaterial>>() else {
            continue;
        };
        let Some(std_mat) = std_materials.get(&std_handle.0) else {
            continue;
        };
        let mesh_group_mask = mesh_group_masks
            .get(&mesh_3d.0.id())
            .copied()
            .unwrap_or(u64::MAX);
        if let Some(skin) = er.get::<SkinnedMesh>()
            && let Some(ibp) = inv_bindposes.get(&skin.inverse_bindposes)
            && !skin.joints.is_empty()
        {
            let joint_count = skin.joints.len() as u32;
            let idle_offset = all_mats.len() as u32;
            for frame in &idle_globals {
                for (j, je) in skin.joints.iter().enumerate() {
                    let jg = index_by_entity
                        .get(je)
                        .and_then(|&idx| frame.get(idx))
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    all_mats.push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
                }
            }
            let phase2_offset = if !phase2_globals.is_empty() {
                let off = all_mats.len() as u32;
                for frame in &phase2_globals {
                    for (j, je) in skin.joints.iter().enumerate() {
                        let jg = index_by_entity
                            .get(je)
                            .and_then(|&idx| frame.get(idx))
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        all_mats.push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
                    }
                }
                Some(off)
            } else {
                None
            };
            let walk_offset = if !walk_globals.is_empty() {
                let off = all_mats.len() as u32;
                for frame in &walk_globals {
                    for (j, je) in skin.joints.iter().enumerate() {
                        let jg = index_by_entity
                            .get(je)
                            .and_then(|&idx| frame.get(idx))
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        all_mats.push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
                    }
                }
                Some(off)
            } else {
                None
            };
            pending_skinned.push(PendingSkinnedPart {
                mesh: mesh_3d.0.clone(),
                std_mat: std_mat.clone(),
                idle_offset,
                phase2_offset,
                walk_offset,
                joint_count,
                mesh_group_mask,
            });
        } else {
            let node_idx = index_by_entity.get(&er.id()).copied().unwrap_or(0);
            let local = Transform::from_matrix(idle_globals[0][node_idx]);
            if let Some(mat) = get_actor_mat(
                &std_handle.0,
                &mut actor_cache,
                std_materials,
                actor_materials,
            ) {
                static_parts.push(BakedUnitPart::Static {
                    mesh: mesh_3d.0.clone(),
                    material: mat,
                    local,
                    mesh_group_mask,
                });
            }
        }
    }

    let mut parts = Vec::with_capacity(pending_skinned.len() + static_parts.len());
    if !pending_skinned.is_empty() {
        let storage_handle = buffers.add(ShaderStorageBuffer::new(
            &mat4s_to_bytes(&all_mats),
            RenderAssetUsages::RENDER_WORLD,
        ));
        for pending in pending_skinned {
            let mut idle_frames = Vec::with_capacity(idle_globals.len());
            for f in 0..idle_globals.len() {
                let off = pending.idle_offset + f as u32 * pending.joint_count;
                idle_frames.push(unit_materials.add(GridUnitMaterial::from_standard(
                    &pending.std_mat,
                    fog_range,
                    storage_handle.clone(),
                    off,
                )));
            }
            let phase2_frames = if let Some(p2_off) = pending.phase2_offset {
                let mut pf = Vec::with_capacity(phase2_globals.len());
                for f in 0..phase2_globals.len() {
                    let off = p2_off + f as u32 * pending.joint_count;
                    pf.push(unit_materials.add(GridUnitMaterial::from_standard(
                        &pending.std_mat,
                        fog_range,
                        storage_handle.clone(),
                        off,
                    )));
                }
                pf
            } else {
                Vec::new()
            };
            let walk_frames = if let Some(walk_off) = pending.walk_offset {
                let mut wf = Vec::with_capacity(walk_globals.len());
                for f in 0..walk_globals.len() {
                    let off = walk_off + f as u32 * pending.joint_count;
                    wf.push(unit_materials.add(GridUnitMaterial::from_standard(
                        &pending.std_mat,
                        fog_range,
                        storage_handle.clone(),
                        off,
                    )));
                }
                wf
            } else {
                Vec::new()
            };
            parts.push(BakedUnitPart::Skinned {
                mesh: pending.mesh,
                idle_frames,
                phase2_frames,
                walk_frames,
                mesh_group_mask: pending.mesh_group_mask,
            });
        }
    }
    parts.extend(static_parts);

    let _ = GltfAssetLabel::Scene(0);
    Some(BakedGridModel::Unit(BakedUnitModel {
        parts,
        idle_duration: idle_dur,
        phase2_duration: phase2_dur,
        walk_duration: walk_dur,
    }))
}

#[derive(Clone, PartialEq)]
struct BreakableEntry {
    cell: (i32, i32),
    model_id: u64,
    model_asset: AssetId<Gltf>,
    pose: Transform,
}

fn pose_close(a: &Transform, b: &Transform) -> bool {
    a.translation.distance_squared(b.translation) < 1e-6
        && a.rotation.dot(b.rotation).abs() > 0.99999
        && a.scale.distance_squared(b.scale) < 1e-6
}

fn cell_for(pos: Vec3) -> (i32, i32) {
    (
        (pos.x / BREAKABLE_CELL_SIZE).floor() as i32,
        (pos.z / BREAKABLE_CELL_SIZE).floor() as i32,
    )
}

#[derive(Default)]
pub(super) struct BreakableChunks {
    entries: HashMap<(i32, u32), BreakableEntry>,
    seen: HashSet<(i32, u32)>,
    dirty_cells: HashSet<(i32, i32)>,
    cell_entities: HashMap<(i32, i32), Vec<Entity>>,
}

impl BreakableChunks {
    pub(super) fn clear(&mut self, commands: &mut Commands) {
        self.entries.clear();
        self.seen.clear();
        self.dirty_cells.clear();
        for (_, ents) in self.cell_entities.drain() {
            for e in ents {
                commands.entity(e).despawn();
            }
        }
    }

    pub(super) fn begin_frame(&mut self) {
        self.seen.clear();
    }

    pub(super) fn upsert(
        &mut self,
        key: (i32, u32),
        model_id: u64,
        model_asset: AssetId<Gltf>,
        pose: Transform,
    ) {
        self.seen.insert(key);
        let cell = cell_for(pose.translation);
        if let Some(prev) = self.entries.get_mut(&key) {
            if prev.model_id == model_id
                && prev.model_asset == model_asset
                && prev.cell == cell
                && pose_close(&prev.pose, &pose)
            {
                return;
            }
            if prev.cell != cell {
                self.dirty_cells.insert(prev.cell);
            }
            prev.cell = cell;
            prev.model_id = model_id;
            prev.model_asset = model_asset;
            prev.pose = pose;
        } else {
            self.entries.insert(
                key,
                BreakableEntry {
                    cell,
                    model_id,
                    model_asset,
                    pose,
                },
            );
        }
        self.dirty_cells.insert(cell);
    }

    pub(super) fn finish_frame(
        &mut self,
        commands: &mut Commands,
        baked_models: &HashMap<(AssetId<Gltf>, bool), Option<BakedGridModel>>,
        meshes: &mut Assets<Mesh>,
        preview_distance: f32,
    ) {
        let mut stale_cells = Vec::new();
        self.entries.retain(|key, entry| {
            if self.seen.contains(key) {
                return true;
            }
            stale_cells.push(entry.cell);
            false
        });
        for cell in stale_cells {
            self.dirty_cells.insert(cell);
        }

        if self.dirty_cells.is_empty() {
            return;
        }

        let dirty: Vec<(i32, i32)> = self.dirty_cells.drain().collect();
        let dirty_set: HashSet<(i32, i32)> = dirty.iter().copied().collect();

        // Collect entries per dirty cell.
        let mut by_cell: HashMap<(i32, i32), Vec<&BreakableEntry>> = HashMap::new();
        for entry in self.entries.values() {
            if dirty_set.contains(&entry.cell) {
                by_cell.entry(entry.cell).or_default().push(entry);
            }
        }

        for cell in dirty {
            if let Some(old_ents) = self.cell_entities.remove(&cell) {
                for e in old_ents {
                    commands.entity(e).despawn();
                }
            }
            let Some(cell_entries) = by_cell.get(&cell) else {
                continue;
            };

            let mut by_mat: HashMap<
                AssetId<GridActorMaterial>,
                (Handle<GridActorMaterial>, Vec<&BreakableEntry>, usize),
            > = HashMap::new();
            for &entry in cell_entries {
                let Some(Some(BakedGridModel::Breakable(model))) =
                    baked_models.get(&(entry.model_asset, true))
                else {
                    continue;
                };
                for (part_idx, part) in model.parts.iter().enumerate() {
                    let bucket = by_mat
                        .entry(part.material.id())
                        .or_insert_with(|| (part.material.clone(), Vec::new(), part_idx));
                    let _ = part_idx;
                    bucket.1.push(entry);
                }
            }

            let mut spawned = Vec::new();
            for (mat_id, (mat_handle, _entries, _)) in by_mat {
                let mut positions: Vec<[f32; 3]> = Vec::new();
                let mut normals: Vec<[f32; 3]> = Vec::new();
                let mut uvs: Vec<[f32; 2]> = Vec::new();
                let mut indices: Vec<u32> = Vec::new();

                for &entry in cell_entries {
                    let Some(Some(BakedGridModel::Breakable(model))) =
                        baked_models.get(&(entry.model_asset, true))
                    else {
                        continue;
                    };
                    let world_mtx = entry.pose.to_matrix();
                    let norm_mtx = Mat3::from_mat4(world_mtx);
                    for part in &model.parts {
                        if part.material.id() != mat_id {
                            continue;
                        }
                        let base = positions.len() as u32;
                        for (&p, (&n, &uv)) in part
                            .positions
                            .iter()
                            .zip(part.normals.iter().zip(part.uvs.iter()))
                        {
                            positions.push(world_mtx.transform_point3(Vec3::from_array(p)).to_array());
                            normals.push(
                                norm_mtx
                                    .mul_vec3(Vec3::from_array(n))
                                    .normalize_or(Vec3::Y)
                                    .to_array(),
                            );
                            uvs.push(uv);
                        }
                        indices.extend(part.indices.iter().map(|&idx| base + idx));
                    }
                }

                if positions.is_empty() || indices.is_empty() {
                    continue;
                }
                let mut mesh = Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::RENDER_WORLD,
                );
                let use_u16 = positions.len() <= u16::MAX as usize;
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
                mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
                if use_u16 {
                    mesh.insert_indices(Indices::U16(
                        indices.into_iter().map(|i| i as u16).collect(),
                    ));
                } else {
                    mesh.insert_indices(Indices::U32(indices));
                }
                let mut range = VisibilityRange::abrupt(0.0, preview_distance + 12.0);
                range.use_aabb = true;
                let e = commands
                    .spawn((
                        super::objectives::WorldModel,
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(mat_handle),
                        Transform::IDENTITY,
                        range,
                    ))
                    .id();
                spawned.push(e);
            }
            if !spawned.is_empty() {
                self.cell_entities.insert(cell, spawned);
            }
        }
    }
}
