//! Optional evidence for sprite and ribbon geometry. A receipt means one
//! indexed command covered a contiguous, fresh CPU batch. It cannot certify
//! GPU completion, buffer contents, final depth visibility or pixel parity.
use crate::{
    SLOT_COUNT,
    particles::{
        NativeParticleEngine,
        render::{ParticleDrawSpan, cue_audit_particles},
    },
};
use bevy::prelude::*;
use std::collections::HashMap;
use std::sync::{OnceLock, atomic::{AtomicU16, AtomicUsize, Ordering::Relaxed}};

const MAX_LINES: usize = 32768;

pub(super) fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| {
        std::env::var("DM_CUE_AUDIT_RUN")
            .ok()
            .filter(|s| {
                (8..=64).contains(&s.len())
                    && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            })
            .unwrap_or_else(|| "unset".to_owned())
    })
}

#[derive(Default)]
pub(crate) struct ParticleAudit {
    batches: HashMap<AssetId<Mesh>, Batch>,
    lines: AtomicUsize,
    tick: i32,
    seq: u64,
}

struct Batch {
    spans: Vec<ParticleDrawSpan>,
    count: u32,
    ordinal: usize,
    slots: AtomicU16,
}

impl ParticleAudit {
    pub(crate) fn extract(&mut self, tick: i32, engine: Option<&NativeParticleEngine>) {
        if cue_audit_particles() {
            self.reset(
                tick,
                engine.into_iter().flat_map(|engine| engine.batch_draws()),
            );
        }
    }

    fn reset<'a>(
        &mut self,
        tick: i32,
        batches: impl Iterator<Item = (AssetId<Mesh>, &'a [ParticleDrawSpan])>,
    ) {
        self.tick = tick;
        self.seq = self.seq.wrapping_add(1);
        self.batches.clear();
        if *self.lines.get_mut() > MAX_LINES {
            return;
        }
        for (ordinal, (mesh, spans)) in batches.enumerate() {
            let count = spans.iter().try_fold(0_u32, |end, span| {
                // Only quad-backed sprite, ribbon and cable batches reach this
                // recorder; a partial primitive cannot witness an instance.
                if span.first_index != end
                    || span.index_count == 0
                    || !span.index_count.is_multiple_of(6)
                    || span.pose_tick != tick
                {
                    return None;
                }
                end.checked_add(span.index_count)
            });
            if let Some(count) = count.filter(|n| *n > 0) {
                self.batches.insert(
                    mesh,
                    Batch {
                        spans: spans.to_vec(),
                        count,
                        ordinal,
                        slots: AtomicU16::new(0),
                    },
                );
            }
        }
    }

    pub(crate) fn active(&self) -> bool {
        !self.batches.is_empty()
    }

    fn emit(&self, view: &str, slots: u16, batch: &Batch) {
        let run = run_id();
        for span in &batch.spans {
            let n = self.lines.fetch_add(1, Relaxed);
            if n == MAX_LINES {
                eprintln!("[DM_PARTICLE_AUDIT] run={run} view={view} truncated=1");
            }
            if n >= MAX_LINES {
                return;
            }
            eprintln!(
                "[DM_PARTICLE_AUDIT] run={run} view={view} seq={} batch={} tick={} slots=0x{slots:03x} instance={} resource={:016x} subsystem={} renderer={} pose_tick={} first={} count={} batch_total={} encoded=1",
                self.seq,
                batch.ordinal,
                self.tick,
                span.instance,
                span.resource,
                span.subsystem,
                span.renderer,
                span.pose_tick,
                span.first_index,
                span.index_count,
                batch.count,
            );
        }
    }

    pub(crate) fn grid(&self, mesh: AssetId<Mesh>, count: u32, slot: usize) {
        if slot < SLOT_COUNT
            && let Some(batch) = self.batches.get(&mesh)
            && batch.count == count
        {
            batch.slots.fetch_or(1 << slot, Relaxed);
        }
    }

    pub(crate) fn finish_grid(&self, encoded: bool, effective_mask: u16) {
        for batch in self.batches.values() {
            let slots = batch.slots.swap(0, Relaxed) & effective_mask;
            if encoded && slots != 0 {
                self.emit("Grid", slots, batch);
            }
        }
    }

    pub(crate) fn focus(&self, mesh: AssetId<Mesh>, count: u32, slots: u16) {
        if slots.count_ones() == 1
            && slots < 1 << SLOT_COUNT
            && let Some(batch) = self.batches.get(&mesh)
            && batch.count == count
        {
            self.emit("Focus", slots, batch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(instance: u64, first_index: u32) -> ParticleDrawSpan {
        ParticleDrawSpan {
            instance,
            resource: 77,
            renderer: 0,
            subsystem: 0,
            pose_tick: 10,
            first_index,
            index_count: 6,
        }
    }

    #[test]
    fn both_views_only_count_exact_fresh_ranges_and_live_slots() {
        let mut a = ParticleAudit::default();
        let mesh = AssetId::default();
        let spans = [span(1, 0), span(2, 6)];
        a.reset(10, [(mesh, spans.as_slice())].into_iter());
        a.grid(mesh, 12, 0);
        a.finish_grid(false, 1);
        a.finish_grid(true, 1);
        a.grid(AssetId::invalid(), 12, 0);
        a.grid(mesh, 6, 0);
        a.grid(mesh, 12, 5);
        a.grid(mesh, 12, 12);
        a.finish_grid(true, 1);
        a.focus(mesh, 0, 1);
        a.focus(mesh, 12, 3);
        a.focus(mesh, 12, 0x1000);
        a.focus(mesh, 18, 1);
        assert_eq!(a.lines.load(Relaxed), 0);
        a.grid(mesh, 12, 11);
        a.finish_grid(true, 1 << 11);
        a.focus(mesh, 12, 1);
        assert_eq!(a.lines.load(Relaxed), 4);
        a.reset(11, [(mesh, spans.as_slice())].into_iter());
        assert!(!a.active());
        a.reset(10, std::iter::empty());
        assert!(!a.active());
    }

    #[test]
    fn contiguous_spans_splitting_one_quad_do_not_attest_any_instance() {
        let mut a = ParticleAudit::default();
        for split in 1..6 {
            let spans = [
                ParticleDrawSpan { index_count: split, ..span(1, 0) },
                ParticleDrawSpan { index_count: 6 - split, ..span(2, split) },
            ];
            a.reset(10, [(AssetId::default(), spans.as_slice())].into_iter());
            assert!(!a.active(), "split at {split} must not produce evidence");
        }
    }

    #[test]
    fn partial_overlap_overflow_and_empty_batches_are_never_receipts() {
        let mut a = ParticleAudit::default();
        for other in [
            span(2, 0),
            span(2, 7),
            ParticleDrawSpan {
                index_count: 0,
                ..span(2, 6)
            },
            ParticleDrawSpan {
                index_count: u32::MAX,
                ..span(2, 6)
            },
            ParticleDrawSpan {
                pose_tick: 9,
                ..span(2, 6)
            },
        ] {
            let spans = [span(1, 0), other];
            a.reset(10, [(AssetId::default(), spans.as_slice())].into_iter());
            assert!(!a.active());
        }
    }
}
