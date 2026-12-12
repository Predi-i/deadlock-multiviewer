use crate::{
    director::Director,
    grid_material::fog_range_for,
    map_vpk::materials::{LightmapData, TextureArrayData},
    preview_clusters_format::{
        ClusterEntry, ClusterMacroBlock, PreviewClustersRaw, VisWordMask,
    },
    scene::map::MidtownReady,
    voxel_vis::{VoxelVisibility, scene_to_source},
};
use bevy::{
    asset::{UntypedAssetId, load_internal_asset, uuid_handle},
    camera::primitives::{Aabb, Frustum},
    core_pipeline::{
        core_3d::{
            AlphaMask3d, CORE_3D_DEPTH_FORMAT, Opaque3d, Opaque3dBatchSetKey, Opaque3dBinKey,
        },
        prepass::{OpaqueNoLightmap3dBatchSetKey, OpaqueNoLightmap3dBinKey},
    },
    ecs::{
        query::ROQueryItem,
        system::{SystemParamItem, lifetimeless::*},
    },
    math::Affine3A,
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
            RenderCommand, RenderCommandResult, SetItemPipeline, TrackedRenderPass,
            ViewBinnedRenderPhases,
        },
        render_resource::{
            BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            Buffer, BufferDescriptor, BufferInitDescriptor, BufferUsages, ColorTargetState,
            ColorWrites, CompareFunction, DepthBiasState, DepthStencilState, Face, FragmentState,
            IndexFormat, MultisampleState, PipelineCache, PrimitiveState, RenderPipelineDescriptor,
            SamplerBindingType, ShaderStages, SpecializedRenderPipeline, SpecializedRenderPipelines,
            TextureFormat, TextureSampleType, VertexAttribute, VertexFormat, VertexState,
            VertexStepMode, binding_types::{sampler, texture_2d, texture_2d_array, uniform_buffer},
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
pub(crate) const LOD1_DIST_SQ: f32 = 36.0 * 36.0;

pub(crate) struct PreviewClustersPlugin;

impl Plugin for PreviewClustersPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            CLUSTERS_SHADER,
            "midtown_clusters.wgsl",
            Shader::from_wgsl
        );
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<SpecializedRenderPipelines<ClusterPipeline>>()
            .init_resource::<ClusterExtractState>()
            .init_resource::<ClusterGpuState>()
            .add_render_command::<Opaque3d, DrawClusterCommand>()
            .add_render_command::<AlphaMask3d, DrawClusterCommand>()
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
        render_app.init_resource::<ClusterPipeline>();
    }
}

#[derive(Component)]
pub(crate) struct ClusterBatchEntity(pub(crate) usize);

pub(crate) struct ClusterMaterialCpu {
    pub(crate) page_id: AssetId<Image>,
    pub(crate) mask: bool,
    pub(crate) double_sided: bool,
    pub(crate) depth_bias: i32,
    pub(crate) macro_start: usize,
    pub(crate) macro_count: usize,
}

pub(crate) struct ClusterCullData {
    pub(crate) materials: Vec<ClusterMaterialCpu>,
    pub(crate) macro_blocks: Vec<ClusterMacroBlock>,
    pub(crate) clusters: Vec<ClusterEntry>,
    pub(crate) vis_masks: Vec<VisWordMask>,
    pub(crate) vis: VoxelVisibility,
    pub(crate) lightmap_id: AssetId<Image>,
}

pub(crate) struct ClusterUploadPayload {
    pub(crate) vertex_bytes: Vec<u8>,
    pub(crate) index_bytes: Vec<u8>,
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
) -> (Handle<Image>, Vec<Handle<Image>>) {
    let lightmap_handle = images.add(lightmap.to_bevy_image());
    let page_handles: Vec<Handle<Image>> = albedo_pages
        .into_iter()
        .map(|page| images.add(page.to_bevy_image()))
        .collect();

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
            macro_start: m.macro_start as usize,
            macro_count: m.macro_count as usize,
        });
        commands.spawn((ClusterBatchEntity(mat_idx), SyncToRenderWorld));
    }

    commands.insert_resource(PreviewClustersMain {
        cull: Arc::new(ClusterCullData {
            materials,
            macro_blocks: archive.macro_blocks,
            clusters: archive.clusters,
            vis_masks: archive.vis_masks,
            vis,
            lightmap_id: lightmap_handle.id(),
        }),
        upload: Arc::new(Mutex::new(Some(ClusterUploadPayload {
            vertex_bytes: archive.vertex_bytes,
            index_bytes: archive.index_bytes,
        }))),
    });

    (lightmap_handle, page_handles)
}

