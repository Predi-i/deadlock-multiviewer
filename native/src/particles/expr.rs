use bevy::math::Vec3;
use source2_model::kv3::KvValue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetMethod {
    Set,
    ScaleInitial,
    AddToInitial,
    ScaleCurrent,
    AddToCurrent,
    RampCurrent,
}

impl SetMethod {
    pub(crate) fn parse(kv: &KvValue) -> Self {
        match kv.as_string().unwrap_or("") {
            "PARTICLE_SET_SCALE_INITIAL_VALUE" => Self::ScaleInitial,
            "PARTICLE_SET_ADD_TO_INITIAL_VALUE" => Self::AddToInitial,
            "PARTICLE_SET_SCALE_CURRENT_VALUE" => Self::ScaleCurrent,
            "PARTICLE_SET_ADD_TO_CURRENT_VALUE" => Self::AddToCurrent,
            "PARTICLE_SET_RAMP_CURRENT_VALUE" => Self::RampCurrent,
            _ => Self::Set,
        }
    }

    #[inline]
    pub(crate) fn apply(self, initial: f32, current: f32, value: f32, dt: f32) -> f32 {
        match self {
            Self::Set => value,
            Self::ScaleInitial => initial * value,
            Self::AddToInitial => initial + value,
            Self::ScaleCurrent => current * value,
            Self::AddToCurrent => current + value,
            Self::RampCurrent => current + value * dt,
        }
    }

