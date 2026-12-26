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
    let dot = a.dot(b);
    let b = if dot < 0.0 { -b } else { b };
    // For small inter-frame angles (<11.4 deg, >98% of bone blends), glam's SIMD nlerp (`lerp`)
    // matches slerp to <1e-6 while avoiding acos + 3x sin + division.
    if dot.abs() > 0.995 {
        a.lerp(b, t)
    } else {
        a.slerp(b, t)
    }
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

fn frame_buffer(bone_count: usize) -> Vec<SourceTransform> {
    let frame = Vec::with_capacity(bone_count);
    #[cfg(test)]
    tests::FRAME_BYTES.with(|bytes| {
        bytes.set(bytes.get() + frame.capacity() * size_of::<SourceTransform>());
    });
    frame
}

fn sample_clip_frame(
    clip: &Ag2Clip,
    frame_index: usize,
    bone_count: usize,
    out: &mut Vec<SourceTransform>,
) -> bool {
    out.clear();
    decode_clip_frame(clip, frame_index, bone_count, |_, bone| out.push(bone))
}

fn decode_clip_frame(
    clip: &Ag2Clip,
    frame_index: usize,
    bone_count: usize,
    mut emit: impl FnMut(usize, SourceTransform),
) -> bool {
    if clip.frame_count == 0 {
        return false;
    }
    let frame = frame_index.min(clip.frame_count - 1);
    let Some(&offset) = clip.compressed_pose_offsets.get(frame) else {
        return false;
    };
    let mut pos = offset.saturating_mul(2);
    let track_count = bone_count.min(clip.track_settings.len());
    for (i, setting) in clip.track_settings.iter().take(track_count).enumerate() {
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
        emit(
            i,
            SourceTransform {
                pos: translation,
                scale,
                rot,
            },
        );
    }
    let fill = if clip.additive {
        SourceTransform::ZERO_ADDITIVE
    } else {
        SourceTransform::default()
    };
    for i in track_count..bone_count {
        emit(i, fill);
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

    let mut left = frame_buffer(bone_count);
    if !sample_clip_frame(clip, f0, bone_count, &mut left) {
        return if clip.additive {
            Ag2Pose::zero_additive(bone_count)
        } else {
            Ag2Pose::from_reference(skeleton)
        };
    }
    if alpha > 1e-4 && f0 != f1 {
        let complete = decode_clip_frame(clip, f1, bone_count, |i, right| {
            left[i] = blend_transform(left[i], right, alpha);
        });
        if !complete {
            // A truncated right frame may have blended a prefix. Restore the known-good
            // left frame in the same buffer, just as if no right frame had been available.
            let restored = sample_clip_frame(clip, f0, bone_count, &mut left);
            debug_assert!(restored);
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

// A replay/resource mismatch can pair a pose with a delta in an ordinary
// blend. The delta's neutral scale is zero, so interpolation shrinks every
// link in the chain. Keep the sole absolute pose even at masked endpoints:
// this is a fallback, not a reconstruction of the missing native animation.
fn mixed_blend_fallback(a: &Ag2Pose, b: &Ag2Pose) -> Option<Ag2Pose> {
    match (a.additive, b.additive) {
        (false, true) => Some(a.clone()),
        (true, false) => Some(b.clone()),
        _ => None,
    }
}

fn eval_local_blend(
    a: &Ag2Pose,
    b: &Ag2Pose,
    weight: f32,
    mask: Option<&[f32]>,
) -> Ag2Pose {
    if let Some(pose) = mixed_blend_fallback(a, b) {
        return pose;
    }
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
        additive: a.additive,
    }
}

fn eval_additive_blend(
    base: &Ag2Pose,
    add: &Ag2Pose,
    weight: f32,
    mask: Option<&[f32]>,
) -> Ag2Pose {
    let n = base.transforms.len();
    // An absolute sample or reference fallback is not a delta. Adding its unit
    // scale at every joint would double model-space scale at each level.
    if !add.additive || (mask.is_none() && weight <= 1e-5) {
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
    if let Some(pose) = mixed_blend_fallback(a, b) {
        return pose;
    }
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
        additive: a.additive,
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

/// Ensures every clip referenced by `tasks` is loaded in `archive` so `evaluate_tasks_cached`
/// can evaluate multiple hero slots in parallel with a shared `&Ag2Archive`.
pub(crate) fn prefetch_task_clips(tasks: &[PoseTask], graph: &Ag2Graph, archive: &mut Ag2Archive) {
    for task in tasks {
        if let PoseTaskKind::Sample { resource_idx, .. } = &task.kind
            && let Some(path) = graph.resources.get(*resource_idx)
        {
            archive.ensure_clip(path);
        }
    }
}

/// Evaluates a decoded AG2 pose task DAG into a single Source-space pose.
pub(crate) fn evaluate_tasks(
    tasks: &[PoseTask],
    graph: &Ag2Graph,
    archive: &mut Ag2Archive,
    cached_poses: &mut [Option<Ag2Pose>; 64],
) -> Option<Ag2Pose> {
    prefetch_task_clips(tasks, graph, archive);
    evaluate_tasks_cached(tasks, graph, archive, cached_poses)
}

/// Thread-safe read-only archive variant of `evaluate_tasks` for parallel 12-hero evaluation.
pub(crate) fn evaluate_tasks_cached(
    tasks: &[PoseTask],
    graph: &Ag2Graph,
    archive: &Ag2Archive,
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
                if let Some(clip) = archive.clip_cached(path) {
                    sample_clip(clip, *normalized_time, skeleton)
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

    // Approximate FE sockets only on terminal absolute poses. Both samples
    // entering interpolation now share the reference position; task caches,
    // deltas, rotations, scales and descendant locals remain authored.
    let mut pose = results.pop()?;
    if !pose.additive {
        for &i in archive.socket_pins(graph) {
            pose.transforms[i].pos = skeleton.reference_pose[i].pos;
        }
    }
    Some(pose)
}

#[cfg(test)]
mod tests {
    use super::super::archive::TrackSetting;
    use super::*;
    use std::cell::Cell;

    // Sum capacities of materialized frame vectors, not allocator overhead or all pose storage.
    thread_local! {
        pub(super) static FRAME_BYTES: Cell<usize> = const { Cell::new(0) };
    }

    fn fixture() -> (Ag2Clip, Ag2Skeleton) {
        let skeleton = Ag2Skeleton {
            path: String::new(),
            bone_names: vec![String::new(); 128],
            parent_indices: vec![-1; 128],
            reference_pose: vec![SourceTransform {
                pos: Vec3::X,
                ..Default::default()
            }; 128],
            masks: vec![],
            bone_by_lower: Default::default(),
        };
        let dynamic = TrackSetting {
            translation: [QuantRange { start: -5.0, length: 10.0 }; 3],
            scale: QuantRange { start: 0.875, length: 0.25 },
            constant_rotation: Quat::from_rotation_x(0.3),
            rotation_static: false,
            translation_static: false,
            scale_static: false,
        };
        let mut clip = Ag2Clip {
            path: String::new(),
            duration: 1.0,
            frame_count: 3,
            additive: false,
            compressed_pose_data: vec![],
            compressed_pose_offsets: vec![],
            track_settings: vec![dynamic; 124],
        };
        clip.track_settings.push(TrackSetting {
            rotation_static: true,
            translation_static: true,
            scale_static: true,
            ..dynamic
        });
        for f in 0..3u16 {
            clip.compressed_pose_offsets.push(clip.compressed_pose_data.len() / 2);
            for i in 0..124u16 {
                for word in [
                    0xc000 + i, 0xc000 + f, 0x4000 + i + f,
                    i * 512, f * 12000, i * 311 + f, 20000 + i,
                ] {
                    clip.compressed_pose_data.extend_from_slice(&word.to_le_bytes());
                }
            }
        }
        (clip, skeleton)
    }

    // Original two-buffer strategy: no blending unless the entire right frame decoded.
    fn buffered(clip: &Ag2Clip, time: f32, skeleton: &Ag2Skeleton) -> Ag2Pose {
        let n = skeleton.bone_names.len();
        let fallback = || {
            if clip.additive {
                Ag2Pose::zero_additive(n)
            } else {
                Ag2Pose::from_reference(skeleton)
            }
        };
        if clip.frame_count == 0 {
            return fallback();
        }
        let last = clip.frame_count - 1;
        let frame = time.clamp(0.0, 1.0) * last as f32;
        let f0 = frame.floor() as usize;
        let alpha = frame - f0 as f32;
        let mut left = frame_buffer(n);
        if !sample_clip_frame(clip, f0, n, &mut left) {
            return fallback();
        }
        if alpha > 1e-4 && f0 < last {
            let mut right = frame_buffer(n);
            if sample_clip_frame(clip, f0 + 1, n, &mut right) {
                for i in 0..n {
                    left[i] = blend_transform(left[i], right[i], alpha);
                }
            }
        }
        Ag2Pose {
            transforms: left,
            additive: clip.additive,
        }
    }

    fn compare(clip: &Ag2Clip, skeleton: &Ag2Skeleton, time: f32) -> (usize, usize) {
        FRAME_BYTES.set(0);
        let expected = buffered(clip, time, skeleton);
        let before = FRAME_BYTES.replace(0);
        let actual = sample_clip(clip, time, skeleton);
        let after = FRAME_BYTES.replace(0);
        assert_eq!(actual.additive, expected.additive);
        assert_eq!(actual.transforms.len(), expected.transforms.len());
        let bits = |t: &SourceTransform| {
            (
                t.pos.to_array().map(f32::to_bits),
                t.rot.to_array().map(f32::to_bits),
                t.scale.to_bits(),
            )
        };
        for (i, (a, b)) in actual.transforms.iter().zip(&expected.transforms).enumerate() {
            assert_eq!(bits(a), bits(b), "bone {i}, time {time}, additive {}", clip.additive);
        }
        (before, after)
    }

    #[test]
    fn additive_blend_rejects_absolute_samples_and_blends() {
        let (mut clip, mut skeleton) = fixture();
        // 115804130, tick 3740: one or two absolute operands on the delta input.
        for i in 1..16 {
            skeleton.parent_indices[i] = i as i32 - 1;
        }
        let mut track = *clip.track_settings.last().unwrap();
        track.scale.start = 1.0;
        clip.track_settings = vec![track; skeleton.bone_names.len()];
        let base = Ag2Pose::from_reference(&skeleton);
        let sample = sample_clip(&clip, 0.0, &skeleton);
        let blend = eval_local_blend(&base, &sample, 0.5, None);
        assert_eq!(blend.transforms[0].pos, Vec3::new(-2.0, -2.5, -2.5));
        assert!(!sample.additive && !blend.additive);

        let once = eval_additive_blend(&base, &sample, 1.0, None);
        let twice = eval_additive_blend(&once, &blend, 1.0, None);
        let mut model = Vec::new();
        for pose in [&once, &twice] {
            pose.to_model_space(&skeleton, &mut model);
            assert_eq!(model[15].scale, 1.0);
            assert_eq!(model[15].pos, Vec3::X * 16.0);
            for (bone, expected) in pose.transforms.iter().zip(&base.transforms) {
                assert_eq!(bone.pos, expected.pos);
                assert_eq!(bone.rot, expected.rot);
                assert_eq!(bone.scale, expected.scale);
            }
        }

        // The same numeric scale is a legitimate +1 when the clip is additive.
        clip.additive = true;
        let delta = sample_clip(&clip, 0.0, &skeleton);
        let mut mask = vec![0.0; skeleton.bone_names.len()];
        mask[0] = 0.5;
        let valid = eval_additive_blend(&base, &delta, 1.0, Some(&mask));
        assert_eq!(valid.transforms[0].scale, 1.5);
        assert_eq!(valid.transforms[0].pos, Vec3::new(-1.5, -2.5, -2.5));
        assert!(valid.transforms[0].rot.dot(Quat::from_rotation_x(0.15)).abs() > 0.99999);
        assert_eq!(valid.transforms[1].scale, 1.0);
    }

    fn check_blend_domains(
        blend: impl Fn(&Ag2Pose, &Ag2Pose, f32, Option<&[f32]>, &Ag2Skeleton) -> Ag2Pose,
    ) {
        let skeleton = Ag2Skeleton {
            path: String::new(),
            bone_names: vec![String::new(); 3],
            parent_indices: vec![-1, 0, 1],
            reference_pose: vec![SourceTransform {
                pos: Vec3::X,
                ..Default::default()
            }; 3],
            masks: vec![],
            bone_by_lower: Default::default(),
        };
        let mut base = Ag2Pose::from_reference(&skeleton);
        base.transforms[2].rot = Quat::from_rotation_y(0.3);
        let zero = Ag2Pose::zero_additive(3);
        let mut delta = zero.clone();
        delta.transforms[0].pos = Vec3::Y * 4.0;
        delta.transforms[0].rot = Quat::from_rotation_x(0.8);
        let weights = [0.5, 1.0, 0.0];

        // 115804130, tick 3842: 254/255 of a zero-scale delta collapsed the chain.
        let mut model = Vec::new();
        for (a, b) in [(&base, &delta), (&delta, &base)] {
            for mask in [None, Some(weights.as_slice())] {
                for weight in [254.0 / 255.0, 0.0, 1.0] {
                    let pose = blend(a, b, weight, mask, &skeleton);
                    assert!(!pose.additive);
                    pose.to_model_space(&skeleton, &mut model);
                    assert_eq!(model[2].scale, 1.0);
                    assert_eq!(model[2].pos, Vec3::X * 3.0);
                    assert_eq!(pose.transforms[2].rot, base.transforms[2].rot);
                }
            }
        }

        // Two deltas must still compose with an absolute pose via AdditiveBlend.
        let aim = blend(&zero, &delta, 0.5, None, &skeleton);
        assert!(aim.additive);
        assert_eq!(aim.transforms[0].scale, 0.0);
        let applied = eval_additive_blend(&base, &aim, 1.0, Some(&weights));
        assert!(!applied.additive);
        assert_eq!(applied.transforms[0].scale, 1.0);
        assert_eq!(applied.transforms[0].pos, Vec3::X + Vec3::Y);
        assert!(applied.transforms[0].rot.dot(Quat::from_rotation_x(0.2)).abs() > 0.99999);

        // Identical numbers tagged absolute are authored scales, not deltas.
        delta.additive = false;
        let scaled = blend(&base, &delta, 1.0, Some(&weights), &skeleton);
        assert!(!scaled.additive);
        assert_eq!(scaled.transforms[0].scale, 0.5);
        assert_eq!(scaled.transforms[1].scale, 0.0);
        assert_eq!(scaled.transforms[2].scale, 1.0);
    }

    #[test]
    fn local_blend_preserves_pose_domains() {
        check_blend_domains(|a, b, weight, mask, _| eval_local_blend(a, b, weight, mask));
    }

    #[test]
    fn overlay_and_model_space_blends_preserve_pose_domains() {
        check_blend_domains(eval_model_space_blend);
    }

    #[test]
    fn clip_sampling_matches_buffered_frames() {
        let (mut clip, skeleton) = fixture();
        for additive in [false, true] {
            clip.additive = additive;
            for time in [
                -1.0, 0.0, 0.00004, 0.00006, 0.25, 0.5, 0.75,
                65453.0 / 65535.0, 1842.0 / 65535.0, 1.0, 2.0,
            ] {
                compare(&clip, &skeleton, time);
            }
            let pose = sample_clip(&clip, 0.25, &skeleton);
            assert_eq!(pose.transforms[124].pos, Vec3::splat(-5.0));
            assert_eq!(pose.transforms[127].scale, if additive { 0.0 } else { 1.0 });
        }
        // The extra dynamic track would run past the end of the last frame if decoded.
        let static_track = clip.track_settings[124];
        let dynamic = clip.track_settings[0];
        clip.track_settings.resize(128, static_track);
        let last_blend = sample_clip(&clip, 0.75, &skeleton);
        clip.track_settings.push(dynamic);
        compare(&clip, &skeleton, 0.75);
        let overlong = sample_clip(&clip, 0.75, &skeleton);
        assert_eq!(overlong.transforms[0].pos, last_blend.transforms[0].pos);
    }

    #[test]
    fn failed_clip_decode_keeps_the_whole_left_frame_or_falls_back() {
        for additive in [false, true] {
            let (mut clip, skeleton) = fixture();
            clip.additive = additive;
            // Right frame fails partway through decoding rotation on track 58.
            clip.compressed_pose_data
                .truncate(clip.compressed_pose_offsets[1] * 2 + 57 * 14 + 1);
            compare(&clip, &skeleton, 0.25);
            compare(&clip, &skeleton, 0.75);
            clip.compressed_pose_offsets.truncate(1);
            compare(&clip, &skeleton, 0.25);
            compare(&clip, &skeleton, 0.75);
            clip.frame_count = 0;
            compare(&clip, &skeleton, 0.25);
        }
    }

    #[test]
    fn fractional_clip_sample_materializes_one_frame_buffer() {
        let (clip, skeleton) = fixture();
        let (before, after) = compare(&clip, &skeleton, 0.25);
        let frame_bytes = skeleton.bone_names.len() * size_of::<SourceTransform>();
        eprintln!("AG2 128-bone frame vector capacity (bytes): buffered={before}, streamed={after}");
        assert_eq!((before, after), (2 * frame_bytes, frame_bytes));
        assert_eq!(compare(&clip, &skeleton, 0.5), (frame_bytes, frame_bytes));
    }
}

#[cfg(test)]
mod socket_pose_tests {
    use super::*;
    use crate::source2_resource::resource_id;

    const GRAPH: &str = "animgraphs/animgraph2/hero/hero.vnmgraph+shiv.vnmgraph";

    #[test]
    #[ignore = "requires the 6913 Deadlock VPK"]
    fn socket_pose_only_resets_final_absolute_position() {
        let mut archive = Ag2Archive::open_default().unwrap();
        let graph = archive.graph(resource_id(GRAPH), None, None).unwrap();
        let rig = &graph.skeleton;
        let socket = rig.bone_by_lower["reliquary_0"];
        let parent = rig.bone_by_lower["reliquary_base"];
        let tip = rig.bone_by_lower["reliquary_1"];
        let hand = rig.bone_by_lower["weaponhand_l"];
        let mut raw = Ag2Pose::from_reference(rig);
        // No dash clip or large deltas needed. The hand is coincident but not FE;
        // the tip is FE but has its own nonzero reference length.
        for i in [socket, tip, hand] {
            raw.transforms[i].pos += Vec3::new(0.125, -0.5, 0.25);
        }
        raw.transforms[socket].rot = Quat::from_rotation_x(0.65);
        raw.transforms[socket].scale = 1.375;
        let tasks = [
            PoseTask {
                deps: [0; 2],
                dep_count: 0,
                kind: PoseTaskKind::CachedPoseRead { slot: 1 },
            },
            PoseTask {
                deps: [0; 2],
                dep_count: 1,
                kind: PoseTaskKind::CachedPoseWrite { slot: 2 },
            },
        ];
        let mut cache = std::array::from_fn(|_| None);
        cache[1] = Some(raw.clone());
        let pose = evaluate_tasks(&tasks, &graph, &mut archive, &mut cache).unwrap();
        assert_eq!(
            cache[2].as_ref().unwrap().transforms[socket].pos,
            raw.transforms[socket].pos
        );
        for (i, (out, src)) in pose.transforms.iter().zip(&raw.transforms).enumerate() {
            assert_eq!(out.rot, src.rot);
            assert_eq!(out.scale, src.scale);
            assert_eq!(
                out.pos,
                if i == socket {
                    rig.reference_pose[i].pos
                } else {
                    src.pos
                },
                "bone {i}"
            );
        }
        let mut mid = Ag2Pose::from_reference(rig);
        interpolate_poses(&pose, &Ag2Pose::from_reference(rig), 0.37, &mut mid);
        let mut model = Vec::new();
        mid.to_model_space(rig, &mut model);
        assert_eq!(
            model[socket].pos,
            model[parent].mul(rig.reference_pose[socket]).pos
        );
        assert_eq!(model[tip].pos, model[socket].mul(mid.transforms[tip]).pos);
    }

    #[test]
    #[ignore = "requires the 6913 Deadlock VPK"]
    fn socket_pose_never_rewrites_deltas_or_another_graph() {
        let mut archive = Ag2Archive::open_default().unwrap();
        let graph = archive.graph(resource_id(GRAPH), None, None).unwrap();
        let socket = graph.skeleton.bone_by_lower["reliquary_0"];
        let mut other = (*graph).clone();
        other.path.push_str(".other");
        for (graph, additive) in [(&*graph, true), (&other, false)] {
            let mut raw = Ag2Pose::from_reference(&graph.skeleton);
            raw.additive = additive;
            let pos = Vec3::Z * 400.;
            raw.transforms[socket].pos = pos;
            let mut cache = std::array::from_fn(|_| None);
            cache[0] = Some(raw);
            let task = PoseTask {
                deps: [0; 2],
                dep_count: 0,
                kind: PoseTaskKind::CachedPoseRead { slot: 0 },
            };
            let out = evaluate_tasks(&[task], graph, &mut archive, &mut cache).unwrap();
            assert_eq!(out.additive, additive);
            assert_eq!(out.transforms[socket].pos, pos);
        }
    }

    #[test]
    #[ignore = "requires the 6913 Deadlock VPK"]
    fn socket_pose_mounted_dash_keeps_raw_clip_but_pins_final_sample() {
        let mut archive = Ag2Archive::open_default().unwrap();
        let path = "models/heroes_staging/shiv/clips/dash_ground.vnmclip";
        let graph = archive
            .graph(resource_id(GRAPH), None, Some(&[resource_id(path)]))
            .unwrap();
        let time = 0.25241473; // 115804130, tick 4037
        let rig = &graph.skeleton;
        let raw = sample_clip(&archive.clip(path).unwrap(), time, rig);
        let expected = Vec3::new(-3.160009, -8.263421, -2.930866);
        assert!((raw.transforms[138].pos * 0.0254 - expected).length() < 1e-4);
        let resource_idx = graph
            .resources
            .iter()
            .position(|resource| resource == path)
            .unwrap();
        let task = PoseTask {
            deps: [0; 2],
            dep_count: 0,
            kind: PoseTaskKind::Sample {
                resource_idx,
                normalized_time: time,
            },
        };
        let mut cache = std::array::from_fn(|_| None);
        let out = evaluate_tasks(&[task], &graph, &mut archive, &mut cache).unwrap();
        assert_eq!(out.transforms[138].pos, rig.reference_pose[138].pos);
        assert_eq!(out.transforms[138].rot, raw.transforms[138].rot);
        assert_eq!(out.transforms[139].pos, raw.transforms[139].pos);
    }
}
