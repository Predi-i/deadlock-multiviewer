use serde_json::Value;

use super::{Knot, enabled_ops, number};

pub(super) fn supports_world_sprite(data: &Value) -> bool {
    let mut emitters = enabled_ops(data, "m_Emitters");
    let Some(emitter) = emitters.next() else {
        return false;
    };
    if emitter["_class"] != "C_OP_InstantaneousEmitter"
        || number(&emitter["m_flStartTime"], 0.) != 0.
        || emitters.next().is_some()
    {
        return false;
    }
    let mut position = enabled_ops(data, "m_Initializers")
        .filter(|op| op["_class"] == "C_INIT_CreateWithinSphereTransform");
    let Some(sphere) = position.next() else {
        return false;
    };
    let input = &sphere["m_TransformInput"];
    let cp_zero = input.is_null()
        || input.as_i64() == Some(0)
        || (input.is_object()
            && matches!(
                input["m_nType"].as_str(),
                None | Some("PT_TYPE_CONTROL_POINT")
            )
            && input["m_nControlPoint"].as_i64().unwrap_or(0) == 0);
    cp_zero
        && position.next().is_none()
        && sphere["m_nFieldOutput"].as_i64().unwrap_or(0) == 0
        && ["m_fRadiusMax", "m_fRadiusMin", "m_fSpeedMin", "m_fSpeedMax"]
            .iter()
            .all(|field| {
                matches!(
                    sphere[field]["m_nType"].as_str(),
                    None | Some(
                        "PF_TYPE_LITERAL" | "PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED"
                    )
                )
            })
        && [
            "m_LocalCoordinateSystemSpeedMin",
            "m_LocalCoordinateSystemSpeedMax",
            "m_vecDistanceBias",
            "m_vecDistanceBiasAbs",
        ]
        .iter()
        .all(|field| sphere[field].is_null())
        && !enabled_ops(data, "m_Initializers").any(|op| {
            matches!(
                op["_class"].as_str(),
                Some(
                    "C_INIT_CreateOnModel"
                        | "C_INIT_CreateSequentialPathV2"
                        | "C_INIT_PositionOffset"
                )
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn world_sprites_require_an_instantaneous_cp_zero_initializer() {
        let mut graph = json!({
            "m_Emitters": [{"_class": "C_OP_InstantaneousEmitter"}],
            "m_Initializers": [{"_class": "C_INIT_CreateWithinSphereTransform"}]
        });
        assert!(supports_world_sprite(&graph));
        let sphere = &mut graph["m_Initializers"][0];
        sphere["m_TransformInput"] =
            json!({"m_nType": "PT_TYPE_CONTROL_POINT", "m_nControlPoint": 2});
        assert!(!supports_world_sprite(&graph));
        graph["m_Initializers"][0]["m_TransformInput"]["m_nControlPoint"] = json!(0);
        assert!(supports_world_sprite(&graph));
        graph["m_Emitters"][0]["_class"] = json!("C_OP_ContinuousEmitter");
        assert!(!supports_world_sprite(&graph));
    }
}

pub(super) fn alpha_curve(operators: &[Value], alpha: f32) -> Vec<Knot> {
    let Some(fade) = operators.iter().find(|op| {
        op["_class"] == "C_OP_FadeOutSimple"
            && op["m_nFieldOutput"].as_i64().unwrap_or(7) == 7
            && op["m_bDisableOperator"] != true
    }) else {
        return vec![Knot::linear(0., alpha)];
    };
    let start = 1. - number(&fade["m_flFadeOutTime"], 0.25).clamp(f32::EPSILON, 1.);
    vec![
        Knot::linear(0., alpha),
        Knot {
            at: start,
            value: alpha,
            tangents: Some([0.; 2]),
        },
        Knot {
            at: 1.,
            value: 0.,
            tangents: Some([0.; 2]),
        },
    ]
}
