use bevy::{math::Vec3A, prelude::*};

#[cfg(test)]
const CLEARANCE: f32 = 0.10;
const LEAF_MAX: usize = 8;

#[derive(Clone, Copy)]
struct BvhNode {
    min: Vec3A,
    max: Vec3A,
    left_or_first: u32,
    count: u32,
}

/// Immutable after construction. A replay worker shares the existing geometry; cloning
/// a clip must never duplicate the map's triangle array or rebuild its spatial index.
#[derive(Resource, Default, Clone)]
pub(super) struct CameraClip {
    triangles: std::sync::Arc<Vec<[Vec3; 3]>>,
    nodes: std::sync::Arc<Vec<BvhNode>>,
}

/// A geometric sample of the mounted static proxy, in scene coordinates
/// (Y up). Neither a confirmed hit nor evidence of gameplay collision masks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StaticContact {
    pub(crate) position: Vec3,
    /// Two-sided geometric normal, opposed to the incoming segment.
    pub(crate) normal: Vec3,
    pub(crate) distance: f32,
    /// DLC2 stores triangles only: no reliable material ID is available.
    pub(crate) surface: Option<u32>,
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
    (tmin <= tmax).then_some(tmin)
}

impl CameraClip {
    pub(crate) fn has_geometry(&self) -> bool {
        !self.nodes.is_empty()
    }

