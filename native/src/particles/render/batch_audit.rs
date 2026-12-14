//! Optional index provenance for geometry shared by multiple particle systems.
//! The renderer never selects a graph, material or camera using this metadata.
use super::*;

pub(crate) fn cue_audit_particles() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("DM_CUE_AUDIT_PARTICLES").as_deref() == Ok("1"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParticleDrawSpan {
    /// Simulation lifetime ID, not the recyclable network particle index.
    pub(crate) instance: u64,
    pub(crate) resource: u64,
    /// Ordinals in the flattened simulation and its compiled renderer list.
    pub(crate) subsystem: u32,
    pub(crate) renderer: u32,
    pub(crate) pose_tick: i32,
    pub(crate) first_index: u32,
    pub(crate) index_count: u32,
}

#[derive(Default)]
pub(super) struct BatchAudit {
    sprites: Vec<ParticleDrawSpan>,
    ribbons: Vec<ParticleDrawSpan>,
    meshes: HashMap<AssetId<Mesh>, Vec<ParticleDrawSpan>>,
    pub(super) models: model_owners::ModelAudit,
}

impl BatchAudit {
    pub(super) fn for_particle_flag(enabled: bool) -> Option<Box<Self>> {
        // The separate DM_CUE_AUDIT_MODEL path lookup is intentionally not an
        // ownership opt-in, and never constructs this recorder.
        enabled.then(Box::default)
    }

    pub(super) fn begin(&mut self) {
        self.models.begin();
        self.sprites.clear();
        self.ribbons.clear();
        self.meshes.clear();
    }

    /// Attribute just the items appended since the previous renderer.
    pub(super) fn queued(&mut self, source: ParticleDrawSpan, sprites: usize, ribbons: usize) {
        self.sprites.resize(sprites, source);
        self.ribbons.resize(ribbons, source);
    }

    /// A rejected segment consumes a queue entry but owns no indices. Merge
    /// adjacent ranges only when they have exactly the same provenance.
    pub(super) fn emitted(&mut self, slot: &BatchSlot, ribbon: bool, ordinal: usize, first: usize) {
        let source = if ribbon {
            self.ribbons[ordinal]
        } else {
            self.sprites[ordinal]
        };
        self.attribute(slot, source, first);
    }

    pub(super) fn attribute(&mut self, slot: &BatchSlot, source: ParticleDrawSpan, first: usize) {
        let end = slot.geo.indices.len();
        if end <= first {
            return;
        }
        let spans = self.meshes.entry(slot.mesh.id()).or_default();
        if let Some(last) = spans.last_mut()
            && last.first_index + last.index_count == first as u32
            && *last
                == (ParticleDrawSpan {
                    first_index: last.first_index,
                    index_count: last.index_count,
                    ..source
                })
        {
            last.index_count += (end - first) as u32;
        } else {
            spans.push(ParticleDrawSpan {
                first_index: first as u32,
                index_count: (end - first) as u32,
                ..source
            });
        }
    }

    pub(super) fn discard(&mut self, id: AssetId<Mesh>) {
        self.meshes.remove(&id);
    }
}

impl NativeParticleEngine {
    /// Completed opt-in producer snapshot only. The reader must still match
    /// applied Mesh3d, actual prepared/drawn item and view, not a cached path.
    pub(crate) fn model_owner_frame(&self, timeline: &Timeline) -> Option<ModelOwnerFrame<'_>> {
        if !self.batch_matches(timeline) || !timeline.clock.is_finite() {
            return None;
        }
        self.batch_audit
            .as_ref()?
            .models
            .frame(timeline.particle_stamp(), timeline.clock.floor() as i32)
    }

    /// Last completed CPU mesh rebuild. A consumer must independently verify a
    /// direct indexed draw covering the entire batch in the requested view.
    pub(crate) fn batch_draws(&self) -> impl Iterator<Item = (AssetId<Mesh>, &[ParticleDrawSpan])> {
        self.batch_audit
            .iter()
            .flat_map(|audit| &audit.meshes)
            .map(|(&id, spans)| (id, spans.as_slice()))
    }
}

