use bevy::{
    asset::RenderAssetUsages, mesh::Indices, prelude::*, render::render_resource::PrimitiveTopology,
};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
struct Route {
    lane: u8,
    color: Option<[f32; 3]>,
    points: Vec<[f32; 3]>,
}

#[derive(Component)]
pub(super) struct Zipline;

#[derive(Resource, Default)]
pub(super) struct Tracks {
    spans: Vec<(Vec3, Vec3)>,
}

impl Tracks {
    pub(super) fn near_cable(&self, position: Vec3) -> bool {
        let grip = position + Vec3::Y;
        // The server can leave the travel modifier set after a hero detaches.
        // A generous range also covers the short tether and map revisions.
        self.spans.is_empty() || self.spans.iter().any(|&(start, end)| {
            let span = end - start;
            let length = span.length_squared();
            if length <= f32::EPSILON {
                return false;
            }
            let fraction = ((grip - start).dot(span) / length).clamp(0., 1.);
            grip.distance_squared(start + span * fraction) <= 1.8 * 1.8
        })
    }

    pub(super) fn grip(&self, position: Vec3, velocity: Vec3, already_riding: bool) -> Option<Vec3> {
        let minimum_speed = if already_riding { 3.2 } else { 6.5 };
        if velocity.length_squared() < minimum_speed * minimum_speed {
            return None;
        }
        let grip = position + Vec3::Y;
        let travel = velocity.normalize();
        self.spans.iter().filter_map(|&(start, end)| {
            let span = end - start;
            let length_squared = span.length_squared();
            if length_squared <= f32::EPSILON || travel.dot(span.normalize()).abs() < 0.90 {
                return None;
            }
            let along = ((grip - start).dot(span) / length_squared).clamp(0., 1.);
            let contact = start + span * along;
            let offset = contact - grip;
            (offset.with_y(0.).length_squared() < 0.36 * 0.36 && offset.y.abs() < 0.49)
                .then_some((contact, offset.length_squared()))
        }).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(contact, _)| contact)
    }
}

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    assets: &Path,
) {
    let path = assets.join("ziplines.json");
    let routes = match std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Route>>(&bytes).ok())
    {
        Some(routes) => routes,
        None => {
            warn!("Midtown zipline data is missing or unreadable");
            commands.insert_resource(Tracks::default());
            return;
        }
    };
    let mut tracks = Tracks::default();
    for route in routes {
        let tint = route
            .color
            .filter(|color| color.iter().any(|value| *value > 0.))
            .unwrap_or(match route.lane {
                1 => [255., 181., 30.],
                2 => [50., 170., 255.],
                3 => [218., 112., 255.],
                _ => [98., 151., 255.],
            });
        let tint = tint.map(|value| 0.35 + value.clamp(0., 255.) * 0.65 / 255.);
        let color = Color::srgb(tint[0], tint[1], tint[2]);
        let linear = color.to_linear();
        let material = materials.add(StandardMaterial {
            base_color: color,
            emissive: LinearRgba::new(linear.red * 0.55, linear.green * 0.55, linear.blue * 0.55, 1.),
            unlit: true,
            ..default()
        });
        let points: Vec<_> = route.points.into_iter().map(crate::spatial::world).collect();
        tracks
            .spans
            .extend(points.windows(2).map(|pair| (pair[0], pair[1])));
        if points.len() < 2 {
            continue;
        }
        commands.spawn((
            Zipline,
            Name::new(format!("Zipline lane {}", route.lane)),
            Mesh3d(meshes.add(tube(&points))),
            MeshMaterial3d(material),
            Transform::default(),
        ));
    }
    commands.insert_resource(tracks);
}

fn tube(points: &[Vec3]) -> Mesh {
    const SIDES: usize = 6;
    const RADIUS: f32 = 0.019;
    let mut positions = Vec::<[f32; 3]>::with_capacity(points.len() * SIDES);
    let mut normals = Vec::<[f32; 3]>::with_capacity(points.len() * SIDES);
    let mut faces = Vec::with_capacity(points.len() * SIDES * 6);
    for (i, &point) in points.iter().enumerate() {
        let previous = points[i.saturating_sub(1)];
        let next = points[(i + 1).min(points.len() - 1)];
        let axis = (next - previous).normalize_or(Vec3::Z);
        let cross = axis.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = cross.cross(axis).normalize_or(Vec3::Y);
        for side in 0..SIDES {
            let (sin, cos) = (std::f32::consts::TAU * side as f32 / SIDES as f32).sin_cos();
            let rim = cos * cross + sin * up;
            positions.push((point + rim * RADIUS).to_array());
            normals.push(rim.to_array());
            if i == 0 {
                continue;
            }
            let a = ((i - 1) * SIDES + side) as u32;
            let b = ((i - 1) * SIDES + (side + 1) % SIDES) as u32;
            let c = (i * SIDES + side) as u32;
            let d = (i * SIDES + (side + 1) % SIDES) as u32;
            faces.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_indices(Indices::U32(faces))
}
