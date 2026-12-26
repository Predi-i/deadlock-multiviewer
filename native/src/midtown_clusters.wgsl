#import bevy_pbr::{
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}

@group(2) @binding(0) var albedo_atlas: texture_2d_array<f32>;
@group(2) @binding(1) var albedo_sampler: sampler;
@group(2) @binding(2) var lightmap_atlas: texture_2d<f32>;
@group(2) @binding(3) var lightmap_sampler: sampler;
struct ClusterUniform {
    fog_range: vec4<f32>,
#ifdef DM_PARTICLE_LIGHTS
    lights: ViewLights,
#endif
}
@group(2) @binding(4) var<uniform> scene: ClusterUniform;
@group(2) @binding(5) var skybox_tex: texture_cube<f32>;
@group(2) @binding(6) var skybox_sampler: sampler;

fn decode_pos_21(p: vec2<u32>) -> vec3<f32> {
    let qx = p.x & 0x1FFFFFu;
    let qy = (p.x >> 21u) | ((p.y & 0x3FFu) << 11u);
    let qz = (p.y >> 10u) & 0x1FFFFFu;
    let scale = 768.0 / 2097151.0;
    return vec3<f32>(f32(qx), f32(qy), f32(qz)) * scale + vec3<f32>(-384.0);
}

fn decode_oct_snorm8(packed: u32) -> vec3<f32> {
    let sx = bitcast<i32>(packed << 24u) >> 24;
    let sy = bitcast<i32>(packed << 16u) >> 24;
    let ex = clamp(f32(sx) / 127.0, -1.0, 1.0);
    let ey = clamp(f32(sy) / 127.0, -1.0, 1.0);
    var n = vec3<f32>(ex, ey, 1.0 - abs(ex) - abs(ey));
    if n.z < 0.0 {
        let sx_f = select(-1.0, 1.0, n.x >= 0.0);
        let sy_f = select(-1.0, 1.0, n.y >= 0.0);
        n = vec3<f32>((1.0 - abs(n.y)) * sx_f, (1.0 - abs(n.x)) * sy_f, n.z);
    }
    return normalize(n);
}

struct Vertex {
    @location(0) pos_packed: vec2<u32>,
    @location(1) albedo_uv: vec2<f32>,
    @location(2) lighting_uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) norm_surf: u32,
}

struct Raster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_uv: vec2<f32>,
    @location(3) lighting_uv: vec2<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) @interpolate(flat) surface: vec4<u32>,
}

#ifdef DIRECTOR_OVERLAY
// Independently triangulated decals and receivers can quantize to opposite
// sides of a sloping plane. Bound the depth-only correction by two half-cells
// projected onto the normal. Axis-aligned faces share one quantized coordinate.
fn overlay_clip_z(clip: vec4<f32>, n: vec3<f32>, ray: vec3<f32>) -> f32 {
    let a = abs(n);
    let dominant = max(a.x, max(a.y, a.z));
    if dominant >= 0.99999 || clip.w <= clip.z || clip.z <= 0.0 {
        return clip.z;
    }
    let radius = (768.0 / 2097151.0) * (a.x + a.y + a.z);
    let inv_ray_length = inverseSqrt(max(1e-8, dot(ray, ray)));
    let incidence = abs(dot(n, ray)) * inv_ray_length;
    let shift_along_ray = min(0.002, radius / max(0.1, incidence));
    // Infinite reversed Z: clip.z is near, clip.w is forward distance.
    // Forward displacement is the ray shift projected onto the view axis.
    let shift = shift_along_ray * clamp(clip.w * inv_ray_length, 0.0, 1.0);
    return min(clip.w, clip.z + clip.z * shift / max(clip.w - shift, clip.z));
}
#endif

@vertex
fn vertex(in: Vertex) -> Raster {
    var out: Raster;
    let pos = decode_pos_21(in.pos_packed);
    out.clip_position = position_world_to_clip(pos);
    out.world_position = pos;
    out.normal = decode_oct_snorm8(in.norm_surf);
#ifdef DIRECTOR_OVERLAY
    out.clip_position.z = overlay_clip_z(out.clip_position, out.normal, pos - view.world_position.xyz);
#endif
    out.albedo_uv = in.albedo_uv * 64.0;
    out.lighting_uv = in.lighting_uv;
    out.tint = in.tint;
    out.surface = vec4<u32>(
        (in.norm_surf >> 16u) & 0xFFu,
        (in.norm_surf >> 24u) & 0x3Fu,
        (in.norm_surf >> 30u) & 1u,
        (in.norm_surf >> 31u) & 1u,
    );
    return out;
}

