//! Natural recorded alert controls. All hits, health, event times and actors
//! are from the bundled match. No synthetic PVP cohort or clock injection.
use super::*;
use crate::match_state::Timeline;
use std::collections::BTreeMap;

const FULL_ROSTER_BITS: u16 = (1 << SLOT_COUNT) - 1;
const TEAM_A_BITS: u16 = (1 << 6) - 1;
const TEAM_B_BITS: u16 = FULL_ROSTER_BITS ^ TEAM_A_BITS;
type Stamp = (u32, u32);
type Actors = [Option<Stamp>; SLOT_COUNT];

#[derive(Clone, Copy)]
struct HitWitness {
    tick: i32,
    attacker: usize,
    victim: usize,
    lived: [Option<Stamp>; 2],
    damage_fraction: Option<f32>,
}

fn opposition(a: usize, b: usize) -> bool {
    (a < 6) != (b < 6)
}

fn actor(player: Option<&Player>, slot: usize) -> Option<Stamp> {
    let player = player?;
    let wire = player.pawn_handle?;
    let serial = player.pawn_serial?;
    (player.team == if slot < 6 { 2 } else { 3 })
        .then_some(())
        .filter(|_| {
            (0x4000..0x00ff_ffff).contains(&wire)
                && (wire & 0x3fff) as i32 == player.pawn_index
                && wire >> 14 == serial & 0x3ff
        })
        .map(|_| (wire, serial))
}

fn agrees(hit: &HitWitness, current: &Actors) -> bool {
    hit.lived.iter().all(Option::is_some)
        && [current[hit.attacker], current[hit.victim]] == hit.lived
}

fn bits(a: usize, b: usize) -> u16 {
    (1 << a) | (1 << b)
}

fn teams(mask: u16) -> [u32; 2] {
    [
        (mask & TEAM_A_BITS).count_ones(),
        (mask & TEAM_B_BITS).count_ones(),
    ]
}

fn components(hits: &VecDeque<HitWitness>) -> Vec<u16> {
    // Independent graph of the recorded opposing hero hit endpoints, not
    // AlertDirector's PvpHit or active-alert data used as input.
    let mut groups = Vec::<u16>::new();
    for hit in hits {
        let mut endpoints = bits(hit.attacker, hit.victim);
        groups.retain(|group| {
            if *group & endpoints != 0 {
                endpoints |= *group;
                false
            } else {
                true
            }
        });
        groups.push(endpoints);
    }
    groups
}

fn alert_mask(alert: &ActiveAlert) -> u16 {
    alert
        .participants
        .iter()
        .enumerate()
        .fold(0, |mask, (slot, &on)| mask | if on { 1 << slot } else { 0 })
}

