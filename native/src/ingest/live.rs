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
#[path = "live_rehearsal.rs"]
mod live_rehearsal;

#[cfg(test)]
pub(super) mod replayed_relay {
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

    // Only the opt-in recorded CPU assay arms this thread's seal timer. The
    // real parser, bounded sender and ECS consumer remain the production code.
    pub(in crate::ingest) mod timing {
        use super::*;
        use anyhow::Context as _;
        use bevy::prelude::{App, Time, Update};
        use crate::{director::Director, scene::map::MidtownReady};
        use std::sync::mpsc::Receiver;

        pub(super) const ENDS: [usize; 14] = [
            393274, 769092, 1294916, 1813898, 2266884, 2694171, 3129767, 3558772, 3990306,
            4454259, 4986699, 5432939, 5898832, 6389803,
        ];

        thread_local! {
            static SEALS: RefCell<Option<Vec<(i32, Instant, Instant, Instant)>>> = const { RefCell::new(None) };
        }

        pub(in crate::ingest) struct Publication(i32, Instant, Instant);

        pub(in crate::ingest) fn mark() -> Option<Instant> {
            SEALS.with(|q| q.borrow().is_some()).then(Instant::now)
        }

        pub(in crate::ingest) fn seal(tick: i32, begin: Option<Instant>) -> Option<Publication> {
            begin.map(|start| Publication(tick, start, Instant::now()))
        }

        impl Drop for Publication {
            fn drop(&mut self) {
                let sent = Instant::now();
                SEALS.with(|q| {
                    if let Some(rows) = q.borrow_mut().as_mut() {
                        rows.push((self.0, self.1, self.2, sent));
                    }
                });
            }
        }

        fn stats(tag: &str, values: &mut [u128]) {
            values.sort_unstable();
            let n = values.len();
            assert!(n > 0);
            let above = values.iter().filter(|&&us| us > 16_667).count();
            println!(
                "feed {tag}: n={n} p50_us={} p95_us={} p99_us={} max_us={} gt16667us={above}",
                values[n / 2], values[n * 95 / 100], values[n * 99 / 100], values[n - 1]
            );
        }

        fn attach(rx: Receiver<Message>) -> App {
            let mut app = App::new();
            Director::attach_recorded_channel(&mut app, rx);
            app.init_resource::<Time>()
                .insert_resource(MidtownReady::ready_for_camera_test())
                .init_resource::<crate::alerts::AlertDirector>()
                .insert_resource(crate::bridge::DeadlockBridge::disconnected_for_test())
                .add_systems(Update, crate::director::read_feed);
            app.update();
            app
        }

        fn step(app: &mut App) -> (Instant, u128) {
            app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f64(1. / 60.));
            let start = Instant::now();
            app.update();
            let done = Instant::now();
            // The benchmark deliberately has no effect renderer.
            app.world_mut().resource_mut::<Director>().timeline.drain_effects().for_each(drop);
            (done, done.duration_since(start).as_micros())
        }

        fn decode(
            clip: &CameraClip, tx: SyncSender<Message>, parts: usize,
            mut drain: impl FnMut(usize, Instant),
        ) -> Result<()> {
            let mut bytes = std::fs::File::open(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin"),
            )?;
            let visitor = RefCell::new(MatchVisitor::new(FrameSink::Channel {
                tx, stop: Arc::new(AtomicBool::new(false)), tap: Some(Box::new(Tap::new(clip.clone()))),
            }));
            let reader = Growing::default();
            let mut parser = match_parser(BroadcastFile::start_reading(reader.clone()), &visitor)?;
            for (index, end) in ENDS.into_iter().take(parts).enumerate() {
                {
                    let mut stream = reader.0.lock().unwrap();
                    let pos = stream.get_ref().len();
                    stream.get_mut().resize(end, 0);
                    bytes.read_exact(&mut stream.get_mut()[pos..])?;
                }
                let arrival = Instant::now();
                visitor.borrow_mut().received_fragment(arrival);
                parser.run_to_end()?;
                if index + 1 == ENDS.len() {
                    visitor.borrow_mut().seal_pending(parser.context())?;
                }
                drain(index, arrival);
            }
            Ok(())
        }

