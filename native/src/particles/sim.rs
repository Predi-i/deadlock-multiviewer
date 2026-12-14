use std::{collections::HashMap, sync::Arc};

use bevy::math::{Mat3, Quat, Vec3};

use super::{
    archive::{
        CompiledSystem, EmitterDef, EndCapState, ForceDef, InitDef, MAX_SIM_PARTICLES, OpDef,
        PreEmissionDef, RendererDef, ScalarExprOp, VpkParticleArchive,
    },
    expr::{EXTRA_FIELD_COUNT, EvalCtx, Rng, SetMethod, extra_field_slot},
};
use crate::match_state::{
    particles::{ControlPointSample, NativeParticleInstance, is_world_particle_system_id},
    projectiles::{ABILITY_BULLET_INDICES, Projectile, ProjectileParticle},
};

const MAX_ACTIVE_INSTANCES_FOCUS: usize = 160;
const MAX_ACTIVE_INSTANCES_GRID: usize = 80;
const MAX_TOTAL_PARTICLES_FOCUS: usize = 2400;
const MAX_TOTAL_PARTICLES_GRID: usize = 1024;
const MAX_INTEGRATION_STEP_SECS: f32 = 0.05;
const MAX_FRAME_SUBSTEPS: usize = 4;
const MAX_REPLAY_FRAME_SECS: f32 = MAX_INTEGRATION_STEP_SECS * MAX_FRAME_SUBSTEPS as f32;

#[derive(Clone, Debug)]
pub(crate) struct SimParticle {
    pub(crate) pos: Vec3,
    pub(crate) prev_pos: Vec3,
    pub(crate) vel: Vec3,
    pub(crate) normal: Vec3,
    pub(crate) rotation_3d: Vec3,
    pub(crate) age: f32,
    pub(crate) lifetime: f32,
    pub(crate) radius: f32,
    pub(crate) initial_radius: f32,
    pub(crate) alpha: f32,
    pub(crate) initial_alpha: f32,
    pub(crate) alpha2: f32,
    pub(crate) initial_alpha2: f32,
    pub(crate) color: Vec3,
    pub(crate) initial_color: Vec3,
    /// Rotation around sprite Z axis in **degrees** (converted to radians at render time).
    pub(crate) rotation_deg: f32,
    pub(crate) initial_rotation_deg: f32,
    /// Rotation speed in **degrees per second**.
    pub(crate) rot_speed_deg: f32,
    pub(crate) initial_rot_speed_deg: f32,
    pub(crate) trail_length: f32,
    pub(crate) initial_trail_length: f32,
    pub(crate) sequence: u32,
    pub(crate) second_sequence: u32,
    initial_second_sequence: u32,
    pub(crate) yaw_flip: bool,
    pub(crate) seq_index: u32,
    pub(crate) seq_total: u32,
    pub(crate) lock_offset: Vec3,
    pub(crate) lock_cp: Option<u8>,
    pub(crate) extra_fields: [f32; EXTRA_FIELD_COUNT],
    pub(crate) initial_extra_fields: [f32; EXTRA_FIELD_COUNT],
    pub(crate) has_explicit_prev_pos: bool,
}

impl SimParticle {
    #[inline]
    pub(crate) fn age_norm(&self) -> f32 {
        if self.lifetime > 1e-4 {
            (self.age / self.lifetime).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub(crate) fn get_scalar(&self, field: u32) -> f32 {
        match field {
            1 => self.lifetime,
            3 => self.radius,
            4 => self.rotation_deg,
            5 => self.rot_speed_deg,
            7 => self.alpha,
            8 => self.age,
            9 => self.sequence as f32,
            10 => self.trail_length,
            13 => self.second_sequence as f32,
            16 => self.alpha2,
            other => extra_field_slot(other)
                .map(|slot| self.extra_fields[slot])
                .unwrap_or(0.0),
        }
    }

    fn get_initial_scalar(&self, field: u32) -> f32 {
        match field {
            1 => self.lifetime,
            3 => self.initial_radius,
            4 => self.initial_rotation_deg,
            5 => self.initial_rot_speed_deg,
            7 => self.initial_alpha,
            8 => self.age,
            9 => self.sequence as f32,
            10 => self.initial_trail_length,
            13 => self.initial_second_sequence as f32,
            16 => self.initial_alpha2,
            other => extra_field_slot(other)
                .map(|slot| self.initial_extra_fields[slot])
                .unwrap_or(0.0),
        }
    }

    fn set_scalar(&mut self, field: u32, value: f32, method: SetMethod, is_init: bool, dt: f32) {
        if !value.is_finite() {
            return;
        }
        let init = self.get_initial_scalar(field);
        let cur = self.get_scalar(field);
        let v = method.apply(init, cur, value, dt);
        match field {
            1 => self.lifetime = v.clamp(0.02, 30.0),
            3 => {
                self.radius = v.clamp(0.0, 4000.0);
                if is_init {
                    self.initial_radius = self.radius;
                }
            }
            4 => {
                self.rotation_deg = v;
                if is_init {
                    self.initial_rotation_deg = self.rotation_deg;
                }
            }
            5 => {
                self.rot_speed_deg = v.clamp(-3600.0, 3600.0);
                if is_init {
                    self.initial_rot_speed_deg = self.rot_speed_deg;
                }
            }
            7 => {
                self.alpha = v.clamp(0.0, 2.0);
                if is_init {
                    self.initial_alpha = self.alpha;
                }
            }
            9 => self.sequence = v.max(0.0) as u32,
            10 => {
                self.trail_length = v.clamp(0.01, 200.0);
                if is_init {
                    self.initial_trail_length = self.trail_length;
                }
            }
            13 => {
                self.second_sequence = v.max(0.0) as u32;
                if is_init {
                    self.initial_second_sequence = self.second_sequence;
                }
            }
            16 => {
                self.alpha2 = v.clamp(0.0, 2.0);
                if is_init {
                    self.initial_alpha2 = self.alpha2;
                }
            }
            other => {
                if let Some(slot) = extra_field_slot(other) {
                    self.extra_fields[slot] = v;
                    if is_init {
                        self.initial_extra_fields[slot] = v;
                    }
                }
            }
        }
    }

    fn set_vec(&mut self, field: u32, value: Vec3, method: SetMethod, is_init: bool, dt: f32) {
        if !value.is_finite() {
            return;
        }
        match field {
            0 => self.pos = method.apply_vec(self.pos, self.pos, value, dt),
            2 => {
                self.prev_pos = method.apply_vec(self.prev_pos, self.prev_pos, value, dt);
                self.has_explicit_prev_pos = true;
            }
            6 => {
                let c = method.apply_vec(self.initial_color, self.color, value, dt);
                self.color = c.clamp(Vec3::ZERO, Vec3::splat(4.0));
                if is_init {
                    self.initial_color = self.color;
                }
            }
            21 => {
                let n = method.apply_vec(self.normal, self.normal, value, dt);
                if n.length_squared() > 1e-6 {
                    self.normal = n.normalize();
                }
            }
            _ => {}
        }
    }

    #[inline]
    pub(crate) fn eval_ctx<'a>(
        &'a self,
        collection_age: f32,
        cp_positions: &'a [Vec3; 64],
        cp_speeds: &'a [f32; 64],
    ) -> EvalCtx<'a> {
        let p_num_norm = if self.seq_total > 1 {
            (self.seq_index % self.seq_total) as f32 / (self.seq_total - 1) as f32
        } else {
            0.0
        };
        EvalCtx {
            collection_age,
            particle_age: self.age,
            particle_age_norm: self.age_norm(),
            particle_lifetime: self.lifetime,
            particle_number: self.seq_index,
            particle_number_norm: p_num_norm,
            particle_speed: self.vel.length(),
            particle_pos: self.pos,
            particle_vel: self.vel,
            particle_normal: self.normal,
            particle_color: self.color,
            particle_radius: self.radius,
            particle_alpha: self.alpha,
            particle_alpha2: self.alpha2,
            particle_rotation_deg: self.rotation_deg,
            particle_rot_speed_deg: self.rot_speed_deg,
            particle_trail_length: self.trail_length,
            particle_sequence: self.sequence,
            particle_second_sequence: self.second_sequence,
            particle_extra: &self.extra_fields,
            cp_positions,
            cp_speeds,
        }
    }
}

// A collection provider must be evaluated once per step, not independently
// for every particle that consumes its result.
impl CompiledSystem {
    fn collection_ctx<'a>(
        &self, age: f32, emitted: u32, positions: &'a [Vec3; 64], speeds: &'a [f32; 64],
    ) -> EvalCtx<'a> {
        EvalCtx {
            collection_age: age,
            particle_age: 0.0,
            particle_age_norm: 0.0,
            particle_lifetime: 1.0,
            particle_number: emitted,
            particle_number_norm: 0.0,
            particle_speed: 0.0,
            particle_pos: positions[0],
            particle_vel: Vec3::ZERO,
            particle_normal: Vec3::Z,
            particle_color: self.constant_color,
            particle_radius: self.constant_radius,
            particle_alpha: self.constant_alpha,
            particle_alpha2: 1.0,
            particle_rotation_deg: 0.0,
            particle_rot_speed_deg: 0.0,
            particle_trail_length: 0.1,
            particle_sequence: self.constant_sequence,
            particle_second_sequence: self.constant_second_sequence,
            particle_extra: &[0.0; EXTRA_FIELD_COUNT],
            cp_positions: positions,
            cp_speeds: speeds,
        }
    }
}

/// In Source space the columns are forward (+X), left (+Y) and up (+Z).
fn point_at_basis(delta: Vec3, avoid_pole: bool) -> Quat {
    let x = if delta.length_squared() > 1e-10 {
        delta.try_normalize().unwrap_or(Vec3::Z)
    } else {
        Vec3::Z
    };
    let side = if avoid_pole {
        let v = Vec3::new((1.0 - x.z) * x.y * x.y + x.z, 0.0, -x.x);
        v - x * v.dot(x)
    } else if x.x.abs() < 0.001 && x.y.abs() < 0.001 {
        Vec3::Y - x * x.y
    } else {
        Vec3::Z.cross(x)
    };
    let y = side.try_normalize().unwrap_or_else(|| x.any_orthonormal_vector());
    let z = x.cross(y).normalize();
    Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z)).normalize()
}

impl super::archive::CalculateVector {
    fn apply(&self, p: &mut SimParticle, cp_positions: &[Vec3; 64],
        cp_rotations: &[Quat; 64], strength: f32, dt: f32) {
        let mut v = self.start;
        for term in self.cp_terms.iter().flatten() {
            let i = usize::from(term.index);
            let offset = if term.local { cp_rotations[i] * term.offset } else { term.offset };
            v += (cp_positions[i] + offset) * term.scale;
        }
        let source = |field| match field {
            0 => p.pos,
            2 => p.prev_pos,
            6 => p.color,
            21 => p.normal,
            _ => Vec3::ZERO,
        };
        for &(field, scale) in self.field_terms.iter().flatten() {
            v += source(field) * scale;
        }
        v *= self.output_scale;
        if !v.is_finite() || !strength.is_finite() {
            return;
        }
        if self.output == 21 {
            p.normal = p.normal.lerp(v.normalize_or_zero(), strength);
        } else {
            p.set_vec(self.output, source(self.output).lerp(v, strength), SetMethod::Set, false, dt);
        }
    }
}

fn distance_shell(pos: Vec3, center: Vec3, min: f32, max: f32, rng: &mut Rng) -> Vec3 {
    let offset = pos - center;
    let d2 = offset.length_squared();
    if !d2.is_finite() || !min.is_finite() || !max.is_finite() {
        return pos;
    }
    let inside = d2 < min * min;
    let radius = if inside && min > 0.0 {
        min
    } else if max >= 0.0 && (inside || d2 > max * max) {
        max
    } else {
        return pos;
    };
    // Never use an unrelated particle's offset to resolve a coincident center.
    let axis = if d2 > 0.0 {
        offset / d2.sqrt()
    } else if min > 0.0 {
        random_unit_vec(rng)
    } else {
        return pos;
    };
    let result = center + axis * radius;
    if result.is_finite() { result } else { pos }
}

pub(crate) struct SubSystemState {
    pub(crate) def: Arc<CompiledSystem>,
    pub(crate) delay: f32,
    pub(crate) end_cap: bool,
    pub(crate) age: f32,
    pub(crate) endcap_age: f32,
    pub(crate) emitted_total: u32,
    burst_fired: Vec<bool>,
    cont_accum: Vec<f32>,
    pre_once_done: Vec<bool>,
    spring_bases: Box<[f32]>,
    pub(crate) particles: Vec<SimParticle>,
    rng: Rng,
}

impl SubSystemState {
    fn new(def: Arc<CompiledSystem>, delay: f32, end_cap: bool, seed: u32) -> Self {
        let mut burst_fired = Vec::new();
        let mut cont_accum = Vec::new();
        for e in &def.emitters {
            match e.emitter {
                EmitterDef::Instantaneous { .. } => burst_fired.push(false),
                EmitterDef::Continuous { .. } => cont_accum.push(0.0),
            }
        }
        let pre_once_done = vec![false; def.pre_emission.len()];
        let spring_count = def.rope.as_ref().map_or(0, |rules| rules.springs.len());
        Self {
            spring_bases: vec![-1.0; spring_count].into_boxed_slice(),
            def,
            delay,
            end_cap,
            age: 0.0,
            endcap_age: 0.0,
            emitted_total: 0,
            burst_fired,
            cont_accum,
            pre_once_done,
            particles: Vec::new(),
            rng: Rng::new(seed),
        }
    }

    fn emitter_allowed(&self, endcap: EndCapState, stopped: bool) -> bool {
        endcap.is_active(stopped) && (!stopped || self.end_cap || endcap == EndCapState::EndCapOn)
    }

