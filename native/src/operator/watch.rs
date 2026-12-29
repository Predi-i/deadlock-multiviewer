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

#[derive(Resource)]
struct Watch {
    path: PathBuf,
    next_poll: Instant,
    last_relay: Option<Relay>,
    last_stamp: Option<(u64, Option<SystemTime>)>,
}

pub(crate) fn register(app: &mut App, path: PathBuf) {
    app.insert_resource(Watch {
        path,
        next_poll: Instant::now(),
        last_relay: None,
        last_stamp: None,
    })
    .add_systems(Update, poll.after(input::input).before(crate::scene::actors::update_actors));
}

fn poll(
    mut watch: ResMut<Watch>,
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
    if stamp.is_some() && stamp == watch.last_stamp && director.active_match.is_some() {
        return;
    }
    watch.last_stamp = stamp;

    match watch_log::read(&watch.path, None) {
        Ok(Some(relay)) if watch.last_relay.as_ref() != Some(&relay) => {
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
            director.status = "Waiting for the Deadlock console log (-condebug).".into();
        }
        Ok(Some(_)) | Err(_) => {}
    }
}
