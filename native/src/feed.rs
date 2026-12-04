use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use haste::bitreader::BitReader;
use haste::broadcast::{BroadcastFile, BroadcastHttp};
use haste::entities::{DeltaHeader, Entity, fkey_from_path};
use haste::fieldvalue::FieldValue;
use haste::fxhash;
use haste::parser::{Context, Parser, Visitor};
use haste::valveprotos::common::{CMsgQAngle, CMsgVector};
use haste::valveprotos::deadlock::{CCitadelUserMessageDamage, CCitadelUserMsgHeroKilled};
use prost::Message as _;
use serde::Deserialize;

const API: &str = "https://api.deadlock-api.com/v1/matches";
const CONTROLLER: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");
const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");
const NPC_GUARDIAN: u64 = fxhash::hash_bytes(b"CNPC_TrooperBoss");
const NPC_WALKER: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier2");
const NPC_PATRON: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3");
const NPC_PATRON_CORE: u64 = fxhash::hash_bytes(b"CNPC_Boss_Tier3Core");
const NPC_MIDBOSS: u64 = fxhash::hash_bytes(b"CNPC_MidBoss");
const PICKUP_IDOL: u64 = fxhash::hash_bytes(b"CCitadelItemPickupIdol");

const SLOT: u64 = fkey_from_path(&["m_unLobbyPlayerSlot"]);
const NAME: u64 = fkey_from_path(&["m_iszPlayerName"]);
const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
const HANDLE: u64 = fkey_from_path(&["m_hHeroPawn"]);
const GLOBAL_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealth"]);
const GLOBAL_MAX_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealthMax"]);
const ULT_TRAINED: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_bUltimateTrained"]);
const ULT_CD_END: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_flUltimateCooldownEnd"]);
const HP: u64 = fkey_from_path(&["m_iHealth"]);
const MAX_HP: u64 = fkey_from_path(&["m_iMaxHealth"]);
const CAMERA_ANGLES: u64 = fkey_from_path(&["m_angClientCamera"]);
const EYE_ANGLES: u64 = fkey_from_path(&["m_angEyeAngles"]);
const BODY_ROTATION: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_angRotation"]);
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
const PRED_MASK_BASE: u64 =
    fkey_from_path(&["m_pModifierProp", "m_bvEnabledPredictedStateMask"]);
const ENABLED_MASK_BASE: u64 =
    fkey_from_path(&["m_pModifierProp", "m_bvEnabledStateMask"]);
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
const DAMAGE_MSG: u32 = 300;
const HERO_KILLED_MSG: u32 = 319;
const MELEE_HIT_MSG: u32 = 355;
const IMPORTANT_ABILITY_USED: u32 = 365;
const FIRE_BULLETS: u32 = 450;
const SAMPLE_INTERVAL: i32 = 1;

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
    pub hero: u32,
    pub team: u8,
    pub name: String,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub eye_angles: [f32; 2],
    pub body_yaw: f32,
    pub hp: i32,
    pub max_hp: i32,
    pub flags: PlayerFlags,
}

impl Player {
    pub fn alive(&self) -> bool {
        self.hp > 0 && self.flags.alive
    }

    pub fn same_player(&self, other: &Self) -> bool {
        self.slot == other.slot && self.hero == other.hero && self.team == other.team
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
    Urn,
}

#[derive(Clone, Copy, Debug)]
pub struct Objective {
    pub entity_index: i32,
    pub kind: ObjectiveKind,
    pub team: u8,
    pub position: [f32; 3],
    pub hp: i32,
    pub max_hp: i32,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub tick: i32,
    pub players: Vec<Player>,
    pub effects: Vec<Effect>,
    pub objectives: Vec<Objective>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Status(String),
    Frame(Frame),
}

// Keep the subset needed by the preview from Valve's CMsgFireBullets.
#[derive(prost::Message)]
struct FireBullets {
    #[prost(message, optional, tag = "1")]
    origin: Option<CMsgVector>,
    #[prost(message, optional, tag = "2")]
    angles: Option<CMsgQAngle>,
    #[prost(int32, optional, tag = "5")]
    shooter: Option<i32>,
    #[prost(bool, optional, tag = "10")]
    fired_from_gun: Option<bool>,
    #[prost(float, optional, tag = "18")]
    max_range: Option<f32>,
    #[prost(bool, tag = "25")]
    ability_as_bullet: bool,
    #[prost(message, optional, tag = "30")]
    target: Option<CMsgVector>,
}

#[derive(prost::Message)]
struct ImportantAbilityUsed {
    #[prost(uint32, optional, tag = "1")]
    player: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    caster: Option<u32>,
    #[prost(string, optional, tag = "3")]
    ability_name: Option<String>,
}

#[derive(prost::Message)]
struct MeleeHitMsg {
    #[prost(int32, optional, tag = "1", default = "-1")]
    hit_entindex: Option<i32>,
}

enum FrameSink {
    Channel {
        tx: SyncSender<Message>,
        stop: Arc<AtomicBool>,
    },
    Collect(Arc<std::sync::Mutex<Vec<Frame>>>),
}

impl FrameSink {
    fn stopped(&self) -> bool {
        match self {
            Self::Channel { stop, .. } => stop.load(Ordering::Relaxed),
            Self::Collect(_) => false,
        }
    }

