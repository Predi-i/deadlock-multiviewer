use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, mpsc},
};

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
    render::render_resource::{Extent3d, Face, TextureDimension, TextureFormat},
};
use source2_model::{RenderModel, vtex::SpriteSheetSequence};

use super::{
    archive::{
        AnimationType, BlendMode, ChannelMix, CompiledSystem, DecodedParticleTexture, GradientStop,
        OrientationType, OverrideMatMeta, RendererDef, TextureBlendMode, TextureInput,
        VpkParticleArchive, select_active_textures,
    },
    expr::{EvalCtx, FloatExpr, Rng},
    material::{ParticleUniforms, S2ParticleMaterial},
    sim::{ParticleSimWorld, SimParticle, apply_hsv_shift},
};
use crate::{
    TICKS_PER_SECOND,
    director::{self, Director},
    match_state::{
        Frame, ParticleStamp, Timeline,
        particles::ControlPointSample,
        pickups::{PickupVisualKind, WorldPickup},
        projectiles::{Projectile, ProjectileKey, ProjectileParticle, ProjectilePose},
    },
    source2_resource::resource_id,
    spatial::{SCALE, model_rotation, world},
};

const SOUL_ORB_AMBER: u64 = resource_id("particles/generic/spirit_orb_ambient.vpcf");
const SOUL_ORB_SAPPHIRE: u64 = resource_id("particles/generic/spirit_orb_ambient_enemy.vpcf");
const DROPPED_SOUL_AMBER: u64 =
    resource_id("particles/environment/spirit_orb_dropped_ambient.vpcf");
const DROPPED_SOUL_SAPPHIRE: u64 =
    resource_id("particles/environment/spirit_orb_dropped_ambient_enemy.vpcf");
mod batch_audit;
pub(crate) mod replay_warmup;
use replay_warmup::Dependencies;
mod model_owners;
pub(crate) use model_owners::{ModelOwnerFrame, ModelOwnerPart};
#[cfg(test)]
pub(crate) use model_owners::ModelOrigin;
mod cables;
pub(crate) use cables::particle_cables_enabled;
pub(crate) mod lights;
pub(crate) use lights::particle_lights_enabled;
pub(crate) use batch_audit::{ParticleDrawSpan, cue_audit_particles};

const MAX_MODEL_ENTITIES: usize = 192;
const MAX_NEW_TEXTURES_PER_FRAME: usize = 16;
const MAX_NEW_MODELS_PER_FRAME: usize = 2;
/// Spatial cell size (in scene units) for splitting particle batches so far-away lanes
/// are cleanly frustum-culled across all 12 preview cameras without creating hundreds of tiny batches.
const PARTICLE_CELL_SIZE: f32 = 48.0;
/// Cap live particle simulation & dynamic mesh rebuild cadence to match SourceTV (64 Hz)
/// so high-FPS rendering (e.g. 500 FPS) doesn't rebuild particle vertex buffers redundantly.
const PARTICLE_SIM_MIN_STEP: f64 = 1.0 / 64.0;

#[inline]
fn particle_cell(pos: Vec3) -> (i16, i16) {
    (
        (pos.x / PARTICLE_CELL_SIZE).floor().clamp(-1024.0, 1024.0) as i16,
        (pos.z / PARTICLE_CELL_SIZE).floor().clamp(-1024.0, 1024.0) as i16,
    )
}

enum AsyncLoadReq {
    System(u64),
    Texture { path: String, repeat: bool },
    Model(String),
    OverrideMat(String),
}

enum AsyncLoadResp {
    System {
        id: u64,
        compiled: Option<std::sync::Arc<CompiledSystem>>,
    },
    Texture {
        path: String,
        repeat: bool,
        decoded: Option<DecodedParticleTexture>,
    },
    Model {
        path: String,
        decoded: Option<(RenderModel, f32)>,
    },
    OverrideMat {
        path: String,
        meta: OverrideMatMeta,
    },
}

struct ParticleAsyncWorker {
    tx: mpsc::SyncSender<AsyncLoadReq>,
    rx: Mutex<mpsc::Receiver<AsyncLoadResp>>,
}

impl ParticleAsyncWorker {
    fn spawn(mut worker_archive: VpkParticleArchive) -> Self {
        let (req_tx, req_rx) = mpsc::sync_channel::<AsyncLoadReq>(512);
        let (resp_tx, resp_rx) = mpsc::sync_channel::<AsyncLoadResp>(512);
        let _ = std::thread::Builder::new()
            .name("particle-vpk-loader".into())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    let resp = match req {
                        AsyncLoadReq::System(id) => AsyncLoadResp::System {
                            id,
                            compiled: worker_archive.system_by_id(id),
                        },
                        AsyncLoadReq::Texture { path, repeat } => {
                            let decoded = worker_archive.decode_texture(&path).ok();
                            AsyncLoadResp::Texture {
                                path,
                                repeat,
                                decoded,
                            }
                        }
                        AsyncLoadReq::Model(path) => {
                            let decoded = if let Ok(rm) = worker_archive.decode_model(&path) {
                                Some((rm, 1.0f32))
                            } else if path.to_ascii_lowercase().ends_with("/sphere.vmdl") {
                                worker_archive
                                    .decode_model("models/particle/aligned_sphere_fx_model.vmdl")
                                    .ok()
                                    .map(|rm| (rm, 0.79f32))
                            } else {
                                None
                            };
                            AsyncLoadResp::Model { path, decoded }
                        }
                        AsyncLoadReq::OverrideMat(path) => {
                            let meta = worker_archive.override_material_meta(&path);
                            AsyncLoadResp::OverrideMat { path, meta }
                        }
                    };
                    if resp_tx.send(resp).is_err() {
                        break;
                    }
                }
            });
        Self {
            tx: req_tx,
            rx: Mutex::new(resp_rx),
        }
    }
}

#[derive(Component)]
pub(crate) struct NativeParticleBatch;

#[derive(Component)]
pub(crate) struct NativeParticleModel;

struct CachedTexture {
    handle: Handle<Image>,
    sequences: Vec<SpriteSheetSequence>,
    opaque_alpha: bool,
    hard_u_edges: bool,
}

struct CachedModelMeshPart {
    mesh: Handle<Mesh>,
    base_tex: Option<Handle<Image>>,
    base_color_factor: [f32; 4],
    is_blend: bool,
    is_mask: Option<f32>,
}

struct CachedOverrideMat {
    tex: Option<Handle<Image>>,
    color: Option<Vec3>,
    additive: bool,
    translucent: bool,
    alpha_test: Option<f32>,
    double_sided: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BatchKey {
    tex0: u32,
    tex1: Option<u32>,
    tex0_mode: u8,
    tex1_mode: u8,
    layer_weight: u32, // exact f32 bits; partial blends cannot share a full-weight material
    blend: BlendMode,
    add_self_q: u8,
    max_size_q: u16,
    start_fade_q: u16,
    end_fade_q: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ModelMatKey {
    tex_id: Option<AssetId<Image>>,
    color_q: [u8; 4],
    blend_kind: u8,    // 0=Opaque, 1=Blend, 2=Add, 3=Mask
    mask_cutoff_q: u8, // quantized 0..255 when blend_kind == 3
    double_sided: bool,
}

#[derive(Default)]
struct BatchGeometry {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uv0s: Vec<[f32; 2]>,
    uv1s: Vec<[f32; 2]>,
    tangents: Vec<[f32; 4]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    min: Vec3,
    max: Vec3,
}

impl BatchGeometry {
    fn reset(&mut self) {
        self.positions.clear();
        self.normals.clear();
        self.uv0s.clear();
        self.uv1s.clear();
        self.tangents.clear();
        self.colors.clear();
        self.indices.clear();
        self.min = Vec3::splat(f32::INFINITY);
        self.max = Vec3::splat(f32::NEG_INFINITY);
    }

    fn expand_bounds(&mut self, center: Vec3, radius: f32) {
        let r = Vec3::splat(radius.max(0.05));
        self.min = self.min.min(center - r);
        self.max = self.max.max(center + r);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad(
        &mut self,
        center: Vec3,
        mode: f32,
        normal: Vec3,
        half_w: f32,
        half_h: f32,
        roll: f32,
        uv0_corners: [[f32; 2]; 4],
        uv1_corners: [[f32; 2]; 4],
        color: [f32; 4],
    ) {
        let base = self.positions.len() as u32;
        let offsets = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        if mode >= 3.5 {
            // Mode 4 (ParticleNormal): precompute orthonormal basis perpendicular to particle normal.
            let n = if normal.length_squared() > 1e-6 {
                normal.normalize()
            } else {
                Vec3::Y
            };
            let ref_up = if n.y.abs() < 0.95 { Vec3::Y } else { Vec3::X };
            let right = ref_up.cross(n).normalize_or_zero();
            let up = n.cross(right).normalize_or_zero();
            let (s, c) = roll.sin_cos();
            let aspect = if half_w > 1e-5 { half_h / half_w } else { 1.0 };
            for i in 0..4 {
                let (cx, cy) = offsets[i];
                let cy_s = cy * aspect;
                let rx = cx * c - cy_s * s;
                let ry = cx * s + cy_s * c;
                let unit_offset = right * rx + up * ry;
                self.positions.push(center.to_array());
                self.normals.push(unit_offset.to_array());
                self.uv0s.push(uv0_corners[i]);
                self.uv1s.push(uv1_corners[i]);
                self.tangents.push([mode, half_w, half_h, 0.0]);
                self.colors.push(color);
            }
        } else {
            for i in 0..4 {
                let (cx, cy) = offsets[i];
                self.positions.push(center.to_array());
                self.normals.push([cx, cy, roll]);
                self.uv0s.push(uv0_corners[i]);
                self.uv1s.push(uv1_corners[i]);
                self.tangents.push([mode, half_w, half_h, 0.0]);
                self.colors.push(color);
            }
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        self.expand_bounds(center, half_w.max(half_h));
    }

    #[allow(clippy::too_many_arguments)]
    fn push_ribbon_segment(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        w0: f32,
        w1: f32,
        uv0_corners: [[f32; 2]; 4],
        uv1_corners: [[f32; 2]; 4],
        c0: [f32; 4],
        c1: [f32; 4],
    ) {
        let axis = p1 - p0;
        let len_sq = axis.length_squared();
        if len_sq < 1e-6 {
            return;
        }
        let dir = axis / len_sq.sqrt();
        let base = self.positions.len() as u32;
        let verts = [
            (p0, -1.0f32, w0, c0),
            (p0, 1.0, w0, c0),
            (p1, 1.0, w1, c1),
            (p1, -1.0, w1, c1),
        ];
        for i in 0..4 {
            let (pos, side, w, col) = verts[i];
            self.positions.push(pos.to_array());
            self.normals.push(dir.to_array());
            self.uv0s.push(uv0_corners[i]);
            self.uv1s.push(uv1_corners[i]);
            self.tangents.push([2.0, w, w, side]);
            self.colors.push(col);
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        self.expand_bounds(p0, w0);
        self.expand_bounds(p1, w1);
    }

    fn write_to_mesh(&self, mesh: &mut Mesh) {
        if let Some(VertexAttributeValues::Float32x3(v)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            v.clear();
            v.extend_from_slice(&self.positions);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone());
        }
        if let Some(VertexAttributeValues::Float32x3(v)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL)
        {
            v.clear();
            v.extend_from_slice(&self.normals);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone());
        }
        if let Some(VertexAttributeValues::Float32x2(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0)
        {
            v.clear();
            v.extend_from_slice(&self.uv0s);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv0s.clone());
        }
        if let Some(VertexAttributeValues::Float32x2(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_1)
        {
            v.clear();
            v.extend_from_slice(&self.uv1s);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uv1s.clone());
        }
        if let Some(VertexAttributeValues::Float32x4(v)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_TANGENT)
        {
            v.clear();
            v.extend_from_slice(&self.tangents);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangents.clone());
        }
        if let Some(VertexAttributeValues::Float32x4(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
        {
            v.clear();
            v.extend_from_slice(&self.colors);
        } else {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone());
        }
        if let Some(Indices::U32(v)) = mesh.indices_mut() {
            v.clear();
            v.extend_from_slice(&self.indices);
        } else {
            mesh.insert_indices(Indices::U32(self.indices.clone()));
        }
    }
}

struct BatchSlot {
    entity: Entity,
    mesh: Handle<Mesh>,
    geo: BatchGeometry,
    was_visible: bool,
    idle_frames: u16,
}

#[derive(Clone, Copy)]
pub(crate) struct ProjectilePresentation {
    pub(crate) entity_index: i32,
    pub(crate) source_position: [f32; 3],
    pub(crate) source_radius: f32,
}

#[derive(Default)]
pub(crate) struct ParticleCadence {
    last_rebuild_clock: Option<f64>,
    rebuild_stamp: Option<ParticleStamp>,
    observed: Option<(f64, Option<i32>, ParticleStamp)>,
    cut: bool,
    projectiles: Vec<(ProjectileKey, Option<ProjectilePresentation>)>,
}

impl ParticleCadence {
    pub(crate) fn begin_rebuild(
        &mut self,
        timeline: &Timeline,
        min_step: f64,
        drained_async: bool,
    ) -> Option<f64> {
        let clock_sec = timeline.clock / TICKS_PER_SECOND;
        let stamp = timeline.particle_stamp();
        let previous = self.observed.replace((clock_sec, timeline.last_tick, stamp));
        let cut = previous.is_some_and(|(clock, _, last)| {
            clock_sec < clock || last.epoch != stamp.epoch || last.source != stamp.source
        });
        // An equal-tick correction is meaningful even if the previous
        // snapshot was observed but never consumed at the lower cadence.
        let relatch = previous.is_some_and(|(clock, tick, last)| {
            (clock_sec == clock && self.rebuild_stamp != Some(stamp))
                || (last != stamp && tick == timeline.last_tick)
        });
        // Moving through ordinary forward snapshots retains the original
        // cadence. A projectile launch or retirement can still bypass it.
        if !drained_async
            && !cut
            && !relatch
            && let Some(last) = self.last_rebuild_clock
            && clock_sec - last < min_step
            && timeline
                .projectile_keys()
                .eq(self.projectiles.iter().map(|(key, _)| *key))
        {
            return None;
        }
        self.last_rebuild_clock = Some(clock_sec);
        self.rebuild_stamp = Some(stamp);
        self.cut = cut;
        self.projectiles.clear();
        self.projectiles
            .extend(timeline.projectile_keys().map(|key| (key, None)));
        Some(clock_sec)
    }

    pub(crate) fn rebuild_projectile_poses<'a>(
        &'a mut self,
        timeline: &'a Timeline,
    ) -> impl Iterator<Item = (Projectile, ProjectilePose)> + 'a {
        // Record the inputs actually consumed by the particle rebuild. Between
        // rebuilds, the meshes can still be displayed at these held origins.
        self.projectiles
            .iter_mut()
            .zip(timeline.projectile_poses())
            .map(|((_, presentation), (sample, pose))| {
                if sample.appearance.model.is_some() || sample.appearance.particle.fallback().is_some() {
                    *presentation = Some(ProjectilePresentation {
                        entity_index: sample.entity_index,
                        source_position: pose.source_position,
                        source_radius: sample
                            .radius
                            .unwrap_or(0.0)
                            .max(sample.width.unwrap_or(0.0)),
                    });
                }
                (sample, pose)
            })
    }

    pub(crate) fn presented_projectiles(
        &self,
    ) -> impl Iterator<Item = (ProjectileKey, ProjectilePresentation)> + '_ {
        self.projectiles
            .iter()
            .filter_map(|(key, presentation)| presentation.map(|sample| (*key, sample)))
    }
}

