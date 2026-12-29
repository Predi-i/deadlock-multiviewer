use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    hash::{Hash, Hasher},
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
    PointAtCp {
        input: u8,
        output: u8,
        amount: FloatExpr,
        planar: bool,
        avoid_pole: bool,
        away: bool,
        endcap: EndCapState,
    },
    SetSingleControlPointPosition {
        cp: u8,
        pos: VecExpr,
        transform_cp: Option<u8>,
        set_once: bool,
        scope_repeated: bool,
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
        second: bool,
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
    RemapInitialDirectionToNormal {
        cp: u8,
        rotation: bevy::math::Mat3,
        normalize: bool,
        scale: f32,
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

#[derive(Clone, Copy, Debug)]
pub(crate) struct VectorCpTerm {
    pub(crate) index: u8,
    pub(crate) offset: Vec3,
    pub(crate) local: bool,
    pub(crate) scale: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct CalculateVector {
    pub(crate) start: Vec3,
    pub(crate) output_scale: Vec3,
    pub(crate) output: u32,
    pub(crate) cp_terms: [Option<VectorCpTerm>; 2],
    pub(crate) field_terms: [Option<(u32, f32)>; 2],
}

impl CalculateVector {
    fn parse(item: &KvValue) -> Option<Self> {
        let scalar = |name, default| item.get(name).and_then(kv_f32).unwrap_or(default);
        let vector = |name, default| item.get(name).and_then(kv_vec3).unwrap_or(default);
        let cp = |name, scale: f32| -> Option<Option<VectorCpTerm>> {
            if scale == 0.0 {
                return Some(None);
            }
            let reference = item.get(name);
            let i = reference.and_then(|v| v.as_i64().or_else(||
                v.get("m_controlPointNameString").and_then(KvValue::as_i64)
            )).unwrap_or(0);
            if i == -1 {
                return Some(None);
            }
            if !(0..64).contains(&i) || !scale.is_finite() {
                return None;
            }
            let offset = reference.and_then(|v| v.get("m_vOffsetFromControlPoint"))
                .and_then(kv_vec3).unwrap_or(Vec3::ZERO);
            offset.is_finite().then_some(Some(VectorCpTerm {
                index: i as u8,
                offset,
                local: reference.and_then(|v| v.get("m_bOffsetInLocalSpace"))
                    .and_then(KvValue::as_bool) == Some(true),
                scale,
            }))
        };
        let is_supported = |field| matches!(field, 0 | 2 | 6 | 21);
        let field = |name, scale: f32| -> Option<Option<(u32, f32)>> {
            if scale == 0.0 {
                return Some(None);
            }
            let f = parse_field_output(item.get(name), 0);
            (scale.is_finite() && is_supported(f)).then_some(Some((f, scale)))
        };
        let start = vector("m_vStartValue", Vec3::ZERO);
        let output_scale = vector("m_vFinalOutputScale", Vec3::ONE);
        let output = parse_field_output(item.get("m_nFieldOutput"), 21);
        if !is_supported(output) || !start.is_finite() || !output_scale.is_finite() {
            return None;
        }
        Some(Self {
            start, output_scale, output,
            cp_terms: [cp("m_nControlPointInput1", scalar("m_flControlPointScale1", -1.0))?,
                       cp("m_nControlPointInput2", scalar("m_flControlPointScale2", 0.0))?],
            field_terms: [field("m_nFieldInput1", scalar("m_flInputScale1", 1.0))?,
                          field("m_nFieldInput2", scalar("m_flInputScale2", 0.0))?],
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OpEntry {
    pub(crate) op: OpDef,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
}

#[derive(Clone, Debug)]
pub(crate) enum OpDef {
    CalculateVector(Box<CalculateVector>),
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
        // Exact position-only subset; previous approximation remains until
        // all CP consumers use the same child-local frame.
        scoped_group: Option<i32>,
    },
    SetControlPointsToParticle {
        first_cp: u8,
        num_cps: u8,
        set_orientation: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CableStyle {
    pub(crate) repeats_per_segment: f32,
    pub(crate) repeats_circumference: f32,
}

#[derive(Clone, Debug)]
pub(crate) enum RendererDef {
    Light {
        omni2: bool,
        // Omni2: authored lumens, range in Source units, skirt.
        // Standard: scalar intensity, particle-radius multiplier, falloff linearity.
        intensity: FloatExpr,
        radius_scale: FloatExpr,
        falloff: FloatExpr,
        color_blend: Vec3,
    },
    Sprites {
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: FloatExpr,
        add_self: FloatExpr,
        #[allow(dead_code)]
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
        cable: Option<CableStyle>,
        textures: Vec<TextureInput>,
        blend_mode: BlendMode,
        overbright: FloatExpr,
        add_self: FloatExpr,
        #[allow(dead_code)]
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

/// Inputs of our compiled CPU draw collector, not a census of unimplemented
/// authored shader modes. Root-render reuse is valid only for the zero-use case.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RendererCpUse {
    pub(crate) positions: u64,
    pub(crate) speeds: u64,
    pub(crate) native_pins: bool,
}

#[cfg(test)]
impl RendererCpUse {
    pub(crate) fn can_reuse_root_after_position_scope(self) -> bool {
        self == Self::default()
    }

    fn extend(&mut self, (positions, speeds): (u64, u64)) {
        self.positions |= positions;
        self.speeds |= speeds;
    }

    fn include_hsv(&mut self, cp: Option<u8>) {
        if let Some(cp) = cp {
            self.positions |= 1u64 << cp.min(63);
        }
    }
}

impl RendererDef {
    #[cfg(test)]
    pub(crate) fn cp_use_in_draw_collector(&self) -> RendererCpUse {
        let mut uses = RendererCpUse::default();
        // Keep this next to descriptors consumed by render.rs and render/lights.rs.
        // Overclassifying an eval_literal input is safe: never ignore an expression
        // evaluated against particle ctx in another branch of the same renderer.
        match self {
            Self::Sprites { overbright, add_self, radius_scale, alpha_scale, hsv_shift_cp, .. }
            | Self::Ropes { overbright, add_self, radius_scale, alpha_scale, hsv_shift_cp, .. } => {
                for exp in [overbright, add_self, radius_scale, alpha_scale] {
                    uses.extend(exp.render_cp_reads());
                }
                uses.include_hsv(*hsv_shift_cp);
                uses.native_pins = matches!(self, Self::Ropes { cable: Some(_), .. });
            }
            Self::Trails { overbright, add_self, radius_scale, alpha_scale, hsv_shift_cp,
                radius_head_taper, radius_taper, head_alpha_scale, tail_alpha_scale, .. } => {
                for exp in [overbright, add_self, radius_scale, alpha_scale,
                    radius_head_taper, radius_taper, head_alpha_scale, tail_alpha_scale] {
                    uses.extend(exp.render_cp_reads());
                }
                uses.include_hsv(*hsv_shift_cp);
            }
            Self::Light { intensity, radius_scale, falloff, .. } => {
                for exp in [intensity, radius_scale, falloff] {
                    uses.extend(exp.render_cp_reads());
                }
            }
            Self::Models { scale_multiplier, component_scale, alpha_scale, .. } => {
                uses.extend(scale_multiplier.render_cp_reads());
                uses.extend(component_scale.render_cp_reads());
                uses.extend(alpha_scale.render_cp_reads());
            }
        }
        uses
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChildSystemDef {
    pub(crate) system: Arc<CompiledSystem>,
    pub(crate) delay: f32,
    pub(crate) end_cap: bool,
    /// Authored zero delay and no endcap before normalization or defaults.
    pub(crate) authored_immediate_edge: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct PerChildPoint {
    pub(crate) group: i32,
    pub(crate) cp: u8,
    pub(crate) count: Option<usize>,
    pub(crate) first: FloatExpr,
    pub(crate) increment: FloatExpr,
    pub(crate) velocity: bool,
    pub(crate) orientation: u32,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RopeRules {
    pub(crate) unsupported_pin: bool,
    pub(crate) pins: Vec<ParticlePin>,
    pub(crate) springs: Vec<RopeSpring>,
}

#[derive(Clone, Debug)]
pub(crate) struct ParticlePin {
    pub(crate) cp: u8,
    pub(crate) from_end: bool,
    pub(crate) number: FloatExpr,
    pub(crate) local: bool,
    pub(crate) offset: VecExpr,
    pub(crate) interpolation: FloatExpr,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
}

#[derive(Clone, Debug)]
pub(crate) struct RopeSpring {
    pub(crate) initial: FloatExpr,
    pub(crate) rest: FloatExpr,
    pub(crate) min: FloatExpr,
    pub(crate) max: FloatExpr,
    pub(crate) scale: f32,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
}

#[derive(Clone, Debug)]
pub(crate) struct DistanceConstraint {
    pub(crate) cp: u8,
    pub(crate) global: bool,
    pub(crate) center: VecExpr,
    pub(crate) min: FloatExpr,
    pub(crate) max: FloatExpr,
    pub(crate) endcap: EndCapState,
    pub(crate) strength: Option<FloatExpr>,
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
    pub(crate) constant_second_sequence: u32,
    pub(crate) screen_space: bool,
    pub(crate) has_ropes: bool,
    pub(crate) drives_control_points: bool,
    /// A single enabled raw emitter proves one unconditional birth at local age zero.
    /// This alone proves neither an active route nor a drawable model.
    pub(crate) authored_immediate_single_birth: bool,
    pub(crate) group: i32,
    pub(crate) per_child: Vec<PerChildPoint>,
    pub(crate) pre_emission: Vec<PreEmissionDef>,
    pub(crate) emitters: Vec<EmitterEntry>,
    pub(crate) initializers: Vec<InitDef>,
    pub(crate) operators: Vec<OpEntry>,
    pub(crate) forces: Vec<ForceDef>,
    pub(crate) distances: Vec<DistanceConstraint>,
    pub(crate) rope: Option<Box<RopeRules>>,
    pub(crate) renderers: Vec<RendererDef>,
    pub(crate) children: Vec<ChildSystemDef>,
}

impl CompiledSystem {
    pub(crate) fn has_visuals(&self) -> bool {
        !self.renderers.is_empty() || self.children.iter().any(|c| c.system.has_visuals())
    }
}

/// Narrow structural witness: one ready, unscoped, one-particle model leaf.
pub(crate) fn model_bootstrap_leaf(root: &CompiledSystem) -> Option<(usize, &str)> {
    fn visit<'a>(
        def: &'a CompiledSystem,
        delayed_or_end_cap: bool,
        slot: &mut usize,
        found: &mut Option<(usize, &'a str)>,
    ) -> Option<()> {
        if !def.per_child.is_empty()
            || def.pre_emission.iter().any(|op| matches!(op, PreEmissionDef::StopAfterCPDuration { .. }))
        {
            return None;
        }
        let admitted = !def.pre_emission.is_empty()
            || ((!def.renderers.is_empty() || def.drives_control_points)
                && !def.screen_space && def.max_particles > 0);
        let index = *slot;
        *slot += usize::from(admitted);
        for renderer in &def.renderers {
            let RendererDef::Models { models, .. } = renderer else { continue };
            if found.is_some() || !admitted || def.screen_space || def.max_particles == 0
                || delayed_or_end_cap
                || !def.children.is_empty()
                || models.len() != 1
                || !def.authored_immediate_single_birth
            {
                return None;
            }
            *found = Some((index, models[0].as_str()));
        }
        for child in &def.children {
            visit(
                &child.system,
                delayed_or_end_cap || !child.authored_immediate_edge
                    || child.delay != 0. || child.end_cap,
                slot,
                found,
            )?;
        }
        Some(())
    }
    let mut slot = 0;
    let mut found = None;
    visit(root, false, &mut slot, &mut found)?;
    found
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

type StoredModelBootstrap = (usize, Box<str>);

#[derive(Default)]
struct ProjectileModelBootstraps(HashMap<u64, Option<StoredModelBootstrap>>);

impl ProjectileModelBootstraps {
    fn get_or_compute(
        &mut self,
        resource: u64,
        compute: impl FnOnce() -> Option<Option<StoredModelBootstrap>>,
    ) -> Option<(usize, &str)> {
        let stored = match self.0.entry(resource) {
            Entry::Occupied(entry) => entry.into_mut(),
            // The outer None is not loaded, the inner None is loaded but
            // ineligible. Cache only the latter, not an async/cold miss.
            Entry::Vacant(entry) => entry.insert(compute()?),
        };
        stored.as_ref().map(|(index, path)| (*index, path.as_ref()))
    }

    fn invalidate(&mut self, resource: u64) {
        self.0.remove(&resource);
    }
}

pub(crate) struct VpkParticleArchive {
    vpk: Arc<VpkArchive>,
    core_vpk: Option<Arc<VpkArchive>>,
    paths: Arc<ResourcePaths>,
    systems: HashMap<String, Option<Arc<CompiledSystem>>>,
    projectile_bootstraps: ProjectileModelBootstraps,
}

impl VpkParticleArchive {
    pub(crate) fn open_default() -> Option<Self> {
        let vpk = crate::vpk::shared_pak01()?;
        let core_vpk = crate::vpk::shared_core_pak01();
        let paths = ResourcePaths::for_archive(&vpk, PathScope::Particles);
        Some(Self {
            vpk,
            core_vpk,
            paths,
            systems: HashMap::new(),
            projectile_bootstraps: ProjectileModelBootstraps::default(),
        })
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

    /// Test the difference between cache presence and a successfully loaded root.
    #[cfg(test)]
    pub(crate) fn cached_system_by_id(&self, id: u64) -> Option<&CompiledSystem> {
        let canonical = self.paths.particles.get(&id)?;
        self.systems.get(canonical)?.as_deref()
    }

    /// Lazily classify only queried loaded roots. No parse, decode or graph
    /// walk on either kind of cache hit. The returned model path is exact.
    pub(crate) fn projectile_model_bootstrap(&mut self, resource: u64) -> Option<(usize, &str)> {
        let paths = &self.paths;
        let systems = &self.systems;
        self.projectile_bootstraps.get_or_compute(resource, || {
            let path = paths.particles.get(&resource)?;
            let root = systems.get(path)?.as_deref()?;
            Some(model_bootstrap_leaf(root).map(|(index, path)| (index, Box::<str>::from(path))))
        })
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
            self.projectile_bootstraps.invalidate(id);
            self.systems.insert(normalize_canonical(path), sys);
        }
    }

    /// Share the parsed directories and path indexes, but not compiled systems.
    pub(crate) fn clone_for_worker(&self) -> Self {
        Self {
            vpk: Arc::clone(&self.vpk),
            core_vpk: self.core_vpk.as_ref().map(Arc::clone),
            paths: Arc::clone(&self.paths),
            systems: HashMap::new(),
            projectile_bootstraps: ProjectileModelBootstraps::default(),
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
                            authored_immediate_edge: raw_immediate_child_edge(ch),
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
        // Models use the same mounted index as the particle paths and workers.
        // Restart the process after a Deadlock update; do not reopen just this asset.
        source2_model::decode_model_render_model_from_archive(&self.vpk, &compiled)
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


// D01 read-only authored config evidence. Binding an actor or accepting a
// socket pose from these rows is intentionally not part of this probe.
#[cfg(test)]
mod authored_configuration_probe {
    use super::*;
    use std::collections::BTreeMap;

    fn unique_named_drivers<'a>(data: &'a KvValue, name: &str) -> Option<&'a [KvValue]> {
        if name.is_empty() {
            return None;
        }
        let mut matches = data.get("m_controlPointConfigurations")?.as_array()?.iter()
            .filter(|row| row.get("m_name").and_then(KvValue::as_string) == Some(name));
        let selected = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let drivers = selected.get("m_drivers")?.as_array()?;
        (!drivers.is_empty()).then_some(drivers)
    }

    #[test]
    fn configuration_probe_does_not_guess_a_missing_or_duplicate_name() {
        let table = |configs| KvValue::Object(BTreeMap::from([
            ("m_controlPointConfigurations".into(), KvValue::Array(configs)),
        ]));
        let config = |name: &str, cp| KvValue::Object(BTreeMap::from([
            ("m_name".into(), KvValue::String(name.into())),
            ("m_drivers".into(), KvValue::Array(vec![KvValue::Object(BTreeMap::from([
                ("m_iControlPoint".into(), KvValue::Int(cp)),
                ("m_iAttachType".into(), KvValue::String("PATTACH_POINT_FOLLOW".into())),
            ]))])),
        ]));
        let data = table(vec![config("other", 0), config("preview", 4)]);
        let driver = &unique_named_drivers(&data, "preview").unwrap()[0];
        assert_eq!(driver.get("m_iControlPoint").and_then(KvValue::as_i64), Some(4));
        assert!(unique_named_drivers(&data, "").is_none());
        assert!(unique_named_drivers(&data, "missing").is_none());
        assert!(unique_named_drivers(&data, "Preview").is_none());
        let ambiguous = table(vec![config("preview", 4), config("preview", 5)]);
        assert!(unique_named_drivers(&ambiguous, "preview").is_none());
        let empty = table(vec![KvValue::Object(BTreeMap::from([
            ("m_name".into(), KvValue::String("preview".into())),
            ("m_drivers".into(), KvValue::Array(Vec::new())),
        ]))]);
        assert!(unique_named_drivers(&empty, "preview").is_none());
    }

    #[test]
    #[ignore = "mounted game: inspect current raw drivers, not runtime binding"]
    fn mounted_replay_configuration_names_match_unique_authored_drivers() {
        let archive = VpkParticleArchive::open_default().expect("mounted particle archive");
        // Both independently appear as CREATE with named "preview", no explicit
        // BIND/TRANSFORM in the preserved SourceTV event window.
        for graph in [
            "particles/abilities/frank/frank_anim_zipline.vpcf",
            "particles/abilities/frank/frank_anim_slide_hand.vpcf",
        ] {
            let raw = archive.parse_kv3_data(graph).expect("recorded root authored data");
            let configurations = raw.get("m_controlPointConfigurations").and_then(KvValue::as_array);
            let visible_names = configurations.into_iter().flatten().map(|cfg| {
                cfg.get("m_name").and_then(KvValue::as_string)
            }).collect::<Vec<_>>();
            eprintln!("D01 {graph} names={visible_names:?}");
            let drivers = unique_named_drivers(&raw, "preview")
                .expect("wire configuration has no unique authored driver table");
            assert!(drivers.len() <= 64, "unexpected driver count for {graph}");
            // Output exact authored attachment names, offsets and types for a
            // later owner/model/pose check. Do not treat omissions as guessed defaults.
            eprintln!("D01 {graph} preview authored drivers: {drivers:?}");
            assert!(unique_named_drivers(&raw, "probe/absent/authored/route").is_none());
        }
    }
}

fn cable_material(
    archive: &VpkParticleArchive, path: &str,
) -> Option<(TextureInput, Vec3, bool)> {
    let material = archive.override_material_meta(path);
    let (path, gradient_stops) = match material.tex_path {
        Some(path) if !path.is_empty() => (normalize_canonical(&path), None),
        _ => {
            // A missing file, an unresolved texture name and a valid flat-color
            // material are not interchangeable. Only the last can use neutral RGBA.
            let kv = archive.parse_kv3_data(&normalize_canonical(path)).ok()?;
            if kv.get("m_shaderName")?.as_string()?.is_empty()
                || !kv.get("m_textureParams")?.as_array()?.is_empty()
            {
                return None;
            }
            let white = vec![
                GradientStop { pos: 0.0, color: [255; 4] },
                GradientStop { pos: 1.0, color: [255; 4] },
            ];
            (gradient_cache_key(&white), Some(white))
        }
    };
    Some((TextureInput {
        path,
        gradient_stops,
        channels: ChannelMix::Rgba,
        blend_mode: TextureBlendMode::Multiply,
        blend: 1.0,
        uv_scale: [1.0, 1.0],
        uv_offset: [FloatExpr::literal(0.0), FloatExpr::literal(0.0)],
        uv_rotation_deg: 0.0,
        is_uv_distortion: false,
    }, material.color.unwrap_or(Vec3::ONE), material.additive))
}

// The reference applies a Rodrigues matrix to the authored axis as-is. A
// normalized quaternion would erase non-unit axes and zero-axis cosine scaling.
fn direction_remap_matrix(axis: Vec3, degrees: f32) -> bevy::math::Mat3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let column = |basis: Vec3| basis * cos + axis.cross(basis) * sin
        + axis * (axis.dot(basis) * (1.0 - cos));
    bevy::math::Mat3::from_cols(column(Vec3::X), column(Vec3::Y), column(Vec3::Z))
}

fn light_descriptor(item: &KvValue, omni2: bool) -> RendererDef {
    let scalar = |name, default| FloatExpr::parse(item.get(name), default);
    if omni2 {
        RendererDef::Light {
            omni2,
            intensity: scalar("m_flBrightnessLumens", 1000.0),
            radius_scale: scalar("m_flRange", 512.0),
            falloff: scalar("m_flSkirt", 0.1),
            color_blend: VecExpr::parse_color_literal(item.get("m_vColorBlend"), Vec3::ONE),
        }
    } else {
        RendererDef::Light {
            omni2,
            intensity: scalar("m_flIntensity", 1.0),
            radius_scale: scalar("m_flRadiusMultiplier", 8.0),
            falloff: scalar("m_flFalloffLinearity", 0.0),
            color_blend: VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE),
        }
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
            "C_OP_SetCPOrientationToPointAtCP" => {
                let cp = |name, default| {
                    let i = item.get(name).and_then(KvValue::as_i64).unwrap_or(default);
                    (0..64).contains(&i).then_some(i as u8)
                };
                let (Some(input), Some(output)) = (cp("m_nInputCP", 1), cp("m_nOutputCP", 0))
                    else { continue };
                let flag = |name| item.get(name).and_then(KvValue::as_bool).unwrap_or(false);
                pre_emission.push(PreEmissionDef::PointAtCp {
                    input,
                    output,
                    amount: FloatExpr::parse(item.get("m_flInterpolation"), 1.0),
                    planar: flag("m_b2DOrientation"),
                    avoid_pole: flag("m_bAvoidSingularity"),
                    away: flag("m_bPointAway"),
                    endcap,
                });
            }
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
                    scope_repeated: raw_stateless_scope_position_writer(item),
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

    let raw_emitters = enabled_items(kv, "m_Emitters");
    let authored_immediate_single_birth = !screen_space && raw_max > 0
        && raw_single_immediate_birth(&raw_emitters);
    let mut emitters = Vec::new();
    for item in raw_emitters {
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
            "C_INIT_RandomSequence" | "C_INIT_RandomSecondSequence" => {
                let min = item
                    .get("m_nSequenceMin")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, i32::MAX as i64) as u32;
                let max = item
                    .get("m_nSequenceMax")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(min as i64)
                    .clamp(min as i64, i32::MAX as i64) as u32;
                initializers.push(InitDef::RandomSequence {
                    min,
                    max,
                    second: cls == "C_INIT_RandomSecondSequence",
                });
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
                // CPathParameters defaults both endpoints to CP0. An authored
                // start at CP1 with the end omitted is a reversed path, not CP1→CP1.
                let end_cp = params
                    .and_then(|p| p.get("m_nEndControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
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
            "C_INIT_RemapInitialDirectionToTransformToVector" => {
                // Normal is the supported output. Do not silently map a scratch
                // vector or an unresolved transform provider to that field.
                if item.get("m_nFieldOutput").and_then(KvValue::as_i64) != Some(21) {
                    continue;
                }
                let transform = item.get("m_TransformInput");
                if transform.and_then(|t| t.get("m_nType")).is_some_and(|kind|
                    kind.as_string() != Some("PT_TYPE_CONTROL_POINT")
                ) {
                    continue;
                }
                let cp = transform.and_then(|t| t.get("m_nControlPoint"))
                    .and_then(KvValue::as_i64).unwrap_or(0);
                if !(0..64).contains(&cp) {
                    continue;
                }
                let VecExpr::Literal(axis) = VecExpr::parse(item.get("m_vecOffsetAxis"), Vec3::ZERO)
                    else { continue };
                let degrees = item.get("m_flOffsetRot").and_then(kv_f32).unwrap_or(0.);
                let scale = item.get("m_flScale").and_then(kv_f32).unwrap_or(1.);
                if !axis.is_finite() || !degrees.is_finite() || !scale.is_finite() {
                    continue;
                }
                let rotation = direction_remap_matrix(axis, degrees);
                if !rotation.is_finite() {
                    continue;
                }
                initializers.push(InitDef::RemapInitialDirectionToNormal {
                    cp: cp as u8,
                    rotation,
                    normalize: item.get("m_bNormalize").and_then(KvValue::as_bool) == Some(true),
                    scale,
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

    let mut per_child = Vec::new();
    let mut rope = RopeRules::default();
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
            "C_OP_CalculateVectorAttribute" => CalculateVector::parse(item)
                .map(|vector| OpDef::CalculateVector(Box::new(vector))),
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
                // CPathParameters defaults both endpoints to CP0. An authored
                // start at CP1 with the end omitted is a reversed path, not CP1→CP1.
                let end_cp = params
                    .and_then(|p| p.get("m_nEndControlPointNumber"))
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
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
            "C_OP_PinParticleToCP" => {
                let cp = item.get("m_nControlPointNumber").and_then(KvValue::as_i64).unwrap_or(0);
                let selection = item.get("m_nParticleSelection").and_then(KvValue::as_string)
                    .unwrap_or("PARTICLE_SELECTION_FIRST");
                // Never turn a breakable pin into a permanent anchor.
                if !(0..64).contains(&cp)
                    || item.get("m_nPinBreakType").and_then(KvValue::as_string)
                        .is_some_and(|kind| kind != "PARTICLE_PIN_DISTANCE_NONE")
                    || !matches!(selection, "PARTICLE_SELECTION_FIRST" | "PARTICLE_SELECTION_LAST" | "PARTICLE_SELECTION_NUMBER")
                    || item.get("m_bRetainInitialVelocity").and_then(KvValue::as_bool) == Some(true)
                {
                    rope.unsupported_pin = true;
                    continue;
                }
                rope.pins.push(ParticlePin {
                    cp: cp as u8,
                    from_end: selection == "PARTICLE_SELECTION_LAST",
                    number: FloatExpr::parse(item.get("m_nParticleNumber"), 0.),
                    local: item.get("m_bOffsetLocal").and_then(KvValue::as_bool).unwrap_or(true),
                    offset: VecExpr::parse(item.get("m_vecOffset"), Vec3::ZERO),
                    interpolation: FloatExpr::parse(item.get("m_flInterpolation"), 1.),
                    endcap,
                    strength,
                });
                continue;
            }
            "C_OP_SetPerChildControlPoint" => {
                let int = |key, default| item.get(key).and_then(KvValue::as_i64).unwrap_or(default);
                let flag = |key| item.get(key).and_then(KvValue::as_bool).unwrap_or(false);
                let cp = int("m_nFirstControlPoint", 0);
                if (0..64).contains(&cp) {
                    per_child.push(PerChildPoint {
                        group: int("m_nChildGroupID", 0) as i32,
                        cp: cp as u8,
                        count: (!flag("m_bNumBasedOnParticleCount"))
                            .then(|| int("m_nNumControlPoints", 1).max(0) as usize),
                        first: FloatExpr::parse(item.get("m_nFirstSourcePoint"), 0.),
                        increment: FloatExpr::parse(item.get("m_nParticleIncrement"), 1.),
                        velocity: flag("m_bSetOrientation"),
                        orientation: parse_field_output(item.get("m_nOrientationField"), 19),
                        endcap,
                        strength,
                    });
                }
                continue;
            }
            "C_OP_SetChildControlPoints" | "C_OP_SetControlPointsToParticle" => {
                parse_particle_cp_writer(item)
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

    let mut distances = Vec::new();
    for item in enabled_items(kv, "m_Constraints") {
        if item.get("_class").and_then(KvValue::as_string) == Some("C_OP_RopeSpringConstraint") {
            rope.springs.push(RopeSpring {
                initial: FloatExpr::parse(item.get("m_flInitialRestingLength"), -1.0),
                rest: FloatExpr::parse(item.get("m_flRestLength"), 1.0),
                min: FloatExpr::parse(item.get("m_flMinDistance"), 0.9),
                max: FloatExpr::parse(item.get("m_flMaxDistance"), 1.1),
                scale: item.get("m_flAdjustmentScale").and_then(kv_f32).unwrap_or(15.0),
                endcap: parse_endcap_state(item),
                strength: parse_op_strength(item),
            });
        }
        if item.get("_class").and_then(KvValue::as_string) == Some("C_OP_ConstrainDistance") {
            let input = item.get("m_nControlPointNumber");
            let index = input.and_then(|v| v.get("m_nControlPoint").unwrap_or(v).as_i64())
                .unwrap_or(0);
            let global = item.get("m_bGlobalCenter").and_then(KvValue::as_bool).unwrap_or(false);
            if !global && !(0..64).contains(&index) {
                continue;
            }
            distances.push(DistanceConstraint {
                cp: if global { 0 } else { index as u8 },
                global,
                center: VecExpr::parse(item.get("m_CenterOffset"), Vec3::ZERO),
                min: FloatExpr::parse(item.get("m_fMinDistance"), 0.0),
                max: FloatExpr::parse(item.get("m_fMaxDistance"), 100.0),
                endcap: parse_endcap_state(item),
                strength: parse_op_strength(item),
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
            "C_OP_RenderStandardLight" | "C_OP_RenderOmni2Light" => {
                if super::render::particle_lights_enabled() {
                    renderers.push(light_descriptor(item, cls == "C_OP_RenderOmni2Light"));
                }
            }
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
            "C_OP_RenderRopes" | "C_OP_RenderCables" => {
                if item.get("m_bRefract").and_then(KvValue::as_bool) == Some(true) {
                    continue;
                }
                let mut cable = None;
                let mut tint = Vec3::ONE;
                let mut additive = false;
                let textures = if cls == "C_OP_RenderCables" {
                    if !super::render::particle_cables_enabled() {
                        continue;
                    }
                    let Some(material) = item.get("m_hMaterial").and_then(KvValue::as_string)
                        .filter(|path| !path.is_empty()) else { continue };
                    let Some((texture, color, add)) = cable_material(archive, material) else { continue };
                    let repeats = |key| FloatExpr::parse(item.get(key), 1.0).eval_literal(1.0);
                    cable = Some(CableStyle {
                        repeats_per_segment: repeats("m_flTextureRepeatsPerSegment"),
                        repeats_circumference: repeats("m_flTextureRepeatsCircumference"),
                    });
                    tint = color;
                    additive = add;
                    vec![texture]
                } else {
                    parse_texture_inputs(item)
                };
                if textures.is_empty() {
                    continue;
                }
                let blend_mode = if additive { BlendMode::Add } else { parse_blend_mode(item) };
                let overbright = FloatExpr::parse(item.get("m_flOverbrightFactor"), 1.0);
                let add_self = FloatExpr::parse(item.get("m_flAddSelfAmount"), 0.0);
                let orientation = parse_orientation(item);
                let radius_scale = FloatExpr::parse(item.get("m_flRadiusScale"), 1.0);
                let alpha_scale = FloatExpr::parse(item.get("m_flAlphaScale"), 1.0);
                let alpha2_field = parse_field_output(item.get("m_nAlpha2Field"), 16);
                let hsv_shift_cp = parse_optional_cp(item.get("m_nHSVShiftControlPoint"));
                let mut color_blend =
                    VecExpr::parse_color_literal(item.get("m_vecColorScale"), Vec3::ONE) * tint;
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
                    cable,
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
        .any(|entry| matches!(entry.op, OpDef::SetChildControlPoints { .. }
            | OpDef::SetControlPointsToParticle { .. }));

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
        constant_second_sequence: kv.get("m_nConstantSequenceNumber1")
            .and_then(KvValue::as_i64)
            .unwrap_or(0)
            .clamp(0, i32::MAX as i64) as u32,
        screen_space,
        has_ropes,
        drives_control_points: drives_control_points || !per_child.is_empty(),
        authored_immediate_single_birth,
        group: kv.get("m_nGroupID").and_then(KvValue::as_i64).unwrap_or(0) as i32,
        per_child,
        pre_emission,
        emitters,
        initializers,
        operators,
        forces,
        distances,
        rope: (rope.unsupported_pin || !rope.pins.is_empty() || !rope.springs.is_empty()).then(|| Box::new(rope)),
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

/// A child-local temporary frame is fresh each substep, so a one-shot,
/// phase-gated, or unrecognized inherited execution rule cannot be moved
/// into it. Never change the existing unscoped compatibility parse.
fn raw_stateless_scope_position_writer(item: &KvValue) -> bool {
    let KvValue::Object(fields) = item else { return false };
    let default_false = |name| item.get(name).is_none_or(|value| matches!(
        value, KvValue::Bool(false) | KvValue::Int(0) | KvValue::UInt(0)
    ));
    fields.keys().all(|field| matches!(field.as_str(),
        "_class" | "m_nCP1" | "m_vecCP1Pos" | "m_transformInput"
            | "m_bSetOnce" | "m_bRunOnce" | "m_bDisableOperator" | "m_nOpEndCapState"
    ))
        && default_false("m_bSetOnce")
        && default_false("m_bRunOnce")
        && default_false("m_bDisableOperator")
        && item.get("m_nOpEndCapState").is_none_or(|value| {
            matches!(value, KvValue::Int(-1))
                || value.as_string() == Some("PARTICLE_ENDCAP_ALWAYS_ON")
        })
}

fn parse_particle_cp_writer(item: &KvValue) -> Option<OpDef> {
    let class = item.get("_class")?.as_string()?;
    let first_cp = item.get("m_nFirstControlPoint").and_then(KvValue::as_i64)
        .unwrap_or(0).clamp(0, 63) as u8;
    let num_cps = item.get("m_nNumControlPoints").and_then(KvValue::as_i64)
        .unwrap_or(1).clamp(1, 32) as u8;
    let set_orientation = item.get("m_bSetOrientation").and_then(KvValue::as_bool)
        .unwrap_or(false);
    match class {
        "C_OP_SetChildControlPoints" => Some(OpDef::SetChildControlPoints {
            first_cp, num_cps, set_orientation, scoped_group: raw_position_child_group(item),
        }),
        // This class selects self/parent/root, not a direct child's group.
        // Keep its existing approximation; never send it down the new route
        // just because some of its field names match the child writer.
        "C_OP_SetControlPointsToParticle" => Some(OpDef::SetControlPointsToParticle {
            first_cp, num_cps, set_orientation,
        }),
        _ => None,
    }
}

fn raw_position_child_group(item: &KvValue) -> Option<i32> {
    let KvValue::Object(fields) = item else { return None };
    if !fields.keys().all(|field| matches!(
        field.as_str(),
        "_class" | "m_nChildGroupID" | "m_nFirstControlPoint" | "m_nNumControlPoints"
            | "m_nFirstSourcePoint" | "m_bReverse" | "m_bSetOrientation" | "m_nOrientation"
            | "m_nOpEndCapState" | "m_bDisableOperator"
    )) {
        // Unknown operator/collection gates may affect activation or order.
        return None;
    }
    let raw_int = |key, default| match item.get(key) {
        None => Some(default),
        Some(KvValue::Int(v)) => Some(*v),
        Some(KvValue::UInt(v)) => i64::try_from(*v).ok(),
        _ => None,
    };
    let default_false = |key| item.get(key).is_none_or(|value| {
        matches!(value, KvValue::Bool(false) | KvValue::Int(0) | KvValue::UInt(0))
    });
    let first = raw_int("m_nFirstControlPoint", 0)?;
    let count = raw_int("m_nNumControlPoints", 1)?;
    if item.get("_class").and_then(KvValue::as_string) != Some("C_OP_SetChildControlPoints")
        || !(0..64).contains(&first)
        || !(1..=32).contains(&count)
        || first + count > 64
        || !default_false("m_bReverse")
        || !default_false("m_bSetOrientation")
        || !default_false("m_bDisableOperator")
        || item.get("m_nFirstSourcePoint").is_some_and(|value| {
            !matches!(value, KvValue::Int(0) | KvValue::UInt(0))
                && !matches!(value, KvValue::Float(v) if *v == 0.0)
        })
        || item.get("m_nOpEndCapState").is_some_and(|value| {
            !matches!(value, KvValue::Int(-1 | 0 | 1) | KvValue::UInt(0 | 1))
                && !matches!(value.as_string(), Some("PARTICLE_ENDCAP_ALWAYS_ON"
                    | "PARTICLE_ENDCAP_ENDCAP_ON" | "PARTICLE_ENDCAP_ENDCAP_OFF"))
        })
    {
        return None;
    }
    i32::try_from(raw_int("m_nChildGroupID", 0)?).ok()
}

fn raw_immediate_child_edge(child: &KvValue) -> bool {
    let absent_or_false = |name| child.get(name).is_none_or(|value| {
        matches!(value, KvValue::Bool(false) | KvValue::Int(0) | KvValue::UInt(0))
    });
    child.get("m_flDelay").is_none_or(|delay| {
        matches!(delay, KvValue::Int(0) | KvValue::UInt(0))
            || matches!(delay, KvValue::Float(value) if *value == 0.0)
    }) && absent_or_false("m_bEndCap") && absent_or_false("m_bDisableChild")
}

fn raw_direct_scalar(value: &KvValue) -> Option<f64> {
    fn number(value: &KvValue) -> Option<f64> {
        let v = match value {
            KvValue::Int(v) => *v as f64,
            KvValue::UInt(v) => *v as f64,
            KvValue::Float(v) => *v,
            _ => return None,
        };
        v.is_finite().then_some(v)
    }
    if let Some(v) = number(value) {
        return Some(v);
    }
    if value.get("m_nType").and_then(KvValue::as_string) != Some("PF_TYPE_LITERAL")
        || value.get("m_nMapType").is_some_and(|map| {
            map.as_string() != Some("PF_MAP_TYPE_DIRECT")
        })
        || value.get("m_bHasRandomSignFlip").is_some_and(|flag| flag.as_bool() != Some(false))
    {
        return None;
    }
    value.get("m_flLiteralValue").and_then(number)
}

fn raw_single_immediate_birth(enabled: &[&KvValue]) -> bool {
    let [item] = enabled else { return false };
    let KvValue::Object(fields) = *item else { return false };
    if item.get("_class").and_then(KvValue::as_string) != Some("C_OP_InstantaneousEmitter")
        // A provider or extra authored gate could normalize to a permissive
        // fallback in the current parser. Do not assign a reserved birth to it.
        || !fields.keys().all(|field| matches!(
            field.as_str(),
            "_class" | "m_nParticlesToEmit" | "m_flStartTime" | "m_flOpStrength"
                | "m_nOpEndCapState" | "m_bDisableOperator"
        ))
        || item.get("m_bDisableOperator").is_some_and(|flag| flag.as_bool() != Some(false))
        || item.get("m_nOpEndCapState").is_some_and(|state| {
            state.as_i64() != Some(0)
                && state.as_string() != Some("PARTICLE_ENDCAP_ENDCAP_OFF")
        })
    {
        return false;
    }
    item.get("m_nParticlesToEmit").and_then(raw_direct_scalar) == Some(1.0)
        && item.get("m_flStartTime").is_none_or(|v| raw_direct_scalar(v) == Some(0.0))
        && item.get("m_flOpStrength").is_none_or(|v| raw_direct_scalar(v) == Some(1.0))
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

#[cfg(test)]
mod authored_inputs {
    use super::*;

    #[test]
    #[ignore = "mounted, unchanged Deadlock VPKs; no replay or rendering"]
    fn worker_retains_mounted_vpk_index() {
        let mounted = VpkParticleArchive::open_default().expect("installed particle archive");
        let worker = mounted.clone_for_worker();
        assert!(Arc::ptr_eq(&mounted.vpk, &worker.vpk));
        assert!(Arc::ptr_eq(&mounted.paths, &worker.paths));
        match (&mounted.core_vpk, &worker.core_vpk) {
            (Some(p), Some(w)) => assert!(Arc::ptr_eq(p, w)),
            (None, None) => {}
            _ => panic!("worker changed core archive selection"),
        }
        assert!(worker.systems.is_empty());
    }

    #[test]
    #[ignore = "mounted game: strict root-to-child D04 authoring, no demo"]
    fn mounted_d04_headshot_trooper_sprint_root_recipes_are_exact() {
        use crate::particles::expr::FloatSource;
        let mut archive = VpkParticleArchive::open_default().expect("installed particle archive");
        for (root, ordinal, child) in [
            ("particles/generic/headshot.vpcf", 0,
                "particles/generic/headshot_flash.vpcf"),
            ("particles/weapon_fx/trooper/trooper_muzzle_flash.vpcf", 1,
                "particles/dev/bullet_debug_muzzle_flash_side.vpcf"),
        ] {
            let root = archive.system_by_path(root).expect(root);
            let edge = &root.children[ordinal];
            assert_eq!(edge.system.path, child);
            assert!(edge.authored_immediate_edge);
            assert!(!edge.system.renderers.is_empty(), "{child} must have a compiled renderer");
            assert!(edge.system.pre_emission.iter().any(|op| matches!(
                op, PreEmissionDef::PointAtCp {
                    input: 1, output: 0, amount, planar: false, avoid_pole: false,
                    away: false, endcap: EndCapState::Always,
                } if matches!(amount.source, FloatSource::Literal(v) if v == 1.)
            )), "{child} must use authored CP1 to CP0 directly");
        }
        let root = archive.system_by_path("particles/generic/sprint.vpcf")
            .expect("sprint root");
        let [edge] = root.children.as_slice() else { panic!("exact sprint driver edge") };
        assert_eq!(edge.system.path, "particles/generic/sprint_pnt.vpcf");
        assert!(edge.authored_immediate_edge);
        let route = &edge.system;
        assert!(route.per_child.iter().any(|op| {
            op.group == 0 && op.cp == 3 && op.count == Some(4) && op.velocity
                && op.orientation == 19 && op.endcap == EndCapState::Always
                && matches!(op.first.source, FloatSource::Literal(v) if v == 0.)
                && matches!(op.increment.source, FloatSource::Literal(v) if v == 1.)
        }));
        let leaves = ["particles/generic/sprint_rope.vpcf", "particles/generic/sprint_rope_short.vpcf"];
        assert_eq!(route.children.len(), 4);
        for (i, child) in route.children.iter().enumerate() {
            assert_eq!(child.system.path, leaves[i % 2]);
            assert_eq!(child.system.group, 0);
            assert!(child.authored_immediate_edge);
        }
    }

    #[test]
    fn child_scope_requires_raw_stateless_position_writer() {
        let row = |fields: &[(&str, KvValue)]| KvValue::Object(fields.iter().map(|(key, value)| {
            ((*key).into(), value.clone())
        }).collect());
        assert!(raw_stateless_scope_position_writer(&row(&[])));
        assert!(raw_stateless_scope_position_writer(&row(&[
            ("m_bSetOnce", KvValue::Bool(false)), ("m_bRunOnce", KvValue::Int(0)),
            ("m_nOpEndCapState", KvValue::String("PARTICLE_ENDCAP_ALWAYS_ON".into())),
        ])));
        for (field, value) in [
            ("m_bSetOnce", KvValue::Bool(true)),
            ("m_bSetOnce", KvValue::String("false".into())),
            ("m_bRunOnce", KvValue::Bool(true)),
            ("m_bRunOnce", KvValue::Float(0.0)),
            ("m_bDisableOperator", KvValue::String("false".into())),
            ("m_nOpEndCapState", KvValue::Int(0)),
            ("m_nOpEndCapState", KvValue::String("unknown".into())),
            ("m_flOpStartFadeInTime", KvValue::Float(0.1)),
        ] {
            assert!(!raw_stateless_scope_position_writer(&row(&[(field, value)])), "{field}");
        }
    }

    #[test]
    fn child_cp_writers_have_different_authored_destinations_and_strict_defaults() {
        let item = |class: &str, extra: &[(&str, KvValue)]| {
            KvValue::Object(std::iter::once(("_class".into(), KvValue::String(class.into())))
                .chain(extra.iter().map(|(key, value)| ((*key).into(), value.clone())))
                .collect())
        };
        let group = "C_OP_SetChildControlPoints";
        let parent = "C_OP_SetControlPointsToParticle";
        assert!(matches!(parse_particle_cp_writer(&item(group, &[])),
            Some(OpDef::SetChildControlPoints { first_cp: 0, num_cps: 1, scoped_group: Some(0), .. })));
        assert!(matches!(parse_particle_cp_writer(&item(group, &[
            ("m_nFirstControlPoint", KvValue::Int(62)),
            ("m_nNumControlPoints", KvValue::UInt(2)),
            ("m_nChildGroupID", KvValue::Int(7)),
            ("m_nOpEndCapState", KvValue::String("PARTICLE_ENDCAP_ENDCAP_ON".into())),
        ])), Some(OpDef::SetChildControlPoints { first_cp: 62, num_cps: 2, scoped_group: Some(7), .. })));
        assert!(matches!(parse_particle_cp_writer(&item(group, &[
            ("m_nOpEndCapState", KvValue::String("PARTICLE_ENDCAP_ALWAYS_ON".into())),
        ])), Some(OpDef::SetChildControlPoints { scoped_group: Some(0), .. })));
        assert!(matches!(parse_particle_cp_writer(&item(group, &[
            ("m_nOpEndCapState", KvValue::Int(-1)),
        ])), Some(OpDef::SetChildControlPoints { scoped_group: Some(0), .. })));
        assert!(matches!(parse_particle_cp_writer(&item(parent, &[
            ("m_nChildGroupID", KvValue::Int(7)),
            ("m_nSetParent", KvValue::String("PARTICLE_SET_PARENT_IMMEDIATE".into())),
        ])), Some(OpDef::SetControlPointsToParticle { .. })));
        for fields in [
            vec![("m_bSetOrientation", KvValue::Bool(true))],
            vec![("m_bReverse", KvValue::Bool(true))],
            vec![("m_nFirstSourcePoint", KvValue::Int(1))],
            vec![("m_nChildGroupID", KvValue::Float(7.5))],
            vec![("m_nFirstControlPoint", KvValue::Int(63)), ("m_nNumControlPoints", KvValue::Int(2))],
            vec![("m_flOpStrength", KvValue::Float(0.5))],
            vec![("m_nOpEndCapState", KvValue::String("PARTICLE_ENDCAP_UNKNOWN".into()))],
        ] {
            assert!(matches!(parse_particle_cp_writer(&item(group, &fields)),
                Some(OpDef::SetChildControlPoints { scoped_group: None, .. })));
        }
        assert!(parse_particle_cp_writer(&item("C_OP_SetPerChildControlPoint", &[])).is_none());
    }

    #[test]
    #[ignore = "mounted game: exact authored particle CP writer classes"]
    fn mounted_child_cp_writers_identify_position_only_and_do_not_mix_orientation_or_parent() {
        let mut archive = VpkParticleArchive::open_default().expect("mounted particle archive");
        for key in [
            "particles/generic/ability_point.vpcf",
            "particles/generic/powerup_spawner_gained.vpcf",
            "particles/abilities/doorman/doorman_doorway_destroy.vpcf",
        ] {
            let sys = archive.system_by_path(key).expect(key);
            assert!(sys.operators.iter().any(|entry| matches!(
                entry.op, OpDef::SetChildControlPoints { first_cp: 3, num_cps: 1,
                    set_orientation: false, scoped_group: Some(0) }
            )), "{key}");
            assert!(sys.children.iter().any(|child| child.system.group == 0), "{key} has no matching child");
        }
        let pigeon = archive.system_by_path(
            "particles/abilities/baba/baba_homing_pigeon_explode_track.vpcf",
        ).expect("Pigeon track");
        assert!(pigeon.operators.iter().any(|entry| matches!(
            entry.op, OpDef::SetChildControlPoints { first_cp: 6, num_cps: 1,
                set_orientation: true, scoped_group: None }
        )));
        // This one has the same position-only fields (other than the CP value)
        // as a group candidate, but it does not select a direct child group.
        let old = archive.system_by_path(
            "particles/abilities/unicorn/unicorn_radiant_blast_track_l.vpcf",
        ).expect("Unicorn peer writer");
        assert!(old.operators.iter().any(|entry| matches!(
            entry.op, OpDef::SetControlPointsToParticle { first_cp: 20, num_cps: 1, set_orientation: false }
        )));
        assert!(!old.operators.iter().any(|entry| matches!(
            entry.op, OpDef::SetChildControlPoints { scoped_group: Some(_), .. }
        )));
    }

    #[test]
    fn projectile_bootstrap_requires_raw_zero_and_known_endcap_state() {
        let edge = |fields: &[(&str, KvValue)]| {
            KvValue::Object(fields.iter().map(|(name, value)| ((*name).into(), value.clone())).collect())
        };
        assert!(raw_immediate_child_edge(&edge(&[])));
        assert!(raw_immediate_child_edge(&edge(&[
            ("m_flDelay", KvValue::Float(0.0)), ("m_bEndCap", KvValue::Bool(false)),
        ])));
        for bad in [
            // Both are indistinguishable from zero after the old f32/clamp normalization.
            edge(&[("m_flDelay", KvValue::Float(-1.0))]),
            edge(&[("m_flDelay", KvValue::Float(1.0e-100))]),
            edge(&[("m_flDelay", KvValue::Float(f64::NAN))]),
            edge(&[("m_flDelay", KvValue::String("0".into()))]),
            edge(&[("m_bEndCap", KvValue::String("false".into()))]),
            edge(&[("m_bEndCap", KvValue::Bool(true))]),
            edge(&[("m_bDisableChild", KvValue::Bool(true))]),
        ] {
            assert!(!raw_immediate_child_edge(&bad), "unexpected timing proof: {bad:?}");
        }
    }

    #[test]
    fn projectile_bootstrap_cache_memoizes_loaded_yes_and_no_but_not_unloaded() {
        let mut cache = ProjectileModelBootstraps::default();
        assert_eq!(cache.get_or_compute(10, || None), None);
        assert!(cache.0.is_empty());
        assert_eq!(
            cache.get_or_compute(10, || Some(Some((4, "models/candidate.vmdl".into())))),
            Some((4, "models/candidate.vmdl")),
        );
        assert_eq!(
            cache.get_or_compute(10, || panic!("loaded positive must not walk again")),
            Some((4, "models/candidate.vmdl")),
        );
        assert_eq!(cache.get_or_compute(20, || Some(None)), None);
        assert_eq!(cache.get_or_compute(20, || panic!("loaded negative must not walk again")), None);
        assert_eq!(cache.0.len(), 2);

        cache.invalidate(10);
        cache.invalidate(20);
        assert_eq!(cache.get_or_compute(10, || Some(None)), None);
        assert_eq!(
            cache.get_or_compute(20, || Some(Some((9, "models/replacement.vmdl".into())))),
            Some((9, "models/replacement.vmdl")),
        );
    }

    #[test]
    fn authored_single_birth_rejects_normalized_provider_and_gate_fallbacks() {
        fn object(pairs: &[(&str, KvValue)]) -> KvValue {
            KvValue::Object(pairs.iter().map(|(key, value)| ((*key).into(), value.clone())).collect())
        }
        let text = |s: &str| KvValue::String(s.into());
        let provider = |kind, map, value| object(&[
            ("m_nType", text(kind)),
            ("m_nMapType", text(map)),
            ("m_flLiteralValue", KvValue::Float(value)),
        ]);
        let lit = |x| provider("PF_TYPE_LITERAL", "PF_MAP_TYPE_DIRECT", x);
        let source = object(&[
            ("_class", text("C_OP_InstantaneousEmitter")),
            ("m_nParticlesToEmit", lit(1.)),
        ]);
        let changed = |key: &str, value| {
            let KvValue::Object(mut fields) = source.clone() else { unreachable!() };
            fields.insert(key.into(), value);
            KvValue::Object(fields)
        };
        assert!(raw_single_immediate_birth(&[&source]));
        assert!(raw_single_immediate_birth(&[&changed("m_nParticlesToEmit", KvValue::Int(1))]));
        assert!(raw_single_immediate_birth(&[&changed("m_flStartTime", lit(0.))]));
        assert!(raw_single_immediate_birth(&[&changed("m_flOpStrength", lit(1.))]));
        assert!(raw_single_immediate_birth(&[&changed("m_nOpEndCapState", KvValue::Int(0))]));
        let KvValue::Object(mut signed) = lit(1.) else { unreachable!() };
        signed.insert("m_bHasRandomSignFlip".into(), KvValue::Bool(true));
        for item in [
            changed("m_nParticlesToEmit", KvValue::Object(signed)),
            changed("m_nParticlesToEmit", provider("PF_TYPE_UNAVAILABLE", "PF_MAP_TYPE_DIRECT", 1.)),
            changed("m_nParticlesToEmit", provider("PF_TYPE_LITERAL", "PF_MAP_TYPE_UNAVAILABLE", 1.)),
            changed("m_nParticlesToEmit", lit(0.)),
            changed("m_nParticlesToEmit", lit(f64::NAN)),
            changed("m_flStartTime", lit(0.03125)),
            changed("m_flStartTime", lit(1.0e-100)),
            changed("m_flStartTime", provider("PF_TYPE_CONTROL_POINT_COMPONENT", "PF_MAP_TYPE_DIRECT", 0.)),
            changed("m_flOpStrength", lit(0.5)),
            changed("m_flOpStartFadeInTime", KvValue::Float(0.03)),
            changed("m_nOpEndCapState", text("PARTICLE_ENDCAP_ENDCAP_ON")),
            changed("m_bDisableOperator", KvValue::Bool(true)),
            changed("_class", text("C_OP_ContinuousEmitter")),
        ] {
            assert!(!raw_single_immediate_birth(&[&item]), "unexpected witness: {item:?}");
        }
        assert!(!raw_single_immediate_birth(&[]));
        assert!(!raw_single_immediate_birth(&[&source, &source]));
        let disabled = changed("m_bDisableOperator", KvValue::Bool(true));
        let with_disabled = object(&[("m_Emitters", KvValue::Array(vec![source, disabled]))]);
        assert!(raw_single_immediate_birth(&enabled_items(&with_disabled, "m_Emitters")));
    }

    #[test]
    #[ignore = "mounted game: Kelvin authored model gate and cached-only lookup"]
    fn mounted_kelvin_has_authored_immediate_single_model_birth() {
        const ROOT: &str = "particles/abilities/kelvin/kelvin_ice_grenade_projectile.vpcf";
        const MODEL: &str = "models/abilities/kelvin_fx_bomb_model.vmdl";
        let id = crate::source2_resource::resource_id(ROOT);
        let mut archive = VpkParticleArchive::open_default().expect("mounted particle archive");
        assert!(archive.cached_system_by_id(id).is_none());
        assert!(archive.cached_system_by_id(u64::MAX).is_none());
        assert!(archive.projectile_model_bootstrap(id).is_none());
        assert!(archive.projectile_bootstraps.0.is_empty());
        let root = archive.system_by_id(id).expect("recorded Kelvin root");
        assert!(std::ptr::eq(root.as_ref(), archive.cached_system_by_id(id).unwrap()));
        assert!(root.per_child.is_empty());
        assert_eq!(root.children.len(), 5);
        let matching = root.children.iter().filter(|edge| {
            edge.system.renderers.iter().any(|r| matches!(
                r, RendererDef::Models { models, .. } if models.len() == 1 && models[0] == MODEL
            ))
        }).collect::<Vec<_>>();
        let [child] = matching.as_slice() else { panic!("expected exactly one matching model leaf") };
        assert_eq!(child.delay, 0.0);
        assert!(!child.end_cap && child.system.children.is_empty());
        assert!(child.authored_immediate_edge);
        if !child.system.authored_immediate_single_birth {
            let raw = archive.parse_kv3_data(&child.system.path).unwrap();
            eprintln!("unrecognized authored Kelvin emitter: {:?}", raw.get("m_Emitters"));
        }
        assert!(child.system.authored_immediate_single_birth);
        for system in std::iter::once(root.as_ref()).chain(root.children.iter().map(|c| c.system.as_ref())) {
            assert!(!system.pre_emission.iter().any(|op| matches!(op, PreEmissionDef::StopAfterCPDuration { .. })));
        }
        let wanted = model_bootstrap_leaf(&root).expect("exact authored route");
        assert_eq!(archive.projectile_model_bootstrap(id), Some(wanted));
        assert_eq!(archive.projectile_model_bootstrap(id), Some(wanted));
        let mut unproven = root.clone();
        let substituted = Arc::make_mut(&mut unproven).children.iter_mut()
            .find(|edge| edge.system.path == child.system.path).unwrap();
        substituted.authored_immediate_edge = false;
        // The normalized simulation fields stay exactly the same.
        assert_eq!((substituted.delay, substituted.end_cap), (0., false));
        archive.insert_compiled_system(id, Some(unproven));
        assert!(archive.projectile_model_bootstrap(id).is_none());
        assert!(archive.projectile_bootstraps.0.get(&id).is_some_and(Option::is_none));
        archive.insert_compiled_system(id, Some(root.clone()));
        assert_eq!(archive.projectile_model_bootstrap(id), Some(wanted));
        archive.insert_compiled_system(id, None);
        assert!(archive.cached_system_by_id(id).is_none());
        assert!(archive.projectile_model_bootstrap(id).is_none());
        assert!(!archive.projectile_bootstraps.0.contains_key(&id));
    }

    #[test]
    #[ignore = "mounted game: exact authored model input and real named model CPU geometry"]
    fn mounted_powerup_model_override_is_cp_driven_and_has_valid_geometry() {
        const ROOT: &str = "particles/generic/powerup_spawner_gained.vpcf";
        const LEAF: &str = "particles/generic/powerup_spawner_gained_model.vpcf";
        const EXACT_MODEL: &str = "models/props_gameplay/powerup_tomes/powerup_spirit_tome.vmdl";

        let archive = VpkParticleArchive::open_default().expect("installed particle archive");
        let parent = archive.parse_kv3_data(ROOT).expect("recorded parent");
        assert!(
            parent.get("m_Children").and_then(KvValue::as_array).unwrap().iter().any(|child|
                child.get("m_ChildRef").and_then(KvValue::as_string) == Some(LEAF)
            ),
            "model renderer must be a child of the same recorded graph"
        );
        let authored = archive.parse_kv3_data(LEAF).expect("mounted renderer");
        let renderers = enabled_items(&authored, "m_Renderers");
        let [model] = renderers.as_slice() else { panic!("expected one authored renderer") };
        assert_eq!(model.get("_class").and_then(KvValue::as_string), Some("C_OP_RenderModels"));
        let input = model.get("m_modelInput").expect("CP model input, not a static list");
        let draw_in_other_pass = model.get("m_bDoNotDrawInParticlePass").and_then(KvValue::as_bool);
        eprintln!("D11 exact renderer authored input={input:?}, do_not_draw_in_particle_pass={draw_in_other_pass:?}");
        assert_eq!(draw_in_other_pass, Some(true), "model needs evidence for the separate render pass");
        assert_eq!(input.get("m_nType").and_then(KvValue::as_string), Some("PM_TYPE_CONTROL_POINT"));
        assert_eq!(input.get("m_nControlPoint").and_then(KvValue::as_i64), Some(2));
        let list = model.get("m_ModelList").and_then(KvValue::as_array).unwrap();
        let [default] = list else { panic!("expected one authored placeholder") };
        assert_eq!(default.get("m_model").and_then(KvValue::as_string), Some("models/null.vmdl"));

        // Decode exact named asset; no substitute sphere or actor pose is used.
        let decoded = archive.decode_model(EXACT_MODEL).expect("CP2 exact model resource");
        assert!(!decoded.primitives.is_empty());
        let mut triangles = 0;
        for primitive in &decoded.primitives {
            assert!(primitive.positions.len() >= 9 && primitive.positions.len() % 3 == 0);
            assert!(primitive.positions.iter().all(|n| n.is_finite()));
            let vertices = primitive.positions.len() / 3;
            assert!(primitive.indices.len() >= 3 && primitive.indices.len() % 3 == 0);
            assert!(primitive.indices.iter().all(|&index| (index as usize) < vertices));
            triangles += primitive.indices.len() / 3;
        }
        eprintln!("D11 exact CP2 model={EXACT_MODEL} triangles={triangles}");

        // Independent static model renderer does not inherit the CP2 override.
        let plain = archive.parse_kv3_data(
            "particles/abilities/kelvin/kelvin_ice_grenade_projectile_model.vpcf",
        ).expect("static control graph");
        let renderers = enabled_items(&plain, "m_Renderers");
        let [plain] = renderers.as_slice() else { panic!("expected one static renderer") };
        assert_eq!(plain.get("_class").and_then(KvValue::as_string), Some("C_OP_RenderModels"));
        assert!(plain.get("m_modelInput").is_none_or(|input| {
            input.get("m_nType").and_then(KvValue::as_string) != Some("PM_TYPE_CONTROL_POINT")
        }));
    }

    #[test]
    fn mounted_light_units_and_second_sequence_are_distinct() {
        let Some(mut archive) = VpkParticleArchive::open_default() else { return };
        for (path, omni, expected) in [
            ("particles/abilities/melee/melee_parry_light.vpcf", false, (0.15, 0.7, 0.0)),
            ("particles/upgrades/spellbreaker_parry_light.vpcf", true, (3000.0, 512.0, 0.1)),
        ] {
            let definition = archive.parse_kv3_data(path).expect("mounted light");
            let item = enabled_items(&definition, "m_Renderers")[0];
            let RendererDef::Light { intensity, radius_scale, falloff, .. } = light_descriptor(item, omni)
                else { panic!("no light") };
            assert_eq!((intensity.eval_literal(-1.), radius_scale.eval_literal(-1.), falloff.eval_literal(-1.)), expected);
            let system = archive.system_by_path(path).unwrap();
            assert_eq!(system.has_visuals(), super::super::render::particle_lights_enabled());
        }
        let wisp = archive.system_by_path("particles/trooper/trooper_death_sn_smoke_wisp.vpcf").unwrap();
        assert!(wisp.initializers.iter().any(|i| matches!(i,
            InitDef::RandomSequence { min: 2, max: 2, second: false })));
        assert!(wisp.initializers.iter().any(|i| matches!(i,
            InitDef::RandomSequence { min: 0, max: 5, second: true })));
    }
}

/// Reproducible, bounded inventory. This test exports dependencies only; matching
/// a class name is not evidence that the effect executed or submitted a draw.
#[test]
#[ignore = "mounted game plus a new output file in DM_PARTICLE_INVENTORY"]
fn mounted_particle_dependency_inventory() -> Result<()> {
    use serde_json::json;
    use std::{fs::OpenOptions, io::{BufWriter, Write}};

    let destination = std::env::var_os("DM_PARTICLE_INVENTORY").context("DM_PARTICLE_INVENTORY")?;
    let archive = VpkParticleArchive::open_default().context("missing particle archive")?;
    let mut keys: Vec<_> = archive.resource_paths().particles.iter().collect();
    keys.sort_unstable_by(|a, b| a.1.cmp(b.1));
    assert!(!keys.is_empty(), "empty particle archive");
    let mut output = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(destination)?);
    let mut missing = 0;
    for &(id, path) in &keys {
        let kv = match archive.parse_kv3_data(path) {
            Ok(kv) => kv,
            Err(error) => {
                missing += 1;
                writeln!(output, "{}", json!({"key": path, "error": error.to_string()}))?;
                continue;
            }
        };
        let mut operations = Vec::new();
        for group in ["m_PreEmissionOperators", "m_Emitters", "m_Initializers", "m_Operators",
                      "m_ForceGenerators", "m_Constraints", "m_Renderers"] {
            for op in enabled_items(&kv, group) {
                operations.push((group, op.get("_class").and_then(KvValue::as_string)));
            }
        }
        let edges: Vec<_> = kv.get("m_Children").and_then(KvValue::as_array)
            .into_iter().flatten().filter(|ch|
                ch.get("m_bDisableChild").and_then(KvValue::as_bool) != Some(true)
            ).map(|ch| (
                ch.get("m_ChildRef").and_then(KvValue::as_string).map(normalize_canonical),
                ch.get("m_flDelay").and_then(kv_f32).unwrap_or(0.0),
                ch.get("m_bEndCap").and_then(KvValue::as_bool).unwrap_or(false)
            )).collect();
        writeln!(output, "{}", json!({
            "key": path, "id": format!("{id:016x}"), "ops": operations, "edges": edges,
        }))?;
    }
    output.flush()?;
    println!("DM_PARTICLE_INVENTORY definitions={} failed={missing}", keys.len());
    assert_eq!(missing, 0, "inventory includes parse failures");
    Ok(())
}

#[test]
#[cfg(test)]
fn cable_material_never_whitewashes_a_missing_resource() {
    let Some(archive) = VpkParticleArchive::open_default() else { return };
    assert!(cable_material(&archive, "materials/invalid/absent_cable_probe.vmat").is_none());
}

#[test]
#[cfg(test)]
fn direction_remap_authored_axis_is_not_normalized() {
    let apply = |axis, degrees, v| direction_remap_matrix(axis, degrees) * v;
    assert!(apply(Vec3::Z, 90., Vec3::X).distance(Vec3::Y) < 1e-6);
    assert!(apply(Vec3::ZERO, 180., Vec3::X).distance(-Vec3::X) < 1e-6);
    assert!(apply(2. * Vec3::Z, 90., Vec3::X).distance(2. * Vec3::Y) < 1e-6);
    assert!(apply(Vec3::splat(2.), 0., Vec3::Z).distance(Vec3::Z) < 1e-6);
}

// D08 reference geometry witness only. An expanded local box is not a posed
// model, nor evidence that a particle should appear at the actor's current root.
#[cfg(test)]
mod hitbox_reference_probe {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Bounds {
        min: Vec3,
        max: Vec3,
    }

    fn reference_bounds(raw_shape: u8, a: Vec3, b: Vec3, radius: f32) -> Option<Bounds> {
        if !a.is_finite() || !b.is_finite() || !radius.is_finite() || radius < 0.0 {
            return None;
        }
        let r = Vec3::splat(radius);
        let (min, max) = match raw_shape {
            0 if a.cmple(b).all() => (a, b),
            1 => (a - r, a + r),
            2 => (a.min(b) - r, a.max(b) + r),
            _ => return None,
        };
        (min.is_finite() && max.is_finite()).then_some(Bounds { min, max })
    }

    impl Bounds {
        fn point(&self, fractions: Vec3) -> Option<Vec3> {
            if !fractions.is_finite() || !fractions.cmpge(Vec3::ZERO).all()
                || !fractions.cmple(Vec3::ONE).all()
            {
                return None;
            }
            let p = self.min + (self.max - self.min) * fractions;
            p.is_finite().then_some(p)
        }
    }

    #[test]
    fn hitbox_reference_expands_ordered_capsule_endpoints_without_inventing_pose() {
        let a = Vec3::new(8., 4., -3.);
        let b = Vec3::new(-2., -4., 7.);
        let capsule = reference_bounds(2, a, b, 2.).unwrap();
        assert_eq!(capsule.min, Vec3::new(-4., -6., -5.));
        assert_eq!(capsule.max, Vec3::new(10., 6., 9.));
        assert_eq!(reference_bounds(2, b, a, 2.), Some(capsule));
        let sphere = reference_bounds(1, a, b, 2.).unwrap();
        assert_eq!(sphere.point(Vec3::splat(0.5)), Some(a));
        assert_eq!(sphere.point(Vec3::new(0., 1., 0.5)), Some(a + Vec3::new(-2., 2., 0.)));
        assert_eq!(sphere.point(Vec3::new(0., 1.5, 0.5)), None);
        let bbox = reference_bounds(0, Vec3::ZERO, Vec3::new(3., 6., 9.), 0.).unwrap();
        assert_eq!(bbox.point(Vec3::new(1., 0., 0.5)), Some(Vec3::new(3., 0., 4.5)));
        assert!(reference_bounds(0, a, b, 2.).is_none());
        assert!(reference_bounds(2, a, b, -4.).is_none());
        assert!(reference_bounds(4, a, b, 0.).is_none());
        assert!(reference_bounds(2, a, Vec3::NAN, 4.).is_none());
        assert_eq!(bbox.point(Vec3::NAN), None);
    }
    fn read_raw_hitbox(data: &KvValue, index: i64) -> Result<(u8, Vec3, Vec3, f32), &'static str> {
        let sets = data.get("m_hitboxsets").ok_or("missing m_hitboxsets")?
            .as_array().ok_or("m_hitboxsets is not an array")?;
        let [set] = sets else { return Err("not exactly one authored set") };
        let boxes = set.get("value").ok_or("hitbox set missing value")?
            .get("m_HitBoxes").ok_or("set missing m_HitBoxes")?
            .as_array().ok_or("m_HitBoxes is not an array")?;
        let mut rows = boxes.iter().filter(|row| {
            row.get("m_nHitBoxIndex").and_then(KvValue::as_i64) == Some(index)
        });
        let row = rows.next().ok_or("no authored row for index")?;
        if rows.next().is_some() { return Err("duplicate authored row for index") }
        Ok((
            row.get("m_nShapeType").and_then(KvValue::as_i64)
                .and_then(|n| u8::try_from(n).ok()).ok_or("missing/invalid m_nShapeType")?,
            row.get("m_vMinBounds").and_then(kv_vec3).ok_or("missing/invalid m_vMinBounds")?,
            row.get("m_vMaxBounds").and_then(kv_vec3).ok_or("missing/invalid m_vMaxBounds")?,
            row.get("m_flShapeRadius").and_then(kv_f32).ok_or("missing/invalid m_flShapeRadius")?,
        ))
    }

    fn trace_hitbox_metadata(data: &KvValue, path: &str, index: i64, reason: &str) {
        let keys = |value: &KvValue| match value {
            KvValue::Object(fields) => fields.keys().take(32).cloned().collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let sets = data.get("m_hitboxsets");
        let Some(sets) = sets.and_then(KvValue::as_array) else {
            eprintln!("D08 {path} index={index} cause={reason} root_keys={:?} hitbox_field_keys={:?}",
                keys(data), sets.map(keys));
            return;
        };
        eprintln!("D08 {path} index={index} cause={reason} set_count={}", sets.len());
        for set in sets.iter().take(8) {
            let value = set.get("value");
            let boxes = value.and_then(|v| v.get("m_HitBoxes")).and_then(KvValue::as_array);
            eprintln!("D08 set key={:?} name={:?} hash={:?} set_value_keys={:?} rows={:?}",
                set.get("key"),
                value.and_then(|v| v.get("m_name")),
                value.and_then(|v| v.get("m_nNameHash")),
                value.map(keys), boxes.map(<[_]>::len));
            if let Some(boxes) = boxes {
                let indexes = boxes.iter().take(32)
                    .map(|r| r.get("m_nHitBoxIndex")).collect::<Vec<_>>();
                let candidates = boxes.iter().filter(|r| {
                    r.get("m_nHitBoxIndex").and_then(KvValue::as_i64) == Some(index)
                }).take(3).collect::<Vec<_>>();
                eprintln!("D08 authored indexes={indexes:?}, exact rows={candidates:?}");
                if candidates.is_empty() {
                    // Show field names only, never infer an ordinal from the first row.
                    eprintln!("D08 first row field keys={:?}", boxes.first().map(keys));
                }
            }
        }
    }

    fn same_kv3(a: &KvValue, b: &KvValue) -> bool {
        match (a, b) {
            (KvValue::Null, KvValue::Null) => true,
            (KvValue::Bool(a), KvValue::Bool(b)) => a == b,
            (KvValue::Int(a), KvValue::Int(b)) => a == b,
            (KvValue::UInt(a), KvValue::UInt(b)) => a == b,
            (KvValue::Float(a), KvValue::Float(b)) => a.to_bits() == b.to_bits(),
            (KvValue::String(a), KvValue::String(b)) => a == b,
            (KvValue::Binary(a), KvValue::Binary(b)) => a == b,
            (KvValue::Array(a), KvValue::Array(b)) =>
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_kv3(a, b)),
            (KvValue::Object(a), KvValue::Object(b)) =>
                a.len() == b.len() && a.iter().zip(b).all(|((ak, av), (bk, bv))| ak == bk && same_kv3(av, bv)),
            _ => false,
        }
    }

    /// The caller is a static metadata witness, not a loaded actor or renderer.
    /// Use validated CTRL links, not the first MDAT, and demand consensus before
    /// selecting an authored set. The caller still rejects multiple set names.
    fn referenced_mdat_hitboxes(archive: &VpkParticleArchive, path: &str) -> Result<KvValue> {
        let bytes = archive.extract_entry(&compiled_path(path))?;
        let source = S2Resource::parse(bytes)?;
        let mut ctrls = source.blocks.iter().filter(|block| block.name == "CTRL");
        let ctrl = ctrls.next().ok_or_else(|| anyhow!("{path}: missing CTRL"))?;
        anyhow::ensure!(ctrls.next().is_none(), "{path}: duplicate CTRL");
        let range = |block: &source2_model::resource::ResourceBlock| {
            let end = block.offset.checked_add(block.size)?;
            source.data.get(block.offset..end)
        };
        let raw_ctrl = range(ctrl).ok_or_else(|| anyhow!("{path}: invalid CTRL extent"))?;
        let ctrl = decode_kv3(raw_ctrl)?;
        let meshes = ctrl.get("embedded_meshes").and_then(KvValue::as_array)
            .ok_or_else(|| anyhow!("{path}: CTRL missing embedded_meshes"))?;
        anyhow::ensure!(!meshes.is_empty() && meshes.len() <= 128, "{path}: unsupported CTRL mesh count");
        let mut seen_block = HashSet::new();
        let mut seen_mesh = HashSet::new();
        let mut tables = None;
        for mesh in meshes {
            let mesh_id = mesh.get("m_nMeshIndex").and_then(KvValue::as_u32)
                .ok_or_else(|| anyhow!("{path}: missing authored mesh index"))?;
            let block_id = mesh.get("m_nDataBlock").and_then(KvValue::as_u32)
                .ok_or_else(|| anyhow!("{path} mesh {mesh_id}: missing authored MDAT index"))? as usize;
            anyhow::ensure!(seen_mesh.insert(mesh_id) && seen_block.insert(block_id),
                "{path} mesh {mesh_id}: ambiguous embedded link to block {block_id}");
            let block = source.blocks.get(block_id).filter(|block| block.name == "MDAT")
                .ok_or_else(|| anyhow!("{path} mesh {mesh_id}: CTRL block {block_id} is not MDAT"))?;
            let raw = range(block).ok_or_else(|| anyhow!("{path} MDAT {block_id}: invalid extent"))?;
            let mdat = decode_kv3(raw).map_err(|error| anyhow!("{path} MDAT {block_id}: {error}"))?;
            let set = mdat.get("m_hitboxsets").filter(|set| {
                set.as_array().is_some_and(|rows| !rows.is_empty())
            }).ok_or_else(|| anyhow!("{path} MDAT {block_id}: missing/empty authored hitboxes"))?;
            if let Some(first) = &tables {
                anyhow::ensure!(same_kv3(first, set), "{path} MDAT {block_id}: conflicting authored hitbox table");
            } else {
                tables = Some(set.clone());
            }
        }
        let mdat_count = source.blocks.iter().filter(|b| b.name == "MDAT").count();
        anyhow::ensure!(seen_block.len() == mdat_count,
            "{path}: {} referenced MDAT blocks vs {mdat_count} total", seen_block.len());
        let tables = tables.ok_or_else(|| anyhow!("{path}: no MDAT hitbox table"))?;
        eprintln!("D08 {path}: {} CTRL-linked MDAT, {} authored sets", seen_block.len(),
            tables.as_array().unwrap().len());
        Ok(KvValue::Object(std::collections::BTreeMap::from([("m_hitboxsets".to_owned(), tables)])))
    }

    #[test]
    fn embedded_hitbox_consensus_rejects_changed_metadata_under_the_same_name() {
        let make = |radius| KvValue::Array(vec![KvValue::Object(std::collections::BTreeMap::from([
            ("key".into(), KvValue::String("default".into())),
            ("m_flShapeRadius".into(), KvValue::Float(radius)),
        ]))]);
        let original = make(2.);
        assert!(same_kv3(&original, &original.clone()));
        assert!(!same_kv3(&original, &make(2.5)));
        assert!(!same_kv3(&original, &KvValue::Array(Vec::new())));
    }

    #[test]
    #[ignore = "mounted game VMDLs; static geometry only"]
    fn mounted_hitbox_reference_checks_bebop_nurse_and_ambiguous_baba_sets() {
        let archive = VpkParticleArchive::open_default().expect("mounted game archive");
        let bebop_path = "models/heroes_staging/bebop/bebop.vmdl";
        let nurse_path = "models/heroes_wip/nurse/nurse.vmdl";
        let baba_path = "models/heroes_wip/baba/baba.vmdl";
        for path in [bebop_path, nurse_path, baba_path] {
            let data = archive.parse_kv3_data(path).unwrap();
            assert!(data.get("m_hitboxsets").is_none(), "{path}: no DATA table substitution");
            assert!(data.get("m_refPhysicsHitboxData").and_then(KvValue::as_array)
                .is_some_and(|refs| refs.is_empty()), "{path}: unsupported external table source");
        }
        let bebop = referenced_mdat_hitboxes(&archive, bebop_path).unwrap();
        let nurse = referenced_mdat_hitboxes(&archive, nurse_path).unwrap();
        let baba = referenced_mdat_hitboxes(&archive, baba_path).unwrap();
        let mut failures = Vec::new();
        for (model, path, index, shape) in [
            (&bebop, bebop_path, 0, 2), (&bebop, bebop_path, 5, 1), (&bebop, bebop_path, 12, 0),
            (&nurse, nurse_path, 0, 2), (&nurse, nurse_path, 23, 1),
        ] {
            let (raw, a, b, radius) = match read_raw_hitbox(model, index) {
                Ok(row) => row,
                Err(reason) => {
                    trace_hitbox_metadata(model, path, index, reason);
                    failures.push((path, index, reason));
                    continue;
                }
            };
            eprintln!("D08 {path} index={index} shape={raw} endpoints={a:?}/{b:?} radius={radius}");
            assert_eq!(raw, shape, "D08 {path} index={index}");
            let bounds = reference_bounds(raw, a, b, radius).unwrap();
            let center = bounds.point(Vec3::splat(0.5)).unwrap();
            assert!(center.is_finite());
            match shape {
                2 => {
                    let span = bounds.max - bounds.min;
                    assert!(span.distance((b - a).abs() + Vec3::splat(2. * radius)) < 0.001);
                    assert!(center.distance((a + b) * 0.5) < 0.001);
                }
                1 => {
                    assert!(center.distance(a) < 0.001);
                    assert!(bounds.max.distance(a + Vec3::splat(radius)) < 0.001);
                }
                _ => {
                    assert_eq!((bounds.min, bounds.max), (a,b));
                }
            }
        }
        if let Ok((_, sphere, _, _)) = read_raw_hitbox(&nurse, 23) {
            assert!(sphere.distance(Vec3::new(1.013852, 0., 3.311718)) < 0.001);
        }
        let no_such_index = read_raw_hitbox(&bebop, 65_535);
        assert!(no_such_index.is_err());
        let ambiguous = read_raw_hitbox(&baba, 0);
        let baba_sets = baba.get("m_hitboxsets").and_then(KvValue::as_array);
        eprintln!("D08 Baba index=0 set_count={:?} selection={ambiguous:?}", baba_sets.map(<[_]>::len));
        assert!(
            failures.is_empty() && no_such_index == Err("no authored row for index")
                && baba_sets.is_some_and(|sets| sets.len() > 1)
                && ambiguous == Err("not exactly one authored set"),
            "D08 strict witness failures: {failures:?}; absent index={no_such_index:?}; Baba={ambiguous:?}"
        );
    }
}
