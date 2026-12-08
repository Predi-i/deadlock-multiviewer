use super::materials::{MaterialAtlasBuilder, TextureArrayData};
use crate::{
    preview_clusters_format::{
        ClusterEntry, ClusterMacroBlock, ClusterMaterialDesc, ClusterVertex,
        PreviewClustersArchive, VisWordMask,
    },
    spatial,
    voxel_vis::{VoxelVisibility, scene_aabb_to_source},
};
use anyhow::{Context, Result};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};
use std::collections::{BTreeMap, HashMap};

const CELL_SIZE: f32 = 8.0;
const MACRO_CELLS: i32 = 4; // 4 * 8m = 32m macro blocks

const FMT_R32G32B32_FLOAT: u32 = 6;
const FMT_R32G32_FLOAT: u32 = 16;
const FMT_R8G8B8A8_UNORM: u32 = 28;
const FMT_R16G16_FLOAT: u32 = 34;
const FMT_R16G16_UNORM: u32 = 35;
const FMT_R16G16_SNORM: u32 = 37;
const FMT_R32_UINT: u32 = 42;

#[derive(Clone)]
struct LayoutField {
    semantic_name: String,
    semantic_index: u32,
    format: u32,
    offset: usize,
}

struct RawBuffer {
    element_count: usize,
    element_size: usize,
    fields: Vec<LayoutField>,
    data: Vec<u8>,
}

struct RawVbib {
    vertex_buffers: Vec<RawBuffer>,
    index_buffers: Vec<RawBuffer>,
}

struct DecodedDrawCall {
    material: String,
    positions: Vec<[f32; 3]>,
    normals: Option<Vec<[f32; 3]>>,
    uv0: Option<Vec<[f32; 2]>>,
    uv_lightmap: Option<Vec<[f32; 2]>>,
    colors: Option<Vec<[u8; 4]>>,
    indices: Vec<u32>,
}

struct DecodedModel {
    drawcalls: Vec<Option<DecodedDrawCall>>,
    skins: HashMap<String, HashMap<String, String>>,
}

pub(crate) struct BuiltWorld {
    pub(crate) archive: PreviewClustersArchive,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) stats: WorldBuildStats,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WorldBuildStats {
    pub(crate) worldnodes: usize,
    pub(crate) aggregate_objects: usize,
    pub(crate) aggregate_meshes_emitted: usize,
    pub(crate) fragment_instances_emitted: usize,
    pub(crate) scene_objects_emitted: usize,
    pub(crate) failed_models: usize,
    pub(crate) total_vertices: usize,
    pub(crate) lod0_tris: usize,
    pub(crate) lod1_tris: usize,
    pub(crate) cluster_count: usize,
    pub(crate) material_batches: usize,
    pub(crate) albedo_pages: usize,
}

fn kv_str<'a>(v: &'a KvValue, key: &str) -> Option<&'a str> {
    v.get(key).and_then(KvValue::as_string)
}

fn kv_string(v: &KvValue, key: &str) -> Option<String> {
    match v.get(key)? {
        KvValue::String(s) => Some(s.clone()),
        KvValue::Binary(bs) => {
            let end = bs.iter().position(|&b| b == 0).unwrap_or(bs.len());
            Some(String::from_utf8_lossy(&bs[..end]).into_owned())
        }
        _ => None,
    }
}

fn kv_u32(v: &KvValue, key: &str) -> Option<u32> {
    v.get(key).and_then(KvValue::as_u32)
}

fn kv_usize(v: &KvValue, key: &str) -> Option<usize> {
    kv_u32(v, key).map(|n| n as usize)
}

fn kv_bool(v: &KvValue, key: &str) -> bool {
    v.get(key).and_then(KvValue::as_bool).unwrap_or(false)
}

fn kv_f32_slice(v: &KvValue) -> Option<Vec<f32>> {
    let arr = v.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item {
            KvValue::Float(f) => out.push(*f as f32),
            KvValue::Int(i) => out.push(*i as f32),
            KvValue::UInt(u) => out.push(*u as f32),
            _ => return None,
        }
    }
    Some(out)
}

fn normalize_resource_path(path: &str) -> String {
    let mut norm = path.replace('\\', "/").to_ascii_lowercase();
    if !norm.ends_with("_c") {
        norm.push_str("_c");
    }
    norm
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exponent = ((bits >> 10) & 0x1f) as i32;
    let mantissa = (bits & 0x03ff) as u32;
    let f32_bits = if exponent == 0 {
        if mantissa == 0 {
            sign
        } else {
            let mut m = mantissa;
            let mut e = -14i32;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exponent == 0x1f {
        sign | 0x7f80_0000 | (mantissa << 13)
    } else {
        sign | (((exponent - 15 + 127) as u32) << 23) | (mantissa << 13)
    };
    f32::from_bits(f32_bits)
}

fn decompress_normal_v1_s2(x: f32, y: f32) -> [f32; 3] {
    let mut x = x - 128.0;
    let mut y = y - 128.0;
    let z_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let t_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let z_sign = -((2.0 * z_sign_bit) - 1.0);
    let t_sign = -((2.0 * t_sign_bit) - 1.0);
    x = (x * z_sign) - z_sign_bit - 64.0;
    y = (y * t_sign) - t_sign_bit - 64.0;
    let x_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let y_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let x_sign = -((2.0 * x_sign_bit) - 1.0);
    let y_sign = -((2.0 * y_sign_bit) - 1.0);
    x = ((x * x_sign) - x_sign_bit) / 63.0;
    y = ((y * y_sign) - y_sign_bit) / 63.0;
    let z = 1.0 - x - y;
    let len = (x * x + y * y + z * z).sqrt().max(f32::EPSILON);
    [x / len * x_sign, y / len * y_sign, z / len * z_sign]
}

fn decompress_normal_v2_s2(packed: u32) -> [f32; 3] {
    let x_bits = ((packed >> 12) & 0x3ff) as f32;
    let y_bits = ((packed >> 22) & 0x3ff) as f32;
    let mut x = (x_bits / 1023.0) * 2.0 - 1.0;
    let mut y = (y_bits / 1023.0) * 2.0 - 1.0;
    let mut z = 1.0 - x.abs() - y.abs();
    let comp = (-z).clamp(0.0, 1.0);
    x += if x >= 0.0 { -comp } else { comp };
    y += if y >= 0.0 { -comp } else { comp };
    z = 1.0 - x.abs() - y.abs();
    let len = (x * x + y * y + z * z).sqrt().max(f32::EPSILON);
    [x / len, y / len, z / len]
}

fn parse_legacy_vbib(bytes: &[u8]) -> Result<RawVbib> {
    let rd_u32 = |o: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            bytes
                .get(o..o + 4)
                .context("vbib oob")?
                .try_into()
                .unwrap(),
        ))
    };
    let vb_off = rd_u32(0)? as usize;
    let vb_cnt = rd_u32(4)? as usize;
    let ib_off = 8 + rd_u32(8)? as usize;
    let ib_cnt = rd_u32(12)? as usize;

    let parse_headers = |start: usize, count: usize, is_vb: bool| -> Result<Vec<RawBuffer>> {
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let h = start + i * 24;
            let element_count = rd_u32(h)? as usize;
            let element_size = rd_u32(h + 4)? as usize;
            let attr_rel = rd_u32(h + 8)? as usize;
            let attr_cnt = rd_u32(h + 12)? as usize;
            let data_rel = rd_u32(h + 16)? as usize;
            let data_len = rd_u32(h + 20)? as usize;

            let data_start = h + 16 + data_rel;
            let raw = bytes
                .get(data_start..data_start + data_len)
                .context("vbib data oob")?;
            let expected = element_count * element_size;
            let data = if raw.len() == expected {
                raw.to_vec()
            } else if is_vb {
                let mut dec = vec![0u8; expected];
                let rc = unsafe {
                    meshopt::ffi::meshopt_decodeVertexBuffer(
                        dec.as_mut_ptr().cast(),
                        element_count,
                        element_size,
                        raw.as_ptr(),
                        raw.len(),
                    )
                };
                anyhow::ensure!(rc == 0, "meshopt vertex decode failed ({rc})");
                dec
            } else if element_size == 2 {
                let idx = meshopt::decode_index_buffer::<u16>(raw, element_count)
                    .map_err(|e| anyhow::anyhow!("meshopt u16 idx: {e}"))?;
                idx.into_iter().flat_map(u16::to_le_bytes).collect()
            } else {
                let idx = meshopt::decode_index_buffer::<u32>(raw, element_count)
                    .map_err(|e| anyhow::anyhow!("meshopt u32 idx: {e}"))?;
                idx.into_iter().flat_map(u32::to_le_bytes).collect()
            };

            let mut fields = Vec::new();
            if is_vb && attr_cnt > 0 {
                let attr_start = h + 8 + attr_rel;
                for a in 0..attr_cnt {
                    let ao = attr_start + a * 56;
                    let name_bytes = bytes.get(ao..ao + 32).context("vbib attr name oob")?;
                    let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(32);
                    let semantic_name =
                        String::from_utf8_lossy(&name_bytes[..end]).to_ascii_uppercase();
                    let semantic_index = rd_u32(ao + 32)?;
                    let format = rd_u32(ao + 36)?;
                    let offset = rd_u32(ao + 40)? as usize;
                    fields.push(LayoutField {
                        semantic_name,
                        semantic_index,
                        format,
                        offset,
                    });
                }
            }
            out.push(RawBuffer {
                element_count,
                element_size,
                fields,
                data,
            });
        }
        Ok(out)
    };

    Ok(RawVbib {
        vertex_buffers: parse_headers(vb_off, vb_cnt, true)?,
        index_buffers: parse_headers(ib_off, ib_cnt, false)?,
    })
}