    #[inline]
    pub(crate) fn apply_vec(self, initial: Vec3, current: Vec3, value: Vec3, dt: f32) -> Vec3 {
        match self {
            Self::Set => value,
            Self::ScaleInitial => initial * value,
            Self::AddToInitial => initial + value,
            Self::ScaleCurrent => current * value,
            Self::AddToCurrent => current + value,
            Self::RampCurrent => current + value * dt,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SplinePoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

#[derive(Clone, Debug)]
pub(crate) enum FloatSource {
    Literal(f32),
    RandomUniform(f32, f32),
    RandomBiased {
        lo: f32,
        hi: f32,
        bias: f32,
        exponential: bool,
    },
    ParticleAge,
    ParticleAgeNormalized,
    ParticleLifetime,
    ParticleNumber,
    ParticleNumberNormalized,
    ParticleSpeed,
    ParticleNoise { min: f32, max: f32, scale: f32 },
    ParticleFloat(u32),
    ParticleVectorComponent { attr: u32, component: u8 },
    ControlPointComponent { cp: u8, component: u8 },
    ControlPointSpeed { cp: u8 },
    CollectionAge,
    EmitterAge,
    DistanceToCp { cp: u8 },
}

#[derive(Clone, Debug)]
pub(crate) enum FloatMap {
    Direct,
    Mult(f32),
    Remap {
        in_min: f32,
        in_max: f32,
        out_min: f32,
        out_max: f32,
        clamp: bool,
        /// Schlick bias in (0.001, 0.999), where 0.5 is linear.
        schlick_bias: f32,
    },
    Curve(Vec<SplinePoint>),
    Notched {
        range_min: f32,
        range_max: f32,
        out_inside: f32,
        out_outside: f32,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct FloatExpr {
    pub(crate) source: FloatSource,
    pub(crate) map: FloatMap,
}

impl Default for FloatExpr {
    fn default() -> Self {
        Self::literal(0.0)
    }
}

impl FloatExpr {
    /// Inputs consulted by the runtime expression, independent of which
    /// value a replay happened to supply. FloatMap only transforms that value.
    #[cfg(test)]
    pub(crate) fn render_cp_reads(&self) -> (u64, u64) {
        use FloatSource::*;
        let bit = |cp: u8| 1u64 << cp.min(63);
        match self.source {
            ControlPointComponent { cp, .. } | DistanceToCp { cp } => (bit(cp), 0),
            ControlPointSpeed { cp } => (0, bit(cp)),
            Literal(_) | RandomUniform(..) | RandomBiased { .. } | ParticleAge
            | ParticleAgeNormalized | ParticleLifetime | ParticleNumber
            | ParticleNumberNormalized | ParticleSpeed | ParticleNoise { .. }
            | ParticleFloat(_) | ParticleVectorComponent { .. } | CollectionAge | EmitterAge => (0, 0),
        }
    }

    pub(crate) fn literal(v: f32) -> Self {
        Self {
            source: FloatSource::Literal(v),
            map: FloatMap::Direct,
        }
    }

    pub(crate) fn parse(kv: Option<&KvValue>, default: f32) -> Self {
        let Some(v) = kv else {
            return Self::literal(default);
        };
        if let Some(n) = kv_f32(v) {
            return Self::literal(n);
        }
        let ty = v
            .get("m_nType")
            .and_then(KvValue::as_string)
            .unwrap_or("PF_TYPE_LITERAL");
        let source = match ty {
            "PF_TYPE_LITERAL" => {
                FloatSource::Literal(v.get("m_flLiteralValue").and_then(kv_f32).unwrap_or(default))
            }
            "PF_TYPE_RANDOM_UNIFORM" => {
                let lo = v.get("m_flRandomMin").and_then(kv_f32).unwrap_or(0.0);
                let hi = v.get("m_flRandomMax").and_then(kv_f32).unwrap_or(1.0);
                FloatSource::RandomUniform(lo, hi)
            }
            "PF_TYPE_RANDOM_BIASED" => {
                let lo = v.get("m_flRandomMin").and_then(kv_f32).unwrap_or(0.0);
                let hi = v.get("m_flRandomMax").and_then(kv_f32).unwrap_or(1.0);
                let bias = v
                    .get("m_flBiasParameter")
                    .and_then(kv_f32)
                    .unwrap_or(0.0)
                    .clamp(-0.98, 0.98);
                let exponential = v
                    .get("m_nBiasType")
                    .and_then(KvValue::as_string)
                    == Some("PF_BIAS_TYPE_EXPONENTIAL");
                FloatSource::RandomBiased {
                    lo,
                    hi,
                    bias,
                    exponential,
                }
            }
            "PF_TYPE_PARTICLE_AGE" => FloatSource::ParticleAge,
            "PF_TYPE_PARTICLE_AGE_NORMALIZED" => FloatSource::ParticleAgeNormalized,
            "PF_TYPE_PARTICLE_LIFETIME" => FloatSource::ParticleLifetime,
            "PF_TYPE_PARTICLE_NUMBER" => FloatSource::ParticleNumber,
            "PF_TYPE_PARTICLE_NUMBER_NORMALIZED" => FloatSource::ParticleNumberNormalized,
            "PF_TYPE_PARTICLE_SPEED" => FloatSource::ParticleSpeed,
            "PF_TYPE_PARTICLE_NOISE" => FloatSource::ParticleNoise {
                min: v.get("m_flNoiseOutputMin").and_then(kv_f32).unwrap_or(0.0),
                max: v.get("m_flNoiseOutputMax").and_then(kv_f32).unwrap_or(1.0),
                scale: v.get("m_flNoiseScale").and_then(kv_f32).unwrap_or(0.1),
            },
            "PF_TYPE_PARTICLE_FLOAT" => {
                let attr = v
                    .get("m_nScalarAttribute")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(3) as u32;
                FloatSource::ParticleFloat(attr)
            }
            "PF_TYPE_PARTICLE_VECTOR_COMPONENT" => {
                let attr = v
                    .get("m_nVectorAttribute")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(6) as u32;
                let component = v
                    .get("m_nVectorComponent")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 2) as u8;
                FloatSource::ParticleVectorComponent { attr, component }
            }
            "PF_TYPE_CONTROL_POINT_COMPONENT" => {
                let cp = v
                    .get("m_nControlPoint")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                let component = v
                    .get("m_nVectorComponent")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 2) as u8;
                FloatSource::ControlPointComponent { cp, component }
            }
            "PF_TYPE_CONTROL_POINT_SPEED" => {
                let cp = v
                    .get("m_nControlPoint")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                FloatSource::ControlPointSpeed { cp }
            }
            "PF_TYPE_COLLECTION_AGE" => FloatSource::CollectionAge,
            "PF_TYPE_EMITTER_AGE" => FloatSource::EmitterAge,
            "PF_TYPE_CLOSEST_CAMERA_DISTANCE" => FloatSource::Literal(250.0),
            "PF_TYPE_CONTROL_POINT_DISTANCE" => {
                let cp = v
                    .get("m_nControlPoint")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                FloatSource::DistanceToCp { cp }
            }
            _ => FloatSource::Literal(v.get("m_flLiteralValue").and_then(kv_f32).unwrap_or(default)),
        };

        let map_type = v
            .get("m_nMapType")
            .and_then(KvValue::as_string)
            .unwrap_or("PF_MAP_TYPE_DIRECT");
        let mult_factor = v.get("m_flMultFactor").and_then(kv_f32).unwrap_or(1.0);
        let map = match map_type {
            "PF_MAP_TYPE_MULT" => FloatMap::Mult(mult_factor),
            "PF_MAP_TYPE_REMAP" | "PF_MAP_TYPE_REMAP_BIASED" => {
                let in_min = v.get("m_flInput0").and_then(kv_f32).unwrap_or(0.0);
                let in_max = v.get("m_flInput1").and_then(kv_f32).unwrap_or(1.0);
                let out_min = v.get("m_flOutput0").and_then(kv_f32).unwrap_or(0.0);
                let out_max = v.get("m_flOutput1").and_then(kv_f32).unwrap_or(1.0);
                let clamp = v
                    .get("m_bMapClamped")
                    .and_then(KvValue::as_bool)
                    .unwrap_or(true);
                // Source 2 m_flBiasParameter is in [-1, 1] with 0 = linear.
                let bias_param = v.get("m_flBiasParameter").and_then(kv_f32).unwrap_or(0.0);
                let schlick_bias = if map_type == "PF_MAP_TYPE_REMAP_BIASED" {
                    (bias_param * 0.5 + 0.5).clamp(0.001, 0.999)
                } else {
                    0.5
                };
                FloatMap::Remap {
                    in_min,
                    in_max,
                    out_min,
                    out_max,
                    clamp,
                    schlick_bias,
                }
            }
            "PF_MAP_TYPE_CURVE" => {
                let mut pts = Vec::new();
                if let Some(spline) = v
                    .get("m_Curve")
                    .and_then(|c| c.get("m_spline"))
                    .and_then(KvValue::as_array)
                {
                    for p in spline {
                        if let (Some(x), Some(y)) =
                            (p.get("x").and_then(kv_f32), p.get("y").and_then(kv_f32))
                        {
                            pts.push(SplinePoint { x, y });
                        }
                    }
                    pts.sort_by(|a, b| a.x.total_cmp(&b.x));
                }
                if pts.is_empty() {
                    FloatMap::Direct
                } else {
                    FloatMap::Curve(pts)
                }
            }
            "PF_MAP_TYPE_NOTCHED" => {
                let range_min = v
                    .get("m_flNotchedRangeMin")
                    .or_else(|| v.get("m_nNotchedRangeMin"))
                    .and_then(kv_f32)
                    .unwrap_or(0.0);
                let range_max = v
                    .get("m_flNotchedRangeMax")
                    .or_else(|| v.get("m_nNotchedRangeMax"))
                    .and_then(kv_f32)
                    .unwrap_or(1.0);
                let out_inside = v
                    .get("m_flNotchedOutputInside")
                    .and_then(kv_f32)
                    .unwrap_or(1.0);
                let out_outside = v
                    .get("m_flNotchedOutputOutside")
                    .and_then(kv_f32)
                    .unwrap_or(0.0);
                FloatMap::Notched {
                    range_min,
                    range_max,
                    out_inside,
                    out_outside,
                }
            }
            _ => FloatMap::Direct,
        };

        Self { source, map }
    }

    pub(crate) fn eval(&self, ctx: &EvalCtx<'_>, rng: &mut Rng) -> f32 {
        let raw = match self.source {
            // In Source 2, PF_TYPE_LITERAL always returns its literal value directly without
            // applying stale m_nMapType / m_flMultFactor fields left over in KV3.
            FloatSource::Literal(v) => return v,
            FloatSource::RandomUniform(lo, hi) => lo + (hi - lo) * rng.next_f32(),
            FloatSource::RandomBiased {
                lo,
                hi,
                bias,
                exponential,
            } => {
                let u = rng.next_f32();
                let t = apply_s2_bias(u, bias, exponential);
                lo + (hi - lo) * t
            }
            FloatSource::ParticleAge => ctx.particle_age,
            FloatSource::ParticleAgeNormalized => ctx.particle_age_norm,
            FloatSource::ParticleLifetime => ctx.particle_lifetime,
            FloatSource::ParticleNumber => ctx.particle_number as f32,
            FloatSource::ParticleNumberNormalized => ctx.particle_number_norm,
            FloatSource::ParticleSpeed => ctx.particle_speed,
            FloatSource::ParticleNoise { min, max, scale } => {
                let p = ctx.particle_pos * scale;
                let s = (p.x * 1.17 + p.y * 2.31 + p.z * 0.73 + ctx.collection_age * 1.3).sin()
                    * 0.5
                    + 0.5;
                min + (max - min) * s
            }
            FloatSource::ParticleFloat(attr) => ctx.particle_attr(attr),
            FloatSource::ParticleVectorComponent { attr, component } => {
                let vec = ctx.particle_vec_attr(attr);
                match component {
                    0 => vec.x,
                    1 => vec.y,
                    _ => vec.z,
                }
            }
            FloatSource::ControlPointComponent { cp, component } => {
                let pos = ctx.cp_pos(cp);
                match component {
                    0 => pos.x,
                    1 => pos.y,
                    _ => pos.z,
                }
            }
            FloatSource::ControlPointSpeed { cp } => ctx.cp_speed(cp),
            FloatSource::CollectionAge | FloatSource::EmitterAge => ctx.collection_age,
            FloatSource::DistanceToCp { cp } => ctx.particle_pos.distance(ctx.cp_pos(cp)),
        };

        match &self.map {
            FloatMap::Direct => raw,
            FloatMap::Mult(m) => raw * *m,
            FloatMap::Remap {
                in_min,
                in_max,
                out_min,
                out_max,
                clamp,
                schlick_bias,
            } => {
                let denom = in_max - in_min;
                let mut t = if denom.abs() > 1e-6 {
                    (raw - in_min) / denom
                } else {
                    0.0
                };
                if *clamp {
                    t = t.clamp(0.0, 1.0);
                }
                if (*schlick_bias - 0.5).abs() > 1e-4 && t > 0.0 && t < 1.0 {
                    t = t / (((1.0 / *schlick_bias) - 2.0) * (1.0 - t) + 1.0);
                }
                out_min + (out_max - out_min) * t
            }
            FloatMap::Curve(pts) => sample_spline(pts, raw),
            FloatMap::Notched {
                range_min,
                range_max,
                out_inside,
                out_outside,
            } => {
                if raw >= *range_min && raw <= *range_max {
                    *out_inside
                } else {
                    *out_outside
                }
            }
        }
    }
}

#[inline]
pub(crate) fn apply_s2_bias(u: f32, bias: f32, exponential: bool) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if bias.abs() < 1e-4 || u <= 0.0 || u >= 1.0 {
        return u;
    }
    if exponential {
        let exp = if bias < 0.0 {
            1.0 / (1.0 + bias.clamp(-0.98, 0.0))
        } else {
            1.0 - bias.clamp(0.0, 0.98)
        };
        u.powf(exp)
    } else {
        let b = (bias * 0.5 + 0.5).clamp(0.001, 0.999);
        u / (((1.0 / b) - 2.0) * (1.0 - u) + 1.0)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum VecExpr {
    Literal(Vec3),
    Color(Vec3),
    RandomUniform(Vec3, Vec3),
    ControlPointPos(u8),
    ParticleColor,
    FloatComponents(Box<FloatExpr>, Box<FloatExpr>, Box<FloatExpr>),
    ColorCurve(Vec<(f32, Vec3)>, Option<Box<FloatExpr>>),
}

impl VecExpr {
    #[cfg(test)]
    pub(crate) fn render_cp_reads(&self) -> (u64, u64) {
        match self {
            Self::ControlPointPos(cp) => (1u64 << (*cp).min(63), 0),
            Self::FloatComponents(x, y, z) => [x, y, z].into_iter().fold((0, 0), |(p, s), expr| {
                let (position, speed) = expr.render_cp_reads();
                (p | position, s | speed)
            }),
            Self::ColorCurve(_, Some(input)) => input.render_cp_reads(),
            Self::Literal(_) | Self::Color(_) | Self::RandomUniform(..) | Self::ParticleColor
            | Self::ColorCurve(_, None) => (0, 0),
        }
    }

    pub(crate) fn parse(kv: Option<&KvValue>, default: Vec3) -> Self {
        let Some(v) = kv else {
            return Self::Literal(default);
        };
        if let Some(vec) = kv_vec3(v) {
            return Self::Literal(vec);
        }
        let ty = v
            .get("m_nType")
            .and_then(KvValue::as_string)
            .unwrap_or("PVEC_TYPE_LITERAL");
        match ty {
            "PVEC_TYPE_LITERAL" => {
                Self::Literal(v.get("m_vLiteralValue").and_then(kv_vec3).unwrap_or(default))
            }
            "PVEC_TYPE_LITERAL_COLOR" => {
                let c = v
                    .get("m_LiteralColor")
                    .and_then(kv_color_rgb)
                    .unwrap_or(default);
                Self::Color(c)
            }
            "PVEC_TYPE_CP_VALUE" => {
                let cp = v
                    .get("m_nControlPoint")
                    .and_then(KvValue::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 63) as u8;
                Self::ControlPointPos(cp)
            }
            "PVEC_TYPE_PARTICLE_VECTOR" => Self::ParticleColor,
            "PVEC_TYPE_FLOAT_COMPONENTS" => {
                let x = FloatExpr::parse(v.get("m_FloatComponentX"), default.x);
                let y = FloatExpr::parse(v.get("m_FloatComponentY"), default.y);
                let z = FloatExpr::parse(v.get("m_FloatComponentZ"), default.z);
                if let (
                    FloatSource::Literal(lx),
                    FloatSource::Literal(ly),
                    FloatSource::Literal(lz),
                ) = (&x.source, &y.source, &z.source)
                {
                    Self::Literal(Vec3::new(*lx, *ly, *lz))
                } else {
                    Self::FloatComponents(Box::new(x), Box::new(y), Box::new(z))
                }
            }
            "PVEC_TYPE_RANDOM_UNIFORM" | "PVEC_TYPE_RANDOM_UNIFORM_OFFSET" => {
                let lo = v.get("m_vRandomMin").and_then(kv_vec3).unwrap_or(default);
                let hi = v.get("m_vRandomMax").and_then(kv_vec3).unwrap_or(default);
                Self::RandomUniform(lo, hi)
            }
            "PVEC_TYPE_FLOAT_INTERP_GRADIENT" => {
                let mut stops = Vec::new();
                if let Some(arr) = v
                    .get("m_Gradient")
                    .and_then(|g| g.get("m_Stops"))
                    .and_then(KvValue::as_array)
                {
                    for s in arr {
                        let pos = s.get("m_flPosition").and_then(kv_f32).unwrap_or(0.0);
                        if let Some(col) = s.get("m_Color").and_then(kv_color_rgb) {
                            stops.push((pos, col));
                        }
                    }
                    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                }
                if stops.is_empty() {
                    Self::Literal(default)
                } else {
                    let input = v
                        .get("m_FloatInput")
                        .map(|f| FloatExpr::parse(Some(f), 0.0));
                    Self::ColorCurve(stops, input.map(Box::new))
                }
            }
            _ => {
                if let Some(c) = v.get("m_LiteralColor").and_then(kv_color_rgb) {
                    Self::Color(c)
                } else if let Some(vec) = v.get("m_vLiteralValue").and_then(kv_vec3) {
                    Self::Literal(vec)
                } else {
                    Self::Literal(default)
                }
            }
        }
    }

    pub(crate) fn parse_color_literal(kv: Option<&KvValue>, default: Vec3) -> Vec3 {
        let Some(v) = kv else {
            return default;
        };
        if let Some(c) = kv_color_rgb(v) {
            return c;
        }
        if let Some(c) = v.get("m_LiteralColor").and_then(kv_color_rgb) {
            return c;
        }
        if let Some(c) = v.get("m_vLiteralValue").and_then(kv_color_rgb) {
            return c;
        }
        default
    }

    pub(crate) fn eval(&self, ctx: &EvalCtx<'_>, rng: &mut Rng) -> Vec3 {
        match self {
            Self::Literal(v) | Self::Color(v) => *v,
            Self::RandomUniform(lo, hi) => Vec3::new(
                lo.x + (hi.x - lo.x) * rng.next_f32(),
                lo.y + (hi.y - lo.y) * rng.next_f32(),
                lo.z + (hi.z - lo.z) * rng.next_f32(),
            ),
            Self::ControlPointPos(cp) => ctx.cp_pos(*cp),
            Self::ParticleColor => ctx.particle_color,
            Self::FloatComponents(x, y, z) => {
                Vec3::new(x.eval(ctx, rng), y.eval(ctx, rng), z.eval(ctx, rng))
            }
            Self::ColorCurve(stops, input) => {
                let t = input
                    .as_ref()
                    .map_or(ctx.particle_age_norm, |expr| expr.eval(ctx, rng));
                sample_color_curve(stops, t)
            }
        }
    }
}

/// Compact storage for extended Source 2 per-particle scalar attributes beyond the core fields.
pub(crate) const EXTRA_FIELD_COUNT: usize = 8;

#[inline]
pub(crate) fn extra_field_slot(field: u32) -> Option<usize> {
    match field {
        12 => Some(0), // yaw
        18 => Some(1), // shader/radius/alpha2 scalar
        20 => Some(2), // pitch
        26 => Some(3), // alpha2 / trail texcoord
        27 => Some(4), // alpha2
        38 => Some(5), // shader_extra_data1 / manual frame / erosion
        39 => Some(6), // shader_extra_data2
        40 => Some(7), // shader_extra_data3
        _ => None,
    }
}

pub(crate) struct EvalCtx<'a> {
    pub(crate) collection_age: f32,
    pub(crate) particle_age: f32,
    pub(crate) particle_age_norm: f32,
    pub(crate) particle_lifetime: f32,
    pub(crate) particle_number: u32,
    pub(crate) particle_number_norm: f32,
    pub(crate) particle_speed: f32,
    pub(crate) particle_pos: Vec3,
    pub(crate) particle_vel: Vec3,
    pub(crate) particle_normal: Vec3,
    pub(crate) particle_color: Vec3,
    pub(crate) particle_radius: f32,
    pub(crate) particle_alpha: f32,
    pub(crate) particle_alpha2: f32,
    pub(crate) particle_rotation_deg: f32,
    pub(crate) particle_rot_speed_deg: f32,
    pub(crate) particle_trail_length: f32,
    pub(crate) particle_sequence: u32,
    pub(crate) particle_second_sequence: u32,
    pub(crate) particle_extra: &'a [f32; EXTRA_FIELD_COUNT],
    pub(crate) cp_positions: &'a [Vec3; 64],
    pub(crate) cp_speeds: &'a [f32; 64],
}

impl<'a> EvalCtx<'a> {
    #[inline]
    pub(crate) fn cp_pos(&self, cp: u8) -> Vec3 {
        self.cp_positions[cp.min(63) as usize]
    }

    #[inline]
    pub(crate) fn cp_speed(&self, cp: u8) -> f32 {
        self.cp_speeds[cp.min(63) as usize]
    }

    #[inline]
    pub(crate) fn particle_attr(&self, attr: u32) -> f32 {
        match attr {
            1 => self.particle_lifetime,
            3 => self.particle_radius,
            4 => self.particle_rotation_deg,
            5 => self.particle_rot_speed_deg,
            7 => self.particle_alpha,
            8 => self.particle_age,
            9 => self.particle_sequence as f32,
            10 => self.particle_trail_length,
            13 => self.particle_second_sequence as f32,
            16 => self.particle_alpha2,
            _ => extra_field_slot(attr).map_or(0.0, |slot| self.particle_extra[slot]),
        }
    }

    #[inline]
    pub(crate) fn particle_vec_attr(&self, attr: u32) -> Vec3 {
        match attr {
            0 => self.particle_pos,
            2 => self.particle_vel,
            6 => self.particle_color,
            21 => self.particle_normal,
            _ => Vec3::ZERO,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Rng(u32);

impl Rng {
    pub(crate) fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x9e37_79b9 } else { seed })
    }

    #[inline]
    pub(crate) fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    #[inline]
    pub(crate) fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    #[inline]
    pub(crate) fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

pub(crate) fn sample_spline(pts: &[SplinePoint], x: f32) -> f32 {
    if pts.is_empty() {
        return 0.0;
    }
    if x <= pts[0].x {
        return pts[0].y;
    }
    for w in pts.windows(2) {
        if x <= w[1].x {
            let span = (w[1].x - w[0].x).max(1e-6);
            let t = ((x - w[0].x) / span).clamp(0.0, 1.0);
            return w[0].y + (w[1].y - w[0].y) * t;
        }
    }
    pts[pts.len() - 1].y
}

pub(crate) fn sample_color_curve(stops: &[(f32, Vec3)], t: f32) -> Vec3 {
    if stops.is_empty() {
        return Vec3::ONE;
    }
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-6);
            let frac = ((t - w[0].0) / span).clamp(0.0, 1.0);
            return w[0].1.lerp(w[1].1, frac);
        }
    }
    stops[stops.len() - 1].1
}

pub(crate) fn kv_f32(v: &KvValue) -> Option<f32> {
    match v {
        KvValue::Float(x) => Some(*x as f32),
        KvValue::Int(x) => Some(*x as f32),
        KvValue::UInt(x) => Some(*x as f32),
        _ => None,
    }
}

pub(crate) fn kv_vec3(v: &KvValue) -> Option<Vec3> {
    let arr = v.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some(Vec3::new(
        kv_f32(&arr[0])?,
        kv_f32(&arr[1])?,
        kv_f32(&arr[2])?,
    ))
}

pub(crate) fn kv_color_rgb(v: &KvValue) -> Option<Vec3> {
    let arr = v.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let r = kv_f32(&arr[0])?;
    let g = kv_f32(&arr[1])?;
    let b = kv_f32(&arr[2])?;
    if r > 1.0 || g > 1.0 || b > 1.0 {
        Some(Vec3::new(r / 255.0, g / 255.0, b / 255.0))
    } else {
        Some(Vec3::new(r, g, b))
    }
}
