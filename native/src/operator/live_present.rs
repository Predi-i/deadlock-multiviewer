//! Operator copy only. GAME is the observed Deadlock POV, not OBS PROGRAM.
use crate::{SLOT_COUNT, dlns::Notice};

/// Only the verified game camera is current. Do not present an advisory as a cut.
pub(super) fn game_line(
    current: Option<usize>,
    verified: bool,
    notice: Notice,
    name: impl Fn(usize) -> String,
) -> Option<String> {
    let current = current.filter(|&slot| verified && slot < SLOT_COUNT)?;
    let id = current + 1;
    let valid_target = |slot: usize| slot != current && slot < SLOT_COUNT;
    Some(match notice {
        Notice::Hold => format!("GAME {} | NO SWITCH CUE", name(current).trim_end()),
        Notice::Possible(q, s) if valid_target(q) => {
            format!("GAME #{id} | POSSIBLE {} ~{s}s", name(q).trim_end())
        }
        Notice::Prepare(q, s, true) if valid_target(q) => {
            format!(
                "GAME #{id}: HOLD T1 | POSSIBLE {} in {s}s",
                name(q).trim_end()
            )
        }
        Notice::Prepare(q, s, false) if valid_target(q) => {
            format!("GAME #{id} | STANDBY {} in {s}s", name(q).trim_end())
        }
        Notice::Switch(q, s) if valid_target(q) && s.is_finite() && s > 0. => {
            format!("GAME #{id} | SWITCH TO {}   {s:.1}s", name(q).trim_end())
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(pov: Option<usize>, ok: bool, notice: Notice) -> Option<String> {
        game_line(pov, ok, notice, |s| format!("#{} Ivy", s + 1))
    }

    #[test]
    fn current_game_camera_is_not_the_next_angle_or_obs_program() {
        for (notice, expected) in [
            (Notice::Hold, "GAME #1 Ivy | NO SWITCH CUE"),
            (Notice::Possible(8, 3), "GAME #1 | POSSIBLE #9 Ivy ~3s"),
            (
                Notice::Prepare(8, 5, false),
                "GAME #1 | STANDBY #9 Ivy in 5s",
            ),
            (
                Notice::Prepare(8, 6, true),
                "GAME #1: HOLD T1 | POSSIBLE #9 Ivy in 6s",
            ),
            (Notice::Switch(8, 1.8), "GAME #1 | SWITCH TO #9 Ivy   1.8s"),
        ] {
            assert_eq!(line(Some(0), true, notice).as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_missing_confirmation_or_an_invalid_offer_cannot_label_a_camera() {
        let take = Notice::Switch(8, 1.);
        assert_eq!(line(None, true, take), None);
        assert_eq!(line(Some(0), false, take), None);
        assert_eq!(line(Some(SLOT_COUNT), true, take), None);
        for n in [
            Notice::Prepare(SLOT_COUNT, 4, true),
            Notice::Possible(0, 3),
            Notice::Switch(0, 1.),
            Notice::Switch(8, 0.),
            Notice::Switch(8, f32::NAN),
        ] {
            assert_eq!(line(Some(0), true, n), None);
        }
    }
}
