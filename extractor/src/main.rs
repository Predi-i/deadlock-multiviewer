use anyhow::{Context as _, Result};
use haste::demofile::DemoFile;
use haste::entities::{deadlock_coord_from_cell, fkey_from_path, DeltaHeader, Entity};
use haste::fxhash;
use haste::parser::{Context, Parser, Visitor};
use haste::valveprotos::deadlock::{CCitadelUserMessageDamage, CitadelUserMessageIds};
use haste::valveprotos::prost::Message;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter};

mod animation_audit;
mod audit_coverage;
mod particle_audit;
mod pickup_audit;
mod status_audit;
#[path = "../../shared/source2_projectiles.rs"]
mod source2_projectiles;
#[path = "../../shared/source2_resource.rs"]
mod source2_resource;
mod world_audit;

const CTRL_HASH: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");

const K_SLOT: u64 = fkey_from_path(&["m_unLobbyPlayerSlot"]);
const K_NAME: u64 = fkey_from_path(&["m_iszPlayerName"]);
const K_TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const K_HERO_PAWN: u64 = fkey_from_path(&["m_hHeroPawn"]);
const K_PAWN: u64 = fkey_from_path(&["m_hPawn"]);
const K_G_HERO: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
const K_G_LEVEL: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iLevel"]);
const K_G_NW: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iGoldNetWorth"]);
const K_G_HP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealth"]);
const K_G_MAXHP: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iHealthMax"]);

const K_CX: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellX"]);
const K_CY: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellY"]);
const K_CZ: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellZ"]);
const K_VX: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecX"]);
const K_VY: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecY"]);
const K_VZ: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecZ"]);
const K_ANG_EYE: u64 = fkey_from_path(&["m_angEyeAngles"]);
const K_ANG_CAM: u64 = fkey_from_path(&["m_angClientCamera"]);
const K_ANG_ROT: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_angRotation"]);
const K_HP: u64 = fkey_from_path(&["m_iHealth"]);
const K_MAXHP: u64 = fkey_from_path(&["m_iMaxHealth"]);
const K_LIFESTATE: u64 = fkey_from_path(&["m_lifeState"]);

#[derive(Serialize, Clone)]
struct MatchDump {
    tick_rate_approx: f32,
    sample_interval_ticks: i32,
    players: Vec<PlayerMeta>,
    frames: Vec<FrameSample>,
}

#[derive(Serialize, Clone)]
struct PlayerMeta {
    slot: u32,
    hero_id: u32,
    team: u8,
    name: String,
}

#[derive(Serialize, Clone)]
struct FrameSample {
    tick: i32,
    t: f32,
    players: Vec<PlayerFrame>,
}

#[derive(Serialize, Clone)]
struct PlayerFrame {
    slot: u32,
    team: u8,
    hero_id: u32,
    x: f32,
    y: f32,
    z: f32,
    pitch: f32,
    yaw: f32,
    hp: i32,
    max_hp: i32,
    alive: bool,
    level: i32,
    souls: i32,
    recent_dmg: f32,
}

fn r1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn get_u32_flex(e: &Entity, key: &u64) -> Option<u32> {
    e.get_value::<u32>(key)
        .or_else(|| e.get_value::<i32>(key).and_then(|v| u32::try_from(v).ok()))
        .or_else(|| e.get_value::<u8>(key).map(|v| v as u32))
}

fn get_i32_flex(e: &Entity, key: &u64) -> Option<i32> {
    e.get_value::<i32>(key)
        .or_else(|| e.get_value::<u32>(key).and_then(|v| i32::try_from(v).ok()))
        .or_else(|| e.get_value::<u8>(key).map(|v| v as i32))
}

fn read_origin(pawn: &Entity) -> Option<[f32; 3]> {
    let cx: u16 = pawn.get_value(&K_CX)?;
    let cy: u16 = pawn.get_value(&K_CY)?;
    let cz: u16 = pawn.get_value(&K_CZ)?;
    let vx: f32 = pawn.get_value(&K_VX)?;
    let vy: f32 = pawn.get_value(&K_VY)?;
    let vz: f32 = pawn.get_value(&K_VZ)?;
    Some([
        deadlock_coord_from_cell(cx, vx),
        deadlock_coord_from_cell(cy, vy),
        deadlock_coord_from_cell(cz, vz),
    ])
}

