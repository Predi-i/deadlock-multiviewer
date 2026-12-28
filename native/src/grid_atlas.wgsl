#ifdef ATLAS_PARTICLE
#import multiviewer::objective_card_basis::upright_right
#endif

struct AtlasView {
    clip_from_world: mat4x4<f32>,
    world_from_view: mat4x4<f32>,
    world_position: vec4<f32>,
    fog_range: vec4<f32>,
    sky_params: vec4<f32>,
#ifdef DM_PARTICLE_LIGHTS
    lights: ViewLights,
#endif
}

struct AtlasInstance {
    world_from_local: mat4x4<f32>,
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    extra: vec4<f32>,
}

const ATLAS_COLS_F: f32 = 4.0;
const ATLAS_ROWS_F: f32 = 3.0;
// Pre-normalized directional light and dusk sun azimuth constants.
const KEY_DIR_NORM: vec3<f32> = vec3<f32>(-0.38068808, 0.72130376, 0.58105022);
const SUN_DIR_NORM: vec3<f32> = vec3<f32>(-0.45990798, 0.119976, 0.87982397);

fn dusk_sky_color(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let horizon_t = clamp(d.y * 2.2, 0.0, 1.0);
    let zenith_t = sqrt(clamp(d.y, 0.0, 1.0));
    let ground_t = clamp(-d.y * 3.0, 0.0, 1.0);

    let horizon = vec3<f32>(0.21, 0.145, 0.155);
    let mid_sky = vec3<f32>(0.068, 0.115, 0.195);
    let zenith = vec3<f32>(0.022, 0.050, 0.115);
    let ground = vec3<f32>(0.028, 0.040, 0.062);

    var sky = mix(horizon, mid_sky, smoothstep(0.0, 0.45, horizon_t));
    sky = mix(sky, zenith, zenith_t);
    sky = mix(sky, ground, ground_t);

    // Subtle warm sunset glow along the Midtown dusk azimuth.
    let sd = max(dot(d, SUN_DIR_NORM), 0.0);
    let sd2 = sd * sd;
    let sun_glow = (sd2 * sd2 * sd2) * smoothstep(-0.15, 0.35, d.y);
    sky += vec3<f32>(0.36, 0.17, 0.09) * sun_glow;
    return sky;
}

fn fog_factor(world_pos: vec3<f32>, cam_pos: vec3<f32>, fog_range: vec4<f32>) -> f32 {
    let delta = cam_pos - world_pos;
    let dist_sq = dot(delta, delta);
    if dist_sq <= fog_range.x * fog_range.x {
        return 0.0;
    }
    let dist = sqrt(dist_sq);
    let linear_fog = clamp((dist - fog_range.x) / max(fog_range.y - fog_range.x, 0.001), 0.0, 1.0);
    // Keep street-level interiors crisp while blending distant skyline smoothly.
    return linear_fog * linear_fog * (3.0 - 2.0 * linear_fog) * 0.82;
}

#ifdef SCENE_PASS

@group(0) @binding(0) var<uniform> view: AtlasView;

#ifdef SKY_PASS

@group(1) @binding(0) var skybox_tex: texture_cube<f32>;
@group(1) @binding(1) var skybox_sampler: sampler;
@group(1) @binding(2) var<uniform> sky_cube_params: vec4<f32>;

struct SkyRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_ray: vec3<f32>,
}

@vertex
fn sky_vertex(@builtin(vertex_index) vid: u32) -> SkyRaster {
    var out: SkyRaster;
    let x = select(-1.0, 3.0, vid == 1u);
    let y = select(-1.0, 3.0, vid == 2u);
    let ndc = vec2<f32>(x, y);
    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    let view_ray = vec3<f32>(ndc.x * view.sky_params.x, ndc.y * view.sky_params.y, -1.0);
    out.world_ray = (view.world_from_view * vec4<f32>(view_ray, 0.0)).xyz;
    return out;
}

@fragment
fn sky_fragment(in: SkyRaster) -> @location(0) vec4<f32> {
    if sky_cube_params.w >= 0.0 {
        let d = normalize(in.world_ray);
        let cube_dir = vec3<f32>(d.x, -d.z, d.y);
        let sky = clamp(
            textureSampleLevel(skybox_tex, skybox_sampler, cube_dir, 0.0).rgb * sky_cube_params.rgb,
            vec3<f32>(0.0),
            vec3<f32>(12.0),
        );
        return vec4<f32>(sky, 1.0);
    }
    return vec4<f32>(dusk_sky_color(in.world_ray), 1.0);
}

#else
#ifdef CLUSTER_PASS

@group(1) @binding(0) var albedo_atlas: texture_2d_array<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;
@group(1) @binding(2) var lightmap_atlas: texture_2d<f32>;
@group(1) @binding(3) var lightmap_sampler: sampler;
@group(1) @binding(4) var skybox_tex: texture_cube<f32>;
@group(1) @binding(5) var skybox_sampler: sampler;

