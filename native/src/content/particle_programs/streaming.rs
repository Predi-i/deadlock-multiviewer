use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

use super::{ControlWrite, TICKS_PER_SECOND, enabled_ops, path_points};

pub(crate) type StreamPlans = BTreeMap<u64, Arc<[StreamLayer]>>;

#[derive(Clone)]
pub(crate) struct StreamLayer {
    pub(crate) layer: usize,
    pub(crate) shape: StreamShape,
    pub(crate) emission: Emission,
    pub(crate) delay: f32,
    pub(crate) lifetime: f32,
    pub(crate) max_live: u32,
    pub(crate) attached_only: bool,
    pub(crate) writes: Arc<[ControlWrite]>,
}

#[derive(Clone, Copy)]
pub(crate) enum StreamShape {
    Sprite {
        point: u8,
        offset: [f32; 3],
        locked: bool,
    },
    Rope([u8; 2]),
}

#[derive(Clone, Copy)]
pub(crate) enum Emission {
    Burst(u32),
    Continuous {
        per_tick: f32,
        duration: Option<f32>,
    },
}

impl Emission {
    pub(crate) fn duration(self) -> Option<f32> {
        match self {
            Self::Burst(_) => Some(0.),
            Self::Continuous { duration, .. } => duration,
        }
    }
}

pub(super) fn layer(data: &Value, renderer: &str) -> Option<(StreamShape, Emission, f32)> {
    let mut emitters = enabled_ops(data, "m_Emitters");
    let emitter = emitters.next()?;
    if emitters.next().is_some()
        || emitter["m_bInitFromKilledParentParticles"] == true
        || emitter["m_nSnapshotControlPoint"]
            .as_i64()
            .is_some_and(|point| point >= 0)
        || literal(&emitter["m_flScalePerParentParticle"], 0.)? != 0.
    {
        return None;
    }
    let begin = literal(&emitter["m_flStartTime"], 0.)?;
    if begin < 0. {
        return None;
    }
    let emission = match emitter["_class"].as_str()? {
        "C_OP_InstantaneousEmitter" => {
            if literal(&emitter["m_flParentParticleScale"], -1.)? >= 0.
                || literal(&emitter["m_flInitFromKilledParentParticles"], 0.)? > 0.
                || emitter["m_nMaxEmittedPerFrame"]
                    .as_i64()
                    .is_some_and(|count| count > 0)
            {
                return None;
            }
            let count = literal(&emitter["m_nParticlesToEmit"], 100.)?;
            if count < 1. {
                return None;
            }
            Emission::Burst(count as u32)
        }
        "C_OP_ContinuousEmitter" => {
            if emitter["m_bForceEmitOnFirstUpdate"] == true
                || emitter["m_bForceEmitOnLastUpdate"] == true
                || emitter["m_nLimitPerUpdate"]
                    .as_i64()
                    .is_some_and(|count| count > 0)
            {
                return None;
            }
            let rate = literal(&emitter["m_flEmitRate"], 100.)?;
            let seconds = literal(&emitter["m_flEmissionDuration"], 0.)?;
            if rate <= 0. || seconds < 0. {
                return None;
            }
            Emission::Continuous {
                per_tick: rate / TICKS_PER_SECOND as f32,
                duration: (seconds > 0.).then_some(seconds * TICKS_PER_SECOND as f32),
            }
        }
        _ => return None,
    };
    let shape = match renderer {
        "C_OP_RenderSprites" => sprite(data)?,
        "C_OP_RenderRopes" => {
            // Only admit authored sequential paths with linear endpoints.
            let path = enabled_ops(data, "m_Operators")
                .chain(enabled_ops(data, "m_Initializers"))
                .find(|func| {
                    matches!(
                        func["_class"].as_str(),
                        Some(
                            "C_OP_MaintainSequentialPath"
                                | "C_INIT_CreateSequentialPathV2"
                                | "C_OP_LockToSavedSequentialPathV2"
                        )
                    )
                })?;
            let params = &path["m_PathParams"];
            if literal(&params["m_flBulge"], 0.)? != 0.
                || params["m_nMidControlPointNumber"]
                    .as_i64()
                    .is_some_and(|point| point >= 0)
                || ["m_vStartPointOffset", "m_vMidPointOffset", "m_vEndOffset"]
                    .iter()
                    .any(|key| vector(&params[key]) != Some([0.; 3]))
            {
                return None;
            }
            let [from, to] = path_points(data)?;
            StreamShape::Rope([point(from.into())?, point(to.into())?])
        }
        _ => return None,
    };
    Some((shape, emission, begin))
}

