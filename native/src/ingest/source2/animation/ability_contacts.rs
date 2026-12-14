//! Damage messages name CEntityIndex values. For animation contact only,
//! bind the ability to the generation visible when the packet arrived.
use super::ContactStamp;
use std::{collections::HashMap, ops::Range};

const ENTITY_INDICES: Range<i32> = 1..0x4000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    Hit(ContactStamp),
    Retired,
}

#[derive(Default)]
pub(in crate::ingest::source2) struct AbilityContacts {
    tick: Option<i32>,
    rows: HashMap<i32, Evidence>,
}

impl AbilityContacts {
    pub(in crate::ingest::source2) fn advance(&mut self, tick: i32) {
        if self.tick != Some(tick) {
            self.tick = Some(tick);
            self.rows.clear();
        }
    }

    pub(in crate::ingest::source2) fn record(
        &mut self,
        tick: i32,
        victim: i32,
        ability: i32,
        known_hero: impl FnOnce(i32) -> bool,
        current_binding: impl FnOnce(i32) -> Option<ContactStamp>,
    ) {
        self.advance(tick);
        // A CEntityIndex is not an ehandle. Reject sentinel and high bits,
        // rather than collecting a hit for an unrelated low index.
        if ENTITY_INDICES.contains(&victim)
            && ENTITY_INDICES.contains(&ability)
            && ![victim, ability]
                .iter()
                .any(|i| self.rows.get(i) == Some(&Evidence::Retired))
            && known_hero(victim)
            && let Some(binding) = current_binding(ability)
        {
            self.rows.insert(ability, Evidence::Hit(binding));
        }
    }

    // Resolve the current binding only on the rare ticks with a hit here.
    pub(super) fn matches(
        &self,
        index: i32,
        current: impl FnOnce() -> Option<ContactStamp>,
    ) -> bool {
        matches!(self.rows.get(&index), Some(Evidence::Hit(stamp)) if current() == Some(*stamp))
    }

    #[cfg(test)]
    pub(in crate::ingest::source2) fn has(&self, index: i32, stamp: ContactStamp) -> bool {
        self.matches(index, || Some(stamp))
    }

    // A later edict-only Damage packet cannot distinguish two same-tick
    // occupants, regardless of the previous occupant's class, slot or replica.
    // Store only valid edicts for this tick, bounded by the 14-bit domain.
    pub(in crate::ingest::source2) fn departed(&mut self, tick: i32, index: i32) {
        self.advance(tick);
        if ENTITY_INDICES.contains(&index) {
            self.rows.insert(index, Evidence::Retired);
        }
    }

    pub(in crate::ingest::source2) fn created(&mut self, tick: i32, index: i32) {
        self.advance(tick);
        // Keep a prior retirement or retire any earlier hit if a CREATE
        // changes its lifetime without a separate DELETE. First CREATE is fine.
        if let Some(evidence) = self.rows.get_mut(&index) {
            *evidence = Evidence::Retired;
        }
    }
}

