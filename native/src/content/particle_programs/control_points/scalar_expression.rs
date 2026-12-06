use serde_json::Value;

use super::{Sample, Scalar, literal};

#[derive(Clone, Copy)]
pub(super) struct ScalarExpression {
    pub(super) axis: usize,
    first: Scalar,
    second: Scalar,
    operation: Operation,
}

#[derive(Clone, Copy)]
enum Operation {
    Input,
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Min,
    Max,
    Equal,
    Greater,
    Less,
}

impl ScalarExpression {
    pub(super) fn read(op: &Value) -> Option<Self> {
        let axis = usize::try_from(op["m_nOutVectorField"].as_i64().unwrap_or(0)).ok()?;
        // A partial interpolation needs the prior simulation step's result.
        if axis >= 3 || literal(&op["m_flInterpolation"], 1.)? != 1. {
            return None;
        }
        let remap = &op["m_flOutputRemap"];
        if !remap.is_null() && remap["m_nMapType"] != "PF_MAP_TYPE_DIRECT" {
            return None;
        }
        let operation = match op["m_nExpression"].as_str() {
            None if op["m_nExpression"].is_null() => Operation::Add,
            Some("SCALAR_EXPRESSION_INPUT_1") => Operation::Input,
            Some("SCALAR_EXPRESSION_ADD") => Operation::Add,
            Some("SCALAR_EXPRESSION_SUBTRACT") => Operation::Subtract,
            Some("SCALAR_EXPRESSION_MUL") => Operation::Multiply,
            Some("SCALAR_EXPRESSION_DIVIDE") => Operation::Divide,
            Some("SCALAR_EXPRESSION_MOD") => Operation::Modulo,
            Some("SCALAR_EXPRESSION_MIN") => Operation::Min,
            Some("SCALAR_EXPRESSION_MAX") => Operation::Max,
            Some("SCALAR_EXPRESSION_EQUAL") => Operation::Equal,
            Some("SCALAR_EXPRESSION_GT") => Operation::Greater,
            Some("SCALAR_EXPRESSION_LT") => Operation::Less,
            _ => return None,
        };
        Some(Self {
            axis,
            first: Scalar::read(&op["m_flInput1"])?,
            second: if matches!(operation, Operation::Input) {
                Scalar::Literal(0.)
            } else {
                Scalar::read(&op["m_flInput2"])?
            },
            operation,
        })
    }

    pub(super) fn evaluate(self, sample: &Sample<'_>) -> Option<f32> {
        let a = self.first.get(sample, 0)?;
        let b = self.second.get(sample, 1)?;
        let value = match self.operation {
            Operation::Input => a,
            Operation::Add => a + b,
            Operation::Subtract => a - b,
            Operation::Multiply => a * b,
            Operation::Divide if b == 0. => 0.,
            Operation::Divide => a / b,
            Operation::Modulo if b == 0. => a,
            Operation::Modulo => a % b,
            Operation::Min => a.min(b),
            Operation::Max => a.max(b),
            Operation::Equal => u8::from(a == b).into(),
            Operation::Greater => u8::from(a > b).into(),
            Operation::Less => u8::from(a < b).into(),
        };
        value.is_finite().then_some(value)
    }
}
