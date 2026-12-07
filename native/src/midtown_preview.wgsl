#import bevy_pbr::{
    mesh_functions::{get_world_from_local, mesh_position_local_to_world, mesh_normal_local_to_world},
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var albedo_atlas: texture_2d_array<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var albedo_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(2) var lightmap_atlas: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(3) var lightmap_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(4) var<uniform> fog_range: vec4<f32>;

struct Vertex {
    @builtin(instance_index) instance: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_uv: vec2<f32>,
    @location(3) lighting_uv: vec2<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) surface: vec4<u32>,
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

@vertex
fn vertex(in: Vertex) -> Raster {
    var out: Raster;
    let world = mesh_position_local_to_world(get_world_from_local(in.instance), vec4<f32>(in.position, 1.0));
    out.clip_position = position_world_to_clip(world.xyz);
    out.world_position = world.xyz;
    out.normal = mesh_normal_local_to_world(in.normal, in.instance);
    out.albedo_uv = in.albedo_uv;
    out.lighting_uv = in.lighting_uv;
    out.tint = in.tint;
    out.surface = in.surface;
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

fn deadlock_filmic(hdr: vec3<f32>) -> vec3<f32> {
    let white_point = 3.9996;
    let scaled = min(max(hdr, vec3<f32>(0.0)) * (2.8 * 0.8992), vec3<f32>(white_point));
    let white_scale = vec3<f32>(1.0) / hable_partial(vec3<f32>(white_point));
    return clamp(hable_partial(scaled) * white_scale, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fragment(in: Raster) -> @location(0) vec4<f32> {
    let source = textureSample(albedo_atlas, albedo_sampler, in.albedo_uv, i32(in.surface.x)) * in.tint;
#ifdef DIRECTOR_MASK
    if source.a < (f32(in.surface.y) / 255.0) {
        discard;
    }
#endif
    let length2 = dot(in.normal, in.normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
    let sun = max(dot(n, normalize(vec3<f32>(-0.38, 0.72, 0.58))), 0.0);
    let hemi = n.y * 0.5 + 0.5;
    let sky_fill = mix(vec3<f32>(0.052, 0.064, 0.092), vec3<f32>(0.135, 0.165, 0.225), hemi);
    var illumination: vec3<f32>;
    if in.surface.w != 0u {
        illumination = vec3<f32>(1.35);
    } else if in.surface.z != 0u {
        let irradiance = min(textureSampleLevel(lightmap_atlas, lightmap_sampler, in.lighting_uv, 0.0).rgb * view.exposure, vec3<f32>(12.0));
        let sculpt = mix(0.76, 1.18, sun * 0.55 + hemi * 0.45);
        illumination = irradiance * 0.48 * sculpt + sky_fill * 0.48;
    } else {
        illumination = sky_fill * 0.92 + vec3<f32>(0.36, 0.31, 0.27) * sun;
    }
    let linear = source.rgb * illumination;
    let view_vec = in.world_position - view.world_position;
    let distance = length(view_vec);
    let t = clamp((distance - fog_range.x) / max(fog_range.y - fog_range.x, 0.001), 0.0, 1.0);
    let fog = t * t * (3.0 - 2.0 * t) * 0.82;
    let sky = dusk_fog_color(view_vec);
    let shaded = deadlock_filmic(mix(linear, sky, fog));
#ifdef DIRECTOR_OPAQUE
    return vec4<f32>(shaded, 1.0);
#else
    return vec4<f32>(shaded, source.a * (1.0 - fog));
#endif
}
