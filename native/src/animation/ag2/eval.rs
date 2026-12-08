use super::{
    archive::{Ag2Archive, Ag2Clip, Ag2Graph, Ag2Skeleton, QuantRange, SourceTransform},
    decoder::{BoneMaskOp, FollowBoneMode, IkBlendMode, IkTarget, PoseTask, PoseTaskKind},
};
use bevy::prelude::{Quat, Vec3};

#[derive(Clone, Debug)]
pub(crate) struct Ag2Pose {
    pub(crate) transforms: Vec<SourceTransform>,
    pub(crate) additive: bool,
}

impl Ag2Pose {
    pub(crate) fn from_reference(skeleton: &Ag2Skeleton) -> Self {
        Self {
            transforms: skeleton.reference_pose.clone(),
            additive: false,
        }
    }

    pub(crate) fn zero_additive(bone_count: usize) -> Self {
        Self {
            transforms: vec![SourceTransform::ZERO_ADDITIVE; bone_count],
            additive: true,
        }
    }

    pub(crate) fn to_model_space(&self, skeleton: &Ag2Skeleton, out: &mut Vec<SourceTransform>) {
        let n = self.transforms.len();
        out.resize(n, SourceTransform::default());
        for i in 0..n {
            let p = skeleton.parent_indices[i];
            if p >= 0 && (p as usize) < i {
                out[i] = out[p as usize].mul(self.transforms[i]);
            } else {
                out[i] = self.transforms[i];
            }
        }
    }
}

#[inline]
pub(crate) fn slerp_shortest(a: Quat, b: Quat, t: f32) -> Quat {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let b = if a.dot(b) < 0.0 { -b } else { b };
    a.slerp(b, t)
}

#[inline]
pub(crate) fn blend_transform(a: SourceTransform, b: SourceTransform, t: f32) -> SourceTransform {
    SourceTransform {
        pos: a.pos.lerp(b.pos, t),
        scale: a.scale + (b.scale - a.scale) * t,
        rot: slerp_shortest(a.rot, b.rot, t),
    }
}

pub(crate) fn interpolate_poses(a: &Ag2Pose, b: &Ag2Pose, t: f32, out: &mut Ag2Pose) {
    let n = a.transforms.len().min(b.transforms.len());
    out.additive = a.additive;
    out.transforms.resize(n, SourceTransform::default());
    if t <= 1e-4 {
        out.transforms[..n].copy_from_slice(&a.transforms[..n]);
        return;
    }
    if t >= 1.0 - 1e-4 {
        out.transforms[..n].copy_from_slice(&b.transforms[..n]);
        return;
    }
    for i in 0..n {
        out.transforms[i] = blend_transform(a.transforms[i], b.transforms[i], t);
    }
}

