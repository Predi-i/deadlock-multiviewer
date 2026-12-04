#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod animation;
mod camera_clip;
mod feed;
mod hotkeys;
mod preview_map;
mod view;
mod ziplines;

use bevy::{
    app::AppExit,
    asset::AssetPlugin,
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
    window::{PresentMode, WindowResolution},
};
use feed::{Effect, EffectKind, Frame, Message, Objective, Player};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

const SLOT_COUNT: usize = 12;
const TICKS_PER_SECOND: f64 = 64.0;
const SCALE: f32 = 0.01;
const DEATH_VIEW_TICKS: f64 = 5. * TICKS_PER_SECOND;

struct Death {
    tick: i32,
    player: Player,
}

#[derive(Resource)]
struct Director {
    assets: PathBuf,
    replay: Vec<Frame>,
    replay_error: Option<String>,
    hero_names: HashMap<u32, String>,
    ability_names: HashMap<String, String>,
    buffer: VecDeque<Frame>,
    receiver: Option<Mutex<mpsc::Receiver<Message>>>,
    stop: Option<Arc<AtomicBool>>,
    shown: [Option<Player>; SLOT_COUNT],
    objectives: Vec<Objective>,
    threats: [f32; SLOT_COUNT],
    action_scores: [f32; SLOT_COUNT],
    ult_glow: [f32; SLOT_COUNT],
    deaths: [Option<Death>; SLOT_COUNT],
    last_melee: [Option<i32>; SLOT_COUNT],
    last_shot: [Option<i32>; SLOT_COUNT],
    last_ability: [Option<(i32, Arc<str>)>; SLOT_COUNT],
    recommended: Option<usize>,
    damage_threshold: i32,
    pending_effects: VecDeque<Effect>,
    effects: Vec<Effect>,
    clock: f64,
    replay_index: usize,
    last_tick: Option<i32>,
    source: Source,
    selected: usize,
    taken: Option<usize>,
    armed: bool,
    armed_roster: Option<[(u32, String); SLOT_COUNT]>,
    setup_open: bool,
    last_arrival: Option<Instant>,
    last_ingress_tick: Option<i32>,
    active_match: Option<u64>,
    roster_valid: bool,
    focus: bool,
    visual_audit: bool,
    preview_distance: f32,
    preview_atlas: bool,
    view_rate: ViewRate,
    paused: bool,
    editing: bool,
    match_text: String,
    status: String,
    cut_status: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Demo,
    Live,
}

#[derive(Clone, Copy)]
enum ViewRate {
    Balanced,
    Full,
    Economy,
}

impl ViewRate {
    fn divisor(self) -> usize {
        match self {
            Self::Full => 1,
            Self::Balanced => 2,
            Self::Economy => 3,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Full => "Full rate",
            Self::Balanced => "Balanced",
            Self::Economy => "Economy",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Balanced => Self::Full,
            Self::Full => Self::Economy,
            Self::Economy => Self::Balanced,
        }
    }
}

