mod expressions;
mod scalar_expression;

use bevy::math::{Quat, Vec3};
use serde_json::Value;
use std::sync::Arc;

use super::{
    TICKS_PER_SECOND, enabled_ops,
    streaming::{literal, point, vector},
};
use expressions::VectorExpression;
use scalar_expression::ScalarExpression;

#[derive(Clone, Copy, Default)]
pub(crate) struct PointTransform {
    pub(crate) position: Option<Vec3>,
    pub(crate) rotation: Quat,
}

#[derive(Clone, Copy)]
enum Scalar {
    Literal(f32),
    Component(u8, usize),
    CollectionAge,
    Uniform { min: f32, max: f32, varying: bool },
}

impl Scalar {
    fn read(value: &Value) -> Option<Self> {
        let direct = value["m_nMapType"]
            .as_str()
            .is_none_or(|mode| mode == "PF_MAP_TYPE_DIRECT");
        match value["m_nType"].as_str() {
            Some("PF_TYPE_CONTROL_POINT_COMPONENT") => {
                let cp = point(value["m_nControlPoint"].as_i64().unwrap_or(0))?;
                let axis = value["m_nVectorComponent"].as_u64().unwrap_or(0) as usize;
                (direct && axis < 3).then_some(Self::Component(cp, axis))
            }
            Some("PF_TYPE_COLLECTION_AGE") => direct.then_some(Self::CollectionAge),
            Some("PF_TYPE_RANDOM_UNIFORM") if value["m_bHasRandomSignFlip"] != true => {
                let varying = match value["m_nRandomMode"].as_str() {
                    None | Some("PF_RANDOM_MODE_CONSTANT") => false,
                    Some("PF_RANDOM_MODE_VARYING") => true,
                    _ => return None,
                };
                Some(Self::Uniform {
                    min: literal(&value["m_flRandomMin"], 0.)?,
                    max: literal(&value["m_flRandomMax"], 1.)?,
                    varying,
                })
            }
            _ => literal(value, 0.).map(Self::Literal),
        }
    }

    fn get(self, sample: &Sample<'_>, input: u32) -> Option<f32> {
        match self {
            Self::Literal(value) => Some(value),
            Self::Component(cp, axis) => Some(sample.points[usize::from(cp)].position?[axis]),
            Self::CollectionAge => Some(sample.age),
            Self::Uniform { min, max, varying } => {
                let seed = sample.seed ^ input.wrapping_mul(0x9e37_79b9);
                let seed = if varying {
                    seed ^ sample.age.to_bits()
                } else {
                    seed
                };
                let mixed = seed.wrapping_mul(0x21f0_aaad);
                let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x735a_2d97);
                let unit = ((mixed ^ (mixed >> 15)) >> 8) as f32 * (1. / 16_777_216.);
                Some(min + (max - min) * unit)
            }
        }
    }
}

struct Sample<'a> {
    points: &'a [PointTransform; 64],
    age: f32,
    seed: u32,
}

#[derive(Clone, Copy)]
enum Vector {
    Literal(Vec3),
    ScaledPoint(u8, Vec3),
    PointDelta(u8, u8),
    RelativePosition(u8, Vec3),
    Components([Scalar; 3]),
}

impl Vector {
    fn read(value: &Value) -> Option<Self> {
        if value.is_null() {
            return Some(Self::Literal(Vec3::new(128., 0., 0.)));
        }
        match value["m_nType"].as_str() {
            Some("PVEC_TYPE_FLOAT_COMPONENTS") => Some(Self::Components([
                Scalar::read(&value["m_FloatComponentX"])?,
                Scalar::read(&value["m_FloatComponentY"])?,
                Scalar::read(&value["m_FloatComponentZ"])?,
            ])),
            Some("PVEC_TYPE_CP_VALUE") => {
                let cp = point(value["m_nControlPoint"].as_i64().unwrap_or(0))?;
                let scale = if value["m_vCPValueScale"].is_null() {
                    Vec3::ONE
                } else {
                    Vec3::from_array(vector(&value["m_vCPValueScale"])?)
                };
                Some(Self::ScaledPoint(cp, scale))
            }
            Some("PVEC_TYPE_CP_DELTA") => Some(Self::PointDelta(
                point(value["m_nControlPoint"].as_i64().unwrap_or(0))?,
                point(value["m_nDeltaControlPoint"].as_i64().unwrap_or(0))?,
            )),
            Some("PVEC_TYPE_CP_RELATIVE_POSITION") => Some(Self::RelativePosition(
                point(value["m_nControlPoint"].as_i64().unwrap_or(0))?,
                Vec3::from_array(vector(&value["m_vCPRelativePosition"])?),
            )),
            _ => Some(Self::Literal(Vec3::from_array(vector(value)?))),
        }
    }

