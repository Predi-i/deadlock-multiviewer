use super::archive::{Ag2Graph, bit_length};
use anyhow::{Result, bail};
use bevy::prelude::{Quat, Vec3};

const TWO_BONE_IK_RANGES: [f32; 4] = [200.0, 2000.0, 5000.0, 10000.0];

#[derive(Clone, Debug)]
pub(crate) enum BoneMaskOp {
    Definition(usize),
    Constant(f32),
    Blend { a: usize, b: usize, weight: f32 },
    Scale { a: usize, weight: f32 },
    Combine { a: usize, b: usize },
}

#[derive(Clone, Debug)]
pub(crate) enum IkTarget {
    Bone(usize),
    Transform { pos: Vec3, rot: Quat },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IkBlendMode {
    Effector,
    Pose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowBoneMode {
    RotationAndTranslation,
    RotationOnly,
    TranslationOnly,
}

#[derive(Clone, Debug)]
pub(crate) enum PoseTaskKind {
    CachedPoseWrite {
        slot: u8,
    },
    Sample {
        resource_idx: usize,
        normalized_time: f32,
    },
    Scale {
        mask: Vec<BoneMaskOp>,
    },
    ReferencePose,
    TwoBoneIk {
        effector_bone: usize,
        target: IkTarget,
        blend_mode: IkBlendMode,
        blend_weight: f32,
        allowed_stretch: f32,
    },
    CachedPoseRead {
        slot: u8,
    },
    Blend {
        weight: f32,
        mask: Option<Vec<BoneMaskOp>>,
    },
    AdditiveBlend {
        weight: f32,
        mask: Option<Vec<BoneMaskOp>>,
    },
    OverlayBlend {
        weight: f32,
        mask: Option<Vec<BoneMaskOp>>,
    },
    ModelSpaceBlend {
        weight: f32,
        mask: Option<Vec<BoneMaskOp>>,
    },
    ChainLookat,
    FollowBone {
        bone_idx: usize,
        target_bone_idx: usize,
        mode: FollowBoneMode,
    },
    ZeroPose,
    FootIk,
}

#[derive(Clone, Debug)]
pub(crate) struct PoseTask {
    pub(crate) deps: [usize; 2],
    pub(crate) dep_count: u8,
    pub(crate) kind: PoseTaskKind,
}

impl PoseTask {
    #[inline]
    pub(crate) fn dep(&self, index: usize) -> usize {
        self.deps[index]
    }
}

struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            end: bytes.len() * 8,
        }
    }

    fn read(&mut self, width: u32) -> Result<u32> {
        let w = width as usize;
        if w == 0 {
            return Ok(0);
        }
        if self.pos + w > self.end {
            bail!("AG2 bitstream truncated at {}+{w} > {}", self.pos, self.end);
        }
        let mut value = 0u32;
        for shift in 0..w {
            let bit = (self.bytes[self.pos >> 3] >> (self.pos & 7)) & 1;
            value |= u32::from(bit) << shift;
            self.pos += 1;
        }
        Ok(value)
    }

    fn read_bit(&mut self) -> Result<bool> {
        Ok(self.read(1)? != 0)
    }

    fn read_blend_weight(&mut self) -> Result<f32> {
        Ok(self.read(8)? as f32 / 255.0)
    }

    fn read_normalized_time(&mut self) -> Result<f32> {
        Ok(self.read(16)? as f32 / 65535.0)
    }

    fn read_quantized_float(&mut self, min: f32, max: f32) -> Result<f32> {
        let q = self.read(16)? as f32 / 65535.0;
        Ok(min + q * (max - min))
    }

    fn read_compressed_quat(&mut self) -> Result<Quat> {
        let w0 = self.read(16)? as u16;
        let w1 = self.read(16)? as u16;
        let w2 = self.read(16)? as u16;
        Ok(decode_quat48([w0, w1, w2]))
    }

    fn read_bone_mask(&mut self, mask_bits: u32, mask_count: usize) -> Result<Vec<BoneMaskOp>> {
        let count = self.read(5)? as usize;
        let idx_bits = bit_length(count);
        let mut ops = Vec::with_capacity(count);
        for _ in 0..count {
            let op = self.read(3)?;
            let parsed = match op {
                0 => {
                    let idx = self.read(mask_bits)? as usize;
                    if idx >= mask_count && mask_count > 0 {
                        bail!("AG2 bone mask index {idx} out of range {mask_count}");
                    }
                    BoneMaskOp::Definition(idx)
                }
                1 => BoneMaskOp::Constant(self.read_blend_weight()?),
                2 => {
                    let a = self.read(idx_bits)? as usize;
                    let b = self.read(idx_bits)? as usize;
                    let weight = self.read_blend_weight()?;
                    BoneMaskOp::Blend { a, b, weight }
                }
                3 => {
                    let a = self.read(idx_bits)? as usize;
                    let weight = self.read_blend_weight()?;
                    BoneMaskOp::Scale { a, weight }
                }
                4 => {
                    let a = self.read(idx_bits)? as usize;
                    let b = self.read(idx_bits)? as usize;
                    BoneMaskOp::Combine { a, b }
                }
                _ => bail!("Unknown AG2 bone mask op {op}"),
            };
            ops.push(parsed);
        }
        Ok(ops)
    }
}

