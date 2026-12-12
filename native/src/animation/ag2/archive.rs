use crate::source2_resource::resource_id;
use anyhow::{Context as _, Result, anyhow};
use bevy::prelude::{Quat, Vec3};
use source2_model::{
    kv3::{KvValue, parse as decode_kv3},
    resource::Resource as S2Resource,
    vpk_extract::VpkArchive,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[inline]
pub(crate) fn norm_quat(q: Quat) -> Quat {
    let len_sq = q.length_squared();
    if len_sq.is_finite() && len_sq > 1e-12 {
        q / len_sq.sqrt()
    } else {
        Quat::IDENTITY
    }
}

/// One bone's transform in raw Source 2 coordinates (Z-up, inches, uniform scale).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SourceTransform {
    pub(crate) pos: Vec3,
    pub(crate) scale: f32,
    pub(crate) rot: Quat,
}

impl Default for SourceTransform {
    fn default() -> Self {
        Self {
            pos: Vec3::ZERO,
            scale: 1.0,
            rot: Quat::IDENTITY,
        }
    }
}

impl SourceTransform {
    pub(crate) const ZERO_ADDITIVE: Self = Self {
        pos: Vec3::ZERO,
        scale: 0.0,
        rot: Quat::IDENTITY,
    };

    #[inline]
    pub(crate) fn mul(self, rhs: Self) -> Self {
        Self {
            pos: self.pos + (self.rot * rhs.pos) * self.scale,
            scale: self.scale * rhs.scale,
            rot: (self.rot * rhs.rot).normalize(),
        }
    }

