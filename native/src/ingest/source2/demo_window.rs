//! Opt-in benchmark input. Decode from the beginning so transient packet state
//! survives into the retained frames; Haste's run_to_tick skips intervening packets.
use super::{FrameSink, MatchVisitor};
use crate::{SLOT_COUNT, match_state::Frame};
use anyhow::{Context as _, Result, bail, ensure};
use haste::{demofile::DemoFile, demostream::DemoStream, parser::Parser};
use std::{
    collections::BTreeMap,
    fs::File,
    io::BufReader,
    path::Path,
    sync::{Arc, Mutex},
};

const MAX_END_TICK: i32 = 16_384;
const MAX_FRAMES: i32 = 1_024;

// Haste propagates visitor errors. Only this marker means the inspector asked to stop.
#[derive(Debug)]
pub(super) struct InspectionComplete;

impl std::fmt::Display for InspectionComplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("frame inspection complete")
    }
}

pub(super) fn scan_stream(
    path: &Path,
    stream: impl DemoStream,
    through: i32,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    let visitor = MatchVisitor::new(FrameSink::Inspect {
        through,
        inspect: Box::new(inspect),
    });
    let mut parser = Parser::from_stream_with_visitor(stream, visitor)
        .with_context(|| format!("Creating parser for {}", path.display()))?;
    match parser.run_to_end() {
        Err(err) if err.is::<InspectionComplete>() => Ok(()),
        result => result.with_context(|| format!("Scanning {}", path.display())),
    }
}

pub(super) fn scan_demo(
    path: &Path,
    through: i32,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("Opening {}", path.display()))?;
    let stream = DemoFile::start_reading(BufReader::new(file))
        .with_context(|| format!("Reading demo header for {}", path.display()))?;
    scan_stream(path, stream, through, inspect)
}

fn parse_window(spec: &str) -> Result<(i32, i32)> {
    let tick = |s: &str| {
        ensure!(
            s.bytes().all(|b| b.is_ascii_digit()),
            "DM_DEMO_WINDOW requires positive decimal ticks"
        );
        s.parse::<i32>().context("Invalid DM_DEMO_WINDOW tick")
    };
    let (start, end) = spec
        .split_once(':')
        .context("DM_DEMO_WINDOW requires START:END (inclusive)")?;
    let (start, end) = (tick(start)?, tick(end)?);
    ensure!(
        start > 0 && start <= end && end <= MAX_END_TICK && end - start < MAX_FRAMES,
        "DM_DEMO_WINDOW requires 1 <= START <= END <= {MAX_END_TICK}, at most {MAX_FRAMES} frames"
    );
    Ok((start, end))
}

fn full_roster(frame: &Frame) -> bool {
    frame
        .players
        .iter()
        .map(|p| p.slot)
        .eq(1..=SLOT_COUNT as u8)
}

fn complete_ticks(frames: &[Frame], start: i32, end: i32) -> bool {
    frames.iter().map(|f| f.tick).eq(start..=end)
}

fn read_window(path: &Path, spec: &str) -> Result<Vec<Frame>> {
    let (start, end) = parse_window(spec)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem")),
        "DM_DEMO_WINDOW requires --replay-file <file.dem>"
    );
    let frames = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&frames);
    scan_demo(path, end, move |frame| {
        if (start..=end).contains(&frame.tick) {
            captured.lock().unwrap().push(frame.clone());
        }
        frame.tick < end
    })?;
    let frames = Arc::into_inner(frames)
        .context("Demo frame buffer still shared")?
        .into_inner()
        .unwrap();
    // Both paths need every tick: a gap can hide a short cue.
    ensure!(
        complete_ticks(&frames, start, end),
        "{}: incomplete demo window {spec} ({} frames)",
        path.display(),
        frames.len()
    );
    Ok(frames)
}

pub(crate) fn replay_demo_window(path: &Path, spec: &str) -> Result<Vec<Frame>> {
    let frames = read_window(path, spec)?;
    if !full_roster(&frames[0]) {
        let start = frames[0].tick;
        let starting_slots: Vec<_> = frames[0]
            .players
            .iter()
            .map(|p| (p.slot, p.hero, p.team))
            .collect();
        let mut frames_by_roster_size = BTreeMap::new();
        for frame in &frames {
            *frames_by_roster_size
                .entry(frame.players.len())
                .or_insert(0) += 1;
        }
        let first_full_tick = frames.iter().find(|f| full_roster(f)).map(|f| f.tick);
        bail!(
            "{}: missing starting roster at tick {start}; (slot, hero, team): {starting_slots:?}; \
             frames by roster size: {frames_by_roster_size:?}; first full roster: {first_full_tick:?}",
            path.display()
        );
    }
    Ok(frames)
}

// Smaller recorded matches can establish cue coverage, not 12-camera performance.
// The mask uses zero-based camera indices; demo player slots are one-based.
pub(crate) fn replay_cue_audit_window(
    path: &Path,
    spec: &str,
    focus_slot: Option<usize>,
) -> Result<(Vec<Frame>, u16)> {
    let frames = read_window(path, spec)?;
    let slots = audit_slots(&frames, focus_slot)?;
    Ok((frames, slots))
}

