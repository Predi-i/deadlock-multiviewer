use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use haste::bitreader::BitReader;
use haste::broadcast::BroadcastHttp;
use haste::entities::{DeltaHeader, Entity, fkey_from_path};
use haste::fieldvalue::FieldValue;
use haste::fxhash;
use haste::parser::{Context, Parser, Visitor};
use haste::valveprotos::common::{CMsgQAngle, CMsgVector};
use prost::Message as _;
use serde::Deserialize;

const API: &str = "https://api.deadlock-api.com/v1/matches";
const CONTROLLER: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");
const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");
const SLOT: u64 = fkey_from_path(&["m_unLobbyPlayerSlot"]);
const NAME: u64 = fkey_from_path(&["m_iszPlayerName"]);
const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
const HANDLE: u64 = fkey_from_path(&["m_hHeroPawn"]);
const GLOBAL_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealth"]);
const GLOBAL_MAX_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealthMax"]);
const HP: u64 = fkey_from_path(&["m_iHealth"]);
const MAX_HP: u64 = fkey_from_path(&["m_iMaxHealth"]);
const CAMERA_ANGLES: u64 = fkey_from_path(&["m_angClientCamera"]);
const EYE_ANGLES: u64 = fkey_from_path(&["m_angEyeAngles"]);
const CELLS: [u64; 3] = [
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellX",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellY",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_cellZ",
    ]),
];
const OFFSETS: [u64; 3] = [
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecX",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecY",
    ]),
    fkey_from_path(&[
        "CBodyComponent",
        "m_skeletonInstance",
        "m_vecOrigin",
        "m_vecZ",
    ]),
];
const FIRE_BULLETS: u32 = 450;
const IMPORTANT_ABILITY_USED: u32 = 365;
const SAMPLE_INTERVAL: i32 = 4;

#[derive(Clone, Debug)]
pub struct Player {
    pub slot: u8,
    pub hero: u32,
    pub team: u8,
    pub name: String,
    pub position: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub hp: i32,
    pub max_hp: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    Shot,
    Ability,
}

#[derive(Clone, Copy, Debug)]
pub struct Effect {
    pub kind: EffectKind,
    pub position: [f32; 3],
    pub angles: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub tick: i32,
    pub players: Vec<Player>,
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Status(String),
    Frame(Frame),
}

// Keep the subset needed by the preview from Valve's CMsgFireBullets.
#[derive(prost::Message)]
struct FireBullets {
    #[prost(message, optional, tag = "1")]
    origin: Option<CMsgVector>,
    #[prost(message, optional, tag = "2")]
    angles: Option<CMsgQAngle>,
    #[prost(bool, optional, tag = "10")]
    fired_from_gun: Option<bool>,
    #[prost(bool, tag = "25")]
    ability_as_bullet: bool,
}

#[derive(prost::Message)]
struct ImportantAbilityUsed {
    #[prost(uint32, optional, tag = "1")]
    player: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    caster: Option<u32>,
}

struct LiveVisitor {
    tx: SyncSender<Message>,
    stop: Arc<AtomicBool>,
    controllers: BTreeSet<i32>,
    effects: Vec<Effect>,
    last_tick: Option<i32>,
}

impl Visitor for LiveVisitor {
    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE && entity.serializer_name_heq(CONTROLLER) {
            if delta == DeltaHeader::DELETE {
                self.controllers.remove(&entity.index());
            } else {
                self.controllers.insert(entity.index());
            }
        }
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        let effect = match kind {
            FIRE_BULLETS => shot_effect(data),
            IMPORTANT_ABILITY_USED => ability_effect(ctx, data),
            _ => None,
        };
        if let Some(effect) = effect {
            self.effects.push(effect);
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if tick <= 0
            || self
                .last_tick
                .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return Ok(());
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        if self.stop.load(Ordering::Relaxed) {
            bail!("Live input stopped");
        }

        let mut players = Vec::with_capacity(12);
        for &index in &self.controllers {
            let Some(controller) = entities.get(&index) else {
                continue;
            };
            if !controller.serializer_name_heq(CONTROLLER) {
                continue;
            }
            let Some(pawn) = unsigned(controller, HANDLE)
                .and_then(entity_index)
                .and_then(|index| entities.get(&index))
                .filter(|entity| entity.serializer_name_heq(PAWN))
            else {
                continue;
            };
            if let Some(player) = player_state(controller, pawn) {
                players.push(player);
            }
        }
        if !players.is_empty() {
            players.sort_unstable_by_key(|player| player.slot);
            self.last_tick = Some(tick);
            let frame = Frame {
                tick,
                players,
                effects: std::mem::take(&mut self.effects),
            };
            if !send(&self.tx, &self.stop, Message::Frame(frame)) {
                bail!("Live input stopped");
            }
        } else {
            self.effects.clear();
        }
        Ok(())
    }
}

