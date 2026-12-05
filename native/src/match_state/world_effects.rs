use crate::spatial::world;
use bevy::prelude::*;

use super::Timeline;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldEffectKind {
    EssenceBomb,
    Warning,
    Explosion,
    Residue,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldEffect {
    pub(crate) index: u32,
    pub(crate) kind: WorldEffectKind,
    pub(crate) start_tick: i32,
    pub(crate) position: [f32; 3],
    pub(crate) radius: f32,
}

impl Timeline {
    pub(crate) fn world_effects(&self) -> impl Iterator<Item = (WorldEffect, Vec3)> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick);
        let blend = self.blend();
        self.world_effects.iter().map(move |&effect| {
            let position = world(effect.position);
            let next_position = (effect.kind == WorldEffectKind::EssenceBomb)
                .then(|| {
                    next?.world_effects.iter().find(|other| {
                        other.kind == effect.kind
                            && other.index == effect.index
                            && other.start_tick == effect.start_tick
                    })
                })
                .flatten()
                .map_or(position, |other| world(other.position));
            (effect, position.lerp(next_position, blend))
        })
    }
}