fn decode_pos_21(p: vec2<u32>) -> vec3<f32> {
    let qx = p.x & 0x1FFFFFu;
    let qy = (p.x >> 21u) | ((p.y & 0x3FFu) << 11u);
    let qz = (p.y >> 10u) & 0x1FFFFFu;
    let scale = 768.0 / 2097151.0;
    return vec3<f32>(f32(qx), f32(qy), f32(qz)) * scale + vec3<f32>(-384.0);
}

fn decode_oct_snorm8_raw(packed: u32) -> vec3<f32> {
    let sx = bitcast<i32>(packed << 24u) >> 24;
    let sy = bitcast<i32>(packed << 16u) >> 24;
    let ex = clamp(f32(sx) * (1.0 / 127.0), -1.0, 1.0);
    let ey = clamp(f32(sy) * (1.0 / 127.0), -1.0, 1.0);
    var n = vec3<f32>(ex, ey, 1.0 - abs(ex) - abs(ey));
    if n.z < 0.0 {
        let sx_f = select(-1.0, 1.0, n.x >= 0.0);
        let sy_f = select(-1.0, 1.0, n.y >= 0.0);
        n = vec3<f32>((1.0 - abs(n.y)) * sx_f, (1.0 - abs(n.x)) * sy_f, n.z);
    }
    return n;
}

struct ClusterVertex {
    @location(0) pos_packed: vec2<u32>,
    @location(1) albedo_uv: vec2<f32>,
    @location(2) lighting_uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) norm_surf: u32,
}

struct ClusterRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uvs: vec4<f32>,
#ifdef ATLAS_OVERLAY
    @location(3) tint: vec4<f32>,
#else
#ifdef ATLAS_MASK
    @location(3) tint: vec4<f32>,
#else
    @location(3) tint: vec3<f32>,
#endif
#endif
    @location(4) @interpolate(flat) surface: u32,
}

#ifdef ATLAS_OVERLAY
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
fn cluster_vertex(in: ClusterVertex) -> ClusterRaster {
    var out: ClusterRaster;
    let pos = decode_pos_21(in.pos_packed);
    out.clip_position = view.clip_from_world * vec4<f32>(pos, 1.0);
    out.world_position = pos;
    let raw_n = decode_oct_snorm8_raw(in.norm_surf);
#ifdef ATLAS_OVERLAY
    let norm_n = normalize(raw_n);
    out.normal = norm_n;
    out.clip_position.z = overlay_clip_z(out.clip_position, norm_n, pos - view.world_position.xyz);
    out.tint = in.tint;
#else
    // Fragment shader normalizes `in.normal` via inverseSqrt; skipping per-vertex sqrt saves
    // 10-15M sqrts/frame across 12 Grid views.
    out.normal = raw_n;
#ifdef ATLAS_MASK
    out.tint = in.tint;
#else
    out.tint = in.tint.rgb;
#endif
#endif
    out.uvs = vec4<f32>(in.albedo_uv * 64.0, in.lighting_uv);
    out.surface = in.norm_surf >> 16u;
    return out;
}

