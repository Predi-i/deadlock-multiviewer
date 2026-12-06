use anyhow::{Context, Result, bail};
use source2_model::kv3::{self, KvValue};
use source2_model::vpk_extract::VpkArchive;
use source2_model::Resource;
use std::collections::HashMap;
use std::path::Path;

const QUERY_EPSILON: f32 = 1.0 / 32.0;
const LARGE_BOX_EXTENT: f32 = 1024.0;
const SUB_GRID_LEVEL_1: [usize; 8] = [0, 2, 8, 10, 32, 34, 40, 42];
const SUB_GRID_LEVEL_2: [usize; 8] = [0, 1, 4, 5, 16, 17, 20, 21];

#[derive(Clone, Copy)]
pub struct VisNode {
    first: u32,
    second: u32,
}

impl VisNode {
    fn is_leaf(self) -> bool {
        (self.first & 1) != 0
    }
    fn offset(self) -> usize {
        (self.first >> 1) as usize
    }
    fn region_count(self) -> usize {
        (self.second & 0xff) as usize
    }
    fn enclosed_list_index(self) -> usize {
        (self.second >> 8) as usize
    }
    fn is_enclosed_cluster(self) -> bool {
        (self.second >> 8) != 0x00ff_ffff
    }
}

#[derive(Clone, Copy)]
pub struct VisRegion {
    value: u64,
}

impl VisRegion {
    fn cluster_id(self) -> usize {
        (self.value & 0x7fff) as usize
    }
    fn mask_index(self) -> usize {
        (self.value >> 40) as usize
    }
}

pub struct VoxelVisibility {
    pub base_cluster_count: usize,
    pub pvs_bytes_per_cluster: usize,
    pub min_bounds: [f32; 3],
    pub max_bounds: [f32; 3],
    pub grid_size: f32,
    pub nodes: Vec<VisNode>,
    pub regions: Vec<VisRegion>,
    pub enclosed_cluster_list: Vec<(usize, usize)>,
    pub enclosed_clusters: Vec<u16>,
    pub masks: Vec<u64>,
    pub vis_blocks: Vec<u8>,
    spatial_mask_x: [u64; 16],
    spatial_mask_y: [u64; 16],
    spatial_mask_z: [u64; 16],
}

fn kv_num(v: &KvValue) -> Option<f64> {
    match v {
        KvValue::Float(f) => Some(*f),
        KvValue::Int(i) => Some(*i as f64),
        KvValue::UInt(u) => Some(*u as f64),
        _ => None,
    }
}

fn kv_vec3(v: &KvValue, key: &str) -> Result<[f32; 3]> {
    let arr = v
        .get(key)
        .and_then(KvValue::as_array)
        .with_context(|| format!("Missing {key}"))?;
    anyhow::ensure!(arr.len() >= 3, "{key} length < 3");
    Ok([
        kv_num(&arr[0]).context("x")? as f32,
        kv_num(&arr[1]).context("y")? as f32,
        kv_num(&arr[2]).context("z")? as f32,
    ])
}

fn block_range(data: &KvValue, name: &str) -> Result<(usize, usize)> {
    let blk = data.get(name).with_context(|| format!("Missing {name}"))?;
    let offset = blk
        .get("m_nOffset")
        .and_then(KvValue::as_u64)
        .with_context(|| format!("Missing {name}.m_nOffset"))? as usize;
    let count = blk
        .get("m_nElementCount")
        .and_then(KvValue::as_u64)
        .with_context(|| format!("Missing {name}.m_nElementCount"))? as usize;
    Ok((offset, count))
}

fn create_axis_masks(stride: usize) -> [u64; 16] {
    let mut masks = [0u64; 16];
    let unit = (1u64 << stride) - 1;
    for (cells, slot) in masks.iter_mut().enumerate() {
        let mut mask = 0u64;
        for cell in 0..4 {
            if (cells & (1 << cell)) != 0 {
                mask |= unit << (cell * stride);
            }
        }
        let mut shift = stride * 4;
        while shift < 64 {
            mask |= mask << shift;
            shift *= 2;
        }
        *slot = mask;
    }
    masks
}

