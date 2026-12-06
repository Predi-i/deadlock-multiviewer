use bevy::{math::Vec3A, prelude::*};
use std::path::Path;

const CLEARANCE: f32 = 0.10;
const LEAF_MAX: usize = 8;

#[derive(Clone, Copy)]
struct BvhNode {
    min: Vec3A,
    max: Vec3A,
    left_or_first: u32,
    count: u32,
}

#[derive(Resource, Default)]
pub(super) struct CameraClip {
    triangles: Vec<[Vec3; 3]>,
    nodes: Vec<BvhNode>,
}

#[inline]
fn tri_bounds([a, b, c]: [Vec3; 3]) -> (Vec3A, Vec3A, Vec3A) {
    let a = Vec3A::from(a);
    let b = Vec3A::from(b);
    let c = Vec3A::from(c);
    (a.min(b).min(c), a.max(b).max(c), (a + b + c) * (1.0 / 3.0))
}

#[inline]
fn ray_aabb(origin: Vec3A, inv_dir: Vec3A, min: Vec3A, max: Vec3A, limit: f32) -> Option<f32> {
    let t0 = (min - origin) * inv_dir;
    let t1 = (max - origin) * inv_dir;
    let tsmall = t0.min(t1);
    let tbig = t0.max(t1);
    let tmin = tsmall.max_element().max(0.0);
    let tmax = tbig.min_element().min(limit);
    (tmin <= tmax && tmax >= 0.005).then_some(tmin)
}

impl CameraClip {
    pub(super) fn from_triangles(mut triangles: Vec<[Vec3; 3]>) -> Self {
        if triangles.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 16);
        build_bvh(&mut triangles, 0, &mut nodes);
        Self { triangles, nodes }
    }

    pub(super) fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        anyhow::ensure!(
            bytes.get(..4) == Some(b"DLC1"),
            "Unrecognized camera collision data"
        );
        let header = bytes
            .get(4..8)
            .ok_or_else(|| anyhow::anyhow!("Truncated camera collision header"))?;
        let count = u32::from_le_bytes(header.try_into()?) as usize;
        anyhow::ensure!(
            bytes.len() == 8 + count * 18,
            "Truncated camera collision geometry"
        );
        let mut triangles = Vec::with_capacity(count);
        for triangle in bytes[8..].chunks_exact(18) {
            let points = std::array::from_fn(|point| {
                crate::spatial::world(std::array::from_fn(|axis| {
                    let offset = point * 6 + axis * 2;
                    f32::from(i16::from_le_bytes([triangle[offset], triangle[offset + 1]]))
                }))
            });
            let [a, b, c] = points;
            if (b - a).cross(c - a).length_squared() < 1e-10 {
                continue;
            }
            triangles.push(points);
        }
        Ok(Self::from_triangles(triangles))
    }

    pub(super) fn camera_position(&self, origin: Vec3, desired: Vec3) -> Vec3 {
        let offset = desired - origin;
        let length = offset.length();
        if length < 0.01 {
            return desired;
        }
        let direction = offset / length;
        let mut nearest = self.cast_ray(origin, direction, length + CLEARANCE);
        // Whisker rays prevent the camera near-plane from clipping corners, doorways, or ivy.
        let right = direction.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = right.cross(direction).normalize_or(Vec3::Y);
        let whisker = 0.34;
        for spread in [right * whisker, -right * whisker, up * whisker, -up * whisker] {
            let whisker_offset = offset + spread;
            let whisker_len = whisker_offset.length();
            if whisker_len > 0.02 {
                let hit = self.cast_ray(origin, whisker_offset / whisker_len, length + CLEARANCE);
                nearest = nearest.min(hit);
            }
        }
        origin + direction * (nearest - CLEARANCE).clamp(0., length)
    }

    pub(super) fn cast_ray(&self, origin: Vec3, direction: Vec3, limit: f32) -> f32 {
        if self.nodes.is_empty() {
            return limit;
        }
        let orig = Vec3A::from(origin);
        let inv_dir = Vec3A::new(
            safe_recip(direction.x),
            safe_recip(direction.y),
            safe_recip(direction.z),
        );
        let mut nearest = limit;
        if ray_aabb(orig, inv_dir, self.nodes[0].min, self.nodes[0].max, nearest).is_none() {
            return limit;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let node_idx = stack[sp] as usize;
            let node = self.nodes[node_idx];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for &tri in &self.triangles[start..end] {
                    if let Some(distance) = hit(tri, origin, direction, nearest) {
                        nearest = distance;
                    }
                }
                continue;
            }
            let left = node_idx + 1;
            let right = node.left_or_first as usize;
            let t_left = ray_aabb(orig, inv_dir, self.nodes[left].min, self.nodes[left].max, nearest);
            let t_right = ray_aabb(orig, inv_dir, self.nodes[right].min, self.nodes[right].max, nearest);
            match (t_left, t_right) {
                (Some(tl), Some(tr)) => {
                    if tl <= tr {
                        if sp + 2 <= stack.len() {
                            stack[sp] = right as u32;
                            stack[sp + 1] = left as u32;
                            sp += 2;
                        }
                    } else if sp + 2 <= stack.len() {
                        stack[sp] = left as u32;
                        stack[sp + 1] = right as u32;
                        sp += 2;
                    }
                }
                (Some(_), None) if sp < stack.len() => {
                    stack[sp] = left as u32;
                    sp += 1;
                }
                (None, Some(_)) if sp < stack.len() => {
                    stack[sp] = right as u32;
                    sp += 1;
                }
                _ => {}
            }
        }
        nearest
    }
}