@fragment
fn cluster_fragment(in: ClusterRaster) -> @location(0) vec4<f32> {
    let layer = i32(in.surface & 0xFFu);
    let texel = textureSample(albedo_atlas, albedo_sampler, in.uvs.xy, layer);
#ifdef ATLAS_OVERLAY
    let source_rgb = texel.rgb * in.tint.rgb;
    var overlay_alpha = texel.a * in.tint.a;
#ifdef ATLAS_OVERLAY_FADE
    // The CPU retires the whole overlay cluster when its nearest point
    // exceeds 34 m. Ensure colour has already faded at that boundary.
    let overlay_ray = in.world_position - view.world_position.xyz;
    overlay_alpha *= 1.0 - smoothstep(900.0, 1156.0, dot(overlay_ray, overlay_ray));
#endif
    if overlay_alpha <= 0.0 {
        discard;
    }
#else
#ifdef ATLAS_MASK
    let source_rgb = texel.rgb * in.tint.rgb;
    let source_a = texel.a * in.tint.a;
    if source_a < (f32((in.surface >> 8u) & 0x3Fu) * (1.0 / 63.0)) {
        discard;
    }
#else
    let source_rgb = texel.rgb * in.tint;
#endif
#endif
    let length2 = dot(in.normal, in.normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
    let sun = max(dot(n, KEY_DIR_NORM), 0.0);
    let hemi = n.y * 0.5 + 0.5;
    let sky_fill = mix(vec3<f32>(0.045, 0.058, 0.095), vec3<f32>(0.135, 0.165, 0.235), hemi);

    let has_lm = (in.surface >> 14u) & 1u;
    let is_unlit = (in.surface >> 15u) & 1u;
    var illumination: vec3<f32>;
    if is_unlit != 0u {
        // Unlit/emissive architectural signage & lit windows catch subtle HDR bloom.
        illumination = vec3<f32>(1.15);
    } else if has_lm != 0u {
        // Downsampled 2K HDR lightmap (pre-scaled by 1024x in Rg11b10Ufloat) -> Bevy HDR units.
        let irradiance = min(textureSampleLevel(lightmap_atlas, lightmap_sampler, in.uvs.zw, 0.0).rgb * ((3100.0 / 1024.0) * view.fog_range.z), vec3<f32>(8.0));
        let sculpt = mix(0.88, 1.10, sun * 0.50 + hemi * 0.50);
        illumination = irradiance * 0.85 * sculpt + sky_fill * 0.14;
    } else {
        // Unlightmapped props/trims match the dusk twilight balance without glowing indoors.
        illumination = sky_fill * 0.72 + vec3<f32>(0.24, 0.20, 0.17) * sun;
    }

#ifdef DM_PARTICLE_LIGHTS
    if is_unlit == 0u {
        for (var i = 0u; i < view.lights.counts.x; i++) {
            illumination += particle_diffuse(view.lights.sources[i], in.world_position, n, view.fog_range.z);
        }
    }
#endif
    let linear = source_rgb * illumination;
    let fog = fog_factor(in.world_position, view.world_position.xyz, view.fog_range);
    var lit = linear;
    if fog > 0.001 {
        let dir = in.world_position - view.world_position.xyz;
        var fog_color = dusk_sky_color(dir) * 0.85;
        if view.fog_range.w >= 0.0 {
            let d = normalize(dir);
            let cube_dir = vec3<f32>(d.x, -d.z, d.y);
            let mip = min(4.5, view.fog_range.w);
            fog_color = clamp(
                textureSampleLevel(skybox_tex, skybox_sampler, cube_dir, mip).rgb,
                vec3<f32>(0.0),
                vec3<f32>(4.0),
            );
        }
        lit = mix(linear, fog_color, fog);
    }
#ifdef ATLAS_OVERLAY
    return vec4<f32>(lit, overlay_alpha);
#else
    return vec4<f32>(lit, 1.0);
#endif
}

#else

@group(1) @binding(0) var<storage, read> instances: array<AtlasInstance>;
@group(1) @binding(1) var<storage, read> draw_instances: array<u32>;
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
#ifdef ATLAS_S2_PARTICLE
    @location(6) uv_1: vec2<f32>,
    @location(7) tangent: vec4<f32>,
#endif
}

struct MeshRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) instance_idx: u32,
#ifdef ATLAS_S2_PARTICLE
    @location(5) uv_1: vec2<f32>,
#endif
}

