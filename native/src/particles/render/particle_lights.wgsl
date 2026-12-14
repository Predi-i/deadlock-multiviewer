// Shared by the Grid world/mesh and Focus world receivers. Source's exact
// BRDF and exposure are not available. Distances are scene units.
struct ParticleLight {
    position_range: vec4<f32>,
    color_intensity: vec4<f32>,
    params: vec4<f32>,
}

struct ViewLights {
    counts: vec4<u32>,
    sources: array<ParticleLight, 8>,
}

fn light_weight(d: f32, radius: f32, falloff: f32, omni: bool, exposure: f32) -> f32 {
    if (radius <= 0.0 || d >= radius) {
        return 0.0;
    }
    let t = d / radius;
    if (omni) {
        // Point source with a smooth far skirt, softened at the origin.
        let edge = (1.0 - t) / max(falloff, 0.0001);
        let u = clamp(edge, 0.0, 1.0);
        return (u * u * (3.0 - 2.0 * u)) * exposure / max(d * d, 0.01);
    }
    let v = 1.0 - t;
    return v * (v + (1.0 - v) * falloff);
}

fn particle_diffuse(l: ParticleLight, p: vec3<f32>, n: vec3<f32>, exposure: f32) -> vec3<f32> {
    let v = l.position_range.xyz - p;
    let d2 = dot(v, v);
    let r = l.position_range.w;
    if d2 >= r * r {
        return vec3<f32>(0.0);
    }
    let d = sqrt(d2);
    let ndotl = select(max(0.0, dot(n, v) / max(d, 0.0001)), 1.0, d < 0.0001);
    let weight = light_weight(d, r, l.params.x, l.params.y > 0.5, exposure);
    return l.color_intensity.rgb * (l.color_intensity.w * ndotl * weight);
}