#[derive(Resource, Default)]
pub(crate) struct ClusterExtractState {
    pub(crate) active: bool,
    pub(crate) focus: bool,
    pub(crate) preview_distance: f32,
    pub(crate) fog_range: Vec4,
    pub(crate) cull: Option<Arc<ClusterCullData>>,
    pub(crate) upload: Option<Arc<Mutex<Option<ClusterUploadPayload>>>>,
    batches: Vec<(Entity, MainEntity, usize)>,
}

fn extract_preview_clusters(
    mut state: ResMut<ClusterExtractState>,
    main: Extract<Option<Res<PreviewClustersMain>>>,
    grid_atlas: Extract<Option<Res<crate::cameras::GridAtlasTarget>>>,
    director: Extract<Res<Director>>,
    map: Extract<Res<MidtownReady>>,
    batch_q: Extract<Query<(RenderEntity, Entity, &ClusterBatchEntity)>>,
) {
    let Some(main) = main.as_ref() else {
        state.active = false;
        state.cull = None;
        state.batches.clear();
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
    state.batches.clear();
    for (re, me, b) in &batch_q {
        state.batches.push((re, MainEntity::from(me), b.0));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ClusterPipelineKey {
    view_key: MeshPipelineKey,
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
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
                    uniform_buffer::<Vec4>(false),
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
        let mut frag_defs = vec!["DIRECTOR_OPAQUE".into()];
        if key.mask {
            frag_defs.push("DIRECTOR_MASK".into());
        }
        let format = if key.view_key.contains(MeshPipelineKey::HDR) {
            ViewTarget::TEXTURE_FORMAT_HDR
        } else {
            TextureFormat::bevy_default()
        };
        let vertex_layout = VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Vertex,
            [
                VertexFormat::Float32x3,
                VertexFormat::Float32x3,
                VertexFormat::Float32x2,
                VertexFormat::Float32x2,
                VertexFormat::Unorm8x4,
                VertexFormat::Uint8x4,
            ],
        );
        let mut attributes = Vec::with_capacity(6);
        for (loc, attr) in vertex_layout.attributes.into_iter().enumerate() {
            attributes.push(VertexAttribute {
                shader_location: loc as u32,
                ..attr
            });
        }
        let vertex_layout = VertexBufferLayout {
            array_stride: 48,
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
                shader_defs: Vec::new(),
                entry_point: Some("vertex".into()),
                buffers: vec![vertex_layout],
            },
            fragment: Some(FragmentState {
                shader: CLUSTERS_SHADER.clone(),
                shader_defs: frag_defs,
                entry_point: Some("fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: None,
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
                depth_write_enabled: true,
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: DepthBiasState {
                    constant: key.depth_bias,
                    slope_scale: if key.depth_bias > 0 { 1.5 } else { 0.0 },
                    clamp: 0.0,
                },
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

#[derive(Resource, Default)]
pub(crate) struct ClusterGpuState {
    pub(crate) vertex_buffer: Option<Buffer>,
    pub(crate) index_buffer: Option<Buffer>,
    indirect_buffer: Option<Buffer>,
    indirect_cap: usize,
    fog_buffer: Option<Buffer>,
    last_fog: Vec4,
    material_bind_groups: Vec<BindGroup>,
    pub(crate) supports_multi_draw: bool,
    slices: HashMap<(RetainedViewEntity, usize), (u64, u32)>,
    cpu_args: Vec<[u32; 5]>,
    mat_by_main: HashMap<MainEntity, usize>,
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
    // Union PVS across a small neighborhood around the camera so voxel-boundary transitions
    // never pop out walls, while keeping PVS active outdoors for high 12-camera FPS.
    let probes = [
        cam_pos,
        cam_pos + cam_forward * 1.2,
        cam_pos - cam_forward * 0.6,
        cam_pos + Vec3::Y * 0.8,
        cam_pos - Vec3::Y * 0.5,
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
    let arg_start = args_out.len() as u32;
    let macros = &cull.macro_blocks[mat.macro_start..mat.macro_start + mat.macro_count];
    for mb in macros {
        if dist_sq_aabb(cam_pos, mb.min, mb.max) > max_dist_sq {
            continue;
        }
        let mb_aabb = Aabb::from_min_max(Vec3::from_array(mb.min), Vec3::from_array(mb.max));
        if !frustum.intersects_obb(&mb_aabb, &Affine3A::IDENTITY, true, false) {
            continue;
        }
        if has_pvs {
            let vs = mb.vis_start as usize;
            let vc = mb.vis_count as usize;
            if !vis_intersects(pvs_words, &cull.vis_masks[vs..vs + vc]) {
                continue;
            }
        }
        let cs = mb.cluster_start as usize;
        let cc = mb.cluster_count as usize;
        for cl in &cull.clusters[cs..cs + cc] {
            let d2 = dist_sq_aabb(cam_pos, cl.min, cl.max);
            if d2 > max_dist_sq {
                continue;
            }
            let cl_aabb = Aabb::from_min_max(Vec3::from_array(cl.min), Vec3::from_array(cl.max));
            if !frustum.intersects_obb(&cl_aabb, &Affine3A::IDENTITY, true, false) {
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
            args_out.push([index_count, 1, first_index, 0, 0]);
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
        && let Some(upload_arc) = &state.upload
        && let Ok(mut guard) = upload_arc.lock()
        && let Some(payload) = guard.take()
    {
        gpu.supports_multi_draw = render_device
            .features()
            .contains(WgpuFeatures::MULTI_DRAW_INDIRECT_COUNT);
        gpu.vertex_buffer = Some(render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("preview_cluster_vertices"),
            contents: &payload.vertex_bytes,
            usage: BufferUsages::VERTEX,
        }));
        gpu.index_buffer = Some(render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("preview_cluster_indices"),
            contents: &payload.index_bytes,
            usage: BufferUsages::INDEX,
        }));
    }

    let Some(cull) = &state.cull else {
        return;
    };
    if gpu.vertex_buffer.is_none() || gpu.index_buffer.is_none() || !state.active {
        return;
    }

    if gpu.fog_buffer.is_none() {
        let mut bytes = [0u8; 16];
        for (i, f) in state.fog_range.to_array().into_iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        gpu.fog_buffer = Some(render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("preview_cluster_fog"),
            contents: &bytes,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        }));
        gpu.last_fog = state.fog_range;
    } else if gpu.last_fog != state.fog_range
        && let Some(buf) = &gpu.fog_buffer
    {
        let mut bytes = [0u8; 16];
        for (i, f) in state.fog_range.to_array().into_iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        render_queue.write_buffer(buf, 0, &bytes);
        gpu.last_fog = state.fog_range;
    }

    if gpu.material_bind_groups.len() != cull.materials.len() {
        let Some(lightmap) = gpu_images.get(cull.lightmap_id) else {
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
                    &lightmap.texture_view,
                    &lightmap.sampler,
                    fog_buf.as_entire_binding(),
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
            let new_cap = (needed_bytes * 3 / 2).max(64 * 1024);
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

fn queue_preview_clusters(
    opaque_draw_functions: Res<DrawFunctions<Opaque3d>>,
    alpha_mask_draw_functions: Res<DrawFunctions<AlphaMask3d>>,
    cluster_pipeline: Option<Res<ClusterPipeline>>,
    mut pipelines: ResMut<SpecializedRenderPipelines<ClusterPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    view_key_cache: Res<ViewKeyCache>,
    state: Res<ClusterExtractState>,
    gpu: Res<ClusterGpuState>,
    mut opaque_phases: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    mut alpha_mask_phases: ResMut<ViewBinnedRenderPhases<AlphaMask3d>>,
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
    let mask_draw = alpha_mask_draw_functions.read().id::<DrawClusterCommand>();

    for (&retained_view, &view_key) in view_key_cache.iter() {
        let Some(opaque_phase) = opaque_phases.get_mut(&retained_view) else {
            continue;
        };
        let Some(alpha_mask_phase) = alpha_mask_phases.get_mut(&retained_view) else {
            continue;
        };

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
                },
            );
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
        pass.set_index_buffer(ib.slice(..), IndexFormat::Uint32);
        if gpu.supports_multi_draw
            && let Some(indirect) = &gpu.indirect_buffer
        {
            pass.multi_draw_indexed_indirect(indirect, offset_bytes, count);
        } else {
            let start = (offset_bytes / 20) as usize;
            let end = start + count as usize;
            for rec in &gpu.cpu_args[start..end] {
                pass.draw_indexed(rec[2]..rec[2] + rec[0], 0, 0..1);
            }
        }
        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