fn unsigned(entity: &Entity, key: u64) -> Option<u32> {
    entity
        .get_value::<u32>(&key)
        .or_else(|| u32::try_from(entity.get_value::<i32>(&key)?).ok())
}

fn signed(entity: &Entity, key: u64) -> Option<i32> {
    entity
        .get_value::<i32>(&key)
        .or_else(|| i32::try_from(entity.get_value::<u32>(&key)?).ok())
}

fn lobby_slot(entity: &Entity) -> Option<u32> {
    unsigned(entity, SLOT).or_else(|| {
        let (_, value) = entity.iter().find(|entry| *entry.0 == SLOT)?;
        let bytes = match value {
            FieldValue::BinaryBlock(bytes) | FieldValue::String(bytes) => bytes,
            _ => return None,
        };
        Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    })
}

fn entity_index(handle: u32) -> Option<i32> {
    (handle != 0x00ff_ffff && handle != u32::MAX).then_some((handle & 0x3fff) as i32)
}

fn pawn_position(pawn: &Entity) -> Option<[f32; 3]> {
    let mut position = [0.0; 3];
    for (axis, coordinate) in position.iter_mut().enumerate() {
        let cell = pawn.get_value::<u16>(&CELLS[axis])?;
        let offset = pawn.get_value::<f32>(&OFFSETS[axis])?;
        // Confirmed by comparing pawn origins with FireBullets origins in match 147950421.
        *coordinate = f32::from(cell) * 512.0 + offset - 32768.0;
    }
    position
        .iter()
        .all(|value| value.is_finite())
        .then_some(position)
}

fn pawn_angles(pawn: &Entity) -> [f32; 2] {
    let [pitch, yaw, _] = pawn
        .get_value::<[f32; 3]>(&CAMERA_ANGLES)
        .or_else(|| pawn.get_value::<[f32; 3]>(&EYE_ANGLES))
        .filter(|values| values[0].is_finite() && values[1].is_finite())
        .unwrap_or_default();
    [pitch, yaw]
}

fn player_state(controller: &Entity, pawn: &Entity) -> Option<Player> {
    let team = u8::try_from(unsigned(controller, TEAM)?).ok()?;
    let hero = unsigned(controller, HERO)?;
    if !matches!(team, 2 | 3) || hero == 0 {
        return None;
    }
    let slot = lobby_slot(controller).filter(|slot| (1..=12).contains(slot))? as u8;
    let position = pawn_position(pawn)?;
    let [pitch, yaw] = pawn_angles(pawn);
    let name = controller
        .get_value::<Box<[u8]>>(&NAME)
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .trim_end_matches('\0')
                .to_owned()
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Player {slot}"));
    let hp = signed(controller, GLOBAL_HP)
        .or_else(|| signed(pawn, HP))
        .unwrap_or(0);
    let max_hp = signed(controller, GLOBAL_MAX_HP)
        .or_else(|| signed(pawn, MAX_HP))
        .unwrap_or(100);
    Some(Player {
        slot,
        hero,
        team,
        name,
        position,
        pitch,
        yaw,
        hp,
        max_hp,
    })
}

