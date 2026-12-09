use crate::{
    SLOT_COUNT,
    cameras::{
        ATLAS_COLS, ATLAS_ROWS, ATLAS_TILE_H, ATLAS_TILE_W, AtlasSlotActive, GridAtlasTarget,
        Preview,
    },
    director::Director,
    grid_material::{GridActorMaterial, GridUnitMaterial, fog_range_for},
    particles::{archive::BlendMode, material::S2ParticleMaterial},
    preview_clusters::{ClusterExtractState, ClusterGpuState, compute_pvs_words, cull_material_clusters},
    scene::{map::MidtownReady, particle_material::ParticleMaterial},
};
use bevy::{
    asset::{load_internal_asset, uuid_handle},
    camera::{
        Exposure,
        primitives::{Aabb, Frustum},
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
            Buffer, BufferDescriptor, BufferInitDescriptor, BufferUsages, CachedRenderPipelineId,
            ColorTargetState, ColorWrites, CompareFunction, DepthStencilState, Extent3d, Face,
            FilterMode, FragmentState, IndexFormat, LoadOp, MultisampleState, Operations,
            PipelineCache, PrimitiveState, RenderPassColorAttachment,
            RenderPassDepthStencilAttachment, RenderPassDescriptor,
            RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
            SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp, Texture,
            TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
            TextureView, TextureViewDescriptor, VertexAttribute, VertexState, VertexStepMode,
            binding_types::{
                sampler, storage_buffer_read_only_sized, texture_2d, texture_2d_array,
                uniform_buffer_sized,
            },
        },
        renderer::{RenderContext, RenderDevice, RenderQueue},
        storage::{GpuShaderStorageBuffer, ShaderStorageBuffer},
        texture::GpuImage,
    },
    shader::Shader,
};
use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const GRID_ATLAS_SHADER: Handle<Shader> = uuid_handle!("9f2a1010-4b23-4d91-9b10-12a345678901");
const ATLAS_WIDTH: u32 = ATLAS_TILE_W * ATLAS_COLS;
const ATLAS_HEIGHT: u32 = ATLAS_TILE_H * ATLAS_ROWS;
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

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct GridAtlasNodeLabel;

#[derive(Resource, Clone, Default)]
pub(crate) struct GridAtlasStats(pub(crate) Arc<AtomicUsize>);

