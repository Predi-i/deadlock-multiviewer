use crate::{
    SLOT_COUNT,
    animation::ag2::apply::{Ag2DirectNode, Ag2DirectSkin, Ag2RigBinding},
    cameras::{
        ATLAS_COLS, ATLAS_ROWS, ATLAS_TILE_H, ATLAS_TILE_W, AtlasSlotActive, GridAtlasTarget,
        Preview,
    },
    director::Director,
    grid_material::{GridActorMaterial, GridUnitMaterial, fog_range_for},
    match_state::{ParticleStamp, Source, projectiles::ProjectileKey},
    particles::{
        NativeParticleEngine, archive::BlendMode, material::S2ParticleMaterial,
        render::{ProjectilePresentation, lights},
    },
    perf::{ALL_SLOTS_MASK, PerformanceSettings, TileCadence, dm_profile_enabled},
    preview_clusters::{
        ClusterCandidateGpu, ClusterCullData, ClusterExtractState, ClusterGpuState,
        ClusterRenderKind, compute_pvs_words, frustum_intersects_world_aabb,
    },
    scene::{actors::health::Bar as HealthBar, map::MidtownReady, particle_material::ParticleMaterial},
    spatial::{SCALE, world},
};
use bevy::{
    asset::{load_internal_asset, uuid_handle},
    camera::{
        Exposure,
        primitives::{Aabb, Frustum, Sphere},
        visibility::RenderLayers,
    },
    math::Affine3A,
    mesh::{
        MeshVertexBufferLayoutRef, PrimitiveTopology, VertexBufferLayout,
        skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    },
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        diagnostic::RecordDiagnostics,
        graph::CameraDriverLabel,
        mesh::{RenderMesh, RenderMeshBufferInfo, allocator::MeshAllocator},
        render_asset::RenderAssets,
        render_graph::{Node, NodeRunError, RenderGraph, RenderGraphContext, RenderLabel},
        render_resource::{
            AddressMode, BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
            BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation, BlendState,
            Buffer, BufferDescriptor, BufferId, BufferInitDescriptor, BufferUsages,
            CachedComputePipelineId, CachedRenderPipelineId, ColorTargetState, ColorWrites,
            CompareFunction, ComputePassDescriptor, ComputePipelineDescriptor, DepthStencilState,
            Extent3d, Face, FilterMode, FragmentState, IndexFormat, LoadOp, MultisampleState,
            Operations, PipelineCache, PrimitiveState, RenderPassColorAttachment,
            RenderPassDepthStencilAttachment, RenderPassDescriptor, RenderPipelineDescriptor,
            Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages, SpecializedRenderPipeline,
            SpecializedRenderPipelines, StorageTextureAccess, StoreOp, Texture, TextureDescriptor,
            TextureDimension, TextureFormat, TextureSampleType, TextureUsages, TextureView,
            TextureViewDescriptor, VertexAttribute, VertexState, VertexStepMode,
            binding_types::{
                sampler, storage_buffer_read_only_sized, storage_buffer_sized, texture_2d,
                texture_2d_array, texture_cube, texture_depth_2d, texture_storage_2d,
                uniform_buffer_sized,
            },
        },
        renderer::{RenderContext, RenderDevice, RenderQueue},
        settings::WgpuFeatures,
        storage::{GpuShaderStorageBuffer, ShaderStorageBuffer},
        texture::GpuImage,
    },
    shader::Shader,
    tasks::ComputeTaskPool,
};
use bytemuck::{bytes_of, cast_slice};
use std::{
    collections::HashMap,
    num::NonZeroU64,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering},
    },
};

#[path = "grid_atlas_cue_audit.rs"]
mod cue_audit;
use crate::diagnostics::model_cue::GridModelOwners;
#[path = "grid_atlas_mesh_audit.rs"]
mod mesh_audit;

const GRID_ATLAS_SHADER: Handle<Shader> = uuid_handle!("9f2a1010-4b23-4d91-9b10-12a345678901");
const GRID_HIZ_SHADER: Handle<Shader> = uuid_handle!("9f2a1010-4b23-4d91-9b10-12a345678902");
const HIZ_TILE_W: u32 = 256;
const HIZ_TILE_H: u32 = 128;
const HIZ_MIPS: u32 = 7;
const HIZ_ATLAS_W: u32 = HIZ_TILE_W * ATLAS_COLS;
const HIZ_ATLAS_H: u32 = HIZ_TILE_H * ATLAS_ROWS;
const HIZ_PARAMS_BYTES: usize = 32 + SLOT_COUNT * 64;
const MODE_STATIC_LIT: u8 = 0;
const MODE_SKINNED_LIT: u8 = 1;
const MODE_BAKED_UNIT_LIT: u8 = 2;
const MODE_UNLIT: u8 = 3;
const MODE_PARTICLE: u8 = 4;
const MODE_S2_PARTICLE: u8 = 5;

const ALPHA_OPAQUE: u8 = 0;
const ALPHA_MASK: u8 = 1;
const ALPHA_BLEND: u8 = 2;
const ALPHA_PREMULT: u8 = 3;
const ALPHA_ADD: u8 = 4;

fn atlas_hdr_format(render_device: &RenderDevice) -> TextureFormat {
    if render_device
        .features()
        .contains(WgpuFeatures::RG11B10UFLOAT_RENDERABLE)
    {
        TextureFormat::Rg11b10Ufloat
    } else {
        TextureFormat::Rgba16Float
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct GridAtlasNodeLabel;

#[derive(Resource, Clone, Default)]
pub(crate) struct GridAtlasStats(pub(crate) Arc<AtomicUsize>);

/// Counts encoded final atlas updates, not GPU completions or display presents.
#[derive(Resource, Clone, Default)]
pub(crate) struct AtlasBenchmarkCounters(Arc<[AtomicU32; SLOT_COUNT]>);

impl AtlasBenchmarkCounters {
    pub(crate) fn snapshot(&self) -> [u32; SLOT_COUNT] {
        std::array::from_fn(|slot| self.0[slot].load(Ordering::Relaxed))
    }

    fn record_encoded(&self, effective_mask: u16) {
        let mut mask = effective_mask & ALL_SLOTS_MASK;
        while mask != 0 {
            self.0[mask.trailing_zeros() as usize].fetch_add(1, Ordering::Relaxed);
            mask &= mask - 1;
        }
    }
}

pub(crate) struct GridAtlasPlugin;

impl Plugin for GridAtlasPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GRID_ATLAS_SHADER,
            "grid_atlas.wgsl",
            lights::receiver_shader
        );
        load_internal_asset!(
            app,
            GRID_HIZ_SHADER,
            "grid_hiz.wgsl",
            Shader::from_wgsl
        );
        let stats = GridAtlasStats::default();
        app.insert_resource(stats.clone());

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(stats)
            .init_resource::<GridAtlasExtract>()
            .init_resource::<GridAtlasGpu>()
            .init_resource::<SpecializedRenderPipelines<AtlasClusterPipeline>>()
            .init_resource::<SpecializedRenderPipelines<AtlasMeshPipeline>>()
            .add_systems(ExtractSchedule, extract_grid_atlas)
            .add_systems(
                Render,
                prepare_grid_atlas
                    .in_set(RenderSystems::PrepareResources)
                    .after(crate::preview_clusters::prepare_preview_clusters),
            );

        let mut graph = render_app.world_mut().resource_mut::<RenderGraph>();
        graph.add_node(GridAtlasNodeLabel, GridAtlasNode);
        graph.add_node_edge(GridAtlasNodeLabel, CameraDriverLabel);
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<AtlasClusterPipeline>()
            .init_resource::<AtlasMeshPipeline>()
            .init_resource::<AtlasSkyPipeline>()
            .init_resource::<AtlasPostPipelines>()
            .init_resource::<AtlasHizPipelines>();
    }
}

#[derive(Clone)]
struct ExtractedSlotCam {
    active: bool,
    pos: Vec3,
    forward: Vec3,
    clip_from_world: Mat4,
    world_from_view: Mat4,
    sky_params: Vec4,
    frustum: Frustum,
    layers_mask: u32,
}

impl Default for ExtractedSlotCam {
    fn default() -> Self {
        Self {
            active: false,
            pos: Vec3::ZERO,
            forward: Vec3::Z,
            clip_from_world: Mat4::IDENTITY,
            world_from_view: Mat4::IDENTITY,
            sky_params: Vec4::new(1.0, 1.0, ATLAS_TILE_W as f32, ATLAS_TILE_H as f32),
            frustum: Frustum::default(),
            layers_mask: 0,
        }
    }
}

#[derive(Clone)]
struct ExtractMeshItem {
    mesh_id: AssetId<Mesh>,
    world_from_local: Mat4,
    world_affine: Affine3A,
    world_pos: Vec3,
    aabb: Option<Aabb>,
    skin_margin: f32,
    health_bar: Option<HealthBar>,
    layers_mask: u32,
    base_color: [f32; 4],
    emissive_cutoff: [f32; 4],
    extra: [f32; 4],
    base_tex: Option<AssetId<Image>>,
    emissive_tex: Option<AssetId<Image>>,
    bone_buf: Option<AssetId<ShaderStorageBuffer>>,
    use_hero_bones: bool,
    mode: u8,
    alpha: u8,
    cull: u8,
}

#[derive(Resource, Default)]
struct GridAtlasExtract {
    active: bool,
    atlas_image_id: AssetId<Image>,
    tile_size: UVec2,
    preview_distance: f32,
    dirty_mask: u16,
    dead_mask: u16,
    projectiles: AtlasProjectiles,
    cue_audit: cue_audit::CueAudit,
    mesh_audit: Option<mesh_audit::Frame>,
    tile_pixel_width: f32,
    use_bloom: bool,
    fxaa_allowed: bool,
    extract_us: u64,
    fog_range: Vec4,
    slots: [ExtractedSlotCam; SLOT_COUNT],
    particle_lights: Vec<lights::ParticleLight>,
    items: Vec<ExtractMeshItem>,
    hero_bones: Vec<Mat4>,
}

impl GridAtlasExtract {
    fn active_mask(&self) -> u16 {
        self.slots
            .iter()
            .enumerate()
            .fold(0u16, |mask, (s, slot)| mask | (u16::from(slot.active) << s))
    }
}

struct AtlasProjectile {
    entity_index: i32,
    key: ProjectileKey,
    bounds: Sphere,
    eligible: u16,
}

#[derive(Default)]
struct AtlasProjectiles {
    clock: f64,
    scope: Option<(u64, Source)>,
    samples: Vec<AtlasProjectile>,
}

impl AtlasProjectiles {
    fn extract(
        &mut self,
        clock: f64,
        stamp: ParticleStamp,
        cadence: TileCadence,
        presented: impl Iterator<Item = (ProjectileKey, ProjectilePresentation)>,
    ) {
        self.samples.clear();
        self.clock = clock;
        self.scope = Some((stamp.epoch, stamp.source));
        if cadence == TileCadence::Full {
            return;
        }
        // Particle geometry may still be at the previous simulated pose.
        // The snapshot is source-level bounds, not a claim about a prepared draw.
        for (key, sample) in presented {
            let center = world(sample.source_position);
            // Without a reported extent, test the origin as a point.
            let radius = sample.source_radius * SCALE;
            if center.is_finite() && radius.is_finite() {
                self.samples.push(AtlasProjectile {
                    entity_index: sample.entity_index,
                    key,
                    bounds: Sphere {
                        center: center.into(),
                        radius,
                    },
                    eligible: 0,
                });
            }
        }
    }
}

// These unit-quad materials expand in the vertex shader, not in their mesh's
// local XY plane. The original OBB can be completely outside a view while
// a visible corner of the rotated ground ring or upright beam is inside.
fn objective_card_bounds(mode: u8, card: f32, local: &Aabb, transform: &Affine3A) -> Option<Sphere> {
    if mode != MODE_PARTICLE || !(card == 1.0 || card == 2.0 || card == 3.0) {
        return None;
    }
    let extent = local.center.abs() + local.half_extents;
    let x = extent.x * transform.matrix3.x_axis.length();
    let y = extent.y * transform.matrix3.y_axis.length();
    Some(Sphere {
        center: transform.translation,
        radius: (x * x + y * y).sqrt(),
    })
}

fn particle_preview_distance(distance: f32, radius: f32) -> f32 {
    if radius <= 4.0 {
        distance.min(45.0)
    } else {
        distance
    }
}

impl AtlasProjectile {
    fn visible_slots(&self, mut candidates: u16, slots: &[ExtractedSlotCam], distance: f32) -> u16 {
        let radius = self.bounds.radius;
        let range = particle_preview_distance(distance, radius) + 1.5 + radius;
        let mut visible = 0;
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            candidates &= candidates - 1;
            let slot = &slots[i];
            // Native particle batches and models use the default layer.
            if slot.layers_mask & 1 != 0
                && slot.pos.distance_squared(self.bounds.center.into()) <= range * range
                && slot.frustum.intersects_sphere(&self.bounds, false)
            {
                visible |= 1 << i;
            }
        }
        visible
    }
}

fn layers_to_mask(layers: Option<&RenderLayers>) -> u32 {
    let Some(layers) = layers else {
        return 1;
    };
    let mut mask = 0u32;
    for l in layers.iter() {
        if l < 32 {
            mask |= 1u32 << l;
        }
    }
    mask
}

fn alpha_to_u8(mode: AlphaMode) -> (u8, f32) {
    match mode {
        AlphaMode::Opaque => (ALPHA_OPAQUE, 0.0),
        AlphaMode::Mask(c) => (ALPHA_MASK, c),
        AlphaMode::Blend => (ALPHA_BLEND, 0.0),
        AlphaMode::Premultiplied => (ALPHA_PREMULT, 0.0),
        AlphaMode::Add => (ALPHA_ADD, 0.0),
        _ => (ALPHA_BLEND, 0.0),
    }
}

fn cull_to_u8(face: Option<Face>) -> u8 {
    match face {
        None => 0,
        Some(Face::Front) => 1,
        Some(Face::Back) => 2,
    }
}

type AtlasExtractMeta = (
    Option<Res<'static, GridAtlasTarget>>,
    Res<'static, Director>,
    Res<'static, MidtownReady>,
    Option<Res<'static, crate::preview_clusters::PreviewClustersMain>>,
    Option<Res<'static, PerformanceSettings>>,
    Option<Res<'static, NativeParticleEngine>>,
);

type AtlasExtractMats = (
    Res<'static, Assets<GridActorMaterial>>,
    Res<'static, Assets<GridUnitMaterial>>,
    Res<'static, Assets<StandardMaterial>>,
    Res<'static, Assets<ParticleMaterial>>,
    Res<'static, Assets<S2ParticleMaterial>>,
    Res<'static, Assets<SkinnedMeshInverseBindposes>>,
);

