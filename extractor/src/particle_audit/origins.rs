use anyhow::Result;
use haste::{
    parser::Context,
    valveprotos::common::{CUserMsgParticleManager, ParticleMessage},
};
use serde_json::json;
use std::{collections::BTreeMap, io::Write};

const MAX_INDEX: u32 = 0x3fff;
const HANDLE_SERIAL_SHIFT: u32 = 14;
// Match the native feed's signed world frame and the coordinates in particle packets.
const EXTRACTOR_ORIGIN_SHIFT: f32 = 16_384.;

#[derive(Default)]
pub(super) struct Origins(BTreeMap<u32, Instance>);

struct Instance {
    owner: Option<u32>,
    resource: Option<u64>,
    origins: BTreeMap<i32, Binding>,
}

struct Binding {
    handle: u32,
    follow: bool,
    previous: Option<[f32; 3]>,
    socket_sample: Option<[f32; 3]>,
    offset: [f32; 3],
}

impl Instance {
    fn set(
        &mut self,
        point: i32,
        handle: Option<u32>,
        mode: Option<i32>,
        socket_sample: Option<[f32; 3]>,
    ) {
        self.origins.remove(&point);
        let Some(handle) = handle else { return };
        let (follow, socket_sample) = match mode {
            Some(0) => (false, None),
            Some(1) => (true, None),
            Some(5) if socket_sample.is_some() => (true, socket_sample),
            _ => return,
        };
        if (0..64).contains(&point) && handle != 0xff_ffff && handle != u32::MAX {
            self.origins.insert(
                point,
                Binding {
                    handle,
                    follow,
                    previous: None,
                    socket_sample,
                    offset: [0.; 3],
                },
            );
        }
    }
}

