// Tests for the real Grid bake/rewind, not a GPU readback or a client reference.
fn attr_colors(mesh: &Mesh) -> Option<&[[f32; 4]]> {
    match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(v)) => Some(v),
        None => None,
        _ => panic!("unexpected attribute format"),
    }
}

#[test]
fn shared_breakable_material_retains_alpha_and_supplies_white_only_where_needed() {
    fn build(color: Option<[f32; 4]>, h: Handle<GridActorMaterial>) -> BakedStaticPart {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD,
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        );
        if let Some(c) = color {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![c; 3]);
        }
        extract_static_part(&mesh, h, Mat4::IDENTITY, None).unwrap()
    }
    let rgba = [0.1, 0.2, 0.3, 0.35];
    let alpha = build(Some(rgba), MA);
    let implicit = build(None, MA);
    let white = build(Some([1.; 4]), MB);
    assert_eq!(alpha.colors.as_deref().unwrap(), &[rgba; 3]);
    assert!(implicit.colors.is_none() && white.colors.is_none());
    let models = HashMap::from([(
        (A.id(), true),
        Some(BakedGridModel::Breakable(BakedBreakableModel {
            parts: vec![alpha, implicit, white],
        })),
    )]);
    let mut w = World::new();
    let mut meshes = Assets::<Mesh>::default();
    report(
        &[(5, 4, 91, A, Transform::IDENTITY)],
        &mut Default::default(),
        &mut w,
        &mut meshes,
        &models,
        true,
    );
    let mut count = 0;
    for (h, m) in w
        .query::<(&Mesh3d, &MeshMaterial3d<GridActorMaterial>)>()
        .iter(&w)
    {
        let c = attr_colors(meshes.get(&h.0).unwrap());
        if m.0.id() == MA.id() {
            assert_eq!(c.unwrap(), &[rgba, rgba, rgba, [1.; 4], [1.; 4], [1.; 4]]);
        } else {
            assert_eq!(m.0.id(), MB.id());
            assert!(c.is_none());
        }
        count += 1;
    }
    assert_eq!(count, 2);
}