fn dusk_fog_color(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let horizon_t = clamp(d.y * 2.2, 0.0, 1.0);
    let zenith_t = pow(clamp(d.y, 0.0, 1.0), 0.55);
    let horizon = vec3<f32>(0.21, 0.145, 0.155);
    let mid_sky = vec3<f32>(0.068, 0.115, 0.195);
    let zenith = vec3<f32>(0.022, 0.050, 0.115);
    var sky = mix(horizon, mid_sky, smoothstep(0.0, 0.45, horizon_t));
    sky = mix(sky, zenith, zenith_t);
    return sky * 0.85;
}

fn hable_partial(x: vec3<f32>) -> vec3<f32> {
    let A = 0.3538;
    let B = 0.3258;
    let C = 0.2528;
    let D = 0.6966;
    let F = 0.7819;
    return (x * (A * x + vec3<f32>(C * B))) / (x * (A * x + vec3<f32>(B)) + vec3<f32>(D * F));
}

fn scene_to_target(hdr: vec3<f32>) -> vec3<f32> {
#ifdef DIRECTOR_LINEAR_HDR
    return hdr;
#else
    let white_point = 3.9996;
    let scaled = min(max(hdr, vec3<f32>(0.0)) * (2.8 * 0.8992), vec3<f32>(white_point));
    let white_scale = vec3<f32>(1.0) / hable_partial(vec3<f32>(white_point));
    return clamp(hable_partial(scaled) * white_scale, vec3<f32>(0.0), vec3<f32>(1.0));
#endif
}

@fragment
fn fragment(in: Raster) -> @location(0) vec4<f32> {
    let source = textureSample(albedo_atlas, albedo_sampler, in.albedo_uv, i32(in.surface.x)) * in.tint;
#ifdef DIRECTOR_OVERLAY
    var overlay_alpha = source.a;
#ifdef DIRECTOR_OVERLAY_FADE
    // The CPU retires the whole overlay cluster when its nearest point
    // exceeds 34 m. Ensure colour has already faded at that boundary.
    let overlay_ray = in.world_position - view.world_position;
    overlay_alpha *= 1.0 - smoothstep(900.0, 1156.0, dot(overlay_ray, overlay_ray));
#endif
    if overlay_alpha <= 0.0 {
        discard;
    }
#endif
#ifdef DIRECTOR_MASK
    if source.a < (f32(in.surface.y) / 63.0) {
        discard;
    }
#endif
    let length2 = dot(in.normal, in.normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
    let sun = max(dot(n, normalize(vec3<f32>(-0.38, 0.72, 0.58))), 0.0);
    let hemi = n.y * 0.5 + 0.5;
    let sky_fill = mix(vec3<f32>(0.045, 0.058, 0.095), vec3<f32>(0.135, 0.165, 0.235), hemi);
    var illumination: vec3<f32>;
    if in.surface.w != 0u {
        illumination = vec3<f32>(1.15);
    } else if in.surface.z != 0u {
        let irradiance = min(textureSampleLevel(lightmap_atlas, lightmap_sampler, in.lighting_uv, 0.0).rgb * ((3100.0 / 1024.0) * view.exposure), vec3<f32>(8.0));
        let sculpt = mix(0.88, 1.10, sun * 0.50 + hemi * 0.50);
        illumination = irradiance * 0.85 * sculpt + sky_fill * 0.14;
    } else {
        illumination = sky_fill * 0.72 + vec3<f32>(0.24, 0.20, 0.17) * sun;
    }
#ifdef DM_PARTICLE_LIGHTS
    if in.surface.w == 0u {
        for (var i = 0u; i < scene.lights.counts.x; i++) {
            illumination += particle_diffuse(scene.lights.sources[i], in.world_position, n, view.exposure);
        }
    }
#endif
    let linear = source.rgb * illumination;
    let view_vec = in.world_position - view.world_position;
    let distance = length(view_vec);
    let t = clamp((distance - scene.fog_range.x) / max(scene.fog_range.y - scene.fog_range.x, 0.001), 0.0, 1.0);
    let fog = t * t * (3.0 - 2.0 * t) * 0.90;
    var sky: vec3<f32>;
    if scene.fog_range.w >= 0.0 {
        let d = normalize(view_vec);
        // Source 2 cubemap Z-up direction: inverse of spatial::world([sx, sy, sz]) = [sx, sz, -sy].
        let cube_dir = vec3<f32>(d.x, -d.z, d.y);
        let mip = min(4.5, scene.fog_range.w);
        sky = clamp(
            textureSampleLevel(skybox_tex, skybox_sampler, cube_dir, mip).rgb * scene.fog_range.z,
            vec3<f32>(0.0),
            vec3<f32>(12.0),
        );
    } else {
        sky = dusk_fog_color(view_vec);
    }
    let shaded = scene_to_target(mix(linear, sky, fog));
#ifdef DIRECTOR_OVERLAY
    return vec4<f32>(shaded, overlay_alpha);
#else
    return vec4<f32>(shaded, 1.0);
#endif
}
