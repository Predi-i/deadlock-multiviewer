pub(crate) mod phase;
pub(crate) use phase::Phase;

use crate::{SLOT_COUNT, director::Director, platform::HighResSleeper};
use bevy::{
    camera::visibility::VisibilitySystems,
    input::{
        keyboard::KeyboardInput,
        mouse::{MouseButtonInput, MouseMotion},
    },
    prelude::*,
    transform::TransformSystems,
    window::{CursorMoved, PrimaryWindow, WindowFocused, WindowResized},
};
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

pub(crate) fn dm_profile_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DM_PROFILE").is_some())
}

pub(crate) const DEFAULT_FPS_CAP: u32 = 60;
pub(crate) const MIN_FPS_CAP: u32 = 10;
pub(crate) const MAX_FPS_CAP: u32 = 1000;
pub(crate) const ALL_SLOTS_MASK: u16 = (1u16 << SLOT_COUNT) - 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TileCadence {
    #[default]
    Full,
    Balanced,
    Low,
}

impl TileCadence {
    pub(crate) const ALL: [Self; 3] = [Self::Full, Self::Balanced, Self::Low];

    pub(crate) fn slots_per_frame(self) -> usize {
        match self {
            Self::Full => SLOT_COUNT,
            Self::Balanced => 6,
            Self::Low => 4,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Balanced => "Balanced",
            Self::Low => "Low",
        }
    }

    pub(crate) fn parse_cli(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "balanced" => Some(Self::Balanced),
            "low" => Some(Self::Low),
            _ => None,
        }
    }

    /// Maximum atlas tile resolution allowed for this preset (exact 16:10 multiples of 64x16).
    pub(crate) fn max_tile_size(self) -> UVec2 {
        match self {
            Self::Full => UVec2::new(640, 400),
            Self::Balanced => UVec2::new(384, 240),
            Self::Low => UVec2::new(256, 160),
        }
    }

    /// Skip the 3 HDR bloom passes in Balanced/Low presets (direct filmic tonemap from HDR).
    pub(crate) fn bloom_enabled(self) -> bool {
        matches!(self, Self::Full)
    }

    /// Only allow the separate full-atlas FXAA pass in Full preset.
    pub(crate) fn fxaa_allowed(self) -> bool {
        matches!(self, Self::Full)
    }

    /// Scale Grid preview draw distance with the quality preset so Balanced/Low cull distant
    /// sub-pixel architecture and props.
    pub(crate) fn effective_preview_distance(self, base: f32) -> f32 {
        match self {
            Self::Full => base,
            Self::Balanced => base.min(72.0),
            Self::Low => base.min(56.0),
        }
    }

    #[cfg(test)]
    pub(crate) fn dirty_mask_for_frame(self, frame_index: u64) -> u16 {
        self.dirty_mask_for_active(frame_index, ALL_SLOTS_MASK)
    }

    /// Schedules up to `slots_per_frame()` active slots per frame, avoiding wasted
    /// half-rate rotation in 3v3 Street Brawl (where all 6 active cameras fit in Balanced).
    pub(crate) fn dirty_mask_for_active(self, frame_index: u64, active_mask: u16) -> u16 {
        let count = self.slots_per_frame();
        let active_count = active_mask.count_ones() as usize;
        if active_count == 0 {
            return 0;
        }
        if count >= active_count {
            return active_mask;
        }
        if active_mask == ALL_SLOTS_MASK {
            let groups = SLOT_COUNT / count;
            let group = (frame_index as usize) % groups;
            let start = group * count;
            let mut mask = 0u16;
            for slot in start..(start + count) {
                mask |= 1u16 << slot;
            }
            return mask;
        }
        let mut active_slots = [0usize; SLOT_COUNT];
        let mut n = 0;
        for slot in 0..SLOT_COUNT {
            if (active_mask & (1u16 << slot)) != 0 {
                active_slots[n] = slot;
                n += 1;
            }
        }
        let start = ((frame_index as usize) * count) % n;
        let mut mask = 0u16;
        for i in 0..count {
            let slot = active_slots[(start + i) % n];
            mask |= 1u16 << slot;
        }
        mask
    }
}

