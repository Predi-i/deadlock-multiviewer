use super::input;
use crate::{
    director::Director,
    ingest::{Relay, watch_log},
};
use bevy::prelude::*;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// Ignore a `console.log` that hasn't been touched for >10 minutes on initial attach so
/// yesterday's crashed match doesn't auto-open and immediately 404 on startup.
const STALE_CONSOLE_LOG_SECS: u64 = 600;
/// Only warn that a running Deadlock lacks `-condebug` if `console.log` hasn't been
/// modified in >4 hours (avoids false alarms when sitting in Deadlock's lobby).
const WARN_STALE_CONDEBUG_SECS: u64 = 4 * 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CondebugStatus {
    #[default]
    Unknown,
    Active,
    Ready,
    Missing,
    Stale,
}

#[derive(Resource, Default)]
pub(super) struct WatchHealth {
    pub(super) status: CondebugStatus,
}

#[derive(Resource)]
struct Watch {
    path: PathBuf,
    next_poll: Instant,
    last_relay: Option<Relay>,
    last_stamp: Option<(u64, Option<SystemTime>)>,
    skipped_stale_stamp: Option<(u64, Option<SystemTime>)>,
}

pub(crate) fn register(app: &mut App, path: PathBuf) {
    app.init_resource::<WatchHealth>()
        .insert_resource(Watch {
            path,
            next_poll: Instant::now(),
            last_relay: None,
            last_stamp: None,
            skipped_stale_stamp: None,
        })
        .add_systems(
            Update,
            poll.after(input::input)
                .before(crate::scene::actors::update_actors),
        );
}

fn poll(
    mut watch: ResMut<Watch>,
    mut health: ResMut<WatchHealth>,
    mut director: ResMut<Director>,
    mut radar: ResMut<crate::dlns::radar::RadarState>,
    mut search: ResMut<input::Search>,
    map: Res<crate::scene::map::MidtownReady>,
) {
    if director.demo_stream.is_some() || !map.ready() {
        return;
    }
    // If the user stopped a local demo or cleared the active match, allow auto-watch
    // to re-attach immediately to the currently open Deadlock Watch match.
    if director.active_match.is_none() && watch.last_relay.is_some() {
        watch.last_relay = None;
        watch.last_stamp = None;
    }
    let now = Instant::now();
    if now < watch.next_poll {
        return;
    }
    watch.next_poll = now + Duration::from_secs(1);

    let stamp = fs::metadata(&watch.path)
        .ok()
        .map(|meta| (meta.len(), meta.modified().ok()));
    if stamp.is_none() {
        health.status = CondebugStatus::Missing;
    }
    if stamp.is_some() && stamp == watch.last_stamp && director.active_match.is_some() {
        return;
    }

    let age_secs = stamp
        .and_then(|(_, modified)| modified)
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .map(|age| age.as_secs());
    let is_stale = age_secs.is_some_and(|secs| secs > STALE_CONSOLE_LOG_SECS);
    if is_stale && director.active_match.is_none() {
        health.status = if age_secs.is_some_and(|secs| secs > WARN_STALE_CONDEBUG_SECS) {
            CondebugStatus::Stale
        } else {
            CondebugStatus::Ready
        };
        if watch.skipped_stale_stamp != stamp {
            watch.skipped_stale_stamp = stamp;
            crate::session_log::info(
                "FEED",
                &format!(
                    "ignoring stale console.log (> {}s old) until Deadlock writes a new watch session",
                    STALE_CONSOLE_LOG_SECS
                ),
            );
        }
        director.status = "Open a live match in Deadlock Watch.".into();
        watch.last_stamp = stamp;
        return;
    }
    if stamp.is_some() && !is_stale {
        health.status = CondebugStatus::Active;
    }
    watch.last_stamp = stamp;
    watch.skipped_stale_stamp = None;

    match watch_log::read(&watch.path, None) {
        Ok(Some(relay)) if watch.last_relay.as_ref() != Some(&relay) => {
            crate::session_log::info(
                "FEED",
                &format!("watch_log attached match={}", relay.match_id),
            );
            watch.last_relay = Some(relay.clone());
            search.value = relay.match_id.to_string();
            search.caret = search.value.len();
            search.select_all = false;
            search.error = None;
            search.relay = Some(relay.clone());
            radar.clear();
            director.open_relay(relay);
        }
        Ok(None) => {
            watch.last_relay = None;
            if director.active_match.is_none() {
                director.status = "Open a live match in Deadlock Watch.".into();
            }
        }
        Err(_) if director.active_match.is_none() => {
            director.status = "Open a live match in Deadlock Watch.".into();
        }
        Ok(Some(_)) | Err(_) => {}
    }
}