@vertex
fn mesh_vertex(in: MeshVertex) -> MeshRaster {
    var out: MeshRaster;
    let real_inst_idx = draw_instances[in.instance_idx];
    let inst = instances[real_inst_idx];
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

#ifdef ATLAS_S2_PARTICLE
    let mode = in.tangent.x;
    var half_w = in.tangent.y;
    var half_h = in.tangent.z;
    let extra = in.tangent.w;
    var s2_size_fade = 1.0;
    let s2_max_sz = inst.emissive.x;
    let s2_fade_start = inst.emissive.y;
    let s2_fade_end = inst.emissive.z;
    if s2_max_sz > 0.0001 || (s2_fade_end > s2_fade_start && s2_fade_end > 0.0001) {
        let radius = max(half_w, half_h);
        var size_ratio = 0.0;
        if mode >= 1.5 && mode < 2.5 {
            // Trail ribbons retain projected sizing.
            let clip_center = view.clip_from_world * vec4<f32>(in.position, 1.0);
            let clip_w = max(clip_center.w, 0.05);
            size_ratio = radius / max(clip_w * view.sky_params.y, 0.001);
        } else {
            // SpriteCards fade on unclamped radius per unit of camera distance.
            size_ratio = radius / max(distance(in.position, view.world_position.xyz), 0.00001);
        }
        if s2_fade_end > s2_fade_start && s2_fade_end > 0.0001 {
            s2_size_fade = 1.0 - clamp((size_ratio - s2_fade_start) / (s2_fade_end - s2_fade_start), 0.0, 1.0);
        }
        if s2_max_sz > 0.0001 && size_ratio > s2_max_sz {
            let s = s2_max_sz / size_ratio;
            half_w = half_w * s;
            half_h = half_h * s;
        }
    }
    vcolor = vec4<f32>(vcolor.rgb, vcolor.a * s2_size_fade);
    world_pos = in.position;
    if mode < 0.5 {
        let cx = local_n.x * half_w;
        let cy = local_n.y * half_h;
        let roll = local_n.z;
        let c = cos(roll);
        let s = sin(roll);
        let rx = cx * c - cy * s;
        let ry = cx * s + cy * c;
        let right = view.world_from_view[0].xyz;
        let up = view.world_from_view[1].xyz;
        world_pos = in.position + right * rx + up * ry;
    } else if mode < 1.5 {
        let cx = local_n.x * half_w;
        let cy = local_n.y * half_h;
        let roll = local_n.z;
        let c = cos(roll);
        let s = sin(roll);
        let rx = cx * c - cy * s;
        let ry = cx * s + cy * c;
        world_pos = in.position + vec3<f32>(rx, 0.0, -ry);
    } else if mode < 2.5 {
        let axis_len = length(local_n);
        let axis = select(vec3<f32>(0.0, 1.0, 0.0), local_n / axis_len, axis_len > 0.0001);
        let to_cam = view.world_position.xyz - in.position;
        var side = cross(axis, to_cam);
        if dot(side, side) < 0.00001 {
            side = cross(axis, view.world_from_view[1].xyz);
        }
        if dot(side, side) < 0.00001 {
            side = cross(axis, view.world_from_view[0].xyz);
        }
        side = normalize(side);
        world_pos = in.position + side * (extra * half_w);
    } else if mode < 3.5 {
        let cx = local_n.x * half_w;
        let cy = local_n.y * half_h;
        let up = vec3<f32>(0.0, 1.0, 0.0);
        var right = cross(up, view.world_from_view[2].xyz);
        if dot(right, right) < 0.00001 {
            right = vec3<f32>(1.0, 0.0, 0.0);
        } else {
            right = normalize(right);
        }
        world_pos = in.position + right * cx + up * cy;
    } else {
        world_pos = in.position + local_n * half_w;
    }
    out.uv_1 = in.uv_1;
#else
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
            right = upright_right(view.world_from_view[2].xyz, view.world_from_view[0].xyz);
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
    let skin_mtx = in.joint_weights.x * bones[off + in.joint_indices.x]
        + in.joint_weights.y * bones[off + in.joint_indices.y]
        + in.joint_weights.z * bones[off + in.joint_indices.z]
        + in.joint_weights.w * bones[off + in.joint_indices.w];
    let local_p = skin_mtx * vec4<f32>(in.position, 1.0);
    let local_n_sk = mat3x3<f32>(skin_mtx[0].xyz, skin_mtx[1].xyz, skin_mtx[2].xyz) * local_n;
    world_pos = (inst.world_from_local * local_p).xyz;
    world_n = mat3x3<f32>(
        inst.world_from_local[0].xyz,
        inst.world_from_local[1].xyz,
        inst.world_from_local[2].xyz,
    ) * local_n_sk;
#else
#ifdef ATLAS_BAKED_UNIT
    let off = bitcast<u32>(inst.extra.x);
    let skin_mtx = in.joint_weights.x * bones[off + in.joint_indices.x]
        + in.joint_weights.y * bones[off + in.joint_indices.y]
        + in.joint_weights.z * bones[off + in.joint_indices.z]
        + in.joint_weights.w * bones[off + in.joint_indices.w];
    let local_p = skin_mtx * vec4<f32>(in.position, 1.0);
    let local_n_sk = mat3x3<f32>(skin_mtx[0].xyz, skin_mtx[1].xyz, skin_mtx[2].xyz) * local_n;
    world_pos = (inst.world_from_local * local_p).xyz;
    world_n = mat3x3<f32>(
        inst.world_from_local[0].xyz,
        inst.world_from_local[1].xyz,
        inst.world_from_local[2].xyz,
    ) * local_n_sk;
#else
    let world_from_local = inst.world_from_local;
    world_pos = (world_from_local * vec4<f32>(in.position, 1.0)).xyz;
    world_n = mat3x3<f32>(
        world_from_local[0].xyz,
        world_from_local[1].xyz,
        world_from_local[2].xyz,
    ) * local_n;
#endif
#endif
#endif
#endif

    out.world_position = world_pos;
    out.clip_position = view.clip_from_world * vec4<f32>(world_pos, 1.0);
    out.world_normal = world_n;
    out.uv = uv;
    out.color = vcolor;
    out.instance_idx = real_inst_idx;
    return out;
}

