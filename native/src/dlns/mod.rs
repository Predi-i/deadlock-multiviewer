//! Unified live/demo future-looking Interest Radar subsystem.
//! Preserves 3D BVH frustum visibility (`geometry`) and rich 4 Hz game-state
//! observations across the full 19–25 s SourceTV lead (`live`), feeding a
//! single transparent episode-based camera advisor (`radar`).

pub(crate) mod geometry;
mod ingest;
pub(crate) mod live;
pub(crate) mod radar;

use crate::SLOT_COUNT;
use serde::{Deserialize, Serialize};

/// 4 Hz grid spacing at 64 Hz Source 2 tick rate (0.25 s per bin).
pub(crate) const STEP: i32 = 16;

/// Complete 4 Hz camera visibility sample; all slot indices are 0..11.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub tick: i32,
    pub active: [bool; SLOT_COUNT],
    /// `[camera][actor]`, including the active owner on the diagonal.
    pub framed: [[bool; SLOT_COUNT]; SLOT_COUNT],
    /// Objective proximity/pressure bit per slot.
    pub objective: [bool; SLOT_COUNT],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hit {
    pub tick: i32,
    pub attacker: usize,
    pub victim: usize,
    pub damage: i32,
    pub max_hp: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kill {
    pub tick: i32,
    pub killer: usize,
    pub victim: usize,
}