#[inline]
fn read_u16_le(data: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = data.get(*pos..*pos + 2)?;
    *pos += 2;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn decode_quant_f32(encoded: u16, range: QuantRange) -> f32 {
    (f32::from(encoded) / f32::from(u16::MAX)).mul_add(range.length, range.start)
}

fn sample_clip_frame(clip: &Ag2Clip, frame_index: usize, bone_count: usize, out: &mut Vec<SourceTransform>) -> bool {
    if clip.frame_count == 0 {
        return false;
    }
    let frame = frame_index.min(clip.frame_count - 1);
    let Some(&offset) = clip.compressed_pose_offsets.get(frame) else {
        return false;
    };
    let mut pos = offset.saturating_mul(2);
    let track_count = bone_count.min(clip.track_settings.len());
    out.clear();
    out.reserve(bone_count);
    for setting in clip.track_settings.iter().take(track_count) {
        let rot = if setting.rotation_static {
            setting.constant_rotation
        } else {
            let Some(w0) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            let Some(w1) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            let Some(w2) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            super::decoder::decode_quat48([w0, w1, w2])
        };
        let translation = if setting.translation_static {
            Vec3::new(
                setting.translation[0].start,
                setting.translation[1].start,
                setting.translation[2].start,
            )
        } else {
            let Some(x) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            let Some(y) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            let Some(z) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            Vec3::new(
                decode_quant_f32(x, setting.translation[0]),
                decode_quant_f32(y, setting.translation[1]),
                decode_quant_f32(z, setting.translation[2]),
            )
        };
        let scale = if setting.scale_static {
            setting.scale.start
        } else {
            let Some(s) = read_u16_le(&clip.compressed_pose_data, &mut pos) else {
                return false;
            };
            decode_quant_f32(s, setting.scale)
        };
        out.push(SourceTransform {
            pos: translation,
            scale,
            rot,
        });
    }
    let fill = if clip.additive {
        SourceTransform::ZERO_ADDITIVE
    } else {
        SourceTransform::default()
    };
    while out.len() < bone_count {
        out.push(fill);
    }
    true
}

fn sample_clip(clip: &Ag2Clip, normalized_time: f32, skeleton: &Ag2Skeleton) -> Ag2Pose {
    let bone_count = skeleton.bone_names.len();
    if clip.frame_count == 0 {
        return if clip.additive {
            Ag2Pose::zero_additive(bone_count)
        } else {
            Ag2Pose::from_reference(skeleton)
        };
    }
    let t = normalized_time.clamp(0.0, 1.0);
    let frame_f = t * (clip.frame_count - 1) as f32;
    let f0 = (frame_f.floor() as usize).min(clip.frame_count - 1);
    let f1 = (f0 + 1).min(clip.frame_count - 1);
    let alpha = frame_f - f0 as f32;

    let mut left = Vec::with_capacity(bone_count);
    if !sample_clip_frame(clip, f0, bone_count, &mut left) {
        return if clip.additive {
            Ag2Pose::zero_additive(bone_count)
        } else {
            Ag2Pose::from_reference(skeleton)
        };
    }
    if alpha > 1e-4 && f0 != f1 {
        let mut right = Vec::with_capacity(bone_count);
        if sample_clip_frame(clip, f1, bone_count, &mut right) {
            for i in 0..bone_count {
                left[i] = blend_transform(left[i], right[i], alpha);
            }
        }
    }
    Ag2Pose {
        transforms: left,
        additive: clip.additive,
    }
}

fn evaluate_bone_mask(ops: &[BoneMaskOp], skeleton: &Ag2Skeleton) -> Option<Vec<f32>> {
    if ops.is_empty() {
        return None;
    }
    let bone_count = skeleton.bone_names.len();
    let mut results: Vec<Vec<f32>> = Vec::with_capacity(ops.len());
    for op in ops {
        let weights = match *op {
            BoneMaskOp::Definition(idx) => skeleton
                .masks
                .get(idx)
                .map(|m| m.weights.clone())
                .unwrap_or_else(|| vec![1.0; bone_count]),
            BoneMaskOp::Constant(w) => vec![w; bone_count],
            BoneMaskOp::Blend { a, b, weight } => {
                let Some(ma) = results.get(a) else {
                    results.push(vec![1.0; bone_count]);
                    continue;
                };
                let Some(mb) = results.get(b) else {
                    results.push(ma.clone());
                    continue;
                };
                ma.iter()
                    .zip(mb)
                    .map(|(&wa, &wb)| wa + (wb - wa) * weight)
                    .collect()
            }
            BoneMaskOp::Scale { a, weight } => {
                let Some(ma) = results.get(a) else {
                    results.push(vec![weight; bone_count]);
                    continue;
                };
                ma.iter().map(|&wa| wa * weight).collect()
            }
            BoneMaskOp::Combine { a, b } => {
                let Some(ma) = results.get(a) else {
                    results.push(vec![1.0; bone_count]);
                    continue;
                };
                let Some(mb) = results.get(b) else {
                    results.push(ma.clone());
                    continue;
                };
                ma.iter().zip(mb).map(|(&wa, &wb)| wa * wb).collect()
            }
        };
        results.push(weights);
    }
    results.pop()
}

fn eval_local_blend(
    a: &Ag2Pose,
    b: &Ag2Pose,
    weight: f32,
    mask: Option<&[f32]>,
) -> Ag2Pose {
    let n = a.transforms.len();
    let mut out = Vec::with_capacity(n);
    match mask {
        None => {
            if weight <= 1e-5 {
                return a.clone();
            }
            if weight >= 1.0 - 1e-5 {
                return b.clone();
            }
            for i in 0..n {
                out.push(blend_transform(a.transforms[i], b.transforms[i], weight));
            }
        }
        Some(mask) => {
            for i in 0..n {
                let w = (weight * mask[i]).clamp(0.0, 1.0);
                out.push(blend_transform(a.transforms[i], b.transforms[i], w));
            }
        }
    }
    Ag2Pose {
        transforms: out,
        additive: a.additive && b.additive,
    }
}

fn eval_additive_blend(
    base: &Ag2Pose,
    add: &Ag2Pose,
    weight: f32,
    mask: Option<&[f32]>,
) -> Ag2Pose {
    let n = base.transforms.len();
    if mask.is_none() && weight <= 1e-5 {
        return base.clone();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let w = match mask {
            Some(m) => (weight * m[i]).clamp(0.0, 1.0),
            None => weight,
        };
        let b = base.transforms[i];
        if w <= 1e-5 {
            out.push(b);
            continue;
        }
        let d = add.transforms[i];
        // Matches animationsystem.dll 0x438ed0..0x438fd6:
        //   rot = slerp(base.rot, base.rot * delta.rot, w)
        //   pos = base.pos + delta.pos * w
        //   scale = base.scale + delta.scale * w
        let target_rot = super::archive::norm_quat(b.rot * d.rot);
        out.push(SourceTransform {
            pos: b.pos + d.pos * w,
            scale: b.scale + d.scale * w,
            rot: slerp_shortest(b.rot, target_rot, w),
        });
    }
    Ag2Pose {
        transforms: out,
        additive: base.additive,
    }
}

fn eval_model_space_blend(
    a: &Ag2Pose,
    b: &Ag2Pose,
    weight: f32,
    mask: Option<&[f32]>,
    skeleton: &Ag2Skeleton,
) -> Ag2Pose {
    let n = a.transforms.len();
    let mut ms_a = Vec::with_capacity(n);
    let mut ms_b = Vec::with_capacity(n);
    a.to_model_space(skeleton, &mut ms_a);
    b.to_model_space(skeleton, &mut ms_b);
    let mut ms_rot = Vec::with_capacity(n);
    let mut weights = Vec::with_capacity(n);
    for i in 0..n {
        let w = match mask {
            Some(m) => (weight * m[i]).clamp(0.0, 1.0),
            None => weight,
        };
        weights.push(w);
        ms_rot.push(slerp_shortest(ms_a[i].rot, ms_b[i].rot, w).normalize());
    }
    let mut local = Vec::with_capacity(n);
    for i in 0..n {
        let w = weights[i];
        let p = skeleton.parent_indices[i];
        let rot = if p >= 0 && (p as usize) < i {
            (ms_rot[p as usize].conjugate() * ms_rot[i]).normalize()
        } else {
            ms_rot[i]
        };
        // Keep bone translations and scales in local space so masked upper-body overlays
        // (e.g. walking + reloading) never detach the torso from the pelvis.
        let pos = a.transforms[i].pos.lerp(b.transforms[i].pos, w);
        let scale = a.transforms[i].scale + (b.transforms[i].scale - a.transforms[i].scale) * w;
        local.push(SourceTransform { pos, scale, rot });
    }
    Ag2Pose {
        transforms: local,
        additive: false,
    }
}

fn apply_follow_bone(
    pose: &mut Ag2Pose,
    skeleton: &Ag2Skeleton,
    bone_idx: usize,
    target_bone_idx: usize,
    mode: FollowBoneMode,
) {
    let n = pose.transforms.len();
    if bone_idx >= n || target_bone_idx >= n {
        return;
    }
    let mut ms = Vec::with_capacity(n);
    pose.to_model_space(skeleton, &mut ms);
    let target_ms = ms[target_bone_idx];
    let desired_ms = match mode {
        FollowBoneMode::RotationAndTranslation => target_ms,
        FollowBoneMode::RotationOnly => SourceTransform {
            pos: ms[bone_idx].pos,
            scale: target_ms.scale,
            rot: target_ms.rot,
        },
        FollowBoneMode::TranslationOnly => SourceTransform {
            pos: target_ms.pos,
            scale: ms[bone_idx].scale,
            rot: ms[bone_idx].rot,
        },
    };
    let parent = skeleton.parent_indices[bone_idx];
    pose.transforms[bone_idx] = if parent >= 0 && (parent as usize) < n {
        ms[parent as usize].inverse().mul(desired_ms)
    } else {
        desired_ms
    };
}

pub(crate) fn apply_two_bone_ik(
    pose: &mut Ag2Pose,
    skeleton: &Ag2Skeleton,
    effector: usize,
    target: &IkTarget,
    blend_mode: IkBlendMode,
    blend_weight: f32,
    allowed_stretch: f32,
) {
    let n = pose.transforms.len();
    if blend_weight <= 1e-4 || effector >= n {
        return;
    }
    let mid_i32 = skeleton.parent_indices[effector];
    if mid_i32 < 0 || (mid_i32 as usize) >= n {
        return;
    }
    let mid = mid_i32 as usize;
    let root_i32 = skeleton.parent_indices[mid];
    if root_i32 < 0 || (root_i32 as usize) >= n {
        return;
    }
    let root = root_i32 as usize;

    let mut ms = Vec::with_capacity(n);
    pose.to_model_space(skeleton, &mut ms);

    let raw_target_ms = match *target {
        IkTarget::Bone(target_bone) if target_bone < n => ms[target_bone],
        IkTarget::Transform { pos, rot } => SourceTransform {
            pos,
            scale: 1.0,
            rot,
        },
        _ => return,
    };

    let target_ms = if blend_mode == IkBlendMode::Effector && blend_weight < 1.0 - 1e-4 {
        blend_transform(ms[effector], raw_target_ms, blend_weight)
    } else {
        raw_target_ms
    };

    let orig_root = pose.transforms[root];
    let orig_mid = pose.transforms[mid];
    let orig_eff = pose.transforms[effector];

    let p_root = ms[root].pos;
    let p_mid = ms[mid].pos;
    let p_eff = ms[effector].pos;
    let p_tgt = target_ms.pos;

    let v1 = p_mid - p_root;
    let v2 = p_eff - p_mid;
    let v_cur = p_eff - p_root;
    let v_tgt = p_tgt - p_root;

    let l1 = v1.length();
    let l2 = v2.length();
    let d_cur = v_cur.length();
    let d_tgt = v_tgt.length();
    if l1 < 1e-4 || l2 < 1e-4 || d_cur < 1e-4 || d_tgt < 1e-4 {
        return;
    }

    let max_reach = (l1 + l2) * (1.0 + allowed_stretch.max(0.0));
    let min_reach = (l1 - l2).abs() + 1e-3;
    let d = d_tgt.clamp(min_reach, (max_reach - 1e-3).max(min_reach));
    let stretch = if d > l1 + l2 - 1e-3 {
        d / (l1 + l2)
    } else {
        1.0
    };
    let eff_l1 = l1 * stretch;
    let eff_l2 = l2 * stretch;

    let v_cur_dir = v_cur / d_cur;
    let v_tgt_dir = v_tgt / d_tgt;

    let cos_a_cur = ((l1 * l1 + d_cur * d_cur - l2 * l2) / (2.0 * l1 * d_cur)).clamp(-1.0, 1.0);
    let cos_a_des = ((eff_l1 * eff_l1 + d * d - eff_l2 * eff_l2) / (2.0 * eff_l1 * d)).clamp(-1.0, 1.0);
    let a_cur = cos_a_cur.acos();
    let a_des = cos_a_des.acos();

    let raw_hinge = v1.cross(v2);
    let hinge_axis = if raw_hinge.length_squared() > 1e-6 {
        raw_hinge.normalize()
    } else {
        // Fallback perpendicular axis when limb is nearly straight
        let up = if v_cur_dir.z.abs() < 0.9 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        v_cur_dir.cross(up).normalize_or_zero()
    };
    if hinge_axis.length_squared() < 1e-6 {
        return;
    }

    // Rotate v1 in the bend plane so its angle from v_cur_dir equals a_des.
    let delta_a = a_cur - a_des;
    let q_bend_pos = Quat::from_axis_angle(hinge_axis, delta_a);
    let q_bend_neg = Quat::from_axis_angle(hinge_axis, -delta_a);
    let err_pos = ((q_bend_pos * (v1 * stretch)) - v_cur_dir * d).length() - eff_l2;
    let err_neg = ((q_bend_neg * (v1 * stretch)) - v_cur_dir * d).length() - eff_l2;
    let q_bend = if err_pos.abs() <= err_neg.abs() {
        q_bend_pos
    } else {
        q_bend_neg
    };

    let q_swing = Quat::from_rotation_arc(v_cur_dir, v_tgt_dir);
    let q_root_delta = (q_swing * q_bend).normalize();

    let new_root_ms = SourceTransform {
        pos: p_root,
        scale: ms[root].scale,
        rot: (q_root_delta * ms[root].rot).normalize(),
    };
    let new_mid_pos = p_root + q_root_delta * (v1 * stretch);
    let v2_after_root = q_root_delta * (v2 * stretch);
    let desired_eff_pos = p_root + v_tgt_dir * d;
    let v2_desired = desired_eff_pos - new_mid_pos;
    let q_mid_delta = if v2_after_root.length_squared() > 1e-6 && v2_desired.length_squared() > 1e-6 {
        Quat::from_rotation_arc(v2_after_root.normalize(), v2_desired.normalize())
    } else {
        Quat::IDENTITY
    };
    let new_mid_ms = SourceTransform {
        pos: new_mid_pos,
        scale: ms[mid].scale,
        rot: (q_mid_delta * q_root_delta * ms[mid].rot).normalize(),
    };
    let new_eff_ms = SourceTransform {
        pos: new_mid_pos + q_mid_delta * v2_after_root,
        scale: ms[effector].scale,
        rot: super::archive::norm_quat(target_ms.rot),
    };

    let root_parent = skeleton.parent_indices[root];
    let solved_root_local = if root_parent >= 0 && (root_parent as usize) < n {
        ms[root_parent as usize].inverse().mul(new_root_ms)
    } else {
        new_root_ms
    };
    let solved_mid_local = new_root_ms.inverse().mul(new_mid_ms);
    let solved_eff_local = new_mid_ms.inverse().mul(new_eff_ms);

    if blend_mode == IkBlendMode::Pose && blend_weight < 1.0 - 1e-4 {
        pose.transforms[root] = blend_transform(orig_root, solved_root_local, blend_weight);
        pose.transforms[mid] = blend_transform(orig_mid, solved_mid_local, blend_weight);
        pose.transforms[effector] = blend_transform(orig_eff, solved_eff_local, blend_weight);
    } else {
        pose.transforms[root] = solved_root_local;
        pose.transforms[mid] = solved_mid_local;
        pose.transforms[effector] = solved_eff_local;
    }
}

/// Evaluates a decoded AG2 pose task DAG into a single Source-space pose.
pub(crate) fn evaluate_tasks(
    tasks: &[PoseTask],
    graph: &Ag2Graph,
    archive: &mut Ag2Archive,
    cached_poses: &mut [Option<Ag2Pose>; 64],
) -> Option<Ag2Pose> {
    let skeleton = &graph.skeleton;
    let bone_count = skeleton.bone_names.len();
    let mut results: Vec<Ag2Pose> = Vec::with_capacity(tasks.len());

    for task in tasks {
        let pose = match &task.kind {
            PoseTaskKind::Sample {
                resource_idx,
                normalized_time,
            } => {
                let path = graph.resources.get(*resource_idx)?;
                if let Some(clip) = archive.clip(path) {
                    sample_clip(&clip, *normalized_time, skeleton)
                } else {
                    Ag2Pose::from_reference(skeleton)
                }
            }
            PoseTaskKind::ReferencePose => Ag2Pose::from_reference(skeleton),
            PoseTaskKind::ZeroPose => Ag2Pose::zero_additive(bone_count),
            PoseTaskKind::CachedPoseWrite { slot } => {
                let src = results.get(task.dep(0))?.clone();
                if let Some(entry) = cached_poses.get_mut(usize::from(*slot)) {
                    *entry = Some(src.clone());
                }
                src
            }
            PoseTaskKind::CachedPoseRead { slot } => cached_poses
                .get(usize::from(*slot))
                .and_then(|entry| entry.as_ref())
                .filter(|p| p.transforms.len() == bone_count)
                .cloned()
                .unwrap_or_else(|| Ag2Pose::from_reference(skeleton)),
            PoseTaskKind::Scale { mask } => {
                let mut src = results.get(task.dep(0))?.clone();
                if let Some(weights) = evaluate_bone_mask(mask, skeleton) {
                    let base_pose = if src.additive {
                        None
                    } else {
                        Some(&skeleton.reference_pose)
                    };
                    for i in 0..bone_count {
                        let w = weights[i].clamp(0.0, 1.0);
                        if let Some(ref_pose) = base_pose {
                            src.transforms[i] = blend_transform(ref_pose[i], src.transforms[i], w);
                        } else {
                            let d = src.transforms[i];
                            src.transforms[i] = SourceTransform {
                                pos: d.pos * w,
                                scale: d.scale * w,
                                rot: slerp_shortest(Quat::IDENTITY, d.rot, w),
                            };
                        }
                    }
                }
                src
            }
            PoseTaskKind::Blend { weight, mask } => {
                let a = results.get(task.dep(0))?;
                let b = results.get(task.dep(1))?;
                let eval_mask = mask
                    .as_deref()
                    .and_then(|ops| evaluate_bone_mask(ops, skeleton));
                eval_local_blend(a, b, *weight, eval_mask.as_deref())
            }
            PoseTaskKind::OverlayBlend { weight, mask }
            | PoseTaskKind::ModelSpaceBlend { weight, mask } => {
                let a = results.get(task.dep(0))?;
                let b = results.get(task.dep(1))?;
                let eval_mask = mask
                    .as_deref()
                    .and_then(|ops| evaluate_bone_mask(ops, skeleton));
                eval_model_space_blend(a, b, *weight, eval_mask.as_deref(), skeleton)
            }
            PoseTaskKind::AdditiveBlend { weight, mask } => {
                let base = results.get(task.dep(0))?;
                let add = results.get(task.dep(1))?;
                let eval_mask = mask
                    .as_deref()
                    .and_then(|ops| evaluate_bone_mask(ops, skeleton));
                eval_additive_blend(base, add, *weight, eval_mask.as_deref())
            }
            PoseTaskKind::FollowBone {
                bone_idx,
                target_bone_idx,
                mode,
            } => {
                let mut src = results.get(task.dep(0))?.clone();
                apply_follow_bone(&mut src, skeleton, *bone_idx, *target_bone_idx, *mode);
                src
            }
            PoseTaskKind::TwoBoneIk {
                effector_bone,
                target,
                blend_mode,
                blend_weight,
                allowed_stretch,
            } => {
                let mut src = results.get(task.dep(0))?.clone();
                apply_two_bone_ik(
                    &mut src,
                    skeleton,
                    *effector_bone,
                    target,
                    *blend_mode,
                    *blend_weight,
                    *allowed_stretch,
                );
                src
            }
            PoseTaskKind::ChainLookat | PoseTaskKind::FootIk => {
                if task.dep_count >= 1 {
                    results.get(task.dep(0))?.clone()
                } else {
                    Ag2Pose::from_reference(skeleton)
                }
            }
        };
        results.push(pose);
    }

    results.pop()
}