@fragment
fn mesh_fragment(in: MeshRaster) -> @location(0) vec4<f32> {
    let inst = instances[in.instance_idx];
#ifdef ATLAS_S2_PARTICLE
    let t0 = textureSample(base_tex, base_samp, in.uv);
    let m0 = inst.extra.x;
    var rgb = t0.rgb;
    var a = t0.a;
    if m0 > 7.5 {
        rgb = vec3<f32>(1.0);
        a = max(t0.r, max(t0.g, t0.b));
    } else if m0 > 6.5 {
        a = t0.a * max(t0.r, max(t0.g, t0.b));
    } else if m0 > 5.5 {
        rgb = vec3<f32>(1.0);
        a = t0.g;
    } else if m0 > 4.5 {
        rgb = vec3<f32>(1.0);
        a = t0.b;
    } else if m0 > 3.5 {
        a = max(t0.r, max(t0.g, t0.b));
    } else if m0 > 2.5 {
        rgb = vec3<f32>(1.0);
        a = t0.r;
    } else if m0 > 1.5 {
        rgb = vec3<f32>(1.0);
        a = t0.a;
    } else if m0 > 0.5 {
        a = 1.0;
    }
    let m1_raw = inst.extra.y;
    let blend_op = floor((m1_raw + 0.5) / 16.0);
    let m1 = m1_raw - blend_op * 16.0;
    if m1 > 0.5 {
        let t1 = textureSample(emissive_tex, emissive_samp, in.uv_1);
        let lower_rgb = rgb;
        let lower_alpha = a;
        var m_rgb = vec3<f32>(1.0);
        var m_a = t1.a;
        var has_rgb = false;
        if m1 > 7.5 {
            m_a = max(t1.r, max(t1.g, t1.b));
        } else if m1 > 6.5 {
            m_rgb = t1.rgb;
            m_a = t1.a * max(t1.r, max(t1.g, t1.b));
            has_rgb = true;
        } else if m1 > 5.5 {
            m_a = t1.g;
        } else if m1 > 4.5 {
            m_a = t1.b;
        } else if m1 > 3.5 {
            m_rgb = t1.rgb;
            m_a = max(t1.r, max(t1.g, t1.b));
            has_rgb = true;
        } else if m1 > 2.5 {
            m_a = t1.r;
        } else if m1 > 1.5 {
            m_a = t1.a;
        } else {
            m_rgb = t1.rgb;
            m_a = t1.a;
            has_rgb = true;
        }
        if blend_op > 3.5 {
            if has_rgb {
                rgb = m_rgb;
            }
            a = m_a;
        } else if blend_op > 2.5 {
            if has_rgb {
                rgb = rgb * m_rgb * 2.0;
            }
            a = clamp(a * m_a * 2.0, 0.0, 1.0);
        } else if blend_op > 1.5 {
            if has_rgb {
                rgb = rgb + m_rgb;
            }
            a = clamp(a + m_a, 0.0, 1.0);
        } else if blend_op > 0.5 {
            a = clamp(a - m_a, 0.0, 1.0);
        } else {
            if has_rgb {
                rgb = rgb * m_rgb;
            }
            a = a * m_a;
        }
        let layer_weight = clamp(inst.emissive.w, 0.0, 1.0);
        rgb = mix(lower_rgb, rgb, layer_weight);
        a = mix(lower_alpha, a, layer_weight);
    }
    let final_rgb = rgb * in.color.rgb;
    let final_a = clamp(a * in.color.a, 0.0, 1.0);
    let blend = inst.extra.z;
    if blend > 1.5 {
        if final_a < 0.003 {
            discard;
        }
        let add_self = clamp(inst.extra.w, 0.0, 1.0);
        return vec4<f32>(final_rgb * final_a, final_a * (1.0 - add_self));
    } else if blend > 0.5 {
        let premul = final_rgb * final_a;
        if max(premul.r, max(premul.g, premul.b)) < 0.002 {
            discard;
        }
        return vec4<f32>(final_rgb, final_a);
    } else {
        if final_a < 0.004 {
            discard;
        }
        return vec4<f32>(final_rgb, final_a);
    }
#else
    var albedo = textureSample(base_tex, base_samp, in.uv) * inst.base_color * in.color;
#ifdef ATLAS_MASK
    if albedo.a < inst.emissive.w {
        discard;
    }
#endif
#ifdef ATLAS_UNLIT
    let emissive_sample = textureSample(emissive_tex, emissive_samp, in.uv).rgb;
#ifdef ATLAS_PARTICLE
    let card_luma = max(albedo.r, max(albedo.g, albedo.b));
    let linear = albedo.rgb + inst.emissive.rgb * emissive_sample * card_luma;
#else
    let linear = albedo.rgb + inst.emissive.rgb * emissive_sample;
#endif
#ifdef ATLAS_OPAQUE
    return vec4<f32>(linear, 1.0);
#else
    return vec4<f32>(linear, albedo.a);
#endif
#else
    let length2 = dot(in.world_normal, in.world_normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal * inverseSqrt(max(0.0001, length2)), length2 > 0.0001);
    let view_dir = normalize(view.world_position.xyz - in.world_position);

    // Deadlock-inspired NPR shading: wrapped terminator + cool dusk shadow + warm key + Fresnel rim.
    let ndotl = dot(n, KEY_DIR_NORM);
    let wrapped = clamp((ndotl + 0.35) * (1.0 / 1.35), 0.0, 1.0);
    let key_ramp = mix(wrapped, smoothstep(0.14, 0.66, wrapped), 0.55);
    let hemi = n.y * 0.5 + 0.5;
    let shadow_fill = mix(vec3<f32>(0.11, 0.14, 0.20), vec3<f32>(0.23, 0.28, 0.37), hemi);
    var key_light = vec3<f32>(0.68, 0.62, 0.56) * key_ramp;
#ifdef DM_PARTICLE_LIGHTS
    for (var i = 0u; i < view.lights.counts.x; i++) {
        key_light += particle_diffuse(view.lights.sources[i], in.world_position, n, view.fog_range.z);
    }
#endif

    // Subtle specular sheen for coats, metal trim, and armor plates (fast integer power x^26).
    let half_vec = normalize(KEY_DIR_NORM + view_dir);
    let ndh = max(dot(n, half_vec), 0.0);
    let s2 = ndh * ndh;
    let s4 = s2 * s2;
    let s8 = s4 * s4;
    let s16 = s8 * s8;
    let spec = (s16 * s8 * s2) * 0.14 * key_ramp;

    // Stylized Fresnel rim light for silhouette readability at tile resolution.
    let ndotv = max(dot(n, view_dir), 0.0);
    let om = 1.0 - ndotv;
    let fresnel = om * om * om;
    let rim_mask = smoothstep(0.22, 0.78, fresnel) * clamp(n.y * 0.35 + 0.75, 0.18, 1.0);
    let rim_color = mix(vec3<f32>(0.28, 0.46, 0.78), vec3<f32>(0.85, 0.68, 0.52), key_ramp * 0.65);
    let rim = rim_color * rim_mask * 0.36;

    var emissive_term = vec3<f32>(0.0);
    if max(inst.emissive.r, max(inst.emissive.g, inst.emissive.b)) > 0.0001 {
        emissive_term = inst.emissive.rgb * textureSampleLevel(emissive_tex, emissive_samp, in.uv, 0.0).rgb * 1.45;
    }
    let linear = albedo.rgb * (shadow_fill + key_light) + vec3<f32>(spec) + rim + emissive_term;

    let fog = fog_factor(in.world_position, view.world_position.xyz, view.fog_range);
    var lit = linear;
    if fog > 0.001 {
        let fog_color = dusk_sky_color(in.world_position - view.world_position.xyz) * 0.85;
        lit = mix(linear, fog_color, fog);
    }
#ifdef ATLAS_OPAQUE
    return vec4<f32>(lit, 1.0);
#else
    return vec4<f32>(lit, albedo.a * (1.0 - fog));
#endif
#endif
#endif
}

