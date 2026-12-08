use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use anyhow::{Context as _, Result, anyhow};
use bevy::math::Vec3;
use source2_model::{
    RenderModel,
    kv3::{KvValue, parse as decode_kv3},
    resource::Resource as S2Resource,
    vpk_extract::VpkArchive,
    vtex::{SpriteSheetSequence, VtexHeader},
};

use super::expr::{FloatExpr, SetMethod, VecExpr, kv_color_rgb, kv_f32, kv_vec3};
use crate::source2_resource::resource_id;

pub(crate) const MAX_SIM_PARTICLES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BlendMode {
    Alpha,
    Add,
    HalfBlendAdd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ChannelMix {
    Rgba,
    Rgb,
    Alpha,
    RedAsAlpha,
    GreenAsAlpha,
    BlueAsAlpha,
    RgbAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OrientationType {
    CameraFacing,
    WorldZAligned,
    ParticleNormal,
    ScreenZAligned,
}

#[derive(Clone, Debug)]
pub(crate) struct TextureInput {
    pub(crate) path: String,
    pub(crate) channels: ChannelMix,
    pub(crate) blend: f32,
    pub(crate) uv_scale: [f32; 2],
    pub(crate) uv_offset: [f32; 2],
    pub(crate) is_uv_distortion: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum EmitterDef {
    Instantaneous {
        count: FloatExpr,
        start_time: FloatExpr,
    },
    Continuous {
        rate: FloatExpr,
        duration: FloatExpr,
        start_time: FloatExpr,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum InitDef {
    InitFloat {
        field: u32,
        expr: FloatExpr,
        set_method: SetMethod,
    },
    InitVec {
        field: u32,
        expr: VecExpr,
        set_method: SetMethod,
    },
    CreateWithinSphere {
        cp: u8,
        radius_min: FloatExpr,
        radius_max: FloatExpr,
        speed_min: FloatExpr,
        speed_max: FloatExpr,
        local_speed_min: Vec3,
        local_speed_max: Vec3,
        distance_bias: Vec3,
    },
    CreateWithinBox {
        cp: u8,
        min: Vec3,
        max: Vec3,
    },
    RingWave {
        cp: u8,
        initial_radius: FloatExpr,
        thickness: FloatExpr,
        particles_per_orbit: FloatExpr,
        even_distribution: bool,
        initial_speed_min: FloatExpr,
        initial_speed_max: FloatExpr,
        yaw: FloatExpr,
        pitch: FloatExpr,
        roll: FloatExpr,
    },
    PositionOffset {
        cp: u8,
        offset_min: Vec3,
        offset_max: Vec3,
        local_coords: bool,
    },
    RandomColor {
        color_min: Vec3,
        color_max: Vec3,
    },
    RandomAlpha {
        alpha_min: f32,
        alpha_max: f32,
    },
    RandomRadius {
        radius_min: f32,
        radius_max: f32,
    },
    RandomLifeTime {
        life_min: f32,
        life_max: f32,
    },
    RandomRotation {
        deg_min: f32,
        deg_max: f32,
    },
    RandomRotationSpeed {
        deg_min: f32,
        deg_max: f32,
    },
    RandomSequence {
        min: u32,
        max: u32,
    },
    RemapParticleCountToScalar {
        field: u32,
        input_min: f32,
        input_max: f32,
        output_min: f32,
        output_max: f32,
        set_method: SetMethod,
    },
    RandomYawFlip,
    InitialVelocityNoise {
        min: Vec3,
        max: Vec3,
        local_coords: bool,
        cp: u8,
    },
    VelocityRandom {
        min: Vec3,
        max: Vec3,
    },
    CreateOnModel {
        cp: u8,
    },
    CreateSequentialPath {
        start_cp: u8,
        end_cp: u8,
        num_to_create: FloatExpr,
        bulge: f32,
    },
    NormalAlignToCp {
        cp: u8,
    },
    RemapTransformOrientationToRotations {
        cp: u8,
        rotation_offset: Vec3,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum OpDef {
    Decay,
    EndCapTimedDecay {
        decay_time: f32,
    },
    LerpEndCapScalar {
        field: u32,
        output: f32,
        lerp_time: f32,
    },
    BasicMovement {
        gravity: Vec3,
        drag: f32,
    },
    PositionLock {
        cp: u8,
        lock_rotation: bool,
    },
    LockToBone {
        cp: u8,
    },
    InterpolateRadius {
        start_time: f32,
        end_time: f32,
        start_scale: f32,
        end_scale: f32,
        bias: f32,
    },
    FadeInSimple {
        fade_in_time: f32,
    },
    FadeOutSimple {
        fade_out_time: f32,
    },
    FadeIn {
        fade_in_time: f32,
        proportional: bool,
    },
    FadeOut {
        fade_out_time: f32,
        proportional: bool,
    },
    AlphaDecay {
        min_alpha: f32,
    },
    LerpScalar {
        field: u32,
        output: f32,
        start_time: f32,
        end_time: f32,
    },
    FadeAndKill {
        start_fade_in: f32,
        end_fade_in: f32,
        start_fade_out: f32,
        end_fade_out: f32,
        start_alpha: f32,
        end_alpha: f32,
    },
    ColorInterpolate {
        color_fade: Vec3,
        fade_start: f32,
        fade_end: f32,
    },
    SpinUpdate,
    RampScalarLinearSimple {
        field: u32,
        rate: f32,
        start_time: f32,
        end_time: f32,
    },
    RampScalarLinear {
        field: u32,
        rate_min: f32,
        rate_max: f32,
        start_time: f32,
        end_time: f32,
    },
    SetFloat {
        field: u32,
        expr: FloatExpr,
        set_method: SetMethod,
    },
    SetVec {
        field: u32,
        expr: VecExpr,
        set_method: SetMethod,
    },
    ClampScalar {
        field: u32,
        min: f32,
        max: f32,
    },
    RotateAroundAxis {
        cp: u8,
        rot_axis: Vec3,
        rot_rate: f32,
        local_space: bool,
    },
    MaintainSequentialPath {
        start_cp: u8,
        end_cp: u8,
        bulge: f32,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum RendererDef {
    Sprites {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: f32,
        add_self: f32,
        orientation: OrientationType,
        animation_rate: f32,
        animate_in_fps: bool,
        radius_scale: f32,
        alpha_scale: f32,
        color_blend: Vec3,
        max_size: f32,
    },
    Ropes {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: f32,
        add_self: f32,
        orientation: OrientationType,
        radius_scale: f32,
        alpha_scale: f32,
        color_blend: Vec3,
        texture_v_world_size: f32,
        texture_v_scroll_rate: f32,
    },
    Trails {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: f32,
        add_self: f32,
        animation_rate: f32,
        animate_in_fps: bool,
        radius_scale: f32,
        alpha_scale: f32,
        color_blend: Vec3,
        max_length: f32,
        min_length: f32,
        length_fade_in: f32,
    },
    Models {
        models: Vec<String>,
        scale_multiplier: f32,
        color_blend: Vec3,
        alpha_scale: f32,
        override_material: Option<String>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ChildSystemDef {
    pub(crate) system: Arc<CompiledSystem>,
    pub(crate) delay: f32,
    pub(crate) end_cap: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct CompiledSystem {
    pub(crate) path: String,
    pub(crate) max_particles: usize,
    pub(crate) constant_color: Vec3,
    pub(crate) constant_radius: f32,
    pub(crate) constant_alpha: f32,
    pub(crate) constant_lifespan: f32,
    pub(crate) screen_space: bool,
    pub(crate) emitters: Vec<EmitterDef>,
    pub(crate) initializers: Vec<InitDef>,
    pub(crate) operators: Vec<OpDef>,
    pub(crate) renderers: Vec<RendererDef>,
    pub(crate) children: Vec<ChildSystemDef>,
}

impl CompiledSystem {
    pub(crate) fn has_visuals(&self) -> bool {
        !self.renderers.is_empty() || self.children.iter().any(|c| c.system.has_visuals())
    }
}

pub(crate) struct DecodedParticleTexture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
    pub(crate) sequences: Vec<SpriteSheetSequence>,
    /// True when every pixel in the texture has alpha >= 254 (luminance-keyed glow/noise).
    pub(crate) opaque_alpha: bool,
}

pub(crate) struct VpkParticleArchive {
    vpk_path: PathBuf,
    vpk: Arc<VpkArchive>,
    by_id: HashMap<u64, String>,
    models_by_id: HashMap<u64, String>,
    systems: HashMap<String, Option<Arc<CompiledSystem>>>,
}

impl VpkParticleArchive {
    pub(crate) fn open_default() -> Option<Self> {
        let vpk_path = crate::vpk::pak01_path()?;
        let vpk = crate::vpk::shared_pak01()?;
        Some(Self::from_vpk(vpk_path, vpk))
    }

    pub(crate) fn from_vpk(vpk_path: PathBuf, vpk: Arc<VpkArchive>) -> Self {
        let mut by_id = HashMap::new();
        let mut models_by_id = HashMap::new();
        for entry in vpk.list_entries() {
            let lower = entry.replace('\\', "/").to_ascii_lowercase();
            if let Some(canonical) = lower.strip_suffix("_c") {
                if canonical.ends_with(".vpcf") {
                    by_id.insert(resource_id(canonical), canonical.to_owned());
                } else if canonical.ends_with(".vmdl") {
                    models_by_id.insert(resource_id(canonical), canonical.to_owned());
                }
            }
        }
        Self {
            vpk_path,
            vpk,
            by_id,
            models_by_id,
            systems: HashMap::new(),
        }
    }

    pub(crate) fn path_for_id(&self, id: u64) -> Option<&str> {
        self.by_id.get(&id).map(String::as_str)
    }

    pub(crate) fn model_path_for_id(&self, id: u64) -> Option<&str> {
        self.models_by_id.get(&id).map(String::as_str)
    }

    pub(crate) fn system_by_id(&mut self, id: u64) -> Option<Arc<CompiledSystem>> {
        let path = self.by_id.get(&id)?.clone();
        self.system_by_path(&path)
    }

    pub(crate) fn system_by_path(&mut self, path: &str) -> Option<Arc<CompiledSystem>> {
        let canonical = normalize_canonical(path);
        if let Some(cached) = self.systems.get(&canonical) {
            return cached.clone();
        }
        let mut visiting = HashSet::new();
        let compiled = self.compile_recursive(&canonical, &mut visiting);
        self.systems.insert(canonical, compiled.clone());
        compiled
    }

    fn compile_recursive(
        &mut self,
        canonical: &str,
        visiting: &mut HashSet<String>,
    ) -> Option<Arc<CompiledSystem>> {
        if let Some(cached) = self.systems.get(canonical) {
            return cached.clone();
        }
        if !visiting.insert(canonical.to_owned()) {
            return None;
        }
        let compiled = self.parse_kv3_data(canonical).ok().map(|kv| {
            let mut sys = compile_single_system(canonical, &kv);
            if let Some(children) = kv.get("m_Children").and_then(KvValue::as_array) {
                for ch in children {
                    if ch.get("m_bDisableChild").and_then(KvValue::as_bool) == Some(true) {
                        continue;
                    }
                    let Some(cref) = ch.get("m_ChildRef").and_then(KvValue::as_string) else {
                        continue;
                    };
                    let child_canonical = normalize_canonical(cref);
                    if let Some(child_sys) = self.compile_recursive(&child_canonical, visiting) {
                        let delay = ch.get("m_flDelay").and_then(kv_f32).unwrap_or(0.0).max(0.0);
                        let end_cap = ch
                            .get("m_bEndCap")
                            .and_then(KvValue::as_bool)
                            .unwrap_or(false);
                        sys.children.push(ChildSystemDef {
                            system: child_sys,
                            delay,
                            end_cap,
                        });
                    }
                }
            }
            Arc::new(sys)
        });
        visiting.remove(canonical);
        self.systems.insert(canonical.to_owned(), compiled.clone());
        compiled
    }

    pub(crate) fn decode_texture(&self, path: &str) -> Result<DecodedParticleTexture> {
        let compiled = compiled_path(&normalize_canonical(path));
        let bytes = self
            .vpk
            .extract_entry(&compiled)
            .with_context(|| format!("Extracting texture {compiled}"))?;
        let res = S2Resource::parse(bytes)?;
        let header = VtexHeader::parse(&res)?;
        let sequences = header.sprite_sheet_sequences(&res.data).unwrap_or_default();
        let decoded = header.decode_preview(&res.data, 512)?;
        // BC7 quantization can dip solid-255 alpha down to ~250, and some grayscale/glow
        // textures decode with constant 0 alpha (luminance stored in RGB). Treat both
        // constant-255 and constant-0 alpha as luminance-keyed so glows never disappear
        // or render as opaque squares.
        let mut min_a = 255u8;
        let mut max_a = 0u8;
        for px in decoded.rgba.chunks_exact(4) {
            min_a = min_a.min(px[3]);
            max_a = max_a.max(px[3]);
        }
        let opaque_alpha = min_a >= 245 || max_a <= 5;
        Ok(DecodedParticleTexture {
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba,
            sequences,
            opaque_alpha,
        })
    }

    pub(crate) fn decode_model(&self, path: &str) -> Result<RenderModel> {
        let compiled = compiled_path(&normalize_canonical(path));
        source2_model::decode_model_render_model(&self.vpk_path, &compiled)
            .with_context(|| format!("Decoding particle model {compiled}"))
    }

    pub(crate) fn material_color_and_additive(&self, vmat_path: &str) -> (Option<String>, Option<Vec3>, bool) {
        let canonical = normalize_canonical(vmat_path);
        let tex = source2_model::material_color_texture(&self.vpk, &compiled_path(&canonical));
        let Ok(kv) = self.parse_kv3_data(&canonical) else {
            return (tex, None, false);
        };
        let mut color = None;
        let mut additive = false;
        if let Some(params) = kv.get("m_intParams").and_then(KvValue::as_array) {
            for p in params {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                let val = p.get("m_nValue").and_then(KvValue::as_i64).unwrap_or(0);
                if (name == "F_ADDITIVE_BLEND" || name == "F_BLEND_MODE") && val != 0 {
                    additive = true;
                }
            }
        }
        if let Some(params) = kv.get("m_vectorParams").and_then(KvValue::as_array) {
            for p in params {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                if name == "g_vColorTint" || name == "g_vSelfIllumTint" {
                    if let Some(v) = p.get("m_value").and_then(kv_color_rgb) {
                        color = Some(v);
                    }
                }
            }
        }
        (tex, color, additive)
    }

    fn parse_kv3_data(&self, canonical: &str) -> Result<KvValue> {
        let compiled = compiled_path(canonical);
        let bytes = self
            .vpk
            .extract_entry(&compiled)
            .with_context(|| format!("Extracting {compiled}"))?;
        let res = S2Resource::parse(bytes)?;
        let data = res
            .block_bytes("DATA")
            .ok_or_else(|| anyhow!("Resource {compiled} missing DATA block"))?;
        Ok(decode_kv3(data)?)
    }
}

fn compile_single_system(canonical: &str, kv: &KvValue) -> CompiledSystem {
    let raw_max = kv
        .get("m_nMaxParticles")
        .and_then(KvValue::as_i64)
        .unwrap_or(64)
        .clamp(0, MAX_SIM_PARTICLES as i64) as usize;
    let constant_color = kv
        .get("m_ConstantColor")
        .and_then(kv_color_rgb)
        .unwrap_or(Vec3::ONE);
    let constant_radius = kv
        .get("m_flConstantRadius")
        .and_then(kv_f32)
        .unwrap_or(5.0)
        .max(0.01);
    let constant_alpha = kv
        .get("m_ConstantColor")
        .and_then(KvValue::as_array)
        .and_then(|arr| arr.get(3))
        .and_then(kv_f32)
        .map(|a| if a > 1.0 { a / 255.0 } else { a })
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let constant_lifespan = kv
        .get("m_flConstantLifespan")
        .and_then(kv_f32)
        .unwrap_or(1.0)
        .clamp(0.05, 30.0);
    let screen_space = kv
        .get("m_bScreenSpaceEffect")
        .and_then(KvValue::as_bool)
        .unwrap_or(false);

    let mut emitters = Vec::new();
    for item in enabled_items(kv, "m_Emitters") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        match cls {
            "C_OP_InstantaneousEmitter" => {
                emitters.push(EmitterDef::Instantaneous {
                    count: FloatExpr::parse(item.get("m_nParticlesToEmit"), 1.0),
                    start_time: FloatExpr::parse(item.get("m_flStartTime"), 0.0),
                });
            }
            "C_OP_ContinuousEmitter" | "C_OP_NoiseEmitter" => {
                emitters.push(EmitterDef::Continuous {
                    rate: FloatExpr::parse(item.get("m_flEmitRate"), 20.0),
                    duration: FloatExpr::parse(item.get("m_flEmissionDuration"), 0.0),
                    start_time: FloatExpr::parse(item.get("m_flStartTime"), 0.0),
                });
            }
            _ => {}
        }
    }

    let mut initializers = Vec::new();
    for item in enabled_items(kv, "m_Initializers") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        match cls {
            "C_INIT_InitFloat" => {
                let field = parse_field_output(item.get("m_nOutputField"), 3);
                let set_method = item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set);
                let expr = FloatExpr::parse(item.get("m_InputValue"), 1.0);
                initializers.push(InitDef::InitFloat {
                    field,
                    expr,
                    set_method,
                });
            }
            "C_INIT_InitVec" => {
                let field = parse_field_output(item.get("m_nOutputField"), 6);
                let set_method = item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set);
                let expr = VecExpr::parse(item.get("m_InputValue"), Vec3::ONE);
                initializers.push(InitDef::InitVec {
                    field,
                    expr,
                    set_method,
                });
            }
            "C_INIT_CreateWithinSphereTransform" | "C_INIT_CreateWithinSphere" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::CreateWithinSphere {
                    cp,
                    radius_min: FloatExpr::parse(item.get("m_fRadiusMin"), 0.0),
                    radius_max: FloatExpr::parse(item.get("m_fRadiusMax"), 0.0),
                    speed_min: FloatExpr::parse(item.get("m_fSpeedMin"), 0.0),
                    speed_max: FloatExpr::parse(item.get("m_fSpeedMax"), 0.0),
                    local_speed_min: item
                        .get("m_LocalCoordinateSystemSpeedMin")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    local_speed_max: item
                        .get("m_LocalCoordinateSystemSpeedMax")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    distance_bias: item
                        .get("m_vecDistanceBias")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ONE),
                });
            }
            "C_INIT_CreateWithinBox" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::CreateWithinBox {
                    cp,
                    min: item.get("m_vecMin").and_then(kv_vec3).unwrap_or(Vec3::ZERO),
                    max: item.get("m_vecMax").and_then(kv_vec3).unwrap_or(Vec3::ZERO),
                });
            }
            "C_INIT_RingWave" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::RingWave {
                    cp,
                    initial_radius: FloatExpr::parse(item.get("m_flInitialRadius"), 32.0),
                    thickness: FloatExpr::parse(item.get("m_flThickness"), 0.0),
                    particles_per_orbit: FloatExpr::parse(item.get("m_flParticlesPerOrbit"), -1.0),
                    even_distribution: item
                        .get("m_bEvenDistribution")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                    initial_speed_min: FloatExpr::parse(item.get("m_flInitialSpeedMin"), 0.0),
                    initial_speed_max: FloatExpr::parse(item.get("m_flInitialSpeedMax"), 0.0),
                    yaw: FloatExpr::parse(item.get("m_flYaw"), 0.0),
                    pitch: FloatExpr::parse(item.get("m_flPitch"), 0.0),
                    roll: FloatExpr::parse(item.get("m_flRoll"), 0.0),
                });
            }
            "C_INIT_PositionOffset" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::PositionOffset {
                    cp,
                    offset_min: item
                        .get("m_OffsetMin")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    offset_max: item
                        .get("m_OffsetMax")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    local_coords: item
                        .get("m_bLocalCoords")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                });
            }
            "C_INIT_RandomColor" => {
                let color_min = item
                    .get("m_ColorMin")
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                let color_max = item
                    .get("m_ColorMax")
                    .and_then(kv_color_rgb)
                    .unwrap_or(color_min);
                initializers.push(InitDef::RandomColor {
                    color_min,
                    color_max,
                });
            }
            "C_INIT_RandomAlpha" => {
                let raw_min = item.get("m_nAlphaMin").and_then(kv_f32).unwrap_or(255.0);
                let raw_max = item.get("m_nAlphaMax").and_then(kv_f32).unwrap_or(raw_min);
                let scale = if raw_min > 1.0 || raw_max > 1.0 {
                    1.0 / 255.0
                } else {
                    1.0
                };
                initializers.push(InitDef::RandomAlpha {
                    alpha_min: (raw_min * scale).clamp(0.0, 1.0),
                    alpha_max: (raw_max * scale).clamp(0.0, 1.0),
                });
            }
            "C_INIT_RandomRadius" => {
                let r_min = item.get("m_flRadiusMin").and_then(kv_f32).unwrap_or(1.0);
                let r_max = item.get("m_flRadiusMax").and_then(kv_f32).unwrap_or(r_min);
                initializers.push(InitDef::RandomRadius {
                    radius_min: r_min.max(0.0),
                    radius_max: r_max.max(0.0),
                });
            }
            "C_INIT_RandomLifeTime" => {
                let l_min = item.get("m_fLifetimeMin").and_then(kv_f32).unwrap_or(1.0);
                let l_max = item.get("m_fLifetimeMax").and_then(kv_f32).unwrap_or(l_min);
                initializers.push(InitDef::RandomLifeTime {
                    life_min: l_min.clamp(0.02, 30.0),
                    life_max: l_max.clamp(0.02, 30.0),
                });
            }
            "C_INIT_RandomRotation" => {
                let d_min = item.get("m_flDegreesMin").and_then(kv_f32).unwrap_or(0.0);
                let d_max = item.get("m_flDegreesMax").and_then(kv_f32).unwrap_or(360.0);
                initializers.push(InitDef::RandomRotation {
                    deg_min: d_min,
                    deg_max: d_max,
                });
            }
            "C_INIT_RandomRotationSpeed" => {
                let d_min = item.get("m_flDegreesMin").and_then(kv_f32).unwrap_or(0.0);
                let d_max = item.get("m_flDegreesMax").and_then(kv_f32).unwrap_or(d_min);
                initializers.push(InitDef::RandomRotationSpeed {
                    deg_min: d_min,
                    deg_max: d_max,
                });
            }
            "C_INIT_RandomSequence" => {
                let min = item
                    .get("m_nSequenceMin")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .max(0) as u32;
                let max = item
                    .get("m_nSequenceMax")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(min as i64)
                    .max(min as i64) as u32;
                initializers.push(InitDef::RandomSequence { min, max });
            }
            "C_INIT_RemapParticleCountToScalar" => {
                let field = parse_field_output(item.get("m_nFieldOutput"), 3);
                let input_min = FloatExpr::parse(item.get("m_nInputMin"), 0.0).eval_literal(0.0);
                let input_max = FloatExpr::parse(item.get("m_nInputMax"), 10.0).eval_literal(10.0);
                let output_min = FloatExpr::parse(item.get("m_flOutputMin"), 0.0).eval_literal(0.0);
                let output_max = FloatExpr::parse(item.get("m_flOutputMax"), 1.0).eval_literal(1.0);
                let set_method = item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set);
                initializers.push(InitDef::RemapParticleCountToScalar {
                    field,
                    input_min,
                    input_max,
                    output_min,
                    output_max,
                    set_method,
                });
            }
            "C_INIT_RandomYawFlip" => {
                initializers.push(InitDef::RandomYawFlip);
            }
            "C_INIT_InitialVelocityNoise" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::InitialVelocityNoise {
                    min: item
                        .get("m_vecOutputMin")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    max: item
                        .get("m_vecOutputMax")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    local_coords: item
                        .get("m_bLocalSpace")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                    cp,
                });
            }
            "C_INIT_VelocityRandom" => {
                initializers.push(InitDef::VelocityRandom {
                    min: item
                        .get("m_LocalCoordinateSystemSpeedMin")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                    max: item
                        .get("m_LocalCoordinateSystemSpeedMax")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                });
            }
            "C_INIT_CreateOnModel" | "C_INIT_InitSkinnedPositionFromCPSnapshot" => {
                let cp = item
                    .get("m_nControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                initializers.push(InitDef::CreateOnModel { cp });
            }
            "C_INIT_CreateSequentialPathV2" | "C_INIT_CreateSequentialPath" => {
                let params = item.get("m_PathParams");
                let start_cp = params
                    .and_then(|p| p.get("m_nStartControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let end_cp = params
                    .and_then(|p| p.get("m_nEndControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(1)
                    .clamp(0, 63) as u8;
                let bulge = params
                    .and_then(|p| p.get("m_flBulge"))
                    .and_then(kv_f32)
                    .unwrap_or(0.0);
                initializers.push(InitDef::CreateSequentialPath {
                    start_cp,
                    end_cp,
                    num_to_create: FloatExpr::parse(item.get("m_flNumToAssign"), 10.0),
                    bulge,
                });
            }
            "C_INIT_NormalAlignToCP" => {
                let cp = parse_transform_cp(item, "m_transformInput", "m_nControlPointNumber");
                initializers.push(InitDef::NormalAlignToCp { cp });
            }
            "C_INIT_RemapTransformOrientationToRotations" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                let rotation_offset = item
                    .get("m_vecRotation")
                    .and_then(kv_vec3)
                    .unwrap_or(Vec3::ZERO);
                initializers.push(InitDef::RemapTransformOrientationToRotations {
                    cp,
                    rotation_offset,
                });
            }
            _ => {}
        }
    }

    let mut operators = Vec::new();
    for item in enabled_items(kv, "m_Operators") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        match cls {
            "C_OP_Decay" => operators.push(OpDef::Decay),
            "C_OP_EndCapTimedDecay" => {
                let decay_time = item.get("m_flDecayTime").and_then(kv_f32).unwrap_or(0.25);
                operators.push(OpDef::EndCapTimedDecay { decay_time });
            }
            "C_OP_LerpEndCapScalar" => {
                let field = parse_field_output(item.get("m_nFieldOutput"), 7);
                let output = item.get("m_flOutput").and_then(kv_f32).unwrap_or(0.0);
                let lerp_time = item.get("m_flLerpTime").and_then(kv_f32).unwrap_or(0.25);
                operators.push(OpDef::LerpEndCapScalar {
                    field,
                    output,
                    lerp_time,
                });
            }
            "C_OP_BasicMovement" => {
                let gravity = item
                    .get("m_Gravity")
                    .and_then(kv_vec3)
                    .unwrap_or(Vec3::ZERO);
                let drag = item.get("m_fDrag").and_then(kv_f32).unwrap_or(0.0);
                operators.push(OpDef::BasicMovement { gravity, drag });
            }
            "C_OP_PositionLock" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                let lock_rotation = item
                    .get("m_bLockRot")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                operators.push(OpDef::PositionLock { cp, lock_rotation });
            }
            "C_OP_LockToBone" => {
                let cp = item
                    .get("m_nControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                operators.push(OpDef::LockToBone { cp });
            }
            "C_OP_InterpolateRadius" => {
                operators.push(OpDef::InterpolateRadius {
                    start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                    end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
                    start_scale: item.get("m_flStartScale").and_then(kv_f32).unwrap_or(1.0),
                    end_scale: item.get("m_flEndScale").and_then(kv_f32).unwrap_or(1.0),
                    bias: item.get("m_flBias").and_then(kv_f32).unwrap_or(0.5),
                });
            }
            "C_OP_FadeInSimple" => {
                operators.push(OpDef::FadeInSimple {
                    fade_in_time: item.get("m_flFadeInTime").and_then(kv_f32).unwrap_or(0.25),
                });
            }
            "C_OP_FadeOutSimple" => {
                operators.push(OpDef::FadeOutSimple {
                    fade_out_time: item.get("m_flFadeOutTime").and_then(kv_f32).unwrap_or(0.25),
                });
            }
            "C_OP_FadeIn" => {
                let lo = item.get("m_flFadeInTimeMin").and_then(kv_f32).unwrap_or(0.25);
                let hi = item.get("m_flFadeInTimeMax").and_then(kv_f32).unwrap_or(lo);
                let proportional = item
                    .get("m_bProportional")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(true);
                operators.push(OpDef::FadeIn {
                    fade_in_time: 0.5 * (lo + hi),
                    proportional,
                });
            }
            "C_OP_FadeOut" => {
                let lo = item.get("m_flFadeOutTimeMin").and_then(kv_f32).unwrap_or(0.25);
                let hi = item.get("m_flFadeOutTimeMax").and_then(kv_f32).unwrap_or(lo);
                let proportional = item
                    .get("m_bProportional")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(true);
                operators.push(OpDef::FadeOut {
                    fade_out_time: 0.5 * (lo + hi),
                    proportional,
                });
            }
            "C_OP_AlphaDecay" => {
                operators.push(OpDef::AlphaDecay {
                    min_alpha: item.get("m_flMinAlpha").and_then(kv_f32).unwrap_or(0.0),
                });
            }
            "C_OP_LerpScalar" => {
                operators.push(OpDef::LerpScalar {
                    field: parse_field_output(item.get("m_nFieldOutput"), 3),
                    output: item.get("m_flOutput").and_then(kv_f32).unwrap_or(1.0),
                    start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                    end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
                });
            }
            "C_OP_FadeAndKill" => {
                operators.push(OpDef::FadeAndKill {
                    start_fade_in: item
                        .get("m_flStartFadeInTime")
                        .and_then(kv_f32)
                        .unwrap_or(0.0),
                    end_fade_in: item.get("m_flEndFadeInTime").and_then(kv_f32).unwrap_or(0.5),
                    start_fade_out: item
                        .get("m_flStartFadeOutTime")
                        .and_then(kv_f32)
                        .unwrap_or(0.5),
                    end_fade_out: item
                        .get("m_flEndFadeOutTime")
                        .and_then(kv_f32)
                        .unwrap_or(1.0),
                    start_alpha: item.get("m_flStartAlpha").and_then(kv_f32).unwrap_or(1.0),
                    end_alpha: item.get("m_flEndAlpha").and_then(kv_f32).unwrap_or(0.0),
                });
            }
            "C_OP_ColorInterpolate" => {
                let color_fade = item
                    .get("m_ColorFade")
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                operators.push(OpDef::ColorInterpolate {
                    color_fade,
                    fade_start: item.get("m_flFadeStartTime").and_then(kv_f32).unwrap_or(0.0),
                    fade_end: item.get("m_flFadeEndTime").and_then(kv_f32).unwrap_or(1.0),
                });
            }
            "C_OP_SpinUpdate" => operators.push(OpDef::SpinUpdate),
            "C_OP_RampScalarLinearSimple" => {
                operators.push(OpDef::RampScalarLinearSimple {
                    field: parse_field_output(item.get("m_nField"), 3),
                    rate: item.get("m_Rate").and_then(kv_f32).unwrap_or(0.0),
                    start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                    end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
                });
            }
            "C_OP_RampScalarLinear" => {
                operators.push(OpDef::RampScalarLinear {
                    field: parse_field_output(item.get("m_nField"), 3),
                    rate_min: item.get("m_RateMin").and_then(kv_f32).unwrap_or(0.0),
                    rate_max: item.get("m_RateMax").and_then(kv_f32).unwrap_or(0.0),
                    start_time: item.get("m_flStartTime_min").and_then(kv_f32).unwrap_or(0.0),
                    end_time: item.get("m_flEndTime_max").and_then(kv_f32).unwrap_or(1.0),
                });
            }
            "C_OP_SetFloat" => {
                operators.push(OpDef::SetFloat {
                    field: parse_field_output(item.get("m_nOutputField"), 3),
                    expr: FloatExpr::parse(item.get("m_InputValue"), 1.0),
                    set_method: item
                        .get("m_nSetMethod")
                        .map(SetMethod::parse)
                        .unwrap_or(SetMethod::Set),
                });
            }
            "C_OP_SetVec" => {
                operators.push(OpDef::SetVec {
                    field: parse_field_output(item.get("m_nOutputField"), 6),
                    expr: VecExpr::parse(item.get("m_InputValue"), Vec3::ONE),
                    set_method: item
                        .get("m_nSetMethod")
                        .map(SetMethod::parse)
                        .unwrap_or(SetMethod::Set),
                });
            }
            "C_OP_ClampScalar" => {
                operators.push(OpDef::ClampScalar {
                    field: parse_field_output(item.get("m_nFieldOutput"), 3),
                    min: FloatExpr::parse(item.get("m_flOutputMin"), 0.0).eval_literal(0.0),
                    max: FloatExpr::parse(item.get("m_flOutputMax"), 1.0).eval_literal(1.0),
                });
            }
            "C_OP_MovementRotateParticleAroundAxis" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nCP");
                operators.push(OpDef::RotateAroundAxis {
                    cp,
                    rot_axis: item.get("m_vecRotAxis").and_then(kv_vec3).unwrap_or(Vec3::Z),
                    rot_rate: item.get("m_flRotRate").and_then(kv_f32).unwrap_or(90.0),
                    local_space: item
                        .get("m_bLocalSpace")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                });
            }
            "C_OP_MaintainSequentialPath" | "C_OP_LockToSavedSequentialPathV2" => {
                let params = item.get("m_PathParams");
                let start_cp = params
                    .and_then(|p| p.get("m_nStartControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let end_cp = params
                    .and_then(|p| p.get("m_nEndControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(1)
                    .clamp(0, 63) as u8;
                let bulge = params
                    .and_then(|p| p.get("m_flBulge"))
                    .and_then(kv_f32)
                    .unwrap_or(0.0);
                operators.push(OpDef::MaintainSequentialPath {
                    start_cp,
                    end_cp,
                    bulge,
                });
            }
            _ => {}
        }
    }

    let mut renderers = Vec::new();
    for item in enabled_items(kv, "m_Renderers") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        match cls {
            "C_OP_RenderSprites" | "C_OP_RenderProjected" => {
                if item.get("m_bRefract").and_then(KvValue::as_bool) == Some(true) {
                    continue;
                }
                let textures = parse_texture_inputs(item);
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = parse_blend_mode(item);
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.1, 8.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0)
                    .eval_literal(0.0)
                    .clamp(0.0, 2.0);
                let orientation = if cls == "C_OP_RenderProjected" {
                    OrientationType::WorldZAligned
                } else {
                    parse_orientation(item)
                };
                let animation_rate = item
                    .get("m_flAnimationRate")
                    .and_then(kv_f32)
                    .unwrap_or(0.1);
                let animate_in_fps = item
                    .get("m_bAnimateInFPS")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0)
                    .eval_literal(1.0)
                    .max(0.01);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.0, 4.0);
                let color_blend = item
                    .get("m_vecColorScale")
                    .and_then(|v| v.get("m_vLiteralValue").or(Some(v)))
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                let max_size = item.get("m_flMaxSize").and_then(kv_f32).unwrap_or(5000.0);
                renderers.push(RendererDef::Sprites {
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
                });
            }
            "C_OP_RenderRopes" => {
                let textures = parse_texture_inputs(item);
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = parse_blend_mode(item);
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.1, 8.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0)
                    .eval_literal(0.0)
                    .clamp(0.0, 2.0);
                let orientation = parse_orientation(item);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0)
                    .eval_literal(1.0)
                    .max(0.01);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.0, 4.0);
                let color_blend = item
                    .get("m_vecColorScale")
                    .and_then(|v| v.get("m_vLiteralValue").or(Some(v)))
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                let texture_v_world_size =
                    FloatExpr::parse(item.get("m_flTextureVWorldSize"), 100.0)
                        .eval_literal(100.0)
                        .max(1.0);
                let texture_v_scroll_rate =
                    FloatExpr::parse(item.get("m_flTextureVScrollRate"), 0.0).eval_literal(0.0);
                renderers.push(RendererDef::Ropes {
                    textures,
                    blend_mode,
                    overbright,
                    add_self,
                    orientation,
                    radius_scale,
                    alpha_scale,
                    color_blend,
                    texture_v_world_size,
                    texture_v_scroll_rate,
                });
            }
            "C_OP_RenderTrails" => {
                let textures = parse_texture_inputs(item);
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = parse_blend_mode(item);
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.1, 8.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0)
                    .eval_literal(0.0)
                    .clamp(0.0, 2.0);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0)
                    .eval_literal(1.0)
                    .max(0.01);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.0, 4.0);
                let color_blend = item
                    .get("m_vecColorScale")
                    .and_then(|v| v.get("m_vLiteralValue").or(Some(v)))
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                let max_length = item
                    .get("m_flMaxLength")
                    .and_then(kv_f32)
                    .unwrap_or(2000.0)
                    .max(1.0);
                let min_length = item
                    .get("m_flMinLength")
                    .and_then(kv_f32)
                    .unwrap_or(0.0)
                    .max(0.0);
                let length_fade_in = item
                    .get("m_flLengthFadeInTime")
                    .and_then(kv_f32)
                    .unwrap_or(0.0)
                    .max(0.0);
                let animation_rate = item
                    .get("m_flAnimationRate")
                    .and_then(kv_f32)
                    .unwrap_or(0.1);
                let animate_in_fps = item
                    .get("m_bAnimateInFPS")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                renderers.push(RendererDef::Trails {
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
                });
            }
            "C_OP_RenderModels" => {
                let models: Vec<String> = item
                    .get("m_ModelList")
                    .and_then(KvValue::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.get("m_model").and_then(KvValue::as_string))
                    .map(normalize_canonical)
                    .collect();
                if models.is_empty() {
                    continue;
                }
                let scale_multiplier = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0)
                    .eval_literal(1.0)
                    .max(0.01);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0)
                    .eval_literal(1.0)
                    .clamp(0.0, 4.0);
                let color_blend = item
                    .get("m_vecColorScale")
                    .and_then(|v| v.get("m_vLiteralValue").or(Some(v)))
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                let override_material = item
                    .get("m_hOverrideMaterial")
                    .and_then(KvValue::as_string)
                    .filter(|s| !s.is_empty())
                    .map(normalize_canonical);
                renderers.push(RendererDef::Models {
                    models,
                    scale_multiplier,
                    color_blend,
                    alpha_scale,
                    override_material,
                });
            }
            _ => {}
        }
    }

    CompiledSystem {
        path: canonical.to_owned(),
        max_particles: raw_max,
        constant_color,
        constant_radius,
        constant_alpha,
        constant_lifespan,
        screen_space,
        emitters,
        initializers,
        operators,
        renderers,
        children: Vec::new(),
    }
}

