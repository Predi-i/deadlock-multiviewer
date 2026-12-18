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

#[test]
fn indication_never_calls_an_unusable_clock_or_missing_pov_healthy() {
    use Phase::*;
    let (mut d, mut frames) = script();
    d.program = None;
    d.step(&frames, 1, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(AwaitPov));
    d.take(0);
    d.step(&frames, 17, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(Warming));
    for f in &mut frames {
        f.match_time_secs = Some(9.5);
    }
    for tick in (33..=129).step_by(16) {
        d.step(&frames, tick, [true; 12]);
    }
    assert_eq!(d.indication(), Indication::blocked(StaticClock));
    assert_eq!(d.cue(), None);
    // Repeating the very same display tick without progress is a different
    // failure. Do not send the operator to a later clip for a frozen app.
    d.last_progress -= std::time::Duration::from_secs(1);
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(Stalled));
    d.last_progress = std::time::Instant::now();
    frames[144].match_time_secs = None;
    d.step(&frames, 145, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(LostSync));
    d.set_mode(Mode::Alerts);
    d.step(&frames, 161, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(Alerts));
    d.set_mode(Mode::Mix);
    assert_eq!(d.indication(), Indication::blocked(Warming));
}

#[test]
fn indication_uses_post_gate_action_and_only_verified_samples() {
    use Phase::*;
    for (eligible, exhausted, phase) in [
        (true, false, Monitoring),
        (true, true, Cooldown),
        (false, false, NoTarget),
    ] {
        let (mut d, frames) = script();
        if exhausted {
            assert!(d.budget.allow(1));
        }
        let mut allowed = [true; 12];
        allowed[2] = eligible;
        d.step(&frames, 129, allowed);
        assert_eq!(d.indication().phase, phase);
        assert_eq!(d.indication().usable_lead_s, Some(19.75));
        assert_eq!(d.cue().is_some(), eligible && !exhausted);
        d.step(&frames, 129 + 64, allowed);
        assert_eq!(d.indication(), Indication::blocked(TooLate));
        assert!(d.cue().is_none());
    }
    let (mut d, frames) = script();
    d.recording.events.kills.clear();
    d.recording.samples[76] = None;
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.indication().phase, ShortWindow);
    assert_eq!(d.indication().usable_lead_s, Some(16.75));
    d.lead = 0;
    d.restart();
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(ShortLead));
}

#[test]
fn invalidation_clears_a_previous_lead_and_hides_a_stale_offer() {
    let (mut d, frames) = script();
    d.step(&frames, 129, [true; 12]);
    assert!(d.cue().is_some());
    d.step(&frames, -1, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(Phase::LostSync));
    assert!(d.cue().is_none());
}

fn script_with_suffix(visible: usize) -> (Desk, Vec<Frame>) {
    let (mut d, mut f) = script();
    d.recording.tail_clock = f[visible..].iter().map(|f| f.match_time_secs).collect();
    f.truncate(visible);
    (d, f)
}

#[test]
fn continuity_after_the_clip_does_not_reward_an_unseen_kill() {
    // The scripted kill is at 417. At display tick 129 the normal policy
    // needs frames through at least 1209, but we are only showing a short clip.
    for (visible, expected) in [(400, false), (417, true), (512, true)] {
        let (mut d, frames) = script_with_suffix(visible);
        assert!(
            d.recording
                .evaluate(&frames, 128, visible - 1, 0, Mode::Mix)
                .is_err()
        );
        d.step(&frames, 129, [true; 12]);
        assert_eq!(d.indication().phase, Phase::Monitoring);
        assert_eq!(d.indication().usable_lead_s, Some(19.75));
        assert_eq!(d.cue().is_some(), expected);
        // Legacy does not ingest preview-only frames.
        assert_eq!(d.legacy.next, visible);
        assert_eq!(frames.last().unwrap().tick, visible as i32);
    }
}

#[test]
fn preview_clocks_must_cover_every_tick_and_rewind_starts_fresh() {
    let (mut d, frames) = script_with_suffix(512);
    d.recording.tail_clock[9] = None;
    d.step(&frames, 129, [true; 12]);
    assert!(d.cue().is_none());
    assert_eq!(d.indication(), Indication::blocked(Phase::LostSync));
    d.recording.tail_clock[9] = Some(522. / 64.);
    d.step(&frames, 1, [true; 12]);
    for tick in (17..=129).step_by(16) {
        d.step(&frames, tick, [true; 12]);
    }
    assert!(d.cue().is_some());
    d.step(&frames, 385, [true; 12]);
    assert_eq!(d.indication().phase, Phase::TooLate);
    assert!(d.cue().is_none());
    d.step(&frames, 401, [true; 12]);
    assert_eq!(d.indication(), Indication::blocked(Phase::ClipEnd));
    assert!(d.cue().is_none());
}

