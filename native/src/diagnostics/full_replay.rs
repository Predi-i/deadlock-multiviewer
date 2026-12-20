//! Dedicated offline benchmark: standard Source::Demo presentation and renderer over a
//! bounded moving window. No watch, lookup, client/network bridge or output commands.
use crate::{
    director::{Director, read_feed},
    ingest::{self, Message},
};
use anyhow::{Result, ensure};
use bevy::{app::AppExit, prelude::*};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};

const AHEAD: usize = 160;
const CHANNEL: usize = 64;
const COMPACT: usize = 64;

#[derive(Resource)]
pub(crate) struct FullReplay {
    rx: Mutex<mpsc::Receiver<Message>>,
    stop: Arc<AtomicBool>,
    pub first: Option<i32>,
    pub latest: Option<i32>,
    pub count: u64,
    pub gaps: u64,
    pub missing_ticks: u64,
    pub max_resident: usize,
    pub empty_updates: u64,
    pub finished_decode: bool,
    pub expected_last: i32,
    pub invalid: Option<String>,
    last_mark: Option<i32>,
    last_shown: Option<i32>,
    pub pace: Pace,
    pub marks: Vec<(i32, u64, f64)>,
    pub started: Instant,
}
impl Drop for FullReplay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl FullReplay {
    pub fn open(path: &Path) -> Result<Self> {
        let expected_last = ingest::profile_demo_last(path)?;
        ensure!(
            (1..=64 * 60 * 180).contains(&expected_last),
            "Full replay needs a complete local match no longer than 3 hours"
        );
        let (tx, rx) = mpsc::sync_channel(CHANNEL);
        let stop = Arc::new(AtomicBool::new(false));
        let path = path.to_owned();
        let cancel = stop.clone();
        std::thread::Builder::new()
            .name("offline-profile-dem".into())
            .spawn(move || {
                // Ordered completion marker follows every real frame, also on parse errors.
                let result = ingest::profile_demo_frames(&path, tx.clone(), cancel);
                let _ = tx.send(Message::Status(if let Err(e) = result {
                    format!("decode failed: {e:#}")
                } else {
                    "EOF".into()
                }));
            })?;
        Ok(Self {
            rx: Mutex::new(rx),
            stop,
            first: None,
            latest: None,
            count: 0,
            gaps: 0,
            missing_ticks: 0,
            max_resident: 0,
            empty_updates: 0,
            finished_decode: false,
            expected_last,
            invalid: None,
            last_mark: None,
            last_shown: None,
            pace: Default::default(),
            marks: Vec::new(),
            started: Instant::now(),
        })
    }
    pub fn register(self, app: &mut App) {
        app.insert_resource(self)
            .add_systems(Update, pump.before(read_feed));
    }
    pub fn at_end(&self, director: &Director) -> bool {
        self.finished_decode && self.count > 0 && self.latest == director.timeline.last_tick
    }
    pub fn evidence(&self, director: &Director) -> serde_json::Value {
        let displayed = director.timeline.particle_stamp().latch;
        serde_json::json!({"source":"ordinary .dem, offline, continuous Grid renderer; not live",
          "firstInputTick":self.first,"lastInputTick":self.latest,"footerTick":self.expected_last,
          "inputSnapshots":self.count,"latchedSnapshots":displayed,"firstToLastAfterStart":self.marks,
          "sourceGaps":self.gaps,"sourceMissingTicks":self.missing_ticks,
          "peakTimelineFrames":self.max_resident,"channelCapacityFrames":CHANNEL,
          "wallPace":self.pace.as_json(),"starvedUpdates":self.empty_updates,"decoderEof":self.finished_decode,"invalid":self.invalid,
          "finalTickShown":director.timeline.last_tick,
          "complete":self.complete(director),"wallSeconds":self.started.elapsed().as_secs_f64()})
    }
    pub fn complete(&self, director: &Director) -> bool {
        self.invalid.is_none()
            && self.at_end(director)
            && self
                .latest
                .is_some_and(|t| t.abs_diff(self.expected_last) <= 3)
            && director.timeline.particle_stamp().latch == self.count
            && self.pace.tracks_wall()
    }
}
/// Measure from the first observed playback advance, not disk/GPU start or time
/// in a loading window. The actual wall clock continues through underruns,
/// pauses, decoder starvation and OS scheduling stalls; none are subtracted.
#[derive(Default)]
pub(crate) struct Pace {
    origin: Option<(i32, f64)>,
    wall: f64,
    game: f64,
    worst_lag: f64,
    worst_lead: f64,
    failed: bool,
}
impl Pace {
    fn sample(&mut self, previous: Option<i32>, tick: i32, wall: f64) {
        if self.origin.is_none() && previous.is_some_and(|p| tick > p) {
            self.origin = Some((tick, wall));
        }
        let Some((t0, w0)) = self.origin else {
            return;
        };
        self.wall = (wall - w0).max(0.);
        self.game = f64::from(tick - t0) / 64.;
        let lag = self.wall - self.game;
        self.worst_lag = self.worst_lag.max(lag);
        self.worst_lead = self.worst_lead.max(-lag);
        // Predeclared absolute 1s startup/sampling tolerance plus 0.25% over
        // elapsed time, every update; catching up later cannot erase a failure.
        if lag.abs() > 1. + 0.0025 * self.wall {
            self.failed = true;
        }
    }
    fn tracks_wall(&self) -> bool {
        self.origin.is_some() && self.game > 0. && !self.failed
    }
    fn as_json(&self) -> serde_json::Value {
        serde_json::json!({"origin":self.origin,"wallSeconds":self.wall,
        "replaySeconds":self.game,"maxLagSeconds":self.worst_lag,"maxLeadSeconds":self.worst_lead,
        "limit":"1s + 0.25% of elapsed since first moving tick, for every observed update",
        "tracksRealTime":self.tracks_wall()})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wall_pace_excludes_initial_load_but_detects_mid_match_stall_even_after_catchup() {
        let mut p = Pace::default();
        p.sample(None, 1, 1.);
        p.sample(Some(1), 1, 100.);
        assert!(p.origin.is_none());
        p.sample(Some(1), 2, 101.);
        p.sample(Some(2), 66, 102.);
        assert!(p.tracks_wall());
        p.sample(Some(66), 66, 104.);
        assert!(!p.tracks_wall());
        p.sample(Some(66), 258, 105.);
        assert!(!p.tracks_wall());
    }
}
fn pump(mut series: ResMut<FullReplay>, mut d: ResMut<Director>, mut exit: MessageWriter<AppExit>) {
    let s = &mut *series;
    let tl = &mut d.timeline;
    let before = tl.last_tick;
    if let Some(t) = before {
        if s.last_shown.is_some_and(|prev| t < prev) {
            s.invalid = Some(format!("Presentation rewound {:?} -> {t}", s.last_shown));
        }
        s.pace
            .sample(s.last_shown, t, s.started.elapsed().as_secs_f64());
        if s.last_mark.is_none_or(|v| t - v >= 64 * 60) {
            s.marks.push((
                t,
                tl.particle_stamp().latch,
                s.started.elapsed().as_secs_f64(),
            ));
            eprintln!(
                "[DM_MATCH_MILESTONE] tick={t} latched={} wall_s={:.3}",
                tl.particle_stamp().latch,
                s.started.elapsed().as_secs_f64()
            );
            s.last_mark = Some(t);
        }
        s.last_shown = Some(t);
    }
    let (mut retained, mut ahead) = tl.profile_window_compact(COMPACT);
    while !s.finished_decode && ahead < AHEAD && s.invalid.is_none() {
        let event = s.rx.get_mut().unwrap().try_recv();
        match event {
            Ok(Message::Frame(f, None)) => {
                let t = f.tick;
                if s.latest.is_some_and(|p| t <= p) {
                    s.invalid = Some(format!("Nonmonotonic source tick {t}"));
                    break;
                }
                if let Some(prev) = s.latest
                    && t - prev > 1
                {
                    s.gaps += 1;
                    s.missing_ticks += (t - prev - 1) as u64;
                }
                s.first.get_or_insert(t);
                s.latest = Some(t);
                s.count += 1;
                tl.profile_window_push(f);
                retained += 1;
                ahead += 1;
            }
            Ok(Message::Status(msg)) if msg == "EOF" => {
                s.finished_decode = true;
                if s.count == 0 {
                    s.invalid = Some("Recording produced no frames".into());
                }
            }
            Ok(Message::Status(msg)) => s.invalid = Some(msg),
            Ok(_) => s.invalid = Some("Unexpected message type in file-only renderer".into()),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                s.invalid = Some("Decoder ended without EOF".into())
            }
        }
    }
    if s.invalid.is_some() {
        eprintln!("[DM_MATCH_ABORT] {:?}", s.invalid);
        exit.write(AppExit::error());
    }
    if ahead == 0 && !s.finished_decode && before.is_some() {
        s.empty_updates += 1;
    }
    s.max_resident = s.max_resident.max(retained);
    // Pause on an empty horizon rather than entering the ordinary clip's rewind branch.
    if let Some(last) = s.latest {
        tl.clock = tl.clock.min(f64::from(last));
    }
}
