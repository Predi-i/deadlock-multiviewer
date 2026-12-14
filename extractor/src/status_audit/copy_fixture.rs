//! One bounded real copied-ability window. Authoring/schema alone can't
//! prove a copied token reached the player's current slot.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod standard_bearer;

const FIRST: i32 = 4353;
const LAST: i32 = 4421;
const SUBJECT: u32 = 5_177_413;
const COPY_CAST_TOKEN: u32 = 191_022_746;
const SIPHON_OWNER: u32 = 7_946_308;
const SIPHON_TOKEN: u32 = 4_072_270_083;
const SIPHON_SAMPLES: [i32; 9] = [2413, 2414, 2415, 2723, 2724, 4193, 4194, 4195, 4344];

#[derive(Default)]
struct Seen {
    subject_ticks: usize,
    known_pairs: usize,
    identities: BTreeSet<(i32, u32, i32, u32)>,
    all_slots: BTreeMap<(u32, u32), BTreeSet<(i32, u32)>>,
    matches: BTreeSet<(i32, u32, i32, u32, u32)>,
    baseline_known_frames: usize,
    baseline_matches: BTreeSet<(u32, i32, u32, u32)>,
    unresolved_pair_frames: usize,
    ambiguous: BTreeSet<(i32, u32)>,
    siphon_samples: usize,
}
struct CopyReader {
    audit: Audit,
    seen: Seen,
}

fn stolen(controller: &Entity) -> Option<Vec<(u32, u32)>> {
    let path = global("m_vecStolenAbilities");
    let len = unsigned(controller, path).filter(|n| *n <= 32)?;
    (0..len)
        .map(|i| {
            let child =
                |leaf: &[u8]| fxhash::add_u64_to_hash(at(path, i), fxhash::hash_bytes(leaf));
            Some((
                unsigned(controller, child(b"m_ItemSlotType"))?,
                unsigned(controller, child(b"m_StolenAbilityID"))?,
            ))
        })
        .collect()
}
type SlotBindings = BTreeMap<u32, BTreeSet<(i32, u32, Option<u32>)>>;

// Both fields use EAbilitySlots_t, despite m_ItemSlotType's name. Require
// agreement on raw slot and token. A token match in a different slot, or a
// conflicting slot claim from either list, cannot prove this binding.
fn unique_copied_pairs(pairs: &[(u32, u32)], slots: &SlotBindings) -> Vec<(u32, i32, u32, u32)> {
    let mut policy = BTreeMap::<u32, BTreeSet<u32>>::new();
    for &(slot, token) in pairs {
        if token != 0 {
            policy.entry(slot).or_default().insert(token);
        }
    }
    policy
        .into_iter()
        .filter_map(|(slot, tokens)| {
            let bindings = slots.get(&slot)?;
            if tokens.len() != 1 || bindings.len() != 1 {
                return None;
            }
            let &(index, serial, token) = bindings.first()?;
            let token = token?;
            (token != COPY_CAST_TOKEN && tokens.contains(&token))
                .then_some((slot, index, serial, token))
        })
        .collect()
}

impl Visitor for &mut CopyReader {
    fn on_cmd(&mut self, context: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        (&mut self.audit).on_cmd(context, header, data)
    }
    fn on_entity(&mut self, context: &Context, change: DeltaHeader, e: &Entity) -> Result<()> {
        (&mut self.audit).on_entity(context, change, e)
    }
    fn on_entity_leave(&mut self, context: &Context, idx: i32) -> Result<()> {
        (&mut self.audit).on_entity_leave(context, idx)
    }
    fn on_tick_end(&mut self, context: &Context) -> Result<()> {
        (&mut self.audit).on_tick_end(context)?;
        let tick = context.tick();
        if SIPHON_SAMPLES.contains(&tick) {
            if let Some(entities) = context.entities() {
                let owner = self
                    .audit
                    .controllers
                    .iter()
                    .filter_map(|&idx| self.audit.live_at(entities, idx))
                    .filter_map(|controller| self.audit.actor(entities, controller))
                    .find(|row| row.wire_owner == SIPHON_OWNER);
                if let Some(row) = owner {
                    let exact = row
                        .abilities
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|a| a.token == Some(SIPHON_TOKEN))
                        .collect::<Vec<_>>();
                    if let [a] = exact.as_slice() {
                        if let Some(authority) = self
                            .audit
                            .live_at(entities, a.identity.index)
                            .filter(|e| e.serial() == a.identity.serial)
                        {
                            let raw = |key| float(authority, fkey_from_path(&[key]));
                            let bits =
                                unsigned(authority, fkey_from_path(&["m_enActiveReasonBits"]));
                            let toggled =
                                authority.get_value::<bool>(&fkey_from_path(&["m_bToggleState"]));
                            let start = raw("m_flCastCompletedTime");
                            let deadlines: Vec<_> = (0..8)
                                .map(|i| {
                                    float(
                                        authority,
                                        at(fkey_from_path(&["m_flActiveWindowDeadlines"]), i),
                                    )
                                })
                                .collect();
                            self.seen.siphon_samples += 1;
                            eprintln!(
                                "siphon.raw_tick={tick} observed_cast_completed={start:?} active_bits={bits:?} toggle={toggled:?} deadlines={deadlines:?}"
                            );
                        }
                    }
                }
            }
        }
        if !(FIRST..=LAST).contains(&tick) {
            return Ok(());
        }
        let Some(entities) = context.entities() else {
            return Ok(());
        };
        let Some(frame) = self.audit.frames.last().filter(|f| f.tick == tick) else {
            return Ok(());
        };
        let Some(row) = frame.actors.iter().find(|row| row.wire_owner == SUBJECT) else {
            return Ok(());
        };
        self.seen.subject_ticks += 1;
        self.seen.identities.insert((
            row.controller.index,
            row.controller.serial,
            row.pawn.index,
            row.pawn.serial,
        ));
        let Some(controller) = self
            .audit
            .live_at(entities, row.controller.index)
            .filter(|e| e.serial() == row.controller.serial)
        else {
            return Ok(());
        };
        let slots: SlotBindings = row
            .abilities
            .as_ref()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|a| {
                let word = a.slot_wire?;
                Some((word, (a.identity.index, a.identity.serial, a.token)))
            })
            .fold(BTreeMap::new(), |mut map, (slot, identity)| {
                map.entry(slot)
                    .or_insert_with(BTreeSet::new)
                    .insert(identity);
                map
            });
        for (&slot, bound) in &slots {
            if bound.len() > 1 {
                self.seen.ambiguous.insert((tick, slot));
                continue;
            }
            if let Some(&(index, serial, Some(token))) = bound.first() {
                self.seen
                    .all_slots
                    .entry((slot, token))
                    .or_default()
                    .insert((index, serial));
            }
        }
        let Some(pairs) = stolen(controller) else {
            return Ok(());
        };
        self.seen.known_pairs += pairs.len();
        let matched = unique_copied_pairs(&pairs, &slots);
        if !pairs.is_empty() && matched.is_empty() {
            self.seen.unresolved_pair_frames += 1;
        }
        if tick < 4357 {
            self.seen.baseline_known_frames += 1;
            self.seen.baseline_matches.extend(matched);
        } else {
            self.seen.matches.extend(
                matched
                    .into_iter()
                    .map(|(slot, index, serial, token)| (tick, slot, index, serial, token)),
            );
        }
        Ok(())
    }
}