fn shot_effect(data: &[u8]) -> Option<Effect> {
    let shot = FireBullets::decode(data).ok()?;
    let origin = shot.origin?;
    let angles = shot.angles?;
    let position = [origin.x(), origin.y(), origin.z()];
    let angles = [angles.x(), angles.y()];
    if !position.into_iter().chain(angles).all(f32::is_finite) {
        return None;
    }
    let kind = if shot.ability_as_bullet || shot.fired_from_gun == Some(false) {
        EffectKind::Ability
    } else {
        EffectKind::Shot
    };
    Some(Effect {
        kind,
        position,
        angles,
    })
}

fn ability_effect(ctx: &Context, data: &[u8]) -> Option<Effect> {
    let ability = ImportantAbilityUsed::decode(data).ok()?;
    let entities = ctx.entities()?;
    for handle in [ability.caster, ability.player].into_iter().flatten() {
        if let Some(pawn) = entity_index(handle).and_then(|index| entities.get(&index)) {
            if let Some(position) = pawn_position(pawn) {
                return Some(Effect {
                    kind: EffectKind::Ability,
                    position,
                    angles: pawn_angles(pawn),
                });
            }
        }
    }
    None
}

fn send(tx: &SyncSender<Message>, stop: &AtomicBool, mut message: Message) -> bool {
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

pub fn run_live(match_id: u64, tx: SyncSender<Message>, stop: Arc<AtomicBool>) -> Result<()> {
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
            let visitor = LiveVisitor {
                tx: tx.clone(),
                stop: stop.clone(),
                controllers: BTreeSet::new(),
                effects: Vec::new(),
                last_tick: None,
            };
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

#[derive(Deserialize)]
struct ControllerRow {
    tick: i32,
    entity_index: i32,
    delta_type: String,
    pawn: Option<u32>,
    hero: Option<u32>,
    slot: Option<serde_json::Value>,
    team: Option<u8>,
    name: Option<String>,
    max_hp: Option<i32>,
}

impl ControllerRow {
    fn slot(&self) -> Option<u8> {
        let value = self.slot.as_ref();
        let as_number = value
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok());
        let as_hex = value
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                value
                    .get(2..)
                    .is_some_and(|tail| tail.bytes().all(|byte| byte == b'0'))
            })
            .and_then(|value| value.get(..2))
            .and_then(|head| u8::from_str_radix(head, 16).ok());
        as_number.or(as_hex).filter(|slot| (1..=12).contains(slot))
    }

    fn merge(&mut self, update: Self) {
        self.pawn = update.pawn.or(self.pawn);
        self.hero = update.hero.or(self.hero);
        self.slot = update.slot.or(self.slot.take());
        self.team = update.team.or(self.team);
        self.name = update.name.or(self.name.take());
        self.max_hp = update.max_hp.or(self.max_hp);
    }
}

#[derive(Deserialize)]
struct PawnRow {
    tick: i32,
    entity_index: i32,
    delta_type: String,
    cx: Option<u16>,
    cy: Option<u16>,
    cz: Option<u16>,
    ox: Option<f32>,
    oy: Option<f32>,
    oz: Option<f32>,
    pitch: Option<f32>,
    yaw: Option<f32>,
    camera_pitch: Option<f32>,
    camera_yaw: Option<f32>,
    hp: Option<i32>,
    max_hp: Option<i32>,
}

#[derive(Default)]
struct PawnSnapshot {
    cells: [Option<u16>; 3],
    offsets: [Option<f32>; 3],
    angles: [Option<f32>; 2],
    hp: i32,
    max_hp: i32,
}

impl PawnSnapshot {
    fn update(&mut self, row: PawnRow) {
        for (old, value) in self.cells.iter_mut().zip([row.cx, row.cy, row.cz]) {
            *old = value.or(*old);
        }
        for (old, value) in self.offsets.iter_mut().zip([row.ox, row.oy, row.oz]) {
            *old = value.or(*old);
        }
        self.angles = [
            row.camera_pitch.or(row.pitch).or(self.angles[0]),
            row.camera_yaw.or(row.yaw).or(self.angles[1]),
        ];
        self.hp = row.hp.unwrap_or(self.hp);
        self.max_hp = row.max_hp.unwrap_or(self.max_hp);
    }

