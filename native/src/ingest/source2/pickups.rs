use super::entities::{
    WorldOrigin, entity_index, scene_model, scene_rotation, scene_scale, signed, unsigned,
    world_object_drawn,
};
use crate::{
    TICKS_PER_SECOND,
    match_state::{
        pickups::{PickupVacuum, PickupVisualKind, UrnItem, UrnPhase, UrnReturnAltar, WorldPickup},
        rift::{RiftPhase, RiftState, RiftTeamState},
    },
    source2_pickups::{
        bridge_buff_from_subclass, soul_orb_radius_scale, tome_model_key_from_model,
        tome_model_key_from_subclass,
    },
};
use haste::{
    entities::{Entity, fkey_from_path},
    fxhash,
    valveprotos::common::CMsgVector,
};
use prost::Message as _;
use std::collections::HashMap;

pub(in crate::ingest) const RETURN_IDOL_MSG: u32 = 320;
const INVALID_HANDLE: u32 = 0x00ff_ffff;
const KOTH_DEFAULT_RADIUS: f32 = 787.402;
const PARACHUTE_SPAWN_MIN_Z: f32 = 1300.0;
const PARACHUTE_LAND_Z: f32 = 200.0;
const BIG_GOLD_SUBCLASS: u32 = 1_284_810_104;

const GAMERULES_PROXY: u64 = fxhash::hash_bytes(b"CCitadelGameRulesProxy");
const PICKUP_ITEM_SPAWNER: u64 = fxhash::hash_bytes(b"CCitadel_PickupItemSpawner");
const PICKUP_MODIFIER: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_Modifier");
const PICKUP_GOLD: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_Gold");
const PICKUP_SOUL_BAG: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_SoulBag");
const PICKUP_REJUV: u64 = fxhash::hash_bytes(b"CCitadelItemPickupRejuv");
const ITEM_XP: u64 = fxhash::hash_bytes(b"CItemXP");
const PICKUP_HEALTH: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_Health");
const PICKUP_NECRO_DEATH: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_NecroDeath");
const PICKUP_ASSIGNED_CURRENCIES: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_AssignedCurrencies");
const PICKUP_ASSIGNED_GOLD: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_AssignedGold");
const PICKUP_ARTIST_DRAWING: u64 = fxhash::hash_bytes(b"CCitadel_Pickup_ArtistDrawing");
const PICKUP_IDOL: u64 = fxhash::hash_bytes(b"CCitadelItemPickupIdol");
const ABILITY_GOLDEN_IDOL: u64 = fxhash::hash_bytes(b"CCitadel_Ability_GoldenIdol");
const IDOL_RETURN_TRIGGER: u64 = fxhash::hash_bytes(b"CCitadelIdolReturnTrigger");
const KOTH_SPAWNER: u64 = fxhash::hash_bytes(b"CCitadelItemKothSpawner");
const KOTH_CASHIN: u64 = fxhash::hash_bytes(b"CCitadel_KothCashIn");

const TEAM_NUM: u64 = fkey_from_path(&["m_iTeamNum"]);
const SUBCLASS_ID: u64 = fkey_from_path(&["m_nSubclassID"]);
const OWNER_ENTITY: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const PICKUP_ACTIVE: u64 = fkey_from_path(&["m_bActive"]);
const POWERUP_ACTIVE: u64 = fkey_from_path(&["m_bPowerupActive"]);
const REJUV_PICKED_UP: u64 = fkey_from_path(&["m_bPickedUp"]);
const REJUV_DROP_NUMBER: u64 = fkey_from_path(&["m_nDropNumber"]);
const IDOL_TEAM_BIAS: u64 = fkey_from_path(&["m_nTeamBias"]);
const TARGET_PLAYER: u64 = fkey_from_path(&["m_hTargetPlayer"]);
const VACUUM_TARGET: u64 = fkey_from_path(&["m_hVacuumTarget"]);
const VACUUM_FINISHED: u64 = fkey_from_path(&["m_bVacuumFinished"]);
const KOTH_ENABLE_STATE: u64 = fkey_from_path(&["m_nEnableState"]);
const XP_TIME_LAUNCH: u64 = fkey_from_path(&["m_timeLaunch"]);
const XP_ATTACKABLE_TIME: u64 = fkey_from_path(&["m_flAttackableTime"]);
const XP_END_ATTACKABLE_TIME: u64 = fkey_from_path(&["m_flEndAttackableTime"]);
const XP_LAUNCH_NUM: u64 = fkey_from_path(&["m_nLaunchNum"]);