    fn can_emit_on_stop(&self) -> bool {
        use super::expr::FloatSource::Literal;

        if self.def.screen_space
            || self.def.max_particles == 0
            || (self.def.renderers.is_empty() && !self.def.drives_control_points)
        {
            return false;
        }
        let mut fired = self.burst_fired.iter().copied();
        self.def.emitters.iter().any(|entry| {
            // Advance for every burst, even one disabled on stop, just like step().
            let pending = match &entry.emitter {
                EmitterDef::Instantaneous { .. } => !fired.next().unwrap(),
                EmitterDef::Continuous {
                    start_time,
                    duration,
                    ..
                } => match (&start_time.source, &duration.source) {
                    // Use the child's local clock, including any outstanding delay.
                    // Never sample dynamic (possibly random) inputs to guess expiry.
                    (Literal(start), Literal(span)) => {
                        *span <= 0.0 || self.age - self.delay <= (*start).max(0.0) + *span
                    }
                    _ => true,
                },
            };
            pending && self.emitter_allowed(entry.endcap, true)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_pre_emission(
        &mut self,
        dt: f32,
        stopped: &mut bool,
        cp_positions: &mut [Vec3; 64],
        cp_rotations: &mut [Quat; 64],
        cp_speeds: &[f32; 64],
    ) {
        if self.def.pre_emission.is_empty() {
            return;
        }
        let local_age = (self.age - self.delay).max(0.0);
        for (idx, pre) in self.def.pre_emission.iter().enumerate() {
            match pre {
                PreEmissionDef::PointAtCp {
                    input, output, amount, planar, avoid_pole, away, endcap,
                } => {
                    if input == output || !endcap.is_active(*stopped) {
                        continue;
                    }
                    let out = usize::from(*output);
                    let mut delta = cp_positions[usize::from(*input)] - cp_positions[out];
                    if *planar {
                        delta.z = 0.0;
                    }
                    let ctx = self.def.collection_ctx(
                        local_age, self.emitted_total, cp_positions, cp_speeds,
                    );
                    let t = amount.eval(&ctx, &mut self.rng);
                    if t.is_finite() && t > 0.0 && delta.is_finite() {
                        let target = point_at_basis(if *away { -delta } else { delta }, *avoid_pole);
                        cp_rotations[out] = cp_rotations[out].slerp(target, t.min(1.0)).normalize();
                    }
                }
                PreEmissionDef::SetSingleControlPointPosition {
                    cp,
                    pos,
                    transform_cp,
                    set_once,
                    endcap,
                    ..
                } => {
                    if !endcap.is_active(*stopped) {
                        continue;
                    }
                    if *set_once && self.pre_once_done[idx] {
                        continue;
                    }
                    let ctx = self.def.collection_ctx(
                        local_age, self.emitted_total, cp_positions, cp_speeds,
                    );
                    let val = pos.eval(&ctx, &mut self.rng);
                    let final_pos = if let Some(tcp) = transform_cp {
                        let ti = (*tcp).min(63) as usize;
                        cp_positions[ti] + cp_rotations[ti] * val
                    } else {
                        val
                    };
                    cp_positions[(*cp).min(63) as usize] = final_pos;
                    if *set_once {
                        self.pre_once_done[idx] = true;
                    }
                }
                PreEmissionDef::HSVShiftToCP {
                    color_cp,
                    enable_cp,
                    output_cp,
                    default_color,
                } => {
                    let enabled = cp_positions[(*enable_cp).min(63) as usize].x > 0.5;
                    let out_idx = (*output_cp).min(63) as usize;
                    if !enabled {
                        cp_positions[out_idx] = Vec3::ZERO;
                        continue;
                    }
                    let raw = cp_positions[(*color_cp).min(63) as usize];
                    let target = if raw.x > 1.0 || raw.y > 1.0 || raw.z > 1.0 {
                        (raw / 255.0).clamp(Vec3::ZERO, Vec3::ONE)
                    } else {
                        raw.clamp(Vec3::ZERO, Vec3::ONE)
                    };
                    let (th, ts, tv) = rgb_to_hsv(target);
                    let (dh, ds, dv) = rgb_to_hsv(*default_color);
                    let mut h_diff = th - dh;
                    if h_diff > 180.0 {
                        h_diff -= 360.0;
                    } else if h_diff < -180.0 {
                        h_diff += 360.0;
                    }
                    cp_positions[out_idx] = Vec3::new(h_diff, ts - ds, tv - dv);
                }
                PreEmissionDef::SetControlPointFieldToScalarExpression {
                    expr_type,
                    input1,
                    input2,
                    output_cp,
                    out_field,
                    endcap,
                } => {
                    if !endcap.is_active(*stopped) {
                        continue;
                    }
                    let ctx = self.def.collection_ctx(
                        local_age, self.emitted_total, cp_positions, cp_speeds,
                    );
                    let a = input1.eval(&ctx, &mut self.rng);
                    let b = input2.eval(&ctx, &mut self.rng);
                    let res = match expr_type {
                        ScalarExprOp::Add => a + b,
                        ScalarExprOp::Subtract => a - b,
                        ScalarExprOp::Mul => a * b,
                        ScalarExprOp::Divide => {
                            if b.abs() > 1e-6 {
                                a / b
                            } else {
                                0.0
                            }
                        }
                        ScalarExprOp::Input1 => a,
                        ScalarExprOp::Min => a.min(b),
                        ScalarExprOp::Max => a.max(b),
                        ScalarExprOp::Mod => {
                            if b.abs() > 1e-6 {
                                a % b
                            } else {
                                0.0
                            }
                        }
                        ScalarExprOp::Equal => {
                            if (a - b).abs() < 1e-4 { 1.0 } else { 0.0 }
                        }
                        ScalarExprOp::Gt => {
                            if a > b { 1.0 } else { 0.0 }
                        }
                        ScalarExprOp::Lt => {
                            if a < b { 1.0 } else { 0.0 }
                        }
                    };
                    if res.is_finite() {
                        let out = &mut cp_positions[(*output_cp).min(63) as usize];
                        match out_field {
                            0 => out.x = res,
                            1 => out.y = res,
                            _ => out.z = res,
                        }
                    }
                }
                PreEmissionDef::RemapSpeedtoCP {
                    in_cp,
                    out_cp,
                    field,
                    in_min,
                    in_max,
                    out_min,
                    out_max,
                } => {
                    let spd = cp_speeds[(*in_cp).min(63) as usize];
                    let span = (*in_max - *in_min).max(1e-5);
                    let t = ((spd - *in_min) / span).clamp(0.0, 1.0);
                    let val = *out_min + (*out_max - *out_min) * t;
                    let out = &mut cp_positions[(*out_cp).min(63) as usize];
                    match field {
                        0 => out.x = val,
                        1 => out.y = val,
                        _ => out.z = val,
                    }
                }
                PreEmissionDef::SetControlPointRotation {
                    cp,
                    local_cp,
                    rot_axis,
                    rot_rate,
                } => {
                    let ctx = self.def.collection_ctx(
                        local_age, self.emitted_total, cp_positions, cp_speeds,
                    );
                    let axis_raw = rot_axis.eval(&ctx, &mut self.rng);
                    let axis = if let Some(lcp) = local_cp {
                        (cp_rotations[(*lcp).min(63) as usize] * axis_raw).normalize_or_zero()
                    } else {
                        axis_raw.normalize_or_zero()
                    };
                    let rate = rot_rate.eval(&ctx, &mut self.rng);
                    if axis.length_squared() > 0.5 && rate.abs() > 1e-4 {
                        let dq = Quat::from_axis_angle(axis, rate.to_radians() * dt);
                        let i = (*cp).min(63) as usize;
                        cp_rotations[i] = (dq * cp_rotations[i]).normalize();
                    }
                }
                PreEmissionDef::StopAfterCPDuration {
                    duration,
                    destroy_immediately,
                } => {
                    let ctx = self.def.collection_ctx(
                        local_age, self.emitted_total, cp_positions, cp_speeds,
                    );
                    let dur = duration.eval(&ctx, &mut self.rng);
                    if dur > 0.0 && local_age >= dur {
                        *stopped = true;
                        if *destroy_immediately {
                            self.particles.clear();
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        dt: f32,
        stopped: bool,
        cp_positions: &[Vec3; 64],
        prev_cp_positions: &[Vec3; 64],
        cp_rotations: &[Quat; 64],
        prev_cp_rotations: &[Quat; 64],
        cp_forwards: &[Vec3; 64],
        cp_speeds: &[f32; 64],
        budget_remaining: &mut usize,
    ) {
        if self.def.screen_space || self.def.max_particles == 0 {
            return;
        }
        if self.end_cap && !stopped {
            return;
        }
        self.age += dt;
        if self.age < self.delay {
            return;
        }
        let local_age = self.age - self.delay;
        if stopped {
            self.endcap_age += dt;
        }
        if self.def.renderers.is_empty() && !self.def.drives_control_points {
            return;
        }

        let zero_extra = [0.0f32; EXTRA_FIELD_COUNT];

        // 1. Emit new particles (respecting stopped/endcap state and op strength)
        if *budget_remaining > 0 && self.particles.len() < self.def.max_particles {
            let mut inst_idx = 0usize;
            let mut cont_idx = 0usize;
            let mut to_spawn = 0u32;
            let base_ctx = EvalCtx {
                collection_age: local_age,
                particle_age: 0.0,
                particle_age_norm: 0.0,
                particle_lifetime: 1.0,
                particle_number: self.emitted_total,
                particle_number_norm: 0.0,
                particle_speed: 0.0,
                particle_pos: cp_positions[0],
                particle_vel: Vec3::ZERO,
                particle_normal: self.def.constant_normal,
                particle_color: self.def.constant_color,
                particle_radius: self.def.constant_radius,
                particle_alpha: self.def.constant_alpha,
                particle_alpha2: 1.0,
                particle_rotation_deg: self.def.constant_rotation_deg,
                particle_rot_speed_deg: self.def.constant_rot_speed_deg,
                particle_trail_length: 0.1,
                particle_sequence: self.def.constant_sequence,
                particle_second_sequence: self.def.constant_second_sequence,
                particle_extra: &zero_extra,
                cp_positions,
                cp_speeds,
            };
            for entry in &self.def.emitters {
                let emitter_allowed = self.emitter_allowed(entry.endcap, stopped);
                let strength = entry
                    .strength
                    .as_ref()
                    .map(|s| s.eval(&base_ctx, &mut self.rng).clamp(0.0, 1.0))
                    .unwrap_or(1.0);
                match &entry.emitter {
                    EmitterDef::Instantaneous { count, start_time } => {
                        if emitter_allowed && strength > 0.001 && !self.burst_fired[inst_idx] {
                            let start = start_time.eval(&base_ctx, &mut self.rng).max(0.0);
                            if local_age >= start {
                                self.burst_fired[inst_idx] = true;
                                let n = (count.eval(&base_ctx, &mut self.rng) * strength)
                                    .round()
                                    .max(0.0) as u32;
                                to_spawn = to_spawn.saturating_add(n);
                            }
                        }
                        inst_idx += 1;
                    }
                    EmitterDef::Continuous {
                        rate,
                        duration,
                        start_time,
                    } => {
                        if emitter_allowed && strength > 0.001 {
                            let start = start_time.eval(&base_ctx, &mut self.rng).max(0.0);
                            let dur = duration.eval(&base_ctx, &mut self.rng);
                            let active =
                                local_age >= start && (dur <= 0.0 || local_age <= start + dur);
                            if active {
                                let r =
                                    (rate.eval(&base_ctx, &mut self.rng) * strength).clamp(0.0, 400.0);
                                self.cont_accum[cont_idx] += r * dt;
                                let n = self.cont_accum[cont_idx].floor() as u32;
                                self.cont_accum[cont_idx] -= n as f32;
                                to_spawn = to_spawn.saturating_add(n);
                            }
                        }
                        cont_idx += 1;
                    }
                }
            }

            let room = (self.def.max_particles - self.particles.len()).min(*budget_remaining);
            let spawn_count = (to_spawn as usize).min(room).min(MAX_SIM_PARTICLES);
            for i in 0..spawn_count {
                let seq = self.emitted_total;
                self.emitted_total = self.emitted_total.wrapping_add(1);
                let p = self.spawn_particle(
                    local_age,
                    seq,
                    spawn_count.max(1) as u32,
                    i as u32,
                    cp_positions,
                    cp_rotations,
                    cp_forwards,
                    cp_speeds,
                );
                self.particles.push(p);
                *budget_remaining = budget_remaining.saturating_sub(1);
            }
        }

        // The captured length uses the spawn cloud, before forces or current-frame pins.
        if !self.particles.is_empty() && self.spring_bases.iter().any(|base| *base < 0.) {
            let span = self.particles.windows(2)
                .map(|pair| pair[0].pos.distance(pair[1].pos)).sum::<f32>();
            if span.is_finite() {
                self.spring_bases.fill(span / self.particles.len() as f32);
            }
        }

        // 2. Determine active decay rules respecting EndCapState
        let has_decay = self.def.operators.iter().any(|e| {
            e.endcap.is_active(stopped)
                && matches!(e.op, OpDef::Decay | OpDef::FadeAndKill { .. })
        });
        let alpha_decay_min = self.def.operators.iter().find_map(|e| {
            if !e.endcap.is_active(stopped) {
                return None;
            }
            match e.op {
                OpDef::AlphaDecay { min_alpha } => Some(min_alpha),
                _ => None,
            }
        });
        let radius_decay_min = self.def.operators.iter().find_map(|e| {
            if !e.endcap.is_active(stopped) {
                return None;
            }
            match e.op {
                OpDef::RadiusDecay { min_radius } => Some(min_radius),
                _ => None,
            }
        });
        let endcap_decay_time = self.def.operators.iter().find_map(|e| match e.op {
            OpDef::EndCapTimedDecay { decay_time } => Some(decay_time),
            _ => None,
        });
        let (endcap_fade_alpha, endcap_fade_alpha2) = if stopped {
            let mut f7 = false;
            let mut f16 = false;
            for e in &self.def.operators {
                match e.op {
                    OpDef::RampScalarLinearSimple { field, rate, .. }
                        if e.endcap == EndCapState::EndCapOn && rate < 0.0 =>
                    {
                        if field == 7 {
                            f7 = true;
                        } else if field == 16 {
                            f16 = true;
                        }
                    }
                    OpDef::RampScalarLinear {
                        field,
                        rate_min,
                        rate_max,
                        ..
                    } if e.endcap == EndCapState::EndCapOn && rate_min < 0.0 && rate_max <= 0.0 => {
                        if field == 7 {
                            f7 = true;
                        } else if field == 16 {
                            f16 = true;
                        }
                    }
                    OpDef::LerpEndCapScalar { field, output, .. } if output <= 0.02 => {
                        if field == 7 {
                            f7 = true;
                        } else if field == 16 {
                            f16 = true;
                        }
                    }
                    _ => {}
                }
            }
            (f7, f16)
        } else {
            (false, false)
        };
        let has_endcap_fade = endcap_fade_alpha || endcap_fade_alpha2;

        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            let prev_step_delta = p.pos - p.prev_pos;
            if !p.has_explicit_prev_pos {
                p.prev_pos = p.pos;
            }
            let prev_age_norm = p.age_norm();
            p.age += dt;
            let age_norm = p.age_norm();

            let mut kill = false;
            if has_decay && p.age >= p.lifetime {
                kill = true;
            }
            if let Some(min_a) = alpha_decay_min
                && p.age > dt
                && p.alpha <= min_a + 1e-4
            {
                kill = true;
            }
            if let Some(min_r) = radius_decay_min
                && p.age > dt
                && p.radius <= min_r + 1e-4
            {
                kill = true;
            }
            if stopped {
                if let Some(d) = endcap_decay_time {
                    if self.endcap_age >= d {
                        kill = true;
                    }
                } else if has_endcap_fade {
                    if self.endcap_age >= 0.05 && (p.alpha * p.alpha2) <= 0.005 {
                        kill = true;
                    } else if self.endcap_age >= 1.25 {
                        kill = true;
                    }
                } else if !has_decay {
                    if self.endcap_age >= 0.5 {
                        kill = true;
                    }
                } else if p.lifetime > 1.5 {
                    // Long-lived ambient particles stopped without an EndCapTimedDecay
                    // should fade out promptly instead of lingering for their full lifetime.
                    let max_linger = if self.def.has_ropes { 0.85 } else { 0.45 };
                    if self.endcap_age >= max_linger {
                        kill = true;
                    }
                }
            }
            if kill {
                if self.def.has_ropes {
                    self.particles.remove(i);
                } else {
                    self.particles.swap_remove(i);
                }
                continue;
            }

            // 2a. Apply force generators (accelerate velocity before BasicMovement)
            for force in &self.def.forces {
                match force {
                    ForceDef::AttractToControlPoint {
                        cp,
                        force_amount,
                        min_distance,
                        falloff_power,
                        component_scale,
                        endcap,
                        strength,
                    } => {
                        if !endcap.is_active(stopped) {
                            continue;
                        }
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let st = strength
                            .as_ref()
                            .map(|s| s.eval(&ctx, &mut self.rng).clamp(0.0, 1.0))
                            .unwrap_or(1.0);
                        if st <= 0.001 {
                            continue;
                        }
                        let target = cp_positions[(*cp).min(63) as usize];
                        let diff = (target - p.pos) * *component_scale;
                        let dist = diff.length();
                        if dist > 1e-3 {
                            let min_d = min_distance.eval(&ctx, &mut self.rng).max(1.0);
                            let eff_d = dist.max(min_d);
                            let amount = force_amount.eval(&ctx, &mut self.rng) * st;
                            let accel = if falloff_power.abs() < 1e-4 {
                                amount
                            } else {
                                amount / eff_d.powf(*falloff_power)
                            };
                            let clamped = accel.clamp(-4000.0, 4000.0);
                            p.vel += (diff / dist) * clamped * dt;
                        }
                    }
                    ForceDef::CurlNoiseForce {
                        freq,
                        scale,
                        offset,
                        offset_rate,
                        endcap,
                        strength,
                    } => {
                        if !endcap.is_active(stopped) {
                            continue;
                        }
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let st = strength
                            .as_ref()
                            .map(|s| s.eval(&ctx, &mut self.rng).clamp(0.0, 1.0))
                            .unwrap_or(1.0);
                        if st <= 0.001 {
                            continue;
                        }
                        let f = freq.eval(&ctx, &mut self.rng);
                        let sc = scale.eval(&ctx, &mut self.rng) * st;
                        let off =
                            offset.eval(&ctx, &mut self.rng) + offset_rate.eval(&ctx, &mut self.rng) * local_age;
                        let q = p.pos * f + off;
                        let curl = pseudo_curl_noise(q);
                        p.vel += curl * sc * dt;
                    }
                }
            }

            let p_num_norm = if p.seq_total > 1 {
                (p.seq_index % p.seq_total) as f32 / (p.seq_total - 1) as f32
            } else {
                0.0
            };

            // 2b. Apply operators (respecting EndCapState and m_flOpStrength)
            for entry in &self.def.operators {
                if !entry.endcap.is_active(stopped) {
                    continue;
                }
                let st = if let Some(st_expr) = &entry.strength {
                    let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                    let v = st_expr.eval(&ctx, &mut self.rng).clamp(0.0, 1.0);
                    if v <= 0.001 {
                        continue;
                    }
                    v
                } else {
                    1.0
                };

                match &entry.op {
                    OpDef::Decay
                    | OpDef::EndCapTimedDecay { .. }
                    | OpDef::AlphaDecay { .. }
                    | OpDef::RadiusDecay { .. } => {}
                    OpDef::LerpEndCapScalar {
                        field,
                        output,
                        lerp_time,
                    } => {
                        if stopped && *lerp_time > 1e-4 {
                            let t = (self.endcap_age / *lerp_time).clamp(0.0, 1.0) * st;
                            let init = p.get_initial_scalar(*field);
                            let v = init + (*output - init) * t;
                            p.set_scalar(*field, v, SetMethod::Set, false, dt);
                        }
                    }
                    OpDef::BasicMovement { gravity, drag } => {
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let g = gravity.eval(&ctx, &mut self.rng) * st;
                        let d = drag.eval(&ctx, &mut self.rng).max(0.0) * st;
                        p.vel += g * dt;
                        if d > 0.0 {
                            let damp = (1.0 - d * dt).max(0.0);
                            p.vel *= damp;
                        }
                        p.pos += p.vel * dt;
                    }
                    OpDef::PositionLock {
                        cp,
                        lock_rotation,
                        start_time,
                        end_time,
                        jump_threshold,
                        scale,
                    } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let weight = if age_norm <= *start_time {
                            1.0
                        } else if *end_time > *start_time {
                            1.0 - ((age_norm - *start_time) / (*end_time - *start_time))
                                .clamp(0.0, 1.0)
                        } else {
                            0.0
                        } * st;
                        if weight <= 1e-4 {
                            continue;
                        }
                        let cp_delta = cp_positions[cp_idx] - prev_cp_positions[cp_idx];
                        if *jump_threshold > 0.0 && cp_delta.length() > *jump_threshold {
                            continue;
                        }
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let sc = scale.eval(&ctx, &mut self.rng);
                        let shift = cp_delta * sc * weight;
                        p.pos += shift;
                        if !p.has_explicit_prev_pos {
                            p.prev_pos += shift;
                        }
                        if *lock_rotation {
                            let dq = cp_rotations[cp_idx] * prev_cp_rotations[cp_idx].inverse();
                            let rel = p.pos - cp_positions[cp_idx];
                            let rot_q = Quat::IDENTITY.slerp(dq, weight);
                            p.pos = cp_positions[cp_idx] + rot_q * rel;
                            p.vel = rot_q * p.vel;
                        }
                    }
                    OpDef::LockToBone { cp } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let target = cp_positions[cp_idx] + p.lock_offset;
                        p.pos = p.pos.lerp(target, st);
                    }
                    OpDef::InterpolateRadius {
                        start_time,
                        end_time,
                        start_scale,
                        end_scale,
                        bias,
                    } => {
                        let span = (*end_time - *start_time).max(1e-5);
                        let mut t = ((age_norm - *start_time) / span).clamp(0.0, 1.0);
                        if (*bias - 0.5).abs() > 1e-4 && t > 0.0 && t < 1.0 {
                            t = t / (((1.0 / *bias) - 2.0) * (1.0 - t) + 1.0);
                        }
                        let scale = start_scale + (end_scale - start_scale) * t;
                        let target = (p.initial_radius * scale).max(0.0);
                        p.radius = p.radius + (target - p.radius) * st;
                    }
                    OpDef::FadeInSimple { fade_in_time } => {
                        if *fade_in_time > 1e-4 {
                            if age_norm < *fade_in_time {
                                let target =
                                    p.initial_alpha * (age_norm / *fade_in_time).clamp(0.0, 1.0);
                                p.alpha = p.alpha + (target - p.alpha) * st;
                            } else if prev_age_norm < *fade_in_time {
                                p.alpha = p.alpha + (p.initial_alpha - p.alpha) * st;
                            }
                        }
                    }
                    OpDef::FadeOutSimple { fade_out_time } => {
                        let start = (1.0 - *fade_out_time).clamp(0.0, 1.0);
                        if *fade_out_time > 1e-4 && age_norm > start {
                            let frac = ((age_norm - start) / *fade_out_time).clamp(0.0, 1.0);
                            let target = p.initial_alpha * (1.0 - frac);
                            p.alpha = p.alpha.min(p.alpha + (target - p.alpha) * st);
                        }
                    }
                    OpDef::FadeIn {
                        fade_in_time,
                        proportional,
                    } => {
                        let (t, prev_t) = if *proportional {
                            (age_norm, prev_age_norm)
                        } else {
                            (p.age, (p.age - dt).max(0.0))
                        };
                        if *fade_in_time > 1e-4 {
                            if t < *fade_in_time {
                                let target = p.initial_alpha * (t / *fade_in_time).clamp(0.0, 1.0);
                                p.alpha = p.alpha + (target - p.alpha) * st;
                            } else if prev_t < *fade_in_time {
                                p.alpha = p.alpha + (p.initial_alpha - p.alpha) * st;
                            }
                        }
                    }
                    OpDef::FadeOut {
                        fade_out_time,
                        proportional,
                    } => {
                        let (t, total) = if *proportional {
                            (age_norm, 1.0)
                        } else {
                            (p.age, p.lifetime)
                        };
                        let start = (total - *fade_out_time).max(0.0);
                        if *fade_out_time > 1e-4 && t > start {
                            let frac = ((t - start) / *fade_out_time).clamp(0.0, 1.0);
                            let target = p.initial_alpha * (1.0 - frac);
                            p.alpha = p.alpha.min(p.alpha + (target - p.alpha) * st);
                        }
                    }
                    OpDef::LerpScalar {
                        field,
                        output,
                        start_time,
                        end_time,
                    } => {
                        let span = (*end_time - *start_time).max(1e-5);
                        let t = ((age_norm - *start_time) / span).clamp(0.0, 1.0);
                        let init = p.get_initial_scalar(*field);
                        let v = init + (*output - init) * t * st;
                        p.set_scalar(*field, v, SetMethod::Set, false, dt);
                    }
                    OpDef::FadeAndKill {
                        start_fade_in,
                        end_fade_in,
                        start_fade_out,
                        end_fade_out,
                        start_alpha,
                        end_alpha,
                    } => {
                        if age_norm <= *end_fade_in && *end_fade_in > *start_fade_in {
                            let t = ((age_norm - *start_fade_in) / (*end_fade_in - *start_fade_in))
                                .clamp(0.0, 1.0);
                            p.alpha = p.initial_alpha * (*start_alpha + (1.0 - *start_alpha) * t);
                        } else if age_norm >= *start_fade_out && *end_fade_out > *start_fade_out {
                            let t = ((age_norm - *start_fade_out)
                                / (*end_fade_out - *start_fade_out))
                                .clamp(0.0, 1.0);
                            p.alpha = p.initial_alpha * (1.0 + (*end_alpha - 1.0) * t);
                        } else {
                            p.alpha = p.initial_alpha;
                        }
                    }
                    OpDef::ColorInterpolate {
                        color_fade,
                        fade_start,
                        fade_end,
                    } => {
                        let span = (*fade_end - *fade_start).max(1e-5);
                        let t = ((age_norm - *fade_start) / span).clamp(0.0, 1.0) * st;
                        p.color = p.initial_color.lerp(*color_fade, t);
                    }
                    OpDef::SpinUpdate => {
                        p.rotation_deg += p.rot_speed_deg * dt * st;
                    }
                    OpDef::Spin {
                        rate_deg,
                        min_rate_deg,
                        stop_time,
                    } => {
                        let mut rate = if min_rate_deg.abs() > 1e-4 {
                            let frac = hash_u32_f32(p.seq_index ^ 0x51a7_3c11);
                            *min_rate_deg + (*rate_deg - *min_rate_deg) * frac
                        } else {
                            *rate_deg
                        };
                        if *stop_time > 1e-4 {
                            let factor = (1.0 - age_norm / *stop_time).clamp(0.0, 1.0);
                            rate *= factor;
                        }
                        p.rotation_deg += rate * dt * st;
                    }
                    OpDef::RampScalarLinearSimple {
                        field,
                        rate,
                        start_time,
                        end_time,
                    } => {
                        let in_window = entry.endcap == EndCapState::EndCapOn
                            || (age_norm >= *start_time && age_norm <= *end_time);
                        if in_window {
                            let cur = p.get_scalar(*field);
                            p.set_scalar(*field, cur + *rate * dt * st, SetMethod::Set, false, dt);
                        }
                    }
                    OpDef::RampScalarLinear {
                        field,
                        rate_min,
                        rate_max,
                        start_time,
                        end_time,
                    } => {
                        let in_window = entry.endcap == EndCapState::EndCapOn
                            || (age_norm >= *start_time && age_norm <= *end_time);
                        if in_window {
                            let frac = hash_u32_f32(p.seq_index ^ (*field).wrapping_mul(0x9e37_79b9));
                            let rate = *rate_min + (*rate_max - *rate_min) * frac;
                            let cur = p.get_scalar(*field);
                            p.set_scalar(*field, cur + rate * dt * st, SetMethod::Set, false, dt);
                        }
                    }
                    OpDef::SetFloat {
                        field,
                        expr,
                        set_method,
                    } => {
                        // Do not let an Always SetFloat clobber an active EndCapOn alpha fade.
                        if stopped
                            && entry.endcap == EndCapState::Always
                            && ((*field == 7 && endcap_fade_alpha)
                                || (*field == 16 && endcap_fade_alpha2))
                        {
                            continue;
                        }
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let val = expr.eval(&ctx, &mut self.rng);
                        p.set_scalar(*field, val, *set_method, false, dt * st);
                    }
                    OpDef::SetVec {
                        field,
                        expr,
                        set_method,
                    } => {
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let val = expr.eval(&ctx, &mut self.rng);
                        p.set_vec(*field, val, *set_method, false, dt * st);
                    }
                    OpDef::ClampScalar { field, min, max } => {
                        let cur = p.get_scalar(*field).clamp(*min, *max);
                        p.set_scalar(*field, cur, SetMethod::Set, false, dt);
                    }
                    OpDef::RotateAroundAxis {
                        cp,
                        rot_axis,
                        rot_rate,
                        local_space,
                    } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let ctx = p.eval_ctx(local_age, cp_positions, cp_speeds);
                        let axis_raw = rot_axis.eval(&ctx, &mut self.rng);
                        let rate = rot_rate.eval(&ctx, &mut self.rng) * st;
                        let center = cp_positions[cp_idx];
                        let axis = if *local_space {
                            (cp_rotations[cp_idx] * axis_raw).normalize_or_zero()
                        } else {
                            axis_raw.normalize_or_zero()
                        };
                        if axis.length_squared() > 0.5 && rate.abs() > 1e-4 {
                            let q = Quat::from_axis_angle(axis, rate.to_radians() * dt);
                            let rel = p.pos - center;
                            p.pos = center + q * rel;
                            p.lock_offset = q * p.lock_offset;
                        }
                    }
                    OpDef::MaintainSequentialPath {
                        start_cp,
                        end_cp,
                        bulge,
                    } => {
                        let a = cp_positions[(*start_cp).min(63) as usize];
                        let b = cp_positions[(*end_cp).min(63) as usize];
                        let t = p_num_norm;
                        let mut pos = a.lerp(b, t);
                        if bulge.abs() > 1e-4 {
                            let dist = a.distance(b);
                            pos.z += (t * std::f32::consts::PI).sin() * dist * *bulge * 0.25;
                        }
                        p.pos = pos;
                    }
                    OpDef::VectorNoise {
                        field,
                        min,
                        max,
                        scale,
                        additive,
                        offset,
                        anim_time_scale,
                    } => {
                        let q = p.pos * *scale + Vec3::splat(local_age * *anim_time_scale);
                        let n = pseudo_vec_noise(q); // in [0, 1] per component
                        let v = (*min + (*max - *min) * n) * st;
                        if *field == 0 {
                            if *offset {
                                p.pos += v * dt;
                            } else {
                                p.vel += v * dt;
                            }
                        } else {
                            let method = if *additive {
                                SetMethod::AddToCurrent
                            } else {
                                SetMethod::Set
                            };
                            p.set_vec(*field, v, method, false, dt);
                        }
                    }
                    OpDef::RemapSpeed {
                        field,
                        in_min,
                        in_max,
                        out_min,
                        out_max,
                        set_method,
                        ignore_delta,
                    } => {
                        let spd = if *ignore_delta {
                            (p.pos - p.prev_pos).length()
                        } else {
                            p.vel.length()
                        };
                        let span = (*in_max - *in_min).max(1e-5);
                        let t = ((spd - *in_min) / span).clamp(0.0, 1.0);
                        let v = *out_min + (*out_max - *out_min) * t;
                        p.set_scalar(*field, v, *set_method, false, dt * st);
                    }
                    OpDef::RemapVelocityToVector {
                        field,
                        scale,
                        normalize,
                    } => {
                        let cur_delta = p.pos - p.prev_pos;
                        let raw = if cur_delta.length_squared() > 1e-6 {
                            cur_delta / dt.max(1e-4)
                        } else if p.vel.length_squared() > 1e-4 {
                            p.vel
                        } else if prev_step_delta.length_squared() > 1e-6 {
                            prev_step_delta / dt.max(1e-4)
                        } else {
                            Vec3::ZERO
                        };
                        if raw.length_squared() > 1e-6 {
                            let mut v = raw * *scale;
                            if *normalize {
                                v = v.normalize_or_zero();
                            }
                            if v.length_squared() > 1e-6 {
                                p.set_vec(*field, v, SetMethod::Set, false, dt);
                            }
                        }
                    }
                    OpDef::SetToCp {
                        cp,
                        offset,
                        offset_local,
                    } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let off = if *offset_local {
                            cp_rotations[cp_idx] * *offset
                        } else {
                            *offset
                        };
                        let target = cp_positions[cp_idx] + off;
                        p.pos = p.pos.lerp(target, st);
                    }
                    OpDef::RemapTransformOrientationToRotations {
                        cp,
                        rotation_offset,
                    } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let (y, pi, r) = cp_rotations[cp_idx].to_euler(bevy::math::EulerRot::ZYX);
                        let target = Vec3::new(
                            pi.to_degrees() + rotation_offset.x,
                            y.to_degrees() + rotation_offset.y,
                            r.to_degrees() + rotation_offset.z,
                        );
                        p.rotation_3d = p.rotation_3d.lerp(target, st);
                    }
                    OpDef::CalculateVector(calc) => {
                        calc.apply(p, cp_positions, cp_rotations, st, dt);
                    }
                    OpDef::NormalLock { cp } => {
                        let i = usize::from(*cp);
                        let (before, now) = (prev_cp_rotations[i], cp_rotations[i]);
                        if before != now {
                            // Lock to the frame's rotation, not its forward vector.
                            // The latter erases authored radial normals even with a
                            // stationary CP, collapsing a ring into facing strips.
                            let target = now * (before.inverse() * p.normal);
                            let amount = (p.age / dt.max(f32::EPSILON)).clamp(0.0, 1.0) * st;
                            if target.is_finite() && amount.is_finite() {
                                p.normal = p.normal.lerp(target, amount);
                            }
                        }
                    }
                    OpDef::SetChildControlPoints { .. } | OpDef::SetControlPointsToParticle { .. } => {}
                }
            }
            if stopped
                && endcap_decay_time.is_none()
                && !has_endcap_fade
                && has_decay
                && p.lifetime > 1.5
            {
                let max_linger = if self.def.has_ropes { 0.85 } else { 0.45 };
                let fade = (1.0 - self.endcap_age / max_linger).clamp(0.0, 1.0);
                p.alpha = p.alpha.min(p.initial_alpha * fade);
            }
            i += 1;
        }

        if !self.particles.is_empty() && self.def.rope.is_some() {
            self.solve_rope(dt, stopped, cp_positions, cp_rotations, cp_speeds);
        }

        // Constraints apply after movement. PositionPrevious deliberately remains
        // untouched so the next simulation step sees the correction.
        for rule in &self.def.distances {
            if self.particles.is_empty() || !rule.endcap.is_active(stopped) {
                continue;
            }
            let ctx = self.def.collection_ctx(local_age, self.emitted_total, cp_positions, cp_speeds);
            let weight = rule.strength.as_ref().map_or(1.0, |s| s.eval(&ctx, &mut self.rng));
            if !weight.is_finite() || weight <= 0.0 {
                continue;
            }
            let cp = usize::from(rule.cp);
            let offset = rule.center.eval(&ctx, &mut self.rng);
            let center = if rule.global { offset } else { cp_positions[cp] + cp_rotations[cp] * offset };
            let min = rule.min.eval(&ctx, &mut self.rng);
            let max = rule.max.eval(&ctx, &mut self.rng);
            for p in &mut self.particles {
                let constrained = distance_shell(p.pos, center, min, max, &mut self.rng);
                p.pos = p.pos.lerp(constrained, weight.min(1.0));
            }
        }
    }

    fn solve_rope(
        &mut self, dt: f32, stopped: bool, pos: &[Vec3; 64],
        rot: &[Quat; 64], speed: &[f32; 64],
    ) {
        let Some(rules) = &self.def.rope else { return };
        let age = self.age - self.delay;
        let ctx = self.def.collection_ctx(age, self.emitted_total, pos, speed);
        let mut pinned = [false; MAX_SIM_PARTICLES];
        let last = self.particles.len() - 1;
        for pin in &rules.pins {
            if !pin.endcap.is_active(stopped) {
                continue;
            }
            let n = pin.number.eval(&ctx, &mut self.rng);
            if !n.is_finite() || n < 0.0 {
                continue;
            }
            let number = (n as usize).min(last);
            let index = if pin.from_end { last - number } else { number };
            let cp = usize::from(pin.cp);
            let offset = pin.offset.eval(&ctx, &mut self.rng);
            let target = pos[cp] + if pin.local { rot[cp] * offset } else { offset };
            let p = &mut self.particles[index];
            let weight = pin.strength.as_ref().map_or(1.0, |s| s.eval(&ctx, &mut self.rng));
            let amount = pin.interpolation.eval(&p.eval_ctx(age, pos, speed), &mut self.rng) * weight;
            if target.is_finite() && amount.is_finite() && amount > 0.0 {
                p.pos = p.pos.lerp(target, amount.min(1.0));
                p.prev_pos = p.pos;
                p.vel = Vec3::ZERO;
                pinned[index] = true;
            }
        }
        for (spring, base) in rules.springs.iter().zip(self.spring_bases.iter_mut()) {
            if !spring.endcap.is_active(stopped) {
                continue;
            }
            let length = spring.initial.eval(&ctx, &mut self.rng);
            if length.is_finite() && length >= 0. {
                *base = length;
            }
            let rest = *base * spring.rest.eval(&ctx, &mut self.rng);
            let min = spring.min.eval(&ctx, &mut self.rng) * rest;
            let max = spring.max.eval(&ctx, &mut self.rng) * rest;
            let weight = spring.strength.as_ref().map_or(1., |s| s.eval(&ctx, &mut self.rng));
            let amount = dt * spring.scale * weight;
            if !min.is_finite() || !max.is_finite() || min < 0.0 || max < min
                || !amount.is_finite() || amount <= 0.0
            {
                continue;
            }
            for i in 1..self.particles.len() {
                let (front, back) = self.particles.split_at_mut(i);
                let a = &mut front[i - 1].pos;
                let b = &mut back[0].pos;
                let segment = *b - *a;
                let distance = segment.length();
                if distance <= f32::EPSILON || !distance.is_finite() {
                    continue;
                }
                let correction = (distance.clamp(min, max) - distance) * amount.min(1.0);
                let delta = segment * (correction / distance);
                match (pinned[i - 1], pinned[i]) {
                    (true, false) => *b += delta,
                    (false, true) => *a -= delta,
                    (false, false) => {
                        *a -= 0.5 * delta;
                        *b += 0.5 * delta;
                    }
                    (true, true) => {}
                }
            }
        }
    }

    fn apply_child_control_points(
        &self,
        stopped: bool,
        position_child_scopes: bool,
        cp_positions: &mut [Vec3; 64],
        cp_rotations: &mut [Quat; 64],
        cp_forwards: &mut [Vec3; 64],
    ) {
        if !self.def.drives_control_points || self.particles.is_empty() {
            return;
        }
        for entry in &self.def.operators {
            if !entry.endcap.is_active(stopped) {
                continue;
            }
            let (first_cp, num_cps, set_orientation) = match entry.op {
                // In the experimental path an otherwise eligible group never
                // spills into the root even when no child can accept a route.
                OpDef::SetChildControlPoints { scoped_group: Some(_), .. } if position_child_scopes => continue,
                OpDef::SetChildControlPoints { first_cp, num_cps, set_orientation, .. }
                | OpDef::SetControlPointsToParticle { first_cp, num_cps, set_orientation } => {
                    (first_cp, num_cps, set_orientation)
                }
                _ => continue,
            };
            let count = (num_cps as usize).min(self.particles.len());
            for i in 0..count {
                let target = (first_cp as usize) + i;
                if target >= 64 {
                    break;
                }
                let p = &self.particles[i];
                cp_positions[target] = p.pos;
                if set_orientation {
                    let q = if p.rotation_3d.length_squared() > 1e-4 {
                        Quat::from_euler(
                            bevy::math::EulerRot::ZYX,
                            p.rotation_3d.y.to_radians(),
                            p.rotation_3d.x.to_radians(),
                            p.rotation_3d.z.to_radians(),
                        )
                    } else if p.vel.length_squared() > 1e-2 {
                        let yaw = p.vel.y.atan2(p.vel.x);
                        Quat::from_rotation_z(yaw)
                    } else {
                        cp_rotations[0]
                    };
                    cp_rotations[target] = q;
                    cp_forwards[target] = (q * Vec3::X).normalize_or_zero();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_particle(
        &mut self,
        collection_age: f32,
        seq_index: u32,
        batch_count: u32,
        batch_i: u32,
        cp_positions: &[Vec3; 64],
        cp_rotations: &[Quat; 64],
        cp_forwards: &[Vec3; 64],
        cp_speeds: &[f32; 64],
    ) -> SimParticle {
        let mut extra_fields = [0.0f32; EXTRA_FIELD_COUNT];
        if let Some(glow_slot) = extra_field_slot(18) {
            extra_fields[glow_slot] = 1.0;
        }
        let mut p = SimParticle {
            pos: cp_positions[0],
            prev_pos: cp_positions[0],
            vel: Vec3::ZERO,
            normal: self.def.constant_normal,
            rotation_3d: Vec3::ZERO,
            age: 0.0,
            lifetime: self.def.constant_lifespan,
            radius: self.def.constant_radius,
            initial_radius: self.def.constant_radius,
            alpha: self.def.constant_alpha,
            initial_alpha: self.def.constant_alpha,
            alpha2: 1.0,
            initial_alpha2: 1.0,
            color: self.def.constant_color,
            initial_color: self.def.constant_color,
            rotation_deg: self.def.constant_rotation_deg,
            initial_rotation_deg: self.def.constant_rotation_deg,
            rot_speed_deg: self.def.constant_rot_speed_deg,
            initial_rot_speed_deg: self.def.constant_rot_speed_deg,
            trail_length: 0.1,
            initial_trail_length: 0.1,
            sequence: self.def.constant_sequence,
            second_sequence: self.def.constant_second_sequence,
            initial_second_sequence: self.def.constant_second_sequence,
            yaw_flip: false,
            seq_index,
            seq_total: batch_count,
            lock_offset: Vec3::ZERO,
            lock_cp: None,
            extra_fields,
            initial_extra_fields: extra_fields,
            has_explicit_prev_pos: false,
        };

        let p_num_norm = if batch_count > 1 {
            batch_i as f32 / (batch_count - 1) as f32
        } else {
            0.0
        };

        for init in &self.def.initializers {
            let ctx = EvalCtx {
                collection_age,
                particle_age: 0.0,
                particle_age_norm: 0.0,
                particle_lifetime: p.lifetime,
                particle_number: seq_index,
                particle_number_norm: p_num_norm,
                particle_speed: p.vel.length(),
                particle_pos: p.pos,
                particle_vel: p.vel,
                particle_normal: p.normal,
                particle_color: p.color,
                particle_radius: p.radius,
                particle_alpha: p.alpha,
                particle_alpha2: p.alpha2,
                particle_rotation_deg: p.rotation_deg,
                particle_rot_speed_deg: p.rot_speed_deg,
                particle_trail_length: p.trail_length,
                particle_sequence: p.sequence,
                particle_second_sequence: p.second_sequence,
                particle_extra: &p.extra_fields,
                cp_positions,
                cp_speeds,
            };
            match init {
                InitDef::InitFloat {
                    field,
                    expr,
                    set_method,
                } => {
                    let v = expr.eval(&ctx, &mut self.rng);
                    p.set_scalar(*field, v, *set_method, true, 1.0);
                }
                InitDef::InitVec {
                    field,
                    expr,
                    set_method,
                } => {
                    let v = expr.eval(&ctx, &mut self.rng);
                    p.set_vec(*field, v, *set_method, true, 1.0);
                }
                InitDef::CreateWithinSphere {
                    cp,
                    radius_min,
                    radius_max,
                    speed_min,
                    speed_max,
                    local_speed_min,
                    local_speed_max,
                    distance_bias,
                } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let r_min = radius_min.eval(&ctx, &mut self.rng).max(0.0);
                    let r_max = radius_max.eval(&ctx, &mut self.rng).max(r_min);
                    let dir = random_unit_vec(&mut self.rng);
                    let r = self.rng.range(r_min, r_max);
                    let bias = distance_bias.eval(&ctx, &mut self.rng);
                    let offset = dir * r * bias;
                    p.pos = cp_positions[cp_idx] + offset;
                    p.lock_cp = Some(*cp);
                    p.lock_offset = offset;

                    let s_min = speed_min.eval(&ctx, &mut self.rng);
                    let s_max = speed_max.eval(&ctx, &mut self.rng);
                    let radial_speed = self.rng.range(s_min, s_max);
                    let ls_min = local_speed_min.eval(&ctx, &mut self.rng);
                    let ls_max = local_speed_max.eval(&ctx, &mut self.rng);
                    let local_vel = Vec3::new(
                        self.rng.range(ls_min.x, ls_max.x),
                        self.rng.range(ls_min.y, ls_max.y),
                        self.rng.range(ls_min.z, ls_max.z),
                    );
                    p.vel = dir * radial_speed + cp_rotations[cp_idx] * local_vel;
                }
                InitDef::CreateWithinBox { cp, min, max } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let b_min = min.eval(&ctx, &mut self.rng);
                    let b_max = max.eval(&ctx, &mut self.rng);
                    let off = Vec3::new(
                        self.rng.range(b_min.x, b_max.x),
                        self.rng.range(b_min.y, b_max.y),
                        self.rng.range(b_min.z, b_max.z),
                    );
                    p.pos = cp_positions[cp_idx] + off;
                    p.lock_cp = Some(*cp);
                    p.lock_offset = off;
                }
                InitDef::RingWave {
                    cp,
                    initial_radius,
                    thickness,
                    particles_per_orbit,
                    even_distribution,
                    initial_speed_min,
                    initial_speed_max,
                    yaw,
                    pitch,
                    roll,
                } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let r0 = initial_radius.eval(&ctx, &mut self.rng).max(0.0);
                    let thick = thickness.eval(&ctx, &mut self.rng).max(0.0);
                    let ppo = particles_per_orbit.eval(&ctx, &mut self.rng);
                    let angle = if *even_distribution {
                        let denom = if ppo > 1.0 {
                            ppo
                        } else {
                            batch_count.max(1) as f32
                        };
                        (seq_index as f32 / denom) * std::f32::consts::TAU
                    } else {
                        self.rng.range(0.0, std::f32::consts::TAU)
                    };
                    let r = r0 + self.rng.range(0.0, thick);
                    let local = Vec3::new(angle.cos() * r, angle.sin() * r, 0.0);
                    let y = yaw.eval(&ctx, &mut self.rng).to_radians();
                    let pi = pitch.eval(&ctx, &mut self.rng).to_radians();
                    let ro = roll.eval(&ctx, &mut self.rng).to_radians();
                    let q = cp_rotations[cp_idx]
                        * Quat::from_euler(bevy::math::EulerRot::ZYX, y, pi, ro);
                    let off = q * local;
                    p.pos = cp_positions[cp_idx] + off;
                    p.lock_cp = Some(*cp);
                    p.lock_offset = off;
                    let smin = initial_speed_min.eval(&ctx, &mut self.rng);
                    let smax = initial_speed_max.eval(&ctx, &mut self.rng);
                    let spd = self.rng.range(smin, smax);
                    if spd.abs() > 1e-4 {
                        let out_dir =
                            (q * Vec3::new(angle.cos(), angle.sin(), 0.0)).normalize_or_zero();
                        p.vel += out_dir * spd;
                    }
                }
                InitDef::PositionOffset {
                    cp,
                    offset_min,
                    offset_max,
                    local_coords,
                } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let o_min = offset_min.eval(&ctx, &mut self.rng);
                    let o_max = offset_max.eval(&ctx, &mut self.rng);
                    let raw = Vec3::new(
                        self.rng.range(o_min.x, o_max.x),
                        self.rng.range(o_min.y, o_max.y),
                        self.rng.range(o_min.z, o_max.z),
                    );
                    let off = if *local_coords {
                        cp_rotations[cp_idx] * raw
                    } else {
                        raw
                    };
                    p.pos += off;
                    p.lock_offset += off;
                }
                InitDef::RandomColor {
                    color_min,
                    color_max,
                } => {
                    let t = self.rng.next_f32();
                    p.color = color_min.lerp(*color_max, t);
                    p.initial_color = p.color;
                }
                InitDef::RandomAlpha {
                    alpha_min,
                    alpha_max,
                } => {
                    p.alpha = self.rng.range(*alpha_min, *alpha_max).clamp(0.0, 1.0);
                    p.initial_alpha = p.alpha;
                }
                InitDef::RandomRadius {
                    radius_min,
                    radius_max,
                } => {
                    p.radius = self.rng.range(*radius_min, *radius_max).max(0.0);
                    p.initial_radius = p.radius;
                }
                InitDef::RandomLifeTime { life_min, life_max } => {
                    p.lifetime = self.rng.range(*life_min, *life_max).clamp(0.02, 30.0);
                }
                InitDef::RandomRotation { deg_min, deg_max } => {
                    p.rotation_deg = self.rng.range(*deg_min, *deg_max);
                    p.initial_rotation_deg = p.rotation_deg;
                }
                InitDef::RandomRotationSpeed { deg_min, deg_max } => {
                    p.rot_speed_deg = self.rng.range(*deg_min, *deg_max);
                    p.initial_rot_speed_deg = p.rot_speed_deg;
                }
                InitDef::RandomSequence { min, max, second } => {
                    // Authored bounds are inclusive nonnegative int32 values.
                    let span = max.saturating_sub(*min).saturating_add(1);
                    let value = min.saturating_add(self.rng.next_u32() % span);
                    if *second {
                        p.second_sequence = value;
                        p.initial_second_sequence = value;
                    } else {
                        p.sequence = value;
                    }
                }
                InitDef::RemapParticleCountToScalar {
                    field,
                    input_min,
                    input_max,
                    output_min,
                    output_max,
                    set_method,
                } => {
                    let denom = (*input_max - *input_min).abs().max(1e-4);
                    let t = ((seq_index as f32 - *input_min) / denom).clamp(0.0, 1.0);
                    let v = output_min + (output_max - output_min) * t;
                    p.set_scalar(*field, v, *set_method, true, 1.0);
                }
                InitDef::RandomYawFlip => {
                    p.yaw_flip = (self.rng.next_u32() & 1) != 0;
                }
                InitDef::InitialVelocityNoise {
                    min,
                    max,
                    local_coords,
                    cp,
                } => {
                    let v_min = min.eval(&ctx, &mut self.rng);
                    let v_max = max.eval(&ctx, &mut self.rng);
                    let raw = Vec3::new(
                        self.rng.range(v_min.x, v_max.x),
                        self.rng.range(v_min.y, v_max.y),
                        self.rng.range(v_min.z, v_max.z),
                    );
                    if *local_coords {
                        let cp_idx = (*cp).min(63) as usize;
                        p.vel += cp_rotations[cp_idx] * raw;
                    } else {
                        p.vel += raw;
                    }
                }
                InitDef::VelocityRandom { min, max } => {
                    let v_min = min.eval(&ctx, &mut self.rng);
                    let v_max = max.eval(&ctx, &mut self.rng);
                    p.vel += Vec3::new(
                        self.rng.range(v_min.x, v_max.x),
                        self.rng.range(v_min.y, v_max.y),
                        self.rng.range(v_min.z, v_max.z),
                    );
                }
                InitDef::CreateOnModel { cp } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let off = Vec3::new(
                        self.rng.range(-18.0, 18.0),
                        self.rng.range(-18.0, 18.0),
                        self.rng.range(6.0, 68.0),
                    );
                    p.pos = cp_positions[cp_idx] + off;
                    p.lock_cp = Some(*cp);
                    p.lock_offset = off;
                }
                InitDef::CreateSequentialPath {
                    start_cp,
                    end_cp,
                    num_to_create,
                    bulge,
                } => {
                    let a = cp_positions[(*start_cp).min(63) as usize];
                    let b = cp_positions[(*end_cp).min(63) as usize];
                    let n = num_to_create.eval(&ctx, &mut self.rng).max(2.0);
                    let t = (batch_i as f32 / (n - 1.0)).clamp(0.0, 1.0);
                    let mut pos = a.lerp(b, t);
                    if bulge.abs() > 1e-4 {
                        let dist = a.distance(b);
                        pos.z += (t * std::f32::consts::PI).sin() * dist * *bulge * 0.25;
                    }
                    p.pos = pos;
                }
                InitDef::RemapInitialDirectionToNormal { cp, rotation, normalize, scale } => {
                    let v = *rotation * (p.pos - cp_positions[usize::from(*cp)]);
                    let mapped = if *normalize { v.normalize_or_zero() } else { v } * *scale;
                    if mapped.is_finite() {
                        p.normal = mapped;
                    }
                }
                InitDef::NormalAlignToCp { cp } => {
                    let cp_idx = (*cp).min(63) as usize;
                    p.normal = cp_forwards[cp_idx];
                }
                InitDef::RemapTransformOrientationToRotations {
                    cp,
                    rotation_offset,
                } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let (y, pi, r) = cp_rotations[cp_idx].to_euler(bevy::math::EulerRot::ZYX);
                    p.rotation_3d = Vec3::new(
                        pi.to_degrees() + rotation_offset.x,
                        y.to_degrees() + rotation_offset.y,
                        r.to_degrees() + rotation_offset.z,
                    );
                }
                InitDef::Orient2DRelToCp {
                    cp,
                    field_output,
                    rot_offset,
                } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let diff = p.pos - cp_positions[cp_idx];
                    let yaw_deg = diff.y.atan2(diff.x).to_degrees() + *rot_offset;
                    if *field_output == 12 {
                        p.rotation_3d.y = yaw_deg;
                    } else {
                        p.rotation_deg = yaw_deg;
                        p.initial_rotation_deg = yaw_deg;
                    }
                }
            }
        }
        if !p.has_explicit_prev_pos {
            p.prev_pos = p.pos;
        }
        p
    }
}

