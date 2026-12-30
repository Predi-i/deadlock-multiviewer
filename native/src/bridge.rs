use crate::{
    TICKS_PER_SECOND,
    director::{Director, Source},
    match_state::Player,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::broadcast,
};

pub(crate) const BRIDGE_PORT: u16 = 47821;
const HEARTBEAT_TIMEOUT_SECS: f32 = 6.0;
// The HUD clock has whole-second granularity, plus a little delivery jitter.
#[cfg(test)]
const TAKE_CLOCK_MAX_AGE_SECS: f64 = 1.5;
const SWITCH_CONFIRM_SECS: f32 = 3.0;
const MAX_WS_PAYLOAD: usize = 65_536;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub(crate) enum BridgeCommand {
    Spectate {
        slot: u8,
        pawn_index: i32,
        hero_id: u32,
        team: u8,
        name: String,
        hero: String,
    },
}

/// One player card read left-to-right from Deadlock's TopBar (`TeamFriendly` / `TeamEnemy`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TopBarEntry {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) hero: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawTopBarEntry {
    HeroId(u32),
    Detail {
        #[serde(default)]
        id: u32,
        #[serde(default)]
        name: String,
        #[serde(default)]
        hero: String,
    },
}

impl RawTopBarEntry {
    fn into_entry(self) -> Option<TopBarEntry> {
        let entry = match self {
            Self::HeroId(id) => TopBarEntry {
                id,
                name: String::new(),
                hero: String::new(),
            },
            Self::Detail { id, name, hero } => TopBarEntry {
                id,
                name: name.trim().to_owned(),
                hero: hero.trim().to_owned(),
            },
        };
        (entry.id > 0 || !entry.name.is_empty() || !entry.hero.is_empty()).then_some(entry)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum InboundMessage {
    Sync {
        #[serde(default)]
        clock_text: Option<String>,
        #[serde(default)]
        game_time: Option<f64>,
        #[serde(default)]
        spectating: Option<String>,
        #[serde(default)]
        spectating_hero: Option<String>,
        #[serde(default)]
        spectating_hero_id: Option<u32>,
        #[serde(default)]
        is_spectator: bool,
        #[serde(default)]
        is_freecam: bool,
        #[serde(default)]
        topbar_team2: Option<Vec<RawTopBarEntry>>,
        #[serde(default)]
        topbar_team3: Option<Vec<RawTopBarEntry>>,
    },
    Pong {},
}

#[derive(Debug)]
enum BridgeEvent {
    ClientCount(usize),
    ServerError(String),
    Sync {
        received: Instant,
        match_secs: Option<f64>,
        spectating: Option<String>,
        spectating_hero: Option<String>,
        spectating_hero_id: Option<u32>,
        is_spectator: bool,
        is_freecam: bool,
        topbar_team2: Vec<TopBarEntry>,
        topbar_team3: Vec<TopBarEntry>,
    },
}

#[derive(Clone, Copy)]
struct ClientClock {
    seconds: f64,
    changed_at: Instant,
}

impl ClientClock {
    fn seconds_at(self, now: Instant) -> f64 {
        // The HUD sends whole seconds. Interpolate only inside the last reported
        // second so a paused or stalled spectator clock stops advancing.
        self.seconds
            + now
                .saturating_duration_since(self.changed_at)
                .as_secs_f64()
                .min(1.0)
    }
}

/// Local identities for a manual check, NOT a game-supplied match ID.
/// Compare the full value on press/release, the source after acceptance,
/// and the full value again for a pending recommendation.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SourceEpoch {
    pub(crate) selected_match: u64,
    opened_at: Instant,
    generation: u64,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CameraEpoch {
    pub(crate) source: SourceEpoch,
    pub(crate) slot: usize,
    pub(crate) hero: u32,
    controller: i32,
    generation: u64,
}

#[derive(Resource)]
pub(crate) struct DeadlockBridge {
    cmd_tx: broadcast::Sender<String>,
    evt_rx: Mutex<mpsc::Receiver<BridgeEvent>>,
    pub(crate) client_count: usize,
    pub(crate) connected: bool,
    pub(crate) is_spectator: bool,
    pub(crate) is_freecam: bool,
    pub(crate) spectating_name: Option<String>,
    pub(crate) spectating_hero: Option<String>,
    pub(crate) spectating_hero_id: Option<u32>,
    /// Left-to-right cards read directly from Deadlock's TopBar (`TeamFriendly` / `TeamEnemy`).
    pub(crate) topbar_team2: Vec<TopBarEntry>,
    pub(crate) topbar_team3: Vec<TopBarEntry>,
    client_clock: Option<ClientClock>,
    active_match: Option<u64>,
    opened_at: Option<Instant>,
    source_generation:u64,
    camera_generation:u64,
    pending_switch: Option<(usize, u32, Instant)>,
    switch_notice: Option<(Instant, String)>,
    server_error: Option<String>,
    pub(crate) last_heartbeat: Option<Instant>,
    pub(crate) last_switched: Option<(usize, Instant)>,
    logged_sync_sig: Option<(bool, bool)>,
}

impl DeadlockBridge {
    pub(crate) fn start() -> Self {
        let (cmd_tx, _) = broadcast::channel::<String>(64);
        let (evt_tx, evt_rx) = mpsc::channel::<BridgeEvent>();
        let server_cmd_tx = cmd_tx.clone();

        thread::Builder::new()
            .name("deadlock-bridge".to_owned())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    bevy::log::warn!("Deadlock bridge: failed to start tokio runtime");
                    return;
                };
                rt.block_on(run_server(server_cmd_tx, evt_tx));
            })
            .ok();

