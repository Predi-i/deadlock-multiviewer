use crate::preview_clusters_format::{
    ClusterEntry, ClusterMacroBlock, ClusterMaterialDesc, ClusterVertex, PreviewClustersArchive,
    VisWordMask,
};
use crate::vis::parse_from_vpk;
use crate::voxel_vis::scene_aabb_to_source;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const CELL_SIZE: f32 = 8.0;
const MACRO_CELLS: i32 = 4; // 4 * 8m = 32m macro blocks

fn read_accessor_bytes<'a>(
    doc: &serde_json::Value,
    bin: &'a [u8],
    id: usize,
    elem_bytes: usize,
) -> Result<(&'a [u8], usize)> {
    let acc = &doc["accessors"][id];
    let view_id = acc["bufferView"].as_u64().context("accessor bufferView")? as usize;
    let count = acc["count"].as_u64().context("accessor count")? as usize;
    let view = &doc["bufferViews"][view_id];
    let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + acc["byteOffset"].as_u64().unwrap_or(0) as usize;
    Ok((&bin[offset..offset + count * elem_bytes], count))
}

fn read_f32_2(b: &[u8]) -> [f32; 2] {
    [
        f32::from_le_bytes(b[0..4].try_into().unwrap()),
        f32::from_le_bytes(b[4..8].try_into().unwrap()),
    ]
}

fn read_f32_3(b: &[u8]) -> [f32; 3] {
    [
        f32::from_le_bytes(b[0..4].try_into().unwrap()),
        f32::from_le_bytes(b[4..8].try_into().unwrap()),
        f32::from_le_bytes(b[8..12].try_into().unwrap()),
    ]
}

fn simplify_cluster_lod1(vertices: &[ClusterVertex], lod0_tris: &[u32]) -> Option<Vec<u32>> {
    if lod0_tris.len() / 3 < 24 {
        return None;
    }
    let mut by_surface: BTreeMap<[u8; 4], Vec<u32>> = BTreeMap::new();
    for tri in lod0_tris.chunks_exact(3) {
        let surf = vertices[tri[0] as usize].surface;
        let same_surface = vertices[tri[1] as usize].surface == surf
            && vertices[tri[2] as usize].surface == surf;
        if !same_surface {
            return None;
        }
        by_surface.entry(surf).or_default().extend_from_slice(tri);
    }

    let mut out = Vec::with_capacity(lod0_tris.len());
    let mut any_simplified = false;
    let weights = [0.25_f32, 0.25, 0.25, 0.25, 0.25];
    let opts = meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute;

    for (_surf, group_tris) in by_surface {
        let tri_count = group_tris.len() / 3;
        if tri_count < 24 {
            out.extend_from_slice(&group_tris);
            continue;
        }
        let mut map: HashMap<u32, u32> = HashMap::new();
        let mut rev: Vec<u32> = Vec::new();
        let mut local_pos: Vec<u8> = Vec::new();
        let mut local_attrs: Vec<f32> = Vec::new();
        let mut local_idx = Vec::with_capacity(group_tris.len());
        for &gi in &group_tris {
            let li = *map.entry(gi).or_insert_with(|| {
                let id = rev.len() as u32;
                rev.push(gi);
                let v = &vertices[gi as usize];
                for f in v.position {
                    local_pos.extend_from_slice(&f.to_le_bytes());
                }
                local_attrs.extend_from_slice(&v.uv0);
                local_attrs.extend_from_slice(&v.normal);
                id
            });
            local_idx.push(li);
        }
        let target = (tri_count / 2).max(16) * 3;
        let Ok(adapter) = meshopt::VertexDataAdapter::new(&local_pos, 12, 0) else {
            out.extend_from_slice(&group_tris);
            continue;
        };
        let locks = vec![false; rev.len()];
        let simplified = meshopt::simplify_with_attributes_and_locks(
            &local_idx,
            &adapter,
            &local_attrs,
            &weights,
            20,
            &locks,
            target,
            0.08,
            opts,
            None,
        );
        if simplified.len() >= 3 && simplified.len() <= group_tris.len() * 80 / 100 {
            out.extend(simplified.into_iter().map(|li| rev[li as usize]));
            any_simplified = true;
        } else {
            out.extend_from_slice(&group_tris);
        }
    }

    any_simplified.then_some(out)
}

