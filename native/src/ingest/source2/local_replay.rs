//! Small, read-only catalogue of a complete local Deadlock recording. Read its
//! real footer and decode the first usable roster with the production visitor.
use super::demo_window::{DemoReadControl, open_demo, scan_demo_controlled};
use crate::SLOT_COUNT;
use anyhow::{Context, Result, ensure};
use haste::{
    demofile::DEMO_RECORD_BUFFER_SIZE,
    demostream::DemoStream,
    valveprotos::common::{CDemoFileHeader, EDemoCommands},
};
use prost::Message as _;
use std::{
    io::SeekFrom,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug)]
pub(crate) struct ReplayPlayer {
    pub slot: usize,
    pub hero: u32,
    pub name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ReplayInfo {
    pub first_tick: i32,
    pub last_tick: i32,
    pub players: Vec<ReplayPlayer>,
}

pub(crate) fn inspect_local_replay(path: &Path, guard: &DemoReadControl) -> Result<ReplayInfo> {
    guard.check()?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem")),
        "Choose a Deadlock .dem file."
    );
    let mut demo = open_demo(path).context("Not a readable Source 2 replay.")?;
    let first_cmd = demo.read_cmd_header().context("Incomplete demo header.")?;
    ensure!(
        first_cmd.cmd == EDemoCommands::DemFileHeader
            && (first_cmd.body_size as usize) < DEMO_RECORD_BUFFER_SIZE,
        "Invalid Source 2 replay header."
    );
    let header = CDemoFileHeader::decode(demo.read_cmd(&first_cmd)?)?;
    if let Some(game) = header
        .game
        .as_deref()
        .or(header.game_directory.as_deref())
        .filter(|value| !value.is_empty())
    {
        let lower = game.to_ascii_lowercase();
        ensure!(
            lower.contains("deadlock") || lower.contains("citadel"),
            "This replay belongs to a different game."
        );
    }
    let footer_offset = i64::from(demo.demo_header().fileinfo_offset);
    let len = demo.stream_len()?;
    ensure!(
        footer_offset >= 16 && (footer_offset as u64) < len,
        "The recording is missing its duration footer."
    );
    demo.seek(SeekFrom::Start(footer_offset as u64))?;
    let footer = demo
        .read_cmd_header()
        .context("Missing Source 2 replay footer.")?;
    ensure!(
        footer.cmd == EDemoCommands::DemFileInfo
            && (footer.body_size as usize) < DEMO_RECORD_BUFFER_SIZE
            && (footer_offset as u64 + u64::from(footer.size) + u64::from(footer.body_size)) <= len,
        "The recording's duration footer is incomplete."
    );
    demo.seek(SeekFrom::Start(demo.start_position()))?;
    let metadata_end = demo.file_info()?.playback_ticks();
    let last = match (footer.tick, metadata_end) {
        (a, b) if a > 0 && b > 0 => a.min(b),
        (a, b) => a.max(b),
    };
    ensure!(last > 0, "The replay has no positive playback ticks.");
    drop(demo);

    // Keep at most one fallback roster and one stable roster, never all Frames.
    // Wait for a real game clock where possible; very short/lobby recordings can
    // still render with a roster but without promising camera cues.
    let first = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&first);
    scan_demo_controlled(path, last, guard.clone(), move |frame| {
        if frame.tick <= 0 || frame.tick % 16 != 1 || frame.players.is_empty() {
            return true;
        }
        let mut players: Vec<_> = frame
            .players
            .iter()
            .filter(|p| p.hero > 0 && (1..=SLOT_COUNT).contains(&usize::from(p.slot)))
            .map(|p| ReplayPlayer {
                slot: usize::from(p.slot),
                hero: p.hero,
                name: p
                    .name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(30)
                    .collect(),
            })
            .collect();
        players.sort_by_key(|p| p.slot);
        players.dedup_by_key(|p| p.slot);
        if players.is_empty() {
            return true;
        }
        let clock_ready = frame
            .match_time_secs
            .is_some_and(|s| s.is_finite() && s >= 0.);
        let mut observed = observed.lock().unwrap();
        if observed.is_none() || clock_ready {
            *observed = Some((frame.tick, players));
        }
        !clock_ready
            && observed
                .as_ref()
                .is_some_and(|(tick, _)| frame.tick - tick < 60 * 64)
    })?;
    guard.check()?;
    let (first_tick, players) = first
        .lock()
        .unwrap()
        .take()
        .context("No playable Deadlock roster was found in the recording.")?;
    ensure!(
        first_tick <= last,
        "Replay clock and duration footer disagree."
    );
    Ok(ReplayInfo {
        first_tick,
        last_tick: last,
        players,
    })
}
