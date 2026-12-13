use crate::match_state::{ObjectiveKind, Player, PlayerFlags};
use haste::{
    entities::{Entity, fkey_from_path},
    fieldvalue::FieldValue,
    fxhash,
};

pub(in crate::ingest) const CONTROLLER: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");
pub(in crate::ingest) const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");
const WORLD: u64 = fxhash::hash_bytes(b"CWorld");
const CELL_WIDTH: f32 = 512.0;
const NPC_GUARDIAN: u64 = fxhash::hash_bytes(b"CNPC_TrooperBoss");
const NPC_BARRACK_BOSS: u64 = fxhash::hash_bytes(b"CNPC_BarrackBoss");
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
const NAME: u64 = fkey_from_path(&["m_iszPlayerName"]);
pub(in crate::ingest) const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
pub(in crate::ingest) const HANDLE: u64 = fkey_from_path(&["m_hHeroPawn"]);
const GLOBAL_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealth"]);
const GLOBAL_MAX_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealthMax"]);
const ULT_TRAINED: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_bUltimateTrained"]);
const ULT_CD_END: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_flUltimateCooldownEnd"]);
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
const PRED_MASK_BASE: u64 = fkey_from_path(&["m_pModifierProp", "m_bvEnabledPredictedStateMask"]);
const ENABLED_MASK_BASE: u64 = fkey_from_path(&["m_pModifierProp", "m_bvEnabledStateMask"]);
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

pub(super) fn boss_phase(entity: &Entity) -> u8 {
    unsigned_u64(entity, BOSS_PHASE).unwrap_or(0) as u8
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
    let word = bit / 32;
    let mask = 1_u32 << (bit % 32);
    if word >= 12 {
        return false;
    }
    let idx_hash = fxhash::add_u64_to_hash(0, word as u64);
    let pred_val = unsigned(pawn, fxhash::add_u64_to_hash(PRED_MASK_BASE, idx_hash)).unwrap_or(0);
    let enabled_val =
        unsigned(pawn, fxhash::add_u64_to_hash(ENABLED_MASK_BASE, idx_hash)).unwrap_or(0);
    ((pred_val | enabled_val) & mask) != 0
}

pub(in crate::ingest) fn player_state(
    controller: &Entity,
    pawn: &Entity,
    tick: i32,
    world: WorldOrigin,
) -> Option<Player> {
    let team = u8::try_from(unsigned(controller, TEAM)?).ok()?;
    let hero = unsigned(controller, HERO)?;
    if !matches!(team, 2 | 3) || hero == 0 {
        return None;
    }
    let slot = lobby_slot(controller).filter(|slot| (1..=12).contains(slot))? as u8;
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
    let ult_active = modifier_bit(pawn, 128)
        || modifier_bit(pawn, 222)
        || modifier_bit(pawn, 227)
        || modifier_bit(pawn, 275);
    let in_combat = pawn
        .get_value::<f32>(&IN_COMBAT_END)
        .is_some_and(|end| end > (tick as f32 / 64.0) - 0.5);
    let ult_trained = controller.get_value::<bool>(&ULT_TRAINED).unwrap_or(false);
    let ult_cd_end = controller.get_value::<f32>(&ULT_CD_END).unwrap_or(0.);
    let ult_ready = ult_trained && ult_cd_end <= (tick as f32 / 64.0);

    let hidden = effects_nodraw(pawn);
    let scale = scene_scale(pawn).unwrap_or(1.0);

    Some(Player {
        slot,
        controller_index: controller.index(),
        pawn_index: pawn.index(),
        hero,
        team,
        name,
        position,
        velocity,
        pitch,
        yaw,
        eye_angles,
        body_yaw,
        hp,
        max_hp,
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
            ult_active,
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
