use super::{
    entities::{classify_objective, scene_model},
    world_props::WorldPropClasses,
};
use crate::{match_state::ObjectiveKind, source2_projectiles::ProjectileClasses};
use haste::{demostream::CmdHeader, entities::Entity};
use std::collections::{BTreeMap, btree_map::Entry};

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
    projectiles: ProjectileClasses,
    world_props: WorldPropClasses,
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
        let kind = if self.projectiles.class(entity).is_some() {
            Kind::Projectile
        } else if let Some(kind) = classify_objective(entity) {
            Kind::Objective(kind)
        } else if self.world_props.is_candidate(entity, scene_model(entity)) {
            Kind::WorldProp
        } else {
            self.remove(index);
            return;
        };
        self.observe(index, serial, kind, tick);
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
        if let Some(entity) = self.instances.get_mut(&index) {
            entity.visible = false;
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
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