#[test]
fn copied_pair_requires_unique_matching_slot_and_exact_token() {
    let same = (91, 1016, Some(1234));
    let alias = (91, 2040, Some(1234));
    let known = BTreeMap::from([
        (6, BTreeSet::from([same, same])),
        (2, BTreeSet::from([alias])),
    ]);
    assert_eq!(
        unique_copied_pairs(&[(6, 1234), (6, 1234)], &known),
        [(6, 91, 1016, 1234)]
    );
    assert!(
        unique_copied_pairs(&[(4, 1234)], &known).is_empty(),
        "token in another slot isn't enough"
    );
    assert!(
        unique_copied_pairs(&[(6, 1234), (6, 4444)], &known).is_empty(),
        "conflicting policy"
    );
    let ambiguous = BTreeMap::from([(6, BTreeSet::from([same, alias]))]);
    assert!(
        unique_copied_pairs(&[(6, 1234)], &ambiguous).is_empty(),
        "two full lifetimes in one slot"
    );
}

#[test]
#[ignore = "mounted 130448715; reports precise copied-ability ownership only when source supplies it"]
fn recorded_copyult_matches_a_unique_current_bound_ability() -> Result<()> {
    let input = std::env::var_os("DM_COPY_STATUS_REPLAY")
        .context("set DM_COPY_STATUS_REPLAY to the pinned 130448715.dem fixture")?;
    let file = File::open(input)?;
    let len = file.metadata()?.len().min(INPUT_LIMIT);
    let rdr = BufReader::new(Prefix {
        inner: file,
        pos: 0,
        len,
    });
    let mut observer = CopyReader {
        audit: Audit {
            first: FIRST,
            last: LAST,
            live: HashMap::new(),
            controllers: BTreeSet::new(),
            rules: BTreeSet::new(),
            net: None,
            frames: Vec::new(),
        },
        seen: Seen::default(),
    };
    let result = Parser::from_stream_with_visitor(DemoFile::start_reading(rdr)?, &mut observer)?
        .run_to_end();
    match result {
        Err(e) if e.is::<End>() => {}
        other => other?,
    }
    let seen = observer.seen;
    let after_matches_baseline = seen
        .matches
        .iter()
        .filter(|&&(_, slot, index, serial, token)| {
            seen.baseline_matches
                .contains(&(slot, index, serial, token))
        })
        .count();
    eprintln!(
        "copy.status_ticks={} copy.distinct_subject_generations={} copy.reported_stolen_pairs={} copy.current_owned_slot_tokens={} copy.ambiguous_slot_ticks={} copy.unresolved_pair_frames={} copy.baseline_known_frames={} copy.baseline_matches={} copy.matches_already_in_baseline={} copy.first_exact_match={:?} siphon.measured_state_rows={}",
        seen.subject_ticks,
        seen.identities.len(),
        seen.known_pairs,
        seen.all_slots.len(),
        seen.ambiguous.len(),
        seen.unresolved_pair_frames,
        seen.baseline_known_frames,
        seen.baseline_matches.len(),
        after_matches_baseline,
        seen.matches.first(),
        seen.siphon_samples
    );
    assert_eq!(
        seen.identities.len(),
        1,
        "a copied ability cannot borrow another actor's frame or generation"
    );
    assert!(
        seen.subject_ticks > 0 && seen.known_pairs > 0,
        "source does not expose an attributable stolen-ability pair in this window"
    );
    assert!(
        !seen.matches.is_empty(),
        "no stolen token in the same unique live bound slot; leave classification unverified"
    );
    Ok(())
}
