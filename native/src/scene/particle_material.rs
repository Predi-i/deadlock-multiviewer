use bevy::{
    asset::{load_internal_asset, uuid_handle},
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::{Shader, ShaderRef},
};

const VERTEX: Handle<Shader> = uuid_handle!("539aa2f0-697e-49c5-b252-a90a77da2757");

pub(crate) type ParticleMaterial = ExtendedMaterial<StandardMaterial, ParticleCard>;

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub(crate) struct ParticleCard {
    #[uniform(100)]
    pub(super) params: Vec4,
}

impl MaterialExtension for ParticleCard {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Handle(VERTEX.clone())
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
}

pub(super) fn register(app: &mut App) {
    load_internal_asset!(app, VERTEX, "particle_card.wgsl", Shader::from_wgsl);
    app.add_plugins(MaterialPlugin::<ParticleMaterial>::default());
}