#endif
#endif

#else

@group(0) @binding(0) var post_tex_a: texture_2d<f32>;
#ifdef POST_DUAL
@group(0) @binding(1) var post_tex_b: texture_2d<f32>;
@group(0) @binding(2) var post_samp: sampler;
@group(0) @binding(3) var<uniform> post_params: vec4<f32>;
#else
@group(0) @binding(1) var post_samp: sampler;
@group(0) @binding(2) var<uniform> post_params: vec4<f32>;
#endif

struct PostVertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn post_vertex(@builtin(vertex_index) vid: u32) -> PostVertexOut {
    var out: PostVertexOut;
    let x = select(-1.0, 3.0, vid == 1u);
    let y = select(-1.0, 3.0, vid == 2u);
    out.clip_position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

fn tile_uv_bounds(uv: vec2<f32>, texel: vec2<f32>) -> vec4<f32> {
    let grid = vec2<f32>(ATLAS_COLS_F, ATLAS_ROWS_F);
    let tile = clamp(floor(uv * grid), vec2<f32>(0.0), grid - vec2<f32>(1.0));
    let tmin = tile / grid + texel * 0.5;
    let tmax = (tile + vec2<f32>(1.0)) / grid - texel * 0.5;
    return vec4<f32>(tmin, tmax);
}

fn clamp_tile(sample_uv: vec2<f32>, bounds: vec4<f32>) -> vec2<f32> {
    return clamp(sample_uv, bounds.xy, bounds.zw);
}

fn karis_weight(c: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + max(c.r, max(c.g, c.b)));
}

fn soft_threshold(c: vec3<f32>, threshold: f32, knee: f32) -> vec3<f32> {
    let brightness = max(c.r, max(c.g, c.b));
    let soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    let soft_contrib = (soft * soft) / max(4.0 * knee, 0.0001);
    let contrib = max(soft_contrib, brightness - threshold) / max(brightness, 0.0001);
    return max(c * contrib, vec3<f32>(0.0));
}

// Deadlock post_process.slang / basepostprocess_deadlock.vpost filmic Hable curve (E = 0).
const HABLE_WHITE_SCALE: f32 = 1.2535155;

fn hable_partial(x: vec3<f32>) -> vec3<f32> {
    let A = 0.3538;
    let B = 0.3258;
    let CB = 0.08236224;
    let DF = 0.54467154;
    return (x * (A * x + vec3<f32>(CB))) / (x * (A * x + vec3<f32>(B)) + vec3<f32>(DF));
}

