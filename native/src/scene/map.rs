use crate::{
    camera_clip::CameraClip,
    director::Director,
    ingest::Relay,
    map_vpk::{
        self,
        materials::{LightmapData, SkyboxData, TextureArrayData},
        ziplines::ZiplineRoute,
    },
    preview_clusters_format::PreviewClustersRaw,
    voxel_vis::VoxelVisibility,
};
use bevy::prelude::*;
use std::{
    path::PathBuf,
    sync::{Mutex, mpsc},
    thread,
};

#[derive(Component)]
pub(crate) struct MapScene;

pub(crate) struct PendingMapPayload {
    pub(crate) clusters: PreviewClustersRaw,
    pub(crate) vis: VoxelVisibility,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) lightmap: LightmapData,
    pub(crate) skybox: Option<SkyboxData>,
    pub(crate) ziplines: Vec<ZiplineRoute>,
    pub(crate) camera_clip: CameraClip,
}

#[derive(Clone)]
pub(crate) enum PendingStartSource {
    Relay(Relay),
    Match(u64),
    DemoStream(PathBuf),
}

#[derive(Resource)]
pub(crate) struct AsyncMapLoader {
    rx: Option<Mutex<mpsc::Receiver<anyhow::Result<PendingMapPayload>>>>,
    pending_source: Option<PendingStartSource>,
    pub(super) initial_status: String,
}

impl AsyncMapLoader {
    pub(crate) fn spawn_background(
        assets: PathBuf,
        pending_source: Option<PendingStartSource>,
    ) -> Self {
        let warm = map_vpk::is_cache_warm(&assets);
        let initial_status = if warm {
            "Loading Midtown…".to_owned()
        } else {
            "Building Midtown cache (one-time after map update, ~1–2 min)…".to_owned()
        };
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("midtown-map".into())
            .spawn(move || {
                let res = map_vpk::load_or_build_map(&assets).map(|loaded| {
                    let camera_clip = CameraClip::from_triangles(loaded.collision_tris);
                    PendingMapPayload {
                        clusters: loaded.clusters,
                        vis: loaded.vis,
                        albedo_pages: loaded.albedo_pages,
                        lightmap: loaded.lightmap,
                        skybox: loaded.skybox,
                        ziplines: loaded.ziplines,
                        camera_clip,
                    }
                });
                let _ = tx.send(res);
            });
        Self {
            rx: Some(Mutex::new(rx)),
            pending_source,
            initial_status,
        }
    }

    pub(crate) fn set_pending_source(&mut self, source: PendingStartSource) {
        self.pending_source = Some(source);
    }
}

#[derive(Resource, Default)]
pub(crate) struct MidtownReady {
    atlas: Option<Handle<Image>>,
    preview_textures: Vec<Handle<Image>>,
    failed: bool,
    ready: bool,
    pub(crate) status: String,
}

impl MidtownReady {
    #[cfg(test)]
    pub(crate) fn ready_for_camera_test() -> Self {
        Self {
            ready: true,
            ..default()
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn ready(&self) -> bool {
        self.ready
    }

    pub(crate) fn ready_for_capture(&self, _director: &Director) -> bool {
        self.ready
    }

    pub(super) fn required_images(&self) -> impl Iterator<Item = AssetId<Image>> + '_ {
        self.atlas
            .iter()
            .chain(&self.preview_textures)
            .map(Handle::id)
    }
}

pub(super) fn spawn(commands: &mut Commands, initial_status: String) {
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.68, 0.78, 0.95),
        brightness: 480.,
        ..default()
    });
    // Main key light for dynamic heroes/objectives matching Midtown dusk without shadow-cascade cost.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.89, 0.76),
            illuminance: 1700.,
            shadows_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.84, -0.57, 0.)),
    ));
    commands.insert_resource(MidtownReady {
        status: initial_status,
        ..default()
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn poll_async_map(
    mut commands: Commands,
    mut loader: ResMut<AsyncMapLoader>,
    mut map: ResMut<MidtownReady>,
    mut camera_clip: ResMut<CameraClip>,
    mut director: ResMut<Director>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let Some(rx_lock) = loader.rx.as_mut() else {
        return;
    };
    let rx = rx_lock.get_mut().expect("main thread");
    match rx.try_recv() {
        Ok(Ok(payload)) => {
            loader.rx = None;
            let page_handles = crate::preview_clusters::load_clusters_from_vpk(
                &mut commands,
                &mut images,
                payload.clusters,
                payload.vis,
                payload.albedo_pages,
                payload.lightmap,
                payload.skybox,
            );
            crate::ziplines::spawn(&mut commands, &mut meshes, &mut materials, payload.ziplines);
            *camera_clip = payload.camera_clip.clone();
            director.observer_clip = Some(payload.camera_clip);
            map.atlas = None;
            map.preview_textures = page_handles;
            map.ready = true;
            map.failed = false;
            map.status.clear();
            commands.spawn((Visibility::Inherited, MapScene));
            if let Some(src) = loader.pending_source.take() {
                match src {
                    PendingStartSource::Relay(r) => director.open_relay(r),
                    PendingStartSource::Match(id) => director.open_match(id),
                    PendingStartSource::DemoStream(p) => director.open_demo_stream(p),
                }
            }
        }
        Ok(Err(err)) => {
            loader.rx = None;
            map.failed = true;
            map.ready = false;
            map.status = format!("Map load failed: {err}");
            bevy::log::error!("Midtown map load failed: {err:#}");
        }
        Err(mpsc::TryRecvError::Empty) => {}
        Err(mpsc::TryRecvError::Disconnected) => {
            loader.rx = None;
            map.failed = true;
            map.status = "Map loader thread stopped unexpectedly.".into();
        }
    }
}