impl Origins {
    pub(super) fn apply(&mut self, packet: &CUserMsgParticleManager) {
        use ParticleMessage::*;
        let index = packet.index;
        match ParticleMessage::try_from(packet.r#type) {
            Ok(GameParticleManagerEventCreate) => {
                self.0.remove(&index);
                if let Some(create) = &packet.create_particle {
                    let mut instance = Instance {
                        owner: create.entity_handle,
                        resource: create.particle_name_index,
                        origins: BTreeMap::new(),
                    };
                    instance.set(0, create.entity_handle, create.attach_type, None);
                    self.0.insert(index, instance);
                }
            }
            Ok(GameParticleManagerEventUpdateEnt) => {
                if let (Some(instance), Some(update)) =
                    (self.0.get_mut(&index), &packet.update_particle_ent)
                {
                    instance.set(
                        update.control_point.unwrap_or_default(),
                        update.entity_handle,
                        update.attach_type,
                        update.fallback_position.and_then(|sample| {
                            let position = [sample.x(), sample.y(), sample.z()];
                            position
                                .iter()
                                .all(|coordinate| coordinate.is_finite())
                                .then_some(position)
                        }),
                    );
                }
            }
            Ok(GameParticleManagerEventUpdateTransform) => {
                if let (Some(instance), Some(update)) =
                    (self.0.get_mut(&index), &packet.update_particle_transform)
                {
                    if update.position.is_some() {
                        instance
                            .origins
                            .remove(&update.control_point.unwrap_or_default());
                    }
                }
            }
            Ok(GameParticleManagerEventRelease | GameParticleManagerEventDestroy) => {
                self.0.remove(&index);
            }
            Ok(GameParticleManagerEventDestroyInvolving) => {
                if let Some(handle) = packet
                    .destroy_particle_involving
                    .as_ref()
                    .and_then(|event| event.entity_handle)
                {
                    self.0.retain(|_, instance| {
                        instance.owner != Some(handle)
                            && !instance
                                .origins
                                .values()
                                .any(|binding| binding.handle == handle)
                    });
                }
            }
            Ok(GameParticleManagerEventDestroyNamed) => {
                if let Some(event) = &packet.destroy_particle_named {
                    if let (Some(owner), Some(resource)) =
                        (event.entity_handle, event.particle_name_index)
                    {
                        self.0.retain(|_, instance| {
                            instance.owner != Some(owner) || instance.resource != Some(resource)
                        });
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn sample(&mut self, ctx: &Context, out: &mut impl Write) -> Result<()> {
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        self.sample_with(ctx.tick(), out, |handle| {
            let entity = entities.get(&((handle & MAX_INDEX) as i32))?;
            if entity.serial() != handle >> HANDLE_SERIAL_SHIFT {
                return None;
            }
            crate::read_origin(entity)
                .filter(|position| position.iter().all(|value| value.is_finite()))
                .map(|position| position.map(|coordinate| coordinate - EXTRACTOR_ORIGIN_SHIFT))
        })
    }

    fn sample_with(
        &mut self,
        tick: i32,
        out: &mut impl Write,
        mut pose: impl FnMut(u32) -> Option<[f32; 3]>,
    ) -> Result<()> {
        for (&index, instance) in &mut self.0 {
            for (&point, binding) in &mut instance.origins {
                if !binding.follow && binding.previous.is_some() {
                    continue;
                }
                if let Some(origin) = pose(binding.handle) {
                    if let Some(socket) = binding.socket_sample.take() {
                        binding.offset = std::array::from_fn(|axis| socket[axis] - origin[axis]);
                    }
                    let position = std::array::from_fn(|axis| origin[axis] + binding.offset[axis]);
                    if binding.previous == Some(position) {
                        continue;
                    }
                    serde_json::to_writer(
                        &mut *out,
                        &json!({
                            "tick": tick, "index": index, "kind": 27,
                            "transform": {"point": point, "position": position}
                        }),
                    )?;
                    out.write_all(b"\n")?;
                    binding.previous = Some(position);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haste::valveprotos::common::c_user_msg_particle_manager::{
        CreateParticle, UpdateParticleEnt,
    };

    #[test]
    fn trace_samples_following_origins_and_leaves_released_indices_unused() {
        use ParticleMessage::*;
        let mut origins = Origins::default();
        let mut trace = Vec::new();
        origins.apply(&CUserMsgParticleManager {
            r#type: GameParticleManagerEventCreate as i32,
            index: 4,
            create_particle: Some(CreateParticle {
                entity_handle: Some(31),
                attach_type: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        });
        origins.apply(&CUserMsgParticleManager {
            r#type: GameParticleManagerEventUpdateEnt as i32,
            index: 4,
            update_particle_ent: Some(UpdateParticleEnt {
                control_point: Some(1),
                entity_handle: Some(32),
                attach_type: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        });
        origins
            .0
            .get_mut(&4)
            .unwrap()
            .set(2, Some(33), Some(5), Some([35., 7., 2.]));
        origins
            .sample_with(10, &mut trace, |handle| Some([handle as f32, 0., 0.]))
            .unwrap();
        origins
            .sample_with(11, &mut trace, |handle| Some([handle as f32, 1., 0.]))
            .unwrap();
        origins.apply(&CUserMsgParticleManager {
            r#type: GameParticleManagerEventRelease as i32,
            index: 4,
            ..Default::default()
        });
        origins
            .sample_with(12, &mut trace, |_| panic!("released binding must be gone"))
            .unwrap();
        let rows: Vec<serde_json::Value> = std::str::from_utf8(&trace)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[1]["transform"]["point"], 1);
        assert_eq!(rows[2]["transform"]["position"], json!([35., 7., 2.]));
        assert_eq!(rows[3]["tick"], 11);
        assert_eq!(rows[3]["transform"]["point"], 0);
        assert_eq!(rows[3]["transform"]["position"], json!([31., 1., 0.]));
        assert_eq!(rows[4]["transform"]["position"], json!([35., 8., 2.]));
    }
}