    #[inline]
    pub(crate) fn inverse(self) -> Self {
        let inv_rot = self.rot.conjugate();
        let inv_scale = if self.scale.abs() > 1e-6 {
            1.0 / self.scale
        } else {
            1.0
        };
        Self {
            pos: -(inv_rot * self.pos) * inv_scale,
            scale: inv_scale,
            rot: inv_rot,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BoneMaskDef {
    #[allow(dead_code)]
    pub(crate) id: String,
    pub(crate) weights: Vec<f32>,
}

#[derive(Clone, Debug)]
pub(crate) struct Ag2Skeleton {
    #[allow(dead_code)]
    pub(crate) path: String,
    pub(crate) bone_names: Vec<String>,
    pub(crate) parent_indices: Vec<i32>,
    pub(crate) reference_pose: Vec<SourceTransform>,
    pub(crate) masks: Vec<BoneMaskDef>,
    pub(crate) bone_by_lower: HashMap<String, usize>,
}

impl Ag2Skeleton {
    pub(crate) fn bone_index_bits(&self) -> u32 {
        bit_length(self.bone_names.len())
    }

    pub(crate) fn mask_index_bits(&self) -> u32 {
        bit_length(self.masks.len())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuantRange {
    pub(crate) start: f32,
    pub(crate) length: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TrackSetting {
    pub(crate) translation: [QuantRange; 3],
    pub(crate) scale: QuantRange,
    pub(crate) constant_rotation: Quat,
    pub(crate) rotation_static: bool,
    pub(crate) translation_static: bool,
    pub(crate) scale_static: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Ag2Clip {
    #[allow(dead_code)]
    pub(crate) path: String,
    pub(crate) frame_count: usize,
    #[allow(dead_code)]
    pub(crate) duration: f32,
    pub(crate) additive: bool,
    pub(crate) compressed_pose_data: Vec<u8>,
    pub(crate) compressed_pose_offsets: Vec<usize>,
    pub(crate) track_settings: Vec<TrackSetting>,
}

// A 6774 recording can use seven-bit TwoBoneIK indices with this 6912
// graph. A resource ID alone identifies a path, not its contents.
const IK_GRAPH: u64 = 0xfb5a_3d4f_8f2a_2566;
const IK_PAIRS: [(usize, &str, usize, &str); 4] = [
    (23, "hand_R", 8, "weaponHand_R"),
    (19, "hand_L", 6, "weaponHand_L"),
    (42, "ankle_R", 4, "leg_R_IKTARGET"),
    (39, "ankle_L", 2, "leg_L_IKTARGET"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IkWireLayout {
    Native,
    AllowLegacy7,
}

#[derive(Clone)]
struct CachedSkeleton {
    rig: Arc<Ag2Skeleton>,
    dependency_hash: Option<i64>,
}

impl IkWireLayout {
    fn for_graph(key: &GraphKey, matches_nodes: bool, skel: &CachedSkeleton) -> Self {
        let rig = &skel.rig;
        if key.graph_id == IK_GRAPH
            && key.external_graphs.is_empty()
            && key.external_clips.is_empty()
            && matches_nodes
            && skel.dependency_hash == Some(2_462_997_097)
            && rig.path == "models/heroes_staging/kelvin_v2/maya/kelvin.vnmskel"
            && rig.bone_names.len() == 170
            && IK_PAIRS.iter().all(|&(e, effector, t, target)| {
                rig.bone_names[e] == effector && rig.bone_names[t] == target
            })
        {
            Self::AllowLegacy7
        } else {
            Self::Native
        }
    }
}

// Verify the complete ordered set, not just presence of a known hand.
// An additional, indirect or malformed effector makes the shorter prefix ambiguous.
fn matches_ik_nodes(root: &KvValue) -> bool {
    let Some(nodes) = root.get("m_nodes").and_then(KvValue::as_array) else {
        return false;
    };
    nodes.iter()
        .filter(|node| {
            node.get("_class").and_then(KvValue::as_string) == Some("CNmTwoBoneIKNode::CDefinition")
        })
        .map(|node| {
            let idx = node.get("m_nEffectorTargetNodeIdx")?.as_u32()?;
            let target = nodes.get(idx as usize)?;
            let value = target.get("m_value")?;
            if target.get("_class")?.as_string()? != "CNmConstTargetNode::CDefinition"
                || node.get("m_bIsTargetInWorldSpace")?.as_bool()?
                || !value.get("m_bIsSet")?.as_bool()?
                || !value.get("m_bIsBoneTarget")?.as_bool()?
                || value.get("m_bHasOffsets")?.as_bool()?
            {
                return None;
            }
            Some((
                node.get("m_effectorBoneID")?.as_string()?,
                value.get("m_boneID")?.as_string()?,
            ))
        })
        .eq(IK_PAIRS.map(|(_, effector, _, target)| Some((effector, target))))
}

#[derive(Clone, Debug)]
pub(crate) struct Ag2Graph {
    pub(super) ik_wire: IkWireLayout,
    #[allow(dead_code)]
    pub(crate) path: String,
    pub(crate) skeleton: Arc<Ag2Skeleton>,
    /// Linear resource table in exact native AG2 serialization order.
    pub(crate) resources: Vec<String>,
}

impl Ag2Graph {
    pub(crate) fn resource_index_bits(&self) -> u32 {
        bit_length(self.resources.len())
    }
}

#[derive(Hash, PartialEq, Eq, Clone)]
pub(crate) struct GraphKey {
    pub(crate) graph_id: u64,
    pub(crate) external_graphs: Vec<u64>,
    pub(crate) external_clips: Vec<u64>,
}

struct RawGraphInfo {
    matches_ik_nodes: bool,
    skeleton: Option<String>,
    resources: Vec<String>,
}

pub(crate) struct Ag2Archive {
    vpk: Arc<VpkArchive>,
    by_id: HashMap<u64, String>,
    raw_graphs: HashMap<String, RawGraphInfo>,
    graphs: HashMap<GraphKey, Option<Arc<Ag2Graph>>>,
    skeletons: HashMap<String, Option<CachedSkeleton>>,
    clips: HashMap<String, Option<Arc<Ag2Clip>>>,
}

impl Ag2Archive {
    pub(crate) fn open_default() -> Option<Self> {
        let vpk = crate::vpk::shared_pak01()?;
        Some(Self::from_vpk(vpk))
    }

    pub(crate) fn from_vpk(vpk: Arc<VpkArchive>) -> Self {
        let mut by_id = HashMap::new();
        for entry in vpk.list_entries() {
            let lower = entry.replace('\\', "/").to_ascii_lowercase();
            if let Some(canonical) = lower
                .strip_suffix("_c")
                .filter(|p| p.ends_with(".vnmgraph") || p.ends_with(".vnmclip"))
            {
                by_id.insert(resource_id(canonical), canonical.to_owned());
            }
        }
        Self {
            vpk,
            by_id,
            raw_graphs: HashMap::new(),
            graphs: HashMap::new(),
            skeletons: HashMap::new(),
            clips: HashMap::new(),
        }
    }

    pub(crate) fn graph(
        &mut self,
        graph_id: u64,
        external_graphs: Option<&[u64]>,
        external_clips: Option<&[u64]>,
    ) -> Option<Arc<Ag2Graph>> {
        let key = GraphKey {
            graph_id,
            external_graphs: external_graphs.unwrap_or_default().to_vec(),
            external_clips: external_clips.unwrap_or_default().to_vec(),
        };
        if let Some(cached) = self.graphs.get(&key) {
            return cached.clone();
        }
        let loaded = self.build_graph(&key).ok().map(Arc::new);
        self.graphs.insert(key, loaded.clone());
        loaded
    }

    pub(crate) fn clip(&mut self, canonical_path: &str) -> Option<Arc<Ag2Clip>> {
        if let Some(cached) = self.clips.get(canonical_path) {
            return cached.clone();
        }
        let loaded = self.load_clip(canonical_path).ok().map(Arc::new);
        self.clips
            .insert(canonical_path.to_owned(), loaded.clone());
        loaded
    }

    #[cfg(test)]
    pub(crate) fn hero_graph_ids(&self) -> Vec<(u64, String)> {
        let mut out: Vec<(u64, String)> = self
            .by_id
            .iter()
            .filter(|(_, path)| {
                path.starts_with("animgraphs/animgraph2/hero/hero.vnmgraph+")
                    && path.ends_with(".vnmgraph")
            })
            .filter(|(_, path)| {
                self.load_raw_graph(path)
                    .ok()
                    .and_then(|g| g.skeleton)
                    .is_some_and(|skel| self.vpk.extract_entry(&crate::vpk::compiled_path(&skel)).is_ok())
            })
            .map(|(&id, path)| (id, path.clone()))
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    fn build_graph(&mut self, key: &GraphKey) -> Result<Ag2Graph> {
        let primary_path = self
            .by_id
            .get(&key.graph_id)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown AG2 graph id {:016x}", key.graph_id))?;

        let mut order = Vec::new();
        let mut seen = HashSet::new();
        self.collect_graph_resources(&primary_path, &mut seen, &mut order)?;
        for &ext_id in &key.external_graphs {
            if let Some(ext_path) = self.by_id.get(&ext_id).cloned() {
                self.collect_graph_resources(&ext_path, &mut seen, &mut order)?;
            }
        }

        let mut table = build_native_resource_table(&order);
        for &clip_id in &key.external_clips {
            if let Some(clip_path) = self.by_id.get(&clip_id).cloned()
                && seen.insert(clip_path.clone())
            {
                table.push(clip_path);
            }
        }

        let skel_path = self
            .raw_graphs
            .get(&primary_path)
            .and_then(|g| g.skeleton.clone())
            .ok_or_else(|| anyhow!("AG2 graph {primary_path} has no m_skeleton"))?;
        let skeleton = self
            .skeleton(&skel_path)
            .ok_or_else(|| anyhow!("Failed to load AG2 skeleton {skel_path}"))?;

        let ik_wire = IkWireLayout::for_graph(
            key,
            self.raw_graphs[&primary_path].matches_ik_nodes,
            &skeleton,
        );
        Ok(Ag2Graph {
            ik_wire,
            path: primary_path,
            skeleton: skeleton.rig,
            resources: table,
        })
    }

    fn collect_graph_resources(
        &mut self,
        canonical_path: &str,
        seen: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) -> Result<()> {
        if !self.raw_graphs.contains_key(canonical_path) {
            let info = self.load_raw_graph(canonical_path)?;
            self.raw_graphs.insert(canonical_path.to_owned(), info);
        }
        let resources = self.raw_graphs[canonical_path].resources.clone();
        for res in resources {
            if !seen.insert(res.clone()) {
                continue;
            }
            order.push(res.clone());
            if res.ends_with(".vnmgraph") {
                let _ = self.collect_graph_resources(&res, seen, order);
            }
        }
        Ok(())
    }

    fn load_raw_graph(&self, canonical_path: &str) -> Result<RawGraphInfo> {
        let root = self.parse_kv3_data(canonical_path)?;
        let skeleton = root
            .get("m_skeleton")
            .and_then(KvValue::as_string)
            .map(normalize_canonical_path);
        let resources = root
            .get("m_resources")
            .and_then(KvValue::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(KvValue::as_string)
                    .map(normalize_canonical_path)
                    .collect()
            })
            .unwrap_or_default();
        Ok(RawGraphInfo {
            matches_ik_nodes: resource_id(canonical_path) == IK_GRAPH && matches_ik_nodes(&root),
            skeleton,
            resources,
        })
    }

    fn skeleton(&mut self, canonical_path: &str) -> Option<CachedSkeleton> {
        if let Some(cached) = self.skeletons.get(canonical_path) {
            return cached.clone();
        }
        let loaded = self.load_skeleton(canonical_path).ok();
        self.skeletons
            .insert(canonical_path.to_owned(), loaded.clone());
        loaded
    }

    fn load_skeleton(&self, canonical_path: &str) -> Result<CachedSkeleton> {
        let root = self.parse_kv3_data(canonical_path)?;
        let bone_names: Vec<String> = root
            .get("m_boneIDs")
            .and_then(KvValue::as_array)
            .ok_or_else(|| anyhow!("Skeleton {canonical_path} missing m_boneIDs"))?
            .iter()
            .filter_map(KvValue::as_string)
            .map(str::to_owned)
            .collect();
        let parent_indices: Vec<i32> = root
            .get("m_parentIndices")
            .and_then(KvValue::as_array)
            .ok_or_else(|| anyhow!("Skeleton {canonical_path} missing m_parentIndices"))?
            .iter()
            .filter_map(KvValue::as_i64)
            .map(|v| v as i32)
            .collect();
        if bone_names.len() != parent_indices.len() {
            anyhow::bail!("Skeleton {canonical_path} bone/parent length mismatch");
        }
        let mut bone_by_lower = HashMap::with_capacity(bone_names.len());
        for (idx, name) in bone_names.iter().enumerate() {
            bone_by_lower.insert(name.to_ascii_lowercase(), idx);
        }

        let mut reference_pose = vec![SourceTransform::default(); bone_names.len()];
        if let Some(entries) = root
            .get("m_parentSpaceReferencePose")
            .and_then(KvValue::as_array)
        {
            for (slot, entry) in reference_pose.iter_mut().zip(entries) {
                if let Some(values) = entry.as_array()
                    && values.len() >= 8
                {
                    let mut f = [0.0f32; 8];
                    if values.iter().take(8).enumerate().all(|(i, v)| {
                        if let Some(n) = kv_f32(v) {
                            f[i] = n;
                            true
                        } else {
                            false
                        }
                    }) {
                        *slot = SourceTransform {
                            pos: Vec3::new(f[0], f[1], f[2]),
                            scale: f[3],
                            rot: norm_quat(Quat::from_xyzw(f[4], f[5], f[6], f[7])),
                        };
                    }
                }
            }
        }

        let mut masks = Vec::new();
        if let Some(defs) = root.get("m_maskDefinitions").and_then(KvValue::as_array) {
            for def in defs {
                let id = def
                    .get("m_ID")
                    .and_then(KvValue::as_string)
                    .unwrap_or_default()
                    .to_owned();
                let mut authored: HashMap<usize, f32> = HashMap::new();
                if let Some(list) = def.get("m_primaryWeightList") {
                    let ids = list.get("m_boneIDs").and_then(KvValue::as_array);
                    let weights = list.get("m_weights").and_then(KvValue::as_array);
                    if let (Some(ids), Some(weights)) = (ids, weights) {
                        for (bone_val, weight_val) in ids.iter().zip(weights) {
                            if let (Some(bname), Some(w)) =
                                (bone_val.as_string(), kv_f32(weight_val))
                                && let Some(&bidx) = bone_by_lower.get(&bname.to_ascii_lowercase())
                            {
                                authored.insert(bidx, w.clamp(0.0, 1.0));
                            }
                        }
                    }
                }
                let weights = resolve_bone_mask(&parent_indices, &authored);
                masks.push(BoneMaskDef { id, weights });
            }
        }

        let rig = Ag2Skeleton {
            path: canonical_path.to_owned(),
            bone_names,
            parent_indices,
            reference_pose,
            masks,
            bone_by_lower,
        };
        Ok(CachedSkeleton {
            rig: Arc::new(rig),
            dependency_hash: root.get("m_nSpecialDependencyHash").and_then(KvValue::as_i64),
        })
    }

    fn load_clip(&self, canonical_path: &str) -> Result<Ag2Clip> {
        let root = self.parse_kv3_data(canonical_path)?;
        let frame_count = root
            .get("m_nNumFrames")
            .and_then(KvValue::as_i64)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| anyhow!("Clip {canonical_path} missing m_nNumFrames"))?;
        let duration = root
            .get("m_flDuration")
            .and_then(kv_f32)
            .unwrap_or(0.0);
        let additive = root
            .get("m_bIsAdditive")
            .and_then(KvValue::as_bool)
            .unwrap_or(false);
        let compressed_pose_data = match root.get("m_compressedPoseData") {
            Some(KvValue::Binary(bytes)) => bytes.clone(),
            _ => anyhow::bail!("Clip {canonical_path} missing m_compressedPoseData"),
        };
        let compressed_pose_offsets: Vec<usize> = root
            .get("m_compressedPoseOffsets")
            .and_then(KvValue::as_array)
            .ok_or_else(|| anyhow!("Clip {canonical_path} missing m_compressedPoseOffsets"))?
            .iter()
            .filter_map(KvValue::as_i64)
            .filter_map(|v| usize::try_from(v).ok())
            .collect();
        if compressed_pose_offsets.len() != frame_count {
            anyhow::bail!(
                "Clip {canonical_path} offset count {} != frame count {frame_count}",
                compressed_pose_offsets.len()
            );
        }
        let tracks_kv = root
            .get("m_trackCompressionSettings")
            .and_then(KvValue::as_array)
            .ok_or_else(|| anyhow!("Clip {canonical_path} missing m_trackCompressionSettings"))?;
        let mut track_settings = Vec::with_capacity(tracks_kv.len());
        for entry in tracks_kv {
            track_settings.push(parse_track_setting(entry)?);
        }
        Ok(Ag2Clip {
            path: canonical_path.to_owned(),
            frame_count,
            duration,
            additive,
            compressed_pose_data,
            compressed_pose_offsets,
            track_settings,
        })
    }

    fn parse_kv3_data(&self, canonical_path: &str) -> Result<KvValue> {
        crate::vpk::read_kv3(&self.vpk, canonical_path)
    }
}

fn normalize_canonical_path(path: &str) -> String {
    crate::vpk::normalize_canonical(path)
}

fn kv_f32(value: &KvValue) -> Option<f32> {
    match value {
        KvValue::Float(v) => Some(*v as f32),
        KvValue::Int(v) => Some(*v as f32),
        KvValue::UInt(v) => Some(*v as f32),
        _ => None,
    }
}

fn parse_quant_range(entry: &KvValue, key: &str) -> QuantRange {
    let obj = entry.get(key);
    QuantRange {
        start: obj
            .and_then(|o| o.get("m_flRangeStart"))
            .and_then(kv_f32)
            .unwrap_or(0.0),
        length: obj
            .and_then(|o| o.get("m_flRangeLength"))
            .and_then(kv_f32)
            .unwrap_or(0.0),
    }
}

fn parse_track_setting(entry: &KvValue) -> Result<TrackSetting> {
    let constant_rotation = entry
        .get("m_constantRotation")
        .and_then(KvValue::as_array)
        .filter(|arr| arr.len() >= 4)
        .and_then(|arr| {
            Some(
                norm_quat(Quat::from_xyzw(
                    kv_f32(&arr[0])?,
                    kv_f32(&arr[1])?,
                    kv_f32(&arr[2])?,
                    kv_f32(&arr[3])?,
                )),
            )
        })
        .unwrap_or(Quat::IDENTITY);
    Ok(TrackSetting {
        translation: [
            parse_quant_range(entry, "m_translationRangeX"),
            parse_quant_range(entry, "m_translationRangeY"),
            parse_quant_range(entry, "m_translationRangeZ"),
        ],
        scale: parse_quant_range(entry, "m_scaleRange"),
        constant_rotation,
        rotation_static: entry
            .get("m_bIsRotationStatic")
            .and_then(KvValue::as_bool)
            .unwrap_or(true),
        translation_static: entry
            .get("m_bIsTranslationStatic")
            .and_then(KvValue::as_bool)
            .unwrap_or(true),
        scale_static: entry
            .get("m_bIsScaleStatic")
            .and_then(KvValue::as_bool)
            .unwrap_or(true),
    })
}

/// Expand sparse authored weights along the skeleton hierarchy.
///
/// Where gradients overlap, the viewer prefers the nearest authored descendant,
/// breaking ties by lower bone index. This is a deterministic fallback, not a
/// verified native conflict rule.
pub(super) fn resolve_bone_mask(parents: &[i32], authored: &HashMap<usize, f32>) -> Vec<f32> {
    let count = parents.len();
    if authored.is_empty() {
        return vec![1.0; count];
    }
    let mut result = vec![0.0; count];
    let mut distance = vec![usize::MAX; count];
    let mut chain = Vec::new();

    // Pass 1: interpolate each authored bone to its nearest authored ancestor.
    // Visit in index order so a strictly shorter path is required to replace a winner.
    for (bone, &parent) in parents.iter().enumerate() {
        let Some(&to) = authored.get(&bone) else {
            continue;
        };
        result[bone] = to;
        distance[bone] = 0;
        chain.clear();
        let mut cur = parent;
        while cur >= 0 {
            let ci = cur as usize;
            if let Some(&from) = authored.get(&ci) {
                let steps = (chain.len() + 1) as f32;
                for (step, &idx) in chain.iter().enumerate() {
                    let hops = step + 1;
                    if hops < distance[idx] {
                        distance[idx] = hops;
                        result[idx] = to + (from - to) * hops as f32 / steps;
                    }
                }
                break;
            }
            chain.push(ci);
            cur = parents[ci];
        }
    }

    // Pass 2: unresolved bones inherit top-down, defaulting to zero above authored bones.
    for (bone, &parent) in parents.iter().enumerate() {
        if distance[bone] == usize::MAX && parent >= 0 && (parent as usize) < bone {
            result[bone] = result[parent as usize];
        }
    }

    result
}

#[cfg(test)]
mod bone_mask_tests {
    use super::{HashMap, resolve_bone_mask};

    #[test]
    fn nearest_authored_descendant_wins_only_on_the_shared_path() {
        let mut authored = HashMap::from([(0, 0.0), (3, 0.0), (4, 0.0)]);
        // Make the old last-writer rule choose the longer path for every hash seed.
        // Swap roles next to exercise both index orders without moving any keys.
        let mut leaves = authored.keys().copied().filter(|&bone| bone != 0);
        let first = leaves.next().unwrap();
        let last = leaves.next().unwrap();
        for (near, far) in [(first, last), (last, first)] {
            let mut parents = [-1, 0, 1, 1, 1];
            parents[far] = 2;
            *authored.get_mut(&near).unwrap() = 0.0;
            *authored.get_mut(&far).unwrap() = 1.0;

            let weights = resolve_bone_mask(&parents, &authored);
            assert_eq!(weights[0], 0.0);
            assert_eq!(weights[1], 0.0);
            assert!((weights[2] - 2.0 / 3.0).abs() < 1e-6);
            assert_eq!(weights[near], 0.0);
            assert_eq!(weights[far], 1.0);
        }
    }

    #[test]
    fn ties_favor_lower_index_without_changing_independent_branches() {
        // Leaves 2 and 3 compete at 1. The 0 -> 4 -> 5 gradient is independent.
        // Unauthored leaves 6 and 7 inherit from 1 and 5 respectively.
        let parents = [-1, 0, 1, 1, 0, 4, 1, 5];
        for (low, high) in [(0.25, 1.0), (1.0, 0.25)] {
            let authored = HashMap::from([(0, 0.5), (2, low), (3, high), (5, 0.0)]);
            let mid = (0.5 + low) * 0.5;
            assert_eq!(
                resolve_bone_mask(&parents, &authored),
                [0.5, mid, low, high, 0.25, 0.0, mid, 0.0]
            );
        }
    }
}

#[inline]
pub(crate) fn bit_length(count: usize) -> u32 {
    if count == 0 {
        0
    } else {
        usize::BITS - count.leading_zeros()
    }
}

/// Matches `animationsystem.dll` `CNmTaskSerializationContext::RebuildResourceTable` (`0x3a3bb0`).
fn murmur3_finish_30(mut value: u64) -> usize {
    value = (value ^ (value >> 33)).wrapping_mul(0xff51afd7ed558ccd);
    value = (value ^ (value >> 33)).wrapping_mul(0xc4ceb9fe1a85ec53);
    ((value ^ (value >> 33)) & 0x3fff_ffff) as usize
}

fn build_native_resource_table(order: &[String]) -> Vec<String> {
    if order.is_empty() {
        return Vec::new();
    }
    let hashes: Vec<usize> = order
        .iter()
        .map(|path| murmur3_finish_30(resource_id(path)))
        .collect();
    let mut slots: Vec<Option<usize>> = Vec::new();
    let mut count = 0usize;

    let insert = |slots: &mut [Option<usize>], entry: usize| {
        let mask = slots.len() - 1;
        let home = hashes[entry] & mask;
        if let Some(current) = slots[home] {
            let mut probe = hashes[current] & mask;
            while slots[probe].is_some() {
                probe = (probe + 1) & mask;
            }
            slots[probe] = Some(current);
        }
        slots[home] = Some(entry);
    };

    for entry in 0..order.len() {
        if (count + 1) * 4 > slots.len() * 3 {
            let old = std::mem::take(&mut slots);
            let min_cap = ((count + 1) * 4) / 3;
            let size = 32usize.max(min_cap.next_power_of_two());
            slots = vec![None; size];
            for existing in old.into_iter().rev().flatten() {
                insert(&mut slots, existing);
            }
        }
        insert(&mut slots, entry);
        count += 1;
    }

    slots
        .into_iter()
        .flatten()
        .map(|idx| order[idx].clone())
        .collect()
}

#[cfg(test)]
#[test]
fn ik_wire_tests_verify_mounted_graph_and_reject_ambiguous_evidence() {
    let Some(mut archive) = Ag2Archive::open_default() else {
        return;
    };
    let graph = archive.graph(IK_GRAPH, None, None).unwrap();
    let mut skel = archive.skeleton(&graph.skeleton.path).unwrap();
    if skel.dependency_hash != Some(2_462_997_097) {
        assert_eq!(graph.ik_wire, IkWireLayout::Native);
        return;
    }
    assert_eq!(graph.ik_wire, IkWireLayout::AllowLegacy7);
    let mut key = GraphKey {
        graph_id: IK_GRAPH,
        external_graphs: vec![],
        external_clips: vec![],
    };
    let native = IkWireLayout::Native;
    assert_eq!(IkWireLayout::for_graph(&key, false, &skel), native);
    key.graph_id ^= 1;
    assert_eq!(IkWireLayout::for_graph(&key, true, &skel), native);
    key.graph_id = IK_GRAPH;
    skel.dependency_hash = None;
    assert_eq!(IkWireLayout::for_graph(&key, true, &skel), native);
    skel.dependency_hash = Some(2_462_997_097);
    let mut other = skel.clone();
    Arc::make_mut(&mut other.rig).path.push_str(".other");
    assert_eq!(IkWireLayout::for_graph(&key, true, &other), native);
    let mut shorter = skel.clone();
    Arc::make_mut(&mut shorter.rig).bone_names.pop();
    assert_eq!(IkWireLayout::for_graph(&key, true, &shorter), native);
    Arc::make_mut(&mut skel.rig).bone_names.swap(39, 42);
    assert_eq!(IkWireLayout::for_graph(&key, true, &skel), native);

    // An extra authored effector invalidates the proof, even with all
    // four expected pairs present. No ambiguous node may be skipped.
    let mut root = archive.parse_kv3_data(&graph.path).unwrap();
    let KvValue::Object(fields) = &mut root else {
        panic!("missing graph fields");
    };
    let Some(KvValue::Array(nodes)) = fields.get_mut("m_nodes") else {
        panic!("missing graph nodes");
    };
    let mut extra = nodes[54].clone();
    let KvValue::Object(node) = &mut extra else {
        panic!("missing IK fields");
    };
    node.insert("m_effectorBoneID".into(), KvValue::String(skel.rig.bone_names[147].clone()));
    nodes.push(extra);
    assert!(!matches_ik_nodes(&root));
}
