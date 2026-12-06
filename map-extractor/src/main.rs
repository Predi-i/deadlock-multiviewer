use anyhow::{Context, Result};
use source2_model::kv3::{self, KvValue};
use source2_model::vpk_extract::VpkArchive;
use source2_model::Resource;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::Path;

mod ability_effects;
mod clusters;
mod particle_import;
mod particle_textures;
#[path = "../../shared/preview_clusters.rs"]
mod preview_clusters_format;
#[path = "../../shared/source2_resource.rs"]
mod source2_resource;
mod vis;
#[path = "../../shared/voxel_vis.rs"]
mod voxel_vis;

fn kv_str<'a>(v: &'a KvValue, key: &str) -> Option<&'a str> {
    v.get(key).and_then(KvValue::as_string)
}

type Bounds = [[f32; 3]; 2];

fn overlaps_bounds([min, max]: Bounds, bounds: &[Bounds]) -> bool {
    bounds.iter().any(|[other_min, other_max]| {
        (0..3).all(|axis| max[axis] >= other_min[axis] && min[axis] <= other_max[axis])
    })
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

fn read_vtex_reflectivity(pak: &VpkArchive, tex_path: &str) -> Option<[f32; 4]> {
    let mut norm = tex_path.replace('\\', "/").to_ascii_lowercase();
    if !norm.ends_with("_c") && norm.ends_with(".vtex") {
        norm.push_str("_c");
    }
    let bytes = pak.extract_entry(&norm).ok()?;
    let res = Resource::parse(bytes).ok()?;
    let data_blk = res.block("DATA")?;
    let base = data_blk.offset;
    let d = &res.data;
    if base + 20 > d.len() {
        return None;
    }
    let r = f32::from_le_bytes(d[base + 4..base + 8].try_into().ok()?);
    let g = f32::from_le_bytes(d[base + 8..base + 12].try_into().ok()?);
    let b = f32::from_le_bytes(d[base + 12..base + 16].try_into().ok()?);
    let a = f32::from_le_bytes(d[base + 16..base + 20].try_into().ok()?);
    Some([r, g, b, a])
}

fn read_material_avg_color(pak: &VpkArchive, map_vpk: &VpkArchive, mat_path: &str) -> [f32; 3] {
    let mut norm = mat_path.replace('\\', "/").to_ascii_lowercase();
    if !norm.ends_with("_c") && norm.ends_with(".vmat") {
        norm.push_str("_c");
    }
    let bytes = pak
        .extract_entry(&norm)
        .or_else(|_| map_vpk.extract_entry(&norm));
    let Ok(bytes) = bytes else {
        return [0.55, 0.55, 0.58];
    };
    let Ok(res) = Resource::parse(bytes) else {
        return [0.55, 0.55, 0.58];
    };
    let Some(data) = res.block_bytes("DATA") else {
        return [0.55, 0.55, 0.58];
    };
    let Ok(kv) = kv3::parse(data) else {
        return [0.55, 0.55, 0.58];
    };

    let mut tint = [1.0f32; 3];
    if let Some(vparams) = kv.get("m_vectorParams").and_then(KvValue::as_array) {
        for p in vparams {
            if let Some(name) = kv_str(p, "m_name") {
                if name.eq_ignore_ascii_case("g_vColorTint") {
                    if let Some(arr) = p.get("m_value").and_then(kv_f32_slice) {
                        if arr.len() >= 3 {
                            tint = [arr[0], arr[1], arr[2]];
                        }
                    }
                }
            }
        }
    }

    let mut best_color: Option<[f32; 3]> = None;
    let mut best_score = i32::MIN;
    if let Some(tparams) = kv.get("m_textureParams").and_then(KvValue::as_array) {
        for p in tparams {
            let name = kv_str(p, "m_name").unwrap_or("").to_ascii_lowercase();
            let tex = kv_str(p, "m_pValue").unwrap_or("");
            if tex.is_empty() {
                continue;
            }
            let mut score = 0;
            if name == "g_tcolor" || name == "g_tcolor1" || name == "g_talbedo" {
                score += 200;
            } else if name.contains("color") || name.contains("albedo") {
                score += 100;
            } else if name.contains("normal")
                || name.contains("rough")
                || name.contains("metal")
                || name.contains("mask")
                || name.contains("ao")
            {
                score -= 200;
            }
            if score > best_score {
                if let Some(refl) = read_vtex_reflectivity(pak, tex) {
                    best_score = score;
                    best_color = Some([refl[0], refl[1], refl[2]]);
                }
            }
        }
    }

    let base = best_color.unwrap_or([0.42, 0.44, 0.48]);
    let to_srgb = |c: f32| c.max(0.0).powf(1.0 / 2.2);
    [
        (to_srgb(base[0]) * tint[0]).clamp(0.06, 0.96),
        (to_srgb(base[1]) * tint[1]).clamp(0.06, 0.96),
        (to_srgb(base[2]) * tint[2]).clamp(0.06, 0.96),
    ]
}

fn write_vertex_colored_glb(
    out_path: &str,
    positions: &[f32],
    colors: &[f32],
    indices: &[u32],
) -> Result<()> {
    let out_verts = positions.len() / 3;
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for p in positions.chunks_exact(3) {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    if out_verts == 0 {
        min = [0.0; 3];
        max = [0.0; 3];
    }

    let mut bin: Vec<u8> = Vec::new();
    let pos_off = bin.len();
    for v in positions {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let pos_len = bin.len() - pos_off;

    let col_off = bin.len();
    for c in colors.chunks_exact(3) {
        bin.push((c[0].clamp(0.0, 1.0) * 255.0).round() as u8);
        bin.push((c[1].clamp(0.0, 1.0) * 255.0).round() as u8);
        bin.push((c[2].clamp(0.0, 1.0) * 255.0).round() as u8);
        bin.push(255u8);
    }
    let col_len = bin.len() - col_off;

    let idx_off = bin.len();
    for &i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let gltf = serde_json::json!({
        "asset": { "version": "2.0", "generator": "deadlock-map-extractor" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "mesh" }],
        "materials": [{
            "name": "vertex_avg",
            "pbrMetallicRoughness": {
                "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
                "metallicFactor": 0.05,
                "roughnessFactor": 0.9
            }
        }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0, "COLOR_0": 1 },
                "indices": 2,
                "material": 0
            }]
        }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len, "target": 34962 },
            { "buffer": 0, "byteOffset": col_off, "byteLength": col_len, "target": 34962 },
            { "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len, "target": 34963 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": out_verts, "type": "VEC3", "min": min, "max": max },
            { "bufferView": 1, "componentType": 5121, "normalized": true, "count": out_verts, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5125, "count": indices.len(), "type": "SCALAR" }
        ]
    });

    let mut json_bytes = serde_json::to_vec(&gltf)?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(0x20);
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut f = File::create(out_path)?;
    f.write_all(b"glTF")?;
    f.write_all(&2u32.to_le_bytes())?;
    f.write_all(&(total_len as u32).to_le_bytes())?;
    f.write_all(&(json_bytes.len() as u32).to_le_bytes())?;
    f.write_all(&0x4E4F534Au32.to_le_bytes())?;
    f.write_all(&json_bytes)?;
    f.write_all(&(bin.len() as u32).to_le_bytes())?;
    f.write_all(&0x004E4942u32.to_le_bytes())?;
    f.write_all(&bin)?;
    println!("Wrote {} ({} bytes, {} tris)", out_path, total_len, indices.len() / 3);
    Ok(())
}

