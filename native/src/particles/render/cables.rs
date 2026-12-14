//! Experimental cable surface over the simulated chain. Ring normals are
//! shared at joints. The existing world-offset mode projects them per view.
use super::*;

pub(crate) fn particle_cables_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("DM_PARTICLE_CABLES").as_deref() == Ok("1"))
}

#[derive(Clone, Copy)]
pub(super) struct Point {
    pub(super) center: Vec3,
    pub(super) radius: f32,
    pub(super) color: [f32; 4],
}

pub(super) struct Cable {
    points: Vec<Point>,
    repeats: Vec2,
}

impl Cable {
    pub(super) fn new(mut points: Vec<Point>, repeats: Vec2) -> Option<Self> {
        if points.len() < 2
            || !repeats.is_finite()
            || !(repeats.y * points.len() as f32).is_finite()
            || points.iter().any(|p| {
                !p.center.is_finite()
                    || !p.radius.is_finite()
                    || p.radius < 0.
                    || !p.color.iter().all(|c| c.is_finite())
            })
        {
            return None;
        }
        // Never bridge a missing or invalid knot by deleting it. Only collapse
        // repeated spatial samples; there is no distinct segment between them.
        points.dedup_by(|a, b| a.center.distance_squared(b.center) < 1e-8);
        if points.len() < 2
            || points
                .windows(2)
                .any(|s| !s[0].center.distance_squared(s[1].center).is_finite())
            || points.iter().all(|p| p.radius == 0. || p.color[3] <= 0.)
        {
            return None;
        }
        Some(Self { points, repeats })
    }

    pub(super) fn cell(&self) -> (i16, i16) {
        particle_cell(self.points[0].center)
    }

    pub(super) fn emit(&self, geo: &mut BatchGeometry) {
        // Eight sides, with an explicit seam. Consecutive segments reuse the
        // same nine vertices and therefore the same offset and V coordinate.
        const C: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const RING: [(f32, f32); 9] = [
            (1., 0.),
            (C, C),
            (0., 1.),
            (-C, C),
            (-1., 0.),
            (-C, -C),
            (0., -1.),
            (C, -C),
            (1., 0.),
        ];
        let base = geo.positions.len() as u32;
        let mut radial = Vec3::ZERO;
        for (i, p) in self.points.iter().enumerate() {
            let prev = self.points[i.saturating_sub(1)].center;
            let next = self.points[(i + 1).min(self.points.len() - 1)].center;
            let a = (p.center - prev).normalize_or_zero();
            let b = (next - p.center).normalize_or_zero();
            let tangent = (a + b).try_normalize().unwrap_or(a);
            let projected = radial - tangent * radial.dot(tangent);
            radial = if projected.length_squared() > 1e-6 {
                projected.normalize()
            } else {
                tangent.any_orthonormal_vector()
            };
            let binormal = tangent.cross(radial).normalize_or_zero();
            geo.expand_bounds(p.center, p.radius);
            let row = base + (i * RING.len()) as u32;
            for (j, (x, y)) in RING.into_iter().enumerate() {
                geo.positions.push(p.center.to_array());
                geo.normals.push((x * radial + y * binormal).to_array());
                geo.tangents.push([4., p.radius, p.radius, 0.]);
                geo.colors.push(p.color);
                let uv = [self.repeats.x * j as f32 / 8., self.repeats.y * i as f32];
                geo.uv0s.push(uv);
                geo.uv1s.push(uv);
                if i > 0 && j > 0 {
                    let k = row + j as u32;
                    let previous = k - RING.len() as u32;
                    geo.indices.extend_from_slice(&[
                        previous - 1,
                        previous,
                        k,
                        previous - 1,
                        k,
                        k - 1,
                    ]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn knot(center: Vec3, radius: f32) -> Point {
        Point {
            center,
            radius,
            color: [1.; 4],
        }
    }

    #[test]
    fn taper_bend_and_uv_seam_follow_the_supplied_path() {
        let points = vec![
            knot(Vec3::ZERO, 0.2),
            knot(Vec3::Y, 0.1),
            knot(Vec3::Y + Vec3::Z, 0.05),
        ];
        let cable = Cable::new(points.clone(), Vec2::new(1., 0.5)).unwrap();
        let mut geo = BatchGeometry::default();
        geo.reset();
        cable.emit(&mut geo);
        assert_eq!(geo.indices.len(), 2 * 8 * 6);
        assert_eq!(geo.positions.len(), 3 * 9);
        let mut expanded = vec![];
        for (i, p) in points.iter().enumerate() {
            let row = i * 9;
            assert_eq!(geo.normals[row], geo.normals[row + 8]);
            assert_eq!(geo.uv0s[row], [0., i as f32 * 0.5]);
            assert_eq!(geo.uv0s[row + 8], [1., i as f32 * 0.5]);
            for k in row..row + 9 {
                let center = Vec3::from_array(geo.positions[k]);
                assert_eq!(center, p.center);
                let normal = Vec3::from_array(geo.normals[k]);
                assert!((normal.length() - 1.).abs() < 1e-5);
                let v = center + normal * geo.tangents[k][1];
                assert!((v.distance(center) - p.radius).abs() < 1e-5);
                assert!(v.cmpge(geo.min).all() && v.cmple(geo.max).all());
                expanded.push(v);
            }
        }
        for tri in geo.indices.chunks_exact(3) {
            let p = |i: usize| expanded[tri[i] as usize];
            assert!((p(1) - p(0)).cross(p(2) - p(0)).length() > 1e-6);
        }
    }

    #[test]
    fn hidden_missing_collapsed_or_nonfinite_paths_cannot_create_a_bridge() {
        let a = knot(Vec3::ZERO, 0.2);
        let b = knot(Vec3::X, 0.2);
        for bad in [
            vec![a],
            vec![a, a],
            vec![a, knot(Vec3::NAN, 0.2), b],
            vec![a, knot(Vec3::X, f32::INFINITY)],
            vec![knot(Vec3::X, 0.), knot(Vec3::Y, 0.)],
        ] {
            assert!(Cable::new(bad, Vec2::ONE).is_none());
        }
        let cable = Cable::new(vec![a, a, b, a], Vec2::ONE).unwrap();
        let mut geo = BatchGeometry::default();
        cable.emit(&mut geo);
        assert_eq!(geo.indices.len(), 96);
        assert!(geo.normals.iter().flatten().all(|v| v.is_finite()));
    }
}