        Self::new(cmd_tx, evt_rx)
    }

    #[cfg(test)]
    pub(crate) fn disconnected_for_test() -> Self {
        Self::detached()
    }

    /// Explicit offline benchmarks need no socket, listener or game client.
    pub(crate) fn detached() -> Self {
        let (cmd_tx, _) = broadcast::channel(1);
        let (_, evt_rx) = mpsc::channel();
        Self::new(cmd_tx, evt_rx)
    }

    fn new(cmd_tx: broadcast::Sender<String>, evt_rx: mpsc::Receiver<BridgeEvent>) -> Self {
        Self {
            cmd_tx,
            evt_rx: Mutex::new(evt_rx),
            client_count: 0,
            connected: false,
            is_spectator: false,
            is_freecam: false,
            spectating_name: None,
            spectating_hero: None,
            spectating_hero_id: None,
            topbar_team2: Vec::new(),
            topbar_team3: Vec::new(),
            client_clock: None,
            active_match: None,
            opened_at: None,
            source_generation:0,
            camera_generation:0,
            pending_switch: None,
            switch_notice: None,
            server_error: None,
            last_heartbeat: None,
            last_switched: None,
            logged_sync_sig: None,
        }
    }

    fn invalidate_observer(&mut self) {
        // No switch in an earlier connection or clock epoch can be
        // acknowledged by a later sync, even if it reports the same hero.
        self.pending_switch = None;
        self.last_switched = None;
        self.source_generation=self.source_generation.wrapping_add(1);
        self.camera_generation=self.camera_generation.wrapping_add(1);
    }

    fn clear_live_state(&mut self) {
        self.invalidate_observer();
        self.is_spectator = false;
        self.is_freecam = false;
        self.spectating_name = None;
        self.spectating_hero = None;
        self.spectating_hero_id = None;
        self.topbar_team2.clear();
        self.topbar_team3.clear();
        self.client_clock = None;
        self.last_heartbeat = None;
        self.pending_switch = None;
        self.last_switched = None;
        self.logged_sync_sig = None;
    }

    pub(crate) fn spectate_player(&mut self, slot: usize, player: &Player, hero_name: &str) {
        let now = Instant::now();
        if let Some(err) = self.server_error.as_deref() {
            self.switch_notice = Some((now, err.to_owned()));
            crate::session_log::warn("BRIDGE", &format!("switch slot={} failed: {err}", slot + 1));
            bevy::log::warn!("Camera {}: {err}", slot + 1);
            return;
        }
        if self.client_count == 0 {
            let message = "Deadlock Mod offline — click Setup Bridge or restart Deadlock.";
            self.switch_notice = Some((now, message.into()));
            crate::session_log::warn("BRIDGE", &format!("switch slot={} failed: no client connected", slot + 1));
            bevy::log::warn!("Camera {}: {message}", slot + 1);
            return;
        }
        if self.client_count > 1 {
            self.switch_notice = Some((now, "Several clients connected; camera unchanged".into()));
            crate::session_log::warn("BRIDGE", &format!("switch slot={} ignored: {} clients connected", slot + 1, self.client_count));
            return;
        }
        if player.pawn_index <= 0 || player.hero == 0 {
            self.switch_notice = Some((now, format!("Camera {} has no hero pawn", slot + 1)));
            crate::session_log::warn("BRIDGE", &format!("switch slot={} ignored: pawn={} hero={}", slot + 1, player.pawn_index, player.hero));
            return;
        }
        let spec_slot = if player.controller_index > 0 {
            (player.controller_index.min(u8::MAX as i32)) as u8
        } else {
            (slot + 1) as u8
        };
        let cmd = BridgeCommand::Spectate {
            slot: spec_slot,
            pawn_index: player.pawn_index,
            hero_id: player.hero,
            team: player.team,
            name: player.name.clone(),
            hero: hero_name.to_owned(),
        };
        if let Ok(json) = serde_json::to_string(&cmd)
            && self.cmd_tx.send(json).is_ok()
        {
            self.camera_generation = self.camera_generation.wrapping_add(1);
            if self.is_spectating(player, hero_name) {
                // Already watching this player; no need to wait 2s for a new heartbeat.
                self.pending_switch = None;
                self.switch_notice = None;
                self.last_switched = Some((slot, now));
            } else {
                self.pending_switch = Some((slot, player.hero, now));
                self.switch_notice = Some((now, format!("Switching to camera {}…", slot + 1)));
            }
            crate::session_log::info(
                "BRIDGE",
                &format!(
                    "spectate slot={} hero={} pawn={} name={}",
                    slot + 1,
                    hero_name,
                    player.pawn_index,
                    player.name
                ),
            );
            bevy::log::info!(
                "Camera {}: sending spec_target {}",
                slot + 1,
                player.pawn_index
            );
        }
    }

    pub(crate) fn switch_notice(&self) -> Option<&str> {
        self.switch_notice
            .as_ref()
            .filter(|(at, _)| at.elapsed().as_secs_f32() <= 5.)
            .map(|(_, text)| text.as_str())
    }

    pub(crate) fn switch_notice_is_error(&self) -> bool {
        self.switch_notice()
            .is_some_and(|msg| !msg.starts_with("Switching to camera"))
    }

    pub(crate) fn client_match_time(&self, match_id: Option<u64>, now: Instant) -> Option<f64> {
        if self.active_match != match_id
            || self.last_heartbeat.is_none_or(|at| {
                now.saturating_duration_since(at).as_secs_f32() > HEARTBEAT_TIMEOUT_SECS
            })
        {
            return None;
        }
        self.client_clock.map(|clock| clock.seconds_at(now))
    }

    #[cfg(test)]
    pub(crate) fn take_client_match_time(
        &self,
        match_id: Option<u64>,
        now: Instant,
    ) -> Option<f64> {
        let clock = self.client_clock?;
        if now
            .saturating_duration_since(clock.changed_at)
            .as_secs_f64()
            >= TAKE_CLOCK_MAX_AGE_SECS
        {
            return None;
        }
        // Keep the presentation's clamped pause clock unchanged. A take
        // needs recent progress, not just a still-connected bridge.
        self.client_match_time(match_id, now)
    }

    /// Camera telemetry is a separate condition from a connected clock.
    /// This is a match selected in the viewer, not a match ID attested by
    /// the game: the current Panorama protocol carries no match identifier.
    #[cfg(test)]
    pub(crate) fn has_single_source(&self, director: &Director) -> bool {
        self.connected
            && self.client_count == 1
            && self.is_spectator
            && self.active_match.is_some()
            && self.active_match == director.active_match
            && self.opened_at == director.opened_at
            && self.pending_switch.is_none()
    }

    /// The bridge may report localized labels as well as a numeric ID.
    /// A missing label is not a contradiction. An exact label belonging
    /// solely to a *different* player in this roster is.
    pub(crate) fn unique_target(&self, director: &Director) -> Option<usize> {
        let roster = &director.timeline.shown;
        let matches: Vec<usize> = roster
            .iter()
            .enumerate()
            .filter_map(|(slot, p)| {
                let p = p.as_ref()?;
                self.is_spectating(p, director.hero_name(p)).then_some(slot)
            })
            .collect();
        let name = self
            .spectating_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let slot = match matches.as_slice() {
            [] => return None,
            [only] => *only,
            many => {
                // Disambiguate duplicate heroes (e.g. practice/custom lobbies) by player name.
                let target_name = name?;
                let mut by_name = many.iter().copied().filter(|&s| {
                    roster[s]
                        .as_ref()
                        .is_some_and(|p| p.name.trim().eq_ignore_ascii_case(target_name))
                });
                let found = by_name.next()?;
                if by_name.next().is_some() {
                    return None;
                }
                found
            }
        };
        if let Some(name) = name {
            let named = |p: &Player| p.name.trim().eq_ignore_ascii_case(name);
            if !named(roster[slot].as_ref()?) && roster.iter().flatten().any(named) {
                return None;
            }
        }
        Some(slot)
    }

    #[cfg(test)]
    pub(crate) fn camera_epoch(&self,director:&Director) -> Option<CameraEpoch> {
        if !self.has_single_source(director) {return None;}
        let slot=self.unique_target(director)?;
        let p=director.timeline.shown[slot].as_ref()?;
        if p.hero==0 || p.controller_index<=0 || usize::from(p.slot) != slot+1 {return None;}
        Some(CameraEpoch {
            source:SourceEpoch {selected_match:self.active_match?,opened_at:self.opened_at?,generation:self.source_generation},
            slot,hero:p.hero,controller:p.controller_index,generation:self.camera_generation
        })
    }

    pub(crate) fn is_spectating(&self, player: &Player, hero_name: &str) -> bool {
        if !self.connected || !self.is_spectator || self.is_freecam {
            return false;
        }
        if let Some(hero_id) = self.spectating_hero_id.filter(|&id| id > 0) {
            return player.hero == hero_id;
        }
        if let Some(target) = self.spectating_name.as_deref() {
            return target.eq_ignore_ascii_case(player.name.trim());
        }
        self.spectating_hero
            .as_deref()
            .is_some_and(|target| target.eq_ignore_ascii_case(hero_name.trim()))
    }

    fn record_client_clock(&mut self, seconds: Option<f64>, now: Instant) {
        let Some(seconds) = seconds.filter(|s| s.is_finite() && *s > 0.0) else {
            self.client_clock = None;
            return;
        };
        // A repeat may be a heartbeat during a pause or only a POV change.
        // Keep the original sample time until the HUD clock actually moves.
        if self
            .client_clock
            .is_none_or(|clock| clock.seconds != seconds)
        {
            self.client_clock = Some(ClientClock {
                seconds,
                changed_at: now,
            });
        }
    }

    fn confirm_switch(&mut self, director: &Director, now: Instant) {
        let Some((slot, hero, started)) = self.pending_switch else {
            return;
        };
        if now.saturating_duration_since(started).as_secs_f32() > SWITCH_CONFIRM_SECS {
            self.pending_switch = None;
            self.switch_notice =
                Some((now, format!("Deadlock did not confirm camera {}", slot + 1)));
            crate::session_log::warn(
                "BRIDGE",
                &format!("switch timeout slot={} hero={hero}", slot + 1),
            );
            bevy::log::warn!(
                "Deadlock did not confirm the requested POV for camera {}",
                slot + 1
            );
        } else if self.client_count == 1
            && self
                .last_heartbeat
                .is_some_and(|at| at >= started && at <= now)
            && let Some(player) = director.timeline.shown[slot].as_ref()
            && player.hero == hero
            && self.unique_target(director) == Some(slot)
        {
            self.pending_switch = None;
            self.switch_notice = None;
            self.last_switched = Some((slot, now));
            crate::session_log::info(
                "BRIDGE",
                &format!("switch confirmed slot={} hero={hero}", slot + 1),
            );
            bevy::log::info!("Deadlock confirmed camera {} (hero {hero})", slot + 1);
        }
    }
}

