//! Shared VPK `.vmdl_c` metadata & async mesh cache for world objectives, dynamic props,
//! and hero model overrides.
//!
//! Reads directly from `pak01_dir.vpk` (via `crate::vpk::shared_pak01()`):
//! - Maps Source 2 64-bit model resource IDs to canonical `.vmdl` paths.
//! - Extracts `.vmdl_c` mesh group masks (`m_refMeshGroupMasks`) and `.vmat_c` alpha-test
//!   material flags (`F_ALPHA_TEST = 1 && F_TRANSLUCENT != 1`) so pre-exported GLBs render
//!   with accurate mesh-group visibility and depth-writing alpha-cutout masks.
//! - Decodes arbitrary `.vmdl_c` models on a background thread via `source2_model::RenderModel`
//!   so spawned gameplay props, deployables, summons, and hero transforms render automatically
//!   without manual GLB export lists.

use crate::vpk::{
    PathScope, ResourcePaths, compiled_path, normalize_canonical, pak01_path, read_kv3, shared_pak01,
};
use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues, skinning::SkinnedMeshInverseBindposes},
    prelude::*,
};
use source2_model::{
    kv3::KvValue,
    vmesh::MaterialAlphaMode,
    vpk_extract::VpkArchive,
    RenderModel,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

#[derive(Clone, Debug, Default)]
pub(crate) struct VmdlMeta {
    pub(crate) ref_mesh_group_masks: Vec<u64>,
    #[allow(dead_code)]
    pub(crate) default_mesh_group_mask: u64,
    /// Lowercase material basenames whose `.vmat_c` sets `F_ALPHA_TEST = 1` without `F_TRANSLUCENT = 1`.
    pub(crate) alpha_test_materials: HashSet<String>,
    /// Canonical `.vnmskel` path declared by `m_vecNmSkeletonRefs` (exact AG2 skeleton match).
    pub(crate) ag2_skeleton_ref: Option<String>,
}

pub(crate) struct VpkSkeletonData {
    pub(crate) ag2_skeleton_ref: Option<String>,
    pub(crate) bone_names_lower: Vec<String>,
    pub(crate) bone_parents: Vec<i32>,
    pub(crate) local_bind_matrices: Vec<Mat4>,
    pub(crate) model_bind_matrices: Vec<Mat4>,
    pub(crate) inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
}

pub(crate) struct DecodedVpkPart {
    pub(crate) mesh: Handle<Mesh>,
    pub(crate) base_tex: Option<Handle<Image>>,
    pub(crate) emissive_tex: Option<Handle<Image>>,
    pub(crate) base_color_factor: [f32; 4],
    pub(crate) emissive_factor: Option<[f32; 3]>,
    pub(crate) alpha_mode: AlphaMode,
    pub(crate) mesh_group_mask: u64,
    pub(crate) has_skinning: bool,
}

pub(crate) struct DecodedVpkModel {
    pub(crate) parts: Vec<DecodedVpkPart>,
    pub(crate) skeleton: Option<Arc<VpkSkeletonData>>,
}

enum DecodeResult {
    Loaded {
        model_id: u64,
        render_model: RenderModel,
        meta: VmdlMeta,
    },
    Failed(u64),
}

struct AsyncModelWorker {
    tx: mpsc::Sender<(u64, String)>,
    rx: Mutex<mpsc::Receiver<DecodeResult>>,
}

impl AsyncModelWorker {
    fn spawn(vpk_path: PathBuf, vpk: Arc<VpkArchive>) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<(u64, String)>();
        let (res_tx, res_rx) = mpsc::channel::<DecodeResult>();
        let _ = std::thread::Builder::new()
            .name("vpk-world-models".to_owned())
            .spawn(move || {
                while let Ok((model_id, canonical)) = req_rx.recv() {
                    let compiled = compiled_path(&canonical);
                    let meta = read_vmdl_meta(&vpk, &canonical);
                    match source2_model::decode_model_render_model(&vpk_path, &compiled) {
                        Ok(render_model) if !render_model.primitives.is_empty() => {
                            let _ = res_tx.send(DecodeResult::Loaded {
                                model_id,
                                render_model,
                                meta,
                            });
                        }
                        _ => {
                            let _ = res_tx.send(DecodeResult::Failed(model_id));
                        }
                    }
                }
            });
        Self {
            tx: req_tx,
            rx: Mutex::new(res_rx),
        }
    }
}

#[derive(Resource)]
pub(crate) struct VpkModelCache {
    vpk: Option<Arc<VpkArchive>>,
    paths: Arc<ResourcePaths>,
    meta_cache: HashMap<u64, VmdlMeta>,
    models: HashMap<u64, Option<DecodedVpkModel>>,
    pending: HashSet<u64>,
    worker: Option<AsyncModelWorker>,
}

impl Default for VpkModelCache {
    fn default() -> Self {
        let vpk = shared_pak01();
        let paths = vpk
            .as_ref()
            .map(|archive| ResourcePaths::for_archive(archive, PathScope::All))
            .unwrap_or_default();
        let worker = vpk
            .as_ref()
            .zip(pak01_path())
            .map(|(archive, path)| AsyncModelWorker::spawn(path, Arc::clone(archive)));
        Self {
            vpk,
            paths,
            meta_cache: HashMap::new(),
            models: HashMap::new(),
            pending: HashSet::new(),
            worker,
        }
    }
}

impl VpkModelCache {
    #[cfg(test)]
    pub(crate) fn resource_paths(&self) -> &Arc<ResourcePaths> {
        &self.paths
    }

    #[allow(dead_code)]
    pub(crate) fn model_path(&self, model_id: u64) -> Option<&str> {
        self.paths.models.get(&model_id).map(String::as_str)
    }

    pub(crate) fn meta(&mut self, model_id: u64) -> &VmdlMeta {
        if !self.meta_cache.contains_key(&model_id) {
            let meta = self
                .vpk
                .as_ref()
                .zip(self.paths.models.get(&model_id))
                .map(|(vpk, path)| read_vmdl_meta(vpk, path))
                .unwrap_or_default();
            self.meta_cache.insert(model_id, meta);
        }
        &self.meta_cache[&model_id]
    }

    /// Drain completed background decodes into Bevy `Mesh` and `Image` assets (bounded per frame).
    pub(crate) fn poll_decoded(
        &mut self,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
        inv_bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
        max_per_frame: usize,
    ) {
        let Some(worker) = &self.worker else {
            return;
        };
        let mut drained = Vec::new();
        if let Ok(rx) = worker.rx.try_lock() {
            for _ in 0..max_per_frame {
                match rx.try_recv() {
                    Ok(item) => drained.push(item),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        // Never leave an objective polling a dead worker forever.
                        for id in self.pending.drain() {
                            self.models.insert(id, None);
                        }
                        break;
                    }
                }
            }
        }
        for item in drained {
            match item {
                DecodeResult::Loaded {
                    model_id,
                    render_model,
                    meta,
                } => {
                    self.pending.remove(&model_id);
                    let built =
                        build_decoded_model(&render_model, &meta, meshes, images, inv_bindposes);
                    self.meta_cache.insert(model_id, meta);
                    self.models.insert(model_id, built);
                }
                DecodeResult::Failed(model_id) => {
                    self.pending.remove(&model_id);
                    self.models.insert(model_id, None);
                }
            }
        }
    }

    pub(super) fn is_pending(&self, model_id: u64) -> bool {
        self.pending.contains(&model_id)
    }

    /// Request or retrieve a decoded VPK model by Source 2 resource ID.
    pub(crate) fn get_or_queue(&mut self, model_id: u64) -> Option<&DecodedVpkModel> {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.models.entry(model_id)
            && !self.pending.contains(&model_id)
        {
            if let Some(path) = self.paths.models.get(&model_id)
                && !path.starts_with("maps/")
                && let Some(worker) = &self.worker
                && worker.tx.send((model_id, path.clone())).is_ok()
            {
                self.pending.insert(model_id);
            } else {
                entry.insert(None);
            }
        }
        self.models.get(&model_id)?.as_ref()
    }
}

