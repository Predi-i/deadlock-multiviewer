//! Generic tracker for networked Source 2 `CParticleSystem` entities.
//!
//! Covers map-placed interactive VFX such as air-vent updrafts (`particles/environment/fan_wind.vpcf`),
//! teleporter loops, base/environmental effects, and any gameplay ability that spawns a
//! `CParticleSystem` entity rather than a `CUserMsgParticleManager` packet.

use super::entities::{WorldOrigin, entity_index, scene_rotation, unsigned, unsigned_u64};
use crate::{
    TICKS_PER_SECOND,
    match_state::particles::{
        ControlPointSample, NativeParticleInstance, WORLD_PARTICLE_SYSTEM_TAG,
    },
};
use haste::{
    entities::{Entity, fkey_from_path},
    fxhash,
};
use std::{collections::{BTreeMap, HashMap, hash_map::Entry}, num::NonZeroU32};

const PARTICLE_SYSTEM_CLASS: u64 = fxhash::hash_bytes(b"CParticleSystem");
const EFFECT_INDEX: u64 = fkey_from_path(&["m_iEffectIndex"]);
const ACTIVE: u64 = fkey_from_path(&["m_bActive"]);
const FROZEN: u64 = fkey_from_path(&["m_bFrozen"]);
const START_TIME: u64 = fkey_from_path(&["m_flStartTime"]);
const SERVER_CPS_BASE: u64 = fkey_from_path(&["m_vServerControlPoints"]);
const SERVER_CP_ASSIGN_BASE: u64 = fkey_from_path(&["m_iServerControlPointAssignments"]);
const CP_ENTS_BASE: u64 = fkey_from_path(&["m_hControlPointEnts"]);

// Networked EHANDLE uses 14 edict bits and 10 serial bits, leaving the
// upper byte available for the CP slot. Keep an independent full Haste serial
// (17 wire bits at entity CREATE) without expanding the old sparse tuple.
const WORLD_HANDLE_MASK: u32 = 0x00ff_ffff;
const WORLD_SLOT_SHIFT: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorldBinding {
    slot_and_handle: u32,
    serial_plus_one: Option<NonZeroU32>,
}

impl WorldBinding {
    fn new(slot: u8, handle: u32) -> Option<Self> {
        (handle < WORLD_HANDLE_MASK && entity_index(handle).is_some()).then_some(Self {
            slot_and_handle: (u32::from(slot) << WORLD_SLOT_SHIFT) | handle,
            serial_plus_one: None,
        })
    }

    fn slot(self) -> u8 {
        (self.slot_and_handle >> WORLD_SLOT_SHIFT) as u8
    }

    fn handle(self) -> u32 {
        self.slot_and_handle & WORLD_HANDLE_MASK
    }

    fn serial(self) -> Option<u32> {
        self.serial_plus_one.map(|serial| serial.get() - 1)
    }

    fn pending_handle(self) -> Option<u32> {
        self.serial_plus_one.is_none().then(|| self.handle())
    }

    fn observe_first_serial(&mut self, serial_at: &impl Fn(i32) -> Option<u32>) {
        if self.serial_plus_one.is_none()
            && let Some(serial) = entity_index(self.handle()).and_then(serial_at)
        {
            self.pin_serial(serial);
        }
    }

    fn pin_serial(&mut self, serial: u32) {
        if self.serial_plus_one.is_none() && serial & 0x3ff == self.handle() >> 14 {
            self.serial_plus_one = serial.checked_add(1).and_then(NonZeroU32::new);
        }
    }

    fn resolve<T>(self, read_pose: &impl Fn(u32, u32) -> Option<T>) -> Option<T> {
        read_pose(self.handle(), self.serial()?)
    }
}

// Scan the 64 wire slots only on a world entity change, not per frame or
// actor Create. Index only unresolved sparse CPs, and keep unchanged full pins.
fn refresh_bindings(
    bindings: &mut Vec<WorldBinding>,
    mut read: impl FnMut(u8) -> Option<u32>,
    serial_at: impl Fn(i32) -> Option<u32>,
    mut update_pending: impl FnMut(u8, Option<u32>, Option<u32>),
) {
    let mut i = 0;
    for slot in 0..64 {
        let wire = read(slot).and_then(|handle| WorldBinding::new(slot, handle));
        if bindings.get(i).is_some_and(|b| b.slot() == slot) {
            let previous = bindings[i].pending_handle();
            let Some(wire) = wire else {
                bindings.remove(i);
                update_pending(slot, previous, None);
                continue;
            };
            let binding = &mut bindings[i];
            if binding.slot_and_handle != wire.slot_and_handle {
                *binding = wire;
            }
            binding.observe_first_serial(&serial_at);
            update_pending(slot, previous, binding.pending_handle());
            i += 1;
        } else if let Some(mut wire) = wire {
            wire.observe_first_serial(&serial_at);
            update_pending(slot, None, wire.pending_handle());
            bindings.insert(i, wire);
            i += 1;
        }
    }
}

