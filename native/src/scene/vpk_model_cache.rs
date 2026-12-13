//! Shared VPK `.vmdl_c` metadata & async mesh cache for world objectives, dynamic props,
//! and hero model overrides.
//!
//! Reads directly from `pak01_dir.vpk` (via `crate::vpk::shared_pak01()`):
//! - Maps Source 2 64-bit model resource IDs to canonical `.vmdl` paths.
//! - Extracts `.vmdl_c` mesh group masks (`m_refMeshGroupMasks`) and `.vmat_c` alpha-test
//!   material flags (`F_ALPHA_TEST = 1 && F_TRANSLUCENT != 1`) so pre-exported GLBs render
//!   with accurate mesh-group visibility and depth-writing alpha-cutout masks.
//! - Decodes arbitrary `.vmdl_c` models on a background thread via `source2_model::RenderModel`
//!   so spawned gameplay props, deployables, summons, and hero transforms render automatically
//!   without manual GLB export lists.

use crate::vpk::{
    PathScope, ResourcePaths, compiled_path, normalize_canonical, pak01_path, read_kv3, shared_pak01,
};
use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use source2_model::{
    kv3::KvValue,
    vmesh::MaterialAlphaMode,
    vpk_extract::VpkArchive,
    RenderModel,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

#[derive(Clone, Debug, Default)]
pub(crate) struct VmdlMeta {
    pub(crate) ref_mesh_group_masks: Vec<u64>,
    #[allow(dead_code)]
    pub(crate) default_mesh_group_mask: u64,
    /// Lowercase material basenames whose `.vmat_c` sets `F_ALPHA_TEST = 1` without `F_TRANSLUCENT = 1`.
    pub(crate) alpha_test_materials: HashSet<String>,
}

pub(crate) struct DecodedVpkPart {
    pub(crate) mesh: Handle<Mesh>,
    pub(crate) base_tex: Option<Handle<Image>>,
    pub(crate) base_color_factor: [f32; 4],
    pub(crate) emissive_factor: Option<[f32; 3]>,
    pub(crate) alpha_mode: AlphaMode,
    pub(crate) mesh_group_mask: u64,
}

pub(crate) struct DecodedVpkModel {
    pub(crate) parts: Vec<DecodedVpkPart>,
}

enum DecodeResult {
    Loaded {
        model_id: u64,
        render_model: RenderModel,
        meta: VmdlMeta,
    },
    Failed(u64),
}

struct AsyncModelWorker {
    tx: mpsc::Sender<(u64, String)>,
    rx: Mutex<mpsc::Receiver<DecodeResult>>,
}

impl AsyncModelWorker {
    fn spawn(vpk_path: PathBuf, vpk: Arc<VpkArchive>) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<(u64, String)>();
        let (res_tx, res_rx) = mpsc::channel::<DecodeResult>();
        let _ = std::thread::Builder::new()
            .name("vpk-world-models".to_owned())
            .spawn(move || {
                while let Ok((model_id, canonical)) = req_rx.recv() {
                    let compiled = compiled_path(&canonical);
                    let meta = read_vmdl_meta(&vpk, &canonical);
                    match source2_model::decode_model_render_model(&vpk_path, &compiled) {
                        Ok(render_model) if !render_model.primitives.is_empty() => {
                            let _ = res_tx.send(DecodeResult::Loaded {
                                model_id,
                                render_model,
                                meta,
                            });
                        }
                        _ => {
                            let _ = res_tx.send(DecodeResult::Failed(model_id));
                        }
                    }
                }
            });
        Self {
            tx: req_tx,
            rx: Mutex::new(res_rx),
        }
    }
}

#[derive(Resource)]
pub(crate) struct VpkModelCache {
    vpk: Option<Arc<VpkArchive>>,
    paths: Arc<ResourcePaths>,
    meta_cache: HashMap<u64, VmdlMeta>,
    models: HashMap<u64, Option<DecodedVpkModel>>,
    pending: HashSet<u64>,
    worker: Option<AsyncModelWorker>,
}

