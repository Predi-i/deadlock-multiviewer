//! Opt-in recorded status evidence, not a HUD or a renderer contract.
use anyhow::{bail, Context as _, Result};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{fkey_from_path, DeltaHeader, Entity, EntityContainer},
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::{
        common::{CnetMsgTick, NetMessages},
        prost::Message,
    },
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

const INPUT_LIMIT: u64 = 32 * 1024 * 1024;
const TICK_SPAN_LIMIT: i32 = 512;
const CTRL: u64 = fxhash::hash_bytes(b"CCitadelPlayerController");
const PAWN: u64 = fxhash::hash_bytes(b"CCitadelPlayerPawn");
const RULES: u64 = fxhash::hash_bytes(b"CCitadelGameRulesProxy");
const HERO_PAWN: u64 = fkey_from_path(&["m_hHeroPawn"]);
const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const PAWN_CONTROLLER: u64 = fkey_from_path(&["m_hController"]);
const SLOT: u64 = fkey_from_path(&["m_unLobbyPlayerSlot"]);
const BINDINGS: u64 = fkey_from_path(&["m_CCitadelAbilityComponent", "m_vecAbilities"]);
const ABILITY_OWNER: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const UPGRADES: u64 = global("m_vecUpgrades");
const MASK_NAMES: [&str; 3] = [
    "m_bvEnabledStateMask",
    "m_bvDisabledStateMask",
    "m_bvEnabledPredictedStateMask",
];

const fn global(name: &str) -> u64 {
    fkey_from_path(&["m_PlayerDataGlobal", name])
}
const fn rules(name: &str) -> u64 {
    fkey_from_path(&["m_pGameRules", name])
}
fn unsigned(e: &Entity, k: u64) -> Option<u32> {
    e.get_value::<u32>(&k)
        .or_else(|| u32::try_from(e.get_value::<i32>(&k)?).ok())
        .or_else(|| e.get_value::<u8>(&k).map(u32::from))
}
fn int(e: &Entity, k: u64) -> Option<i32> {
    e.get_value::<i32>(&k)
        .or_else(|| i32::try_from(e.get_value::<u32>(&k)?).ok())
        .or_else(|| e.get_value::<u8>(&k).map(i32::from))
}
fn float(e: &Entity, k: u64) -> Option<f32> {
    e.get_value::<f32>(&k).filter(|v| v.is_finite())
}
fn at(key: u64, n: u32) -> u64 {
    fxhash::add_u64_to_hash(key, fxhash::add_u64_to_hash(0, u64::from(n)))
}
fn fingerprint(e: &Entity) -> Identity {
    Identity {
        index: e.index(),
        serial: e.serial(),
    }
}

// Bound actual file I/O, not merely the retained output range.
struct Prefix<R> {
    inner: R,
    pos: u64,
    len: u64,
}
impl<R: Read> Read for Prefix<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let limit = (self.len - self.pos).min(out.len() as u64) as usize;
        let got = self.inner.read(&mut out[..limit])?;
        self.pos += got as u64;
        Ok(got)
    }
}
impl<R: Seek> Seek for Prefix<R> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let at = match target {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
        }
        .filter(|&p| p <= self.len)
        .ok_or_else(|| io::Error::other("status prefix boundary"))?;
        self.pos = self.inner.seek(SeekFrom::Start(at))?;
        Ok(self.pos)
    }
    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }
}

