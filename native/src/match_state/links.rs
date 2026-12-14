use bevy::prelude::*;

use super::Timeline;
use crate::spatial::world;

#[derive(Clone, Copy, Debug)]
pub(crate) struct LinkEndpoint {
    pub(crate) handle: u32,
    pub(crate) slot: Option<u8>,
    pub(crate) position: [f32; 3],
    pub(crate) attachment_sample: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EffectLink {
    pub(crate) index: u32,
    pub(crate) start_tick: i32,
    pub(crate) id: u64,
    pub(crate) resource: u64,
    pub(crate) source: LinkEndpoint,
    pub(crate) target: LinkEndpoint,
}

impl Timeline {
    pub(crate) fn effect_links(&self) -> impl Iterator<Item = (EffectLink, [Vec3; 2])> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick);
        let blend = self.blend();
        self.links.iter().map(move |&link| {
            let next_link = next.and_then(|frame| {
                // Particle snapshots are sorted by network particle index.
                let index = frame
                    .links
                    .binary_search_by_key(&link.index, |other| other.index)
                    .ok()?;
                let other = &frame.links[index];
                (other.id == link.id && other.resource == link.resource).then_some(other)
            });
            let sample = |from: LinkEndpoint, to: Option<LinkEndpoint>| {
                let position = world(from.position);
                to.filter(|to| from.handle == to.handle)
                    .map_or(position, |to| position.lerp(world(to.position), blend))
            };
            (
                link,
                [
                    sample(link.source, next_link.map(|link| link.source)),
                    sample(link.target, next_link.map(|link| link.target)),
                ],
            )
        })
    }
}