#[inline]
fn safe_recip(d: f32) -> f32 {
    if d.abs() >= 1e-9 {
        d.recip()
    } else if d < 0.0 {
        -1e9
    } else {
        1e9
    }
}

fn build_bvh(triangles: &mut [[Vec3; 3]], base: usize, nodes: &mut Vec<BvhNode>) -> u32 {
    let mut min = Vec3A::splat(f32::INFINITY);
    let mut max = Vec3A::splat(f32::NEG_INFINITY);
    let mut cmin = Vec3A::splat(f32::INFINITY);
    let mut cmax = Vec3A::splat(f32::NEG_INFINITY);
    for &tri in triangles.iter() {
        let (tmin, tmax, c) = tri_bounds(tri);
        min = min.min(tmin);
        max = max.max(tmax);
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }
    let node_idx = nodes.len() as u32;
    if triangles.len() <= LEAF_MAX {
        nodes.push(BvhNode {
            min,
            max,
            left_or_first: base as u32,
            count: triangles.len() as u32,
        });
        return node_idx;
    }
    let extent = cmax - cmin;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    if extent[axis] < 1e-6 {
        nodes.push(BvhNode {
            min,
            max,
            left_or_first: base as u32,
            count: triangles.len() as u32,
        });
        return node_idx;
    }
    let mid = triangles.len() / 2;
    triangles.select_nth_unstable_by(mid, |a, b| {
        let ca = a[0][axis] + a[1][axis] + a[2][axis];
        let cb = b[0][axis] + b[1][axis] + b[2][axis];
        ca.total_cmp(&cb)
    });
    nodes.push(BvhNode {
        min,
        max,
        left_or_first: 0,
        count: 0,
    });
    let (left_tris, right_tris) = triangles.split_at_mut(mid);
    build_bvh(left_tris, base, nodes);
    let right_idx = build_bvh(right_tris, base + mid, nodes);
    nodes[node_idx as usize].left_or_first = right_idx;
    node_idx
}

fn hit([a, b, c]: [Vec3; 3], origin: Vec3, direction: Vec3, limit: f32) -> Option<f32> {
    let ab = b - a;
    let ac = c - a;
    let p = direction.cross(ac);
    let determinant = ab.dot(p);
    if determinant.abs() < 1e-7 {
        return None;
    }
    let inverse = determinant.recip();
    let from = origin - a;
    let u = from.dot(p) * inverse;
    if !(0. ..=1.).contains(&u) {
        return None;
    }
    let q = from.cross(ab);
    let v = direction.dot(q) * inverse;
    if v < 0. || u + v > 1. {
        return None;
    }
    let distance = ac.dot(q) * inverse;
    (distance >= 0.005 && distance <= limit).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoulder_camera_stays_on_the_player_side_of_a_wall() {
        let clip = CameraClip::from_triangles(vec![[
            Vec3::new(1., -2., -2.),
            Vec3::new(1., 2., -2.),
            Vec3::new(1., 0., 2.),
        ]]);
        let result = clip.camera_position(Vec3::ZERO, Vec3::X * 2.);
        assert!(result.abs_diff_eq(Vec3::X * 0.9, 0.0001));
        assert_eq!(clip.camera_position(Vec3::ZERO, Vec3::Z), Vec3::Z);
    }

    #[test]
    fn bvh_matches_brute_force_hits_across_many_triangles() {
        let mut tris = Vec::new();
        for i in 0..40 {
            let z = (i as f32 - 20.0) * 1.3;
            tris.push([
                Vec3::new(-2.0, -2.0, z),
                Vec3::new(2.0, -2.0, z),
                Vec3::new(0.0, 2.0, z + 0.1),
            ]);
        }
        let clip = CameraClip::from_triangles(tris.clone());
        let origin = Vec3::new(0.1, -0.2, -30.0);
        let dir = Vec3::new(0.01, 0.02, 1.0).normalize();
        let brute = tris
            .iter()
            .filter_map(|&t| hit(t, origin, dir, 100.0))
            .fold(100.0f32, f32::min);
        let bvh = clip.cast_ray(origin, dir, 100.0);
        assert!((brute - bvh).abs() < 1e-5, "brute={brute} bvh={bvh}");
    }
}
