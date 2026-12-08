#import bevy_pbr::{
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}

struct ParticleUniforms {
    // x: tex0_mode (0=RGBA, 1=RGB, 2=Alpha, 3=RedAsAlpha, 4=RgbAlpha)
    // y: tex1_mode (0=None, 1=RGBA, 2=AlphaMask, 3=RedAsAlphaMask, 4=RgbAlphaMask)
    // z: blend_mode (0=Alpha, 1=Add, 2=HalfBlendAdd)
    // w: add_self_amount
    params: vec4<f32>,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> uniforms: ParticleUniforms;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var tex0: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(2) var samp0: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(3) var tex1: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(4) var samp1: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv_0: vec2<f32>,
    @location(3) uv_1: vec2<f32>,
    @location(4) tangent: vec4<f32>,
    @location(5) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv_0: vec2<f32>,
    @location(1) uv_1: vec2<f32>,
    @location(2) color: vec4<f32>,
}

@vertex
fn vertex(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let mode = in.tangent.x;
    let half_w = in.tangent.y;
    let half_h = in.tangent.z;
    let extra = in.tangent.w;

    var world_pos = in.position;

    if mode < 0.5 {
        // Mode 0: Camera-facing billboard
        // in.normal = (corner_x, corner_y, roll_rad)
        let cx = in.normal.x * half_w;
        let cy = in.normal.y * half_h;
        let roll = in.normal.z;
        let c = cos(roll);
        let s = sin(roll);
        let rx = cx * c - cy * s;
        let ry = cx * s + cy * c;
        let right = view.world_from_view[0].xyz;
        let up = view.world_from_view[1].xyz;
        world_pos = in.position + right * rx + up * ry;
    } else if mode < 1.5 {
        // Mode 1: World Z-aligned (horizontal in Bevy XZ plane)
        let cx = in.normal.x * half_w;
        let cy = in.normal.y * half_h;
        let roll = in.normal.z;
        let c = cos(roll);
        let s = sin(roll);
        let rx = cx * c - cy * s;
        let ry = cx * s + cy * c;
        world_pos = in.position + vec3<f32>(rx, 0.0, -ry);
    } else if mode < 2.5 {
        // Mode 2: Camera-facing ribbon (rope / trail)
        // in.normal = tangent axis along ribbon, extra = side sign (-1 or +1)
        let axis_len = length(in.normal);
        let axis = select(vec3<f32>(0.0, 1.0, 0.0), in.normal / axis_len, axis_len > 0.0001);
        let to_cam = view.world_position - in.position;
        var side = cross(axis, to_cam);
        let side_len = dot(side, side);
        if side_len < 0.00001 {
            side = cross(axis, view.world_from_view[1].xyz);
        }
        if dot(side, side) < 0.00001 {
            side = cross(axis, view.world_from_view[0].xyz);
        }
        side = normalize(side);
        world_pos = in.position + side * (extra * half_w);
    } else {
        // Mode 3: Screen Z-aligned (vertical upright billboard)
        let cx = in.normal.x * half_w;
        let cy = in.normal.y * half_h;
        let up = vec3<f32>(0.0, 1.0, 0.0);
        var right = cross(up, view.world_from_view[2].xyz);
        if dot(right, right) < 0.00001 {
            right = vec3<f32>(1.0, 0.0, 0.0);
        } else {
            right = normalize(right);
        }
        world_pos = in.position + right * cx + up * cy;
    }

    out.clip_position = position_world_to_clip(world_pos);
    out.uv_0 = in.uv_0;
    out.uv_1 = in.uv_1;
    out.color = in.color;
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let t0 = textureSample(tex0, samp0, in.uv_0);
    let m0 = uniforms.params.x;
    var rgb = t0.rgb;
    var a = t0.a;

    if m0 > 5.5 {
        // GreenAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.g;
    } else if m0 > 4.5 {
        // BlueAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.b;
    } else if m0 > 3.5 {
        // RgbAlpha (luminance-keyed glow / smoke)
        a = max(t0.r, max(t0.g, t0.b));
    } else if m0 > 2.5 {
        // RedAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.r;
    } else if m0 > 1.5 {
        // Alpha only
        rgb = vec3<f32>(1.0);
        a = t0.a;
    } else if m0 > 0.5 {
        // RGB only
        a = 1.0;
    }

    let m1 = uniforms.params.y;
    if m1 > 0.5 {
        let t1 = textureSample(tex1, samp1, in.uv_1);
        if m1 > 5.5 {
            // GreenAsAlpha mask
            a = a * t1.g;
        } else if m1 > 4.5 {
            // BlueAsAlpha mask
            a = a * t1.b;
        } else if m1 > 3.5 {
            // RgbAlpha mask
            let lum = max(t1.r, max(t1.g, t1.b));
            rgb = rgb * t1.rgb;
            a = a * lum;
        } else if m1 > 2.5 {
            // RedAsAlpha mask
            a = a * t1.r;
        } else if m1 > 1.5 {
            // Alpha mask
            a = a * t1.a;
        } else {
            // RGBA multiply
            rgb = rgb * t1.rgb;
            a = a * t1.a;
        }
    }

    let final_rgb = rgb * in.color.rgb;
    let final_a = clamp(a * in.color.a, 0.0, 1.0);

    let blend = uniforms.params.z;
    if blend > 1.5 {
        // HalfBlendAdd (Premultiplied alpha with add-self)
        if final_a < 0.003 {
            discard;
        }
        let add_self = clamp(uniforms.params.w, 0.0, 1.0);
        return vec4<f32>(final_rgb * final_a, final_a * (1.0 - add_self));
    } else if blend > 0.5 {
        // Additive (AlphaMode::Add: src_factor=One, dst_factor=One)
        let premul = final_rgb * final_a;
        if max(premul.r, max(premul.g, premul.b)) < 0.002 {
            discard;
        }
        return vec4<f32>(premul, 0.0);
    } else {
        // Standard AlphaBlend
        if final_a < 0.004 {
            discard;
        }
        return vec4<f32>(final_rgb, final_a);
    }
}
