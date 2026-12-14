//! Opt-in census of the earliest known real GE466. No production policy changes.
use super::{BulletTravel, REMOVE_BULLET, RemoveBullet, entity_index};
use crate::ingest::source2::{
    FrameSink, MatchVisitor, abilities_vdata::{lookup_ability_bullet_travel, lookup_ability_projectile},
    demo_window::InspectionComplete, events::{FIRE_BULLETS, decode_shot},
};
use anyhow::{Context as _, Result, ensure};
use haste::{
    demofile::DemoFile, demostream::CmdHeader, entities::{DeltaHeader, Entity},
    parser::{Context, Parser, Visitor},
};
use prost::Message as _;
use std::{
    fs::File, io::{self, BufReader, Read, Seek, SeekFrom},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};

const START: i32 = 1571;
const REMOVE: i32 = 1597;
const SHOOTER: i32 = 95;
const SHOT: u32 = 42224;
const BYTE_CAP: u64 = 16 * 1024 * 1024;
const NAME: &str = "90433228.dem";
const SOURCE_SIZE: u64 = 467_021_379;
// Existing full-file audit fingerprint; this probe does not re-read the full file.
const MANIFEST_SHA: &str = "69620f23a37672a9c0e6593be9c2607922aef52aaca754ecf6a4d6aac3666b5b";

struct Prefix {
    file: File,
    pos: u64,
    consumed: Arc<AtomicU64>,
}

impl Read for Prefix {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let cap = BYTE_CAP.saturating_sub(self.pos)
            .min(BYTE_CAP.saturating_sub(self.consumed.load(Ordering::Relaxed))) as usize;
        let length = buf.len().min(cap);
        let got = self.file.read(&mut buf[..length])?;
        self.pos += got as u64;
        self.consumed.fetch_add(got as u64, Ordering::Relaxed);
        Ok(got)
    }
}

