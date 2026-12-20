use super::*;
use crate::{ingest::sparse_demo_frame, match_state::pickups::UrnItem};

/// Independent .views.npz, .hits, .kills and roster projection, APAC #4
/// 144508467, inclusive 19361..22961. Reuse the desktop E2E's single decode.
pub(super) fn check_apac(events: &Events) {
    let columns = |h: &Hit| {
        [
            h.tick,
            h.attacker as i32,
            h.victim as i32,
            h.damage,
            h.max_hp,
        ]
    };
    assert_eq!(events.hits.len(), 312);
    assert_eq!(columns(&events.hits[0]), [19676, 8, 4, 38, 975]);
    assert_eq!(columns(&events.hits[311]), [22870, 4, 9, 2, 905]);
    assert!(events.hits.windows(2).all(|p| p[0].tick <= p[1].tick));
    let mut totals = [0; 5];
    for hit in &events.hits {
        for (total, value) in totals.iter_mut().zip(columns(hit)) {
            *total += value;
        }
    }
    assert_eq!(totals, [6680478, 1553, 1558, 6414, 302863]);
    assert_eq!(
        events
            .kills
            .iter()
            .map(|k| (k.tick, k.killer, k.victim))
            .collect::<Vec<_>>(),
        [
            (19913, 8, 4),
            (21144, 1, 9),
            (21552, 11, 2),
            (21811, 11, 1),
            (22750, 3, 6)
        ]
    );
    assert!(events.objectives.is_empty());
    assert_eq!(events.net_worth.len(), 226);
    let mut sums = [0; SLOT_COUNT];
    for (i, (tick, worth)) in events.net_worth.iter().enumerate() {
        assert_eq!(*tick, 19361 + 16 * i as i32);
        for (sum, value) in sums.iter_mut().zip(worth) {
            *sum += value.expect("recorded player has known net worth");
        }
    }
    assert_eq!(
        sums,
        [
            646542, 623285, 633873, 665070, 568492, 622862, 595290, 646948, 665787, 628716, 623575,
            670317
        ]
    );
}

fn frame(tick: i32) -> Frame {
    let mut f = sparse_demo_frame(tick);
    for p in &mut f.players {
        p.pawn_serial = Some(7);
        p.pawn_handle = Some((7 << 14) | p.pawn_index as u32);
    }
    f
}

fn packet(tick: i32, kind: CombatKind) -> CombatPacket {
    CombatPacket {
        tick,
        attacker: PawnId {
            index: 102,
            serial: 7,
        },
        victim: PawnId {
            index: 112,
            serial: 7,
        },
        kind,
    }
}

#[test]
fn pvp_preserves_packet_order_and_denominator_across_sparse_reordered_roster() {
    let mut frames = (1..=17).map(frame).collect::<Vec<_>>();
    frames[15].players.reverse();
    frames[16].players.clear(); // A subsequent sample cannot retroactively suppress a hit.
    let mut events = Events::default();
    for damage in [16, 16, 12] {
        events.record(
            &frames,
            packet(
                16,
                CombatKind::Damage {
                    damage,
                    max_hp: 1700,
                },
            ),
        );
    }
    events.record(&frames, packet(16, CombatKind::Kill));
    assert_eq!(
        events.hits,
        [16, 16, 12].map(|damage| Hit {
            tick: 16,
            attacker: 1,
            victim: 11,
            damage,
            max_hp: 1700
        })
    );
    assert_eq!(
        events.kills,
        [Kill {
            tick: 16,
            killer: 1,
            victim: 11
        }]
    );
}

#[test]
fn pvp_rejects_unknown_ambiguous_stale_or_rebound_entities_and_same_team() {
    let mut events = Events::default();
    let mut frames = (1..=17).map(frame).collect::<Vec<_>>();
    for t in [0, 18] {
        events.record(&frames, packet(t, CombatKind::Kill));
    }
    for mutate in [
        (|f: &mut Frame| f.players[0].pawn_index = 55) as fn(&mut Frame),
        |f| f.players[0].pawn_serial = Some(1031), // Same low handle bits, new generation.
        |f| f.players[0].controller_index = 33,
        |f| f.players[0].slot = 10,
        |f| f.players[0].slot = 12,
        |f| f.players[0].team = 3,
        |f| f.players.push(f.players[0].clone()),
    ] {
        let mut window = [frame(1), frame(2)];
        mutate(&mut window[1]);
        events.record(&window, packet(2, CombatKind::Kill));
    }
    frames[0].players.clear();
    events.record(&frames, packet(16, CombatKind::Kill));
    assert!(events.kills.is_empty());
    events.record(&frames, packet(17, CombatKind::Kill));
    assert_eq!(
        events.kills,
        [Kill {
            tick: 17,
            killer: 1,
            victim: 11
        }]
    );
}