#[derive(Serialize, Clone, Copy)]
struct Identity {
    index: i32,
    serial: u32,
}
fn bound_wire(h: u32, current: Identity, visible_serial: Option<u32>) -> bool {
    (0x4000..0x00ff_ffff).contains(&h)
        && ((h & 0x3fff) as i32) == current.index
        && h >> 14 == current.serial & 0x3ff
        && visible_serial == Some(current.serial)
}
#[derive(Serialize)]
struct Actor {
    controller: Identity,
    pawn: Identity,
    wire_owner: u32,
    team: u8,
    lobby_slot_wire: Option<u32>,
    /// None means no reciprocal handle was transmitted.
    reciprocal_controller: Option<bool>,
    hp: Option<i32>,
    max_hp: Option<i32>,
    max_ammo: Option<i32>,
    respawn_at: Option<f32>,
    cooldown_end: Option<f32>,
    stopped_cooldown_remaining: Option<f32>,
    souls_net_worth: Option<i32>,
    no_draw_effects: Option<u32>,
    /// Words in order. Missing (including old schemas' unused tail) stays null.
    modifier_enabled: [Option<u32>; 12],
    modifier_disabled: [Option<u32>; 12],
    modifier_predicted: [Option<u32>; 12],
    upgrades: Option<Box<[u32]>>,
    /// None means missing binding vector, not an empty set. If present, one
    /// entry per transmitted binding. Null elements aren't trustworthy owners.
    abilities: Option<Vec<Option<Ability>>>,
}
#[derive(Serialize)]
struct Ability {
    identity: Identity,
    wire_id: u32,
    slot_wire: Option<u32>,
    token: Option<u32>,
    clip: Option<i32>,
    bonus_clip: Option<i32>,
    reloading: Option<bool>,
    charges: Option<i32>,
    rank_bits_wire: Option<u32>,
    cooldown_end: Option<f32>,
    stopped_cooldown_remaining: Option<f32>,
}
#[derive(Serialize)]
struct Rules {
    identity: Identity,
    paused: Option<bool>,
    pause_start: Option<i32>,
    paused_ticks: Option<i32>,
    game_start: Option<f32>,
    minimap_mins: Option<[f32; 3]>,
    minimap_maxs: Option<[f32; 3]>,
    amber_gold: Option<i32>,
    sapphire_gold: Option<i32>,
    winning_team: Option<i32>,
}
#[derive(Serialize)]
struct Frame {
    tick: i32,
    net_tick: Option<u32>,
    interval_seconds: Option<f32>,
    rules: Option<Rules>,
    actors: Vec<Actor>,
}
#[derive(Serialize)]
struct Document {
    format: &'static str,
    source_basename: String,
    source_bytes: u64,
    first: i32,
    last: i32,
    /// Scope never grants the right to reveal information in live/restricted views.
    scope: &'static str,
    frames: Vec<Frame>,
}

