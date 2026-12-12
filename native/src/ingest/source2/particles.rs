use std::collections::{BTreeMap, HashMap};

use haste::{
    entities::EntityContainer,
    valveprotos::common::{CMsgQuaternion, CMsgVector},
};
#[cfg(test)]
use prost::Message as _;

use super::entities::{PAWN, WorldOrigin, entity_index};
use crate::match_state::links::{EffectLink, LinkEndpoint, LinkKind};

pub(super) const PARTICLE_MANAGER: u32 = 145;

// Match 147950421 calls ability_life_drain as this resource creates instance
// 84005. Its first two entity bindings match the authored beam and damage event.
const LIFE_DRAIN_RESOURCE: u64 =
    crate::source2_resource::resource_id("particles/abilities/ghost/ghost_life_drain.vpcf");

#[derive(prost::Message)]
pub(super) struct ParticleMessage {
    #[prost(int32, tag = "1")]
    pub(super) kind: i32,
    #[prost(uint32, optional, tag = "2")]
    pub(super) index: Option<u32>,
    #[prost(message, optional, tag = "4")]
    pub(super) create: Option<Create>,
    #[prost(message, optional, tag = "5")]
    pub(super) destroy: Option<Destroy>,
    #[prost(message, optional, tag = "6")]
    pub(super) destroy_involving: Option<DestroyInvolving>,
    #[prost(message, optional, tag = "7")]
    pub(super) update_pos: Option<UpdatePos>,
    #[prost(message, optional, tag = "10")]
    pub(super) update_fallback: Option<UpdatePos>,
    #[prost(message, optional, tag = "11")]
    pub(super) update_offset: Option<UpdateOffset>,
    #[prost(message, optional, tag = "12")]
    pub(super) bind: Option<Bind>,
    #[prost(message, optional, tag = "14")]
    pub(super) visibility: Option<DrawState>,
    #[prost(message, optional, tag = "17")]
    pub(super) update_entity_pos: Option<UpdateEntityPos>,
    #[prost(message, optional, tag = "25")]
    pub(super) tint_and_desat: Option<TintAndDesat>,
    #[prost(message, optional, tag = "26")]
    pub(super) destroy_named: Option<DestroyNamed>,
    #[prost(message, optional, tag = "30")]
    pub(super) transform: Option<ControlPointTransform>,
}

