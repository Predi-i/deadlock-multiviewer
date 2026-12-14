use crate::{
    SLOT_COUNT, TICKS_PER_SECOND,
    director::Director,
    match_state::{
        Effect, EffectKind, Frame, LIVE_HISTORY_SECS, Objective, ObjectiveKind, Player, Source,
    },
};
use bevy::prelude::*;
use std::{
    cmp::Reverse,
    collections::{HashMap, VecDeque},
};

pub(crate) const DEFAULT_LEAD_SECS: f32 = 20.0;
const MIN_SYNC_LEAD_SECS: f32 = -300.0;
const MAX_SYNC_LEAD_SECS: f32 = 300.0;

// Timing constants (64 ticks/sec)
const POST_EVENT_HOLD_SECS: f32 = 2.0;
const PRE_ROLL_TICKS: i32 = (1.5 * TICKS_PER_SECOND) as i32;
const MIN_LOOKBACK_TICKS: i32 = (2.5 * TICKS_PER_SECOND) as i32;
const ENGAGEMENT_QUIET_GAP_TICKS: i32 = (3.0 * TICKS_PER_SECOND) as i32;
const HISTORY_WINDOW_TICKS: i32 = (16.0 * TICKS_PER_SECOND) as i32;
const PVP_WINDOW_TICKS: i32 = (4.0 * TICKS_PER_SECOND) as i32;
const BURST_WINDOW_TICKS: i32 = (1.5 * TICKS_PER_SECOND) as i32;
const SKIRMISH_WINDOW_TICKS: i32 = (3.5 * TICKS_PER_SECOND) as i32;
const CONFIRM_DEATH_TICKS: i32 = (0.125 * TICKS_PER_SECOND) as i32;
const SHORT_FIGHT_TICKS: i32 = (6.5 * TICKS_PER_SECOND) as i32;
const FIGHT_EXTEND_GAP_TICKS: i32 = (5.0 * TICKS_PER_SECOND) as i32;
const FIGHT_UPGRADE_WINDOW_TICKS: i32 = (6.0 * TICKS_PER_SECOND) as i32;
const SURVIVAL_LOOKAHEAD_TICKS: i32 = (3.5 * TICKS_PER_SECOND) as i32;

