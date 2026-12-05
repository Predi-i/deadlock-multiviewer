use crate::{TICKS_PER_SECOND, source2_resource::resource_id};

pub(crate) const WARNING: u64 =
    resource_id("particles/abilities/ghost/ghost_blood_bomb_warning.vpcf");
pub(crate) const EXPLOSION: u64 =
    resource_id("particles/abilities/ghost/ghost_blood_bomb_explode.vpcf");
pub(crate) const RESIDUE: u64 =
    resource_id("particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf");

// Blood Bomb's ArmingDuration and the core sprite's authored lifetime.
pub(crate) const ARM_TICKS: i32 = (0.8 * TICKS_PER_SECOND + 0.5) as i32;
pub(crate) const FLASH_TICKS: i32 = (0.25 * TICKS_PER_SECOND) as i32;

pub(crate) const MODEL: &str = "combat/essence-bomb.glb";
pub(crate) const WARNING_TEXTURE: &str = "combat/tracer.png";
pub(crate) const WARNING_DETAIL_TEXTURE: &str = "combat/essence-bomb-warning-detail.png";
pub(crate) const EXPLOSION_TEXTURE: &str = "combat/essence-bomb-flash.png";
pub(crate) const RESIDUE_TEXTURE: &str = "combat/essence-bomb-residue.png";