    fn push(&mut self, frame: Frame) -> bool {
        match self {
            Self::Channel { tx, stop } => send(tx, stop, Message::Frame(frame)),
            Self::Collect(frames) => {
                frames.lock().unwrap().push(frame);
                true
            }
        }
    }
}

struct LiveVisitor {
    sink: FrameSink,
    controllers: BTreeSet<i32>,
    objectives: BTreeMap<i32, ObjectiveKind>,
    pawn_slots: HashMap<i32, (u8, u8)>,
    effects: Vec<Effect>,
    last_tick: Option<i32>,
}

fn classify_objective(entity: &Entity) -> Option<ObjectiveKind> {
    if entity.serializer_name_heq(NPC_GUARDIAN) {
        Some(ObjectiveKind::Guardian)
    } else if entity.serializer_name_heq(NPC_WALKER) {
        Some(ObjectiveKind::Walker)
    } else if entity.serializer_name_heq(NPC_PATRON) || entity.serializer_name_heq(NPC_PATRON_CORE) {
        Some(ObjectiveKind::Patron)
    } else if entity.serializer_name_heq(NPC_MIDBOSS) {
        Some(ObjectiveKind::MidBoss)
    } else if entity.serializer_name_heq(PICKUP_IDOL) {
        Some(ObjectiveKind::Urn)
    } else {
        None
    }
}

impl Visitor for LiveVisitor {
    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            let idx = entity.index();
            if entity.serializer_name_heq(CONTROLLER) {
                if delta == DeltaHeader::DELETE {
                    self.controllers.remove(&idx);
                } else {
                    self.controllers.insert(idx);
                }
            } else if let Some(kind) = classify_objective(entity) {
                if delta == DeltaHeader::DELETE {
                    self.objectives.remove(&idx);
                } else {
                    self.objectives.insert(idx, kind);
                }
            }
        }
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        let tick = ctx.tick();
        let effect = match kind {
            FIRE_BULLETS => shot_effect(tick, data, &self.pawn_slots),
            IMPORTANT_ABILITY_USED => ability_effect(ctx, tick, data, &self.pawn_slots),
            DAMAGE_MSG => damage_effect(tick, data, &self.pawn_slots),
            HERO_KILLED_MSG => kill_effect(ctx, tick, data, &self.pawn_slots),
            MELEE_HIT_MSG => melee_effect(ctx, tick, data, &self.pawn_slots),
            _ => None,
        };
        if let Some(effect) = effect {
            self.effects.push(effect);
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if tick <= 0
            || self
                .last_tick
                .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return Ok(());
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        if self.sink.stopped() {
            bail!("Live input stopped");
        }

        self.pawn_slots.clear();
        let mut players = Vec::with_capacity(12);
        for &index in &self.controllers {
            let Some(controller) = entities.get(&index) else {
                continue;
            };
            if !controller.serializer_name_heq(CONTROLLER) {
                continue;
            }
            let Some(pawn_idx) = unsigned(controller, HANDLE).and_then(entity_index) else {
                continue;
            };
            let Some(pawn) = entities
                .get(&pawn_idx)
                .filter(|entity| entity.serializer_name_heq(PAWN))
            else {
                continue;
            };
            if let Some(player) = player_state(controller, pawn, tick) {
                self.pawn_slots.insert(pawn_idx, (player.slot, player.team));
                players.push(player);
            }
        }
        if !players.is_empty() {
            players.sort_unstable_by_key(|player| player.slot);
            self.last_tick = Some(tick);
            let mut objectives = Vec::with_capacity(self.objectives.len());
            for (&idx, &kind) in &self.objectives {
                let Some(entity) = entities.get(&idx) else {
                    continue;
                };
                let Some(position) = pawn_position(entity) else {
                    continue;
                };
                let team = unsigned(entity, TEAM).unwrap_or(0) as u8;
                let hp = signed(entity, HP).unwrap_or(1);
                let max_hp = signed(entity, MAX_HP).unwrap_or(1).max(1);
                if kind != ObjectiveKind::Urn && hp <= 0 {
                    continue;
                }
                objectives.push(Objective {
                    entity_index: idx,
                    kind,
                    team,
                    position,
                    hp,
                    max_hp,
                });
            }
            let frame = Frame {
                tick,
                players,
                effects: std::mem::take(&mut self.effects),
                objectives,
            };
            if !self.sink.push(frame) {
                bail!("Live input stopped");
            }
        } else {
            self.effects.clear();
        }
        Ok(())
    }
}

fn unsigned(entity: &Entity, key: u64) -> Option<u32> {
    entity
        .get_value::<u32>(&key)
        .or_else(|| u32::try_from(entity.get_value::<i32>(&key)?).ok())
        .or_else(|| entity.get_value::<u8>(&key).map(u32::from))
}

