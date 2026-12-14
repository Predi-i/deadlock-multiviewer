//! Opt-in inspect of actual flattened Ice Path panel fields. Does not create geometry.
use crate::ingest::source2::{
    demo_window::InspectionComplete,
    entities::{WorldOrigin, server_time, signed, unsigned},
    pickups::WorldPickups,
};
use anyhow::{Context as _, Result, ensure};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity, fkey_from_path},
    flattenedserializers::FlattenedSerializer,
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::common::{CnetMsgTick, EDemoCommands, NetMessages},
};
use prost::Message as _;
use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

const GAMERULES: u64 = fxhash::hash_bytes(b"CCitadelGameRulesProxy");
const SHAPE_CLASS: u64 = fxhash::hash_bytes(b"CCitadel_Ice_Path_Shard_Physics");
// These are leaf identifiers, not entity field keys. The flattened SendTables
// retain a send node (for example m_ShardDesc) that also contributes to the key.
const MODEL_ORDINAL: u64 = fkey_from_path(&["m_nModelID"]);
const VERTICES: u64 = fkey_from_path(&["m_vecPanelVertices"]);
const SIZE: u64 = fkey_from_path(&["m_vecPanelSize"]);
const THICKNESS: u64 = fkey_from_path(&["m_flThickness"]);
const WIDTH: u64 = fkey_from_path(&["m_flShardWidth"]);
const FORWARD: u64 = fkey_from_path(&["m_qForward"]);
const START: u64 = fkey_from_path(&["m_flStartTime"]);
const END: u64 = fkey_from_path(&["m_flEndTime"]);

#[derive(Debug)]
struct PanelEvidence {
    model_ordinal: Option<i32>,
    vertices: Vec<[f32; 3]>,
    size: [f32; 2],
    thickness: f32,
    width: f32,
    forward: Option<[f32; 3]>,
    start: f32,
    end: f32,
}

impl PanelEvidence {
    fn plausible(&self) -> bool {
        (3..=32).contains(&self.vertices.len())
            && self.vertices.iter().flatten().all(|p| p.is_finite())
            && self.size.into_iter().chain([self.thickness, self.width])
                .all(|s| s.is_finite() && s > 0.0)
            && self.start.is_finite() && self.end.is_finite() && self.end >= self.start
            && self.forward.is_none_or(|a| a.iter().all(|x| x.is_finite()))
            && has_noncollinear_vertices(&self.vertices)
    }
}

fn has_noncollinear_vertices(vertices: &[[f32; 3]]) -> bool {
    let Some((origin, rest)) = vertices.split_first() else { return false };
    let diff = |point: &[f32; 3]| std::array::from_fn::<_, 3, _>(|i|
        f64::from(point[i]) - f64::from(origin[i]));
    let norm2 = |v: [f64; 3]| v.into_iter().map(|x| x * x).sum::<f64>();
    let Some(a) = rest.iter().map(diff).find(|u| norm2(*u) > 0.) else { return false };
    rest.iter().map(diff).any(|b| {
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        norm2(c) > f64::EPSILON * norm2(a) * norm2(b)
    })
}

fn canonical_key(leaf: u64, node_hashes: impl IntoIterator<Item = u64>) -> u64 {
    match node_hashes.into_iter().reduce(fxhash::add_u64_to_hash) {
        Some(parent) => fxhash::add_u64_to_hash(parent, leaf),
        None => leaf,
    }
}

fn unique_key(keys: impl IntoIterator<Item = u64>) -> Option<u64> {
    let mut keys = keys.into_iter();
    let first = keys.next()?;
    keys.next().is_none().then_some(first)
}

fn field_key(serializer: &FlattenedSerializer, leaf: u64) -> Option<u64> {
    unique_key(serializer.fields.iter().filter(|f| f.var_name.hash == leaf).map(|field| {
        let nodes = field.send_node.iter().flat_map(|parts| parts.iter())
            .map_while(|part| part.as_ref().map(|symbol| symbol.hash));
        canonical_key(leaf, nodes)
    }))
}

#[derive(Clone, Copy, Debug)]
struct PanelKeys {
    model_ordinal: Option<u64>,
    vertices: u64,
    size: u64,
    thickness: u64,
    width: u64,
    forward: Option<u64>,
    start: u64,
    end: u64,
}

