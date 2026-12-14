use super::entities::{entity_index, signed, unsigned};
use crate::match_state::{
    animation::{AbilityMotion, AbilityPhase, AnimationSample},
    pose_recipe::PoseRecipe,
};
use haste::{
    entities::{Entity, EntityContainer, fkey_from_path},
    fieldvalue::FieldValue,
    fxhash,
};
use std::{collections::HashMap, sync::Arc};

const fn controller_key(field: &str) -> u64 {
    fkey_from_path(&["CBodyComponent", "m_animationController", field])
}

const AG2_ALGORITHM: u64 = controller_key("m_nAnimationAlgorithm");
const AG2_VERSION: u64 = controller_key("m_nSerializePoseRecipeVersionAG2");
const AG2_GRAPH: u64 = controller_key("m_primaryGraphId");
const AG2_SLOTS: u64 = controller_key("m_SerializePoseRecipeAG2Slots");
const AG2_ACTIVE_SLOT: u64 = controller_key("m_nSerializePoseRecipeAG2ActiveSlot");
const AG2_DYNAMIC: u64 = controller_key("m_SerializePoseRecipeAG2Dynamic");
const AG2_GRAPH_ITERATION: u64 = controller_key("m_nServerGraphInstanceIteration");
const AG2_SERIALIZATION_ITERATION: u64 = controller_key("m_nServerSerializationContextIteration");
const AG2_EXTERNAL_GRAPHS: u64 = controller_key("m_vecExternalGraphIds");
const AG2_EXTERNAL_CLIPS: u64 = controller_key("m_vecExternalClipIds");
const AG2_TOPOLOGY: u64 = fxhash::hash_bytes(b"m_topology");

fn array_element(key: u64, index: u32) -> u64 {
    fxhash::add_u64_to_hash(key, fxhash::add_u64_to_hash(0, u64::from(index)))
}

fn read_resource_id_vec(entity: &Entity, array: u64) -> Option<Arc<[u64]>> {
    let len = unsigned(entity, array).filter(|&n| n > 0)?;
    let ids: Vec<u64> = (0..len.min(256))
        .filter_map(|index| entity.get_value::<u64>(&array_element(array, index)))
        .collect();
    (!ids.is_empty()).then(|| Arc::from(ids))
}

#[derive(Default)]
pub(super) struct PoseRecipeCache {
    topologies: HashMap<(i32, u32), Arc<[u8]>>,
}

impl PoseRecipeCache {
    pub(super) fn remove_pawn(&mut self, pawn_idx: i32) {
        self.topologies.retain(|&(idx, _), _| idx != pawn_idx);
    }

    pub(super) fn read(&mut self, pawn: &Entity) -> Option<PoseRecipe> {
        let algorithm = unsigned(pawn, AG2_ALGORITHM)?;
        let version = signed(pawn, AG2_VERSION).filter(|&v| v > 0)?;
        let graph_id = pawn.get_value::<u64>(&AG2_GRAPH).filter(|&id| id != 0)?;
        let active_slot = unsigned(pawn, AG2_ACTIVE_SLOT)?;
        let slots = unsigned(pawn, AG2_SLOTS)?;
        if active_slot >= slots {
            return None;
        }
        let topology_key =
            fxhash::add_u64_to_hash(array_element(AG2_SLOTS, active_slot), AG2_TOPOLOGY);
        let (_, FieldValue::BinaryBlock(topology_bytes)) =
            pawn.iter().find(|&(key, _)| *key == topology_key)?
        else {
            return None;
        };
        if topology_bytes.is_empty() {
            return None;
        }
        let len = unsigned(pawn, AG2_DYNAMIC).filter(|&n| n > 0 && n <= 4096)?;
        let mut dynamic = Vec::with_capacity(len as usize);
        for index in 0..len {
            dynamic.push(pawn.get_value::<u8>(&array_element(AG2_DYNAMIC, index))?);
        }
        let cache_key = (pawn.index(), active_slot);
        let topology = match self.topologies.get(&cache_key) {
            Some(cached) if cached.as_ref() == topology_bytes.as_ref() => Arc::clone(cached),
            _ => {
                let shared: Arc<[u8]> = Arc::from(topology_bytes.as_ref());
                self.topologies.insert(cache_key, Arc::clone(&shared));
                shared
            }
        };
        Some(PoseRecipe {
            algorithm,
            version,
            graph_id,
            graph_iteration: signed(pawn, AG2_GRAPH_ITERATION).unwrap_or(0),
            serialization_iteration: signed(pawn, AG2_SERIALIZATION_ITERATION).unwrap_or(0),
            active_slot,
            topology,
            dynamic: dynamic.into_boxed_slice(),
            external_graphs: read_resource_id_vec(pawn, AG2_EXTERNAL_GRAPHS),
            external_clips: read_resource_id_vec(pawn, AG2_EXTERNAL_CLIPS),
        })
    }
}