struct End;
impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("status window complete")
    }
}
impl std::fmt::Debug for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("status window complete")
    }
}
struct Audit {
    first: i32,
    last: i32,
    live: HashMap<i32, u32>,
    controllers: BTreeSet<i32>,
    rules: BTreeSet<i32>,
    net: Option<(i32, u32)>,
    frames: Vec<Frame>,
}
impl Audit {
    fn live_at<'a>(&self, entities: &'a EntityContainer, idx: i32) -> Option<&'a Entity> {
        let full = self.live.get(&idx).copied()?;
        entities.get(&idx).filter(|e| e.serial() == full)
    }
    fn resolve<'a>(&self, entities: &'a EntityContainer, h: u32) -> Option<&'a Entity> {
        // Do not recover a missing serial from an index-only or reserved handle.
        if !(0x4000..0x00ff_ffff).contains(&h) {
            return None;
        }
        let idx = (h & 0x3fff) as i32;
        self.live_at(entities, idx)
            .filter(|e| bound_wire(h, fingerprint(e), self.live.get(&idx).copied()))
    }
    fn actor(&self, entities: &EntityContainer, controller: &Entity) -> Option<Actor> {
        if !controller.serializer_name_heq(CTRL) {
            return None;
        }
        let team = u8::try_from(unsigned(controller, TEAM)?).ok()?;
        if !matches!(team, 2 | 3) {
            return None;
        }
        let wire_owner = unsigned(controller, HERO_PAWN)?;
        let pawn = self
            .resolve(entities, wire_owner)
            .filter(|e| e.serializer_name_heq(PAWN))?;
        let reciprocal_controller = if let Some(h) =
            unsigned(pawn, PAWN_CONTROLLER).filter(|&h| (0x4000..0x00ff_ffff).contains(&h))
        {
            if !self.resolve(entities, h).is_some_and(|c| {
                c.serial() == controller.serial() && c.index() == controller.index()
            }) {
                return None;
            }
            Some(true)
        } else {
            None
        };
        let words = |name| {
            let base = fkey_from_path(&["m_pModifierProp", name]);
            std::array::from_fn(|i| unsigned(pawn, at(base, i as u32)))
        };
        let abilities = unsigned(pawn, BINDINGS).filter(|&n| n <= 128).map(|n| {
            (0..n)
                .map(|i| {
                    let h = unsigned(pawn, at(BINDINGS, i))?;
                    let a = self.resolve(entities, h)?;
                    if unsigned(a, ABILITY_OWNER) != Some(wire_owner) {
                        return None;
                    }
                    Some(Ability {
                        identity: fingerprint(a),
                        wire_id: h,
                        slot_wire: unsigned(a, fkey_from_path(&["m_eAbilitySlot"])),
                        token: unsigned(a, fkey_from_path(&["m_nSubclassID"])),
                        clip: int(a, fkey_from_path(&["m_iClip"])),
                        bonus_clip: int(a, fkey_from_path(&["m_iBonusClip"])),
                        reloading: a.get_value::<bool>(&fkey_from_path(&["m_bInReload"])),
                        charges: int(a, fkey_from_path(&["m_iRemainingCharges"])),
                        rank_bits_wire: unsigned(a, fkey_from_path(&["m_nUpgradeInfo"])),
                        cooldown_end: float(a, fkey_from_path(&["m_flCooldownEnd"])),
                        stopped_cooldown_remaining: float(
                            a,
                            fkey_from_path(&["m_flStoppedCooldownRemaining"]),
                        ),
                    })
                })
                .collect()
        });
        let upgrades = unsigned(controller, UPGRADES)
            .filter(|&n| n <= 128)
            .and_then(|n| {
                (0..n)
                    .map(|i| unsigned(controller, at(UPGRADES, i)))
                    .collect()
            });
        Some(Actor {
            controller: fingerprint(controller),
            pawn: fingerprint(pawn),
            wire_owner,
            team,
            lobby_slot_wire: unsigned(controller, SLOT),
            reciprocal_controller,
            hp: int(controller, global("m_iHealth")),
            max_hp: int(controller, global("m_iHealthMax")),
            max_ammo: int(controller, global("m_iMaxAmmo")),
            respawn_at: float(controller, global("m_flRespawnTime")),
            cooldown_end: float(controller, global("m_flUltimateCooldownEnd")),
            stopped_cooldown_remaining: float(
                controller,
                global("m_flUltimateStoppedCooldownRemaining"),
            ),
            souls_net_worth: int(controller, global("m_iGoldNetWorth")),
            no_draw_effects: unsigned(pawn, fkey_from_path(&["m_fEffects"])),
            modifier_enabled: words(MASK_NAMES[0]),
            modifier_disabled: words(MASK_NAMES[1]),
            modifier_predicted: words(MASK_NAMES[2]),
            upgrades,
            abilities,
        })
    }
}
impl Visitor for &mut Audit {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
        if header.tick > self.last {
            return Err(anyhow::Error::msg(End));
        }
        Ok(())
    }
    fn on_entity(&mut self, _: &Context, delta: DeltaHeader, e: &Entity) -> Result<()> {
        if delta == DeltaHeader::DELETE {
            self.live.remove(&e.index());
            self.controllers.remove(&e.index());
            self.rules.remove(&e.index());
        } else if delta == DeltaHeader::CREATE {
            self.live.insert(e.index(), e.serial());
            if e.serializer_name_heq(CTRL) {
                self.controllers.insert(e.index());
            }
            if e.serializer_name_heq(RULES) {
                self.rules.insert(e.index());
            }
        }
        Ok(())
    }
    fn on_entity_leave(&mut self, _: &Context, idx: i32) -> Result<()> {
        self.live.remove(&idx);
        self.controllers.remove(&idx);
        self.rules.remove(&idx);
        Ok(())
    }
    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if (self.first..=self.last).contains(&ctx.tick()) && kind == NetMessages::NetTick as u32 {
            self.net = CnetMsgTick::decode(data)
                .ok()
                .and_then(|m| m.tick.map(|n| (ctx.tick(), n)));
        }
        Ok(())
    }
    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if !(self.first..=self.last).contains(&tick) {
            return Ok(());
        }
        if self.frames.last().is_some_and(|last| last.tick == tick) {
            return Ok(());
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        let mut actors: Vec<_> = self
            .controllers
            .iter()
            .filter_map(|&idx| self.live_at(entities, idx))
            .filter_map(|e| self.actor(entities, e))
            .collect();
        let mut identity_counts = HashMap::<i32, usize>::new();
        for row in &actors {
            *identity_counts.entry(row.pawn.index).or_default() += 1;
        }
        actors.retain(|row| identity_counts[&row.pawn.index] == 1);
        let rules = if self.rules.len() == 1 {
            self.rules
                .first()
                .and_then(|&idx| self.live_at(entities, idx))
                .map(|r| {
                    let v = |name| {
                        r.get_value::<[f32; 3]>(&rules(name))
                            .filter(|v| v.iter().all(|n| n.is_finite()))
                    };
                    Rules {
                        identity: fingerprint(r),
                        paused: r.get_value::<bool>(&rules("m_bGamePaused")),
                        pause_start: int(r, rules("m_nPauseStartTick")),
                        paused_ticks: int(r, rules("m_nTotalPausedTicks")),
                        game_start: float(r, rules("m_flGameStartTime")),
                        minimap_mins: v("m_vMinimapMins"),
                        minimap_maxs: v("m_vMinimapMaxs"),
                        amber_gold: int(r, rules("m_nAmberGold")),
                        sapphire_gold: int(r, rules("m_nSapphireGold")),
                        winning_team: int(r, rules("m_iWinningTeam")),
                    }
                })
        } else {
            None
        };
        let interval = ctx.tick_interval();
        self.frames.push(Frame {
            tick,
            net_tick: self.net.filter(|(t, _)| *t == tick).map(|(_, n)| n),
            interval_seconds: (interval.is_finite() && interval > 0.).then_some(interval),
            rules,
            actors,
        });
        Ok(())
    }
}

