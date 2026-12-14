use super::*;
use crate::{
    dlns::{
        Options, ingest,
        planner::{Kill, Sample},
    },
    ingest::sparse_demo_frame,
};

fn script() -> (Desk, Vec<Frame>) {
    let frames = (1..=1441)
        .map(|t| {
            let mut frame = sparse_demo_frame(t);
            frame.match_time_secs = Some(t as f64 / 64.);
            frame
        })
        .collect();
    let mut d = Desk::for_test(Mode::Mix, Some(0), None);
    d.recording.samples = (0..91)
        .map(|i| {
            let mut sample = Sample {
                tick: i * 16 + 1,
                active: [true; 12],
                ..Sample::default()
            };
            sample.framed[2][1] = true;
            sample.framed[2][7] = true;
            Some(sample)
        })
        .collect();
    d.recording.events.kills.push(Kill {
        tick: 129 + 18 * 16,
        killer: 1,
        victim: 7,
    });
    (d, frames)
}

#[test]
fn no_trial_or_counterfeit_live_without_explicit_replay() {
    let mut opt = Options::default();
    assert!(!opt.requested());
    for (flag, value) in [
        ("--dlns-mode", "auto"),
        ("--dlns-pov", "0"),
        ("--dlns-pov", "13"),
        ("--dlns-lead", "NaN"),
        ("--dlns-window", "00"),
    ] {
        assert!(opt.parse(flag, Some(value.into())).is_err());
    }
    opt.parse("--dlns-mode", Some("MIX".into())).unwrap();
    assert!(opt.requested());
    assert!(opt.load(None).is_err());
}

#[test]
fn never_extend_a_short_prefix_or_an_unsynced_history() {
    let (mut d, mut frames) = script();
    let eval =
        |d: &Desk, f: &[Frame], lead: usize| d.recording.evaluate(f, 128, 128 + lead, 0, Mode::Mix);
    assert_eq!(eval(&d, &frames, 79 * 16 + 8).unwrap().1, 40);
    assert_eq!(eval(&d, &frames, 79 * 16 + 7).unwrap().1, 28);
    assert_eq!(eval(&d, &frames, 67 * 16 + 8).unwrap().1, 28);
    assert_eq!(eval(&d, &frames, 67 * 16 + 7), Err("insufficient_lead"));
    let short = eval(&d, &frames, 67 * 16 + 8).unwrap();
    d.recording.samples[76] = None;
    assert_eq!(eval(&d, &frames, 1280).unwrap(), short);
    frames[10].match_time_secs = None;
    assert_eq!(eval(&d, &frames, 1280), Err("unsynced_clock"));
    frames[10].match_time_secs = Some(11. / 64.);
    frames[544].match_time_secs = frames[528].match_time_secs;
    assert_eq!(eval(&d, &frames, 1280), Err("unsynced_clock"));
}

#[test]
fn objective_dilation_only_protects_the_current_camera_and_respects_boundaries() {
    let (mut d, frames) = script();
    let cost = |d: &Desk| {
        d.recording
            .evaluate(&frames, 128, 1408, 0, Mode::Mix)
            .unwrap()
            .0
            .cost
    };
    assert_eq!(cost(&d), 8.);
    let mut guard = [false; 12];
    guard[1] = true;
    d.recording.events.objectives.push((129, guard));
    assert_eq!(cost(&d), 8.);
    guard[0] = true;
    for (t, c) in [(1, 12.), (257, 12.), (273, 8.)] {
        d.recording.events.objectives[0] = (t, guard);
        assert_eq!(cost(&d), c);
    }
}

#[test]
fn no_confirmation_until_operator_action_and_no_offer_after_jump() {
    let (mut d, frames) = script();
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.cue(), Some((2, 2.)));
    assert_eq!(d.program(), Some(0));
    d.dismiss();
    assert_eq!(d.program(), Some(0));
    d.set_mode(Mode::Muted);
    assert!(!d.budget.allow(145));
    d.take(1);
    assert_eq!(d.program(), Some(1));
    d.step(&frames, 1, [true; 12]);
    assert!(d.cue().is_none());
    assert!(d.budget.0.is_empty());
    d.step(&frames, 129, [true; 12]);
    assert!(d.cue().is_none());
    d.program = None;
    d.step(&frames, 145, [true; 12]);
    assert!(d.cue().is_none());
}

#[test]
fn quota_edges_and_stale_acceptance() {
    let mut b = Budget::default();
    for (t, ok) in [
        (1, true),
        (512, false),
        (513, true),
        (1025, true),
        (3840, false),
        (3841, true),
    ] {
        assert_eq!(b.allow(t), ok);
    }
    let mut d = Desk::for_test(Mode::Mix, Some(1), Some((2, 1.)));
    d.display = Some(120);
    d.sync_input(Some(128));
    assert!(d.cue().is_none());
    assert_eq!(d.program(), Some(1));
}

#[test]
#[ignore = "local APAC #4 replay, collision cache and camera profiles"]
fn apac_rehearsal() -> anyhow::Result<()> {
    use std::{io::BufReader, path::PathBuf};
    let path = PathBuf::from(std::env::var("DLNS_TEST_REPLAY")?);
    let mut opts = Options::default();
    opts.parse("--dlns-window", Some("19361:22961".into()))?;
    opts.parse("--dlns-pov", Some("10".into()))?;
    let then = Instant::now();
    let (frames, config) = opts.load(Some(&path))?;
    println!(
        "decode: {:?}; ticks={} hits={} kills={} objectives={} clock={:?}/{:?}",
        then.elapsed(),
        frames.len(),
        config.events.hits.len(),
        config.events.kills.len(),
        config.events.objectives.len(),
        frames[0].match_time_secs,
        frames.last().unwrap().match_time_secs
    );
    let mut collision = BufReader::new(File::open("assets/cache/dl_midtown/collision.bin")?);
    let tris = crate::map_vpk::physics::read_collision_cache(&mut collision)?;
    let clip = CameraClip::from_triangles(tris);
    let started = Instant::now();
    let mut d = Desk::new(config, &frames, &clip)?;
    println!(
        "geometry: {:?} for {} samples; valid={}",
        started.elapsed(),
        d.recording.samples.len(),
        d.recording.samples.iter().flatten().count()
    );
    assert_eq!(d.mode(), Mode::Alerts);
    for mode in [Mode::Window, Mode::Mix, Mode::Muted] {
        d.restart();
        d.set_mode(mode);
        d.take(9);
        let mut seen = Vec::new();
        let start = Instant::now();
        for f in &frames {
            let ready = std::array::from_fn(|i| {
                f.players
                    .iter()
                    .any(|p| usize::from(p.slot) == i + 1 && p.alive() && !p.hidden)
            });
            d.step(&frames, f.tick, ready);
            if let Some((slot, _)) = d.cue() {
                assert_ne!(d.program(), Some(slot));
                seen.push((f.tick, slot + 1));
                d.take(slot);
            }
        }
        println!(
            "{mode:?} {} ticks {:?}: {:?}",
            frames.len(),
            start.elapsed(),
            seen
        );
        if seen.first() != Some(&(19697, 9)) {
            println!(
                "initial decision: {:?}",
                d.recording.evaluate(&frames, 336, 1616, 9, mode)
            );
        }
        assert!(seen.starts_with(&[(19697, 9), (20865, 3)]));
    }
    ingest::check_apac(&d.recording.events);
    Ok(())
}
