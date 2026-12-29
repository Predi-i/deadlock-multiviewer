use super::materials::{MaterialAtlasBuilder, TextureArrayData};
use crate::{
    preview_clusters_format::{
        CLUSTER_VERTEX_BYTES, ClusterEntry, ClusterMacroBlock, ClusterMaterialDesc, ClusterVertex,
        ClusterOverlayDesc, PreviewClustersArchive, VisWordMask, encode_pos_21, encode_uv0_snorm16,
        encode_uv1_unorm16, pack_norm_surf,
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

const CELL_SIZE: f32 = 5.0;
const MACRO_CELLS: i32 = 5; // 5 * 5m = 25m macro blocks
const MIN_LOD0_EXTENT_IN: f32 = 22.0; // Strip < 55 cm micro-clutter (bolts, candles, debris)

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
    // INSG VertexPaintBlendParams lives on the draw-bound TEXCOORD4, not COLOR0.
    constant_paint: Option<[u8; 2]>,
    indices_lod0: Vec<u32>,
    indices_lod1: Vec<u32>,
    extent_in: f32,
}

struct DecodedModel {
    /// All drawcalls in raw model order (required by `m_aggregateMeshes.m_nDrawCallIndex`).
    drawcalls: Vec<Option<DecodedDrawCall>>,
    /// Subset of drawcall indices to emit for standalone props (`m_sceneObjects` / `.vents_c`),
    /// selecting a single clean LOD (preferring LOD1 when authored, else LOD0) and default mesh group.
    prop_drawcall_indices: Vec<usize>,
    /// Approximate bounding-box max extent in Source inches across prop drawcalls.
    prop_extent_in: f32,
    skins: HashMap<String, HashMap<String, String>>,
}

pub(crate) struct BuiltWorld {
    pub(crate) archive: PreviewClustersArchive,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) stats: WorldBuildStats,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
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

// VertexPaintBlendParams is a separate stream. A different VB with a matching
// vertex count is not evidence that it is bound to this draw.
fn uniform_draw_paint(
    bound: &[&RawBuffer],
    vcount: usize,
    ids: &[u32],
) -> Option<[u8; 2]> {
    let mut bindings = bound.iter().flat_map(|b| {
        b.fields.iter().filter_map(move |f| {
            (f.semantic_name == "TEXCOORD" && f.semantic_index == 4).then_some((*b, f))
        })
    });
    let (b, f) = bindings.next()?;
    if bindings.next().is_some()
        || b.element_count != vcount
        || f.format != FMT_R8G8B8A8_UNORM
        || f.offset.checked_add(4)? > b.element_size
    {
        return None;
    }
    let paint = |i: u32| {
        let ix = i as usize;
        if ix >= vcount {
            return None;
        }
        let start = ix.checked_mul(b.element_size)?.checked_add(f.offset)?;
        let raw = b.data.get(start..start.checked_add(4)?)?;
        Some([raw[0], raw[1]])
    };
    let (&first, rest) = ids.split_first()?;
    let value = paint(first)?;
    rest.iter().all(|&id| paint(id) == Some(value)).then_some(value)
}

struct DisjointSet(Vec<u32>);

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self((0..n as u32).collect())
    }
    fn find(&mut self, mut x: u32) -> u32 {
        while self.0[x as usize] != x {
            let p = self.0[x as usize];
            self.0[x as usize] = self.0[p as usize];
            x = p;
        }
        x
    }
    fn union(&mut self, a: u32, b: u32) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.0[ra as usize] = rb;
        }
    }
}

/// Computes each triangle's 3D position-connected component extent (in Source inches) inside a
/// potentially pre-merged `agg_merge` drawcall, and returns `(lod0_src, lod1_src)` where:
/// - `lod0_src` omits only sub-25cm (`< 10 in`) micro-clutter (bolts/rivets/debris).
/// - `lod1_src` omits `< 40 in` (`< 1.0 m`) decorative props past 24m (sub-9px on 640x400 tiles),
///   while preserving 100% of structural architecture (walls, roofs, floors, arches, cornices >= 1m).
fn filter_components_by_extent(
    positions: &[[f32; 3]],
    indices: &[u32],
    min_lod0_in: f32,
    min_lod1_in: f32,
) -> (Vec<u32>, Vec<u32>) {
    let n = positions.len();
    let mut dsu = DisjointSet::new(n);
    for tri in indices.chunks_exact(3) {
        dsu.union(tri[0], tri[1]);
        dsu.union(tri[1], tri[2]);
    }
    // Stitch coincident positions (0.25 in grid) across UV/normal seams so a multi-material-seam
    // wall or cornice stays one unified 3D component with its true full physical extent.
    let mut pbuckets: HashMap<(i32, i32, i32), u32> = HashMap::with_capacity(n);
    for (vi, &p) in positions.iter().enumerate() {
        let key = (
            (p[0] * 4.0).round() as i32,
            (p[1] * 4.0).round() as i32,
            (p[2] * 4.0).round() as i32,
        );
        if let Some(&prev) = pbuckets.get(&key) {
            dsu.union(vi as u32, prev);
        } else {
            pbuckets.insert(key, vi as u32);
        }
    }
    let mut bounds: HashMap<u32, ([f32; 3], [f32; 3])> = HashMap::new();
    for (vi, &p) in positions.iter().enumerate() {
        let r = dsu.find(vi as u32);
        let e = bounds
            .entry(r)
            .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
        for k in 0..3 {
            e.0[k] = e.0[k].min(p[k]);
            e.1[k] = e.1[k].max(p[k]);
        }
    }
    let mut lod0_src = Vec::with_capacity(indices.len());
    let mut lod1_src = Vec::with_capacity(indices.len());
    for tri in indices.chunks_exact(3) {
        let r = dsu.find(tri[0]);
        let (mn, mx) = bounds[&r];
        let ext = (mx[0] - mn[0]).max(mx[1] - mn[1]).max(mx[2] - mn[2]);
        if ext >= min_lod0_in {
            lod0_src.extend_from_slice(tri);
            if ext >= min_lod1_in {
                lod1_src.extend_from_slice(tri);
            }
        }
    }
    (lod0_src, lod1_src)
}

// Keep the old exact integer shift when it fits. If the island midpoint
// is fractional and the positive edge would clamp, its next integer may
// fit. This does not claim that islands wider than the cache's UV range
// can be represented: they still need a separate wide-island policy.
fn uv0_rebase_axis(min: f32, max: f32) -> f32 {
    let center = f64::from(min).midpoint(f64::from(max));
    let floor = center.floor() as f32;
    let ceil = center.ceil() as f32;
    let range = crate::preview_clusters_format::UV0_RANGE;
    if max - floor > range && min - ceil >= -range && max - ceil <= range {
        ceil
    } else {
        floor
    }
}

fn rebase_uv0_islands(uvs: &mut [[f32; 2]], lods: [&[u32]; 2]) {
    let mut uv_dsu = DisjointSet::new(uvs.len());
    for indices in lods {
        for tri in indices.chunks_exact(3) {
            uv_dsu.union(tri[0], tri[1]);
            uv_dsu.union(tri[1], tri[2]);
        }
    }
    let mut ranges: HashMap<u32, ([f32; 2], [f32; 2])> = HashMap::new();
    for (vi, &uv) in uvs.iter().enumerate() {
        let bounds = ranges
            .entry(uv_dsu.find(vi as u32))
            .or_insert(([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]));
        for (axis, k) in uv.into_iter().enumerate() {
            bounds.0[axis] = bounds.0[axis].min(k);
            bounds.1[axis] = bounds.1[axis].max(k);
        }
    }
    // Compute the exact integer offset once per component.
    for (min, max) in ranges.values_mut() {
        *min = std::array::from_fn(|axis| uv0_rebase_axis(min[axis], max[axis]));
    }
    for (vi, uv) in uvs.iter_mut().enumerate() {
        let (shift, _) = ranges[&uv_dsu.find(vi as u32)];
        uv[0] -= shift[0];
        uv[1] -= shift[1];
    }
}

fn tri_mesh_area(positions: &[[f32; 3]], indices: &[u32]) -> f32 {
    let mut area = 0.0f64;
    for tri in indices.chunks_exact(3) {
        let a = positions[tri[0] as usize];
        let b = positions[tri[1] as usize];
        let c = positions[tri[2] as usize];
        let ab = [
            f64::from(b[0] - a[0]),
            f64::from(b[1] - a[1]),
            f64::from(b[2] - a[2]),
        ];
        let ac = [
            f64::from(c[0] - a[0]),
            f64::from(c[1] - a[1]),
            f64::from(c[2] - a[2]),
        ];
        let cx = ab[1] * ac[2] - ab[2] * ac[1];
        let cy = ab[2] * ac[0] - ab[0] * ac[2];
        let cz = ab[0] * ac[1] - ab[1] * ac[0];
        area += 0.5 * (cx * cx + cy * cy + cz * cz).sqrt();
    }
    area as f32
}

fn tri_mesh_bounds(positions: &[[f32; 3]], indices: &[u32]) -> ([f32; 3], [f32; 3]) {
    let mut mn = [f32::INFINITY; 3];
    let mut mx = [f32::NEG_INFINITY; 3];
    for &i in indices {
        let p = positions[i as usize];
        for k in 0..3 {
            mn[k] = mn[k].min(p[k]);
            mx[k] = mx[k].max(p[k]);
        }
    }
    (mn, mx)
}

fn tri_max_uv_density(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
    min_edge_in: f32,
) -> f32 {
    let mut worst = 0.0f32;
    for tri in indices.chunks_exact(3) {
        for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            let pa = positions[a as usize];
            let pb = positions[b as usize];
            let dx = pa[0] - pb[0];
            let dy = pa[1] - pb[1];
            let dz = pa[2] - pb[2];
            let world_len = (dx * dx + dy * dy + dz * dz).sqrt();
            if world_len < min_edge_in {
                continue;
            }
            let ua = uvs[a as usize];
            let ub = uvs[b as usize];
            let du = ua[0] - ub[0];
            let dv = ua[1] - ub[1];
            let uv_len = (du * du + dv * dv).sqrt();
            worst = worst.max(uv_len / world_len);
        }
    }
    worst
}

