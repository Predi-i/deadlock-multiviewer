use crate::match_state::{BossPhase, ObjectiveKind, Player, PlayerFlags};
use haste::{
    entities::{Entity, fkey_from_path},
    fieldvalue::FieldValue,
    fxhash,
};

pub(in crate::ingest) const CONTROLLER: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");
pub(in crate::ingest) const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");
const WORLD: u64 = fxhash::hash_bytes(b"CWorld");
const CELL_WIDTH: f32 = 512.0;
pub(super) const NPC_GUARDIAN: u64 = fxhash::hash_bytes(b"CNPC_TrooperBoss");
pub(super) const NPC_BARRACK_BOSS: u64 = fxhash::hash_bytes(b"CNPC_BarrackBoss");
const NPC_BASE_SENTRY: u64 = fxhash::hash_bytes(b"CNPC_BaseDefenseSentry");
const NPC_SHIELDED_SENTRY: u64 = fxhash::hash_bytes(b"CNPC_ShieldedSentry");
const NPC_WALKER: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier2");
const NPC_WALKER_SIDELANES: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier2_Sidelanes");
const NPC_PATRON: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3");
const NPC_PATRON_CORE: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3Core");
const DESTROYABLE_BUILDING: u64 = fxhash::hash_bytes(b"CCitadel_Destroyable_Building");
const NPC_MIDBOSS: u64 = fxhash::hash_bytes(b"CNPC_MidBoss");
const NPC_TROOPER: u64 = fxhash::hash_bytes(b"CNPC_Trooper");
const NPC_NEUTRAL: u64 = fxhash::hash_bytes(b"CNPC_TrooperNeutral");
const NPC_SINNERS_SACRIFICE: u64 = fxhash::hash_bytes(b"CNPC_Neutral_SinnersSacrifice");
const BREAKABLE: u64 = fxhash::hash_bytes(b"CCitadel_BreakableProp");

const SLOT: u64 = fkey_from_path(&["m_unLobbyPlayerSlot"]);
const ASSIGNED_LANE: u64 = fkey_from_path(&["m_nAssignedLane"]);
const ORIGINAL_LANE: u64 = fkey_from_path(&["m_nOriginalLaneAssignment"]);
const NAME: u64 = fkey_from_path(&["m_iszPlayerName"]);
pub(in crate::ingest) const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
pub(in crate::ingest) const HANDLE: u64 = fkey_from_path(&["m_hHeroPawn"]);
const GLOBAL_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealth"]);
const GLOBAL_MAX_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealthMax"]);
const ULT_TRAINED: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_bUltimateTrained"]);
const ULT_CD_END: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_flUltimateCooldownEnd"]);
const RESPAWN_TIME: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_flRespawnTime"]);
pub(in crate::ingest) const HP: u64 = fkey_from_path(&["m_iHealth"]);
pub(in crate::ingest) const MAX_HP: u64 = fkey_from_path(&["m_iMaxHealth"]);
pub(in crate::ingest) const CAMERA_ANGLES: u64 = fkey_from_path(&["m_angClientCamera"]);
pub(in crate::ingest) const EYE_ANGLES: u64 = fkey_from_path(&["m_angEyeAngles"]);
const BODY_ROTATION: u64 =
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_angRotation"]);
const SCENE_SCALE: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_flScale"]);
const MODEL: u64 = fkey_from_path(&[
    "CBodyComponent",
    "m_skeletonInstance",
    "m_modelState",
    "m_hModel",
]);
const MESH_GROUP_MASK: u64 = fkey_from_path(&[
    "CBodyComponent",
    "m_skeletonInstance",
    "m_modelState",
    "m_MeshGroupMask",
]);
const ENTITY_EFFECTS: u64 = fkey_from_path(&["m_fEffects"]);
const RENDER_MODE: u64 = fkey_from_path(&["m_nRenderMode"]);
const RENDER_COLOR: u64 = fkey_from_path(&["m_clrRender"]);
const BOSS_PHASE: u64 = fkey_from_path(&["m_ePhase"]);
const VEL_X: u64 = fkey_from_path(&["m_vecVelocity", "m_vecX"]);
const VEL_Y: u64 = fkey_from_path(&["m_vecVelocity", "m_vecY"]);
const VEL_Z: u64 = fkey_from_path(&["m_vecVelocity", "m_vecZ"]);
const FLAGS: u64 = fkey_from_path(&["m_fFlags"]);
const GROUND_ENTITY: u64 = fkey_from_path(&["m_hGroundEntity"]);
const LIFE_STATE: u64 = fkey_from_path(&["m_lifeState"]);
const DUCKED: u64 = fkey_from_path(&["m_pMovementServices", "m_bDucked"]);
const IN_COMBAT_END: u64 = fkey_from_path(&["m_sInCombat", "m_flEndTime"]);
const CHANNELLING_ABILITY: u64 =
    fkey_from_path(&["m_CCitadelAbilityComponent", "m_hChannellingAbility"]);