const GR_KOTH_SCORING_TEAM: u64 = fkey_from_path(&["m_pGameRules", "m_nKothScoringTeam"]);
const GR_KOTH_LOC: u64 = fkey_from_path(&["m_pGameRules", "m_vKothCashInCurrentLocation"]);
const GR_KOTH_CASHIN_START: u64 = fkey_from_path(&["m_pGameRules", "m_timeKothCashInStarted"]);
const GR_KOTH_GIVEUP: u64 = fkey_from_path(&["m_pGameRules", "m_timeKothGiveUp"]);
const GR_KOTH_STATES: u64 = fkey_from_path(&["m_pGameRules", "m_vecTeamKothStates"]);
const GR_GAME_START_TIME: u64 = fkey_from_path(&["m_pGameRules", "m_flGameStartTime"]);
const GR_GAME_PAUSED: u64 = fkey_from_path(&["m_pGameRules", "m_bGamePaused"]);
const GR_PAUSE_START_TICK: u64 = fkey_from_path(&["m_pGameRules", "m_nPauseStartTick"]);
const GR_TOTAL_PAUSED_TICKS: u64 = fkey_from_path(&["m_pGameRules", "m_nTotalPausedTicks"]);

#[derive(prost::Message)]
struct ReturnIdolMsg {
    #[prost(int32, optional, tag = "1")]
    location_index: Option<i32>,
    #[prost(message, optional, tag = "2")]
    return_location: Option<CMsgVector>,
    #[prost(bool, optional, tag = "3")]
    location_enabled: Option<bool>,
}

#[derive(Clone, Copy)]
pub(super) struct CarrierPose {
    pub(super) slot: Option<u8>,
    pub(super) team: u8,
    pub(super) position: [f32; 3],
    pub(super) yaw: f32,
    pub(super) picking_up_idol: bool,
}

#[derive(Clone, Copy)]
struct TrackedEntity {
    serial: u32,
    class_hash: u64,
    start_tick: i32,
    first_z: Option<f32>,
    visible: bool,
}

#[derive(Default)]
pub(super) struct WorldPickups {
    gamerules_idx: Option<i32>,
    pickups: HashMap<i32, TrackedEntity>,
    vacuum_starts: HashMap<(i32, u32), (u32, i32)>,
    ground_urns: HashMap<i32, TrackedEntity>,
    idol_pick_starts: HashMap<(i32, u32), (i32, i32)>,
    carried_urns: HashMap<i32, u32>,
    urn_triggers: HashMap<i32, [f32; 3]>,
    explicit_return: Option<UrnReturnAltar>,
    last_urn_spawn_x: Option<f32>,
    koth_spawners: HashMap<i32, TrackedEntity>,
    koth_cashins: HashMap<i32, u32>,
}