fn signed(entity: &Entity, key: u64) -> Option<i32> {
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

fn entity_index(handle: u32) -> Option<i32> {
    (handle != 0x00ff_ffff && handle != u32::MAX).then_some((handle & 0x3fff) as i32)
}

fn pawn_position(pawn: &Entity) -> Option<[f32; 3]> {
    let mut position = [0.0; 3];
    for (axis, coordinate) in position.iter_mut().enumerate() {
        let cell = pawn.get_value::<u16>(&CELLS[axis])?;
        let offset = pawn.get_value::<f32>(&OFFSETS[axis])?;
        // Confirmed by comparing pawn origins with FireBullets origins in match 147950421.
        *coordinate = f32::from(cell) * 512.0 + offset - 32768.0;
    }
    position
        .iter()
        .all(|value| value.is_finite())
        .then_some(position)
}

fn pawn_angles(pawn: &Entity, first: u64, fallback: u64) -> [f32; 2] {
    let read = |key| pawn.get_value::<[f32; 3]>(&key)
        .filter(|values| values[0].is_finite() && values[1].is_finite());
    let [pitch, yaw, _] = read(first).or_else(|| read(fallback)).unwrap_or_default();
    [pitch, yaw]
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

fn modifier_bit(pawn: &Entity, bit: usize) -> bool {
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

fn is_ultimate_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "ultimate", "_ult", "singularity", "lasso", "barrage", "bullet_flurry",
        "last_stand", "superslash", "paradoxical_swap", "guided_arrow",
        "pigeon_assault", "reanimation", "goo_ball", "death_slam", "storm_cloud",
        "telekinesis", "concussive_combustion", "life_exchange", "seismic_impact",
        "laser_beam", "air_drop", "assassinate", "shadow_transformation",
        "killing_blow", "affliction", "frozen_shelter", "darkness", "aftershock",
        "combo", "afterburn",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

fn player_state(controller: &Entity, pawn: &Entity, tick: i32) -> Option<Player> {
    let team = u8::try_from(unsigned(controller, TEAM)?).ok()?;
    let hero = unsigned(controller, HERO)?;
    if !matches!(team, 2 | 3) || hero == 0 {
        return None;
    }
    let slot = lobby_slot(controller).filter(|slot| (1..=12).contains(slot))? as u8;
    let position = pawn_position(pawn)?;
    let velocity = pawn_velocity(pawn);
    let [pitch, yaw] = pawn_angles(pawn, CAMERA_ANGLES, EYE_ANGLES);
    let eye_angles = pawn_angles(pawn, EYE_ANGLES, CAMERA_ANGLES);
    let body_yaw = pawn
        .get_value::<[f32; 3]>(&BODY_ROTATION)
        // The network skeleton's local forward axis is opposite the view yaw basis.
        .map(|rot| (rot[1] + 180.).rem_euclid(360.))
        .filter(|value| value.is_finite())
        .unwrap_or(eye_angles[1]);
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
    let ducked = pawn.get_value::<bool>(&DUCKED).unwrap_or(false)
        || ent_flags.is_some_and(|f| (f & 2) != 0);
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

    Some(Player {
        slot,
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

fn shot_effect(tick: i32, data: &[u8], pawn_slots: &HashMap<i32, (u8, u8)>) -> Option<Effect> {
    let shot = FireBullets::decode(data).ok()?;
    let origin = shot.origin?;
    let angles = shot.angles?;
    let position = [origin.x(), origin.y(), origin.z()];
    let angles = [angles.x(), angles.y()];
    if !position.into_iter().chain(angles).all(f32::is_finite) {
        return None;
    }
    let shooter_idx = shot.shooter.and_then(|s| entity_index(s as u32));
    let (slot, team) = shooter_idx
        .and_then(|idx| pawn_slots.get(&idx).copied())
        .map_or((None, 0), |(s, t)| (Some(s), t));
    // Skip creep/tower tracer spam when we already have hero pawns mapped, so player gunfire stands out.
    if !pawn_slots.is_empty() && slot.is_none() && !shot.ability_as_bullet {
        return None;
    }
    let kind = if shot.ability_as_bullet || shot.fired_from_gun == Some(false) {
        EffectKind::Ability
    } else {
        EffectKind::Shot
    };
    Some(Effect {
        tick,
        kind,
        team,
        slot,
        target_slot: None,
        amount: 0,
        position,
        angles,
        ability_name: None,
        shot: ShotDetails {
            shooter: shooter_idx,
            range: shot.max_range.filter(|range| range.is_finite() && *range > 0.),
            target: shot.target.and_then(|target| {
                let position = [target.x(), target.y(), target.z()];
                position.iter().all(|value| value.is_finite()).then_some(position)
            }),
        },
    })
}

fn ability_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
    let ability = ImportantAbilityUsed::decode(data).ok()?;
    let entities = ctx.entities()?;
    let is_ult = ability
        .ability_name
        .as_deref()
        .is_some_and(is_ultimate_name);
    for handle in [ability.caster, ability.player].into_iter().flatten() {
        if let Some(idx) = entity_index(handle)
            && let Some(pawn) = entities.get(&idx)
            && let Some(position) = pawn_position(pawn)
        {
            let (slot, team) = pawn_slots
                .get(&idx)
                .copied()
                .map_or((None, 0), |(s, t)| (Some(s), t));
            if slot.is_none() {
                continue;
            }
            return Some(Effect {
                tick,
                kind: if is_ult {
                    EffectKind::Ultimate
                } else {
                    EffectKind::Ability
                },
                team,
                slot,
                target_slot: None,
                amount: 0,
                position,
                angles: pawn_angles(pawn, EYE_ANGLES, CAMERA_ANGLES),
                ability_name: ability.ability_name.map(Arc::from),
                shot: ShotDetails::default(),
            });
        }
    }
    None
}

fn damage_effect(tick: i32, data: &[u8], pawn_slots: &HashMap<i32, (u8, u8)>) -> Option<Effect> {
    let dmg = CCitadelUserMessageDamage::decode(data).ok()?;
    let amount = dmg.damage.unwrap_or(0);
    if amount <= 0 {
        return None;
    }
    let victim_idx = dmg.entindex_victim.and_then(|v| entity_index(v as u32));
    let attacker_idx = dmg.entindex_attacker.and_then(|a| entity_index(a as u32));
    let target_slot = victim_idx.and_then(|idx| pawn_slots.get(&idx).map(|&(s, _)| s));
    let (slot, team) = attacker_idx
        .and_then(|idx| pawn_slots.get(&idx).copied())
        .map_or((None, 0), |(s, t)| (Some(s), t));
    if slot.is_none() && target_slot.is_none() {
        return None;
    }
    let origin = dmg.origin?;
    let position = [origin.x(), origin.y(), origin.z()];
    if !position.iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Effect {
        tick,
        kind: EffectKind::Hit,
        team,
        slot,
        target_slot,
        amount,
        position,
        angles: [0., 0.],
        ability_name: None,
        shot: ShotDetails::default(),
    })
}

fn kill_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
    let killed = CCitadelUserMsgHeroKilled::decode(data).ok()?;
    let victim_idx = killed.entindex_victim.and_then(|v| entity_index(v as u32))?;
    let attacker_idx = killed.entindex_attacker.and_then(|a| entity_index(a as u32));
    let entities = ctx.entities()?;
    let pawn = entities.get(&victim_idx)?;
    let position = pawn_position(pawn)?;
    let target_slot = pawn_slots.get(&victim_idx).map(|&(s, _)| s);
    let (slot, team) = attacker_idx
        .and_then(|idx| pawn_slots.get(&idx).copied())
        .map_or((None, 0), |(s, t)| (Some(s), t));
    Some(Effect {
        tick,
        kind: EffectKind::Kill,
        team,
        slot,
        target_slot,
        amount: 0,
        position,
        angles: [0., 0.],
        ability_name: None,
        shot: ShotDetails::default(),
    })
}

fn melee_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
    let hit = MeleeHitMsg::decode(data).ok()?;
    let victim_idx = hit.hit_entindex.and_then(|v| entity_index(v as u32))?;
    let entities = ctx.entities()?;
    let pawn = entities.get(&victim_idx)?;
    let position = pawn_position(pawn)?;
    let (target_slot, team) = pawn_slots
        .get(&victim_idx)
        .copied()
        .map_or((None, 0), |(s, t)| (Some(s), t));
    Some(Effect {
        tick,
        kind: EffectKind::Melee,
        team,
        slot: None,
        target_slot,
        amount: 0,
        position,
        angles: [0., 0.],
        ability_name: None,
        shot: ShotDetails::default(),
    })
}

fn send(tx: &SyncSender<Message>, stop: &AtomicBool, mut message: Message) -> bool {
    while !stop.load(Ordering::Relaxed) {
        match tx.try_send(message) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(pending)) => message = pending,
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

#[derive(Deserialize)]
struct MatchUrl {
    match_id: Option<u64>,
    broadcast_url: String,
}

async fn match_url(client: &reqwest::Client, match_id: u64) -> Result<String> {
    if let Ok(resp) = client.get(format!("{API}/live/urls")).send().await {
        if let Ok(matches) = resp.json::<Vec<MatchUrl>>().await {
            if let Some(entry) = matches
                .into_iter()
                .find(|entry| entry.match_id == Some(match_id))
            {
                return Ok(entry.broadcast_url.trim_end_matches('/').to_owned());
            }
        }
    }
    let response: MatchUrl = client
        .get(format!("{API}/{match_id}/live/url"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(response.broadcast_url.trim_end_matches('/').to_owned())
}

pub fn run_live(match_id: u64, tx: SyncSender<Message>, stop: Arc<AtomicBool>) -> Result<()> {
    if !send(
        &tx,
        &stop,
        Message::Status(format!("Finding match {match_id}…")),
    ) {
        return Ok(());
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .build()?;
            let url = match_url(&client, match_id)
                .await
                .context("Resolving the broadcast URL")?;
            let mut last_error = None;
            let mut stream = None;
            for attempt in 0..5 {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if attempt != 0 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                match BroadcastHttp::start_streaming(client.clone(), url.clone()).await {
                    Ok(broadcast) => {
                        stream = Some(broadcast);
                        break;
                    }
                    Err(error) => {
                        last_error = Some(error);
                        if attempt == 0
                            && !send(
                                &tx,
                                &stop,
                                Message::Status("Waiting for broadcast relay…".into()),
                            )
                        {
                            return Ok(());
                        }
                    }
                }
            }
            let stream = stream.ok_or_else(|| {
                anyhow::anyhow!("Broadcast relay unavailable: {}", last_error.unwrap())
            })?;
            if !send(
                &tx,
                &stop,
                Message::Status(format!("Match {match_id} · receiving broadcast")),
            ) {
                return Ok(());
            }
            let visitor = LiveVisitor {
                sink: FrameSink::Channel {
                    tx: tx.clone(),
                    stop: stop.clone(),
                },
                controllers: BTreeSet::new(),
                objectives: BTreeMap::new(),
                pawn_slots: HashMap::new(),
                effects: Vec::new(),
                last_tick: None,
            };
            let mut parser = Parser::from_stream_with_visitor(stream, visitor)?;
            while !stop.load(Ordering::Relaxed) {
                let packet = parser.demo_stream_mut().next_packet().await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match packet {
                    Some(Ok(_)) => {
                        if let Err(error) = parser.run_to_end() {
                            if stop.load(Ordering::Relaxed)
                                || error.to_string() == "Live input stopped"
                            {
                                break;
                            }
                            if !send(
                                &tx,
                                &stop,
                                Message::Status("Reading player state through Deadlock API".into()),
                            ) {
                                break;
                            }
                            drop(parser);
                            return run_compatible(&client, &url, tx, stop).await;
                        }
                    }
                    Some(Err(error)) => return Err(error).context("Reading broadcast fragment"),
                    None => break,
                }
            }
            Ok(())
        })
}

const CONTROLLER_QUERY: &str = r#"
    SELECT tick, entity_index, delta_type, "m_hHeroPawn" AS pawn,
        "m_PlayerDataGlobal__m_nHeroID" AS hero, "m_unLobbyPlayerSlot" AS slot,
        "m_iTeamNum" AS team, "m_iszPlayerName" AS name,
        "m_PlayerDataGlobal__m_iHealthMax" AS max_hp
    FROM CCitadelPlayerController
"#;

const PAWN_QUERY: &str = r#"
    SELECT tick, entity_index, delta_type,
        "CBodyComponent__m_cellX" AS cx, "CBodyComponent__m_cellY" AS cy, "CBodyComponent__m_cellZ" AS cz,
        "CBodyComponent__m_vecX" AS ox, "CBodyComponent__m_vecY" AS oy, "CBodyComponent__m_vecZ" AS oz,
        "m_angEyeAngles__x" AS pitch, "m_angEyeAngles__y" AS yaw,
        "m_angClientCamera__x" AS camera_pitch, "m_angClientCamera__y" AS camera_yaw,
        "m_iHealth" AS hp, "m_iMaxHealth" AS max_hp
    FROM CCitadelPlayerPawn
"#;

#[derive(Deserialize)]
struct ControllerRow {
    tick: i32,
    entity_index: i32,
    delta_type: String,
    pawn: Option<u32>,
    hero: Option<u32>,
    slot: Option<serde_json::Value>,
    team: Option<u8>,
    name: Option<String>,
    max_hp: Option<i32>,
}

impl ControllerRow {
    fn slot(&self) -> Option<u8> {
        let value = self.slot.as_ref();
        let as_number = value
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok());
        let as_hex = value
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                value
                    .get(2..)
                    .is_some_and(|tail| tail.bytes().all(|byte| byte == b'0'))
            })
            .and_then(|value| value.get(..2))
            .and_then(|head| u8::from_str_radix(head, 16).ok());
        as_number.or(as_hex).filter(|slot| (1..=12).contains(slot))
    }

    fn merge(&mut self, update: Self) {
        self.pawn = update.pawn.or(self.pawn);
        self.hero = update.hero.or(self.hero);
        self.slot = update.slot.or(self.slot.take());
        self.team = update.team.or(self.team);
        self.name = update.name.or(self.name.take());
        self.max_hp = update.max_hp.or(self.max_hp);
    }
}

#[derive(Deserialize)]
struct PawnRow {
    tick: i32,
    entity_index: i32,
    delta_type: String,
    cx: Option<u16>,
    cy: Option<u16>,
    cz: Option<u16>,
    ox: Option<f32>,
    oy: Option<f32>,
    oz: Option<f32>,
    pitch: Option<f32>,
    yaw: Option<f32>,
    camera_pitch: Option<f32>,
    camera_yaw: Option<f32>,
    hp: Option<i32>,
    max_hp: Option<i32>,
}

#[derive(Default)]
struct PawnSnapshot {
    cells: [Option<u16>; 3],
    offsets: [Option<f32>; 3],
    angles: [Option<f32>; 2],
    eye_angles: [Option<f32>; 2],
    hp: i32,
    max_hp: i32,
}

impl PawnSnapshot {
    fn update(&mut self, row: PawnRow) {
        for (old, value) in self.cells.iter_mut().zip([row.cx, row.cy, row.cz]) {
            *old = value.or(*old);
        }
        for (old, value) in self.offsets.iter_mut().zip([row.ox, row.oy, row.oz]) {
            *old = value.or(*old);
        }
        self.angles = [
            row.camera_pitch.or(row.pitch).or(self.angles[0]),
            row.camera_yaw.or(row.yaw).or(self.angles[1]),
        ];
        self.eye_angles = [row.pitch.or(self.eye_angles[0]), row.yaw.or(self.eye_angles[1])];
        self.hp = row.hp.unwrap_or(self.hp);
        self.max_hp = row.max_hp.unwrap_or(self.max_hp);
    }

    fn position(&self) -> Option<[f32; 3]> {
        let mut position = [0.0; 3];
        for (axis, coordinate) in position.iter_mut().enumerate() {
            *coordinate = f32::from(self.cells[axis]?) * 512.0 + self.offsets[axis]? - 32768.0;
        }
        position
            .iter()
            .all(|value| value.is_finite())
            .then_some(position)
    }

    fn angles(&self) -> [f32; 2] {
        self.angles.map(|angle| angle.unwrap_or_default())
    }

    fn eye_angles(&self) -> [f32; 2] {
        std::array::from_fn(|axis| self.eye_angles[axis].or(self.angles[axis]).unwrap_or_default())
    }
}

enum CompatEffect {
    Point(Effect),
    Player(i32, Option<String>),
}

enum CompatUpdate {
    Controllers(Vec<ControllerRow>),
    Pawns(Vec<PawnRow>),
    Effects(Vec<(i32, CompatEffect)>),
    Ended(&'static str, Result<()>),
}

async fn stream_compat<T: serde::de::DeserializeOwned>(
    client: reqwest::Client,
    url: String,
    query: &'static str,
    tx: tokio::sync::mpsc::Sender<CompatUpdate>,
    make_batch: impl Fn(Vec<T>) -> CompatUpdate,
) -> Result<()> {
    let mut response = client
        .get(format!("{API}/demo/live/query"))
        .query(&[("broadcast_url", url.as_str()), ("query", query)])
        .timeout(Duration::from_secs(60 * 60))
        .header("Accept", "text/event-stream")
        .send()
        .await?
        .error_for_status()?;
    let mut pending = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        pending.extend_from_slice(&bytes);
        let Some(end) = pending.iter().rposition(|&byte| byte == b'\n') else {
            continue;
        };
        let mut batch = Vec::new();
        for line in pending[..end].split(|&byte| byte == b'\n') {
            let Some(data) = line.strip_prefix(b"data:") else {
                continue;
            };
            if let Ok(row) = serde_json::from_slice::<T>(data) {
                batch.push(row);
            } else if let Ok(detail) = serde_json::from_slice::<serde_json::Value>(data) {
                if let Some(error) = detail.get("error").and_then(serde_json::Value::as_str) {
                    bail!("{error}");
                }
            }
        }
        pending.drain(..=end);
        if !batch.is_empty() && tx.send(make_batch(batch)).await.is_err() {
            break;
        }
    }
    Ok(())
}

fn raw_effects(mut fragment: &[u8]) -> Result<Vec<(i32, CompatEffect)>> {
    let mut effects = Vec::new();
    let mut packet_buf = Vec::new();
    while !fragment.is_empty() {
        let header = fragment.get(..10).context("Truncated broadcast command")?;
        let tick = i32::from_le_bytes(header[1..5].try_into()?);
        let size = u32::from_le_bytes(header[6..10].try_into()?) as usize;
        fragment = &fragment[10..];
        let packet = fragment.get(..size).context("Truncated broadcast packet")?;
        fragment = &fragment[size..];
        if !matches!(header[0], 7 | 8) {
            continue;
        }
        let mut bits = BitReader::new(packet);
        while bits.num_bits_left() > 8 {
            let kind = bits.read_ubitvar();
            let length = bits.read_uvarint32() as usize;
            if length > bits.num_bits_left() / 8 {
                break;
            }
            packet_buf.resize(length, 0);
            bits.read_bytes(&mut packet_buf);
            let effect = match kind {
                FIRE_BULLETS => shot_effect(tick, &packet_buf, &HashMap::new()).map(CompatEffect::Point),
                IMPORTANT_ABILITY_USED => ImportantAbilityUsed::decode(packet_buf.as_slice())
                    .ok()
                    .and_then(|ability| {
                        ability
                            .caster
                            .and_then(entity_index)
                            .or_else(|| ability.player.and_then(entity_index))
                            .map(|idx| (idx, ability.ability_name))
                    })
                    .map(|(idx, name)| CompatEffect::Player(idx, name)),
                _ => None,
            };
            if let Some(effect) = effect {
                effects.push((tick, effect));
            }
        }
        bits.is_overflowed()?;
    }
    Ok(effects)
}

async fn stream_effects(
    client: reqwest::Client,
    url: String,
    tx: tokio::sync::mpsc::Sender<CompatUpdate>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    #[derive(Deserialize)]
    struct RelaySync {
        fragment: i32,
    }
    let sync: RelaySync = client
        .get(format!("{url}/sync"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut fragment = sync.fragment;
    let mut missing_since = None;
    while !stop.load(Ordering::Relaxed) {
        let response = client.get(format!("{url}/{fragment}/delta")).send().await?;
        if matches!(response.status().as_u16(), 404 | 405) {
            if missing_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
            continue;
        }
        missing_since = None;
        let effects = raw_effects(&response.error_for_status()?.bytes().await?)?;
        if !effects.is_empty() && tx.send(CompatUpdate::Effects(effects)).await.is_err() {
            break;
        }
        fragment += 1;
    }
    Ok(())
}

#[derive(Default)]
struct CompatState {
    controllers: HashMap<i32, ControllerRow>,
    pawns: HashMap<i32, PawnSnapshot>,
    effects: BTreeMap<i32, Vec<CompatEffect>>,
    last_frame: Option<i32>,
}

impl CompatState {
    fn apply_controller(&mut self, row: ControllerRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.controllers.remove(&row.entity_index);
        } else if let Some(previous) = self.controllers.get_mut(&row.entity_index) {
            previous.merge(row);
        } else {
            self.controllers.insert(row.entity_index, row);
        }
    }

    fn apply_pawn(&mut self, row: PawnRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.pawns.remove(&row.entity_index);
        } else {
            self.pawns.entry(row.entity_index).or_default().update(row);
        }
    }

    fn frame(&mut self, tick: i32) -> Option<Frame> {
        if self
            .last_frame
            .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return None;
        }
        let mut players: Vec<_> = self
            .controllers
            .values()
            .filter_map(|controller| {
                let hero = controller.hero.filter(|&hero| hero != 0)?;
                let team = controller.team.filter(|team| matches!(team, 2 | 3))?;
                let slot = controller.slot()?;
                let pawn = self.pawns.get(&entity_index(controller.pawn?)?)?;
                let [pitch, yaw] = pawn.angles();
                Some(Player {
                    slot,
                    hero,
                    team,
                    name: controller
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Player {slot}")),
                    position: pawn.position()?,
                    velocity: [0.; 3],
                    pitch,
                    yaw,
                    eye_angles: pawn.eye_angles(),
                    body_yaw: pawn.eye_angles()[1],
                    hp: pawn.hp,
                    max_hp: controller.max_hp.unwrap_or(pawn.max_hp).max(pawn.hp),
                    flags: PlayerFlags {
                        alive: pawn.hp > 0,
                        ..Default::default()
                    },
                })
            })
            .collect();
        if players.is_empty() {
            return None;
        }
        players.sort_unstable_by_key(|player| player.slot);
        self.last_frame = Some(tick);
        let slots: HashMap<_, _> = self.controllers.values().filter_map(|controller| {
            Some((entity_index(controller.pawn?)?, (controller.slot()?, controller.team?)))
        }).collect();
        let mut effects = Vec::new();
        while self
            .effects
            .first_key_value()
            .is_some_and(|(&event_tick, _)| event_tick <= tick)
        {
            let (event_tick, entries) = self.effects.pop_first().unwrap();
            if event_tick < tick - 128 {
                continue;
            }
            effects.extend(entries.into_iter().filter_map(|entry| match entry {
                CompatEffect::Point(mut effect) => {
                    let &(slot, team) = effect.shot.shooter.and_then(|index| slots.get(&index))?;
                    effect.slot = Some(slot);
                    effect.team = team;
                    Some(effect)
                }
                CompatEffect::Player(index, name) => {
                    let pawn = self.pawns.get(&index)?;
                    let &(slot, team) = slots.get(&index)?;
                    Some(Effect {
                        tick: event_tick,
                        kind: if name.as_deref().is_some_and(is_ultimate_name) {
                            EffectKind::Ultimate
                        } else {
                            EffectKind::Ability
                        },
                        team,
                        slot: Some(slot),
                        target_slot: None,
                        amount: 0,
                        position: pawn.position()?,
                        angles: pawn.angles(),
                        ability_name: name.map(Arc::from),
                        shot: ShotDetails::default(),
                    })
                }
            }));
        }
        Some(Frame {
            tick,
            players,
            effects,
            objectives: Vec::new(),
        })
    }
}

