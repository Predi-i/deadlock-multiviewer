//! Single-tracer ability bullets have no projectile entity. Feed their launch
//! samples through the normal projectile path, never manufacture a hit or burst.

mod npc;

#[cfg(test)]
mod recorded_remove_census;

use super::{
    abilities_vdata::{AbilityBulletTravel, BulletTracer},
    entities::entity_index,
    events::{BulletCandidate, decode_fire, show_shot},
    particles::ParticleMessage,
};
use crate::{
    TICKS_PER_SECOND,
    match_state::{
        Effect,
        projectiles::{ABILITY_BULLET_INDICES, Projectile, ProjectileAppearance, ProjectileParticle},
    },
};
use bevy::math::Vec3;
use prost::Message as _;
use std::collections::HashMap;

// citadel_gameevents.proto: GE_RemoveBullet / CMsgRemoveBullet.
pub(super) const REMOVE_BULLET: u32 = 466;

#[derive(prost::Message)]
struct RemoveBullet {
    #[prost(int32, optional, tag = "1")]
    shooter: Option<i32>,
    #[prost(uint32, optional, tag = "2")]
    shot_id: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    bullet_index: Option<u32>,
}

// Bound memory even on malformed streams.
const FIRST_INDEX: i32 = ABILITY_BULLET_INDICES.start;
const MAX_FLIGHTS: usize = (ABILITY_BULLET_INDICES.end - FIRST_INDEX) as usize;
const MAX_PENDING_CREATES: usize = 256;
const MAX_PENDING_REMOVALS: usize = 256;
// Same preview horizon as the generic tracer in scene/effects.rs. A gravity
// scale alone is not an acceleration: the replay supplies no verified base
// bullet gravity here. Show only the first-order launch segment in that case.
const PREVIEW_TICKS: f32 = 10.0;

struct Flight {
    owner: u32,
    shot_id: Option<u32>,
    ability_entity: Option<i32>,
    explode: Option<u64>,
    launch: Projectile,
    step: Vec3,
    duration_ticks: f32,
    finished: bool,
}

impl Flight {
    fn age(&self, tick: i32) -> f32 {
        tick.saturating_sub(self.launch.visible_since) as f32
    }
}

#[derive(Default)]
pub(super) struct BulletTravel {
    flights: Vec<Flight>,
    npcs: npc::Pending,
    creates: Vec<(u32, u64)>,
    creates_overflow: bool,
    removals: Vec<(i32, u32)>,
    serial: u32,
    tick: Option<i32>,
}

impl BulletTravel {
    fn advance(&mut self, tick: i32) {
        if self.tick == Some(tick) {
            return;
        }
        if self.tick.is_some_and(|last| tick < last) {
            *self = Self::default();
        } else {
            self.finish_tick();
        }
        self.npcs.clear();
        self.tick = Some(tick);
        self.flights.retain(|f| f.age(tick) < f.duration_ticks);
    }

    pub(super) fn end_tick(&mut self, tick: i32) {
        self.advance(tick);
        self.finish_tick();
    }

    pub(super) fn remove_pawn(&mut self, index: i32, pawn_handles: &mut HashMap<u32, u8>) {
        // The roster is refreshed at tick end. Invalidate full handles now
        // so a same-tick launch cannot bind to a deleted pawn's old serial.
        pawn_handles.retain(|&handle, _| entity_index(handle) != Some(index));
        self.flights
            .retain(|f| entity_index(f.owner) != Some(index));
        self.creates
            .retain(|&(owner, _)| entity_index(owner) != Some(index));
        self.removals.retain(|&(shooter, _)| shooter != index);
    }

    pub(super) fn fire(
        &mut self,
        tick: i32,
        data: &[u8],
        pawn_slots: &HashMap<i32, (u8, u8)>,
        pawn_handles: &HashMap<u32, u8>,
        tick_interval: f32,
        lookup: impl FnOnce(u32, BulletTracer) -> Option<AbilityBulletTravel>,
    ) -> Option<Effect> {
        let (mut shot, ability, candidate) = decode_fire(tick, data, pawn_slots)?;
        if !show_shot(&shot, ability, pawn_slots) {
            self.advance(tick);
            self.npcs.observe_shot(shot, candidate);
            return None;
        }
        if ability
            && let Some(candidate) = candidate
            && let Some(authored) = lookup(candidate.weapon_subclass_id, candidate.tracer)
        {
            self.launch(&mut shot, candidate, authored, pawn_handles, tick_interval);
        }
        Some(shot)
    }