fn window(first: &str, last: &str) -> Result<(i32, i32)> {
    let a: i32 = first.parse().context("first tick must be an integer")?;
    let b: i32 = last.parse().context("last tick must be an integer")?;
    anyhow::ensure!(
        a > 0 && b >= a && b - a < TICK_SPAN_LIMIT,
        "request 1..=512 consecutive ticks"
    );
    Ok((a, b))
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [input, output, first, last] = args else {
        bail!("Usage: audit-status <replay.dem|broadcast.bin> <status.json> <first> <last>");
    };
    let (first, last) = window(first, last)?;
    let path = Path::new(input);
    let extension = path.extension().and_then(|e| e.to_str());
    anyhow::ensure!(
        matches!(extension, Some("bin" | "dem")),
        "expected recorded file"
    );
    let file = File::open(path)?;
    let source_bytes = file.metadata()?.len();
    let reader = BufReader::new(Prefix {
        inner: file,
        pos: 0,
        len: source_bytes.min(INPUT_LIMIT),
    });
    let mut audit = Audit {
        first,
        last,
        live: HashMap::new(),
        controllers: BTreeSet::new(),
        rules: BTreeSet::new(),
        net: None,
        frames: Vec::new(),
    };
    let result = if extension == Some("bin") {
        Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut audit)?
            .run_to_end()
    } else {
        Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut audit)?.run_to_end()
    };
    match result {
        Err(e) if e.is::<End>() => {}
        other => other.context("reading recorded status, bounded to first 32 MiB")?,
    }
    anyhow::ensure!(
        audit.frames.iter().map(|f| f.tick).eq(first..=last),
        "status window incomplete; no sidecar written"
    );
    anyhow::ensure!(
        audit.frames.iter().any(|f| !f.actors.is_empty()),
        "no authoritatively bound pawns in status window; no sidecar written"
    );
    let doc = Document {
        format: "recorded-status-evidence-v1",
        source_basename: path.file_name().and_then(|n| n.to_str())
            .filter(|name| {
                *name == "broadcast.bin" || name.strip_suffix(".dem")
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            })
            .unwrap_or("redacted")
            .to_owned(),
        source_bytes,
        first,
        last,
        scope: "recorded only; raw evidence, not a visibility grant",
        frames: audit.frames,
    };
    let mut writer = BufWriter::new(File::create_new(output)?);
    serde_json::to_writer(&mut writer, &doc)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod copy_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_reader_cannot_seek_or_read_past_its_prefix() {
        let mut r = Prefix {
            inner: std::io::Cursor::new([1, 2, 3, 4, 5]),
            pos: 0,
            len: 3,
        };
        let mut out = Vec::new();
        assert_eq!(r.read_to_end(&mut out).unwrap(), 3);
        assert_eq!(out, [1, 2, 3]);
        assert!(r.seek(SeekFrom::Start(4)).is_err());
        assert_eq!(r.seek(SeekFrom::End(-2)).unwrap(), 1);
    }
    #[test]
    fn short_wire_handle_still_requires_full_current_visibility() {
        let old = Identity {
            index: 93,
            serial: 1016,
        };
        let new = Identity {
            index: 93,
            serial: 2040,
        };
        let wire = (1016 << 14) | 93;
        assert!(bound_wire(wire, old, Some(old.serial)));
        assert!(!bound_wire(wire, new, Some(old.serial)));
        assert!(!bound_wire(wire, new, None));
        assert!(bound_wire(wire, new, Some(new.serial)));
        assert!(!bound_wire(93, new, Some(new.serial)));
    }
    #[test]
    fn bundled_status_uses_current_pawns_and_preserves_known_fields() -> Result<()> {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../native/assets/demo/broadcast.bin");
        let output = std::env::temp_dir().join(format!(
            "multiviewer-status-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        let args = [
            input.to_str().context("test fixture filename")?.to_owned(),
            output.to_str().context("test output filename")?.to_owned(),
            "112525".to_owned(), "112540".to_owned(),
        ];
        run(&args)?;
        let result = std::fs::read(&output);
        std::fs::remove_file(output)?;
        let payload: serde_json::Value = serde_json::from_slice(&result?)?;
        let frames = payload["frames"].as_array().context("missing frames")?;
        assert_eq!(frames.len(), 16);
        let mut matched = 0;
        let mut ready = 0;
        for frame in frames {
            let mut ids = std::collections::BTreeSet::new();
            for actor in frame["actors"].as_array().context("missing actors")? {
                let wire = actor["wire_owner"].as_u64().unwrap();
                let full = actor["pawn"]["serial"].as_u64().unwrap();
                assert_eq!(wire >> 14, full & 1023);
                assert!(ids.insert(wire), "one row per active pawn");
                ready += usize::from(actor["hp"].as_i64().is_some() && actor["max_hp"].as_i64().is_some());
                matched += 1;
            }
        }
        assert!(matched > 16 && ready > 16, "real values must not silently decode as unknown");

        // The raw ItemPurchaseNotification at 112533 has sender=-1. Prior
        // AbilitiesChanged names a roster slot, not a pawn identity. The
        // controller's matched inventory is the independent owner witness.
        const COUNTERSPELL: u64 = 1_955_841_979;
        let memberships = |f: &serde_json::Value| -> std::collections::BTreeMap<_,_> {
            f["actors"].as_array().unwrap().iter().filter_map(|a| {
                let key = (
                    a["controller"]["index"].as_i64()?, a["controller"]["serial"].as_u64()?,
                    a["wire_owner"].as_u64()?, a["pawn"]["serial"].as_u64()?,
                    a["team"].as_u64()?,
                );
                let items = a["upgrades"].as_array()?;
                Some((key, items.iter().any(|token| token.as_u64()==Some(COUNTERSPELL))))
            }).collect()
        };
        let before=memberships(&frames[0]);
        let after=memberships(&frames[15]);
        let seen = before.keys().filter(|k|after.contains_key(*k)).count();
        let gained:Vec<_>=after.iter().filter_map(|(k,owns)| {
            (before.get(k)==Some(&false) && *owns).then_some(*k)
        }).collect();
        assert!(seen>=2, "need a distinct stable-lifetime negative control");
        assert_eq!(gained.len(),1,"one replicated inventory gained the exact token");
        let mut edges = 0;
        for (i,pair) in frames.windows(2).enumerate() {
            if memberships(&pair[0]).get(&gained[0])==Some(&false)
                && memberships(&pair[1]).get(&gained[0])==Some(&true)
            {
                edges += 1;
                let result = pair[1]["tick"].as_i64().unwrap();
                assert!((112533..=112535).contains(&result));
                eprintln!("status.inventory_matched={seen} status.inventory_change_frame={} frame_in_window={i}",result);
            }
        }
        assert_eq!(edges,1,"one observed ownership edge, not absence followed by an unknown gap");
        let known_planes = frames.iter().flat_map(|f| f["actors"].as_array().unwrap())
            .filter(|a| ["modifier_enabled", "modifier_disabled", "modifier_predicted"].iter()
                .all(|&p|a[p].as_array().is_some_and(|words|words.iter().any(|w|w.is_u64())))).count();
        let clip_samples=frames.iter().flat_map(|f|f["actors"].as_array().unwrap())
            .flat_map(|a|a["abilities"].as_array().into_iter().flatten())
            .filter(|b|b["clip"].is_i64() && b["bonus_clip"].is_i64())
            .count();
        assert!(known_planes>0 && clip_samples>0, "source masks and clip fields must produce real values");
        eprintln!("status.known_planes={known_planes} status.clip_samples={clip_samples}");
        eprintln!("status.frames={} status.current_pawns={matched} status.known_hp={ready}", frames.len());
        Ok(())
    }

    #[test]
    #[ignore = "one bounded mounted capture; reports actual words, not inferred impact duration"]
    fn recorded_status_planes_around_simultaneous_impact() -> Result<()> {
        // Bundled real #338: 112378 status_impact=24, refresh=false.
        // Status impact bits (notification) and replicated state bits (snapshot)
        // are two different enums. Don't use one in place of the other.
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../native/assets/demo/broadcast.bin");
        let output = std::env::temp_dir().join(format!(
            "multiviewer-status-impact-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        let args = [
            input.to_str().context("test fixture filename")?.to_owned(),
            output.to_str().context("test output filename")?.to_owned(),
            "112366".to_owned(), "112634".to_owned(),
        ];
        run(&args)?;
        let result=std::fs::read(&output);
        std::fs::remove_file(output)?;
        let payload: serde_json::Value=serde_json::from_slice(&result?)?;
        let frames=payload["frames"].as_array().context("missing frames")?;
        assert_eq!(frames.len(),269);
        // Evidence-only for this specific 6913 fixture. Never dispatch by
        // these IDs or assume this enum layout for an older replay.
        let wires=[7372877,12288084];
        let state_names=["modifier_enabled","modifier_disabled","modifier_predicted"];
        let state_bits=[14,17,20,81,153,205];
        let mut identities=std::collections::BTreeMap::new();
        let mut samples=std::collections::BTreeMap::new();
        let mut coverage=0;
        for f in frames {
            let at=f["tick"].as_i64().unwrap();
            let actors=f["actors"].as_array().unwrap();
            for w in wires {
                let Some(a)=actors.iter().find(|a|a["wire_owner"].as_u64()==Some(w)) else {continue;};
                let full=a["pawn"]["serial"].as_u64().unwrap();
                assert_eq!(full&1023,w>>14);
                assert!(identities.insert(w,full).is_none_or(|old|old==full));
                let bits:Vec<_>=state_names.iter().map(|&plane| state_bits.iter().map(|&i|{
                    a[plane].as_array()
                        .and_then(|words|words.get(i/32))
                        .and_then(|v|v.as_u64())
                        .map(|v|v&(1u64<<(i%32))!=0)
                }).collect::<Vec<_>>()).collect();
                coverage+=usize::from(bits.iter().flatten().any(Option::is_some));
                if samples.get(&w) != Some(&bits) {
                    eprintln!("status.observe_tick={at} fixture_wire_role={} raw_states={bits:?}",
                        if w==wires[0] {"target"} else {"caster"});
                    samples.insert(w,bits);
                }
            }
        }
        assert_eq!(identities.len(),2,"require two distinct current actor lifetimes");
        assert!(coverage>0,"at least one measured word, not a fully unknown mask");
        Ok(())
    }

    #[test]
    fn bounds_do_not_allow_unbounded_scans() {
        assert_eq!(window("111944", "112455").unwrap(), (111944, 112455));
        assert!(window("111944", "112456").is_err());
        assert!(window("-1", "1").is_err());
        assert!(window("111944", "111943").is_err());
        assert!(window("1", "2147483647").is_err());
    }
}