#[derive(Resource)]
pub(crate) struct PerformanceSettings {
    pub(crate) fps_cap: Option<u32>,
    pub(crate) cadence: TileCadence,
    pub(crate) bloom_override: Option<bool>,
    pub(crate) particles_enabled: bool,
    pub(crate) tile_max_width_override: Option<u32>,
    pub(crate) draw_distance_override: Option<f32>,
    pub(crate) live_fps: f32,
    pub(crate) tile_pixel_width: f32,
    frame_counter: u64,
    dirty_slot_mask: u16,
    force_all_frames: u8,
}

impl PerformanceSettings {
    pub(crate) fn new(fps_cap: Option<u32>, cadence: TileCadence) -> Self {
        Self {
            fps_cap,
            cadence,
            bloom_override: None,
            particles_enabled: true,
            tile_max_width_override: None,
            draw_distance_override: None,
            live_fps: 0.0,
            tile_pixel_width: 0.0,
            frame_counter: 0,
            dirty_slot_mask: ALL_SLOTS_MASK,
            force_all_frames: 4,
        }
    }

    pub(crate) fn effective_bloom(&self) -> bool {
        self.bloom_override.unwrap_or_else(|| self.cadence.bloom_enabled())
    }

    pub(crate) fn effective_max_tile_size(&self) -> UVec2 {
        match self.tile_max_width_override {
            Some(w) if w <= 256 => UVec2::new(256, 160),
            Some(w) if w <= 384 => UVec2::new(384, 240),
            Some(w) if w <= 512 => UVec2::new(512, 320),
            Some(_) => UVec2::new(640, 400),
            None => self.cadence.max_tile_size(),
        }
    }

    pub(crate) fn effective_preview_distance(&self, base: f32) -> f32 {
        self.draw_distance_override
            .unwrap_or_else(|| self.cadence.effective_preview_distance(base))
    }

    /// Minimum simulation step (seconds) for Grid-mode native particle updates, coupled to both
    /// the cadence preset (`Full=64Hz`, `Balanced=30Hz`, `Low=15Hz`) and any lower `fps_cap`.
    pub(crate) fn particle_sim_step(&self) -> f64 {
        let preset_hz: f64 = match self.cadence {
            TileCadence::Full => 64.0,
            TileCadence::Balanced => 30.0,
            TileCadence::Low => 15.0,
        };
        let hz = match self.fps_cap.filter(|&c| c > 0) {
            Some(cap) => preset_hz.min(f64::from(cap)),
            None => preset_hz,
        };
        1.0 / hz.max(1.0)
    }

    /// Minimum simulation step (seconds) between AG2 hero rig evaluations in Grid mode.
    /// Returns `0.0` on `Full` or whenever `fps_cap` is already at or below the preset's Hz
    /// (preventing phase-beat frame skips at 20-30 FPS caps).
    pub(crate) fn anim_min_step(&self) -> f64 {
        let target_hz = match self.cadence {
            TileCadence::Full => return 0.0,
            TileCadence::Balanced => 30.0,
            TileCadence::Low => 20.0,
        };
        if self.fps_cap.is_some_and(|c| c > 0 && f64::from(c) <= target_hz) {
            return 0.0;
        }
        1.0 / target_hz
    }

    /// Minimum simulation step (seconds) between interpolated Grid objective/unit updates.
    /// Returns `0.0` on `Full` or whenever `fps_cap` is already at or below the preset's Hz.
    pub(crate) fn objectives_min_step(&self) -> f64 {
        let target_hz = match self.cadence {
            TileCadence::Full => return 0.0,
            TileCadence::Balanced => 30.0,
            TileCadence::Low => 15.0,
        };
        if self.fps_cap.is_some_and(|c| c > 0 && f64::from(c) <= target_hz) {
            return 0.0;
        }
        1.0 / target_hz
    }

