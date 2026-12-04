mod state;

use self::state::{CompatEffect, CompatState, ControllerRow, PawnRow};
use super::{
    API, Message, send,
    source2::{
        entities::entity_index,
        events::{FIRE_BULLETS, IMPORTANT_ABILITY_USED, ImportantAbilityUsed, shot_effect},
    },
};
use anyhow::{Context as _, Result, bail};
use haste::bitreader::BitReader;
use prost::Message as _;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::{Duration, Instant},
};

const CONTROLLER_QUERY: &str = r#"
    SELECT tick, entity_index, delta_type, "m_hHeroPawn" AS pawn,
        "m_PlayerDataGlobal__m_nHeroID" AS hero, "m_unLobbyPlayerSlot" AS slot,
        "m_iTeamNum" AS team, "m_iszPlayerName" AS name,
        "m_PlayerDataGlobal__m_iHealthMax" AS max_hp
    FROM CCitadelPlayerController
"#;

const PAWN_QUERY: &str = r#"
    SELECT tick, entity_index, delta_type,
        "CBodyComponent__m_cellX" AS cx, "CBodyComponent__m_cellY" AS cy, "CBodyComponent__m_cellZ" AS cz,
        "CBodyComponent__m_vecX" AS ox, "CBodyComponent__m_vecY" AS oy, "CBodyComponent__m_vecZ" AS oz,
        "m_angEyeAngles__x" AS pitch, "m_angEyeAngles__y" AS yaw,
        "m_angClientCamera__x" AS camera_pitch, "m_angClientCamera__y" AS camera_yaw,
        "m_iHealth" AS hp, "m_iMaxHealth" AS max_hp
    FROM CCitadelPlayerPawn
"#;

enum CompatUpdate {
    Controllers(Vec<ControllerRow>),
    Pawns(Vec<PawnRow>),
    Effects(Vec<(i32, CompatEffect)>),
    Ended(&'static str, Result<()>),
}

async fn stream_compat<T: serde::de::DeserializeOwned>(
    client: reqwest::Client,
    url: String,
    query: &'static str,
    tx: tokio::sync::mpsc::Sender<CompatUpdate>,
    make_batch: impl Fn(Vec<T>) -> CompatUpdate,
) -> Result<()> {
    let mut response = client
        .get(format!("{API}/demo/live/query"))
        .query(&[("broadcast_url", url.as_str()), ("query", query)])
        .timeout(Duration::from_secs(60 * 60))
        .header("Accept", "text/event-stream")
        .send()
        .await?
        .error_for_status()?;
    let mut pending = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        pending.extend_from_slice(&bytes);
        let Some(end) = pending.iter().rposition(|&byte| byte == b'\n') else {
            continue;
        };
        let mut batch = Vec::new();
        for line in pending[..end].split(|&byte| byte == b'\n') {
            let Some(data) = line.strip_prefix(b"data:") else {
                continue;
            };
            if let Ok(row) = serde_json::from_slice::<T>(data) {
                batch.push(row);
            } else if let Ok(detail) = serde_json::from_slice::<serde_json::Value>(data) {
                if let Some(error) = detail.get("error").and_then(serde_json::Value::as_str) {
                    bail!("{error}");
                }
            }
        }
        pending.drain(..=end);
        if !batch.is_empty() && tx.send(make_batch(batch)).await.is_err() {
            break;
        }
    }
    Ok(())
}

fn raw_effects(mut fragment: &[u8]) -> Result<Vec<(i32, CompatEffect)>> {
    let mut effects = Vec::new();
    let mut packet_buf = Vec::new();
    while !fragment.is_empty() {
        let header = fragment.get(..10).context("Truncated broadcast command")?;
        let tick = i32::from_le_bytes(header[1..5].try_into()?);
        let size = u32::from_le_bytes(header[6..10].try_into()?) as usize;
        fragment = &fragment[10..];
        let packet = fragment.get(..size).context("Truncated broadcast packet")?;
        fragment = &fragment[size..];
        if !matches!(header[0], 7 | 8) {
            continue;
        }
        let mut bits = BitReader::new(packet);
        while bits.num_bits_left() > 8 {
            let kind = bits.read_ubitvar();
            let length = bits.read_uvarint32() as usize;
            if length > bits.num_bits_left() / 8 {
                break;
            }
            packet_buf.resize(length, 0);
            bits.read_bytes(&mut packet_buf);
            let effect = match kind {
                FIRE_BULLETS => {
                    shot_effect(tick, &packet_buf, &HashMap::new()).map(CompatEffect::Point)
                }
                IMPORTANT_ABILITY_USED => ImportantAbilityUsed::decode(packet_buf.as_slice())
                    .ok()
                    .and_then(|ability| {
                        ability
                            .caster
                            .and_then(entity_index)
                            .or_else(|| ability.player.and_then(entity_index))
                            .map(|idx| (idx, ability.ability_name))
                    })
                    .map(|(idx, name)| CompatEffect::Player(idx, name)),
                _ => None,
            };
            if let Some(effect) = effect {
                effects.push((tick, effect));
            }
        }
        bits.is_overflowed()?;
    }
    Ok(effects)
}

