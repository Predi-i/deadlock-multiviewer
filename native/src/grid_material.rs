use bevy::{
    asset::{Asset, load_internal_asset, uuid_handle},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::{
        render_resource::{
            AsBindGroup, Face, RenderPipelineDescriptor, ShaderType,
            SpecializedMeshPipelineError,
        },
        storage::ShaderStorageBuffer,
    },
    shader::{Shader, ShaderRef},
};

const GRID_ACTOR_SHADER: Handle<Shader> = uuid_handle!("8c1e7130-4f7c-414b-9e87-9f9df8e80101");
const GRID_UNIT_SHADER: Handle<Shader> = uuid_handle!("8c1e7130-4f7c-414b-9e87-9f9df8e80102");

pub(crate) struct GridMaterialPlugin;

impl Plugin for GridMaterialPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GRID_ACTOR_SHADER,
            "grid_actor.wgsl",
            Shader::from_wgsl
        );
        load_internal_asset!(app, GRID_UNIT_SHADER, "grid_unit.wgsl", Shader::from_wgsl);
        app.add_plugins((
            MaterialPlugin::<GridActorMaterial>::default(),
            MaterialPlugin::<GridUnitMaterial>::default(),
        ));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GridPipelineKey {
    cull: Option<Face>,
    mask: bool,
    opaque: bool,
}

#[derive(Clone, Copy, ShaderType)]
pub(crate) struct GridMaterialUniforms {
    pub(crate) base_color: Vec4,
    pub(crate) emissive: Vec4,
    pub(crate) fog_range: Vec4,
}

pub(crate) fn fog_range_for(preview_distance: f32) -> Vec4 {
    Vec4::new(
        preview_distance * 0.49,
        (preview_distance - 2.0).max(1.0),
        0.0,
        0.0,
    )
}

fn uniforms_from_standard(material: &StandardMaterial, fog_range: Vec4) -> GridMaterialUniforms {
    let base = material.base_color.to_linear().to_f32_array();
    let emissive = material.emissive.to_f32_array();
    let cutoff = match material.alpha_mode {
        AlphaMode::Mask(c) => c,
        _ => 0.0,
    };
    GridMaterialUniforms {
        base_color: Vec4::from_array(base),
        emissive: Vec4::new(emissive[0], emissive[1], emissive[2], cutoff),
        fog_range,
    }
}

fn specialize_common(
    descriptor: &mut RenderPipelineDescriptor,
    key: GridPipelineKey,
) {
    descriptor.primitive.cull_mode = key.cull;
    if let Some(fragment) = &mut descriptor.fragment {
        if key.mask {
            fragment.shader_defs.push("DIRECTOR_MASK".into());
        }
        if key.opaque {
            fragment.shader_defs.push("DIRECTOR_OPAQUE".into());
        }
    }
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
#[bind_group_data(GridPipelineKey)]
pub(crate) struct GridActorMaterial {
    #[uniform(0)]
    pub(crate) uniforms: GridMaterialUniforms,
    #[texture(1)]
    #[sampler(2)]
    pub(crate) base_color_texture: Option<Handle<Image>>,
    #[texture(3)]
    #[sampler(4)]
    pub(crate) emissive_texture: Option<Handle<Image>>,
    pub(crate) alpha_mode: AlphaMode,
    pub(crate) cull_mode: Option<Face>,
}

impl GridActorMaterial {
    pub(crate) fn from_standard(material: &StandardMaterial, fog_range: Vec4) -> Self {
        Self {
            uniforms: uniforms_from_standard(material, fog_range),
            base_color_texture: material.base_color_texture.clone(),
            emissive_texture: material.emissive_texture.clone(),
            alpha_mode: material.alpha_mode,
            cull_mode: material.cull_mode,
        }
    }
}

impl From<&GridActorMaterial> for GridPipelineKey {
    fn from(material: &GridActorMaterial) -> Self {
        Self {
            cull: material.cull_mode,
            mask: matches!(material.alpha_mode, AlphaMode::Mask(_)),
            opaque: matches!(material.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_)),
        }
    }
}

impl Material for GridActorMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(GRID_ACTOR_SHADER.clone())
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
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
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        specialize_common(descriptor, key.bind_group_data);
        Ok(())
    }
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
#[bind_group_data(GridPipelineKey)]
pub(crate) struct GridUnitMaterial {
    #[uniform(0)]
    pub(crate) uniforms: GridMaterialUniforms,
    #[texture(1)]
    #[sampler(2)]
    pub(crate) base_color_texture: Option<Handle<Image>>,
    #[texture(3)]
    #[sampler(4)]
    pub(crate) emissive_texture: Option<Handle<Image>>,
    #[storage(5, read_only)]
    pub(crate) baked_bones: Handle<ShaderStorageBuffer>,
    #[uniform(6)]
    pub(crate) frame_info: UVec4,
    pub(crate) alpha_mode: AlphaMode,
    pub(crate) cull_mode: Option<Face>,
}

impl GridUnitMaterial {
    pub(crate) fn from_standard(
        material: &StandardMaterial,
        fog_range: Vec4,
        baked_bones: Handle<ShaderStorageBuffer>,
        bone_offset: u32,
    ) -> Self {
        Self {
            uniforms: uniforms_from_standard(material, fog_range),
            base_color_texture: material.base_color_texture.clone(),
            emissive_texture: material.emissive_texture.clone(),
            baked_bones,
            frame_info: UVec4::new(bone_offset, 0, 0, 0),
            alpha_mode: material.alpha_mode,
            cull_mode: material.cull_mode,
        }
    }
}

impl From<&GridUnitMaterial> for GridPipelineKey {
    fn from(material: &GridUnitMaterial) -> Self {
        Self {
            cull: material.cull_mode,
            mask: matches!(material.alpha_mode, AlphaMode::Mask(_)),
            opaque: matches!(material.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_)),
        }
    }
}

impl Material for GridUnitMaterial {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Handle(GRID_UNIT_SHADER.clone())
    }

    fn fragment_shader() -> ShaderRef {
        ShaderRef::Handle(GRID_UNIT_SHADER.clone())
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        specialize_common(descriptor, key.bind_group_data);
        // Entities using GridUnitMaterial omit SkinnedMesh and read baked bone matrices
        // from the material storage buffer, so bind group 2 uses the unskinned model layout.
        if descriptor.layout.len() > 2 {
            descriptor.layout[2] = pipeline.mesh_pipeline.mesh_layouts.model_only.clone();
        }
        Ok(())
    }
}
