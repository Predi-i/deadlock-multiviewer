use serde_json::Value;

use super::{Trigger, ops};

pub(super) fn select(
    renderer: &Value,
    trigger: Trigger,
) -> Result<(&str, Option<&'static str>), &'static str> {
    let mut active = ops(renderer, "m_vecTexturesInput")
        .iter()
        .filter(|input| input["m_bEnabled"] != false)
        .filter_map(|input| input["m_hTexture"].as_str());
    let first = active.next().ok_or("untextured renderer")?;
    if active.next().is_none() {
        return Ok((first, None));
    }
    // The alpha-reference pass shapes the card. Sampling only the first input
    // without that pass can draw an opaque rectangle around the effect.
    if !renderer["m_nPerParticleAlphaReference"].is_null()
        || !renderer["m_flAlphaReferenceSoftness"].is_null()
    {
        return Err("secondary texture inputs with authored alpha reference");
    }
    if trigger == Trigger::World {
        return Err("secondary texture inputs");
    }
    Ok((first, Some("secondary texture inputs")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn alpha_reference_never_submits_a_single_texture_for_a_multi_input_card() {
        let mut renderer = json!({
            "m_nPerParticleAlphaReference": "SPRITECARD_TEXTURE_PP_SCALE_SHADER_EXTRA_DATA1",
            "m_vecTexturesInput": [
                {"m_hTexture": "materials/example/noise.vtex"},
                {"m_hTexture": "materials/example/shape.vtex"}
            ]
        });
        for trigger in [Trigger::GunShot, Trigger::WorldBurst, Trigger::World] {
            assert_eq!(
                select(&renderer, trigger),
                Err("secondary texture inputs with authored alpha reference")
            );
        }
        renderer["m_vecTexturesInput"][0]["m_bEnabled"] = json!(false);
        assert_eq!(
            select(&renderer, Trigger::GunShot),
            Ok(("materials/example/shape.vtex", None))
        );
    }
}
