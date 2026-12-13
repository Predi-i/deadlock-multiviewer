use crate::source2_resource::resource_id;
use haste::{
    demostream::CmdHeader,
    entities::{Entity, fkey_from_path},
    fxhash,
    valveprotos::{
        common::{CDemoClassInfo, EDemoCommands},
        prost::Message as _,
    },
};
use std::collections::HashMap;

// Source 2 resource ID of models/null.vmdl. Many projectile entities supply a particle instead.
pub(crate) const NULL_MODEL: u64 = 0x5288ad8c97770ec0;
const PARTICLE_DEF: u64 = fkey_from_path(&["m_hParticleDef"]);
const PARTICLE_NAME: u64 = fkey_from_path(&["m_sParticleName"]);
const ABILITY_ID: u64 = fkey_from_path(&["m_abilityID"]);
const PARTICLE_RADIUS: u64 = fkey_from_path(&["m_flParticleRadius"]);
const PROJECTILE_WIDTH: u64 = fkey_from_path(&["m_flWidth"]);

pub(crate) fn particle_def(entity: &Entity) -> Option<u64> {
    if let Some(id) = entity
        .get_value::<u64>(&PARTICLE_DEF)
        .filter(|&id| id != 0 && id != u64::MAX)
    {
        return Some(id);
    }
    if let Some(bytes) = entity.get_value::<Box<[u8]>>(&PARTICLE_NAME) {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let name = std::str::from_utf8(&bytes[..end]).ok()?.trim();
        if !name.is_empty() {
            return Some(resource_id(name));
        }
    }
    None
}

#[allow(dead_code)]
pub(crate) fn ability_id(entity: &Entity) -> Option<u32> {
    let raw = entity
        .get_value::<u64>(&ABILITY_ID)
        .map(|v| v as u32)
        .or_else(|| entity.get_value::<u32>(&ABILITY_ID))
        .or_else(|| entity.get_value::<i32>(&ABILITY_ID).map(|v| v as u32))?;
    (raw != 0).then_some(raw)
}

#[allow(dead_code)]
pub(crate) fn particle_radius(entity: &Entity) -> Option<f32> {
    entity
        .get_value::<f32>(&PARTICLE_RADIUS)
        .filter(|v| v.is_finite() && *v > 0.0)
}

#[allow(dead_code)]
pub(crate) fn projectile_width(entity: &Entity) -> Option<f32> {
    entity
        .get_value::<f32>(&PROJECTILE_WIDTH)
        .filter(|v| v.is_finite() && *v > 0.0)
}

#[derive(Default)]
pub(crate) struct ProjectileClasses(HashMap<u64, String>);

impl ProjectileClasses {
    pub(crate) fn read_command(
        &mut self,
        header: &CmdHeader,
        data: &[u8],
    ) -> Result<(), haste::valveprotos::prost::DecodeError> {
        if header.cmd == EDemoCommands::DemClassInfo {
            self.0 = CDemoClassInfo::decode(data)?
                .classes
                .into_iter()
                .filter_map(|class| class.network_name)
                .filter(|name| is_projectile(name))
                .map(|name| (fxhash::hash_bytes(name.as_bytes()), name))
                .collect();
        }
        Ok(())
    }

    pub(crate) fn class(&self, entity: &Entity) -> Option<&str> {
        self.0
            .get(&entity.serializer().serializer_name.hash)
            .map(String::as_str)
    }
}

pub(crate) fn is_projectile(name: &str) -> bool {
    name == "CItemExplosiveBarrel"
        || (name.contains("Projectile")
            && !name.contains("TouchVolume")
            && !name.contains("Trigger"))
}