        // Test the production sender's full-queue retry, not a second
        // implementation. The delay is explicitly injected, not observed.
        fn pressure(clip: &CameraClip) -> Result<()> {
            let (tx, rx) = mpsc::sync_channel(512);
            let mut saved = Vec::new();
            decode(clip, tx, 5, |_, _| saved.extend(rx.try_iter()))?;
            assert_eq!(saved.len(), 575);
            let (tx, rx) = mpsc::sync_channel(512);
            let mut app = attach(rx);
            let mut iter = saved.into_iter();
            for msg in iter.by_ref().take(512) {
                assert!(tx.try_send(msg).is_ok());
            }
            let Err(mpsc::TrySendError::Full(first)) = tx.try_send(iter.next().unwrap()) else {
                panic!("expected queue limit");
            };
            let mut drain = Vec::new();
            // A single drain frees enough space for all remaining messages (63 < 512).
            // Do not wait on a worker with a full queue on failure.
            let (entered, go) = mpsc::sync_channel(0);
            let writer = tx.clone();
            let (completed, finished) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            let handle = std::thread::spawn(move || {
                let mut times = Vec::new();
                entered.send(()).unwrap();
                for msg in std::iter::once(first).chain(iter) {
                    let begin = Instant::now();
                    if !crate::ingest::send(&writer, &stop, msg) {
                        return;
                    }
                    times.push(begin.elapsed().as_micros());
                }
                let _ = completed.send(times);
            });
            go.recv_timeout(Duration::from_secs(5)).unwrap();
            std::thread::sleep(Duration::from_millis(12));
            drain.push(step(&mut app).1);
            let result = finished.recv_timeout(Duration::from_secs(5));
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            handle.join().unwrap();
            let mut retry = result.expect("bounded queue failed to drain");
            drain.push(step(&mut app).1);
            let d = app.world().resource::<Director>();
            assert_eq!(d.timeline.live_head_tick(), Some(112517.));
            assert_eq!(retry.len(), 63);
            let accepted = Director::take_recorded_receipts(&mut app);
            assert_eq!(accepted.len(), 575);
            for (i, (tick, _, _)) in accepted.iter().enumerate() {
                assert_eq!(*tick, 111943 + i as i32);
            }
            println!("pressure full=512 injected_ms=12 retry0_us={} update_us={drain:?}", retry[0]);
            stats("pressure_send", &mut retry);
            drop(tx);
            Ok(())
        }

        #[derive(Clone, Copy)]
        enum Trial {
            NoHistory,
            Blocked,
            OutsidePhase,
            Scored,
        }

        // A qualifying viewpoint, not a recommendation to change POV.
        // Live disables the demo Desk; sample the independent monitor/policy.
        fn trial(d: &Director, tick: Option<f64>, at: Instant) -> Trial {
            let Some(tick) = tick else {
                return Trial::NoHistory;
            };
            for slot in 0..crate::SLOT_COUNT {
                let Ok(verified) = d.observations.verify(tick, Some(slot), at) else {
                    continue;
                };
                if let Some(decision) = verified.decide(crate::dlns::Mode::Scenes) {
                    assert!(decision.gain.is_finite());
                    return Trial::Scored;
                }
                return Trial::OutsidePhase;
            }
            Trial::Blocked
        }

