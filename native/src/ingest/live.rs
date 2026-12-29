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

            const MAX_INITIAL_ATTEMPTS: u32 = 5;
            const MAX_RESYNC_TRANSIENT_ATTEMPTS: u32 = 12;
            const MAX_RESYNC_404_ATTEMPTS: u32 = 6;
            const MAX_PAUSE_WAIT: Duration = Duration::from_secs(300);

            let mut received_any = false;
            let mut last_fragment: Option<i32> = None;
            let mut need_newer_fragment = false;
            let mut pause_started: Option<std::time::Instant> = None;
            let mut initial_remaining = MAX_INITIAL_ATTEMPTS;
            let mut resync_errors: u32 = 0;
            let mut resync_404s: u32 = 0;

            'reconnect: loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }

                let Some(start_res) = await_or_stop(
                    BroadcastHttp::start_streaming(client.clone(), relay.url.clone()),
                    &stop,
                )
                .await
                else {
                    return Ok(());
                };

                let stream = match start_res {
                    Ok(broadcast) => {
                        resync_errors = 0;
                        resync_404s = 0;
                        let synced_frag = broadcast.sync_response().fragment;
                        if need_newer_fragment
                            && last_fragment.is_some_and(|prev| synced_frag <= prev)
                        {
                            let started = *pause_started.get_or_insert_with(std::time::Instant::now);
                            if started.elapsed() >= MAX_PAUSE_WAIT {
                                return Ok(());
                            }
                            if !send(
                                &tx,
                                &stop,
                                Message::Status(format!(
                                    "Match {match_id} · paused / waiting for SourceTV…"
                                )),
                            ) {
                                return Ok(());
                            }
                            if !sleep_or_stop(Duration::from_secs(3), &stop).await {
                                return Ok(());
                            }
                            continue 'reconnect;
                        }
                        pause_started = None;
                        broadcast
                    }
                    Err(error) => {
                        if !received_any {
                            initial_remaining -= 1;
                            if initial_remaining == 0 || !retry_source_tv(&error) {
                                return Err(source_tv_start_error(match_id, error));
                            }
                            if initial_remaining == MAX_INITIAL_ATTEMPTS - 1
                                && !send(
                                    &tx,
                                    &stop,
                                    Message::Status("Waiting for Valve SourceTV…".into()),
                                )
                            {
                                return Ok(());
                            }
                            if !sleep_or_stop(Duration::from_secs(2), &stop).await {
                                return Ok(());
                            }
                            continue 'reconnect;
                        }

                        if matches!(error, StartError::StatusCode(StatusCode::NOT_FOUND)) {
                            resync_404s += 1;
                            if resync_404s >= MAX_RESYNC_404_ATTEMPTS {
                                return Ok(());
                            }
                            if !send(
                                &tx,
                                &stop,
                                Message::Status(format!(
                                    "Match {match_id} · reconnecting to SourceTV…"
                                )),
                            ) {
                                return Ok(());
                            }
                            if !sleep_or_stop(Duration::from_secs(3), &stop).await {
                                return Ok(());
                            }
                            continue 'reconnect;
                        }

                        resync_errors += 1;
                        if resync_errors >= MAX_RESYNC_TRANSIENT_ATTEMPTS
                            || !retry_source_tv(&error)
                        {
                            return Err(error)
                                .context("SourceTV broadcast interrupted. Press Enter to retry.");
                        }
                        if !send(
                            &tx,
                            &stop,
                            Message::Status(format!(
                                "Match {match_id} · reconnecting to SourceTV…"
                            )),
                        ) {
                            return Ok(());
                        }
                        let backoff = Duration::from_secs((resync_errors + 1).min(5) as u64);
                        if !sleep_or_stop(backoff, &stop).await {
                            return Ok(());
                        }
                        continue 'reconnect;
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
                    tx: tx.clone(),
                    stop: stop.clone(),
                    tap: clip.clone().map(|c| Box::new(crate::dlns::live::Tap::new(c))),
                }));
                let mut parser = match_parser(stream, &visitor)
                    .context("Could not initialize the SourceTV decoder.")?;
                let mut session_packets = 0u64;

                while !stop.load(Ordering::Relaxed) {
                    let Some(packet) =
                        await_or_stop(parser.demo_stream_mut().next_packet(), &stop).await
                    else {
                        return Ok(());
                    };
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    match packet {
                        Some(Ok(_)) => {
                            received_any = true;
                            session_packets += 1;
                            last_fragment = Some(parser.demo_stream_mut().current_fragment());
                            visitor
                                .borrow_mut()
                                .received_fragment(std::time::Instant::now());
                            if let Err(error) = parser.run_to_end() {
                                if stop.load(Ordering::Relaxed) {
                                    return Ok(());
                                }
                                return Err(error)
                                    .context("Could not decode the live SourceTV broadcast.");
                            }
                        }
                        Some(Err(error)) => {
                            let _ = visitor.borrow_mut().seal_pending(parser.context());
                            if retry_source_tv(&error) {
                                need_newer_fragment = false;
                                if !send(
                                    &tx,
                                    &stop,
                                    Message::Status(format!(
                                        "Match {match_id} · reconnecting to SourceTV…"
                                    )),
                                ) {
                                    return Ok(());
                                }
                                if !sleep_or_stop(Duration::from_secs(2), &stop).await {
                                    return Ok(());
                                }
                                continue 'reconnect;
                            }
                            return Err(error)
                                .context("SourceTV broadcast interrupted. Press Enter to retry.");
                        }
                        None => {
                            let _ = visitor.borrow_mut().seal_pending(parser.context());
                            if !received_any {
                                return Ok(());
                            }
                            // 5 consecutive 404s on delta can be a tournament pause (>15s) or match end.
                            // Re-query /sync before giving up so pauses don't blank the 12-camera grid.
                            need_newer_fragment = session_packets > 0;
                            pause_started = Some(std::time::Instant::now());
                            if !send(
                                &tx,
                                &stop,
                                Message::Status(format!(
                                    "Match {match_id} · paused / reconnecting…"
                                )),
                            ) {
                                return Ok(());
                            }
                            if !sleep_or_stop(Duration::from_secs(2), &stop).await {
                                return Ok(());
                            }
                            continue 'reconnect;
                        }
                    }
                }
                return Ok(());
            }
        })
}

async fn sleep_or_stop(duration: Duration, stop: &AtomicBool) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    while tokio::time::Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let step = (deadline - tokio::time::Instant::now()).min(Duration::from_millis(100));
        tokio::time::sleep(step).await;
    }
    !stop.load(Ordering::Relaxed)
}

async fn await_or_stop<F: std::future::Future>(fut: F, stop: &AtomicBool) -> Option<F::Output> {
    let mut fut = std::pin::pin!(fut);
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Ok(output) = tokio::time::timeout(Duration::from_millis(100), &mut fut).await {
            return Some(output);
        }
    }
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
