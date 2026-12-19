use super::{
    Message, send,
    source2::{FrameSink, MatchVisitor, match_parser},
};
use anyhow::{Context as _, Result, ensure};
use haste::broadcast::{BroadcastHttp, BroadcastHttpClientError};
use reqwest::StatusCode;
use std::{
    cell::RefCell,
    fmt,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Relay {
    pub(crate) match_id: u64,
    pub(crate) url: String,
}

impl fmt::Debug for Relay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Relay")
            .field("match_id", &self.match_id)
            .finish_non_exhaustive()
    }
}

impl FromStr for Relay {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let url = reqwest::Url::parse(value).context("Enter a Valve SourceTV broadcast URL.")?;
        let valve = url
            .host_str()
            .is_some_and(|host| host.ends_with(".steamcontent.com"));
        let path = url.path().trim_end_matches('/');
        ensure!(
            valve
                && matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Enter a Valve SourceTV broadcast URL."
        );
        let match_id = path
            .strip_prefix("/tv/")
            .and_then(|path| path.split_once('_'))
            .filter(|(_, key)| !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|(id, _)| id.parse::<u64>().ok())
            .filter(|&id| id > 0)
            .context("The SourceTV broadcast URL is missing a match ID or key.")?;
        Ok(Self {
            match_id,
            url: url.as_str().trim_end_matches('/').to_owned(),
        })
    }
}

pub(crate) fn resolve_relay(match_id: u64, stop: &AtomicBool) -> Result<Option<Relay>> {
    #[cfg(windows)]
    {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if let Some(relay) = super::watch_log::path()
            .ok()
            .and_then(|path| super::watch_log::read(&path, Some(match_id)).ok().flatten())
        {
            return Ok(Some(relay));
        }
        let Some(url) = super::steam::broadcast_url(match_id, stop)? else {
            return Ok(None);
        };
        let relay = url
            .parse::<Relay>()
            .context("Steam returned an invalid SourceTV address.")?;
        ensure!(
            relay.match_id == match_id,
            "Steam returned an address for a different match."
        );
        Ok(Some(relay))
    }
    #[cfg(not(windows))]
    {
        let _ = (match_id, stop);
        anyhow::bail!("Match ID lookup requires the Steam client on Windows.")
    }
}

pub fn run_live(
    match_id: u64,
    relay: Option<Relay>,
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    run_observed(match_id, relay, tx, stop, None)
}

pub(crate) fn run_observed(
    match_id: u64,
    relay: Option<Relay>,
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
    clip: Option<crate::camera_clip::CameraClip>,
) -> Result<()> {
    let relay = match relay {
        Some(relay) => relay,
        None => {
            let Some(relay) = resolve_relay(match_id, &stop)? else {
                return Ok(());
            };
            if !send(&tx, &stop, Message::ResolvedRelay(relay.clone())) {
                return Ok(());
            }
            relay
        }
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = reqwest::Client::builder()
                .user_agent("Valve/Steam HTTP Client 1.0 (1422450)")
                .timeout(Duration::from_secs(8))
                .build()?;
            let mut remaining = 5;
            let stream = loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                match BroadcastHttp::start_streaming(client.clone(), relay.url.clone()).await {
                    Ok(broadcast) => break broadcast,
                    Err(error) => {
                        remaining -= 1;
                        if remaining == 0 || !retry_source_tv(&error) {
                            return Err(source_tv_start_error(match_id, error));
                        }
                        if remaining == 4
                            && !send(
                                &tx,
                                &stop,
                                Message::Status("Waiting for Valve SourceTV…".into()),
                            )
                        {
                            return Ok(());
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                }
            };
            if !send(
                &tx,
                &stop,
                Message::Status(format!("Match {match_id} · receiving SourceTV")),
            ) {
                return Ok(());
            }
            let visitor = RefCell::new(MatchVisitor::new(FrameSink::Channel {
                tx,
                stop: stop.clone(),
                tap: clip.map(|c| Box::new(crate::dlns::live::Tap::new(c))),
            }));
            let mut parser = match_parser(stream, &visitor)
                .context("Could not initialize the SourceTV decoder.")?;
            while !stop.load(Ordering::Relaxed) {
                let packet = parser.demo_stream_mut().next_packet().await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match packet {
                    Some(Ok(_)) => {
                        visitor
                            .borrow_mut()
                            .received_fragment(std::time::Instant::now());
                        if let Err(error) = parser.run_to_end() {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            return Err(error)
                                .context("Could not decode the live SourceTV broadcast.");
                        }
                    }
                    Some(Err(error)) => {
                        return Err(error)
                            .context("SourceTV broadcast interrupted. Press Enter to retry.");
                    }
                    None => {
                        visitor.borrow_mut().seal_pending(parser.context())?;
                        break;
                    }
                }
            }
            Ok(())
        })
}

type StartError = BroadcastHttpClientError<reqwest::Error>;