const CAST_DELAYING_ABILITY: u64 =
    fkey_from_path(&["m_CCitadelAbilityComponent", "m_hCastDelayingAbility"]);
const CELLS: [u64; 3] = [
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellX",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellY",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellZ",
    ]),
];
const OFFSETS: [u64; 3] = [
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecX",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecY",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecZ",
    ]),
];
pub(in crate::ingest) fn classify_objective(entity: &Entity) -> Option<ObjectiveKind> {
    if entity.serializer_name_heq(NPC_GUARDIAN)
        || entity.serializer_name_heq(NPC_BARRACK_BOSS)
        || entity.serializer_name_heq(NPC_BASE_SENTRY)
        || entity.serializer_name_heq(NPC_SHIELDED_SENTRY)
    {
        Some(ObjectiveKind::Guardian)
    } else if entity.serializer_name_heq(NPC_WALKER)
        || entity.serializer_name_heq(NPC_WALKER_SIDELANES)
    {
        Some(ObjectiveKind::Walker)
    } else if entity.serializer_name_heq(NPC_PATRON)
        || entity.serializer_name_heq(NPC_PATRON_CORE)
        || entity.serializer_name_heq(DESTROYABLE_BUILDING)
    {
        Some(ObjectiveKind::Patron)
    } else if entity.serializer_name_heq(NPC_MIDBOSS) {
        Some(ObjectiveKind::MidBoss)
    } else if entity.serializer_name_heq(NPC_TROOPER) {
        Some(ObjectiveKind::LaneTrooper)
    } else if entity.serializer_name_heq(NPC_NEUTRAL)
        || entity.serializer_name_heq(NPC_SINNERS_SACRIFICE)
    {
        Some(ObjectiveKind::Neutral)
    } else if entity.serializer_name_heq(BREAKABLE) {
        Some(ObjectiveKind::Breakable)
    } else {
        None
    }
}

pub(in crate::ingest) fn unsigned(entity: &Entity, key: u64) -> Option<u32> {
    entity
        .get_value::<u32>(&key)
        .or_else(|| u32::try_from(entity.get_value::<i32>(&key)?).ok())
        .or_else(|| entity.get_value::<u8>(&key).map(u32::from))
        .or_else(|| u32::try_from(entity.get_value::<u64>(&key)?).ok())
}

pub(in crate::ingest) fn unsigned_u64(entity: &Entity, key: u64) -> Option<u64> {
    entity
        .get_value::<u64>(&key)
        .or_else(|| entity.get_value::<u32>(&key).map(u64::from))
        .or_else(|| u64::try_from(entity.get_value::<i32>(&key)?).ok())
        .or_else(|| entity.get_value::<u8>(&key).map(u64::from))
}

