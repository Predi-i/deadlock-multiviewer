#import bevy_pbr::{
    forward_io::VertexOutput,
    mesh_view_bindings::view,
}

struct GridMaterialUniforms {
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    fog_range: vec4<f32>,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> uniforms: GridMaterialUniforms;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var base_color_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(2) var base_color_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(3) var emissive_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(4) var emissive_sampler: sampler;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
#ifdef VERTEX_UVS_A
    let uv = in.uv;
#else
    let uv = vec2<f32>(0.0, 0.0);
#endif
    var albedo = textureSample(base_color_texture, base_color_sampler, uv) * uniforms.base_color;
#ifdef VERTEX_COLORS
    albedo *= in.color;
#endif
#ifdef DIRECTOR_MASK
    if albedo.a < uniforms.emissive.w {
        discard;
    }
#endif
#ifdef VERTEX_NORMALS
    let length2 = dot(in.world_normal, in.world_normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
#else
    let n = vec3<f32>(0.0, 1.0, 0.0);
#endif
    let sun = max(dot(n, vec3<f32>(-0.35, 0.73, 0.586)), 0.0);
    let hemi = n.y * 0.14 + 0.86;
    let illumination = (0.42 + sun * 0.44) * hemi;
    let emissive_sample = textureSample(emissive_texture, emissive_sampler, uv).rgb;
    let linear = albedo.rgb * illumination + uniforms.emissive.rgb * emissive_sample;
    let shaded = linear / (vec3<f32>(0.64) + linear * 0.62);
    let dist = length(view.world_position - in.world_position.xyz);
    let fog = clamp((dist - uniforms.fog_range.x) / max(uniforms.fog_range.y - uniforms.fog_range.x, 0.001), 0.0, 1.0);
    let sky = vec3<f32>(0.055, 0.088, 0.125);
    let lit = mix(shaded, sky, fog);
#ifdef DIRECTOR_OPAQUE
    return vec4<f32>(lit, 1.0);
#else
    return vec4<f32>(lit, albedo.a * (1.0 - fog));
#endif
}
