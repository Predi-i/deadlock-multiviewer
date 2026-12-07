use super::{entities::entity_index, particles::ParticleMessage};
use crate::{match_state::pickups::CarriedSoulBag, source2_resource::resource_id};
use std::collections::BTreeMap;

const SOUL_BAG: u64 = resource_id("particles/generic/holding_gold_neutral.vpcf");

struct Instance {
    tick: i32,
    owner: u32,
    scale: Option<f32>,
    visible: bool,
}

#[derive(Default)]
pub(super) struct CarriedSouls(BTreeMap<u32, Instance>);

impl CarriedSouls {
    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        if packet.kind == 8 {
            if let Some(owner) = packet
                .destroy_involving
                .as_ref()
                .and_then(|event| event.handle)
            {
                self.0.retain(|_, entry| entry.owner != owner);
            }
        } else if packet.kind == 23 {
            if let Some(event) = &packet.destroy_named
                && event.resource == SOUL_BAG
            {
                self.0
                    .retain(|_, entry| event.owner.is_some_and(|owner| owner != entry.owner));
            }
        }
        let Some(index) = packet.index else { return };
        match packet.kind {
            0 => {
                self.0.remove(&index);
                if let Some(create) = &packet.create
                    && create.resource == SOUL_BAG
                    && let Some(owner) = create.owner.filter(|&owner| entity_index(owner).is_some())
                {
                    self.0.insert(
                        index,
                        Instance {
                            tick,
                            owner,
                            scale: None,
                            visible: true,
                        },
                    );
                }
            }
            7 | 9 => {
                self.0.remove(&index);
            }
            5 | 11 | 27 => {
                let Some(entry) = self.0.get_mut(&index) else {
                    return;
                };
                if let Some(binding) = &packet.bind
                    && let Some(owner) = binding
                        .handle
                        .filter(|&owner| entity_index(owner).is_some())
                    && binding.point == 0
                {
                    entry.owner = owner;
                }
                if let Some(visibility) = &packet.visibility {
                    entry.visible = visibility.draw;
                }
                if let Some(transform) = &packet.transform
                    && transform.point == 1
                    && let Some(x) = transform.position.as_ref().and_then(|position| position.x)
                    && x.is_finite()
                {
                    // holding_gold_neutral_model initializes radius to 0.5 and
                    // scales it by the clamped CP1.x remap from [1, 3] to [1, 4].
                    entry.scale = Some(0.5 + (x.clamp(1.0, 3.0) - 1.0) * 0.75);
                }
            }
            _ => {}
        }
    }

    pub(super) fn remove_pawn(&mut self, index: i32) {
        self.0
            .retain(|_, entry| entity_index(entry.owner) != Some(index));
    }

    pub(super) fn sample(&self, owner: u32) -> Option<CarriedSoulBag> {
        self.0
            .iter()
            .filter(|(_, entry)| entry.owner == owner && entry.visible)
            .max_by_key(|(_, entry)| entry.tick)
            .and_then(|(&particle, entry)| {
                Some(CarriedSoulBag {
                    particle,
                    scale: entry.scale?,
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn recorded_carried_bags_resize_independently() -> anyhow::Result<()> {
        let recording = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !recording.is_file() {
            return Ok(());
        }
        let frames = crate::ingest::replay_frames(&recording)?;
        let scale = |tick, particle| {
            frames
                .iter()
                .find(|frame| frame.tick == tick)
                .unwrap()
                .players
                .iter()
                .filter_map(|player| player.soul_bag)
                .find(|bag| bag.particle == particle)
                .unwrap()
                .scale
        };
        for (tick, particle, expected) in [
            (112686, 83050, 0.6095),
            (112687, 83050, 0.599),
            (112700, 83050, 0.7085),
            (112752, 83050, 0.6965),
            (113405, 83387, 1.205),
            (113406, 83387, 1.196),
        ] {
            assert!(
                (scale(tick, particle) - expected).abs() < 0.0001,
                "tick {tick}, particle {particle}"
            );
        }
        Ok(())
    }
}