/// Decodes a 48-bit smallest-three quaternion (shared by `.vnmclip_c` and AG2 task serializer).
#[inline]
pub(crate) fn decode_quat48(data: [u16; 3]) -> Quat {
    const MIN: f32 = -std::f32::consts::FRAC_1_SQRT_2;
    const SCALE: f32 = std::f32::consts::SQRT_2 / 32_767.0;
    let a = f32::from(data[0] & 0x7fff) * SCALE + MIN;
    let b = f32::from(data[1] & 0x7fff) * SCALE + MIN;
    let c = f32::from(data[2] & 0x7fff) * SCALE + MIN;
    let largest = (1.0 - (a * a + b * b + c * c)).max(0.0).sqrt();
    let dropped = ((data[0] >> 14) & 2) | (data[1] >> 15);
    let q = match dropped {
        0 => Quat::from_xyzw(largest, a, b, c),
        1 => Quat::from_xyzw(a, largest, b, c),
        2 => Quat::from_xyzw(a, b, largest, c),
        _ => Quat::from_xyzw(a, b, c, largest),
    };
    super::archive::norm_quat(q)
}

fn task_arity(kind: u32) -> Result<u8> {
    match kind {
        1 | 3 | 5 | 12 => Ok(0),
        0 | 2 | 4 | 10 | 11 | 13 => Ok(1),
        6 | 7 | 8 | 9 => Ok(2),
        _ => bail!("Unknown AG2 task type id {kind}"),
    }
}

