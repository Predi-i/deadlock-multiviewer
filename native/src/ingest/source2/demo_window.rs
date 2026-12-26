//! Opt-in demo windows. Decode from the beginning so transient packet state
//! survives into the retained frames; Haste's run_to_tick skips intervening packets.
use super::{
    FrameSink, MatchVisitor,
    entities::{PAWN, signed},
    events::{DAMAGE_MSG, HERO_KILLED_MSG},
    match_parser,
};
use crate::{
    SLOT_COUNT,
    match_state::{Frame, Objective},
};
use anyhow::{Context as _, Result, bail, ensure};
use haste::{
    demofile::DemoFile,
    demostream::DemoStream,
    entities::fkey_from_path,
    parser::Context,
    valveprotos::deadlock::{CCitadelUserMessageDamage, CCitadelUserMsgHeroKilled},
};
use prost::Message as _;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_END_TICK: i32 = 16_384;
const MAX_FRAMES: i32 = 1_024;

#[derive(Clone)]
pub(crate) struct DemoReadControl {
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

impl DemoReadControl {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            deadline: Instant::now() + timeout,
        }
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub(crate) fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "Replay loading cancelled."
        );
        ensure!(
            Instant::now() < self.deadline,
            "Reading this replay took too long. Try an earlier section or a shorter recording."
        );
        Ok(())
    }
}

// Haste propagates visitor errors. Only this marker means the inspector asked to stop.
#[derive(Debug)]
pub(super) struct InspectionComplete;

impl std::fmt::Display for InspectionComplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("frame inspection complete")
    }
}

pub(super) fn scan_stream(
    path: &Path,
    stream: impl DemoStream,
    through: i32,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    scan_with_sink(
        path,
        stream,
        FrameSink::Inspect {
            through,
            inspect: Box::new(inspect),
        },
    )
    .map(|_| ())
}

/// File-only producer for the opt-in renderer profile. Use the same ordered seal
/// and owned frame channel as a normal decode; no data leaves this process.
pub(crate) fn profile_demo_frames(path: &Path,
        tx: std::sync::mpsc::SyncSender<crate::ingest::Message>, stop: Arc<AtomicBool>) -> Result<()> {
    scan_with_sink(path, open_demo(path)?, FrameSink::Channel {tx,stop,tap:None}).map(|_| ())
}
pub(crate) fn stream_demo_observed(
    path: &Path,
    tx: std::sync::mpsc::SyncSender<crate::ingest::Message>,
    stop: Arc<AtomicBool>,
    clip: Option<crate::camera_clip::CameraClip>,
) -> Result<()> {
    let tap = clip.map(|c| Box::new(crate::dlns::live::Tap::new(c)));
    scan_with_sink(path, open_demo(path)?, FrameSink::Channel { tx, stop, tap }).map(|_| ())
}
pub(crate) fn profile_demo_last(path: &Path) -> Result<i32> {
    let mut demo = open_demo(path)?;
    Ok(demo.file_info()?.playback_ticks())
}
fn scan_with_sink(path: &Path, stream: impl DemoStream, sink: FrameSink) -> Result<FrameSink> {
    scan_with_control(path, stream, sink, None)
}

fn scan_with_control(
    path: &Path,
    stream: impl DemoStream,
    sink: FrameSink,
    control: Option<DemoReadControl>,
) -> Result<FrameSink> {
    let mut visitor = MatchVisitor::new(sink);
    visitor.read_control = control;
    let visitor = RefCell::new(visitor);
    let mut parser = match_parser(stream, &visitor)
        .with_context(|| format!("Creating parser for {}", path.display()))?;
    let result = parser
        .run_to_end()
        .and_then(|()| visitor.borrow_mut().seal_pending(parser.context()));
    drop(parser);
    match result {
        Err(err) if err.is::<InspectionComplete>() => Ok(()),
        result => result.with_context(|| format!("Scanning {}", path.display())),
    }?;
    Ok(visitor.into_inner().sink)
}

pub(super) fn scan_demo(
    path: &Path,
    through: i32,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    scan_stream(path, open_demo(path)?, through, inspect)
}

pub(super) fn scan_demo_controlled(
    path: &Path,
    through: i32,
    control: DemoReadControl,
    inspect: impl FnMut(&Frame) -> bool + Send + 'static,
) -> Result<()> {
    scan_with_control(
        path,
        open_demo(path)?,
        FrameSink::Inspect {
            through,
            inspect: Box::new(inspect),
        },
        Some(control),
    )
    .map(|_| ())
}