#[test]
fn real_eof_and_short_preview_never_wrap_or_fill_missing_ticks() {
    for count in [0, 1, 127, 128, 512] {
        let (mut d, frames) = script_with_suffix(512);
        d.recording.tail_clock.truncate(count);
        d.step(&frames, 129, [true; 12]);
        assert_eq!(d.indication(), Indication::blocked(Phase::ShortLead));
        assert!(d.cue().is_none());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "explicitly supplied local DEM, collision cache and optional private numeric trace"]
fn local_preview_reaches_the_display_end() -> anyhow::Result<()> {
    use crate::dlns::selection::ReplayRange;
    use crate::ingest::{DemoReadControl, inspect_local_replay};
    use std::{collections::BTreeMap, io::BufReader, path::PathBuf, time::Duration};

    let file = PathBuf::from(std::env::var("DM_MIX_UNPROFILED_REPLAY")?);
    let collision = PathBuf::from(std::env::var("DM_MIX_COLLISION")?);
    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, File::open(collision)?);
    let clip =
        CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut reader)?);
    let guard = DemoReadControl::new(Duration::from_secs(120));
    let info = inspect_local_replay(&file, &guard)?;
    let range = ReplayRange::new(info.first_tick, info.last_tick).unwrap();
    let span = range.default_span();
    let pov = info.players.first().map(|p| p.slot);
    let (frames, mut d) = Desk::open_local(&file, span, range.last, pov, guard, &clip)?;
    assert_eq!(frames.len(), span.len() as usize);
    assert_eq!(frames.first().unwrap().tick, span.start);
    assert_eq!(frames.last().unwrap().tick, span.end);
    assert_eq!(d.program(), pov.map(|n| n - 1));
    let tail = d.recording.tail_clock.len();
    assert!(tail <= 1280);
    assert!(d.recording.events.hits.iter().all(|h| h.tick <= span.end));
    assert!(d.recording.events.kills.iter().all(|k| k.tick <= span.end));
    let mut phases = BTreeMap::<String, usize>::new();
    let mut offers = Vec::new();
    let mut steps = Vec::new();
    let mut original = 0;
    let mut extended = 0;
    let mut raw = vec![0; SLOT_COUNT];
    let mut actors = Vec::new();
    for p in &frames[0].players {
        actors.push((p.slot, p.hero));
    }
    for (index, f) in frames.iter().enumerate().step_by(16) {
        let available = std::array::from_fn(|i| {
            f.players
                .iter()
                .any(|p| usize::from(p.slot) == i + 1 && p.alive() && !p.hidden)
        });
        d.step(&frames, f.tick, available);
        let phase = format!("{:?}", d.indication().phase);
        *phases.entry(phase.clone()).or_default() += 1;
        if let Some((slot, _)) = d.cue() {
            if d.offer.is_some_and(|o| o.tick == f.tick) {
                offers.push((f.tick, slot + 1));
            }
        }
        let plain = (index + d.lead as usize).min(frames.len() - 1);
        let plus = (index + d.lead as usize).min(frames.len() + tail - 1);
        let program = d.program().unwrap();
        let base = d
            .recording
            .evaluate(&frames, index, plain, program, d.mode());
        let next = d
            .recording
            .evaluate(&frames, index, plus, program, d.mode());
        if let Ok((decision, _)) = &base {
            original += 1;
            // Wherever the original full horizon fits, extra suffix data must
            // have no effect on existing policies.
            if base.as_ref().unwrap().1 == 40 {
                assert_eq!(base, next);
            }
            for (slot, count) in raw.iter_mut().enumerate() {
                let current = d
                    .recording
                    .evaluate(&frames, index, plain, slot, d.mode())
                    .unwrap()
                    .0;
                *count += usize::from(current.slot.is_some());
            }
            assert!(decision.gain.is_finite());
        }
        if next.is_ok() && frames.len() - index > 128 {
            extended += 1;
        }
        steps.push(
            json!({"tick":f.tick,"latest_tick":frames[0].tick+plus as i32,
            "original_latest_tick":frames[0].tick+plain as i32,"phase":phase,"current":program}),
        );
    }
    let mut contexts = Vec::new();
    let mut approaches = Vec::new();
    let mut scene_offers = Vec::new();
    let mut scene_phases = BTreeMap::<String, usize>::new();
    d.restart();
    d.set_mode(Mode::Scenes);
    for f in frames.iter().step_by(16) {
        let available = std::array::from_fn(|i| {
            f.players
                .iter()
                .any(|p| usize::from(p.slot) == i + 1 && p.alive() && !p.hidden)
        });
        d.step(&frames, f.tick, available);
        *scene_phases
            .entry(format!("{:?}", d.indication().phase))
            .or_default() += 1;
        if let Some(o) = d.offer.filter(|o| o.tick == f.tick) {
            scene_offers.push((f.tick, o.slot + 1));
        }
        if let Some(other) = d.recent_approach() {
            approaches.push((f.tick, other + 1));
        }
        let context = d.context();
        for row in context
            .current
            .into_iter()
            .chain(context.alternatives.into_iter().flatten())
        {
            if row.participants != 0 {
                assert!(row.last_seen_tick <= f.tick);
                contexts.push((
                    f.tick,
                    row.slot + 1,
                    row.participants,
                    row.last_seen_tick,
                    row.since_tick,
                ));
            }
        }
    }
    println!(
        "fixed initial POV, Scenes={scene_phases:?}, proposals={scene_offers:?}, observed_contacts={}, approach_samples={}",
        contexts.len(),
        approaches.len()
    );
    if let Some(out) = std::env::var_os("DM_MIX_NUMERIC_TRACE") {
        // Test-only, private, numeric. No names, IDs, strings from the replay,
        // paths, URLs or player commands. Refuse to overwrite any existing file.
        let writer = std::io::BufWriter::new(File::create_new(out)?);
        serde_json::to_writer(
            writer,
            &json!({
                "samples":d.recording.samples,"hits":d.recording.events.hits,
                "kills":d.recording.events.kills,"objectives":d.recording.events.objectives,
                "participants":actors,"steps":steps,"visible_end":span.end,
                "contexts":contexts,"scene_offers":scene_offers,"approaches":approaches
            }),
        )?;
    }
    println!(
        "span={span:?} tail={tail} samples={} full-or-short={original}->{extended} phases={phases:?} proposals={offers:?} raw_base_12={raw:?} hits={} kills={} participants={actors:?}",
        steps.len(),
        d.recording.events.hits.len(),
        d.recording.events.kills.len()
    );
    if tail == 1280 && original > 0 {
        assert!(extended >= original);
    }
    Ok(())
}

