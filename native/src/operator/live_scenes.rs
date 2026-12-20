//! Explicit live trial. The game reports a clock and POV but no match ID.
//! An operator checks that once per source. Only telemetry can change the POV.
use super::*;
use crate::{
    bridge::{CameraEpoch, DeadlockBridge, SourceEpoch},
    director::{Director, Source},
    dlns::{LiveScenes, Notice},
};
use std::{
    fs::File,
    io::Write,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component, Clone, Copy)]
pub(super) enum Glance { Camera, Phase, Advice }

#[derive(Component)]
struct Check;
#[derive(Component)]
struct Caption;

#[derive(Resource)]
pub(crate) struct Trial {
    planner: LiveScenes,
    source: Option<SourceEpoch>,
    armed: Option<SourceEpoch>,
    camera: Option<CameraEpoch>,
    offered_check: Option<CameraEpoch>,
    pub(super) notice: Notice,
    pub(super) current: Option<usize>,
    log: Option<File>,
    last_write: Option<(Instant, String)>,
    rows: u32,
    log_origin: Option<Instant>,
}

impl Trial {
    pub(crate) fn new(log: Option<File>) -> Self {
        Self {
            planner: LiveScenes::default(),
            source: None,
            armed: None,
            camera: None,
            offered_check: None,
            notice: Notice::Hold,
            current: None,
            log,
            last_write: None,
            rows: 0,
            log_origin: None,
        }
    }

    fn disarm(&mut self) {
        self.armed = None;
        self.offered_check = None;
        self.camera = None;
        self.planner.interrupt();
        self.notice = Notice::Hold;
        self.current = None;
    }

    fn sample(
        &mut self,
        d: &Director,
        bridge: &DeadlockBridge,
        click: bool,
        now: Instant,
        processing_started: Instant,
    ) -> Result<f64, &'static str> {
        self.notice = Notice::Hold;
        self.current = None;
        let previously_shown = self.offered_check.take();
        if click && self.armed.is_some() {
            self.disarm();
            return Err("Paused");
        }
        if d.timeline.source != Source::Live || d.active_match.is_none() || d.focus {
            self.disarm();
            self.planner = LiveScenes::default();
            return Err("Open live match");
        }
        if !d.signal_ok_at(now) || !d.receiving() {
            self.disarm();
            return Err("Waiting for SourceTV");
        }
        if !bridge.connected || bridge.client_count != 1 || !bridge.is_spectator {
            self.disarm();
            return Err("Waiting for one spectator");
        }
        let key = bridge.camera_epoch(d).ok_or("Waiting for hero camera")?;
        let seconds = bridge
            .take_client_match_time(d.active_match, now)
            .ok_or("Waiting for game clock")?;
        let cursor = d
            .timeline
            .live_cue_tick_at(seconds)
            .ok_or("Syncing game clock")?;
        self.validated(d, key, cursor, now, click && previously_shown == Some(key), processing_started)
    }

    fn validated(
        &mut self,
        d: &Director,
        key: CameraEpoch,
        cursor: f64,
        now: Instant,
        confirm: bool,
        processing_started: Instant,
    ) -> Result<f64, &'static str> {
        if self.source != Some(key.source) {
            self.source = Some(key.source);
            self.disarm();
            self.planner = LiveScenes::default();
        }
        if self.camera != Some(key) {
            self.planner.interrupt();
            self.camera = Some(key);
        }
        if !d.timeline.roster_valid
            || !d.timeline.clock.is_finite()
            || (cursor - d.timeline.clock).abs() > 32.
        {
            return Err("Syncing grid");
        }
        let proof = d
            .observations
            .verify(cursor, Some(key.slot), now)
            .map_err(|why| why.description())?;
        if !key.agrees_with(&proof) {
            return Err("Camera mismatch");
        }
        let available = std::array::from_fn(|q| {
            rehearsal::target(d, q).is_some_and(|p| proof.available(q, p.controller_index, p.hero))
        });
        if !available[key.slot] {
            return Err("Waiting for playable POV");
        }
        self.current = Some(key.slot);
        if self.armed.is_none() {
            if confirm {
                self.armed = Some(key.source);
            } else {
                self.offered_check = Some(key);
                return Err("Check match ID and hero");
            }
        }
        self.notice = self.planner.step_on_frame(&proof, available, now, processing_started);
        Ok(proof.verified_secs())
    }

    #[cfg(test)]
    pub(crate) fn check_recorded(
        &mut self,
        d: &Director,
        key: CameraEpoch,
        cursor: f64,
        arrived: Instant,
    ) {
        let needed = self.armed != Some(key.source);
        let r = self.validated(d, key, cursor, arrived, false, Instant::now());
        if needed {
            assert_eq!(r, Err("Check match ID and hero"));
            assert!(self.armed.is_none());
            assert_eq!(self.offered_check.take(), Some(key));
            assert!(self.validated(d, key, cursor, arrived, true, Instant::now()).is_ok());
        } else {
            assert!(r.is_ok(), "{r:?}");
        }
        assert_eq!(self.current, Some(key.slot));
        assert_eq!(self.armed, Some(key.source));
    }

    fn record(
        &mut self,
        now: Instant,
        d: &Director,
        bridge: &DeadlockBridge,
        line: &str,
        state: &str,
        target: Option<usize>,
        secs: Option<f32>,
        signal: Result<f64, &'static str>,
    ) {
        let Some(log) = self.log.as_mut() else { return };
        // One private, bounded log per launch. No outcomes, game commands or player names.
        if self.rows >= 100_000 {
            return;
        }
        if self.last_write.as_ref().is_some_and(|(at, previous)| {
            previous == line && now.saturating_duration_since(*at).as_millis() < 200
        }) {
            return;
        }
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        // Clock separation is an estimate from fresh spectator telemetry, not the
        // certified lookahead and not OBS or viewer latency. Never clamp a negative value.
        let head = d.timeline.exact_live_head_time();
        let age = d.source_age_at(now);
        // Match the observation proof's 6s source staleness limit, not the
        // looser 15s indicator used for reconnecting the relay.
        let single = bridge.has_single_source(d) && d.receiving()
            && age.is_some_and(|age| age < std::time::Duration::from_secs(6));
        let hud = single.then(|| bridge.take_client_match_time(d.active_match, now)).flatten();
        let raw_lead = head.zip(hud).map(|(h, c)| h - c);
        let cursor = hud.and_then(|s| d.timeline.live_cue_tick_at(s));
        let confirmed = bridge.camera_epoch(d).is_some_and(|k| self.armed == Some(k.source));
        let elapsed = now.saturating_duration_since(*self.log_origin.get_or_insert(now));
        let data = serde_json::json!({
            "seq": self.rows + 1, "elapsedMs": elapsed.as_millis() as u64,
            "headTick": d.timeline.live_head_tick(), "headSec": head, "hudSec": hud,
            "sourceAgeMs": age.map(|d| d.as_millis() as u64),
            "rawLeadSec": raw_lead, "cursorTick": cursor, "confirmed": confirmed,
            "ms": unix, "match": d.active_match, "tick": d.timeline.last_tick,
            "pov": self.current.map(|i|i+1), "state": state, "text": line,
            "target": target.map(|i| i+1), "remaining": secs, "verified": signal.ok(),
            "reason": signal.err().unwrap_or(self.planner.reason)
        });
        if writeln!(log, "{data}").is_err() {
            self.log = None;
        }
        self.last_write = Some((now, line.into()));
        self.rows += 1;
    }
}