impl FloatExpr {
    pub(crate) fn eval_literal(&self, default: f32) -> f32 {
        match self.source {
            super::expr::FloatSource::Literal(v) => v,
            super::expr::FloatSource::RandomUniform(lo, hi) => 0.5 * (lo + hi),
            _ => default,
        }
    }
}

fn enabled_items<'a>(kv: &'a KvValue, key: &str) -> Vec<&'a KvValue> {
    kv.get(key)
        .and_then(KvValue::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("m_bDisableOperator").and_then(KvValue::as_bool) != Some(true))
        .collect()
}

fn parse_field_output(v: Option<&KvValue>, default: u32) -> u32 {
    let Some(v) = v else {
        return default;
    };
    if let Some(i) = v.as_i64() {
        return i.max(0) as u32;
    }
    if let Some(s) = v.as_string() {
        if let Ok(n) = s.parse::<u32>() {
            return n;
        }
    }
    default
}

fn parse_transform_cp(item: &KvValue, transform_key: &str, cp_key: &str) -> u8 {
    if let Some(cp) = item
        .get(transform_key)
        .and_then(|t| t.get("m_nControlPoint"))
        .and_then(KvValue::as_i64)
    {
        return cp.clamp(0, 63) as u8;
    }
    item.get(cp_key)
        .and_then(KvValue::as_i64)
        .unwrap_or(0)
        .clamp(0, 63) as u8
}

