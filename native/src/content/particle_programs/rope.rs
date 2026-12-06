use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{Knot, enabled_ops, knots, number, rgb};

#[derive(Clone)]
pub(crate) struct RopeProfile {
    pub(crate) segments: u32,
    pub(crate) width: Vec<Knot>,
    pub(crate) opacity: Vec<Knot>,
    pub(crate) tint: Vec<(f32, [u8; 3])>,
    pub(crate) texture_world_size: f32,
}

pub(super) fn compile(data: &Value, renderer: &Value) -> Result<RopeProfile> {
    let emitter = enabled_ops(data, "m_Emitters")
        .next()
        .context("missing rope emitter")?;
    let path_count = enabled_ops(data, "m_Initializers")
        .chain(enabled_ops(data, "m_Operators"))
        .find_map(|op| op["m_flNumToAssign"].as_f64());
    let emitter_count = number(&emitter["m_nParticlesToEmit"], 100.);
    let count = path_count
        .map_or(emitter_count, |count| count as f32)
        .min(number(&data["m_nMaxParticles"], 1000.))
        .max(2.);
    let last_index = count - 1.;
    let mut profile = RopeProfile {
        segments: last_index.clamp(5., 32.) as u32,
        width: Vec::new(),
        opacity: Vec::new(),
        tint: Vec::new(),
        texture_world_size: number(&renderer["m_flTextureVWorldSize"], 0.).max(0.),
    };
    for init in enabled_ops(data, "m_Initializers") {
        let input = &init["m_InputValue"];
        let field = init["m_nOutputField"].as_i64().unwrap_or_default();
        match init["_class"].as_str() {
            Some("C_INIT_InitFloat")
                if matches!(field, 0 | 7) && particle_number(input, last_index).is_some() =>
            {
                let extent = particle_number(input, last_index).unwrap();
                ensure!(
                    input["m_nMapType"] == "PF_MAP_TYPE_CURVE"
                        && init["m_nSetMethod"] == "PARTICLE_SET_SCALE_INITIAL_VALUE",
                    "unsupported rope width or opacity provider"
                );
                let curve = if field == 0 {
                    &mut profile.width
                } else {
                    &mut profile.opacity
                };
                ensure!(
                    curve.is_empty(),
                    "multiple rope path curves for field {field}"
                );
                *curve = knots(input);
                ensure!(!curve.is_empty(), "empty rope path curve");
                for knot in curve {
                    knot.at /= extent;
                    if let Some(tangents) = &mut knot.tangents {
                        for tangent in tangents {
                            *tangent *= extent;
                        }
                    }
                }
            }
            Some("C_INIT_InitVec")
                if input["m_nType"] == "PVEC_TYPE_FLOAT_INTERP_GRADIENT"
                    && init["m_nOutputField"].as_i64().unwrap_or(6) == 6 =>
            {
                let provider = &input["m_FloatInterp"];
                let extent = particle_number(provider, last_index)
                    .context("unsupported rope gradient input")?;
                ensure!(
                    provider["m_nMapType"].is_null()
                        || provider["m_nMapType"] == "PF_MAP_TYPE_DIRECT",
                    "unsupported rope gradient mapping"
                );
                let start = number(&input["m_flInterpInput0"], 0.);
                let end = number(&input["m_flInterpInput1"], 1.);
                ensure!(
                    profile.tint.is_empty() && start != end,
                    "ambiguous rope gradient"
                );
                let stops = input["m_Gradient"]["m_Stops"]
                    .as_array()
                    .context("missing rope gradient stops")?;
                profile.tint.extend(stops.iter().filter_map(|stop| {
                    let at = (start + (end - start) * number(&stop["m_flPosition"], 0.)) / extent;
                    Some((at, rgb(&stop["m_Color"])?))
                }));
                profile.tint.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            _ => {}
        }
    }
    Ok(profile)
}

fn particle_number(value: &Value, last_index: f32) -> Option<f32> {
    match value["m_nType"].as_str()? {
        "PF_TYPE_PARTICLE_NUMBER" => Some(last_index),
        "PF_TYPE_PARTICLE_NUMBER_NORMALIZED" => Some(1.),
        _ => None,
    }
}

pub(super) fn temporal_alpha(operators: &[Value], opacity: f32) -> Vec<Knot> {
    let mut curve = super::world::alpha_curve(operators, opacity);
    if let Some(fade) = operators.iter().find(|op| {
        op["_class"] == "C_OP_FadeInSimple"
            && op["m_bDisableOperator"] != true
            && op["m_nFieldOutput"].as_i64().unwrap_or(7) == 7
    }) {
        let duration = number(&fade["m_flFadeInTime"], 0.25).clamp(0., 1.);
        if duration > 0. {
            curve[0] = Knot {
                at: 0.,
                value: 0.,
                tangents: Some([0.; 2]),
            };
            let end = curve.get(1).map_or(duration, |knot| duration.min(knot.at));
            if end > 0. && curve.get(1).is_none_or(|knot| end < knot.at) {
                curve.insert(
                    1,
                    Knot {
                        at: end,
                        value: opacity,
                        tangents: Some([0.; 2]),
                    },
                );
            }
        }
    }
    curve
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn path_attributes_keep_particle_order_and_curve_slopes() {
        let data = json!({"m_nMaxParticles": 5,
        "m_Emitters": [{"_class":"C_OP_InstantaneousEmitter"}],
        "m_Initializers": [
            {"_class":"C_INIT_InitFloat", "m_nOutputField":7, "m_nSetMethod":"PARTICLE_SET_SCALE_INITIAL_VALUE",
                "m_InputValue":{"m_nType":"PF_TYPE_PARTICLE_NUMBER","m_nMapType":"PF_MAP_TYPE_CURVE",
                    "m_Curve":{"m_spline":[{"x":0,"y":0,"m_flSlopeOutgoing":0.25},{"x":4,"y":1}]}}},
            {"_class":"C_INIT_InitVec", "m_InputValue":{"m_nType":"PVEC_TYPE_FLOAT_INTERP_GRADIENT",
                "m_flInterpInput0":4,"m_flInterpInput1":0,"m_FloatInterp":{"m_nType":"PF_TYPE_PARTICLE_NUMBER"},
                "m_Gradient":{"m_Stops":[{"m_flPosition":0,"m_Color":[1,2,3]},{"m_flPosition":1,"m_Color":[4,5,6]}]}}}
        ]});
        let profile = compile(&data, &Value::Null).unwrap();
        assert_eq!(profile.opacity[1].at, 1.);
        assert_eq!(profile.opacity[0].tangents.unwrap()[1], 1.);
        assert_eq!(profile.tint, [(0., [4, 5, 6]), (1., [1, 2, 3])]);
    }
}