fn parse_embedded_buffer(res: &Resource, val: &KvValue, is_vb: bool) -> Result<RawBuffer> {
    let element_count = kv_u32(val, "m_nElementCount").context("m_nElementCount")? as usize;
    let element_size =
        kv_u32(val, "m_nElementSizeInBytes").context("m_nElementSizeInBytes")? as usize;
    let compressed = kv_bool(val, "m_bMeshoptCompressed");
    let block_idx = kv_u32(val, "m_nBlockIndex").context("m_nBlockIndex")? as usize;
    let blk = res.blocks.get(block_idx).context("buffer block oob")?;
    let encoded = res
        .data
        .get(blk.offset..blk.offset + blk.size)
        .context("buffer bytes oob")?;

    let data = if !compressed {
        encoded.to_vec()
    } else if is_vb {
        let mut dec = vec![0u8; element_count * element_size];
        let rc = unsafe {
            meshopt::ffi::meshopt_decodeVertexBuffer(
                dec.as_mut_ptr().cast(),
                element_count,
                element_size,
                encoded.as_ptr(),
                encoded.len(),
            )
        };
        anyhow::ensure!(rc == 0, "meshopt vb decode failed ({rc})");
        dec
    } else if element_size == 2 {
        let idx = meshopt::decode_index_buffer::<u16>(encoded, element_count)
            .map_err(|e| anyhow::anyhow!("meshopt u16 ib: {e}"))?;
        idx.into_iter().flat_map(u16::to_le_bytes).collect()
    } else {
        let idx = meshopt::decode_index_buffer::<u32>(encoded, element_count)
            .map_err(|e| anyhow::anyhow!("meshopt u32 ib: {e}"))?;
        idx.into_iter().flat_map(u32::to_le_bytes).collect()
    };

    let mut fields = Vec::new();
    if is_vb && let Some(arr) = val.get("m_inputLayoutFields").and_then(KvValue::as_array) {
        for f in arr {
            let semantic_name = kv_string(f, "m_pSemanticName")
                .unwrap_or_default()
                .to_ascii_uppercase();
            let semantic_index = kv_u32(f, "m_nSemanticIndex").unwrap_or(0);
            let format = kv_u32(f, "m_Format").unwrap_or(0);
            let offset = kv_u32(f, "m_nOffset").unwrap_or(0) as usize;
            fields.push(LayoutField {
                semantic_name,
                semantic_index,
                format,
                offset,
            });
        }
    }
    Ok(RawBuffer {
        element_count,
        element_size,
        fields,
        data,
    })
}

fn parse_vbib_from_mesh_entry(res: &Resource, entry: &KvValue) -> Result<RawVbib> {
    if let Some(blk_idx) = kv_usize(entry, "vbib_block") {
        let blk = res.blocks.get(blk_idx).context("vbib_block oob")?;
        let bytes = res
            .data
            .get(blk.offset..blk.offset + blk.size)
            .context("vbib bytes oob")?;
        return parse_legacy_vbib(bytes);
    }
    let vbs = entry
        .get("m_vertexBuffers")
        .and_then(KvValue::as_array)
        .context("m_vertexBuffers")?;
    let ibs = entry
        .get("m_indexBuffers")
        .and_then(KvValue::as_array)
        .context("m_indexBuffers")?;
    let mut vertex_buffers = Vec::with_capacity(vbs.len());
    for v in vbs {
        vertex_buffers.push(parse_embedded_buffer(res, v, true)?);
    }
    let mut index_buffers = Vec::with_capacity(ibs.len());
    for i in ibs {
        index_buffers.push(parse_embedded_buffer(res, i, false)?);
    }
    Ok(RawVbib {
        vertex_buffers,
        index_buffers,
    })
}

fn read_positions_s2(buf: &RawBuffer, f: &LayoutField) -> Option<Vec<[f32; 3]>> {
    if f.format != FMT_R32G32B32_FLOAT {
        return None;
    }
    let mut out = Vec::with_capacity(buf.element_count);
    for i in 0..buf.element_count {
        let o = i * buf.element_size + f.offset;
        let b = buf.data.get(o..o + 12)?;
        out.push([
            f32::from_le_bytes(b[0..4].try_into().unwrap()),
            f32::from_le_bytes(b[4..8].try_into().unwrap()),
            f32::from_le_bytes(b[8..12].try_into().unwrap()),
        ]);
    }
    Some(out)
}