#[cfg(test)]
impl Trial {
    /// Use the real confirmation button input and UI/log system, without opening a window.
    pub(crate) fn attach_recorded(app: &mut App, log: File) -> Entity {
        app.insert_resource(Self::new(Some(log)))
            .add_systems(Update, refresh.after(crate::director::read_feed).after(bridge::poll_bridge));
        app.world_mut().spawn((Check, Interaction::None)).id()
    }
    pub(crate) fn test_notice(&self) -> Notice { self.notice }
    pub(crate) fn awaiting_check(&self) -> bool { self.offered_check.is_some() }
    pub(crate) fn is_armed(&self) -> bool { self.armed.is_some() }
}

pub(super) fn register(app: &mut App) {
    let Some(path) = std::env::var_os("DM_LIVE_SCENES_LOG") else {
        return;
    };
    let log = File::create_new(path).ok();
    app.insert_resource(Trial::new(log)).add_systems(
        Update,
        refresh
            .after(input::input)
            .after(bridge::poll_bridge)
            .after(warmup::progress)
            .before(hud::refresh_tiles),
    );
}

pub(super) fn spawn(root: &mut ChildSpawnerCommands, font: &TextFont) {
    root.spawn((
        Panel,
        Node {
            display: Display::None,
            height: px(42),
            flex_shrink: 0.,
            align_items: AlignItems::Center,
            column_gap: px(15),
            ..default()
        },
        BackgroundColor(FEED),
    ))
    .with_children(|row| {
        row.spawn((
            Button,
            Check,
            BackgroundColor(ACTIVE_CHIP),
            Node {
                height: percent(100),
                width: px(155),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|b| {
            b.spawn((
                Caption,
                bevy::ui::FocusPolicy::Pass,
                layout::text("SCENES", font, 16., TEXT),
            ));
        });
        // Both columns remain mounted in every state. Only the optional action,
        // never the observed game camera, receives the switch highlight.
        let column = |width: Option<f32>| Node {
            width: width.map_or(Val::Auto, px),
            min_width: px(0),
            flex_grow: if width.is_none() { 1. } else { 0. },
            flex_shrink: 0.,
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            overflow: Overflow::clip(),
            ..default()
        };
        row.spawn(column(Some(184.))).with_children(|c| {
            c.spawn(layout::text("GAME CAMERA", font, 12., MUTED));
            c.spawn((Glance::Camera, layout::text("", font, 18., TEXT)));
        });
        row.spawn(column(None)).with_children(|c| {
            c.spawn((Glance::Phase, layout::text("", font, 12., MUTED)));
            c.spawn((Glance::Advice, layout::text("", font, 18., TEXT)));
        });
    });
}

#[path = "live_present.rs"]
mod present;

fn refresh(
    d: Res<Director>,
    bridge: Res<DeadlockBridge>,
    mut trial: ResMut<Trial>,
    press: Query<&Interaction, (With<Check>, Changed<Interaction>)>,
    mut panel: Query<&mut Node, With<Panel>>,
    mut fields: Query<(&Glance, &mut Text, &mut TextColor)>,
    mut caption: Query<&mut Text, (With<Caption>, Without<Glance>)>,
    #[cfg(test)] sim: Option<Res<crate::bridge::SimTime>>,
) {
    let processing_started = Instant::now();
    let now = processing_started;
    #[cfg(test)]
    let now = sim.as_deref().map_or(now, |s| s.0);
    let clicked = press.iter().any(|s| *s == Interaction::Pressed);
    let active = d.timeline.source == Source::Live && d.active_match.is_some() && !d.focus;
    let signal = trial.sample(&d, &bridge, clicked, now, processing_started);
    if signal.is_err() {
        trial.planner.interrupt();
    }
    for mut node in &mut panel {
        let display = if active { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    let label = if trial.armed.is_some() {
        "Pause Scenes"
    } else if trial.offered_check.is_some() {
        "Confirm match"
    } else {
        "Live Scenes"
    };
    for mut title in &mut caption {
        if title.0 != label {
            title.0 = label.into();
        }
    }
    let name = |slot: usize| {
        let hero = rehearsal::target(&d, slot).map_or("", |p| {
            let h = d.hero_name(p);
            if h == p.name { "" } else { h }
        });
        format!("#{} {:.18}", slot + 1, hero)
    };
    let (state, line, color, target, secs) = match trial.notice {
        Notice::Switch(q, s) => (
            "switch",
            format!("SWITCH   {}", name(q)),
            TAKE_AMBER,
            Some(q),
            Some(s),
        ),
        Notice::Prepare(q, s, push) => (
            "prepare",
            format!(
                "{}   {}   {s}s",
                if push { "HOLD T1" } else { "GET READY" },
                name(q)
            ),
            ON_AIR_BLUE,
            Some(q),
            None,
        ),
        Notice::Possible(q, s) => (
            "possible",
            format!("WAIT   {}   ~{s}s", name(q)),
            ON_AIR_BLUE,
            Some(q),
            None,
        ),
        Notice::Hold => match (signal, trial.current) {
            (Ok(_), Some(q)) => ("hold", format!("HOLD   {}", name(q)), TEXT, None, None),
            (Err(_), Some(q)) => (
                "check",
                format!(
                    "Check {}   {}   then confirm",
                    d.active_match.unwrap_or_default(),
                    name(q)
                ),
                TEXT,
                None,
                None,
            ),
            _ => (
                "offline",
                signal.err().unwrap_or("Waiting").to_owned(),
                MUTED,
                None,
                None,
            ),
        },
    };
    trial.record(now, &d, &bridge, &line, state, target, secs, signal);
    // Keep source, advisor and on-screen switcher status distinct. Do not retain
    // a candidate through interruption, even if a later offer has the same slot.
    let trusted = present::game_fields(trial.current, signal.is_ok(), trial.notice, name);
    let color = if trusted.is_some() { color } else { MUTED };
    let display = trusted.unwrap_or_else(|| present::Fields {
            camera: "Unconfirmed".into(),
            phase: if state == "check" { "VERIFY MATCH / DOUBLE-CLICK A TILE TO SWITCH IN GAME" } else { "STATUS" },
            advice: if state == "check" {
                format!("Match {}   {}", d.active_match.unwrap_or_default(),
                        trial.current.map(&name).unwrap_or_default().trim_end())
            } else if state == "offline" {
                line
            } else { "No verified camera".into() },
        });
    let phase: std::borrow::Cow<'_, str> = if trial.log.is_none() || trial.rows >= 100_000 {
        format!("{}   |   LOG OFF", display.phase).into()
    } else {
        display.phase.into()
    };
    for (part, mut text, mut tint) in &mut fields {
        let (value, ink) = match part {
            Glance::Camera => (display.camera.as_str(), TEXT),
            Glance::Phase => (phase.as_ref(), if state == "switch" { color } else { MUTED }),
            Glance::Advice => (display.advice.as_str(), color),
        };
        if text.0 != value { text.0 = value.into(); }
        tint.set_if_neq(TextColor(ink));
    }
}
