//! General Source 2 dynamic world-prop classification.
//!
//! Captures any networked gameplay entity carrying a visible 3D model (`m_hModel`) that is
//! not already owned by heroes, objectives, projectiles, pickups, or static map-baked props:
//! ability deployables (Kelvin Ice Dome, McGinnis Spectral Wall & Medicinal Specter, Holliday
//! Bounce Pad, Sinclair Assistant), summons (Graves gravestone/skulls/shamblers, Rat King
//! rats/diorama, Nurse leeches, Solomon chess pieces), Patron effigies (`CBaseAnimGraph`),
//! and interactive gameplay props (Bridge Troll, Hideout Ball, etc.).

use crate::source2_projectiles::NULL_MODEL;
use haste::{
    demostream::CmdHeader,
    entities::Entity,
    fxhash,
    valveprotos::{
        common::{CDemoClassInfo, EDemoCommands},
        prost::Message as _,
    },
};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct WorldPropClasses {
    /// Serializer name hashes explicitly excluded (static map-baked, triggers, pickups, etc.).
    excluded: HashSet<u64>,
    /// Whether `CDemoClassInfo` has been parsed.
    initialized: bool,
}

impl WorldPropClasses {
    pub(super) fn read_command(
        &mut self,
        header: &CmdHeader,
        data: &[u8],
    ) -> Result<(), haste::valveprotos::prost::DecodeError> {
        if header.cmd == EDemoCommands::DemClassInfo {
            self.excluded = CDemoClassInfo::decode(data)?
                .classes
                .into_iter()
                .filter_map(|class| class.network_name)
                .filter(|name| is_excluded_class(name))
                .map(|name| fxhash::hash_bytes(name.as_bytes()))
                .collect();
            self.initialized = true;
        }
        Ok(())
    }

    pub(super) fn is_candidate(&self, entity: &Entity, model_id: Option<u64>) -> bool {
        let Some(model) = model_id else {
            return false;
        };
        if model == 0 || model == u64::MAX || model == NULL_MODEL {
            return false;
        }
        if !self.initialized {
            return false;
        }
        !self
            .excluded
            .contains(&entity.serializer().serializer_name.hash)
    }
}

pub(crate) fn is_excluded_class(name: &str) -> bool {
    // Heroes & players
    if matches!(
        name,
        "CCitadelPlayerPawn"
            | "CCitadelPlayerController"
            | "CCitadelObserverPawn"
            | "CWorld"
            | "CGameRulesProxy"
            | "CCitadelGameRulesProxy"
            | "CTeam"
            | "CCitadelTeam"
            // Static map-baked geometry & brush entities (already baked by map_vpk/world.rs)
            | "CFuncBrush"
            | "CDynamicProp"
            | "CCitadel_DynamicProp"
            | "CCitadel_ShopProp"
            | "CCitadelPassthroughFakeWall"
            | "CPhysicsProp"
            | "CPhysicsPropMultiplayer"
            | "CCitadelHeroReleaseVoteTerminal"
            | "CCitadelZipLineNode"
            | "CCitadelZipLinePath"
            | "CParticleSystem"
            | "CAssignedLaneParticle"
            | "CEnvSky"
            | "CEnvWind"
            | "CFogController"
            | "CTonemapController2"
            | "CColorCorrection"
            | "CPostProcessingVolume"
            | "CSkyCamera"
            | "CBaseViewModel"
            | "CItemXP"
            | "CCitadelItemPickupIdol"
            | "CCitadelItemPickupRejuv"
            | "CCitadelItemKothSpawner"
            | "CCitadel_KothCashIn"
            | "CCitadel_PickupItemSpawner"
            | "CCitadelIdolReturnTrigger"
            // Non-visual gameplay logic helpers
            | "CCitadelControlPointTrigger"
            | "CCitadelCatapultTrigger"
            | "CCitadelBaseTrigger"
            | "CCitadelClimbRopeTrigger"
            | "CCitadelInteriorTrigger"
            | "CCitadelProjectileTouchVolume"
            | "CCitadelBulletTimeWarp"
            | "CCitadel_Ice_Path_Shard_Physics"
            | "CCitadelPayload"
            | "CCitadelSpectateDirectedCamera"
            | "CCitadelSpectateNode"
    ) {
        return true;
    }

    // Prefix / substring exclusions for triggers, volumes, pickups, abilities, weapons, managers
    name.starts_with("CAbility_")
        || name.starts_with("CCitadel_Ability_")
        || name.starts_with("CCitadel_Weapon")
        || name.starts_with("CCitadel_Pickup_")
        || name.starts_with("CTrigger")
        || name.starts_with("CEnv")
        || name.starts_with("CInfo")
        || name.starts_with("CFunc")
        || name.starts_with("CLogic")
        || name.starts_with("CSound")
        || name.starts_with("CLight")
        || name.starts_with("CBaseTrigger")
        || name.contains("Trigger")
        || name.contains("Volume")
        || name.contains("Controller")
        || name.contains("Manager")
        || name.contains("Proxy")
        || name.contains("Camera")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_dynamic_gameplay_props_and_excludes_static_or_trigger_classes() {
        for allowed in [
            "CCitadel_Ice_Dome_Blocker",
            "CCitadel_FissureWall",
            "CCitadel_MobileResupply",
            "CCitadel_Bounce_Pad",
            "CCitadel_MagicianTurret",
            "CBaseAnimGraph",
            "CNPC_TrooperBarrackBoss",
            "CCitadel_GraveStone_Blocker",
            "CNecro_HauntingSkullEntity",
            "CNPC_NecroSkele",
            "CCitadel_Ratking_Standard",
            "CNPC_Ratking_Rat",
            "CNPC_Neutral_Bug",
            "CNPC_NurseLeech",
            "CNPC_ChessPiece",
            "CCitadel_Artist_StrokeBlocker",
            "CCitadel_Artist_VisionBlocker",
            "CCitadel_BreakableProp_PunchableTroll",
            "CCitadel_Hideout_Ball",
            "CRagdollProp",
        ] {
            assert!(
                !is_excluded_class(allowed),
                "Expected {allowed} to be eligible as a dynamic world prop"
            );
        }
        for excluded in [
            "CCitadelPlayerPawn",
            "CDynamicProp",
            "CFuncBrush",
            "CCitadel_ShopProp",
            "CCitadelCatapultTrigger",
            "CTriggerTier3Phase2Shield",
            "CParticleSystem",
            "CItemXP",
            "CCitadel_Pickup_Gold",
            "CCitadel_Ability_FlameDash",
        ] {
            assert!(
                is_excluded_class(excluded),
                "Expected {excluded} to be excluded from generic world props"
            );
        }
    }
}
