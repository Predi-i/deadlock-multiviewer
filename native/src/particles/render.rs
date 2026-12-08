use std::collections::HashMap;

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use source2_model::vtex::SpriteSheetSequence;

use super::{
    archive::{
        BlendMode, ChannelMix, OrientationType, RendererDef, TextureInput, VpkParticleArchive,
    },
    material::{ParticleUniforms, S2ParticleMaterial},
    sim::ParticleSimWorld,
};
use crate::{
    TICKS_PER_SECOND,
    director::{self, Director},
    match_state::{particles::ControlPointSample, pickups::PickupVisualKind},
    source2_resource::resource_id,
    spatial::{SCALE, model_rotation, world},
};

const SOUL_ORB_AMBER: u64 = resource_id("particles/generic/spirit_orb_ambient.vpcf");
const SOUL_ORB_SAPPHIRE: u64 = resource_id("particles/generic/spirit_orb_ambient_enemy.vpcf");
const DROPPED_SOUL_AMBER: u64 =
    resource_id("particles/environment/spirit_orb_dropped_ambient.vpcf");
const DROPPED_SOUL_SAPPHIRE: u64 =
    resource_id("particles/environment/spirit_orb_dropped_ambient_enemy.vpcf");

const MAX_MODEL_ENTITIES: usize = 64;
const MAX_NEW_TEXTURES_PER_FRAME: usize = 6;
const MAX_NEW_MODELS_PER_FRAME: usize = 1;

#[derive(Component)]
pub(crate) struct NativeParticleBatch;

#[derive(Component)]
pub(crate) struct NativeParticleModel;

