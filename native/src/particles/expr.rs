use bevy::math::Vec3;
use source2_model::kv3::KvValue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetMethod {
    Set,
    ScaleInitial,
    AddToInitial,
    ScaleCurrent,
    AddToCurrent,
}

impl SetMethod {
    pub(crate) fn parse(kv: &KvValue) -> Self {
        match kv.as_string().unwrap_or("") {
            "PARTICLE_SET_SCALE_INITIAL_VALUE" => Self::ScaleInitial,
            "PARTICLE_SET_ADD_TO_INITIAL_VALUE" => Self::AddToInitial,
            "PARTICLE_SET_SCALE_CURRENT_VALUE" => Self::ScaleCurrent,
            "PARTICLE_SET_ADD_TO_CURRENT_VALUE" => Self::AddToCurrent,
            _ => Self::Set,
        }
    }

    #[inline]
    pub(crate) fn apply(self, initial: f32, current: f32, value: f32) -> f32 {
        match self {
            Self::Set => value,
            Self::ScaleInitial => initial * value,
            Self::AddToInitial => initial + value,
            Self::ScaleCurrent => current * value,
            Self::AddToCurrent => current + value,
        }
    }

    #[inline]
    pub(crate) fn apply_vec(self, initial: Vec3, current: Vec3, value: Vec3) -> Vec3 {
        match self {
            Self::Set => value,
            Self::ScaleInitial => initial * value,
            Self::AddToInitial => initial + value,
            Self::ScaleCurrent => current * value,
            Self::AddToCurrent => current + value,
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
    ParticleAge,
    ParticleAgeNormalized,
    ParticleLifetime,
    ParticleNumber,
    ParticleNumberNormalized,
    ParticleSpeed,
    ParticleNoise { min: f32, max: f32, scale: f32 },
    ParticleFloat(u32),
    ControlPointComponent { cp: u8, component: u8 },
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
        bias: f32,
    },
    Curve(Vec<SplinePoint>),
}

#[derive(Clone, Debug)]
pub(crate) struct FloatExpr {
    pub(crate) source: FloatSource,
    pub(crate) map: FloatMap,
    pub(crate) mult_factor: f32,
}

impl Default for FloatExpr {
    fn default() -> Self {
        Self::literal(0.0)
    }
}

impl FloatExpr {
    pub(crate) fn literal(v: f32) -> Self {
        Self {
            source: FloatSource::Literal(v),
            map: FloatMap::Direct,
            mult_factor: 1.0,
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
            "PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED" => {
                let lo = v.get("m_flRandomMin").and_then(kv_f32).unwrap_or(0.0);
                let hi = v.get("m_flRandomMax").and_then(kv_f32).unwrap_or(1.0);
                FloatSource::RandomUniform(lo, hi)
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
            "PF_TYPE_COLLECTION_AGE" => FloatSource::CollectionAge,
            "PF_TYPE_EMITTER_AGE" => FloatSource::EmitterAge,
            "PF_TYPE_CONTROL_POINT_SPEED" => FloatSource::Literal(0.0),
            "PF_TYPE_PARTICLE_VECTOR_COMPONENT" => FloatSource::Literal(default),
            "PF_TYPE_CLOSEST_CAMERA_DISTANCE" => FloatSource::Literal(200.0),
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
                    .get("m_nBiasType")
                    .and_then(KvValue::as_string)
                    .is_some()
                    || v.get("m_flOutput0").is_some();
                let bias = v.get("m_flBiasParameter").and_then(kv_f32).unwrap_or(0.5);
                FloatMap::Remap {
                    in_min,
                    in_max,
                    out_min,
                    out_max,
                    clamp,
                    bias: if map_type == "PF_MAP_TYPE_REMAP_BIASED" {
                        bias.clamp(0.001, 0.999)
                    } else {
                        0.5
                    },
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
            _ => FloatMap::Direct,
        };

        Self {
            source,
            map,
            mult_factor,
        }
    }

    pub(crate) fn eval(&self, ctx: &EvalCtx<'_>, rng: &mut Rng) -> f32 {
        let raw = match self.source {
            FloatSource::Literal(v) => return v,
            FloatSource::RandomUniform(lo, hi) => lo + (hi - lo) * rng.next_f32(),
            FloatSource::ParticleAge => ctx.particle_age,
            FloatSource::ParticleAgeNormalized => ctx.particle_age_norm,
            FloatSource::ParticleLifetime => ctx.particle_lifetime,
            FloatSource::ParticleNumber => ctx.particle_number as f32,
            FloatSource::ParticleNumberNormalized => ctx.particle_number_norm,
            FloatSource::ParticleSpeed => ctx.particle_speed,
            FloatSource::ParticleNoise { min, max, scale } => {
                let p = ctx.particle_pos * scale;
                let s = (p.x * 1.17 + p.y * 2.31 + p.z * 0.73 + ctx.collection_age * 1.3).sin() * 0.5 + 0.5;
                min + (max - min) * s
            }
            FloatSource::ParticleFloat(attr) => ctx.particle_attr(attr),
            FloatSource::ControlPointComponent { cp, component } => {
                let pos = ctx.cp_pos(cp);
                match component {
                    0 => pos.x,
                    1 => pos.y,
                    _ => pos.z,
                }
            }
            FloatSource::CollectionAge | FloatSource::EmitterAge => ctx.collection_age,
            FloatSource::DistanceToCp { cp } => ctx.particle_pos.distance(ctx.cp_pos(cp)),
        };

        let mapped = match &self.map {
            FloatMap::Direct => raw,
            FloatMap::Mult(m) => raw * *m,
            FloatMap::Remap {
                in_min,
                in_max,
                out_min,
                out_max,
                clamp,
                bias,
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
                if (*bias - 0.5).abs() > 1e-4 && t > 0.0 && t < 1.0 {
                    t = t / (((1.0 / *bias) - 2.0) * (1.0 - t) + 1.0);
                }
                out_min + (out_max - out_min) * t
            }
            FloatMap::Curve(pts) => sample_spline(pts, raw),
        };

        if matches!(self.map, FloatMap::Direct) && !matches!(self.source, FloatSource::Literal(_)) {
            mapped * self.mult_factor
        } else {
            mapped
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum VecExpr {
    Literal(Vec3),
    Color(Vec3),
    RandomUniform(Vec3, Vec3),
    ControlPointPos(u8),
    ControlPointForward(u8),
    ParticleColor,
    ColorCurve(Vec<(f32, Vec3)>, Option<Box<FloatExpr>>),
}

impl VecExpr {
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
                let x = v
                    .get("m_FloatComponentX")
                    .and_then(|c| c.get("m_flLiteralValue"))
                    .and_then(kv_f32)
                    .unwrap_or(default.x);
                let y = v
                    .get("m_FloatComponentY")
                    .and_then(|c| c.get("m_flLiteralValue"))
                    .and_then(kv_f32)
                    .unwrap_or(default.y);
                let z = v
                    .get("m_FloatComponentZ")
                    .and_then(|c| c.get("m_flLiteralValue"))
                    .and_then(kv_f32)
                    .unwrap_or(default.z);
                Self::Literal(Vec3::new(x, y, z))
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

    pub(crate) fn eval(&self, ctx: &EvalCtx<'_>, rng: &mut Rng) -> Vec3 {
        match self {
            Self::Literal(v) | Self::Color(v) => *v,
            Self::RandomUniform(lo, hi) => Vec3::new(
                lo.x + (hi.x - lo.x) * rng.next_f32(),
                lo.y + (hi.y - lo.y) * rng.next_f32(),
                lo.z + (hi.z - lo.z) * rng.next_f32(),
            ),
            Self::ControlPointPos(cp) => ctx.cp_pos(*cp),
            Self::ControlPointForward(cp) => ctx.cp_forward(*cp),
            Self::ParticleColor => ctx.particle_color,
            Self::ColorCurve(stops, input) => {
                let t = input
                    .as_ref()
                    .map_or(ctx.particle_age_norm, |expr| expr.eval(ctx, rng));
                sample_color_curve(stops, t)
            }
        }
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
    pub(crate) particle_color: Vec3,
    pub(crate) particle_radius: f32,
    pub(crate) particle_alpha: f32,
    pub(crate) particle_rotation: f32,
    pub(crate) particle_rot_speed: f32,
    pub(crate) cp_positions: &'a [Vec3; 64],
    pub(crate) cp_forwards: &'a [Vec3; 64],
}

impl<'a> EvalCtx<'a> {
    #[inline]
    pub(crate) fn cp_pos(&self, cp: u8) -> Vec3 {
        self.cp_positions[cp.min(63) as usize]
    }

    #[inline]
    pub(crate) fn cp_forward(&self, cp: u8) -> Vec3 {
        self.cp_forwards[cp.min(63) as usize]
    }

    #[inline]
    pub(crate) fn particle_attr(&self, attr: u32) -> f32 {
        match attr {
            1 => self.particle_lifetime,
            3 => self.particle_radius,
            4 => self.particle_rotation,
            5 => self.particle_rot_speed,
            7 => self.particle_alpha,
            8 => self.particle_age,
            _ => 0.0,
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