impl PanelKeys {
    fn from_serializer(serializer: &FlattenedSerializer) -> Option<Self> {
        let resolve = |leaf| field_key(serializer, leaf);
        Some(Self { model_ordinal: resolve(MODEL_ORDINAL), vertices: resolve(VERTICES)?,
            size: resolve(SIZE)?, thickness: resolve(THICKNESS)?, width: resolve(WIDTH)?,
            forward: resolve(FORWARD), start: resolve(START)?, end: resolve(END)? })
    }
}

fn element(array: u64, index: u32) -> u64 {
    fxhash::add_u64_to_hash(array, fxhash::add_u64_to_hash(0, u64::from(index)))
}

#[test]
fn flattened_fields_keep_canonical_send_node_and_reject_duplicate_leaf() {
    let array = canonical_key(VERTICES, [fkey_from_path(&["m_ShardDesc"])]);
    assert_eq!(array, fkey_from_path(&["m_ShardDesc", "m_vecPanelVertices"]));
    assert_ne!(element(array, 0), element(VERTICES, 0));
    assert_eq!(canonical_key(WIDTH, []), WIDTH);
    let alternative = canonical_key(VERTICES, [fkey_from_path(&["m_Other"]), fkey_from_path(&["m_Shared"])]);
    assert_eq!(alternative, fkey_from_path(&["m_Other", "m_Shared", "m_vecPanelVertices"]));
    assert_eq!(unique_key([array]), Some(array));
    assert_eq!(unique_key([array, alternative]), None);
}

#[derive(Debug)]
struct PartialFields {
    model: Option<i32>,
    count: Option<u32>,
    available_vertices: usize,
    size: Option<[f32; 2]>,
    width: Option<f32>,
    thickness: Option<f32>,
    start: Option<f32>,
    end: Option<f32>,
}

fn read_fields(entity: &Entity, keys: PanelKeys) -> (PartialFields, Option<PanelEvidence>) {
    let count = unsigned(entity, keys.vertices);
    let vertices: Vec<_> = (0..count.filter(|&n| n <= 32).unwrap_or(0))
        .filter_map(|i| entity.get_value::<[f32; 3]>(&element(keys.vertices, i))).collect();
    let partial = PartialFields {
        count,
        available_vertices: vertices.len(),
        model: keys.model_ordinal.and_then(|key| signed(entity, key)),
        size: entity.get_value(&keys.size),
        width: entity.get_value(&keys.width),
        thickness: entity.get_value(&keys.thickness),
        start: entity.get_value(&keys.start),
        end: entity.get_value(&keys.end),
    };
    let complete = (|| {
        if usize::try_from(partial.count?).ok()? != partial.available_vertices {
            return None;
        }
        let result = PanelEvidence {
            model_ordinal: partial.model,
            vertices,
            size: partial.size?,
            width: partial.width?,
            thickness: partial.thickness?,
            forward: keys.forward.and_then(|key| entity.get_value(&key)),
            start: partial.start?,
            end: partial.end?,
        };
        result.plausible().then_some(result)
    })();
    (partial, complete)
}

#[test]
fn plausible_panel_rejects_nonfinite_duplicate_collinear_and_inverted_interval() {
    for vertices in [
        vec![[10., 11., 2.], [16., 11., 2.], [11., 17., 2.]],
        vec![[40., 16., 3.], [55., 24., 3.], [43., 25., 3.], [35., 23., 3.]],
    ] {
        let mut panel = PanelEvidence {
            model_ordinal: None, vertices, size: [12., 8.], thickness: 1.0,
            width: 7.0, forward: Some([0.; 3]), start: 5.0, end: 9.0,
        };
        assert!(panel.plausible());
        panel.end = 1.0;
        assert!(!panel.plausible());
        panel.end = 9.0;
        panel.vertices[0][1] = f32::NAN;
        assert!(!panel.plausible());
        panel.vertices.fill([4., 5., 6.]);
        assert!(!panel.plausible());
        panel.vertices = vec![[1., 1., 1.], [2., 2., 2.], [3., 3., 3.]];
        assert!(!panel.plausible());
    }
}