fn read_angles(pawn: &Entity) -> [f32; 2] {
    let non_zero = |a: [f32; 3]| a[0].abs() > 1e-4 || a[1].abs() > 1e-4 || a[2].abs() > 1e-4;
    let eye: Option<[f32; 3]> = pawn.get_value(&K_ANG_EYE);
    let cam: Option<[f32; 3]> = pawn.get_value(&K_ANG_CAM);
    let rot: Option<[f32; 3]> = pawn.get_value(&K_ANG_ROT);
    let ang = eye
        .filter(|a| non_zero(*a))
        .or_else(|| cam.filter(|a| non_zero(*a)))
        .or(eye)
        .or(rot)
        .unwrap_or([0.0, 0.0, 0.0]);
    [ang[0], ang[1]]
}

struct ExtractorVisitor {
    sample_interval_ticks: i32,
    last_sample_tick: Option<i32>,
    coord_offset_x: f32,
    coord_offset_y: f32,
    coord_offset_z: f32,
    recent_damage_by_pawn: HashMap<i32, Vec<(i32, f32)>>,
    players_meta: HashMap<u32, PlayerMeta>,
    frames: Vec<FrameSample>,
    debug_printed: bool,
}

impl ExtractorVisitor {
    fn new(sample_interval_ticks: i32) -> Self {
        Self {
            sample_interval_ticks,
            last_sample_tick: None,
            coord_offset_x: 0.0,
            coord_offset_y: 0.0,
            coord_offset_z: 0.0,
            recent_damage_by_pawn: HashMap::new(),
            players_meta: HashMap::new(),
            frames: Vec::new(),
            debug_printed: false,
        }
    }
}

impl Visitor for ExtractorVisitor {
    fn on_entity(
        &mut self,
        _ctx: &Context,
        _delta_header: DeltaHeader,
        _entity: &Entity,
    ) -> Result<()> {
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, packet_type: u32, data: &[u8]) -> Result<()> {
        if packet_type == CitadelUserMessageIds::KEUserMsgDamage as u32 {
            if let Ok(msg) = CCitadelUserMessageDamage::decode(data) {
                let dmg = msg.damage();
                if dmg > 0 {
                    let idx = (msg.entindex_victim() & 0x3fff) as i32;
                    self.recent_damage_by_pawn
                        .entry(idx)
                        .or_default()
                        .push((ctx.tick(), dmg as f32));
                }
            }
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if tick <= 0 {
            return Ok(());
        }
        if let Some(last) = self.last_sample_tick {
            if tick - last < self.sample_interval_ticks {
                return Ok(());
            }
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };

        let tick_interval = ctx.tick_interval().max(1.0 / 128.0);
        let cutoff = tick - (2.0 / tick_interval) as i32;

        let mut frame_players = Vec::with_capacity(12);

        for (_idx, ctrl) in entities.iter() {
            if !ctrl.serializer_name_heq(CTRL_HASH) {
                continue;
            }
            let Some(slot) = get_u32_flex(ctrl, &K_SLOT) else {
                continue;
            };
            if slot == 0 || slot > 12 {
                continue;
            }

            let name = ctrl
                .get_value::<Box<[u8]>>(&K_NAME)
                .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\0').to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Player {}", slot));

            let team = get_u32_flex(ctrl, &K_TEAM).unwrap_or(0) as u8;
            let hero_id = get_u32_flex(ctrl, &K_G_HERO).unwrap_or(0);
            let level = get_i32_flex(ctrl, &K_G_LEVEL).unwrap_or(1);
            let souls = get_i32_flex(ctrl, &K_G_NW).unwrap_or(0);

            let Some(handle) = get_u32_flex(ctrl, &K_HERO_PAWN).or_else(|| get_u32_flex(ctrl, &K_PAWN)) else {
                continue;
            };
            let pawn_idx = (handle & 0x3fff) as i32;
            let Some(pawn) = entities.get(&pawn_idx) else {
                continue;
            };
            let Some(pos) = read_origin(pawn) else {
                continue;
            };

            if !self.debug_printed {
                self.debug_printed = true;
                let ang = read_angles(pawn);
                eprintln!(
                    "[debug tick={}] slot={} name={} hero={} pos={:?} ang={:?} tick_interval={}",
                    tick, slot, name, hero_id, pos, ang, tick_interval
                );
            }

            let [pitch, yaw] = read_angles(pawn);
            let hp = get_i32_flex(pawn, &K_HP)
                .or_else(|| get_i32_flex(ctrl, &K_G_HP))
                .unwrap_or(0);
            let max_hp = get_i32_flex(pawn, &K_MAXHP)
                .or_else(|| get_i32_flex(ctrl, &K_G_MAXHP))
                .unwrap_or(100);
            let life_state = get_u32_flex(pawn, &K_LIFESTATE).unwrap_or(0);
            let alive = life_state == 0 && hp > 0;

            let recent_dmg = if let Some(evts) = self.recent_damage_by_pawn.get_mut(&pawn_idx) {
                evts.retain(|(dt, _)| *dt >= cutoff);
                evts.iter().map(|(_, d)| *d).sum()
            } else {
                0.0
            };

            let meta = self.players_meta.entry(slot).or_insert_with(|| PlayerMeta {
                slot,
                hero_id,
                team,
                name: name.clone(),
            });
            if meta.hero_id == 0 && hero_id != 0 {
                meta.hero_id = hero_id;
            }
            if meta.team == 0 && team != 0 {
                meta.team = team;
            }

            frame_players.push(PlayerFrame {
                slot,
                team,
                hero_id,
                x: r1(pos[0] + self.coord_offset_x),
                y: r1(pos[1] + self.coord_offset_y),
                z: r1(pos[2] + self.coord_offset_z),
                pitch: r1(pitch),
                yaw: r1(yaw),
                hp,
                max_hp,
                alive,
                level,
                souls,
                recent_dmg: r1(recent_dmg),
            });
        }

        if !frame_players.is_empty() {
            frame_players.sort_by_key(|p| p.slot);
            self.last_sample_tick = Some(tick);
            self.frames.push(FrameSample {
                tick,
                t: r1(tick as f32 * tick_interval),
                players: frame_players,
            });
        }

        Ok(())
    }
}

impl Visitor for &mut ExtractorVisitor {
    fn on_entity(&mut self, ctx: &Context, dh: DeltaHeader, entity: &Entity) -> Result<()> {
        (**self).on_entity(ctx, dh, entity)
    }