#[derive(Default)]
struct PendingWorldBindings {
    by_handle: HashMap<u32, Vec<(i32, u8)>>,
}

impl PendingWorldBindings {
    fn change(&mut self, target: (i32, u8), previous: Option<u32>, current: Option<u32>) {
        if previous == current {
            return;
        }
        if let Some(handle) = previous
            && let Entry::Occupied(mut bucket) = self.by_handle.entry(handle)
        {
            bucket.get_mut().retain(|slot| *slot != target);
            if bucket.get().is_empty() {
                bucket.remove();
            }
        }
        if let Some(handle) = current {
            self.by_handle.entry(handle).or_default().push(target);
        }
    }
}

fn binding_handle(entity: &Entity, cp: u8) -> Option<u32> {
    let element = fxhash::add_u64_to_hash(0, u64::from(cp));
    unsigned(entity, fxhash::add_u64_to_hash(CP_ENTS_BASE, element))
}

struct TrackedSystem {
    serial: u32,
    start_tick: i32,
    visible: bool,
    bindings: Vec<WorldBinding>,
}

#[derive(Default)]
pub(super) struct WorldParticleSystems {
    systems: BTreeMap<i32, TrackedSystem>,
    pending: PendingWorldBindings,
}

impl WorldParticleSystems {
    pub(super) fn enter(
        &mut self,
        tick: i32,
        entity: &Entity,
        serial_at: impl Fn(i32) -> Option<u32>,
    ) {
        if !entity.serializer_name_heq(PARTICLE_SYSTEM_CLASS) {
            return;
        }
        self.track_system(tick, entity.index(), entity.serial(), |cp| binding_handle(entity, cp), serial_at);
    }

    fn track_system(
        &mut self,
        tick: i32,
        index: i32,
        serial: u32,
        read: impl FnMut(u8) -> Option<u32>,
        serial_at: impl Fn(i32) -> Option<u32>,
    ) {
        if self.systems.get(&index).is_some_and(|old| old.serial != serial) {
            self.remove(index);
        }
        self.systems.entry(index).or_insert_with(|| TrackedSystem {
            serial, start_tick: tick, visible: true, bindings: Vec::new(),
        }).visible = true;
        self.refresh(index, serial, read, serial_at);
    }

    fn refresh(
        &mut self,
        index: i32,
        serial: u32,
        read: impl FnMut(u8) -> Option<u32>,
        serial_at: impl Fn(i32) -> Option<u32>,
    ) {
        let Some(system) = self.systems.get_mut(&index).filter(|system| system.serial == serial)
            else { return };
        let pending = &mut self.pending;
        refresh_bindings(&mut system.bindings, read, serial_at, |slot, before, after| {
            pending.change((index, slot), before, after);
        });
    }

    pub(super) fn update(&mut self, entity: &Entity, serial_at: impl Fn(i32) -> Option<u32>) {
        if entity.serializer_name_heq(PARTICLE_SYSTEM_CLASS) {
            self.refresh(entity.index(), entity.serial(), |cp| binding_handle(entity, cp), serial_at);
        }
    }

    pub(super) fn observe_actor_create(&mut self, index: i32, serial: u32) {
        if self.pending.by_handle.is_empty() || !(0..(1 << 14)).contains(&index)
            || serial == u32::MAX
        {
            return;
        }
        // An edict can reenter with another generation/class without a
        // visible DELETE for the old world system. Its pending edges have
        // ceased to own those properties; retire them before matching.
        if self.systems.get(&index).is_some_and(|old| old.serial != serial) {
            self.remove(index);
        }
        let wire = ((serial & 0x3ff) << 14) | index as u32;
        // Exact bucket only. A compatible generation can be created and removed
        // inside one command, with no projected world frame in between.
        let Some(targets) = self.pending.by_handle.remove(&wire) else { return };
        for (system, slot) in targets {
            let Some(system) = self.systems.get_mut(&system) else { continue };
            let Ok(i) = system.bindings.binary_search_by_key(&slot, |cp| cp.slot()) else { continue };
            let binding = &mut system.bindings[i];
            if binding.pending_handle() == Some(wire) {
                binding.pin_serial(serial);
            }
        }
    }