type AtlasExtractQueries = (
    Query<'static, 'static, &'static GlobalTransform>,
    Query<'static, 'static, &'static Ag2RigBinding>,
    Query<
        'static,
        'static,
        (
            &'static Preview,
            &'static AtlasSlotActive,
            &'static GlobalTransform,
            &'static Projection,
            &'static RenderLayers,
        ),
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<GridActorMaterial>,
            Entity,
            Option<&'static SkinnedMesh>,
            Option<&'static Ag2DirectSkin>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
        Or<(With<SkinnedMesh>, With<Ag2DirectSkin>)>,
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<GridActorMaterial>,
            Option<&'static Ag2DirectNode>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
        (Without<SkinnedMesh>, Without<Ag2DirectSkin>),
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<GridUnitMaterial>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<StandardMaterial>,
            Entity,
            Option<&'static HealthBar>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<ParticleMaterial>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
    >,
    Query<
        'static,
        'static,
        (
            &'static GlobalTransform,
            &'static Mesh3d,
            &'static MeshMaterial3d<S2ParticleMaterial>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
    >,
);

fn extract_grid_atlas(
    mut state: ResMut<GridAtlasExtract>,
    meta: Extract<AtlasExtractMeta>,
    mats: Extract<AtlasExtractMats>,
    queries: Extract<AtlasExtractQueries>,
    main: Res<bevy::render::MainWorld>,
    mut last_mesh_tick: Local<Option<i32>>,
) {
    let t_extract = std::time::Instant::now();
    let (grid_atlas, director, map, clusters, perf, native_particles) = &*meta;
    let (actor_mats, unit_mats, std_mats, particle_mats, s2_particle_mats, inv_bindposes) = &*mats;
    let (
        global_tfs,
        ag2_bindings,
        previews,
        actors_skinned,
        actors_static,
        units,
        solids,
        particles,
        s2_particles,
    ) = &*queries;

    state.mesh_audit = None;
    state.cue_audit.clear_models();
    state.items.clear();
    state.hero_bones.clear();
    for s in &mut state.slots {
        s.active = false;
    }

    let Some(atlas_target) = grid_atlas.as_ref() else {
        state.active = false;
        return;
    };
    state.atlas_image_id = atlas_target.image.id();
    state.tile_size = atlas_target.tile_size;
    state.active = !director.focus && map.ready() && clusters.is_some();

    if !state.active {
        return;
    }

    let eff_dist = perf.as_ref().map_or(director.preview_distance, |p| {
        p.effective_preview_distance(director.preview_distance)
    });
    state.preview_distance = eff_dist;
    state.dirty_mask = perf
        .as_ref()
        .map_or(ALL_SLOTS_MASK, |p| p.dirty_slot_mask());
    state.dead_mask = (0..SLOT_COUNT).fold(0u16, |mask, s| {
        let dead = director.timeline.shown[s]
            .as_ref()
            .is_some_and(|p| !p.alive());
        mask | (u16::from(dead) << s)
    });
    state.tile_pixel_width = perf.as_ref().map_or(0.0, |p| p.tile_pixel_width);
    state.use_bloom = perf.as_ref().map_or(true, |p| p.effective_bloom());
    state.fxaa_allowed = perf.as_ref().map_or(true, |p| p.cadence.fxaa_allowed());
    let exposure = Exposure::default().exposure();
    let fog = fog_range_for(eff_dist);
    state.fog_range = Vec4::new(fog.x, fog.y, exposure, 0.0);
    state.particle_lights.clear();
    if let Some(engine) = native_particles.as_deref() {
        state.particle_lights.extend_from_slice(&engine.lights);
    }

    let tile_w_f = state.tile_size.x.max(1) as f32;
    let tile_h_f = state.tile_size.y.max(1) as f32;
    for (preview, slot_active, gt, proj, layers) in previews {
        let Some(slot) = preview.slot else {
            continue;
        };
        if slot >= SLOT_COUNT || !slot_active.0 {
            continue;
        }
        let world_from_view = gt.to_matrix();
        let clip_from_view = proj.get_clip_from_view();
        let clip_from_world = clip_from_view * world_from_view.inverse();
        let frustum = Frustum::from_clip_from_world(&clip_from_world);
        let sky_params = Vec4::new(
            1.0 / clip_from_view.x_axis.x.max(0.0001),
            1.0 / clip_from_view.y_axis.y.max(0.0001),
            tile_w_f,
            tile_h_f,
        );
        state.slots[slot] = ExtractedSlotCam {
            active: true,
            pos: gt.translation(),
            forward: *gt.forward(),
            clip_from_world,
            world_from_view,
            sky_params,
            frustum,
            layers_mask: layers_to_mask(Some(layers)),
        };
    }

    state
        .cue_audit
        .extract(&director.timeline, native_particles.as_deref(), &main);
    state.projectiles.extract(
        director.timeline.clock,
        director.timeline.particle_stamp(),
        perf.as_ref().map_or(TileCadence::Full, |p| p.cadence),
        native_particles
            .iter()
            .flat_map(|engine| engine.presented_projectiles()),
    );
    state.hero_bones.push(Mat4::IDENTITY);
    let mut mesh_audit = mesh_audit::Frame::begin(&main, director, &mut last_mesh_tick);
    for (gt, mesh3d, mat_h, entity, skin, direct_skin, layers, vis, aabb) in actors_skinned {
        if !vis.get() {
            continue;
        }
        let Some(mat) = actor_mats.get(&mat_h.0) else {
            continue;
        };
        let ibp_handle = direct_skin
            .map(|d| &d.inverse_bindposes)
            .or_else(|| skin.map(|s| &s.inverse_bindposes));
        let Some(ibp) = ibp_handle.and_then(|h| inv_bindposes.get(h)) else {
            continue;
        };
        let skin_base = state.hero_bones.len() as u32;
        let mut world_from_local = Mat4::IDENTITY;
        let used_direct = if let Some(direct) = direct_skin
            && let Ok(binding) = ag2_bindings.get(direct.root)
            && binding.direct_active
            && let Ok(root_gt) = global_tfs.get(direct.root)
        {
            let root_mat = root_gt.to_matrix();
            if !direct.has_missing_joint
                && direct.cached_version == binding.pose_version
                && direct.cached_skin_mats.len() == direct.joint_nodes.len()
            {
                // Fast path: root-space bone palette was precomputed once when pose changed (<=64Hz).
                state.hero_bones.extend_from_slice(&direct.cached_skin_mats);
                world_from_local = root_mat;
            } else if !direct.has_missing_joint {
                for (j, &node_opt) in direct.joint_nodes.iter().enumerate() {
                    let ng = node_opt
                        .and_then(|idx| binding.node_globals.get(idx))
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    state
                        .hero_bones
                        .push(ng * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
                }
                world_from_local = root_mat;
            } else {
                for (j, &node_opt) in direct.joint_nodes.iter().enumerate() {
                    let jg = match node_opt {
                        Some(node_idx) if node_idx < binding.node_globals.len() => {
                            root_mat * binding.node_globals[node_idx]
                        }
                        _ => skin
                            .and_then(|s| s.joints.get(j))
                            .and_then(|&joint_e| global_tfs.get(joint_e).ok())
                            .map_or(Mat4::IDENTITY, GlobalTransform::to_matrix),
                    };
                    state
                        .hero_bones
                        .push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
                }
            }
            true
        } else {
            false
        };
        if !used_direct {
            let Some(skin) = skin else {
                continue;
            };
            for (j, &joint_e) in skin.joints.iter().enumerate() {
                let jg = global_tfs
                    .get(joint_e)
                    .map_or(Mat4::IDENTITY, GlobalTransform::to_matrix);
                state
                    .hero_bones
                    .push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
            }
        }
        if let Some(frame) = &mut mesh_audit {
            let slice = &state.hero_bones[skin_base as usize..];
            if world_from_local == Mat4::IDENTITY {
                frame.record(
                    &main, director, entity, mesh3d.0.id(), used_direct, skin_base,
                    slice, ibp.len(),
                );
            } else {
                let world_bones: Vec<Mat4> =
                    slice.iter().map(|&b| world_from_local * b).collect();
                frame.record(
                    &main, director, entity, mesh3d.0.id(), used_direct, skin_base,
                    &world_bones, ibp.len(),
                );
            }
        }
        let (alpha, _) = alpha_to_u8(mat.alpha_mode);
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local,
            world_affine: gt.affine(),
            world_pos: gt.translation(),
            aabb: aabb.copied(),
            skin_margin: 1.5,
            health_bar: None,
            layers_mask: layers_to_mask(layers),
            base_color: mat.uniforms.base_color.to_array(),
            emissive_cutoff: mat.uniforms.emissive.to_array(),
            extra: [f32::from_bits(skin_base), 0.0, 0.0, 0.0],
            base_tex: mat.base_color_texture.as_ref().map(Handle::id),
            emissive_tex: mat.emissive_texture.as_ref().map(Handle::id),
            bone_buf: None,
            use_hero_bones: true,
            mode: MODE_SKINNED_LIT,
            alpha,
            cull: cull_to_u8(mat.cull_mode),
        });
    }

    state.mesh_audit = mesh_audit;
    for (gt, mesh3d, mat_h, direct_node, layers, vis, aabb) in actors_static {
        if !vis.get() {
            continue;
        }
        let Some(mat) = actor_mats.get(&mat_h.0) else {
            continue;
        };
        let (world_from_local, world_affine, world_pos) = if let Some(dn) = direct_node
            && let Ok(binding) = ag2_bindings.get(dn.root)
            && binding.direct_active
            && dn.node_idx < binding.node_globals.len()
            && let Ok(root_gt) = global_tfs.get(dn.root)
        {
            let m = root_gt.to_matrix() * binding.node_globals[dn.node_idx];
            (m, Affine3A::from_mat4(m), m.w_axis.truncate())
        } else {
            (gt.to_matrix(), gt.affine(), gt.translation())
        };
        let (alpha, _) = alpha_to_u8(mat.alpha_mode);
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local,
            world_affine,
            world_pos,
            aabb: aabb.copied(),
            skin_margin: 0.0,
            health_bar: None,
            layers_mask: layers_to_mask(layers),
            base_color: mat.uniforms.base_color.to_array(),
            emissive_cutoff: mat.uniforms.emissive.to_array(),
            extra: [0.0; 4],
            base_tex: mat.base_color_texture.as_ref().map(Handle::id),
            emissive_tex: mat.emissive_texture.as_ref().map(Handle::id),
            bone_buf: None,
            use_hero_bones: false,
            mode: MODE_STATIC_LIT,
            alpha,
            cull: cull_to_u8(mat.cull_mode),
        });
    }

    for (gt, mesh3d, mat_h, layers, vis, aabb) in units {
            if !vis.get() {
                continue;
            }
            let Some(mat) = unit_mats.get(&mat_h.0) else {
                continue;
            };
            let (alpha, _) = alpha_to_u8(mat.alpha_mode);
            state.items.push(ExtractMeshItem {
                mesh_id: mesh3d.0.id(),
                world_from_local: gt.to_matrix(),
                world_affine: gt.affine(),
                world_pos: gt.translation(),
                aabb: aabb.copied(),
                skin_margin: 0.5,
                health_bar: None,
                layers_mask: layers_to_mask(layers),
                base_color: mat.uniforms.base_color.to_array(),
                emissive_cutoff: mat.uniforms.emissive.to_array(),
                extra: [f32::from_bits(mat.frame_info.x), 0.0, 0.0, 0.0],
                base_tex: mat.base_color_texture.as_ref().map(Handle::id),
                emissive_tex: mat.emissive_texture.as_ref().map(Handle::id),
                bone_buf: Some(mat.baked_bones.id()),
                use_hero_bones: false,
                mode: MODE_BAKED_UNIT_LIT,
                alpha,
                cull: cull_to_u8(mat.cull_mode),
            });
        }

    let audit_model_items = state.cue_audit.model_key().is_some();
    for (gt, mesh3d, mat_h, entity, bar, layers, vis, aabb) in solids {
        if !vis.get() {
            continue;
        }
        let Some(mat) = std_mats.get(&mat_h.0) else {
            continue;
        };
        let (alpha, cutoff) = alpha_to_u8(mat.alpha_mode);
        let base = mat.base_color.to_linear().to_f32_array();
        let em = mat.emissive.to_f32_array();
        if audit_model_items {
            let item_index = state.items.len();
            state.cue_audit.note_model_item(item_index, entity, mesh3d.0.id());
        }
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local: gt.to_matrix(),
            world_affine: gt.affine(),
            world_pos: gt.translation(),
            aabb: aabb.copied(),
            skin_margin: 0.0,
            health_bar: bar.copied(),
            layers_mask: layers_to_mask(layers),
            base_color: base,
            emissive_cutoff: [em[0], em[1], em[2], cutoff],
            extra: [0.0; 4],
            base_tex: mat.base_color_texture.as_ref().map(Handle::id),
            emissive_tex: mat.emissive_texture.as_ref().map(Handle::id),
            bone_buf: None,
            use_hero_bones: false,
            mode: if mat.unlit {
                MODE_UNLIT
            } else {
                MODE_STATIC_LIT
            },
            alpha,
            cull: cull_to_u8(mat.cull_mode),
        });
    }

    for (gt, mesh3d, mat_h, layers, vis, aabb) in particles {
            if !vis.get() {
                continue;
            }
            let Some(mat) = particle_mats.get(&mat_h.0) else {
                continue;
            };
            let base_mat = &mat.base;
            let (alpha, cutoff) = alpha_to_u8(base_mat.alpha_mode);
            let base = base_mat.base_color.to_linear().to_f32_array();
            let em = base_mat.emissive.to_f32_array();
            state.items.push(ExtractMeshItem {
                mesh_id: mesh3d.0.id(),
                world_from_local: gt.to_matrix(),
                world_affine: gt.affine(),
                world_pos: gt.translation(),
                aabb: aabb.copied(),
                skin_margin: 0.0,
                health_bar: None,
                layers_mask: layers_to_mask(layers),
                base_color: base,
                emissive_cutoff: [em[0], em[1], em[2], cutoff],
                extra: mat.extension.params.to_array(),
                base_tex: base_mat.base_color_texture.as_ref().map(Handle::id),
                emissive_tex: base_mat.emissive_texture.as_ref().map(Handle::id),
                bone_buf: None,
                use_hero_bones: false,
                mode: MODE_PARTICLE,
                alpha,
                cull: cull_to_u8(base_mat.cull_mode),
            });
        }

    for (gt, mesh3d, mat_h, layers, vis, aabb) in s2_particles {
        if !vis.get() {
            continue;
        }
        let Some(mat) = s2_particle_mats.get(&mat_h.0) else {
            continue;
        };
        let alpha = match mat.blend {
            BlendMode::Alpha => ALPHA_BLEND,
            BlendMode::Add => ALPHA_ADD,
            BlendMode::HalfBlendAdd => ALPHA_PREMULT,
        };
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local: gt.to_matrix(),
            world_affine: gt.affine(),
            world_pos: gt.translation(),
            aabb: aabb.copied(),
            skin_margin: 0.0,
            health_bar: None,
            layers_mask: layers_to_mask(layers),
            base_color: [1.0; 4],
            emissive_cutoff: mat.uniforms.size_params.to_array(),
            extra: mat.uniforms.params.to_array(),
            base_tex: Some(mat.tex0.id()),
            emissive_tex: Some(mat.tex1.id()),
            bone_buf: None,
            use_hero_bones: false,
            mode: MODE_S2_PARTICLE,
            alpha,
            cull: 0,
        });
    }
    state.extract_us = t_extract.elapsed().as_micros() as u64;
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AtlasClusterKey {
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
    render_kind: ClusterRenderKind,
}

#[derive(Resource)]
struct AtlasClusterPipeline {
    view_layout: BindGroupLayoutDescriptor,
    mat_layout: BindGroupLayoutDescriptor,
    hdr_format: TextureFormat,
}

impl FromWorld for AtlasClusterPipeline {
    fn from_world(world: &mut World) -> Self {
        let hdr_format = atlas_hdr_format(world.resource::<RenderDevice>());
        let view_layout = BindGroupLayoutDescriptor::new(
            "atlas_view_layout",
            &BindGroupLayoutEntries::single(
                ShaderStages::VERTEX_FRAGMENT,
                uniform_buffer_sized(true, NonZeroU64::new(lights::uniform_size(176) as u64)),
            ),
        );
        let mat_layout = BindGroupLayoutDescriptor::new(
            "atlas_cluster_mat_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_cube(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                ),
            ),
        );
        Self {
            view_layout,
            mat_layout,
            hdr_format,
        }
    }
}

impl SpecializedRenderPipeline for AtlasClusterPipeline {
    type Key = AtlasClusterKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut v_defs = vec!["SCENE_PASS".into(), "CLUSTER_PASS".into()];
        let mut f_defs = vec!["SCENE_PASS".into(), "CLUSTER_PASS".into()];
        let overlay = key.render_kind.is_overlay();
        if overlay {
            v_defs.push("ATLAS_OVERLAY".into());
            f_defs.push("ATLAS_OVERLAY".into());
        }
        if key.render_kind == ClusterRenderKind::Overlay && !key.mask {
            f_defs.push("ATLAS_OVERLAY_FADE".into());
        }
        if key.mask {
            v_defs.push("ATLAS_MASK".into());
            f_defs.push("ATLAS_MASK".into());
        }
        let attrs = VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Vertex,
            [
                bevy::render::render_resource::VertexFormat::Uint32x2,
                bevy::render::render_resource::VertexFormat::Snorm16x2,
                bevy::render::render_resource::VertexFormat::Unorm16x2,
                bevy::render::render_resource::VertexFormat::Unorm8x4,
                bevy::render::render_resource::VertexFormat::Uint32,
            ],
        )
        .attributes
        .into_iter()
        .enumerate()
        .map(|(i, a)| VertexAttribute {
            shader_location: i as u32,
            ..a
        })
        .collect();
        RenderPipelineDescriptor {
            label: Some("atlas_cluster_pipeline".into()),
            layout: vec![self.view_layout.clone(), self.mat_layout.clone()],
            vertex: VertexState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: std::mem::take(&mut v_defs),
                entry_point: Some("cluster_vertex".into()),
                buffers: vec![VertexBufferLayout {
                    array_stride: crate::preview_clusters_format::CLUSTER_VERTEX_BYTES as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: attrs,
                }],
            },
            fragment: Some(FragmentState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: f_defs,
                entry_point: Some("cluster_fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format: self.hdr_format,
                    blend: overlay.then_some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState {
                cull_mode: if key.double_sided {
                    None
                } else {
                    Some(Face::Back)
                },
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: key.render_kind.writes_depth(),
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: key.render_kind.depth_bias(key.depth_bias),
            }),
            multisample: MultisampleState::default(),
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct AtlasMeshKey {
    layout: MeshVertexBufferLayoutRef,
    topology: PrimitiveTopology,
    cull: u8,
    alpha: u8,
    mode: u8,
}

#[derive(Resource)]
struct AtlasMeshPipeline {
    view_layout: BindGroupLayoutDescriptor,
    instance_layout: BindGroupLayoutDescriptor,
    res_layout: BindGroupLayoutDescriptor,
    hdr_format: TextureFormat,
}

impl FromWorld for AtlasMeshPipeline {
    fn from_world(world: &mut World) -> Self {
        let cluster = world.resource::<AtlasClusterPipeline>();
        let view_layout = cluster.view_layout.clone();
        let hdr_format = cluster.hdr_format;
        let instance_layout = BindGroupLayoutDescriptor::new(
            "atlas_instance_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::VERTEX_FRAGMENT,
                (
                    storage_buffer_read_only_sized(false, NonZeroU64::new(112)),
                    storage_buffer_read_only_sized(false, NonZeroU64::new(4)),
                ),
            ),
        );
        let res_layout = BindGroupLayoutDescriptor::new(
            "atlas_mesh_res_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::VERTEX_FRAGMENT,
                (
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    storage_buffer_read_only_sized(false, NonZeroU64::new(64)),
                ),
            ),
        );
        Self {
            view_layout,
            instance_layout,
            res_layout,
            hdr_format,
        }
    }
}

impl SpecializedRenderPipeline for AtlasMeshPipeline {
    type Key = AtlasMeshKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut shader_defs = vec!["SCENE_PASS".into()];
        let mut attrs = Vec::new();
        if key.layout.0.contains(Mesh::ATTRIBUTE_POSITION) {
            attrs.push(Mesh::ATTRIBUTE_POSITION.at_shader_location(0));
        }
        if key.layout.0.contains(Mesh::ATTRIBUTE_NORMAL) {
            shader_defs.push("VERTEX_NORMALS".into());
            attrs.push(Mesh::ATTRIBUTE_NORMAL.at_shader_location(1));
        }
        if key.layout.0.contains(Mesh::ATTRIBUTE_UV_0) {
            shader_defs.push("VERTEX_UVS_A".into());
            attrs.push(Mesh::ATTRIBUTE_UV_0.at_shader_location(2));
        }
        if key.layout.0.contains(Mesh::ATTRIBUTE_COLOR) {
            shader_defs.push("VERTEX_COLORS".into());
            attrs.push(Mesh::ATTRIBUTE_COLOR.at_shader_location(3));
        }
        let has_joints = key.layout.0.contains(Mesh::ATTRIBUTE_JOINT_INDEX)
            && key.layout.0.contains(Mesh::ATTRIBUTE_JOINT_WEIGHT);
        if has_joints && (key.mode == MODE_SKINNED_LIT || key.mode == MODE_BAKED_UNIT_LIT) {
            shader_defs.push("ATLAS_BONES".into());
            attrs.push(Mesh::ATTRIBUTE_JOINT_INDEX.at_shader_location(4));
            attrs.push(Mesh::ATTRIBUTE_JOINT_WEIGHT.at_shader_location(5));
            if key.mode == MODE_SKINNED_LIT {
                shader_defs.push("ATLAS_SKINNED".into());
            } else {
                shader_defs.push("ATLAS_BAKED_UNIT".into());
            }
        }
        if key.mode == MODE_UNLIT || key.mode == MODE_PARTICLE {
            shader_defs.push("ATLAS_UNLIT".into());
        }
        if key.mode == MODE_PARTICLE {
            shader_defs.push("ATLAS_PARTICLE".into());
        }
        if key.mode == MODE_S2_PARTICLE {
            shader_defs.push("ATLAS_S2_PARTICLE".into());
            if key.layout.0.contains(Mesh::ATTRIBUTE_UV_1) {
                attrs.push(Mesh::ATTRIBUTE_UV_1.at_shader_location(6));
            }
            if key.layout.0.contains(Mesh::ATTRIBUTE_TANGENT) {
                attrs.push(Mesh::ATTRIBUTE_TANGENT.at_shader_location(7));
            }
        }
        if key.alpha <= ALPHA_MASK {
            shader_defs.push("ATLAS_OPAQUE".into());
        }
        if key.alpha == ALPHA_MASK {
            shader_defs.push("ATLAS_MASK".into());
        }

        let blend = match key.alpha {
            ALPHA_BLEND => Some(BlendState::ALPHA_BLENDING),
            ALPHA_PREMULT => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            ALPHA_ADD => Some(BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::SrcAlpha,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            }),
            _ => None,
        };

        let vbl = key
            .layout
            .0
            .get_layout(&attrs)
            .expect("atlas mesh vertex layout");

        RenderPipelineDescriptor {
            label: Some("atlas_mesh_pipeline".into()),
            layout: vec![
                self.view_layout.clone(),
                self.instance_layout.clone(),
                self.res_layout.clone(),
            ],
            vertex: VertexState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: shader_defs.clone(),
                entry_point: Some("mesh_vertex".into()),
                buffers: vec![vbl],
            },
            fragment: Some(FragmentState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs,
                entry_point: Some("mesh_fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format: self.hdr_format,
                    blend,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState {
                topology: key.topology,
                cull_mode: match key.cull {
                    0 => None,
                    1 => Some(Face::Front),
                    _ => Some(Face::Back),
                },
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: key.alpha <= ALPHA_MASK,
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: default(),
            }),
            multisample: MultisampleState::default(),
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        }
    }
}

#[derive(Resource)]
struct AtlasSkyPipeline {
    sky_layout: BindGroupLayoutDescriptor,
    pipeline: CachedRenderPipelineId,
}

impl FromWorld for AtlasSkyPipeline {
    fn from_world(world: &mut World) -> Self {
        let cluster = world.resource::<AtlasClusterPipeline>();
        let view_layout = cluster.view_layout.clone();
        let hdr_format = cluster.hdr_format;
        let sky_layout = BindGroupLayoutDescriptor::new(
            "atlas_sky_cube_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_cube(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer_sized(false, NonZeroU64::new(16)),
                ),
            ),
        );
        let cache = world.resource::<PipelineCache>();
        let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some("atlas_sky_pipeline".into()),
            layout: vec![view_layout, sky_layout.clone()],
            vertex: VertexState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: vec!["SCENE_PASS".into(), "SKY_PASS".into()],
                entry_point: Some("sky_vertex".into()),
                buffers: Vec::new(),
            },
            fragment: Some(FragmentState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: vec!["SCENE_PASS".into(), "SKY_PASS".into()],
                entry_point: Some("sky_fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format: hdr_format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: default(),
            }),
            multisample: MultisampleState::default(),
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        });
        Self {
            sky_layout,
            pipeline,
        }
    }
}

#[derive(Resource)]
struct AtlasPostPipelines {
    single_layout: BindGroupLayoutDescriptor,
    dual_layout: BindGroupLayoutDescriptor,
    bloom_prefilter: CachedRenderPipelineId,
    bloom_down: CachedRenderPipelineId,
    bloom_up: CachedRenderPipelineId,
    tonemap_composite: CachedRenderPipelineId,
    tonemap_direct: CachedRenderPipelineId,
    fxaa: CachedRenderPipelineId,
}

impl FromWorld for AtlasPostPipelines {
    fn from_world(world: &mut World) -> Self {
        let single_layout = BindGroupLayoutDescriptor::new(
            "atlas_post_single_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer_sized(false, NonZeroU64::new(16)),
                ),
            ),
        );
        let dual_layout = BindGroupLayoutDescriptor::new(
            "atlas_post_dual_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer_sized(false, NonZeroU64::new(16)),
                ),
            ),
        );
        let hdr_format = atlas_hdr_format(world.resource::<RenderDevice>());
        let cache = world.resource::<PipelineCache>();
        let post_desc = |label: &'static str,
                         layout: BindGroupLayoutDescriptor,
                         defs: Vec<bevy::shader::ShaderDefVal>,
                         entry: &'static str,
                         format: TextureFormat| RenderPipelineDescriptor {
            label: Some(label.into()),
            layout: vec![layout],
            vertex: VertexState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: defs.clone(),
                entry_point: Some("post_vertex".into()),
                buffers: Vec::new(),
            },
            fragment: Some(FragmentState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: defs,
                entry_point: Some(entry.into()),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        };
        let bloom_prefilter = cache.queue_render_pipeline(post_desc(
            "atlas_bloom_prefilter",
            single_layout.clone(),
            Vec::new(),
            "bloom_prefilter_fragment",
            hdr_format,
        ));
        let bloom_down = cache.queue_render_pipeline(post_desc(
            "atlas_bloom_down",
            single_layout.clone(),
            Vec::new(),
            "bloom_down_fragment",
            hdr_format,
        ));
        let bloom_up = cache.queue_render_pipeline(post_desc(
            "atlas_bloom_up",
            dual_layout.clone(),
            vec!["POST_DUAL".into()],
            "bloom_up_fragment",
            hdr_format,
        ));
        let tonemap_composite = cache.queue_render_pipeline(post_desc(
            "atlas_tonemap_composite",
            dual_layout.clone(),
            vec!["POST_DUAL".into()],
            "tonemap_composite_fragment",
            TextureFormat::Rgba8UnormSrgb,
        ));
        let tonemap_direct = cache.queue_render_pipeline(post_desc(
            "atlas_tonemap_direct",
            single_layout.clone(),
            Vec::new(),
            "tonemap_direct_fragment",
            TextureFormat::Rgba8UnormSrgb,
        ));
        let fxaa = cache.queue_render_pipeline(post_desc(
            "atlas_fxaa",
            single_layout.clone(),
            Vec::new(),
            "fxaa_fragment",
            TextureFormat::Rgba8UnormSrgb,
        ));
        Self {
            single_layout,
            dual_layout,
            bloom_prefilter,
            bloom_down,
            bloom_up,
            tonemap_composite,
            tonemap_direct,
            fxaa,
        }
    }
}

#[derive(Resource)]
struct AtlasHizPipelines {
    pass1_layout: BindGroupLayoutDescriptor,
    build_0_3_layout: BindGroupLayoutDescriptor,
    build_4_6_layout: BindGroupLayoutDescriptor,
    pass2_layout: BindGroupLayoutDescriptor,
    pass1_pipe: CachedComputePipelineId,
    build_0_3_pipe: CachedComputePipelineId,
    build_4_6_pipe: CachedComputePipelineId,
    pass2_pipe: CachedComputePipelineId,
}

