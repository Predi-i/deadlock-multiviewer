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
    let sun = max(dot(n, vec3<f32>(-0.35, 0.73, 0.586)), 0.0);
    let hemi = n.y * 0.12 + 0.88;
    var illumination = vec3<f32>((0.34 + sun * 0.42) * hemi);
    if in.surface.z != 0u {
        let irradiance = min(textureSampleLevel(lightmap_atlas, lightmap_sampler, in.lighting_uv, 0.0).rgb * view.exposure, vec3<f32>(16.0));
        let baked = irradiance / (vec3<f32>(1.0) + irradiance);
        illumination = illumination * 0.78 + baked * 0.72;
    }
    if in.surface.w != 0u {
        illumination = vec3<f32>(1.0);
    }
    // Keep baked contrast from overpowering the action in the small previews.
    let luma = dot(source.rgb, vec3<f32>(0.299, 0.587, 0.114));
    let clean_albedo = mix(vec3<f32>(luma), source.rgb, 0.78);
    let linear = clean_albedo * illumination;
    let shaded = linear / (vec3<f32>(0.64) + linear * 0.62);
    let distance = length(view.world_position - in.world_position);
    let fog = clamp((distance - fog_range.x) / max(fog_range.y - fog_range.x, 0.001), 0.0, 1.0);
    let sky = vec3<f32>(0.055, 0.088, 0.125);
#ifdef DIRECTOR_OPAQUE
    return vec4<f32>(mix(shaded, sky, fog), 1.0);
#else
    return vec4<f32>(mix(shaded, sky, fog), source.a * (1.0 - fog));
#endif
}