    fn position(&self) -> Option<[f32; 3]> {
        let mut position = [0.0; 3];
        for (axis, coordinate) in position.iter_mut().enumerate() {
            *coordinate = f32::from(self.cells[axis]?) * 512.0 + self.offsets[axis]? - 32768.0;
        }
        position
            .iter()
            .all(|value| value.is_finite())
            .then_some(position)
    }

    fn angles(&self) -> [f32; 2] {
        self.angles.map(|angle| angle.unwrap_or_default())
    }
}

enum CompatEffect {
    Point(Effect),
    Player(i32),
}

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
                FIRE_BULLETS => shot_effect(&packet_buf).map(CompatEffect::Point),
                IMPORTANT_ABILITY_USED => ImportantAbilityUsed::decode(packet_buf.as_slice())
                    .ok()
                    .and_then(|ability| {
                        ability
                            .caster
                            .and_then(entity_index)
                            .or_else(|| ability.player.and_then(entity_index))
                    })
                    .map(CompatEffect::Player),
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

#[derive(Default)]
struct CompatState {
    controllers: HashMap<i32, ControllerRow>,
    pawns: HashMap<i32, PawnSnapshot>,
    effects: BTreeMap<i32, Vec<CompatEffect>>,
    last_frame: Option<i32>,
}

impl CompatState {
    fn apply_controller(&mut self, row: ControllerRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.controllers.remove(&row.entity_index);
        } else if let Some(previous) = self.controllers.get_mut(&row.entity_index) {
            previous.merge(row);
        } else {
            self.controllers.insert(row.entity_index, row);
        }
    }

    fn apply_pawn(&mut self, row: PawnRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.pawns.remove(&row.entity_index);
        } else {
            self.pawns.entry(row.entity_index).or_default().update(row);
        }
    }

    fn frame(&mut self, tick: i32) -> Option<Frame> {
        if self
            .last_frame
            .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return None;
        }
        let mut players: Vec<_> = self
            .controllers
            .values()
            .filter_map(|controller| {
                let hero = controller.hero.filter(|&hero| hero != 0)?;
                let team = controller.team.filter(|team| matches!(team, 2 | 3))?;
                let slot = controller.slot()?;
                let pawn = self.pawns.get(&entity_index(controller.pawn?)?)?;
                let [pitch, yaw] = pawn.angles();
                Some(Player {
                    slot,
                    hero,
                    team,
                    name: controller
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Player {slot}")),
                    position: pawn.position()?,
                    pitch,
                    yaw,
                    hp: pawn.hp,
                    max_hp: controller.max_hp.unwrap_or(pawn.max_hp).max(pawn.hp),
                })
            })
            .collect();
        if players.is_empty() {
            return None;
        }
        players.sort_unstable_by_key(|player| player.slot);
        self.last_frame = Some(tick);
        let mut effects = Vec::new();
        while self
            .effects
            .first_key_value()
            .is_some_and(|(&event_tick, _)| event_tick <= tick)
        {
            let (event_tick, entries) = self.effects.pop_first().unwrap();
            if event_tick < tick - 128 {
                continue;
            }
            effects.extend(entries.into_iter().filter_map(|entry| match entry {
                CompatEffect::Point(effect) => Some(effect),
                CompatEffect::Player(index) => {
                    let pawn = self.pawns.get(&index)?;
                    Some(Effect {
                        kind: EffectKind::Ability,
                        position: pawn.position()?,
                        angles: pawn.angles(),
                    })
                }
            }));
        }
        Some(Frame {
            tick,
            players,
            effects,
        })
    }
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

