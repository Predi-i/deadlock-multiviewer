use std::{collections::HashMap, sync::Arc};

use bevy::math::{Quat, Vec3};

use super::{
    archive::{
        CompiledSystem, EmitterDef, InitDef, MAX_SIM_PARTICLES, OpDef, VpkParticleArchive,
    },
    expr::{EvalCtx, Rng, SetMethod},
};
use crate::match_state::particles::ControlPointSample;

const MAX_ACTIVE_INSTANCES_FOCUS: usize = 160;
const MAX_ACTIVE_INSTANCES_GRID: usize = 80;
const MAX_TOTAL_PARTICLES_FOCUS: usize = 2400;
const MAX_TOTAL_PARTICLES_GRID: usize = 1024;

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
    pub(crate) color: Vec3,
    pub(crate) initial_color: Vec3,
    pub(crate) rotation: f32,
    pub(crate) rot_speed: f32,
    pub(crate) trail_length: f32,
    pub(crate) sequence: u32,
    pub(crate) yaw_flip: bool,
    pub(crate) seq_index: u32,
    pub(crate) seq_total: u32,
    pub(crate) lock_offset: Vec3,
    pub(crate) lock_cp: Option<u8>,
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

    fn get_scalar(&self, field: u32) -> f32 {
        match field {
            1 => self.lifetime,
            3 => self.radius,
            4 => self.rotation,
            5 => self.rot_speed,
            7 => self.alpha,
            8 => self.age,
            9 => self.sequence as f32,
            10 => self.trail_length,
            16 => self.alpha2,
            _ => 0.0,
        }
    }

    fn get_initial_scalar(&self, field: u32) -> f32 {
        match field {
            1 => self.lifetime,
            3 => self.initial_radius,
            4 => self.rotation,
            5 => self.rot_speed,
            7 => self.initial_alpha,
            8 => self.age,
            9 => self.sequence as f32,
            10 => self.trail_length,
            16 => self.alpha2,
            _ => 0.0,
        }
    }

    fn set_scalar(&mut self, field: u32, value: f32, method: SetMethod, is_init: bool) {
        if !value.is_finite() {
            return;
        }
        let init = self.get_initial_scalar(field);
        let cur = self.get_scalar(field);
        let v = method.apply(init, cur, value);
        match field {
            1 => self.lifetime = v.clamp(0.02, 30.0),
            3 => {
                self.radius = v.clamp(0.0, 4000.0);
                if is_init {
                    self.initial_radius = self.radius;
                }
            }
            4 => self.rotation = v,
            5 => self.rot_speed = v,
            7 => {
                self.alpha = v.clamp(0.0, 2.0);
                if is_init {
                    self.initial_alpha = self.alpha;
                }
            }
            9 => self.sequence = v.max(0.0) as u32,
            10 => self.trail_length = v.clamp(0.01, 10.0),
            16 => self.alpha2 = v.clamp(0.0, 2.0),
            _ => {}
        }
    }

    fn set_vec(&mut self, field: u32, value: Vec3, method: SetMethod, is_init: bool) {
        if !value.is_finite() {
            return;
        }
        match field {
            0 => self.pos = method.apply_vec(self.pos, self.pos, value),
            6 => {
                let c = method.apply_vec(self.initial_color, self.color, value);
                self.color = c.clamp(Vec3::ZERO, Vec3::splat(4.0));
                if is_init {
                    self.initial_color = self.color;
                }
            }
            21 => {
                let n = method.apply_vec(self.normal, self.normal, value);
                if n.length_squared() > 1e-6 {
                    self.normal = n.normalize();
                }
            }
            _ => {}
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
    pub(crate) particles: Vec<SimParticle>,
    rng: Rng,
}

impl SubSystemState {
    fn new(def: Arc<CompiledSystem>, delay: f32, end_cap: bool, seed: u32) -> Self {
        let mut burst_fired = Vec::new();
        let mut cont_accum = Vec::new();
        for e in &def.emitters {
            match e {
                EmitterDef::Instantaneous { .. } => burst_fired.push(false),
                EmitterDef::Continuous { .. } => cont_accum.push(0.0),
            }
        }
        Self {
            def,
            delay,
            end_cap,
            age: 0.0,
            endcap_age: 0.0,
            emitted_total: 0,
            burst_fired,
            cont_accum,
            particles: Vec::new(),
            rng: Rng::new(seed),
        }
    }

    fn step(
        &mut self,
        dt: f32,
        stopped: bool,
        cp_positions: &[Vec3; 64],
        cp_rotations: &[Quat; 64],
        cp_forwards: &[Vec3; 64],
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

        // 1. Emit new particles (if not stopped, or if this is an endcap child)
        let can_emit = !stopped || self.end_cap;
        if can_emit && *budget_remaining > 0 && self.particles.len() < self.def.max_particles {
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
                particle_color: self.def.constant_color,
                particle_radius: self.def.constant_radius,
                particle_alpha: self.def.constant_alpha,
                particle_rotation: 0.0,
                particle_rot_speed: 0.0,
                cp_positions,
                cp_forwards,
            };
            for emitter in &self.def.emitters {
                match emitter {
                    EmitterDef::Instantaneous { count, start_time } => {
                        let start = start_time.eval(&base_ctx, &mut self.rng).max(0.0);
                        if !self.burst_fired[inst_idx] && local_age >= start {
                            self.burst_fired[inst_idx] = true;
                            let n = count.eval(&base_ctx, &mut self.rng).round().max(0.0) as u32;
                            to_spawn = to_spawn.saturating_add(n);
                        }
                        inst_idx += 1;
                    }
                    EmitterDef::Continuous {
                        rate,
                        duration,
                        start_time,
                    } => {
                        let start = start_time.eval(&base_ctx, &mut self.rng).max(0.0);
                        let dur = duration.eval(&base_ctx, &mut self.rng);
                        let active =
                            local_age >= start && (dur <= 0.0 || local_age <= start + dur);
                        if active {
                            let r = rate.eval(&base_ctx, &mut self.rng).clamp(0.0, 400.0);
                            self.cont_accum[cont_idx] += r * dt;
                            let n = self.cont_accum[cont_idx].floor() as u32;
                            self.cont_accum[cont_idx] -= n as f32;
                            to_spawn = to_spawn.saturating_add(n);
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
                );
                self.particles.push(p);
                *budget_remaining = budget_remaining.saturating_sub(1);
            }
        }

        // 2. Step operators and decay
        let has_decay = self.def.operators.iter().any(|op| matches!(op, OpDef::Decay));
        let alpha_decay_min = self.def.operators.iter().find_map(|op| match op {
            OpDef::AlphaDecay { min_alpha } => Some(*min_alpha),
            _ => None,
        });
        let endcap_decay_time = self.def.operators.iter().find_map(|op| match op {
            OpDef::EndCapTimedDecay { decay_time } => Some(*decay_time),
            _ => None,
        });

        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.prev_pos = p.pos;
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
            if stopped {
                if let Some(d) = endcap_decay_time {
                    if self.endcap_age >= d {
                        kill = true;
                    }
                } else if !has_decay && self.endcap_age >= 0.5 {
                    kill = true;
                }
            }
            if kill {
                self.particles.swap_remove(i);
                continue;
            }

            let p_num_norm = if p.seq_total > 1 {
                (p.seq_index % p.seq_total) as f32 / (p.seq_total - 1) as f32
            } else {
                0.0
            };

            for op in &self.def.operators {
                match op {
                    OpDef::Decay | OpDef::EndCapTimedDecay { .. } => {}
                    OpDef::LerpEndCapScalar {
                        field,
                        output,
                        lerp_time,
                    } => {
                        if stopped && *lerp_time > 1e-4 {
                            let t = (self.endcap_age / *lerp_time).clamp(0.0, 1.0);
                            let init = p.get_initial_scalar(*field);
                            let v = init + (*output - init) * t;
                            p.set_scalar(*field, v, SetMethod::Set, false);
                        }
                    }
                    OpDef::BasicMovement { gravity, drag } => {
                        p.vel += *gravity * dt;
                        if *drag > 0.0 {
                            let damp = (1.0 - *drag * dt).max(0.0);
                            p.vel *= damp;
                        }
                        p.pos += p.vel * dt;
                    }
                    OpDef::PositionLock { cp, lock_rotation } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let target = if *lock_rotation {
                            cp_positions[cp_idx] + cp_rotations[cp_idx] * p.lock_offset
                        } else {
                            cp_positions[cp_idx] + p.lock_offset
                        };
                        p.pos = target;
                    }
                    OpDef::LockToBone { cp } => {
                        let cp_idx = (*cp).min(63) as usize;
                        p.pos = cp_positions[cp_idx] + p.lock_offset;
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
                        p.radius = (p.initial_radius * scale).max(0.0);
                    }
                    OpDef::FadeInSimple { fade_in_time } => {
                        if *fade_in_time > 1e-4 && age_norm < *fade_in_time {
                            p.alpha = p.initial_alpha * (age_norm / *fade_in_time).clamp(0.0, 1.0);
                        }
                    }
                    OpDef::FadeOutSimple { fade_out_time } => {
                        let start = (1.0 - *fade_out_time).clamp(0.0, 1.0);
                        if *fade_out_time > 1e-4 && age_norm > start {
                            let frac = ((age_norm - start) / *fade_out_time).clamp(0.0, 1.0);
                            p.alpha = p.alpha.min(p.initial_alpha * (1.0 - frac));
                        }
                    }
                    OpDef::FadeIn {
                        fade_in_time,
                        proportional,
                    } => {
                        let t = if *proportional {
                            age_norm
                        } else {
                            p.age
                        };
                        if *fade_in_time > 1e-4 && t < *fade_in_time {
                            p.alpha = p.initial_alpha * (t / *fade_in_time).clamp(0.0, 1.0);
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
                            p.alpha = p.alpha.min(p.initial_alpha * (1.0 - frac));
                        }
                    }
                    OpDef::AlphaDecay { .. } => {}
                    OpDef::LerpScalar {
                        field,
                        output,
                        start_time,
                        end_time,
                    } => {
                        let span = (*end_time - *start_time).max(1e-5);
                        let t = ((age_norm - *start_time) / span).clamp(0.0, 1.0);
                        let init = p.get_initial_scalar(*field);
                        let v = init + (*output - init) * t;
                        p.set_scalar(*field, v, SetMethod::Set, false);
                    }
                    OpDef::FadeAndKill {
                        start_fade_in,
                        end_fade_in,
                        start_fade_out,
                        end_fade_out,
                        start_alpha,
                        end_alpha,
                    } => {
                        if age_norm < *end_fade_in && *end_fade_in > *start_fade_in {
                            let t = ((age_norm - *start_fade_in) / (*end_fade_in - *start_fade_in))
                                .clamp(0.0, 1.0);
                            p.alpha = p.initial_alpha * (*start_alpha + (1.0 - *start_alpha) * t);
                        } else if age_norm > *start_fade_out && *end_fade_out > *start_fade_out {
                            let t = ((age_norm - *start_fade_out)
                                / (*end_fade_out - *start_fade_out))
                                .clamp(0.0, 1.0);
                            p.alpha = p.initial_alpha * (1.0 + (*end_alpha - 1.0) * t);
                        }
                    }
                    OpDef::ColorInterpolate {
                        color_fade,
                        fade_start,
                        fade_end,
                    } => {
                        let span = (*fade_end - *fade_start).max(1e-5);
                        let t = ((age_norm - *fade_start) / span).clamp(0.0, 1.0);
                        p.color = p.initial_color.lerp(*color_fade, t);
                    }
                    OpDef::SpinUpdate => {
                        p.rotation += p.rot_speed * dt;
                    }
                    OpDef::RampScalarLinearSimple {
                        field,
                        rate,
                        start_time,
                        end_time,
                    } => {
                        if age_norm >= *start_time && age_norm <= *end_time {
                            let cur = p.get_scalar(*field);
                            p.set_scalar(*field, cur + *rate * dt, SetMethod::Set, false);
                        }
                    }
                    OpDef::RampScalarLinear {
                        field,
                        rate_min,
                        rate_max,
                        start_time,
                        end_time,
                    } => {
                        if age_norm >= *start_time && age_norm <= *end_time {
                            let rate = 0.5 * (*rate_min + *rate_max);
                            let cur = p.get_scalar(*field);
                            p.set_scalar(*field, cur + rate * dt, SetMethod::Set, false);
                        }
                    }
                    OpDef::SetFloat {
                        field,
                        expr,
                        set_method,
                    } => {
                        let ctx = EvalCtx {
                            collection_age: local_age,
                            particle_age: p.age,
                            particle_age_norm: age_norm,
                            particle_lifetime: p.lifetime,
                            particle_number: p.seq_index,
                            particle_number_norm: p_num_norm,
                            particle_speed: p.vel.length(),
                            particle_pos: p.pos,
                            particle_color: p.color,
                            particle_radius: p.radius,
                            particle_alpha: p.alpha,
                            particle_rotation: p.rotation,
                            particle_rot_speed: p.rot_speed,
                            cp_positions,
                            cp_forwards,
                        };
                        let val = expr.eval(&ctx, &mut self.rng);
                        p.set_scalar(*field, val, *set_method, false);
                    }
                    OpDef::SetVec {
                        field,
                        expr,
                        set_method,
                    } => {
                        let ctx = EvalCtx {
                            collection_age: local_age,
                            particle_age: p.age,
                            particle_age_norm: age_norm,
                            particle_lifetime: p.lifetime,
                            particle_number: p.seq_index,
                            particle_number_norm: p_num_norm,
                            particle_speed: p.vel.length(),
                            particle_pos: p.pos,
                            particle_color: p.color,
                            particle_radius: p.radius,
                            particle_alpha: p.alpha,
                            particle_rotation: p.rotation,
                            particle_rot_speed: p.rot_speed,
                            cp_positions,
                            cp_forwards,
                        };
                        let val = expr.eval(&ctx, &mut self.rng);
                        p.set_vec(*field, val, *set_method, false);
                    }
                    OpDef::ClampScalar { field, min, max } => {
                        let cur = p.get_scalar(*field).clamp(*min, *max);
                        p.set_scalar(*field, cur, SetMethod::Set, false);
                    }
                    OpDef::RotateAroundAxis {
                        cp,
                        rot_axis,
                        rot_rate,
                        local_space,
                    } => {
                        let cp_idx = (*cp).min(63) as usize;
                        let center = cp_positions[cp_idx];
                        let axis = if *local_space {
                            (cp_rotations[cp_idx] * *rot_axis).normalize_or_zero()
                        } else {
                            rot_axis.normalize_or_zero()
                        };
                        if axis.length_squared() > 0.5 {
                            let q = Quat::from_axis_angle(axis, rot_rate.to_radians() * dt);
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
                }
            }
            i += 1;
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
    ) -> SimParticle {
        let mut p = SimParticle {
            pos: cp_positions[0],
            prev_pos: cp_positions[0],
            vel: Vec3::ZERO,
            normal: Vec3::Z,
            rotation_3d: Vec3::ZERO,
            age: 0.0,
            lifetime: self.def.constant_lifespan,
            radius: self.def.constant_radius,
            initial_radius: self.def.constant_radius,
            alpha: self.def.constant_alpha,
            initial_alpha: self.def.constant_alpha,
            alpha2: 1.0,
            color: self.def.constant_color,
            initial_color: self.def.constant_color,
            rotation: 0.0,
            rot_speed: 0.0,
            trail_length: 0.1,
            sequence: 0,
            yaw_flip: false,
            seq_index,
            seq_total: batch_count,
            lock_offset: Vec3::ZERO,
            lock_cp: None,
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
                particle_color: p.color,
                particle_radius: p.radius,
                particle_alpha: p.alpha,
                particle_rotation: p.rotation,
                particle_rot_speed: p.rot_speed,
                cp_positions,
                cp_forwards,
            };
            match init {
                InitDef::InitFloat {
                    field,
                    expr,
                    set_method,
                } => {
                    let v = expr.eval(&ctx, &mut self.rng);
                    p.set_scalar(*field, v, *set_method, true);
                }
                InitDef::InitVec {
                    field,
                    expr,
                    set_method,
                } => {
                    let v = expr.eval(&ctx, &mut self.rng);
                    p.set_vec(*field, v, *set_method, true);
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
                    let offset = dir * r * *distance_bias;
                    p.pos = cp_positions[cp_idx] + offset;
                    p.lock_cp = Some(*cp);
                    p.lock_offset = offset;

                    let s_min = speed_min.eval(&ctx, &mut self.rng);
                    let s_max = speed_max.eval(&ctx, &mut self.rng);
                    let radial_speed = self.rng.range(s_min, s_max);
                    let local_vel = Vec3::new(
                        self.rng.range(local_speed_min.x, local_speed_max.x),
                        self.rng.range(local_speed_min.y, local_speed_max.y),
                        self.rng.range(local_speed_min.z, local_speed_max.z),
                    );
                    p.vel = dir * radial_speed + cp_rotations[cp_idx] * local_vel;
                }
                InitDef::CreateWithinBox { cp, min, max } => {
                    let cp_idx = (*cp).min(63) as usize;
                    let off = Vec3::new(
                        self.rng.range(min.x, max.x),
                        self.rng.range(min.y, max.y),
                        self.rng.range(min.z, max.z),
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
                        let denom = if ppo > 1.0 { ppo } else { batch_count.max(1) as f32 };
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
                        let out_dir = (q * Vec3::new(angle.cos(), angle.sin(), 0.0))
                            .normalize_or_zero();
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
                    let raw = Vec3::new(
                        self.rng.range(offset_min.x, offset_max.x),
                        self.rng.range(offset_min.y, offset_max.y),
                        self.rng.range(offset_min.z, offset_max.z),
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
                    p.rotation = self.rng.range(*deg_min, *deg_max).to_radians();
                }
                InitDef::RandomRotationSpeed { deg_min, deg_max } => {
                    p.rot_speed = self.rng.range(*deg_min, *deg_max).to_radians();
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
                    p.set_scalar(*field, v, *set_method, true);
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
                    let raw = Vec3::new(
                        self.rng.range(min.x, max.x),
                        self.rng.range(min.y, max.y),
                        self.rng.range(min.z, max.z),
                    );
                    if *local_coords {
                        let cp_idx = (*cp).min(63) as usize;
                        p.vel += cp_rotations[cp_idx] * raw;
                    } else {
                        p.vel += raw;
                    }
                }
                InitDef::VelocityRandom { min, max } => {
                    p.vel += Vec3::new(
                        self.rng.range(min.x, max.x),
                        self.rng.range(min.y, max.y),
                        self.rng.range(min.z, max.z),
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
            }
        }
        p.prev_pos = p.pos;
        p
    }
}

pub(crate) struct EffectInstance {
    pub(crate) id: u64,
    pub(crate) resource: u64,
    pub(crate) cp_positions: [Vec3; 64],
    pub(crate) cp_rotations: [Quat; 64],
    pub(crate) cp_forwards: [Vec3; 64],
    pub(crate) visible: bool,
    pub(crate) stopped: bool,
    pub(crate) tint: Vec3,
    pub(crate) scale_override: f32,
    pub(crate) subsystems: Vec<SubSystemState>,
    last_seen_frame: u64,
}

impl EffectInstance {
    fn new(id: u64, resource: u64, root: Arc<CompiledSystem>, frame: u64) -> Self {
        let mut subsystems = Vec::new();
        flatten_subsystems(&root, 0.0, false, (id as u32).wrapping_mul(2654435761), &mut subsystems);
        Self {
            id,
            resource,
            cp_positions: [Vec3::ZERO; 64],
            cp_rotations: [Quat::IDENTITY; 64],
            cp_forwards: [Vec3::X; 64],
            visible: true,
            stopped: false,
            tint: Vec3::ONE,
            scale_override: 1.0,
            subsystems,
            last_seen_frame: frame,
        }
    }

    fn apply_cps(&mut self, cps: &[ControlPointSample]) {
        for cp in cps {
            let idx = cp.index.min(63) as usize;
            self.cp_positions[idx] = Vec3::from_array(cp.position);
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
        }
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
    if !sys.renderers.is_empty() && !sys.screen_space && sys.max_particles > 0 {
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
    frame_counter: u64,
    last_clock: f64,
}

impl ParticleSimWorld {
    pub(crate) fn begin_frame(&mut self, clock_seconds: f64) -> f32 {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let raw_dt = clock_seconds - self.last_clock;
        self.last_clock = clock_seconds;
        if raw_dt < -0.05 || raw_dt > 3.0 {
            // Seek / rewind / jump: reset all instances so they re-prewarm cleanly.
            self.instances.clear();
            return 1.0 / 60.0;
        }
        (raw_dt as f32).clamp(0.0, 0.05)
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
        if let Some(inst) = self.instances.get_mut(&id) {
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
        let max_instances = if focus {
            MAX_ACTIVE_INSTANCES_FOCUS
        } else {
            MAX_ACTIVE_INSTANCES_GRID
        };
        if self.instances.len() >= max_instances {
            return;
        }
        let Some(root) = archive.system_by_id(resource) else {
            return;
        };
        if !root.has_visuals() {
            return;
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
            let steps = ((prewarm / 0.05).ceil() as usize).clamp(1, 10);
            let step_dt = prewarm / steps as f32;
            let mut budget = 256usize;
            for _ in 0..steps {
                for sub in &mut inst.subsystems {
                    sub.step(
                        step_dt,
                        false,
                        &inst.cp_positions,
                        &inst.cp_rotations,
                        &inst.cp_forwards,
                        &mut budget,
                    );
                }
            }
        }
        self.instances.insert(id, inst);
    }

    pub(crate) fn step_all(&mut self, dt: f32, focus: bool) {
        let frame = self.frame_counter;
        let max_particles = if focus {
            MAX_TOTAL_PARTICLES_FOCUS
        } else {
            MAX_TOTAL_PARTICLES_GRID
        };
        let current_total: usize = self
            .instances
            .values()
            .flat_map(|i| i.subsystems.iter())
            .map(|s| s.particles.len())
            .sum();
        let mut budget = max_particles.saturating_sub(current_total);

        if dt > 0.0 {
            for inst in self.instances.values_mut() {
                if inst.last_seen_frame != frame {
                    inst.stopped = true;
                }
                for sub in &mut inst.subsystems {
                    sub.step(
                        dt,
                        inst.stopped,
                        &inst.cp_positions,
                        &inst.cp_rotations,
                        &inst.cp_forwards,
                        &mut budget,
                    );
                }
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
