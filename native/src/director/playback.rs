use super::Director;
use crate::{
    app::BoundedDemo,
    bridge::DeadlockBridge,
    ingest::Message,
    particles::render::{cue_audit_model, cue_audit_particles},
    scene::{map::MidtownReady, warmup::SceneWarmup},
};
use bevy::prelude::*;
use std::{sync::mpsc, time::Instant};

#[cfg(test)]
#[derive(Resource)]
pub(crate) struct ReceiptProbe(Vec<(i32, Instant, Instant)>);

#[cfg(test)]
impl Director {
    pub(crate) fn attach_recorded_channel(app: &mut App, rx: mpsc::Receiver<Message>) {
        let mut d = Self::new(std::path::PathBuf::new(), Vec::new(), None);
        d.active_match = Some(147950421);
        d.timeline.reset(super::Source::Live);
        d.receiver = Some(std::sync::Mutex::new(rx));
        app.insert_resource(ReceiptProbe(Vec::with_capacity(512)))
            .insert_resource(d);
    }

    pub(crate) fn take_recorded_receipts(app: &mut App) -> Vec<(i32, Instant, Instant)> {
        std::mem::replace(
            &mut app.world_mut().resource_mut::<ReceiptProbe>().0,
            Vec::with_capacity(512),
        )
    }
}

pub(crate) fn read_feed(
    time: Res<Time>,
    map: Res<MidtownReady>,
    warmup: Option<Res<SceneWarmup>>,
    bounded_demo: Option<Res<BoundedDemo>>,
    mut director: ResMut<Director>,
    bridge: Res<DeadlockBridge>,
    #[cfg(test)] mut stamps: Option<ResMut<ReceiptProbe>>,
    #[cfg(test)] sim: Option<Res<crate::bridge::SimTime>>,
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
                    #[cfg(test)]
                    let received = stamps.is_some().then(Instant::now);
                    if d.last_ingress_tick.is_none_or(|last| last < frame.tick) {
                        d.last_ingress_tick = Some(frame.tick);
                        if let Some(observation) = observation {
                            d.last_arrival = observation.arrived;
                            d.observations.push(observation);
                        } else {
                            d.last_arrival = Some(Instant::now());
                        }
                        d.timeline.push_live(frame);
                        #[cfg(test)]
                        if let (Some(q), Some(at)) = (&mut stamps, received) {
                            q.0.push((d.last_ingress_tick.unwrap(), at, Instant::now()));
                        }
                    }
                    // For local `.dem` streaming, keep a ~22s lookahead ahead of the playhead.
                    if d.demo_stream.is_some()
                        && let (Some(first), Some(head)) =
                            (d.timeline.live_first_tick(), d.timeline.live_head_tick())
                        && head - d.timeline.clock.max(first) >= 22.0 * crate::TICKS_PER_SECOND
                    {
                        break;
                    }
                }
            }
        }
    }
    if disconnected {
        d.receiver = None;
        if d.demo_stream.is_none() {
            d.last_arrival = None;
            d.timeline.reset(super::Source::Live);
            d.observations.clear();
            d.lead_secs = None;
        }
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
        if d.demo_stream.is_some() {
            // Streamed `.dem` quick-test mode: play 20s behind decoded head (1x or 2x speed).
            if !d.demo_paused {
                let step_dt = delta * d.demo_speed.clamp(0.5, 4.0);
                let target_secs = if let Some(head_s) = d.timeline.exact_live_head_time() {
                    let earliest_s = d.timeline.live_earliest_time().unwrap_or(0.0);
                    let desired = (head_s - 20.0).max(earliest_s);
                    let cur = d.timeline.match_time_secs().unwrap_or(desired);
                    Some((cur + step_dt).min(desired))
                } else {
                    None
                };
                d.timeline.advance_with_client_clock(step_dt, map_ready, target_secs);
            }
            if let (Some(head), Some(shown)) = (d.timeline.live_head_tick(), d.timeline.last_tick) {
                d.lead_secs = Some(((head - f64::from(shown)) / crate::TICKS_PER_SECOND).max(0.0) as f32);
            }
        } else {
            let now = Instant::now();
            #[cfg(test)]
            let now = sim.as_deref().map_or(now, |s| s.0);
            d.timeline.advance_with_client_clock(
                delta,
                map_ready,
                bridge.client_match_time(d.active_match, now),
            );
        }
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
