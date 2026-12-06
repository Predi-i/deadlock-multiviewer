use std::collections::BTreeMap;

use super::particles::ParticleMessage;
use crate::{
    content::essence_bomb as recipe,
    match_state::world_effects::{WorldEffect, WorldEffectKind},
};

struct Area {
    start_tick: i32,
    kind: WorldEffectKind,
    position: Option<[f32; 3]>,
    radius: Option<f32>,
}

impl Area {
    fn sample(&self, index: u32) -> Option<WorldEffect> {
        Some(WorldEffect {
            index,
            serial: None,
            kind: self.kind,
            start_tick: self.start_tick,
            position: self.position?,
            radius: self.radius?,
        })
    }
}

#[derive(Default)]
pub(super) struct EssenceBombs {
    areas: BTreeMap<u32, Area>,
    released: Vec<(i32, WorldEffect)>,
}

impl EssenceBombs {
    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        let Some(index) = packet.index else { return };
        match packet.kind {
            0 => {
                self.areas.remove(&index);
                let kind = match packet.create.as_ref().map(|message| message.resource) {
                    Some(recipe::WARNING) => WorldEffectKind::Warning,
                    Some(recipe::EXPLOSION) => WorldEffectKind::Explosion,
                    Some(recipe::RESIDUE) => WorldEffectKind::Residue,
                    _ => return,
                };
                self.areas.insert(
                    index,
                    Area {
                        start_tick: tick,
                        kind,
                        position: None,
                        radius: None,
                    },
                );
            }
            7 => {
                self.areas.remove(&index);
            }
            9 => {
                // Release frees the network index. Authored one-shots keep playing locally.
                if let Some(area) = self.areas.remove(&index)
                    && let Some(effect) = area.sample(index)
                {
                    let lifetime = match effect.kind {
                        WorldEffectKind::Warning => recipe::ARM_TICKS,
                        WorldEffectKind::Explosion => recipe::FLASH_TICKS,
                        _ => return,
                    };
                    self.released.push((effect.start_tick + lifetime, effect));
                }
            }
            27 => {
                if let Some((area, transform)) =
                    self.areas.get_mut(&index).zip(packet.transform.as_ref())
                    && let Some(vector) = &transform.position
                {
                    let radius_cp = if area.kind == WorldEffectKind::Warning {
                        2
                    } else {
                        1
                    };
                    match transform.point {
                        0 => {
                            let point = [vector.x(), vector.y(), vector.z()];
                            area.position = point.iter().all(|v| v.is_finite()).then_some(point);
                        }
                        point if point == radius_cp => {
                            let radius = vector.x();
                            area.radius = (radius.is_finite() && radius > 0.).then_some(radius);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn sample(&mut self, tick: i32) -> impl Iterator<Item = WorldEffect> + '_ {
        self.released.retain(|(end, _)| tick < *end);
        self.areas
            .iter()
            .filter_map(|(&index, area)| area.sample(index))
            .chain(self.released.iter().map(|(_, effect)| *effect))
    }
}
