use bevy::{
    asset::{Asset, load_internal_asset, uuid_handle},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::render_resource::{
        AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
    },
    shader::{Shader, ShaderRef},
};

use super::archive::BlendMode;

const PARTICLE_S2_SHADER: Handle<Shader> = uuid_handle!("e4a7c910-81c4-4a91-b8a2-7f023c612a01");

pub(crate) fn register_material(app: &mut App) {
    load_internal_asset!(
        app,
        PARTICLE_S2_SHADER,
        "particle_s2.wgsl",
        Shader::from_wgsl
    );
    app.add_plugins(MaterialPlugin::<S2ParticleMaterial>::default());
}

#[derive(Clone, Copy, ShaderType)]
pub(crate) struct ParticleUniforms {
    pub(crate) params: Vec4,
    pub(crate) size_params: Vec4,
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
#[bind_group_data(S2ParticleKey)]
pub(crate) struct S2ParticleMaterial {
    #[uniform(0)]
    pub(crate) uniforms: ParticleUniforms,
    #[texture(1)]
    #[sampler(2)]
    pub(crate) tex0: Handle<Image>,
    #[texture(3)]
    #[sampler(4)]
    pub(crate) tex1: Handle<Image>,
    pub(crate) blend: BlendMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct S2ParticleKey {
    blend: BlendMode,
}

impl From<&S2ParticleMaterial> for S2ParticleKey {
    fn from(mat: &S2ParticleMaterial) -> Self {
        Self { blend: mat.blend }
    }
}

impl Material for S2ParticleMaterial {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Handle(PARTICLE_S2_SHADER.clone())
    }

    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(PARTICLE_S2_SHADER.clone())
    }

    fn alpha_mode(&self) -> AlphaMode {
        match self.blend {
            BlendMode::Alpha => AlphaMode::Blend,
            BlendMode::Add => AlphaMode::Add,
            BlendMode::HalfBlendAdd => AlphaMode::Premultiplied,
        }
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let vertex_layout = layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            Mesh::ATTRIBUTE_UV_1.at_shader_location(3),
            Mesh::ATTRIBUTE_TANGENT.at_shader_location(4),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(5),
        ])?;
        descriptor.vertex.buffers = vec![vertex_layout];
        descriptor.primitive.cull_mode = None;
        if let Some(ds) = &mut descriptor.depth_stencil {
            ds.depth_write_enabled = false;
        }
        Ok(())
    }
}