fn audit_slots(frames: &[Frame], focus_slot: Option<usize>) -> Result<u16> {
    let mut expected = None;
    for frame in frames {
        let tick = frame.tick;
        let mut mask = 0u16;
        for p in &frame.players {
            let slot = usize::from(p.slot);
            ensure!(
                (1..=SLOT_COUNT).contains(&slot),
                "Invalid slot {slot} at tick {tick}"
            );
            let bit = 1u16 << (slot - 1);
            ensure!(mask & bit == 0, "Duplicate slot {slot} at tick {tick}");
            ensure!(
                matches!(p.team, 2 | 3)
                    && p.hero != 0
                    && !p.name.is_empty()
                    && p.position
                        .into_iter()
                        .chain(p.velocity)
                        .chain(p.eye_angles)
                        .chain([p.pitch, p.yaw, p.body_yaw, p.scale])
                        .all(f32::is_finite),
                "Invalid player or pose for slot {slot} at tick {tick}"
            );
            mask |= bit;
        }
        ensure!(mask != 0, "Empty roster at tick {tick}");
        ensure!(
            *expected.get_or_insert(mask) == mask,
            "Roster slots changed at tick {tick}"
        );
    }
    let slots = expected.context("Empty cue audit window")?;
    if let Some(index) = focus_slot {
        ensure!(
            index < SLOT_COUNT && slots & (1 << index) != 0,
            "Requested Focus camera is absent from the cue audit roster"
        );
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_window_bounds_are_inclusive_and_limit_prefix_and_storage() {
        assert_eq!(parse_window("1:1024").unwrap(), (1, 1024));
        assert_eq!(parse_window("16384:16384").unwrap(), (16384, 16384));
        for bad in ["", "12", ":4", "2:", "2:4:6", "-1:2", "+1:2", "0: 1", "3:2"] {
            assert!(parse_window(bad).is_err(), "{bad:?}");
        }
        for bad in ["0:0", "0:1", "1:1025", "16384:16385", "1:2147483648"] {
            assert!(parse_window(bad).is_err(), "{bad:?}");
        }
    }

    fn sparse_frame(tick: i32) -> Frame {
        let players = [2u8, 12]
            .into_iter()
            .map(|slot| crate::match_state::Player {
                slot,
                controller_index: i32::from(slot),
                pawn_index: i32::from(slot) + 100,
                hero: u32::from(slot),
                team: if slot == 2 { 2 } else { 3 },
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
                scale: 1.,
                model_override: None,
                flags: Default::default(),
                animation: Default::default(),
                pose_recipe: None,
                soul_bag: None,
            })
            .collect();
        Frame {
            tick,
            players,
            effects: vec![],
            objectives: vec![],
            projectiles: vec![],
            world_props: vec![],
            links: vec![],
            native_particles: vec![],
            world_effects: vec![],
            pickups: vec![],
            urns: vec![],
            urn_return: None,
            rifts: vec![],
            match_time_secs: None,
        }
    }

    #[test]
    fn demo_window_requires_every_tick_exactly_once() {
        let mut frames = [sparse_frame(1), sparse_frame(2), sparse_frame(3)];
        assert!(complete_ticks(&frames, 1, 3));
        assert!(!complete_ticks(&frames[..2], 1, 3));
        frames[1].tick = 1;
        assert!(!complete_ticks(&frames, 1, 3));
    }

    #[test]
    fn cue_audit_accepts_stable_sparse_slots_but_not_an_absent_focus() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        frames[1].players.reverse();
        assert!(!full_roster(&frames[0]));
        assert_eq!(audit_slots(&frames, None).unwrap(), 0x802);
        assert_eq!(audit_slots(&frames, Some(1)).unwrap(), 0x802);
        assert!(audit_slots(&frames, Some(0)).is_err());
        assert!(audit_slots(&frames, Some(SLOT_COUNT)).is_err());
    }

    #[test]
    fn cue_audit_rejects_empty_missing_duplicate_changed_and_invalid_slots() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        for slot in [0, 2, 11, 13] {
            frames[1].players[1].slot = slot;
            assert!(audit_slots(&frames, None).is_err(), "slot {slot}");
        }
        frames[1].players.pop();
        assert!(audit_slots(&frames, None).is_err());
        frames[1].players.clear();
        assert!(audit_slots(&frames[1..], None).is_err());
    }

    #[test]
    fn cue_audit_rejects_unsupported_team_and_nonfinite_pose() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        frames[1].players[0].team = 1;
        assert!(audit_slots(&frames, None).is_err());
        frames[1].players[0].team = 2;
        frames[1].players[0].position[2] = f32::NAN;
        assert!(audit_slots(&frames, None).is_err());
    }

    #[test]
    fn demo_window_rejects_non_demo_and_missing_file() {
        let path = Path::new("fixtures/missing-demo-window.dem");
        let err = replay_demo_window(path, "1:2").unwrap_err();
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(replay_demo_window(&path.with_extension("bin"), "1:2").is_err());
    }

    #[test]
    fn demo_scan_bounds_empty_ticks_but_propagates_truncation_in_range() {
        use haste::{demostream::ReadCmdError, valveprotos::common::EDemoCommands};
        use std::io::{Cursor, ErrorKind};

        // A sync tick at t2 followed by a missing packet body at t3.
        let mut bytes = b"PBDEMS2\0".to_vec();
        bytes.resize(16, 0);
        let sync = EDemoCommands::DemSyncTick as u8;
        bytes.extend([sync, 2, 0, EDemoCommands::DemPacket as u8, 3, 1]);
        let path = Path::new("fixtures/truncated.dem");
        let stream = || DemoFile::start_reading(Cursor::new(&bytes)).unwrap();
        scan_stream(path, stream(), 1, |_| true).expect("stop even without player frames");
        let err = scan_stream(path, stream(), 3, |_| true).expect_err("missing packet body");
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(matches!(
            err.downcast_ref::<ReadCmdError>(),
            Some(ReadCmdError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof
        ));
    }
}
