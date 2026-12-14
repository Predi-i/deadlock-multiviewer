#[cfg(test)]
mod actor_sample;
#[cfg(test)]
mod debris_probe;
#[cfg(test)]
mod panel_probe;
#[cfg(test)]
mod sinner_vault_probe;

use super::{
    entities::{classify_objective, scene_model},
    world_props::WorldPropClasses,
};
use crate::{
    match_state::ObjectiveKind,
    source2_projectiles::{NULL_MODEL, ProjectileClasses},
};
use haste::{demostream::CmdHeader, entities::Entity};
use std::collections::{BTreeMap, HashMap, btree_map::Entry};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Objective(ObjectiveKind),
    Projectile,
    WorldProp,
}

pub(super) struct Instance {
    pub(super) serial: u32,
    pub(super) kind: Kind,
    pub(super) visible_since: i32,
    visible: bool,
}

#[derive(Default)]
pub(super) struct WorldEntities {
    instances: BTreeMap<i32, Instance>,
    // Only eligible generic props lacking a model wait here. Never probe
    // models on unrelated UPDATEs or reclassify a projectile/objective.
    pending_models: HashMap<i32, u32>,
    projectiles: ProjectileClasses,
    world_props: WorldPropClasses,
}

fn valid_model(id: u64) -> bool {
    id != NULL_MODEL && id != 0 && id != u64::MAX
}

impl WorldEntities {
    pub(super) fn read_command(&mut self, header: &CmdHeader, data: &[u8]) -> anyhow::Result<()> {
        self.projectiles.read_command(header, data)?;
        self.world_props.read_command(header, data)?;
        Ok(())
    }

    pub(super) fn enter(&mut self, tick: i32, entity: &Entity) {
        let index = entity.index();
        let serial = entity.serial();
        self.pending_models.remove(&index);
        let kind = if self.projectiles.class(entity).is_some() {
            Kind::Projectile
        } else if let Some(kind) = classify_objective(entity) {
            Kind::Objective(kind)
        } else if self.world_props.accepts_class(entity) {
            self.enter_prop(index, serial, tick, scene_model(entity));
            return;
        } else {
            self.remove(index);
            return;
        };
        self.observe(index, serial, kind, tick);
    }

    fn enter_prop(&mut self, index: i32, serial: u32, tick: i32, model: Option<u64>) {
        if model.is_some_and(valid_model) {
            self.pending_models.remove(&index);
            self.observe(index, serial, Kind::WorldProp, tick);
        } else {
            self.instances.remove(&index);
            self.pending_models.insert(index, serial);
        }
    }

    pub(super) fn update(&mut self, tick: i32, entity: &Entity) {
        self.update_pending(entity.index(), entity.serial(), tick, || scene_model(entity));
    }

    fn update_pending(
        &mut self,
        index: i32,
        serial: u32,
        tick: i32,
        model: impl FnOnce() -> Option<u64>,
    ) {
        let Some(&expected) = self.pending_models.get(&index) else {
            return;
        };
        if serial == expected {
            if model().is_some_and(valid_model) {
                self.pending_models.remove(&index);
                self.observe(index, serial, Kind::WorldProp, tick);
            }
        } else {
            self.pending_models.remove(&index);
        }
    }

    fn observe(&mut self, index: i32, serial: u32, kind: Kind, tick: i32) {
        match self.instances.entry(index) {
            Entry::Occupied(mut entry) if entry.get().serial == serial => {
                let instance = entry.get_mut();
                if !instance.visible {
                    instance.visible_since = tick;
                    instance.visible = true;
                }
            }
            entry => {
                entry.insert_entry(Instance {
                    serial,
                    kind,
                    visible_since: tick,
                    visible: true,
                });
            }
        }
    }

    pub(super) fn leave(&mut self, index: i32) {
        self.pending_models.remove(&index);
        if let Some(entity) = self.instances.get_mut(&index) {
            entity.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        self.pending_models.remove(&index);
        self.instances.remove(&index);
    }

    pub(super) fn visible(&self, index: i32) -> bool {
        self.instances
            .get(&index)
            .is_none_or(|entity| entity.visible)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (i32, &Instance)> {
        self.instances
            .iter()
            .filter_map(|(&index, entity)| entity.visible.then_some((index, entity)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_prop_is_admitted_once_per_visible_lifetime() {
        let mut world = WorldEntities::default();
        for (index, serial, model) in [(12, 4, 500), (30, 5, 800)] {
            world.enter_prop(index, serial, 1, None);
            for empty in [None, Some(0), Some(NULL_MODEL), Some(u64::MAX)] {
                world.update_pending(index, serial, 2, || empty);
                assert!(!world.instances.contains_key(&index));
            }
            world.update_pending(index, serial, 3, || Some(model));
            world.update_pending(index, serial, 4, || panic!("duplicate lookup"));
            let instance = &world.instances[&index];
            assert_eq!((instance.serial, instance.visible_since), (serial, 3));
            assert!(matches!(instance.kind, Kind::WorldProp));
            world.leave(index);
            world.enter_prop(index, serial, 6, None);
            world.update_pending(index, serial, 7, || Some(model));
            assert_eq!(world.instances[&index].visible_since, 7);
        }
    }

    #[test]
    fn late_prop_never_claims_hidden_recycled_or_already_classified_entities() {
        let mut world = WorldEntities::default();
        world.enter_prop(1, 2, 1, None);
        world.leave(1);
        world.enter_prop(2, 2, 1, None);
        world.remove(2);
        world.enter_prop(3, 2, 1, None);
        world.update_pending(3, 3, 2, || panic!("wrong serial"));
        world.observe(4, 2, Kind::Projectile, 1);
        world.observe(5, 2, Kind::Objective(ObjectiveKind::Neutral), 1);
        for index in 1..=5 {
            world.update_pending(index, 2, 3, || panic!("unexpected model lookup"));
        }
        assert!(world.pending_models.is_empty());
        assert_eq!(world.iter().count(), 2);
    }

    #[test]
    fn visibility_round_trip_keeps_identity_and_starts_a_new_interpolation_span() {
        let mut world = WorldEntities::default();
        world.observe(70, 1, Kind::Projectile, 10);
        world.leave(70);
        assert_eq!(world.iter().count(), 0);
        assert!(!world.visible(70));

        world.observe(70, 1, Kind::Projectile, 20);
        world.observe(70, 1, Kind::Projectile, 21);
        let (_, projectile) = world.iter().next().unwrap();
        assert_eq!((projectile.serial, projectile.visible_since), (1, 20));

        world.observe(70, 2, Kind::Objective(ObjectiveKind::Neutral), 30);
        let (_, neutral) = world.iter().next().unwrap();
        assert_eq!((neutral.serial, neutral.visible_since), (2, 30));
        assert!(matches!(
            neutral.kind,
            Kind::Objective(ObjectiveKind::Neutral)
        ));
        world.remove(70);
        assert_eq!(world.iter().count(), 0);
    }
}
