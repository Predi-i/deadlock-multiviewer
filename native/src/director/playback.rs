use super::Director;
use crate::{
    alerts::AlertDirector,
    app::BoundedDemo,
    bridge::DeadlockBridge,
    ingest::Message,
    particles::render::{cue_audit_model, cue_audit_particles},
    scene::{map::MidtownReady, warmup::SceneWarmup},
};
use bevy::prelude::*;
use std::{sync::mpsc, time::Instant};

pub(crate) fn read_feed(
    time: Res<Time>,
    map: Res<MidtownReady>,
    warmup: Option<Res<SceneWarmup>>,
    bounded_demo: Option<Res<BoundedDemo>>,
    mut director: ResMut<Director>,
    mut alerts: ResMut<AlertDirector>,
    bridge: Res<DeadlockBridge>,
) {
    let _timing_scope = crate::perf::Phase::Feed.enter();
    let d = &mut *director;
    let mut disconnected = false;
    if let Some(receiver) = &mut d.receiver {
        let rx = receiver
            .get_mut()
            .expect("only the main thread accesses the receiver");
        loop {
            let message = match rx.try_recv() {
                Ok(message) => message,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            };
            match message {
                Message::Status(status) => d.status = status,
                Message::ResolvedRelay(relay) if d.active_match == Some(relay.match_id) => {
                    d.active_relay = Some(relay);
                }
                Message::ResolvedRelay(_) => {}
                Message::Frame(frame, observation) => {
                    if d.last_ingress_tick.is_none_or(|last| last < frame.tick) {
                        if d.last_ingress_tick.is_none() {
                            alerts.clear();
                        }
                        d.last_ingress_tick = Some(frame.tick);
                        if let Some(observation) = observation {
                            d.last_arrival = observation.arrived;
                            d.observations.push(observation);
                        } else {
                            d.last_arrival = Some(Instant::now());
                            d.observations.clear();
                        }
                        alerts.ingest_live_frame(&frame, d.active_match);
                        d.timeline.push_live(frame);
                    }
                }
            }
        }
    }
    if disconnected {
        d.receiver = None;
        d.last_arrival = None;
        d.timeline.reset(super::Source::Live);
        d.observations.clear();
        alerts.clear();
    }
    let mut delta = time.delta_secs_f64();
    if let Some(tick) = d.capture_tick {
        delta = delta.min((f64::from(tick) - d.timeline.clock).max(0.) / crate::TICKS_PER_SECOND);
    }
    let waiting = warmup
        .as_deref()
        .is_some_and(SceneWarmup::hold_initial_rehearsal);
    let starting_rehearsal = waiting && d.timeline.source == super::Source::Demo;
    // Load the first roster and camera pose while holding the rehearsal clock.
    let map_ready = map.ready() && !starting_rehearsal;
    if d.timeline.source == super::Source::Live {
        d.timeline.advance_with_client_clock(
            delta,
            map_ready,
            bridge.client_match_time(d.active_match, Instant::now()),
        );
    } else {
        let auditing = bounded_demo.is_some()
            && (cue_audit_model().is_some() || cue_audit_particles());
        let delta = rehearsal_delta(delta, map_ready, d.capture_tick, auditing);
        d.timeline.advance(delta, map_ready);
    }
}

// A slow update can skip a short cue entirely. Limit only the audit replay
// clock, not the benchmark timer, warmup, or screenshot positioning.
fn rehearsal_delta(delta: f64, ready: bool, capture_tick: Option<i32>, auditing: bool) -> f64 {
    if auditing && ready && capture_tick.is_none() {
        delta.min(1. / crate::TICKS_PER_SECOND)
    } else {
        delta
    }
}

#[cfg(test)]
mod tests {
    use super::rehearsal_delta;

    #[test]
    fn bounded_cue_audit_caps_slow_updates_without_forcing_a_step() {
        let tick = 1. / crate::TICKS_PER_SECOND;
        assert_eq!(rehearsal_delta(4. * tick, true, None, true), tick);
        assert_eq!(rehearsal_delta(tick / 2., true, None, true), tick / 2.);
        assert_eq!(rehearsal_delta(0., true, None, true), 0.);
    }

    #[test]
    fn ordinary_rehearsals_loading_and_capture_keep_their_delta() {
        let slow = 4. / crate::TICKS_PER_SECOND;
        assert_eq!(rehearsal_delta(slow, true, None, false), slow);
        assert_eq!(rehearsal_delta(slow, false, None, true), slow);
        assert_eq!(rehearsal_delta(slow, true, Some(99), true), slow);
    }
}
