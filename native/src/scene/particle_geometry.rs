use crate::content::particle_programs::{Knot, RopeProfile};
use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology, prelude::*};

pub(super) fn rope_pose(start: Vec3, end: Vec3, width: f32) -> Option<Transform> {
    let travel = end - start;
    let length = travel.length();
    if length <= 0.02 || !length.is_finite() || width <= 0.001 {
        return None;
    }
    let up = if travel.y.abs() > length * 0.99 {
        Vec3::X
    } else {
        Vec3::Y
    };
    Some(
        Transform::from_translation(start + travel * 0.5)
            .looking_to(travel, up)
            .with_scale(Vec3::new(width, width, length)),
    )
}

pub(super) fn quad_mesh(
    segments: u32,
    sprite: bool,
    gradient: &[(f32, [u8; 3])],
    uv: [f32; 2],
    path_alpha: &[Knot],
    rope: Option<&RopeProfile>,
) -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let axes = [
        (Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
    ];
    let planes = if rope.is_some() {
        &axes[3..]
    } else if sprite {
        &axes[2..3]
    } else {
        &axes[..2]
    };
    let strips = if segments == 1 || rope.is_some() {
        1
    } else {
        2
    };
    let (width, color, opacity) = rope.map_or((&[][..], gradient, path_alpha), |rope| {
        (
            rope.width.as_slice(),
            rope.tint.as_slice(),
            rope.opacity.as_slice(),
        )
    });
    for &(across, along, normal) in planes {
        for segment in 0..segments {
            for strip in 0..strips {
                for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] {
                    let u = (strip + u) as f32 / strips as f32;
                    let v = (segment + v) as f32 / segments as f32;
                    let width = sample(width, v, 1.).clamp(0., 2.);
                    positions.push((across * (u - 0.5) * width + along * (v - 0.5)).to_array());
                    normals.push(normal.to_array());
                    uvs.push([u, v * uv[0] + uv[1]]);
                    let tint = tint(color, v);
                    let alpha = if strips == 1 || u == 0.5 {
                        sample(opacity, v, 1.).clamp(0., 1.)
                    } else {
                        0.
                    };
                    colors.push([tint.red, tint.green, tint.blue, alpha]);
                }
            }
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

pub(super) fn tint(stops: &[(f32, [u8; 3])], position: f32) -> LinearRgba {
    let linear = |[r, g, b]: [u8; 3]| Color::srgb_u8(r, g, b).to_linear();
    let Some(&(first, color)) = stops.first() else {
        return LinearRgba::WHITE;
    };
    let mut start = (first, linear(color));
    for &(at, color) in &stops[1..] {
        let end = linear(color);
        if position <= at {
            return start.1.mix(&end, fraction(start.0, at, position));
        }
        start = (at, end);
    }
    start.1
}

pub(super) fn sample(curve: &[Knot], position: f32, default: f32) -> f32 {
    let Some(&first) = curve.first() else {
        return default;
    };
    let mut start = first;
    for &end in &curve[1..] {
        if position <= end.at {
            let t = fraction(start.at, end.at, position);
            if let (Some([_, out]), Some([incoming, _])) = (start.tangents, end.tangents) {
                let t2 = t * t;
                let t3 = t2 * t;
                let span = end.at - start.at;
                return (2. * t3 - 3. * t2 + 1.) * start.value
                    + (t3 - 2. * t2 + t) * span * out
                    + (-2. * t3 + 3. * t2) * end.value
                    + (t3 - t2) * span * incoming;
            }
            return start.value.lerp(end.value, t);
        }
        start = end;
    }
    start.value
}

fn fraction(a: f32, b: f32, x: f32) -> f32 {
    ((x - a) / (b - a).max(f32::EPSILON)).clamp(0., 1.)
}

pub(super) fn material(texture: Handle<Image>, color: Color, additive: bool) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        base_color_texture: Some(texture),
        alpha_mode: if additive {
            AlphaMode::Add
        } else {
            AlphaMode::Blend
        },
        cull_mode: None,
        unlit: true,
        ..default()
    }
}

pub(super) fn load_texture(assets: &AssetServer, path: String, uv: [f32; 2]) -> Handle<Image> {
    use bevy::image::{
        ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor,
    };
    if uv[0].abs() > 1. + f32::EPSILON {
        assets.load_with_settings(path, |settings: &mut ImageLoaderSettings| {
            settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_v: ImageAddressMode::Repeat,
                ..ImageSamplerDescriptor::linear()
            });
        })
    } else {
        assets.load(path)
    }
}
