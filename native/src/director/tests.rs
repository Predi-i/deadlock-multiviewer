use crate::{TICKS_PER_SECOND, match_state::PlayerFlags};
const DEATH_VIEW_TICKS: f64 = 5. * TICKS_PER_SECOND;
use super::*;

fn players() -> Vec<Player> {
    (1..=12)
        .map(|slot| Player {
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
            flags: PlayerFlags::default(),
        })
        .collect()
}

#[test]
fn death_camera_keeps_its_own_corpse_until_base_or_respawn() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    let mut frame = Frame {
        tick: 100,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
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
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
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
fn cuts_require_the_connected_match_and_a_complete_fresh_roster() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    director.reset(Source::Live);
    director.active_match = Some(42);
    director.match_text = "42".into();
    director.last_arrival = Some(Instant::now());
    director.latch(&Frame {
        tick: 100,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    });
    assert!(director.cut_ready());
    director.match_text = "43".into();
    assert!(!director.cut_ready());
    director.match_text = "42".into();
    director.arm_current_roster();
    director.toggle_pause();
    assert!(!director.cut.armed);
    assert!(!director.cut_ready());
    director.toggle_pause();
    director.last_arrival = None;
    assert!(!director.cut_ready());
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
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    });
    assert!(!director.timeline.roster_valid);
    let mut roster = players();
    roster[11].team = 2;
    director.latch(&Frame {
        tick: 104,
        players: roster,
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    });
    assert!(!director.timeline.roster_valid);
}

#[test]
fn cuts_disarm_on_player_replacement_even_with_all_slots_present() {
    let mut director = Director::new(PathBuf::new(), Vec::new(), None);
    director.latch(&Frame {
        tick: 100,
        players: players(),
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    });
    director.arm_current_roster();
    let mut roster = players();
    roster[5].name = "Substitute".into();
    director.latch(&Frame {
        tick: 104,
        players: roster,
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    });
    assert!(director.timeline.roster_valid);
    assert!(!director.cut.armed);
}

#[test]
fn cut_checks_the_roster_at_every_tick_between_rendered_frames() {
    let frame = |tick, players| Frame {
        tick,
        players,
        effects: Vec::new(),
        objectives: Vec::new(),
        links: Vec::new(),
        particles: Vec::new(),
        world_effects: Vec::new(),
    };
    let mut substitute = players();
    substitute[5].name = "Substitute".into();
    let replay = vec![
        frame(100, players()),
        frame(104, substitute),
        frame(108, players()),
    ];
    let mut director = Director::new(PathBuf::new(), replay, None);

    director.advance(0., true);
    director.arm_current_roster();
    director.advance(8. / TICKS_PER_SECOND, true);

    assert_eq!(director.timeline.last_tick, Some(108));
    assert_eq!(
        director.timeline.shown[5].as_ref().unwrap().name,
        "Player 6"
    );
    assert!(!director.cut.armed);
}
