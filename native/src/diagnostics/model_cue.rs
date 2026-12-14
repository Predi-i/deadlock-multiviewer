//! Model command receipts; neither GPU completion nor pixel visibility.
use crate::{
    SLOT_COUNT,
    match_state::ParticleStamp,
    particles::render::{ModelOwnerFrame, ModelOwnerPart, NativeParticleModel},
};
use bevy::prelude::*;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering::Relaxed};

const MAX_LINES: usize = 32768;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnerKey {
    extract: u64,
    rebuild: u64,
    stamp: ParticleStamp,
    tick: i32,
}

#[derive(Default)]
pub(crate) struct ModelCueAudit {
    next_extract: u64,
    key: Option<OwnerKey>,
    parts: Vec<ActivePart>,
    lines: AtomicUsize,
}

struct ActivePart {
    part: ModelOwnerPart,
    slots: AtomicU16,
}

/// Sparse prepared instance -> extracted part ordinal, local to the same Grid
/// preparation that wrote the indexed command indirection array.
#[derive(Default)]
pub(crate) struct GridModelOwners {
    key: Option<OwnerKey>,
    ready: bool,
    instances: Vec<(u32, usize)>,
}

impl GridModelOwners {
    pub(crate) fn begin(&mut self, key: Option<OwnerKey>) {
        self.key = key;
        self.ready = false;
        self.instances.clear();
    }

    pub(crate) fn record(&mut self, prepared_instance: u32, owner: usize) {
        if self.key.is_some() {
            debug_assert!(
                self.instances
                    .last()
                    .is_none_or(|(last, _)| *last < prepared_instance)
            );
            self.instances.push((prepared_instance, owner));
        }
    }

    pub(crate) fn finish_prepare(&mut self) {
        self.ready = self.key.is_some();
    }

    fn ordinal(&self, prepared_instance: u32) -> Option<usize> {
        let i = self
            .instances
            .binary_search_by_key(&prepared_instance, |entry| entry.0)
            .ok()?;
        Some(self.instances[i].1)
    }
}

