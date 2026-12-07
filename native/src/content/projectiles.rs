use serde::Deserialize;
use std::{collections::HashMap, fs, path::Path};

pub(crate) const DIRECTORY: &str = "combat/projectiles";

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ParticleVisual {
    Model {
        asset: String,
    },
    Sprite {
        asset: String,
        radius: f32,
        tint: [u8; 4],
        additive: bool,
    },
}

#[derive(Default)]
pub(crate) struct ProjectileCatalog(HashMap<u64, ParticleVisual>);

impl ProjectileCatalog {
    pub(crate) fn load(assets: &Path) -> anyhow::Result<Self> {
        let path = assets.join(DIRECTORY).join("catalog.json");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let entries: HashMap<String, ParticleVisual> = serde_json::from_slice(&fs::read(path)?)?;
        Ok(Self(
            entries
                .into_iter()
                .map(|(id, visual)| Ok((u64::from_str_radix(&id, 16)?, visual)))
                .collect::<Result<_, std::num::ParseIntError>>()?,
        ))
    }

    pub(crate) fn get(&self, id: u64) -> Option<&ParticleVisual> {
        self.0.get(&id)
    }
}
