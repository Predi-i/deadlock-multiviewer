use super::{
    clips::{ActionClips, AnimationSet, Clip},
    gait::Gait,
};
use crate::{
    TICKS_PER_SECOND,
    match_state::{
        Player,
        animation::{AbilityMotion, AbilityPhase, AbilityPlayback, AnimationPlayback},
    },
};
use bevy::{animation::graph::AnimationNodeIndex, prelude::*};

#[derive(Clone, Copy)]
pub(super) struct TimedPose {
    pub(super) node: AnimationNodeIndex,
    pub(super) time: f32,
    pub(super) action: bool,
    pub(super) overlay: bool,
}

#[derive(Default)]
pub(super) struct TimedLayers {
    pub(super) body: Option<TimedPose>,
    pub(super) overlay: Option<TimedPose>,
}

#[derive(Clone, Copy)]
enum Playback {
    Once,
    Loop,
    Hold,
}

fn age(clock: f64, tick: i32) -> f32 {
    ((clock - f64::from(tick)) / TICKS_PER_SECOND) as f32
}

fn at(
    clip: Option<&Clip>,
    clips: &Assets<AnimationClip>,
    elapsed: f32,
    mode: Playback,
) -> Option<TimedPose> {
    let clip = clip?;
    let duration = clip.duration(clips);
    let elapsed = elapsed * clip.speed;
    if elapsed < 0. || duration <= 0. {
        return None;
    }
    let time = match mode {
        Playback::Once if elapsed >= duration => return None,
        Playback::Loop => elapsed.rem_euclid(duration),
        _ => elapsed.min(duration),
    };
    Some(TimedPose {
        node: clip.node,
        time,
        action: true,
        overlay: clip.overlay,
    })
}

fn action(
    action: &ActionClips,
    clips: &Assets<AnimationClip>,
    state: AbilityPlayback,
    current: AbilityMotion,
    on_ground: bool,
    clock: f64,
) -> Option<TimedPose> {
    let find = |name| action.phases.get(name);
    let air = !on_ground;
    let any = |air_name, name| {
        if air && let Some(clip) = find(air_name) {
            return Some(clip);
        }
        find(name)
    };
    let sample = |clip, tick, mode| at(clip, clips, age(clock, tick), mode);
    if let Some(hit) = state
        .hit_tick
        .and_then(|tick| sample(find("hit"), tick, Playback::Once))
        .or_else(|| {
            state
                .land_tick
                .and_then(|tick| sample(find("land"), tick, Playback::Once))
        })
    {
        return Some(hit);
    }
    match state.phase {
        AbilityPhase::Idle => None,
        AbilityPhase::Windup => sample(any("air_start", "start"), state.phase_tick, Playback::Hold),
        AbilityPhase::Active => {
            let looping = any("air_loop", "loop");
            let start = if state.had_windup {
                None
            } else if current.phase == AbilityPhase::Active && looping.is_some() {
                any("air_start", "start")
            } else if air && state.began_in_air {
                find("air_start")
            } else {
                None
            };
            let start_time = if let Some(clip) = start {
                let duration = clip.duration(clips) / clip.speed;
                let intro = current.intro.unwrap_or(duration);
                let elapsed = age(clock, state.use_tick);
                if elapsed < intro
                    && let Some(pose) = at(
                        Some(clip),
                        clips,
                        elapsed / intro * duration,
                        Playback::Once,
                    )
                {
                    return Some(pose);
                }
                intro
            } else {
                0.
            };
            let cast = any("air_cast", "cast");
            // A movement action can continue while off the ground after its cast
            // bit clears. Only the explicit airborne loop may cover this span.
            let falling = air
                && state.began_in_air
                && find("air_loop").is_some()
                && age(clock, state.use_tick) < 2.;
            if (current.phase == AbilityPhase::Active || falling) && looping.is_some() {
                return at(
                    looping,
                    clips,
                    age(clock, state.phase_tick) - start_time,
                    Playback::Loop,
                );
            }
            if state.land_tick.is_some() && find("land").is_some() {
                return None;
            }
            at(
                cast.or_else(|| any("air_start", "start")),
                clips,
                age(clock, state.use_tick) - start_time,
                Playback::Once,
            )
        }
        AbilityPhase::Recovery => sample(find("end"), state.phase_tick, Playback::Once)
            .or_else(|| sample(any("air_cast", "cast"), state.use_tick, Playback::Once)),
    }
}

