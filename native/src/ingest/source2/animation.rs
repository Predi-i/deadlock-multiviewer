use super::entities::{entity_index, signed, unsigned};
use crate::match_state::{
    animation::{AbilityMotion, AbilityPhase, PawnAnimation},
    pose_recipe::PoseRecipe,
};
use haste::{
    entities::{Entity, EntityContainer, fkey_from_path},
    fieldvalue::FieldValue,
    fxhash,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
const AG2_SERIALIZATION_ITERATION: u64 =
    controller_key("m_nServerSerializationContextIteration");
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
const LASH_CRASH: u64 = fkey_from_path(&["m_bIsCrashingDown"]);
const PRIMARY_WEAPON: u32 = 21;

pub(super) fn pawn_animation(
    entities: &EntityContainer,
    pawn: &Entity,
    contacts: &HashSet<i32>,
) -> PawnAnimation {
    let mut result = PawnAnimation::default();
    let windup = unsigned(pawn, WINDUP);
    let channel = unsigned(pawn, CHANNEL);
    let len = unsigned(pawn, ABILITIES).unwrap_or_default();
    for index in 0..len.min(128) {
        let key = fxhash::add_u64_to_hash(ABILITIES, fxhash::add_u64_to_hash(0, u64::from(index)));
        let Some(handle) = unsigned(pawn, key) else {
            continue;
        };
        let Some(ability) = entity_index(handle)
            .and_then(|index| entities.get(&index))
            .filter(|entity| entity.serial() & 0x3ff == handle >> 14)
        else {
            continue;
        };
        // The entity decoder exposes the unsigned wire word for this enum.
        // Signature slots are sent as 0, 2, 4, 6 and the primary weapon as 42.
        let Some(slot) = unsigned(ability, ABILITY_SLOT).filter(|word| word & 1 == 0) else {
            continue;
        };
        let slot = slot >> 1;
        if slot == PRIMARY_WEAPON {
            result.reloading = ability.get_value(&RELOADING).unwrap_or(false);
            result.zoomed = ability.get_value(&ZOOMED).unwrap_or(false);
        }
        let Some(action) = result.abilities.get_mut(slot as usize) else {
            continue;
        };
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
            || ability.get_value(&LASH_CRASH).unwrap_or(false)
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
            completed: ability
                .get_value::<f32>(&CAST_DONE)
                .filter(|time| time.is_finite())
                .unwrap_or_default(),
            phase,
            hit: contacts.contains(&ability.index()),
            hit_on_release: ability.get_value(&CHARGE_HIT).unwrap_or(false),
            intro: charge_start.and_then(|start| {
                let fast = ability.get_value::<f32>(&CHARGE_FAST_START)?;
                let intro = fast - start;
                (intro.is_finite() && intro > 0.).then_some(intro)
            }),
        });
    }
    result
}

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
                let input = pawn_animation(entities, pawn, &HashSet::new());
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
