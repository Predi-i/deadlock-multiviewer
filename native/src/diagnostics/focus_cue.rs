//! Opt-in command receipts, not proof of GPU completion, pixels, or a particular cast.
use crate::{
    cameras::Preview,
    director::Director,
    particles::{NativeParticleEngine, render::cue_audit_model},
};
use bevy::{
    core_pipeline::core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
    ecs::system::{SystemParamItem, lifetimeless::SRes},
    pbr::{DrawMaterial, RenderMeshInstances},
    prelude::*,
    render::{
        Extract, ExtractSchedule, MainWorld, RenderApp,
        mesh::{RenderMesh, RenderMeshBufferInfo},
        render_asset::RenderAssets,
        render_phase::{
            CachedRenderPipelinePhaseItem, DrawFunctions, PhaseItem, PhaseItemExtraIndex,
            RenderCommand, RenderCommandResult, RenderCommandState, TrackedRenderPass,
        },
        sync_world::RenderEntity,
    },
};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Resource, Default)]
struct FocusAudit {
    model: &'static str,
    view: Option<Entity>,
    slots: u16,
    tick: i32,
    parts: Vec<AssetId<Mesh>>,
    particles: super::particle_cue::ParticleAudit,
    models: super::model_cue::ModelCueAudit,
    lines: AtomicU32,
}

impl FocusAudit {
    fn targets(&self, view: Entity, mesh: AssetId<Mesh>) -> bool {
        self.view == Some(view) && self.parts.contains(&mesh)
    }
}

pub(super) fn register(app: &mut App) {
    let model = cue_audit_model().unwrap_or_default();
    if model.is_empty() && !crate::particles::render::cue_audit_particles() {
        return;
    }
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render
        .insert_resource(FocusAudit { model, ..default() })
        .add_systems(ExtractSchedule, extract);
    let world = render.world_mut();
    instrument::<Opaque3d>(world);
    instrument::<AlphaMask3d>(world);
    instrument::<Transparent3d>(world);
}

fn extract(
    mut audit: ResMut<FocusAudit>,
    director: Extract<Res<Director>>,
    engine: Extract<Res<NativeParticleEngine>>,
    cameras: Extract<Query<(&Preview, &Camera, &RenderEntity)>>,
    main: Res<MainWorld>,
) {
    let audit = &mut *audit;
    audit.parts.clear();
    audit.models.clear();
    audit.view = cameras.iter().find_map(|(preview, camera, entity)| {
        (director.focus && preview.slot.is_none() && camera.is_active).then_some(entity.id())
    });
    if audit.view.is_some() {
        audit.slots = 1 << director.selected;
        audit.tick = director.timeline.clock.floor() as i32;
        audit.particles.extract(
            audit.tick,
            engine.batch_matches(&director.timeline).then_some(&engine),
        );
        audit.models.extract(engine.model_owner_frame(&director.timeline), &main);
        if !audit.model.is_empty() {
            audit
                .parts
                .extend(engine.cached_model_mesh_ids(audit.model));
        }
    } else {
        audit.particles.extract(0, None);
    }
}

// Bevy resolves DrawMaterial's ID when preparing materials. Append a command to
// the tuple: an earlier Skip (including DrawMesh) short-circuits it, whereas the
// outer Draw::draw returns Ok even for Skip. No changes to bins or batching.
fn instrument<P: CachedRenderPipelinePhaseItem>(world: &mut World) {
    let command = RenderCommandState::<P, (DrawMaterial, RecordHit)>::new(world);
    world
        .resource::<DrawFunctions<P>>()
        .write()
        .add_with::<DrawMaterial, _>(command);
}

struct RecordHit;

impl<P: PhaseItem> RenderCommand<P> for RecordHit {
    type Param = (
        SRes<FocusAudit>,
        SRes<RenderMeshInstances>,
        SRes<RenderAssets<RenderMesh>>,
    );
    type ViewQuery = Entity;
    type ItemQuery = ();

    fn render<'w>(
        item: &P,
        view: Entity,
        _: Option<()>,
        (audit, instances, meshes): SystemParamItem<'w, '_, Self::Param>,
        _: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        if audit.view == Some(view)
            && (!audit.parts.is_empty() || audit.particles.active() || audit.models.key().is_some())
            && let Some(mesh) = instances.mesh_asset_id(item.main_entity())
            && let Some(gpu) = meshes.get(mesh)
            && let Some(count) =
                direct_indices(&gpu.buffer_info, item.extra_index(), item.batch_range())
        {
            if item.batch_range().len() == 1 {
                if audit.particles.active() {
                    audit.particles.focus(mesh, count, audit.slots);
                }
                audit.models.focus(item.main_entity().id(), mesh, count, audit.slots);
            }
            if !audit.targets(view, mesh) || audit.lines.fetch_add(1, Ordering::Relaxed) >= 1024 {
                return RenderCommandResult::Success;
            }
            eprintln!(
                "[DM_CUE_AUDIT] view=Focus tick={} slots=0x{:03x} model={} mesh={mesh:?} encoded=1 indices={count} instances={}",
                audit.tick,
                audit.slots,
                audit.model,
                item.batch_range().len()
            );
        }
        RenderCommandResult::Success
    }
}

// Focus uses NoIndirectDrawing. An indirect batch cannot prove that the
// representative entity's mesh was drawn, so do not count one.
fn direct_indices(
    info: &RenderMeshBufferInfo,
    extra: PhaseItemExtraIndex,
    batch: &std::ops::Range<u32>,
) -> Option<u32> {
    let RenderMeshBufferInfo::Indexed { count, .. } = info else {
        return None;
    };
    (*count > 0
        && !batch.is_empty()
        && matches!(
            extra,
            PhaseItemExtraIndex::None | PhaseItemExtraIndex::DynamicOffset(_)
        ))
    .then_some(*count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::IndexFormat;

    #[test]
    fn only_active_focus_camera_and_exact_model_part_match() {
        let view = Entity::from_raw_u32(1).unwrap();
        let other = Entity::from_raw_u32(2).unwrap();
        let mesh = AssetId::default();
        let mut audit = FocusAudit {
            view: Some(view),
            parts: vec![mesh],
            ..default()
        };
        assert!(audit.targets(view, mesh));
        assert!(!audit.targets(other, mesh));
        assert!(!audit.targets(view, AssetId::invalid()));
        audit.view = None;
        assert!(!audit.targets(view, mesh));
    }

    #[test]
    fn only_nonempty_direct_indexed_batches_count() {
        use PhaseItemExtraIndex::{DynamicOffset, IndirectParametersIndex, None as Direct};
        let indexed = |count| RenderMeshBufferInfo::Indexed {
            count,
            index_format: IndexFormat::Uint32,
        };
        let indirect = IndirectParametersIndex {
            range: 0..1,
            batch_set_index: None,
        };
        assert_eq!(direct_indices(&indexed(6), Direct, &(4..7)), Some(6));
        assert_eq!(
            direct_indices(&indexed(6), DynamicOffset(32), &(0..1)),
            Some(6)
        );
        assert_eq!(direct_indices(&indexed(6), indirect, &(0..1)), None);
        assert_eq!(direct_indices(&indexed(6), Direct, &(1..1)), None);
        assert_eq!(direct_indices(&indexed(0), Direct, &(0..1)), None);
        assert_eq!(
            direct_indices(&RenderMeshBufferInfo::NonIndexed, Direct, &(0..1)),
            None
        );
    }
}
