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
                                Message::Status("Waiting for Valve SourceTVвЂ¦".into()),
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
                Message::Status(format!("Match {match_id} В· receiving SourceTV")),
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