fn sprite(data: &Value) -> Option<StreamShape> {
    let mut origin = None;
    let mut offset = [0.; 3];
    for init in enabled_ops(data, "m_Initializers") {
        match init["_class"].as_str()? {
            "C_INIT_CreateWithinSphereTransform" => {
                if origin.is_some()
                    || init["m_nFieldOutput"].as_i64().unwrap_or(0) != 0
                    || ["m_fRadiusMax", "m_fRadiusMin", "m_fSpeedMin", "m_fSpeedMax"]
                        .iter()
                        .any(|key| literal(&init[key], 0.).is_none())
                    || [
                        "m_LocalCoordinateSystemSpeedMin",
                        "m_LocalCoordinateSystemSpeedMax",
                        "m_vecDistanceBias",
                        "m_vecDistanceBiasAbs",
                    ]
                    .iter()
                    .any(|key| !init[key].is_null())
                {
                    return None;
                }
                origin = Some(transform(&init["m_TransformInput"])?);
            }
            "C_INIT_PositionOffset"
                if init["m_bLocalCoords"] != true && init["m_bProportional"] != true =>
            {
                let min = vector(&init["m_OffsetMin"])?;
                let max = vector(&init["m_OffsetMax"])?;
                for axis in 0..3 {
                    offset[axis] += (min[axis] + max[axis]) * 0.5;
                }
            }
            "C_INIT_InitFloat"
            | "C_INIT_RandomColor"
            | "C_INIT_RandomSequence"
            | "C_INIT_RandomSecondSequence"
            | "C_INIT_RandomYawFlip"
            | "C_INIT_RandomRotation" => {}
            _ => return None,
        }
    }
    let point = origin?;
    let mut locked = false;
    for op in enabled_ops(data, "m_Operators").filter(|op| op["_class"] == "C_OP_PositionLock") {
        if transform(&op["m_TransformInput"])? != point
            || op["m_bLockRot"] == true
            || literal(&op["m_flStartTime_min"], 1.)? < 1.
            || literal(&op["m_flRange"], 0.)? != 0.
            || (!op["m_vecScale"].is_null() && vector(&op["m_vecScale"]) != Some([1.; 3]))
        {
            return None;
        }
        locked = true;
    }
    offset
        .iter()
        .all(|coordinate| coordinate.is_finite())
        .then_some(StreamShape::Sprite {
            point,
            offset,
            locked,
        })
}

fn transform(value: &Value) -> Option<u8> {
    if value.is_null() {
        return Some(0);
    }
    if let Some(number) = value.as_i64() {
        return point(number);
    }
    if value.is_object()
        && matches!(
            value["m_nType"].as_str(),
            None | Some("PT_TYPE_CONTROL_POINT")
        )
    {
        return point(value["m_nControlPoint"].as_i64().unwrap_or(0));
    }
    None
}

pub(super) fn point(value: i64) -> Option<u8> {
    (0..64).contains(&value).then_some(value as u8)
}

pub(super) fn literal(value: &Value, default: f32) -> Option<f32> {
    if value.is_null() {
        return Some(default);
    }
    value
        .as_f64()
        .or_else(|| {
            matches!(value["m_nType"].as_str(), None | Some("PF_TYPE_LITERAL"))
                .then(|| value["m_flLiteralValue"].as_f64())
                .flatten()
        })
        .map(|number| number as f32)
        .filter(|number| number.is_finite())
}

pub(super) fn vector(value: &Value) -> Option<[f32; 3]> {
    if value.is_null() {
        return Some([0.; 3]);
    }
    let value = if value.is_array() {
        value
    } else if value["m_nType"] == "PVEC_TYPE_LITERAL" {
        &value["m_vLiteralValue"]
    } else {
        return None;
    };
    Some([
        literal(&value[0], 0.)?,
        literal(&value[1], 0.)?,
        literal(&value[2], 0.)?,
    ])
}
