mod live;
mod rehearsal;
mod source2;
#[cfg(windows)]
mod steam;
pub(crate) mod watch_log;

pub(crate) use live::{Relay, resolve_relay, run_live, run_observed};
pub(crate) use rehearsal::replay_frames;
pub(crate) use source2::demo_window::{
    CombatKind, CombatPacket, PawnId, profile_demo_frames, profile_demo_last,
    replay_cue_audit_window, replay_demo_window, stream_demo_observed,
};
#[cfg(test)]
pub(crate) use source2::{demo_window::recorded_kelvin_cue_window, ingest_tests::scan_demo};
#[cfg(windows)]
pub(crate) use steam::{find_deadlock, run_lookup_worker};

use crate::match_state::Frame;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, TrySendError},
};
use std::time::Duration;

const SAMPLE_INTERVAL: i32 = 1;

#[derive(Clone, Debug)]
pub enum Message {
    Status(String),
    ResolvedRelay(Relay),
    Frame(Frame, Option<crate::dlns::live::Observation>),
}

// Keep the subset needed by the preview from Valve's CMsgFireBullets.
pub(crate) fn send(tx: &SyncSender<Message>, stop: &AtomicBool, mut message: Message) -> bool {
    while !stop.load(Ordering::Relaxed) {
        match tx.try_send(message) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(pending)) => message = pending,
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}