fn retry_source_tv(error: &StartError) -> bool {
    match error {
        StartError::StatusCode(status) => {
            *status == StatusCode::NOT_FOUND || status.is_server_error()
        }
        StartError::HttpClientError(error) => !error.is_builder(),
        StartError::BuildRequestError(_) | StartError::JsonError(_) => false,
    }
}

fn source_tv_start_error(match_id: u64, error: StartError) -> anyhow::Error {
    let message = match &error {
        StartError::StatusCode(StatusCode::NOT_FOUND) => format!(
            "Valve SourceTV for match {match_id} is unavailable (HTTP 404). Press Enter to retry the relay."
        ),
        StartError::StatusCode(StatusCode::TOO_MANY_REQUESTS) => format!(
            "Valve SourceTV is rate limited for match {match_id} (HTTP 429). Try again later."
        ),
        StartError::StatusCode(status) => {
            format!(
                "Valve SourceTV returned HTTP {} for match {match_id}.",
                status.as_u16()
            )
        }
        StartError::JsonError(_) => {
            format!("Valve SourceTV returned unreadable sync data for match {match_id}.")
        }
        StartError::HttpClientError(error) if error.is_timeout() => {
            format!("The Valve SourceTV request timed out for match {match_id}.")
        }
        _ => format!("Could not open Valve SourceTV for match {match_id}."),
    };
    match error {
        StartError::HttpClientError(error) => anyhow::Error::new(error.without_url()),
        error => anyhow::Error::new(error),
    }
    .context(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_errors_report_the_relay_status_and_retry_only_transient_http_errors() {
        for (status, retries) in [
            (StatusCode::NOT_FOUND, true),
            (StatusCode::SERVICE_UNAVAILABLE, true),
            (StatusCode::FORBIDDEN, false),
            (StatusCode::TOO_MANY_REQUESTS, false),
        ] {
            let error = StartError::StatusCode(status);
            assert_eq!(retry_source_tv(&error), retries);
            let message = source_tv_start_error(42, error).to_string();
            assert!(message.contains("Valve SourceTV"));
            assert!(message.contains(&format!("HTTP {}", status.as_u16())));
        }
    }
}

#[cfg(test)]
mod replayed_relay {
    use super::*;
    use crate::{
        camera_clip::CameraClip,
        dlns::live::{Monitor, Tap},
        match_state::Timeline,
    };
    use haste::broadcast::BroadcastFile;
    use std::{
        io::{BufReader, Cursor, Read, Seek, SeekFrom},
        path::Path,
        sync::{Mutex, mpsc},
        time::Instant,
    };

    #[derive(Clone, Default)]
    struct Growing(Arc<Mutex<Cursor<Vec<u8>>>>);

    impl Read for Growing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().read(buf)
        }
    }

    impl Seek for Growing {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.0.lock().unwrap().seek(pos)
        }
    }

    // Recorded start, full and 12 SourceTV deltas. Only append the bytes of
    // one physical fragment at a time; the parser cannot read into the next.
    // The spectator clock below is explicitly simulated, not a measured lead.
    #[test]
    #[ignore = "recorded SourceTV transport with an explicitly provided Midtown collision mesh"]
    fn recorded_source_tv_decodes_in_bursts_without_seeing_the_future() -> Result<()> {
        let mut bytes = std::fs::File::open(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin"),
        )?;
        let path = std::env::var_os("DM_MIX_COLLISION").context("DM_MIX_COLLISION")?;
        let mut collision = BufReader::with_capacity(4 * 1024 * 1024, std::fs::File::open(path)?);
        let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(
            &mut collision,
        )?);
        let (tx, rx) = mpsc::sync_channel(512);
        let visitor = RefCell::new(MatchVisitor::new(FrameSink::Channel {
            tx,
            stop: Arc::new(AtomicBool::new(false)),
            tap: Some(Box::new(Tap::new(clip))),
        }));
        let reader = Growing::default();
        let mut parser = match_parser(BroadcastFile::start_reading(reader.clone()), &visitor)?;
        let mut monitor = Monitor::default();
        let mut timeline = Timeline::new(Vec::new());
        timeline.reset(crate::match_state::Source::Live);
        let ends = [
            393274, 769092, 1294916, 1813898, 2266884, 2694171, 3129767, 3558772, 3990306, 4454259,
            4986699, 5432939, 5898832, 6389803,
        ];
        let mut count = 0;
        let mut latest = None;
        let mut checked = 0;
        let mut actual_steps = [0usize; 4];
        let mut live_steps = 0;
        let mut issued = 0;
        let mut scene_steps = 0;
        let mut active_offers = 0;
        let mut complete = 0;
        let mut total_hits = 0;
        let mut total_kills = 0;
        let begin = Instant::now();
        let mut schedule = Vec::new();
        for (index, end) in ends.into_iter().enumerate() {
            {
                let mut stream = reader.0.lock().unwrap();
                let pos = stream.get_ref().len();
                stream.get_mut().resize(end, 0);
                bytes.read_exact(&mut stream.get_mut()[pos..])?;
            }
            let at = begin + Duration::from_secs(index.saturating_sub(2) as u64 * 3);
            visitor.borrow_mut().received_fragment(at);
            let parse_begin = Instant::now();
            parser.run_to_end()?;
            if index + 1 == ends.len() {
                visitor.borrow_mut().seal_pending(parser.context())?;
            }
            let parsed = parse_begin.elapsed();
            let mut delta = 0;
            while let Ok(message) = rx.try_recv() {
                let Message::Frame(frame, Some(data)) = message else {
                    panic!("missing observations")
                };
                if let Some(last) = latest {
                    assert_eq!(frame.tick, last + 1);
                }
                latest = Some(frame.tick);
                assert_eq!(data.arrived, Some(at));
                let (hits, kills, grid) = data.audit(frame.tick);
                total_hits += hits;
                total_kills += kills;
                complete += usize::from(grid);
                count += 1;
                delta += 1;
                monitor.push(data);
                timeline.push_live(frame);
            }
            schedule.push((at, parsed, latest));
            let mut diagnostic = None;
            if let Some(head) = timeline.live_head_time() {
                if let Some(tick) = timeline.live_cue_tick_at(head - 20.) {
                    let active = timeline.newest_live_player(0).map(|_| 0);
                    assert!(monitor.verify(tick, None, at).is_err());
                    assert!(
                        monitor
                            .verify(tick, active, at + Duration::from_secs(8))
                            .is_err()
                    );
                    for slot in 0..crate::SLOT_COUNT {
                        match monitor.verify(tick, Some(slot), at) {
                            Ok(proof) => {
                                if let Some(d) = proof.decide(crate::dlns::Mode::Mix) {
                                    checked += 1;
                                    assert!(d.gain.is_finite());
                                    diagnostic = Some(format!(
                                        "lead {:.2} {}",
                                        proof.verified_secs(),
                                        d.reason
                                    ));
                                }
                            }
                            Err(block) if diagnostic.is_none() => {
                                diagnostic = Some(format!("{block:?}"))
                            }
                            _ => {}
                        }
                    }
                }
            }
            if let Some(head) = timeline.live_head_time() {
                // Three seconds of 4 Hz display progress between real network
                // fragments. These are counterfactual spectator clocks, not
                // a claim of measured live lead or human response.
                for (band, lead) in [20., 17., 14., 10.].into_iter().enumerate() {
                    for q in 0..12 {
                        let stamp = at + Duration::from_millis(250 * q);
                        let Some(tick) = timeline.live_cue_tick_at(head - lead + q as f64 / 4.)
                        else {
                            continue;
                        };
                        for slot in 0..crate::SLOT_COUNT {
                            let Ok(proof) = monitor.verify(tick, Some(slot), stamp) else {
                                continue;
                            };
                            if let Some(d) = proof.decide(crate::dlns::Mode::Scenes) {
                                assert!(d.gain.is_finite());
                                assert!(proof.verified_secs() <= lead - q as f64 / 4.);
                                assert!(!matches!(
                                    d.reason,
                                    "invalid_event"
                                        | "invalid_horizon"
                                        | "insufficient_lead"
                                        | "inactive_current"
                                ));
                                // The same sealed client prefix must reach production pacing.
                                // Each independent synthetic start has a fresh quota.
                                let mut live = crate::dlns::LiveScenes::default();
                                let notice = live.step(&proof, [true; 12], Instant::now());
                                if let crate::dlns::Notice::Switch(target, _) = notice {
                                    assert_eq!(Some(target), d.slot);
                                    issued += 1;
                                }
                                assert_ne!(live.reason, "invalid_lineup");
                                live_steps += 1;
                                scene_steps += 1;
                                actual_steps[band] += 1;
                                active_offers += usize::from(d.slot.is_some());
                            }
                        }
                    }
                }
            }
            println!(
                "part={index} frames={delta} latest={latest:?} elapsed_ms={:.1} verdict={diagnostic:?}",
                parsed.as_secs_f64() * 1000.
            );
        }
        println!(
            "ticks={count} samples={complete} hits={total_hits} kills={total_kills} proven={checked}"
        );
        println!(
            "scenes steps={scene_steps} by_simulated_lead_20_17_14_10={actual_steps:?} raw_proposals={active_offers}"
        );
        println!("live Scenes verified decisions={live_steps} independent immediate offers={issued}");
        assert_eq!(live_steps, scene_steps);
        assert!(actual_steps.iter().all(|n| *n > 0));
        assert_eq!(count, 2304);
        assert_eq!(latest, Some(114246));
        assert!(total_hits > 0);
        assert_eq!(total_kills, 1);
        assert!(complete > 0 && checked > 0);
        monitor.audit_publication(&schedule);
        crate::bridge::verify_recorded_handoff(
            timeline,monitor,begin + Duration::from_secs(3 * (ends.len()-3) as u64),
        );
        Ok(())
    }
}