/// A contiguous preorder slice represents one authored child edge. Repeated
/// edges can share their CompiledSystem but never the driven CP or its history.
struct ChildRoute {
    parent: usize,
    rule: usize,
    children: std::ops::Range<usize>,
    cp: u8,
    // None selects a per-edge (SetPerChildControlPoint) assignment.
    // The positions-only group writer uses the same source particle ordinal
    // for the same CP on every matching authored direct edge.
    group_particle: Option<u8>,
    current: Option<(Vec3, Option<Quat>)>,
    previous: Option<(Vec3, Option<Quat>)>,
}

impl SubSystemState {
    fn drive_children(
        &mut self, parent: usize, routes: &mut [ChildRoute], stopped: bool,
        positions: &[Vec3; 64], speeds: &[f32; 64],
    ) {
        let n = self.particles.len() as i32;
        if n == 0 || self.def.per_child.is_empty() {
            return;
        }
        let ctx = self.def.collection_ctx(self.age - self.delay, self.emitted_total, positions, speeds);
        for (number, rule) in self.def.per_child.iter().enumerate() {
            if !rule.endcap.is_active(stopped)
                || rule.strength.as_ref().is_some_and(|s| s.eval(&ctx, &mut self.rng) <= 0.0)
            {
                continue;
            }
            let mut source = rule.first.eval(&ctx, &mut self.rng) as i32;
            if !(0..n).contains(&source) {
                continue;
            }
            let increment = rule.increment.eval(&ctx, &mut self.rng) as i32 % n;
            let limit = rule.count.unwrap_or(n as usize).min((n - source) as usize);
            for slot in routes.iter_mut().filter(|r| r.group_particle.is_none() && r.parent == parent && r.rule == number).take(limit) {
                let Some(p) = self.particles.get(source as usize) else { break };
                let axis = if rule.velocity {
                    p.pos - p.prev_pos
                } else {
                    match rule.orientation {
                        0 => p.pos,
                        2 => p.prev_pos,
                        6 => p.color,
                        21 => p.normal,
                        _ => Vec3::ZERO,
                    }
                };
                let rotation = axis.try_normalize().map(|dir| point_at_basis(dir, false))
                    .or_else(|| slot.current.and_then(|sample| sample.1));
                if p.pos.is_finite() {
                    slot.current = Some((p.pos, rotation));
                }
                source += increment;
                if source < 0 {
                    source += n;
                }
            }
        }
    }

    fn drive_position_child_groups(
        &self, parent: usize, routes: &mut [ChildRoute], stopped: bool,
    ) {
        if self.particles.is_empty() {
            return;
        }
        for route in routes.iter_mut().filter(|r| r.parent == parent) {
            let Some(ordinal) = route.group_particle else { continue };
            let entry = &self.def.operators[route.rule];
            if !entry.endcap.is_active(stopped) {
                continue;
            }
            if let Some(p) = self.particles.get(usize::from(ordinal))
                && p.pos.is_finite()
            {
                route.current = Some((p.pos, None));
            }
        }
    }

    /// Keep the common world step allocation-free. Only a subtree affected by
    /// a scoped child operator needs a temporary CP frame.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn step_scoped(
        &mut self, index: usize, routes: &mut [ChildRoute], dt: f32, stopped: bool,
        position_child_scopes: bool, mut pos: [Vec3; 64], mut prev: [Vec3; 64],
        mut rot: [Quat; 64], mut prev_rot: [Quat; 64], mut speed: [f32; 64],
        budget: &mut usize,
    ) {
        for route in routes.iter().filter(|r| r.children.contains(&index)) {
            let Some((p, q)) = route.current else { continue };
            let cp = usize::from(route.cp);
            let (old, old_q) = route.previous.unwrap_or((p, q));
            pos[cp] = p;
            prev[cp] = old;
            rot[cp] = q.unwrap_or(rot[cp]);
            prev_rot[cp] = old_q.unwrap_or(prev_rot[cp]);
            speed[cp] = if dt > 1e-5 { p.distance(old) / dt } else { 0.0 };
        }
        let mut local_stop = stopped;
        if (!self.end_cap || stopped) && self.age + dt >= self.delay {
            self.run_pre_emission(dt, &mut local_stop, &mut pos, &mut rot, &speed);
        }
        let forward = rot.map(|q| (q * Vec3::X).normalize_or_zero());
        self.step(dt, local_stop, &pos, &prev, &rot, &prev_rot, &forward, &speed, budget);
        self.drive_children(index, routes, local_stop, &pos, &speed);
        if position_child_scopes {
            self.drive_position_child_groups(index, routes, local_stop);
        }
    }
}

/// Only an exact handoff can retain a flight's emission order. This does
/// not change manager lifetime, control points, rendering or model slots.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FlightHandoff {
    fallback_id: u64,
    visible_since: i32,
    start_tick: i32,
}

pub(crate) struct EffectInstance {
    pub(crate) id: u64,
    pub(crate) resource: u64,
    pub(crate) cp_positions: [Vec3; 64],
    pub(crate) prev_cp_positions: [Vec3; 64],
    pub(crate) cp_rotations: [Quat; 64],
    pub(crate) prev_cp_rotations: [Quat; 64],
    pub(crate) cp_forwards: [Vec3; 64],
    pub(crate) cp_speeds: [f32; 64],
    cp_initialized: [bool; 64],
    sampled_cps: u64,
    current_cps: u64,
    // CPs consumed by the last simulation step, not just this render relatch.
    simulated_pins: u64,
    simulated_pin_stop: bool,
    created_frame: u64,
    projectile_visible_since: Option<i32>,
    emission_handoff: Option<FlightHandoff>,
    models_require_sample: bool,
    pub(crate) visible: bool,
    pub(crate) stopped: bool,
    pub(crate) destroy_on_missing: bool,
    pub(crate) tint: Vec3,
    pub(crate) scale_override: f32,
    pub(crate) subsystems: Vec<SubSystemState>,
    child_routes: Vec<ChildRoute>,
    position_child_scopes: bool,
    last_seen_frame: u64,
    #[cfg(test)]
    budget_subsystems: Option<Vec<String>>,
}

impl EffectInstance {
    fn new(id: u64, resource: u64, root: Arc<CompiledSystem>, frame: u64) -> Self {
        // Keep this CPU experiment out of production until renderers read the
        // same child-local CP frame and authored tests have passed.
        Self::new_with_child_scopes(id, resource, root, frame, false)
    }

    #[cfg(test)]
    fn new_with_renderer_safe_child_scopes(
        id: u64, resource: u64, root: Arc<CompiledSystem>, frame: u64,
    ) -> Option<Self> {
        (root_scope_renderer_is_safe(&root) == Some(true))
            .then(|| Self::new_with_child_scopes(id, resource, root, frame, true))
    }

    fn new_with_child_scopes(
        id: u64, resource: u64, root: Arc<CompiledSystem>, frame: u64, position_child_scopes: bool,
    ) -> Self {
        let mut subsystems = Vec::new();
        let mut child_routes = Vec::new();
        flatten_subsystems(
            &root,
            0.0,
            false,
            (id as u32).wrapping_mul(2654435761),
            &mut subsystems,
            &mut child_routes,
            position_child_scopes,
        );
        Self {
            id,
            resource,
            cp_positions: [Vec3::ZERO; 64],
            prev_cp_positions: [Vec3::ZERO; 64],
            cp_rotations: [Quat::IDENTITY; 64],
            prev_cp_rotations: [Quat::IDENTITY; 64],
            cp_forwards: [Vec3::X; 64],
            cp_speeds: [0.0; 64],
            cp_initialized: [false; 64],
            sampled_cps: 0,
            current_cps: 0,
            simulated_pins: 0,
            simulated_pin_stop: false,
            created_frame: frame,
            projectile_visible_since: None,
            emission_handoff: None,
            models_require_sample: false,
            visible: true,
            stopped: false,
            destroy_on_missing: false,
            tint: Vec3::ONE,
            scale_override: 1.0,
            subsystems,
            child_routes,
            position_child_scopes,
            last_seen_frame: frame,
            #[cfg(test)]
            budget_subsystems: None,
        }
    }

    fn bind_projectile(&mut self, entity_index: i32, visible_since: i32) {
        self.projectile_visible_since = Some(visible_since);
        self.models_require_sample = ABILITY_BULLET_INDICES.contains(&entity_index);
    }

    fn apply_cps(&mut self, cps: &[ControlPointSample]) {
        self.sampled_cps = 0;
        self.current_cps = 0;
        for cp in cps {
            let idx = usize::from(cp.index);
            if idx >= 64 || !cp.position.iter().all(|v| v.is_finite()) {
                continue;
            }
            self.sampled_cps |= 1u64 << idx;
            let current = u64::from(cp.binding_current) << idx;
            self.current_cps = (self.current_cps & !(1u64 << idx)) | current;
            let pos = Vec3::from_array(cp.position);
            self.cp_positions[idx] = pos;
            let q = Quat::from_xyzw(
                cp.orientation[0],
                cp.orientation[1],
                cp.orientation[2],
                cp.orientation[3],
            );
            let q = if q.length_squared().is_finite() && q.length_squared() > 1e-6 {
                q.normalize()
            } else {
                Quat::IDENTITY
            };
            self.cp_rotations[idx] = q;
            self.cp_forwards[idx] = (q * Vec3::X).normalize_or_zero();
            if !self.cp_initialized[idx] {
                self.prev_cp_positions[idx] = pos;
                self.prev_cp_rotations[idx] = q;
                self.cp_initialized[idx] = true;
            }
        }
    }

    pub(crate) fn has_pinned_endpoints(&self, def: &CompiledSystem) -> bool {
        let Some(rules) = &def.rope else { return true };
        !rules.unsupported_pin && rules.pins.iter().all(|pin| {
            if !pin.endcap.is_active(self.stopped) {
                return true;
            }
            let cp = usize::from(pin.cp);
            if !self.visible || cp >= 64 || !pin.endcap.is_active(self.simulated_pin_stop)
                || self.current_cps & self.simulated_pins & (1u64 << cp) == 0
                || self.cp_positions[cp] != self.prev_cp_positions[cp]
            {
                return false;
            }
            // A same-clock relatch does not step the spring. Do not label its
            // old geometry as current when a locally offset pin has turned.
            !pin.local || self.cp_rotations[cp] == self.prev_cp_rotations[cp]
                || self.cp_rotations[cp] == -self.prev_cp_rotations[cp]
        })
    }

    #[cfg(test)]
    fn budget_subsystem(
        trace: &mut Option<Vec<String>>,
        old: Option<(usize, f32, u32, usize, usize)>,
        index: usize,
        sub: &SubSystemState,
        budget: usize,
        scoped: bool,
    ) {
        if let (Some(trace), Some((old_budget, old_age, old_emitted, old_live, old_fired))) =
            (trace, old)
        {
            trace.push(format!(
                "{index} {} scoped={scoped} delay={} budget={old_budget}->{budget} age={old_age:.5}->{:.5} emitted={old_emitted}->{} live={old_live}->{} instant={old_fired}->{}",
                sub.def.path, sub.delay, sub.age, sub.emitted_total, sub.particles.len(),
                sub.burst_fired.iter().filter(|&&fired| fired).count(),
            ));
        }
    }

    fn step_instance(&mut self, dt: f32, budget: &mut usize) {
        self.step_instance_with_model_slot(dt, budget, None);
    }

    fn step_instance_with_model_slot(&mut self, dt: f32, budget: &mut usize, mut reserved: Option<usize>) {
        if dt > 1e-5 {
            for i in 0..64 {
                if self.cp_initialized[i] {
                    self.cp_speeds[i] =
                        (self.cp_positions[i] - self.prev_cp_positions[i]).length() / dt;
                } else {
                    self.cp_speeds[i] = 0.0;
                }
            }
        }

        // Run pre-emission operators in preorder so parent CPs (e.g. CP60/61/62 HSV shift,
        // CP1 offsets, CP5 speed) propagate to all child subsystems on the same frame.
        let mut stopped = self.stopped;
        for route in &mut self.child_routes {
            route.previous = route.current;
        }
        for (index, sub) in self.subsystems.iter_mut().enumerate() {
            if self.child_routes.iter().any(|r| r.children.contains(&index)) {
                continue;
            }
            sub.run_pre_emission(
                dt,
                &mut stopped,
                &mut self.cp_positions,
                &mut self.cp_rotations,
                &self.cp_speeds,
            );
        }
        self.stopped = stopped;
        // Refresh forwards in case SetControlPointRotation mutated any CP rotation.
        for i in 0..64 {
            self.cp_forwards[i] = (self.cp_rotations[i] * Vec3::X).normalize_or_zero();
        }

        for (index, sub) in self.subsystems.iter_mut().enumerate() {
            if reserved == Some(index) {
                // Return the protected slot at the exact emitter, without changing
                // authored order or turning the model into a separate simulation.
                *budget += 1;
                reserved = None;
            }
            #[cfg(test)]
            let before = self.budget_subsystems.as_ref().map(|_| (
                *budget, sub.age, sub.emitted_total, sub.particles.len(),
                sub.burst_fired.iter().filter(|&&fired| fired).count(),
            ));
            if self.child_routes.iter().any(|r| r.children.contains(&index)) {
                sub.step_scoped(index, &mut self.child_routes, dt, self.stopped,
                    self.position_child_scopes, self.cp_positions, self.prev_cp_positions, self.cp_rotations,
                    self.prev_cp_rotations, self.cp_speeds, budget);
                #[cfg(test)]
                Self::budget_subsystem(&mut self.budget_subsystems, before, index, sub, *budget, true);
                continue;
            }
            sub.step(
                dt,
                self.stopped,
                &self.cp_positions,
                &self.prev_cp_positions,
                &self.cp_rotations,
                &self.prev_cp_rotations,
                &self.cp_forwards,
                &self.cp_speeds,
                budget,
            );
            if !sub.def.per_child.is_empty() {
                sub.drive_children(index, &mut self.child_routes, self.stopped, &self.cp_positions, &self.cp_speeds);
            }
            if self.position_child_scopes {
                sub.drive_position_child_groups(index, &mut self.child_routes, self.stopped);
            }
            sub.apply_child_control_points(
                self.stopped,
                self.position_child_scopes,
                &mut self.cp_positions,
                &mut self.cp_rotations,
                &mut self.cp_forwards,
            );
            #[cfg(test)]
            Self::budget_subsystem(&mut self.budget_subsystems, before, index, sub, *budget, false);
        }

        if reserved.is_some() {
            // A reservation must never hide budget from remaining systems.
            *budget += 1;
        }
        self.prev_cp_positions = self.cp_positions;
        self.prev_cp_rotations = self.cp_rotations;
        if dt > 0.0 {
            self.simulated_pins = self.current_cps;
            self.simulated_pin_stop = self.stopped;
        }
    }

