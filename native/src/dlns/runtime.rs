use super::{
    Budget, Config, Mode, SceneContext,
    policy_context::DeskContext,
    window::{RESERVE, Recording, Span},
};
#[cfg(test)]
mod tests;
mod standby;
mod preview;
pub(super) mod on_air;
use standby::Standby;
use crate::{
    SLOT_COUNT,
    alerts::{AlertDirector, TakeCueState, TakePhase},
    camera_clip::CameraClip,
    director::{Director, Source},
    match_state::Frame,
};
use bevy::prelude::{Res, ResMut, Resource};
use serde_json::json;
use std::{fs::File, io::Write, time::Instant};

/// Presentation state describes the last evaluated offer, not just the raw
/// planner verdict. None means the replay clock/coverage was not verified.
/// This is local playback lead, never a measurement of program output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Indication {
    pub(crate) phase: Phase,
    pub(crate) usable_lead_s: Option<f32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Warming,
    AwaitPov,
    LostSync,
    // Source ticks advance but the game's reported clock stands still.
    // The operator can try a later clip; playback itself has not stopped.
    StaticClock,
    Stalled,
    ShortLead,
    ShortWindow,
    Monitoring,
    Cooldown,
    TooLate,
    NoTarget,
    Alerts,
    ClipEnd,
}

impl Indication {
    fn blocked(phase: Phase) -> Self {
        Self {
            phase,
            usable_lead_s: None,
        }
    }

    fn evaluated(
        action: &str,
        horizon: Option<usize>,
        frames: &[Frame],
        index: usize,
        cutoff: usize,
    ) -> Self {
        let phase = match action {
            "no_confirmed_camera" => return Self::blocked(Phase::AwaitPov),
            "warming_up" => return Self::blocked(Phase::Warming),
            "unsynced_clock" => {
                let current = frames[index].match_time_secs.filter(|s| s.is_finite());
                let frozen = current.is_some()
                    && index >= 32
                    && frames[index - 32..=index]
                        .iter()
                        .all(|f| f.match_time_secs == current);
                return Self::blocked(if frozen {
                    Phase::StaticClock
                } else {
                    Phase::LostSync
                });
            }
            "late_playhead" | "late_decision" => return Self::blocked(Phase::TooLate),
            "clip_ending" => return Self::blocked(Phase::ClipEnd),
            "insufficient_lead" => Phase::ShortLead,
            "budget" => Phase::Cooldown,
            "unavailable" | "no_valid_camera" | "inactive_current" => Phase::NoTarget,
            "invalid_event" | "invalid_lineup" | "discontinuous_samples" => {
                return Self::blocked(Phase::LostSync);
            }
            _ if horizon == Some(40) => Phase::Monitoring,
            _ if matches!(horizon, Some(28 | 16 | 0)) => Phase::ShortWindow,
            _ => return Self::blocked(Phase::LostSync),
        };
        // Count only a verified prefix. A short-window fallback may have
        // rejected distant data despite plenty of buffered source ticks.
        let usable_lead_s = horizon.map(|h| {
            let last = index / 16 * 16 + (h + 39) * 16;
            last.min(cutoff.saturating_sub(RESERVE as usize))
                .saturating_sub(index) as f32
                / 64.
        });
        Self {
            phase,
            usable_lead_s,
        }
    }
}

#[derive(Default)]
struct Legacy {
    director: AlertDirector,
    state: TakeCueState,
    next: usize,
    grid: [Option<TakePhase>; SLOT_COUNT],
}

#[derive(Clone, Copy)]
struct Offer {
    slot: usize,
    tick: i32,
    start: Instant,
    remaining: f32,
}

#[derive(Resource)]
pub(crate) struct Desk {
    recording: Recording,
    match_id: Option<u64>,
    mode: Mode,
    program: Option<usize>,
    lead: i32,
    log: Option<File>,
    legacy: Legacy,
    budget: Budget,
    offer: Option<Offer>,
    standby: Option<Standby>,
    preview: preview::Tracker,
    last_step: Option<usize>,
    display: Option<i32>,
    last_progress: Instant,
    start: Instant,
    indication: Indication,
    tracker: DeskContext,
    approach: super::approach::Tracker,
    context: SceneContext,
    selected_since: Option<i32>,
    stats: Option<(super::StatsReply, i32, Instant)>,
    enabled: bool,
    match_seconds: Option<f64>,
}

fn external(slot: Option<usize>) -> Option<usize> {
    slot.map(|s| s + 1)
}

