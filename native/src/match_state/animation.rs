use crate::TICKS_PER_SECOND;
use std::sync::Arc;

pub(crate) const SIGNATURE_SLOTS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AbilityPhase {
    #[default]
    Idle,
    Windup,
    Active,
    Recovery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AbilityMotion {
    pub(crate) handle: u32,
    pub(crate) serial: u32,
    pub(crate) subclass: Option<u32>,
    pub(crate) completed: f32,
    pub(crate) phase: AbilityPhase,
    pub(crate) hit: bool,
    pub(crate) hit_on_release: bool,
    pub(crate) intro: Option<f32>,
}

/// Adjacent frames with identical recorded signals share a sample. Normalized
/// and synthetic inputs with no captured activity allocate nothing.
#[derive(Clone, Debug, Default)]
pub(crate) struct PawnAnimation {
    pub(crate) shared: Option<Arc<AnimationSample>>,
    /// Confirmed on this tick only. This pawn received the defender's stun.
    pub(crate) parried_by: Option<u32>,
}

impl std::ops::Deref for PawnAnimation {
    type Target = AnimationSample;

    fn deref(&self) -> &Self::Target {
        static EMPTY: AnimationSample = AnimationSample {
            parry: None,
            guard: None,
            abilities: [None; SIGNATURE_SLOTS],
            reloading: false,
            zoomed: false,
        };
        self.shared.as_deref().unwrap_or(&EMPTY)
    }
}

// Camera and timeline fixtures may toggle a flag on a cloned player.
#[cfg(test)]
impl std::ops::DerefMut for PawnAnimation {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(self.shared.get_or_insert_with(Default::default))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AnimationSample {
    pub(crate) parry: Option<ParrySample>,
    pub(crate) guard: Option<ParryWindow>,
    pub(crate) abilities: [Option<AbilityMotion>; SIGNATURE_SLOTS],
    pub(crate) reloading: bool,
    pub(crate) zoomed: bool,
}

impl PawnAnimation {
    pub(crate) fn ultimate_active(&self) -> bool {
        self.abilities[3].is_some_and(|m| m.phase == AbilityPhase::Active)
    }
}

/// Original particle phases remain independent of inferred state. One window
/// may have both a start and a success at the very same tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParryResult {
    Deflected,
    ReflectedAbility,
    SuccessUnspecified,
    Miss,
    Interrupted,
    UnknownEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParryWindow {
    pub(crate) first: i32,
    pub(crate) active_index: Option<u32>,
    pub(crate) override_fx: bool,
    pub(crate) result: Option<(i32, ParryResult)>,
    pub(crate) stopped: Option<i32>,
}

/// Raw GameTime fields are in server seconds. A missing mask is not an explicit clear.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ParrySample {
    pub(crate) owner: u32,
    pub(crate) owner_serial: u32,
    pub(crate) ability: u32,
    pub(crate) ability_serial: u32,
    pub(crate) subclass: Option<u32>,
    pub(crate) wire_slot: Option<u32>,
    pub(crate) predicted: Option<bool>,
    pub(crate) enabled: Option<bool>,
    pub(crate) disabled: Option<bool>,
    pub(crate) start: Option<f32>,
    pub(crate) duration: Option<f32>,
    pub(crate) parried: Option<bool>,
    pub(crate) success_end: Option<f32>,
    pub(crate) cooldown_end: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AbilityPlayback {
    pub(crate) phase: AbilityPhase,
    pub(crate) phase_tick: i32,
    pub(crate) use_tick: i32,
    pub(crate) began_in_air: bool,
    pub(crate) had_windup: bool,
    pub(crate) hit_tick: Option<i32>,
    pub(crate) land_tick: Option<i32>,
    saw_air: bool,
}

#[derive(Default)]
pub(crate) struct AnimationPlayback {
    pub(crate) abilities: [Option<AbilityPlayback>; SIGNATURE_SLOTS],
    pub(crate) last_cast: Option<(i32, Arc<str>)>,
    pub(crate) reload_tick: Option<i32>,
    pub(crate) shot_tick: Option<i32>,
    pub(crate) airborne_tick: Option<i32>,
    pub(crate) landed_tick: Option<i32>,
}

impl AbilityPlayback {
    pub(crate) fn update(
        previous: Option<AbilityMotion>,
        current: AbilityMotion,
        playback: Option<Self>,
        tick: i32,
        on_ground: bool,
    ) -> Option<Self> {
        let previous = previous.filter(|old| {
            old.handle == current.handle
                && old.serial == current.serial
                && old.subclass == current.subclass
        });
        let playback = playback.filter(|_| previous.is_some());
        let cast =
            previous.is_some_and(|old| current.completed > 0. && current.completed > old.completed);
        let phase = current.phase;
        if cast
            || (phase != AbilityPhase::Idle
                && (playback.is_none()
                    || (phase == AbilityPhase::Windup
                        && previous.is_none_or(|old| old.phase != phase))))
        {
            let windup = playback.filter(|old| old.phase == AbilityPhase::Windup);
            return Some(Self {
                phase: if phase == AbilityPhase::Idle || (cast && phase == AbilityPhase::Windup) {
                    AbilityPhase::Active
                } else {
                    phase
                },
                use_tick: tick,
                phase_tick: tick,
                began_in_air: windup.map_or(!on_ground, |old| old.began_in_air),
                had_windup: windup.is_some(),
                hit_tick: current.hit.then_some(tick),
                land_tick: None,
                saw_air: !on_ground,
            });
        }
        let mut playback = playback?;
        let previous = previous?;
        if phase != previous.phase {
            if playback.phase == AbilityPhase::Windup && phase == AbilityPhase::Idle {
                return None;
            }
            let next_phase = if phase == AbilityPhase::Idle {
                AbilityPhase::Recovery
            } else {
                phase
            };
            if playback.phase != next_phase {
                playback.phase = next_phase;
                playback.phase_tick = tick;
            }
            if next_phase == AbilityPhase::Recovery && previous.hit_on_release {
                playback.hit_tick.get_or_insert(tick);
            }
        }
        if phase != AbilityPhase::Idle
            || tick.saturating_sub(playback.use_tick) < 2 * TICKS_PER_SECOND as i32
        {
            if current.hit && !previous.hit {
                playback.hit_tick.get_or_insert(tick);
            }
            if playback.saw_air && on_ground {
                playback.land_tick.get_or_insert(tick);
            }
            playback.saw_air |= !on_ground;
        }
        Some(playback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(completed: f32, phase: AbilityPhase) -> AbilityMotion {
        AbilityMotion {
            handle: 12,
            completed,
            phase,
            ..Default::default()
        }
    }

    #[test]
    fn cast_uses_observed_edges_and_preserves_airborne_start() {
        let idle = sample(10., AbilityPhase::Idle);
        assert!(AbilityPlayback::update(None, idle, None, 100, true).is_none());
        let windup = sample(10., AbilityPhase::Windup);
        let prep = AbilityPlayback::update(Some(idle), windup, None, 109, false).unwrap();
        let active = sample(11., AbilityPhase::Active);
        let falling =
            AbilityPlayback::update(Some(windup), active, Some(prep), 119, false).unwrap();
        assert_eq!(falling.use_tick, 119);
        assert!(falling.had_windup && falling.began_in_air);
        let contact =
            AbilityPlayback::update(Some(active), active, Some(falling), 125, true).unwrap();
        assert_eq!(contact.land_tick, Some(125));
        let recovery = sample(11., AbilityPhase::Recovery);
        let recover =
            AbilityPlayback::update(Some(active), recovery, Some(contact), 126, true).unwrap();
        let idle = sample(11., AbilityPhase::Idle);
        let done = AbilityPlayback::update(Some(recovery), idle, Some(recover), 130, true).unwrap();
        assert_eq!((done.phase, done.phase_tick), (AbilityPhase::Recovery, 126));
    }

    #[test]
    fn cancelled_cast_and_reassigned_entity_drop_pending_pose() {
        let idle = sample(0., AbilityPhase::Idle);
        let windup = sample(0., AbilityPhase::Windup);
        let prep = AbilityPlayback::update(Some(idle), windup, None, 11, true).unwrap();
        assert!(AbilityPlayback::update(Some(windup), idle, Some(prep), 12, true).is_none());
        let other = AbilityMotion {
            handle: 0x400c,
            completed: 3.,
            ..idle
        };
        assert!(AbilityPlayback::update(Some(windup), other, Some(prep), 12, true).is_none());
        let make = |serial| AbilityMotion {
            handle: (1016 << 14) | 12,
            serial,
            ..idle
        };
        let prior = AbilityMotion {
            phase: AbilityPhase::Windup,
            ..make(1016)
        };
        let actual = AbilityMotion {
            completed: 3.,
            ..make(2040)
        };
        assert_eq!(prior.handle, actual.handle);
        assert!(AbilityPlayback::update(Some(prior), actual, Some(prep), 12, true).is_none());
    }
}