fn scenes_script() -> (Desk, Vec<Frame>) {
    let (mut d, frames) = script();
    let ids = std::array::from_fn(|i| (1 + i as i32, 1 + i as u32, if i < 6 { 2 } else { 3 }));
    d.recording.lineups = vec![Some(ids); d.recording.samples.len()];
    d.set_mode(Mode::Scenes);
    (d, frames)
}

#[test]
fn standby_is_camera_specific_bounded_and_never_steals_a_fast_ending() {
    let (mut d, frames) = scenes_script();
    let r = &mut d.recording;
    r.events.kills.clear();
    for j in [5, 6, 33, 35, 38, 40] {
        r.events.hits.push(crate::dlns::planner::Hit {
            tick: 129 + j * 16,
            attacker: 1,
            victim: 7,
            damage: 50,
            max_hp: 900,
        });
    }
    let plan = |r: &Recording, slot| r.prepare(8, 40, 1441, slot, 2);
    assert!(plan(r, 0).is_none());
    r.events.lane_hits = (1..=28).map(|i| (129 + i * 16, 1)).collect();
    let prep = plan(r, 0).unwrap();
    assert_eq!(prep.due, 513);
    assert!(plan(r, 3).is_none());
    assert!(r.prepare(8, 0, 1441, 0, 2).is_none());
    assert!(r.prepare(8, 40, 600, 0, 2).is_none());
    r.events.kills.push(Kill {
        tick: 530,
        killer: 1,
        victim: 7,
    });
    assert!(plan(r, 0).is_none());
    r.events.kills.clear();
    // Keep an active shot in the synthetic rolling evaluation.
    r.events.kills.push(Kill {
        tick: 929,
        killer: 1,
        victim: 7,
    });
    r.samples[8 + 14].as_mut().unwrap().active[2] = false;
    assert!(plan(r, 0).is_none());
    r.samples[8 + 14].as_mut().unwrap().active[2] = true;
    d.standby = Some(prep);
    for tick in (129..513).step_by(16) {
        d.step(&frames, tick, [true; 12]);
        assert!(d.preparation().is_some());
        assert!(d.cue().is_none());
        assert!(d.budget.0.is_empty());
    }
    d.step(&frames, 513, [true; 12]);
    assert_eq!(d.cue(), Some((2, 2.)));
    assert_eq!(d.program(), Some(0));
    assert_eq!(d.budget.0.len(), 1);
    assert!(d.preparation().is_none());
}

