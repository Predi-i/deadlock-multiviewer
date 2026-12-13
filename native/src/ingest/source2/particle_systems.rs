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
use std::collections::BTreeMap;

const PARTICLE_SYSTEM_CLASS: u64 = fxhash::hash_bytes(b"CParticleSystem");
const EFFECT_INDEX: u64 = fkey_from_path(&["m_iEffectIndex"]);
const ACTIVE: u64 = fkey_from_path(&["m_bActive"]);
const FROZEN: u64 = fkey_from_path(&["m_bFrozen"]);
const START_TIME: u64 = fkey_from_path(&["m_flStartTime"]);
const SERVER_CPS_BASE: u64 = fkey_from_path(&["m_vServerControlPoints"]);
const SERVER_CP_ASSIGN_BASE: u64 = fkey_from_path(&["m_iServerControlPointAssignments"]);
const CP_ENTS_BASE: u64 = fkey_from_path(&["m_hControlPointEnts"]);

struct TrackedSystem {
    serial: u32,
    start_tick: i32,
    visible: bool,
}

#[derive(Default)]
pub(super) struct WorldParticleSystems {
    systems: BTreeMap<i32, TrackedSystem>,
}

impl WorldParticleSystems {
    pub(super) fn enter(&mut self, tick: i32, entity: &Entity) {
        if !entity.serializer_name_heq(PARTICLE_SYSTEM_CLASS) {
            return;
        }
        let idx = entity.index();
        let serial = entity.serial();
        match self.systems.get_mut(&idx) {
            Some(existing) if existing.serial == serial => {
                existing.visible = true;
            }
            _ => {
                self.systems.insert(
                    idx,
                    TrackedSystem {
                        serial,
                        start_tick: tick,
                        visible: true,
                    },
                );
            }
        }
    }

    pub(super) fn leave(&mut self, index: i32) {
        if let Some(sys) = self.systems.get_mut(&index) {
            sys.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        self.systems.remove(&index);
    }

    pub(super) fn append_snapshot<'a>(
        &self,
        out: &mut Vec<NativeParticleInstance>,
        world: WorldOrigin,
        get_entity: impl Fn(i32) -> Option<&'a Entity>,
        resolve_handle: impl Fn(u32) -> Option<([f32; 3], Option<[f32; 4]>)>,
    ) {
        for (&idx, tracked) in &self.systems {
            if !tracked.visible {
                continue;
            }
            let Some(entity) = get_entity(idx) else {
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
                        index: cp_idx as u8,
                        position: pos,
                        orientation: [0.0, 0.0, 0.0, 1.0],
                    });
                }
            }

            // Linked control point entities (m_hControlPointEnts[0..64])
            for cp_idx in 0u64..16 {
                let elem_hash = fxhash::add_u64_to_hash(0, cp_idx);
                let handle_key = fxhash::add_u64_to_hash(CP_ENTS_BASE, elem_hash);
                let Some(handle) = unsigned(entity, handle_key) else {
                    continue;
                };
                if entity_index(handle).is_none() {
                    continue;
                }
                if let Some((pos, rot)) = resolve_handle(handle) {
                    let orient = rot.unwrap_or([0.0, 0.0, 0.0, 1.0]);
                    if let Some(existing) = points.iter_mut().find(|p| p.index == cp_idx as u8) {
                        existing.position = pos;
                        existing.orientation = orient;
                    } else {
                        points.push(ControlPointSample {
                            index: cp_idx as u8,
                            position: pos,
                            orientation: orient,
                        });
                    }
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