pub(crate) fn read_vmdl_meta(vpk: &VpkArchive, canonical_vmdl: &str) -> VmdlMeta {
    let Ok(kv) = read_kv3(vpk, canonical_vmdl) else {
        return VmdlMeta::default();
    };
    let ref_mesh_group_masks: Vec<u64> = kv
        .get("m_refMeshGroupMasks")
        .and_then(KvValue::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    KvValue::UInt(u) => Some(*u),
                    KvValue::Int(i) if *i >= 0 => Some(*i as u64),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let default_mesh_group_mask = kv
        .get("m_nDefaultMeshGroupMask")
        .and_then(|v| match v {
            KvValue::UInt(u) => Some(*u),
            KvValue::Int(i) if *i >= 0 => Some(*i as u64),
            _ => None,
        })
        .unwrap_or(u64::MAX);

    let mut alpha_test_materials = HashSet::new();
    if let Some(groups) = kv.get("m_materialGroups").and_then(KvValue::as_array) {
        for group in groups {
            if let Some(mats) = group.get("m_materials").and_then(KvValue::as_array) {
                for mat_val in mats {
                    if let Some(mat_path) = mat_val.as_string()
                        && vmat_is_alpha_test_only(vpk, mat_path)
                    {
                        let base = normalize_canonical(mat_path);
                        let name = base
                            .rsplit('/')
                            .next()
                            .unwrap_or(&base)
                            .trim_end_matches(".vmat")
                            .to_owned();
                        alpha_test_materials.insert(name);
                    }
                }
            }
        }
    }

    let ag2_skeleton_ref = kv
        .get("m_vecNmSkeletonRefs")
        .and_then(KvValue::as_array)
        .and_then(|arr| match arr {
            [one] => one.as_string().map(normalize_canonical),
            _ => None,
        });

    VmdlMeta {
        ref_mesh_group_masks,
        default_mesh_group_mask,
        alpha_test_materials,
        ag2_skeleton_ref,
    }
}

fn vmat_is_alpha_test_only(vpk: &VpkArchive, vmat_path: &str) -> bool {
    let Ok(kv) = read_kv3(vpk, vmat_path) else {
        return false;
    };
    let mut alpha_test = false;
    let mut translucent = false;
    let mut additive = false;
    let mut npr_lighting = false;
    if let Some(int_params) = kv.get("m_intParams").and_then(KvValue::as_array) {
        for param in int_params {
            let Some(name) = param.get("m_name").and_then(KvValue::as_string) else {
                continue;
            };
            let val = param
                .get("m_nValue")
                .and_then(|v| match v {
                    KvValue::Int(i) => Some(*i),
                    KvValue::UInt(u) => Some(*u as i64),
                    _ => None,
                })
                .unwrap_or(0);
            if name == "F_ALPHA_TEST" && val != 0 {
                alpha_test = true;
            } else if name == "F_TRANSLUCENT" && val != 0 {
                translucent = true;
            } else if name == "F_ADDITIVE_BLEND" && val != 0 {
                additive = true;
            } else if name == "F_USE_NPR_LIGHTING" && val != 0 {
                npr_lighting = true;
            }
        }
    }
    if additive {
        return false;
    }
    if alpha_test && !translucent {
        return true;
    }
    // Source 2 character/Patron materials (e.g. patron_sapphire_body/hands/body_02, patron_amber_body)
    // combine F_TRANSLUCENT with F_USE_NPR_LIGHTING (solid character body shader with rim/alpha effects),
    // whereas pure glass/beams/domes do not set F_USE_NPR_LIGHTING. In standard Bevy/glTF PBR,
    // rendering solid character bodies with AlphaMode::Blend disables depth writes and breaks sorting.
    translucent && npr_lighting
}

fn build_decoded_model(
    render_model: &RenderModel,
    meta: &VmdlMeta,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    inv_bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
) -> Option<DecodedVpkModel> {
    let skeleton = render_model.skeleton.as_ref().and_then(|skel| {
        if skel.bones.is_empty() || skel.inverse_bind_matrices.len() != skel.bones.len() {
            return None;
        }
        let ibps: Vec<Mat4> = skel
            .inverse_bind_matrices
            .iter()
            .map(Mat4::from_cols_array)
            .collect();
        Some(Arc::new(VpkSkeletonData {
            ag2_skeleton_ref: meta.ag2_skeleton_ref.clone(),
            bone_names_lower: skel
                .bones
                .iter()
                .map(|b| b.name.to_ascii_lowercase())
                .collect(),
            bone_parents: skel.bones.iter().map(|b| b.parent).collect(),
            local_bind_matrices: skel
                .bones
                .iter()
                .map(|b| Mat4::from_cols_array(&b.local_bind_matrix))
                .collect(),
            model_bind_matrices: skel
                .bones
                .iter()
                .map(|b| Mat4::from_cols_array(&b.model_bind_matrix))
                .collect(),
            inverse_bindposes: inv_bindposes.add(SkinnedMeshInverseBindposes::from(ibps)),
        }))
    });
    let bone_count = skeleton
        .as_ref()
        .map_or(0, |s| s.bone_names_lower.len());

    let mut parts = Vec::new();
    let mut tex_cache = HashMap::new();

    for prim in &render_model.primitives {
        if prim.positions.len() < 9 || prim.indices.len() < 3 {
            continue;
        }
        let mat_info = render_model.materials.get(prim.material);
        if let Some(m) = mat_info {
            let lower = m.name.to_ascii_lowercase();
            if lower.contains("refract") || lower.contains("warp") || lower.contains("nodraw") {
                continue;
            }
        }
        let vert_count = prim.positions.len() / 3;
        let positions: Vec<[f32; 3]> = prim
            .positions
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let normals: Vec<[f32; 3]> = match &prim.normals {
            Some(n) if n.len() == prim.positions.len() => {
                n.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
            }
            _ => vec![[0.0, 1.0, 0.0]; vert_count],
        };
        let uvs: Vec<[f32; 2]> = match &prim.texcoords {
            Some(uv) if uv.len() == vert_count * 2 => {
                uv.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
            }
            _ => vec![[0.0, 0.0]; vert_count],
        };
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        let has_skinning = if bone_count > 0
            && let (Some(raw_joints), Some(raw_weights)) = (&prim.joints, &prim.weights)
            && raw_joints.len() == vert_count * 4
            && raw_weights.len() == vert_count * 4
        {
            let mut joints = Vec::with_capacity(vert_count);
            let mut weights = Vec::with_capacity(vert_count);
            for v in 0..vert_count {
                let base = v * 4;
                let mut j = [0u16; 4];
                let mut w = [0.0f32; 4];
                let mut sum = 0.0f32;
                for k in 0..4 {
                    let idx = usize::from(raw_joints[base + k]);
                    let wt = raw_weights[base + k];
                    if idx < bone_count && wt.is_finite() && wt > 0.0 {
                        j[k] = idx as u16;
                        w[k] = wt;
                        sum += wt;
                    }
                }
                if sum > 1e-6 {
                    for wt in &mut w {
                        *wt /= sum;
                    }
                } else {
                    j = [0, 0, 0, 0];
                    w = [1.0, 0.0, 0.0, 0.0];
                }
                joints.push(j);
                weights.push(w);
            }
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_JOINT_INDEX,
                VertexAttributeValues::Uint16x4(joints),
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, weights);
            true
        } else {
            false
        };
        mesh.insert_indices(Indices::U32(prim.indices.clone()));

        let fallback_solid = mat_info.is_some_and(|mat| {
            let name = mat.name.rsplit(['/', '\\']).next().unwrap_or(&mat.name).to_ascii_lowercase();
            let base = name.strip_suffix(".vmat_c").or_else(|| name.strip_suffix(".vmat")).unwrap_or(&name);
            meta.alpha_test_materials.contains(base) && !matches!(mat.alpha_mode, MaterialAlphaMode::Mask)
        });
        // The decoder already bakes the mask's red channel with the authored
        // albedo factor. Use its RGB result, not a second copy of the albedo
        // or a uniform white fallback that makes the entire model glow.
        let (base_tex, emissive_tex) = tex_cache
            .entry(prim.material)
            .or_insert_with(|| {
                let decode = |png: &[u8]| {
                    Image::from_buffer(
                        png,
                        bevy::image::ImageType::Extension("png"),
                        bevy::image::CompressedImageFormats::NONE,
                        true,
                        ImageSampler::default(),
                        RenderAssetUsages::RENDER_WORLD,
                    )
                    .ok()
                };
                let Some(mat) = mat_info else {
                    return (None, None);
                };
                let mut base = mat.base_color_png.as_deref().and_then(decode);
                // Only solid materials may store non-opacity data here.
                // An authored cutout or translucent layer with low coverage
                // must not be promoted to a full rectangle.
                if (fallback_solid || matches!(mat.alpha_mode, MaterialAlphaMode::Opaque))
                    && let Some(data) = base.as_mut().and_then(|img| img.data.as_mut())
                    && data.len() >= 4
                    && data.chunks_exact(4).all(|px| px[3] <= 5)
                {
                    for px in data.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
                let emissive = mat
                    .emissive_factor
                    .filter(|rgb| rgb.iter().any(|&v| v.is_finite() && v > 0.0))
                    .and(mat.emissive_png.as_deref())
                    .and_then(decode);
                (
                    base.map(|img| images.add(img)),
                    emissive.map(|img| images.add(img)),
                )
            })
            .clone();

        let (base_color_factor, emissive_factor, alpha_mode) = match mat_info {
            Some(m) => {
                let mode = match m.alpha_mode {
                    // A decoded VMAT cutoff takes precedence over the fallback
                    // for otherwise unmasked solid NPR models.
                    MaterialAlphaMode::Mask => AlphaMode::Mask(m.alpha_cutoff),
                    _ if fallback_solid => AlphaMode::Mask(0.3),
                    MaterialAlphaMode::Opaque => AlphaMode::Opaque,
                    MaterialAlphaMode::Blend => AlphaMode::Blend,
                };
                // Avoid flooding textured models with flat unmasked self-illumination
                // when a VMAT sets F_SELF_ILLUM without an emissive mask texture
                // (e.g. Calico's nano_cat_translucent.vmat).
                let emissive_factor = if emissive_tex.is_some() || base_tex.is_none() {
                    m.emissive_factor
                } else {
                    None
                };
                (m.base_color_factor, emissive_factor, mode)
            }
            None => ([1.0, 1.0, 1.0, 1.0], None, AlphaMode::Opaque),
        };

        parts.push(DecodedVpkPart {
            mesh: meshes.add(mesh),
            base_tex,
            emissive_tex,
            base_color_factor,
            emissive_factor,
            alpha_mode,
            // The decoder already mapped mesh -> draw calls. A single mesh
            // can contribute many primitives; their ordinals are not mesh IDs.
            mesh_group_mask: prim.mesh_group_mask,
            has_skinning,
        });
    }

    (!parts.is_empty()).then_some(DecodedVpkModel { parts, skeleton })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn werewolf_transform_vpk_decodes_skinning_and_matches_ag2_bind_pose() {
        let (Some(vpk), Some(vpk_path)) = (shared_pak01(), pak01_path()) else {
            return;
        };
        let canonical = "models/heroes_wip/werewolf/transform/werewolf_transform.vmdl";
        let compiled = compiled_path(canonical);
        if !vpk.contains_entry(&compiled) {
            return;
        }
        let meta = read_vmdl_meta(&vpk, canonical);
        assert_eq!(
            meta.ag2_skeleton_ref.as_deref(),
            Some("models/heroes_wip/werewolf/transform/werewolf_transform.vnmskel")
        );
        let render_model = source2_model::decode_model_render_model(&vpk_path, &compiled)
            .expect("werewolf_transform.vmdl_c should decode");
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut ibps = Assets::<SkinnedMeshInverseBindposes>::default();
        let built = build_decoded_model(&render_model, &meta, &mut meshes, &mut images, &mut ibps)
            .expect("werewolf_transform should produce decoded model");
        let vpk_skel = built
            .skeleton
            .as_ref()
            .expect("werewolf_transform must include a VPK skeleton");
        assert!(vpk_skel.bone_names_lower.len() >= 20);
        assert!(
            built.parts.iter().any(|p| p.has_skinning),
            "werewolf_transform must emit skinned mesh parts"
        );

        let mut ag2 = crate::animation::ag2::archive::Ag2Archive::from_vpk(Arc::clone(&vpk));
        let wolf_skel = ag2
            .skeleton_for_test("models/heroes_wip/werewolf/transform/werewolf_transform.vnmskel")
            .expect("werewolf_transform.vnmskel should load");
        let human_skel = ag2
            .skeleton_for_test("models/heroes_wip/werewolf/werewolf.vnmskel")
            .expect("werewolf.vnmskel should load");

        let mut binding = crate::animation::ag2::apply::Ag2RigBinding::for_vpk_skeleton(vpk_skel);
        let human_pose = crate::animation::ag2::eval::Ag2Pose {
            transforms: human_skel.reference_pose.clone(),
            additive: false,
        };
        assert!(
            !binding.apply_vpk_direct(&human_pose, &human_skel, vpk_skel, 1.0),
            "human werewolf skeleton must never drive wolf transform mesh"
        );

        let wolf_pose = crate::animation::ag2::eval::Ag2Pose {
            transforms: wolf_skel.reference_pose.clone(),
            additive: false,
        };
        assert!(
            binding.apply_vpk_direct(&wolf_pose, &wolf_skel, vpk_skel, 2.0),
            "wolf AG2 skeleton must drive wolf transform mesh"
        );

        let head_x = vpk_skel
            .bone_names_lower
            .iter()
            .position(|n| n == "head")
            .map(|i| vpk_skel.model_bind_matrices[i].w_axis.x)
            .expect("wolf skeleton must have head bone");
        let pelvis_x = vpk_skel
            .bone_names_lower
            .iter()
            .position(|n| n == "pelvis")
            .map(|i| vpk_skel.model_bind_matrices[i].w_axis.x)
            .expect("wolf skeleton must have pelvis bone");
        assert!(
            head_x > pelvis_x,
            "source2-model werewolf_transform faces +X (head_x={head_x}, pelvis_x={pelvis_x})"
        );
        let ibp = ibps.get(&vpk_skel.inverse_bindposes).unwrap();
        let mut checked = 0usize;
        for (b, name) in vpk_skel.bone_names_lower.iter().enumerate() {
            if !wolf_skel.bone_by_lower.contains_key(name) {
                continue;
            }
            let skin = binding.node_globals[b + 1] * ibp[b];
            let diff = skin
                .to_cols_array()
                .iter()
                .zip(Mat4::IDENTITY.to_cols_array().iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                diff < 1e-2,
                "bind-pose skin matrix mismatch on wolf bone '{name}' (b={b}): max diff {diff}\n  vpk_bind={:?}\n  ag2_node={:?}\n  ag2_ref={:?}",
                vpk_skel.model_bind_matrices[b],
                binding.node_globals[b + 1],
                wolf_skel.reference_pose[wolf_skel.bone_by_lower[name]],
            );
            checked += 1;
        }
        assert!(checked >= 20, "expected >=20 matched wolf bones, got {checked}");
    }

    #[test]
    fn calico_cat_vpk_decodes_skinning_and_real_albedo() {
        let (Some(vpk), Some(vpk_path)) = (shared_pak01(), pak01_path()) else {
            return;
        };
        let canonical = "models/abilities/nano_catform_model.vmdl";
        let compiled = compiled_path(canonical);
        if !vpk.contains_entry(&compiled) {
            return;
        }
        let meta = read_vmdl_meta(&vpk, canonical);
        let render_model = source2_model::decode_model_render_model(&vpk_path, &compiled)
            .expect("nano_catform_model.vmdl_c should decode");
        for prim in &render_model.primitives {
            let m = &render_model.materials[prim.material];
            let dims = m
                .base_color_png
                .as_deref()
                .and_then(|b| image::load_from_memory(b).ok())
                .map(|img| (img.width(), img.height()));
            assert!(
                dims.is_some_and(|(w, h)| w >= 64 && h >= 64),
                "Calico cat material {} must resolve real fur texture (not default_color_tga), got dims={dims:?}",
                m.name
            );
        }
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut ibps = Assets::<SkinnedMeshInverseBindposes>::default();
        let built = build_decoded_model(&render_model, &meta, &mut meshes, &mut images, &mut ibps)
            .expect("nano_catform_model should build");
        assert!(built.skeleton.is_some(), "nano_catform_model must include skeleton");
        assert!(
            built.parts.iter().any(|p| p.has_skinning),
            "nano_catform_model must emit skinned parts"
        );
        assert!(
            built
                .parts
                .iter()
                .all(|p| p.emissive_tex.is_some() || p.emissive_factor.is_none()),
            "textured Calico cat must not get unmasked uniform emissive washout"
        );
    }

    #[test]
    fn vmdl_meta_extracts_patron_and_core_mesh_group_masks_and_sapphire_alpha_test() {
        let Some(vpk) = shared_pak01() else {
            return;
        };

        let amber = read_vmdl_meta(&vpk, "models/npc/patron_amber/patron_amber.vmdl");
        assert_eq!(amber.ref_mesh_group_masks, vec![31, 31, 30, 28, 24, 16]);
        // At default mg=1, base & coat are visible while beam1..4 (masks 30,28,24,16) are hidden.
        let amber_visible_at_mg1: Vec<bool> = amber
            .ref_mesh_group_masks
            .iter()
            .map(|&m| (m & 1) != 0)
            .collect();
        assert_eq!(
            amber_visible_at_mg1,
            vec![true, true, false, false, false, false]
        );

        let sapphire = read_vmdl_meta(&vpk, "models/npc/patron_sapphire/patron_sapphire.vmdl");
        assert_eq!(sapphire.ref_mesh_group_masks, vec![1, 2]);
        assert!(
            sapphire.alpha_test_materials.contains("patron_sapphire_body"),
            "patron_sapphire_body.vmat_c uses F_ALPHA_TEST=1 and must be detected for Mask fixup"
        );

        let core = read_vmdl_meta(&vpk, "models/npc/core_sapphire/core_sapphire.vmdl");
        assert_eq!(core.ref_mesh_group_masks, vec![3, 1]);
        // mg=2 (core_off): outer shell visible (3&2!=0), inner glow hidden (1&2==0)
        // mg=1 (core_on): both outer shell & inner glow visible
        assert!((core.ref_mesh_group_masks[1] & 2) == 0);
        assert!((core.ref_mesh_group_masks[1] & 1) != 0);
    }

    #[test]
    fn vpk_decodes_dynamic_gameplay_prop_and_ability_models_to_nonempty_meshes() {
        let Some(vpk_path) = pak01_path() else {
            return;
        };
        let models = [
            "models/abilities/ice_dome.vmdl",
            "models/abilities/engineer_wall_physics.vmdl",
            "models/heroes_wip/mcginnis/healing_canister/healing_canister.vmdl",
            "models/particle/cowboy_launchpad.vmdl",
            "models/abilities/pocket_briefcase_model.vmdl",
            "models/abilities/pocket_frog_small.vmdl",
            "models/particle/dynamo_gravity_wave_fx_model.vmdl",
        ];
        for path in models {
            let compiled = compiled_path(path);
            let rm = source2_model::decode_model_render_model(&vpk_path, &compiled)
                .unwrap_or_else(|e| panic!("failed to decode {path}: {e:#}"));
            let total_tris: usize = rm.primitives.iter().map(|p| p.indices.len() / 3).sum();
            assert!(total_tris > 0, "{path} must decode to >0 triangles");
        }
    }
}

#[cfg(test)]
mod hero_override_tests {
    use super::*;
    use crate::{
        director::Director,
        match_state::{Frame, Player},
        scene::{TeamGlow, actors, objectives, world_props},
        ziplines::Tracks,
    };
    use bevy::camera::visibility::{RenderLayers, VisibilityPlugin};

    // Exercise the real cache, spawn, scheduling and visibility propagation. Only the
    // worker's response is injected, so this needs neither a VPK nor a renderer.
    fn viewer() -> (
        App,
        mpsc::Receiver<(u64, String)>,
        mpsc::Sender<DecodeResult>,
    ) {
        let (tx, requests) = mpsc::channel();
        let (responses, rx) = mpsc::channel();
        let mut paths = ResourcePaths::default();
        paths.models.insert(41, "models/test.vmdl".into());
        paths.models.insert(42, "models/other.vmdl".into());
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            bevy::asset::AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
            TransformPlugin,
            VisibilityPlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_asset::<crate::grid_material::GridActorMaterial>()
        .init_asset::<SkinnedMeshInverseBindposes>()
        .init_asset::<bevy::gltf::Gltf>()
        .init_resource::<bevy::scene::SceneSpawner>()
        .init_resource::<Tracks>()
        .insert_resource(Director::new("no-test-assets".into(), vec![], None))
        .insert_resource(VpkModelCache {
            vpk: None,
            paths: Arc::new(paths),
            meta_cache: default(),
            models: default(),
            pending: default(),
            worker: Some(AsyncModelWorker {
                tx,
                rx: Mutex::new(rx),
            }),
        })
        .add_systems(Startup, setup)
        .add_systems(Update, actors::update_actors);
        world_props::register(&mut app);
        (app, requests, responses)
    }

    fn setup(
        mut commands: Commands,
        mut meshes: ResMut<Assets<Mesh>>,
        mut materials: ResMut<Assets<StandardMaterial>>,
        director: Res<Director>,
    ) {
        let glow = TeamGlow {
            amber: default(),
            blue: default(),
        };
        actors::spawn(&mut commands, &mut meshes, &mut materials, &glow);
        objectives::spawn(&mut commands, &mut meshes, &mut materials, &director);
        commands.insert_resource(glow);
    }

    fn player(model_override: Option<u64>) -> Player {
        Player {
            slot: 1,
            controller_index: 1,
            pawn_index: 101,
            hero: 1,
            team: 2,
            lane: 0,
            name: "test".into(),
            position: [0.; 3],
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            hp: 100,
            max_hp: 100,
            respawn_secs: None,
            hidden: false,
            scale: 1.,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override,
            flags: default(),
            animation: default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    fn decoded(model_id: u64, mask: u64) -> DecodeResult {
        DecodeResult::Loaded {
            model_id,
            render_model: RenderModel {
                primitives: vec![source2_model::RenderPrimitive {
                    positions: vec![0., 0., 0., 1., 0., 0., 0., 1., 0.],
                    normals: None,
                    texcoords: None,
                    joints: None,
                    weights: None,
                    indices: vec![0, 1, 2],
                    material: 0,
                    mesh_group_mask: mask,
                }],
                materials: vec![],
                skeleton: None,
                default_mesh_group_mask: 1,
            },
            meta: VmdlMeta {
                ref_mesh_group_masks: vec![mask],
                ..default()
            },
        }
    }

    #[test]
    fn vpk_parts_keep_explicit_cutoffs_and_share_baked_self_illum_maps() {
        use ::image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

        let DecodeResult::Loaded {
            mut render_model,
            mut meta,
            ..
        } = decoded(41, 1)
        else {
            unreachable!()
        };
        let pixels = [0, 0, 0, 255, 17, 127, 245, 255];
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&pixels, 2, 1, ExtendedColorType::Rgba8)
            .unwrap();
        let lit = source2_model::RenderMaterial {
            name: "test.vmat".into(),
            base_color_png: None,
            normal_png: None,
            orm_png: None,
            emissive_png: Some(png),
            base_color_factor: [1.0; 4],
            alpha_mode: MaterialAlphaMode::Mask,
            alpha_cutoff: 0.7,
            emissive_factor: Some([0.75; 3]),
        };
        meta.alpha_test_materials.insert("test".into());
        let mut dark = lit.clone();
        dark.emissive_factor = Some([0.0; 3]);
        dark.alpha_mode = MaterialAlphaMode::Blend;
        let empty = [33, 70, 91, 0, 60, 2, 70, 4];
        let mut transparent = Vec::new();
        PngEncoder::new(&mut transparent)
            .write_image(&empty, 2, 1, ExtendedColorType::Rgba8)
            .unwrap();
        dark.base_color_png = Some(transparent);
        dark.name = "TEST.VMAT_C".into();
        let mut glass = dark.clone();
        glass.name = "clear.vmat".into();
        let mut cutout = glass.clone();
        cutout.alpha_mode = MaterialAlphaMode::Mask;
        render_model.materials = vec![lit, dark, glass, cutout];
        let mut part = render_model.primitives[0].clone();
        render_model.primitives.push(part.clone());
        for material in 1..=3 {
            part.material = material;
            render_model.primitives.push(part.clone());
        }

        let mut images = Assets::<Image>::default();
        let parts = build_decoded_model(
            &render_model,
            &meta,
            &mut Assets::default(),
            &mut images,
            &mut default(),
        )
            .unwrap()
            .parts;
        assert_eq!(images.len(), 4);
        assert_eq!(parts[0].emissive_tex, parts[1].emissive_tex);
        assert!(parts[2].emissive_tex.is_none());
        assert_eq!(parts[2].alpha_mode, AlphaMode::Mask(0.3));
        assert_eq!(parts[3].alpha_mode, AlphaMode::Blend);
        assert_eq!(parts[4].alpha_mode, AlphaMode::Mask(0.7));
        for part in &parts[3..5] {
            let image = images.get(part.base_tex.as_ref().unwrap()).unwrap();
            assert_eq!(image.data.as_deref(), Some(empty.as_slice()));
        }
        let solid = images.get(parts[2].base_tex.as_ref().unwrap()).unwrap();
        assert_eq!(solid.data.as_deref().unwrap()[3], 255);
        let mut materials = Assets::<StandardMaterial>::default();
        let handle = world_props::material_for_vpk_part(&parts[0], [255; 4], false, &mut materials);
        let mat = materials.get(&handle).unwrap();
        assert_eq!(mat.alpha_mode, AlphaMode::Mask(0.7));
        assert!(mat.base_color_texture.is_none());
        let image = images.get(mat.emissive_texture.as_ref().unwrap()).unwrap();
        assert_eq!(image.data.as_deref(), Some(pixels.as_slice()));
    }

    // Count visible base and replacement meshes separately, excluding the HP layers.
    fn step(app: &mut App, tick: i32, players: Vec<Player>) -> [usize; 2] {
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            director.timeline.clock = f64::from(tick);
            director.timeline.latch(&Frame {
                tick,
                players,
                effects: vec![],
                objectives: vec![],
                projectiles: vec![],
                world_props: vec![],
                links: vec![],
                native_particles: vec![],
                world_effects: vec![],
                pickups: vec![],
                urns: vec![],
                urn_return: None,
                rifts: vec![],
                match_time_secs: None,
            });
        }
        app.update();
        let world = app.world_mut();
        let mut visible = [0; 2];
        let mut meshes =
            world.query_filtered::<(&InheritedVisibility, Option<&RenderLayers>), With<Mesh3d>>();
        for (vis, layers) in meshes.iter(world) {
            if vis.get() {
                match layers {
                    Some(l) if l.intersects(&RenderLayers::layer(1)) => visible[0] += 1,
                    None => visible[1] += 1,
                    _ => {}
                }
            }
        }
        visible
    }

    fn objective_viewer(
        focus: bool,
    ) -> (App, mpsc::Receiver<(u64, String)>, mpsc::Sender<DecodeResult>) {
        use crate::grid_material::{GridActorMaterial, GridUnitMaterial};
        use bevy::{
            gltf::{GltfMesh, GltfNode},
            mesh::skinning::SkinnedMeshInverseBindposes,
            render::storage::ShaderStorageBuffer,
        };
        let (mut app, requests, responses) = viewer();
        app.world_mut().resource_mut::<Director>().focus = focus;
        app.init_resource::<Assets<AnimationGraph>>()
            .init_resource::<Assets<AnimationClip>>()
            .init_resource::<Assets<GltfMesh>>()
            .init_resource::<Assets<GltfNode>>()
            .init_resource::<Assets<Scene>>()
            .init_resource::<Assets<SkinnedMeshInverseBindposes>>()
            .init_resource::<Assets<ShaderStorageBuffer>>()
            .init_resource::<Assets<GridActorMaterial>>()
            .init_resource::<Assets<GridUnitMaterial>>()
            .add_systems(Update, objectives::update_objectives);
        (app, requests, responses)
    }

    fn neutral_step(app: &mut App, tick: i32, serial: u32, model: Option<u64>, mask: u64) -> usize {
        use crate::match_state::{Objective, ObjectiveKind};
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            let timeline = &mut director.timeline;
            timeline.clock = f64::from(tick);
            let objectives = model.into_iter().map(|id| Objective {
                entity_index: 41,
                serial,
                kind: ObjectiveKind::Neutral,
                team: 0,
                position: [100., 200., 300.],
                hp: 100,
                max_hp: 100,
                model: Some(id),
                rotation: None,
                scale: Some(1.5),
                phase: Default::default(),
                mesh_group_mask: mask,
            }).collect();
            timeline.latch(&Frame {
                tick,
                objectives,
                players: vec![],
                effects: vec![],
                projectiles: vec![],
                world_props: vec![],
                links: vec![],
                native_particles: vec![],
                world_effects: vec![],
                pickups: vec![],
                urns: vec![],
                urn_return: None,
                rifts: vec![],
                match_time_secs: None,
            });
        }
        app.update();
        visible_neutral(app)
    }

    fn visible_neutral(app: &mut App) -> usize {
        let world = app.world_mut();
        let mut meshes = world.query_filtered::<(&InheritedVisibility, &ChildOf), With<Mesh3d>>();
        let mut count = 0;
        for (vis, parent) in meshes.iter(world) {
            if vis.get() && world.get::<objectives::WorldModel>(parent.parent()).is_some() {
                let pose = world.get::<Transform>(parent.parent()).unwrap();
                assert!(pose.translation.abs_diff_eq(Vec3::new(1., 3., -2.), 1e-5));
                assert!(pose.scale.abs_diff_eq(Vec3::splat(0.015), 1e-6));
                count += 1;
            }
        }
        count
    }

    #[test]
    fn objective_fallback_waits_once_then_tracks_masks_replacement_and_rewind() {
        for focus in [false, true] {
            let (mut app, requests, responses) = objective_viewer(focus);
            assert_eq!(neutral_step(&mut app, 1, 4, Some(41), 1), 0);
            assert_eq!(requests.try_recv().unwrap().0, 41);
            assert_eq!(neutral_step(&mut app, 1, 4, Some(41), 1), 0);
            assert!(requests.try_recv().is_err());
            assert_eq!(neutral_step(&mut app, 2, 5, Some(42), 1), 0);
            assert_eq!(requests.try_recv().unwrap().0, 42);
            responses.send(decoded(41, 1)).unwrap();
            assert_eq!(neutral_step(&mut app, 2, 5, Some(42), 1), 0);
            responses.send(decoded(42, 1)).unwrap();
            // The shared poll may run after update_objectives. Even with a
            // paused clock the next update must notice the decoded model.
            neutral_step(&mut app, 2, 5, Some(42), 1);
            assert_eq!(neutral_step(&mut app, 2, 5, Some(42), 1), 1);
            // An unchanged paused snapshot can idle without resubmitting or requeueing.
            for _ in 0..3 {
                app.update();
                assert_eq!(visible_neutral(&mut app), 1);
            }
            // A correction can carry exactly the same integer tick and playhead.
            assert_eq!(neutral_step(&mut app, 2, 5, Some(42), 2), 0);
            assert_eq!(neutral_step(&mut app, 2, 5, Some(42), 1), 1);
            assert_eq!(neutral_step(&mut app, 2, 6, None, 1), 0);
            assert_eq!(neutral_step(&mut app, 2, 6, Some(41), 1), 1);
            assert_eq!(neutral_step(&mut app, 1, 4, None, 1), 0);
            assert_eq!(neutral_step(&mut app, 1, 7, Some(41), 1), 1);
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn throttled_grid_applies_same_tick_correction_after_skipped_draw() {
        use crate::perf::{PerformanceSettings, TileCadence};

        fn roots(app: &mut App) -> Vec<Entity> {
            let world = app.world_mut();
            let mut query = world.query_filtered::<Entity, With<objectives::WorldModel>>();
            query.iter(world).collect()
        }

        for cadence in [TileCadence::Low, TileCadence::Balanced] {
            let (mut app, requests, responses) = objective_viewer(false);
            app.insert_resource(PerformanceSettings::new(Some(60), cadence));
            assert_eq!(neutral_step(&mut app, 82, 4, Some(41), 1), 0);
            assert_eq!(requests.try_recv().unwrap().0, 41);
            responses.send(decoded(41, 1)).unwrap();
            // Settle all prior asynchronous work without changing tick or generation.
            app.update();
            app.update();
            assert_eq!(visible_neutral(&mut app), 1);
            let before = roots(&mut app);
            assert_eq!(before.len(), 1);
            // The first forwarded t83 is deliberately throttled from t82, and
            // mask 2 would otherwise hide the old geometry.
            assert_eq!(neutral_step(&mut app, 83, 4, Some(41), 2), 1);
            assert_eq!(roots(&mut app), before);
            // Correct t83 on the very same playhead. The old test only covered
            // a revision of the last depicted tick; this tick wasn't depicted.
            assert_eq!(neutral_step(&mut app, 83, 4, Some(41), 0), 0);
            assert_eq!(roots(&mut app), before);
            assert_eq!(neutral_step(&mut app, 83, 5, Some(42), 1), 0);
            assert!(!roots(&mut app).contains(&before[0]));
            assert_eq!(requests.try_recv().unwrap().0, 42);
            for _ in 0..3 {
                app.update();
                assert_eq!(visible_neutral(&mut app), 0);
                assert!(requests.try_recv().is_err());
            }
            responses.send(decoded(42, 1)).unwrap();
            app.update();
            app.update();
            assert_eq!(visible_neutral(&mut app), 1);
            let after = roots(&mut app);
            assert_eq!(after.len(), 1);
            assert_ne!(before, after);
            let warm_meshes = app.world().resource::<Assets<Mesh>>().len();
            for _ in 0..4 {
                app.update();
                assert_eq!(visible_neutral(&mut app), 1);
                assert_eq!(roots(&mut app), after);
                assert_eq!(app.world().resource::<Assets<Mesh>>().len(), warm_meshes);
                assert!(requests.try_recv().is_err());
            }
            // Same corrected tick, no model: clear rather than leave a ghost.
            assert_eq!(neutral_step(&mut app, 83, 6, None, 1), 0);
            assert!(roots(&mut app).is_empty());
        }
    }

    #[test]
    fn throttled_grid_catches_a_held_unpresented_snapshot_once() {
        use crate::perf::{PerformanceSettings, TileCadence};

        for cadence in [TileCadence::Low, TileCadence::Balanced] {
            let (mut app, requests, responses) = objective_viewer(false);
            app.insert_resource(PerformanceSettings::new(Some(60), cadence));
            assert_eq!(neutral_step(&mut app, 82, 4, Some(41), 1), 0);
            assert_eq!(requests.try_recv().unwrap().0, 41);
            responses.send(decoded(41, 1)).unwrap();
            app.update();
            app.update();
            assert_eq!(visible_neutral(&mut app), 1);

            // The first observation was deliberately throttled.
            assert_eq!(neutral_step(&mut app, 83, 4, Some(41), 0), 1);
            // Same integer tick but playback is still advancing: keep cadence.
            app.world_mut().resource_mut::<Director>().timeline.clock = 83.125;
            app.update();
            assert_eq!(visible_neutral(&mut app), 1);
            // Now hold the playhead with the exact same snapshot: no relatch.
            let stamp = app.world().resource::<Director>().timeline.particle_stamp();
            app.update();
            assert_eq!(visible_neutral(&mut app), 0);
            let assets = app.world().resource::<Assets<Mesh>>().len();
            for _ in 0..4 {
                app.update();
                assert_eq!(visible_neutral(&mut app), 0);
                assert_eq!(app.world().resource::<Director>().timeline.particle_stamp(), stamp);
                assert_eq!(app.world().resource::<Assets<Mesh>>().len(), assets);
                assert!(requests.try_recv().is_err());
            }

            // Same-index new serial must also get one paused catch-up, a cold
            // request and a ready replacement, never the old model resurrected.
            assert_eq!(neutral_step(&mut app, 84, 5, Some(42), 1), 0);
            assert!(requests.try_recv().is_err());
            app.update();
            assert_eq!(requests.try_recv().unwrap().0, 42);
            responses.send(decoded(42, 1)).unwrap();
            for _ in 0..3 {
                app.update();
            }
            assert_eq!(visible_neutral(&mut app), 1);
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn objective_fallback_negative_cache_and_broken_worker_do_not_spin() {
        let (mut app, requests, responses) = objective_viewer(false);
        assert_eq!(neutral_step(&mut app, 1, 4, Some(41), 1), 0);
        assert_eq!(requests.try_recv().unwrap().0, 41);
        responses.send(DecodeResult::Failed(41)).unwrap();
        for tick in 2..=4 {
            assert_eq!(neutral_step(&mut app, tick, 4, Some(41), 1), 0);
        }
        assert!(requests.try_recv().is_err());
        drop(requests);
        assert_eq!(neutral_step(&mut app, 5, 4, Some(42), 1), 0);
        let cache = app.world().resource::<VpkModelCache>();
        for id in [41, 42] {
            assert!(!cache.is_pending(id));
            assert!(matches!(cache.models.get(&id), Some(None)));
        }
    }

    #[test]
    fn vpk_parts_preserve_masks_across_multiple_draw_calls_per_mesh() {
        let DecodeResult::Loaded { mut render_model, mut meta, .. } = decoded(41, 1) else {
            unreachable!()
        };
        let first = render_model.primitives[0].clone();
        render_model.primitives.push(first.clone());
        render_model.primitives.push(source2_model::RenderPrimitive {
            mesh_group_mask: 2,
            ..first
        });
        meta.ref_mesh_group_masks = vec![1, 2];
        let parts = build_decoded_model(
            &render_model,
            &meta,
            &mut default(),
            &mut default(),
            &mut default(),
        )
            .unwrap().parts;
        assert_eq!(parts.iter().map(|p| p.mesh_group_mask).collect::<Vec<_>>(), [1, 1, 2]);
    }

    #[test]
    fn mounted_neutral_fallbacks_produce_visible_parts_in_both_modes() {
        use crate::source2_resource::resource_id;
        let (Some(path), Some(vpk)) = (pak01_path(), shared_pak01()) else {
            eprintln!("skipping mounted neutral models: no pak01");
            return;
        };
        for model in [
            "models/npc_units/neutral_dock_creature_01/neutral_dock_creature_01.vmdl",
            "models/npc_units/neutral_mushroom_small_01/neutral_mushroom_small_01.vmdl",
            "models/npc_units/neutral_park_watcher_01/neutral_park_watcher_01.vmdl",
            "models/npc_units/neutral_pigeon_cerberus/neutral_pigeon_cerberus.vmdl",
            "models/npc_units/neutral_street_trash_01/neutral_street_trash_01.vmdl",
        ] {
            let id = resource_id(model);
            let meta = read_vmdl_meta(&vpk, model);
            let render_model = source2_model::decode_model_render_model(&path, &compiled_path(model))
                .unwrap_or_else(|e| panic!("cannot decode {model}: {e:#}"));
            for focus in [false, true] {
                let (mut app, _, responses) = objective_viewer(focus);
                responses.send(DecodeResult::Loaded {
                    model_id: id,
                    render_model: render_model.clone(),
                    meta: meta.clone(),
                }).unwrap();
                neutral_step(&mut app, 1, 1, Some(id), u64::MAX);
                let visible = neutral_step(&mut app, 2, 1, Some(id), u64::MAX);
                assert!(visible > 0, "missing {model}, focus={focus}");
                eprintln!("neutral model={model} focus={focus} visible_parts={visible}");
            }
        }
    }

    #[test]
    #[ignore = "mounted VPK and isolated dependency test; exercise the real background worker"]
    fn mounted_worker_repaints_paused_neutrals_in_grid_and_focus() {
        use crate::source2_resource::resource_id;
        use std::{thread, time::{Duration, Instant}};

        let (mut app, _, _) = objective_viewer(false);
        let cache = VpkModelCache::default();
        assert!(cache.worker.is_some(), "mounted worker test requires local pak01");
        assert!(cache.models.is_empty());
        app.insert_resource(cache);
        let assets = [
            "models/npc_units/neutral_dock_creature_01/neutral_dock_creature_01.vmdl",
            "models/npc_units/neutral_mushroom_small_01/neutral_mushroom_small_01.vmdl",
            "models/npc_units/neutral_pigeon_cerberus/neutral_pigeon_cerberus.vmdl",
            "models/npc_units/neutral_park_watcher_01/neutral_park_watcher_01.vmdl",
            "models/npc_units/neutral_street_trash_01/neutral_street_trash_01.vmdl",
        ];
        let stop = Instant::now() + Duration::from_secs(30);
        for (i, model) in assets.into_iter().enumerate() {
            let id = resource_id(model);
            let serial = i as u32 + 1;
            app.world_mut().resource_mut::<Director>().focus = false;
            neutral_step(&mut app, 82, serial, Some(id), u64::MAX);
            // Do not advance playhead or relatch while the worker is decoding.
            let parts = loop {
                let visible = visible_neutral(&mut app);
                if visible > 0 {
                    break visible;
                }
                let cache = app.world().resource::<VpkModelCache>();
                assert!(!matches!(cache.models.get(&id), Some(None)), "decode failed: {model}");
                assert!(Instant::now() < stop, "worker did not produce visible parts: {model}");
                thread::sleep(Duration::from_millis(5));
                app.update();
            };
            assert!(app.world().resource::<VpkModelCache>().models.get(&id).is_some_and(Option::is_some));
            app.world_mut().resource_mut::<Director>().focus = true;
            app.update();
            assert_eq!(visible_neutral(&mut app), parts, "Focus did not use the warm model: {model}");
            assert_eq!(neutral_step(&mut app, 82, serial, Some(id), 0), 0);
            assert_eq!(neutral_step(&mut app, 82, serial, None, u64::MAX), 0);
        }
    }

    // Counterexample uses either scene route's common PropKey with an injected
    // warm model, so asynchronous I/O cannot hide the stale root.
    #[test]
    fn world_prop_reentry_retires_stale_root_without_a_rendered_gap() {
        use crate::match_state::world_props::WorldProp;
        use world_props::DynamicWorldProp;

        fn sample(app: &mut App, tick: i32, prop: WorldProp) -> (Entity, bool) {
            {
                let mut director = app.world_mut().resource_mut::<Director>();
                director.timeline.clock = f64::from(tick);
                director.timeline.latch(&Frame {
                    tick,
                    world_props: vec![prop],
                    players: vec![],
                    effects: vec![],
                    objectives: vec![],
                    projectiles: vec![],
                    links: vec![],
                    native_particles: vec![],
                    world_effects: vec![],
                    pickups: vec![],
                    urns: vec![],
                    urn_return: None,
                    rifts: vec![],
                    match_time_secs: None,
                });
            }
            app.update();
            let world = app.world_mut();
            let mut roots = world.query_filtered::<Entity, With<DynamicWorldProp>>();
            let root = roots.single(world).expect("exactly one current model root");
            let mut parts = world.query_filtered::<(&ChildOf, &InheritedVisibility), With<Mesh3d>>();
            let mut parts = parts.iter(world).filter(|(parent, _)| parent.parent() == root);
            let visible = parts.next().expect("warm model scene part").1.get();
            assert!(parts.next().is_none(), "one mesh, no other owner");
            (root, visible)
        }

        for focus in [false, true] {
            let (mut app, requests, responses) = viewer();
            app.world_mut().resource_mut::<Director>().focus = focus;
            responses.send(decoded(41, 1)).unwrap();
            let p = WorldProp {
                entity_index: 73, serial: 7, visible_since: 100, model: 41,
                position: [10., 20., 30.], rotation: None, scale: 1., team: 0,
                render_color: [255; 4], translucent: false, mesh_group_mask: 1,
            };
            let (before, shown) = sample(&mut app, 120, p);
            assert!(shown);
            assert_eq!(sample(&mut app, 120, p), (before, true));
            // An appearance update on the same lifetime may hide a part but
            // should not create a replacement root. The VPK control passes.
            assert_eq!(sample(&mut app, 120, WorldProp { mesh_group_mask: 0, ..p }), (before, false));

            let reused = WorldProp { serial: 8, visible_since: 120, ..p };
            let (new_serial, shown) = sample(&mut app, 121, reused);
            assert!(shown);
            assert_ne!(before, new_serial, "an actual serial replacement already reallocates once");
            assert!(app.world().get::<DynamicWorldProp>(before).is_none());
            assert_eq!(sample(&mut app, 121, reused), (new_serial, true));

            // PVS leave/re-entry happened between samples; no absent scene
            // frame was rendered. Same index/serial/model, new visible interval.
            let (reentered, shown) = sample(&mut app, 121, WorldProp { visible_since: 121, ..reused });
            assert!(shown);
            assert!(requests.try_recv().is_err(), "warm model must not trigger I/O");
            assert_ne!(new_serial, reentered, "must revoke the root at exact visibility-lifetime change");
            assert!(app.world().get::<DynamicWorldProp>(new_serial).is_none());
        }
    }

    #[test]
    fn hero_override_handoff_has_one_visible_mesh_through_decode() {
        let (mut app, requests, responses) = viewer();
        let normal = step(&mut app, 1, vec![player(None)]);
        let cold = step(&mut app, 2, vec![player(Some(41))]);
        assert_eq!(requests.try_recv().unwrap().0, 41);
        let pending = step(&mut app, 3, vec![player(Some(41))]);
        assert!(requests.try_recv().is_err());
        responses.send(decoded(41, 1)).unwrap();
        let warm = step(&mut app, 4, vec![player(Some(41))]);
        let ordinary = step(&mut app, 5, vec![player(None)]);
        let frames = [normal, cold, pending, warm, ordinary];
        assert_eq!(frames.map(|[base, replacement]| base + replacement), [1; 5]);
        assert_eq!(frames, [[1, 0], [1, 0], [1, 0], [0, 1], [1, 0]]);
    }

    #[test]
    fn hero_override_handoff_rejects_stale_failed_missing_and_masked_models() {
        let (mut app, _requests, responses) = viewer();
        responses.send(decoded(41, 1)).unwrap();
        step(&mut app, 100, vec![player(None)]);
        assert_eq!(step(&mut app, 101, vec![player(Some(41))]), [0, 1]);
        assert_eq!(step(&mut app, 102, vec![player(Some(42))]), [1, 0]);
        responses.send(DecodeResult::Failed(42)).unwrap();
        assert_eq!(step(&mut app, 103, vec![player(Some(42))]), [1, 0]);
        assert_eq!(step(&mut app, 104, vec![player(Some(42))]), [1, 0]);
        assert_eq!(step(&mut app, 105, vec![player(Some(41))]), [0, 1]);
        assert_eq!(step(&mut app, 10, vec![player(Some(99))]), [1, 0]);
        responses.send(decoded(43, 0)).unwrap();
        assert_eq!(step(&mut app, 11, vec![player(Some(43))]), [1, 0]);
        let changed = Player {
            hero: 2,
            pawn_index: 202,
            ..player(Some(41))
        };
        assert_eq!(step(&mut app, 12, vec![changed]), [0, 1]);
        assert_eq!(step(&mut app, 13, vec![]), [0, 0]);
    }

    #[test]
    fn hero_override_handoff_keeps_explicit_hide_and_corpse_rules() {
        // Slot one's background and fill remain useful over a visible
        // replacement, but neither may reveal an explicitly hidden pawn.
        fn health_parts(app: &mut App) -> usize {
            let world = app.world_mut();
            let hp = RenderLayers::layer(1 + crate::SLOT_COUNT);
            let mut meshes =
                world.query_filtered::<(&InheritedVisibility, &RenderLayers), With<Mesh3d>>();
            meshes
                .iter(world)
                .filter(|(visible, layers)| visible.get() && layers.intersects(&hp))
                .count()
        }

        let (mut app, _requests, responses) = viewer();
        responses.send(decoded(41, 1)).unwrap();
        let hidden = Player {
            hidden: true,
            ..player(Some(41))
        };
        assert_eq!(step(&mut app, 1, vec![hidden.clone()]), [0, 0]);
        assert_eq!(health_parts(&mut app), 0);
        assert_eq!(step(&mut app, 2, vec![player(Some(41))]), [0, 1]);
        assert_eq!(health_parts(&mut app), 2);
        assert_eq!(step(&mut app, 3, vec![hidden.clone()]), [0, 0]);
        assert_eq!(health_parts(&mut app), 0);
        let dead = Player { hp: 0, ..hidden };
        assert_eq!(step(&mut app, 4, vec![dead.clone()]), [0, 0]);
        assert_eq!(health_parts(&mut app), 0);
        assert_eq!(step(&mut app, 1000, vec![dead]), [0, 0]);
        assert_eq!(health_parts(&mut app), 0);
        assert_eq!(step(&mut app, 1001, vec![player(None)]), [1, 0]);
        assert_eq!(health_parts(&mut app), 2);
    }
}