#[test]
fn standby_cancels_on_override_mode_change_hidden_target_and_discontinuity() {
    for fault in 0..5 {
        let (mut d, frames) = scenes_script();
        d.display = Some(129);
        d.standby = Some(Standby::fixture());
        assert_eq!(d.preparation(), Some((2, 6, true)));
        match fault {
            0 => d.take(1),
            1 => d.set_mode(Mode::Mix),
            2 => d.step(&frames, 130, std::array::from_fn(|i| i != 2)),
            3 => d.step(&frames, 400, [true; 12]),
            _ => d.step(&frames, 1, [true; 12]),
        }
        assert!(d.preparation().is_none());
        assert!(d.cue().is_none());
        assert!(d.budget.0.is_empty());
    }
}

#[test]
#[ignore = "DLNS_TEST_REPLAY = local 144508467.dem and collision cache"]
fn apac_lane_push_standby() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::var("DLNS_TEST_REPLAY")?);
    let mut opts = Options::default();
    opts.parse("--dlns-window", Some("19361:24481".into()))?;
    opts.parse("--dlns-pov", Some("4".into()))?;
    opts.parse("--dlns-mode", Some("scenes".into()))?;
    let (frames, config) = opts.load(Some(&path))?;
    let mut reader = std::io::BufReader::new(File::open("assets/cache/dl_midtown/collision.bin")?);
    let clip =
        CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut reader)?);
    let mut d = Desk::new(config, &frames, &clip)?;
    println!(
        "lane pressure {:?}",
        d.recording
            .events
            .lane_hits
            .iter()
            .filter(|(t, mask)| (19900..20600).contains(t) && mask & 8 != 0)
            .collect::<Vec<_>>()
    );
    let mut prep = None;
    let mut offer = None;
    for f in frames.iter().take(64 * 24).step_by(16) {
        let ready = std::array::from_fn(|i| {
            f.players
                .iter()
                .any(|p| usize::from(p.slot) == i + 1 && p.alive() && !p.hidden)
        });
        d.step(&frames, f.tick, ready);
        assert_eq!(d.program(), Some(3));
        if let Some((slot, remaining, push)) = d.preparation() {
            assert!(d.cue().is_none());
            println!("prepare {} #{} {remaining}s push={push}", f.tick, slot + 1);
            if slot == 1 && push {
                prep.get_or_insert(f.tick);
            }
        }
        if let Some(o) = d.offer.filter(|o| o.tick == f.tick) {
            println!("offer {} #{}", f.tick, o.slot + 1);
            if o.slot == 1 {
                offer.get_or_insert(f.tick);
            }
        }
    }
    assert_eq!(prep, Some(20001));
    assert_eq!(offer, Some(20385));
    Ok(())
}

#[test]
fn scenes_has_its_own_declared_horizons_and_does_not_change_mix() {
    let (mut d, frames) = scenes_script();
    for (depth, expected) in [(79, 40), (67, 28), (55, 16), (39, 0)] {
        let n = 128 + 16 * depth + RESERVE as usize;
        assert_eq!(
            d.recording
                .evaluate(&frames, 128, n, 0, Mode::Scenes)
                .unwrap()
                .1,
            expected
        );
        if depth < 67 {
            assert_eq!(
                d.recording.evaluate(&frames, 128, n, 0, Mode::Mix),
                Err("insufficient_lead")
            );
        }
    }
    assert_eq!(
        d.recording.evaluate(&frames, 128, 759, 0, Mode::Scenes),
        Err("insufficient_lead")
    );
    d.recording.lineups[2] = None;
    assert_eq!(
        d.recording.evaluate(&frames, 128, 1408, 0, Mode::Scenes),
        Err("invalid_lineup")
    );
    assert!(
        d.recording
            .evaluate(&frames, 128, 1408, 0, Mode::Mix)
            .is_ok()
    );
}

