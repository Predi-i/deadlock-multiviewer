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
    pub(crate) assets: PathBuf,
    pub(crate) particle_catalog: crate::content::particle_programs::Catalog,
    pub(crate) capture_tick: Option<i32>,
    labels: Labels,
    receiver: Option<Mutex<mpsc::Receiver<Message>>>,
    stop: Option<Arc<AtomicBool>>,
    pub(crate) selected: usize,
    last_arrival: Option<Instant>,
    last_ingress_tick: Option<i32>,
    pub(crate) active_match: Option<u64>,
    pub(crate) active_relay: Option<ingest::Relay>,
    pub(crate) focus: bool,
    pub(crate) visual_audit: bool,
    pub(crate) preview_distance: f32,
    pub(crate) preview_atlas: bool,
    pub(crate) view_rate: ViewRate,
    pub(crate) status: String,
}

#[derive(Clone, Copy)]
pub(crate) enum ViewRate {
    Balanced,
    Full,
    Economy,
}

impl ViewRate {
    pub(crate) fn divisor(self) -> usize {
        match self {
            Self::Full => 1,
            Self::Balanced => 2,
            Self::Economy => 3,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Full => "Full rate",
            Self::Balanced => "Balanced",
            Self::Economy => "Economy",
        }
    }
}

impl Director {
    pub(crate) fn new(assets: PathBuf, replay: Vec<Frame>, replay_error: Option<String>) -> Self {
        Self {
            timeline: Timeline::new(replay),
            labels: Labels::load(&assets),
            assets,
            particle_catalog: Default::default(),
            capture_tick: None,
            receiver: None,
            stop: None,
            selected: 0,
            last_arrival: None,
            last_ingress_tick: None,
            active_match: None,
            active_relay: None,
            focus: false,
            visual_audit: false,
            preview_distance: 58.,
            preview_atlas: false,
            view_rate: ViewRate::Balanced,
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
        self.open_feed(match_id, relay);
    }

    pub(crate) fn open_relay(&mut self, relay: ingest::Relay) {
        self.open_feed(relay.match_id, Some(relay));
    }

    fn open_feed(&mut self, match_id: u64, relay: Option<ingest::Relay>) {
        if self.active_match == Some(match_id)
            && self.active_relay == relay
            && self.receiving()
            && (self.last_arrival.is_none() || self.signal_ok())
        {
            return;
        }
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.timeline.reset(Source::Live);
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.active_match = Some(match_id);
        self.active_relay = relay.clone();
        let (tx, rx) = mpsc::sync_channel(512);
        self.receiver = Some(Mutex::new(rx));
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(Arc::clone(&stop));
        self.status = if relay.is_some() {
            format!("Opening SourceTV for match {match_id}…")
        } else {
            format!("Looking up SourceTV for match {match_id}…")
        };
        let plans = self.particle_catalog.plans();
        thread::spawn(move || {
            let status =
                match ingest::run_live(match_id, relay, tx.clone(), Arc::clone(&stop), plans) {
                    Err(error) => {
                        let message = error.to_string();
                        bevy::log::warn!("Match {match_id}: {error:#}");
                        message
                    }
                    Ok(()) => format!("Match {match_id} broadcast ended."),
                };
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send(Message::Status(status));
            }
        });
    }

    pub(crate) fn signal_ok(&self) -> bool {
        self.timeline.source == Source::Live
            && self
                .last_arrival
                .is_some_and(|last| last.elapsed().as_secs_f32() < 15.)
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
