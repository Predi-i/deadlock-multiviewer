mod cuts;
mod playback;

pub(crate) use crate::match_state::Source;
pub(crate) use playback::read_feed;

use self::cuts::ProgramCut;
use crate::{
    content::Labels,
    hotkeys,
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
    pub(crate) cut: ProgramCut,
    pub(crate) assets: PathBuf,
    pub(crate) particle_catalog: crate::content::particle_programs::Catalog,
    pub(crate) capture_tick: Option<i32>,
    replay_error: Option<String>,
    labels: Labels,
    receiver: Option<Mutex<mpsc::Receiver<Message>>>,
    stop: Option<Arc<AtomicBool>>,
    pub(crate) damage_threshold: i32,
    pub(crate) selected: usize,
    pub(crate) setup_open: bool,
    last_arrival: Option<Instant>,
    last_ingress_tick: Option<i32>,
    pub(crate) active_match: Option<u64>,
    pub(crate) focus: bool,
    pub(crate) visual_audit: bool,
    pub(crate) preview_distance: f32,
    pub(crate) preview_atlas: bool,
    pub(crate) view_rate: ViewRate,
    pub(crate) paused: bool,
    pub(crate) editing: bool,
    pub(crate) match_text: String,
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

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Balanced => Self::Full,
            Self::Full => Self::Economy,
            Self::Economy => Self::Balanced,
        }
    }
}

impl Director {
    pub(crate) fn new(assets: PathBuf, replay: Vec<Frame>, replay_error: Option<String>) -> Self {
        let mut director = Self {
            timeline: Timeline::new(replay),
            cut: ProgramCut::default(),
            labels: Labels::load(&assets),
            assets,
            particle_catalog: Default::default(),
            capture_tick: None,
            replay_error,
            receiver: None,
            stop: None,
            damage_threshold: 100,
            selected: 0,
            setup_open: false,
            last_arrival: None,
            last_ingress_tick: None,
            active_match: None,
            focus: false,
            visual_audit: false,
            preview_distance: 58.,
            preview_atlas: false,
            view_rate: ViewRate::Balanced,
            paused: false,
            editing: false,
            match_text: String::new(),
            status: String::new(),
        };
        director.demo();
        director
    }

    fn reset(&mut self, source: Source) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.receiver = None;
        self.timeline.reset(source);
        self.cut.taken = None;
        self.cut.armed = false;
        self.cut.armed_roster = None;
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.active_match = None;
        self.paused = false;
        self.editing = false;
        self.cut.cut_status.clear();
    }

    pub(crate) fn demo(&mut self) {
        self.reset(Source::Demo);
        self.status = if let Some(error) = &self.replay_error {
            format!("Rehearsal unavailable: {error}")
        } else if self.timeline.is_empty() {
            "No packaged replay".into()
        } else {
            "Recorded match / 147950421".into()
        };
    }

    pub(crate) fn connect(&mut self) {
        self.cut.armed = false;
        let Some(match_id) = self.match_text.parse::<u64>().ok().filter(|id| *id != 0) else {
            self.status = "Enter a live Deadlock Match ID".into();
            return;
        };
        self.reset(Source::Live);
        self.active_match = Some(match_id);
        let (tx, rx) = mpsc::sync_channel(512);
        self.receiver = Some(Mutex::new(rx));
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(Arc::clone(&stop));
        self.status = format!("Connecting to live match {match_id}...");
        let plans = self.particle_catalog.plans();
        thread::spawn(
            move || match ingest::run_live(match_id, tx.clone(), Arc::clone(&stop), plans) {
                Err(error) => {
                    let _ = tx.send(Message::Status(format!("Live feed: {error:#}")));
                }
                Ok(()) if !stop.load(Ordering::Relaxed) => {
                    let _ = tx.send(Message::Status("Live feed ended".into()));
                }
                Ok(()) => {}
            },
        );
    }

    pub(crate) fn take(&mut self) {
        if self.timeline.source != Source::Live || self.timeline.shown[self.selected].is_none() {
            self.cut.cut_status = "Join the same live match in Deadlock and Director".into();
            return;
        }
        if !self.cut.armed || !self.cut_ready() {
            self.cut.cut_status =
                "Enable camera cuts after testing the bindings in Deadlock".into();
            return;
        }
        if self.timeline.shown[self.selected]
            .as_ref()
            .is_some_and(|p| p.hp <= 0 || !p.flags.alive)
        {
            self.cut.cut_status = format!(
                "Player {} is eliminated — select a live camera",
                self.selected + 1
            );
            return;
        }
        match hotkeys::take(self.selected as u8 + 1) {
            Ok(()) => {
                self.cut.taken = Some(self.selected);
                self.cut.cut_status = format!(
                    "Shortcut sent for camera {}. Check the game view.",
                    self.selected + 1
                );
            }
            Err(error) => {
                self.cut.armed = false;
                self.cut.cut_status = error.into();
            }
        }
    }

    pub(crate) fn pick_best(&mut self) {
        if let Some(best) = self.timeline.recommended {
            self.selected = best;
        }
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

    pub(crate) fn cut_ready(&self) -> bool {
        self.signal_ok()
            && self.timeline.roster_valid
            && !self.paused
            && !self.editing
            && self
                .active_match
                .is_some_and(|id| self.match_text.parse::<u64>() == Ok(id))
    }

    pub(crate) fn arm_current_roster(&mut self) {
        self.cut.armed_roster = Some(std::array::from_fn(|i| {
            let player = self.timeline.shown[i]
                .as_ref()
                .expect("only a verified roster can be armed");
            (player.hero, player.name.clone())
        }));
        self.cut.armed = true;
    }

    pub(crate) fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.cut.armed && self.paused {
            self.cut.armed = false;
            self.cut.cut_status = "Preview paused. Cuts disabled.".into();
        }
    }

    pub(crate) fn receiving(&self) -> bool {
        self.receiver.is_some()
    }

    pub(crate) fn ability_label(&self, slot: usize) -> Option<&str> {
        self.timeline
            .ability_name(slot)
            .map(|name| self.labels.ability(name).unwrap_or("Ability"))
    }

    fn advance(&mut self, delta_seconds: f64, map_ready: bool) {
        let cut = &mut self.cut;
        self.timeline.advance(
            delta_seconds,
            map_ready,
            self.damage_threshold,
            |timeline| {
                cut.check_roster(timeline);
            },
        );
    }

    #[cfg(test)]
    fn latch(&mut self, frame: &Frame) {
        self.timeline.latch(frame, self.damage_threshold);
        self.cut.check_roster(&self.timeline);
    }
}

#[cfg(test)]
mod tests;