    fn step_frame(&mut self, dt: f32, frame: u64, budget: &mut usize, mut reserved: Option<usize>) {
        if self.created_frame == frame {
            // sync_instance prewarmed against this frame's clock. Keep the existing limit
            // on the first additional step; only ongoing instances need full catch-up.
            self.step_instance_with_model_slot(dt.min(MAX_INTEGRATION_STEP_SECS), budget, reserved);
            return;
        }
        let steps =
            ((dt / MAX_INTEGRATION_STEP_SECS).ceil() as usize).clamp(1, MAX_FRAME_SUBSTEPS);
        if steps == 1 {
            self.step_instance_with_model_slot(dt, budget, reserved);
            return;
        }

        let step_dt = dt / steps as f32;
        // An external CP should move over the whole interval, not jump on the first
        // substep and stop on the rest. Leave graph-authored (unsampled) CPs alone.
        let mask = if self.last_seen_frame == frame {
            self.sampled_cps
        } else {
            0
        };
        let start_pos = self.prev_cp_positions;
        let start_rot = self.prev_cp_rotations;
        let end_pos = self.cp_positions;
        let end_rot = self.cp_rotations;
        for step in 1..=steps {
            let fraction = step as f32 / steps as f32;
            let mut remaining = mask;
            while remaining != 0 {
                let idx = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                if step == steps {
                    self.cp_positions[idx] = end_pos[idx];
                    self.cp_rotations[idx] = end_rot[idx];
                } else {
                    self.cp_positions[idx] = start_pos[idx].lerp(end_pos[idx], fraction);
                    self.cp_rotations[idx] = start_rot[idx].slerp(end_rot[idx], fraction);
                }
            }
            self.step_instance_with_model_slot(step_dt, budget, reserved.take());
        }
    }

    fn prewarm(&mut self, seconds: f32, mut budget: usize) {
        let steps = ((seconds / 0.05).ceil() as usize).clamp(1, 10);
        let step_dt = seconds / steps as f32;
        let saved_stopped = self.stopped;
        self.stopped = false;
        for _ in 0..steps {
            self.step_instance(step_dt, &mut budget);
        }
        self.stopped = saved_stopped;
    }

    fn needs_model_birth(&self, subsystem: usize) -> bool {
        !self.stopped && self.visible
            && self.subsystems.get(subsystem).is_some_and(|sub| {
                sub.emitted_total == 0 && sub.particles.is_empty()
                    && sub.burst_fired.as_slice() == [false]
            })
    }

    fn inherited_emission_order(&self, frame: u64) -> Option<u64> {
        self.emission_handoff
            // Use the sync-time decision for both passes: a pre-emission
            // operator can stop the instance while it is being stepped.
            .filter(|_| self.last_seen_frame == frame)
            .map(|link| link.fallback_id)
    }

    fn sampled_projectile(&self, frame: u64) -> bool {
        self.projectile_visible_since.is_some() && self.last_seen_frame == frame
    }

    fn particle_count(&self) -> usize {
        self.subsystems.iter().map(|s| s.particles.len()).sum()
    }

    fn has_live_particles(&self) -> bool {
        self.subsystems.iter().any(|s| !s.particles.is_empty())
    }
}

fn position_scope_recipient_is_proven(sys: &CompiledSystem) -> bool {
    // Refuse to move collection-wide pre-emission/stop behavior or a
    // legacy writer into a scoped subtree; the old approximation is not a
    // proven description of either operator's scope.
    !sys.operators.iter().any(|entry| matches!(entry.op,
        OpDef::SetControlPointsToParticle { .. }
            | OpDef::SetChildControlPoints { scoped_group: None, .. }
    )) && sys.pre_emission.iter().all(|op| matches!(op,
        PreEmissionDef::SetSingleControlPointPosition {
            set_once: false, scope_repeated: true, endcap: EndCapState::Always, ..
        }
    ))
        && sys.children.iter().all(|edge| position_scope_recipient_is_proven(&edge.system))
}

fn position_child_group_rules(sys: &CompiledSystem) -> Vec<(usize, i32, u8, u8)> {
    sys.operators.iter().enumerate().filter_map(|(rule, entry)| {
        let OpDef::SetChildControlPoints {
            first_cp, num_cps, scoped_group: Some(group), ..
        } = entry.op else { return None };
        let last = first_cp.checked_add(num_cps).filter(|last| *last <= 64 && num_cps > 0)?;
        let cps = first_cp..last;
        if sys.per_child.iter().any(|r| r.group == group && cps.contains(&r.cp))
            || sys.children.iter().filter(|edge| edge.system.group == group)
                .any(|edge| !position_scope_recipient_is_proven(&edge.system))
        {
            // Do not guess same-CP ordering across the two writer classes or
            // route a partial set of matching edges if one is unverified.
            return None;
        }
        Some((rule, group, first_cp, num_cps))
    }).collect()
}

/// First admissible subset: every collection that would receive a scoped
/// position has a CP-independent renderer and no native cable pin consumer.
/// None is unproven, Some(false) is no position-writer route. This walks once
/// in test; cache by exact loaded definition before any production opt-in.
#[cfg(test)]
fn root_scope_renderer_is_safe(sys: &CompiledSystem) -> Option<bool> {
    fn renderers_independent(sys: &CompiledSystem) -> bool {
        sys.renderers.iter().all(|r| r.cp_use_in_draw_collector().can_reuse_root_after_position_scope())
            && sys.rope.as_ref().is_none_or(|rope| !rope.unsupported_pin && rope.pins.is_empty())
            && sys.children.iter().all(|child| renderers_independent(&child.system))
    }
    let rules = position_child_group_rules(sys);
    let supported = sys.operators.iter().filter(|entry| matches!(entry.op,
        OpDef::SetChildControlPoints { scoped_group: Some(_), .. }
    )).count();
    // Reject partial claims, omitted matches and legacy cross-branch writes.
    if rules.len() != supported || sys.operators.iter().any(|entry| matches!(entry.op,
        OpDef::SetChildControlPoints { scoped_group: None, .. } | OpDef::SetControlPointsToParticle { .. }
    )) {
        return None;
    }
    for &(_, group, _, _) in &rules {
        let mut matches = sys.children.iter().filter(|child| child.system.group == group).peekable();
        matches.peek()?;
        if !matches.all(|child| renderers_independent(&child.system)) {
            return None;
        }
    }
    let mut has_route = !rules.is_empty();
    for child in &sys.children {
        has_route |= root_scope_renderer_is_safe(&child.system)?;
    }
    Some(has_route)
}

