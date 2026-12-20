//! Observed camera and optional advice have fixed, separate roles. Neither is OBS output.
use crate::{SLOT_COUNT, dlns::Notice};

pub(super) struct Fields {
    pub camera: String,
    pub phase: &'static str,
    pub advice: String,
}

/// A candidate cannot reuse the observed identity. Return no view on invalid/stale input.
/// Camera names are supplied from this frame's validated roster, never a previous offer.
pub(super) fn game_fields(
    current: Option<usize>,
    verified: bool,
    notice: Notice,
    name: impl Fn(usize) -> String,
) -> Option<Fields> {
    let own = current.filter(|&slot| verified && slot < SLOT_COUNT)?;
    let target = |s: usize| s < SLOT_COUNT && s != own;
    let (phase, advice) = match notice {
        Notice::Hold => ("ADVICE", "No switch suggested".into()),
        Notice::Possible(q, s) if target(q) => (
            "POSSIBLE / NO CUT",
            format!("{}   ~{s}s", name(q).trim_end()),
        ),
        Notice::Prepare(q, s, true) if target(q) => (
            "HOLD GUARDIAN / POSSIBLE NEXT",
            format!("{}   in {s}s", name(q).trim_end()),
        ),
        Notice::Prepare(q, s, false) if target(q) => (
            "STANDBY / NO CUT",
            format!("{}   in {s}s", name(q).trim_end()),
        ),
        Notice::Switch(q, s) if target(q) && s.is_finite() && s > 0. && s <= 2. => {
            // Floor, never round the remaining decision time up. An almost-expired
            // offer must not appear fresh after a glance back from the switcher.
            let left = if s < 0.1 {
                "<0.1s".into()
            } else {
                format!("{:.1}s", (s * 10.).floor() / 10.)
            };
            (
                "OPTIONAL SWITCH NOW",
                format!("{}   {left} left", name(q).trim_end()),
            )
        }
        _ => return None,
    };
    Some(Fields {
        camera: name(own).trim_end().to_owned(),
        phase,
        advice,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fields(pov: Option<usize>, valid: bool, n: Notice) -> Option<Fields> {
        game_fields(pov, valid, n, |s| {
            format!("#{} {}", s + 1, if s == 0 { "Bebop" } else { "Ivy" })
        })
    }
    #[test]
    fn current_hero_never_becomes_an_offer_or_a_tally() {
        for (n, phase, want) in [
            (Notice::Hold, "ADVICE", "No switch suggested"),
            (Notice::Possible(8, 3), "POSSIBLE / NO CUT", "#9 Ivy   ~3s"),
            (
                Notice::Prepare(8, 5, false),
                "STANDBY / NO CUT",
                "#9 Ivy   in 5s",
            ),
            (
                Notice::Prepare(8, 6, true),
                "HOLD GUARDIAN / POSSIBLE NEXT",
                "#9 Ivy   in 6s",
            ),
            (
                Notice::Switch(8, 1.8),
                "OPTIONAL SWITCH NOW",
                "#9 Ivy   1.8s left",
            ),
            (
                Notice::Switch(8, 0.125),
                "OPTIONAL SWITCH NOW",
                "#9 Ivy   0.1s left",
            ),
            (
                Notice::Switch(8, 0.25),
                "OPTIONAL SWITCH NOW",
                "#9 Ivy   0.2s left",
            ),
            (
                Notice::Switch(8, 0.5),
                "OPTIONAL SWITCH NOW",
                "#9 Ivy   0.5s left",
            ),
            (
                Notice::Switch(8, 0.02),
                "OPTIONAL SWITCH NOW",
                "#9 Ivy   <0.1s left",
            ),
        ] {
            let frame = fields(Some(0), true, n).unwrap();
            assert_eq!(frame.camera, "#1 Bebop");
            assert_eq!((frame.phase, frame.advice.as_str()), (phase, want));
        }
    }
    #[test]
    fn an_interrupted_or_unconfirmed_view_never_labels_a_camera() {
        let take = Notice::Switch(8, 1.);
        assert!(fields(None, true, take).is_none());
        assert!(fields(Some(0), false, take).is_none());
        assert!(fields(Some(SLOT_COUNT), true, take).is_none());
        for n in [
            Notice::Prepare(SLOT_COUNT, 4, true),
            Notice::Possible(0, 3),
            Notice::Switch(0, 1.),
            Notice::Switch(8, 0.),
            Notice::Switch(8, 2.1),
            Notice::Switch(8, f32::NAN),
        ] {
            assert!(fields(Some(0), true, n).is_none());
        }
    }
}
