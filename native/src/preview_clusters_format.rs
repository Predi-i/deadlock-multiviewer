#![allow(dead_code)]
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"DMPC";
const VERSION: u32 = 5;

pub const UV0_RANGE: f32 = 64.0;

pub const POS_MIN: f32 = -384.0;
pub const POS_SPAN: f32 = 768.0;
const POS_MAX_Q: f32 = 2_097_151.0; // (1 << 21) - 1

/// Quantizes a world position in `[-384..384] m` into 3x21-bit packed `u32x2` (`0.366 mm` accuracy,
/// zero cluster-boundary seams).
#[inline]
pub fn encode_pos_21(p: [f32; 3]) -> [u32; 2] {
    let q = |v: f32| -> u64 {
        let t = ((v - POS_MIN) / POS_SPAN).clamp(0.0, 1.0);
        (t * POS_MAX_Q).round() as u64
    };
    let qx = q(p[0]);
    let qy = q(p[1]);
    let qz = q(p[2]);
    let bits = qx | (qy << 21) | (qz << 42);
    [bits as u32, (bits >> 32) as u32]
}

/// Decodes a 3x21-bit packed world position back to `[f32; 3]` (matches WGSL `decode_pos_21`).
#[inline]
pub fn decode_pos_21(packed: [u32; 2]) -> [f32; 3] {
    let qx = packed[0] & 0x1F_FFFF;
    let qy = (packed[0] >> 21) | ((packed[1] & 0x3FF) << 11);
    let qz = (packed[1] >> 10) & 0x1F_FFFF;
    let scale = POS_SPAN / POS_MAX_Q;
    [
        qx as f32 * scale + POS_MIN,
        qy as f32 * scale + POS_MIN,
        qz as f32 * scale + POS_MIN,
    ]
}