impl Default for VpkModelCache {
    fn default() -> Self {
        let vpk = shared_pak01();
        let paths = vpk
            .as_ref()
            .map(|archive| ResourcePaths::for_archive(archive, PathScope::All))
            .unwrap_or_default();
        let worker = vpk
            .as_ref()
            .zip(pak01_path())
            .map(|(archive, path)| AsyncModelWorker::spawn(path, Arc::clone(archive)));
        Self {
            vpk,
            paths,
            meta_cache: HashMap::new(),
            models: HashMap::new(),
            pending: HashSet::new(),
            worker,
        }
    }
}

impl VpkModelCache {
    #[cfg(test)]
    pub(crate) fn resource_paths(&self) -> &Arc<ResourcePaths> {
        &self.paths
    }

    #[allow(dead_code)]
    pub(crate) fn model_path(&self, model_id: u64) -> Option<&str> {
        self.paths.models.get(&model_id).map(String::as_str)
    }

    pub(crate) fn meta(&mut self, model_id: u64) -> &VmdlMeta {
        if !self.meta_cache.contains_key(&model_id) {
            let meta = self
                .vpk
                .as_ref()
                .zip(self.paths.models.get(&model_id))
                .map(|(vpk, path)| read_vmdl_meta(vpk, path))
                .unwrap_or_default();
            self.meta_cache.insert(model_id, meta);
        }
        &self.meta_cache[&model_id]
    }

    /// Drain completed background decodes into Bevy `Mesh` and `Image` assets (bounded per frame).
    pub(crate) fn poll_decoded(
        &mut self,
        meshes: &mut Assets<Mesh>,
        images: &mut Assets<Image>,
        max_per_frame: usize,
    ) {
        let Some(worker) = &self.worker else {
            return;
        };
        let mut drained = Vec::new();
        if let Ok(rx) = worker.rx.try_lock() {
            for _ in 0..max_per_frame {
                match rx.try_recv() {
                    Ok(item) => drained.push(item),
                    Err(_) => break,
                }
            }
        }
        for item in drained {
            match item {
                DecodeResult::Loaded {
                    model_id,
                    render_model,
                    meta,
                } => {
                    self.pending.remove(&model_id);
                    let built = build_decoded_model(&render_model, &meta, meshes, images);
                    self.meta_cache.insert(model_id, meta);
                    self.models.insert(model_id, built);
                }
                DecodeResult::Failed(model_id) => {
                    self.pending.remove(&model_id);
                    self.models.insert(model_id, None);
                }
            }
        }
    }

    /// Request or retrieve a decoded VPK model by Source 2 resource ID.
    pub(crate) fn get_or_queue(&mut self, model_id: u64) -> Option<&DecodedVpkModel> {
        if let Some(entry) = self.models.get(&model_id) {
            return entry.as_ref();
        }
        if !self.pending.contains(&model_id)
            && let Some(path) = self.paths.models.get(&model_id).cloned()
            && !path.starts_with("maps/")
            && let Some(worker) = &self.worker
        {
            self.pending.insert(model_id);
            let _ = worker.tx.send((model_id, path));
        }
        None
    }
}