    fn launch(
        &mut self,
        shot: &mut Effect,
        candidate: BulletCandidate,
        authored: AbilityBulletTravel,
        pawn_handles: &HashMap<u32, u8>,
        tick_interval: f32,
    ) {
        self.advance(shot.tick);
        let (Some(shooter), Some(slot)) = (shot.shot.shooter, shot.slot) else {
            return;
        };
        // Require an unambiguous full handle. A recycled pawn index alone is
        // not enough to associate a future ParticleManager creation.
        let mut owners = pawn_handles
            .iter()
            .filter(|&(&handle, _)| entity_index(handle) == Some(shooter));
        let (Some((&owner, &owner_slot)), None) = (owners.next(), owners.next()) else {
            return;
        };
        if owner_slot != slot {
            return;
        }
        self.insert_flight(shot, candidate, authored, owner, tick_interval);
    }

    fn insert_flight(
        &mut self,
        shot: &mut Effect,
        candidate: BulletCandidate,
        authored: AbilityBulletTravel,
        owner: u32,
        tick_interval: f32,
    ) {
        if candidate.shot_id.is_some()
            && self.flights.iter().any(|f| {
                f.launch.visible_since == shot.tick
                    && f.owner == owner
                    && f.shot_id == candidate.shot_id
                    && f.ability_entity == candidate.ability_entity
                    && f.launch.appearance.particle.fallback() == Some(authored.particle)
            })
        {
            shot.shot.shooter = None;
            return;
        }
        if self.flights.len() == MAX_FLIGHTS {
            return;
        }

        let speed = candidate.speed_override.unwrap_or(authored.speed);
        let interval = if tick_interval.is_finite() && tick_interval > 0.0 {
            tick_interval
        } else {
            1.0 / TICKS_PER_SECOND as f32
        };
        let stride = speed * interval;
        if !stride.is_finite() || stride <= 0.0 {
            return;
        }
        let [pitch, yaw] = shot.angles;
        let (sp, cp) = pitch.to_radians().sin_cos();
        let (sy, cy) = yaw.to_radians().sin_cos();
        let direction = Vec3::new(cp * cy, cp * sy, -sp);
        let origin = Vec3::from_array(shot.position);
        // A target is a distance bound, not proof of contact. Use the same
        // forward cone as the ordinary tracer, preserving packet launch angles.
        let target = shot
            .shot
            .target
            .map(|p| Vec3::from_array(p) - origin)
            .filter(|offset| offset.normalize_or_zero().dot(direction) > 0.96)
            .map(|offset| offset.length());
        let range = shot.shot.range.into_iter().chain(target).reduce(f32::min);
        let gravity = candidate.gravity_override.unwrap_or(authored.gravity_scale);
        let duration_ticks = match range {
            // Even straight flights have no collision query here: keep at most
            // one second of unconfirmed motion rather than an unbounded trail.
            Some(limit) if gravity == 0.0 => (limit / stride).min(TICKS_PER_SECOND as f32),
            Some(limit) => (limit / stride).min(PREVIEW_TICKS),
            None => PREVIEW_TICKS,
        };
        let step = direction * stride;
        if duration_ticks <= 0.0 || !(origin + step * duration_ticks).is_finite() {
            return;
        }

        // Fill a vacant synthetic slot while preserving the strict sort order
        // required by Projectile::interpolate. Reuse never reuses a launch ID.
        let slot = self
            .flights
            .iter()
            .enumerate()
            .position(|(i, f)| f.launch.entity_index != FIRST_INDEX + i as i32)
            .unwrap_or(self.flights.len());
        self.serial = self.serial.wrapping_add(1);
        let launch = Projectile {
            entity_index: FIRST_INDEX + slot as i32,
            serial: self.serial,
            visible_since: shot.tick,
            appearance: ProjectileAppearance {
                model: None,
                particle: ProjectileParticle::Fallback(authored.particle),
            },
            position: shot.position,
            rotation: Some([pitch, yaw, 0.0]),
            scale: None,
            radius: candidate.radius_override,
            width: None,
        };
        self.flights.insert(
            slot,
            Flight {
                owner,
                shot_id: candidate.shot_id,
                ability_entity: candidate.ability_entity,
                explode: authored.explode_particle,
                launch,
                step,
                duration_ticks,
                finished: false,
            },
        );
        // Timeline queues anonymous Ability shots as generic tracers iff
        // shooter is present. Retain the event, slot, range and target.
        shot.shot.shooter = None;
    }