fn avg_material_rgb(mat: &source2_model::RenderMaterial) -> [f32; 3] {
    let f = mat.base_color_factor;
    if let Some(png) = &mat.base_color_png {
        if let Ok(img) = image::load_from_memory(png) {
            let rgba = img.to_rgba8();
            let mut sum = [0f64; 3];
            let mut count = 0u64;
            for px in rgba.pixels().step_by(7) {
                if px[3] > 20 {
                    sum[0] += px[0] as f64 / 255.0;
                    sum[1] += px[1] as f64 / 255.0;
                    sum[2] += px[2] as f64 / 255.0;
                    count += 1;
                }
            }
            if count > 0 {
                return [
                    ((sum[0] / count as f64) as f32 * f[0]).clamp(0.06, 0.98),
                    ((sum[1] / count as f64) as f32 * f[1]).clamp(0.06, 0.98),
                    ((sum[2] / count as f64) as f32 * f[2]).clamp(0.06, 0.98),
                ];
            }
        }
    }
    [f[0].clamp(0.08, 0.98), f[1].clamp(0.08, 0.98), f[2].clamp(0.08, 0.98)]
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("export");

    if mode == "inventory-ability-effects" {
        return ability_effects::run(&args[2..]);
    }
    if mode == "import-particle-effects" {
        return particle_import::run(&args[2..]);
    }
    if mode == "mask-particle-textures" {
        return particle_textures::run(&args[2..]);
    }
    if mode == "audit-vis" {
        return vis::run_audit(&args[2..]);
    }
    if mode == "build-preview-clusters" {
        return clusters::run(&args[2..]);
    }

    let map_vpk_path = Path::new(r"E:\Program Files (x86)\Steam\steamapps\common\Deadlock\game\citadel\maps\dl_midtown.vpk");
    let pak_vpk_path = Path::new(r"E:\Program Files (x86)\Steam\steamapps\common\Deadlock\game\citadel\pak01_dir.vpk");

    if mode == "export-director-ziplines" {
        let output = Path::new(args.get(2).context("Provide the zipline JSON path")?);
        let archive = VpkArchive::open(map_vpk_path)?;
        let mut routes = Vec::new();
        let mut points = 0;
        for path in archive.list_entries().into_iter().filter(|path| path.ends_with(".vents_c")) {
            let resource = Resource::parse(archive.extract_entry(&path)?)?;
            let root = kv3::parse(resource.block_bytes("DATA").context("Entity lump data")?)?;
            let rows = root.get("m_entityKeyValues").and_then(KvValue::as_array).unwrap_or_default();
            for row in rows {
                let Some(values) = row.get("keyValues3Data").and_then(|row| row.get("values")) else { continue };
                if kv_str(values, "classname") != Some("citadel_zipline_path") { continue; }
                let Some(origin) = values.get("origin").and_then(kv_f32_slice).filter(|v| v.len() == 3) else { continue };
                let Some(nodes) = kv_str(values, "pathNodes") else { continue };
                let lane: u8 = kv_str(values, "lane_number").and_then(|v| v.parse().ok()).unwrap_or_default();
                let color = values.get("color_tint").and_then(kv_f32_slice).filter(|v| v.len() == 3);
                let angles = values.get("angles").and_then(kv_f32_slice).unwrap_or_else(|| vec![0.; 3]);
                let nodes: Vec<_> = nodes.split(']').filter_map(|row| {
                    let (_, numbers) = row.rsplit_once('[')?;
                    let values: Vec<f32> = numbers.split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty()).map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
                    (values.len() == 9).then_some(values)
                }).collect();
                if nodes.len() < 2 { continue; }
                let (sin, cos) = angles[1].to_radians().sin_cos();
                let mut curve = Vec::<[f32; 3]>::new();
                for segment in nodes.windows(2) {
                    let a = &segment[0];
                    let b = &segment[1];
                    let length = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                    let steps = ((length / 110.).ceil() as usize).clamp(3, 64);
                    for step in (if curve.is_empty() { 0 } else { 1 })..=steps {
                        let t = step as f32 / steps as f32;
                        let rest = 1. - t;
                        let local: [f32; 3] = std::array::from_fn(|i| {
                            rest.powi(3) * a[i] + 3. * rest.powi(2) * t * (a[i] + a[i + 6])
                                + 3. * rest * t.powi(2) * (b[i] + b[i + 3]) + t.powi(3) * b[i]
                        });
                        curve.push([origin[0] + cos * local[0] - sin * local[1],
                            origin[1] + sin * local[0] + cos * local[1], origin[2] + local[2]]);
                    }
                }
                points += curve.len();
                routes.push(serde_json::json!({"lane": lane, "color": color, "points": curve}));
            }
        }
        anyhow::ensure!(!routes.is_empty(), "No zipline routes in Midtown entity lumps");
        std::fs::write(output, serde_json::to_vec(&routes)?)?;
        println!("{} authored zipline routes, {points} curve samples", routes.len());
        return Ok(());
    }

    if mode == "export-director-surfaces" {
        let out = Path::new(args.get(2).context("Provide the surface output directory")?);
        let archive = VpkArchive::open(pak_vpk_path)?;
        std::fs::create_dir_all(out)?;
        for (name, entry) in [
            ("paving", "materials/blends/path_cobblestone_02_color_psd_bc21892.vtex_c"),
            ("brick", "materials/brick/brick_wall02_color_tif_54d3fbd0.vtex_c"),
            ("grass", "materials/blends/cemetery_grass_01_vmat_g_tcolor_ff68fd6a.vtex_c"),
            ("stone", "materials/blends/concrete_coarse_02_color_psd_592eccbf.vtex_c"),
        ] {
            let image = source2_model::decode_texture_png_bytes(archive.extract_entry(entry)?)?;
            let resized = image::load_from_memory(&image.png)?.resize(768, 768, image::imageops::FilterType::Lanczos3).to_rgb8();
            resized.save(out.join(format!("{name}.png")))?;
        }
        return Ok(());
    }

    if mode == "export-director-heroes" {
        let models = args.get(2).context("Provide the hero model manifest path")?;
        let out = Path::new(args.get(3).context("Provide the asset output directory")?);
        let refresh = args.get(4).is_some_and(|value| value == "--refresh");
        let archive = VpkArchive::open(pak_vpk_path)?;
        let models: std::collections::BTreeMap<u32, String> =
            serde_json::from_reader(File::open(models)?)?;
        std::fs::create_dir_all(out)?;

        let mut found = 0;
        for (id, model) in models {
            let path = out.join(format!("{id}.glb"));
            if model.contains("/gen_man/") {
                continue;
            }
            if path.is_file() && !refresh {
                found += 1;
                continue;
            }
            match source2_model::decode_model_glb_from_archive(&archive, &model) {
                Ok(asset) => {
                    let asset = source2_model::pose_model_at_rest(asset, &archive, &archive, &model);
                    std::fs::write(&path, &asset.glb)?;
                    found += 1;
                    println!("{id}: {} vertices, {} bytes", asset.vertex_count, asset.glb.len());
                }
                Err(error) => eprintln!("{id}: {model}: {error}"),
            }
        }
        anyhow::ensure!(found > 0, "No hero models were exported");
        println!("{found} hero assets available under {}", out.display());
        return Ok(());
    }

    if mode == "export-heroes" {
        let models_json = args
            .get(2)
            .map(String::as_str)
            .unwrap_or(r"D:\GitHub2\deadlock-multiviewer\web\data\heroes_models.json");
        let match_json = args
            .get(3)
            .map(String::as_str)
            .unwrap_or(r"D:\GitHub2\deadlock-multiviewer\web\data\match_frames.json");
        let out_dir = args
            .get(4)
            .map(String::as_str)
            .unwrap_or(r"D:\GitHub2\deadlock-multiviewer\web\data\heroes");
        std::fs::create_dir_all(out_dir)?;

        let models_map: HashMap<String, String> =
            serde_json::from_reader(File::open(models_json)?)?;
        let match_val: serde_json::Value = serde_json::from_reader(File::open(match_json)?)?;
        let mut hero_ids: Vec<u64> = match_val["players"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| p["hero_id"].as_u64())
                    .collect()
            })
            .unwrap_or_default();
        hero_ids.sort_unstable();
        hero_ids.dedup();

        for hid in hero_ids {
            let key = hid.to_string();
            let Some(vmdl_path) = models_map.get(&key) else {
                eprintln!("No model path for hero_id {}", hid);
                continue;
            };
            let rm = match source2_model::decode_model_render_model(pak_vpk_path, vmdl_path) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("Failed to decode hero {} ({}): {}", hid, vmdl_path, e);
                    continue;
                }
            };

            let mat_colors: Vec<[f32; 3]> = rm.materials.iter().map(avg_material_rgb).collect();
            let mut positions = Vec::<f32>::new();
            let mut colors = Vec::<f32>::new();
            let mut indices = Vec::<u32>::new();

            let visible_prims: Vec<_> = rm
                .primitives
                .iter()
                .filter(|p| (p.mesh_group_mask & rm.default_mesh_group_mask) != 0)
                .collect();
            let total_src_tris: usize = visible_prims.iter().map(|p| p.indices.len() / 3).sum();
            let ratio = if total_src_tris > 2600 {
                (2600.0 / total_src_tris as f32).clamp(0.02, 1.0)
            } else {
                1.0
            };

            for prim in visible_prims {
                let vcount = prim.positions.len() / 3;
                if vcount < 3 || prim.indices.len() < 3 {
                    continue;
                }
                let src_tris = prim.indices.len() / 3;
                let target_idx = ((src_tris as f32 * ratio).max(16.0) as usize * 3).min(prim.indices.len());
                let vb: Vec<u8> = prim.positions.iter().flat_map(|f| f.to_le_bytes()).collect();
                let simp = if target_idx < prim.indices.len() {
                    let adapter = meshopt::VertexDataAdapter::new(&vb, 12, 0).expect("hero adapter");
                    meshopt::simplify_sloppy(&prim.indices, &adapter, target_idx, 0.03, None)
                } else {
                    prim.indices.clone()
                };
                if simp.len() < 3 {
                    continue;
                }
                let col = mat_colors.get(prim.material).copied().unwrap_or([0.75, 0.75, 0.78]);
                let base = (positions.len() / 3) as u32;
                let mut remap: HashMap<u32, u32> = HashMap::new();
                for idx in simp {
                    let mapped = *remap.entry(idx).or_insert_with(|| {
                        let i = idx as usize;
                        positions.extend_from_slice(&prim.positions[i * 3..i * 3 + 3]);
                        colors.extend_from_slice(&col);
                        (positions.len() / 3) as u32 - 1 - base
                    });
                    indices.push(base + mapped);
                }
            }

            let out_file = format!("{}/{}.glb", out_dir, hid);
            write_vertex_colored_glb(&out_file, &positions, &colors, &indices)?;
        }
        return Ok(());
    }

    let map_vpk = VpkArchive::open(map_vpk_path).context("open dl_midtown.vpk")?;
    let pak_vpk = VpkArchive::open(pak_vpk_path).context("open pak01_dir.vpk")?;

    if mode == "phys-inspect" {
        let phys_bytes = map_vpk.extract_entry("maps/dl_midtown/world_physics.vmdl_c")?;
        let phys_res = Resource::parse(phys_bytes)?;
        let phys_kv = kv3::parse(phys_res.block_bytes("PHYS").context("no PHYS")?)?;
        if let KvValue::Object(o) = &phys_kv {
            println!("PHYS top keys: {:?}", o.keys().collect::<Vec<_>>());
        }
        if let Some(attrs) = phys_kv.get("m_collisionAttributes").and_then(KvValue::as_array) {
            println!("collisionAttributes ({}):", attrs.len());
            for (i, a) in attrs.iter().enumerate() {
                println!("  [{}] group={:?} interactAs={:?} tags={:?}", i, a.get("m_CollisionGroupString"), a.get("m_InteractAsStrings"), a.get("m_InteractExcludeStrings"));
            }
        }
        if let Some(parts) = phys_kv.get("m_parts").and_then(KvValue::as_array) {
            if let Some(p0) = parts.first() {
                if let Some(shape) = p0.get("m_rnShape") {
                    if let KvValue::Object(so) = shape {
                        println!("m_rnShape keys: {:?}", so.keys().collect::<Vec<_>>());
                    }
                    if let Some(meshes) = shape.get("m_meshes").and_then(KvValue::as_array) {
                        if let Some(m0) = meshes.first().and_then(|x| x.get("m_Mesh")) {
                            if let KvValue::Object(mo) = m0 {
                                println!("m_Mesh keys: {:?}", mo.keys().collect::<Vec<_>>());
                            }
                        }
                    }
                    if let Some(hulls) = shape.get("m_hulls").and_then(KvValue::as_array) {
                        if let Some(KvValue::Object(ho)) = hulls.first().and_then(|h| h.get("m_Hull")) {
                            println!("m_Hull keys: {:?}", ho.keys().collect::<Vec<_>>());
                        }
                    }
                    if let Some(comps) = shape.get("m_compounds").and_then(KvValue::as_array) {
                        println!("m_compounds: {}", comps.len());
                        for (ci, c) in comps.iter().enumerate() {
                            println!("  comp[{}] attr={:?}", ci, c.get("m_nCollisionAttributeIndex"));
                            if let Some(comp) = c.get("m_Compound") {
                                if let KvValue::Object(co) = comp {
                                    println!("    m_Compound keys: {:?}", co.keys().collect::<Vec<_>>());
                                }
                                if let Some(nm) = comp.get("m_Meshes").or_else(|| comp.get("m_meshes")).and_then(KvValue::as_array) {
                                    println!("    m_Meshes: {}", nm.len());
                                    for (mi, m) in nm.iter().enumerate() {
                                        let mesh = m.get("m_Mesh").unwrap_or(m);
                                        if let Some(KvValue::Binary(vb)) = mesh.get("m_Vertices") {
                                            let f0: Vec<f32> = vb.chunks_exact(4).take(9).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                                            println!("      mesh[{}] vbytes={} first_f32={:?}", mi, vb.len(), f0);
                                        }
                                        if let Some(KvValue::Binary(tb)) = mesh.get("m_Triangles") {
                                            let u0: Vec<u32> = tb.chunks_exact(4).take(12).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                                            println!("      mesh[{}] tbytes={} first_u32={:?}", mi, tb.len(), u0);
                                        }
                                    }
                                }
                                if let Some(nh) = comp.get("m_Hulls").or_else(|| comp.get("m_hulls")).and_then(KvValue::as_array) {
                                    println!("    m_Hulls: {}", nh.len());
                                    if let Some(h0) = nh.first() {
                                        let hull = h0.get("m_Hull").unwrap_or(h0);
                                        if let Some(KvValue::Binary(fb)) = hull.get("m_Faces") {
                                            println!("      hull[0] faces={:?}", fb);
                                        }
                                        if let Some(KvValue::Binary(eb)) = hull.get("m_Edges") {
                                            println!("      hull[0] edges[..24]={:?}", &eb[..eb.len().min(24)]);
                                        }
                                        if let Some(KvValue::Binary(vp)) = hull.get("m_VertexPositions") {
                                            let pts: Vec<f32> = vp.chunks_exact(4).take(6).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                                            println!("      hull[0] vpos[..6]={:?}", pts);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        return Ok(());
    }

    if mode == "export-phys" {
        let out_path = args
            .get(2)
            .map(String::as_str)
            .unwrap_or(r"D:\GitHub2\deadlock-multiviewer\web\data\dl_midtown_simple.glb");

        // 1. Build spatial voxel color map (256-unit grid) from worldnodes agg_merge meshes
        let n0_bytes = map_vpk.extract_entry("maps/dl_midtown/worldnodes/n0.vwnod_c")?;
        let n0_res = Resource::parse(n0_bytes)?;
        let n0_kv = kv3::parse(n0_res.block_bytes("DATA").context("n0 DATA")?)?;
        let mut mat_color_cache: HashMap<String, [f32; 3]> = HashMap::new();
        let mut color_acc: HashMap<(i32, i32, i32), ([f32; 3], u32)> = HashMap::new();

        if let Some(arr) = n0_kv.get("m_aggregateSceneObjects").and_then(KvValue::as_array) {
            for obj in arr {
                if obj.get("m_fragmentTransforms").and_then(KvValue::as_array).is_some_and(|a| !a.is_empty()) {
                    continue;
                }
                let Some(m) = kv_str(obj, "m_renderableModel") else { continue };
                let mut norm = m.replace('\\', "/").to_ascii_lowercase();
                if !norm.ends_with("_c") && norm.ends_with(".vmdl") {
                    norm.push_str("_c");
                }
                if norm.contains("foliage") || norm.contains("sky") || norm.contains("_mt_black") {
                    continue;
                }
                let Ok(bytes) = map_vpk.extract_entry(&norm) else { continue };
                let Ok(res) = Resource::parse(bytes) else { continue };
                let mat_paths = source2_model::vmesh::referenced_materials(&res);
                let col = if let Some(first_mat) = mat_paths.first() {
                    *mat_color_cache
                        .entry(first_mat.clone())
                        .or_insert_with(|| read_material_avg_color(&pak_vpk, &map_vpk, first_mat))
                } else {
                    continue;
                };
                if let Ok(rm) = source2_model::vmesh::decode_embedded_model_render_model_from_resource(&res, &[]) {
                    for prim in &rm.primitives {
                        for p in prim.positions.chunks_exact(3).step_by(4) {
                            if p[0].abs() > 13000.0 || p[1].abs() > 13000.0 {
                                continue;
                            }
                            let key = (
                                (p[0] / 256.0).floor() as i32,
                                (p[1] / 256.0).floor() as i32,
                                (p[2] / 256.0).floor() as i32,
                            );
                            let entry = color_acc.entry(key).or_insert(([0.0; 3], 0));
                            entry.0[0] += col[0];
                            entry.0[1] += col[1];
                            entry.0[2] += col[2];
                            entry.1 += 1;
                        }
                    }
                }
            }
        }
        let voxel_colors: HashMap<(i32, i32, i32), [f32; 3]> = color_acc
            .into_iter()
            .map(|(k, (sum, n))| (k, [sum[0] / n as f32, sum[1] / n as f32, sum[2] / n as f32]))
            .collect();
        println!("Built spatial color grid: {} voxels", voxel_colors.len());

        let lookup_color = |cx: f32, cy: f32, cz: f32, nx: f32, ny: f32, nz: f32| -> [f32; 3] {
            let bx = (cx / 256.0).floor() as i32;
            let by = (cy / 256.0).floor() as i32;
            let bz = (cz / 256.0).floor() as i32;
            let mut found = voxel_colors.get(&(bx, by, bz)).copied();
            if found.is_none() {
                'search: for dz in -1..=1 {
                    for dx in -1..=1 {
                        for dy in -1..=1 {
                            if let Some(c) = voxel_colors.get(&(bx + dx, by + dy, bz + dz)) {
                                found = Some(*c);
                                break 'search;
                            }
                        }
                    }
                }
            }
            let base = found.unwrap_or_else(|| {
                if nz > 0.7 {
                    if cz > 550.0 { [0.36, 0.44, 0.42] } else { [0.24, 0.27, 0.32] }
                } else {
                    [0.48, 0.43, 0.40]
                }
            });
            // Subtle directional shading baked in so edges & height read effortlessly
            let shade = (0.78 + 0.16 * nz + 0.08 * nx - 0.05 * ny).clamp(0.55, 1.12);
            [
                (base[0] * shade).clamp(0.08, 0.96),
                (base[1] * shade).clamp(0.08, 0.96),
                (base[2] * shade).clamp(0.08, 0.96),
            ]
        };

        // 2. Parse world_physics solid compounds
        let phys_bytes = map_vpk.extract_entry("maps/dl_midtown/world_physics.vmdl_c")?;
        let phys_res = Resource::parse(phys_bytes)?;
        let phys_kv = kv3::parse(phys_res.block_bytes("PHYS").context("no PHYS")?)?;
        let parts = phys_kv.get("m_parts").and_then(KvValue::as_array).context("no m_parts")?;
        let shape = parts.first().and_then(|p| p.get("m_rnShape")).context("no m_rnShape")?;
        let comps = shape.get("m_compounds").and_then(KvValue::as_array).context("no m_compounds")?;

        let mut all_positions: Vec<f32> = Vec::new();
        let mut all_normals: Vec<f32> = Vec::new();
        let mut all_colors: Vec<f32> = Vec::new();
        let mut all_indices: Vec<u32> = Vec::new();

        let mut push_tri = |p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]| {
            let ux = p1[0] - p0[0];
            let uy = p1[1] - p0[1];
            let uz = p1[2] - p0[2];
            let vx = p2[0] - p0[0];
            let vy = p2[1] - p0[1];
            let vz = p2[2] - p0[2];
            let rx = uy * vz - uz * vy;
            let ry = uz * vx - ux * vz;
            let rz = ux * vy - uy * vx;
            let len = (rx * rx + ry * ry + rz * rz).sqrt();
            if len < 1e-4 {
                return;
            }
            let (nx, ny, nz) = (rx / len, ry / len, rz / len);
            let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
            let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
            let cz = (p0[2] + p1[2] + p2[2]) / 3.0;
            let col = lookup_color(cx, cy, cz, nx, ny, nz);

            let base_idx = (all_positions.len() / 3) as u32;
            all_positions.extend_from_slice(&p0);
            all_positions.extend_from_slice(&p1);
            all_positions.extend_from_slice(&p2);
            for _ in 0..3 {
                all_normals.extend_from_slice(&[nx, ny, nz]);
                all_colors.extend_from_slice(&col);
            }
            all_indices.extend_from_slice(&[base_idx, base_idx + 1, base_idx + 2]);
        };

        let underground: HashMap<String, Bounds> =
            serde_json::from_str(include_str!("../../shared/midtown-underground.json"))?;
        let underground: Vec<_> = underground
            .into_values()
            .filter_map(|[min, mut max]| {
                // The ordinary physics crop already reaches the central tunnels and arena.
                max[2] = max[2].min(-1500.0);
                (min[2] < max[2]).then_some([min, max])
            })
            .collect();
        let in_arena = |p: [f32; 3]| p[0].abs() <= 12500.0 && p[1].abs() <= 12500.0 && p[2] >= -1500.0 && p[2] <= 3800.0;

        let mut mesh_tris = 0usize;
        let mut hull_tris = 0usize;

        for comp_entry in comps {
            let Some(comp) = comp_entry.get("m_Compound") else { continue };

            // Solid compound triangle meshes (filtered to arena bounds + lightly simplified without sloppy destruction)
            if let Some(meshes) = comp.get("m_Meshes").or_else(|| comp.get("m_meshes")).and_then(KvValue::as_array) {
                for m in meshes {
                    let mesh = m.get("m_Mesh").unwrap_or(m);
                    let Some(KvValue::Binary(vb)) = mesh.get("m_Vertices") else { continue };
                    let Some(KvValue::Binary(tb)) = mesh.get("m_Triangles") else { continue };
                    let verts: Vec<[f32; 3]> = vb
                        .chunks_exact(12)
                        .map(|c| [
                            f32::from_le_bytes(c[0..4].try_into().unwrap()),
                            f32::from_le_bytes(c[4..8].try_into().unwrap()),
                            f32::from_le_bytes(c[8..12].try_into().unwrap()),
                        ])
                        .collect();

                    // Collect cropped arena triangles first, then weld & clean-simplify
                    let mut cropped_tris: Vec<u32> = Vec::new();
                    for c in tb.chunks_exact(12) {
                        let i0 = u32::from_le_bytes(c[0..4].try_into().unwrap()) as usize;
                        let i1 = u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize;
                        let i2 = u32::from_le_bytes(c[8..12].try_into().unwrap()) as usize;
                        if i0 >= verts.len() || i1 >= verts.len() || i2 >= verts.len() {
                            continue;
                        }
                        let [a, b, c] = [verts[i0], verts[i1], verts[i2]];
                        if in_arena(a) || in_arena(b) || in_arena(c) {
                            cropped_tris.extend_from_slice(&[i0 as u32, i1 as u32, i2 as u32]);
                        } else {
                            let min = std::array::from_fn(|axis| a[axis].min(b[axis]).min(c[axis]));
                            let max = std::array::from_fn(|axis| a[axis].max(b[axis]).max(c[axis]));
                            if overlaps_bounds([min, max], &underground) {
                                // Keep original triangles for the deep route below the normal crop.
                                push_tri(a, b, c);
                                mesh_tris += 1;
                            }
                        }
                    }

                    // Remap to used verts only so meshopt::simplify works cleanly on cropped mesh
                    let mut used_map: HashMap<u32, u32> = HashMap::new();
                    let mut sub_verts: Vec<f32> = Vec::new();
                    let mut sub_idx: Vec<u32> = Vec::with_capacity(cropped_tris.len());
                    for old_i in cropped_tris {
                        let ni = *used_map.entry(old_i).or_insert_with(|| {
                            let id = (sub_verts.len() / 3) as u32;
                            sub_verts.extend_from_slice(&verts[old_i as usize]);
                            id
                        });
                        sub_idx.push(ni);
                    }
                    let sub_vb: Vec<u8> = sub_verts.iter().flat_map(|f| f.to_le_bytes()).collect();
                    let final_idx = if sub_idx.len() > 3000 {
                        let adapter = meshopt::VertexDataAdapter::new(&sub_vb, 12, 0).expect("phys adapter");
                        // Clean topology-preserving simplify to ~25% of physics tris with tiny error
                        meshopt::simplify(
                            &sub_idx,
                            &adapter,
                            (sub_idx.len() / 4).max(3000),
                            0.0025,
                            meshopt::SimplifyOptions::None,
                            None,
                        )
                    } else {
                        sub_idx
                    };

                    for tri in final_idx.chunks_exact(3) {
                        let p0 = [
                            sub_verts[tri[0] as usize * 3],
                            sub_verts[tri[0] as usize * 3 + 1],
                            sub_verts[tri[0] as usize * 3 + 2],
                        ];
                        let p1 = [
                            sub_verts[tri[1] as usize * 3],
                            sub_verts[tri[1] as usize * 3 + 1],
                            sub_verts[tri[1] as usize * 3 + 2],
                        ];
                        let p2 = [
                            sub_verts[tri[2] as usize * 3],
                            sub_verts[tri[2] as usize * 3 + 1],
                            sub_verts[tri[2] as usize * 3 + 2],
                        ];
                        push_tri(p0, p1, p2);
                        mesh_tris += 1;
                    }
                }
            }

            // Solid convex hulls (buildings, walls, boxes, blocks)
            if let Some(hulls) = comp.get("m_Hulls").or_else(|| comp.get("m_hulls")).and_then(KvValue::as_array) {
                for h_entry in hulls {
                    let hull = h_entry.get("m_Hull").unwrap_or(h_entry);
                    if let Some(bounds) = hull.get("m_Bounds") {
                        let bmin = bounds.get("m_vMinBounds").and_then(kv_f32_slice);
                        let bmax = bounds.get("m_vMaxBounds").and_then(kv_f32_slice);
                        if let (Some(mn), Some(mx)) = (bmin, bmax) {
                            if mn.len() >= 3 && mx.len() >= 3 {
                                let cx = 0.5 * (mn[0] + mx[0]);
                                let cy = 0.5 * (mn[1] + mx[1]);
                                let cz = 0.5 * (mn[2] + mx[2]);
                                let bounds = [[mn[0], mn[1], mn[2]], [mx[0], mx[1], mx[2]]];
                                let deep_route = cz < -1500.0 && overlaps_bounds(bounds, &underground);
                                if !in_arena([cx, cy, cz]) && !deep_route {
                                    continue;
                                }
                                let sx = mx[0] - mn[0];
                                let sy = mx[1] - mn[1];
                                let sz = mx[2] - mn[2];
                                // Skip tiny prop/railing crumbs (< 64 units) so buildings & solid cover stay crisp & light
                                if sx.max(sy).max(sz) < 64.0 && !deep_route {
                                    continue;
                                }
                            }
                        }
                    }

                    let Some(KvValue::Binary(vp)) = hull.get("m_VertexPositions") else { continue };
                    let Some(KvValue::Binary(faces)) = hull.get("m_Faces") else { continue };
                    let Some(KvValue::Binary(edges)) = hull.get("m_Edges") else { continue };

                    let pts: Vec<[f32; 3]> = vp
                        .chunks_exact(12)
                        .map(|c| [
                            f32::from_le_bytes(c[0..4].try_into().unwrap()),
                            f32::from_le_bytes(c[4..8].try_into().unwrap()),
                            f32::from_le_bytes(c[8..12].try_into().unwrap()),
                        ])
                        .collect();
                    let centroid = if !pts.is_empty() {
                        let mut s = [0.0f32; 3];
                        for p in &pts {
                            s[0] += p[0];
                            s[1] += p[1];
                            s[2] += p[2];
                        }
                        let inv = 1.0 / pts.len() as f32;
                        [s[0] * inv, s[1] * inv, s[2] * inv]
                    } else {
                        [0.0; 3]
                    };
                    let edge_count = edges.len() / 4;

                    for &start_edge_u8 in faces {
                        let start_edge = start_edge_u8 as usize;
                        if start_edge >= edge_count {
                            continue;
                        }
                        let mut poly: Vec<[f32; 3]> = Vec::with_capacity(8);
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
                            for k in 1..poly.len() - 1 {
                                let p0 = poly[0];
                                let mut p1 = poly[k];
                                let mut p2 = poly[k + 1];
                                // Guarantee outward CCW winding relative to hull centroid for clean FrontSide culling
                                let ux = p1[0] - p0[0];
                                let uy = p1[1] - p0[1];
                                let uz = p1[2] - p0[2];
                                let vx = p2[0] - p0[0];
                                let vy = p2[1] - p0[1];
                                let vz = p2[2] - p0[2];
                                let nx = uy * vz - uz * vy;
                                let ny = uz * vx - ux * vz;
                                let nz = ux * vy - uy * vx;
                                let tx = (p0[0] + p1[0] + p2[0]) / 3.0 - centroid[0];
                                let ty = (p0[1] + p1[1] + p2[1]) / 3.0 - centroid[1];
                                let tz = (p0[2] + p1[2] + p2[2]) / 3.0 - centroid[2];
                                if nx * tx + ny * ty + nz * tz < 0.0 {
                                    std::mem::swap(&mut p1, &mut p2);
                                }
                                push_tri(p0, p1, p2);
                                hull_tris += 1;
                            }
                        }
                    }
                }
            }
        }

        let out_verts = all_positions.len() / 3;
        println!(
            "Physics solid export: mesh_tris={}, hull_tris={}, total_tris={}, verts={}",
            mesh_tris,
            hull_tris,
            mesh_tris + hull_tris,
            out_verts
        );

        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for p in all_positions.chunks_exact(3) {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }

        let mut bin: Vec<u8> = Vec::new();
        let pos_off = bin.len();
        for v in &all_positions { bin.extend_from_slice(&v.to_le_bytes()); }
        let pos_len = bin.len() - pos_off;

        let col_off = bin.len();
        for c in all_colors.chunks_exact(3) {
            bin.push((c[0].clamp(0.0, 1.0) * 255.0).round() as u8);
            bin.push((c[1].clamp(0.0, 1.0) * 255.0).round() as u8);
            bin.push((c[2].clamp(0.0, 1.0) * 255.0).round() as u8);
            bin.push(255u8);
        }
        let col_len = bin.len() - col_off;

        let idx_off = bin.len();
        for &i in &all_indices { bin.extend_from_slice(&i.to_le_bytes()); }
        let idx_len = bin.len() - idx_off;
        while bin.len() % 4 != 0 { bin.push(0); }

        let gltf = serde_json::json!({
            "asset": { "version": "2.0", "generator": "deadlock-map-extractor-phys" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "mesh": 0, "name": "dl_midtown_phys" }],
            "materials": [{
                "name": "vertex_avg",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
                    "metallicFactor": 0.05,
                    "roughnessFactor": 0.92
                }
            }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0, "COLOR_0": 1 },
                    "indices": 2,
                    "material": 0
                }]
            }],
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len, "target": 34962 },
                { "buffer": 0, "byteOffset": col_off, "byteLength": col_len, "target": 34962 },
                { "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len, "target": 34963 }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": out_verts, "type": "VEC3", "min": min, "max": max },
                { "bufferView": 1, "componentType": 5121, "normalized": true, "count": out_verts, "type": "VEC4" },
                { "bufferView": 2, "componentType": 5125, "count": all_indices.len(), "type": "SCALAR" }
            ]
        });

        let mut json_bytes = serde_json::to_vec(&gltf)?;
        while json_bytes.len() % 4 != 0 { json_bytes.push(0x20); }
        let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut f = File::create(out_path)?;
        f.write_all(b"glTF")?;
        f.write_all(&2u32.to_le_bytes())?;
        f.write_all(&(total_len as u32).to_le_bytes())?;
        f.write_all(&(json_bytes.len() as u32).to_le_bytes())?;
        f.write_all(&0x4E4F534Au32.to_le_bytes())?;
        f.write_all(&json_bytes)?;
        f.write_all(&(bin.len() as u32).to_le_bytes())?;
        f.write_all(&0x004E4942u32.to_le_bytes())?;
        f.write_all(&bin)?;
        println!("Wrote {} ({} bytes)", out_path, total_len);
        return Ok(());
    }

    let n0_bytes = map_vpk.extract_entry("maps/dl_midtown/worldnodes/n0.vwnod_c")?;
    let n0_res = Resource::parse(n0_bytes)?;
    let n0_kv = kv3::parse(n0_res.block_bytes("DATA").context("n0 DATA")?)?;

    if mode == "inspect" {
        if let Some(arr) = n0_kv.get("m_aggregateSceneObjects").and_then(KvValue::as_array) {
            println!("m_aggregateSceneObjects count: {}", arr.len());
            for (i, item) in arr.iter().take(3).enumerate() {
                println!("agg[{}] = {:#?}", i, item);
            }
        }
        if let Some(arr) = n0_kv.get("m_sceneObjects").and_then(KvValue::as_array) {
            println!("m_sceneObjects count: {}", arr.len());
            for (i, item) in arr.iter().take(2).enumerate() {
                println!("sceneObj[{}] = {:#?}", i, item);
            }
        }
        return Ok(());
    }

    let out_path = args
        .get(2)
        .map(String::as_str)
        .unwrap_or(r"D:\GitHub2\deadlock-multiviewer\web\data\dl_midtown_simple.glb");

    // Extract all m_aggregateSceneObjects + m_sceneObjects
    let mut mat_color_cache: HashMap<String, [f32; 3]> = HashMap::new();
    let mut model_entries: Vec<(String, [f32; 16], [f32; 3])> = Vec::new();

    let parse_xform = |obj: &KvValue| -> [f32; 16] {
        let ident = [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ];
        let Some(rows) = obj.get("m_vTransform").and_then(KvValue::as_array) else {
            return ident;
        };
        if rows.len() == 3 {
            if let (Some(r0), Some(r1), Some(r2)) = (
                kv_f32_slice(&rows[0]),
                kv_f32_slice(&rows[1]),
                kv_f32_slice(&rows[2]),
            ) {
                if r0.len() >= 4 && r1.len() >= 4 && r2.len() >= 4 {
                    return [
                        r0[0], r0[1], r0[2], r0[3], //
                        r1[0], r1[1], r1[2], r1[3], //
                        r2[0], r2[1], r2[2], r2[3], //
                        0.0, 0.0, 0.0, 1.0,
                    ];
                }
            }
        }
        if let Some(v) = obj.get("m_vTransform").and_then(kv_f32_slice) {
            if v.len() >= 12 {
                return [
                    v[0], v[1], v[2], v[3], //
                    v[4], v[5], v[6], v[7], //
                    v[8], v[9], v[10], v[11], //
                    0.0, 0.0, 0.0, 1.0,
                ];
            }
        }
        ident
    };

    let parse_tint = |obj: &KvValue| -> [f32; 3] {
        if let Some(arr) = obj.get("m_vTintColor").and_then(kv_f32_slice) {
            if arr.len() >= 3 {
                let scale = if arr[0] > 1.5 || arr[1] > 1.5 || arr[2] > 1.5 {
                    1.0 / 255.0
                } else {
                    1.0
                };
                return [arr[0] * scale, arr[1] * scale, arr[2] * scale];
            }
        }
        [1.0, 1.0, 1.0]
    };

    if let Some(arr) = n0_kv.get("m_aggregateSceneObjects").and_then(KvValue::as_array) {
        for obj in arr {
            let has_frags = obj
                .get("m_fragmentTransforms")
                .and_then(KvValue::as_array)
                .is_some_and(|a| !a.is_empty());
            if has_frags {
                continue;
            }
            if let Some(m) = kv_str(obj, "m_renderableModel") {
                model_entries.push((m.to_string(), parse_xform(obj), parse_tint(obj)));
            }
        }
    }
    if let Some(arr) = n0_kv.get("m_sceneObjects").and_then(KvValue::as_array) {
        for obj in arr {
            if let Some(m) = kv_str(obj, "m_renderableModel") {
                model_entries.push((m.to_string(), parse_xform(obj), parse_tint(obj)));
            }
        }
    }

    println!("Total worldnode objects queued: {}", model_entries.len());

    let mut all_positions: Vec<f32> = Vec::new();
    let mut all_normals: Vec<f32> = Vec::new();
    let mut all_colors: Vec<f32> = Vec::new();
    let mut all_indices: Vec<u32> = Vec::new();

    let mut decoded_models = 0usize;
    let mut failed_models = 0usize;
    let mut total_src_tris = 0usize;
    let mut total_out_tris = 0usize;

    for (model_ref, xf, obj_tint) in model_entries {
        let mut norm = model_ref.replace('\\', "/").to_ascii_lowercase();
        if !norm.ends_with("_c") && norm.ends_with(".vmdl") {
            norm.push_str("_c");
        }
        // Skip decorative foliage/decals/skybox/blackout shells to keep map clean & fast
        if norm.contains("foliage")
            || norm.contains("grass")
            || norm.contains("ivy")
            || norm.contains("skybox")
            || norm.contains("_mt_black")
            || norm.contains("cloud")
            || norm.contains("decal")
        {
            continue;
        }

        let bytes = map_vpk
            .extract_entry(&norm)
            .or_else(|_| pak_vpk.extract_entry(&norm));
        let Ok(bytes) = bytes else {
            failed_models += 1;
            continue;
        };
        let Ok(res) = Resource::parse(bytes) else {
            failed_models += 1;
            continue;
        };

        let mat_paths = source2_model::vmesh::referenced_materials(&res);
        let avg_color = if let Some(first_mat) = mat_paths.first() {
            *mat_color_cache
                .entry(first_mat.clone())
                .or_insert_with(|| read_material_avg_color(&pak_vpk, &map_vpk, first_mat))
        } else {
            [0.55, 0.55, 0.58]
        };

        let render_model = match source2_model::vmesh::decode_embedded_model_render_model_from_resource(&res, &[]) {
            Ok(m) => m,
            Err(_) => {
                failed_models += 1;
                continue;
            }
        };

        decoded_models += 1;
        let final_color = [
            (avg_color[0] * obj_tint[0]).clamp(0.03, 1.0),
            (avg_color[1] * obj_tint[1]).clamp(0.03, 1.0),
            (avg_color[2] * obj_tint[2]).clamp(0.03, 1.0),
        ];

        for prim in &render_model.primitives {
            let vcount = prim.positions.len() / 3;
            let icount = prim.indices.len();
            if vcount < 3 || icount < 3 {
                continue;
            }
            let src_tris = icount / 3;
            total_src_tris += src_tris;

            // Simplify aggressively with simplify_sloppy: hits target triangle count across UV seams
            let target_indices = if src_tris > 12 {
                ((src_tris as f32 * 0.008).max(8.0) as usize) * 3
            } else {
                icount
            };

            let mut verts_bytes: Vec<u8> = Vec::with_capacity(vcount * 12);
            for p in prim.positions.chunks_exact(3) {
                verts_bytes.extend_from_slice(&p[0].to_le_bytes());
                verts_bytes.extend_from_slice(&p[1].to_le_bytes());
                verts_bytes.extend_from_slice(&p[2].to_le_bytes());
            }

            let simplified_indices = if target_indices < icount {
                let adapter = meshopt::VertexDataAdapter::new(&verts_bytes, 12, 0)
                    .expect("vertex adapter");
                meshopt::simplify_sloppy(
                    &prim.indices,
                    &adapter,
                    target_indices,
                    0.08,
                    None,
                )
            } else {
                prim.indices.clone()
            };

            if simplified_indices.len() < 3 {
                continue;
            }
            total_out_tris += simplified_indices.len() / 3;

            let mut remap: HashMap<u32, u32> = HashMap::new();
            let base_out_vert = (all_positions.len() / 3) as u32;

            for &idx in &simplified_indices {
                let local_new = if let Some(&mapped) = remap.get(&idx) {
                    mapped
                } else {
                    let i = idx as usize;
                    let px = prim.positions[i * 3];
                    let py = prim.positions[i * 3 + 1];
                    let pz = prim.positions[i * 3 + 2];

                    // Transform Source 2 row-major 3x4
                    let wx = xf[0] * px + xf[1] * py + xf[2] * pz + xf[3];
                    let wy = xf[4] * px + xf[5] * py + xf[6] * pz + xf[7];
                    let wz = xf[8] * px + xf[9] * py + xf[10] * pz + xf[11];

                    let (nx, ny, nz) = if let Some(norms) = &prim.normals {
                        let ax = norms[i * 3];
                        let ay = norms[i * 3 + 1];
                        let az = norms[i * 3 + 2];
                        let rx = xf[0] * ax + xf[1] * ay + xf[2] * az;
                        let ry = xf[4] * ax + xf[5] * ay + xf[6] * az;
                        let rz = xf[8] * ax + xf[9] * ay + xf[10] * az;
                        let len = (rx * rx + ry * ry + rz * rz).sqrt().max(1e-6);
                        (rx / len, ry / len, rz / len)
                    } else {
                        (0.0, 0.0, 1.0)
                    };

                    // Keep raw Source 2 coordinates (X right, Y forward, Z up) so we match demo coords 1:1!
                    all_positions.extend_from_slice(&[wx, wy, wz]);
                    all_normals.extend_from_slice(&[nx, ny, nz]);
                    all_colors.extend_from_slice(&final_color);

                    let new_idx = (all_positions.len() / 3) as u32 - 1 - base_out_vert;
                    remap.insert(idx, new_idx);
                    new_idx
                };
                all_indices.push(base_out_vert + local_new);
            }
        }
    }

    let out_verts = all_positions.len() / 3;
    println!(
        "Decoded models: {}, failed: {}, src tris: {}, simplified tris: {}, verts: {}",
        decoded_models, failed_models, total_src_tris, total_out_tris, out_verts
    );

    // Compute bounds
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for p in all_positions.chunks_exact(3) {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }

    // Build minimal single-primitive GLB
    let mut bin: Vec<u8> = Vec::new();
    let pos_off = bin.len();
    for v in &all_positions {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let pos_len = bin.len() - pos_off;

    let norm_off = bin.len();
    for v in &all_normals {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let norm_len = bin.len() - norm_off;

    let col_off = bin.len();
    for v in &all_colors {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let col_len = bin.len() - col_off;

    let idx_off = bin.len();
    for &i in &all_indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;

    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let gltf = serde_json::json!({
        "asset": { "version": "2.0", "generator": "deadlock-map-extractor" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "dl_midtown_simple" }],
        "materials": [{
            "name": "vertex_avg",
            "pbrMetallicRoughness": {
                "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
                "metallicFactor": 0.05,
                "roughnessFactor": 0.92
            }
        }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0, "NORMAL": 1, "COLOR_0": 2 },
                "indices": 3,
                "material": 0
            }]
        }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len, "target": 34962 },
            { "buffer": 0, "byteOffset": norm_off, "byteLength": norm_len, "target": 34962 },
            { "buffer": 0, "byteOffset": col_off, "byteLength": col_len, "target": 34962 },
            { "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len, "target": 34963 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": out_verts, "type": "VEC3", "min": min, "max": max },
            { "bufferView": 1, "componentType": 5126, "count": out_verts, "type": "VEC3" },
            { "bufferView": 2, "componentType": 5126, "count": out_verts, "type": "VEC3" },
            { "bufferView": 3, "componentType": 5125, "count": all_indices.len(), "type": "SCALAR" }
        ]
    });

    let mut json_bytes = serde_json::to_vec(&gltf)?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(0x20);
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut f = File::create(out_path)?;
    f.write_all(b"glTF")?;
    f.write_all(&2u32.to_le_bytes())?;
    f.write_all(&(total_len as u32).to_le_bytes())?;
    f.write_all(&(json_bytes.len() as u32).to_le_bytes())?;
    f.write_all(&0x4E4F534Au32.to_le_bytes())?;
    f.write_all(&json_bytes)?;
    f.write_all(&(bin.len() as u32).to_le_bytes())?;
    f.write_all(&0x004E4942u32.to_le_bytes())?;
    f.write_all(&bin)?;

    println!("Wrote {} ({} bytes)", out_path, total_len);
    Ok(())
}