fn spawn_state_stream<T: serde::de::DeserializeOwned + Send + 'static>(
    label: &'static str,
    client: &reqwest::Client,
    url: &str,
    query: &'static str,
    tx: &tokio::sync::mpsc::Sender<CompatUpdate>,
    assemble: fn(Vec<T>) -> CompatUpdate,
) -> tokio::task::JoinHandle<()> {
    let client = client.clone();
    let url = url.to_owned();
    let tx = tx.clone();
    tokio::spawn(async move {
        let result = stream_compat(client, url, query, tx.clone(), assemble).await;
        let _ = tx.send(CompatUpdate::Ended(label, result)).await;
    })
}

async fn run_compatible(
    client: &reqwest::Client,
    url: &str,
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let (channel, mut rx) = tokio::sync::mpsc::channel(24);
    let controllers = spawn_state_stream(
        "controllers",
        client,
        url,
        CONTROLLER_QUERY,
        &channel,
        CompatUpdate::Controllers,
    );
    let pawns = spawn_state_stream(
        "pawns",
        client,
        url,
        PAWN_QUERY,
        &channel,
        CompatUpdate::Pawns,
    );
    let fx_client = client.clone();
    let fx_url = url.to_owned();
    let fx_stop = stop.clone();
    let effects = tokio::spawn(async move {
        let result = stream_effects(fx_client, fx_url, channel.clone(), fx_stop).await;
        let _ = channel.send(CompatUpdate::Ended("effects", result)).await;
    });

    let mut state = CompatState::default();
    let mut last_frame_at = Instant::now();
    let mut result = Ok(());
    let mut controller_queue = BTreeMap::<i32, Vec<ControllerRow>>::new();
    let mut pawn_queue = BTreeMap::<i32, Vec<PawnRow>>::new();
    let mut controller_head = None::<i32>;
    let mut pawn_head = None::<i32>;
    let mut consumed = None::<i32>;
    'receive: while !stop.load(Ordering::Relaxed) {
        let update = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await;
        match update {
            Ok(Some(CompatUpdate::Controllers(rows))) => {
                for row in rows {
                    controller_head =
                        Some(controller_head.map_or(row.tick, |head| head.max(row.tick)));
                    if consumed.is_none_or(|tick| row.tick > tick) {
                        controller_queue.entry(row.tick).or_default().push(row);
                    }
                }
            }
            Ok(Some(CompatUpdate::Pawns(rows))) => {
                for row in rows {
                    pawn_head = Some(pawn_head.map_or(row.tick, |head| head.max(row.tick)));
                    if consumed.is_none_or(|tick| row.tick > tick) {
                        pawn_queue.entry(row.tick).or_default().push(row);
                    }
                }
            }
            Ok(Some(CompatUpdate::Effects(rows))) => {
                for (tick, effect) in rows {
                    state.effects.entry(tick).or_default().push(effect);
                }
            }
            Ok(Some(CompatUpdate::Ended("effects", Err(error)))) => {
                if !send(
                    &tx,
                    &stop,
                    Message::Status(format!("Effects unavailable · {error}")),
                ) {
                    break;
                }
            }
            Ok(Some(CompatUpdate::Ended("effects", Ok(())))) => {}
            Ok(Some(CompatUpdate::Ended(source, status))) => {
                result = status.with_context(|| format!("Reading live {source}"));
                break;
            }
            Ok(None) => break,
            Err(_) => {}
        }
        if let Some((ctrl, pawn)) = controller_head.zip(pawn_head) {
            // Both feeds must pass a tick before it can be joined. This keeps changes in
            // hero-pawn handles from leaking backward from a faster controller query.
            let complete_before = ctrl.min(pawn);
            while pawn_queue
                .first_key_value()
                .is_some_and(|(&tick, _)| tick < complete_before)
            {
                let (tick, rows) = pawn_queue.pop_first().expect("checked non-empty queue");
                while controller_queue
                    .first_key_value()
                    .is_some_and(|(&tick, _)| tick <= rows[0].tick)
                {
                    let (_, updates) = controller_queue
                        .pop_first()
                        .expect("checked non-empty queue");
                    for row in updates {
                        state.apply_controller(row);
                    }
                }
                for row in rows {
                    state.apply_pawn(row);
                }
                consumed = Some(tick);
                if let Some(frame) = state.frame(tick) {
                    last_frame_at = Instant::now();
                    if !send(&tx, &stop, Message::Frame(frame)) {
                        break 'receive;
                    }
                }
            }
        }
        if controller_queue.len() > 2000 || pawn_queue.len() > 2000 {
            result = Err(anyhow::anyhow!(
                "Live telemetry streams are out of sync. Reconnect to restore the roster."
            ));
            break;
        }
        if last_frame_at.elapsed() > Duration::from_secs(35) {
            result = Err(anyhow::anyhow!(
                "No live player state received for 35 seconds"
            ));
            break;
        }
    }
    controllers.abort();
    pawns.abort();
    effects.abort();
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedPlayer {
    slot: u8,
    hero_id: u32,
    hero: Option<String>,
    pawn: i32,
    team: u8,
    position: [f32; 3],
    eye_angles: [f32; 3],
    camera_angles: [f32; 3],
    hp: i32,
    max_hp: i32,
}