const ABILITIES: u64 = fkey_from_path(&["m_CCitadelAbilityComponent", "m_vecAbilities"]);
const WINDUP: u64 = fkey_from_path(&["m_CCitadelAbilityComponent", "m_hCastDelayingAbility"]);
const CHANNEL: u64 = fkey_from_path(&["m_CCitadelAbilityComponent", "m_hChannellingAbility"]);
const ABILITY_SLOT: u64 = fkey_from_path(&["m_eAbilitySlot"]);
const ACTIVE_REASONS: u64 = fkey_from_path(&["m_enActiveReasonBits"]);
const IN_CAST_DELAY: u64 = fkey_from_path(&["m_bInCastDelay"]);
const CHANNELING: u64 = fkey_from_path(&["m_bChanneling"]);
const CAST_DONE: u64 = fkey_from_path(&["m_flCastCompletedTime"]);
const RELOADING: u64 = fkey_from_path(&["m_bInReload"]);
const ZOOMED: u64 = fkey_from_path(&["m_bIsZoomed"]);
const CHARGE_HIT: u64 = fkey_from_path(&["m_bHitSomethingStunnable"]);
const CHARGE_START: u64 = fkey_from_path(&["m_flChargeStartTime"]);
const CHARGE_FAST_START: u64 = fkey_from_path(&["m_flFastChargeStartTime"]);
const CRASHING_DOWN: u64 = fkey_from_path(&["m_bIsCrashingDown"]);
const PRIMARY_WEAPON: u32 = 21;
const REPLICATED_SLOT_COUNT: usize = 23;
const OWNER: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
pub(super) const PARRY: u64 = fxhash::hash_bytes(b"CCitadel_Ability_MeleeParry");

fn entity_handle(entity: &Entity) -> u32 {
    wire_handle(entity.index(), entity.serial())
}

fn wire_handle(index: i32, serial: u32) -> u32 {
    (serial & 0x3ff) << 14 | index as u32
}

fn slot_number(word: u32) -> Option<u32> {
    (word & 1 == 0 && word < 2 * REPLICATED_SLOT_COUNT as u32).then_some(word >> 1)
}