/// Test-only clock for an accelerated, deterministic offline spectator session.
#[cfg(test)]
#[derive(Resource)]
pub(crate) struct SimTime(pub(crate) Instant);

pub(crate) fn poll_bridge(
    mut director: ResMut<Director>,
    mut bridge: ResMut<DeadlockBridge>,
    #[cfg(test)] sim: Option<Res<SimTime>>,
) {
    let now = Instant::now();
    #[cfg(test)]
    let now = sim.as_deref().map_or(now, |s| s.0);
    if director.active_match != bridge.active_match || director.opened_at != bridge.opened_at {
        bridge.active_match = director.active_match;
        bridge.opened_at = director.opened_at;
        bridge.clear_live_state();
        bridge.switch_notice = None;
    }
    {
        let rx = bridge
            .evt_rx
            .get_mut()
            .expect("bridge receiver is main-thread only");
        let mut pending = Vec::new();
        while let Ok(evt) = rx.try_recv() {
            pending.push(evt);
        }
        for evt in pending {
            match evt {
                BridgeEvent::ServerError(msg) => {
                    crate::session_log::error("BRIDGE", &msg);
                    bridge.server_error = Some(msg);
                }
                BridgeEvent::ClientCount(count) => {
                    if bridge.client_count != count {
                        crate::session_log::info(
                            "BRIDGE",
                            &format!("clients {} -> {count}", bridge.client_count),
                        );
                        // A return from two clients to one needs a new Sync.
                        // Do not keep the client that happened to speak last.
                        bridge.client_count = count;
                        bridge.connected = false;
                        bridge.clear_live_state();
                    }
                }
                BridgeEvent::Sync {
                    received,
                    match_secs,
                    spectating,
                    spectating_hero,
                    spectating_hero_id,
                    is_spectator,
                    is_freecam,
                    topbar_team2,
                    topbar_team3,
                } => {
                    if bridge.client_count != 1
                        || bridge.opened_at.is_some_and(|start| received < start)
                        || bridge.last_heartbeat.is_some_and(|at| received < at)
                    {
                        continue;
                    }
                    // Count intervening transitions even when several syncs
                    // are drained together (A -> B -> A in one UI frame).
                    let discontinuity=bridge.client_clock.is_some_and(|prior| {
                        let elapsed=received.saturating_duration_since(prior.changed_at).as_secs_f64();
                        match_secs.is_none_or(|s| !s.is_finite() || s<=0. || s < prior.seconds
                            || s > prior.seconds + elapsed + 2.)
                    }) || bridge.last_heartbeat.is_some_and(|at|
                        received.saturating_duration_since(at).as_secs_f32() > HEARTBEAT_TIMEOUT_SECS);
                    let eff_id = (!is_freecam).then(|| spectating_hero_id.filter(|&id| id > 0)).flatten();
                    let eff_name = (!is_freecam).then(|| spectating.as_deref().filter(|s| !s.is_empty())).flatten();
                    let eff_hero = (!is_freecam).then(|| spectating_hero.as_deref().filter(|s| !s.is_empty())).flatten();
                    if discontinuity || bridge.is_spectator != is_spectator {
                        bridge.invalidate_observer();
                    } else if bridge.is_freecam != is_freecam
                        || bridge.spectating_hero_id != eff_id
                        || bridge.spectating_name.as_deref() != eff_name
                        || bridge.spectating_hero.as_deref() != eff_hero
                    {
                        bridge.camera_generation = bridge.camera_generation.wrapping_add(1);
                    }
                    bridge.connected = true;
                    bridge.is_spectator = is_spectator;
                    bridge.is_freecam = is_freecam;
                    // Preserve receive time: a blocked renderer may drain
                    // several seconds of obsolete heartbeats in one update.
                    bridge.last_heartbeat = Some(received);
                    bridge.record_client_clock(match_secs, received);
                    let has_clock = match_secs.is_some_and(|s| s.is_finite() && s > 0.0);
                    let sync_sig = (is_spectator, has_clock);
                    if bridge.logged_sync_sig != Some(sync_sig) {
                        bridge.logged_sync_sig = Some(sync_sig);
                        crate::session_log::info(
                            "BRIDGE",
                            &format!(
                                "sync spectator={is_spectator} freecam={is_freecam} clock={match_secs:?} hero_id={spectating_hero_id:?} name={spectating:?}"
                            ),
                        );
                    }
                    if is_spectator && !is_freecam {
                        bridge.spectating_name = spectating.filter(|s| !s.is_empty());
                        bridge.spectating_hero = spectating_hero.filter(|s| !s.is_empty());
                        bridge.spectating_hero_id = spectating_hero_id.filter(|&id| id > 0);
                    } else {
                        bridge.spectating_name = None;
                        bridge.spectating_hero = None;
                        bridge.spectating_hero_id = None;
                    }
                    if is_spectator {
                        if !topbar_team2.is_empty() && bridge.topbar_team2 != topbar_team2 {
                            crate::session_log::info(
                                "BRIDGE",
                                &format!("topbar team2={topbar_team2:?}"),
                            );
                            bridge.topbar_team2 = topbar_team2;
                        }
                        if !topbar_team3.is_empty() && bridge.topbar_team3 != topbar_team3 {
                            crate::session_log::info(
                                "BRIDGE",
                                &format!("topbar team3={topbar_team3:?}"),
                            );
                            bridge.topbar_team3 = topbar_team3;
                        }
                    } else {
                        bridge.topbar_team2.clear();
                        bridge.topbar_team3.clear();
                    }
                }
            }
        }
    }

    if bridge.connected
        && bridge
            .last_heartbeat
            .is_some_and(|t| now.saturating_duration_since(t).as_secs_f32() > HEARTBEAT_TIMEOUT_SECS)
    {
        crate::session_log::warn("BRIDGE", "heartbeat timeout (>6s), clearing live sync");
        bridge.connected = false;
        bridge.clear_live_state();
    }

    if director.timeline.source == Source::Live && director.demo_stream.is_none() {
        let client_secs = bridge.client_match_time(director.active_match, now);
        let client_tick = client_secs.and_then(|secs| director.timeline.live_tick_at(secs));
        if let (Some(tip), Some(tick)) = (director.timeline.live_head_tick(), client_tick) {
            let lead = ((tip - tick) / TICKS_PER_SECOND) as f32;
            if (-300.0..=300.0).contains(&lead) {
                director.lead_secs = Some(lead);
            } else {
                director.lead_secs = None;
            }
        } else {
            director.lead_secs = None;
        }
    }
    bridge.confirm_switch(&director, now);
}