#[test]
fn scenes_context_only_reads_present_evidence_and_resets_after_manual_selection() {
    use crate::dlns::planner::Hit;
    let (mut d, frames) = scenes_script();
    d.recording.events.hits.push(Hit {
        tick: 145,
        attacker: 1,
        victim: 7,
        damage: 100,
        max_hp: 1000,
    });
    d.lead = 0;
    for t in (1..=129).step_by(16) {
        d.step(&frames, t, [true; 12]);
        assert!(d.context().alternatives.iter().all(Option::is_none));
    }
    assert_eq!(d.selected_secs(), Some(2.));
    assert_eq!(d.indication().phase, Phase::ShortLead);
    assert_eq!(d.context().current.unwrap().slot, 0);
    for t in [145, 161, 177] {
        d.step(&frames, t, [true; 12]);
        assert!(d.cue().is_none());
    }
    let scene = d
        .context()
        .alternatives
        .into_iter()
        .flatten()
        .next()
        .unwrap();
    assert_eq!(scene.slot, 2);
    assert_eq!(scene.last_seen_tick, 145);
    assert_eq!(scene.participants, (1 << 1) | (1 << 7));
    d.take(2);
    assert_eq!(d.context(), SceneContext::default());
    assert_eq!(d.selected_secs(), Some(0.));
    d.step(&frames, 193, [true; 12]);
    assert_eq!(
        d.context().current.unwrap().participants,
        scene.participants
    );
    d.step(&frames, 1, [true; 12]);
    assert_eq!(d.context(), SceneContext::default());
    assert_eq!(d.selected_secs(), Some(0.));
    d.set_mode(Mode::Mix);
    assert_eq!(d.context(), SceneContext::default());
}

#[test]
fn scenes_never_invents_coverage_from_a_partial_roster_or_clock_gap() {
    let (mut d, mut frames) = scenes_script();
    assert_eq!(crate::dlns::window::lineup(&frames[0]), None);
    frames[81].match_time_secs = None;
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.indication().phase, Phase::LostSync);
    assert_eq!(d.context(), SceneContext::default());
    assert_eq!(d.cue(), None);
}

#[test]
fn graphics_check_needs_real_visible_room_in_addition_to_planner_lead() {
    let (mut d, mut f) = script_with_suffix(1024);
    d.lead = 1280;
    assert!(!d.stats_window_available(&[], 273));
    assert!(!d.stats_window_available(&f, 129));
    assert!(d.stats_window_available(&f, 273));
    // Last complete query: anchor=560, upper=1008, reserve through 1016.
    assert!(d.stats_window_available(&f, 561));
    assert!(!d.stats_window_available(&f, 562));
    assert!(!d.recording.tail_clock.is_empty());
    d.lead = 455;
    assert!(!d.stats_window_available(&f, 561));
    d.lead = 456;
    assert!(d.stats_window_available(&f, 561));
    assert!(!d.stats_window_available(&f, 560));
    f[560].tick = 569;
    assert!(!d.stats_window_available(&f, 561));
}

#[test]
fn stats_are_manual_temporary_and_never_appear_in_standard_modes() {
    use crate::dlns::StatsReply;
    let (mut d, frames) = scenes_script();
    d.recording.events.kills.clear();
    d.step(&frames, 129, [true; 12]);
    assert_eq!(d.stats_reply(), None);
    d.check_stats(&frames, 129);
    assert_eq!(d.stats_reply(), Some(StatsReply::Unknown));
    let before = d.stats;
    d.check_stats(&frames, 130);
    assert_eq!(
        d.stats, before,
        "a second click did not extend the first response"
    );
    d.take(0);
    assert_eq!(
        d.stats_reply(),
        None,
        "even a manual confirmation of the same view clears a prior answer"
    );
    d.check_stats(&frames, 129);
    d.step(&frames, 129, [false; 12]);
    assert_eq!(
        d.stats_reply(),
        None,
        "the current view was lost before the next 4 Hz update"
    );
    d.take(1);
    assert_eq!(d.stats_reply(), None);
    d.check_stats(&frames, 129);
    d.step(&frames, 145, [true; 12]);
    d.step(&frames, 161, [true; 12]);
    d.step(&frames, 177, [true; 12]);
    d.step(&frames, 193, [true; 12]);
    assert_eq!(d.stats_reply(), None);
    d.set_mode(Mode::Mix);
    d.check_stats(&frames, 193);
    assert_eq!(d.stats_reply(), None);
}