impl WorldPickups {
    pub(super) fn enter(&mut self, tick: i32, entity: &Entity, world: WorldOrigin) {
        let hash = entity.serializer().serializer_name.hash;
        let idx = entity.index();
        let serial = entity.serial();
        if hash == GAMERULES_PROXY {
            self.gamerules_idx = Some(idx);
            return;
        }
        if hash == IDOL_RETURN_TRIGGER {
            if let Some(pos) = world.position(entity) {
                self.urn_triggers.insert(idx, pos);
            }
            return;
        }
        if hash == PICKUP_IDOL {
            let pos = world.position(entity);
            if let Some(p) = pos
                && p[2] >= PARACHUTE_SPAWN_MIN_Z
            {
                self.last_urn_spawn_x = Some(p[0]);
            }
            let prev = self.ground_urns.get(&idx).copied();
            self.ground_urns.insert(
                idx,
                TrackedEntity {
                    serial,
                    class_hash: hash,
                    start_tick: prev.filter(|p| p.serial == serial).map_or(tick, |p| p.start_tick),
                    first_z: prev
                        .filter(|p| p.serial == serial)
                        .and_then(|p| p.first_z)
                        .or_else(|| pos.map(|p| p[2])),
                    visible: true,
                },
            );
            return;
        }
        if hash == ABILITY_GOLDEN_IDOL {
            self.carried_urns.insert(idx, serial);
            return;
        }
        if hash == KOTH_SPAWNER {
            let prev = self.koth_spawners.get(&idx).copied();
            self.koth_spawners.insert(
                idx,
                TrackedEntity {
                    serial,
                    class_hash: hash,
                    start_tick: prev.filter(|p| p.serial == serial).map_or(tick, |p| p.start_tick),
                    first_z: None,
                    visible: true,
                },
            );
            return;
        }
        if hash == KOTH_CASHIN {
            self.koth_cashins.insert(idx, serial);
            return;
        }
        if is_pickup_class(hash) {
            let pos = world.position(entity);
            let prev = self.pickups.get(&idx).copied();
            self.pickups.insert(
                idx,
                TrackedEntity {
                    serial,
                    class_hash: hash,
                    start_tick: prev.filter(|p| p.serial == serial).map_or(tick, |p| p.start_tick),
                    first_z: prev
                        .filter(|p| p.serial == serial)
                        .and_then(|p| p.first_z)
                        .or_else(|| pos.map(|p| p[2])),
                    visible: true,
                },
            );
        }
    }

