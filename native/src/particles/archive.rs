use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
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
    vtex::SpriteSheetSequence,
};

use super::expr::{FloatExpr, SetMethod, VecExpr, kv_color_rgb, kv_f32, kv_vec3};
use crate::vpk::{PathScope, ResourcePaths};

#[cfg(test)]
mod a05_mounts;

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
    AlphaOrLum,
    RedAsAlpha,
    GreenAsAlpha,
    BlueAsAlpha,
    RgbAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TextureBlendMode {
    Multiply,
    Mod2x,
    Replace,
    Add,
    Subtract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AnimationType {
    FixedRate,
    FitLifetime,
    ManualFrames,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EndCapState {
    Always,
    EndCapOn,
    EndCapOff,
}

impl EndCapState {
    #[inline]
    pub(crate) fn is_active(self, stopped: bool) -> bool {
        match self {
            Self::Always => true,
            Self::EndCapOn => stopped,
            Self::EndCapOff => !stopped,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OrientationType {
    CameraFacing,
    WorldZAligned,
    ParticleNormal,
    ScreenZAligned,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GradientStop {
    pub(crate) pos: f32,
    pub(crate) color: [u8; 4],
}

#[derive(Clone, Debug)]
pub(crate) struct TextureInput {
    pub(crate) path: String,
    pub(crate) gradient_stops: Option<Vec<GradientStop>>,
    pub(crate) channels: ChannelMix,
    pub(crate) blend_mode: TextureBlendMode,
    pub(crate) blend: f32,
    pub(crate) uv_scale: [f32; 2],
    pub(crate) uv_offset: [FloatExpr; 2],
    pub(crate) uv_rotation_deg: f32,
    pub(crate) is_uv_distortion: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct EmitterEntry {
    pub(crate) emitter: EmitterDef,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScalarExprOp {
    Add,
    Subtract,
    Mul,
    Divide,
    Input1,
    Min,
    Max,
    Mod,
    Equal,
    Gt,
    Lt,
}

#[derive(Clone, Debug)]
pub(crate) enum PreEmissionDef {
    SetSingleControlPointPosition {
        cp: u8,
        pos: VecExpr,
        transform_cp: Option<u8>,
        set_once: bool,
        endcap: EndCapState,
    },
    HSVShiftToCP {
        color_cp: u8,
        enable_cp: u8,
        output_cp: u8,
        default_color: Vec3,
    },
    SetControlPointFieldToScalarExpression {
        expr_type: ScalarExprOp,
        input1: FloatExpr,
        input2: FloatExpr,
        output_cp: u8,
        out_field: u8,
        endcap: EndCapState,
    },
    RemapSpeedtoCP {
        in_cp: u8,
        out_cp: u8,
        field: u8,
        in_min: f32,
        in_max: f32,
        out_min: f32,
        out_max: f32,
    },
    SetControlPointRotation {
        cp: u8,
        local_cp: Option<u8>,
        rot_axis: VecExpr,
        rot_rate: FloatExpr,
    },
    StopAfterCPDuration {
        duration: FloatExpr,
        destroy_immediately: bool,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum ForceDef {
    AttractToControlPoint {
        cp: u8,
        force_amount: FloatExpr,
        min_distance: FloatExpr,
        falloff_power: f32,
        component_scale: Vec3,
        endcap: EndCapState,
        strength: Option<FloatExpr>,
    },
    CurlNoiseForce {
        freq: VecExpr,
        scale: VecExpr,
        offset: VecExpr,
        offset_rate: VecExpr,
        endcap: EndCapState,
        strength: Option<FloatExpr>,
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
        local_speed_min: VecExpr,
        local_speed_max: VecExpr,
        distance_bias: VecExpr,
    },
    CreateWithinBox {
        cp: u8,
        min: VecExpr,
        max: VecExpr,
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
        offset_min: VecExpr,
        offset_max: VecExpr,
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
        min: VecExpr,
        max: VecExpr,
        local_coords: bool,
        cp: u8,
    },
    VelocityRandom {
        min: VecExpr,
        max: VecExpr,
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
    Orient2DRelToCp {
        cp: u8,
        field_output: u32,
        rot_offset: f32,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct OpEntry {
    pub(crate) op: OpDef,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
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
        gravity: VecExpr,
        drag: FloatExpr,
    },
    PositionLock {
        cp: u8,
        lock_rotation: bool,
        start_time: f32,
        end_time: f32,
        jump_threshold: f32,
        scale: VecExpr,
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
    RadiusDecay {
        min_radius: f32,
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
    Spin {
        rate_deg: f32,
        min_rate_deg: f32,
        stop_time: f32,
    },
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
        rot_axis: VecExpr,
        rot_rate: FloatExpr,
        local_space: bool,
    },
    MaintainSequentialPath {
        start_cp: u8,
        end_cp: u8,
        bulge: f32,
    },
    VectorNoise {
        field: u32,
        min: Vec3,
        max: Vec3,
        scale: f32,
        additive: bool,
        offset: bool,
        anim_time_scale: f32,
    },
    RemapSpeed {
        field: u32,
        in_min: f32,
        in_max: f32,
        out_min: f32,
        out_max: f32,
        set_method: SetMethod,
        ignore_delta: bool,
    },
    RemapVelocityToVector {
        field: u32,
        scale: f32,
        normalize: bool,
    },
    SetToCp {
        cp: u8,
        offset: Vec3,
        offset_local: bool,
    },
    RemapTransformOrientationToRotations {
        cp: u8,
        rotation_offset: Vec3,
    },
    NormalLock {
        cp: u8,
    },
    SetChildControlPoints {
        first_cp: u8,
        num_cps: u8,
        set_orientation: bool,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum RendererDef {
    Sprites {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: FloatExpr,
        add_self: FloatExpr,
        orientation: OrientationType,
        animation_rate: f32,
        animation_type: AnimationType,
        animate_in_fps: bool,
        radius_scale: FloatExpr,
        alpha_scale: FloatExpr,
        alpha2_field: u32,
        hsv_shift_cp: Option<u8>,
        color_blend: Vec3,
        max_size: f32,
        start_fade_size: f32,
        end_fade_size: f32,
    },
    Ropes {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: FloatExpr,
        add_self: FloatExpr,
        orientation: OrientationType,
        radius_scale: FloatExpr,
        alpha_scale: FloatExpr,
        alpha2_field: u32,
        hsv_shift_cp: Option<u8>,
        color_blend: Vec3,
        texture_v_world_size: f32,
        texture_v_scroll_rate: f32,
    },
    Trails {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: FloatExpr,
        add_self: FloatExpr,
        animation_rate: f32,
        animation_type: AnimationType,
        animate_in_fps: bool,
        radius_scale: FloatExpr,
        alpha_scale: FloatExpr,
        alpha2_field: u32,
        hsv_shift_cp: Option<u8>,
        color_blend: Vec3,
        max_length: f32,
        min_length: f32,
        length_fade_in: f32,
        length_scale: f32,
        ignore_dt: bool,
        constrain_radius_ratio: f32,
        radius_head_taper: FloatExpr,
        radius_taper: FloatExpr,
        head_alpha_scale: FloatExpr,
        tail_alpha_scale: FloatExpr,
        forward_shift: f32,
        max_size: f32,
        start_fade_size: f32,
        end_fade_size: f32,
    },
    Models {
        models: Vec<String>,
        scale_multiplier: FloatExpr,
        component_scale: VecExpr,
        ignore_radius: bool,
        color_blend: Vec3,
        alpha_scale: FloatExpr,
        override_material: Option<String>,
        alpha_test_field: Option<u32>,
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
    pub(crate) constant_normal: Vec3,
    pub(crate) constant_radius: f32,
    pub(crate) constant_alpha: f32,
    pub(crate) constant_lifespan: f32,
    pub(crate) constant_rotation_deg: f32,
    pub(crate) constant_rot_speed_deg: f32,
    pub(crate) constant_sequence: u32,
    pub(crate) screen_space: bool,
    pub(crate) has_ropes: bool,
    pub(crate) drives_control_points: bool,
    pub(crate) pre_emission: Vec<PreEmissionDef>,
    pub(crate) emitters: Vec<EmitterEntry>,
    pub(crate) initializers: Vec<InitDef>,
    pub(crate) operators: Vec<OpEntry>,
    pub(crate) forces: Vec<ForceDef>,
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
    /// True when every pixel in the texture has constant alpha (all ~255 or all ~0).
    pub(crate) opaque_alpha: bool,
    /// True when left/right U border columns have visible pixels (> 25% alpha/luminance),
    /// indicating a tiled noise or unmasked ribbon texture that needs a cross-width edge fade.
    pub(crate) hard_u_edges: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OverrideMatMeta {
    pub(crate) tex_path: Option<String>,
    pub(crate) color: Option<Vec3>,
    pub(crate) additive: bool,
    pub(crate) translucent: bool,
    pub(crate) alpha_test: Option<f32>,
    pub(crate) double_sided: bool,
}

pub(crate) struct VpkParticleArchive {
    vpk_path: PathBuf,
    vpk: Arc<VpkArchive>,
    core_vpk: Option<Arc<VpkArchive>>,
    paths: Arc<ResourcePaths>,
    systems: HashMap<String, Option<Arc<CompiledSystem>>>,
}

impl VpkParticleArchive {
    pub(crate) fn open_default() -> Option<Self> {
        let vpk_path = crate::vpk::pak01_path()?;
        let vpk = crate::vpk::shared_pak01()?;
        Some(Self::from_vpk(vpk_path, vpk))
    }

    pub(crate) fn from_vpk(vpk_path: PathBuf, vpk: Arc<VpkArchive>) -> Self {
        let core_vpk = crate::vpk::shared_core_pak01();
        let paths = ResourcePaths::for_archive(&vpk, PathScope::Particles);
        Self {
            vpk_path,
            vpk,
            core_vpk,
            paths,
            systems: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn resource_paths(&self) -> &Arc<ResourcePaths> {
        &self.paths
    }

    fn extract_entry(&self, compiled: &str) -> Result<Vec<u8>> {
        if let Ok(bytes) = self.vpk.extract_entry(compiled) {
            return Ok(bytes);
        }
        if let Some(core) = &self.core_vpk {
            if let Ok(bytes) = core.extract_entry(compiled) {
                return Ok(bytes);
            }
        }
        Err(anyhow!("Resource {compiled} not found in citadel or core VPK"))
    }

    pub(crate) fn path_for_id(&self, id: u64) -> Option<&str> {
        self.paths.particles.get(&id).map(String::as_str)
    }

    pub(crate) fn model_path_for_id(&self, id: u64) -> Option<&str> {
        self.paths.models.get(&id).map(String::as_str)
    }

    pub(crate) fn has_cached_system_id(&self, id: u64) -> bool {
        let Some(path) = self.paths.particles.get(&id) else {
            return true;
        };
        let canonical = normalize_canonical(path);
        self.systems.contains_key(&canonical)
    }

    pub(crate) fn insert_compiled_system(&mut self, id: u64, sys: Option<Arc<CompiledSystem>>) {
        if let Some(path) = self.paths.particles.get(&id) {
            self.systems.insert(normalize_canonical(path), sys);
        }
    }

    /// Share the parsed directories and path indexes, but not compiled systems.
    pub(crate) fn clone_for_worker(&self) -> Self {
        Self {
            vpk_path: self.vpk_path.clone(),
            vpk: Arc::clone(&self.vpk),
            core_vpk: self.core_vpk.as_ref().map(Arc::clone),
            paths: Arc::clone(&self.paths),
            systems: HashMap::new(),
        }
    }

    pub(crate) fn system_by_id(&mut self, id: u64) -> Option<Arc<CompiledSystem>> {
        let path = self.paths.particles.get(&id)?.clone();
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
            let mut sys = compile_single_system(canonical, &kv, self);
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
            .extract_entry(&compiled)
            .with_context(|| format!("Extracting texture {compiled}"))?;
        let res = S2Resource::parse(bytes)?;
        let header = source2_model::vtex::VtexHeader::parse(&res)?;
        let sequences = header.sprite_sheet_sequences(&res.data).unwrap_or_default();
        // Keep flipbook sprite sheets at up to 256px and single-frame glow/noise textures at 128px
        // (16x smaller VRAM than 512px RGBA8 while staying crisp on 384x240..512x320 Grid tiles).
        let is_flipbook = sequences.iter().any(|s| s.frames.len() > 1);
        let max_dim = if is_flipbook { 256 } else { 128 };
        let mut decoded = header.decode_preview(&res.data, max_dim)?;
        // BC7 quantization can dip solid-255 alpha down to ~250, and some grayscale/glow
        // or model tint textures (e.g. generic_soul_orb.vmat) decode with constant 0 alpha.
        // Treat both as opaque_alpha (so sprites luminance-key them), and promote all-zero
        // alpha to 255 so StandardMaterial 3D model renderers don't become invisible.
        let mut min_a = 255u8;
        let mut max_a = 0u8;
        for px in decoded.rgba.chunks_exact(4) {
            min_a = min_a.min(px[3]);
            max_a = max_a.max(px[3]);
        }
        let opaque_alpha = min_a >= 245 || max_a <= 5;
        if max_a <= 5 {
            for px in decoded.rgba.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        let hard_u_edges = detect_hard_u_edges(
            &decoded.rgba,
            decoded.width,
            decoded.height,
            opaque_alpha,
        );
        Ok(DecodedParticleTexture {
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba,
            sequences,
            opaque_alpha,
            hard_u_edges,
        })
    }

    pub(crate) fn decode_model(&self, path: &str) -> Result<RenderModel> {
        let compiled = compiled_path(&normalize_canonical(path));
        source2_model::decode_model_render_model(&self.vpk_path, &compiled)
            .with_context(|| format!("Decoding particle model {compiled}"))
    }

    pub(crate) fn override_material_meta(&self, vmat_path: &str) -> OverrideMatMeta {
        let canonical = normalize_canonical(vmat_path);
        let compiled = compiled_path(&canonical);
        let tex_path = source2_model::material_color_texture(&self.vpk, &compiled).or_else(|| {
            self.core_vpk
                .as_ref()
                .and_then(|c| source2_model::material_color_texture(c, &compiled))
        });
        let Ok(kv) = self.parse_kv3_data(&canonical) else {
            return OverrideMatMeta {
                tex_path,
                ..Default::default()
            };
        };
        let mut color_tint = None;
        let mut self_illum_tint = None;
        let mut self_illum = false;
        let mut additive = false;
        let mut translucent = false;
        let mut alpha_test_flag = false;
        let mut alpha_test_ref = None;
        let mut double_sided = false;
        if let Some(params) = kv.get("m_intParams").and_then(KvValue::as_array) {
            for p in params {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                let val = p.get("m_nValue").and_then(KvValue::as_i64).unwrap_or(0);
                if val == 0 {
                    continue;
                }
                match name {
                    "F_ADDITIVE_BLEND" | "F_BLEND_MODE" => additive = true,
                    "F_TRANSLUCENT" => translucent = true,
                    "F_ALPHA_TEST" => alpha_test_flag = true,
                    "F_SELF_ILLUM" => self_illum = true,
                    "F_RENDER_BACKFACES" => double_sided = true,
                    _ => {}
                }
            }
        }
        if let Some(params) = kv.get("m_floatParams").and_then(KvValue::as_array) {
            for p in params {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                if name == "g_flAlphaTestReference" || name == "g_flAlphaTestReference1" {
                    if let Some(v) = p.get("m_flValue").and_then(kv_f32) {
                        alpha_test_ref = Some(v.clamp(0.01, 0.99));
                    }
                }
            }
        }
        if let Some(params) = kv.get("m_vectorParams").and_then(KvValue::as_array) {
            for p in params {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                match name {
                    "g_vColorTint" | "g_vColorTint1" => {
                        if let Some(v) = p.get("m_value").and_then(kv_color_rgb) {
                            color_tint = Some(v);
                        }
                    }
                    "g_vSelfIllumTint" | "g_vSelfIllumTint1" => {
                        if let Some(v) = p.get("m_value").and_then(kv_color_rgb) {
                            self_illum_tint = Some(v);
                        }
                    }
                    _ => {}
                }
            }
        }
        let color = match (color_tint, self_illum_tint) {
            (Some(c), _) if (c - Vec3::ONE).length_squared() > 1e-4 => Some(c),
            (_, Some(s)) if self_illum && (s - Vec3::ONE).length_squared() > 1e-4 => Some(s),
            (Some(c), _) => Some(c),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        };
        let alpha_test = alpha_test_flag.then(|| alpha_test_ref.unwrap_or(0.5));
        OverrideMatMeta {
            tex_path,
            color,
            additive,
            translucent,
            alpha_test,
            double_sided,
        }
    }

    fn parse_kv3_data(&self, canonical: &str) -> Result<KvValue> {
        let compiled = compiled_path(canonical);
        let bytes = self
            .extract_entry(&compiled)
            .with_context(|| format!("Extracting {compiled}"))?;
        let res = S2Resource::parse(bytes)?;
        let data = res
            .block_bytes("DATA")
            .ok_or_else(|| anyhow!("Resource {compiled} missing DATA block"))?;
        Ok(decode_kv3(data)?)
    }
}

fn compile_single_system(
    canonical: &str,
    kv: &KvValue,
    archive: &VpkParticleArchive,
) -> CompiledSystem {
    let raw_max = kv
        .get("m_nMaxParticles")
        .and_then(KvValue::as_i64)
        .unwrap_or(64)
        .clamp(0, MAX_SIM_PARTICLES as i64) as usize;
    let constant_color = kv
        .get("m_ConstantColor")
        .and_then(kv_color_rgb)
        .unwrap_or(Vec3::ONE);
    let constant_normal = kv
        .get("m_ConstantNormal")
        .and_then(kv_vec3)
        .filter(|v| v.length_squared() > 1e-6)
        .map(Vec3::normalize)
        .unwrap_or(Vec3::Z);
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
    let constant_rotation_deg = kv
        .get("m_flConstantRotation")
        .and_then(kv_f32)
        .unwrap_or(0.0);
    let constant_rot_speed_deg = kv
        .get("m_flConstantRotationSpeed")
        .and_then(kv_f32)
        .unwrap_or(0.0);
    let constant_sequence = kv
        .get("m_nConstantSequenceNumber")
        .and_then(KvValue::as_i64)
        .unwrap_or(0)
        .max(0) as u32;
    let screen_space = kv
        .get("m_bScreenSpaceEffect")
        .and_then(KvValue::as_bool)
        .unwrap_or(false);

    let mut pre_emission = Vec::new();
    for item in enabled_items(kv, "m_PreEmissionOperators") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        let endcap = parse_endcap_state(item);
        match cls {
            "C_OP_SetSingleControlPointPosition" => {
                let cp = item
                    .get("m_nCP1")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(1)
                    .clamp(0, 63) as u8;
                let set_once = item
                    .get("m_bSetOnce")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let transform_cp = item.get("m_transformInput").and_then(|t| {
                    let ty = t
                        .get("m_nType")
                        .and_then(KvValue::as_string)
                        .unwrap_or("");
                    if ty == "PT_TYPE_INVALID" {
                        None
                    } else {
                        t.get("m_nControlPoint")
                            .and_then(KvValue::as_i64)
                            .filter(|&v| (0..64).contains(&v))
                            .map(|v| v as u8)
                    }
                });
                let pos = VecExpr::parse(item.get("m_vecCP1Pos"), Vec3::new(128.0, 0.0, 0.0));
                pre_emission.push(PreEmissionDef::SetSingleControlPointPosition {
                    cp,
                    pos,
                    transform_cp,
                    set_once,
                    endcap,
                });
            }
            "C_OP_HSVShiftToCP" => {
                let color_cp = item
                    .get("m_nColorCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(60)
                    .clamp(0, 63) as u8;
                let enable_cp = item
                    .get("m_nColorGemEnableCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(61)
                    .clamp(0, 63) as u8;
                let output_cp = item
                    .get("m_nOutputCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(62)
                    .clamp(0, 63) as u8;
                let default_color = item
                    .get("m_DefaultHSVColor")
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                pre_emission.push(PreEmissionDef::HSVShiftToCP {
                    color_cp,
                    enable_cp,
                    output_cp,
                    default_color,
                });
            }
            "C_OP_SetControlPointFieldToScalarExpression" => {
                let expr_type = parse_scalar_expr_op(item.get("m_nExpression"));
                let input1 = FloatExpr::parse(item.get("m_flInput1"), 0.0);
                let input2 = FloatExpr::parse(item.get("m_flInput2"), 0.0);
                let output_cp = item
                    .get("m_nOutputCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(2)
                    .clamp(0, 63) as u8;
                let out_field = item
                    .get("m_nOutVectorField")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 2) as u8;
                pre_emission.push(PreEmissionDef::SetControlPointFieldToScalarExpression {
                    expr_type,
                    input1,
                    input2,
                    output_cp,
                    out_field,
                    endcap,
                });
            }
            "C_OP_RemapSpeedtoCP" => {
                let in_cp = item
                    .get("m_nInControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let out_raw = item
                    .get("m_nOutControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(-1);
                if (0..64).contains(&out_raw) {
                    pre_emission.push(PreEmissionDef::RemapSpeedtoCP {
                        in_cp,
                        out_cp: out_raw as u8,
                        field: item
                            .get("m_nField")
                            .and_then(KvValue::as_i64)
                            .unwrap_or(0)
                            .clamp(0, 2) as u8,
                        in_min: item.get("m_flInputMin").and_then(kv_f32).unwrap_or(0.0),
                        in_max: item.get("m_flInputMax").and_then(kv_f32).unwrap_or(1.0),
                        out_min: item.get("m_flOutputMin").and_then(kv_f32).unwrap_or(0.0),
                        out_max: item.get("m_flOutputMax").and_then(kv_f32).unwrap_or(1.0),
                    });
                }
            }
            "C_OP_SetControlPointRotation" => {
                let cp = item
                    .get("m_nCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let local_cp = item
                    .get("m_nLocalCP")
                    .and_then(KvValue::as_i64)
                    .filter(|&v| (0..64).contains(&v))
                    .map(|v| v as u8);
                let rot_axis = VecExpr::parse(item.get("m_vecRotAxis"), Vec3::Z);
                let rot_rate = FloatExpr::parse(item.get("m_flRotRate"), 180.0);
                pre_emission.push(PreEmissionDef::SetControlPointRotation {
                    cp,
                    local_cp,
                    rot_axis,
                    rot_rate,
                });
            }
            "C_OP_StopAfterCPDuration" => {
                pre_emission.push(PreEmissionDef::StopAfterCPDuration {
                    duration: FloatExpr::parse(item.get("m_flDuration"), 1.0),
                    destroy_immediately: item
                        .get("m_bDestroyImmediately")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                });
            }
            _ => {}
        }
    }

    let mut emitters = Vec::new();
    for item in enabled_items(kv, "m_Emitters") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        let endcap = parse_endcap_state(item);
        let strength = parse_op_strength(item);
        let emitter = match cls {
            "C_OP_InstantaneousEmitter" => Some(EmitterDef::Instantaneous {
                // Source 2 C_OP_InstantaneousEmitter defaults m_nParticlesToEmit to 100
                // (clamped by m_nMaxParticles during simulation).
                count: FloatExpr::parse(item.get("m_nParticlesToEmit"), 100.0),
                start_time: FloatExpr::parse(item.get("m_flStartTime"), 0.0),
            }),
            "C_OP_ContinuousEmitter" | "C_OP_NoiseEmitter" => Some(EmitterDef::Continuous {
                rate: FloatExpr::parse(item.get("m_flEmitRate"), 20.0),
                duration: FloatExpr::parse(item.get("m_flEmissionDuration"), 0.0),
                start_time: FloatExpr::parse(item.get("m_flStartTime"), 0.0),
            }),
            _ => None,
        };
        if let Some(emitter) = emitter {
            emitters.push(EmitterEntry {
                emitter,
                endcap,
                strength,
            });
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
                    local_speed_min: VecExpr::parse(
                        item.get("m_LocalCoordinateSystemSpeedMin"),
                        Vec3::ZERO,
                    ),
                    local_speed_max: VecExpr::parse(
                        item.get("m_LocalCoordinateSystemSpeedMax"),
                        Vec3::ZERO,
                    ),
                    distance_bias: VecExpr::parse(item.get("m_vecDistanceBias"), Vec3::ONE),
                });
            }
            "C_INIT_CreateWithinBox" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                initializers.push(InitDef::CreateWithinBox {
                    cp,
                    min: VecExpr::parse(item.get("m_vecMin"), Vec3::ZERO),
                    max: VecExpr::parse(item.get("m_vecMax"), Vec3::ZERO),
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
                    offset_min: VecExpr::parse(item.get("m_OffsetMin"), Vec3::ZERO),
                    offset_max: VecExpr::parse(item.get("m_OffsetMax"), Vec3::ZERO),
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
                let output_min =
                    FloatExpr::parse(item.get("m_flOutputMin"), 0.0).eval_literal(0.0);
                let output_max =
                    FloatExpr::parse(item.get("m_flOutputMax"), 1.0).eval_literal(1.0);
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
                    min: VecExpr::parse(item.get("m_vecOutputMin"), Vec3::ZERO),
                    max: VecExpr::parse(item.get("m_vecOutputMax"), Vec3::ZERO),
                    local_coords: item
                        .get("m_bLocalSpace")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                    cp,
                });
            }
            "C_INIT_VelocityRandom" => {
                initializers.push(InitDef::VelocityRandom {
                    min: VecExpr::parse(item.get("m_LocalCoordinateSystemSpeedMin"), Vec3::ZERO),
                    max: VecExpr::parse(item.get("m_LocalCoordinateSystemSpeedMax"), Vec3::ZERO),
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
            "C_INIT_Orient2DRelToCP" => {
                let cp = item
                    .get("m_nCP")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let field_output = parse_field_output(item.get("m_nFieldOutput"), 4);
                let rot_offset = item.get("m_flRotOffset").and_then(kv_f32).unwrap_or(0.0);
                initializers.push(InitDef::Orient2DRelToCp {
                    cp,
                    field_output,
                    rot_offset,
                });
            }
            _ => {}
        }
    }

    let mut operators = Vec::new();
    for item in enabled_items(kv, "m_Operators") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        let endcap = parse_endcap_state(item);
        let strength = parse_op_strength(item);
        let op = match cls {
            "C_OP_Decay" => Some(OpDef::Decay),
            "C_OP_EndCapTimedDecay" => {
                let decay_time = item.get("m_flDecayTime").and_then(kv_f32).unwrap_or(0.25);
                Some(OpDef::EndCapTimedDecay { decay_time })
            }
            "C_OP_LerpEndCapScalar" => {
                let field = parse_field_output(item.get("m_nFieldOutput"), 7);
                let output = item.get("m_flOutput").and_then(kv_f32).unwrap_or(0.0);
                let lerp_time = item.get("m_flLerpTime").and_then(kv_f32).unwrap_or(0.25);
                Some(OpDef::LerpEndCapScalar {
                    field,
                    output,
                    lerp_time,
                })
            }
            "C_OP_BasicMovement" => {
                let gravity = VecExpr::parse(item.get("m_Gravity"), Vec3::ZERO);
                let drag = FloatExpr::parse(item.get("m_fDrag"), 0.0);
                Some(OpDef::BasicMovement { gravity, drag })
            }
            "C_OP_PositionLock" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                let lock_rotation = item
                    .get("m_bLockRot")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let s_min = item.get("m_flStartTime_min").and_then(kv_f32).unwrap_or(1.0);
                let s_max = item.get("m_flStartTime_max").and_then(kv_f32).unwrap_or(s_min);
                let e_min = item.get("m_flEndTime_min").and_then(kv_f32).unwrap_or(1.0);
                let e_max = item.get("m_flEndTime_max").and_then(kv_f32).unwrap_or(e_min);
                let jump_threshold = item
                    .get("m_flJumpThreshold")
                    .and_then(kv_f32)
                    .unwrap_or(512.0);
                let scale = VecExpr::parse(item.get("m_vecScale"), Vec3::ONE);
                Some(OpDef::PositionLock {
                    cp,
                    lock_rotation,
                    start_time: 0.5 * (s_min + s_max),
                    end_time: 0.5 * (e_min + e_max),
                    jump_threshold,
                    scale,
                })
            }
            "C_OP_LockToBone" => {
                let cp = item
                    .get("m_nControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                Some(OpDef::LockToBone { cp })
            }
            "C_OP_InterpolateRadius" => Some(OpDef::InterpolateRadius {
                start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
                start_scale: item.get("m_flStartScale").and_then(kv_f32).unwrap_or(1.0),
                end_scale: item.get("m_flEndScale").and_then(kv_f32).unwrap_or(1.0),
                bias: item.get("m_flBias").and_then(kv_f32).unwrap_or(0.5),
            }),
            "C_OP_FadeInSimple" => Some(OpDef::FadeInSimple {
                fade_in_time: item.get("m_flFadeInTime").and_then(kv_f32).unwrap_or(0.25),
            }),
            "C_OP_FadeOutSimple" => Some(OpDef::FadeOutSimple {
                fade_out_time: item.get("m_flFadeOutTime").and_then(kv_f32).unwrap_or(0.25),
            }),
            "C_OP_FadeIn" => {
                let lo = item.get("m_flFadeInTimeMin").and_then(kv_f32).unwrap_or(0.25);
                let hi = item.get("m_flFadeInTimeMax").and_then(kv_f32).unwrap_or(lo);
                let proportional = item
                    .get("m_bProportional")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(true);
                Some(OpDef::FadeIn {
                    fade_in_time: 0.5 * (lo + hi),
                    proportional,
                })
            }
            "C_OP_FadeOut" => {
                let lo = item.get("m_flFadeOutTimeMin").and_then(kv_f32).unwrap_or(0.25);
                let hi = item.get("m_flFadeOutTimeMax").and_then(kv_f32).unwrap_or(lo);
                let proportional = item
                    .get("m_bProportional")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(true);
                Some(OpDef::FadeOut {
                    fade_out_time: 0.5 * (lo + hi),
                    proportional,
                })
            }
            "C_OP_AlphaDecay" => Some(OpDef::AlphaDecay {
                min_alpha: item.get("m_flMinAlpha").and_then(kv_f32).unwrap_or(0.0),
            }),
            "C_OP_RadiusDecay" => Some(OpDef::RadiusDecay {
                min_radius: item.get("m_flMinRadius").and_then(kv_f32).unwrap_or(1.0),
            }),
            "C_OP_LerpScalar" => Some(OpDef::LerpScalar {
                field: parse_field_output(item.get("m_nFieldOutput"), 3),
                output: item.get("m_flOutput").and_then(kv_f32).unwrap_or(1.0),
                start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
            }),
            "C_OP_FadeAndKill" => Some(OpDef::FadeAndKill {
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
            }),
            "C_OP_ColorInterpolate" => {
                let color_fade = item
                    .get("m_ColorFade")
                    .and_then(kv_color_rgb)
                    .unwrap_or(Vec3::ONE);
                Some(OpDef::ColorInterpolate {
                    color_fade,
                    fade_start: item.get("m_flFadeStartTime").and_then(kv_f32).unwrap_or(0.0),
                    fade_end: item.get("m_flFadeEndTime").and_then(kv_f32).unwrap_or(1.0),
                })
            }
            "C_OP_SpinUpdate" => Some(OpDef::SpinUpdate),
            "C_OP_Spin" => Some(OpDef::Spin {
                rate_deg: item
                    .get("m_nSpinRateDegrees")
                    .and_then(kv_f32)
                    .unwrap_or(0.0),
                min_rate_deg: item
                    .get("m_nSpinRateMinDegrees")
                    .and_then(kv_f32)
                    .unwrap_or(0.0),
                stop_time: item
                    .get("m_fSpinRateStopTime")
                    .and_then(kv_f32)
                    .unwrap_or(0.0),
            }),
            "C_OP_RampScalarLinearSimple" => Some(OpDef::RampScalarLinearSimple {
                field: parse_field_output(item.get("m_nField"), 3),
                rate: item.get("m_Rate").and_then(kv_f32).unwrap_or(0.0),
                start_time: item.get("m_flStartTime").and_then(kv_f32).unwrap_or(0.0),
                end_time: item.get("m_flEndTime").and_then(kv_f32).unwrap_or(1.0),
            }),
            "C_OP_RampScalarLinear" => Some(OpDef::RampScalarLinear {
                field: parse_field_output(item.get("m_nField"), 3),
                rate_min: item.get("m_RateMin").and_then(kv_f32).unwrap_or(0.0),
                rate_max: item.get("m_RateMax").and_then(kv_f32).unwrap_or(0.0),
                start_time: item.get("m_flStartTime_min").and_then(kv_f32).unwrap_or(0.0),
                end_time: item.get("m_flEndTime_max").and_then(kv_f32).unwrap_or(1.0),
            }),
            "C_OP_SetFloat" => Some(OpDef::SetFloat {
                field: parse_field_output(item.get("m_nOutputField"), 3),
                expr: FloatExpr::parse(item.get("m_InputValue"), 1.0),
                set_method: item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set),
            }),
            "C_OP_SetVec" => Some(OpDef::SetVec {
                field: parse_field_output(item.get("m_nOutputField"), 6),
                expr: VecExpr::parse(item.get("m_InputValue"), Vec3::ONE),
                set_method: item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set),
            }),
            "C_OP_ClampScalar" => Some(OpDef::ClampScalar {
                field: parse_field_output(item.get("m_nFieldOutput"), 3),
                min: FloatExpr::parse(item.get("m_flOutputMin"), 0.0).eval_literal(0.0),
                max: FloatExpr::parse(item.get("m_flOutputMax"), 1.0).eval_literal(1.0),
            }),
            "C_OP_MovementRotateParticleAroundAxis" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nCP");
                Some(OpDef::RotateAroundAxis {
                    cp,
                    rot_axis: VecExpr::parse(item.get("m_vecRotAxis"), Vec3::Z),
                    rot_rate: FloatExpr::parse(item.get("m_flRotRate"), 90.0),
                    local_space: item
                        .get("m_bLocalSpace")
                        .and_then(KvValue::as_bool)
                        .unwrap_or(false),
                })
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
                Some(OpDef::MaintainSequentialPath {
                    start_cp,
                    end_cp,
                    bulge,
                })
            }
            "C_OP_VectorNoise" => Some(OpDef::VectorNoise {
                field: parse_field_output(item.get("m_nFieldOutput"), 6),
                min: item
                    .get("m_vecOutputMin")
                    .and_then(kv_vec3)
                    .unwrap_or(Vec3::ZERO),
                max: item
                    .get("m_vecOutputMax")
                    .and_then(kv_vec3)
                    .unwrap_or(Vec3::ONE),
                scale: item.get("m_fl4NoiseScale").and_then(kv_f32).unwrap_or(0.1),
                additive: item
                    .get("m_bAdditive")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false),
                offset: item
                    .get("m_bOffset")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false),
                anim_time_scale: item
                    .get("m_flNoiseAnimationTimeScale")
                    .and_then(kv_f32)
                    .unwrap_or(0.0),
            }),
            "C_OP_RemapSpeed" => Some(OpDef::RemapSpeed {
                field: parse_field_output(item.get("m_nFieldOutput"), 3),
                in_min: item.get("m_flInputMin").and_then(kv_f32).unwrap_or(0.0),
                in_max: item.get("m_flInputMax").and_then(kv_f32).unwrap_or(1.0),
                out_min: item.get("m_flOutputMin").and_then(kv_f32).unwrap_or(0.0),
                out_max: item.get("m_flOutputMax").and_then(kv_f32).unwrap_or(1.0),
                set_method: item
                    .get("m_nSetMethod")
                    .map(SetMethod::parse)
                    .unwrap_or(SetMethod::Set),
                ignore_delta: item
                    .get("m_bIgnoreDelta")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false),
            }),
            "C_OP_RemapVelocityToVector" => Some(OpDef::RemapVelocityToVector {
                field: parse_field_output(item.get("m_nFieldOutput"), 21),
                scale: item.get("m_flScale").and_then(kv_f32).unwrap_or(1.0),
                normalize: item
                    .get("m_bNormalize")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false),
            }),
            "C_OP_SetToCP" => Some(OpDef::SetToCp {
                cp: item
                    .get("m_nControlPointNumber")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8,
                offset: item
                    .get("m_vecOffset")
                    .and_then(kv_vec3)
                    .unwrap_or(Vec3::ZERO),
                offset_local: item
                    .get("m_bOffsetLocal")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false),
            }),
            "C_OP_RemapTransformOrientationToRotations" => {
                Some(OpDef::RemapTransformOrientationToRotations {
                    cp: parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber"),
                    rotation_offset: item
                        .get("m_vecRotation")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ZERO),
                })
            }
            "C_OP_NormalLock" => Some(OpDef::NormalLock {
                cp: parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber"),
            }),
            "C_OP_SetChildControlPoints" | "C_OP_SetControlPointsToParticle" => {
                let first_cp = item
                    .get("m_nFirstControlPoint")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let num_cps = item
                    .get("m_nNumControlPoints")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(1)
                    .clamp(1, 32) as u8;
                let set_orientation = item
                    .get("m_bSetOrientation")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                Some(OpDef::SetChildControlPoints {
                    first_cp,
                    num_cps,
                    set_orientation,
                })
            }
            _ => None,
        };
        if let Some(op) = op {
            operators.push(OpEntry {
                op,
                endcap,
                strength,
            });
        }
    }

    let mut forces = Vec::new();
    for item in enabled_items(kv, "m_ForceGenerators") {
        let cls = item.get("_class").and_then(KvValue::as_string).unwrap_or("");
        let endcap = parse_endcap_state(item);
        let strength = parse_op_strength(item);
        match cls {
            "C_OP_AttractToControlPoint" => {
                let cp = parse_transform_cp(item, "m_TransformInput", "m_nControlPointNumber");
                forces.push(ForceDef::AttractToControlPoint {
                    cp,
                    force_amount: FloatExpr::parse(item.get("m_fForceAmount"), 100.0),
                    min_distance: FloatExpr::parse(item.get("m_fMinimumDistance"), 0.0),
                    falloff_power: item.get("m_fFalloffPower").and_then(kv_f32).unwrap_or(2.0),
                    component_scale: item
                        .get("m_vecComponentScale")
                        .and_then(kv_vec3)
                        .unwrap_or(Vec3::ONE),
                    endcap,
                    strength,
                });
            }
            "C_OP_CurlNoiseForce" => {
                forces.push(ForceDef::CurlNoiseForce {
                    freq: VecExpr::parse(item.get("m_vecNoiseFreq"), Vec3::splat(0.02)),
                    scale: VecExpr::parse(item.get("m_vecNoiseScale"), Vec3::splat(1000.0)),
                    offset: VecExpr::parse(item.get("m_vecOffset"), Vec3::ZERO),
                    offset_rate: VecExpr::parse(item.get("m_vecOffsetRate"), Vec3::ZERO),
                    endcap,
                    strength,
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
                let mut textures = parse_texture_inputs(item);
                let mut projected_additive = false;
                let mut projected_tint = None;
                if textures.is_empty() && cls == "C_OP_RenderProjected" {
                    let vmat_path = item
                        .get("m_vecProjectedMaterials")
                        .and_then(KvValue::as_array)
                        .and_then(|arr| {
                            arr.iter().find_map(|entry| {
                                entry.get("m_hMaterial").and_then(KvValue::as_string)
                            })
                        })
                        .or_else(|| {
                            item.get("m_hProjectedMaterial")
                                .and_then(KvValue::as_string)
                        })
                        .filter(|s| !s.is_empty());
                    if let Some(vmat) = vmat_path {
                        let meta = archive.override_material_meta(vmat);
                        if let Some(tex_path) = meta.tex_path {
                            textures.push(TextureInput {
                                path: normalize_canonical(&tex_path),
                                gradient_stops: None,
                                channels: ChannelMix::Rgba,
                                blend_mode: TextureBlendMode::Multiply,
                                blend: 1.0,
                                uv_scale: [1.0, 1.0],
                                uv_offset: [FloatExpr::literal(0.0), FloatExpr::literal(0.0)],
                                uv_rotation_deg: 0.0,
                                is_uv_distortion: false,
                            });
                            projected_additive = meta.additive;
                            projected_tint = meta.color;
                        }
                    }
                }
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = if projected_additive {
                    BlendMode::Add
                } else {
                    parse_blend_mode(item)
                };
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0);
                let orientation = if cls == "C_OP_RenderProjected" {
                    OrientationType::WorldZAligned
                } else {
                    parse_orientation(item)
                };
                let animation_rate = item
                    .get("m_flAnimationRate")
                    .and_then(kv_f32)
                    .unwrap_or(0.1);
                let animation_type = parse_animation_type(item);
                let animate_in_fps = item
                    .get("m_bAnimateInFPS")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0);
                let alpha2_field = parse_field_output(item.get("m_nAlpha2Field"), 16);
                let hsv_shift_cp = parse_optional_cp(item.get("m_nHSVShiftControlPoint"));
                let mut color_blend =
                    VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE);
                if let Some(ptint) = projected_tint {
                    color_blend *= ptint;
                }
                if let Some(lut_tint) = parse_color_lookup_tint(item) {
                    color_blend *= lut_tint;
                }
                let max_size =
                    FloatExpr::parse(item.get("m_flMaxSize"), 5000.0).eval_literal(5000.0);
                let start_fade_size = FloatExpr::parse(item.get("m_flStartFadeSize"), 1e8)
                    .eval_literal(1e8);
                let end_fade_size = FloatExpr::parse(item.get("m_flEndFadeSize"), 2e8)
                    .eval_literal(2e8);
                renderers.push(RendererDef::Sprites {
                    textures,
                    blend_mode,
                    overbright,
                    add_self,
                    orientation,
                    animation_rate,
                    animation_type,
                    animate_in_fps,
                    radius_scale,
                    alpha_scale,
                    alpha2_field,
                    hsv_shift_cp,
                    color_blend,
                    max_size,
                    start_fade_size,
                    end_fade_size,
                });
            }
            "C_OP_RenderRopes" => {
                if item.get("m_bRefract").and_then(KvValue::as_bool) == Some(true) {
                    continue;
                }
                let textures = parse_texture_inputs(item);
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = parse_blend_mode(item);
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0);
                let orientation = parse_orientation(item);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0);
                let alpha2_field = parse_field_output(item.get("m_nAlpha2Field"), 16);
                let hsv_shift_cp = parse_optional_cp(item.get("m_nHSVShiftControlPoint"));
                let mut color_blend =
                    VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE);
                if let Some(lut_tint) = parse_color_lookup_tint(item) {
                    color_blend *= lut_tint;
                }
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
                    alpha2_field,
                    hsv_shift_cp,
                    color_blend,
                    texture_v_world_size,
                    texture_v_scroll_rate,
                });
            }
            "C_OP_RenderTrails" => {
                if item.get("m_bRefract").and_then(KvValue::as_bool) == Some(true) {
                    continue;
                }
                let textures = parse_texture_inputs(item);
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = parse_blend_mode(item);
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0);
                let alpha2_field = parse_field_output(item.get("m_nAlpha2Field"), 16);
                let hsv_shift_cp = parse_optional_cp(item.get("m_nHSVShiftControlPoint"));
                let mut color_blend =
                    VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE);
                if let Some(lut_tint) = parse_color_lookup_tint(item) {
                    color_blend *= lut_tint;
                }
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
                let length_scale = item
                    .get("m_flLengthScale")
                    .and_then(kv_f32)
                    .unwrap_or(1.0)
                    .max(0.0);
                let ignore_dt = item
                    .get("m_bIgnoreDT")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let constrain_radius_ratio = item
                    .get("m_flConstrainRadiusToLengthRatio")
                    .and_then(kv_f32)
                    .unwrap_or(1.0)
                    .max(0.0);
                let radius_head_taper = FloatExpr::parse(item.get("m_flRadiusHeadTaper"), 1.0);
                let radius_taper = FloatExpr::parse(item.get("m_flRadiusTaper"), 1.0);
                let head_alpha_scale = FloatExpr::parse(item.get("m_flHeadAlphaScale"), 1.0);
                let tail_alpha_scale = FloatExpr::parse(item.get("m_flTailAlphaScale"), 1.0);
                let forward_shift = item
                    .get("m_flForwardShift")
                    .and_then(kv_f32)
                    .unwrap_or(0.0)
                    .clamp(-1.0, 1.0);
                let animation_rate = item
                    .get("m_flAnimationRate")
                    .and_then(kv_f32)
                    .unwrap_or(0.1);
                let animation_type = parse_animation_type(item);
                let animate_in_fps = item
                    .get("m_bAnimateInFPS")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let max_size =
                    FloatExpr::parse(item.get("m_flMaxSize"), 5000.0).eval_literal(5000.0);
                let start_fade_size = FloatExpr::parse(item.get("m_flStartFadeSize"), 1e8)
                    .eval_literal(1e8);
                let end_fade_size = FloatExpr::parse(item.get("m_flEndFadeSize"), 2e8)
                    .eval_literal(2e8);
                renderers.push(RendererDef::Trails {
                    textures,
                    blend_mode,
                    overbright,
                    add_self,
                    animation_rate,
                    animation_type,
                    animate_in_fps,
                    radius_scale,
                    alpha_scale,
                    alpha2_field,
                    hsv_shift_cp,
                    color_blend,
                    max_length,
                    min_length,
                    length_fade_in,
                    length_scale,
                    ignore_dt,
                    constrain_radius_ratio,
                    radius_head_taper,
                    radius_taper,
                    head_alpha_scale,
                    tail_alpha_scale,
                    forward_shift,
                    max_size,
                    start_fade_size,
                    end_fade_size,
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
                let scale_multiplier = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0);
                let component_scale = VecExpr::parse(item.get("m_vecComponentScale"), Vec3::ONE);
                let ignore_radius = item
                    .get("m_bIgnoreRadius")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(false);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0);
                let color_blend =
                    VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE);
                let override_material = item
                    .get("m_hOverrideMaterial")
                    .and_then(KvValue::as_string)
                    .filter(|s| !s.is_empty())
                    .map(normalize_canonical);
                let alpha_test_field = item
                    .get("m_MaterialVars")
                    .and_then(KvValue::as_array)
                    .and_then(|arr| {
                        arr.iter().find_map(|v| {
                            let var = v.get("m_strVariable").and_then(KvValue::as_string)?;
                            (var == "$ALPHATEST").then(|| {
                                parse_field_output(v.get("m_nVariableField"), 26)
                            })
                        })
                    });
                renderers.push(RendererDef::Models {
                    models,
                    scale_multiplier,
                    component_scale,
                    ignore_radius,
                    color_blend,
                    alpha_scale,
                    override_material,
                    alpha_test_field,
                });
            }
            _ => {}
        }
    }

    let has_ropes = renderers
        .iter()
        .any(|r| matches!(r, RendererDef::Ropes { .. }));
    let drives_control_points = operators
        .iter()
        .any(|entry| matches!(entry.op, OpDef::SetChildControlPoints { .. }));

    CompiledSystem {
        path: canonical.to_owned(),
        max_particles: raw_max,
        constant_color,
        constant_normal,
        constant_radius,
        constant_alpha,
        constant_lifespan,
        constant_rotation_deg,
        constant_rot_speed_deg,
        constant_sequence,
        screen_space,
        has_ropes,
        drives_control_points,
        pre_emission,
        emitters,
        initializers,
        operators,
        forces,
        renderers,
        children: Vec::new(),
    }
}

impl FloatExpr {
    pub(crate) fn eval_literal(&self, default: f32) -> f32 {
        match self.source {
            super::expr::FloatSource::Literal(v) => v,
            super::expr::FloatSource::RandomUniform(lo, hi)
            | super::expr::FloatSource::RandomBiased { lo, hi, .. } => 0.5 * (lo + hi),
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

fn parse_endcap_state(item: &KvValue) -> EndCapState {
    match item.get("m_nOpEndCapState") {
        Some(KvValue::String(s)) => match s.as_str() {
            "PARTICLE_ENDCAP_ENDCAP_ON" => EndCapState::EndCapOn,
            "PARTICLE_ENDCAP_ENDCAP_OFF" => EndCapState::EndCapOff,
            _ => EndCapState::Always,
        },
        Some(KvValue::Int(1)) | Some(KvValue::UInt(1)) => EndCapState::EndCapOn,
        Some(KvValue::Int(0)) | Some(KvValue::UInt(0)) => EndCapState::EndCapOff,
        _ => EndCapState::Always,
    }
}

fn parse_op_strength(item: &KvValue) -> Option<FloatExpr> {
    let raw = item.get("m_flOpStrength")?;
    let expr = FloatExpr::parse(Some(raw), 1.0);
    if matches!(expr.source, super::expr::FloatSource::Literal(v) if (v - 1.0).abs() < 1e-4)
        && matches!(expr.map, super::expr::FloatMap::Direct)
    {
        return None;
    }
    Some(expr)
}

fn parse_scalar_expr_op(v: Option<&KvValue>) -> ScalarExprOp {
    match v.and_then(KvValue::as_string).unwrap_or("") {
        "SCALAR_EXPRESSION_SUBTRACT" => ScalarExprOp::Subtract,
        "SCALAR_EXPRESSION_MUL" => ScalarExprOp::Mul,
        "SCALAR_EXPRESSION_DIVIDE" => ScalarExprOp::Divide,
        "SCALAR_EXPRESSION_INPUT_1" => ScalarExprOp::Input1,
        "SCALAR_EXPRESSION_MIN" => ScalarExprOp::Min,
        "SCALAR_EXPRESSION_MAX" => ScalarExprOp::Max,
        "SCALAR_EXPRESSION_MOD" => ScalarExprOp::Mod,
        "SCALAR_EXPRESSION_EQUAL" => ScalarExprOp::Equal,
        "SCALAR_EXPRESSION_GT" => ScalarExprOp::Gt,
        "SCALAR_EXPRESSION_LT" => ScalarExprOp::Lt,
        _ => ScalarExprOp::Add,
    }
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

fn parse_optional_cp(v: Option<&KvValue>) -> Option<u8> {
    let i = v?.as_i64()?;
    if (0..64).contains(&i) {
        Some(i as u8)
    } else {
        None
    }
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

fn parse_animation_type(item: &KvValue) -> AnimationType {
    match item.get("m_nAnimationType") {
        Some(KvValue::String(s)) => match s.as_str() {
            "ANIMATION_TYPE_FIT_LIFETIME" => AnimationType::FitLifetime,
            "ANIMATION_TYPE_MANUAL_FRAMES" => AnimationType::ManualFrames,
            _ => AnimationType::FixedRate,
        },
        Some(KvValue::Int(1)) | Some(KvValue::UInt(1)) => AnimationType::FitLifetime,
        Some(KvValue::Int(2)) | Some(KvValue::UInt(2)) => AnimationType::ManualFrames,
        _ => AnimationType::FixedRate,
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

fn parse_texture_blend_mode(entry: &KvValue) -> TextureBlendMode {
    match entry
        .get("m_nTextureBlendMode")
        .and_then(KvValue::as_string)
        .unwrap_or("")
    {
        "SPRITECARD_TEXTURE_BLEND_MOD2X" => TextureBlendMode::Mod2x,
        "SPRITECARD_TEXTURE_BLEND_REPLACE" => TextureBlendMode::Replace,
        "SPRITECARD_TEXTURE_BLEND_ADD" => TextureBlendMode::Add,
        "SPRITECARD_TEXTURE_BLEND_SUBTRACT" => TextureBlendMode::Subtract,
        _ => TextureBlendMode::Multiply,
    }
}

fn parse_gradient_stops(entry: &KvValue) -> Vec<GradientStop> {
    let mut stops = Vec::new();
    let arr = entry
        .get("m_Gradient")
        .and_then(|g| g.get("m_Stops").or(Some(g)))
        .and_then(KvValue::as_array);
    if let Some(arr) = arr {
        for s in arr {
            let pos = s
                .get("m_flPosition")
                .and_then(kv_f32)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let col_val = s.get("m_Color").or_else(|| s.get("m_vColor"));
            let mut rgba = [255u8; 4];
            if let Some(c) = col_val.and_then(KvValue::as_array) {
                for (i, out) in rgba.iter_mut().enumerate() {
                    if let Some(v) = c.get(i).and_then(kv_f32) {
                        let f = if v > 1.0 { v / 255.0 } else { v };
                        *out = (f.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
                if c.len() == 3 {
                    // CColorGradient stores RGB (grayscale gradients use RGB luminance as alpha).
                    rgba[3] = rgba[0].max(rgba[1]).max(rgba[2]);
                }
            }
            stops.push(GradientStop { pos, color: rgba });
        }
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if stops.is_empty() {
        // Fallback smooth edge-fade gradient (0 -> 1 -> 0) if KV3 stops were empty.
        stops.push(GradientStop {
            pos: 0.0,
            color: [0, 0, 0, 0],
        });
        stops.push(GradientStop {
            pos: 0.5,
            color: [255, 255, 255, 255],
        });
        stops.push(GradientStop {
            pos: 1.0,
            color: [0, 0, 0, 0],
        });
    }
    stops
}

fn gradient_cache_key(stops: &[GradientStop]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for s in stops {
        s.pos.to_bits().hash(&mut h);
        s.color.hash(&mut h);
    }
    format!("__gradient__:{:016x}", h.finish())
}

/// Extract a representative chromatic tint from an enabled
/// `SPRITECARD_TEXTURE_1D_COLOR_LOOKUP` gradient (e.g. `spirit_xp_earned_soul.vpcf`,
/// which leaves `m_ConstantColor` white and tints through a 1D LUT).
/// Grayscale alpha/value LUTs (chroma <= 0.15) are ignored.
fn parse_color_lookup_tint(item: &KvValue) -> Option<Vec3> {
    let arr = item.get("m_vecTexturesInput")?.as_array()?;
    for entry in arr {
        if entry.get("m_bEnabled").and_then(KvValue::as_bool) == Some(false) {
            continue;
        }
        let ty = entry
            .get("m_nTextureType")
            .and_then(KvValue::as_string)
            .unwrap_or("");
        if ty != "SPRITECARD_TEXTURE_1D_COLOR_LOOKUP" {
            continue;
        }
        if entry
            .get("m_bReplaceTextureWithGradient")
            .and_then(KvValue::as_bool)
            != Some(true)
        {
            continue;
        }
        let stops = parse_gradient_stops(entry);
        let mut best: Option<(f32, Vec3)> = None;
        for s in stops {
            let r = f32::from(s.color[0]) / 255.0;
            let g = f32::from(s.color[1]) / 255.0;
            let b = f32::from(s.color[2]) / 255.0;
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            if chroma > 0.15 && best.is_none_or(|(bc, _)| chroma > bc) {
                best = Some((chroma, Vec3::new(r, g, b)));
            }
        }
        if let Some((_, c)) = best {
            return Some(c);
        }
    }
    None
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
            let use_gradient = entry
                .get("m_bReplaceTextureWithGradient")
                .and_then(KvValue::as_bool)
                .unwrap_or(false);

            let (norm_path, gradient_stops) = if use_gradient {
                let stops = parse_gradient_stops(entry);
                let key = gradient_cache_key(&stops);
                (key, Some(stops))
            } else {
                let Some(path) = entry
                    .get("m_hTexture")
                    .and_then(KvValue::as_string)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let norm = normalize_canonical(path);
                // Keep vignette/alpha masks even if named `mask_vignette_warp.vtex`.
                if norm.contains("warp_noise")
                    || norm.contains("refract")
                    || (norm.contains("_warp.") && !norm.contains("mask"))
                {
                    continue;
                }
                (norm, None)
            };

            let channels = match entry
                .get("m_nTextureChannels")
                .and_then(KvValue::as_string)
                .unwrap_or("")
            {
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB" => ChannelMix::Rgb,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_A" => ChannelMix::Alpha,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_A_RGBALPHA" => ChannelMix::AlphaOrLum,
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RALPHA" | "SPRITECARD_TEXTURE_CHANNEL_MIX_R" => {
                    ChannelMix::RedAsAlpha
                }
                "SPRITECARD_TEXTURE_CHANNEL_MIX_GALPHA" | "SPRITECARD_TEXTURE_CHANNEL_MIX_G" => {
                    ChannelMix::GreenAsAlpha
                }
                "SPRITECARD_TEXTURE_CHANNEL_MIX_BALPHA" | "SPRITECARD_TEXTURE_CHANNEL_MIX_B" => {
                    ChannelMix::BlueAsAlpha
                }
                "SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA_RGBALPHA"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A"
                | "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A_RGBALPHA" => ChannelMix::RgbAlpha,
                _ => ChannelMix::Rgba,
            };
            let blend_mode = parse_texture_blend_mode(entry);
            let blend = FloatExpr::parse(entry.get("m_flTextureBlend"), 1.0)
                .eval_literal(1.0)
                .clamp(0.0, 1.0);
            let ctrl = entry.get("m_TextureControls");
            let uv_scale = [
                FloatExpr::parse(ctrl.and_then(|c| c.get("m_flFinalTextureScaleU")), 1.0)
                    .eval_literal(1.0),
                FloatExpr::parse(ctrl.and_then(|c| c.get("m_flFinalTextureScaleV")), 1.0)
                    .eval_literal(1.0),
            ];
            let uv_offset = [
                FloatExpr::parse(ctrl.and_then(|c| c.get("m_flFinalTextureOffsetU")), 0.0),
                FloatExpr::parse(ctrl.and_then(|c| c.get("m_flFinalTextureOffsetV")), 0.0),
            ];
            let uv_rotation_deg = FloatExpr::parse(
                ctrl.and_then(|c| c.get("m_flFinalTextureUVRotation")),
                0.0,
            )
            .eval_literal(0.0);
            out.push(TextureInput {
                path: norm_path,
                gradient_stops,
                channels,
                blend_mode,
                blend,
                uv_scale,
                uv_offset,
                uv_rotation_deg,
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
            gradient_stops: None,
            channels: ChannelMix::Rgba,
            blend_mode: TextureBlendMode::Multiply,
            blend: 1.0,
            uv_scale: [1.0, 1.0],
            uv_offset: [FloatExpr::literal(0.0), FloatExpr::literal(0.0)],
            uv_rotation_deg: 0.0,
            is_uv_distortion: false,
        });
    }
    out
}

/// Select up to two active (non-UV-distortion) texture layers for the 2-texture shader.
/// If a renderer has 3+ layers (e.g. diffuse + tiled noise + gradient/vignette mask),
/// prefer keeping the gradient or vignette/mask layer as `t1` so the sprite does not lose
/// its soft edge mask and turn into a hard rectangle.
pub(crate) fn select_active_textures(textures: &[TextureInput]) -> (Option<&TextureInput>, Option<&TextureInput>) {
    let active: Vec<&TextureInput> = textures.iter().filter(|t| !t.is_uv_distortion).collect();
    let Some(&t0) = active.first() else {
        return (None, None);
    };
    if active.len() <= 2 {
        return (Some(t0), active.get(1).copied());
    }
    // Prefer a gradient or vignette/mask layer from tail layers if layer 1 is just noise.
    let mask_pick = active[1..]
        .iter()
        .rev()
        .find(|t| {
            t.gradient_stops.is_some()
                || t.path.contains("vignette")
                || t.path.contains("mask")
                || t.path.contains("gradient")
        })
        .copied();
    (Some(t0), mask_pick.or_else(|| active.get(1).copied()))
}

fn detect_hard_u_edges(rgba: &[u8], width: u32, height: u32, opaque_alpha: bool) -> bool {
    if width < 2 || height == 0 {
        return false;
    }
    let steps = height.min(16);
    for s in 0..steps {
        let y = ((s * (height - 1)) / steps.saturating_sub(1).max(1)).min(height - 1);
        for x in [0u32, width - 1] {
            let i = ((y * width + x) * 4) as usize;
            if i + 3 >= rgba.len() {
                continue;
            }
            let vis = if opaque_alpha {
                rgba[i].max(rgba[i + 1]).max(rgba[i + 2])
            } else {
                rgba[i + 3]
            };
            if vis > 64 {
                return true;
            }
        }
    }
    false
}

pub(crate) fn normalize_canonical(path: &str) -> String {
    crate::vpk::normalize_canonical(path)
}

fn compiled_path(canonical: &str) -> String {
    crate::vpk::compiled_path(canonical)
}
