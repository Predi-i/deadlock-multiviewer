//! A tentative read of the next Scenes decision. Only the normal pass may
//! issue a cue. Clocks below are absolute replay ticks, never render frames.
use super::{Desk, Mode, RESERVE, SLOT_COUNT, Span};
use crate::dlns::window::STEP;

const LEAD: i32 = 3 * 64;

#[cfg(test)]
mod archived;

#[derive(Default)]
pub(super) struct Tracker {
    streak: Option<(usize, i32, u8)>,
    shown: Option<(usize, i32)>,
    next: i32,
}

impl Tracker {
    pub(super) fn clear(&mut self) {
        self.streak = None;
        self.shown = None;
    }

    pub(super) fn check_availability(&mut self, available: &[bool; SLOT_COUNT]) {
        if self.shown.is_some_and(|(q, _)| !available[q])
            || self.streak.is_some_and(|(q, _, _)| !available[q])
        {
            self.clear();
        }
    }

    fn observe(&mut self, t: i32, q: usize, allowed: bool) {
        let count = match self.streak {
            Some((prior, last, n)) if prior == q && t - last == STEP => n.saturating_add(1),
            _ => 1,
        };
        self.streak = Some((q, t, count));
        if count >= 3 && allowed && t >= self.next {
            self.shown = Some((q, t + LEAD));
            self.next = t + 8 * 64;
            self.streak = None;
        }
    }
}

impl Desk {
    pub(crate) fn preview(&self) -> Option<(usize, u32)> {
        let (q, until) = self.preview.shown?;
        let left = until.checked_sub(self.display?)?;
        (left > 0).then_some((q, (left as u32).div_ceil(64)))
    }

    pub(super) fn update_preview(
        &mut self,
        span: Span<'_>,
        base: usize,
        cap: usize,
        available: &[bool; SLOT_COUNT],
    ) {
        let Some(t) = self.recording.samples[base / 16].map(|s| s.tick) else {
            self.preview.clear();
            return;
        };
        if self.preview().is_some() {
            return; // Hold a single address. Never restart its countdown.
        }
        self.preview.shown = None;
        let Some(p) = self.program else {
            self.preview.clear();
            return;
        };
        let future = base + LEAD as usize;
        if t + 2 * STEP < self.preview.next || t + LEAD + 128 > span.end() {
            self.preview.clear();
            return;
        }
        // Keep the original cap. For live bursts 79/67/55 bins leave
        // 67/55/43 after shifting 12. Use only a supported complete prefix.
        let predicted = self
            .recording
            .evaluate_span(span, future, cap, p, Mode::Scenes);
        let q = match predicted {
            Ok((decision, 28)) => decision.slot,
            Ok((decision, 16 | 0)) if matches!(span, Span::Sealed { .. }) => decision.slot,
            _ => None,
        };
        let Some(q) = q.filter(|&q| {
            available[q]
                && q != p
                && self.recording.samples[base / 16..=future / 16]
                    .iter()
                    .all(|s| s.is_some_and(|s| s.active[q] && s.active[p]))
        }) else {
            self.preview.clear();
            return;
        };
        let on_time = self.last_progress.elapsed().as_secs_f64()
            + (self.display.unwrap_or(t) - t) as f64 / 64.
            <= RESERVE as f64 / 64.;
        self.preview
            .observe(t, q, on_time && self.budget.clone().allow(t + LEAD));
    }

    #[cfg(test)]
    pub(crate) fn preview_test_desk() -> Self {
        let mut desk = Self::for_test(Mode::Scenes, Some(1), None);
        desk.display = Some(129);
        desk.preview.shown = Some((2, 129 + LEAD));
        desk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_requires_contiguous_agreement_and_never_renews_on_repetition() {
        let mut x = Tracker::default();
        for (t, q) in [(1, 2), (17, 2), (33, 3), (65, 3), (81, 3)] {
            x.observe(t, q, true);
            assert!(x.shown.is_none());
        }
        x.observe(97, 3, false);
        assert!(x.shown.is_none());
        x.observe(113, 3, true);
        assert_eq!(x.shown, Some((3, 305)));
        x.check_availability(&std::array::from_fn(|i| i != 3));
        for t in (129..625).step_by(16) {
            x.observe(t, 3, true);
            assert!(x.shown.is_none());
        }
        x.observe(625, 3, true);
        assert_eq!(x.shown, Some((3, 817)));
    }

    #[test]
    fn preview_expires_without_acceptance_or_budget_and_clears_on_manual_input() {
        let mut d = Desk::preview_test_desk();
        assert_eq!(d.preview(), Some((2, 3)));
        assert!(d.cue().is_none());
        d.display = Some(320);
        assert_eq!(d.preview(), Some((2, 1)));
        d.display = Some(321);
        assert!(d.preview().is_none());
        assert!(d.cue().is_none());
        assert!(d.budget.0.is_empty());
        for case in 0..4 {
            let mut d = Desk::preview_test_desk();
            match case {
                0 => d.take(3),
                1 => d.set_mode(Mode::Mix),
                2 => d.hold("stalled"),
                _ => d.restart(),
            }
            assert!(d.preview().is_none());
            assert!(d.cue().is_none());
        }
    }
}