    pub(super) fn leave(&mut self, index: i32) {
        if let Some(entry) = self.pickups.get_mut(&index) {
            entry.visible = false;
        }
        if let Some(entry) = self.ground_urns.get_mut(&index) {
            entry.visible = false;
        }
        if let Some(entry) = self.koth_spawners.get_mut(&index) {
            entry.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        if self.gamerules_idx == Some(index) {
            self.gamerules_idx = None;
        }
        if let Some(removed) = self.pickups.remove(&index) {
            self.vacuum_starts.remove(&(index, removed.serial));
        }
        if let Some(removed) = self.ground_urns.remove(&index) {
            self.idol_pick_starts.remove(&(index, removed.serial));
        }
        self.carried_urns.remove(&index);
        self.urn_triggers.remove(&index);
        self.koth_spawners.remove(&index);
        self.koth_cashins.remove(&index);
    }

    pub(super) fn on_user_message(&mut self, kind: u32, data: &[u8]) {
        if kind != RETURN_IDOL_MSG {
            return;
        }
        let Ok(msg) = ReturnIdolMsg::decode(data) else {
            return;
        };
        if msg.location_enabled == Some(true)
            && let Some(loc) = msg.return_location
        {
            let position = [loc.x(), loc.y(), loc.z()];
            if position.into_iter().all(f32::is_finite) {
                let team = match msg.location_index {
                    Some(0) => 2,
                    Some(1) => 3,
                    _ => 4,
                };
                self.explicit_return = Some(UrnReturnAltar { position, team });
            }
        } else if msg.location_enabled == Some(false) {
            self.explicit_return = None;
        }
    }

    pub(super) fn snapshot<'a>(
        &mut self,
        tick: i32,
        world: WorldOrigin,
        entity_at: impl Fn(i32) -> Option<&'a Entity>,
        pawns: &HashMap<i32, CarrierPose>,
    ) -> (
        Vec<WorldPickup>,
        Vec<UrnItem>,
        Option<UrnReturnAltar>,
        Vec<RiftState>,
    ) {
        let mut pickups = Vec::new();
        for (&entity_index, tracked) in &self.pickups {
            if !tracked.visible {
                continue;
            }
            let Some(entity) = entity_at(entity_index) else {
                continue;
            };
            if entity.serial() != tracked.serial {
                continue;
            }
            let Some(position) = world.position(entity) else {
                continue;
            };
            let vacuum = resolve_pickup_vacuum(
                &mut self.vacuum_starts,
                (entity_index, tracked.serial),
                tick,
                entity,
                pawns,
            );
            let Some(kind) = classify_pickup(tracked, entity, position[2], vacuum.is_some()) else {
                continue;
            };
            pickups.push(WorldPickup {
                entity_index,
                serial: tracked.serial,
                kind,
                team: unsigned(entity, TEAM_NUM)
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(0),
                position,
                rotation: scene_rotation(entity).unwrap_or([0.; 3]),
                scale: scene_scale(entity)
                    .unwrap_or_else(|| default_pickup_scale(tracked.class_hash))
                    .clamp(0.1, 20.0),
                vacuum,
            });
        }
        pickups.sort_unstable_by_key(|p| p.entity_index);

        let mut urns = Vec::new();
        for (&entity_index, tracked) in &self.ground_urns {
            if !tracked.visible {
                continue;
            }
            let Some(entity) = entity_at(entity_index) else {
                continue;
            };
            if entity.serial() != tracked.serial || !world_object_drawn(entity) {
                continue;
            }
            let Some(position) = world.position(entity) else {
                continue;
            };
            let from_sky = tracked.first_z.is_some_and(|z| z >= PARACHUTE_SPAWN_MIN_Z);
            let phase = if let Some(picking) = resolve_idol_pickup(
                &mut self.idol_pick_starts,
                (entity_index, tracked.serial),
                tick,
                entity,
                position,
                pawns,
            ) {
                picking
            } else if from_sky && position[2] > PARACHUTE_LAND_Z {
                UrnPhase::Dropping
            } else {
                UrnPhase::OnGround
            };
            urns.push(UrnItem {
                entity_index,
                serial: tracked.serial,
                position,
                rotation: scene_rotation(entity).unwrap_or([0.; 3]),
                scale: scene_scale(entity).unwrap_or(1.0),
                team_bias: signed(entity, IDOL_TEAM_BIAS)
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(4),
                phase,
            });
        }
        for (&ability_idx, &serial) in &self.carried_urns {
            let Some(entity) = entity_at(ability_idx) else {
                continue;
            };
            if entity.serial() != serial {
                continue;
            }
            let owner_handle = unsigned(entity, OWNER_ENTITY).unwrap_or(INVALID_HANDLE);
            if owner_handle == INVALID_HANDLE {
                continue;
            }
            let Some(pawn_idx) = entity_index(owner_handle) else {
                continue;
            };
            let Some(carrier) = pawns.get(&pawn_idx) else {
                continue;
            };
            let team = unsigned(entity, TEAM_NUM)
                .and_then(|v| u8::try_from(v).ok())
                .filter(|&t| t != 0)
                .unwrap_or(carrier.team);
            urns.push(UrnItem {
                entity_index: ability_idx,
                serial,
                position: carrier.position,
                rotation: [0.0, carrier.yaw, 0.0],
                scale: 1.0,
                team_bias: team,
                phase: UrnPhase::Carried {
                    carrier_slot: carrier.slot,
                    carrier_pawn: pawn_idx,
                },
            });
        }
        urns.sort_unstable_by_key(|u| u.entity_index);

        if urns.is_empty() && self.ground_urns.is_empty() && self.carried_urns.is_empty() {
            self.explicit_return = None;
        }
        let urn_return = if urns.is_empty() {
            None
        } else {
            self.explicit_return.or_else(|| self.fallback_return_altar())
        };

        let koth = self
            .gamerules_idx
            .and_then(&entity_at)
            .map(read_gamerules_koth)
            .unwrap_or_default();

        let mut rifts = Vec::new();
        let mut has_active_koth = false;
        for (&entity_index, &serial) in &self.koth_cashins {
            let Some(entity) = entity_at(entity_index) else {
                continue;
            };
            if entity.serial() != serial || signed(entity, KOTH_ENABLE_STATE) != Some(2) {
                continue;
            }
            let Some(pos) = koth.location.or_else(|| world.position(entity)) else {
                continue;
            };
            has_active_koth = true;
            rifts.push(RiftState {
                entity_index,
                serial,
                position: pos,
                radius: KOTH_DEFAULT_RADIUS,
                phase: RiftPhase::Active {
                    scoring_team: koth.scoring_team,
                    teams: koth.teams,
                    started_time: koth.started_time,
                    giveup_time: koth.giveup_time,
                },
            });
        }
        if !has_active_koth {
            for (&entity_index, tracked) in &self.koth_spawners {
                if !tracked.visible {
                    continue;
                }
                let Some(entity) = entity_at(entity_index) else {
                    continue;
                };
                if entity.serial() != tracked.serial || !world_object_drawn(entity) {
                    continue;
                }
                let Some(position) = world.position(entity) else {
                    continue;
                };
                let elapsed =
                    ((tick - tracked.start_tick).max(0) as f32) / TICKS_PER_SECOND as f32;
                rifts.push(RiftState {
                    entity_index,
                    serial: tracked.serial,
                    position,
                    radius: KOTH_DEFAULT_RADIUS,
                    phase: RiftPhase::Countdown {
                        remaining_seconds: Some((20.0 - elapsed).clamp(0.0, 20.0)),
                    },
                });
            }
        }
        rifts.sort_unstable_by_key(|r| r.entity_index);

        (pickups, urns, urn_return, rifts)
    }