impl FromWorld for AtlasHizPipelines {
    fn from_world(world: &mut World) -> Self {
        let params_sz = NonZeroU64::new(HIZ_PARAMS_BYTES as u64);
        let cand_sz = NonZeroU64::new(48);
        let u32_sz = NonZeroU64::new(4);
        let ind_sz = NonZeroU64::new(20);
        let pass1_layout = BindGroupLayoutDescriptor::new(
            "atlas_hiz_pass1_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer_sized(false, params_sz),
                    storage_buffer_read_only_sized(false, cand_sz),
                    storage_buffer_read_only_sized(false, u32_sz),
                    storage_buffer_read_only_sized(false, u32_sz),
                    storage_buffer_sized(false, u32_sz),
                    storage_buffer_sized(false, ind_sz),
                ),
            ),
        );
        let storage_r32 = || texture_storage_2d(TextureFormat::R32Float, StorageTextureAccess::WriteOnly);
        let build_0_3_layout = BindGroupLayoutDescriptor::new(
            "atlas_hiz_build_0_3_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer_sized(false, params_sz),
                    texture_depth_2d(),
                    storage_r32(),
                    storage_r32(),
                    storage_r32(),
                    storage_r32(),
                ),
            ),
        );
        let build_4_6_layout = BindGroupLayoutDescriptor::new(
            "atlas_hiz_build_4_6_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer_sized(false, params_sz),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    storage_r32(),
                    storage_r32(),
                    storage_r32(),
                ),
            ),
        );
        let pass2_layout = BindGroupLayoutDescriptor::new(
            "atlas_hiz_pass2_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer_sized(false, params_sz),
                    storage_buffer_read_only_sized(false, cand_sz),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    storage_buffer_sized(false, u32_sz),
                    storage_buffer_read_only_sized(false, u32_sz),
                    storage_buffer_sized(false, u32_sz),
                    storage_buffer_sized(false, ind_sz),
                ),
            ),
        );

        let cache = world.resource::<PipelineCache>();
        let mk_compute = |label: &'static str,
                          layout: &BindGroupLayoutDescriptor,
                          def: &'static str,
                          entry: &'static str| {
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(label.into()),
                layout: vec![layout.clone()],
                push_constant_ranges: Vec::new(),
                shader: GRID_HIZ_SHADER.clone(),
                shader_defs: vec![def.into()],
                entry_point: Some(entry.into()),
                zero_initialize_workgroup_memory: false,
            })
        };
        let pass1_pipe = mk_compute(
            "atlas_hiz_cull_pass1",
            &pass1_layout,
            "HIZ_PASS1",
            "hiz_cull_pass1",
        );
        let build_0_3_pipe = mk_compute(
            "atlas_hiz_build_mips_0_3",
            &build_0_3_layout,
            "HIZ_BUILD_0_3",
            "hiz_build_mips_0_3",
        );
        let build_4_6_pipe = mk_compute(
            "atlas_hiz_build_mips_4_6",
            &build_4_6_layout,
            "HIZ_BUILD_4_6",
            "hiz_build_mips_4_6",
        );
        let pass2_pipe = mk_compute(
            "atlas_hiz_cull_pass2",
            &pass2_layout,
            "HIZ_PASS2",
            "hiz_cull_pass2",
        );

        Self {
            pass1_layout,
            build_0_3_layout,
            build_4_6_layout,
            pass2_layout,
            pass1_pipe,
            build_0_3_pipe,
            build_4_6_pipe,
            pass2_pipe,
        }
    }
}