    pub(super) fn from_triangles(mut triangles: Vec<[Vec3; 3]>) -> Self {
        if triangles.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 16);
        build_bvh(&mut triangles, 0, &mut nodes);
        Self {
            triangles: triangles.into(),
            nodes: nodes.into(),
        }
    }

    #[cfg(test)]
    pub(super) fn camera_position(&self, origin: Vec3, desired: Vec3) -> Vec3 {
        self.stop(origin, desired, CLEARANCE)
    }

    pub(super) fn stop(&self, origin: Vec3, desired: Vec3, radius: f32) -> Vec3 {
        let offset = desired - origin;
        let Some(direction) = offset.try_normalize() else {
            return origin;
        };
        match self.trace(origin, direction, offset.length(), radius) {
            Some(hit) => origin + direction * hit.distance,
            None => desired,
        }
    }

    /// Keep the full near plane on the player side of the map. Project the
    /// requested endpoint onto contact planes, preserving tangential travel
    /// (e.g. back along a side wall). Re-sweep from the eye after each slide:
    /// the path around a corner isn't necessarily visible from the player.
    pub(super) fn slide(&self, eye: Vec3, mut desired: Vec3, radius: f32) -> Vec3 {
        for _ in 0..3 {
            let arm = desired - eye;
            let Some(direction) = arm.try_normalize() else {
                return eye;
            };
            let Some(hit) = self.trace(eye, direction, arm.length(), radius) else {
                return desired;
            };
            let remainder = arm - direction * hit.distance;
            let mut normal = hit.normal;
            let mut push = hit.overlap - remainder.dot(normal);
            // The entry normal amplifies a graze over the remaining arm. Prefer
            // the eye's tangent to the edge or vertex if it moves the tip less.
            let d2 = hit.radial.length_squared();
            let axis = hit.radial.cross(normal);
            if d2 > radius * radius && axis.length_squared() > f32::EPSILON * d2 {
                let side = axis.cross(hit.radial).normalize();
                let tangent =
                    hit.radial * (radius / d2) + side * (1. - radius * radius / d2).sqrt();
                let shift = -arm.dot(tangent);
                if shift >= 0. && shift < push {
                    normal = tangent;
                    push = shift;
                }
            }
            desired += normal * (push + 0.0001);
        }
        // A non-convex obstruction can need more constraints. Never return
        // an untested endpoint, even if the slide budget was exhausted.
        self.stop(eye, desired, radius)
    }

    /// A slide can exhaust its passes and return a clipped endpoint. Check
    /// that the full sphere fits at that point before using it as a new shot.
    pub(super) fn has_camera_clearance(&self, centre: Vec3, radius: f32) -> bool {
        centre.is_finite()
            && radius.is_finite()
            && radius > 0.
            && self.trace(centre, Vec3::Y, 0., radius).is_none()
    }

    pub(super) fn cast_ray(&self, origin: Vec3, direction: Vec3, limit: f32) -> f32 {
        self.trace(origin, direction, limit, 0.)
            .map_or(limit, |contact| contact.distance)
    }

    /// Nearest intersection of a finite, nonempty closed segment with the
    /// static mesh. Unlike camera clearance, an exact start contact counts.
    pub(crate) fn static_contact(&self, start: Vec3, end: Vec3) -> Option<StaticContact> {
        let delta = end - start;
        let length = delta.length();
        if !length.is_finite() || length <= 0. {
            return None;
        }
        let direction = delta / length;
        let hit = self.trace_inner::<true>(start, direction, length, 0.)?;
        Some(StaticContact {
            position: start + direction * hit.distance,
            normal: hit.normal,
            distance: hit.distance,
            surface: None,
        })
    }

    // A recorded body point may penetrate map trim. Require a common
    // outward face at the endpoint, not a wall somewhere along either ray.
    #[cfg(test)]
    pub(super) fn shared_endpoint_contact(
        &self,
        cam: Vec3,
        eye: Vec3,
        chest: Vec3,
        near: f32,
        hull: f32,
    ) -> bool {
        let rays = [cam, eye].map(|p| p - chest);
        for ray in rays {
            let len = ray.length();
            if len <= near || self.cast_ray(chest + ray, -ray / len, len) < len - hull {
                return false;
            }
        }
        let dirs = rays.map(Vec3::normalize);
        self.triangles.iter().any(|&tri| {
            let [a, b, c] = tri;
            let normal = (b - a).cross(c - a);
            dirs.iter()
                .all(|&dir| normal.dot(dir) > 0. && hit(tri, chest, dir, near).is_some())
        })
    }

    fn trace(&self, origin: Vec3, direction: Vec3, limit: f32, radius: f32) -> Option<Contact> {
        self.trace_inner::<false>(origin, direction, limit, radius)
    }

    fn trace_inner<const STATIC: bool>(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
        radius: f32,
    ) -> Option<Contact> {
        if self.nodes.is_empty() {
            return None;
        }
        let orig = Vec3A::from(origin);
        let inv_dir = Vec3A::new(
            safe_recip(direction.x),
            safe_recip(direction.y),
            safe_recip(direction.z),
        );
        let pad = Vec3A::splat(radius);
        let interval = |idx: usize, end: f32| {
            let node = self.nodes[idx];
            if STATIC {
                // A zero direction does not constrain the interval when the
                // ray lies on a slab. Finite reciprocal stand-ins miss edges.
                let mut first = 0.0_f32;
                let mut last = end;
                for axis in 0..3 {
                    if direction[axis] == 0. {
                        if orig[axis] < node.min[axis] || orig[axis] > node.max[axis] {
                            return None;
                        }
                    } else {
                        let a = (node.min[axis] - orig[axis]) / direction[axis];
                        let b = (node.max[axis] - orig[axis]) / direction[axis];
                        first = first.max(a.min(b));
                        last = last.min(a.max(b));
                    }
                }
                (first <= last).then_some(first)
            } else {
                ray_aabb(orig, inv_dir, node.min - pad, node.max + pad, end)
            }
        };
        interval(0, limit)?;
        let mut nearest = limit;
        let mut result = None;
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
                    let contact = if STATIC {
                        hit_from(tri, origin, direction, 0., nearest).and_then(|distance| {
                            let [a, b, c] = tri;
                            let normal = (b - a).cross(c - a).try_normalize()?;
                            let normal = if normal.dot(direction) > 0. {
                                -normal
                            } else {
                                normal
                            };
                            Some(Contact {
                                distance,
                                normal,
                                ..default()
                            })
                        })
                    } else if radius == 0. {
                        hit(tri, origin, direction, nearest).map(|distance| Contact {
                            distance,
                            ..default()
                        })
                    } else {
                        sweep(tri, origin, direction, nearest, radius)
                    };
                    if let Some(contact) = contact {
                        nearest = contact.distance;
                        result = Some(contact);
                    }
                }
                continue;
            }
            let left = node_idx + 1;
            let right = node.left_or_first as usize;
            let t_left = interval(left, nearest);
            let t_right = interval(right, nearest);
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
        result
    }
}