impl GridAtlasStats {
    pub(crate) fn drawn_items(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

pub(crate) struct GridAtlasPlugin;

impl Plugin for GridAtlasPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GRID_ATLAS_SHADER,
            "grid_atlas.wgsl",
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
            .init_resource::<AtlasPostPipelines>();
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
    preview_distance: f32,
    fog_range: Vec4,
    slots: [ExtractedSlotCam; SLOT_COUNT],
    items: Vec<ExtractMeshItem>,
    hero_bones: Vec<Mat4>,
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
            &'static SkinnedMesh,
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
            &'static MeshMaterial3d<GridActorMaterial>,
            Option<&'static RenderLayers>,
            &'static InheritedVisibility,
            Option<&'static Aabb>,
        ),
        Without<SkinnedMesh>,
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
) {
    let (grid_atlas, director, map, clusters) = &*meta;
    let (actor_mats, unit_mats, std_mats, particle_mats, s2_particle_mats, inv_bindposes) = &*mats;
    let (global_tfs, previews, actors_skinned, actors_static, units, solids, particles, s2_particles) =
        &*queries;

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
    state.active = !director.focus && map.ready() && clusters.is_some();

    if !state.active {
        return;
    }

    state.preview_distance = director.preview_distance;
    let exposure = Exposure::default().exposure();
    let fog = fog_range_for(director.preview_distance);
    state.fog_range = Vec4::new(fog.x, fog.y, exposure, 0.0);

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
            ATLAS_TILE_W as f32,
            ATLAS_TILE_H as f32,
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

    state.hero_bones.push(Mat4::IDENTITY);
    for (gt, mesh3d, mat_h, skin, layers, vis, aabb) in actors_skinned {
            if !vis.get() {
                continue;
            }
            let Some(mat) = actor_mats.get(&mat_h.0) else {
                continue;
            };
            let Some(ibp) = inv_bindposes.get(&skin.inverse_bindposes) else {
                continue;
            };
            let skin_base = state.hero_bones.len() as u32;
            for (j, &joint_e) in skin.joints.iter().enumerate() {
                let jg = global_tfs
                    .get(joint_e)
                    .map_or(Mat4::IDENTITY, |jtf| jtf.to_matrix());
                state
                    .hero_bones
                    .push(jg * ibp.get(j).copied().unwrap_or(Mat4::IDENTITY));
            }
            let (alpha, _) = alpha_to_u8(mat.alpha_mode);
            state.items.push(ExtractMeshItem {
                mesh_id: mesh3d.0.id(),
                world_from_local: Mat4::IDENTITY,
                world_affine: gt.affine(),
                world_pos: gt.translation(),
                aabb: aabb.copied(),
                skin_margin: 1.5,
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

    for (gt, mesh3d, mat_h, layers, vis, aabb) in actors_static {
        if !vis.get() {
            continue;
        }
        let Some(mat) = actor_mats.get(&mat_h.0) else {
            continue;
        };
        let (alpha, _) = alpha_to_u8(mat.alpha_mode);
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local: gt.to_matrix(),
            world_affine: gt.affine(),
            world_pos: gt.translation(),
            aabb: aabb.copied(),
            skin_margin: 0.0,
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

    for (gt, mesh3d, mat_h, layers, vis, aabb) in solids {
        if !vis.get() {
            continue;
        }
        let Some(mat) = std_mats.get(&mat_h.0) else {
            continue;
        };
        let (alpha, cutoff) = alpha_to_u8(mat.alpha_mode);
        let base = mat.base_color.to_linear().to_f32_array();
        let em = mat.emissive.to_f32_array();
        state.items.push(ExtractMeshItem {
            mesh_id: mesh3d.0.id(),
            world_from_local: gt.to_matrix(),
            world_affine: gt.affine(),
            world_pos: gt.translation(),
            aabb: aabb.copied(),
            skin_margin: 0.0,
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
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AtlasClusterKey {
    mask: bool,
    double_sided: bool,
    depth_bias: i32,
}

#[derive(Resource)]
struct AtlasClusterPipeline {
    view_layout: BindGroupLayoutDescriptor,
    mat_layout: BindGroupLayoutDescriptor,
}

impl FromWorld for AtlasClusterPipeline {
    fn from_world(_world: &mut World) -> Self {
        let view_layout = BindGroupLayoutDescriptor::new(
            "atlas_view_layout",
            &BindGroupLayoutEntries::single(
                ShaderStages::VERTEX_FRAGMENT,
                uniform_buffer_sized(true, NonZeroU64::new(176)),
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
                ),
            ),
        );
        Self {
            view_layout,
            mat_layout,
        }
    }
}

impl SpecializedRenderPipeline for AtlasClusterPipeline {
    type Key = AtlasClusterKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut v_defs = vec!["SCENE_PASS".into(), "CLUSTER_PASS".into()];
        let mut f_defs = vec!["SCENE_PASS".into(), "CLUSTER_PASS".into()];
        if key.mask {
            f_defs.push("ATLAS_MASK".into());
        }
        let attrs = VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Vertex,
            [
                bevy::render::render_resource::VertexFormat::Float32x3,
                bevy::render::render_resource::VertexFormat::Float32x3,
                bevy::render::render_resource::VertexFormat::Float32x2,
                bevy::render::render_resource::VertexFormat::Float32x2,
                bevy::render::render_resource::VertexFormat::Unorm8x4,
                bevy::render::render_resource::VertexFormat::Uint8x4,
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
                    array_stride: 48,
                    step_mode: VertexStepMode::Vertex,
                    attributes: attrs,
                }],
            },
            fragment: Some(FragmentState {
                shader: GRID_ATLAS_SHADER.clone(),
                shader_defs: f_defs,
                entry_point: Some("cluster_fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format: TextureFormat::Rgba16Float,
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
                format: TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: CompareFunction::GreaterEqual,
                stencil: default(),
                bias: bevy::render::render_resource::DepthBiasState {
                    constant: key.depth_bias,
                    slope_scale: if key.depth_bias > 0 { 1.5 } else { 0.0 },
                    clamp: 0.0,
                },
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
}

impl FromWorld for AtlasMeshPipeline {
    fn from_world(world: &mut World) -> Self {
        let view_layout = world
            .resource::<AtlasClusterPipeline>()
            .view_layout
            .clone();
        let instance_layout = BindGroupLayoutDescriptor::new(
            "atlas_instance_layout",
            &BindGroupLayoutEntries::single(
                ShaderStages::VERTEX_FRAGMENT,
                storage_buffer_read_only_sized(false, NonZeroU64::new(112)),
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
                    format: TextureFormat::Rgba16Float,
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
    pipeline: CachedRenderPipelineId,
}

impl FromWorld for AtlasSkyPipeline {
    fn from_world(world: &mut World) -> Self {
        let view_layout = world
            .resource::<AtlasClusterPipeline>()
            .view_layout
            .clone();
        let cache = world.resource::<PipelineCache>();
        let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some("atlas_sky_pipeline".into()),
            layout: vec![view_layout],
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
                    format: TextureFormat::Rgba16Float,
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
        Self { pipeline }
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
            TextureFormat::Rgba16Float,
        ));
        let bloom_down = cache.queue_render_pipeline(post_desc(
            "atlas_bloom_down",
            single_layout.clone(),
            Vec::new(),
            "bloom_down_fragment",
            TextureFormat::Rgba16Float,
        ));
        let bloom_up = cache.queue_render_pipeline(post_desc(
            "atlas_bloom_up",
            dual_layout.clone(),
            vec!["POST_DUAL".into()],
            "bloom_up_fragment",
            TextureFormat::Rgba16Float,
        ));
        let tonemap_composite = cache.queue_render_pipeline(post_desc(
            "atlas_tonemap_composite",
            dual_layout.clone(),
            vec!["POST_DUAL".into()],
            "tonemap_composite_fragment",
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
            fxaa,
        }
    }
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

#[derive(Clone)]
struct AtlasClusterBatch {
    pipeline: CachedRenderPipelineId,
    mat_idx: usize,
    indirect_offset: u64,
    draw_count: u32,
}

struct PostTarget {
    _tex: Texture,
    view: TextureView,
}

struct PostTargets {
    hdr: PostTarget,
    ldr: PostTarget,
    bloom_down: [PostTarget; 3],
    bloom_up: [PostTarget; 2],
    _sampler: Sampler,
    prefilter_bg: BindGroup,
    down1_bg: BindGroup,
    down2_bg: BindGroup,
    up1_bg: BindGroup,
    up0_bg: BindGroup,
    composite_bg: BindGroup,
    fxaa_bg: BindGroup,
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
    PostTarget { _tex: tex, view }
}

fn make_param_buf(render_device: &RenderDevice, label: &'static str, params: [f32; 4]) -> Buffer {
    let mut bytes = [0u8; 16];
    for (i, f) in params.into_iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
    }
    render_device.create_buffer_with_data(&BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage: BufferUsages::UNIFORM,
    })
}

#[derive(Resource, Default)]
struct GridAtlasGpu {
    ready_to_draw: bool,
    atlas_image_id: AssetId<Image>,
    depth_view: Option<TextureView>,
    _depth_tex: Option<Texture>,
    post: Option<PostTargets>,
    view_stride: u32,
    view_buf: Option<Buffer>,
    view_bg: Option<BindGroup>,
    fallback_view: Option<TextureView>,
    fallback_sampler: Option<Sampler>,
    _fallback_tex: Option<Texture>,
    hero_bones_buf: Option<Buffer>,
    hero_bones_cap: usize,
    instance_buf: Option<Buffer>,
    instance_bg: Option<BindGroup>,
    instance_cap: usize,
    cluster_indirect_buf: Option<Buffer>,
    cluster_indirect_cap: usize,
    cluster_cpu_args: Vec<[u32; 5]>,
    cluster_bgs: Vec<BindGroup>,
    mesh_bg_cache: HashMap<MeshBgKey, usize>,
    mesh_bgs: Vec<BindGroup>,
    slot_active: [bool; SLOT_COUNT],
    slot_clusters: [Vec<AtlasClusterBatch>; SLOT_COUNT],
    slot_opaque: [Vec<AtlasDrawCmd>; SLOT_COUNT],
    slot_transparent: [Vec<AtlasDrawCmd>; SLOT_COUNT],
}

fn mat4_to_bytes(m: &Mat4, out: &mut Vec<u8>) {
    for f in m.to_cols_array() {
        out.extend_from_slice(&f.to_le_bytes());
    }
}

fn prepare_grid_atlas(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline_cache: Res<PipelineCache>,
    cluster_pipeline: Option<Res<AtlasClusterPipeline>>,
    mesh_pipeline: Option<Res<AtlasMeshPipeline>>,
    post_pipelines: Option<Res<AtlasPostPipelines>>,
    mut cluster_pipelines: ResMut<SpecializedRenderPipelines<AtlasClusterPipeline>>,
    mut mesh_pipelines: ResMut<SpecializedRenderPipelines<AtlasMeshPipeline>>,
    render_meshes: Res<RenderAssets<RenderMesh>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    gpu_buffers: Res<RenderAssets<GpuShaderStorageBuffer>>,
    cluster_state: Res<ClusterExtractState>,
    cluster_gpu: Res<ClusterGpuState>,
    state: Res<GridAtlasExtract>,
    stats: Res<GridAtlasStats>,
    mut gpu: ResMut<GridAtlasGpu>,
) {
    gpu.ready_to_draw = false;
    for s in 0..SLOT_COUNT {
        gpu.slot_active[s] = false;
        gpu.slot_clusters[s].clear();
        gpu.slot_opaque[s].clear();
        gpu.slot_transparent[s].clear();
    }
    gpu.cluster_cpu_args.clear();

    if !state.active {
        stats.0.store(0, Ordering::Relaxed);
        return;
    }
    let (Some(c_pipe), Some(m_pipe), Some(p_pipe)) =
        (cluster_pipeline, mesh_pipeline, post_pipelines)
    else {
        return;
    };
    gpu.atlas_image_id = state.atlas_image_id;

    // 1. Ensure depth texture + HDR/bloom/LDR post targets.
    if gpu.depth_view.is_none() {
        let depth = create_target_tex(
            &render_device,
            "grid_atlas_depth",
            ATLAS_WIDTH,
            ATLAS_HEIGHT,
            TextureFormat::Depth32Float,
            false,
        );
        gpu.depth_view = Some(depth.view);
        gpu._depth_tex = Some(depth._tex);
    }

    if gpu.post.is_none() {
        let hdr = create_target_tex(
            &render_device,
            "grid_atlas_hdr",
            ATLAS_WIDTH,
            ATLAS_HEIGHT,
            TextureFormat::Rgba16Float,
            true,
        );
        let ldr = create_target_tex(
            &render_device,
            "grid_atlas_ldr",
            ATLAS_WIDTH,
            ATLAS_HEIGHT,
            TextureFormat::Rgba8UnormSrgb,
            true,
        );
        let w2 = (ATLAS_WIDTH / 2).max(1);
        let h2 = (ATLAS_HEIGHT / 2).max(1);
        let w4 = (ATLAS_WIDTH / 4).max(1);
        let h4 = (ATLAS_HEIGHT / 4).max(1);
        let w8 = (ATLAS_WIDTH / 8).max(1);
        let h8 = (ATLAS_HEIGHT / 8).max(1);
        let bloom_down = [
            create_target_tex(&render_device, "atlas_bloom_d0", w2, h2, TextureFormat::Rgba16Float, true),
            create_target_tex(&render_device, "atlas_bloom_d1", w4, h4, TextureFormat::Rgba16Float, true),
            create_target_tex(&render_device, "atlas_bloom_d2", w8, h8, TextureFormat::Rgba16Float, true),
        ];
        let bloom_up = [
            create_target_tex(&render_device, "atlas_bloom_u0", w2, h2, TextureFormat::Rgba16Float, true),
            create_target_tex(&render_device, "atlas_bloom_u1", w4, h4, TextureFormat::Rgba16Float, true),
        ];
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

        let b_pre = make_param_buf(
            &render_device,
            "atlas_post_pre_params",
            [1.0 / ATLAS_WIDTH as f32, 1.0 / ATLAS_HEIGHT as f32, 0.0, 0.0],
        );
        let b_d1 = make_param_buf(
            &render_device,
            "atlas_post_d1_params",
            [1.0 / w2 as f32, 1.0 / h2 as f32, 0.0, 0.0],
        );
        let b_d2 = make_param_buf(
            &render_device,
            "atlas_post_d2_params",
            [1.0 / w4 as f32, 1.0 / h4 as f32, 0.0, 0.0],
        );
        let b_u1 = make_param_buf(
            &render_device,
            "atlas_post_u1_params",
            [1.0 / w8 as f32, 1.0 / h8 as f32, 0.85, 0.0],
        );
        let b_u0 = make_param_buf(
            &render_device,
            "atlas_post_u0_params",
            [1.0 / w4 as f32, 1.0 / h4 as f32, 0.85, 0.0],
        );
        let b_comp = make_param_buf(
            &render_device,
            "atlas_post_comp_params",
            [1.0 / w2 as f32, 1.0 / h2 as f32, 0.10, 0.0],
        );
        let b_fxaa = make_param_buf(
            &render_device,
            "atlas_post_fxaa_params",
            [1.0 / ATLAS_WIDTH as f32, 1.0 / ATLAS_HEIGHT as f32, 0.0, 0.0],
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
        let down2_bg = render_device.create_bind_group(
            "atlas_post_d2_bg",
            &single_layout,
            &BindGroupEntries::sequential((&bloom_down[1].view, &sampler, b_d2.as_entire_binding())),
        );
        let up1_bg = render_device.create_bind_group(
            "atlas_post_u1_bg",
            &dual_layout,
            &BindGroupEntries::sequential((
                &bloom_down[2].view,
                &bloom_down[1].view,
                &sampler,
                b_u1.as_entire_binding(),
            )),
        );
        let up0_bg = render_device.create_bind_group(
            "atlas_post_u0_bg",
            &dual_layout,
            &BindGroupEntries::sequential((
                &bloom_up[1].view,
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
                &bloom_up[0].view,
                &sampler,
                b_comp.as_entire_binding(),
            )),
        );
        let fxaa_bg = render_device.create_bind_group(
            "atlas_post_fxaa_bg",
            &single_layout,
            &BindGroupEntries::sequential((&ldr.view, &sampler, b_fxaa.as_entire_binding())),
        );
        gpu.post = Some(PostTargets {
            hdr,
            ldr,
            bloom_down,
            bloom_up,
            _sampler: sampler,
            prefilter_bg,
            down1_bg,
            down2_bg,
            up1_bg,
            up0_bg,
            composite_bg,
            fxaa_bg,
            _param_bufs: vec![b_pre, b_d1, b_d2, b_u1, b_u0, b_comp, b_fxaa],
        });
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
        let align = render_device.limits().min_uniform_buffer_offset_alignment.max(256);
        gpu.view_stride = align;
        let buf = render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_views"),
            size: (align as usize * SLOT_COUNT) as u64,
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
                        size: NonZeroU64::new(176),
                    },
                )),
        ));
        gpu.view_buf = Some(buf);
    }

    // Write all 12 view uniforms cleanly.
    if let Some(view_buf) = gpu.view_buf.clone() {
        let stride = gpu.view_stride as usize;
        let mut bytes = vec![0u8; stride * SLOT_COUNT];
        for (s, slot) in state.slots.iter().enumerate() {
            gpu.slot_active[s] = slot.active;
            if !slot.active {
                continue;
            }
            let base = s * stride;
            let mut off = base;
            for f in slot.clip_from_world.to_cols_array() {
                bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
                off += 4;
            }
            for f in slot.world_from_view.to_cols_array() {
                bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
                off += 4;
            }
            for f in [slot.pos.x, slot.pos.y, slot.pos.z, 1.0] {
                bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
                off += 4;
            }
            for f in state.fog_range.to_array() {
                bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
                off += 4;
            }
            for f in slot.sky_params.to_array() {
                bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
                off += 4;
            }
        }
        render_queue.write_buffer(&view_buf, 0, &bytes);
    }

    // 4. Upload hero skinning bone buffer.
    let needed_bone_bytes = (state.hero_bones.len() * 64).max(64);
    let mut bones_reallocated = false;
    if needed_bone_bytes > gpu.hero_bones_cap {
        let cap = (needed_bone_bytes * 3 / 2).max(64 * 1024);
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
        let mut bone_bytes = Vec::with_capacity(needed_bone_bytes);
        for m in &state.hero_bones {
            mat4_to_bytes(m, &mut bone_bytes);
        }
        render_queue.write_buffer(buf, 0, &bone_bytes);
    }
    if bones_reallocated {
        gpu.mesh_bg_cache.clear();
        gpu.mesh_bgs.clear();
    }

    // 5. Build Cluster material bindgroups & cull clusters per active slot.
    let Some(cull) = &cluster_state.cull else {
        return;
    };
    if cluster_gpu.vertex_buffer.is_none() || cluster_gpu.index_buffer.is_none() {
        return;
    }
    if gpu.cluster_bgs.len() != cull.materials.len() {
        let Some(lightmap) = gpu_images.get(cull.lightmap_id) else {
            return;
        };
        let mut built = Vec::with_capacity(cull.materials.len());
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
                    &lightmap.texture_view,
                    &lightmap.sampler,
                )),
            ));
        }
        gpu.cluster_bgs = built;
    }

    let max_dist_sq = (state.preview_distance + 1.5).powi(2);
    let mut pvs_words = [0u32; 128];
    let mut total_drawn = 0usize;

    for (s, slot) in state.slots.iter().enumerate() {
        if !slot.active {
            continue;
        }
        let has_pvs = compute_pvs_words(cull, slot.pos, slot.forward, &mut pvs_words);
        for (mat_idx, mat) in cull.materials.iter().enumerate() {
            let (offset, count) = cull_material_clusters(
                cull,
                slot.pos,
                &slot.frustum,
                max_dist_sq,
                crate::preview_clusters::LOD1_DIST_SQ,
                has_pvs,
                &pvs_words,
                mat_idx,
                &mut gpu.cluster_cpu_args,
            );
            if count == 0 {
                continue;
            }
            let pid = cluster_pipelines.specialize(
                &pipeline_cache,
                &c_pipe,
                AtlasClusterKey {
                    mask: mat.mask,
                    double_sided: mat.double_sided,
                    depth_bias: mat.depth_bias,
                },
            );
            gpu.slot_clusters[s].push(AtlasClusterBatch {
                pipeline: pid,
                mat_idx,
                indirect_offset: offset,
                draw_count: count,
            });
            total_drawn += count as usize;
        }
    }

    if !gpu.cluster_cpu_args.is_empty() && cluster_gpu.supports_multi_draw {
        let needed = gpu.cluster_cpu_args.len() * 20;
        if needed > gpu.cluster_indirect_cap {
            let cap = (needed * 3 / 2).max(64 * 1024);
            gpu.cluster_indirect_buf = Some(render_device.create_buffer(&BufferDescriptor {
                label: Some("atlas_cluster_indirect"),
                size: cap as u64,
                usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            gpu.cluster_indirect_cap = cap;
        }
        if let Some(buf) = &gpu.cluster_indirect_buf {
            let mut bytes = Vec::with_capacity(needed);
            for rec in &gpu.cluster_cpu_args {
                for w in rec {
                    bytes.extend_from_slice(&w.to_le_bytes());
                }
            }
            render_queue.write_buffer(buf, 0, &bytes);
        }
    }

    // 6. Cull & collect instances + draw commands for all non-map meshes.
    let mut inst_bytes: Vec<u8> = Vec::with_capacity(state.items.len() * 2 * 112);
    let mut inst_idx: u32 = 0;

    let res_layout = pipeline_cache.get_bind_group_layout(&m_pipe.res_layout);
    let (Some(fb_view), Some(fb_samp), Some(hero_bones_buf)) = (
        gpu.fallback_view.clone(),
        gpu.fallback_sampler.clone(),
        gpu.hero_bones_buf.clone(),
    ) else {
        return;
    };

    for item in &state.items {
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
            // A missing texture slot uses white. A requested image may still be uploading.
            // Wait for that image so a transient fallback is never cached as its bind group.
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

        let pid = mesh_pipelines.specialize(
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

        let mut pushed_instance = false;
        let mut this_inst_idx = 0u32;

        for (s, slot) in state.slots.iter().enumerate() {
            if !slot.active || (slot.layers_mask & item.layers_mask) == 0 {
                continue;
            }
            if let Some(aabb) = item.aabb {
                let world_center = item.world_affine.transform_point3a(aabb.center);
                let dist_sq = Vec3::from(world_center).distance_squared(slot.pos);
                let radius = (item.world_affine.matrix3.x_axis.abs() * aabb.half_extents.x
                    + item.world_affine.matrix3.y_axis.abs() * aabb.half_extents.y
                    + item.world_affine.matrix3.z_axis.abs() * aabb.half_extents.z)
                    .length()
                    + item.skin_margin;
                if dist_sq > (state.preview_distance + 1.5 + radius).powi(2) {
                    continue;
                }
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
                if !slot
                    .frustum
                    .intersects_obb(&test_aabb, &item.world_affine, true, false)
                {
                    continue;
                }
            }

            if !pushed_instance {
                mat4_to_bytes(&item.world_from_local, &mut inst_bytes);
                for f in item.base_color {
                    inst_bytes.extend_from_slice(&f.to_le_bytes());
                }
                for f in item.emissive_cutoff {
                    inst_bytes.extend_from_slice(&f.to_le_bytes());
                }
                for f in item.extra {
                    inst_bytes.extend_from_slice(&f.to_le_bytes());
                }
                this_inst_idx = inst_idx;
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

    for s in 0..SLOT_COUNT {
        gpu.slot_opaque[s].sort_unstable_by(|a, b| {
            a.pipeline
                .cmp(&b.pipeline)
                .then(a.bg_idx.cmp(&b.bg_idx))
                .then(a.mesh_id.cmp(&b.mesh_id))
        });
        gpu.slot_transparent[s].sort_by(cmp_transparent_cmd);
    }

    let needed_inst = inst_bytes.len().max(112);
    if needed_inst > gpu.instance_cap {
        let cap = (needed_inst * 3 / 2).max(128 * 1024);
        let buf = render_device.create_buffer(&BufferDescriptor {
            label: Some("grid_atlas_instances"),
            size: cap as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = pipeline_cache.get_bind_group_layout(&m_pipe.instance_layout);
        gpu.instance_bg = Some(render_device.create_bind_group(
            "grid_atlas_instance_bg",
            &layout,
            &BindGroupEntries::single(buf.as_entire_binding()),
        ));
        gpu.instance_buf = Some(buf);
        gpu.instance_cap = cap;
    }
    if !inst_bytes.is_empty()
        && let Some(buf) = &gpu.instance_buf
    {
        render_queue.write_buffer(buf, 0, &inst_bytes);
    }

    stats.0.store(total_drawn, Ordering::Relaxed);
    gpu.ready_to_draw = true;
}

#[allow(clippy::too_many_arguments)]
fn draw_atlas_list<'w>(
    pass: &mut bevy::render::render_phase::TrackedRenderPass<'w>,
    pipeline_cache: &'w PipelineCache,
    render_meshes: &'w RenderAssets<RenderMesh>,
    mesh_allocator: &'w MeshAllocator,
    mesh_bgs: &'w [BindGroup],
    inst_bg: &'w BindGroup,
    cmds: &[AtlasDrawCmd],
) {
    let mut last_pid = None;
    let mut last_bg = None;
    let mut bound_inst = false;
    for cmd in cmds {
        let Some(pipeline) = pipeline_cache.get_render_pipeline(cmd.pipeline) else {
            continue;
        };
        let Some(gpu_mesh) = render_meshes.get(cmd.mesh_id) else {
            continue;
        };
        let Some(v_slice) = mesh_allocator.mesh_vertex_slice(&cmd.mesh_id) else {
            continue;
        };
        let Some(bg) = mesh_bgs.get(cmd.bg_idx) else {
            continue;
        };
        if last_pid != Some(cmd.pipeline) {
            pass.set_render_pipeline(pipeline);
            last_pid = Some(cmd.pipeline);
            if !bound_inst {
                pass.set_bind_group(1, inst_bg, &[]);
                bound_inst = true;
            }
        }
        if last_bg != Some(cmd.bg_idx) {
            pass.set_bind_group(2, bg, &[]);
            last_bg = Some(cmd.bg_idx);
        }
        pass.set_vertex_buffer(0, v_slice.buffer.slice(..));
        match &gpu_mesh.buffer_info {
            RenderMeshBufferInfo::Indexed {
                index_format,
                count,
            } => {
                let Some(i_slice) = mesh_allocator.mesh_index_slice(&cmd.mesh_id) else {
                    continue;
                };
                pass.set_index_buffer(i_slice.buffer.slice(..), *index_format);
                pass.draw_indexed(
                    i_slice.range.start..(i_slice.range.start + *count),
                    v_slice.range.start as i32,
                    cmd.instance_idx..(cmd.instance_idx + 1),
                );
            }
            RenderMeshBufferInfo::NonIndexed => {
                pass.draw(
                    v_slice.range.clone(),
                    cmd.instance_idx..(cmd.instance_idx + 1),
                );
            }
        }
    }
}

fn run_post_pass(
    render_context: &mut RenderContext<'_>,
    pipeline_cache: &PipelineCache,
    label: &'static str,
    pid: CachedRenderPipelineId,
    bg: &BindGroup,
    target: &TextureView,
) {
    let Some(pipeline) = pipeline_cache.get_render_pipeline(pid) else {
        return;
    };
    let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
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
    pass.set_render_pipeline(pipeline);
    pass.set_bind_group(0, bg, &[]);
    pass.draw(0..3, 0..1);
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

        let diagnostics = render_context.diagnostic_recorder();

        {
            let mut pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("grid_atlas_3d"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &post.hdr.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(LinearRgba::new(0.025, 0.045, 0.085, 1.0).into()),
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
            let pass_span = diagnostics.pass_span(&mut pass, "grid_atlas_3d");

            for s in 0..SLOT_COUNT {
                if !gpu.slot_active[s] {
                    continue;
                }
                let col = s as u32 % ATLAS_COLS;
                let row = s as u32 / ATLAS_COLS;
                let x = col * ATLAS_TILE_W;
                let y = row * ATLAS_TILE_H;
                pass.set_viewport(
                    x as f32,
                    y as f32,
                    ATLAS_TILE_W as f32,
                    ATLAS_TILE_H as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(x, y, ATLAS_TILE_W, ATLAS_TILE_H);
                pass.set_bind_group(0, view_bg, &[s as u32 * gpu.view_stride]);

                if let (Some(vb), Some(ib)) = (&cluster_gpu.vertex_buffer, &cluster_gpu.index_buffer) {
                    for batch in &gpu.slot_clusters[s] {
                        let Some(pipeline) = pipeline_cache.get_render_pipeline(batch.pipeline) else {
                            continue;
                        };
                        let Some(bg) = gpu.cluster_bgs.get(batch.mat_idx) else {
                            continue;
                        };
                        pass.set_render_pipeline(pipeline);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), IndexFormat::Uint32);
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
                                pass.draw_indexed(rec[2]..rec[2] + rec[0], 0, 0..1);
                            }
                        }
                    }
                }

                if let Some(inst_bg) = &gpu.instance_bg {
                    draw_atlas_list(
                        &mut pass,
                        pipeline_cache,
                        render_meshes,
                        mesh_allocator,
                        &gpu.mesh_bgs,
                        inst_bg,
                        &gpu.slot_opaque[s],
                    );
                }
                if let Some(sky) = sky_pipeline {
                    pass.set_render_pipeline(sky);
                    pass.draw(0..3, 0..1);
                }
                if let Some(inst_bg) = &gpu.instance_bg {
                    draw_atlas_list(
                        &mut pass,
                        pipeline_cache,
                        render_meshes,
                        mesh_allocator,
                        &gpu.mesh_bgs,
                        inst_bg,
                        &gpu.slot_transparent[s],
                    );
                }
            }

            pass_span.end(&mut pass);
        }

        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_bloom_prefilter",
            post_pipelines.bloom_prefilter,
            &post.prefilter_bg,
            &post.bloom_down[0].view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_bloom_down_1",
            post_pipelines.bloom_down,
            &post.down1_bg,
            &post.bloom_down[1].view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_bloom_down_2",
            post_pipelines.bloom_down,
            &post.down2_bg,
            &post.bloom_down[2].view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_bloom_up_1",
            post_pipelines.bloom_up,
            &post.up1_bg,
            &post.bloom_up[1].view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_bloom_up_0",
            post_pipelines.bloom_up,
            &post.up0_bg,
            &post.bloom_up[0].view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_tonemap_composite",
            post_pipelines.tonemap_composite,
            &post.composite_bg,
            &post.ldr.view,
        );
        run_post_pass(
            render_context,
            pipeline_cache,
            "atlas_fxaa",
            post_pipelines.fxaa,
            &post.fxaa_bg,
            &atlas_img.texture_view,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile_uv_bounds(uv: Vec2, texel: Vec2) -> (Vec2, Vec2) {
        let grid = Vec2::new(ATLAS_COLS as f32, ATLAS_ROWS as f32);
        let tile = (uv * grid).floor().clamp(Vec2::ZERO, grid - Vec2::ONE);
        let tmin = tile / grid + texel * 0.5;
        let tmax = (tile + Vec2::ONE) / grid - texel * 0.5;
        (tmin, tmax)
    }

    #[test]
    fn atlas_post_tile_clamping_never_crosses_tile_borders() {
        for div in [1u32, 2, 4, 8] {
            let w = ATLAS_WIDTH / div;
            let h = ATLAS_HEIGHT / div;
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
}
