#import bevy_pbr::{
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}

struct ParticleUniforms {
    // x: tex0_mode (0=RGBA, 1=RGB, 2=Alpha, 3=RedAsAlpha, 4=RgbAlpha(lum), 5=BlueAsAlpha,
    //               6=GreenAsAlpha, 7=RgbAlpha(a*lum), 8=AlphaLum(rgb=1,a=lum))
    // y: tex1_mode = base_mode + blend_op * 16
    //    base_mode: 0=None, 1=RGBA, 2=Alpha, 3=RedAsAlpha, 4=RgbAlpha(lum), 5=BlueAsAlpha,
    //               6=GreenAsAlpha, 7=RgbAlpha(a*lum), 8=AlphaLum(rgb=1,a=lum)
    //    blend_op:  0=Multiply, 1=Subtract, 2=Add, 3=Mod2x, 4=Replace
    // z: blend_mode (0=Alpha, 1=Add, 2=HalfBlendAdd)
    // w: add_self_amount
    params: vec4<f32>,
    // xyz: max_size, start_fade_size, end_fade_size. Zero cap or empty fade range disables it.
    // SpriteCard thresholds are radius per unit of camera distance.
    // w: weight of the decoded secondary texture layer, 0 = base, 1 = full.
    size_params: vec4<f32>,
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
    var half_w = in.tangent.y;
    var half_h = in.tangent.z;
    let extra = in.tangent.w;

    var size_fade = 1.0;
    let max_sz = uniforms.size_params.x;
    let fade_start = uniforms.size_params.y;
    let fade_end = uniforms.size_params.z;
    if max_sz > 0.0001 || (fade_end > fade_start && fade_end > 0.0001) {
        let radius = max(half_w, half_h);
        var size_ratio = 0.0;
        if mode >= 1.5 && mode < 2.5 {
            // Trail ribbons retain projected sizing.
            let clip_center = position_world_to_clip(in.position);
            let clip_w = max(clip_center.w, 0.05);
            let proj_y = max(abs(view.clip_from_view[1][1]), 0.1);
            size_ratio = radius * proj_y / clip_w;
        } else {
            size_ratio = radius / max(distance(in.position, view.world_position), 0.00001);
        }
        if fade_end > fade_start && fade_end > 0.0001 {
            size_fade = 1.0 - clamp((size_ratio - fade_start) / (fade_end - fade_start), 0.0, 1.0);
        }
        if max_sz > 0.0001 && size_ratio > max_sz {
            let s = max_sz / size_ratio;
            half_w = half_w * s;
            half_h = half_h * s;
        }
    }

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
    } else if mode < 3.5 {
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
    } else {
        // Mode 4: ParticleNormal (world-oriented quad; in.normal stores pre-rotated unit offset)
        world_pos = in.position + in.normal * half_w;
    }

    out.clip_position = position_world_to_clip(world_pos);
    out.uv_0 = in.uv_0;
    out.uv_1 = in.uv_1;
    out.color = vec4<f32>(in.color.rgb, in.color.a * size_fade);
    return out;
}

@fragment
fn fragment(in: VertexOut) -> @location(0) vec4<f32> {
    let t0 = textureSample(tex0, samp0, in.uv_0);
    let m0 = uniforms.params.x;
    var rgb = t0.rgb;
    var a = t0.a;

    if m0 > 7.5 {
        // 8: AlphaLum (opaque texture using luminance as alpha mask, white RGB)
        rgb = vec3<f32>(1.0);
        a = max(t0.r, max(t0.g, t0.b));
    } else if m0 > 6.5 {
        // 7: RgbAlpha on texture with real alpha channel
        a = t0.a * max(t0.r, max(t0.g, t0.b));
    } else if m0 > 5.5 {
        // 6: GreenAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.g;
    } else if m0 > 4.5 {
        // 5: BlueAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.b;
    } else if m0 > 3.5 {
        // 4: RgbAlpha (luminance-keyed glow / smoke with opaque alpha)
        a = max(t0.r, max(t0.g, t0.b));
    } else if m0 > 2.5 {
        // 3: RedAsAlpha
        rgb = vec3<f32>(1.0);
        a = t0.r;
    } else if m0 > 1.5 {
        // 2: Alpha only
        rgb = vec3<f32>(1.0);
        a = t0.a;
    } else if m0 > 0.5 {
        // 1: RGB only (paired with tex1 alpha mask)
        a = 1.0;
    }

    let m1_raw = uniforms.params.y;
    let blend_op = floor((m1_raw + 0.5) / 16.0);
    let m1 = m1_raw - blend_op * 16.0;
    if m1 > 0.5 {
        let t1 = textureSample(tex1, samp1, in.uv_1);
        let lower_rgb = rgb;
        let lower_alpha = a;
        var m_rgb = vec3<f32>(1.0);
        var m_a = t1.a;
        var has_rgb = false;
        if m1 > 7.5 {
            // 8: AlphaLum mask
            m_a = max(t1.r, max(t1.g, t1.b));
        } else if m1 > 6.5 {
            // 7: RgbAlpha mask with real alpha
            m_rgb = t1.rgb;
            m_a = t1.a * max(t1.r, max(t1.g, t1.b));
            has_rgb = true;
        } else if m1 > 5.5 {
            // 6: GreenAsAlpha mask
            m_a = t1.g;
        } else if m1 > 4.5 {
            // 5: BlueAsAlpha mask
            m_a = t1.b;
        } else if m1 > 3.5 {
            // 4: RgbAlpha mask (luminance-keyed)
            m_rgb = t1.rgb;
            m_a = max(t1.r, max(t1.g, t1.b));
            has_rgb = true;
        } else if m1 > 2.5 {
            // 3: RedAsAlpha mask
            m_a = t1.r;
        } else if m1 > 1.5 {
            // 2: Alpha mask
            m_a = t1.a;
        } else {
            // 1: RGBA
            m_rgb = t1.rgb;
            m_a = t1.a;
            has_rgb = true;
        }

        if blend_op > 3.5 {
            // 4: Replace
            if has_rgb {
                rgb = m_rgb;
            }
            a = m_a;
        } else if blend_op > 2.5 {
            // 3: Mod2x
            if has_rgb {
                rgb = rgb * m_rgb * 2.0;
            }
            a = clamp(a * m_a * 2.0, 0.0, 1.0);
        } else if blend_op > 1.5 {
            // 2: Add
            if has_rgb {
                rgb = rgb + m_rgb;
            }
            a = clamp(a + m_a, 0.0, 1.0);
        } else if blend_op > 0.5 {
            // 1: Subtract (dissolve alpha by mask)
            a = clamp(a - m_a, 0.0, 1.0);
        } else {
            // 0: Multiply
            if has_rgb {
                rgb = rgb * m_rgb;
            }
            a = a * m_a;
        }
        let layer_weight = clamp(uniforms.size_params.w, 0.0, 1.0);
        rgb = mix(lower_rgb, rgb, layer_weight);
        a = mix(lower_alpha, a, layer_weight);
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