#[derive(Deserialize)]
struct CapturedFrame {
    tick: i32,
    players: Vec<CapturedPlayer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedShot {
    tick: i32,
    shoot_from: [f32; 3],
    angles: [f32; 3],
    shooter: Option<i32>,
    #[serde(default = "yes")]
    from_gun: bool,
    #[serde(default)]
    ability_as_bullet: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedCombat {
    tick: i32,
    #[serde(rename = "type")]
    kind: String,
    caster_handle: Option<u32>,
    player_handle: Option<u32>,
    ability_name: Option<String>,
    damage: Option<i32>,
    victim: Option<i32>,
    attacker: Option<i32>,
    origin: Option<[f32; 3]>,
}

fn json_lines<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let reader =
        BufReader::new(File::open(path).with_context(|| format!("Opening {}", path.display()))?);
    let mut records = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line?;
        if !line.trim().is_empty() {
            records.push(
                serde_json::from_str(&line)
                    .with_context(|| format!("{}:{}", path.display(), index + 1))?,
            );
        }
    }
    Ok(records)
}

fn replay_broadcast_bin(bin_path: &Path) -> Result<Vec<Frame>> {
    let reader = BufReader::new(
        File::open(bin_path).with_context(|| format!("Opening {}", bin_path.display()))?,
    );
    let stream = BroadcastFile::start_reading(reader);
    let collected = Arc::new(std::sync::Mutex::new(Vec::new()));
    let visitor = LiveVisitor {
        sink: FrameSink::Collect(Arc::clone(&collected)),
        controllers: BTreeSet::new(),
        objectives: BTreeMap::new(),
        pawn_slots: HashMap::new(),
        effects: Vec::new(),
        last_tick: None,
    };
    let mut parser = Parser::from_stream_with_visitor(stream, visitor)?;
    parser.run_to_end()?;
    drop(parser);
    let frames = Arc::try_unwrap(collected)
        .map_err(|_| anyhow::anyhow!("Broadcast frame buffer still shared"))?
        .into_inner()
        .unwrap();
    if frames.is_empty() {
        bail!("Broadcast replay {} produced no player frames", bin_path.display());
    }
    Ok(frames)
}

