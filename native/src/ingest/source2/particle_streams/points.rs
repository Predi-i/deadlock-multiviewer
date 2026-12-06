use haste::valveprotos::common::CMsgVector;

use super::super::entities::entity_index;

pub(super) const WORLD_ORIGIN: i32 = 8;

pub(super) enum Point {
    World([f32; 3]),
    Entity {
        handle: u32,
        follow: bool,
        fallback: Option<[f32; 3]>,
        offset: [f32; 3],
        sampled: Option<[f32; 3]>,
    },
}

impl Point {
    pub(super) fn attached(
        mode: Option<i32>,
        handle: Option<u32>,
        fallback: Option<CMsgVector>,
    ) -> Option<Self> {
        let fallback = fallback.and_then(position);
        let mode = mode?;
        if !matches!(mode, 0 | 1 | 4 | 5) || (matches!(mode, 4 | 5) && fallback.is_none()) {
            return None;
        }
        let handle = handle.filter(|&handle| entity_index(handle).is_some())?;
        Some(Self::Entity {
            handle,
            follow: matches!(mode, 1 | 5),
            fallback: (mode == 5).then_some(fallback).flatten(),
            offset: [0.; 3],
            sampled: if mode == 4 { fallback } else { None },
        })
    }

    pub(super) fn handle(&self) -> Option<u32> {
        match self {
            Self::World(_) => None,
            Self::Entity { handle, .. } => Some(*handle),
        }
    }

    pub(super) fn resolve(
        &mut self,
        origin: &mut impl FnMut(u32) -> Option<[f32; 3]>,
    ) -> Option<[f32; 3]> {
        match self {
            Self::World(value) => Some(*value),
            Self::Entity {
                handle,
                follow,
                fallback,
                offset,
                sampled,
            } => {
                if !*follow && sampled.is_some() {
                    return *sampled;
                }
                let current = origin(*handle)?;
                if let Some(recorded) = fallback.take() {
                    *offset = std::array::from_fn(|i| recorded[i] - current[i]);
                }
                let result = std::array::from_fn(|i| current[i] + offset[i]);
                *sampled = Some(result);
                Some(result)
            }
        }
    }
}

pub(super) fn position(vector: CMsgVector) -> Option<[f32; 3]> {
    let value = [vector.x(), vector.y(), vector.z()];
    value
        .iter()
        .all(|coordinate| coordinate.is_finite())
        .then_some(value)
}