#[derive(Debug)]
struct ClockWitness {
    net: Option<(i32, u32)>,
    game_rules: Option<(i32, u32)>,
    pause_start: Option<i32>,
    interval: f32,
    seconds: Option<f32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DeadlinePhase {
    Before,
    Active,
    Expired,
}

fn phase_at(now: Option<f32>, start: f32, end: f32) -> Option<DeadlinePhase> {
    let now = now.filter(|value| value.is_finite())?;
    if !start.is_finite() || !end.is_finite() || start >= end {
        return None;
    }
    Some(if now < start {
        DeadlinePhase::Before
    } else if now < end {
        DeadlinePhase::Active
    } else {
        DeadlinePhase::Expired
    })
}

#[test]
fn ice_panel_clock_boundaries_are_half_open_and_unknown_is_not_expired() {
    assert_eq!(phase_at(Some(4.99), 5., 23.), Some(DeadlinePhase::Before));
    assert_eq!(phase_at(Some(5.), 5., 23.), Some(DeadlinePhase::Active));
    assert_eq!(phase_at(Some(22.99), 5., 23.), Some(DeadlinePhase::Active));
    assert_eq!(phase_at(Some(23.), 5., 23.), Some(DeadlinePhase::Expired));
    assert_eq!(phase_at(None, 5., 23.), None);
    assert_eq!(phase_at(Some(f32::NAN), 5., 23.), None);
    assert_eq!(phase_at(Some(5.), 5., 5.), None);
}

#[derive(Copy, Clone, Debug)]
struct BoundarySample {
    demo_tick: i32,
    net_tick: u32,
    now: f32,
    same_visible_lifetime: bool,
}

#[derive(Default, Debug)]
struct IntervalWitness {
    before: Option<BoundarySample>,
    first_active: Option<BoundarySample>,
    last_active: Option<BoundarySample>,
    first_expired: Option<BoundarySample>,
}

impl IntervalWitness {
    fn observe(&mut self, phase: DeadlinePhase, stamp: BoundarySample) {
        match phase {
            DeadlinePhase::Before if stamp.same_visible_lifetime => {
                self.before.get_or_insert(stamp);
            }
            DeadlinePhase::Active if stamp.same_visible_lifetime => {
                self.first_active.get_or_insert(stamp);
                self.last_active = Some(stamp);
            }
            DeadlinePhase::Expired => {
                self.first_expired.get_or_insert(stamp);
            }
            _ => {}
        }
    }

