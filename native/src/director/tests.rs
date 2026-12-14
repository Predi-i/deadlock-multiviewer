use crate::{TICKS_PER_SECOND, match_state::PlayerFlags, scene::map::MidtownReady};
use bevy::prelude::{App, Time, Update};
use std::time::Duration;
const DEATH_VIEW_TICKS: f64 = 5. * TICKS_PER_SECOND;
use super::*;

fn players() -> Vec<Player> {
    (1..=12)
        .map(|slot| Player {
            controller_index: i32::from(slot),
            pawn_index: i32::from(slot) + 100,
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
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
            hidden: false,
            scale: 1.0,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: PlayerFlags::default(),
        })
        .collect()
}

#[test]
fn recycled_pawn_cannot_inherit_reload_melee_or_ultimate_cues() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    let mut frame = Frame {
        tick: 100,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    };
    for player in &mut frame.players {
        player.animation.reloading = true;
        player.flags.melee = true;
    }
    frame.players[0].pawn_handle = Some(101 | (3 << 14));
    director.latch(&frame);
    director.timeline.ult_glow[0] = 1.;
    director.timeline.ult_glow[1] = 1.;
    frame.tick += 1;
    frame.players[0].pawn_handle = Some(101 | (4 << 14));
    director.latch(&frame);
    let t = &director.timeline;
    assert_eq!(t.ult_glow[..2], [0., 1.]);
    assert_eq!(t.animation[0].reload_tick, Some(101));
    assert_eq!(t.animation[1].reload_tick, Some(100));
    assert_eq!(t.last_melee[..2], [Some(101), Some(100)]);

    // Events remain available to the director, but a missing or dead player
    // must not retain a cue even when the ultimate arrives on that tick.
    frame.tick += 1;
    frame.players[0].hp = 0;
    frame.players.remove(1);
    frame.effects = (1..=3)
        .map(|slot| crate::match_state::Effect {
            tick: frame.tick,
            kind: crate::match_state::EffectKind::Ultimate,
            team: 2,
            slot: Some(slot),
            target_slot: None,
            amount: 0,
            position: [0.; 3],
            angles: [0.; 2],
            ability_name: None,
            shot: Default::default(),
        })
        .collect();
    director.latch(&frame);
    let t = &mut director.timeline;
    assert_eq!(t.ult_glow[..3], [0., 0., 1.6]);
    assert_eq!(t.last_melee[..3], [None, None, Some(100)]);
    assert_eq!(t.drain_combat_events().count(), 3);
}

#[test]
fn death_camera_keeps_its_own_corpse_until_base_or_respawn() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    let mut frame = Frame {
        tick: 100,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    };
    frame.players[6].hp = 0;
    director.latch(&frame);
    director.timeline.clock = 100.;
    assert!(director.timeline.corpse(6).is_none());
    frame.tick = 110;
    frame.players[0].hp = 0;
    frame.players[0].position = [1200., 7000., 1000.];
    director.latch(&frame);
    director.timeline.clock = 110. + DEATH_VIEW_TICKS - 1.;
    assert_eq!(director.timeline.corpse(0).unwrap().0.position, [0.; 3]);
    director.timeline.clock += 1.;
    assert!(director.timeline.corpse(0).is_none());
    director.timeline.clock = 111.;
    frame.tick = 111;
    frame.players[0].hp = 100;
    director.latch(&frame);
    assert!(director.timeline.corpse(0).is_none());
}

#[test]
fn melee_start_survives_the_end_of_a_short_replay_flag() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    let mut frame = Frame {
        tick: 112471,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    };
    director.latch(&frame);
    frame.tick = 112472;
    frame.players[11].flags.melee = true;
    director.latch(&frame);
    frame.tick = 112478;
    director.latch(&frame);
    frame.tick = 112479;
    frame.players[11].flags.melee = false;
    director.latch(&frame);
    assert_eq!(director.timeline.last_melee[11], Some(112472));

    frame.tick = 112480;
    frame.players[11].hp = 0;
    director.latch(&frame);
    assert_eq!(director.timeline.last_melee[11], None);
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
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    });
    assert!(!director.timeline.roster_valid);
    let mut roster = players();
    roster[11].team = 2;
    director.latch(&Frame {
        tick: 104,
        players: roster,
        effects: Vec::new(),
        objectives: Vec::new(),
        projectiles: Vec::new(),
        world_props: Vec::new(),
        links: Vec::new(),
        native_particles: Vec::new(),
        world_effects: Vec::new(),
        pickups: Vec::new(),
        urns: Vec::new(),
        urn_return: None,
        rifts: Vec::new(),
        match_time_secs: None,
    });
    assert!(!director.timeline.roster_valid);
}

#[test]
fn retrying_a_match_reuses_the_address_from_the_failed_feed() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    director.active_match = Some(42);
    let (tx, rx) = mpsc::sync_channel(2);
    director.receiver = Some(Mutex::new(rx));
    // Deliberately invalid HTTP input proves that the retry uses this address
    // without contacting either a real CDN or the Steam coordinator.
    let relay = ingest::Relay {
        match_id: 42,
        url: "not a URL".into(),
    };
    tx.send(Message::ResolvedRelay(relay.clone())).unwrap();
    tx.send(Message::Status("Valve SourceTV returned HTTP 404".into()))
        .unwrap();
    drop(tx);

    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<MidtownReady>()
        .init_resource::<crate::alerts::AlertDirector>()
        .insert_resource(crate::bridge::DeadlockBridge::disconnected_for_test())
        .insert_resource(director)
        .add_systems(Update, read_feed);
    app.update();

    let mut director = app.world_mut().resource_mut::<Director>();
    assert!(!director.receiving());
    assert_eq!(director.active_relay.as_ref(), Some(&relay));
    director.open_match(42);
    assert_eq!(director.status, "Opening SourceTV for match 42…");

    let deadline = Instant::now() + Duration::from_secs(3);
    while app.world().resource::<Director>().receiving() {
        assert!(Instant::now() < deadline, "retry did not finish");
        thread::sleep(Duration::from_millis(5));
        app.update();
    }
    let director = app.world().resource::<Director>();
    assert_eq!(
        director.status,
        "Could not open Valve SourceTV for match 42."
    );
    assert_eq!(director.active_relay.as_ref(), Some(&relay));
}
