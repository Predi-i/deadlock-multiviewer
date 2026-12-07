use crate::{
    director::Director,
    preview_map::{self, PreviewMaterial},
};
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState, RenderAssetUsages},
    camera::{primitives::Aabb, visibility::VisibilityRange},
    gltf::{GltfExtras, GltfLoaderSettings, GltfMaterialExtras},
    image::{ImageLoaderSettings, ImageSampler},
    pbr::Lightmap,
    prelude::*,
    scene::SceneInstanceReady,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

pub(crate) const MIDTOWN_ASSET: &str = "midtown/midtown.gltf";
const MIDTOWN_LIGHTMAP: &str = "midtown/lightmap.dds";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapMaterialSettings {
    director_depth_bias: Option<f32>,
    director_preview_atlas: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapPrimitiveSettings {
    #[serde(default)]
    director_lightmap: bool,
}

#[derive(Component)]
pub(crate) struct MapScene {
    preview: bool,
    supplementary: bool,
}

struct FocusMap {
    entity: Entity,
    scene: Handle<Scene>,
    spawned: bool,
    loaded_frames: u8,
}

fn midtown_spawned(
    event: On<SceneInstanceReady>,
    mut commands: Commands,
    assets: Res<AssetServer>,
    director: Res<Director>,
    roots: Query<&MapScene>,
    children: Query<&Children>,
    surfaces: Query<(
        &MeshMaterial3d<StandardMaterial>,
        Option<&GltfMaterialExtras>,
        Option<&GltfExtras>,
    )>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut preview_materials: ResMut<Assets<PreviewMaterial>>,
    mut map: ResMut<MidtownReady>,
) {
    let Ok(root) = roots.get(event.entity) else {
        return;
    };
    let mut handled = HashSet::new();
    let mut previews = HashMap::new();
    for entity in children.iter_descendants(event.entity) {
        let Ok((material, material_extras, primitive_extras)) = surfaces.get(entity) else {
            continue;
        };
        if root.preview {
            if let Some(cached) = previews.get(&material.0.id()) {
                commands
                    .entity(entity)
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert(MeshMaterial3d::<PreviewMaterial>(Handle::clone(cached)));
                continue;
            }
            let Some((settings, standard, lighting)) = material_extras
                .and_then(|extras| serde_json::from_str::<MapMaterialSettings>(&extras.value).ok())
                .zip(materials.get(&material.0))
                .zip(map.atlas.as_ref())
                .map(|((settings, standard), light)| (settings, standard, light.clone()))
            else {
                continue;
            };
            let Some(path) = settings.director_preview_atlas else {
                continue;
            };
            let albedo = preview_map::load_albedo(&assets, format!("preview/{path}"));
            map.preview_textures.push(albedo.clone());
            let distance = director.preview_distance;
            let preview = preview_materials.add(PreviewMaterial {
                albedo,
                lighting,
                fog_range: Vec4::new(distance * 0.49, distance - 2., 0., 0.),
                cull: standard.cull_mode,
                alpha: standard.alpha_mode,
                depth_bias: settings.director_depth_bias.unwrap_or_default().round() as i32,
            });
            previews.insert(material.0.id(), preview.clone());
            commands
                .entity(entity)
                .remove::<MeshMaterial3d<StandardMaterial>>()
                .insert(MeshMaterial3d(preview));
            continue;
        }
        if let Some(atlas) = &map.atlas
            && let Some(extras) = primitive_extras
            && serde_json::from_str::<MapPrimitiveSettings>(&extras.value)
                .is_ok_and(|settings| settings.director_lightmap)
        {
            commands.entity(entity).insert(Lightmap {
                image: atlas.clone(),
                uv_rect: Rect::from_corners(Vec2::ZERO, Vec2::ONE),
                bicubic_sampling: false,
            });
        }
        let Some(extras) = material_extras.filter(|_| handled.insert(material.0.id())) else {
            continue;
        };
        let Ok(settings) = serde_json::from_str::<MapMaterialSettings>(&extras.value) else {
            continue;
        };
        if let (Some(bias), Some(material)) =
            (settings.director_depth_bias, materials.get_mut(&material.0))
        {
            material.depth_bias = bias;
        }
    }
    if root.supplementary {
        if let Some(focus_map) = &mut map.focus_map {
            focus_map.spawned = true;
        }
    } else {
        map.spawned = true;
    }
}

pub(crate) fn set_preview_ranges(
    mut commands: Commands,
    director: Res<Director>,
    experiment: Res<crate::cameras::GridExperiment>,
    surfaces: Query<
        (Entity, &Aabb, &GlobalTransform),
        (
            With<MeshMaterial3d<PreviewMaterial>>,
            Without<VisibilityRange>,
        ),
    >,
) {
    if !experiment.cull_distant_map {
        return;
    }
    for (entity, bounds, transform) in &surfaces {
        let columns = transform.affine().matrix3;
        let radius = (columns.x_axis.abs() * bounds.half_extents.x
            + columns.y_axis.abs() * bounds.half_extents.y
            + columns.z_axis.abs() * bounds.half_extents.z)
            .length();
        let mut range = VisibilityRange::abrupt(0., director.preview_distance + radius);
        range.use_aabb = true;
        commands.entity(entity).insert(range);
    }
}

#[derive(Resource, Default)]
pub(crate) struct MidtownReady {
    scene: Option<Handle<Scene>>,
    root: Option<Entity>,
    focus_map: Option<FocusMap>,
    atlas: Option<Handle<Image>>,
    preview_textures: Vec<Handle<Image>>,
    spawned: bool,
    failed: bool,
    ready: bool,
    pub(crate) focus_visible: bool,
}

fn load_city(assets: &AssetServer, path: &'static str) -> Handle<Scene> {
    assets.load_with_settings(
        GltfAssetLabel::Scene(0).from_asset(path),
        |settings: &mut GltfLoaderSettings| {
            settings.load_lights = false;
            settings.load_cameras = false;
            settings.load_meshes = RenderAssetUsages::RENDER_WORLD;
        },
    )
}

pub(crate) fn switch_midtown_detail(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut map: ResMut<MidtownReady>,
    mut visible: Query<&mut Visibility, With<MapScene>>,
) {
    if !director.preview_atlas || !map.ready {
        return;
    }
    let Some(preview_root) = map.root else {
        return;
    };
    if director.focus && map.focus_map.is_none() {
        let scene = load_city(&assets, MIDTOWN_ASSET);
        let entity = commands
            .spawn((
                SceneRoot(scene.clone()),
                Visibility::Hidden,
                MapScene {
                    preview: false,
                    supplementary: true,
                },
            ))
            .observe(midtown_spawned)
            .id();
        map.focus_map = Some(FocusMap {
            entity,
            scene,
            spawned: false,
            loaded_frames: 0,
        });
    }
    let Some(focus_map) = &mut map.focus_map else {
        return;
    };
    if focus_map.spawned && assets.is_loaded_with_dependencies(focus_map.scene.id()) {
        focus_map.loaded_frames = focus_map.loaded_frames.saturating_add(1);
    }
    let use_detail = director.focus && focus_map.loaded_frames >= 3;
    let focus_root = focus_map.entity;
    map.focus_visible = use_detail;
    if let Ok([mut preview, mut detail]) = visible.get_many_mut([preview_root, focus_root]) {
        preview.set_if_neq(if use_detail {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
        detail.set_if_neq(if use_detail {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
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

    pub(crate) fn ready_for_capture(&self, director: &Director) -> bool {
        self.ready
            && (!director.focus
                || !director.preview_atlas
                || director.visual_audit
                || self.focus_visible)
    }

    pub(super) fn required_images(&self) -> impl Iterator<Item = AssetId<Image>> + '_ {
        self.atlas
            .iter()
            .chain(&self.preview_textures)
            .map(Handle::id)
    }
}

pub(crate) fn check_midtown(assets: Res<AssetServer>, mut map: ResMut<MidtownReady>) {
    if map.ready || map.failed {
        return;
    }
    let scene_loaded = if let Some(scene) = &map.scene {
        let id = scene.id();
        map.failed = matches!(assets.get_load_state(id), Some(LoadState::Failed(_)))
            || matches!(
                assets.get_recursive_dependency_load_state(id),
                Some(RecursiveDependencyLoadState::Failed(_))
            );
        assets.is_loaded_with_dependencies(id)
    } else {
        true
    };
    map.failed |= map.atlas.as_ref().is_some_and(|atlas| {
        matches!(
            assets.get_load_state(atlas.id()),
            Some(LoadState::Failed(_))
        )
    });
    map.failed |= map.preview_textures.iter().any(|atlas| {
        matches!(
            assets.get_load_state(atlas.id()),
            Some(LoadState::Failed(_))
        )
    });
    map.ready = map.spawned
        && scene_loaded
        && map
            .atlas
            .as_ref()
            .is_none_or(|atlas| assets.is_loaded_with_dependencies(atlas.id()))
        && map
            .preview_textures
            .iter()
            .all(|atlas| assets.is_loaded_with_dependencies(atlas.id()));
}

pub(super) fn spawn(commands: &mut Commands, assets: &AssetServer, director: &Director) {
    let baked_lighting = !director.visual_audit && director.assets.join(MIDTOWN_LIGHTMAP).is_file();
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.68, 0.78, 0.95),
        brightness: if baked_lighting { 480. } else { 520. },
        ..default()
    });
    // Main key light: balanced for Midtown dusk with ACES filmic tonemapping so lightmapped walls and dynamic heroes read cleanly without shadow-cascade cost.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.89, 0.76),
            illuminance: if baked_lighting { 1700. } else { 3600. },
            shadows_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.84, -0.57, 0.)),
    ));
    let mut map = MidtownReady {
        ready: director.visual_audit,
        ..default()
    };
    if !map.ready {
        if baked_lighting {
            map.atlas = Some(assets.load_with_settings(
                MIDTOWN_LIGHTMAP,
                |settings: &mut ImageLoaderSettings| {
                    settings.is_srgb = false;
                    settings.sampler = ImageSampler::linear();
                },
            ));
        }
        if director.preview_atlas
            && let Some(atlas) = &map.atlas
            && let Some(pages) = crate::preview_clusters::try_load_clusters(
                commands,
                assets,
                &director.assets,
                atlas,
            )
        {
            map.preview_textures = pages;
            map.spawned = true;
            map.root = Some(
                commands
                    .spawn((
                        Visibility::Inherited,
                        MapScene {
                            preview: true,
                            supplementary: false,
                        },
                    ))
                    .id(),
            );
        } else {
            let scene = load_city(
                assets,
                if director.preview_atlas {
                    preview_map::PREVIEW_ASSET
                } else {
                    MIDTOWN_ASSET
                },
            );
            let entity = commands
                .spawn((
                    SceneRoot(scene.clone()),
                    Visibility::Inherited,
                    MapScene {
                        preview: director.preview_atlas,
                        supplementary: false,
                    },
                ))
                .observe(midtown_spawned)
                .id();
            map.root = Some(entity);
            map.scene = Some(scene);
        }
    }
    commands.insert_resource(map);
}