fn deadlock_filmic_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    let scaled = min(max(hdr, vec3<f32>(0.0)) * 2.51776, vec3<f32>(3.9996));
    return clamp(hable_partial(scaled) * HABLE_WHITE_SCALE, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn apply_dead_monochrome(rgb: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let dead_mask = u32(post_params.w + 0.5);
    if (dead_mask == 0u) {
        return rgb;
    }
    let ux = clamp(uv.x, 0.0, 0.999999) * 4.0;
    let uy = clamp(uv.y, 0.0, 0.999999) * 3.0;
    let col = min(u32(ux), 3u);
    let row = min(u32(uy), 2u);
    let slot = row * 4u + col;
    if ((dead_mask & (1u << slot)) != 0u) {
        // Cinematic spectator death-cam grade: deep true blacks (no flat gray lift),
        // crisp contrast, 86% desaturation with subtle cold-slate tint, and soft radial vignette.
        let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let desat = mix(vec3<f32>(luma), rgb, 0.14);
        let graded = pow(max(desat, vec3<f32>(0.0)), vec3<f32>(1.28)) * vec3<f32>(0.24, 0.26, 0.30);
        let tile_uv = vec2<f32>(fract(ux), fract(uy));
        let d = (tile_uv - vec2<f32>(0.5)) * vec2<f32>(1.5, 1.35);
        let vig = clamp(1.0 - dot(d, d) * 0.55, 0.28, 1.0);
        return graded * vig;
    }
    return rgb;
}

fn clamp_bloom_tap(t: vec3<f32>) -> vec3<f32> {
    let lum = max(t.r, max(t.g, t.b));
    let cap = 1.6;
    return t * (cap / (cap + lum));
}

@fragment
fn bloom_prefilter_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let texel = post_params.xy;
    let bounds = tile_uv_bounds(in.uv, texel);
    let c0 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-texel.x, -texel.y), bounds), 0.0).rgb;
    let c1 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( texel.x, -texel.y), bounds), 0.0).rgb;
    let c2 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-texel.x,  texel.y), bounds), 0.0).rgb;
    let c3 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( texel.x,  texel.y), bounds), 0.0).rgb;
    let t0 = clamp_bloom_tap(soft_threshold(c0, 1.25, 0.38));
    let t1 = clamp_bloom_tap(soft_threshold(c1, 1.25, 0.38));
    let t2 = clamp_bloom_tap(soft_threshold(c2, 1.25, 0.38));
    let t3 = clamp_bloom_tap(soft_threshold(c3, 1.25, 0.38));
    let w0 = karis_weight(t0);
    let w1 = karis_weight(t1);
    let w2 = karis_weight(t2);
    let w3 = karis_weight(t3);
    let avg = (t0 * w0 + t1 * w1 + t2 * w2 + t3 * w3) / max(w0 + w1 + w2 + w3, 0.0001);
    return vec4<f32>(avg, 1.0);
}

@fragment
fn bloom_down_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let texel = post_params.xy;
    let bounds = tile_uv_bounds(in.uv, texel);
    let c = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv, bounds), 0.0).rgb;
    let a = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-texel.x, -texel.y), bounds), 0.0).rgb;
    let b = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( texel.x, -texel.y), bounds), 0.0).rgb;
    let d = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-texel.x,  texel.y), bounds), 0.0).rgb;
    let e = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( texel.x,  texel.y), bounds), 0.0).rgb;
    return vec4<f32>(c * 0.5 + (a + b + d + e) * 0.125, 1.0);
}

@fragment
fn tonemap_direct_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let hdr = textureSampleLevel(post_tex_a, post_samp, in.uv, 0.0).rgb;
    let ldr = apply_dead_monochrome(deadlock_filmic_tonemap(hdr), in.uv);
    return vec4<f32>(ldr, 1.0);
}

#ifdef POST_DUAL
@fragment
fn bloom_up_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let texel = post_params.xy;
    let bounds = tile_uv_bounds(in.uv, texel);
    // 4-tap bilinear Kawase tent (hardware linear filtering covers 4x4 texels in 4 fetches vs 9).
    let d = texel * 0.75;
    let s0 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-d.x, -d.y), bounds), 0.0).rgb;
    let s1 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( d.x, -d.y), bounds), 0.0).rgb;
    let s2 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-d.x,  d.y), bounds), 0.0).rgb;
    let s3 = textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( d.x,  d.y), bounds), 0.0).rgb;
    let tent = (s0 + s1 + s2 + s3) * 0.25;
    let base = textureSampleLevel(post_tex_b, post_samp, in.uv, 0.0).rgb;
    return vec4<f32>(base + tent * post_params.z, 1.0);
}

@fragment
fn tonemap_composite_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let hdr = textureSampleLevel(post_tex_a, post_samp, in.uv, 0.0).rgb;
    let bloom_bounds = tile_uv_bounds(in.uv, post_params.xy);
    let bloom = textureSampleLevel(post_tex_b, post_samp, clamp_tile(in.uv, bloom_bounds), 0.0).rgb;
    let combined = hdr + bloom * post_params.z;
    let ldr = apply_dead_monochrome(deadlock_filmic_tonemap(combined), in.uv);
    return vec4<f32>(ldr, 1.0);
}
#endif

fn fxaa_luma(rgb: vec3<f32>) -> f32 {
    return sqrt(max(dot(rgb, vec3<f32>(0.299, 0.587, 0.114)), 0.0));
}

fn fxaa_quality(q: i32) -> f32 {
    switch (q) {
        default: { return 1.0; }
        case 5: { return 1.5; }
        case 6, 7, 8, 9: { return 2.0; }
        case 10: { return 4.0; }
        case 11: { return 8.0; }
    }
}