pub(crate) fn read_vmdl_meta(vpk: &VpkArchive, canonical_vmdl: &str) -> VmdlMeta {
    let Ok(kv) = read_kv3(vpk, canonical_vmdl) else {
        return VmdlMeta::default();
    };
    let ref_mesh_group_masks: Vec<u64> = kv
        .get("m_refMeshGroupMasks")
        .and_then(KvValue::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    KvValue::UInt(u) => Some(*u),
                    KvValue::Int(i) if *i >= 0 => Some(*i as u64),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let default_mesh_group_mask = kv
        .get("m_nDefaultMeshGroupMask")
        .and_then(|v| match v {
            KvValue::UInt(u) => Some(*u),
            KvValue::Int(i) if *i >= 0 => Some(*i as u64),
            _ => None,
        })
        .unwrap_or(u64::MAX);

    let mut alpha_test_materials = HashSet::new();
    if let Some(groups) = kv.get("m_materialGroups").and_then(KvValue::as_array) {
        for group in groups {
            if let Some(mats) = group.get("m_materials").and_then(KvValue::as_array) {
                for mat_val in mats {
                    if let Some(mat_path) = mat_val.as_string()
                        && vmat_is_alpha_test_only(vpk, mat_path)
                    {
                        let base = normalize_canonical(mat_path);
                        let name = base
                            .rsplit('/')
                            .next()
                            .unwrap_or(&base)
                            .trim_end_matches(".vmat")
                            .to_owned();
                        alpha_test_materials.insert(name);
                    }
                }
            }
        }
    }

    VmdlMeta {
        ref_mesh_group_masks,
        default_mesh_group_mask,
        alpha_test_materials,
    }
}

fn vmat_is_alpha_test_only(vpk: &VpkArchive, vmat_path: &str) -> bool {
    let Ok(kv) = read_kv3(vpk, vmat_path) else {
        return false;
    };
    let mut alpha_test = false;
    let mut translucent = false;
    let mut additive = false;
    let mut npr_lighting = false;
    if let Some(int_params) = kv.get("m_intParams").and_then(KvValue::as_array) {
        for param in int_params {
            let Some(name) = param.get("m_name").and_then(KvValue::as_string) else {
                continue;
            };
            let val = param
                .get("m_nValue")
                .and_then(|v| match v {
                    KvValue::Int(i) => Some(*i),
                    KvValue::UInt(u) => Some(*u as i64),
                    _ => None,
                })
                .unwrap_or(0);
            if name == "F_ALPHA_TEST" && val != 0 {
                alpha_test = true;
            } else if name == "F_TRANSLUCENT" && val != 0 {
                translucent = true;
            } else if name == "F_ADDITIVE_BLEND" && val != 0 {
                additive = true;
            } else if name == "F_USE_NPR_LIGHTING" && val != 0 {
                npr_lighting = true;
            }
        }
    }
    if additive {
        return false;
    }
    if alpha_test && !translucent {
        return true;
    }
    // Source 2 character/Patron materials (e.g. patron_sapphire_body/hands/body_02, patron_amber_body)
    // combine F_TRANSLUCENT with F_USE_NPR_LIGHTING (solid character body shader with rim/alpha effects),
    // whereas pure glass/beams/domes do not set F_USE_NPR_LIGHTING. In standard Bevy/glTF PBR,
    // rendering solid character bodies with AlphaMode::Blend disables depth writes and breaks sorting.
    translucent && npr_lighting
}

fn build_decoded_model(
    render_model: &RenderModel,
    meta: &VmdlMeta,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
) -> Option<DecodedVpkModel> {
    let mut parts = Vec::new();
    let mut tex_cache: HashMap<usize, Option<Handle<Image>>> = HashMap::new();

    for (prim_idx, prim) in render_model.primitives.iter().enumerate() {
        if prim.positions.len() < 9 || prim.indices.len() < 3 {
            continue;
        }
        let mat_info = render_model.materials.get(prim.material);
        if let Some(m) = mat_info {
            let lower = m.name.to_ascii_lowercase();
            if lower.contains("refract") || lower.contains("warp") || lower.contains("nodraw") {
                continue;
            }
        }
        let vert_count = prim.positions.len() / 3;
        let positions: Vec<[f32; 3]> = prim
            .positions
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let normals: Vec<[f32; 3]> = match &prim.normals {
            Some(n) if n.len() == prim.positions.len() => {
                n.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
            }
            _ => vec![[0.0, 1.0, 0.0]; vert_count],
        };
        let uvs: Vec<[f32; 2]> = match &prim.texcoords {
            Some(uv) if uv.len() == vert_count * 2 => {
                uv.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
            }
            _ => vec![[0.0, 0.0]; vert_count],
        };
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        mesh.insert_indices(Indices::U32(prim.indices.clone()));

        let base_tex = tex_cache
            .entry(prim.material)
            .or_insert_with(|| {
                let png = mat_info?.base_color_png.as_deref()?;
                let mut img = Image::from_buffer(
                    png,
                    bevy::image::ImageType::Extension("png"),
                    bevy::image::CompressedImageFormats::NONE,
                    true,
                    ImageSampler::default(),
                    RenderAssetUsages::RENDER_WORLD,
                )
                .ok()?;
                if let Some(data) = img.data.as_mut()
                    && data.len() >= 4
                    && data.chunks_exact(4).all(|px| px[3] <= 5)
                {
                    for px in data.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
                Some(images.add(img))
            })
            .clone();

        let (base_color_factor, emissive_factor, alpha_mode) = match mat_info {
            Some(m) => {
                let mat_base = m
                    .name
                    .rsplit('/')
                    .next()
                    .unwrap_or(&m.name)
                    .trim_end_matches(".vmat")
                    .to_ascii_lowercase();
                let mode = if meta.alpha_test_materials.contains(&mat_base) {
                    AlphaMode::Mask(0.3)
                } else {
                    match m.alpha_mode {
                        MaterialAlphaMode::Opaque => AlphaMode::Opaque,
                        MaterialAlphaMode::Mask => AlphaMode::Mask(m.alpha_cutoff),
                        MaterialAlphaMode::Blend => AlphaMode::Blend,
                    }
                };
                (m.base_color_factor, m.emissive_factor, mode)
            }
            None => ([1.0, 1.0, 1.0, 1.0], None, AlphaMode::Opaque),
        };

        let mesh_group_mask = meta
            .ref_mesh_group_masks
            .get(prim_idx)
            .copied()
            .unwrap_or(u64::MAX);

        parts.push(DecodedVpkPart {
            mesh: meshes.add(mesh),
            base_tex,
            base_color_factor,
            emissive_factor,
            alpha_mode,
            mesh_group_mask,
        });
    }

    (!parts.is_empty()).then_some(DecodedVpkModel { parts })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vmdl_meta_extracts_patron_and_core_mesh_group_masks_and_sapphire_alpha_test() {
        let Some(vpk) = shared_pak01() else {
            return;
        };

        let amber = read_vmdl_meta(&vpk, "models/npc/patron_amber/patron_amber.vmdl");
        assert_eq!(amber.ref_mesh_group_masks, vec![31, 31, 30, 28, 24, 16]);
        // At default mg=1, base & coat are visible while beam1..4 (masks 30,28,24,16) are hidden.
        let amber_visible_at_mg1: Vec<bool> = amber
            .ref_mesh_group_masks
            .iter()
            .map(|&m| (m & 1) != 0)
            .collect();
        assert_eq!(
            amber_visible_at_mg1,
            vec![true, true, false, false, false, false]
        );

        let sapphire = read_vmdl_meta(&vpk, "models/npc/patron_sapphire/patron_sapphire.vmdl");
        assert_eq!(sapphire.ref_mesh_group_masks, vec![1, 2]);
        assert!(
            sapphire.alpha_test_materials.contains("patron_sapphire_body"),
            "patron_sapphire_body.vmat_c uses F_ALPHA_TEST=1 and must be detected for Mask fixup"
        );

        let core = read_vmdl_meta(&vpk, "models/npc/core_sapphire/core_sapphire.vmdl");
        assert_eq!(core.ref_mesh_group_masks, vec![3, 1]);
        // mg=2 (core_off): outer shell visible (3&2!=0), inner glow hidden (1&2==0)
        // mg=1 (core_on): both outer shell & inner glow visible
        assert!((core.ref_mesh_group_masks[1] & 2) == 0);
        assert!((core.ref_mesh_group_masks[1] & 1) != 0);
    }

    #[test]
    fn vpk_decodes_dynamic_gameplay_prop_and_ability_models_to_nonempty_meshes() {
        let Some(vpk_path) = pak01_path() else {
            return;
        };
        let models = [
            "models/abilities/ice_dome.vmdl",
            "models/abilities/engineer_wall_physics.vmdl",
            "models/heroes_wip/mcginnis/healing_canister/healing_canister.vmdl",
            "models/particle/cowboy_launchpad.vmdl",
            "models/abilities/pocket_briefcase_model.vmdl",
            "models/abilities/pocket_frog_small.vmdl",
            "models/particle/dynamo_gravity_wave_fx_model.vmdl",
        ];
        for path in models {
            let compiled = compiled_path(path);
            let rm = source2_model::decode_model_render_model(&vpk_path, &compiled)
                .unwrap_or_else(|e| panic!("failed to decode {path}: {e:#}"));
            let total_tris: usize = rm.primitives.iter().map(|p| p.indices.len() / 3).sum();
            assert!(total_tris > 0, "{path} must decode to >0 triangles");
        }
    }
}

#[cfg(test)]
mod hero_override_tests {
    use super::*;
    use crate::{
        director::Director,
        match_state::{Frame, Player},
        scene::{TeamGlow, actors, objectives, world_props},
        ziplines::Tracks,
    };
    use bevy::camera::visibility::{RenderLayers, VisibilityPlugin};

    // Exercise the real cache, spawn, scheduling and visibility propagation. Only the
    // worker's response is injected, so this needs neither a VPK nor a renderer.
    fn viewer() -> (
        App,
        mpsc::Receiver<(u64, String)>,
        mpsc::Sender<DecodeResult>,
    ) {
        let (tx, requests) = mpsc::channel();
        let (responses, rx) = mpsc::channel();
        let mut paths = ResourcePaths::default();
        paths.models.insert(41, "models/test.vmdl".into());
        paths.models.insert(42, "models/other.vmdl".into());
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            bevy::asset::AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
            TransformPlugin,
            VisibilityPlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_asset::<bevy::gltf::Gltf>()
        .init_resource::<bevy::scene::SceneSpawner>()
        .init_resource::<Tracks>()
        .insert_resource(Director::new("no-test-assets".into(), vec![], None))
        .insert_resource(VpkModelCache {
            vpk: None,
            paths: Arc::new(paths),
            meta_cache: default(),
            models: default(),
            pending: default(),
            worker: Some(AsyncModelWorker {
                tx,
                rx: Mutex::new(rx),
            }),
        })
        .add_systems(Startup, setup)
        .add_systems(Update, actors::update_actors);
        world_props::register(&mut app);
        (app, requests, responses)
    }

    fn setup(
        mut commands: Commands,
        mut meshes: ResMut<Assets<Mesh>>,
        mut materials: ResMut<Assets<StandardMaterial>>,
        director: Res<Director>,
    ) {
        let glow = TeamGlow {
            amber: default(),
            blue: default(),
        };
        actors::spawn(&mut commands, &mut meshes, &mut materials, &glow);
        objectives::spawn(&mut commands, &mut meshes, &mut materials, &director);
        commands.insert_resource(glow);
    }

    fn player(model_override: Option<u64>) -> Player {
        Player {
            slot: 1,
            controller_index: 1,
            pawn_index: 101,
            hero: 1,
            team: 2,
            name: "test".into(),
            position: [0.; 3],
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            hp: 100,
            max_hp: 100,
            hidden: false,
            scale: 1.,
            model_override,
            flags: default(),
            animation: default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    fn decoded(model_id: u64, mask: u64) -> DecodeResult {
        DecodeResult::Loaded {
            model_id,
            render_model: RenderModel {
                primitives: vec![source2_model::RenderPrimitive {
                    positions: vec![0., 0., 0., 1., 0., 0., 0., 1., 0.],
                    normals: None,
                    texcoords: None,
                    joints: None,
                    weights: None,
                    indices: vec![0, 1, 2],
                    material: 0,
                    mesh_group_mask: mask,
                }],
                materials: vec![],
                skeleton: None,
                default_mesh_group_mask: 1,
            },
            meta: VmdlMeta {
                ref_mesh_group_masks: vec![mask],
                ..default()
            },
        }
    }

    // Count visible base and replacement meshes separately, excluding the HP layers.
    fn step(app: &mut App, tick: i32, players: Vec<Player>) -> [usize; 2] {
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            director.timeline.clock = f64::from(tick);
            director.timeline.latch(&Frame {
                tick,
                players,
                effects: vec![],
                objectives: vec![],
                projectiles: vec![],
                world_props: vec![],
                links: vec![],
                native_particles: vec![],
                world_effects: vec![],
                pickups: vec![],
                urns: vec![],
                urn_return: None,
                rifts: vec![],
                match_time_secs: None,
            });
        }
        app.update();
        let world = app.world_mut();
        let mut visible = [0; 2];
        let mut meshes =
            world.query_filtered::<(&InheritedVisibility, Option<&RenderLayers>), With<Mesh3d>>();
        for (vis, layers) in meshes.iter(world) {
            if vis.get() {
                match layers {
                    Some(l) if l.intersects(&RenderLayers::layer(1)) => visible[0] += 1,
                    None => visible[1] += 1,
                    _ => {}
                }
            }
        }
        visible
    }

    // Counterexample uses either scene route's common PropKey with an injected
    // warm model, so asynchronous I/O cannot hide the stale root.
    #[test]
    fn world_prop_reentry_retires_stale_root_without_a_rendered_gap() {
        use crate::match_state::world_props::WorldProp;
        use world_props::DynamicWorldProp;

        fn sample(app: &mut App, tick: i32, prop: WorldProp) -> (Entity, bool) {
            {
                let mut director = app.world_mut().resource_mut::<Director>();
                director.timeline.clock = f64::from(tick);
                director.timeline.latch(&Frame {
                    tick,
                    world_props: vec![prop],
                    players: vec![],
                    effects: vec![],
                    objectives: vec![],
                    projectiles: vec![],
                    links: vec![],
                    native_particles: vec![],
                    world_effects: vec![],
                    pickups: vec![],
                    urns: vec![],
                    urn_return: None,
                    rifts: vec![],
                    match_time_secs: None,
                });
            }
            app.update();
            let world = app.world_mut();
            let mut roots = world.query_filtered::<Entity, With<DynamicWorldProp>>();
            let root = roots.single(world).expect("exactly one current model root");
            let mut parts = world.query_filtered::<(&ChildOf, &InheritedVisibility), With<Mesh3d>>();
            let mut parts = parts.iter(world).filter(|(parent, _)| parent.parent() == root);
            let visible = parts.next().expect("warm model scene part").1.get();
            assert!(parts.next().is_none(), "one mesh, no other owner");
            (root, visible)
        }

        for focus in [false, true] {
            let (mut app, requests, responses) = viewer();
            app.world_mut().resource_mut::<Director>().focus = focus;
            responses.send(decoded(41, 1)).unwrap();
            let p = WorldProp {
                entity_index: 73, serial: 7, visible_since: 100, model: 41,
                position: [10., 20., 30.], rotation: None, scale: 1., team: 0,
                render_color: [255; 4], translucent: false, mesh_group_mask: 1,
            };
            let (before, shown) = sample(&mut app, 120, p);
            assert!(shown);
            assert_eq!(sample(&mut app, 120, p), (before, true));
            // An appearance update on the same lifetime may hide a part but
            // should not create a replacement root. The VPK control passes.
            assert_eq!(sample(&mut app, 120, WorldProp { mesh_group_mask: 0, ..p }), (before, false));

            let reused = WorldProp { serial: 8, visible_since: 120, ..p };
            let (new_serial, shown) = sample(&mut app, 121, reused);
            assert!(shown);
            assert_ne!(before, new_serial, "an actual serial replacement already reallocates once");
            assert!(app.world().get::<DynamicWorldProp>(before).is_none());
            assert_eq!(sample(&mut app, 121, reused), (new_serial, true));

            // PVS leave/re-entry happened between samples; no absent scene
            // frame was rendered. Same index/serial/model, new visible interval.
            let (reentered, shown) = sample(&mut app, 121, WorldProp { visible_since: 121, ..reused });
            assert!(shown);
            assert!(requests.try_recv().is_err(), "warm model must not trigger I/O");
            assert_ne!(new_serial, reentered, "must revoke the root at exact visibility-lifetime change");
            assert!(app.world().get::<DynamicWorldProp>(new_serial).is_none());
        }
    }

    #[test]
    fn hero_override_handoff_has_one_visible_mesh_through_decode() {
        let (mut app, requests, responses) = viewer();
        let normal = step(&mut app, 1, vec![player(None)]);
        let cold = step(&mut app, 2, vec![player(Some(41))]);
        assert_eq!(requests.try_recv().unwrap().0, 41);
        let pending = step(&mut app, 3, vec![player(Some(41))]);
        assert!(requests.try_recv().is_err());
        responses.send(decoded(41, 1)).unwrap();
        let warm = step(&mut app, 4, vec![player(Some(41))]);
        let ordinary = step(&mut app, 5, vec![player(None)]);
        let frames = [normal, cold, pending, warm, ordinary];
        assert_eq!(frames.map(|[base, replacement]| base + replacement), [1; 5]);
        assert_eq!(frames, [[1, 0], [1, 0], [1, 0], [0, 1], [1, 0]]);
    }

    #[test]
    fn hero_override_handoff_rejects_stale_failed_missing_and_masked_models() {
        let (mut app, _requests, responses) = viewer();
        responses.send(decoded(41, 1)).unwrap();
        step(&mut app, 100, vec![player(None)]);
        assert_eq!(step(&mut app, 101, vec![player(Some(41))]), [0, 1]);
        assert_eq!(step(&mut app, 102, vec![player(Some(42))]), [1, 0]);
        responses.send(DecodeResult::Failed(42)).unwrap();
        assert_eq!(step(&mut app, 103, vec![player(Some(42))]), [1, 0]);
        assert_eq!(step(&mut app, 104, vec![player(Some(42))]), [1, 0]);
        assert_eq!(step(&mut app, 105, vec![player(Some(41))]), [0, 1]);
        assert_eq!(step(&mut app, 10, vec![player(Some(99))]), [1, 0]);
        responses.send(decoded(43, 0)).unwrap();
        assert_eq!(step(&mut app, 11, vec![player(Some(43))]), [1, 0]);
        let changed = Player {
            hero: 2,
            pawn_index: 202,
            ..player(Some(41))
        };
        assert_eq!(step(&mut app, 12, vec![changed]), [0, 1]);
        assert_eq!(step(&mut app, 13, vec![]), [0, 0]);
    }

    #[test]
    fn hero_override_handoff_keeps_explicit_hide_and_corpse_rules() {
        let (mut app, _requests, responses) = viewer();
        responses.send(decoded(41, 1)).unwrap();
        let hidden = Player {
            hidden: true,
            ..player(Some(41))
        };
        assert_eq!(step(&mut app, 1, vec![hidden.clone()]), [0, 0]);
        assert_eq!(step(&mut app, 2, vec![player(Some(41))]), [0, 1]);
        assert_eq!(step(&mut app, 3, vec![hidden.clone()]), [0, 0]);
        let dead = Player { hp: 0, ..hidden };
        assert_eq!(step(&mut app, 4, vec![dead.clone()]), [1, 0]);
        assert_eq!(step(&mut app, 1000, vec![dead]), [0, 0]);
    }
}