#[cfg(test)]
mod area_tests;
#[cfg(test)]
mod melee_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::{PerformanceSettings, TileCadence};

    #[test]
    fn legacy_model_path_only_has_no_model_owner_recorder() {
        // Neither the presence nor the spelling of a model key is an input to
        // the production factory: only the existing particle opt-in is.
        for legacy_path in [None, Some("models/fixture.vmdl")] {
            assert!(BatchAudit::for_particle_flag(false).is_none(), "{legacy_path:?}");
        }
        assert!(BatchAudit::for_particle_flag(true).is_some());
    }

    #[test]
    fn exact_spans_survive_shared_material_and_rejected_segments() {
        let mut audit = BatchAudit::default();
        let mut slot = BatchSlot {
            entity: Entity::PLACEHOLDER,
            mesh: Handle::default(),
            geo: BatchGeometry::default(),
            was_visible: false,
            idle_frames: 0,
        };
        let a = ParticleDrawSpan {
            instance: 5,
            resource: 11,
            subsystem: 0,
            renderer: 0,
            pose_tick: 10,
            first_index: 0,
            index_count: 0,
        };
        let b = ParticleDrawSpan { instance: 9, ..a };
        let c = ParticleDrawSpan {
            resource: 84,
            renderer: 1,
            ..a
        };
        audit.queued(a, 2, 0);
        audit.queued(b, 3, 0);
        audit.queued(c, 3, 2);
        let uv = [[0., 0.]; 4];
        for i in 0..3 {
            let first = slot.geo.indices.len();
            slot.geo
                .push_quad(Vec3::ZERO, 0., Vec3::Y, 1., 1., 0., uv, uv, [1.; 4]);
            audit.emitted(&slot, false, i, first);
        }
        for (i, end) in [Vec3::ZERO, Vec3::X].into_iter().enumerate() {
            let first = slot.geo.indices.len();
            slot.geo
                .push_ribbon_segment(Vec3::ZERO, end, 1., 1., uv, uv, [1.; 4], [1.; 4]);
            audit.emitted(&slot, true, i, first);
        }
        let id = slot.mesh.id();
        assert_eq!(
            audit.meshes[&id],
            [
                ParticleDrawSpan {
                    index_count: 12,
                    ..a
                },
                ParticleDrawSpan {
                    first_index: 12,
                    index_count: 6,
                    ..b
                },
                ParticleDrawSpan {
                    first_index: 18,
                    index_count: 6,
                    ..c
                },
            ]
        );
        audit.discard(id);
        assert!(audit.meshes.is_empty());
        audit.emitted(&slot, true, 1, 18);
        audit.begin();
        assert!(audit.meshes.is_empty() && audit.sprites.is_empty() && audit.ribbons.is_empty());
    }

    /// Recorded control points plus a second authored graph and an invisible
    /// simultaneous copy. This verifies CPU mesh upload, not an encoded pass.
    #[test]
    #[ignore = "requires mounted VPKs and bundled broadcast.bin"]
    fn recorded_link_ranges_in_grid_and_focus() {
        let bin =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        let frames = crate::ingest::replay_frames(&bin).expect("recorded broadcast");
        let cast = frames
            .iter()
            .find(|f| f.tick == 114037)
            .expect("recorded cast");
        let resource = resource_id("particles/abilities/ghost/ghost_life_drain.vpcf");
        let mut starts = cast
            .native_particles
            .iter()
            .filter(|p| p.start_tick == cast.tick && p.resource == resource);
        let original = starts.next().expect("84005 must reach generic ingest");
        assert!(starts.next().is_none());
        assert!(original.visible);
        assert!(
            original
                .points
                .iter()
                .any(|cp| cp.index == 4 && cp.position[0] == 1.)
        );
        let mut other = original.clone();
        other.id += 1;
        other.resource = resource_id("particles/abilities/ghost/ghost_life_drain_lv.vpcf");
        let mut hidden = original.clone();
        hidden.id += 2;
        hidden.visible = false;

        for focus in [false, true] {
            let mut director = Director::new(default(), vec![], None);
            director.focus = focus;
            director.timeline.clock = f64::from(cast.tick);
            director.timeline.native_particles =
                vec![original.clone(), other.clone(), hidden.clone()];
            let mut engine = NativeParticleEngine::default();
            engine.batch_audit = Some(Box::default());
            let mut meshes = Assets::<Mesh>::default();
            let mut images = Assets::<Image>::default();
            engine.prewarm_replay(
                [resource, other.resource].into_iter(),
                &mut meshes,
                &mut images,
            );
            let mut app = App::new();
            app.insert_resource(director)
                .insert_resource(PerformanceSettings::new(None, TileCadence::Low))
                .insert_resource(engine)
                .insert_resource(meshes)
                .insert_resource(images)
                .init_resource::<Assets<StandardMaterial>>()
                .init_resource::<Assets<S2ParticleMaterial>>()
                .add_systems(Update, update_native_particles);
            app.update();

            let engine = app.world().resource::<NativeParticleEngine>();
            let meshes = app.world().resource::<Assets<Mesh>>();
            let mut counts = HashMap::new();
            let mut positive = HashSet::new();
            for (id, spans) in engine.batch_draws() {
                let mesh = meshes.get(id).unwrap();
                let mut end = 0;
                for span in spans {
                    assert_eq!(span.first_index, end);
                    assert_eq!(span.pose_tick, cast.tick);
                    assert_ne!(span.instance, hidden.id);
                    end += span.index_count;
                    let inst = &engine.sim.instances[&span.instance];
                    assert_eq!(span.resource, inst.resource);
                    let sub = &inst.subsystems[span.subsystem as usize];
                    if !matches!(
                        sub.def.path.as_str(),
                        "particles/abilities/ghost/ghost_life_drain_beam.vpcf"
                            | "particles/abilities/ghost/ghost_life_drain_lv_beam.vpcf"
                    ) {
                        continue;
                    }
                    let key = (span.instance, span.renderer);
                    *counts.entry(key).or_insert(0_u32) += span.index_count;
                    let first = (span.first_index / 6 * 4) as usize;
                    let last = (end / 6 * 4) as usize;
                    let Some(VertexAttributeValues::Float32x4(tangents)) =
                        mesh.attribute(Mesh::ATTRIBUTE_TANGENT)
                    else {
                        panic!("no tangent")
                    };
                    let Some(VertexAttributeValues::Float32x4(colors)) =
                        mesh.attribute(Mesh::ATTRIBUTE_COLOR)
                    else {
                        panic!("no color")
                    };
                    for (t, c) in tangents[first..last].iter().zip(&colors[first..last]) {
                        assert_eq!(t[0], 2.);
                        assert!(t.iter().chain(c).all(|x| x.is_finite()));
                        if t[1] > 0. && c[3] > 0. {
                            positive.insert(key);
                        }
                    }
                }
                assert_eq!(end as usize, mesh.indices().unwrap().len());
            }
            // Two material layers x nine spans for each ten-point beam.
            for id in [original.id, other.id] {
                for layer in 0..2 {
                    assert_eq!(
                        counts.get(&(id, layer)),
                        Some(&54),
                        "focus={focus} {counts:?}"
                    );
                    assert!(
                        positive.contains(&(id, layer)),
                        "invisible {id} layer {layer}"
                    );
                }
            }
            // Negative 1: the source disappears at the exact same published
            // tick and presentation clock, with no projectile change.
            let mut empty = cast.clone();
            empty.native_particles.clear();
            empty.projectiles.clear();
            empty.pickups.clear();
            app.world_mut().resource_mut::<Director>().timeline.latch(&empty);
            assert!(
                !app.world()
                    .resource::<NativeParticleEngine>()
                    .batch_matches(&app.world().resource::<Director>().timeline)
            );
            app.update();
            assert!(
                app.world()
                    .resource::<NativeParticleEngine>()
                    .batch_draws()
                    .next()
                    .is_none()
            );

            // Negative 2: re-admit the same recorded lifetime before a one-tick
            // rewind, below the Low threshold and the old -0.05s reset guard.
            let newer_tick = cast.tick + 8;
            let newer = frames.iter().find(|f| f.tick == newer_tick).unwrap();
            let real = newer
                .native_particles
                .iter()
                .find(|p| p.id == original.id && p.visible)
                .unwrap();
            let mut sample = empty.clone();
            sample.tick = newer_tick;
            sample.native_particles = vec![real.clone()];
            let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
            timeline.clock = f64::from(newer_tick);
            timeline.latch(&sample);
            app.update();
            assert!(app.world().resource::<NativeParticleEngine>().batch_draws()
                .any(|(_, spans)| spans.iter().any(|span| span.instance == original.id)));

            empty.tick = newer_tick - 1;
            let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
            timeline.clock = f64::from(empty.tick);
            timeline.latch(&empty);
            app.update();
            assert!(
                app.world()
                    .resource::<NativeParticleEngine>()
                    .batch_draws()
                    .next()
                    .is_none()
            );
        }
    }
}