@fragment
fn fxaa_fragment(in: PostVertexOut) -> @location(0) vec4<f32> {
    let inv = post_params.xy;
    let bounds = tile_uv_bounds(in.uv, inv);
    let center = textureSampleLevel(post_tex_a, post_samp, in.uv, 0.0).rgb;
    let l_c = fxaa_luma(center);

    let l_d = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(0.0, -inv.y), bounds), 0.0).rgb);
    let l_u = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(0.0,  inv.y), bounds), 0.0).rgb);
    let l_l = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-inv.x, 0.0), bounds), 0.0).rgb);
    let l_r = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( inv.x, 0.0), bounds), 0.0).rgb);

    let l_min = min(l_c, min(min(l_d, l_u), min(l_l, l_r)));
    let l_max = max(l_c, max(max(l_d, l_u), max(l_l, l_r)));
    let l_range = l_max - l_min;
    if l_range < max(0.0312, l_max * 0.125) {
        return vec4<f32>(center, 1.0);
    }

    let l_dl = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-inv.x, -inv.y), bounds), 0.0).rgb);
    let l_ur = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( inv.x,  inv.y), bounds), 0.0).rgb);
    let l_ul = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>(-inv.x,  inv.y), bounds), 0.0).rgb);
    let l_dr = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(in.uv + vec2<f32>( inv.x, -inv.y), bounds), 0.0).rgb);

    let l_du = l_d + l_u;
    let l_lr = l_l + l_r;
    let edge_h = abs(-2.0 * l_l + (l_dl + l_ul)) + abs(-2.0 * l_c + l_du) * 2.0 + abs(-2.0 * l_r + (l_dr + l_ur));
    let edge_v = abs(-2.0 * l_u + (l_ur + l_ul)) + abs(-2.0 * l_c + l_lr) * 2.0 + abs(-2.0 * l_d + (l_dl + l_dr));
    let is_h = edge_h >= edge_v;

    var step_len = select(inv.x, inv.y, is_h);
    let l1 = select(l_l, l_d, is_h);
    let l2 = select(l_r, l_u, is_h);
    let g1 = l1 - l_c;
    let g2 = l2 - l_c;
    let is1 = abs(g1) >= abs(g2);
    let grad_scaled = 0.25 * max(abs(g1), abs(g2));

    var l_avg = 0.0;
    if is1 {
        step_len = -step_len;
        l_avg = 0.5 * (l1 + l_c);
    } else {
        l_avg = 0.5 * (l2 + l_c);
    }

    var cur_uv = in.uv;
    var step_uv = vec2<f32>(0.0);
    if is_h {
        cur_uv.y += step_len * 0.5;
        step_uv.x = inv.x;
    } else {
        cur_uv.x += step_len * 0.5;
        step_uv.y = inv.y;
    }

    var uv1 = cur_uv - step_uv;
    var uv2 = cur_uv + step_uv;
    var end1 = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(uv1, bounds), 0.0).rgb) - l_avg;
    var end2 = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(uv2, bounds), 0.0).rgb) - l_avg;
    var r1 = abs(end1) >= grad_scaled;
    var r2 = abs(end2) >= grad_scaled;
    var both = r1 && r2;
    uv1 = select(uv1 - step_uv, uv1, r1);
    uv2 = select(uv2 + step_uv, uv2, r2);

    if !both {
        for (var i: i32 = 2; i < 6; i = i + 1) {
            if !r1 {
                end1 = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(uv1, bounds), 0.0).rgb) - l_avg;
            }
            if !r2 {
                end2 = fxaa_luma(textureSampleLevel(post_tex_a, post_samp, clamp_tile(uv2, bounds), 0.0).rgb) - l_avg;
            }
            r1 = abs(end1) >= grad_scaled;
            r2 = abs(end2) >= grad_scaled;
            both = r1 && r2;
            if !r1 { uv1 -= step_uv * fxaa_quality(i); }
            if !r2 { uv2 += step_uv * fxaa_quality(i); }
            if both { break; }
        }
    }

    let d1 = select(in.uv.y - uv1.y, in.uv.x - uv1.x, is_h);
    let d2 = select(uv2.y - in.uv.y, uv2.x - in.uv.x, is_h);
    let is_d1 = d1 < d2;
    let d_final = min(d1, d2);
    let thickness = max(d1 + d2, 0.00001);
    let l_smaller = l_c < l_avg;
    let ok1 = (end1 < 0.0) != l_smaller;
    let ok2 = (end2 < 0.0) != l_smaller;
    let ok = select(ok2, ok1, is_d1);
    var final_off = select(0.0, -d_final / thickness + 0.5, ok);

    let l_box = (1.0 / 12.0) * (2.0 * (l_du + l_lr) + (l_dl + l_ul + l_dr + l_ur));
    let sp1 = clamp(abs(l_box - l_c) / l_range, 0.0, 1.0);
    let sp2 = (-2.0 * sp1 + 3.0) * sp1 * sp1;
    final_off = max(final_off, sp2 * sp2 * 0.75);

    var final_uv = in.uv;
    if is_h {
        final_uv.y += final_off * step_len;
    } else {
        final_uv.x += final_off * step_len;
    }
    let aa = textureSampleLevel(post_tex_a, post_samp, clamp_tile(final_uv, bounds), 0.0).rgb;
    return vec4<f32>(aa, 1.0);
}

#endif
