use bevy::{
    asset::{Asset, load_internal_asset, uuid_handle},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey, MeshPipelineKey},
    prelude::*,
    render::{
        render_resource::{
            AsBindGroup, Face, RenderPipelineDescriptor, ShaderType,
            SpecializedMeshPipelineError,
        },
        storage::ShaderStorageBuffer,
    },
    shader::{Shader, ShaderDefVal, ShaderRef},
};

const GRID_ACTOR_SHADER: Handle<Shader> = uuid_handle!("8c1e7130-4f7c-414b-9e87-9f9df8e80101");
const GRID_UNIT_SHADER: Handle<Shader> = uuid_handle!("8c1e7130-4f7c-414b-9e87-9f9df8e80102");

pub(crate) struct GridMaterialPlugin {
    pub(crate) enable_pbr: bool,
}

impl Plugin for GridMaterialPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GRID_ACTOR_SHADER,
            "grid_actor.wgsl",
            Shader::from_wgsl
        );
        load_internal_asset!(app, GRID_UNIT_SHADER, "grid_unit.wgsl", Shader::from_wgsl);
        // GridAtlas reads `Assets<GridActorMaterial>` and `Assets<GridUnitMaterial>` directly from
        // the Main World. Only Focus mode needs Bevy's PBR `MaterialPlugin<GridActorMaterial>`
        // pipeline and per-material GPU uniform buffers.
        if self.enable_pbr {
            app.add_plugins(MaterialPlugin::<GridActorMaterial>::default());
        } else {
            app.init_asset::<GridActorMaterial>();
        }
        app.init_asset::<GridUnitMaterial>();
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

// The HDR view composites lights, transparent draws and Bloom before Bevy
// applies ACES. Only a direct LDR target needs the per-material filmic curve.
// The Grid atlas has its own post-process and does not use this pipeline.
pub(crate) fn specialize_view_color(key: MeshPipelineKey, defs: &mut Vec<ShaderDefVal>) {
    if key.contains(MeshPipelineKey::HDR) {
        defs.push("DIRECTOR_LINEAR_HDR".into());
    }
}

fn specialize_common(
    descriptor: &mut RenderPipelineDescriptor,
    key: GridPipelineKey,
    mesh_key: MeshPipelineKey,
) {
    descriptor.primitive.cull_mode = key.cull;
    if let Some(fragment) = &mut descriptor.fragment {
        specialize_view_color(mesh_key, &mut fragment.shader_defs);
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
        specialize_common(descriptor, key.bind_group_data, key.mesh_key);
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
        specialize_common(descriptor, key.bind_group_data, key.mesh_key);
        // Entities using GridUnitMaterial omit SkinnedMesh and read baked bone matrices
        // from the material storage buffer, so bind group 2 uses the unskinned model layout.
        if descriptor.layout.len() > 2 {
            descriptor.layout[2] = pipeline.mesh_pipeline.mesh_layouts.model_only.clone();
        }
        Ok(())
    }
}

// Exercise the actual preprocessed conversion in each shader without a GPU.
// A linear identity has just its input argument in Naga's expression arena:
// no filmic curve, clamping, or premature conversion before alpha blending.
#[test]
fn hdr_targets_keep_scene_radiance_until_postprocessing() {
    use bevy::{
        asset::AssetId,
        render::render_resource::{DownlevelFlags, WgpuFeatures},
        shader::{ShaderCache, ShaderCacheSource},
    };
    for (name, src) in [
        ("midtown_clusters", include_str!("midtown_clusters.wgsl")),
        ("grid_actor", include_str!("grid_actor.wgsl")),
        ("grid_unit", include_str!("grid_unit.wgsl")),
    ] {
        let start = src.find("fn hable_partial").unwrap();
        let (curve, fragment) = src[start..].split_once("@fragment").unwrap();
        assert!(fragment.contains("scene_to_target(mix(linear, sky, fog))"));
        let probe = format!(
            "{curve}\n@fragment fn fs(@location(0) x: vec3<f32>) -> @location(0) vec4<f32> {{
                return vec4<f32>(scene_to_target(x), 1.0);
            }}"
        );
        let mut cache = ShaderCache::new(
            WgpuFeatures::empty(),
            DownlevelFlags::empty(),
            |_: &(), source, _| {
                let ShaderCacheSource::Naga(module) = source else {
                    panic!("expected Bevy's WGSL module");
                };
                let (_, convert) = module
                    .functions
                    .iter()
                    .find(|(_, f)| f.name.as_deref() == Some("scene_to_target"))
                    .unwrap();
                assert_eq!(convert.arguments.len(), 1);
                Ok(convert.expressions.len())
            },
        );
        let id = AssetId::default();
        cache.set_shader(id, Shader::from_wgsl(probe, format!("{name}_probe.wgsl")));
        for hdr in [false, true] {
            let mut defs = Vec::new();
            specialize_view_color(MeshPipelineKey::from_hdr(hdr), &mut defs);
            let operations = cache.get(&(), 0, id, &defs).unwrap();
            assert_eq!(*operations == 1, hdr, "{name}, HDR={hdr}");
        }
    }
}