    pub(crate) fn set_cadence(&mut self, cadence: TileCadence) {
        if self.cadence != cadence {
            self.cadence = cadence;
            self.request_full_refresh();
        }
    }

    pub(crate) fn request_full_refresh(&mut self) {
        self.force_all_frames = self.force_all_frames.max(2);
    }

    pub(crate) fn dirty_slot_mask(&self) -> u16 {
        self.dirty_slot_mask
    }

    #[cfg(test)]
    pub(crate) fn advance_cadence(&mut self, force_all: bool) {
        self.advance_cadence_for_active(force_all, ALL_SLOTS_MASK);
    }

    pub(crate) fn advance_cadence_for_active(&mut self, force_all: bool, active_mask: u16) {
        if force_all || self.force_all_frames > 0 {
            self.force_all_frames = self.force_all_frames.saturating_sub(1);
            self.dirty_slot_mask = ALL_SLOTS_MASK;
        } else {
            let mask = if active_mask == 0 {
                ALL_SLOTS_MASK
            } else {
                active_mask
            };
            self.dirty_slot_mask = self.cadence.dirty_mask_for_active(self.frame_counter, mask);
        }
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }
}

/// Parse a user-typed FPS limit string. `0` or empty disables the cap (`None`).
pub(crate) fn parse_fps_cap(raw: &str) -> Result<Option<u32>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    let value: u32 = trimmed.parse().map_err(|_| "Enter 0 or 10–1000")?;
    if value == 0 {
        return Ok(None);
    }
    if !(MIN_FPS_CAP..=MAX_FPS_CAP).contains(&value) {
        return Err("Enter 0 or 10–1000");
    }
    Ok(Some(value))
}

#[derive(Resource)]
struct FramePacer {
    sleeper: HighResSleeper,
    last_frame: Instant,
    next_deadline: Instant,
    last_interaction: Instant,
    frame_start: Instant,
    post_start: Instant,
    anim_end: Instant,
    xform_end: Instant,
    vis_end: Instant,
    timings: phase::Trace,
    prof_frames: u32,
    prof_update_us: u64,
    prof_anim_us: u64,
    prof_xform_us: u64,
    prof_vis_us: u64,
    prof_late_us: u64,
    prof_total_us: u64,
    last_health_log: Instant,
    work_ms_ema: f32,
    monitor_hz: Option<u32>,
    last_monitor_check: Instant,
    frames_seen: u32,
    gpu_prio_target: Option<crate::platform::GpuSchedulingPriority>,
    gpu_prio_class: Option<u32>,
    gpu_prio_retry_at: Instant,
    gpu_prio_retries: u8,
}

impl Default for FramePacer {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            sleeper: HighResSleeper::new(),
            last_frame: now,
            next_deadline: now,
            last_interaction: now,
            frame_start: now,
            post_start: now,
            anim_end: now,
            xform_end: now,
            vis_end: now,
            timings: phase::Trace::default(),
            prof_frames: 0,
            prof_update_us: 0,
            prof_anim_us: 0,
            prof_xform_us: 0,
            prof_vis_us: 0,
            prof_late_us: 0,
            prof_total_us: 0,
            last_health_log: now,
            work_ms_ema: 0.0,
            monitor_hz: None,
            last_monitor_check: now - Duration::from_secs(10),
            frames_seen: 0,
            gpu_prio_target: None,
            gpu_prio_class: None,
            gpu_prio_retry_at: now,
            gpu_prio_retries: 0,
        }
    }
}

