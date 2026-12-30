use super::{ABILITY_SLOT, SUBCLASS, entity_handle, entity_index, unsigned};
use crate::{ingest::source2::entities::modifier_bits, match_state::animation::ParrySample};
use haste::entities::{Entity, fkey_from_path};

const START: u64 = fkey_from_path(&["m_flParryStartTime"]);
const DURATION: u64 = fkey_from_path(&["m_flParryActiveTime"]);
const PARRIED: u64 = fkey_from_path(&["m_bAttackParried"]);
const SUCCESS_END: u64 = fkey_from_path(&["m_flParrySuccessEndTime"]);
const COOLDOWN_END: u64 = fkey_from_path(&["m_flCooldownEnd"]);

pub(super) fn sample(pawn: &Entity, handle: u32, ability: &Entity) -> ParrySample {
    let (predicted, enabled) = modifier_bits(pawn, 231);
    let time = |key| ability.get_value::<f32>(&key).filter(|v| v.is_finite());
    ParrySample {
        owner: entity_handle(pawn),
        owner_serial: pawn.serial(),
        ability: handle,
        ability_serial: ability.serial(),
        subclass: unsigned(ability, SUBCLASS),
        wire_slot: unsigned(ability, ABILITY_SLOT),
        predicted,
        enabled,
        disabled: modifier_bits(pawn, 114).1,
        start: time(START),
        duration: time(DURATION),
        parried: ability.get_value(&PARRIED),
        success_end: time(SUCCESS_END),
        cooldown_end: time(COOLDOWN_END),
    }
}

use crate::{
    ingest::source2::{
        abilities_vdata::{ParryRole, parry_role},
        native_particles::ScopedParticleClose,
        particles::ParticleMessage,
    },
    match_state::{
        Player,
        animation::{AnimationSample, ParryResult, ParryWindow},
    },
};
use prost::Message as _;
use std::{collections::HashMap, sync::Arc};

/// CCitadelUserMsg_AbilityNotify: the attacker field is the ability caster
/// (the defender), not the pawn whose melee attack was parried.
#[derive(prost::Message)]
struct AbilityNotify {
    #[prost(uint32, optional, tag = "1")]
    victim: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    attacker: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    ability_id: Option<u32>,
    #[prost(uint32, optional, tag = "4")]
    status_impact: Option<u32>,
    #[prost(bool, optional, tag = "5")]
    is_refresh: Option<bool>,
}

/// One observation of the original PM stream, not another particle producer.
/// The normal D path owns the draw, RELEASE, tails and camera refreshes.
#[derive(Default)]
pub(in crate::ingest::source2) struct ParryTracker {
    tick: Option<i32>,
    // Only keep the active index, not all particle traffic or detached tails.
    active: HashMap<u32, ActiveOriginal>,
    evidence: HashMap<u32, Evidence>,
    // Raw 338 candidates live for one tick, never through an index change.
    stuns: Vec<(u32, u32, u32)>,
    previous: HashMap<u32, (ParrySample, Option<ParryWindow>)>,
    // At most the last tick per recorded pawn, never a table of historical frames.
    samples: HashMap<u32, (i32, u32, bool, Arc<AnimationSample>)>,
    retired_indices: Vec<i32>,
}

#[derive(Copy, Clone, PartialEq, Eq)]
struct ActiveOriginal {
    owner: u32,
    resource: u64,
    start_tick: i32,
}

#[derive(Default, Copy, Clone)]
struct Evidence {
    start: Option<(u32, bool)>,
    stop: Option<u32>,
    result: Option<ParryResult>,
    replaced: bool,
}

impl ParryTracker {
    fn at(&mut self, tick: i32) {
        if self.tick != Some(tick) {
            if self
                .tick
                .is_some_and(|last| tick.checked_sub(last) != Some(1))
            {
                self.previous.clear();
                self.samples.clear();
                self.active.clear();
            }
            self.evidence.clear();
            self.stuns.clear();
            self.retired_indices.clear();
            self.tick = Some(tick);
        }
    }

    pub(in crate::ingest::source2) fn forget_pawn(&mut self, tick: i32, index: i32) {
        self.at(tick);
        let matches = |wire| entity_index(wire) == Some(index);
        self.previous.retain(|&wire, _| !matches(wire));
        self.samples.retain(|&wire, _| !matches(wire));
        self.evidence.retain(|&wire, _| !matches(wire));
        self.active.retain(|_, original| !matches(original.owner));
        self.stuns
            .retain(|&(owner, target, _)| !matches(owner) && !matches(target));
        // A later packet in this tick still has no full serial. A reborn pawn
        // with identical low wire bits cannot authorize that packet either.
        if !self.retired_indices.contains(&index) {
            self.retired_indices.push(index);
        }
    }

    /// Only call for the innate parry ability's LEAVE/DELETE. The wire may
    /// retain that ability in the pawn's vector even after it left the PVS.
    pub(in crate::ingest::source2) fn forget_ability(&mut self, tick: i32, index: i32) {
        self.at(tick);
        while let Some(owner_index) = self.previous.values().find_map(|(p, _)| {
            (entity_index(p.ability) == Some(index))
                .then(|| entity_index(p.owner))
                .flatten()
        }) {
            self.forget_pawn(tick, owner_index);
        }
    }

    fn retired(&self, wire: u32) -> bool {
        entity_index(wire).is_some_and(|i| self.retired_indices.contains(&i))
    }

    pub(in crate::ingest::source2) fn notify(&mut self, tick: i32, data: &[u8]) {
        const STUNNED: u32 = 1;
        if let Ok(msg)=AbilityNotify::decode(data)
            && msg.is_refresh==Some(false)
            && msg.status_impact.is_some_and(|impact|impact & STUNNED!=0)
            && let (Some(owner),Some(victim),Some(token))=(msg.attacker,msg.victim,msg.ability_id)
            // Older recordings also sent bare indices. They cannot establish lifetimes.
            && (0x4000..0x00ff_ffff).contains(&owner)
            && (0x4000..0x00ff_ffff).contains(&victim)
            && owner != victim && token != 0
        {
            self.at(tick);
            if !self.retired(owner) && !self.retired(victim) {
                self.stuns.push((owner, victim, token));
            }
        }
    }

    fn confirmed_defender(&self, target: u32) -> Option<u32> {
        let mut defender = None;
        for &(owner, victim, token) in &self.stuns {
            if victim != target
                || self.evidence.get(&owner).and_then(|e| e.result) != Some(ParryResult::Deflected)
            {
                continue;
            }
            if let Some((sample, Some(window))) = self.previous.get(&owner)
                && sample.subclass == Some(token)
                && window
                    .result
                    .is_some_and(|(_, result)| result == ParryResult::Deflected)
            {
                if defender.is_some_and(|old| old != owner) {
                    return None;
                }
                defender = Some(owner);
            }
        }
        defender
    }

    pub(in crate::ingest::source2) fn observe(&mut self, tick: i32, packet: &ParticleMessage) {
        let Some(index) = packet.index else {
            return;
        };
        if packet.kind == 0
            && let Some(create) = &packet.create
        {
            self.at(tick);
            self.stop(index); // recycled index, even for an unrelated effect
            if let (Some(owner), Some(role)) = (create.owner, parry_role(create.resource)) {
                self.created_original(owner, index, role, create.resource);
            }
        } else if (packet.kind == 9 || packet.kind == 7 && packet.destroy.is_some())
            && self.active.contains_key(&index)
        {
            // RELEASE detaches the underlying visual. The old index can no
            // longer identify this phase, even when reused in the same tick.
            self.at(tick);
            self.stop(index);
        }
    }

