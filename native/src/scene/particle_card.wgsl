#import multiviewer::objective_card_basis::upright_right
#import bevy_pbr::{
    forward_io::{Vertex, VertexOutput},
    mesh_functions,
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> card: vec4<f32>;

@vertex
fn vertex(input: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let transform = mesh_functions::get_world_from_local(input.instance_index);
    var fade = 1.0;
    var uv = input.uv;
    if card.x == 4.0 {
        let axis = transform[2].xyz;
        let tangent = normalize(axis);
        let center = transform[3].xyz;
        let spine = center + input.position.z * axis;
        var right = cross(tangent, view.world_position - center);
        if dot(right, right) < 0.00001 {
            right = cross(tangent, view.world_from_view[1].xyz);
        }
        if dot(right, right) < 0.00001 {
            right = cross(tangent, view.world_from_view[0].xyz);
        }
        right = normalize(right);
        out.world_position = vec4<f32>(spine + right * input.position.x * length(transform[0].xyz), 1.0);
        out.world_normal = cross(right, tangent);
        if card.y > 0.0 {
            uv.y = (uv.y - card.z) * length(axis) / card.y + card.z;
        }
    } else if card.x != 0.0 {
        let center = transform[3].xyz;
        let edge = transform[0].xyz;
        let width = length(edge);
        let height = length(transform[1].xyz);
        let roll = atan2(-edge.z, edge.x);
        let raw = input.position.xy * vec2<f32>(width, height);
        let offset = vec2<f32>(raw.x * cos(roll) - raw.y * sin(roll), raw.x * sin(roll) + raw.y * cos(roll));
        var scale = 1.0;
        let distance = length(center - view.world_position);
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
        out.world_position = vec4<f32>(center + scale * (right * offset.x + up * offset.y), 1.0);
        out.world_normal = cross(right, up);
    } else {
        out.world_position = transform * vec4<f32>(input.position, 1.0);
        out.world_normal = mesh_functions::mesh_normal_local_to_world(input.normal, input.instance_index);
    }
    out.position = position_world_to_clip(out.world_position.xyz);
    out.uv = uv;
#ifdef VERTEX_COLORS
    out.color = vec4<f32>(input.color.rgb, input.color.a * fade);
#endif
#ifdef VERTEX_OUTPUT_INSTANCE_INDEX
    out.instance_index = input.instance_index;
#endif
    return out;
}
