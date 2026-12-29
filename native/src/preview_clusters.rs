use crate::{
    director::Director,
    particles::{NativeParticleEngine, render::lights},
    grid_material::{fog_range_for, specialize_view_color},
    map_vpk::materials::{LightmapData, SkyboxData, TextureArrayData},
    preview_clusters_format::{
        ClusterEntry, ClusterMacroBlock, ClusterMaterialDesc, PreviewClustersRaw, VisWordMask,
    },
    scene::map::MidtownReady,
    voxel_vis::{VoxelVisibility, scene_to_source},
};
use bevy::{
    asset::{UntypedAssetId, load_internal_asset, uuid_handle},
    camera::primitives::Frustum,
    core_pipeline::{
        core_3d::{
            AlphaMask3d, CORE_3D_DEPTH_FORMAT, Opaque3d, Opaque3dBatchSetKey, Opaque3dBinKey,
            Transparent3d,
        },
        prepass::{OpaqueNoLightmap3dBatchSetKey, OpaqueNoLightmap3dBinKey},
    },
    ecs::{
        query::ROQueryItem,
        system::{SystemParamItem, lifetimeless::*},
    },
    mesh::VertexBufferLayout,
    pbr::{
        MeshPipeline, MeshPipelineKey, MeshPipelineViewLayoutKey, SetMeshViewBindGroup,
        SetMeshViewBindingArrayBindGroup, ViewKeyCache,
    },
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, BinnedRenderPhaseType, DrawFunctions, InputUniformIndex, PhaseItem,
            PhaseItemExtraIndex, RenderCommand, RenderCommandResult, SetItemPipeline,
            TrackedRenderPass, ViewBinnedRenderPhases, ViewSortedRenderPhases,
        },
        render_resource::{
            AddressMode, BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
            BindGroupLayoutEntries, BlendState, Buffer, BufferDescriptor, BufferInitDescriptor,
            BufferUsages,
            ColorTargetState, ColorWrites, CommandEncoderDescriptor, CompareFunction,
            DepthBiasState, DepthStencilState, Extent3d, Face, FilterMode, FragmentState,
            IndexFormat, LoadOp, MultisampleState, Operations, Origin3d, PipelineCache,
            PrimitiveState, RenderPassColorAttachment, RenderPassDescriptor,
            RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor,
            ShaderStages, SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp,
            TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect, TextureDescriptor,
            TextureDimension, TextureFormat, TextureSampleType, TextureUsages, TextureView,
            TextureViewDescriptor, TextureViewDimension, VertexAttribute, VertexFormat,
            VertexState, VertexStepMode,
            binding_types::{
                sampler, texture_2d, texture_2d_array, texture_cube, uniform_buffer_sized,
            },
        },
        renderer::{RenderDevice, RenderQueue},
        settings::WgpuFeatures,
        sync_world::{MainEntity, RenderEntity, SyncToRenderWorld},
        texture::GpuImage,
        view::{ExtractedView, RetainedViewEntity, ViewTarget},
    },
    shader::Shader,
};
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CLUSTERS_SHADER: Handle<Shader> = uuid_handle!("8e5d0c91-52f8-4f66-a3d3-907aa4530001");
const CLUSTERS_SKY_SHADER: Handle<Shader> = uuid_handle!("8e5d0c91-52f8-4f66-a3d3-907aa4530002");
pub(crate) const LOD1_DIST_SQ: f32 = 24.0 * 24.0;

const MIDTOWN_SKYBOX_WGSL: &str = r#"
#import bevy_pbr::mesh_view_bindings::view

@group(2) @binding(0) var skybox_tex: texture_cube<f32>;
@group(2) @binding(1) var skybox_sampler: sampler;
@group(2) @binding(2) var<uniform> sky_params: vec4<f32>;

struct SkyRaster {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_ray: vec3<f32>,
}

fn dusk_sky_fallback(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let horizon_t = clamp(d.y * 2.2, 0.0, 1.0);
    let zenith_t = pow(clamp(d.y, 0.0, 1.0), 0.55);
    let ground_t = clamp(-d.y * 3.0, 0.0, 1.0);
    let horizon = vec3<f32>(0.21, 0.145, 0.155);
    let mid_sky = vec3<f32>(0.068, 0.115, 0.195);
    let zenith = vec3<f32>(0.022, 0.050, 0.115);
    let ground = vec3<f32>(0.028, 0.040, 0.062);
    var sky = mix(horizon, mid_sky, smoothstep(0.0, 0.45, horizon_t));
    sky = mix(sky, zenith, zenith_t);
    sky = mix(sky, ground, ground_t);
    return sky;
}

@vertex
fn vertex(@builtin(vertex_index) vid: u32) -> SkyRaster {
    var out: SkyRaster;
    let x = select(-1.0, 3.0, vid == 1u);
    let y = select(-1.0, 3.0, vid == 2u);
    let ndc = vec2<f32>(x, y);
    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    let inv_x = 1.0 / max(abs(view.clip_from_view[0][0]), 0.0001);
    let inv_y = 1.0 / max(abs(view.clip_from_view[1][1]), 0.0001);
    let view_ray = vec3<f32>(ndc.x * inv_x, ndc.y * inv_y, -1.0);
    out.world_ray = (view.world_from_view * vec4<f32>(view_ray, 0.0)).xyz;
    return out;
}

fn hable_partial(x: vec3<f32>) -> vec3<f32> {
    let A = 0.3538;
    let B = 0.3258;
    let C = 0.2528;
    let D = 0.6966;
    let F = 0.7819;
    return (x * (A * x + vec3<f32>(C * B))) / (x * (A * x + vec3<f32>(B)) + vec3<f32>(D * F));
}

fn scene_to_target(hdr: vec3<f32>) -> vec3<f32> {
#ifdef DIRECTOR_LINEAR_HDR
    return hdr;
#else
    let white_point = 3.9996;
    let scaled = min(max(hdr, vec3<f32>(0.0)) * (2.8 * 0.8992), vec3<f32>(white_point));
    let white_scale = vec3<f32>(1.0) / hable_partial(vec3<f32>(white_point));
    return clamp(hable_partial(scaled) * white_scale, vec3<f32>(0.0), vec3<f32>(1.0));
#endif
}

@fragment
fn fragment(in: SkyRaster) -> @location(0) vec4<f32> {
    var sky: vec3<f32>;
    if sky_params.w >= 0.0 {
        let d = normalize(in.world_ray);
        // Source 2 cubemaps are authored in Source Z-up coordinates; inverse of
        // spatial::world([sx, sy, sz]) = [sx, sz, -sy] is [d.x, -d.z, d.y].
        let cube_dir = vec3<f32>(d.x, -d.z, d.y);
        sky = clamp(
            textureSampleLevel(skybox_tex, skybox_sampler, cube_dir, 0.0).rgb * sky_params.rgb,
            vec3<f32>(0.0),
            vec3<f32>(12.0),
        );
    } else {
        sky = dusk_sky_fallback(in.world_ray);
    }
    return vec4<f32>(scene_to_target(sky), 1.0);
}
"#;

pub(crate) struct PreviewClustersPlugin;

impl Plugin for PreviewClustersPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            CLUSTERS_SHADER,
            "midtown_clusters.wgsl",
            lights::receiver_shader
        );
        let _ = app.world_mut().resource_mut::<Assets<Shader>>().insert(
            &CLUSTERS_SKY_SHADER,
            Shader::from_wgsl(MIDTOWN_SKYBOX_WGSL, "midtown_skybox.wgsl"),
        );
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<SpecializedRenderPipelines<ClusterPipeline>>()
            .init_resource::<SpecializedRenderPipelines<ClusterSkyPipeline>>()
            .init_resource::<ClusterExtractState>()
            .init_resource::<ClusterGpuState>()
            .add_render_command::<Opaque3d, DrawClusterCommand>()
            .add_render_command::<Opaque3d, DrawClusterSkyCommand>()
            .add_render_command::<AlphaMask3d, DrawClusterCommand>()
            .add_render_command::<Transparent3d, DrawClusterCommand>()
            .add_systems(ExtractSchedule, extract_preview_clusters)
            .add_systems(
                Render,
                prepare_preview_clusters.in_set(RenderSystems::PrepareResources),
            )
            .add_systems(Render, queue_preview_clusters.in_set(RenderSystems::Queue));
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<ClusterPipeline>()
            .init_resource::<ClusterSkyPipeline>();
    }
}

#[derive(Component)]
pub(crate) struct ClusterBatchEntity(pub(crate) usize);

#[derive(Component)]
pub(crate) struct ClusterSkyEntity;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ClusterRenderKind {
    Surface,
    Overlay,
    OverlayWritesOcclusion,
}

impl ClusterRenderKind {
    pub(crate) fn is_overlay(self) -> bool {
        self != Self::Surface
    }

    pub(crate) fn writes_depth(self) -> bool {
        // Preserve the old late write for explicitly flagged VMATs until
        // their exact Source 2 occlusion channel is known.
        self != Self::Overlay
    }

    pub(crate) fn depth_bias(self, authored: i32) -> DepthBiasState {
        if self.is_overlay() {
            // Reverse-Z (GreaterEqual): positive constant + slope_scale keeps coplanar
            // decals on both axis-aligned and sloped surfaces cleanly above their
            // receivers across grazing angles, while clamp caps max bias so overlays
            // never poke through foreground geometry.
            DepthBiasState {
                constant: 48,
                slope_scale: 1.5,
                clamp: 0.0002,
            }
        } else {
            DepthBiasState {
                constant: authored,
                slope_scale: if authored > 0 { 1.5 } else { 0.0 },
                clamp: 0.0,
            }
        }
    }
}