    pub(super) fn game_clock_params<'a>(
        &self,
        entity_at: impl Fn(i32) -> Option<&'a Entity>,
    ) -> Option<(f32, i32, Option<i32>)> {
        let entity = self.gamerules_idx.and_then(entity_at)?;
        let start = entity
            .get_value::<f32>(&GR_GAME_START_TIME)
            .filter(|v| v.is_finite() && *v > 0.001)?;
        let paused_ticks = signed(entity, GR_TOTAL_PAUSED_TICKS).unwrap_or(0);
        let pause_start = boolean(entity, GR_GAME_PAUSED)
            .filter(|&is_paused| is_paused)
            .and_then(|_| signed(entity, GR_PAUSE_START_TICK))
            .filter(|&t| t > 0);
        Some((start, paused_ticks, pause_start))
    }

    fn fallback_return_altar(&self) -> Option<UrnReturnAltar> {
        let spawn_x = self.last_urn_spawn_x?;
        let target = self
            .urn_triggers
            .values()
            .copied()
            .find(|pos| (pos[0] * spawn_x) < 0.0)?;
        Some(UrnReturnAltar {
            position: target,
            team: 4,
        })
    }
}

#[derive(Default)]
struct GameRulesKoth {
    scoring_team: i8,
    location: Option<[f32; 3]>,
    started_time: f32,
    giveup_time: f32,
    teams: [RiftTeamState; 2],
}

fn read_gamerules_koth(entity: &Entity) -> GameRulesKoth {
    let scoring_team = signed(entity, GR_KOTH_SCORING_TEAM)
        .and_then(|v| i8::try_from(v).ok())
        .unwrap_or(-1);
    let location = entity.get_value::<[f32; 3]>(&GR_KOTH_LOC).filter(|loc| {
        loc.into_iter().all(|v| v.is_finite() && v.abs() < 1.0e6)
    });
    let started_time = entity
        .get_value::<f32>(&GR_KOTH_CASHIN_START)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let giveup_time = entity
        .get_value::<f32>(&GR_KOTH_GIVEUP)
        .filter(|v| v.is_finite() && *v < 1.0e9)
        .unwrap_or(0.0);
    let mut teams = [RiftTeamState::default(); 2];
    for idx in 0..2u32 {
        let elem = array_elem(GR_KOTH_STATES, idx);
        let progress = entity
            .get_value::<f32>(&fxhash::add_u64_to_hash(
                elem,
                fxhash::hash_bytes(b"m_flCaptureProgressFrac"),
            ))
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let capturers = unsigned(
            entity,
            fxhash::add_u64_to_hash(elem, fxhash::hash_bytes(b"m_nCapturerCount")),
        )
        .unwrap_or(0);
        let blocked = boolean(
            entity,
            fxhash::add_u64_to_hash(elem, fxhash::hash_bytes(b"m_bIsBlocked")),
        )
        .unwrap_or(false);
        teams[idx as usize] = RiftTeamState {
            progress,
            capturers,
            blocked,
        };
    }
    GameRulesKoth {
        scoring_team,
        location,
        started_time,
        giveup_time,
        teams,
    }
}