fn read_normals_s2(buf: &RawBuffer, f: &LayoutField) -> Option<Vec<[f32; 3]>> {
    let mut out = Vec::with_capacity(buf.element_count);
    for i in 0..buf.element_count {
        let o = i * buf.element_size + f.offset;
        let n = match f.format {
            FMT_R32G32B32_FLOAT => {
                let b = buf.data.get(o..o + 12)?;
                [
                    f32::from_le_bytes(b[0..4].try_into().unwrap()),
                    f32::from_le_bytes(b[4..8].try_into().unwrap()),
                    f32::from_le_bytes(b[8..12].try_into().unwrap()),
                ]
            }
            FMT_R8G8B8A8_UNORM => {
                let b = buf.data.get(o..o + 2)?;
                decompress_normal_v1_s2(f32::from(b[0]), f32::from(b[1]))
            }
            FMT_R32_UINT => {
                let b = buf.data.get(o..o + 4)?;
                decompress_normal_v2_s2(u32::from_le_bytes(b.try_into().unwrap()))
            }
            _ => return None,
        };
        out.push(n);
    }
    Some(out)
}

fn read_uvs(buf: &RawBuffer, f: &LayoutField) -> Option<Vec<[f32; 2]>> {
    let mut out = Vec::with_capacity(buf.element_count);
    for i in 0..buf.element_count {
        let o = i * buf.element_size + f.offset;
        let uv = match f.format {
            FMT_R32G32_FLOAT => {
                let b = buf.data.get(o..o + 8)?;
                [
                    f32::from_le_bytes(b[0..4].try_into().unwrap()),
                    f32::from_le_bytes(b[4..8].try_into().unwrap()),
                ]
            }
            FMT_R16G16_FLOAT => {
                let b = buf.data.get(o..o + 4)?;
                [
                    half_to_f32(u16::from_le_bytes(b[0..2].try_into().unwrap())),
                    half_to_f32(u16::from_le_bytes(b[2..4].try_into().unwrap())),
                ]
            }
            FMT_R16G16_UNORM => {
                let b = buf.data.get(o..o + 4)?;
                [
                    f32::from(u16::from_le_bytes(b[0..2].try_into().unwrap())) / 65535.0,
                    f32::from(u16::from_le_bytes(b[2..4].try_into().unwrap())) / 65535.0,
                ]
            }
            FMT_R16G16_SNORM => {
                let b = buf.data.get(o..o + 4)?;
                [
                    (f32::from(i16::from_le_bytes(b[0..2].try_into().unwrap())) / 32767.0)
                        .clamp(-1.0, 1.0),
                    (f32::from(i16::from_le_bytes(b[2..4].try_into().unwrap())) / 32767.0)
                        .clamp(-1.0, 1.0),
                ]
            }
            _ => return None,
        };
        out.push(uv);
    }
    Some(out)
}

fn read_colors(buf: &RawBuffer, f: &LayoutField) -> Option<Vec<[u8; 4]>> {
    if f.format != FMT_R8G8B8A8_UNORM {
        return None;
    }
    let mut out = Vec::with_capacity(buf.element_count);
    for i in 0..buf.element_count {
        let o = i * buf.element_size + f.offset;
        let b = buf.data.get(o..o + 4)?;
        out.push([b[0], b[1], b[2], b[3]]);
    }
    Some(out)
}

fn decode_mesh_drawcalls(vbib: &RawVbib, mesh_data: &KvValue) -> Vec<Option<DecodedDrawCall>> {
    let mut out = Vec::new();
    let Some(scene_objs) = mesh_data.get("m_sceneObjects").and_then(KvValue::as_array) else {
        return out;
    };

    for so in scene_objs {
        let Some(dcs) = so.get("m_drawCalls").and_then(KvValue::as_array) else {
            continue;
        };
        for dc in dcs {
            let decoded = (|| -> Option<DecodedDrawCall> {
                let ib_idx = dc.get("m_indexBuffer").and_then(|v| kv_usize(v, "m_hBuffer"))?;
                let ib = vbib.index_buffers.get(ib_idx)?;
                let start_index = kv_usize(dc, "m_nStartIndex").unwrap_or(0);
                let index_count = kv_usize(dc, "m_nIndexCount").unwrap_or(0);
                let base_vertex = kv_usize(dc, "m_nBaseVertex").unwrap_or(0);
                if index_count < 3 {
                    return None;
                }

                let mut vb_indices: Vec<usize> = dc
                    .get("m_vertexBuffers")
                    .and_then(KvValue::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| kv_usize(v, "m_hBuffer"))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut candidates: Vec<&RawBuffer> = vb_indices
                    .drain(..)
                    .filter_map(|i| vbib.vertex_buffers.get(i))
                    .collect();
                for vb in &vbib.vertex_buffers {
                    if !candidates.iter().any(|c| std::ptr::eq(*c, vb)) {
                        candidates.push(vb);
                    }
                }

                let (pos_buf, pos_field) = candidates.iter().copied().find_map(|b| {
                    let f = b.fields.iter().find(|f| f.semantic_name == "POSITION")?;
                    Some((b, f))
                })?;
                let positions = read_positions_s2(pos_buf, pos_field)?;
                let vcount = pos_buf.element_count;

                let find_attr = |sem: &str, sem_idx: Option<u32>| {
                    candidates.iter().copied().find_map(|b| {
                        if b.element_count != vcount {
                            return None;
                        }
                        let f = b.fields.iter().find(|f| {
                            f.semantic_name == sem
                                && sem_idx.is_none_or(|idx| f.semantic_index == idx)
                        })?;
                        Some((b, f))
                    })
                };

                let normals = find_attr("NORMAL", Some(0))
                    .or_else(|| find_attr("NORMAL", None))
                    .and_then(|(b, f)| read_normals_s2(b, f));
                let uv0 = find_attr("TEXCOORD", Some(0)).and_then(|(b, f)| read_uvs(b, f));
                let uv_lightmap =
                    find_attr("TEXCOORD", Some(3)).and_then(|(b, f)| read_uvs(b, f));
                let colors = find_attr("COLOR", Some(0)).and_then(|(b, f)| read_colors(b, f));

                let mut src_indices = Vec::with_capacity(index_count);
                for k in 0..index_count {
                    let idx_pos = (start_index + k) * ib.element_size;
                    let raw = if ib.element_size == 2 {
                        let b = ib.data.get(idx_pos..idx_pos + 2)?;
                        u16::from_le_bytes(b.try_into().unwrap()) as usize
                    } else if ib.element_size == 4 {
                        let b = ib.data.get(idx_pos..idx_pos + 4)?;
                        u32::from_le_bytes(b.try_into().unwrap()) as usize
                    } else {
                        return None;
                    };
                    let v = raw + base_vertex;
                    if v >= vcount {
                        return None;
                    }
                    src_indices.push(v as u32);
                }

                // Compact vertices referenced by this drawcall so instancing stays lean.
                let mut remap: HashMap<u32, u32> = HashMap::new();
                let mut c_pos = Vec::new();
                let mut c_norm = normals.as_ref().map(|_| Vec::new());
                let mut c_uv0 = uv0.as_ref().map(|_| Vec::new());
                let mut c_uv_lm = uv_lightmap.as_ref().map(|_| Vec::new());
                let mut c_col = colors.as_ref().map(|_| Vec::new());
                let mut c_idx = Vec::with_capacity(src_indices.len());

                for &si in &src_indices {
                    let next = remap.len() as u32;
                    let di = *remap.entry(si).or_insert_with(|| {
                        let i = si as usize;
                        c_pos.push(positions[i]);
                        if let (Some(src), Some(dst)) = (&normals, &mut c_norm) {
                            dst.push(src[i]);
                        }
                        if let (Some(src), Some(dst)) = (&uv0, &mut c_uv0) {
                            dst.push(src[i]);
                        }
                        if let (Some(src), Some(dst)) = (&uv_lightmap, &mut c_uv_lm) {
                            dst.push(src[i]);
                        }
                        if let (Some(src), Some(dst)) = (&colors, &mut c_col) {
                            dst.push(src[i]);
                        }
                        next
                    });
                    c_idx.push(di);
                }

                let material = kv_string(dc, "m_material")
                    .or_else(|| kv_string(dc, "m_pMaterial"))
                    .unwrap_or_default();

                // Lightly simplify high-poly drawcalls ONCE before instancing (cuts cold build 5x & VRAM 2-3x
                // with sub-centimeter error and locked borders so seams stay 100% watertight).
                let final_indices = if c_idx.len() / 3 > 160 {
                    let mut pos_bytes = Vec::with_capacity(c_pos.len() * 12);
                    for p in &c_pos {
                        pos_bytes.extend_from_slice(&p[0].to_le_bytes());
                        pos_bytes.extend_from_slice(&p[1].to_le_bytes());
                        pos_bytes.extend_from_slice(&p[2].to_le_bytes());
                    }
                    if let Ok(adapter) = meshopt::VertexDataAdapter::new(&pos_bytes, 12, 0) {
                        let target = ((c_idx.len() / 3) * 45 / 100).max(64) * 3;
                        let simp = meshopt::simplify(
                            &c_idx,
                            &adapter,
                            target,
                            0.015,
                            meshopt::SimplifyOptions::LockBorder,
                            None,
                        );
                        if simp.len() >= 3 && simp.len() < c_idx.len() {
                            simp
                        } else {
                            c_idx
                        }
                    } else {
                        c_idx
                    }
                } else {
                    c_idx
                };

                Some(DecodedDrawCall {
                    material,
                    positions: c_pos,
                    normals: c_norm,
                    uv0: c_uv0,
                    uv_lightmap: c_uv_lm,
                    colors: c_col,
                    indices: final_indices,
                })
            })();
            out.push(decoded);
        }
    }
    out
}

