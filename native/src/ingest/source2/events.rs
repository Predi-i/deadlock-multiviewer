use super::entities::{CAMERA_ANGLES, EYE_ANGLES, WorldOrigin, entity_index, pawn_angles};
use crate::{
    ingest::is_ultimate_name,
    match_state::{Effect, EffectKind, ShotDetails},
};
use haste::{
    parser::Context,
    valveprotos::{
        common::{CMsgQAngle, CMsgVector},
        deadlock::{CCitadelUserMessageDamage, CCitadelUserMsgHeroKilled},
    },
};
use prost::Message as _;
use std::{collections::HashMap, sync::Arc};

pub(in crate::ingest) const DAMAGE_MSG: u32 = 300;
pub(in crate::ingest) const HERO_KILLED_MSG: u32 = 319;
pub(in crate::ingest) const MELEE_HIT_MSG: u32 = 355;
pub(in crate::ingest) const IMPORTANT_ABILITY_USED: u32 = 365;
pub(in crate::ingest) const FIRE_BULLETS: u32 = 450;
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
pub(in crate::ingest) struct ImportantAbilityUsed {
    #[prost(uint32, optional, tag = "1")]
    pub(in crate::ingest) player: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub(in crate::ingest) caster: Option<u32>,
    #[prost(string, optional, tag = "3")]
    pub(in crate::ingest) ability_name: Option<String>,
}

#[derive(prost::Message)]
struct MeleeHitMsg {
    #[prost(int32, optional, tag = "1", default = "-1")]
    hit_entindex: Option<i32>,
}

pub(in crate::ingest) fn shot_effect(
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
    let (shot, ability_as_bullet) = decode_shot(tick, data, pawn_slots)?;
    show_shot(&shot, ability_as_bullet, pawn_slots).then_some(shot)
}

pub(super) fn show_shot(
    shot: &Effect,
    ability_as_bullet: bool,
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> bool {
    pawn_slots.is_empty() || shot.slot.is_some() || ability_as_bullet
}

pub(super) fn decode_shot(
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<(Effect, bool)> {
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
    let kind = if shot.ability_as_bullet || shot.fired_from_gun == Some(false) {
        EffectKind::Ability
    } else {
        EffectKind::Shot
    };
    Some((
        Effect {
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
                range: shot
                    .max_range
                    .filter(|range| range.is_finite() && *range > 0.),
                target: shot.target.and_then(|target| {
                    let position = [target.x(), target.y(), target.z()];
                    position
                        .iter()
                        .all(|value| value.is_finite())
                        .then_some(position)
                }),
            },
        },
        shot.ability_as_bullet,
    ))
}

pub(in crate::ingest) fn ability_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
    world: WorldOrigin,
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
            && let Some(position) = world.position(pawn)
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

pub(in crate::ingest) fn damage_effect(
    tick: i32,
    dmg: &CCitadelUserMessageDamage,
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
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

pub(in crate::ingest) fn kill_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
    world: WorldOrigin,
) -> Option<Effect> {
    let killed = CCitadelUserMsgHeroKilled::decode(data).ok()?;
    let victim_idx = killed
        .entindex_victim
        .and_then(|v| entity_index(v as u32))?;
    let attacker_idx = killed
        .entindex_attacker
        .and_then(|a| entity_index(a as u32));
    let entities = ctx.entities()?;
    let pawn = entities.get(&victim_idx)?;
    let position = world.position(pawn)?;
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

pub(in crate::ingest) fn melee_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
    world: WorldOrigin,
) -> Option<Effect> {
    let hit = MeleeHitMsg::decode(data).ok()?;
    let victim_idx = hit.hit_entindex.and_then(|v| entity_index(v as u32))?;
    let entities = ctx.entities()?;
    let pawn = entities.get(&victim_idx)?;
    let position = world.position(pawn)?;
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
