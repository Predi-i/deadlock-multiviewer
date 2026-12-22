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
    colors: Option<Vec<[f32; 4]>>,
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

    // Bevy imports glTF RGB/RGBA (UNORM8, UNORM16, or FLOAT) as linear
    // Float32x4. Preserve all channels, including authored mask/blend alpha.
    // Implicit white and an explicitly all-white attribute need no buffer.
    let colors = match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(v)) if v.len() == positions.len()
            && v.iter().any(|rgba| *rgba != [1.; 4]) => Some(v.clone()),
        _ => None,
    };
    let (positions, normals, uvs, colors, indices) =
        simplify_breakable_part(positions, normals, uvs, colors, indices);

    Some(BakedStaticPart {
        positions,
        normals,
        uvs,
        colors,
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
    colors: Option<Vec<[f32; 4]>>,
    indices: Vec<u32>,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Option<Vec<[f32; 4]>>, Vec<u32>) {
    const MIN_TRIS: usize = 160;
    let tris = indices.len() / 3;
    let vcount = positions.len();
    if tris <= MIN_TRIS || vcount == 0 || normals.len() != vcount || uvs.len() != vcount {
        return (positions, normals, uvs, colors, indices);
    }
    let target_tris = (tris * 20 / 100).max(120);
    let pos_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(
            positions.as_ptr().cast::<u8>(),
            positions.len() * std::mem::size_of::<[f32; 3]>(),
        )
    };
    let Ok(adapter) = meshopt::VertexDataAdapter::new(pos_bytes, 12, 0) else {
        return (positions, normals, uvs, colors, indices);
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
        return (positions, normals, uvs, colors, indices);
    }
    let mut old_to_new = vec![u32::MAX; vcount];
    let mut new_pos = Vec::with_capacity(vcount / 3);
    let mut new_norm = Vec::with_capacity(vcount / 3);
    let mut new_uv = Vec::with_capacity(vcount / 3);
    let mut new_colors = colors.as_ref().map(|_| Vec::with_capacity(vcount / 3));
    let mut new_idx = Vec::with_capacity(simplified.len());
    for &old_i in &simplified {
        let oi = old_i as usize;
        let mapped = if old_to_new[oi] == u32::MAX {
            let ni = new_pos.len() as u32;
            old_to_new[oi] = ni;
            new_pos.push(positions[oi]);
            new_norm.push(normals[oi]);
            new_uv.push(uvs[oi]);
            if let (Some(out), Some(input)) = (&mut new_colors, &colors) {
                out.push(input[oi]);
            }
            ni
        } else {
            old_to_new[oi]
        };
        new_idx.push(mapped);
    }
    (new_pos, new_norm, new_uv, new_colors, new_idx)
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

    let super::objectives::clips::Preview {
        idle: idle_handle,
        walk: walk_handle,
        phase2: phase2_handle,
    } = super::objectives::clips::Preview::from_gltf(gltf);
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
    exact_pose: bool,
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

    pub(super) fn begin_frame(&mut self, exact_pose: bool) {
        // A backward jump used to recreate every mesh at its exact pose. Keep those
        // semantics even for sub-epsilon changes the normal forward path tolerates.
        self.exact_pose = exact_pose;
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
                && (if self.exact_pose { prev.pose == pose } else { pose_close(&prev.pose, &pose) })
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
                (Handle<GridActorMaterial>, bool),
            > = HashMap::new();
            for &entry in cell_entries {
                let Some(Some(BakedGridModel::Breakable(model))) =
                    baked_models.get(&(entry.model_asset, true))
                else {
                    continue;
                };
                for part in &model.parts {
                    let bucket = by_mat.entry(part.material.id())
                        .or_insert_with(|| (part.material.clone(), false));
                    bucket.1 |= part.colors.is_some();
                }
            }

            let mut spawned = Vec::new();
            for (mat_id, (mat_handle, uses_colors)) in by_mat {
                let mut colors: Option<Vec<[f32; 4]>> = uses_colors.then(Vec::new);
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
                        if let Some(colors) = &mut colors {
                            match &part.colors {
                                Some(rgba) => colors.extend_from_slice(rgba),
                                // Same material bucket may contain untinted primitives.
                                None => colors.resize(colors.len() + part.positions.len(), [1.; 4]),
                            }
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
                if let Some(colors) = colors {
                    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
                }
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

#[cfg(test)]
mod chunk_rewind {
    use super::*;
    use bevy::asset::uuid_handle;
    const A: Handle<Gltf> = uuid_handle!("e84d3af0-d1fa-4ea6-9aa3-e02961200c01");
    const B: Handle<Gltf> = uuid_handle!("e84d3af0-d1fa-4ea6-9aa3-e02961200c02");
    const MA: Handle<GridActorMaterial> = uuid_handle!("ac9bbf3c-d1fa-4ea6-9aa3-e02961200c41");
    const MB: Handle<GridActorMaterial> = uuid_handle!("ac9bbf3c-d1fa-4ea6-9aa3-e02961200c42");
    type Item=(i32,u32,u64,Handle<Gltf>,Transform);
    fn report(snapshot:&[Item], cached:&mut BreakableChunks, world:&mut World, meshes:&mut Assets<Mesh>,
        models: &HashMap<(AssetId<Gltf>,bool),Option<BakedGridModel>>,rewind:bool) -> Vec<(String, Vec<u32>)> {
        cached.begin_frame(rewind);
        for (i,s,m,asset,p) in snapshot {
            cached.upsert((*i,*s),*m,asset.id(),*p);
        }
        cached.finish_frame(&mut world.commands(),models,meshes,95.);
        world.flush();
        // Ordered vertices of each triangle (including normal/UV), grouped by material;
        // asset/entity ids and unrelated hash map bucket iteration are not geometry.
        let mut triangles=Vec::new();
        for (h,m) in world.query::<(&Mesh3d,&MeshMaterial3d<GridActorMaterial>)>().iter(world) {
            let mesh=meshes.get(&h.0).unwrap();
            let positions=mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3().unwrap();
            let normals=mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap().as_float3().unwrap();
            let Some(VertexAttributeValues::Float32x2(uv))=mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {panic!("missing UVs")};
            let indices:Vec<_>=mesh.indices().unwrap().iter().collect();
            for tri in indices.chunks_exact(3) {
                let mut packed=Vec::new();
                for &i in tri {
                    packed.extend(positions[i].into_iter().chain(normals[i]).chain(uv[i]).map(f32::to_bits));
                }
                triangles.push((format!("{:?}",m.0.id()),packed));
            }
        }
        triangles.sort_unstable(); triangles
    }
    #[test]
    fn rewind_meshes_match_a_fresh_bake_with_stable_changed_moved_removed_and_new_props() {
        let model=|z:f32,material:Handle<GridActorMaterial>|Some(BakedGridModel::Breakable(BakedBreakableModel {
            parts:vec![BakedStaticPart {positions:vec![[0.,0.,z],[1.,0.,z],[1.,1.,z]],
            normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.],[1.,0.],[1.,1.]],colors:None,indices:vec![0,1,2],material}]
        }));
        let models=HashMap::from([((A.id(),true),model(0.,MA)),((B.id(),true),model(2.,MB))]);
        let make=|i,x| (i,1,42,A,Transform::from_xyz(x,0.,0.));
        let before=[make(1,1.),make(2,34.),make(3,67.),make(4,99.),make(5,131.),make(6,164.)];
        let mut after=vec![before[0].clone(),before[1].clone(),before[2].clone(),before[3].clone(),before[5].clone(),make(7,198.)];
        after[1].3=B;                   // same key/model_id, different baked art
        after[2].4=Transform::from_xyz(230.,0.,0.).with_rotation(Quat::from_rotation_y(0.7)); // moved cells
        after[3].4.translation.x+=0.0001; // below normal pose_close threshold
        after[4].1=2; after[4].2=777;    // same entity index reused with different serial
        let mut cached=BreakableChunks::default(); let mut w=World::new(); let mut meshes=Assets::<Mesh>::default();
        let initial=report(&before,&mut cached,&mut w,&mut meshes,&models,false);
        let same_entity=cached.cell_entities[&(0,0)][0];
        let actual=report(&after,&mut cached,&mut w,&mut meshes,&models,true);
        assert_eq!(cached.cell_entities[&(0,0)][0],same_entity);
        assert_ne!(initial,actual);
        let reference=report(&after,&mut Default::default(),&mut World::new(),&mut Assets::<Mesh>::default(),&models,false);
        assert_eq!(actual,reference);
        assert_eq!(actual.len(),after.len());
    }

    include!("breakable_art_tests.rs");
}
