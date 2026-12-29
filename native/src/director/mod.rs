mod playback;

pub(crate) use crate::match_state::Source;
pub(crate) use playback::read_feed;

use crate::{
    content::Labels,
    ingest::{self, Message},
    match_state::{Frame, Player, Timeline},
};
use bevy::prelude::Resource;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

#[derive(Resource)]
pub(crate) struct Director {
    pub(crate) timeline: Timeline,
    pub(crate) observations: crate::dlns::live::Monitor,
    pub(crate) observer_clip: Option<crate::camera_clip::CameraClip>,
    pub(crate) assets: PathBuf,
    pub(crate) capture_tick: Option<i32>,
    labels: Labels,
    receiver: Option<Mutex<mpsc::Receiver<Message>>>,
    stop: Option<Arc<AtomicBool>>,
    pub(crate) selected: usize,
    last_arrival: Option<Instant>,
    last_ingress_tick: Option<i32>,
    pub(crate) active_match: Option<u64>,
    // A feed can reopen the same match ID on a different relay.
    pub(crate) opened_at: Option<Instant>,
    pub(crate) active_relay: Option<ingest::Relay>,
    pub(crate) demo_stream: Option<PathBuf>,
    pub(crate) demo_pov: Option<usize>,
    pub(crate) demo_paused: bool,
    pub(crate) demo_speed: f64,
    pub(crate) lead_secs: Option<f32>,
    pub(crate) focus: bool,
    pub(crate) preview_distance: f32,
    pub(crate) status: String,
}

impl Director {
    pub(crate) fn new(assets: PathBuf, replay: Vec<Frame>, replay_error: Option<String>) -> Self {
        Self {
            timeline: Timeline::new(replay),
            observations: Default::default(),
            observer_clip: None,
            labels: Labels::load(&assets),
            assets,
            capture_tick: None,
            receiver: None,
            stop: None,
            selected: 0,
            last_arrival: None,
            last_ingress_tick: None,
            active_match: None,
            opened_at: None,
            active_relay: None,
            demo_stream: None,
            demo_pov: None,
            demo_paused: false,
            demo_speed: 1.0,
            lead_secs: None,
            focus: false,
            preview_distance: 95.,
            status: replay_error.map_or_else(String::new, |error| {
                format!("Could not open replay: {error}")
            }),
        }
    }

    pub(crate) fn open_match(&mut self, match_id: u64) {
        let relay = self
            .active_relay
            .as_ref()
            .filter(|relay| relay.match_id == match_id)
            .cloned();
        self.open_feed(match_id, relay, false);
    }

    pub(crate) fn open_relay(&mut self, relay: ingest::Relay) {
        self.open_feed(relay.match_id, Some(relay), false);
    }

    /// Force a reconnect for the currently active match/relay (used by manual Enter retry).
    pub(crate) fn retry_active(&mut self) -> bool {
        if self.demo_stream.is_some() {
            return false;
        }
        if let Some(relay) = self.active_relay.clone() {
            self.open_feed(relay.match_id, Some(relay), true);
            return true;
        }
        if let Some(match_id) = self.active_match {
            self.open_feed(match_id, None, true);
            return true;
        }
        false
    }