pub(in crate::ingest) fn signed(entity: &Entity, key: u64) -> Option<i32> {
    entity
        .get_value::<i32>(&key)
        .or_else(|| i32::try_from(entity.get_value::<u32>(&key)?).ok())
        .or_else(|| entity.get_value::<u8>(&key).map(i32::from))
}

fn lobby_slot(entity: &Entity) -> Option<u32> {
    unsigned(entity, SLOT).or_else(|| {
        let (_, value) = entity.iter().find(|entry| *entry.0 == SLOT)?;
        let bytes = match value {
            FieldValue::BinaryBlock(bytes) | FieldValue::String(bytes) => bytes,
            _ => return None,
        };
        Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    })
}

pub(in crate::ingest) fn entity_index(handle: u32) -> Option<i32> {
    (handle != 0x00ff_ffff && handle != u32::MAX).then_some((handle & 0x3fff) as i32)
}

/// Source 2's world zero in cell-space units, local to this stream.
#[derive(Clone, Copy)]
pub(in crate::ingest) struct WorldOrigin(f32);

impl Default for WorldOrigin {
    fn default() -> Self {
        // Keep the modern decode for streams without a usable CWorld.
        Self(32768.0)
    }
}

impl WorldOrigin {
    pub(super) fn from_world(entity: &Entity) -> Option<Self> {
        if entity.index() != 0 || !entity.serializer_name_heq(WORLD) {
            return None;
        }
        // CWorld is at (0, 0, 0). Its cell changes between map extents,
        // while the per-cell width and the absolute packet vectors do not.
        Self::from_cells(
            CELLS.map(|key| entity.get_value::<u16>(&key)),
            OFFSETS.map(|key| entity.get_value::<f32>(&key)),
        )
    }

    fn from_cells(cells: [Option<u16>; 3], offsets: [Option<f32>; 3]) -> Option<Self> {
        let cell = cells[0]?;
        (cell != 0 && cells == [Some(cell); 3] && offsets == [Some(0.0); 3])
            .then_some(Self(f32::from(cell) * CELL_WIDTH))
    }

    pub(super) fn position(self, entity: &Entity) -> Option<[f32; 3]> {
        let mut position = [0.0; 3];
        for (axis, coordinate) in position.iter_mut().enumerate() {
            let cell = entity.get_value::<u16>(&CELLS[axis])?;
            let offset = entity.get_value::<f32>(&OFFSETS[axis])?;
            // Preserve rounding of the previous modern decode.
            *coordinate = f32::from(cell) * CELL_WIDTH + offset - self.0;
        }
        position
            .iter()
            .all(|value| value.is_finite())
            .then_some(position)
    }
}

/// A legitimate zero angle is distinct from a missing view. The renderer
/// may keep its fallback; a forecast must never award that invented view.
pub(super) fn has_observer_pose(controller: &Entity, pawn: &Entity, active: bool) -> bool {
    let Some(health) = signed(controller, GLOBAL_HP).or_else(|| signed(pawn, HP)) else {
        return false;
    };
    !active
        || health <= 0
        || [CAMERA_ANGLES, EYE_ANGLES].iter().any(|key| {
            pawn.get_value::<[f32; 3]>(key)
                .is_some_and(|angles| angles[0].is_finite() && angles[1].is_finite())
        })
}

pub(in crate::ingest) fn pawn_angles(pawn: &Entity, first: u64, fallback: u64) -> [f32; 2] {
    let read = |key| {
        pawn.get_value::<[f32; 3]>(&key)
            .filter(|values| values[0].is_finite() && values[1].is_finite())
    };
    let [pitch, yaw, _] = read(first).or_else(|| read(fallback)).unwrap_or_default();
    [pitch, yaw]
}

pub(super) fn body_heading(entity: &Entity) -> Option<f32> {
    scene_rotation(entity)
        // The network skeleton's local forward axis is opposite the view yaw basis.
        .map(|rotation| (rotation[1] + 180.).rem_euclid(360.))
        .filter(|value| value.is_finite())
}