/// Encodes a unit 3D normal into 2x8-bit signed octahedral coordinates (`~0.55°` max error).
#[inline]
pub fn encode_oct_snorm8(n: [f32; 3]) -> [i8; 2] {
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    let [nx, ny, nz] = if len > 1e-6 {
        [n[0] / len, n[1] / len, n[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    };
    let l1 = (nx.abs() + ny.abs() + nz.abs()).max(1e-8);
    let mut ox = nx / l1;
    let mut oy = ny / l1;
    if nz < 0.0 {
        let sx = if ox >= 0.0 { 1.0 } else { -1.0 };
        let sy = if oy >= 0.0 { 1.0 } else { -1.0 };
        let new_ox = (1.0 - oy.abs()) * sx;
        let new_oy = (1.0 - ox.abs()) * sy;
        ox = new_ox;
        oy = new_oy;
    }
    [
        (ox.clamp(-1.0, 1.0) * 127.0).round() as i8,
        (oy.clamp(-1.0, 1.0) * 127.0).round() as i8,
    ]
}

/// Decodes a 2x8-bit octahedral normal packed in the low 16 bits of `norm_surf` (matches WGSL).
#[inline]
pub fn decode_oct_snorm8(norm_surf: u32) -> [f32; 3] {
    let sx = (norm_surf & 0xFF) as u8 as i8;
    let sy = ((norm_surf >> 8) & 0xFF) as u8 as i8;
    let ex = (f32::from(sx) / 127.0).clamp(-1.0, 1.0);
    let ey = (f32::from(sy) / 127.0).clamp(-1.0, 1.0);
    let mut x = ex;
    let mut y = ey;
    let z = 1.0 - ex.abs() - ey.abs();
    if z < 0.0 {
        let sx_f = if x >= 0.0 { 1.0 } else { -1.0 };
        let sy_f = if y >= 0.0 { 1.0 } else { -1.0 };
        let nx = (1.0 - y.abs()) * sx_f;
        let ny = (1.0 - x.abs()) * sy_f;
        x = nx;
        y = ny;
    }
    let inv = (x * x + y * y + z * z).sqrt().max(1e-8).recip();
    [x * inv, y * inv, z * inv]
}

/// Packs octahedral normal `[i8; 2]` + `[layer, alpha_cutoff_u8, has_lm, unlit]` into one `u32`.
#[inline]
pub fn pack_norm_surf(normal: [f32; 3], surface: [u8; 4]) -> u32 {
    let oct = encode_oct_snorm8(normal);
    let nx = u32::from(oct[0] as u8);
    let ny = u32::from(oct[1] as u8);
    let layer = u32::from(surface[0]);
    let cutoff_6 = ((u32::from(surface[1]) * 63 + 127) / 255).min(63);
    let has_lm = u32::from(surface[2] != 0);
    let unlit = u32::from(surface[3] != 0);
    nx | (ny << 8) | (layer << 16) | (cutoff_6 << 24) | (has_lm << 30) | (unlit << 31)
}

/// Encodes wrapped albedo UV0 in `[-64, 64]` into `Snorm16x2` (`0.00195` step, <0.25 texel at 128px).
#[inline]
pub fn encode_uv0_snorm16(uv: [f32; 2]) -> [i16; 2] {
    let q = |v: f32| -> i16 {
        ((v / UV0_RANGE).clamp(-1.0, 1.0) * 32767.0).round() as i16
    };
    [q(uv[0]), q(uv[1])]
}

/// Decodes `Snorm16x2` albedo UV0 back to float (matches WGSL `in.albedo_uv * 64.0`).
#[inline]
pub fn decode_uv0_snorm16(uv: [i16; 2]) -> [f32; 2] {
    [
        (f32::from(uv[0]) / 32767.0).clamp(-1.0, 1.0) * UV0_RANGE,
        (f32::from(uv[1]) / 32767.0).clamp(-1.0, 1.0) * UV0_RANGE,
    ]
}

/// Encodes lightmap UV1 in `[0, 1]` into 2x16-bit unsigned-normalized coordinates (`1/65535` precision).
#[inline]
pub fn encode_uv1_unorm16(uv: [f32; 2]) -> [u16; 2] {
    [
        (uv[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (uv[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
    ]
}

pub const CLUSTER_VERTEX_BYTES: usize = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClusterVertex {
    pub pos_packed: [u32; 2],
    pub uv0: [i16; 2],
    pub uv1: [u16; 2],
    pub color: [u8; 4],
    pub norm_surf: u32,
}

impl ClusterVertex {
    #[inline]
    pub fn to_le_bytes(self) -> [u8; CLUSTER_VERTEX_BYTES] {
        let mut out = [0u8; CLUSTER_VERTEX_BYTES];
        out[0..4].copy_from_slice(&self.pos_packed[0].to_le_bytes());
        out[4..8].copy_from_slice(&self.pos_packed[1].to_le_bytes());
        out[8..10].copy_from_slice(&self.uv0[0].to_le_bytes());
        out[10..12].copy_from_slice(&self.uv0[1].to_le_bytes());
        out[12..14].copy_from_slice(&self.uv1[0].to_le_bytes());
        out[14..16].copy_from_slice(&self.uv1[1].to_le_bytes());
        out[16..20].copy_from_slice(&self.color);
        out[20..24].copy_from_slice(&self.norm_surf.to_le_bytes());
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClusterOverlayDesc {
    pub render_order: i32,
    pub write_occlusion: bool,
}

#[derive(Clone)]
pub struct ClusterMaterialDesc {
    pub page_uri: String,
    pub mask: bool,
    pub double_sided: bool,
    pub depth_bias: i32,
    pub overlay: Option<ClusterOverlayDesc>,
    pub macro_start: u32,
    pub macro_count: u32,
}

#[derive(Clone, Copy)]
pub struct VisWordMask {
    pub word: u16,
    pub _pad: u16,
    pub mask: u32,
}

#[derive(Clone, Copy)]
pub struct ClusterMacroBlock {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub cluster_start: u32,
    pub cluster_count: u32,
    pub vis_start: u32,
    pub vis_count: u32,
}

#[derive(Clone, Copy)]
pub struct ClusterEntry {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub lod0_first: u32,
    pub lod0_count: u32,
    pub lod1_first: u32,
    pub lod1_count: u32,
    pub vis_start: u32,
    pub vis_count: u32,
    pub base_vertex: i32,
    /// Packed bounding normal cone `[nx*127, ny*127, nz*127, sin_alpha_safe*127]`.
    /// `normal_cone[3] >= 126` disables backface culling for this cluster.
    pub normal_cone: [i8; 4],
}

pub struct PreviewClustersArchive {
    pub materials: Vec<ClusterMaterialDesc>,
    pub macro_blocks: Vec<ClusterMacroBlock>,
    pub clusters: Vec<ClusterEntry>,
    pub vis_masks: Vec<VisWordMask>,
    pub vertices: Vec<ClusterVertex>,
    pub indices: Vec<u16>,
}

fn write_f32_3<W: Write>(w: &mut W, v: [f32; 3]) -> io::Result<()> {
    for f in v {
        w.write_all(&f.to_le_bytes())?;
    }
    Ok(())
}

fn read_f32_3(b: &[u8]) -> [f32; 3] {
    [
        f32::from_le_bytes(b[0..4].try_into().unwrap()),
        f32::from_le_bytes(b[4..8].try_into().unwrap()),
        f32::from_le_bytes(b[8..12].try_into().unwrap()),
    ]
}

fn read_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[0..4].try_into().unwrap())
}

pub struct PreviewClustersRaw {
    pub materials: Vec<ClusterMaterialDesc>,
    pub macro_blocks: Vec<ClusterMacroBlock>,
    pub clusters: Vec<ClusterEntry>,
    pub vis_masks: Vec<VisWordMask>,
    pub vertex_bytes: Vec<u8>,
    pub index_bytes: Vec<u8>,
}

impl PreviewClustersArchive {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(self.materials.len() as u32).to_le_bytes())?;
        w.write_all(&(self.macro_blocks.len() as u32).to_le_bytes())?;
        w.write_all(&(self.clusters.len() as u32).to_le_bytes())?;
        w.write_all(&(self.vis_masks.len() as u32).to_le_bytes())?;
        w.write_all(&(self.vertices.len() as u32).to_le_bytes())?;
        w.write_all(&(self.indices.len() as u32).to_le_bytes())?;

        for m in &self.materials {
            let bytes = m.page_uri.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)?;
            let overlay_kind = match m.overlay {
                None => 0,
                Some(overlay) if overlay.write_occlusion => 2,
                Some(_) => 1,
            };
            w.write_all(&[m.mask as u8, m.double_sided as u8, overlay_kind, 0])?;
            w.write_all(&m.depth_bias.to_le_bytes())?;
            w.write_all(&m.macro_start.to_le_bytes())?;
            w.write_all(&m.macro_count.to_le_bytes())?;
            w.write_all(&m.overlay.map_or(0, |o| o.render_order).to_le_bytes())?;
        }
        for mb in &self.macro_blocks {
            write_f32_3(w, mb.min)?;
            write_f32_3(w, mb.max)?;
            w.write_all(&mb.cluster_start.to_le_bytes())?;
            w.write_all(&mb.cluster_count.to_le_bytes())?;
            w.write_all(&mb.vis_start.to_le_bytes())?;
            w.write_all(&mb.vis_count.to_le_bytes())?;
        }
        for c in &self.clusters {
            write_f32_3(w, c.min)?;
            write_f32_3(w, c.max)?;
            w.write_all(&c.lod0_first.to_le_bytes())?;
            w.write_all(&c.lod0_count.to_le_bytes())?;
            w.write_all(&c.lod1_first.to_le_bytes())?;
            w.write_all(&c.lod1_count.to_le_bytes())?;
            w.write_all(&c.vis_start.to_le_bytes())?;
            w.write_all(&c.vis_count.to_le_bytes())?;
            w.write_all(&c.base_vertex.to_le_bytes())?;
            w.write_all(&[
                c.normal_cone[0] as u8,
                c.normal_cone[1] as u8,
                c.normal_cone[2] as u8,
                c.normal_cone[3] as u8,
            ])?;
        }
        for vw in &self.vis_masks {
            w.write_all(&vw.word.to_le_bytes())?;
            w.write_all(&vw._pad.to_le_bytes())?;
            w.write_all(&vw.mask.to_le_bytes())?;
        }
        for v in &self.vertices {
            w.write_all(&v.to_le_bytes())?;
        }
        for &idx in &self.indices {
            w.write_all(&idx.to_le_bytes())?;
        }
        Ok(())
    }

    pub fn read_raw_from<R: Read>(r: &mut R) -> io::Result<PreviewClustersRaw> {
        let mut hdr = [0u8; 32];
        r.read_exact(&mut hdr)?;
        if &hdr[0..4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid clusters magic",
            ));
        }
        let ver = read_u32(&hdr[4..8]);
        if ver != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported clusters version",
            ));
        }
        let mat_cnt = read_u32(&hdr[8..12]) as usize;
        let macro_cnt = read_u32(&hdr[12..16]) as usize;
        let cluster_cnt = read_u32(&hdr[16..20]) as usize;
        let vis_cnt = read_u32(&hdr[20..24]) as usize;
        let vert_cnt = read_u32(&hdr[24..28]) as usize;
        let idx_cnt = read_u32(&hdr[28..32]) as usize;

        // Guard against corrupt cache headers triggering OOM allocations.
        let checked_bytes = |count: usize, stride: usize, limit: usize| -> io::Result<usize> {
            let bytes = count.checked_mul(stride).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Cluster cache size overflow")
            })?;
            if bytes > limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Cluster cache section exceeds safety limit",
                ));
            }
            Ok(bytes)
        };
        if mat_cnt > 100_000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Cluster cache material count exceeds safety limit",
            ));
        }
        let mbuf_len = checked_bytes(macro_cnt, 40, 256 * 1024 * 1024)?;
        let cbuf_len = checked_bytes(cluster_cnt, 56, 256 * 1024 * 1024)?;
        let vbuf_len = checked_bytes(vis_cnt, 8, 256 * 1024 * 1024)?;
        let vert_bytes_len = checked_bytes(vert_cnt, CLUSTER_VERTEX_BYTES, 1024 * 1024 * 1024)?;
        let idx_byte_len = checked_bytes(idx_cnt, 2, 512 * 1024 * 1024)?;

        let mut materials = Vec::with_capacity(mat_cnt);
        for _ in 0..mat_cnt {
            let mut lbuf = [0u8; 4];
            r.read_exact(&mut lbuf)?;
            let len = read_u32(&lbuf) as usize;
            if len > 4096 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Cluster cache URI length exceeds safety limit",
                ));
            }
            let mut sbuf = vec![0u8; len];
            r.read_exact(&mut sbuf)?;
            let page_uri = String::from_utf8(sbuf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut tail = [0u8; 20];
            r.read_exact(&mut tail)?;
            let render_order = i32::from_le_bytes(tail[16..20].try_into().unwrap());
            let overlay = match tail[2] {
                0 if render_order == 0 => None,
                kind @ (1 | 2) => Some(ClusterOverlayDesc {
                    render_order,
                    write_occlusion: kind == 2,
                }),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Invalid cluster overlay metadata",
                    ));
                }
            };
            materials.push(ClusterMaterialDesc {
                page_uri,
                mask: tail[0] != 0,
                double_sided: tail[1] != 0,
                depth_bias: i32::from_le_bytes(tail[4..8].try_into().unwrap()),
                overlay,
                macro_start: read_u32(&tail[8..12]),
                macro_count: read_u32(&tail[12..16]),
            });
        }

        let mut mbuf = vec![0u8; mbuf_len];
        r.read_exact(&mut mbuf)?;
        let macro_blocks = mbuf
            .chunks_exact(40)
            .map(|c| ClusterMacroBlock {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                cluster_start: read_u32(&c[24..28]),
                cluster_count: read_u32(&c[28..32]),
                vis_start: read_u32(&c[32..36]),
                vis_count: read_u32(&c[36..40]),
            })
            .collect();

        let mut cbuf = vec![0u8; cbuf_len];
        r.read_exact(&mut cbuf)?;
        let clusters = cbuf
            .chunks_exact(56)
            .map(|c| ClusterEntry {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                lod0_first: read_u32(&c[24..28]),
                lod0_count: read_u32(&c[28..32]),
                lod1_first: read_u32(&c[32..36]),
                lod1_count: read_u32(&c[36..40]),
                vis_start: read_u32(&c[40..44]),
                vis_count: read_u32(&c[44..48]),
                base_vertex: i32::from_le_bytes(c[48..52].try_into().unwrap()),
                normal_cone: [c[52] as i8, c[53] as i8, c[54] as i8, c[55] as i8],
            })
            .collect();

        let mut vbuf = vec![0u8; vbuf_len];
        r.read_exact(&mut vbuf)?;
        let vis_masks = vbuf
            .chunks_exact(8)
            .map(|c| VisWordMask {
                word: u16::from_le_bytes(c[0..2].try_into().unwrap()),
                _pad: u16::from_le_bytes(c[2..4].try_into().unwrap()),
                mask: read_u32(&c[4..8]),
            })
            .collect();

        let mut vertex_bytes = vec![0u8; vert_bytes_len];
        r.read_exact(&mut vertex_bytes)?;

        let padded_idx_len = (idx_byte_len + 3) & !3;
        let mut index_bytes = vec![0u8; padded_idx_len];
        r.read_exact(&mut index_bytes[..idx_byte_len])?;

        Ok(PreviewClustersRaw {
            materials,
            macro_blocks,
            clusters,
            vis_masks,
            vertex_bytes,
            index_bytes,
        })
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let raw = Self::read_raw_from(r)?;
        let vertices = raw
            .vertex_bytes
            .chunks_exact(CLUSTER_VERTEX_BYTES)
            .map(|c| ClusterVertex {
                pos_packed: [read_u32(&c[0..4]), read_u32(&c[4..8])],
                uv0: [
                    i16::from_le_bytes(c[8..10].try_into().unwrap()),
                    i16::from_le_bytes(c[10..12].try_into().unwrap()),
                ],
                uv1: [
                    u16::from_le_bytes(c[12..14].try_into().unwrap()),
                    u16::from_le_bytes(c[14..16].try_into().unwrap()),
                ],
                color: c[16..20].try_into().unwrap(),
                norm_surf: read_u32(&c[20..24]),
            })
            .collect();
        let indices = raw
            .index_bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()))
            .collect();
        Ok(Self {
            materials: raw.materials,
            macro_blocks: raw.macro_blocks,
            clusters: raw.clusters,
            vis_masks: raw.vis_masks,
            vertices,
            indices,
        })
    }
}

