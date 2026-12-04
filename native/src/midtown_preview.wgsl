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
    @location(5) surface: vec4<f32>,
}

struct Raster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_uv: vec2<f32>,
    @location(3) lighting_uv: vec2<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) @interpolate(flat) surface: vec4<f32>,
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
    if source.a < in.surface.y {
        discard;
    }
#endif
    let sun = max(dot(normalize(in.normal), vec3<f32>(-0.35, 0.73, 0.586)), 0.0);
    var illumination = vec3<f32>(0.31 + sun * 0.40);
    if in.surface.z > 0.5 {
        let irradiance = textureSampleLevel(lightmap_atlas, lightmap_sampler, in.lighting_uv, 0.0).rgb;
        illumination = vec3<f32>(0.065 + sun * 0.09) + irradiance * view.exposure * 0.68;
    }
    if in.surface.w > 0.5 {
        illumination = vec3<f32>(1.0);
    }
    let linear = source.rgb * illumination;
    // Keep detail in bright baked areas without leaving dark interiors uniformly gray.
    let shaded = linear / (vec3<f32>(0.66) + linear * 0.65);
    let distance = length(view.world_position - in.world_position);
    let fog = clamp((distance - fog_range.x) / (fog_range.y - fog_range.x), 0.0, 1.0);
    let sky = vec3<f32>(0.047, 0.078, 0.113);
#ifdef DIRECTOR_OPAQUE
    return vec4<f32>(mix(shaded, sky, fog), 1.0);
#else
    return vec4<f32>(mix(shaded, sky, fog), source.a * (1.0 - fog));
#endif
}