pub(super) fn scene_rotation(entity: &Entity) -> Option<[f32; 3]> {
    entity
        .get_value::<[f32; 3]>(&BODY_ROTATION)
        .filter(|angles| angles.iter().all(|angle| angle.is_finite()))
}

pub(super) fn scene_model(entity: &Entity) -> Option<u64> {
    entity
        .get_value::<u64>(&MODEL)
        .filter(|&id| id != 0 && id != u64::MAX)
}

pub(super) fn scene_scale(entity: &Entity) -> Option<f32> {
    entity
        .get_value::<f32>(&SCENE_SCALE)
        .filter(|scale| scale.is_finite() && *scale > 0.)
}

pub(super) fn scene_mesh_group_mask(entity: &Entity) -> u64 {
    unsigned_u64(entity, MESH_GROUP_MASK).unwrap_or(u64::MAX)
}

pub(super) fn boss_phase(entity: &Entity) -> BossPhase {
    if !entity.serializer_name_heq(NPC_PATRON) {
        return BossPhase::First;
    }
    BossPhase::from_wire(unsigned_u64(entity, BOSS_PHASE))
}

/// Source 2 `RenderMode_t`: 0=Normal, 1=TransColor, 2=TransTexture, 4=TransAlpha, 5=TransAdd, 10=None.
pub(super) fn scene_render_mode(entity: &Entity) -> u8 {
    unsigned_u64(entity, RENDER_MODE).unwrap_or(0) as u8
}

pub(super) fn scene_render_color(entity: &Entity) -> [u8; 4] {
    let raw = unsigned_u64(entity, RENDER_COLOR).unwrap_or(0xffff_ffff) as u32;
    [
        (raw & 0xff) as u8,
        ((raw >> 8) & 0xff) as u8,
        ((raw >> 16) & 0xff) as u8,
        ((raw >> 24) & 0xff) as u8,
    ]
}

pub(super) fn effects_nodraw(entity: &Entity) -> bool {
    const EF_NODRAW: u32 = 32;
    const EF_NODRAW_BUT_TRANSMIT: u32 = 1024;
    unsigned(entity, ENTITY_EFFECTS)
        .is_some_and(|effects| effects & (EF_NODRAW | EF_NODRAW_BUT_TRANSMIT) != 0)
}

pub(super) fn world_object_drawn(entity: &Entity) -> bool {
    const RENDER_MODE_NONE: u8 = 10;
    !effects_nodraw(entity)
        && scene_render_mode(entity) != RENDER_MODE_NONE
        && unsigned(entity, LIFE_STATE).is_none_or(|life| life == 0)
}

fn pawn_velocity(pawn: &Entity) -> [f32; 3] {
    let vx = pawn.get_value::<f32>(&VEL_X).unwrap_or(0.);
    let vy = pawn.get_value::<f32>(&VEL_Y).unwrap_or(0.);
    let vz = pawn.get_value::<f32>(&VEL_Z).unwrap_or(0.);
    if vx.is_finite() && vy.is_finite() && vz.is_finite() {
        [vx, vy, vz]
    } else {
        [0.; 3]
    }
}