pub(crate) fn register(app: &mut App, initial_fps_cap: Option<u32>, initial_cadence: TileCadence) {
    app.insert_resource(PerformanceSettings::new(initial_fps_cap, initial_cadence))
        .init_resource::<FramePacer>()
        .add_systems(First, mark_frame_start)
        .add_systems(
            PostUpdate,
            (
                mark_post_start.before(bevy::app::AnimationSystems),
                mark_anim_end
                    .after(bevy::app::AnimationSystems)
                    .before(TransformSystems::Propagate),
                mark_xform_end
                    .after(TransformSystems::Propagate)
                    .before(VisibilitySystems::VisibilityPropagate),
                mark_vis_end.after(VisibilitySystems::CheckVisibility),
            ),
        )
        .add_systems(Last, pace_frame);
}

fn mark_frame_start(mut pacer: ResMut<FramePacer>) {
    if dm_profile_enabled() {
        pacer.frame_start = Instant::now();
    }
}

fn mark_post_start(mut pacer: ResMut<FramePacer>) {
    if dm_profile_enabled() {
        pacer.post_start = Instant::now();
    }
}

fn mark_anim_end(mut pacer: ResMut<FramePacer>) {
    if dm_profile_enabled() {
        pacer.anim_end = Instant::now();
    }
}

fn mark_xform_end(mut pacer: ResMut<FramePacer>) {
    if dm_profile_enabled() {
        pacer.xform_end = Instant::now();
    }
}

fn mark_vis_end(mut pacer: ResMut<FramePacer>) {
    if dm_profile_enabled() {
        pacer.vis_end = Instant::now();
    }
}

const IDLE_FPS_CAP: u32 = 10;
const IDLE_GRACE_SECS: f64 = 1.0;