/// Simplifies a drawcall into `(indices_lod0, Vec::new())` using attribute-aware quadrics
/// (`meshopt_simplifyWithAttributes`) with smooth-bevel pre-welding and built-in mathematical
/// verification (area preservation, AABB drift, UV0/lightmap density, and UV-island isolation).
fn simplify_drawcall_lods(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    uv0: Option<&[[f32; 2]]>,
    uv_lm: Option<&[[f32; 2]]>,
    filtered_idx: &[u32],
    extent: f32,
) -> (Vec<u32>, Vec<u32>) {
    let (lod0_src, _) =
        filter_components_by_extent(positions, filtered_idx, MIN_LOD0_EXTENT_IN, 40.0);
    if lod0_src.len() < 3 {
        return (Vec::new(), Vec::new());
    }
    let tri_count0 = lod0_src.len() / 3;
    if tri_count0 <= 12 {
        return (lod0_src, Vec::new());
    }

    // Build UV/topology island DSU + smooth-bevel pre-weld map (never crosses UV seams or >=60 deg creases).
    let mut island_uf = DisjointSet::new(positions.len());
    for tri in lod0_src.chunks_exact(3) {
        island_uf.union(tri[0], tri[1]);
        island_uf.union(tri[1], tri[2]);
    }
    let mut weld_remap: Vec<u32> = (0..positions.len() as u32).collect();
    {
        let mut pos_buckets: HashMap<(i32, i32, i32), Vec<u32>> =
            HashMap::with_capacity(positions.len());
        for (vi, &p) in positions.iter().enumerate() {
            let key = (
                (p[0] * 100.0).round() as i32,
                (p[1] * 100.0).round() as i32,
                (p[2] * 100.0).round() as i32,
            );
            let bucket = pos_buckets.entry(key).or_default();
            let mut welded_to = None;
            for &oi in bucket.iter() {
                let o = oi as usize;
                let uv_ok = uv0.is_none_or(|u| {
                    (u[vi][0] - u[o][0])
                        .abs()
                        .max((u[vi][1] - u[o][1]).abs())
                        <= 0.002
                });
                let lm_ok = uv_lm.is_none_or(|lm| {
                    (lm[vi][0] - lm[o][0])
                        .abs()
                        .max((lm[vi][1] - lm[o][1]).abs())
                        <= 0.002
                });
                if uv_ok && lm_ok {
                    island_uf.union(vi as u32, oi);
                    if welded_to.is_none() {
                        let norm_ok = normals.is_none_or(|n| {
                            let dot = n[vi][0] * n[o][0] + n[vi][1] * n[o][1] + n[vi][2] * n[o][2];
                            dot >= 0.45
                        });
                        if norm_ok {
                            welded_to = Some(weld_remap[o]);
                        }
                    }
                }
            }
            if let Some(target) = welded_to {
                weld_remap[vi] = target;
            }
            bucket.push(vi as u32);
        }
    }

    let mut welded_src = Vec::with_capacity(lod0_src.len());
    for tri in lod0_src.chunks_exact(3) {
        let a = weld_remap[tri[0] as usize];
        let b = weld_remap[tri[1] as usize];
        let c = weld_remap[tri[2] as usize];
        if a != b && b != c && a != c {
            welded_src.push(a);
            welded_src.push(b);
            welded_src.push(c);
        }
    }
    if welded_src.len() < 3 {
        return (lod0_src, Vec::new());
    }

    let mut pos_bytes = Vec::with_capacity(positions.len() * 12);
    for p in positions {
        for f in p {
            pos_bytes.extend_from_slice(&f.to_le_bytes());
        }
    }
    let Ok(adapter) = meshopt::VertexDataAdapter::new(&pos_bytes, 12, 0) else {
        return (welded_src, Vec::new());
    };

    // Pack 7 f32 attributes per vertex: [uv0.x, uv0.y, lm.x, lm.y, nx, ny, nz].
    // Zero weights disable absent channels cleanly inside meshopt.
    let mut attrs = Vec::with_capacity(positions.len() * 7);
    for i in 0..positions.len() {
        let u0 = uv0.map_or([0.0, 0.0], |v| v[i]);
        let lm = uv_lm.map_or([0.0, 0.0], |v| v[i]);
        let n = normals.map_or([0.0, 0.0, 0.0], |v| v[i]);
        attrs.extend_from_slice(&[u0[0], u0[1], lm[0], lm[1], n[0], n[1], n[2]]);
    }
    let attr_stride = 7 * std::mem::size_of::<f32>();

    // Build smart topological boundary corner locks:
    // - Lock open-border corners (> 14 deg bend) and T-junctions so silhouettes/cornices never develop holes.
    // - Leave straight/collinear boundary & UV-seam vertices UNLOCKED so meshopt collapses subdivided walls!
    let mut corner_locks = vec![false; positions.len()];
    {
        let mut dir_edges: std::collections::HashSet<(u32, u32)> =
            std::collections::HashSet::with_capacity(welded_src.len());
        for tri in welded_src.chunks_exact(3) {
            dir_edges.insert((tri[0], tri[1]));
            dir_edges.insert((tri[1], tri[2]));
            dir_edges.insert((tri[2], tri[0]));
        }
        let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
        for &(a, b) in &dir_edges {
            if !dir_edges.contains(&(b, a)) {
                adj.entry(a).or_default().push(b);
                adj.entry(b).or_default().push(a);
            }
        }
        for (v, nbrs) in adj {
            if nbrs.len() != 2 {
                corner_locks[v as usize] = true;
            } else {
                let p = positions[v as usize];
                let p0 = positions[nbrs[0] as usize];
                let p1 = positions[nbrs[1] as usize];
                let e0 = [p0[0] - p[0], p0[1] - p[1], p0[2] - p[2]];
                let e1 = [p1[0] - p[0], p1[1] - p[1], p1[2] - p[2]];
                let l0 = (e0[0] * e0[0] + e0[1] * e0[1] + e0[2] * e0[2]).sqrt();
                let l1 = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
                if l0 < 1e-4 || l1 < 1e-4 {
                    corner_locks[v as usize] = true;
                } else {
                    let dot = (e0[0] * e1[0] + e0[1] * e1[1] + e0[2] * e1[2]) / (l0 * l1);
                    // Collinear edges have dot == -1.0; lock any corner bending > ~14 deg.
                    if dot > -0.97 {
                        corner_locks[v as usize] = true;
                    }
                }
            }
        }
    }
    let no_locks = vec![false; positions.len()];

    // meshopt normalizes positions by `1 / extent` before adding `(w * attr)^2`, while
    // `ErrorAbsolute` divides `err_in` by `extent`. Dividing attribute weights by `extent`
    // keeps UV0, lightmap, and normal tolerances invariant across 40 in props and 5000 in blocks.
    let inv_ext = 1.0 / extent.max(12.0);
    let run_pass = |src_idx: &[u32],
                    target_pct: usize,
                    min_tris: usize,
                    err_in: f32,
                    c_uv0_in: f32,
                    c_lm_in: f32,
                    c_n_in: f32,
                    locks: &[bool],
                    opts: meshopt::SimplifyOptions|
     -> Vec<u32> {
        let tris = src_idx.len() / 3;
        if tris <= min_tris {
            return src_idx.to_vec();
        }
        let target_idx = (tris * target_pct / 100).max(min_tris).min(tris) * 3;
        let w_uv0 = if uv0.is_some() { c_uv0_in * inv_ext } else { 0.0 };
        let w_lm = if uv_lm.is_some() { c_lm_in * inv_ext } else { 0.0 };
        let w_n = if normals.is_some() { c_n_in * inv_ext } else { 0.0 };
        let weights = [w_uv0, w_uv0, w_lm, w_lm, w_n, w_n, w_n];
        meshopt::simplify_with_attributes_and_locks(
            src_idx,
            &adapter,
            &attrs,
            &weights,
            attr_stride,
            locks,
            target_idx,
            err_in,
            opts,
            None,
        )
    };

    let src_area = tri_mesh_area(positions, &lod0_src);
    let (src_min, src_max) = tri_mesh_bounds(positions, &lod0_src);
    let orig_uv0_dens = uv0.map_or(0.0, |u| tri_max_uv_density(positions, u, &lod0_src, 1.0));
    let orig_lm_dens = uv_lm.map_or(0.0, |u| tri_max_uv_density(positions, u, &lod0_src, 1.0));

    let island_root: Vec<u32> = (0..positions.len() as u32)
        .map(|i| island_uf.find(i))
        .collect();

    let is_safe = |cand: &[u32], check_islands: bool| -> bool {
        if cand.len() < 3 {
            return false;
        }
        if src_area > 500.0 {
            let ratio = tri_mesh_area(positions, cand) / src_area;
            if !(0.925..=1.045).contains(&ratio) {
                return false;
            }
        }
        let (bmin, bmax) = tri_mesh_bounds(positions, cand);
        for k in 0..3 {
            if (bmin[k] - src_min[k]).abs() > 3.5 || (bmax[k] - src_max[k]).abs() > 3.5 {
                return false;
            }
        }
        if check_islands {
            for tri in cand.chunks_exact(3) {
                let ra = island_root[tri[0] as usize];
                let rb = island_root[tri[1] as usize];
                let rc = island_root[tri[2] as usize];
                if ra != rb || rb != rc {
                    return false;
                }
            }
        }
        if let Some(u) = uv0 {
            if tri_max_uv_density(positions, u, cand, 6.0) > orig_uv0_dens * 1.5 + 0.015 {
                return false;
            }
        }
        if let Some(lm) = uv_lm {
            if tri_max_uv_density(positions, lm, cand, 6.0) > orig_lm_dens * 1.5 + 0.004 {
                return false;
            }
        }
        true
    };

    // Tier 0: smart corner-locked borders (collapses collinear wall/seam edges while locking corners!),
    // verified against ALL 5 invariants (area, AABB, UV-island isolation, UV0 & LM density).
    let t0_err = if extent < 48.0 { 2.0 } else { 5.0 };
    let t0 = run_pass(
        &welded_src,
        8,
        6,
        t0_err,
        140.0,
        450.0,
        5.0,
        &corner_locks,
        meshopt::SimplifyOptions::ErrorAbsolute,
    );
    if t0.len() < welded_src.len() && is_safe(&t0, true) {
        return (t0, Vec::new());
    }

    // Tier 1: LockBorder aggressive simplification (scale-invariant weights).
    let lock_opts = meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute;
    let agg_err = if extent < 48.0 { 2.0 } else { 5.0 };
    let agg = run_pass(
        &welded_src,
        8,
        6,
        agg_err,
        120.0,
        400.0,
        5.0,
        &no_locks,
        lock_opts,
    );
    if agg.len() < welded_src.len() && is_safe(&agg, true) {
        return (agg, Vec::new());
    }

    // Tier 2: safe fallback for concave moldings / tight trim-sheet UV folds.
    let safe_err = if extent < 48.0 { 1.0 } else { 2.0 };
    let safe = run_pass(
        &welded_src,
        12,
        8,
        safe_err,
        400.0,
        1200.0,
        12.0,
        &no_locks,
        lock_opts,
    );
    let lod0 = if safe.len() >= 3 && safe.len() < welded_src.len() && is_safe(&safe, true) {
        safe
    } else {
        welded_src
    };

    (lod0, Vec::new())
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
                let bound_count = candidates.len();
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

                let constant_paint =
                    uniform_draw_paint(&candidates[..bound_count], vcount, &src_indices);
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

                // Strip sub-centimeter micro-triangles (~< 0.5 sq in) and compute local extent.
                let mut filtered_idx = Vec::with_capacity(c_idx.len());
                let mut bmin = [f32::INFINITY; 3];
                let mut bmax = [f32::NEG_INFINITY; 3];
                for tri in c_idx.chunks_exact(3) {
                    let a = c_pos[tri[0] as usize];
                    let b = c_pos[tri[1] as usize];
                    let c = c_pos[tri[2] as usize];
                    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let cx = ab[1] * ac[2] - ab[2] * ac[1];
                    let cy = ab[2] * ac[0] - ab[0] * ac[2];
                    let cz = ab[0] * ac[1] - ab[1] * ac[0];
                    if cx * cx + cy * cy + cz * cz < 1.0 {
                        continue;
                    }
                    for p in [a, b, c] {
                        for k in 0..3 {
                            bmin[k] = bmin[k].min(p[k]);
                            bmax[k] = bmax[k].max(p[k]);
                        }
                    }
                    filtered_idx.extend_from_slice(tri);
                }
                if filtered_idx.len() < 3 {
                    return None;
                }
                let extent = (bmax[0] - bmin[0])
                    .max(bmax[1] - bmin[1])
                    .max(bmax[2] - bmin[2])
                    .max(1.0);
                let (mut indices_lod0, mut indices_lod1) = simplify_drawcall_lods(
                    &c_pos,
                    c_norm.as_deref(),
                    c_uv0.as_deref(),
                    c_uv_lm.as_deref(),
                    &filtered_idx,
                    extent,
                );
                if indices_lod0.len() < 3 {
                    return None;
                }

                // Compact drawcall vertices to only those referenced by LOD0 or LOD1, and optimize
                // GPU post-transform vertex cache locality.
                let mut vmap = vec![u32::MAX; c_pos.len()];
                let mut f_pos = Vec::new();
                let mut f_norm = c_norm.as_ref().map(|_| Vec::new());
                let mut f_uv0 = c_uv0.as_ref().map(|_| Vec::new());
                let mut f_uv_lm = c_uv_lm.as_ref().map(|_| Vec::new());
                let mut f_col = c_col.as_ref().map(|_| Vec::new());
                for list in [&mut indices_lod0, &mut indices_lod1] {
                    for idx in list.iter_mut() {
                        let old = *idx as usize;
                        let mapped = vmap[old];
                        if mapped == u32::MAX {
                            let new_id = f_pos.len() as u32;
                            vmap[old] = new_id;
                            f_pos.push(c_pos[old]);
                            if let (Some(src), Some(dst)) = (&c_norm, &mut f_norm) {
                                dst.push(src[old]);
                            }
                            if let (Some(src), Some(dst)) = (&c_uv0, &mut f_uv0) {
                                dst.push(src[old]);
                            }
                            if let (Some(src), Some(dst)) = (&c_uv_lm, &mut f_uv_lm) {
                                dst.push(src[old]);
                            }
                            if let (Some(src), Some(dst)) = (&c_col, &mut f_col) {
                                dst.push(src[old]);
                            }
                            *idx = new_id;
                        } else {
                            *idx = mapped;
                        }
                    }
                }
                // Rebase by exact integer repeats before the Snorm16 cache.
                if let Some(uvs) = &mut f_uv0 {
                    rebase_uv0_islands(uvs, [&indices_lod0, &indices_lod1]);
                }

                if indices_lod0.len() >= 3 {
                    meshopt::optimize_vertex_cache_in_place(&mut indices_lod0, f_pos.len());
                }
                if indices_lod1.len() >= 3 {
                    meshopt::optimize_vertex_cache_in_place(&mut indices_lod1, f_pos.len());
                }

                Some(DecodedDrawCall {
                    material,
                    positions: f_pos,
                    normals: f_norm,
                    uv0: f_uv0,
                    uv_lightmap: f_uv_lm,
                    colors: f_col,
                    constant_paint,
                    indices_lod0,
                    indices_lod1,
                    extent_in: extent,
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
    for group in groups.iter().skip(1) {
        let Some(name) = kv_str(group, "m_name") else {
            continue;
        };
        let Some(mats) = group.get("m_materials").and_then(KvValue::as_array) else {
            continue;
        };
        let mut map = HashMap::new();
        // Slots correspond by index. Filtering holes out of just one side
        // shifts every later material (including its alpha/depth settings).
        for (def, alt) in default_mats.iter().zip(mats) {
            if let Some(base) = def.as_string().filter(|s| !s.trim().is_empty())
                && let Some(skin) = alt.as_string().filter(|s| !s.trim().is_empty())
            {
                map.insert(normalize_resource_path(base), skin.to_owned());
            }
        }
        skins.insert(name.to_ascii_lowercase(), map);
    }
    skins
}

fn compute_prop_extent(drawcalls: &[Option<DecodedDrawCall>], indices: &[usize]) -> f32 {
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for &idx in indices {
        let Some(Some(dc)) = drawcalls.get(idx) else {
            continue;
        };
        for &p in &dc.positions {
            any = true;
            for k in 0..3 {
                bmin[k] = bmin[k].min(p[k]);
                bmax[k] = bmax[k].max(p[k]);
            }
        }
    }
    if !any {
        return 0.0;
    }
    (bmax[0] - bmin[0])
        .max(bmax[1] - bmin[1])
        .max(bmax[2] - bmin[2])
}

fn select_prop_mesh_indices(
    mesh_count: usize,
    lod_masks: Option<&[KvValue]>,
    mesh_group_masks: Option<&[KvValue]>,
    default_group_mask: u64,
) -> Vec<usize> {
    let eligible: Vec<(usize, u64)> = (0..mesh_count)
        .filter_map(|idx| {
            if let Some(gmasks) = mesh_group_masks
                && let Some(gm) = gmasks.get(idx).and_then(KvValue::as_u64)
                && gm != 0
                && (gm & default_group_mask) == 0
            {
                return None;
            }
            let lmask = lod_masks
                .and_then(|m| m.get(idx))
                .and_then(KvValue::as_u64)
                .unwrap_or(0);
            Some((idx, lmask))
        })
        .collect();
    // Prefer the existing authored LOD1 selection when it has its own mesh.
    // If neither LOD0 nor LOD1 exists, choose the finest provided LOD rather
    // than stacking the entire list or dropping all encoded LODs beside an
    // unmasked subset.
    let present = eligible.iter().fold(0u64, |set, &(_, mask)| set | mask);
    let has_lod1 = eligible.iter().any(|&(_, m)| (m & 2) != 0 && (m & 1) == 0);
    let target_bit = if has_lod1 {
        2
    } else if present & 1 != 0 || present == 0 {
        1
    } else {
        1u64 << present.trailing_zeros()
    };
    eligible
        .into_iter()
        .filter_map(|(idx, m)| (m == 0 || (m & target_bit) != 0).then_some(idx))
        .collect()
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
    let lod_masks = data_kv
        .as_ref()
        .and_then(|d| d.get("m_refLODGroupMasks"))
        .and_then(KvValue::as_array);
    let default_group_mask = data_kv
        .as_ref()
        .and_then(|d| d.get("m_nDefaultMeshGroupMask"))
        .and_then(KvValue::as_u64)
        .unwrap_or(u64::MAX);
    let mesh_group_masks = data_kv
        .as_ref()
        .and_then(|d| d.get("m_refMeshGroupMasks"))
        .and_then(KvValue::as_array);

    // 1. Check embedded_meshes in CTRL or DATA block.
    for blk_name in ["CTRL", "DATA"] {
        if let Some(blk_bytes) = res.block_bytes(blk_name)
            && let Ok(kv) = kv3::parse(blk_bytes)
            && let Some(embs) = kv.get("embedded_meshes").and_then(KvValue::as_array)
            && !embs.is_empty()
        {
            let selected_meshes = select_prop_mesh_indices(
                embs.len(),
                lod_masks,
                mesh_group_masks,
                default_group_mask,
            );
            let mut drawcalls = Vec::new();
            let mut prop_drawcall_indices = Vec::new();
            for (emb_idx, emb) in embs.iter().enumerate() {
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
                let start_dc = drawcalls.len();
                drawcalls.extend(decode_mesh_drawcalls(&vbib, &mesh_data));
                if selected_meshes.contains(&emb_idx) {
                    prop_drawcall_indices.extend(start_dc..drawcalls.len());
                }
            }
            if !drawcalls.is_empty() {
                let prop_extent_in = compute_prop_extent(&drawcalls, &prop_drawcall_indices);
                return Some(DecodedModel {
                    drawcalls,
                    prop_drawcall_indices,
                    prop_extent_in,
                    skins,
                });
            }
        }
    }

    // 2. Fallback: external m_refMeshes (.vmesh_c), single clean LOD.
    let data_kv = data_kv.as_ref()?;
    let ref_meshes = data_kv.get("m_refMeshes").and_then(KvValue::as_array)?;
    let selected_meshes = select_prop_mesh_indices(
        ref_meshes.len(),
        lod_masks,
        mesh_group_masks,
        default_group_mask,
    );

    let mut drawcalls = Vec::new();
    let mut prop_drawcall_indices = Vec::new();
    for (idx, mval) in ref_meshes.iter().enumerate() {
        if !selected_meshes.contains(&idx) {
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
            let start_dc = drawcalls.len();
            drawcalls.extend(decode_mesh_drawcalls(&vbib, &mdata));
            prop_drawcall_indices.extend(start_dc..drawcalls.len());
        }
    }

    if drawcalls.is_empty() {
        return None;
    }
    let prop_extent_in = compute_prop_extent(&drawcalls, &prop_drawcall_indices);
    Some(DecodedModel {
        drawcalls,
        prop_drawcall_indices,
        prop_extent_in,
        skins,
    })
}

const WORLD_IDENTITY: [f32; 12] = [
    1., 0., 0., 0., //
    0., 1., 0., 0., //
    0., 0., 1., 0.,
];

fn parse_transform_3x4(v: &KvValue) -> Option<[f32; 12]> {
    let matrix = if let Some(rows) = v.as_array()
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
        [
            r0[0], r0[1], r0[2], r0[3], //
            r1[0], r1[1], r1[2], r1[3], //
            r2[0], r2[1], r2[2], r2[3],
        ]
    } else {
        kv_f32_slice(v)?.get(..12)?.try_into().ok()?
    };
    matrix.iter().all(|v| v.is_finite()).then_some(matrix)
}

fn object_transform(val: Option<&KvValue>) -> Option<[f32; 12]> {
    match val {
        Some(matrix) => parse_transform_3x4(matrix),
        None => Some(WORLD_IDENTITY),
    }
}

fn fragment_transform(
    has_transform: bool,
    rows: &[KvValue],
    cursor: &mut usize,
) -> Option<[f32; 12]> {
    if !has_transform {
        return Some(WORLD_IDENTITY);
    }
    let index = *cursor;
    *cursor += 1;
    // Keep consuming explicit transform rows even when that drawcall cannot
    // be used. Returning identity would place the fragment at the map origin.
    parse_transform_3x4(rows.get(index)?)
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

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct SceneOverlay {
    declared: bool,
    render_order: i32,
}

const OBJECT_TYPE_OVERLAY: u64 = 0x2000;

impl SceneOverlay {
    fn from_object(object: &KvValue, flags_key: &str) -> Self {
        let declared = match object.get(flags_key) {
            Some(KvValue::String(s)) => s.contains("OVERLAY"),
            Some(KvValue::Int(n)) => (*n as u64 & OBJECT_TYPE_OVERLAY) != 0,
            Some(KvValue::UInt(n)) => (*n & OBJECT_TYPE_OVERLAY) != 0,
            _ => false,
        };
        Self {
            declared,
            render_order: object
                .get("m_nOverlayRenderOrder")
                .and_then(KvValue::as_i64)
                .and_then(|order| i32::try_from(order).ok())
                .unwrap_or_default(),
        }
    }

    fn resolve(self, material_occlusion: Option<bool>) -> Option<ClusterOverlayDesc> {
        (self.declared || material_occlusion.is_some()).then_some(ClusterOverlayDesc {
            render_order: self.render_order,
            write_occlusion: material_occlusion.unwrap_or(false),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BatchKey {
    tagged_page: usize,
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
    overlay: Option<ClusterOverlayDesc>,
}

#[derive(Default)]
struct CellTris {
    lod0: Vec<u32>,
    lod1: Vec<u32>,
}

fn placed_entity_values(row: &KvValue) -> Option<&KvValue> {
    let values = row.get("keyValues3Data")?.get("values")?;
    // point_template children have template-local transforms, not world placements.
    // Index zero is the first definition, so test for the key, not its truthiness.
    if values.get("_template_lump_ent_index").is_some() {
        return None;
    }
    Some(values)
}

fn dedup_cell_tris(
    tris: &mut Vec<u32>,
    verts: &[ClusterVertex],
    double_sided: bool,
    seen: &mut std::collections::HashSet<([u32; 2], [u32; 2], [u32; 2])>,
) {
    seen.clear();
    let mut write = 0usize;
    for tri in (0..tris.len()).step_by(3) {
        let i0 = tris[tri];
        let i1 = tris[tri + 1];
        let i2 = tris[tri + 2];
        let p0 = verts[i0 as usize].pos_packed;
        let p1 = verts[i1 as usize].pos_packed;
        let p2 = verts[i2 as usize].pos_packed;
        if p0 == p1 || p1 == p2 || p0 == p2 {
            continue;
        }
        let key = if double_sided {
            let mut pts = [p0, p1, p2];
            pts.sort_unstable();
            (pts[0], pts[1], pts[2])
        } else if p0 <= p1 && p0 <= p2 {
            (p0, p1, p2)
        } else if p1 <= p0 && p1 <= p2 {
            (p1, p2, p0)
        } else {
            (p2, p0, p1)
        };
        if seen.insert(key) {
            tris[write] = i0;
            tris[write + 1] = i1;
            tris[write + 2] = i2;
            write += 3;
        }
    }
    tris.truncate(write);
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
    let mut vertex_positions: Vec<[f32; 3]> = Vec::with_capacity(2_000_000);
    let mut batch_buckets: BTreeMap<BatchKey, BTreeMap<[i32; 3], CellTris>> = BTreeMap::new();
    let mut stats = WorldBuildStats {
        worldnodes: worldnode_paths.len(),
        ..Default::default()
    };

    let mut emit_drawcall = |dc: &DecodedDrawCall,
                             mat_path: &str,
                             xf: [f32; 12],
                             obj_tint: [f32; 4],
                             scene_overlay: SceneOverlay,
                             lm_scale: [f32; 2],
                             atlas: &mut MaterialAtlasBuilder| {
        let mat = atlas.resolve_material(mat_path, pak_vpk, map_vpk);
        if mat.skip {
            return;
        }
        let paint = if scene_overlay.declared {
            None
        } else {
            dc.uv0.as_ref().and(dc.constant_paint)
        };
        let mat = atlas.resolve_draw(mat, paint, pak_vpk, map_vpk);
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
        vertex_positions.reserve(dc.positions.len());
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

            vertex_positions.push(pos);
            vertices.push(ClusterVertex {
                pos_packed: encode_pos_21(pos),
                uv0: encode_uv0_snorm16(uv0),
                uv1: encode_uv1_unorm16(uv1),
                color,
                norm_surf: pack_norm_surf(norm, surface),
            });
        }

        let extra_bias = if scene_overlay.declared { 64 } else { 0 };
        let key = BatchKey {
            tagged_page: mat.page_idx,
            mask: mat.mask,
            double_sided: mat.double_sided,
            depth_bias: mat.depth_bias.max(extra_bias),
            overlay: scene_overlay.resolve(mat.overlay_writes_occlusion),
        };
        let mat_buckets = batch_buckets.entry(key).or_default();
        let bucket_tris = |src: &[u32], is_lod1: bool, mat_buckets: &mut BTreeMap<[i32; 3], CellTris>| {
            for tri in src.chunks_exact(3) {
                let i0 = base_v + tri[0];
                let (i1, i2) = if flip {
                    (base_v + tri[2], base_v + tri[1])
                } else {
                    (base_v + tri[1], base_v + tri[2])
                };
                let p0 = vertex_positions[i0 as usize];
                let p1 = vertex_positions[i1 as usize];
                let p2 = vertex_positions[i2 as usize];
                let cx = (p0[0] + p1[0] + p2[0]) * (1.0 / 3.0);
                let cy = (p0[1] + p1[1] + p2[1]) * (1.0 / 3.0);
                let cz = (p0[2] + p1[2] + p2[2]) * (1.0 / 3.0);
                let cell = [
                    (cx / CELL_SIZE).floor() as i32,
                    (cy / CELL_SIZE).floor() as i32,
                    (cz / CELL_SIZE).floor() as i32,
                ];
                let entry = mat_buckets.entry(cell).or_default();
                let dst = if is_lod1 { &mut entry.lod1 } else { &mut entry.lod0 };
                dst.push(i0);
                dst.push(i1);
                dst.push(i2);
            }
        };
        bucket_tris(&dc.indices_lod0, false, mat_buckets);
        // Keep overlays in LOD1 so `preview_clusters.rs` distance-culls them cleanly at 34m
        // instead of popping facade trims/signs out at the 18m LOD1 boundary.
        if !dc.indices_lod1.is_empty() {
            bucket_tris(&dc.indices_lod1, true, mat_buckets);
        }
    };

    for wn_path in &worldnode_paths {
        let wn_bytes = map_vpk
            .extract_entry(wn_path)
            .with_context(|| format!("Extracting worldnode {wn_path}"))?;
        let wn_res = Resource::parse(wn_bytes)?;
        let wn_kv = kv3::parse(wn_res.block_bytes("DATA").context("worldnode DATA")?)?;

        // Pre-decode all unique models referenced in this worldnode in parallel across CPU cores.
        let mut to_decode: Vec<String> = Vec::new();
        {
            let mut seen = std::collections::HashSet::new();
            for arr_key in ["m_aggregateSceneObjects", "m_sceneObjects"] {
                if let Some(arr) = wn_kv.get(arr_key).and_then(KvValue::as_array) {
                    for obj in arr {
                        if let Some(model_ref) = kv_str(obj, "m_renderableModel")
                            && !model_ref.is_empty()
                        {
                            let norm = normalize_resource_path(model_ref);
                            if !model_cache.contains_key(&norm) && seen.insert(norm.clone()) {
                                to_decode.push(norm);
                            }
                        }
                    }
                }
            }
        }
        if !to_decode.is_empty() {
            let thread_count = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(16);
            let mut decoded_slots: Vec<Option<DecodedModel>> =
                (0..to_decode.len()).map(|_| None).collect();
            let chunk_size = to_decode.len().div_ceil(thread_count).max(1);
            std::thread::scope(|s| {
                for (paths_chunk, out_chunk) in to_decode
                    .chunks(chunk_size)
                    .zip(decoded_slots.chunks_mut(chunk_size))
                {
                    s.spawn(move || {
                        for (path, slot) in paths_chunk.iter().zip(out_chunk.iter_mut()) {
                            *slot = decode_vmdl(path, map_vpk, pak_vpk);
                        }
                    });
                }
            });
            for (path, decoded) in to_decode.into_iter().zip(decoded_slots.into_iter()) {
                model_cache.insert(path, decoded);
            }
        }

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
                    let Some(xf) = object_transform(obj.get("m_vTransform")) else {
                        continue;
                    };
                    let tint = parse_tint(obj.get("m_vTintColor"));
                    for &dc_idx in &model.prop_drawcall_indices {
                        if let Some(Some(dc)) = model.drawcalls.get(dc_idx) {
                            emit_drawcall(
                                dc,
                                &dc.material,
                                xf,
                                tint,
                                SceneOverlay::default(),
                                lm_scale,
                                &mut atlas,
                            );
                            stats.aggregate_meshes_emitted += 1;
                        }
                    }
                    continue;
                }

                let mut frag_cursor = 0usize;
                for am in agg_meshes {
                    let has_xform = kv_bool(am, "m_bHasTransform");
                    let Some(xf) = fragment_transform(has_xform, frags, &mut frag_cursor) else {
                        continue;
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
                    let max_scale = if has_xform {
                        (xf[0] * xf[0] + xf[4] * xf[4] + xf[8] * xf[8])
                            .sqrt()
                            .max((xf[1] * xf[1] + xf[5] * xf[5] + xf[9] * xf[9]).sqrt())
                            .max((xf[2] * xf[2] + xf[6] * xf[6] + xf[10] * xf[10]).sqrt())
                    } else {
                        1.0
                    };
                    // Skip tiny decorative fragments: < 36 in (~90 cm) for repeated instanced props
                    // (e.g. 1,317 candles, bottles, small sconces), < 22 in (~55 cm) for static pieces.
                    let min_ext = if has_xform { 36.0 } else { 22.0 };
                    if dc.extent_in * max_scale < min_ext {
                        continue;
                    }
                    let tint = parse_tint(am.get("m_vTintColor"));
                    let overlay = SceneOverlay::from_object(am, "m_objectFlags");
                    emit_drawcall(dc, &dc.material, xf, tint, overlay, lm_scale, &mut atlas);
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
                let Some(xf) = object_transform(obj.get("m_vTransform")) else {
                    continue;
                };
                let max_scale = (xf[0] * xf[0] + xf[4] * xf[4] + xf[8] * xf[8])
                    .sqrt()
                    .max((xf[1] * xf[1] + xf[5] * xf[5] + xf[9] * xf[9]).sqrt())
                    .max((xf[2] * xf[2] + xf[6] * xf[6] + xf[10] * xf[10]).sqrt());
                // Skip tiny decorative props (< 28 Source inches ~ 70 cm).
                if model.prop_extent_in * max_scale < 28.0 {
                    continue;
                }
                let tint = parse_tint(obj.get("m_vTintColor"));
                let skin_name = kv_str(obj, "m_skin").unwrap_or("").to_ascii_lowercase();
                let skin_map = (!skin_name.is_empty()).then(|| model.skins.get(&skin_name)).flatten();
                let overlay = SceneOverlay::from_object(obj, "m_nObjectTypeFlags");
                for &dc_idx in &model.prop_drawcall_indices {
                    let Some(Some(dc)) = model.drawcalls.get(dc_idx) else {
                        continue;
                    };
                    let mat_path = skin_map
                        .and_then(|sm| sm.get(&normalize_resource_path(&dc.material)))
                        .map(String::as_str)
                        .unwrap_or(&dc.material);
                    emit_drawcall(dc, mat_path, xf, tint, overlay, lm_scale, &mut atlas);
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
        for vals in rows.iter().filter_map(placed_entity_values) {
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
            for &dc_idx in &model.prop_drawcall_indices {
                let Some(Some(dc)) = model.drawcalls.get(dc_idx) else {
                    continue;
                };
                let mat_path = skin_map
                    .and_then(|sm| sm.get(&normalize_resource_path(&dc.material)))
                    .map(String::as_str)
                    .unwrap_or(&dc.material);
                emit_drawcall(
                    dc,
                    mat_path,
                    xf,
                    tint,
                    SceneOverlay::default(),
                    [1.0, 1.0],
                    &mut atlas,
                );
            }
            stats.scene_objects_emitted += 1;
        }
    }

    // Build spatial macro-blocks, 12m clusters, and PVS bitmasks directly from pre-simplified LOD0/LOD1.
    let mut materials = Vec::with_capacity(batch_buckets.len());
    let mut grouped: Vec<BTreeMap<[i32; 3], Vec<CellTris>>> = Vec::with_capacity(batch_buckets.len());
    for (key, buckets) in batch_buckets {
        let real_page = atlas.remap_page_index(key.tagged_page);
        materials.push(ClusterMaterialDesc {
            page_uri: format!("albedo-{real_page}.bin"),
            mask: key.mask,
            double_sided: key.double_sided,
            depth_bias: key.depth_bias,
            overlay: key.overlay,
            macro_start: 0,
            macro_count: 0,
        });
        let mut by_macro: BTreeMap<[i32; 3], Vec<CellTris>> = BTreeMap::new();
        for (cell, tris) in buckets {
            if tris.lod0.is_empty() && tris.lod1.is_empty() {
                continue;
            }
            let mkey = [
                cell[0].div_euclid(MACRO_CELLS),
                cell[1].div_euclid(MACRO_CELLS),
                cell[2].div_euclid(MACRO_CELLS),
            ];
            by_macro.entry(mkey).or_default().push(tris);
        }
        grouped.push(by_macro);
    }

    let words = vis.bitfield_words();
    let mut cbits = vec![0u32; words];
    let mut macro_blocks = Vec::new();
    let mut clusters = Vec::new();
    let mut vis_masks = Vec::new();
    let mut indices: Vec<u16> = Vec::new();
    let mut compact_vertices: Vec<ClusterVertex> = Vec::with_capacity(vertices.len() / 2);
    let mut chunk_base: usize = 0;
    let mut chunk_dedup: HashMap<[u8; CLUSTER_VERTEX_BYTES], u16> = HashMap::with_capacity(65536);

    let compute_normal_cone = |positions: &[[f32; 3]], lod0: &[u32], lod1: &[u32]| -> [i8; 4] {
        let mut sum = [0.0f64; 3];
        let mut count = 0usize;
        let mut face_normals: Vec<[f32; 3]> = Vec::with_capacity((lod0.len() + lod1.len()) / 3);
        for tri in lod0.chunks_exact(3).chain(lod1.chunks_exact(3)) {
            let p0 = positions[tri[0] as usize];
            let p1 = positions[tri[1] as usize];
            let p2 = positions[tri[2] as usize];
            let ab = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let ac = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let nx = ab[1] * ac[2] - ab[2] * ac[1];
            let ny = ab[2] * ac[0] - ab[0] * ac[2];
            let nz = ab[0] * ac[1] - ab[1] * ac[0];
            let len2 = nx * nx + ny * ny + nz * nz;
            if len2 < 1e-12 {
                continue;
            }
            let inv = len2.sqrt().recip();
            let n = [nx * inv, ny * inv, nz * inv];
            sum[0] += f64::from(n[0]);
            sum[1] += f64::from(n[1]);
            sum[2] += f64::from(n[2]);
            face_normals.push(n);
            count += 1;
        }
        if count == 0 {
            return [0, 0, 0, 127];
        }
        let alen = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        if alen < 1e-6 {
            return [0, 0, 0, 127];
        }
        let axis = [
            (sum[0] / alen) as f32,
            (sum[1] / alen) as f32,
            (sum[2] / alen) as f32,
        ];
        let mut min_dot = 1.0f32;
        for n in &face_normals {
            let d = n[0] * axis[0] + n[1] * axis[1] + n[2] * axis[2];
            min_dot = min_dot.min(d);
        }
        // Only cull clusters whose normals stay within < ~80 deg half-angle of axis.
        if min_dot <= 0.15 {
            return [0, 0, 0, 127];
        }
        let sin_alpha = (1.0 - min_dot * min_dot).max(0.0).sqrt();
        // Add conservative +0.035 margin for i8 axis quantization and float rounding.
        let safe_sin = (sin_alpha + 0.035).min(1.0);
        let cutoff = (safe_sin * 127.0).ceil() as i32;
        if cutoff >= 126 {
            return [0, 0, 0, 127];
        }
        [
            (axis[0] * 127.0).round().clamp(-127.0, 127.0) as i8,
            (axis[1] * 127.0).round().clamp(-127.0, 127.0) as i8,
            (axis[2] * 127.0).round().clamp(-127.0, 127.0) as i8,
            cutoff as i8,
        ]
    };

    let mut tri_dedup_seen: std::collections::HashSet<([u32; 2], [u32; 2], [u32; 2])> =
        std::collections::HashSet::with_capacity(1024);

    for (mat_idx, by_macro) in grouped.into_iter().enumerate() {
        let double_sided = materials[mat_idx].double_sided;
        let macro_start = macro_blocks.len() as u32;
        for (_mkey, cell_list) in by_macro {
            let mut mmin = [f32::INFINITY; 3];
            let mut mmax = [f32::NEG_INFINITY; 3];
            let mut mwords = vec![0u32; words];
            let cluster_start = clusters.len() as u32;

            // Split any ultra-dense cell whose raw vertex refs exceed u16 capacity (65,535).
            let mut pieces: Vec<CellTris> = Vec::with_capacity(cell_list.len());
            for mut cell in cell_list {
                dedup_cell_tris(&mut cell.lod0, &vertices, double_sided, &mut tri_dedup_seen);
                if !cell.lod1.is_empty() {
                    dedup_cell_tris(&mut cell.lod1, &vertices, double_sided, &mut tri_dedup_seen);
                }
                if cell.lod0.is_empty() && cell.lod1.is_empty() {
                    continue;
                }
                const MAX_INDICES_PER_PIECE: usize = 60_000;
                if cell.lod0.len() + cell.lod1.len() <= MAX_INDICES_PER_PIECE {
                    pieces.push(cell);
                } else {
                    // Split into sub-clusters of <= 20,000 tris each so local u16 indices never overflow.
                    let mut l0_off = 0usize;
                    let mut l1_off = 0usize;
                    while l0_off < cell.lod0.len() || l1_off < cell.lod1.len() {
                        let l0_end = (l0_off + 30_000).min(cell.lod0.len());
                        let l1_end = (l1_off + 30_000).min(cell.lod1.len());
                        pieces.push(CellTris {
                            lod0: cell.lod0[l0_off..l0_end].to_vec(),
                            lod1: cell.lod1[l1_off..l1_end].to_vec(),
                        });
                        l0_off = l0_end;
                        l1_off = l1_end;
                    }
                }
            }

            // Assign each piece a vertex chunk (`base_vertex`) with exact byte-tuple deduplication
            // so all indices fit in `u16` (half index VRAM!) while keeping contiguous LOD0 spans.
            let mut piece_base_verts: Vec<i32> = Vec::with_capacity(pieces.len());
            let mut piece_lod0_u16: Vec<Vec<u16>> = Vec::with_capacity(pieces.len());
            let mut piece_lod1_u16: Vec<Vec<u16>> = Vec::with_capacity(pieces.len());
            let mut seen_piece: std::collections::HashSet<u32> = std::collections::HashSet::new();
            for cell in &pieces {
                seen_piece.clear();
                for &vi in cell.lod0.iter().chain(cell.lod1.iter()) {
                    seen_piece.insert(vi);
                }
                if (compact_vertices.len() - chunk_base) + seen_piece.len() > 65_535 {
                    chunk_base = compact_vertices.len();
                    chunk_dedup.clear();
                }
                let base_v = chunk_base as i32;
                let mut map_list = |src: &[u32]| -> Vec<u16> {
                    let mut dst = Vec::with_capacity(src.len());
                    for &vi in src {
                        let v = vertices[vi as usize];
                        let key = v.to_le_bytes();
                        let local = *chunk_dedup.entry(key).or_insert_with(|| {
                            let id = (compact_vertices.len() - chunk_base) as u16;
                            compact_vertices.push(v);
                            id
                        });
                        dst.push(local);
                    }
                    dst
                };
                let l0 = map_list(&cell.lod0);
                let l1 = map_list(&cell.lod1);
                piece_base_verts.push(base_v);
                piece_lod0_u16.push(l0);
                piece_lod1_u16.push(l1);
            }

            // Emit ALL LOD0 slices for this macro block contiguously first.
            let mut lod0_spans = Vec::with_capacity(pieces.len());
            for l0 in &piece_lod0_u16 {
                let f = indices.len() as u32;
                let c = l0.len() as u32;
                indices.extend_from_slice(l0);
                stats.lod0_tris += l0.len() / 3;
                lod0_spans.push((f, c));
            }
            let mut lod1_spans = Vec::with_capacity(pieces.len());
            for (i, l1) in piece_lod1_u16.iter().enumerate() {
                if l1.is_empty() {
                    // Single-LOD mode: alias LOD1 to LOD0 (zero extra index bytes!).
                    lod1_spans.push(lod0_spans[i]);
                } else {
                    let f = indices.len() as u32;
                    let c = l1.len() as u32;
                    indices.extend_from_slice(l1);
                    stats.lod1_tris += l1.len() / 3;
                    lod1_spans.push((f, c));
                }
            }

            for (((cell, (lod0_first, lod0_count)), (lod1_first, lod1_count)), base_vertex) in
                pieces
                    .into_iter()
                    .zip(lod0_spans.into_iter())
                    .zip(lod1_spans.into_iter())
                    .zip(piece_base_verts.into_iter())
            {
                let mut min = [f32::INFINITY; 3];
                let mut max = [f32::NEG_INFINITY; 3];
                for &vi in cell.lod0.iter().chain(cell.lod1.iter()) {
                    let p = vertex_positions[vi as usize];
                    for a in 0..3 {
                        min[a] = min[a].min(p[a]);
                        max[a] = max[a].max(p[a]);
                    }
                }
                for a in 0..3 {
                    mmin[a] = mmin[a].min(min[a]);
                    mmax[a] = mmax[a].max(max[a]);
                }

                let normal_cone = compute_normal_cone(&vertex_positions, &cell.lod0, &cell.lod1);
                let (mut smin, mut smax) = scene_aabb_to_source(min, max);
                // Pad AABB by 48 Source units (3/4 of a 64-unit vis voxel) so walls/trims near
                // voxel boundaries register in adjacent air voxels and never pop/flicker on motion.
                for a in 0..3 {
                    smin[a] -= 48.0;
                    smax[a] += 48.0;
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

                clusters.push(ClusterEntry {
                    min,
                    max,
                    lod0_first,
                    lod0_count,
                    lod1_first,
                    lod1_count,
                    vis_start,
                    vis_count,
                    base_vertex,
                    normal_cone,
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

    drop(chunk_dedup);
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

#[cfg(test)]
mod cluster_audit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_paint_requires_unique_bound_stream_and_referenced_values() {
        let mut b = RawBuffer {
            element_count: 3,
            element_size: 4,
            fields: vec![LayoutField {
                semantic_name: "TEXCOORD".into(),
                semantic_index: 4,
                format: FMT_R8G8B8A8_UNORM,
                offset: 0,
            }],
            data: vec![128, 0, 0, 0, 128, 0, 36, 255, 0, 0, 0, 0],
        };
        let ids = [1, 0, 1];
        assert_eq!(uniform_draw_paint(&[&b], 3, &ids), Some([128, 0]));
        assert_eq!(uniform_draw_paint(&[&b], 3, &[0, 1, 2]), None);
        assert_eq!(uniform_draw_paint(&[&b], 3, &[3]), None);
        assert_eq!(uniform_draw_paint(&[&b, &b], 3, &ids), None);
        assert_eq!(uniform_draw_paint(&[], 3, &ids), None);
        b.fields[0].offset = 1;
        assert_eq!(uniform_draw_paint(&[&b], 3, &ids), None);
        b.fields[0].offset = 0;
        b.fields[0].semantic_name = "COLOR".into();
        assert_eq!(uniform_draw_paint(&[&b], 3, &ids), None);
    }

    #[test]
    fn scene_overlay_recognizes_string_and_integer_overlay_flags() {
        let str_obj = KvValue::Object(std::collections::BTreeMap::from([
            ("m_objectFlags".into(), KvValue::String("OVERLAY".into())),
            ("m_nOverlayRenderOrder".into(), KvValue::Int(4)),
        ]));
        assert_eq!(
            SceneOverlay::from_object(&str_obj, "m_objectFlags"),
            SceneOverlay {
                declared: true,
                render_order: 4,
            }
        );

        let bitmask_obj = KvValue::Object(std::collections::BTreeMap::from([
            ("m_nObjectTypeFlags".into(), KvValue::Int(0x2000 | 0x10000)),
            ("m_nOverlayRenderOrder".into(), KvValue::Int(-2)),
        ]));
        assert_eq!(
            SceneOverlay::from_object(&bitmask_obj, "m_nObjectTypeFlags"),
            SceneOverlay {
                declared: true,
                render_order: -2,
            }
        );

        let non_overlay = KvValue::Object(std::collections::BTreeMap::from([(
            "m_nObjectTypeFlags".into(),
            KvValue::Int(0x10000),
        )]));
        assert_eq!(
            SceneOverlay::from_object(&non_overlay, "m_nObjectTypeFlags"),
            SceneOverlay {
                declared: false,
                render_order: 0,
            }
        );
    }

    #[test]
    fn dedup_cell_tris_removes_exact_and_double_sided_coplanar_duplicates() {
        let mk = |p: [f32; 3]| ClusterVertex {
            pos_packed: encode_pos_21(p),
            uv0: [0, 0],
            uv1: [0, 0],
            color: [255; 4],
            norm_surf: 0,
        };
        let verts = vec![
            mk([0.0, 0.0, 0.0]),
            mk([1.0, 0.0, 0.0]),
            mk([0.0, 1.0, 0.0]),
            // Separate vertex indices at identical quantized positions.
            mk([0.0, 0.0, 0.0]),
            mk([1.0, 0.0, 0.0]),
            mk([0.0, 1.0, 0.0]),
        ];
        // Tri 0: (0,1,2), Tri 1: exact same-winding dup (3,4,5), Tri 2: opposite-winding (0,2,1).
        let raw = vec![0u32, 1, 2, 3, 4, 5, 0, 2, 1];
        let mut seen = std::collections::HashSet::new();

        let mut single = raw.clone();
        dedup_cell_tris(&mut single, &verts, false, &mut seen);
        assert_eq!(single, vec![0, 1, 2, 0, 2, 1]);

        let mut double = raw;
        dedup_cell_tris(&mut double, &verts, true, &mut seen);
        assert_eq!(double, vec![0, 1, 2]);
    }

    #[test]
    fn park_wall_drip_stays_above_receiver_but_behind_foreground_in_both_passes() {
        use crate::preview_clusters_format::decode_pos_21;
        // n0_lr0_agg_overlay_drip_a_0 projected onto n0_lr0_agg_merge_park_wall_01_2.
        // Match a point inside both original triangles (not a shared vertex).
        let decal = [
            [30.284529, 1.2699902, 4.29953],
            [30.398354, 1.2757223, 4.441641],
            [30.412497, 1.2699848, 4.4275007],
        ];
        let wall = [
            [30.37929, 1.2912854, 4.499299],
            [30.313904, 1.2586808, 4.2731376],
            [30.229216, 1.2912854, 4.3492255],
        ];
        let normals = [
            [0.042198863, 0.9283755, -0.36924022],
            [0.2805447, 0.9495359, -0.14027227],
            [0.3182677, 0.94419414, -0.084871344],
        ].map(bevy::prelude::Vec3::from_array);
        let point = |[a,b,c]: [bevy::prelude::Vec3;3]| 0.9*a + 0.05*b + 0.05*c;
        let delta = |[a,b,c]: [bevy::prelude::Vec3;3], p: bevy::prelude::Vec3| {
            (p-a).dot((b-a).cross(c-a).normalize())
        };
        let raw = bevy::prelude::Vec3::from_array;
        assert!(delta(wall.map(raw), point(decal.map(raw))).abs() < 0.00001);
        let quantized = |p| raw(decode_pos_21(encode_pos_21(p)));
        let projected = delta(wall.map(quantized), point(decal.map(quantized)));
        assert!(projected < -0.00025, "missing the original depth reversal");
        let lift = |n: bevy::prelude::Vec3, w: f32, incidence: f32| {
            if n.abs().max_element() >= 0.99999 || w <= 0.1 {
                return 0.;
            }
            let radius = (768. / 2097151.) * n.abs().element_sum();
            let shift = (radius / incidence.max(0.1)).min(0.002);
            (0.1 * shift / (w-shift).max(0.1)).min(w-0.1)
        };
        for w in [1.0_f32, 2., 5., 12.] {
            for n in normals {
                let old = 0.1/w;
                let tie = f32::from_bits(old.to_bits()+8);
                assert!(tie < 0.1/(w+projected));
                assert!((0.1+lift(n,w,1.))/w > 0.1/(w+projected));
                assert!((0.1+lift(n,w,0.))/w < 0.1/(w-0.003));
            }
            assert_eq!(lift(bevy::prelude::Vec3::X,w,0.25),0.);
        }
        let grid = include_str!("../grid_atlas.wgsl");
        let focus = include_str!("../midtown_clusters.wgsl");
        let body = |s: &'static str| s.split_once("fn overlay_clip_z(").unwrap().1
            .split_once("#endif").unwrap().0;
        assert_eq!(body(grid),body(focus));
        assert!(body(grid).contains("768.0 / 2097151.0"));
        assert!(body(grid).contains("shift_along_ray * clamp(clip.w * inv_ray_length"));
        // A second Park Wall / Drip triangle, near the side of the view
        // rather than normal to the camera. The unprojected lift peeks
        // through a separate foreground test plane 0.7 mm nearer.
        use bevy::prelude::Vec3;
        let edge = [
            [30.189037, 0.16000004, 4.2102885],
            [30.111137, 0.16000004, 4.1323867],
            [30.016832, 0.16290462, 4.046331],
        ].map(quantized);
        let edge_normals = [
            [0.3134351, 0.89208436, -0.3254903],
            [0.3134351, 0.89208436, -0.3254903],
            [0.7015172, 0.0, -0.71265244],
        ].map(raw);
        let surface = Vec3::new(0.32339194, 0.88928926, -0.3233918).normalize();
        let receiver = point(edge);
        let eye = receiver + surface;
        let theta = 40_f32.to_radians();
        let axis = -theta.cos()*surface + theta.sin()*surface.cross(Vec3::Z).normalize();
        let clip_w = (receiver-eye).dot(axis);
        let old_depth = 0.1 / clip_w;
        let relative = |project: bool| {
            let weighted_lift = edge.iter().zip(edge_normals).zip([0.9,0.05,0.05])
                .map(|((&p,n),weight)| {
                    let ray=p-eye;
                    let w=ray.dot(axis);
                    let inc=ray.normalize().dot(n).abs();
                    let radial=(768. / 2097151. * n.abs().element_sum() / inc.max(0.1)).min(0.002);
                    let shift=if project { radial * (w/ray.length()).clamp(0.0,1.0) } else { radial };
                    weight * 0.1 * shift / (w-shift).max(0.1)
                }).sum::<f32>();
            (0.1 + weighted_lift)/clip_w
        };
        let nearer = 0.1 / (receiver + 0.0007*surface - eye).dot(axis);
        assert!(relative(false) > nearer);
        assert!(relative(true) < nearer && relative(true) > old_depth);
        for (src, pass) in [(grid,"ATLAS_OVERLAY"),(focus,"DIRECTOR_OVERLAY")] {
            assert_eq!(src.matches("out.clip_position.z =").count(), 1);
            let mut lines = src.lines().map(str::trim).rev();
            assert!(lines.any(|line| line.starts_with("out.clip_position.z = overlay_clip_z(")));
            let guard = format!("#ifdef {pass}");
            let mut found_guard = false;
            for line in lines {
                if line == guard {
                    found_guard = true;
                    break;
                }
                if line.starts_with("#endif") || line.starts_with("#else") || line.starts_with("fn ") {
                    break;
                }
            }
            assert!(found_guard, "missing {guard} enclosing overlay_clip_z");
        }
    }

    #[test]
    fn template_lump_marker_rejects_zero_and_nonzero_but_keeps_same_unmarked_prop() {
        let make_row = |class: &str, model: &str, index: Option<i64>| {
            let mut values = BTreeMap::from([
                ("classname".into(), KvValue::String(class.into())),
                ("model".into(), KvValue::String(model.into())),
                (
                    "origin".into(),
                    KvValue::Array(vec![KvValue::Float(-84.5), KvValue::Int(0), KvValue::Int(26)]),
                ),
            ]);
            if let Some(i) = index {
                values.insert("_template_lump_ent_index".into(), KvValue::Int(i));
            }
            let data = KvValue::Object(BTreeMap::from([("values".into(), KvValue::Object(values))]));
            KvValue::Object(BTreeMap::from([("keyValues3Data".into(), data)]))
        };
        let frame = "models/props_signage/sign_frame_01.vmdl";
        let shop = "models/props_gameplay/shop/shop_01.vmdl";
        for (class, model) in [
            ("citadel_prop_dynamic", frame),
            ("citadel_shop_prop_dynamic", shop),
        ] {
            let placed = make_row(class, model, None);
            let values = placed_entity_values(&placed).expect("unmarked world placement");
            assert_eq!(kv_str(values, "model"), Some(model));
            for i in [0, 1, 2] {
                let definition = make_row(class, model, Some(i));
                assert!(placed_entity_values(&definition).is_none(), "{class} index {i}");
            }
        }
    }

    #[test]
    fn midtown_template_lumps_exclude_local_shop_definitions_and_keep_placements() {
        fn rows(lump: &KvValue) -> &[KvValue] {
            lump.get("m_entityKeyValues").and_then(KvValue::as_array).unwrap()
        }
        let Ok((map_path, _)) = super::super::midtown_vpk_paths() else {
            return; // The marker test above also runs without an installed game.
        };
        let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
        let default =
            crate::vpk::read_kv3(&map, "maps/dl_midtown/entities/default_ents.vents").unwrap();
        let placements = rows(&default).iter().filter_map(placed_entity_values);
        let shops = placements
            .clone()
            .filter(|v| kv_str(v, "classname") == Some("citadel_shop_prop_dynamic"))
            .filter(|v| kv_str(v, "model") == Some("models/props_gameplay/shop/shop_01.vmdl"));
        assert_eq!(shops.count(), 8);
        let parents: std::collections::BTreeSet<_> = placements
            .filter(|v| kv_str(v, "classname") == Some("point_template"))
            .filter_map(|v| kv_str(v, "entityLumpName"))
            .collect();

        // Build 6912: each of four shops references open and closed child lumps.
        const OPEN: &[&str] = &[
            "models/props_endgame/amber_hand_candles/candle_wax_small01.vmdl",
            "models/props_gameplay/shop/open_sign_01.vmdl",
        ];
        const CLOSED: &[&str] = &[
            "models/wallstreet/exchange_paper_single_01.vmdl",
            "models/props_signage/sign_frame_01.vmdl",
            "models/props_signage/sign_closed_01.vmdl",
        ];
        let mut leaked = 0;
        for site in [3568, 3578, 3675, 3676] {
            for (suffix, models) in [(158, OPEN), (178, CLOSED)] {
                let name = format!("14781_{site}_{suffix}#entityLumpName");
                assert!(
                    parents.contains(name.as_str()),
                    "missing point_template {name}"
                );
                let path = format!("maps/dl_midtown/entities/{name}.vents");
                let lump = crate::vpk::read_kv3(&map, &path).unwrap();
                let definitions = rows(&lump);
                assert_eq!(definitions.len(), models.len(), "{name}");
                for (i, row) in definitions.iter().enumerate() {
                    let v = row.get("keyValues3Data").unwrap().get("values").unwrap();
                    assert_eq!(kv_str(v, "classname"), Some("citadel_prop_dynamic"));
                    assert_eq!(kv_str(v, "model"), Some(models[i]));
                    assert_eq!(kv_u32(v, "_template_lump_ent_index"), Some(i as u32));
                }
                leaked += definitions.iter().filter_map(placed_entity_values).count();
            }
        }
        assert_eq!(leaked, 0, "template-local shop props leaked into the world");
    }

    #[test]
    fn material_groups_preserve_holes_and_fall_back_per_slot() {
        let group = |name: &str, slots| {
            KvValue::Object(BTreeMap::from([
                ("m_name".into(), KvValue::String(name.into())),
                ("m_materials".into(), KvValue::Array(slots)),
            ]))
        };
        let path = |s: &str| KvValue::String(s.into());
        let base = group(
            "base",
            vec![
                path("wall.vmat"),
                KvValue::Null,
                path("Glass.VMAT"),
                path("trim.vmat"),
                path("door.vmat"),
                path("roof.vmat"),
            ],
        );
        let skin = group(
            "Alt",
            vec![
                path("dark.vmat"),
                path("unrelated.vmat"),
                path("window.vmat"),
                path(""),
                KvValue::Null,
            ],
        );
        let data = KvValue::Object(BTreeMap::from([(
            "m_materialGroups".into(),
            KvValue::Array(vec![base, skin]),
        )]));
        let skins = parse_material_groups(&data);
        assert_eq!(skins["alt"].len(), 2);
        assert_eq!(skins["alt"]["wall.vmat_c"], "dark.vmat");
        assert_eq!(skins["alt"]["glass.vmat_c"], "window.vmat");
    }

    #[test]
    fn scene_overlays_keep_authored_orders_separate_from_plain_batches() {
        let make = |declared, render_order| {
            let flags = if declared { "OBJECT_TYPE_OVERLAY" } else { "OBJECT_TYPE_MODEL" };
            KvValue::Object(BTreeMap::from([
                ("m_nObjectTypeFlags".into(), KvValue::String(flags.into())),
                ("m_nOverlayRenderOrder".into(), KvValue::Int(render_order)),
            ]))
        };
        let early = SceneOverlay::from_object(&make(true, -1), "m_nObjectTypeFlags");
        let later = SceneOverlay::from_object(&make(true, 8), "m_nObjectTypeFlags");
        assert_eq!(early.resolve(Some(true)).unwrap().render_order, -1);
        assert!(early.resolve(Some(true)).unwrap().write_occlusion);
        assert_eq!(later.resolve(None).unwrap().render_order, 8);
        assert!(!later.resolve(None).unwrap().write_occlusion);
        assert!(early.resolve(None) < later.resolve(None));

        let shader_only = SceneOverlay::from_object(&make(false, 5), "m_nObjectTypeFlags");
        assert_eq!(shader_only.resolve(None), None);
        assert_eq!(shader_only.resolve(Some(false)).unwrap().render_order, 5);
        assert_eq!(
            SceneOverlay::default().resolve(Some(false)).unwrap().render_order,
            0
        );
    }

    #[test]
    fn coarse_only_meshes_pick_one_authored_lod_without_losing_shared_geometry() {
        let masks = |bits: &[u64]| bits.iter().copied().map(KvValue::UInt).collect::<Vec<_>>();
        let select = |bits: &[u64]| select_prop_mesh_indices(bits.len(), Some(&masks(bits)), None, 1);
        assert_eq!(select(&[8, 4, 16, 8 | 4]), vec![1, 3]);
        assert_eq!(select(&[8, 4, 16, 8 | 4, 0]), vec![1, 3, 4]);
        assert_eq!(select(&[0, 0, 0]), vec![0, 1, 2]);
        assert_eq!(select(&[1, 1 | 2, 2, 4, 0]), vec![1, 2, 4]);
        assert_eq!(select(&[1, 1 | 2, 4, 0]), vec![0, 1, 3]);
        let lods = masks(&[4, 8, 16, 0]);
        let groups = masks(&[2, 1, 1, 0]);
        assert_eq!(
            select_prop_mesh_indices(4, Some(&lods), Some(&groups), 1),
            vec![1, 3]
        );
    }

    #[test]
    fn omitted_implicit_and_invalid_explicit_placements_are_distinct() {
        let shifted = [
            0., 1., 0., 30., //
            -1., 0., 0., 20., //
            0., 0., 1., -40.,
        ];
        let val = |matrix: &[f32]| {
            KvValue::Array(matrix.iter().map(|&x| KvValue::Float(f64::from(x))).collect())
        };
        let explicit = val(&shifted);
        let nonfinite = val(&[
            f32::NAN, 1., 0., 30., -1., 0., 0., 20., 0., 0., 1., -40.,
        ]);
        assert_eq!(parse_transform_3x4(&explicit), Some(shifted));
        let rows = KvValue::Array(shifted.chunks(4).map(val).collect());
        assert_eq!(parse_transform_3x4(&rows), Some(shifted));
        assert_eq!(object_transform(None), Some(WORLD_IDENTITY));
        assert!(object_transform(Some(&KvValue::Null)).is_none());
        assert!(object_transform(Some(&nonfinite)).is_none());
        let sequence = [nonfinite, explicit];
        let mut i = 0;
        assert!(fragment_transform(true, &sequence, &mut i).is_none());
        assert_eq!(fragment_transform(false, &sequence, &mut i), Some(WORLD_IDENTITY));
        assert_eq!(fragment_transform(true, &sequence, &mut i), Some(shifted));
        assert!(fragment_transform(true, &sequence, &mut i).is_none());
        assert_eq!(i, 3);
    }

    #[test]
    #[ignore = "mounted Midtown worldnode DATA census; no geometry or cache writes"]
    fn mounted_placement_census_never_substitutes_identity_for_bad_rows() {
        let (map, _) = super::super::midtown_vpk_paths().expect("installed Midtown");
        let archive = VpkArchive::open(&map).expect("open map");
        let mut counts = [0usize; 6];
        let mut refused = BTreeMap::<(String, String), usize>::new();
        for path in archive.list_entries().into_iter().filter(|p| p.ends_with(".vwnod_c")) {
            let resource = Resource::parse(archive.extract_entry(&path).unwrap()).unwrap();
            let node = kv3::parse(resource.block_bytes("DATA").unwrap()).unwrap();
            counts[0] += 1;
            for k in ["m_aggregateSceneObjects", "m_sceneObjects"] {
                for obj in node.get(k).and_then(KvValue::as_array).unwrap_or(&[]) {
                    let model = kv_str(obj, "m_renderableModel").unwrap_or("");
                    let fragments = obj
                        .get("m_aggregateMeshes")
                        .and_then(KvValue::as_array)
                        .unwrap_or(&[]);
                    if fragments.is_empty() {
                        counts[1] += 1;
                        counts[2] += usize::from(obj.get("m_vTransform").is_none());
                        if object_transform(obj.get("m_vTransform")).is_none() {
                            counts[3] += 1;
                            *refused.entry((path.clone(), model.to_owned())).or_default() += 1;
                        }
                        continue;
                    }
                    let transforms = obj
                        .get("m_fragmentTransforms")
                        .and_then(KvValue::as_array)
                        .unwrap_or(&[]);
                    let mut cursor = 0;
                    for f in fragments {
                        let has = kv_bool(f, "m_bHasTransform");
                        counts[4] += usize::from(has);
                        if fragment_transform(has, transforms, &mut cursor).is_none() {
                            counts[5] += 1;
                            *refused.entry((path.clone(), model.to_owned())).or_default() += 1;
                        }
                    }
                    assert_eq!(cursor, fragments.iter().filter(|f| kv_bool(f, "m_bHasTransform")).count());
                }
            }
        }
        let [nodes, objects, implicit, bad_objects, explicit_fragments, bad_fragments] = counts;
        assert!(nodes > 0 && objects > 0 && explicit_fragments > 0);
        eprintln!(
            "[MAP_TRANSFORMS] nodes={nodes} objects={objects} implicit={implicit} bad_objects={bad_objects} \
             explicit_fragments={explicit_fragments} bad_fragments={bad_fragments} {refused:?}"
        );
        assert_eq!((bad_objects, bad_fragments), (0, 0), "{refused:?}");
    }

    #[test]
    fn current_midtown_worldnode_has_ordered_overlays() {
        let Ok((map_path, _)) = super::super::midtown_vpk_paths() else {
            return;
        };
        let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
        let bytes = map
            .extract_entry("maps/dl_midtown/worldnodes/n0.vwnod_c")
            .expect("extract Midtown worldnode");
        let resource = Resource::parse(bytes).expect("parse worldnode");
        let worldnode = kv3::parse(resource.block_bytes("DATA").unwrap()).expect("read worldnode");
        let objs = worldnode.get("m_sceneObjects").and_then(KvValue::as_array).unwrap();
        let orders: std::collections::BTreeSet<_> = objs
            .iter()
            .filter_map(|obj| SceneOverlay::from_object(obj, "m_nObjectTypeFlags").resolve(None))
            .map(|o| o.render_order)
            .collect();
        assert!(orders.contains(&0));
        assert!(orders.iter().any(|&order| order > 0));
    }

    fn tri_uv_max_edge_span(uvs: &[[f32; 2]], tri: &[u32]) -> f32 {
        let a = uvs[tri[0] as usize];
        let b = uvs[tri[1] as usize];
        let c = uvs[tri[2] as usize];
        let dab = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        let dbc = (b[0] - c[0]).abs().max((b[1] - c[1]).abs());
        let dca = (c[0] - a[0]).abs().max((c[1] - a[1]).abs());
        dab.max(dbc).max(dca)
    }

    fn mesh_bounds(positions: &[[f32; 3]], indices: &[u32]) -> ([f32; 3], [f32; 3]) {
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        for &vi in indices {
            let p = positions[vi as usize];
            for k in 0..3 {
                bmin[k] = bmin[k].min(p[k]);
                bmax[k] = bmax[k].max(p[k]);
            }
        }
        (bmin, bmax)
    }

    fn mesh_area(positions: &[[f32; 3]], indices: &[u32]) -> f32 {
        let mut area = 0.0f32;
        for tri in indices.chunks_exact(3) {
            let a = positions[tri[0] as usize];
            let b = positions[tri[1] as usize];
            let c = positions[tri[2] as usize];
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cx = ab[1] * ac[2] - ab[2] * ac[1];
            let cy = ab[2] * ac[0] - ab[0] * ac[2];
            let cz = ab[0] * ac[1] - ab[1] * ac[0];
            area += 0.5 * (cx * cx + cy * cy + cz * cz).sqrt();
        }
        area
    }

    #[test]
    fn repeat_uv_rebase_avoids_rounding_into_cache_limits_and_shares_both_lods() {
        use crate::preview_clusters_format::{UV0_RANGE, decode_uv0_snorm16};

        // Half-integer midpoint: floor would force the +64.5 edge to clamp.
        let original = [[-63., -20.], [64.5, 20.25], [0.25, 30.75]];
        let mut uvs = original;
        rebase_uv0_islands(&mut uvs, [&[0, 1, 2], &[]]);
        assert_eq!(uvs, [[-64., -25.], [63.5, 15.25], [-0.75, 25.75]]);
        for uv in uvs {
            assert!(uv.iter().all(|v| v.abs() <= UV0_RANGE));
            let packed = decode_uv0_snorm16(encode_uv0_snorm16(uv));
            for axis in 0..2 {
                assert!((packed[axis] - uv[axis]).abs() < 0.001);
            }
        }

        // Two fine islands only meet at the coarse triangle. Shift every
        // vertex on both representations together to preserve its UV range.
        let original = [
            [32.5, 33.25], [32.75, 33.], [33.5, 33.6],
            [35.5, 36.25], [35.75, 36.], [36.5, 36.6],
        ];
        let mut uvs = original;
        rebase_uv0_islands(&mut uvs, [&[0, 1, 2, 3, 4, 5], &[0, 3, 4]]);
        for (before, after) in original.into_iter().zip(uvs) {
            assert_eq!(after, [before[0] - 34., before[1] - 34.]);
        }

        // An impossible island is explicitly not fixed by either shift.
        let shift = uv0_rebase_axis(-65.25, 64.5);
        assert!(64.5 - shift > UV0_RANGE || -65.25 - shift < -UV0_RANGE);
        // Keep legacy floor for all already representable ranges.
        assert_eq!(uv0_rebase_axis(12.1, 18.9), 15.);
    }

    #[test]
    fn simplify_preserves_uv_seams_and_lightmap_charts() {
        // Subdivided 80x40 in wall split along x=40 into two disjoint UV0 islands
        // ([0.0..0.2] vs [0.8..1.0]) and two disjoint UV1 lightmap charts ([0.10..0.14] vs [0.80..0.84]).
        let cols_half = 4usize;
        let rows = 4usize;
        let mut pos = Vec::new();
        let mut norm = Vec::new();
        let mut uv0 = Vec::new();
        let mut uv_lm = Vec::new();
        let mut idx = Vec::new();

        for side in 0..2 {
            let base = pos.len() as u32;
            let x0 = if side == 0 { 0.0 } else { 40.0 };
            let u0_base = if side == 0 { 0.0 } else { 0.8 };
            let lm_base = if side == 0 { 0.10 } else { 0.80 };
            for r in 0..=rows {
                for c in 0..=cols_half {
                    let fx = c as f32 / cols_half as f32;
                    let fy = r as f32 / rows as f32;
                    pos.push([x0 + fx * 40.0, fy * 40.0, 0.0]);
                    norm.push([0.0, 0.0, 1.0]);
                    uv0.push([u0_base + fx * 0.2, fy * 0.2]);
                    uv_lm.push([lm_base + fx * 0.04, 0.10 + fy * 0.04]);
                }
            }
            let stride = (cols_half + 1) as u32;
            for r in 0..rows as u32 {
                for c in 0..cols_half as u32 {
                    let v00 = base + r * stride + c;
                    let v10 = v00 + 1;
                    let v01 = v00 + stride;
                    let v11 = v01 + 1;
                    idx.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
                }
            }
        }

        let orig_max_uv0 = idx
            .chunks_exact(3)
            .map(|t| tri_uv_max_edge_span(&uv0, t))
            .fold(0.0f32, f32::max);
        let orig_max_lm = idx
            .chunks_exact(3)
            .map(|t| tri_uv_max_edge_span(&uv_lm, t))
            .fold(0.0f32, f32::max);

        let (lod0, lod1) = simplify_drawcall_lods(
            &pos,
            Some(&norm),
            Some(&uv0),
            Some(&uv_lm),
            &idx,
            80.0,
        );

        assert!(lod0.len() < idx.len(), "LOD0 must simplify redundant coplanar grid");
        assert!(lod1.is_empty(), "Single-LOD mode omits duplicate LOD1 index buffer");

        for (label, lod) in [("lod0", &lod0)] {
            assert!(!lod.is_empty(), "{label} must not be empty");
            let area = mesh_area(&pos, lod);
            assert!(
                (area - 3200.0).abs() < 1.0,
                "{label} lost wall area (hole detected): got {area}, expected 3200"
            );
            for tri in lod.chunks_exact(3) {
                let u_span = tri_uv_max_edge_span(&uv0, tri);
                let l_span = tri_uv_max_edge_span(&uv_lm, tri);
                // Any triangle spanning across the seam jumps from 0.2 -> 0.8 (delta >= 0.6).
                assert!(
                    u_span <= 0.2005,
                    "{label} crossed UV0 seam! span={u_span} (orig_max={orig_max_uv0})"
                );
                assert!(
                    l_span <= 0.0405,
                    "{label} crossed lightmap UV1 chart! span={l_span} (orig_max={orig_max_lm})"
                );
            }
        }
    }

    #[test]
    fn simplify_preserves_coplanar_trim_sheet_uv_fold() {
        // Completely coplanar wall with NO UV seam:
        // y in [0..80]: green plaster mapped to v in [0.0..0.2]
        // y in [80..96]: patterned molding strip mapped to v in [0.2..0.95] (sharp UV gradient fold).
        // Position-only simplification collapses y=80 and bleeds the molding strip across the wall.
        let cols = 8usize;
        let ys = [0.0f32, 20.0, 40.0, 60.0, 80.0, 88.0, 96.0];
        let vs = [0.0f32, 0.05, 0.10, 0.15, 0.20, 0.575, 0.95];
        let mut pos = Vec::new();
        let mut norm = Vec::new();
        let mut uv0 = Vec::new();
        let mut idx = Vec::new();

        for (r, (&y, &v)) in ys.iter().zip(vs.iter()).enumerate() {
            let _ = r;
            for c in 0..=cols {
                let fx = c as f32 / cols as f32;
                pos.push([fx * 160.0, y, 0.0]);
                norm.push([0.0, 0.0, 1.0]);
                uv0.push([fx * 0.5, v]);
            }
        }
        let stride = (cols + 1) as u32;
        for r in 0..(ys.len() - 1) as u32 {
            for c in 0..cols as u32 {
                let v00 = r * stride + c;
                let v10 = v00 + 1;
                let v01 = v00 + stride;
                let v11 = v01 + 1;
                idx.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
            }
        }

        let (lod0, lod1) = simplify_drawcall_lods(
            &pos,
            Some(&norm),
            Some(&uv0),
            None,
            &idx,
            160.0,
        );

        assert!(lod0.len() < idx.len(), "LOD0 should still simplify flat interior strips");
        assert!(lod1.len() < idx.len(), "LOD1 should still simplify flat interior strips");

        assert!(lod1.is_empty(), "Single-LOD mode omits duplicate LOD1 index buffer");
        for (label, lod) in [("lod0", &lod0)] {
            for tri in lod.chunks_exact(3) {
                let cy = (pos[tri[0] as usize][1]
                    + pos[tri[1] as usize][1]
                    + pos[tri[2] as usize][1])
                    / 3.0;
                if cy < 75.0 {
                    let max_v = uv0[tri[0] as usize][1]
                        .max(uv0[tri[1] as usize][1])
                        .max(uv0[tri[2] as usize][1]);
                    assert!(
                        max_v <= 0.205,
                        "{label} collapsed coplanar trim-sheet fold! green plaster tri (cy={cy}) samples molding v={max_v}"
                    );
                }
            }
        }
    }

    #[test]
    fn simplify_preserves_open_border_cornice_without_holes() {
        // Thin 120 x 16 in architectural cornice strip with open borders (must never disappear or shrink).
        let cols = 12usize;
        let rows = 2usize;
        let mut pos = Vec::new();
        let mut norm = Vec::new();
        let mut uv0 = Vec::new();
        let mut idx = Vec::new();
        for r in 0..=rows {
            for c in 0..=cols {
                let fx = c as f32 / cols as f32;
                let fy = r as f32 / rows as f32;
                pos.push([fx * 120.0, fy * 16.0, 0.0]);
                norm.push([0.0, 0.0, 1.0]);
                uv0.push([fx * 2.0, fy * 0.25]);
            }
        }
        let stride = (cols + 1) as u32;
        for r in 0..rows as u32 {
            for c in 0..cols as u32 {
                let v00 = r * stride + c;
                let v10 = v00 + 1;
                let v01 = v00 + stride;
                let v11 = v01 + 1;
                idx.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
            }
        }

        let (lod0, lod1) = simplify_drawcall_lods(
            &pos,
            Some(&norm),
            Some(&uv0),
            None,
            &idx,
            120.0,
        );

        assert!(lod1.is_empty(), "Single-LOD mode omits duplicate LOD1 index buffer");
        for (label, lod) in [("lod0", &lod0)] {
            assert!(!lod.is_empty(), "{label} dropped architectural cornice strip!");
            let area = mesh_area(&pos, lod);
            assert!(
                (area - 1920.0).abs() < 1.0,
                "{label} cornice area shrank (hole detected): got {area}, expected 1920"
            );
            let (bmin, bmax) = mesh_bounds(&pos, lod);
            assert!(bmin[0].abs() < 1e-3 && (bmax[0] - 120.0).abs() < 1e-3);
            assert!(bmin[1].abs() < 1e-3 && (bmax[1] - 16.0).abs() < 1e-3);
        }
    }

    fn max_uv_density(positions: &[[f32; 3]], uvs: &[[f32; 2]], indices: &[u32], min_edge_in: f32) -> f32 {
        let mut max_d = 0.0f32;
        for tri in indices.chunks_exact(3) {
            for (i, j) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let pa = positions[i as usize];
                let pb = positions[j as usize];
                let dx = pa[0] - pb[0];
                let dy = pa[1] - pb[1];
                let dz = pa[2] - pb[2];
                let plen = (dx * dx + dy * dy + dz * dz).sqrt();
                if plen < min_edge_in {
                    continue;
                }
                let ua = uvs[i as usize];
                let ub = uvs[j as usize];
                let du = ua[0] - ub[0];
                let dv = ua[1] - ub[1];
                let ulen = (du * du + dv * dv).sqrt();
                max_d = max_d.max(ulen / plen);
            }
        }
        max_d
    }

    struct UnionFind(Vec<u32>);
    impl UnionFind {
        fn new(n: usize) -> Self {
            Self((0..n as u32).collect())
        }
        fn find(&mut self, mut x: u32) -> u32 {
            while self.0[x as usize] != x {
                let p = self.0[x as usize];
                self.0[x as usize] = self.0[p as usize];
                x = p;
            }
            x
        }
        fn union(&mut self, a: u32, b: u32) {
            let ra = self.find(a);
            let rb = self.find(b);
            if ra != rb {
                self.0[ra as usize] = rb;
            }
        }
    }

    #[test]
    fn filter_components_by_extent_keeps_walls_and_drops_distant_clutter() {
        // Merged drawcall containing one 160x80 in building wall + one 18x18 in decorative vent
        // + one 4x4 in micro-bolt (disconnected 3D components in the same drawcall).
        let pos = vec![
            // Wall (160 x 80 in)
            [0.0, 0.0, 0.0],
            [160.0, 0.0, 0.0],
            [160.0, 80.0, 0.0],
            [0.0, 80.0, 0.0],
            // Vent prop (18 x 18 in, offset 500 in away)
            [500.0, 0.0, 0.0],
            [518.0, 0.0, 0.0],
            [518.0, 18.0, 0.0],
            [500.0, 18.0, 0.0],
            // Micro-bolt (4 x 4 in)
            [600.0, 0.0, 0.0],
            [604.0, 0.0, 0.0],
            [604.0, 4.0, 0.0],
        ];
        let idx = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10];
        let (lod0_src, lod1_src) = filter_components_by_extent(&pos, &idx, 10.0, 40.0);
        // LOD0 keeps wall (2 tris) + vent (2 tris), drops micro-bolt (1 tri).
        assert_eq!(lod0_src.len() / 3, 4);
        // LOD1 keeps wall (2 tris), omits distant 18 in vent and 4 in bolt.
        assert_eq!(lod1_src.len() / 3, 2);
        assert!((mesh_area(&pos, &lod1_src) - 12800.0).abs() < 1e-2);
    }

    #[test]
    fn real_midtown_vpk_models_preserve_uv_seams_and_bounds() {
        let Ok((map_path, _pak_path)) = super::super::midtown_vpk_paths() else {
            return; // Deadlock not installed in this environment.
        };
        let Ok(map_vpk) = VpkArchive::open(&map_path) else {
            return;
        };

        // Pick a deterministic sample of real Midtown aggregate/building vmdl_c files,
        // prioritizing multi-material architectural blocks (agg_merge, walls, trims, facades).
        let mut vmdls: Vec<String> = map_vpk
            .list_entries()
            .into_iter()
            .filter(|p| p.ends_with(".vmdl_c"))
            .collect();
        vmdls.sort();
        let sample: Vec<String> = vmdls
            .iter()
            .filter(|p| {
                p.contains("agg_merge")
                    || p.contains("trim")
                    || p.contains("wall")
                    || p.contains("hideout")
                    || p.contains("brown_stone")
            })
            .take(16)
            .cloned()
            .collect();
        assert!(
            !sample.is_empty(),
            "Expected architectural models in dl_midtown.vpk"
        );

        let mut total_orig_tris = 0usize;
        let mut total_lod0_tris = 0usize;
        let mut total_lod1_tris = 0usize;
        let mut checked_drawcalls = 0usize;
        let mut rebased_drawcalls = 0usize;
        let mut alias_drawcalls = 0usize;

        for model_path in &sample {
            let Ok(bytes) = map_vpk.extract_entry(model_path) else {
                continue;
            };
            let Ok(res) = Resource::parse(bytes) else {
                continue;
            };
            let mut meshes = Vec::new();
            for blk_name in ["CTRL", "DATA"] {
                if let Some(blk_bytes) = res.block_bytes(blk_name)
                    && let Ok(kv) = kv3::parse(blk_bytes)
                    && let Some(embs) = kv.get("embedded_meshes").and_then(KvValue::as_array)
                    && !embs.is_empty()
                {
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
                        let Ok(mesh_kv) = kv3::parse(mesh_bytes) else {
                            continue;
                        };
                        let Ok(vbib) = parse_vbib_from_mesh_entry(&res, emb) else {
                            continue;
                        };
                        meshes.push((vbib, mesh_kv));
                    }
                    break;
                }
            }
            for (vbib, mesh_kv) in &meshes {
                let Some(scene_objs) = mesh_kv.get("m_sceneObjects").and_then(KvValue::as_array)
                else {
                    continue;
                };
                for so in scene_objs {
                    let Some(dcs) = so.get("m_drawCalls").and_then(KvValue::as_array) else {
                        continue;
                    };
                    for dc in dcs {
                        let Some(ib_idx) =
                            dc.get("m_indexBuffer").and_then(|v| kv_usize(v, "m_hBuffer"))
                        else {
                            continue;
                        };
                        let Some(ib) = vbib.index_buffers.get(ib_idx) else {
                            continue;
                        };
                        let start_index = kv_usize(dc, "m_nStartIndex").unwrap_or(0);
                        let index_count = kv_usize(dc, "m_nIndexCount").unwrap_or(0);
                        let base_vertex = kv_usize(dc, "m_nBaseVertex").unwrap_or(0);
                        if index_count < 3 {
                            continue;
                        }
                        let mut candidates: Vec<&RawBuffer> = dc
                            .get("m_vertexBuffers")
                            .and_then(KvValue::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| kv_usize(v, "m_hBuffer"))
                                    .filter_map(|i| vbib.vertex_buffers.get(i))
                                    .collect()
                            })
                            .unwrap_or_default();
                        for vb in &vbib.vertex_buffers {
                            if !candidates.iter().any(|c| std::ptr::eq(*c, vb)) {
                                candidates.push(vb);
                            }
                        }
                        let Some((pos_buf, pos_field)) = candidates.iter().copied().find_map(|b| {
                            let f = b.fields.iter().find(|f| f.semantic_name == "POSITION")?;
                            Some((b, f))
                        }) else {
                            continue;
                        };
                        let Some(positions) = read_positions_s2(pos_buf, pos_field) else {
                            continue;
                        };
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
                        let uv_lm =
                            find_attr("TEXCOORD", Some(3)).and_then(|(b, f)| read_uvs(b, f));

                        let mut remap: HashMap<u32, u32> = HashMap::new();
                        let mut c_pos = Vec::new();
                        let mut c_norm = normals.as_ref().map(|_| Vec::new());
                        let mut c_uv0 = uv0.as_ref().map(|_| Vec::new());
                        let mut c_uv_lm = uv_lm.as_ref().map(|_| Vec::new());
                        let mut c_idx = Vec::with_capacity(index_count);
                        let mut ok = true;
                        for k in 0..index_count {
                            let idx_pos = (start_index + k) * ib.element_size;
                            let raw = if ib.element_size == 2 {
                                let Some(b) = ib.data.get(idx_pos..idx_pos + 2) else {
                                    ok = false;
                                    break;
                                };
                                u16::from_le_bytes(b.try_into().unwrap()) as usize
                            } else if ib.element_size == 4 {
                                let Some(b) = ib.data.get(idx_pos..idx_pos + 4) else {
                                    ok = false;
                                    break;
                                };
                                u32::from_le_bytes(b.try_into().unwrap()) as usize
                            } else {
                                ok = false;
                                break;
                            };
                            let v = raw + base_vertex;
                            if v >= vcount {
                                ok = false;
                                break;
                            }
                            let next = remap.len() as u32;
                            let di = *remap.entry(v as u32).or_insert_with(|| {
                                c_pos.push(positions[v]);
                                if let (Some(src), Some(dst)) = (&normals, &mut c_norm) {
                                    dst.push(src[v]);
                                }
                                if let (Some(src), Some(dst)) = (&uv0, &mut c_uv0) {
                                    dst.push(src[v]);
                                }
                                if let (Some(src), Some(dst)) = (&uv_lm, &mut c_uv_lm) {
                                    dst.push(src[v]);
                                }
                                next
                            });
                            c_idx.push(di);
                        }
                        if !ok || c_idx.len() < 3 {
                            continue;
                        }
                        let mut filtered = Vec::with_capacity(c_idx.len());
                        for tri in c_idx.chunks_exact(3) {
                            let a = c_pos[tri[0] as usize];
                            let b = c_pos[tri[1] as usize];
                            let c = c_pos[tri[2] as usize];
                            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                            let cx = ab[1] * ac[2] - ab[2] * ac[1];
                            let cy = ab[2] * ac[0] - ab[0] * ac[2];
                            let cz = ab[0] * ac[1] - ab[1] * ac[0];
                            if cx * cx + cy * cy + cz * cz >= 1.0 {
                                filtered.extend_from_slice(tri);
                            }
                        }
                        if filtered.len() < 3 {
                            continue;
                        }
                        let (orig_min, orig_max) = mesh_bounds(&c_pos, &filtered);
                        let extent = (orig_max[0] - orig_min[0])
                            .max(orig_max[1] - orig_min[1])
                            .max(orig_max[2] - orig_min[2])
                            .max(1.0);

                        // Connected components of UV0+UV1-continuous vertex neighborhoods:
                        // merge ONLY exact coincident vertices whose UV0 and UV1 match (< 0.002),
                        // so two distinct UV islands or lightmap charts remain disjoint components.
                        let mut uf = UnionFind::new(c_pos.len());
                        for tri in filtered.chunks_exact(3) {
                            uf.union(tri[0], tri[1]);
                            uf.union(tri[1], tri[2]);
                        }
                        {
                            let mut pos_buckets: HashMap<(i32, i32, i32), Vec<u32>> =
                                HashMap::with_capacity(c_pos.len());
                            for (vi, &p) in c_pos.iter().enumerate() {
                                let key = (
                                    (p[0] * 100.0).round() as i32,
                                    (p[1] * 100.0).round() as i32,
                                    (p[2] * 100.0).round() as i32,
                                );
                                let bucket = pos_buckets.entry(key).or_default();
                                for &oi in bucket.iter() {
                                    let o = oi as usize;
                                    let uv_ok = c_uv0.as_ref().is_none_or(|u| {
                                        (u[vi][0] - u[o][0])
                                            .abs()
                                            .max((u[vi][1] - u[o][1]).abs())
                                            <= 0.002
                                    });
                                    let lm_ok = c_uv_lm.as_ref().is_none_or(|lm| {
                                        (lm[vi][0] - lm[o][0])
                                            .abs()
                                            .max((lm[vi][1] - lm[o][1]).abs())
                                            <= 0.002
                                    });
                                    if uv_ok && lm_ok {
                                        uf.union(vi as u32, oi);
                                    }
                                }
                                bucket.push(vi as u32);
                            }
                        }
                        let orig_uv0_dens = c_uv0
                            .as_ref()
                            .map_or(0.0f32, |u| max_uv_density(&c_pos, u, &filtered, 1.0));
                        let orig_lm_dens = c_uv_lm
                            .as_ref()
                            .map_or(0.0f32, |u| max_uv_density(&c_pos, u, &filtered, 1.0));
                        let (lod0_src, lod1_src) = filter_components_by_extent(
                            &c_pos,
                            &filtered,
                            MIN_LOD0_EXTENT_IN,
                            40.0,
                        );

                        let (lod0, lod1) = simplify_drawcall_lods(
                            &c_pos,
                            c_norm.as_deref(),
                            c_uv0.as_deref(),
                            c_uv_lm.as_deref(),
                            &filtered,
                            extent,
                        );

                        checked_drawcalls += 1;
                        total_orig_tris += filtered.len() / 3;
                        total_lod0_tris += lod0.len() / 3;
                        total_lod1_tris += lod1.len() / 3;

                        if lod0_src.len() >= 3 {
                            assert!(!lod0.is_empty(), "{model_path}: empty LOD0");
                        }

                        let mut rebased = c_uv0.clone();
                        if let Some(uvs) = &mut rebased {
                            rebase_uv0_islands(uvs, [&lod0, &lod1]);
                            rebased_drawcalls += usize::from(!lod0.is_empty());
                        }
                        // The packed single-LOD path aliases empty LOD1 spans to LOD0.
                        let (far_src, far) = if lod1.is_empty() {
                            alias_drawcalls += usize::from(!lod0.is_empty());
                            (&lod0_src, &lod0)
                        } else {
                            (&lod1_src, &lod1)
                        };
                        for (label, src, lod, max_aabb_drift, min_area_ratio) in [
                            ("lod0", &lod0_src, &lod0, 4.5f32, 0.90f32),
                            ("lod1", far_src, far, 4.5f32, 0.90f32),
                        ] {
                            if lod.is_empty() || src.len() < 3 {
                                continue;
                            }
                            let src_area = mesh_area(&c_pos, src);
                            let lod_area = mesh_area(&c_pos, lod);
                            if src_area > 500.0 {
                                let ratio = lod_area / src_area;
                                assert!(
                                    ratio >= min_area_ratio && ratio <= 1.05,
                                    "{model_path} {label}: surface area hole/bloat! ratio={ratio:.4} (orig={src_area:.1}, got={lod_area:.1})"
                                );
                            }
                            let (src_min, src_max) = mesh_bounds(&c_pos, src);
                            let (bmin, bmax) = mesh_bounds(&c_pos, lod);
                            for k in 0..3 {
                                assert!(
                                    (bmin[k] - src_min[k]).abs() <= max_aabb_drift
                                        && (bmax[k] - src_max[k]).abs() <= max_aabb_drift,
                                    "{model_path} {label}: AABB collapsed on axis {k}: orig=[{:.1}, {:.1}] got=[{:.1}, {:.1}]",
                                    src_min[k],
                                    src_max[k],
                                    bmin[k],
                                    bmax[k]
                                );
                            }
                            for tri in lod.chunks_exact(3) {
                                let ra = uf.find(tri[0]);
                                let rb = uf.find(tri[1]);
                                let rc = uf.find(tri[2]);
                                assert!(
                                    ra == rb && rb == rc,
                                    "{model_path} {label}: triangle bridged disjoint UV/topology islands ({ra}, {rb}, {rc})!"
                                );
                            }
                            if let (Some(original), Some(u)) = (&c_uv0, &rebased) {
                                for tri in lod.chunks_exact(3) {
                                    for axis in 0..2 {
                                        let first = tri[0] as usize;
                                        let shift = (original[first][axis] - u[first][axis]).round();
                                        for &index in tri {
                                            let i = index as usize;
                                            assert_eq!(
                                                u[i][axis], original[i][axis] - shift,
                                                "{model_path} {label}: inconsistent UV0 tile offset on {tri:?} axis={axis}"
                                            );
                                        }
                                    }
                                }
                                for uv in [original, u] {
                                    let d = max_uv_density(&c_pos, uv, lod, 6.0);
                                    assert!(
                                        d <= orig_uv0_dens * 1.6 + 0.02,
                                        "{model_path} {label}: UV0 density stretched! got={d:.4} orig={orig_uv0_dens:.4}"
                                    );
                                }
                            }
                            if let Some(lm) = &c_uv_lm {
                                let d = max_uv_density(&c_pos, lm, lod, 6.0);
                                assert!(
                                    d <= orig_lm_dens * 1.6 + 0.005,
                                    "{model_path} {label}: lightmap UV1 density stretched! got={d:.4} orig={orig_lm_dens:.4}"
                                );
                            }
                        }
                    }
                }
            }
        }

        assert!(checked_drawcalls > 20, "Expected to audit >20 real drawcalls");
        assert!(rebased_drawcalls > 0, "No retained UV0 drawcalls");
        eprintln!("Midtown UV0 drawcalls={rebased_drawcalls}, LOD1 aliases={alias_drawcalls}");
        eprintln!(
            "Midtown VPK audit ({checked_drawcalls} drawcalls across {} models): orig={total_orig_tris} tris -> lod0={total_lod0_tris} ({:.1}%) -> lod1={total_lod1_tris} ({:.1}%)",
            sample.len(),
            100.0 * total_lod0_tris as f64 / total_orig_tris.max(1) as f64,
            100.0 * total_lod1_tris as f64 / total_orig_tris.max(1) as f64,
        );
    }
}