pub(super) fn modifier_bit(pawn: &Entity, bit: usize) -> bool {
    let (predicted, enabled) = modifier_bits(pawn, bit);
    predicted == Some(true) || enabled == Some(true)
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum ModifierPlane {
    Enabled,
    Disabled,
    Predicted,
}

const RAW_MODIFIER_BASES: [u64; 3] = {
    let mut keys = [0; 3];
    keys[ModifierPlane::Enabled as usize] =
        fkey_from_path(&["m_pModifierProp", "m_bvEnabledStateMask"]);
    keys[ModifierPlane::Disabled as usize] =
        fkey_from_path(&["m_pModifierProp", "m_bvDisabledStateMask"]);
    keys[ModifierPlane::Predicted as usize] =
        fkey_from_path(&["m_pModifierProp", "m_bvEnabledPredictedStateMask"]);
    keys
};

#[derive(Clone, Copy)]
struct ModifierBitAddress {
    word_hash: u64,
    bit_mask: u32,
}

impl ModifierBitAddress {
    #[inline]
    fn new(bit: usize) -> Option<Self> {
        let word = bit / 32;
        // Transport capacity, not a declaration for bits outside this build's enum.
        (word < 12).then(|| Self {
            word_hash: fxhash::add_u64_to_hash(0, word as u64),
            bit_mask: 1_u32 << (bit % 32),
        })
    }

    #[inline]
    fn read(
        self,
        plane: ModifierPlane,
        read_word: impl FnOnce(u64) -> Option<u32>,
    ) -> Option<bool> {
        read_word(fxhash::add_u64_to_hash(
            RAW_MODIFIER_BASES[plane as usize],
            self.word_hash,
        ))
        .map(|value| (value & self.bit_mask) != 0)
    }
}

/// Read only the requested raw plane from a pawn resolved by the caller.
/// An absent word is unknown, and separate planes can disagree.
/// This is not a modifier instance, effective status, or observer grant.
#[inline]
pub(super) fn raw_modifier_reader(
    pawn: &Entity,
    bit: usize,
) -> impl Fn(ModifierPlane) -> Option<bool> + '_ {
    let address = ModifierBitAddress::new(bit);
    move |plane| address?.read(plane, |key| unsigned(pawn, key))
}

/// Preserve the legacy predicted/enabled inputs and their two lookups.
/// In particular, enabled(PARRY_DISABLED) is not the disabled mask.
pub(super) fn modifier_bits(pawn: &Entity, bit: usize) -> (Option<bool>, Option<bool>) {
    let read = raw_modifier_reader(pawn, bit);
    (read(ModifierPlane::Predicted), read(ModifierPlane::Enabled))
}

#[cfg(test)]
mod modifier_mask_tests {
    use super::*;
    use ModifierPlane::{Disabled, Enabled, Predicted};

    fn field(name: &str, word: u64) -> u64 {
        // Match the extractor's field paths, not the native plane enum order.
        fxhash::add_u64_to_hash(
            fkey_from_path(&["m_pModifierProp", name]),
            fxhash::add_u64_to_hash(0, word),
        )
    }

    #[test]
    fn modifier_planes_preserve_predicted_only_and_explicit_disable_separately() {
        let addr = ModifierBitAddress::new(14).unwrap();
        let e = field("m_bvEnabledStateMask", 0);
        let d = field("m_bvDisabledStateMask", 0);
        let p = field("m_bvEnabledPredictedStateMask", 0);
        assert!(e != d && e != p && p != d);
        let pressed = 1 << 14;
        // The first tuple is based on the observed B06 disarm bit at t112386.
        // These are synthetic carrier words with only the examined bit set.
        for (words, expected) in [
            (
                [Some(0), Some(0), Some(pressed)],
                [Some(false), Some(false), Some(true)],
            ),
            (
                [Some(0), None, Some(pressed)],
                [Some(false), None, Some(true)],
            ),
            (
                [Some(pressed), Some(pressed), Some(0)],
                [Some(true), Some(true), Some(false)],
            ),
            ([None, Some(pressed), None], [None, Some(true), None]),
        ] {
            let read = |key| {
                [e, d, p]
                    .into_iter()
                    .position(|k| k == key)
                    .and_then(|i| words[i])
            };
            for (plane, raw) in [Enabled, Disabled, Predicted].into_iter().zip(expected) {
                assert_eq!(addr.read(plane, read), raw);
            }
        }
    }

