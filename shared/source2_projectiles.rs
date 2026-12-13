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
use std::{collections::HashMap, sync::OnceLock};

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

// A stream's serializer schema is fixed, even if an entity omits fields in
// a delta. Cache one decision per declaration, never across matches.
struct DeclaredClass {
    name: String,
    projectile: OnceLock<bool>,
}

#[derive(Default)]
pub(crate) struct ProjectileClasses(HashMap<u64, DeclaredClass>);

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
                .map(|name| {
                    (
                        fxhash::hash_bytes(name.as_bytes()),
                        DeclaredClass {
                            name,
                            projectile: OnceLock::new(),
                        },
                    )
                })
                .collect();
        }
        Ok(())
    }

    pub(crate) fn class(&self, entity: &Entity) -> Option<&str> {
        let schema = entity.serializer();
        let class = self.0.get(&schema.serializer_name.hash)?;
        let projectile = class.projectile.get_or_init(|| {
            has_flight_fields(schema.fields.iter().map(|field| field.var_name.hash))
        });
        projectile.then_some(class.name.as_str())
    }
}

/// The legacy resource is a string; newer serializers use a resource handle.
/// Test the declaration, not values: stationary, invisible or untextured
/// projectiles remain projectiles, and ability/item helpers are not flights.
fn has_flight_fields(fields: impl IntoIterator<Item = u64>) -> bool {
    const VELOCITY: u64 = fxhash::hash_bytes(b"m_vInitialVelocity");
    const SPEED: u64 = fxhash::hash_bytes(b"m_flProjectileSpeed");
    let mut mask = 0;
    for field in fields {
        mask |= match field {
            ABILITY_ID => 1,
            PARTICLE_RADIUS => 2,
            VELOCITY => 4,
            SPEED => 8,
            PARTICLE_DEF | PARTICLE_NAME => 16,
            _ => 0,
        };
        if mask == 31 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_touch_volume_fields_stay_nonflight_beside_both_real_encodings() {
        // Exact 67 shared names from saved SendTables in 11 sources:
        // CCitadelProjectileTouchVolume is a proper subset of the actual
        // 76-field projectile declaration, for both resource encodings.
        let volume = "
            m_flAnimTime m_hOwnerEntity CBodyComponent m_pEntity m_nPlatformType \
            m_MoveCollide m_MoveType m_nSubclassID m_flCreateTime m_ubInterpolationFrame \
            m_iTeamNum m_pModifierProp m_hEffectEntity m_fEffects m_flElasticity \
            m_flGravityScale m_bGravityDisabled m_bAnimatedEveryTick m_flNavIgnoreUntilTime m_pChoreoComponent \
            m_pDestructiblePartsSystemComponent m_nRenderMode m_nRenderFX m_clrRender m_vecRenderAttributes \
            m_bRenderToCubemaps m_bExpandRenderBoundsToIncludeCloth m_bNoInterpolate m_nInteractsAs m_nInteractsWith \
            m_nInteractsExclude m_nEntityId m_nOwnerId m_nHierarchyId m_nDetailLayerMask \
            m_nDetailLayerMaskType m_nTargetDetailLayer m_nCollisionGroup m_nCollisionFunctionMask m_vecMins \
            m_vecMaxs m_usSolidFlags m_nSolidType m_triggerBloat m_nSurroundType \
            m_CollisionGroup m_nEnablePhysics m_vecSpecifiedSurroundingMins m_vecSpecifiedSurroundingMaxs m_vCapsuleCenter1 \
            m_vCapsuleCenter2 m_flCapsuleRadius m_iGlowType m_iGlowTeam m_nGlowRange \
            m_nGlowRangeMin m_glowColorOverride m_bFlashing m_flGlowTime m_flGlowStartTime \
            m_flGlowBackfaceMult m_fadeMinDist m_fadeMaxDist m_flFadeScale m_flShadowStrength \
            m_nObjectCulling m_bvDisabledHitGroups";
        let decoys = ["m_flTimeScale", "m_vInitialPosition", "m_vecSpawnPosition", "m_flMaxLifetime"];
        let hash = |name: &str| fxhash::hash_bytes(name.as_bytes());
        for (trail, field) in [
            ("m_hParticleDef", "m_bExpandRenderBoundsToIncludeCloth"),
            ("m_sParticleName", "m_flSimulationTime"),
        ] {
            let fields = volume.split_ascii_whitespace().map(|name| {
                if name == "m_bExpandRenderBoundsToIncludeCloth" { field } else { name }
            });
            assert_eq!(fields.clone().count(), 67);
            assert!(!has_flight_fields(fields.clone().map(hash)));
            assert!(!has_flight_fields(fields.clone().chain(decoys).map(hash)));
            let exact = decoys.into_iter().chain([
                "m_vInitialVelocity", "m_abilityID", "m_flProjectileSpeed", "m_flParticleRadius", trail,
            ]);
            assert!(has_flight_fields(fields.clone().chain(exact).map(hash)));
        }
    }

    #[test]
    fn projectile_class_depends_on_schema_not_display_name_or_values() {
        let hashes = |fields: &[&str]| {
            has_flight_fields(fields.iter().map(|s| fxhash::hash_bytes(s.as_bytes())))
        };
        // CItemExplosiveBarrel in 90433228 and the newer broadcast share
        // motion fields but only one of the two trail field encodings.
        for resource in ["m_sParticleName", "m_hParticleDef"] {
            let contract = [
                "m_vInitialVelocity",
                "m_abilityID",
                "m_flProjectileSpeed",
                "m_flParticleRadius",
                resource,
            ];
            assert!(hashes(&contract));
            assert!(hashes(&contract.into_iter().rev().collect::<Vec<_>>()));
            for missing in 0..contract.len() {
                let mut altered = contract;
                altered[missing] = "m_flGravityScale";
                assert!(!hashes(&altered));
            }
        }
        // Ability and item serializers have cast state, a touch volume
        // has collision fields. None of those identifies a flight.
        assert!(!hashes(&[
            "m_eAbilitySlot",
            "m_flCooldownEnd",
            "m_nSubclassID"
        ]));
        assert!(!hashes(&["m_nCollisionGroup", "m_vecMins", "m_vecMaxs"]));
    }
}
