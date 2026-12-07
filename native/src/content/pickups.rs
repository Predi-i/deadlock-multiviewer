use crate::spatial::SCALE;
use bevy::prelude::*;
use std::collections::HashMap;

pub(crate) const MODEL_UNIT_SCALE: f32 = SCALE * crate::animation::SOURCE_INCHES_PER_METER;

const MODEL_KEYS: [&str; 20] = [
    "sewer",
    "powerup_01",
    "powerup_idol",
    "soul_container",
    "idol_urn",
    "rejuv",
    "rejuv_crystal",
    "koth_rift_model_fx",
    "generic_cylinder_fx_model",
    "sphere",
    "powerup_armor_tome",
    "powerup_battle_tome",
    "powerup_cooldown_tome",
    "powerup_damage_tome",
    "powerup_health_tome",
    "powerup_movespeed_tome",
    "powerup_spirit_tome",
    "powerup_spiritrange_tome",
    "powerup_spiritresist_tome",
    "powerup_weapon_tome",
];

const TEXTURE_NAMES: [&str; 17] = [
    "powerup_icon_6.png",
    "powerup_icon_7.png",
    "powerup_icon_8.png",
    "powerup_icon_9.png",
    "powerup_icon_10.png",
    "powerup_icon_11.png",
    "powerup_icon_12.png",
    "rejuv_pyramid_crystal.png",
    "generic_rangefinder.png",
    "koth_cylinder_noise.png",
    "koth_cylinder_ramp.png",
    "koth_ground_rift.png",
    "particle_ring_wave.png",
    "beam_generic_2.png",
    "glow07.png",
    "generic_soul_orb.png",
    "generic_soul_orb_enemy.png",
];

#[derive(Resource)]
pub(crate) struct PickupCatalog {
    scenes: HashMap<&'static str, Handle<Scene>>,
    textures: HashMap<&'static str, Handle<Image>>,
}

impl PickupCatalog {
    pub(crate) fn load(assets: &std::path::Path, focus: bool, server: &AssetServer) -> Self {
        let mut scenes = HashMap::with_capacity(MODEL_KEYS.len());
        for key in MODEL_KEYS {
            let grid_rel = format!("combat/pickups/models/{key}/{key}-grid.glb");
            let full_rel = format!("combat/pickups/models/{key}/{key}.glb");
            let rel = if !focus && assets.join(&grid_rel).is_file() {
                grid_rel
            } else {
                full_rel
            };
            if assets.join(&rel).is_file() {
                scenes.insert(key, server.load(format!("{rel}#Scene0")));
            }
        }
        let mut textures = HashMap::with_capacity(TEXTURE_NAMES.len());
        for name in TEXTURE_NAMES {
            let rel = format!("combat/pickups/textures/{name}");
            if assets.join(&rel).is_file() {
                textures.insert(name, server.load(rel));
            }
        }
        Self { scenes, textures }
    }

    pub(crate) fn scene(&self, key: &str) -> Option<Handle<Scene>> {
        self.scenes.get(key).cloned()
    }

    pub(crate) fn texture(&self, name: &str) -> Option<Handle<Image>> {
        self.textures.get(name).cloned()
    }

    pub(crate) fn powerup_icon(&self, seq: u8) -> Option<Handle<Image>> {
        let key = match seq {
            6 => "powerup_icon_6.png",
            7 => "powerup_icon_7.png",
            8 => "powerup_icon_8.png",
            9 => "powerup_icon_9.png",
            10 => "powerup_icon_10.png",
            11 => "powerup_icon_11.png",
            12 => "powerup_icon_12.png",
            _ => return None,
        };
        self.texture(key)
    }
}
