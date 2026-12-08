use crate::{
    director::Director,
    map_vpk::{
        materials::{LightmapData, TextureArrayData},
        ziplines::ZiplineRoute,
    },
    preview_clusters_format::PreviewClustersRaw,
    voxel_vis::VoxelVisibility,
};
use bevy::prelude::*;

#[derive(Component)]
pub(crate) struct MapScene;

#[derive(Resource)]
pub(crate) struct PendingMapData(pub(crate) Option<PendingMapPayload>);

pub(crate) struct PendingMapPayload {
    pub(crate) clusters: PreviewClustersRaw,
    pub(crate) vis: VoxelVisibility,
    pub(crate) albedo_pages: Vec<TextureArrayData>,
    pub(crate) lightmap: LightmapData,
    pub(crate) ziplines: Vec<ZiplineRoute>,
}

#[derive(Resource, Default)]
pub(crate) struct MidtownReady {
    atlas: Option<Handle<Image>>,
    preview_textures: Vec<Handle<Image>>,
    failed: bool,
    ready: bool,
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

pub(super) fn spawn(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    director: &Director,
    pending: Option<PendingMapPayload>,
) -> Vec<ZiplineRoute> {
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

    let mut map = MidtownReady {
        ready: director.visual_audit,
        ..default()
    };
    let mut ziplines = Vec::new();

    if let Some(payload) = pending {
        ziplines = payload.ziplines;
        if !director.visual_audit {
            let (lightmap_handle, page_handles) = crate::preview_clusters::load_clusters_from_vpk(
                commands,
                images,
                payload.clusters,
                payload.vis,
                payload.albedo_pages,
                payload.lightmap,
            );
            map.atlas = Some(lightmap_handle);
            map.preview_textures = page_handles;
            map.ready = true;
            commands.spawn((Visibility::Inherited, MapScene));
        }
    } else if !director.visual_audit {
        map.failed = true;
    }

    commands.insert_resource(map);
    ziplines
}