fn bound_abilities<'a>(
    entities: &'a EntityContainer,
    pawn: &'a Entity,
    is_visible: impl Fn(i32) -> bool + 'a,
) -> impl Iterator<Item = (u32, &'a Entity)> + 'a {
    let owner = entity_handle(pawn);
    let len = unsigned(pawn, ABILITIES).unwrap_or_default();
    (0..len.min(128)).filter_map(move |index| {
        let handle = unsigned(pawn, array_element(ABILITIES, index))?;
        let index = entity_index(handle).filter(|&idx| is_visible(idx))?;
        let ability = entities.get(&index)?;
        (entity_handle(ability) == handle && unsigned(ability, OWNER).is_none_or(|h| h == owner))
            .then_some((handle, ability))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotOccupancy<T> {
    Empty,
    Current(T),
    Ambiguous,
}

impl<T: Copy + Eq> SlotOccupancy<T> {
    /// An exact repeated binding is harmless; a second identity makes the
    /// sampled physical slot unknowable, not dependent on iteration order.
    fn observe(&mut self, identity: T) -> bool {
        match *self {
            Self::Empty => {
                *self = Self::Current(identity);
                true
            }
            Self::Current(known) if known == identity => true,
            _ => {
                *self = Self::Ambiguous;
                false
            }
        }
    }
}

/// No name heuristics. A copied or transformed ability belongs to the slot it
/// actually occupies at the event, not to the catalog slot of the original hero.
fn resolve_slot(
    token: u32,
    bound: impl Iterator<Item = (u32, Option<u32>, Option<u32>)>,
) -> Option<u32> {
    let mut slots = [SlotOccupancy::Empty; REPLICATED_SLOT_COUNT];
    let mut matched = None;
    for (handle, key, word) in bound {
        let slot = word.and_then(slot_number);
        if key == Some(token) {
            let slot = slot?;
            if matched.is_some_and(|old| old != (handle, slot)) {
                return None;
            }
            matched = Some((handle, slot));
        }
        if let Some(slot) = slot {
            slots[slot as usize].observe((handle, key));
        }
    }
    let (handle, slot) = matched?;
    (slots[slot as usize] == SlotOccupancy::Current((handle, Some(token)))).then_some(slot)
}

type UseSlotRow = (u32, Option<u32>, Option<u32>);

fn ability_use_row(
    pawn: u32,
    ability: u32,
    owner: Option<u32>,
    subclass: Option<u32>,
    slot: Option<u32>,
) -> Option<UseSlotRow> {
    let key = match owner {
        Some(current) if current == pawn => subclass,
        // A current binding with no owner evidence can occupy a slot,
        // but cannot establish who used this subclass.
        None => None,
        Some(_) => return None,
    };
    Some((ability, key, slot))
}

pub(super) fn ability_use(
    entities: &EntityContainer,
    pawn: &Entity,
    handle: u32,
    name: Option<&str>,
    is_visible: impl Fn(i32) -> bool,
) -> Option<crate::match_state::EffectKind> {
    ability_use_with(pawn, handle, name, &is_visible, || {
        bound_abilities(entities, pawn, &is_visible).filter_map(move |(h, ability)| {
            ability_use_row(
                handle,
                h,
                unsigned(ability, OWNER),
                unsigned(ability, SUBCLASS),
                unsigned(ability, ABILITY_SLOT),
            )
        })
    })
}

fn ability_use_with<R: Iterator<Item = UseSlotRow>>(
    pawn: &Entity,
    handle: u32,
    name: Option<&str>,
    is_visible: impl Fn(i32) -> bool,
    rows: impl FnOnce() -> R,
) -> Option<crate::match_state::EffectKind> {
    use crate::match_state::EffectKind;
    if !is_visible(pawn.index())
        || entity_handle(pawn) != handle
        || !pawn.serializer_name_heq(super::entities::PAWN)
    {
        return None;
    }
    let slot = name
        .and_then(super::abilities_vdata::ability_token)
        .and_then(|token| resolve_slot(token, rows()));
    Some(if slot == Some(3) {
        EffectKind::Ultimate
    } else {
        EffectKind::Ability
    })
}

/// A binding can change between a damage packet and the final sample of
/// that tick, even if the ability entity itself is never deleted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ContactStamp {
    serial: u32,
    slot: u32,
    subclass: Option<u32>,
    owner: Option<u32>,
    owner_serial: Option<u32>,
}

pub(super) fn signature_contact_ability(
    entities: &EntityContainer,
    ability: &Entity,
) -> Option<ContactStamp> {
    let slot = unsigned(ability, ABILITY_SLOT).and_then(slot_number)?;
    if slot as usize >= crate::match_state::animation::SIGNATURE_SLOTS {
        return None;
    }
    let owner = unsigned(ability, OWNER);
    let owner_serial = owner
        .and_then(entity_index)
        .and_then(|index| entities.get(&index))
        .filter(|pawn| Some(entity_handle(pawn)) == owner)
        .map(|pawn| pawn.serial());
    Some(ContactStamp {
        serial: ability.serial(),
        slot,
        subclass: unsigned(ability, SUBCLASS),
        owner,
        owner_serial,
    })
}

fn primary_weapon_flags(
    occupancy: &mut SlotOccupancy<(u32, u32)>,
    handle: u32,
    serial: u32,
    read_owned_flags: impl FnOnce() -> Option<(bool, bool)>,
) -> (bool, bool) {
    if occupancy.observe((handle, serial)) {
        read_owned_flags().unwrap_or_default()
    } else {
        (false, false)
    }
}

pub(super) fn pawn_animation(
    entities: &EntityContainer,
    pawn: &Entity,
    contacts: &AbilityContacts,
    is_visible: impl Fn(i32) -> bool,
) -> AnimationSample {
    let mut result = AnimationSample::default();
    if !is_visible(pawn.index()) {
        return result;
    }
    let windup = unsigned(pawn, WINDUP);
    let channel = unsigned(pawn, CHANNEL);
    let mut primary_weapon = SlotOccupancy::Empty;
    let mut ambiguous_parry = false;
    let mut signature_owners =
        [SlotOccupancy::Empty; crate::match_state::animation::SIGNATURE_SLOTS];
    for (handle, ability) in bound_abilities(entities, pawn, &is_visible) {
        if ability.serializer_name_heq(PARRY)
            && unsigned(ability, OWNER) == Some(entity_handle(pawn))
        {
            if result.parry.is_some_and(|p| p.ability != handle) {
                ambiguous_parry = true;
            }
            result.parry = Some(parry::sample(pawn, handle, ability));
            continue;
        }
        // The entity decoder exposes the unsigned wire word for this enum.
        // Signature slots are sent as 0, 2, 4, 6 and the primary weapon as 42.
        let Some(slot) = unsigned(ability, ABILITY_SLOT).and_then(slot_number) else {
            continue;
        };
        if slot == PRIMARY_WEAPON {
            (result.reloading, result.zoomed) =
                primary_weapon_flags(&mut primary_weapon, handle, ability.serial(), || {
                    (unsigned(ability, OWNER) == Some(entity_handle(pawn))).then(|| {
                        (
                            ability.get_value(&RELOADING).unwrap_or(false),
                            ability.get_value(&ZOOMED).unwrap_or(false),
                        )
                    })
                });
            continue;
        }
        let Some(action) = result.abilities.get_mut(slot as usize) else {
            continue;
        };
        if !signature_owners[slot as usize].observe((handle, ability.serial())) {
            *action = None;
            continue;
        }
        let reasons = unsigned(ability, ACTIVE_REASONS).unwrap_or_default();
        let charge_start = ability
            .get_value::<f32>(&CHARGE_START)
            .filter(|time| *time > 0.);
        let phase = if windup == Some(handle)
            || reasons & 1 != 0
            || ability.get_value(&IN_CAST_DELAY).unwrap_or(false)
        {
            AbilityPhase::Windup
        } else if channel == Some(handle)
            || reasons & (2 | 16) != 0
            || ability.get_value(&CHANNELING).unwrap_or(false)
            // Replicated movement phase, not itself a cast completion.
            || ability.get_value(&CRASHING_DOWN).unwrap_or(false)
            || charge_start.is_some()
        {
            AbilityPhase::Active
        } else if reasons & 4 != 0 {
            AbilityPhase::Recovery
        } else {
            AbilityPhase::Idle
        };
        *action = Some(AbilityMotion {
            handle,
            serial: ability.serial(),
            subclass: unsigned(ability, SUBCLASS),
            completed: ability
                .get_value::<f32>(&CAST_DONE)
                .filter(|time| time.is_finite())
                .unwrap_or_default(),
            phase,
            hit: contacts.matches(ability.index(), || {
                signature_contact_ability(entities, ability)
            }),
            hit_on_release: ability.get_value(&CHARGE_HIT).unwrap_or(false),
            intro: charge_start.and_then(|start| {
                let fast = ability.get_value::<f32>(&CHARGE_FAST_START)?;
                let intro = fast - start;
                (intro.is_finite() && intro > 0.).then_some(intro)
            }),
        });
    }
    if ambiguous_parry {
        result.parry = None;
    }
    result
}

mod ability_contacts;
mod parry;
#[cfg(test)]
mod siphon_fixture;
pub(super) use ability_contacts::AbilityContacts;
pub(super) use parry::ParryTracker;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::entities::{CONTROLLER, HANDLE, PAWN};
    use anyhow::Result;
    use haste::{
        broadcast::BroadcastFile,
        demofile::DemoFile,
        parser::{Context, Parser, Visitor},
    };
    use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

    #[test]
    fn reused_pawn_index_never_transfers_the_cast() {
        let handle = wire_handle(91, 1016);
        assert_eq!(entity_index(handle), Some(91));
        assert_ne!(wire_handle(91, 1017), handle);
        assert_ne!(wire_handle(90, 1016), handle);
    }

    #[test]
    fn use_follows_binding_not_name_or_readiness() {
        let slot = |a| resolve_slot(123, std::iter::once((44, Some(123), a)));
        assert_eq!(slot(Some(6)), Some(3));
        assert_eq!(slot(Some(0)), Some(0));
        assert_eq!(slot(Some(5)), None);
        assert_eq!(slot(None), None);
        assert_eq!(slot(Some(46)), None);
        assert_eq!(
            resolve_slot(124, [(44, Some(123), Some(6))].into_iter()),
            None
        );
        assert_eq!(
            resolve_slot(
                123,
                [(44, Some(123), Some(6)), (45, Some(123), Some(0))].into_iter()
            ),
            None
        );
        assert_eq!(
            resolve_slot(124, [(44, Some(124), Some(6))].into_iter()),
            Some(3)
        );
    }

    #[test]
    fn ambiguous_form_swap_does_not_authorize_two_live_fourth_bindings() {
        let before = super::super::abilities_vdata::ability_token("fixture_b001_base_ult").unwrap();
        let after = super::super::abilities_vdata::ability_token("fixture_b001_new_name").unwrap();
        assert_ne!(before, after);
        let old = (wire_handle(301, 217), Some(before), Some(6));
        let new = (wire_handle(305, 923), Some(after), Some(6));
        let moved = (old.0, old.1, Some(0));

        // One exact binding wins independent of its text, not an _ult suffix.
        assert_eq!(resolve_slot(before, [old].into_iter()), Some(3));
        assert_eq!(resolve_slot(after, [old].into_iter()), None);
        assert_eq!(resolve_slot(after, [moved, new, new].into_iter()), Some(3));
        assert_eq!(resolve_slot(before, [moved, new].into_iter()), Some(0));
        assert_eq!(resolve_slot(after, [(new.0, new.1, None)].into_iter()), None);
        assert_eq!(resolve_slot(before, [new].into_iter()), None);

        // A transitional vector that claims two identities for the one
        // physical slot cannot tell which is active, even with an exact name.
        for pair in [[old, new], [new, old]] {
            assert_eq!(resolve_slot(after, pair.into_iter()), None);
            assert_eq!(resolve_slot(before, pair.into_iter()), None);
        }
        assert_eq!(resolve_slot(before, [old, (new.0, None, new.2)].into_iter()), None);
        assert_eq!(resolve_slot(before, [old, (old.0, Some(after), old.2)].into_iter()), None);
    }

    #[test]
    fn omitted_owner_can_block_a_slot_but_cannot_authorize_use() {
        let pawn = wire_handle(87, 1000);
        let other_pawn = wire_handle(81, 900);
        let bound = wire_handle(301, 217);
        let possible = wire_handle(305, 923);
        let token = 123;
        let known = ability_use_row(pawn, bound, Some(pawn), Some(token), Some(6));
        let omitted = ability_use_row(pawn, possible, None, Some(token), Some(6));
        assert_eq!(omitted, Some((possible, None, Some(6))));
        assert_eq!(resolve_slot(token, omitted.into_iter()), None);

        // A second plausible occupant conflicts regardless of what key it
        // reports, and even when it arrives before the authorized use row.
        let other_key = ability_use_row(pawn, possible, None, Some(token + 1), Some(6));
        for unknown in [omitted, other_key] {
            for pair in [[known, unknown], [unknown, known]] {
                assert_eq!(resolve_slot(token, pair.into_iter().flatten()), None);
            }
        }

        let foreign = ability_use_row(pawn, possible, Some(other_pawn), Some(token), Some(6));
        assert_eq!(foreign, None);
        let separate_slot = ability_use_row(pawn, possible, None, Some(token), Some(4));
        let missing_slot = ability_use_row(pawn, possible, None, Some(token), None);
        for non_competing in [foreign, separate_slot, missing_slot, known] {
            assert_eq!(
                resolve_slot(token, [known, non_competing].into_iter().flatten()),
                Some(3)
            );
        }
    }

    #[test]
    fn ambiguous_animation_slot_cannot_reopen_until_the_next_sample() {
        let wire = wire_handle(301, 217);
        for pair in [[(wire, 217), (wire, 1241)], [(wire, 1241), (wire, 217)]] {
            let mut slot = SlotOccupancy::Empty;
            assert!(slot.observe(pair[0]));
            assert!(slot.observe(pair[0])); // exact duplicate in the bound vector
            assert!(!slot.observe(pair[1])); // a different full lifetime, same wire word
            assert!(!slot.observe(pair[0]));
            assert!(slot == SlotOccupancy::Ambiguous);
        }
        assert!(SlotOccupancy::Empty.observe((wire, 1241)));
    }

    #[test]
    fn primary_weapon_flags_require_current_owner_and_one_full_lifetime() {
        let wire = wire_handle(301, 217);
        let same_wire_other_generation = (wire, 1241);
        let current = (wire, 217);
        let other_weapon = (wire_handle(305, 923), 923);
        let known = Some((true, true));
        let unknown = None;
        let idle = Some((false, false));
        let apply = |slot: &mut SlotOccupancy<_>, (handle, serial), values| {
            primary_weapon_flags(slot, handle, serial, || values)
        };

        // Possible rows with missing OWNER have physical-slot occupancy,
        // never the authority to set either animation flag.
        let mut slot = SlotOccupancy::Empty;
        assert_eq!(apply(&mut slot, current, unknown), (false, false));
        assert_eq!(apply(&mut slot, other_weapon, known), (false, false));
        assert_eq!(apply(&mut slot, other_weapon, known), (false, false));

        let mut slot = SlotOccupancy::Empty;
        assert_eq!(apply(&mut slot, current, known), (true, true));
        assert_eq!(apply(&mut slot, current, known), (true, true));
        assert_eq!(apply(&mut slot, other_weapon, unknown), (false, false));
        assert_eq!(apply(&mut slot, current, known), (false, false));

        for other in [same_wire_other_generation, other_weapon] {
            for pair in [[(current, known), (other, idle)], [(other, idle), (current, known)]] {
                let mut slot = SlotOccupancy::Empty;
                let _ = apply(&mut slot, pair[0].0, pair[0].1);
                assert_eq!(apply(&mut slot, pair[1].0, pair[1].1), (false, false));
                assert!(slot == SlotOccupancy::Ambiguous);
                assert_eq!(apply(&mut slot, current, known), (false, false));
            }
        }

        // A newly sampled single current binding and independently
        // replicated zoom/reload flags do not inherit an older conflict.
        let mut new_sample = SlotOccupancy::Empty;
        assert_eq!(apply(&mut new_sample, other_weapon, Some((true, false))), (true, false));
        assert_eq!(apply(&mut new_sample, other_weapon, Some((false, true))), (false, true));
    }

    #[derive(Default)]
    struct Observed {
        window: Option<(i32, i32)>,
        latest: BTreeMap<(u32, usize), AbilityMotion>,
        casts: BTreeMap<(u32, usize), Vec<i32>>,
        windups: BTreeMap<(u32, usize), Vec<i32>>,
        reloads: usize,
    }

    impl Visitor for &mut Observed {
        fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
            let tick = ctx.tick();
            if self
                .window
                .is_some_and(|(first, last)| !(first..=last).contains(&tick))
            {
                return Ok(());
            }
            let Some(entities) = ctx.entities() else {
                return Ok(());
            };
            const HERO_ID: u64 = fkey_from_path(&["m_PlayerDataGlobal", "m_nHeroID"]);
            for (_, ctrl) in entities
                .iter()
                .filter(|(_, e)| e.serializer_name_heq(CONTROLLER))
            {
                let Some(hero) = unsigned(ctrl, HERO_ID).filter(|&hero| hero != 0) else {
                    continue;
                };
                let Some(pawn) = unsigned(ctrl, HANDLE)
                    .and_then(entity_index)
                    .and_then(|index| entities.get(&index))
                    .filter(|entity| entity.serializer_name_heq(PAWN))
                else {
                    continue;
                };
                let input = pawn_animation(entities, pawn, &AbilityContacts::default(), |_| true);
                self.reloads += usize::from(input.reloading);
                for (slot, sample) in input.abilities.into_iter().enumerate() {
                    let Some(sample) = sample else {
                        continue;
                    };
                    let key = (hero, slot);
                    let previous = self.latest.insert(key, sample);
                    if previous
                        .is_some_and(|p| sample.completed > 0. && p.completed != sample.completed)
                    {
                        self.casts.entry(key).or_default().push(tick);
                    }
                    if sample.phase == AbilityPhase::Windup
                        && previous.is_none_or(|p| p.phase != sample.phase)
                    {
                        self.windups.entry(key).or_default().push(tick);
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn packaged_broadcast_recovers_signature_casts_and_reload() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !path.is_file() {
            return Ok(());
        }
        let reader = BufReader::new(File::open(path)?);
        let mut observed = Observed::default();
        Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut observed)?
            .run_to_end()?;
        assert!(
            observed.latest.len() >= 40,
            "abilities from all visible heroes"
        );
        assert!(observed.reloads > 0, "primary weapon reload data");
        let geist = observed.casts.get(&(4, 0)).expect("Geist's Blood Bomb");
        assert!(geist.contains(&112141), "observed cast ticks {geist:?}");
        Ok(())
    }

    #[test]
    fn official_replay_recovers_lash_and_abrams_cast_timing() -> Result<()> {
        let Some(path) = std::env::var_os("DEADLOCK_ANIMATION_REPLAY") else {
            return Ok(());
        };
        let mut observed = Observed {
            window: Some((2308, 7190)),
            ..Default::default()
        };
        let reader = BufReader::new(File::open(path)?);
        Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut observed)?
            .run_to_end()?;
        let lash = observed.casts.get(&(31, 0)).expect("Lash's Ground Strike");
        let abrams = observed
            .casts
            .get(&(6, 1))
            .expect("Abrams's Shoulder Charge");
        assert!(lash.contains(&2333), "observed cast ticks {lash:?}");
        assert!(abrams.contains(&7169), "observed cast ticks {abrams:?}");
        assert!(
            observed
                .windups
                .get(&(31, 0))
                .is_some_and(|ticks| { ticks.iter().any(|&tick| (2317..2333).contains(&tick)) }),
            "Ground Strike starts before the completion event"
        );
        Ok(())
    }
}