// Spatial thresholds (Source units)
const LINK_RADIUS_SQ: f32 = 1800.0 * 1800.0;
const REMOTE_SNIPE_DIST_SQ: f32 = 2200.0 * 2200.0;
const MERGE_RADIUS_SQ: f32 = 2200.0 * 2200.0;
const ULT_NEAR_RADIUS_SQ: f32 = 1600.0 * 1600.0;
const PIT_HIT_RADIUS_SQ: f32 = 1000.0 * 1000.0;
const PIT_CONTEST_RADIUS_SQ: f32 = 1800.0 * 1800.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AlertPriority {
    High = 1,
    Critical = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlertKind {
    Skirmish,
    Teamfight { count: u8 },
    MidBoss { contested: bool },
}

impl AlertKind {
    pub(crate) fn priority(self) -> AlertPriority {
        match self {
            Self::Skirmish => AlertPriority::High,
            Self::Teamfight { .. } | Self::MidBoss { .. } => AlertPriority::Critical,
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveAlert {
    id: u64,
    slot: usize,
    kind: AlertKind,
    primary: bool,
    victim: Option<usize>,
    confirmed_tick: Option<i32>,
    confirmed_attacker: Option<usize>,
    forecast_retired: bool,
    switch_tick: i32,
    end_tick: i32,
    centroid: [f32; 3],
    participants: [bool; SLOT_COUNT],
}

#[derive(Clone, Copy, Debug)]
struct PvpHit {
    tick: i32,
    attacker: usize,
    victim: usize,
    dmg_pct: f32,
    remote_attacker: bool,
}

#[derive(Clone, Copy, Debug)]
struct UltSample {
    tick: i32,
    slot: usize,
    pos: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct KillSample {
    tick: i32,
    attacker: Option<usize>,
    victim: usize,
    pos: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct HpSample {
    tick: i32,
    hp_ratio: f32,
}

#[derive(Clone, Copy, Debug)]
struct BossHitSample {
    tick: i32,
    attacker: usize,
    amount: i32,
}

#[derive(Clone, Copy)]
struct ConfirmedDeath {
    tick: i32,
    saw_dead: bool,
    respawn_tick: Option<i32>,
}

impl ConfirmedDeath {
    fn precedes_new_life(self, kill_tick: i32) -> bool {
        self.respawn_tick
            .is_some_and(|spawn_tick| spawn_tick <= kill_tick)
            && kill_tick > self.tick.saturating_add(CONFIRM_DEATH_TICKS)
    }
}

#[derive(Clone, Copy)]
struct ReciprocalForecast {
    other_id: u64,
    split: bool,
}

#[derive(Resource)]
pub(crate) struct AlertDirector {
    pub(crate) lead_secs: f32,
    pub(crate) lead_synced: bool,
    next_id: u64,
    alerts: Vec<ActiveAlert>,
    reciprocal: HashMap<u64, ReciprocalForecast>,
    pvp_history: VecDeque<PvpHit>,
    ult_history: VecDeque<UltSample>,
    kill_history: VecDeque<KillSample>,
    hp_history: [VecDeque<HpSample>; SLOT_COUNT],
    boss_hits: VecDeque<BossHitSample>,
    boss_hp_history: HashMap<i32, VecDeque<(i32, i32)>>,
    prev_alive: [bool; SLOT_COUNT],
    last_alive_pos: [Option<[f32; 3]>; SLOT_COUNT],
    last_death_tick: [Option<i32>; SLOT_COUNT],
    confirmed_deaths: [Option<ConfirmedDeath>; SLOT_COUNT],
    pending_death: [Option<i32>; SLOT_COUNT],
    last_clock: f64,
    last_match: Option<u64>,
}

impl Default for AlertDirector {
    fn default() -> Self {
        Self {
            lead_secs: DEFAULT_LEAD_SECS,
            lead_synced: false,
            next_id: 1,
            alerts: Vec::new(),
            reciprocal: HashMap::new(),
            pvp_history: VecDeque::new(),
            ult_history: VecDeque::new(),
            kill_history: VecDeque::new(),
            hp_history: std::array::from_fn(|_| VecDeque::new()),
            boss_hits: VecDeque::new(),
            boss_hp_history: HashMap::new(),
            prev_alive: [false; SLOT_COUNT],
            last_alive_pos: [None; SLOT_COUNT],
            last_death_tick: [None; SLOT_COUNT],
            confirmed_deaths: [None; SLOT_COUNT],
            pending_death: [None; SLOT_COUNT],
            last_clock: 0.0,
            last_match: None,
        }
    }
}

impl AlertDirector {
    pub(crate) fn ingest_live_frame(&mut self, frame: &Frame, match_id: Option<u64>) {
        let mut roster = std::array::from_fn(|_| None);
        for player in &frame.players {
            if let Some(slot) = slot_index(Some(player.slot)) {
                roster[slot] = Some(player.clone());
            }
        }
        self.ingest_step(
            f64::from(frame.tick),
            match_id,
            &roster,
            &frame.objectives,
            frame
                .effects
                .iter()
                .filter(|effect| {
                    matches!(
                        effect.kind,
                        EffectKind::Kill | EffectKind::Hit | EffectKind::Ultimate
                    )
                })
                .cloned(),
        );
    }

    pub(crate) fn clear(&mut self) {
        self.alerts.clear();
        self.reciprocal.clear();
        self.pvp_history.clear();
        self.ult_history.clear();
        self.kill_history.clear();
        for hist in &mut self.hp_history {
            hist.clear();
        }
        self.boss_hits.clear();
        self.boss_hp_history.clear();
        self.prev_alive.fill(false);
        self.last_alive_pos.fill(None);
        self.last_death_tick.fill(None);
        self.confirmed_deaths.fill(None);
        self.pending_death.fill(None);
    }

    pub(crate) fn update_lead_from_client(&mut self, mv_match_secs: f64, client_match_secs: f64) {
        let measured = (mv_match_secs - client_match_secs) as f32;
        if !(MIN_SYNC_LEAD_SECS..=MAX_SYNC_LEAD_SECS).contains(&measured) {
            self.clear_client_sync();
            return;
        }
        self.lead_secs = measured;
        self.lead_synced = true;
    }

    pub(crate) fn clear_client_sync(&mut self) {
        self.lead_synced = false;
        self.lead_secs = DEFAULT_LEAD_SECS;
    }

    fn max_warn_lookback_ticks(&self) -> i32 {
        (((self.lead_secs - 3.0).clamp(3.5, 8.0)) * TICKS_PER_SECOND as f32) as i32
    }

    pub(crate) fn ingest_step(
        &mut self,
        clock: f64,
        active_match: Option<u64>,
        shown: &[Option<Player>; SLOT_COUNT],
        objectives: &[Objective],
        combat_events: impl Iterator<Item = Effect>,
    ) {
        if active_match != self.last_match || clock + 64.0 < self.last_clock {
            self.clear();
            if active_match != self.last_match {
                self.clear_client_sync();
            }
            self.last_match = active_match;
        }
        self.last_clock = clock;
        let now_tick = clock.round() as i32;

        // 1. Track alive positions, respawns, and coarse HP history (every ~0.25s = 16 ticks).
        for (slot, maybe_player) in shown.iter().enumerate() {
            let Some(player) = maybe_player.as_ref() else {
                self.prev_alive[slot] = false;
                self.pending_death[slot] = None;
                continue;
            };
            let alive = player.alive();
            if let Some(death) = &mut self.confirmed_deaths[slot]
                && death.respawn_tick.is_none()
            {
                if alive && death.saw_dead {
                    death.respawn_tick = Some(now_tick);
                } else if !alive {
                    death.saw_dead = true;
                }
            }
            if alive {
                if !self.prev_alive[slot] && self.pending_death[slot].is_none() {
                    // Respawned: purge stale pre-death combat records for this slot.
                    self.purge_slot_history(slot);
                }
                self.last_alive_pos[slot] = Some(player.position);
                if player.max_hp > 0 {
                    let ratio = (player.hp as f32 / player.max_hp as f32).clamp(0.0, 1.0);
                    let hist = &mut self.hp_history[slot];
                    if hist.back().is_none_or(|last| {
                        now_tick - last.tick >= 16 || (last.hp_ratio - ratio).abs() >= 0.05
                    }) {
                        hist.push_back(HpSample {
                            tick: now_tick,
                            hp_ratio: ratio,
                        });
                    }
                }
            }
        }

        // Prune old rolling histories.
        let min_hist_tick = now_tick - HISTORY_WINDOW_TICKS;
        while self
            .pvp_history
            .front()
            .is_some_and(|h| h.tick < min_hist_tick)
        {
            self.pvp_history.pop_front();
        }
        while self
            .ult_history
            .front()
            .is_some_and(|u| u.tick < min_hist_tick)
        {
            self.ult_history.pop_front();
        }
        while self
            .kill_history
            .front()
            .is_some_and(|k| k.tick < min_hist_tick)
        {
            self.kill_history.pop_front();
        }
        for hist in &mut self.hp_history {
            while hist.front().is_some_and(|s| s.tick < min_hist_tick) {
                hist.pop_front();
            }
        }
        let min_boss_tick = now_tick - PVP_WINDOW_TICKS;
        while self
            .boss_hits
            .front()
            .is_some_and(|b| b.tick < min_boss_tick)
        {
            self.boss_hits.pop_front();
        }

        let midboss = objectives
            .iter()
            .find(|obj| obj.kind == ObjectiveKind::MidBoss && obj.hp > 0 && obj.max_hp > 0);

        // 2. Ingest combat events.
        let mut killed_this_step = [false; SLOT_COUNT];
        let mut new_kills: Vec<KillSample> = Vec::new();
        for effect in combat_events {
            let attacker = slot_index(effect.slot);
            let victim = slot_index(effect.target_slot);
            match effect.kind {
                EffectKind::Hit => {
                    if let (Some(a), Some(v)) = (attacker, victim)
                        && a != v
                        && (a < 6) != (v < 6)
                        && effect.amount > 0
                    {
                        let victim_max_hp = shown[v].as_ref().map_or(1000, |p| p.max_hp.max(1));
                        let dmg_pct = effect.amount as f32 / victim_max_hp as f32;
                        let victim_pos = self.slot_pos(v, shown).unwrap_or(effect.position);
                        let attacker_pos = self.slot_pos(a, shown).unwrap_or(victim_pos);
                        let remote_attacker =
                            dist_sq(attacker_pos, victim_pos) > REMOTE_SNIPE_DIST_SQ;
                        self.pvp_history.push_back(PvpHit {
                            tick: effect.tick,
                            attacker: a,
                            victim: v,
                            dmg_pct,
                            remote_attacker,
                        });
                    } else if let (Some(a), None) = (attacker, victim)
                        && effect.amount > 0
                        && let Some(boss) = midboss
                        && dist_sq(effect.position, boss.position) <= PIT_HIT_RADIUS_SQ
                    {
                        self.boss_hits.push_back(BossHitSample {
                            tick: effect.tick,
                            attacker: a,
                            amount: effect.amount,
                        });
                    }
                }
                EffectKind::Ultimate => {
                    if let Some(a) = attacker {
                        let pos = self.slot_pos(a, shown).unwrap_or(effect.position);
                        self.ult_history.push_back(UltSample {
                            tick: effect.tick,
                            slot: a,
                            pos,
                        });
                    }
                }
                EffectKind::Kill => {
                    if let Some(v) = victim {
                        killed_this_step[v] = true;
                        if self.confirmed_deaths[v]
                            .is_some_and(|death| !death.precedes_new_life(effect.tick))
                        {
                            continue;
                        }
                        self.last_death_tick[v] = Some(effect.tick);
                        if let Some(a) = attacker.filter(|&a| (a < 6) != (v < 6)) {
                            self.confirmed_deaths[v] = Some(ConfirmedDeath {
                                tick: effect.tick,
                                saw_dead: shown[v].as_ref().is_some_and(|p| !p.alive()),
                                respawn_tick: None,
                            });
                            new_kills.push(KillSample {
                                tick: effect.tick,
                                attacker: Some(a),
                                victim: v,
                                pos: self.slot_pos(v, shown).unwrap_or(effect.position),
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        // An observed death can affect POV scoring, but without an authoritative
        // kill message the last hero to deal damage is not a known killer.
        for (slot, maybe_player) in shown.iter().enumerate() {
            let alive = maybe_player.as_ref().is_some_and(Player::alive);
            if maybe_player.is_none() || alive || killed_this_step[slot] {
                self.pending_death[slot] = None;
            } else if self.prev_alive[slot]
                && self.last_death_tick[slot].is_none_or(|tick| now_tick - tick > PVP_WINDOW_TICKS)
            {
                self.pending_death[slot] = Some(now_tick);
            }
            if let Some(death_tick) = self.pending_death[slot]
                && now_tick - death_tick >= CONFIRM_DEATH_TICKS
            {
                self.pending_death[slot] = None;
                self.last_death_tick[slot] = Some(death_tick);
            }
            self.prev_alive[slot] = alive;
        }
        self.kill_history.extend(new_kills.iter().copied());

        // 3. Detect Mid Boss burn / contest first (highest spatial authority around pit).
        if let Some(boss) = midboss {
            self.detect_midboss(now_tick, boss, shown);
        }

        // 4. Detect / extend / upgrade Teamfights (>=2v2 active combatants).
        self.detect_teamfights(now_tick, shown);

        // 5. Process kills and close calls that are outside a major alert.
        for kill in new_kills {
            self.process_solo_pick(kill, shown);
        }
        self.detect_skirmishes(now_tick, shown);
        for alert in &mut self.alerts {
            if alert.kind == AlertKind::Skirmish
                && alert.confirmed_tick.is_none()
                && !forecast_pov_alive(
                    shown[alert.slot].as_ref(),
                    self.confirmed_deaths[alert.slot],
                )
            {
                // Keep the incident identity for a possible living replacement,
                // but don't recommend its obsolete camera in the meantime.
                alert.forecast_retired = true;
            }
        }

        // 6. Prune alerts only after end_tick + POST_EVENT_HOLD_SECS has passed on spectator client.
        self.prune_expired(clock);
    }

    fn purge_slot_history(&mut self, slot: usize) {
        self.pvp_history
            .retain(|h| h.attacker != slot && h.victim != slot);
        self.ult_history.retain(|u| u.slot != slot);
        self.hp_history[slot].clear();
    }

    fn slot_pos(&self, slot: usize, shown: &[Option<Player>; SLOT_COUNT]) -> Option<[f32; 3]> {
        shown[slot]
            .as_ref()
            .filter(|p| p.alive())
            .map(|p| p.position)
            .or(self.last_alive_pos[slot])
    }

    fn compute_solo_switch_tick(&self, kill: KillSample) -> i32 {
        let kill_tick = kill.tick;
        let max_lookback = self.max_warn_lookback_ticks();
        let search_start = kill_tick - HISTORY_WINDOW_TICKS;

        // Collect victim PvP hits in chronological order up to kill_tick.
        let mut hits: Vec<&PvpHit> = self
            .pvp_history
            .iter()
            .filter(|h| h.victim == kill.victim && h.tick >= search_start && h.tick <= kill_tick)
            .collect();
        hits.sort_unstable_by_key(|h| h.tick);

        // Walk backwards across hits to find the earliest hit before a >=3.0s quiet gap.
        let mut engagement_start = kill_tick - MIN_LOOKBACK_TICKS;
        if let Some(last) = hits.last() {
            engagement_start = last.tick;
            for pair in hits.windows(2).rev() {
                if pair[1].tick - pair[0].tick > ENGAGEMENT_QUIET_GAP_TICKS {
                    break;
                }
                engagement_start = pair[0].tick;
            }
        }

        // Include nearby enemy ultimate cast just before engagement.
        for ult in &self.ult_history {
            if ult.tick <= kill_tick
                && ult.tick >= engagement_start - ENGAGEMENT_QUIET_GAP_TICKS
                && (ult.slot < 6) != (kill.victim < 6)
                && dist_sq(ult.pos, kill.pos) <= ULT_NEAR_RADIUS_SQ
            {
                engagement_start = engagement_start.min(ult.tick);
            }
        }

        // Find commit_tick: first moment of >=12% PvP burst in 1.5s, <80% HP sustained drop, or nearby enemy ult.
        let mut commit_tick = engagement_start;
        let mut found_commit = false;

        // (a) Burst >=12% max_hp within 1.5s
        for (i, h) in hits.iter().enumerate() {
            if h.tick < engagement_start {
                continue;
            }
            let burst: f32 = hits[i..]
                .iter()
                .take_while(|next| next.tick - h.tick <= BURST_WINDOW_TICKS)
                .map(|next| next.dmg_pct)
                .sum();
            if burst >= 0.12 {
                commit_tick = h.tick;
                found_commit = true;
                break;
            }
        }

        // (b) HP drop below 80% without recovering >85% before death.
        let hp_hist = &self.hp_history[kill.victim];
        let mut drop_tick: Option<i32> = None;
        for sample in hp_hist.iter().rev() {
            if sample.tick > kill_tick || sample.tick < engagement_start {
                continue;
            }
            if sample.hp_ratio > 0.85 {
                break;
            }
            if sample.hp_ratio < 0.80 {
                drop_tick = Some(sample.tick);
            }
        }
        if let Some(dt) = drop_tick {
            commit_tick = if found_commit {
                commit_tick.min(dt)
            } else {
                found_commit = true;
                dt
            };
        }

        // (c) Enemy ult within 1600u during engagement.
        for ult in &self.ult_history {
            if ult.tick >= engagement_start
                && ult.tick <= kill_tick
                && (ult.slot < 6) != (kill.victim < 6)
                && dist_sq(ult.pos, kill.pos) <= ULT_NEAR_RADIUS_SQ
            {
                commit_tick = if found_commit {
                    commit_tick.min(ult.tick)
                } else {
                    ult.tick
                };
            }
        }

        let anchor = if kill_tick - engagement_start <= SHORT_FIGHT_TICKS {
            engagement_start
        } else {
            commit_tick
        };
        anchor
            .saturating_sub(PRE_ROLL_TICKS)
            .clamp(kill_tick - max_lookback, kill_tick - MIN_LOOKBACK_TICKS)
    }

    fn process_solo_pick(&mut self, kill: KillSample, shown: &[Option<Player>; SLOT_COUNT]) {
        // Prefer the killer unless their camera is too far from the action.
        let primary_slot = kill
            .attacker
            .filter(|&a| {
                shown[a].as_ref().is_some_and(Player::alive)
                    && self
                        .slot_pos(a, shown)
                        .is_some_and(|pos| dist_sq(pos, kill.pos) <= REMOTE_SNIPE_DIST_SQ)
            })
            .unwrap_or(kill.victim);
        let switch_tick = self.compute_solo_switch_tick(kill);
        let same_episode = |alert: &ActiveAlert| {
            // Another confirmed kill of this same victim is a new life, not
            // an amendment of a completed solo pick.
            !(alert.kind == AlertKind::Skirmish
                && alert.confirmed_tick.is_some()
                && alert.victim == Some(kill.victim))
                && (alert.victim == Some(kill.victim)
                || kill
                    .attacker
                    .is_some_and(|a| alert.participants[a] && alert.participants[kill.victim]))
                && (alert.end_tick - PVP_WINDOW_TICKS..=alert.end_tick + PVP_WINDOW_TICKS)
                    .contains(&kill.tick)
                && dist_sq(alert.centroid, kill.pos) <= MERGE_RADIUS_SQ
        };
        // Upgrade the existing incident, even if a different player landed the
        // last hit or if the original recommendation lost the duel.
        let existing_id = self
            .alerts
            .iter()
            .filter(|a| a.primary && same_episode(a))
            .max_by_key(|a| {
                (
                    a.kind.priority(),
                    a.confirmed_tick.is_some(),
                    std::cmp::Reverse(a.id),
                )
            })
            .map(|a| a.id);
        let mut participants = [false; SLOT_COUNT];
        participants[kill.victim] = true;
        if let Some(attacker) = kill.attacker {
            participants[attacker] = true;
        }
        let mut episode = existing_id
            .and_then(|id| {
                self.alerts
                    .iter()
                    .find(|a| a.id == id && a.primary)
                    .cloned()
            })
            .unwrap_or_else(|| {
                let id = self.next_id;
                self.next_id += 1;
                ActiveAlert {
                    id,
                    slot: primary_slot,
                    kind: AlertKind::Skirmish,
                    primary: true,
                    victim: Some(kill.victim),
                    confirmed_tick: None,
                    confirmed_attacker: None,
                    forecast_retired: false,
                    switch_tick,
                    end_tick: kill.tick,
                    centroid: kill.pos,
                    participants,
                }
            });
        self.alerts.retain(|a| {
            Some(a.id) != existing_id && !(a.kind == AlertKind::Skirmish && same_episode(a))
        });
        if episode.slot != primary_slot || episode.kind == AlertKind::Skirmish {
            episode.switch_tick = switch_tick;
        } else {
            episode.switch_tick = episode.switch_tick.min(switch_tick);
        }
        episode.slot = primary_slot;
        episode.victim = Some(kill.victim);
        episode.confirmed_tick = Some(kill.tick);
        episode.confirmed_attacker = kill.attacker;
        episode.forecast_retired = false;
        episode.end_tick = episode.end_tick.max(kill.tick);
        episode.centroid = kill.pos;
        for (dst, src) in episode.participants.iter_mut().zip(participants) {
            *dst |= src;
        }
        let id = episode.id;
        self.alerts.push(episode);

        // Detection can confirm both sides as separate incidents, rather
        // than merging their forecasts into a single supported kill.
        if let Some(link) = self.reciprocal.get(&id).copied()
            && !link.split
            && self
                .alerts
                .iter()
                .any(|a| a.id == link.other_id && a.primary && a.confirmed_tick.is_some())
        {
            for id in [id, link.other_id] {
                if let Some(link) = self.reciprocal.get_mut(&id) {
                    link.split = true;
                }
            }
        }
    }

    fn detect_skirmishes(&mut self, now_tick: i32, shown: &[Option<Player>; SLOT_COUNT]) {
        let mut damage = [[0.0f32; SLOT_COUNT]; SLOT_COUNT];
        for hit in self
            .pvp_history
            .iter()
            .filter(|hit| hit.tick >= now_tick - SKIRMISH_WINDOW_TICKS && !hit.remote_attacker)
        {
            damage[hit.victim][hit.attacker] += hit.dmg_pct;
        }
        for (victim, by_attacker) in damage.iter().enumerate() {
            let Some(player) = shown[victim].as_ref().filter(|player| {
                player.alive()
                    && player.max_hp > 0
                    && (player.hp as f32) < player.max_hp as f32 * 0.40
            }) else {
                continue;
            };
            if by_attacker.iter().sum::<f32>() < 0.45 {
                continue;
            }
            let Some((attacker, _)) = by_attacker
                .iter()
                .enumerate()
                .filter(|&(slot, &damage)| {
                    damage > 0.0
                        && forecast_pov_alive(shown[slot].as_ref(), self.confirmed_deaths[slot])
                        && shown[slot].as_ref().is_some_and(|opponent| {
                            dist_sq(opponent.position, player.position) <= LINK_RADIUS_SQ
                        })
                })
                .max_by(|a, b| a.1.total_cmp(b.1))
            else {
                continue;
            };
            let mut participants = [false; SLOT_COUNT];
            participants[attacker] = true;
            participants[victim] = true;
            let switch_tick = self.compute_cluster_switch_tick(now_tick, &participants);
            let last_hit = self
                .pvp_history
                .iter()
                .filter(|hit| {
                    hit.victim == victim
                        && !hit.remote_attacker
                        && hit.tick >= now_tick - SKIRMISH_WINDOW_TICKS
                })
                .map(|hit| hit.tick)
                .max()
                .unwrap_or(now_tick);
            self.record_skirmish(
                victim,
                Some(attacker),
                player.position,
                last_hit,
                switch_tick,
                attacker,
                shown,
            );
        }
    }

    fn record_skirmish(
        &mut self,
        victim: usize,
        attacker: Option<usize>,
        pos: [f32; 3],
        tick: i32,
        switch_tick: i32,
        primary_slot: usize,
        shown: &[Option<Player>; SLOT_COUNT],
    ) {
        // The kill can arrive before either pawn's HP update. Do not let
        // earlier damage re-create a forecast for the resolved victim or
        // flip the very same duel back to the losing player.
        if self.alerts.iter().any(|a| {
            a.confirmed_tick.is_some_and(|death| {
                (death.saturating_sub(PVP_WINDOW_TICKS)..=death.saturating_add(PVP_WINDOW_TICKS))
                    .contains(&tick)
            }) && dist_sq(a.centroid, pos) <= MERGE_RADIUS_SQ
                && (a.victim == Some(victim)
                    || (a.confirmed_attacker == Some(victim) && a.victim == attacker))
        }) {
            return;
        }

        // Reuse the major alert when it already covers this action.
        for alert in &mut self.alerts {
            let is_major = matches!(
                alert.kind,
                AlertKind::Teamfight { .. } | AlertKind::MidBoss { contested: true }
            );
            if !is_major {
                continue;
            }
            let near = dist_sq(alert.centroid, pos) <= MERGE_RADIUS_SQ
                && (alert.participants[victim] || attacker.is_some_and(|a| alert.participants[a]));
            let in_time = tick >= alert.switch_tick - (2.0 * TICKS_PER_SECOND) as i32
                && tick <= alert.end_tick + PVP_WINDOW_TICKS;
            if near && in_time {
                alert.end_tick = alert.end_tick.max(tick);
                return;
            }
        }

        let mut participants = [false; SLOT_COUNT];
        participants[victim] = true;
        if let Some(a) = attacker {
            participants[a] = true;
        }

        if let Some(existing) = self.alerts.iter_mut().find(|a| {
            a.kind == AlertKind::Skirmish
                && a.confirmed_tick.is_none()
                && a.victim == Some(victim)
                && (a.end_tick.saturating_sub(PVP_WINDOW_TICKS)
                    ..=a.end_tick.saturating_add(PVP_WINDOW_TICKS))
                    .contains(&tick)
                && dist_sq(a.centroid, pos) <= MERGE_RADIUS_SQ
        }) {
            // A DPS change alone doesn't move the cue. A retired or dead
            // recommendation can continue the incident on a living camera.
            if existing.forecast_retired
                || !forecast_pov_alive(
                    shown[existing.slot].as_ref(),
                    self.confirmed_deaths[existing.slot],
                )
            {
                existing.slot = primary_slot;
                existing.switch_tick = switch_tick;
                existing.forecast_retired = false;
            }
            existing.end_tick = existing.end_tick.max(tick);
            existing.centroid = pos;
            for (dst, src) in existing.participants.iter_mut().zip(participants) {
                *dst |= src;
            }
            return;
        }

        let id = self.next_id;
        self.next_id += 1;
        let forecast = ActiveAlert {
            id,
            slot: primary_slot,
            kind: AlertKind::Skirmish,
            primary: true,
            victim: Some(victim),
            confirmed_tick: None,
            confirmed_attacker: None,
            forecast_retired: false,
            switch_tick,
            end_tick: tick,
            centroid: pos,
            participants,
        };
        self.remember_reciprocal(&forecast);
        self.alerts.push(forecast);
    }

    fn remember_reciprocal(&mut self, forecast: &ActiveAlert) {
        // Link only a unique exact reverse when this forecast is created,
        // before a later assist can alter its participation mask.
        let unlinked = |a: &ActiveAlert| !self.reciprocal.contains_key(&a.id);
        let mut candidates = self
            .alerts
            .iter()
            .filter(|a| unlinked(a) && reciprocal_forecasts(a, forecast));
        let Some(other) = candidates.next() else {
            return;
        };
        if candidates.next().is_some()
            || self
                .alerts
                .iter()
                .any(|a| a.id != other.id && unlinked(a) && reciprocal_forecasts(a, other))
        {
            return;
        }
        let other_id = other.id;
        self.reciprocal.insert(
            forecast.id,
            ReciprocalForecast {
                other_id,
                split: false,
            },
        );
        self.reciprocal.insert(
            other_id,
            ReciprocalForecast {
                other_id: forecast.id,
                split: false,
            },
        );
    }

    fn detect_teamfights(&mut self, now_tick: i32, shown: &[Option<Player>; SLOT_COUNT]) {
        let min_tick = now_tick - PVP_WINDOW_TICKS;
        let hits = self
            .pvp_history
            .iter()
            .filter(|h| h.tick >= min_tick && !h.remote_attacker);
        let mut linked = [[false; SLOT_COUNT]; SLOT_COUNT];
        for hit in hits.clone() {
            linked[hit.attacker][hit.victim] = true;
            linked[hit.victim][hit.attacker] = true;
        }
        let mut ult_used = [false; SLOT_COUNT];
        for ult in self.ult_history.iter().filter(|u| u.tick >= min_tick) {
            ult_used[ult.slot] = true;
        }

        let mut active_nodes: Vec<(usize, [f32; 3])> = Vec::new();
        for (slot, links) in linked.iter().enumerate() {
            if links.iter().any(|&link| link)
                && let Some(pos) = self.slot_pos(slot, shown)
            {
                active_nodes.push((slot, pos));
            }
        }
        if active_nodes.len() < 4 {
            return;
        }

        // Join nearby opponents who interacted. Separate duels in the same
        // area keep their own alerts until their participants trade damage.
        let mut visited = vec![false; active_nodes.len()];
        let mut clusters: Vec<Vec<(usize, [f32; 3])>> = Vec::new();
        for start in 0..active_nodes.len() {
            if visited[start] {
                continue;
            }
            let mut stack = vec![start];
            visited[start] = true;
            let mut comp = Vec::new();
            while let Some(idx) = stack.pop() {
                comp.push(active_nodes[idx]);
                for other in 0..active_nodes.len() {
                    if !visited[other]
                        && linked[active_nodes[idx].0][active_nodes[other].0]
                        && dist_sq(active_nodes[idx].1, active_nodes[other].1) <= LINK_RADIUS_SQ
                    {
                        visited[other] = true;
                        stack.push(other);
                    }
                }
            }
            if comp.len() >= 4 {
                clusters.push(comp);
            }
        }

        for comp in clusters {
            let mut team_a = 0u8;
            let mut team_b = 0u8;
            let mut low_hp = false;
            let mut cluster_ults = 0u8;
            let mut centroid = [0.0f32; 3];
            let mut participants = [false; SLOT_COUNT];

            for &(slot, pos) in &comp {
                participants[slot] = true;
                centroid[0] += pos[0];
                centroid[1] += pos[1];
                centroid[2] += pos[2];
                if slot < 6 {
                    team_a += 1;
                } else {
                    team_b += 1;
                }
                if ult_used[slot] {
                    cluster_ults += 1;
                }
                if let Some(p) = shown[slot].as_ref()
                    && p.max_hp > 0
                    && (p.hp as f32) < p.max_hp as f32 * 0.35
                {
                    low_hp = true;
                }
            }

            // Gate 1: >=2v2 active combatants.
            if team_a < 2 || team_b < 2 {
                continue;
            }
            let mut taken_pct = [0.0f32; SLOT_COUNT];
            let mut dealt_pct = [0.0f32; SLOT_COUNT];
            let mut last_action = min_tick;
            for hit in hits
                .clone()
                .filter(|h| participants[h.attacker] && participants[h.victim])
            {
                taken_pct[hit.victim] += hit.dmg_pct;
                dealt_pct[hit.attacker] += hit.dmg_pct;
                last_action = last_action.max(hit.tick);
            }
            for ult in self.ult_history.iter().filter(|u| participants[u.slot]) {
                last_action = last_action.max(ult.tick);
            }
            let mut recent_kills = [0u8; SLOT_COUNT];
            for kill in self
                .kill_history
                .iter()
                .filter(|k| k.tick >= min_tick && participants[k.victim])
            {
                if let Some(slot) = kill.attacker.filter(|&slot| participants[slot]) {
                    recent_kills[slot] = recent_kills[slot].saturating_add(1);
                    last_action = last_action.max(kill.tick);
                }
            }
            let total_pct = taken_pct.iter().sum::<f32>();
            let had_kill = recent_kills.iter().any(|&count| count > 0);
            let qualified = if comp.len() >= 5 {
                total_pct >= 0.90 || had_kill || cluster_ults >= 1
            } else {
                had_kill || (total_pct >= 1.35 && low_hp) || cluster_ults >= 2
            };
            if !qualified {
                continue;
            }

            let inv_n = 1.0 / comp.len() as f32;
            centroid[0] *= inv_n;
            centroid[1] *= inv_n;
            centroid[2] *= inv_n;

            // Suppress if inside a contested MidBoss pit (MidBoss alert already covers it).
            if self.alerts.iter().any(|a| {
                matches!(a.kind, AlertKind::MidBoss { contested: true })
                    && dist_sq(a.centroid, centroid) <= PIT_CONTEST_RADIUS_SQ
                    && now_tick - a.end_tick <= FIGHT_EXTEND_GAP_TICKS
            }) {
                continue;
            }

            let count = comp.len().min(12) as u8;
            let tf_switch_tick = self.compute_cluster_switch_tick(now_tick, &participants);

            // Pick Primary POV (+ optional opposing Secondary POV, max 2 tiles).
            let (primary_slot, secondary_slot) = self.pick_teamfight_povs(
                &comp,
                tf_switch_tick,
                &dealt_pct,
                &taken_pct,
                &recent_kills,
                &ult_used,
                shown,
            );
            let Some(primary_slot) = primary_slot else {
                continue;
            };

            // Check if we can extend an ongoing Teamfight in-place.
            let mut extended_id: Option<u64> = None;
            for alert in &mut self.alerts {
                if matches!(alert.kind, AlertKind::Teamfight { .. })
                    && now_tick - alert.end_tick <= FIGHT_EXTEND_GAP_TICKS
                    && dist_sq(alert.centroid, centroid) <= MERGE_RADIUS_SQ
                    && alert
                        .participants
                        .iter()
                        .zip(participants)
                        .filter(|(a, b)| **a && *b)
                        .count()
                        >= 2
                {
                    extended_id = Some(alert.id);
                    break;
                }
            }
            if let Some(fight_id) = extended_id {
                for alert in &mut self.alerts {
                    if alert.id == fight_id {
                        if let AlertKind::Teamfight { count: prev } = alert.kind {
                            alert.kind = AlertKind::Teamfight {
                                count: prev.max(count),
                            };
                        }
                        alert.end_tick = alert.end_tick.max(last_action);
                        alert.centroid = centroid;
                        for (dst, &src) in alert.participants.iter_mut().zip(&participants) {
                            *dst |= src;
                        }
                    }
                }
                continue;
            }

            // Merge skirmishes in this same fight and preserve their earlier switch time.
            let mut merged_switch = tf_switch_tick;
            let mut merged = None::<ActiveAlert>;
            self.alerts.retain(|a| {
                if a.kind == AlertKind::Skirmish
                    && (now_tick - a.end_tick).abs() <= FIGHT_UPGRADE_WINDOW_TICKS
                    && dist_sq(a.centroid, centroid) <= MERGE_RADIUS_SQ
                    && a.participants
                        .iter()
                        .zip(participants)
                        .filter(|(a, b)| **a && *b)
                        .count()
                        >= 2
                {
                    merged_switch = merged_switch.min(a.switch_tick);
                    if merged.as_ref().is_none_or(|other| {
                        (
                            a.confirmed_tick.is_some(),
                            a.slot == primary_slot,
                            std::cmp::Reverse(a.id),
                        ) > (
                            other.confirmed_tick.is_some(),
                            other.slot == primary_slot,
                            std::cmp::Reverse(other.id),
                        )
                    }) {
                        merged = Some(a.clone());
                    }
                    return false;
                }
                true
            });

            let id = if let Some(alert) = &merged {
                alert.id
            } else {
                let id = self.next_id;
                self.next_id += 1;
                id
            };
            let confirmed = merged.as_ref().filter(|a| a.confirmed_tick.is_some());
            self.alerts.push(ActiveAlert {
                id,
                slot: confirmed.map_or(primary_slot, |a| a.slot),
                kind: AlertKind::Teamfight { count },
                primary: true,
                victim: confirmed.and_then(|a| a.victim),
                confirmed_tick: confirmed.and_then(|a| a.confirmed_tick),
                confirmed_attacker: confirmed.and_then(|a| a.confirmed_attacker),
                forecast_retired: false,
                switch_tick: merged_switch,
                end_tick: last_action,
                centroid,
                participants,
            });
            if let Some(sec) = secondary_slot.filter(|_| confirmed.is_none()) {
                self.alerts.push(ActiveAlert {
                    id,
                    slot: sec,
                    kind: AlertKind::Teamfight { count },
                    primary: false,
                    victim: None,
                    confirmed_tick: None,
                    confirmed_attacker: None,
                    forecast_retired: false,
                    switch_tick: merged_switch,
                    end_tick: last_action,
                    centroid,
                    participants,
                });
            }
        }
    }

    fn compute_cluster_switch_tick(&self, now_tick: i32, participants: &[bool; SLOT_COUNT]) -> i32 {
        let max_lookback = self.max_warn_lookback_ticks();
        let lookback_start = now_tick - (12.0 * TICKS_PER_SECOND) as i32;
        let mut ticks: Vec<i32> = self
            .pvp_history
            .iter()
            .filter(|h| {
                h.tick >= lookback_start
                    && h.tick <= now_tick
                    && participants[h.attacker]
                    && participants[h.victim]
            })
            .map(|h| h.tick)
            .chain(
                self.ult_history
                    .iter()
                    .filter(|u| {
                        u.tick >= lookback_start && u.tick <= now_tick && participants[u.slot]
                    })
                    .map(|u| u.tick),
            )
            .collect();
        ticks.sort_unstable();
        let mut first_commit = now_tick;
        if let Some(&last) = ticks.last() {
            first_commit = last;
            for pair in ticks.windows(2).rev() {
                if pair[1] - pair[0] > ENGAGEMENT_QUIET_GAP_TICKS {
                    break;
                }
                first_commit = pair[0];
            }
        }
        first_commit
            .saturating_sub(PRE_ROLL_TICKS)
            .max(now_tick - max_lookback)
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_teamfight_povs(
        &self,
        comp: &[(usize, [f32; 3])],
        switch_tick: i32,
        dealt_pct: &[f32; SLOT_COUNT],
        taken_pct: &[f32; SLOT_COUNT],
        recent_kills: &[u8; SLOT_COUNT],
        ult_used: &[bool; SLOT_COUNT],
        shown: &[Option<Player>; SLOT_COUNT],
    ) -> (Option<usize>, Option<usize>) {
        let mut scored: Vec<(usize, f32)> = comp
            .iter()
            .filter_map(|&(slot, _)| {
                let dies_early = self.last_death_tick[slot].is_some_and(|dt| {
                    dt >= switch_tick && dt <= switch_tick + SURVIVAL_LOOKAHEAD_TICKS
                }) || shown[slot].as_ref().is_none_or(|p| !p.alive());
                let mult = if dies_early { 0.25 } else { 1.0 };
                let score = (1.50 * dealt_pct[slot]
                    + 0.40 * taken_pct[slot]
                    + 0.60 * f32::from(recent_kills[slot])
                    + 0.50 * f32::from(ult_used[slot]))
                    * mult;
                Some((slot, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));

        let Some(&(primary, primary_score)) = scored.first() else {
            return (None, None);
        };
        // Pick opposing-team secondary POV only if impactful (>= 40% of primary score).
        let opposing = scored
            .iter()
            .find(|&&(slot, score)| {
                (slot < 6) != (primary < 6) && score >= 0.40 * primary_score && score > 0.10
            })
            .map(|&(slot, _)| slot);
        (Some(primary), opposing)
    }

    fn detect_midboss(
        &mut self,
        now_tick: i32,
        boss: &Objective,
        shown: &[Option<Player>; SLOT_COUNT],
    ) {
        let hist = self.boss_hp_history.entry(boss.entity_index).or_default();
        hist.push_back((now_tick, boss.hp));
        let min_tick = now_tick - PVP_WINDOW_TICKS;
        while hist.front().is_some_and(|&(t, _)| t < min_tick) {
            hist.pop_front();
        }
        let max_recent_hp = hist.iter().map(|&(_, hp)| hp).max().unwrap_or(boss.hp);
        let hp_drop = max_recent_hp - boss.hp;

        let mut hero_dmg = [0i32; SLOT_COUNT];
        let mut total_hero_dmg = 0i32;
        let mut first_hit_tick = now_tick;
        let mut last_hit_tick = min_tick;
        for hit in &self.boss_hits {
            hero_dmg[hit.attacker] += hit.amount;
            total_hero_dmg += hit.amount;
            first_hit_tick = first_hit_tick.min(hit.tick);
            last_hit_tick = last_hit_tick.max(hit.tick);
        }

        // Check if both teams are present near pit or PvP is occurring in pit.
        let mut team_a_near = false;
        let mut team_b_near = false;
        let mut participants = [false; SLOT_COUNT];
        for (slot, maybe_p) in shown.iter().enumerate() {
            if let Some(p) = maybe_p.as_ref()
                && p.alive()
                && dist_sq(p.position, boss.position) <= PIT_CONTEST_RADIUS_SQ
            {
                participants[slot] = true;
                if slot < 6 {
                    team_a_near = true;
                } else {
                    team_b_near = true;
                }
            }
        }
        let contested = team_a_near && team_b_near;
        let fraction = hp_drop as f32 / boss.max_hp as f32;
        if !(fraction >= 0.12 && total_hero_dmg >= 800
            || contested && fraction >= 0.05 && total_hero_dmg > 0)
        {
            return;
        }

        let primary_slot = hero_dmg
            .iter()
            .enumerate()
            .filter(|&(_, &dmg)| dmg > 0)
            .max_by_key(|&(_, &dmg)| dmg)
            .map(|(slot, _)| slot)
            .or_else(|| {
                shown
                    .iter()
                    .enumerate()
                    .filter_map(|(slot, p)| {
                        let p = p.as_ref()?;
                        p.alive()
                            .then_some((slot, dist_sq(p.position, boss.position)))
                    })
                    .filter(|&(_, d)| d <= PIT_CONTEST_RADIUS_SQ)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(slot, _)| slot)
            });
        let Some(primary_slot) = primary_slot else {
            return;
        };

        if let Some(existing) = self.alerts.iter_mut().find(|a| {
            matches!(a.kind, AlertKind::MidBoss { .. })
                && now_tick - a.end_tick <= FIGHT_EXTEND_GAP_TICKS
        }) {
            if let AlertKind::MidBoss { contested: prev } = existing.kind {
                existing.kind = AlertKind::MidBoss {
                    contested: prev || contested,
                };
            }
            existing.end_tick = existing.end_tick.max(last_hit_tick);
            existing.centroid = boss.position;
            return;
        }

        let max_lookback = self.max_warn_lookback_ticks();
        let switch_tick = first_hit_tick
            .saturating_sub(PRE_ROLL_TICKS)
            .max(now_tick - max_lookback);
        let id = self.next_id;
        self.next_id += 1;
        self.alerts.push(ActiveAlert {
            id,
            slot: primary_slot,
            kind: AlertKind::MidBoss { contested },
            primary: true,
            victim: None,
            confirmed_tick: None,
            confirmed_attacker: None,
            forecast_retired: false,
            switch_tick,
            end_tick: last_hit_tick,
            centroid: boss.position,
            participants,
        });
    }

    fn prune_expired(&mut self, clock: f64) {
        let lead = f64::from(self.lead_secs).max(LIVE_HISTORY_SECS);
        let hold = f64::from(POST_EVENT_HOLD_SECS);
        self.alerts.retain(|alert| {
            let active_rem = (f64::from(alert.end_tick) - clock) / TICKS_PER_SECOND + lead;
            active_rem >= -hold
        });
    }

    #[cfg(test)]
    fn test_alert_for_slot(&self, slot: usize, clock: f64) -> Option<&ActiveAlert> {
        self.alerts
            .iter()
            .filter(|a| {
                a.slot == slot
                    && (f64::from(a.end_tick) - clock) / TICKS_PER_SECOND
                        + f64::from(self.lead_secs)
                        >= -f64::from(POST_EVENT_HOLD_SECS)
            })
            .max_by_key(|a| {
                (
                    a.kind.priority(),
                    a.primary,
                    std::cmp::Reverse(a.switch_tick),
                )
            })
    }
}

const COUNTDOWN_TICKS: f64 = 5.0 * TICKS_PER_SECOND;
const LOCK_TICKS: f64 = 1.0 * TICKS_PER_SECOND;
const SEEK_TICKS: f64 = 1.5 * TICKS_PER_SECOND;
const CLOCK_JITTER_TICKS: f64 = 0.125 * TICKS_PER_SECOND;
const FLASH_SECONDS: f64 = 0.22;
const OBSERVED_CLOCK_SKEW_TICKS: f64 = 0.5 * TICKS_PER_SECOND;
const MAX_RED_TAKE_TICKS: f64 = 3.0 * TICKS_PER_SECOND;
const TAKE_MARGIN_TICKS: f64 = 0.5 * TICKS_PER_SECOND;
const FIGHT_TAIL_TICKS: f64 = 1.25 * TICKS_PER_SECOND;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TakePhase {
    Countdown(f32),
    Now { flash: bool },
}

type TakeGrid = [Option<TakePhase>; SLOT_COUNT];

#[derive(Clone, Copy)]
struct RedStart {
    tick: f64,
    wall_secs: f64,
}

#[derive(Clone, Copy)]
struct SelectedTake {
    id: u64,
    red: Option<RedStart>,
}

struct TakeDelivery {
    raw_id: u64,
    dismissed: bool,
}

#[derive(Default)]
pub(crate) struct TakeCueState {
    match_id: Option<u64>,
    last_clock: Option<f64>,
    suspended: bool,
    block_through: Option<f64>,
    selected: [Option<SelectedTake>; SLOT_COUNT],
    delivered: HashMap<u64, TakeDelivery>,
}

// A teamfight's two angles already share an id. A two-way close call can
// instead create one forecast per victim. Only link the exact reverse duel.
fn reciprocal_forecasts(a: &ActiveAlert, b: &ActiveAlert) -> bool {
    a.id != b.id
        && a.kind == AlertKind::Skirmish
        && b.kind == AlertKind::Skirmish
        && a.confirmed_tick.is_none()
        && b.confirmed_tick.is_none()
        && a.victim == Some(b.slot)
        && b.victim == Some(a.slot)
        && a.participants == b.participants
        && a.participants.iter().filter(|&&p| p).count() == 2
        && a.end_tick.abs_diff(b.end_tick) <= SKIRMISH_WINDOW_TICKS as u32
        && dist_sq(a.centroid, b.centroid) <= LINK_RADIUS_SQ
}

impl TakeCueState {
    fn set_selected(&mut self, next: [Option<SelectedTake>; SLOT_COUNT]) {
        for old in self.selected.iter().flatten() {
            if old.red.is_some()
                && !next.iter().flatten().any(|take| take.id == old.id)
                && let Some(delivery) = self.delivered.get_mut(&old.id)
            {
                delivery.dismissed = true;
            }
        }
        self.selected = next;
    }

    pub(crate) fn live_label(
        &self,
        confirmed_pov: Option<usize>,
        match_id: Option<u64>,
        client_tick: Option<f64>,
        rendered_tick: f64,
    ) -> Option<usize> {
        let tick = client_tick.filter(|tick| tick.is_finite())?;
        if !playheads_agree(tick, rendered_tick)
            || (self.match_id == match_id
                && self
                    .last_clock
                    .is_some_and(|last| tick + CLOCK_JITTER_TICKS < last))
        {
            return None;
        }
        // This is the client's confirmed camera, never the take candidate.
        confirmed_pov
    }

    pub(crate) fn update_for_display(
        &mut self,
        alerts: &AlertDirector,
        match_id: Option<u64>,
        playheads: (Option<f64>, f64),
        on_air: Option<usize>,
        available: &[bool; SLOT_COUNT],
        wall_secs: f64,
    ) -> TakeGrid {
        let (client_tick, rendered_tick) = playheads;
        // The bridge is polled after frame playback. A newly valid clock can
        // get here before the corresponding roster; don't spend a cue on it.
        if client_tick.is_some_and(|tick| !playheads_agree(tick, rendered_tick)) {
            return [None; SLOT_COUNT];
        }
        self.update(alerts, match_id, client_tick, on_air, available, wall_secs)
    }

    fn update(
        &mut self,
        alerts: &AlertDirector,
        match_id: Option<u64>,
        client_tick: Option<f64>,
        on_air: Option<usize>,
        available: &[bool; SLOT_COUNT],
        wall_secs: f64,
    ) -> TakeGrid {
        if match_id.is_none() || alerts.last_match.is_some_and(|id| Some(id) != match_id) {
            return [None; SLOT_COUNT];
        }
        if self.match_id != match_id {
            *self = Self {
                match_id,
                ..Self::default()
            };
        }
        let Some(tick) = client_tick.filter(|t| t.is_finite()) else {
            self.suspended = self.last_clock.is_some();
            self.set_selected([None; SLOT_COUNT]);
            return [None; SLOT_COUNT];
        };
        let clock = if let Some(last) = self.last_clock {
            if tick < last - CLOCK_JITTER_TICKS {
                // Don't issue a second take for events before the rewind.
                self.block_through = Some(self.block_through.map_or(last, |t| t.max(last)));
                self.set_selected([None; SLOT_COUNT]);
                return [None; SLOT_COUNT];
            }
            if self.suspended || tick > last + SEEK_TICKS {
                self.block_through = Some(self.block_through.map_or(tick, |t| t.max(tick)));
                self.set_selected([None; SLOT_COUNT]);
            }
            tick.max(last)
        } else {
            tick
        };
        self.suspended = false;
        self.last_clock = Some(clock);

        let block_through = self.block_through;
        let timely = |a: &ActiveAlert| {
            let switch = f64::from(a.switch_tick);
            let expires = a
                .confirmed_tick
                .map_or(f64::from(a.end_tick) + FIGHT_TAIL_TICKS, |death| {
                    f64::from(death) - TAKE_MARGIN_TICKS
                });
            a.primary
                && !a.forecast_retired
                && a.slot < SLOT_COUNT
                && clock < expires
                && switch <= clock + COUNTDOWN_TICKS
                && block_through.is_none_or(|t| switch > t)
        };
        // Hold limits and one-shot attention belong to episodes, not tiles.
        for take in self.selected.iter().flatten() {
            if take
                .red
                .is_some_and(|red| clock - red.tick >= MAX_RED_TAKE_TICKS)
                && let Some(delivery) = self.delivered.get_mut(&take.id)
            {
                delivery.dismissed = true;
            }
        }

        let previous = |id| {
            self.selected
                .iter()
                .flatten()
                .find(|take| take.id == id)
                .copied()
        };
        let rank = |(a, id): (&ActiveAlert, u64)| {
            let prior = previous(id);
            let issued = prior.is_some_and(|take| take.red.is_some());
            let switch = f64::from(a.switch_tick);
            // Never let an amber bar, even a critical one, hide a usable cut.
            (
                issued,
                switch <= clock,
                prior.is_some() && switch <= clock + LOCK_TICKS,
                a.kind.priority(),
                a.confirmed_tick.is_some(),
                prior.is_some(),
                Reverse(a.switch_tick),
                Reverse(id),
                Reverse(a.id),
                Reverse(a.slot),
            )
        };
        let mut choices: [Option<(&ActiveAlert, u64)>; SLOT_COUNT] = [None; SLOT_COUNT];
        for a in alerts.alerts.iter().filter(|a| timely(a)) {
            let (id, reverse) = alerts.reciprocal.get(&a.id).map_or((a.id, None), |link| {
                let canonical = a.id.min(link.other_id);
                if link.split {
                    // Route the existing latch to the angle actually
                    // delivered, even if it wasn't the canonical ID.
                    let owner = self
                        .delivered
                        .get(&canonical)
                        .map_or(canonical, |d| d.raw_id);
                    let fresh = a.id.max(link.other_id);
                    (if a.id == owner { canonical } else { fresh }, None)
                } else {
                    (canonical, Some(link.other_id))
                }
            });
            if self
                .delivered
                .get(&id)
                .is_some_and(|delivery| delivery.dismissed)
            {
                continue;
            }

            let score = rank((a, id));
            let mut live = None::<u64>;
            let mut duplicate = false;
            for pov in alerts
                .alerts
                .iter()
                .filter(|pov| pov.id == a.id || reverse == Some(pov.id))
            {
                // Retired forecasts still identify the episode, not a useful angle.
                if !pov.forecast_retired && on_air == Some(pov.slot) {
                    live = Some(live.map_or(pov.id, |id| id.min(pov.id)));
                }
                // Evidence chooses one useful angle; identity only tracks
                // the one-shot clocks. An amber angle cannot hide red.
                duplicate |= timely(pov) && available[pov.slot] && rank((pov, id)) > score;
            }
            if let Some(raw_id) = live {
                // Already on an angle: hide this bar now, but don't spend
                // a future cut unless the operator stays to cover it.
                let (issued, due, ..) = score;
                if issued || due {
                    self.delivered.insert(
                        id,
                        TakeDelivery {
                            raw_id,
                            dismissed: true,
                        },
                    );
                }
                continue;
            }
            if duplicate || !available[a.slot] {
                continue;
            }
            let choice = &mut choices[a.slot];
            if choice.is_none_or(|other| score > rank(other)) {
                *choice = Some((a, id));
            }
        }

        let mut next = [None; SLOT_COUNT];
        let phases = std::array::from_fn(|slot| {
            let (episode, id) = choices[slot]?;
            let mut take = previous(id).unwrap_or(SelectedTake { id, red: None });
            let remaining = f64::from(episode.switch_tick) - clock;
            // Attribution can move a cut to another camera or push its switch
            // tick back. Keep the original red and flash clocks in either case.
            let phase = if remaining <= 0.0 || take.red.is_some() {
                let red = take.red.get_or_insert(RedStart {
                    tick: clock,
                    wall_secs,
                });
                self.delivered
                    .entry(id)
                    .and_modify(|delivery| delivery.raw_id = episode.id)
                    .or_insert(TakeDelivery {
                        raw_id: episode.id,
                        dismissed: false,
                    });
                TakePhase::Now {
                    flash: wall_secs - red.wall_secs < FLASH_SECONDS,
                }
            } else {
                TakePhase::Countdown((1.0 - remaining / COUNTDOWN_TICKS) as f32)
            };
            next[slot] = Some(take);
            Some(phase)
        });
        self.set_selected(next);
        phases
    }
}

fn playheads_agree(client_tick: f64, rendered_tick: f64) -> bool {
    (client_tick - rendered_tick).abs() <= OBSERVED_CLOCK_SKEW_TICKS
}

// A SourceTV kill packet may precede the pawn's HP update. This death evidence
// applies only to forecast attackers, not to an authoritative take from the
// viewer's earlier, living view.
fn forecast_pov_alive(player: Option<&Player>, death: Option<ConfirmedDeath>) -> bool {
    player.is_some_and(Player::alive) && death.is_none_or(|death| death.respawn_tick.is_some())
}

pub(crate) fn takeable_pov(shown: Option<&Player>, newest: Option<&Player>) -> bool {
    shown.is_some_and(|shown| {
        shown.alive()
            && newest.is_some_and(|newest| newest.pawn_index > 0 && shown.same_player(newest))
    })
}

fn slot_index(slot: Option<u8>) -> Option<usize> {
    slot?
        .checked_sub(1)
        .map(usize::from)
        .filter(|&i| i < SLOT_COUNT)
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

pub(crate) fn update_alerts(mut director: ResMut<Director>, mut alerts: ResMut<AlertDirector>) {
    if director.timeline.source == Source::Live {
        return;
    }
    let clock = director.timeline.clock;
    let active_match = director.active_match;
    let d = &mut *director;
    let events: Vec<Effect> = d.timeline.drain_combat_events().collect();
    alerts.ingest_step(
        clock,
        active_match,
        &d.timeline.shown,
        &d.timeline.objectives,
        events.into_iter(),
    );
}

#[cfg(test)]
mod tests {
    mod recorded_copied_use;
    mod recorded_teamfight;

    use super::*;
    use crate::match_state::{PlayerFlags, ShotDetails};

    fn make_player(slot: u8, team: u8, pos: [f32; 3], hp: i32, max_hp: i32) -> Player {
        Player {
            slot,
            controller_index: i32::from(slot),
            pawn_index: i32::from(slot) + 100,
            hero: u32::from(slot),
            team,
            name: format!("P{slot}"),
            position: pos,
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            eye_angles: [0.0; 2],
            body_yaw: 0.0,
            hp,
            max_hp,
            hidden: false,
            scale: 1.0,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: PlayerFlags {
                alive: hp > 0,
                ..Default::default()
            },
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    fn make_roster() -> [Option<Player>; SLOT_COUNT] {
        std::array::from_fn(|i| {
            let slot = (i + 1) as u8;
            let team = if i < 6 { 2 } else { 3 };
            Some(make_player(slot, team, [0.0, 0.0, 0.0], 1000, 1000))
        })
    }

    fn hit(tick: i32, attacker: u8, victim: u8, amount: i32, pos: [f32; 3]) -> Effect {
        Effect {
            tick,
            kind: EffectKind::Hit,
            team: if attacker <= 6 { 2 } else { 3 },
            slot: Some(attacker),
            target_slot: Some(victim),
            amount,
            position: pos,
            angles: [0.0; 2],
            ability_name: None,
            shot: ShotDetails::default(),
        }
    }

    fn kill(tick: i32, attacker: Option<u8>, victim: u8) -> Effect {
        let mut event = hit(tick, attacker.unwrap_or(victim), victim, 0, [0.0; 3]);
        event.kind = EffectKind::Kill;
        event.slot = attacker;
        event
    }

    #[test]
    fn confirmed_kill_replaces_forecast_for_other_attacker_or_opposite_pov() {
        for (killer, victim, expect_slot) in [(2, 7, 1), (7, 1, 6)] {
            let mut alerts = AlertDirector::default();
            let mut roster = make_roster();
            roster[6].as_mut().unwrap().hp = 330;
            alerts.ingest_step(
                1000.0,
                Some(1),
                &roster,
                &[],
                [hit(1000, 1, 7, 670, [0.0; 3])].into_iter(),
            );
            assert_eq!(alerts.alerts.len(), 1);
            let original_id = alerts.alerts[0].id;
            roster[usize::from(victim - 1)].as_mut().unwrap().hp = 0;
            alerts.ingest_step(
                1032.0,
                Some(1),
                &roster,
                &[],
                [kill(1032, Some(killer), victim)].into_iter(),
            );
            assert_eq!(alerts.alerts.len(), 1, "one episode, not two cameras");
            assert_eq!(
                alerts.alerts[0].slot, expect_slot,
                "kill data replaces forecast POV"
            );
            assert_eq!(
                alerts.alerts[0].id, original_id,
                "updating this episode must not start a new flash"
            );
        }
    }

    #[test]
    fn unattributed_death_and_duplicate_kill_do_not_credit_a_player() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [hit(1000, 1, 7, 20, [0.0; 3])].into_iter(),
        );
        roster[6].as_mut().unwrap().hp = 0;
        alerts.ingest_step(1100.0, Some(1), &roster, &[], std::iter::empty());
        alerts.ingest_step(1108.0, Some(1), &roster, &[], std::iter::empty());
        assert!(
            alerts.kill_history.is_empty(),
            "a recent poke and later death aren't proof of a kill"
        );
        assert!(alerts.alerts.is_empty());
        alerts.ingest_step(
            1110.0,
            Some(1),
            &roster,
            &[],
            [
                kill(1101, None, 7),
                kill(1101, Some(7), 7),
                kill(1101, Some(8), 7),
                kill(1101, Some(2), 7),
                kill(1101, Some(2), 7),
            ]
            .into_iter(),
        );
        assert_eq!(alerts.kill_history.len(), 1);
        assert_eq!(alerts.kill_history[0].attacker, Some(1));
        assert_eq!(alerts.alerts.len(), 1);
    }

    #[test]
    fn delayed_health_update_does_not_restore_losing_pov() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[6].as_mut().unwrap().hp = 330;
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [hit(1000, 1, 7, 670, [0.0; 3])].into_iter(),
        );
        let id = alerts.alerts[0].id;

        // Kill messages and frame HP need not arrive together: slot 1 still
        // looks alive during this step, but slot 7 already killed it.
        alerts.ingest_step(
            1032.0,
            Some(1),
            &roster,
            &[],
            [kill(1032, Some(7), 1)].into_iter(),
        );
        roster[0].as_mut().unwrap().hp = 0;
        alerts.ingest_step(1033.0, Some(1), &roster, &[], std::iter::empty());
        assert_eq!(
            alerts
                .alerts
                .iter()
                .map(|a| (a.id, a.slot))
                .collect::<Vec<_>>(),
            vec![(id, 6)]
        );

        let mut state = TakeCueState::default();
        let available = [true; SLOT_COUNT];
        assert_eq!(
            state.update(&alerts, Some(1), Some(980.0), None, &available, 0.0),
            grid([(6, FLASH)])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1000.0), None, &available, 0.3),
            grid([]),
            "an expired cut cannot light the player who just lost the duel",
        );
    }

    #[test]
    fn close_call_attacker_change_keeps_one_episode() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[6].as_mut().unwrap().hp = 330;
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [hit(1000, 1, 7, 670, [0.0; 3])].into_iter(),
        );
        let id = alerts.alerts[0].id;
        alerts.ingest_step(
            1010.0,
            Some(1),
            &roster,
            &[],
            [hit(1010, 2, 7, 700, [0.0; 3])].into_iter(),
        );
        assert_eq!(alerts.alerts.len(), 1);
        assert_eq!(alerts.alerts[0].id, id);
        // Keep the forecast stable; the authoritative event can change POV.
        assert_eq!(alerts.alerts[0].slot, 0);
        alerts.ingest_step(
            1020.0,
            Some(1),
            &roster,
            &[],
            [kill(1020, Some(2), 7)].into_iter(),
        );
        assert_eq!(alerts.alerts.len(), 1);
        assert_eq!((alerts.alerts[0].id, alerts.alerts[0].slot), (id, 1));
    }

    #[test]
    fn unrelated_kill_never_leaves_a_dead_forecast_pov() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[6].as_mut().unwrap().hp = 330;
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [hit(1000, 1, 7, 670, [0.0; 3])].into_iter(),
        );
        let original_id = alerts.alerts[0].id;
        roster[0].as_mut().unwrap().hp = 0;
        alerts.ingest_step(
            1032.0,
            Some(1),
            &roster,
            &[],
            [kill(1032, Some(8), 1)].into_iter(),
        );
        let mut cue = TakeCueState::default();
        let available = [true; SLOT_COUNT];
        assert_eq!(
            cue.update(&alerts, Some(1), Some(980.0), None, &available, 0.0),
            grid([(7, FLASH)])
        );
        assert_eq!(
            cue.update(&alerts, Some(1), Some(1000.0), None, &available, 0.3),
            grid([])
        );
        alerts.ingest_step(
            1040.0,
            Some(1),
            &roster,
            &[],
            [hit(1040, 2, 7, 500, [0.0; 3])].into_iter(),
        );
        // The valid new attacker can continue the forecast, without a new episode id.
        let forecast = alerts.alerts.iter().find(|a| a.id == original_id).unwrap();
        assert_eq!(forecast.slot, 1);
        assert_eq!(
            cue.update(&alerts, Some(1), Some(1040.0), None, &available, 0.9),
            grid([(1, FLASH)])
        );
    }

    #[test]
    fn take_targets_displayed_living_pov_even_if_ingest_head_is_dead() {
        let shown = make_player(1, 2, [0.0; 3], 500, 1000);
        let mut future = shown.clone();
        future.hp = 0;
        assert!(takeable_pov(Some(&shown), Some(&future)));
        assert!(!takeable_pov(Some(&future), Some(&shown)));
        future.hero += 1;
        assert!(!takeable_pov(Some(&shown), Some(&future)));
    }

    #[test]
    fn conflicting_finisher_messages_do_not_overwrite_that_life() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        alerts.ingest_step(980.0, Some(1), &roster, &[], std::iter::empty());
        roster[6].as_mut().unwrap().hp = 0;
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [kill(1000, Some(1), 7)].into_iter(),
        );
        alerts.ingest_step(
            1009.0,
            Some(1),
            &roster,
            &[],
            [kill(1009, Some(2), 7)].into_iter(),
        );
        assert_eq!(alerts.kill_history.len(), 1);
        assert_eq!(alerts.kill_history[0].attacker, Some(0));
        assert_eq!(
            alerts
                .alerts
                .iter()
                .find(|a| a.confirmed_tick.is_some())
                .unwrap()
                .slot,
            0
        );

        // A genuine new life allows another kill, but late packets stamped
        // before that respawn must not become the new finisher.
        roster[6].as_mut().unwrap().hp = 1000;
        alerts.ingest_step(
            1090.0,
            Some(1),
            &roster,
            &[],
            [kill(1020, Some(2), 7)].into_iter(),
        );
        assert_eq!(alerts.kill_history.len(), 1);
        roster[6].as_mut().unwrap().hp = 0;
        alerts.ingest_step(
            1160.0,
            Some(1),
            &roster,
            &[],
            [kill(1160, Some(2), 7)].into_iter(),
        );
        assert_eq!(alerts.kill_history.len(), 2);
        assert_eq!(alerts.kill_history[1].attacker, Some(1));
    }

    #[test]
    fn confirmed_live_label_requires_current_non_rewound_playhead() {
        let mut state = TakeCueState::default();
        let alerts = AlertDirector::default();
        let available = [true; SLOT_COUNT];
        state.update(&alerts, Some(1), Some(6464.0), Some(3), &available, 0.0);
        assert_eq!(
            state.live_label(Some(3), Some(1), Some(6464.0), 6464.0),
            Some(3)
        );
        // Fresh POV telemetry is not sufficient with a frozen clock.
        assert_eq!(state.live_label(Some(3), Some(1), None, 6464.0), None);
        // The presentation and clock can differ while catching up to the bridge.
        assert_eq!(
            state.live_label(Some(3), Some(1), Some(6464.0), 6200.0),
            None
        );
        state.update(&alerts, Some(1), Some(6200.0), Some(3), &available, 1.0);
        assert_eq!(
            state.live_label(Some(3), Some(1), Some(6200.0), 6200.0),
            None
        );
        assert_eq!(
            state.live_label(Some(3), Some(1), Some(6464.0), 6464.0),
            Some(3)
        );
    }

    #[test]
    fn continuous_unconfirmed_fight_cannot_hold_red_forever() {
        let mut state = TakeCueState::default();
        let mut alerts = AlertDirector::default();
        let available = [true; SLOT_COUNT];
        let mut ongoing = cue_episode(1, 0, 1200, 1300);
        ongoing.confirmed_tick = None;
        ongoing.confirmed_attacker = None;
        ongoing.kind = AlertKind::Teamfight { count: 6 };
        alerts.alerts.push(ongoing);
        assert_eq!(
            state.update(&alerts, Some(1), Some(1200.0), None, &available, 0.0),
            grid([(0, FLASH)])
        );
        alerts.alerts.push(cue_episode(2, 1, 1380, 1500));
        for (tick, expected) in [
            (1264, grid([(0, RED), (1, TakePhase::Countdown(0.6375))])),
            (1328, grid([(0, RED), (1, TakePhase::Countdown(0.8375))])),
            (1392, grid([(1, FLASH)])),
        ] {
            alerts.alerts[0].end_tick = tick + 256;
            assert_eq!(
                at(&mut state, &alerts, tick, f64::from(tick - 1200) / 64.0),
                expected
            );
        }
        alerts.alerts[0].end_tick = 1800;
        assert_eq!(
            state.update(&alerts, Some(1), Some(1470.0), None, &available, 4.3),
            grid([])
        );
    }

    #[test]
    fn confirmed_kill_chain_yields_the_take_after_three_seconds() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[6].as_mut().unwrap().hp = 330;
        let hits = [
            hit(1000, 1, 7, 670, [0.0; 3]),
            hit(1000, 1, 8, 410, [0.0; 3]),
            hit(1000, 2, 8, 300, [0.0; 3]),
            hit(1000, 1, 9, 10, [0.0; 3]),
        ];
        alerts.ingest_step(1000.0, Some(1), &roster, &[], hits.into_iter());
        let initial = alerts.alerts.iter().find(|a| a.primary).unwrap();
        let incident = initial.id;
        assert_eq!((initial.slot, initial.switch_tick), (0, 904));
        for (tick, victim) in [(1200, 7), (1400, 8), (1600, 9)] {
            roster[usize::from(victim - 1)].as_mut().unwrap().hp = 0;
            alerts.ingest_step(
                f64::from(tick),
                Some(1),
                &roster,
                &[],
                [kill(tick, Some(1), victim)].into_iter(),
            );
        }
        let chain = alerts.alerts.iter().find(|a| a.id == incident).unwrap();
        assert_eq!(
            (chain.slot, chain.switch_tick, chain.confirmed_tick),
            (0, 904, Some(1600))
        );
        alerts.alerts.push(cue_episode(101, 3, 1096, 1250));

        let mut state = TakeCueState::default();
        for (tick, expected) in [
            (904, grid([(0, FLASH), (3, TakePhase::Countdown(0.4))])),
            (968, grid([(0, RED), (3, TakePhase::Countdown(0.6))])),
            (1032, grid([(0, RED), (3, TakePhase::Countdown(0.8))])),
            (1096, grid([(3, FLASH)])),
            (1160, grid([(3, RED)])),
            (1224, grid([])),
        ] {
            assert_eq!(
                at(&mut state, &alerts, tick, f64::from(tick - 904) / 64.0),
                expected
            );
        }
    }

    #[test]
    fn authoritative_death_retires_losing_forecast_before_hp_update() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[6].as_mut().unwrap().hp = 330;
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [hit(1000, 1, 7, 670, [0.0; 3])].into_iter(),
        );
        let id = alerts.alerts[0].id;

        // A different fight kills slot 1, but this frame still reports it alive.
        alerts.ingest_step(
            1032.0,
            Some(1),
            &roster,
            &[],
            [kill(1032, Some(8), 1)].into_iter(),
        );
        assert!(roster[0].as_ref().unwrap().alive());
        let mut state = TakeCueState::default();
        let available = [true; SLOT_COUNT];
        assert_eq!(
            state.update(&alerts, Some(1), Some(980.0), None, &available, 0.0),
            grid([(7, FLASH)])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1000.0), None, &available, 0.3),
            grid([])
        );
        assert!(
            alerts
                .alerts
                .iter()
                .find(|a| a.id == id)
                .unwrap()
                .forecast_retired
        );

        // A new, living lead can still take over the same incident.
        roster[0].as_mut().unwrap().hp = 0;
        alerts.ingest_step(1033.0, Some(1), &roster, &[], std::iter::empty());
        alerts.ingest_step(
            1040.0,
            Some(1),
            &roster,
            &[],
            [hit(1040, 2, 7, 500, [0.0; 3])].into_iter(),
        );
        let episode = alerts.alerts.iter().find(|a| a.id == id).unwrap();
        assert_eq!((episode.slot, episode.forecast_retired), (1, false));
    }

    #[test]
    fn preview_catchup_does_not_consume_first_take() {
        let mut state = TakeCueState::default();
        let mut alerts = AlertDirector::default();
        let available = [true; SLOT_COUNT];
        alerts.alerts.push(cue_episode(1, 0, 1200, 1450));
        assert_eq!(
            state.update_for_display(
                &alerts,
                Some(1),
                (Some(1200.0), 1800.0),
                None,
                &available,
                0.0
            ),
            grid([])
        );
        assert_eq!(
            state.update_for_display(
                &alerts,
                Some(1),
                (Some(1200.0), 1200.0),
                None,
                &available,
                0.3
            ),
            grid([(0, FLASH)])
        );
        assert_eq!(
            state.update_for_display(
                &alerts,
                Some(1),
                (Some(1264.0), 1200.0),
                None,
                &available,
                1.0
            ),
            grid([])
        );
        assert_eq!(
            state.update_for_display(
                &alerts,
                Some(1),
                (Some(1264.0), 1264.0),
                None,
                &available,
                1.1
            ),
            grid([(0, RED)])
        );
    }

    fn cue_episode(id: u64, slot: usize, switch_tick: i32, kill_tick: i32) -> ActiveAlert {
        ActiveAlert {
            id,
            slot,
            kind: AlertKind::Skirmish,
            primary: true,
            victim: Some(11),
            confirmed_tick: Some(kill_tick),
            confirmed_attacker: Some(slot),
            forecast_retired: false,
            switch_tick,
            end_tick: kill_tick,
            centroid: [0.0; 3],
            participants: [false; SLOT_COUNT],
        }
    }

    const FLASH: TakePhase = TakePhase::Now { flash: true };
    const RED: TakePhase = TakePhase::Now { flash: false };

    fn grid<const N: usize>(entries: [(usize, TakePhase); N]) -> [Option<TakePhase>; SLOT_COUNT] {
        let mut result = [None; SLOT_COUNT];
        for (slot, phase) in entries {
            result[slot] = Some(phase);
        }
        result
    }

    fn at(
        state: &mut TakeCueState,
        alerts: &AlertDirector,
        tick: i32,
        wall: f64,
    ) -> [Option<TakePhase>; SLOT_COUNT] {
        let t = f64::from(tick);
        state.update_for_display(
            alerts,
            Some(1),
            (Some(t), t),
            None,
            &[true; SLOT_COUNT],
            wall,
        )
    }

    #[test]
    fn multicue_overlapping_windows_start_and_expire_independently() {
        let mut alerts = AlertDirector::default();
        let mut state = TakeCueState::default();
        alerts.alerts.push(cue_episode(1, 0, 1200, 1350));
        let mut other = cue_episode(2, 1, 1260, 1440);
        other.victim = Some(10);
        alerts.alerts.push(other);
        assert_eq!(
            at(&mut state, &alerts, 1100, 0.0),
            grid([
                (0, TakePhase::Countdown(0.6875)),
                (1, TakePhase::Countdown(0.5))
            ])
        );
        alerts.alerts[1].kind = AlertKind::Teamfight { count: 6 };
        assert_eq!(
            at(&mut state, &alerts, 1150, 0.8),
            grid([
                (0, TakePhase::Countdown(0.84375)),
                (1, TakePhase::Countdown(0.65625))
            ])
        );
        assert_eq!(
            at(&mut state, &alerts, 1200, 1.6),
            grid([(0, FLASH), (1, TakePhase::Countdown(0.8125))])
        );
        assert_eq!(
            at(&mut state, &alerts, 1260, 2.5),
            grid([(0, RED), (1, FLASH)])
        );
        assert_eq!(
            at(&mut state, &alerts, 1274, 2.719),
            grid([(0, RED), (1, FLASH)])
        );
        assert_eq!(
            at(&mut state, &alerts, 1275, 2.721),
            grid([(0, RED), (1, RED)])
        );
        assert_eq!(at(&mut state, &alerts, 1318, 3.4), grid([(1, RED)]));
        assert_eq!(at(&mut state, &alerts, 1408, 4.9), grid([]));
    }

    #[test]
    fn multicue_three_adjacent_independent_kills_survive_duplicate_packets() {
        let mut alerts = AlertDirector::default();
        let roster = make_roster();
        alerts.ingest_step(
            1400.0,
            Some(1),
            &roster,
            &[],
            [
                kill(1400, Some(1), 7),
                kill(1400, Some(1), 7),
                kill(1400, Some(2), 8),
                kill(1400, Some(3), 9),
            ]
            .into_iter(),
        );
        assert_eq!(alerts.alerts.len(), 3);
        let tick = alerts.alerts[0].switch_tick;
        assert_eq!(
            at(&mut TakeCueState::default(), &alerts, tick, 0.0),
            grid([(0, FLASH), (1, FLASH), (2, FLASH)])
        );
    }

    #[test]
    fn multicue_same_fight_has_one_primary_and_either_live_angle_consumes_only_it() {
        let mut alerts = AlertDirector::default();
        let mut fight = cue_episode(1, 0, 1200, 1450);
        fight.kind = AlertKind::Teamfight { count: 5 };
        fight.confirmed_tick = None;
        fight.confirmed_attacker = None;
        let mut secondary = fight.clone();
        secondary.slot = 6;
        secondary.primary = false;
        alerts
            .alerts
            .extend([secondary, fight, cue_episode(2, 4, 1200, 1400)]);
        let all = [true; SLOT_COUNT];
        for live in [0, 6] {
            let mut state = TakeCueState::default();
            assert_eq!(
                at(&mut state, &alerts, 1200, 0.0),
                grid([(0, FLASH), (4, FLASH)])
            );
            let t = (Some(1220.0), 1220.0);
            assert_eq!(
                state.update_for_display(&alerts, Some(1), t, Some(live), &all, 0.31),
                grid([(4, RED)])
            );
            assert_eq!(state.live_label(Some(live), Some(1), t.0, t.1), Some(live));
            assert_eq!(at(&mut state, &alerts, 1240, 0.6), grid([(4, RED)]));
            // Starting on an alternate angle also consumes the episode in Focus.
            let mut state = TakeCueState::default();
            let focused = std::array::from_fn(|slot| slot == live);
            assert_eq!(
                state.update_for_display(&alerts, Some(1), t, Some(live), &focused, 0.0),
                grid([])
            );
            assert_eq!(at(&mut state, &alerts, 1240, 0.3), grid([(4, FLASH)]));
        }
    }

    #[test]
    fn multicue_reciprocal_forecasts_share_one_take_but_not_a_neighboring_duel() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        for slot in [0, 6, 7] {
            roster[slot].as_mut().unwrap().hp = 330;
        }
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            [
                hit(1000, 1, 7, 670, [0.0; 3]),
                hit(1000, 7, 1, 670, [0.0; 3]),
                hit(1000, 2, 8, 670, [0.0; 3]),
            ]
            .into_iter(),
        );
        let mut state = TakeCueState::default();
        // Forecast for victim 1 was emitted first; victim 7's reverse view is not another fight.
        alerts.alerts.reverse();
        assert_eq!(
            at(&mut state, &alerts, 930, 0.0),
            grid([(1, FLASH), (6, FLASH)])
        );
        // The confirmation changes angle and moves the switch tick, not the flash epoch.
        alerts.ingest_step(
            1040.0,
            Some(1),
            &roster,
            &[],
            [kill(1040, Some(1), 7)].into_iter(),
        );
        assert_eq!(
            at(&mut state, &alerts, 960, 0.5),
            grid([(0, RED), (1, RED)])
        );
    }

    fn reciprocal_roster() -> [Option<Player>; SLOT_COUNT] {
        let mut roster = make_roster();
        for slot in [0, 6] {
            roster[slot].as_mut().unwrap().hp = 330;
        }
        roster
    }

    #[test]
    fn multicue_latch_survives_reciprocal_teamfight_upgrade() {
        for already_live in [false, true] {
            let mut alerts = AlertDirector::default();
            let roster = reciprocal_roster();
            alerts.ingest_step(
                1000.0,
                Some(1),
                &roster,
                &[],
                [
                    hit(1000, 1, 7, 670, [0.0; 3]),
                    hit(1000, 7, 1, 670, [0.0; 3]),
                ]
                .into_iter(),
            );
            assert!(alerts.alerts.iter().any(|a| a.id == 1 && a.slot == 6));
            assert!(alerts.alerts.iter().any(|a| a.id == 2 && a.slot == 0));
            let mut state = TakeCueState::default();
            let phases = state.update_for_display(
                &alerts,
                Some(1),
                (Some(930.0), 930.0),
                already_live.then_some(6),
                &[true; SLOT_COUNT],
                0.0,
            );
            assert_eq!(
                phases,
                if already_live {
                    grid([])
                } else {
                    grid([(6, FLASH)])
                }
            );

            alerts.ingest_step(
                1040.0,
                Some(1),
                &roster,
                &[],
                [
                    hit(1040, 1, 8, 200, [0.0; 3]),
                    hit(1040, 2, 7, 100, [0.0; 3]),
                ]
                .into_iter(),
            );
            assert!(!alerts.alerts.iter().any(|a| a.id == 1));
            assert!(alerts.alerts.iter().any(|a| a.id == 2
                && a.slot == 0
                && a.primary
                && a.kind == AlertKind::Teamfight { count: 4 }));
            alerts.alerts.push(cue_episode(90, 4, 970, 1300));
            assert_eq!(
                at(&mut state, &alerts, 970, 0.625),
                if already_live {
                    grid([(4, FLASH)])
                } else {
                    grid([(0, RED), (4, FLASH)])
                }
            );

            // Kill attribution can shift this upgraded episode again. Its
            // original attention and red clocks must still follow it.
            alerts.ingest_step(
                1072.0,
                Some(1),
                &roster,
                &[],
                [kill(1072, Some(2), 7)].into_iter(),
            );
            assert!(
                alerts
                    .alerts
                    .iter()
                    .any(|a| a.id == 2 && a.slot == 1 && a.confirmed_tick == Some(1072))
            );
            assert_eq!(
                at(&mut state, &alerts, 1000, 1.1),
                if already_live {
                    grid([(4, RED)])
                } else {
                    grid([(1, RED), (4, RED)])
                }
            );
        }
    }

    #[test]
    fn multicue_latch_survives_prune_of_oldest_reciprocal_forecast() {
        for already_live in [false, true] {
            let mut alerts = AlertDirector::default();
            let mut roster = make_roster();
            roster[0].as_mut().unwrap().hp = 330;
            alerts.ingest_step(
                1000.0,
                Some(1),
                &roster,
                &[],
                [hit(1000, 7, 1, 670, [0.0; 3])].into_iter(),
            );
            roster[6].as_mut().unwrap().hp = 330;
            alerts.ingest_step(
                1128.0,
                Some(1),
                &roster,
                &[],
                [hit(1128, 1, 7, 670, [0.0; 3])].into_iter(),
            );
            assert_eq!(alerts.alerts.len(), 2);
            assert_eq!(
                (alerts.alerts[0].switch_tick, alerts.alerts[0].end_tick),
                (904, 1000)
            );
            assert_eq!(
                (alerts.alerts[1].switch_tick, alerts.alerts[1].end_tick),
                (904, 1128)
            );
            let oldest = alerts.alerts[0].id;
            let newer = alerts.alerts[1].id;
            let mut state = TakeCueState::default();
            let lead = 2848.0; // 44.5 s, short of the 45 s live buffer.
            alerts.prune_expired(904.0 + lead);
            let phases = state.update_for_display(
                &alerts,
                Some(1),
                (Some(904.0), 904.0),
                already_live.then_some(0),
                &[true; SLOT_COUNT],
                0.0,
            );
            assert_eq!(
                phases,
                if already_live {
                    grid([])
                } else {
                    grid([(6, FLASH)])
                }
            );
            for tick in [968, 1032, 1096] {
                alerts.prune_expired(f64::from(tick) + lead);
                let phases = at(&mut state, &alerts, tick, f64::from(tick - 904) / 64.0);
                if already_live {
                    assert_eq!(phases, grid([]));
                }
            }
            assert!(alerts.alerts.iter().any(|a| a.id == oldest));
            alerts.alerts.push(cue_episode(90, 4, 1161, 1300));
            alerts.prune_expired(1161.0 + lead);
            assert!(!alerts.alerts.iter().any(|a| a.id == oldest));
            assert!(alerts.alerts.iter().any(|a| a.id == newer));
            assert_eq!(at(&mut state, &alerts, 1161, 4.0), grid([(4, FLASH)]));
        }
    }

    #[test]
    fn multicue_latch_due_reverse_angle_beats_older_countdown() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        alerts.ingest_step(
            800.0,
            Some(1),
            &roster,
            &[],
            [hit(800, 7, 1, 10, [0.0; 3])].into_iter(),
        );
        alerts.update_lead_from_client(10.0, 5.0);
        roster[0].as_mut().unwrap().hp = 320;
        alerts.ingest_step(
            950.0,
            Some(1),
            &roster,
            &[],
            [hit(950, 7, 1, 670, [0.0; 3])].into_iter(),
        );
        alerts.clear_client_sync();
        roster[6].as_mut().unwrap().hp = 330;
        alerts.ingest_step(
            966.0,
            Some(1),
            &roster,
            &[],
            [hit(966, 1, 7, 670, [0.0; 3])].into_iter(),
        );
        assert_eq!(alerts.alerts.len(), 2);
        assert_eq!(
            (alerts.alerts[0].slot, alerts.alerts[0].switch_tick),
            (6, 726)
        );
        assert_eq!(
            (alerts.alerts[1].slot, alerts.alerts[1].switch_tick),
            (0, 704)
        );
        let mut state = TakeCueState::default();
        assert_eq!(at(&mut state, &alerts, 704, 0.0), grid([(0, FLASH)]));
        assert_eq!(at(&mut state, &alerts, 730, 0.4), grid([(0, RED)]));
    }

    #[test]
    fn multicue_latch_live_covers_current_cut_not_future_cut_on_same_tile() {
        let mut alerts = AlertDirector::default();
        alerts.alerts.extend([
            cue_episode(1, 4, 1200, 1280),
            cue_episode(2, 4, 1470, 1650),
            cue_episode(3, 5, 1200, 1320),
        ]);
        let mut state = TakeCueState::default();
        assert_eq!(
            state.update_for_display(
                &alerts,
                Some(1),
                (Some(1200.0), 1200.0),
                Some(4),
                &[true; SLOT_COUNT],
                0.0
            ),
            grid([(5, FLASH)])
        );
        assert_eq!(
            at(&mut state, &alerts, 1240, 0.625),
            grid([(4, TakePhase::Countdown(0.28125)), (5, RED)])
        );
        assert_eq!(
            at(&mut state, &alerts, 1320, 1.875),
            grid([(4, TakePhase::Countdown(0.53125))])
        );
        assert_eq!(
            at(&mut state, &alerts, 1400, 3.125),
            grid([(4, TakePhase::Countdown(0.78125))])
        );
        assert_eq!(at(&mut state, &alerts, 1470, 4.219), grid([(4, FLASH)]));
    }

    #[test]
    fn multicue_ingest_pairs_reciprocal_forecasts_before_delayed_hud() {
        for batched in [false, true] {
            let mut alerts = AlertDirector::default();
            let mut roster = reciprocal_roster();
            let first = hit(1000, 7, 1, 670, [0.0; 3]);
            let reverse = hit(1004, 1, 7, 670, [0.0; 3]);
            if batched {
                alerts.ingest_step(1004.0, Some(1), &roster, &[], [first, reverse].into_iter());
            } else {
                alerts.ingest_step(1000.0, Some(1), &roster, &[], [first].into_iter());
                alerts.ingest_step(1004.0, Some(1), &roster, &[], [reverse].into_iter());
            }
            assert_eq!(
                alerts
                    .alerts
                    .iter()
                    .map(|a| (a.id, a.slot))
                    .collect::<Vec<_>>(),
                [(1, 6), (2, 0)]
            );

            let mut state = TakeCueState::default();
            // The input head is 20 s ahead. Nothing is in the HUD window yet.
            assert_eq!(at(&mut state, &alerts, 1004 - 20 * 64, 0.0), grid([]));
            roster[7].as_mut().unwrap().hp = 330;
            alerts.ingest_step(
                1040.0,
                Some(1),
                &roster,
                &[],
                [
                    hit(1040, 2, 7, 700, [0.0; 3]),
                    hit(1040, 3, 8, 670, [0.0; 3]),
                ]
                .into_iter(),
            );
            let forecast = alerts.alerts.iter().find(|a| a.id == 2).unwrap();
            assert_eq!(forecast.slot, 0);
            assert!(
                forecast.participants[0] && forecast.participants[1] && forecast.participants[6]
            );
            assert_eq!(alerts.alerts.len(), 3);

            // Replay flushes the input in batches; first eligible draw is
            // after the original reciprocal shape changed on the ingest head.
            let mut state = TakeCueState::default();
            alerts.prune_expired(944.0 + 20.0 * 64.0);
            assert_eq!(
                at(&mut state, &alerts, 944, 0.0),
                grid([(2, FLASH), (6, FLASH)])
            );
        }
    }

    #[test]
    fn multicue_ingest_separates_confirmed_kills_from_one_reciprocal_forecast_pair() {
        for present_first_kill in [false, true] {
            let mut alerts = AlertDirector::default();
            let mut roster = reciprocal_roster();
            alerts.ingest_step(
                1000.0,
                Some(1),
                &roster,
                &[],
                [
                    hit(1000, 1, 7, 670, [0.0; 3]),
                    hit(1000, 7, 1, 670, [0.0; 3]),
                ]
                .into_iter(),
            );
            let mut state = TakeCueState::default();
            assert_eq!(at(&mut state, &alerts, 930, 0.0), grid([(6, FLASH)]));

            for (slot, x) in [(0, -2000.0), (7, -2000.0), (6, 2000.0), (1, 2000.0)] {
                roster[slot].as_mut().unwrap().position[0] = x;
            }
            alerts.ingest_step(
                1100.0,
                Some(1),
                &roster,
                &[],
                [kill(1100, Some(2), 7)].into_iter(),
            );
            if present_first_kill {
                assert_eq!(at(&mut state, &alerts, 950, 0.3125), grid([(1, RED)]));
            }

            alerts.ingest_step(
                1120.0,
                Some(1),
                &roster,
                &[],
                [kill(1120, Some(8), 1)].into_iter(),
            );
            let confirmed = alerts
                .alerts
                .iter()
                .filter(|a| a.confirmed_tick.is_some())
                .map(|a| (a.id, a.slot, a.centroid[0]))
                .collect::<Vec<_>>();
            assert_eq!(confirmed, [(2, 1, 2000.0), (1, 7, -2000.0)]);
            let expected = if present_first_kill {
                [(1, RED), (7, FLASH)]
            } else {
                [(1, FLASH), (7, RED)]
            };
            assert_eq!(at(&mut state, &alerts, 970, 0.625), grid(expected));
            assert_eq!(
                at(&mut state, &alerts, 990, 0.9375),
                grid([(1, RED), (7, RED)])
            );
        }
    }

    #[test]
    fn multicue_live_guard_retired_reverse_cannot_consume_confirmed_take() {
        for covered_before_confirmation in [false, true] {
            let mut alerts = AlertDirector::default();
            let roster = reciprocal_roster();
            let all = [true; SLOT_COUNT];
            alerts.ingest_step(
                1000.0,
                Some(1),
                &roster,
                &[],
                [
                    hit(1000, 1, 7, 670, [0.0; 3]),
                    hit(1000, 7, 1, 670, [0.0; 3]),
                ]
                .into_iter(),
            );
            let mut state = TakeCueState::default();
            if covered_before_confirmation {
                assert_eq!(
                    state.update_for_display(
                        &alerts,
                        Some(1),
                        (Some(930.0), 930.0),
                        Some(6),
                        &all,
                        0.0
                    ),
                    grid([])
                );
            }
            alerts.ingest_step(
                1100.0,
                Some(1),
                &roster,
                &[],
                [kill(1100, Some(2), 7)].into_iter(),
            );
            assert!(
                alerts
                    .alerts
                    .iter()
                    .any(|a| a.id == 1 && a.slot == 6 && a.forecast_retired)
            );
            assert!(
                alerts
                    .alerts
                    .iter()
                    .any(|a| a.id == 2 && a.slot == 1 && a.confirmed_tick == Some(1100))
            );

            // At the delayed playhead the losing pawn can still be LIVE,
            // but that POV no longer covers the selected winning angle.
            let t = (Some(950.0), 950.0);
            let expected = if covered_before_confirmation {
                grid([])
            } else {
                grid([(1, FLASH)])
            };
            assert_eq!(
                state.update_for_display(&alerts, Some(1), t, Some(6), &all, 0.3125),
                expected
            );
            assert_eq!(state.live_label(Some(6), Some(1), t.0, t.1), Some(6));
            let t = (Some(970.0), 970.0);
            assert_eq!(
                state.update_for_display(&alerts, Some(1), t, Some(1), &all, 0.625),
                grid([])
            );
            assert_eq!(at(&mut state, &alerts, 990, 0.9375), grid([]));
        }
    }

    #[test]
    fn multicue_live_guard_current_confirmed_angle_consumes_ordinary_cut() {
        let mut alerts = AlertDirector::default();
        alerts.alerts.push(cue_episode(1, 2, 1200, 1450));
        let mut state = TakeCueState::default();
        let all = [true; SLOT_COUNT];
        assert_eq!(
            state.update_for_display(&alerts, Some(1), (Some(1200.0), 1200.0), Some(2), &all, 0.0),
            grid([])
        );
        assert_eq!(at(&mut state, &alerts, 1220, 0.3125), grid([]));
    }

    #[test]
    fn multicue_slot_arbitration_is_stable_and_local() {
        for reverse in [false, true] {
            let mut alerts = AlertDirector::default();
            let mut preferred = cue_episode(3, 5, 1260, 1490);
            preferred.kind = AlertKind::Teamfight { count: 5 };
            alerts.alerts.extend([
                cue_episode(1, 5, 1200, 1350),
                preferred,
                cue_episode(2, 8, 1100, 1400),
            ]);
            if reverse {
                alerts.alerts.reverse();
            }
            let mut state = TakeCueState::default();
            assert_eq!(
                at(&mut state, &alerts, 1100, 0.0),
                grid([(5, TakePhase::Countdown(0.5)), (8, FLASH)])
            );
            // Changing the selected episode's camera frees its old slot, not a second flash.
            assert_eq!(
                at(&mut state, &alerts, 1180, 1.25),
                grid([(5, TakePhase::Countdown(0.75)), (8, RED)])
            );
            assert_eq!(
                at(&mut state, &alerts, 1260, 2.5),
                grid([(5, FLASH), (8, RED)])
            );
            let moved = alerts.alerts.iter_mut().find(|a| a.id == 3).unwrap();
            moved.slot = 3;
            moved.switch_tick = 1310;
            assert_eq!(
                at(&mut state, &alerts, 1280, 2.9),
                grid([(3, RED), (5, FLASH), (8, RED)])
            );
        }
    }

    #[test]
    fn multicue_ready_take_beats_higher_priority_future_cut_on_same_tile() {
        let mut alerts = AlertDirector::default();
        let mut future = cue_episode(2, 4, 1320, 1500);
        future.kind = AlertKind::Teamfight { count: 6 };
        alerts
            .alerts
            .extend([cue_episode(1, 4, 1200, 1280), future]);
        let mut state = TakeCueState::default();
        assert_eq!(
            at(&mut state, &alerts, 1175, 0.0),
            grid([(4, TakePhase::Countdown(0.546875))])
        );
        assert_eq!(at(&mut state, &alerts, 1200, 0.4), grid([(4, FLASH)]));
        assert_eq!(at(&mut state, &alerts, 1232, 0.9), grid([(4, RED)]));
        assert_eq!(
            at(&mut state, &alerts, 1248, 1.2),
            grid([(4, TakePhase::Countdown(0.775))])
        );
        assert_eq!(at(&mut state, &alerts, 1320, 2.3), grid([(4, FLASH)]));
    }

    #[test]
    fn multicue_clock_gaps_and_match_changes_apply_to_the_whole_grid() {
        let mut alerts = AlertDirector::default();
        alerts.last_match = Some(1);
        alerts
            .alerts
            .extend([cue_episode(1, 0, 1200, 1450), cue_episode(2, 3, 1200, 1440)]);
        let both = grid([(0, FLASH), (3, FLASH)]);
        let all = [true; SLOT_COUNT];
        let mut state = TakeCueState::default();
        let t = (Some(1200.0), 1200.0);
        assert_eq!(
            state.update_for_display(&alerts, Some(2), t, None, &all, 0.0),
            grid([])
        );
        assert_eq!(
            state.update_for_display(&alerts, Some(1), (t.0, 1800.0), None, &all, 0.0),
            grid([])
        );
        assert_eq!(at(&mut state, &alerts, 1200, 0.1), both);
        assert_eq!(at(&mut state, &alerts, 1150, 0.2), grid([]));
        assert_eq!(at(&mut state, &alerts, 1200, 0.3), grid([]));
        alerts.last_match = Some(2);
        assert_eq!(
            state.update_for_display(&alerts, Some(2), t, None, &all, 0.4),
            both
        );
        assert_eq!(
            state.update_for_display(&alerts, Some(2), (None, t.1), None, &all, 0.5),
            grid([])
        );
        assert_eq!(
            state.update_for_display(&alerts, Some(2), t, None, &all, 0.6),
            grid([])
        );
    }

    #[test]
    fn multicue_focus_wrong_player_and_missing_slots_cannot_claim_tiles() {
        let mut alerts = AlertDirector::default();
        alerts
            .alerts
            .extend((0..SLOT_COUNT).map(|s| cue_episode(s as u64, s, 1200, 1450)));
        let t = (Some(1200.0), 1200.0);
        let mut state = TakeCueState::default();
        let only = std::array::from_fn(|s| s == 7);
        assert_eq!(
            state.update_for_display(&alerts, Some(1), t, None, &only, 0.0),
            grid([(7, FLASH)])
        );
        let shown = make_roster();
        let mut head = shown.clone();
        head[0] = None;
        head[1].as_mut().unwrap().slot = 3;
        head[2].as_mut().unwrap().pawn_index = 0;
        let valid = std::array::from_fn(|s| takeable_pov(shown[s].as_ref(), head[s].as_ref()));
        let mut expected = [Some(FLASH); SLOT_COUNT];
        expected[..3].fill(None);
        expected[7] = Some(RED);
        assert_eq!(
            state.update_for_display(&alerts, Some(1), t, None, &valid, 0.3),
            expected
        );
        alerts.alerts.push(cue_episode(99, SLOT_COUNT, 1200, 1450));
        assert_eq!(
            at(&mut TakeCueState::default(), &alerts, 1200, 0.0),
            [Some(FLASH); SLOT_COUNT]
        );
    }

    #[test]
    fn cue_locks_at_take_when_two_episodes_need_the_same_camera() {
        let mut alerts = AlertDirector::default();
        let mut state = TakeCueState::default();
        alerts.alerts.push(cue_episode(1, 0, 1200, 1350));
        alerts.alerts.push(cue_episode(2, 0, 1260, 1440));
        assert_eq!(
            at(&mut state, &alerts, 1100, 0.0),
            grid([(0, TakePhase::Countdown(0.6875))])
        );
        alerts.alerts[1].kind = AlertKind::Teamfight { count: 6 };
        // A stronger cue arrives inside the current cut's one-second lock.
        assert_eq!(
            at(&mut state, &alerts, 1150, 0.8),
            grid([(0, TakePhase::Countdown(0.84375))])
        );
        assert_eq!(at(&mut state, &alerts, 1200, 1.6), grid([(0, FLASH)]));
        assert_eq!(at(&mut state, &alerts, 1250, 2.4), grid([(0, RED)]));
        assert_eq!(at(&mut state, &alerts, 1260, 2.5), grid([(0, RED)]));
        assert_eq!(at(&mut state, &alerts, 1318, 3.4), grid([(0, FLASH)]));
    }

    #[test]
    fn cue_does_not_repeat_after_take_or_rewind() {
        let mut alerts = AlertDirector::default();
        let mut state = TakeCueState::default();
        let available = [true; SLOT_COUNT];
        alerts.alerts.push(cue_episode(1, 0, 1200, 1350));
        assert_eq!(
            state.update(&alerts, Some(1), Some(1200.0), None, &available, 0.0),
            grid([(0, FLASH)])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1200.0), None, &available, 0.5),
            grid([(0, RED)])
        );
        // Authoritative correction moves an already signalled take, without a second flash.
        alerts.alerts[0].slot = 1;
        alerts.alerts[0].switch_tick = 1210;
        assert_eq!(
            state.update(&alerts, Some(1), Some(1200.0), None, &available, 0.6),
            grid([(1, RED)])
        );
        for tick in [1100.0, 1190.0, 1201.0, 1220.0] {
            assert_eq!(
                state.update(&alerts, Some(1), Some(tick), None, &available, 1.0),
                grid([])
            );
        }
        alerts.alerts.push(cue_episode(2, 3, 1250, 1480));
        assert_eq!(
            state.update(&alerts, Some(1), Some(1225.0), None, &available, 1.2),
            grid([(3, TakePhase::Countdown(0.921875))])
        );
    }

    #[test]
    fn cue_stays_quiet_when_pov_is_live_or_window_passed() {
        let mut alerts = AlertDirector::default();
        let mut state = TakeCueState::default();
        let available = [true; SLOT_COUNT];
        alerts.alerts.push(cue_episode(1, 0, 1200, 1350));
        assert!(state.update(&alerts, Some(1), Some(1150.0), None, &available, 0.0)[0].is_some());
        assert_eq!(
            state.update(&alerts, Some(1), Some(1200.0), Some(0), &available, 0.8),
            grid([])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1220.0), Some(1), &available, 1.1),
            grid([])
        );

        let mut state = TakeCueState::default();
        assert_eq!(
            state.update(&alerts, Some(1), None, None, &available, 0.0),
            grid([])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1350.0), None, &available, 0.1),
            grid([])
        );

        let mut state = TakeCueState::default();
        assert!(state.update(&alerts, Some(1), Some(1100.0), None, &available, 0.0)[0].is_some());
        // Forward seek past the useful window, or lose lock and reconnect in it.
        assert_eq!(
            state.update(&alerts, Some(1), Some(1240.0), None, &available, 0.1),
            grid([])
        );
        let mut state = TakeCueState::default();
        assert!(state.update(&alerts, Some(1), Some(1150.0), None, &available, 0.0)[0].is_some());
        assert_eq!(
            state.update(&alerts, Some(1), None, None, &available, 0.5),
            grid([])
        );
        assert_eq!(
            state.update(&alerts, Some(1), Some(1210.0), None, &available, 0.8),
            grid([])
        );
    }

    #[test]
    fn solo_kill_targets_initiation_before_death_and_holds_until_kill_finishes() {
        let mut alerts = AlertDirector::default();
        alerts.lead_secs = 20.0;
        let mut roster = make_roster();

        // Fight starts 4s before kill (tick 1000 -> kill at tick 1256).
        let start_tick = 1000;
        let kill_tick = 1256;
        roster[6].as_mut().unwrap().hp = 700;
        alerts.ingest_step(
            f64::from(start_tick),
            Some(1),
            &roster,
            &[],
            std::iter::once(hit(start_tick, 1, 7, 300, [0.0; 3])),
        );
        roster[6].as_mut().unwrap().hp = 0;
        roster[6].as_mut().unwrap().flags.alive = false;
        let kill = Effect {
            tick: kill_tick,
            kind: EffectKind::Kill,
            team: 2,
            slot: Some(1),
            target_slot: Some(7),
            amount: 0,
            position: [0.0; 3],
            angles: [0.0; 2],
            ability_name: None,
            shot: ShotDetails::default(),
        };
        alerts.ingest_step(
            f64::from(kill_tick),
            Some(1),
            &roster,
            &[],
            std::iter::once(kill),
        );

        let killer = alerts
            .test_alert_for_slot(0, f64::from(kill_tick))
            .expect("solo pick on killer");
        assert_eq!(killer.kind, AlertKind::Skirmish);
        // switch_tick = start_tick (1000) - 1.5s (96) = 904 -> 5.5s before kill -> eta = 20 - 5.5 = 14.5s.
        assert_eq!(killer.switch_tick, 904);
        assert_eq!(killer.confirmed_tick, Some(kill_tick));
        // Only killer tile is highlighted for clean minimal UI.
        assert!(
            alerts
                .test_alert_for_slot(6, f64::from(kill_tick))
                .is_none()
        );

        // 16s later: switch_tick is in the past (NOW), but kill hasn't happened yet on spectator client -> still active!
        let mid_clock = f64::from(kill_tick) + 16.0 * TICKS_PER_SECOND;
        let live = alerts
            .test_alert_for_slot(0, mid_clock)
            .expect("must stay active until kill finishes");
        assert_eq!(live.confirmed_tick, Some(kill_tick));

        // 23s later: past kill + 2s hold -> expired.
        let expired_clock = f64::from(kill_tick) + 23.0 * TICKS_PER_SECOND;
        alerts.ingest_step(expired_clock, Some(1), &roster, &[], std::iter::empty());
        assert!(alerts.test_alert_for_slot(0, expired_clock).is_none());
    }

    #[test]
    fn only_a_real_fourth_slot_use_can_upgrade_a_low_damage_five_player_trade() {
        use crate::content::hero_models::signature_slot;
        if crate::vpk::shared_pak01().is_none() {
            return;
        }
        for (hero, key, expected) in [
            (1, "ability_afterburn", false),
            (1, "ability_fire_bomb", true),
            (50, "synth_barrage", false),
            (50, "synth_affliction", true),
            (72, "ability_punkgoat_ult", false),
            (72, "ability_punkgoat_tether", true),
            (72, "unknown_ultimate", false),
        ] {
            let mut alerts = AlertDirector::default();
            let mut roster = make_roster();
            let caster = roster[0].as_mut().unwrap();
            caster.hero = hero;
            caster.flags.ult_ready = true;
            let pos = [0.; 3];
            let hits = [
                hit(1000, 1, 7, 20, pos),
                hit(1001, 2, 7, 20, pos),
                hit(1002, 2, 8, 20, pos),
                hit(1003, 3, 8, 20, pos),
            ];
            alerts.ingest_step(1003., Some(1), &roster, &[], hits.into_iter());
            assert!(alerts.alerts.is_empty(), "ready is not used");
            let mut cast = hit(1004, 1, 7, 0, pos);
            cast.target_slot = None;
            cast.ability_name = Some(key.into());
            cast.kind = if signature_slot(hero, Some(key)) == Some(3) {
                EffectKind::Ultimate
            } else {
                EffectKind::Ability
            };
            alerts.ingest_step(1004., Some(1), &roster, &[], std::iter::once(cast));
            assert_eq!(alerts.alerts.iter().any(|a| a.kind == AlertKind::Teamfight { count: 5 }), expected, "{key}");
        }
    }

    #[test]
    fn lane_poke_2v2_does_not_trigger_teamfight_but_real_burst_does() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        let pos = [500.0, 500.0, 0.0];
        for s in [0, 1, 6, 7] {
            roster[s].as_mut().unwrap().position = pos;
        }

        // Three heroes take 19% each in a connected lane trade.
        for s in [1, 6, 7] {
            roster[s].as_mut().unwrap().hp = 810;
        }
        let poke = vec![
            hit(1000, 1, 7, 190, pos),
            hit(1020, 7, 2, 190, pos),
            hit(1040, 2, 8, 190, pos),
        ];
        alerts.ingest_step(1060.0, Some(1), &roster, &[], poke.into_iter());
        assert!(alerts.alerts.is_empty());

        // An actual 2v2 burst with a hero on low HP.
        roster[6].as_mut().unwrap().hp = 200;
        roster[7].as_mut().unwrap().hp = 500;
        roster[0].as_mut().unwrap().hp = 700;
        roster[1].as_mut().unwrap().hp = 750;
        let burst = vec![
            hit(1400, 1, 7, 600, pos),
            hit(1410, 7, 2, 250, pos),
            hit(1420, 2, 8, 500, pos),
            hit(1430, 8, 1, 300, pos),
        ];
        alerts.ingest_step(1430.0, Some(1), &roster, &[], burst.into_iter());
        let active_slots: Vec<usize> = (0..SLOT_COUNT)
            .filter(|&s| alerts.test_alert_for_slot(s, 1430.0).is_some())
            .collect();
        assert!(!active_slots.is_empty() && active_slots.len() <= 2);
        let first = alerts.test_alert_for_slot(active_slots[0], 1430.0).unwrap();
        assert!(matches!(first.kind, AlertKind::Teamfight { count: 4 }));
    }

    #[test]
    fn adjacent_duels_stay_separate_and_close_calls_get_a_camera() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        for s in [6, 7] {
            roster[s].as_mut().unwrap().hp = 330;
        }
        let hits = [
            hit(1000, 1, 7, 670, [0.0; 3]),
            hit(1020, 2, 8, 670, [0.0; 3]),
        ];
        alerts.ingest_step(1060.0, Some(1), &roster, &[], hits.into_iter());
        assert_eq!(alerts.alerts.len(), 2);
        for slot in [0, 1] {
            let alert = alerts
                .test_alert_for_slot(slot, 1060.0)
                .expect("close call");
            assert_eq!(alert.kind, AlertKind::Skirmish);
            assert!(alert.switch_tick < 1060);
        }
    }

    #[test]
    fn teamfight_counts_a_support_with_small_pvp_contribution() {
        let mut alerts = AlertDirector::default();
        let roster = make_roster();
        let hits = [
            hit(1000, 1, 7, 300, [0.0; 3]),
            hit(1001, 2, 7, 300, [0.0; 3]),
            hit(1002, 2, 8, 400, [0.0; 3]),
            hit(1003, 3, 8, 20, [0.0; 3]),
        ];
        alerts.ingest_step(1003.0, Some(1), &roster, &[], hits.into_iter());
        assert!(
            alerts
                .alerts
                .iter()
                .any(|a| a.kind == AlertKind::Teamfight { count: 5 })
        );
    }

    #[test]
    fn fallback_death_requires_persistence_but_never_credits_a_kill() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        alerts.ingest_step(
            1000.0,
            Some(1),
            &roster,
            &[],
            std::iter::once(hit(1000, 1, 7, 100, [0.0; 3])),
        );
        roster[6].as_mut().unwrap().hp = 0;
        roster[7].as_mut().unwrap().hp = 0;
        alerts.ingest_step(1010.0, Some(1), &roster, &[], std::iter::empty());
        roster[6].as_mut().unwrap().hp = 900;
        alerts.ingest_step(1011.0, Some(1), &roster, &[], std::iter::empty());
        alerts.ingest_step(1030.0, Some(1), &roster, &[], std::iter::empty());
        assert!(
            alerts.alerts.is_empty(),
            "ignore a transient zero HP and a PvE death"
        );
        roster[6].as_mut().unwrap().hp = 0;
        alerts.ingest_step(1258.0, Some(1), &roster, &[], std::iter::empty());
        alerts.ingest_step(1268.0, Some(1), &roster, &[], std::iter::empty());
        assert!(alerts.alerts.is_empty());
        assert_eq!(alerts.last_death_tick[6], Some(1258));
        assert!(alerts.kill_history.is_empty());
    }

    #[test]
    fn midboss_requires_real_hp_drop_and_hero_hits() {
        let mut alerts = AlertDirector::default();
        let mut roster = make_roster();
        roster[2].as_mut().unwrap().position = [100.0, 100.0, 0.0];
        for (i, p) in roster.iter_mut().enumerate() {
            if i != 2 {
                p.as_mut().unwrap().position = [5000.0, 5000.0, 0.0];
            }
        }
        let mut boss = Objective {
            entity_index: 900,
            serial: 1,
            kind: ObjectiveKind::MidBoss,
            team: 0,
            position: [0.0, 0.0, 0.0],
            hp: 10000,
            max_hp: 10000,
            model: None,
            rotation: None,
            scale: None,
            phase: Default::default(),
            mesh_group_mask: 0,
        };
        alerts.ingest_step(100.0, Some(1), &roster, &[boss], std::iter::empty());
        assert!(alerts.test_alert_for_slot(2, 100.0).is_none());

        boss.hp = 9200;
        let boss_hit = Effect {
            tick: 132,
            kind: EffectKind::Hit,
            team: 2,
            slot: Some(3),
            target_slot: None,
            amount: 450,
            position: [20.0, 20.0, 0.0],
            angles: [0.0; 2],
            ability_name: None,
            shot: ShotDetails::default(),
        };
        alerts.ingest_step(
            132.0,
            Some(1),
            &roster,
            &[boss],
            std::iter::once(boss_hit.clone()),
        );
        assert!(
            alerts.alerts.is_empty(),
            "an uncontested poke is not a boss alert"
        );
        boss.hp = 8600;
        let next_hit = Effect {
            amount: 900,
            tick: 142,
            ..boss_hit
        };
        alerts.ingest_step(142.0, Some(1), &roster, &[boss], std::iter::once(next_hit));
        let alert = alerts
            .test_alert_for_slot(2, 142.0)
            .expect("midboss alert on slot 2");
        assert_eq!(alert.kind, AlertKind::MidBoss { contested: false });
    }

    #[test]
    fn client_lead_sync_tracks_the_current_playheads() {
        let mut alerts = AlertDirector::default();
        alerts.update_lead_from_client(120.0, 98.0);
        assert!(alerts.lead_synced);
        assert!((alerts.lead_secs - 22.0).abs() < 0.01);

        alerts.update_lead_from_client(130.0, 106.0);
        assert!((alerts.lead_secs - 24.0).abs() < 0.01);
        alerts.update_lead_from_client(500.0, 100.0);
        assert!(!alerts.lead_synced);
    }

    #[test]
    fn client_lead_sync_handles_near_zero_negative_and_large_delays() {
        let mut alerts = AlertDirector::default();
        // Same-edge SourceTV join: MV is only 0.4s ahead (previously rejected by MIN_LEAD_SECS=1.0).
        alerts.update_lead_from_client(1020.4, 1020.0);
        assert!(alerts.lead_synced);
        assert!((alerts.lead_secs - 0.4).abs() < 0.01);

        // Client pause/rebuffer leaves MV 75s ahead.
        alerts.update_lead_from_client(1100.0, 1025.0);
        assert!(
            (alerts.lead_secs - 75.0).abs() < 0.5,
            "expected convergence to 75s, got {}",
            alerts.lead_secs
        );

        // The general clock model retains signed offsets.
        alerts.update_lead_from_client(500.0, 502.0);
        assert!(alerts.lead_synced);
        assert_eq!(alerts.lead_secs, -2.0);
    }

    #[test]
    fn broadcast_bin_triggers_clean_alerts_and_valid_match_time() {
        let bin_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !bin_path.is_file() {
            return;
        }
        let frames = crate::ingest::replay_frames(&bin_path).expect("broadcast.bin parses");
        let mut timeline = crate::match_state::Timeline::new(Vec::new());
        let mut alerts = AlertDirector::default();
        let mut peak_active = 0usize;
        let mut checked_pair = false;
        for frame in &frames {
            timeline.clock = f64::from(frame.tick);
            timeline.latch(frame);
            let events: Vec<Effect> = timeline.drain_combat_events().collect();
            alerts.ingest_step(
                timeline.clock,
                Some(1),
                &timeline.shown,
                &timeline.objectives,
                events.into_iter(),
            );
            let active = (0..SLOT_COUNT)
                .filter(|&s| alerts.test_alert_for_slot(s, timeline.clock).is_some())
                .count();
            peak_active = peak_active.max(active);
            // Use one real detected incident, plus a controlled simultaneous cut.
            // This recording need not itself contain two overlapping duels.
            if !checked_pair
                && let Some(real) = alerts
                    .alerts
                    .iter()
                    .find(|a| a.primary && !a.forecast_retired)
            {
                let slot = (real.slot + 1) % SLOT_COUNT;
                let tick = real.switch_tick;
                let mut pair = AlertDirector::default();
                pair.alerts
                    .extend([real.clone(), cue_episode(u64::MAX, slot, tick, tick + 128)]);
                assert_eq!(
                    at(&mut TakeCueState::default(), &pair, tick, 0.0),
                    grid([(real.slot, FLASH), (slot, FLASH)])
                );
                checked_pair = true;
            }
        }
        assert!(checked_pair, "expected a real primary on broadcast.bin");
        assert!(
            peak_active > 0,
            "expected at least one alert on broadcast.bin"
        );
        assert!(
            timeline.match_time_secs().is_some_and(|t| t > 0.0),
            "expected valid match_time_secs on broadcast.bin, got {:?}",
            timeline.match_time_secs()
        );
    }

    #[test]
    #[ignore = "scans two complete local match replays"]
    fn reports_alerts_on_full_deadlock_demos() {
        use std::{
            collections::HashSet,
            sync::{Arc, Mutex},
        };

        #[derive(Default)]
        struct Report {
            episodes: HashMap<u64, AlertKind>,
            pvp_kills: HashSet<(i32, usize)>,
            cut_leads: Vec<f64>,
            early_teamfights: HashSet<u64>,
            frames: usize,
            last_match_secs: f64,
        }

        let root = crate::vpk::find_deadlock_root().expect("Deadlock installation");
        for match_id in [118405647u64, 141230379] {
            let demo = root
                .join("game/citadel/replays")
                .join(format!("{match_id}.dem"));
            let report = Arc::new(Mutex::new(Report::default()));
            let output = Arc::clone(&report);
            let mut timeline = crate::match_state::Timeline::new(Vec::new());
            let mut alerts = AlertDirector::default();
            crate::ingest::scan_demo(&demo, move |frame| {
                timeline.clock = f64::from(frame.tick);
                timeline.latch(frame);
                let effects: Vec<_> = timeline.drain_combat_events().collect();
                alerts.ingest_step(
                    timeline.clock,
                    Some(match_id),
                    &timeline.shown,
                    &timeline.objectives,
                    effects.iter().cloned(),
                );
                let mut out = output.lock().unwrap();
                out.frames += 1;
                let match_secs = timeline.match_time_secs().unwrap_or_default();
                out.last_match_secs = match_secs;
                for alert in alerts.alerts.iter().filter(|a| a.primary) {
                    if out.episodes.insert(alert.id, alert.kind).is_none()
                        && match_secs > 0.0
                        && match_secs < 480.0
                        && matches!(alert.kind, AlertKind::Teamfight { .. })
                    {
                        out.early_teamfights.insert(alert.id);
                    }
                }
                for effect in effects.iter().filter(|e| e.kind == EffectKind::Kill) {
                    let (Some(a), Some(v)) =
                        (slot_index(effect.slot), slot_index(effect.target_slot))
                    else {
                        continue;
                    };
                    if (a < 6) == (v < 6) || !out.pvp_kills.insert((effect.tick, v)) {
                        continue;
                    }
                    let switch_tick = alerts
                        .alerts
                        .iter()
                        .filter(|alert| {
                            alert.primary
                                && alert.participants[v]
                                && alert.participants[a]
                                && alert.switch_tick <= effect.tick
                                && alert.end_tick >= effect.tick
                        })
                        .map(|alert| alert.switch_tick)
                        .max();
                    if let Some(switch_tick) = switch_tick {
                        out.cut_leads
                            .push(f64::from(effect.tick - switch_tick) / TICKS_PER_SECOND);
                    }
                }
                true
            })
            .expect("read complete demo");
            let mut report = report.lock().unwrap();
            let mut counts = [0; 3];
            for kind in report.episodes.values() {
                counts[match kind {
                    AlertKind::Skirmish => 0,
                    AlertKind::Teamfight { .. } => 1,
                    AlertKind::MidBoss { .. } => 2,
                }] += 1;
            }
            report.cut_leads.sort_by(f64::total_cmp);
            let report_json = serde_json::json!({
                "match": match_id,
                "frames": report.frames,
                "last_match_secs": report.last_match_secs,
                "skirmish": counts[0],
                "teamfight": counts[1],
                "mid_boss": counts[2],
                "teamfights_before_8m": report.early_teamfights.len(),
                "pvp_kills": report.pvp_kills.len(),
                "pvp_kills_with_alert": report.cut_leads.len(),
                "median_switch_secs_before_kill": report.cut_leads.get(report.cut_leads.len() / 2),
            });
            println!("{report_json}");
            assert!(report.frames > 30_000, "{report_json}");
            assert!(counts[0] > 0 && counts[1] > 0, "{report_json}");
            assert!(report.pvp_kills.len() >= 20, "{report_json}");
            assert!(
                report.cut_leads.len() * 2 >= report.pvp_kills.len(),
                "{report_json}"
            );
        }
    }
}
