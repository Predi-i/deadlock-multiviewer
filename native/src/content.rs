use std::{collections::HashMap, path::Path};

pub(crate) mod essence_bomb;
pub(crate) mod life_drain;
pub(crate) mod particle_programs;
pub(crate) mod pickups;
pub(crate) mod projectiles;

pub(crate) struct Labels {
    heroes: HashMap<u32, String>,
}

impl Labels {
    pub(crate) fn load(assets: &Path) -> Self {
        let heroes = std::fs::read(assets.join("hero-names.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { heroes }
    }

    pub(crate) fn hero(&self, id: u32) -> Option<&str> {
        self.heroes.get(&id).map(String::as_str)
    }
}