fn parse_blend_mode(item: &KvValue) -> BlendMode {
    if item.get("m_bAdditive").and_then(KvValue::as_bool) == Some(true) {
        return BlendMode::Add;
    }
    let explicit = match item.get("m_nOutputBlendMode") {
        Some(KvValue::String(s)) => match s.as_str() {
            "PARTICLE_OUTPUT_BLEND_MODE_ADD" | "PARTICLE_OUTPUT_BLEND_MODE_LIGHTEN" => {
                Some(BlendMode::Add)
            }
            "PARTICLE_OUTPUT_BLEND_MODE_HALF_BLEND_ADD" => Some(BlendMode::HalfBlendAdd),
            "PARTICLE_OUTPUT_BLEND_MODE_ALPHA" => Some(BlendMode::Alpha),
            _ => None,
        },
        Some(KvValue::Int(1)) | Some(KvValue::UInt(1)) => Some(BlendMode::Add),
        Some(KvValue::Int(2)) | Some(KvValue::UInt(2)) => Some(BlendMode::HalfBlendAdd),
        _ => None,
    };
    if let Some(mode) = explicit {
        if mode == BlendMode::Alpha {
            let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0).eval_literal(0.0);
            if add_self > 0.01 {
                return BlendMode::HalfBlendAdd;
            }
        }
        return mode;
    }
    let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0).eval_literal(0.0);
    if add_self > 0.01 {
        BlendMode::HalfBlendAdd
    } else {
        BlendMode::Alpha
    }
}