    fn proved(&self) -> bool {
        let (Some(a), Some(b), Some(c), Some(d)) =
            (self.before, self.first_active, self.last_active, self.first_expired)
        else { return false; };
        a.demo_tick < b.demo_tick && b.demo_tick <= c.demo_tick && c.demo_tick < d.demo_tick
            && a.net_tick < b.net_tick && b.net_tick <= c.net_tick && c.net_tick < d.net_tick
            && a.now < b.now && b.now <= c.now && c.now < d.now
    }
}

#[derive(Default)]
struct PanelClock {
    net: Option<(i32, u32)>,
    gamerules: WorldPickups,
    game_rules_id: Option<(i32, u32)>,
    // Observations from the end of the exact demo update. These are independent of
    // CREATE; in particular a panel can be transmitted before its server interval.
    at_first_shape: BTreeMap<(i32, u32), ClockWitness>,
    terminal: Vec<(i32, i32, u32, &'static str)>,
    visible: BTreeMap<i32, u32>,
    // Test only: never attribute observations after a visibility cut to the
    // first complete descriptor, even on a same-serial re-entry.
    followed: BTreeMap<(i32, u32), IntervalWitness>,
    prove_interval: bool,
}

struct Probe {
    from: i32,
    through: i32,
    snapshot: bool,
    saw_end: bool,
    observations: usize,
    keys: Option<PanelKeys>,
    roles: BTreeMap<u8, usize>,
    partial: BTreeMap<(i32, u32), (i32, PartialFields)>,
    panels: BTreeMap<(i32, u32), (i32, PanelEvidence)>,
    clock: PanelClock,
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
        if header.tick > self.through {
            return Err(anyhow::Error::msg(InspectionComplete));
        }
        self.snapshot |= header.tick == self.from && header.cmd == EDemoCommands::DemFullPacket;
        self.saw_end |= header.tick == self.through;
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if kind == NetMessages::NetTick as u32
            && let Ok(message) = CnetMsgTick::decode(data)
            && let Some(tick) = message.tick
        {
            self.clock.net = Some((ctx.tick(), tick));
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        if self.clock.game_rules_id.is_some_and(|(current, _)| current == index) {
            self.clock.game_rules_id = None;
            self.clock.gamerules.remove(index);
        }
        if let Some(serial) = self.clock.visible.remove(&index) {
            self.clock.terminal.push((ctx.tick(), index, serial, "pvs-leave"));
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if (!self.clock.prove_interval || self.panels.is_empty())
            && self.panels.values().all(|(seen, _)| *seen != tick)
        {
            return Ok(());
        }
        let game_rules = self.clock.game_rules_id;
        let rules = ctx.entities().and_then(|entities| {
            self.clock.gamerules.game_clock_params(|index| {
                let (rule_index, expected) = game_rules?;
                entities.get(&index).filter(|entity| {
                    rule_index == index && entity.serial() == expected && entity.serializer_name_heq(GAMERULES)
                })
            })
        });
        let interval = ctx.tick_interval();
        let net = self.clock.net;
        let seconds = server_time(tick, net.map(|n| n.0), net.map(|n| n.1), interval, rules);
        for (&key, &(seen, ref panel)) in &self.panels {
            if seen == tick && self.clock.visible.get(&key.0) == Some(&key.1) {
                self.clock.at_first_shape.insert(key, ClockWitness {
                    net, game_rules, pause_start: rules.and_then(|rules| rules.2), interval, seconds,
                });
            }
            if !self.clock.prove_interval || rules.is_none() {
                continue;
            }
            let (Some((_, net_tick)), Some(now), Some(phase)) =
                (net, seconds, phase_at(seconds, panel.start, panel.end))
            else { continue; };
            let terminal = self.clock.terminal.iter().any(|&(cut, index, serial, _)| {
                (index, serial) == key && (seen..=tick).contains(&cut)
            });
            let Some(keys) = self.keys else { continue; };
            let same_visible_lifetime = !terminal
                && self.clock.visible.get(&key.0) == Some(&key.1)
                && ctx.entities().and_then(|entities| entities.get(&key.0)).is_some_and(|entity| {
                    entity.serial() == key.1 && entity.serializer_name_heq(SHAPE_CLASS)
                        && entity.get_value::<f32>(&keys.start) == Some(panel.start)
                        && entity.get_value::<f32>(&keys.end) == Some(panel.end)
                });
            // After a cut, advancing the server clock may prove that the *old
            // schedule* has elapsed. It does not show the old actor drawable.
            if same_visible_lifetime || terminal && phase == DeadlinePhase::Expired {
                self.clock.followed.entry(key).or_default().observe(phase, BoundarySample {
                    demo_tick: tick, net_tick, now, same_visible_lifetime,
                });
            }
        }
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        let tick = ctx.tick();
        if entity.serializer_name_heq(GAMERULES) {
            let identity = (entity.index(), entity.serial());
            if delta == DeltaHeader::CREATE {
                self.clock.game_rules_id = Some(identity);
                self.clock.gamerules.enter(tick, entity, WorldOrigin::default());
            } else if delta == DeltaHeader::DELETE && self.clock.game_rules_id == Some(identity) {
                self.clock.game_rules_id = None;
                self.clock.gamerules.remove(identity.0);
            }
        }
        if !(self.from..=self.through).contains(&tick) || !entity.serializer_name_heq(SHAPE_CLASS) {
            return Ok(());
        }
        self.observations += 1;
        let role = if delta == DeltaHeader::CREATE { 2 } else if delta == DeltaHeader::DELETE { 3 } else { 0 };
        *self.roles.entry(role).or_default() += 1;
        let index = entity.index();
        let serial = entity.serial();
        if delta == DeltaHeader::CREATE {
            if let Some(stale) = self.clock.visible.insert(index, serial) && stale != serial {
                self.clock.terminal.push((tick, index, stale, "replaced-serial"));
            }
        }
        if delta == DeltaHeader::DELETE && self.clock.visible.get(&index) == Some(&serial) {
            self.clock.visible.remove(&index);
            self.clock.terminal.push((tick, index, serial, "delete"));
        }
        if delta == DeltaHeader::DELETE || self.panels.len() >= 16 {
            return Ok(());
        }
        let key = (entity.index(), entity.serial());
        if self.panels.contains_key(&key) { return Ok(()); }
        if self.keys.is_none() {
            self.keys = PanelKeys::from_serializer(entity.serializer());
        }
        let Some(keys) = self.keys else { return Ok(()) };
        let (partial, panel) = read_fields(entity, keys);
        if self.partial.len() < 16 {
            self.partial.entry(key).or_insert((tick, partial));
        }
        if let Some(panel) = panel {
            self.panels.insert(key, (tick, panel));
        }
        Ok(())
    }
}

fn scan(path: &Path, from: i32, through: i32, prove_interval: bool) -> Result<Probe> {
    ensure!(from > 0 && through >= from && through - from <= 3_839);
    let stream = DemoFile::start_reading(BufReader::new(File::open(path)?))?;
    let mut probe = Probe { from, through, snapshot: false, saw_end: false,
        observations: 0, keys: None, roles: BTreeMap::new(), partial: BTreeMap::new(), panels: BTreeMap::new(), clock: PanelClock { prove_interval, ..PanelClock::default() } };
    {
        let mut parser = Parser::from_stream_with_visitor(stream, &mut probe)?;
        parser.run_to_tick(from).context("decode known seek snapshot")?;
        ensure!(parser.context().tick() == from && parser.context().entities().is_some(),
            "Snapshot did not initialize a decoded entity table at {from}");
        match parser.run_to_end() {
            Err(error) if error.is::<InspectionComplete>() => {}
            other => other.context("decode bounded Ice Path entity deltas")?,
        }
    }
    ensure!(probe.snapshot && probe.saw_end, "Incomplete replay window {from}..={through}");
    Ok(probe)
}

#[test]
#[ignore = "opt-in after indexing real Ice Path cue and existing FullPacket"]
fn inspect_ice_path_panel_values_in_confirmed_cue_window() -> Result<()> {
    let path = std::env::var("DM_ICE_PATH_WITNESS_DEM")?;
    let from = std::env::var("DM_ICE_PATH_WITNESS_FROM")?.parse()?;
    let through = std::env::var("DM_ICE_PATH_WITNESS_THROUGH")?.parse()?;
    let prove_interval = std::env::var("DM_ICE_PATH_WITNESS_INTERVAL").as_deref() == Ok("1");
    let evidence = scan(Path::new(&path), from, through, prove_interval)?;
    eprintln!("Ice Path entity observations={} resolved={:?} categories={:?} firstFields={:?}",
        evidence.observations, evidence.keys, evidence.roles, evidence.partial);
    for ((index, serial), (tick, panel)) in &evidence.panels {
        eprintln!("Ice Path index={index} serial={serial} tick={tick} ordinal={:?} panel={panel:?}", panel.model_ordinal);
    }
    for (&(index, serial), &(tick, ref panel)) in &evidence.panels {
        if let Some(clock) = evidence.clock.at_first_shape.get(&(index, serial)) {
            let since_start = clock.seconds.map(|now| now - panel.start);
            let visible_window = clock.seconds.map(|now| panel.start <= now && now < panel.end);
            eprintln!("Ice Path clock index={index} serial={serial} demo={tick} net={:?} game_rules={:?} pause={:?} step={} server={:?} since_start={since_start:?} inside={visible_window:?}",
                clock.net, clock.game_rules, clock.pause_start, clock.interval, clock.seconds);
        } else {
            eprintln!("Ice Path clock index={index} serial={serial} demo={tick}: no same-update sample");
        }
    }
    eprintln!("Ice Path visible retirement events {:?}", evidence.clock.terminal);
    if prove_interval {
        let mut proven = 0;
        for (key, interval) in &evidence.clock.followed {
            let passed = interval.proved();
            let visible_at_scheduled_end = interval.first_expired
                .is_some_and(|sample| sample.same_visible_lifetime);
            proven += usize::from(passed);
            eprintln!("Ice Path interval full={key:?} ordered={passed} visible_at_scheduled_end={visible_at_scheduled_end} {interval:?}");
        }
        ensure!(proven > 0, "No same-visible-lifetime before/active/end ordering with exact server time in this window");
    }
    ensure!(!evidence.panels.is_empty(), "No observed complete panel in candidate interval; a particle is not panel geometry.");
    Ok(())
}