#[derive(prost::Message)]
pub(super) struct UpdatePos {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct UpdateOffset {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) origin_offset: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct UpdateEntityPos {
    #[prost(uint32, optional, tag = "1")]
    pub(super) handle: Option<u32>,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct TintAndDesat {
    #[prost(fixed32, optional, tag = "1")]
    pub(super) tint: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct Create {
    #[prost(fixed64, tag = "1")]
    pub(super) resource: u64,
    #[prost(int32, optional, tag = "2")]
    pub(super) attach_type: Option<i32>,
    #[prost(uint32, optional, tag = "3")]
    pub(super) owner: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct Bind {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(uint32, optional, tag = "2")]
    pub(super) handle: Option<u32>,
    #[prost(int32, optional, tag = "3")]
    pub(super) attach_type: Option<i32>,
    #[prost(int32, optional, tag = "4")]
    pub(super) attachment: Option<i32>,
    #[prost(message, optional, tag = "5")]
    pub(super) fallback: Option<CMsgVector>,
    #[prost(message, optional, tag = "7")]
    pub(super) offset_position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct DrawState {
    #[prost(bool, tag = "1")]
    pub(super) draw: bool,
}

#[derive(prost::Message)]
pub(super) struct Destroy {
    #[prost(bool, tag = "1")]
    pub(super) immediate: bool,
}

#[derive(prost::Message)]
pub(super) struct DestroyInvolving {
    #[prost(bool, tag = "1")]
    pub(super) immediate: bool,
    #[prost(uint32, optional, tag = "3")]
    pub(super) handle: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct DestroyNamed {
    #[prost(fixed64, tag = "1")]
    pub(super) resource: u64,
    #[prost(uint32, optional, tag = "2")]
    pub(super) owner: Option<u32>,
    #[prost(bool, tag = "3")]
    pub(super) immediate: bool,
}

#[derive(prost::Message)]
pub(super) struct ControlPointTransform {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
    #[prost(message, optional, tag = "3")]
    pub(super) orientation: Option<CMsgQuaternion>,
}

struct ActiveLink {
    start_tick: i32,
    resource: u64,
    kind: LinkKind,
    owner: Option<u32>,
    endpoints: [Option<Binding>; 2],
    visible: bool,
    bright: bool,
}

impl ActiveLink {
    fn handles(&self) -> impl Iterator<Item = u32> + '_ {
        self.endpoints
            .iter()
            .flatten()
            .map(|endpoint| endpoint.handle)
            .chain(self.owner)
    }
}

struct Binding {
    handle: u32,
    serial: Option<u32>,
    fallback: Option<[f32; 3]>,
    offset: Option<[f32; 3]>,
}

impl Binding {
    fn new(bind: Bind) -> Option<Self> {
        let handle = bind.handle?;
        entity_index(handle)?;
        Some(Self {
            handle,
            serial: None,
            fallback: bind.fallback.and_then(|position| {
                let position = [position.x?, position.y?, position.z?];
                position
                    .iter()
                    .all(|value| value.is_finite())
                    .then_some(position)
            }),
            offset: None,
        })
    }

    fn resolve(
        &mut self,
        resolve: &impl Fn(u32) -> Option<(LinkEndpoint, u32)>,
    ) -> Option<LinkEndpoint> {
        let (mut sample, serial) = resolve(self.handle)?;
        if *self.serial.get_or_insert(serial) != serial {
            return None;
        }
        if let Some(fallback) = self.fallback.take() {
            // The on-bind fallback is a world-space sample of the attachment.
            let offset = std::array::from_fn(|axis| fallback[axis] - sample.position[axis]);
            if offset.iter().map(|value| value * value).sum::<f32>() < 96.0_f32.powi(2) {
                self.offset = Some(offset);
            }
        }
        if let Some(offset) = self.offset {
            for (coordinate, offset) in sample.position.iter_mut().zip(offset) {
                *coordinate += offset;
            }
            sample.attachment_sample = true;
        }
        Some(sample)
    }
}

#[derive(Default)]
pub(super) struct ParticleLinks(BTreeMap<u32, ActiveLink>);

impl ParticleLinks {
    #[cfg(test)]
    fn packet(&mut self, tick: i32, data: &[u8]) {
        let Ok(packet) = ParticleMessage::decode(data) else {
            return;
        };
        self.apply(tick, packet);
    }

    pub(super) fn apply(&mut self, tick: i32, packet: ParticleMessage) {
        match packet.kind {
            0 => {
                let Some(index) = packet.index else { return };
                self.0.remove(&index);
                let Some(create) = packet.create else { return };
                if create.resource == LIFE_DRAIN_RESOURCE {
                    self.0.insert(
                        index,
                        ActiveLink {
                            start_tick: tick,
                            resource: create.resource,
                            kind: LinkKind::LifeDrain,
                            owner: create
                                .owner
                                .filter(|&handle| entity_index(handle).is_some()),
                            endpoints: [const { None }; 2],
                            visible: true,
                            bright: false,
                        },
                    );
                }
            }
            5 => {
                if let Some((link, bind)) = packet
                    .index
                    .and_then(|index| self.0.get_mut(&index))
                    .zip(packet.bind)
                    && let Some(endpoint) = link.endpoints.get_mut(bind.point as usize)
                {
                    *endpoint = Binding::new(bind);
                }
            }
            7 | 9 => {
                if let Some(index) = packet.index {
                    self.0.remove(&index);
                }
            }
            8 => {
                if let Some(handle) = packet.destroy_involving.and_then(|event| event.handle) {
                    self.0
                        .retain(|_, link| !link.handles().any(|bound| bound == handle));
                }
            }
            11 => {
                if let Some((link, visibility)) = packet
                    .index
                    .and_then(|index| self.0.get_mut(&index))
                    .zip(packet.visibility)
                {
                    link.visible = visibility.draw;
                }
            }
            23 => {
                if let Some(event) = packet.destroy_named {
                    self.0.retain(|_, link| {
                        link.resource != event.resource || link.owner != event.owner
                    });
                }
            }
            27 => {
                if let Some((link, transform)) = packet
                    .index
                    .and_then(|index| self.0.get_mut(&index))
                    .zip(packet.transform)
                    && transform.point == 4
                    && let Some(value) = transform.position.and_then(|position| position.x)
                {
                    link.bright = value >= 0.5;
                }
            }
            _ => {}
        }
    }

    pub(super) fn entity_deleted(&mut self, deleted: i32) {
        self.0.retain(|_, link| {
            !link
                .handles()
                .any(|handle| entity_index(handle) == Some(deleted))
        });
    }

    pub(super) fn sample(
        &mut self,
        entities: &EntityContainer,
        world: WorldOrigin,
        pawn_slots: &HashMap<u32, u8>,
        visible: impl Fn(i32) -> bool,
    ) -> Vec<EffectLink> {
        self.sample_with(|handle| {
            let index = entity_index(handle)?;
            if !visible(index) {
                return None;
            }
            let entity = entities.get(&index)?;
            let slot = pawn_slots.get(&handle).copied();
            if entity.serializer_name_heq(PAWN) && slot.is_none() {
                return None;
            }
            Some((
                LinkEndpoint {
                    handle,
                    slot,
                    position: world.position(entity)?,
                    attachment_sample: false,
                },
                entity.serial(),
            ))
        })
    }

    fn sample_with(
        &mut self,
        resolve: impl Fn(u32) -> Option<(LinkEndpoint, u32)>,
    ) -> Vec<EffectLink> {
        self.0
            .iter_mut()
            .filter(|(_, link)| link.visible)
            .filter_map(|(&index, link)| {
                let [Some(source), Some(target)] = &mut link.endpoints else {
                    return None;
                };
                Some(EffectLink {
                    index,
                    start_tick: link.start_tick,
                    kind: link.kind,
                    bright: link.bright,
                    source: source.resolve(&resolve)?,
                    target: target.resolve(&resolve)?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_lifetimes_follow_commands_and_drop_recycled_entities() {
        let mut links = ParticleLinks::default();
        let send = |links: &mut ParticleLinks, tick, packet: ParticleMessage| {
            links.packet(tick, &packet.encode_to_vec());
        };
        let make = |links: &mut ParticleLinks, tick, target| {
            send(
                links,
                tick,
                ParticleMessage {
                    index: Some(12),
                    create: Some(Create {
                        resource: LIFE_DRAIN_RESOURCE,
                        owner: Some(85),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
            for (point, handle) in [(0, 85), (1, target)] {
                send(
                    links,
                    tick,
                    ParticleMessage {
                        kind: 5,
                        index: Some(12),
                        bind: Some(Bind {
                            point,
                            handle: Some(handle),
                            fallback: None,
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                );
            }
        };
        let at_serial = |links: &mut ParticleLinks, serial| {
            links.sample_with(|handle| {
                Some((
                    LinkEndpoint {
                        handle,
                        slot: None,
                        position: [1., 2., 3.],
                        attachment_sample: false,
                    },
                    serial,
                ))
            })
        };
        let state = |links: &mut ParticleLinks| at_serial(links, 1);
        for kind in [7, 9] {
            make(&mut links, kind, 3468);
            assert_eq!(state(&mut links)[0].start_tick, kind);
            send(
                &mut links,
                kind + 1,
                ParticleMessage {
                    kind,
                    index: Some(12),
                    ..Default::default()
                },
            );
            assert!(state(&mut links).is_empty());
        }
        make(&mut links, 15, 3468);
        links.entity_deleted(3468);
        assert!(state(&mut links).is_empty());
        let replacement = 3468 + (1 << 14);
        make(&mut links, 16, replacement);
        assert_eq!(state(&mut links)[0].target.handle, replacement);
        assert!(at_serial(&mut links, 2).is_empty());
        send(
            &mut links,
            17,
            ParticleMessage {
                index: Some(12),
                create: Some(Create {
                    resource: 128,
                    owner: None,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert!(state(&mut links).is_empty());
    }
}
