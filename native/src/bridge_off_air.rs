//! Offline fixture only. In this experiment a human comparison is a
//! statement about the viewer's selected source, not a match ID supplied
//! by the game. This state machine has no handle to the command transport.
use super::{CameraEpoch, TAKE_CLOCK_MAX_AGE_SECS};
use crate::dlns::live::Verified;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Gesture {
    Observe,
    PressCheck,
    ReleaseCheck,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Status {
    Unavailable,
    CheckMatchAndHero,
    OperatorChecked,
    MatchOnly,
}

#[derive(Default)]
pub(super) struct Practice {
    pressed: Option<(CameraEpoch, Instant)>,
    checked: Option<CameraEpoch>,
    checked_source: Option<super::SourceEpoch>,
    last: Option<(CameraEpoch, Instant, f64)>,
    advanced: Option<Instant>,
}

impl Practice {
    /// This is deliberately separate from a real bridge acknowledgment.
    /// No raw angle, telemetry or gesture alone constitutes a human check.
    pub(super) fn observe(
        &mut self,
        action: Gesture,
        source: Option<CameraEpoch>,
        proof: Option<&Verified<'_>>,
        now: Instant,
    ) -> Status {
        let evidence = source.zip(proof).and_then(|(key, verified)| {
            key.agrees_with(verified).then_some((key, verified.spectator_tick()))
        });
        self.transition(action, evidence, now)
    }

    fn transition(
        &mut self,
        action: Gesture,
        evidence: Option<(CameraEpoch, f64)>,
        now: Instant,
    ) -> Status {
        let Some((key, tick)) = evidence.filter(|(key, tick)| {
            key.source.selected_match != 0 && key.source.opened_at <= now
                && key.hero != 0 && key.controller > 0
                && key.slot < crate::SLOT_COUNT && tick.is_finite() && *tick >= 1.
        }) else {
            *self = Self::default();
            return Status::Unavailable;
        };
        if action == Gesture::Cancel {
            *self = Self::default();
            return Status::Unavailable;
        }
        if let Some((last, at, before)) = self.last {
            let elapsed = now.saturating_duration_since(at).as_secs_f64();
            let gap = now < at || elapsed >= TAKE_CLOCK_MAX_AGE_SECS
                || tick < before || tick > before + 64. * (elapsed + 1.);
            if tick > before { self.advanced = Some(now); }
            if gap || last.source != key.source {
                *self = Self::default();
            } else if last != key {
                self.pressed = None;
                self.checked = None;
            }
        }
        let changed_at = *self.advanced.get_or_insert(now);
        if now.saturating_duration_since(changed_at).as_secs_f64() >= TAKE_CLOCK_MAX_AGE_SECS {
            self.pressed = None;
            self.checked = None;
            self.checked_source = None;
            return Status::Unavailable;
        }
        self.last = Some((key, now, tick));
        match action {
            Gesture::PressCheck => {
                self.pressed = Some((key, now));
            }
            Gesture::ReleaseCheck => {
                if let Some((start, at)) = self.pressed.take()
                    && start == key
                    && now.checked_duration_since(at).is_some_and(|age| {
                        age.as_secs_f64() < TAKE_CLOCK_MAX_AGE_SECS
                    })
                {
                    self.checked = Some(key);
                    self.checked_source = Some(key.source);
                }
            }
            _ => {}
        }
        match self.checked {
            Some(original) if original == key => Status::OperatorChecked,
            _ if self.checked_source == Some(key.source) => Status::MatchOnly,
            _ => Status::CheckMatchAndHero,
        }
    }
}

#[test]
fn off_air_never_confuses_a_manual_check_with_identity_or_an_old_offer() {
    use super::SourceEpoch;
    use Gesture::*;
    use Status::*;
    use std::time::Duration;
    let now = Instant::now();
    let a = CameraEpoch {
        source: SourceEpoch { selected_match: 11, opened_at: now, generation: 1 },
        slot: 1, hero: 12, controller: 2, generation: 1,
    };
    let b = CameraEpoch { slot: 3, hero: 4, controller: 5, generation: 2, ..a };
    let returned = CameraEpoch { generation: 3, ..a };
    let mut session = Practice::default();
    let action = |state: &mut Practice, event, key| {
        state.transition(event, Some((key, 2000.)), now)
    };
    assert_eq!(action(&mut session, ReleaseCheck, a), CheckMatchAndHero);
    assert_eq!(action(&mut session, PressCheck, a), CheckMatchAndHero);
    assert_eq!(action(&mut session, ReleaseCheck, returned), CheckMatchAndHero);
    assert_eq!(action(&mut session, PressCheck, a), CheckMatchAndHero);
    assert_eq!(action(&mut session, ReleaseCheck, a), OperatorChecked);
    assert_eq!(action(&mut session, Observe, b), MatchOnly);
    assert_eq!(action(&mut session, Observe, a), MatchOnly);
    assert_eq!(action(&mut session, Observe, returned), MatchOnly);

    for altered in [
        SourceEpoch { selected_match: 22, ..a.source },
        SourceEpoch { generation: 2, ..a.source },
        SourceEpoch { opened_at: now + Duration::from_secs(2), ..a.source },
    ] {
        let mut s = Practice::default();
        action(&mut s, PressCheck, a);
        action(&mut s, ReleaseCheck, a);
        assert_eq!(action(&mut s, Observe, CameraEpoch { source: altered, ..a }),
            if altered.opened_at > now { Unavailable } else { CheckMatchAndHero });
    }
    for (tick, time, expected) in [
        (f64::NAN, now, Unavailable),
        (1999., now, CheckMatchAndHero),
        (2200., now, CheckMatchAndHero),
        (2000., now + Duration::from_millis(1500), CheckMatchAndHero),
    ] {
        let mut s = Practice::default();
        action(&mut s, PressCheck, a);
        action(&mut s, ReleaseCheck, a);
        assert_eq!(s.transition(Observe, Some((a, tick)), time), expected);
        assert!(s.checked.is_none());
    }
    let mut paused = Practice::default();
    action(&mut paused, PressCheck, a);
    action(&mut paused, ReleaseCheck, a);
    assert_eq!(paused.transition(Observe, Some((a, 2000.)), now + Duration::from_secs(1)),
        OperatorChecked);
    assert_eq!(paused.transition(Observe, Some((a, 2000.)), now + Duration::from_millis(1500)),
        Unavailable);
    assert_eq!(paused.transition(Observe, Some((a, 2064.)), now + Duration::from_secs(2)),
        CheckMatchAndHero);
    action(&mut session, PressCheck, returned);
    assert_eq!(action(&mut session, Cancel, returned), Unavailable);
    assert_eq!(action(&mut session, ReleaseCheck, returned), CheckMatchAndHero);
    action(&mut session, PressCheck, a);
    assert_eq!(session.transition(Observe, None, now), Unavailable);
    assert_eq!(action(&mut session, ReleaseCheck, a), CheckMatchAndHero);
}