    #[test]
    fn modifier_planes_leave_old_optional_tail_and_outside_transport_unknown() {
        let old_disabled_last = field("m_bvDisabledStateMask", 7);
        let retained = |key| (key == old_disabled_last).then_some(1 << 31);
        assert_eq!(
            ModifierBitAddress::new(255)
                .unwrap()
                .read(Disabled, retained),
            Some(true),
        );
        assert_eq!(
            ModifierBitAddress::new(256)
                .unwrap()
                .read(Disabled, retained),
            None,
        );
        assert_eq!(
            ModifierBitAddress::new(255)
                .unwrap()
                .read(Enabled, retained),
            None,
        );
        assert!(ModifierBitAddress::new(383).is_some());
        assert!(ModifierBitAddress::new(384).is_none());
        assert!(ModifierBitAddress::new(usize::MAX).is_none());
    }
}

/// A demo tick is a position in the file, not a GameTime_t. Accept only the
/// server clock carried by this exact update; never extrapolate a stale NetTick.
/// Unlike match time, ability deadlines are not relative to game start.
pub(super) fn server_time(
    tick: i32,
    net_source_tick: Option<i32>,
    net_tick: Option<u32>,
    interval: f32,
    rules: Option<(f32, i32, Option<i32>)>,
) -> Option<f32> {
    if net_source_tick != Some(tick) || !interval.is_finite() || interval <= 0. {
        return None;
    }
    let raw = i32::try_from(net_tick?).ok()?;
    let now = match rules {
        Some((_, _, Some(start))) if (1..=raw).contains(&start) => start,
        Some((_, _, Some(_))) => return None,
        // A post-pause deadline may have been rebased by the server. Keep
        // the absolute clock distinct from the elapsed match clock.
        _ => raw,
    };
    let seconds = now as f32 * interval;
    seconds.is_finite().then_some(seconds)
}

