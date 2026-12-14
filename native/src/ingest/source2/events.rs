#[cfg(test)]
mod contact;

use super::{
    abilities_vdata::BulletTracer,
    entities::{CAMERA_ANGLES, EYE_ANGLES, WorldOrigin, entity_index, pawn_angles},
};
use crate::match_state::{Effect, EffectKind, ShotDetails};
use haste::{
    parser::Context,
    valveprotos::{
        common::{CMsgQAngle, CMsgVector},
        deadlock::{CCitadelUserMessageDamage, CCitadelUserMsgHeroKilled},
    },
};
use prost::{
    Message as _,
    bytes::Bytes,
    encoding::{DecodeContext, decode_key, decode_varint, encoded_len_varint, skip_field},
};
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
    #[prost(int32, optional, tag = "7")]
    ability_entity: Option<i32>,
    #[prost(bool, optional, tag = "10")]
    fired_from_gun: Option<bool>,
    #[prost(uint32, optional, tag = "11")]
    bullets_override: Option<u32>,
    // Keep nested bytes opaque to the generic decoder. Collect even the optional
    // replacement as repeated to detect duplicates rather than accept the last.
    #[prost(bytes = "bytes", repeated, tag = "12")]
    tracer_replacement: Vec<Bytes>,
    #[prost(bytes = "bytes", repeated, tag = "13")]
    tracer_additional: Vec<Bytes>,
    #[prost(uint32, optional, tag = "15")]
    weapon_subclass_id: Option<u32>,
    #[prost(float, optional, tag = "18")]
    max_range: Option<f32>,
    #[prost(uint32, optional, tag = "19")]
    shot_id: Option<u32>,
    #[prost(float, optional, tag = "21")]
    radius_override: Option<f32>,
    #[prost(float, optional, tag = "22")]
    speed_override: Option<f32>,
    #[prost(float, optional, tag = "23")]
    gravity_override: Option<f32>,
    #[prost(bool, tag = "25")]
    ability_as_bullet: bool,
    #[prost(message, optional, tag = "30")]
    target: Option<CMsgVector>,
}

/// Sidecar to the generic effect, not a decision to replace it. The subclass
/// token (15), not weapon_info_id (29), identifies the authored ability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BulletCandidate {
    pub(super) weapon_subclass_id: u32,
    pub(super) tracer: BulletTracer,
    pub(super) ability_entity: Option<i32>,
    pub(super) shot_id: Option<u32>,
    pub(super) radius_override: Option<f32>,
    pub(super) speed_override: Option<f32>,
    pub(super) gravity_override: Option<f32>,
}

impl FireBullets {
    #[cold]
    fn decode_generic_only(mut data: &[u8]) -> Option<Self> {
        let mut shot = Self::default();
        let ctx = DecodeContext::default();
        while !data.is_empty() {
            let (tag, wire_type) = decode_key(&mut data).ok()?;
            // Read only the original cue fields using the same schema.
            // Sidecar fields can be skipped, but their framing must be valid.
            if matches!(tag, 1 | 2 | 5 | 10 | 18 | 25 | 30) {
                shot.merge_field(tag, wire_type, &mut data, ctx.clone())
                    .ok()?;
            } else {
                skip_field(wire_type, tag, &mut data, ctx.clone()).ok()?;
            }
        }
        Some(shot)
    }

    fn tracer(&self) -> Option<BulletTracer> {
        match self.tracer_replacement.as_slice() {
            [] => Some(BulletTracer::Primary),
            [assignment] => {
                // TracerAssignment must contain exactly field 1 (uint64), not
                // a pellet mask (even zero), repeated ID or unknown extension.
                let mut bytes = assignment.strip_prefix(&[0x08])?;
                let id = decode_varint(&mut bytes).ok()?;
                (bytes.is_empty()
                    && assignment.len() == 1 + encoded_len_varint(id)
                    && !matches!(id, 0 | u64::MAX))
                .then_some(BulletTracer::Assigned(id))
            }
            _ => None,
        }
    }

