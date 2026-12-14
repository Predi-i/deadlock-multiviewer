//! Experimental, world-space direct diffuse light inputs. Standard intensity is
//! treated as irradiance at the origin, Omni2 lumens as isotropic flux. These
//! are explicit approximations, not measured Source 2 exposure or shadows.
use super::*;
use bevy::camera::primitives::{Frustum, Sphere};

pub(crate) fn particle_lights_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("DM_PARTICLE_LIGHTS").as_deref() == Ok("1"))
}

pub(crate) const MAX_VIEW_LIGHTS: usize = 8;

pub(crate) fn receiver_shader(
    source: &'static str,
    path: impl Into<String>,
) -> bevy::shader::Shader {
    use bevy::shader::Shader;
    if particle_lights_enabled() {
        let lighting = include_str!("particle_lights.wgsl");
        Shader::from_wgsl_with_defs(
            format!("{lighting}\n{source}"),
            path,
            vec!["DM_PARTICLE_LIGHTS".into()],
        )
    } else {
        Shader::from_wgsl(source, path)
    }
}

pub(crate) fn uniform_size(base: usize) -> usize {
    base + if particle_lights_enabled() {
        size_of::<ViewLights>()
    } else {
        0
    }
}

const _: () = assert!(size_of::<ViewLights>() == 400);

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ParticleLight {
    position_range: [f32; 4],
    color_intensity: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ViewLights {
    counts: [u32; 4],
    sources: [ParticleLight; MAX_VIEW_LIGHTS],
}

impl ParticleLight {
    fn new(
        pos: Vec3,
        range: f32,
        rgb: Vec3,
        strength: f32,
        falloff: f32,
        omni: bool,
    ) -> Option<Self> {
        if !pos.is_finite()
            || !range.is_finite()
            || range <= 0.0
            || !rgb.is_finite()
            || rgb.max_element() <= 0.0
            || !strength.is_finite()
            || strength <= 0.0
            || !falloff.is_finite()
        {
            return None;
        }
        let intensity = if omni {
            strength / (4.0 * std::f32::consts::PI)
        } else {
            strength
        };
        Some(Self {
            position_range: pos.extend(range).to_array(),
            color_intensity: rgb
                .clamp(Vec3::ZERO, Vec3::ONE)
                .extend(intensity)
                .to_array(),
            params: [
                falloff.clamp(0.0, 1.0),
                if omni { 1.0 } else { 0.0 },
                0.,
                0.,
            ],
        })
    }

    fn key(&self, camera: Vec3) -> f32 {
        let v = Vec4::from_array(self.position_range);
        (v.truncate().distance(camera) - v.w).max(0.0)
    }
}

/// Order by nearest potential receiver, never by a hero, resource or hash
/// iteration order. Reject only if the entire influence sphere is out of view.
pub(crate) fn select_lights(
    lights: &[ParticleLight],
    camera: Vec3,
    frustum: &Frustum,
    distance: f32,
) -> ViewLights {
    let mut out = ViewLights::default();
    let mut n = 0;
    for light in lights {
        let v = Vec4::from_array(light.position_range);
        if light.key(camera) > distance + 1.5
            || !frustum.intersects_sphere(
                &Sphere {
                    center: v.truncate().into(),
                    radius: v.w,
                },
                false,
            )
        {
            continue;
        }
        let rank = out.sources[..n].partition_point(|other| {
            other
                .key(camera)
                .total_cmp(&light.key(camera))
                .then_with(|| bytemuck::bytes_of(other).cmp(bytemuck::bytes_of(light)))
                .is_le()
        });
        if rank < MAX_VIEW_LIGHTS {
            n = (n + 1).min(MAX_VIEW_LIGHTS);
            out.sources.copy_within(rank..n - 1, rank + 1);
            out.sources[rank] = *light;
        }
        out.counts[1] += 1;
    }
    out.counts[0] = n as u32;
    out
}

pub(super) fn collect(
    lights: &mut Vec<ParticleLight>,
    inst: &super::super::sim::EffectInstance,
    sub: &super::super::sim::SubSystemState,
    renderer: &RendererDef,
) {
    let RendererDef::Light {
        omni2,
        intensity,
        radius_scale,
        falloff,
        color_blend,
    } = renderer
    else {
        return;
    };
    let age = (sub.age - sub.delay).max(0.);
    for p in &sub.particles {
        let ctx = p.eval_ctx(age, &inst.cp_positions, &inst.cp_speeds);
        let mut rng = Rng::new(p.seq_index ^ 0x6a09_e667);
        let strength = intensity.eval(&ctx, &mut rng) * p.alpha * p.alpha2;
        let range = radius_scale.eval(&ctx, &mut rng)
            * inst.scale_override
            * SCALE
            * if *omni2 { 1. } else { p.radius };
        let rgb = p.color * inst.tint * *color_blend;
        let linear = Color::srgb(rgb.x, rgb.y, rgb.z).to_linear();
        if let Some(light) = ParticleLight::new(
            world(p.pos.to_array()),
            range,
            Vec3::new(linear.red, linear.green, linear.blue),
            strength,
            falloff.eval(&ctx, &mut rng),
            *omni2,
        ) {
            lights.push(light);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn intersection_is_per_view_and_clears_after_retirement() {
        let frustum = Frustum::from_clip_from_world(&Mat4::perspective_infinite_reverse_rh(
            FRAC_PI_2, 1., 0.1,
        ));
        let sample =
            |x, range| ParticleLight::new(Vec3::new(x, 0., -5.), range, Vec3::ONE, 1., 0., false);
        assert!(sample(f32::NAN, 1.).is_none());
        assert!(sample(0., 0.).is_none());
        let overlap = sample(5.5, 1.).unwrap();
        let outside = sample(10., 1.).unwrap();
        let visible = select_lights(&[outside, overlap], Vec3::ZERO, &frustum, 10.);
        assert_eq!(visible.counts, [1, 1, 0, 0]);
        assert_eq!(visible.sources[0], overlap);
        let back = Frustum::from_clip_from_world(
            &(Mat4::perspective_infinite_reverse_rh(FRAC_PI_2, 1., 0.1)
                * Mat4::from_rotation_y(std::f32::consts::PI)),
        );
        assert_eq!(
            select_lights(&[overlap], Vec3::ZERO, &back, 10.),
            ViewLights::default()
        );
        assert_eq!(
            select_lights(&[], Vec3::ZERO, &frustum, 10.),
            ViewLights::default()
        );
        let mut many: Vec<_> = (0..16)
            .map(|i| sample(i as f32 * 0.2, 1.).unwrap())
            .collect();
        let top = select_lights(&many, Vec3::ZERO, &frustum, 10.);
        assert_eq!(top.counts, [MAX_VIEW_LIGHTS as u32, 16, 0, 0]);
        many.reverse();
        assert_eq!(select_lights(&many, Vec3::ZERO, &frustum, 10.), top);
    }
}
