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
struct Panel;
#[derive(Component)]
struct Summary;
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
        if !d.signal_ok() || !d.receiving() {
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
        self.validated(d, key, cursor, now, click && previously_shown == Some(key))
    }

    fn validated(
        &mut self,
        d: &Director,
        key: CameraEpoch,
        cursor: f64,
        now: Instant,
        confirm: bool,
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
        self.notice = self.planner.step(&proof, available, now);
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
        let r = self.validated(d, key, cursor, arrived, false);
        if needed {
            assert_eq!(r, Err("Check match ID and hero"));
            assert!(self.armed.is_none());
            assert_eq!(self.offered_check.take(), Some(key));
            assert!(self.validated(d, key, cursor, arrived, true).is_ok());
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
        let data = serde_json::json!({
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
        row.spawn((Summary, layout::text("", font, 20., TEXT)));
    });
}

fn refresh(
    d: Res<Director>,
    bridge: Res<DeadlockBridge>,
    mut trial: ResMut<Trial>,
    press: Query<&Interaction, (With<Check>, Changed<Interaction>)>,
    mut panel: Query<&mut Node, With<Panel>>,
    mut summary: Query<(&mut Text, &mut TextColor), With<Summary>>,
    mut caption: Query<&mut Text, (With<Caption>, Without<Summary>)>,
) {
    let now = Instant::now();
    let clicked = press.iter().any(|s| *s == Interaction::Pressed);
    let active = d.timeline.source == Source::Live && d.active_match.is_some() && !d.focus;
    let signal = trial.sample(&d, &bridge, clicked, now);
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
    trial.record(now, &d, &line, state, target, secs, signal);
    let mut display = line;
    if let Some(s) = secs {
        display.push_str(&format!("   {s:.1}s"));
    }
    if let Ok(lead) = signal {
        display.push_str(&format!("    |    +{lead:.1}s checked"));
    }
    if trial.log.is_none() || trial.rows >= 100_000 {
        display.push_str("   |   LOG OFF");
    }
    for (mut text, mut tint) in &mut summary {
        if text.0 != display {
            text.0.clone_from(&display);
        }
        tint.set_if_neq(TextColor(color));
    }
}