fn is_pickup_class(hash: u64) -> bool {
    matches!(
        hash,
        PICKUP_ITEM_SPAWNER
            | PICKUP_MODIFIER
            | PICKUP_GOLD
            | PICKUP_SOUL_BAG
            | PICKUP_REJUV
            | ITEM_XP
            | PICKUP_HEALTH
            | PICKUP_NECRO_DEATH
            | PICKUP_ASSIGNED_CURRENCIES
            | PICKUP_ASSIGNED_GOLD
            | PICKUP_ARTIST_DRAWING
    )
}

fn default_pickup_scale(hash: u64) -> f32 {
    if hash == PICKUP_ITEM_SPAWNER {
        1.5
    } else {
        1.0
    }
}

fn classify_pickup(
    tracked: &TrackedEntity,
    entity: &Entity,
    cur_z: f32,
    vacuuming: bool,
) -> Option<PickupVisualKind> {
    if !world_object_drawn(entity) {
        return None;
    }
    let subclass = unsigned(entity, SUBCLASS_ID).unwrap_or(0);
    match tracked.class_hash {
        PICKUP_ITEM_SPAWNER => Some(PickupVisualKind::BridgeSpawner {
            active: boolean(entity, POWERUP_ACTIVE).unwrap_or(false),
        }),
        PICKUP_MODIFIER => {
            if !boolean(entity, PICKUP_ACTIVE).unwrap_or(true) {
                return None;
            }
            if let Some(kind) = bridge_buff_from_subclass(subclass) {
                return Some(PickupVisualKind::BridgeBuff(kind));
            }
            let tome = scene_model(entity)
                .and_then(tome_model_key_from_model)
                .or_else(|| tome_model_key_from_subclass(subclass))?;
            Some(PickupVisualKind::Tome(tome))
        }
        PICKUP_GOLD => boolean(entity, PICKUP_ACTIVE)
            .unwrap_or(true)
            .then_some(PickupVisualKind::GoldIdol {
                big: subclass == BIG_GOLD_SUBCLASS,
            }),
        PICKUP_SOUL_BAG => (vacuuming || boolean(entity, PICKUP_ACTIVE).unwrap_or(true))
            .then_some(PickupVisualKind::SoulBag),
        PICKUP_REJUV => {
            if boolean(entity, REJUV_PICKED_UP).unwrap_or(false) {
                return None;
            }
            let drop_number = signed(entity, REJUV_DROP_NUMBER)
                .and_then(|v| u8::try_from(v).ok())
                .unwrap_or(0);
            let falling = tracked.first_z.is_some_and(|start| cur_z > start - 450.0);
            Some(PickupVisualKind::Rejuvenator {
                drop_number,
                falling,
            })
        }
        ITEM_XP => Some(PickupVisualKind::SoulOrb {
            radius_scale: soul_orb_radius_scale(subclass),
            launch_time: entity
                .get_value::<f32>(&XP_TIME_LAUNCH)
                .filter(|v| v.is_finite())
                .unwrap_or(0.0),
            attackable_time: entity
                .get_value::<f32>(&XP_ATTACKABLE_TIME)
                .filter(|v| v.is_finite())
                .unwrap_or(0.0),
            end_attackable_time: entity
                .get_value::<f32>(&XP_END_ATTACKABLE_TIME)
                .filter(|v| v.is_finite())
                .unwrap_or(0.0),
            launch_num: unsigned(entity, XP_LAUNCH_NUM).unwrap_or(0),
        }),
        PICKUP_HEALTH | PICKUP_NECRO_DEATH => boolean(entity, PICKUP_ACTIVE)
            .unwrap_or(true)
            .then_some(PickupVisualKind::HealthOrb),
        PICKUP_ASSIGNED_CURRENCIES | PICKUP_ASSIGNED_GOLD | PICKUP_ARTIST_DRAWING => {
            boolean(entity, PICKUP_ACTIVE)
                .unwrap_or(true)
                .then_some(PickupVisualKind::AssignedSoulOrb)
        }
        _ => None,
    }
}

