//! Compare the two cull paths before Hi-Z. Candidate counts are not visible-pixel counts.
use super::*;
use bevy::{
    camera::{CameraProjection, primitives::Aabb},
    math::Affine3A,
};

fn synthetic() -> ClusterCullData {
    let point = |index: u32, x: f32, z: f32, masked: bool| ClusterEntry {
        min: [x, -0.5, z - 1.0],
        max: [x + 1.0, 0.5, z],
        lod0_first: index * 6,
        lod0_count: 6,
        lod1_first: 90 + index * 3,
        lod1_count: 3,
        vis_start: 0,
        vis_count: u32::from(masked),
        base_vertex: 17,
        normal_cone: [0, 0, 0, 127],
    };
    let mixed = ClusterMacroBlock {
        min: [-1., -0.5, -131.],
        max: [61., 0.5, 6.],
        cluster_start: 0,
        cluster_count: 5,
        vis_start: 0,
        vis_count: 1,
    };
    ClusterCullData {
        materials: vec![ClusterMaterialCpu {
            page_id: AssetId::default(),
            mask: false,
            double_sided: true,
            depth_bias: 0,
            render_kind: ClusterRenderKind::Surface,
            overlay_rank: 0,
            macro_start: 0,
            macro_count: 2,
        }],
        macro_blocks: vec![
            mixed,
            ClusterMacroBlock {
                min: [0., -0.5, -33.],
                max: [1., 0.5, -32.],
                cluster_start: 5,
                cluster_count: 1,
                ..mixed
            },
        ],
        clusters: vec![
            point(0, -1., -10., false), // unmasked, near
            point(1, -1., -10., true),  // adjacent span, masked
            point(2, -1., 6., false),   // behind
            point(3, 60., -12., false), // off-screen
            point(4, 0., -130., false), // past Grid range
            point(5, 0., -32., true),   // independent, fully masked block
        ],
        vis_masks: vec![VisWordMask {
            word: 5,
            _pad: 0,
            mask: 8,
        }],
        vis: VoxelVisibility::from_parts(
            0,
            0,
            [0.; 3],
            [0.; 3],
            64.,
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ),
    }
}

#[test]
fn parent_pvs_cannot_override_a_child_without_visibility_data() {
    let mut scene = synthetic();
    let frustum = PerspectiveProjection::default().compute_frustum(&GlobalTransform::IDENTITY);
    let mut pvs = [0; 128];
    pvs[5] = 4;
    assert!(!vis_intersects(&pvs, &scene.vis_masks));
    let mut out = Vec::new();
    cull_material_clusters(
        &scene,
        Vec3::ZERO,
        &frustum,
        96.5_f32.powi(2),
        LOD1_DIST_SQ,
        true,
        &pvs,
        0,
        &mut out,
    );
    assert!(out.is_empty(), "old masked parent discarded child #0");
    preserve_unmasked_children(&mut scene.macro_blocks, &scene.clusters);
    assert_eq!(scene.macro_blocks[0].vis_count, 0);
    assert_eq!(scene.macro_blocks[1].vis_count, 1);

    for (has_pvs, bits) in [(true, 4), (true, 8), (false, 0)] {
        pvs[5] = bits;
        for (limit, lod_sq) in [(96.5_f32, LOD1_DIST_SQ), (181.5, f32::INFINITY)] {
            // Reference deliberately ignores parent acceleration and uses Bevy OBBs.
            let expected: Vec<_> = scene
                .clusters
                .iter()
                .filter_map(|c| {
                    let lo = Vec3::from_array(c.min);
                    let hi = Vec3::from_array(c.max);
                    let d2 = Vec3::ZERO.clamp(lo, hi).length_squared();
                    if d2 > limit * limit
                        || !frustum.intersects_obb(
                            &Aabb::from_min_max(lo, hi),
                            &Affine3A::IDENTITY,
                            true,
                            false,
                        )
                        || (has_pvs && c.vis_count != 0 && bits & 8 == 0)
                    {
                        return None;
                    }
                    Some(if d2 > lod_sq {
                        (c.lod1_first, c.lod1_count)
                    } else {
                        (c.lod0_first, c.lod0_count)
                    })
                })
                .collect();
            let mut candidates = Vec::new();
            cull_material_clusters_candidates(
                &scene,
                0,
                0,
                Vec3::ZERO,
                &frustum,
                limit * limit,
                lod_sq,
                has_pvs,
                &pvs,
                0,
                &mut Vec::new(),
                &mut candidates,
            );
            assert_eq!(
                candidates
                    .iter()
                    .map(|c| (c.first_index, c.index_count))
                    .collect::<Vec<_>>(),
                expected
            );
            out.clear();
            cull_material_clusters(
                &scene,
                Vec3::ZERO,
                &frustum,
                limit * limit,
                lod_sq,
                has_pvs,
                &pvs,
                0,
                &mut out,
            );
            let ranges = |(first, count): (u32, u32)| first..first + count;
            assert!(out.iter().all(|arg| arg[3] == 17));
            assert!(
                out.iter()
                    .flat_map(|arg| ranges((arg[2], arg[0])))
                    .eq(expected.into_iter().flat_map(ranges))
            );
        }
    }
}