#[test]
#[ignore = "set DMV_BREAKABLE_GRID_GLB to the supplied item_container-grid.glb; CPU geometry only"]
fn mounted_item_container_rgba_and_recorded_rewind_match_the_fresh_geometry() -> anyhow::Result<()>
{
    use serde_json::Value;
    let path = std::env::var("DMV_BREAKABLE_GRID_GLB")?;
    let b = std::fs::read(path)?;
    assert_eq!(&b[..4], b"glTF");
    assert_eq!(b.len(), 472_672);
    let u32at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(u32at(4), 2);
    assert_eq!(u32at(8), b.len());
    assert_eq!(&b[16..20], b"JSON");
    let end = 20 + u32at(12);
    let doc: Value = serde_json::from_slice(&b[20..end])?;
    assert_eq!(end + 8 + u32at(end), b.len());
    assert_eq!(&b[end + 4..end + 8], b"BIN\0");
    // This exact mounted primitive is rigid, single identity node, no skin/matrix.
    // Do not silently use this fixture reader on arbitrary glTF layouts.
    assert_eq!(doc["scenes"][0]["nodes"], serde_json::json!([0, 1]));
    for (i, n) in doc["nodes"].as_array().unwrap().iter().enumerate() {
        assert_eq!(n["mesh"].as_u64(), Some(i as u64));
        for key in ["skin", "matrix", "translation", "rotation", "scale"] {
            assert!(n.get(key).is_none());
        }
    }
    let bytes = |idx: &Value, kind: &str, component: u64, len: usize| {
        let a = &doc["accessors"][idx.as_u64().unwrap() as usize];
        let v = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        assert_eq!(a["type"], kind);
        assert_eq!(a["componentType"], component);
        assert_eq!(v["buffer"], 0);
        assert!(a.get("sparse").is_none());
        assert_eq!(
            v.get("byteStride")
                .and_then(Value::as_u64)
                .unwrap_or(len as u64),
            len as u64
        );
        let count = a["count"].as_u64().unwrap() as usize;
        let off = a["byteOffset"].as_u64().unwrap_or(0) as usize;
        assert!(off + count * len <= v["byteLength"].as_u64().unwrap() as usize);
        let start = end + 8 + v["byteOffset"].as_u64().unwrap_or(0) as usize + off;
        &b[start..start + count * len]
    };
    fn f32s<const N: usize>(data: &[u8]) -> Vec<[f32; N]> {
        data.chunks_exact(4 * N)
            .map(|p| {
                std::array::from_fn(|i| f32::from_le_bytes(p[4 * i..4 * i + 4].try_into().unwrap()))
            })
            .collect()
    }
    let mut parts = vec![];
    let mut source_colors = 0;
    let mut baked_colors = 0;
    let mut baked_plain = 0;
    for m in doc["meshes"].as_array().unwrap() {
        for p in m["primitives"].as_array().unwrap() {
            let a = &p["attributes"];
            let mat = p["material"].as_u64().unwrap();
            let pos = f32s::<3>(bytes(&a["POSITION"], "VEC3", 5126, 12));
            let normals = f32s::<3>(bytes(&a["NORMAL"], "VEC3", 5126, 12));
            let uv = f32s::<2>(bytes(&a["TEXCOORD_0"], "VEC2", 5126, 8));
            let color = a.get("COLOR_0").map(|idx| {
                assert_eq!(
                    doc["accessors"][idx.as_u64().unwrap() as usize]["normalized"],
                    true
                );
                bytes(idx, "VEC4", 5121, 4)
                    .chunks_exact(4)
                    .map(|c| std::array::from_fn(|i| c[i] as f32 / 255.))
                    .collect::<Vec<[f32; 4]>>()
            });
            assert_eq!(color.is_some(), mat == 2);
            let mut mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::MAIN_WORLD,
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv.clone());
            if let Some(c) = &color {
                mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, c.clone());
            }
            mesh.insert_indices(Indices::U16(
                bytes(&p["indices"], "SCALAR", 5123, 2)
                    .chunks_exact(2)
                    .map(|a| u16::from_le_bytes(a.try_into().unwrap()))
                    .collect(),
            ));
            const MC: Handle<GridActorMaterial> =
                uuid_handle!("cbb7ea67-2fe2-41ae-9e95-9984d5b9c9b0");
            let handle = [MA, MB, MC][mat as usize].clone();
            let part = extract_static_part(&mesh, handle, Mat4::IDENTITY, None).unwrap();
            assert_eq!(part.colors.is_some(), color.is_some());
            if let Some(input) = color {
                assert_eq!(
                    doc["materials"][mat as usize]["name"],
                    "vertcolor_pbr_basic"
                );
                assert_eq!(input.len(), 3564);
                let mut keys = HashMap::<[u32; 5], HashSet<[u32; 4]>>::new();
                let mut distinct = HashSet::new();
                for ((p, uv), c) in pos.iter().zip(&uv).zip(&input) {
                    let key = [p[0], p[1], p[2], uv[0], uv[1]].map(f32::to_bits);
                    assert_ne!(*c, [1.; 4]);
                    distinct.insert(c.map(f32::to_bits));
                    keys.entry(key).or_default().insert(c.map(f32::to_bits));
                }
                assert_eq!(distinct.len(), 34);
                source_colors += input.len();
                let c = part.colors.as_ref().unwrap();
                assert!(c.len() < input.len());
                assert_eq!(part.positions.len(), c.len());
                baked_colors += c.len();
                for ((p, uv), rgba) in part.positions.iter().zip(&part.uvs).zip(c) {
                    let key = [p[0], p[1], p[2], uv[0], uv[1]].map(f32::to_bits);
                    assert!(keys[&key].contains(&rgba.map(f32::to_bits)));
                }
            } else {
                baked_plain += part.positions.len();
            }
            parts.push(part);
        }
    }
    let models = HashMap::from([(
        (A.id(), true),
        Some(BakedGridModel::Breakable(BakedBreakableModel { parts })),
    )]);
    // SourceTV 155670384 DEM at 39041 -> 20481. Three surviving full serial
    // identities, two only at early tick, two only at late tick. All observed
    // item_container IDs, 0.85 scale, full mesh mask. No player identities.
    let make = |i, s, p, y| {
        (
            i,
            s,
            0x66d9_d238_cd25_a0a5,
            A,
            Transform {
                translation: crate::spatial::world(p),
                rotation: crate::spatial::model_rotation([0., y, 0.]),
                scale: Vec3::splat(
                    0.85 * crate::spatial::SCALE * crate::animation::SOURCE_INCHES_PER_METER,
                ),
            },
        )
    };
    let stable = [
        make(1230, 965, [-4208., 1440., -144.], 135.),
        make(1241, 50, [3168., -4210., 725.], 270.),
        make(1242, 973, [3104., -4210., 725.], 270.00034),
    ];
    let early = [
        stable[0].clone(),
        stable[1].clone(),
        stable[2].clone(),
        make(1246, 749, [3072., -2272., 384.], 270.),
        make(1251, 80, [2291., -2410., 388.], 0.),
    ];
    let late = [
        stable[0].clone(),
        stable[1].clone(),
        stable[2].clone(),
        make(1183, 249, [3088., -1344., 2503.], 90.),
        make(1186, 240, [3088., -2428., 2503.], 270.),
    ];
    fn colored(w: &mut World, meshes: &Assets<Mesh>, expected: usize) -> Vec<[u32; 7]> {
        let mut out = vec![];
        let mut nv = 0;
        for (h, _) in w
            .query::<(&Mesh3d, &MeshMaterial3d<GridActorMaterial>)>()
            .iter(w)
        {
            let mesh = meshes.get(&h.0).unwrap();
            let Some(colors) = attr_colors(mesh) else {
                continue;
            };
            let pos = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            assert_eq!(colors.len(), pos.len());
            nv += pos.len();
            for i in mesh.indices().unwrap().iter() {
                let p = pos[i];
                let c = colors[i];
                out.push([p[0], p[1], p[2], c[0], c[1], c[2], c[3]].map(f32::to_bits));
            }
        }
        assert_eq!(nv, expected);
        out.sort_unstable();
        out
    }
    let mut w = World::new();
    let mut meshes = Assets::<Mesh>::default();
    let mut cache = BreakableChunks::default();
    let before = report(&late, &mut cache, &mut w, &mut meshes, &models, false);
    let after = report(&early, &mut cache, &mut w, &mut meshes, &models, true);
    let colors_after = colored(&mut w, &meshes, baked_colors * early.len());
    let mut fw = World::new();
    let mut fm = Assets::<Mesh>::default();
    let fresh = report(
        &early,
        &mut Default::default(),
        &mut fw,
        &mut fm,
        &models,
        false,
    );
    assert_ne!(before, after);
    assert_eq!(after, fresh);
    assert_eq!(
        colors_after,
        colored(&mut fw, &fm, baked_colors * early.len())
    );
    eprintln!(
        "real CPU mesh+rewind: source_rgba={source_colors}; retained_rgba={baked_colors}; noncolored_vertices={baked_plain} extra_bytes=0; additional_rgba_bytes/prop={}; sorted triangles={} (five recorded poses)",
        16 * baked_colors,
        after.len()
    );
    Ok(())
}