    fn mark_unique(flights: &mut [Flight], matches: impl Fn(&Flight) -> bool) {
        let mut matching = flights.iter_mut().filter(|f| matches(f));
        if let (Some(flight), None) = (matching.next(), matching.next()) {
            flight.finished = true;
        }
    }

    pub(super) fn particle(
        &mut self,
        tick: i32,
        packet: &ParticleMessage,
        pawn_handles: &HashMap<u32, u8>,
    ) {
        if !matches!(packet.kind, 0 | 5 | 7 | 9) || packet.index.is_none() {
            return;
        }
        self.advance(tick);
        self.npcs.observe_packet(packet);
        if packet.kind != 0 {
            return;
        }
        if let Some(create) = &packet.create
            && let Some(owner) = create.owner
            && (pawn_handles.contains_key(&owner) || self.flights.iter().any(|f| f.owner == owner))
            && !self.creates.contains(&(owner, create.resource))
        {
            if self.creates.len() == MAX_PENDING_CREATES {
                self.creates_overflow = true;
            } else {
                self.creates.push((owner, create.resource));
            }
        }
    }

    // At a visibility boundary, settle this owner's signals against the old
    // flights only. At tick close, settle all remaining owners together.
    fn resolve_ends(&mut self, departing: Option<i32>) {
        // CREATE and RemoveBullet can precede FireBullets within the tick.
        // A flight ended by another signal still participates in determining
        // ambiguity; two signals must not terminate two casts by elimination.
        for (shooter, id) in self
            .removals
            .extract_if(.., |(shooter, _)| departing.is_none_or(|i| i == *shooter))
        {
            Self::mark_unique(&mut self.flights, |f| {
                entity_index(f.owner) == Some(shooter) && f.shot_id == Some(id)
            });
        }
        for (owner, resource) in self
            .creates
            .extract_if(.., |(owner, _)| departing.is_none() || entity_index(*owner) == departing)
        {
            Self::mark_unique(&mut self.flights, |f| {
                owner == f.owner
                    && (f.explode == Some(resource)
                        || f.launch.appearance.particle.fallback() == Some(resource))
            });
        }
    }

    fn finish_tick(&mut self) {
        self.resolve_ends(None);
        if std::mem::take(&mut self.creates_overflow) {
            // An unbuffered native CREATE could duplicate a prediction.
            // Native particles still render; only predictions are lost.
            self.flights.clear();
        } else {
            self.flights.retain(|f| !f.finished);
        }
    }

    pub(super) fn remove_bullet(&mut self, tick: i32, data: &[u8]) {
        let Ok(removal) = RemoveBullet::decode(data) else {
            return;
        };
        let (Some(shooter), Some(id)) = (removal.shooter, removal.shot_id) else {
            return;
        };
        if removal.bullet_index != Some(0)
            || shooter <= 0
            || entity_index(shooter as u32) != Some(shooter)
        {
            return;
        }
        self.advance(tick);
        // Ignore excess identities rather than ending unrelated predictions.
        if self.removals.len() < MAX_PENDING_REMOVALS && !self.removals.contains(&(shooter, id)) {
            self.removals.push((shooter, id));
        }
    }