async fn run_compatible(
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedPlayer {
    slot: u8,
    hero_id: u32,
    hero: Option<String>,
    pawn: i32,
    team: u8,
    position: [f32; 3],
    eye_angles: [f32; 3],
    camera_angles: [f32; 3],
    hp: i32,
    max_hp: i32,
}

#[derive(Deserialize)]
struct CapturedFrame {
    tick: i32,
    players: Vec<CapturedPlayer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedShot {
    tick: i32,
    shoot_from: [f32; 3],
    angles: [f32; 3],
    #[serde(default = "yes")]
    from_gun: bool,
    #[serde(default)]
    ability_as_bullet: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedCombat {
    tick: i32,
    #[serde(rename = "type")]
    kind: String,
    caster_handle: Option<u32>,
    player_handle: Option<u32>,
}

fn json_lines<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let reader =
        BufReader::new(File::open(path).with_context(|| format!("Opening {}", path.display()))?);
    let mut records = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line?;
        if !line.trim().is_empty() {
            records.push(
                serde_json::from_str(&line)
                    .with_context(|| format!("{}:{}", path.display(), index + 1))?,
            );
        }
    }
    Ok(records)
}

pub fn replay_frames(path: &Path) -> Result<Vec<Frame>> {
    let path = if path.is_dir() {
        path.join("player-poses.ndjson")
    } else {
        path.to_owned()
    };
    let dir = path
        .parent()
        .context("Capture path has no parent directory")?;
    let mut captured: Vec<CapturedFrame> = json_lines(&path)?;
    if captured.is_empty() {
        bail!("The capture contains no player frames");
    }
    captured.sort_unstable_by_key(|frame| frame.tick);
    let shot_path = dir.join("shots.ndjson");
    let combat_path = dir.join("combat.ndjson");
    let mut shots: Vec<CapturedShot> = if shot_path.is_file() {
        json_lines(&shot_path)?
    } else {
        Vec::new()
    };
    let combat: Vec<CapturedCombat> = if combat_path.is_file() {
        json_lines(&combat_path)?
    } else {
        Vec::new()
    };
    shots.sort_unstable_by_key(|shot| shot.tick);
    let mut abilities: Vec<_> = combat
        .into_iter()
        .filter(|row| row.kind == "importantAbility")
        .collect();
    abilities.sort_unstable_by_key(|ability| ability.tick);
    let first = captured[0].tick;
    let mut shot_iter = shots
        .into_iter()
        .skip_while(|shot| shot.tick < first)
        .peekable();
    let mut ability_iter = abilities
        .into_iter()
        .skip_while(|ability| ability.tick < first)
        .peekable();
    let mut replay = Vec::with_capacity(captured.len());
    for frame in captured {
        let pawns: HashMap<_, _> = frame
            .players
            .iter()
            .map(|player| (player.pawn, player))
            .collect();
        let mut effects = Vec::new();
        while shot_iter.peek().is_some_and(|shot| shot.tick <= frame.tick) {
            let shot = shot_iter.next().unwrap();
            effects.push(Effect {
                kind: if shot.ability_as_bullet || !shot.from_gun {
                    EffectKind::Ability
                } else {
                    EffectKind::Shot
                },
                position: shot.shoot_from,
                angles: [shot.angles[0], shot.angles[1]],
            });
        }
        while ability_iter
            .peek()
            .is_some_and(|ability| ability.tick <= frame.tick)
        {
            let row = ability_iter.next().unwrap();
            let player = [row.caster_handle, row.player_handle]
                .into_iter()
                .flatten()
                .filter_map(entity_index)
                .find_map(|index| pawns.get(&index));
            if let Some(player) = player {
                effects.push(Effect {
                    kind: EffectKind::Ability,
                    position: player.position,
                    angles: [player.eye_angles[0], player.eye_angles[1]],
                });
            }
        }
        let mut players: Vec<_> = frame
            .players
            .into_iter()
            .map(|player| Player {
                slot: player.slot,
                hero: player.hero_id,
                team: player.team,
                name: player
                    .hero
                    .unwrap_or_else(|| format!("Player {}", player.slot)),
                position: player.position,
                pitch: player.camera_angles[0],
                yaw: player.camera_angles[1],
                hp: player.hp,
                max_hp: player.max_hp,
            })
            .collect();
        players.sort_unstable_by_key(|player| player.slot);
        replay.push(Frame {
            tick: frame.tick,
            players,
            effects,
        });
    }
    Ok(replay)
}