    fn candidate(&self) -> Option<BulletCandidate> {
        self.ability_as_bullet
            .then(|| self.single_tracer())
            .flatten()
    }

    fn npc_candidate(&self) -> Option<BulletCandidate> {
        if self.ability_as_bullet
            || self.fired_from_gun == Some(false)
            || self.shot_id.is_none()
            || self.ability_entity.is_some_and(|id| id != -1)
            || !self.tracer_replacement.is_empty()
        {
            return None;
        }
        self.single_tracer()
    }

    fn single_tracer(&self) -> Option<BulletCandidate> {
        let weapon_subclass_id = self.weapon_subclass_id?;
        // A single default tracer cannot stand in for per-pellet assignments.
        if matches!(weapon_subclass_id, 0 | u32::MAX)
            || self.bullets_override.is_some_and(|count| count > 1)
            || !self.tracer_additional.is_empty()
        {
            return None;
        }
        let overrides = [
            self.radius_override,
            self.speed_override,
            self.gravity_override,
        ];
        if overrides
            .into_iter()
            .flatten()
            .any(|value| !value.is_finite() || value < 0.)
        {
            return None;
        }
        Some(BulletCandidate {
            weapon_subclass_id,
            tracer: self.tracer()?,
            ability_entity: self
                .ability_entity
                .filter(|&id| id > 0 && entity_index(id as u32) == Some(id)),
            shot_id: self.shot_id,
            radius_override: self.radius_override.filter(|&value| value > 0.),
            speed_override: self.speed_override.filter(|&value| value > 0.),
            // Preserve explicit zero gravity separately from an absent override.
            gravity_override: self.gravity_override,
        })
    }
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
    #[prost(bool, optional, tag = "2")]
    heavy: Option<bool>,
}

impl MeleeHitMsg {
    fn victim_index(&self) -> Option<i32> {
        // The wire field is CEntityIndex, never a serial-bearing CEHandle.
        self.hit_entindex.filter(|index| (1..0x4000).contains(index))
    }
}

pub(in crate::ingest) fn shot_effect(
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<Effect> {
    let (shot, ability_as_bullet, _) = decode_shot(tick, data, pawn_slots)?;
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
) -> Option<(Effect, bool, Option<BulletCandidate>)> {
    let (shot, ability, candidate) = decode_fire(tick, data, pawn_slots)?;
    Some((shot, ability, candidate.filter(|_| ability)))
}

// The ordinary fallback remains unchanged. Only the live visitor can validate
// an NPC candidate against its entity lifetime and original muzzle commands.
pub(super) fn decode_fire(
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
) -> Option<(Effect, bool, Option<BulletCandidate>)> {
    let (shot, candidate) = match FireBullets::decode(data) {
        Ok(shot) => {
            let candidate = shot.candidate().or_else(|| shot.npc_candidate());
            (shot, candidate)
        }
        Err(_) => (FireBullets::decode_generic_only(data)?, None),
    };
    let origin = shot.origin?;
    let angles = shot.angles?;
    let position = [origin.x(), origin.y(), origin.z()];
    let angles = [angles.x(), angles.y()];
    if !position.into_iter().chain(angles).all(f32::is_finite) {
        return None;
    }
    // FireBullets carries an edict index, not an ehandle. A malformed high
    // word must not turn into a different shooter's valid low 14 bits.
    let shooter_idx = shot.shooter.filter(|&s| (1..0x4000).contains(&s));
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
        candidate,
    ))
}

pub(in crate::ingest) fn ability_effect(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
    pawn_handles: &HashMap<u32, u8>,
    world: WorldOrigin,
    is_visible: impl Fn(i32) -> bool,
) -> Option<Effect> {
    ability_effect_with(
        ctx, tick, data, pawn_slots, pawn_handles, world,
        |entities, pawn, handle, name| {
            super::animation::ability_use(entities, pawn, handle, name, is_visible)
        },
    )
}