    /// Consume only the generic tracker's immediate receipt that an original
    /// was actually stopped. A missing/masked/detached original isn't a stop.
    pub(in crate::ingest::source2) fn observe_scope_close(
        &mut self,
        tick: i32,
        close: ScopedParticleClose,
    ) {
        let Some(owner) = close.owner else {
            return;
        };
        self.at(tick);
        let expected = ActiveOriginal {
            owner,
            resource: close.resource,
            start_tick: close.start_tick,
        };
        if self.active.get(&close.index) == Some(&expected) {
            self.stop(close.index);
        }
    }

    fn stop(&mut self, index: u32) {
        if let Some(original) = self.active.remove(&index) {
            let evidence = self.evidence.entry(original.owner).or_default();
            // The older original can still receive a late retirement after
            // this tick's replacement already started or stopped. It must not
            // overwrite the new generation's matching stop.
            if evidence.start.is_none_or(|(active, _)| active == index) {
                evidence.stop = Some(index);
            }
        }
    }

    #[cfg(test)]
    fn created(&mut self, owner: u32, index: u32, role: ParryRole) {
        self.created_original(owner, index, role, 0);
    }

    fn created_original(&mut self, owner: u32, index: u32, role: ParryRole, resource: u64) {
        use ParryRole::*;
        if self.retired(owner) {
            return;
        }
        match role {
            Active | Override => {
                let found_active = self.active.values().any(|original| original.owner == owner);
                self.active.insert(
                    index,
                    ActiveOriginal {
                        owner,
                        resource,
                        start_tick: self.tick.expect("particle tick established"),
                    },
                );
                let e = self.evidence.entry(owner).or_default();
                if found_active || e.stop.is_some() || e.start.is_some() {
                    // A PM success before this replacement cannot finish the
                    // new guard. Without a barrier, success-first is still valid.
                    e.replaced = true;
                    e.result = None;
                    // A queued #338 has no guard generation. It cannot pair
                    // with a later success of the replacement, either.
                    self.stuns.retain(|&(source, _, _)| source != owner);
                }
                if e.stop == Some(index) {
                    // A stop before this create belongs to the previous generation.
                    e.stop = None;
                }
                e.start = Some((index, role == Override));
            }
            Deflected | Reflected => {
                self.evidence.entry(owner).or_default().result = Some(if role == Reflected {
                    ParryResult::ReflectedAbility
                } else {
                    ParryResult::Deflected
                });
            }
            // The recipient of this modifier isn't the defender. Never infer
            // a deflection or an attacker from a stagger, heavy punch or stun.
            Victim => (),
        }
    }

    pub(in crate::ingest::source2) fn capture(
        &mut self,
        tick: i32,
        now: Option<f32>,
        player: &mut Player,
        mut input: AnimationSample,
    ) {
        let (Some(owner), Some(serial)) = (player.pawn_handle, player.pawn_serial) else {
            player.animation = Default::default();
            return;
        };
        self.at(tick);
        if self
            .samples
            .get(&owner)
            .is_some_and(|(_, older, _, _)| *older != serial)
            && let Some(index) = entity_index(owner)
        {
            self.forget_pawn(tick, index);
        }
        let alive = player.alive();
        input.guard = input
            .parry
            .filter(|s| alive && s.owner == owner && s.owner_serial == serial)
            .and_then(|s| self.advance(tick, now, s));
        let (_, _, _, shared) = self
            .samples
            .entry(owner)
            .and_modify(|(stamp, old_serial, was_alive, sample)| {
                if *old_serial != serial || *was_alive != alive || **sample != input {
                    *sample = Arc::new(input);
                    *was_alive = alive;
                    *old_serial = serial;
                }
                *stamp = tick;
            })
            .or_insert_with(|| (tick, serial, alive, Arc::new(input)));
        player.animation.shared = Some(Arc::clone(shared));
        player.animation.parried_by = None;
    }

    pub(in crate::ingest::source2) fn resolve(&mut self, tick: i32, players: &mut [Player]) {
        self.at(tick);
        self.samples.retain(|_, (stamp, _, _, _)| *stamp == tick);
        self.previous.retain(|owner, _| {
            self.samples
                .get(owner)
                .is_some_and(|(_, serial, alive, s)| {
                    *alive
                        && s.parry
                            .is_some_and(|p| p.owner == *owner && p.owner_serial == *serial)
                })
        });
        for player in players.iter_mut() {
            player.animation.parried_by = player
                .pawn_handle
                .zip(player.pawn_serial)
                .filter(|&(wire, serial)| {
                    player.alive()
                        && !self.stuns.is_empty()
                        && self
                            .samples
                            .get(&wire)
                            .is_some_and(|(_, observed, _, _)| *observed == serial)
                })
                .map(|(wire, _)| wire)
                .and_then(|h| self.confirmed_defender(h));
        }
        // A missing or replaced pawn must not retain a stale index.
        self.active.retain(|&index, original| {
            self.previous.get(&original.owner).is_some_and(|(_, w)| {
                w.is_some_and(|window| {
                    window.stopped.is_none() && window.active_index == Some(index)
                })
            })
        });
    }

