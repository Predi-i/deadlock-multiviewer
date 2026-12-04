use bevy::prelude::*;
use std::{collections::HashMap, path::Path};

const CELL: f32 = 3.2;
const CLEARANCE: f32 = 0.10;

#[derive(Resource, Default)]
pub(super) struct CameraClip {
    triangles: Vec<[Vec3; 3]>,
    cells: HashMap<[i32; 3], Vec<u32>>,
    large: Vec<u32>,
}

fn cell(position: Vec3) -> IVec3 {
    (position / CELL).floor().as_ivec3()
}

impl CameraClip {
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
        let mut scene = Self {
            triangles: Vec::with_capacity(count),
            ..Self::default()
        };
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
            let start = cell(a.min(b).min(c));
            let stop = cell(a.max(b).max(c));
            let span = stop - start + IVec3::ONE;
            let index = scene.triangles.len() as u32;
            scene.triangles.push(points);
            if span.x * span.y * span.z > 128 {
                scene.large.push(index);
                continue;
            }
            for x in start.x..=stop.x {
                for y in start.y..=stop.y {
                    for z in start.z..=stop.z {
                        scene.cells.entry([x, y, z]).or_default().push(index);
                    }
                }
            }
        }
        Ok(scene)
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
        let desired = origin + direction * limit;
        let start = cell(origin.min(desired));
        let stop = cell(origin.max(desired));
        let mut nearest = limit;
        for index in &self.large {
            if let Some(distance) = hit(self.triangles[*index as usize], origin, direction, nearest)
            {
                nearest = distance;
            }
        }
        for x in start.x..=stop.x {
            for y in start.y..=stop.y {
                for z in start.z..=stop.z {
                    for &index in self.cells.get(&[x, y, z]).into_iter().flatten() {
                        if let Some(distance) =
                            hit(self.triangles[index as usize], origin, direction, nearest)
                        {
                            nearest = distance;
                        }
                    }
                }
            }
        }
        nearest
    }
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
        let clip = CameraClip {
            triangles: vec![[
                Vec3::new(1., -2., -2.),
                Vec3::new(1., 2., -2.),
                Vec3::new(1., 0., 2.),
            ]],
            cells: HashMap::from([([0; 3], vec![0])]),
            large: Vec::new(),
        };
        let result = clip.camera_position(Vec3::ZERO, Vec3::X * 2.);
        assert!(result.abs_diff_eq(Vec3::X * 0.9, 0.0001));
        assert_eq!(clip.camera_position(Vec3::ZERO, Vec3::Z), Vec3::Z);
    }
}