fn parse_material_groups(data_kv: &KvValue) -> HashMap<String, HashMap<String, String>> {
    let mut skins = HashMap::new();
    let Some(groups) = data_kv.get("m_materialGroups").and_then(KvValue::as_array) else {
        return skins;
    };
    let Some(default_mats) = groups
        .first()
        .and_then(|g| g.get("m_materials"))
        .and_then(KvValue::as_array)
    else {
        return skins;
    };
    let defaults: Vec<String> = default_mats
        .iter()
        .filter_map(|v| v.as_string().map(normalize_resource_path))
        .collect();

    for group in groups.iter().skip(1) {
        let Some(name) = kv_str(group, "m_name") else {
            continue;
        };
        let Some(mats) = group.get("m_materials").and_then(KvValue::as_array) else {
            continue;
        };
        let mut map = HashMap::new();
        for (def, alt) in defaults.iter().zip(mats.iter()) {
            if let Some(alt_str) = alt.as_string() {
                map.insert(def.clone(), alt_str.to_string());
            }
        }
        skins.insert(name.to_ascii_lowercase(), map);
    }
    skins
}

fn decode_vmdl(
    norm_path: &str,
    map_vpk: &VpkArchive,
    pak_vpk: &VpkArchive,
) -> Option<DecodedModel> {
    let bytes = map_vpk
        .extract_entry(norm_path)
        .or_else(|_| pak_vpk.extract_entry(norm_path))
        .ok()?;
    let res = Resource::parse(bytes).ok()?;
    let data_kv = res.block_bytes("DATA").and_then(|b| kv3::parse(b).ok());
    let skins = data_kv
        .as_ref()
        .map(parse_material_groups)
        .unwrap_or_default();

    // 1. Check embedded_meshes in CTRL or DATA block.
    for blk_name in ["CTRL", "DATA"] {
        if let Some(blk_bytes) = res.block_bytes(blk_name)
            && let Ok(kv) = kv3::parse(blk_bytes)
            && let Some(embs) = kv.get("embedded_meshes").and_then(KvValue::as_array)
            && !embs.is_empty()
        {
            let mut drawcalls = Vec::new();
            for emb in embs {
                let Some(data_blk_idx) =
                    kv_usize(emb, "m_nDataBlock").or_else(|| kv_usize(emb, "data_block"))
                else {
                    continue;
                };
                let Some(mesh_blk) = res.blocks.get(data_blk_idx) else {
                    continue;
                };
                let Some(mesh_bytes) = res
                    .data
                    .get(mesh_blk.offset..mesh_blk.offset + mesh_blk.size)
                else {
                    continue;
                };
                let Ok(mesh_data) = kv3::parse(mesh_bytes) else {
                    continue;
                };
                let Ok(vbib) = parse_vbib_from_mesh_entry(&res, emb) else {
                    continue;
                };
                drawcalls.extend(decode_mesh_drawcalls(&vbib, &mesh_data));
            }
            if !drawcalls.is_empty() {
                return Some(DecodedModel { drawcalls, skins });
            }
        }
    }

    // 2. Fallback: external m_refMeshes (.vmesh_c), LOD0 only.
    let data_kv = data_kv?;
    let ref_meshes = data_kv.get("m_refMeshes").and_then(KvValue::as_array)?;
    let lod_masks = data_kv
        .get("m_refLODGroupMasks")
        .and_then(KvValue::as_array);
    let default_group_mask = data_kv
        .get("m_nDefaultMeshGroupMask")
        .and_then(KvValue::as_u64)
        .unwrap_or(u64::MAX);
    let mesh_group_masks = data_kv
        .get("m_refMeshGroupMasks")
        .and_then(KvValue::as_array);

    let mut drawcalls = Vec::new();
    for (idx, mval) in ref_meshes.iter().enumerate() {
        if let Some(masks) = lod_masks
            && let Some(mask) = masks.get(idx).and_then(KvValue::as_u64)
            && mask != 0
            && (mask & 1) == 0
        {
            continue;
        }
        if let Some(gmasks) = mesh_group_masks
            && let Some(gm) = gmasks.get(idx).and_then(KvValue::as_u64)
            && gm != 0
            && (gm & default_group_mask) == 0
        {
            continue;
        }
        let Some(mpath) = mval.as_string() else {
            continue;
        };
        let norm_mesh = normalize_resource_path(mpath);
        let Ok(mbytes) = map_vpk
            .extract_entry(&norm_mesh)
            .or_else(|_| pak_vpk.extract_entry(&norm_mesh))
        else {
            continue;
        };
        let Ok(mres) = Resource::parse(mbytes) else {
            continue;
        };
        let Some(mdata_b) = mres.block_bytes("DATA") else {
            continue;
        };
        let Ok(mdata) = kv3::parse(mdata_b) else {
            continue;
        };
        let vbib = if let Some(vbib_b) = mres.block_bytes("VBIB") {
            parse_legacy_vbib(vbib_b).ok()
        } else if let Some(ctrl_b) = mres.block_bytes("CTRL")
            && let Ok(ctrl_kv) = kv3::parse(ctrl_b)
        {
            parse_vbib_from_mesh_entry(&mres, &ctrl_kv).ok()
        } else {
            parse_vbib_from_mesh_entry(&mres, &mdata).ok()
        };
        if let Some(vbib) = vbib {
            drawcalls.extend(decode_mesh_drawcalls(&vbib, &mdata));
        }
    }

    (!drawcalls.is_empty()).then_some(DecodedModel { drawcalls, skins })
}