impl Director {
    fn new(assets: PathBuf, replay: Vec<Frame>, replay_error: Option<String>) -> Self {
        let hero_names = std::fs::read(assets.join("hero-names.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let ability_names = std::fs::read(assets.join("combat/ability-names.json"))
            .ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let mut director = Self {
            assets,
            replay,
            replay_error,
            hero_names,
            ability_names,
            buffer: VecDeque::new(),
            receiver: None,
            stop: None,
            shown: std::array::from_fn(|_| None),
            objectives: Vec::new(),
            threats: [0.; SLOT_COUNT],
            action_scores: [0.; SLOT_COUNT],
            ult_glow: [0.; SLOT_COUNT],
            deaths: std::array::from_fn(|_| None),
            last_melee: [None; SLOT_COUNT],
            last_shot: [None; SLOT_COUNT],
            last_ability: std::array::from_fn(|_| None),
            recommended: None,
            damage_threshold: 100,
            pending_effects: VecDeque::new(),
            effects: Vec::new(),
            clock: 0.,
            replay_index: 0,
            last_tick: None,
            source: Source::Demo,
            selected: 0,
            taken: None,
            armed: false,
            armed_roster: None,
            setup_open: false,
            last_arrival: None,
            last_ingress_tick: None,
            active_match: None,
            roster_valid: false,
            focus: false,
            visual_audit: false,
            preview_distance: 58.,
            preview_atlas: false,
            view_rate: ViewRate::Balanced,
            paused: false,
            editing: false,
            match_text: String::new(),
            status: String::new(),
            cut_status: String::new(),
        };
        director.demo();
        director
    }

    fn reset(&mut self, source: Source) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.receiver = None;
        self.buffer.clear();
        self.shown.fill(None);
        self.objectives.clear();
        self.threats.fill(0.);
        self.action_scores.fill(0.);
        self.ult_glow.fill(0.);
        self.deaths.fill_with(|| None);
        self.last_melee.fill(None);
        self.last_shot.fill(None);
        self.last_ability.fill(None);
        self.recommended = None;
        self.pending_effects.clear();
        self.effects.clear();
        self.clock = 0.;
        self.replay_index = 0;
        self.last_tick = None;
        self.taken = None;
        self.armed = false;
        self.armed_roster = None;
        self.last_arrival = None;
        self.last_ingress_tick = None;
        self.active_match = None;
        self.roster_valid = false;
        self.source = source;
        self.paused = false;
        self.editing = false;
        self.cut_status.clear();
    }

    fn demo(&mut self) {
        self.reset(Source::Demo);
        self.status = if let Some(error) = &self.replay_error {
            format!("Rehearsal unavailable: {error}")
        } else if self.replay.is_empty() {
            "No packaged replay".into()
        } else {
            "Recorded match / 147950421".into()
        };
    }

    fn connect(&mut self) {
        self.armed = false;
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
        thread::spawn(
            move || match feed::run_live(match_id, tx.clone(), Arc::clone(&stop)) {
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

    fn take(&mut self) {
        if self.source != Source::Live || self.shown[self.selected].is_none() {
            self.cut_status = "Join the same live match in Deadlock and Director".into();
            return;
        }
        if !self.armed || !self.cut_ready() {
            self.cut_status = "Enable camera cuts after testing the bindings in Deadlock".into();
            return;
        }
        if self.shown[self.selected]
            .as_ref()
            .is_some_and(|p| p.hp <= 0 || !p.flags.alive)
        {
            self.cut_status = format!("Player {} is eliminated — select a live camera", self.selected + 1);
            return;
        }
        match hotkeys::take(self.selected as u8 + 1) {
            Ok(()) => {
                self.taken = Some(self.selected);
                self.cut_status = format!(
                    "Shortcut sent for camera {}. Check the game view.",
                    self.selected + 1
                );
            }
            Err(error) => {
                self.armed = false;
                self.cut_status = error.into();
            }
        }
    }

    fn pick_best(&mut self) {
        if let Some(best) = self.recommended {
            self.selected = best;
        }
    }

    fn signal_ok(&self) -> bool {
        self.source == Source::Live
            && self
                .last_arrival
                .is_some_and(|last| last.elapsed().as_secs_f32() < 15.)
    }

    fn hero_name<'a>(&'a self, player: &'a Player) -> &'a str {
        self.hero_names
            .get(&player.hero)
            .map_or(player.name.as_str(), String::as_str)
    }

    fn cut_ready(&self) -> bool {
        self.signal_ok()
            && self.roster_valid
            && !self.paused
            && !self.editing
            && self
                .active_match
                .is_some_and(|id| self.match_text.parse::<u64>() == Ok(id))
    }

    fn arm_current_roster(&mut self) {
        self.armed_roster = Some(std::array::from_fn(|i| {
            let player = self.shown[i]
                .as_ref()
                .expect("only a verified roster can be armed");
            (player.hero, player.name.clone())
        }));
        self.armed = true;
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.armed && self.paused {
            self.armed = false;
            self.cut_status = "Preview paused. Cuts disabled.".into();
        }
    }

    fn latch(&mut self, frame: &Frame) {
        let mut next = std::array::from_fn(|_| None);
        for player in &frame.players {
            let Some(index) = player
                .slot
                .checked_sub(1)
                .map(usize::from)
                .filter(|i| *i < SLOT_COUNT)
            else {
                continue;
            };
            if player.alive() || self.deaths[index].as_ref().is_some_and(|death| !death.player.same_player(player)) {
                self.deaths[index] = None;
            }
            let current = self.shown[index].as_ref().filter(|current| current.same_player(player));
            if !player.alive() || current.is_none_or(|current| !current.alive()) {
                self.last_melee[index] = None;
            }
            if player.alive() && player.flags.melee
                && current.is_none_or(|current| !current.alive() || !current.flags.melee)
            {
                self.last_melee[index] = Some(frame.tick);
            }
            if let Some(current) = current {
                let drop = current.hp - player.hp;
                if drop >= self.damage_threshold {
                    self.threats[index] = 1.6;
                    self.action_scores[index] += 2.2;
                } else if drop > 5 {
                    self.action_scores[index] += (drop as f32 / 120.0).min(1.0);
                }
                if !player.alive() && current.alive() {
                    let mut corpse = current.clone();
                    // A dead pawn can jump to an observer target on the same tick.
                    if world(current.position).distance_squared(world(player.position)) < 4. {
                        corpse.position = player.position;
                    }
                    corpse.flags.alive = false;
                    self.deaths[index] = Some(Death { tick: frame.tick, player: corpse });
                }
            }
            next[index] = Some(player.clone());
        }
        for effect in &frame.effects {
            if let Some(target_slot) = effect.target_slot.and_then(|s| s.checked_sub(1)).map(usize::from).filter(|&i| i < SLOT_COUNT) {
                match effect.kind {
                    EffectKind::Hit => {
                        let score = (effect.amount as f32 / 140.0).clamp(0.1, 1.5);
                        self.action_scores[target_slot] += score;
                        if effect.amount >= 30 {
                            self.threats[target_slot] = self.threats[target_slot].max(0.85);
                        }
                    }
                    EffectKind::Kill => {
                        self.action_scores[target_slot] += 1.5;
                        if let Some(killer) = effect.slot.and_then(|s| s.checked_sub(1)).map(usize::from).filter(|&i| i < SLOT_COUNT) {
                            self.action_scores[killer] += 2.5;
                            self.threats[killer] = self.threats[killer].max(1.2);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(src_slot) = effect.slot.and_then(|s| s.checked_sub(1)).map(usize::from).filter(|&i| i < SLOT_COUNT) {
                if let Some(name) = &effect.ability_name {
                    self.last_ability[src_slot] = Some((effect.tick, name.clone()));
                }
                match effect.kind {
                    EffectKind::Shot => self.last_shot[src_slot] = Some(effect.tick),
                    EffectKind::Ultimate => {
                        self.ult_glow[src_slot] = 1.6;
                        self.action_scores[src_slot] += 3.0;
                        self.threats[src_slot] = self.threats[src_slot].max(1.6);
                    }
                    EffectKind::Ability | EffectKind::Melee => {
                        self.action_scores[src_slot] += 0.45;
                    }
                    EffectKind::Hit => {
                        self.action_scores[src_slot] += (effect.amount as f32 / 180.0).clamp(0.05, 1.0);
                    }
                    _ => {}
                }
            }
            if effect.kind == EffectKind::Shot {
                self.pending_effects.push_back(effect.clone());
            }
        }
        for (index, player) in next.iter().enumerate() {
            let Some(player) = player.as_ref().filter(|p| p.hp > 0 && p.flags.alive) else {
                continue;
            };
            let pos = world(player.position);
            let vel = world(player.velocity);
            let mut nearby_enemies = 0.0_f32;
            let mut predictive_closing = false;
            for other in next.iter().flatten().filter(|o| o.team != player.team && o.hp > 0 && o.flags.alive) {
                let opos = world(other.position);
                let delta = opos - pos;
                let dist_sq = delta.length_squared();
                if dist_sq < 12.0 * 12.0 {
                    let dist = dist_sq.sqrt();
                    nearby_enemies += (1.0 - dist / 14.0).max(0.25);
                    if dist < 5.5 {
                        self.threats[index] = self.threats[index].max(0.45);
                    }
                }
                if dist_sq < 16.0 * 16.0 && dist_sq > 1.0 {
                    let rel_vel = vel - world(other.velocity);
                    if rel_vel.dot(delta.normalize()) > 2.0 {
                        predictive_closing = true;
                    }
                }
            }
            if nearby_enemies > 0.0 {
                let hp_frac = player.hp as f32 / player.max_hp.max(1) as f32;
                let clutch = if hp_frac < 0.35 { 1.35 } else { 0.0 };
                let ult_bonus = if player.flags.ult_active { 1.4 } else { 0.0 };
                self.action_scores[index] += (nearby_enemies * 0.14 + clutch * 0.06 + ult_bonus * 0.08).min(0.6);
                if predictive_closing || nearby_enemies >= 1.2 {
                    self.threats[index] = self.threats[index].max(0.35);
                }
            }
        }
        self.recommended = next
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                p.as_ref()
                    .filter(|p| p.hp > 0 && p.flags.alive)
                    .map(|_| (i, self.action_scores[i]))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, score)| *score > 0.4)
            .map(|(i, _)| i);

        self.roster_valid = frame.players.len() == SLOT_COUNT
            && next.iter().enumerate().all(|(index, player)| {
                player.as_ref().is_some_and(|player| {
                    player.hero != 0
                        && !player.name.is_empty()
                        && player.team == if index < 6 { 2 } else { 3 }
                        && player.position.iter().all(|axis| axis.is_finite())
                })
            });
        if self.armed
            && (!self.roster_valid
                || !self.armed_roster.as_ref().is_some_and(|roster| {
                    roster.iter().zip(&next).all(|((hero, name), player)| {
                        player
                            .as_ref()
                            .is_some_and(|player| player.hero == *hero && player.name == *name)
                    })
                }))
        {
            self.armed = false;
            self.cut_status =
                "Roster changed. Check all camera slots before re-enabling cuts.".into();
        }
        self.shown = next;
        self.objectives = frame.objectives.clone();
        self.last_tick = Some(frame.tick);
    }
}

fn world(position: [f32; 3]) -> Vec3 {
    Vec3::new(position[0], position[2], -position[1]) * SCALE
}

fn aim(pitch: f32, yaw: f32) -> Vec3 {
    let pitch = ((pitch + 180.).rem_euclid(360.) - 180.)
        .clamp(-86., 86.)
        .to_radians();
    let yaw = yaw.to_radians();
    Vec3::new(
        pitch.cos() * yaw.cos(),
        -pitch.sin(),
        -pitch.cos() * yaw.sin(),
    )
}

fn read_feed(time: Res<Time>, map: Res<view::MidtownReady>, mut director: ResMut<Director>) {
    let d = &mut *director;
    let dt = time.delta_secs();
    for threat in &mut d.threats {
        *threat = (*threat - dt).max(0.);
    }
    for score in &mut d.action_scores {
        *score = (*score * (-0.65 * dt).exp()).max(0.);
    }
    for glow in &mut d.ult_glow {
        *glow = (*glow - dt).max(0.);
    }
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
                Message::Frame(frame) => {
                    if d.last_ingress_tick.is_none_or(|last| last < frame.tick) {
                        d.last_ingress_tick = Some(frame.tick);
                        d.last_arrival = Some(Instant::now());
                        let oldest = frame.tick - 20 * TICKS_PER_SECOND as i32;
                        while d.buffer.front().is_some_and(|old| old.tick < oldest) {
                            d.buffer.pop_front();
                        }
                        d.buffer.push_back(frame);
                    }
                }
            }
        }
    }
    if disconnected {
        d.receiver = None;
        d.last_arrival = None;
        d.armed = false;
        d.taken = None;
        d.buffer.clear();
        d.pending_effects.clear();
        d.cut_status = "Feed ended. Cuts disabled. Connect to resume.".into();
    }
    if d.armed && !d.signal_ok() {
        d.armed = false;
        d.taken = None;
        d.cut_status = "Signal lost. Cuts disabled. Reconnect to resume.".into();
    }
    if d.paused {
        return;
    }
    match d.source {
        Source::Demo => {
            let (Some(first), Some(last)) = (d.replay.first(), d.replay.last()) else {
                return;
            };
            if !map.ready() {
                if d.last_tick.is_none() {
                    let frame = first.clone();
                    d.clock = f64::from(frame.tick);
                    d.latch(&frame);
                    d.replay_index = 1;
                }
                return;
            }
            if d.clock < f64::from(first.tick) || d.clock > f64::from(last.tick) {
                d.clock = f64::from(first.tick);
                d.replay_index = 0;
                d.pending_effects.clear();
                d.shown.fill(None);
                d.deaths.fill_with(|| None);
                d.last_melee.fill(None);
                d.last_shot.fill(None);
                d.last_ability.fill(None);
            } else {
                d.clock += time.delta_secs_f64() * TICKS_PER_SECOND;
            }
            while let Some(frame) = d
                .replay
                .get(d.replay_index)
                .filter(|f| f64::from(f.tick) <= d.clock)
            {
                let frame = frame.clone();
                d.latch(&frame);
                d.replay_index += 1;
            }
        }
        Source::Live => {
            let (Some(first), Some(last)) = (d.buffer.front(), d.buffer.back()) else {
                return;
            };
            let first_tick = f64::from(first.tick);
            let last_tick = f64::from(last.tick);
            // SourceTV HTTP fragments arrive every 3 seconds; keep a 3.5s jitter buffer with gentle rate control.
            let target_lag = 3.5 * TICKS_PER_SECOND;
            if d.clock == 0. || d.clock < first_tick - 5. * TICKS_PER_SECOND {
                d.clock = (last_tick - target_lag).max(first_tick);
            }
            if last_tick - d.clock > 6.8 * TICKS_PER_SECOND {
                let recover_at = last_tick - target_lag;
                while d
                    .buffer
                    .front()
                    .is_some_and(|frame| f64::from(frame.tick) < recover_at)
                {
                    d.buffer.pop_front();
                }
                d.clock = recover_at;
            }
            let lag = last_tick - d.clock;
            let rate = if lag > target_lag + 40. {
                1.05
            } else if lag < target_lag - 48. && lag > 0. {
                0.95
            } else {
                1.0
            };
            // Allow up to 7.5 ticks (~117ms) of smooth damped extrapolation if a 3s HTTP fragment arrives late.
            d.clock = (d.clock + time.delta_secs_f64() * TICKS_PER_SECOND * rate)
                .min(last_tick + 7.5);
            while d
                .buffer
                .front()
                .is_some_and(|f| f64::from(f.tick) <= d.clock)
            {
                if let Some(frame) = d.buffer.pop_front() {
                    d.latch(&frame);
                }
            }
        }
    }
    let clock_tick = d.clock.ceil() as i32;
    while d
        .pending_effects
        .front()
        .is_some_and(|effect| effect.tick <= clock_tick)
    {
        if let Some(effect) = d.pending_effects.pop_front() {
            d.effects.push(effect);
        }
    }
}

impl Director {
    fn corpse(&self, slot: usize) -> Option<(&Player, f32)> {
        let death = self.deaths[slot].as_ref()?;
        let age = self.clock - f64::from(death.tick);
        (0. .. DEATH_VIEW_TICKS)
            .contains(&age)
            .then_some((&death.player, (age / TICKS_PER_SECOND) as f32))
    }

    fn shooting(&self, slot: usize) -> bool {
        self.last_shot[slot].is_some_and(|tick| self.clock - f64::from(tick) < 15.)
    }

    fn ability_label(&self, slot: usize) -> Option<&str> {
        let (tick, name) = self.last_ability[slot].as_ref()?;
        (self.clock - f64::from(*tick) < 1.5 * TICKS_PER_SECOND)
            .then(|| self.ability_names.get(name.as_ref()).map_or("Ability", String::as_str))
    }

    fn next_frame(&self) -> Option<&Frame> {
        match self.source {
            Source::Demo => self.replay.get(self.replay_index),
            Source::Live => self.buffer.front(),
        }
    }

    fn blend(&self) -> f32 {
        let Some(last) = self.last_tick else {
            return 0.;
        };
        let Some(next) = self.next_frame().filter(|item| item.tick > last) else {
            return 0.;
        };
        ((self.clock - f64::from(last)) / f64::from(next.tick - last)).clamp(0., 1.) as f32
    }

    fn extrapolate_secs(&self) -> f32 {
        if self.next_frame().is_some() {
            return 0.;
        }
        let Some(last) = self.last_tick else {
            return 0.;
        };
        ((self.clock - f64::from(last)).clamp(0., 7.5) / TICKS_PER_SECOND) as f32
    }
}

#[derive(Resource)]
struct Benchmark {
    seconds: f32,
    path: PathBuf,
    elapsed: f32,
    frames: Vec<f32>,
    first_tick: Option<i32>,
    screenshot: Option<PathBuf>,
    capture_tick: Option<i32>,
    captured_tick: Option<i32>,
    snapshot_taken: bool,
    capture_complete: bool,
    ready_at: Option<f32>,
    sample_start: Option<f32>,
    steady_seconds: f32,
    rendered_slots: [u32; SLOT_COUNT],
    focused_frames: u32,
    selected_zipline_frames: u32,
    previous_pose: [[Option<(Entity, Quat)>; 4]; SLOT_COUNT],
    animated_pose_frames: [u32; SLOT_COUNT],
}

#[derive(Resource)]
struct ReadyCapture {
    path: PathBuf,
    ready_seconds: f32,
    saved: bool,
}

fn capture_window(commands: &mut Commands, path: PathBuf) -> Entity {
    use bevy::render::view::screenshot::{Screenshot, save_to_disk};
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path))
        .id()
}

fn capture_benchmark(commands: &mut Commands, path: PathBuf) {
    let screenshot = capture_window(commands, path);
    commands.entity(screenshot).observe(
        |capture: On<bevy::render::view::screenshot::ScreenshotCaptured>, mut benchmark: ResMut<Benchmark>| {
            // A minimized window can return a 1x1 surface instead of the scene.
            benchmark.capture_complete = capture.image.width() > 1 && capture.image.height() > 1;
            if !benchmark.capture_complete {
                benchmark.snapshot_taken = false;
                benchmark.captured_tick = None;
            }
        },
    );
}

fn capture_when_ready(
    mut commands: Commands,
    time: Res<Time<Real>>,
    assets: Res<AssetServer>,
    director: Res<Director>,
    map: Res<view::MidtownReady>,
    rigs: Query<&animation::Motion>,
    mut capture: ResMut<ReadyCapture>,
) {
    if capture.saved
        || !map.ready_for_capture(&director)
        || rigs.iter().filter(|rig| rig.ready(&assets)).count() != SLOT_COUNT
    {
        return;
    }
    capture.ready_seconds = steady_elapsed(capture.ready_seconds, time.delta_secs());
    if capture.ready_seconds >= 4. {
        capture_window(&mut commands, capture.path.clone());
        capture.saved = true;
    }
}

fn steady_elapsed(previous: f32, delta: f32) -> f32 {
    if delta < 0.25 { previous + delta } else { 0. }
}

fn benchmark(
    mut commands: Commands,
    time: Res<Time<Real>>,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut benchmark: ResMut<Benchmark>,
    mut exit: MessageWriter<AppExit>,
    rigs: Query<(&animation::Motion, &ChildOf)>,
    actors: Query<&view::Actor>,
    transforms: Query<&Transform>,
    ziplines: Query<&ziplines::Zipline>,
    map: Res<view::MidtownReady>,
    cameras: Query<(&view::Preview, &Camera)>,
) {
    benchmark.elapsed += time.delta_secs();
    let rigs_ready = rigs.iter().filter(|(rig, _)| rig.ready(&assets)).count();
    if director.last_tick.is_some() && map.ready_for_capture(&director) && rigs_ready == SLOT_COUNT
    {
        let elapsed = benchmark.elapsed;
        let ready_at = *benchmark.ready_at.get_or_insert(elapsed);
        if !benchmark.snapshot_taken
            && elapsed - ready_at >= 0.25
            && benchmark.capture_tick.zip(director.last_tick).is_some_and(|(target, actual)| actual >= target)
            && let Some(path) = benchmark.screenshot.clone()
        {
            benchmark.captured_tick = director.last_tick;
            benchmark.snapshot_taken = true;
            capture_benchmark(&mut commands, path);
        }
        if benchmark.sample_start.is_none() {
            benchmark.steady_seconds = steady_elapsed(benchmark.steady_seconds, time.delta_secs());
            if benchmark.steady_seconds >= 2.5 {
                benchmark.sample_start = Some(elapsed);
            }
        }
    }
    if let Some(start) = benchmark.sample_start {
        let selected_riding = director.focus
            && rigs.iter().any(|(rig, parent)| {
                rig.riding()
                    && actors
                        .get(parent.parent())
                        .is_ok_and(|actor| actor.slot == director.selected)
            });
        if selected_riding {
            benchmark.selected_zipline_frames += 1;
        }
        if benchmark.first_tick.is_none() {
            benchmark.first_tick = director.last_tick;
        }
        benchmark.frames.push(time.delta_secs() * 1000.);
        for (rig, parent) in &rigs {
            let Ok(actor) = actors.get(parent.parent()) else { continue };
            if !actor.flags.alive || (director.focus && actor.slot != director.selected) {
                benchmark.previous_pose[actor.slot] = [None; 4];
                continue;
            }
            let pose = rig.pose_joints().map(|joint| {
                let entity = joint?;
                transforms.get(entity).ok().map(|transform| (entity, transform.rotation))
            });
            if pose.iter().zip(benchmark.previous_pose[actor.slot]).any(|(now, old)| {
                let (Some((entity, rotation)), Some((previous, before))) = (now, old) else { return false };
                *entity == previous && rotation.dot(before).abs() < 0.999_999
            }) {
                benchmark.animated_pose_frames[actor.slot] += 1;
            }
            benchmark.previous_pose[actor.slot] = pose;
        }
        for (preview, camera) in &cameras {
            if camera.is_active {
                if let Some(slot) = preview.output_slot {
                    benchmark.rendered_slots[slot] += 1;
                } else {
                    benchmark.focused_frames += 1;
                }
            }
        }
        if !benchmark.snapshot_taken && benchmark.capture_tick.is_none()
            && benchmark.elapsed >= start + 2.
            && (!director.focus || selected_riding || benchmark.elapsed >= start + 3.)
        {
            if let Some(path) = benchmark.screenshot.clone() {
                benchmark.captured_tick = director.last_tick;
                capture_benchmark(&mut commands, path);
            }
            benchmark.snapshot_taken = true;
        }
    }
    let finish = benchmark
        .sample_start
        .map_or(180., |start| start + benchmark.seconds);
    let awaiting_capture = benchmark.screenshot.is_some() && !benchmark.capture_complete;
    if benchmark.elapsed < finish || (awaiting_capture && benchmark.elapsed < 180.)
    {
        return;
    }
    benchmark.frames.sort_by(f32::total_cmp);
    let sample = &benchmark.frames;
    let p95 = sample.get(sample.len() * 95 / 100).copied();
    let fps = if sample.is_empty() {
        0.
    } else {
        1000. * sample.len() as f32 / sample.iter().sum::<f32>()
    };
    let players = director.shown.iter().filter(|p| p.is_some()).count();
    let seconds = sample.iter().sum::<f32>() * 0.001;
    let preview_hz = if seconds == 0. {
        vec![]
    } else if director.focus {
        vec![benchmark.focused_frames as f32 / seconds]
    } else {
        benchmark
            .rendered_slots
            .iter()
            .map(|count| *count as f32 / seconds)
            .collect()
    };
    let active_live = director.source == Source::Demo
        || director.signal_ok()
            && benchmark
                .first_tick
                .zip(director.last_tick)
                .is_some_and(|(first, last)| last > first + 32);
    let passed = sample.len() >= 10
        && preview_hz.iter().all(|hz| *hz >= 0.5)
        && director.roster_valid
        && ziplines.iter().count() > 0
        && active_live
        && map.ready_for_capture(&director)
        && rigs_ready == SLOT_COUNT
        && !awaiting_capture;
    let report = serde_json::json!({"fps": fps, "p95FrameMs": p95, "samples": sample.len(), "passed": passed,
        "players": players, "firstTick": benchmark.first_tick, "latestTick": director.last_tick, "matchId": director.active_match,
        "animatedRigs": rigs_ready, "ziplineRoutes": ziplines.iter().count(),
        "animatedPoseFrames": benchmark.animated_pose_frames,
        "mapReady": map.ready_for_capture(&director), "assetsReadySeconds": benchmark.ready_at,
        "steadyRenderSeconds": benchmark.sample_start, "previewHz": preview_hz,
        "previewDistance": director.preview_distance,
        "previewAtlas": director.preview_atlas,
        "selectedZiplineFrames": benchmark.selected_zipline_frames, "screenshotTick": benchmark.captured_tick,
        "view": if director.focus { "Single view" } else { director.view_rate.label() },
        "status": director.status});
    if let Err(error) = std::fs::write(&benchmark.path, format!("{report:#}\n")) {
        error!("{error}");
        exit.write(AppExit::error());
    } else {
        exit.write(if passed {
            AppExit::Success
        } else {
            AppExit::error()
        });
    }
}

fn stat_line(diagnostics: &DiagnosticsStore) -> Option<f64> {
    diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
}

fn run() -> anyhow::Result<AppExit> {
    let exe = std::env::current_exe()?;
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut assets = exe
        .parent()
        .expect("Windows executable directory")
        .join("assets");
    if !assets.is_dir() && exe.starts_with(workspace.join("target")) {
        assets = workspace.join("assets");
    }
    let mut live = None;
    let mut report = None;
    let mut screenshot = None;
    let mut capture_tick = None;
    let mut replay_file = None;
    let mut visual_audit = false;
    let mut preview_distance = 58.;
    let mut preview_atlas = None;
    let mut uncapped = false;
    let mut focus_slot = None;
    let mut view_rate = None;
    let mut seconds = 18.;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--match" => {
                let id = arguments
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing Match ID"))?;
                anyhow::ensure!(
                    id.parse::<u64>().is_ok_and(|id| id > 0),
                    "Match ID must be numeric"
                );
                live = Some(id);
            }
            "--assets" => {
                assets = PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing asset path"))?,
                )
            }
            "--benchmark" => {
                report =
                    Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        anyhow::anyhow!("Missing benchmark output path")
                    })?))
            }
            "--screenshot" => screenshot = arguments.next().map(PathBuf::from),
            "--screenshot-tick" => {
                capture_tick = Some(arguments.next().ok_or_else(|| anyhow::anyhow!("Missing screenshot tick"))?.parse()?);
            }
            "--replay-file" => {
                replay_file = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing replay path"))?,
                ))
            }
            "--visual-audit" => visual_audit = true,
            "--preview-atlas" => preview_atlas = Some(true),
            "--original-grid" => preview_atlas = Some(false),
            "--uncapped" => uncapped = true,
            "--preview-distance" => {
                preview_distance = arguments
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing preview distance"))?
                    .parse()?;
                anyhow::ensure!(
                    (28.0..=68.0).contains(&preview_distance),
                    "Preview distance must be 28–68"
                );
            }
            "--full-rate" => view_rate = Some(ViewRate::Full),
            "--balanced" => view_rate = Some(ViewRate::Balanced),
            "--economy" => view_rate = Some(ViewRate::Economy),
            "--focus" => {
                let slot: usize = arguments
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing camera slot"))?
                    .parse()?;
                anyhow::ensure!(
                    (1..=SLOT_COUNT).contains(&slot),
                    "Camera slot must be 1 through 12"
                );
                focus_slot = Some(slot - 1);
            }
            "--seconds" => {
                seconds = arguments
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing duration"))?
                    .parse()?;
                anyhow::ensure!(
                    (5.0..=180.0).contains(&seconds),
                    "Benchmark duration must be 5–180 seconds"
                );
            }
            _ => anyhow::bail!("Unknown argument {argument}"),
        }
    }
    anyhow::ensure!(
        assets.join(view::MIDTOWN_ASSET).is_file()
            && assets.join("ziplines.json").is_file()
            && assets.join("camera-collision.bin").is_file(),
        "Director could not find the Midtown assets in {}. Keep the assets folder next to the executable.",
        assets.display()
    );
    let preview_atlas =
        preview_atlas.unwrap_or_else(|| assets.join(preview_map::PREVIEW_ASSET).is_file());
    if preview_atlas {
        anyhow::ensure!(
            assets.join(preview_map::PREVIEW_ASSET).is_file(),
            "The preview atlas assets are missing from {}",
            assets.display()
        );
    }
    anyhow::ensure!(
        !visual_audit || replay_file.is_some(),
        "Visual audit requires a replay file"
    );
    let default_replay = {
        let broadcast = assets.join("demo/broadcast.bin");
        if broadcast.is_file() {
            broadcast
        } else {
            assets.join("demo/player-poses.ndjson")
        }
    };
    let replay_path = replay_file.unwrap_or(default_replay);
    let (replay, replay_error) = match feed::replay_frames(&replay_path) {
        Ok(frames) => (frames, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    if let Some(tick) = capture_tick {
        anyhow::ensure!(report.is_some() && screenshot.is_some() && live.is_none(),
            "Screenshot tick requires a rehearsal benchmark and screenshot");
        anyhow::ensure!(replay.first().zip(replay.last()).is_some_and(|(first, last)| (first.tick..=last.tick).contains(&tick)),
            "Screenshot tick is outside the rehearsal");
    }
    let camera_clip = camera_clip::CameraClip::load(&assets.join("camera-collision.bin"))?;
    let hero_stances = animation::HeroStances::load(&assets);
    let mut director = Director::new(assets.clone(), replay, replay_error);
    director.view_rate = view_rate.unwrap_or(if preview_atlas {
        ViewRate::Full
    } else {
        ViewRate::Balanced
    });
    director.focus = focus_slot.is_some();
    director.visual_audit = visual_audit;
    director.preview_distance = preview_distance;
    director.preview_atlas = preview_atlas;
    director.selected = focus_slot.unwrap_or(0);
    if let Some(match_id) = live {
        director.match_text = match_id;
        director.connect();
    }

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(
                bevy::gltf::GltfPlugin::default().add_custom_vertex_attribute(
                    "DIRECTOR_SURFACE",
                    preview_map::SURFACE_ATTRIBUTE,
                ),
            )
            .set(AssetPlugin {
                file_path: assets.to_string_lossy().into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "Deadlock Director".into(),
                    present_mode: if uncapped || preview_atlas {
                        PresentMode::AutoNoVsync
                    } else {
                        PresentMode::Fifo
                    },
                    resolution: WindowResolution::new(1440, 900),
                    resize_constraints: bevy::window::WindowResizeConstraints {
                        min_width: 850.,
                        min_height: 550.,
                        ..default()
                    },
                    ..default()
                }),
                ..default()
            }),
    )
    .add_plugins((
        FrameTimeDiagnosticsPlugin::default(),
        preview_map::PreviewMapPlugin,
    ))
    .insert_resource(ClearColor(Color::srgb_u8(12, 16, 21)))
    .insert_resource(camera_clip)
    .insert_resource(hero_stances)
    .insert_resource(director)
    .add_systems(Startup, view::setup)
    .add_systems(
        Update,
        (
            read_feed,
            view::input,
            view::check_midtown,
            view::switch_midtown_detail,
            view::update_actors,
            animation::animate,
            view::update_cameras,
            view::update_effects,
            view::update_objectives,
            view::refresh_screen,
            view::style_fonts,
        )
            .chain(),
    )
    .add_systems(
        PostUpdate,
        (
            animation::restore_aim_layer.before(bevy::app::AnimationSystems),
            animation::apply_aim_layer
                .after(bevy::app::AnimationSystems)
                .before(bevy::transform::TransformSystems::Propagate),
        ),
    );
    if let Some(path) = report {
        app.insert_resource(Benchmark {
            seconds,
            path,
            elapsed: 0.,
            frames: Vec::new(),
            first_tick: None,
            screenshot,
            capture_tick,
            captured_tick: None,
            snapshot_taken: false,
            capture_complete: false,
            ready_at: None,
            sample_start: None,
            steady_seconds: 0.,
            rendered_slots: [0; SLOT_COUNT],
            focused_frames: 0,
            selected_zipline_frames: 0,
            previous_pose: [[None; 4]; SLOT_COUNT],
            animated_pose_frames: [0; SLOT_COUNT],
        })
        .add_systems(Update, benchmark.after(view::update_cameras));
    } else if let Some(path) = screenshot {
        app.insert_resource(ReadyCapture {
            path,
            ready_seconds: 0.,
            saved: false,
        })
        .add_systems(Update, capture_when_ready);
    }
    Ok(app.run())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(AppExit::Success) => std::process::ExitCode::SUCCESS,
        Ok(_) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            if !std::env::args().any(|arg| arg == "--benchmark") {
                hotkeys::startup_error(&error.to_string());
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn players() -> Vec<Player> {
        (1..=12)
            .map(|slot| Player {
                slot,
                team: if slot < 7 { 2 } else { 3 },
                hero: u32::from(slot),
                name: format!("Player {slot}"),
                position: [0.; 3],
                velocity: [0.; 3],
                pitch: 0.,
                yaw: 0.,
                eye_angles: [0.; 2],
                body_yaw: 0.,
                hp: 100,
                max_hp: 100,
                flags: feed::PlayerFlags::default(),
            })
            .collect()
    }

    #[test]
    fn death_camera_keeps_its_own_corpse_until_base_or_respawn() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        let mut frame = Frame { tick: 100, players: players(), effects: Vec::new(), objectives: Vec::new() };
        frame.players[6].hp = 0;
        director.latch(&frame);
        director.clock = 100.;
        assert!(director.corpse(6).is_none());
        frame.tick = 110;
        frame.players[0].hp = 0;
        frame.players[0].position = [1200., 7000., 1000.];
        director.latch(&frame);
        director.clock = 110. + DEATH_VIEW_TICKS - 1.;
        assert_eq!(director.corpse(0).unwrap().0.position, [0.; 3]);
        director.clock += 1.;
        assert!(director.corpse(0).is_none());
        director.clock = 111.;
        frame.tick = 111;
        frame.players[0].hp = 100;
        director.latch(&frame);
        assert!(director.corpse(0).is_none());
    }

    #[test]
    fn melee_start_survives_the_end_of_a_short_replay_flag() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        let mut frame = Frame { tick: 112471, players: players(), effects: Vec::new(), objectives: Vec::new() };
        director.latch(&frame);
        frame.tick = 112472;
        frame.players[11].flags.melee = true;
        director.latch(&frame);
        frame.tick = 112478;
        director.latch(&frame);
        frame.tick = 112479;
        frame.players[11].flags.melee = false;
        director.latch(&frame);
        assert_eq!(director.last_melee[11], Some(112472));

        frame.tick = 112480;
        frame.players[11].hp = 0;
        director.latch(&frame);
        assert_eq!(director.last_melee[11], None);
    }

    #[test]
    fn cuts_require_the_connected_match_and_a_complete_fresh_roster() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        director.reset(Source::Live);
        director.active_match = Some(42);
        director.match_text = "42".into();
        director.last_arrival = Some(Instant::now());
        director.latch(&Frame {
            tick: 100,
            players: players(),
            effects: Vec::new(),
            objectives: Vec::new(),
        });
        assert!(director.cut_ready());
        director.match_text = "43".into();
        assert!(!director.cut_ready());
        director.match_text = "42".into();
        director.arm_current_roster();
        director.toggle_pause();
        assert!(!director.armed);
        assert!(!director.cut_ready());
        director.toggle_pause();
        director.last_arrival = None;
        assert!(!director.cut_ready());
    }

    #[test]
    fn roster_validation_rejects_duplicate_slots_and_wrong_teams() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        let mut roster = players();
        roster[11].slot = 11;
        director.latch(&Frame {
            tick: 100,
            players: roster,
            effects: Vec::new(),
            objectives: Vec::new(),
        });
        assert!(!director.roster_valid);
        let mut roster = players();
        roster[11].team = 2;
        director.latch(&Frame {
            tick: 104,
            players: roster,
            effects: Vec::new(),
            objectives: Vec::new(),
        });
        assert!(!director.roster_valid);
    }

    #[test]
    fn cuts_disarm_on_player_replacement_even_with_all_slots_present() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        director.latch(&Frame {
            tick: 100,
            players: players(),
            effects: Vec::new(),
            objectives: Vec::new(),
        });
        director.arm_current_roster();
        let mut roster = players();
        roster[5].name = "Substitute".into();
        director.latch(&Frame {
            tick: 104,
            players: roster,
            effects: Vec::new(),
            objectives: Vec::new(),
        });
        assert!(director.roster_valid);
        assert!(!director.armed);
    }
}