impl Desk {
    pub(crate) fn new(config: Config, frames: &[Frame], clip: &CameraClip) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !frames.is_empty() && clip.has_geometry(),
            "DLNS needs recorded frames and camera collision geometry"
        );
        let then = Instant::now();
        let recording = if config.events.review_only {
            Recording {
                events: config.events,
                samples: Vec::new(),
                lineups: Vec::new(),
                tail_clock: Vec::new(),
            }
        } else {
            Recording::new(frames, config.events, clip)
        };
        let elapsed = then.elapsed();
        let mut desk = Self::from_recording(
            config.match_id,
            config.mode,
            config.pov,
            config.lead,
            config.log,
            recording,
        );
        if desk.log.is_some() {
            desk.write(json!({"event":"open","first_tick":frames[0].tick,"last_tick":frames.last().unwrap().tick,
                "review_only":desk.review_only(),
                "geometry_us":elapsed.as_micros(),"samples":desk.recording.samples.len(),
                "geometry_available":desk.recording.samples.iter().flatten().count(),
                "configured_lead_ticks":desk.lead,"reserve_ticks":RESERVE}));
        }
        Ok(desk)
    }

    /// Play exactly the selected section. The planner may inspect a bounded
    /// suffix from the same file, never another match or the next replay loop.
    #[cfg(windows)]
    pub(crate) fn open_local(
        file: &std::path::Path,
        span: super::selection::Span,
        last: i32,
        pov: Option<usize>,
        guard: crate::ingest::DemoReadControl,
        clip: &CameraClip,
    ) -> anyhow::Result<(Vec<Frame>, Self)> {
        use super::Options;
        guard.check()?;
        anyhow::ensure!(
            span.end <= last,
            "Recording no longer covers the selected section"
        );
        let through = span.end.saturating_add(20 * 64).min(last);
        let (mut frames, config) = if through == span.end {
            Options::load_local(file, span, pov, guard.clone())?
        } else {
            // A corrupt optional suffix must not invalidate an otherwise
            // readable selection. Never retry a cancelled or timed-out load.
            match Options::load_local_prefix(file, span, through, pov, guard.clone()) {
                Ok(data) => data,
                Err(_) => {
                    guard.check()?;
                    Options::load_local(file, span, pov, guard.clone())?
                }
            }
        };
        guard.check()?;
        let mut desk = Self::new(config, &frames, clip)?;
        if desk.review_only() {
            // The chosen range is in Source ticks, NOT stored packet count.
            // Never play the optional read-ahead or extrapolate a boundary.
            frames.truncate(frames.partition_point(|f| f.tick <= span.end));
            anyhow::ensure!(!frames.is_empty(), "No replay samples in the chosen range");
            guard.check()?;
            return Ok((frames, desk));
        }
        let visible = span.len() as usize;
        desk.recording.tail_clock = frames[visible..]
            .iter()
            .map(|frame| frame.match_time_secs)
            .collect();
        frames.truncate(visible);
        guard.check()?;
        Ok((frames, desk))
    }

    fn from_recording(
        match_id: Option<u64>,
        mode: Mode,
        program: Option<usize>,
        lead: i32,
        log: Option<File>,
        recording: Recording,
    ) -> Self {
        let mode = if recording.events.review_only { Mode::Muted } else { mode };
        Self {
            recording,
            match_id,
            mode,
            program,
            lead,
            log,
            legacy: Legacy::default(),
            budget: Budget::default(),
            offer: None,
            standby: None,
            preview: Default::default(),
            last_step: None,
            display: None,
            last_progress: Instant::now(),
            start: Instant::now(),
            indication: Indication::blocked(Phase::Warming),
            tracker: DeskContext::default(),
            approach: super::approach::Tracker::default(),
            context: SceneContext::default(),
            selected_since: None,
            stats: None,
            enabled: true,
            match_seconds: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(mode: Mode, program: Option<usize>, cue: Option<(usize, f32)>) -> Self {
        let mut d = Self::from_recording(
            Some(1),
            mode,
            program,
            1280,
            None,
            Recording {
                events: Default::default(),
                samples: Vec::new(),
                lineups: Vec::new(),
                tail_clock: Vec::new(),
            },
        );
        d.offer = cue.map(|(slot, remaining)| Offer {
            slot,
            remaining,
            tick: 0,
            start: Instant::now(),
        });
        d
    }

    pub(crate) fn review_only(&self) -> bool {
        self.recording.events.review_only
    }

    pub(crate) fn display_current(&self, clock: f64, tick: i32) -> bool {
        let age = clock - f64::from(tick);
        if self.review_only() { (0.0..3.0).contains(&age) } else { age.abs() <= 2. }
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(crate) fn indication(&self) -> Indication {
        self.indication
    }
    pub(crate) fn recent_approach(&self) -> Option<usize> {
        self.approach.current()
    }
    pub(crate) fn context(&self) -> SceneContext {
        self.context
    }

    /// Strictly a current observation. Never predict a collapse or use
    /// the context as an invitation to switch.
    pub(crate) fn tower(&self) -> Option<u8> {
        self.context.current?;
        let i = self.last_step? / 16;
        let tick = self.recording.samples.get(i)?.as_ref()?.tick;
        let pulses = &self.recording.events.towers;
        let pos = pulses.binary_search_by_key(&tick, |(t, _)| *t).ok()?;
        pulses[pos].1.team
    }

    pub(crate) fn selected_secs(&self) -> Option<f32> {
        self.program?;
        let elapsed = self.display?.checked_sub(self.selected_since?)?;
        (elapsed >= 0).then_some(elapsed as f32 / 64.)
    }

    fn stats_cursor(&self, frames: &[Frame], tick: i32) -> Option<(usize, usize)> {
        if self.review_only() {
            return None;
        }
        let index = usize::try_from(tick.checked_sub(frames.first()?.tick)?).ok()?;
        if frames.get(index)?.tick != tick {
            return None;
        }
        let cap = index
            .saturating_add(usize::try_from(self.lead).ok()?)
            .min(frames.len() - 1);
        Some((index, cap))
    }

    pub(crate) fn stats_window_available(&self, frames: &[Frame], tick: i32) -> bool {
        self.stats_cursor(frames, tick).is_some_and(|(index, cap)| {
            super::stats::stats_bounds(frames.len(), index, cap).is_some()
        })
    }

    pub(crate) fn check_stats(&mut self, frames: &[Frame], tick: i32) {
        use super::StatsReply;
        // A second click must not silently extend the previous assessment.
        if self.stats_reply().is_some()
            && self
                .stats
                .is_some_and(|(_, at, _)| tick >= at && tick - at < 64)
        {
            return;
        }
        self.stats = None;
        if !self.enabled || self.mode != Mode::Scenes || self.offer.is_some()
            || self.standby.is_some() || self.preview().is_some() {
            return;
        }
        let now = Instant::now();
        let status = (|| {
            let previous = self.display?;
            if self.program.is_none()
                || !matches!(
                    self.indication.phase,
                    Phase::Monitoring | Phase::ShortWindow | Phase::Cooldown
                )
                || !self.indication.usable_lead_s.is_some_and(|lead| lead >= 7.)
            {
                return None;
            }
            if !matches!(tick.checked_sub(previous), Some(0..=32))
                || self.last_progress.elapsed().as_secs_f32() > 0.5
            {
                return None;
            }
            let (index, cap) = self.stats_cursor(frames, tick)?;
            Some(self.recording.stats(frames, index, cap))
        })()
        .unwrap_or(StatsReply::Unknown);
        self.stats = Some((status, tick, now));
    }

    pub(crate) fn stats_reply(&self) -> Option<super::StatsReply> {
        let (status, tick, when) = self.stats?;
        let elapsed = self.display?.checked_sub(tick)?;
        (self.enabled
            && self.mode == Mode::Scenes
            && self.offer.is_none()
            && (0..64).contains(&elapsed)
            && when.elapsed().as_secs_f32() < 1.
            && self.last_progress.elapsed().as_secs_f32() <= 0.5)
            .then_some(status)
    }

    fn clear_context(&mut self) {
        self.preview.clear();
        self.standby = None;
        self.stats = None;
        self.approach.clear();
        self.tracker.reset();
        self.context = SceneContext::default();
    }

    pub(crate) fn program(&self) -> Option<usize> {
        self.program
    }
    pub(crate) fn cue(&self) -> Option<(usize, f32)> {
        self.offer.map(|o| (o.slot, o.remaining))
    }
    pub(crate) fn legacy(&self) -> [Option<TakePhase>; SLOT_COUNT] {
        self.legacy.grid
    }

    fn write(&mut self, mut row: serde_json::Value) {
        if let Some(log) = &mut self.log {
            row["match_id"] = json!(self.match_id);
            row["mode"] = self.mode.label().into();
            row["confirmed_slot"] = external(self.program).into();
            row["display_tick"] = self.display.into();
            row["match_seconds"] = self.match_seconds.into();
            row["wall_seconds"] = self.start.elapsed().as_secs_f64().into();
            if let Err(e) = writeln!(log, "{row}") {
                eprintln!("Stopped DLNS logging: {e}");
                self.log = None;
            }
        }
    }

    fn end_offer(&mut self, reason: &str) {
        self.preview.clear();
        self.standby = None;
        if let Some(o) = self.offer.take() {
            self.write(
                json!({"event":reason,"offer_tick":o.tick,"offered_slot":o.slot+1,
                "elapsed_seconds":o.start.elapsed().as_secs_f64()}),
            );
        }
    }

    pub(crate) fn sync_input(&mut self, tick: Option<i32>) {
        if let Some(last) = self.display
            && let Some(o) = self.offer
        {
            if tick.is_none_or(|t| t < last || t - last > 32)
                || self.last_progress.elapsed().as_secs_f32() > 0.5
            {
                self.end_offer("stale_input");
            } else if tick.is_some_and(|t| t - o.tick >= 128)
                || o.start.elapsed().as_secs_f32() >= 2.
            {
                self.end_offer("expired");
            }
        }
    }

    pub(crate) fn set_mode(&mut self, mode: Mode) {
        if self.enabled && !self.review_only() && self.mode != mode {
            self.end_offer("mode_change");
            self.mode = mode;
            self.clear_context();
            self.legacy.grid.fill(None);
            self.indication = Indication::blocked(Phase::Warming);
            self.write(json!({"event":"mode"}));
        }
    }

    // Called only by an explicit local POV selection, never by the planner,
    // a focused tile, a pending bridge request or a future broadcast label.
    pub(crate) fn take(&mut self, slot: usize) {
        if !self.enabled || slot >= SLOT_COUNT {
            return;
        }
        self.stats = None;
        let accepted = self
            .offer
            .is_some_and(|o| o.slot == slot && o.start.elapsed().as_secs_f32() < 2.);
        self.end_offer(if accepted {
            "accepted"
        } else {
            "manual_override"
        });
        if self.program != Some(slot) {
            self.clear_context();
            self.selected_since = self.display;
        }
        self.program = Some(slot);
        self.indication = Indication::blocked(Phase::Warming);
        self.legacy.grid.fill(None);
        self.write(json!({"event":"confirm_sim","accepted":accepted}));
    }

    pub(crate) fn dismiss(&mut self) {
        self.end_offer("ignored");
    }

    fn hold(&mut self, reason: &'static str) {
        self.clear_context();
        self.selected_since = None;
        let phase = if reason == "stalled" {
            Phase::Stalled
        } else {
            Phase::LostSync
        };
        if self.indication.phase != phase && self.offer.is_none() {
            self.write(json!({"event":"hold","reason":reason}));
        }
        self.end_offer(reason);
        self.legacy.grid.fill(None);
        self.indication = Indication::blocked(phase);
    }

    fn restart(&mut self) {
        self.preview = Default::default();
        self.clear_context();
        self.selected_since = None;
        self.approach = super::approach::Tracker::default();
        self.end_offer("rewind");
        self.legacy = Legacy::default();
        self.budget = Budget::default();
        self.last_step = None;
        self.display = None;
        self.match_seconds = None;
        self.write(json!({"event":"rewind"}));
    }

    // Keep approval, T1 pacing, expiry and preview priority identical for
    // both sources. A verified live prefix never constructs render frames.
    #[allow(clippy::too_many_arguments)]
    fn resolve(
        &mut self, span: Span<'_>, base: usize, cap: usize, t: i32, phase: i32,
        result: &Result<(super::planner::Decision, usize), &'static str>,
        available: [bool; SLOT_COUNT], frame_now: Instant,
    ) -> &'static str {
        let mut action = result.as_ref().map_or_else(|e| *e, |(d, _)| d.reason);
        if let Ok((decision, horizon)) = result {
            if matches!(
                decision.reason,
                "inactive_current" | "invalid_event" | "no_valid_camera" | "discontinuous_samples"
            ) {
                self.end_offer(decision.reason);
            }
            let mut candidate = decision.slot;
            if let Some(plan) = self.standby {
                if decision.reason == "protect_scene" || !decision.valid[plan.slot] || t > plan.due
                    || t + (*horizon as i32 + 39) * 16 < plan.through {
                    self.standby = None;
                    candidate = None;
                    action = "standby_cancelled";
                } else if t < plan.due {
                    candidate = None;
                    action = "preparing";
                } else {
                    self.standby = None;
                    candidate = Some(plan.slot);
                    action = "offer";
                }
            } else if self.mode == Mode::Scenes
                && let (Some(slot), Some(current)) = (candidate, self.program)
                && available[slot] && self.budget.clone().allow(t)
                && let Some(plan) = self.recording.prepare(
                    base / 16, *horizon, span.end(), current, slot,
                )
                && self.last_progress.elapsed().as_secs_f64() + phase as f64 / 64.
                    <= RESERVE as f64 / 64.
            {
                self.stats = None;
                self.standby = Some(plan);
                candidate = None;
                action = "preparing";
            }
            if let Some(slot) = candidate {
                if !available[slot] {
                    action = "unavailable";
                } else if self.last_progress.elapsed().as_secs_f64() + phase as f64 / 64.
                    > RESERVE as f64 / 64.
                {
                    action = "late_decision";
                } else if !self.budget.allow(t) {
                    action = "budget";
                } else {
                    self.stats = None;
                    self.offer = Some(Offer {
                        slot,
                        tick: t,
                        // Same monotonic domain as the next Live frame. Keep the
                        // CPU deadline (last_progress) on the real execution clock.
                        start: frame_now + self.last_progress.elapsed(),
                        remaining: 2. - phase as f32 / 64.,
                    });
                }
            }
        } else if action != "clip_ending" {
            self.end_offer(action);
        } else {
            self.standby = None;
        }
        // The advisory pass runs last. It cannot consume the issue budget,
        // affect a planner deadline or promote itself to an actionable offer.
        if self.mode == Mode::Scenes && self.standby.is_none() && self.offer.is_none()
            && matches!(result, Ok((decision, horizon)) if
                (*horizon == 40 || (matches!(span, Span::Sealed { .. }) && *horizon >= 16))
                && decision.valid.iter().any(|v| *v))
            && !matches!(action, "late_decision" | "standby_cancelled")
        {
            self.update_preview(span, base, cap, &available);
            if self.preview().is_some() {
                action = "preview";
                self.stats = None;
            }
        } else {
            self.preview.clear();
        }
        action
    }

    fn step(&mut self, frames: &[Frame], display: i32, available: [bool; SLOT_COUNT]) {
        let Some(first) = frames.first() else {
            self.hold("empty_replay");
            return;
        };
        if self.review_only() {
            // Playback follows the original sparse timeline. It still accepts
            // manual SIM changes, but never builds 64 Hz cues from missing ticks.
            let Ok(i) = frames.binary_search_by_key(&display, |f| f.tick) else {
                self.hold("bad_tick");
                return;
            };
            if self.display.is_some_and(|t| display < t) {
                self.restart();
            }
            if self.program.is_some() {
                self.selected_since.get_or_insert(display);
            }
            self.display = Some(display);
            self.match_seconds = frames[i].match_time_secs;
            return;
        }
        let Ok(index) = usize::try_from(display.saturating_sub(first.tick)) else {
            self.hold("bad_tick");
            return;
        };
        let Some(frame) = frames.get(index).filter(|f| f.tick == display) else {
            self.hold("bad_tick");
            return;
        };
        if self.display.is_some_and(|t| display < t) {
            self.restart();
        }
        // The displayed pawn can disappear between two 4 Hz snapshots.
        // Never feed that older observation back into a fresh decision.
        let current_ready = self
            .program
            .is_some_and(|slot| available.get(slot) == Some(&true));
        if !current_ready {
            self.clear_context();
        }
        self.preview.check_availability(&available);
        if self.offer.is_some_and(|o| !available[o.slot])
            || self.standby.is_some_and(|s| !available[s.slot]) {
            self.end_offer("unavailable");
        }
        self.approach.available(available);
        if self.display == Some(display) {
            if self.last_progress.elapsed().as_secs_f32() > 0.5 {
                self.hold("stalled");
            }
            return;
        }
        let stale = self.display.is_some_and(|last| {
            display - last > 32 || self.last_progress.elapsed().as_secs_f32() > 0.5
        });
        self.last_progress = Instant::now();
        self.display = Some(display);
        self.match_seconds = frame.match_time_secs;
        if stale {
            self.hold("playhead_jump");
        }
        if self.program.is_some() && self.selected_since.is_none() && !stale {
            self.selected_since = Some(display);
        }
        if let Some(o) = &mut self.offer {
            o.remaining =
                (2. - (display - o.tick) as f32 / 64.).min(2. - o.start.elapsed().as_secs_f32());
            if o.remaining <= 0. {
                self.end_offer("expired");
            }
        }
        // Give the unchanged control policy the same simulated ingress. Never
        // seed it with the original observer's actions or affect live alerts.
        let received = (index + self.lead as usize).min(frames.len() - 1);
        let lead = (received - index) as f64 / 64.;
        let legacy = &mut self.legacy;
        for f in &frames[legacy.next..=received] {
            legacy.director.ingest_live_frame(f, self.match_id);
        }
        legacy.next = received + 1;
        legacy.director.update_lead_from_client(lead, 0.);
        if self.mode == Mode::Alerts {
            legacy.grid = legacy.state.update_for_display(
                &legacy.director,
                self.match_id,
                (Some(display as f64), display as f64),
                self.program,
                &available,
                self.start.elapsed().as_secs_f64(),
            );
            self.indication = Indication::blocked(Phase::Alerts);
            return;
        }
        // One evaluation per distinct displayed 4 Hz snapshot, not per render.
        let base = index / 16 * 16;
        if self.last_step == Some(base) {
            return;
        }
        self.last_step = Some(base);
        let t = frames[base].tick;
        let started = Instant::now();
        // Legacy alerts consume only full frames. Extra read-ahead belongs
        // to the planning policies alone and cannot enter rendering or OBS.
        let received =
            (index + self.lead as usize).min(frames.len() - 1 + self.recording.tail_clock.len());
        let cap = received.min(base + self.lead as usize);
        let lead = (received - index) as f64 / 64.;
        if self.mode == Mode::Scenes && current_ready && !stale && index - base < RESERVE as usize {
            self.context = self
                .recording
                .observe(frames, base, self.program, &mut self.tracker);
            self.approach
                .observe(&self.recording, frames, base, self.context.current);
            self.approach.available(available);
        } else {
            self.clear_context();
        }
        let result = if stale || index - base >= RESERVE as usize {
            Err("late_playhead")
        } else if let Some(slot) = self.program {
            if self.mode == Mode::Scenes && !current_ready {
                Err("inactive_current")
            } else if !self.recording.tail_clock.is_empty() && frames.len() - index <= 128 {
                Err("clip_ending")
            } else {
                self.recording.evaluate(frames, base, cap, slot, self.mode)
            }
        } else {
            Err("no_confirmed_camera")
        };
        let action = self.resolve(Span::Demo(frames), base, cap, t, display - t, &result, available, self.last_progress);
        let elapsed = started.elapsed();
        self.indication = Indication::evaluated(
            action,
            result.as_ref().ok().map(|(_, horizon)| *horizon),
            frames,
            index,
            cap,
        );
        if self.log.is_some() {
            let wealth = self
                .recording
                .events
                .net_worth
                .iter()
                .find(|(tick, _)| *tick == t)
                .map(|p| p.1);
            let decision = result.as_ref().ok().map(|(d, _)| d);
            self.write(
                json!({"event":"step","sample_tick":t,"ingress_tick":first.tick + received as i32,
                "planner_cutoff":first.tick + cap as i32,
                "available_lead_seconds":lead,"horizon":result.as_ref().ok().map(|(_,h)|*h),
                "decision":decision,"recommended_slot":external(decision.and_then(|d|d.slot)),
                "action":action,"offer_slot":external(self.offer.map(|o|o.slot)),
                "expires_tick":self.offer.map(|o|o.tick+2*64),"net_worth":wealth,
                "planner_us":elapsed.as_micros()}),
            );
        }
    }
}

pub(crate) fn update(director: Res<Director>, mut desk: ResMut<Desk>) {
    let timeline = &director.timeline;
    if !desk.enabled {
        return;
    }
    if timeline.source != Source::Demo || director.active_match.is_some() {
        desk.hold("source_changed");
        desk.enabled = false;
        desk.program = None;
        return;
    }
    let Some(tick) = timeline.last_tick.filter(|&t| {
        timeline.roster_valid && !director.focus && desk.display_current(timeline.clock, t)
    }) else {
        desk.hold("incomplete_playout");
        return;
    };
    let available = std::array::from_fn(|i| {
        timeline.shown[i]
            .as_ref()
            .is_some_and(|p| p.alive() && !p.hidden)
    });
    desk.step(timeline.rehearsal_frames(), tick, available);
}