    fn get(self, sample: &Sample<'_>, input: u32) -> Option<Vec3> {
        let points = sample.points;
        match self {
            Self::Literal(value) => Some(value),
            Self::ScaledPoint(cp, scale) => Some(points[usize::from(cp)].position? * scale),
            Self::PointDelta(a, b) => {
                Some(points[usize::from(a)].position? - points[usize::from(b)].position?)
            }
            Self::RelativePosition(cp, offset) => {
                let source = points[usize::from(cp)];
                Some(source.position? + source.rotation * offset)
            }
            Self::Components([x, y, z]) => Some(Vec3::new(
                x.get(sample, input)?,
                y.get(sample, input + 1)?,
                z.get(sample, input + 2)?,
            )),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ControlWrite {
    output: u8,
    operation: Operation,
    starts_at: f32,
    once: bool,
}

#[derive(Clone, Copy)]
enum Operation {
    Position {
        input: Option<(u8, bool)>,
        value: Vector,
    },
    Expression(VectorExpression),
    ScalarComponent(ScalarExpression),
}

impl ControlWrite {
    pub(crate) fn apply(
        self,
        elapsed: f32,
        seed: u32,
        points: &mut [PointTransform; 64],
        once: &mut Option<Vec3>,
    ) {
        if elapsed < self.starts_at {
            return;
        }
        let position = if let Some(position) = *once {
            Some(position)
        } else {
            let sample = Sample {
                points,
                age: (elapsed - self.starts_at) / TICKS_PER_SECOND as f32,
                seed,
            };
            self.position(&sample)
                .filter(|position| position.is_finite())
        };
        if self.once {
            *once = position;
        }
        if position.is_some() || !matches!(self.operation, Operation::ScalarComponent(_)) {
            points[usize::from(self.output)].position = position;
        }
    }

    fn position(self, sample: &Sample<'_>) -> Option<Vec3> {
        let (input, value) = match self.operation {
            Operation::Position { input, value } => (input, value),
            Operation::Expression(expr) => return expr.evaluate(sample),
            Operation::ScalarComponent(expr) => {
                let mut position = sample.points[usize::from(self.output)]
                    .position
                    .unwrap_or_default();
                position[expr.axis] = expr.evaluate(sample)?;
                return Some(position);
            }
        };
        let value = value.get(sample, 0)?;
        let Some((cp, oriented)) = input else {
            return Some(value);
        };
        let input = sample.points[usize::from(cp)];
        Some(
            input.position?
                + if oriented {
                    input.rotation * value
                } else {
                    value
                },
        )
    }
}

pub(super) fn compile(
    graph: &Value,
    starts_at: f32,
    inherited: Arc<[ControlWrite]>,
) -> Result<Arc<[ControlWrite]>, String> {
    let mut operators = enabled_ops(graph, "m_PreEmissionOperators").peekable();
    if operators.peek().is_none() {
        return Ok(inherited);
    }
    let mut writes = inherited.to_vec();
    for op in operators {
        let class = op["_class"]
            .as_str()
            .unwrap_or("unknown pre-emission operator");
        let compile_op = match class {
            "C_OP_SetSingleControlPointPosition" => compile_single,
            "C_OP_SetControlPointToVectorExpression" => compile_expression,
            "C_OP_SetControlPointFieldToScalarExpression" => compile_scalar_expression,
            _ => return Err(format!("unsupported pre-emission operator {class}")),
        };
        if op
            .as_object()
            .is_some_and(|fields| fields.keys().any(|key| key.starts_with("m_flOp")))
        {
            return Err(format!("unsupported authored timing for {class}"));
        }
        let write = compile_op(op, starts_at)
            .ok_or_else(|| format!("unsupported control-point inputs for {class}"))?;
        writes.push(write);
    }
    Ok(writes.into())
}

fn compile_single(op: &Value, starts_at: f32) -> Option<ControlWrite> {
    let transform = &op["m_transformInput"];
    let input = match transform["m_nType"].as_str() {
        Some("PT_TYPE_INVALID") => None,
        None | Some("PT_TYPE_CONTROL_POINT") if transform.is_null() || transform.is_object() => {
            Some((
                point(transform["m_nControlPoint"].as_i64().unwrap_or(0))?,
                transform["m_bUseOrientation"] != false,
            ))
        }
        _ => return None,
    };
    Some(ControlWrite {
        output: point(op["m_nCP1"].as_i64().unwrap_or(1))?,
        operation: Operation::Position {
            input,
            value: Vector::read(&op["m_vecCP1Pos"])?,
        },
        starts_at,
        once: op["m_bSetOnce"] == true,
    })
}

fn compile_expression(op: &Value, starts_at: f32) -> Option<ControlWrite> {
    Some(ControlWrite {
        output: point(op["m_nOutputCP"].as_i64().unwrap_or(2))?,
        operation: Operation::Expression(VectorExpression::read(op)?),
        starts_at,
        once: op["m_bRunOnce"] == true,
    })
}

fn compile_scalar_expression(op: &Value, starts_at: f32) -> Option<ControlWrite> {
    Some(ControlWrite {
        output: point(op["m_nOutputCP"].as_i64().unwrap_or(2))?,
        operation: Operation::ScalarComponent(ScalarExpression::read(op)?),
        starts_at,
        once: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn authored_point_writes_follow_order_rotation_and_collection_start() {
        let parent = json!({"m_PreEmissionOperators": [{
            "_class": "C_OP_SetSingleControlPointPosition", "m_nCP1": 1,
            "m_vecCP1Pos": [3., 0., 0.], "m_bSetOnce": true
        }]});
        let child = json!({"m_PreEmissionOperators": [{
            "_class": "C_OP_SetSingleControlPointPosition", "m_nCP1": 2,
            "m_transformInput": {"m_nType": "PT_TYPE_INVALID"},
            "m_vecCP1Pos": {"m_nType": "PVEC_TYPE_CP_VALUE", "m_nControlPoint": 1,
                "m_vCPValueScale": [2., 2., 2.]}
        }]});
        let writes = compile(&child, 2., compile(&parent, 0., Arc::from([])).unwrap()).unwrap();
        let mut once = [None; 2];
        let mut points = [PointTransform::default(); 64];
        for (write, once) in writes.iter().zip(&mut once) {
            write.apply(0., 0, &mut points, once);
        }
        assert!(points[1].position.is_none());

        points[0].position = Some(Vec3::new(10., 20., 0.));
        points[0].rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        for (write, once) in writes.iter().zip(&mut once) {
            write.apply(1., 0, &mut points, once);
        }
        assert!(
            points[1]
                .position
                .unwrap()
                .abs_diff_eq(Vec3::new(10., 23., 0.), 1e-5)
        );
        assert!(points[2].position.is_none());

        points[0].position = Some(Vec3::ZERO);
        for (write, once) in writes.iter().zip(&mut once) {
            write.apply(2., 0, &mut points, once);
        }
        assert!(
            points[2]
                .position
                .unwrap()
                .abs_diff_eq(Vec3::new(20., 46., 0.), 1e-5)
        );
    }

    #[test]
    fn literal_components_read_the_authored_constant_among_provider_fields() {
        let authored = json!({
            "m_nType": "PF_TYPE_LITERAL", "m_nMapType": "PF_MAP_TYPE_MULT",
            "m_flLiteralValue": 500., "m_flMultFactor": -1.
        });
        let sample = Sample {
            points: &[PointTransform::default(); 64],
            age: 0.,
            seed: 0,
        };
        assert_eq!(Scalar::read(&authored).unwrap().get(&sample, 0), Some(500.));
    }

    #[test]
    fn scalar_expression_uses_system_age_and_recorded_component_without_overwriting_other_axes() {
        let graph = json!({"m_PreEmissionOperators": [{
            "_class": "C_OP_SetControlPointFieldToScalarExpression",
            "m_nExpression": "SCALAR_EXPRESSION_DIVIDE", "m_nOutputCP": 13,
            "m_flInput1": {"m_nType": "PF_TYPE_COLLECTION_AGE"},
            "m_flInput2": {"m_nType": "PF_TYPE_CONTROL_POINT_COMPONENT",
                "m_nControlPoint": 2, "m_nVectorComponent": 1}
        }]});
        let starts_at = 4.;
        let writes = compile(&graph, starts_at, Arc::from([])).unwrap();
        let mut points = [PointTransform::default(); 64];
        points[13].position = Some(Vec3::new(0., 5., 6.));
        let mut once = None;
        let elapsed = starts_at + 2. * TICKS_PER_SECOND as f32;
        writes[0].apply(elapsed, 0, &mut points, &mut once);
        assert_eq!(points[13].position, Some(Vec3::new(0., 5., 6.)));
        points[2].position = Some(Vec3::new(379.8425, 8., 0.));
        writes[0].apply(elapsed, 0, &mut points, &mut once);
        assert_eq!(points[13].position, Some(Vec3::new(0.25, 5., 6.)));
        points[2].position = Some(Vec3::new(379.8425, 4., 0.));
        writes[0].apply(elapsed, 0, &mut points, &mut once);
        assert_eq!(points[13].position, Some(Vec3::new(0.5, 5., 6.)));
    }
}
