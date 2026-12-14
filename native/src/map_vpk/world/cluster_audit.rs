//! Test-only structural guard for existing packed map geometry. A bound
//! failure is proof of invalid imported geometry/culling, not of why a native
//! artist chose a particular trim, LOD or shape.
use crate::preview_clusters_format::{
    ClusterEntry, ClusterVertex, POS_SPAN, PreviewClustersArchive, decode_pos_21, encode_pos_21,
};
use std::io::BufReader;

const POSITION_EPS: f32 = 2. * POS_SPAN / 2_097_151.;

fn scan_bounds(
    clusters: &[ClusterEntry],
    vertices: &[ClusterVertex],
    indices: &[u16],
) -> Result<(usize, f32), (usize, &'static str)> {
    let mut triangles = 0;
    let mut longest_sq = 0f32;
    for (i,c) in clusters.iter().enumerate() {
        let bounds = |p: [f32;3]| {
            p.into_iter().enumerate().all(|(axis, x)| {
                let (lo, hi)=(c.min[axis], c.max[axis]);
                lo.is_finite() && hi.is_finite() && lo<=hi &&
                    x>=lo-POSITION_EPS && x<=hi+POSITION_EPS
            })
        };
        let lods = [(c.lod0_first, c.lod0_count), (c.lod1_first, c.lod1_count)];
        for (lod,(start,count)) in lods.into_iter().enumerate() {
            if count == 0 || (lod==1 && lods[0]==lods[1]) { continue; }
            if count % 3 != 0 {return Err((i,"partial primitive"));}
            let end = start.checked_add(count).ok_or((i,"index length overflow"))?;
            let slice = indices.get(start as usize..end as usize).ok_or((i,"indices out of range"))?;
            for triangle in slice.chunks_exact(3) {
                let mut points=[[0.;3];3];
                for (j,&index) in triangle.iter().enumerate() {
                    let k=usize::try_from(i64::from(c.base_vertex)+i64::from(index))
                        .map_err(|_|(i,"negative vertex"))?;
                    let vertex=vertices.get(k).ok_or((i,"vertex out of range"))?;
                    let pos=decode_pos_21(vertex.pos_packed);
                    if !bounds(pos) {return Err((i,"vertex escapes cluster bounds"));}
                    points[j]=pos;
                }
                for j in 0..3 {
                    let a=points[j]; let b=points[(j+1)%3];
                    let edge_sq=a.into_iter().zip(b).map(|(x,y)|(x-y)*(x-y)).sum::<f32>();
                    longest_sq=longest_sq.max(edge_sq);
                }
                triangles+=1;
            }
        }
    }
    Ok((triangles,longest_sq.sqrt()))
}

#[test]
fn packed_cluster_rejects_long_bridge_and_bad_ranges_but_not_rounding() {
    let vertex = |pos| ClusterVertex { pos_packed:encode_pos_21(pos), uv0:[0;2], uv1:[0;2], color:[255;4], norm_surf:0 };
    let vertices=[
        vertex([1.,2.,3.]),
        vertex([2.,2.,3.]),
        vertex([1.,3.,3.]),
        vertex([300.,5.,8.]),
    ];
    let c=ClusterEntry { min:[1.,2.,3.], max:[2.,3.,3.], lod0_first:0, lod0_count:3,
        lod1_first:0,lod1_count:3,vis_start:0,vis_count:0,base_vertex:0,normal_cone:[0;4] };
    let baseline=scan_bounds(&[c],&vertices,&[0,1,2]).unwrap();
    assert_eq!(baseline.0,1);
    assert!((baseline.1-2f32.sqrt()).abs()<2.*POSITION_EPS);
    assert_eq!(scan_bounds(&[c],&vertices,&[0,1,3]),Err((0,"vertex escapes cluster bounds")));
    assert_eq!(scan_bounds(&[c],&vertices,&[0,1,400]),Err((0,"vertex out of range")));
    assert_eq!(scan_bounds(&[c],&vertices,&[0,1]),Err((0,"indices out of range")));
    assert_eq!(scan_bounds(&[ClusterEntry{lod1_first:1,lod1_count:2,..c}],&vertices,&[0,1,2]),
        Err((0,"partial primitive")));
}

#[test]
#[ignore = "read-only check of explicit DM_MAP_AUDIT_INPUT clusters.bin; no rebuild"]
fn verify_existing_map_clusters_ranges_and_bounds() {
    let path=std::env::var_os("DM_MAP_AUDIT_INPUT").expect("explicit clusters.bin");
    let file=std::fs::File::open(path).unwrap();
    let archive=PreviewClustersArchive::read_from(&mut BufReader::new(file)).unwrap();
    let (triangles,longest_edge)=scan_bounds(&archive.clusters,&archive.vertices,&archive.indices).unwrap();
    assert!(triangles>0);
    eprintln!(
        "[MAP_BOUNDS] clusters={} vertices={} triangles={triangles} longest_edge_m={longest_edge}",
        archive.clusters.len(), archive.vertices.len()
    );
}