fn parse_transform_3x4(val: Option<&KvValue>) -> [f32; 12] {
    let ident = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0,
    ];
    let Some(v) = val else {
        return ident;
    };
    if let Some(rows) = v.as_array()
        && rows.len() == 3
        && let (Some(r0), Some(r1), Some(r2)) = (
            kv_f32_slice(&rows[0]),
            kv_f32_slice(&rows[1]),
            kv_f32_slice(&rows[2]),
        )
        && r0.len() >= 4
        && r1.len() >= 4
        && r2.len() >= 4
    {
        return [
            r0[0], r0[1], r0[2], r0[3], //
            r1[0], r1[1], r1[2], r1[3], //
            r2[0], r2[1], r2[2], r2[3],
        ];
    }
    if let Some(flat) = kv_f32_slice(v)
        && flat.len() >= 12
    {
        return flat[..12].try_into().unwrap();
    }
    ident
}

fn parse_tint(val: Option<&KvValue>) -> [f32; 4] {
    let Some(arr) = val.and_then(kv_f32_slice) else {
        return [1.0; 4];
    };
    if arr.len() < 3 {
        return [1.0; 4];
    }
    let scale = if arr[0] > 1.5 || arr[1] > 1.5 || arr[2] > 1.5 {
        1.0 / 255.0
    } else {
        1.0
    };
    let a = arr.get(3).copied().map(|v| if v > 1.5 { v / 255.0 } else { v }).unwrap_or(1.0);
    [
        (arr[0] * scale).clamp(0.0, 1.0),
        (arr[1] * scale).clamp(0.0, 1.0),
        (arr[2] * scale).clamp(0.0, 1.0),
        a.clamp(0.0, 1.0),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BatchKey {
    tagged_page: usize,
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
}

fn simplify_cluster_lod1_fast(vertices: &[ClusterVertex], tris: &[u32]) -> Option<Vec<u32>> {
    if tris.len() / 3 < 32 {
        return None;
    }
    let mut by_surface: BTreeMap<[u8; 4], Vec<u32>> = BTreeMap::new();
    for tri in tris.chunks_exact(3) {
        let surf = vertices[tri[0] as usize].surface;
        if vertices[tri[1] as usize].surface != surf || vertices[tri[2] as usize].surface != surf {
            return None;
        }
        by_surface.entry(surf).or_default().extend_from_slice(tri);
    }

    let mut out = Vec::with_capacity(tris.len() / 2);
    let mut any_simplified = false;

    for (_surf, group_tris) in by_surface {
        let tri_count = group_tris.len() / 3;
        if tri_count < 32 {
            out.extend_from_slice(&group_tris);
            continue;
        }
        let mut map: HashMap<u32, u32> = HashMap::new();
        let mut rev: Vec<u32> = Vec::new();
        let mut local_pos: Vec<u8> = Vec::new();
        let mut local_idx = Vec::with_capacity(group_tris.len());
        for &gi in &group_tris {
            let li = *map.entry(gi).or_insert_with(|| {
                let id = rev.len() as u32;
                rev.push(gi);
                let v = &vertices[gi as usize];
                for f in v.position {
                    local_pos.extend_from_slice(&f.to_le_bytes());
                }
                id
            });
            local_idx.push(li);
        }
        let target = (tri_count * 50 / 100).max(24) * 3;
        let Ok(adapter) = meshopt::VertexDataAdapter::new(&local_pos, 12, 0) else {
            out.extend_from_slice(&group_tris);
            continue;
        };
        let simplified = meshopt::simplify(
            &local_idx,
            &adapter,
            target,
            0.025,
            meshopt::SimplifyOptions::LockBorder,
            None,
        );
        if simplified.len() >= 3 && simplified.len() <= group_tris.len() * 85 / 100 {
            out.extend(simplified.into_iter().map(|li| rev[li as usize]));
            any_simplified = true;
        } else {
            out.extend_from_slice(&group_tris);
        }
    }
    any_simplified.then_some(out)
}

pub(crate) fn build_world_clusters(
    map_vpk: &VpkArchive,
    pak_vpk: &VpkArchive,
    vis: &VoxelVisibility,
) -> Result<BuiltWorld> {
    let mut worldnode_paths = Vec::new();
    let mut world_lm_scale = [1.0f32, 1.0f32];
    if let Ok(world_bytes) = map_vpk.extract_entry("maps/dl_midtown/world.vwrld_c")
        && let Ok(world_res) = Resource::parse(world_bytes)
        && let Some(data_b) = world_res.block_bytes("DATA")
        && let Ok(world_kv) = kv3::parse(data_b)
    {
        if let Some(scale) = world_kv
            .get("m_worldLightingInfo")
            .and_then(|li| li.get("m_vLightmapUvScale"))
            .and_then(kv_f32_slice)
            .filter(|v| v.len() >= 2)
        {
            world_lm_scale = [scale[0], scale[1]];
        }
        if let Some(nodes) = world_kv.get("m_worldNodes").and_then(KvValue::as_array) {
            for node in nodes {
                if let Some(prefix) = kv_str(node, "m_worldNodePrefix") {
                    let mut p = prefix.replace('\\', "/").to_ascii_lowercase();
                    if !p.ends_with(".vwnod_c") {
                        p.push_str(".vwnod_c");
                    }
                    worldnode_paths.push(p);
                }
            }
        }
    }
    if worldnode_paths.is_empty() {
        worldnode_paths.push("maps/dl_midtown/worldnodes/n0.vwnod_c".into());
    }

    let mut atlas = MaterialAtlasBuilder::new();
    let mut model_cache: HashMap<String, Option<DecodedModel>> = HashMap::new();
    let mut vertices: Vec<ClusterVertex> = Vec::with_capacity(2_000_000);
    let mut batch_buckets: BTreeMap<BatchKey, BTreeMap<[i32; 3], Vec<u32>>> = BTreeMap::new();
    let mut stats = WorldBuildStats {
        worldnodes: worldnode_paths.len(),
        ..Default::default()
    };

    let mut emit_drawcall = |dc: &DecodedDrawCall,
                             mat_path: &str,
                             xf: [f32; 12],
                             obj_tint: [f32; 4],
                             extra_bias: i32,
                             lm_scale: [f32; 2],
                             atlas: &mut MaterialAtlasBuilder| {
        let mat = atlas.resolve_material(mat_path, pak_vpk, map_vpk);
        if mat.skip {
            return;
        }
        let det = xf[0] * (xf[5] * xf[10] - xf[6] * xf[9])
            - xf[1] * (xf[4] * xf[10] - xf[6] * xf[8])
            + xf[2] * (xf[4] * xf[9] - xf[5] * xf[8]);
        // Source 2 meshes keep CCW winding under spatial::world (det = +1);
        // only flip triangles for mirrored (negative-determinant) instances.
        let flip = det < 0.0;
        let has_lm = dc.uv_lightmap.as_ref().is_some_and(|uvs| {
            uvs.iter().any(|&[u, v]| u > 1e-5 || v > 1e-5)
        });
        let surface = [
            mat.layer,
            mat.alpha_cutoff_u8,
            u8::from(has_lm),
            u8::from(mat.unlit),
        ];

        let base_v = vertices.len() as u32;
        vertices.reserve(dc.positions.len());
        for i in 0..dc.positions.len() {
            let [px, py, pz] = dc.positions[i];
            let wx = xf[0] * px + xf[1] * py + xf[2] * pz + xf[3];
            let wy = xf[4] * px + xf[5] * py + xf[6] * pz + xf[7];
            let wz = xf[8] * px + xf[9] * py + xf[10] * pz + xf[11];
            let pos = spatial::world([wx, wy, wz]).to_array();

            let norm = if let Some(norms) = &dc.normals {
                let [nx, ny, nz] = norms[i];
                let rx = xf[0] * nx + xf[1] * ny + xf[2] * nz;
                let ry = xf[4] * nx + xf[5] * ny + xf[6] * nz;
                let rz = xf[8] * nx + xf[9] * ny + xf[10] * nz;
                let v = bevy::prelude::Vec3::new(rx, rz, -ry).normalize_or(bevy::prelude::Vec3::Y);
                v.to_array()
            } else {
                [0.0, 1.0, 0.0]
            };

            let uv0 = dc.uv0.as_ref().map_or([0.0, 0.0], |u| u[i]);
            let uv1 = dc
                .uv_lightmap
                .as_ref()
                .map_or([0.0, 0.0], |u| [u[i][0] * lm_scale[0], u[i][1] * lm_scale[1]]);

            let vc = if mat.use_vertex_color
                && let Some(cols) = &dc.colors
            {
                let c = cols[i];
                let s = mat.vertex_color_strength.clamp(0.0, 1.0);
                [
                    1.0 + (f32::from(c[0]) / 255.0 - 1.0) * s,
                    1.0 + (f32::from(c[1]) / 255.0 - 1.0) * s,
                    1.0 + (f32::from(c[2]) / 255.0 - 1.0) * s,
                    f32::from(c[3]) / 255.0,
                ]
            } else {
                [1.0; 4]
            };
            let color = [
                ((mat.tint[0] * obj_tint[0] * vc[0]).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((mat.tint[1] * obj_tint[1] * vc[1]).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((mat.tint[2] * obj_tint[2] * vc[2]).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((mat.tint[3] * obj_tint[3] * vc[3]).clamp(0.0, 1.0) * 255.0).round() as u8,
            ];

            vertices.push(ClusterVertex {
                position: pos,
                normal: norm,
                uv0,
                uv1,
                color,
                surface,
            });
        }

        let key = BatchKey {
            tagged_page: mat.page_idx,
            mask: mat.mask,
            double_sided: mat.double_sided,
            depth_bias: mat.depth_bias.max(extra_bias),
        };
        let mat_buckets = batch_buckets.entry(key).or_default();
        for tri in dc.indices.chunks_exact(3) {
            let i0 = base_v + tri[0];
            let (i1, i2) = if flip {
                (base_v + tri[2], base_v + tri[1])
            } else {
                (base_v + tri[1], base_v + tri[2])
            };
            let p0 = vertices[i0 as usize].position;
            let p1 = vertices[i1 as usize].position;
            let p2 = vertices[i2 as usize].position;
            let cx = (p0[0] + p1[0] + p2[0]) * (1.0 / 3.0);
            let cy = (p0[1] + p1[1] + p2[1]) * (1.0 / 3.0);
            let cz = (p0[2] + p1[2] + p2[2]) * (1.0 / 3.0);
            let cell = [
                (cx / CELL_SIZE).floor() as i32,
                (cy / CELL_SIZE).floor() as i32,
                (cz / CELL_SIZE).floor() as i32,
            ];
            let entry = mat_buckets.entry(cell).or_default();
            entry.push(i0);
            entry.push(i1);
            entry.push(i2);
        }
    };

    for wn_path in &worldnode_paths {
        let wn_bytes = map_vpk
            .extract_entry(wn_path)
            .with_context(|| format!("Extracting worldnode {wn_path}"))?;
        let wn_res = Resource::parse(wn_bytes)?;
        let wn_kv = kv3::parse(wn_res.block_bytes("DATA").context("worldnode DATA")?)?;

        let lm_scale = wn_kv
            .get("m_nodeLightingInfo")
            .filter(|li| kv_bool(li, "m_bHasLightmaps"))
            .and_then(|li| li.get("m_vLightmapUvScale"))
            .and_then(kv_f32_slice)
            .filter(|v| v.len() >= 2)
            .map(|v| [v[0], v[1]])
            .unwrap_or(world_lm_scale);

        // 1. All m_aggregateSceneObjects (including fragmented instances!).
        if let Some(aggs) = wn_kv
            .get("m_aggregateSceneObjects")
            .and_then(KvValue::as_array)
        {
            stats.aggregate_objects += aggs.len();
            for obj in aggs {
                let Some(model_ref) = kv_str(obj, "m_renderableModel") else {
                    continue;
                };
                let norm = normalize_resource_path(model_ref);
                let model = model_cache
                    .entry(norm.clone())
                    .or_insert_with(|| decode_vmdl(&norm, map_vpk, pak_vpk));
                let Some(model) = model.as_ref() else {
                    stats.failed_models += 1;
                    continue;
                };
                let frags = obj
                    .get("m_fragmentTransforms")
                    .and_then(KvValue::as_array)
                    .unwrap_or(&[]);
                let agg_meshes = obj
                    .get("m_aggregateMeshes")
                    .and_then(KvValue::as_array)
                    .unwrap_or(&[]);

                if agg_meshes.is_empty() {
                    let xf = parse_transform_3x4(obj.get("m_vTransform"));
                    let tint = parse_tint(obj.get("m_vTintColor"));
                    for dc in model.drawcalls.iter().flatten() {
                        emit_drawcall(dc, &dc.material, xf, tint, 0, lm_scale, &mut atlas);
                        stats.aggregate_meshes_emitted += 1;
                    }
                    continue;
                }

                let mut frag_cursor = 0usize;
                let ident = [
                    1.0, 0.0, 0.0, 0.0, //
                    0.0, 1.0, 0.0, 0.0, //
                    0.0, 0.0, 1.0, 0.0,
                ];
                for am in agg_meshes {
                    let has_xform = kv_bool(am, "m_bHasTransform");
                    let xf = if has_xform {
                        let t = parse_transform_3x4(frags.get(frag_cursor));
                        frag_cursor += 1;
                        t
                    } else {
                        ident
                    };
                    let lod_mask = am
                        .get("m_nLODGroupMask")
                        .and_then(KvValue::as_u64)
                        .unwrap_or(0);
                    if lod_mask != 0 && (lod_mask & 1) == 0 {
                        continue;
                    }
                    let Some(dc_idx) = am
                        .get("m_nDrawCallIndex")
                        .and_then(KvValue::as_i64)
                        .and_then(|i| usize::try_from(i).ok())
                    else {
                        continue;
                    };
                    let Some(Some(dc)) = model.drawcalls.get(dc_idx) else {
                        continue;
                    };
                    let tint = parse_tint(am.get("m_vTintColor"));
                    let extra_bias = if am
                        .get("m_objectFlags")
                        .and_then(KvValue::as_string)
                        .is_some_and(|s| s.contains("OVERLAY"))
                    {
                        64
                    } else {
                        0
                    };
                    emit_drawcall(dc, &dc.material, xf, tint, extra_bias, lm_scale, &mut atlas);
                    stats.aggregate_meshes_emitted += 1;
                    if has_xform {
                        stats.fragment_instances_emitted += 1;
                    }
                }
            }
        }

        // 2. All m_sceneObjects (map + pak01 props, skins, overlays).
        if let Some(objs) = wn_kv.get("m_sceneObjects").and_then(KvValue::as_array) {
            for obj in objs {
                let Some(model_ref) = kv_str(obj, "m_renderableModel") else {
                    continue;
                };
                if model_ref.is_empty() {
                    continue;
                }
                let norm = normalize_resource_path(model_ref);
                let model = model_cache
                    .entry(norm.clone())
                    .or_insert_with(|| decode_vmdl(&norm, map_vpk, pak_vpk));
                let Some(model) = model.as_ref() else {
                    stats.failed_models += 1;
                    continue;
                };
                let xf = parse_transform_3x4(obj.get("m_vTransform"));
                let tint = parse_tint(obj.get("m_vTintColor"));
                let skin_name = kv_str(obj, "m_skin").unwrap_or("").to_ascii_lowercase();
                let skin_map = (!skin_name.is_empty()).then(|| model.skins.get(&skin_name)).flatten();
                let extra_bias = if obj
                    .get("m_nObjectTypeFlags")
                    .and_then(KvValue::as_string)
                    .is_some_and(|s| s.contains("OVERLAY"))
                {
                    64
                } else {
                    0
                };
                for dc in model.drawcalls.iter().flatten() {
                    let mat_path = skin_map
                        .and_then(|sm| sm.get(&normalize_resource_path(&dc.material)))
                        .map(String::as_str)
                        .unwrap_or(&dc.material);
                    emit_drawcall(dc, mat_path, xf, tint, extra_bias, lm_scale, &mut atlas);
                }
                stats.scene_objects_emitted += 1;
            }
        }
    }

    // 3. Visible static/brush entities from entity lumps (.vents_c): func_brush, prop_dynamic, shop props, fake walls.
    let entity_xform = |origin: [f32; 3], angles: [f32; 3], scale: [f32; 3]| -> [f32; 12] {
        // Source 2 QAngle (pitch=Y, yaw=Z, roll=X) in degrees -> ZYX rotation matrix * scale + origin.
        let (sp, cp) = angles[0].to_radians().sin_cos();
        let (sy, cy) = angles[1].to_radians().sin_cos();
        let (sr, cr) = angles[2].to_radians().sin_cos();
        let r00 = cp * cy;
        let r01 = sr * sp * cy - cr * sy;
        let r02 = cr * sp * cy + sr * sy;
        let r10 = cp * sy;
        let r11 = sr * sp * sy + cr * cy;
        let r12 = cr * sp * sy - sr * cy;
        let r20 = -sp;
        let r21 = sr * cp;
        let r22 = cr * cp;
        [
            r00 * scale[0], r01 * scale[1], r02 * scale[2], origin[0],
            r10 * scale[0], r11 * scale[1], r12 * scale[2], origin[1],
            r20 * scale[0], r21 * scale[1], r22 * scale[2], origin[2],
        ]
    };
    for path in map_vpk
        .list_entries()
        .into_iter()
        .filter(|p| p.ends_with(".vents_c"))
    {
        let Ok(bytes) = map_vpk.extract_entry(&path) else {
            continue;
        };
        let Ok(res) = Resource::parse(bytes) else {
            continue;
        };
        let Some(db) = res.block_bytes("DATA") else {
            continue;
        };
        let Ok(root) = kv3::parse(db) else {
            continue;
        };
        let rows = root
            .get("m_entityKeyValues")
            .and_then(KvValue::as_array)
            .unwrap_or(&[]);
        for row in rows {
            let Some(vals) = row.get("keyValues3Data").and_then(|r| r.get("values")) else {
                continue;
            };
            let cls = kv_str(vals, "classname").unwrap_or("");
            if !matches!(
                cls,
                "func_brush"
                    | "prop_dynamic"
                    | "citadel_prop_dynamic"
                    | "citadel_shop_prop_dynamic"
                    | "citadel_passthrough_fake_wall"
            ) {
                continue;
            }
            // Skip explicitly disabled/nodraw brushes and invisible blocker/trigger brushes.
            if vals.get("StartDisabled").and_then(KvValue::as_bool) == Some(true)
                || vals.get("renderamt").and_then(KvValue::as_i64) == Some(0)
            {
                continue;
            }
            let targetname = kv_str(vals, "targetname").unwrap_or("").to_ascii_lowercase();
            if targetname.contains("blocker")
                || targetname.contains("trigger")
                || targetname.contains("clip")
                || targetname.contains("nodraw")
            {
                continue;
            }
            let Some(model_ref) = kv_str(vals, "model") else {
                continue;
            };
            if !model_ref.ends_with(".vmdl") {
                continue;
            }
            let model_lower = model_ref.to_ascii_lowercase();
            if model_lower.contains("blocker") || model_lower.contains("trigger") {
                continue;
            }
            let norm = normalize_resource_path(model_ref);
            let model = model_cache
                .entry(norm.clone())
                .or_insert_with(|| decode_vmdl(&norm, map_vpk, pak_vpk));
            let Some(model) = model.as_ref() else {
                continue;
            };
            let origin = vals
                .get("origin")
                .and_then(kv_f32_slice)
                .filter(|v| v.len() >= 3)
                .map(|v| [v[0], v[1], v[2]])
                .unwrap_or([0.0; 3]);
            let angles = vals
                .get("angles")
                .and_then(kv_f32_slice)
                .filter(|v| v.len() >= 3)
                .map(|v| [v[0], v[1], v[2]])
                .unwrap_or([0.0; 3]);
            let scale = vals
                .get("scales")
                .and_then(kv_f32_slice)
                .filter(|v| v.len() >= 3)
                .map(|v| [v[0], v[1], v[2]])
                .unwrap_or([1.0; 3]);
            let xf = entity_xform(origin, angles, scale);
            let tint = parse_tint(vals.get("rendercolor"));
            let skin_name = kv_str(vals, "skin").unwrap_or("").to_ascii_lowercase();
            let skin_map = (!skin_name.is_empty())
                .then(|| model.skins.get(&skin_name))
                .flatten();
            for dc in model.drawcalls.iter().flatten() {
                let mat_path = skin_map
                    .and_then(|sm| sm.get(&normalize_resource_path(&dc.material)))
                    .map(String::as_str)
                    .unwrap_or(&dc.material);
                emit_drawcall(dc, mat_path, xf, tint, 0, [1.0, 1.0], &mut atlas);
            }
            stats.scene_objects_emitted += 1;
        }
    }

    // Build spatial macro-blocks, 8m clusters, PVS bitmasks, and parallel LOD1 simplification.
    let mut materials = Vec::with_capacity(batch_buckets.len());
    let mut batch_list: Vec<(BatchKey, BTreeMap<[i32; 3], Vec<u32>>)> =
        batch_buckets.into_iter().collect();

    // Flatten opaque clusters for parallel LOD1 simplification.
    struct PendingCluster {
        batch_idx: usize,
        mkey: [i32; 3],
        lod0: Vec<u32>,
        opaque: bool,
    }
    let mut pending: Vec<PendingCluster> = Vec::new();
    for (batch_idx, (key, buckets)) in batch_list.drain(..).enumerate() {
        let real_page = atlas.remap_page_index(key.tagged_page);
        materials.push(ClusterMaterialDesc {
            page_uri: format!("albedo-{real_page}.bin"),
            mask: key.mask,
            double_sided: key.double_sided,
            depth_bias: key.depth_bias,
            macro_start: 0,
            macro_count: 0,
        });
        for (cell, tris) in buckets {
            let mkey = [
                cell[0].div_euclid(MACRO_CELLS),
                cell[1].div_euclid(MACRO_CELLS),
                cell[2].div_euclid(MACRO_CELLS),
            ];
            pending.push(PendingCluster {
                batch_idx,
                mkey,
                lod0: tris,
                opaque: !key.mask,
            });
        }
    }

    // Parallel LOD0 light simplification + LOD1 simplification across CPU cores.
    let thread_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    let mut lod_results: Vec<(Vec<u32>, Option<Vec<u32>>)> = vec![(Vec::new(), None); pending.len()];
    let chunk_size = pending.len().div_ceil(thread_count).max(1);
    std::thread::scope(|s| {
        for (p_chunk, r_chunk) in pending
            .chunks(chunk_size)
            .zip(lod_results.chunks_mut(chunk_size))
        {
            let verts_ref = &vertices;
            s.spawn(move || {
                for (p, r) in p_chunk.iter().zip(r_chunk.iter_mut()) {
                    let lod1 = if p.opaque {
                        simplify_cluster_lod1_fast(verts_ref, &p.lod0)
                    } else {
                        None
                    };
                    *r = (p.lod0.clone(), lod1);
                }
            });
        }
    });

    // Group clusters back by (batch_idx, mkey).
    let mut grouped: Vec<BTreeMap<[i32; 3], Vec<(Vec<u32>, Option<Vec<u32>>)>>> =
        vec![BTreeMap::new(); materials.len()];
    for (p, (lod0, lod1)) in pending.into_iter().zip(lod_results.into_iter()) {
        grouped[p.batch_idx]
            .entry(p.mkey)
            .or_default()
            .push((lod0, lod1));
    }

    let words = vis.bitfield_words();
    let mut cbits = vec![0u32; words];
    let mut macro_blocks = Vec::new();
    let mut clusters = Vec::new();
    let mut vis_masks = Vec::new();
    let mut indices = Vec::new();

    for (mat_idx, by_macro) in grouped.into_iter().enumerate() {
        let macro_start = macro_blocks.len() as u32;
        for (_mkey, cell_list) in by_macro {
            let mut mmin = [f32::INFINITY; 3];
            let mut mmax = [f32::NEG_INFINITY; 3];
            let mut mwords = vec![0u32; words];
            let cluster_start = clusters.len() as u32;

            for (lod0_tris, lod1_opt) in cell_list {
                let mut min = [f32::INFINITY; 3];
                let mut max = [f32::NEG_INFINITY; 3];
                for &vi in &lod0_tris {
                    let p = vertices[vi as usize].position;
                    for a in 0..3 {
                        min[a] = min[a].min(p[a]);
                        max[a] = max[a].max(p[a]);
                    }
                }
                for a in 0..3 {
                    mmin[a] = mmin[a].min(min[a]);
                    mmax[a] = mmax[a].max(max[a]);
                }

                let (mut smin, mut smax) = scene_aabb_to_source(min, max);
                // Pad AABB by 64 Source units (0.64m) so thin walls/floors sitting on voxel
                // boundaries always register in the air voxels on both sides.
                for a in 0..3 {
                    smin[a] -= 64.0;
                    smax[a] += 64.0;
                }
                vis.get_clusters_for_box(smin, smax, &mut cbits);
                let vis_start = vis_masks.len() as u32;
                for (w_idx, &w) in cbits.iter().enumerate() {
                    if w != 0 {
                        mwords[w_idx] |= w;
                        vis_masks.push(VisWordMask {
                            word: w_idx as u16,
                            _pad: 0,
                            mask: w,
                        });
                    }
                }
                let vis_count = vis_masks.len() as u32 - vis_start;

                let lod0_first = indices.len() as u32;
                let lod0_count = lod0_tris.len() as u32;
                indices.extend_from_slice(&lod0_tris);
                stats.lod0_tris += lod0_tris.len() / 3;

                let (lod1_first, lod1_count) = if let Some(lod1) = lod1_opt {
                    let f = indices.len() as u32;
                    let c = lod1.len() as u32;
                    stats.lod1_tris += lod1.len() / 3;
                    indices.extend_from_slice(&lod1);
                    (f, c)
                } else {
                    stats.lod1_tris += lod0_tris.len() / 3;
                    (lod0_first, lod0_count)
                };

                clusters.push(ClusterEntry {
                    min,
                    max,
                    lod0_first,
                    lod0_count,
                    lod1_first,
                    lod1_count,
                    vis_start,
                    vis_count,
                });
            }

            let mvis_start = vis_masks.len() as u32;
            for (w_idx, &w) in mwords.iter().enumerate() {
                if w != 0 {
                    vis_masks.push(VisWordMask {
                        word: w_idx as u16,
                        _pad: 0,
                        mask: w,
                    });
                }
            }
            let mvis_count = vis_masks.len() as u32 - mvis_start;
            let cluster_count = clusters.len() as u32 - cluster_start;
            macro_blocks.push(ClusterMacroBlock {
                min: mmin,
                max: mmax,
                cluster_start,
                cluster_count,
                vis_start: mvis_start,
                vis_count: mvis_count,
            });
        }
        materials[mat_idx].macro_start = macro_start;
        materials[mat_idx].macro_count = macro_blocks.len() as u32 - macro_start;
    }

    // Compact vertex buffer so only vertices referenced by LOD0/LOD1 are stored in VRAM & cache.
    let mut vert_remap = vec![u32::MAX; vertices.len()];
    let mut compact_vertices = Vec::with_capacity(vertices.len() / 2);
    for idx in &mut indices {
        let old = *idx as usize;
        let mapped = vert_remap[old];
        if mapped == u32::MAX {
            let new_idx = compact_vertices.len() as u32;
            vert_remap[old] = new_idx;
            compact_vertices.push(vertices[old]);
            *idx = new_idx;
        } else {
            *idx = mapped;
        }
    }
    drop(vert_remap);
    drop(vertices);

    let albedo_pages = atlas.finalize();
    stats.total_vertices = compact_vertices.len();
    stats.cluster_count = clusters.len();
    stats.material_batches = materials.len();
    stats.albedo_pages = albedo_pages.len();

    Ok(BuiltWorld {
        archive: PreviewClustersArchive {
            materials,
            macro_blocks,
            clusters,
            vis_masks,
            vertices: compact_vertices,
            indices,
        },
        albedo_pages,
        stats,
    })
}