    pub(super) fn append_samples(&self, tick: i32, projectiles: &mut Vec<Projectile>) {
        debug_assert_eq!(self.tick, Some(tick));
        projectiles.extend(self.flights.iter().map(|f| Projectile {
            position: (Vec3::from_array(f.launch.position) + f.step * f.age(tick)).to_array(),
            ..f.launch
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ingest::source2::particles::Create, match_state::EffectKind};

    // 115804130.dem t3761: retained fields 1/2/5/7/15/18/19/25; the event
    // decoder tests cover the full packet. No game installation required.
    const SHOT: &[u8] = b"\x0a\x0f\x0d\x4b\x16\xad\xc3\x15\xee\xab\xdb\xc3\x1d\xef\x2a\xa0\x43\
        \x12\x0f\x0d\x00\x40\x20\x42\x15\x00\xc0\xbc\x41\x1d\x00\x00\x00\x00\
        \x28\x4c\x38\xaf\x17\x78\xcf\xef\x82\x09\x95\x01\x00\x00\x00\x46\
        \x98\x01\xb0\xc1\x06\xc8\x01\x01";
    const OWNER: u32 = 8_880_204;
    const EXPLODE: u64 = 0xbcb0_6bba_ea11_ce64;
    const WEAPON: AbilityBulletTravel = AbilityBulletTravel {
        particle: 0x343d_7aa4_58bd_6b29,
        speed: 1600.,
        gravity_scale: 1.,
        explode_particle: Some(EXPLODE),
    };

    fn fire_with_owners(
        travel: &mut BulletTravel,
        tick: i32,
        packet: &[u8],
        slot: u8,
        owners: &HashMap<u32, u8>,
    ) -> Effect {
        travel
            .fire(
                tick,
                packet,
                &HashMap::from([(76, (slot, 3))]),
                owners,
                1. / 64.,
                |id, tracer| {
                    (id == 18_921_423 && tracer == BulletTracer::Primary).then_some(WEAPON)
                },
            )
            .unwrap()
    }

    fn fire(travel: &mut BulletTravel, tick: i32, packet: &[u8]) -> Effect {
        fire_with_owners(travel, tick, packet, 2, &HashMap::from([(OWNER, 2)]))
    }

    fn particle(travel: &mut BulletTravel, tick: i32, packet: &ParticleMessage) {
        travel.particle(tick, packet, &HashMap::from([(OWNER, 2)]));
    }

    fn samples(travel: &mut BulletTravel, tick: i32) -> Vec<Projectile> {
        travel.end_tick(tick);
        let mut out = Vec::new();
        travel.append_samples(tick, &mut out);
        out
    }

    fn create(resource: u64, owner: Option<u32>) -> ParticleMessage {
        ParticleMessage {
            index: Some(966),
            create: Some(Create {
                resource,
                owner,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn remove(shooter: i32, shot_id: u32, bullet_index: u32) -> Vec<u8> {
        RemoveBullet {
            shooter: Some(shooter),
            shot_id: Some(shot_id),
            bullet_index: Some(bullet_index),
        }
        .encode_to_vec()
    }

    #[test]
    fn packet_launch_moves_until_a_fresh_owned_create_without_a_second_tracer() {
        let mut travel = BulletTravel::default();
        let event = fire(&mut travel, 3761, SHOT);
        assert_eq!(event.kind, EffectKind::Ability);
        assert_eq!((event.slot, event.team), (Some(2), 3));
        assert_eq!(event.shot.shooter, None);
        assert_eq!(event.shot.range, Some(8192.));
        let launch = samples(&mut travel, 3761)[0];
        assert_eq!(launch.position, event.position);
        assert_eq!(launch.rotation, Some([40.0625, 23.59375, 0.]));
        assert_eq!(launch.visible_since, 3761);
        assert_eq!(launch.appearance.particle.fallback(), Some(WEAPON.particle));
        assert!(launch.entity_index > 0x3fff);
        particle(&mut travel, 3762, &create(EXPLODE, None));
        particle(&mut travel, 3762, &create(EXPLODE, Some(OWNER + (1 << 14))));
        particle(&mut travel, 3763, &create(EXPLODE + 1, Some(OWNER)));
        let moving = samples(&mut travel, 3764)[0];
        assert_eq!(moving.identity(), launch.identity());
        let expected = Vec3::new(-293.57178, -416.36862, 272.0637);
        assert!(Vec3::from_array(moving.position).distance(expected) < 0.001);
        let mut burst = create(EXPLODE, Some(OWNER));
        particle(&mut travel, 3765, &burst);
        assert!(samples(&mut travel, 3765).is_empty());

        fire(&mut travel, 3766, SHOT);
        burst.kind = 9;
        particle(&mut travel, 3766, &burst);
        let next = samples(&mut travel, 3766)[0];
        assert_ne!(launch.identity(), next.identity());
        particle(&mut travel, 3767, &create(WEAPON.particle, Some(OWNER)));
        assert!(samples(&mut travel, 3767).is_empty());
    }

    #[test]
    fn recorded_particle_supersedes_prediction_on_either_side_of_fire_bullets() {
        let native = create(WEAPON.particle, Some(OWNER));
        for create_first in [true, false] {
            let mut travel = BulletTravel::default();
            if create_first {
                particle(&mut travel, 1, &native);
            }
            assert!(fire(&mut travel, 1, SHOT).shot.shooter.is_none());
            if !create_first {
                particle(&mut travel, 1, &native);
            }
            assert!(samples(&mut travel, 1).is_empty());
            assert!(samples(&mut travel, 2).is_empty());
        }
        let mut travel = BulletTravel::default();
        particle(&mut travel, 1, &create(EXPLODE, Some(OWNER)));
        fire(&mut travel, 2, SHOT);
        assert_eq!(samples(&mut travel, 2).len(), 1);
    }

    #[test]
    fn remove_bullet_matches_on_either_side_of_fire_bullets() {
        let removal = remove(76, 106_672, 0);
        for remove_first in [false, true] {
            let mut travel = BulletTravel::default();
            if remove_first {
                travel.remove_bullet(1, &removal);
            }
            assert!(fire(&mut travel, 1, SHOT).shot.shooter.is_none());
            if !remove_first {
                travel.remove_bullet(1, &removal);
            }
            assert_eq!(
                samples(&mut travel, 1).len(),
                0,
                "remove_first={remove_first}"
            );
            assert!(samples(&mut travel, 2).is_empty());
        }
    }

    #[test]
    fn same_shot_id_on_two_owners_retires_only_the_explicit_shooter() {
        let removal = remove(76, 106_672, 0);
        // Independent pawn index and wire serial, same recorded shot_id.
        let other_owner = OWNER + (1 << 14) + 1;
        let owners = HashMap::from([(OWNER, 2), (other_owner, 4)]);
        let slots = HashMap::from([(76, (2, 3)), (77, (4, 3))]);
        let other = [SHOT, &b"\x28\x4d"[..]].concat();
        for remove_first in [false, true] {
            let mut travel = BulletTravel::default();
            if remove_first {
                travel.remove_bullet(1, &removal);
            }
            for bytes in [SHOT, &other] {
                let effect = travel
                    .fire(1, bytes, &slots, &owners, 1. / 64., |_, _| Some(WEAPON))
                    .unwrap();
                assert!(effect.shot.shooter.is_none());
            }
            assert_eq!(travel.flights.len(), 2);
            assert_eq!((travel.flights[0].owner, travel.flights[1].owner), (OWNER, other_owner));
            assert!(travel.flights.iter().all(|f| f.shot_id == Some(106_672)));
            let other_identity = travel.flights[1].launch.identity();
            if !remove_first {
                travel.remove_bullet(1, &removal);
            }
            let surviving = samples(&mut travel, 1);
            assert_eq!(surviving.len(), 1);
            assert_eq!(surviving[0].identity(), other_identity);
            assert_eq!(travel.flights[0].owner, other_owner);
        }
    }

    #[test]
    fn remove_bullet_does_not_cross_identity_tick_or_pawn_boundaries() {
        let removal = remove(76, 106_672, 0);
        let mut travel = BulletTravel::default();
        travel.remove_bullet(1, &removal);
        travel.remove_bullet(2, &remove(77, 106_672, 0));
        travel.remove_bullet(2, &remove(76, 7, 0));
        travel.remove_bullet(2, &remove(76, 106_672, 1));
        fire(&mut travel, 2, SHOT);
        assert_eq!(samples(&mut travel, 2).len(), 1);

        let mut travel = BulletTravel::default();
        travel.remove_bullet(2, &removal);
        fire(&mut travel, 1, SHOT);
        assert_eq!(samples(&mut travel, 1).len(), 1);

        let mut travel = BulletTravel::default();
        let mut owners = HashMap::from([(OWNER, 2)]);
        travel.remove_bullet(1, &removal);
        travel.remove_pawn(76, &mut owners);
        owners.insert(OWNER + (1 << 14), 2);
        fire_with_owners(&mut travel, 1, SHOT, 2, &owners);
        assert_eq!(samples(&mut travel, 1).len(), 1);
    }

    #[test]
    fn remove_bullet_bounds_distinct_identities_per_tick() {
        let mut travel = BulletTravel::default();
        let duplicate = remove(76, 7, 0);
        for _ in 0..MAX_PENDING_REMOVALS {
            travel.remove_bullet(1, &duplicate);
        }
        travel.remove_bullet(1, &remove(76, 106_672, 0));
        assert_eq!(travel.removals.len(), 2);
        for id in 0..MAX_PENDING_REMOVALS as u32 {
            travel.remove_bullet(1, &remove(77, id, 0));
        }
        assert_eq!(travel.removals.len(), MAX_PENDING_REMOVALS);
        fire(&mut travel, 1, SHOT);
        fire(&mut travel, 1, &[SHOT, &[0x98, 1, 8]].concat());
        assert_eq!(samples(&mut travel, 1).len(), 1);
        assert!(travel.removals.is_empty());
    }

    #[test]
    fn remove_bullet_waits_for_all_casts_before_deciding_uniqueness() {
        let mut travel = BulletTravel::default();
        fire(&mut travel, 1, SHOT);
        travel.remove_bullet(2, &remove(76, 106_672, 0));
        fire(&mut travel, 2, SHOT);
        assert_eq!(samples(&mut travel, 2).len(), 2);
    }

    #[test]
    fn overlapping_casts_need_an_unambiguous_end_and_keep_sorted_unique_ids() {
        let mut travel = BulletTravel::default();
        fire(&mut travel, 1, SHOT);
        fire(&mut travel, 1, SHOT);
        let other = [SHOT, &[0x98, 1, 7]].concat();
        fire(&mut travel, 2, &other);
        particle(&mut travel, 3, &create(EXPLODE, Some(OWNER)));
        let both = samples(&mut travel, 3);
        assert_eq!(both.len(), 2);
        travel.remove_bullet(3, &remove(77, 7, 0));
        travel.remove_bullet(3, &remove(76, 8, 0));
        travel.remove_bullet(3, &remove(76, 7, 1));
        assert_eq!(samples(&mut travel, 3).len(), 2);
        travel.remove_bullet(3, &remove(76, 106_672, 0));
        // Two independent end signals can refer to the same cast. The
        // tagged removal must not make the owned burst match the other.
        particle(&mut travel, 3, &create(EXPLODE, Some(OWNER)));
        assert_eq!(samples(&mut travel, 3)[0].identity(), both[1].identity());
        fire(&mut travel, 4, SHOT);
        let new = samples(&mut travel, 4);
        assert!(new[0].entity_index < new[1].entity_index);
        assert_ne!(new[0].identity(), both[0].identity());
        assert_eq!(new[1].identity(), both[1].identity());
        travel.remove_pawn(76, &mut HashMap::from([(OWNER, 2)]));
        assert!(samples(&mut travel, 4).is_empty());
    }

    #[test]
    fn range_overrides_expiry_and_rewind_bound_unconfirmed_motion() {
        let mut travel = BulletTravel::default();
        let mut packet = SHOT.to_vec();
        for (tag, value) in [(0x95, 160.0_f32), (0xad, 8.), (0xb5, 640.), (0xbd, 0.)] {
            packet.extend([tag, 1]);
            packet.extend(value.to_le_bytes());
        }
        let start = fire(&mut travel, 10, &packet);
        let last = samples(&mut travel, 25)[0];
        assert_eq!(last.radius, Some(8.));
        let distance = Vec3::from_array(start.position).distance(Vec3::from_array(last.position));
        assert!((distance - 150.).abs() < 0.001);
        assert!(samples(&mut travel, 26).is_empty());
        fire(&mut travel, 27, SHOT);
        assert!(samples(&mut travel, 37).is_empty());
        fire(&mut travel, 40, SHOT);
        assert_eq!(samples(&mut travel, 41).len(), 1);
        assert!(samples(&mut travel, 39).is_empty());
        assert!(samples(&mut travel, 41).is_empty());
    }

    #[test]
    fn another_weapon_with_no_explode_resource_uses_its_own_tracer_and_target_bound() {
        // Synthetic Chrono Pulse packet: zero origin and angles, no max_range,
        // no shot ID, target [50, 0, 0]. The target is not an impact event.
        let packet = b"\x0a\x00\x12\x00\x28\x4c\x78\xdf\x86\xfc\x1b\xc8\x01\x01\
            \xf2\x01\x05\x0d\x00\x00\x48\x42";
        let mut travel = BulletTravel::default();
        let chrono = AbilityBulletTravel {
            particle: 0xcca2_4305_4bb9_f082,
            explode_particle: None,
            ..WEAPON
        };
        let shot = travel
            .fire(
                1,
                packet,
                &HashMap::from([(76, (2, 3))]),
                &HashMap::from([(OWNER, 2)]),
                0.,
                |id, tracer| {
                    (id == 58_655_583 && tracer == BulletTracer::Primary).then_some(chrono)
                },
            )
            .unwrap();
        assert_eq!(shot.shot.target, Some([50., 0., 0.]));
        particle(&mut travel, 2, &create(EXPLODE, Some(OWNER)));
        let projectile = samples(&mut travel, 2)[0];
        assert_eq!(projectile.appearance.particle.fallback(), Some(chrono.particle));
        assert_eq!(projectile.position, [25., 0., 0.]);
        assert!(samples(&mut travel, 3).is_empty());
    }

    #[test]
    fn assigned_travel_never_falls_back_to_primary_or_extends_the_preview() {
        let packet = [SHOT, &[0x62, 2, 8, 123]].concat();
        let mut travel = BulletTravel::default();
        // A primary-only lookup still cannot promote this packet.
        assert_eq!(fire(&mut travel, 1, &packet).shot.shooter, Some(76));
        assert!(samples(&mut travel, 1).is_empty());

        let launch = |travel: &mut BulletTravel, tick| {
            travel
                .fire(
                    tick,
                    &packet,
                    &HashMap::from([(76, (2, 3))]),
                    &HashMap::from([(OWNER, 2)]),
                    1. / 64.,
                    |id, tracer| {
                        assert_eq!((id, tracer), (18_921_423, BulletTracer::Assigned(123)));
                        Some(AbilityBulletTravel {
                            particle: 123,
                            explode_particle: Some(456),
                            ..WEAPON
                        })
                    },
                )
                .unwrap()
        };
        assert_eq!(launch(&mut travel, 2).shot.shooter, None);
        assert_eq!(samples(&mut travel, 2)[0].appearance.particle.fallback(), Some(123));
        particle(&mut travel, 3, &create(EXPLODE, Some(OWNER)));
        assert_eq!(samples(&mut travel, 3).len(), 1);
        particle(&mut travel, 4, &create(456, Some(OWNER)));
        assert!(samples(&mut travel, 4).is_empty());
        launch(&mut travel, 5);
        assert_eq!(samples(&mut travel, 14).len(), 1);
        assert!(samples(&mut travel, 15).is_empty());
    }

    #[test]
    fn ordinary_unknown_ambiguous_and_overflow_shots_keep_the_generic_cue() {
        let mut travel = BulletTravel::default();
        for suffix in [&[0xc8, 1, 0][..], &[0x78, 42], &[0x62, 0]] {
            let effect = fire(&mut travel, 1, &[SHOT, suffix].concat());
            assert_eq!(effect.shot.shooter, Some(76));
        }
        let ambiguous = HashMap::from([(OWNER, 2), (OWNER + (1 << 14), 3)]);
        let fallback = fire_with_owners(&mut travel, 1, SHOT, 3, &ambiguous);
        assert_eq!(fallback.shot.shooter, Some(76));
        assert!(samples(&mut travel, 1).is_empty());
        for id in 0..MAX_FLIGHTS as u8 {
            let shot = fire(&mut travel, 2, &[SHOT, &[0x98, 1, id]].concat());
            assert!(shot.shot.shooter.is_none());
        }
        assert_eq!(fire(&mut travel, 2, SHOT).shot.shooter, Some(76));
        assert_eq!(samples(&mut travel, 2).len(), MAX_FLIGHTS);
    }

    #[test]
    fn same_tick_pawn_deletion_invalidates_only_travel_ownership() {
        let mut travel = BulletTravel::default();
        let mut owners = HashMap::from([(OWNER, 2), (OWNER + 1, 4)]);
        fire_with_owners(&mut travel, 1, SHOT, 2, &owners);
        travel.remove_pawn(76, &mut owners);
        assert_eq!(owners, HashMap::from([(OWNER + 1, 4)]));
        let generic = fire_with_owners(&mut travel, 1, SHOT, 2, &owners);
        assert_eq!(generic.kind, EffectKind::Ability);
        assert_eq!(generic.shot.shooter, Some(76));
        assert_eq!(generic.slot, Some(2));
        let gun = fire_with_owners(&mut travel, 1, &[SHOT, &[0xc8, 1, 0]].concat(), 2, &owners);
        assert_eq!(gun.kind, EffectKind::Shot);
        assert_eq!(gun.shot.shooter, Some(76));
        assert!(samples(&mut travel, 1).is_empty());

        owners.insert(OWNER + (1 << 14), 2);
        fire_with_owners(&mut travel, 2, SHOT, 2, &owners);
        travel.particle(2, &create(EXPLODE, Some(OWNER)), &owners);
        assert_eq!(samples(&mut travel, 2).len(), 1);
    }

    #[test]
    fn recorded_removal_retains_shooter_shot_and_pellet_not_a_hit() {
        // 90433228.dem t1571 (450) and t1597 (466), no impact fields.
        let launch = b"\x0a\x0f\x0d\x93\x93\x63\xc2\x15\x9b\xde\xfb\x42\x1d\xf2\x78\x3a\x44\x12\
            \x0f\x0d\x00\x00\x5a\x41\x15\x00\xd8\x90\x43\x1d\x00\x00\x00\x00\x20\xb4\
            \xe2\x81\x9a\x03\x28\x5f\x38\x86\x15\x4d\x00\x00\x00\x00\x72\x0f\x0d\x00\
            \x00\x00\x00\x15\x00\x00\x00\x00\x1d\x00\x00\x00\x00\x78\xad\xb3\xb2\x97\
            \x07\x80\x01\x00\x95\x01\x47\xa3\x93\x44\x98\x01\xf0\xc9\x02\xa0\x01\x00\
            \xc8\x01\x01";
        let removal = b"\x08\x5f\x10\xf0\xc9\x02\x18\x00";
        let shot = super::super::events::decode_shot(1571, launch, &HashMap::from([(95, (2, 3))]))
            .unwrap();
        let candidate = shot.2.unwrap();
        let m = RemoveBullet::decode(&removal[..]).unwrap();
        assert_eq!(
            (shot.0.shot.shooter, candidate.shot_id),
            (m.shooter, m.shot_id)
        );
        assert_eq!(
            (m.shooter, m.shot_id, m.bullet_index),
            (Some(95), Some(42224), Some(0))
        );
        let mut b = BulletTravel::default();
        // A truncated optional field is invalid, and an absent field is not
        // evidence for pellet zero. Both must leave the pending list empty.
        for suffix in [1, 2] {
            b.remove_bullet(1597, &removal[..removal.len() - suffix]);
            assert!(b.removals.is_empty());
        }
        assert_eq!(
            RemoveBullet::decode(&removal[..removal.len() - 2])
                .unwrap()
                .bullet_index,
            None
        );
        b.remove_bullet(1597, removal);
        assert_eq!(b.removals, [(95, 42224)]);
        b.end_tick(1597);
        assert!(b.removals.is_empty());
    }
}
