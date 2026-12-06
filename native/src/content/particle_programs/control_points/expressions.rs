use bevy::math::Vec3;
use serde_json::Value;

use super::{Sample, Scalar, Vector};

#[derive(Clone, Copy)]
pub(super) struct VectorExpression {
    first: Vector,
    second: Vector,
    operator: Operator,
    normalize: bool,
}

#[derive(Clone, Copy)]
enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Input,
    Min,
    Max,
    Cross,
    Lerp(Scalar),
}

impl VectorExpression {
    pub(super) fn read(op: &Value) -> Option<Self> {
        let operator = match op["m_nExpression"].as_str() {
            None if op["m_nExpression"].is_null() => Operator::Add,
            Some("VECTOR_EXPRESSION_ADD") => Operator::Add,
            Some("VECTOR_EXPRESSION_SUBTRACT") => Operator::Subtract,
            Some("VECTOR_EXPRESSION_MUL") => Operator::Multiply,
            Some("VECTOR_EXPRESSION_DIVIDE") => Operator::Divide,
            Some("VECTOR_EXPRESSION_INPUT_1") => Operator::Input,
            Some("VECTOR_EXPRESSION_MIN") => Operator::Min,
            Some("VECTOR_EXPRESSION_MAX") => Operator::Max,
            Some("VECTOR_EXPRESSION_CROSSPRODUCT") => Operator::Cross,
            Some("VECTOR_EXPRESSION_LERP") => Operator::Lerp(Scalar::read(&op["m_flLerp"])?),
            _ => return None,
        };
        let provider = |name| {
            let value: &Value = &op[name];
            if value.is_null() {
                Some(Vector::Literal(Vec3::ZERO))
            } else {
                Vector::read(value)
            }
        };
        Some(Self {
            first: provider("m_vInput1")?,
            second: if matches!(operator, Operator::Input) {
                Vector::Literal(Vec3::ZERO)
            } else {
                provider("m_vInput2")?
            },
            operator,
            normalize: op["m_bNormalizedOutput"] == true,
        })
    }

    pub(super) fn evaluate(self, sample: &Sample<'_>) -> Option<Vec3> {
        let a = self.first.get(sample, 0)?;
        let b = self.second.get(sample, 3)?;
        let value = match self.operator {
            Operator::Add => a + b,
            Operator::Subtract => a - b,
            Operator::Multiply => a * b,
            Operator::Divide => a / b,
            Operator::Input => a,
            Operator::Min => a.min(b),
            Operator::Max => a.max(b),
            Operator::Cross => a.cross(b),
            Operator::Lerp(amount) => a.lerp(b, amount.get(sample, 6)?),
        };
        if !value.is_finite() {
            return None;
        }
        Some(if self.normalize {
            value.normalize_or_zero()
        } else {
            value
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::particle_programs::PointTransform;
    use serde_json::json;

    #[test]
    fn authored_vectors_follow_points_and_keep_constant_random_samples() {
        let expression = VectorExpression::read(&json!({
            "m_vInput1": {"m_nType": "PVEC_TYPE_CP_VALUE", "m_nControlPoint": 1},
            "m_vInput2": {"m_nType": "PVEC_TYPE_FLOAT_COMPONENTS",
                "m_FloatComponentX": {"m_nType": "PF_TYPE_RANDOM_UNIFORM", "m_flRandomMin": 2.0, "m_flRandomMax": 3.0},
                "m_FloatComponentZ": {"m_nType": "PF_TYPE_COLLECTION_AGE"}}
        })).unwrap();
        let mut points = [PointTransform::default(); 64];
        let value = |points: &[PointTransform; 64], age| {
            expression.evaluate(&Sample {
                points,
                age,
                seed: 1458,
            })
        };
        assert!(value(&points, 0.).is_none());

        points[1].position = Some(Vec3::new(0., 20., 0.));
        let first = value(&points, 0.).unwrap();
        assert!((2. ..3.).contains(&first.x));
        points[1].position = Some(Vec3::new(0., 40., 0.));
        assert_eq!(value(&points, 0.5).unwrap(), Vec3::new(first.x, 40., 0.5));
    }
}
