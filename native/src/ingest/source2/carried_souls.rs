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
                match packet.kind {
                    5 => {
                        if let Some(binding) = &packet.bind
                            && let Some(owner) = binding.handle
                                .filter(|&owner| entity_index(owner).is_some())
                            && binding.point == 0
                        {
                            entry.owner = owner;
                        }
                    }
                    11 => {
                        if let Some(visibility) = &packet.visibility {
                            entry.visible = visibility.draw;
                        }
                    }
                    27 => {
                        if let Some(transform) = &packet.transform
                            && transform.point == 1
                            && let Some(x) = transform.position.as_ref().and_then(|position| position.x)
                            && x.is_finite()
                        {
                            // Radius 0.5, scaled by the clamped CP1.x remap [1,3] -> [1,4].
                            entry.scale = Some(0.5 + (x.clamp(1.0, 3.0) - 1.0) * 0.75);
                        }
                    }
                    _ => unreachable!("outer carried-soul update kind already matched"),
                }
            }
            _ => {}
        }
    }

    /// Query immediately after apply. The model path owns only CREATEs that
    /// actually acquired a carrier. Index reuse removes the preceding owner.
    pub(super) fn owns_create(&self, packet: &ParticleMessage) -> bool {
        packet.kind == 0 && packet.index.is_some_and(|id| self.0.contains_key(&id))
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
    fn only_a_claimed_create_uses_the_dedicated_model() {
        use super::{CarriedSouls, ParticleMessage, SOUL_BAG};
        use super::super::particles::Create;

        let mut tracker = CarriedSouls::default();
        for (index, owner) in [(7, 9), (8, 41)] {
            let mut packet = ParticleMessage {
                kind: 0,
                index: Some(index),
                create: Some(Create {
                    resource: SOUL_BAG,
                    owner: Some(owner),
                    ..Default::default()
                }),
                ..Default::default()
            };
            tracker.apply(5, &packet);
            assert!(tracker.owns_create(&packet));
            packet.kind = 5;
            tracker.apply(5, &packet);
            assert!(!tracker.owns_create(&packet));
            packet.kind = 0;
            packet.create.as_mut().unwrap().owner = Some(u32::MAX);
            tracker.apply(6, &packet);
            assert!(!tracker.owns_create(&packet));
            packet.create.as_mut().unwrap().owner = Some(owner);
            tracker.apply(7, &packet);
            assert!(tracker.owns_create(&packet));
            packet.create.as_mut().unwrap().resource ^= 1;
            tracker.apply(7, &packet);
            assert!(!tracker.owns_create(&packet));
        }
    }

    #[test]
    fn carried_bag_updates_consume_only_their_own_typed_payload() {
        use super::{CarriedSouls, ParticleMessage, SOUL_BAG};
        use super::super::particles::{Bind, ControlPointTransform, Create, DrawState};
        use haste::valveprotos::common::CMsgVector;
        use prost::Message as _;

        let pos = |[x, y, z]: [f32; 3]| CMsgVector {
            x: Some(x), y: Some(y), z: Some(z), w: None,
        };
        let apply = |tracker: &mut CarriedSouls, tick, msg: ParticleMessage| {
            let encoded = msg.encode_to_vec();
            tracker.apply(tick, &ParticleMessage::decode(encoded.as_slice()).unwrap());
        };
        // Same initial ordering and values as the two retained bag lifetimes.
        let observed = [
            (112686, 83050, 3473504, 22, [-5555.21875, -5657., 871.90625], 1.146),
            (113405, 83387, 12288084, 19, [6821.46875, 3461.59375, 433.40625], 1.94),
        ];
        for (kind, present, owner, visible, scale) in [
            (5, true, 41, true, 0.6095), (11, true, 3473504, false, 0.6095),
            (27, true, 3473504, true, 2.), (5, false, 3473504, true, 0.6095),
            (11, false, 3473504, true, 0.6095), (27, false, 3473504, true, 0.6095),
        ] {
            let mut tracker = CarriedSouls::default();
            for (tick, id, owner, attachment, fallback, x) in observed {
                apply(&mut tracker, tick, ParticleMessage {
                    kind: 0, index: Some(id), create: Some(Create {
                        resource: SOUL_BAG, owner: Some(owner), attach_type: Some(2),
                    }), ..Default::default()
                });
                apply(&mut tracker, tick, ParticleMessage {
                    kind: 5, index: Some(id), bind: Some(Bind {
                        point: 0, handle: Some(owner), attachment: Some(attachment),
                        attach_type: Some(5), fallback: Some(pos(fallback)), ..Default::default()
                    }), ..Default::default()
                });
                apply(&mut tracker, tick, ParticleMessage {
                    kind: 27, index: Some(id), transform: Some(ControlPointTransform {
                        point: 1, position: Some(pos([x, 1., 1.])), orientation: None,
                    }), ..Default::default()
                });
            }
            assert!((tracker.sample(3473504).unwrap().scale - 0.6095).abs() < 1e-4);
            // Contradictory nested fields are synthetic; no such packet is claimed
            // in the recording. Only the matching kind may mutate this lifetime.
            apply(&mut tracker, 113406, ParticleMessage {
                kind, index: Some(83050),
                bind: (present || kind != 5).then_some(Bind {
                    point: 0, handle: Some(41), ..Default::default()
                }),
                visibility: (present || kind != 11).then_some(DrawState { draw: false }),
                transform: (present || kind != 27).then_some(ControlPointTransform {
                    point: 1, position: Some(pos([3., 1., 1.])), orientation: None,
                }), ..Default::default()
            });
            let entry = &tracker.0[&83050];
            assert_eq!((entry.owner, entry.visible), (owner, visible), "kind {kind}");
            assert!((entry.scale.unwrap() - scale).abs() < 1e-4, "kind {kind}");
            assert!((tracker.sample(12288084).unwrap().scale - 1.205).abs() < 1e-4);
        }
    }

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
