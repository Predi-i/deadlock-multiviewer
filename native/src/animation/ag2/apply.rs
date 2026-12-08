use super::{
    archive::{Ag2Skeleton, SourceTransform},
    eval::Ag2Pose,
};
use bevy::prelude::*;
use std::collections::HashMap;

/// Exact right-handed basis rotation VRF applies when converting Source 2 Z-up (+X forward, +Y left, +Z up)
/// to glTF Y-up (+Z forward, +X left, +Y up): `Quat(-0.5, -0.5, -0.5, 0.5)`.
const R_VRF: Quat = Quat::from_xyzw(-0.5, -0.5, -0.5, 0.5);
const METERS_PER_INCH: f32 = 0.0254;

#[derive(Clone, Copy)]
struct BoundJoint {
    entity: Entity,
    skel_idx: usize,
    /// If the joint's GLB parent is also bound to a skeleton bone, its skeleton index.
    glb_parent_skel_idx: Option<usize>,
    /// True if this bone is the skeleton's root bone (index 0, parent -1, e.g. `root_motion`),
    /// whose GLB bind matrix has identity rotation (with `R_VRF` baked into its children).
    is_root_basis: bool,
}

#[derive(Component)]
pub(crate) struct Ag2RigBinding {
    skeleton_path: String,
    joints: Vec<BoundJoint>,
    pose_root: Option<Entity>,
    /// Scratch buffer reused each frame to avoid per-frame allocations.
    model_space_scratch: Vec<SourceTransform>,
    gltf_global_scratch: Vec<SourceTransform>,
}

impl Ag2RigBinding {
    pub(crate) fn matches_skeleton(&self, skeleton: &Ag2Skeleton) -> bool {
        self.skeleton_path == skeleton.path
    }

    /// Builds a top-down mapping from every matching GLB node entity under `root` to `skeleton`.
    pub(crate) fn build(
        root: Entity,
        skeleton: &Ag2Skeleton,
        children: &Query<&Children>,
        names: &Query<&Name>,
        parents: &Query<&ChildOf>,
    ) -> Self {
        let mut entity_to_skel: HashMap<Entity, usize> = HashMap::new();
        let mut pose_root = None;
        let mut ordered_entities = Vec::new();

        // BFS from root guarantees parent-before-child ordering in the GLB hierarchy.
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(root);
        while let Some(entity) = queue.pop_front() {
            if let Ok(name) = names.get(entity) {
                let s = name.as_str();
                if s == "DirectorPoseRoot" {
                    pose_root = Some(entity);
                }
                if let Some(&skel_idx) = skeleton.bone_by_lower.get(&s.to_ascii_lowercase()) {
                    entity_to_skel.insert(entity, skel_idx);
                    ordered_entities.push((entity, skel_idx));
                }
            }
            if let Ok(kids) = children.get(entity) {
                for child in kids.iter() {
                    queue.push_back(child);
                }
            }
        }

        let mut joints = Vec::with_capacity(ordered_entities.len());
        for (entity, skel_idx) in ordered_entities {
            // Find the nearest ancestor entity that is also bound to the skeleton.
            let mut glb_parent_skel_idx = None;
            let mut cur = entity;
            while let Ok(parent) = parents.get(cur) {
                let p = parent.parent();
                if p == root {
                    break;
                }
                if let Some(&p_skel) = entity_to_skel.get(&p) {
                    glb_parent_skel_idx = Some(p_skel);
                    break;
                }
                cur = p;
            }
            let is_root_basis =
                skel_idx == 0 && skeleton.parent_indices.first().copied() == Some(-1);
            joints.push(BoundJoint {
                entity,
                skel_idx,
                glb_parent_skel_idx,
                is_root_basis,
            });
        }

        let bone_count = skeleton.bone_names.len();
        Self {
            skeleton_path: skeleton.path.clone(),
            joints,
            pose_root,
            model_space_scratch: Vec::with_capacity(bone_count),
            gltf_global_scratch: Vec::with_capacity(bone_count),
        }
    }

    /// Writes the evaluated AG2 pose directly into the GLB joint `Transform` components.
    pub(crate) fn apply(
        &mut self,
        pose: &Ag2Pose,
        skeleton: &Ag2Skeleton,
        transforms: &mut Query<&mut Transform>,
    ) {
        if let Some(pose_root) = self.pose_root
            && let Ok(mut tf) = transforms.get_mut(pose_root)
        {
            tf.translation = Vec3::ZERO;
            tf.rotation = Quat::IDENTITY;
            tf.scale = Vec3::ONE;
        }

        let n = skeleton.bone_names.len();
        if pose.transforms.len() != n {
            return;
        }
        pose.to_model_space(skeleton, &mut self.model_space_scratch);

        // Convert every skeleton bone's model-space transform into glTF model space (meters, Y-up).
        // For bone 0 (`root_motion`), the GLB bind pose keeps identity rotation on `root_motion`
        // itself and bakes `R_VRF` into its children, so `root_motion` uses conjugated `R_VRF * q * R_VRF^-1`.
        self.gltf_global_scratch.resize(n, SourceTransform::default());
        let r_vrf_inv = R_VRF.conjugate();
        for i in 0..n {
            let m = self.model_space_scratch[i];
            let pos = (R_VRF * m.pos) * METERS_PER_INCH;
            let is_root = i == 0 && skeleton.parent_indices[0] == -1;
            let rot = if is_root {
                (R_VRF * m.rot * r_vrf_inv).normalize()
            } else {
                (R_VRF * m.rot).normalize()
            };
            self.gltf_global_scratch[i] = SourceTransform {
                pos,
                scale: m.scale,
                rot,
            };
        }

        for joint in &self.joints {
            let desired = self.gltf_global_scratch[joint.skel_idx];
            let local = if let Some(parent_idx) = joint.glb_parent_skel_idx {
                self.gltf_global_scratch[parent_idx].inverse().mul(desired)
            } else {
                desired
            };
            if let Ok(mut tf) = transforms.get_mut(joint.entity) {
                let scale = if local.scale.is_finite() && local.scale > 1e-4 {
                    local.scale
                } else {
                    1.0
                };
                if local.pos.is_finite() && local.rot.is_finite() {
                    tf.translation = local.pos;
                    tf.rotation = local.rot;
                    tf.scale = Vec3::splat(scale);
                }
            }
            let _ = joint.is_root_basis;
        }
    }
}
