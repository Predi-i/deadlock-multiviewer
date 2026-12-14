//! Test-only attribution of Standard Bearer to the recorded copier. The
//! named use packet doesn't carry an ability entity handle: prove a unique
//! current stolen binding at arrival, then reject same-tick retirement.
use super::*;

const START: i32 = 4353;
const ANCHOR_TICK: i32 = 4361;
const THROUGH: i32 = 17018;
const USE_PACKET: u32 = 365;
const KEY: &[u8] = b"ability_ratking_standard_bearer";
const TOKEN: u32 = 1_627_989_937;
const RAW_SLOT: u32 = 6;
const ABILITY_INDEX: i32 = 3044;
const ABILITY_SERIAL: u32 = 370;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Use {
    player: Option<u32>,
    caster: Option<u32>,
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let (&part, rest) = bytes.split_first()?;
        *bytes = rest;
        if shift == 63 && part > 1 {
            return None;
        }
        value |= u64::from(part & 0x7f) << shift;
        if part < 0x80 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let value = bytes.get(..len)?;
    *bytes = &bytes[len..];
    Some(value)
}

// Fixture decode of the pinned schema's three fields. Never use player as a
// caster fallback, or last-wins semantics for contradicting scalar fields.
fn exact_use(mut bytes: &[u8]) -> Option<Use> {
    let mut decoded = Use::default();
    let mut name = None;
    while !bytes.is_empty() {
        let key = varint(&mut bytes)?;
        let field = key >> 3;
        let wire = key & 7;
        if !(1..=0x1fff_ffff).contains(&field) {
            return None;
        }
        match (field, wire) {
            (1 | 2, 0) => {
                let handle = u32::try_from(varint(&mut bytes)?).ok()?;
                let dest = if field == 1 {
                    &mut decoded.player
                } else {
                    &mut decoded.caster
                };
                if dest.replace(handle).is_some() {
                    return None;
                }
            }
            (3, 2) => {
                let len = usize::try_from(varint(&mut bytes)?).ok()?;
                if name.replace(take(&mut bytes, len)?).is_some() {
                    return None;
                }
            }
            (1..=3, _) => return None,
            (_, 0) => {
                varint(&mut bytes)?;
            }
            (_, 1) => {
                take(&mut bytes, 8)?;
            }
            (_, 2) => {
                let len = usize::try_from(varint(&mut bytes)?).ok()?;
                take(&mut bytes, len)?;
            }
            (_, 5) => {
                take(&mut bytes, 4)?;
            }
            _ => return None,
        }
    }
    (name == Some(KEY)).then_some(decoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    controller: (i32, u32),
    pawn: (i32, u32),
    ability: (i32, u32),
}

impl Stamp {
    fn indexes(self) -> [i32; 3] {
        [self.controller.0, self.pawn.0, self.ability.0]
    }
}

fn closes_tick(previous: i32, now: i32) -> bool {
    previous < now && (START..=THROUGH).contains(&previous)
}

fn preserved(
    anchor: Stamp,
    arrival: Option<Stamp>,
    settled: Option<Stamp>,
    retired: &BTreeSet<i32>,
) -> bool {
    arrival == Some(anchor)
        && settled == Some(anchor)
        && anchor
            .indexes()
            .iter()
            .all(|index| !retired.contains(index))
}

struct UseReader {
    audit: Audit,
    anchor: Option<Stamp>,
    active_tick: i32,
    last_settled: Option<i32>,
    retired: BTreeSet<i32>,
    pending: Vec<Option<Stamp>>,
    raw_key: u32,
    raw_subject: u32,
    unknown_caster: u32,
    exact_ticks: BTreeSet<i32>,
}

impl UseReader {
    fn stamp(&self, context: &Context) -> Option<Stamp> {
        let entities = context.entities()?;
        let mut owners = self
            .audit
            .controllers
            .iter()
            .filter_map(|&idx| self.audit.live_at(entities, idx))
            .filter(|controller| unsigned(controller, HERO_PAWN) == Some(SUBJECT));
        let controller = owners.next()?;
        if owners.next().is_some() {
            return None;
        }
        let row = self.audit.actor(entities, controller)?;
        let abilities = row.abilities.as_ref()?;
        let mut slots = SlotBindings::new();
        let mut token_bindings = BTreeSet::new();
        for a in abilities.iter().flatten() {
            if a.token == Some(TOKEN) {
                token_bindings.insert((a.slot_wire?, a.identity.index, a.identity.serial));
            }
            if let Some(slot) = a.slot_wire {
                slots.entry(slot).or_default().insert((
                    a.identity.index,
                    a.identity.serial,
                    a.token,
                ));
            }
        }
        // The packet only says a name, not which ability entity. A duplicated
        // live token in an unrelated slot is ambiguous, not a match.
        if token_bindings.len() != 1 {
            return None;
        }
        let &(slot, index, serial) = token_bindings.first()?;
        if slot != RAW_SLOT
            || !unique_copied_pairs(&stolen(controller)?, &slots)
                .contains(&(slot, index, serial, TOKEN))
        {
            return None;
        }
        Some(Stamp {
            controller: (row.controller.index, row.controller.serial),
            pawn: (row.pawn.index, row.pawn.serial),
            ability: (index, serial),
        })
    }

    fn begin_cmd(&mut self, tick: i32, context: &Context) {
        if tick == self.active_tick {
            return;
        }
        let previous = self.active_tick;
        // Haste's on_tick_end follows the first command with a new tick,
        // not necessarily the final command on that tick. on_cmd receives
        // the new clock but the entity store still holds the previous tick,
        // before any payload from this new command has been applied.
        if closes_tick(previous, tick) {
            self.last_settled = Some(previous);
            if previous == ANCHOR_TICK {
                self.anchor = self.stamp(context).filter(|stamp| {
                    stamp.ability == (ABILITY_INDEX, ABILITY_SERIAL)
                        && stamp
                            .indexes()
                            .iter()
                            .all(|index| !self.retired.contains(index))
                });
            } else if previous > ANCHOR_TICK && !self.pending.is_empty() {
                if let Some(anchor) = self.anchor {
                    let settled = self.stamp(context);
                    if self
                        .pending
                        .iter()
                        .any(|&p| preserved(anchor, p, settled, &self.retired))
                    {
                        self.exact_ticks.insert(previous);
                    }
                }
            }
        } else if tick < previous {
            self.anchor = None;
        }
        self.active_tick = tick;
        // On rewind or unobserved tail no packet is confirmed by a later
        // entity state from a different cursor window.
        self.pending.clear();
        self.retired.clear();
    }

    fn retire(&mut self, index: i32) {
        if (START..=THROUGH).contains(&self.active_tick) {
            self.retired.insert(index);
        }
    }
}

impl Visitor for &mut UseReader {
    fn on_cmd(&mut self, context: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.begin_cmd(header.tick, context);
        (&mut self.audit).on_cmd(context, header, data)
    }

    fn on_entity(&mut self, context: &Context, change: DeltaHeader, e: &Entity) -> Result<()> {
        if change == DeltaHeader::DELETE
            || (change == DeltaHeader::CREATE && self.audit.live.contains_key(&e.index()))
        {
            self.retire(e.index());
        }
        (&mut self.audit).on_entity(context, change, e)
    }

    fn on_entity_leave(&mut self, context: &Context, index: i32) -> Result<()> {
        self.retire(index);
        (&mut self.audit).on_entity_leave(context, index)
    }

    fn on_packet(&mut self, context: &Context, id: u32, data: &[u8]) -> Result<()> {
        let tick = context.tick();
        if id != USE_PACKET || !(START..=THROUGH).contains(&tick) {
            return Ok(());
        }
        let Some(packet) = exact_use(data) else {
            return Ok(());
        };
        // A candidate must belong to the exact outer command timeline.
        if self.active_tick != tick {
            return Ok(());
        }
        self.raw_key += 1;
        if !packet
            .caster
            .is_some_and(|h| (0x4000..0x00ff_ffff).contains(&h))
        {
            self.unknown_caster += 1;
        }
        if packet.caster == Some(SUBJECT) {
            self.raw_subject += 1;
            // Record the actual point of the packet, not only end-of-tick
            // state. Leave/create barriers disqualify even the same wire alias.
            if self.pending.len() < 64 {
                let arrival = self.stamp(context);
                self.pending.push(arrival);
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "mounted 130448715; read-only first 32 MiB/through tick 17018, no witness is not no use"]
fn recorded_standard_bearer_owner_bound_use() -> Result<()> {
    let input = std::env::var_os("DM_COPY_STATUS_REPLAY")
        .context("set DM_COPY_STATUS_REPLAY to the pinned 130448715.dem fixture")?;
    let path = Path::new(&input);
    anyhow::ensure!(
        path.file_name().and_then(|n| n.to_str()) == Some("130448715.dem"),
        "expected pinned replay fixture"
    );
    let file = File::open(path)?;
    let len = file.metadata()?.len().min(INPUT_LIMIT);
    let rdr = BufReader::new(Prefix {
        inner: file,
        pos: 0,
        len,
    });
    let mut observer = UseReader {
        audit: Audit {
            first: START,
            last: THROUGH,
            live: HashMap::new(),
            controllers: BTreeSet::new(),
            rules: BTreeSet::new(),
            net: None,
            frames: Vec::new(),
        },
        anchor: None,
        active_tick: -1,
        last_settled: None,
        retired: BTreeSet::new(),
        pending: Vec::new(),
        raw_key: 0,
        raw_subject: 0,
        unknown_caster: 0,
        exact_ticks: BTreeSet::new(),
    };
    let result = Parser::from_stream_with_visitor(DemoFile::start_reading(rdr)?, &mut observer)?
        .run_to_end();
    let reached_tick_cap = match result {
        Err(err) if err.is::<End>() => true,
        other => {
            other.context("bounded Standard Bearer source parse; no witness can be inferred from a failed parse")?;
            false
        }
    };
    anyhow::ensure!(
        observer.anchor.is_some(),
        "known copy binding at 4361 could not be restamped"
    );
    let result = if observer.exact_ticks.is_empty() {
        "no owner-bound witness in this bounded prefix; not evidence of no use"
    } else {
        "owner-bound named use packet observed; not viewer or alert proof"
    };
    eprintln!(
        "copied_use.result={result}; first={START} last_settled={:?} tick_cap_reached={reached_tick_cap} byte_cap={len} raw_key={} raw_explicit_subject={} unknown_caster={} unresolved_tail={} exact_ticks={:?}",
        observer.last_settled, observer.raw_key, observer.raw_subject, observer.unknown_caster, observer.pending.len(), observer.exact_ticks,
    );
    Ok(())
}

#[test]
fn copied_use_decodes_exact_key_and_never_uses_player_as_caster() {
    fn field(packet: &mut Vec<u8>, tag: u8, mut value: u32) {
        packet.push(tag << 3);
        while value >= 128 {
            packet.push((value as u8 & 0x7f) | 0x80);
            value >>= 7;
        }
        packet.push(value as u8);
    }
    let mut packet = vec![3 << 3 | 2, KEY.len() as u8];
    packet.extend_from_slice(KEY);
    field(&mut packet, 1, SUBJECT);
    assert_eq!(
        exact_use(&packet),
        Some(Use {
            player: Some(SUBJECT),
            caster: None
        })
    );
    field(&mut packet, 2, SUBJECT);
    assert_eq!(exact_use(&packet).and_then(|m| m.caster), Some(SUBJECT));
    field(&mut packet, 2, SUBJECT + 1);
    assert_eq!(exact_use(&packet), None);
    assert_eq!(exact_use(&[0x1a, KEY.len() as u8]), None);
}

#[test]
fn copied_use_revokes_same_wire_alias_and_same_tick_departure() {
    let a = Stamp {
        controller: (4, 1018),
        pawn: (5, 1016),
        ability: (ABILITY_INDEX, ABILITY_SERIAL),
    };
    let unchanged = BTreeSet::new();
    assert!(preserved(a, Some(a), Some(a), &unchanged));
    assert!(!preserved(
        a,
        Some(a),
        Some(Stamp {
            pawn: (5, 2040),
            ..a
        }),
        &unchanged
    ));
    assert!(!preserved(
        a,
        Some(a),
        Some(Stamp {
            ability: (ABILITY_INDEX, ABILITY_SERIAL + 1024),
            ..a
        }),
        &unchanged
    ));
    assert!(!preserved(a, None, Some(a), &unchanged));
    assert!(!preserved(a, Some(a), Some(a), &BTreeSet::from([5])));
}

#[test]
fn copied_use_waits_out_same_tick_outer_commands() {
    assert!(!closes_tick(4380, 4380));
    assert!(!closes_tick(4380, 4361));
    assert!(closes_tick(4380, 4381));
    assert!(closes_tick(THROUGH, THROUGH + 1));
    assert!(!closes_tick(THROUGH + 1, THROUGH + 2));
}