fn resolve_pickup_vacuum(
    vacuum_starts: &mut HashMap<(i32, u32), (u32, i32)>,
    key: (i32, u32),
    tick: i32,
    entity: &Entity,
    pawns: &HashMap<i32, CarrierPose>,
) -> Option<PickupVacuum> {
    let target_handle = unsigned(entity, VACUUM_TARGET).unwrap_or(INVALID_HANDLE);
    if target_handle == INVALID_HANDLE || boolean(entity, VACUUM_FINISHED).unwrap_or(false) {
        vacuum_starts.remove(&key);
        return None;
    }
    let pawn_idx = entity_index(target_handle)?;
    let target = pawns.get(&pawn_idx)?;
    let &mut (_, start_tick) = vacuum_starts
        .entry(key)
        .and_modify(|(prev_handle, prev_tick)| {
            if *prev_handle != target_handle {
                *prev_handle = target_handle;
                *prev_tick = tick;
            }
        })
        .or_insert((target_handle, tick));
    let elapsed = ((tick - start_tick).max(0) as f32) / TICKS_PER_SECOND as f32;
    Some(PickupVacuum {
        target_slot: target.slot,
        target_position: target.position,
        elapsed,
    })
}

fn resolve_idol_pickup(
    pick_starts: &mut HashMap<(i32, u32), (i32, i32)>,
    key: (i32, u32),
    tick: i32,
    entity: &Entity,
    urn_pos: [f32; 3],
    pawns: &HashMap<i32, CarrierPose>,
) -> Option<UrnPhase> {
    let picker = unsigned(entity, TARGET_PLAYER)
        .filter(|&h| h != INVALID_HANDLE)
        .and_then(entity_index)
        .and_then(|idx| pawns.get(&idx).map(|pose| (idx, *pose)))
        .or_else(|| {
            pawns
                .iter()
                .filter(|(_, pose)| pose.picking_up_idol)
                .filter_map(|(&idx, &pose)| {
                    let dx = pose.position[0] - urn_pos[0];
                    let dy = pose.position[1] - urn_pos[1];
                    let dz = pose.position[2] - urn_pos[2];
                    let dist_sq = dx * dx + dy * dy + dz * dz;
                    (dist_sq <= 250.0 * 250.0).then_some((dist_sq, idx, pose))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, idx, pose)| (idx, pose))
        });

    let Some((picker_idx, pose)) = picker else {
        pick_starts.remove(&key);
        return None;
    };
    let &mut (_, start_tick) = pick_starts
        .entry(key)
        .and_modify(|(prev_idx, prev_tick)| {
            if *prev_idx != picker_idx {
                *prev_idx = picker_idx;
                *prev_tick = tick;
            }
        })
        .or_insert((picker_idx, tick));
    let progress = (((tick - start_tick).max(0) as f32) / (1.5 * TICKS_PER_SECOND as f32))
        .clamp(0.0, 1.0);
    Some(UrnPhase::PickingUp {
        picker_slot: pose.slot,
        target_position: pose.position,
        progress,
    })
}

fn boolean(entity: &Entity, key: u64) -> Option<bool> {
    entity
        .get_value::<bool>(&key)
        .or_else(|| unsigned(entity, key).map(|v| v != 0))
}

fn array_elem(key: u64, idx: u32) -> u64 {
    fxhash::add_u64_to_hash(key, fxhash::add_u64_to_hash(0, u64::from(idx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_idol_message_toggles_explicit_altar_location() {
        let mut state = WorldPickups::default();
        let enable = ReturnIdolMsg {
            location_index: Some(1),
            return_location: Some(CMsgVector {
                x: Some(6304.0),
                y: Some(-96.0),
                z: Some(192.0),
                w: None,
            }),
            location_enabled: Some(true),
        };
        state.on_user_message(RETURN_IDOL_MSG, &enable.encode_to_vec());
        let altar = state.explicit_return.expect("expected active return altar");
        assert_eq!(altar.team, 3);
        assert_eq!(altar.position, [6304.0, -96.0, 192.0]);

        let disable = ReturnIdolMsg {
            location_index: None,
            return_location: None,
            location_enabled: Some(false),
        };
        state.on_user_message(RETURN_IDOL_MSG, &disable.encode_to_vec());
        assert!(state.explicit_return.is_none());
    }
}
