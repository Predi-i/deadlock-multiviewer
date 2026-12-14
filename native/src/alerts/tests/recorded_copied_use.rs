//! Recorded gameplay signal plus a controlled headless alert cohort.
//! This does not claim that either real fight triggered an on-screen alert.
use super::*;
use crate::{ingest::scan_demo_through, match_state::Timeline};
use std::sync::{Arc, Mutex};

const COPIER: u32 = 5_177_413;
const ABILITY: i32 = 3044;
const GENERATION: u32 = 370;
const TOKEN: u32 = 1_627_989_937;
const KEY: &str = "ability_ratking_standard_bearer";

fn controlled_trade(cast: Option<Effect>, expected_teamfight: bool) {
    let mut alerts = AlertDirector::default();
    let mut roster = make_roster();
    roster[0].as_mut().unwrap().flags.ult_ready = true;
    let pos = [0.; 3];
    let hits = [
        hit(1000, 1, 7, 20, pos),
        hit(1001, 2, 7, 20, pos),
        hit(1002, 2, 8, 20, pos),
        hit(1003, 3, 8, 20, pos),
    ];
    alerts.ingest_step(1003., Some(1), &roster, &[], hits.into_iter());
    assert!(alerts.alerts.is_empty(), "ready without an observed cast");
    let cast = cast.map(|mut e| {
        // Only the alert cohort/clock/slot is controlled. Leave the observed
        // Ultimate classification intact except for the ordinary-use control.
        e.tick = 1004;
        e.slot = Some(1);
        e.team = 2;
        e.position = pos;
        e
    });
    alerts.ingest_step(1004., Some(1), &roster, &[], cast.into_iter());
    assert_eq!(
        alerts
            .alerts
            .iter()
            .any(|a| a.kind == AlertKind::Teamfight { count: 5 }),
        expected_teamfight,
    );
}

#[test]
#[ignore = "mounted 130448715; a single bounded native pass through 13619, no renderer"]
fn recorded_copied_standard_bearer_reaches_native_ultimate_pipeline() -> anyhow::Result<()> {
    let replay = crate::vpk::find_deadlock_root()?.join("game/citadel/replays/130448715.dem");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    scan_demo_through(&replay, 13619, move |frame| {
        if !matches!(frame.tick, 4590..=4592 | 13617..=13619) {
            return true;
        }
        let copier = frame
            .players
            .iter()
            .find(|p| p.pawn_handle == Some(COPIER))
            .expect("recorded copier's pawn is in this frame");
        let slot = slot_index(Some(copier.slot)).unwrap();
        let outcomes: Vec<_> = frame
            .effects
            .iter()
            .filter(|e| {
                e.tick == frame.tick
                    && e.slot == Some(copier.slot)
                    && e.ability_name.as_deref() == Some(KEY)
            })
            .collect();

        let mut timeline = Timeline::new(Vec::new());
        timeline.clock = f64::from(frame.tick);
        timeline.latch(frame);
        let combat: Vec<_> = timeline.drain_combat_events().collect();
        let exact_alert_ingress = combat
            .iter()
            .filter(|e| {
                e.tick == frame.tick
                    && e.slot == Some(copier.slot)
                    && e.ability_name.as_deref() == Some(KEY)
            })
            .count();
        let positive = matches!(frame.tick, 4591 | 13618);
        if positive {
            let [ultimate] = outcomes.as_slice() else {
                panic!(
                    "expected exactly one copied-ability use from the current pawn: {}",
                    frame.tick
                );
            };
            let binding = copier.animation.abilities[3].expect("copied fourth signature binding");
            assert_eq!(binding.subclass, Some(TOKEN));
            assert_eq!((binding.handle & 0x3fff) as i32, ABILITY);
            assert_eq!(binding.serial, GENERATION);
            assert_eq!(ultimate.kind, EffectKind::Ultimate);
            assert_eq!(
                timeline.animation[slot]
                    .last_cast
                    .as_ref()
                    .map(|(tick, name)| (*tick, name.as_ref())),
                Some((frame.tick, KEY))
            );
            assert!(
                timeline.ult_glow[slot] > 0.0,
                "observed use feeds headless glow"
            );
            assert_eq!(exact_alert_ingress, 1);

            let mut alerts = AlertDirector::default();
            alerts.ingest_step(
                timeline.clock,
                Some(130448715),
                &timeline.shown,
                &timeline.objectives,
                combat.into_iter(),
            );
            assert_eq!(
                alerts
                    .ult_history
                    .iter()
                    .filter(|a| a.tick == frame.tick && a.slot == slot)
                    .count(),
                1
            );
            // A match cut discards the old recorded cue. This is a local reset,
            // not a claim that the external bridge authenticates the match.
            alerts.ingest_step(
                timeline.clock,
                Some(1),
                &timeline.shown,
                &timeline.objectives,
                std::iter::empty(),
            );
            assert!(alerts.ult_history.is_empty());

            let event: Effect = (**ultimate).clone();
            controlled_trade(Some(event.clone()), true);
            controlled_trade(
                Some(Effect {
                    kind: EffectKind::Ability,
                    ..event
                }),
                false,
            );
            controlled_trade(None, false);
        } else {
            assert!(outcomes.is_empty());
            assert_eq!(
                exact_alert_ingress, 0,
                "one pulse, not a held readiness signal"
            );
        }
        recorded
            .lock()
            .unwrap()
            .push((frame.tick, positive, copier.pawn_serial));
        true
    })?;
    let rows = seen.lock().unwrap();
    assert_eq!(
        rows.iter()
            .map(|(tick, positive, _)| (*tick, *positive))
            .collect::<Vec<_>>(),
        [
            (4590, false),
            (4591, true),
            (4592, false),
            (13617, false),
            (13618, true),
            (13619, false)
        ]
    );
    let serial = rows[0].2.expect("recorded full pawn generation");
    assert!(rows.iter().all(|(_, _, current)| *current == Some(serial)));
    Ok(())
}