pub fn replay_frames(path: &Path) -> Result<Vec<Frame>> {
    if path.extension().is_some_and(|ext| ext == "bin") && path.is_file() {
        return replay_broadcast_bin(path);
    }
    let broadcast_candidate = if path.is_dir() {
        path.join("broadcast.bin")
    } else {
        path.parent()
            .map(|dir| dir.join("broadcast.bin"))
            .unwrap_or_default()
    };
    if (path.is_dir() || path.file_name().is_some_and(|n| n == "player-poses.ndjson"))
        && broadcast_candidate.is_file()
    {
        return replay_broadcast_bin(&broadcast_candidate);
    }
    let path = if path.is_dir() {
        path.join("player-poses.ndjson")
    } else {
        path.to_owned()
    };
    let dir = path
        .parent()
        .context("Capture path has no parent directory")?;
    let mut captured: Vec<CapturedFrame> = json_lines(&path)?;
    if captured.is_empty() {
        bail!("The capture contains no player frames");
    }
    captured.sort_unstable_by_key(|frame| frame.tick);
    let shot_path = dir.join("shots.ndjson");
    let combat_path = dir.join("combat.ndjson");
    let mut shots: Vec<CapturedShot> = if shot_path.is_file() {
        json_lines(&shot_path)?
    } else {
        Vec::new()
    };
    let mut combat: Vec<CapturedCombat> = if combat_path.is_file() {
        json_lines(&combat_path)?
    } else {
        Vec::new()
    };
    shots.sort_unstable_by_key(|shot| shot.tick);
    combat.sort_unstable_by_key(|row| row.tick);
    let first = captured[0].tick;
    let mut shot_iter = shots
        .into_iter()
        .skip_while(|shot| shot.tick < first)
        .peekable();
    let mut combat_iter = combat
        .into_iter()
        .skip_while(|row| row.tick < first)
        .peekable();
    let mut replay = Vec::with_capacity(captured.len());
    for frame in captured {
        let pawns: HashMap<_, _> = frame
            .players
            .iter()
            .map(|player| (player.pawn, player))
            .collect();
        let mut effects = Vec::new();
        while shot_iter.peek().is_some_and(|shot| shot.tick <= frame.tick) {
            let shot = shot_iter.next().unwrap();
            let shooter = shot.shooter.and_then(|idx| pawns.get(&idx));
            if shooter.is_none() && shot.from_gun && !shot.ability_as_bullet {
                continue;
            }
            effects.push(Effect {
                tick: shot.tick,
                kind: if shot.ability_as_bullet || !shot.from_gun {
                    EffectKind::Ability
                } else {
                    EffectKind::Shot
                },
                team: shooter.map_or(0, |p| p.team),
                slot: shooter.map(|p| p.slot),
                target_slot: None,
                amount: 0,
                position: shot.shoot_from,
                angles: [shot.angles[0], shot.angles[1]],
                ability_name: None,
                shot: ShotDetails::default(),
            });
        }
        while combat_iter
            .peek()
            .is_some_and(|row| row.tick <= frame.tick)
        {
            let row = combat_iter.next().unwrap();
            match row.kind.as_str() {
                "importantAbility" => {
                    let player = [row.caster_handle, row.player_handle]
                        .into_iter()
                        .flatten()
                        .filter_map(entity_index)
                        .find_map(|index| pawns.get(&index));
                    if let Some(player) = player {
                        let is_ult = row.ability_name.as_deref().is_some_and(is_ultimate_name);
                        effects.push(Effect {
                            tick: row.tick,
                            kind: if is_ult {
                                EffectKind::Ultimate
                            } else {
                                EffectKind::Ability
                            },
                            team: player.team,
                            slot: Some(player.slot),
                            target_slot: None,
                            amount: 0,
                            position: player.position,
                            angles: [player.eye_angles[0], player.eye_angles[1]],
                            ability_name: row.ability_name.map(Arc::from),
                            shot: ShotDetails::default(),
                        });
                    }
                }
                "damage" => {
                    let amount = row.damage.unwrap_or(0);
                    if amount > 0
                        && let Some(origin) = row.origin
                    {
                        let attacker = row.attacker.and_then(|id| pawns.get(&id));
                        let victim = row.victim.and_then(|id| pawns.get(&id));
                        if attacker.is_some() || victim.is_some() {
                            effects.push(Effect {
                                tick: row.tick,
                                kind: EffectKind::Hit,
                                team: attacker.map_or(0, |p| p.team),
                                slot: attacker.map(|p| p.slot),
                                target_slot: victim.map(|p| p.slot),
                                amount,
                                position: origin,
                                angles: [0., 0.],
                                ability_name: None,
                                shot: ShotDetails::default(),
                            });
                        }
                    }
                }
                "heroKilled" => {
                    let victim = row.victim.and_then(|id| pawns.get(&id));
                    let attacker = row.attacker.and_then(|id| pawns.get(&id));
                    if let Some(victim) = victim {
                        effects.push(Effect {
                            tick: row.tick,
                            kind: EffectKind::Kill,
                            team: attacker.map_or(0, |p| p.team),
                            slot: attacker.map(|p| p.slot),
                            target_slot: Some(victim.slot),
                            amount: 0,
                            position: victim.position,
                            angles: [0., 0.],
                            ability_name: None,
                            shot: ShotDetails::default(),
                        });
                    }
                }
                _ => {}
            }
        }
        let mut players: Vec<_> = frame
            .players
            .into_iter()
            .map(|player| Player {
                slot: player.slot,
                hero: player.hero_id,
                team: player.team,
                name: player
                    .hero
                    .unwrap_or_else(|| format!("Player {}", player.slot)),
                position: player.position,
                velocity: [0.; 3],
                pitch: player.camera_angles[0],
                yaw: player.camera_angles[1],
                eye_angles: [player.eye_angles[0], player.eye_angles[1]],
                body_yaw: player.eye_angles[1],
                hp: player.hp,
                max_hp: player.max_hp,
                flags: PlayerFlags {
                    alive: player.hp > 0,
                    ..Default::default()
                },
            })
            .collect();
        players.sort_unstable_by_key(|player| player.slot);
        replay.push(Frame {
            tick: frame.tick,
            players,
            effects,
            objectives: Vec::new(),
        });
    }
    Ok(replay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_bin_extracts_64hz_states_and_effects() {
        let bin_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/demo/broadcast.bin");
        if !bin_path.is_file() {
            return;
        }
        let frames = replay_frames(&bin_path).expect("broadcast.bin should parse");
        assert!(frames.len() > 200, "expected >200 frames, got {}", frames.len());
        let tick_span = frames.last().unwrap().tick - frames.first().unwrap().tick;
        assert!(tick_span > 0);
        let avg_tick_step = tick_span as f32 / (frames.len() - 1) as f32;
        assert!(
            avg_tick_step <= 1.5,
            "expected ~64Hz frame cadence (step ~1), got {avg_tick_step}"
        );

        let mut sliding = 0usize;
        let mut wall_sliding = 0usize;
        let mut ground_dashing = 0usize;
        let mut air_dashing = 0usize;
        let mut ziplining = 0usize;
        let mut ducked = 0usize;
        let mut in_combat = 0usize;
        let mut ult_active = 0usize;
        let mut melee = 0usize;
        let mut moving_vel = 0usize;
        let mut shots = 0usize;
        let mut hits = 0usize;
        let mut abilities = 0usize;
        let mut ultimates = 0usize;
        let mut kills = 0usize;
        let mut team_shots = [0; 2];
        let mut named_abilities = 0usize;
        let mut aligned_body_yaw = 0usize;
        let mut live_poses = 0usize;
        let mut max_objectives = 0usize;

        for f in &frames {
            max_objectives = max_objectives.max(f.objectives.len());
            for p in &f.players {
                if p.alive() {
                    live_poses += 1;
                    let difference = (p.body_yaw - p.eye_angles[1] + 180.).rem_euclid(360.) - 180.;
                    aligned_body_yaw += usize::from(difference.abs() < 45.);
                }
                if p.flags.sliding { sliding += 1; }
                if p.flags.wall_sliding { wall_sliding += 1; }
                if p.flags.ground_dashing { ground_dashing += 1; }
                if p.flags.air_dashing { air_dashing += 1; }
                if p.flags.ziplining { ziplining += 1; }
                if p.flags.ducked { ducked += 1; }
                if p.flags.in_combat { in_combat += 1; }
                if p.flags.ult_active { ult_active += 1; }
                if p.flags.melee { melee += 1; }
                if p.velocity[0].hypot(p.velocity[1]) > 10.0 { moving_vel += 1; }
            }
            for e in &f.effects {
                match e.kind {
                    EffectKind::Shot => {
                        shots += 1;
                        if let Some(team) = e.team.checked_sub(2).filter(|&team| team < 2)
                            && e.slot.is_some()
                        {
                            team_shots[usize::from(team)] += 1;
                        }
                    }
                    EffectKind::Hit => hits += 1,
                    EffectKind::Ability => abilities += 1,
                    EffectKind::Ultimate => ultimates += 1,
                    EffectKind::Kill => kills += 1,
                    EffectKind::Melee => {}
                }
                named_abilities += usize::from(e.ability_name.is_some());
            }
        }
        eprintln!(
            "broadcast.bin: frames={} avg_step={:.2} vel={} slide={} wall={} gdash={} adash={} zip={} duck={} combat={} ult_state={} melee={} shots={} hits={} abil={} ults={} kills={} obj={}",
            frames.len(),
            avg_tick_step,
            moving_vel,
            sliding,
            wall_sliding,
            ground_dashing,
            air_dashing,
            ziplining,
            ducked,
            in_combat,
            ult_active,
            melee,
            shots,
            hits,
            abilities,
            ultimates,
            kills,
            max_objectives
        );
        assert!(moving_vel > 100, "expected velocity updates");
        assert!(shots > 100, "expected shots, got {shots}");
        assert!(team_shots.iter().all(|count| *count > 0) && named_abilities > 0);
        assert!(aligned_body_yaw * 5 > live_poses * 4, "body yaw must use the view basis");
        assert!(hits > 10, "expected hits, got {hits}");
        assert!(
            sliding + wall_sliding + ground_dashing + air_dashing + ziplining > 0,
            "expected movement modifier states to decode"
        );
    }
}