pub fn run(args: &[String]) -> Result<()> {
    let [preview_gltf_path, vpk_path, out_dir] = args else {
        bail!("Usage: build-preview-clusters <preview.gltf> <dl_midtown.vpk> <out_dir>");
    };
    let preview_gltf = Path::new(preview_gltf_path);
    let out = Path::new(out_dir);
    std::fs::create_dir_all(out)?;

    let vis = parse_from_vpk(Path::new(vpk_path))?;
    let vis_out_path = out.join("preview-vis.bin");
    {
        let mut w = BufWriter::new(File::create(&vis_out_path)?);
        vis.write_to(&mut w)?;
    }

    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(preview_gltf)?)?;
    let bin_path = preview_gltf.with_file_name(
        doc["buffers"][0]["uri"]
            .as_str()
            .context("preview.gltf buffer uri")?,
    );
    let bin = std::fs::read(&bin_path)?;

    let json_mats = doc["materials"].as_array().context("materials")?;
    let mut materials: Vec<ClusterMaterialDesc> = json_mats
        .iter()
        .map(|m| {
            let extras = &m["extras"];
            ClusterMaterialDesc {
                page_uri: extras["directorPreviewAtlas"]
                    .as_str()
                    .unwrap_or("albedo-0.dds")
                    .to_string(),
                mask: extras["directorAlphaClass"].as_str() == Some("MASK"),
                double_sided: m["doubleSided"].as_bool().unwrap_or(false),
                depth_bias: extras["directorDepthBias"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .round() as i32,
                macro_start: 0,
                macro_count: 0,
            }
        })
        .collect();

    let mut vertices: Vec<ClusterVertex> = Vec::new();
    let mut buckets: Vec<BTreeMap<[i32; 3], Vec<u32>>> = vec![BTreeMap::new(); materials.len()];

    for mesh in doc["meshes"].as_array().context("meshes")? {
        for prim in mesh["primitives"].as_array().context("primitives")? {
            let mat_idx = prim["material"].as_u64().context("material")? as usize;
            let attrs = &prim["attributes"];
            let (pos_b, vcnt) =
                read_accessor_bytes(&doc, &bin, attrs["POSITION"].as_u64().unwrap() as usize, 12)?;
            let (norm_b, _) =
                read_accessor_bytes(&doc, &bin, attrs["NORMAL"].as_u64().unwrap() as usize, 12)?;
            let (uv0_b, _) = read_accessor_bytes(
                &doc,
                &bin,
                attrs["TEXCOORD_0"].as_u64().unwrap() as usize,
                8,
            )?;
            let (uv1_b, _) = read_accessor_bytes(
                &doc,
                &bin,
                attrs["TEXCOORD_1"].as_u64().unwrap() as usize,
                8,
            )?;
            let (col_b, _) =
                read_accessor_bytes(&doc, &bin, attrs["COLOR_0"].as_u64().unwrap() as usize, 4)?;
            let (surf_b, _) = read_accessor_bytes(
                &doc,
                &bin,
                attrs["_DIRECTOR_SURFACE"].as_u64().unwrap() as usize,
                4,
            )?;

            let v_base = vertices.len() as u32;
            vertices.reserve(vcnt);
            for i in 0..vcnt {
                vertices.push(ClusterVertex {
                    position: read_f32_3(&pos_b[i * 12..i * 12 + 12]),
                    normal: read_f32_3(&norm_b[i * 12..i * 12 + 12]),
                    uv0: read_f32_2(&uv0_b[i * 8..i * 8 + 8]),
                    uv1: read_f32_2(&uv1_b[i * 8..i * 8 + 8]),
                    color: col_b[i * 4..i * 4 + 4].try_into().unwrap(),
                    surface: surf_b[i * 4..i * 4 + 4].try_into().unwrap(),
                });
            }

            let idx_acc_id = prim["indices"].as_u64().unwrap() as usize;
            let u16_idx = doc["accessors"][idx_acc_id]["componentType"].as_u64().unwrap() == 5123;
            let elem_bytes = if u16_idx { 2 } else { 4 };
            let (idx_b, icnt) = read_accessor_bytes(&doc, &bin, idx_acc_id, elem_bytes)?;
            let get_i = |k: usize| -> u32 {
                if u16_idx {
                    u16::from_le_bytes(idx_b[k * 2..k * 2 + 2].try_into().unwrap()) as u32
                } else {
                    u32::from_le_bytes(idx_b[k * 4..k * 4 + 4].try_into().unwrap())
                }
            };
            let mat_buckets = &mut buckets[mat_idx];
            for t in 0..icnt / 3 {
                let i0 = v_base + get_i(t * 3);
                let i1 = v_base + get_i(t * 3 + 1);
                let i2 = v_base + get_i(t * 3 + 2);
                let p0 = vertices[i0 as usize].position;
                let p1 = vertices[i1 as usize].position;
                let p2 = vertices[i2 as usize].position;
                let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
                let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
                let cz = (p0[2] + p1[2] + p2[2]) / 3.0;
                let key = [
                    (cx / CELL_SIZE).floor() as i32,
                    (cy / CELL_SIZE).floor() as i32,
                    (cz / CELL_SIZE).floor() as i32,
                ];
                let entry = mat_buckets.entry(key).or_default();
                entry.push(i0);
                entry.push(i1);
                entry.push(i2);
            }
        }
    }

    let words = vis.bitfield_words();
    let mut cbits = vec![0u32; words];
    let mut macro_blocks = Vec::new();
    let mut clusters = Vec::new();
    let mut vis_masks = Vec::new();
    let mut indices = Vec::new();
    let mut lod0_total = 0usize;
    let mut lod1_total = 0usize;

    for (mat_idx, mat_buckets) in buckets.into_iter().enumerate() {
        let mut by_macro: BTreeMap<[i32; 3], Vec<Vec<u32>>> = BTreeMap::new();
        for (cell, tris) in mat_buckets {
            let mkey = [
                cell[0].div_euclid(MACRO_CELLS),
                cell[1].div_euclid(MACRO_CELLS),
                cell[2].div_euclid(MACRO_CELLS),
            ];
            by_macro.entry(mkey).or_default().push(tris);
        }

        let macro_start = macro_blocks.len() as u32;
        let is_opaque = !materials[mat_idx].mask;

        for (_mkey, cell_tris_list) in by_macro {
            let mut mmin = [f32::INFINITY; 3];
            let mut mmax = [f32::NEG_INFINITY; 3];
            let mut mwords = vec![0u32; words];
            let cluster_start = clusters.len() as u32;

            for cell_tris in cell_tris_list {
                let mut min = [f32::INFINITY; 3];
                let mut max = [f32::NEG_INFINITY; 3];
                for &vi in &cell_tris {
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

                let (smin, smax) = scene_aabb_to_source(min, max);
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
                let lod0_count = cell_tris.len() as u32;
                indices.extend_from_slice(&cell_tris);
                lod0_total += cell_tris.len() / 3;

                let (lod1_first, lod1_count) = if is_opaque
                    && let Some(lod1) = simplify_cluster_lod1(&vertices, &cell_tris)
                {
                    let f = indices.len() as u32;
                    let c = lod1.len() as u32;
                    lod1_total += lod1.len() / 3;
                    indices.extend_from_slice(&lod1);
                    (f, c)
                } else {
                    lod1_total += cell_tris.len() / 3;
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

    let archive = PreviewClustersArchive {
        materials,
        macro_blocks,
        clusters,
        vis_masks,
        vertices,
        indices,
    };
    let clusters_path = out.join("preview-clusters.bin");
    {
        let mut w = BufWriter::new(File::create(&clusters_path)?);
        archive.write_to(&mut w)?;
    }

    println!(
        "Built preview-clusters.bin ({:.1} MB) + preview-vis.bin ({:.1} MB): {} mats, {} macro blocks, {} 8m clusters, {} verts, LOD0 {} tris -> LOD1 {} tris",
        std::fs::metadata(&clusters_path)?.len() as f64 / 1e6,
        std::fs::metadata(&vis_out_path)?.len() as f64 / 1e6,
        archive.materials.len(),
        archive.macro_blocks.len(),
        archive.clusters.len(),
        archive.vertices.len(),
        lod0_total,
        lod1_total,
    );
    Ok(())
}
