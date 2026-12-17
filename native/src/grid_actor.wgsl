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
    let key_dir = normalize(vec3<f32>(-0.38, 0.72, 0.58));
    let view_dir = normalize(view.world_position - in.world_position.xyz);
    let wrapped = clamp((dot(n, key_dir) + 0.35) / 1.35, 0.0, 1.0);
    let key_ramp = mix(wrapped, smoothstep(0.14, 0.66, wrapped), 0.55);
    let hemi = n.y * 0.5 + 0.5;
    let shadow_fill = mix(vec3<f32>(0.11, 0.14, 0.20), vec3<f32>(0.23, 0.28, 0.37), hemi);
    let key_light = vec3<f32>(0.68, 0.62, 0.56) * key_ramp;
    let half_vec = normalize(key_dir + view_dir);
    let spec = pow(max(dot(n, half_vec), 0.0), 26.0) * 0.14 * key_ramp;
    let fresnel = pow(1.0 - max(dot(n, view_dir), 0.0), 3.2);
    let rim_mask = smoothstep(0.22, 0.78, fresnel) * clamp(n.y * 0.35 + 0.75, 0.18, 1.0);
    let rim = mix(vec3<f32>(0.28, 0.46, 0.78), vec3<f32>(0.85, 0.68, 0.52), key_ramp * 0.65) * rim_mask * 0.36;
    let emissive_sample = textureSample(emissive_texture, emissive_sampler, uv).rgb;
    let linear = albedo.rgb * (shadow_fill + key_light) + vec3<f32>(spec) + rim + uniforms.emissive.rgb * emissive_sample * 1.45;
    let dist = length(view.world_position - in.world_position.xyz);
    let t = clamp((dist - uniforms.fog_range.x) / max(uniforms.fog_range.y - uniforms.fog_range.x, 0.001), 0.0, 1.0);
    let fog = t * t * (3.0 - 2.0 * t) * 0.82;
    let sky = vec3<f32>(0.068, 0.105, 0.165);
    let lit = scene_to_target(mix(linear, sky, fog));
#ifdef DIRECTOR_OPAQUE
    return vec4<f32>(lit, 1.0);
#else
    return vec4<f32>(lit, albedo.a * (1.0 - fog));
#endif
}
