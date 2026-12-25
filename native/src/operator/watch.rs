use super::input;
use crate::{
    director::Director,
    ingest::{Relay, watch_log},
};
use bevy::prelude::*;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Resource)]
struct Watch {
    path: PathBuf,
    next_poll: Instant,
    last_relay: Option<Relay>,
}

pub(crate) fn register(app: &mut App, path: PathBuf) {
    app.insert_resource(Watch {
        path,
        next_poll: Instant::now(),
        last_relay: None,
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
    let now = Instant::now();
    if now < watch.next_poll {
        return;
    }
    watch.next_poll = now + Duration::from_secs(1);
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