struct HizTargets {
    _hiz_tex: Texture,
    full_view: TextureView,
    mip_views: Vec<TextureView>,
    build_0_3_bg: BindGroup,
    build_4_6_bg: BindGroup,
    params_buf: Buffer,
    vis_buf: Buffer,
    vis_cluster_count: usize,
    batch_bases_buf: Buffer,
    counts_p1_buf: Buffer,
    counts_p2_buf: Buffer,
    batch_cap: usize,
    cand_buf: Option<Buffer>,
    cand_cap: usize,
    ind_pass1_buf: Option<Buffer>,
    ind_pass2_buf: Option<Buffer>,
    ind_cap: usize,
    pass1_bg: Option<BindGroup>,
    pass2_bg: Option<BindGroup>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MeshBgKey {
    base_tex: Option<AssetId<Image>>,
    emissive_tex: Option<AssetId<Image>>,
    bone_buf: Option<AssetId<ShaderStorageBuffer>>,
    use_hero_bones: bool,
}

#[derive(Clone)]
struct AtlasDrawCmd {
    pipeline: CachedRenderPipelineId,
    bg_idx: usize,
    mesh_id: AssetId<Mesh>,
    instance_idx: u32,
    dist_sq: f32,
    sort_group: u8, // 0 = world-positioned transparent meshes, 1 = origin-batched S2 particles
    alpha: u8,
}

fn cmp_transparent_cmd(a: &AtlasDrawCmd, b: &AtlasDrawCmd) -> std::cmp::Ordering {
    a.sort_group
        .cmp(&b.sort_group)
        .then_with(|| {
            if a.sort_group == 0 {
                b.dist_sq.total_cmp(&a.dist_sq)
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .then_with(|| a.alpha.cmp(&b.alpha))
        .then_with(|| a.pipeline.cmp(&b.pipeline))
        .then_with(|| a.bg_idx.cmp(&b.bg_idx))
        .then_with(|| a.mesh_id.cmp(&b.mesh_id))
        .then_with(|| a.instance_idx.cmp(&b.instance_idx))
}

#[derive(Clone, Copy)]
struct AtlasDrawRun {
    pipeline: CachedRenderPipelineId,
    bg_idx: usize,
    mesh_id: AssetId<Mesh>,
    first_draw: u32,
    draw_count: u32,
}

fn build_draw_runs(cmds: &[AtlasDrawCmd], draw_indices: &mut Vec<u32>, out: &mut Vec<AtlasDrawRun>) {
    out.clear();
    let mut i = 0;
    while i < cmds.len() {
        let first_cmd = &cmds[i];
        let first_draw = draw_indices.len() as u32;
        draw_indices.push(first_cmd.instance_idx);
        let mut count = 1u32;
        i += 1;
        while i < cmds.len() {
            let next = &cmds[i];
            if next.pipeline == first_cmd.pipeline
                && next.bg_idx == first_cmd.bg_idx
                && next.mesh_id == first_cmd.mesh_id
            {
                draw_indices.push(next.instance_idx);
                count += 1;
                i += 1;
            } else {
                break;
            }
        }
        out.push(AtlasDrawRun {
            pipeline: first_cmd.pipeline,
            bg_idx: first_cmd.bg_idx,
            mesh_id: first_cmd.mesh_id,
            first_draw,
            draw_count: count,
        });
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AtlasInstanceGpu {
    world_from_local: [f32; 16],
    base_color: [f32; 4],
    emissive_cutoff: [f32; 4],
    extra: [f32; 4],
}

#[derive(Clone)]
struct AtlasClusterBatch {
    pipeline: CachedRenderPipelineId,
    mat_idx: usize,
    batch_id: u32,
    indirect_offset: u64,
    draw_count: u32,
}

struct PostTarget {
    _tex: Texture,
    view: TextureView,
    width: u32,
    height: u32,
}

struct PostTargets {
    hdr: PostTarget,
    ldr: Option<PostTarget>,
    bloom_down: [PostTarget; 2], // 1/4 and 1/8 atlas resolution
    bloom_up: PostTarget,        // 1/4 atlas resolution
    sampler: Sampler,
    prefilter_bg: BindGroup,
    down1_bg: BindGroup,
    up0_bg: BindGroup,
    composite_bg: BindGroup,
    fxaa_bg: Option<BindGroup>,
    _fxaa_param_buf: Option<Buffer>,
    pre_param_buf: Buffer,
    comp_param_buf: Buffer,
    pre_base: [f32; 3],
    comp_base: [f32; 3],
    last_dead_mask: u16,
    _param_bufs: Vec<Buffer>,
}

fn create_target_tex(
    render_device: &RenderDevice,
    label: &'static str,
    width: u32,
    height: u32,
    format: TextureFormat,
    sampled: bool,
) -> PostTarget {
    let mut usage = TextureUsages::RENDER_ATTACHMENT;
    if sampled {
        usage |= TextureUsages::TEXTURE_BINDING;
    }
    let tex = render_device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = tex.create_view(&TextureViewDescriptor::default());
    PostTarget {
        _tex: tex,
        view,
        width,
        height,
    }
}

fn make_param_buf(render_device: &RenderDevice, label: &'static str, params: [f32; 4]) -> Buffer {
    let mut bytes = [0u8; 16];
    for (i, f) in params.into_iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
    }
    render_device.create_buffer_with_data(&BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
    })
}

#[derive(Clone)]
struct CachedSlotPvs {
    source: std::sync::Weak<crate::preview_clusters::ClusterCullData>,
    position: Vec3,
    forward: Vec3,
    has_pvs: bool,
    words: [u32; 128],
}

impl Default for CachedSlotPvs {
    fn default() -> Self {
        Self {
            source: std::sync::Weak::new(),
            position: Vec3::ZERO,
            forward: Vec3::ZERO,
            has_pvs: false,
            words: [0; 128],
        }
    }
}

impl CachedSlotPvs {
    fn update(
        &mut self,
        cull: &Arc<crate::preview_clusters::ClusterCullData>,
        position: Vec3,
        forward: Vec3,
    ) {
        // Any of the five probes can cross a voxel boundary with a small
        // motion or turn. A half-metre cell is not a visibility key.
        if self.source.as_ptr() != Arc::as_ptr(cull) {
            self.source = Arc::downgrade(cull);
        } else if self.position == position && self.forward == forward {
            return;
        }
        self.has_pvs = compute_pvs_words(cull, position, forward, &mut self.words);
        self.position = position;
        self.forward = forward;
    }
}

#[test]
fn atlas_visibility_matches_fresh_queries_on_small_moves_turns_and_seeks() {
    use crate::voxel_vis::{VisNode, VisRegion, VoxelVisibility, create_axis_masks};

    // One leaf, split vertically at x = 25 cm. The two sides have unrelated
    // visibility, though both camera poses round down to the same 0.5 m cell.
    let map = |rows| {
        let masks = create_axis_masks(1);
        Arc::new(crate::preview_clusters::ClusterCullData {
            materials: vec![],
            macro_blocks: vec![],
            clusters: vec![],
            vis_masks: vec![],
            vis: VoxelVisibility::from_parts(
                2,
                1,
                [-103., -128., -128.],
                [153., 128., 128.],
                64.,
                vec![VisNode {
                    first: 1,
                    second: 2,
                }],
                vec![
                    VisRegion { value: 0 },
                    VisRegion {
                        value: (1 << 40) | 1,
                    },
                ],
                vec![],
                vec![],
                vec![masks[0b0011], masks[0b1100]],
                rows,
            ),
        })
    };
    let mut cache = CachedSlotPvs::default();
    let front = Vec3::NEG_Z;
    let slight_turn = Vec3::new(0.05, 0., -1.).normalize();
    assert!(front.dot(slight_turn) > 0.96);
    for (scene, left, right) in [(map(vec![1, 2]), 1, 2), (map(vec![2, 1]), 2, 1)] {
        for (x, forward, expected) in [
            (0.24, front, left),
            (0.24, front, left),
            (0.26, front, right),
            (0.24, front, left),
            (0.24, slight_turn, left | right),
            (0.24, front, left),
            (3.0, front, 0),
            (0.24, front, left),
        ] {
            let pos = Vec3::X * x;
            let mut reference = [0; 128];
            let has = compute_pvs_words(&scene, pos, forward, &mut reference);
            assert_eq!(reference[0], expected);
            cache.update(&scene, pos, forward);
            assert_eq!(cache.has_pvs, has);
            assert_eq!(cache.words, reference);
        }
    }
}

/// Empty slots do not change between frames. Keep the last clear until the atlas or its output
/// configuration changes. Render nodes only have shared access to GPU state.
#[derive(Default)]
struct EmptyAtlasOutput(AtomicBool);

impl EmptyAtlasOutput {
    fn invalidate(&mut self) {
        *self.0.get_mut() = false;
    }

    fn should_draw(&mut self, active_mask: u16, output_changed: bool) -> bool {
        if active_mask != 0 || output_changed {
            self.invalidate();
        }
        !*self.0.get_mut()
    }

    fn mark_encoded(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct SlotCullScratch {
    pvs: CachedSlotPvs,
    visible_macros: Vec<(f32, usize)>,
    cands: Vec<ClusterCandidateGpu>,
    cpu_args: Vec<[u32; 5]>,
    clusters: Vec<AtlasClusterBatch>,
    overlays: Vec<AtlasClusterBatch>,
}

#[inline]
fn dist_sq_aabb_atlas(p: Vec3, min: [f32; 3], max: [f32; 3]) -> f32 {
    let dx = (min[0] - p.x).max(0.0).max(p.x - max[0]);
    let dy = (min[1] - p.y).max(0.0).max(p.y - max[1]);
    let dz = (min[2] - p.z).max(0.0).max(p.z - max[2]);
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn vis_intersects_atlas(
    pvs_words: &[u32; 128],
    masks: &[crate::preview_clusters_format::VisWordMask],
) -> bool {
    if masks.is_empty() {
        return true;
    }
    for &vw in masks {
        if (pvs_words[vw.word as usize] & vw.mask) != 0 {
            return true;
        }
    }
    false
}

/// Fast conservative normal-cone backface test avoiding unnecessary `sqrt` when front-facing.
#[inline]
fn cluster_is_backfacing_fast(
    cam_pos: Vec3,
    min: [f32; 3],
    max: [f32; 3],
    normal_cone: [i8; 4],
) -> bool {
    let cutoff = normal_cone[3];
    if cutoff >= 126 {
        return false;
    }
    let cx = (min[0] + max[0]) * 0.5;
    let cy = (min[1] + max[1]) * 0.5;
    let cz = (min[2] + max[2]) * 0.5;
    let vx = cx - cam_pos.x;
    let vy = cy - cam_pos.y;
    let vz = cz - cam_pos.z;
    let ax = f32::from(normal_cone[0]) * (1.0 / 127.0);
    let ay = f32::from(normal_cone[1]) * (1.0 / 127.0);
    let az = f32::from(normal_cone[2]) * (1.0 / 127.0);
    let d_n_raw = vx * ax + vy * ay + vz * az;
    if d_n_raw <= 0.0 {
        return false;
    }
    let hx = (max[0] - min[0]) * 0.5;
    let hy = (max[1] - min[1]) * 0.5;
    let hz = (max[2] - min[2]) * 0.5;
    let r_sq = hx * hx + hy * hy + hz * hz;
    let d2 = vx * vx + vy * vy + vz * vz;
    if d2 <= r_sq {
        return false;
    }
    let a_len_sq = ax * ax + ay * ay + az * az;
    if a_len_sq < 0.25 {
        return false;
    }
    let d_n = d_n_raw / a_len_sq.sqrt();
    let sin_a = (f32::from(cutoff) * (1.0 / 127.0)).clamp(0.0, 1.0);
    let cos_a = (1.0 - sin_a * sin_a).max(0.0).sqrt();
    let perp = (d2 - d_n * d_n).max(0.0).sqrt();
    d_n * cos_a - perp * sin_a > r_sq.sqrt()
}

/// Culls both opaque/masked Hi-Z candidates and late overlay clusters for one Grid slot in a
/// single pass using reusable per-slot scratch buffers (zero heap allocations per frame),
/// including conservative projected-size culling for sub-pixel distant map details.
#[allow(clippy::too_many_arguments)]
fn cull_slot_clusters_unified(
    cull: &Arc<ClusterCullData>,
    slot_idx: usize,
    slot: &ExtractedSlotCam,
    mat_pids: &[CachedRenderPipelineId],
    max_dist_sq: f32,
    tile_h: u32,
    use_hiz: bool,
    scratch: &mut SlotCullScratch,
) {
    scratch.pvs.update(cull, slot.pos, slot.forward);
    scratch.cands.clear();
    scratch.cpu_args.clear();
    scratch.clusters.clear();
    scratch.overlays.clear();

    let has_pvs = scratch.pvs.has_pvs;
    let pvs_words = &scratch.pvs.words;
    let mat_count = cull.materials.len();
    let lod1_dist_sq = crate::preview_clusters::LOD1_DIST_SQ;

    // Tile vertical projection scale for 67 deg vertical FOV: tile_h / (2 * tan(33.5 deg)).
    let proj_scale = tile_h.max(1) as f32 * 0.7554;
    let surface_size_k = (proj_scale / 4.5).powi(2);
    let overlay_size_k = (proj_scale / 6.0).powi(2);
    const SURFACE_SIZE_MIN_D2: f32 = 22.0 * 22.0;
    const OVERLAY_SIZE_MIN_D2: f32 = 14.0 * 14.0;

    for (mat_idx, mat) in cull.materials.iter().enumerate() {
        let is_overlay = mat.render_kind.is_overlay();
        let eff_max_dist_sq = if mat.depth_bias > 0 || is_overlay {
            max_dist_sq.min(34.0 * 34.0)
        } else if mat.mask {
            max_dist_sq.min(54.0 * 54.0)
        } else {
            max_dist_sq
        };

        scratch.visible_macros.clear();
        let macro_end = mat.macro_start + mat.macro_count;
        for mb_idx in mat.macro_start..macro_end {
            let mb = &cull.macro_blocks[mb_idx];
            let mb_d2 = dist_sq_aabb_atlas(slot.pos, mb.min, mb.max);
            if mb_d2 > eff_max_dist_sq {
                continue;
            }
            if !frustum_intersects_world_aabb(&slot.frustum, mb.min, mb.max) {
                continue;
            }
            if has_pvs {
                let vs = mb.vis_start as usize;
                let vc = mb.vis_count as usize;
                if !vis_intersects_atlas(pvs_words, &cull.vis_masks[vs..vs + vc]) {
                    continue;
                }
            }
            scratch.visible_macros.push((mb_d2, mb_idx));
        }
        if scratch.visible_macros.is_empty() {
            continue;
        }
        // Opaque surfaces benefit from front-to-back Early-Z; overlays preserve archive order.
        if !is_overlay && scratch.visible_macros.len() > 1 {
            scratch
                .visible_macros
                .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        }

        let backface_cull = !mat.double_sided;
        let emit_hiz = use_hiz && !is_overlay;
        let batch_id = (slot_idx * mat_count + mat_idx) as u32;
        let start = if emit_hiz {
            scratch.cands.len() as u32
        } else {
            scratch.cpu_args.len() as u32
        };

        for &(_, mb_idx) in &scratch.visible_macros {
            let mb = &cull.macro_blocks[mb_idx];
            let cs = mb.cluster_start as usize;
            let cc = mb.cluster_count as usize;
            for (local_i, cl) in cull.clusters[cs..cs + cc].iter().enumerate() {
                let d2 = dist_sq_aabb_atlas(slot.pos, cl.min, cl.max);
                if d2 > eff_max_dist_sq {
                    continue;
                }
                // Conservative projected screen-size culling for distant tiny map details/trims.
                if is_overlay {
                    if d2 > OVERLAY_SIZE_MIN_D2 {
                        let ex = cl.max[0] - cl.min[0];
                        let ey = cl.max[1] - cl.min[1];
                        let ez = cl.max[2] - cl.min[2];
                        if (ex * ex + ey * ey + ez * ez) * overlay_size_k < d2 {
                            continue;
                        }
                    }
                } else if d2 > SURFACE_SIZE_MIN_D2 {
                    let ex = cl.max[0] - cl.min[0];
                    let ey = cl.max[1] - cl.min[1];
                    let ez = cl.max[2] - cl.min[2];
                    if (ex * ex + ey * ey + ez * ez) * surface_size_k < d2 {
                        continue;
                    }
                }
                if !frustum_intersects_world_aabb(&slot.frustum, cl.min, cl.max) {
                    continue;
                }
                if backface_cull
                    && cluster_is_backfacing_fast(slot.pos, cl.min, cl.max, cl.normal_cone)
                {
                    continue;
                }
                if has_pvs {
                    let vs = cl.vis_start as usize;
                    let vc = cl.vis_count as usize;
                    if !vis_intersects_atlas(pvs_words, &cull.vis_masks[vs..vs + vc]) {
                        continue;
                    }
                }
                let (first_index, index_count) = if d2 > lod1_dist_sq {
                    (cl.lod1_first, cl.lod1_count)
                } else {
                    (cl.lod0_first, cl.lod0_count)
                };
                if index_count == 0 {
                    continue;
                }
                if emit_hiz {
                    scratch.cands.push(ClusterCandidateGpu {
                        min_pos: cl.min,
                        slot_id: slot_idx as u32,
                        max_pos: cl.max,
                        cluster_id: (cs + local_i) as u32,
                        index_count,
                        first_index,
                        base_vertex: cl.base_vertex,
                        batch_id,
                    });
                } else {
                    let base_v = cl.base_vertex as u32;
                    if scratch.cpu_args.len() > start as usize {
                        let prev = scratch.cpu_args.last_mut().unwrap();
                        if prev[3] == base_v && prev[2] + prev[0] == first_index {
                            prev[0] += index_count;
                            continue;
                        }
                    }
                    scratch
                        .cpu_args
                        .push([index_count, 1, first_index, base_v, 0]);
                }
            }
        }

        let count = if emit_hiz {
            scratch.cands.len() as u32 - start
        } else {
            scratch.cpu_args.len() as u32 - start
        };
        if count == 0 {
            continue;
        }
        let batch = AtlasClusterBatch {
            pipeline: mat_pids[mat_idx],
            mat_idx,
            batch_id: if emit_hiz { batch_id } else { 0 },
            indirect_offset: start as u64 * 20,
            draw_count: count,
        };
        if is_overlay {
            scratch.overlays.push(batch);
        } else {
            scratch.clusters.push(batch);
        }
    }
    if scratch.overlays.len() > 1 {
        scratch
            .overlays
            .sort_unstable_by_key(|batch| cull.materials[batch.mat_idx].overlay_rank);
    }
}

#[derive(Resource, Default)]
struct GridAtlasGpu {
    ready_to_draw: bool,
    pending_mask: AtomicU16,
    empty_output: EmptyAtlasOutput,
    full_redraw: bool,
    use_bloom: bool,
    use_fxaa: bool,
    prev_active_mask: u16,
    prev_dead_mask: u16,
    effective_mask: u16,
    projectiles: AtlasProjectiles,
    atlas_image_id: AssetId<Image>,
    tile_size: UVec2,
    depth_view: Option<TextureView>,
    _depth_tex: Option<Texture>,
    post: Option<PostTargets>,
    hiz: Option<HizTargets>,
    hiz_candidate_count: u32,
    hiz_active: bool,
    prev_slot_pos: [Vec3; SLOT_COUNT],
    prev_slot_valid: [bool; SLOT_COUNT],
    cluster_candidates: Vec<ClusterCandidateGpu>,
    batch_bases_u32: Vec<u32>,
    hiz_params_bytes: Vec<u8>,
    view_stride: u32,
    view_buf: Option<Buffer>,
    view_bg: Option<BindGroup>,
    fallback_view: Option<TextureView>,
    fallback_sampler: Option<Sampler>,
    _fallback_tex: Option<Texture>,
    hero_bones_buf: Option<Buffer>,
    hero_bones_cap: usize,
    instance_buf: Option<Buffer>,
    draw_indices_buf: Option<Buffer>,
    instance_bg: Option<BindGroup>,
    instance_cap: usize,
    draw_indices_cap: usize,
    cluster_indirect_buf: Option<Buffer>,
    cluster_indirect_cap: usize,
    cluster_cpu_args: Vec<[u32; 5]>,
    cluster_bgs: Vec<BindGroup>,
    cluster_pipelines_by_mat: Vec<CachedRenderPipelineId>,
    sky_params_buf: Option<Buffer>,
    last_sky_params: Option<Vec4>,
    sky_bg: Option<BindGroup>,
    mesh_bg_cache: HashMap<MeshBgKey, usize>,
    mesh_bgs: Vec<BindGroup>,
    mesh_pipe_cache: HashMap<(AssetId<Mesh>, u8, u8, u8), CachedRenderPipelineId>,
    slot_cull: [SlotCullScratch; SLOT_COUNT],
    slot_active: [bool; SLOT_COUNT],
    slot_clusters: [Vec<AtlasClusterBatch>; SLOT_COUNT],
    slot_overlay_clusters: [Vec<AtlasClusterBatch>; SLOT_COUNT],
    slot_opaque: [Vec<AtlasDrawCmd>; SLOT_COUNT],
    slot_transparent: [Vec<AtlasDrawCmd>; SLOT_COUNT],
    slot_opaque_runs: [Vec<AtlasDrawRun>; SLOT_COUNT],
    slot_transparent_runs: [Vec<AtlasDrawRun>; SLOT_COUNT],
    draw_indices_u32: Vec<u32>,
    model_owners: Option<Box<GridModelOwners>>,
    view_bytes: Vec<u8>,
    inst_gpu: Vec<AtlasInstanceGpu>,
    prof_frames: u32,
    prof_extract_us: u64,
    prof_cull_us: u64,
    prof_mesh_us: u64,
    prof_upload_us: u64,
    prof_node_us: Arc<std::sync::atomic::AtomicU64>,
}

impl GridAtlasGpu {
    fn mark_encoded(&self) {
        self.pending_mask.store(0, Ordering::Relaxed);
        if self.effective_mask == 0 {
            self.empty_output.mark_encoded();
        }
    }

    fn schedule_slots(
        &mut self,
        state: &mut GridAtlasExtract,
        active_mask: u16,
        target_changed: bool,
    ) -> u16 {
        let pending = *self.pending_mask.get_mut();
        self.full_redraw = active_mask == 0
            || target_changed
            || pending == ALL_SLOTS_MASK
            || active_mask != self.prev_active_mask
            || state.dirty_mask == ALL_SLOTS_MASK;
        self.prev_active_mask = active_mask;
        let mut dirty = if self.full_redraw {
            active_mask
        } else {
            active_mask & (state.dirty_mask | pending)
        };

        // A short lifetime can fall entirely between two updates of a tile.
        // Merge in entity order (the same invariant as projectile interpolation).
        // On rewind or a source cut, retire the old view even if a projectile
        // with the same local identity is live again.
        let current = &mut state.projectiles;
        if !self.full_redraw {
            let cut =
                current.clock < self.projectiles.clock || current.scope != self.projectiles.scope;
            let mut old = self.projectiles.samples.iter().peekable();
            for sample in &mut current.samples {
                while let Some(prev) = old.next_if(|p| p.entity_index < sample.entity_index) {
                    dirty |= prev.eligible;
                }
                if let Some(prev) = old.next_if(|p| p.entity_index == sample.entity_index) {
                    if !cut && prev.key == sample.key {
                        sample.eligible = prev.eligible;
                        continue;
                    }
                    dirty |= prev.eligible;
                }
                sample.eligible =
                    sample.visible_slots(active_mask, &state.slots, state.preview_distance);
                dirty |= sample.eligible;
            }
            for retired in old {
                dirty |= retired.eligible;
            }
        }

        // Motion never schedules extra tiles. Remember tiles that refreshed
        // mid-flight too, so retirement cleans them even without a current pose.
        // These are eligible slots, not proof that a GPU draw was submitted.
        for sample in &mut current.samples {
            sample.eligible |= sample.visible_slots(
                dirty & !sample.eligible,
                &state.slots,
                state.preview_distance,
            );
        }
        std::mem::swap(&mut self.projectiles, current);
        self.effective_mask = dirty & active_mask;
        // A full pass must also clear departed tiles, even if the next Low phase skips them.
        *self.pending_mask.get_mut() = if self.full_redraw {
            ALL_SLOTS_MASK
        } else {
            self.effective_mask
        };
        self.effective_mask
    }
}

#[inline]
fn align_up_256(size: usize) -> usize {
    (size + 255) & !255
}

fn initial_hiz_visibility(word_count: usize) -> Vec<u32> {
    let word_size = std::mem::size_of::<u32>();
    let mut words = vec![1; align_up_256(word_count * word_size) / word_size];
    words[word_count..].fill(0);
    words
}

type AtlasPreparePipelines<'w> = (
    Option<Res<'w, AtlasClusterPipeline>>,
    Option<Res<'w, AtlasMeshPipeline>>,
    Option<Res<'w, AtlasPostPipelines>>,
    Option<Res<'w, AtlasHizPipelines>>,
    Option<Res<'w, AtlasSkyPipeline>>,
);

#[allow(clippy::too_many_arguments)]
fn prepare_grid_atlas(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline_cache: Res<PipelineCache>,
    (cluster_pipeline, mesh_pipeline, post_pipelines, hiz_pipelines, sky_pipeline): AtlasPreparePipelines,
    mut cluster_pipelines: ResMut<SpecializedRenderPipelines<AtlasClusterPipeline>>,
    mut mesh_pipelines: ResMut<SpecializedRenderPipelines<AtlasMeshPipeline>>,
    render_meshes: Res<RenderAssets<RenderMesh>>,
    mesh_allocator: Res<MeshAllocator>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    gpu_buffers: Res<RenderAssets<GpuShaderStorageBuffer>>,
    cluster_state: Res<ClusterExtractState>,
    cluster_gpu: Res<ClusterGpuState>,
    mut state: ResMut<GridAtlasExtract>,
    stats: Res<GridAtlasStats>,
    mut gpu: ResMut<GridAtlasGpu>,
) {
    let gpu = &mut *gpu;
    gpu.ready_to_draw = false;
    if let Some(owners) = &mut gpu.model_owners {
        owners.begin(None);
    }
    gpu.hiz_active = false;
    gpu.hiz_candidate_count = 0;
    if !state.active {
        *gpu.pending_mask.get_mut() = ALL_SLOTS_MASK;
        gpu.empty_output.invalidate();
        gpu.prev_slot_valid.fill(false);
        stats.0.store(0, Ordering::Relaxed);
        return;
    }

    let tile_size = if state.tile_size.min_element() > 0 {
        state.tile_size
    } else {
        UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H)
    };
    let active_mask = state.active_mask();
    let use_bloom = state.use_bloom;
    // Skip separate full-atlas FXAA pass unless Full preset displays tiles near/above native atlas size.
    let use_fxaa = state.fxaa_allowed && state.tile_pixel_width > (ATLAS_TILE_W as f32 * 0.90);
    let target_changed = gpu.atlas_image_id != state.atlas_image_id || gpu.tile_size != tile_size;
    let dead_changed = state.dead_mask ^ gpu.prev_dead_mask;
    if dead_changed != 0 {
        state.dirty_mask |= dead_changed;
        gpu.prev_dead_mask = state.dead_mask;
    }
    let output_changed = target_changed
        || gpu.use_bloom != use_bloom
        || gpu.use_fxaa != use_fxaa
        || dead_changed != 0;
    if !gpu.empty_output.should_draw(active_mask, output_changed) {
        return;
    }
    // Keep scheduled work pending across early returns in both prepare and the render node.
    let effective_mask = gpu.schedule_slots(&mut state, active_mask, target_changed);
    let state = &*state;
    if let Some(key) = state.cue_audit.model_key() {
        gpu.model_owners.get_or_insert_with(Box::default).begin(Some(key));
    }

    for s in 0..SLOT_COUNT {
        gpu.slot_active[s] = state.slots[s].active;
        gpu.slot_clusters[s].clear();
        gpu.slot_overlay_clusters[s].clear();
        gpu.slot_opaque[s].clear();
        gpu.slot_transparent[s].clear();
        gpu.slot_opaque_runs[s].clear();
        gpu.slot_transparent_runs[s].clear();
    }
    gpu.cluster_cpu_args.clear();
    gpu.cluster_candidates.clear();
    gpu.draw_indices_u32.clear();

    let (Some(c_pipe), Some(m_pipe), Some(p_pipe)) =
        (cluster_pipeline, mesh_pipeline, post_pipelines)
    else {
        return;
    };
    gpu.atlas_image_id = state.atlas_image_id;
    let hdr_format = c_pipe.hdr_format;
    gpu.use_bloom = use_bloom;
    gpu.use_fxaa = use_fxaa;
    let atlas_w = tile_size.x * ATLAS_COLS;
    let atlas_h = tile_size.y * ATLAS_ROWS;
    let mut depth_recreated = false;
    if gpu.tile_size != tile_size {
        gpu.tile_size = tile_size;
        gpu.depth_view = None;
        gpu._depth_tex = None;
        gpu.post = None;
        depth_recreated = true;
    }

    // 1. Ensure depth texture (with TEXTURE_BINDING for Hi-Z pyramid) + HDR/bloom/(lazy LDR) post targets.
    if gpu.depth_view.is_none() {
        let depth = create_target_tex(
            &render_device,
            "grid_atlas_depth",
            atlas_w,
            atlas_h,
            TextureFormat::Depth32Float,
            true,
        );
        gpu.depth_view = Some(depth.view);
        gpu._depth_tex = Some(depth._tex);
        depth_recreated = true;
    }

    if gpu.post.is_none() {
        let hdr = create_target_tex(
            &render_device,
            "grid_atlas_hdr",
            atlas_w,
            atlas_h,
            hdr_format,
            true,
        );
        // Start bloom at 1/4 resolution -> 1/8 -> 1/4: 3 passes instead of 5
        // and 4x fewer pixels, keeping tile borders aligned to exact integer multiples.
        let w4 = (atlas_w / 4).max(1);
        let h4 = (atlas_h / 4).max(1);
        let w8 = (atlas_w / 8).max(1);
        let h8 = (atlas_h / 8).max(1);
        let bloom_down = [
            create_target_tex(&render_device, "atlas_bloom_d0", w4, h4, hdr_format, true),
            create_target_tex(&render_device, "atlas_bloom_d1", w8, h8, hdr_format, true),
        ];
        let bloom_up = create_target_tex(&render_device, "atlas_bloom_u0", w4, h4, hdr_format, true);
        let sampler = render_device.create_sampler(&SamplerDescriptor {
            label: Some("atlas_post_linear_clamp"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        });
        let single_layout = pipeline_cache.get_bind_group_layout(&p_pipe.single_layout);
        let dual_layout = pipeline_cache.get_bind_group_layout(&p_pipe.dual_layout);

        let pre_base = [1.5 / atlas_w as f32, 1.5 / atlas_h as f32, 0.0];
        let comp_base = [1.0 / w4 as f32, 1.0 / h4 as f32, 0.10];
        let b_pre = make_param_buf(
            &render_device,
            "atlas_post_pre_params",
            [pre_base[0], pre_base[1], pre_base[2], state.dead_mask as f32],
        );
        let b_d1 = make_param_buf(
            &render_device,
            "atlas_post_d1_params",
            [1.0 / w4 as f32, 1.0 / h4 as f32, 0.0, 0.0],
        );
        let b_u0 = make_param_buf(
            &render_device,
            "atlas_post_u0_params",
            [1.0 / w8 as f32, 1.0 / h8 as f32, 0.85, 0.0],
        );
        let b_comp = make_param_buf(
            &render_device,
            "atlas_post_comp_params",
            [comp_base[0], comp_base[1], comp_base[2], state.dead_mask as f32],
        );

        let prefilter_bg = render_device.create_bind_group(
            "atlas_post_pre_bg",
            &single_layout,
            &BindGroupEntries::sequential((&hdr.view, &sampler, b_pre.as_entire_binding())),
        );
        let down1_bg = render_device.create_bind_group(
            "atlas_post_d1_bg",
            &single_layout,
            &BindGroupEntries::sequential((&bloom_down[0].view, &sampler, b_d1.as_entire_binding())),
        );
        let up0_bg = render_device.create_bind_group(
            "atlas_post_u0_bg",
            &dual_layout,
            &BindGroupEntries::sequential((
                &bloom_down[1].view,
                &bloom_down[0].view,
                &sampler,
                b_u0.as_entire_binding(),
            )),
        );
        let composite_bg = render_device.create_bind_group(
            "atlas_post_comp_bg",
            &dual_layout,
            &BindGroupEntries::sequential((
                &hdr.view,
                &bloom_up.view,
                &sampler,
                b_comp.as_entire_binding(),
            )),
        );
        gpu.post = Some(PostTargets {
            hdr,
            ldr: None,
            bloom_down,
            bloom_up,
            sampler,
            prefilter_bg,
            down1_bg,
            up0_bg,
            composite_bg,
            fxaa_bg: None,
            _fxaa_param_buf: None,
            pre_param_buf: b_pre,
            comp_param_buf: b_comp,
            pre_base,
            comp_base,
            last_dead_mask: state.dead_mask,
            _param_bufs: vec![b_d1, b_u0],
        });
    } else if let Some(post) = gpu.post.as_mut()
        && post.last_dead_mask != state.dead_mask
    {
        post.last_dead_mask = state.dead_mask;
        let write_params = |buf: &Buffer, base: [f32; 3], mask: u16| {
            let mut bytes = [0u8; 16];
            for (i, f) in [base[0], base[1], base[2], mask as f32].into_iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
            }
            render_queue.write_buffer(buf, 0, &bytes);
        };
        write_params(&post.pre_param_buf, post.pre_base, state.dead_mask);
        write_params(&post.comp_param_buf, post.comp_base, state.dead_mask);
    }

    // Lazily allocate the LDR FXAA intermediate texture only when FXAA is actually enabled
    // (saves ~12.3 MB VRAM on 1080p/900p/720p displays where bilinear UI downscale supersedes FXAA).
    if gpu.use_fxaa
        && let Some(post) = gpu.post.as_mut()
        && post.ldr.is_none()
    {
        let ldr = create_target_tex(
            &render_device,
            "grid_atlas_ldr",
            atlas_w,
            atlas_h,
            TextureFormat::Rgba8UnormSrgb,
            true,
        );
        let b_fxaa = make_param_buf(
            &render_device,
            "atlas_post_fxaa_params",
            [1.0 / atlas_w as f32, 1.0 / atlas_h as f32, 0.0, 0.0],
        );
        let single_layout = pipeline_cache.get_bind_group_layout(&p_pipe.single_layout);
        let fxaa_bg = render_device.create_bind_group(
            "atlas_post_fxaa_bg",
            &single_layout,
            &BindGroupEntries::sequential((&ldr.view, &post.sampler, b_fxaa.as_entire_binding())),
        );
        post.ldr = Some(ldr);
        post.fxaa_bg = Some(fxaa_bg);
        post._fxaa_param_buf = Some(b_fxaa);
    }

    // 2. Ensure 1x1 white fallback texture + sampler.
    if gpu.fallback_view.is_none() {
        let tex = render_device.create_texture_with_data(
            &render_queue,
            &TextureDescriptor {
                label: Some("grid_atlas_white"),
                size: Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8UnormSrgb,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            },
            Default::default(),
            &[255, 255, 255, 255],
        );
        gpu.fallback_view = Some(tex.create_view(&TextureViewDescriptor::default()));
        gpu._fallback_tex = Some(tex);
        gpu.fallback_sampler = Some(render_device.create_sampler(&SamplerDescriptor {
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }));
    }

    // 3. Ensure view dynamic uniform buffer + bind group.
    if gpu.view_stride == 0 {
        let align = render_device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(256);
        let stride = (lights::uniform_size(176) as u32).div_ceil(align) * align;
        gpu.view_stride = stride;
        let buf = render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_views"),
            size: (stride as usize * SLOT_COUNT) as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = pipeline_cache.get_bind_group_layout(&c_pipe.view_layout);
        gpu.view_bg = Some(render_device.create_bind_group(
            "grid_atlas_view_bg",
            &layout,
            &BindGroupEntries::single(bevy::render::render_resource::BindingResource::Buffer(
                bevy::render::render_resource::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: NonZeroU64::new(lights::uniform_size(176) as u64),
                },
            )),
        ));
        gpu.view_buf = Some(buf);
    }

    // Write view uniforms for active slots using a reused scratch buffer.
    if let Some(view_buf) = gpu.view_buf.clone() {
        let stride = gpu.view_stride as usize;
        let total = stride * SLOT_COUNT;
        gpu.view_bytes.clear();
        gpu.view_bytes.resize(total, 0);
        for (s, slot) in state.slots.iter().enumerate() {
            if (effective_mask & (1u16 << s)) == 0 {
                continue;
            }
            let base = s * stride;
            let mut off = base;
            let write_f32s = |dst: &mut [u8], off: &mut usize, vals: &[f32]| {
                let raw: &[u8] = cast_slice(vals);
                dst[*off..*off + raw.len()].copy_from_slice(raw);
                *off += raw.len();
            };
            write_f32s(&mut gpu.view_bytes, &mut off, &slot.clip_from_world.to_cols_array());
            write_f32s(&mut gpu.view_bytes, &mut off, &slot.world_from_view.to_cols_array());
            write_f32s(
                &mut gpu.view_bytes,
                &mut off,
                &[slot.pos.x, slot.pos.y, slot.pos.z, 1.0],
            );
            let fog_with_sky = [
                state.fog_range.x,
                state.fog_range.y,
                state.fog_range.z,
                cluster_gpu.skybox_params.w,
            ];
            write_f32s(&mut gpu.view_bytes, &mut off, &fog_with_sky);
            write_f32s(&mut gpu.view_bytes, &mut off, &slot.sky_params.to_array());
            if lights::particle_lights_enabled() && slot.layers_mask & 1 != 0 {
                let sources = lights::select_lights(
                    &state.particle_lights, slot.pos, &slot.frustum, state.preview_distance,
                );
                let bytes = bytes_of(&sources);
                gpu.view_bytes[off..off + bytes.len()].copy_from_slice(bytes);
            }
        }
        render_queue.write_buffer(&view_buf, 0, &gpu.view_bytes);
    }

    // 4. Upload hero skinning bone buffer.
    let needed_bone_bytes = (state.hero_bones.len() * 64).max(64);
    let mut bones_reallocated = false;
    if needed_bone_bytes > gpu.hero_bones_cap {
        let cap = align_up_256((needed_bone_bytes * 3 / 2).max(64 * 1024));
        gpu.hero_bones_buf = Some(render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_hero_bones"),
            size: cap as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        gpu.hero_bones_cap = cap;
        bones_reallocated = true;
    }
    if let Some(buf) = &gpu.hero_bones_buf {
        render_queue.write_buffer(buf, 0, cast_slice(&state.hero_bones));
    }
    if bones_reallocated {
        gpu.mesh_bg_cache.clear();
        gpu.mesh_bgs.clear();
    }

    // 5. Build Skybox bind group + Cluster material bindgroups & cull clusters per active dirty slot.
    if gpu.sky_params_buf.is_none() {
        gpu.sky_params_buf = Some(render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_sky_params"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        gpu.last_sky_params = None;
    }
    if gpu.last_sky_params != Some(cluster_gpu.skybox_params)
        && let Some(buf) = &gpu.sky_params_buf
    {
        render_queue.write_buffer(buf, 0, cast_slice(&cluster_gpu.skybox_params.to_array()));
        gpu.last_sky_params = Some(cluster_gpu.skybox_params);
    }
    if gpu.sky_bg.is_none()
        && let (Some(sky_pipe), Some(sky_view), Some(sky_sampler), Some(sky_buf)) = (
            sky_pipeline.as_deref(),
            cluster_gpu.skybox_view.as_ref(),
            cluster_gpu.skybox_sampler.as_ref(),
            gpu.sky_params_buf.as_ref(),
        )
    {
        let layout = pipeline_cache.get_bind_group_layout(&sky_pipe.sky_layout);
        gpu.sky_bg = Some(render_device.create_bind_group(
            "atlas_sky_cube_bg",
            &layout,
            &BindGroupEntries::sequential((sky_view, sky_sampler, sky_buf.as_entire_binding())),
        ));
    }

    let Some(cull) = &cluster_state.cull else {
        return;
    };
    if cluster_gpu.vertex_buffer.is_none() || cluster_gpu.index_buffer.is_none() {
        return;
    }
    if gpu.cluster_bgs.len() != cull.materials.len() {
        let (Some(lm_view), Some(lm_sampler), Some(sky_view), Some(sky_sampler)) = (
            &cluster_gpu.lightmap_view,
            &cluster_gpu.lightmap_sampler,
            &cluster_gpu.skybox_view,
            &cluster_gpu.skybox_sampler,
        ) else {
            return;
        };
        let mut built = Vec::with_capacity(cull.materials.len());
        let mut pids = Vec::with_capacity(cull.materials.len());
        let layout = pipeline_cache.get_bind_group_layout(&c_pipe.mat_layout);
        for mat in &cull.materials {
            let Some(albedo) = gpu_images.get(mat.page_id) else {
                return;
            };
            built.push(render_device.create_bind_group(
                "atlas_cluster_mat_bg",
                &layout,
                &BindGroupEntries::sequential((
                    &albedo.texture_view,
                    &albedo.sampler,
                    lm_view,
                    lm_sampler,
                    sky_view,
                    sky_sampler,
                )),
            ));
            pids.push(cluster_pipelines.specialize(
                &pipeline_cache,
                &c_pipe,
                AtlasClusterKey {
                    mask: mat.mask,
                    double_sided: mat.double_sided,
                    depth_bias: mat.depth_bias,
                    render_kind: mat.render_kind,
                },
            ));
        }
        gpu.cluster_bgs = built;
        gpu.cluster_pipelines_by_mat = pids;
    }

    let max_dist_sq = (state.preview_distance + 1.5).powi(2);
    let mut total_drawn = 0usize;

    // Cull map clusters (both Hi-Z surface candidates and late overlays) + PVS updates across all
    // dirty active slots in ONE parallel ComputeTaskPool pass with zero per-frame scratch allocs.
    let t_cull = std::time::Instant::now();
    let hiz_ready = cluster_gpu.supports_multi_draw
        && hiz_pipelines.as_ref().is_some_and(|hp| {
            pipeline_cache.get_compute_pipeline(hp.pass1_pipe).is_some()
                && pipeline_cache.get_compute_pipeline(hp.build_0_3_pipe).is_some()
                && pipeline_cache.get_compute_pipeline(hp.build_4_6_pipe).is_some()
                && pipeline_cache.get_compute_pipeline(hp.pass2_pipe).is_some()
        });
    let num_clusters = cull.clusters.len().max(1);
    let mat_count = cull.materials.len().max(1);
    let total_batches = SLOT_COUNT * mat_count;
    let use_hiz_cull = hiz_ready && hiz_pipelines.is_some() && gpu.depth_view.is_some();

    if use_hiz_cull && let (Some(hp), Some(depth_view)) = (hiz_pipelines.as_ref(), gpu.depth_view.as_ref()) {
        let need_new_hiz = gpu.hiz.as_ref().is_none_or(|h| {
            h.vis_cluster_count != num_clusters || h.batch_cap < total_batches
        });
        if need_new_hiz {
            let hiz_tex = render_device.create_texture(&TextureDescriptor {
                label: Some("grid_atlas_hiz"),
                size: Extent3d {
                    width: HIZ_ATLAS_W,
                    height: HIZ_ATLAS_H,
                    depth_or_array_layers: 1,
                },
                mip_level_count: HIZ_MIPS,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::R32Float,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let full_view = hiz_tex.create_view(&TextureViewDescriptor {
                label: Some("grid_atlas_hiz_full"),
                base_mip_level: 0,
                mip_level_count: Some(HIZ_MIPS),
                ..default()
            });
            let mip_views: Vec<TextureView> = (0..HIZ_MIPS)
                .map(|m| {
                    hiz_tex.create_view(&TextureViewDescriptor {
                        label: Some("grid_atlas_hiz_mip"),
                        base_mip_level: m,
                        mip_level_count: Some(1),
                        ..default()
                    })
                })
                .collect();
            let params_buf = render_device.create_buffer(&BufferDescriptor {
                label: Some("grid_atlas_hiz_params"),
                size: align_up_256(HIZ_PARAMS_BYTES) as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let vis_init = initial_hiz_visibility(SLOT_COUNT * num_clusters);
            let vis_buf = render_device.create_buffer_with_data(&BufferInitDescriptor {
                label: Some("grid_atlas_hiz_vis"),
                contents: cast_slice(&vis_init),
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            });
            let batch_cap = total_batches.max(64);
            let batch_bytes = align_up_256(batch_cap * 4) as u64;
            let batch_bases_buf = render_device.create_buffer(&BufferDescriptor {
                label: Some("grid_atlas_hiz_batch_bases"),
                size: batch_bytes,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let counts_p1_buf = render_device.create_buffer(&BufferDescriptor {
                label: Some("grid_atlas_hiz_counts_p1"),
                size: batch_bytes,
                usage: BufferUsages::INDIRECT | BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let counts_p2_buf = render_device.create_buffer(&BufferDescriptor {
                label: Some("grid_atlas_hiz_counts_p2"),
                size: batch_bytes,
                usage: BufferUsages::INDIRECT | BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let b03_layout = pipeline_cache.get_bind_group_layout(&hp.build_0_3_layout);
            let build_0_3_bg = render_device.create_bind_group(
                "atlas_hiz_build_0_3_bg",
                &b03_layout,
                &BindGroupEntries::sequential((
                    params_buf.as_entire_binding(),
                    depth_view,
                    &mip_views[0],
                    &mip_views[1],
                    &mip_views[2],
                    &mip_views[3],
                )),
            );
            let b46_layout = pipeline_cache.get_bind_group_layout(&hp.build_4_6_layout);
            let build_4_6_bg = render_device.create_bind_group(
                "atlas_hiz_build_4_6_bg",
                &b46_layout,
                &BindGroupEntries::sequential((
                    params_buf.as_entire_binding(),
                    &mip_views[3],
                    &mip_views[4],
                    &mip_views[5],
                    &mip_views[6],
                )),
            );
            gpu.hiz = Some(HizTargets {
                _hiz_tex: hiz_tex,
                full_view,
                mip_views,
                build_0_3_bg,
                build_4_6_bg,
                params_buf,
                vis_buf,
                vis_cluster_count: num_clusters,
                batch_bases_buf,
                counts_p1_buf,
                counts_p2_buf,
                batch_cap,
                cand_buf: None,
                cand_cap: 0,
                ind_pass1_buf: None,
                ind_pass2_buf: None,
                ind_cap: 0,
                pass1_bg: None,
                pass2_bg: None,
            });
            gpu.prev_slot_valid.fill(false);
        } else if depth_recreated && let Some(hiz) = gpu.hiz.as_mut() {
            let b03_layout = pipeline_cache.get_bind_group_layout(&hp.build_0_3_layout);
            hiz.build_0_3_bg = render_device.create_bind_group(
                "atlas_hiz_build_0_3_bg",
                &b03_layout,
                &BindGroupEntries::sequential((
                    hiz.params_buf.as_entire_binding(),
                    depth_view,
                    &hiz.mip_views[0],
                    &hiz.mip_views[1],
                    &hiz.mip_views[2],
                    &hiz.mip_views[3],
                )),
            );
        }
    }

    {
        let mat_pids = &gpu.cluster_pipelines_by_mat;
        let slot_cull = &mut gpu.slot_cull;
        let tile_h = tile_size.y;
        ComputeTaskPool::get().scope(|scope| {
            for (s, scratch) in slot_cull.iter_mut().enumerate() {
                if (effective_mask & (1u16 << s)) == 0 {
                    continue;
                }
                let slot = &state.slots[s];
                scope.spawn(async move {
                    cull_slot_clusters_unified(
                        cull,
                        s,
                        slot,
                        mat_pids,
                        max_dist_sq,
                        tile_h,
                        use_hiz_cull,
                        scratch,
                    );
                });
            }
        });
    }

    if use_hiz_cull {
        gpu.batch_bases_u32.clear();
        gpu.batch_bases_u32.resize(total_batches, 0);
    }
    for s in 0..SLOT_COUNT {
        if (effective_mask & (1u16 << s)) == 0 {
            continue;
        }
        let scratch = &mut gpu.slot_cull[s];
        let cand_base_bytes = gpu.cluster_candidates.len() as u64 * 20;
        let cpu_base_bytes = gpu.cluster_cpu_args.len() as u64 * 20;
        if use_hiz_cull {
            for b in &mut scratch.clusters {
                b.indirect_offset += cand_base_bytes;
                gpu.batch_bases_u32[b.batch_id as usize] = (b.indirect_offset / 20) as u32;
                total_drawn += b.draw_count as usize;
            }
            gpu.cluster_candidates.extend_from_slice(&scratch.cands);
        } else {
            for b in &mut scratch.clusters {
                b.indirect_offset += cpu_base_bytes;
                total_drawn += b.draw_count as usize;
            }
        }
        for b in &mut scratch.overlays {
            b.indirect_offset += cpu_base_bytes;
            total_drawn += b.draw_count as usize;
        }
        gpu.cluster_cpu_args.extend_from_slice(&scratch.cpu_args);
        gpu.slot_clusters[s].extend_from_slice(&scratch.clusters);
        gpu.slot_overlay_clusters[s].extend_from_slice(&scratch.overlays);
    }

    if use_hiz_cull && let Some(hp) = hiz_pipelines.as_ref() {
        let mut reset_mask = 0u32;
        for (s, slot) in state.slots.iter().enumerate() {
            if (effective_mask & (1u16 << s)) == 0 {
                continue;
            }
            let jumped = !gpu.prev_slot_valid[s]
                || slot.pos.distance_squared(gpu.prev_slot_pos[s]) > 64.0;
            if jumped {
                reset_mask |= 1u32 << s;
            }
            gpu.prev_slot_pos[s] = slot.pos;
            gpu.prev_slot_valid[s] = true;
        }

        let cand_count = gpu.cluster_candidates.len();
        if cand_count > 0 && let Some(hiz) = gpu.hiz.as_mut() {
            let needed_cand = cand_count * std::mem::size_of::<ClusterCandidateGpu>();
            let needed_ind = cand_count * 20;
            let mut rebind = hiz.pass1_bg.is_none() || hiz.pass2_bg.is_none();
            if needed_cand > hiz.cand_cap {
                let cap = align_up_256((needed_cand * 3 / 2).max(64 * 1024));
                hiz.cand_buf = Some(render_device.create_buffer(&BufferDescriptor {
                    label: Some("atlas_hiz_candidates"),
                    size: cap as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                hiz.cand_cap = cap;
                rebind = true;
            }
            if needed_ind > hiz.ind_cap {
                let cap = align_up_256((needed_ind * 3 / 2).max(64 * 1024));
                hiz.ind_pass1_buf = Some(render_device.create_buffer(&BufferDescriptor {
                    label: Some("atlas_hiz_indirect_p1"),
                    size: cap as u64,
                    usage: BufferUsages::INDIRECT | BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }));
                hiz.ind_pass2_buf = Some(render_device.create_buffer(&BufferDescriptor {
                    label: Some("atlas_hiz_indirect_p2"),
                    size: cap as u64,
                    usage: BufferUsages::INDIRECT | BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }));
                hiz.ind_cap = cap;
                rebind = true;
            }
            if rebind
                && let (Some(cb), Some(i1), Some(i2)) =
                    (&hiz.cand_buf, &hiz.ind_pass1_buf, &hiz.ind_pass2_buf)
            {
                let p1_layout = pipeline_cache.get_bind_group_layout(&hp.pass1_layout);
                hiz.pass1_bg = Some(render_device.create_bind_group(
                    "atlas_hiz_pass1_bg",
                    &p1_layout,
                    &BindGroupEntries::sequential((
                        hiz.params_buf.as_entire_binding(),
                        cb.as_entire_binding(),
                        hiz.vis_buf.as_entire_binding(),
                        hiz.batch_bases_buf.as_entire_binding(),
                        hiz.counts_p1_buf.as_entire_binding(),
                        i1.as_entire_binding(),
                    )),
                ));
                let p2_layout = pipeline_cache.get_bind_group_layout(&hp.pass2_layout);
                hiz.pass2_bg = Some(render_device.create_bind_group(
                    "atlas_hiz_pass2_bg",
                    &p2_layout,
                    &BindGroupEntries::sequential((
                        hiz.params_buf.as_entire_binding(),
                        cb.as_entire_binding(),
                        &hiz.full_view,
                        hiz.vis_buf.as_entire_binding(),
                        hiz.batch_bases_buf.as_entire_binding(),
                        hiz.counts_p2_buf.as_entire_binding(),
                        i2.as_entire_binding(),
                    )),
                ));
            }

            gpu.hiz_params_bytes.clear();
            gpu.hiz_params_bytes.reserve(HIZ_PARAMS_BYTES);
            let hdr_u32 = [
                cand_count as u32,
                hiz.vis_cluster_count as u32,
                u32::from(effective_mask),
                reset_mask,
                tile_size.x,
                tile_size.y,
                0u32,
                0u32,
            ];
            gpu.hiz_params_bytes.extend_from_slice(bytes_of(&hdr_u32));
            for slot in &state.slots {
                gpu.hiz_params_bytes.extend_from_slice(bytes_of(&slot.clip_from_world));
            }
            render_queue.write_buffer(&hiz.params_buf, 0, &gpu.hiz_params_bytes);
            render_queue.write_buffer(&hiz.batch_bases_buf, 0, cast_slice(&gpu.batch_bases_u32));

            if let Some(cb) = &hiz.cand_buf {
                render_queue.write_buffer(cb, 0, cast_slice(&gpu.cluster_candidates));
            }
            gpu.hiz_candidate_count = cand_count as u32;
            gpu.hiz_active = true;
        }
    }

    if !gpu.cluster_cpu_args.is_empty() && cluster_gpu.supports_multi_draw {
        let needed = gpu.cluster_cpu_args.len() * 20;
        if needed > gpu.cluster_indirect_cap {
            let cap = align_up_256((needed * 3 / 2).max(64 * 1024));
            gpu.cluster_indirect_buf = Some(render_device.create_buffer(&BufferDescriptor {
                label: Some("atlas_cluster_indirect"),
                size: cap as u64,
                usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            gpu.cluster_indirect_cap = cap;
        }
        if let Some(buf) = &gpu.cluster_indirect_buf {
            render_queue.write_buffer(buf, 0, cast_slice(&gpu.cluster_cpu_args));
        }
    }
    let cull_us = t_cull.elapsed().as_micros() as u64;

    // 6. Cull & collect instances + draw commands for all non-map meshes.
    let t_mesh = std::time::Instant::now();
    gpu.inst_gpu.clear();
    gpu.inst_gpu.reserve(state.items.len());
    let mut inst_idx: u32 = 0;

        let res_layout = pipeline_cache.get_bind_group_layout(&m_pipe.res_layout);
    // Bound bind-group and pipeline caches across match switches / long tournament sessions
    // so retired hero textures, destructible chunk meshes, and particle batches cannot leak VRAM/RAM.
    if active_mask == 0 || gpu.mesh_bgs.len() > 2048 {
        gpu.mesh_bgs.clear();
        gpu.mesh_bg_cache.clear();
    }
    if active_mask == 0 || gpu.mesh_pipe_cache.len() > 4096 {
        gpu.mesh_pipe_cache.clear();
    }
    let (Some(fb_view), Some(fb_samp), Some(hero_bones_buf)) = (
        gpu.fallback_view.clone(),
        gpu.fallback_sampler.clone(),
        gpu.hero_bones_buf.clone(),
    ) else {
        return;
    };

    for (item_index, item) in state.items.iter().enumerate() {
        let Some(gpu_mesh) = render_meshes.get(item.mesh_id) else {
            continue;
        };
        let bg_key = MeshBgKey {
            base_tex: item.base_tex,
            emissive_tex: item.emissive_tex,
            bone_buf: item.bone_buf,
            use_hero_bones: item.use_hero_bones,
        };
        let bg_idx = if let Some(&idx) = gpu.mesh_bg_cache.get(&bg_key) {
            idx
        } else {
            let texture = |id| match id {
                Some(id) => gpu_images
                    .get(id)
                    .map(|img| (&img.texture_view, &img.sampler)),
                None => Some((&fb_view, &fb_samp)),
            };
            let Some((b_view, b_samp)) = texture(item.base_tex) else {
                continue;
            };
            let Some((e_view, e_samp)) = texture(item.emissive_tex) else {
                continue;
            };
            let bone_buffer = if let Some(buf_id) = item.bone_buf {
                let Some(gb) = gpu_buffers.get(buf_id) else {
                    continue;
                };
                &gb.buffer
            } else {
                &hero_bones_buf
            };
            let bg = render_device.create_bind_group(
                "atlas_mesh_res_bg",
                &res_layout,
                &BindGroupEntries::sequential((
                    b_view,
                    b_samp,
                    e_view,
                    e_samp,
                    bone_buffer.as_entire_binding(),
                )),
            );
            let idx = gpu.mesh_bgs.len();
            gpu.mesh_bgs.push(bg);
            gpu.mesh_bg_cache.insert(bg_key, idx);
            idx
        };

        let pipe_key = (item.mesh_id, item.cull, item.alpha, item.mode);
        let pid = if let Some(&cached) = gpu.mesh_pipe_cache.get(&pipe_key) {
            cached
        } else {
            let specialized = mesh_pipelines.specialize(
                &pipeline_cache,
                &m_pipe,
                AtlasMeshKey {
                    layout: gpu_mesh.layout.clone(),
                    topology: gpu_mesh.primitive_topology(),
                    cull: item.cull,
                    alpha: item.alpha,
                    mode: item.mode,
                },
            );
            gpu.mesh_pipe_cache.insert(pipe_key, specialized);
            specialized
        };

        // Precompute world-space bounding sphere and padded OBB once instead of 12x per item!
        // Keep heroes, big objectives, ziplines, and large effects at full preview_distance (95m),
        // while culling sub-pixel distant troopers/breakables/small particle batches past ~50m.
        let bounds_pre = item.aabb.map(|aabb| {
            let card = objective_card_bounds(item.mode, item.extra[0], &aabb, &item.world_affine);
            let (world_center, radius) = if let Some(bounds) = card.as_ref() {
                (Vec3::from(bounds.center), bounds.radius)
            } else if let Some(part) = item.health_bar {
                part.range_bounds(&item.world_from_local)
            } else {
                let center = Vec3::from(item.world_affine.transform_point3a(aabb.center));
                let radius = (item.world_affine.matrix3.x_axis.abs() * aabb.half_extents.x
                    + item.world_affine.matrix3.y_axis.abs() * aabb.half_extents.y
                    + item.world_affine.matrix3.z_axis.abs() * aabb.half_extents.z)
                    .length()
                    + item.skin_margin;
                (center, radius)
            };
            let item_dist = match item.mode {
                MODE_SKINNED_LIT => state.preview_distance,
                MODE_BAKED_UNIT_LIT if radius <= 1.6 => state.preview_distance.min(42.0),
                MODE_STATIC_LIT if radius <= 2.2 => state.preview_distance.min(40.0),
                MODE_UNLIT | MODE_PARTICLE | MODE_S2_PARTICLE => {
                    particle_preview_distance(state.preview_distance, radius)
                }
                _ => state.preview_distance,
            };
            let max_d2 = (item_dist + 1.5 + radius).powi(2);
            let mut test_aabb = aabb;
            if item.skin_margin > 0.0 {
                let min_scale = item
                    .world_affine
                    .matrix3
                    .x_axis
                    .length()
                    .min(item.world_affine.matrix3.y_axis.length())
                    .min(item.world_affine.matrix3.z_axis.length())
                    .max(0.001);
                test_aabb.half_extents += Vec3A::splat(item.skin_margin / min_scale);
            }
            (world_center, radius, max_d2, test_aabb, card.is_none())
        });

        let mut pushed_instance = false;
        let mut this_inst_idx = 0u32;

        for (s, slot) in state.slots.iter().enumerate() {
            if (effective_mask & (1u16 << s)) == 0 || (slot.layers_mask & item.layers_mask) == 0 {
                continue;
            }
            // Only the two HP children per actor are view-dependent. Keep the
            // usual instance sharing and precomputed bounds for all other meshes.
            let rotated;
            let rotated_affine;
            let (world, affine) = if let Some(part) = item.health_bar {
                rotated = part.for_view(
                    &item.world_from_local,
                    &slot.world_from_view,
                    slot.sky_params.x,
                );
                rotated_affine = Affine3A::from_mat4(rotated);
                (&rotated, &rotated_affine)
            } else {
                (&item.world_from_local, &item.world_affine)
            };
            if let Some((world_center, radius, max_d2, test_aabb, use_obb)) = bounds_pre {
                if world_center.distance_squared(slot.pos) > max_d2 {
                    continue;
                }
                // Cheap 5-plane sphere-vs-frustum pre-test rejects ~85% of off-screen items
                // before invoking the full OBB transform check.
                let mut sphere_outside = false;
                let neg_r = -radius;
                for hs in &slot.frustum.half_spaces[..5] {
                    let nd = hs.normal_d();
                    if nd.x * world_center.x + nd.y * world_center.y + nd.z * world_center.z + nd.w
                        < neg_r
                    {
                        sphere_outside = true;
                        break;
                    }
                }
                if sphere_outside {
                    continue;
                }
                if use_obb && !slot.frustum.intersects_obb(&test_aabb, affine, true, false) {
                    continue;
                }
            }

            if !pushed_instance || item.health_bar.is_some() {
                gpu.inst_gpu.push(AtlasInstanceGpu {
                    world_from_local: world.to_cols_array(),
                    base_color: item.base_color,
                    emissive_cutoff: item.emissive_cutoff,
                    extra: item.extra,
                });
                this_inst_idx = inst_idx;
                if let Some(owners) = &mut gpu.model_owners
                    && let Some(part) = state.cue_audit.model_for_item(item_index)
                {
                    owners.record(this_inst_idx, part);
                }
                if let Some(frame) = &state.mesh_audit {
                    frame.prepare(item_index, inst_idx);
                }
                inst_idx += 1;
                pushed_instance = true;
            }

            let dist_sq = item.world_pos.distance_squared(slot.pos);
            let cmd = AtlasDrawCmd {
                pipeline: pid,
                bg_idx,
                mesh_id: item.mesh_id,
                instance_idx: this_inst_idx,
                dist_sq,
                sort_group: u8::from(item.mode == MODE_S2_PARTICLE),
                alpha: item.alpha,
            };
            if item.alpha <= ALPHA_MASK {
                gpu.slot_opaque[s].push(cmd);
            } else {
                gpu.slot_transparent[s].push(cmd);
            }
            total_drawn += 1;
        }
    }

    // Sort and collapse consecutive identical (pipeline, bg_idx, mesh_id) draws into instanced runs.
    let mut draw_indices_u32 = std::mem::take(&mut gpu.draw_indices_u32);
    for s in 0..SLOT_COUNT {
        if (effective_mask & (1u16 << s)) == 0 {
            continue;
        }
        gpu.slot_opaque[s].sort_unstable_by(|a, b| {
            a.pipeline
                .cmp(&b.pipeline)
                .then(a.bg_idx.cmp(&b.bg_idx))
                .then(a.mesh_id.cmp(&b.mesh_id))
                .then_with(|| a.dist_sq.total_cmp(&b.dist_sq))
        });
        gpu.slot_transparent[s].sort_by(cmp_transparent_cmd);
        build_draw_runs(
            &gpu.slot_opaque[s],
            &mut draw_indices_u32,
            &mut gpu.slot_opaque_runs[s],
        );
        build_draw_runs(
            &gpu.slot_transparent[s],
            &mut draw_indices_u32,
            &mut gpu.slot_transparent_runs[s],
        );
    }
    gpu.draw_indices_u32 = draw_indices_u32;

    let needed_inst = (gpu.inst_gpu.len() * std::mem::size_of::<AtlasInstanceGpu>()).max(112);
    let needed_draw_idx = (gpu.draw_indices_u32.len() * 4).max(4);
    let mut rebind_inst_bg = gpu.instance_bg.is_none();
    if needed_inst > gpu.instance_cap {
        let cap = align_up_256((needed_inst * 3 / 2).max(128 * 1024));
        gpu.instance_buf = Some(render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_instances"),
            size: cap as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        gpu.instance_cap = cap;
        rebind_inst_bg = true;
    }
    if needed_draw_idx > gpu.draw_indices_cap {
        let cap = align_up_256((needed_draw_idx * 3 / 2).max(16 * 1024));
        gpu.draw_indices_buf = Some(render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_draw_indices"),
            size: cap as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        gpu.draw_indices_cap = cap;
        rebind_inst_bg = true;
    }
    if rebind_inst_bg
        && let (Some(inst_buf), Some(draw_buf)) = (&gpu.instance_buf, &gpu.draw_indices_buf)
    {
        let layout = pipeline_cache.get_bind_group_layout(&m_pipe.instance_layout);
        gpu.instance_bg = Some(render_device.create_bind_group(
            "grid_atlas_instance_bg",
            &layout,
            &BindGroupEntries::sequential((
                inst_buf.as_entire_binding(),
                draw_buf.as_entire_binding(),
            )),
        ));
    }
    let mesh_us = t_mesh.elapsed().as_micros() as u64;
    let t_up = std::time::Instant::now();
    if !gpu.inst_gpu.is_empty()
        && let Some(buf) = &gpu.instance_buf
    {
        render_queue.write_buffer(buf, 0, cast_slice(&gpu.inst_gpu));
    }
    if !gpu.draw_indices_u32.is_empty()
        && let Some(buf) = &gpu.draw_indices_buf
    {
        render_queue.write_buffer(buf, 0, cast_slice(&gpu.draw_indices_u32));
    }
    let up_us = t_up.elapsed().as_micros() as u64;

    if dm_profile_enabled() {
        gpu.prof_frames += 1;
        gpu.prof_extract_us += state.extract_us;
        gpu.prof_cull_us += cull_us;
        gpu.prof_mesh_us += mesh_us;
        gpu.prof_upload_us += up_us;
        if gpu.prof_frames >= 120 {
            let n = gpu.prof_frames as f64;
            let node_us = gpu.prof_node_us.swap(0, Ordering::Relaxed) as f64;
            let (cluster_draws, cluster_tris) = if gpu.hiz_active {
                let tris: u64 = gpu
                    .cluster_candidates
                    .iter()
                    .map(|c| u64::from(c.index_count) / 3)
                    .chain(gpu.cluster_cpu_args.iter().map(|a| u64::from(a[0]) / 3))
                    .sum();
                (gpu.cluster_candidates.len() + gpu.cluster_cpu_args.len(), tris)
            } else {
                let tris: u64 = gpu.cluster_cpu_args.iter().map(|a| u64::from(a[0]) / 3).sum();
                (gpu.cluster_cpu_args.len(), tris)
            };
            let op_runs: usize = gpu.slot_opaque_runs.iter().map(Vec::len).sum();
            let tr_runs: usize = gpu.slot_transparent_runs.iter().map(Vec::len).sum();
            let mut by_mode = [0usize; 6];
            for item in &state.items {
                if let Some(c) = by_mode.get_mut(item.mode as usize) {
                    *c += 1;
                }
            }
            let mut img_bytes = 0u64;
            let mut img_count = 0usize;
            let mut img_gt256 = 0usize;
            let mut big_list: Vec<(u64, u32, u32, u32, u32, TextureFormat)> = Vec::new();
            for (_, gi) in gpu_images.iter() {
                img_count += 1;
                let w = u64::from(gi.size.width);
                let h = u64::from(gi.size.height);
                let layers = u64::from(gi.size.depth_or_array_layers.max(1));
                let bpp: u64 = match gi.texture_format {
                    TextureFormat::Bc6hRgbUfloat | TextureFormat::Bc7RgbaUnormSrgb | TextureFormat::Bc7RgbaUnorm => 1,
                    TextureFormat::Rgba16Float => 8,
                    _ => 4,
                };
                let mips_num = if gi.mip_level_count > 1 { 4 } else { 3 };
                let sz = (w * h * layers * bpp * mips_num) / 3;
                img_bytes += sz;
                if gi.size.depth_or_array_layers == 1 && bpp == 4 && gi.size.width.max(gi.size.height) > 256 {
                    img_gt256 += 1;
                    big_list.push((sz, gi.size.width, gi.size.height, gi.mip_level_count, gi.size.depth_or_array_layers, gi.texture_format));
                }
            }
            big_list.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            let buf_bytes: u64 = gpu_buffers.iter().map(|(_, b)| b.buffer.size()).sum();
            let cl_bytes: u64 = cluster_gpu.vertex_buffer.as_ref().map_or(0, |b| b.size())
                + cluster_gpu.index_buffer.as_ref().map_or(0, |b| b.size());
            img_bytes += cluster_gpu.lightmap_bytes;
            let mut slab_stats: HashMap<BufferId, (&'static str, u64, u64, u64, usize)> = HashMap::new();
            for (mesh_id, rm) in render_meshes.iter() {
                if let Some(vs) = mesh_allocator.mesh_vertex_slice(&mesh_id) {
                    let stride = rm.layout.0.layout().array_stride;
                    let used = (vs.range.end - vs.range.start) as u64 * stride;
                    let e = slab_stats.entry(vs.buffer.id()).or_insert(("vb", stride, vs.buffer.size(), 0, 0));
                    e.3 += used;
                    e.4 += 1;
                }
                if let Some(is) = mesh_allocator.mesh_index_slice(&mesh_id) {
                    let idx_bytes: u64 = match &rm.buffer_info {
                        bevy::render::mesh::RenderMeshBufferInfo::Indexed { index_format, .. } => {
                            if *index_format == IndexFormat::Uint16 { 2 } else { 4 }
                        }
                        _ => 4,
                    };
                    let used = (is.range.end - is.range.start) as u64 * idx_bytes;
                    let e = slab_stats.entry(is.buffer.id()).or_insert(("ib", idx_bytes, is.buffer.size(), 0, 0));
                    e.3 += used;
                    e.4 += 1;
                }
            }
            let mesh_slab_bytes: u64 = slab_stats.values().map(|v| v.2).sum();
            let mut slabs_sorted: Vec<_> = slab_stats
                .values()
                .map(|&(k, stride, sz, used, cnt)| {
                    format!("{k}({stride}B):{:.1}/{:.1}M({cnt})", used as f64 / 1_048_576.0, sz as f64 / 1_048_576.0)
                })
                .collect();
            slabs_sorted.sort();
            let atlas_buf_bytes: u64 = gpu.instance_buf.as_ref().map_or(0, |b| b.size())
                + gpu.draw_indices_buf.as_ref().map_or(0, |b| b.size())
                + gpu.hero_bones_buf.as_ref().map_or(0, |b| b.size())
                + gpu.cluster_indirect_buf.as_ref().map_or(0, |b| b.size())
                + gpu.hiz.as_ref().map_or(0, |h| {
                    h.cand_buf.as_ref().map_or(0, |b| b.size())
                        + h.ind_pass1_buf.as_ref().map_or(0, |b| b.size())
                        + h.ind_pass2_buf.as_ref().map_or(0, |b| b.size())
                });
            let mut bad_tex: std::collections::HashSet<AssetId<Image>> =
                std::collections::HashSet::new();
            for mat in &cull.materials {
                if gpu_images.get(mat.page_id).is_some_and(|g| !g.had_data) {
                    bad_tex.insert(mat.page_id);
                }
            }
            for item in &state.items {
                for id in [item.base_tex, item.emissive_tex].into_iter().flatten() {
                    if gpu_images.get(id).is_some_and(|g| !g.had_data) {
                        bad_tex.insert(id);
                    }
                }
            }
            eprintln!(
                "[DM_VRAM] clusters={:.1}MiB gpu_images={:.1}MiB (n={}, >256px_2d={}, bad_tex={}) gpu_ssbos={:.1}MiB (n={}) mesh_slabs={:.1}MiB (n_slabs={}, meshes={}, slabs={:?}) atlas_bufs={:.1}MiB top_2d={:?}",
                cl_bytes as f64 / 1_048_576.0,
                img_bytes as f64 / 1_048_576.0,
                img_count,
                img_gt256,
                bad_tex.len(),
                buf_bytes as f64 / 1_048_576.0,
                gpu_buffers.iter().count(),
                mesh_slab_bytes as f64 / 1_048_576.0,
                slab_stats.len(),
                render_meshes.iter().count(),
                slabs_sorted,
                atlas_buf_bytes as f64 / 1_048_576.0,
                &big_list[..big_list.len().min(6)],
            );
            eprintln!(
                "[DM_PROFILE] mdi={} hiz={} tile={}x{} hdr={:?} bloom={} fxaa={} dist={:.0} | cluster_draws={} cluster_tris={} items={} (st={} sk={} un={} ul={} pt={} s2={}) op_runs={} tr_runs={} draw_insts={} bones={} | extract={:.2}ms cull={:.2}ms mesh={:.2}ms up={:.2}ms node={:.2}ms",
                cluster_gpu.supports_multi_draw,
                gpu.hiz_active,
                tile_size.x,
                tile_size.y,
                hdr_format,
                gpu.use_bloom,
                gpu.use_fxaa,
                state.preview_distance,
                cluster_draws,
                cluster_tris,
                state.items.len(),
                by_mode[0],
                by_mode[1],
                by_mode[2],
                by_mode[3],
                by_mode[4],
                by_mode[5],
                op_runs,
                tr_runs,
                gpu.draw_indices_u32.len(),
                state.hero_bones.len(),
                gpu.prof_extract_us as f64 / n / 1000.0,
                gpu.prof_cull_us as f64 / n / 1000.0,
                gpu.prof_mesh_us as f64 / n / 1000.0,
                gpu.prof_upload_us as f64 / n / 1000.0,
                node_us / n / 1000.0,
            );
            gpu.prof_frames = 0;
            gpu.prof_extract_us = 0;
            gpu.prof_cull_us = 0;
            gpu.prof_mesh_us = 0;
            gpu.prof_upload_us = 0;
        }
    }

    stats.0.store(total_drawn, Ordering::Relaxed);
    if let Some(owners) = &mut gpu.model_owners {
        owners.finish_prepare();
    }
    gpu.ready_to_draw = true;
}

#[allow(clippy::too_many_arguments)]
fn draw_atlas_clusters_cpu<'w>(
    pass: &mut bevy::render::render_phase::TrackedRenderPass<'w>,
    pipeline_cache: &'w PipelineCache,
    cluster_gpu: &'w ClusterGpuState,
    gpu: &'w GridAtlasGpu,
    batches: &[AtlasClusterBatch],
) {
    if let (Some(vb), Some(ib)) = (&cluster_gpu.vertex_buffer, &cluster_gpu.index_buffer)
    {
        let mut bound_cluster_geo = false;
        let mut last_cluster_pid = None;
        for batch in batches {
            let Some(pipeline) = pipeline_cache.get_render_pipeline(batch.pipeline)
            else {
                continue;
            };
            let Some(bg) = gpu.cluster_bgs.get(batch.mat_idx) else {
                continue;
            };
            if last_cluster_pid != Some(batch.pipeline) {
                pass.set_render_pipeline(pipeline);
                last_cluster_pid = Some(batch.pipeline);
            }
            pass.set_bind_group(1, bg, &[]);
            if !bound_cluster_geo {
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), IndexFormat::Uint16);
                bound_cluster_geo = true;
            }
            if cluster_gpu.supports_multi_draw
                && let Some(ind) = &gpu.cluster_indirect_buf
            {
                pass.multi_draw_indexed_indirect(
                    ind,
                    batch.indirect_offset,
                    batch.draw_count,
                );
            } else {
                let start = (batch.indirect_offset / 20) as usize;
                let end = start + batch.draw_count as usize;
                for rec in &gpu.cluster_cpu_args[start..end] {
                    pass.draw_indexed(rec[2]..rec[2] + rec[0], rec[3] as i32, 0..1);
                }
            }
        }
    }
}

type AtlasMeshBindings<'w> = (
    &'w PipelineCache,
    &'w RenderAssets<RenderMesh>,
    &'w MeshAllocator,
    &'w GridAtlasGpu,
    Option<&'w mesh_audit::Frame>,
);

fn draw_slot_meshes<'w>(
    pass: &mut bevy::render::render_phase::TrackedRenderPass<'w>,
    bindings: AtlasMeshBindings<'w>,
    slot: usize,
    runs: &[AtlasDrawRun],
    audit: Option<&cue_audit::CueAudit>,
) {
    // Choose once per list, not once per draw. The normal callback is a no-op.
    if audit.is_some() || bindings.4.is_some() {
        draw_atlas_list(pass, bindings, runs, |run, nonempty, index_count| {
            if let Some(audit) = audit {
                audit.draw(slot, run, nonempty, index_count);
                if nonempty && let Some(owners) = &bindings.3.model_owners {
                    audit.draw_models(slot, run, index_count, owners, &bindings.3.draw_indices_u32);
                }
            }
            if nonempty && let Some(frame) = bindings.4 {
                frame.draw(slot, run, &bindings.3.draw_indices_u32);
            }
        });
    } else {
        draw_atlas_list(pass, bindings, runs, |_, _, _| {});
    }
}

fn checked_mesh_draw_range(allocated: Range<u32>, count: u32) -> Option<Range<u32>> {
    let end = allocated.start.checked_add(count)?;
    (count != 0 && end <= allocated.end).then_some(allocated.start..end)
}

fn draw_atlas_list<'w>(
    pass: &mut bevy::render::render_phase::TrackedRenderPass<'w>,
    (pipeline_cache, render_meshes, mesh_allocator, gpu, _): AtlasMeshBindings<'w>,
    runs: &[AtlasDrawRun],
    mut encoded: impl FnMut(&AtlasDrawRun, bool, u32),
) {
    let Some(inst_bg) = &gpu.instance_bg else {
        return;
    };
    let mesh_bgs = &gpu.mesh_bgs;
    let mut last_pid = None;
    let mut last_bg = None;
    let mut last_vb: Option<BufferId> = None;
    let mut last_ib: Option<(BufferId, IndexFormat)> = None;
    let mut bound_inst = false;
    for run in runs {
        let Some(pipeline) = pipeline_cache.get_render_pipeline(run.pipeline) else {
            continue;
        };
        let Some(gpu_mesh) = render_meshes.get(run.mesh_id) else {
            continue;
        };
        let Some(v_slice) = mesh_allocator.mesh_vertex_slice(&run.mesh_id) else {
            continue;
        };
        let Some(bg) = mesh_bgs.get(run.bg_idx) else {
            continue;
        };
        // Bevy binds the whole slab below. Guard the individual allocation, not
        // just the buffer bounds, before submitting any work against it.
        let Some(vertices) = checked_mesh_draw_range(v_slice.range, gpu_mesh.vertex_count) else {
            continue;
        };
        let Some(instances) = run.first_draw.checked_add(run.draw_count).and_then(|end| {
            (run.draw_count != 0 && end as usize <= gpu.draw_indices_u32.len())
                .then_some(run.first_draw..end)
        }) else {
            continue;
        };
        if last_pid != Some(run.pipeline) {
            pass.set_render_pipeline(pipeline);
            last_pid = Some(run.pipeline);
            if !bound_inst {
                pass.set_bind_group(1, inst_bg, &[]);
                bound_inst = true;
            }
        }
        if last_bg != Some(run.bg_idx) {
            pass.set_bind_group(2, bg, &[]);
            last_bg = Some(run.bg_idx);
        }
        let vb_id = v_slice.buffer.id();
        if last_vb != Some(vb_id) {
            pass.set_vertex_buffer(0, v_slice.buffer.slice(..));
            last_vb = Some(vb_id);
        }
        match &gpu_mesh.buffer_info {
            RenderMeshBufferInfo::Indexed {
                index_format,
                count,
            } => {
                let Some(i_slice) = mesh_allocator.mesh_index_slice(&run.mesh_id) else {
                    continue;
                };
                let Some(indices) = checked_mesh_draw_range(i_slice.range, *count) else {
                    continue;
                };
                let Ok(base_vertex) = i32::try_from(vertices.start) else {
                    continue;
                };
                let ib_key = (i_slice.buffer.id(), *index_format);
                if last_ib != Some(ib_key) {
                    pass.set_index_buffer(i_slice.buffer.slice(..), *index_format);
                    last_ib = Some(ib_key);
                }
                pass.draw_indexed(indices, base_vertex, instances);
                encoded(run, true, *count);
            }
            RenderMeshBufferInfo::NonIndexed => {
                pass.draw(vertices, instances);
                encoded(run, true, 0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_post_pass(
    render_context: &mut RenderContext<'_>,
    pipeline_cache: &PipelineCache,
    label: &'static str,
    pid: CachedRenderPipelineId,
    bg: &BindGroup,
    target: &TextureView,
    target_w: u32,
    target_h: u32,
    full_redraw: bool,
    effective_mask: u16,
) -> bool {
    let Some(pipeline) = pipeline_cache.get_render_pipeline(pid) else {
        return false;
    };
    let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: if full_redraw {
                    LoadOp::Clear(Default::default())
                } else {
                    LoadOp::Load
                },
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    pass.set_render_pipeline(pipeline);
    pass.set_bind_group(0, bg, &[]);
    if full_redraw {
        pass.draw(0..3, 0..1);
    } else {
        let tile_w = target_w / ATLAS_COLS;
        let tile_h = target_h / ATLAS_ROWS;
        for s in 0..SLOT_COUNT {
            if (effective_mask & (1u16 << s)) == 0 {
                continue;
            }
            let col = s as u32 % ATLAS_COLS;
            let row = s as u32 / ATLAS_COLS;
            pass.set_scissor_rect(col * tile_w, row * tile_h, tile_w, tile_h);
            pass.draw(0..3, 0..1);
        }
    }
    true
}

struct GridAtlasNode;

impl Node for GridAtlasNode {
    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let gpu = world.resource::<GridAtlasGpu>();
        if !gpu.ready_to_draw {
            return Ok(());
        }
        let Some(depth_view) = &gpu.depth_view else {
            return Ok(());
        };
        let Some(post) = &gpu.post else {
            return Ok(());
        };
        let Some(view_bg) = &gpu.view_bg else {
            return Ok(());
        };
        let gpu_images = world.resource::<RenderAssets<GpuImage>>();
        let Some(atlas_img) = gpu_images.get(gpu.atlas_image_id) else {
            return Ok(());
        };
        let tile_w = gpu.tile_size.x;
        let tile_h = gpu.tile_size.y;
        let atlas_w = tile_w * ATLAS_COLS;
        let atlas_h = tile_h * ATLAS_ROWS;
        if tile_w == 0
            || tile_h == 0
            || atlas_img.size.width != atlas_w
            || atlas_img.size.height != atlas_h
        {
            return Ok(());
        }
        let pipeline_cache = world.resource::<PipelineCache>();
        let sky_pipeline = world
            .get_resource::<AtlasSkyPipeline>()
            .and_then(|sky| pipeline_cache.get_render_pipeline(sky.pipeline));
        let Some(post_pipelines) = world.get_resource::<AtlasPostPipelines>() else {
            return Ok(());
        };
        let cluster_gpu = world.resource::<ClusterGpuState>();
        let render_meshes = world.resource::<RenderAssets<RenderMesh>>();
        let mesh_allocator = world.resource::<MeshAllocator>();
        let state = world.resource::<GridAtlasExtract>();
        let bindings = (pipeline_cache, render_meshes, mesh_allocator, gpu, state.mesh_audit.as_ref());
        let audit = state.cue_audit.active();

        let diagnostics = render_context.diagnostic_recorder();
        let full_redraw = gpu.full_redraw;
        let effective_mask = gpu.effective_mask;
        if !full_redraw && effective_mask == 0 {
            return Ok(());
        }
        let t_node = std::time::Instant::now();

        let use_two_pass_hiz = gpu.hiz_active
            && gpu.hiz_candidate_count > 0
            && cluster_gpu.supports_multi_draw
            && gpu.hiz.as_ref().is_some_and(|h| {
                h.pass1_bg.is_some()
                    && h.pass2_bg.is_some()
                    && h.ind_pass1_buf.is_some()
                    && h.ind_pass2_buf.is_some()
            })
            && world.get_resource::<AtlasHizPipelines>().is_some_and(|hp| {
                pipeline_cache.get_compute_pipeline(hp.pass1_pipe).is_some()
                    && pipeline_cache.get_compute_pipeline(hp.build_0_3_pipe).is_some()
                    && pipeline_cache.get_compute_pipeline(hp.build_4_6_pipe).is_some()
                    && pipeline_cache.get_compute_pipeline(hp.pass2_pipe).is_some()
            });

        if use_two_pass_hiz
            && let (Some(hiz), Some(hp)) =
                (gpu.hiz.as_ref(), world.get_resource::<AtlasHizPipelines>())
            && let (
                Some(p1_pipe),
                Some(b03_pipe),
                Some(b46_pipe),
                Some(p2_pipe),
                Some(p1_bg),
                Some(p2_bg),
                Some(ind_p1),
                Some(ind_p2),
            ) = (
                pipeline_cache.get_compute_pipeline(hp.pass1_pipe),
                pipeline_cache.get_compute_pipeline(hp.build_0_3_pipe),
                pipeline_cache.get_compute_pipeline(hp.build_4_6_pipe),
                pipeline_cache.get_compute_pipeline(hp.pass2_pipe),
                hiz.pass1_bg.as_ref(),
                hiz.pass2_bg.as_ref(),
                hiz.ind_pass1_buf.as_ref(),
                hiz.ind_pass2_buf.as_ref(),
            )
        {
            let cand_groups = gpu.hiz_candidate_count.div_ceil(64);
            // Zero indirect draw counts directly on the GPU to avoid per-frame staging allocations.
            render_context
                .command_encoder()
                .clear_buffer(&hiz.counts_p1_buf, 0, None);
            render_context
                .command_encoder()
                .clear_buffer(&hiz.counts_p2_buf, 0, None);
            // 1. Compute Pass 1: compact indirect draws for clusters visible on previous frame.
            {
                let mut cpass =
                    render_context
                        .command_encoder()
                        .begin_compute_pass(&ComputePassDescriptor {
                            label: Some("grid_atlas_hiz_cull_pass1"),
                            timestamp_writes: None,
                        });
                cpass.set_pipeline(p1_pipe);
                cpass.set_bind_group(0, p1_bg, &[]);
                cpass.dispatch_workgroups(cand_groups, 1, 1);
            }

            // 2. Render Pass 1: draw previously-visible map clusters + opaque actors, storing depth.
            {
                let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                    label: Some("grid_atlas_3d_pass1"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: &post.hdr.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: if full_redraw {
                                LoadOp::Clear(LinearRgba::new(0.025, 0.045, 0.085, 1.0).into())
                            } else {
                                LoadOp::Load
                            },
                            store: StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(0.0),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                let pass_span = diagnostics.pass_span(&mut pass, "grid_atlas_3d_pass1");

                // Phase 1A: Draw previously-visible map clusters grouped by material across all
                // active viewports (binds cluster VB/IB once and each pipeline/material BG once
                // instead of 12x; viewports are disjoint so tile output is bit-for-bit identical).
                if let (Some(vb), Some(ib)) =
                    (&cluster_gpu.vertex_buffer, &cluster_gpu.index_buffer)
                {
                    let mat_count = gpu.cluster_bgs.len();
                    let mut bound_geo = false;
                    let mut last_pid = None;
                    for mat_idx in 0..mat_count {
                        let Some(bg) = gpu.cluster_bgs.get(mat_idx) else {
                            continue;
                        };
                        let Some(&pid) = gpu.cluster_pipelines_by_mat.get(mat_idx) else {
                            continue;
                        };
                        let Some(pipeline) = pipeline_cache.get_render_pipeline(pid) else {
                            continue;
                        };
                        let mut bound_mat = false;
                        for s in 0..SLOT_COUNT {
                            if (effective_mask & (1u16 << s)) == 0 {
                                continue;
                            }
                            let Some(batch) = gpu.slot_clusters[s]
                                .iter()
                                .find(|b| b.mat_idx == mat_idx)
                            else {
                                continue;
                            };
                            if !bound_mat {
                                if last_pid != Some(pid) {
                                    pass.set_render_pipeline(pipeline);
                                    last_pid = Some(pid);
                                }
                                pass.set_bind_group(1, bg, &[]);
                                if !bound_geo {
                                    pass.set_vertex_buffer(0, vb.slice(..));
                                    pass.set_index_buffer(ib.slice(..), IndexFormat::Uint16);
                                    bound_geo = true;
                                }
                                bound_mat = true;
                            }
                            let col = s as u32 % ATLAS_COLS;
                            let row = s as u32 / ATLAS_COLS;
                            let x = col * tile_w;
                            let y = row * tile_h;
                            pass.set_viewport(
                                x as f32,
                                y as f32,
                                tile_w as f32,
                                tile_h as f32,
                                0.0,
                                1.0,
                            );
                            pass.set_scissor_rect(x, y, tile_w, tile_h);
                            pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                            pass.multi_draw_indexed_indirect_count(
                                ind_p1,
                                batch.indirect_offset,
                                &hiz.counts_p1_buf,
                                batch.batch_id as u64 * 4,
                                batch.draw_count,
                            );
                        }
                    }
                }

                // Phase 1B: Draw opaque actors/units/props across all active viewports.
                for s in 0..SLOT_COUNT {
                    if (effective_mask & (1u16 << s)) == 0 || gpu.slot_opaque_runs[s].is_empty() {
                        continue;
                    }
                    let col = s as u32 % ATLAS_COLS;
                    let row = s as u32 / ATLAS_COLS;
                    let x = col * tile_w;
                    let y = row * tile_h;
                    pass.set_viewport(
                        x as f32,
                        y as f32,
                        tile_w as f32,
                        tile_h as f32,
                        0.0,
                        1.0,
                    );
                    pass.set_scissor_rect(x, y, tile_w, tile_h);
                    pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                    draw_slot_meshes(&mut pass, bindings, s, &gpu.slot_opaque_runs[s], audit);
                }
                pass_span.end(&mut pass);
            }

            // 3. Build conservative Reverse-Z MIN Hi-Z pyramid in 2 shared-memory SPD passes
            // (mips 0..3 from Depth32Float, then mips 4..6 from mip 3) instead of 7 separate passes.
            {
                let mut cpass =
                    render_context
                        .command_encoder()
                        .begin_compute_pass(&ComputePassDescriptor {
                            label: Some("grid_atlas_hiz_spd_0_3"),
                            timestamp_writes: None,
                        });
                cpass.set_pipeline(b03_pipe);
                cpass.set_bind_group(0, &hiz.build_0_3_bg, &[]);
                cpass.dispatch_workgroups(HIZ_ATLAS_W / 8, HIZ_ATLAS_H / 8, 1);
            }
            {
                let mut cpass =
                    render_context
                        .command_encoder()
                        .begin_compute_pass(&ComputePassDescriptor {
                            label: Some("grid_atlas_hiz_spd_4_6"),
                            timestamp_writes: None,
                        });
                cpass.set_pipeline(b46_pipe);
                cpass.set_bind_group(0, &hiz.build_4_6_bg, &[]);
                cpass.dispatch_workgroups((HIZ_ATLAS_W >> 3) / 8, (HIZ_ATLAS_H >> 3) / 8, 1);
            }

            // 4. Compute Pass 2: test all candidates against Hi-Z, update persistent vis, compact disoccluded draws.
            {
                let mut cpass =
                    render_context
                        .command_encoder()
                        .begin_compute_pass(&ComputePassDescriptor {
                            label: Some("grid_atlas_hiz_cull_pass2"),
                            timestamp_writes: None,
                        });
                cpass.set_pipeline(p2_pipe);
                cpass.set_bind_group(0, p2_bg, &[]);
                cpass.dispatch_workgroups(cand_groups, 1, 1);
            }

            // 5. Render Pass 2: draw newly disoccluded map clusters + Sky + Transparent, then discard depth.
            {
                let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                    label: Some("grid_atlas_3d_pass2"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: &post.hdr.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                let pass_span = diagnostics.pass_span(&mut pass, "grid_atlas_3d_pass2");

                // Phase 2A: Draw newly disoccluded map clusters grouped by material across viewports.
                if let (Some(vb), Some(ib)) =
                    (&cluster_gpu.vertex_buffer, &cluster_gpu.index_buffer)
                {
                    let mat_count = gpu.cluster_bgs.len();
                    let mut bound_geo = false;
                    let mut last_pid = None;
                    for mat_idx in 0..mat_count {
                        let Some(bg) = gpu.cluster_bgs.get(mat_idx) else {
                            continue;
                        };
                        let Some(&pid) = gpu.cluster_pipelines_by_mat.get(mat_idx) else {
                            continue;
                        };
                        let Some(pipeline) = pipeline_cache.get_render_pipeline(pid) else {
                            continue;
                        };
                        let mut bound_mat = false;
                        for s in 0..SLOT_COUNT {
                            if (effective_mask & (1u16 << s)) == 0 {
                                continue;
                            }
                            let Some(batch) = gpu.slot_clusters[s]
                                .iter()
                                .find(|b| b.mat_idx == mat_idx)
                            else {
                                continue;
                            };
                            if !bound_mat {
                                if last_pid != Some(pid) {
                                    pass.set_render_pipeline(pipeline);
                                    last_pid = Some(pid);
                                }
                                pass.set_bind_group(1, bg, &[]);
                                if !bound_geo {
                                    pass.set_vertex_buffer(0, vb.slice(..));
                                    pass.set_index_buffer(ib.slice(..), IndexFormat::Uint16);
                                    bound_geo = true;
                                }
                                bound_mat = true;
                            }
                            let col = s as u32 % ATLAS_COLS;
                            let row = s as u32 / ATLAS_COLS;
                            let x = col * tile_w;
                            let y = row * tile_h;
                            pass.set_viewport(
                                x as f32,
                                y as f32,
                                tile_w as f32,
                                tile_h as f32,
                                0.0,
                                1.0,
                            );
                            pass.set_scissor_rect(x, y, tile_w, tile_h);
                            pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                            pass.multi_draw_indexed_indirect_count(
                                ind_p2,
                                batch.indirect_offset,
                                &hiz.counts_p2_buf,
                                batch.batch_id as u64 * 4,
                                batch.draw_count,
                            );
                        }
                    }
                }

                // Phase 2B: Draw Midtown BC6H skybox across all active viewports with ONE pipeline bind.
                if let (Some(sky), Some(sky_bg)) = (sky_pipeline, gpu.sky_bg.as_ref()) {
                    pass.set_render_pipeline(sky);
                    pass.set_bind_group(1, sky_bg, &[]);
                    for s in 0..SLOT_COUNT {
                        if (effective_mask & (1u16 << s)) == 0 {
                            continue;
                        }
                        let col = s as u32 % ATLAS_COLS;
                        let row = s as u32 / ATLAS_COLS;
                        let x = col * tile_w;
                        let y = row * tile_h;
                        pass.set_viewport(
                            x as f32,
                            y as f32,
                            tile_w as f32,
                            tile_h as f32,
                            0.0,
                            1.0,
                        );
                        pass.set_scissor_rect(x, y, tile_w, tile_h);
                        pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                        pass.draw(0..3, 0..1);
                    }
                }

                // Phase 2C: Draw late map overlays in deterministic per-slot overlay_rank order.
                for s in 0..SLOT_COUNT {
                    if (effective_mask & (1u16 << s)) == 0
                        || gpu.slot_overlay_clusters[s].is_empty()
                    {
                        continue;
                    }
                    let col = s as u32 % ATLAS_COLS;
                    let row = s as u32 / ATLAS_COLS;
                    let x = col * tile_w;
                    let y = row * tile_h;
                    pass.set_viewport(
                        x as f32,
                        y as f32,
                        tile_w as f32,
                        tile_h as f32,
                        0.0,
                        1.0,
                    );
                    pass.set_scissor_rect(x, y, tile_w, tile_h);
                    pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                    draw_atlas_clusters_cpu(
                        &mut pass,
                        pipeline_cache,
                        cluster_gpu,
                        gpu,
                        &gpu.slot_overlay_clusters[s],
                    );
                }

                // Phase 2D: Draw transparent meshes & particles in per-slot sorted order.
                for s in 0..SLOT_COUNT {
                    if (effective_mask & (1u16 << s)) == 0
                        || gpu.slot_transparent_runs[s].is_empty()
                    {
                        continue;
                    }
                    let col = s as u32 % ATLAS_COLS;
                    let row = s as u32 / ATLAS_COLS;
                    let x = col * tile_w;
                    let y = row * tile_h;
                    pass.set_viewport(
                        x as f32,
                        y as f32,
                        tile_w as f32,
                        tile_h as f32,
                        0.0,
                        1.0,
                    );
                    pass.set_scissor_rect(x, y, tile_w, tile_h);
                    pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);
                    draw_slot_meshes(&mut pass, bindings, s, &gpu.slot_transparent_runs[s], audit);
                }
                pass_span.end(&mut pass);
            }
        } else {
            let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("grid_atlas_3d"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &post.hdr.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: if full_redraw {
                            LoadOp::Clear(LinearRgba::new(0.025, 0.045, 0.085, 1.0).into())
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(0.0),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let pass_span = diagnostics.pass_span(&mut pass, "grid_atlas_3d");

            for s in 0..SLOT_COUNT {
                if (effective_mask & (1u16 << s)) == 0 {
                    continue;
                }
                let col = s as u32 % ATLAS_COLS;
                let row = s as u32 / ATLAS_COLS;
                let x = col * tile_w;
                let y = row * tile_h;
                pass.set_viewport(
                    x as f32,
                    y as f32,
                    tile_w as f32,
                    tile_h as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(x, y, tile_w, tile_h);
                pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);

                draw_atlas_clusters_cpu(
                    &mut pass,
                    pipeline_cache,
                    cluster_gpu,
                    gpu,
                    &gpu.slot_clusters[s],
                );

                draw_slot_meshes(&mut pass, bindings, s, &gpu.slot_opaque_runs[s], audit);
                if let (Some(sky), Some(sky_bg)) = (sky_pipeline, gpu.sky_bg.as_ref()) {
                    pass.set_render_pipeline(sky);
                    pass.set_bind_group(1, sky_bg, &[]);
                    pass.draw(0..3, 0..1);
                }
                draw_atlas_clusters_cpu(
                    &mut pass,
                    pipeline_cache,
                    cluster_gpu,
                    gpu,
                    &gpu.slot_overlay_clusters[s],
                );
                draw_slot_meshes(&mut pass, bindings, s, &gpu.slot_transparent_runs[s], audit);
            }

            pass_span.end(&mut pass);
        }

        let mut encoded_inputs = true;
        let encoded_output = if gpu.use_bloom {
            encoded_inputs &= run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_bloom_prefilter",
                post_pipelines.bloom_prefilter,
                &post.prefilter_bg,
                &post.bloom_down[0].view,
                post.bloom_down[0].width,
                post.bloom_down[0].height,
                full_redraw,
                effective_mask,
            );
            encoded_inputs &= run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_bloom_down_1",
                post_pipelines.bloom_down,
                &post.down1_bg,
                &post.bloom_down[1].view,
                post.bloom_down[1].width,
                post.bloom_down[1].height,
                full_redraw,
                effective_mask,
            );
            encoded_inputs &= run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_bloom_up_0",
                post_pipelines.bloom_up,
                &post.up0_bg,
                &post.bloom_up.view,
                post.bloom_up.width,
                post.bloom_up.height,
                full_redraw,
                effective_mask,
            );
            if gpu.use_fxaa
                && let (Some(ldr), Some(fxaa_bg)) = (&post.ldr, &post.fxaa_bg)
            {
                encoded_inputs &= run_post_pass(
                    render_context,
                    pipeline_cache,
                    "atlas_tonemap_composite",
                    post_pipelines.tonemap_composite,
                    &post.composite_bg,
                    &ldr.view,
                    ldr.width,
                    ldr.height,
                    full_redraw,
                    effective_mask,
                );
                run_post_pass(
                    render_context,
                    pipeline_cache,
                    "atlas_fxaa",
                    post_pipelines.fxaa,
                    fxaa_bg,
                    &atlas_img.texture_view,
                    atlas_w,
                    atlas_h,
                    full_redraw,
                    effective_mask,
                )
            } else {
                run_post_pass(
                    render_context,
                    pipeline_cache,
                    "atlas_tonemap_composite",
                    post_pipelines.tonemap_composite,
                    &post.composite_bg,
                    &atlas_img.texture_view,
                    atlas_w,
                    atlas_h,
                    full_redraw,
                    effective_mask,
                )
            }
        } else if gpu.use_fxaa
            && let (Some(ldr), Some(fxaa_bg)) = (&post.ldr, &post.fxaa_bg)
        {
            encoded_inputs &= run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_tonemap_direct",
                post_pipelines.tonemap_direct,
                &post.prefilter_bg,
                &ldr.view,
                ldr.width,
                ldr.height,
                full_redraw,
                effective_mask,
            );
            run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_fxaa",
                post_pipelines.fxaa,
                fxaa_bg,
                &atlas_img.texture_view,
                atlas_w,
                atlas_h,
                full_redraw,
                effective_mask,
            )
        } else {
            run_post_pass(
                render_context,
                pipeline_cache,
                "atlas_tonemap_direct",
                post_pipelines.tonemap_direct,
                &post.prefilter_bg,
                &atlas_img.texture_view,
                atlas_w,
                atlas_h,
                full_redraw,
                effective_mask,
            )
        };
        let encoded = encoded_output && encoded_inputs;
        if let Some(audit) = audit {
            audit.finish(encoded, effective_mask);
        }
        if encoded {
            gpu.mark_encoded();
            if effective_mask != 0
                && let Some(counters) = world.get_resource::<AtlasBenchmarkCounters>()
            {
                counters.record_encoded(effective_mask);
            }
        }
        if let Some(frame) = &state.mesh_audit {
            frame.finish(encoded, effective_mask);
        }
        gpu.prof_node_us
            .fetch_add(t_node.elapsed().as_micros() as u64, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
#[path = "grid_atlas_projectile_tests.rs"]
mod projectile_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::CameraProjection;

    #[test]
    fn objective_card_bounds_preserve_corners_that_local_obb_rejects() {
        let local = Aabb::from_min_max(Vec3::new(-0.5, -0.5, 0.0), Vec3::new(0.5, 0.5, 0.0));
        let center = Vec3::new(5.1, 0.0, -4.0);
        let transform = Affine3A::from_scale_rotation_translation(
            Vec3::new(1.0, 4.0, 1.0), Quat::IDENTITY, center,
        );
        let frustum = Frustum::from_clip_from_world(&Mat4::perspective_infinite_reverse_rh(
            std::f32::consts::FRAC_PI_2, 1.0, 0.1,
        ));
        assert!(!frustum.intersects_obb(&local, &transform, true, false));
        // Real Rift/Urn card mode 3 rotates local Y into world -Z.
        let visible_corner = center + Vec3::new(0.5, 0.0, -2.0);
        assert!(frustum.intersects_sphere(&Sphere { center: visible_corner.into(), radius: 0.0 }, false));
        for mode in [1.0, 2.0, 3.0] {
            let b = objective_card_bounds(MODE_PARTICLE, mode, &local, &transform).unwrap();
            assert!(frustum.intersects_sphere(&b, false));
            assert!((b.radius - visible_corner.distance(center)).abs() < 1e-5);
        }
        for (mesh, card) in [(MODE_PARTICLE, 0.0), (MODE_PARTICLE, 4.0), (MODE_SKINNED_LIT, 2.0), (MODE_S2_PARTICLE, 2.0)] {
            assert!(objective_card_bounds(mesh, card, &local, &transform).is_none());
        }
    }

    #[test]
    fn guarded_mesh_draw_range_excludes_allocation_padding() {
        assert_eq!(checked_mesh_draw_range(120..124, 3), Some(120..123));
        assert_eq!(checked_mesh_draw_range(10..16, 6), Some(10..16));
    }

    #[test]
    fn guarded_mesh_draw_range_rejects_empty_or_short_allocations() {
        assert_eq!(checked_mesh_draw_range(120..124, 0), None);
        assert_eq!(checked_mesh_draw_range(120..120, 1), None);
        assert_eq!(checked_mesh_draw_range(120..124, 5), None);
    }

    #[test]
    fn guarded_mesh_draw_range_rejects_numeric_overflow() {
        assert_eq!(checked_mesh_draw_range((u32::MAX - 2)..u32::MAX, 3), None);
        assert_eq!(
            checked_mesh_draw_range((u32::MAX - 2)..u32::MAX, 2),
            Some((u32::MAX - 2)..u32::MAX)
        );
    }

    fn tile_uv_bounds(uv: Vec2, texel: Vec2) -> (Vec2, Vec2) {
        let grid = Vec2::new(ATLAS_COLS as f32, ATLAS_ROWS as f32);
        let tile = (uv * grid).floor().clamp(Vec2::ZERO, grid - Vec2::ONE);
        let tmin = tile / grid + texel * 0.5;
        let tmax = (tile + Vec2::ONE) / grid - texel * 0.5;
        (tmin, tmax)
    }

    #[test]
    fn atlas_post_tile_clamping_never_crosses_tile_borders() {
        for tier in [
            UVec2::new(384, 240),
            UVec2::new(448, 280),
            UVec2::new(512, 320),
            UVec2::new(ATLAS_TILE_W, ATLAS_TILE_H),
        ] {
            let atlas_w = tier.x * ATLAS_COLS;
            let atlas_h = tier.y * ATLAS_ROWS;
            for div in [1u32, 2, 4, 8] {
                let w = atlas_w / div;
                let h = atlas_h / div;
                assert_eq!(w % ATLAS_COLS, 0);
                assert_eq!(h % ATLAS_ROWS, 0);
                let texel = Vec2::new(1.0 / w as f32, 1.0 / h as f32);
                let tile_w = w / ATLAS_COLS;
                let tile_h = h / ATLAS_ROWS;
                for col in 0..ATLAS_COLS {
                    for row in 0..ATLAS_ROWS {
                        let tile_min_u = col as f32 / ATLAS_COLS as f32;
                        let tile_max_u = (col + 1) as f32 / ATLAS_COLS as f32;
                        let tile_min_v = row as f32 / ATLAS_ROWS as f32;
                        let tile_max_v = (row + 1) as f32 / ATLAS_ROWS as f32;
                        for px in [0, tile_w - 1] {
                            for py in [0, tile_h - 1] {
                                let u = (col * tile_w + px) as f32 + 0.5;
                                let v = (row * tile_h + py) as f32 + 0.5;
                                let uv = Vec2::new(u * texel.x, v * texel.y);
                                let (tmin, tmax) = tile_uv_bounds(uv, texel);
                                assert!(tmin.x >= tile_min_u + texel.x * 0.49);
                                assert!(tmax.x <= tile_max_u - texel.x * 0.49);
                                assert!(tmin.y >= tile_min_v + texel.y * 0.49);
                                assert!(tmax.y <= tile_max_v - texel.y * 0.49);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn transparent_sort_is_deterministic_for_colocated_meshes_and_particle_batches() {
        let mk = |dist_sq: f32, sort_group: u8, alpha: u8, inst: u32| AtlasDrawCmd {
            pipeline: CachedRenderPipelineId::INVALID,
            bg_idx: 0,
            mesh_id: AssetId::default(),
            instance_idx: inst,
            dist_sq,
            sort_group,
            alpha,
        };
        let mut cmds = vec![
            mk(0.0, 1, ALPHA_ADD, 2),
            mk(10.0, 0, ALPHA_ADD, 5),
            mk(10.0, 0, ALPHA_BLEND, 4),
            mk(0.0, 1, ALPHA_BLEND, 1),
            mk(25.0, 0, ALPHA_BLEND, 3),
            mk(0.0, 1, ALPHA_PREMULT, 6),
        ];
        cmds.sort_by(cmp_transparent_cmd);
        let order: Vec<u32> = cmds.iter().map(|c| c.instance_idx).collect();
        // World meshes back-to-front (dist 25, then dist 10 with Blend before Add),
        // followed by origin-batched S2 particles in Blend -> Premult -> Add order.
        assert_eq!(order, vec![3, 4, 5, 1, 6, 2]);
    }

    #[test]
    fn build_draw_runs_merges_adjacent_matching_meshes_for_instancing() {
        let m1 = AssetId::from(bevy::asset::uuid::Uuid::from_u128(1));
        let m2 = AssetId::from(bevy::asset::uuid::Uuid::from_u128(2));
        let mk = |bg_idx: usize, mesh_id: AssetId<Mesh>, instance_idx: u32| AtlasDrawCmd {
            pipeline: CachedRenderPipelineId::INVALID,
            bg_idx,
            mesh_id,
            instance_idx,
            dist_sq: 1.0,
            sort_group: 0,
            alpha: ALPHA_OPAQUE,
        };
        let cmds = vec![
            mk(0, m1, 10),
            mk(0, m1, 11),
            mk(0, m1, 12),
            mk(0, m2, 20),
            mk(1, m2, 30),
            mk(1, m2, 31),
        ];
        let mut indices = Vec::new();
        let mut runs = Vec::new();
        build_draw_runs(&cmds, &mut indices, &mut runs);
        assert_eq!(indices, vec![10, 11, 12, 20, 30, 31]);
        assert_eq!(runs.len(), 3);
        assert_eq!((runs[0].first_draw, runs[0].draw_count), (0, 3));
        assert_eq!((runs[1].first_draw, runs[1].draw_count), (3, 1));
        assert_eq!((runs[2].first_draw, runs[2].draw_count), (4, 2));
    }

    #[test]
    fn align_up_256_keeps_storage_buffer_sizes_valid() {
        assert_eq!(align_up_256(0), 0);
        assert_eq!(align_up_256(1), 256);
        assert_eq!(align_up_256(256), 256);
        assert_eq!(align_up_256(24666), 24832);
        assert_eq!(align_up_256(24666) % 4, 0);
        assert_eq!(align_up_256(24666) % 256, 0);
    }

    /// Pure-CPU reference matching `grid_hiz.wgsl` mip0/downsample/cull math exactly.
    fn build_cpu_hiz_tile(depth_640x400: &[f32]) -> Vec<Vec<f32>> {
        let mut mips = Vec::with_capacity(HIZ_MIPS as usize);
        let mut m0 = vec![1.0f32; (HIZ_TILE_W * HIZ_TILE_H) as usize];
        for ty in 0..HIZ_TILE_H {
            let y0 = (ty * ATLAS_TILE_H) / HIZ_TILE_H;
            let y1 = (((ty + 1) * ATLAS_TILE_H + HIZ_TILE_H - 1) / HIZ_TILE_H).min(ATLAS_TILE_H);
            for tx in 0..HIZ_TILE_W {
                let x0 = (tx * ATLAS_TILE_W) / HIZ_TILE_W;
                let x1 =
                    (((tx + 1) * ATLAS_TILE_W + HIZ_TILE_W - 1) / HIZ_TILE_W).min(ATLAS_TILE_W);
                let mut mn = 1.0f32;
                for y in y0..y1 {
                    for x in x0..x1 {
                        mn = mn.min(depth_640x400[(y * ATLAS_TILE_W + x) as usize]);
                    }
                }
                m0[(ty * HIZ_TILE_W + tx) as usize] = mn;
            }
        }
        mips.push(m0);
        for m in 1..HIZ_MIPS {
            let pw = HIZ_TILE_W >> (m - 1);
            let w = HIZ_TILE_W >> m;
            let h = HIZ_TILE_H >> m;
            let prev = &mips[(m - 1) as usize];
            let mut cur = vec![1.0f32; (w * h) as usize];
            for y in 0..h {
                for x in 0..w {
                    let sx = x * 2;
                    let sy = y * 2;
                    let d00 = prev[(sy * pw + sx) as usize];
                    let d10 = prev[(sy * pw + sx + 1) as usize];
                    let d01 = prev[((sy + 1) * pw + sx) as usize];
                    let d11 = prev[((sy + 1) * pw + sx + 1) as usize];
                    cur[(y * w + x) as usize] = d00.min(d10).min(d01).min(d11);
                }
            }
            mips.push(cur);
        }
        mips
    }

    fn hiz_aabb_visible(clip_from_world: Mat4, mips: &[Vec<f32>], min: Vec3, max: Vec3) -> bool {
        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        let mut max_z = 0.0f32;
        for corner in 0..8u32 {
            let p = Vec3::new(
                if (corner & 1) != 0 { max.x } else { min.x },
                if (corner & 2) != 0 { max.y } else { min.y },
                if (corner & 4) != 0 { max.z } else { min.z },
            );
            let clip = clip_from_world * p.extend(1.0);
            if clip.w <= 0.05 {
                return true;
            }
            let inv_w = 1.0 / clip.w;
            let u = clip.x * inv_w * 0.5 + 0.5;
            let v = 0.5 - clip.y * inv_w * 0.5;
            min_u = min_u.min(u);
            max_u = max_u.max(u);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
            max_z = max_z.max(clip.z * inv_w);
        }
        if max_z >= 1.0 {
            return true;
        }
        if max_u < 0.0 || min_u > 1.0 || max_v < 0.0 || min_v > 1.0 {
            return false;
        }
        let x0 = ((min_u.clamp(0.0, 1.0) * HIZ_TILE_W as f32).floor() as u32).min(HIZ_TILE_W - 1);
        let x1 = ((max_u.clamp(0.0, 1.0) * HIZ_TILE_W as f32).floor() as u32).min(HIZ_TILE_W - 1);
        let y0 = ((min_v.clamp(0.0, 1.0) * HIZ_TILE_H as f32).floor() as u32).min(HIZ_TILE_H - 1);
        let y1 = ((max_v.clamp(0.0, 1.0) * HIZ_TILE_H as f32).floor() as u32).min(HIZ_TILE_H - 1);
        let (mut mip, mut mx0, mut mx1, mut my0, mut my1) = (0u32, x0, x1, y0, y1);
        for _ in 0..(HIZ_MIPS - 1) {
            if (mx1 - mx0) <= 1 && (my1 - my0) <= 1 {
                break;
            }
            mip += 1;
            mx0 >>= 1;
            mx1 >>= 1;
            my0 >>= 1;
            my1 >>= 1;
        }
        let w = HIZ_TILE_W >> mip;
        let mut hiz_min = 1.0f32;
        for y in my0..=my1 {
            for x in mx0..=mx1 {
                hiz_min = hiz_min.min(mips[mip as usize][(y * w + x) as usize]);
            }
        }
        max_z >= hiz_min - 1e-5
    }

    #[test]
    fn hiz_occlusion_culls_hidden_boxes_and_never_false_culls_visible_or_peeking_boxes() {
        let cam_xf = GlobalTransform::from(
            Transform::from_xyz(0.0, 2.0, 0.0).looking_at(Vec3::new(0.0, 2.0, -20.0), Vec3::Y),
        );
        let proj = PerspectiveProjection {
            fov: 67.0_f32.to_radians(),
            aspect_ratio: ATLAS_TILE_W as f32 / ATLAS_TILE_H as f32,
            near: 0.1,
            far: 95.0,
            ..default()
        };
        let clip_from_world = proj.get_clip_from_view() * cam_xf.to_matrix().inverse();

        // Fill left half of screen (x < 320) with a solid wall at z = -10m (Reverse-Z depth = near / 10 = 0.01),
        // and leave right half (x >= 320) as open sky (depth = 0.0).
        let wall_clip = clip_from_world * Vec4::new(-2.0, 2.0, -10.0, 1.0);
        let wall_z = wall_clip.z / wall_clip.w;
        let mut depth = vec![0.0f32; (ATLAS_TILE_W * ATLAS_TILE_H) as usize];
        for y in 0..ATLAS_TILE_H {
            for x in 0..320 {
                depth[(y * ATLAS_TILE_W + x) as usize] = wall_z;
            }
        }
        let mips = build_cpu_hiz_tile(&depth);

        // 1. Box strictly behind the left wall (z in [-30..-22], x in [-6..-2]) -> MUST BE CULLED.
        assert!(
            !hiz_aabb_visible(
                clip_from_world,
                &mips,
                Vec3::new(-6.0, 0.0, -30.0),
                Vec3::new(-2.0, 4.0, -22.0),
            ),
            "Box fully behind solid wall must be occluded"
        );

        // 2. Box IN FRONT of the left wall (z in [-8..-5]) -> MUST BE VISIBLE.
        assert!(
            hiz_aabb_visible(
                clip_from_world,
                &mips,
                Vec3::new(-4.0, 1.0, -8.0),
                Vec3::new(-1.0, 3.0, -5.0),
            ),
            "Box in front of wall must never be culled"
        );

        // 3. Box behind z=-10m that PEEKS across the wall edge (x in [-4..+1]) -> MUST BE VISIBLE (zero holes!).
        assert!(
            hiz_aabb_visible(
                clip_from_world,
                &mips,
                Vec3::new(-4.0, 1.0, -25.0),
                Vec3::new(1.0, 3.0, -20.0),
            ),
            "Box peeking past wall edge into open sky must never be culled"
        );

        // 4. Box straddling camera near plane (z in [-2..+2]) -> MUST BE VISIBLE.
        assert!(
            hiz_aabb_visible(
                clip_from_world,
                &mips,
                Vec3::new(-2.0, 0.0, -2.0),
                Vec3::new(2.0, 4.0, 2.0),
            ),
            "Box touching/straddling camera near plane must never be culled"
        );

        // 5. Verify conservative mip coverage: even a single 1-pixel pinhole in the wall (depth = 0.0)
        // prevents false culling of a box covering that pixel!
        depth[(200 * ATLAS_TILE_W + 160) as usize] = 0.0;
        let mips_pinhole = build_cpu_hiz_tile(&depth);
        assert!(
            hiz_aabb_visible(
                clip_from_world,
                &mips_pinhole,
                Vec3::new(-12.0, -2.0, -30.0),
                Vec3::new(-1.0, 6.0, -22.0),
            ),
            "Single open pixel inside covered footprint must conservatively keep box visible"
        );
    }

    #[test]
    fn hiz_upload_preserves_candidate_offsets_and_signed_base_vertex() {
        let first = ClusterCandidateGpu {
            min_pos: [-1.25, 2.5, 3.75],
            slot_id: 4,
            max_pos: [5.0, 6.0, 7.0],
            cluster_id: 8,
            index_count: 9,
            first_index: 10,
            base_vertex: -11,
            batch_id: 12,
        };
        let records = [
            first,
            ClusterCandidateGpu {
                slot_id: 1,
                batch_id: 13,
                ..first
            },
        ];
        let bytes: &[u8] = cast_slice(&records);
        assert_eq!(bytes.as_ptr(), records.as_ptr().cast::<u8>());
        assert_eq!(bytes.len(), 2 * 48);
        assert_eq!(
            std::mem::align_of::<ClusterCandidateGpu>(),
            std::mem::align_of::<u32>()
        );
        for (i, c) in records.iter().enumerate() {
            // Each WGSL vec3 starts at a 16-byte boundary; the id occupies its fourth word.
            let words = [
                c.min_pos[0].to_bits(),
                c.min_pos[1].to_bits(),
                c.min_pos[2].to_bits(),
                c.slot_id,
                c.max_pos[0].to_bits(),
                c.max_pos[1].to_bits(),
                c.max_pos[2].to_bits(),
                c.cluster_id,
                c.index_count,
                c.first_index,
                c.base_vertex as u32,
                c.batch_id,
            ];
            let expected: Vec<_> = words.into_iter().flat_map(u32::to_ne_bytes).collect();
            assert_eq!(&bytes[i * 48..(i + 1) * 48], expected);
        }
    }

    #[test]
    fn atlas_upload_preserves_column_major_bones_and_indirect_records() {
        let bones = [
            Mat4::from_translation(Vec3::new(-1.5, 2.0, 3.0)),
            Mat4::from_rotation_x(0.75),
        ];
        let expected: Vec<_> = bones
            .iter()
            .flat_map(|m| m.to_cols_array())
            .flat_map(f32::to_ne_bytes)
            .collect();
        assert_eq!(cast_slice::<_, u8>(&bones), expected);
        assert_eq!(bytes_of(&bones[1]), &expected[64..]);

        let args = [[12, 1, 0x1234_5678, (-7i32) as u32, 0], [3, 1, 4, 5, 0]];
        let expected: Vec<_> = args
            .into_iter()
            .flatten()
            .flat_map(u32::to_ne_bytes)
            .collect();
        assert_eq!(cast_slice::<_, u8>(&args), expected);
        assert!(cast_slice::<Mat4, u8>(&[]).is_empty());
    }

    #[test]
    fn hiz_upload_initializes_only_live_words_and_zero_pads_to_256_bytes() {
        for count in [0, 1, 63, 64, 65, SLOT_COUNT * 123] {
            let words = initial_hiz_visibility(count);
            let bytes: &[u8] = cast_slice(&words);
            assert_eq!(bytes.len(), (count * 4).next_multiple_of(256));
            assert!(words[..count].iter().all(|&word| word == 1));
            assert!(bytes[count * 4..].iter().all(|&byte| byte == 0));
        }
    }

    #[test]
    fn hiz_struct_sizes_match_wgsl_std430() {
        assert_eq!(std::mem::size_of::<ClusterCandidateGpu>(), 48);
        assert_eq!(HIZ_PARAMS_BYTES, 32 + SLOT_COUNT * 64);
        assert_eq!(HIZ_TILE_W * ATLAS_COLS, HIZ_ATLAS_W);
        assert_eq!(HIZ_TILE_H * ATLAS_ROWS, HIZ_ATLAS_H);
        assert_eq!(HIZ_TILE_W % (1 << (HIZ_MIPS - 1)), 0);
        assert_eq!(HIZ_TILE_H % (1 << (HIZ_MIPS - 1)), 0);
    }

    #[test]
    fn hiz_wgsl_isolates_entry_point_bindings_with_ifdef_for_dx12() {
        let src = include_str!("grid_hiz.wgsl");
        for def in ["HIZ_PASS1", "HIZ_BUILD_0_3", "HIZ_BUILD_4_6", "HIZ_PASS2"] {
            assert!(
                src.contains(&format!("#ifdef {def}")),
                "grid_hiz.wgsl must guard entry point bindings with #ifdef {def} for DX12 HLSL"
            );
        }
        assert!(
            src.contains("atomicAdd(&p1_counts[c.batch_id], 1u)"),
            "Pass 1 must stream-compact surviving draws via atomicAdd"
        );
        assert!(
            src.contains("atomicAdd(&p2_counts[c.batch_id], 1u)"),
            "Pass 2 must stream-compact disoccluded draws via atomicAdd"
        );
    }

    #[test]
    fn hable_white_scale_and_backface_fast_match_reference() {
        let (a, b, c, d, f, wp) = (0.3538f32, 0.3258, 0.2528, 0.6966, 0.7819, 3.9996);
        let hable = (wp * (a * wp + c * b)) / (wp * (a * wp + b) + d * f);
        let white_scale = 1.0 / hable;
        assert!((white_scale - 1.2535155).abs() < 1e-5);

        let cam = Vec3::new(0.0, 2.0, 0.0);
        for (min, max, cone) in [
            ([10.0, 0.0, 10.0], [14.0, 4.0, 14.0], [90, 0, 90, 20]),
            ([10.0, 0.0, 10.0], [14.0, 4.0, 14.0], [-90, 0, -90, 20]),
            ([-2.0, 0.0, -2.0], [2.0, 4.0, 2.0], [0, 127, 0, 10]),
            ([10.0, 0.0, 10.0], [14.0, 4.0, 14.0], [90, 0, 90, 127]),
        ] {
            assert_eq!(
                cluster_is_backfacing_fast(cam, min, max, cone),
                crate::preview_clusters::cluster_is_backfacing(cam, min, max, cone)
            );
        }
    }

    #[test]
    fn hiz_o1_mip_selection_matches_loop_for_all_256_spans() {
        let max_mip = HIZ_MIPS - 1;
        for x0 in 0..HIZ_TILE_W {
            for x1 in x0..HIZ_TILE_W {
                // Reference loop
                let (mut ref_mip, mut r0, mut r1) = (0u32, x0, x1);
                for _ in 0..max_mip {
                    if (r1 - r0) <= 1 {
                        break;
                    }
                    ref_mip += 1;
                    r0 >>= 1;
                    r1 >>= 1;
                }
                // O(1) firstLeadingBit formula from grid_hiz.wgsl
                let span = x1 - x0;
                let mut mip = if span > 1 {
                    (31 - span.leading_zeros()).min(max_mip)
                } else {
                    0
                };
                let mut mx0 = x0 >> mip;
                let mut mx1 = x1 >> mip;
                if (mx1 - mx0) > 1 && mip < max_mip {
                    mip += 1;
                    mx0 >>= 1;
                    mx1 >>= 1;
                }
                assert_eq!(
                    (mip, mx0, mx1),
                    (ref_mip, r0, r1),
                    "O(1) mip selection mismatch for span [{x0}, {x1}]"
                );
            }
        }
    }

    fn low_update(
        gpu: &mut GridAtlasGpu,
        active: u16,
        frame: u64,
        target_changed: bool,
        encoded: bool,
    ) -> (bool, u16) {
        let mut state = GridAtlasExtract {
            dirty_mask: TileCadence::Low.dirty_mask_for_frame(frame),
            ..default()
        };
        let mask = gpu.schedule_slots(&mut state, active, target_changed);
        if encoded {
            gpu.mark_encoded();
        }
        (gpu.full_redraw, mask)
    }

    #[test]
    fn atlas_retry_clears_departed_slots_even_in_an_inactive_low_phase() {
        let mut gpu = GridAtlasGpu::default();
        assert_eq!(low_update(&mut gpu, 0xfff, 0, false, true), (true, 0xfff));
        // Slots 8..12 leave. Miss the first clear and its retry on their now-empty phase.
        for (frame, encoded) in [(1, false), (2, false), (3, true)] {
            assert_eq!(low_update(&mut gpu, 0x0ff, frame, false, encoded), (true, 0x0ff));
        }
        assert_eq!(low_update(&mut gpu, 0x0ff, 4, false, true), (false, 0x0f0));
        assert_eq!(low_update(&mut gpu, 0x0ff, 5, false, false), (false, 0));
        assert_eq!(low_update(&mut gpu, 0x0ff, 6, false, true), (false, 0x00f));
    }

    #[test]
    fn atlas_retry_first_frame_and_resize_wait_for_output() {
        let mut gpu = GridAtlasGpu::default();
        for (frame, resized) in [(0, false), (3, true)] {
            assert_eq!(low_update(&mut gpu, 0xfff, frame, resized, false), (true, 0xfff));
            assert_eq!(low_update(&mut gpu, 0xfff, frame + 1, false, true), (true, 0xfff));
            assert_eq!(low_update(&mut gpu, 0xfff, frame + 2, false, true), (false, 0xf00));
        }
    }

    #[test]
    fn atlas_retry_only_merges_unencoded_low_tiles() {
        let mut gpu = GridAtlasGpu::default();
        assert_eq!(low_update(&mut gpu, 0xfff, 0, false, true), (true, 0xfff));
        assert_eq!(low_update(&mut gpu, 0xfff, 1, false, false), (false, 0x0f0));
        assert_eq!(low_update(&mut gpu, 0xfff, 2, false, true), (false, 0xff0));
        assert_eq!(low_update(&mut gpu, 0xfff, 3, false, true), (false, 0x00f));
    }

    #[test]
    fn empty_atlas_is_reused_only_after_encode_and_until_invalidated() {
        let mut output = EmptyAtlasOutput::default();
        assert!(output.should_draw(0, true));
        assert!(output.should_draw(0, false)); // Final pipeline not ready.
        output.mark_encoded();
        assert!(!output.should_draw(0, false));

        assert!(output.should_draw(0, true)); // Target resized or output mode changed.
        assert!(output.should_draw(0, false)); // Retry pending clear.
        output.mark_encoded();
        assert!(!output.should_draw(0, false));

        assert!(output.should_draw(1 << 5, false)); // First active slot.
        assert!(output.should_draw(0, false)); // Slot left; old frame must be cleared.
        output.mark_encoded();
        output.invalidate(); // Grid deactivated (Focus).
        assert!(output.should_draw(0, false));
    }

    #[test]
    fn benchmark_counts_encoded_tiles_instead_of_all_active_slots() {
        use crate::perf::TileCadence;

        for (cadence, expected) in [
            (TileCadence::Full, 6),
            (TileCadence::Balanced, 3),
            (TileCadence::Low, 2),
        ] {
            let counts = AtlasBenchmarkCounters::default();
            let active = ALL_SLOTS_MASK & !(1 << 2);
            for frame in 0..6 {
                counts.record_encoded(active & cadence.dirty_mask_for_frame(frame));
            }
            counts.record_encoded(0);
            let mut reference = [expected; SLOT_COUNT];
            reference[2] = 0;
            assert_eq!(counts.snapshot(), reference);
        }
    }

    #[test]
    fn dynamic_atlas_tiers_are_lossless_and_bloom_aligned() {
        for &w in &[0.0f32, 240.0, 256.0, 320.0, 384.0, 400.0, 448.0, 460.0, 512.0, 600.0, 960.0] {
            let tier = crate::cameras::select_atlas_tile_size(w);
            assert!(tier.x <= ATLAS_TILE_W && tier.y <= ATLAS_TILE_H);
            if w > 0.0 && w <= ATLAS_TILE_W as f32 {
                assert!(
                    tier.x as f32 >= w,
                    "Tier {} must stay >= on-screen width {w} (lossless 1:1 sharpness)",
                    tier.x
                );
            }
            assert_eq!((tier.x * ATLAS_COLS) % (8 * ATLAS_COLS), 0);
            assert_eq!((tier.y * ATLAS_ROWS) % (8 * ATLAS_ROWS), 0);
        }
        // Preset caps must clamp large 1080p/1440p monitors cleanly while remaining 64x16 aligned.
        for cadence in crate::perf::TileCadence::ALL {
            let max_t = cadence.max_tile_size();
            let capped = crate::cameras::select_atlas_tile_size_for(640.0, max_t);
            assert_eq!(capped, max_t);
            assert_eq!(capped.x % 64, 0);
            assert_eq!(capped.y % 16, 0);
        }
    }

    #[test]
    fn cluster_pipeline_vertex_and_fragment_share_interface_defs() {
        let pipeline = AtlasClusterPipeline {
            view_layout: BindGroupLayoutDescriptor::new("v", &[]),
            mat_layout: BindGroupLayoutDescriptor::new("m", &[]),
            hdr_format: TextureFormat::Rgba16Float,
        };
        for (kind_name, render_kind) in [
            ("Surface", ClusterRenderKind::Surface),
            ("Overlay", ClusterRenderKind::Overlay),
            ("OverlayWritesOcclusion", ClusterRenderKind::OverlayWritesOcclusion),
        ] {
            for mask in [false, true] {
                let desc = pipeline.specialize(AtlasClusterKey {
                    double_sided: false,
                    mask,
                    render_kind,
                    depth_bias: 0,
                });
                let v = &desc.vertex.shader_defs;
                let f = &desc.fragment.as_ref().unwrap().shader_defs;
                for shared in ["ATLAS_OVERLAY", "ATLAS_MASK"] {
                    let def = shared.into();
                    assert_eq!(
                        v.contains(&def),
                        f.contains(&def),
                        "Vertex/fragment shader def {shared} diverged for ({kind_name}, mask={mask})"
                    );
                }
            }
        }
    }
}
