struct AtlasView {
    clip_from_world: mat4x4<f32>,
    world_from_view: mat4x4<f32>,
    world_position: vec4<f32>,
    fog_range: vec4<f32>,
}

struct AtlasInstance {
    world_from_local: mat4x4<f32>,
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    extra: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: AtlasView;

#ifdef CLUSTER_PASS

@group(1) @binding(0) var albedo_atlas: texture_2d_array<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;
@group(1) @binding(2) var lightmap_atlas: texture_2d<f32>;
@group(1) @binding(3) var lightmap_sampler: sampler;

struct ClusterVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_uv: vec2<f32>,
    @location(3) lighting_uv: vec2<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) surface: vec4<u32>,
}

struct ClusterRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_uv: vec2<f32>,
    @location(3) lighting_uv: vec2<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) @interpolate(flat) surface: vec4<u32>,
}

@vertex
fn cluster_vertex(in: ClusterVertex) -> ClusterRaster {
    var out: ClusterRaster;
    out.clip_position = view.clip_from_world * vec4<f32>(in.position, 1.0);
    out.world_position = in.position;
    out.normal = in.normal;
    out.albedo_uv = in.albedo_uv;
    out.lighting_uv = in.lighting_uv;
    out.tint = in.tint;
    out.surface = in.surface;
    return out;
}

@fragment
fn cluster_fragment(in: ClusterRaster) -> @location(0) vec4<f32> {
    let source = textureSample(albedo_atlas, albedo_sampler, in.albedo_uv, i32(in.surface.x)) * in.tint;
#ifdef ATLAS_MASK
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
        let irradiance = min(textureSampleLevel(lightmap_atlas, lightmap_sampler, in.lighting_uv, 0.0).rgb * view.fog_range.z, vec3<f32>(16.0));
        let baked = irradiance / (vec3<f32>(1.0) + irradiance);
        illumination = illumination * 0.78 + baked * 0.72;
    }
    if in.surface.w != 0u {
        illumination = vec3<f32>(1.0);
    }
    let luma = dot(source.rgb, vec3<f32>(0.299, 0.587, 0.114));
    let clean_albedo = mix(vec3<f32>(luma), source.rgb, 0.78);
    let linear = clean_albedo * illumination;
    let shaded = linear / (vec3<f32>(0.64) + linear * 0.62);
    let dist = length(view.world_position.xyz - in.world_position);
    let fog = clamp((dist - view.fog_range.x) / max(view.fog_range.y - view.fog_range.x, 0.001), 0.0, 1.0);
    let sky = vec3<f32>(0.055, 0.088, 0.125);
    return vec4<f32>(mix(shaded, sky, fog), 1.0);
}

#else

@group(1) @binding(0) var<storage, read> instances: array<AtlasInstance>;
@group(2) @binding(0) var base_tex: texture_2d<f32>;
@group(2) @binding(1) var base_samp: sampler;
@group(2) @binding(2) var emissive_tex: texture_2d<f32>;
@group(2) @binding(3) var emissive_samp: sampler;
@group(2) @binding(4) var<storage, read> bones: array<mat4x4<f32>>;

struct MeshVertex {
    @builtin(instance_index) instance_idx: u32,
    @location(0) position: vec3<f32>,
#ifdef VERTEX_NORMALS
    @location(1) normal: vec3<f32>,
#endif
#ifdef VERTEX_UVS_A
    @location(2) uv: vec2<f32>,
#endif
#ifdef VERTEX_COLORS
    @location(3) color: vec4<f32>,
#endif
#ifdef ATLAS_BONES
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
#endif
}

struct MeshRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) instance_idx: u32,
}

