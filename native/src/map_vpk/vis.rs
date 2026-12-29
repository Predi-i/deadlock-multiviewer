use crate::voxel_vis::{VisNode, VisRegion, VoxelVisibility};
use anyhow::{Context, Result, bail};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};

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

fn vxvs_slice<'a>(
    vxvs: &'a [u8],
    offset: usize,
    count: usize,
    stride: usize,
    name: &str,
) -> Result<&'a [u8]> {
    let byte_len = count
        .checked_mul(stride)
        .with_context(|| format!("{name} byte length overflow"))?;
    let end = offset
        .checked_add(byte_len)
        .with_context(|| format!("{name} range overflow"))?;
    vxvs.get(offset..end)
        .with_context(|| format!("{name} range {offset}..{end} out of VXVS bounds ({})", vxvs.len()))
}

pub(crate) fn parse_visibility(map_vpk: &VpkArchive) -> Result<VoxelVisibility> {
    let bytes = map_vpk
        .extract_entry("maps/dl_midtown/world_visibility.vvis_c")
        .context("Extracting world_visibility.vvis_c")?;
    let res = Resource::parse(bytes)?;
    let data_bytes = res.block_bytes("DATA").context("Missing DATA block")?;
    let data = kv3::parse(data_bytes)?;
    if data.get("m_clusters").is_some() {
        bail!("Legacy RegionBoxVoxelVisibility format is not supported");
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
    let nodes = vxvs_slice(vxvs, off, cnt, 8, "m_NodeBlock")?
        .chunks_exact(8)
        .map(|c| VisNode {
            first: u32::from_le_bytes(c[0..4].try_into().unwrap()),
            second: u32::from_le_bytes(c[4..8].try_into().unwrap()),
        })
        .collect();

    let (off, cnt) = block_range(&data, "m_RegionBlock")?;
    let regions = vxvs_slice(vxvs, off, cnt, 8, "m_RegionBlock")?
        .chunks_exact(8)
        .map(|c| VisRegion {
            value: u64::from_le_bytes(c.try_into().unwrap()),
        })
        .collect();

    let (off, cnt) = block_range(&data, "m_EnclosedClusterListBlock")?;
    let enclosed_cluster_list = vxvs_slice(vxvs, off, cnt, 8, "m_EnclosedClusterListBlock")?
        .chunks_exact(8)
        .map(|c| {
            (
                i32::from_le_bytes(c[0..4].try_into().unwrap()) as usize,
                i32::from_le_bytes(c[4..8].try_into().unwrap()) as usize,
            )
        })
        .collect();

    let (off, cnt) = block_range(&data, "m_EnclosedClustersBlock")?;
    let enclosed_clusters = vxvs_slice(vxvs, off, cnt, 2, "m_EnclosedClustersBlock")?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes(c.try_into().unwrap()))
        .collect();

    let (off, cnt) = block_range(&data, "m_MasksBlock")?;
    let masks = vxvs_slice(vxvs, off, cnt, 8, "m_MasksBlock")?
        .chunks_exact(8)
        .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
        .collect();

    let (off, cnt) = block_range(&data, "m_nVisBlocks")?;
    let vis_blocks = vxvs_slice(vxvs, off, cnt, 1, "m_nVisBlocks")?.to_vec();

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
