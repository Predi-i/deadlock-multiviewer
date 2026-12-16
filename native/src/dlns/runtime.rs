use super::{
    Budget, Config, Mode,
    window::{RESERVE, Recording},
};
#[cfg(test)]
mod tests;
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
    last_step: Option<usize>,
    display: Option<i32>,
    last_progress: Instant,
    start: Instant,
    status: &'static str,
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
        let recording = Recording::new(frames, config.events, clip);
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
                "geometry_us":elapsed.as_micros(),"samples":desk.recording.samples.len(),
                "geometry_available":desk.recording.samples.iter().flatten().count(),
                "configured_lead_ticks":desk.lead,"reserve_ticks":RESERVE}));
        }
        Ok(desk)
    }

    fn from_recording(
        match_id: Option<u64>,
        mode: Mode,
        program: Option<usize>,
        lead: i32,
        log: Option<File>,
        recording: Recording,
    ) -> Self {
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
            last_step: None,
            display: None,
            last_progress: Instant::now(),
            start: Instant::now(),
            status: "Waiting for playback",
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

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(crate) fn status(&self) -> &'static str {
        self.status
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
        if self.enabled && self.mode != mode {
            self.end_offer("mode_change");
            self.mode = mode;
            self.legacy.grid.fill(None);
            self.status = "Ready";
            self.write(json!({"event":"mode"}));
        }
    }

    // Called only by an explicit local POV selection, never by the planner,
    // a focused tile, a pending bridge request or a future broadcast label.
    pub(crate) fn take(&mut self, slot: usize) {
        if !self.enabled || slot >= SLOT_COUNT {
            return;
        }
        let accepted = self
            .offer
            .is_some_and(|o| o.slot == slot && o.start.elapsed().as_secs_f32() < 2.);
        self.end_offer(if accepted {
            "accepted"
        } else {
            "manual_override"
        });
        self.program = Some(slot);
        self.legacy.grid.fill(None);
        self.write(json!({"event":"confirm_sim","accepted":accepted}));
    }

    pub(crate) fn dismiss(&mut self) {
        self.end_offer("ignored");
    }

    fn hold(&mut self, reason: &'static str) {
        if self.status != "Waiting for data" && self.offer.is_none() {
            self.write(json!({"event":"hold","reason":reason}));
        }
        self.end_offer(reason);
        self.legacy.grid.fill(None);
        self.status = "Waiting for data";
    }

    fn restart(&mut self) {
        self.end_offer("rewind");
        self.legacy = Legacy::default();
        self.budget = Budget::default();
        self.last_step = None;
        self.display = None;
        self.match_seconds = None;
        self.write(json!({"event":"rewind"}));
    }

    fn step(&mut self, frames: &[Frame], display: i32, available: [bool; SLOT_COUNT]) {
        let Some(first) = frames.first() else {
            self.hold("empty_replay");
            return;
        };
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
        if let Some(o) = &mut self.offer {
            o.remaining =
                (2. - (display - o.tick) as f32 / 64.).min(2. - o.start.elapsed().as_secs_f32());
            if o.remaining <= 0. {
                self.end_offer("expired");
            } else if !available[o.slot] {
                self.end_offer("unavailable");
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
            self.status = "Alerts";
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
        let cap = received.min(base + self.lead as usize);
        let result = if stale || index - base >= RESERVE as usize {
            Err("late_playhead")
        } else if let Some(slot) = self.program {
            self.recording.evaluate(frames, base, cap, slot, self.mode)
        } else {
            Err("no_confirmed_camera")
        };
        let elapsed = started.elapsed();
        let mut action = result.as_ref().map_or_else(|e| *e, |(d, _)| d.reason);
        self.status = match &result {
            Ok((_, 40)) => "Ready",
            Ok(_) => "Short window",
            Err("warming_up") => "Warming up",
            Err("insufficient_lead") => "Short lead",
            _ => "Waiting for data",
        };
        if let Ok((decision, _)) = &result {
            if let Some(slot) = decision.slot {
                if !available[slot] {
                    action = "unavailable";
                } else if self.last_progress.elapsed().as_secs_f64() + (index - base) as f64 / 64.
                    > RESERVE as f64 / 64.
                {
                    action = "late_decision";
                } else if !self.budget.allow(t) {
                    action = "budget";
                } else {
                    self.offer = Some(Offer {
                        slot,
                        tick: t,
                        start: Instant::now(),
                        remaining: 2. - (display - t) as f32 / 64.,
                    });
                }
            }
        } else {
            self.end_offer(action);
        }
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
                json!({"event":"step","sample_tick":t,"ingress_tick":frames[received].tick,
                "planner_cutoff":frames[cap].tick,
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
        timeline.roster_valid && !director.focus && (timeline.clock - t as f64).abs() <= 2.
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
