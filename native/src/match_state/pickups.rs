pub(crate) use crate::source2_pickups::BridgeBuffKind;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PickupVisualKind {
    BridgeSpawner { active: bool },
    BridgeBuff(BridgeBuffKind),
    Tome(&'static str),
    GoldIdol { big: bool },
    SoulBag,
    Rejuvenator { drop_number: u8, falling: bool },
    SoulOrb {
        radius_scale: f32,
        launch_time: f32,
        attackable_time: f32,
        end_attackable_time: f32,
        launch_num: u32,
    },
    HealthOrb,
    AssignedSoulOrb,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PickupVacuum {
    pub(crate) target_slot: Option<u8>,
    pub(crate) target_position: [f32; 3],
    pub(crate) elapsed: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CarriedSoulBag {
    pub(crate) particle: u32,
    pub(crate) scale: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldPickup {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) kind: PickupVisualKind,
    pub(crate) team: u8,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) vacuum: Option<PickupVacuum>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UrnPhase {
    Dropping,
    OnGround,
    PickingUp {
        picker_slot: Option<u8>,
        target_position: [f32; 3],
        progress: f32,
    },
    Carried {
        carrier_slot: Option<u8>,
        carrier_pawn: i32,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UrnItem {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) team_bias: u8,
    pub(crate) phase: UrnPhase,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UrnReturnAltar {
    pub(crate) position: [f32; 3],
    pub(crate) team: u8,
}