    /// New relay, including a reopen of the same selected match. Drop the
    /// previous receiver along with its queue: an old producer cannot publish
    /// observations or status into this source epoch.
    pub(crate) fn use_live_receiver(&mut self, match_id: u64, relay: Option<ingest::Relay>,
        opened: Instant, rx: mpsc::Receiver<Message>) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.timeline.reset(Source::Live);
        self.observations.clear();
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.active_match = Some(match_id);
        self.opened_at = Some(opened);
        self.active_relay = relay;
        self.demo_stream = None;
        self.demo_pov = None;
        self.demo_paused = false;
        self.demo_speed = 1.0;
        self.lead_secs = None;
        self.receiver = Some(Mutex::new(rx));
    }

    /// Stream a local `.dem` file through the exact same Live ring buffer & Radar
    /// pipeline (virtual +20s lookahead) for fast offline testing.
    pub(crate) fn open_demo_stream(&mut self, path: PathBuf) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        let (tx, rx) = mpsc::sync_channel(512);
        self.timeline.reset(Source::Live);
        self.observations.clear();
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.active_match = None;
        self.opened_at = Some(Instant::now());
        self.active_relay = None;
        self.demo_stream = Some(path.clone());
        self.demo_pov = Some(0);
        self.demo_paused = false;
        self.demo_speed = 1.0;
        self.lead_secs = Some(20.0);
        self.receiver = Some(Mutex::new(rx));
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(Arc::clone(&stop));
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("replay.dem")
            .to_owned();
        self.status = format!("Demo · {name}");
        let clip = self.observer_clip.clone();
        thread::spawn(move || {
            let status = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ingest::stream_demo_observed(&path, tx.clone(), Arc::clone(&stop), clip)
            })) {
                Ok(Err(error)) => {
                    let msg = error.to_string();
                    if !stop.load(Ordering::Relaxed) {
                        bevy::log::warn!("Demo stream {}: {error:#}", path.display());
                    }
                    msg
                }
                Ok(Ok(())) => format!("Demo ended · {name}"),
                Err(_) => {
                    bevy::log::error!("Demo stream {} panicked unexpectedly", path.display());
                    format!("Demo decoder error · {name}")
                }
            };
            if !stop.load(Ordering::Relaxed) {
                let _ = ingest::send(&tx, &stop, Message::Status(status));
            }
        });
    }

    pub(crate) fn toggle_demo_speed(&mut self) {
        self.demo_speed = if self.demo_speed < 1.5 { 2.0 } else { 1.0 };
    }

    pub(crate) fn stop_demo_stream(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.receiver = None;
        self.timeline.reset(Source::Live);
        self.observations.clear();
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.demo_stream = None;
        self.demo_pov = None;
        self.demo_paused = false;
        self.demo_speed = 1.0;
        self.lead_secs = None;
        self.status.clear();
    }

    fn open_feed(&mut self, match_id: u64, relay: Option<ingest::Relay>, force: bool) {
        if !force
            && self.active_match == Some(match_id)
            && self.active_relay == relay
            && self.receiving()
            && (self.last_arrival.is_none() || self.signal_ok())
        {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(512);
        self.use_live_receiver(match_id, relay.clone(), Instant::now(), rx);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(Arc::clone(&stop));
        self.status = if relay.is_some() {
            format!("Opening SourceTV for match {match_id}…")
        } else {
            format!("Looking up SourceTV for match {match_id}…")
        };
        let clip = self.observer_clip.clone();
        thread::spawn(move || {
            let status = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ingest::run_observed(match_id, relay, tx.clone(), Arc::clone(&stop), clip)
            })) {
                Ok(Err(error)) => {
                    let message = error.to_string();
                    if !stop.load(Ordering::Relaxed) {
                        bevy::log::warn!("Match {match_id}: {error:#}");
                    }
                    message
                }
                Ok(Ok(())) => format!("Match {match_id} broadcast ended."),
                Err(_) => {
                    bevy::log::error!("Match {match_id}: SourceTV worker panicked unexpectedly");
                    "SourceTV decoder error. Press Enter to retry.".into()
                }
            };
            if !stop.load(Ordering::Relaxed) {
                let _ = ingest::send(&tx, &stop, Message::Status(status));
            }
        });
    }

    pub(crate) fn signal_ok(&self) -> bool {
        self.signal_ok_at(Instant::now())
    }

    pub(crate) fn signal_ok_at(&self, now: Instant) -> bool {
        self.timeline.source == Source::Live
            && (self.demo_stream.is_some()
                || self
                    .last_arrival
                    .is_some_and(|last| now.saturating_duration_since(last).as_secs_f32() < 15.))
    }

    pub(crate) fn hero_name<'a>(&'a self, player: &'a Player) -> &'a str {
        self.labels.hero(player.hero).unwrap_or(&player.name)
    }

    pub(crate) fn receiving(&self) -> bool {
        self.receiver.is_some()
    }

    #[cfg(test)]
    fn latch(&mut self, frame: &Frame) {
        self.timeline.latch(frame);
    }
}

#[cfg(test)]
mod tests;