    fn on_packet(&mut self, ctx: &Context, packet_type: u32, data: &[u8]) -> Result<()> {
        (**self).on_packet(ctx, packet_type, data)
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        (**self).on_tick_end(ctx)
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|mode| mode == "audit-projectiles") {
        return world_audit::projectiles(&args[2..]);
    }
    if args.get(1).is_some_and(|mode| mode == "audit-animation") {
        return animation_audit::run(&args[2..]);
    }
    if args.get(1).is_some_and(|mode| mode == "audit-particles") {
        return particle_audit::run(&args[2..]);
    }
    if args.get(1).is_some_and(|mode| mode == "audit-world") {
        return world_audit::run(&args[2..]);
    }
    if args.get(1).is_some_and(|mode| mode == "audit-status") {
        return status_audit::run(&args[2..]);
    }
    if args.get(1).is_some_and(|mode| mode == "audit-pickups") {
        return pickup_audit::run(&args[2..]);
    }
    let demo_path = args.get(1).context("Usage: <demo.dem> <out.json> [sample_interval]")?;
    let out_path = args.get(2).map(String::as_str).unwrap_or("match_frames.json");
    let sample_interval: i32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(8);

    let file = File::open(demo_path)?;
    let buf_reader = BufReader::new(file);
    let demo_file = DemoFile::start_reading(buf_reader)?;
    let mut visitor = ExtractorVisitor::new(sample_interval);
    let mut parser = Parser::from_stream_with_visitor(demo_file, &mut visitor)?;

    let started = std::time::Instant::now();
    parser.run_to_end()?;
    let elapsed = started.elapsed();

    let mut players: Vec<PlayerMeta> = visitor.players_meta.values().cloned().collect();
    players.sort_by_key(|p| p.slot);

    eprintln!(
        "Parsed {} frames for {} players in {:.2?}",
        visitor.frames.len(),
        players.len(),
        elapsed
    );

    let dump = MatchDump {
        tick_rate_approx: 60.0,
        sample_interval_ticks: sample_interval,
        players,
        frames: visitor.frames,
    };

    let writer = BufWriter::new(File::create(out_path)?);
    serde_json::to_writer(writer, &dump)?;
    eprintln!("Wrote {}", out_path);
    Ok(())
}