pub(super) fn open_demo(path: &Path) -> Result<DemoFile<BufReader<File>>> {
    let file = File::open(path).with_context(|| format!("Opening {}", path.display()))?;
    DemoFile::start_reading(BufReader::new(file))
        .with_context(|| format!("Reading demo header for {}", path.display()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PawnId {
    pub index: i32,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CombatKind {
    Damage { damage: i32, max_hp: i32 },
    Kill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CombatPacket {
    pub tick: i32,
    pub attacker: PawnId,
    pub victim: PawnId,
    pub kind: CombatKind,
}

// Keep the packets separate from the renderer. Neither Frame nor the
// recorded/live wire format needs to acquire any planner-specific fields.
pub(crate) struct CombatWindow {
    /// Verified file-level cadence plus a complete, regularly spaced region.
    pub review_only: bool,
    start: i32,
    display_end: i32,
    /// Tick and well-formedness only, for the explicit graphics check.
    pub boss_stamps: Vec<(i32, bool)>,
    pub frames: Vec<Frame>,
    pub packets: Vec<CombatPacket>,
    pub prior_objectives: Vec<Objective>,
    pub lane_guardians: Vec<(i32, Vec<PawnId>)>,
    pub barracks: Vec<(i32, Vec<PawnId>)>,
    pub net_worth: Vec<(i32, [Option<i32>; SLOT_COUNT])>,
}

fn combat_fields(kind: u32, data: &[u8]) -> Result<Option<(i32, i32, CombatKind)>> {
    let (a, v, event) = match kind {
        DAMAGE_MSG => {
            let msg = CCitadelUserMessageDamage::decode(data)?;
            // Field 11 is the victim's maximum at impact. A frame's older
            // maximum or an arbitrary default must never stand in for it.
            let (Some(damage), Some(max_hp)) = (msg.damage, msg.victim_health_max) else {
                return Ok(None);
            };
            if damage <= 0 || max_hp <= 0 {
                return Ok(None);
            }
            (
                msg.entindex_attacker(),
                msg.entindex_victim(),
                CombatKind::Damage { damage, max_hp },
            )
        }
        HERO_KILLED_MSG => {
            let msg = CCitadelUserMsgHeroKilled::decode(data)?;
            (
                msg.entindex_attacker(),
                msg.entindex_victim(),
                CombatKind::Kill,
            )
        }
        _ => return Ok(None),
    };
    // These are entity indices, not handles. Never mask off high bits.
    Ok((a != v && (1..16383).contains(&a) && (1..16383).contains(&v)).then_some((a, v, event)))
}

/// Shared, time-local extraction for replay and SourceTV. Entity indices
/// alone are not identities. Resolve both serials at the packet, then verify
/// again against the sealed tick and the most recent complete 4 Hz sample.
pub(super) fn packet_at_impact(
    ctx: &Context,
    kind: u32,
    data: &[u8],
    visible: &HashSet<i32>,
) -> Result<Option<CombatPacket>> {
    let Some((a, v, kind)) = combat_fields(kind, data)? else {
        return Ok(None);
    };
    let pawn = |index| {
        let entity = ctx.entities()?.get(&index)?;
        (visible.contains(&index) && entity.serializer_name_heq(PAWN)).then_some(PawnId {
            index,
            serial: entity.serial(),
        })
    };
    Ok(pawn(a).zip(pawn(v)).map(|(attacker, victim)| CombatPacket {
        tick: ctx.tick(),
        attacker,
        victim,
        kind,
    }))
}

/// Only classify a tower when the same generation and both health
/// fields really exist. The general renderer also labels other sentries
/// as Guardians and substitutes values for missing network properties.
pub(super) fn objective_ids(frame: &Frame, ctx: &Context, class: u64) -> Vec<PawnId> {
    use super::entities::{HP, MAX_HP};
    use crate::match_state::ObjectiveKind;
    frame
        .objectives
        .iter()
        .filter_map(|obj| {
            if obj.kind != ObjectiveKind::Guardian {
                return None;
            }
            let e = ctx.entities()?.get(&obj.entity_index)?;
            (e.serial() == obj.serial
                && e.serializer_name_heq(class)
                && signed(e, HP) == Some(obj.hp)
                && signed(e, MAX_HP) == Some(obj.max_hp))
            .then_some(PawnId {
                index: obj.entity_index,
                serial: obj.serial,
            })
        })
        .collect()
}

pub(super) const BOSS_KILLED_MSG: u32 =
    haste::valveprotos::deadlock::CitadelUserMessageIds::KEUserMsgBossKilled as u32;

// Use presence-aware equivalents of the required fields. A truncated
// message must not pass because a generated scalar defaulted to zero.
// No attacker's identity, objective side or match-clock timestamp is kept.
#[derive(Clone, PartialEq, prost::Message)]
struct BossNotice {
    #[prost(uint32, optional, tag = "3")]
    handle: Option<u32>,
    #[prost(int32, optional, tag = "4")]
    class: Option<i32>,
    // Presence only. An unknown killer sentinel is allowed.
    #[prost(uint32, optional, tag = "5")]
    killer: Option<u32>,
    #[prost(float, optional, tag = "6")]
    game_time: Option<f32>,
}

fn stamp_boss_event(stamps: &mut Vec<(i32, bool)>, tick: i32, data: &[u8]) {
    let valid = BossNotice::decode(data).is_ok_and(|msg| {
        msg.handle
            .and_then(super::entities::entity_index)
            .is_some_and(|id| (1..0x3fff).contains(&id))
            && msg.class.is_some_and(|class| class > 0)
            && msg.killer.is_some()
            && msg.game_time.is_some_and(f32::is_finite)
    });
    if let Some((last, ok)) = stamps.last_mut()
        && *last == tick
    {
        *ok &= valid;
    } else {
        stamps.push((tick, valid));
    }
}

impl CombatWindow {
    pub(super) fn boss_notice(&mut self, tick: i32, data: &[u8]) {
        if (self.start..=self.display_end).contains(&tick) {
            stamp_boss_event(&mut self.boss_stamps, tick, data);
        }
    }

    pub(super) fn packet(
        &mut self,
        ctx: &Context,
        kind: u32,
        data: &[u8],
        visible: &HashSet<i32>,
    ) -> Result<()> {
        if ctx.tick() < self.start {
            return Ok(());
        }
        if let Some(packet) = packet_at_impact(ctx, kind, data, visible)? {
            self.packets.push(packet);
        }
        Ok(())
    }

    pub(super) fn push(&mut self, frame: Frame, ctx: &Context) {
        const WORTH: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_iGoldNetWorth"]);
        if frame.tick < self.start {
            if frame.tick == self.start - 16 {
                self.prior_objectives = frame.objectives;
            }
            return;
        }
        if frame.tick % 16 == 1 {
            use super::entities::{NPC_BARRACK_BOSS, NPC_GUARDIAN};
            self.lane_guardians
                .push((frame.tick, objective_ids(&frame, ctx, NPC_GUARDIAN)));
            self.barracks
                .push((frame.tick, objective_ids(&frame, ctx, NPC_BARRACK_BOSS)));
            let mut values = [None; SLOT_COUNT];
            for player in &frame.players {
                if let Some(ctrl) = ctx.entities().and_then(|e| e.get(&player.controller_index))
                    && let Some(i) = player.slot.checked_sub(1).map(usize::from)
                    && let Some(value) = values.get_mut(i)
                {
                    *value = signed(ctrl, WORTH);
                }
            }
            self.net_worth.push((frame.tick, values));
        }
        self.frames.push(frame);
    }
}

/// Separate opt-in budget. Existing DM_DEMO_WINDOW limits still apply to benchmarks.
#[cfg(test)]
fn scan_combat_window(path: &Path, start: i32, end: i32) -> Result<CombatWindow> {
    scan_combat_window_controlled(path, start, end, end, None)
}

fn validate_preview(start: i32, display_end: i32, end: i32) -> Result<()> {
    ensure!(
        start > 0 && start % 16 == 1 && start <= display_end && display_end - start < 120 * 64,
        "Expected an inclusive 1+16k demo window of at most 120 seconds"
    );
    ensure!(
        end >= display_end && end - display_end <= 20 * 64,
        "The read-ahead must not exceed 20 seconds"
    );
    Ok(())
}

// Some older Source 2 files contain a real 64 Hz clock but a network
// snapshot only every third tick. This is a local playback capability,
// never a way to repair a hole or to certify missing combat information.
fn sampled_clock(ticks: i32, frames: i32, seconds: f32) -> bool {
    ticks > 0
        && frames > 0
        && seconds.is_finite()
        && (f64::from(seconds) * 64. - f64::from(ticks)).abs() <= 2.
        && (i64::from(ticks) - 3 * i64::from(frames)).abs() <= 6
}

fn sampled_header(path: &Path) -> Result<bool> {
    use haste::{
        demofile::DEMO_RECORD_BUFFER_SIZE,
        valveprotos::common::{CDemoFileHeader, EDemoCommands},
    };
    let mut demo = open_demo(path)?;
    let cmd = demo.read_cmd_header()?;
    if cmd.cmd != EDemoCommands::DemFileHeader || cmd.body_size as usize >= DEMO_RECORD_BUFFER_SIZE {
        return Ok(false);
    }
    let header = CDemoFileHeader::decode(demo.read_cmd(&cmd)?)?;
    if header.map_name.as_deref() != Some("dl_midtown") {
        return Ok(false);
    }
    let info = demo.file_info()?;
    Ok(sampled_clock(info.playback_ticks(), info.playback_frames(), info.playback_time()))
}

fn sampled_grid(mut ticks: impl Iterator<Item = i32>, start: i32, end: i32) -> bool {
    let Some(mut last) = ticks.next() else { return false };
    if last < start || last.abs_diff(start) > 2 {
        return false;
    }
    let mut count = 1;
    for t in ticks {
        if t.checked_sub(last) != Some(3) {
            return false;
        }
        count += 1;
        last = t;
    }
    // Require a real cadence over the whole selected range. Neither a
    // missing interior packet nor an absent boundary packet is optional.
    count >= 8 && last <= end && end.abs_diff(last) <= 2
}

pub(crate) fn scan_combat_window_controlled(
    path: &Path,
    start: i32,
    display_end: i32,
    end: i32,
    control: Option<DemoReadControl>,
) -> Result<CombatWindow> {
    validate_preview(start, display_end, end)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem")),
        "Expected a .dem recording"
    );
    let window = Box::new(CombatWindow {
        review_only: false,
        start,
        display_end,
        boss_stamps: Vec::new(),
        frames: Vec::with_capacity((end - start + 1) as usize),
        packets: Vec::new(),
        prior_objectives: Vec::new(),
        lane_guardians: Vec::new(),
        barracks: Vec::new(),
        net_worth: Vec::new(),
    });
    let sink = FrameSink::Combat {
        through: end,
        window,
    };
    let FrameSink::Combat { mut window, .. } =
        scan_with_control(path, open_demo(path)?, sink, control)?
    else {
        unreachable!("the parser does not replace its sink");
    };
    if !complete_ticks(&window.frames, start, end) {
        ensure!(
            sampled_grid(window.frames.iter().map(|f| f.tick), start, end)
                && sampled_header(path)?,
            "{}: incomplete combat window {start}:{end} ({} frames)",
            path.display(),
            window.frames.len()
        );
        window.review_only = true;
    }
    ensure!(
        window.packets.windows(2).all(|p| p[0].tick <= p[1].tick),
        "Non-monotonic event stream in demo window {start}:{end}"
    );
    Ok(*window)
}

fn parse_window(spec: &str) -> Result<(i32, i32)> {
    let tick = |s: &str| {
        ensure!(
            s.bytes().all(|b| b.is_ascii_digit()),
            "DM_DEMO_WINDOW requires positive decimal ticks"
        );
        s.parse::<i32>().context("Invalid DM_DEMO_WINDOW tick")
    };
    let (start, end) = spec
        .split_once(':')
        .context("DM_DEMO_WINDOW requires START:END (inclusive)")?;
    let (start, end) = (tick(start)?, tick(end)?);
    ensure!(
        start > 0 && start <= end && end <= MAX_END_TICK && end - start < MAX_FRAMES,
        "DM_DEMO_WINDOW requires 1 <= START <= END <= {MAX_END_TICK}, at most {MAX_FRAMES} frames"
    );
    Ok((start, end))
}

fn full_roster(frame: &Frame) -> bool {
    frame
        .players
        .iter()
        .map(|p| p.slot)
        .eq(1..=SLOT_COUNT as u8)
}

fn complete_ticks(frames: &[Frame], start: i32, end: i32) -> bool {
    frames.iter().map(|f| f.tick).eq(start..=end)
}

fn read_window(path: &Path, spec: &str) -> Result<Vec<Frame>> {
    let (start, end) = parse_window(spec)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem")),
        "DM_DEMO_WINDOW requires --replay-file <file.dem>"
    );
    let frames = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&frames);
    scan_demo(path, end, move |frame| {
        if (start..=end).contains(&frame.tick) {
            captured.lock().unwrap().push(frame.clone());
        }
        frame.tick < end
    })?;
    let frames = Arc::into_inner(frames)
        .context("Demo frame buffer still shared")?
        .into_inner()
        .unwrap();
    // Both paths need every tick: a gap can hide a short cue.
    ensure!(
        complete_ticks(&frames, start, end),
        "{}: incomplete demo window {spec} ({} frames)",
        path.display(),
        frames.len()
    );
    Ok(frames)
}

pub(crate) fn replay_demo_window(path: &Path, spec: &str) -> Result<Vec<Frame>> {
    let frames = read_window(path, spec)?;
    if !full_roster(&frames[0]) {
        let start = frames[0].tick;
        let starting_slots: Vec<_> = frames[0]
            .players
            .iter()
            .map(|p| (p.slot, p.hero, p.team))
            .collect();
        let mut frames_by_roster_size = BTreeMap::new();
        for frame in &frames {
            *frames_by_roster_size
                .entry(frame.players.len())
                .or_insert(0) += 1;
        }
        let first_full_tick = frames.iter().find(|f| full_roster(f)).map(|f| f.tick);
        bail!(
            "{}: missing starting roster at tick {start}; (slot, hero, team): {starting_slots:?}; \
             frames by roster size: {frames_by_roster_size:?}; first full roster: {first_full_tick:?}",
            path.display()
        );
    }
    Ok(frames)
}

// Smaller recorded matches can establish cue coverage, not 12-camera performance.
// The mask uses zero-based camera indices; demo player slots are one-based.
pub(crate) fn replay_cue_audit_window(
    path: &Path,
    spec: &str,
    focus_slot: Option<usize>,
) -> Result<(Vec<Frame>, u16)> {
    let frames = read_window(path, spec)?;
    let slots = audit_slots(&frames, focus_slot)?;
    Ok((frames, slots))
}

// Only the tests that ask for this exact 493-frame mounted fixture share its
// immutable decode. Production windows and per-view roster checks are unchanged.
#[cfg(test)]
pub(crate) fn recorded_kelvin_cue_window(
    path: &Path,
    focus_slot: Option<usize>,
) -> Result<(&'static [Frame], u16)> {
    use std::{
        path::PathBuf,
        sync::OnceLock,
        time::{Instant, SystemTime},
    };

    type Identity = (PathBuf, u64, SystemTime);
    type Window = (Identity, std::result::Result<Vec<Frame>, String>);
    static FIXTURE: OnceLock<Window> = OnceLock::new();
    let canonical = path
        .canonicalize()
        .context("Resolve recorded Kelvin fixture")?;
    let metadata = std::fs::metadata(&canonical)?;
    let wanted = (canonical, metadata.len(), metadata.modified()?);
    let (observed, result) = FIXTURE.get_or_init(|| {
        let start = Instant::now();
        let data = read_window(&wanted.0, "3740:4232");
        if let Ok(frames) = &data {
            eprintln!(
                "recorded Kelvin fixture decoded once: frames={} elapsed_ms={}",
                frames.len(),
                start.elapsed().as_millis()
            );
        }
        (wanted.clone(), data.map_err(|error| format!("{error:#}")))
    });
    ensure!(
        observed == &wanted,
        "Recorded Kelvin fixture identity changed"
    );
    let frames = result
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok((frames, audit_slots(frames, focus_slot)?))
}

fn audit_slots(frames: &[Frame], focus_slot: Option<usize>) -> Result<u16> {
    let mut expected = None;
    for frame in frames {
        let tick = frame.tick;
        let mut mask = 0u16;
        for p in &frame.players {
            let slot = usize::from(p.slot);
            ensure!(
                (1..=SLOT_COUNT).contains(&slot),
                "Invalid slot {slot} at tick {tick}"
            );
            let bit = 1u16 << (slot - 1);
            ensure!(mask & bit == 0, "Duplicate slot {slot} at tick {tick}");
            ensure!(
                matches!(p.team, 2 | 3)
                    && p.hero != 0
                    && !p.name.is_empty()
                    && p.position
                        .into_iter()
                        .chain(p.velocity)
                        .chain(p.eye_angles)
                        .chain([p.pitch, p.yaw, p.body_yaw, p.scale])
                        .all(f32::is_finite),
                "Invalid player or pose for slot {slot} at tick {tick}"
            );
            mask |= bit;
        }
        ensure!(mask != 0, "Empty roster at tick {tick}");
        ensure!(
            *expected.get_or_insert(mask) == mask,
            "Roster slots changed at tick {tick}"
        );
    }
    let slots = expected.context("Empty cue audit window")?;
    if let Some(index) = focus_slot {
        ensure!(
            index < SLOT_COUNT && slots & (1 << index) != 0,
            "Requested Focus camera is absent from the cue audit roster"
        );
    }
    Ok(slots)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn regular_sampled_demos_are_not_dense_recordings_with_dropped_ticks() {
        assert!(sampled_clock(30_005, 10_000, 30_005. / 64.));
        assert!(!sampled_clock(30_005, 30_005, 30_005. / 64.));
        assert!(!sampled_clock(30_005, 10_000, 30_005. / 32.));
        assert!(!sampled_clock(30_005, 10_000, f32::NAN));
        for phase in 0..3 {
            let ticks: Vec<_> = (1 + phase..=101).step_by(3).collect();
            let valid = |t: &[i32]| sampled_grid(t.iter().copied(), 1, 101);
            assert!(valid(&ticks));
            assert!(!valid(&ticks[1..]));
            assert!(!valid(&ticks[..ticks.len() - 1]));
            for k in [1, 9, 15, ticks.len() - 2] {
                let mut edited = ticks.clone();
                edited[k] = edited[k - 1];
                assert!(!valid(&edited));
                edited.remove(k);
                assert!(!valid(&edited));
            }
        }
        assert!(!sampled_grid([1, 4].into_iter(), 1, 4));
    }

    #[test]
    fn boss_events_use_parse_ticks_and_never_promote_missing_fields() {
        assert_eq!(BOSS_KILLED_MSG, 347);
        let full = BossNotice {
            handle: Some((2 << 14) | 1795),
            class: Some(30),
            killer: Some(0x00ff_ffff),
            game_time: Some(1941.390625),
        };
        let mut stamps = Vec::new();
        let data = full.encode_to_vec();
        stamp_boss_event(&mut stamps, 135684, &data);
        stamp_boss_event(&mut stamps, 135684, &data);
        assert_eq!(stamps, [(135684, true)]);
        stamp_boss_event(&mut stamps, 135684, &[0xff]);
        stamp_boss_event(&mut stamps, 135684, &data);
        assert_eq!(stamps, [(135684, false)]);
        let mut bad = vec![
            BossNotice { class: None, ..full.clone() },
            BossNotice { class: Some(0), ..full.clone() },
            BossNotice { killer: None, ..full.clone() },
            BossNotice { game_time: None, ..full.clone() },
            BossNotice { game_time: Some(f32::NAN), ..full.clone() },
        ];
        for handle in [None, Some(0), Some(0x3fff), Some(0x00ff_ffff), Some(u32::MAX)] {
            bad.push(BossNotice { handle, ..full.clone() });
        }
        for (i, notice) in bad.into_iter().enumerate() {
            stamp_boss_event(&mut stamps, 135685 + i as i32, &notice.encode_to_vec());
            assert!(!stamps.last().unwrap().1);
        }
        // Zero, when actually present, is a valid game-clock value.
        let zero = BossNotice { game_time: Some(0.), ..full };
        stamp_boss_event(&mut stamps, 135854, &zero.encode_to_vec());
        assert_eq!(stamps.last(), Some(&(135854, true)));
    }

    #[test]
    fn demo_window_bounds_are_inclusive_and_limit_prefix_and_storage() {
        assert_eq!(parse_window("1:1024").unwrap(), (1, 1024));
        assert_eq!(parse_window("16384:16384").unwrap(), (16384, 16384));
        for bad in ["", "12", ":4", "2:", "2:4:6", "-1:2", "+1:2", "0: 1", "3:2"] {
            assert!(parse_window(bad).is_err(), "{bad:?}");
        }
        for bad in ["0:0", "0:1", "1:1025", "16384:16385", "1:2147483648"] {
            assert!(parse_window(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn combat_reads_message_hp_without_requiring_effect_origin() {
        // Literal message 300: damage 27, victim 88, attacker 77, HP max 1500.
        let hit = [8, 27, 48, 88, 64, 77, 88, 220, 11];
        assert_eq!(
            combat_fields(300, &hit).unwrap(),
            Some((
                77,
                88,
                CombatKind::Damage {
                    damage: 27,
                    max_hp: 1500
                }
            ))
        );
        assert_eq!(combat_fields(300, &hit[..6]).unwrap(), None);
        assert_eq!(
            combat_fields(300, &[8, 27, 48, 88, 64, 77, 88, 0]).unwrap(),
            None
        );
        assert_eq!(
            combat_fields(300, &[8, 0, 48, 88, 64, 77, 88, 99]).unwrap(),
            None
        );
        assert!(combat_fields(300, &hit[..8]).is_err());
    }

    #[test]
    fn combat_requires_direct_distinct_indices_not_inflictors_or_handles() {
        assert_eq!(
            combat_fields(319, &[8, 88, 16, 11, 24, 77]).unwrap(),
            Some((77, 88, CombatKind::Kill))
        );
        assert_eq!(combat_fields(319, &[8, 88, 16, 77]).unwrap(), None);
        assert_eq!(combat_fields(319, &[8, 88, 24, 88]).unwrap(), None);
        assert_eq!(combat_fields(319, &[8, 88, 24, 205, 128, 1]).unwrap(), None);
    }

    #[test]
    fn combat_bounds_are_distinct_from_benchmark_bounds() {
        let path = Path::new("fixtures/no-such-demo.dem");
        for (start, end) in [(0, 1), (2, 5), (17, 16), (1, 7681)] {
            let err = scan_combat_window(path, start, end).err().unwrap();
            assert!(err.to_string().contains("120 seconds"));
        }
        let err = scan_combat_window(path, 16385, 24064).err().unwrap();
        assert!(err.to_string().contains("Opening"));
        assert!(parse_window("16385:24064").is_err());
    }

    pub(crate) fn sparse_frame(tick: i32) -> Frame {
        let players = [2u8, 12]
            .into_iter()
            .map(|slot| crate::match_state::Player {
                slot,
                controller_index: i32::from(slot),
                pawn_index: i32::from(slot) + 100,
                hero: u32::from(slot),
                team: if slot == 2 { 2 } else { 3 },
                name: format!("Player {slot}"),
                position: [0.; 3],
                velocity: [0.; 3],
                pitch: 0.,
                yaw: 0.,
                eye_angles: [0.; 2],
                body_yaw: 0.,
                hp: 100,
                max_hp: 100,
                respawn_secs: None,
                hidden: false,
                scale: 1.,
                pawn_handle: None,
                pawn_serial: None,
                scene_model: None,
                model_override: None,
                flags: Default::default(),
                animation: Default::default(),
                pose_recipe: None,
                soul_bag: None,
            })
            .collect();
        Frame {
            tick,
            players,
            effects: vec![],
            objectives: vec![],
            projectiles: vec![],
            world_props: vec![],
            links: vec![],
            native_particles: vec![],
            world_effects: vec![],
            pickups: vec![],
            urns: vec![],
            urn_return: None,
            rifts: vec![],
            match_time_secs: None,
        }
    }

    #[test]
    fn demo_window_requires_every_tick_exactly_once() {
        let mut frames = [sparse_frame(1), sparse_frame(2), sparse_frame(3)];
        assert!(complete_ticks(&frames, 1, 3));
        assert!(!complete_ticks(&frames[..2], 1, 3));
        frames[1].tick = 1;
        assert!(!complete_ticks(&frames, 1, 3));
    }

    #[test]
    fn cue_audit_accepts_stable_sparse_slots_but_not_an_absent_focus() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        frames[1].players.reverse();
        assert!(!full_roster(&frames[0]));
        assert_eq!(audit_slots(&frames, None).unwrap(), 0x802);
        assert_eq!(audit_slots(&frames, Some(1)).unwrap(), 0x802);
        assert!(audit_slots(&frames, Some(0)).is_err());
        assert!(audit_slots(&frames, Some(SLOT_COUNT)).is_err());
    }

    #[test]
    fn cue_audit_rejects_empty_missing_duplicate_changed_and_invalid_slots() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        for slot in [0, 2, 11, 13] {
            frames[1].players[1].slot = slot;
            assert!(audit_slots(&frames, None).is_err(), "slot {slot}");
        }
        frames[1].players.pop();
        assert!(audit_slots(&frames, None).is_err());
        frames[1].players.clear();
        assert!(audit_slots(&frames[1..], None).is_err());
    }

    #[test]
    fn cue_audit_rejects_unsupported_team_and_nonfinite_pose() {
        let mut frames = [sparse_frame(1), sparse_frame(2)];
        frames[1].players[0].team = 1;
        assert!(audit_slots(&frames, None).is_err());
        frames[1].players[0].team = 2;
        frames[1].players[0].position[2] = f32::NAN;
        assert!(audit_slots(&frames, None).is_err());
    }

    #[test]
    fn demo_window_rejects_non_demo_and_missing_file() {
        let path = Path::new("fixtures/missing-demo-window.dem");
        let err = replay_demo_window(path, "1:2").unwrap_err();
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(replay_demo_window(&path.with_extension("bin"), "1:2").is_err());
    }

    #[test]
    fn demo_scan_bounds_empty_ticks_but_propagates_truncation_in_range() {
        use haste::{demostream::ReadCmdError, valveprotos::common::EDemoCommands};
        use std::io::{Cursor, ErrorKind};

        // A sync tick at t2 followed by a missing packet body at t3.
        let mut bytes = b"PBDEMS2\0".to_vec();
        bytes.resize(16, 0);
        let sync = EDemoCommands::DemSyncTick as u8;
        bytes.extend([sync, 2, 0, EDemoCommands::DemPacket as u8, 3, 1]);
        let path = Path::new("fixtures/truncated.dem");
        let stream = || DemoFile::start_reading(Cursor::new(&bytes)).unwrap();
        scan_stream(path, stream(), 1, |_| true).expect("stop even without player frames");
        let err = scan_stream(path, stream(), 3, |_| true).expect_err("missing packet body");
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(matches!(
            err.downcast_ref::<ReadCmdError>(),
            Some(ReadCmdError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof
        ));
    }
}

// Prepend a synthetically empty SyncTick to one real outer tick. It makes
// Haste's first-command callback fire before the real cue without changing
// any game packet, identity or payload. Compare the sealed recorded frame.
#[cfg(test)]
mod seal_witness {
    use super::*;
    use crate::match_state::EffectKind;
    use haste::broadcast::BroadcastFile;
    use std::{io::Cursor, path::PathBuf};

    fn alternate_prefix(input: &[u8], target: i32) -> (Vec<u8>, Vec<u8>) {
        const HEADER: usize = 10;
        const SYNC: u8 = 3;
        let mut pos = 0usize;
        let mut insert = None;
        while pos + HEADER <= input.len() {
            let tick = i32::from_le_bytes(input[pos + 1..pos + 5].try_into().unwrap());
            let bytes = u32::from_le_bytes(input[pos + 6..pos + 10].try_into().unwrap()) as usize;
            if tick > target {
                break;
            }
            if tick == target && insert.is_none() {
                insert = Some(pos);
            }
            pos = pos.checked_add(HEADER + bytes).unwrap();
            assert!(pos <= input.len(), "recorded packet must be complete");
        }
        let at = insert.expect("target must begin in the packaged recording");
        let mut split = Vec::with_capacity(pos + HEADER);
        split.extend_from_slice(&input[..at]);
        split.push(SYNC);
        split.extend_from_slice(&target.to_le_bytes());
        split.extend_from_slice(&[0; 5]); // reserved byte and empty body length
        split.extend_from_slice(&input[at..pos]);
        (input[..pos].to_vec(), split)
    }

    type Projection = (
        i32,
        Vec<(u8, Option<u32>)>,
        Vec<(i32, Option<u8>, Option<String>)>,
    );

    fn capture(path: &Path, bytes: Vec<u8>, target: i32) -> Vec<Projection> {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let rows = Arc::clone(&captured);
        scan_stream(
            path,
            BroadcastFile::start_reading(Cursor::new(bytes)),
            target,
            move |frame| {
                if frame.tick + 1 >= target {
                    let roster = frame
                        .players
                        .iter()
                        .map(|p| (p.slot, p.pawn_serial))
                        .collect();
                    let ultimates = frame
                        .effects
                        .iter()
                        .filter(|e| e.kind == EffectKind::Ultimate)
                        .map(|e| (e.tick, e.slot, e.ability_name.as_deref().map(str::to_owned)))
                        .collect();
                    rows.lock().unwrap().push((frame.tick, roster, ultimates));
                }
                true
            },
        )
        .unwrap();
        Arc::try_unwrap(captured).unwrap().into_inner().unwrap()
    }

    #[test]
    fn recorded_ultimate_in_second_outer_command_stays_with_its_tick_and_eof() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        assert_eq!(
            std::fs::metadata(&path)
                .expect("packaged broadcast required")
                .len(),
            6_389_803,
            "fixture must match the pinned byte bound",
        );
        let bytes = std::fs::read(&path).expect("packaged broadcast required");
        let tick = 112_377;
        let (normal, split) = alternate_prefix(&bytes, tick);
        let a = capture(&path, normal, tick);
        let b = capture(&path, split, tick);
        assert_eq!(a, b);
        assert_eq!(b.iter().filter(|(t, _, _)| *t == tick).count(), 1);
        assert_eq!(
            b.iter()
                .flat_map(|(_, _, effects)| effects.iter())
                .filter(|(t, slot, name)| *t == tick && slot.is_some() && name.is_some())
                .count(),
            1,
            "a known recorded use must stay on the original tick, not on the next one",
        );
    }
}

#[cfg(test)]
mod preview_bounds {
    use super::validate_preview;

    #[test]
    fn read_ahead_does_not_increase_playable_window() {
        let start = 1;
        let end = 120 * 64;
        assert!(validate_preview(start, end, end + 1280).is_ok());
        assert!(validate_preview(start, end + 1, end + 1).is_err());
        assert!(validate_preview(start, end, end + 1281).is_err());
        assert!(validate_preview(start, end, end - 1).is_err());
        assert!(validate_preview(i32::MIN, i32::MAX, i32::MAX).is_err());
        assert!(validate_preview(i32::MAX - 14, i32::MAX, i32::MAX).is_ok());
    }
}
