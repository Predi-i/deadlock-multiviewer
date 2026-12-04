use bevy::{
    asset::{Asset, load_internal_asset, uuid_handle},
    image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor},
    mesh::{MeshVertexAttribute, MeshVertexBufferLayoutRef},
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::render_resource::{
        AsBindGroup, Face, RenderPipelineDescriptor, SpecializedMeshPipelineError, VertexFormat,
    },
    shader::{Shader, ShaderRef},
};

pub(super) const PREVIEW_ASSET: &str = "preview/preview.gltf";
pub(super) const SURFACE_ATTRIBUTE: MeshVertexAttribute =
    MeshVertexAttribute::new("DirectorSurface", 1084503171, VertexFormat::Float32x4);

const PREVIEW_SHADER: Handle<Shader> = uuid_handle!("6fb8f045-01ae-4cdc-b32a-227e66a0eb18");

pub(super) struct PreviewMapPlugin;

impl Plugin for PreviewMapPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            PREVIEW_SHADER,
            "midtown_preview.wgsl",
            Shader::from_wgsl
        );
        app.add_plugins(MaterialPlugin::<PreviewMaterial>::default());
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Pipeline {
    cull: Option<Face>,
    depth_bias: i32,
    mask: bool,
    opaque: bool,
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
#[bind_group_data(Pipeline)]
pub(super) struct PreviewMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    pub(crate) albedo: Handle<Image>,
    #[texture(2)]
    #[sampler(3)]
    pub(crate) lighting: Handle<Image>,
    #[uniform(4)]
    pub(crate) fog_range: Vec4,
    pub(crate) cull: Option<Face>,
    pub(crate) alpha: AlphaMode,
    pub(crate) depth_bias: i32,
}

impl From<&PreviewMaterial> for Pipeline {
    fn from(material: &PreviewMaterial) -> Self {
        Self {
            cull: material.cull,
            depth_bias: material.depth_bias,
            mask: matches!(material.alpha, AlphaMode::Mask(_)),
            opaque: matches!(material.alpha, AlphaMode::Opaque | AlphaMode::Mask(_)),
        }
    }
}

impl Material for PreviewMaterial {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Handle(PREVIEW_SHADER.clone())
    }

    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(PREVIEW_SHADER.clone())
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha
    }

    fn depth_bias(&self) -> f32 {
        self.depth_bias as f32
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let vertices = layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            Mesh::ATTRIBUTE_UV_1.at_shader_location(3),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(4),
            SURFACE_ATTRIBUTE.at_shader_location(5),
        ])?;
        descriptor.vertex.buffers = vec![vertices];
        descriptor.primitive.cull_mode = key.bind_group_data.cull;
        if let Some(fragment) = &mut descriptor.fragment {
            if key.bind_group_data.mask {
                fragment.shader_defs.push("DIRECTOR_MASK".into());
            }
            if key.bind_group_data.opaque {
                fragment.shader_defs.push("DIRECTOR_OPAQUE".into());
            }
        }
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.bias.constant = key.bind_group_data.depth_bias;
        }
        Ok(())
    }
}

pub(super) fn load_albedo(assets: &AssetServer, path: String) -> Handle<Image> {
    assets.load_with_settings(path, |settings: &mut ImageLoaderSettings| {
        settings.is_srgb = true;
        settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            anisotropy_clamp: 4,
            ..ImageSamplerDescriptor::linear()
        });
    })
}
