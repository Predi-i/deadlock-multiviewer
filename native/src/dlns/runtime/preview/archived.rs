//! Paired evaluation over archived 4 Hz LOS and event traces. Fixtures are
//! numeric and private. Never ship the recorded operator path to the planner.
use super::*;
use crate::dlns::planner::{Hit, Kill, Sample};
use crate::ingest::sparse_demo_frame;
use serde::Deserialize;
use std::{io::Write, path::PathBuf};

#[derive(Deserialize)]
struct Case {
    mid: u64,
    frames: Vec<(u16, [u16; 12], u16, bool, usize)>,
    lane_hits: Vec<(i32, u16)>,
    hits: Vec<Hit>,
    kills: Vec<Kill>,
}

fn flags(bits: u16) -> [bool; 12] {
    std::array::from_fn(|i| bits & (1 << i) != 0)
}

#[test]
#[ignore = "DLNS_PREVIEW_INPUT points to a numeric 4 Hz replay fixture"]
fn paired_archive() -> anyhow::Result<()> {
    let path = PathBuf::from(std::env::var("DLNS_PREVIEW_INPUT")?);
    let case: Case = serde_json::from_slice(&std::fs::read(&path)?)?;
    let n = case.frames.len();
    assert!(n > 80);
    let mut desk = Desk::for_test(Mode::Scenes, None, None);
    let ids = std::array::from_fn(|i| (1 + i as i32, 1 + i as u32, if i < 6 { 2 } else { 3 }));
    for (i, &(active, views, objective, paused, _)) in case.frames.iter().enumerate() {
        desk.recording.samples.push(Some(Sample {
            tick: 1 + i as i32 * STEP,
            active: flags(active),
            framed: views.map(flags),
            objective: flags(objective),
        }));
        desk.recording.lineups.push((!paused).then_some(ids));
    }
    desk.recording.events.hits = case.hits;
    desk.recording.events.kills = case.kills;
    desk.recording.events.lane_hits = case.lane_hits;
    let frames: Vec<_> = (1..=1 + (n - 1) * 16)
        .map(|tick| {
            let mut f = sparse_demo_frame(tick as i32);
            f.players = Vec::new();
            f.match_time_secs = Some(tick as f64 / 64.);
            f
        })
        .collect();
    let mut baseline = Vec::with_capacity(n);
    let mut log =
        std::io::BufWriter::new(std::fs::File::create_new(path.with_extension("paired"))?);
    writeln!(log, "tick,program,prepare,offer,preview")?;
    for enabled in [false, true] {
        desk.restart();
        desk.program = None;
        if !enabled {
            desk.preview.next = i32::MAX;
        }
        for (i, &(available, _, _, _, slot)) in case.frames.iter().enumerate() {
            let tick = 1 + STEP * i as i32;
            assert!(slot <= 12);
            if desk.program != slot.checked_sub(1) {
                if slot == 0 {
                    desk.end_offer("unknown");
                    desk.clear_context();
                    desk.program = None;
                } else {
                    desk.take(slot - 1);
                }
            }
            // These fixtures already contain the extracted 4 Hz geometry.
            // Skip the separate live Alerts engine, which needs full frames.
            desk.legacy.next = (16 * i + desk.lead as usize).min(frames.len() - 1) + 1;
            desk.step(&frames, tick, flags(available));
            let prep = desk.preparation().map_or(0, |p| p.0 + 1);
            let offer = desk.cue().map_or(0, |p| p.0 + 1);
            let preview = desk.preview().map_or(0, |p| p.0 + 1);
            assert!(preview == 0 || (prep == 0 && offer == 0 && preview != slot));
            if !enabled {
                assert_eq!(preview, 0);
                baseline.push((prep, offer));
            } else {
                assert_eq!(
                    (prep, offer),
                    baseline[i],
                    "match {} tick {}",
                    case.mid,
                    tick
                );
                writeln!(log, "{tick},{slot},{prep},{offer},{preview}")?;
            }
        }
    }
    log.flush()?;
    println!("{} matched {} paired samples", case.mid, n);
    Ok(())
}

#[path = "closed_loop.rs"]
mod closed_loop;