#[test]
fn scenes_context_rejects_a_past_transfer_but_does_not_read_a_future_one() {
    let (mut d, frames) = scenes_script();
    let mut tracker = DeskContext::default();
    let now = d.recording.observe(&frames, 128, Some(0), &mut tracker);
    assert_eq!(now.current.unwrap().slot, 0);
    d.recording.lineups[9].as_mut().unwrap()[0].0 = 111;
    assert_eq!(
        d.recording.observe(&frames, 128, Some(0), &mut tracker),
        now
    );
    assert_eq!(
        d.recording.evaluate(&frames, 128, 1408, 0, Mode::Scenes),
        Err("invalid_lineup")
    );
    d.recording.lineups[7].as_mut().unwrap()[0].0 = 222;
    assert_eq!(
        d.recording.observe(&frames, 128, Some(0), &mut tracker),
        SceneContext::default()
    );
}

#[test]
fn scenes_cannot_earn_points_for_invisible_outcomes_or_objective_halos() {
    let (mut d, mut frames) = scenes_script();
    let end = 401;
    d.recording.tail_clock = frames[end..].iter().map(|f| f.match_time_secs).collect();
    frames.truncate(end);
    let mut mask = [false; 12];
    mask[3] = true;
    d.recording.events.objectives.push((end as i32, mask));
    let before = d
        .recording
        .evaluate(&frames, 128, 1408, 0, Mode::Scenes)
        .unwrap();
    for row in d
        .recording
        .samples
        .iter_mut()
        .flatten()
        .filter(|s| s.tick > end as i32)
    {
        row.framed.fill([true; 12]);
        row.objective.fill(true);
    }
    d.recording
        .events
        .objectives
        .push((end as i32 + 1, [true; 12]));
    d.recording.events.hits.push(crate::dlns::planner::Hit {
        tick: end as i32 + 1,
        attacker: 1,
        victim: 7,
        damage: 100,
        max_hp: 100,
    });
    d.recording.events.kills.push(Kill {
        tick: 440,
        killer: 1,
        victim: 7,
    });
    let after = d
        .recording
        .evaluate(&frames, 128, 1408, 0, Mode::Scenes)
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn the_current_pawn_must_still_exist_when_scenes_admits_a_new_offer() {
    for lag in [0, 1, 4, 7] {
        let (mut desk, frames) = scenes_script();
        let mut visible = [true; SLOT_COUNT];
        visible[0] = false;
        desk.step(&frames, 129 + lag, visible);
        assert!(desk.cue().is_none());
        assert_eq!(desk.indication().phase, Phase::NoTarget);
        assert_eq!(desk.program(), Some(0));
        assert_eq!(desk.context(), SceneContext::default());
        assert!(desk.budget.0.is_empty());
    }
}

#[test]
fn a_repeated_display_tick_does_not_restore_lost_camera_context_or_offer() {
    let (mut desk, frames) = scenes_script();
    let mut visible = [true; SLOT_COUNT];
    desk.step(&frames, 129, visible);
    assert_eq!(desk.context().current.unwrap().slot, 0);
    visible[0] = false;
    desk.step(&frames, 130, visible);
    assert_eq!(desk.context(), SceneContext::default());
    desk.step(&frames, 130, [true; SLOT_COUNT]);
    assert_eq!(desk.context(), SceneContext::default());
    desk.step(&frames, 145, [true; SLOT_COUNT]);
    assert_eq!(desk.context().current.unwrap().slot, 0);

    let (mut mix, frames) = script();
    mix.step(&frames, 129, [true; SLOT_COUNT]);
    assert_eq!(mix.cue(), Some((2, 2.)));
    visible[0] = true;
    visible[2] = false;
    mix.step(&frames, 129, visible);
    assert!(mix.cue().is_none());
    mix.step(&frames, 129, [true; SLOT_COUNT]);
    assert!(mix.cue().is_none());
}