struct CachedTexture {
    handle: Handle<Image>,
    sequences: Vec<SpriteSheetSequence>,
    opaque_alpha: bool,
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
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BatchKey {
    tex0: u32,
    tex1: Option<u32>,
    tex0_mode: u8,
    tex1_mode: u8,
    blend: BlendMode,
    add_self_q: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ModelMatKey {
    tex_id: Option<AssetId<Image>>,
    color_q: [u8; 4],
    blend_kind: u8, // 0=Opaque, 1=Blend, 2=Add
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
        half_w: f32,
        half_h: f32,
        roll: f32,
        uv0_min: [f32; 2],
        uv0_max: [f32; 2],
        uv1_min: [f32; 2],
        uv1_max: [f32; 2],
        color: [f32; 4],
        flip_u: bool,
    ) {
        let base = self.positions.len() as u32;
        let (u0, u1) = if flip_u {
            (uv0_max[0], uv0_min[0])
        } else {
            (uv0_min[0], uv0_max[0])
        };
        let corners = [
            (-1.0f32, -1.0f32, [u0, uv0_max[1]], [uv1_min[0], uv1_max[1]]),
            (1.0, -1.0, [u1, uv0_max[1]], [uv1_max[0], uv1_max[1]]),
            (1.0, 1.0, [u1, uv0_min[1]], [uv1_max[0], uv1_min[1]]),
            (-1.0, 1.0, [u0, uv0_min[1]], [uv1_min[0], uv1_min[1]]),
        ];
        for (cx, cy, uv0, uv1) in corners {
            self.positions.push(center.to_array());
            self.normals.push([cx, cy, roll]);
            self.uv0s.push(uv0);
            self.uv1s.push(uv1);
            self.tangents.push([mode, half_w, half_h, 0.0]);
            self.colors.push(color);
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
        uv0_min: [f32; 2],
        uv0_max: [f32; 2],
        c0: [f32; 4],
        c1: [f32; 4],
        uv1_scale: [f32; 2],
        uv1_off: [f32; 2],
    ) {
        let axis = p1 - p0;
        let len_sq = axis.length_squared();
        if len_sq < 1e-6 {
            return;
        }
        let dir = axis / len_sq.sqrt();
        let base = self.positions.len() as u32;
        let verts = [
            (p0, -1.0f32, w0, uv0_min[0], uv0_min[1], c0),
            (p0, 1.0, w0, uv0_max[0], uv0_min[1], c0),
            (p1, 1.0, w1, uv0_max[0], uv0_max[1], c1),
            (p1, -1.0, w1, uv0_min[0], uv0_max[1], c1),
        ];
        for (pos, side, w, u, v, col) in verts {
            self.positions.push(pos.to_array());
            self.normals.push(dir.to_array());
            self.uv0s.push([u, v]);
            self.uv1s
                .push([u * uv1_scale[0] + uv1_off[0], v * uv1_scale[1] + uv1_off[1]]);
            self.tangents.push([2.0, w, w, side]);
            self.colors.push(col);
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        self.expand_bounds(p0, w0);
        self.expand_bounds(p1, w1);
    }

    fn write_to_mesh(&self, mesh: &mut Mesh) {
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv0s.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uv1s.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangents.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone());
        mesh.insert_indices(Indices::U32(self.indices.clone()));
    }
}

struct BatchSlot {
    entity: Entity,
    mesh: Handle<Mesh>,
    geo: BatchGeometry,
}

#[derive(Resource)]
pub(crate) struct NativeParticleEngine {
    archive: Option<VpkParticleArchive>,
    sim: ParticleSimWorld,
    white_tex: Option<Handle<Image>>,
    tex_index: HashMap<(String, bool), u32>,
    tex_slots: Vec<Option<CachedTexture>>,
    materials: HashMap<BatchKey, Handle<S2ParticleMaterial>>,
    batches: HashMap<BatchKey, BatchSlot>,
    model_meshes: HashMap<String, Option<Vec<CachedModelMeshPart>>>,
    override_mats: HashMap<String, CachedOverrideMat>,
    model_mats: HashMap<ModelMatKey, Handle<StandardMaterial>>,
    model_pool: Vec<Entity>,
    prewarmed: bool,
}

impl Default for NativeParticleEngine {
    fn default() -> Self {
        Self {
            archive: VpkParticleArchive::open_default(),
            sim: ParticleSimWorld::default(),
            white_tex: None,
            tex_index: HashMap::new(),
            tex_slots: Vec::new(),
            materials: HashMap::new(),
            batches: HashMap::new(),
            model_meshes: HashMap::new(),
            override_mats: HashMap::new(),
            model_mats: HashMap::new(),
            model_pool: Vec::new(),
            prewarmed: false,
        }
    }
}

impl NativeParticleEngine {
    pub(crate) fn is_available(&self) -> bool {
        self.archive.is_some()
    }

    /// Precompile and decode all particle systems, textures, and 3D particle models
    /// referenced by the loaded replay during initial warmup to eliminate playback stutters.
    pub(crate) fn prewarm_replay(
        &mut self,
        resources: impl Iterator<Item = u64>,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
    ) -> Vec<AssetId<Image>> {
        if self.prewarmed || self.archive.is_none() {
            return Vec::new();
        }
        self.prewarmed = true;
        let mut unique: std::collections::HashSet<u64> = resources.collect();
        unique.extend([
            SOUL_ORB_AMBER,
            SOUL_ORB_SAPPHIRE,
            DROPPED_SOUL_AMBER,
            DROPPED_SOUL_SAPPHIRE,
        ]);

        let mut tex_queue: Vec<(String, bool)> = Vec::new();
        let mut model_queue: Vec<String> = Vec::new();
        let mut override_queue: Vec<String> = Vec::new();

        if let Some(archive) = self.archive.as_mut() {
            for id in unique {
                let Some(root) = archive.system_by_id(id) else {
                    continue;
                };
                let mut stack = vec![root];
                while let Some(sys) = stack.pop() {
                    for rend in &sys.renderers {
                        match rend {
                            RendererDef::Sprites { textures, .. } => {
                                for t in textures.iter().filter(|t| !t.is_uv_distortion).take(2) {
                                    tex_queue.push((t.path.clone(), false));
                                }
                            }
                            RendererDef::Ropes { textures, .. }
                            | RendererDef::Trails { textures, .. } => {
                                for t in textures.iter().filter(|t| !t.is_uv_distortion).take(2) {
                                    tex_queue.push((t.path.clone(), true));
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

        let mut unlimited = usize::MAX;
        for (path, repeat) in tex_queue {
            let _ = self.ensure_texture(&path, repeat, images, &mut unlimited);
        }
        for path in model_queue {
            let _ = self.ensure_model_meshes(&path, meshes, images, &mut unlimited);
        }
        for path in override_queue {
            let _ = self.get_override_mat(&path, images, &mut unlimited);
        }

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
            RenderAssetUsages::default(),
        );
        let h = images.add(img);
        self.white_tex = Some(h.clone());
        h
    }

    fn lookup_tex_id(&self, path: &str, repeat_v: bool) -> Option<u32> {
        // Fast path lookup without allocating if we check existing entries
        self.tex_index.get(&(path.to_owned(), repeat_v)).copied()
    }

    fn ensure_texture(
        &mut self,
        path: &str,
        repeat_v: bool,
        images: &mut Assets<Image>,
        budget: &mut usize,
    ) -> Option<u32> {
        let key = (path.to_owned(), repeat_v);
        if let Some(&id) = self.tex_index.get(&key) {
            return Some(id);
        }
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let loaded = self.archive.as_ref().and_then(|arch| {
            let decoded = arch.decode_texture(path).ok()?;
            let mut img = Image::new(
                Extent3d {
                    width: decoded.width,
                    height: decoded.height,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                decoded.rgba,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: if repeat_v {
                    ImageAddressMode::Repeat
                } else {
                    ImageAddressMode::ClampToEdge
                },
                address_mode_v: if repeat_v {
                    ImageAddressMode::Repeat
                } else {
                    ImageAddressMode::ClampToEdge
                },
                ..ImageSamplerDescriptor::linear()
            });
            let handle = images.add(img);
            Some(CachedTexture {
                handle,
                sequences: decoded.sequences,
                opaque_alpha: decoded.opaque_alpha,
            })
        });
        let id = self.tex_slots.len() as u32;
        self.tex_slots.push(loaded);
        self.tex_index.insert(key, id);
        Some(id)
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
        let render_model = self.archive.as_ref()?.decode_model(path).ok()?;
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
                .map(|c| [c[0], c[1], c[2]])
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
                RenderAssetUsages::default(),
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
            mesh.insert_indices(Indices::U32(prim.indices.clone()));

            let base_tex = mat_info
                .and_then(|m| m.base_color_png.as_deref())
                .and_then(|png| {
                    Image::from_buffer(
                        png,
                        bevy::image::ImageType::Extension("png"),
                        bevy::image::CompressedImageFormats::NONE,
                        true,
                        ImageSampler::default(),
                        RenderAssetUsages::default(),
                    )
                    .ok()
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
            let (tex_path, color, additive) = self
                .archive
                .as_ref()
                .map(|a| a.material_color_and_additive(vmat_path))
                .unwrap_or((None, None, false));
            let tex = tex_path
                .as_deref()
                .and_then(|p| self.ensure_texture(p, true, images, tex_budget))
                .and_then(|id| self.tex_slots.get(id as usize).and_then(|o| o.as_ref()))
                .map(|c| c.handle.clone());
            self.override_mats.insert(
                vmat_path.to_owned(),
                CachedOverrideMat {
                    tex,
                    color,
                    additive,
                },
            );
        }
        &self.override_mats[vmat_path]
    }
}

pub(crate) fn register_renderer(app: &mut App) {
    app.init_resource::<NativeParticleEngine>();
    app.add_systems(Update, update_native_particles.after(director::read_feed));
}

struct PendingModelDraw {
    model_path: String,
    override_mat: Option<String>,
    tint: [u8; 4],
    transform: Transform,
}

#[allow(clippy::too_many_arguments)]
fn update_native_particles(
    mut commands: Commands,
    director: Res<Director>,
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
    if !engine.is_available() {
        return;
    }

    let focus = director.focus;
    let clock_sec = director.timeline.clock / TICKS_PER_SECOND;
    let dt = engine.sim.begin_frame(clock_sec);
    let mut pending_models: Vec<PendingModelDraw> = Vec::new();

    {
        let engine_ref = &mut *engine;
        let Some(archive) = engine_ref.archive.as_mut() else {
            return;
        };
        let sim = &mut engine_ref.sim;

        // 1. Networked CUserMsg_ParticleManager instances
        for inst in &director.timeline.native_particles {
            let age_sec =
                ((director.timeline.clock - f64::from(inst.start_tick)) / TICKS_PER_SECOND) as f32;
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

        // 2. Soul Orbs (CItemXP and AssignedSoulOrb) -> real Deadlock spirit_orb_ambient*.vpcf
        for pickup in &director.timeline.pickups {
            let (resource, scale_override) = match pickup.kind {
                PickupVisualKind::SoulOrb { radius_scale } => (
                    if pickup.team == 3 {
                        SOUL_ORB_SAPPHIRE
                    } else {
                        SOUL_ORB_AMBER
                    },
                    radius_scale,
                ),
                PickupVisualKind::AssignedSoulOrb => (
                    if pickup.team == 3 {
                        DROPPED_SOUL_SAPPHIRE
                    } else {
                        DROPPED_SOUL_AMBER
                    },
                    1.0,
                ),
                _ => continue,
            };
            let id = 0x8000_0000_0000_0000u64
                | ((pickup.entity_index as u32 as u64) << 32)
                | u64::from(pickup.serial);
            let cp0 = [ControlPointSample {
                index: 0,
                position: pickup.position,
                orientation: [0.0, 0.0, 0.0, 1.0],
            }];
            sim.sync_instance(
                id,
                resource,
                0.25,
                false,
                true,
                None,
                scale_override,
                &cp0,
                archive,
                focus,
            );
        }

        // 3. Projectiles (CCitadelProjectile — including Dynamo's Kinetic Pulse wave!)
        for (sample, bevy_pos, bevy_rot) in director.timeline.projectile_poses() {
            if let Some(particle_id) = sample.appearance.particle {
                let id = 0x4000_0000_0000_0000u64
                    | ((sample.entity_index as u32 as u64) << 32)
                    | u64::from(sample.serial);
                let src_pos = [
                    bevy_pos.x / SCALE,
                    -bevy_pos.z / SCALE,
                    bevy_pos.y / SCALE,
                ];
                let src_quat = sample
                    .rotation
                    .map(|angles| {
                        let q = Quat::from_euler(
                            EulerRot::ZYX,
                            angles[1].to_radians(),
                            angles[0].to_radians(),
                            angles[2].to_radians(),
                        );
                        [q.x, q.y, q.z, q.w]
                    })
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let cp0 = [ControlPointSample {
                    index: 0,
                    position: src_pos,
                    orientation: src_quat,
                }];
                let age_sec = ((director.timeline.clock - f64::from(sample.visible_since))
                    / TICKS_PER_SECOND) as f32;
                sim.sync_instance(
                    id,
                    particle_id,
                    age_sec,
                    false,
                    true,
                    None,
                    sample.scale.unwrap_or(1.0),
                    &cp0,
                    archive,
                    focus,
                );
            } else if let Some(model_id) = sample.appearance.model
                && let Some(model_path) = archive.model_path_for_id(model_id)
            {
                pending_models.push(PendingModelDraw {
                    model_path: model_path.to_owned(),
                    override_mat: None,
                    tint: [255, 255, 255, 255],
                    // RenderModel vertices from source2-model are in Source 2 inches, so scale by SCALE directly.
                    transform: Transform::from_translation(bevy_pos)
                        .with_rotation(bevy_rot)
                        .with_scale(Vec3::splat(SCALE * sample.scale.unwrap_or(1.0))),
                });
            }
        }

        sim.step_all(dt, focus);
    }

    // Reset all batch geometries
    for slot in engine.batches.values_mut() {
        slot.geo.reset();
    }

    // Ensure textures with a strict per-frame decode budget (prevents stutters on live matches)
    let mut tex_budget = MAX_NEW_TEXTURES_PER_FRAME;
    let mut missing_textures: Vec<(String, bool)> = Vec::new();
    for inst in engine.sim.instances.values() {
        if !inst.visible {
            continue;
        }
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
                    RendererDef::Models { .. } => continue,
                };
                for t in textures.iter().filter(|t| !t.is_uv_distortion).take(2) {
                    if engine.lookup_tex_id(&t.path, repeat).is_none() {
                        missing_textures.push((t.path.clone(), repeat));
                    }
                }
            }
        }
    }
    for (path, repeat) in missing_textures {
        if tex_budget == 0 {
            break;
        }
        let _ = engine.ensure_texture(&path, repeat, &mut images, &mut tex_budget);
    }

    let white_tex = engine.white_texture(&mut images);
    let mut sprite_draws: Vec<(BatchKey, SpriteDraw)> = Vec::new();
    let mut ribbon_draws: Vec<(BatchKey, RibbonDraw)> = Vec::new();

    for inst in engine.sim.instances.values() {
        if !inst.visible {
            continue;
        }
        let inst_scale = inst.scale_override;
        let inst_tint = inst.tint;
        for sub in &inst.subsystems {
            if sub.particles.is_empty() {
                continue;
            }
            for rend in &sub.def.renderers {
                match rend {
                    RendererDef::Sprites {
                        textures,
                        blend_mode,
                        overbright,
                        add_self,
                        orientation,
                        animation_rate,
                        animate_in_fps,
                        radius_scale,
                        alpha_scale,
                        color_blend,
                        max_size,
                    } => {
                        let active: Vec<&TextureInput> = textures
                            .iter()
                            .filter(|t| !t.is_uv_distortion)
                            .take(2)
                            .collect();
                        let Some(t0) = active.first() else { continue };
                        let Some(id0) = engine.lookup_tex_id(&t0.path, false) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let t1 = active.get(1).copied();
                        let id1 = t1.and_then(|t| engine.lookup_tex_id(&t.path, false));
                        let cached1 = id1.and_then(|i| engine.tex_slots[i as usize].as_ref());
                        let tex0_mode =
                            resolve_tex0_mode(t0.channels, cached0.opaque_alpha, *blend_mode);
                        let tex1_mode = match (t1, cached1) {
                            (Some(ti), Some(c1)) => resolve_tex1_mode(ti.channels, c1.opaque_alpha),
                            _ => 0,
                        };
                        let key = BatchKey {
                            tex0: id0,
                            tex1: cached1.and(id1),
                            tex0_mode,
                            tex1_mode,
                            blend: *blend_mode,
                            add_self_q: (*add_self * 10.0).round().clamp(0.0, 10.0) as u8,
                        };
                        let mode_f = match orientation {
                            OrientationType::CameraFacing | OrientationType::ParticleNormal => 0.0,
                            OrientationType::WorldZAligned => 1.0,
                            OrientationType::ScreenZAligned => 3.0,
                        };
                        let uv1_scale = t1.map_or([1.0, 1.0], |t| t.uv_scale);
                        let uv1_off = t1.map_or([0.0, 0.0], |t| t.uv_offset);

                        for p in &sub.particles {
                            let alpha = (p.alpha * p.alpha2 * *alpha_scale).clamp(0.0, 1.0);
                            if alpha < 0.005 {
                                continue;
                            }
                            let rad = (p.radius * *radius_scale * inst_scale).min(200.0) * SCALE;
                            if rad < 0.002 {
                                continue;
                            }
                            let _ = max_size;
                            let (uv0_min, uv0_max) = sample_sheet_uv(
                                &cached0.sequences,
                                p.sequence,
                                p.age,
                                p.age_norm(),
                                *animation_rate,
                                *animate_in_fps,
                            );
                            let (uv1_min, uv1_max) = if let Some(c1) = cached1
                                && !c1.sequences.is_empty()
                            {
                                sample_sheet_uv(
                                    &c1.sequences,
                                    p.sequence,
                                    p.age,
                                    p.age_norm(),
                                    *animation_rate,
                                    *animate_in_fps,
                                )
                            } else {
                                (
                                    uv1_off,
                                    [uv1_off[0] + uv1_scale[0], uv1_off[1] + uv1_scale[1]],
                                )
                            };
                            let col = p.color * *color_blend * inst_tint;
                            let lin = Color::srgb(col.x, col.y, col.z).to_linear();
                            let ob = overbright.clamp(0.5, 1.65);
                            sprite_draws.push((
                                key,
                                SpriteDraw {
                                    center: world(p.pos.to_array()),
                                    mode: mode_f,
                                    half_w: rad,
                                    half_h: rad,
                                    roll: p.rotation,
                                    uv0_min,
                                    uv0_max,
                                    uv1_min,
                                    uv1_max,
                                    color: [
                                        lin.red * ob,
                                        lin.green * ob,
                                        lin.blue * ob,
                                        alpha,
                                    ],
                                    flip_u: p.yaw_flip,
                                },
                            ));
                        }
                    }
                    RendererDef::Ropes {
                        textures,
                        blend_mode,
                        overbright,
                        add_self,
                        radius_scale,
                        alpha_scale,
                        color_blend,
                        texture_v_world_size,
                        texture_v_scroll_rate,
                        ..
                    } => {
                        if sub.particles.len() < 2 {
                            continue;
                        }
                        let active: Vec<&TextureInput> = textures
                            .iter()
                            .filter(|t| !t.is_uv_distortion)
                            .take(2)
                            .collect();
                        let Some(t0) = active.first() else { continue };
                        let Some(id0) = engine.lookup_tex_id(&t0.path, true) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let t1 = active.get(1).copied();
                        let id1 = t1.and_then(|t| engine.lookup_tex_id(&t.path, true));
                        let cached1 = id1.and_then(|i| engine.tex_slots[i as usize].as_ref());
                        let tex0_mode =
                            resolve_tex0_mode(t0.channels, cached0.opaque_alpha, *blend_mode);
                        let tex1_mode = match (t1, cached1) {
                            (Some(ti), Some(c1)) => resolve_tex1_mode(ti.channels, c1.opaque_alpha),
                            _ => 0,
                        };
                        let key = BatchKey {
                            tex0: id0,
                            tex1: cached1.and(id1),
                            tex0_mode,
                            tex1_mode,
                            blend: *blend_mode,
                            add_self_q: (*add_self * 10.0).round().clamp(0.0, 10.0) as u8,
                        };
                        let uv1_scale = t1.map_or([1.0, 1.0], |t| t.uv_scale);
                        let uv1_off = t1.map_or([0.0, 0.0], |t| t.uv_offset);
                        let world_v = (*texture_v_world_size * SCALE).max(0.05);
                        let scroll = sub.age * *texture_v_scroll_rate;
                        let mut dist_acc = 0.0f32;
                        for w in sub.particles.windows(2) {
                            let p0 = world(w[0].pos.to_array());
                            let p1 = world(w[1].pos.to_array());
                            let seg_len = p0.distance(p1);
                            if seg_len < 1e-4 {
                                continue;
                            }
                            let v0 = dist_acc / world_v + scroll;
                            dist_acc += seg_len;
                            let v1 = dist_acc / world_v + scroll;
                            let c0 = particle_linear_rgba(
                                &w[0],
                                *color_blend,
                                inst_tint,
                                *overbright,
                                *alpha_scale,
                            );
                            let c1 = particle_linear_rgba(
                                &w[1],
                                *color_blend,
                                inst_tint,
                                *overbright,
                                *alpha_scale,
                            );
                            ribbon_draws.push((
                                key,
                                RibbonDraw {
                                    p0,
                                    p1,
                                    w0: (w[0].radius * *radius_scale * inst_scale).min(90.0) * SCALE,
                                    w1: (w[1].radius * *radius_scale * inst_scale).min(90.0) * SCALE,
                                    uv0_min: [0.0, v0],
                                    uv0_max: [1.0, v1],
                                    c0,
                                    c1,
                                    uv1_scale,
                                    uv1_off,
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
                        animate_in_fps,
                        radius_scale,
                        alpha_scale,
                        color_blend,
                        max_length,
                        min_length,
                        length_fade_in,
                    } => {
                        let active: Vec<&TextureInput> = textures
                            .iter()
                            .filter(|t| !t.is_uv_distortion)
                            .take(2)
                            .collect();
                        let Some(t0) = active.first() else { continue };
                        let Some(id0) = engine.lookup_tex_id(&t0.path, true) else {
                            continue;
                        };
                        let Some(cached0) = engine.tex_slots[id0 as usize].as_ref() else {
                            continue;
                        };
                        let t1 = active.get(1).copied();
                        let id1 = t1.and_then(|t| engine.lookup_tex_id(&t.path, true));
                        let cached1 = id1.and_then(|i| engine.tex_slots[i as usize].as_ref());
                        let tex0_mode =
                            resolve_tex0_mode(t0.channels, cached0.opaque_alpha, *blend_mode);
                        let tex1_mode = match (t1, cached1) {
                            (Some(ti), Some(c1)) => resolve_tex1_mode(ti.channels, c1.opaque_alpha),
                            _ => 0,
                        };
                        let key = BatchKey {
                            tex0: id0,
                            tex1: cached1.and(id1),
                            tex0_mode,
                            tex1_mode,
                            blend: *blend_mode,
                            add_self_q: (*add_self * 10.0).round().clamp(0.0, 10.0) as u8,
                        };
                        let uv1_scale = t1.map_or([1.0, 1.0], |t| t.uv_scale);
                        let uv1_off = t1.map_or([0.0, 0.0], |t| t.uv_offset);
                        for p in &sub.particles {
                            let alpha = (p.alpha * p.alpha2 * *alpha_scale).clamp(0.0, 1.0);
                            if alpha < 0.005 {
                                continue;
                            }
                            let vel_len = p.vel.length();
                            let dir = if vel_len > 1e-3 {
                                p.vel / vel_len
                            } else {
                                let delta = p.pos - p.prev_pos;
                                if delta.length_squared() > 1e-4 {
                                    delta.normalize()
                                } else {
                                    // Stationary trail particle with no velocity: skip instead of
                                    // drawing an artificial vertical rectangle along +Z.
                                    continue;
                                }
                            };
                            let fade = if *length_fade_in > 1e-4 {
                                (p.age / *length_fade_in).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };
                            let clamped_max = max_length.min(350.0);
                            let clamped_min = min_length.min(clamped_max);
                            let trail_len =
                                (vel_len * p.trail_length * fade).clamp(clamped_min, clamped_max);
                            if trail_len < 0.5 {
                                continue;
                            }
                            let head = world(p.pos.to_array());
                            let tail = world((p.pos - dir * trail_len).to_array());
                            let w = (p.radius * *radius_scale * inst_scale).min(90.0) * SCALE;
                            if w < 0.002 {
                                continue;
                            }
                            let (uv0_min, uv0_max) = sample_sheet_uv(
                                &cached0.sequences,
                                p.sequence,
                                p.age,
                                p.age_norm(),
                                *animation_rate,
                                *animate_in_fps,
                            );
                            let c_head = particle_linear_rgba(
                                p,
                                *color_blend,
                                inst_tint,
                                *overbright,
                                *alpha_scale,
                            );
                            let c_tail = [c_head[0], c_head[1], c_head[2], 0.0];
                            ribbon_draws.push((
                                key,
                                RibbonDraw {
                                    p0: head,
                                    p1: tail,
                                    w0: w,
                                    w1: w * 0.5,
                                    uv0_min,
                                    uv0_max,
                                    c0: c_head,
                                    c1: c_tail,
                                    uv1_scale,
                                    uv1_off,
                                },
                            ));
                        }
                    }
                    RendererDef::Models {
                        models,
                        scale_multiplier,
                        color_blend,
                        alpha_scale,
                        override_material,
                    } => {
                        let Some(model_path) = models.first() else { continue };
                        for p in &sub.particles {
                            if pending_models.len() >= MAX_MODEL_ENTITIES {
                                break;
                            }
                            let alpha = (p.alpha * p.alpha2 * *alpha_scale).clamp(0.0, 1.0);
                            if alpha < 0.04 {
                                continue;
                            }
                            let c = (p.color * *color_blend * inst_tint).clamp(Vec3::ZERO, Vec3::ONE);
                            // Skip purely black untextured FX shells (usually depth/shadow/refract proxies).
                            if c.x + c.y + c.z < 0.04 {
                                continue;
                            }
                            // RenderModel vertices are in Source 2 inches; multiply by SCALE (0.01) directly.
                            let s = (p.radius * *scale_multiplier * inst_scale * SCALE)
                                .clamp(0.002, 0.6);
                            let rot = if p.rotation_3d.length_squared() > 1e-4 {
                                model_rotation(p.rotation_3d.to_array())
                            } else {
                                Quat::from_rotation_y(p.rotation)
                            };
                            let tint = [
                                (c.x * 255.0).round() as u8,
                                (c.y * 255.0).round() as u8,
                                (c.z * 255.0).round() as u8,
                                (alpha * 255.0).round() as u8,
                            ];
                            pending_models.push(PendingModelDraw {
                                model_path: model_path.clone(),
                                override_mat: override_material.clone(),
                                tint,
                                transform: Transform::from_translation(world(p.pos.to_array()))
                                    .with_rotation(rot)
                                    .with_scale(Vec3::splat(s)),
                            });
                        }
                    }
                }
            }
        }
    }

    let ensure_slot = |key: BatchKey,
                       engine: &mut NativeParticleEngine,
                       commands: &mut Commands,
                       meshes: &mut Assets<Mesh>,
                       materials: &mut Assets<S2ParticleMaterial>| {
        if !engine.batches.contains_key(&key) {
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
            engine.batches.insert(
                key,
                BatchSlot {
                    entity,
                    mesh,
                    geo: BatchGeometry::default(),
                },
            );
        }
    };

    for (key, draw) in sprite_draws {
        ensure_slot(key, &mut engine, &mut commands, &mut meshes, &mut materials);
        if let Some(slot) = engine.batches.get_mut(&key) {
            slot.geo.push_quad(
                draw.center,
                draw.mode,
                draw.half_w,
                draw.half_h,
                draw.roll,
                draw.uv0_min,
                draw.uv0_max,
                draw.uv1_min,
                draw.uv1_max,
                draw.color,
                draw.flip_u,
            );
        }
    }

    for (key, draw) in ribbon_draws {
        ensure_slot(key, &mut engine, &mut commands, &mut meshes, &mut materials);
        if let Some(slot) = engine.batches.get_mut(&key) {
            slot.geo.push_ribbon_segment(
                draw.p0,
                draw.p1,
                draw.w0,
                draw.w1,
                draw.uv0_min,
                draw.uv0_max,
                draw.c0,
                draw.c1,
                draw.uv1_scale,
                draw.uv1_off,
            );
        }
    }

    // Flush batch meshes via direct Query mutation (zero commands.insert per frame!)
    for slot in engine.batches.values() {
        if slot.geo.indices.is_empty() {
            if let Ok((mut vis, _)) = batch_query.get_mut(slot.entity) {
                vis.set_if_neq(Visibility::Hidden);
            }
        } else if let Some(mesh) = meshes.get_mut(&slot.mesh) {
            slot.geo.write_to_mesh(mesh);
            if let Ok((mut vis, mut aabb)) = batch_query.get_mut(slot.entity) {
                vis.set_if_neq(Visibility::Visible);
                *aabb = Aabb::from_min_max(slot.geo.min, slot.geo.max);
            }
        }
    }

    // Render 3D model particles with per-path mesh cache & separate material cache (zero VPK re-opens!)
    let mut model_budget = MAX_NEW_MODELS_PER_FRAME;
    let mut used_models = 0usize;
    for draw in pending_models {
        if used_models >= MAX_MODEL_ENTITIES {
            break;
        }
        if !engine.ensure_model_meshes(&draw.model_path, &mut meshes, &mut images, &mut model_budget) {
            continue;
        }
        let ov_info = draw.override_mat.as_deref().map(|m| {
            let ov = engine.get_override_mat(m, &mut images, &mut tex_budget);
            (ov.tex.clone(), ov.color, ov.additive)
        });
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
            let (tex, color_rgb, alpha, blend_kind) = match &ov_info {
                Some((ov_tex, ov_col, ov_add)) => {
                    let c = ov_col.unwrap_or(Vec3::ONE);
                    let bk = if *ov_add { 2 } else { 1 };
                    let a_mul = if *ov_add { 0.85 } else { 0.55 };
                    (
                        ov_tex.clone().or(base_tex),
                        [c.x * tint_lin.red, c.y * tint_lin.green, c.z * tint_lin.blue],
                        (tint_a * a_mul).clamp(0.05, 1.0),
                        bk,
                    )
                }
                None => {
                    let has_tex = base_tex.is_some();
                    let a = if has_tex {
                        (bcf[3] * tint_a).clamp(0.05, 1.0)
                    } else {
                        (bcf[3] * tint_a * 0.45).clamp(0.05, 0.45)
                    };
                    let bk = if !has_tex || is_blend || a < 0.98 { 1 } else { 0 };
                    (
                        base_tex,
                        [
                            bcf[0] * tint_lin.red,
                            bcf[1] * tint_lin.green,
                            bcf[2] * tint_lin.blue,
                        ],
                        a,
                        bk,
                    )
                }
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
            };
            let mat_h = engine
                .model_mats
                .entry(mat_key)
                .or_insert_with(|| {
                    let alpha_mode = match blend_kind {
                        2 => AlphaMode::Add,
                        1 => AlphaMode::Blend,
                        _ => is_mask.map_or(AlphaMode::Opaque, AlphaMode::Mask),
                    };
                    std_mats.add(StandardMaterial {
                        base_color: Color::linear_rgba(color_rgb[0], color_rgb[1], color_rgb[2], alpha),
                        base_color_texture: tex,
                        alpha_mode,
                        unlit: true,
                        cull_mode: None,
                        ..default()
                    })
                })
                .clone();

            if let Some(&entity) = engine.model_pool.get(used_models) {
                if let Ok((mut tf, mut vis, mut m3d, mut mat3d)) = model_query.get_mut(entity) {
                    tf.set_if_neq(draw.transform);
                    vis.set_if_neq(Visibility::Visible);
                    m3d.set_if_neq(Mesh3d(mesh_h));
                    mat3d.set_if_neq(MeshMaterial3d(mat_h));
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
            }
            used_models += 1;
        }
    }
    for &entity in engine.model_pool.iter().skip(used_models) {
        if let Ok((_, mut vis, _, _)) = model_query.get_mut(entity) {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
}

struct SpriteDraw {
    center: Vec3,
    mode: f32,
    half_w: f32,
    half_h: f32,
    roll: f32,
    uv0_min: [f32; 2],
    uv0_max: [f32; 2],
    uv1_min: [f32; 2],
    uv1_max: [f32; 2],
    color: [f32; 4],
    flip_u: bool,
}

struct RibbonDraw {
    p0: Vec3,
    p1: Vec3,
    w0: f32,
    w1: f32,
    uv0_min: [f32; 2],
    uv0_max: [f32; 2],
    c0: [f32; 4],
    c1: [f32; 4],
    uv1_scale: [f32; 2],
    uv1_off: [f32; 2],
}

fn resolve_tex0_mode(ch: ChannelMix, opaque_alpha: bool, _blend: BlendMode) -> u8 {
    match ch {
        ChannelMix::Rgb => 4,
        ChannelMix::Alpha => 2,
        ChannelMix::RedAsAlpha => 3,
        ChannelMix::BlueAsAlpha => 5,
        ChannelMix::GreenAsAlpha => 6,
        ChannelMix::RgbAlpha => 4,
        ChannelMix::Rgba => {
            // Luminance-key any constant-alpha particle sprite (all-255 or all-0 alpha)
            // so black/dim corners never render as visible squares or vanish.
            if opaque_alpha { 4 } else { 0 }
        }
    }
}

fn resolve_tex1_mode(ch: ChannelMix, opaque_alpha: bool) -> u8 {
    match ch {
        ChannelMix::Alpha => 2,
        ChannelMix::RedAsAlpha => 3,
        ChannelMix::BlueAsAlpha => 5,
        ChannelMix::GreenAsAlpha => 6,
        ChannelMix::RgbAlpha => 4,
        ChannelMix::Rgba | ChannelMix::Rgb => {
            if opaque_alpha { 4 } else { 1 }
        }
    }
}

fn sample_sheet_uv(
    sequences: &[SpriteSheetSequence],
    sequence: u32,
    age: f32,
    age_norm: f32,
    animation_rate: f32,
    animate_in_fps: bool,
) -> ([f32; 2], [f32; 2]) {
    if sequences.is_empty() {
        return ([0.0, 0.0], [1.0, 1.0]);
    }
    let seq = &sequences[(sequence as usize) % sequences.len()];
    if seq.frames.is_empty() {
        return ([0.0, 0.0], [1.0, 1.0]);
    }
    let frame_idx = if seq.frames.len() == 1 {
        0
    } else if animate_in_fps {
        ((age * animation_rate.max(0.0)) as usize) % seq.frames.len()
    } else {
        let t = (age_norm * animation_rate.max(0.01)).fract();
        ((t * seq.frames.len() as f32) as usize).min(seq.frames.len() - 1)
    };
    let f = &seq.frames[frame_idx];
    (f.cropped_min, f.cropped_max)
}

fn particle_linear_rgba(
    p: &super::sim::SimParticle,
    color_blend: Vec3,
    inst_tint: Vec3,
    overbright: f32,
    alpha_scale: f32,
) -> [f32; 4] {
    let c = p.color * color_blend * inst_tint;
    let lin = Color::srgb(c.x, c.y, c.z).to_linear();
    let ob = overbright.clamp(0.5, 1.65);
    [
        lin.red * ob,
        lin.green * ob,
        lin.blue * ob,
        (p.alpha * p.alpha2 * alpha_scale).clamp(0.0, 1.0),
    ]
}
