//! Actor roots are not sockets. Keep Source units until the consumer decides
//! whether the pose at this exact time can supply a joint or an attachment.
use super::super::entities::{
    WorldOrigin, entity_index, scene_mesh_group_mask, scene_model, scene_rotation, scene_scale,
    world_object_drawn,
};
use haste::entities::Entity;

#[derive(Clone, Copy, Debug)]
pub(in crate::ingest::source2) struct ActorSample {
    pub tick: i32,
    pub handle: u32,
    pub serial: u32,
    pub model: u64,
    pub position: [f32; 3],
    pub rotation: Option<[f32; 3]>,
    pub scale: f32,
    pub mesh_group_mask: u64,
}

pub(in crate::ingest::source2) fn sample_actor(
    handle: u32,
    tick: i32,
    entity: &Entity,
    visible: bool,
    origin: WorldOrigin,
) -> Option<ActorSample> {
    if !visible || entity_index(handle)? != entity.index()
        || entity.serial() & 0x3ff != handle >> 14
        || !world_object_drawn(entity)
    {
        return None;
    }
    let mask = scene_mesh_group_mask(entity);
    if mask == 0 {
        return None;
    }
    Some(ActorSample {
        tick,
        handle,
        serial: entity.serial(),
        model: scene_model(entity).filter(|&id| super::valid_model(id))?,
        position: origin.position(entity)?,
        rotation: scene_rotation(entity),
        scale: scene_scale(entity).unwrap_or(1.0),
        mesh_group_mask: mask,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::{
        entities::{classify_objective, unsigned},
        particles::{PARTICLE_MANAGER, ParticleMessage},
    };
    use crate::match_state::ObjectiveKind;
    use haste::{
        broadcast::BroadcastFile,
        entities::{DeltaHeader, fkey_from_path},
        parser::{Context, Parser, Visitor},
    };
    use prost::Message as _;
    use std::{collections::{BTreeMap, HashSet}, fs::File, io::BufReader, path::Path};

    #[derive(Default)]
    struct Probe {
        origin: WorldOrigin,
        visible: HashSet<(i32, u32)>,
        shots: BTreeMap<(i32, i32), u32>,
        roots: BTreeMap<(u64, u32, u64), usize>,
    }

    impl Visitor for &mut Probe {
        fn on_entity(&mut self, _: &Context, delta: DeltaHeader, entity: &Entity) -> anyhow::Result<()> {
            let key = (entity.index(), entity.serial());
            if delta == DeltaHeader::CREATE {
                if let Some(origin) = WorldOrigin::from_world(entity) {
                    self.origin = origin;
                }
                self.visible.insert(key);
            } else if delta == DeltaHeader::DELETE {
                self.visible.remove(&key);
            }
            Ok(())
        }

        fn on_entity_leave(&mut self, _: &Context, index: i32) -> anyhow::Result<()> {
            self.visible.retain(|&(i, _)| i != index);
            Ok(())
        }

        fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> anyhow::Result<()> {
            if kind != PARTICLE_MANAGER {
                return Ok(());
            }
            let packet = ParticleMessage::decode(data)?;
            let Some(create) = packet.create.filter(|_| packet.kind == 0) else {
                return Ok(());
            };
            // Historical wire selectors only. Production eligibility never uses these keys.
            if !matches!(create.resource, 0x2b6ecfac619c1c2e | 0x62ffd44ed931b6f6 | 0xf920f20c0f1c5b74) {
                return Ok(());
            }
            let handle = create.owner.unwrap();
            let index = entity_index(handle).unwrap();
            let tick = ctx.tick();
            let entity = ctx.entities().unwrap().get(&index).unwrap();
            let is_visible = self.visible.contains(&(index, entity.serial()));
            let sample = |owner, visible| sample_actor(owner, tick, entity, visible, self.origin);
            let root = sample(handle, is_visible)
                .unwrap_or_else(|| panic!("no active actor at tick={tick} handle={handle}"));
            assert!(matches!(classify_objective(entity), Some(ObjectiveKind::LaneTrooper | ObjectiveKind::Neutral)));
            assert_eq!((root.tick, root.handle, root.serial), (tick, handle, entity.serial()));
            assert!(root.position.iter().all(|v| v.is_finite()));
            assert!(root.rotation.is_none_or(|r| r.iter().all(|v| v.is_finite())));
            assert!(root.scale.is_finite() && root.scale > 0. && root.mesh_group_mask != 0);
            let subclass = unsigned(entity, fkey_from_path(&["m_nSubclassID"])).unwrap();
            assert_eq!(self.shots.remove(&(tick, index)), Some(subclass), "tick={tick} handle={handle}");
            assert!(sample(handle ^ (1 << 14), true).is_none());
            assert!(sample(handle ^ 1, true).is_none());
            assert!(sample(handle, false).is_none());
            assert!(sample(u32::MAX, true).is_none());
            *self.roots.entry((create.resource, subclass, root.model)).or_default() += 1;
            Ok(())
        }
    }

    #[test]
    fn recorded_muzzle_owners_match_live_npc_subclasses_and_serials() -> anyhow::Result<()> {
        let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo");
        if !demo.join("broadcast.bin").is_file() {
            eprintln!("skipping NPC owner audit: missing broadcast");
            return Ok(());
        }
        let mut probe = Probe::default();
        for line in std::fs::read_to_string(demo.join("shots.ndjson"))?.lines() {
            let row: serde_json::Value = serde_json::from_str(line)?;
            let key = (row["tick"].as_i64().unwrap() as i32, row["shooter"].as_i64().unwrap() as i32);
            assert!(probe.shots.insert(key, row["weaponSubclass"].as_u64().unwrap() as u32).is_none());
        }
        assert_eq!(probe.shots.len(), 428);
        let stream = BroadcastFile::start_reading(BufReader::new(File::open(demo.join("broadcast.bin"))?));
        Parser::from_stream_with_visitor(stream, &mut probe)?.run_to_end()?;
        eprintln!("NPC shooter (resource, subclass, model) counts: {:?}", probe.roots);
        assert_eq!(probe.roots.values().sum::<usize>(), 273);
        assert_eq!(probe.shots.len(), 155);
        Ok(())
    }
}