#[test]
#[ignore = "read existing DM_MAP_AUDIT_INPUT clusters.bin, sibling vis.bin, and DM_PVS_POSES JSON"]
fn compare_cached_pvs_to_flat_visibility() {
    use crate::preview_clusters_format::PreviewClustersArchive;
    use std::{fs::File, io::BufReader, path::PathBuf};
    let path =
        PathBuf::from(std::env::var_os("DM_MAP_AUDIT_INPUT").expect("existing clusters.bin"));
    let vis = VoxelVisibility::read_from(&mut BufReader::new(
        File::open(path.with_file_name("vis.bin")).unwrap(),
    ))
    .unwrap();
    let archive =
        PreviewClustersArchive::read_raw_from(&mut BufReader::new(File::open(path).unwrap()))
            .unwrap();
    drop((archive.index_bytes, archive.vertex_bytes));
    let ranks = overlay_ranks(&archive.materials);
    let mut scene = ClusterCullData {
        materials: archive
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| ClusterMaterialCpu {
                page_id: AssetId::default(),
                mask: m.mask,
                double_sided: m.double_sided,
                depth_bias: m.depth_bias,
                render_kind: match m.overlay {
                    None => ClusterRenderKind::Surface,
                    Some(o) if o.write_occlusion => ClusterRenderKind::OverlayWritesOcclusion,
                    Some(_) => ClusterRenderKind::Overlay,
                },
                overlay_rank: ranks[i],
                macro_start: m.macro_start as usize,
                macro_count: m.macro_count as usize,
            })
            .collect(),
        macro_blocks: archive.macro_blocks,
        clusters: archive.clusters,
        vis_masks: archive.vis_masks,
        vis,
    };
    type CameraSample = (u32, u8, [f32; 3], [f32; 3]);
    let poses: Vec<CameraSample> = serde_json::from_reader(
        File::open(std::env::var_os("DM_PVS_POSES").expect("poses JSON")).unwrap(),
    )
    .unwrap();
    assert!(!poses.is_empty());
    let mut normalized = scene.macro_blocks.clone();
    preserve_unmasked_children(&mut normalized, &scene.clusters);
    let mut flat = scene.macro_blocks.clone();
    for b in &mut flat {
        b.vis_count = 0;
    }
    let mut changed = 0;
    for (b, old) in normalized.iter().zip(&scene.macro_blocks) {
        changed += usize::from(b.vis_count != old.vis_count);
        let children =
            &scene.clusters[b.cluster_start as usize..(b.cluster_start + b.cluster_count) as usize];
        let parent = &scene.vis_masks[b.vis_start as usize..(b.vis_start + b.vis_count) as usize];
        for child in children {
            for axis in 0..3 {
                assert!(b.min[axis] <= child.min[axis] && child.max[axis] <= b.max[axis]);
            }
            if parent.is_empty() {
                continue;
            }
            assert_ne!(child.vis_count, 0);
            for w in &scene.vis_masks
                [child.vis_start as usize..(child.vis_start + child.vis_count) as usize]
            {
                assert!(
                    parent
                        .iter()
                        .any(|p| p.word == w.word && (p.mask & w.mask) == w.mask)
                );
            }
        }
    }
    eprintln!(
        "checked {} macros, {} clusters; relaxed {} parents",
        normalized.len(),
        scene.clusters.len(),
        changed
    );
    for focus in [false, true] {
        let (fov, aspect, dist, lod) = if focus {
            (63_f32, 16. / 9., 180_f32, f32::INFINITY)
        } else {
            (67., 1.6, 95., LOD1_DIST_SQ)
        };
        let projection = PerspectiveProjection {
            fov: fov.to_radians(),
            aspect_ratio: aspect,
            near: 0.1,
            far: dist,
            ..default()
        };
        let limit = (dist + 1.5).powi(2);
        let mut totals = [0_u64; 6];
        let mut deltas = Vec::new();
        let mut witness = None;
        let mut changed_views = 0;
        let mut pvs = [0; 128];
        for &(tick, slot, origin, forward) in &poses {
            assert!((1..=12).contains(&slot));
            let eye = Vec3::from_array(origin);
            let ray = Vec3::from_array(forward);
            let frustum = projection.compute_frustum(&GlobalTransform::from(
                Transform::from_translation(eye).looking_to(ray, Vec3::Y),
            ));
            let has = compute_pvs_words(&scene, eye, ray, &mut pvs);
            let collect = |data: &ClusterCullData| {
                let mut candidates = Vec::new();
                let mut tmp = Vec::new();
                let mut args = Vec::new();
                for i in 0..data.materials.len() {
                    cull_material_clusters_candidates(
                        data,
                        u32::from(slot) - 1,
                        i as u32,
                        eye,
                        &frustum,
                        limit,
                        lod,
                        has,
                        &pvs,
                        i,
                        &mut tmp,
                        &mut candidates,
                    );
                    cull_material_clusters(
                        data, eye, &frustum, limit, lod, has, &pvs, i, &mut args,
                    );
                }
                let tris = candidates
                    .iter()
                    .map(|c| u64::from(c.index_count) / 3)
                    .sum::<u64>();
                assert_eq!(tris, args.iter().map(|a| u64::from(a[0]) / 3).sum::<u64>());
                (candidates, tris, args.len() as u64)
            };
            let (before, t0, d0) = collect(&scene);
            std::mem::swap(&mut scene.macro_blocks, &mut normalized);
            let (after, t1, d1) = collect(&scene);
            std::mem::swap(&mut scene.macro_blocks, &mut normalized);
            // No parent mask at all: this is the flat per-cluster PVS oracle.
            std::mem::swap(&mut scene.macro_blocks, &mut flat);
            let (reference, _, _) = collect(&scene);
            std::mem::swap(&mut scene.macro_blocks, &mut flat);
            let n0 = before.len() as u64;
            let n1 = after.len() as u64;
            let mut ids = vec![0u8; scene.clusters.len()];
            for c in &before {
                ids[c.cluster_id as usize] |= 1;
            }
            for c in &after {
                ids[c.cluster_id as usize] |= 2;
            }
            for c in &reference {
                ids[c.cluster_id as usize] |= 4;
            }
            assert_eq!(n1, reference.len() as u64);
            for (id, flags) in ids.into_iter().enumerate() {
                assert!(
                    matches!(flags, 0 | 6 | 7),
                    "cluster {id}: incorrect candidates {flags} at {tick}/{slot}"
                );
                if flags == 6 {
                    assert_eq!(scene.clusters[id].vis_count, 0);
                }
            }
            assert!(n1 >= n0 && t1 >= t0);
            if n1 > n0 {
                changed_views += 1;
            }
            if n1 > n0 && witness.is_none() {
                witness = Some((tick, slot, n1 - n0, t1 - t0));
            }
            totals[0] += n0;
            totals[1] += t0;
            totals[2] += n1;
            totals[3] += t1;
            totals[4] += d0;
            totals[5] += d1;
            deltas.push(t1 - t0);
        }
        deltas.sort_unstable();
        eprintln!(
            "focus={focus} views={} changed_views={changed_views} [before clusters, triangles, after clusters, triangles, CPU draws before, after]={totals:?} p95 added triangles={} max={} first={witness:?}",
            deltas.len(),
            deltas[deltas.len() * 95 / 100],
            deltas.last().unwrap()
        );
    }
}