#[derive(Clone, Copy, Default)]
struct Contact {
    distance: f32,
    normal: Vec3,
    overlap: f32,
    // Eye offset from a vertex or edge axis; zero for flat faces.
    radial: Vec3,
}

// Entry into a ball, or into the cylinder around an edge after projecting
// out that edge's axis. Use the small root without subtractive cancellation.
fn entry(delta: Vec3, velocity: Vec3, radius: f32, limit: f32) -> Option<f32> {
    let c = delta.length_squared() - radius * radius;
    let b = delta.dot(velocity);
    if c <= 0. {
        // A spawn or camera pivot may start inside the padding. Let the
        // arm separate rather than sticking at the pivot indefinitely.
        return (b < 0. || (delta + velocity * limit).length_squared() < radius * radius)
            .then_some(0.);
    }
    if b >= 0. {
        return None;
    }
    let discriminant = b * b - velocity.length_squared() * c;
    if discriminant < 0. {
        return None;
    }
    let t = c / (discriminant.sqrt() - b);
    (t <= limit).then_some(t)
}

// First contact with a two-sided triangle expanded by the camera hull:
// two offset faces, three finite edge cylinders and three vertex caps.
fn sweep(
    [a, b, c]: [Vec3; 3],
    origin: Vec3,
    direction: Vec3,
    mut limit: f32,
    radius: f32,
) -> Option<Contact> {
    let edges = [(a, b), (b, c), (c, a)];
    if let Some(winding) = (b - a).cross(c - a).try_normalize() {
        let signed = (origin - a).dot(winding);
        let normal = if signed < 0. { -winding } else { winding };
        let start = signed.abs();
        let speed = direction.dot(normal);
        let end = start + speed * limit;
        if start.min(end) > radius {
            return None;
        }
        let distance = if start <= radius {
            0.
        } else {
            (radius - start) / speed
        };
        let centre = origin + direction * distance;
        if edges
            .iter()
            .all(|&(p, q)| (q - p).cross(centre - p).dot(winding) >= -1e-6)
        {
            if speed >= 0. && end >= radius {
                return None;
            }
            return Some(Contact {
                distance,
                normal,
                overlap: (radius - start).max(0.),
                radial: Vec3::ZERO,
            });
        }
    }
    let mut best = None;
    for (p, q) in edges {
        let rel = origin - p;
        let axis = q - p;
        let len_sq = axis.length_squared();
        // Vertices are checked separately, including zero-length edges.
        for point in [true, false] {
            let (delta, velocity) = if point {
                (rel, direction)
            } else if len_sq > 1e-12 {
                let project = |v: Vec3| v - axis * (v.dot(axis) / len_sq);
                (project(rel), project(direction))
            } else {
                continue;
            };
            let Some(distance) = entry(delta, velocity, radius, limit) else {
                continue;
            };
            if !point && !(0. ..=len_sq).contains(&(rel + direction * distance).dot(axis)) {
                continue;
            }
            let separation = delta + velocity * distance;
            best = Some(Contact {
                distance,
                normal: separation.normalize_or(-direction),
                overlap: (radius - separation.length()).max(0.),
                radial: delta,
            });
            limit = distance;
        }
    }
    best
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

fn hit(tri: [Vec3; 3], origin: Vec3, direction: Vec3, limit: f32) -> Option<f32> {
    hit_from(tri, origin, direction, 0.005, limit)
}

fn hit_from(
    [a, b, c]: [Vec3; 3],
    origin: Vec3,
    direction: Vec3,
    near: f32,
    limit: f32,
) -> Option<f32> {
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
    (distance >= near && distance <= limit).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_worker_shares_bvh_without_duplicating_or_invalidating_it() {
        let clip = CameraClip::from_triangles(vec![[Vec3::ZERO, Vec3::X, Vec3::Z]]);
        let worker = clip.clone();
        assert!(std::sync::Arc::ptr_eq(&clip.nodes, &worker.nodes));
        assert!(std::sync::Arc::ptr_eq(&clip.triangles, &worker.triangles));
        drop(clip);
        let hit = worker.static_contact(Vec3::Y, -Vec3::Y).unwrap();
        assert_eq!(hit.distance, 1.);
        assert!(!CameraClip::default().clone().has_geometry());
    }

    #[test]
    fn static_contact_selects_nearest_floor_and_orients_wall_or_ramp() {
        let floor = |y| {
            [
                Vec3::new(-1., y, -1.),
                Vec3::new(1., y, -1.),
                Vec3::new(0., y, 1.),
            ]
        };
        let clip = CameraClip::from_triangles((0..40).map(|i| floor(i as f32)).collect());
        for (start, end, expected, normal) in
            [(25.5, 0., 25., Vec3::Y), (25.5, 39., 26., Vec3::NEG_Y)]
        {
            let c = clip.static_contact(Vec3::Y * start, Vec3::Y * end).unwrap();
            assert_eq!(c.position, Vec3::Y * expected);
            assert_eq!(c.distance, 0.5);
            assert_eq!(c.normal, normal);
            assert_eq!(c.surface, None);
        }
        for normal in [Vec3::X, (Vec3::Y + Vec3::X).normalize()] {
            let side = Vec3::Z.cross(normal);
            let surface = [-Vec3::Z - side, Vec3::Z - side, side];
            for tri in [surface, [surface[0], surface[2], surface[1]]] {
                let clip = CameraClip::from_triangles(vec![tri]);
                let c = clip.static_contact(normal, -normal).unwrap();
                assert!(c.position.abs_diff_eq(Vec3::ZERO, 1e-5));
                assert!(c.normal.abs_diff_eq(normal, 1e-5));
            }
        }
    }

    #[test]
    fn static_contact_includes_edge_and_trim_without_changing_camera_ray() {
        let clip = CameraClip::from_triangles(vec![[Vec3::ZERO, Vec3::X, Vec3::Z]]);
        let edge = Vec3::X * 0.5 + Vec3::Z * 0.5;
        let trim = Vec3::Y * 0.001;
        let up = Vec3::Y;
        assert_eq!(clip.static_contact(edge + up, edge).unwrap().position, edge);
        assert_eq!(clip.static_contact(trim, -up).unwrap().distance, 0.001);
        assert_eq!(clip.static_contact(Vec3::ZERO, up).unwrap().distance, 0.);
        assert_eq!(clip.cast_ray(trim, -up, 1.), 1.);
        for (start, end) in [
            (edge, edge),
            (edge, Vec3::X),
            (up, trim),
            (Vec3::NAN, up),
            (up, Vec3::splat(f32::INFINITY)),
        ] {
            assert!(clip.static_contact(start, end).is_none());
        }
    }

    #[test]
    fn static_contact_saved_dlc2_faces_keep_the_camera_clearance() {
        // Exact f32 words (row 1324 floor, 1764 wall, 835 incline), not VPK
        // physics metadata. Local saved Midtown DLC2, 2_204_191 records,
        // SHA-256 first 147_464 bytes:
        // b21e8fc824a687371af13a257c4561647bca27380810a69a2ded479877ac23e2.
        // Repack three unmodified geometric records for the production decoder.
        let rows: [[u32; 9]; 3] = [
            [0xc305d9fa, 0x3ceec7ae, 0xc1e1df02, 0xc2b102fe, 0x3ceed8f5, 0xc1e1df02,
                0xc305d9fa, 0x3ceec7ae, 0xc0eafcf5],
            [0xc2c7ae14, 0x4023d709, 0x42c60f14, 0xc2c7ae14, 0x4023d709, 0x42a3d70a,
                0xc2c7ae14, 0x00000000, 0x42c60f14],
            [0xc30bd34b, 0xbfbc55a5, 0x408ad614, 0xc30bd3a6, 0xbf986791, 0x409e5611,
                0xc30fa4f4, 0xbf9830d2, 0x40873baa],
        ];
        let mut bytes = b"DLC2".to_vec();
        bytes.extend_from_slice(&3_u32.to_le_bytes());
        for word in rows.into_iter().flatten() {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let tris = crate::map_vpk::physics::read_collision_cache(&mut bytes.as_slice()).unwrap();
        assert_eq!(tris.len(), 3);
        let clip = CameraClip::from_triangles(tris);
        // The centroids and unit normals were independently evaluated in f64
        // from the saved words. Affine geometry does not identify a surface material.
        let samples = [
            (Vec3::new(-118.736_26, 0.029_150_695, -21.270_386), Vec3::new(1.816_819e-7, -1., 0.)),
            (Vec3::new(-99.839_996, 1.706_666_5, 93.326_3), Vec3::NEG_X),
            (Vec3::new(-141.098_82, -1.283_671_4, 4.504_224), Vec3::new(-0.079_243_4, -0.905_481_3, 0.416_922_15)),
        ];
        for (center, baseline_normal) in samples {
            for normal in [baseline_normal, -baseline_normal] {
                let origin = center + normal * 0.25;
                let aim = center - normal * 0.25;
                let c = clip.static_contact(origin, aim).expect("two-sided real face");
                assert!(c.position.abs_diff_eq(center, 0.0001), "{c:?}");
                assert!((c.distance - 0.25).abs() < 0.0001, "{c:?}");
                assert!(c.normal.abs_diff_eq(normal, 0.0001), "{c:?}");
                assert_eq!(c.surface, None);
                assert!((clip.cast_ray(origin, -normal, 0.5) - 0.25).abs() < 0.0001);
                let camera = clip.stop(origin, aim, 0.1);
                assert!(camera.abs_diff_eq(center + normal * 0.1, 0.0001), "{camera:?}");
                assert!(clip.static_contact(origin, center + normal * 0.125).is_none());
            }
        }
    }

    #[test]
    fn static_contact_inside_a_thin_closed_shell_and_near_parallel_graze() {
        let near = 1.;
        let thickness = 1. / 64.;
        let far = near + thickness;
        let mut tris = Vec::new();
        // Twelve triangles avoid an artificially single-leaf BVH.
        for (axis, low, high) in [(0, near, far), (1, -1., 1.), (2, -1., 1.)] {
            for plane in [low, high] {
                let make = |a, b| {
                    let mut p = Vec3::ZERO;
                    p[axis] = plane;
                    let range = |i, sign| if i == 0 {
                        if sign < 0. { near } else { far }
                    } else { sign };
                    p[(axis + 1) % 3] = range((axis + 1) % 3, a);
                    p[(axis + 2) % 3] = range((axis + 2) % 3, b);
                    p
                };
                let [a, b, c, d] = [make(-1., -1.), make(1., -1.), make(1., 1.), make(-1., 1.)];
                tris.extend([[a, b, c], [a, c, d]]);
            }
        }
        let clip = CameraClip::from_triangles(tris);
        let inside = Vec3::new((near + far) * 0.5, 0.125, -0.25);
        assert!(clip.static_contact(inside, inside).is_none());
        assert!(clip.static_contact(inside, inside + Vec3::Y * 0.125).is_none());
        for (dir, xc) in [(Vec3::X, far), (Vec3::NEG_X, near)] {
            let c = clip.static_contact(inside, inside + dir).expect("first exit, not initial overlap");
            assert_eq!(c.position, Vec3::new(xc, inside.y, inside.z));
            assert_eq!(c.distance, thickness * 0.5);
            assert_eq!(c.normal, -dir);
            assert_eq!(c.surface, None);
        }
        let epsilon = 1. / 1024.;
        let lead = Vec3::new(near - epsilon, -0.5, 0.25);
        let through = Vec3::new(near + epsilon, 0.5, 0.25);
        let c = clip.static_contact(lead, through).expect("shallow crossing");
        assert!(c.position.abs_diff_eq(Vec3::new(near, 0., 0.25), 1e-5), "{c:?}");
        assert_eq!(c.normal, Vec3::NEG_X);
        assert!(clip.static_contact(lead, through - Vec3::X * (2. * epsilon)).is_none());
    }

    #[test]
    fn shared_endpoint_contact_rejects_an_intervening_wall() {
        let chest = Vec3::ZERO;
        let eye = Vec3::Y * 0.38;
        let cam = Vec3::new(1., 0.6, 0.);
        let trim = [
            Vec3::new(-1., 0.01, -1.),
            Vec3::new(0., 0.01, 1.),
            Vec3::new(1., 0.01, -1.),
        ];
        let wall = [
            Vec3::new(0.5, 0., -1.),
            Vec3::new(0.5, 0.4, 0.),
            Vec3::new(0.5, 0., 1.),
        ];
        let contact = |tris| {
            CameraClip::from_triangles(tris).shared_endpoint_contact(cam, eye, chest, 0.1, 0.161)
        };
        assert!(!contact(vec![]));
        assert!(contact(vec![trim]));
        assert!(!contact(vec![[trim[2], trim[1], trim[0]]]));
        assert!(!contact(vec![wall, trim]));
    }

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

    #[test]
    fn collision_regression_sweep_catches_slivers_and_rejects_false_whisker_hits() {
        // This two-sided sliver crosses the camera's clearance ball between
        // the centre and the axial feelers. No ray samples the contact.
        let sliver = [
            Vec3::new(0.9, 0.05, 0.05),
            Vec3::new(0.9, 0.08, 0.05),
            Vec3::new(0.9, 0.05, 0.08),
        ];
        for tri in [sliver, [sliver[0], sliver[2], sliver[1]]] {
            let clip = CameraClip::from_triangles(vec![tri]);
            let p = clip.camera_position(Vec3::ZERO, Vec3::X * 2.);
            assert!(p.x > 0.82 && p.x < 0.831, "missed diagonal vertex {p:?}");
        }
        let outside = CameraClip::from_triangles(vec![[
            Vec3::new(1.4, 0.21, -0.1),
            Vec3::new(1.4, 0.27, -0.1),
            Vec3::new(1.4, 0.24, 0.1),
        ]]);
        assert_eq!(
            outside.camera_position(Vec3::ZERO, 2. * Vec3::X),
            2. * Vec3::X
        );
    }

    #[test]
    fn collision_regression_parallel_edge_in_bvh_and_contact_at_origin() {
        // The narrow edge is parallel to Z. Its endpoints are far from
        // the boom, but the edge itself enters the clearance ball.
        let mut mesh = vec![[
            Vec3::new(1., 0.08, -1.),
            Vec3::new(1., 0.08, 1.),
            Vec3::new(1., 2., 0.),
        ]];
        for i in 1..25 {
            mesh.push(mesh[0].map(|v| v + Vec3::Y * i as f32));
        }
        let clip = CameraClip::from_triangles(mesh);
        let hit = clip.camera_position(Vec3::ZERO, 2. * Vec3::X);
        assert!((hit.x - 0.94).abs() < 0.0002, "wrong edge contact {hit:?}");
        let touching = CameraClip::from_triangles(vec![[
            Vec3::new(0.002, -2., -2.),
            Vec3::new(0.002, 2., -2.),
            Vec3::new(0.002, 0., 2.),
        ]]);
        assert_eq!(touching.camera_position(Vec3::ZERO, Vec3::X), Vec3::ZERO);
        assert_eq!(touching.camera_position(Vec3::ZERO, -Vec3::X), -Vec3::X);
    }
}