async fn stream_effects(
    client: reqwest::Client,
    url: String,
    tx: tokio::sync::mpsc::Sender<CompatUpdate>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    #[derive(Deserialize)]
    struct RelaySync {
        fragment: i32,
    }
    let sync: RelaySync = client
        .get(format!("{url}/sync"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut fragment = sync.fragment;
    let mut missing_since = None;
    while !stop.load(Ordering::Relaxed) {
        let response = client.get(format!("{url}/{fragment}/delta")).send().await?;
        if matches!(response.status().as_u16(), 404 | 405) {
            if missing_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
            continue;
        }
        missing_since = None;
        let effects = raw_effects(&response.error_for_status()?.bytes().await?)?;
        if !effects.is_empty() && tx.send(CompatUpdate::Effects(effects)).await.is_err() {
            break;
        }
        fragment += 1;
    }
    Ok(())
}

fn spawn_state_stream<T: serde::de::DeserializeOwned + Send + 'static>(
    label: &'static str,
    client: &reqwest::Client,
    url: &str,
    query: &'static str,
    tx: &tokio::sync::mpsc::Sender<CompatUpdate>,
    assemble: fn(Vec<T>) -> CompatUpdate,
) -> tokio::task::JoinHandle<()> {
    let client = client.clone();
    let url = url.to_owned();
    let tx = tx.clone();
    tokio::spawn(async move {
        let result = stream_compat(client, url, query, tx.clone(), assemble).await;
        let _ = tx.send(CompatUpdate::Ended(label, result)).await;
    })
}

pub(super) async fn run_compatible(
    client: &reqwest::Client,
    url: &str,
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let (channel, mut rx) = tokio::sync::mpsc::channel(24);
    let controllers = spawn_state_stream(
        "controllers",
        client,
        url,
        CONTROLLER_QUERY,
        &channel,
        CompatUpdate::Controllers,
    );
    let pawns = spawn_state_stream(
        "pawns",
        client,
        url,
        PAWN_QUERY,
        &channel,
        CompatUpdate::Pawns,
    );
    let fx_client = client.clone();
    let fx_url = url.to_owned();
    let fx_stop = stop.clone();
    let effects = tokio::spawn(async move {
        let result = stream_effects(fx_client, fx_url, channel.clone(), fx_stop).await;
        let _ = channel.send(CompatUpdate::Ended("effects", result)).await;
    });

    let mut state = CompatState::default();
    let mut last_frame_at = Instant::now();
    let mut result = Ok(());
    let mut controller_queue = BTreeMap::<i32, Vec<ControllerRow>>::new();
    let mut pawn_queue = BTreeMap::<i32, Vec<PawnRow>>::new();
    let mut controller_head = None::<i32>;
    let mut pawn_head = None::<i32>;
    let mut consumed = None::<i32>;
    'receive: while !stop.load(Ordering::Relaxed) {
        let update = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await;
        match update {
            Ok(Some(CompatUpdate::Controllers(rows))) => {
                for row in rows {
                    controller_head =
                        Some(controller_head.map_or(row.tick, |head| head.max(row.tick)));
                    if consumed.is_none_or(|tick| row.tick > tick) {
                        controller_queue.entry(row.tick).or_default().push(row);
                    }
                }
            }
            Ok(Some(CompatUpdate::Pawns(rows))) => {
                for row in rows {
                    pawn_head = Some(pawn_head.map_or(row.tick, |head| head.max(row.tick)));
                    if consumed.is_none_or(|tick| row.tick > tick) {
                        pawn_queue.entry(row.tick).or_default().push(row);
                    }
                }
            }
            Ok(Some(CompatUpdate::Effects(rows))) => {
                for (tick, effect) in rows {
                    state.effects.entry(tick).or_default().push(effect);
                }
            }
            Ok(Some(CompatUpdate::Ended("effects", Err(error)))) => {
                if !send(
                    &tx,
                    &stop,
                    Message::Status(format!("Effects unavailable · {error}")),
                ) {
                    break;
                }
            }
            Ok(Some(CompatUpdate::Ended("effects", Ok(())))) => {}
            Ok(Some(CompatUpdate::Ended(source, status))) => {
                result = status.with_context(|| format!("Reading live {source}"));
                break;
            }
            Ok(None) => break,
            Err(_) => {}
        }
        if let Some((ctrl, pawn)) = controller_head.zip(pawn_head) {
            // Both feeds must pass a tick before it can be joined. This keeps changes in
            // hero-pawn handles from leaking backward from a faster controller query.
            let complete_before = ctrl.min(pawn);
            while pawn_queue
                .first_key_value()
                .is_some_and(|(&tick, _)| tick < complete_before)
            {
                let (tick, rows) = pawn_queue.pop_first().expect("checked non-empty queue");
                while controller_queue
                    .first_key_value()
                    .is_some_and(|(&tick, _)| tick <= rows[0].tick)
                {
                    let (_, updates) = controller_queue
                        .pop_first()
                        .expect("checked non-empty queue");
                    for row in updates {
                        state.apply_controller(row);
                    }
                }
                for row in rows {
                    state.apply_pawn(row);
                }
                consumed = Some(tick);
                if let Some(frame) = state.frame(tick) {
                    last_frame_at = Instant::now();
                    if !send(&tx, &stop, Message::Frame(frame)) {
                        break 'receive;
                    }
                }
            }
        }
        if controller_queue.len() > 2000 || pawn_queue.len() > 2000 {
            result = Err(anyhow::anyhow!(
                "Live telemetry streams are out of sync. Reconnect to restore the roster."
            ));
            break;
        }
        if last_frame_at.elapsed() > Duration::from_secs(35) {
            result = Err(anyhow::anyhow!(
                "No live player state received for 35 seconds"
            ));
            break;
        }
    }
    controllers.abort();
    pawns.abort();
    effects.abort();
    result
}
