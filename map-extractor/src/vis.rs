use anyhow::{Context, Result, bail};
use source2_model::kv3::{self, KvValue};
use source2_model::vpk_extract::VpkArchive;
use source2_model::Resource;
use std::collections::HashMap;
use std::path::Path;

pub use crate::voxel_vis::{VisNode, VisRegion, VoxelVisibility, scene_aabb_to_source};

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

pub fn parse_from_vpk(vpk_path: &Path) -> Result<VoxelVisibility> {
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

    Ok(VoxelVisibility::from_parts(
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
    let vis = parse_from_vpk(Path::new(vpk_path))?;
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