#[allow(clippy::too_many_arguments)]
fn pace_frame(
    mut settings: ResMut<PerformanceSettings>,
    mut pacer: ResMut<FramePacer>,
    director: Option<Res<Director>>,
    bridge: Option<Res<crate::bridge::DeadlockBridge>>,
    ui_settings: Option<Res<crate::operator::UiSettings>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut keys: MessageReader<KeyboardInput>,
    mut mouse_btn: MessageReader<MouseButtonInput>,
    mut mouse_motion: MessageReader<MouseMotion>,
    mut cursor: MessageReader<CursorMoved>,
    mut resized: MessageReader<WindowResized>,
    mut focused: MessageReader<WindowFocused>,
) {
    let now = Instant::now();
    let had_input = keys.read().next().is_some()
        || mouse_btn.read().next().is_some()
        || mouse_motion.read().next().is_some()
        || cursor.read().next().is_some()
        || resized.read().next().is_some()
        || focused.read().next().is_some();
    if had_input {
        pacer.last_interaction = now;
    }
    let profile = dm_profile_enabled();
    let (update_us, anim_us, xform_us, vis_us, late_us) = if profile {
        (
            pacer
                .post_start
                .saturating_duration_since(pacer.frame_start)
                .as_micros() as u64,
            pacer
                .anim_end
                .saturating_duration_since(pacer.post_start)
                .as_micros() as u64,
            pacer
                .xform_end
                .saturating_duration_since(pacer.anim_end)
                .as_micros() as u64,
            pacer
                .vis_end
                .saturating_duration_since(pacer.xform_end)
                .as_micros() as u64,
            now.saturating_duration_since(pacer.vis_end).as_micros() as u64,
        )
    } else {
        (0, 0, 0, 0, 0)
    };
    let settings_open = ui_settings.as_deref().is_some_and(|s| s.open);
    let has_active_feed = director.as_deref().is_some_and(|d| {
        d.timeline.last_tick.is_some()
            || d.active_match.is_some()
            || d.demo_stream.is_some()
            || !d.timeline.rehearsal_frames().is_empty()
    });
    let window_minimized = windows.single().ok().is_some_and(|w| {
        w.resolution.physical_width() == 0 || w.resolution.physical_height() == 0
    });
    let empty_idle = !has_active_feed
        && !settings_open
        && now.saturating_duration_since(pacer.last_interaction).as_secs_f64() >= IDLE_GRACE_SECS;

    let effective_cap = settings.fps_cap.filter(|&c| c > 0).map(|cap| {
        if empty_idle || window_minimized {
            cap.min(IDLE_FPS_CAP)
        } else {
            cap
        }
    });

    // Elevate WDDM GPU scheduling priority only while rendering an active capped preview
    // in a visible window so 99%-GPU foreground Deadlock + HAGS cannot starve our 60 FPS
    // secondary display, while uncapped, minimized, or idle states drop back to Normal.
    pacer.frames_seen = pacer.frames_seen.saturating_add(1);
    if pacer.frames_seen >= 4 {
        let desired = if !empty_idle && !window_minimized && settings.fps_cap.is_some_and(|c| c > 0) {
            crate::platform::GpuSchedulingPriority::Boosted
        } else {
            crate::platform::GpuSchedulingPriority::Normal
        };
        let target_changed = pacer.gpu_prio_target != Some(desired);
        let should_retry = pacer.gpu_prio_class.is_none()
            && pacer.gpu_prio_retries < 4
            && now >= pacer.gpu_prio_retry_at;
        if target_changed || should_retry {
            if target_changed {
                pacer.gpu_prio_retries = 0;
            }
            pacer.gpu_prio_target = Some(desired);
            let applied = crate::platform::set_gpu_scheduling_priority(desired);
            if applied.is_some() {
                if applied != pacer.gpu_prio_class {
                    crate::session_log::info(
                        "GPU_PRIO",
                        &format!(
                            "target={desired:?} class={} ({:?})",
                            crate::platform::gpu_priority_label(applied),
                            applied,
                        ),
                    );
                }
                pacer.gpu_prio_class = applied;
            } else {
                pacer.gpu_prio_retries = pacer.gpu_prio_retries.saturating_add(1);
                pacer.gpu_prio_retry_at = now + Duration::from_secs(1);
            }
        }
    }

    if now.saturating_duration_since(pacer.last_monitor_check).as_secs() >= 2 {
        pacer.last_monitor_check = now;
        pacer.monitor_hz = crate::platform::window_monitor_refresh_hz();
    }

    let fifo_vsync = windows.single().ok().is_some_and(|w| {
        matches!(
            w.present_mode,
            bevy::window::PresentMode::Fifo | bevy::window::PresentMode::AutoVsync
        )
    });
    let paced_by_vsync = fifo_vsync
        && effective_cap.is_some_and(|cap| {
            pacer
                .monitor_hz
                .is_some_and(|hz| hz <= cap.saturating_add(2))
        });

    if let Some(cap) = effective_cap
        && !paced_by_vsync
    {
        let interval = Duration::from_secs_f64(1.0 / f64::from(cap));
        let target = pacer.next_deadline + interval;
        let deadline = if target > now {
            target
        } else {
            now
        };
        if deadline > now {
            pacer.sleeper.sleep_until(deadline);
        }
        let after = Instant::now();
        // Reset phase if we fell more than one full interval behind so we never burst frames.
        pacer.next_deadline = if after > deadline + interval {
            after
        } else {
            deadline
        };
    } else {
        pacer.next_deadline = now;
    }

    let work_ms = now.saturating_duration_since(pacer.last_frame).as_secs_f32() * 1000.0;
    if work_ms.is_finite() && work_ms < 2000.0 {
        pacer.work_ms_ema = if pacer.work_ms_ema <= 0.01 {
            work_ms
        } else {
            pacer.work_ms_ema * 0.90 + work_ms * 0.10
        };
    }

    let finished = Instant::now();
    let dt_dur = finished.saturating_duration_since(pacer.last_frame);
    let dt = dt_dur.as_secs_f32();
    pacer.last_frame = finished;
    if profile {
        pacer.timings.record([
            update_us,
            anim_us,
            xform_us,
            vis_us,
            late_us,
            finished.saturating_duration_since(now).as_micros() as u64,
            dt_dur.as_micros() as u64,
        ]);
        pacer.prof_frames += 1;
        pacer.prof_update_us += update_us;
        pacer.prof_anim_us += anim_us;
        pacer.prof_xform_us += xform_us;
        pacer.prof_vis_us += vis_us;
        pacer.prof_late_us += late_us;
        pacer.prof_total_us += dt_dur.as_micros() as u64;
        if pacer.prof_frames >= 120 {
            let n = pacer.prof_frames as f64;
            eprintln!(
                "[DM_PROFILE_MAIN] update={:.2}ms anim={:.2}ms xform={:.2}ms vis={:.2}ms late_ui={:.2}ms frame_total={:.2}ms ({:.1} fps)",
                pacer.prof_update_us as f64 / n / 1000.0,
                pacer.prof_anim_us as f64 / n / 1000.0,
                pacer.prof_xform_us as f64 / n / 1000.0,
                pacer.prof_vis_us as f64 / n / 1000.0,
                pacer.prof_late_us as f64 / n / 1000.0,
                pacer.prof_total_us as f64 / n / 1000.0,
                1_000_000.0 / (pacer.prof_total_us as f64 / n).max(1.0),
            );
            pacer.prof_frames = 0;
            pacer.prof_update_us = 0;
            pacer.prof_anim_us = 0;
            pacer.prof_xform_us = 0;
            pacer.prof_vis_us = 0;
            pacer.prof_late_us = 0;
            pacer.prof_total_us = 0;
        }
    }
    if dt > 1e-5 && dt < 2.0 {
        let inst_fps = 1.0 / dt;
        settings.live_fps = if settings.live_fps <= 0.1 {
            inst_fps
        } else {
            settings.live_fps * 0.90 + inst_fps * 0.10
        };
    }
    if has_active_feed && finished.saturating_duration_since(pacer.last_health_log).as_secs() >= 60 {
        pacer.last_health_log = finished;
        let is_focused = windows.single().ok().is_some_and(|w| w.focused);
        let bridge_conn = bridge.as_deref().is_some_and(|b| b.connected);
        let sync_follow = director
            .as_deref()
            .is_some_and(|d| d.timeline.following_client);
        let lead = director.as_deref().and_then(|d| d.lead_secs);
        let present = windows
            .single()
            .ok()
            .map(|w| w.present_mode);
        crate::session_log::info(
            "HEALTH",
            &format!(
                "fps={:.1} work_ms={:.1} present={:?} hz={:?} gpu_prio={} focused={} cadence={} cap={:?} bridge={} sync={} lead={:?}",
                settings.live_fps,
                pacer.work_ms_ema,
                present,
                pacer.monitor_hz,
                crate::platform::gpu_priority_label(pacer.gpu_prio_class),
                is_focused,
                settings.cadence.label(),
                settings.fps_cap,
                bridge_conn,
                sync_follow,
                lead,
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_cadence_masks_cover_all_twelve_slots_evenly() {
        assert_eq!(TileCadence::Full.dirty_mask_for_frame(0), ALL_SLOTS_MASK);

        let b0 = TileCadence::Balanced.dirty_mask_for_frame(0);
        let b1 = TileCadence::Balanced.dirty_mask_for_frame(1);
        assert_eq!(b0.count_ones(), 6);
        assert_eq!(b1.count_ones(), 6);
        assert_eq!(b0 & b1, 0);
        assert_eq!(b0 | b1, ALL_SLOTS_MASK);

        let l0 = TileCadence::Low.dirty_mask_for_frame(0);
        let l1 = TileCadence::Low.dirty_mask_for_frame(1);
        let l2 = TileCadence::Low.dirty_mask_for_frame(2);
        assert_eq!(l0.count_ones(), 4);
        assert_eq!(l1.count_ones(), 4);
        assert_eq!(l2.count_ones(), 4);
        assert_eq!(l0 & l1, 0);
        assert_eq!(l1 & l2, 0);
        assert_eq!(l0 & l2, 0);
        assert_eq!(l0 | l1 | l2, ALL_SLOTS_MASK);
    }

    #[test]
    fn parse_fps_cap_accepts_zero_and_valid_ranges() {
        assert_eq!(parse_fps_cap(""), Ok(None));
        assert_eq!(parse_fps_cap("0"), Ok(None));
        assert_eq!(parse_fps_cap("60"), Ok(Some(60)));
        assert_eq!(parse_fps_cap("500"), Ok(Some(500)));
        assert!(parse_fps_cap("5").is_err());
        assert!(parse_fps_cap("2000").is_err());
    }

    #[test]
    fn cadence_and_fps_cap_couple_simulation_budgets_consistently() {
        assert_eq!(TileCadence::parse_cli("full"), Some(TileCadence::Full));
        assert_eq!(TileCadence::parse_cli("Balanced"), Some(TileCadence::Balanced));
        assert_eq!(TileCadence::parse_cli("LOW"), Some(TileCadence::Low));
        assert_eq!(TileCadence::parse_cli("ultra"), None);

        let full60 = PerformanceSettings::new(Some(60), TileCadence::Full);
        assert!(full60.cadence.bloom_enabled());
        assert!(full60.cadence.fxaa_allowed());
        assert_eq!(full60.cadence.max_tile_size(), UVec2::new(640, 400));
        assert_eq!(full60.effective_preview_distance(95.0), 95.0);
        assert_eq!(full60.anim_min_step(), 0.0);
        assert_eq!(full60.objectives_min_step(), 0.0);
        assert!((full60.particle_sim_step() - 1.0 / 60.0).abs() < 1e-6);

        let bal60 = PerformanceSettings::new(Some(60), TileCadence::Balanced);
        assert!(!bal60.cadence.bloom_enabled());
        assert!(!bal60.cadence.fxaa_allowed());
        assert_eq!(bal60.cadence.max_tile_size(), UVec2::new(384, 240));
        assert_eq!(bal60.effective_preview_distance(95.0), 72.0);
        assert!((bal60.particle_sim_step() - 1.0 / 30.0).abs() < 1e-6);
        assert!((bal60.anim_min_step() - 1.0 / 30.0).abs() < 1e-6);
        assert!((bal60.objectives_min_step() - 1.0 / 30.0).abs() < 1e-6);

        // When FPS cap is already <= 30, Balanced avoids phase-beating skips on anim/objectives.
        let bal30 = PerformanceSettings::new(Some(30), TileCadence::Balanced);
        assert_eq!(bal30.anim_min_step(), 0.0);
        assert_eq!(bal30.objectives_min_step(), 0.0);
        assert!((bal30.particle_sim_step() - 1.0 / 30.0).abs() < 1e-6);

        let low60 = PerformanceSettings::new(Some(60), TileCadence::Low);
        assert_eq!(low60.cadence.max_tile_size(), UVec2::new(256, 160));
        assert_eq!(low60.effective_preview_distance(95.0), 56.0);
        assert!((low60.particle_sim_step() - 1.0 / 15.0).abs() < 1e-6);
        assert!((low60.anim_min_step() - 1.0 / 20.0).abs() < 1e-6);
        assert!((low60.objectives_min_step() - 1.0 / 15.0).abs() < 1e-6);

        // Low @ 20 FPS caps particles at 15 Hz while keeping 20 Hz anim in lockstep with every frame.
        let low20 = PerformanceSettings::new(Some(20), TileCadence::Low);
        assert_eq!(low20.anim_min_step(), 0.0);
        assert!((low20.objectives_min_step() - 1.0 / 15.0).abs() < 1e-6);
    }
}