fn parse_orientation(item: &KvValue) -> OrientationType {
    match item
        .get("m_nOrientationType")
        .and_then(KvValue::as_string)
        .unwrap_or("")
    {
        "PARTICLE_ORIENTATION_WORLD_Z_ALIGNED" => OrientationType::WorldZAligned,
        "PARTICLE_ORIENTATION_ALIGN_TO_PARTICLE_NORMAL" => OrientationType::ParticleNormal,
        "PARTICLE_ORIENTATION_SCREEN_Z_ALIGNED" => OrientationType::ScreenZAligned,
        _ => OrientationType::CameraFacing,
    }
}

fn parse_texture_inputs(item: &KvValue) -> Vec<TextureInput> {
    let mut out = Vec::new();
    if let Some(arr) = item.get("m_vecTexturesInput").and_then(KvValue::as_array) {
        for entry in arr {
            if entry.get("m_bEnabled").and_then(KvValue::as_bool) == Some(false) {
                continue;
            }
            let ty = entry
                .get("m_nTextureType")
                .and_then(KvValue::as_string)
                .unwrap_or("");
            let is_uv_distortion = ty.contains("UVDISTORTION") || ty.contains("ZOOM");
            if ty == "SPRITECARD_TEXTURE_1D_COLOR_LOOKUP" {
                continue;
            }
            let Some(path) = entry
                .get("m_hTexture")
                .and_then(KvValue::as_string)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let norm_path = normalize_canonical(path);
            if norm_path.contains("warp_noise")
                || norm_path.contains("refract")
                || norm_path.contains("_warp.")
            {
                continue;
            }
            let channels = match entry
                .get("m_nTextureChannels")
                .and_then(KvValue::as_string)
                .unwrap_or("")
            {
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB" => ChannelMix::Rgb,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_A"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_A_RGBALPHA" => ChannelMix::Alpha,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RALPHA"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_R" => ChannelMix::RedAsAlpha,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_GALPHA"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_G" => ChannelMix::GreenAsAlpha,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_BALPHA"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_B" => ChannelMix::BlueAsAlpha,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA_RGBALPHA"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A_RGBALPHA" => ChannelMix::RgbAlpha,
                _ => ChannelMix::Rgba,
            };
            let blend = FloatExpr::parse(entry.get("m_flTextureBlend"), 1.0)
                .eval_literal(1.0)
                .clamp(0.0, 1.0);
            let uv_scale = [
                FloatExpr::parse(
                    entry
                        .get("m_TextureControls")
                        .and_then(|c| c.get("m_flFinalTextureScaleU")),
                    1.0,
                )
                .eval_literal(1.0),
                FloatExpr::parse(
                    entry
                        .get("m_TextureControls")
                        .and_then(|c| c.get("m_flFinalTextureScaleV")),
                    1.0,
                )
                .eval_literal(1.0),
            ];
            let uv_offset = [
                FloatExpr::parse(
                    entry
                        .get("m_TextureControls")
                        .and_then(|c| c.get("m_flFinalTextureOffsetU")),
                    0.0,
                )
                .eval_literal(0.0),
                FloatExpr::parse(
                    entry
                        .get("m_TextureControls")
                        .and_then(|c| c.get("m_flFinalTextureOffsetV")),
                    0.0,
                )
                .eval_literal(0.0),
            ];
            out.push(TextureInput {
                path: norm_path,
                channels,
                blend,
                uv_scale,
                uv_offset,
                is_uv_distortion,
            });
        }
    } else if let Some(path) = item
        .get("m_hTexture")
        .and_then(KvValue::as_string)
        .filter(|s| !s.is_empty())
    {
        out.push(TextureInput {
            path: normalize_canonical(path),
            channels: ChannelMix::Rgba,
            blend: 1.0,
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            is_uv_distortion: false,
        });
    }
    out
}

pub(crate) fn normalize_canonical(path: &str) -> String {
    crate::vpk::normalize_canonical(path)
}

fn compiled_path(canonical: &str) -> String {
    crate::vpk::compiled_path(canonical)
}
