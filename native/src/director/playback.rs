use super::Director;
use crate::{
    ingest::Message,
    scene::{map::MidtownReady, warmup::SceneWarmup},
};
use bevy::prelude::*;
use std::{sync::mpsc, time::Instant};

pub(crate) fn read_feed(
    time: Res<Time>,
    map: Res<MidtownReady>,
    warmup: Option<Res<SceneWarmup>>,
    mut director: ResMut<Director>,
) {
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
                Message::Frame(frame) => {
                    if d.last_ingress_tick.is_none_or(|last| last < frame.tick) {
                        d.last_ingress_tick = Some(frame.tick);
                        d.last_arrival = Some(Instant::now());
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
    d.timeline
        .advance(delta, map.ready() && !starting_rehearsal);
}