fn overlay_ranks(materials: &[ClusterMaterialDesc]) -> Vec<u32> {
    let mut order: Vec<_> = materials
        .iter()
        .enumerate()
        .filter_map(|(i, mat)| mat.overlay.map(|overlay| (overlay.render_order, i)))
        .collect();
    order.sort_unstable();
    let mut ranks = vec![0; materials.len()];
    for (rank, (_, i)) in order.into_iter().enumerate() {
        ranks[i] = rank as u32;
    }
    ranks
}

fn focus_overlay_distance(rank: u32) -> f32 {
    // All map overlay draws follow opaque/masked draws, but precede view-space
    // translucent meshes and particles. Sort rank, not world distance, here.
    -1_000_000_000.0 + rank as f32 * 128.0
}

pub(crate) struct ClusterMaterialCpu {
    pub(crate) page_id: AssetId<Image>,
    pub(crate) mask: bool,
    pub(crate) double_sided: bool,
    pub(crate) depth_bias: i32,
    pub(crate) render_kind: ClusterRenderKind,
    pub(crate) overlay_rank: u32,
    pub(crate) macro_start: usize,
    pub(crate) macro_count: usize,
}

pub(crate) struct ClusterCullData {
    pub(crate) materials: Vec<ClusterMaterialCpu>,
    pub(crate) macro_blocks: Vec<ClusterMacroBlock>,
    pub(crate) clusters: Vec<ClusterEntry>,
    pub(crate) vis_masks: Vec<VisWordMask>,
    pub(crate) vis: VoxelVisibility,
}

// An empty child span means visibility is unknown (see vis_intersects).
// The archive's union of non-empty masks cannot disprove visibility of
// such a child. Relax only its parent's PVS gate, once, in memory. Both
// draw paths still check each child's PVS, frustum, distance and cone.
fn preserve_unmasked_children(blocks: &mut [ClusterMacroBlock], clusters: &[ClusterEntry]) {
    for block in blocks {
        if block.vis_count == 0 {
            continue;
        }
        let first = block.cluster_start as usize;
        let end = first + block.cluster_count as usize;
        if clusters
            .get(first..end)
            .is_some_and(|children| children.iter().any(|child| child.vis_count == 0))
        {
            block.vis_count = 0;
        }
    }
}

#[cfg(test)]
mod pvs_tests;

pub(crate) struct ClusterUploadPayload {
    pub(crate) vertex_bytes: Vec<u8>,
    pub(crate) index_bytes: Vec<u8>,
    pub(crate) lightmap: Option<LightmapData>,
    pub(crate) skybox: Option<SkyboxData>,
}

#[derive(Resource)]
pub(crate) struct PreviewClustersMain {
    pub(crate) cull: Arc<ClusterCullData>,
    pub(crate) upload: Arc<Mutex<Option<ClusterUploadPayload>>>,
}

pub(crate) fn load_clusters_from_vpk(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    archive: PreviewClustersRaw,
    vis: VoxelVisibility,
    albedo_pages: Vec<TextureArrayData>,
    lightmap: LightmapData,
    skybox: Option<SkyboxData>,
) -> Vec<Handle<Image>> {
    let page_handles: Vec<Handle<Image>> = albedo_pages
        .into_iter()
        .map(|page| images.add(page.to_bevy_image()))
        .collect();

    let ranks = overlay_ranks(&archive.materials);
    let mut materials = Vec::with_capacity(archive.materials.len());
    for (mat_idx, m) in archive.materials.iter().enumerate() {
        let page_idx = m
            .page_uri
            .strip_prefix("albedo-")
            .and_then(|s| s.split('.').next())
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            .min(page_handles.len().saturating_sub(1));
        materials.push(ClusterMaterialCpu {
            page_id: page_handles[page_idx].id(),
            mask: m.mask,
            double_sided: m.double_sided,
            depth_bias: m.depth_bias,
            render_kind: match m.overlay {
                None => ClusterRenderKind::Surface,
                Some(overlay) if overlay.write_occlusion => ClusterRenderKind::OverlayWritesOcclusion,
                Some(_) => ClusterRenderKind::Overlay,
            },
            overlay_rank: ranks[mat_idx],
            macro_start: m.macro_start as usize,
            macro_count: m.macro_count as usize,
        });
        commands.spawn((ClusterBatchEntity(mat_idx), SyncToRenderWorld));
    }
    commands.spawn((ClusterSkyEntity, SyncToRenderWorld));

    let mut macro_blocks = archive.macro_blocks;
    preserve_unmasked_children(&mut macro_blocks, &archive.clusters);
    commands.insert_resource(PreviewClustersMain {
        cull: Arc::new(ClusterCullData {
            materials,
            macro_blocks,
            clusters: archive.clusters,
            vis_masks: archive.vis_masks,
            vis,
        }),
        upload: Arc::new(Mutex::new(Some(ClusterUploadPayload {
            vertex_bytes: archive.vertex_bytes,
            index_bytes: archive.index_bytes,
            lightmap: Some(lightmap),
            skybox,
        }))),
    });

    page_handles
}

#[derive(Resource, Default)]
pub(crate) struct ClusterExtractState {
    pub(crate) active: bool,
    pub(crate) focus: bool,
    pub(crate) preview_distance: f32,
    pub(crate) fog_range: Vec4,
    particle_lights: lights::ViewLights,
    pub(crate) cull: Option<Arc<ClusterCullData>>,
    pub(crate) upload: Option<Arc<Mutex<Option<ClusterUploadPayload>>>>,
    batches: Vec<(Entity, MainEntity, usize)>,
    sky_entity: Option<(Entity, MainEntity)>,
}

fn extract_preview_clusters(
    mut state: ResMut<ClusterExtractState>,
    main: Extract<Option<Res<PreviewClustersMain>>>,
    grid_atlas: Extract<Option<Res<crate::cameras::GridAtlasTarget>>>,
    director: Extract<Res<Director>>,
    particles: Extract<Option<Res<NativeParticleEngine>>>,
    cameras: Extract<Query<(&crate::cameras::Preview, &Camera, &GlobalTransform, &Projection)>>,
    map: Extract<Res<MidtownReady>>,
    batch_q: Extract<Query<(RenderEntity, Entity, &ClusterBatchEntity)>>,
    sky_q: Extract<Query<(RenderEntity, Entity), With<ClusterSkyEntity>>>,
) {
    let Some(main) = main.as_ref() else {
        state.active = false;
        state.cull = None;
        state.batches.clear();
        state.sky_entity = None;
        return;
    };
    state.cull = Some(Arc::clone(&main.cull));
    if state.upload.is_none() {
        state.upload = Some(Arc::clone(&main.upload));
    }
    let use_grid_atlas = grid_atlas.is_some() && !director.focus;
    state.active = !use_grid_atlas && map.ready();
    state.focus = director.focus;
    let dist = if director.focus {
        180.0
    } else {
        director.preview_distance
    };
    state.preview_distance = dist;
    state.fog_range = fog_range_for(dist);
    // Focus has a single active 3D receiver. Never use a stale spectator or
    // pick one Grid camera's inputs for another should the atlas be absent.
    if lights::particle_lights_enabled() {
        state.particle_lights = lights::ViewLights::default();
        if state.active && state.focus
            && let Some(engine) = particles.as_deref()
            && let Some((_, _, gt, proj)) = cameras.iter()
                .find(|(preview, camera, ..)| preview.slot.is_none() && camera.is_active)
        {
            let clip = proj.get_clip_from_view() * gt.to_matrix().inverse();
            state.particle_lights = lights::select_lights(
                &engine.lights, gt.translation(), &Frustum::from_clip_from_world(&clip), dist,
            );
        }
    }
    state.batches.clear();
    for (re, me, b) in &batch_q {
        state.batches.push((re, MainEntity::from(me), b.0));
    }
    state.sky_entity = sky_q
        .iter()
        .next()
        .map(|(re, me)| (re, MainEntity::from(me)));
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ClusterPipelineKey {
    view_key: MeshPipelineKey,
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
    render_kind: ClusterRenderKind,
}

#[derive(Resource)]
pub(crate) struct ClusterPipeline {
    mesh_pipeline: MeshPipeline,
    material_layout: BindGroupLayoutDescriptor,
}

impl FromWorld for ClusterPipeline {
    fn from_world(world: &mut World) -> Self {
        let mesh_pipeline = world.resource::<MeshPipeline>().clone();
        let material_layout = BindGroupLayoutDescriptor::new(
            "preview_cluster_material_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer_sized(false, std::num::NonZeroU64::new(lights::uniform_size(16) as u64)),
                    texture_cube(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                ),
            ),
        );
        Self {
            mesh_pipeline,
            material_layout,
        }
    }
}

