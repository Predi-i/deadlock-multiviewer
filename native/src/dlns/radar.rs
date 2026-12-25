//! Unified Future-Looking Interest Radar (19–25 s SourceTV lookahead).
//! Replaces legacy `alerts.rs` + 5 competing DLNS modes with ONE clean
//! story/episode engine backed by 3D BVH visibility (`geometry.rs`) and full
//! Source2 combat/ability/objective signals (`live.rs`).

use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::live::Observation,
};
use bevy::prelude::*;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Compact 1-word broadcast micro-tag shown ONLY on the active cue tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum CueKind {
    Boss,
    Urn,
    #[serde(rename = "1v1")]
    Solo1v1,
    Gank,
    Ult,
    Fight,
}

impl CueKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Boss => "BOSS",
            Self::Urn => "URN",
            Self::Solo1v1 => "1v1",
            Self::Gank => "GANK",
            Self::Ult => "ULT",
            Self::Fight => "FIGHT",
        }
    }
}

/// Calm 3-stage spatial lifecycle (no 2-second panic countdowns).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CuePhase {
    /// T-10s .. T-4s: calm anticipation (0% -> 65% bar, 16% scrim).
    HeadsUp,
    /// T-4s .. T-0s: ideal cut window (65% -> 100% bar, 34% scrim).
    Prime,
    /// T+0s .. active end: fight underway, still worth catching (100% bar).
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Cue {
    pub slot: usize,
    pub kind: CueKind,
    pub phase: CuePhase,
    /// Normalized spatial clock fill in `0.0..=1.0`.
    pub progress: f32,
    /// Seconds until fight onset (<= 0 when already active).
    pub eta_secs: f32,
    /// Bitmask of involved player slots (used for instant auto-resolve).
    pub participants: u16,
    pub score: f32,
}

#[derive(Resource)]
pub(crate) struct RadarState {
    pub muted: bool,
    pub primary: Option<Cue>,
    pub secondary: Option<usize>,
    pub lead_secs: Option<f32>,
    /// Per-slot manual dismiss cooldown (right-click / Esc).
    dismissed_until: [Option<Instant>; SLOT_COUNT],
    /// Sticky memory of currently displayed primary cue to prevent flicker.
    sticky: Option<StickyCue>,
    last_eval_bin: Option<i32>,
}

#[derive(Clone, Copy)]
struct StickyCue {
    slot: usize,
    kind: CueKind,
    participants: u16,
    onset_tick: i32,
    end_tick: i32,
    score: f32,
}

impl Default for RadarState {
    fn default() -> Self {
        Self {
            muted: false,
            primary: None,
            secondary: None,
            lead_secs: None,
            dismissed_until: [None; SLOT_COUNT],
            sticky: None,
            last_eval_bin: None,
        }
    }
}

impl RadarState {
    pub(crate) fn clear(&mut self) {
        self.primary = None;
        self.secondary = None;
        self.lead_secs = None;
        self.sticky = None;
        self.last_eval_bin = None;
    }

    pub(crate) fn dismiss_active(&mut self, now: Instant) {
        if let Some(cue) = self.primary.take() {
            self.dismissed_until[cue.slot] = Some(now + Duration::from_secs(15));
            self.sticky = None;
        }
    }

