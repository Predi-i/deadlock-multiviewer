use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{Entry, FeedPlans, PACK, Program, Shape, compile, resource_path};
use crate::source2_resource::resource_id;

#[derive(Clone, Default)]
pub(crate) struct Catalog(Option<Arc<Package>>);

struct Package {
    directory: PathBuf,
    entries: BTreeMap<u64, Entry>,
    compiled: Mutex<HashMap<u64, Option<Arc<Program>>>>,
}

impl Catalog {
    pub(crate) fn load(assets: &Path) -> Result<Self> {
        let directory = assets.join(PACK);
        let path = directory.join("catalog.json");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let source: Vec<Entry> = serde_json::from_slice(&fs::read(path)?)?;
        let mut entries = BTreeMap::new();
        for entry in source {
            ensure!(
                resource_path(&entry.source, ".vpcf"),
                "Invalid particle source {}",
                entry.source
            );
            let id = resource_id(&entry.source);
            ensure!(
                !entries.contains_key(&id),
                "Duplicate particle program {}",
                entry.source
            );
            entries.insert(id, entry);
        }
        Ok(Self(Some(Arc::new(Package {
            directory,
            entries,
            compiled: Mutex::default(),
        }))))
    }

    pub(crate) fn program(&self, id: u64) -> Option<Arc<Program>> {
        let package = self.0.as_ref()?;
        let entry = package.entries.get(&id)?;
        let mut compiled = package.compiled.lock().expect("particle catalog cache");
        compiled
            .entry(id)
            .or_insert_with(|| match compile(&package.directory, entry) {
                Ok(program) => Some(Arc::new(program)),
                Err(error) => {
                    eprintln!("Particle {}: {error:#}", entry.source);
                    None
                }
            })
            .clone()
    }

    pub(crate) fn plans(&self) -> FeedPlans {
        FeedPlans {
            catalog: self.0.as_ref().map(|_| self.clone()),
            ..FeedPlans::default()
        }
    }

    pub(crate) fn write_report(&self, path: &Path) -> Result<()> {
        let report: BTreeMap<_, _> = self.0.iter().flat_map(|package| package.entries.keys())
            .filter_map(|&id| self.program(id).map(|program| (id, program)))
            .map(|(id, program)| {
                let layers: Vec<_> = program.layers.iter().map(|layer| json!({
                    "shape": match layer.shape { Shape::Rope => "rope", Shape::Trail => "trail", Shape::Sprite => "sprite" },
                    "radius_inches": layer.radius, "seconds": layer.seconds, "delay": layer.delay,
                    "additive": layer.additive, "uv": layer.uv, "source_texture": layer.textures[0][0],
                    "max_screen_size": layer.max_screen_size, "size_fade": layer.size_fade, "tint_stops": layer.gradient,
                })).collect();
                (format!("{id:016x}"), json!({"layers": layers, "unsupported": program.unsupported}))
            }).collect();
        serde_json::to_writer_pretty(fs::File::create_new(path)?, &report)?;
        Ok(())
    }

    pub(crate) fn write_runtime_catalog(&self, output: &Path) -> Result<()> {
        let mut entries: Vec<_> = self
            .0
            .iter()
            .flat_map(|package| &package.entries)
            .filter_map(|(&id, entry)| self.program(id).is_some().then_some(entry))
            .collect();
        entries.sort_unstable_by(|a, b| a.source.cmp(&b.source));
        serde_json::to_writer_pretty(fs::File::create_new(output)?, &entries)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn indexing_a_package_defers_definition_reads_and_caches_missing_graphs() {
        let catalog = Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")).unwrap();
        let Some(package) = catalog.0.as_ref() else {
            return;
        };
        assert!(package.compiled.lock().unwrap().is_empty());

        let id = resource_id("particles/weapon_fx/bull/bull_muzzle_flash.vpcf");
        if !package.entries.contains_key(&id) {
            return;
        }
        let first = catalog.program(id).unwrap();
        let other = catalog.clone().program(id).unwrap();
        assert!(Arc::ptr_eq(&first, &other));
        assert_eq!(package.compiled.lock().unwrap().len(), 1);
    }

    #[test]
    fn repeated_child_definitions_keep_each_delay_and_stop_on_ancestral_cycles() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let package =
            std::env::temp_dir().join(format!("multiviewer-graph-{}-{unique}", std::process::id()));
        let definitions = package.join("particles");
        fs::create_dir_all(&definitions).unwrap();
        let root = json!({
            "_class": "CParticleSystemDefinition",
            "m_Children": [
                {"m_ChildRef": "particles/child.vpcf", "m_flDelay": 0.25},
                {"m_ChildRef": "particles/child.vpcf", "m_flDelay": 0.5}
            ]
        });
        let child = json!({
            "_class": "CParticleSystemDefinition",
            "m_Emitters": [{"_class": "C_OP_InstantaneousEmitter"}],
            "m_Initializers": [{"_class": "C_INIT_CreateWithinSphereTransform"}],
            "m_Renderers": [{"_class": "C_OP_RenderSprites", "m_vecTexturesInput": [
                {"m_hTexture": "particles/card.vtex"}
            ]}],
            "m_Children": [{"m_ChildRef": "particles/root.vpcf"}]
        });
        fs::write(definitions.join("root.vpcf.json"), root.to_string()).unwrap();
        fs::write(definitions.join("child.vpcf.json"), child.to_string()).unwrap();
        fs::write(definitions.join("card.png"), []).unwrap();
        let result = compile(
            &package,
            &Entry {
                source: "particles/root.vpcf".into(),
                trigger: None,
            },
        );
        fs::remove_dir_all(package).unwrap();
        let program = result.unwrap();
        assert_eq!(
            program
                .layers
                .iter()
                .map(|layer| layer.delay)
                .collect::<Vec<_>>(),
            [0.25, 0.5]
        );
        assert_eq!(program.streams.len(), 2);
        assert!(
            program
                .unsupported
                .contains("particles/child.vpcf: cyclic child particles/root.vpcf")
        );
    }
}