pub(super) fn select(
    set: &AnimationSet,
    clips: &Assets<AnimationClip>,
    base: Gait,
    player: &Player,
    playback: &AnimationPlayback,
    on_ground: bool,
    speed: f32,
    clock: f64,
) -> TimedLayers {
    if matches!(
        base,
        Gait::Death | Gait::Stun | Gait::Zipline | Gait::ZiplineBoosted
    ) {
        return TimedLayers::default();
    }
    let mut actions = [None::<(i32, TimedPose)>; 2];
    let mut offer = |tick, pose: TimedPose| {
        let layer = &mut actions[usize::from(pose.overlay)];
        if layer.is_none_or(|(previous, _)| tick >= previous) {
            *layer = Some((tick, pose));
        }
    };
    for (tick, pose) in playback
        .abilities
        .iter()
        .zip(&set.actions)
        .zip(&player.animation.abilities)
        .filter_map(|((state, authored), sample)| {
            let state = (*state)?;
            let sample = (*sample)?;
            action(authored.as_ref()?, clips, state, sample, on_ground, clock)
                .map(|pose| (state.use_tick, pose))
        })
    {
        offer(tick, pose);
    }
    if let Some((tick, name)) = &playback.last_cast
        && let Some((slot, authored)) = set.actions.iter().enumerate().find_map(|(slot, entry)| {
            let authored = entry.as_ref()?;
            (authored.ability.as_ref() == name.as_ref()).then_some((slot, authored))
        })
        && playback.abilities[slot].is_none_or(|p| p.use_tick < *tick)
    {
        let cast = if on_ground {
            None
        } else {
            authored.phases.get("air_cast")
        };
        if let Some(pose) = at(
            cast.or_else(|| authored.phases.get("cast")),
            clips,
            age(clock, *tick),
            Playback::Once,
        ) {
            offer(*tick, pose);
        }
    }
    let [body, overlay] = actions.map(|entry| entry.map(|(_, pose)| pose));
    let ability_playing = body.is_some() || overlay.is_some();
    let mut layers = TimedLayers { body, overlay };
    let motion = match base {
        Gait::Air => playback.airborne_tick.map(|tick| ("jump", tick)),
        _ if base.is_stride() || matches!(base, Gait::Idle | Gait::CrouchIdle) => {
            playback.landed_tick.map(|tick| ("land", tick))
        }
        _ => None,
    };
    if layers.body.is_none()
        && let Some((name, tick)) = motion
        && let Some(mut pose) = at(
            set.extras.get(name),
            clips,
            age(clock, tick),
            Playback::Once,
        )
    {
        pose.action = false;
        layers.body = Some(pose);
    }
    if ability_playing
        || matches!(base, Gait::Slide | Gait::Melee | Gait::DashGround)
        || base.is_air_dash()
    {
        return layers;
    }
    let Some(tick) = playback.reload_tick else {
        return layers;
    };
    let name = if base == Gait::Air {
        "reload_air"
    } else if player.flags.ducked {
        "reload_crouch"
    } else if speed > 0.5 {
        "reload_run"
    } else {
        "reload_idle"
    };
    let upper = set
        .extras
        .get(format!("upper/{name}").as_str())
        .or_else(|| set.extras.get("upper/reload_idle"));
    let stationary = matches!(base, Gait::Idle | Gait::CrouchIdle);
    let clip = upper.or_else(|| stationary.then(|| set.extras.get("reload_idle")).flatten());
    if let Some(pose) = at(clip, clips, age(clock, tick), Playback::Once) {
        if pose.overlay {
            layers.overlay = Some(pose);
        } else if layers.body.is_none() {
            layers.body = Some(pose);
        }
    }
    layers
}

pub(super) fn shot_age(clock: f64, playback: &AnimationPlayback) -> Option<f32> {
    playback
        .shot_tick
        .map(|tick| age(clock, tick))
        .filter(|&t| t >= 0.)
}
