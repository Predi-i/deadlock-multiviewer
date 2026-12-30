//! Calibrated Event/Story Interest Radar (19–25 s SourceTV lookahead).
//!
//! Replaces legacy `alerts.rs` + 5 competing DLNS modes with ONE clean,
//! monotonic, zero-cliff story engine validated across 18 real DLNS matches
//! (Dev 6 + Blind Held-Out 12):
//! - Clusters connected PvP + objective episodes across the full causal lookahead.
//! - Computes interpretable `InterestScore` (uncapped HP% damage, kills, fight size,
//!   duration + live Source2 Frame hooks for MidBoss, Urn, Ultimates, Low-HP duels, Parries).
//! - Suppresses active-fight interruptions cleanly while catching rare idle 1v1s & ganks.
//! - Selects the best surviving camera using 3D BVH frustum visibility (`geometry.rs`),
//!   handling death-bin off-by-one (`kill_vis_bin`) and avoiding the diagonal self-visibility trap.
//! - Runs a calm 2-phase lifecycle (`Upcoming -> Now`, locked camera in `Now`, no 2s guillotine)
//!   mapped seamlessly to the Dark Cockpit Spotlight UI (`HeadsUp -> Prime -> Active`).

use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::{STEP, live::Observation},
};
use bevy::prelude::*;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_WIN_BINS: usize = 128;

/// Compact 1-word broadcast micro-tag shown ONLY on the active cue tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum CueKind {
    Boss,
    Patron,
    Urn,
    #[serde(rename = "1v1")]
    Solo1v1,
    Gank,
    Team,
    Kill,
    Ult,
    Fight,
}

impl CueKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Boss => "BOSS",
            Self::Patron => "PATRON",
            Self::Urn => "URN",
            Self::Solo1v1 => "1v1",
            Self::Gank => "GANK",
            Self::Team => "TEAM",
            Self::Kill => "KILL",
            Self::Ult => "ULT",
            Self::Fight => "FIGHT",
        }
    }

    pub(crate) fn prime_label(self) -> &'static str {
        match self {
            Self::Boss => "BOSS · SPACE",
            Self::Patron => "PATRON · SPACE",
            Self::Urn => "URN · SPACE",
            Self::Solo1v1 => "1v1 · SPACE",
            Self::Gank => "GANK · SPACE",
            Self::Team => "TEAM · SPACE",
            Self::Kill => "KILL · SPACE",
            Self::Ult => "ULT · SPACE",
            Self::Fight => "FIGHT · SPACE",
        }
    }
}

/// Calm spatial lifecycle rendered by Dark Cockpit Spotlight (zero stressful countdown digits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CuePhase {
    /// Upcoming anticipation (0% -> 65% bar, 16% scrim).
    HeadsUp,
    /// Now — ideal cut window before fight peak/anchor (65% -> 100% bar, 34% scrim, one-shot bloom).
    Prime,
    /// Now — fight underway, still worth catching (100% bar, locked camera until resolve/end).
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Cue {
    /// Monotonic identifier unique to each cue lifecycle (`Upcoming -> Prime -> Active`).
    pub id: u64,
    pub slot: usize,
    pub kind: CueKind,
    pub phase: CuePhase,
    /// Normalized spatial clock fill in `0.0..=1.0`.
    pub progress: f32,
    /// Seconds until fight anchor (`<= 0` when active).
    pub eta_secs: f32,
    /// Bitmask of core involved player slots (used for instant auto-resolve).
    pub participants: u16,
    pub score: f32,
}

/// Calibrated constants validated on Dev(6) + Blind Held-Out(12) DLNS matches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RadarParams {
    pub lead_bins: usize,
    pub past_ctx_bins: usize,
    pub episode_gap_bins: usize,
    pub afterglow_bins: usize,

    // Worthiness floors (observer idle)
    pub min_nokill_dmg: f32,
    pub min_nokill_hit_bins: u32,
    pub min_nokill_score: f32,
    pub min_kill_score: f32,

    // Current camera busy & major escalation thresholds
    pub cur_busy_recent_dmg: f32,
    pub cur_busy_win_dmg: f32,
    pub escalation_margin: f32,
    pub escalation_min_score: f32,
    pub escalation_max_cur_dmg: f32,

    // 2-phase calm lifecycle timing (in 4 Hz bins; 4 bins = 1.0 s)
    pub upcoming_lead_max: usize,
    pub now_lead_bins: usize,
    pub min_upcoming_bins: usize,
    pub min_cold_kill_lead: usize,
    pub min_cold_nokill_rem: usize,
    pub confirm_ticks: u8,
    pub max_now_bins: usize,
    pub cooldown_bins: usize,
    pub kill_cooldown_bins: usize,

    // Target-switch hysteresis during Upcoming & anti-ping-pong stability
    pub switch_ratio: f32,
    pub switch_bonus: f32,
    /// Minimum dwell after an observer camera switch before firing a non-emergency cue (bins).
    pub post_switch_dwell_bins: usize,
    /// Shorter dwell if the camera the observer landed on is completely idle (bins).
    pub post_switch_idle_dwell_bins: usize,
    /// Window after leaving a fight during which bouncing back to that same fight is gated (bins).
    pub bounce_guard_bins: usize,
}