    fn advance(&mut self, tick: i32, now: Option<f32>, p: ParrySample) -> Option<ParryWindow> {
        let prior = self.previous.get(&p.owner).copied();
        let same_generation = |old: ParrySample| {
            old.owner_serial == p.owner_serial
                && old.ability == p.ability
                && old.ability_serial == p.ability_serial
                && old.subclass == p.subclass
        };
        if self.retired(p.owner) || prior.is_some_and(|(old, _)| !same_generation(old)) {
            // Queued effects identify the pawn, not the replaced ability.
            self.evidence.remove(&p.owner);
            self.active.retain(|_, original| original.owner != p.owner);
            self.stuns
                .retain(|&(owner, target, _)| owner != p.owner && target != p.owner);
            self.previous.insert(p.owner, (p, None));
            return None;
        }
        let old = prior.map(|(old, _)| old);
        let mut window = prior
            .and_then(|(_, w)| w)
            .filter(|w| w.stopped.is_none() || w.stopped == Some(tick));
        let pm = self.evidence.get(&p.owner).copied().unwrap_or_default();
        // A historical bit does not identify a parry on its own. Confirm a
        // positive start change on this innate lifetime at the measured
        // server clock. A late snapshot alone cannot establish the onset.
        let fresh_start = p.enabled == Some(true)
            && p.start.zip(now).is_some_and(|(s, now)| {
                s > 0. && s == now && old.is_some_and(|o| o.start != Some(s))
            });
        // A delayed original takes over a state-only onset, rather than producing a second one.
        if (pm.start.is_some()
            && (pm.replaced || window.is_none_or(|w| w.active_index.is_some() && w.first != tick)))
            || (fresh_start && window.is_none())
        {
            window = Some(ParryWindow {
                first: tick,
                active_index: None,
                override_fx: false,
                result: None,
                stopped: None,
            });
        }
        if let Some(w) = &mut window {
            if let Some((index, override_fx)) = pm.start {
                w.active_index = Some(index);
                w.override_fx = override_fx;
            }
            let success_edge =
                p.parried == Some(true) && old.is_some_and(|o| o.parried == Some(false));
            if let Some(result) = pm.result {
                let t = w
                    .result
                    .filter(|(_, r)| *r == ParryResult::SuccessUnspecified)
                    .map_or(tick, |(t, _)| t);
                w.result.get_or_insert((tick, result));
                if matches!(w.result, Some((_, ParryResult::SuccessUnspecified))) {
                    w.result = Some((t, result));
                }
            } else if success_edge && !pm.replaced {
                w.result
                    .get_or_insert((tick, ParryResult::SuccessUnspecified));
            }
            let ended = pm.stop.is_some() && pm.stop == w.active_index;
            let lost_bit = old.is_some_and(|o| o.enabled == Some(true)) && p.enabled == Some(false);
            if ended || lost_bit || p.disabled == Some(true) {
                w.stopped.get_or_insert(tick);
                let deadline = p
                    .start
                    .zip(p.duration)
                    .filter(|&(s, d)| s > 0. && d > 0.)
                    .map(|(s, d)| s + d)
                    .filter(|v| v.is_finite());
                let elapsed = deadline.zip(now).is_some_and(|(end, t)| end <= t);
                let outcome = if p.disabled == Some(true) {
                    ParryResult::Interrupted
                } else if elapsed && p.parried == Some(false) {
                    ParryResult::Miss
                } else {
                    ParryResult::UnknownEnd
                };
                w.result.get_or_insert((tick, outcome));
            }
        }
        self.previous.insert(p.owner, (p, window));
        window
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::{
        animation::{ability_use, pawn_animation},
        demo_window::InspectionComplete,
        entities::{CONTROLLER, HANDLE, entity_index},
        events::{IMPORTANT_ABILITY_USED, ImportantAbilityUsed},
        particles::{PARTICLE_MANAGER, ParticleMessage},
    };
    use crate::{match_state::EffectKind, source2_resource::resource_id};
    use anyhow::Result;
    use haste::{
        broadcast::BroadcastFile,
        demofile::DemoFile,
        demostream::CmdHeader,
        parser::{Context, Parser, Visitor},
        valveprotos::common::{CnetMsgTick, NetMessages},
    };
    use std::{
        collections::BTreeMap,
        fs::File,
        io::BufReader,
        path::Path,
    };

    const ACTIVE: u64 = resource_id("particles/abilities/melee/melee_parry.vpcf");
    const SUCCESS: u64 = resource_id("particles/abilities/melee/melee_parry_success.vpcf");
    const ITEM: u64 = resource_id("particles/upgrades/spellbreaker_parry.vpcf");
    const ITEM_SUCCESS: u64 = resource_id("particles/upgrades/spellbreaker_parry_success.vpcf");

    fn fixture(owner: u32) -> ParrySample {
        ParrySample {
            owner,
            owner_serial: owner >> 14,
            ability: owner + 10,
            ability_serial: (owner + 10) >> 14,
            subclass: Some(21),
            enabled: Some(true),
            parried: Some(false),
            start: Some(12.),
            duration: Some(0.75),
            ..Default::default()
        }
    }

    fn make_player(slot: u8, team: u8, pos: [f32; 3], hp: i32, max_hp: i32) -> Player {
        Player {
            slot,
            controller_index: i32::from(slot),
            pawn_index: i32::from(slot) + 100,
            hero: u32::from(slot),
            team,
            lane: 0,
            name: format!("P{slot}"),
            position: pos,
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            eye_angles: [0.0; 2],
            body_yaw: 0.0,
            hp,
            max_hp,
            respawn_secs: None,
            hidden: false,
            scale: 1.0,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: crate::match_state::PlayerFlags {
                alive: hp > 0,
                ..Default::default()
            },
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    #[test]
    fn immutable_samples_reuse_only_identical_signals_on_the_same_lifetime() {
        let mut tracker = ParryTracker::default();
        let mut p = make_player(1, 2, [0.; 3], 100, 100);
        assert!(p.animation.shared.is_none() && !p.animation.zoomed);
        let mut raw = AnimationSample::default();
        let owner = 0x4000 + 101;
        p.pawn_handle = Some(owner);
        p.pawn_serial = Some(owner >> 14);
        raw.parry = Some(fixture(owner));
        tracker.at(1);
        tracker.created(owner, 99, ParryRole::Active);
        tracker.capture(1, None, &mut p, raw);
        tracker.resolve(1, std::slice::from_mut(&mut p));
        let first = Arc::clone(p.animation.shared.as_ref().unwrap());
        assert_eq!(first.guard.unwrap().first, 1);
        p.name.clear();
        p.team = 3;
        tracker.capture(2, None, &mut p, raw);
        tracker.resolve(2, std::slice::from_mut(&mut p));
        assert!(Arc::ptr_eq(&first, p.animation.shared.as_ref().unwrap()));
        let mut cloned = p.clone();
        cloned.animation.zoomed = true;
        assert!(!first.zoomed && !p.animation.zoomed);
        raw.parry.as_mut().unwrap().cooldown_end = Some(0.);
        tracker.capture(3, None, &mut p, raw);
        tracker.resolve(3, std::slice::from_mut(&mut p));
        assert!(!Arc::ptr_eq(&first, p.animation.shared.as_ref().unwrap()));
        assert_eq!(first.parry.unwrap().cooldown_end, None);
        p.hp = 0;
        tracker.capture(4, None, &mut p, raw);
        tracker.resolve(4, std::slice::from_mut(&mut p));
        assert!(
            p.animation.guard.is_none() && tracker.active.is_empty() && tracker.previous.is_empty()
        );
        p.hp = 100;
        tracker.capture(5, None, &mut p, raw);
        tracker.resolve(5, std::slice::from_mut(&mut p));
        assert!(p.animation.guard.is_none());
        let next = owner + 0x4000;
        p.pawn_handle = Some(next);
        p.pawn_serial = Some(next >> 14);
        raw.parry = Some(fixture(next));
        tracker.capture(6, None, &mut p, raw);
        tracker.resolve(6, std::slice::from_mut(&mut p));
        assert_eq!(tracker.samples.len(), 1);
        assert!(!tracker.samples.contains_key(&owner) && !tracker.previous.contains_key(&owner));
        assert!(p.animation.guard.is_none());
        tracker.resolve(7, &mut []);
        assert!(tracker.samples.is_empty() && tracker.previous.is_empty());
        assert_eq!(first.guard.unwrap().first, 1);
    }

    #[test]
    fn same_index_different_serial_and_seek_never_reuse_the_arc() {
        use crate::match_state::animation::AbilityMotion;
        let mut tracker = ParryTracker::default();
        let mut p = make_player(1, 2, [0.; 3], 100, 100);
        let mut raw = AnimationSample::default();
        raw.abilities[3] = Some(AbilityMotion {
            handle: 90125,
            subclass: Some(33),
            ..Default::default()
        });
        let mut last = None;
        for (tick, owner, token) in [
            (7, 0x4001, 33),
            (8, 0x8001, 33),
            (9, 0x8001, 34),
            (2, 0x8001, 34),
        ] {
            p.pawn_handle = Some(owner);
            p.pawn_serial = Some(owner >> 14);
            raw.abilities[3].as_mut().unwrap().subclass = Some(token);
            tracker.capture(tick, None, &mut p, raw);
            tracker.resolve(tick, std::slice::from_mut(&mut p));
            let x = Arc::clone(p.animation.shared.as_ref().unwrap());
            if let Some(old) = last.replace(x) {
                assert!(!Arc::ptr_eq(&old, p.animation.shared.as_ref().unwrap()));
            }
        }
        p.pawn_handle = None;
        tracker.capture(3, None, &mut p, raw);
        tracker.resolve(3, std::slice::from_mut(&mut p));
        assert!(p.animation.shared.is_none() && tracker.samples.is_empty());
    }

    #[test]
    fn a_reused_index_never_inherits_a_success_before_the_generation_barrier() {
        for same_index in [true, false] {
            for generation_stopped in [true, false] {
                let mut tracker = ParryTracker::default();
                let mut p = fixture(0x4000 + 101);
                tracker.at(1);
                tracker.created(p.owner, 7, ParryRole::Active);
                assert!(tracker.advance(1, None, p).unwrap().result.is_none());
                tracker.at(2);
                tracker.created(p.owner, 17, ParryRole::Deflected);
                if generation_stopped {
                    tracker.stop(7);
                }
                let index = if same_index { 7 } else { 8 };
                tracker.created(p.owner, index, ParryRole::Override);
                p.parried = Some(true); // old cast state also arrived on this tick
                let new = tracker.advance(2, None, p).unwrap();
                assert_eq!(
                    (new.first, new.active_index, new.result),
                    (2, Some(index), None)
                );
                assert!(new.stopped.is_none() && new.override_fx);
            }
        }
        // A state-only success can follow its delayed original, but may
        // not cross an observed old-to-new original barrier this tick.
        let mut tracker = ParryTracker::default();
        let mut p = fixture(0x8000 + 101);
        let mut before = p;
        before.enabled = Some(false);
        before.start = Some(0.);
        tracker.at(1);
        assert!(tracker.advance(1, None, before).is_none());
        tracker.at(2);
        p.parried = Some(true);
        assert_eq!(
            tracker.advance(2, Some(12.), p).unwrap().result,
            Some((2, ParryResult::SuccessUnspecified))
        );
        tracker.at(3);
        tracker.created(p.owner, 17, ParryRole::Active);
        tracker.stop(17);
        tracker.created(p.owner, 18, ParryRole::Override);
        assert_eq!(tracker.advance(3, None, p).unwrap().result, None);

        let mut tracker = ParryTracker::default();
        tracker.at(3);
        tracker.created(p.owner, 19, ParryRole::Deflected);
        tracker.created(p.owner, 20, ParryRole::Active);
        assert_eq!(
            tracker.advance(3, None, p).unwrap().result,
            Some((3, ParryResult::Deflected))
        );
    }

    #[test]
    fn resolve_guards_live_participants_and_the_exact_target_lifetime() {
        let owner = 0x4000 + 101;
        let victim = 0x8000 + 102;
        let raw = AnimationSample {
            parry: Some(fixture(owner)),
            ..Default::default()
        };
        for (replacement, notified_delete, defender_alive, victim_alive) in [
            (false, false, true, true),
            (true, true, true, true),
            (true, false, true, true),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let mut t = ParryTracker::default();
            let mut players = [
                make_player(1, 2, [0.; 3], 100, 100),
                make_player(2, 3, [0.; 3], 100, 100),
            ];
            players[0].pawn_handle = Some(owner);
            players[0].pawn_serial = Some(owner >> 14);
            players[1].pawn_handle = Some(victim);
            players[1].pawn_serial = Some(victim >> 14);
            t.at(2);
            t.created(owner, 1, ParryRole::Active);
            t.capture(2, None, &mut players[0], raw);
            t.capture(2, None, &mut players[1], Default::default());
            t.resolve(2, &mut players);
            t.at(3);
            t.created(owner, 2, ParryRole::Deflected);
            t.notify(
                3,
                &AbilityNotify {
                    victim: Some(victim),
                    attacker: Some(owner),
                    ability_id: Some(21),
                    status_impact: Some(1),
                    is_refresh: Some(false),
                }
                .encode_to_vec(),
            );
            players[0].hp = if defender_alive { 100 } else { 0 };
            players[1].hp = if victim_alive { 100 } else { 0 };
            // The replacement retains both index and 10-bit wire serial.
            if replacement {
                if notified_delete {
                    t.forget_pawn(3, entity_index(victim).unwrap());
                }
                players[1].pawn_serial = Some((victim >> 14) + 1024);
                t.notify(
                    3,
                    &AbilityNotify {
                        victim: Some(victim),
                        attacker: Some(owner),
                        ability_id: Some(21),
                        status_impact: Some(1),
                        is_refresh: Some(false),
                    }
                    .encode_to_vec(),
                );
            }
            t.capture(3, None, &mut players[0], raw);
            t.capture(3, None, &mut players[1], Default::default());
            t.resolve(3, &mut players);
            let accepted = (!replacement && defender_alive && victim_alive).then_some(owner);
            assert_eq!(players[1].animation.parried_by, accepted);
        }
    }

    #[test]
    fn low_handle_bits_do_not_authorize_replaced_innate_ability() {
        use crate::ingest::source2::animation::wire_handle;
        let owner = wire_handle(101, 1016);
        let mut p = fixture(owner);
        p.ability = wire_handle(113, 1016);
        p.ability_serial = 1016;
        let mut t = ParryTracker::default();
        t.at(1);
        t.created(owner, 5, ParryRole::Active);
        assert!(t.advance(1, None, p).is_some());
        t.at(2);
        t.created(owner, 6, ParryRole::Deflected);
        p.ability_serial = 2040;
        assert_eq!(p.ability, wire_handle(113, 2040));
        assert!(t.advance(2, None, p).is_none());
        assert!(t.evidence.is_empty() && t.active.is_empty());
        t.at(3);
        t.created(owner, 7, ParryRole::Active);
        assert!(t.advance(3, None, p).is_some());
        t.forget_pawn(4, 101);
        t.created(owner, 8, ParryRole::Active);
        p.owner_serial = 2040;
        assert_eq!(owner, wire_handle(101, p.owner_serial));
        assert!(t.advance(4, None, p).is_none());
        t.at(5);
        t.created(owner, 9, ParryRole::Active);
        assert_eq!(t.advance(5, None, p).unwrap().active_index, Some(9));
    }

    #[test]
    fn scoped_stop_targets_only_the_matching_original_and_never_grants_success() {
        let mut t = ParryTracker::default();
        let a = fixture(0x4000 + 101);
        let b = fixture(0x8000 + 102);
        t.at(3);
        t.created_original(a.owner, 10, ParryRole::Active, 1000);
        t.created_original(b.owner, 20, ParryRole::Active, 1000);
        assert!(t.advance(3, None, a).is_some());
        assert!(t.advance(3, None, b).is_some());
        let close = |index, owner, resource, start_tick| ScopedParticleClose {
            index,
            owner: Some(owner),
            resource,
            start_tick,
            id: 70000,
        };
        t.observe_scope_close(4, close(10, b.owner, 1000, 3));
        t.observe_scope_close(4, close(10, a.owner, 1001, 3));
        t.observe_scope_close(4, close(10, a.owner, 1000, 2));
        assert_eq!(t.active.len(), 2);
        t.observe_scope_close(4, close(10, a.owner, 1000, 3));
        assert_eq!(t.active.len(), 1);
        let closed = t.advance(4, None, a).unwrap();
        assert_eq!(
            (closed.stopped, closed.result),
            (Some(4), Some((4, ParryResult::UnknownEnd)))
        );
        assert!(t.advance(4, None, b).unwrap().stopped.is_none());
        t.at(5);
        t.created_original(a.owner, 10, ParryRole::Active, 1000);
        t.observe_scope_close(5, close(10, a.owner, 1000, 3));
        assert!(t.advance(5, None, a).unwrap().stopped.is_none());
    }

    #[test]
    fn retiring_an_old_index_cannot_erase_the_new_generations_own_stop() {
        for old_first in [true, false] {
            for new_scoped in [true, false] {
                for stop_new in [true, false] {
                    let mut t = ParryTracker::default();
                    let p = fixture(0x4000 + 101);
                    t.at(1);
                    t.created_original(p.owner, 7, ParryRole::Active, 1000);
                    assert!(t.advance(1, None, p).is_some());
                    t.at(2);
                    t.created(p.owner, 70, ParryRole::Deflected);
                    t.created_original(p.owner, 8, ParryRole::Active, 1000);
                    let end = |t: &mut ParryTracker, index, scoped| {
                        if scoped {
                            t.observe_scope_close(
                                2,
                                ScopedParticleClose {
                                    index,
                                    owner: Some(p.owner),
                                    resource: 1000,
                                    start_tick: if index == 7 { 1 } else { 2 },
                                    id: u64::from(index),
                                },
                            );
                        } else {
                            t.stop(index);
                        }
                    };
                    if old_first {
                        end(&mut t, 7, !new_scoped);
                    }
                    if stop_new {
                        end(&mut t, 8, new_scoped);
                    }
                    if !old_first {
                        end(&mut t, 7, !new_scoped);
                    }
                    let w = t.advance(2, None, p).unwrap();
                    assert_eq!(
                        (w.first, w.active_index, w.stopped),
                        (2, Some(8), stop_new.then_some(2))
                    );
                    assert_eq!(w.result, stop_new.then_some((2, ParryResult::UnknownEnd)));
                    t.at(3);
                    let next = t.advance(3, None, p);
                    assert_eq!(next.is_none(), stop_new);
                    if let Some(next) = next {
                        assert_eq!(next.active_index, Some(8));
                    }
                }
            }
        }
    }

    #[test]
    fn a_retained_but_outside_pvs_innate_cannot_keep_a_guard_or_stun() {
        let owner = 0x4000 + 101;
        let victim = 0x8000 + 102;
        let mut players = [
            make_player(1, 2, [0.; 3], 100, 100),
            make_player(2, 3, [0.; 3], 100, 100),
        ];
        for (player, h) in players.iter_mut().zip([owner, victim]) {
            player.pawn_handle = Some(h);
            player.pawn_serial = Some(h >> 14);
        }
        let mut t = ParryTracker::default();
        let p = fixture(owner);
        let mut raw = AnimationSample {
            parry: Some(p),
            ..Default::default()
        };
        let notify = AbilityNotify {
            victim: Some(victim),
            attacker: Some(owner),
            ability_id: Some(p.subclass.unwrap()),
            status_impact: Some(1),
            is_refresh: Some(false),
        }
        .encode_to_vec();
        t.at(1);
        t.created(owner, 7, ParryRole::Active);
        t.capture(1, None, &mut players[0], raw);
        t.capture(1, None, &mut players[1], Default::default());
        t.resolve(1, &mut players);
        assert!(players[0].animation.guard.is_some());

        t.at(2);
        t.notify(2, &notify);
        t.forget_ability(2, entity_index(p.ability).unwrap());
        t.created(owner, 8, ParryRole::Deflected);
        t.notify(2, &notify);
        // Same-tick return with the same handle does not validate old packets.
        t.capture(2, None, &mut players[0], raw);
        t.capture(2, None, &mut players[1], Default::default());
        t.resolve(2, &mut players);
        assert!(players[0].animation.guard.is_none() && players[1].animation.parried_by.is_none());

        // The entity is retained by Haste, but updates outside the PVS still
        // supply no capability sample to this path.
        t.at(3);
        t.created(owner, 9, ParryRole::Deflected);
        t.notify(3, &notify);
        t.capture(3, None, &mut players[0], Default::default());
        t.capture(3, None, &mut players[1], Default::default());
        t.resolve(3, &mut players);
        assert!(players[0].animation.guard.is_none() && players[1].animation.parried_by.is_none());

        let mut reentered = p;
        reentered.ability_serial += 1024;
        raw.parry = Some(reentered);
        t.at(4);
        t.created(owner, 10, ParryRole::Active);
        t.created(owner, 11, ParryRole::Deflected);
        t.notify(4, &notify);
        t.capture(4, None, &mut players[0], raw);
        t.capture(4, None, &mut players[1], Default::default());
        t.resolve(4, &mut players);
        assert_eq!(players[1].animation.parried_by, Some(owner));
    }

    #[test]
    fn original_order_is_independent_and_owner_is_not_the_attacker() {
        for success_first in [false, true] {
            let mut tracker = ParryTracker::default();
            let a = fixture(91);
            let b = fixture(91 + 0x4000);
            tracker.at(3);
            if success_first {
                tracker.created(a.owner, 2, ParryRole::Reflected);
            }
            tracker.created(a.owner, 1, ParryRole::Override);
            if !success_first {
                tracker.created(a.owner, 2, ParryRole::Reflected);
            }
            tracker.created(b.owner, 3, ParryRole::Active);
            tracker.created(b.owner, 4, ParryRole::Victim);
            tracker.stop(1);
            let first = tracker.advance(3, Some(12.), a).unwrap();
            assert!(first.override_fx);
            assert_eq!(first.stopped, Some(3));
            assert_eq!(first.result, Some((3, ParryResult::ReflectedAbility)));
            let second = tracker.advance(3, Some(12.), b).unwrap();
            assert_eq!((second.result, second.stopped), (None, None));
            tracker.at(4);
            assert!(tracker.advance(4, Some(12.1), a).is_none());
            tracker.stop(3);
            let miss = tracker.advance(4, Some(12.75), b).unwrap();
            assert_eq!(miss.result, Some((4, ParryResult::Miss)));
            tracker.at(1);
            assert!(tracker.advance(1, None, b).is_none());
        }
    }

    #[test]
    fn state_only_onset_is_upgraded_once_and_never_leaks_to_replacement() {
        let mut tracker = ParryTracker::default();
        let mut p = fixture(85);
        p.enabled = Some(false);
        tracker.at(10);
        assert!(tracker.advance(10, None, p).is_none());
        p.enabled = Some(true);
        tracker.at(11);
        assert!(tracker.advance(11, None, p).is_none());
        p.start = Some(12.125);
        tracker.at(12);
        assert!(tracker.advance(12, Some(12.5), p).is_none());
        p.start = Some(12.625);
        tracker.at(13);
        assert_eq!(tracker.advance(13, Some(12.625), p).unwrap().first, 13);
        tracker.at(14);
        tracker.created(p.owner, 5, ParryRole::Active);
        p.parried = Some(true);
        let edge = tracker.advance(14, None, p).unwrap();
        assert_eq!(edge.first, 13);
        assert_eq!(edge.result, Some((14, ParryResult::SuccessUnspecified)));
        tracker.at(15);
        tracker.created(p.owner, 6, ParryRole::Deflected);
        let upgraded = tracker.advance(15, None, p).unwrap();
        assert_eq!(upgraded.result, Some((14, ParryResult::Deflected)));
        tracker.at(16);
        p.ability += 0x4000;
        assert!(tracker.advance(16, None, p).is_none());
        tracker.resolve(17, &mut []);
        assert!(tracker.active.is_empty() && tracker.previous.is_empty());
    }

    #[test]
    fn delayed_original_released_and_reused_does_not_transfer_an_onset() {
        let p = fixture(81);
        let mut t = ParryTracker::default();
        t.at(10);
        t.advance(
            10,
            None,
            ParrySample {
                enabled: Some(false),
                start: Some(0.),
                ..p
            },
        );
        t.at(11);
        assert_eq!(t.advance(11, Some(12.), p).unwrap().first, 11);
        t.at(12);
        t.created(p.owner, 500, ParryRole::Active);
        assert_eq!(t.advance(12, None, p).unwrap().first, 11);
        let release = ParticleMessage {
            kind: 9,
            index: Some(500),
            ..Default::default()
        };
        t.observe(13, &release);
        assert!(t.active.is_empty());
        assert_eq!(t.advance(13, None, p).unwrap().stopped, Some(13));
        t.at(14);
        assert!(t.advance(14, None, p).is_none());
        t.created(p.owner, 500, ParryRole::Active);
        t.observe(14, &release);
        t.created(p.owner, 500, ParryRole::Override);
        let next = t.advance(14, None, p).unwrap();
        assert_eq!(
            (next.first, next.stopped, next.override_fx),
            (14, None, true)
        );
    }

    #[test]
    fn unknown_is_not_false_or_success_and_interruption_is_not_a_whiff() {
        for (disabled, result) in [
            (true, ParryResult::Interrupted),
            (false, ParryResult::UnknownEnd),
        ] {
            let mut t = ParryTracker::default();
            let mut p = fixture(99);
            p.parried = None;
            t.at(1);
            t.created(p.owner, 5, ParryRole::Active);
            t.advance(1, Some(12.), p);
            t.at(2);
            p.disabled = Some(disabled);
            t.stop(5);
            assert_eq!(
                t.advance(2, Some(12.75), p).unwrap().result,
                Some((2, result))
            );
        }
    }

    #[test]
    fn old_notify_cannot_claim_zero_serial_lifetimes_even_with_modern_payload() {
        let mut tracker = ParryTracker::default();
        for (attacker, victim) in [
            (74, 70),
            (74, 1310808),
            (16646235, 70),
            (0x00ff_ffff, 1310808),
            (16646235, u32::MAX),
        ] {
            let packet = AbilityNotify {
                victim: Some(victim),
                attacker: Some(attacker),
                ability_id: Some(664285540),
                status_impact: Some(1),
                is_refresh: Some(false),
            };
            tracker.notify(9, &packet.encode_to_vec());
            assert!(tracker.stuns.is_empty());
        }
    }

    #[test]
    fn a_stun_requires_the_matched_cast_lifetime_and_original_success() {
        for (owner, victim, token) in [(16646235, 1310808, 664285540), (812345, 551237, 33117)] {
            let stun = |source, target, ability, impact, refresh| {
                AbilityNotify {
                    victim: Some(target),
                    attacker: Some(source),
                    ability_id: Some(ability),
                    status_impact: Some(impact),
                    is_refresh: Some(refresh),
                }
                .encode_to_vec()
            };
            let mut t = ParryTracker::default();
            let p = ParrySample {
                subclass: Some(token),
                ..fixture(owner)
            };
            t.at(2);
            t.created(owner, 7, ParryRole::Active);
            t.advance(2, None, p);
            let good = stun(owner, victim, token, 1, false);
            t.notify(2, &good);
            assert_eq!(t.confirmed_defender(victim), None);
            t.at(3);
            t.created(owner, 81, ParryRole::Deflected);
            t.advance(3, None, p);
            for wrong in [
                stun(owner, victim, token, 1, true),
                stun(owner, victim, token, 16, false),
                stun(owner, victim, token + 1, 1, false),
                stun(owner ^ 0x4000, victim, token, 1, false),
                stun(owner, victim ^ 0x4000, token, 1, false),
                stun(owner & 0x3fff, victim & 0x3fff, token, 1, false),
            ] {
                t.notify(3, &wrong);
                assert_eq!(t.confirmed_defender(victim), None);
            }
            t.notify(3, &good);
            t.notify(3, &good);
            assert_eq!(t.confirmed_defender(victim), Some(owner));
            t.at(4);
            assert_eq!(t.confirmed_defender(victim), None);
        }
    }

    #[test]
    fn replacement_success_cannot_claim_a_previous_guards_stun() {
        let defender = fixture(0x4000 + 101);
        let other = fixture(0x8000 + 102);
        let notify = |p: ParrySample, victim| {
            AbilityNotify {
                victim: Some(victim),
                attacker: Some(p.owner),
                ability_id: p.subclass,
                status_impact: Some(1),
                is_refresh: Some(false),
            }
            .encode_to_vec()
        };
        let [old_target, new_target, peer_target] = [0xc001, 0xc002, 0xc003];
        for index in [7, 8] {
            let mut t = ParryTracker::default();
            t.at(2);
            t.created(defender.owner, 7, ParryRole::Active);
            t.created(other.owner, 9, ParryRole::Active);
            t.advance(2, None, defender);
            t.advance(2, None, other);
            t.notify(3, &notify(defender, old_target));
            t.notify(3, &notify(other, peer_target));
            if index == 7 {
                t.stop(7);
            }
            t.created(defender.owner, index, ParryRole::Active);
            t.notify(3, &notify(defender, new_target));
            t.created(defender.owner, 11, ParryRole::Deflected);
            t.created(other.owner, 12, ParryRole::Deflected);
            t.advance(3, None, defender);
            t.advance(3, None, other);
            assert_eq!(t.confirmed_defender(old_target), None);
            assert_eq!(t.confirmed_defender(new_target), Some(defender.owner));
            assert_eq!(t.confirmed_defender(peer_target), Some(other.owner));
        }
    }

    #[test]
    fn mounted_original_parry_fields_define_the_phase() {
        if crate::vpk::shared_pak01().is_none() {
            return;
        }
        for (id, role) in [
            (ACTIVE, ParryRole::Active),
            (SUCCESS, ParryRole::Deflected),
            (ITEM, ParryRole::Override),
            (ITEM_SUCCESS, ParryRole::Reflected),
            (
                resource_id("particles/abilities/melee/melee_parry_debuff.vpcf"),
                ParryRole::Victim,
            ),
        ] {
            assert_eq!(parry_role(id), Some(role));
        }
        assert_eq!(
            parry_role(resource_id(
                "particles/abilities/melee/melee_parry_attack.vpcf"
            )),
            None
        );
    }


    /// Reuse a real decoded context and wire packet, but replace only the
    /// test-local binding facts that Haste does not let us mutate.
    fn controlled_wire_bindings(
        ctx: &Context,
        payload: &[u8],
        packet: &ImportantAbilityUsed,
        pawn: &Entity,
    ) -> Result<()> {
        use super::super::{OWNER, SUBCLASS, ability_use_row, ability_use_with, bound_abilities};
        use crate::ingest::source2::{
            abilities_vdata::{ability_token, string_token},
            entities::{WorldOrigin, player_state},
            events::{ability_effect, ability_effect_with},
        };
        use anyhow::{Context as _, ensure};

        const ORIGINAL: &str = "ability_fencer_ultimate";
        const CASTER: u32 = 12_288_084;
        const CLASS: u64 = haste::fxhash::hash_bytes(b"CAbility_Fencer_Ultimate");
        let entities = ctx.entities().context("missing recorded entity table")?;
        assert_eq!((packet.player, packet.caster), (Some(CASTER), Some(CASTER)));
        assert_eq!((pawn.index(), pawn.serial(), entity_handle(pawn)), (84, 750, CASTER));

        let mut controllers = entities.iter().map(|(_, c)| c)
            .filter(|c| c.serializer_name_heq(CONTROLLER) && unsigned(c, HANDLE) == Some(CASTER));
        let controller = controllers.next().context("missing current recorded controller")?;
        ensure!(controllers.next().is_none(), "multiple controllers claim the current pawn");
        let world = entities.get(&0).and_then(WorldOrigin::from_world).unwrap_or_default();
        let roster = player_state(controller, pawn, None, world).context("missing recorded roster slot")?;
        let pawn_slots = HashMap::from([(pawn.index(), (roster.slot, roster.team))]);
        let pawn_handles = HashMap::from([(CASTER, roster.slot)]);
        let original_token = ability_token(ORIGINAL).context("missing original ability token")?;
        let mut original = bound_abilities(entities, pawn, |_| true).filter(|(_, a)| {
            a.serializer_name_heq(CLASS) && unsigned(a, OWNER) == Some(CASTER)
                && unsigned(a, SUBCLASS) == Some(original_token) && unsigned(a, ABILITY_SLOT) == Some(6)
        });
        let (ability_handle, ability) = original.next().context("missing exact recorded fourth binding")?;
        ensure!(original.next().is_none(), "multiple exact same-key fourth bindings");

        // Unmodified network payload through the full ordinary packet path.
        let actual = ability_effect(
            ctx, ctx.tick(), payload, &pawn_slots, &pawn_handles, world, |_| true,
        ).context("native recorded ultimate missing")?;
        assert_eq!((actual.kind, actual.slot, actual.ability_name.as_deref()),
            (EffectKind::Ultimate, Some(roster.slot), Some(ORIGINAL)));
        let renamed = "fixture_b001_new_name";
        let unseen = "fixture_b001_unseen_wire_signature";
        let misleading = "fixture_b001_base_ult";
        let args = [
            (Some(renamed), string_token(renamed), Some(6), Some(CASTER), EffectKind::Ultimate),
            (Some(unseen), string_token(unseen), Some(6), Some(CASTER), EffectKind::Ultimate),
            (Some(misleading), string_token(misleading), Some(0), Some(CASTER), EffectKind::Ability),
            (Some(renamed), string_token(renamed), None, Some(CASTER), EffectKind::Ability),
            (Some(renamed), string_token(renamed), Some(6), None, EffectKind::Ability),
            (Some(renamed), string_token(renamed), Some(6), Some(CASTER ^ 0x4000), EffectKind::Ability),
            (None, string_token(renamed), Some(6), Some(CASTER), EffectKind::Ability),
        ];
        for (name, token, slot, owner, expected) in args {
            let bytes = ImportantAbilityUsed {
                player: packet.player, caster: packet.caster, ability_name: name.map(str::to_owned),
            }.encode_to_vec();
            // The same adapter decodes each controlled protobuf and validates
            // the live pawn against the roster before reading local facts.
            let effect = ability_effect_with(
                ctx, ctx.tick(), &bytes, &pawn_slots, &pawn_handles, world,
                |_, source_pawn, caster, name| {
                    assert_eq!((source_pawn.index(), source_pawn.serial()), (pawn.index(), pawn.serial()));
                    ability_use_with(source_pawn, caster, name, |_| true, || {
                        ability_use_row(caster, ability_handle, owner, Some(token), slot).into_iter()
                    })
                },
            ).context("controlled use did not reach native effect adapter")?;
            assert_eq!((effect.kind, effect.slot, effect.ability_name.as_deref()),
                (expected, Some(roster.slot), name));
        }

        // Even positive local slot facts may not authorize a recycled caster.
        let stale = ImportantAbilityUsed {
            player: packet.player, caster: Some(CASTER ^ 0x4000), ability_name: Some(renamed.to_owned()),
        }.encode_to_vec();
        assert!(ability_effect_with(ctx, ctx.tick(), &stale, &pawn_slots, &pawn_handles, world,
            |_, _, _, _| panic!("stale caster must fail before binding resolution")).is_none());
        eprintln!(
            "[B001_USE] replay tick={} pawn={}/{} ability={}/{} digest-sensitive payload bytes={} original + {} controlled",
            ctx.tick(), pawn.index(), pawn.serial(), ability.index(), ability.serial(), payload.len(), args.len(),
        );
        Ok(())
    }

    #[derive(Default)]
    struct Observed {
        through: i32,
        net: Option<u32>,
        tracker: ParryTracker,
        confirmed: Vec<(i32, u32, u32)>,
        starts: Vec<(i32, u32, u64, u32)>,
        bit_without_start: Vec<(i32, u32, Option<ParryWindow>)>,
        latest: BTreeMap<u32, ParrySample>,
        snapshots: BTreeMap<(u32, i32), (u32, ParrySample)>,
        uses: Vec<(i32, String, EffectKind)>,
        inspect_wire_controls: bool,
        checked_wire_controls: usize,
    }

    impl Visitor for &mut Observed {
        fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
            if header.tick > self.through {
                return Err(anyhow::Error::msg(InspectionComplete));
            }
            Ok(())
        }
        fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
            if kind == NetMessages::NetTick as u32 {
                self.net = CnetMsgTick::decode(data)?.tick;
            } else if kind == PARTICLE_MANAGER {
                let packet = ParticleMessage::decode(data)?;
                self.tracker.observe(ctx.tick(), &packet);
                if let Some(c) = packet.create
                    && matches!(c.resource, ACTIVE | SUCCESS | ITEM | ITEM_SUCCESS)
                {
                    self.starts.push((
                        ctx.tick(),
                        c.owner.unwrap(),
                        c.resource,
                        packet.index.unwrap(),
                    ));
                }
            } else if kind == 338 {
                self.tracker.notify(ctx.tick(), data);
            } else if kind == IMPORTANT_ABILITY_USED {
                let event = ImportantAbilityUsed::decode(data)?;
                if let Some(entities) = ctx.entities()
                    && let Some(h) = event.caster
                    && let Some(pawn) = entity_index(h).and_then(|i| entities.get(&i))
                    && let Some(k) =
                        ability_use(entities, pawn, h, event.ability_name.as_deref(), |_| true)
                {
                    assert_eq!(
                        ability_use(
                            entities,
                            pawn,
                            h ^ 0x4000,
                            event.ability_name.as_deref(),
                            |_| true
                        ),
                        None
                    );
                    assert_eq!(
                        ability_use(entities, pawn, h, event.ability_name.as_deref(), |idx| idx
                            == pawn.index()),
                        Some(EffectKind::Ability)
                    );
                    assert_eq!(
                        ability_use(entities, pawn, h, event.ability_name.as_deref(), |_| false),
                        None
                    );
                    if self.inspect_wire_controls && ctx.tick() == 112377
                        && event.ability_name.as_deref() == Some("ability_fencer_ultimate")
                    {
                        controlled_wire_bindings(ctx, data, &event, pawn)?;
                        self.checked_wire_controls += 1;
                    }
                    self.uses
                        .push((ctx.tick(), event.ability_name.unwrap_or_default(), k));
                }
            }
            Ok(())
        }
        fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
            let Some(entities) = ctx.entities() else {
                return Ok(());
            };
            let tick = ctx.tick();
            self.tracker.at(tick);
            const HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
            const TIMEBASE: u64 = fkey_from_path(&["m_nTickBase"]);
            for (_, controller) in entities
                .iter()
                .filter(|(_, e)| e.serializer_name_heq(CONTROLLER))
            {
                let Some(h) = unsigned(controller, HANDLE) else {
                    continue;
                };
                let Some(pawn) = entity_index(h)
                    .and_then(|idx| entities.get(&idx))
                    .filter(|p| entity_handle(p) == h)
                else {
                    continue;
                };
                let Some(hero) = unsigned(controller, HERO) else {
                    continue;
                };
                let contacts = super::super::AbilityContacts::default();
                if let Some(p) = pawn_animation(entities, pawn, &contacts, |_| true).parry {
                    let state = self.tracker.advance(tick, None, p);
                    let old = self.latest.insert(h, p);
                    if p.enabled == Some(true)
                        && p.start == Some(0.)
                        && old.is_some_and(|old| old.enabled == Some(false))
                    {
                        self.bit_without_start.push((tick, h, state));
                    }
                    if old != Some(p) {
                        println!(
                            "tick={tick} net={:?} base={:?} step={} hero={hero} {p:?}",
                            self.net,
                            unsigned(controller, TIMEBASE),
                            ctx.tick_interval()
                        );
                    }
                    if self
                        .starts
                        .iter()
                        .any(|&(t, owner, _, _)| owner == h && (0..=64).contains(&(tick - t)))
                    {
                        self.snapshots.insert((h, tick), (hero, p));
                    }
                }
            }
            for &(_, victim, _) in &self.tracker.stuns {
                if let Some(owner) = self.tracker.confirmed_defender(victim)
                    && entity_index(victim)
                        .and_then(|idx| entities.get(&idx))
                        .is_some_and(|pawn| entity_handle(pawn) == victim)
                {
                    self.confirmed.push((tick, owner, victim));
                }
            }
            Ok(())
        }
    }