#[derive(Resource)]
pub(crate) struct NativeParticleEngine {
    archive: Option<VpkParticleArchive>,
    async_worker: Option<ParticleAsyncWorker>,
    pending_systems: HashSet<u64>,
    pending_textures: HashSet<(String, bool)>,
    pending_models: HashSet<String>,
    pending_overrides: HashSet<String>,
    deferred_overrides: HashMap<String, OverrideMatMeta>,
    sim: ParticleSimWorld,
    cadence: ParticleCadence,
    white_tex: Option<Handle<Image>>,
    edge_fade_tex_id: Option<u32>,
    tex_index_clamp: HashMap<String, u32>,
    tex_index_repeat: HashMap<String, u32>,
    tex_slots: Vec<Option<CachedTexture>>,
    materials: HashMap<BatchKey, Handle<S2ParticleMaterial>>,
    batches: HashMap<(BatchKey, (i16, i16)), BatchSlot>,
    batch_audit: Option<Box<batch_audit::BatchAudit>>,
    pub(crate) lights: Vec<lights::ParticleLight>,
    model_meshes: HashMap<String, Option<Vec<CachedModelMeshPart>>>,
    override_mats: HashMap<String, CachedOverrideMat>,
    model_mats: HashMap<ModelMatKey, Handle<StandardMaterial>>,
    model_pool: Vec<Entity>,
    loading_replay: bool,
    scratch_sprites: Vec<(BatchKey, SpriteDraw)>,
    scratch_ribbons: Vec<(BatchKey, RibbonDraw)>,
    scratch_models: Vec<PendingModelDraw>,
}

impl Default for NativeParticleEngine {
    fn default() -> Self {
        Self {
            archive: VpkParticleArchive::open_default(),
            async_worker: None,
            pending_systems: HashSet::new(),
            pending_textures: HashSet::new(),
            pending_models: HashSet::new(),
            pending_overrides: HashSet::new(),
            deferred_overrides: HashMap::new(),
            sim: ParticleSimWorld::default(),
            cadence: ParticleCadence::default(),
            white_tex: None,
            edge_fade_tex_id: None,
            tex_index_clamp: HashMap::new(),
            tex_index_repeat: HashMap::new(),
            tex_slots: Vec::new(),
            materials: HashMap::new(),
            batches: HashMap::new(),
            batch_audit: batch_audit::BatchAudit::for_particle_flag(cue_audit_particles()),
            lights: Vec::new(),
            model_meshes: HashMap::new(),
            override_mats: HashMap::new(),
            model_mats: HashMap::new(),
            model_pool: Vec::new(),
            loading_replay: false,
            scratch_sprites: Vec::new(),
            scratch_ribbons: Vec::new(),
            scratch_models: Vec::new(),
        }
    }
}

/// Opt-in render diagnostics only. Match the exact cache key, never load a model.
pub(crate) fn cue_audit_model() -> Option<&'static str> {
    static MODEL: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    MODEL
        .get_or_init(|| {
            std::env::var("DM_CUE_AUDIT_MODEL").ok().filter(|path| {
                !path.is_empty() && path.len() <= 512 && !path.contains(char::is_control)
            })
        })
        .as_deref()
}

impl NativeParticleEngine {
    pub(crate) fn batch_matches(&self, timeline: &Timeline) -> bool {
        self.cadence.rebuild_stamp == Some(timeline.particle_stamp())
    }

