//! Camera-specific interpretation of the cached base model settings.
use crate::content::hero_models;
use bevy::prelude::Vec3;
pub(super) use hero_models::CameraProfile as Profile;

pub(super) struct Offsets {
    pub(super) height: f32,
    pub(super) back: f32,
    pub(super) right: f32,
}

#[derive(Clone, Default)]
pub(super) struct OffsetMotion {
    stages: Option<(Vec3, Vec3)>,
}

impl OffsetMotion {
    pub(super) fn advance(&mut self, offsets: Offsets, dt: f32) -> Offsets {
        let target = Vec3::new(offsets.height, offsets.back, offsets.right);
        let (lead, shown) = self.stages.get_or_insert((target, target));
        if shown.abs_diff_eq(target, 1e-5) {
            // First sample or settled: use the exact authored values, so a
            // stationary shot can reuse its collision result indefinitely.
            *lead = target;
            *shown = target;
            return offsets;
        }

        // Two cascaded lags at the normal pose fade rate have the same mean
        // delay as shoulder release (2/15 = 1/7.5 s), but no initial kick.
        // Integrate both together for this dt, not as two discrete lerps.
        // Cancel only momentum past a changed target or away from it.
        *lead = (*lead).clamp(shown.min(target), shown.max(target));
        let x = 15. * dt;
        let decay = (-x).exp();
        let step = (target - *shown) * (1. - (1. + x) * decay)
            + (*lead - *shown) * (x * decay);
        *lead += (target - *lead) * (1. - decay);
        *shown += step.clamp_length_max(5. * dt);
        Offsets {
            height: shown.x,
            back: shown.y,
            right: shown.z,
        }
    }
}

pub(super) fn for_hero(hero: u32) -> Option<Profile> {
    hero_models::for_hero(hero)?.camera
}

impl Profile {
    pub(super) fn offsets(self, ducked: bool, zoomed: bool, on_cable: bool) -> Offsets {
        // Only the primary's transmitted m_bIsZoomed selects the aiming boom.
        // Treat zip offsets as deltas: zero is neutral, height may be negative.
        let height = if ducked {
            self.crouching
        } else {
            self.standing
        };
        Offsets {
            height: height + if on_cable { self.zip_height } else { 0. },
            back: if zoomed { self.aiming } else { self.back },
            right: self.right + if on_cable { self.zip_right } else { 0. },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"<!-- kv3 -->
{
    m_flCameraBackOffset = 400
    CitadelCameraSettings_t =
    {
        m_flCameraBackOffsetAiming = 77.28
        m_flCameraSideOffsetZiplining = -10
        m_flCameraHeightOffsetZiplining = -25
        m_flCameraBackOffset = 94.76
        m_flCameraHeightCrouching = 50.6
        m_flCameraHeightStanding = 79.12
        m_vCameraParrotOffset = [ -10, -10, 10 ]
        m_flCameraSideOffset = -31.28
    }
    m_flCameraSideOffset = 900
}"#;

    #[test]
    fn exact_scoped_keys_preserve_fractions_and_source_axes() {
        let p = Profile::parse(&TEXT.replace('\n', "\r\n")).unwrap();
        let base = p.offsets(false, false, false);
        assert!((base.back - 0.9476).abs() < 1e-6);
        assert!((base.right - 0.3128).abs() < 1e-6);
        assert!((base.height - 0.7912).abs() < 1e-6);
        let riding = p.offsets(true, true, true);
        assert!((riding.back - 0.7728).abs() < 1e-6);
        assert!((riding.right - 0.4128).abs() < 1e-6);
        assert!((riding.height - 0.256).abs() < 1e-6);
    }

    #[test]
    fn malformed_or_incomplete_camera_blocks_are_not_profiles() {
        for text in [
            TEXT.replace("CitadelCameraSettings_t", "OtherCitadelCameraSettings_t"),
            TEXT.replace("m_flCameraBackOffset = 94.76", ""),
            TEXT.replace("m_flCameraSideOffset = -31.28", ""),
            TEXT.replace("94.76", "NaN"),
            TEXT.replace("94.76", "inf"),
            TEXT.replace("94.76", "-1"),
            TEXT.replace("94.76", "1e25"),
            TEXT.replace("94.76", "94.76\nm_flCameraBackOffset = 10"),
            TEXT.split_once('}').unwrap().0.to_owned(),
        ] {
            assert!(Profile::parse(&text).is_none(), "{text}");
        }
    }
}
