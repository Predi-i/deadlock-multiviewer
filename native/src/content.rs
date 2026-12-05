use std::{collections::HashMap, path::Path};

pub(crate) mod essence_bomb;
pub(crate) mod life_drain;
pub(crate) mod particle_programs;

pub(crate) struct Labels {
    heroes: HashMap<u32, String>,
    abilities: HashMap<String, String>,
}

impl Labels {
    pub(crate) fn load(assets: &Path) -> Self {
        let heroes = std::fs::read(assets.join("hero-names.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let abilities = std::fs::read(assets.join("combat/ability-names.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { heroes, abilities }
    }

    pub(crate) fn hero(&self, id: u32) -> Option<&str> {
        self.heroes.get(&id).map(String::as_str)
    }

    pub(crate) fn ability(&self, name: &str) -> Option<&str> {
        self.abilities.get(name).map(String::as_str)
    }
}
