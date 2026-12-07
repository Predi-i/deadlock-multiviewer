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

pub(crate) fn particle_def(entity: &Entity) -> Option<u64> {
    entity
        .get_value::<u64>(&PARTICLE_DEF)
        .filter(|&id| id != 0 && id != u64::MAX)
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

fn is_projectile(name: &str) -> bool {
    matches!(
        name,
        "CCitadelProjectile"
            | "CCitadelTrackedProjectile"
            | "CCitadelConfigurableTrackedProjectile"
            | "CItemExplosiveBarrel"
    ) || name.starts_with("CCitadel_Projectile_")
        || name.starts_with("CCitadelProjectile_")
}