impl Seek for Prefix {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let next = match from {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(n) => i128::from(self.pos) + i128::from(n),
            SeekFrom::End(n) => i128::from(BYTE_CAP) + i128::from(n),
        };
        if !(0..=i128::from(BYTE_CAP)).contains(&next) {
            return Err(io::Error::other("C02 prefix seek past read cap"));
        }
        self.pos = self.file.seek(SeekFrom::Start(next as u64))?;
        Ok(self.pos)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pending {
    queued: bool,
    matches: usize,
    current: usize,
    independent_native_end: bool,
}

fn pending(travel: &BulletTravel, tick: i32) -> Pending {
    let flight = |f: &&super::Flight| entity_index(f.owner) == Some(SHOOTER)
        && f.shot_id == Some(SHOT);
    let matches = travel.flights.iter().filter(flight).count();
    let live = |f: &&super::Flight| flight(f) && f.age(tick) < f.duration_ticks;
    let current = travel.flights.iter().filter(live).count();
    let independent_native_end = travel.flights.iter().filter(live).any(|f| {
        travel.creates.iter().any(|&(owner, resource)| owner == f.owner
            && (f.explode == Some(resource) || f.launch.appearance.particle.fallback() == Some(resource)))
    });
    Pending {
        queued: travel.removals.contains(&(SHOOTER, SHOT)),
        matches,
        current,
        independent_native_end,
    }
}

struct Probe {
    inner: MatchVisitor,
    current: Option<i32>,
    // 1-based outer and nested ordinal for this observer, not the Node census ordinal.
    command: u32,
    message: u32,
    raw_launch: Option<(u32, u32)>,
    raw_remove: Option<(u32, u32)>,
    remove_count_through_target: usize,
    at_launch: Option<Pending>,
    sealed: Option<(Pending, Pending, i32)>,
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        let ending = self.current == Some(REMOVE) && header.tick > REMOVE;
        let before = ending.then(|| pending(&self.inner.bullet_travel, REMOVE));
        // Let production TickClose and MatchVisitor seal the last command group.
        self.inner.on_cmd(ctx, header, data)?;
        if let Some(before) = before {
            self.sealed = Some((before, pending(&self.inner.bullet_travel, REMOVE), header.tick));
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        self.command += 1;
        self.message = 0;
        self.current = Some(header.tick);
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        self.inner.on_entity(ctx, delta, entity)
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.inner.on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        self.message += 1;
        let tick = ctx.tick();
        if kind == FIRE_BULLETS && tick == START
            && let Some((effect, is_ability, Some(candidate))) = decode_shot(tick, data, &self.inner.pawn_slots)
            && effect.shot.shooter == Some(SHOOTER) && candidate.shot_id == Some(SHOT)
        {
            assert!(is_ability);
            assert_eq!(candidate.ability_entity, Some(2694));
            assert_eq!(candidate.weapon_subclass_id, 1_928_108_461);
            assert_eq!(effect.shot.range, Some(1181.1024));
            // An authored entity flight is intentionally outside ability-bullet projection.
            let authored = lookup_ability_projectile(candidate.weapon_subclass_id, None)
                .expect("exact authored entity route must be available, not an empty archive");
            assert_eq!(authored.particle,
                Some(crate::source2_resource::resource_id("particles/weapon_fx/trail_grapple.vpcf")));
            assert!(lookup_ability_bullet_travel(candidate.weapon_subclass_id, candidate.tracer).is_none());
            assert!(self.raw_launch.replace((self.command, self.message)).is_none());
            self.inner.on_packet(ctx, kind, data)?;
            self.at_launch = Some(pending(&self.inner.bullet_travel, START));
            return Ok(());
        }
        if kind == REMOVE_BULLET && tick <= REMOVE {
            self.remove_count_through_target += 1;
            let r = RemoveBullet::decode(data)?;
            ensure!(tick == REMOVE && (r.shooter, r.shot_id, r.bullet_index)
                == (Some(SHOOTER), Some(SHOT), Some(0)), "unexpected first GE466");
            assert!(self.raw_remove.replace((self.command, self.message)).is_none());
        }
        self.inner.on_packet(ctx, kind, data)
    }
}

#[test]
#[ignore = "one known historical 90433228 prefix; 16 MiB hard combined read cap"]
fn recorded_c02_remove_without_current_projected_flight_is_only_raw_evidence() -> Result<()> {
    let root = crate::vpk::find_deadlock_root().context("find the mounted source catalogue")?;
    ensure!(crate::vpk::shared_pak01().is_some(), "exact authored catalogue required");
    let file = File::open(root.join("game/citadel/replays").join(NAME))?;
    assert_eq!(file.metadata()?.len(), SOURCE_SIZE);
    let consumed = Arc::new(AtomicU64::new(0));
    let buf = BufReader::with_capacity(64 * 1024, Prefix { file, pos: 0, consumed: consumed.clone() });
    let stream = DemoFile::start_reading(buf)?;
    let mut probe = Probe {
        inner: MatchVisitor::new(FrameSink::Inspect { through: REMOVE + 8, inspect: Box::new(|_| true) }),
        current: None, command: 0, message: 0, raw_launch: None, raw_remove: None,
        remove_count_through_target: 0, at_launch: None, sealed: None,
    };
    let end = Parser::from_stream_with_visitor(stream, &mut probe)?.run_to_end()
        .expect_err("prefix must reach the next command after the sealed GE466");
    assert!(end.is::<InspectionComplete>(), "{end:#}");
    assert_eq!(probe.remove_count_through_target, 1);
    let launch = probe.raw_launch.expect("exact raw launch");
    let remove = probe.raw_remove.expect("exact raw GE466");
    assert!(launch < remove);
    let at_launch = probe.at_launch.expect("original launch reached production visitor");
    let (before, after, next_tick) = probe.sealed.expect("production sealed the exact removal");
    assert_eq!(at_launch, Pending::default());
    assert_eq!(before, Pending { queued: true, ..Default::default() });
    assert_eq!(after, Pending::default());
    eprintln!(
        "[C02_REMOVE] source={NAME} manifest_sha256={MANIFEST_SHA} prefix_read={} cap={BYTE_CAP} raw_count={} key=({SHOOTER},{SHOT},0) launch=({START},{launch:?}) remove=({REMOVE},{remove:?}) next_outer_tick={next_tick} at_launch={at_launch:?} before={before:?} after={after:?} result=NoCurrentPreview",
        consumed.load(Ordering::Relaxed), probe.remove_count_through_target,
    );
    Ok(())
}
