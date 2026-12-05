use super::{
    API, Message,
    compat::run_compatible,
    send,
    source2::{FrameSink, MatchVisitor},
};
use crate::content::particle_programs::FeedPlans;
use anyhow::{Context as _, Result};
use haste::{broadcast::BroadcastHttp, parser::Parser};
use serde::Deserialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

#[derive(Deserialize)]
struct MatchUrl {
    match_id: Option<u64>,
    broadcast_url: String,
}

async fn match_url(client: &reqwest::Client, match_id: u64) -> Result<String> {
    if let Ok(resp) = client.get(format!("{API}/live/urls")).send().await {
        if let Ok(matches) = resp.json::<Vec<MatchUrl>>().await {
            if let Some(entry) = matches
                .into_iter()
                .find(|entry| entry.match_id == Some(match_id))
            {
                return Ok(entry.broadcast_url.trim_end_matches('/').to_owned());
            }
        }
    }
    let response: MatchUrl = client
        .get(format!("{API}/{match_id}/live/url"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(response.broadcast_url.trim_end_matches('/').to_owned())
}

pub fn run_live(
    match_id: u64,
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
    plans: FeedPlans,
) -> Result<()> {
    if !send(
        &tx,
        &stop,
        Message::Status(format!("Finding match {match_id}…")),
    ) {
        return Ok(());
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .build()?;
            let url = match_url(&client, match_id)
                .await
                .context("Resolving the broadcast URL")?;
            let mut last_error = None;
            let mut stream = None;
            for attempt in 0..5 {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if attempt != 0 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                match BroadcastHttp::start_streaming(client.clone(), url.clone()).await {
                    Ok(broadcast) => {
                        stream = Some(broadcast);
                        break;
                    }
                    Err(error) => {
                        last_error = Some(error);
                        if attempt == 0
                            && !send(
                                &tx,
                                &stop,
                                Message::Status("Waiting for broadcast relay…".into()),
                            )
                        {
                            return Ok(());
                        }
                    }
                }
            }
            let stream = stream.ok_or_else(|| {
                anyhow::anyhow!("Broadcast relay unavailable: {}", last_error.unwrap())
            })?;
            if !send(
                &tx,
                &stop,
                Message::Status(format!("Match {match_id} · receiving broadcast")),
            ) {
                return Ok(());
            }
            let visitor = MatchVisitor::new(
                FrameSink::Channel {
                    tx: tx.clone(),
                    stop: stop.clone(),
                },
                plans,
            );
            let mut parser = Parser::from_stream_with_visitor(stream, visitor)?;
            while !stop.load(Ordering::Relaxed) {
                let packet = parser.demo_stream_mut().next_packet().await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match packet {
                    Some(Ok(_)) => {
                        if let Err(error) = parser.run_to_end() {
                            if stop.load(Ordering::Relaxed)
                                || error.to_string() == "Live input stopped"
                            {
                                break;
                            }
                            if !send(
                                &tx,
                                &stop,
                                Message::Status("Reading player state through Deadlock API".into()),
                            ) {
                                break;
                            }
                            drop(parser);
                            return run_compatible(&client, &url, tx, stop).await;
                        }
                    }
                    Some(Err(error)) => return Err(error).context("Reading broadcast fragment"),
                    None => break,
                }
            }
            Ok(())
        })
}