    pub(super) fn leave(&mut self, index: i32) {
        if let Some(sys) = self.systems.get_mut(&index) {
            sys.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        if let Some(old) = self.systems.remove(&index) {
            for binding in old.bindings {
                if let Some(handle) = binding.pending_handle() {
                    self.pending.change((index, binding.slot()), Some(handle), None);
                }
            }
        }
    }

    pub(super) fn append_snapshot<'a>(
        &self,
        out: &mut Vec<NativeParticleInstance>,
        world: WorldOrigin,
        get_entity: impl Fn(i32) -> Option<&'a Entity>,
        resolve_handle: impl Fn(u32, u32) -> Option<([f32; 3], Option<[f32; 4]>)>,
    ) {
        for (&idx, tracked) in &self.systems {
            if !tracked.visible {
                continue;
            }
            let Some(entity) = get_entity(idx).filter(|e| e.serial() == tracked.serial) else {
                continue;
            };
            let active = entity.get_value::<bool>(&ACTIVE).unwrap_or(false);
            if !active {
                continue;
            }
            let frozen = entity.get_value::<bool>(&FROZEN).unwrap_or(false);
            if frozen {
                continue;
            }
            let Some(resource) = unsigned_u64(entity, EFFECT_INDEX)
                .filter(|&id| id != 0 && id != u64::MAX)
            else {
                continue;
            };
            let Some(origin) = world.position(entity) else {
                continue;
            };
            let orientation = scene_rotation(entity)
                .map(|angles| {
                    let q = bevy::math::Quat::from_euler(
                        bevy::math::EulerRot::ZYX,
                        angles[1].to_radians(),
                        angles[0].to_radians(),
                        angles[2].to_radians(),
                    );
                    [q.x, q.y, q.z, q.w]
                })
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);

            let mut points = Vec::with_capacity(5);
            points.push(ControlPointSample {
                binding_current: true,
                index: 0,
                position: origin,
                orientation,
            });

            // Server control point overrides (4 slots: m_vServerControlPoints + m_iServerControlPointAssignments)
            for slot in 0u64..4 {
                let elem_hash = fxhash::add_u64_to_hash(0, slot);
                let assign_key = fxhash::add_u64_to_hash(SERVER_CP_ASSIGN_BASE, elem_hash);
                let vec_key = fxhash::add_u64_to_hash(SERVER_CPS_BASE, elem_hash);
                let Some(cp_idx) = unsigned(entity, assign_key) else {
                    continue;
                };
                if cp_idx >= 64 {
                    continue;
                }
                let Some(pos) = entity
                    .get_value::<[f32; 3]>(&vec_key)
                    .filter(|v| v.iter().all(|c| c.is_finite()))
                else {
                    continue;
                };
                if cp_idx == 0 && pos == [0.0, 0.0, 0.0] {
                    continue;
                }
                if let Some(existing) = points.iter_mut().find(|p| p.index == cp_idx as u8) {
                    existing.position = pos;
                } else {
                    points.push(ControlPointSample {
                        binding_current: true,
                        index: cp_idx as u8,
                        position: pos,
                        orientation: [0.0, 0.0, 0.0, 1.0],
                    });
                }
            }

            for &binding in &tracked.bindings {
                let cp_idx = binding.slot();
                if let Some((pos, rot)) = binding.resolve(&resolve_handle) {
                    let orient = rot.unwrap_or([0.0, 0.0, 0.0, 1.0]);
                    if let Some(existing) = points.iter_mut().find(|p| p.index == cp_idx) {
                        existing.position = pos;
                        existing.orientation = orient;
                        existing.binding_current = true;
                    } else {
                        points.push(ControlPointSample {
                            binding_current: true,
                            index: cp_idx,
                            position: pos,
                            orientation: orient,
                        });
                    }
                } else if let Some(existing) = points.iter_mut().find(|p| p.index == cp_idx) {
                    existing.binding_current = false;
                }
            }

            let start_tick = entity
                .get_value::<f32>(&START_TIME)
                .filter(|t| t.is_finite() && *t > 0.0)
                .map(|t| (t * TICKS_PER_SECOND as f32).round() as i32)
                .unwrap_or(tracked.start_tick);

            let id = WORLD_PARTICLE_SYSTEM_TAG
                | ((idx as u32 as u64) << 32)
                | u64::from(tracked.serial);

            out.push(NativeParticleInstance {
                id,
                resource,
                start_tick,
                stop_tick: None,
                released: false,
                visible: true,
                tint: None,
                points,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, mem::size_of};

    #[test]
    fn sparse_world_links_include_last_cp_and_forget_old_handles() {
        assert_eq!(size_of::<WorldBinding>(), size_of::<(u8, u32)>());
        let mut world = WorldParticleSystems::default();
        world.track_system(10, 70, 1, |cp| match cp {
            0 => Some(1),
            15 => Some(0x00ff_ffff),
            16 => Some(2),
            30 => Some(u32::MAX),
            31 => Some(0x0100_0000),
            63 => Some(3),
            _ => None,
        }, |_| Some(1024));
        assert!(world.pending.by_handle.is_empty());
        fn rows(world: &WorldParticleSystems) -> Vec<(u8, u32, Option<u32>)> {
            world.systems[&70].bindings.iter().map(|b| (b.slot(), b.handle(), b.serial())).collect()
        }
        assert_eq!(rows(&world), [(0, 1, Some(1024)), (16, 2, Some(1024)), (63, 3, Some(1024))]);
        world.refresh(70, 1, |cp| (cp == 63).then_some((5 << 14) | 3), |_| Some(5));
        assert_eq!(rows(&world), [(63, (5 << 14) | 3, Some(5))]);
        world.refresh(70, 1, |_| None, |_| None);
        assert!(rows(&world).is_empty());
    }

    #[test]
    fn sparse_world_link_refuses_aliased_full_serial_without_implicit_rebind() {
        let mut world = WorldParticleSystems::default();
        let k = (7 << 14) | 37;
        let same = |cp| (cp == 63).then_some(k);
        let live_serial = Cell::new(0);
        let visible = Cell::new(false);
        let get_serial = |idx| (idx == 37).then(|| live_serial.get());
        let read_pose = |wire, pinned| {
            assert_eq!(wire, k);
            (visible.get() && live_serial.get() == pinned).then_some([10., 20., 30.])
        };

        // No snapshot between the compatible actor CREATE, DELETE and alias CREATE.
        world.track_system(10, 70, 1, same, get_serial);
        assert_eq!(world.pending.by_handle[&k], [(70, 63)]);
        world.observe_actor_create(37, 8);
        world.observe_actor_create(38, 1031);
        assert_eq!(world.systems[&70].bindings[0].serial(), None);
        world.leave(70);
        live_serial.set(1031);
        world.observe_actor_create(37, 1031);
        assert!(world.pending.by_handle.is_empty());
        assert_eq!(world.systems[&70].bindings[0].serial(), Some(1031));
        assert_eq!(world.systems[&70].bindings[0].resolve(&read_pose), None);
        world.remove(37);
        live_serial.set(2055);
        visible.set(true);
        world.observe_actor_create(37, 2055);
        world.track_system(11, 70, 1, same, get_serial);
        assert_eq!(world.systems[&70].bindings[0].serial(), Some(1031));
        assert_eq!(world.systems[&70].bindings[0].resolve(&read_pose), None);
        live_serial.set(1031);
        assert_eq!(world.systems[&70].bindings[0].resolve(&read_pose), Some([10., 20., 30.]));

        // Observed explicit clear permits a fresh association and uses the
        // already-current full identity when actor CREATE predates assignment.
        world.refresh(70, 1, |_| None, |_| None);
        live_serial.set(2055);
        world.refresh(70, 1, same, get_serial);
        assert_eq!(world.systems[&70].bindings[0].serial(), Some(2055));
        assert_eq!(world.systems[&70].bindings[0].resolve(&read_pose), Some([10., 20., 30.]));
    }

    #[test]
    fn pending_world_bindings_follow_only_current_sparse_assignments() {
        let mut world = WorldParticleSystems::default();
        let key = (7 << 14) | 37;
        let other = (7 << 14) | 39;
        world.track_system(10, 70, 1, |cp| (cp == 63).then_some(key), |_| None);
        world.track_system(10, 71, 2, |cp| (cp == 2).then_some(key), |_| None);
        assert_eq!(world.pending.by_handle[&key], [(70, 63), (71, 2)]);

        // A world property change and a deletion before CREATE clear only
        // their exact old edges, not other slots or low-serial buckets.
        world.refresh(70, 1, |cp| (cp == 63).then_some(other), |_| None);
        world.remove(71);
        assert!(!world.pending.by_handle.contains_key(&key));
        assert_eq!(world.pending.by_handle[&other], [(70, 63)]);
        world.observe_actor_create(37, 1031);
        assert_eq!(world.systems[&70].bindings[0].serial(), None);
        world.observe_actor_create(39, 2055);
        assert_eq!(world.systems[&70].bindings[0].serial(), Some(2055));
        assert!(world.pending.by_handle.is_empty());

        // Reuse of the world's own edict cleans up old pending routes too.
        world.track_system(12, 72, 1, |cp| (cp == 5).then_some(key), |_| None);
        world.track_system(13, 72, 2, |cp| (cp == 6).then_some(other), |_| None);
        world.observe_actor_create(37, 3079);
        assert!(world.systems[&72].bindings[0].serial().is_none());
        world.observe_actor_create(39, 3079);
        assert_eq!(world.systems[&72].bindings[0].serial(), Some(3079));
        assert!(world.pending.by_handle.is_empty());

        // A non-world replacement may not call track_system or deliver a
        // visible delete for the old world edict.
        world.track_system(14, 73, 3, |cp| (cp == 63).then_some(key), |_| None);
        world.observe_actor_create(73, 4);
        assert!(world.pending.by_handle.is_empty());
        assert!(!world.systems.contains_key(&73));
    }
}