        #[test]
        #[ignore = "CPU-only recorded SourceTV publication latency and 512-entry pressure"]
        fn recorded_feed_delivery_costs_match_the_same_ingress_order() -> Result<()> {
            let path = std::env::var_os("DM_MIX_COLLISION").context("DM_MIX_COLLISION")?;
            let mut reader = BufReader::with_capacity(4 * 1024 * 1024, std::fs::File::open(path)?);
            let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(
                &mut reader,
            )?);
            let (tx, rx) = mpsc::sync_channel(512);
            let mut app = attach(rx);
            // Each physical fragment is completely decoded before a single
            // consumer update. This deliberately measures the burst case.
            assert!(SEALS.with(|q| q.replace(Some(Vec::with_capacity(193)))).is_none());
            let mut seal_cost = Vec::new();
            let mut publish = Vec::new();
            let mut seal_to_recv = Vec::new();
            let mut queue = Vec::new();
            let mut consume = Vec::new();
            let mut last_eligible = Vec::new();
            let mut last_eligible_feed = Vec::new();
            let mut actual_seal_to_recv = Vec::new();
            let mut received = std::collections::BTreeMap::new();
            let mut published_to_update = Vec::new();
            let mut seal_to_update = Vec::new();
            let mut solve = Vec::new();
            let mut busy = Vec::new();
            let mut burst_delivery = Vec::new();
            let mut all = Vec::new();
            let mut last = None;
            let mut phases = [[0usize; 16]; 4];
            let mut real_calls = 0;
            let mut no_anchor = 0;
            let mut valid_offsets = 0;
            decode(&clip, tx, ENDS.len(), |index, arrival| {
                let (done, dt) = step(&mut app);
                let stamps = SEALS.with(|q| q.replace(Some(Vec::with_capacity(193)))).unwrap();
                if index < 2 {
                    assert!(stamps.is_empty());
                    return;
                }
                assert!((191..=193).contains(&stamps.len()));
                let drained = Director::take_recorded_receipts(&mut app);
                assert_eq!(drained.len(), stamps.len());
                let d = app.world().resource::<Director>();
                let head = d.timeline.live_head_time();
                // A proof of eligibility is NOT a scoring call or a camera
                // choice. Time it immediately after delivery, outside the
                // exhaustive hypothetical phase sweep below.
                let now = Instant::now();
                let view = head.and_then(|h| d.timeline.live_cue_tick_at(h - 20.));
                let endpoint = view.and_then(|tick| {
                    (0..crate::SLOT_COUNT).find_map(|slot| {
                        let proof = d.observations.verify(tick, Some(slot), now).ok()?;
                        Some((tick + proof.verified_secs() * 64.).round() as i32)
                    })
                });
                let answered = Instant::now();
                if view.is_some() {
                    solve.push(answered.duration_since(now).as_micros());
                }
                real_calls += 1;
                burst_delivery.push(done.duration_since(arrival).as_micros());
                busy.push(dt);
                all.push(dt);
                for (&(tick, begin, start, sent), &(seq, recv, loaded)) in stamps.iter().zip(&drained) {
                    assert_eq!(tick, seq);
                    if let Some(previous) = last {
                        assert_eq!(tick, previous + 1);
                    }
                    last = Some(tick);
                    assert!(arrival <= begin && begin <= start && start <= sent);
                    assert!(sent <= recv && recv <= loaded && loaded <= done);
                    assert!(received.insert(tick, (start, recv, loaded)).is_none());
                    seal_cost.push(start.duration_since(begin).as_micros());
                    seal_to_recv.push(recv.duration_since(start).as_micros());
                    queue.push(recv.duration_since(sent).as_micros());
                    consume.push(loaded.duration_since(recv).as_micros());
                    publish.push(sent.duration_since(start).as_micros());
                    published_to_update.push(done.duration_since(sent).as_micros());
                    seal_to_update.push(done.duration_since(start).as_micros());
                }
                assert_eq!(d.timeline.live_head_tick(), last.map(f64::from));
                if let Some(tick) = endpoint {
                    assert_eq!(tick.rem_euclid(16), 1);
                    let (sealed, delivered, loaded) = received[&tick];
                    actual_seal_to_recv.push(delivered.duration_since(sealed).as_micros());
                    let latency = answered.duration_since(sealed).as_micros();
                    last_eligible.push(latency);
                    last_eligible_feed.push(loaded.duration_since(sealed).as_micros());
                    println!("feed part={index} last_verified={tick} seal_to_proof_us={latency}");
                }
                println!("feed part={index} max_seal_to_update_us={} update_us={dt} ticks={}",
                    done.duration_since(stamps[0].2).as_micros(), stamps.len());
                // Independent hypothetical 4 Hz display offsets under a
                // 20-second spectator delay, not actual delivery measurements.
                for i in 0..192 {
                    let stamp = arrival + Duration::from_micros(i * 15625);
                    let view = head.and_then(|h| d.timeline.live_cue_tick_at(h - 20. + i as f64 / 64.));
                    let Some(tick) = view else {
                        no_anchor += 1;
                        continue;
                    };
                    let phase = (tick.floor() as i32 - 1).rem_euclid(16) as usize;
                    let check = trial(d, view, stamp);
                    if matches!(check, Trial::Scored | Trial::OutsidePhase) {
                        assert_eq!(matches!(check, Trial::Scored), phase < 8);
                        valid_offsets += 1;
                    }
                    phases[check as usize][phase] += 1;
                }
                for _ in 1..180 {
                    all.push(step(&mut app).1);
                }
            })?;
            assert!(SEALS.with(|q| q.replace(None)).unwrap().is_empty());
            assert_eq!(publish.len(), 2304);
            assert_eq!(received.first_key_value().map(|(&tick, _)| tick), Some(111943));
            assert_eq!(last, Some(114246));
            assert_eq!(all.len(), 2160);
            assert_eq!(busy.len(), 12);
            assert_eq!(real_calls, 12);
            assert!(valid_offsets > 0);
            assert!(!last_eligible.is_empty(), "no actual 20 s verification point was fresh");
            assert_eq!(phases.iter().flatten().sum::<usize>() + no_anchor, 2304);
            println!("feed actual bursts={real_calls} eligible={}", last_eligible.len());
            println!("feed simulated no_anchor={no_anchor} NoHistory/Blocked/OutsidePhase/Scored={phases:?}");
            stats("tap_seal", &mut seal_cost);
            stats("send", &mut publish);
            stats("queue_only", &mut queue);
            stats("sealed_to_received", &mut seal_to_recv);
            stats("receive_to_ingested", &mut consume);
            stats("queue_to_update_return", &mut published_to_update);
            stats("seal_to_update_return", &mut seal_to_update);
            stats("burst_update", &mut busy);
            stats("arrival_to_update", &mut burst_delivery);
            stats("all_updates", &mut all);
            stats("actual_monitor_calls", &mut solve);
            stats("latest_verified_seal_to_received", &mut actual_seal_to_recv);
            stats("latest_verified_seal_to_ingested", &mut last_eligible_feed);
            stats("latest_verified_seal_to_proof", &mut last_eligible);
            drop(app);
            pressure(&clip)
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
        let ends = timing::ENDS;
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
