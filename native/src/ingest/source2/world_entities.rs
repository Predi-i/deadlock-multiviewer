use super::entities::classify_objective;
use crate::match_state::ObjectiveKind;
use haste::{entities::Entity, fxhash};
use std::collections::{BTreeMap, btree_map::Entry};

const BLOOD_BOMB: u64 = fxhash::hash_bytes(b"CCitadel_Projectile_BloodBomb");
const NEUTRAL: u64 = fxhash::hash_bytes(b"CNPC_TrooperNeutral");

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Objective(ObjectiveKind),
    BloodBomb,
    Neutral,
}

pub(super) struct Instance {
    pub(super) serial: u32,
    pub(super) kind: Kind,
    pub(super) entered_tick: i32,
    visible: bool,
}

#[derive(Default)]
pub(super) struct WorldEntities(BTreeMap<i32, Instance>);

impl WorldEntities {
    pub(super) fn enter(&mut self, tick: i32, entity: &Entity) {
        let index = entity.index();
        let serial = entity.serial();
        let kind = if entity.serializer_name_heq(BLOOD_BOMB) {
            Kind::BloodBomb
        } else if entity.serializer_name_heq(NEUTRAL) {
            Kind::Neutral
        } else if let Some(kind) = classify_objective(entity) {
            Kind::Objective(kind)
        } else {
            self.remove(index);
            return;
        };
        self.observe(index, serial, kind, tick);
    }

    fn observe(&mut self, index: i32, serial: u32, kind: Kind, tick: i32) {
        match self.0.entry(index) {
            Entry::Occupied(mut entry) if entry.get().serial == serial => {
                entry.get_mut().visible = true;
            }
            entry => {
                entry.insert_entry(Instance {
                    serial,
                    kind,
                    entered_tick: tick,
                    visible: true,
                });
            }
        }
    }

    pub(super) fn leave(&mut self, index: i32) {
        if let Some(entity) = self.0.get_mut(&index) {
            entity.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        self.0.remove(&index);
    }

    pub(super) fn visible(&self, index: i32) -> bool {
        self.0.get(&index).is_none_or(|entity| entity.visible)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (i32, &Instance)> {
        self.0
            .iter()
            .filter_map(|(&index, entity)| entity.visible.then_some((index, entity)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_round_trip_keeps_lifetime_and_reuse_starts_a_new_one() {
        let mut world = WorldEntities::default();
        world.observe(70, 1, Kind::BloodBomb, 10);
        world.leave(70);
        assert_eq!(world.iter().count(), 0);
        assert!(!world.visible(70));

        world.observe(70, 1, Kind::BloodBomb, 20);
        let (_, bomb) = world.iter().next().unwrap();
        assert_eq!((bomb.serial, bomb.entered_tick), (1, 10));

        world.observe(70, 2, Kind::Neutral, 30);
        let (_, neutral) = world.iter().next().unwrap();
        assert_eq!((neutral.serial, neutral.entered_tick), (2, 30));
        assert!(matches!(neutral.kind, Kind::Neutral));
        world.remove(70);
        assert_eq!(world.iter().count(), 0);
    }
}