pub(in crate::ingest) fn player_state(
    controller: &Entity,
    pawn: &Entity,
    now: Option<f32>,
    world: WorldOrigin,
) -> Option<Player> {
    let team = u8::try_from(unsigned(controller, TEAM)?).ok()?;
    let hero = unsigned(controller, HERO)?;
    if !matches!(team, 2 | 3) || hero == 0 {
        return None;
    }
    let slot = lobby_slot(controller).filter(|slot| (1..=12).contains(slot))? as u8;
    let lane = signed(controller, ASSIGNED_LANE)
        .filter(|&l| l > 0)
        .or_else(|| signed(controller, ORIGINAL_LANE).filter(|&l| l > 0))
        .and_then(|l| u8::try_from(l).ok())
        .unwrap_or(0);
    let position = world.position(pawn)?;
    let velocity = pawn_velocity(pawn);
    let [pitch, yaw] = pawn_angles(pawn, CAMERA_ANGLES, EYE_ANGLES);
    let eye_angles = pawn_angles(pawn, EYE_ANGLES, CAMERA_ANGLES);
    let body_yaw = body_heading(pawn).unwrap_or(eye_angles[1]);
    let name = controller
        .get_value::<Box<[u8]>>(&NAME)
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .trim_end_matches('\0')
                .to_owned()
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Player {slot}"));
    let hp = signed(controller, GLOBAL_HP)
        .or_else(|| signed(pawn, HP))
        .unwrap_or(0);
    let max_hp = signed(controller, GLOBAL_MAX_HP)
        .or_else(|| signed(pawn, MAX_HP))
        .unwrap_or(100);
    let life_state = unsigned(pawn, LIFE_STATE).unwrap_or(if hp > 0 { 0 } else { 2 });
    let alive = life_state == 0 && hp > 0;
    let ent_flags = unsigned(pawn, FLAGS);
    let ground_ent = unsigned(pawn, GROUND_ENTITY);
    let on_ground = ent_flags
        .map(|f| (f & 1) != 0)
        .unwrap_or_else(|| ground_ent.is_none_or(|h| h != 0x00ff_ffff && h != u32::MAX));
    let ducked =
        pawn.get_value::<bool>(&DUCKED).unwrap_or(false) || ent_flags.is_some_and(|f| (f & 2) != 0);
    let sliding = modifier_bit(pawn, 71) || modifier_bit(pawn, 72);
    let wall_sliding = modifier_bit(pawn, 73);
    let ground_dashing = modifier_bit(pawn, 42);
    let air_dashing = modifier_bit(pawn, 47);
    let zipline_boosted = modifier_bit(pawn, 90);
    let ziplining = modifier_bit(pawn, 89) || zipline_boosted;
    let sprinting = modifier_bit(pawn, 39);
    let melee = modifier_bit(pawn, 308);
    let stunned = modifier_bit(pawn, 20) || modifier_bit(pawn, 153) || modifier_bit(pawn, 205);
    let channeling = unsigned(pawn, CHANNELLING_ABILITY)
        .and_then(entity_index)
        .is_some();
    let casting = modifier_bit(pawn, 65)
        || unsigned(pawn, CAST_DELAYING_ABILITY)
            .and_then(entity_index)
            .is_some();
    let in_combat = pawn
        .get_value::<f32>(&IN_COMBAT_END)
        .is_some_and(|end| end.is_finite() && now.is_some_and(|t| end > t - 0.5));
    let ult_trained = controller.get_value::<bool>(&ULT_TRAINED).unwrap_or(false);
    let ult_ready = ult_trained
        && controller
            .get_value::<f32>(&ULT_CD_END)
            .is_some_and(|end| end.is_finite() && now.is_some_and(|t| end <= t));
    let respawn_secs = if alive {
        None
    } else {
        controller
            .get_value::<f32>(&RESPAWN_TIME)
            .filter(|t| t.is_finite() && *t > 0.0)
            .and_then(|end| now.map(|t| (end - t).max(0.0)))
    };

    let hidden = effects_nodraw(pawn);
    let scale = scene_scale(pawn).unwrap_or(1.0);

    Some(Player {
        slot,
        controller_index: controller.index(),
        pawn_index: pawn.index(),
        pawn_handle: None,
        pawn_serial: None,
        scene_model: None,
        hero,
        team,
        lane,
        name,
        position,
        velocity,
        pitch,
        yaw,
        eye_angles,
        body_yaw,
        hp,
        max_hp,
        respawn_secs,
        hidden,
        scale,
        model_override: None,
        animation: Default::default(),
        pose_recipe: None,
        soul_bag: None,
        flags: PlayerFlags {
            alive,
            on_ground,
            ducked,
            sliding,
            wall_sliding,
            ground_dashing,
            air_dashing,
            ziplining,
            zipline_boosted,
            sprinting,
            melee,
            stunned,
            casting,
            channeling,
            in_combat,
            ult_ready,
            ult_active: false, // Filled from the currently bound slot, never from readiness.
        },
    })
}

#[test]
fn world_cell_requires_a_complete_symmetric_zero_anchor() {
    let cells = [Some(32); 3];
    let offsets = [Some(0.0); 3];
    assert_eq!(WorldOrigin::default().0, 32768.0);
    for cell in [32, 48, 64] {
        let world = WorldOrigin::from_cells([Some(cell); 3], offsets).unwrap();
        assert_eq!(world.0, f32::from(cell) * 512.0);
    }
    assert!(WorldOrigin::from_cells([Some(0); 3], offsets).is_none());
    for axis in 0..3 {
        let mut bad_cells = cells;
        bad_cells[axis] = None;
        assert!(WorldOrigin::from_cells(bad_cells, offsets).is_none());
        bad_cells[axis] = Some(64);
        assert!(WorldOrigin::from_cells(bad_cells, offsets).is_none());
        for value in [None, Some(0.01), Some(f32::NAN)] {
            let mut bad_offsets = offsets;
            bad_offsets[axis] = value;
            assert!(WorldOrigin::from_cells(cells, bad_offsets).is_none());
        }
    }
}