pub(crate) fn parse_clock_text(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let magnitude = trimmed.strip_prefix(['-', '\u{2212}']);
    let body = magnitude.unwrap_or(trimmed);
    let mut parts = body.split(':');
    let first: u32 = parts.next()?.trim().parse().ok()?;
    let second: u32 = parts.next()?.trim().parse().ok()?;
    if second >= 60 {
        return None;
    }
    let seconds = if let Some(third) = parts.next() {
        let third: u32 = third.trim().parse().ok()?;
        if third >= 60 || parts.next().is_some() {
            return None;
        }
        f64::from(first) * 3600.0 + f64::from(second * 60 + third)
    } else {
        f64::from(first) * 60.0 + f64::from(second)
    };
    Some(if magnitude.is_some() {
        -seconds
    } else {
        seconds
    })
}

async fn run_server(cmd_tx: broadcast::Sender<String>, evt_tx: mpsc::Sender<BridgeEvent>) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
    let listener = match TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(err) => {
            bevy::log::warn!("Deadlock bridge could not bind {addr}: {err}");
            let _ = evt_tx.send(BridgeEvent::ServerError(format!(
                "Bridge port {BRIDGE_PORT} is busy (another Multiviewer running?)"
            )));
            return;
        }
    };
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let cmd_rx = cmd_tx.subscribe();
        let evt_tx = evt_tx.clone();
        let clients = Arc::clone(&clients);
        tokio::spawn(async move {
            let _ = handle_connection(stream, cmd_rx, evt_tx, clients).await;
        });
    }
}

fn allowed_ws_origin(origin: Option<&str>) -> bool {
    let Some(origin) = origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if origin.eq_ignore_ascii_case("null") {
        return true;
    }
    if let Ok(extra) = std::env::var("DM_BRIDGE_ORIGIN")
        && !extra.trim().is_empty()
        && origin.eq_ignore_ascii_case(extra.trim())
    {
        return true;
    }
    let lower = origin.to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower == "https://predi-i.github.io"
}

