//! Opt-in receipts for commands encoded into the atlas, not GPU completions or
//! visible pixels. The tick is the extraction clock; a pose can be held by the
//! particle cadence. Separate casts sharing the same model are not distinguished.
use super::{ALL_SLOTS_MASK, AssetId, AtlasDrawRun, Mesh, NativeParticleEngine, SLOT_COUNT};
use crate::{
    diagnostics::model_cue::{GridModelOwners, ModelCueAudit, OwnerKey},
    particles::render::cue_audit_model,
};
use bevy::prelude::{Entity, World};
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering::Relaxed};

const MAX_LINES: usize = 1024;

#[derive(Default)]
pub(super) struct CueAudit {
    model: &'static str,
    tick: i32,
    parts: Vec<(AssetId<Mesh>, AtomicU16)>,
    particles: crate::diagnostics::particle_cue::ParticleAudit,
    models: ModelCueAudit,
    model_items: Vec<(usize, usize)>,
    reported: AtomicU16,
    lines: AtomicUsize,
}

impl CueAudit {
    pub(super) fn extract(
        &mut self,
        timeline: &crate::match_state::Timeline,
        engine: Option<&NativeParticleEngine>,
        main: &World,
    ) {
        let clock = timeline.clock;
        self.particles.extract(
            clock.floor() as i32,
            engine.filter(|e| e.batch_matches(timeline)),
        );
        self.models.extract(engine.and_then(|e| e.model_owner_frame(timeline)), main);
        let Some(model) = cue_audit_model() else {
            return;
        };
        self.model = model;
        self.reset(
            clock.floor() as i32,
            engine
                .into_iter()
                .flat_map(|e| e.cached_model_mesh_ids(model)),
        );
    }

    fn reset(&mut self, tick: i32, meshes: impl Iterator<Item = AssetId<Mesh>>) {
        if self.tick != tick {
            self.tick = tick;
            *self.reported.get_mut() = 0;
        }
        self.parts.clear();
        if *self.lines.get_mut() < MAX_LINES {
            self.parts.extend(meshes.map(|id| (id, AtomicU16::new(0))));
        }
    }

    pub(super) fn clear_models(&mut self) {
        self.models.clear();
        self.model_items.clear();
    }

    pub(super) fn model_key(&self) -> Option<OwnerKey> {
        self.models.key()
    }

    pub(super) fn note_model_item(&mut self, item: usize, entity: Entity, mesh: AssetId<Mesh>) {
        if let Some(owner) = self.models.ordinal(entity, mesh) {
            self.model_items.push((item, owner));
        }
    }

    pub(super) fn model_for_item(&self, item: usize) -> Option<usize> {
        let i = self.model_items.binary_search_by_key(&item, |pair| pair.0).ok()?;
        Some(self.model_items[i].1)
    }

    pub(super) fn draw_models(
        &self,
        slot: usize,
        run: &AtlasDrawRun,
        count: u32,
        prepared: &GridModelOwners,
        draw_indices: &[u32],
    ) {
        self.models.grid(prepared, draw_indices, run.first_draw, run.draw_count, run.mesh_id, count, slot);
    }

    pub(super) fn active(&self) -> Option<&Self> {
        (!self.parts.is_empty() || self.particles.active() || self.models.key().is_some())
            .then_some(self)
    }

    pub(super) fn draw(&self, slot: usize, run: &AtlasDrawRun, nonempty: bool, indices: u32) {
        if nonempty && run.draw_count == 1 && self.particles.active() {
            self.particles.grid(run.mesh_id, indices, slot);
        }
        if nonempty
            && run.draw_count > 0
            && slot < SLOT_COUNT
            && let Some((_, slots)) = self.parts.iter().find(|(id, _)| *id == run.mesh_id)
        {
            slots.fetch_or(1 << slot, Relaxed);
        }
    }

    pub(super) fn finish(&self, encoded: bool, effective_mask: u16) {
        self.particles.finish_grid(encoded, effective_mask);
        self.models.finish_grid(encoded, effective_mask);
        for (mesh, slots) in &self.parts {
            // Consume even on failure. A later successful post pass cannot
            // retroactively turn a skipped/failed frame into a receipt.
            let mask = slots.swap(0, Relaxed) & effective_mask & ALL_SLOTS_MASK;
            if !encoded || mask == 0 {
                continue;
            }
            // One matching mesh part is sufficient evidence per slot and tick.
            let fresh = mask & !self.reported.fetch_or(mask, Relaxed);
            if fresh != 0 && self.lines.fetch_add(1, Relaxed) < MAX_LINES {
                eprintln!(
                    "[DM_CUE_AUDIT] view=Grid tick={} slots=0x{fresh:03x} model={} mesh={mesh:?} encoded=1",
                    self.tick, self.model
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::CachedRenderPipelineId;

    fn run(id: u128, draw_count: u32) -> AtlasDrawRun {
        AtlasDrawRun {
            pipeline: CachedRenderPipelineId::INVALID,
            bg_idx: 0,
            mesh_id: AssetId::from(bevy::asset::uuid::Uuid::from_u128(id)),
            first_draw: 0,
            draw_count,
        }
    }

    #[test]
    fn only_nonempty_draws_for_matched_mesh_and_updated_slot_count() {
        let mut audit = CueAudit::default();
        let target = run(1, 2);
        assert!(audit.active().is_none());
        audit.reset(10, [target.mesh_id].into_iter());
        audit.draw(0, &run(2, 1), true, 6);
        audit.draw(1, &run(1, 0), true, 6);
        audit.draw(2, &target, false, 6);
        audit.draw(3, &target, true, 6);
        audit.draw(4, &target, true, 6);
        audit.draw(11, &target, true, 6);
        audit.finish(true, ALL_SLOTS_MASK & !(1 << 4));
        assert_eq!(audit.reported.load(Relaxed), (1 << 3) | (1 << 11));
        assert_eq!(audit.lines.load(Relaxed), 1);
    }

    #[test]
    fn skipped_and_failed_frames_do_not_carry_draws_or_consume_tick() {
        let mut audit = CueAudit::default();
        let target = run(1, 1);
        let other_part = run(2, 1);
        let meshes = [target.mesh_id, other_part.mesh_id];
        audit.reset(10, meshes.into_iter());
        audit.draw(0, &target, true, 6);
        audit.finish(false, ALL_SLOTS_MASK);
        audit.finish(true, ALL_SLOTS_MASK);
        assert_eq!(audit.lines.load(Relaxed), 0);
        audit.draw(1, &target, true, 6);
        audit.reset(10, meshes.into_iter());
        audit.finish(true, ALL_SLOTS_MASK);
        assert_eq!(audit.reported.load(Relaxed), 0);
        for tick in [10, 10, 11] {
            audit.reset(tick, meshes.into_iter());
            audit.draw(0, &target, true, 6);
            audit.draw(0, &other_part, true, 6);
            audit.finish(true, ALL_SLOTS_MASK);
        }
        assert_eq!(audit.lines.load(Relaxed), 2);
        *audit.lines.get_mut() = MAX_LINES;
        audit.reset(12, meshes.into_iter());
        assert!(audit.active().is_none());
    }
}