@vertex
fn mesh_vertex(in: MeshVertex) -> MeshRaster {
    var out: MeshRaster;
    let inst = instances[in.instance_idx];
#ifdef VERTEX_UVS_A
    var uv = in.uv;
#else
    var uv = vec2<f32>(0.0, 0.0);
#endif
#ifdef VERTEX_NORMALS
    let local_n = in.normal;
#else
    let local_n = vec3<f32>(0.0, 1.0, 0.0);
#endif
#ifdef VERTEX_COLORS
    var vcolor = in.color;
#else
    var vcolor = vec4<f32>(1.0, 1.0, 1.0, 1.0);
#endif

    var world_pos = vec3<f32>(0.0);
    var world_n = vec3<f32>(0.0, 1.0, 0.0);

#ifdef ATLAS_PARTICLE
    let card = inst.extra;
    let tf = inst.world_from_local;
    var fade = 1.0;
    if card.x == 4.0 {
        let axis = tf[2].xyz;
        let tangent = normalize(axis);
        let center = tf[3].xyz;
        let spine = center + in.position.z * axis;
        var right = cross(tangent, view.world_position.xyz - center);
        if dot(right, right) < 0.00001 {
            right = cross(tangent, view.world_from_view[1].xyz);
        }
        if dot(right, right) < 0.00001 {
            right = cross(tangent, view.world_from_view[0].xyz);
        }
        right = normalize(right);
        world_pos = spine + right * in.position.x * length(tf[0].xyz);
        world_n = cross(right, tangent);
        if card.y > 0.0 {
            uv.y = (uv.y - card.z) * length(axis) / card.y + card.z;
        }
    } else if card.x != 0.0 {
        let center = tf[3].xyz;
        let edge = tf[0].xyz;
        let width = length(edge);
        let height = length(tf[1].xyz);
        let roll = atan2(-edge.z, edge.x);
        let raw = in.position.xy * vec2<f32>(width, height);
        let offset = vec2<f32>(raw.x * cos(roll) - raw.y * sin(roll), raw.x * sin(roll) + raw.y * cos(roll));
        var scale = 1.0;
        let distance = length(center - view.world_position.xyz);
        if card.y > 0.0 {
            scale = min(1.0, 2.0 * card.y * distance / max(0.00001, max(width, height)));
        }
        if card.w > card.z {
            let ratio = 0.5 * max(width, height) / max(distance, 0.00001);
            fade = 1.0 - clamp((ratio - card.z) / (card.w - card.z), 0.0, 1.0);
        }
        var right = view.world_from_view[0].xyz;
        var up = view.world_from_view[1].xyz;
        if card.x == 2.0 {
            up = vec3<f32>(0.0, 1.0, 0.0);
            right = cross(up, view.world_from_view[2].xyz);
        } else if card.x == 3.0 {
            right = vec3<f32>(1.0, 0.0, 0.0);
            up = vec3<f32>(0.0, 0.0, -1.0);
        }
        world_pos = center + scale * (right * offset.x + up * offset.y);
        world_n = cross(right, up);
    } else {
        world_pos = (tf * vec4<f32>(in.position, 1.0)).xyz;
        world_n = mat3x3<f32>(tf[0].xyz, tf[1].xyz, tf[2].xyz) * local_n;
    }
    vcolor = vec4<f32>(vcolor.rgb, vcolor.a * fade);
#else
#ifdef ATLAS_SKINNED
    let off = bitcast<u32>(inst.extra.x);
    let world_from_local = in.joint_weights.x * bones[off + in.joint_indices.x]
        + in.joint_weights.y * bones[off + in.joint_indices.y]
        + in.joint_weights.z * bones[off + in.joint_indices.z]
        + in.joint_weights.w * bones[off + in.joint_indices.w];
#else
#ifdef ATLAS_BAKED_UNIT
    let off = bitcast<u32>(inst.extra.x);
    let skin_mtx = in.joint_weights.x * bones[off + in.joint_indices.x]
        + in.joint_weights.y * bones[off + in.joint_indices.y]
        + in.joint_weights.z * bones[off + in.joint_indices.z]
        + in.joint_weights.w * bones[off + in.joint_indices.w];
    let world_from_local = inst.world_from_local * skin_mtx;
#else
    let world_from_local = inst.world_from_local;
#endif
#endif
    world_pos = (world_from_local * vec4<f32>(in.position, 1.0)).xyz;
    world_n = mat3x3<f32>(
        world_from_local[0].xyz,
        world_from_local[1].xyz,
        world_from_local[2].xyz,
    ) * local_n;
#endif

    out.world_position = world_pos;
    out.clip_position = view.clip_from_world * vec4<f32>(world_pos, 1.0);
    out.world_normal = world_n;
    out.uv = uv;
    out.color = vcolor;
    out.instance_idx = in.instance_idx;
    return out;
}

@fragment
fn mesh_fragment(in: MeshRaster) -> @location(0) vec4<f32> {
    let inst = instances[in.instance_idx];
    var albedo = textureSample(base_tex, base_samp, in.uv) * inst.base_color * in.color;
#ifdef ATLAS_MASK
    if albedo.a < inst.emissive.w {
        discard;
    }
#endif
#ifdef ATLAS_UNLIT
    let emissive_sample = textureSample(emissive_tex, emissive_samp, in.uv).rgb;
    let linear = albedo.rgb + inst.emissive.rgb * emissive_sample;
#ifdef ATLAS_OPAQUE
    return vec4<f32>(linear, 1.0);
#else
    return vec4<f32>(linear, albedo.a);
#endif
#else
    let length2 = dot(in.world_normal, in.world_normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
    let sun = max(dot(n, vec3<f32>(-0.35, 0.73, 0.586)), 0.0);
    let hemi = n.y * 0.14 + 0.86;
    let illumination = (0.42 + sun * 0.44) * hemi;
    let emissive_sample = textureSample(emissive_tex, emissive_samp, in.uv).rgb;
    let linear = albedo.rgb * illumination + inst.emissive.rgb * emissive_sample;
    let shaded = linear / (vec3<f32>(0.64) + linear * 0.62);
    let dist = length(view.world_position.xyz - in.world_position);
    let fog = clamp((dist - view.fog_range.x) / max(view.fog_range.y - view.fog_range.x, 0.001), 0.0, 1.0);
    let sky = vec3<f32>(0.055, 0.088, 0.125);
    let lit = mix(shaded, sky, fog);
#ifdef ATLAS_OPAQUE
    return vec4<f32>(lit, 1.0);
#else
    return vec4<f32>(lit, albedo.a * (1.0 - fog));
#endif
#endif
}

#endif