impl VoxelVisibility {
    pub fn parse_from_vpk(vpk_path: &Path) -> Result<Self> {
        let archive = VpkArchive::open(vpk_path)?;
        let bytes = archive
            .extract_entry("maps/dl_midtown/world_visibility.vvis_c")
            .context("Extracting world_visibility.vvis_c")?;
        let res = Resource::parse(bytes)?;
        let data_bytes = res.block_bytes("DATA").context("Missing DATA block")?;
        let data = kv3::parse(data_bytes)?;
        if data.get("m_clusters").is_some() {
            bail!("Legacy RegionBoxVoxelVisibility format is not expected for Midtown");
        }
        let vxvs = res.block_bytes("VXVS").context("Missing VXVS block")?;
        let base_cluster_count = data
            .get("m_nBaseClusterCount")
            .and_then(KvValue::as_u64)
            .context("m_nBaseClusterCount")? as usize;
        let pvs_bytes_per_cluster = data
            .get("m_nPVSBytesPerCluster")
            .and_then(KvValue::as_u64)
            .context("m_nPVSBytesPerCluster")? as usize;
        let min_bounds = kv_vec3(&data, "m_vMinBounds")?;
        let max_bounds = kv_vec3(&data, "m_vMaxBounds")?;
        let grid_size = data
            .get("m_flGridSize")
            .and_then(kv_num)
            .context("m_flGridSize")? as f32;

        let (off, cnt) = block_range(&data, "m_NodeBlock")?;
        let nodes = vxvs[off..off + cnt * 8]
            .chunks_exact(8)
            .map(|c| VisNode {
                first: u32::from_le_bytes(c[0..4].try_into().unwrap()),
                second: u32::from_le_bytes(c[4..8].try_into().unwrap()),
            })
            .collect();

        let (off, cnt) = block_range(&data, "m_RegionBlock")?;
        let regions = vxvs[off..off + cnt * 8]
            .chunks_exact(8)
            .map(|c| VisRegion {
                value: u64::from_le_bytes(c.try_into().unwrap()),
            })
            .collect();

        let (off, cnt) = block_range(&data, "m_EnclosedClusterListBlock")?;
        let enclosed_cluster_list = vxvs[off..off + cnt * 8]
            .chunks_exact(8)
            .map(|c| {
                (
                    i32::from_le_bytes(c[0..4].try_into().unwrap()) as usize,
                    i32::from_le_bytes(c[4..8].try_into().unwrap()) as usize,
                )
            })
            .collect();

        let (off, cnt) = block_range(&data, "m_EnclosedClustersBlock")?;
        let enclosed_clusters = vxvs[off..off + cnt * 2]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()))
            .collect();

        let (off, cnt) = block_range(&data, "m_MasksBlock")?;
        let masks = vxvs[off..off + cnt * 8]
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();

        let (off, cnt) = block_range(&data, "m_nVisBlocks")?;
        let vis_blocks = vxvs[off..off + cnt].to_vec();

        Ok(Self {
            base_cluster_count,
            pvs_bytes_per_cluster,
            min_bounds,
            max_bounds,
            grid_size,
            nodes,
            regions,
            enclosed_cluster_list,
            enclosed_clusters,
            masks,
            vis_blocks,
            spatial_mask_x: create_axis_masks(1),
            spatial_mask_y: create_axis_masks(4),
            spatial_mask_z: create_axis_masks(16),
        })
    }

    pub fn bitfield_words(&self) -> usize {
        self.base_cluster_count.max(1).div_ceil(32)
    }

    pub fn get_pvs_for_point(&self, point: [f32; 3]) -> Option<Vec<u8>> {
        if self.nodes.is_empty() || self.pvs_bytes_per_cluster == 0 {
            return None;
        }
        let mut min = self.min_bounds;
        let mut max = self.max_bounds;
        let leaf_idx = self.find_leaf(point, &mut min, &mut max)?;
        let node = self.nodes[leaf_idx];
        if node.region_count() == 0 {
            return None;
        }
        let spatial_mask = compute_spatial_mask(point, min, max);
        let region_end = (node.offset() + node.region_count()).min(self.regions.len());
        let mut pvs = vec![0u8; self.pvs_bytes_per_cluster];
        let mut found = false;
        for &region in &self.regions[node.offset()..region_end] {
            if (spatial_mask & self.masks[region.mask_index()]) == 0
                || region.cluster_id() >= self.base_cluster_count
            {
                continue;
            }
            let start = region.cluster_id() * self.pvs_bytes_per_cluster;
            let row = &self.vis_blocks[start..start + self.pvs_bytes_per_cluster];
            if !found {
                pvs.copy_from_slice(row);
                found = true;
            } else {
                for (dst, &src) in pvs.iter_mut().zip(row) {
                    *dst |= src;
                }
            }
        }
        found.then_some(pvs)
    }

    fn find_leaf(
        &self,
        point: [f32; 3],
        min: &mut [f32; 3],
        max: &mut [f32; 3],
    ) -> Option<usize> {
        for a in 0..3 {
            if point[a] < min[a] || point[a] > max[a] {
                return None;
            }
        }
        let mut idx = 0usize;
        loop {
            let node = self.nodes.get(idx)?;
            if node.is_leaf() {
                return Some(idx);
            }
            let child_base = node.offset();
            let mut octant = 0usize;
            for a in 0..3 {
                let mid = (min[a] + max[a]) * 0.5;
                if mid < point[a] {
                    octant |= 1 << a;
                    min[a] = mid;
                } else {
                    max[a] = mid;
                }
            }
            idx = child_base + octant;
        }
    }

    pub fn get_clusters_for_box(&self, min: [f32; 3], max: [f32; 3], bits: &mut [u32]) {
        bits.fill(0);
        if self.nodes.is_empty() {
            bits[0] = 1;
            return;
        }
        let qmin = [
            min[0].min(max[0]) - QUERY_EPSILON,
            min[1].min(max[1]) - QUERY_EPSILON,
            min[2].min(max[2]) - QUERY_EPSILON,
        ];
        let qmax = [
            min[0].max(max[0]) + QUERY_EPSILON,
            min[1].max(max[1]) + QUERY_EPSILON,
            min[2].max(max[2]) + QUERY_EPSILON,
        ];
        if (0..3).all(|a| qmin[a] <= self.min_bounds[a] && qmax[a] >= self.max_bounds[a]) {
            bits[0] = 1;
            return;
        }
        let large_axes = (0..3)
            .filter(|&a| qmax[a] - qmin[a] >= LARGE_BOX_EXTENT)
            .count();
        self.visit_box(
            0,
            self.min_bounds,
            self.max_bounds,
            qmin,
            qmax,
            bits,
            large_axes > 1,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_box(
        &self,
        node_idx: usize,
        node_min: [f32; 3],
        node_max: [f32; 3],
        qmin: [f32; 3],
        qmax: [f32; 3],
        bits: &mut [u32],
        use_enclosed: bool,
    ) {
        let Some(&node) = self.nodes.get(node_idx) else {
            return;
        };
        let capacity = bits.len() * 32;
        if use_enclosed && node.is_enclosed_cluster() {
            let (offset, count) = self.enclosed_cluster_list[node.enclosed_list_index()];
            for &cid in &self.enclosed_clusters[offset..offset + count] {
                let c = cid as usize;
                if c < capacity {
                    bits[c >> 5] |= 1u32 << (c & 31);
                }
            }
            return;
        }
        if node.is_leaf() {
            let cell_size = (node_max[0] - node_min[0]) * 0.25;
            if cell_size <= 0.0 {
                return;
            }
            let mask = self.spatial_mask_x[overlapped_cells(qmin[0], qmax[0], node_min[0], cell_size)]
                & self.spatial_mask_y[overlapped_cells(qmin[1], qmax[1], node_min[1], cell_size)]
                & self.spatial_mask_z[overlapped_cells(qmin[2], qmax[2], node_min[2], cell_size)];
            if mask == 0 {
                return;
            }
            let end = (node.offset() + node.region_count()).min(self.regions.len());
            for &region in &self.regions[node.offset()..end] {
                if (mask & self.masks[region.mask_index()]) == 0 {
                    continue;
                }
                let c = region.cluster_id();
                if c < capacity {
                    bits[c >> 5] |= 1u32 << (c & 31);
                }
            }
            return;
        }
        let child_base = node.offset();
        let mid = [
            (node_min[0] + node_max[0]) * 0.5,
            (node_min[1] + node_max[1]) * 0.5,
            (node_min[2] + node_max[2]) * 0.5,
        ];
        let low = [
            node_min[0] <= qmax[0] && qmin[0] <= mid[0],
            node_min[1] <= qmax[1] && qmin[1] <= mid[1],
            node_min[2] <= qmax[2] && qmin[2] <= mid[2],
        ];
        let high = [
            qmin[0] <= node_max[0] && mid[0] <= qmax[0],
            qmin[1] <= node_max[1] && mid[1] <= qmax[1],
            qmin[2] <= node_max[2] && mid[2] <= qmax[2],
        ];
        for octant in 0..8usize {
            if !((octant & 1) != 0 && high[0] || (octant & 1) == 0 && low[0]) {
                continue;
            }
            if !((octant & 2) != 0 && high[1] || (octant & 2) == 0 && low[1]) {
                continue;
            }
            if !((octant & 4) != 0 && high[2] || (octant & 4) == 0 && low[2]) {
                continue;
            }
            let mut cmin = node_min;
            let mut cmax = node_max;
            for a in 0..3 {
                if (octant & (1 << a)) != 0 {
                    cmin[a] = mid[a];
                } else {
                    cmax[a] = mid[a];
                }
            }
            self.visit_box(child_base + octant, cmin, cmax, qmin, qmax, bits, use_enclosed);
        }
    }
}

fn compute_spatial_mask(point: [f32; 3], mut min: [f32; 3], mut max: [f32; 3]) -> u64 {
    let mut oct1 = 0usize;
    for a in 0..3 {
        let mid = (min[a] + max[a]) * 0.5;
        if mid < point[a] {
            oct1 |= 1 << a;
            min[a] = mid;
        } else {
            max[a] = mid;
        }
    }
    let mut oct2 = 0usize;
    for a in 0..3 {
        let mid = (min[a] + max[a]) * 0.5;
        if mid < point[a] {
            oct2 |= 1 << a;
        }
    }
    1u64 << (SUB_GRID_LEVEL_1[oct1] + SUB_GRID_LEVEL_2[oct2])
}

fn overlapped_cells(box_min: f32, box_max: f32, leaf_min: f32, cell_size: f32) -> usize {
    let mut cells = 0usize;
    for cell in 0..4 {
        let low = leaf_min + cell_size * cell as f32;
        if low < box_max && box_min < low + cell_size {
            cells |= 1 << cell;
        }
    }
    cells
}

fn scene_to_source(p: [f32; 3]) -> [f32; 3] {
    [p[0] * 100.0, -p[2] * 100.0, p[1] * 100.0]
}

fn scene_aabb_to_source(min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let a = scene_to_source(min);
    let b = scene_to_source(max);
    (
        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
    )
}

fn pvs_intersects(pvs: &[u8], cluster_bits: &[u32]) -> bool {
    for (word_idx, &word) in cluster_bits.iter().enumerate() {
        if word == 0 {
            continue;
        }
        let byte_base = word_idx * 4;
        let mut pvs_word = 0u32;
        for b in 0..4 {
            if let Some(&val) = pvs.get(byte_base + b) {
                pvs_word |= (val as u32) << (b * 8);
            }
        }
        if (pvs_word & word) != 0 {
            return true;
        }
    }
    false
}

fn dist_sq_point_aabb(p: [f32; 3], min: [f32; 3], max: [f32; 3]) -> f32 {
    let mut d2 = 0.0f32;
    for a in 0..3 {
        let v = p[a];
        if v < min[a] {
            d2 += (min[a] - v) * (min[a] - v);
        } else if v > max[a] {
            d2 += (v - max[a]) * (v - max[a]);
        }
    }
    d2
}

pub fn run_audit(args: &[String]) -> Result<()> {
    let [vpk_path, preview_gltf_path] = args else {
        bail!("Usage: audit-vis <dl_midtown.vpk> <preview.gltf>");
    };
    let vis = VoxelVisibility::parse_from_vpk(Path::new(vpk_path))?;
    println!(
        "VXVS: clusters={}, pvs_bytes={}, bounds={:?}..{:?}, grid={}, nodes={}, regions={}, masks={}",
        vis.base_cluster_count,
        vis.pvs_bytes_per_cluster,
        vis.min_bounds,
        vis.max_bounds,
        vis.grid_size,
        vis.nodes.len(),
        vis.regions.len(),
        vis.masks.len()
    );

    let gltf_bytes = std::fs::read(preview_gltf_path)?;
    let doc: serde_json::Value = serde_json::from_slice(&gltf_bytes)?;
    let bin_path = Path::new(preview_gltf_path).with_file_name(
        doc["buffers"][0]["uri"]
            .as_str()
            .context("Missing buffer uri")?,
    );
    let bin = std::fs::read(&bin_path)?;

    let accessors = doc["accessors"].as_array().context("accessors")?;
    let views = doc["bufferViews"].as_array().context("bufferViews")?;
    let meshes = doc["meshes"].as_array().context("meshes")?;

    let words = vis.bitfield_words();
    let mut batch_items = Vec::new();
    let mut cell12_map: HashMap<[i32; 3], ([f32; 3], [f32; 3], usize)> = HashMap::new();
    let mut cell8_map: HashMap<[i32; 3], ([f32; 3], [f32; 3], usize)> = HashMap::new();
    let mut total_tris = 0usize;

    for mesh in meshes {
        for prim in mesh["primitives"].as_array().unwrap() {
            let pos_id = prim["attributes"]["POSITION"].as_u64().unwrap() as usize;
            let idx_id = prim["indices"].as_u64().unwrap() as usize;
            let pos_acc = &accessors[pos_id];
            let idx_acc = &accessors[idx_id];
            let tris = idx_acc["count"].as_u64().unwrap() as usize / 3;
            total_tris += tris;
            let min = [
                pos_acc["min"][0].as_f64().unwrap() as f32,
                pos_acc["min"][1].as_f64().unwrap() as f32,
                pos_acc["min"][2].as_f64().unwrap() as f32,
            ];
            let max = [
                pos_acc["max"][0].as_f64().unwrap() as f32,
                pos_acc["max"][1].as_f64().unwrap() as f32,
                pos_acc["max"][2].as_f64().unwrap() as f32,
            ];
            let (smin, smax) = scene_aabb_to_source(min, max);
            let mut cbits = vec![0u32; words];
            vis.get_clusters_for_box(smin, smax, &mut cbits);
            batch_items.push((min, max, tris, cbits));

            let pos_view = &views[pos_acc["bufferView"].as_u64().unwrap() as usize];
            let pos_off = pos_view["byteOffset"].as_u64().unwrap_or(0) as usize
                + pos_acc["byteOffset"].as_u64().unwrap_or(0) as usize;
            let idx_view = &views[idx_acc["bufferView"].as_u64().unwrap() as usize];
            let idx_off = idx_view["byteOffset"].as_u64().unwrap_or(0) as usize
                + idx_acc["byteOffset"].as_u64().unwrap_or(0) as usize;
            let _idx_cnt = idx_acc["count"].as_u64().unwrap() as usize;
            let u16_idx = idx_acc["componentType"].as_u64().unwrap() == 5123;
            let get_pos = |vi: usize| -> [f32; 3] {
                let o = pos_off + vi * 12;
                [
                    f32::from_le_bytes(bin[o..o + 4].try_into().unwrap()),
                    f32::from_le_bytes(bin[o + 4..o + 8].try_into().unwrap()),
                    f32::from_le_bytes(bin[o + 8..o + 12].try_into().unwrap()),
                ]
            };
            let get_idx = |ii: usize| -> usize {
                if u16_idx {
                    let o = idx_off + ii * 2;
                    u16::from_le_bytes(bin[o..o + 2].try_into().unwrap()) as usize
                } else {
                    let o = idx_off + ii * 4;
                    u32::from_le_bytes(bin[o..o + 4].try_into().unwrap()) as usize
                }
            };
            for t in 0..tris {
                let p0 = get_pos(get_idx(t * 3));
                let p1 = get_pos(get_idx(t * 3 + 1));
                let p2 = get_pos(get_idx(t * 3 + 2));
                let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
                let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
                let cz = (p0[2] + p1[2] + p2[2]) / 3.0;
                let tmin = [
                    p0[0].min(p1[0]).min(p2[0]),
                    p0[1].min(p1[1]).min(p2[1]),
                    p0[2].min(p1[2]).min(p2[2]),
                ];
                let tmax = [
                    p0[0].max(p1[0]).max(p2[0]),
                    p0[1].max(p1[1]).max(p2[1]),
                    p0[2].max(p1[2]).max(p2[2]),
                ];
                for (cell_size, map) in [(12.0f32, &mut cell12_map), (8.0f32, &mut cell8_map)] {
                    let key = [
                        (cx / cell_size).floor() as i32,
                        (cy / cell_size).floor() as i32,
                        (cz / cell_size).floor() as i32,
                    ];
                    map.entry(key)
                        .and_modify(|(bmin, bmax, cnt)| {
                            for a in 0..3 {
                                bmin[a] = bmin[a].min(tmin[a]);
                                bmax[a] = bmax[a].max(tmax[a]);
                            }
                            *cnt += 1;
                        })
                        .or_insert((tmin, tmax, 1));
                }
            }
        }
    }

    let build_clusters = |map: HashMap<[i32; 3], ([f32; 3], [f32; 3], usize)>| {
        map.into_values()
            .map(|(min, max, tris)| {
                let (smin, smax) = scene_aabb_to_source(min, max);
                let mut cbits = vec![0u32; words];
                vis.get_clusters_for_box(smin, smax, &mut cbits);
                (min, max, tris, cbits)
            })
            .collect::<Vec<_>>()
    };
    let c12_items = build_clusters(cell12_map);
    let c8_items = build_clusters(cell8_map);
    println!(
        "Total tris={total_tris} | current batches={} | 12m clusters={} | 8m clusters={}",
        batch_items.len(),
        c12_items.len(),
        c8_items.len()
    );

    // Representative Source positions from Midtown (lanes, tunnels, MidBoss, bases).
    let probes = [
        ("Amber Base", [-1280.0f32, -9800.0, 1400.0]),
        ("Sapphire Base", [1280.0, 10000.0, 1400.0]),
        ("Mid Lane Open", [0.0, -1500.0, 600.0]),
        ("Left Lane Street", [-4200.0, 0.0, 500.0]),
        ("Small Tunnel E", [1068.57, -385.77, -500.0]),
        ("Small Tunnel W", [-1104.69, 382.59, -500.0]),
        ("MidBoss Arena", [0.0, 0.0, -700.0]),
        ("Doorman Underground", [-792.375, 4549.0, -1600.0]),
    ];

    let max_dist_sq = 58.0f32 * 58.0f32;
    for (label, src_pt) in probes {
        let scene_pt = [src_pt[0] * 0.01, src_pt[2] * 0.01, -src_pt[1] * 0.01];
        let pvs = vis.get_pvs_for_point(src_pt);
        let pvs_status = if let Some(ref row) = pvs {
            let set_bits: usize = row.iter().map(|b| b.count_ones() as usize).sum();
            format!("{set_bits}/{} clusters", vis.base_cluster_count)
        } else {
            "NONE (fallback all)".to_string()
        };
        let eval = |items: &[([f32; 3], [f32; 3], usize, Vec<u32>)]| {
            let mut dist_tris = 0usize;
            let mut dist_vis_tris = 0usize;
            let mut dist_cnt = 0usize;
            let mut dist_vis_cnt = 0usize;
            for (min, max, tris, cbits) in items {
                if dist_sq_point_aabb(scene_pt, *min, *max) <= max_dist_sq {
                    dist_cnt += 1;
                    dist_tris += tris;
                    let vis_ok = match &pvs {
                        Some(row) => pvs_intersects(row, cbits),
                        None => true,
                    };
                    if vis_ok {
                        dist_vis_cnt += 1;
                        dist_vis_tris += tris;
                    }
                }
            }
            (dist_cnt, dist_tris, dist_vis_cnt, dist_vis_tris)
        };
        let b = eval(&batch_items);
        let c12 = eval(&c12_items);
        let c8 = eval(&c8_items);
        println!(
            "[{label}] PVS={pvs_status}\n  594-batch: dist58={}/{} tris -> +VIS={}/{} tris ({:.1}%)\n  12m-clust: dist58={}/{} tris -> +VIS={}/{} tris ({:.1}%)\n  8m-clust : dist58={}/{} tris -> +VIS={}/{} tris ({:.1}%)",
            b.0, b.1, b.2, b.3, 100.0 * b.3 as f64 / b.1.max(1) as f64,
            c12.0, c12.1, c12.2, c12.3, 100.0 * c12.3 as f64 / c12.1.max(1) as f64,
            c8.0, c8.1, c8.2, c8.3, 100.0 * c8.3 as f64 / c8.1.max(1) as f64,
        );
    }
    Ok(())
}