#[test]
fn deadlines_use_the_current_net_tick_only_and_freeze_during_pause() {
    let now =
        |source, step, pause| server_time(3698, source, Some(10501), step, Some((100., 0, pause)));
    assert_eq!(now(Some(3698), 1. / 64., None), Some(10501. / 64.));
    assert_eq!(now(Some(3698), 1. / 64., Some(10400)), Some(162.5));
    assert_eq!(now(Some(3698), 1. / 64., Some(10502)), None);
    assert_eq!(now(Some(3697), 1. / 64., None), None);
    assert_eq!(now(None, 1. / 64., None), None);
    assert_eq!(now(Some(3698), f32::NAN, None), None);
}

#[test]
fn real_demo_decodes_positive_respawn_countdown_on_hero_deaths() {
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };

    let Some(demo_raw) = std::env::var_os("DM_DEMO_FILE") else {
        eprintln!("SKIP respawn demo test: set DM_DEMO_FILE to a local Deadlock .dem replay");
        return;
    };
    let demo = Path::new(&demo_raw);
    if !demo.is_file() {
        eprintln!("SKIP respawn demo test: missing {}", demo.display());
        return;
    }

    #[derive(Default)]
    struct Stats {
        dead_total: usize,
        dead_with_positive_timer: usize,
        alive_with_timer: usize,
        max_respawn: f32,
        samples: Vec<(i32, u8, u32, Option<f32>)>,
        countdown_observed: bool,
        last_by_slot: [Option<(i32, f32)>; 12],
    }

    let stats = Arc::new(Mutex::new(Stats::default()));
    let collector = Arc::clone(&stats);

    super::demo_window::scan_demo(demo, 50_000, move |frame| {
        let mut s = collector.lock().unwrap();
        for p in &frame.players {
            let slot_idx = usize::from(p.slot.saturating_sub(1));
            if p.alive() {
                if p.respawn_secs.is_some() {
                    s.alive_with_timer += 1;
                }
                if slot_idx < 12 {
                    s.last_by_slot[slot_idx] = None;
                }
                continue;
            }
            s.dead_total += 1;
            if let Some(secs) = p.respawn_secs {
                assert!(
                    secs.is_finite() && secs >= 0.0 && secs <= 180.0,
                    "out-of-range respawn_secs={secs} at t{} slot {}",
                    frame.tick,
                    p.slot
                );
                if secs > 0.0 {
                    s.dead_with_positive_timer += 1;
                    s.max_respawn = s.max_respawn.max(secs);
                    if s.samples.len() < 12 {
                        s.samples.push((frame.tick, p.slot, p.hero, Some(secs)));
                    }
                    if slot_idx < 12 {
                        if let Some((prev_tick, prev_secs)) = s.last_by_slot[slot_idx] {
                            if frame.tick > prev_tick && secs < prev_secs {
                                s.countdown_observed = true;
                            }
                        }
                        s.last_by_slot[slot_idx] = Some((frame.tick, secs));
                    }
                }
            }
        }
        // Stop early once we have plenty of confirmed countdown samples.
        !(s.dead_with_positive_timer >= 60 && s.countdown_observed)
    })
    .expect("scan 151564134.dem for respawn timers");

    let s = stats.lock().unwrap();
    eprintln!(
        "respawn_secs on 151564134.dem: dead_total={}, positive={}, \
         max={:.2}s, countdown={}, samples={:?}",
        s.dead_total, s.dead_with_positive_timer, s.max_respawn, s.countdown_observed, s.samples
    );
    assert_eq!(s.alive_with_timer, 0, "alive players must have respawn_secs=None");
    assert!(s.dead_total > 0, "expected dead player samples in 151564134.dem");
    assert!(
        s.dead_with_positive_timer > 0,
        "expected respawn_secs > 0 for dead players in 151564134.dem (dead_total={})",
        s.dead_total
    );
    assert!(
        s.countdown_observed,
        "expected respawn_secs to count down across ticks for a dead player"
    );
}