pub(super) fn ability_effect_with(
    ctx: &Context,
    tick: i32,
    data: &[u8],
    pawn_slots: &HashMap<i32, (u8, u8)>,
    pawn_handles: &HashMap<u32, u8>,
    world: WorldOrigin,
    classify: impl FnOnce(
        &haste::entities::EntityContainer,
        &haste::entities::Entity,
        u32,
        Option<&str>,
    ) -> Option<EffectKind>,
) -> Option<Effect> {
    let ability = ImportantAbilityUsed::decode(data).ok()?;
    let entities = ctx.entities()?;
    let handle = ability.caster.filter(|&h| entity_index(h).is_some()).or(ability.player)?;
    let idx = entity_index(handle)?;
    let pawn = entities.get(&idx)?;
    // The slot map is from the last tick. Index reuse cannot transfer a cast
    // to the old slot before the next controller snapshot is processed.
    let &(slot, team) = pawn_slots.get(&idx)?;
    if pawn_handles.get(&handle) != Some(&slot) {
        return None;
    }
    let kind = classify(entities, pawn, handle, ability.ability_name.as_deref())?;
    Some(Effect {
        tick,
        kind,
        team,
        slot: Some(slot),
        target_slot: None,
        amount: 0,
        position: world.position(pawn)?,
        angles: pawn_angles(pawn, EYE_ANGLES, CAMERA_ANGLES),
        ability_name: ability.ability_name.map(Arc::from),
        shot: ShotDetails::default(),
    })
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
    let victim_idx = hit.victim_index()?;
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

#[cfg(test)]
mod tests {
    use super::{
        BulletCandidate, BulletTracer, Effect, EffectKind, FireBullets, HashMap, decode_shot,
    };
    use prost::Message as _;

    // Unmodified GE_FireBullets payload from 115804130.dem, tick 3761. Includes
    // both the ability subclass (15) and a different weapon_info_id (29).
    const ABILITY_SHOT: &[u8] =
        b"\x0a\x0f\x0d\x4b\x16\xad\xc3\x15\xee\xab\xdb\xc3\x1d\xef\x2a\xa0\x43\
        \x12\x0f\x0d\x00\x40\x20\x42\x15\x00\xc0\xbc\x41\x1d\x00\x00\x00\x00\
        \x20\xb3\xf0\xa8\xf0\x07\x28\x4c\x38\xaf\x17\x4d\x00\x00\x00\x00\
        \x72\x0f\x0d\x00\x00\x00\x00\x15\x00\x00\x00\x00\x1d\x00\x00\x00\x00\
        \x78\xcf\xef\x82\x09\x80\x01\x00\x95\x01\x00\x00\x00\x46\x98\x01\xb0\xc1\x06\
        \xc8\x01\x01\xd8\x01\x00\xe8\x01\x8f\xbd\xc2\xa1\x07";

    fn decode(data: &[u8]) -> (Effect, bool, Option<BulletCandidate>) {
        decode_shot(3761, data, &HashMap::from([(76, (2, 3))])).unwrap()
    }

    #[test]
    fn fire_bullets_carries_subclass_and_shot_identity_alongside_fallback() {
        let (effect, ability, candidate) = decode(ABILITY_SHOT);
        assert!(ability);
        assert_eq!(effect.kind, EffectKind::Ability);
        assert_eq!((effect.slot, effect.team), (Some(2), 3));
        assert_eq!(effect.position, [-346.17416, -439.3432, 320.33542]);
        assert_eq!(effect.angles, [40.0625, 23.59375]);
        assert_eq!(effect.shot.shooter, Some(76));
        assert_eq!(effect.shot.range, Some(8192.));
        assert_eq!(effect.shot.target, None);
        assert_eq!(
            candidate,
            Some(BulletCandidate {
                weapon_subclass_id: 18_921_423,
                tracer: BulletTracer::Primary,
                ability_entity: Some(2991),
                shot_id: Some(106_672),
                radius_override: None,
                speed_override: None,
                gravity_override: None,
            })
        );
    }

    #[test]
    fn fire_bullets_requires_ability_flag_and_valid_subclass() {
        let mut shot = FireBullets::decode(ABILITY_SHOT).unwrap();
        shot.ability_as_bullet = false;
        for (fired_from_gun, kind) in [(None, EffectKind::Shot), (Some(false), EffectKind::Ability)]
        {
            shot.fired_from_gun = fired_from_gun;
            let (effect, ability, candidate) = decode(&shot.encode_to_vec());
            assert_eq!(effect.kind, kind);
            assert!(!ability);
            assert!(candidate.is_none());
        }
        shot.ability_as_bullet = true;
        for id in [None, Some(0), Some(u32::MAX)] {
            shot.weapon_subclass_id = id;
            let (effect, ability, candidate) = decode(&shot.encode_to_vec());
            assert!(ability);
            assert_eq!(effect.kind, EffectKind::Ability);
            assert!(candidate.is_none());
        }
    }

    #[test]
    fn recorded_additional_tracer_is_not_a_pellet_mask_or_replacement() {
        use super::{CMsgQAngle, CMsgVector, decode_fire};
        use prost::bytes::Bytes;

        #[derive(prost::Message)]
        struct Assignment {
            #[prost(uint64, optional, tag = "1")]
            resource: Option<u64>,
            #[prost(uint32, optional, tag = "2")]
            mask: Option<u32>,
        }
        // Bundled t111975, wire packet 43/order 23. The nested tag 13
        // has exactly one ID and no mask. The ordinary shot is reconstructed
        // below from the trace's shared fields, not claimed as a full packet.
        let nested = &b"\x08\xb9\x82\xe3\xa7\xaa\x82\xf0\xe3\xca\x01"[..];
        let assignment = Assignment::decode(nested).unwrap();
        assert_eq!(
            assignment.resource,
            Some(crate::source2_resource::resource_id(
                "particles/weapon_fx/emp_bullets_tracer.vpcf"
            )),
        );
        assert_eq!(assignment.mask, None);
        let shot = FireBullets {
            origin: Some(CMsgVector {
                x: Some(7839.6396484375), y: Some(3523.28515625), z: Some(492.47711181640625),
                ..Default::default()
            }),
            angles: Some(CMsgQAngle {
                x: Some(7.34375), y: Some(129.625), z: Some(0.),
                ..Default::default()
            }),
            shooter: Some(77), ability_entity: Some(2846), fired_from_gun: Some(true),
            weapon_subclass_id: Some(816395058), shot_id: Some(1791616),
            tracer_additional: vec![Bytes::copy_from_slice(nested)],
            ..Default::default()
        };
        let (effect, ability, selected) = decode_fire(111975,&shot.encode_to_vec(), &HashMap::from([(77,(1,2))])).unwrap();
        assert_eq!(effect.kind, EffectKind::Shot);
        assert!(super::show_shot(&effect,ability,&HashMap::from([(77,(1,2))])));
        assert_eq!(effect.shot.shooter,Some(77));
        assert!(!ability && selected.is_none());

        // Re-use the exact nested bytes with the independent ability fixture:
        // even an unmasked additional graph never acts as a replacement.
        let mut ability_packet = FireBullets::decode(ABILITY_SHOT).unwrap();
        ability_packet.tracer_additional = shot.tracer_additional;
        let (effect, ability, selected) = decode(&ability_packet.encode_to_vec());
        assert_eq!(effect.kind, EffectKind::Ability);
        assert_eq!(effect.shot.shooter, Some(76));
        assert!(ability && selected.is_none());
    }

    #[test]
    fn fire_bullets_keeps_generic_effect_for_ambiguous_tracers_and_multi_shots() {
        // TracerAssignment { tracer_resource_id: 123, bullet_indicies: 1 }.
        for extra in [
            &[0x62, 4, 8, 123, 16, 1][..],       // masked replacement
            &[0x62, 4, 8, 123, 16, 0],           // explicit zero mask
            &[0x62, 4, 8, 123, 8, 123],          // duplicate ID
            &[0x62, 4, 8, 123, 24, 1],           // unknown field
            &[0x62, 2, 8, 0],                    // null resource
            &[0x62, 2, 8, 0x80],                 // unterminated ID
            &[0x62, 3, 8, 0xfb, 0],              // overlong ID
            &[0x62, 2, 8, 123, 0x62, 2, 8, 123], // repeated replacement
            &[0x62, 2, 8, 123, 0x6a, 0],         // additional, even empty
            &[0x62, 2, 8, 123, 0x58, 2],         // multi-pellet
            &[0x6a, 4, 8, 123, 16, 1],           // additional only
            &[0x58, 2],                          // bullets_override (11)
        ] {
            let (effect, ability, candidate) = decode(&[ABILITY_SHOT, extra].concat());
            assert!(ability);
            assert_eq!(effect.kind, EffectKind::Ability);
            assert_eq!(effect.shot.shooter, Some(76));
            assert!(candidate.is_none(), "{extra:?}");
        }
    }

    #[test]
    fn fire_bullets_keeps_generic_effect_for_malformed_tracer_contents() {
        for field in [0x62, 0x6a] {
            // A well-framed field containing an unterminated protobuf key.
            let (effect, ability, candidate) = decode(&[ABILITY_SHOT, &[field, 1, 0x80]].concat());
            assert!(ability);
            assert_eq!(effect.kind, EffectKind::Ability);
            assert_eq!(effect.shot.shooter, Some(76));
            assert!(candidate.is_none());
        }
    }

    #[test]
    fn fire_bullets_keeps_generic_cue_for_mistyped_sidecar_fields() {
        let (original, _, candidate) = decode(ABILITY_SHOT);
        assert!(candidate.is_some());
        for field in [0x60, 0x68] {
            // Tags 12/13 encoded as varints instead of length-delimited bytes.
            let wrong_wire = [field, 1];
            for packet in [
                [ABILITY_SHOT, &wrong_wire].concat(),
                [&wrong_wire[..], ABILITY_SHOT, &[0x62, 2, 8, 123]].concat(),
            ] {
                let (effect, ability, candidate) = decode(&packet);
                assert!(ability);
                assert_eq!(effect.kind, original.kind);
                assert_eq!((effect.slot, effect.team), (original.slot, original.team));
                assert_eq!(
                    (effect.position, effect.angles),
                    (original.position, original.angles)
                );
                assert_eq!(effect.shot.shooter, original.shot.shooter);
                assert_eq!(effect.shot.range, original.shot.range);
                assert!(candidate.is_none());
            }
        }
    }

    #[test]
    fn fire_bullets_does_not_salvage_truncated_outer_fields_or_mistyped_base_fields() {
        let slots = HashMap::from([(76, (2, 3))]);
        for suffix in [
            &[0x60, 1, 0x60, 0x80][..], // truncated varint after a recoverable field
            &[0x68, 1, 0x6a, 2, 0x08],  // truncated nested payload at the outer boundary
            &[0x60, 1, 0xca, 1, 0],     // mistyped ability_as_bullet (25)
        ] {
            assert!(decode_shot(3761, &[ABILITY_SHOT, suffix].concat(), &slots).is_none());
        }
    }

    #[test]
    fn recorded_replacements_keep_the_generic_cue_pending_exact_tracer_lookup() {
        // 116596729.dem, ticks 3849 and 6199. Same subclass, distinct tag 12.
        let fire = b"\x0a\x0f\x0d\xbd\x37\xd5\x42\x15\xe6\x3f\x96\x42\x1d\x13\x62\x48\x44\x12\
            \x0f\x0d\x00\x08\xae\x43\x15\x00\x10\xb5\x42\x1d\x00\x00\x00\x00\x20\x9a\
            \xbf\xd2\xd5\x04\x28\x4a\x38\xcf\x16\x4d\x00\x00\x00\x00\x62\x0b\x08\xe3\
            \x8c\xa4\x99\xda\xd7\xa2\xcc\x9f\x01\x72\x0f\x0d\x00\x00\x00\x00\x15\x00\
            \x00\x00\x00\x1d\x00\x00\x00\x00\x78\xc7\xc1\xd4\xad\x04\x80\x01\x00\x95\
            \x01\x00\x00\x00\x46\x98\x01\xe0\xd5\x06\xc8\x01\x01\xd8\x01\x00\xe8\x01\
            \xc7\x9f\xdf\xe7\x02";
        let barrier = b"\x0a\x0f\x0d\xb2\xc7\xda\xc2\x15\x70\x73\x65\x44\x1d\x05\x7a\xd5\x43\x12\
            \x0f\x0d\x00\xb0\xb3\x43\x15\x00\x00\xac\x42\x1d\x00\x00\x00\x00\x20\xf7\
            \xb2\xd2\xdb\x05\x28\x4a\x38\xcf\x16\x4d\x00\x00\x00\x00\x62\x0b\x08\xc1\
            \xd6\xf5\xb9\xfd\xbc\xe3\xc4\x8d\x01\x72\x0f\x0d\x00\x00\x00\x00\x15\x00\
            \x00\x00\x00\x1d\x00\x00\x00\x00\x78\xc7\xc1\xd4\xad\x04\x80\x01\x00\x95\
            \x01\x00\x00\x00\x46\x98\x01\xc0\xfb\x08\xc8\x01\x01\xd8\x01\x00\xe8\x01\
            \xc7\x9f\xdf\xe7\x02";
        for (tick, packet, shot_id, id) in [
            (3849, &fire[..], 109_280, 0x9f98_8abd_a329_0663),
            (6199, &barrier[..], 146_880, 0x8d89_8de7_d73d_6b41),
        ] {
            let (effect, ability, candidate) =
                decode_shot(tick, packet, &HashMap::from([(74, (2, 3))])).unwrap();
            assert!(ability);
            assert_eq!(effect.kind, EffectKind::Ability);
            assert_eq!(effect.shot.shooter, Some(74));
            let candidate = candidate.unwrap();
            assert_eq!(candidate.weapon_subclass_id, 1_169_498_311);
            assert_eq!(candidate.ability_entity, Some(2895));
            assert_eq!(candidate.shot_id, Some(shot_id));
            assert_eq!(candidate.tracer, BulletTracer::Assigned(id));
        }
    }

    #[test]
    fn fire_bullets_preserves_overrides_including_explicit_zero_gravity() {
        let mut data = ABILITY_SHOT.to_vec();
        for (tag, value) in [(0xad, 8.0_f32), (0xb5, 1200.), (0xbd, 0.)] {
            data.extend([tag, 1]);
            data.extend(value.to_le_bytes());
        }
        let candidate = decode(&data).2.unwrap();
        assert_eq!(candidate.radius_override, Some(8.));
        assert_eq!(candidate.speed_override, Some(1200.));
        assert_eq!(candidate.gravity_override, Some(0.));

        let mut shot = FireBullets::decode(ABILITY_SHOT).unwrap();
        shot.radius_override = Some(0.);
        shot.speed_override = Some(0.);
        shot.gravity_override = Some(0.5);
        let candidate = decode(&shot.encode_to_vec()).2.unwrap();
        assert_eq!(candidate.radius_override, None);
        assert_eq!(candidate.speed_override, None);
        assert_eq!(candidate.gravity_override, Some(0.5));
    }

    #[test]
    fn fire_bullets_rejects_bad_overrides_without_losing_fallback() {
        for (tag, value) in [(0xad, -1.0_f32), (0xb5, f32::NAN), (0xbd, f32::INFINITY)] {
            let mut data = ABILITY_SHOT.to_vec();
            data.extend([tag, 1]);
            data.extend(value.to_le_bytes());
            let (effect, _, candidate) = decode(&data);
            assert_eq!(effect.kind, EffectKind::Ability);
            assert!(candidate.is_none());
        }
    }
}