impl ModelCueAudit {
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.parts.clear();
    }

    pub(crate) fn extract(&mut self, frame: Option<ModelOwnerFrame<'_>>, main: &World) {
        self.clear();
        let Some(frame) = frame.filter(|_| *self.lines.get_mut() <= MAX_LINES) else {
            return;
        };
        self.parts.extend(
            frame
                .parts
                .iter()
                .copied()
                .filter(|part| {
                    let entity = part.main_entity;
                    main.get::<NativeParticleModel>(entity).is_some()
                        && main
                            .get::<Mesh3d>(entity)
                            .is_some_and(|mesh| mesh.0.id() == part.mesh)
                        && main
                            .get::<InheritedVisibility>(entity)
                            .is_some_and(|v| v.get())
                        && main
                            .get::<Visibility>(entity)
                            .is_some_and(|v| *v != Visibility::Hidden)
                })
                .map(|part| ActivePart {
                    part,
                    slots: AtomicU16::new(0),
                }),
        );
        self.parts
            .sort_unstable_by_key(|part| part.part.main_entity.to_bits());
        if self.parts.is_empty()
            || self
                .parts
                .windows(2)
                .any(|p| p[0].part.main_entity == p[1].part.main_entity)
        {
            self.parts.clear();
            return;
        }
        self.next_extract = self.next_extract.wrapping_add(1);
        self.key = Some(OwnerKey {
            extract: self.next_extract,
            rebuild: frame.completed_rebuild,
            stamp: frame.stamp,
            tick: frame.pose_tick,
        });
    }

    pub(crate) fn key(&self) -> Option<OwnerKey> {
        self.key
    }

    pub(crate) fn ordinal(&self, entity: Entity, mesh: AssetId<Mesh>) -> Option<usize> {
        let i = self
            .parts
            .binary_search_by_key(&entity.to_bits(), |part| part.part.main_entity.to_bits())
            .ok()?;
        (self.parts[i].part.mesh == mesh).then_some(i)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn grid(
        &self,
        prepared: &GridModelOwners,
        draw_indices: &[u32],
        first: u32,
        draws: u32,
        mesh: AssetId<Mesh>,
        count: u32,
        slot: usize,
    ) {
        if !prepared.ready || self.key != prepared.key || slot >= SLOT_COUNT || count == 0 {
            return;
        }
        let Some(end) = first.checked_add(draws) else {
            return;
        };
        let Some(instances) = draw_indices.get(first as usize..end as usize) else {
            return;
        };
        for instance in instances {
            if let Some(i) = prepared.ordinal(*instance)
                && let Some(part) = self.parts.get(i)
                && part.part.mesh == mesh
                && part.part.index_count == count
            {
                part.slots.fetch_or(1 << slot, Relaxed);
            }
        }
    }

    pub(crate) fn finish_grid(&self, encoded: bool, effective_mask: u16) {
        let Some(key) = self.key else {
            return;
        };
        for part in &self.parts {
            let slots = part.slots.swap(0, Relaxed) & effective_mask;
            if encoded && slots != 0 {
                self.emit("Grid", key, part, slots);
            }
        }
    }

    pub(crate) fn focus(&self, entity: Entity, mesh: AssetId<Mesh>, count: u32, slots: u16) {
        if let Some(key) = self.key
            && slots.count_ones() == 1
            && slots < 1u16 << SLOT_COUNT
            && let Some(i) = self.ordinal(entity, mesh)
        {
            let part = &self.parts[i];
            if count > 0
                && part.part.index_count == count
                && part.slots.fetch_or(slots, Relaxed) & slots == 0
            {
                self.emit("Focus", key, part, slots);
            }
        }
    }

    fn emit(&self, view: &str, key: OwnerKey, record: &ActivePart, slots: u16) {
        let n = self.lines.fetch_add(1, Relaxed);
        if n > MAX_LINES {
            return;
        }
        let run = super::particle_cue::run_id();
        if n == MAX_LINES {
            eprintln!("[DM_MODEL_OWNER_AUDIT] run={run} view={view} truncated=1");
            return;
        }
        let part = record.part;
        let owner = part.origin;
        eprintln!(
            "[DM_MODEL_OWNER_AUDIT] run={run} view={view} seq={} rebuild={} source={:?} epoch={} latch={} tick={} slots=0x{slots:03x} instance={} resource={:016x} subsystem={} renderer={} particle={} entity={} indices={} encoded=1",
            key.extract,
            key.rebuild,
            key.stamp.source,
            key.stamp.epoch,
            key.stamp.latch,
            key.tick,
            owner.instance,
            owner.resource,
            owner.subsystem,
            owner.renderer,
            owner.particle,
            part.main_entity.to_bits(),
            part.index_count
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{match_state::Source, particles::render::ModelOrigin};

    #[test]
    fn model_receipts_reject_stale_preparation_and_unrelated_same_asset() {
        let mut world = World::new();
        let handle = Handle::<Mesh>::default();
        let mesh = handle.id();
        let a = world
            .spawn((
                NativeParticleModel,
                Mesh3d(handle.clone()),
                InheritedVisibility::VISIBLE,
                Visibility::Visible,
            ))
            .id();
        let b = world
            .spawn((
                NativeParticleModel,
                Mesh3d(handle.clone()),
                InheritedVisibility::VISIBLE,
                Visibility::Visible,
            ))
            .id();
        let hidden = world
            .spawn((
                NativeParticleModel,
                Mesh3d(handle.clone()),
                InheritedVisibility::VISIBLE,
                Visibility::Hidden,
            ))
            .id();
        let unavailable = world
            .spawn((
                NativeParticleModel,
                InheritedVisibility::VISIBLE,
                Visibility::Visible,
            ))
            .id();
        let unowned = world
            .spawn((
                Mesh3d(handle),
                InheritedVisibility::VISIBLE,
                Visibility::Visible,
            ))
            .id();
        let part = ModelOwnerPart {
            origin: ModelOrigin {
                instance: 1,
                resource: 2,
                subsystem: 3,
                renderer: 4,
                particle: 5,
            },
            main_entity: a,
            mesh,
            index_count: 3,
        };
        let stamp = ParticleStamp {
            epoch: 2,
            latch: 4,
            source: Source::Demo,
        };
        let mut audit = ModelCueAudit::default();
        let initial = [
            part,
            ModelOwnerPart {
                main_entity: hidden,
                ..part
            },
            ModelOwnerPart {
                main_entity: unavailable,
                ..part
            },
        ];
        audit.extract(
            Some(ModelOwnerFrame {
                stamp,
                pose_tick: 10,
                completed_rebuild: 1,
                parts: &initial,
            }),
            &world,
        );
        assert!(audit.ordinal(hidden, mesh).is_none());
        assert!(audit.ordinal(unavailable, mesh).is_none());
        let next = ModelOwnerPart {
            main_entity: b,
            origin: ModelOrigin {
                instance: 6,
                ..part.origin
            },
            ..part
        };
        let mut prepared = GridModelOwners::default();
        prepared.begin(audit.key());
        prepared.record(1, audit.ordinal(a, mesh).unwrap());
        prepared.finish_prepare();
        audit.extract(
            Some(ModelOwnerFrame {
                stamp,
                pose_tick: 10,
                completed_rebuild: 2,
                parts: &[next],
            }),
            &world,
        );
        audit.grid(&prepared, &[1], 0, 1, mesh, 3, 0);
        audit.finish_grid(true, 1);
        for entity in [a, unowned, hidden, unavailable] {
            audit.focus(entity, mesh, 3, 1);
        }
        audit.focus(b, AssetId::invalid(), 3, 1);
        audit.focus(b, mesh, 6, 1);
        audit.focus(b, mesh, 3, 3);
        assert_eq!(audit.lines.load(Relaxed), 0);

        prepared.begin(audit.key());
        prepared.record(1, audit.ordinal(b, mesh).unwrap());
        let draws = [1, 0, 0, 0, 1]; // offsets 0–2 belong to another list; 0 unowned.
        audit.grid(&prepared, &draws, 3, 2, mesh, 3, 5);
        audit.finish_grid(true, 1 << 5);
        assert_eq!(audit.lines.load(Relaxed), 0);
        prepared.finish_prepare();
        audit.grid(&prepared, &draws, 3, 1, mesh, 3, 5);
        audit.grid(&prepared, &draws, u32::MAX, 2, mesh, 3, 5);
        audit.finish_grid(true, 1 << 5);
        assert_eq!(audit.lines.load(Relaxed), 0);
        audit.grid(&prepared, &draws, 3, 2, mesh, 3, 5);
        audit.finish_grid(false, 1 << 5);
        audit.finish_grid(true, 1 << 5);
        audit.grid(&prepared, &draws, 3, 2, mesh, 3, 5);
        audit.finish_grid(true, 1 << 4);
        assert_eq!(audit.lines.load(Relaxed), 0);
        audit.grid(&prepared, &draws, 3, 2, mesh, 3, 5);
        audit.finish_grid(true, 1 << 5);
        audit.focus(b, mesh, 3, 1);
        audit.focus(b, mesh, 3, 1);
        assert_eq!(audit.lines.load(Relaxed), 2);
    }
}
