//! Opt-in provenance for model parts after a successful main-world allocation.
//! This is an ownership snapshot, not evidence that a view drew any part.
use super::{MAX_MODEL_ENTITIES, ParticleStamp};
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModelOrigin {
    pub(crate) instance: u64,
    pub(crate) resource: u64,
    pub(crate) subsystem: u32,
    pub(crate) renderer: u32,
    pub(crate) particle: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModelOwnerPart {
    pub(crate) origin: ModelOrigin,
    pub(crate) main_entity: Entity,
    pub(crate) mesh: AssetId<Mesh>,
    pub(crate) index_count: u32,
}

pub(crate) struct ModelOwnerFrame<'a> {
    pub(crate) stamp: ParticleStamp,
    pub(crate) pose_tick: i32,
    pub(crate) completed_rebuild: u64,
    pub(crate) parts: &'a [ModelOwnerPart],
}

#[derive(Default)]
pub(super) struct ModelAudit {
    /// Sparse pending model ordinals: standalone replicated models never appear
    /// here, and a load failure or empty part cannot move a later cast's owner.
    pending: Vec<(usize, ModelOrigin)>,
    parts: Vec<ModelOwnerPart>,
    complete: Option<(ParticleStamp, i32)>,
    completed_rebuild: u64,
}

impl ModelAudit {
    pub(super) fn begin(&mut self) {
        self.complete = None;
        self.pending.clear();
        self.parts.clear();
    }

    pub(super) fn queue(&mut self, ordinal: usize, origin: ModelOrigin) {
        debug_assert!(self.pending.last().is_none_or(|(last, _)| *last < ordinal));
        if self.pending.len() < MAX_MODEL_ENTITIES {
            self.pending.push((ordinal, origin));
        }
    }

    pub(super) fn queued_owner(&self, ordinal: usize) -> Option<ModelOrigin> {
        let i = self.pending.binary_search_by_key(&ordinal, |p| p.0).ok()?;
        Some(self.pending[i].1)
    }

    pub(super) fn installed(&mut self, part: ModelOwnerPart) {
        if self.parts.len() < MAX_MODEL_ENTITIES
            && part.index_count > 0
            && part.index_count.is_multiple_of(3)
        {
            self.parts.push(part);
        }
    }

    pub(super) fn publish(&mut self, stamp: ParticleStamp, tick: i32) {
        self.completed_rebuild = self.completed_rebuild.wrapping_add(1);
        self.complete = Some((stamp, tick));
    }

    pub(super) fn frame(&self, stamp: ParticleStamp, tick: i32) -> Option<ModelOwnerFrame<'_>> {
        (self.complete == Some((stamp, tick)) && !self.parts.is_empty()).then_some(
            ModelOwnerFrame {
                stamp,
                pose_tick: tick,
                completed_rebuild: self.completed_rebuild,
                parts: &self.parts,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::match_state::Source;

    #[test]
    fn model_ownership_matches_only_completed_current_pool_assignment() {
        let live = ModelOrigin {
            instance: 1,
            resource: 2,
            subsystem: 3,
            renderer: 4,
            particle: 5,
        };
        let other = ModelOrigin {
            instance: 6,
            ..live
        };
        let stamp = ParticleStamp {
            epoch: 2,
            latch: 4,
            source: Source::Demo,
        };
        let relatch = ParticleStamp { latch: 5, ..stamp };
        let cut = ParticleStamp {
            epoch: 3,
            source: Source::Live,
            ..relatch
        };
        let entity = Entity::from_raw_u32(19).unwrap();
        let mesh = AssetId::default();
        let mut audit = ModelAudit::default();
        audit.begin();
        audit.queue(1, live);
        audit.queue(3, other);
        assert!(audit.queued_owner(0).is_none(), "direct replica is unowned");
        assert!(audit.queued_owner(2).is_none(), "no ordinal borrowing");
        let first = ModelOwnerPart {
            origin: audit.queued_owner(1).unwrap(),
            main_entity: entity,
            mesh,
            index_count: 3,
        };
        audit.installed(first);
        audit.installed(ModelOwnerPart {
            index_count: 0,
            ..first
        });
        assert!(audit.frame(stamp, 10).is_none(), "flush incomplete");
        audit.publish(stamp, 10);
        let frame = audit.frame(stamp, 10).unwrap();
        let old_seq = frame.completed_rebuild;
        assert_eq!(frame.parts, [first]);
        assert!(audit.frame(relatch, 10).is_none());
        assert!(audit.frame(cut, 10).is_none());
        assert!(audit.frame(stamp, 11).is_none());

        // A pool Entity and mesh can stay identical while the true owner
        // changes, including in an async rebuild under the very same stamp.
        audit.begin();
        assert!(
            audit.frame(stamp, 10).is_none(),
            "old frame was invalidated"
        );
        let next = ModelOwnerPart {
            origin: other,
            ..first
        };
        audit.installed(next);
        audit.publish(stamp, 10);
        let frame = audit.frame(stamp, 10).unwrap();
        assert_ne!(frame.completed_rebuild, old_seq);
        assert_eq!(frame.parts, [next]);
    }
}
