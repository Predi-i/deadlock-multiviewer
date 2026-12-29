#![allow(dead_code)]
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"DMVS";
const VERSION: u32 = 1;
const QUERY_EPSILON: f32 = 1.0 / 32.0;
const LARGE_BOX_EXTENT: f32 = 1024.0;
const SUB_GRID_LEVEL_1: [usize; 8] = [0, 2, 8, 10, 32, 34, 40, 42];
const SUB_GRID_LEVEL_2: [usize; 8] = [0, 1, 4, 5, 16, 17, 20, 21];

#[derive(Clone, Copy)]
pub struct VisNode {
    pub first: u32,
    pub second: u32,
}

impl VisNode {
    pub fn is_leaf(self) -> bool {
        (self.first & 1) != 0
    }
    pub fn offset(self) -> usize {
        (self.first >> 1) as usize
    }
    pub fn region_count(self) -> usize {
        (self.second & 0xff) as usize
    }
    pub fn enclosed_list_index(self) -> usize {
        (self.second >> 8) as usize
    }
    pub fn is_enclosed_cluster(self) -> bool {
        (self.second >> 8) != 0x00ff_ffff
    }
}

#[derive(Clone, Copy)]
pub struct VisRegion {
    pub value: u64,
}

impl VisRegion {
    pub fn cluster_id(self) -> usize {
        (self.value & 0x7fff) as usize
    }
    pub fn mask_index(self) -> usize {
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

pub fn create_axis_masks(stride: usize) -> [u64; 16] {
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

pub fn scene_to_source(p: [f32; 3]) -> [f32; 3] {
    [p[0] * 100.0, -p[2] * 100.0, p[1] * 100.0]
}

pub fn scene_aabb_to_source(min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let a = scene_to_source(min);
    let b = scene_to_source(max);
    (
        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
    )
}

fn compute_spatial_mask(point: [f32; 3], min: [f32; 3], max: [f32; 3]) -> u64 {
    let mut oct1 = 0usize;
    let mut mid1 = [0.0f32; 3];
    for a in 0..3 {
        mid1[a] = (min[a] + max[a]) * 0.5;
        if mid1[a] < point[a] {
            oct1 |= 1 << a;
        }
    }
    let mut oct2 = 0usize;
    for a in 0..3 {
        let lo = if (oct1 & (1 << a)) != 0 { mid1[a] } else { min[a] };
        let hi = if (oct1 & (1 << a)) != 0 { max[a] } else { mid1[a] };
        if (lo + hi) * 0.5 < point[a] {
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

impl VoxelVisibility {
    pub fn from_parts(
        base_cluster_count: usize,
        pvs_bytes_per_cluster: usize,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        grid_size: f32,
        nodes: Vec<VisNode>,
        regions: Vec<VisRegion>,
        enclosed_cluster_list: Vec<(usize, usize)>,
        enclosed_clusters: Vec<u16>,
        masks: Vec<u64>,
        vis_blocks: Vec<u8>,
    ) -> Self {
        Self {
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
        }
    }

    pub fn bitfield_words(&self) -> usize {
        self.base_cluster_count.max(1).div_ceil(32)
    }

    pub fn fill_pvs_words(&self, source_point: [f32; 3], out_words: &mut [u32]) -> bool {
        if self.nodes.is_empty() || self.pvs_bytes_per_cluster == 0 {
            return false;
        }
        let mut min = self.min_bounds;
        let mut max = self.max_bounds;
        let Some(leaf_idx) = self.find_leaf(source_point, &mut min, &mut max) else {
            return false;
        };
        let node = self.nodes[leaf_idx];
        if node.region_count() == 0 {
            return false;
        }
        let spatial_mask = compute_spatial_mask(source_point, min, max);
        let region_end = (node.offset() + node.region_count()).min(self.regions.len());
        let word_count = self.pvs_bytes_per_cluster.div_ceil(4).min(out_words.len());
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
                for (w_idx, dst) in out_words[..word_count].iter_mut().enumerate() {
                    let b = w_idx * 4;
                    let mut word = 0u32;
                    for k in 0..4 {
                        if let Some(&v) = row.get(b + k) {
                            word |= (v as u32) << (k * 8);
                        }
                    }
                    *dst = word;
                }
                for dst in &mut out_words[word_count..] {
                    *dst = 0;
                }
                found = true;
            } else {
                for (w_idx, dst) in out_words[..word_count].iter_mut().enumerate() {
                    let b = w_idx * 4;
                    let mut word = 0u32;
                    for k in 0..4 {
                        if let Some(&v) = row.get(b + k) {
                            word |= (v as u32) << (k * 8);
                        }
                    }
                    *dst |= word;
                }
            }
        }
        found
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
        for octant in 0..8 {
            let x_ok = if (octant & 1) == 0 { low[0] } else { high[0] };
            let y_ok = if (octant & 2) == 0 { low[1] } else { high[1] };
            let z_ok = if (octant & 4) == 0 { low[2] } else { high[2] };
            if !(x_ok && y_ok && z_ok) {
                continue;
            }
            let cmin = [
                if (octant & 1) == 0 { node_min[0] } else { mid[0] },
                if (octant & 2) == 0 { node_min[1] } else { mid[1] },
                if (octant & 4) == 0 { node_min[2] } else { mid[2] },
            ];
            let cmax = [
                if (octant & 1) == 0 { mid[0] } else { node_max[0] },
                if (octant & 2) == 0 { mid[1] } else { node_max[1] },
                if (octant & 4) == 0 { mid[2] } else { node_max[2] },
            ];
            self.visit_box(child_base + octant, cmin, cmax, qmin, qmax, bits, use_enclosed);
        }
    }

    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(self.base_cluster_count as u32).to_le_bytes())?;
        w.write_all(&(self.pvs_bytes_per_cluster as u32).to_le_bytes())?;
        for f in self.min_bounds {
            w.write_all(&f.to_le_bytes())?;
        }
        for f in self.max_bounds {
            w.write_all(&f.to_le_bytes())?;
        }
        w.write_all(&self.grid_size.to_le_bytes())?;
        w.write_all(&(self.nodes.len() as u32).to_le_bytes())?;
        w.write_all(&(self.regions.len() as u32).to_le_bytes())?;
        w.write_all(&(self.enclosed_cluster_list.len() as u32).to_le_bytes())?;
        w.write_all(&(self.enclosed_clusters.len() as u32).to_le_bytes())?;
        w.write_all(&(self.masks.len() as u32).to_le_bytes())?;
        w.write_all(&(self.vis_blocks.len() as u32).to_le_bytes())?;
        for n in &self.nodes {
            w.write_all(&n.first.to_le_bytes())?;
            w.write_all(&n.second.to_le_bytes())?;
        }
        for r in &self.regions {
            w.write_all(&r.value.to_le_bytes())?;
        }
        for &(a, b) in &self.enclosed_cluster_list {
            w.write_all(&(a as u32).to_le_bytes())?;
            w.write_all(&(b as u32).to_le_bytes())?;
        }
        for &c in &self.enclosed_clusters {
            w.write_all(&c.to_le_bytes())?;
        }
        for &m in &self.masks {
            w.write_all(&m.to_le_bytes())?;
        }
        w.write_all(&self.vis_blocks)?;
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let mut hdr = [0u8; 68];
        r.read_exact(&mut hdr)?;
        if &hdr[0..4] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid vis magic"));
        }
        let ver = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        if ver != VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Unsupported vis version"));
        }
        let rd_u32 = |o: usize| u32::from_le_bytes(hdr[o..o + 4].try_into().unwrap());
        let rd_f32 = |o: usize| f32::from_le_bytes(hdr[o..o + 4].try_into().unwrap());
        let base_cluster_count = rd_u32(8) as usize;
        let pvs_bytes_per_cluster = rd_u32(12) as usize;
        let min_bounds = [rd_f32(16), rd_f32(20), rd_f32(24)];
        let max_bounds = [rd_f32(28), rd_f32(32), rd_f32(36)];
        let grid_size = rd_f32(40);
        let node_cnt = rd_u32(44) as usize;
        let region_cnt = rd_u32(48) as usize;
        let ecl_cnt = rd_u32(52) as usize;
        let ec_cnt = rd_u32(56) as usize;
        let mask_cnt = rd_u32(60) as usize;
        let vb_cnt = rd_u32(64) as usize;

        let mut buf = vec![0u8; node_cnt * 8];
        r.read_exact(&mut buf)?;
        let nodes = buf
            .chunks_exact(8)
            .map(|c| VisNode {
                first: u32::from_le_bytes(c[0..4].try_into().unwrap()),
                second: u32::from_le_bytes(c[4..8].try_into().unwrap()),
            })
            .collect();

        let mut buf = vec![0u8; region_cnt * 8];
        r.read_exact(&mut buf)?;
        let regions = buf
            .chunks_exact(8)
            .map(|c| VisRegion {
                value: u64::from_le_bytes(c.try_into().unwrap()),
            })
            .collect();

        let mut buf = vec![0u8; ecl_cnt * 8];
        r.read_exact(&mut buf)?;
        let enclosed_cluster_list = buf
            .chunks_exact(8)
            .map(|c| {
                (
                    u32::from_le_bytes(c[0..4].try_into().unwrap()) as usize,
                    u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize,
                )
            })
            .collect();

        let mut buf = vec![0u8; ec_cnt * 2];
        r.read_exact(&mut buf)?;
        let enclosed_clusters = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()))
            .collect();

        let mut buf = vec![0u8; mask_cnt * 8];
        r.read_exact(&mut buf)?;
        let masks = buf
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();

        let mut vis_blocks = vec![0u8; vb_cnt];
        r.read_exact(&mut vis_blocks)?;

        Ok(Self::from_parts(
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
        ))
    }
}