    pub(crate) fn dismiss_slot(&mut self, slot: usize, now: Instant) {
        if slot < SLOT_COUNT {
            self.dismissed_until[slot] = Some(now + Duration::from_secs(15));
            if self.primary.is_some_and(|c| c.slot == slot) {
                self.primary = None;
                self.sticky = None;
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
}

#[derive(Clone)]
struct Episode {
    start_idx: usize,
    end_idx: usize,
    start_tick: i32,
    end_tick: i32,
    participants: u16,
    kills: u32,
    dmg_pct: f32,
    ults: u32,
    parries: u32,
    low_hp_bins: u32,
    midboss_dmg: i32,
    midboss_contested: bool,
    urn_bins: u32,
    hit_bins: u32,
    kind: CueKind,
    score: f32,
    best_cam: usize,
    best_cam_vis: f32,
}

/// Core radar update system. Runs every frame in `Update` after `poll_bridge`.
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
        radar.sticky = None;
        radar.lead_secs = director.lead_secs;
        return;
    }

    let cursor_tick = director.timeline.clock.floor() as i32;
    let lead = director
        .observations
        .lead_secs(cursor_tick)
        .or(director.lead_secs);
    radar.lead_secs = lead;

    // Determine observer's current POV (Live bridge or local demo SIM POV).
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

    // Instant Auto-Resolve: if observer is ALREADY on the cue slot or another participant
    // of the same fight, immediately clear the cue so the cockpit goes dark.
    if let Some(pov) = current_pov
        && let Some(cue) = radar.primary
        && (pov == cue.slot || (cue.participants & (1u16 << pov)) != 0)
    {
        radar.primary = None;
        radar.sticky = None;
    }

    // Re-evaluate episodes at 4 Hz (or when cursor moves across a bin).
    let bins = director.observations.bins();
    let Some(cur_idx) = director.observations.index_at(cursor_tick) else {
        return;
    };
    let cur_bin_tick = bins[cur_idx].tick;
    let needs_eval = radar.last_eval_bin != Some(cur_bin_tick);
    if needs_eval {
        radar.last_eval_bin = Some(cur_bin_tick);
        evaluate_bins(bins, cur_idx, cursor_tick, current_pov, now, &mut radar);
    } else if let Some(sticky) = radar.sticky {
        // Smooth 60 fps progress bar interpolation between 4 Hz evaluations.
        if let Some(cue) = build_cue(sticky, cursor_tick) {
            radar.primary = Some(cue);
        } else {
            radar.primary = None;
            radar.sticky = None;
        }
    }
}

fn evaluate_bins(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    cursor_tick: i32,
    current_pov: Option<usize>,
    now: Instant,
    radar: &mut RadarState,
) {
    // Use up to 24 s (96 bins) of real lookahead ahead of `cur_idx`, plus 2 s history.
    let hist_start = cur_idx.saturating_sub(8);
    let end_excl = (cur_idx + 97).min(bins.len());
    if end_excl <= cur_idx + 8 {
        radar.primary = None;
        radar.secondary = None;
        radar.sticky = None;
        return;
    }

    let current_interest = current_pov.map_or(0.0, |pov| {
        measure_current_camera_interest(bins, hist_start, cur_idx, end_excl, pov)
    });

    let mut episodes = cluster_episodes(bins, cur_idx, end_excl);
    for ep in &mut episodes {
        score_and_pick_camera(bins, ep);
    }

    // Filter out episodes that are dismissed, already framed by current POV,
    // too far away (>11s before onset), already finished, or below threshold.
    let mut ranked: Vec<Episode> = episodes
        .into_iter()
        .filter(|ep| {
            if ep.best_cam >= SLOT_COUNT || ep.best_cam_vis < 0.25 {
                return false;
            }
            if radar.is_dismissed(ep.best_cam, now) {
                return false;
            }
            let eta_secs = (ep.start_tick - cursor_tick) as f32 / 64.0;
            let end_rem_secs = (ep.end_tick - cursor_tick) as f32 / 64.0;
            if eta_secs > 11.0 || end_rem_secs < 0.5 {
                return false;
            }
            // Don't suggest if observer already watches this exact fight.
            if let Some(pov) = current_pov {
                if pov == ep.best_cam || (ep.participants & (1u16 << pov)) != 0 {
                    return false;
                }
                if camera_already_frames_episode(bins, cur_idx, ep, pov) {
                    return false;
                }
            }
            // Smart Suppression: don't interrupt an active fight unless dramatically bigger.
            let min_score = if current_interest >= 14.0 {
                // Observer is already in a real fight -> only major Boss/Urn/big TF breaks through.
                (current_interest * 1.85).max(38.0)
            } else if current_interest >= 6.0 {
                // Light poke on current camera -> need a clear kill/gank/fight.
                18.0
            } else {
                // Observer is idle / watching nothing -> low bar to catch rare 1v1s & picks!
                10.5
            };
            ep.score >= min_score
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Sticky hysteresis: keep current primary cue if it's still valid and not massively beaten.
    if let Some(sticky) = radar.sticky {
        let still_alive = sticky.end_tick > cursor_tick + 32
            && !radar.is_dismissed(sticky.slot, now)
            && current_pov.is_none_or(|p| p != sticky.slot && (sticky.participants & (1u16 << p)) == 0);
        if still_alive {
            if let Some(matching) = ranked
                .iter()
                .find(|ep| ep.best_cam == sticky.slot || (ep.participants & sticky.participants) != 0)
            {
                let updated = StickyCue {
                    slot: sticky.slot,
                    kind: matching.kind,
                    participants: matching.participants | sticky.participants,
                    onset_tick: sticky.onset_tick.min(matching.start_tick),
                    end_tick: sticky.end_tick.max(matching.end_tick),
                    score: matching.score.max(sticky.score),
                };
                radar.sticky = Some(updated);
                radar.primary = build_cue(updated, cursor_tick);
                radar.secondary = ranked
                    .iter()
                    .find(|ep| ep.best_cam != updated.slot && (ep.participants & updated.participants) == 0)
                    .map(|ep| ep.best_cam);
                return;
            }
            // Keep brief active hold even if score dipped slightly, unless a much stronger cue arrived.
            let beat_by_new = ranked
                .first()
                .is_some_and(|top| top.score > sticky.score * 1.45);
            if !beat_by_new && let Some(cue) = build_cue(sticky, cursor_tick) {
                radar.primary = Some(cue);
                radar.secondary = ranked
                    .iter()
                    .find(|ep| ep.best_cam != sticky.slot)
                    .map(|ep| ep.best_cam);
                return;
            }
        }
    }

    if let Some(top) = ranked.first() {
        let next = StickyCue {
            slot: top.best_cam,
            kind: top.kind,
            participants: top.participants,
            onset_tick: top.start_tick,
            end_tick: top.end_tick,
            score: top.score,
        };
        radar.sticky = Some(next);
        radar.primary = build_cue(next, cursor_tick);
        radar.secondary = ranked
            .iter()
            .skip(1)
            .find(|ep| ep.best_cam != top.best_cam && (ep.participants & top.participants) == 0)
            .map(|ep| ep.best_cam);
    } else {
        radar.sticky = None;
        radar.primary = None;
        radar.secondary = None;
    }
}

fn build_cue(sticky: StickyCue, cursor_tick: i32) -> Option<Cue> {
    let eta = (sticky.onset_tick - cursor_tick) as f32 / 64.0;
    let rem = (sticky.end_tick - cursor_tick) as f32 / 64.0;
    if rem < -1.0 || eta > 11.0 {
        return None;
    }
    let (phase, progress) = if eta > 4.0 {
        // Phase 1: Calm Heads-Up (T-10s..T-4s) -> bar fills 0%..65%
        let t = ((10.0 - eta) / 6.0).clamp(0.0, 1.0);
        (CuePhase::HeadsUp, t * 0.65)
    } else if eta > 0.0 {
        // Phase 2: Prime Cut Window (T-4s..T-0s) -> bar fills 65%..100%
        let t = ((4.0 - eta) / 4.0).clamp(0.0, 1.0);
        (CuePhase::Prime, 0.65 + t * 0.35)
    } else {
        // Phase 3: Active Hold -> bar stays full while action is live
        (CuePhase::Active, 1.0)
    };
    Some(Cue {
        slot: sticky.slot,
        kind: sticky.kind,
        phase,
        progress,
        eta_secs: eta,
        participants: sticky.participants,
        score: sticky.score,
    })
}

fn measure_current_camera_interest(
    bins: &VecDeque<Observation>,
    hist_start: usize,
    cur_idx: usize,
    end_excl: usize,
    pov: usize,
) -> f32 {
    let look_end = (cur_idx + 20).min(end_excl); // [-2s .. +5s]
    let mut score = 0.0f32;
    let mut dmg_pct = 0.0f32;
    let mut kills = 0u32;
    let mut active_bins = 0u32;
    for i in hist_start..look_end {
        let obs = &bins[i];
        let Some(grid) = obs.grid.as_deref() else {
            continue;
        };
        if !grid.active[pov] {
            continue;
        }
        let view = &grid.framed[pov];
        let mut saw_hit = false;
        for h in &obs.hits {
            if view[h.attacker] && view[h.victim] {
                dmg_pct += (h.damage as f32 / h.max_hp.max(1) as f32).min(1.0);
                saw_hit = true;
            }
        }
        for k in &obs.kills {
            if view[k.killer] && view[k.victim] {
                kills += 1;
                saw_hit = true;
            }
        }
        if saw_hit {
            active_bins += 1;
        }
        if grid.objective[pov] {
            score += 0.6;
        }
        if obs.midboss_contested && (obs.midboss_slots & (1u16 << pov)) != 0 {
            score += 2.5;
        }
    }
    score + kills as f32 * 14.0 + dmg_pct * 9.0 + active_bins as f32 * 0.8
}

fn camera_already_frames_episode(
    bins: &VecDeque<Observation>,
    cur_idx: usize,
    ep: &Episode,
    pov: usize,
) -> bool {
    let from = ep.start_idx.max(cur_idx);
    let to = (ep.end_idx + 1).min(bins.len());
    if from >= to {
        return false;
    }
    let mut total = 0u32;
    let mut framed = 0u32;
    for i in from..to {
        let Some(grid) = bins[i].grid.as_deref() else {
            continue;
        };
        total += 1;
        let view = &grid.framed[pov];
        let mut seen_t0 = false;
        let mut seen_t1 = false;
        for s in 0..SLOT_COUNT {
            if (ep.participants & (1u16 << s)) != 0 && view[s] {
                if s < 6 {
                    seen_t0 = true;
                } else {
                    seen_t1 = true;
                }
            }
        }
        if seen_t0 && seen_t1 {
            framed += 1;
        }
    }
    total > 0 && framed * 3 >= total
}

fn cluster_episodes(bins: &VecDeque<Observation>, cur_idx: usize, end_excl: usize) -> Vec<Episode> {
    let mut active: Vec<Episode> = Vec::new();
    let mut done: Vec<Episode> = Vec::new();
    let scan_from = cur_idx.saturating_sub(4);

    for i in scan_from..end_excl {
        let obs = &bins[i];
        // Close episodes inactive for > 3.5 s (14 bins).
        let mut j = 0;
        while j < active.len() {
            if i.saturating_sub(active[j].end_idx) > 14 {
                done.push(active.swap_remove(j));
            } else {
                j += 1;
            }
        }

        // Gather combat pairs in this bin.
        let mut pairs: Vec<(usize, usize, f32, bool)> = Vec::new();
        for h in &obs.hits {
            let pct = (h.damage as f32 / h.max_hp.max(1) as f32).min(1.0);
            pairs.push((h.attacker, h.victim, pct, false));
        }
        for k in &obs.kills {
            pairs.push((k.killer, k.victim, 0.0, true));
        }

        for (u, v, dpct, is_kill) in pairs {
            let mask = (1u16 << u) | (1u16 << v);
            let mut first_match: Option<usize> = None;
            let mut k_idx = 0;
            while k_idx < active.len() {
                if (active[k_idx].participants & mask) != 0 {
                    if let Some(root) = first_match {
                        let merged = active.swap_remove(k_idx);
                        let target = &mut active[root];
                        target.start_idx = target.start_idx.min(merged.start_idx);
                        target.start_tick = target.start_tick.min(merged.start_tick);
                        target.end_idx = target.end_idx.max(merged.end_idx);
                        target.end_tick = target.end_tick.max(merged.end_tick);
                        target.participants |= merged.participants;
                        target.kills += merged.kills;
                        target.dmg_pct += merged.dmg_pct;
                        target.ults += merged.ults;
                        target.parries += merged.parries;
                        target.low_hp_bins += merged.low_hp_bins;
                        target.hit_bins += merged.hit_bins;
                        continue;
                    } else {
                        first_match = Some(k_idx);
                    }
                }
                k_idx += 1;
            }
            if let Some(root) = first_match {
                let ep = &mut active[root];
                if ep.end_idx != i {
                    ep.hit_bins += 1;
                }
                ep.end_idx = i;
                ep.end_tick = obs.tick;
                ep.participants |= mask;
                ep.dmg_pct += dpct;
                if is_kill {
                    ep.kills += 1;
                }
            } else {
                active.push(Episode {
                    start_idx: i,
                    end_idx: i,
                    start_tick: obs.tick,
                    end_tick: obs.tick,
                    participants: mask,
                    kills: u32::from(is_kill),
                    dmg_pct: dpct,
                    ults: 0,
                    parries: 0,
                    low_hp_bins: 0,
                    midboss_dmg: 0,
                    midboss_contested: false,
                    urn_bins: 0,
                    hit_bins: 1,
                    kind: CueKind::Fight,
                    score: 0.0,
                    best_cam: SLOT_COUNT,
                    best_cam_vis: 0.0,
                });
            }
        }

        // Attach ults, parries, low HP, MidBoss, and Urn context to active episodes (or spawn boss/urn).
        for ep in &mut active {
            if ep.end_idx == i {
                ep.ults += (obs.ult_mask & ep.participants).count_ones();
                ep.parries += (obs.parry_mask & ep.participants).count_ones();
                if (obs.low_hp_mask & ep.participants) != 0 {
                    ep.low_hp_bins += 1;
                }
            }
        }
        if (obs.midboss_damage > 150 || obs.midboss_contested) && obs.midboss_slots != 0 {
            if let Some(ep) = active
                .iter_mut()
                .find(|e| (e.participants & obs.midboss_slots) != 0)
            {
                ep.midboss_dmg += obs.midboss_damage;
                ep.midboss_contested |= obs.midboss_contested;
                ep.participants |= obs.midboss_slots;
                ep.end_idx = i;
                ep.end_tick = obs.tick;
            } else {
                active.push(Episode {
                    start_idx: i,
                    end_idx: i,
                    start_tick: obs.tick,
                    end_tick: obs.tick,
                    participants: obs.midboss_slots,
                    kills: 0,
                    dmg_pct: 0.0,
                    ults: 0,
                    parries: 0,
                    low_hp_bins: 0,
                    midboss_dmg: obs.midboss_damage,
                    midboss_contested: obs.midboss_contested,
                    urn_bins: 0,
                    hit_bins: 0,
                    kind: CueKind::Boss,
                    score: 0.0,
                    best_cam: SLOT_COUNT,
                    best_cam_vis: 0.0,
                });
            }
        }
        if obs.urn_slots != 0 {
            if let Some(ep) = active
                .iter_mut()
                .find(|e| (e.participants & obs.urn_slots) != 0)
            {
                ep.urn_bins += 1;
                ep.participants |= obs.urn_slots;
                ep.end_idx = i;
                ep.end_tick = obs.tick;
            }
        }
    }
    done.extend(active);
    done
}

fn score_and_pick_camera(bins: &VecDeque<Observation>, ep: &mut Episode) {
    let n_players = ep.participants.count_ones();
    let mut team0 = 0u32;
    let mut team1 = 0u32;
    for s in 0..SLOT_COUNT {
        if (ep.participants & (1u16 << s)) != 0 {
            if s < 6 {
                team0 += 1;
            } else {
                team1 += 1;
            }
        }
    }

    // Classify concise 1-word broadcast micro-tag.
    ep.kind = if ep.midboss_contested || ep.midboss_dmg >= 1200 {
        CueKind::Boss
    } else if ep.urn_bins >= 4 && (ep.dmg_pct >= 0.4 || ep.kills > 0) {
        CueKind::Urn
    } else if n_players == 2 {
        CueKind::Solo1v1
    } else if n_players <= 4 && (team0 != team1 || ep.kills > 0) {
        CueKind::Gank
    } else if ep.ults >= 2 && ep.kills == 0 && n_players <= 4 {
        CueKind::Ult
    } else {
        CueKind::Fight
    };

    // Transparent, interpretable Interest Score (will be tuned with DLNS benchmarker params).
    let mut score = 0.0f32;
    score += ep.kills as f32 * 16.0;
    if ep.kills >= 2 {
        score += (ep.kills - 1) as f32 * 8.0; // multi-kill bonus
    }
    score += ep.dmg_pct.min(4.0) * 7.5;
    score += (ep.ults.min(4) as f32) * 3.5;
    score += (ep.parries.min(3) as f32) * 2.5;
    score += (ep.low_hp_bins.min(8) as f32) * 0.6;
    if ep.midboss_contested {
        score += 22.0;
    } else if ep.midboss_dmg >= 1500 {
        score += 12.0;
    }
    if ep.urn_bins >= 4 {
        score += 8.0;
    }
    if n_players >= 5 {
        score += 7.0;
    } else if n_players == 2 && (ep.kills > 0 || ep.dmg_pct >= 0.85) {
        score += 6.0; // rare-but-golden solo 1v1 boost!
    }

    // Pick best camera via 3D BVH frustum visibility across [start_idx ..= end_idx].
    let from = ep.start_idx;
    let to = (ep.end_idx + 1).min(bins.len());
    let span = (to.saturating_sub(from)).max(1) as f32;
    let mut best_cam = SLOT_COUNT;
    let mut best_val = 0.0f32;
    let mut best_vis = 0.0f32;

    for cam in 0..SLOT_COUNT {
        let mut active_bins = 0u32;
        let mut both_bins = 0u32;
        let mut kill_vis = 0u32;
        for i in from..to {
            let obs = &bins[i];
            let Some(grid) = obs.grid.as_deref() else {
                continue;
            };
            if !grid.active[cam] {
                continue;
            }
            active_bins += 1;
            let view = &grid.framed[cam];
            let mut seen0 = false;
            let mut seen1 = false;
            for s in 0..SLOT_COUNT {
                if (ep.participants & (1u16 << s)) != 0 && view[s] {
                    if s < 6 {
                        seen0 = true;
                    } else {
                        seen1 = true;
                    }
                }
            }
            if seen0 && seen1 {
                both_bins += 1;
            }
            for k in &obs.kills {
                if view[k.killer] && view[k.victim] {
                    kill_vis += 1;
                }
            }
        }
        // Camera must stay alive for at least 60% of the fight.
        if (active_bins as f32) < span * 0.6 {
            continue;
        }
        let vis_ratio = both_bins as f32 / span;
        let owner_bonus = if (ep.participants & (1u16 << cam)) != 0 {
            0.12
        } else {
            0.0
        };
        let val = vis_ratio * 10.0 + kill_vis as f32 * 4.0 + owner_bonus;
        if val > best_val {
            best_val = val;
            best_cam = cam;
            best_vis = vis_ratio;
        }
    }

    ep.best_cam = best_cam;
    ep.best_cam_vis = best_vis;
    ep.score = score * (0.4 + 0.6 * best_vis.min(1.0));
}