    #[test]
    fn bundled_important_uses_follow_live_bindings() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !path.is_file() || crate::vpk::shared_pak01().is_none() {
            return Ok(());
        }
        let mut o = Observed {
            through: i32::MAX,
            ..Default::default()
        };
        let reader = BufReader::new(File::open(path)?);
        Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut o)?
            .run_to_end()?;
        println!("important uses: {:?}", o.uses);
        assert!(o.latest.len() >= 10, "missing innate bindings");
        let ults: Vec<_> = o
            .uses
            .iter()
            .filter(|(_, _, k)| *k == EffectKind::Ultimate)
            .map(|(tick, _, _)| *tick)
            .collect();
        assert_eq!(ults, [112377]);
        assert!(
            o.uses
                .contains(&(112141, "ability_blood_bomb".into(), EffectKind::Ability))
        );
        assert!(
            o.uses
                .contains(&(111990, "upgrade_warp_stone".into(), EffectKind::Ability))
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires the packaged broadcast and mounted ability catalog through the Apollo use"]
    fn recorded_important_use_production_adapter_follows_controlled_bindings() -> Result<()> {
        anyhow::ensure!(crate::vpk::shared_pak01().is_some(), "missing authored ability catalog");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        let file = File::open(path)?;
        assert_eq!(file.metadata()?.len(), 6_389_803);
        let mut o = Observed {
            through: 112377,
            inspect_wire_controls: true,
            ..Default::default()
        };
        let stream = BroadcastFile::start_reading(BufReader::new(file));
        let end = Parser::from_stream_with_visitor(stream, &mut o)?.run_to_end()
            .expect_err("missing exact boundary after the original use");
        anyhow::ensure!(end.is::<InspectionComplete>(), "recorded #365 probe failed: {end:#}");
        assert_eq!(o.checked_wire_controls, 1, "original capability required, no conditional skip");
        Ok(())
    }

    #[test]
    #[ignore = "requires the two historical parry demos; probes bounded production frames"]
    fn recorded_parry_outcomes_reach_production_frames() -> Result<()> {
        use crate::ingest::source2::demo_window::scan_demo;
        use std::sync::Mutex;
        let folder = crate::vpk::find_deadlock_root()?.join("game/citadel/replays");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let rows = Arc::clone(&seen);
        scan_demo(&folder.join("141230379.dem"), 6434, move |frame| {
            if matches!(frame.tick, 3705..=3707 | 6432..=6434) {
                let victim = frame
                    .players
                    .iter()
                    .find(|p| p.pawn_handle == Some(1310808))
                    .expect("exact victim lifetime visible");
                let edge = victim.animation.parried_by;
                if let Some(owner) = edge {
                    let p = frame
                        .players
                        .iter()
                        .find(|p| p.pawn_handle == Some(owner))
                        .expect("exact defender lifetime visible");
                    assert!(p.alive() && victim.alive());
                    assert!(p.animation.guard.is_some_and(|guard| {
                        guard
                            .result
                            .is_some_and(|(_, r)| r == ParryResult::Deflected)
                    }));
                }
                rows.lock().unwrap().push((frame.tick, edge));
            }
            true
        })?;
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (3705, None),
                (3706, Some(16646235)),
                (3707, None),
                (6432, None),
                (6433, Some(10666063)),
                (6434, None),
            ]
        );
        let flag_edge = Arc::new(Mutex::new(false));
        let saw = Arc::clone(&flag_edge);
        scan_demo(&folder.join("90440376.dem"), 3940, move |frame| {
            if frame.tick == 3940 {
                let p = frame
                    .players
                    .iter()
                    .find(|p| p.pawn_handle == Some(802886))
                    .expect("exact lifetime visible at raw bit transition");
                assert!(p.animation.parry.is_some_and(|x| x.enabled == Some(true)
                    && x.predicted == Some(true)
                    && x.start == Some(0.)));
                assert!(p.animation.guard.is_none());
                *saw.lock().unwrap() = true;
            }
            true
        })?;
        assert!(*flag_edge.lock().unwrap());
        Ok(())
    }

    #[test]
    #[ignore = "requires the three historical parry demos; run with --nocapture"]
    fn recorded_parry_owners_and_outcomes() -> Result<()> {
        let folder = crate::vpk::find_deadlock_root()?.join("game/citadel/replays");
        for (id, through) in [(141230379, 6500), (50403789, 3030), (90440376, 4076)] {
            let mut o = Observed {
                through,
                ..Default::default()
            };
            let reader = BufReader::new(File::open(folder.join(format!("{id}.dem")))?);
            let mut parser =
                Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut o)?;
            match parser.run_to_end() {
                Err(e) if e.is::<InspectionComplete>() => (),
                other => other?,
            }
            drop(parser);
            println!("demo={id} starts={:?}, uses={:?}", o.starts, o.uses);
            for &(t, owner, resource, index) in &o.starts {
                let (hero, p) = o
                    .snapshots
                    .get(&(owner, t))
                    .unwrap_or_else(|| panic!("no owner {owner} at {t}"));
                println!(
                    "demo={id} tick={t} index={index} resource={resource:016x} hero={hero} {p:?}"
                );
                assert_eq!(p.owner, owner);
            }
            match id {
                141230379 => {
                    assert_eq!(
                        o.confirmed,
                        [(3706, 16646235, 1310808), (6433, 10666063, 1310808)]
                    );
                    assert!(o.starts.contains(&(3698, 16646235, ACTIVE, 1930)));
                    assert!(o.starts.contains(&(3706, 16646235, SUCCESS, 1932)));
                    assert!(o.starts.contains(&(6433, 10666063, ACTIVE, 4485)));
                    assert!(o.starts.contains(&(6433, 10666063, SUCCESS, 4486)));
                }
                50403789 => {
                    assert!(o.starts.contains(&(2961, 3000474, ACTIVE, 282)));
                    assert!(o.starts.iter().all(|(_, _, r, _)| *r != SUCCESS));
                }
                _ => {
                    assert!(
                        o.confirmed.is_empty(),
                        "old 338 indices are not full handles"
                    );
                    assert!(o.bit_without_start.contains(&(3940, 802886, None)));
                    assert!(
                        o.uses
                            .contains(&(3574, "synth_barrage".into(), EffectKind::Ability))
                    );
                    for t in [3868, 3974] {
                        assert!(o.uses.contains(&(
                            t,
                            "ability_punkgoat_ult".into(),
                            EffectKind::Ability
                        )));
                    }
                    let owner = o
                        .starts
                        .iter()
                        .find(|(t, _, r, _)| *t == 4010 && *r == ITEM)
                        .expect("item start")
                        .1;
                    assert!(
                        o.starts
                            .iter()
                            .any(|&(t, h, r, _)| t == 4011 && h == owner && r == ITEM_SUCCESS)
                    );
                }
            }
        }
        Ok(())
    }
}