impl SpecializedRenderPipeline for ClusterPipeline {
    type Key = ClusterPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let view_layout = self
            .mesh_pipeline
            .get_view_layout(MeshPipelineViewLayoutKey::from(key.view_key));
        let overlay = key.render_kind.is_overlay();
        let mut frag_defs = if overlay {
            vec!["DIRECTOR_OVERLAY".into()]
        } else {
            Vec::new()
        };
        if key.render_kind == ClusterRenderKind::Overlay && !key.mask {
            frag_defs.push("DIRECTOR_OVERLAY_FADE".into());
        }
        if key.mask {
            frag_defs.push("DIRECTOR_MASK".into());
        }
        specialize_view_color(key.view_key, &mut frag_defs);
        let format = if key.view_key.contains(MeshPipelineKey::HDR) {
            ViewTarget::TEXTURE_FORMAT_HDR
        } else {
            TextureFormat::bevy_default()
        };
        let vertex_layout = VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Vertex,
            [
                VertexFormat::Uint32x2,
                VertexFormat::Snorm16x2,
                VertexFormat::Unorm16x2,
                VertexFormat::Unorm8x4,
                VertexFormat::Uint32,
            ],
        );
        let mut attributes = Vec::with_capacity(5);
        for (loc, attr) in vertex_layout.attributes.into_iter().enumerate() {
            attributes.push(VertexAttribute {
                shader_location: loc as u32,
                ..attr
            });
        }
        let vertex_layout = VertexBufferLayout {
            array_stride: crate::preview_clusters_format::CLUSTER_VERTEX_BYTES as u64,
            step_mode: VertexStepMode::Vertex,
            attributes,
        };
        RenderPipelineDescriptor {
            label: Some("preview_clusters_pipeline".into()),
            layout: vec![
                view_layout.main_layout.clone(),
                view_layout.binding_array_layout.clone(),
                self.material_layout.clone(),
            ],
            vertex: VertexState {
                shader: CLUSTERS_SHADER.clone(),
                shader_defs: if overlay {
                    vec!["DIRECTOR_OVERLAY".into()]
                } else {
                    Vec::new()
                },
                entry_point: Some("vertex".into()),
                buffers: vec![vertex_layout],
            },
            fragment: Some(FragmentState {
                shader: CLUSTERS_SHADER.clone(),
                shader_defs: frag_defs,
                entry_point: Some("fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format,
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
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: key.render_kind.writes_depth(),
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: key.render_kind.depth_bias(key.depth_bias),
            }),
            multisample: MultisampleState {
                count: key.view_key.msaa_samples(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        }
    }
}

#[derive(Resource)]
pub(crate) struct ClusterSkyPipeline {
    mesh_pipeline: MeshPipeline,
    sky_layout: BindGroupLayoutDescriptor,
}

impl FromWorld for ClusterSkyPipeline {
    fn from_world(world: &mut World) -> Self {
        let mesh_pipeline = world.resource::<MeshPipeline>().clone();
        let sky_layout = BindGroupLayoutDescriptor::new(
            "preview_cluster_sky_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    texture_cube(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer_sized(false, std::num::NonZeroU64::new(16)),
                ),
            ),
        );
        Self {
            mesh_pipeline,
            sky_layout,
        }
    }
}