async fn handle_connection(
    mut stream: TcpStream,
    cmd_rx: broadcast::Receiver<String>,
    evt_tx: mpsc::Sender<BridgeEvent>,
    clients: Arc<AtomicUsize>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos + 4);
        }
        if buf.len() >= 8192 {
            return write_http(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Headers too large",
            )
            .await;
        }
        let Ok(read_res) =
            tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut chunk)).await
        else {
            return Ok(());
        };
        let n = read_res?;
        if n == 0 {
            break None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let Some(header_end) = header_end else {
        return Ok(());
    };
    let req = String::from_utf8_lossy(&buf[..header_end]);
    let mut first_parts = req.lines().next().unwrap_or("").split_whitespace();
    let method = first_parts.next().unwrap_or("");
    let path = first_parts.next().unwrap_or("/");
    if method != "GET" {
        return write_http(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Method Not Allowed",
        )
        .await;
    }

    let mut ws_key: Option<String> = None;
    let mut origin: Option<String> = None;
    for line in req.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(v.trim().to_owned());
            } else if k.trim().eq_ignore_ascii_case("origin") {
                origin = Some(v.trim().to_owned());
            }
        }
    }

    if path.starts_with("/ws")
        && let Some(key) = ws_key
    {
        if !allowed_ws_origin(origin.as_deref()) {
            return write_http(&mut stream, "403 Forbidden", "text/plain", b"Forbidden origin")
                .await;
        }
        let accept = ws_accept_key(&key);
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await?;
        let leftover = buf[header_end..].to_vec();
        let count = clients.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = evt_tx.send(BridgeEvent::ClientCount(count));

        let res = run_ws_loop(stream, leftover, cmd_rx, &evt_tx).await;

        let count = clients.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        let _ = evt_tx.send(BridgeEvent::ClientCount(count));
        return res;
    }

    if path.starts_with("/health") {
        let body = format!(r#"{{"ok":true,"port":{BRIDGE_PORT}}}"#);
        write_http(&mut stream, "200 OK", "application/json", body.as_bytes()).await
    } else if path == "/" || path.starts_with("/bridge.html") {
        write_http(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            BRIDGE_HTML.as_bytes(),
        )
        .await
    } else {
        write_http(&mut stream, "404 Not Found", "text/plain", b"Not Found").await
    }
}

async fn write_http(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn run_ws_loop(
    stream: TcpStream,
    leftover: Vec<u8>,
    mut cmd_rx: broadcast::Receiver<String>,
    evt_tx: &mpsc::Sender<BridgeEvent>,
) -> std::io::Result<()> {
    const WS_PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
    const WS_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

    let (reader, mut writer) = stream.into_split();
    let mut reader = std::io::Cursor::new(leftover).chain(reader);
    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);

    let write_task = tokio::spawn(async move {
        let mut last_ping = Instant::now();
        loop {
            while let Ok(frame) = ctrl_rx.try_recv() {
                let is_close = frame.first().is_some_and(|b| (b & 0x0F) == 0x8);
                if writer.write_all(&frame).await.is_err() || is_close {
                    let _ = writer.flush().await;
                    return;
                }
            }
            if last_ping.elapsed() >= WS_PING_INTERVAL {
                last_ping = Instant::now();
                if writer.write_all(&encode_ws_frame(0x9, b"mv")).await.is_err() {
                    return;
                }
            }
            match tokio::time::timeout(std::time::Duration::from_millis(25), cmd_rx.recv()).await {
                Ok(Ok(payload)) => {
                    let frame = encode_ws_frame(0x1, payload.as_bytes());
                    if writer.write_all(&frame).await.is_err() {
                        return;
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => return,
                Err(_) => continue,
            }
        }
    });

    let mut frag_opcode: Option<u8> = None;
    let mut frag_buf: Vec<u8> = Vec::new();
    let read_res = loop {
        let frame_res = match tokio::time::timeout(WS_READ_TIMEOUT, read_ws_frame(&mut reader)).await
        {
            Ok(res) => res,
            Err(_) => {
                // Reap zombie connections (e.g. crashed Deadlock/CEF) so client_count never sticks > 1.
                break Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "ws read timeout",
                ));
            }
        };
        match frame_res {
            Ok((fin, opcode, payload)) => match opcode {
                0x0 => {
                    if frag_opcode.is_none() {
                        continue;
                    }
                    if frag_buf.len() + payload.len() > MAX_WS_PAYLOAD {
                        break Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "ws message too large",
                        ));
                    }
                    frag_buf.extend_from_slice(&payload);
                    if fin {
                        let op = frag_opcode.take().unwrap_or(0x1);
                        let msg_bytes = std::mem::take(&mut frag_buf);
                        if op == 0x1 {
                            handle_ws_text(&msg_bytes, evt_tx);
                        }
                    }
                }
                0x1 | 0x2 => {
                    if fin {
                        frag_opcode = None;
                        frag_buf.clear();
                        if opcode == 0x1 {
                            handle_ws_text(&payload, evt_tx);
                        }
                    } else {
                        frag_opcode = Some(opcode);
                        frag_buf = payload;
                    }
                }
                0x8 => {
                    let _ = ctrl_tx.try_send(encode_ws_frame(0x8, &[]));
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(100), async {
                        while !write_task.is_finished() {
                            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        }
                    })
                    .await;
                    break Ok(());
                }
                0x9 => {
                    let _ = ctrl_tx.try_send(encode_ws_frame(0xA, &payload));
                }
                0xA => {} // Pong keeps the connection alive (resets WS_READ_TIMEOUT).
                _ => {}
            },
            Err(err) => break Err(err),
        }
    };
    write_task.abort();
    read_res
}

fn handle_ws_text(payload: &[u8], evt_tx: &mpsc::Sender<BridgeEvent>) {
    handle_ws_text_at(payload, evt_tx, Instant::now())
}

fn handle_ws_text_at(payload: &[u8], evt_tx: &mpsc::Sender<BridgeEvent>, received: Instant) {
    let Ok(text) = std::str::from_utf8(payload) else {
        return;
    };
    let Ok(msg) = serde_json::from_str::<InboundMessage>(text) else {
        return;
    };
    match msg {
        InboundMessage::Sync {
            clock_text,
            game_time,
            spectating,
            spectating_hero,
            spectating_hero_id,
            is_spectator,
            is_freecam,
            topbar_team2,
            topbar_team3,
        } => {
            let match_secs = game_time
                .filter(|v| v.is_finite() && *v > 0.0)
                .or_else(|| clock_text.as_deref().and_then(parse_clock_text));
            let sanitize_order = |raw: Option<Vec<RawTopBarEntry>>| -> Vec<TopBarEntry> {
                raw.unwrap_or_default()
                    .into_iter()
                    .filter_map(RawTopBarEntry::into_entry)
                    .take(6)
                    .collect()
            };
            let _ = evt_tx.send(BridgeEvent::Sync {
                received,
                match_secs,
                spectating: spectating.map(|s| s.trim().to_owned()),
                spectating_hero: spectating_hero.map(|s| s.trim().to_owned()),
                spectating_hero_id: spectating_hero_id.filter(|&id| id > 0),
                is_spectator,
                is_freecam,
                topbar_team2: sanitize_order(topbar_team2),
                topbar_team3: sanitize_order(topbar_team3),
            });
        }
        InboundMessage::Pong {} => {}
    }
}

fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | (opcode & 0x0F));
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

