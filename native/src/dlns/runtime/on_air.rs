//! Spectator-only Scenes engine. No command sender or input handlers.
use super::{Desk, Mode, RESERVE, Recording, SLOT_COUNT, Span};
use crate::dlns::live::Verified;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Notice {
    Hold,
    Possible(usize, u32),
    Prepare(usize, u32, bool),
    Switch(usize, f32),
}

pub(crate) struct LiveScenes {
    desk: Desk,
    last: Option<(i32, Instant)>,
    evaluated: Option<i32>,
    pub(crate) reason: &'static str,
}

impl Default for LiveScenes {
    fn default() -> Self {
        Self {
            desk: Desk::from_recording(None, Mode::Scenes, None, 0, None, Recording::default()),
            last: None,
            evaluated: None,
            reason: "waiting",
        }
    }
}

impl LiveScenes {
    // Drop every visible cue immediately on loss of camera/clock. Keep the
    // rolling quota across short interruptions and manual camera changes.
    pub(crate) fn interrupt(&mut self) {
        self.desk.end_offer("interrupted");
        self.desk.program = None;
        self.last = None;
        self.evaluated = None;
        self.reason = "waiting";
    }

    #[cfg(test)]
    pub(crate) fn step(
        &mut self, proof: &Verified<'_>, available: [bool; SLOT_COUNT], now: Instant,
    ) -> Notice {
        self.step_on_frame(proof, available, now, Instant::now())
    }

    pub(crate) fn step_on_frame(
        &mut self,
        proof: &Verified<'_>,
        available: [bool; SLOT_COUNT],
        now: Instant,
        processing_started: Instant,
    ) -> Notice {
        let t = proof.base_tick();
        let display = proof.spectator_tick().floor() as i32;
        let phase = display - t;
        let slot = proof.slot();
        if !available[slot] {
            self.interrupt();
            return Notice::Hold;
        }
        if self.last.is_some_and(|(tick, at)| {
            display < tick
                || display - tick > 32
                || now.saturating_duration_since(at).as_secs_f32() > 0.5
        }) {
            self.interrupt();
            self.evaluated = Some(t);
            self.desk.program = Some(slot);
            self.last = Some((display, now));
            self.reason = "clock_jump";
            return Notice::Hold;
        }
        if self.desk.program != Some(slot) {
            self.interrupt();
        }
        if self.last.is_none_or(|(tick, _)| tick != display) {
            self.last = Some((display, now));
        }
        let d = &mut self.desk;
        d.program = Some(slot);
        d.display = Some(display);
        // resolve() and update_preview() measure actual work for the 125ms
        // deadline. Never subtract a virtual spectator instant from wall time.
        d.last_progress = processing_started;
        d.preview.check_availability(&available);
        if d.standby.is_some_and(|s| !available[s.slot] || t > s.due)
            || d.offer.is_some_and(|o| !available[o.slot])
        {
            d.end_offer("unavailable");
        }
        if let Some(o) = &mut d.offer {
            o.remaining = (2. - (display - o.tick) as f32 / 64.)
                .min(2. - now.saturating_duration_since(o.start).as_secs_f32());
            if o.remaining <= 0. {
                d.end_offer("expired");
            }
        }
        if self.evaluated != Some(t) {
            self.evaluated = Some(t);
            if phase >= RESERVE {
                d.end_offer("late_playhead");
                self.reason = "late_playhead";
            } else {
                d.recording = proof.snapshot();
                // Monitor guarantees eight history bins plus one of the
                // complete 39/55/67/79 bin prefixes. Never pad to 20 seconds.
                let base = 8 * 16;
                let end = d.recording.samples.last().and_then(|s| *s).unwrap().tick;
                let start = t - base as i32;
                let span = Span::Sealed { start, end };
                let cap = (end - start + RESERVE) as usize;
                let result = d
                    .recording
                    .evaluate_span(span, base, cap, slot, Mode::Scenes);
                #[cfg(test)]
                if let Some(expected) = proof.decide(Mode::Scenes)
                    && let Ok((actual, _)) = &result
                {
                    assert_eq!(&expected, actual, "verified live prefix mismatch");
                }
                self.reason = d.resolve(span, base, cap, t, phase, &result, available, now);
            }
        }
        if let Some((q, seconds)) = d.cue() {
            Notice::Switch(q, seconds)
        } else if let Some((q, seconds, push)) = d.preparation() {
            Notice::Prepare(q, seconds, push)
        } else if let Some((q, seconds)) = d.preview() {
            Notice::Possible(q, seconds)
        } else {
            Notice::Hold
        }
    }
}
