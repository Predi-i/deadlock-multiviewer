pub(crate) mod animation;
pub(crate) mod links;
pub(crate) mod particles;
pub(crate) mod pickups;
pub(crate) mod pose;
pub(crate) mod pose_recipe;
pub(crate) mod projectiles;
pub(crate) mod rift;
pub(crate) mod world_effects;
pub(crate) mod world_props;

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerFlags {
    pub alive: bool,
    pub on_ground: bool,
    pub ducked: bool,
    pub sliding: bool,
    pub wall_sliding: bool,
    pub ground_dashing: bool,
    pub air_dashing: bool,
    pub ziplining: bool,
    pub zipline_boosted: bool,
    pub sprinting: bool,
    pub melee: bool,
    pub stunned: bool,
    pub casting: bool,
    pub channeling: bool,
    pub in_combat: bool,
    pub ult_ready: bool,
    pub ult_active: bool,
}

impl Default for PlayerFlags {
    fn default() -> Self {
        Self {
            alive: true,
            on_ground: true,
            ducked: false,
            sliding: false,
            wall_sliding: false,
            ground_dashing: false,
            air_dashing: false,
            ziplining: false,
            zipline_boosted: false,
            sprinting: false,
            melee: false,
            stunned: false,
            casting: false,
            channeling: false,
            in_combat: false,
            ult_ready: false,
            ult_active: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Player {
    pub slot: u8,
    pub controller_index: i32,
    pub pawn_index: i32,
    /// The replay handle carries only the low bits of the entity serial.
    pub(crate) pawn_handle: Option<u32>,
    pub(crate) pawn_serial: Option<u32>,
    pub(crate) scene_model: Option<u64>,
    pub hero: u32,
    pub team: u8,
    /// Assigned lane (`m_nAssignedLane`, e.g. 1=Yellow, 4=Blue, 6=Green; 0=unknown).
    pub lane: u8,
    pub name: String,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub eye_angles: [f32; 2],
    pub body_yaw: f32,
    pub hp: i32,
    pub max_hp: i32,
    /// Remaining seconds until respawn when `!self.alive()`, if reported by Source 2.
    pub respawn_secs: Option<f32>,
    pub hidden: bool,
    pub scale: f32,
    pub(crate) model_override: Option<u64>,
    pub flags: PlayerFlags,
    pub(crate) animation: animation::PawnAnimation,
    pub(crate) pose_recipe: Option<pose_recipe::PoseRecipe>,
    pub(crate) soul_bag: Option<pickups::CarriedSoulBag>,
}

impl Player {
    pub fn alive(&self) -> bool {
        self.hp > 0 && self.flags.alive
    }

    /// Same person can respawn on a different pawn. Normalized recordings
    /// that never carried handles keep their original identity policy.
    pub(crate) fn same_pawn(&self, other: &Self) -> bool {
        self.pawn_handle == other.pawn_handle
            && self.pawn_serial == other.pawn_serial
            && self.same_player(other)
    }

    pub(crate) fn same_actor(&self, other: &Self) -> bool {
        self.scene_model == other.scene_model && self.same_pawn(other)
    }

    pub fn same_player(&self, other: &Self) -> bool {
        self.slot == other.slot
            && self.hero == other.hero
            && self.team == other.team
            && self.name == other.name
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    Shot,
    Ability,
    Ultimate,
    Hit,
    Kill,
    Melee,
}

#[derive(Clone, Debug)]
pub struct Effect {
    pub tick: i32,
    pub kind: EffectKind,
    pub team: u8,
    pub slot: Option<u8>,
    #[allow(dead_code)]
    pub target_slot: Option<u8>,
    pub amount: i32,
    pub position: [f32; 3],
    pub angles: [f32; 2],
    pub ability_name: Option<Arc<str>>,
    pub shot: ShotDetails,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShotDetails {
    pub shooter: Option<i32>,
    pub range: Option<f32>,
    pub target: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectiveKind {
    Guardian,
    Walker,
    Patron,
    MidBoss,
    LaneTrooper,
    Neutral,
    Breakable,
}

/// Typed ETier3Phase_t for presentation only. Unknown tags never select Phase2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum BossPhase {
    #[default]
    First = 0,
    Second = 1,
    Transforming = 2,
    Unknown = u8::MAX,
}

impl BossPhase {
    pub(crate) fn from_wire(raw: Option<u64>) -> Self {
        match raw {
            Some(0) => Self::First,
            Some(1) => Self::Second,
            Some(2) => Self::Transforming,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn uses_second_loop(self) -> bool {
        self == Self::Second
    }
}

#[cfg(test)]
#[test]
fn tier3_phase_selection_requires_exact_wire_value() {
    assert_eq!(std::mem::size_of::<BossPhase>(), std::mem::size_of::<u8>());
    for (wire, expected) in [
        (Some(0), BossPhase::First),
        (Some(1), BossPhase::Second),
        (Some(2), BossPhase::Transforming),
        (None, BossPhase::Unknown),
        (Some(3), BossPhase::Unknown),
        (Some(257), BossPhase::Unknown),
        (Some(u64::MAX), BossPhase::Unknown),
    ] {
        let phase = BossPhase::from_wire(wire);
        assert_eq!(phase, expected);
        assert_eq!(phase.uses_second_loop(), wire == Some(1));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Objective {
    pub entity_index: i32,
    pub(crate) serial: u32,
    pub kind: ObjectiveKind,
    pub team: u8,
    pub position: [f32; 3],
    pub hp: i32,
    pub max_hp: i32,
    pub(crate) model: Option<u64>,
    pub(crate) rotation: Option<[f32; 3]>,
    pub(crate) scale: Option<f32>,
    pub(crate) phase: BossPhase,
    pub(crate) mesh_group_mask: u64,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub tick: i32,
    pub players: Vec<Player>,
    pub effects: Vec<Effect>,
    pub objectives: Vec<Objective>,
    pub(crate) projectiles: Vec<projectiles::Projectile>,
    pub(crate) world_props: Vec<world_props::WorldProp>,
    pub(crate) links: Vec<links::EffectLink>,
    pub(crate) native_particles: Vec<particles::NativeParticleInstance>,
    pub(crate) world_effects: Vec<world_effects::WorldEffect>,
    pub(crate) pickups: Vec<pickups::WorldPickup>,
    pub(crate) urns: Vec<pickups::UrnItem>,
    pub(crate) urn_return: Option<pickups::UrnReturnAltar>,
    pub(crate) rifts: Vec<rift::RiftState>,
    pub(crate) match_time_secs: Option<f64>,
}

mod timeline;
pub(crate) use timeline::{LIVE_HISTORY_SECS, ParticleStamp, Source, Timeline};