/// Decodes a serialized AG2 v3 pose recipe into a topologically ordered task DAG.
pub(crate) fn decode_v3_recipe(
    graph: &Ag2Graph,
    topology_bytes: &[u8],
    dynamic_bytes: &[u8],
) -> Result<Vec<PoseTask>> {
    // 1. Decode topology bitstream (LSB-first).
    let mut topo = BitReader::new(topology_bytes);
    let dep_width = topo.read(4)?;
    let count = topo.read(dep_width)? as usize;
    if count == 0 || bit_length(count) != dep_width {
        bail!("Invalid AG2 topology count {count} for width {dep_width}");
    }
    let mut raw_tasks = Vec::with_capacity(count);
    for index in 0..count {
        let kind_id = topo.read(4)?;
        let arity = task_arity(kind_id)?;
        let mut deps = [0usize; 2];
        for slot in 0..usize::from(arity) {
            let dep = topo.read(dep_width)? as usize;
            if dep >= index {
                bail!("AG2 task {index} dependency {dep} is not earlier");
            }
            deps[slot] = dep;
        }
        raw_tasks.push((kind_id, deps, arity));
    }
    let padding = topo.end - topo.pos;
    if padding >= 8 || topo.read(padding as u32)? != 0 {
        bail!("Unexpected trailing bits in AG2 topology");
    }

    // 2. Decode dynamic payload bitstream (32-bit tick header, then per-task fields).
    let mut dyn_bits = BitReader::new(dynamic_bytes);
    let _header = dyn_bits.read(32)?;

    let res_bits = graph.resource_index_bits();
    let res_count = graph.resources.len();
    let bone_bits = graph.skeleton.bone_index_bits();
    let bone_count = graph.skeleton.bone_names.len();
    let mask_bits = graph.skeleton.mask_index_bits();
    let mask_count = graph.skeleton.masks.len();

    let mut tasks = Vec::with_capacity(count);
    for (kind_id, deps, dep_count) in raw_tasks {
        let kind = match kind_id {
            0 => PoseTaskKind::CachedPoseWrite {
                slot: dyn_bits.read(6)? as u8,
            },
            1 => {
                let resource_idx = dyn_bits.read(res_bits)? as usize;
                let normalized_time = dyn_bits.read_normalized_time()?;
                if resource_idx >= res_count {
                    bail!("AG2 sample resource {resource_idx} >= {res_count}");
                }
                PoseTaskKind::Sample {
                    resource_idx,
                    normalized_time,
                }
            }
            2 => PoseTaskKind::Scale {
                mask: dyn_bits.read_bone_mask(mask_bits, mask_count)?,
            },
            3 => PoseTaskKind::ReferencePose,
            4 => {
                let effector_bone = dyn_bits.read(bone_bits)? as usize;
                if effector_bone >= bone_count {
                    bail!("AG2 TwoBoneIK effector {effector_bone} >= {bone_count}");
                }
                let target = if dyn_bits.read_bit()? {
                    let target_bone = dyn_bits.read(bone_bits)? as usize;
                    if target_bone >= bone_count {
                        bail!("AG2 TwoBoneIK target bone {target_bone} >= {bone_count}");
                    }
                    IkTarget::Bone(target_bone)
                } else {
                    let range_idx = dyn_bits.read(2)? as usize;
                    let range = TWO_BONE_IK_RANGES[range_idx];
                    let rot = dyn_bits.read_compressed_quat()?;
                    let x = dyn_bits.read_quantized_float(-range, range)?;
                    let y = dyn_bits.read_quantized_float(-range, range)?;
                    let z = dyn_bits.read_quantized_float(-range, range)?;
                    IkTarget::Transform {
                        pos: Vec3::new(x, y, z),
                        rot,
                    }
                };
                let (blend_mode, blend_weight) = if dyn_bits.read_bit()? {
                    // In animationsystem.dll 0x457928: sete al -> bit==0 means Pose(1), bit==1 means Effector(0)
                    let bit = dyn_bits.read_bit()?;
                    let mode = if bit {
                        IkBlendMode::Effector
                    } else {
                        IkBlendMode::Pose
                    };
                    (mode, dyn_bits.read_blend_weight()?)
                } else {
                    (IkBlendMode::Effector, 1.0)
                };
                let allowed_stretch = if dyn_bits.read_bit()? {
                    dyn_bits.read_blend_weight()?
                } else {
                    0.0
                };
                PoseTaskKind::TwoBoneIk {
                    effector_bone,
                    target,
                    blend_mode,
                    blend_weight,
                    allowed_stretch,
                }
            }
            5 => PoseTaskKind::CachedPoseRead {
                slot: dyn_bits.read(6)? as u8,
            },
            6 | 7 | 8 | 9 => {
                let weight = dyn_bits.read_blend_weight()?;
                let mask = if dyn_bits.read_bit()? {
                    Some(dyn_bits.read_bone_mask(mask_bits, mask_count)?)
                } else {
                    None
                };
                match kind_id {
                    6 => PoseTaskKind::Blend { weight, mask },
                    7 => PoseTaskKind::AdditiveBlend { weight, mask },
                    8 => PoseTaskKind::OverlayBlend { weight, mask },
                    _ => PoseTaskKind::ModelSpaceBlend { weight, mask },
                }
            }
            10 => {
                // ChainLookat: consume exact serialized bits to stay aligned.
                let _bone = dyn_bits.read(bone_bits)?;
                let _hdr = dyn_bits.read(3)?;
                let _ = (dyn_bits.read(16)?, dyn_bits.read(16)?, dyn_bits.read(16)?);
                if dyn_bits.read_bit()? {
                    let _ = (dyn_bits.read(16)?, dyn_bits.read(16)?, dyn_bits.read(16)?);
                }
                let extra = dyn_bits.read(3)?;
                if extra != 0 {
                    if dyn_bits.read_bit()? {
                        let _ = dyn_bits.read(7)?;
                    }
                    let _ = dyn_bits.read_normalized_time()?;
                }
                PoseTaskKind::ChainLookat
            }
            11 => {
                let bone_idx = dyn_bits.read(bone_bits)? as usize;
                let target_bone_idx = dyn_bits.read(bone_bits)? as usize;
                if bone_idx >= bone_count || target_bone_idx >= bone_count {
                    bail!(
                        "AG2 FollowBone ({bone_idx}, {target_bone_idx}) >= {bone_count}"
                    );
                }
                let mode = match dyn_bits.read(2)? {
                    1 => FollowBoneMode::RotationOnly,
                    2 => FollowBoneMode::TranslationOnly,
                    _ => FollowBoneMode::RotationAndTranslation,
                };
                PoseTaskKind::FollowBone {
                    bone_idx,
                    target_bone_idx,
                    mode,
                }
            }
            12 => PoseTaskKind::ZeroPose,
            13 => {
                // FootIK: consume exact serialized bits to stay aligned.
                let _left = dyn_bits.read(bone_bits)?;
                let _right = dyn_bits.read(bone_bits)?;
                for _ in 0..2 {
                    if dyn_bits.read_bit()? {
                        let _ = dyn_bits.read(bone_bits)?;
                    } else {
                        let _ = dyn_bits.read_compressed_quat()?;
                        let _ = (dyn_bits.read(16)?, dyn_bits.read(16)?, dyn_bits.read(16)?);
                    }
                }
                if dyn_bits.read_bit()? {
                    let _ = dyn_bits.read_bit()?;
                    let _ = dyn_bits.read_blend_weight()?;
                }
                PoseTaskKind::FootIk
            }
            _ => bail!("Unhandled AG2 task kind {kind_id}"),
        };
        tasks.push(PoseTask {
            deps,
            dep_count,
            kind,
        });
    }

    Ok(tasks)
}