#[cfg(test)]
impl ContactStamp {
    pub(in crate::ingest::source2) fn fixture(serial: u32) -> Self {
        Self {
            serial,
            slot: 2,
            subclass: Some(44),
            owner: Some((1016 << 14) | 87),
            owner_serial: Some(1016),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(serial: u32) -> ContactStamp {
        ContactStamp::fixture(serial)
    }

    #[test]
    fn hit_cannot_follow_a_same_tick_rebind_without_a_delete() {
        let mut contacts = AbilityContacts::default();
        let original = stamp(370);
        contacts.record(51, 83, 2616, |_| true, |_| Some(original));
        assert!(contacts.has(2616, original));
        for changed in [
            ContactStamp { slot: 3, ..original },
            ContactStamp { subclass: Some(45), ..original },
            ContactStamp { owner: Some((1016 << 14) | 88), ..original },
            ContactStamp { owner_serial: Some(2040), ..original },
            ContactStamp { owner: None, owner_serial: None, ..original },
        ] {
            assert!(!contacts.has(2616, changed));
        }
        assert!(!contacts.matches(2616, || None));
        assert!(!contacts.matches(2617, || panic!("no hit to resolve")));
    }

    #[test]
    fn ability_hit_is_bound_on_arrival_and_does_not_transfer_same_tick() {
        let mut contacts = AbilityContacts::default();
        // Raw-edict shapes observed twice in 104462978. The generations in
        // this fixture are synthetic, including a same-wire serial alias.
        let ability = 2616;
        contacts.record(
            51,
            83,
            ability,
            |i| i == 83,
            |i| (i == ability).then_some(stamp(1016)),
        );
        assert!(contacts.has(ability, stamp(1016)));
        assert!(!contacts.has(ability, stamp(2040)));
        assert!(!contacts.has(2617, stamp(1016)));
        // A LEAVE/DELETE/re-entry barrier invalidates the slot even when
        // the next generation arrives in the same parser tick.
        contacts.departed(51, ability);
        contacts.created(51, ability); // CREATE/re-entry keeps the barrier.
        contacts.record(51, 2763, ability, |_| true, |_| panic!("retired ability"));
        assert!(!contacts.has(ability, stamp(1016)));
        assert!(!contacts.has(ability, stamp(2040)));
        contacts.record(
            52,
            2763,
            ability,
            |i| i == 2763,
            |i| (i == ability).then_some(stamp(2040)),
        );
        assert!(contacts.has(ability, stamp(2040)));
        assert!(!contacts.has(ability, stamp(1016)));
        contacts.advance(53);
        assert!(!contacts.has(ability, stamp(2040)));
    }

    #[test]
    fn handle_words_and_hidden_rows_cannot_seed_animation_contacts() {
        let mut contacts = AbilityContacts::default();
        for index in [-1, 0, 0x4000, 0x00ff_ffff, (1016 << 14) | 2616] {
            contacts.record(
                22,
                83,
                index,
                |_| true,
                |_| panic!("invalid ability lookup"),
            );
            contacts.record(
                22,
                index,
                2616,
                |_| panic!("invalid victim lookup"),
                |_| Some(stamp(1)),
            );
        }
        contacts.record(22, 83, 2616, |_| false, |_| panic!("unmatched victim"));
        contacts.record(22, 83, 2616, |_| true, |_| None);
        contacts.departed(22, 83);
        contacts.record(22, 83, 2616, |_| panic!("retired victim"), |_| Some(stamp(1)));
        contacts.created(22, 2616); // A fresh creation is not a departure.
        contacts.record(22, 2763, 2616, |_| true, |_| Some(stamp(2)));
        assert!(contacts.has(2616, stamp(2)));
        assert!(!contacts.has(2616, stamp(1)));
    }

    #[test]
    fn former_item_or_helper_departure_quarantines_its_edict() {
        let mut contacts = AbilityContacts::default();

        // Edict 400 contained a non-signature item before its DELETE;
        // it has no prior contact row. A new signature ability at that
        // edict must not receive a late bare-index packet.
        contacts.departed(81, 400);
        contacts.created(81, 400);
        contacts.record(81, 83, 400, |_| true, |_| panic!("retired item edict"));
        assert!(!contacts.has(400, stamp(2040)));

        // Edict 83 held a helper before LEAVE (possibly no surviving
        // replica). Its same-tick hero replacement cannot seed a contact.
        contacts.departed(81, 83);
        contacts.created(81, 83);
        contacts.record(81, 83, 401, |_| panic!("retired helper edict"), |_| Some(stamp(1)));

        // A genuine first CREATE on another edict is not a barrier.
        contacts.created(81, 401);
        contacts.record(81, 2763, 401, |_| true, |_| Some(stamp(1)));
        assert!(contacts.has(401, stamp(1)));
        // CREATE alone cannot move a prior hit to another generation.
        contacts.created(81, 401);
        assert!(!contacts.has(401, stamp(1)));
        contacts.record(81, 2763, 401, |_| true, |_| panic!("replaced live edict"));

        // The lifetime barrier does not bleed into the next replay tick.
        contacts.record(82, 83, 400, |_| true, |_| Some(stamp(2040)));
        assert!(contacts.has(400, stamp(2040)));

        contacts.advance(83);
        for invalid in [-1, 0, 0x4000, 0x00ff_ffff] {
            contacts.departed(83, invalid);
            contacts.created(83, invalid);
        }
        assert!(contacts.rows.is_empty());
    }

    #[test]
    #[ignore = "mounted 104462978; bounded production MatchVisitor proof"]
    fn recorded_ability_contact_attached_to_current_generation() -> anyhow::Result<()> {
        use crate::ingest::source2::demo_window::scan_demo;
        // Exact packet witness: two Chrono grenade harms with ability edict
        // 2616, attacker edict 87 and victim edicts 83 / 2763 on tick 8693.
        // Match the ability and current generation rather than guessing by key.
        let path = crate::vpk::find_deadlock_root()?.join("game/citadel/replays/104462978.dem");
        let matches = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = matches.clone();
        scan_demo(&path, 8693, move |frame| {
            if frame.tick == 8693 {
                for pawn in &frame.players {
                    if pawn.pawn_handle.is_some_and(|h| h & 0x3fff == 87) {
                        for motion in pawn.animation.abilities.iter().flatten() {
                            if motion.handle & 0x3fff == 2616 && motion.hit {
                                captured.lock().unwrap().push(*motion);
                            }
                        }
                    }
                }
            }
            true
        })?;
        let hits = matches.lock().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].handle >> 14, hits[0].serial & 0x3ff);
        assert_eq!(hits[0].subclass, Some(58_655_583));
        Ok(())
    }
}
