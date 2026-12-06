#import bevy_pbr::{
    forward_io::{Vertex, VertexOutput},
    mesh_functions::{get_world_from_local, mesh_normal_local_to_world, mesh_position_local_to_world},
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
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
@group(#{MATERIAL_BIND_GROUP}) @binding(5) var<storage, read> baked_bones: array<mat4x4<f32>>;
@group(#{MATERIAL_BIND_GROUP}) @binding(6) var<uniform> frame_info: vec4<u32>;

@vertex
fn vertex(in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let pose_from_local = get_world_from_local(in.instance_index);
#ifdef SKINNED
    let off = frame_info.x;
    let skin_mtx = in.joint_weights.x * baked_bones[off + in.joint_indices.x]
        + in.joint_weights.y * baked_bones[off + in.joint_indices.y]
        + in.joint_weights.z * baked_bones[off + in.joint_indices.z]
        + in.joint_weights.w * baked_bones[off + in.joint_indices.w];
    let world_from_local = pose_from_local * skin_mtx;
#else
    let world_from_local = pose_from_local;
#endif
    out.world_position = mesh_position_local_to_world(world_from_local, vec4<f32>(in.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
#ifdef VERTEX_NORMALS
#ifdef SKINNED
    let raw_n = mat3x3<f32>(
        world_from_local[0].xyz,
        world_from_local[1].xyz,
        world_from_local[2].xyz,
    ) * in.normal;
    let n2 = dot(raw_n, raw_n);
    out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), raw_n * inverseSqrt(max(0.0001, n2)), n2 > 0.0001);
#else
    out.world_normal = mesh_normal_local_to_world(in.normal, in.instance_index);
#endif
#else
    out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
#endif
#ifdef VERTEX_UVS_A
    out.uv = in.uv;
#endif
#ifdef VERTEX_UVS_B
    out.uv_b = in.uv_b;
#endif
#ifdef VERTEX_TANGENTS
    out.world_tangent = vec4<f32>(1.0, 0.0, 0.0, 1.0);
#endif
#ifdef VERTEX_COLORS
    out.color = in.color;
#endif
#ifdef VERTEX_OUTPUT_INSTANCE_INDEX
    out.instance_index = in.instance_index;
#endif
    return out;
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