#[test]
fn objective_requires_damage_to_the_same_generation_within_twenty_metres() {
    let mut f = frame(1);
    f.players[0].position = [0., 0., 2000.];
    f.players[1].position = [2001., 0., 0.];
    f.objectives.push(Objective {
        entity_index: 41,
        serial: 9,
        kind: ObjectiveKind::Walker,
        team: 2,
        position: [0.; 3],
        hp: 300,
        max_hp: 300,
        model: None,
        rotation: None,
        scale: None,
        phase: Default::default(),
        mesh_group_mask: 0,
    });
    let mut h = ObjectiveHistory::default();
    for (serial, hp, expected) in [
        (9, 300, false),
        (9, 290, true),
        (9, 300, false),
        (10, 200, false),
        (10, 0, true),
        (10, 0, false),
    ] {
        f.objectives[0].serial = serial;
        f.objectives[0].hp = hp;
        let mask = h.sample(&f);
        assert_eq!((mask[1], mask[11]), (expected, false));
        f.tick += super::super::window::STEP;
    }
    f.objectives[0].kind = ObjectiveKind::Guardian;
    for hp in [300, 200] {
        f.objectives[0].hp = hp;
        assert_eq!(h.sample(&f), [false; SLOT_COUNT]);
    }
}

#[test]
fn objective_reentry_clock_gaps_and_unqualified_pose_do_not_forge_attacks() {
    let mut f = frame(1);
    let at = [0.; 3];
    for p in &mut f.players {
        p.position = at;
        p.hp = 100;
        p.flags.alive = true;
        p.hidden = false;
    }
    let obj = Objective {
        entity_index: 42,
        serial: 3,
        kind: ObjectiveKind::Walker,
        team: 2,
        position: at,
        hp: 500,
        max_hp: 500,
        model: None,
        rotation: None,
        scale: None,
        phase: Default::default(),
        mesh_group_mask: 1,
    };
    f.objectives.push(obj);
    let mut h = ObjectiveHistory::default();
    let mut check = |f: &Frame, yes: &[usize]| {
        assert_eq!(
            h.sample(f),
            std::array::from_fn(|i| yes.contains(&i)),
            "tick {}",
            f.tick
        );
    };
    check(&f, &[]);
    f.tick = 17;
    f.objectives.clear();
    check(&f, &[]);
    f.tick = 33;
    f.objectives.push(Objective { hp: 400, ..obj });
    check(&f, &[]);
    f.tick = 49;
    f.objectives[0].hp = 350;
    f.players[0].hp = 0;
    check(&f, &[11]);
    f.tick = 65;
    f.objectives[0].hp = 300;
    f.players[0].hp = 100;
    f.players[1].hidden = true;
    check(&f, &[1]);
    f.tick = 97;
    f.objectives[0].hp = 250;
    check(&f, &[]);
    f.tick = 113;
    f.objectives[0].hp = 1;
    f.objectives[0].max_hp = 1;
    check(&f, &[]);
    f.tick = 129;
    f.objectives[0].max_hp = 500;
    f.objectives[0].hp = 80;
    check(&f, &[]);
    f.tick = 145;
    f.objectives[0].hp = 0;
    check(&f, &[1]); // explicit terminal HP, not disappearance
    f.tick = 161;
    f.objectives.clear();
    check(&f, &[]);
}

#[test]
fn urn_origin_tracks_carrier_or_picker_by_handle_otherwise_uses_world_position() {
    let mut f = frame(1);
    f.players[0].position = [1200., 0., 0.];
    f.players[1].position = [0., 0., 1201.];
    f.urns.push(UrnItem {
        entity_index: 50,
        serial: 3,
        position: [0.; 3],
        rotation: [0.; 3],
        scale: 1.,
        team_bias: 0,
        phase: UrnPhase::OnGround,
    });
    let handle = f.players[1].pawn_handle.unwrap();
    let mut h = ObjectiveHistory::default();
    let ground = h.sample(&f);
    assert!(ground[1] && !ground[11]);
    for phase in [
        UrnPhase::PickingUp {
            picker_handle: handle,
            target_position: [0.; 3],
            progress: 0.1,
        },
        UrnPhase::Carried {
            carrier_handle: handle,
        },
    ] {
        f.urns[0].phase = phase;
        let carried = h.sample(&f);
        assert!(!carried[1] && carried[11]);
    }
    f.urns[0].phase = UrnPhase::Carried {
        carrier_handle: handle + (1 << 14),
    };
    assert_eq!(h.sample(&f), ground);
}

#[test]
fn sealed_pvp_distinguishes_reused_pawns_from_irrelevant_messages() {
    let source = frame(1);
    let mut at = frame(8);
    let mut e = Events::default();
    let mut event = packet(8, CombatKind::Kill);
    assert_eq!(
        e.record_sealed(&source.players, &at, event),
        Attribution::Recorded
    );
    event.victim = event.attacker;
    assert_eq!(
        e.record_sealed(&source.players, &at, event),
        Attribution::NonPvp
    );
    event = packet(8, CombatKind::Kill);
    at.players
        .iter_mut()
        .find(|p| p.pawn_index == 112)
        .unwrap()
        .pawn_serial = Some(8);
    assert_eq!(
        e.record_sealed(&source.players, &at, event),
        Attribution::Unresolved
    );
    assert_eq!(e.kills.len(), 1);
}