#[test]
#[ignore = "one bounded 6.4MB bundled capture, actual teamfight/2v2 gates; no viewer"]
fn bundled_natural_teamfight_and_independent_real_two_on_two() -> anyhow::Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    anyhow::ensure!(
        path.metadata()?.len() == 6_389_803,
        "expected the pinned bundled recording"
    );
    let frames = crate::ingest::replay_frames(&path)?;
    let first = frames
        .first()
        .expect("bundled input contains recorded frames")
        .tick;
    let last = frames.last().unwrap().tick;
    assert!(frames.len() > PVP_WINDOW_TICKS as usize);
    assert!(
        frames.windows(2).all(|p| p[0].tick < p[1].tick),
        "recorded frame order"
    );
    let mut timeline = Timeline::new(Vec::new());
    let mut alerts = AlertDirector::default();
    let mut hits = VecDeque::<HitWitness>::new();
    let mut decisive = VecDeque::<(i32, u16)>::new();
    let mut emitted = BTreeMap::<u64, (i32, u8, u16)>::new();
    let mut positive = None;
    let mut negative_candidate = None;
    let mut raw_hits = 0usize;
    let mut unresolved_hits = 0usize;
    let mut low_pressure_candidates = 0usize;
    let mut first_negative_overlap = Vec::<u64>::new();

    for frame in &frames {
        let tick = frame.tick;
        let floor = tick - PVP_WINDOW_TICKS;
        hits.retain(|hit| hit.tick >= floor);
        decisive.retain(|(at, _)| *at >= floor);

        timeline.clock = f64::from(tick);
        timeline.latch(frame);
        let combat: Vec<_> = timeline.drain_combat_events().collect();
        let current: Actors =
            std::array::from_fn(|slot| actor(timeline.shown[slot].as_ref(), slot));

        for e in &frame.effects {
            if !(floor..=tick).contains(&e.tick) {
                continue;
            }
            if e.kind == EffectKind::Kill || e.kind == EffectKind::Ultimate {
                let possible = [slot_index(e.slot), slot_index(e.target_slot)]
                    .into_iter()
                    .flatten()
                    .fold(0u16, |m, s| m | (1 << s));
                // An unresolved involved player isn't a verified quiet trade.
                decisive.push_back((
                    e.tick,
                    if possible == 0 {
                        FULL_ROSTER_BITS
                    } else {
                        possible
                    },
                ));
            }
            if e.kind != EffectKind::Hit || e.amount <= 0 {
                continue;
            }
            let (Some(a), Some(v)) = (slot_index(e.slot), slot_index(e.target_slot)) else {
                continue;
            };
            if !opposition(a, v) {
                continue;
            }
            let lived = if e.tick == tick {
                [current[a], current[v]]
            } else {
                [None; 2]
            };
            raw_hits += 1;
            unresolved_hits += usize::from(lived.iter().any(Option::is_none));
            hits.push_back(HitWitness {
                tick: e.tick,
                attacker: a,
                victim: v,
                lived,
                damage_fraction: timeline.shown[v]
                    .as_ref()
                    .filter(|p| p.max_hp > 0)
                    .map(|p| e.amount as f32 / p.max_hp as f32),
            });
        }

        // Pick the first genuine quiet 2v2 candidate using only raw frames,
        // before checking whether the application happened to emit an alert.
        let mut picked = None;
        if tick - first >= PVP_WINDOW_TICKS {
            for cohort in components(&hits)
                .into_iter()
                .filter(|&m| teams(m) == [2, 2])
            {
                if decisive.iter().any(|&(_, m)| m & cohort != 0) {
                    continue;
                }
                let group_hits: Vec<_> = hits
                    .iter()
                    .filter(|h| bits(h.attacker, h.victim) & cohort != 0)
                    .collect();
                if !group_hits.iter().any(|h| h.tick == tick)
                    || group_hits
                        .iter()
                        .any(|h| !agrees(h, &current) || h.damage_fraction.is_none())
                {
                    continue;
                }
                let total = group_hits
                    .iter()
                    .filter_map(|h| h.damage_fraction)
                    .sum::<f32>();
                if total >= 0.9 {
                    continue;
                }
                low_pressure_candidates += 1;
                if negative_candidate.is_none() && picked.is_none() {
                    picked = Some((tick, cohort, group_hits.len(), total));
                }
            }
        }

        alerts.ingest_step(
            timeline.clock,
            Some(1),
            &timeline.shown,
            &timeline.objectives,
            combat.into_iter(),
        );

        if let Some((_, cohort, _, _)) = picked {
            negative_candidate = picked;
            first_negative_overlap = alerts
                .alerts
                .iter()
                .filter(|a| {
                    a.primary
                        && !a.forecast_retired
                        && matches!(a.kind, AlertKind::Teamfight { .. })
                        && (alert_mask(a) & cohort).count_ones() >= 2
                })
                .map(|a| a.id)
                .collect();
            // An overlapping preexisting alert is an ambiguous control, not
            // permission to cherry-pick a later false case in this run.
        }

        for alert in alerts
            .alerts
            .iter()
            .filter(|a| a.primary && !a.forecast_retired)
        {
            let AlertKind::Teamfight { count } = alert.kind else {
                continue;
            };
            let mask = alert_mask(alert);
            if let std::collections::btree_map::Entry::Vacant(row) = emitted.entry(alert.id) {
                row.insert((tick, count, mask));
            } else {
                continue;
            }
            // Traced from the real emitted episode back to an independent
            // cohort of recorded opposing hits in the same window.
            let witnessed = hits.iter().filter(|h| agrees(h, &current)).fold(0, |m, h| {
                let edge = bits(h.attacker, h.victim);
                m | if edge & mask == edge { edge } else { 0 }
            });
            if teams(witnessed).iter().all(|&n| n >= 2)
                && witnessed.count_ones() >= u32::from(count)
            {
                positive.get_or_insert((alert.id, tick, count, witnessed));
            }
        }
    }

    eprintln!(
        "recorded_teamfight.frames={} ticks={first}..={last} raw_opposing_hits={raw_hits} unresolved_hits={unresolved_hits} natural_primary_episodes={} first_episode_ids={:?} first_positive={positive:?} low_pressure_2v2={low_pressure_candidates} first_negative_candidate={negative_candidate:?} negative_overlap={first_negative_overlap:?}",
        frames.len(),
        emitted.len(),
        emitted.keys().take(6).copied().collect::<Vec<_>>(),
    );
    anyhow::ensure!(
        positive.is_some(),
        "no independently corroborated real teamfight alert in bundled window"
    );
    anyhow::ensure!(
        negative_candidate.is_some(),
        "no independent recorded quiet 2v2 in bundled window"
    );
    anyhow::ensure!(
        first_negative_overlap.is_empty(),
        "first independently selected 2v2 overlaps a real primary teamfight; cannot certify negative"
    );
    Ok(())
}
