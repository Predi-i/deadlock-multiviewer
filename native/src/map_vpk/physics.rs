use anyhow::{Context, Result};
use bevy::prelude::Vec3;
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};
use std::io::{Read, Write};

const COLLISION_MAGIC: &[u8; 4] = b"DLC2";

fn attr_blocks_camera(attr: &KvValue) -> bool {
    let group = attr
        .get("m_CollisionGroupString")
        .and_then(KvValue::as_string)
        .unwrap_or("");
    let interact_as: Vec<&str> = attr
        .get("m_InteractAsStrings")
        .and_then(KvValue::as_array)
        .map(|arr| arr.iter().filter_map(KvValue::as_string).collect())
        .unwrap_or_default();

    let has = |needle: &str| interact_as.iter().any(|s| s.eq_ignore_ascii_case(needle));

    if has("Citadel_BlockCamera") {
        return true;
    }
    if has("Citadel_Camera_Can_Pass_Through")
        || has("Citadel_Foliage")
        || has("Citadel_Skyclip")
        || has("playerclip")
        || has("npcclip")
        || has("sky")
        || has("passbullets")
    {
        return false;
    }
    group.eq_ignore_ascii_case("default") || has("solid")
}

fn push_mesh_tris(mesh: &KvValue, out: &mut Vec<[Vec3; 3]>) {
    let Some(KvValue::Binary(vb)) = mesh.get("m_Vertices") else {
        return;
    };
    let Some(KvValue::Binary(tb)) = mesh.get("m_Triangles") else {
        return;
    };
    let verts: Vec<Vec3> = vb
        .chunks_exact(12)
        .map(|c| {
            crate::spatial::world([
                f32::from_le_bytes(c[0..4].try_into().unwrap()),
                f32::from_le_bytes(c[4..8].try_into().unwrap()),
                f32::from_le_bytes(c[8..12].try_into().unwrap()),
            ])
        })
        .collect();
    for c in tb.chunks_exact(12) {
        let i0 = u32::from_le_bytes(c[0..4].try_into().unwrap()) as usize;
        let i1 = u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize;
        let i2 = u32::from_le_bytes(c[8..12].try_into().unwrap()) as usize;
        if i0 >= verts.len() || i1 >= verts.len() || i2 >= verts.len() {
            continue;
        }
        let [a, b, c] = [verts[i0], verts[i1], verts[i2]];
        if (b - a).cross(c - a).length_squared() < 1e-10 {
            continue;
        }
        out.push([a, b, c]);
    }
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

fn push_hull_tris(hull: &KvValue, out: &mut Vec<[Vec3; 3]>) {
    // Skip tiny prop/railing crumbs (< 64 Source units) so the shoulder camera doesn't snap onto railings/curbs.
    if let Some(bounds) = hull.get("m_Bounds")
        && let (Some(mn), Some(mx)) = (
            bounds.get("m_vMinBounds").and_then(kv_f32_slice),
            bounds.get("m_vMaxBounds").and_then(kv_f32_slice),
        )
        && mn.len() >= 3
        && mx.len() >= 3
    {
        let sx = mx[0] - mn[0];
        let sy = mx[1] - mn[1];
        let sz = mx[2] - mn[2];
        let cz = 0.5 * (mn[2] + mx[2]);
        if cz >= -1500.0 && sx.max(sy).max(sz) < 64.0 {
            return;
        }
    }
    let Some(KvValue::Binary(vp)) = hull.get("m_VertexPositions") else {
        return;
    };
    let Some(KvValue::Binary(faces)) = hull.get("m_Faces") else {
        return;
    };
    let Some(KvValue::Binary(edges)) = hull.get("m_Edges") else {
        return;
    };
    let pts: Vec<Vec3> = vp
        .chunks_exact(12)
        .map(|c| {
            crate::spatial::world([
                f32::from_le_bytes(c[0..4].try_into().unwrap()),
                f32::from_le_bytes(c[4..8].try_into().unwrap()),
                f32::from_le_bytes(c[8..12].try_into().unwrap()),
            ])
        })
        .collect();
    let edge_count = edges.len() / 4;
    for &start_edge_u8 in faces {
        let start_edge = start_edge_u8 as usize;
        if start_edge >= edge_count {
            continue;
        }
        let mut poly: Vec<Vec3> = Vec::with_capacity(8);
        let mut cur = start_edge;
        for _ in 0..64 {
            let origin = edges[cur * 4 + 2] as usize;
            if origin < pts.len() {
                poly.push(pts[origin]);
            }
            let next = edges[cur * 4] as usize;
            if next == start_edge || next >= edge_count {
                break;
            }
            cur = next;
        }
        if poly.len() >= 3 {
            let a = poly[0];
            for k in 1..poly.len() - 1 {
                let b = poly[k];
                let c = poly[k + 1];
                if (b - a).cross(c - a).length_squared() < 1e-10 {
                    continue;
                }
                out.push([a, b, c]);
            }
        }
    }
}

pub(crate) fn extract_camera_collision(map_vpk: &VpkArchive) -> Result<Vec<[Vec3; 3]>> {
    let phys_bytes = map_vpk
        .extract_entry("maps/dl_midtown/world_physics.vmdl_c")
        .context("Extracting world_physics.vmdl_c")?;
    let phys_res = Resource::parse(phys_bytes)?;
    let phys_kv = kv3::parse(phys_res.block_bytes("PHYS").context("Missing PHYS block")?)?;
    let attrs = phys_kv
        .get("m_collisionAttributes")
        .and_then(KvValue::as_array)
        .unwrap_or(&[]);
    let allow_attr = |idx: Option<usize>| -> bool {
        match idx.and_then(|i| attrs.get(i)) {
            Some(a) => attr_blocks_camera(a),
            None => true,
        }
    };

    let parts = phys_kv
        .get("m_parts")
        .and_then(KvValue::as_array)
        .context("Missing m_parts in world_physics")?;

    let mut tris = Vec::with_capacity(512 * 1024);
    for part in parts {
        let Some(shape) = part.get("m_rnShape") else {
            continue;
        };
        if let Some(comps) = shape.get("m_compounds").and_then(KvValue::as_array) {
            for comp_entry in comps {
                let attr_idx = comp_entry
                    .get("m_nCollisionAttributeIndex")
                    .and_then(KvValue::as_u64)
                    .map(|v| v as usize);
                if !allow_attr(attr_idx) {
                    continue;
                }
                let Some(comp) = comp_entry.get("m_Compound") else {
                    continue;
                };
                if let Some(meshes) = comp
                    .get("m_Meshes")
                    .or_else(|| comp.get("m_meshes"))
                    .and_then(KvValue::as_array)
                {
                    for m in meshes {
                        push_mesh_tris(m.get("m_Mesh").unwrap_or(m), &mut tris);
                    }
                }
                if let Some(hulls) = comp
                    .get("m_Hulls")
                    .or_else(|| comp.get("m_hulls"))
                    .and_then(KvValue::as_array)
                {
                    for h in hulls {
                        push_hull_tris(h.get("m_Hull").unwrap_or(h), &mut tris);
                    }
                }
            }
        }
    }
    anyhow::ensure!(
        !tris.is_empty(),
        "No camera collision triangles extracted from world_physics.vmdl_c"
    );
    Ok(tris)
}

pub(crate) fn write_collision_cache<W: Write>(w: &mut W, tris: &[[Vec3; 3]]) -> Result<()> {
    w.write_all(COLLISION_MAGIC)?;
    w.write_all(&(tris.len() as u32).to_le_bytes())?;
    let mut buf = Vec::with_capacity(tris.len().min(65536) * 36);
    for chunk in tris.chunks(65536) {
        buf.clear();
        for tri in chunk {
            for p in tri {
                buf.extend_from_slice(&p.x.to_le_bytes());
                buf.extend_from_slice(&p.y.to_le_bytes());
                buf.extend_from_slice(&p.z.to_le_bytes());
            }
        }
        w.write_all(&buf)?;
    }
    Ok(())
}

/// File-backed caches have an independently known byte length. Never let a forged
/// count alone allocate an entire map. The original magic, endianness, ordering,
/// accepted trailing data, and non-finite float bit patterns all stay unchanged.
pub(super) fn read_collision_file(file: std::fs::File) -> Result<Vec<[Vec3; 3]>> {
    let len = file.metadata()?.len();
    decode_collision(&mut std::io::BufReader::with_capacity(4 * 1024 * 1024, file), Some(len))
}

#[cfg(test)]
pub(crate) fn read_collision_cache<R: Read>(r: &mut R) -> Result<Vec<[Vec3; 3]>> {
    decode_collision(r, None)
}

fn decode_collision<R: Read>(r: &mut R, file_len: Option<u64>) -> Result<Vec<[Vec3; 3]>> {
    const STRIDE: usize = 36;
    const _: () = assert!(size_of::<[Vec3; 3]>() == STRIDE);
    let mut hdr = [0u8; 8];
    r.read_exact(&mut hdr)?;
    anyhow::ensure!(&hdr[..4] == COLLISION_MAGIC, "Invalid collision cache magic");
    let count = u32::from_le_bytes(hdr[4..].try_into().unwrap()) as usize;
    let bytes = count.checked_mul(STRIDE).context("Collision cache length overflow")?;
    anyhow::ensure!(bytes <= isize::MAX as usize, "Collision cache exceeds address space");
    if let Some(len) = file_len {
        anyhow::ensure!(len.saturating_sub(8) >= bytes as u64, "Truncated collision cache");
    }
    let mut tris = Vec::new();
    if file_len.is_some() && bytes <= 128 * 1024 * 1024 {
        // The normal Midtown cache (~76 MiB). Fill the final aligned storage
        // directly, without a second full-map byte buffer or per-float decoding.
        tris.try_reserve_exact(count)?;
        tris.resize(count, [Vec3::ZERO; 3]);
        r.read_exact(bytemuck::cast_slice_mut(tris.as_mut_slice()))?;
    } else {
        // No trusted size, or an unusually large/sparse file: start <64 KiB
        // and grow only after actual data, bounded to 4 MiB read-ahead.
        const FIRST: usize = (64 * 1024) / STRIDE;
        const MAX_STEP: usize = (4 * 1024 * 1024) / STRIDE;
        while tris.len() < count {
            let start = tris.len();
            let step = (count - start).min(start.clamp(FIRST, MAX_STEP));
            tris.try_reserve_exact(step)?;
            tris.resize(start + step, [Vec3::ZERO; 3]);
            r.read_exact(bytemuck::cast_slice_mut(&mut tris[start..]))?;
        }
    }
    #[cfg(target_endian = "big")]
    for tri in &mut tris {
        for p in tri {
            for axis in 0..3 {
                p[axis] = f32::from_bits(u32::from_le(p[axis].to_bits()));
            }
        }
    }
    Ok(tris)
}

#[cfg(test)]
#[path = "collision_cache_tests.rs"]
mod collision_cache_tests;
