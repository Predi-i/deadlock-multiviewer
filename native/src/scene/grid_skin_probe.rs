//! Offline A/B for exact indexed attributes emitted by tools/check-hero-lod.py.
//! No game assets are bundled. Never run in the default suite.
use super::*;

fn rows<T: bytemuck::Pod>(src: &mut &[u8], n: usize) -> Vec<T> {
    use std::io::Read;
    assert!(n <= src.len() / std::mem::size_of::<T>());
    let mut result = vec![T::zeroed(); n];
    src.read_exact(bytemuck::cast_slice_mut(&mut result))
        .unwrap();
    result
}

#[test]
#[ignore = "set DM_LOD_PROBE to a bounded local prepared-Grid fixture"]
fn measured_grid_skin_support() {
    let path = std::env::var_os("DM_LOD_PROBE").expect("set DM_LOD_PROBE");
    assert!(std::fs::metadata(&path).unwrap().len() <= 2_000_000);
    let bytes = std::fs::read(path).unwrap();
    let mut src = bytes.as_slice();
    assert!(!src.is_empty());
    while !src.is_empty() {
        let [part, vertices, count, uv] = rows::<[u32; 4]>(&mut src, 1)[0].map(|v| v as usize);
        let pos = rows::<[f32; 3]>(&mut src, vertices);
        let joints = rows::<[u16; 4]>(&mut src, vertices);
        let weights = rows::<[f32; 4]>(&mut src, vertices);
        let uvs = (uv == 1).then(|| rows::<[f32; 2]>(&mut src, vertices));
        let indices = rows::<u32>(&mut src, count);
        assert!(indices.iter().all(|&row| (row as usize) < vertices));
        let mut original = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        original.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos.clone());
        original.insert_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4(joints.clone()),
        );
        original.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, weights.clone());
        if let Some(uvs) = uvs {
            original.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        }
        // Sentinel value follows the same whole-row remap as all other attributes.
        let ids: Vec<_> = (0..vertices).map(|i| [i as f32, 0., 0., 0.]).collect();
        original.insert_attribute(Mesh::ATTRIBUTE_COLOR, ids);
        let locks = skin_support_locks(&original, &pos, &indices);
        let support = |used: &[bool]| {
            let mut bounds = std::collections::BTreeMap::new();
            for (i, _) in used.iter().enumerate().filter(|(_, active)| **active) {
                let mut lane = 0;
                for k in 1..4 {
                    if weights[i][k] > weights[i][lane] {
                        lane = k;
                    }
                }
                let point = Vec3::from_array(pos[i]);
                let entry = bounds.entry(joints[i][lane]).or_insert((point, point));
                entry.0 = entry.0.min(point);
                entry.1 = entry.1.max(point);
            }
            bounds
        };
        let mut indexed = vec![false; vertices];
        for &i in &indices {
            indexed[i as usize] = true;
        }
        let before = support(&indexed);
        original.insert_indices(Indices::U32(indices));
        for protect in [false, true] {
            let mut mesh = original.clone();
            let start = std::time::Instant::now();
            if protect {
                compact_grid_mesh(&mut mesh);
            } else {
                compact_grid_mesh_impl::<false>(&mut mesh);
            }
            let us = start.elapsed().as_micros();
            let a = |key| mesh.attribute(key).unwrap();
            let VertexAttributeValues::Float32x4(ids) = a(Mesh::ATTRIBUTE_COLOR) else {
                panic!()
            };
            let VertexAttributeValues::Float32x3(p) = a(Mesh::ATTRIBUTE_POSITION) else {
                panic!()
            };
            let VertexAttributeValues::Uint16x4(j) = a(Mesh::ATTRIBUTE_JOINT_INDEX) else {
                panic!()
            };
            let VertexAttributeValues::Float32x4(w) = a(Mesh::ATTRIBUTE_JOINT_WEIGHT) else {
                panic!()
            };
            let mut kept = vec![false; vertices];
            for i in mesh.indices().unwrap().iter() {
                let old = ids[i][0] as usize;
                kept[old] = true;
                assert_eq!((p[i], j[i], w[i]), (pos[old], joints[old], weights[old]));
            }
            let pins = locks.iter().filter(|&&b| b).count();
            let missing = locks.iter().zip(&kept).filter(|(l, k)| **l && !**k).count();
            let result = mesh.indices().unwrap().len() / 3;
            let after = support(&kept);
            let lost_roles = before.keys().filter(|key| !after.contains_key(*key)).count();
            let shrunk = before
                .iter()
                .filter(|(key, (lo, hi))| {
                    let old_diameter = lo.distance(*hi);
                    let new_diameter = after.get(*key).map_or(0.0, |(a, b)| a.distance(*b));
                    old_diameter > 1e-6 && new_diameter < old_diameter * 0.05
                })
                .count();
            eprintln!(
                "part={part} protected={protect} tris={}->{} pins={pins} lost={missing} absent={lost_roles} under_5pct={shrunk} preserved_input={} us={us}",
                count / 3,
                result,
                result == count / 3
            );
            if protect {
                assert_eq!(missing, 0);
                if pins > 0 {
                    assert_eq!(before, after);
                }
            }
        }
    }
}
