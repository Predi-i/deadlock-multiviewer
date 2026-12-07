use crate::source2_resource::resource_id;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BridgeBuffKind {
    Gun,
    Survival,
    Casting,
    Movement,
    Refresh,
    ChangeTeam,
    Souls,
}

impl BridgeBuffKind {
    pub const fn color_srgb(self) -> [u8; 3] {
        match self {
            Self::Gun => [218, 148, 65],
            Self::Survival => [122, 184, 29],
            Self::Casting => [203, 143, 252],
            Self::Movement => [50, 50, 255],
            Self::Refresh => [203, 143, 252],
            Self::ChangeTeam => [195, 82, 26],
            Self::Souls => [66, 204, 151],
        }
    }

    pub const fn icon_seq(self) -> u8 {
        match self {
            Self::Survival => 6,
            Self::Casting => 7,
            Self::Movement => 8,
            Self::Gun => 9,
            Self::Refresh => 10,
            Self::ChangeTeam => 11,
            Self::Souls => 12,
        }
    }
}

pub fn bridge_buff_from_subclass(subclass: u32) -> Option<BridgeBuffKind> {
    match subclass {
        201_785_745 => Some(BridgeBuffKind::Gun),
        828_222_066 => Some(BridgeBuffKind::Survival),
        15_572_055 => Some(BridgeBuffKind::Casting),
        754_654_000 => Some(BridgeBuffKind::Movement),
        951_580_887 => Some(BridgeBuffKind::Refresh),
        31_027_522 => Some(BridgeBuffKind::ChangeTeam),
        3_344_911_888 => Some(BridgeBuffKind::Souls),
        _ => None,
    }
}

pub fn tome_model_key_from_model(model_id: u64) -> Option<&'static str> {
    const TOMES: [(&str, &str); 10] = [
        (
            "models/props_gameplay/powerup_tomes/powerup_armor_tome.vmdl",
            "powerup_armor_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_battle_tome.vmdl",
            "powerup_battle_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_cooldown_tome.vmdl",
            "powerup_cooldown_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_damage_tome.vmdl",
            "powerup_damage_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_health_tome.vmdl",
            "powerup_health_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_movespeed_tome.vmdl",
            "powerup_movespeed_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_spirit_tome.vmdl",
            "powerup_spirit_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_spiritrange_tome.vmdl",
            "powerup_spiritrange_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_spiritresist_tome.vmdl",
            "powerup_spiritresist_tome",
        ),
        (
            "models/props_gameplay/powerup_tomes/powerup_weapon_tome.vmdl",
            "powerup_weapon_tome",
        ),
    ];
    TOMES
        .into_iter()
        .find(|(path, _)| resource_id(path) == model_id)
        .map(|(_, key)| key)
}

pub fn tome_model_key_from_subclass(subclass: u32) -> Option<&'static str> {
    match subclass {
        2_365_238_906 | 3_447_178_839 | 2_496_153_953 => Some("powerup_spirit_tome"),
        639_567_848 | 1_470_635_657 | 2_070_007_436 => Some("powerup_battle_tome"),
        3_039_784_139 | 1_937_950_387 | 755_268_683 => Some("powerup_weapon_tome"),
        1_683_824_683 | 4_180_897_498 | 1_182_568_511 => Some("powerup_health_tome"),
        2_848_399_878 | 2_833_086_415 | 540_531_328 => Some("powerup_cooldown_tome"),
        3_282_445_765 | 2_778_554_071 | 2_026_620_961 => Some("powerup_damage_tome"),
        2_838_596_945 | 974_475_569 | 3_260_354_483 => Some("powerup_armor_tome"),
        624_082_451 | 804_359_518 | 2_488_066_442 => Some("powerup_spiritresist_tome"),
        1_687_990_602 | 245_199_735 | 2_571_392_344 => Some("powerup_spiritrange_tome"),
        3_852_431_778 | 2_341_536_156 | 4_063_749_492 => Some("powerup_movespeed_tome"),
        _ => None,
    }
}

pub fn soul_orb_radius_scale(subclass: u32) -> f32 {
    match subclass {
        2_331_280_903 => 2.0, // xp_orb_siege_trooper
        643_818_086 => 1.5,   // xp_orb_koth_giveup
        494_398_941 | 7_345_281 | 882_063_455 | 828_604_450 | 3_283_937_835 => 1.2,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_buff_and_tome_mappings_cover_all_variants() {
        for (subclass, expected_kind, expected_seq) in [
            (201_785_745, BridgeBuffKind::Gun, 9),
            (828_222_066, BridgeBuffKind::Survival, 6),
            (15_572_055, BridgeBuffKind::Casting, 7),
            (754_654_000, BridgeBuffKind::Movement, 8),
            (951_580_887, BridgeBuffKind::Refresh, 10),
            (31_027_522, BridgeBuffKind::ChangeTeam, 11),
            (3_344_911_888, BridgeBuffKind::Souls, 12),
        ] {
            let kind = bridge_buff_from_subclass(subclass).expect("buff subclass");
            assert_eq!(kind, expected_kind);
            assert_eq!(kind.icon_seq(), expected_seq);
        }
        assert_eq!(
            tome_model_key_from_model(resource_id(
                "models/props_gameplay/powerup_tomes/powerup_spirit_tome.vmdl"
            )),
            Some("powerup_spirit_tome")
        );
        assert_eq!(tome_model_key_from_subclass(2_365_238_906), Some("powerup_spirit_tome"));
        assert_eq!(soul_orb_radius_scale(2_331_280_903), 2.0);
        assert_eq!(soul_orb_radius_scale(643_818_086), 1.5);
    }
}