fn flatten_subsystems(
    sys: &Arc<CompiledSystem>,
    delay: f32,
    end_cap: bool,
    seed: u32,
    out: &mut Vec<SubSystemState>,
    routes: &mut Vec<ChildRoute>,
    position_child_scopes: bool,
) {
    let parent = out.len();
    let has_pre = !sys.pre_emission.is_empty();
    let has_render = !sys.renderers.is_empty() && !sys.screen_space && sys.max_particles > 0;
    let drives_cp = sys.drives_control_points && !sys.screen_space && sys.max_particles > 0;
    if has_pre || has_render || drives_cp {
        out.push(SubSystemState::new(sys.clone(), delay, end_cap, seed));
    }
    let group_rules = if drives_cp && position_child_scopes {
        position_child_group_rules(sys)
    } else {
        Vec::new()
    };
    for (idx, child) in sys.children.iter().enumerate() {
        let child_seed = seed.wrapping_add((idx as u32 + 1).wrapping_mul(0x9e37_79b9));
        let first = out.len();
        let before = routes.len();
        if drives_cp {
            for (rule, input) in sys.per_child.iter().enumerate() {
                if child.system.group == input.group {
                    routes.push(ChildRoute {
                        parent, rule, children: first..first, cp: input.cp, group_particle: None,
                        current: None, previous: None,
                    });
                }
            }
        }
        for &(rule, group, cp, count) in &group_rules {
            if child.system.group == group {
                for source in 0..count {
                    routes.push(ChildRoute {
                        parent, rule, children: first..first, cp: cp + source,
                        group_particle: Some(source), current: None, previous: None,
                    });
                }
            }
        }
        let after = routes.len();
        flatten_subsystems(
            &child.system,
            delay + child.delay,
            end_cap || child.end_cap,
            child_seed,
            out,
            routes,
            position_child_scopes,
        );
        for route in &mut routes[before..after] {
            route.children.end = out.len();
        }
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(super) struct CapacityIncumbent {
    pub(super) id: u64,
    pub(super) resource: u64,
    pub(super) refreshed: bool,
    pub(super) hard_missing: bool,
    pub(super) projectile: bool,
    pub(super) visible: bool,
    pub(super) stopped: bool,
    pub(super) particles: usize,
    pub(super) pending_endcap: bool,
    pub(super) deferred_prewarm: bool,
}

#[cfg(test)]
#[derive(Debug, Default)]
pub(super) struct EmissionBudgetTrace {
    target: u64,
    pub(super) before_sync: Option<usize>,
    dt: f32,
    cached_pre_step: Option<usize>,
    exact_pre_step: usize,
    missing_immediate: usize,
    opening: usize,
    reserved: usize,
    flights: Vec<(u64, usize, usize)>,
    native_claim: Option<(bool, bool, bool, usize, usize)>,
    ordinary_step: Option<(usize, usize, usize)>,
    target_subsystems: Vec<String>,
    // slots at step: all, refreshed, guaranteed hard-missing
    pre_step_slots: Option<(usize, usize, usize)>,
    // ordinary sync: all, cap, refreshed, hard-missing, retired-stop cache hit;
    // graph load result; post-sync all and exact current target
    ordinary_sync: Option<((usize, usize, usize, usize, bool), &'static str, (usize, bool))>,
    // Populated only on a watched, capacity-denied ordinary sync.
    pub(super) capacity_incumbents: Vec<CapacityIncumbent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ModelBirthSlot {
    id: u64,
    resource: u64,
    visible_since: i32,
    subsystem: usize,
}

struct DeferredPrewarm {
    id: u64,
    resource: u64,
    seconds: f32,
}

#[derive(Default)]
pub(crate) struct ParticleSimWorld {
    #[cfg(test)]
    emission_budget_trace: Option<EmissionBudgetTrace>,
    pub(crate) instances: HashMap<u64, EffectInstance>,
    // Spent stops evicted for a projectile: id -> (resource, last sampled frame).
    retired_stops: HashMap<u64, (u64, u64)>,
    sampled_projectiles: Vec<u64>,
    emission_order: Vec<u64>,
    // Transient reservations against the existing global budget, never extra capacity.
    model_birth_slots: Vec<ModelBirthSlot>,
    deferred_prewarms: Vec<DeferredPrewarm>,
    // Count once on the first prewarm, then track admissions until step_all.
    sync_particles: Option<usize>,
    frame_counter: u64,
    last_clock: f64,
}

impl ParticleSimWorld {
    /// A replay source/epoch cut may retain the same displayed tick. Discard its
    /// simulated lifetimes without releasing reusable map/vector capacity.
    pub(crate) fn reset_discontinuity(&mut self) {
        self.clear_lifetimes();
        self.last_clock = f64::NAN;
    }

    fn clear_lifetimes(&mut self) {
        self.instances.clear();
        self.retired_stops.clear();
        self.sampled_projectiles.clear();
        self.emission_order.clear();
        self.model_birth_slots.clear();
        self.deferred_prewarms.clear();
        self.sync_particles = None;
    }

    #[cfg(test)]
    pub(super) fn watch_emission_budget(&mut self, target: Option<u64>) {
        self.emission_budget_trace = target.map(|target| EmissionBudgetTrace {
            target,
            ..Default::default()
        });
    }

    #[cfg(test)]
    pub(super) fn emission_budget_trace(&self) -> Option<&EmissionBudgetTrace> {
        self.emission_budget_trace.as_ref()
    }

    pub(crate) fn begin_frame(&mut self, clock_seconds: f64) -> f32 {
        #[cfg(test)]
        if let Some(trace) = self.emission_budget_trace.as_mut() {
            trace.before_sync = Some(self.instances.values().map(EffectInstance::particle_count).sum());
        }
        // A missing sample ends continuity, including on paused or skipped steps.
        self.retired_stops
            .retain(|_, (_, seen)| *seen == self.frame_counter);
        self.sync_particles = None;
        self.model_birth_slots.clear();
        self.deferred_prewarms.clear();
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let raw_dt = clock_seconds - self.last_clock;
        self.last_clock = clock_seconds;
        if !raw_dt.is_finite() || raw_dt < 0.0 || raw_dt > 3.0 {
            // Even a single backwards replay tick invalidates accumulated CP
            // history and burst state. Do not retain future particles on rewind.
            self.clear_lifetimes();
            return 1.0 / 60.0;
        }
        // At the normal 15 Hz Low cadence or 10 FPS cap, a replay interval already
        // exceeds one integration step. Bound recovery after a hitch, not normal playback.
        (raw_dt as f32).clamp(0.0, MAX_REPLAY_FRAME_SECS)
    }

    pub(super) fn reserve_projectile_model_birth(
        &mut self,
        sample: &Projectile,
        ready_subsystem: impl FnOnce(u64) -> Option<usize>,
    ) {
        if !ABILITY_BULLET_INDICES.contains(&sample.entity_index)
            || sample.appearance.model.is_some()
        {
            return;
        }
        let Some(resource) = sample.appearance.particle.fallback() else { return };
        let id = Self::projectile_instance_id(sample);
        if self.model_birth_slots.iter().any(|slot| slot.id == id) {
            // One reservation per packed full entity identity on this input.
            return;
        }
        let existing = self.instances.get(&id).filter(|inst| {
            inst.resource == resource && inst.projectile_visible_since == Some(sample.visible_since)
        });
        if existing.is_some_and(|inst| inst.subsystems.iter().any(|sub| {
            sub.emitted_total > 0 && sub.def.renderers.iter().any(|r| matches!(r, RendererDef::Models { .. }))
        })) {
            return;
        }
        let Some(subsystem) = ready_subsystem(resource) else { return };
        if existing.is_some_and(|inst| !inst.needs_model_birth(subsystem)) {
            return;
        }
        self.model_birth_slots.push(ModelBirthSlot {
            id, resource, visible_since: sample.visible_since, subsystem,
        });
    }

    fn particle_limit(focus: bool) -> usize {
        if focus {
            MAX_TOTAL_PARTICLES_FOCUS
        } else {
            MAX_TOTAL_PARTICLES_GRID
        }
    }

    fn remove_instance(&mut self, id: u64) {
        if !self.deferred_prewarms.is_empty() {
            self.deferred_prewarms.retain(|entry| entry.id != id);
        }
        if let Some(old) = self.instances.remove(&id)
            && let Some(total) = &mut self.sync_particles
        {
            *total -= old.particle_count();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_instance(
        &mut self,
        id: u64,
        resource: u64,
        age_seconds: f32,
        stopped: bool,
        visible: bool,
        tint: Option<[u8; 3]>,
        scale_override: f32,
        cps: &[ControlPointSample],
        archive: &mut VpkParticleArchive,
        focus: bool,
    ) {
        #[cfg(test)]
        let before = self.emission_budget_trace.as_ref().filter(|trace| trace.target == id).map(|_| {
            let cap = if focus { MAX_ACTIVE_INSTANCES_FOCUS } else { MAX_ACTIVE_INSTANCES_GRID };
            let (all, refreshed, missing) = self.admission_slot_counts();
            let retired = self.retired_stops.get(&id).is_some_and(|(r, _)| stopped && *r == resource);
            (all, cap, refreshed, missing, retired)
        });
        #[cfg(test)]
        let mut load = "not-requested";
        self.sync_instance_with(
            id,
            resource,
            age_seconds,
            stopped,
            visible,
            tint,
            scale_override,
            cps,
            focus,
            false,
            || {
                let root = archive.system_by_id(resource);
                #[cfg(test)]
                if before.is_some() {
                    load = match &root {
                        Some(root) if root.has_visuals() => "authored-visuals",
                        Some(_) => "no-visuals",
                        None => "missing-graph",
                    };
                }
                root
            },
        );
        #[cfg(test)]
        if let Some(before) = before {
            let admitted = self.instances.get(&id).is_some_and(|inst| {
                inst.resource == resource && inst.last_seen_frame == self.frame_counter
            });
            if let Some(trace) = self.emission_budget_trace.as_mut() {
                trace.ordinary_sync = Some((before, load, (self.instances.len(), admitted)));
            }
        }
    }

    #[cfg(test)]
    fn admission_slot_counts(&self) -> (usize, usize, usize) {
        let mut refreshed = 0;
        let mut hard_missing = 0;
        for inst in self.instances.values() {
            if inst.last_seen_frame == self.frame_counter {
                refreshed += 1;
            } else if inst.destroy_on_missing {
                // During sync, this also includes actors that haven't been
                // visited yet. Only pre-step counts prove real absence.
                hard_missing += 1;
            }
        }
        (self.instances.len(), refreshed, hard_missing)
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_instance_with(
        &mut self,
        id: u64,
        resource: u64,
        age_seconds: f32,
        stopped: bool,
        visible: bool,
        tint: Option<[u8; 3]>,
        scale_override: f32,
        cps: &[ControlPointSample],
        focus: bool,
        projectile: bool,
        load: impl FnOnce() -> Option<Arc<CompiledSystem>>,
    ) {
        self.sync_instance_replacing(
            id, resource, age_seconds, stopped, visible, tint, scale_override, cps, focus,
            projectile, None, load,
        );
    }

    /// The manager owns this explicitly linked phase, not its fallback particles.
    /// Keep the fallback unless a fresh manager instance actually syncs.
    pub(super) fn sync_claimed_native(
        &mut self,
        native: &NativeParticleInstance,
        sample: &Projectile,
        age_seconds: f32,
        focus: bool,
        load: impl FnOnce() -> Option<Arc<CompiledSystem>>,
    ) -> bool {
        if sample.appearance.particle != ProjectileParticle::Native(native.id)
            || native.id >> 60 != 0
            || native.released
            || native.stop_tick.is_some()
            || !native.visible
            || native.start_tick < sample.visible_since
            || self.instances.get(&native.id).is_some_and(|inst| inst.projectile_visible_since.is_some())
        {
            return false;
        }
        let fallback_id = Self::projectile_instance_id(sample);
        let fallback = (fallback_id != native.id
            && self.instances.get(&fallback_id).is_some_and(|inst| {
                inst.resource == native.resource
                    && inst.projectile_visible_since == Some(sample.visible_since)
            }))
        .then_some(fallback_id);
        let link = FlightHandoff {
            fallback_id,
            visible_since: sample.visible_since,
            start_tick: native.start_tick,
        };
        let active = |inst: &EffectInstance| {
            inst.visible && !inst.stopped && self.frame_counter.wrapping_sub(inst.last_seen_frame) <= 1
        };
        // At seek-in, an unpaired manager must not jump the queue. Renew only
        // an uninterrupted claim, and never through a conflicting fallback.
        let inherit = match self.instances.get(&fallback_id) {
            Some(inst) => fallback.is_some() && active(inst),
            None => self.instances.get(&native.id).is_some_and(|inst| {
                active(inst) && inst.resource == native.resource && inst.emission_handoff == Some(link)
            }),
        };
        #[cfg(test)]
        let before_slots = self.instances.len();
        self.sync_instance_replacing(
            native.id, native.resource, age_seconds, false, true, native.tint, 1.,
            &native.points, focus, false, fallback, load,
        );
        let accepted = self.instances.get(&native.id).is_some_and(|inst| {
            inst.last_seen_frame == self.frame_counter
                && inst.resource == native.resource
                && inst.visible
                && !inst.stopped
                && inst.projectile_visible_since.is_none()
        });
        if accepted && inherit {
            self.instances.get_mut(&native.id).unwrap().emission_handoff = Some(link);
        }
        #[cfg(test)]
        if let Some(trace) = self.emission_budget_trace.as_mut().filter(|t| t.target == native.id) {
            trace.native_claim = Some((
                accepted, fallback.is_some(), self.instances.contains_key(&fallback_id),
                before_slots, self.instances.len(),
            ));
        }
        accepted
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_instance_replacing(
        &mut self,
        id: u64,
        resource: u64,
        age_seconds: f32,
        stopped: bool,
        visible: bool,
        tint: Option<[u8; 3]>,
        scale_override: f32,
        cps: &[ControlPointSample],
        focus: bool,
        projectile: bool,
        replacement: Option<u64>,
        load: impl FnOnce() -> Option<Arc<CompiledSystem>>,
    ) {
        if let Some(inst) = self.instances.get_mut(&id)
            && inst.resource == resource
        {
            inst.apply_cps(cps);
            inst.visible = visible;
            inst.stopped = stopped;
            inst.scale_override = scale_override;
            if let Some([r, g, b]) = tint {
                inst.tint = Vec3::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            }
            inst.last_seen_frame = self.frame_counter;
            // A plain sync (including an ambiguous or released claim) ends ownership.
            inst.emission_handoff = None;
            if let Some(fallback) = replacement {
                self.remove_instance(fallback);
            }
            return;
        }
        // A stopped sample can outlive its graph. Don't prewarm it again once a
        // slot opens. Refresh before the capacity check, even while still full.
        if let Some((old_resource, seen)) = self.retired_stops.get_mut(&id) {
            if stopped && *old_resource == resource {
                *seen = self.frame_counter;
                return;
            }
            self.retired_stops.remove(&id);
        }
        let max_instances = if focus {
            MAX_ACTIVE_INSTANCES_FOCUS
        } else {
            MAX_ACTIVE_INSTANCES_GRID
        };
        let replace = if let Some(fallback) = replacement {
            fallback
        } else if self.instances.len() >= max_instances {
            if !projectile {
                return;
            }
            let Some(victim) = self.projectile_slot() else {
                return;
            };
            victim
        } else {
            id
        };
        let Some(root) = load() else {
            return;
        };
        if !root.has_visuals() {
            return;
        }
        // Refund an evicted slot or a same-ID resource change only after a valid load.
        if replace != id
            && let Some(victim) = self.instances.get(&replace)
            && victim.stopped
            && victim.last_seen_frame == self.frame_counter
            && !is_world_particle_system_id(replace)
        {
            self.retired_stops
                .insert(replace, (victim.resource, self.frame_counter));
        }
        self.remove_instance(replace);
        if replacement.is_some() && replace != id {
            self.remove_instance(id);
        }
        let mut inst = EffectInstance::new(id, resource, root, self.frame_counter);
        inst.apply_cps(cps);
        inst.visible = visible;
        inst.stopped = stopped;
        inst.scale_override = scale_override;
        if let Some([r, g, b]) = tint {
            inst.tint = Vec3::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        }
        // Prewarm newly spawned effects if they started slightly earlier (or on seek).
        let prewarm = age_seconds.clamp(0.0, 1.0);
        if prewarm > 0.02 {
            let total = self.sync_particles.get_or_insert_with(|| {
                self.instances.values().map(EffectInstance::particle_count).sum()
            });
            let free = Self::particle_limit(focus).saturating_sub(*total);
            let tentative = free.saturating_sub(self.model_birth_slots.len());
            if !self.deferred_prewarms.is_empty() || tentative.min(256) < free.min(256) {
                // A predicted flight is not an admitted one. Keep the original
                // prewarm clock and order until the real reservation is known.
                self.deferred_prewarms.push(DeferredPrewarm { id, resource, seconds: prewarm });
            } else {
                inst.prewarm(prewarm, free.min(256));
                *total += inst.particle_count();
            }
        }
        self.instances.insert(id, inst);
    }

    fn projectile_slot(&self) -> Option<u64> {
        // Managers and pickups have synced. World ambience and other flights may not have.
        self.instances
            .values()
            .filter(|inst| inst.projectile_visible_since.is_none())
            .filter_map(|inst| {
                // Immediate destruction precedes a spent soft stop, then ambience.
                // Hidden combat can resume even when its graph is currently empty.
                let missing = inst.last_seen_frame != self.frame_counter;
                let rank = if is_world_particle_system_id(inst.id) {
                    2
                } else if missing && inst.destroy_on_missing {
                    0
                } else if inst.visible
                    && (missing || inst.stopped)
                    && !inst.has_live_particles()
                    && !self.deferred_prewarms.iter().any(|entry| entry.id == inst.id)
                    && !inst.subsystems.iter().any(SubSystemState::can_emit_on_stop)
                {
                    1
                } else {
                    return None;
                };
                Some((rank, inst.id))
            })
            .min()
            .map(|(_, id)| id)
    }

    fn projectile_instance_id(sample: &Projectile) -> u64 {
        0x4000_0000_0000_0000u64
            | ((sample.entity_index as u32 as u64) << 32)
            | u64::from(sample.serial)
    }

    pub(crate) fn sync_projectile_instance(
        &mut self,
        sample: &Projectile,
        resource: u64,
        age_seconds: f32,
        cps: &[ControlPointSample],
        focus: bool,
        load: impl FnOnce() -> Option<Arc<CompiledSystem>>,
    ) {
        let id = Self::projectile_instance_id(sample);
        // The entity's serial is unchanged when it temporarily leaves the replay's
        // visibility set. Do not reconnect its new pose to the old lingering trail.
        self.retire_stale_projectile(id, resource, sample.visible_since);
        self.sync_instance_with(
            id,
            resource,
            age_seconds,
            false,
            true,
            None,
            sample.scale.unwrap_or(1.0),
            cps,
            focus,
            true,
            load,
        );
        if let Some(inst) = self.instances.get_mut(&id) {
            inst.bind_projectile(sample.entity_index, sample.visible_since);
        }
    }

    pub(super) fn visible_instances(&self) -> impl Iterator<Item = &EffectInstance> {
        self.sampled_projectiles
            .iter()
            .filter_map(|id| self.instances.get(id))
            .chain(
                self.instances
                    .values()
                    .filter(|inst| !inst.sampled_projectile(self.frame_counter)),
            )
            .filter(|inst| inst.visible)
    }

    pub(super) fn should_draw_models(&self, inst: &EffectInstance) -> bool {
        // A projected flight has no pose after its last sample. The rest of the
        // effect can still fade out. Even a paused rebuild starts a new frame.
        !inst.models_require_sample || inst.last_seen_frame == self.frame_counter
    }

    fn retire_stale_projectile(&mut self, id: u64, resource: u64, visible_since: i32) {
        if self.instances.get(&id).is_some_and(|inst| {
            inst.resource != resource || inst.projectile_visible_since != Some(visible_since)
        }) {
            self.remove_instance(id);
        }
    }

    pub(crate) fn set_destroy_on_missing(&mut self, id: u64, immediate: bool) {
        if let Some(inst) = self.instances.get_mut(&id) {
            inst.destroy_on_missing = immediate;
        }
    }

    fn retain_live_model_births(&mut self, dt: f32) {
        let frame = self.frame_counter;
        self.model_birth_slots.retain(|slot| self.instances.get(&slot.id).is_some_and(|inst| {
            dt > 0.0 && inst.sampled_projectile(frame) && inst.resource == slot.resource
                && inst.projectile_visible_since == Some(slot.visible_since)
                && inst.needs_model_birth(slot.subsystem)
        }));
    }

    fn finish_deferred_prewarms(&mut self, focus: bool, mut total: usize) -> usize {
        let cap = Self::particle_limit(focus);
        let frame = self.frame_counter;
        for entry in self.deferred_prewarms.drain(..) {
            let Some(inst) = self.instances.get_mut(&entry.id).filter(|inst| {
                inst.resource == entry.resource && inst.created_frame == frame
                    && inst.last_seen_frame == frame && !inst.has_live_particles()
            }) else { continue };
            let budget = cap.saturating_sub(total)
                .saturating_sub(self.model_birth_slots.len()).min(256);
            inst.prewarm(entry.seconds, budget);
            total += inst.particle_count();
            // The aged flight itself may just have created its model. Later
            // prewarms in the same queue must see that released allowance.
            self.model_birth_slots.retain(|slot| {
                slot.id != entry.id || inst.needs_model_birth(slot.subsystem)
            });
        }
        total
    }

    pub(crate) fn step_all(&mut self, dt: f32, focus: bool) {
        let frame = self.frame_counter;
        #[cfg(test)]
        if let Some(trace) = self.emission_budget_trace.as_mut()
            && let Some(((all, cap, _, _, retired), load, (_, accepted))) = trace.ordinary_sync
            && !retired && all >= cap && load == "not-requested" && !accepted
        {
            // Every producer has now synced. Do not count unvisited incumbents
            // as dead, and do not infer viability from counts after stepping.
            trace.capacity_incumbents.extend(self.instances.values().map(|inst| {
                let refreshed = inst.last_seen_frame == frame;
                CapacityIncumbent {
                    id: inst.id, resource: inst.resource, refreshed,
                    hard_missing: !refreshed && inst.destroy_on_missing,
                    projectile: inst.projectile_visible_since.is_some(), visible: inst.visible,
                    stopped: inst.stopped, particles: inst.particle_count(),
                    pending_endcap: inst.subsystems.iter().any(SubSystemState::can_emit_on_stop),
                    deferred_prewarm: self.deferred_prewarms.iter().any(|entry| entry.id == inst.id),
                }
            }));
            trace.capacity_incumbents.sort_unstable_by_key(|row| row.id);
        }
        let synced = self.sync_particles.take();
        // Share one priority order across emission, texture loading and model draws.
        self.sampled_projectiles.clear();
        self.emission_order.clear();
        let mut current_total = synced.unwrap_or_default();
        let mut retired_particles = 0;
        // Producers have all run. Before deferred prewarm/stepping, release
        // only particles already destined for immediate removal. Individual
        // producers cannot distinguish a missing instance from a later sample.
        self.instances.retain(|_, inst| {
            if dt > 0.0 && inst.last_seen_frame != frame && inst.destroy_on_missing {
                retired_particles += inst.particle_count();
                return false;
            }
            if inst.sampled_projectile(frame) {
                self.sampled_projectiles.push(inst.id);
            } else if dt > 0.0 && inst.inherited_emission_order(frame).is_some() {
                self.emission_order.push(inst.id);
            }
            if synced.is_none() {
                current_total += inst.particle_count();
            }
            true
        });
        if synced.is_some() {
            current_total -= retired_particles;
        }
        self.sampled_projectiles.sort_unstable();
        // Final admission now precedes any prewarm that predictions had limited.
        self.retain_live_model_births(dt);
        if !self.deferred_prewarms.is_empty() {
            current_total = self.finish_deferred_prewarms(focus, current_total);
            // An aged admitted flight may already have emitted its model here.
            self.retain_live_model_births(dt);
        }
        let opening = Self::particle_limit(focus).saturating_sub(current_total);
        self.model_birth_slots.sort_unstable_by_key(|slot| slot.id);
        self.model_birth_slots.truncate(opening);
        let mut budget = opening - self.model_birth_slots.len();
        #[cfg(test)]
        let pre_step_slots = self.emission_budget_trace.as_ref().map(|_| self.admission_slot_counts());
        #[cfg(test)]
        if let Some(trace) = self.emission_budget_trace.as_mut() {
            trace.pre_step_slots = pre_step_slots;
            trace.dt = dt;
            trace.cached_pre_step = synced.map(|_| current_total);
            trace.exact_pre_step = self.instances.values().map(EffectInstance::particle_count).sum();
            trace.missing_immediate = retired_particles + self.instances.values()
                .filter(|inst| inst.last_seen_frame != frame && inst.destroy_on_missing)
                .map(EffectInstance::particle_count)
                .sum::<usize>();
            trace.opening = opening;
            trace.reserved = self.model_birth_slots.len();
        }

        if dt > 0.0 {
            // Merge only for simulation. A manager keeps its predecessor's
            // queue key, never its smaller native ID. Existing model birth
            // reservations and the original draw/texture order are untouched.
            let order = if self.emission_order.is_empty() {
                &self.sampled_projectiles
            } else {
                self.emission_order.extend_from_slice(&self.sampled_projectiles);
                let instances = &self.instances;
                self.emission_order.sort_unstable_by_key(|&id| {
                    (instances[&id].inherited_emission_order(frame).unwrap_or(id), id)
                });
                &self.emission_order
            };
            for id in order {
                let reserved = self.model_birth_slots.binary_search_by_key(id, |slot| slot.id)
                    .ok().map(|index| self.model_birth_slots[index].subsystem);
                let inst = self.instances.get_mut(id).unwrap();
                #[cfg(test)]
                let old_budget = budget;
                #[cfg(test)]
                if self.emission_budget_trace.as_ref().is_some_and(|trace| trace.target == *id) {
                    inst.budget_subsystems = Some(Vec::new());
                }
                inst.step_frame(dt, frame, &mut budget, reserved);
                #[cfg(test)]
                if let Some(trace) = self.emission_budget_trace.as_mut() {
                    trace.flights.push((*id, old_budget, budget));
                    if let Some(steps) = inst.budget_subsystems.take() {
                        trace.target_subsystems = steps;
                    }
                }
            }
            #[cfg(test)]
            let mut ordinary_idx = 0usize;
            for inst in self.instances.values_mut() {
                if inst.sampled_projectile(frame) || inst.inherited_emission_order(frame).is_some() {
                    continue;
                }
                if inst.last_seen_frame != frame {
                    inst.sampled_cps = 0;
                    inst.current_cps = 0;
                    inst.stopped = true;
                }
                #[cfg(test)]
                let old_budget = budget;
                #[cfg(test)]
                if self.emission_budget_trace.as_ref().is_some_and(|trace| trace.target == inst.id) {
                    inst.budget_subsystems = Some(Vec::new());
                }
                inst.step_frame(dt, frame, &mut budget, None);
                #[cfg(test)]
                if let Some(trace) = self.emission_budget_trace.as_mut() {
                    if let Some(steps) = inst.budget_subsystems.take() {
                        trace.ordinary_step = Some((ordinary_idx, old_budget, budget));
                        trace.target_subsystems = steps;
                    }
                    ordinary_idx += 1;
                }
            }
        }

        self.model_birth_slots.clear();
        self.instances.retain(|_, inst| {
            if inst.last_seen_frame == frame {
                return true;
            }
            // A same-clock relatch still carries authoritative membership.
            // Retire missing immediate instances without advancing soft tails,
            // and invalidate old external pins even while playback is paused.
            inst.sampled_cps = 0;
            inst.current_cps = 0;
            !inst.destroy_on_missing && inst.has_live_particles()
        });
    }
}

fn random_unit_vec(rng: &mut Rng) -> Vec3 {
    let z = rng.range(-1.0, 1.0);
    let theta = rng.range(0.0, std::f32::consts::TAU);
    let r = (1.0 - z * z).max(0.0).sqrt();
    Vec3::new(r * theta.cos(), r * theta.sin(), z)
}

#[inline]
fn hash_u32_f32(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Smooth divergence-free pseudo-curl noise for `C_OP_CurlNoiseForce`.
fn pseudo_curl_noise(p: Vec3) -> Vec3 {
    let sx = (p.y * 1.37 + p.z * 0.73).sin() * (p.z * 1.13 - p.x * 0.61).cos();
    let sy = (p.z * 1.29 + p.x * 0.83).sin() * (p.x * 1.07 - p.y * 0.71).cos();
    let sz = (p.x * 1.41 + p.y * 0.67).sin() * (p.y * 1.19 - p.z * 0.59).cos();
    Vec3::new(sx, sy, sz)
}

/// Smooth deterministic vector noise in `[0, 1]^3` for `C_OP_VectorNoise`.
fn pseudo_vec_noise(p: Vec3) -> Vec3 {
    let nx = 0.5 + 0.5 * (p.x * 1.17 + p.y * 0.73 + p.z * 0.41).sin();
    let ny = 0.5 + 0.5 * (p.y * 1.31 + p.z * 0.61 - p.x * 0.53).sin();
    let nz = 0.5 + 0.5 * (p.z * 1.23 - p.x * 0.79 + p.y * 0.47).sin();
    Vec3::new(nx, ny, nz)
}

pub(crate) fn rgb_to_hsv(c: Vec3) -> (f32, f32, f32) {
    let r = c.x.clamp(0.0, 1.0);
    let g = c.y.clamp(0.0, 1.0);
    let b = c.z.clamp(0.0, 1.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-6 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if max > 1e-6 { d / max } else { 0.0 };
    (h, s, max)
}

pub(crate) fn apply_hsv_shift(c: Vec3, shift: Vec3) -> Vec3 {
    if shift.length_squared() < 1e-6 {
        return c;
    }
    let (h, s, v) = rgb_to_hsv(c);
    let nh = (h + shift.x).rem_euclid(360.0);
    let ns = (s + shift.y).clamp(0.0, 1.0);
    let nv = (v + shift.z).clamp(0.0, 1.0);
    let chroma = nv * ns;
    let x = chroma * (1.0 - ((nh / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = nv - chroma;
    let (r1, g1, b1) = if nh < 60.0 {
        (chroma, x, 0.0)
    } else if nh < 120.0 {
        (x, chroma, 0.0)
    } else if nh < 180.0 {
        (0.0, chroma, x)
    } else if nh < 240.0 {
        (0.0, x, chroma)
    } else if nh < 300.0 {
        (x, 0.0, chroma)
    } else {
        (chroma, 0.0, x)
    };
    Vec3::new(r1 + m, g1 + m, b1 + m)
}


#[cfg(test)]
mod timing_tests {
    use super::*;
    use crate::particles::{
        archive::{EmitterEntry, OpEntry, RendererDef, model_bootstrap_leaf},
        expr::{FloatExpr, VecExpr},
    };

    #[test]
    fn replay_clock_does_not_lose_time_at_grid_cadence() {
        for hz in [10, 15, 30, 60, 64] {
            let mut sim = ParticleSimWorld::default();
            let start = 1_755.125;
            sim.begin_frame(start);
            let elapsed: f32 = (1..=hz)
                .map(|tick| sim.begin_frame(start + f64::from(tick) / f64::from(hz)))
                .sum();
            assert!((elapsed - 1.0).abs() < 1e-5, "{hz} Hz advanced {elapsed}s");
            assert_eq!(sim.begin_frame(start + 1.0), 0.0);
            assert_eq!(sim.begin_frame(start + 1.5), MAX_REPLAY_FRAME_SECS);
            assert_eq!(sim.begin_frame(start + 6.0), 1.0 / 60.0);
            assert_eq!(sim.begin_frame(start), 1.0 / 60.0);
        }
    }

    fn burst_model_system() -> Arc<CompiledSystem> {
        let burst = |start_time| EmitterEntry {
            emitter: EmitterDef::Instantaneous {
                count: FloatExpr::literal(2.0),
                start_time: FloatExpr::literal(start_time),
            },
            endcap: EndCapState::Always,
            strength: None,
        };
        Arc::new(CompiledSystem {
            path: "test".into(),
            max_particles: 16,
            constant_color: Vec3::ONE,
            constant_normal: Vec3::Z,
            constant_radius: 1.0,
            constant_alpha: 1.0,
            constant_lifespan: 4.0,
            constant_rotation_deg: 0.0,
            constant_rot_speed_deg: 0.0,
            constant_sequence: 0,
            constant_second_sequence: 0,
            screen_space: false,
            has_ropes: false,
            drives_control_points: false,
            authored_immediate_single_birth: false,
            group: 0,
            per_child: Vec::new(),
            pre_emission: vec![PreEmissionDef::RemapSpeedtoCP {
                in_cp: 0,
                out_cp: 1,
                field: 0,
                in_min: 0.0,
                in_max: 200.0,
                out_min: 0.0,
                out_max: 200.0,
            }],
            emitters: vec![burst(0.0), burst(0.075)],
            initializers: Vec::new(),
            operators: Vec::new(),
            forces: Vec::new(),
            distances: Vec::new(),
            rope: None,
            renderers: vec![RendererDef::Models {
                models: vec!["test".into()],
                scale_multiplier: FloatExpr::literal(1.0),
                component_scale: VecExpr::Literal(Vec3::ONE),
                ignore_radius: false,
                color_blend: Vec3::ONE,
                alpha_scale: FloatExpr::literal(1.0),
                override_material: None,
                alpha_test_field: None,
            }],
            children: Vec::new(),
        })
    }

    #[test]
    fn random_second_sequence_is_independent_bounded_and_repeatable() {
        let run = |seed, min, max| {
            let mut def = burst_model_system();
            let sys = Arc::make_mut(&mut def);
            sys.constant_sequence = 11;
            sys.initializers.push(InitDef::RandomSequence { min, max, second: true });
            let mut effect = EffectInstance::new(seed, 77, def, 0);
            effect.step_instance(1.0 / 64.0, &mut 32);
            let p = &mut effect.subsystems[0].particles[0];
            assert_eq!(p.sequence, 11);
            let v = p.second_sequence;
            assert_eq!(p.eval_ctx(0., &effect.cp_positions, &effect.cp_speeds).particle_attr(13), v as f32);
            p.set_scalar(13, 2., SetMethod::ScaleInitial, false, 0.);
            p.set_scalar(13, 2., SetMethod::ScaleInitial, false, 0.);
            assert_eq!((p.sequence, p.second_sequence), (11, 2 * v));
            v
        };
        let sequence = || (1..=64).map(|id| run(id, 3, 5)).collect::<Vec<_>>();
        let first = sequence();
        assert_eq!(first, sequence());
        assert_eq!(first.iter().min(), Some(&3));
        assert_eq!(first.iter().max(), Some(&5));
        assert_eq!(run(77, 0, 0), 0);
        assert_eq!(run(77, 4, 1), 4);
    }

    #[test]
    fn point_at_cp_uses_authored_axes_and_endcap_at_the_same_step() {
        let mut def = burst_model_system();
        Arc::make_mut(&mut def).pre_emission = vec![PreEmissionDef::PointAtCp {
            input: 5, output: 3, amount: FloatExpr::literal(0.5), planar: true,
            avoid_pole: false, away: true, endcap: EndCapState::EndCapOff,
        }];
        let mut effect = EffectInstance::new(1, 2, def, 0);
        effect.cp_positions[5] = Vec3::new(0., -3., 20.);
        effect.step_instance(1.0 / 64., &mut 32);
        assert!(effect.cp_forwards[3].distance((Vec3::X + Vec3::Y).normalize()) < 1e-5);
        assert_eq!(effect.cp_forwards[0], Vec3::X);
        let before = effect.cp_forwards[3];
        effect.stopped = true;
        effect.step_instance(1.0 / 64., &mut 32);
        assert_eq!(effect.cp_forwards[3], before);
        for avoid in [false, true] {
            for target in [Vec3::X, -Vec3::X, Vec3::Y, Vec3::Z, -Vec3::Z, Vec3::ZERO] {
                let basis = point_at_basis(target, avoid);
                assert!(basis.is_finite() && basis.is_normalized());
                assert!((basis * Vec3::X).distance(target.try_normalize().unwrap_or(Vec3::Z)) < 1e-5);
            }
        }
    }

    // Exact f32 words from the two saved headshot CP fallback pairs:
    // index 82533 t111959 and index 82542 t111966. Different lifetimes;
    // feeding the second to the first below is explicitly a synthetic motion check.
    const HEADSHOT_CP0: [u32; 3] = [0xc3e46960, 0xc5dadeb6, 0x444ced4b];
    const HEADSHOT_CP1: [u32; 3] = [0xc34ca800, 0xc5d97800, 0x4454c200];
    const HEADSHOT_CP2: [u32; 3] = [0xc3668800, 0xc5d92500, 0x4454c200];
    #[test]
    fn saved_headshot_pairs_reach_child_before_birth_and_rewind() {
        use crate::particles::archive::ChildSystemDef;
        let mut leaf = burst_model_system();
        let sys = Arc::make_mut(&mut leaf);
        // Saved authored class used omitted/default CP1 -> CP0, full,
        // spatial/forward interpolation. Synthetic normal consumer isolates order.
        sys.pre_emission = vec![PreEmissionDef::PointAtCp {
            input: 1, output: 0, amount: FloatExpr::literal(1.), planar: false,
            avoid_pole: false, away: false, endcap: EndCapState::Always,
        }];
        sys.initializers = vec![InitDef::NormalAlignToCp { cp: 0 }];
        let mut root = burst_model_system();
        let r = Arc::make_mut(&mut root);
        r.pre_emission.clear();
        r.renderers.clear();
        r.emitters.clear();
        r.children = vec![ChildSystemDef {
            system: leaf, delay: 0., end_cap: false, authored_immediate_edge: true,
        }];
        let a = HEADSHOT_CP0.map(f32::from_bits);
        let b = HEADSHOT_CP1.map(f32::from_bits);
        let c = HEADSHOT_CP2.map(f32::from_bits);
        let expected = [Vec3::new(0.97727487, 0.17377333, 0.12139462), Vec3::new(0.96283306, 0.23492540, 0.13327624)];
        let sample = |index, position| ControlPointSample {
            binding_current: false, // wire fallback, not today's proven animated socket
            index, position, orientation: [0., 0., 0., 1.],
        };
        let mut sim = ParticleSimWorld::default();
        let apply = |sim: &mut ParticleSimWorld, id, clock, target| {
            let dt = sim.begin_frame(clock);
            let cps = [sample(0, a), sample(1, target)];
            sim.sync_instance_with(id, 17, 0., false, true, None, 1., &cps, false, false,
                || Some(root.clone()));
            sim.step_all(dt, false);
        };
        let normals = |sim: &ParticleSimWorld, id| -> Vec<Vec3> {
            let inst = &sim.instances[&id];
            assert_eq!(inst.subsystems.len(), 1);
            inst.subsystems[0].particles.iter().map(|p| p.normal).collect()
        };
        apply(&mut sim, 82533, 1. / 64., b);
        let first = normals(&sim, 82533);
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|n| n.distance(expected[0]) < 1e-5));
        assert!(sim.instances[&82533].cp_forwards[0].distance(expected[0]) < 1e-5);

        // A genuine transition in the operator inputs must update the next
        // burst without retroactively rotating the earlier initializer output.
        apply(&mut sim, 82533, 5. / 64., c);
        let moved = normals(&sim, 82533);
        assert_eq!(moved.len(), 4);
        assert_eq!(&moved[..2], first.as_slice());
        assert!(moved[2..].iter().all(|n| n.distance(expected[1]) < 1e-5));
        let between = expected[0].dot(expected[1]).clamp(-1.,1.).acos().to_degrees();
        assert!((between - 3.66456).abs() < 0.002);

        // Rewind drops the synthetic continuity; the second original can
        // be admitted afresh at its own exact fallback basis.
        apply(&mut sim, 82542, 4. / 64., c);
        assert!(!sim.instances.contains_key(&82533));
        let after_rewind = normals(&sim, 82542);
        assert_eq!(after_rewind.len(), 2);
        assert!(after_rewind.iter().all(|n| n.distance(expected[1]) < 1e-5));

        sim.reset_discontinuity();
        apply(&mut sim, 82681, 4. / 64., a);
        let coincident = normals(&sim, 82681);
        assert_eq!(coincident.len(), 2);
        // This is the viewer's bounded zero basis, not a purported engine choice.
        assert!(coincident.iter().all(|n| n.is_finite() && n.distance(Vec3::Z) < 1e-5));
    }

    #[test]
    fn distance_shell_uses_bounds_and_rotated_offsets_without_corrupting_history() {
        use crate::particles::archive::DistanceConstraint;
        let mut rng = Rng::new(5);
        let axis = |x| Vec3::X * x;
        let mut shell = |x, min, max| distance_shell(axis(x), Vec3::ZERO, min, max, &mut rng);
        assert_eq!(shell(5., 3., 8.), axis(5.));
        assert_eq!(shell(1., 3., 8.), axis(3.));
        assert_eq!(shell(1., -3., 8.), axis(8.));
        assert_eq!(shell(9., 3., 8.), axis(8.));
        assert_eq!(shell(9., 3., -1.), axis(9.));
        assert!((shell(0., 3., 8.).length() - 3.0).abs() < 1e-5);
        let mut def = burst_model_system();
        Arc::make_mut(&mut def).distances.push(DistanceConstraint {
            cp: 2, global: false, center: VecExpr::Literal(Vec3::X * 4.),
            min: FloatExpr::literal(0.), max: FloatExpr::literal(2.),
            endcap: EndCapState::EndCapOn, strength: None,
        });
        let mut effect = EffectInstance::new(1, 77, def, 1);
        effect.cp_positions[2] = Vec3::Y * 4.;
        effect.cp_rotations[2] = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        effect.step_instance(1./64., &mut 32);
        assert_eq!(effect.subsystems[0].particles[0].pos, Vec3::ZERO);
        effect.stopped = true;
        effect.step_instance(1./64., &mut 32);
        let p = &effect.subsystems[0].particles[0];
        assert_eq!(p.prev_pos, Vec3::ZERO);
        assert!(p.pos.distance(Vec3::Y * 6.) < 1e-5);
    }

    #[test]
    fn parry_symbol_lifetime_keeps_authored_radius_through_soft_stop() {
        use crate::particles::{
            archive::DistanceConstraint,
            expr::{FloatMap, FloatSource, SplinePoint},
        };

        // Authored melee_parry_symbol snapshot (SHA-256 9076dde1…11ad).
        // CP1.X=0.75 from the retained melee-parry input; no animated pose assumed.
        // Exact radius/age knots only: native spline tangents are not tested here.
        const DT: f32 = 1. / 64.;
        const LIFE: f32 = 0.75;
        const KNOTS: [(f32, f32); 4] = [
            (0., 0.5), (0.139_924_44, 0.908_04), (0.290_025_17, 1.), (1., 1.),
        ];
        let literal = FloatExpr::literal;
        let mut recipe = burst_model_system();
        let sys = Arc::make_mut(&mut recipe);
        sys.pre_emission.clear();
        sys.emitters.truncate(1);
        sys.emitters[0].emitter = EmitterDef::Instantaneous {
            count: literal(4.), start_time: literal(0.),
        };
        sys.initializers = vec![
            InitDef::RingWave {
                cp: 0, initial_radius: literal(25.), thickness: literal(0.),
                particles_per_orbit: literal(4.), even_distribution: true,
                initial_speed_min: literal(15.), initial_speed_max: literal(15.),
                yaw: literal(0.), pitch: literal(0.), roll: literal(0.),
            },
            InitDef::InitFloat { field: 3, expr: literal(10.), set_method: SetMethod::Set },
            InitDef::PositionOffset {
                cp: 0, offset_min: VecExpr::Literal(Vec3::Z * 50.),
                offset_max: VecExpr::Literal(Vec3::Z * 50.), local_coords: false,
            },
            InitDef::InitFloat {
                field: 1,
                expr: FloatExpr {
                    source: FloatSource::ControlPointComponent { cp: 1, component: 0 },
                    map: FloatMap::Mult(1.),
                },
                set_method: SetMethod::Set,
            },
            InitDef::InitFloat {
                field: 1, expr: literal(1.), set_method: SetMethod::ScaleInitial,
            },
        ];
        let op = |op| OpEntry { op, endcap: EndCapState::Always, strength: None };
        sys.operators = vec![
            op(OpDef::Decay),
            op(OpDef::BasicMovement { gravity: VecExpr::Literal(Vec3::ZERO), drag: literal(0.1) }),
            op(OpDef::SetFloat {
                field: 3,
                expr: FloatExpr {
                    source: FloatSource::ParticleAgeNormalized,
                    map: FloatMap::Curve(KNOTS.map(|(x, y)| SplinePoint { x, y }).into()),
                },
                set_method: SetMethod::ScaleInitial,
            }),
        ];
        let no_shell = recipe.clone();
        Arc::make_mut(&mut recipe).distances = vec![DistanceConstraint {
            cp: 0, global: false, center: VecExpr::Literal(Vec3::Z * 40.),
            min: literal(0.), max: literal(100.), // pinned C_OP_ConstrainDistance default
            endcap: EndCapState::Always, strength: None,
        }];
        let origin = Vec3::new(40., 10., 50.);
        let center = origin + Vec3::Z * 40.;
        let build = |recipe| {
            let mut effect = EffectInstance::new(13, 7, recipe, 0);
            effect.cp_positions[0] = origin;
            effect.cp_positions[1] = Vec3::X * LIFE;
            effect.step_instance(DT, &mut 32);
            assert_eq!(effect.subsystems[0].emitted_total, 4);
            for p in &effect.subsystems[0].particles {
                assert_eq!((p.initial_radius, p.lifetime), (10., LIFE));
                assert!((5. ..9.0804).contains(&p.radius));
                // Real early ring is well inside 100, so this alone could not prove the shell.
                assert!((25. ..30.).contains(&p.pos.distance(center)));
            }
            effect
        };
        let mut constrained = build(recipe);
        let mut control = build(no_shell);

        for (knot, axis, stopped) in [(1, Vec3::X, false), (2, Vec3::Y, true)] {
            let (age_norm, expected_scale) = KNOTS[knot];
            let outside = center + axis * 120.;
            for (effect, expected_position) in [
                (&mut constrained, center + axis * 100.), (&mut control, outside),
            ] {
                effect.stopped = stopped;
                let particle = &mut effect.subsystems[0].particles[0];
                // An explicit outlier makes a missing constraint detectable; not replay motion.
                particle.pos = outside;
                particle.vel = Vec3::ZERO;
                particle.age = LIFE * age_norm - DT;
                effect.step_instance(DT, &mut 32);
                let sub = &effect.subsystems[0];
                assert_eq!((sub.emitted_total, sub.particles.len()), (4, 4));
                let particle = &sub.particles[0];
                assert_eq!(particle.prev_pos, outside);
                assert!(particle.pos.distance(expected_position) < 1e-4);
                assert!((particle.radius - 10. * expected_scale).abs() < 1e-4);
            }
        }
        for effect in [&mut constrained, &mut control] {
            for _ in 0..64 {
                effect.step_instance(DT, &mut 32);
            }
            assert!(effect.subsystems[0].particles.is_empty());
            assert_eq!(effect.subsystems[0].emitted_total, 4);
        }
    }

    #[test]
    fn per_child_routes_use_direct_groups_independent_edges_and_delays() {
        use crate::particles::archive::{ChildSystemDef, PerChildPoint};
        let mut parent = burst_model_system();
        let root = Arc::make_mut(&mut parent);
        root.emitters.truncate(1);
        root.pre_emission.clear();
        root.drives_control_points = true;
        root.initializers.push(InitDef::CreateSequentialPath {
            start_cp: 0, end_cp: 1, num_to_create: FloatExpr::literal(2.0), bulge: 0.,
        });
        root.per_child.push(PerChildPoint {
            group: 7, cp: 3, count: Some(2), first: FloatExpr::literal(0.),
            increment: FloatExpr::literal(1.), velocity: false, orientation: 21,
            endcap: EndCapState::Always, strength: None,
        });
        let mut child = burst_model_system();
        let def = Arc::make_mut(&mut child);
        def.group = 7;
        def.pre_emission = vec![PreEmissionDef::SetSingleControlPointPosition {
            cp: 0, pos: VecExpr::Literal(Vec3::X), transform_cp: Some(3),
            set_once: false, scope_repeated: true, endcap: EndCapState::Always,
        }];
        let mut unrelated = burst_model_system();
        Arc::make_mut(&mut unrelated).pre_emission.clear();
        for (system, delay) in [(child.clone(), 0.), (unrelated, 0.), (child, 0.04)] {
            root.children.push(ChildSystemDef { system, delay, end_cap: false, authored_immediate_edge: false });
        }
        let mut effect = EffectInstance::new(4, 90, parent, 1);
        effect.cp_positions[0] = Vec3::new(1., 2., 3.);
        effect.cp_positions[1] = Vec3::new(14., 15., 16.);
        effect.cp_positions[3] = Vec3::splat(900.);
        let original = effect.cp_positions;
        for _ in 0..2 {
            effect.step_instance(1./64., &mut 32);
            assert!(effect.subsystems[3].particles.is_empty());
        }
        effect.step_instance(1./64., &mut 32);
        assert_eq!(effect.child_routes.len(), 2);
        for (i, slot) in [(1, 0), (3, 1)] {
            let expected = original[slot] + Vec3::Z;
            assert!(effect.subsystems[i].particles[0].pos.distance(expected) < 1e-4);
        }
        assert_eq!(effect.cp_positions[3], original[3]);
        assert_eq!(effect.cp_positions[0], original[0]);
    }

    #[test]
    fn sprint_velocity_writer_rotates_only_each_childs_new_births() {
        use crate::particles::archive::PerChildPoint;
        const DT: f32 = 1. / 64.;
        let mut leaf = burst_model_system();
        let sys = Arc::make_mut(&mut leaf);
        sys.pre_emission = vec![child_origin(3)];
        sys.initializers = vec![InitDef::NormalAlignToCp { cp: 3 }];
        sys.emitters = [2. * DT, 4. * DT].into_iter().map(|t| EmitterEntry {
            emitter: EmitterDef::Instantaneous {
                count: FloatExpr::literal(1.), start_time: FloatExpr::literal(t),
            },
            endcap: EndCapState::Always, strength: None,
        }).collect();

        let mut root = burst_model_system();
        let sys = Arc::make_mut(&mut root);
        sys.emitters.truncate(1);
        sys.pre_emission.clear();
        sys.drives_control_points = true;
        sys.operators.push(OpEntry {
            op: OpDef::BasicMovement { gravity: VecExpr::Literal(Vec3::ZERO), drag: FloatExpr::literal(0.) },
            endcap: EndCapState::Always, strength: None,
        });
        // Exact position/velocity writer flags from archived Sprint. The
        // synthetic graph has two live parents, so only two repeated siblings
        // are assigned even with the authored four-control limit.
        sys.per_child.push(PerChildPoint {
            group: 0, cp: 3, count: Some(4), first: FloatExpr::literal(0.),
            increment: FloatExpr::literal(1.), velocity: true, orientation: 19,
            endcap: EndCapState::Always, strength: None,
        });
        let mut delayed = group_test_edge(leaf.clone(), false);
        delayed.delay = 3. * DT;
        delayed.authored_immediate_edge = false;
        sys.children = vec![group_test_edge(leaf, false), delayed];

        let mut effect = EffectInstance::new(1, 17, root, 1);
        let root_cp = Vec3::splat(900.);
        effect.cp_positions[3] = root_cp;
        effect.cp_rotations[3] = Quat::from_rotation_z(std::f32::consts::PI);
        let basis = |effect: &EffectInstance, route: usize| {
            effect.child_routes[route].current.and_then(|sample| sample.1).map(|q| q * Vec3::X)
        };
        let face = |effect: &EffectInstance, route, expected| {
            assert!(basis(effect, route).is_some_and(|axis| axis.distance(expected) < 1e-5));
        };

        effect.step_instance(DT, &mut 32);
        assert!(effect.child_routes.iter().all(|route| route.current.is_some()));
        assert!(basis(&effect, 0).is_none() && basis(&effect, 1).is_none(),
            "a zero first displacement cannot fabricate a child rotation");
        assert!(effect.subsystems[1].particles.is_empty() && effect.subsystems[2].particles.is_empty());

        effect.subsystems[0].particles[0].vel = Vec3::X * 64.;
        effect.subsystems[0].particles[1].vel = Vec3::Y * 128.;
        effect.step_instance(DT, &mut 32);
        face(&effect, 0, Vec3::X);
        face(&effect, 1, Vec3::Y);
        let first = &effect.subsystems[1].particles[0];
        let first_normal = first.normal;
        assert!(first_normal.distance(Vec3::X) < 1e-5);
        assert_eq!(first.pos, effect.subsystems[0].particles[0].pos);
        assert!(effect.subsystems[2].particles.is_empty());

        effect.subsystems[0].particles[0].vel = Vec3::Z * 64.;
        effect.step_instance(DT, &mut 32);
        face(&effect, 0, Vec3::Z);
        face(&effect, 1, Vec3::Y);
        assert_eq!(effect.subsystems[1].particles.len(), 1);
        assert!(effect.subsystems[2].particles.is_empty());

        effect.subsystems[0].particles[1].vel = Vec3::ZERO;
        effect.step_instance(DT, &mut 32);
        assert_eq!(effect.subsystems[0].particles[1].pos, effect.subsystems[0].particles[1].prev_pos);
        face(&effect, 1, Vec3::Y); // zero holds that sibling's own proven rotation
        let live = &effect.subsystems[1].particles;
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].normal, first_normal);
        assert!(live[1].normal.distance(Vec3::Z) < 1e-5);
        assert!(effect.subsystems[2].particles.is_empty());

        effect.step_instance(DT, &mut 32);
        let delayed_birth = &effect.subsystems[2].particles;
        assert_eq!(delayed_birth.len(), 1);
        assert_eq!(delayed_birth[0].pos, effect.subsystems[0].particles[1].pos);
        assert!(delayed_birth[0].normal.distance(Vec3::Y) < 1e-5);
        assert_eq!(effect.cp_positions[3], root_cp);
        assert!(effect.cp_forwards[3].distance(Vec3::NEG_X) < 1e-5);
    }

    fn child_origin(input: u8) -> PreEmissionDef {
        PreEmissionDef::SetSingleControlPointPosition {
            cp: 0, pos: VecExpr::Literal(Vec3::ZERO), transform_cp: Some(input),
            set_once: false, scope_repeated: true, endcap: EndCapState::Always,
        }
    }

    fn group_writer(first_cp: u8, num_cps: u8, group: i32, endcap: EndCapState) -> OpEntry {
        OpEntry {
            op: OpDef::SetChildControlPoints {
                first_cp, num_cps, set_orientation: false, scoped_group: Some(group),
            },
            endcap, strength: None,
        }
    }

    fn group_test_edge(system: Arc<CompiledSystem>, end_cap: bool) -> super::super::archive::ChildSystemDef {
        super::super::archive::ChildSystemDef { system, delay: 0., end_cap, authored_immediate_edge: !end_cap }
    }

    #[test]
    fn nested_position_child_group_reaches_matching_pre_emission_before_spawn() {
        use crate::particles::archive::PerChildPoint;
        let mut matched = burst_model_system();
        let leaf = Arc::make_mut(&mut matched);
        leaf.emitters.truncate(1);
        leaf.pre_emission = vec![child_origin(9)];
        let mut unmatched = matched.clone();
        let other = Arc::make_mut(&mut unmatched);
        other.group = 8;
        // The parent rule may not bypass this nonmatching immediate edge,
        // even though its descendant's own group would match.
        other.children.push(group_test_edge(matched.clone(), false));
        let mut branch = burst_model_system();
        let def = Arc::make_mut(&mut branch);
        def.emitters.truncate(1);
        def.group = 7;
        def.drives_control_points = true;
        def.pre_emission = vec![child_origin(3)];
        def.operators.push(group_writer(9, 1, 0, EndCapState::EndCapOff));
        def.children = vec![group_test_edge(matched, false), group_test_edge(unmatched, false)];
        let mut root = burst_model_system();
        let def = Arc::make_mut(&mut root);
        def.emitters.truncate(1);
        def.pre_emission.clear();
        def.drives_control_points = true;
        def.initializers.push(InitDef::CreateSequentialPath {
            start_cp: 0, end_cp: 1, num_to_create: FloatExpr::literal(2.), bulge: 0.,
        });
        def.per_child.push(PerChildPoint {
            group: 7, cp: 3, count: Some(2), first: FloatExpr::literal(0.),
            increment: FloatExpr::literal(1.), velocity: false, orientation: 21,
            endcap: EndCapState::Always, strength: None,
        });
        def.children = vec![group_test_edge(branch.clone(), false), group_test_edge(branch, false)];
        let one = Vec3::new(10., 4., 7.);
        let two = Vec3::new(30., 8., 14.);
        let untouched = Vec3::new(111., 222., 333.);
        for scoped in [false, true] {
            let mut effect = EffectInstance::new_with_child_scopes(410, 871, root.clone(), 1, scoped);
            effect.cp_positions[0] = one;
            effect.cp_positions[1] = two;
            effect.cp_positions[9] = untouched;
            effect.step_instance(1. / 64., &mut 32);
            assert_eq!(effect.subsystems.len(), 9);
            let pos = |i: usize| effect.subsystems[i].particles[0].pos;
            assert_eq!([pos(1),pos(5)],[one,two]);
            assert_eq!([pos(3),pos(4),pos(7),pos(8)],[untouched; 4]);
            assert_eq!(effect.cp_positions[9], untouched);
            assert_eq!([pos(2),pos(6)], if scoped { [one,two] } else { [untouched,untouched] });
        }
    }

    #[test]
    fn position_child_group_does_not_change_legacy_parent_or_endcap_timing() {
        let mut child = burst_model_system();
        let leaf = Arc::make_mut(&mut child);
        leaf.group = 3;
        leaf.emitters.truncate(1);
        leaf.pre_emission = vec![child_origin(9)];
        let mut root = burst_model_system();
        let p = Arc::make_mut(&mut root);
        p.emitters.truncate(1);
        p.pre_emission.clear();
        p.drives_control_points = true;
        p.operators.push(group_writer(9, 1, 3, EndCapState::EndCapOn));
        p.operators.push(OpEntry {
            op: OpDef::SetControlPointsToParticle { first_cp: 11, num_cps: 1, set_orientation: false },
            endcap: EndCapState::Always, strength: None,
        });
        p.children = vec![group_test_edge(child, true)];
        let source = Vec3::new(2., 4., 8.);
        let untouched = Vec3::new(9., 7., 3.);
        let mut effect = EffectInstance::new_with_child_scopes(421, 872, root, 1, true);
        effect.cp_positions[0] = source;
        effect.cp_positions[9] = untouched;
        effect.step_instance(1. / 64., &mut 32);
        assert!(effect.subsystems[1].particles.is_empty());
        assert_eq!(effect.child_routes.len(), 1, "parent writer must not create a child route");
        assert!(effect.child_routes[0].current.is_none(), "endcap-only writer has not run yet");
        assert_eq!(effect.cp_positions[11], source, "old approximation remains in the legacy class");
        effect.stopped = true;
        effect.step_instance(1. / 64., &mut 32);
        assert_eq!(effect.subsystems[1].particles[0].pos, source);
        assert_eq!(effect.cp_positions[9], untouched, "endcap write is not global");
    }

    #[test]
    fn stateful_local_pre_emission_never_uses_transient_child_cp_scope() {
        let mut leaf = burst_model_system();
        Arc::make_mut(&mut leaf).pre_emission = vec![child_origin(9)];
        let mut root = burst_model_system();
        let sys = Arc::make_mut(&mut root);
        sys.pre_emission.clear();
        sys.drives_control_points = true;
        sys.operators.push(group_writer(9, 1, 0, EndCapState::Always));
        sys.children = vec![group_test_edge(leaf, false)];
        assert_eq!(root_scope_renderer_is_safe(&root), Some(true));

        for (once, proven, endcap) in [
            (true, false, EndCapState::Always),  // first write would be lost on the second burst
            (false, false, EndCapState::Always), // normalized malformed or inherited RunOnce
            (false, true, EndCapState::EndCapOff), // previous output disappears after a stop
        ] {
            let mut denied = root.clone();
            let child = Arc::make_mut(&mut Arc::make_mut(&mut denied).children[0].system);
            let PreEmissionDef::SetSingleControlPointPosition {
                set_once, scope_repeated, endcap: authored_endcap, ..
            } = &mut child.pre_emission[0] else { unreachable!() };
            *set_once = once;
            *scope_repeated = proven;
            *authored_endcap = endcap;
            assert!(position_child_group_rules(&denied).is_empty());
            assert!(EffectInstance::new_with_renderer_safe_child_scopes(430, 874, denied, 1).is_none());
        }
    }

    #[test]
    fn unsafe_or_overlapping_child_group_writes_do_not_mutate_a_global_cp() {
        use crate::particles::archive::PerChildPoint;
        let mut root = burst_model_system();
        let p = Arc::make_mut(&mut root);
        p.emitters.truncate(1);
        p.pre_emission.clear();
        p.drives_control_points = true;
        let mut unsafe_child = burst_model_system();
        let child = Arc::make_mut(&mut unsafe_child);
        child.pre_emission.clear();
        child.operators.push(OpEntry {
            op: OpDef::SetControlPointsToParticle { first_cp: 13, num_cps: 1, set_orientation: false },
            endcap: EndCapState::Always, strength: None,
        });
        p.children = vec![group_test_edge(unsafe_child, false)];
        p.operators.push(group_writer(9, 1, 0, EndCapState::Always));
        assert!(position_child_group_rules(p).is_empty());
        p.children.clear();
        p.per_child.push(PerChildPoint {
            cp: 9, group: 0, count: Some(1), first: FloatExpr::literal(0.),
            increment: FloatExpr::literal(1.), velocity: false, orientation: 21,
            endcap: EndCapState::Always, strength: None,
        });
        assert!(position_child_group_rules(p).is_empty());
        let mut effect = EffectInstance::new_with_child_scopes(422, 873, root, 1, true);
        effect.cp_positions[0] = Vec3::splat(1.);
        effect.cp_positions[9] = Vec3::splat(9.);
        effect.step_instance(1./64., &mut 32);
        assert_eq!(effect.cp_positions[9], Vec3::splat(9.));
    }

    #[test]
    #[ignore = "mounted game: Doorman position-only child writer, CPU route only"]
    fn mounted_position_child_group_routes_doorman_without_mutating_root_cp() {
        let key = "particles/abilities/doorman/doorman_doorway_destroy.vpcf";
        let mut archive = VpkParticleArchive::open_default().expect("mounted particle archive");
        let sys = archive.system_by_path(key).expect(key);
        let rules = position_child_group_rules(&sys);
        assert!(matches!(rules.as_slice(), [(_, 0, 3, 1)]));
        assert_eq!(sys.children.len(), 4);
        assert!(sys.children.iter().all(|edge| edge.system.group == 0));
        let mut inst = EffectInstance::new_with_child_scopes(430, 874, sys, 1, true);
        let anchor = Vec3::new(17., 31., 57.);
        let sentinel = Vec3::new(-40., -50., -60.);
        inst.cp_positions[0] = anchor;
        inst.cp_positions[3] = sentinel;
        inst.step_instance(1./64., &mut 256);
        assert_eq!(inst.subsystems[0].particles.len(), 1);
        let origin = inst.subsystems[0].particles[0].pos;
        assert!(origin.is_finite() && origin != sentinel);
        assert_eq!(inst.cp_positions[3], sentinel);
        assert_eq!(inst.child_routes.len(), 4);
        for (i, route) in inst.child_routes.iter().enumerate() {
            assert_eq!(route.children, i + 1..i + 2);
            assert_eq!(route.current, Some((origin, None)));
        }
    }

    #[test]
    fn child_owned_renderer_dependency_blocks_root_frame_reuse() {
        use crate::particles::{archive::{BlendMode, CableStyle, OrientationType}, expr::FloatSource};

        let mut leaf = burst_model_system();
        let sys = Arc::make_mut(&mut leaf);
        sys.pre_emission.clear();
        let original = sys.renderers[0].clone();
        assert!(original.cp_use_in_draw_collector().can_reuse_root_after_position_scope());
        let renderer_for = |expr| {
            let RendererDef::Models { models, scale_multiplier, ignore_radius,
                color_blend, alpha_scale, override_material, alpha_test_field, .. } = original.clone() else { unreachable!() };
            let component_scale = VecExpr::FloatComponents(Box::new(expr),
                Box::new(FloatExpr::literal(1.)), Box::new(FloatExpr::literal(1.)));
            RendererDef::Models { component_scale, models, scale_multiplier, ignore_radius, color_blend,
                alpha_scale, override_material, alpha_test_field }
        };
        let mut root = burst_model_system();
        let parent = Arc::make_mut(&mut root);
        parent.drives_control_points = true;
        parent.operators.push(group_writer(9, 1, 0, EndCapState::Always));
        parent.children = vec![group_test_edge(leaf, false)];
        assert_eq!(root_scope_renderer_is_safe(&root), Some(true));
        for (source, positions, speeds) in [
            (FloatSource::ControlPointComponent { cp: 9, component: 0 }, 1 << 9, 0),
            (FloatSource::DistanceToCp { cp: 7 }, 1 << 7, 0),
            (FloatSource::ControlPointSpeed { cp: 11 }, 0, 1 << 11),
        ] {
            let mut expr = FloatExpr::literal(1.);
            expr.source = source;
            let mut experiment = root.clone();
            let child = Arc::make_mut(&mut Arc::make_mut(&mut experiment).children[0].system);
            child.renderers[0] = renderer_for(expr);
            let uses = child.renderers[0].cp_use_in_draw_collector();
            assert_eq!((uses.positions, uses.speeds, uses.native_pins), (positions, speeds, false));
            assert_eq!(root_scope_renderer_is_safe(&experiment), None);
        }
        let mut with_native_pin = root.clone();
        let child = Arc::make_mut(&mut Arc::make_mut(&mut with_native_pin).children[0].system);
        child.rope = Some(Box::new(crate::particles::archive::RopeRules { unsupported_pin: true, ..Default::default() }));
        assert_eq!(root_scope_renderer_is_safe(&with_native_pin), None);
        let rope = |cable, hsv_shift_cp| RendererDef::Ropes {
            cable, textures: Vec::new(), blend_mode: BlendMode::Add,
            overbright: FloatExpr::literal(1.), add_self: FloatExpr::literal(0.),
            orientation: OrientationType::CameraFacing, radius_scale: FloatExpr::literal(1.),
            alpha_scale: FloatExpr::literal(1.), alpha2_field: 16, hsv_shift_cp,
            color_blend: Vec3::ONE, texture_v_world_size: 200., texture_v_scroll_rate: 0.,
        };
        let hsv = rope(None, Some(13)).cp_use_in_draw_collector();
        assert_eq!((hsv.positions, hsv.speeds, hsv.native_pins), (1 << 13, 0, false));
        // Explicit cable admission needs native pin proof even if no expression is authored.
        let cable = rope(Some(CableStyle { repeats_per_segment: 1., repeats_circumference: 1. }), None)
            .cp_use_in_draw_collector();
        assert_eq!((cable.positions, cable.speeds, cable.native_pins), (0, 0, true));
        assert!(!cable.can_reuse_root_after_position_scope());
    }

    #[test]
    #[ignore = "mounted game: Kelvin beam CP1 -> scoped CP3, exact CPU path endpoints"]
    fn mounted_renderer_safe_position_scope_builds_kelvin_beam_paths() {
        let key = "particles/abilities/kelvin/kelvin_ice_beam.vpcf";
        let mut archive = VpkParticleArchive::open_default().expect("mounted particle archive");
        let sys = archive.system_by_path(key).expect(key);
        assert_eq!(sys.children.len(), 8, "do not infer eligibility from a shortened child closure");
        assert!(matches!(position_child_group_rules(&sys).as_slice(), [(_, 0, 3, 1)]));
        // A refusal is actionable evidence to audit, not a reason to synthesize a route.
        let mut effect = EffectInstance::new_with_renderer_safe_child_scopes(431, 875, sys, 1)
            .expect("all scoped CPU recipient renderers must be demonstrably CP-independent");
        let origin = Vec3::new(17., 31., 57.);
        let aim = Vec3::new(109., 131., 157.);
        let sentinel = Vec3::new(-40., -50., -60.);
        effect.cp_positions[0] = origin;
        effect.cp_positions[1] = aim;
        effect.cp_positions[3] = sentinel;
        effect.step_instance(1./64., &mut 256);
        let source = effect.subsystems[0].particles[0].pos;
        assert!(source.distance(aim) < 1e-3, "authored initializer seeds at CP1: {source:?}");
        assert_eq!(effect.cp_positions[3], sentinel);
        for suffix in ["/kelvin_ice_beam_core.vpcf", "/kelvin_ice_beam_fat.vpcf"] {
            let path = effect.subsystems.iter().find(|sub| sub.def.path.ends_with(suffix)).expect(suffix);
            assert!(path.def.renderers.iter().any(|r| matches!(r, RendererDef::Ropes { cable: None, .. })));
            assert_eq!(path.particles.len(), 30);
            let p0 = path.particles.first().unwrap().pos;
            let p29 = path.particles.last().unwrap().pos;
            assert!(p0.distance(origin) < 1e-3 && p29.distance(source) < 1e-3,
                "{suffix}: CP0 -> exact local CP3 should reach endpoints, got {p0:?} -> {p29:?}");
            assert!(path.particles.iter().all(|p| p.pos.is_finite()));
        }
    }

    #[test]
    fn mounted_sprint_has_four_live_distinct_cp3_routes() {
        let Some(mut archive) = VpkParticleArchive::open_default() else { return };
        let sys = archive.system_by_path("particles/generic/sprint_pnt.vpcf").unwrap();
        let mut effect = EffectInstance::new(11, 55, sys, 1);
        effect.cp_positions[0] = Vec3::splat(250.);
        for _ in 0..6 {
            effect.step_instance(1./64., &mut 256);
        }
        assert_eq!(effect.child_routes.len(), 4);
        for (i, route) in effect.child_routes.iter().enumerate() {
            assert_eq!(route.cp, 3);
            let pos = route.current.unwrap().0;
            assert_eq!(pos, effect.subsystems[0].particles[i].pos);
            assert!(effect.subsystems[route.children.clone()].iter().any(|sub|
                sub.particles.iter().any(|p| p.pos.distance(pos) < 128.)));
        }
        assert_ne!(effect.child_routes[0].current.unwrap().0, effect.child_routes[2].current.unwrap().0);
        assert_eq!(effect.cp_positions[3], Vec3::ZERO);
    }

    #[test]
    fn spring_preserves_pins_and_history_with_separate_per_instance_length() {
        use crate::particles::archive::{ParticlePin, RopeRules, RopeSpring};
        let mut base = burst_model_system();
        let sys = Arc::make_mut(&mut base);
        sys.pre_emission.clear();
        sys.initializers.push(InitDef::CreateSequentialPath {
            start_cp: 0, end_cp: 1, num_to_create: FloatExpr::literal(2.0), bulge: 0.,
        });
        sys.rope = Some(Box::new(RopeRules {
            unsupported_pin: false,
            pins: vec![ParticlePin {
                cp: 2, from_end: false, number: FloatExpr::literal(0.0),
                local: true, offset: VecExpr::Literal(Vec3::Y),
                interpolation: FloatExpr::literal(1.), endcap: EndCapState::Always, strength: None,
            }],
            springs: vec![RopeSpring {
                initial: FloatExpr::literal(-1.), rest: FloatExpr::literal(1.),
                min: FloatExpr::literal(1.), max: FloatExpr::literal(1.),
                scale: 32., endcap: EndCapState::Always, strength: None,
            }],
        }));
        let mut probe = EffectInstance::new(4, 20, base.clone(), 1);
        let point = |index, position| ControlPointSample {
            binding_current: true,
            index, position, orientation: Quat::IDENTITY.to_array(),
        };
        assert!(!probe.has_pinned_endpoints(&base));
        probe.apply_cps(&[point(2, [0.; 3])]);
        assert!(!probe.has_pinned_endpoints(&base));
        probe.step_instance(1./64., &mut 32);
        assert!(probe.has_pinned_endpoints(&base));
        let fallback = ControlPointSample { binding_current: false, ..point(2, [25.; 3]) };
        probe.apply_cps(&[fallback]);
        assert_eq!(probe.cp_positions[2], Vec3::splat(25.));
        assert_eq!(probe.sampled_cps, 1 << 2);
        assert!(!probe.has_pinned_endpoints(&base));
        probe.apply_cps(&[point(2, [0.; 3])]); // real world origin is a valid pin
        assert!(probe.has_pinned_endpoints(&base));
        probe.visible = false;
        assert!(!probe.has_pinned_endpoints(&base));
        probe.visible = true;
        probe.apply_cps(&[point(2, [f32::NAN; 3]), point(65, [1.; 3])]);
        assert!(!probe.has_pinned_endpoints(&base));
        assert_eq!(probe.sampled_cps, 0);
        probe.apply_cps(&[]);
        assert!(!probe.has_pinned_endpoints(&base));
        assert!(probe.has_pinned_endpoints(&burst_model_system()));
        for width in [0., 4., 8.] {
            let mut effect = EffectInstance::new(8, 77, base.clone(), 1);
            effect.cp_positions[1] = Vec3::X * width;
            effect.cp_positions[2] = -Vec3::Y;
            effect.step_instance(1./64., &mut 32);
            let sub = &effect.subsystems[0];
            assert_eq!(sub.spring_bases[0], width * 0.5);
            assert_eq!(sub.particles[0].pos, Vec3::ZERO);
            assert_eq!(sub.particles[1].pos, Vec3::X * (0.75 * width));
        }
    }

    #[test]
    fn paused_cable_rebuild_declines_moved_pins_until_a_real_step() {
        use crate::particles::archive::{ParticlePin, RopeRules};
        let mut def = burst_model_system();
        let sys = Arc::make_mut(&mut def);
        sys.pre_emission.clear();
        sys.rope = Some(Box::new(RopeRules {
            unsupported_pin: false,
            springs: vec![],
            pins: vec![ParticlePin {
                cp: 2, from_end: false, number: FloatExpr::literal(0.0),
                local: true, offset: VecExpr::Literal(Vec3::Y),
                interpolation: FloatExpr::literal(1.), endcap: EndCapState::Always, strength: None,
            }],
        }));
        let sync = |sim: &mut ParticleSimWorld, clock, x, q: Quat| {
            let dt = sim.begin_frame(clock);
            let point = ControlPointSample {
                index: 2, binding_current: true, position: [x, 0., 0.],
                orientation: q.to_array(),
            };
            sim.sync_instance_with(13, 77, 0., false, true, None, 1., &[point],
                false, false, || Some(def.clone()));
            sim.step_all(dt, false);
        };
        let mut sim = ParticleSimWorld::default();
        sync(&mut sim, 0.1, 0., Quat::IDENTITY);
        let age = sim.instances[&13].subsystems[0].particles[0].age;
        assert!(sim.instances[&13].has_pinned_endpoints(&def));
        sync(&mut sim, 0.1, 0., -Quat::IDENTITY);
        assert!(sim.instances[&13].has_pinned_endpoints(&def));
        sync(&mut sim, 0.1, 10., Quat::IDENTITY);
        let held = &sim.instances[&13];
        assert!(!held.has_pinned_endpoints(&def));
        assert_eq!(held.subsystems[0].particles[0].age, age);
        assert_eq!(held.subsystems[0].particles[0].pos, Vec3::Y);
        sync(&mut sim, 0.1 + 1./64., 10., Quat::IDENTITY);
        assert!(sim.instances[&13].has_pinned_endpoints(&def));
        assert_eq!(sim.instances[&13].subsystems[0].particles[0].pos, Vec3::new(10., 1., 0.));
        sync(&mut sim, 0.1 + 1./64., 10., Quat::from_rotation_x(0.5));
        assert!(!sim.instances[&13].has_pinned_endpoints(&def));
    }

    #[test]
    #[ignore = "mounted game with particle cables enabled"]
    fn mounted_cables_follow_two_moving_anchors_without_nan() {
        assert!(super::super::render::particle_cables_enabled());
        let mut archive = VpkParticleArchive::open_default().expect("mounted game required");
        for path in ["particles/abilities/lash/lash_ultimate_lock_on_cable.vpcf",
                     "particles/abilities/lash/lash_ultimate_throw_target_cable.vpcf"] {
            let root = archive.system_by_path(path).unwrap();
            let rules = root.rope.as_ref().unwrap();
            assert_eq!((rules.pins.len(), rules.springs.len()), (2, 1));
            assert!(root.renderers.iter().any(|r| matches!(r, RendererDef::Ropes { cable: Some(_), .. })),
                "missing cable material: {path}");
            let mut effect = EffectInstance::new(91, 13, root, 1);
            for tick in 0..15 {
                let start = Vec3::new(tick as f32, 1., 25.);
                let end = if tick == 9 { start } else { start + Vec3::X * 300. };
                effect.apply_cps(&[ControlPointSample { binding_current: true, index: 0, position: start.to_array(), orientation: Quat::IDENTITY.to_array() },
                    ControlPointSample { binding_current: true, index: 1, position: end.to_array(), orientation: Quat::IDENTITY.to_array() }]);
                effect.step_instance(1./64., &mut 256);
                let particles = &effect.subsystems[0].particles;
                assert_eq!(particles.len(), 20);
                assert!(particles.iter().all(|p| p.pos.is_finite() && p.radius.is_finite()));
                assert!(particles[0].pos.distance(start) < 1e-4);
                assert!(particles[19].pos.distance(end) < 1e-4);
            }
        }
    }

    #[test]
    fn direction_remap_writes_spawn_normal_not_current_cp_orientation() {
        let run = |origin: Vec3, normalize, scale| {
            let mut def = burst_model_system();
            let sys = Arc::make_mut(&mut def);
            sys.pre_emission.clear();
            sys.initializers.push(InitDef::RemapInitialDirectionToNormal {
                cp: 2,
                rotation: Mat3::from_cols(Vec3::Y, -Vec3::X, Vec3::Z),
                normalize,
                scale,
            });
            let mut effect = EffectInstance::new(1, 5, def, 0);
            effect.cp_positions[2] = origin;
            effect.cp_rotations[2] = Quat::from_rotation_x(1.0);
            effect.step_instance(1./64., &mut 32);
            let p = &effect.subsystems[0].particles[0];
            assert_eq!(p.pos, Vec3::ZERO);
            assert_eq!(p.prev_pos, Vec3::ZERO);
            p.normal
        };
        assert_eq!(run(Vec3::X * 4., false, 0.5), -Vec3::Y * 2.);
        assert_eq!(run(Vec3::X * 4., true, 0.5), -Vec3::Y * 0.5);
        assert_eq!(run(Vec3::ZERO, true, 9.0), Vec3::ZERO);
        assert_eq!(run(Vec3::X, false, f32::NAN), Vec3::Z);
    }

    #[test]
    fn normal_lock_keeps_radial_directions_when_control_point_does_not_turn() {
        let mut def = burst_model_system();
        let sys = Arc::make_mut(&mut def);
        sys.pre_emission.clear();
        sys.constant_normal = Vec3::Y;
        sys.operators.push(OpEntry {
            op: OpDef::NormalLock { cp: 2 },
            endcap: EndCapState::Always,
            strength: None,
        });
        let mut effect = EffectInstance::new(1, 5, def, 0);
        let sample = |x, q: Quat| ControlPointSample {
            binding_current: true,
            index: 2, position: [x, 0., 0.], orientation: q.to_array(),
        };
        let dt = 1./64.;
        effect.apply_cps(&[sample(1., Quat::IDENTITY)]);
        effect.step_instance(dt, &mut 32);
        assert_eq!(effect.subsystems[0].particles[0].normal, Vec3::Y);
        effect.apply_cps(&[sample(2., Quat::from_rotation_x(std::f32::consts::FRAC_PI_2))]);
        effect.step_instance(dt, &mut 32);
        assert!(effect.subsystems[0].particles[0].normal.distance(Vec3::Z) < 1e-5);
        effect.apply_cps(&[sample(3., Quat::from_rotation_x(std::f32::consts::FRAC_PI_2))]);
        effect.step_instance(dt, &mut 32);
        assert!(effect.subsystems[0].particles[0].normal.distance(Vec3::Z) < 1e-5);
    }

    #[test]
    fn calculate_vector_reads_actual_previous_position_and_rotated_cp() {
        use crate::particles::archive::{CalculateVector, OpEntry, VectorCpTerm};
        let mut def = burst_model_system();
        let sys = Arc::make_mut(&mut def);
        sys.pre_emission.clear();
        // Fixed previous position is deliberately distinct from velocity and
        // from the current position. The second CP is valid despite no first CP.
        sys.initializers.push(InitDef::InitVec {
            field: 2, expr: VecExpr::Literal(Vec3::X * 4.), set_method: SetMethod::Set,
        });
        sys.operators.push(OpEntry {
            op: OpDef::CalculateVector(Box::new(CalculateVector {
                start: Vec3::Z, output_scale: Vec3::new(1., 2., 3.), output: 21,
                cp_terms: [None, Some(VectorCpTerm {
                    index: 2, offset: Vec3::X, local: true, scale: -1.,
                })],
                field_terms: [Some((2, 0.5)), None],
            })),
            endcap: EndCapState::EndCapOff, strength: None,
        });
        let mut effect = EffectInstance::new(12, 72, def, 0);
        effect.cp_positions[2] = Vec3::X;
        effect.cp_rotations[2] = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        effect.step_instance(1./64., &mut 32);
        let p = &effect.subsystems[0].particles[0];
        let normal = Vec3::new(1., -2., 3.).normalize();
        assert!(p.normal.distance(normal) < 1e-5);
        assert_eq!(p.pos, Vec3::ZERO);
        effect.stopped = true;
        effect.cp_positions[2] = Vec3::Z;
        effect.step_instance(1./64., &mut 32);
        assert!(effect.subsystems[0].particles[0].normal.distance(normal) < 1e-5);
    }

    #[test]
    fn paused_relatch_removes_immediate_particles_but_does_not_step_soft_tails() {
        let mut sim = ParticleSimWorld::default();
        let clock = 0.5;
        let dt = sim.begin_frame(clock);
        let point = ControlPointSample {
            binding_current: true,
            index: 0, position: [1., 2., 3.], orientation: Quat::IDENTITY.to_array(),
        };
        let resource = 17;
        let def = burst_model_system();
        let refresh = |sim: &mut ParticleSimWorld, id, stopped| {
            sim.sync_instance_with(id, resource, 0., stopped, true, None, 1.,
                &[point], false, false, || Some(def.clone()));
        };
        for id in 1..=4 {
            refresh(&mut sim, id, false);
        }
        sim.set_destroy_on_missing(1, true);
        sim.set_destroy_on_missing(3, true);
        sim.step_all(dt, false);
        let age = sim.instances[&2].subsystems[0].particles[0].age;
        let pos = sim.instances[&2].subsystems[0].particles[0].pos;
        let pause_dt = sim.begin_frame(clock);
        assert_eq!(pause_dt, 0.);
        refresh(&mut sim, 3, false);
        refresh(&mut sim, 4, true);
        sim.step_all(pause_dt, false);
        assert!(!sim.instances.contains_key(&1));
        assert_eq!(sim.instances[&2].sampled_cps, 0);
        assert!(!sim.instances[&2].stopped);
        assert_eq!(sim.instances[&3].sampled_cps, 1);
        assert!(sim.instances[&4].stopped);
        assert_eq!(sim.instances[&2].subsystems[0].particles[0].age, age);
        assert_eq!(sim.instances[&2].subsystems[0].particles[0].pos, pos);
        assert_eq!(sim.instances[&4].subsystems[0].particles[0].age, age);
    }

    #[test]
    fn one_tick_rewind_and_same_clock_source_cut_reset_lifetimes() {
        let mut sim = ParticleSimWorld::default();
        let clock = 0.5;
        let dt = sim.begin_frame(clock);
        let mut inst = EffectInstance::new(1, 17, burst_model_system(), sim.frame_counter);
        inst.step_instance(dt, &mut 32);
        sim.instances.insert(1, inst);
        assert!(sim.instances[&1].has_live_particles());
        sim.retired_stops.insert(9, (17, sim.frame_counter));
        sim.sampled_projectiles.push(99);
        assert_eq!(sim.begin_frame(clock - 1.0 / 64.0), 1.0 / 60.0);
        assert!(sim.instances.is_empty() && sim.retired_stops.is_empty() && sim.sampled_projectiles.is_empty());
        sim.instances.insert(1, EffectInstance::new(1, 17, burst_model_system(), sim.frame_counter));
        sim.reset_discontinuity();
        assert_eq!(sim.begin_frame(clock - 1.0 / 64.0), 1.0 / 60.0);
        assert!(sim.instances.is_empty());
        assert_eq!(sim.begin_frame(clock - 1.0 / 64.0), 0.0);
    }

    #[test]
    fn low_cadence_substeps_preserve_cp_speed_and_share_the_particle_budget() {
        let mut inst = EffectInstance::new(1, 1, burst_model_system(), 1);
        let sample = |x, rot: Quat| ControlPointSample {
            binding_current: true,
            index: 0,
            position: [x, 0.0, 0.0],
            orientation: rot.to_array(),
        };
        inst.apply_cps(&[sample(0.0, Quat::IDENTITY)]);
        let final_rotation = Quat::from_rotation_z(1.0);
        inst.apply_cps(&[sample(10.0, final_rotation)]);
        inst.last_seen_frame = 2;

        let mut budget = 3;
        inst.step_frame(0.1, 2, &mut budget, None);
        let sub = &inst.subsystems[0];
        assert!((sub.age - 0.1).abs() < 1e-6);
        assert!((inst.cp_positions[1].x - 100.0).abs() < 1e-4);
        assert_eq!(inst.cp_positions[0].x, 10.0);
        assert!(inst.cp_rotations[0].dot(final_rotation) > 0.99999);
        assert_eq!(sub.particles.len(), 3);
        assert_eq!(budget, 0);
        assert_eq!(sub.particles[0].pos.x, 5.0);
        assert_eq!(sub.particles[2].pos.x, 10.0);
    }

    fn test_shot(entity_index: i32) -> Projectile {
        Projectile {
            entity_index,
            serial: 7,
            visible_since: 10,
            appearance: crate::match_state::projectiles::ProjectileAppearance {
                model: None,
                particle: ProjectileParticle::Fallback(17),
            },
            position: [1., 2., 3.],
            rotation: None,
            scale: None,
            radius: None,
            width: None,
        }
    }

    #[test]
    fn exact_native_projectile_handoff_reclaims_only_an_admitted_matching_fallback() {
        for (focus, cap, entity, resource, manager_id) in [
            (false, MAX_ACTIVE_INSTANCES_GRID, 19, 17, 1000),
            (true, MAX_ACTIVE_INSTANCES_FOCUS, 238, 195, 4000),
        ] {
            for case in 0..11 {
                let mut sim = ParticleSimWorld::default();
                let def = burst_model_system();
                let mut shot = test_shot(entity);
                shot.scale = Some(1.3);
                shot.appearance.particle = ProjectileParticle::Fallback(resource);
                let fallback_id = ParticleSimWorld::projectile_instance_id(&shot);
                let other = test_shot(entity + 1);
                let other_id = ParticleSimWorld::projectile_instance_id(&other);
                let dt = sim.begin_frame(0.02);
                sim.sync_projectile_instance(&shot, resource, 0., &[], focus, || Some(def.clone()));
                sim.sync_projectile_instance(&other, resource, 0., &[], focus, || Some(def.clone()));
                sim.step_all(dt, focus);
                assert!(sim.instances[&fallback_id].has_live_particles());
                sim.begin_frame(0.04);
                for id in 1..=(cap as u64 - 2) {
                    let inst = EffectInstance::new(id, resource, def.clone(), sim.frame_counter);
                    sim.instances.insert(id, inst);
                }
                sim.instances.get_mut(&other_id).unwrap().stopped = true;
                let mut native = NativeParticleInstance {
                    id: manager_id,
                    resource,
                    start_tick: shot.visible_since + 4,
                    stop_tick: None,
                    released: false,
                    visible: true,
                    tint: None,
                    points: vec![ControlPointSample {
                        index: 1,
                        binding_current: true,
                        position: [236.22, 1., 1.],
                        orientation: Quat::IDENTITY.to_array(),
                    }],
                };
                shot.appearance.particle = ProjectileParticle::Native(native.id);
                match case {
                    1 => native.visible = false,
                    2 => native.released = true,
                    3 => native.stop_tick = Some(native.start_tick),
                    4 => native.id += 1,
                    5 => native.resource += 1,
                    6 => shot.visible_since += 1,
                    7 => shot.serial += 1024,
                    8 => {},
                    9 => {
                        sim.instances.remove(&1);
                        let inst = EffectInstance::new(native.id, resource, def.clone(), sim.frame_counter);
                        sim.instances.insert(native.id, inst);
                    }
                    _ => {}
                }
                let accepted = sim.sync_claimed_native(&native, &shot, 0., focus, || {
                    match case {
                        0 => Some(def.clone()),
                        8 => None,
                        10 => {
                            let mut empty = def.clone();
                            Arc::make_mut(&mut empty).renderers.clear();
                            assert!(!empty.has_visuals());
                            Some(empty)
                        }
                        _ => panic!("load must not run on this case: {case}"),
                    }
                });
                assert_eq!(accepted, matches!(case, 0 | 9), "case {case}");
                assert_eq!(sim.instances.contains_key(&fallback_id), !accepted, "case {case}");
                assert!(sim.instances[&other_id].stopped && sim.instances[&other_id].has_live_particles());
                if accepted {
                    let inst = &sim.instances[&native.id];
                    assert_eq!(inst.scale_override, 1.);
                    assert_eq!(inst.cp_positions[1], Vec3::new(236.22, 1., 1.));
                } else {
                    assert_eq!(sim.instances[&fallback_id].scale_override, 1.3);
                    assert!(sim.instances[&fallback_id].has_live_particles());
                    assert!(sim.instances.get(&native.id).is_none());
                }
                assert_eq!(sim.instances.len(), if case == 9 { cap - 1 } else { cap });
            }
        }
    }

    #[test]
    fn projectile_admission_at_capacity_preserves_combat_and_continuity() {
        use crate::match_state::particles::WORLD_PARTICLE_SYSTEM_TAG as WORLD;
        let def = burst_model_system();
        for (focus, cap, entity_index) in [
            (false, MAX_ACTIVE_INSTANCES_GRID, ABILITY_BULLET_INDICES.start),
            (true, MAX_ACTIVE_INSTANCES_FOCUS, 19),
        ] {
            let shot = test_shot(entity_index);
            let mut sim = ParticleSimWorld::default();
            let dt = sim.begin_frame(0.02);
            // Equal-resource combat graph, two ambient systems and an older flight.
            for id in (1..cap as u64 - 1).chain([WORLD + 2, WORLD + 1]) {
                let mut inst = EffectInstance::new(id, 17, def.clone(), sim.frame_counter);
                if id == 1 {
                    inst.bind_projectile(20, 9);
                }
                sim.instances.insert(id, inst);
            }
            sim.step_all(dt, focus);
            let dt = sim.begin_frame(0.04);
            for inst in sim.instances.values_mut() {
                if inst.id < WORLD {
                    inst.last_seen_frame = sim.frame_counter;
                }
            }
            // Ordinary effects cannot steal an ambient slot, nor can a failed lookup.
            sim.sync_instance_with(
                500, 17, 0., false, true, None, 1., &[], focus, false, || panic!("ordinary"),
            );
            sim.sync_projectile_instance(&shot, 17, 0., &[], focus, || None);
            assert_eq!(sim.instances.len(), cap);
            sim.sync_projectile_instance(&shot, 17, 0., &[], focus, || Some(def.clone()));
            assert_eq!(sim.instances.len(), cap);
            assert!(!sim.instances.contains_key(&(WORLD + 1)), "ambient tie-break");
            assert!(sim.instances.contains_key(&(WORLD + 2)));
            sim.step_all(dt, focus);
            let id = sim
                .instances
                .values()
                .find(|i| i.projectile_visible_since == Some(10))
                .expect("flight admitted")
                .id;
            assert_eq!(sim.instances[&id].subsystems[0].particles.len(), 2);
            for key in 1..cap as u64 - 1 {
                let other = &sim.instances[&key];
                assert_eq!(other.created_frame, 1);
                assert_eq!(other.subsystems[0].emitted_total, 2);
                assert!(!other.stopped);
            }
            assert_eq!(sim.instances[&1].projectile_visible_since, Some(9));
            sim.begin_frame(0.06);
            sim.sync_projectile_instance(&shot, 17, 0.02, &[], focus, || panic!("reload"));
            assert_eq!(sim.instances[&id].created_frame, 2);
            assert_eq!(sim.instances.len(), cap);
        }
    }

    #[test]
    fn projectile_admission_protects_unsynced_flights_and_live_endcaps() {
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(0.02);
        for id in 1..=2 {
            let mut inst = EffectInstance::new(id, 17, burst_model_system(), sim.frame_counter);
            if id == 1 {
                inst.bind_projectile(19, 9);
            }
            sim.instances.insert(id, inst);
        }
        sim.step_all(dt, false);
        sim.begin_frame(0.04);
        sim.set_destroy_on_missing(1, true);
        assert_eq!(sim.projectile_slot(), None);
        sim.set_destroy_on_missing(2, true);
        assert_eq!(sim.projectile_slot(), Some(2));
    }

    #[test]
    fn projectile_admission_preserves_hidden_and_pending_endcaps() {
        use crate::match_state::particles::WORLD_PARTICLE_SYSTEM_TAG as WORLD;
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(0.02);
        let mut ending = burst_model_system();
        Arc::make_mut(&mut ending).emitters[0].endcap = EndCapState::EndCapOn;
        for id in [1, 2, 3, WORLD] {
            let def = match id {
                2 | 3 => ending.clone(),
                _ => burst_model_system(),
            };
            let inst = EffectInstance::new(id, 17, def, sim.frame_counter);
            sim.instances.insert(id, inst);
        }
        sim.step_all(dt, false);
        let dt = sim.begin_frame(0.04);
        // Hidden but still sampled, explicitly stopped, and missing on soft release.
        for id in [1, 2] {
            sim.sync_instance_with(
                id, 17, 0., id == 2, id != 1, None, 1., &[], false, false, || panic!("reload"),
            );
        }
        sim.set_destroy_on_missing(1, true);
        sim.set_destroy_on_missing(WORLD, true);
        assert_eq!(sim.projectile_slot(), Some(WORLD));
        sim.set_destroy_on_missing(3, true);
        assert_eq!(sim.projectile_slot(), Some(3));
        sim.set_destroy_on_missing(3, false);
        sim.instances.remove(&WORLD);
        assert_eq!(sim.projectile_slot(), None);
        sim.step_all(dt, false);
        assert!(!sim.instances[&1].visible && sim.instances[&1].has_live_particles());
        for id in [2, 3] {
            assert_eq!(sim.instances[&id].subsystems[0].particles.len(), 2);
        }
    }

    #[test]
    fn projectile_admission_reclaims_empty_soft_stops_not_delayed_endcaps() {
        use crate::particles::archive::ChildSystemDef;

        // No normal burst before 75 ms. An end-cap child only starts its clock on stop.
        let normal = burst_model_system();
        let mut delayed = normal.clone();
        Arc::make_mut(&mut delayed).emitters.remove(0);
        let mut ending = delayed.clone();
        Arc::make_mut(&mut ending).children.push(ChildSystemDef {
            system: normal.clone(),
            delay: 0.075,
            end_cap: true,
            authored_immediate_edge: false,
        });

        for missing in [false, true] {
            let mut sim = ParticleSimWorld::default();
            let dt = sim.begin_frame(0.02);
            for id in 1..=MAX_ACTIVE_INSTANCES_GRID as u64 {
                let def = match id {
                    1 => &ending,
                    2..=4 => &delayed,
                    _ => &normal,
                };
                let mut inst = EffectInstance::new(id, 17, def.clone(), sim.frame_counter);
                if id == 2 {
                    inst.bind_projectile(19, 9);
                }
                sim.instances.insert(id, inst);
            }
            sim.step_all(dt, false);
            let dt = sim.begin_frame(0.04);
            for inst in sim.instances.values_mut() {
                if inst.id == 2 || (inst.id == 4 && missing) {
                    continue;
                }
                inst.last_seen_frame = sim.frame_counter;
                inst.visible = inst.id != 3;
                inst.stopped = matches!(inst.id, 1 | 4 | 5);
            }
            // #1 has a pending child; #2 is an unsynced flight; #3 is hidden but
            // can resume; #5 still has live particles. Only #4 is dispensable.
            assert_eq!(sim.projectile_slot(), Some(4));
            let shot = test_shot(ABILITY_BULLET_INDICES.start);
            sim.sync_projectile_instance(&shot, 17, 0., &[], false, || Some(normal.clone()));
            assert_eq!(sim.instances.len(), MAX_ACTIVE_INSTANCES_GRID);
            assert!(!sim.instances.contains_key(&4));
            assert_eq!(sim.projectile_slot(), None);
            sim.step_all(dt, false);
            assert_eq!(sim.sampled_projectiles.len(), 1);
            assert_eq!(sim.instances[&sim.sampled_projectiles[0]].particle_count(), 2);
            assert!(!sim.instances[&1].has_live_particles());
            assert!(sim.instances[&5].has_live_particles());

            let dt = sim.begin_frame(0.11);
            for id in [1, 3] {
                sim.sync_instance_with(
                    id, 17, 0., id == 1, true, None, 1., &[], false, false, || panic!("reload"),
                );
            }
            sim.step_all(dt, false);
            assert_eq!(sim.instances[&1].subsystems[1].particles.len(), 2);
            assert_eq!(sim.instances[&3].subsystems[0].particles.len(), 2);
        }
    }

    #[test]
    fn projectile_admission_waits_for_bursts_and_continuous_endcaps() {
        let mut def = burst_model_system();
        let sys = Arc::make_mut(&mut def);
        // The first (Always) burst stays unfired on stop. The second can still fire.
        sys.emitters[1].endcap = EndCapState::EndCapOn;
        sys.emitters.push(EmitterEntry {
            emitter: EmitterDef::Continuous {
                rate: FloatExpr::literal(10.0),
                duration: FloatExpr::literal(0.15),
                start_time: FloatExpr::literal(0.2),
            },
            endcap: EndCapState::EndCapOn,
            strength: None,
        });
        let mut sim = ParticleSimWorld::default();
        sim.begin_frame(0.02);
        let mut inst = EffectInstance::new(1, 17, def, sim.frame_counter);
        inst.stopped = true;
        sim.instances.insert(1, inst);
        let advance = |sim: &mut ParticleSimWorld, dt| {
            let inst = sim.instances.get_mut(&1).unwrap();
            inst.step_instance(dt, &mut 16);
            let n = inst.particle_count();
            inst.subsystems[0].particles.clear();
            n
        };
        assert_eq!(advance(&mut sim, 0.1), 2);
        assert_eq!(sim.projectile_slot(), None, "continuous endcap still pending");
        assert_eq!(advance(&mut sim, 0.1), 1);
        assert_eq!(sim.projectile_slot(), None, "continuous window still open");
        assert_eq!(advance(&mut sim, 0.2), 0);
        assert_eq!(sim.projectile_slot(), Some(1), "all endcaps spent");
    }

    fn evicted_stop(endcap: EndCapState, age: f32) -> (ParticleSimWorld, Arc<CompiledSystem>) {
        let mut spent = burst_model_system();
        let sys = Arc::make_mut(&mut spent);
        sys.emitters.truncate(1);
        sys.emitters[0].endcap = endcap;
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(0.02);
        sim.sync_instance_with(4, 17, age, true, true, None, 1., &[], false, false, || {
            Some(spent.clone())
        });
        sim.step_all(dt, false);
        let sub = &mut sim.instances.get_mut(&4).unwrap().subsystems[0];
        assert_eq!(sub.emitted_total, 2);
        assert!(sub.burst_fired[0]);
        sub.particles.clear(); // Model decay without resetting the emitter.

        let dt = sim.begin_frame(0.04);
        sim.sync_instance_with(
            4, 17, age, true, true, None, 1., &[], false, false, || panic!("reload"),
        );
        let normal = burst_model_system();
        for id in 1..=MAX_ACTIVE_INSTANCES_GRID as u64 {
            if id != 4 {
                let inst = EffectInstance::new(id, 17, normal.clone(), sim.frame_counter);
                sim.instances.insert(id, inst);
            }
        }
        assert_eq!(sim.projectile_slot(), Some(4));
        let shot = test_shot(ABILITY_BULLET_INDICES.start);
        sim.sync_projectile_instance(&shot, 17, 0., &[], false, || Some(normal));
        assert_eq!(sim.instances.len(), MAX_ACTIVE_INSTANCES_GRID);
        assert!(!sim.instances.contains_key(&4));
        sim.step_all(dt, false);
        (sim, spent)
    }

    #[test]
    fn projectile_admission_does_not_replay_spent_endcaps_or_prewarm_bursts() {
        for (endcap, age, release) in [
            (EndCapState::EndCapOn, 0., 0),
            (EndCapState::Always, 0.05, 1),
        ] {
            let (mut sim, spent) = evicted_stop(endcap, age);
            // Free a slot immediately or after another full frame, during a pause.
            for (index, clock) in [0.06, 0.06, 0.08].into_iter().enumerate() {
                let dt = sim.begin_frame(clock);
                if index == release {
                    sim.remove_instance(5);
                }
                sim.sync_instance_with(4, 17, age, true, true, None, 1., &[], false, false, || {
                    panic!("reloaded a spent stop")
                });
                sim.step_all(dt, false);
                assert!(!sim.instances.contains_key(&4));
            }

            let dt = sim.begin_frame(4.0);
            sim.sync_instance_with(4, 17, age, true, true, None, 1., &[], false, false, || {
                Some(spent)
            });
            sim.step_all(dt, false);
            assert_eq!(sim.instances[&4].subsystems[0].emitted_total, 2);
        }
    }

    #[test]
    fn projectile_admission_forgets_spent_stops_on_reuse_or_a_missed_sample() {
        for (resource, stopped, gap) in [(18, true, false), (17, false, false), (17, true, true)] {
            let (mut sim, spent) = evicted_stop(EndCapState::EndCapOn, 0.);
            if gap {
                let dt = sim.begin_frame(0.04);
                assert_eq!(dt, 0.);
                sim.step_all(dt, false);
            }
            let dt = sim.begin_frame(0.06);
            sim.remove_instance(5);
            sim.sync_instance_with(
                4, resource, 0., stopped, true, None, 1., &[], false, false, || Some(spent),
            );
            sim.step_all(dt, false);
            assert_eq!(sim.instances[&4].resource, resource);
            assert_eq!(sim.instances[&4].stopped, stopped);
        }
    }

    fn fill_system() -> Arc<CompiledSystem> {
        let mut fill = burst_model_system();
        let heavy = Arc::make_mut(&mut fill);
        heavy.max_particles = MAX_SIM_PARTICLES;
        heavy.emitters[0].emitter = EmitterDef::Instantaneous {
            count: FloatExpr::literal(MAX_SIM_PARTICLES as f32),
            start_time: FloatExpr::literal(0.),
        };
        fill
    }

    #[test]
    fn ordinary_full_cap_cannot_distinguish_absence_from_a_late_same_frame_sample() {
        let def = burst_model_system();
        let newcomer = 10_000;
        for (focus, cap) in [
            (false, MAX_ACTIVE_INSTANCES_GRID), (true, MAX_ACTIVE_INSTANCES_FOCUS),
        ] {
            for late_same_identity in [false, true] {
                let mut sim = ParticleSimWorld::default();
                let clock = 0.02;
                let dt = sim.begin_frame(clock);
                let sync = |sim: &mut ParticleSimWorld, id, age| {
                    let mut loads = 0;
                    sim.sync_instance_with(
                        id, 17, age, false, true, None, 1., &[], focus, false,
                        || { loads += 1; Some(def.clone()) },
                    );
                    loads
                };
                for id in 1..=cap as u64 {
                    assert_eq!(sync(&mut sim, id, 0.), 1);
                }
                sim.set_destroy_on_missing(1, true);
                sim.step_all(dt, focus);
                let held_age = sim.instances[&2].subsystems[0].particles[0].age;
                let prior_one_frame = sim.instances[&1].created_frame;

                assert_eq!(sim.begin_frame(clock), 0.);
                for id in 3..=cap as u64 {
                    assert_eq!(sync(&mut sim, id, 0.), 0);
                }
                // Same admission prefix for both suffixes: lookups have not yet
                // proved #1 absent. It could be an ambient owner visited last.
                assert_eq!(sim.instances.len(), cap);
                assert_ne!(sim.instances[&1].last_seen_frame, sim.frame_counter);
                assert_eq!(sync(&mut sim, newcomer, 0.05), 0);
                assert!(!sim.instances.contains_key(&newcomer));
                if late_same_identity {
                    assert_eq!(sync(&mut sim, 1, 0.), 0);
                    assert_eq!(sim.instances[&1].created_frame, prior_one_frame);
                }
                sim.step_all(0., focus);
                assert_eq!(sim.instances.contains_key(&1), late_same_identity);
                assert_eq!(sim.instances[&2].subsystems[0].particles[0].age, held_age);
                assert_eq!(sim.instances[&2].particle_count(), 2);

                assert_eq!(sim.begin_frame(clock), 0.);
                for id in 3..=cap as u64 {
                    assert_eq!(sync(&mut sim, id, 0.), 0);
                }
                if late_same_identity {
                    assert_eq!(sync(&mut sim, 1, 0.), 0);
                }
                assert_eq!(sync(&mut sim, newcomer, 0.05), usize::from(!late_same_identity));
                sim.step_all(0., focus);
                assert_eq!(sim.instances.len(), cap);
                assert_eq!(sim.instances.contains_key(&newcomer), !late_same_identity);
                assert_eq!(sim.instances[&2].subsystems[0].particles[0].age, held_age);
            }
        }
    }

    #[test]
    fn completed_membership_returns_particles_without_stealing_a_late_slot() {
        const HARD: u64 = 98;
        const SOFT: u64 = 99;
        const ORDINARY_PREWARM: u64 = 100;
        let fill = fill_system();
        let short = burst_model_system();
        let model = model_birth_fixture("scope oracle model");
        for focus in [false, true] {
            let cap = ParticleSimWorld::particle_limit(focus);
            for (hard_sampled_late, fill_cached_total) in [
                (false, false), (false, true), (true, false), (true, true),
            ] {
                let mut sim = ParticleSimWorld::default();
                let dt = sim.begin_frame(0.02);
                fill_to(&mut sim, cap - 2);
                for id in [HARD, SOFT] {
                    let mut inst = EffectInstance::new(id, 17, short.clone(), sim.frame_counter);
                    inst.step_instance(dt, &mut 1);
                    assert_eq!(inst.particle_count(), 1);
                    inst.destroy_on_missing = id == HARD;
                    sim.instances.insert(id, inst);
                }
                sim.step_all(dt, focus);
                assert_eq!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>(), cap);
                let hard_generation = sim.instances[&HARD].created_frame;
                let dt = sim.begin_frame(0.04);
                for id in 1..HARD {
                    if sim.instances.contains_key(&id) {
                        sim.sync_instance_with(id, 17, 0., false, true, None, 1., &[], focus, false, || {
                            Some(fill.clone())
                        });
                    }
                }
                let resource = 17;
                let mut shot = test_shot(ABILITY_BULLET_INDICES.start);
                shot.appearance.particle = ProjectileParticle::Fallback(resource);
                let flight = ParticleSimWorld::projectile_instance_id(&shot);
                sim.watch_emission_budget(Some(flight));
                sim.reserve_projectile_model_birth(&shot, |_| model_bootstrap_leaf(&model).map(|(i, _)| i));
                sim.sync_projectile_instance(&shot, resource, 0., &[], focus, || Some(model.clone()));

                if fill_cached_total {
                    sim.sync_instance_with(
                        ORDINARY_PREWARM, 17, 0.05, false, true, None, 1., &[], focus, false,
                        || Some(short.clone()),
                    );
                    assert_eq!(sim.sync_particles, Some(cap));
                }
                if hard_sampled_late {
                    sim.sync_instance_with(HARD, 17, 0., false, true, None, 1., &[], focus, false, || {
                        panic!("must refresh exact hard identity without reloading");
                    });
                    assert_eq!(sim.instances[&HARD].created_frame, hard_generation);
                }
                sim.step_all(dt, focus);
                let opening = usize::from(!hard_sampled_late);
                let trace = sim.emission_budget_trace().unwrap();
                assert_eq!((trace.opening, trace.reserved), (opening, opening));
                assert_eq!(trace.missing_immediate, opening);
                let parts = &sim.instances[&flight].subsystems;
                let (leaf, _) = model_bootstrap_leaf(&model).expect("fixture models leaf");
                assert_eq!(leaf, 2, "root and the decorative sibling precede the model");
                assert!(parts[..leaf].iter().all(|part| part.particles.is_empty()),
                    "earlier decoration cannot steal the reserved particle");
                assert_eq!(parts[leaf].particles.len(), opening);
                assert_eq!(sim.instances.contains_key(&HARD), hard_sampled_late);
                assert_eq!(sim.instances[&SOFT].particle_count(), 1);
                assert!(sim.instances[&SOFT].stopped);
                assert!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>() <= cap);
            }
        }
    }

    #[test]
    fn projectile_admission_prewarm_spends_only_free_and_replaced_particles() {
        use crate::match_state::particles::WORLD_PARTICLE_SYSTEM_TAG as WORLD;
        let total = |sim: &ParticleSimWorld| {
            sim.instances
                .values()
                .flat_map(|i| &i.subsystems)
                .map(|s| s.particles.len())
                .sum::<usize>()
        };
        let fill = fill_system();
        for (focus, slots, limit) in [
            (false, MAX_ACTIVE_INSTANCES_GRID, MAX_TOTAL_PARTICLES_GRID),
            (true, MAX_ACTIVE_INSTANCES_FOCUS, MAX_TOTAL_PARTICLES_FOCUS),
        ] {
            let mut sim = ParticleSimWorld::default();
            let dt = sim.begin_frame(0.02);
            let mut remaining = limit - 1;
            for id in 1..slots as u64 - 2 {
                let mut inst = EffectInstance::new(id, 17, fill.clone(), sim.frame_counter);
                inst.step_instance(dt, &mut remaining);
                sim.instances.insert(id, inst);
            }
            // Only the middle victim frees a particle. Neither neighbor can overdraw.
            for id in WORLD..WORLD + 3 {
                let mut inst = EffectInstance::new(id, 17, burst_model_system(), sim.frame_counter);
                if id == WORLD + 1 {
                    inst.step_instance(dt, &mut 1);
                }
                sim.instances.insert(id, inst);
            }
            assert_eq!(total(&sim), limit);
            for (offset, expected) in [(0, 0), (1, 1), (2, 0)] {
                let mut shot = test_shot(ABILITY_BULLET_INDICES.start + offset);
                shot.visible_since += offset;
                sim.sync_projectile_instance(&shot, 17, 0.05, &[], focus, || {
                    Some(burst_model_system())
                });
                assert_eq!(sim.instances.len(), slots);
                assert_eq!(total(&sim), limit);
                let flight = sim
                    .instances
                    .values()
                    .find(|i| i.projectile_visible_since == Some(shot.visible_since))
                    .expect("flight admitted");
                assert_eq!(flight.subsystems[0].particles.len(), expected);
            }
            sim.step_all(dt, focus);
            assert_eq!(total(&sim), limit);
        }
    }

    fn model_birth_fixture(name: &str) -> Arc<CompiledSystem> {
        use super::super::archive::ChildSystemDef;
        let mut model = burst_model_system();
        let sys = Arc::make_mut(&mut model);
        sys.emitters.truncate(1);
        sys.emitters[0].emitter = EmitterDef::Instantaneous {
            count: FloatExpr::literal(1.),
            start_time: FloatExpr::literal(0.),
        };
        sys.authored_immediate_single_birth = true;
        sys.path = name.into();
        let RendererDef::Models { models, .. } = &mut sys.renderers[0] else { unreachable!() };
        models[0] = name.into();
        let mut decorative = model.clone();
        let deco = Arc::make_mut(&mut decorative);
        deco.path = "decorative sibling".into();
        deco.renderers = vec![RendererDef::Light {
            omni2: false,
            intensity: FloatExpr::literal(1.),
            radius_scale: FloatExpr::literal(1.),
            falloff: FloatExpr::literal(1.),
            color_blend: Vec3::ONE,
        }];
        let mut root = burst_model_system();
        let r = Arc::make_mut(&mut root);
        r.renderers.clear();
        r.emitters.clear();
        r.children = [decorative, model].into_iter().map(|system| ChildSystemDef {
            system, delay: 0., end_cap: false, authored_immediate_edge: true,
        }).collect();
        root
    }

    fn fill_to(sim: &mut ParticleSimWorld, desired: usize) {
        let fill = fill_system();
        let mut left = desired;
        let mut id = 1;
        while left > 0 {
            let mut inst = EffectInstance::new(id, 17, fill.clone(), sim.frame_counter);
            inst.step_instance(0.02, &mut left);
            sim.instances.insert(id, inst);
            id += 1;
        }
    }

    fn manager_for(shot: &mut Projectile, id: u64) -> NativeParticleInstance {
        shot.appearance.particle = ProjectileParticle::Native(id);
        NativeParticleInstance {
            id,
            resource: 17,
            start_tick: shot.visible_since + 4,
            stop_tick: None,
            released: false,
            visible: true,
            tint: None,
            points: Vec::new(),
        }
    }

    #[test]
    fn exact_handoff_keeps_emission_under_adversarial_ordinary_order() {
        for focus in [false, true] {
            for (transfer, left) in [(false, 1), (true, 1), (true, 0)] {
                let mut sim = ParticleSimWorld::default();
                let mut shot = test_shot(41);
                let graph = burst_model_system();
                let dt = sim.begin_frame(0.02);
                if transfer {
                    sim.sync_projectile_instance(&shot, 17, 0., &[], focus, || Some(graph.clone()));
                }
                sim.step_all(dt, focus);
                let dt = sim.begin_frame(0.04);
                let cap = ParticleSimWorld::particle_limit(focus);
                fill_to(&mut sim, cap - left);
                for id in [230, 509] {
                    sim.sync_instance_with(id, 17, 0., false, true, None, 1., &[], focus, false,
                        || Some(graph.clone()));
                }
                // Choose the LAST of two identical contenders in the actual table.
                // No fixed seed, repeated attempts or assumed iteration order.
                let competitors = |sim: &ParticleSimWorld| sim.instances.keys().copied()
                    .filter(|&id| id == 230 || id == 509).collect::<Vec<_>>();
                let pair = competitors(&sim);
                let native = manager_for(&mut shot, pair[1]);
                sim.watch_emission_budget(Some(native.id));
                assert!(sim.sync_claimed_native(&native, &shot, 0., focus, || unreachable!()));
                assert_eq!(competitors(&sim), pair);
                sim.step_all(dt, focus);
                let trace = sim.emission_budget_trace().unwrap();
                assert_eq!((trace.opening, trace.reserved), (left, 0));
                assert_eq!(sim.instances[&pair[1]].particle_count(), if transfer { left } else { 0 });
                assert_eq!(sim.instances[&pair[0]].particle_count(), if transfer { 0 } else { left });
                if transfer {
                    assert_eq!(trace.flights, [(native.id, left, 0)]);
                    assert!(trace.ordinary_step.is_none());
                } else {
                    assert!(trace.flights.is_empty());
                    assert!(matches!(trace.ordinary_step, Some((_, 0, 0))));
                }
                assert_eq!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>(), cap);
                assert_eq!(sim.visible_instances().filter(|x| x.id == native.id).count(), 1);
            }
        }
    }

    #[test]
    fn transferred_order_follows_the_original_flight_and_expires_on_claim_gaps() {
        for case in 0..12 {
            let mut sim = ParticleSimWorld::default();
            let graph = burst_model_system();
            let mut shot = test_shot(51);
            let earlier = test_shot(42);
            let later = test_shot(69);
            let key = ParticleSimWorld::projectile_instance_id;
            let dt = sim.begin_frame(0.02);
            sim.sync_projectile_instance(&shot, 17, 0., &[], false, || Some(graph.clone()));
            sim.step_all(dt, false);
            let dt = sim.begin_frame(0.04);
            let mut native = manager_for(&mut shot, 251);
            if case == 1 { sim.instances.get_mut(&key(&shot)).unwrap().stopped = true; }
            if case == 2 { sim.instances.get_mut(&key(&shot)).unwrap().visible = false; }
            if case == 3 { sim.begin_frame(0.06); }
            if case == 4 { shot.serial += 1; }
            if case == 5 { shot.visible_since += 1; }
            if case == 6 { native.resource += 1; }
            assert!(sim.sync_claimed_native(&native, &shot, 0., false, || Some(graph.clone())));
            if (1..=6).contains(&case) {
                assert!(sim.instances[&native.id].emission_handoff.is_none());
                continue;
            }
            for sample in [&later, &earlier] {
                sim.sync_projectile_instance(sample, 17, 0., &[], false, || Some(graph.clone()));
            }
            sim.watch_emission_budget(Some(native.id));
            sim.step_all(dt, false);
            let trace = sim.emission_budget_trace().unwrap();
            let order: Vec<_> = trace.flights.iter().map(|x| x.0).collect();
            assert_eq!(order, [key(&earlier), native.id, key(&later)]);
            assert_eq!(sim.sampled_projectiles, [key(&earlier), key(&later)]);
            assert!(sim.instances[&native.id].projectile_visible_since.is_none());
            sim.begin_frame(0.06);
            match case {
                7 => shot.serial += 1,
                8 => shot.visible_since += 1,
                9 => native.start_tick += 1,
                10 => { sim.begin_frame(0.08); }
                11 => {
                    sim.sync_instance_with(native.id, 17, 0., false, true, None, 1., &[], false,
                        false, || unreachable!());
                    sim.begin_frame(0.08);
                }
                _ => {}
            }
            assert!(sim.sync_claimed_native(&native, &shot, 0., false, || unreachable!()));
            let inst = &sim.instances[&native.id];
            assert_eq!(inst.inherited_emission_order(sim.frame_counter), (case == 0).then(|| key(&shot)));
        }
    }

    #[test]
    fn projectile_model_birth_keeps_a_slot_through_sync_prewarm_and_earlier_emission() {
        for (focus, id, resource, path) in [
            (false, ABILITY_BULLET_INDICES.start + 9, 17, "fixture model A"),
            (true, ABILITY_BULLET_INDICES.start + 12, 2345, "renamed model B"),
        ] {
            for prewarm_pressure in [false, true] {
                let mut sim = ParticleSimWorld::default();
                let dt = sim.begin_frame(1. / 64.);
                let cap = ParticleSimWorld::particle_limit(focus);
                fill_to(&mut sim, cap - if prewarm_pressure { 59 } else { 7 });
                let root = model_birth_fixture(path);
                let mut sample = test_shot(id);
                sample.appearance.particle = ProjectileParticle::Fallback(resource);
                for _ in 0..2 {
                    sim.reserve_projectile_model_birth(&sample, |id| {
                        assert_eq!(id, resource);
                        model_bootstrap_leaf(&root)
                            .filter(|&(_, model)| model == path)
                            .map(|(subsystem, _)| subsystem)
                    });
                }
                assert_eq!(sim.model_birth_slots.len(), 1, "duplicate cannot keep two slots");
                if prewarm_pressure {
                    // Without protection the aged native burst spends all 59 free slots.
                    sim.sync_instance_with(31, 99, 0.1, false, true, None, 1., &[], focus, false,
                        || Some(fill_system()));
                    assert_eq!(sim.sync_particles, Some(cap - 59));
                    assert_eq!(sim.deferred_prewarms.len(), 1);
                } else {
                    // Older sampled effects consume the seven available slots without protection.
                    for (offset, emit) in [(0, 6.), (1, 1.)] {
                        let older = test_shot(ABILITY_BULLET_INDICES.start + offset);
                        let mut graph = burst_model_system();
                        let branch = Arc::make_mut(&mut graph);
                        branch.emitters.truncate(1);
                        branch.emitters[0].emitter = EmitterDef::Instantaneous {
                            count: FloatExpr::literal(emit), start_time: FloatExpr::literal(0.),
                        };
                        sim.sync_projectile_instance(&older, 111, 0., &[], focus, || Some(graph));
                    }
                }
                let id = ParticleSimWorld::projectile_instance_id(&sample);
                sim.sync_projectile_instance(&sample, resource, 0., &[], focus, || Some(root.clone()));
                sim.step_all(dt, focus);
                let inst = &sim.instances[&id];
                assert!(sim.deferred_prewarms.is_empty());
                if prewarm_pressure {
                    assert_eq!(sim.instances[&31].particle_count(), 58);
                }
                let idx = model_bootstrap_leaf(&root).expect("exact unique authored leaf").0;
                assert_eq!(inst.subsystems[idx].emitted_total, 1);
                assert_eq!(inst.subsystems[idx].particles.len(), 1);
                assert_eq!(inst.subsystems[idx - 1].emitted_total, 0,
                    "earlier sibling may not spend the last reserved slot");
                assert_eq!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>(), cap);

                sim.begin_frame(2. / 64.);
                sim.reserve_projectile_model_birth(&sample, |_| panic!("already alive"));
                assert!(sim.model_birth_slots.is_empty(), "same lifetime must not reserve again");
            }
        }
    }

    fn finite_prewarm_system() -> Arc<CompiledSystem> {
        let mut ordinary = burst_model_system();
        let graph = Arc::make_mut(&mut ordinary);
        graph.emitters.truncate(1);
        graph.emitters[0].emitter = EmitterDef::Continuous {
            rate: FloatExpr::literal(24.),
            duration: FloatExpr::literal(0.05),
            start_time: FloatExpr::literal(0.),
        };
        ordinary
    }

    #[test]
    fn model_born_during_aged_prewarm_releases_slot_before_the_next_prewarm() {
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(1. / 64.);
        fill_to(&mut sim, MAX_TOTAL_PARTICLES_GRID - 2);
        let mut model = model_birth_fixture("deferred model");
        Arc::make_mut(&mut Arc::make_mut(&mut model).children[0].system).emitters.clear();
        let sample = test_shot(ABILITY_BULLET_INDICES.start);
        sim.reserve_projectile_model_birth(&sample, |_| model_bootstrap_leaf(&model).map(|(index, _)| index));
        assert_eq!(sim.model_birth_slots.len(), 1);
        sim.sync_projectile_instance(&sample, 17, 0.05, &[], false, || Some(model.clone()));
        const ORDINARY: u64 = 20_000;
        sim.sync_instance_with(ORDINARY, 155, 0.05, false, true, None, 1., &[],
            false, false, || Some(finite_prewarm_system()));
        assert_eq!(sim.deferred_prewarms.len(), 2);
        sim.step_all(dt, false);
        let id = ParticleSimWorld::projectile_instance_id(&sample);
        let model_index = model_bootstrap_leaf(&model).expect("exact leaf").0;
        assert_eq!(sim.instances[&id].subsystems[model_index].emitted_total, 1);
        assert_eq!(sim.instances[&ORDINARY].subsystems[0].emitted_total, 1);
        assert_eq!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>(),
            MAX_TOTAL_PARTICLES_GRID);
    }

    #[test]
    fn denied_projected_birth_cannot_erase_an_ordinary_finite_prewarm() {
        for (focus, limit, slots) in [
            (false, MAX_TOTAL_PARTICLES_GRID, MAX_ACTIVE_INSTANCES_GRID),
            (true, MAX_TOTAL_PARTICLES_FOCUS, MAX_ACTIVE_INSTANCES_FOCUS),
        ] {
            for predict_model in [false, true] {
                let mut sim = ParticleSimWorld::default();
                let dt = sim.begin_frame(1. / 64.);
                fill_to(&mut sim, limit - 1);
                let fill = fill_system();
                for id in (sim.instances.len() as u64 + 1)..slots as u64 {
                    sim.instances.insert(id, EffectInstance::new(id, 17, fill.clone(), sim.frame_counter));
                }
                assert_eq!(sim.instances.len(), slots - 1);
                let model = model_birth_fixture("authorized archetype");
                let sample = test_shot(ABILITY_BULLET_INDICES.start);
                if predict_model {
                    sim.reserve_projectile_model_birth(&sample, |_| model_bootstrap_leaf(&model).map(|(subsystem, _)| subsystem));
                    assert_eq!(sim.model_birth_slots.len(), 1);
                }
                const ORDINARY: u64 = 20_000;
                sim.sync_instance_with(ORDINARY, 155, 0.05, false, true, None, 1., &[],
                    focus, false, || Some(finite_prewarm_system()));
                assert_eq!(sim.instances.len(), slots);
                assert_eq!(sim.projectile_slot(), None, "no existing visible effect is reclaimable");
                sim.sync_projectile_instance(&sample, 17, 0., &[], focus, || {
                    panic!("full protected cap must not load this flight")
                });
                assert_eq!(sim.deferred_prewarms.len(), usize::from(predict_model));
                sim.step_all(dt, focus);
                let id = ParticleSimWorld::projectile_instance_id(&sample);
                assert!(!sim.instances.contains_key(&id));
                let sub = &sim.instances[&ORDINARY].subsystems[0];
                assert_eq!(sub.emitted_total, 1, "do not skip the finite .05s early emitter before dt");
                assert_eq!(sub.particles.len(), 1);
                assert!((sub.age - (0.05 + dt)).abs() < 1e-6);
                assert_eq!(sim.instances.values().map(EffectInstance::particle_count).sum::<usize>(), limit);
                assert!(sim.model_birth_slots.is_empty() && sim.deferred_prewarms.is_empty());
            }
        }
    }

    #[test]
    fn model_birth_reservation_rejects_ambiguous_stale_or_unready_predictions() {
        for case in 0..8 {
            let mut root = model_birth_fixture("candidate");
            let mut sim = ParticleSimWorld::default();
            let dt = sim.begin_frame(1. / 64.);
            let mut sample = test_shot(ABILITY_BULLET_INDICES.start);
            let sys = Arc::make_mut(&mut root);
            match case {
                1 => sys.children[1].delay = 0.0625,
                2 => sys.children.push(sys.children[1].clone()),
                3 => Arc::make_mut(&mut sys.children[1].system).authored_immediate_single_birth = false,
                4 => sample.appearance.model = Some(88),
                _ => {}
            }
            sim.reserve_projectile_model_birth(
                &sample,
                |_| (case != 5 && case != 6).then(|| model_bootstrap_leaf(&root))
                    .flatten().map(|(subsystem, _)| subsystem),
            );
            assert_eq!(sim.model_birth_slots.len(), usize::from(matches!(case, 0 | 7)));
            // A reservation that fails to admit or is superseded by a new life
            // must be returned to ordinary emission on this same step.
            fill_to(&mut sim, MAX_TOTAL_PARTICLES_GRID - 1);
            if case == 0 {
                // An authorized projection that cannot load must not strand the token.
                sim.sync_projectile_instance(&sample, 17, 0., &[], false, || None);
                sim.sync_instance_with(31, 99, 0., false, true, None, 1., &[], false, false,
                    || Some(fill_system()));
            }
            if case == 7 {
                sample.visible_since += 1;
                sim.sync_projectile_instance(&sample, 17, 0., &[], false, || Some(root.clone()));
            }
            sim.step_all(dt, false);
            assert!(sim.model_birth_slots.is_empty());
            if case == 0 {
                assert_eq!(sim.instances[&31].particle_count(), 1);
            }
            if case == 7 {
                let id = ParticleSimWorld::projectile_instance_id(&sample);
                let idx = model_bootstrap_leaf(&root).expect("exact leaf").0;
                let inst = &sim.instances[&id];
                assert_eq!(inst.subsystems[idx].emitted_total, 0, "stale reservation reached another lifetime");
                assert_eq!(inst.subsystems[idx - 1].emitted_total, 1);
            }
            sim.reset_discontinuity();
            assert!(sim.model_birth_slots.is_empty());
        }
    }

    #[test]
    fn projectile_admission_shares_the_last_emission_slots_in_draw_order() {
        use crate::match_state::particles::WORLD_PARTICLE_SYSTEM_TAG as WORLD;
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(0.02);
        let fill = fill_system();
        let mut remaining = MAX_TOTAL_PARTICLES_GRID - 2;
        for id in 1..=4 {
            let mut inst = EffectInstance::new(id, 17, fill.clone(), sim.frame_counter);
            inst.step_instance(dt, &mut remaining);
            sim.instances.insert(id, inst);
        }
        assert_eq!(remaining, 0);
        for id in [WORLD, 12, 11] {
            let mut inst = EffectInstance::new(id, 17, burst_model_system(), sim.frame_counter);
            if id != WORLD {
                inst.bind_projectile(id as i32, 10);
            }
            sim.instances.insert(id, inst);
        }
        sim.step_all(dt, false);
        let mut visible = sim.visible_instances();
        assert_eq!(visible.next().unwrap().id, 11);
        assert_eq!(visible.next().unwrap().id, 12);
        assert_eq!(sim.instances[&11].subsystems[0].particles.len(), 2);
        assert!(!sim.instances[&12].has_live_particles());
        assert!(!sim.instances[&WORLD].has_live_particles());
        let total: usize = sim
            .visible_instances()
            .flat_map(|i| &i.subsystems)
            .map(|s| s.particles.len())
            .sum();
        assert_eq!(total, MAX_TOTAL_PARTICLES_GRID);
    }

    #[test]
    fn only_projected_bullet_models_retire_with_the_sample_even_when_paused() {
        let def = burst_model_system();
        let mut sim = ParticleSimWorld::default();
        let dt = sim.begin_frame(0.02);
        // Same model graph on a projected bullet, a network projectile and a native effect.
        for (id, index) in [
            (1, Some(ABILITY_BULLET_INDICES.start)),
            (2, Some(ABILITY_BULLET_INDICES.start - 1)),
            (3, None),
        ] {
            let mut inst = EffectInstance::new(id, 17, def.clone(), sim.frame_counter);
            if let Some(index) = index {
                inst.bind_projectile(index, 10);
            }
            sim.instances.insert(id, inst);
        }
        sim.step_all(dt, false);
        for inst in sim.instances.values() {
            assert!(inst.has_live_particles() && sim.should_draw_models(inst));
        }

        // First rebuild at the same clock, then let all three soft-stop.
        for clock in [0.02, 0.04] {
            let dt = sim.begin_frame(clock);
            sim.step_all(dt, false);
            for id in 1..=3 {
                let inst = &sim.instances[&id];
                assert!(inst.visible && inst.has_live_particles());
                assert_eq!(inst.stopped, dt > 0.0);
                assert_eq!(sim.should_draw_models(inst), id != 1);
            }
        }
    }
}

#[cfg(test)]
mod projectile_visibility_tests {
    use super::*;

    #[test]
    fn old_trail_is_not_reused_when_an_entity_reenters_with_same_serial() {
        let mut sim = ParticleSimWorld::default();
        let id = 0x4000_0000_0012_3400;
        let resource = 17;
        let mut old = EffectInstance::new(
            id,
            resource,
            Arc::new(CompiledSystem {
                path: "test".into(),
                max_particles: 1,
                constant_color: Vec3::ONE,
                constant_normal: Vec3::Z,
                constant_radius: 1.0,
                constant_alpha: 1.0,
                constant_lifespan: 4.0,
                constant_rotation_deg: 0.0,
                constant_rot_speed_deg: 0.0,
                constant_sequence: 0,
                constant_second_sequence: 0,
                screen_space: false,
                has_ropes: false,
                drives_control_points: false,
                authored_immediate_single_birth: false,
                group: 0,
                per_child: Vec::new(),
                pre_emission: Vec::new(),
                emitters: Vec::new(),
                initializers: Vec::new(),
                operators: Vec::new(),
                forces: Vec::new(),
                distances: Vec::new(),
                rope: None,
                renderers: Vec::new(),
                children: Vec::new(),
            }),
            1,
        );
        old.projectile_visible_since = Some(10);
        sim.instances.insert(id, old);
        sim.retire_stale_projectile(id, resource, 10);
        assert!(sim.instances.contains_key(&id));
        sim.retire_stale_projectile(id, resource, 12);
        assert!(!sim.instances.contains_key(&id));
    }
}