impl Default for RadarParams {
    fn default() -> Self {
        Self {
            lead_bins: 88, // uses up to 22s seamlessly (flat plateau 16s..24s)
            past_ctx_bins: 12,
            episode_gap_bins: 16, // 4.0s: bridges reload/cover pauses without merging unrelated lane pokes
            afterglow_bins: 6,

            min_nokill_dmg: 1.15,
            min_nokill_hit_bins: 5,
            min_nokill_score: 38.0,
            min_kill_score: 50.0,

            cur_busy_recent_dmg: 0.20,
            cur_busy_win_dmg: 0.42,
            escalation_margin: 65.0,
            escalation_min_score: 110.0,
            escalation_max_cur_dmg: 0.35,

            upcoming_lead_max: 52,
            now_lead_bins: 12,
            min_upcoming_bins: 12,
            min_cold_kill_lead: 6,
            min_cold_nokill_rem: 12,
            confirm_ticks: 2,
            max_now_bins: 64,
            cooldown_bins: 36,
            kill_cooldown_bins: 12, // 3.0s idle kill cooldown (dwell + bounce guard protect active fights)

            switch_ratio: 1.40,
            switch_bonus: 25.0,
            post_switch_dwell_bins: 24,      // 6.0s calm dwell after switching into an active fight
            post_switch_idle_dwell_bins: 0,  // 0s when observer is scanning idle cams looking for action
            bounce_guard_bins: 60,           // 15.0s anti-ping-pong guard against bouncing back to left fight
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnginePhase {
    Upcoming,
    Now,
}

#[derive(Clone, Copy, Debug)]
struct ActiveCue {
    id: u64,
    phase: EnginePhase,
    cam: usize,
    kind: CueKind,
    core_mask: u16,
    score: f32,
    started_tick: i32,
    now_started_tick: Option<i32>,
    now_anchor_tick: i32,
    end_tick: i32,
    /// Monotonic progress watermark so the spotlight bar never jumps backwards.
    max_progress: f32,
    /// Last seen kill count / objective flag for continuity.
    has_kill: bool,
    /// Consecutive invalid ticks during `Upcoming` before cancelling (prevents lull flickering).
    upcoming_miss_ticks: u8,
    /// Consecutive soft-drop ticks during `Now` before finishing (prevents 1-bin fight lull flapping).
    now_miss_ticks: u8,
}

#[derive(Clone, Copy, Debug)]
struct PendingConfirm {
    core_mask: u16,
    ticks: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RadarMode {
    /// Default: allows major multi-kill / 5v5 / MidBoss escalation over light poke (8.8% interrupt).
    #[default]
    Balanced,
    /// Strict 0.0% active-fight interruption mode: never interrupts any active fight on observer camera.
    Calm,
}

impl RadarMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Radar: Balanced",
            Self::Calm => "Radar: Calm 0%",
        }
    }
}

#[derive(Resource)]
pub(crate) struct RadarState {
    pub muted: bool,
    pub mode: RadarMode,
    pub primary: Option<Cue>,
    pub secondary: Option<usize>,
    pub lead_secs: Option<f32>,
    pub params: RadarParams,
    dismissed_until: [Option<Instant>; SLOT_COUNT],
    active: Option<ActiveCue>,
    pending: Option<PendingConfirm>,
    next_cue_id: u64,
    cooldown_since_tick: Option<i32>,
    last_finished_mask: u16,
    last_finished_tick: Option<i32>,
    last_eval_tick: Option<i32>,
    /// Observer POV tracking for post-switch dwell grace and anti-ping-pong bounce protection.
    last_pov: Option<usize>,
    last_pov_switch_tick: Option<i32>,
    last_accepted_cue_tick: Option<i32>,
    recent_left_mask: u16,
    recent_left_since_tick: Option<i32>,
}

impl Default for RadarState {
    fn default() -> Self {
        Self {
            muted: false,
            mode: RadarMode::Balanced,
            primary: None,
            secondary: None,
            lead_secs: None,
            params: RadarParams::default(),
            dismissed_until: [None; SLOT_COUNT],
            active: None,
            pending: None,
            next_cue_id: 0,
            cooldown_since_tick: None,
            last_finished_mask: 0,
            last_finished_tick: None,
            last_eval_tick: None,
            last_pov: None,
            last_pov_switch_tick: None,
            last_accepted_cue_tick: None,
            recent_left_mask: 0,
            recent_left_since_tick: None,
        }
    }
}

impl RadarState {
    pub(crate) fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            RadarMode::Balanced => RadarMode::Calm,
            RadarMode::Calm => RadarMode::Balanced,
        };
        self.params.escalation_max_cur_dmg = match self.mode {
            RadarMode::Balanced => 0.35,
            RadarMode::Calm => 0.22,
        };
    }

    pub(crate) fn clear(&mut self) {
        self.primary = None;
        self.secondary = None;
        self.lead_secs = None;
        self.dismissed_until = [None; SLOT_COUNT];
        self.active = None;
        self.pending = None;
        self.cooldown_since_tick = None;
        self.last_finished_mask = 0;
        self.last_finished_tick = None;
        self.last_eval_tick = None;
        self.last_pov = None;
        self.last_pov_switch_tick = None;
        self.last_accepted_cue_tick = None;
        self.recent_left_mask = 0;
        self.recent_left_since_tick = None;
    }

    fn alloc_cue_id(&mut self) -> u64 {
        self.next_cue_id = self.next_cue_id.wrapping_add(1).max(1);
        self.next_cue_id
    }

    pub(crate) fn dismiss_active(&mut self, now: Instant) {
        if let Some(cue) = self.primary.take() {
            crate::session_log::info(
                "RADAR",
                &format!("DISMISSED id={} slot={} kind={}", cue.id, cue.slot + 1, cue.kind.label()),
            );
            self.dismissed_until[cue.slot] = Some(now + Duration::from_secs(15));
            self.active = None;
            self.pending = None;
        }
    }

    pub(crate) fn dismiss_slot(&mut self, slot: usize, now: Instant) {
        if slot < SLOT_COUNT {
            self.dismissed_until[slot] = Some(now + Duration::from_secs(15));
            if let Some(cue) = self.primary.filter(|c| c.slot == slot) {
                crate::session_log::info(
                    "RADAR",
                    &format!("DISMISSED_SLOT id={} slot={} kind={}", cue.id, slot + 1, cue.kind.label()),
                );
                self.primary = None;
                self.active = None;
                self.pending = None;
            }
            if self.secondary == Some(slot) {
                self.secondary = None;
            }
        }
    }

    fn is_dismissed(&self, slot: usize, now: Instant) -> bool {
        self.dismissed_until
            .get(slot)
            .and_then(|t| *t)
            .is_some_and(|until| now < until)
    }

    fn finish_active(&mut self, cur_tick: i32, reason: &str) {
        if let Some(act) = self.active.take() {
            crate::session_log::info(
                "RADAR",
                &format!(
                    "FINISHED id={} slot={} kind={} phase={:?} score={:.0} reason={reason}",
                    act.id,
                    act.cam + 1,
                    act.kind.label(),
                    act.phase,
                    act.score
                ),
            );
            if act.phase == EnginePhase::Now {
                self.cooldown_since_tick = Some(cur_tick);
                self.last_finished_mask = act.core_mask;
                self.last_finished_tick = Some(cur_tick);
            }
        }
        self.primary = None;
        self.pending = None;
    }

    fn accept_active(&mut self, cur_tick: i32) {
        if let Some(act) = self.active.take() {
            crate::session_log::info(
                "RADAR",
                &format!(
                    "ACCEPTED id={} slot={} kind={} phase={:?} score={:.0}",
                    act.id,
                    act.cam + 1,
                    act.kind.label(),
                    act.phase,
                    act.score
                ),
            );
            self.last_finished_mask = act.core_mask;
            self.last_finished_tick = Some(cur_tick);
        }
        self.primary = None;
        self.pending = None;
        // Always start cooldown + dedicated accepted-cue dwell so accepting a Prime/HeadsUp cue
        // lets the observer actually watch the upcoming fight without being yanked away.
        self.cooldown_since_tick = Some(cur_tick);
        self.last_accepted_cue_tick = Some(cur_tick);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpisodeClass {
    Solo1v1,
    Skirmish,
    Teamfight,
    Objective,
}

#[derive(Clone, Copy, Debug)]
struct EpKill {
    /// Absolute index into `bins` where the kill was recorded.
    bin: usize,
    /// Last alive bin strictly before death (used for BVH visibility).
    vis_bin: usize,
    killer: Option<usize>,
    victim: usize,
}

#[derive(Clone)]
struct Episode {
    w_start: usize,
    first_bin: usize,
    last_bin: usize,
    onset_bin: usize,
    peak_bin: usize,
    end_bin: usize,
    participants_mask: u16,
    core_mask: u16,
    player_dmg: [f32; SLOT_COUNT],
    player_last_bin: [Option<usize>; SLOT_COUNT],
    bin_dmg: [f32; MAX_WIN_BINS],
    bin_actors: [u16; MAX_WIN_BINS],
    kills: Vec<EpKill>,
    total_dmg: f32,
    /// Max rolling 1.5 s (6-bin) HP% damage burst in this episode.
    peak_burst_dmg: f32,
    hit_bins: u32,
    // Live Source2 Frame hooks
    midboss_pit_both_teams: bool,
    midboss_min_hp_pct: u8,
    midboss_dmg: i32,
    midboss_slots: u16,
    rejuv_active: bool,
    rejuv_slots: u16,
    patron_under_attack: bool,
    patron_slots: u16,
    patron_contested_bins: u32,
    patron_contested_slots: u16,
    walker_contested_bins: u32,
    walker_falling: bool,
    urn_contested: bool,
    urn_bins: u32,
    ult_players_mask: u16,
    ult_casts: u32,
    low_hp_duel_bins: u32,
    low_hp_turnaround: bool,
    turnaround_killer_mask: u16,
    max_killer_streak: u32,
    streak_killer_mask: u16,
    /// Confirmed hero-vs-hero parry events: `(bin, defender_slot, victim_slot_opt)`.
    parry_events: Vec<(usize, usize, Option<usize>)>,
    parry_count: u32,
    // Derived classification & score
    class: EpisodeClass,
    kind: CueKind,
    score: f32,
}

impl Episode {
    fn new(w_start: usize, bin: usize) -> Self {
        Self {
            w_start,
            first_bin: bin,
            last_bin: bin,
            onset_bin: bin,
            peak_bin: bin,
            end_bin: bin,
            participants_mask: 0,
            core_mask: 0,
            player_dmg: [0.0; SLOT_COUNT],
            player_last_bin: [None; SLOT_COUNT],
            bin_dmg: [0.0; MAX_WIN_BINS],
            bin_actors: [0; MAX_WIN_BINS],
            kills: Vec::new(),
            total_dmg: 0.0,
            peak_burst_dmg: 0.0,
            hit_bins: 0,
            midboss_pit_both_teams: false,
            midboss_min_hp_pct: u8::MAX,
            midboss_dmg: 0,
            midboss_slots: 0,
            rejuv_active: false,
            rejuv_slots: 0,
            patron_under_attack: false,
            patron_slots: 0,
            patron_contested_bins: 0,
            patron_contested_slots: 0,
            walker_contested_bins: 0,
            walker_falling: false,
            urn_contested: false,
            urn_bins: 0,
            ult_players_mask: 0,
            ult_casts: 0,
            low_hp_duel_bins: 0,
            low_hp_turnaround: false,
            turnaround_killer_mask: 0,
            max_killer_streak: 0,
            streak_killer_mask: 0,
            parry_events: Vec::new(),
            parry_count: 0,
            class: EpisodeClass::Solo1v1,
            kind: CueKind::Fight,
            score: 0.0,
        }
    }

    fn merge_from(&mut self, other: Episode) {
        self.first_bin = self.first_bin.min(other.first_bin);
        self.last_bin = self.last_bin.max(other.last_bin);
        self.participants_mask |= other.participants_mask;
        self.core_mask |= other.core_mask;
        for s in 0..SLOT_COUNT {
            self.player_dmg[s] += other.player_dmg[s];
            self.player_last_bin[s] = match (self.player_last_bin[s], other.player_last_bin[s]) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        for i in 0..MAX_WIN_BINS {
            self.bin_dmg[i] += other.bin_dmg[i];
            self.bin_actors[i] |= other.bin_actors[i];
        }
        self.kills.extend(other.kills);
        self.total_dmg += other.total_dmg;
        self.peak_burst_dmg = self.peak_burst_dmg.max(other.peak_burst_dmg);
        self.midboss_pit_both_teams |= other.midboss_pit_both_teams;
        self.midboss_min_hp_pct = self.midboss_min_hp_pct.min(other.midboss_min_hp_pct);
        self.midboss_dmg += other.midboss_dmg;
        self.midboss_slots |= other.midboss_slots;
        self.rejuv_active |= other.rejuv_active;
        self.rejuv_slots |= other.rejuv_slots;
        self.patron_under_attack |= other.patron_under_attack;
        self.patron_slots |= other.patron_slots;
        self.patron_contested_bins += other.patron_contested_bins;
        self.patron_contested_slots |= other.patron_contested_slots;
        self.walker_contested_bins += other.walker_contested_bins;
        self.walker_falling |= other.walker_falling;
        self.urn_contested |= other.urn_contested;
        self.urn_bins += other.urn_bins;
        self.ult_players_mask |= other.ult_players_mask;
        self.ult_casts = self.ult_players_mask.count_ones();
        self.low_hp_duel_bins += other.low_hp_duel_bins;
        self.low_hp_turnaround |= other.low_hp_turnaround;
        self.turnaround_killer_mask |= other.turnaround_killer_mask;
        self.parry_events.extend(other.parry_events);
        self.parry_count += other.parry_count;
    }

    /// True ONLY for a real MidBoss highlight:
    /// 1) Rejuvenator crystal dropping / active in pit,
    /// 2) Both teams actively contesting the pit (PvP or serious boss damage),
    /// 3) Dedicated boss burn/finish (>=4500 dmg AND <=55% HP with >=2 players, or <=35% solo).
    /// Stray pokes at 95%+ HP NEVER trigger BOSS.
    fn is_boss_worthy(&self) -> bool {
        if self.rejuv_active && self.rejuv_slots != 0 {
            return true;
        }
        let real_contest = self.midboss_pit_both_teams
            && (self.total_dmg >= 0.45
                || !self.kills.is_empty()
                || (self.midboss_dmg >= 2500 && self.midboss_min_hp_pct <= 82));
        if real_contest {
            return true;
        }
        let pit_cnt = self.midboss_slots.count_ones();
        self.midboss_dmg >= 4500
            && ((self.midboss_min_hp_pct <= 55 && pit_cnt >= 2)
                || (self.midboss_min_hp_pct <= 35 && pit_cnt >= 1))
    }

    fn boss_camera_slots(&self) -> u16 {
        self.rejuv_slots | self.midboss_slots
    }

    fn is_patron_worthy(&self) -> bool {
        self.patron_under_attack && self.patron_slots != 0
    }

    fn next_future_kill(&self, cur_idx: usize) -> Option<EpKill> {
        self.kills
            .iter()
            .copied()
            .filter(|k| k.bin >= cur_idx)
            .min_by_key(|k| k.bin)
    }

    fn future_kill_count(&self, cur_idx: usize) -> usize {
        self.kills.iter().filter(|k| k.bin >= cur_idx).count()
    }

    fn is_emergency_objective(&self) -> bool {
        (self.rejuv_active && self.rejuv_slots != 0)
            || self.is_boss_worthy()
            || self.is_patron_worthy()
    }

    fn anchors(&self, cur_idx: usize) -> (usize, usize) {
        if let Some(nk) = self.next_future_kill(cur_idx) {
            let up_anc = self.onset_bin.min(nk.bin);
            let now_anc = self.onset_bin.max(nk.bin.saturating_sub(16));
            (up_anc, now_anc)
        } else {
            let up_anc = self.onset_bin;
            let now_anc = self.onset_bin.max(self.peak_bin.saturating_sub(12));
            (up_anc, now_anc)
        }
    }

    fn is_worthy(&self, bins: &VecDeque<Observation>, cur_idx: usize, p: &RadarParams) -> bool {
        if self.end_bin < cur_idx + 2 {
            return false;
        }
        if self.is_boss_worthy() || self.is_patron_worthy() {
            return true;
        }
        if self.future_kill_count(cur_idx) > 0 {
            return self.score >= p.min_kill_score;
        }
        if self.urn_contested && self.total_dmg >= 0.35 {
            return true;
        }
        let rem_dmg = self.remaining_dmg(cur_idx);
        // Confirmed hero-vs-hero parry punish (even if the stunned victim barely escapes alive!).
        if self.parry_count >= 1
            && (self.total_dmg >= 0.55 || self.low_hp_duel_bins >= 2)
            && rem_dmg >= 0.25
            && self.score >= p.min_nokill_score
        {
            return true;
        }
        // Contested Walker or Phase-1 Patron/Shrine fight (both teams present + real PvP).
        if (self.walker_contested_bins >= 2 || self.patron_contested_bins >= 2)
            && self.total_dmg >= 0.60
            && rem_dmg >= 0.35
            && self.score >= p.min_nokill_score
        {
            return true;
        }
        // Ultimates: 2+ distinct heroes ulting = real ult exchange;
        // 1 hero ulting requires serious damage, burst, or low-HP pressure (never triggers on stray/farm ult).
        let ult_worthy = if self.ult_casts >= 2 {
            self.total_dmg >= 0.60 && rem_dmg >= 0.35
        } else if self.ult_casts == 1 {
            (self.total_dmg >= 0.90 || self.low_hp_duel_bins >= 3 || self.peak_burst_dmg >= 0.65)
                && rem_dmg >= 0.45
        } else {
            false
        };
        if ult_worthy && self.score >= p.min_nokill_score {
            return true;
        }
        // Clutch low-HP 1v1 survival duel (someone dropped <25% HP for >=1s and barely lived).
        if self.class == EpisodeClass::Solo1v1
            && self.low_hp_duel_bins >= 4
            && self.total_dmg >= 0.85
            && rem_dmg >= 0.45
            && self.hit_bins >= 4
            && self.score >= p.min_nokill_score
        {
            return true;
        }
        // During early laning (< 8:00), suppress routine no-kill lane poke unless someone
        // actually drops into a real low-HP duel or total trade is massive (>=1.65 HP).
        let early_lane = bins
            .get(cur_idx)
            .and_then(|o| o.clock)
            .is_some_and(|c| c < 480.0);
        // Sharp 1.5s burst ambush (e.g. >=85% HP deleted in 1.5s) even with fewer hit bins.
        let burst_floor = if early_lane && self.low_hp_duel_bins < 3 {
            1.05
        } else {
            0.85
        };
        if self.peak_burst_dmg >= burst_floor
            && self.hit_bins >= 3
            && rem_dmg >= 0.55
            && self.score >= p.min_nokill_score
        {
            return true;
        }
        let dmg_floor = if early_lane && self.low_hp_duel_bins < 3 {
            1.65
        } else {
            p.min_nokill_dmg
        };
        self.total_dmg >= dmg_floor
            && self.hit_bins >= p.min_nokill_hit_bins
            && self.score >= p.min_nokill_score
            && rem_dmg >= 0.45
    }

    fn remaining_dmg(&self, cur_idx: usize) -> f32 {
        let from = cur_idx.max(self.w_start);
        let to = self.end_bin.min(self.w_start + MAX_WIN_BINS - 1);
        if from > to {
            return 0.0;
        }
        let mut sum = 0.0f32;
        for b in from..=to {
            sum += self.bin_dmg[b - self.w_start];
        }
        sum
    }

    fn urgent_peak(&self, cur_idx: usize) -> usize {
        self.next_future_kill(cur_idx)
            .map_or(self.peak_bin, |k| k.bin)
    }
}

/// Core Bevy Update system. Runs every frame after `poll_bridge`.
pub(crate) fn update_radar(
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    mut radar: ResMut<RadarState>,
) {
    let now = Instant::now();
    if radar.muted
        || director.timeline.source != Source::Live
        || (director.active_match.is_none() && director.demo_stream.is_none())
    {
        radar.primary = None;
        radar.secondary = None;
        radar.active = None;
        radar.pending = None;
        radar.lead_secs = director.lead_secs;
        return;
    }

    let cursor_tick = director.timeline.clock.floor() as i32;
    let lead = director
        .observations
        .lead_secs(cursor_tick)
        .or(director.lead_secs);
    radar.lead_secs = lead;

    let current_pov = if director.demo_stream.is_some() {
        director.demo_pov
    } else {
        bridge.as_deref().and_then(|b| {
            if !b.connected || !b.is_spectator || b.is_freecam {
                return None;
            }
            b.unique_target(&director)
        })
    };

    // Instant Auto-Resolve: if observer switches directly to the cued camera,
    // immediately clear the spotlight AND start cooldown without waiting for the next 4 Hz bin.
    if let Some(pov) = current_pov
        && let Some(act) = radar.active
        && pov == act.cam
    {
        radar.accept_active(cursor_tick);
    }

    let bins = director.observations.bins();
    let Some(cur_idx) = director.observations.index_at(cursor_tick) else {
        return;
    };
    let cur_bin_tick = bins[cur_idx].tick;
    if radar.last_eval_tick != Some(cur_bin_tick) {
        if radar
            .last_eval_tick
            .is_some_and(|prev| cur_bin_tick < prev)
        {
            // Timeline rewound: reset stateful memory cleanly.
            radar.active = None;
            radar.pending = None;
            radar.cooldown_since_tick = None;
            radar.last_pov = None;
            radar.last_pov_switch_tick = None;
            radar.last_accepted_cue_tick = None;
            radar.recent_left_mask = 0;
            radar.recent_left_since_tick = None;
        }
        radar.last_eval_tick = Some(cur_bin_tick);
        evaluate_step(bins, cur_idx, cursor_tick, current_pov, now, &mut radar);
    } else if let Some(mut act) = radar.active {
        // Smooth 60 fps spatial progress bar interpolation between 4 Hz ticks.
        let cue = build_ui_cue(&mut act, cursor_tick);
        radar.active = Some(act);
        radar.primary = Some(cue);
    }
}

/// Pure, deterministic 4 Hz step function (directly unit-testable offline).
pub(crate) fn evaluate_step(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    cursor_tick: i32,
    current_pov: Option<usize>,
    now: Instant,
    radar: &mut RadarState,
) {
    let p = radar.params;
    let calm_mode = radar.mode == RadarMode::Calm;
    let w_start = cur_idx.saturating_sub(p.past_ctx_bins);
    let w_end = (cur_idx + p.lead_bins + 1).min(bins.len());
    if w_end <= cur_idx + 8 {
        // Never desync `primary = None` while leaving `active = Some(...)` (otherwise the
        // next frame resurrects `primary` and re-triggers alert audio every 250ms).
        if let Some(mut act) = radar.active {
            let dismissed = radar.is_dismissed(act.cam, now);
            let switched = current_pov == Some(act.cam);
            if switched {
                radar.accept_active(cursor_tick);
            } else if dismissed || cursor_tick > act.end_tick {
                radar.finish_active(
                    cursor_tick,
                    if dismissed { "dismissed" } else { "low_lead_expired" },
                );
            } else {
                let cue = build_ui_cue(&mut act, cursor_tick);
                radar.active = Some(act);
                radar.primary = Some(cue);
            }
        } else {
            radar.primary = None;
        }
        radar.secondary = None;
        return;
    }

    // 1. Cluster connected episodes across causal window [w_start .. w_end) first so
    //    current-camera continuity and POV switch tracking see the full fight story.
    let mut episodes = cluster_window_episodes(bins, w_start, w_end, &p);
    for ep in &mut episodes {
        finalize_and_score_episode(bins, ep, &p);
    }

    // 1b. Track observer POV changes for post-switch dwell grace and anti-ping-pong bounce guard.
    if let Some(new_pov) = current_pov {
        if let Some(prev_pov) = radar.last_pov
            && prev_pov != new_pov
        {
            radar.last_pov_switch_tick = Some(cursor_tick);
            // Record ONLY an actual worthy fight the observer just switched away from
            // (never block alerts for an idle camera the observer merely scanned past).
            let mut left_mask = 0u16;
            for ep in &episodes {
                if ep.is_worthy(bins, cur_idx, &p)
                    && ep.onset_bin <= cur_idx + 8
                    && cur_idx <= ep.end_bin + 4
                    && observer_already_frames_episode(bins, cur_idx, ep, prev_pov)
                {
                    left_mask |= ep.core_mask;
                }
            }
            if left_mask != 0 {
                radar.recent_left_mask = left_mask;
                radar.recent_left_since_tick = Some(cursor_tick);
            }
        }
        radar.last_pov = Some(new_pov);
    } else {
        radar.last_pov = None;
    }

    // 2. Measure current camera busyness & enrich with story-level fight continuity
    //    so a 3-5s reload/cover lull in a live fight never gets mistaken for idle.
    let mut cur_ctx = current_pov.map_or(CurrentCamCtx::idle(), |pov| {
        measure_current_cam(bins, cur_idx, pov, &p)
    });
    if let Some(pov) = current_pov {
        enrich_current_cam_from_episodes(bins, cur_idx, pov, &episodes, &mut cur_ctx, &p);
    }

    // 3. If an active cue exists, check termination / upgrade / camera survival.
    if let Some(mut act) = radar.active {
        let matched_idx = find_matching_episode(&episodes, act.core_mask, cur_idx);
        let dismissed = radar.is_dismissed(act.cam, now);
        let switched_onto_cam = current_pov == Some(act.cam);
        let already_framed = matched_idx.is_some_and(|idx| {
            current_pov.is_some_and(|pov| {
                observer_already_frames_episode(bins, cur_idx, &episodes[idx], pov)
            })
        });

        match act.phase {
            EnginePhase::Now => {
                let now_elapsed_bins = act
                    .now_started_tick
                    .map_or(0, |t| ((cursor_tick - t).max(0) / STEP) as usize);
                let fight_over = matched_idx.map_or(cursor_tick > act.end_tick, |idx| {
                    !episodes[idx].is_worthy(bins, cur_idx, &p)
                });
                let obs_got_busy = cur_ctx.busy
                    && matched_idx.is_none_or(|idx| {
                        !beats_current(bins, cur_idx, &episodes[idx], &cur_ctx, false, calm_mode, &p)
                    });

                // Keep locked camera while alive; proactively swap if it dies within 0.5s while a future kill is still ahead.
                let imminent_death_before_kill = matched_idx.is_some_and(|idx| {
                    let ep = &episodes[idx];
                    ep.next_future_kill(cur_idx)
                        .is_some_and(|k| k.bin >= cur_idx + 6)
                        && !is_cam_alive(
                            bins,
                            (cur_idx + 2).min(bins.len().saturating_sub(1)),
                            act.cam,
                        )
                });
                let mut cam_ok =
                    !dismissed && is_cam_alive(bins, cur_idx, act.cam) && !imminent_death_before_kill;
                if !cam_ok
                    && !dismissed
                    && let Some(idx) = matched_idx
                {
                    // Camera died (or dies right before chain-kill): emergency live replacement for the same fight.
                    if let Some((repl, _)) = select_best_camera(
                        bins,
                        cur_idx,
                        &episodes[idx],
                        current_pov,
                        None,
                        true,
                        now,
                        radar,
                    ) {
                        crate::session_log::info(
                            "RADAR",
                            &format!(
                                "CAM_REPLACE id={} slot={}->{} kind={}",
                                act.id,
                                act.cam + 1,
                                repl + 1,
                                act.kind.label()
                            ),
                        );
                        act.cam = repl;
                        cam_ok = true;
                    } else if is_cam_alive(bins, cur_idx, act.cam) {
                        cam_ok = true;
                    }
                }

                // Allow extended Active hold (up to 20s) during long multi-kill teamfights / Rejuvenator contests.
                let effective_max_now = if matched_idx.is_some_and(|idx| {
                    let ep = &episodes[idx];
                    ep.future_kill_count(cur_idx) > 0 || (ep.rejuv_active && ep.rejuv_slots != 0)
                }) {
                    p.max_now_bins + 16
                } else {
                    p.max_now_bins
                };

                let hard_drop = dismissed
                    || switched_onto_cam
                    || already_framed
                    || !cam_ok
                    || now_elapsed_bins >= effective_max_now
                    || (obs_got_busy && calm_mode);
                let soft_drop = fight_over || obs_got_busy;

                if hard_drop {
                    let reason = if switched_onto_cam {
                        "switched"
                    } else if dismissed {
                        "dismissed"
                    } else if already_framed {
                        "already_framed"
                    } else if !cam_ok {
                        "cam_dead"
                    } else if now_elapsed_bins >= effective_max_now {
                        "max_duration"
                    } else {
                        "obs_busy_calm"
                    };
                    radar.finish_active(cursor_tick, reason);
                } else if soft_drop && act.now_miss_ticks < 2 && cursor_tick <= act.end_tick {
                    // Brief 0.5s grace in Now prevents a 1-bin fight lull from terminating and
                    // immediately re-beeping the same fight.
                    act.now_miss_ticks += 1;
                    let cue = build_ui_cue(&mut act, cursor_tick);
                    radar.active = Some(act);
                    radar.primary = Some(cue);
                    radar.secondary =
                        pick_secondary(bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar);
                    return;
                } else if soft_drop {
                    let reason = if obs_got_busy { "obs_busy" } else { "fight_over" };
                    radar.finish_active(cursor_tick, reason);
                } else {
                    act.now_miss_ticks = 0;
                    // Keep locked camera; refresh end_tick & participants smoothly.
                    if let Some(idx) = matched_idx {
                        let ep = &episodes[idx];
                        act.core_mask |= ep.core_mask;
                        act.end_tick = act.end_tick.max(bins[ep.end_bin.min(bins.len() - 1)].tick);
                        act.score = act.score.max(ep.score);
                        act.kind = ep.kind;
                    }
                    let cue = build_ui_cue(&mut act, cursor_tick);
                    radar.active = Some(act);
                    radar.primary = Some(cue);
                    radar.secondary =
                        pick_secondary(bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar);
                    return;
                }
            }
            EnginePhase::Upcoming => {
                if switched_onto_cam {
                    radar.accept_active(cursor_tick);
                } else if dismissed || already_framed {
                    radar.active = None;
                    radar.primary = None;
                    radar.pending = None;
                } else if let Some(idx) = matched_idx {
                    let ep = &episodes[idx];
                    let (_, now_anc) = ep.anchors(cur_idx);
                    let valid = ep.is_worthy(bins, cur_idx, &p)
                        && cur_idx <= ep.end_bin
                        && beats_current(bins, cur_idx, ep, &cur_ctx, true, calm_mode, &p);
                    if !valid {
                        // Brief 0.5s stability grace against momentary dips when observer is idle.
                        if !cur_ctx.busy
                            && act.upcoming_miss_ticks < 2
                            && is_cam_alive(bins, cur_idx, act.cam)
                        {
                            act.upcoming_miss_ticks += 1;
                            let cue = build_ui_cue(&mut act, cursor_tick);
                            radar.active = Some(act);
                            radar.primary = Some(cue);
                            return;
                        }
                        radar.active = None;
                        radar.primary = None;
                    } else {
                        act.upcoming_miss_ticks = 0;
                        // Allow target switch in Upcoming ONLY if another fight beats current by ratio + bonus.
                        let best_other = pick_best_candidate(
                            bins,
                            cur_idx,
                            cursor_tick,
                            &episodes,
                            &cur_ctx,
                            current_pov,
                            Some(act.cam),
                            true,
                            now,
                            radar,
                        );
                        if let Some((other_idx, other_cam)) = best_other {
                            let other = &episodes[other_idx];
                            if (other.core_mask & act.core_mask) == 0
                                && other.score >= ep.score * p.switch_ratio + p.switch_bonus
                            {
                                let (_, o_now_anc) = other.anchors(cur_idx);
                                let new_id = radar.alloc_cue_id();
                                let mut new_act = ActiveCue {
                                    id: new_id,
                                    phase: EnginePhase::Upcoming,
                                    cam: other_cam,
                                    kind: other.kind,
                                    core_mask: other.core_mask,
                                    score: other.score,
                                    started_tick: cursor_tick,
                                    now_started_tick: None,
                                    now_anchor_tick: bins[o_now_anc.min(bins.len() - 1)].tick,
                                    end_tick: bins[other.end_bin.min(bins.len() - 1)].tick,
                                    max_progress: 0.0,
                                    has_kill: !other.kills.is_empty(),
                                    upcoming_miss_ticks: 0,
                                    now_miss_ticks: 0,
                                };
                                let cue = build_ui_cue(&mut new_act, cursor_tick);
                                crate::session_log::info(
                                    "RADAR",
                                    &format!(
                                        "SWITCH_UPCOMING id={} slot={} kind={} score={:.0} eta={:.1}s pov={:?} mask=0x{:03x}",
                                        new_act.id,
                                        new_act.cam + 1,
                                        new_act.kind.label(),
                                        new_act.score,
                                        cue.eta_secs,
                                        current_pov.map(|p| p + 1),
                                        new_act.core_mask
                                    ),
                                );
                                radar.active = Some(new_act);
                                radar.primary = Some(cue);
                                radar.secondary = pick_secondary(
                                    bins, cur_idx, &episodes, &cur_ctx, current_pov, new_act, now, radar,
                                );
                                return;
                            }
                        }

                        // Check Upcoming -> Now transition (lock existing camera ONLY if it survives 1.5s into Now!).
                        let up_elapsed = ((cursor_tick - act.started_tick).max(0) / STEP) as usize;
                        let ready_for_now = cur_idx + p.now_lead_bins >= now_anc;
                        let hold_for_calm = up_elapsed < p.min_upcoming_bins
                            && ep.urgent_peak(cur_idx) >= cur_idx + 14;

                        if ready_for_now && !hold_for_calm {
                            let can_now =
                                beats_current(bins, cur_idx, ep, &cur_ctx, false, calm_mode, &p);
                            if can_now {
                                let cam_opt = if !radar.is_dismissed(act.cam, now)
                                    && cam_survives_now(bins, cur_idx, ep.end_bin, act.cam)
                                {
                                    Some(act.cam)
                                } else {
                                    select_best_camera(
                                        bins,
                                        cur_idx,
                                        ep,
                                        current_pov,
                                        Some(act.cam),
                                        true,
                                        now,
                                        radar,
                                    )
                                    .map(|(c, _)| c)
                                };
                                if let Some(cam) = cam_opt {
                                    act.phase = EnginePhase::Now;
                                    act.cam = cam;
                                    act.kind = ep.kind;
                                    act.core_mask |= ep.core_mask;
                                    act.score = ep.score;
                                    act.now_started_tick = Some(cursor_tick);
                                    act.now_anchor_tick = bins[now_anc.min(bins.len() - 1)].tick;
                                    act.end_tick = bins[ep.end_bin.min(bins.len() - 1)].tick;
                                    act.max_progress = act.max_progress.max(0.65);
                                    act.has_kill = !ep.kills.is_empty();
                                    act.now_miss_ticks = 0;
                                    let cue = build_ui_cue(&mut act, cursor_tick);
                                    crate::session_log::info(
                                        "RADAR",
                                        &format!(
                                            "UPGRADE_NOW id={} slot={} kind={} phase={:?} score={:.0} eta={:.1}s pov={:?} busy={} mask=0x{:03x}",
                                            act.id,
                                            act.cam + 1,
                                            act.kind.label(),
                                            cue.phase,
                                            act.score,
                                            cue.eta_secs,
                                            current_pov.map(|p| p + 1),
                                            cur_ctx.busy,
                                            act.core_mask
                                        ),
                                    );
                                    radar.active = Some(act);
                                    radar.primary = Some(cue);
                                    radar.secondary = pick_secondary(
                                        bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar,
                                    );
                                    return;
                                }
                            }
                        }

                        // Remain in Upcoming; keep camera steady unless dead now or near onset.
                        let check_b = cur_idx.max(ep.onset_bin.saturating_sub(4)).min(bins.len() - 1);
                        let keep_cam = !radar.is_dismissed(act.cam, now)
                            && is_cam_alive(bins, cur_idx, act.cam)
                            && is_cam_alive(bins, check_b, act.cam);
                        let next_cam = if keep_cam {
                            Some(act.cam)
                        } else {
                            select_best_camera(
                                bins,
                                cur_idx,
                                ep,
                                current_pov,
                                Some(act.cam),
                                false,
                                now,
                                radar,
                            )
                            .map(|(c, _)| c)
                        };
                        if let Some(cam) = next_cam {
                            act.cam = cam;
                            act.kind = ep.kind;
                            act.core_mask |= ep.core_mask;
                            act.score = ep.score;
                            act.now_anchor_tick = bins[now_anc.min(bins.len() - 1)].tick;
                            act.end_tick = bins[ep.end_bin.min(bins.len() - 1)].tick;
                            act.has_kill = !ep.kills.is_empty();
                            let cue = build_ui_cue(&mut act, cursor_tick);
                            radar.active = Some(act);
                            radar.primary = Some(cue);
                            radar.secondary = pick_secondary(
                                bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar,
                            );
                            return;
                        } else {
                            radar.active = None;
                            radar.primary = None;
                        }
                    }
                } else {
                    radar.active = None;
                    radar.primary = None;
                }
            }
        }
    }

    // 4. Idle state: check cooldown, post-switch dwell, and find best new worthy off-camera episode.
    let cd_elapsed = radar
        .cooldown_since_tick
        .map_or(usize::MAX, |t| ((cursor_tick - t).max(0) / STEP) as usize);
    let since_switch_bins = radar
        .last_pov_switch_tick
        .map_or(usize::MAX, |t| ((cursor_tick - t).max(0) / STEP) as usize);
    let since_accepted_bins = radar
        .last_accepted_cue_tick
        .map_or(usize::MAX, |t| ((cursor_tick - t).max(0) / STEP) as usize);

    let best = pick_best_candidate(
        bins,
        cur_idx,
        cursor_tick,
        &episodes,
        &cur_ctx,
        current_pov,
        None,
        true,
        now,
        radar,
    );

    let Some((ep_idx, cam)) = best else {
        radar.pending = None;
        radar.primary = None;
        radar.secondary = None;
        return;
    };

    let ep = &episodes[ep_idx];
    let emergency = ep.is_emergency_objective();
    let required_dwell = if cur_ctx.busy {
        p.post_switch_dwell_bins
    } else {
        p.post_switch_idle_dwell_bins
    };
    let in_accepted_dwell = since_accepted_bins < p.post_switch_dwell_bins;
    if !emergency && (since_switch_bins < required_dwell || in_accepted_dwell) {
        radar.pending = None;
        radar.primary = None;
        radar.secondary = None;
        return;
    }

    let has_future_kill = ep.future_kill_count(cur_idx) > 0;
    let same_recent_finished = radar.last_finished_tick.is_some_and(|t| {
        ((cursor_tick - t).max(0) / STEP) < 16 && (radar.last_finished_mask & ep.core_mask) != 0
    });
    let in_cooldown = if emergency {
        same_recent_finished
    } else if !cur_ctx.busy && has_future_kill {
        cd_elapsed < p.kill_cooldown_bins
    } else {
        cd_elapsed < p.cooldown_bins
    };
    if in_cooldown {
        radar.pending = None;
        radar.primary = None;
        radar.secondary = None;
        return;
    }

    let (up_anc, now_anc) = ep.anchors(cur_idx);
    if up_anc > cur_idx + p.upcoming_lead_max {
        radar.pending = None;
        radar.primary = None;
        radar.secondary = None;
        return;
    }

    // Only enter cold Now if peak/kill is already < 3.5s away; otherwise enter calm Upcoming first!
    let cold_now_window =
        cur_idx + p.now_lead_bins >= now_anc && ep.urgent_peak(cur_idx) < cur_idx + 14;
    if cold_now_window {
        let cold_catchable = if let Some(last_k) = ep.kills.iter().filter(|k| k.bin >= cur_idx).map(|k| k.bin).max() {
            last_k >= cur_idx + p.min_cold_kill_lead
        } else {
            ep.end_bin >= cur_idx + p.min_cold_nokill_rem
        };
        if cold_catchable
            && beats_current(bins, cur_idx, ep, &cur_ctx, false, calm_mode, &p)
            && let Some((live_cam, _)) = select_best_camera(
                bins, cur_idx, ep, current_pov, None, true, now, radar,
            )
        {
            let new_id = radar.alloc_cue_id();
            let mut act = ActiveCue {
                id: new_id,
                phase: EnginePhase::Now,
                cam: live_cam,
                kind: ep.kind,
                core_mask: ep.core_mask,
                score: ep.score,
                started_tick: cursor_tick,
                now_started_tick: Some(cursor_tick),
                now_anchor_tick: bins[now_anc.min(bins.len() - 1)].tick,
                end_tick: bins[ep.end_bin.min(bins.len() - 1)].tick,
                max_progress: 0.65,
                has_kill: !ep.kills.is_empty(),
                upcoming_miss_ticks: 0,
                now_miss_ticks: 0,
            };
            let cue = build_ui_cue(&mut act, cursor_tick);
            crate::session_log::info(
                "RADAR",
                &format!(
                    "COLD_NOW id={} slot={} kind={} phase={:?} score={:.0} eta={:.1}s pov={:?} busy={} mask=0x{:03x}",
                    act.id,
                    act.cam + 1,
                    act.kind.label(),
                    cue.phase,
                    act.score,
                    cue.eta_secs,
                    current_pov.map(|p| p + 1),
                    cur_ctx.busy,
                    act.core_mask
                ),
            );
            radar.pending = None;
            radar.active = Some(act);
            radar.primary = Some(cue);
            radar.secondary =
                pick_secondary(bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar);
            return;
        }
        // If not catchable for cold Now, wait cleanly instead of flickering.
        radar.pending = None;
        radar.primary = None;
        radar.secondary = None;
        return;
    }

    // Stability debounce (`confirm_ticks = 2` -> 0.5s) before lighting up Upcoming.
    let ticks = match radar.pending {
        Some(prev) if (prev.core_mask & ep.core_mask) != 0 => prev.ticks.saturating_add(1),
        _ => 1,
    };
    if ticks < p.confirm_ticks {
        radar.pending = Some(PendingConfirm {
            core_mask: ep.core_mask,
            ticks,
        });
        radar.primary = None;
        radar.secondary = None;
        return;
    }

    let new_id = radar.alloc_cue_id();
    let mut act = ActiveCue {
        id: new_id,
        phase: EnginePhase::Upcoming,
        cam,
        kind: ep.kind,
        core_mask: ep.core_mask,
        score: ep.score,
        started_tick: cursor_tick,
        now_started_tick: None,
        now_anchor_tick: bins[now_anc.min(bins.len() - 1)].tick,
        end_tick: bins[ep.end_bin.min(bins.len() - 1)].tick,
        max_progress: 0.0,
        has_kill: !ep.kills.is_empty(),
        upcoming_miss_ticks: 0,
        now_miss_ticks: 0,
    };
    let cue = build_ui_cue(&mut act, cursor_tick);
    crate::session_log::info(
        "RADAR",
        &format!(
            "NEW_UPCOMING id={} slot={} kind={} score={:.0} eta={:.1}s pov={:?} busy={} mask=0x{:03x}",
            act.id,
            act.cam + 1,
            act.kind.label(),
            act.score,
            cue.eta_secs,
            current_pov.map(|p| p + 1),
            cur_ctx.busy,
            act.core_mask
        ),
    );
    radar.pending = None;
    radar.active = Some(act);
    radar.primary = Some(cue);
    radar.secondary =
        pick_secondary(bins, cur_idx, &episodes, &cur_ctx, current_pov, act, now, radar);
}

fn build_ui_cue(act: &mut ActiveCue, cursor_tick: i32) -> Cue {
    let eta = (act.now_anchor_tick - cursor_tick) as f32 / 64.0;
    let (phase, raw_progress) = match act.phase {
        EnginePhase::Upcoming => {
            // Smooth 0%..65% ramp from Upcoming start to (now_anchor - 3s).
            let target_now_tick = act.now_anchor_tick - 12 * STEP;
            let total = (target_now_tick - act.started_tick).max(STEP) as f32;
            let elapsed = (cursor_tick - act.started_tick).max(0) as f32;
            (CuePhase::HeadsUp, (elapsed / total).clamp(0.0, 1.0) * 0.65)
        }
        EnginePhase::Now => {
            if eta > 0.0 {
                // Prime cut window: bar fills 65%..100% into the anchor.
                let start = act.now_started_tick.unwrap_or(act.started_tick);
                let total = (act.now_anchor_tick - start).max(STEP) as f32;
                let elapsed = (cursor_tick - start).max(0) as f32;
                (CuePhase::Prime, 0.65 + (elapsed / total).clamp(0.0, 1.0) * 0.35)
            } else {
                // Active Hold: bar stays full while the fight is live.
                (CuePhase::Active, 1.0)
            }
        }
    };
    let cap = if phase == CuePhase::HeadsUp { 0.65 } else { 1.0 };
    let progress = raw_progress.max(act.max_progress).min(cap);
    act.max_progress = progress;
    Cue {
        id: act.id,
        slot: act.cam,
        kind: act.kind,
        phase,
        progress,
        eta_secs: eta,
        participants: act.core_mask,
        score: act.score,
    }
}

#[derive(Clone, Copy)]
struct CurrentCamCtx {
    pov: Option<usize>,
    imm_dmg: f32,
    win_kills: u32,
    busy_imm: bool,
    busy: bool,
    score: f32,
}

impl CurrentCamCtx {
    fn idle() -> Self {
        Self {
            pov: None,
            imm_dmg: 0.0,
            win_kills: 0,
            busy_imm: false,
            busy: false,
            score: 0.0,
        }
    }
}

fn view_mask(obs: &Observation, cam: usize) -> u16 {
    let Some(grid) = obs.grid.as_deref() else {
        return 0;
    };
    if !grid.active[cam] {
        return 0;
    }
    let mut m = 0u16;
    for s in 0..SLOT_COUNT {
        if grid.framed[cam][s] {
            m |= 1u16 << s;
        }
    }
    m
}

fn is_cam_alive(bins: &VecDeque<Observation>, idx: usize, cam: usize) -> bool {
    bins.get(idx)
        .and_then(|o| o.grid.as_deref())
        .is_some_and(|g| g.active[cam])
}

/// True if `cam` stays alive for at least 1.5s into `Now` (or until `end_bin` if shorter).
fn cam_survives_now(bins: &VecDeque<Observation>, cur_idx: usize, end_bin: usize, cam: usize) -> bool {
    let surv_end = (cur_idx + 6).min(end_bin).min(bins.len().saturating_sub(1));
    for b in cur_idx..=surv_end {
        if !is_cam_alive(bins, b, cam) {
            return false;
        }
    }
    true
}

/// Returns the last alive bin index for `victim` on a kill recorded at `kill_bin`.
fn kill_vis_bin(bins: &VecDeque<Observation>, kill_bin: usize, victim: usize) -> usize {
    if let Some(grid) = bins[kill_bin].grid.as_deref()
        && grid.active[victim]
    {
        return kill_bin;
    }
    kill_bin.saturating_sub(1)
}

fn cam_range_combat(
    bins: &VecDeque<Observation>,
    lo: usize,
    hi_incl: usize,
    cam: usize,
) -> (f32, u32) {
    let mut dmg = 0.0f32;
    let mut kills = 0u32;
    let hi = hi_incl.min(bins.len().saturating_sub(1));
    if lo > hi {
        return (0.0, 0);
    }
    for b in lo..=hi {
        let obs = &bins[b];
        let vm = view_mask(obs, cam);
        if vm != 0 {
            for h in &obs.hits {
                let pair = (1u16 << h.attacker) | (1u16 << h.victim);
                if (vm & pair) != 0 {
                    dmg += h.damage as f32 / h.max_hp.max(1) as f32;
                }
            }
        }
        for k in &obs.kills {
            let vb = kill_vis_bin(bins, b, k.victim);
            if (view_mask(&bins[vb], cam) & (1u16 << k.victim)) != 0 {
                kills += 1;
            }
        }
    }
    (dmg, kills)
}

fn measure_current_cam(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    pov: usize,
    p: &RadarParams,
) -> CurrentCamCtx {
    let (imm_dmg, imm_kills) = cam_range_combat(
        bins,
        cur_idx.saturating_sub(8),
        cur_idx + 8,
        pov,
    );
    let (win_dmg, win_kills) = cam_range_combat(
        bins,
        cur_idx.saturating_sub(8),
        cur_idx + 16,
        pov,
    );
    let busy_imm = imm_kills > 0 || imm_dmg >= p.cur_busy_recent_dmg;
    let busy = busy_imm || win_kills > 0 || win_dmg >= p.cur_busy_win_dmg;
    let score = win_kills as f32 * 45.0 + 32.0 * (1.0 + win_dmg).ln();
    CurrentCamCtx {
        pov: Some(pov),
        imm_dmg,
        win_kills,
        busy_imm,
        busy,
        score,
    }
}

/// Enriches `cur_ctx` using the full 22s lookahead episodes: if the observer's current camera
/// is strictly IN THE MIDDLE of a real fight (already dealt >=35% HP damage before `cur_idx`
/// AND has either a framed kill or >=65% HP damage coming up within the next 8s), keep `cur_ctx`
/// protected through a 3-4s reload/cover lull without falsely silencing idle lanes.
fn enrich_current_cam_from_episodes(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    pov: usize,
    episodes: &[Episode],
    cur_ctx: &mut CurrentCamCtx,
    p: &RadarParams,
) {
    for ep in episodes {
        if !ep.is_worthy(bins, cur_idx, p)
            || cur_idx > ep.end_bin
            || ep.onset_bin > cur_idx
        {
            continue;
        }
        if !observer_already_frames_episode(bins, cur_idx, ep, pov) {
            continue;
        }

        // Require proven prior engagement on this episode (fight actually started, not idle lane).
        let past_lo = cur_idx.saturating_sub(24).max(ep.w_start);
        let past_hi = cur_idx.min(ep.w_start + MAX_WIN_BINS - 1);
        let mut past_dmg = 0.0f32;
        if past_lo <= past_hi {
            for b in past_lo..=past_hi {
                past_dmg += ep.bin_dmg[b - ep.w_start];
            }
        }
        if past_dmg < 0.35 {
            continue;
        }

        // Require meaningful continuation within the next 8s (32 bins).
        let fut_hi = (cur_idx + 32)
            .min(ep.end_bin)
            .min(ep.w_start + MAX_WIN_BINS - 1);
        let mut fut_dmg_8s = 0.0f32;
        if cur_idx <= fut_hi {
            for b in cur_idx..=fut_hi {
                fut_dmg_8s += ep.bin_dmg[b - ep.w_start];
            }
        }
        let imminent_framed_kill = ep.kills.iter().any(|k| {
            k.bin >= cur_idx
                && k.bin <= cur_idx + 32
                && (view_mask(&bins[k.vis_bin], pov) & (1u16 << k.victim)) != 0
        });
        if !imminent_framed_kill && fut_dmg_8s < 0.65 {
            continue;
        }

        cur_ctx.busy = true;
        cur_ctx.busy_imm = true;
        cur_ctx.score = cur_ctx.score.max(ep.score);
        if imminent_framed_kill {
            cur_ctx.win_kills = cur_ctx.win_kills.max(1);
        }
        if ep.total_dmg >= 1.15 || ep.score >= 55.0 {
            cur_ctx.imm_dmg = cur_ctx.imm_dmg.max(p.escalation_max_cur_dmg + 0.02);
        } else {
            cur_ctx.imm_dmg = cur_ctx.imm_dmg.max(p.cur_busy_recent_dmg);
        }
    }
}

/// Checks whether `pov` already frames `ep` WITHOUT falling into the diagonal
/// self-visibility trap (`framed[pov][pov] == true`).
fn observer_already_frames_episode(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    ep: &Episode,
    pov: usize,
) -> bool {
    if ep.is_boss_worthy() && (ep.boss_camera_slots() & (1u16 << pov)) != 0 {
        return true;
    }
    if ep.is_patron_worthy() && (ep.patron_slots & (1u16 << pov)) != 0 {
        return true;
    }
    let fut_kills: Vec<EpKill> = ep
        .kills
        .iter()
        .copied()
        .filter(|k| k.bin >= cur_idx)
        .collect();
    if !fut_kills.is_empty() {
        let next_k = fut_kills.iter().min_by_key(|k| k.bin).unwrap();
        if (view_mask(&bins[next_k.vis_bin], pov) & (1u16 << next_k.victim)) != 0 {
            return true;
        }
        let seen = fut_kills
            .iter()
            .filter(|k| (view_mask(&bins[k.vis_bin], pov) & (1u16 << k.victim)) != 0)
            .count();
        return seen * 2 >= fut_kills.len();
    }

    let mut total_dmg = 0.0f32;
    let mut seen_dmg = 0.0f32;
    let from = cur_idx.max(ep.w_start);
    let to = ep.end_bin.min(ep.w_start + MAX_WIN_BINS - 1).min(bins.len() - 1);
    for b in from..=to {
        let off = b - ep.w_start;
        let d = ep.bin_dmg[off];
        let actors = ep.bin_actors[off];
        if d > 0.0 && actors != 0 {
            total_dmg += d;
            if (view_mask(&bins[b], pov) & actors) != 0 {
                seen_dmg += d;
            }
        }
    }
    total_dmg > 0.0 && seen_dmg >= 0.40 * total_dmg
}

fn beats_current(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    ep: &Episode,
    cur_ctx: &CurrentCamCtx,
    for_upcoming: bool,
    calm_mode: bool,
    p: &RadarParams,
) -> bool {
    if !cur_ctx.busy {
        return true;
    }
    if calm_mode {
        // Strict "Never Interrupt": stay completely silent while any fight is active
        // on the observer's live camera.
        return false;
    }
    if for_upcoming
        && !cur_ctx.busy_imm
        && let Some(pov) = cur_ctx.pov
    {
        let (_, now_anc) = ep.anchors(cur_idx);
        let (anc_dmg, anc_kills) = cam_range_combat(
            bins,
            now_anc.saturating_sub(12),
            now_anc + 4,
            pov,
        );
        if anc_kills == 0 && anc_dmg < p.cur_busy_recent_dmg {
            return true;
        }
    }

    let max_cur_dmg = p.escalation_max_cur_dmg;

    // Major Escalation: allow interrupting light poke (<35% HP in Balanced, 0 kills)
    // ONLY for multi-kills, big teamfight kills, contested MidBoss/Rejuvenator, or Weakened Patron.
    let fut_kills = ep.future_kill_count(cur_idx);
    let is_major = ep.is_boss_worthy()
        || ep.is_patron_worthy()
        || fut_kills >= 2
        || (ep.class == EpisodeClass::Teamfight && fut_kills >= 1 && ep.total_dmg >= 2.2);
    // Rejuvenator crystal drop is the single biggest moment of the match:
    // in Balanced interrupts any non-kill camera.
    if ep.rejuv_active && ep.rejuv_slots != 0 && cur_ctx.win_kills == 0 {
        return true;
    }
    cur_ctx.win_kills == 0
        && cur_ctx.imm_dmg < max_cur_dmg
        && is_major
        && ep.score >= p.escalation_min_score.max(cur_ctx.score + p.escalation_margin)
}

fn cluster_window_episodes(
    bins: &VecDeque<Observation>,
    w_start: usize,
    w_end: usize,
    p: &RadarParams,
) -> Vec<Episode> {
    let mut episodes: Vec<Episode> = Vec::new();
    let w_lim = w_end.min(w_start + MAX_WIN_BINS);

    for b in w_start..w_lim {
        let obs = &bins[b];
        let off = b - w_start;

        // Gather hits (uncapped HP%) and kills in chronological order.
        for h in &obs.hits {
            if h.attacker >= SLOT_COUNT || h.victim >= SLOT_COUNT || h.attacker == h.victim {
                continue;
            }
            let pct = h.damage as f32 / h.max_hp.max(1) as f32;
            let idx = link_or_create_episode(&mut episodes, w_start, b, Some(h.attacker), h.victim, p.episode_gap_bins);
            let ep = &mut episodes[idx];
            let pair = (1u16 << h.attacker) | (1u16 << h.victim);
            ep.last_bin = ep.last_bin.max(b);
            ep.participants_mask |= pair;
            ep.player_dmg[h.attacker] += pct;
            ep.player_dmg[h.victim] += pct;
            ep.player_last_bin[h.attacker] = Some(b);
            ep.player_last_bin[h.victim] = Some(b);
            ep.bin_dmg[off] += pct;
            ep.bin_actors[off] |= pair;
            ep.total_dmg += pct;
        }

        for k in &obs.kills {
            if k.victim >= SLOT_COUNT {
                continue;
            }
            let killer = (k.killer < SLOT_COUNT && k.killer != k.victim).then_some(k.killer);
            let idx = link_or_create_episode(&mut episodes, w_start, b, killer, k.victim, p.episode_gap_bins);
            let ep = &mut episodes[idx];
            let mut mask = 1u16 << k.victim;
            if let Some(kl) = killer {
                mask |= 1u16 << kl;
                ep.player_last_bin[kl] = Some(b);
            }
            ep.last_bin = ep.last_bin.max(b);
            ep.participants_mask |= mask;
            ep.core_mask |= mask;
            ep.player_last_bin[k.victim] = Some(b);
            ep.bin_actors[off] |= mask;
            ep.kills.push(EpKill {
                bin: b,
                vis_bin: kill_vis_bin(bins, b, k.victim),
                killer,
                victim: k.victim,
            });
        }

        // Confirmed hero-vs-hero parry events (link both defender & stunned melee attacker
        // so parry-first punishes anchor onset ahead of the parry and keep both players in core).
        for &pe in &obs.parries {
            if pe.defender >= SLOT_COUNT {
                continue;
            }
            let vic = pe.victim.filter(|&v| v < SLOT_COUNT && v != pe.defender);
            let idx = link_or_create_episode(
                &mut episodes,
                w_start,
                b,
                vic,
                pe.defender,
                p.episode_gap_bins,
            );
            let ep = &mut episodes[idx];
            let mut mask = 1u16 << pe.defender;
            if let Some(v) = vic {
                mask |= 1u16 << v;
                ep.player_last_bin[v] = Some(b);
            }
            ep.last_bin = ep.last_bin.max(b);
            ep.participants_mask |= mask;
            ep.core_mask |= mask;
            ep.player_last_bin[pe.defender] = Some(b);
            ep.bin_actors[off] |= mask;
            ep.parry_events.push((b, pe.defender, vic));
        }

        // Attach live Source2 objective signals (Rejuvenator / MidBoss / Weakened Patron / Contested Walker & Patron / Urn).
        let boss_slots = obs.rejuv_slots | obs.midboss_pit_slots;
        let has_boss_signal =
            obs.rejuv_active || obs.midboss_pit_both_teams || obs.midboss_damage > 200;
        if has_boss_signal && boss_slots != 0 {
            if let Some(ep) = episodes.iter_mut().find(|e| {
                b.saturating_sub(e.last_bin) <= p.episode_gap_bins
                    && ((e.participants_mask | e.midboss_slots | e.rejuv_slots) & boss_slots) != 0
            }) {
                ep.midboss_pit_both_teams |= obs.midboss_pit_both_teams;
                ep.midboss_min_hp_pct = ep.midboss_min_hp_pct.min(obs.midboss_hp_pct);
                ep.midboss_dmg += obs.midboss_damage;
                ep.midboss_slots |= obs.midboss_pit_slots;
                ep.rejuv_active |= obs.rejuv_active;
                ep.rejuv_slots |= obs.rejuv_slots;
                ep.participants_mask |= boss_slots;
                ep.last_bin = ep.last_bin.max(b);
                ep.bin_actors[off] |= boss_slots;
                for s in 0..SLOT_COUNT {
                    if (boss_slots & (1u16 << s)) != 0 {
                        ep.player_last_bin[s] = Some(b);
                    }
                }
            } else {
                let mut ep = Episode::new(w_start, b);
                ep.midboss_pit_both_teams = obs.midboss_pit_both_teams;
                ep.midboss_min_hp_pct = obs.midboss_hp_pct;
                ep.midboss_dmg = obs.midboss_damage;
                ep.midboss_slots = obs.midboss_pit_slots;
                ep.rejuv_active = obs.rejuv_active;
                ep.rejuv_slots = obs.rejuv_slots;
                ep.participants_mask = boss_slots;
                ep.core_mask = boss_slots;
                ep.bin_actors[off] = boss_slots;
                for s in 0..SLOT_COUNT {
                    if (boss_slots & (1u16 << s)) != 0 {
                        ep.player_last_bin[s] = Some(b);
                    }
                }
                episodes.push(ep);
            }
        }
        if obs.patron_under_attack && obs.patron_slots != 0 {
            if let Some(ep) = episodes.iter_mut().find(|e| {
                b.saturating_sub(e.last_bin) <= p.episode_gap_bins
                    && ((e.participants_mask | e.patron_slots) & obs.patron_slots) != 0
            }) {
                ep.patron_under_attack = true;
                ep.patron_slots |= obs.patron_slots;
                ep.participants_mask |= obs.patron_slots;
                ep.last_bin = ep.last_bin.max(b);
                ep.bin_actors[off] |= obs.patron_slots;
            } else {
                let mut ep = Episode::new(w_start, b);
                ep.patron_under_attack = true;
                ep.patron_slots = obs.patron_slots;
                ep.participants_mask = obs.patron_slots;
                ep.core_mask = obs.patron_slots;
                ep.bin_actors[off] = obs.patron_slots;
                for s in 0..SLOT_COUNT {
                    if (obs.patron_slots & (1u16 << s)) != 0 {
                        ep.player_last_bin[s] = Some(b);
                    }
                }
                episodes.push(ep);
            }
        }
        if obs.urn_slots != 0
            && let Some(ep) = episodes
                .iter_mut()
                .find(|e| b.saturating_sub(e.last_bin) <= p.episode_gap_bins && (e.participants_mask & obs.urn_slots) != 0)
        {
            ep.urn_bins += 1;
            ep.urn_contested = true;
            ep.participants_mask |= obs.urn_slots;
            ep.last_bin = ep.last_bin.max(b);
        }
        // Contested Walker or Phase-1 Patron/Shrine: attach ONLY to active PvP episodes (never empty splitpush).
        if obs.walker_contested_slots != 0
            && let Some(ep) = episodes.iter_mut().find(|e| {
                b.saturating_sub(e.last_bin) <= p.episode_gap_bins
                    && (e.participants_mask & obs.walker_contested_slots) != 0
            })
        {
            ep.walker_contested_bins += 1;
            ep.walker_falling |= obs.walker_falling;
            ep.last_bin = ep.last_bin.max(b);
        }
        if obs.patron_contested_slots != 0
            && let Some(ep) = episodes.iter_mut().find(|e| {
                b.saturating_sub(e.last_bin) <= p.episode_gap_bins
                    && (e.participants_mask & obs.patron_contested_slots) != 0
            })
        {
            ep.patron_contested_bins += 1;
            ep.patron_contested_slots |= obs.patron_contested_slots;
            ep.last_bin = ep.last_bin.max(b);
        }
    }

    episodes
}

fn link_or_create_episode(
    episodes: &mut Vec<Episode>,
    w_start: usize,
    b: usize,
    a: Option<usize>,
    v: usize,
    gap: usize,
) -> usize {
    let mut root: Option<usize> = None;
    let mut i = 0;
    while i < episodes.len() {
        let links_a = a.is_some_and(|slot| {
            episodes[i].player_last_bin[slot].is_some_and(|lb| b.saturating_sub(lb) <= gap)
        });
        let links_v = episodes[i].player_last_bin[v].is_some_and(|lb| b.saturating_sub(lb) <= gap);
        if links_a || links_v {
            if let Some(r) = root {
                let merged = episodes.swap_remove(i);
                episodes[r].merge_from(merged);
                continue;
            } else {
                root = Some(i);
            }
        }
        i += 1;
    }
    if let Some(r) = root {
        r
    } else {
        episodes.push(Episode::new(w_start, b));
        episodes.len() - 1
    }
}

fn finalize_and_score_episode(bins: &VecDeque<Observation>, ep: &mut Episode, p: &RadarParams) {
    // 1. Core participants (>=8% HP involvement or kill or contested MidBoss).
    for s in 0..SLOT_COUNT {
        if ep.player_dmg[s] >= 0.08 {
            ep.core_mask |= 1u16 << s;
        }
    }
    if ep.is_boss_worthy() {
        ep.core_mask |= ep.boss_camera_slots();
    }
    if ep.is_patron_worthy() {
        ep.core_mask |= ep.patron_slots;
    }
    if ep.core_mask == 0 {
        ep.core_mask = ep.participants_mask;
    }

    let w_start = ep.w_start;
    let w_end = (w_start + MAX_WIN_BINS).min(bins.len());

    // 2. Scan rolling 2.0s (8-bin) & 1.5s (6-bin burst) windows for onset, peak, end, and hit_bins.
    let mut hit_bins = 0u32;
    let mut onset_bin: Option<usize> = None;
    let mut best_2s_dmg = -1.0f32;
    let mut best_burst_1_5s = 0.0f32;
    let mut peak_dmg_bin = ep.first_bin;
    let mut last_meaningful = ep.first_bin;

    let first_kill_bin = ep.kills.iter().map(|k| k.bin).min();
    let last_kill_bin = ep.kills.iter().map(|k| k.bin).max();

    for b in ep.first_bin..=ep.last_bin.min(w_end - 1) {
        let off = b - w_start;
        let d = ep.bin_dmg[off];
        if d > 0.0 || ep.bin_actors[off] != 0 {
            hit_bins += 1;
        }
        if d >= 0.05 {
            last_meaningful = b;
        }
        let win_hi = (off + 8).min(MAX_WIN_BINS).min(w_end - w_start);
        let burst_hi = (off + 6).min(MAX_WIN_BINS).min(w_end - w_start);
        let mut s2 = 0.0f32;
        let mut s6 = 0.0f32;
        for k in off..win_hi {
            let v = ep.bin_dmg[k];
            s2 += v;
            if k < burst_hi {
                s6 += v;
            }
        }
        if onset_bin.is_none() && s2 >= 0.18 {
            onset_bin = Some(b);
        }
        if s2 > best_2s_dmg {
            best_2s_dmg = s2;
            peak_dmg_bin = b;
        }
        if s6 > best_burst_1_5s {
            best_burst_1_5s = s6;
        }
    }
    if let Some(lk) = last_kill_bin {
        last_meaningful = last_meaningful.max(lk);
    }
    if ep.is_boss_worthy() || ep.is_patron_worthy() {
        last_meaningful = last_meaningful.max(ep.last_bin);
    }

    ep.hit_bins = hit_bins;
    ep.peak_burst_dmg = best_burst_1_5s;
    let mut resolved_onset = onset_bin.or(first_kill_bin).unwrap_or(ep.first_bin);
    // Anchor onset to an initiating parry (within 3s before damage onset) so observer sees the parry live!
    if let Some(first_parry_bin) = ep.parry_events.iter().map(|&(b, _, _)| b).min()
        && first_parry_bin < resolved_onset
        && resolved_onset.saturating_sub(first_parry_bin) <= 12
    {
        resolved_onset = first_parry_bin;
    }
    ep.onset_bin = resolved_onset;
    ep.peak_bin = first_kill_bin.unwrap_or(peak_dmg_bin);
    ep.end_bin = (last_meaningful + p.afterglow_bins).min(bins.len().saturating_sub(1));

    // 3. Attach live Frame hooks across [onset - 8 ..= end].
    let hook_lo = ep.onset_bin.saturating_sub(8);
    let hook_hi = ep.end_bin.min(bins.len().saturating_sub(1));
    let mut ult_players = 0u16;
    let mut low_hp_bins = 0u32;
    let mut fallback_parry_mask = 0u16;
    let ult_scope = if ep.core_mask != 0 {
        ep.core_mask
    } else {
        ep.participants_mask
    };
    for b in hook_lo..=hook_hi {
        let obs = &bins[b];
        // Count DISTINCT ulting core participants so one hero's channeled/multi-tick ult never double-counts.
        ult_players |= obs.ult_mask & ult_scope;
        if (obs.low_hp_mask & ep.core_mask) != 0 {
            low_hp_bins += 1;
        }
        fallback_parry_mask |= obs.parry_mask & ep.participants_mask;
    }
    ep.ult_players_mask = ult_players;
    ep.ult_casts = ult_players.count_ones();
    ep.low_hp_duel_bins = low_hp_bins;
    ep.parry_count = if !ep.parry_events.is_empty() {
        ep.parry_events.len() as u32
    } else {
        fallback_parry_mask.count_ones()
    };

    // Detect low-HP turnaround kills (killer dropped <25% HP during the fight and still secured the kill & lived)
    // and single-player multikill streaks (Double/Triple kill pop-off).
    let mut killer_counts = [0u32; SLOT_COUNT];
    let mut turnaround_mask = 0u16;
    for k in &ep.kills {
        if let Some(kl) = k.killer {
            killer_counts[kl] += 1;
            let bit = 1u16 << kl;
            let kl_lo = ep.onset_bin.saturating_sub(4);
            let kl_hi = k.bin.min(bins.len().saturating_sub(1));
            let was_low = (kl_lo..=kl_hi).any(|b| {
                let obs = &bins[b];
                (obs.low_hp_mask & bit) != 0
                    || (is_cam_alive(bins, b, kl) && obs.hp_pct[kl] > 0 && obs.hp_pct[kl] < 25)
            });
            let survives_kill = is_cam_alive(bins, (k.bin + 1).min(bins.len().saturating_sub(1)), kl);
            if was_low && survives_kill {
                turnaround_mask |= bit;
            }
        }
    }
    ep.low_hp_turnaround = turnaround_mask != 0;
    ep.turnaround_killer_mask = turnaround_mask;
    let mut max_streak = 0u32;
    let mut streak_mask = 0u16;
    for (s, &cnt) in killer_counts.iter().enumerate() {
        if cnt > max_streak {
            max_streak = cnt;
        }
        if cnt >= 2 {
            streak_mask |= 1u16 << s;
        }
    }
    ep.max_killer_streak = max_streak;
    ep.streak_killer_mask = streak_mask;

    // 4. Classify episode size & concise 1-word micro-tag.
    let core_cnt = ep.core_mask.count_ones();
    let mut t0 = 0u32;
    let mut t1 = 0u32;
    for s in 0..SLOT_COUNT {
        if (ep.core_mask & (1u16 << s)) != 0 {
            if s < 6 {
                t0 += 1;
            } else {
                t1 += 1;
            }
        }
    }

    let boss_worthy = ep.is_boss_worthy();
    let patron_worthy = ep.is_patron_worthy();

    ep.class = if boss_worthy || patron_worthy || ep.urn_contested {
        EpisodeClass::Objective
    } else if core_cnt <= 2 {
        EpisodeClass::Solo1v1
    } else if core_cnt <= 4 {
        EpisodeClass::Skirmish
    } else {
        EpisodeClass::Teamfight
    };

    // True GANK requires:
    // 1) Uneven teams (t0 != t1, both > 0, total 3..=5),
    // 2) The outnumbered side takes real heat (kill or >=60% HP dmg), AND
    // 3) Either a 3v1/4v1 collapse OR geometric proof that an attacker roamed >=42m
    //    into the fight 5..14s before onset (never mislabels a normal 2v2 lane kill!).
    let is_real_gank = if (3..=5).contains(&core_cnt) && t0 != t1 && t0 > 0 && t1 > 0 {
        let (atk_is_t0, min_cnt, maj_cnt) = if t0 > t1 {
            (true, t1, t0)
        } else {
            (false, t0, t1)
        };
        let victim_mask = if atk_is_t0 {
            ep.core_mask & 0x0FC0
        } else {
            ep.core_mask & 0x003F
        };
        let atk_mask = if atk_is_t0 {
            ep.core_mask & 0x003F
        } else {
            ep.core_mask & 0x0FC0
        };
        let victim_killed = ep
            .kills
            .iter()
            .any(|k| (victim_mask & (1u16 << k.victim)) != 0);
        let victim_dmg: f32 = (0..SLOT_COUNT)
            .filter(|&s| (victim_mask & (1u16 << s)) != 0)
            .map(|s| ep.player_dmg[s])
            .sum();
        if !victim_killed && victim_dmg < 0.60 {
            false
        } else if min_cnt == 1 && maj_cnt >= 3 {
            true
        } else {
            has_roaming_attacker(bins, ep.onset_bin, victim_mask, atk_mask)
        }
    } else {
        false
    };

    let patron_contested_label = ep.patron_contested_bins >= 3 && ep.total_dmg >= 0.65;
    let ult_label_worthy = ep.ult_casts >= 2
        || (ep.ult_casts == 1
            && (ep.total_dmg >= 0.90 || ep.low_hp_duel_bins >= 3 || ep.peak_burst_dmg >= 0.65));

    ep.kind = if boss_worthy {
        CueKind::Boss
    } else if patron_worthy || patron_contested_label {
        CueKind::Patron
    } else if ep.urn_contested {
        CueKind::Urn
    } else if core_cnt <= 2 {
        CueKind::Solo1v1
    } else if is_real_gank {
        CueKind::Gank
    } else if core_cnt >= 5 {
        CueKind::Team
    } else if !ep.kills.is_empty() {
        CueKind::Kill
    } else if ult_label_worthy {
        CueKind::Ult
    } else {
        CueKind::Fight
    };

    // 5. Calibrated InterestScore + live Frame hooks.
    let n_kills = ep.kills.len() as u32;
    let kill_score = if n_kills > 0 {
        45.0 + 25.0 * (n_kills - 1) as f32
    } else {
        0.0
    };
    let streak_bonus = if ep.max_killer_streak >= 2 {
        10.0 * (ep.max_killer_streak - 1).min(3) as f32
    } else {
        0.0
    };
    let dmg_score = 32.0 * (1.0 + ep.total_dmg).ln();
    // Sharp 1.5s burst bonus: rewards sudden ambushes & wombo-combos over 12s of slow lane poke.
    let burst_score = if ep.peak_burst_dmg > 0.45 {
        (22.0 * (ep.peak_burst_dmg - 0.45)).min(20.0)
    } else {
        0.0
    };
    let size_score = match ep.class {
        EpisodeClass::Solo1v1 => 4.0,
        EpisodeClass::Skirmish => 8.0,
        EpisodeClass::Teamfight => 14.0 + 2.0 * core_cnt.saturating_sub(5) as f32,
        EpisodeClass::Objective => 12.0,
    };
    let dur_score = (1.2 * ep.hit_bins as f32).min(10.0);
    let boss_bonus = if ep.rejuv_active && ep.rejuv_slots != 0 {
        95.0
    } else if boss_worthy {
        60.0
    } else {
        0.0
    };
    let walker_bonus = if ep.walker_contested_bins >= 2 {
        if ep.walker_falling { 20.0 } else { 14.0 }
    } else {
        0.0
    };
    let patron_contest_bonus = if !patron_worthy && ep.patron_contested_bins >= 2 {
        22.0
    } else {
        0.0
    };
    let hook_score = boss_bonus
        + (if patron_worthy { 48.0 } else { 0.0 })
        + patron_contest_bonus
        + walker_bonus
        + (if ep.urn_contested { 28.0 } else { 0.0 })
        + 12.0 * (ep.ult_casts.min(3) as f32)
        + 8.0 * ((ep.low_hp_duel_bins as f32 / 4.0).min(1.5))
        + (if ep.low_hp_turnaround { 16.0 } else { 0.0 })
        + 14.0 * (ep.parry_count.min(2) as f32);

    ep.score = kill_score + streak_bonus + dmg_score + burst_score + size_score + dur_score + hook_score;
}

/// Returns true if any attacker in `atk_mask` was >= 42m (XZ) away from the victim's
/// fight position 5..14 seconds before `onset_bin` (proving a genuine roam/gank).
fn has_roaming_attacker(
    bins: &VecDeque<Observation>,
    onset_bin: usize,
    victim_mask: u16,
    atk_mask: u16,
) -> bool {
    if onset_bin < 20 || bins.is_empty() {
        return false;
    }
    // Find victim centroid near onset_bin.
    let mut vx = 0.0f32;
    let mut vz = 0.0f32;
    let mut vcnt = 0u32;
    let probe_lo = onset_bin.saturating_sub(4);
    let probe_hi = (onset_bin + 4).min(bins.len() - 1);
    for b in probe_lo..=probe_hi {
        let obs = &bins[b];
        if (obs.pos_valid & victim_mask) != 0 {
            for s in 0..SLOT_COUNT {
                if ((obs.pos_valid & victim_mask) & (1u16 << s)) != 0 {
                    vx += obs.positions[s][0];
                    vz += obs.positions[s][2];
                    vcnt += 1;
                }
            }
            if vcnt > 0 {
                break;
            }
        }
    }
    if vcnt == 0 {
        return false;
    }
    vx /= vcnt as f32;
    vz /= vcnt as f32;

    let roam_lo = onset_bin.saturating_sub(56); // 14s before onset
    let roam_hi = onset_bin.saturating_sub(20); // 5s before onset
    for b in (roam_lo..=roam_hi).step_by(4) {
        let obs = &bins[b];
        let valid_atk = obs.pos_valid & atk_mask;
        if valid_atk == 0 {
            continue;
        }
        for s in 0..SLOT_COUNT {
            if (valid_atk & (1u16 << s)) != 0 {
                let dx = obs.positions[s][0] - vx;
                let dz = obs.positions[s][2] - vz;
                if dx * dx + dz * dz >= 42.0 * 42.0 {
                    return true;
                }
            }
        }
    }
    false
}

fn find_matching_episode(episodes: &[Episode], core_mask: u16, cur_idx: usize) -> Option<usize> {
    episodes
        .iter()
        .enumerate()
        .filter(|(_, e)| (e.core_mask & core_mask) != 0 && cur_idx <= e.end_bin + 2)
        .max_by(|(_, a), (_, b)| {
            a.score
                .partial_cmp(&b.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

#[allow(clippy::too_many_arguments)]
fn select_best_camera(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    ep: &Episode,
    current_pov: Option<usize>,
    sticky_cam: Option<usize>,
    for_now: bool,
    now: Instant,
    radar: &RadarState,
) -> Option<(usize, f32)> {
    let fut_kills: Vec<EpKill> = ep
        .kills
        .iter()
        .copied()
        .filter(|k| k.bin >= cur_idx)
        .collect();
    let next_kill_bin = fut_kills.iter().map(|k| k.bin).min();

    let scan_lo = cur_idx.max(ep.onset_bin.saturating_sub(4)).max(ep.w_start);
    let scan_hi = ep
        .end_bin
        .min(ep.w_start + MAX_WIN_BINS - 1)
        .min(bins.len().saturating_sub(1));

    let mut total_fut_dmg = 0.0f32;
    if scan_lo <= scan_hi {
        for b in scan_lo..=scan_hi {
            total_fut_dmg += ep.bin_dmg[b - ep.w_start];
        }
    }

    let mut best: Option<(usize, f32)> = None;

    for cam in 0..SLOT_COUNT {
        if current_pov == Some(cam) || radar.is_dismissed(cam, now) {
            continue;
        }
        if !is_cam_alive(bins, cur_idx, cam) {
            continue;
        }
        // Reject dead-end cameras that die within 1.5s (unless fight ends earlier).
        if for_now && !cam_survives_now(bins, cur_idx, ep.end_bin, cam) {
            continue;
        }

        let mut cam_score = 0.0f32;
        let mut framed_kills = 0u32;
        let mut framed_next_kill = false;
        let mut framed_parry_pair = false;

        // 1. Kill framing & killer POV bonus & proportional post-kill survival penalty.
        for k in &fut_kills {
            let vm = view_mask(&bins[k.vis_bin], cam);
            let sees_v = (vm & (1u16 << k.victim)) != 0;
            let sees_k = k.killer.is_some_and(|kl| (vm & (1u16 << kl)) != 0);
            if sees_v {
                framed_kills += 1;
                let is_next = Some(k.bin) == next_kill_bin;
                if is_next {
                    framed_next_kill = true;
                    cam_score += 36.0;
                } else {
                    cam_score += 22.0;
                }
                if sees_k {
                    cam_score += 10.0;
                }
                if k.killer == Some(cam) {
                    cam_score += 8.0;
                }
                // Proportional penalty if camera dies within 2.0s (8 bins) after kill.
                let mut surv_post = 0u32;
                let check_hi = (k.bin + 12).min(bins.len().saturating_sub(1));
                for b in (k.bin + 1)..=check_hi {
                    if is_cam_alive(bins, b, cam) {
                        surv_post += 1;
                    } else {
                        break;
                    }
                }
                if cam == k.victim {
                    surv_post = 0;
                }
                if surv_post < 8 {
                    cam_score -= 24.0 * (1.0 - surv_post as f32 / 8.0);
                }
            } else if sees_k {
                cam_score += 6.0;
            }
        }

        // 1b. Parry highlight framing: prefer cameras seeing BOTH participants + defender POV (who punishes!).
        for &(pb, defender, victim_opt) in &ep.parry_events {
            if pb + 8 < cur_idx {
                continue;
            }
            let p_idx = pb.min(bins.len().saturating_sub(1));
            let vm = view_mask(&bins[p_idx], cam);
            let sees_def = (vm & (1u16 << defender)) != 0;
            let sees_vic = victim_opt.is_some_and(|v| (vm & (1u16 << v)) != 0);
            if sees_def && sees_vic {
                framed_parry_pair = true;
                cam_score += 18.0;
            } else if sees_def || sees_vic {
                cam_score += 6.0;
            }
            if cam == defender {
                cam_score += 10.0;
            } else if victim_opt == Some(cam) {
                cam_score -= 6.0;
            }
        }

        // 1c. Pop-off POV bonuses: low-HP turnaround killer & multikill streak killer.
        if (ep.turnaround_killer_mask & (1u16 << cam)) != 0 {
            cam_score += 10.0;
        }
        if (ep.streak_killer_mask & (1u16 << cam)) != 0 {
            cam_score += 12.0;
        }

        // 2. Continuous fight coverage across active combat bins + early framing bonus
        //    so clicking the cue shows live action immediately instead of an empty corridor
        //    or a fleeing player's back turned to the attacker.
        let mut framed_dmg = 0.0f32;
        let mut early_framed_bins = 0u32;
        let mut saw_ult = false;
        let early_hi = (cur_idx + 12).min(scan_hi);
        let self_bit = 1u16 << cam;
        if scan_lo <= scan_hi {
            for b in scan_lo..=scan_hi {
                let off = b - ep.w_start;
                let actors = ep.bin_actors[off];
                if actors == 0 {
                    continue;
                }
                if !is_cam_alive(bins, b, cam) {
                    cam_score -= 1.5;
                    continue;
                }
                let vm = view_mask(&bins[b], cam);
                if (vm & actors) != 0 {
                    let d = ep.bin_dmg[off];
                    framed_dmg += d;
                    let sees_other = (vm & actors & !self_bit) != 0;
                    if sees_other {
                        let core_seen = vm & ep.core_mask;
                        let cnt = core_seen.count_ones().max(1) as f32;
                        let both_teams = (core_seen & 0x003F) != 0 && (core_seen & 0x0FC0) != 0;
                        let team_mul = if both_teams { 1.35 } else { 1.0 };
                        cam_score += (1.0 + 3.5 * d) * (1.0 + 0.30 * (cnt - 1.0)) * team_mul;
                        if b <= early_hi {
                            early_framed_bins += 1;
                        }
                    } else {
                        // Turned away (only diagonal self-bit matched): strongly prefer a facing camera!
                        cam_score += 0.35 * (1.0 + 3.5 * d);
                    }
                    if ep.ult_players_mask != 0 && (vm & ep.ult_players_mask) != 0 {
                        saw_ult = true;
                    }
                }
            }
        }
        if early_framed_bins > 0 {
            cam_score += (early_framed_bins.min(6) as f32) * 2.0;
        }
        if saw_ult {
            cam_score += 6.0;
        }

        // 3. Minimum visibility floor so we never recommend a blind camera.
        let vis_ok = if !fut_kills.is_empty() {
            if framed_kills == 0 {
                false
            } else {
                if !framed_next_kill {
                    cam_score -= 15.0;
                }
                true
            }
        } else if total_fut_dmg > 0.0 {
            (framed_dmg >= 0.30 && framed_dmg >= 0.35 * total_fut_dmg)
                || (ep.parry_count >= 1
                    && (framed_parry_pair
                        || (framed_dmg >= 0.25 && framed_dmg >= 0.30 * total_fut_dmg)))
        } else if ep.is_boss_worthy() {
            (ep.boss_camera_slots() & self_bit) != 0
        } else if ep.is_patron_worthy() {
            (ep.patron_slots & self_bit) != 0
        } else {
            false
        };
        if !vis_ok {
            continue;
        }

        // 4. Stickiness bonus during Upcoming.
        if !for_now && sticky_cam == Some(cam) {
            cam_score += 18.0;
        }

        if best.is_none_or(|(_, bscore)| cam_score > bscore) {
            best = Some((cam, cam_score));
        }
    }

    best
}

#[allow(clippy::too_many_arguments)]
fn pick_best_candidate(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    cursor_tick: i32,
    episodes: &[Episode],
    cur_ctx: &CurrentCamCtx,
    current_pov: Option<usize>,
    sticky_cam: Option<usize>,
    for_upcoming: bool,
    now: Instant,
    radar: &RadarState,
) -> Option<(usize, usize)> {
    let p = &radar.params;
    let calm_mode = radar.mode == RadarMode::Calm;
    let since_left_bins = radar
        .recent_left_since_tick
        .map_or(usize::MAX, |t| ((cursor_tick - t).max(0) / STEP) as usize);
    let mut best: Option<(usize, usize, f32)> = None;

    for (idx, ep) in episodes.iter().enumerate() {
        if cur_idx > ep.end_bin || !ep.is_worthy(bins, cur_idx, p) {
            continue;
        }
        if let Some(pov) = current_pov
            && observer_already_frames_episode(bins, cur_idx, ep, pov)
        {
            continue;
        }
        // Anti-ping-pong bounce guard: do not yank the observer back to the exact fight
        // they just left within the last 15s while another fight is active (or right after
        // accepting a cue), unless it escalates to an objective or multi-kill.
        if since_left_bins < p.bounce_guard_bins && (ep.core_mask & radar.recent_left_mask) != 0 {
            let fut_kills = ep.future_kill_count(cur_idx);
            let recently_accepted = radar
                .last_accepted_cue_tick
                .is_some_and(|t| ((cursor_tick - t).max(0) / STEP) < p.bounce_guard_bins as i32);
            let allow_bounce = ep.is_emergency_objective()
                || (fut_kills >= 2 && cur_ctx.win_kills == 0 && !calm_mode)
                || (!cur_ctx.busy && !recently_accepted && fut_kills >= 1 && since_left_bins >= 12);
            if !allow_bounce {
                continue;
            }
        }
        if !beats_current(bins, cur_idx, ep, cur_ctx, for_upcoming, calm_mode, p) {
            continue;
        }
        let (up_anc, _) = ep.anchors(cur_idx);
        if up_anc > cur_idx + p.upcoming_lead_max {
            continue;
        }
        let Some((cam, _)) = select_best_camera(
            bins,
            cur_idx,
            ep,
            current_pov,
            sticky_cam,
            !for_upcoming,
            now,
            radar,
        ) else {
            continue;
        };
        if best.is_none_or(|(_, _, s)| ep.score > s) {
            best = Some((idx, cam, ep.score));
        }
    }

    best.map(|(idx, cam, _)| (idx, cam))
}

#[allow(clippy::too_many_arguments)]
fn pick_secondary(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    episodes: &[Episode],
    cur_ctx: &CurrentCamCtx,
    current_pov: Option<usize>,
    primary: ActiveCue,
    now: Instant,
    radar: &RadarState,
) -> Option<usize> {
    let p = &radar.params;
    let calm_mode = radar.mode == RadarMode::Calm;
    let mut best: Option<(usize, f32)> = None;
    for ep in episodes {
        if cur_idx > ep.end_bin
            || !ep.is_worthy(bins, cur_idx, p)
            || (ep.core_mask & primary.core_mask) != 0
        {
            continue;
        }
        if let Some(pov) = current_pov
            && observer_already_frames_episode(bins, cur_idx, ep, pov)
        {
            continue;
        }
        if !beats_current(bins, cur_idx, ep, cur_ctx, true, calm_mode, p) {
            continue;
        }
        let (up_anc, _) = ep.anchors(cur_idx);
        if up_anc > cur_idx + p.upcoming_lead_max {
            continue;
        }
        if let Some((cam, _)) =
            select_best_camera(bins, cur_idx, ep, current_pov, None, false, now, radar)
            && cam != primary.cam
            && best.is_none_or(|(_, s)| ep.score > s)
        {
            best = Some((cam, ep.score));
        }
    }
    best.map(|(cam, _)| cam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dlns::{Hit, Kill, Sample};

    fn make_obs(tick: i32, active: [bool; SLOT_COUNT], visible_groups: &[&[usize]]) -> Observation {
        let mut framed = [[false; SLOT_COUNT]; SLOT_COUNT];
        for i in 0..SLOT_COUNT {
            if active[i] {
                framed[i][i] = true;
            }
        }
        for grp in visible_groups {
            for &a in *grp {
                for &b in *grp {
                    if active[a] && active[b] {
                        framed[a][b] = true;
                    }
                }
            }
        }
        Observation {
            tick,
            clock: Some(tick as f64 / 64.0),
            arrived: Some(Instant::now()),
            grid: Some(Box::new(Sample {
                tick,
                active,
                framed,
                objective: [false; SLOT_COUNT],
            })),
            hits: Vec::new(),
            kills: Vec::new(),
            ult_mask: 0,
            low_hp_mask: 0,
            parry_mask: 0,
            parries: Vec::new(),
            positions: [[0.0; 3]; SLOT_COUNT],
            pos_valid: 0,
            midboss_hp_pct: u8::MAX,
            midboss_damage: 0,
            midboss_pit_slots: 0,
            midboss_pit_both_teams: false,
            rejuv_active: false,
            rejuv_slots: 0,
            patron_under_attack: false,
            patron_slots: 0,
            patron_contested_slots: 0,
            walker_contested_slots: 0,
            walker_falling: false,
            urn_slots: 0,
            hp_pct: [100; SLOT_COUNT],
        }
    }

    fn build_empty_stream(len: usize, groups: &[&[usize]]) -> VecDeque<Observation> {
        let mut bins = VecDeque::with_capacity(len);
        for i in 0..len {
            bins.push_back(make_obs(1001 + i as i32 * STEP, [true; SLOT_COUNT], groups));
        }
        bins
    }

    #[test]
    fn idle_observer_catches_solo_1v1_with_advance_warning_and_picks_killer_not_victim() {
        // Observer watches slot 0 (idle lane). Slots 2 & 8 have a 1v1 duel starting at bin 40,
        // with slot 2 killing slot 8 at bin 48 (slot 8 is dead on bin 48, alive through bin 47).
        let mut bins = build_empty_stream(120, &[&[0], &[2, 8]]);
        for b in 40..=47 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 180,
                max_hp: 1000,
            });
        }
        // Victim (slot 8) dies on bin 48 -> active[8] becomes false at bin 48!
        let kt = bins[48].tick;
        bins[48].kills.push(Kill {
            tick: kt,
            killer: 2,
            victim: 8,
        });
        for b in 48..120 {
            let g = bins[b].grid.as_mut().unwrap();
            g.active[8] = false;
            for c in 0..SLOT_COUNT {
                g.framed[c][8] = false;
                g.framed[8][c] = false;
            }
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut saw_headsup = false;
        let mut saw_prime_or_active = false;
        let mut chosen_slot = None;

        for cur in 16..=46 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(cue) = radar.primary {
                chosen_slot = Some(cue.slot);
                assert_eq!(cue.kind, CueKind::Solo1v1);
                if cue.phase == CuePhase::HeadsUp {
                    saw_headsup = true;
                } else {
                    saw_prime_or_active = true;
                }
            }
        }

        assert!(saw_headsup, "expected calm HeadsUp warning ahead of 1v1");
        assert!(saw_prime_or_active, "expected Prime/Active transition");
        assert_eq!(
            chosen_slot,
            Some(2),
            "must select surviving killer (slot 2), not dying victim (slot 8)"
        );
    }

    #[test]
    fn active_fight_on_observer_camera_suppresses_ordinary_offcamera_skirmish() {
        // Observer watches slot 0 fighting slot 6 (active kill fight!).
        // Meanwhile slots 2 & 8 have a single-kill 1v1 off-camera.
        let mut bins = build_empty_stream(120, &[&[0, 6], &[2, 8]]);
        for b in 20..=36 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 0,
                victim: 6,
                damage: 150,
                max_hp: 1000,
            });
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 150,
                max_hp: 1000,
            });
        }
        let kt = bins[34].tick;
        bins[34].kills.push(Kill {
            tick: kt,
            killer: 0,
            victim: 6,
        });
        bins[34].kills.push(Kill {
            tick: kt,
            killer: 2,
            victim: 8,
        });

        let mut radar = RadarState::default();
        let now = Instant::now();
        for cur in 18..=34 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            assert!(
                radar.primary.is_none(),
                "must NOT interrupt observer during their own kill fight (at bin {cur})"
            );
        }
    }

    #[test]
    fn diagonal_self_visibility_does_not_silence_offcamera_teamfight() {
        // Slot 0 took ONE poke hit from slot 7 at bin 20 and ran away (idle by bin 30).
        // Meanwhile slots 1,2,3 vs 7,8,9 erupt into a huge teamfight at bins 32..48 that slot 0 CANNOT see!
        let mut bins = build_empty_stream(120, &[&[0], &[1, 2, 3, 7, 8, 9]]);
        // At bin 20, slot 0 and slot 7 briefly traded one small poke.
        bins[20].grid.as_mut().unwrap().framed[0][7] = true;
        bins[20].grid.as_mut().unwrap().framed[7][0] = true;
        let t20 = bins[20].tick;
        bins[20].hits.push(Hit {
            tick: t20,
            attacker: 7,
            victim: 0,
            damage: 100,
            max_hp: 1000,
        });
        // Teamfight on slots 1,2,3 vs 7,8,9 (out of slot 0's FOV).
        for b in 32..=46 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 1,
                victim: 7,
                damage: 200,
                max_hp: 1000,
            });
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 200,
                max_hp: 1000,
            });
        }
        let kt = bins[44].tick;
        bins[44].kills.push(Kill {
            tick: kt,
            killer: 1,
            victim: 7,
        });

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut fired = false;
        for cur in 24..=42 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if radar.primary.is_some() {
                fired = true;
            }
        }
        assert!(
            fired,
            "observer seeing only themselves (diagonal bit) must NOT suppress unseen teamfight"
        );
    }

    #[test]
    fn contested_midboss_triggers_boss_cue_and_auto_resolves_on_switch() {
        let mut bins = build_empty_stream(120, &[&[0], &[3, 4, 9, 10]]);
        for b in 35..=50 {
            bins[b].midboss_pit_both_teams = true;
            bins[b].midboss_hp_pct = 70;
            bins[b].midboss_damage = 400;
            bins[b].midboss_pit_slots = (1u16 << 3) | (1u16 << 4) | (1u16 << 9) | (1u16 << 10);
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut cue_slot = None;
        for cur in 20..=36 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                assert_eq!(c.kind, CueKind::Boss);
                cue_slot = Some(c.slot);
                break;
            }
        }
        let target = cue_slot.expect("contested MidBoss must trigger BOSS cue");

        // Observer switches to another participant in the pit -> instant auto-resolve!
        let next_t = bins[37].tick;
        evaluate_step(&bins, 37, next_t, Some(target), now, &mut radar);
        assert!(
            radar.primary.is_none(),
            "switching to cued slot must immediately resolve the spotlight"
        );
    }

    #[test]
    fn stray_midboss_poke_does_not_trigger_boss_but_rejuvenator_drop_does() {
        // Case 1: Stray poke at 96% HP with no PvP must NEVER trigger BOSS!
        let mut poke_bins = build_empty_stream(120, &[&[0], &[3, 9]]);
        for b in 35..=40 {
            poke_bins[b].midboss_pit_both_teams = true;
            poke_bins[b].midboss_hp_pct = 96;
            poke_bins[b].midboss_damage = 250;
            poke_bins[b].midboss_pit_slots = (1u16 << 3) | (1u16 << 9);
        }
        let mut radar = RadarState::default();
        let now = Instant::now();
        for cur in 18..=40 {
            let t = poke_bins[cur].tick;
            evaluate_step(&poke_bins, cur, t, Some(0), now, &mut radar);
            assert!(
                radar.primary.is_none(),
                "stray MidBoss poke at 96% HP must NOT trigger BOSS (fired at bin {cur})"
            );
        }

        // Case 2: Rejuvenator crystal drop MUST trigger BOSS even without PvP hits yet!
        let mut rejuv_bins = build_empty_stream(120, &[&[0], &[3, 4, 9]]);
        for b in 40..=55 {
            rejuv_bins[b].rejuv_active = true;
            rejuv_bins[b].rejuv_slots = (1u16 << 3) | (1u16 << 4) | (1u16 << 9);
        }
        let mut rejuv_fired = None;
        for cur in 20..=42 {
            let t = rejuv_bins[cur].tick;
            evaluate_step(&rejuv_bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                rejuv_fired = Some(c.kind);
                break;
            }
        }
        assert_eq!(rejuv_fired, Some(CueKind::Boss), "Rejuvenator drop must trigger BOSS");
    }

    #[test]
    fn lane_2v2_kill_is_labeled_kill_not_gank_while_roaming_2v1_is_gank() {
        let now = Instant::now();

        // Case 1: Normal 2v2 lane fight (slots 1,2 vs 7,8) with a kill -> must be KILL, NEVER GANK!
        let mut lane_bins = build_empty_stream(140, &[&[0], &[1, 2, 7, 8]]);
        for b in 0..140 {
            lane_bins[b].pos_valid = (1 << 1) | (1 << 2) | (1 << 7) | (1 << 8);
            lane_bins[b].positions[1] = [10.0, 0.0, 10.0];
            lane_bins[b].positions[2] = [14.0, 0.0, 10.0];
            lane_bins[b].positions[7] = [10.0, 0.0, 22.0];
            lane_bins[b].positions[8] = [14.0, 0.0, 22.0];
        }
        for b in 60..=72 {
            let t = lane_bins[b].tick;
            lane_bins[b].hits.push(Hit { tick: t, attacker: 1, victim: 7, damage: 150, max_hp: 1000 });
            lane_bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 7, damage: 60, max_hp: 1000 });
            lane_bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 8, damage: 120, max_hp: 1000 });
            lane_bins[b].hits.push(Hit { tick: t, attacker: 8, victim: 2, damage: 100, max_hp: 1000 });
        }
        let kt = lane_bins[72].tick;
        lane_bins[72].kills.push(Kill { tick: kt, killer: 1, victim: 7 });
        let mut radar = RadarState::default();
        let mut lane_kind = None;
        for cur in 40..=70 {
            let t = lane_bins[cur].tick;
            evaluate_step(&lane_bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                lane_kind = Some(c.kind);
                break;
            }
        }
        assert_eq!(lane_kind, Some(CueKind::Kill), "2v2 lane kill must be KILL, not GANK");

        // Case 2: Genuine 2v1 roam gank (slot 2 roams from 65m away to collapse on slot 7 with slot 1) -> GANK!
        let mut gank_bins = build_empty_stream(140, &[&[0], &[1, 2, 7]]);
        for b in 0..140 {
            gank_bins[b].pos_valid = (1 << 1) | (1 << 2) | (1 << 7);
            gank_bins[b].positions[1] = [10.0, 0.0, 10.0];
            gank_bins[b].positions[7] = [10.0, 0.0, 20.0];
            // Slot 2 was 70m away at b <= 35, then roamed in by b = 60.
            let x2 = if b <= 35 { 80.0 } else { 15.0 };
            gank_bins[b].positions[2] = [x2, 0.0, 18.0];
        }
        for b in 60..=70 {
            let t = gank_bins[b].tick;
            gank_bins[b].hits.push(Hit { tick: t, attacker: 1, victim: 7, damage: 120, max_hp: 1000 });
            gank_bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 7, damage: 140, max_hp: 1000 });
        }
        let kt = gank_bins[70].tick;
        gank_bins[70].kills.push(Kill { tick: kt, killer: 2, victim: 7 });
        let mut radar2 = RadarState::default();
        let mut gank_kind = None;
        for cur in 40..=68 {
            let t = gank_bins[cur].tick;
            evaluate_step(&gank_bins, cur, t, Some(0), now, &mut radar2);
            if let Some(c) = radar2.primary {
                gank_kind = Some(c.kind);
                break;
            }
        }
        assert_eq!(gank_kind, Some(CueKind::Gank), "genuine roaming 2v1 must be GANK");
    }

    #[test]
    fn manual_dismiss_suppresses_slot_for_cooldown() {
        let mut bins = build_empty_stream(120, &[&[0], &[2, 8]]);
        for b in 36..=44 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 220,
                max_hp: 1000,
            });
        }
        let kt = bins[44].tick;
        bins[44].kills.push(Kill {
            tick: kt,
            killer: 2,
            victim: 8,
        });

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut fired_slot = None;
        for cur in 20..=35 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                fired_slot = Some(c.slot);
                break;
            }
        }
        let slot = fired_slot.expect("cue should fire");
        radar.dismiss_slot(slot, now);
        assert!(radar.primary.is_none());
        let t = bins[36].tick;
        evaluate_step(&bins, 36, t, Some(0), now, &mut radar);
        assert!(
            radar.primary.is_none_or(|c| c.slot != slot),
            "dismissed slot must stay quiet during 15s dismiss cooldown"
        );
    }

    #[test]
    fn parry_punish_triggers_nokill_1v1_and_picks_defender_not_stunned_victim() {
        use crate::dlns::live::ParryEvent;

        // Observer watches idle slot 0. At bin 40, slot 2 parries slot 8's melee and punishes
        // for 70% HP in 3 heavy hits (no kill — slot 8 barely escapes!).
        // Without parry this would be rejected (< 1.15 HP dmg and < 5 hit bins),
        // WITH parry it must trigger AND pick defender (slot 2), NOT stunned victim (slot 8)!
        let mut bins = build_empty_stream(120, &[&[0], &[2, 8]]);
        for b in 0..120 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        bins[40].parry_mask = (1u16 << 2) | (1u16 << 8);
        bins[40].parries.push(ParryEvent {
            defender: 2,
            victim: Some(8),
            reflected: false,
        });
        for b in [42, 45, 48] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 250,
                max_hp: 1000,
            });
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut fired_slot = None;
        let mut saw_before_parry = false;
        for cur in 16..=46 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                fired_slot = Some(c.slot);
                if cur < 40 {
                    saw_before_parry = true;
                }
            }
        }
        assert!(saw_before_parry, "parry onset must warn observer ahead of the parry");
        assert_eq!(
            fired_slot,
            Some(2),
            "must pick defender POV (slot 2), not stunned melee victim (slot 8)"
        );
    }

    #[test]
    fn sharp_burst_dps_triggers_and_outranks_slow_lane_poke() {
        // Fight A (slots 2 & 8): 95% HP sudden burst in 1.0s (4 bins), no kill.
        // Fight B (slots 3 & 9): 100% HP slow poke spread over 10 seconds (20 bins), no kill.
        let mut bins = build_empty_stream(140, &[&[0], &[2, 8], &[3, 9]]);
        for b in 0..140 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 50..=53 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 240,
                max_hp: 1000,
            });
        }
        for b in (36..=74).step_by(2) {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 3,
                victim: 9,
                damage: 50,
                max_hp: 1000,
            });
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut burst_cam = None;
        for cur in 20..=52 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                if c.slot == 2 || c.slot == 8 {
                    burst_cam = Some(c.slot);
                }
            }
        }
        assert!(
            burst_cam.is_some(),
            "sharp 96% HP burst in 1.0s must trigger and beat slow 10s lane poke"
        );
    }

    #[test]
    fn low_hp_turnaround_kill_boosts_score_and_prefers_turnaround_killer_pov() {
        // Slot 2 gets dropped to 14% HP by slot 8, then turns around and kills slot 8 while surviving.
        // Slot 3 is a passive teammate watching both; turnaround killer (slot 2) must be chosen and score higher.
        let mut bins = build_empty_stream(120, &[&[0], &[2, 3, 8]]);
        for b in 0..120 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 36..=40 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 8,
                victim: 2,
                damage: 170,
                max_hp: 1000,
            });
        }
        for b in 41..=45 {
            bins[b].hp_pct[2] = 14;
            bins[b].low_hp_mask |= 1u16 << 2;
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 210,
                max_hp: 1000,
            });
        }
        let kt = bins[45].tick;
        bins[45].kills.push(Kill {
            tick: kt,
            killer: 2,
            victim: 8,
        });
        for b in 45..120 {
            let g = bins[b].grid.as_mut().unwrap();
            g.active[8] = false;
            for c in 0..SLOT_COUNT {
                g.framed[c][8] = false;
                g.framed[8][c] = false;
            }
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut chosen = None;
        let mut turnaround_score = 0.0f32;
        for cur in 18..=44 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                chosen = Some(c.slot);
                turnaround_score = turnaround_score.max(c.score);
            }
        }
        assert_eq!(chosen, Some(2), "must pick low-HP turnaround killer POV (slot 2)");
        assert!(
            turnaround_score >= 95.0,
            "low-HP turnaround kill must receive significant score boost, got {turnaround_score}"
        );
    }

    #[test]
    fn clutch_low_hp_1v1_survival_triggers_without_kill() {
        // Intense 1v1 between slot 2 & slot 8: 92% total HP traded, slot 2 drops <25% HP for 1.5s,
        // both barely survive (no kill). Must trigger Solo1v1!
        let mut bins = build_empty_stream(120, &[&[0], &[2, 8]]);
        for b in 0..120 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 40..=45 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 8,
                victim: 2,
                damage: 110,
                max_hp: 1000,
            });
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 50,
                max_hp: 1000,
            });
            if b >= 42 {
                bins[b].low_hp_mask |= 1u16 << 2;
                bins[b].hp_pct[2] = 15;
            }
        }
        bins[46].low_hp_mask |= 1u16 << 2;
        bins[46].hp_pct[2] = 12;

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut kind = None;
        for cur in 18..=44 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                kind = Some(c.kind);
                break;
            }
        }
        assert_eq!(
            kind,
            Some(CueKind::Solo1v1),
            "clutch low-HP 1v1 must trigger even without a kill"
        );
    }

    #[test]
    fn multikill_chain_holds_active_without_dropping_or_picking_dying_camera() {
        // Slot 2 kills slot 8 at bin 44, then kills slot 9 at bin 54 (Double Kill!).
        // Slot 3 watches early but dies at bin 41 (right after Prime starts).
        // Radar must stay continuously lit between Kill 1 and Kill 2 on surviving streak killer (slot 2)!
        let mut bins = build_empty_stream(120, &[&[0], &[2, 3, 8, 9]]);
        for b in 36..=44 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 8, damage: 130, max_hp: 1000 });
            if b <= 40 {
                bins[b].hits.push(Hit { tick: t, attacker: 8, victim: 3, damage: 220, max_hp: 1000 });
            }
        }
        // Slot 3 dies at bin 41, slot 8 dies at bin 44, slot 9 dies at bin 54.
        for b in 41..120 {
            let g = bins[b].grid.as_mut().unwrap();
            g.active[3] = false;
            for c in 0..SLOT_COUNT {
                g.framed[c][3] = false;
                g.framed[3][c] = false;
            }
        }
        let kt1 = bins[44].tick;
        bins[44].kills.push(Kill { tick: kt1, killer: 2, victim: 8 });
        for b in 44..120 {
            let g = bins[b].grid.as_mut().unwrap();
            g.active[8] = false;
            for c in 0..SLOT_COUNT {
                g.framed[c][8] = false;
                g.framed[8][c] = false;
            }
        }
        for b in 47..=54 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 9, damage: 150, max_hp: 1000 });
        }
        let kt2 = bins[54].tick;
        bins[54].kills.push(Kill { tick: kt2, killer: 2, victim: 9 });
        for b in 54..120 {
            let g = bins[b].grid.as_mut().unwrap();
            g.active[9] = false;
            for c in 0..SLOT_COUNT {
                g.framed[c][9] = false;
                g.framed[9][c] = false;
            }
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut active_between_kills = true;
        let mut saw_between = false;
        for cur in 16..=53 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if (44..=52).contains(&cur) {
                saw_between = true;
                let Some(c) = radar.primary else {
                    active_between_kills = false;
                    continue;
                };
                assert_eq!(c.slot, 2, "must stay locked on surviving double-kill POV (slot 2) at bin {cur}");
            }
        }
        assert!(saw_between && active_between_kills, "Active cue must hold continuously between Kill 1 and Kill 2");
    }

    #[test]
    fn contested_walker_triggers_with_pvp_while_solo_splitpush_stays_silent() {
        let now = Instant::now();

        // Case 1: Empty Walker pressure (no PvP hits at all) must NEVER trigger!
        let mut empty_bins = build_empty_stream(120, &[&[0], &[2, 8]]);
        for b in 0..120 {
            empty_bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 40..=55 {
            empty_bins[b].walker_contested_slots = (1u16 << 2) | (1u16 << 8);
            empty_bins[b].walker_falling = true;
        }
        let mut radar1 = RadarState::default();
        for cur in 18..=50 {
            let t = empty_bins[cur].tick;
            evaluate_step(&empty_bins, cur, t, Some(0), now, &mut radar1);
            assert!(
                radar1.primary.is_none(),
                "Walker pressure with 0 PvP must NEVER trigger (fired at bin {cur})"
            );
        }

        // Case 2: Contested falling Walker WITH defenders & real PvP trade (75% HP, no kill) MUST trigger!
        let mut contest_bins = build_empty_stream(120, &[&[0], &[2, 3, 8, 9]]);
        for b in 0..120 {
            contest_bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 40..=48 {
            contest_bins[b].walker_contested_slots = (1u16 << 2) | (1u16 << 3) | (1u16 << 8) | (1u16 << 9);
            contest_bins[b].walker_falling = true;
            if b % 2 == 0 {
                let t = contest_bins[b].tick;
                contest_bins[b].hits.push(Hit {
                    tick: t,
                    attacker: 2,
                    victim: 8,
                    damage: 160,
                    max_hp: 1000,
                });
            }
        }
        let mut radar2 = RadarState::default();
        let mut fired = false;
        for cur in 18..=46 {
            let t = contest_bins[cur].tick;
            evaluate_step(&contest_bins, cur, t, Some(0), now, &mut radar2);
            if radar2.primary.is_some() {
                fired = true;
                break;
            }
        }
        assert!(fired, "contested falling Walker fight with PvP must trigger");
    }

    #[test]
    fn reload_lull_in_live_fight_does_not_pingpong_to_second_fight() {
        let mut bins = build_empty_stream(120, &[&[0, 6], &[2, 8]]);
        for b in 0..120 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in [20, 22, 24, 26] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 0,
                victim: 6,
                damage: 160,
                max_hp: 1000,
            });
        }
        // 3.75s reload/cover lull (gap = 15 bins <= 16), then resumes and kills at bin 48
        for b in [41, 43, 46, 48] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 0,
                victim: 6,
                damage: 180,
                max_hp: 1000,
            });
        }
        let kt = bins[48].tick;
        bins[48].kills.push(Kill {
            tick: kt,
            killer: 0,
            victim: 6,
        });
        // Simultaneous Fight B during Fight A's reload pause
        for b in [30, 32, 34, 36, 38, 40, 42] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 210,
                max_hp: 1000,
            });
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        for cur in 20..=50 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            assert!(
                radar.primary.is_none(),
                "must NOT pull observer off Fight A during 4.5s reload lull (fired {:?} at bin {cur})",
                radar.primary
            );
        }
    }

    #[test]
    fn switching_between_two_fights_enforces_dwell_and_blocks_pingpong_bounce() {
        let mut bins = build_empty_stream(140, &[&[0, 6], &[2, 8]]);
        for b in 0..140 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in [16, 18, 20, 22, 32, 34, 36, 38, 40, 42] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 0,
                victim: 6,
                damage: 220,
                max_hp: 1000,
            });
        }
        let kt = bins[42].tick;
        bins[42].kills.push(Kill {
            tick: kt,
            killer: 0,
            victim: 6,
        });
        for b in [26, 28, 30, 44, 46, 48] {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 200,
                max_hp: 1000,
            });
        }

        let mut radar = RadarState::default();
        let now = Instant::now();
        for cur in 16..=46 {
            let pov = if cur < 24 { 0 } else { 2 };
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(pov), now, &mut radar);
            if cur >= 24 {
                assert!(
                    radar.primary.is_none_or(|c| c.slot != 0 && c.slot != 6),
                    "must NOT bounce observer back to Fight A right after switching to Fight B (bin {cur}, cue={:?})",
                    radar.primary
                );
            }
        }
    }

    #[test]
    fn single_stray_ult_does_not_trigger_while_double_ult_or_heavy_ult_does() {
        let now = Instant::now();

        // Case 1: 1 stray ult (even repeating across 3 bins!) + light 60% poke -> must NOT trigger!
        let mut stray_bins = build_empty_stream(120, &[&[0], &[2, 3, 8, 9]]);
        for b in 0..120 {
            stray_bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        for b in 40..=42 {
            // Same hero (slot 2) ult active across 3 bins must NOT double-count as 3 ults!
            stray_bins[b].ult_mask = 1u16 << 2;
        }
        for b in [40, 42, 44, 46] {
            let t = stray_bins[b].tick;
            stray_bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 150,
                max_hp: 1000,
            });
        }
        let mut radar1 = RadarState::default();
        for cur in 18..=46 {
            let t = stray_bins[cur].tick;
            evaluate_step(&stray_bins, cur, t, Some(0), now, &mut radar1);
            assert!(
                radar1.primary.is_none(),
                "1 hero's stray ult during 60% poke must NOT trigger ULT (fired at bin {cur})"
            );
        }

        // Case 2: 2 DISTINCT heroes popping ults in a 2v2 skirmish with 70% dmg -> MUST trigger ULT!
        let mut double_ult_bins = build_empty_stream(120, &[&[0], &[2, 3, 8, 9]]);
        for b in 0..120 {
            double_ult_bins[b].clock = Some(600.0 + b as f64 * 0.25);
        }
        double_ult_bins[40].ult_mask = 1u16 << 2;
        double_ult_bins[42].ult_mask = 1u16 << 8;
        for b in [40, 42, 44, 46] {
            let t = double_ult_bins[b].tick;
            double_ult_bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 8, damage: 120, max_hp: 1000 });
            double_ult_bins[b].hits.push(Hit { tick: t, attacker: 8, victim: 3, damage: 80, max_hp: 1000 });
        }
        let mut radar2 = RadarState::default();
        let mut kind = None;
        for cur in 18..=45 {
            let t = double_ult_bins[cur].tick;
            evaluate_step(&double_ult_bins, cur, t, Some(0), now, &mut radar2);
            if let Some(c) = radar2.primary {
                kind = Some(c.kind);
                break;
            }
        }
        assert_eq!(kind, Some(CueKind::Ult), "2 distinct heroes ulting in skirmish must trigger ULT");
    }

    #[test]
    fn turned_away_fleeing_camera_loses_to_facing_attacker_camera() {
        // No-kill 1v1 chase: slot 2 shoots slot 8 in the back while slot 8 runs away staring at a wall!
        // framed[2][8] == true (attacker sees victim), framed[8][2] == false (victim turned away).
        let mut bins = build_empty_stream(120, &[&[0]]);
        for b in 0..120 {
            bins[b].clock = Some(600.0 + b as f64 * 0.25);
            let g = bins[b].grid.as_mut().unwrap();
            g.framed[2][8] = true;
            g.framed[8][2] = false;
        }
        for b in 40..=48 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit {
                tick: t,
                attacker: 2,
                victim: 8,
                damage: 160,
                max_hp: 1000,
            });
        }
        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut chosen = None;
        for cur in 18..=45 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                chosen = Some(c.slot);
                break;
            }
        }
        assert_eq!(
            chosen,
            Some(2),
            "facing attacker (slot 2) must decisively beat fleeing turned-away camera (slot 8)"
        );
    }

    #[test]
    fn street_brawl_3v3_slots_work_cleanly() {
        // 3v3 Street Brawl uses slots 0..=2 (Team 2) vs 6..=8 (Team 3); slots 3..=5 and 9..=11 are inactive.
        let mut active = [false; SLOT_COUNT];
        for s in [0, 1, 2, 6, 7, 8] {
            active[s] = true;
        }
        let mut bins = VecDeque::with_capacity(120);
        for i in 0..120 {
            let mut obs = make_obs(1001 + i as i32 * STEP, active, &[&[0], &[1, 2, 6, 7, 8]]);
            obs.clock = Some(300.0 + i as f64 * 0.25);
            bins.push_back(obs);
        }
        for b in 40..=48 {
            let t = bins[b].tick;
            bins[b].hits.push(Hit { tick: t, attacker: 1, victim: 6, damage: 150, max_hp: 1000 });
            bins[b].hits.push(Hit { tick: t, attacker: 1, victim: 7, damage: 60, max_hp: 1000 });
            bins[b].hits.push(Hit { tick: t, attacker: 2, victim: 7, damage: 140, max_hp: 1000 });
            bins[b].hits.push(Hit { tick: t, attacker: 8, victim: 2, damage: 120, max_hp: 1000 });
        }
        let kt = bins[48].tick;
        bins[48].kills.push(Kill { tick: kt, killer: 1, victim: 6 });

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut cue = None;
        for cur in 18..=46 {
            let t = bins[cur].tick;
            evaluate_step(&bins, cur, t, Some(0), now, &mut radar);
            if let Some(c) = radar.primary {
                cue = Some(c);
                break;
            }
        }
        let c = cue.expect("3v3 teamfight must fire cleanly");
        assert_eq!(c.kind, CueKind::Team);
        assert!(
            matches!(c.slot, 1 | 2 | 6 | 7 | 8),
            "must select an active 3v3 slot, got {}",
            c.slot
        );
    }

    #[test]
    #[ignore = "Offline 18-match DLNS benchmark; set DM_DLNS_FIXTURES to fixture directory"]
    fn verify_rust_radar_on_18_dlns_matches() {
        let dir_raw = std::env::var_os("DM_DLNS_FIXTURES")
            .expect("set DM_DLNS_FIXTURES to the 18-match DLNS fixture directory");
        let dir = std::path::Path::new(&dir_raw);
        let mut fixtures: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .expect("fixture dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "fixture"))
            .collect();
        fixtures.sort();
        assert_eq!(fixtures.len(), 18, "expected 18 DLNS fixtures");

        for mode in [RadarMode::Balanced, RadarMode::Calm] {
            let mut total_now_cues = 0usize;
            let mut total_interrupts = 0usize;
            let mut total_idle_missed = 0usize;
            let mut total_idle_caught = 0usize;
            let mut total_all_missed = 0usize;
            let mut total_all_caught = 0usize;
            // Closed-loop simulation (observer follows every Prime cue) to catch ping-ponging!
            let mut cl_switches = 0usize;
            let mut cl_rapid_8s = 0usize;
            let mut cl_pingpong_18s = 0usize;
            let mut cl_lull_abandon_kills = 0usize;
            let mut total_precise = 0usize;
            let mut warn_bins: Vec<usize> = Vec::new();
            let now = Instant::now();

            for fp in &fixtures {
                let pp = fp.with_extension("paired");
                let fx: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(fp).unwrap()).unwrap();
                let frames = fx["frames"].as_array().unwrap();
                let n = frames.len();
                let mut bins: VecDeque<Observation> = VecDeque::with_capacity(n);
                for (i, row) in frames.iter().enumerate() {
                    let arr = row.as_array().unwrap();
                    let act_mask = arr[0].as_u64().unwrap() as u16;
                    let views = arr[1].as_array().unwrap();
                    let obj_mask = arr[2].as_u64().unwrap() as u16;
                    let mut active = [false; SLOT_COUNT];
                    let mut framed = [[false; SLOT_COUNT]; SLOT_COUNT];
                    let mut objective = [false; SLOT_COUNT];
                    for c in 0..SLOT_COUNT {
                        active[c] = (act_mask & (1 << c)) != 0;
                        objective[c] = (obj_mask & (1 << c)) != 0;
                        let vm = views[c].as_u64().unwrap() as u16;
                        for s in 0..SLOT_COUNT {
                            framed[c][s] = (vm & (1 << s)) != 0;
                        }
                    }
                    bins.push_back(Observation {
                        tick: 1 + (i as i32) * STEP,
                        clock: Some(i as f64 * 0.25),
                        arrived: Some(now),
                        grid: Some(Box::new(Sample {
                            tick: 1 + (i as i32) * STEP,
                            active,
                            framed,
                            objective,
                        })),
                        hits: Vec::new(),
                        kills: Vec::new(),
                        ult_mask: 0,
                        low_hp_mask: 0,
                        parry_mask: 0,
                        parries: Vec::new(),
                        positions: [[0.0; 3]; SLOT_COUNT],
                        pos_valid: 0,
                        midboss_hp_pct: u8::MAX,
                        midboss_damage: 0,
                        midboss_pit_slots: 0,
                        midboss_pit_both_teams: false,
                        rejuv_active: false,
                        rejuv_slots: 0,
                        patron_under_attack: false,
                        patron_slots: 0,
                        patron_contested_slots: 0,
                        walker_contested_slots: 0,
                        walker_falling: false,
                        urn_slots: 0,
                        hp_pct: [100; SLOT_COUNT],
                    });
                }
                for h in fx["hits"].as_array().unwrap() {
                    let arr = h.as_array().unwrap();
                    let t = arr[0].as_i64().unwrap() as i32;
                    let a = arr[1].as_i64().unwrap();
                    let v = arr[2].as_i64().unwrap();
                    let dmg = arr[3].as_i64().unwrap() as i32;
                    let mhp = arr[4].as_i64().unwrap() as i32;
                    if dmg > 0 && mhp > 0 && (0..12).contains(&a) && (0..12).contains(&v) && a != v {
                        let b = ((t - 1).max(0) / STEP) as usize;
                        if b < n {
                            bins[b].hits.push(Hit {
                                tick: t,
                                attacker: a as usize,
                                victim: v as usize,
                                damage: dmg,
                                max_hp: mhp,
                            });
                        }
                    }
                }
                let mut raw_kills = Vec::new();
                for k in fx["kills"].as_array().unwrap() {
                    let arr = k.as_array().unwrap();
                    let t = arr[0].as_i64().unwrap() as i32;
                    let kl = arr[1].as_i64().unwrap();
                    let v = arr[2].as_i64().unwrap();
                    if (0..12).contains(&v) {
                        let b = ((t - 2).max(0) / STEP) as usize;
                        if b < n {
                            let killer = if (0..12).contains(&kl) {
                                kl as usize
                            } else {
                                SLOT_COUNT
                            };
                            bins[b].kills.push(Kill {
                                tick: t,
                                killer,
                                victim: v as usize,
                            });
                            raw_kills.push((b, v as usize));
                        }
                    }
                }

                let paired_text = std::fs::read_to_string(&pp).unwrap();
                let mut program: Vec<usize> = vec![0; n];
                for line in paired_text.lines().skip(1) {
                    let cols: Vec<&str> = line.split(',').collect();
                    if cols.len() >= 2 {
                        let tick: i32 = cols[0].parse().unwrap_or(0);
                        let prog: usize = cols[1].parse().unwrap_or(0);
                        let b = ((tick - 1).max(0) / STEP) as usize;
                        if b < n {
                            program[b] = prog;
                        }
                    }
                }

                let mut radar = RadarState::default();
                if mode == RadarMode::Calm {
                    radar.toggle_mode();
                }
                radar.params.lead_bins = 80; // exact 20s parity check
                let mut prev_phase: Option<CuePhase> = None;
                let mut up_start: Option<usize> = None;
                let mut cue_on_bin: Vec<Option<(usize, CuePhase)>> = vec![None; n];

                for b in 0..n {
                    let paused = frames[b].as_array().unwrap()[3].as_bool().unwrap_or(false);
                    if paused || program[b] == 0 {
                        radar.finish_active(bins[b].tick, "test_pause");
                        prev_phase = None;
                        up_start = None;
                        continue;
                    }
                    let pov = program[b] - 1;
                    let tick = bins[b].tick;
                    evaluate_step(&bins, b, tick, Some(pov), now, &mut radar);
                    if let Some(c) = radar.primary {
                        cue_on_bin[b] = Some((c.slot, c.phase));
                        let is_now = matches!(c.phase, CuePhase::Prime | CuePhase::Active);
                        let was_now = matches!(prev_phase, Some(CuePhase::Prime | CuePhase::Active));
                        if c.phase == CuePhase::HeadsUp && up_start.is_none() {
                            up_start = Some(b);
                        }
                        if is_now && !was_now {
                            total_now_cues += 1;
                            let wb = up_start.map_or(0, |s| b.saturating_sub(s));
                            warn_bins.push(wb);
                            // Check interrupt: observer already in fight (>=22% dmg or kill in +-2s)
                            let (d_cur, k_cur) =
                                cam_range_combat(&bins, b.saturating_sub(8), b + 8, pov);
                            if k_cur > 0 || d_cur >= 0.22 {
                                total_interrupts += 1;
                            }
                            // Check precision: kill or >=50% dmg on recommended cam in [b..b+36]
                            let (d_rec, k_rec) = cam_range_combat(&bins, b, b + 36, c.slot);
                            if k_rec > 0 || d_rec >= 0.50 {
                                total_precise += 1;
                            }
                        }
                        prev_phase = Some(c.phase);
                    } else {
                        prev_phase = None;
                        up_start = None;
                    }
                }

                // Evaluate missed filmable kills & idle missed kills
                for &(kb, victim) in &raw_kills {
                    let paused = frames[kb].as_array().unwrap()[3].as_bool().unwrap_or(false);
                    if paused || program[kb] == 0 {
                        continue;
                    }
                    let pov = program[kb] - 1;
                    let seen_by_prog = (kb.saturating_sub(2)..=kb)
                        .any(|i| (view_mask(&bins[i], pov) & (1u16 << victim)) != 0);
                    if seen_by_prog {
                        continue;
                    }
                    let filmable = (0..SLOT_COUNT)
                        .any(|c| c != pov && (view_mask(&bins[kb], c) & (1u16 << victim)) != 0);
                    if !filmable {
                        continue;
                    }
                    total_all_missed += 1;
                    let caught = (kb.saturating_sub(40)..=kb).any(|i| {
                        cue_on_bin[i].is_some_and(|(cam, _)| {
                            (view_mask(&bins[kb], cam) & (1u16 << victim)) != 0
                        })
                    });
                    if caught {
                        total_all_caught += 1;
                    }
                    let (d_idle, k_idle) =
                        cam_range_combat(&bins, kb.saturating_sub(12), kb + 4, pov);
                    if k_idle == 0 && d_idle < 0.20 {
                        total_idle_missed += 1;
                        if caught {
                            total_idle_caught += 1;
                        }
                    }
                }

                // Closed-loop simulation: observer clicks every Prime cue 1s after it lights up.
                let mut cl_radar = RadarState::default();
                if mode == RadarMode::Calm {
                    cl_radar.toggle_mode();
                }
                cl_radar.params.lead_bins = 80;
                let mut cl_pov: usize = 0;
                let mut cl_prime_at: Option<(usize, usize)> = None;
                let mut cl_history: Vec<(usize, usize, usize)> = Vec::new();
                for b in 0..n {
                    let paused = frames[b].as_array().unwrap()[3].as_bool().unwrap_or(false);
                    if paused {
                        cl_radar.finish_active(bins[b].tick, "test_pause");
                        cl_prime_at = None;
                        continue;
                    }
                    let tick = bins[b].tick;
                    evaluate_step(&bins, b, tick, Some(cl_pov), now, &mut cl_radar);
                    if let Some(c) = cl_radar.primary
                        && matches!(c.phase, CuePhase::Prime | CuePhase::Active)
                    {
                        match cl_prime_at {
                            Some((cam, since_b)) if cam == c.slot && b >= since_b + 4 => {
                                let prev = cl_pov;
                                cl_pov = c.slot;
                                cl_radar.accept_active(tick);
                                cl_switches += 1;
                                if let Some(&(last_b, last_from, _)) = cl_history.last() {
                                    if b.saturating_sub(last_b) <= 32 {
                                        cl_rapid_8s += 1;
                                    }
                                    if b.saturating_sub(last_b) <= 72 && cl_pov == last_from {
                                        cl_pingpong_18s += 1;
                                    }
                                }
                                let (_, abandoned_kills) = cam_range_combat(&bins, b, b + 32, prev);
                                if abandoned_kills > 0 {
                                    cl_lull_abandon_kills += 1;
                                }
                                cl_history.push((b, prev, cl_pov));
                                cl_prime_at = None;
                            }
                            Some((cam, _)) if cam == c.slot => {}
                            _ => {
                                cl_prime_at = Some((c.slot, b));
                            }
                        }
                    } else {
                        cl_prime_at = None;
                    }
                }
            }

            warn_bins.sort_unstable();
            let med_warn = warn_bins.get(warn_bins.len() / 2).copied().unwrap_or(0) as f32 * 0.25;
            let cues_per_match = total_now_cues as f32 / 18.0;
            let interrupt_pct = total_interrupts as f32 * 100.0 / total_now_cues.max(1) as f32;
            let precision_pct = total_precise as f32 * 100.0 / total_now_cues.max(1) as f32;
            let idle_recall = total_idle_caught as f32 * 100.0 / total_idle_missed.max(1) as f32;
            let all_recall = total_all_caught as f32 * 100.0 / total_all_missed.max(1) as f32;

            println!(
                "RUST 18-MATCH RADAR [{}]: cues/match={cues_per_match:.2} ({total_now_cues}), \
                 interrupt={interrupt_pct:.1}% ({total_interrupts}), \
                 precision={precision_pct:.1}% ({total_precise}), \
                 med_warn={med_warn:.2}s, \
                 idle_missed_kills={total_idle_caught}/{total_idle_missed} ({idle_recall:.1}%), \
                 all_missed_kills={total_all_caught}/{total_all_missed} ({all_recall:.1}%) | \
                 CLOSED-LOOP: switches={cl_switches} ({:.2}/m), rapid<=8s={cl_rapid_8s}, \
                 pingpong<=18s={cl_pingpong_18s}, abandoned_kill<=8s={cl_lull_abandon_kills}",
                mode.label(),
                cl_switches as f32 / 18.0
            );
            assert!(cues_per_match <= 20.0, "cues/match too high: {cues_per_match}");
            if mode == RadarMode::Calm {
                assert_eq!(total_interrupts, 0, "Calm mode must have 0.0% active-fight interrupts");
            } else {
                assert!(interrupt_pct <= 12.0, "interrupt rate too high: {interrupt_pct}%");
            }
            assert!(precision_pct >= 95.0, "precision too low: {precision_pct}%");
            assert!(idle_recall >= 75.0, "idle missed kill recall too low: {idle_recall}%");
        }
    }

    #[test]
    #[ignore = "Offline E2E audit of Tap + BVH + live Frame hooks; set DM_DEMO_FILE to a .dem replay"]
    fn audit_live_tap_and_hooks_on_real_demo() {
        let dem_raw = std::env::var_os("DM_DEMO_FILE")
            .expect("set DM_DEMO_FILE to a local Deadlock .dem replay");
        let dem = std::path::Path::new(&dem_raw);
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let loaded = crate::map_vpk::load_or_build_map(&assets).expect("load map");
        let clip = crate::camera_clip::CameraClip::from_triangles(loaded.collision_tris);

        let (tx, rx) = std::sync::mpsc::sync_channel(512);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = std::sync::Arc::clone(&stop);
        let dem_bg = dem.to_path_buf();
        let handle = std::thread::spawn(move || {
            crate::ingest::stream_demo_observed(&dem_bg, tx, stop_bg, Some(clip))
                .expect("stream demo");
        });

        let mut bins: VecDeque<Observation> = VecDeque::new();
        let mut grid_ok = 0usize;
        let mut total_hits = 0usize;
        let mut total_kills = 0usize;
        let mut ult_bins = 0usize;
        let mut low_hp_bins = 0usize;
        let mut parry_bins = 0usize;
        let mut parry_events_total = 0usize;
        let mut parry_deflected_ticks = 0usize;
        let mut parry_reflected_ticks = 0usize;
        let mut parry_unspec_ticks = 0usize;
        let mut parry_parried_by_ticks = 0usize;
        let mut walker_contested_bins = 0usize;
        let mut patron_contested_bins = 0usize;
        let mut midboss_dmg_bins = 0usize;
        let mut midboss_both_bins = 0usize;
        let mut rejuv_bins = 0usize;
        let mut patron_bins = 0usize;
        let mut urn_bins = 0usize;

        while let Ok(msg) = rx.recv() {
            if let crate::ingest::Message::Frame(frame, obs_opt) = msg {
                for p in &frame.players {
                    if p.animation.parried_by.is_some() {
                        parry_parried_by_ticks += 1;
                    }
                    if let Some(g) = p.animation.guard
                        && let Some((rt, res)) = g.result
                        && rt == frame.tick
                    {
                        match res {
                            crate::match_state::animation::ParryResult::Deflected => {
                                parry_deflected_ticks += 1;
                            }
                            crate::match_state::animation::ParryResult::ReflectedAbility => {
                                parry_reflected_ticks += 1;
                            }
                            crate::match_state::animation::ParryResult::SuccessUnspecified => {
                                parry_unspec_ticks += 1;
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(obs) = obs_opt {
                    if obs.grid.is_some() {
                        grid_ok += 1;
                    }
                    total_hits += obs.hits.len();
                    total_kills += obs.kills.len();
                    if obs.ult_mask != 0 {
                        ult_bins += 1;
                    }
                    if obs.low_hp_mask != 0 {
                        low_hp_bins += 1;
                    }
                    if obs.parry_mask != 0 {
                        parry_bins += 1;
                    }
                    parry_events_total += obs.parries.len();
                    if obs.walker_contested_slots != 0 {
                        walker_contested_bins += 1;
                    }
                    if obs.patron_contested_slots != 0 {
                        patron_contested_bins += 1;
                    }
                    if obs.midboss_damage > 0 {
                        midboss_dmg_bins += 1;
                    }
                    if obs.midboss_pit_both_teams {
                        midboss_both_bins += 1;
                    }
                    if obs.rejuv_active {
                        rejuv_bins += 1;
                    }
                    if obs.patron_under_attack {
                        patron_bins += 1;
                    }
                    if obs.urn_slots != 0 {
                        urn_bins += 1;
                    }
                    bins.push_back(obs);
                }
            }
        }
        handle.join().expect("demo worker");

        let mut radar = RadarState::default();
        let now = Instant::now();
        let mut prev_now = false;
        let mut kind_counts = std::collections::BTreeMap::<&'static str, usize>::new();
        let mut total_now = 0usize;
        let mut precise_now = 0usize;

        // Simulate idle observer on slot 0 throughout the real match to stress-test all live hooks.
        for b in 0..bins.len() {
            let tick = bins[b].tick;
            evaluate_step(&bins, b, tick, Some(0), now, &mut radar);
            let is_now = radar
                .primary
                .is_some_and(|c| matches!(c.phase, CuePhase::Prime | CuePhase::Active));
            if is_now && !prev_now {
                let c = radar.primary.unwrap();
                total_now += 1;
                *kind_counts.entry(c.kind.label()).or_insert(0) += 1;
                let (d_rec, k_rec) = cam_range_combat(&bins, b, b + 36, c.slot);
                let obj_ok = matches!(c.kind, CueKind::Boss | CueKind::Patron);
                if k_rec > 0 || d_rec >= 0.45 || obj_ok {
                    precise_now += 1;
                }
                let t_sec = bins[b].clock.unwrap_or(0.0).max(0.0) as u32;
                println!(
                    "  cue #{total_now:02} @ {:02}:{:02} slot={} kind={:<6} score={:5.1} rec_kills={k_rec} rec_dmg={d_rec:.2} actors={}",
                    t_sec / 60,
                    t_sec % 60,
                    c.slot + 1,
                    c.kind.label(),
                    c.score,
                    c.participants.count_ones()
                );
            }
            prev_now = is_now;
        }

        println!(
            "REAL DEM E2E (151564134.dem): bins={} (grid={grid_ok}), hits={total_hits}, kills={total_kills} | \
             hooks: ult_bins={ult_bins}, low_hp_bins={low_hp_bins}, parry_bins={parry_bins} (events={parry_events_total}, \
             raw_parried_by={parry_parried_by_ticks}, raw_deflected={parry_deflected_ticks}, \
             raw_reflected={parry_reflected_ticks}, raw_unspec={parry_unspec_ticks}), \
             walker_contest={walker_contested_bins}, patron_contest={patron_contested_bins}, \
             midboss_dmg={midboss_dmg_bins}, midboss_both={midboss_both_bins}, rejuv={rejuv_bins}, patron={patron_bins}, urn={urn_bins} | \
             cues={total_now} (precise={precise_now}), kinds={kind_counts:?}",
            bins.len()
        );
        assert!(grid_ok > 1000, "expected real 3D BVH visibility grids");
        assert!(total_kills > 10, "expected real kills decoded from .dem");
        assert!(total_now > 5 && total_now <= 40, "unexpected cue volume: {total_now}");
    }

    #[test]
    fn low_lead_window_never_desyncs_primary_from_active() {
        let mut bins = VecDeque::new();
        for i in 0..8 {
            bins.push_back(make_obs(1000 + i * STEP, [true; SLOT_COUNT], &[]));
        }
        let now = Instant::now();
        let mut radar = RadarState::default();
        let id = radar.alloc_cue_id();
        let mut act = ActiveCue {
            id,
            phase: EnginePhase::Now,
            cam: 3,
            kind: CueKind::Kill,
            core_mask: 1u16 << 3,
            score: 80.0,
            started_tick: 900,
            now_started_tick: Some(960),
            now_anchor_tick: 1000,
            end_tick: 1200,
            max_progress: 1.0,
            has_kill: true,
            upcoming_miss_ticks: 0,
            now_miss_ticks: 0,
        };
        radar.primary = Some(build_ui_cue(&mut act, 1000));
        radar.active = Some(act);

        // With only 8 bins total, `w_end <= cur_idx + 8` triggers on cur_idx = 0.
        evaluate_step(&bins, 0, 1000, Some(0), now, &mut radar);
        assert!(radar.active.is_some());
        let kept = radar.primary.expect("primary must stay synced with active during low lead");
        assert_eq!(kept.id, id);
        assert_eq!(kept.slot, 3);

        // Once cursor passes `end_tick`, both `active` and `primary` must clear together.
        evaluate_step(&bins, 0, 1264, Some(0), now, &mut radar);
        assert!(radar.active.is_none());
        assert!(radar.primary.is_none());
    }
}