async fn read_ws_frame<R: tokio::io::AsyncRead + Unpin>(
    stream: &mut R,
) -> std::io::Result<(bool, u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).await?;
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7F;
    let len = match len_code {
        0..=125 => usize::from(len_code),
        126 => {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).await?;
            usize::from(u16::from_be_bytes(b))
        }
        _ => {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).await?;
            let n = u64::from_be_bytes(b);
            if n > MAX_WS_PAYLOAD as u64 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "ws frame too large",
                ));
            }
            n as usize
        }
    };
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).await?;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Ok((fin, opcode, payload))
}

fn ws_accept_key(client_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut input = Vec::with_capacity(client_key.len() + GUID.len());
    input.extend_from_slice(client_key.as_bytes());
    input.extend_from_slice(GUID.as_bytes());
    base64_encode(&sha1(&input))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

const BRIDGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>MV_INIT</title></head>
<body>
<script>
(() => {
  const params = new URLSearchParams(location.search);
  const port = Number(params.get('port')) || 47821;
  const wsUrl = 'ws://127.0.0.1:' + port + '/ws';
  let ws = null;
  let seq = 0;
  let reconnectTimer = null;

  function emit(obj) {
    const payload = 'MV:' + JSON.stringify({ seq: ++seq, ...obj });
    if (payload.length <= 4096) document.title = payload;
  }

  function connect() {
    if (reconnectTimer) { clearTimeout(reconnectTimer); reconnectTimer = null; }
    try { ws = new WebSocket(wsUrl); } catch (_) { scheduleReconnect(); return; }
    ws.onopen = () => emit({ cmd: 'bridge_ready', port });
    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        emit(msg);
      } catch (_) {}
    };
    ws.onclose = () => {
      emit({ cmd: 'bridge_closed' });
      scheduleReconnect();
    };
    ws.onerror = () => {
      try { ws.close(); } catch (_) {}
    };
  }

  function scheduleReconnect() {
    if (!reconnectTimer) reconnectTimer = setTimeout(connect, 1500);
  }

  function forwardHash() {
    const raw = location.hash ? location.hash.slice(1) : '';
    if (!raw || !ws || ws.readyState !== 1) return;
    try {
      const text = decodeURIComponent(raw);
      ws.send(text);
    } catch (_) {}
  }

  window.addEventListener('hashchange', forwardHash);
  connect();
})();
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_accept_matches_rfc6455_vector() {
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn parses_deadlock_match_clock_formats() {
        assert_eq!(parse_clock_text("00:00"), Some(0.0));
        assert_eq!(parse_clock_text("14:23"), Some(863.0));
        assert_eq!(parse_clock_text("1:02:05"), Some(3725.0));
        assert_eq!(parse_clock_text("-0:15"), Some(-15.0));
        assert_eq!(parse_clock_text("−0:15"), Some(-15.0));
        assert_eq!(parse_clock_text("1:99"), None);
        assert_eq!(parse_clock_text("1:02:05:04"), None);
        assert_eq!(parse_clock_text(""), None);
    }

    fn test_player(
        slot: u8,
        controller_index: i32,
        pawn_index: i32,
        hero: u32,
        name: &str,
    ) -> Player {
        Player {
            slot,
            controller_index,
            pawn_index,
            hero,
            team: if slot <= 6 { 2 } else { 3 },
            lane: 0,
            name: name.to_owned(),
            position: [0.0; 3],
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            eye_angles: [0.0; 2],
            body_yaw: 0.0,
            hp: 1000,
            max_hp: 1000,
            respawn_secs: None,
            hidden: false,
            scale: 1.0,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: Default::default(),
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    #[test]
    fn spectate_command_targets_the_pawn_and_waits_for_matching_telemetry() {
        let (tx, mut rx) = broadcast::channel(8);
        let (_, events) = mpsc::channel();
        let mut bridge = DeadlockBridge::new(tx, events);
        let player = test_player(1, 11, 245, 14, "PlayerA");
        bridge.spectate_player(0, &player, "Paradox");
        assert!(rx.try_recv().is_err());
        bridge.client_count = 2;
        bridge.spectate_player(0, &player, "Paradox");
        assert!(
            rx.try_recv().is_err(),
            "never broadcast a manual request to several clients"
        );
        bridge.client_count = 1;
        let mut invalid_player = player.clone();
        invalid_player.pawn_index = 0;
        bridge.spectate_player(0, &invalid_player, "Paradox");
        assert!(rx.try_recv().is_err());

        bridge.spectate_player(0, &player, "Paradox");
        let raw = rx.try_recv().expect("spectate json command");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(parsed["cmd"], "spectate");
        assert_eq!(parsed["slot"], 11);
        assert_eq!(parsed["pawn_index"], 245);
        assert_eq!(parsed["hero_id"], 14);
        assert_eq!(parsed["team"], 2);
        assert_eq!(parsed["hero"], "Paradox");
        let mut director = Director::new(Default::default(), Vec::new(), None);
        director.timeline.shown[0] = Some(player);
        bridge.connected = true;
        bridge.is_spectator = true;
        bridge.spectating_hero_id = Some(6);
        bridge.confirm_switch(&director, Instant::now());
        assert!(bridge.last_switched.is_none());
        bridge.spectating_hero_id = Some(14);
        let sent = bridge.pending_switch.unwrap().2;
        bridge.last_heartbeat = sent.checked_sub(std::time::Duration::from_secs(1));
        bridge.confirm_switch(&director, Instant::now());
        assert!(
            bridge.last_switched.is_none(),
            "prior telemetry must not confirm a new request"
        );
        bridge.last_heartbeat = Some(Instant::now());
        bridge.confirm_switch(&director, Instant::now());
        assert_eq!(bridge.last_switched.map(|(slot, _)| slot), Some(0));
        assert!(bridge.pending_switch.is_none());
    }

    #[test]
    fn is_spectating_prefers_exact_hero_id_and_avoids_substring_false_positives() {
        let (tx, _) = broadcast::channel(8);
        let (_, events) = mpsc::channel();
        let mut bridge = DeadlockBridge::new(tx, events);
        bridge.connected = true;
        bridge.is_spectator = true;

        let p_max = test_player(1, 2, 101, 14, "max");
        let p_maximus = test_player(7, 3, 102, 6, "Maximus");

        // Substring player name must NOT match another player when hero_id or exact match applies.
        bridge.spectating_name = Some("Maximus".to_owned());
        assert!(!bridge.is_spectating(&p_max, "Paradox"));
        assert!(bridge.is_spectating(&p_maximus, "Abrams"));

        // Exact hero_id wins even if player name differs or localized HeroName is missing.
        bridge.spectating_hero_id = Some(14);
        bridge.spectating_name = Some("DifferentDisplayName".to_owned());
        assert!(bridge.is_spectating(&p_max, "Paradox"));
        assert!(!bridge.is_spectating(&p_maximus, "Abrams"));
    }

    #[test]
    fn take_clock_expires_when_heartbeats_repeat_the_same_second() {
        use std::time::Duration;

        let (tx, _) = broadcast::channel(8);
        let (_, events) = mpsc::channel();
        let mut bridge = DeadlockBridge::new(tx, events);
        let start = Instant::now();
        bridge.active_match = Some(1);
        bridge.last_heartbeat = Some(start);
        bridge.record_client_clock(Some(100.0), start);

        let still_fresh = start + Duration::from_millis(1250);
        assert_eq!(
            bridge.take_client_match_time(Some(1), still_fresh),
            Some(101.0)
        );
        let stalled = start + Duration::from_secs(3);
        bridge.last_heartbeat = Some(stalled);
        bridge.record_client_clock(Some(100.0), stalled);
        assert_eq!(
            bridge.client_match_time(Some(1), stalled),
            Some(101.0),
            "presentation still holds"
        );
        assert_eq!(
            bridge.take_client_match_time(Some(1), stalled),
            None,
            "heartbeat alone cannot keep a take alive"
        );

        let resumed = stalled + Duration::from_millis(250);
        bridge.last_heartbeat = Some(resumed);
        bridge.record_client_clock(Some(101.0), resumed);
        assert_eq!(bridge.take_client_match_time(Some(1), resumed), Some(101.0));
        assert_eq!(bridge.take_client_match_time(Some(2), resumed), None);
    }

    #[test]
    fn only_a_fresh_single_client_can_confirm_a_new_feed_epoch() {
        use std::time::Duration;
        let mut app = App::new();
        let mut d = Director::new(Default::default(), Vec::new(), None);
        d.timeline.reset(Source::Live);
        d.active_match = Some(7);
        let origin = Instant::now();
        d.opened_at = Some(origin);
        let (tx, mut commands) = broadcast::channel(8);
        let (feed, rx) = mpsc::channel();
        app.insert_resource(d)
            .insert_resource(DeadlockBridge::new(tx, rx))
            .add_systems(Update, poll_bridge);
        let packet = |at| BridgeEvent::Sync {
            received: at,
            match_secs: Some(100.),
            spectating: None,
            spectating_hero: None,
            spectating_hero_id: Some(10),
            is_spectator: true,
            is_freecam: false,
            topbar_team2: Vec::new(),
            topbar_team3: Vec::new(),
        };
        let observed = |app: &App| {
            let b = app.world().resource::<DeadlockBridge>();
            b.has_single_source(app.world().resource::<Director>())
                && b.take_client_match_time(Some(7), Instant::now()).is_some()
        };
        feed.send(BridgeEvent::ClientCount(1)).unwrap();
        feed.send(packet(origin - Duration::from_millis(1)))
            .unwrap();
        app.update();
        assert!(!observed(&app));
        feed.send(packet(origin)).unwrap();
        app.update();
        assert!(observed(&app));
        feed.send(BridgeEvent::ClientCount(2)).unwrap();
        feed.send(packet(Instant::now())).unwrap();
        feed.send(BridgeEvent::ClientCount(1)).unwrap();
        app.update();
        assert!(!observed(&app));
        feed.send(packet(Instant::now())).unwrap();
        app.update();
        assert!(observed(&app));
        let epoch = Instant::now();
        app.world_mut().resource_mut::<Director>().opened_at = Some(epoch);
        feed.send(packet(epoch - Duration::from_millis(1))).unwrap();
        app.update();
        assert!(!observed(&app), "same match on a reopened relay");
        feed.send(packet(Instant::now())).unwrap();
        app.update();
        assert!(observed(&app));
        assert!(
            commands.try_recv().is_err(),
            "an observation cannot issue a command"
        );
    }

    #[test]
    fn identical_names_and_heroes_cannot_carry_an_old_manual_check_into_a_new_feed() {
        let mut app=App::new();
        let mut d=Director::new(Default::default(),Vec::new(),None);
        d.timeline.reset(Source::Live);
        d.active_match=Some(100);
        d.opened_at=Some(Instant::now());
        d.timeline.shown[0]=Some(test_player(1,11,245,14,"Alpha"));
        d.timeline.shown[1]=Some(test_player(2,12,246,6,"Beta"));
        let (commands, mut rx)=broadcast::channel(8);
        let (tx,feed)=mpsc::channel();
        app.insert_resource(d)
            .insert_resource(DeadlockBridge::new(commands,feed))
            .add_systems(Update,poll_bridge);
        let sync=|id,name:Option<&str>,seconds,is_spectator|BridgeEvent::Sync{
            received:Instant::now(), match_secs:Some(seconds), spectating:name.map(str::to_string),
            spectating_hero:None,spectating_hero_id:Some(id),is_spectator,is_freecam:false,
            topbar_team2:Vec::new(),topbar_team3:Vec::new()
        };
        let key=|a:&App| a.world().resource::<DeadlockBridge>().camera_epoch(a.world().resource::<Director>());
        tx.send(BridgeEvent::ClientCount(1)).unwrap();
        tx.send(sync(14,Some("Alpha"),120.,true)).unwrap();
        app.update();
        let first=key(&app).unwrap();
        tx.send(sync(14,Some("Alpha"),120.,true)).unwrap();
        app.update();
        assert_eq!(key(&app),Some(first),"a heartbeat is not a cut");
        tx.send(sync(6,Some("Beta"),120.,true)).unwrap();
        tx.send(sync(14,Some("Alpha"),120.,true)).unwrap();
        app.update();
        let same=key(&app).unwrap();
        assert_eq!(first.source,same.source);
        assert_ne!(first,same,"manual move and back inside one UI frame");
        tx.send(sync(6,Some("Alpha"),120.,true)).unwrap();
        app.update();
        assert!(key(&app).is_none(),"two labels point at different players");
        tx.send(sync(6,None,120.,true)).unwrap();
        app.update();
        let manual=key(&app).unwrap();
        assert_eq!(manual.source,same.source);
        assert_eq!(manual.slot,1);
        tx.send(BridgeEvent::ClientCount(2)).unwrap();
        tx.send(BridgeEvent::ClientCount(1)).unwrap();
        tx.send(sync(6,None,120.,true)).unwrap();
        app.update();
        let rejoined=key(&app).unwrap();
        assert_ne!(rejoined.source,manual.source);
        app.world_mut().resource_mut::<DeadlockBridge>().pending_switch =
            Some((1,6,Instant::now()));
        tx.send(sync(6,None,120.,false)).unwrap();
        tx.send(sync(6,None,120.,true)).unwrap();
        app.update();
        let spec=key(&app).unwrap();
        assert_ne!(spec.source,rejoined.source);
        assert!(app.world().resource::<DeadlockBridge>().last_switched.is_none(),
            "a switch requested in a previous spectator session cannot be confirmed");
        tx.send(sync(6,None,30.,true)).unwrap();
        app.update();
        let rewound=key(&app).unwrap();
        assert_ne!(rewound.source,spec.source);
        tx.send(sync(6,None,120.,true)).unwrap();
        app.update();
        let jumped=key(&app).unwrap();
        assert_ne!(jumped.source,rewound.source);
        {
            let mut d=app.world_mut().resource_mut::<Director>();
            d.active_match=Some(101);
            d.opened_at=Some(Instant::now());
        }
        assert!(key(&app).is_none());
        tx.send(sync(6,None,120.,true)).unwrap();
        app.update();
        let next=key(&app).unwrap();
        assert_ne!(next.source,jumped.source);
        assert_eq!((next.hero,next.slot),(manual.hero,manual.slot));
        assert_eq!(next.source.selected_match,101);
        app.world_mut().resource_mut::<Director>().timeline.shown[2]=Some(test_player(3,13,247,6,"Beta"));
        assert!(key(&app).is_none(),"even an identical new hero ID must map to exactly one camera");
        assert!(rx.try_recv().is_err(),"no outbound command during observation");
    }

    #[test]
    fn inbound_sync_parses_hero_id_and_clock_from_ws_payload() {
        let (tx, rx) = mpsc::channel();
        let json = br#"{"type":"sync","clock_text":"17:00","spectating":"Mllxz","spectating_hero":null,"spectating_hero_id":17,"is_spectator":true,"topbar_team2":[{"id":15,"name":"A","hero":"Bebop"},{"id":0,"name":"B","hero":"Yamato"}],"topbar_team3":[2,10,17]}"#;
        handle_ws_text(json, &tx);
        match rx.try_recv().expect("sync event") {
            BridgeEvent::Sync {
                received,
                match_secs,
                spectating,
                spectating_hero,
                spectating_hero_id,
                is_spectator,
                is_freecam,
                topbar_team2,
                topbar_team3,
            } => {
                assert!(received <= Instant::now());
                assert_eq!(match_secs, Some(1020.0));
                assert_eq!(spectating.as_deref(), Some("Mllxz"));
                assert_eq!(spectating_hero, None);
                assert_eq!(spectating_hero_id, Some(17));
                assert!(is_spectator);
                assert!(!is_freecam);
                assert_eq!(
                    topbar_team2,
                    vec![
                        TopBarEntry { id: 15, name: "A".into(), hero: "Bebop".into() },
                        TopBarEntry { id: 0, name: "B".into(), hero: "Yamato".into() },
                    ]
                );
                assert_eq!(
                    topbar_team3,
                    vec![
                        TopBarEntry { id: 2, name: String::new(), hero: String::new() },
                        TopBarEntry { id: 10, name: String::new(), hero: String::new() },
                        TopBarEntry { id: 17, name: String::new(), hero: String::new() },
                    ]
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn freecam_clears_spectating_target_and_blocks_is_spectating() {
        let mut app = App::new();
        let mut d = Director::new(std::path::PathBuf::new(), Vec::new(), None);
        d.active_match = Some(100);
        d.opened_at = Some(Instant::now());
        d.timeline.shown[0] = Some(test_player(1, 11, 245, 14, "Alpha"));
        let (commands, _rx) = broadcast::channel(8);
        let (tx, feed) = mpsc::channel();
        app.insert_resource(d)
            .insert_resource(DeadlockBridge::new(commands, feed))
            .add_systems(Update, poll_bridge);

        tx.send(BridgeEvent::ClientCount(1)).unwrap();
        tx.send(BridgeEvent::Sync {
            received: Instant::now(),
            match_secs: Some(120.0),
            spectating: Some("Alpha".into()),
            spectating_hero: None,
            spectating_hero_id: Some(14),
            is_spectator: true,
            is_freecam: false,
            topbar_team2: Vec::new(),
            topbar_team3: Vec::new(),
        })
        .unwrap();
        app.update();
        {
            let b = app.world().resource::<DeadlockBridge>();
            let d = app.world().resource::<Director>();
            assert_eq!(b.unique_target(d), Some(0));
            assert!(!b.is_freecam);
        }

        // Entering freecam: even if a stale name/hero_id arrives, bridge must clear POV.
        tx.send(BridgeEvent::Sync {
            received: Instant::now(),
            match_secs: Some(121.0),
            spectating: Some("Alpha".into()),
            spectating_hero: None,
            spectating_hero_id: Some(14),
            is_spectator: true,
            is_freecam: true,
            topbar_team2: Vec::new(),
            topbar_team3: Vec::new(),
        })
        .unwrap();
        app.update();
        {
            let b = app.world().resource::<DeadlockBridge>();
            let d = app.world().resource::<Director>();
            assert!(b.is_freecam);
            assert_eq!(b.unique_target(d), None);
            assert!(b.camera_epoch(d).is_none());
            assert!(b.spectating_name.is_none());
            assert!(b.spectating_hero_id.is_none());
        }
    }

    #[test]
    fn read_ws_frame_decodes_masked_fragment_sequence() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async {
            let mask = [0x12u8, 0x34, 0x56, 0x78];
            let part1 = b"{\"type\":\"";
            let part2 = b"pong\"}";
            let mut raw = Vec::new();
            // Frame 1: fin=0, opcode=0x1, masked
            raw.push(0x01);
            raw.push(0x80 | part1.len() as u8);
            raw.extend_from_slice(&mask);
            for (i, &b) in part1.iter().enumerate() {
                raw.push(b ^ mask[i % 4]);
            }
            // Frame 2: fin=1, opcode=0x0, masked
            raw.push(0x80);
            raw.push(0x80 | part2.len() as u8);
            raw.extend_from_slice(&mask);
            for (i, &b) in part2.iter().enumerate() {
                raw.push(b ^ mask[i % 4]);
            }
            let mut cursor = std::io::Cursor::new(raw);
            let (fin1, op1, p1) = read_ws_frame(&mut cursor).await.expect("frame 1");
            let (fin2, op2, p2) = read_ws_frame(&mut cursor).await.expect("frame 2");
            assert!(!fin1 && op1 == 0x1);
            assert!(fin2 && op2 == 0x0);
            let mut joined = p1;
            joined.extend_from_slice(&p2);
            assert_eq!(joined, br#"{"type":"pong"}"#);
        });
    }
}