#[cfg(test)]
mod overlay_cache_tests {
    use super::*;

    #[test]
    fn overlay_metadata_round_trips_and_old_format_is_rejected() {
        let expected = [
            None,
            Some(ClusterOverlayDesc {
                render_order: -2,
                write_occlusion: false,
            }),
            Some(ClusterOverlayDesc {
                render_order: 8,
                write_occlusion: true,
            }),
        ];
        let archive = PreviewClustersArchive {
            materials: expected
                .into_iter()
                .map(|overlay| ClusterMaterialDesc {
                    page_uri: "albedo-0.bin".into(),
                    mask: false,
                    double_sided: true,
                    depth_bias: 64,
                    overlay,
                    macro_start: 4,
                    macro_count: 7,
                })
                .collect(),
            macro_blocks: Vec::new(),
            clusters: Vec::new(),
            vis_masks: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
        };

        let mut bytes = Vec::new();
        archive.write_to(&mut bytes).unwrap();
        let raw = PreviewClustersArchive::read_raw_from(&mut bytes.as_slice()).unwrap();
        for (mat, overlay) in raw.materials.iter().zip(expected) {
            assert_eq!(mat.overlay, overlay);
            assert!(mat.double_sided && !mat.mask);
            assert_eq!((mat.depth_bias, mat.macro_start, mat.macro_count), (64, 4, 7));
        }

        bytes[4..8].copy_from_slice(&4u32.to_le_bytes());
        let err = PreviewClustersArchive::read_raw_from(&mut bytes.as_slice()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("version"));
    }
}