impl SpecializedRenderPipeline for ClusterSkyPipeline {
    type Key = MeshPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let view_layout = self
            .mesh_pipeline
            .get_view_layout(MeshPipelineViewLayoutKey::from(key));
        let mut frag_defs = Vec::new();
        specialize_view_color(key, &mut frag_defs);
        let format = if key.contains(MeshPipelineKey::HDR) {
            ViewTarget::TEXTURE_FORMAT_HDR
        } else {
            TextureFormat::bevy_default()
        };
        RenderPipelineDescriptor {
            label: Some("preview_clusters_sky_pipeline".into()),
            layout: vec![
                view_layout.main_layout.clone(),
                view_layout.binding_array_layout.clone(),
                self.sky_layout.clone(),
            ],
            vertex: VertexState {
                shader: CLUSTERS_SKY_SHADER.clone(),
                shader_defs: Vec::new(),
                entry_point: Some("vertex".into()),
                buffers: Vec::new(),
            },
            fragment: Some(FragmentState {
                shader: CLUSTERS_SKY_SHADER.clone(),
                shader_defs: frag_defs,
                entry_point: Some("fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: default(),
            }),
            multisample: MultisampleState {
                count: key.msaa_samples(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            push_constant_ranges: Vec::new(),
            zero_initialize_workgroup_memory: false,
        }
    }
}

struct PendingBufferUpload {
    payload: ClusterUploadPayload,
    vb: Buffer,
    ib: Buffer,
    vb_off: usize,
    ib_off: usize,
}

#[derive(Resource, Default)]
pub(crate) struct ClusterGpuState {
    pub(crate) vertex_buffer: Option<Buffer>,
    pub(crate) index_buffer: Option<Buffer>,
    pub(crate) lightmap_view: Option<TextureView>,
    pub(crate) lightmap_sampler: Option<Sampler>,
    pub(crate) lightmap_bytes: u64,
    pub(crate) skybox_view: Option<TextureView>,
    pub(crate) skybox_sampler: Option<Sampler>,
    pub(crate) skybox_params: Vec4,
    pub(crate) skybox_bytes: u64,
    sky_params_buf: Option<Buffer>,
    sky_bind_group: Option<BindGroup>,
    pending_upload: Option<PendingBufferUpload>,
    indirect_buffer: Option<Buffer>,
    indirect_cap: usize,
    fog_buffer: Option<Buffer>,
    last_fog: Vec4,
    last_lights: lights::ViewLights,
    material_bind_groups: Vec<BindGroup>,
    pub(crate) supports_multi_draw: bool,
    slices: HashMap<(RetainedViewEntity, usize), (u64, u32)>,
    cpu_args: Vec<[u32; 5]>,
    mat_by_main: HashMap<MainEntity, usize>,
}

fn upload_skybox_cubemap(
    render_device: &RenderDevice,
    render_queue: &RenderQueue,
    skybox: Option<SkyboxData>,
) -> (TextureView, Sampler, Vec4, u64) {
    let linear_sampler = render_device.create_sampler(&SamplerDescriptor {
        label: Some("midtown_skybox_sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: FilterMode::Linear,
        ..default()
    });
    if let Some(sky) = skybox
        && sky.face_size >= 4
        && sky.mip_levels >= 1
    {
        let tex = render_device.create_texture(&TextureDescriptor {
            label: Some("midtown_skybox_bc6h_cube"),
            size: Extent3d {
                width: sky.face_size,
                height: sky.face_size,
                depth_or_array_layers: 6,
            },
            mip_level_count: sky.mip_levels,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Bc6hRgbUfloat,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut cursor = 0usize;
        let mut ok = true;
        for mip in 0..sky.mip_levels {
            let dim = (sky.face_size >> mip).max(1);
            let bpr = dim.div_ceil(4) * 16;
            let rows = dim.div_ceil(4);
            let face_bytes = (bpr * rows) as usize;
            for face in 0..6u32 {
                let Some(slice) = sky.data.get(cursor..cursor + face_bytes) else {
                    ok = false;
                    break;
                };
                render_queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &tex,
                        mip_level: mip,
                        origin: Origin3d {
                            x: 0,
                            y: 0,
                            z: face,
                        },
                        aspect: TextureAspect::All,
                    },
                    slice,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bpr),
                        rows_per_image: Some(rows),
                    },
                    Extent3d {
                        width: dim,
                        height: dim,
                        depth_or_array_layers: 1,
                    },
                );
                cursor += face_bytes;
            }
            if !ok {
                break;
            }
        }
        if ok {
            let view = tex.create_view(&TextureViewDescriptor {
                label: Some("midtown_skybox_cube_view"),
                dimension: Some(TextureViewDimension::Cube),
                ..default()
            });
            let params = Vec4::new(
                sky.tint[0] * sky.brightness,
                sky.tint[1] * sky.brightness,
                sky.tint[2] * sky.brightness,
                (sky.mip_levels.saturating_sub(1)) as f32,
            );
            return (view, linear_sampler, params, sky.data.len() as u64);
        }
    }

    // 1x1x6 dummy fallback cubemap; negative w tells shaders to use procedural dusk fallback.
    let tex = render_device.create_texture(&TextureDescriptor {
        label: Some("midtown_skybox_fallback_cube"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8UnormSrgb,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&TextureViewDescriptor {
        label: Some("midtown_skybox_fallback_view"),
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    (view, linear_sampler, Vec4::new(1.0, 1.0, 1.0, -1.0), 24)
}

/// 1-shot GPU 4x4 HDR box-filter downsample of the 8192x8192 BC6H lightmap (64 MiB) into a
/// 2048x2048 Rg11b10Ufloat texture (16 MiB, -48 MiB VRAM), pre-scaled by 1024x to preserve full
/// HDR irradiance precision without subnormal loss, then immediately releases the 64 MiB source.
fn build_downsampled_lightmap(
    render_device: &RenderDevice,
    render_queue: &RenderQueue,
    lm: LightmapData,
) -> (TextureView, Sampler, u64) {
    let wgpu_dev = render_device.wgpu_device();
    let src_tex = render_device.create_texture(&TextureDescriptor {
        label: Some("lightmap_bc6h_tmp"),
        size: Extent3d {
            width: lm.width,
            height: lm.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Bc6hRgbUfloat,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    render_queue.write_texture(
        TexelCopyTextureInfo {
            texture: &src_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        &lm.data,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(lm.width.div_ceil(4) * 16),
            rows_per_image: Some(lm.height.div_ceil(4)),
        },
        Extent3d {
            width: lm.width,
            height: lm.height,
            depth_or_array_layers: 1,
        },
    );
    let src_view = src_tex.create_view(&TextureViewDescriptor::default());

    let dst_w = (lm.width / 4).max(256);
    let dst_h = (lm.height / 4).max(256);
    let dst_format = if render_device
        .features()
        .contains(WgpuFeatures::RG11B10UFLOAT_RENDERABLE)
    {
        TextureFormat::Rg11b10Ufloat
    } else {
        TextureFormat::Rgba16Float
    };
    let dst_tex = render_device.create_texture(&TextureDescriptor {
        label: Some("lightmap_2k_hdr"),
        size: Extent3d {
            width: dst_w,
            height: dst_h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: dst_format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let dst_view = dst_tex.create_view(&TextureViewDescriptor::default());
    let linear_sampler = render_device.create_sampler(&SamplerDescriptor {
        label: Some("lightmap_linear_sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: FilterMode::Nearest,
        ..default()
    });

    let wgsl = format!(
        r#"
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

struct VsOut {{
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}}

@vertex
fn vs(@builtin(vertex_index) vid: u32) -> VsOut {{
    let x = select(-1.0, 3.0, vid == 1u);
    let y = select(-1.0, 3.0, vid == 2u);
    var out: VsOut;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {{
    let d = vec2<f32>({:.10}, {:.10});
    let c = (
        textureSampleLevel(src_tex, src_samp, in.uv + vec2<f32>(-d.x, -d.y), 0.0).rgb +
        textureSampleLevel(src_tex, src_samp, in.uv + vec2<f32>( d.x, -d.y), 0.0).rgb +
        textureSampleLevel(src_tex, src_samp, in.uv + vec2<f32>(-d.x,  d.y), 0.0).rgb +
        textureSampleLevel(src_tex, src_samp, in.uv + vec2<f32>( d.x,  d.y), 0.0).rgb
    ) * (0.25 * 1024.0);
    return vec4<f32>(max(c, vec3<f32>(0.0)), 1.0);
}}
"#,
        1.0 / lm.width.max(1) as f32,
        1.0 / lm.height.max(1) as f32
    );

    let shader = wgpu_dev.create_shader_module(bevy::render::render_resource::ShaderModuleDescriptor {
        label: Some("lightmap_downsample_shader"),
        source: bevy::render::render_resource::ShaderSource::Wgsl(wgsl.into()),
    });
    let bgl = render_device.create_bind_group_layout(
        Some("lightmap_downsample_bgl"),
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
            ),
        ),
    );
    let bg = render_device.create_bind_group(
        "lightmap_downsample_bg",
        &bgl,
        &BindGroupEntries::sequential((&src_view, &linear_sampler)),
    );
    let pl = wgpu_dev.create_pipeline_layout(&bevy::render::render_resource::PipelineLayoutDescriptor {
        label: Some("lightmap_downsample_pl"),
        bind_group_layouts: &[&bgl],
        push_constant_ranges: &[],
    });
    let pipe = wgpu_dev.create_render_pipeline(&bevy::render::render_resource::RawRenderPipelineDescriptor {
        label: Some("lightmap_downsample_pipe"),
        layout: Some(&pl),
        vertex: bevy::render::render_resource::RawVertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(bevy::render::render_resource::RawFragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: dst_format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview: None,
        cache: None,
    });

    let mut enc = render_device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("lightmap_downsample_enc"),
    });
    {
        let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
            label: Some("lightmap_downsample_pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Default::default()),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
    render_queue.submit([enc.finish()]);
    (dst_view, linear_sampler, u64::from(dst_w) * u64::from(dst_h) * 4)
}

#[inline]
fn dist_sq_aabb(p: Vec3, min: [f32; 3], max: [f32; 3]) -> f32 {
    let dx = if p.x < min[0] {
        min[0] - p.x
    } else if p.x > max[0] {
        p.x - max[0]
    } else {
        0.0
    };
    let dy = if p.y < min[1] {
        min[1] - p.y
    } else if p.y > max[1] {
        p.y - max[1]
    } else {
        0.0
    };
    let dz = if p.z < min[2] {
        min[2] - p.z
    } else if p.z > max[2] {
        p.z - max[2]
    } else {
        0.0
    };
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn vis_intersects(pvs_words: &[u32; 128], masks: &[VisWordMask]) -> bool {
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

pub(crate) fn compute_pvs_words(
    cull: &ClusterCullData,
    cam_pos: Vec3,
    cam_forward: Vec3,
    pvs_words: &mut [u32; 128],
) -> bool {
    // Union PVS across a tight 0.35m neighborhood around the camera so voxel-boundary transitions
    // never pop out nearby walls, without poking through 0.4m building walls into hidden streets.
    let probes = [
        cam_pos,
        cam_pos + cam_forward * 0.35,
        cam_pos - cam_forward * 0.35,
        cam_pos + Vec3::Y * 0.35,
        cam_pos - Vec3::Y * 0.30,
    ];
    pvs_words.fill(0);
    let mut tmp = [0u32; 128];
    let mut any_hit = false;
    for p in probes {
        if cull.vis.fill_pvs_words(scene_to_source(p.to_array()), &mut tmp) {
            any_hit = true;
            for (dst, &src) in pvs_words.iter_mut().zip(tmp.iter()) {
                *dst |= src;
            }
        }
    }
    any_hit
}

#[inline]
pub(crate) fn frustum_intersects_world_aabb(frustum: &Frustum, min: [f32; 3], max: [f32; 3]) -> bool {
    // Bevy Frustum half_spaces[0..5] are left, right, top, bottom, near (skip far at [5],
    // matching `intersects_obb(..., true, false)` since distance culling already clips far).
    for hs in &frustum.half_spaces[..5] {
        let p = hs.normal_d();
        let px = if p.x >= 0.0 { max[0] } else { min[0] };
        let py = if p.y >= 0.0 { max[1] } else { min[1] };
        let pz = if p.z >= 0.0 { max[2] } else { min[2] };
        if p.x * px + p.y * py + p.z * pz + p.w < 0.0 {
            return false;
        }
    }
    true
}

/// Conservative exact bounding-sphere normal-cone backface test for single-sided clusters.
/// Returns `true` ONLY when every triangle in `[min, max]` with face normal within `normal_cone`
/// is strictly back-facing from `cam_pos` (`dot(x - cam_pos, n) > 0` for all `x` in sphere and `n` in cone).
#[inline]
pub(crate) fn cluster_is_backfacing(
    cam_pos: Vec3,
    min: [f32; 3],
    max: [f32; 3],
    normal_cone: [i8; 4],
) -> bool {
    let cutoff = normal_cone[3];
    if cutoff >= 126 {
        return false;
    }
    let center = Vec3::new(
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    );
    let half = Vec3::new(
        (max[0] - min[0]) * 0.5,
        (max[1] - min[1]) * 0.5,
        (max[2] - min[2]) * 0.5,
    );
    let r = half.length();
    let v = center - cam_pos;
    let d2 = v.length_squared();
    if d2 <= r * r {
        return false;
    }
    let axis = Vec3::new(
        f32::from(normal_cone[0]),
        f32::from(normal_cone[1]),
        f32::from(normal_cone[2]),
    )
    .normalize_or_zero();
    if axis.length_squared() < 0.5 {
        return false;
    }
    let d_n = v.dot(axis);
    if d_n <= 0.0 {
        return false;
    }
    let sin_a = (f32::from(cutoff) / 127.0).clamp(0.0, 1.0);
    let cos_a = (1.0 - sin_a * sin_a).max(0.0).sqrt();
    let perp = (d2 - d_n * d_n).max(0.0).sqrt();
    d_n * cos_a - perp * sin_a > r
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::NoUninit)]
pub(crate) struct ClusterCandidateGpu {
    pub(crate) min_pos: [f32; 3],
    pub(crate) slot_id: u32,
    pub(crate) max_pos: [f32; 3],
    pub(crate) cluster_id: u32,
    pub(crate) index_count: u32,
    pub(crate) first_index: u32,
    pub(crate) base_vertex: i32,
    pub(crate) batch_id: u32,
}

/// Emits uncoalesced per-cluster candidates (with world AABB + cluster_id + base_vertex + batch_id)
/// for GPU Two-Pass Hi-Z occlusion culling & stream compaction. Reuses `visible_macros` scratch
/// buffer for zero heap allocations per frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cull_material_clusters_candidates(
    cull: &ClusterCullData,
    slot_id: u32,
    batch_id: u32,
    cam_pos: Vec3,
    frustum: &Frustum,
    max_dist_sq: f32,
    lod1_dist_sq: f32,
    has_pvs: bool,
    pvs_words: &[u32; 128],
    mat_idx: usize,
    visible_macros: &mut Vec<(f32, usize)>,
    out: &mut Vec<ClusterCandidateGpu>,
) -> (u64, u32) {
    let mat = &cull.materials[mat_idx];
    let eff_max_dist_sq = if mat.depth_bias > 0 {
        max_dist_sq.min(34.0 * 34.0)
    } else if mat.mask {
        max_dist_sq.min(54.0 * 54.0)
    } else {
        max_dist_sq
    };
    let start = out.len() as u32;
    visible_macros.clear();
    let macro_end = mat.macro_start + mat.macro_count;
    for mb_idx in mat.macro_start..macro_end {
        let mb = &cull.macro_blocks[mb_idx];
        let mb_d2 = dist_sq_aabb(cam_pos, mb.min, mb.max);
        if mb_d2 > eff_max_dist_sq {
            continue;
        }
        if !frustum_intersects_world_aabb(frustum, mb.min, mb.max) {
            continue;
        }
        if has_pvs {
            let vs = mb.vis_start as usize;
            let vc = mb.vis_count as usize;
            if !vis_intersects(pvs_words, &cull.vis_masks[vs..vs + vc]) {
                continue;
            }
        }
        visible_macros.push((mb_d2, mb_idx));
    }
    if visible_macros.len() > 1 {
        visible_macros.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    }
    let backface_cull = !mat.double_sided;
    for &(_, mb_idx) in visible_macros.iter() {
        let mb = &cull.macro_blocks[mb_idx];
        let cs = mb.cluster_start as usize;
        let cc = mb.cluster_count as usize;
        for (local_i, cl) in cull.clusters[cs..cs + cc].iter().enumerate() {
            let d2 = dist_sq_aabb(cam_pos, cl.min, cl.max);
            if d2 > eff_max_dist_sq {
                continue;
            }
            if !frustum_intersects_world_aabb(frustum, cl.min, cl.max) {
                continue;
            }
            if backface_cull && cluster_is_backfacing(cam_pos, cl.min, cl.max, cl.normal_cone) {
                continue;
            }
            if has_pvs {
                let vs = cl.vis_start as usize;
                let vc = cl.vis_count as usize;
                if !vis_intersects(pvs_words, &cull.vis_masks[vs..vs + vc]) {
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
            out.push(ClusterCandidateGpu {
                min_pos: cl.min,
                slot_id,
                max_pos: cl.max,
                cluster_id: (cs + local_i) as u32,
                index_count,
                first_index,
                base_vertex: cl.base_vertex,
                batch_id,
            });
        }
    }
    let count = out.len() as u32 - start;
    (start as u64 * 20, count)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cull_material_clusters(
    cull: &ClusterCullData,
    cam_pos: Vec3,
    frustum: &Frustum,
    max_dist_sq: f32,
    lod1_dist_sq: f32,
    has_pvs: bool,
    pvs_words: &[u32; 128],
    mat_idx: usize,
    args_out: &mut Vec<[u32; 5]>,
) -> (u64, u32) {
    let mat = &cull.materials[mat_idx];
    let eff_max_dist_sq = if mat.depth_bias > 0 {
        max_dist_sq.min(34.0 * 34.0)
    } else if mat.mask {
        max_dist_sq.min(54.0 * 54.0)
    } else {
        max_dist_sq
    };
    let arg_start = args_out.len() as u32;
    let macros = &cull.macro_blocks[mat.macro_start..mat.macro_start + mat.macro_count];
    // Opaque surfaces can use front-to-back Early-Z. Within an overlay batch,
    // keep the archive tie-break: equal-depth alpha-over is not commutative.
    // Camera-distance sorting swaps overlapping decals across macro boundaries.
    let mut visible_macros: Vec<(f32, &ClusterMacroBlock)> = Vec::new();
    for mb in macros {
        let mb_d2 = dist_sq_aabb(cam_pos, mb.min, mb.max);
        if mb_d2 > eff_max_dist_sq {
            continue;
        }
        if !frustum_intersects_world_aabb(frustum, mb.min, mb.max) {
            continue;
        }
        if has_pvs {
            let vs = mb.vis_start as usize;
            let vc = mb.vis_count as usize;
            if !vis_intersects(pvs_words, &cull.vis_masks[vs..vs + vc]) {
                continue;
            }
        }
        visible_macros.push((mb_d2, mb));
    }
    if !mat.render_kind.is_overlay() && visible_macros.len() > 1 {
        visible_macros.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    }
    let backface_cull = !mat.double_sided;
    for (_, mb) in visible_macros {
        let cs = mb.cluster_start as usize;
        let cc = mb.cluster_count as usize;
        for cl in &cull.clusters[cs..cs + cc] {
            let d2 = dist_sq_aabb(cam_pos, cl.min, cl.max);
            if d2 > eff_max_dist_sq {
                continue;
            }
            if !frustum_intersects_world_aabb(frustum, cl.min, cl.max) {
                continue;
            }
            if backface_cull && cluster_is_backfacing(cam_pos, cl.min, cl.max, cl.normal_cone) {
                continue;
            }
            if has_pvs {
                let vs = cl.vis_start as usize;
                let vc = cl.vis_count as usize;
                if !vis_intersects(pvs_words, &cull.vis_masks[vs..vs + vc]) {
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
            let base_v = cl.base_vertex as u32;
            // Coalesce contiguous index ranges sharing the same base_vertex into one indirect draw call.
            if args_out.len() > arg_start as usize {
                let prev = args_out.last_mut().unwrap();
                if prev[3] == base_v && prev[2] + prev[0] == first_index {
                    prev[0] += index_count;
                    continue;
                }
            }
            args_out.push([index_count, 1, first_index, base_v, 0]);
        }
    }
    let arg_count = args_out.len() as u32 - arg_start;
    (arg_start as u64 * 20, arg_count)
}

// Preserve the little-endian DrawIndexedIndirect layout. On Windows the CPU
// fallback records are already in upload order, so borrow them directly.
fn indirect_upload_bytes(args: &[[u32; 5]]) -> Cow<'_, [u8]> {
    if cfg!(target_endian = "little") {
        Cow::Borrowed(bytemuck::cast_slice(args))
    } else {
        Cow::Owned(args.iter().flatten().flat_map(|w| w.to_le_bytes()).collect())
    }
}

pub(crate) fn prepare_preview_clusters(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline_cache: Res<PipelineCache>,
    cluster_pipeline: Option<Res<ClusterPipeline>>,
    sky_pipeline: Option<Res<ClusterSkyPipeline>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    state: Res<ClusterExtractState>,
    mut gpu: ResMut<ClusterGpuState>,
    views: Query<&ExtractedView>,
) {
    let Some(cluster_pipeline) = cluster_pipeline else {
        return;
    };
    gpu.slices.clear();
    gpu.cpu_args.clear();
    gpu.mat_by_main.clear();
    for &(_, me, idx) in &state.batches {
        gpu.mat_by_main.insert(me, idx);
    }

    if gpu.vertex_buffer.is_none()
        && gpu.pending_upload.is_none()
        && let Some(upload_arc) = &state.upload
        && let Ok(mut guard) = upload_arc.lock()
        && let Some(mut payload) = guard.take()
    {
        if let Some(lm) = payload.lightmap.take() {
            let (lm_view, lm_sampler, lm_bytes) =
                build_downsampled_lightmap(&render_device, &render_queue, lm);
            gpu.lightmap_view = Some(lm_view);
            gpu.lightmap_sampler = Some(lm_sampler);
            gpu.lightmap_bytes = lm_bytes;
        }
        let (sky_view, sky_sampler, sky_params, sky_bytes) =
            upload_skybox_cubemap(&render_device, &render_queue, payload.skybox.take());
        gpu.skybox_view = Some(sky_view);
        gpu.skybox_sampler = Some(sky_sampler);
        gpu.skybox_params = sky_params;
        gpu.skybox_bytes = sky_bytes;
        gpu.sky_bind_group = None;
        gpu.sky_params_buf = Some(render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("preview_cluster_sky_params"),
            contents: bytemuck::bytes_of(&sky_params.to_array()),
            usage: BufferUsages::UNIFORM,
        }));
        gpu.supports_multi_draw = render_device
            .features()
            .contains(WgpuFeatures::MULTI_DRAW_INDIRECT_COUNT);
        let alloc_buf = |label: &'static str, usage: BufferUsages, len: usize| -> Buffer {
            let aligned_size = ((len + 255) & !255).max(256) as u64;
            render_device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: aligned_size,
                usage: usage | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let vb = alloc_buf(
            "preview_cluster_vertices",
            BufferUsages::VERTEX,
            payload.vertex_bytes.len(),
        );
        let ib = alloc_buf(
            "preview_cluster_indices",
            BufferUsages::INDEX,
            payload.index_bytes.len(),
        );
        gpu.pending_upload = Some(PendingBufferUpload {
            payload,
            vb,
            ib,
            vb_off: 0,
            ib_off: 0,
        });
    }

    // Pace cluster VB/IB uploads to 32 MiB/frame so wgpu never allocates a 1+ GB single-frame
    // staging spike or forces gpu-alloc's free-list allocator to permanently retain a 512 MB chunk.
    if let Some(mut pending) = gpu.pending_upload.take() {
        const BUDGET_PER_FRAME: usize = 32 * 1024 * 1024;
        let mut remaining = BUDGET_PER_FRAME;
        if pending.vb_off < pending.payload.vertex_bytes.len() && remaining > 0 {
            let end = (pending.vb_off + remaining).min(pending.payload.vertex_bytes.len());
            render_queue.write_buffer(
                &pending.vb,
                pending.vb_off as u64,
                &pending.payload.vertex_bytes[pending.vb_off..end],
            );
            remaining -= end - pending.vb_off;
            pending.vb_off = end;
        }
        if pending.ib_off < pending.payload.index_bytes.len() && remaining > 0 {
            let end = (pending.ib_off + remaining).min(pending.payload.index_bytes.len());
            render_queue.write_buffer(
                &pending.ib,
                pending.ib_off as u64,
                &pending.payload.index_bytes[pending.ib_off..end],
            );
            pending.ib_off = end;
        }
        if pending.vb_off >= pending.payload.vertex_bytes.len()
            && pending.ib_off >= pending.payload.index_bytes.len()
        {
            gpu.vertex_buffer = Some(pending.vb);
            gpu.index_buffer = Some(pending.ib);
        } else {
            gpu.pending_upload = Some(pending);
        }
    }

    let Some(cull) = &state.cull else {
        return;
    };
    if gpu.vertex_buffer.is_none() || gpu.index_buffer.is_none() || !state.active {
        return;
    }

    let eff_fog = Vec4::new(
        state.fog_range.x,
        state.fog_range.y,
        gpu.skybox_params.x,
        gpu.skybox_params.w,
    );
    if gpu.fog_buffer.is_none() || gpu.last_fog != eff_fog
        || (lights::particle_lights_enabled() && gpu.last_lights != state.particle_lights)
    {
        let mut bytes = [0u8; 16 + size_of::<lights::ViewLights>()];
        for (i, f) in eff_fog.to_array().into_iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        if lights::particle_lights_enabled() {
            bytes[16..].copy_from_slice(bytemuck::bytes_of(&state.particle_lights));
            gpu.last_lights = state.particle_lights;
        }
        let contents = &bytes[..lights::uniform_size(16)];
        if let Some(buf) = &gpu.fog_buffer {
            render_queue.write_buffer(buf, 0, contents);
        } else {
            gpu.fog_buffer = Some(render_device.create_buffer_with_data(&BufferInitDescriptor {
                label: Some("preview_cluster_fog"),
                contents,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            }));
        }
        gpu.last_fog = eff_fog;
    }

    if gpu.sky_bind_group.is_none()
        && let (Some(sky_pipe), Some(sky_view), Some(sky_sampler), Some(sky_buf)) = (
            sky_pipeline.as_deref(),
            &gpu.skybox_view,
            &gpu.skybox_sampler,
            &gpu.sky_params_buf,
        )
    {
        let layout = pipeline_cache.get_bind_group_layout(&sky_pipe.sky_layout);
        gpu.sky_bind_group = Some(render_device.create_bind_group(
            "preview_cluster_sky_bg",
            &layout,
            &BindGroupEntries::sequential((sky_view, sky_sampler, sky_buf.as_entire_binding())),
        ));
    }

    if gpu.material_bind_groups.len() != cull.materials.len() {
        let (Some(lm_view), Some(lm_sampler), Some(sky_view), Some(sky_sampler)) = (
            &gpu.lightmap_view,
            &gpu.lightmap_sampler,
            &gpu.skybox_view,
            &gpu.skybox_sampler,
        ) else {
            return;
        };
        let Some(fog_buf) = &gpu.fog_buffer else {
            return;
        };
        let mut built = Vec::with_capacity(cull.materials.len());
        let layout = pipeline_cache.get_bind_group_layout(&cluster_pipeline.material_layout);
        for mat in &cull.materials {
            let Some(albedo) = gpu_images.get(mat.page_id) else {
                return;
            };
            built.push(render_device.create_bind_group(
                "preview_cluster_mat_bg",
                &layout,
                &BindGroupEntries::sequential((
                    &albedo.texture_view,
                    &albedo.sampler,
                    lm_view,
                    lm_sampler,
                    fog_buf.as_entire_binding(),
                    sky_view,
                    sky_sampler,
                )),
            ));
        }
        gpu.material_bind_groups = built;
    }

    let max_dist_sq = (state.preview_distance + 1.5).powi(2);
    let lod1_dist_sq = if state.focus {
        f32::INFINITY
    } else {
        LOD1_DIST_SQ
    };
    let mut pvs_words = [0u32; 128];

    for view in &views {
        let clip_from_world = view
            .clip_from_world
            .unwrap_or_else(|| view.clip_from_view * Mat4::from(view.world_from_view.affine().inverse()));
        let frustum = Frustum::from_clip_from_world(&clip_from_world);
        let cam_pos = view.world_from_view.translation();
        let has_pvs = compute_pvs_words(cull, cam_pos, *view.world_from_view.forward(), &mut pvs_words);

        for mat_idx in 0..cull.materials.len() {
            let slice = cull_material_clusters(
                cull,
                cam_pos,
                &frustum,
                max_dist_sq,
                lod1_dist_sq,
                has_pvs,
                &pvs_words,
                mat_idx,
                &mut gpu.cpu_args,
            );
            if slice.1 > 0 {
                gpu.slices.insert((view.retained_view_entity, mat_idx), slice);
            }
        }
    }

    if !gpu.cpu_args.is_empty() && gpu.supports_multi_draw {
        let needed_bytes = gpu.cpu_args.len() * 20;
        if needed_bytes > gpu.indirect_cap {
            let new_cap = ((needed_bytes * 3 / 2).max(64 * 1024) + 255) & !255;
            gpu.indirect_buffer = Some(render_device.create_buffer(&BufferDescriptor {
                label: Some("preview_cluster_indirect"),
                size: new_cap as u64,
                usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            gpu.indirect_cap = new_cap;
        }
        if let Some(buf) = &gpu.indirect_buffer {
            render_queue.write_buffer(buf, 0, &indirect_upload_bytes(&gpu.cpu_args));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn queue_preview_clusters(
    opaque_draw_functions: Res<DrawFunctions<Opaque3d>>,
    alpha_mask_draw_functions: Res<DrawFunctions<AlphaMask3d>>,
    overlay_draw_functions: Res<DrawFunctions<Transparent3d>>,
    cluster_pipeline: Option<Res<ClusterPipeline>>,
    sky_pipeline: Option<Res<ClusterSkyPipeline>>,
    mut pipelines: ResMut<SpecializedRenderPipelines<ClusterPipeline>>,
    mut sky_pipelines: ResMut<SpecializedRenderPipelines<ClusterSkyPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    view_key_cache: Res<ViewKeyCache>,
    state: Res<ClusterExtractState>,
    gpu: Res<ClusterGpuState>,
    mut opaque_phases: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    mut alpha_mask_phases: ResMut<ViewBinnedRenderPhases<AlphaMask3d>>,
    mut transparent_phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    mut tick: Local<u32>,
) {
    let Some(cluster_pipeline) = cluster_pipeline else {
        return;
    };
    let Some(cull) = &state.cull else {
        return;
    };
    if !state.active || gpu.slices.is_empty() {
        return;
    }

    *tick = tick.wrapping_add(1);
    let current_tick = bevy::ecs::change_detection::Tick::new(*tick);
    let opaque_draw = opaque_draw_functions.read().id::<DrawClusterCommand>();
    let sky_draw = opaque_draw_functions.read().id::<DrawClusterSkyCommand>();
    let mask_draw = alpha_mask_draw_functions.read().id::<DrawClusterCommand>();
    let overlay_draw = overlay_draw_functions.read().id::<DrawClusterCommand>();

    for (&retained_view, &view_key) in view_key_cache.iter() {
        let Some(opaque_phase) = opaque_phases.get_mut(&retained_view) else {
            continue;
        };
        let Some(alpha_mask_phase) = alpha_mask_phases.get_mut(&retained_view) else {
            continue;
        };

        if let (Some(sky_pipe), Some((sky_re, sky_me))) =
            (sky_pipeline.as_deref(), state.sky_entity)
            && gpu.sky_bind_group.is_some()
        {
            let sky_pid = sky_pipelines.specialize(&pipeline_cache, sky_pipe, view_key);
            opaque_phase.add(
                Opaque3dBatchSetKey {
                    pipeline: sky_pid,
                    draw_function: sky_draw,
                    material_bind_group_index: None,
                    vertex_slab: default(),
                    index_slab: None,
                    lightmap_slab: None,
                },
                Opaque3dBinKey {
                    asset_id: UntypedAssetId::from(AssetId::<Image>::invalid()),
                },
                (sky_re, sky_me),
                InputUniformIndex(0),
                BinnedRenderPhaseType::NonMesh,
                current_tick,
            );
        }

        for &(re, me, mat_idx) in &state.batches {
            if !gpu.slices.contains_key(&(retained_view, mat_idx)) {
                continue;
            }
            let mat = &cull.materials[mat_idx];
            let pipeline_id = pipelines.specialize(
                &pipeline_cache,
                &cluster_pipeline,
                ClusterPipelineKey {
                    view_key,
                    mask: mat.mask,
                    double_sided: mat.double_sided,
                    depth_bias: mat.depth_bias,
                    render_kind: mat.render_kind,
                },
            );
            if mat.render_kind.is_overlay() {
                if let Some(phase) = transparent_phases.get_mut(&retained_view) {
                    phase.add(Transparent3d {
                        distance: focus_overlay_distance(mat.overlay_rank),
                        pipeline: pipeline_id,
                        entity: (re, me),
                        draw_function: overlay_draw,
                        batch_range: 0..1,
                        extra_index: PhaseItemExtraIndex::None,
                        indexed: true,
                    });
                }
                continue;
            }
            let bin_key_asset = UntypedAssetId::from(AssetId::<Image>::invalid());
            if mat.mask {
                alpha_mask_phase.add(
                    OpaqueNoLightmap3dBatchSetKey {
                        draw_function: mask_draw,
                        pipeline: pipeline_id,
                        material_bind_group_index: None,
                        vertex_slab: default(),
                        index_slab: None,
                    },
                    OpaqueNoLightmap3dBinKey {
                        asset_id: bin_key_asset,
                    },
                    (re, me),
                    InputUniformIndex(0),
                    BinnedRenderPhaseType::NonMesh,
                    current_tick,
                );
            } else {
                opaque_phase.add(
                    Opaque3dBatchSetKey {
                        pipeline: pipeline_id,
                        draw_function: opaque_draw,
                        material_bind_group_index: None,
                        vertex_slab: default(),
                        index_slab: None,
                        lightmap_slab: None,
                    },
                    Opaque3dBinKey {
                        asset_id: bin_key_asset,
                    },
                    (re, me),
                    InputUniformIndex(0),
                    BinnedRenderPhaseType::NonMesh,
                    current_tick,
                );
            }
        }
    }
}

type DrawClusterSkyCommand = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawClusterSky,
);

struct DrawClusterSky;

impl<P: PhaseItem> RenderCommand<P> for DrawClusterSky {
    type Param = SRes<ClusterGpuState>;
    type ViewQuery = &'static ExtractedView;
    type ItemQuery = ();

    #[inline]
    fn render<'w>(
        _item: &P,
        _view: ROQueryItem<'w, '_, Self::ViewQuery>,
        _item_query: Option<()>,
        gpu: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let Some(bg) = gpu.into_inner().sky_bind_group.as_ref() else {
            return RenderCommandResult::Skip;
        };
        pass.set_bind_group(2, bg, &[]);
        pass.draw(0..3, 0..1);
        RenderCommandResult::Success
    }
}

type DrawClusterCommand = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawClusterIndirect,
);

struct DrawClusterIndirect;

impl<P: PhaseItem> RenderCommand<P> for DrawClusterIndirect {
    type Param = SRes<ClusterGpuState>;
    type ViewQuery = &'static ExtractedView;
    type ItemQuery = ();

    #[inline]
    fn render<'w>(
        item: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        _item_query: Option<()>,
        gpu: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let gpu = gpu.into_inner();
        let Some(&mat_idx) = gpu.mat_by_main.get(&item.main_entity()) else {
            return RenderCommandResult::Skip;
        };
        let Some(&(offset_bytes, count)) = gpu.slices.get(&(view.retained_view_entity, mat_idx))
        else {
            return RenderCommandResult::Skip;
        };
        let (Some(vb), Some(ib), Some(bg)) = (
            gpu.vertex_buffer.as_ref(),
            gpu.index_buffer.as_ref(),
            gpu.material_bind_groups.get(mat_idx),
        ) else {
            return RenderCommandResult::Skip;
        };

        pass.set_bind_group(2, bg, &[]);
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.set_index_buffer(ib.slice(..), IndexFormat::Uint16);
        if gpu.supports_multi_draw
            && let Some(indirect) = &gpu.indirect_buffer
        {
            pass.multi_draw_indexed_indirect(indirect, offset_bytes, count);
        } else {
            let start = (offset_bytes / 20) as usize;
            let end = start + count as usize;
            for rec in &gpu.cpu_args[start..end] {
                pass.draw_indexed(rec[2]..rec[2] + rec[0], rec[3] as i32, 0..1);
            }
        }
        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        camera::{CameraProjection, primitives::Aabb},
        math::Affine3A,
    };

    #[test]
    fn indirect_upload_preserves_little_endian_records_without_a_staging_copy() {
        let args = [[12, 1, 0x1234_5678, (-7i32) as u32, 0], [3, 1, 4, 5, 0]];
        let mut expected = Vec::new();
        for record in args {
            for word in record {
                expected.extend_from_slice(&word.to_le_bytes());
            }
        }
        let bytes = indirect_upload_bytes(&args);
        assert_eq!(bytes.as_ref(), expected);
        if cfg!(target_endian = "little") {
            assert_eq!(bytes.as_ptr(), args.as_ptr().cast::<u8>());
        }
        assert!(indirect_upload_bytes(&[]).is_empty());
    }

    #[test]
    fn ordered_overlay_coverage_preserves_opaque_depth_and_partial_color() {
        use crate::preview_clusters_format::ClusterOverlayDesc;

        let mat = |overlay| ClusterMaterialDesc {
            page_uri: String::new(),
            mask: false,
            double_sided: false,
            depth_bias: 64,
            overlay,
            macro_start: 0,
            macro_count: 0,
        };
        let ordered = |render_order| Some(ClusterOverlayDesc {
            render_order,
            write_occlusion: false,
        });
        let ranks = overlay_ranks(&[mat(ordered(8)), mat(None), mat(ordered(-2)), mat(ordered(8))]);
        assert_eq!(ranks, [1, 0, 0, 2]);
        assert!(focus_overlay_distance(ranks[2]) < focus_overlay_distance(ranks[0]));
        assert!(focus_overlay_distance(ranks[0]) < focus_overlay_distance(ranks[3]));

        // Reference for reversed-Z test, zero-alpha discard and source over.
        let overlay = ClusterRenderKind::Overlay;
        let flagged = ClusterRenderKind::OverlayWritesOcclusion;
        assert!(overlay.is_overlay() && flagged.is_overlay());
        assert!(!ClusterRenderKind::Surface.is_overlay());
        let bias = overlay.depth_bias(64);
        assert!(bias.constant > 0);
        assert!(bias.slope_scale > 0.0);
        assert!(bias.clamp > 0.0);
        let sample = |kind: ClusterRenderKind, color, depth, over, z, alpha| {
            if alpha <= 0.0 || z < depth {
                (color, depth)
            } else {
                (
                    over * alpha + color * (1.0 - alpha),
                    if kind.writes_depth() { z } else { depth },
                )
            }
        };
        assert_eq!(sample(overlay, 0.5, 0.25, 1.0, 0.3, 0.0), (0.5, 0.25));
        assert_eq!(sample(flagged, 0.5, 0.25, 1.0, 0.3, 0.0), (0.5, 0.25));
        assert_eq!(sample(overlay, 0.5, 0.25, 1.0, 0.3, 0.5), (0.75, 0.25));
        assert_eq!(sample(flagged, 0.5, 0.25, 1.0, 0.3, 0.5), (0.75, 0.3));
        assert_eq!(sample(overlay, 0.5, 0.45, 1.0, 0.3, 0.5), (0.5, 0.45));
    }

    #[test]
    fn color_overlay_fades_before_cluster_cull_in_grid_and_focus() {
        // Real nearest-vertex point of a colour-only overlay and the minimum
        // Z of its owning cluster in Midtown's fresh v14 importer output.
        let z = 83.436_62_f32;
        let aabb_min_z = 79.675_896_f32;
        let alpha = |near: f32, vertex: f32, fades: bool| {
            if near > 34.0 {
                return 0.0;
            }
            if !fades {
                return 0.8;
            }
            let t = ((vertex.powi(2) - 900.0) / (1156.0 - 900.0)).clamp(0.0, 1.0);
            0.8 * (1.0 - t * t * (3.0 - 2.0 * t))
        };
        let samples = [25.0, 26.0, 31.0, 33.0, 33.99, 34.0, 34.01, 35.0];
        let fade = |near| alpha(near, near + z - aabb_min_z, true);
        let forward = samples.map(fade);
        let backward: Vec<_> = samples.into_iter().rev().map(fade).collect();
        assert_eq!(forward.into_iter().rev().collect::<Vec<_>>(), backward);
        assert!(forward.windows(2).all(|p| p[0] >= p[1]));
        assert_eq!(forward[0], 0.8);
        assert_eq!(forward[5..], [0.0, 0.0, 0.0]);
        // The limiting point can coincide with the cluster AABB boundary.
        assert!((alpha(33.99, 33.99, true) - alpha(34.01, 34.01, true)).abs() < 0.0001);
        assert_eq!(alpha(33.99, 33.99, false), 0.8);
        // Fades must not soften coverage thresholds or remove a depth-writing
        // fragment. Identical threshold and pipeline gating in both views.
        let focus = include_str!("midtown_clusters.wgsl");
        let grid = include_str!("grid_atlas.wgsl");
        for (src, prefix) in [(focus, "DIRECTOR"), (grid, "ATLAS")] {
            assert!(src.contains(&format!("#ifdef {prefix}_OVERLAY_FADE")));
            assert!(src.contains("overlay_alpha *= 1.0 - smoothstep(900.0, 1156.0"));
            assert!(src.contains("if overlay_alpha <= 0.0"));
            assert!(
                src.contains("if source.a < (f32(in.surface.y) / 63.0)")
                    || src.contains("if source_a < (f32((in.surface >> 8u) & 0x3Fu) * (1.0 / 63.0))")
            );
        }
        for rust in [include_str!("preview_clusters.rs"), include_str!("grid_atlas.rs")] {
            assert!(rust.contains("if key.render_kind == ClusterRenderKind::Overlay && !key.mask"));
        }
    }

    #[test]
    fn crossing_two_overlapping_macros_keeps_overlay_order_but_not_opaque_order() {
        let mut cull = ClusterCullData {
            materials: vec![ClusterMaterialCpu {
                page_id: AssetId::default(),
                mask: false,
                double_sided: true,
                depth_bias: 64,
                render_kind: ClusterRenderKind::Surface,
                overlay_rank: 0,
                macro_start: 0,
                macro_count: 2,
            }],
            macro_blocks: Vec::new(),
            clusters: Vec::new(),
            vis_masks: Vec::new(),
            vis: VoxelVisibility::from_parts(
                0,
                0,
                [0.0; 3],
                [0.0; 3],
                64.0,
                vec![],
                vec![],
                vec![],
                vec![],
                vec![],
                vec![],
            ),
        };
        // Same z and material, different texture layers. The two spans overlap at x=0.
        for (i, x) in [(0, -3.0), (1, -0.5)] {
            let min = [x, -1.0, -10.0];
            let max = [x + 3.5, 1.0, -10.0];
            cull.macro_blocks.push(ClusterMacroBlock {
                min,
                max,
                cluster_start: i,
                cluster_count: 1,
                vis_start: 0,
                vis_count: 0,
            });
            cull.clusters.push(ClusterEntry {
                min,
                max,
                lod0_first: i * 6,
                lod0_count: 3,
                lod1_first: 12 + i * 6,
                lod1_count: 3,
                vis_start: 0,
                vis_count: 0,
                base_vertex: 0,
                normal_cone: [0, 0, 0, 127],
            });
        }
        let order = |data: &ClusterCullData, x, lod| {
            let pos = Vec3::new(x, 0.0, 0.0);
            let cam = GlobalTransform::from(Transform::from_translation(pos));
            let frustum = PerspectiveProjection::default().compute_frustum(&cam);
            let mut args = Vec::new();
            cull_material_clusters(
                data,
                pos,
                &frustum,
                95.0 * 95.0,
                lod,
                false,
                &[0; 128],
                0,
                &mut args,
            );
            args.iter().map(|arg| arg[2]).collect::<Vec<_>>()
        };
        assert_eq!(order(&cull, -2.0, LOD1_DIST_SQ), [0, 6]);
        assert_eq!(order(&cull, 2.0, LOD1_DIST_SQ), [6, 0]);
        for kind in [
            ClusterRenderKind::Overlay,
            ClusterRenderKind::OverlayWritesOcclusion,
        ] {
            cull.materials[0].render_kind = kind;
            for x in [-2.0, 0.0, 2.0] {
                assert_eq!(order(&cull, x, LOD1_DIST_SQ), [0, 6]);
                assert_eq!(order(&cull, x, 0.0), [12, 18]);
            }
        }
    }

    #[test]
    fn fast_world_aabb_frustum_matches_bevy_obb_test() {
        let cam = GlobalTransform::from(
            Transform::from_xyz(12.0, 5.0, -18.0).looking_at(Vec3::new(0.0, 2.0, 10.0), Vec3::Y),
        );
        let frustum = PerspectiveProjection {
            fov: 67.0_f32.to_radians(),
            aspect_ratio: 16.0 / 10.0,
            near: 0.1,
            far: 95.0,
            ..default()
        }
        .compute_frustum(&cam);

        for x in (-40..=40).step_by(8) {
            for y in (-10..=20).step_by(10) {
                for z in (-40..=60).step_by(10) {
                    let min = [x as f32, y as f32, z as f32];
                    let max = [x as f32 + 6.0, y as f32 + 5.0, z as f32 + 6.0];
                    let aabb = Aabb::from_min_max(Vec3::from_array(min), Vec3::from_array(max));
                    let expected = frustum.intersects_obb(&aabb, &Affine3A::IDENTITY, true, false);
                    let actual = frustum_intersects_world_aabb(&frustum, min, max);
                    assert_eq!(actual, expected, "mismatch for box {min:?}..{max:?}");
                }
            }
        }
    }

    #[test]
    fn cull_material_clusters_coalesces_contiguous_and_splits_on_gaps() {
        let cam = GlobalTransform::from(
            Transform::from_xyz(0.0, 2.0, 0.0).looking_at(Vec3::new(0.0, 2.0, -20.0), Vec3::Y),
        );
        let frustum = PerspectiveProjection {
            fov: 67.0_f32.to_radians(),
            aspect_ratio: 16.0 / 10.0,
            near: 0.1,
            far: 95.0,
            ..default()
        }
        .compute_frustum(&cam);

        // 4 clusters in one macro block:
        // #0 and #1 are adjacent in LOD0 indices [0..30] and [30..60] (in front -> must merge to [0..60])
        // #2 is behind the camera (culled -> creates gap!)
        // #3 is at [90..120] in front -> must become a separate draw call [90..120].
        let cull = ClusterCullData {
            materials: vec![ClusterMaterialCpu {
                page_id: AssetId::default(),
                mask: false,
                double_sided: false,
                depth_bias: 0,
                render_kind: ClusterRenderKind::Surface,
                overlay_rank: 0,
                macro_start: 0,
                macro_count: 1,
            }],
            macro_blocks: vec![ClusterMacroBlock {
                min: [-10.0, 0.0, -25.0],
                max: [10.0, 6.0, 10.0],
                cluster_start: 0,
                cluster_count: 4,
                vis_start: 0,
                vis_count: 0,
            }],
            clusters: vec![
                ClusterEntry {
                    min: [-2.0, 0.0, -10.0],
                    max: [2.0, 4.0, -6.0],
                    lod0_first: 0,
                    lod0_count: 30,
                    lod1_first: 120,
                    lod1_count: 12,
                    vis_start: 0,
                    vis_count: 0,
                    base_vertex: 0,
                    normal_cone: [0, 0, 0, 127],
                },
                ClusterEntry {
                    min: [-2.0, 0.0, -14.0],
                    max: [2.0, 4.0, -10.0],
                    lod0_first: 30,
                    lod0_count: 30,
                    lod1_first: 132,
                    lod1_count: 12,
                    vis_start: 0,
                    vis_count: 0,
                    base_vertex: 0,
                    normal_cone: [0, 0, 0, 127],
                },
                ClusterEntry {
                    min: [-2.0, 0.0, 5.0],
                    max: [2.0, 4.0, 9.0],
                    lod0_first: 60,
                    lod0_count: 30,
                    lod1_first: 144,
                    lod1_count: 12,
                    vis_start: 0,
                    vis_count: 0,
                    base_vertex: 0,
                    normal_cone: [0, 0, 0, 127],
                },
                ClusterEntry {
                    min: [-2.0, 0.0, -18.0],
                    max: [2.0, 4.0, -14.0],
                    lod0_first: 90,
                    lod0_count: 30,
                    lod1_first: 156,
                    lod1_count: 12,
                    vis_start: 0,
                    vis_count: 0,
                    base_vertex: 0,
                    normal_cone: [0, 0, 0, 127],
                },
            ],
            vis_masks: Vec::new(),
            vis: VoxelVisibility::from_parts(
                0,
                0,
                [0.0; 3],
                [0.0; 3],
                64.0,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ),
        };
        let pvs = [0u32; 128];
        let mut args = Vec::new();
        let (off, count) = cull_material_clusters(
            &cull,
            Vec3::new(0.0, 2.0, 0.0),
            &frustum,
            95.0 * 95.0,
            LOD1_DIST_SQ,
            false,
            &pvs,
            0,
            &mut args,
        );
        assert_eq!(off, 0);
        assert_eq!(count, 2, "expected #0+#1 merged and #3 separate after gap");
        assert_eq!(args[0], [60, 1, 0, 0, 0]);
        assert_eq!(args[1], [30, 1, 90, 0, 0]);
    }

    #[test]
    fn packed_vertex_pos21_and_oct_snorm8_roundtrip_within_bounds() {
        use crate::preview_clusters_format::{
            CLUSTER_VERTEX_BYTES, decode_oct_snorm8, decode_pos_21, decode_uv0_snorm16,
            encode_pos_21, encode_uv0_snorm16, pack_norm_surf,
        };
        assert_eq!(CLUSTER_VERTEX_BYTES, 24);
        // 0. Snorm16x2 albedo UV0 roundtrip across [-64, 64] -> < 0.0012 max error (< 0.25 texel at 128px).
        let mut max_uv_err = 0.0f32;
        for &u in &[-63.5f32, -12.345, -0.5, 0.0, 0.375, 17.8125, 63.25] {
            let dec = decode_uv0_snorm16(encode_uv0_snorm16([u, -u]));
            max_uv_err = max_uv_err.max((u - dec[0]).abs()).max((-u - dec[1]).abs());
        }
        assert!(
            max_uv_err < 0.0015,
            "Snorm16x2 UV0 error too large: {max_uv_err:.6}"
        );
        // 1. Position 21-bit quantization across full Midtown [-380..380] m -> < 0.4 mm max error.
        let mut max_pos_err = 0.0f32;
        for &x in &[-360.0f32, -123.456, -0.001, 0.0, 42.75, 330.125] {
            for &y in &[-40.0f32, 0.0, 18.5, 190.0] {
                for &z in &[-320.0f32, -12.34, 0.0, 210.5] {
                    let enc = encode_pos_21([x, y, z]);
                    let dec = decode_pos_21(enc);
                    max_pos_err = max_pos_err
                        .max((x - dec[0]).abs())
                        .max((y - dec[1]).abs())
                        .max((z - dec[2]).abs());
                }
            }
        }
        assert!(
            max_pos_err < 0.0004,
            "21-bit position error too large: {max_pos_err:.6} m"
        );

        // 2. Octahedral Snorm8x2 normal + surface packing roundtrip -> < 0.9 deg max error.
        let mut max_angle_deg = 0.0f64;
        for iy in -20..=20 {
            let y = iy as f32 / 20.0;
            let r = (1.0 - y * y).max(0.0).sqrt();
            for ia in 0..36 {
                let a = (ia as f32 / 36.0) * std::f32::consts::TAU;
                let n = Vec3::new(r * a.cos(), y, r * a.sin()).normalize();
                let packed = pack_norm_surf(n.to_array(), [217, 128, 1, 1]);
                assert_eq!((packed >> 16) & 0xFF, 217);
                assert_eq!((packed >> 24) & 0x3F, 32);
                assert_eq!((packed >> 30) & 1, 1);
                assert_eq!((packed >> 31) & 1, 1);
                let dec = decode_oct_snorm8(packed);
                let (nx, ny, nz) = (f64::from(n.x), f64::from(n.y), f64::from(n.z));
                let (dx, dy, dz) = (f64::from(dec[0]), f64::from(dec[1]), f64::from(dec[2]));
                let cx = ny * dz - nz * dy;
                let cy = nz * dx - nx * dz;
                let cz = nx * dy - ny * dx;
                let deg = (cx * cx + cy * cy + cz * cz)
                    .sqrt()
                    .atan2(nx * dx + ny * dy + nz * dz)
                    .to_degrees();
                max_angle_deg = max_angle_deg.max(deg);
            }
        }
        assert!(
            max_angle_deg < 0.9,
            "Octahedral Snorm8x2 error too large: {max_angle_deg:.4} deg"
        );
    }

    #[test]
    fn normal_cone_cull_rejects_strictly_backfacing_and_never_false_culls() {
        let cam = Vec3::new(0.0, 2.0, 0.0);
        // Wall cluster at z in [-22..-18], x in [-2..2], y in [0..4]:
        // 1. Facing -Z (away from camera at z=0), tight cone (~15 deg) -> MUST BE CULLED.
        let sin15 = (15.0_f32.to_radians().sin() * 127.0).ceil() as i8;
        assert!(cluster_is_backfacing(
            cam,
            [-2.0, 0.0, -22.0],
            [2.0, 4.0, -18.0],
            [0, 0, -127, sin15],
        ));
        // 2. Facing +Z (toward camera at z=0) -> MUST BE KEPT.
        assert!(!cluster_is_backfacing(
            cam,
            [-2.0, 0.0, -22.0],
            [2.0, 4.0, -18.0],
            [0, 0, 127, sin15],
        ));
        // 3. Camera inside bounding sphere -> MUST BE KEPT even if normal faces away.
        assert!(!cluster_is_backfacing(
            cam,
            [-4.0, -2.0, -4.0],
            [4.0, 6.0, 4.0],
            [0, 0, -127, sin15],
        ));
        // 4. Grazing cone where some triangle normal can face camera -> MUST BE KEPT.
        // Center = (10, 2, -10) -> v = (10, 0, -10) at 45 deg from -Z; cone half-angle 50 deg
        // means a face normal can point 5 deg past perpendicular toward camera!
        let sin50 = (50.0_f32.to_radians().sin() * 127.0).ceil() as i8;
        assert!(!cluster_is_backfacing(
            cam,
            [8.0, 0.0, -12.0],
            [12.0, 4.0, -8.0],
            [0, 0, -127, sin50],
        ));
        // 5. Disabled cone (cutoff == 127) -> NEVER culled.
        assert!(!cluster_is_backfacing(
            cam,
            [-2.0, 0.0, -22.0],
            [2.0, 4.0, -18.0],
            [0, 0, -127, 127],
        ));
    }
}
