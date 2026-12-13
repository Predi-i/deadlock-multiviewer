use std::{collections::HashMap, sync::Arc};

use bevy::math::{Quat, Vec3};

use super::{
    archive::{
        CompiledSystem, EmitterDef, EndCapState, ForceDef, InitDef, MAX_SIM_PARTICLES, OpDef,
        PreEmissionDef, ScalarExprOp, VpkParticleArchive,
    },
    expr::{EXTRA_FIELD_COUNT, EvalCtx, Rng, SetMethod, extra_field_slot},
};
use crate::match_state::{
    particles::{ControlPointSample, is_world_particle_system_id},
    projectiles::{ABILITY_BULLET_INDICES, Projectile},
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
            particle_extra: &self.extra_fields,
            cp_positions,
            cp_speeds,
        }
    }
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
        Self {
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
        let zero_extra = [0.0f32; EXTRA_FIELD_COUNT];
        for (idx, pre) in self.def.pre_emission.iter().enumerate() {
            match pre {
                PreEmissionDef::SetSingleControlPointPosition {
                    cp,
                    pos,
                    transform_cp,
                    set_once,
                    endcap,
                } => {
                    if !endcap.is_active(*stopped) {
                        continue;
                    }
                    if *set_once && self.pre_once_done[idx] {
                        continue;
                    }
                    let ctx = EvalCtx {
                        collection_age: local_age,
                        particle_age: 0.0,
                        particle_age_norm: 0.0,
                        particle_lifetime: 1.0,
                        particle_number: self.emitted_total,
                        particle_number_norm: 0.0,
                        particle_speed: 0.0,
                        particle_pos: cp_positions[0],
                        particle_vel: Vec3::ZERO,
                        particle_normal: Vec3::Z,
                        particle_color: self.def.constant_color,
                        particle_radius: self.def.constant_radius,
                        particle_alpha: self.def.constant_alpha,
                        particle_alpha2: 1.0,
                        particle_rotation_deg: 0.0,
                        particle_rot_speed_deg: 0.0,
                        particle_trail_length: 0.1,
                        particle_sequence: self.def.constant_sequence,
                        particle_extra: &zero_extra,
                        cp_positions,
                        cp_speeds,
                    };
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
                    let ctx = EvalCtx {
                        collection_age: local_age,
                        particle_age: 0.0,
                        particle_age_norm: 0.0,
                        particle_lifetime: 1.0,
                        particle_number: self.emitted_total,
                        particle_number_norm: 0.0,
                        particle_speed: 0.0,
                        particle_pos: cp_positions[0],
                        particle_vel: Vec3::ZERO,
                        particle_normal: Vec3::Z,
                        particle_color: self.def.constant_color,
                        particle_radius: self.def.constant_radius,
                        particle_alpha: self.def.constant_alpha,
                        particle_alpha2: 1.0,
                        particle_rotation_deg: 0.0,
                        particle_rot_speed_deg: 0.0,
                        particle_trail_length: 0.1,
                        particle_sequence: self.def.constant_sequence,
                        particle_extra: &zero_extra,
                        cp_positions,
                        cp_speeds,
                    };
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
                    let ctx = EvalCtx {
                        collection_age: local_age,
                        particle_age: 0.0,
                        particle_age_norm: 0.0,
                        particle_lifetime: 1.0,
                        particle_number: self.emitted_total,
                        particle_number_norm: 0.0,
                        particle_speed: 0.0,
                        particle_pos: cp_positions[0],
                        particle_vel: Vec3::ZERO,
                        particle_normal: Vec3::Z,
                        particle_color: self.def.constant_color,
                        particle_radius: self.def.constant_radius,
                        particle_alpha: self.def.constant_alpha,
                        particle_alpha2: 1.0,
                        particle_rotation_deg: 0.0,
                        particle_rot_speed_deg: 0.0,
                        particle_trail_length: 0.1,
                        particle_sequence: self.def.constant_sequence,
                        particle_extra: &zero_extra,
                        cp_positions,
                        cp_speeds,
                    };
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
                    let ctx = EvalCtx {
                        collection_age: local_age,
                        particle_age: 0.0,
                        particle_age_norm: 0.0,
                        particle_lifetime: 1.0,
                        particle_number: self.emitted_total,
                        particle_number_norm: 0.0,
                        particle_speed: 0.0,
                        particle_pos: cp_positions[0],
                        particle_vel: Vec3::ZERO,
                        particle_normal: Vec3::Z,
                        particle_color: self.def.constant_color,
                        particle_radius: self.def.constant_radius,
                        particle_alpha: self.def.constant_alpha,
                        particle_alpha2: 1.0,
                        particle_rotation_deg: 0.0,
                        particle_rot_speed_deg: 0.0,
                        particle_trail_length: 0.1,
                        particle_sequence: self.def.constant_sequence,
                        particle_extra: &zero_extra,
                        cp_positions,
                        cp_speeds,
                    };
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
                    OpDef::NormalLock { cp } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let fwd = cp_forwards[cp_idx];
                        if fwd.length_squared() > 1e-6 {
                            p.normal = p.normal.lerp(fwd, st).normalize_or_zero();
                            if p.normal.length_squared() < 1e-6 {
                                p.normal = fwd;
                            }
                        }
                    }
                    OpDef::SetChildControlPoints { .. } => {}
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
    }

    fn apply_child_control_points(
        &self,
        stopped: bool,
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
            let OpDef::SetChildControlPoints {
                first_cp,
                num_cps,
                set_orientation,
            } = entry.op
            else {
                continue;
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
                InitDef::RandomSequence { min, max } => {
                    let span = max.saturating_sub(*min) + 1;
                    p.sequence = min + (self.rng.next_u32() % span);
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
    created_frame: u64,
    projectile_visible_since: Option<i32>,
    models_require_sample: bool,
    pub(crate) visible: bool,
    pub(crate) stopped: bool,
    pub(crate) destroy_on_missing: bool,
    pub(crate) tint: Vec3,
    pub(crate) scale_override: f32,
    pub(crate) subsystems: Vec<SubSystemState>,
    last_seen_frame: u64,
}

impl EffectInstance {
    fn new(id: u64, resource: u64, root: Arc<CompiledSystem>, frame: u64) -> Self {
        let mut subsystems = Vec::new();
        flatten_subsystems(
            &root,
            0.0,
            false,
            (id as u32).wrapping_mul(2654435761),
            &mut subsystems,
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
            created_frame: frame,
            projectile_visible_since: None,
            models_require_sample: false,
            visible: true,
            stopped: false,
            destroy_on_missing: false,
            tint: Vec3::ONE,
            scale_override: 1.0,
            subsystems,
            last_seen_frame: frame,
        }
    }

    fn bind_projectile(&mut self, entity_index: i32, visible_since: i32) {
        self.projectile_visible_since = Some(visible_since);
        self.models_require_sample = ABILITY_BULLET_INDICES.contains(&entity_index);
    }

    fn apply_cps(&mut self, cps: &[ControlPointSample]) {
        self.sampled_cps = 0;
        for cp in cps {
            let idx = cp.index.min(63) as usize;
            self.sampled_cps |= 1u64 << idx;
            let pos = Vec3::from_array(cp.position);
            self.cp_positions[idx] = pos;
            let q = Quat::from_xyzw(
                cp.orientation[0],
                cp.orientation[1],
                cp.orientation[2],
                cp.orientation[3],
            );
            let q = if q.length_squared() > 1e-6 {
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

    fn step_instance(&mut self, dt: f32, budget: &mut usize) {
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
        for sub in &mut self.subsystems {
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

        for sub in &mut self.subsystems {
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
            sub.apply_child_control_points(
                self.stopped,
                &mut self.cp_positions,
                &mut self.cp_rotations,
                &mut self.cp_forwards,
            );
        }

        self.prev_cp_positions = self.cp_positions;
        self.prev_cp_rotations = self.cp_rotations;
    }

    fn step_frame(&mut self, dt: f32, frame: u64, budget: &mut usize) {
        if self.created_frame == frame {
            // sync_instance prewarmed against this frame's clock. Keep the existing limit
            // on the first additional step; only ongoing instances need full catch-up.
            self.step_instance(dt.min(MAX_INTEGRATION_STEP_SECS), budget);
            return;
        }
        let steps =
            ((dt / MAX_INTEGRATION_STEP_SECS).ceil() as usize).clamp(1, MAX_FRAME_SUBSTEPS);
        if steps == 1 {
            self.step_instance(dt, budget);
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
            self.step_instance(step_dt, budget);
        }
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

fn flatten_subsystems(
    sys: &Arc<CompiledSystem>,
    delay: f32,
    end_cap: bool,
    seed: u32,
    out: &mut Vec<SubSystemState>,
) {
    let has_pre = !sys.pre_emission.is_empty();
    let has_render = !sys.renderers.is_empty() && !sys.screen_space && sys.max_particles > 0;
    let drives_cp = sys.drives_control_points && !sys.screen_space && sys.max_particles > 0;
    if has_pre || has_render || drives_cp {
        out.push(SubSystemState::new(sys.clone(), delay, end_cap, seed));
    }
    for (idx, child) in sys.children.iter().enumerate() {
        let child_seed = seed.wrapping_add((idx as u32 + 1).wrapping_mul(0x9e37_79b9));
        flatten_subsystems(
            &child.system,
            delay + child.delay,
            end_cap || child.end_cap,
            child_seed,
            out,
        );
    }
}

#[derive(Default)]
pub(crate) struct ParticleSimWorld {
    pub(crate) instances: HashMap<u64, EffectInstance>,
    // Spent stops evicted for a projectile: id -> (resource, last sampled frame).
    retired_stops: HashMap<u64, (u64, u64)>,
    sampled_projectiles: Vec<u64>,
    // Count once on the first prewarm, then track admissions until step_all.
    sync_particles: Option<usize>,
    frame_counter: u64,
    last_clock: f64,
}

impl ParticleSimWorld {
    pub(crate) fn begin_frame(&mut self, clock_seconds: f64) -> f32 {
        // A missing sample ends continuity, including on paused or skipped steps.
        self.retired_stops
            .retain(|_, (_, seen)| *seen == self.frame_counter);
        self.sync_particles = None;
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let raw_dt = clock_seconds - self.last_clock;
        self.last_clock = clock_seconds;
        if raw_dt < -0.05 || raw_dt > 3.0 {
            // Seek / rewind / jump: reset all instances so they re-prewarm cleanly.
            self.instances.clear();
            self.retired_stops.clear();
            return 1.0 / 60.0;
        }
        // At the normal 15 Hz Low cadence or 10 FPS cap, a replay interval already
        // exceeds one integration step. Bound recovery after a hitch, not normal playback.
        (raw_dt as f32).clamp(0.0, MAX_REPLAY_FRAME_SECS)
    }

    fn particle_limit(focus: bool) -> usize {
        if focus {
            MAX_TOTAL_PARTICLES_FOCUS
        } else {
            MAX_TOTAL_PARTICLES_GRID
        }
    }

    fn remove_instance(&mut self, id: u64) {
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
            || archive.system_by_id(resource),
        );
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
        let replace = if self.instances.len() >= max_instances {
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
            let steps = ((prewarm / 0.05).ceil() as usize).clamp(1, 10);
            let step_dt = prewarm / steps as f32;
            let total = self.sync_particles.get_or_insert_with(|| {
                self.instances.values().map(EffectInstance::particle_count).sum()
            });
            let mut budget = Self::particle_limit(focus).saturating_sub(*total).min(256);
            let saved_stopped = inst.stopped;
            inst.stopped = false;
            for _ in 0..steps {
                inst.step_instance(step_dt, &mut budget);
            }
            inst.stopped = saved_stopped;
            *total += inst.particle_count();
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

    pub(crate) fn sync_projectile_instance(
        &mut self,
        sample: &Projectile,
        resource: u64,
        age_seconds: f32,
        cps: &[ControlPointSample],
        focus: bool,
        load: impl FnOnce() -> Option<Arc<CompiledSystem>>,
    ) {
        let id = 0x4000_0000_0000_0000u64
            | ((sample.entity_index as u32 as u64) << 32)
            | u64::from(sample.serial);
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

    pub(crate) fn step_all(&mut self, dt: f32, focus: bool) {
        let frame = self.frame_counter;
        let synced = self.sync_particles.take();
        // Share one priority order across emission, texture loading and model draws.
        self.sampled_projectiles.clear();
        let mut current_total = synced.unwrap_or_default();
        for inst in self.instances.values() {
            if inst.sampled_projectile(frame) {
                self.sampled_projectiles.push(inst.id);
            }
            if synced.is_none() {
                current_total += inst.particle_count();
            }
        }
        self.sampled_projectiles.sort_unstable();
        let mut budget = Self::particle_limit(focus).saturating_sub(current_total);

        if dt > 0.0 {
            for id in &self.sampled_projectiles {
                let inst = self.instances.get_mut(id).unwrap();
                inst.step_frame(dt, frame, &mut budget);
            }
            for inst in self.instances.values_mut() {
                if inst.sampled_projectile(frame) {
                    continue;
                }
                if inst.last_seen_frame != frame {
                    if inst.destroy_on_missing {
                        for sub in &mut inst.subsystems {
                            sub.particles.clear();
                        }
                        continue;
                    }
                    inst.stopped = true;
                }
                inst.step_frame(dt, frame, &mut budget);
            }
        }

        self.instances
            .retain(|_, inst| inst.last_seen_frame == frame || inst.has_live_particles());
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
        archive::{EmitterEntry, RendererDef},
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
            screen_space: false,
            has_ropes: false,
            drives_control_points: false,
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
    fn low_cadence_substeps_preserve_cp_speed_and_share_the_particle_budget() {
        let mut inst = EffectInstance::new(1, 1, burst_model_system(), 1);
        let sample = |x, rot: Quat| ControlPointSample {
            index: 0,
            position: [x, 0.0, 0.0],
            orientation: rot.to_array(),
        };
        inst.apply_cps(&[sample(0.0, Quat::IDENTITY)]);
        let final_rotation = Quat::from_rotation_z(1.0);
        inst.apply_cps(&[sample(10.0, final_rotation)]);
        inst.last_seen_frame = 2;

        let mut budget = 3;
        inst.step_frame(0.1, 2, &mut budget);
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
                particle: Some(17),
            },
            position: [1., 2., 3.],
            rotation: None,
            scale: None,
            radius: None,
            width: None,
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
                screen_space: false,
                has_ropes: false,
                drives_control_points: false,
                pre_emission: Vec::new(),
                emitters: Vec::new(),
                initializers: Vec::new(),
                operators: Vec::new(),
                forces: Vec::new(),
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