    pub(crate) fn cached_model_mesh_ids(
        &self,
        path: &str,
    ) -> impl Iterator<Item = AssetId<Mesh>> + '_ {
        self.model_meshes
            .get(path)
            .and_then(Option::as_ref)
            .into_iter()
            .flatten()
            .map(|part| part.mesh.id())
    }

    pub(crate) fn presented_projectiles(
        &self,
    ) -> impl Iterator<Item = (ProjectileKey, ProjectilePresentation)> + '_ {
        self.cadence.presented_projectiles()
    }

    pub(crate) fn is_available(&self) -> bool {
        self.archive.is_some()
    }

    fn cancel_replay_work(&mut self, meshes: &mut Assets<Mesh>, images: &mut Assets<Image>) {
        if !std::mem::take(&mut self.loading_replay) {
            return;
        }
        // Keep already delivered results (including earlier Live assets).
        // If a second caller arrives after Live reopens the worker, the
        // loading flag above prevents dropping Live's new queue.
        self.drain_async_responses(meshes, images);
        let started = (cfg!(test) || crate::perf::dm_profile_enabled()).then(std::time::Instant::now);
        // Never join the decoder on Update. Disconnect the old channels and
        // discard only unresolved work; immutable uploaded assets remain valid.
        self.async_worker = None;
        self.pending_systems.clear();
        self.pending_textures.clear();
        self.pending_models.clear();
        self.pending_overrides.clear();
        self.deferred_overrides.clear();
        if let Some(now) = started {
            eprintln!("[DM_PREP] worker_drop_us={}", now.elapsed().as_micros());
        }
    }

    fn replay_dependencies(&mut self, roots: &[u64]) -> Dependencies {
        let mut tex_queue: Vec<(String, Option<Vec<GradientStop>>, bool)> = Vec::new();
        let mut model_queue: Vec<String> = Vec::new();
        let mut override_queue: Vec<String> = Vec::new();
        let mut unknown_systems = 0;
        let mut failed_systems = 0;

        if let Some(archive) = self.archive.as_mut() {
            for &id in roots {
                let Some(root) = archive.system_by_id(id) else {
                    if archive.path_for_id(id).is_some() {
                        failed_systems += 1;
                    } else {
                        unknown_systems += 1;
                    }
                    continue;
                };
                let mut stack = vec![root];
                while let Some(sys) = stack.pop() {
                    for rend in &sys.renderers {
                        match rend {
                            RendererDef::Light { .. } => continue,
                            RendererDef::Sprites { textures, .. } => {
                                let (t0, t1) = select_active_textures(textures);
                                for t in [t0, t1].into_iter().flatten() {
                                    tex_queue.push((
                                        t.path.clone(),
                                        t.gradient_stops.clone(),
                                        false,
                                    ));
                                }
                            }
                            RendererDef::Ropes { textures, .. }
                            | RendererDef::Trails { textures, .. } => {
                                let (t0, t1) = select_active_textures(textures);
                                for t in [t0, t1].into_iter().flatten() {
                                    let rep = t.gradient_stops.is_none();
                                    tex_queue.push((t.path.clone(), t.gradient_stops.clone(), rep));
                                }
                            }
                            RendererDef::Models {
                                models,
                                override_material,
                                ..
                            } => {
                                for m in models {
                                    model_queue.push(m.clone());
                                }
                                if let Some(ov) = override_material {
                                    override_queue.push(ov.clone());
                                }
                            }
                        }
                    }
                    for ch in &sys.children {
                        stack.push(std::sync::Arc::clone(&ch.system));
                    }
                }
            }
        }

        Dependencies {
            textures: tex_queue,
            models: model_queue,
            overrides: override_queue,
            unknown_systems,
            failed_systems,
        }
    }

    /// Synchronous fallback for a stopped worker and reference path for tests.
    /// No engine-global completion bit: each recording adds different resources.
    pub(crate) fn prewarm_replay(
        &mut self,
        resources: impl Iterator<Item = u64>,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> Vec<AssetId<Image>> {
        if self.archive.is_none() {
            return Vec::new();
        }
        let roots = replay_warmup::roots(resources);
        let Dependencies {
            textures: tex_queue,
            models: model_queue,
            overrides: override_queue,
            ..
        } = self.replay_dependencies(&roots);
        let mut unlimited = usize::MAX;
        for (path, stops, repeat) in tex_queue {
            let _ = self.ensure_texture_or_gradient(
                &path,
                stops.as_deref(),
                repeat,
                images,
                &mut unlimited,
            );
        }
        for path in model_queue {
            let _ = self.ensure_model_meshes(&path, meshes, images, &mut unlimited);
        }
        for path in override_queue {
            let _ = self.get_override_mat(&path, images, &mut unlimited);
        }

        self.replay_image_ids()
    }

    pub(crate) fn replay_image_ids(&self) -> Vec<AssetId<Image>> {
        self.tex_slots
            .iter()
            .flatten()
            .map(|c| c.handle.id())
            .collect()
    }

    fn white_texture(&mut self, images: &mut Assets<Image>) -> Handle<Image> {
        if let Some(h) = &self.white_tex {
            return h.clone();
        }
        let img = Image::new(
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![255, 255, 255, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        let h = images.add(img);
        self.white_tex = Some(h.clone());
        h
    }

    fn edge_fade_texture_id(&mut self, images: &mut Assets<Image>) -> u32 {
        if let Some(id) = self.edge_fade_tex_id {
            return id;
        }
        const W: u32 = 64;
        let mut rgba = Vec::with_capacity((W * 4) as usize);
        for x in 0..W {
            let u = x as f32 / (W - 1) as f32;
            let a = (u * std::f32::consts::PI).sin().max(0.0).powf(0.85);
            let a8 = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba.extend_from_slice(&[255, 255, 255, a8]);
        }
        let mut img = Image::new(
            Extent3d {
                width: W,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            rgba,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::ClampToEdge,
            address_mode_v: ImageAddressMode::ClampToEdge,
            ..ImageSamplerDescriptor::linear()
        });
        let handle = images.add(img);
        let id = self.tex_slots.len() as u32;
        self.tex_slots.push(Some(CachedTexture {
            handle,
            sequences: Vec::new(),
            opaque_alpha: false,
            hard_u_edges: false,
        }));
        self.edge_fade_tex_id = Some(id);
        id
    }

    #[inline]
    fn lookup_tex_id(&self, path: &str, repeat_v: bool) -> Option<u32> {
        if repeat_v {
            self.tex_index_repeat.get(path).copied()
        } else {
            self.tex_index_clamp.get(path).copied()
        }
    }

    fn insert_tex_slot(&mut self, path: String, repeat_v: bool, loaded: Option<CachedTexture>) -> u32 {
        let id = self.tex_slots.len() as u32;
        self.tex_slots.push(loaded);
        if repeat_v {
            self.tex_index_repeat.insert(path, id);
        } else {
            self.tex_index_clamp.insert(path, id);
        }
        id
    }

    fn upload_decoded_texture(
        decoded: DecodedParticleTexture,
        eff_repeat: bool,
        images: &mut Assets<Image>,
    ) -> CachedTexture {
        let mut img = Image::new(
            Extent3d {
                width: decoded.width,
                height: decoded.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            decoded.rgba,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: if eff_repeat {
                ImageAddressMode::Repeat
            } else {
                ImageAddressMode::ClampToEdge
            },
            address_mode_v: if eff_repeat {
                ImageAddressMode::Repeat
            } else {
                ImageAddressMode::ClampToEdge
            },
            ..ImageSamplerDescriptor::linear()
        });
        let handle = images.add(img);
        CachedTexture {
            handle,
            sequences: decoded.sequences,
            opaque_alpha: decoded.opaque_alpha,
            hard_u_edges: decoded.hard_u_edges,
        }
    }

    fn ensure_worker(&mut self) -> Option<&ParticleAsyncWorker> {
        if self.async_worker.is_none()
            && let Some(archive) = self.archive.as_ref()
        {
            self.async_worker = Some(ParticleAsyncWorker::spawn(archive.clone_for_worker()));
        }
        self.async_worker.as_ref()
    }

    fn queue_async_system(&mut self, id: u64) -> bool {
        if self.pending_systems.contains(&id) {
            return false;
        }
        if let Some(worker) = self.ensure_worker()
            && worker.tx.try_send(AsyncLoadReq::System(id)).is_ok()
        {
            self.pending_systems.insert(id);
            return true;
        }
        false
    }

    fn queue_async_texture(&mut self, path: &str, repeat: bool) {
        let key = (path.to_owned(), repeat);
        if self.pending_textures.contains(&key) {
            return;
        }
        if let Some(worker) = self.ensure_worker()
            && worker
                .tx
                .try_send(AsyncLoadReq::Texture {
                    path: key.0.clone(),
                    repeat,
                })
                .is_ok()
        {
            self.pending_textures.insert(key);
        }
    }

    fn queue_async_model(&mut self, path: &str) -> bool {
        if self.pending_models.contains(path) {
            return false;
        }
        let owned = path.to_owned();
        if let Some(worker) = self.ensure_worker()
            && worker.tx.try_send(AsyncLoadReq::Model(owned.clone())).is_ok()
        {
            self.pending_models.insert(owned);
            return true;
        }
        false
    }

    fn queue_async_override_mat(&mut self, path: &str) {
        if self.pending_overrides.contains(path) || self.deferred_overrides.contains_key(path) {
            return;
        }
        let owned = path.to_owned();
        if let Some(worker) = self.ensure_worker()
            && worker
                .tx
                .try_send(AsyncLoadReq::OverrideMat(owned.clone()))
                .is_ok()
        {
            self.pending_overrides.insert(owned);
        }
    }

    fn drain_async_responses(
        &mut self,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> bool {
        let mut drained = Vec::new();
        if let Some(worker) = &self.async_worker
            && let Ok(rx) = worker.rx.lock()
        {
            while let Ok(resp) = rx.try_recv() {
                drained.push(resp);
            }
        }
        if drained.is_empty() {
            return false;
        }
        for resp in drained {
            match resp {
                AsyncLoadResp::System { id, compiled } => {
                    self.pending_systems.remove(&id);
                    if let Some(archive) = self.archive.as_mut() {
                        archive.insert_compiled_system(id, compiled);
                    }
                }
                AsyncLoadResp::Texture {
                    path,
                    repeat,
                    decoded,
                } => {
                    self.pending_textures.remove(&(path.clone(), repeat));
                    if self.lookup_tex_id(&path, repeat).is_none() {
                        let loaded = decoded.map(|d| Self::upload_decoded_texture(d, repeat, images));
                        self.insert_tex_slot(path, repeat, loaded);
                    }
                }
                AsyncLoadResp::Model { path, decoded } => {
                    self.pending_models.remove(&path);
                    if !self.model_meshes.contains_key(&path) {
                        let loaded = decoded.and_then(|(rm, scale)| {
                            Self::build_model_mesh_parts(&rm, scale, meshes, images)
                        });
                        self.model_meshes.insert(path, loaded);
                    }
                }
                AsyncLoadResp::OverrideMat { path, meta } => {
                    self.pending_overrides.remove(&path);
                    if !self.override_mats.contains_key(&path) {
                        let mut tex_still_loading = false;
                        let tex = meta.tex_path.as_deref().and_then(|p| {
                            if let Some(id) = self.lookup_tex_id(p, true) {
                                self.tex_slots
                                    .get(id as usize)
                                    .and_then(|o| o.as_ref())
                                    .map(|c| c.handle.clone())
                            } else {
                                self.queue_async_texture(p, true);
                                tex_still_loading = true;
                                None
                            }
                        });
                        if tex_still_loading {
                            self.deferred_overrides.insert(path, meta);
                            continue;
                        }
                        self.override_mats.insert(
                            path,
                            CachedOverrideMat {
                                tex,
                                color: meta.color,
                                additive: meta.additive,
                                translucent: meta.translucent,
                                alpha_test: meta.alpha_test,
                                double_sided: meta.double_sided,
                            },
                        );
                    }
                }
            }
        }
        if !self.deferred_overrides.is_empty() {
            let ready_paths: Vec<String> = self
                .deferred_overrides
                .iter()
                .filter_map(|(path, meta)| {
                    let ready = meta
                        .tex_path
                        .as_deref()
                        .is_none_or(|p| self.lookup_tex_id(p, true).is_some());
                    ready.then(|| path.clone())
                })
                .collect();
            for path in ready_paths {
                if let Some(meta) = self.deferred_overrides.remove(&path) {
                    let tex = meta.tex_path.as_deref().and_then(|p| {
                        let id = self.lookup_tex_id(p, true)?;
                        self.tex_slots
                            .get(id as usize)
                            .and_then(|o| o.as_ref())
                            .map(|c| c.handle.clone())
                    });
                    self.override_mats.insert(
                        path,
                        CachedOverrideMat {
                            tex,
                            color: meta.color,
                            additive: meta.additive,
                            translucent: meta.translucent,
                            alpha_test: meta.alpha_test,
                            double_sided: meta.double_sided,
                        },
                    );
                }
            }
        }
        true
    }

    fn ensure_texture_or_gradient(
        &mut self,
        path: &str,
        stops: Option<&[GradientStop]>,
        repeat_v: bool,
        images: &mut Assets<Image>,
        budget: &mut usize,
    ) -> Option<u32> {
        let eff_repeat = repeat_v && stops.is_none();
        if let Some(id) = self.lookup_tex_id(path, eff_repeat) {
            return Some(id);
        }
        if let Some(stops) = stops {
            let loaded = Some(build_gradient_texture(stops, images));
            return Some(self.insert_tex_slot(path.to_owned(), eff_repeat, loaded));
        }
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let loaded = self.archive.as_ref().and_then(|arch| {
            let decoded = arch.decode_texture(path).ok()?;
            Some(Self::upload_decoded_texture(decoded, eff_repeat, images))
        });
        Some(self.insert_tex_slot(path.to_owned(), eff_repeat, loaded))
    }

    fn ensure_model_meshes(
        &mut self,
        path: &str,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
        model_budget: &mut usize,
    ) -> bool {
        if self.model_meshes.contains_key(path) {
            return self.model_meshes.get(path).is_some_and(Option::is_some);
        }
        if *model_budget == 0 {
            return false;
        }
        *model_budget -= 1;
        let loaded = self.decode_model_meshes(path, meshes, images);
        let ok = loaded.is_some();
        self.model_meshes.insert(path.to_owned(), loaded);
        ok
    }

    fn decode_model_meshes(
        &self,
        path: &str,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> Option<Vec<CachedModelMeshPart>> {
        let archive = self.archive.as_ref()?;
        let (render_model, pos_scale) = if let Ok(rm) = archive.decode_model(path) {
            (rm, 1.0f32)
        } else if path.to_ascii_lowercase().ends_with("/sphere.vmdl") {
            let rm = archive
                .decode_model("models/particle/aligned_sphere_fx_model.vmdl")
                .ok()?;
            (rm, 0.79f32)
        } else {
            return None;
        };
        Self::build_model_mesh_parts(&render_model, pos_scale, meshes, images)
    }

    fn build_model_mesh_parts(
        render_model: &RenderModel,
        pos_scale: f32,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> Option<Vec<CachedModelMeshPart>> {
        let mut parts = Vec::new();
        for prim in &render_model.primitives {
            if prim.positions.len() < 9 || prim.indices.len() < 3 {
                continue;
            }
            let mat_info = render_model.materials.get(prim.material);
            if let Some(m) = mat_info {
                let lower = m.name.to_ascii_lowercase();
                if lower.contains("refract") || lower.contains("warp") || lower.contains("nodraw") {
                    continue;
                }
            }
            let vert_count = prim.positions.len() / 3;
            let positions: Vec<[f32; 3]> = prim
                .positions
                .chunks_exact(3)
                .map(|c| [c[0] * pos_scale, c[1] * pos_scale, c[2] * pos_scale])
                .collect();
            let normals: Vec<[f32; 3]> = match &prim.normals {
                Some(n) if n.len() == prim.positions.len() => {
                    n.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
                }
                _ => vec![[0.0, 1.0, 0.0]; vert_count],
            };
            let uvs: Vec<[f32; 2]> = match &prim.texcoords {
                Some(uv) if uv.len() == vert_count * 2 => {
                    uv.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
                }
                _ => vec![[0.0, 0.0]; vert_count],
            };
            let mut mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::RENDER_WORLD,
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
            mesh.insert_indices(Indices::U32(prim.indices.clone()));

            let base_tex = mat_info
                .and_then(|m| m.base_color_png.as_deref())
                .and_then(|png| {
                    let mut img = Image::from_buffer(
                        png,
                        bevy::image::ImageType::Extension("png"),
                        bevy::image::CompressedImageFormats::NONE,
                        true,
                        ImageSampler::default(),
                        RenderAssetUsages::RENDER_WORLD,
                    )
                    .ok()?;
                    if let Some(data) = img.data.as_mut()
                        && data.len() >= 4
                        && data.chunks_exact(4).all(|px| px[3] <= 5)
                    {
                        for px in data.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                    Some(img)
                })
                .map(|img| images.add(img));

            let (base_color_factor, is_blend, is_mask) = match mat_info {
                Some(m) => (
                    m.base_color_factor,
                    matches!(m.alpha_mode, source2_model::vmesh::MaterialAlphaMode::Blend),
                    match m.alpha_mode {
                        source2_model::vmesh::MaterialAlphaMode::Mask => Some(m.alpha_cutoff),
                        _ => None,
                    },
                ),
                None => ([1.0, 1.0, 1.0, 1.0], true, None),
            };

            parts.push(CachedModelMeshPart {
                mesh: meshes.add(mesh),
                base_tex,
                base_color_factor,
                is_blend,
                is_mask,
            });
        }
        (!parts.is_empty()).then_some(parts)
    }

    fn get_override_mat(
        &mut self,
        vmat_path: &str,
        images: &mut Assets<Image>,
        tex_budget: &mut usize,
    ) -> &CachedOverrideMat {
        if !self.override_mats.contains_key(vmat_path) {
            let meta = self
                .archive
                .as_ref()
                .map(|a| a.override_material_meta(vmat_path))
                .unwrap_or_default();
            let tex = meta
                .tex_path
                .as_deref()
                .and_then(|p| {
                    self.ensure_texture_or_gradient(p, None, true, images, tex_budget)
                })
                .and_then(|id| self.tex_slots.get(id as usize).and_then(|o| o.as_ref()))
                .map(|c| c.handle.clone());
            self.override_mats.insert(
                vmat_path.to_owned(),
                CachedOverrideMat {
                    tex,
                    color: meta.color,
                    additive: meta.additive,
                    translucent: meta.translucent,
                    alpha_test: meta.alpha_test,
                    double_sided: meta.double_sided,
                },
            );
        }
        &self.override_mats[vmat_path]
    }
}

fn build_gradient_texture(stops: &[GradientStop], images: &mut Assets<Image>) -> CachedTexture {
    const W: u32 = 64;
    let mut rgba = Vec::with_capacity((W * 4) as usize);
    for x in 0..W {
        let t = x as f32 / (W - 1) as f32;
        let px = sample_gradient(stops, t);
        rgba.extend_from_slice(&px);
    }
    let mut img = Image::new(
        Extent3d {
            width: W,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        ..ImageSamplerDescriptor::linear()
    });
    let handle = images.add(img);
    let left_a = sample_gradient(stops, 0.0)[3];
    let right_a = sample_gradient(stops, 1.0)[3];
    CachedTexture {
        handle,
        sequences: Vec::new(),
        opaque_alpha: false,
        hard_u_edges: left_a > 64 || right_a > 64,
    }
}

pub(crate) fn sample_gradient(stops: &[GradientStop], t: f32) -> [u8; 4] {
    if stops.is_empty() {
        return [255, 255, 255, 255];
    }
    if t <= stops[0].pos || stops.len() == 1 {
        return stops[0].color;
    }
    let last = stops[stops.len() - 1];
    if t >= last.pos {
        return last.color;
    }
    for w in stops.windows(2) {
        if t >= w[0].pos && t <= w[1].pos {
            let span = (w[1].pos - w[0].pos).max(1e-5);
            let frac = ((t - w[0].pos) / span).clamp(0.0, 1.0);
            let mut out = [0u8; 4];
            for i in 0..4 {
                let a = f32::from(w[0].color[i]);
                let b = f32::from(w[1].color[i]);
                out[i] = (a + (b - a) * frac).round().clamp(0.0, 255.0) as u8;
            }
            return out;
        }
    }
    last.color
}

pub(crate) fn register_renderer(app: &mut App) {
    app.init_resource::<NativeParticleEngine>();
    app.add_systems(Update, update_native_particles.after(director::read_feed));
}

struct PendingModelDraw {
    model_path: String,
    override_mat: Option<String>,
    tint: [u8; 4],
    alpha_test_cutoff: Option<f32>,
    transform: Transform,
}

#[allow(clippy::too_many_arguments)]
fn update_native_particles(
    mut commands: Commands,
    director: Res<Director>,
    perf: Option<Res<crate::perf::PerformanceSettings>>,
    warmup: Option<Res<crate::scene::warmup::SceneWarmup>>,
    mut engine: ResMut<NativeParticleEngine>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<S2ParticleMaterial>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut batch_query: Query<
        (&mut Visibility, &mut Aabb),
        (With<NativeParticleBatch>, Without<NativeParticleModel>),
    >,
    mut model_query: Query<
        (
            &mut Transform,
            &mut Visibility,
            &mut Mesh3d,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        (With<NativeParticleModel>, Without<NativeParticleBatch>),
    >,
) {
    let _timing_scope = crate::perf::Phase::Particles.enter();
    if !engine.is_available() {
        return;
    }

    let focus = director.focus;
    if !focus && perf.as_deref().is_some_and(|p| !p.particles_enabled) {
        for (mut vis, _) in &mut batch_query {
            vis.set_if_neq(Visibility::Hidden);
        }
        for (_, mut vis, _, _) in &mut model_query {
            vis.set_if_neq(Visibility::Hidden);
        }
        for slot in engine.batches.values_mut() {
            slot.was_visible = false;
        }
        engine.lights.clear();
        engine.cadence.last_rebuild_clock = None;
        engine.cadence.rebuild_stamp = None;
        return;
    }
    let timeline = &director.timeline;
    let use_async_vpk = timeline.source == director::Source::Live;
    if use_async_vpk {
        // Stop old demo scheduling before issuing the first live request.
        engine.cancel_replay_work(&mut meshes, &mut images);
    }
    let drained_async = engine.drain_async_responses(&mut meshes, &mut images);
    // Always drain the worker. Before the hidden initial DEM frame is ready,
    // rendering its effects would synchronously decode the exact same assets.
    // The first complete frame is still latched before playback advances.
    if !use_async_vpk && warmup.as_deref().is_some_and(|w| w.waiting_for_replay_effects()) {
        return;
    }
    let next_frame = timeline.next_frame();
    let blend = timeline.blend();
    let min_step = if focus {
        PARTICLE_SIM_MIN_STEP
    } else {
        perf.as_ref()
            .map_or(PARTICLE_SIM_MIN_STEP, |p| p.particle_sim_step())
    };
    let previous_rebuild_clock = engine.cadence.last_rebuild_clock;
    let Some(clock_sec) = engine.cadence.begin_rebuild(timeline, min_step, drained_async) else {
        return;
    };

    if engine.cadence.cut {
        engine.sim.reset_discontinuity();
    }
    let dt = engine.sim.begin_frame(clock_sec);
    let mut pending_models = std::mem::take(&mut engine.scratch_models);
    pending_models.clear();
    let mut missing_systems: Vec<u64> = Vec::new();

    {
        let engine_ref = &mut *engine;
        let Some(archive) = engine_ref.archive.as_mut() else {
            return;
        };
        let sim = &mut engine_ref.sim;
        let model_meshes = &engine_ref.model_meshes;
        if dt > 0.0 {
            for sample in timeline.projectile_samples() {
                sim.reserve_projectile_model_birth(sample, |resource| {
                    let (subsystem, model) = archive.projectile_model_bootstrap(resource)?;
                    model_meshes.get(model)
                        .and_then(Option::as_ref)
                        .is_some_and(|parts| !parts.is_empty())
                        .then_some(subsystem)
                });
            }
        }

        // Only a recorded ownership receipt permits a targeted replacement.
        // No allocations for the ordinary no-claim path.
        let mut claims: HashMap<u64, (Option<&Projectile>, Option<u64>)> = HashMap::new();
        for (id, sample) in timeline.projectile_native_claims() {
            claims
                .entry(id)
                .and_modify(|(sample, _)| *sample = None)
                .or_insert((Some(sample), None));
        }
        // 1. Refresh combat instances before projectile admission checks for missing owners.
        for inst in &timeline.native_particles {
            // The producer has already routed custom packet consumers.
            if crate::match_state::particles::is_world_particle_system_id(inst.id) {
                continue;
            }
            let claim = claims
                .get(&inst.id)
                .and_then(|&(sample, _)| sample)
                .filter(|sample| {
                    inst.visible
                        && !inst.released
                        && inst.stop_tick.is_none()
                        && inst.start_tick >= sample.visible_since
                });
            if use_async_vpk && !archive.has_cached_system_id(inst.resource) {
                if claim.is_some()
                    && let Some((_, unavailable)) = claims.get_mut(&inst.id)
                {
                    *unavailable = Some(inst.resource);
                }
                missing_systems.push(inst.resource);
                continue;
            }
            let age_sec =
                ((timeline.clock - f64::from(inst.start_tick)) / TICKS_PER_SECOND) as f32;
            if let Some(sample) = claim {
                if !sim.sync_claimed_native(inst, sample, age_sec, focus, || {
                    archive.system_by_id(inst.resource)
                }) && let Some((_, unavailable)) = claims.get_mut(&inst.id)
                {
                    *unavailable = Some(inst.resource);
                }
            } else {
                sim.sync_instance(
                    inst.id,
                    inst.resource,
                    age_sec,
                    inst.stop_tick.is_some(),
                    inst.visible,
                    inst.tint,
                    1.0,
                    &inst.points,
                    archive,
                    focus,
                );
            }
            // Active non-released instances that abruptly vanish from snapshots were
            // removed by DESTROY(destroy_immediately=true); soft-stopped & released
            // instances stay in snapshots for their TTL and fade out via EndCap ops.
            sim.set_destroy_on_missing(inst.id, inst.stop_tick.is_none() && !inst.released);
        }

        // 2. Soul Orbs (CItemXP and AssignedSoulOrb) -> real Deadlock spirit_orb_ambient*.vpcf
        let now_sec = clock_sec as f32;
        for pickup in &timeline.pickups {
            let (resource, floating) = match pickup.kind {
                PickupVisualKind::SoulOrb {
                    radius_scale,
                    launch_time,
                    attackable_time,
                    end_attackable_time,
                    launch_num,
                } => (
                    if pickup.team == 3 {
                        SOUL_ORB_SAPPHIRE
                    } else {
                        SOUL_ORB_AMBER
                    },
                    Some((
                        radius_scale,
                        launch_time,
                        attackable_time,
                        end_attackable_time,
                        launch_num,
                    )),
                ),
                PickupVisualKind::AssignedSoulOrb => (
                    if pickup.team == 3 {
                        DROPPED_SOUL_SAPPHIRE
                    } else {
                        DROPPED_SOUL_AMBER
                    },
                    None,
                ),
                _ => continue,
            };
            if use_async_vpk && !archive.has_cached_system_id(resource) {
                missing_systems.push(resource);
                continue;
            }
            let next_pickup = next_frame
                .and_then(|frame| pickup.next_interpolation_sample(&frame.pickups));
            let (src_pos, shrink_progress) =
                interpolate_orb_source_pos(pickup, next_pickup, timeline, next_frame, blend);
            let shrink_scale = (1.0 - shrink_progress * 0.45).max(0.2);

            let launch_mix = floating.map_or(0u64, |(_, _, _, _, n)| u64::from(n) << 18);
            let id = 0x8000_0000_0000_0000u64
                | ((pickup.entity_index as u32 as u64) << 32)
                | (u64::from(pickup.serial) ^ launch_mix);

            if let Some((
                radius_scale,
                launch_time,
                attackable_time,
                end_attackable_time,
                _,
            )) = floating
            {
                let (cp1_z, pop_scale, orb_tint) =
                    soul_orb_attackable_state(now_sec, attackable_time);
                let lifetime = if end_attackable_time > launch_time && launch_time > 0.0 {
                    (end_attackable_time - launch_time).clamp(0.5, 25.0)
                } else {
                    3.0
                };
                let age_sec = if launch_time > 0.0 {
                    (now_sec - launch_time).clamp(0.0, lifetime)
                } else {
                    0.25
                };
                // spirit_orb_ambient*.vpcf reads:
                //   CP1.x = lifetime,
                //   CP1.y = m_flRadius (1.0..2.0),
                //   CP1.z = attackable/shell-dissolve progress (0 = black invul shell, 1 = popped open).
                let cps = [
                    ControlPointSample {
                        binding_current: true,
                        index: 0,
                        position: src_pos,
                        orientation: [0.0, 0.0, 0.0, 1.0],
                    },
                    ControlPointSample {
                        binding_current: true,
                        index: 1,
                        position: [lifetime, radius_scale.clamp(0.6, 2.5), cp1_z],
                        orientation: [0.0, 0.0, 0.0, 1.0],
                    },
                ];
                sim.sync_instance(
                    id,
                    resource,
                    age_sec,
                    false,
                    true,
                    Some(orb_tint),
                    shrink_scale * pop_scale,
                    &cps,
                    archive,
                    focus,
                );
                // CItemXP destroys its ambient glow particle immediately on claim/deny/expire
                // (separate spirit_xp_earned / spirit_xp_denied effects play the burst).
                sim.set_destroy_on_missing(id, true);
            } else {
                let cp0 = [ControlPointSample {
                    binding_current: true,
                    index: 0,
                    position: src_pos,
                    orientation: [0.0, 0.0, 0.0, 1.0],
                }];
                sim.sync_instance(
                    id,
                    resource,
                    0.25,
                    false,
                    true,
                    None,
                    shrink_scale,
                    &cp0,
                    archive,
                    focus,
                );
            }
        }

        // 3. Projectiles: render both an authored model and a particle, if available.
        for (sample, pose) in engine_ref.cadence.rebuild_projectile_poses(timeline) {
            let particle_id = match sample.appearance.particle {
                ProjectileParticle::Native(id) => {
                    claims.get(&id).and_then(|&(_, unavailable)| unavailable)
                }
                other => other.fallback(),
            };
            if let Some(particle_id) = particle_id {
                if use_async_vpk && !archive.has_cached_system_id(particle_id) {
                    missing_systems.push(particle_id);
                } else {
                    let mut cps = [ControlPointSample {
                        binding_current: true,
                        index: 0,
                        position: pose.source_position,
                        orientation: pose.source_rotation().to_array(),
                    }; 4];
                    let mut cp_count = 1;
                    let scalar_cp = |index, position| ControlPointSample {
                        binding_current: true,
                        index,
                        position,
                        orientation: [0.0, 0.0, 0.0, 1.0],
                    };
                    if let Some(radius) = sample.radius {
                        cps[cp_count] =
                            scalar_cp(1, [radius, sample.width.unwrap_or(radius), 0.0]);
                        cp_count += 1;
                    }
                    if let Some(width) = sample.width.or(sample.radius) {
                        cps[cp_count] = scalar_cp(2, [width, 0.0, 0.0]);
                        cps[cp_count + 1] = scalar_cp(3, [width, width, 0.0]);
                        cp_count += 2;
                    }
                    let age_sec = ((timeline.clock - f64::from(sample.visible_since))
                        / TICKS_PER_SECOND) as f32;
                    sim.sync_projectile_instance(
                        &sample,
                        particle_id,
                        age_sec,
                        &cps[..cp_count],
                        focus,
                        || archive.system_by_id(particle_id),
                    );
                }
            }
            if let Some(model_id) = sample.appearance.model
                && let Some(model_path) = archive.model_path_for_id(model_id)
            {
                pending_models.push(PendingModelDraw {
                    model_path: model_path.to_owned(),
                    override_mat: None,
                    tint: [255, 255, 255, 255],
                    alpha_test_cutoff: None,
                    transform: Transform::from_translation(world(pose.source_position))
                        .with_rotation(pose.model_rotation())
                        .with_scale(Vec3::splat(SCALE * sample.scale.unwrap_or(1.0))),
                });
            }
        }

        // 4. Networked CParticleSystem world entities (e.g. air vents fan_wind.vpcf, teleporters).
        // Synced after combat effects & projectiles and distance-culled to active heroes so ambient
        // map systems never evict combat abilities in Grid mode.
        let hero_positions: Vec<[f32; 3]> = timeline
            .shown
            .iter()
            .filter_map(|p| p.as_ref().map(|p| p.position))
            .collect();
        let cull_radius_sq = if focus {
            12_000.0f32 * 12_000.0
        } else {
            6_500.0f32 * 6_500.0
        };
        for inst in &timeline.native_particles {
            if !crate::match_state::particles::is_world_particle_system_id(inst.id) {
                continue;
            }
            if !hero_positions.is_empty()
                && let Some(cp0) = inst.points.first()
            {
                let near_any = hero_positions.iter().any(|hp| {
                    let dx = cp0.position[0] - hp[0];
                    let dy = cp0.position[1] - hp[1];
                    let dz = cp0.position[2] - hp[2];
                    dx * dx + dy * dy + dz * dz <= cull_radius_sq
                });
                if !near_any {
                    continue;
                }
            }
            if use_async_vpk && !archive.has_cached_system_id(inst.resource) {
                missing_systems.push(inst.resource);
                continue;
            }
            let age_sec =
                ((timeline.clock - f64::from(inst.start_tick)) / TICKS_PER_SECOND) as f32;
            sim.sync_instance(
                inst.id,
                inst.resource,
                age_sec.max(0.25),
                inst.stop_tick.is_some(),
                inst.visible,
                inst.tint,
                1.0,
                &inst.points,
                archive,
                focus,
            );
            sim.set_destroy_on_missing(inst.id, true);
        }

        sim.step_all(dt, focus);
    }

    for id in missing_systems {
        engine.queue_async_system(id);
    }

    // Reset all batch geometries
    for slot in engine.batches.values_mut() {
        slot.geo.reset();
    }

    // Ensure textures (and procedural gradients) with per-frame decode budget
    let mut tex_budget = MAX_NEW_TEXTURES_PER_FRAME;
    let mut missing_textures: Vec<(String, Option<Vec<GradientStop>>, bool)> = Vec::new();
    for inst in engine.sim.visible_instances() {
        for sub in &inst.subsystems {
            if sub.particles.is_empty() {
                continue;
            }
            for rend in &sub.def.renderers {
                let (textures, repeat) = match rend {
                    RendererDef::Sprites { textures, .. } => (textures, false),
                    RendererDef::Ropes { textures, .. } | RendererDef::Trails { textures, .. } => {
                        (textures, true)
                    }
                    RendererDef::Models { .. } | RendererDef::Light { .. } => continue,
                };
                let (t0, t1) = select_active_textures(textures);
                for t in [t0, t1].into_iter().flatten() {
                    let eff_rep = repeat && t.gradient_stops.is_none();
                    if engine.lookup_tex_id(&t.path, eff_rep).is_none() {
                        missing_textures.push((
                            t.path.clone(),
                            t.gradient_stops.clone(),
                            eff_rep,
                        ));
                    }
                }
            }
        }
    }
    for (path, stops, repeat) in missing_textures {
        if stops.is_none() && use_async_vpk {
            engine.queue_async_texture(&path, repeat);
            continue;
        }
        if stops.is_none() && tex_budget == 0 {
            continue;
        }
        let _ = engine.ensure_texture_or_gradient(
            &path,
            stops.as_deref(),
            repeat,
            &mut images,
            &mut tex_budget,
        );
    }

    let white_tex = engine.white_texture(&mut images);
    let edge_fade_id = engine.edge_fade_texture_id(&mut images);
    let mut sprite_draws = std::mem::take(&mut engine.scratch_sprites);
    sprite_draws.clear();
    let mut ribbon_draws = std::mem::take(&mut engine.scratch_ribbons);
    ribbon_draws.clear();
    let mut cable_draws = Vec::new();

    // Keep diagnostic ownership out of the hot draw structs and material keys.
    let mut lights = std::mem::take(&mut engine.lights);
    lights.clear();
    let mut audit = engine.batch_audit.take();
    if let Some(audit) = &mut audit {
        audit.begin();
    }
    for inst in engine.sim.visible_instances() {
        let inst_scale = inst.scale_override;
        let inst_tint = inst.tint;
        for (subsystem, sub) in inst.subsystems.iter().enumerate() {
            if sub.particles.is_empty() {
                continue;
            }
            let local_age = (sub.age - sub.delay).max(0.0);
            for (renderer, rend) in sub.def.renderers.iter().enumerate() {
                let source = || ParticleDrawSpan {
                    instance: inst.id,
                    resource: inst.resource,
                    subsystem: subsystem as u32,
                    renderer: renderer as u32,
                    pose_tick: timeline.clock.floor() as i32,
                    first_index: 0,
                    index_count: 0,
                };
                match rend {
                    RendererDef::Light { .. } => lights::collect(&mut lights, inst, sub, rend),
                    RendererDef::Sprites {
                        textures,
                        blend_mode,
                        overbright,
                        add_self,
                        orientation,
                        animation_rate,
                        animation_type,
                        animate_in_fps,
                        radius_scale,
                        alpha_scale,
                        alpha2_field,
                        hsv_shift_cp,
                        color_blend,
                        max_size,
                        start_fade_size,
                        end_fade_size,
                    } => {
                        let (Some(t0), t1) = select_active_textures(textures) else {
                            continue;
                        };
                        let Some(id0) = engine.lookup_tex_id(&t0.path, false) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let (id1, cached1) = if let Some(ti1) = t1 {
                            let Some(idx1) = engine.lookup_tex_id(&ti1.path, false) else {
                                // Wait for t1 mask to finish decoding instead of drawing an unmasked square.
                                continue;
                            };
                            (Some(idx1), engine.tex_slots[idx1 as usize].as_ref())
                        } else {
                            (None, None)
                        };
                        let has_t1 = cached1.is_some() && layer_weight(t1) > 0.0;
                        let tex0_mode = resolve_tex0_mode(t0.channels, cached0.opaque_alpha, has_t1);
                        let tex1_mode = match (t1, cached1) {
                            (Some(ti), Some(c1)) => {
                                resolve_tex1_mode(ti.channels, ti.blend_mode, c1.opaque_alpha)
                            }
                            _ => 0,
                        };
                        let add_self_val = add_self.eval_literal(0.0).clamp(0.0, 2.0);
                        let (max_size_q, start_fade_q, end_fade_q) =
                            quantize_size_params(*max_size, *start_fade_size, *end_fade_size);
                        let key = BatchKey {
                            tex0: id0,
                            tex1: cached1.and(id1),
                            tex0_mode,
                            tex1_mode,
                            layer_weight: layer_weight(t1).to_bits(),
                            blend: *blend_mode,
                            add_self_q: (add_self_val * 10.0).round().clamp(0.0, 10.0) as u8,
                            max_size_q,
                            start_fade_q,
                            end_fade_q,
                        };
                        let mode_f = match orientation {
                            OrientationType::CameraFacing => 0.0,
                            OrientationType::WorldZAligned => 1.0,
                            OrientationType::ScreenZAligned => 3.0,
                            OrientationType::ParticleNormal => 4.0,
                        };
                        let hsv_shift = hsv_shift_cp
                            .map(|cp| inst.cp_positions[cp.min(63) as usize])
                            .unwrap_or(Vec3::ZERO);

                        let second = cached1.is_some_and(|c| c.sequences.len() > 1)
                            && has_second_sequence(&sub.def);
                        for p in &sub.particles {
                            let ctx = p.eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let mut rng = Rng::new(p.seq_index ^ 0x4a1d_932b);
                            let a_scale = alpha_scale.eval(&ctx, &mut rng).clamp(0.0, 4.0);
                            let alpha2 = p.get_scalar(*alpha2_field).clamp(0.0, 2.0);
                            let alpha = (p.alpha * alpha2 * a_scale).clamp(0.0, 1.0);
                            if alpha < 0.005 {
                                continue;
                            }
                            let r_scale = radius_scale.eval(&ctx, &mut rng).max(0.0);
                            let rad = (p.radius * r_scale * inst_scale).min(200.0) * SCALE;
                            if rad < 0.002 {
                                continue;
                            }
                            let (uv0_min, uv0_max) = sample_sheet_uv(
                                &cached0.sequences,
                                p.sequence,
                                p.age,
                                p.age_norm(),
                                *animation_rate,
                                *animation_type,
                                *animate_in_fps,
                                p.get_scalar(38),
                            );
                            let uv0_corners = build_quad_uvs(
                                uv0_min,
                                uv0_max,
                                p.yaw_flip,
                                t0,
                                &ctx,
                                &mut rng,
                            );
                            let uv1_corners = if let Some(ti1) = t1 {
                                let (m1_min, m1_max) = if let Some(c1) = cached1
                                    && !c1.sequences.is_empty()
                                {
                                    sample_sheet_uv(
                                        &c1.sequences,
                                        if second { p.second_sequence } else { p.sequence },
                                        p.age,
                                        p.age_norm(),
                                        *animation_rate,
                                        *animation_type,
                                        *animate_in_fps,
                                        p.get_scalar(38),
                                    )
                                } else {
                                    ([0.0, 0.0], [1.0, 1.0])
                                };
                                build_quad_uvs(m1_min, m1_max, false, ti1, &ctx, &mut rng)
                            } else {
                                [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]
                            };

                            let ob = calibrate_overbright(
                                overbright.eval(&ctx, &mut rng),
                                *blend_mode,
                            );
                            let base_col = p.color * *color_blend * inst_tint;
                            let shifted = apply_hsv_shift(base_col, hsv_shift);
                            let lin = Color::srgb(shifted.x, shifted.y, shifted.z).to_linear();
                            sprite_draws.push((
                                key,
                                SpriteDraw {
                                    center: world(p.pos.to_array()),
                                    mode: mode_f,
                                    normal: world(p.normal.to_array()),
                                    half_w: rad,
                                    half_h: rad,
                                    roll: p.rotation_deg.to_radians(),
                                    uv0_corners,
                                    uv1_corners,
                                    color: [
                                        lin.red * ob,
                                        lin.green * ob,
                                        lin.blue * ob,
                                        alpha,
                                    ],
                                },
                            ));
                        }
                    }
                    RendererDef::Ropes {
                        cable,
                        textures,
                        blend_mode,
                        overbright,
                        add_self,
                        radius_scale,
                        alpha_scale,
                        alpha2_field,
                        hsv_shift_cp,
                        color_blend,
                        texture_v_world_size,
                        texture_v_scroll_rate,
                        ..
                    } => {
                        if sub.particles.len() < 2 {
                            continue;
                        }
                        let (Some(t0), t1) = select_active_textures(textures) else {
                            continue;
                        };
                        let rep0 = t0.gradient_stops.is_none();
                        let Some(id0) = engine.lookup_tex_id(&t0.path, rep0) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let (id1, cached1) = if let Some(ti1) = t1 {
                            let rep1 = ti1.gradient_stops.is_none();
                            let Some(idx1) = engine.lookup_tex_id(&ti1.path, rep1) else {
                                continue;
                            };
                            (Some(idx1), engine.tex_slots[idx1 as usize].as_ref())
                        } else {
                            (None, None)
                        };
                        let auto_edge_fade = cable.is_none() && t1.is_none() && cached0.hard_u_edges;
                        let has_t1 = cached1.is_some() && layer_weight(t1) > 0.0;
                        let tex0_mode = if cable.is_some() {
                            0 // Opaque cable colour maps must not become luminance-keyed masks.
                        } else {
                            resolve_tex0_mode(t0.channels, cached0.opaque_alpha, has_t1)
                        };
                        let (eff_tex1, tex1_mode) = match (t1, cached1) {
                            (Some(ti), Some(c1)) => (
                                id1,
                                resolve_tex1_mode(ti.channels, ti.blend_mode, c1.opaque_alpha),
                            ),
                            _ if auto_edge_fade => (Some(edge_fade_id), 2),
                            _ => (None, 0),
                        };
                        let add_self_val = add_self.eval_literal(0.0).clamp(0.0, 2.0);
                        let key = BatchKey {
                            tex0: id0,
                            tex1: eff_tex1,
                            tex0_mode,
                            tex1_mode,
                            layer_weight: layer_weight(t1).to_bits(),
                            blend: *blend_mode,
                            add_self_q: (add_self_val * 10.0).round().clamp(0.0, 10.0) as u8,
                            max_size_q: 0,
                            start_fade_q: 0,
                            end_fade_q: 0,
                        };
                        let world_v = (*texture_v_world_size * SCALE).max(0.05);
                        let scroll = local_age * *texture_v_scroll_rate;
                        let hsv_shift = hsv_shift_cp
                            .map(|cp| inst.cp_positions[cp.min(63) as usize])
                            .unwrap_or(Vec3::ZERO);

                        if let Some(style) = cable {
                            // A pin missing from this sample is not a request to bridge
                            // the chain to the last frame or the world origin.
                            if !inst.has_pinned_endpoints(&sub.def) {
                                continue;
                            }
                            let points = sub.particles.iter().map(|p| {
                                let ctx = p.eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                                let mut rng = Rng::new(p.seq_index ^ 0x3b71_2e15);
                                let color = eval_particle_rgba(
                                    p, &ctx, &mut rng, *color_blend, inst_tint, hsv_shift,
                                    overbright, *blend_mode, alpha_scale, *alpha2_field,
                                );
                                cables::Point {
                                    center: world(p.pos.to_array()),
                                    radius: p.radius * radius_scale.eval(&ctx, &mut rng) * inst_scale * SCALE,
                                    color,
                                }
                            }).collect();
                            let uv = Vec2::new(style.repeats_circumference, style.repeats_per_segment);
                            if let Some(tube) = cables::Cable::new(points, uv) {
                                cable_draws.push((key, tube, audit.is_some().then(source)));
                            }
                            continue;
                        }
                        let mut dist_acc = 0.0f32;
                        let seg_count = sub.particles.len().saturating_sub(1);
                        let total_segs = seg_count.max(1) as f32;
                        let first_age = sub.particles[0].age;
                        let last_age = sub.particles[sub.particles.len() - 1].age;
                        let has_age_trail = seg_count >= 2 && (first_age - last_age).abs() > 0.02;
                        let oldest_first = first_age > last_age;
                        for (seg_idx, w) in sub.particles.windows(2).enumerate() {
                            let p0 = world(w[0].pos.to_array());
                            let p1 = world(w[1].pos.to_array());
                            let seg_len = p0.distance(p1);
                            if seg_len < 1e-4 {
                                continue;
                            }
                            let v0 = dist_acc / world_v + scroll;
                            dist_acc += seg_len;
                            let v1 = dist_acc / world_v + scroll;
                            let v0_norm = seg_idx as f32 / total_segs;
                            let v1_norm = (seg_idx + 1) as f32 / total_segs;

                            let ctx0 = w[0].eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let ctx1 = w[1].eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let mut rng0 = Rng::new(w[0].seq_index ^ 0x3b71_2e15);
                            let mut rng1 = Rng::new(w[1].seq_index ^ 0x3b71_2e15);

                            let mut c0 = eval_particle_rgba(
                                &w[0],
                                &ctx0,
                                &mut rng0,
                                *color_blend,
                                inst_tint,
                                hsv_shift,
                                overbright,
                                *blend_mode,
                                alpha_scale,
                                *alpha2_field,
                            );
                            let mut c1 = eval_particle_rgba(
                                &w[1],
                                &ctx1,
                                &mut rng1,
                                *color_blend,
                                inst_tint,
                                hsv_shift,
                                overbright,
                                *blend_mode,
                                alpha_scale,
                                *alpha2_field,
                            );
                            if has_age_trail {
                                if oldest_first && seg_idx == 0 {
                                    c0[3] = 0.0;
                                } else if !oldest_first && seg_idx + 1 == seg_count {
                                    c1[3] = 0.0;
                                }
                            }
                            let r0 = radius_scale.eval(&ctx0, &mut rng0).max(0.0);
                            let r1 = radius_scale.eval(&ctx1, &mut rng1).max(0.0);

                            let uv0_corners =
                                build_ribbon_uvs([0.0, v0], [1.0, v1], t0, &ctx0, &mut rng0);
                            let uv1_corners = if let Some(ti1) = t1 {
                                let (rv0, rv1) = if ti1.gradient_stops.is_some() {
                                    (v0_norm, v1_norm)
                                } else {
                                    (v0, v1)
                                };
                                build_ribbon_uvs([0.0, rv0], [1.0, rv1], ti1, &ctx0, &mut rng0)
                            } else {
                                [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
                            };

                            ribbon_draws.push((
                                key,
                                RibbonDraw {
                                    p0,
                                    p1,
                                    w0: (w[0].radius * r0 * inst_scale).min(90.0) * SCALE,
                                    w1: (w[1].radius * r1 * inst_scale).min(90.0) * SCALE,
                                    uv0_corners,
                                    uv1_corners,
                                    c0,
                                    c1,
                                },
                            ));
                        }
                    }
                    RendererDef::Trails {
                        textures,
                        blend_mode,
                        overbright,
                        add_self,
                        animation_rate,
                        animation_type,
                        animate_in_fps,
                        radius_scale,
                        alpha_scale,
                        alpha2_field,
                        hsv_shift_cp,
                        color_blend,
                        max_length,
                        min_length,
                        length_fade_in,
                        length_scale,
                        ignore_dt,
                        constrain_radius_ratio,
                        radius_head_taper,
                        radius_taper,
                        head_alpha_scale,
                        tail_alpha_scale,
                        forward_shift,
                        max_size,
                        start_fade_size,
                        end_fade_size,
                    } => {
                        let (Some(t0), t1) = select_active_textures(textures) else {
                            continue;
                        };
                        let rep0 = t0.gradient_stops.is_none();
                        let Some(id0) = engine.lookup_tex_id(&t0.path, rep0) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let (id1, cached1) = if let Some(ti1) = t1 {
                            let rep1 = ti1.gradient_stops.is_none();
                            let Some(idx1) = engine.lookup_tex_id(&ti1.path, rep1) else {
                                continue;
                            };
                            (Some(idx1), engine.tex_slots[idx1 as usize].as_ref())
                        } else {
                            (None, None)
                        };
                        let auto_edge_fade = t1.is_none() && cached0.hard_u_edges;
                        let has_t1 = cached1.is_some() && layer_weight(t1) > 0.0;
                        let tex0_mode = resolve_tex0_mode(t0.channels, cached0.opaque_alpha, has_t1);
                        let (eff_tex1, tex1_mode) = match (t1, cached1) {
                            (Some(ti), Some(c1)) => (
                                id1,
                                resolve_tex1_mode(ti.channels, ti.blend_mode, c1.opaque_alpha),
                            ),
                            _ if auto_edge_fade => (Some(edge_fade_id), 2),
                            _ => (None, 0),
                        };
                        let add_self_val = add_self.eval_literal(0.0).clamp(0.0, 2.0);
                        let (max_size_q, start_fade_q, end_fade_q) =
                            quantize_size_params(*max_size, *start_fade_size, *end_fade_size);
                        let key = BatchKey {
                            tex0: id0,
                            tex1: eff_tex1,
                            tex0_mode,
                            tex1_mode,
                            layer_weight: layer_weight(t1).to_bits(),
                            blend: *blend_mode,
                            add_self_q: (add_self_val * 10.0).round().clamp(0.0, 10.0) as u8,
                            max_size_q,
                            start_fade_q,
                            end_fade_q,
                        };
                        let hsv_shift = hsv_shift_cp
                            .map(|cp| inst.cp_positions[cp.min(63) as usize])
                            .unwrap_or(Vec3::ZERO);

                        let second = cached1.is_some_and(|c| c.sequences.len() > 1)
                            && has_second_sequence(&sub.def);
                        for p in &sub.particles {
                            let ctx = p.eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let mut rng = Rng::new(p.seq_index ^ 0x6c21_a41f);
                            let a_scale = alpha_scale.eval(&ctx, &mut rng).clamp(0.0, 4.0);
                            let alpha2 = p.get_scalar(*alpha2_field).clamp(0.0, 2.0);
                            let alpha = (p.alpha * alpha2 * a_scale).clamp(0.0, 1.0);
                            if alpha < 0.005 {
                                continue;
                            }
                            let (dir, speed_or_dist) = if p.has_explicit_prev_pos {
                                let delta = p.pos - p.prev_pos;
                                let dlen = delta.length();
                                if dlen < 1e-3 {
                                    continue;
                                }
                                (delta / dlen, dlen)
                            } else {
                                let vel_len = p.vel.length();
                                if vel_len > 1e-3 {
                                    let eff_speed = if *ignore_dt {
                                        // With m_bIgnoreDT=true, Source 2 multiplies per-frame step
                                        // rather than full velocity/sec (60x shorter than vel*trail_len).
                                        vel_len * (1.0 / 60.0)
                                    } else {
                                        vel_len
                                    };
                                    (p.vel / vel_len, eff_speed)
                                } else {
                                    let delta = p.pos - p.prev_pos;
                                    let dlen = delta.length();
                                    if dlen > 1e-3 {
                                        (delta / dlen, dlen)
                                    } else {
                                        continue;
                                    }
                                }
                            };
                            let fade = if *length_fade_in > 1e-4 {
                                (p.age / *length_fade_in).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };
                            let clamped_max = max_length.min(450.0);
                            let clamped_min = min_length.min(clamped_max);
                            let raw_len = if p.has_explicit_prev_pos {
                                speed_or_dist * *length_scale * fade
                            } else {
                                speed_or_dist * p.trail_length * *length_scale * fade
                            };
                            let trail_len = raw_len.clamp(clamped_min, clamped_max);
                            if trail_len < 0.5 {
                                continue;
                            }
                            let head_src = p.pos + dir * (trail_len * *forward_shift);
                            let tail_src = head_src - dir * trail_len;
                            let head = world(head_src.to_array());
                            let tail = world(tail_src.to_array());

                            let r_scale = radius_scale.eval(&ctx, &mut rng).max(0.0);
                            let mut base_w = (p.radius * r_scale * inst_scale).min(90.0) * SCALE;
                            if *constrain_radius_ratio > 0.0 {
                                base_w = base_w.min(trail_len * SCALE * *constrain_radius_ratio);
                            }
                            if base_w < 0.002 {
                                continue;
                            }
                            let w0 = (base_w * radius_head_taper.eval(&ctx, &mut rng).max(0.0))
                                .max(0.001);
                            let w1 =
                                (base_w * radius_taper.eval(&ctx, &mut rng).max(0.0)).max(0.0005);

                            let (uv0_min, uv0_max) = sample_sheet_uv(
                                &cached0.sequences,
                                p.sequence,
                                p.age,
                                p.age_norm(),
                                *animation_rate,
                                *animation_type,
                                *animate_in_fps,
                                p.get_scalar(38),
                            );
                            let uv0_corners =
                                build_ribbon_uvs(uv0_min, uv0_max, t0, &ctx, &mut rng);
                            let uv1_corners = if let Some(ti1) = t1 {
                                let (min, max) = cached1.map_or(([0.0; 2], [1.0; 2]), |c1| {
                                    sample_sheet_uv(
                                        &c1.sequences,
                                        if second { p.second_sequence } else { p.sequence },
                                        p.age,
                                        p.age_norm(),
                                        *animation_rate,
                                        *animation_type,
                                        *animate_in_fps,
                                        p.get_scalar(38),
                                    )
                                });
                                build_ribbon_uvs(min, max, ti1, &ctx, &mut rng)
                            } else {
                                [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
                            };

                            let base_rgba = eval_particle_rgba(
                                p,
                                &ctx,
                                &mut rng,
                                *color_blend,
                                inst_tint,
                                hsv_shift,
                                overbright,
                                *blend_mode,
                                alpha_scale,
                                *alpha2_field,
                            );
                            let head_a = head_alpha_scale.eval(&ctx, &mut rng).clamp(0.0, 2.0);
                            let tail_a = tail_alpha_scale.eval(&ctx, &mut rng).clamp(0.0, 2.0);
                            let c_head = [
                                base_rgba[0],
                                base_rgba[1],
                                base_rgba[2],
                                (base_rgba[3] * head_a).clamp(0.0, 1.0),
                            ];
                            let c_tail = [
                                base_rgba[0],
                                base_rgba[1],
                                base_rgba[2],
                                (base_rgba[3] * tail_a).clamp(0.0, 1.0),
                            ];
                            ribbon_draws.push((
                                key,
                                RibbonDraw {
                                    p0: head,
                                    p1: tail,
                                    w0,
                                    w1,
                                    uv0_corners,
                                    uv1_corners,
                                    c0: c_head,
                                    c1: c_tail,
                                },
                            ));
                        }
                    }
                    RendererDef::Models {
                        models,
                        scale_multiplier,
                        component_scale,
                        ignore_radius,
                        color_blend,
                        alpha_scale,
                        override_material,
                        alpha_test_field,
                    } => {
                        if !engine.sim.should_draw_models(inst) {
                            continue;
                        }
                        let Some(model_path) = models.first() else {
                            continue;
                        };
                        for p in &sub.particles {
                            if pending_models.len() >= MAX_MODEL_ENTITIES {
                                break;
                            }
                            let ctx = p.eval_ctx(local_age, &inst.cp_positions, &inst.cp_speeds);
                            let mut rng = Rng::new(p.seq_index ^ 0x19d4_82b3);
                            let a_scale = alpha_scale.eval(&ctx, &mut rng).clamp(0.0, 4.0);
                            let alpha = (p.alpha * p.alpha2 * a_scale).clamp(0.0, 1.0);
                            if alpha < 0.04 {
                                continue;
                            }
                            let c = (p.color * *color_blend * inst_tint)
                                .clamp(Vec3::ZERO, Vec3::ONE);
                            // Skip purely black untextured FX shells (usually depth/shadow/refract proxies).
                            if c.x + c.y + c.z < 0.04 {
                                continue;
                            }
                            // Source 2 C_OP_RenderModels: m_bIgnoreRadius bypasses particle radius scaling
                            // and renders the model at 1.0x (only instance shrink scale applies).
                            let base_s = if *ignore_radius {
                                (inst_scale * SCALE).clamp(0.0005, 4.0)
                            } else {
                                let sm = scale_multiplier.eval(&ctx, &mut rng).max(0.01);
                                // RenderModel vertices are in Source 2 inches; multiply by SCALE (0.01) directly.
                                (p.radius * sm * inst_scale * SCALE).clamp(0.0005, 4.0)
                            };
                            let cs = component_scale.eval(&ctx, &mut rng);
                            // Map Source (X, Y, Z) component scale into Bevy (X, Z, Y) axes.
                            let scale_vec = Vec3::new(
                                (base_s * cs.x.abs().max(0.01)).clamp(0.0005, 4.0),
                                (base_s * cs.z.abs().max(0.01)).clamp(0.0005, 4.0),
                                (base_s * cs.y.abs().max(0.01)).clamp(0.0005, 4.0),
                            );
                            let rot = if p.rotation_3d.length_squared() > 1e-4 {
                                model_rotation(p.rotation_3d.to_array())
                            } else {
                                Quat::from_rotation_y(p.rotation_deg.to_radians())
                            };
                            let tint = [
                                (c.x * 255.0).round() as u8,
                                (c.y * 255.0).round() as u8,
                                (c.z * 255.0).round() as u8,
                                (alpha * 255.0).round() as u8,
                            ];
                            let alpha_test_cutoff = alpha_test_field
                                .map(|f| p.get_scalar(f).clamp(0.0, 0.95));
                            if let Some(audit) = &mut audit {
                                audit.models.queue(
                                    pending_models.len(),
                                    model_owners::ModelOrigin {
                                        instance: inst.id,
                                        resource: inst.resource,
                                        subsystem: subsystem as u32,
                                        renderer: renderer as u32,
                                        particle: p.seq_index,
                                    },
                                );
                            }
                            pending_models.push(PendingModelDraw {
                                model_path: model_path.clone(),
                                override_mat: override_material.clone(),
                                tint,
                                alpha_test_cutoff,
                                transform: Transform::from_translation(world(p.pos.to_array()))
                                    .with_rotation(rot)
                                    .with_scale(scale_vec),
                            });
                        }
                    }
                }
                if let Some(audit) = &mut audit {
                    audit.queued(
                        source(),
                        sprite_draws.len(),
                        ribbon_draws.len(),
                    );
                }
            }
        }
    }

    let ensure_slot = |key: BatchKey,
                       cell: (i16, i16),
                       engine: &mut NativeParticleEngine,
                       commands: &mut Commands,
                       meshes: &mut Assets<Mesh>,
                       materials: &mut Assets<S2ParticleMaterial>| {
        let batch_id = (key, cell);
        if !engine.batches.contains_key(&batch_id) {
            let mat = engine
                .materials
                .entry(key)
                .or_insert_with(|| {
                    let h0 = engine
                        .tex_slots
                        .get(key.tex0 as usize)
                        .and_then(|o| o.as_ref())
                        .map_or_else(|| white_tex.clone(), |c| c.handle.clone());
                    let h1 = key
                        .tex1
                        .and_then(|i| engine.tex_slots.get(i as usize).and_then(|o| o.as_ref()))
                        .map_or_else(|| white_tex.clone(), |c| c.handle.clone());
                    let blend_f = match key.blend {
                        BlendMode::Alpha => 0.0,
                        BlendMode::Add => 1.0,
                        BlendMode::HalfBlendAdd => 2.0,
                    };
                    materials.add(S2ParticleMaterial {
                        uniforms: ParticleUniforms {
                            params: Vec4::new(
                                f32::from(key.tex0_mode),
                                f32::from(key.tex1_mode),
                                blend_f,
                                f32::from(key.add_self_q) / 10.0,
                            ),
                            size_params: Vec4::new(
                                f32::from(key.max_size_q) / 1000.0,
                                f32::from(key.start_fade_q) / 1000.0,
                                f32::from(key.end_fade_q) / 1000.0,
                                f32::from_bits(key.layer_weight),
                            ),
                        },
                        tex0: h0,
                        tex1: h1,
                        blend: key.blend,
                    })
                })
                .clone();
            let mesh = meshes.add(Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            ));
            let entity = commands
                .spawn((
                    NativeParticleBatch,
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(mat),
                    Transform::IDENTITY,
                    Visibility::Hidden,
                    Aabb::default(),
                ))
                .id();
            // New cells missed the reset above. Start bounds empty, not at world zero.
            let mut geo = BatchGeometry::default();
            geo.reset();
            engine.batches.insert(
                batch_id,
                BatchSlot {
                    entity,
                    mesh,
                    geo,
                    was_visible: false,
                    idle_frames: 0,
                },
            );
        }
    };

    for (ordinal, (key, draw)) in sprite_draws.drain(..).enumerate() {
        let cell = particle_cell(draw.center);
        ensure_slot(key, cell, &mut engine, &mut commands, &mut meshes, &mut materials);
        if let Some(slot) = engine.batches.get_mut(&(key, cell)) {
            let first = slot.geo.indices.len();
            slot.geo.push_quad(
                draw.center,
                draw.mode,
                draw.normal,
                draw.half_w,
                draw.half_h,
                draw.roll,
                draw.uv0_corners,
                draw.uv1_corners,
                draw.color,
            );
            if let Some(audit) = &mut audit {
                audit.emitted(slot, false, ordinal, first);
            }
        }
    }
    engine.scratch_sprites = sprite_draws;

    for (ordinal, (key, draw)) in ribbon_draws.drain(..).enumerate() {
        let cell = particle_cell(draw.p0);
        ensure_slot(key, cell, &mut engine, &mut commands, &mut meshes, &mut materials);
        if let Some(slot) = engine.batches.get_mut(&(key, cell)) {
            let first = slot.geo.indices.len();
            slot.geo.push_ribbon_segment(
                draw.p0,
                draw.p1,
                draw.w0,
                draw.w1,
                draw.uv0_corners,
                draw.uv1_corners,
                draw.c0,
                draw.c1,
            );
            if let Some(audit) = &mut audit {
                audit.emitted(slot, true, ordinal, first);
            }
        }
    }
    engine.scratch_ribbons = ribbon_draws;

    for (key, tube, source) in cable_draws {
        let cell = tube.cell();
        ensure_slot(key, cell, &mut engine, &mut commands, &mut meshes, &mut materials);
        if let Some(slot) = engine.batches.get_mut(&(key, cell)) {
            let first = slot.geo.indices.len();
            tube.emit(&mut slot.geo);
            if let (Some(audit), Some(source)) = (&mut audit, source) {
                audit.attribute(slot, source, first);
            }
        }
    }

    // Flush batch meshes via direct Query mutation and reap idle spatial cells after 180 updates
    // so GPU mesh slabs never grow unboundedly over a 40-minute match.
    const MAX_IDLE_BATCH_FRAMES: u16 = 180;
    let mut stale_keys = Vec::new();
    for (&key, slot) in engine.batches.iter_mut() {
        if slot.geo.indices.is_empty() {
            if slot.was_visible {
                if let Ok((mut vis, _)) = batch_query.get_mut(slot.entity) {
                    vis.set_if_neq(Visibility::Hidden);
                }
                slot.was_visible = false;
            }
            slot.idle_frames = slot.idle_frames.saturating_add(1);
            if slot.idle_frames > MAX_IDLE_BATCH_FRAMES {
                stale_keys.push(key);
            }
        } else if let Some(mesh) = meshes.get_mut(&slot.mesh) {
            slot.geo.write_to_mesh(mesh);
            let bounds = Aabb::from_min_max(slot.geo.min, slot.geo.max);
            if let Ok((mut vis, mut aabb)) = batch_query.get_mut(slot.entity) {
                vis.set_if_neq(Visibility::Visible);
                aabb.set_if_neq(bounds);
            } else {
                // Deferred spawns aren't queryable until this system finishes. Queue
                // the first nonempty batch's visibility and final bounds after its spawn.
                commands.entity(slot.entity).insert((Visibility::Visible, bounds));
            }
            slot.was_visible = true;
            slot.idle_frames = 0;
        } else if let Some(audit) = &mut audit {
            audit.discard(slot.mesh.id());
        }
    }
    engine.lights = lights;
    for key in stale_keys {
        if let Some(slot) = engine.batches.remove(&key) {
            commands.entity(slot.entity).despawn();
            meshes.remove(&slot.mesh);
        }
    }

    // Render 3D model particles with per-path mesh cache & separate material cache (zero VPK re-opens!)
    let mut model_budget = MAX_NEW_MODELS_PER_FRAME;
    let mut used_models = 0usize;
    for (ordinal, draw) in pending_models.drain(..).enumerate() {
        let owner = audit.as_ref().and_then(|a| a.models.queued_owner(ordinal));
        if used_models >= MAX_MODEL_ENTITIES {
            break;
        }
        if use_async_vpk && !engine.model_meshes.contains_key(&draw.model_path) {
            engine.queue_async_model(&draw.model_path);
            continue;
        }
        if !engine.ensure_model_meshes(&draw.model_path, &mut meshes, &mut images, &mut model_budget)
        {
            continue;
        }
        let ov_info = match draw.override_mat.as_deref() {
            Some(m) if use_async_vpk && !engine.override_mats.contains_key(m) => {
                engine.queue_async_override_mat(m);
                continue;
            }
            Some(m) => {
                let ov = engine.get_override_mat(m, &mut images, &mut tex_budget);
                Some((
                    ov.tex.clone(),
                    ov.color,
                    ov.additive,
                    ov.translucent,
                    ov.alpha_test,
                    ov.double_sided,
                ))
            }
            None => None,
        };
        let Some(parts_len) = engine
            .model_meshes
            .get(&draw.model_path)
            .and_then(|o| o.as_ref())
            .map(Vec::len)
        else {
            continue;
        };
        let tint_lin = Color::srgb_u8(draw.tint[0], draw.tint[1], draw.tint[2]).to_linear();
        let tint_a = (f32::from(draw.tint[3]) / 255.0).clamp(0.05, 1.0);

        for pi in 0..parts_len {
            if used_models >= MAX_MODEL_ENTITIES {
                break;
            }
            let (mesh_h, base_tex, bcf, is_blend, is_mask) = {
                let p = &engine.model_meshes[&draw.model_path].as_ref().unwrap()[pi];
                (
                    p.mesh.clone(),
                    p.base_tex.clone(),
                    p.base_color_factor,
                    p.is_blend,
                    p.is_mask,
                )
            };
            let (tex, color_rgb, alpha, blend_kind, mask_cutoff, double_sided) = match &ov_info {
                Some((ov_tex, ov_col, ov_add, ov_trans, ov_alpha_test, ov_double_sided)) => {
                    let c = ov_col.unwrap_or(Vec3::ONE);
                    let rgb = [
                        c.x * tint_lin.red,
                        c.y * tint_lin.green,
                        c.z * tint_lin.blue,
                    ];
                    let resolved_tex = ov_tex.clone().or(base_tex);
                    if *ov_add {
                        (
                            resolved_tex,
                            rgb,
                            (tint_a * 0.85).clamp(0.05, 1.0),
                            2u8,
                            0.0f32,
                            true,
                        )
                    } else if let Some(ref_cutoff) = *ov_alpha_test {
                        let cutoff = draw.alpha_test_cutoff.unwrap_or(ref_cutoff).clamp(0.0, 0.95);
                        (resolved_tex, rgb, 1.0, 3u8, cutoff, *ov_double_sided)
                    } else if *ov_trans {
                        (
                            resolved_tex,
                            rgb,
                            (tint_a * 0.55).clamp(0.05, 1.0),
                            1u8,
                            0.0f32,
                            true,
                        )
                    } else if tint_a >= 0.92 {
                        // Opaque pbr.vfx particle model (e.g. generic_soul_orb.vmat):
                        // render opaque with depth write so outer shells/glows never Z-flicker.
                        (resolved_tex, rgb, 1.0, 0u8, 0.0f32, *ov_double_sided)
                    } else {
                        (resolved_tex, rgb, tint_a, 1u8, 0.0f32, *ov_double_sided)
                    }
                }
                None => {
                    let has_tex = base_tex.is_some();
                    let a = if has_tex {
                        (bcf[3] * tint_a).clamp(0.05, 1.0)
                    } else {
                        (bcf[3] * tint_a * 0.45).clamp(0.05, 0.45)
                    };
                    let (bk, cutoff) = if let Some(c) = is_mask {
                        (3u8, c)
                    } else if !has_tex || is_blend || a < 0.98 {
                        (1u8, 0.0f32)
                    } else {
                        (0u8, 0.0f32)
                    };
                    (
                        base_tex,
                        [
                            bcf[0] * tint_lin.red,
                            bcf[1] * tint_lin.green,
                            bcf[2] * tint_lin.blue,
                        ],
                        a,
                        bk,
                        cutoff,
                        bk == 1,
                    )
                }
            };
            let mask_cutoff_q = if blend_kind == 3 {
                (mask_cutoff.clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                0
            };
            let mat_key = ModelMatKey {
                tex_id: tex.as_ref().map(Handle::id),
                color_q: [
                    (color_rgb[0].clamp(0.0, 1.0) * 15.0).round() as u8,
                    (color_rgb[1].clamp(0.0, 1.0) * 15.0).round() as u8,
                    (color_rgb[2].clamp(0.0, 1.0) * 15.0).round() as u8,
                    (alpha * 15.0).round() as u8,
                ],
                blend_kind,
                mask_cutoff_q,
                double_sided,
            };
            let mat_h = engine
                .model_mats
                .entry(mat_key)
                .or_insert_with(|| {
                    let alpha_mode = match blend_kind {
                        3 => AlphaMode::Mask(f32::from(mask_cutoff_q) / 255.0),
                        2 => AlphaMode::Add,
                        1 => AlphaMode::Blend,
                        _ => AlphaMode::Opaque,
                    };
                    std_mats.add(StandardMaterial {
                        base_color: Color::linear_rgba(
                            color_rgb[0],
                            color_rgb[1],
                            color_rgb[2],
                            alpha,
                        ),
                        base_color_texture: tex,
                        alpha_mode,
                        unlit: true,
                        cull_mode: if double_sided {
                            None
                        } else {
                            Some(Face::Back)
                        },
                        ..default()
                    })
                })
                .clone();

            let audit_mesh = owner.and_then(|_| {
                let mesh = meshes.get(&mesh_h)?;
                if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
                    return None;
                }
                let count = u32::try_from(mesh.try_indices_option().ok()??.len()).ok()?;
                Some((mesh_h.id(), count))
            });
            let applied_entity = if let Some(&entity) = engine.model_pool.get(used_models) {
                if let Ok((mut tf, mut vis, mut m3d, mut mat3d)) = model_query.get_mut(entity) {
                    tf.set_if_neq(draw.transform);
                    vis.set_if_neq(Visibility::Visible);
                    m3d.set_if_neq(Mesh3d(mesh_h));
                    mat3d.set_if_neq(MeshMaterial3d(mat_h));
                    Some(entity)
                } else {
                    None
                }
            } else {
                let entity = commands
                    .spawn((
                        NativeParticleModel,
                        Mesh3d(mesh_h),
                        MeshMaterial3d(mat_h),
                        draw.transform,
                        Visibility::Visible,
                    ))
                    .id();
                engine.model_pool.push(entity);
                Some(entity)
            };
            if let (Some(audit), Some(origin), Some((mesh, index_count)), Some(main_entity)) =
                (&mut audit, owner, audit_mesh, applied_entity)
            {
                audit.models.installed(model_owners::ModelOwnerPart {
                    origin,
                    main_entity,
                    mesh,
                    index_count,
                });
            }
            used_models += 1;
        }
    }
    pending_models.clear();
    engine.scratch_models = pending_models;
    for &entity in engine.model_pool.iter().skip(used_models) {
        if let Ok((_, mut vis, _, _)) = model_query.get_mut(entity) {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if let Some(audit) = &mut audit
        && timeline.clock.is_finite()
    {
        audit.models.publish(timeline.particle_stamp(), timeline.clock.floor() as i32);
    }
    engine.batch_audit = audit;

    // Real draws always request their assets first. Spend only idle slots
    // on already-buffered Live frames, without spawning or advancing effects.
    if use_async_vpk
        && dt > 0.
        && !engine.cadence.cut
        && previous_rebuild_clock.is_some_and(|last| clock_sec > last && clock_sec - last <= 3.)
    {
        use crate::match_state::projectiles::ProjectileAsset::{Model, System};
        let pending = engine.pending_systems.len()
            + engine.pending_models.len()
            + engine.pending_textures.len()
            + engine.pending_overrides.len();
        let free_slots = 2usize.saturating_sub(pending);
        if free_slots != 0 {
            timeline.prewarm_projectiles(free_slots, |asset| match asset {
                System(id) => {
                    if engine.archive.as_ref().is_none_or(|a| a.has_cached_system_id(id)) {
                        return false;
                    }
                    engine.queue_async_system(id)
                }
                Model(id) => {
                    let Some(path) = engine.archive.as_ref().and_then(|a| a.model_path_for_id(id)) else {
                        return false;
                    };
                    if engine.model_meshes.contains_key(path) || engine.pending_models.contains(path) {
                        return false;
                    }
                    let owned = path.to_owned();
                    engine.queue_async_model(&owned)
                }
            });
        }
    }
}

/// Compute `(cp1_z, pop_scale, tint_srgb)` for a flying `CItemXP` soul orb
/// from its replicated `m_flAttackableTime`:
/// - Before `attackable_time`: invulnerable black state (`cp1_z = 0.0` keeps the Voronoi
///   shell `$ALPHATEST = 0.0` solid black and hides the flash; dark tint mutes the inner
///   glow; compact `0.80x` scale).
/// - At `attackable_time`: pops open (`cp1_z: 0 -> 1`, scale overshoots `0.80 -> 1.15 -> 1.0`,
///   tint opens to `[255, 255, 255]` revealing the orange/teal core and pop flash).
pub(crate) fn soul_orb_attackable_state(now: f32, attackable_time: f32) -> (f32, f32, [u8; 3]) {
    if attackable_time <= 0.0 {
        return (1.0, 1.0, [255, 255, 255]);
    }
    if now < attackable_time {
        return (0.0, 0.80, [42, 42, 46]);
    }
    let elapsed = (now - attackable_time).max(0.0);
    let t = (elapsed / 0.10).clamp(0.0, 1.0);
    let pop_scale = if elapsed < 0.08 {
        let u = elapsed / 0.08;
        0.80 + (1.15 - 0.80) * (1.0 - (1.0 - u) * (1.0 - u))
    } else if elapsed < 0.20 {
        let u = (elapsed - 0.08) / 0.12;
        1.15 + (1.0 - 1.15) * (u * u * (3.0 - 2.0 * u))
    } else {
        1.0
    };
    let lerp_u8 = |a: u8, b: u8| -> u8 {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    let tint = [lerp_u8(42, 255), lerp_u8(42, 255), lerp_u8(46, 255)];
    (t, pop_scale, tint)
}

/// Interpolate a soul orb's Source 2 world position across frames and vacuum pull
/// (matching `scene/pickups.rs::interpolate_pickup_pos`).
fn interpolate_orb_source_pos(
    pickup: &WorldPickup,
    next_pickup: Option<&WorldPickup>,
    timeline: &Timeline,
    next: Option<&Frame>,
    blend: f32,
) -> ([f32; 3], f32) {
    let base = Vec3::from_array(pickup.position);
    let base_pos = next_pickup.map_or(base, |n| base.lerp(Vec3::from_array(n.position), blend));

    let Some(vac) = pickup.vacuum else {
        return (base_pos.to_array(), 0.0);
    };
    let next_elapsed = next_pickup
        .and_then(|n| n.vacuum)
        .filter(|n| n.target_handle == vac.target_handle && n.elapsed >= vac.elapsed)
        .map_or(vac.elapsed, |n| n.elapsed);
    let elapsed = vac.elapsed + (next_elapsed - vac.elapsed) * blend;
    let t = (elapsed / 0.50).clamp(0.0, 1.0);
    let pull = t * t * (3.0 - 2.0 * t);

    let mut target = Vec3::from_array(vac.target_position);
    if let Some(slot) = timeline.pickup_carrier(vac.target_handle)
        && let Some(cur_p) = timeline.shown[slot].as_ref()
    {
        let np = next.and_then(|f| {
            f.players.iter().find(|p| {
                p.same_actor(cur_p) && p.alive() && !p.hidden
            })
        });
        target = if let Some(np) = np {
            Vec3::from_array(cur_p.position).lerp(Vec3::from_array(np.position), blend)
        } else {
            Vec3::from_array(cur_p.position)
        };
    }
    target.z += 48.0;
    let lift_z = (t * std::f32::consts::PI).sin().max(0.0) * 42.0;
    let mut pos = base_pos.lerp(target, pull);
    pos.z += lift_z;
    let shrink_progress = (elapsed / 0.55).clamp(0.0, 1.0);
    (pos.to_array(), shrink_progress)
}

struct SpriteDraw {
    center: Vec3,
    mode: f32,
    normal: Vec3,
    half_w: f32,
    half_h: f32,
    roll: f32,
    uv0_corners: [[f32; 2]; 4],
    uv1_corners: [[f32; 2]; 4],
    color: [f32; 4],
}

struct RibbonDraw {
    p0: Vec3,
    p1: Vec3,
    w0: f32,
    w1: f32,
    uv0_corners: [[f32; 2]; 4],
    uv1_corners: [[f32; 2]; 4],
    c0: [f32; 4],
    c1: [f32; 4],
}

pub(crate) fn quantize_size_params(max_size: f32, start_fade: f32, end_fade: f32) -> (u16, u16, u16) {
    let max_q = if max_size > 0.0 && max_size < 1.0 {
        (max_size * 1000.0).round().clamp(1.0, 999.0) as u16
    } else {
        0
    };
    // Source 2 allows start_fade == 0.0 (e.g. zipline_bullet_safe_buff_symbol: 0.0 -> 0.15).
    let (sf_q, ef_q) = if start_fade >= 0.0 && end_fade > start_fade && end_fade < 10.0 {
        let sf = (start_fade * 1000.0).round().clamp(0.0, 65534.0) as u16;
        let ef = (end_fade * 1000.0).round().clamp(f32::from(sf) + 1.0, 65535.0) as u16;
        (sf, ef)
    } else {
        (0, 0)
    };
    (max_q, sf_q, ef_q)
}

fn transform_uv(
    u: f32,
    v: f32,
    scale: [f32; 2],
    off: [f32; 2],
    rot_deg: f32,
) -> [f32; 2] {
    let (ru, rv) = if rot_deg.abs() > 0.5 {
        let rad = rot_deg.to_radians();
        let (s, c) = rad.sin_cos();
        let du = u - 0.5;
        let dv = v - 0.5;
        (du * c - dv * s + 0.5, du * s + dv * c + 0.5)
    } else {
        (u, v)
    };
    [ru * scale[0] + off[0], rv * scale[1] + off[1]]
}

fn build_quad_uvs(
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    flip_u: bool,
    ti: &TextureInput,
    ctx: &EvalCtx<'_>,
    rng: &mut Rng,
) -> [[f32; 2]; 4] {
    let (u0, u1) = if flip_u {
        (uv_max[0], uv_min[0])
    } else {
        (uv_min[0], uv_max[0])
    };
    let off = [
        ti.uv_offset[0].eval(ctx, rng),
        ti.uv_offset[1].eval(ctx, rng),
    ];
    let raw = [
        [u0, uv_max[1]],
        [u1, uv_max[1]],
        [u1, uv_min[1]],
        [u0, uv_min[1]],
    ];
    let mut out = [[0.0f32; 2]; 4];
    for i in 0..4 {
        out[i] = transform_uv(raw[i][0], raw[i][1], ti.uv_scale, off, ti.uv_rotation_deg);
    }
    out
}

fn build_ribbon_uvs(
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    ti: &TextureInput,
    ctx: &EvalCtx<'_>,
    rng: &mut Rng,
) -> [[f32; 2]; 4] {
    let off = [
        ti.uv_offset[0].eval(ctx, rng),
        ti.uv_offset[1].eval(ctx, rng),
    ];
    let raw = [
        [uv_min[0], uv_min[1]],
        [uv_max[0], uv_min[1]],
        [uv_max[0], uv_max[1]],
        [uv_min[0], uv_max[1]],
    ];
    let mut out = [[0.0f32; 2]; 4];
    for i in 0..4 {
        out[i] = transform_uv(raw[i][0], raw[i][1], ti.uv_scale, off, ti.uv_rotation_deg);
    }
    out
}

pub(crate) fn resolve_tex0_mode(ch: ChannelMix, opaque_alpha: bool, has_t1: bool) -> u8 {
    match ch {
        ChannelMix::Rgb => {
            if has_t1 {
                1
            } else if opaque_alpha {
                4
            } else {
                1
            }
        }
        ChannelMix::Alpha | ChannelMix::AlphaOrLum => {
            if opaque_alpha {
                8
            } else {
                2
            }
        }
        ChannelMix::RedAsAlpha => 3,
        ChannelMix::BlueAsAlpha => 5,
        ChannelMix::GreenAsAlpha => 6,
        ChannelMix::RgbAlpha => {
            // Preserve texture alpha channel when present so white-RGB radial-alpha sprites
            // (particle_ring_blur, smoke_wispy, etc.) never render as opaque squares.
            if opaque_alpha { 4 } else { 7 }
        }
        ChannelMix::Rgba => {
            if opaque_alpha { 4 } else { 0 }
        }
    }
}

pub(crate) fn resolve_tex1_mode(
    ch: ChannelMix,
    blend_mode: TextureBlendMode,
    opaque_alpha: bool,
) -> u8 {
    let base = match ch {
        ChannelMix::Alpha | ChannelMix::AlphaOrLum => {
            if opaque_alpha {
                8
            } else {
                2
            }
        }
        ChannelMix::RedAsAlpha => 3,
        ChannelMix::BlueAsAlpha => 5,
        ChannelMix::GreenAsAlpha => 6,
        ChannelMix::RgbAlpha => {
            if opaque_alpha { 4 } else { 7 }
        }
        ChannelMix::Rgba | ChannelMix::Rgb => {
            if opaque_alpha { 4 } else { 1 }
        }
    };
    let op_offset = match blend_mode {
        TextureBlendMode::Multiply => 0,
        TextureBlendMode::Subtract => 16,
        TextureBlendMode::Add => 32,
        TextureBlendMode::Mod2x => 48,
        TextureBlendMode::Replace => 64,
    };
    base + op_offset
}

/// Only consume the second sequence when the compiled graph drives it. A zero
/// value can be an authored frame; never test the sampled index for truthiness.
fn has_second_sequence(def: &CompiledSystem) -> bool {
    use super::archive::{InitDef, OpDef};
    def.constant_second_sequence != 0
        || def.initializers.iter().any(|op| matches!(
            op, InitDef::RandomSequence { second: true, .. } | InitDef::InitFloat { field: 13, .. }
        ))
        || def.operators.iter().any(|op| matches!(op.op, OpDef::SetFloat { field: 13, .. }))
}

fn layer_weight(texture: Option<&TextureInput>) -> f32 {
    // Implicit edge fades are full strength, as are authored default layers.
    texture.map_or(1.0, |t| if t.blend.is_finite() { t.blend.clamp(0., 1.) } else { 1. })
}

#[cfg(test)]
mod texture_layer_tests;

#[allow(clippy::too_many_arguments)]
fn sample_sheet_uv(
    sequences: &[SpriteSheetSequence],
    sequence: u32,
    age: f32,
    age_norm: f32,
    animation_rate: f32,
    animation_type: AnimationType,
    animate_in_fps: bool,
    manual_frame: f32,
) -> ([f32; 2], [f32; 2]) {
    if sequences.is_empty() {
        return ([0.0, 0.0], [1.0, 1.0]);
    }
    let seq = &sequences[(sequence as usize) % sequences.len()];
    if seq.frames.is_empty() {
        return ([0.0, 0.0], [1.0, 1.0]);
    }
    let n = seq.frames.len();
    let frame_idx = if n == 1 {
        0
    } else {
        match animation_type {
            AnimationType::ManualFrames => (manual_frame.max(0.0).floor() as usize) % n,
            AnimationType::FitLifetime => {
                let t = (age_norm * animation_rate.max(0.01)).clamp(0.0, 0.9999);
                ((t * n as f32) as usize).min(n - 1)
            }
            AnimationType::FixedRate => {
                if animate_in_fps {
                    ((age * animation_rate.max(0.0)) as usize) % n
                } else {
                    let t = (age * animation_rate.max(0.0)).fract();
                    ((t * n as f32) as usize).min(n - 1)
                }
            }
        }
    };
    let f = &seq.frames[frame_idx];
    (f.cropped_min, f.cropped_max)
}

/// Map Source 2 `m_flOverbrightFactor` (authored for Deadlock's auto-exposed HDR pipeline,
/// commonly 2..10+) into our fixed-exposure linear HDR space so single flashes glow cleanly
/// and stacked additive pickups (e.g. 3..5x `spirit_xp_earned`) do not clip into giant blobs.
pub(crate) fn calibrate_overbright(raw: f32, blend_mode: BlendMode) -> f32 {
    let r = raw.max(0.1);
    let compressed = if r <= 1.0 {
        r
    } else {
        1.0 + (r - 1.0).ln_1p() * 0.18
    };
    match blend_mode {
        BlendMode::Add => (compressed * 0.62).min(0.95),
        BlendMode::HalfBlendAdd => (compressed * 0.85).min(1.25),
        BlendMode::Alpha => compressed.min(1.30),
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_particle_rgba(
    p: &SimParticle,
    ctx: &EvalCtx<'_>,
    rng: &mut Rng,
    color_blend: Vec3,
    inst_tint: Vec3,
    hsv_shift: Vec3,
    overbright: &FloatExpr,
    blend_mode: BlendMode,
    alpha_scale: &FloatExpr,
    alpha2_field: u32,
) -> [f32; 4] {
    let base_c = p.color * color_blend * inst_tint;
    let shifted = apply_hsv_shift(base_c, hsv_shift);
    let lin = Color::srgb(shifted.x, shifted.y, shifted.z).to_linear();
    let ob = calibrate_overbright(overbright.eval(ctx, rng), blend_mode);
    let a_scale = alpha_scale.eval(ctx, rng).clamp(0.0, 4.0);
    let alpha2 = p.get_scalar(alpha2_field).clamp(0.0, 2.0);
    [
        lin.red * ob,
        lin.green * ob,
        lin.blue * ob,
        (p.alpha * alpha2 * a_scale).clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod batch_visibility_tests;

#[cfg(test)]
mod archive_worker_tests;
#[cfg(all(test, windows))]
mod effect_test;

#[cfg(test)]
mod bullet_visibility_tests;

#[cfg(test)]
mod projectile_cadence_tests {
    use super::{Frame, ParticleCadence, TICKS_PER_SECOND, Timeline};
    use crate::{
        match_state::projectiles::{Projectile, ProjectileAppearance, ProjectileParticle},
        perf::{PerformanceSettings, TileCadence},
    };

    const SHOT: Projectile = Projectile {
        entity_index: 19,
        serial: 5,
        visible_since: 4229,
        appearance: ProjectileAppearance {
            model: Some(1),
            particle: ProjectileParticle::Fallback(2),
        },
        position: [10., 0., 0.],
        rotation: None,
        scale: None,
        radius: None,
        width: None,
    };

    pub(super) fn frame(tick: i32, shot: Option<Projectile>) -> Frame {
        Frame {
            tick,
            players: vec![],
            effects: vec![],
            objectives: vec![],
            projectiles: shot.into_iter().collect(),
            world_props: vec![],
            links: vec![],
            native_particles: vec![],
            world_effects: vec![],
            pickups: vec![],
            urns: vec![],
            urn_return: None,
            rifts: vec![],
            match_time_secs: None,
        }
    }

    #[test]
    fn short_shot_rebuilds_on_launch_and_retirement_not_motion() {
        let moved = Projectile {
            position: [20., 0., 0.],
            rotation: Some([10., 20., 30.]),
            ..SHOT
        };
        let frames = vec![
            frame(4228, None),
            frame(4229, Some(SHOT)),
            frame(4230, Some(moved)),
            frame(4231, None),
        ];
        let step = PerformanceSettings::new(Some(60), TileCadence::Low).particle_sim_step();
        let mut cadence = ParticleCadence::default();
        let mut timeline = Timeline::new(frames.clone());
        for (tick, due) in [(4228, true), (4229, true), (4230, false), (4231, true)] {
            timeline.advance(1. / TICKS_PER_SECOND, true);
            assert_eq!(timeline.last_tick, Some(tick));
            assert_eq!(cadence.begin_rebuild(&timeline, step, false).is_some(), due);
        }

        // At this 60 Hz phase only one update ever sees the shot.
        for preset in [TileCadence::Balanced, TileCadence::Low] {
            let step = PerformanceSettings::new(Some(60), preset).particle_sim_step();
            let mut cadence = ParticleCadence::default();
            let mut timeline = Timeline::new(frames.clone());
            timeline.clock = 4228.95;
            for (dt, tick) in [(0., 4228), (1. / 60., 4230), (1. / 60., 4231)] {
                timeline.advance(dt, true);
                assert_eq!(timeline.last_tick, Some(tick));
                assert_eq!(
                    cadence.begin_rebuild(&timeline, step, false),
                    Some(timeline.clock / TICKS_PER_SECOND)
                );
            }
        }
    }

    #[test]
    fn paused_relatch_and_one_tick_rewind_restart_scope_without_forcing_forward_frames() {
        let step = PerformanceSettings::new(Some(60), TileCadence::Low).particle_sim_step();
        let mut cadence = ParticleCadence::default();
        let mut timeline = Timeline::new(Vec::new());
        timeline.clock = 4230.;
        let mut sample = frame(4230, None);
        sample.native_particles.push(crate::match_state::particles::NativeParticleInstance {
            id: 21, resource: 45, start_tick: 4230, released: false,
            stop_tick: None, visible: true, tint: None, points: vec![],
        });
        timeline.latch(&sample);
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        assert_eq!(cadence.rebuild_stamp, Some(timeline.particle_stamp()));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_none());
        sample.native_particles.clear();
        timeline.latch(&sample);
        assert_ne!(cadence.rebuild_stamp, Some(timeline.particle_stamp()));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        assert!(!cadence.cut);
        let mut next = frame(4231, None);
        timeline.clock += 1.;
        timeline.latch(&next);
        assert!(cadence.begin_rebuild(&timeline, step, false).is_none());
        // A pause may occur just after the cadence skipped this snapshot.
        // Consume it once even if no different latch ever comes in.
        assert_ne!(cadence.rebuild_stamp, Some(timeline.particle_stamp()));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        assert_eq!(cadence.rebuild_stamp, Some(timeline.particle_stamp()));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_none());
        timeline.clock = 4229.;
        next.tick = 4229;
        timeline.latch(&next);
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        assert!(cadence.cut);

        timeline.reset(crate::match_state::Source::Live);
        timeline.clock = 4229.;
        timeline.latch(&next);
        assert_ne!(cadence.rebuild_stamp, Some(timeline.particle_stamp()));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        assert!(cadence.cut);
    }

    #[test]
    fn equal_count_replacements_bypass_cadence_even_while_paused() {
        let step = PerformanceSettings::new(Some(60), TileCadence::Low).particle_sim_step();
        let mut timeline = Timeline::new(Vec::new());
        timeline.clock = 4230.;
        let mut cadence = ParticleCadence::default();
        timeline.latch(&frame(4230, Some(SHOT)));
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        for shot in [
            Projectile {
                entity_index: 20,
                ..SHOT
            },
            Projectile { serial: 6, ..SHOT },
            Projectile {
                visible_since: 4230,
                ..SHOT
            },
            Projectile {
                appearance: ProjectileAppearance {
                    model: Some(3),
                    ..SHOT.appearance
                },
                ..SHOT
            },
            Projectile {
                appearance: ProjectileAppearance {
                    particle: ProjectileParticle::Fallback(4),
                    ..SHOT.appearance
                },
                ..SHOT
            },
        ] {
            timeline.latch(&frame(4230, Some(shot)));
            assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
            assert!(cadence.begin_rebuild(&timeline, step, false).is_none());
            timeline.latch(&frame(4230, Some(SHOT)));
            assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        }
        assert!(cadence.begin_rebuild(&timeline, step, true).is_some());
        timeline.clock += 5.;
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
        timeline.clock -= TICKS_PER_SECOND;
        assert!(cadence.begin_rebuild(&timeline, step, false).is_some());
    }
}
