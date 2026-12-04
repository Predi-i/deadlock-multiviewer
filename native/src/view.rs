use super::{Director, SCALE, SLOT_COUNT, Source, aim, stat_line, world};
use crate::feed::{EffectKind, ObjectiveKind, PlayerFlags};
use crate::preview_map::{self, PreviewMaterial};
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState, RenderAssetUsages},
    camera::{RenderTarget, visibility::RenderLayers},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    diagnostic::DiagnosticsStore,
    gltf::{GltfExtras, GltfLoaderSettings, GltfMaterialExtras},
    image::{ImageLoaderSettings, ImageSampler},
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    pbr::Lightmap,
    prelude::*,
    render::{render_resource::TextureFormat, view::NoIndirectDrawing},
    scene::SceneInstanceReady,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

pub(super) const MIDTOWN_ASSET: &str = "midtown/midtown.gltf";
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
pub(super) struct MapScene {
    preview: bool,
    supplementary: bool,
}

struct FocusMap {
    entity: Entity,
    scene: Handle<Scene>,
    spawned: bool,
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

#[derive(Resource, Default)]
pub(super) struct MidtownReady {
    scene: Option<Handle<Scene>>,
    root: Option<Entity>,
    focus_map: Option<FocusMap>,
    atlas: Option<Handle<Image>>,
    preview_textures: Vec<Handle<Image>>,
    spawned: bool,
    failed: bool,
    ready: bool,
    focus_visible: bool,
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

pub(super) fn switch_midtown_detail(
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
        });
    }
    let Some(focus_map) = &map.focus_map else {
        return;
    };
    let use_detail = director.focus
        && focus_map.spawned
        && assets.is_loaded_with_dependencies(focus_map.scene.id());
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
    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    pub(super) fn ready_for_capture(&self, director: &Director) -> bool {
        self.ready
            && (!director.focus
                || !director.preview_atlas
                || director.visual_audit
                || self.focus_visible)
    }
}

pub(super) fn check_midtown(assets: Res<AssetServer>, mut map: ResMut<MidtownReady>) {
    if map.ready || map.failed {
        return;
    }
    let Some(scene) = &map.scene else {
        return;
    };
    let id = scene.id();
    map.failed = matches!(assets.get_load_state(id), Some(LoadState::Failed(_)))
        || matches!(
            assets.get_recursive_dependency_load_state(id),
            Some(RecursiveDependencyLoadState::Failed(_))
        );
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
        && assets.is_loaded_with_dependencies(id)
        && map
            .atlas
            .as_ref()
            .is_none_or(|atlas| assets.is_loaded_with_dependencies(atlas.id()))
        && map
            .preview_textures
            .iter()
            .all(|atlas| assets.is_loaded_with_dependencies(atlas.id()));
}

#[derive(Resource)]
pub(super) struct CameraBudget {
    next: usize,
    count: usize,
    last_rate: usize,
    elapsed: f32,
    frames: u32,
}

impl Default for CameraBudget {
    fn default() -> Self {
        Self {
            next: 0,
            count: 1,
            last_rate: 6,
            elapsed: 0.,
            frames: 0,
        }
    }
}

impl CameraBudget {
    fn measure(&mut self, maximum: usize, delta: f32, adapt: bool) {
        if self.last_rate != maximum {
            self.count = self.count.min(maximum);
            self.last_rate = maximum;
            self.elapsed = 0.;
            self.frames = 0;
        }
        if !adapt {
            if maximum == SLOT_COUNT {
                self.count = maximum;
            }
            return;
        }
        self.elapsed += delta;
        self.frames += 1;
        if self.elapsed < 0.9 {
            return;
        }
        let frame_time = self.elapsed / self.frames as f32;
        self.count = if frame_time > 0.033 {
            let estimate = (self.count as f32 * 0.027 / frame_time).floor() as usize;
            estimate.clamp(1, self.count)
        } else if frame_time < 0.021 {
            (self.count + 1).min(maximum)
        } else {
            self.count
        };
        self.elapsed = 0.;
        self.frames = 0;
    }
}

const INK: Color = Color::srgb_u8(33, 37, 43);
const PANEL: Color = Color::srgb_u8(46, 51, 59);
const EDGE: Color = Color::srgb_u8(65, 72, 81);
const MUTED: Color = Color::srgb_u8(169, 180, 191);
const TEXT: Color = Color::srgb_u8(239, 242, 245);
const AMBER: Color = Color::srgb_u8(240, 178, 100);
const BLUE: Color = Color::srgb_u8(144, 178, 226);
const DANGER: Color = Color::srgb_u8(255, 153, 135);
const READY: Color = Color::srgb_u8(146, 217, 171);

#[derive(Component)]
pub(super) struct Actor {
    pub(super) slot: usize,
    hero: u32,
    appearance: Option<Entity>,
    ring: Option<Entity>,
    hp_fill: Option<Entity>,
    hp_root: Option<Entity>,
    pub(super) velocity: Vec3,
    pub(super) aim_pitch: f32,
    pub(super) aim_yaw: f32,
    pub(super) body_yaw: f32,
    pub(super) flags: PlayerFlags,
}

#[derive(Component)]
pub(super) struct Preview {
    pool_slot: Option<usize>,
    pub(super) output_slot: Option<usize>,
}

#[derive(Clone, Copy)]
struct CameraRig {
    dist: f32,
    shoulder_sign: f32,
    shoulder_timer: f32,
    aim_dir: Vec3,
    initialized: bool,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            dist: 2.0,
            shoulder_sign: 1.0,
            shoulder_timer: 0.0,
            aim_dir: Vec3::Z,
            initialized: false,
        }
    }
}

#[derive(Resource)]
pub(super) struct CameraRigs([CameraRig; SLOT_COUNT + 1]);

impl Default for CameraRigs {
    fn default() -> Self {
        Self([CameraRig::default(); SLOT_COUNT + 1])
    }
}

#[derive(Resource)]
pub(super) struct PreviewTargets([Handle<Image>; SLOT_COUNT]);

#[derive(Component)]
pub(super) struct Spark {
    ttl: f32,
    duration: f32,
    kind: EffectKind,
    base_scale: Vec3,
}

impl Default for Spark {
    fn default() -> Self {
        Self {
            ttl: 0.,
            duration: 0.1,
            kind: EffectKind::Shot,
            base_scale: Vec3::ONE,
        }
    }
}

#[derive(Component)]
pub(super) struct ObjectiveMarker(usize);

#[derive(Component, Clone, Copy)]
pub(super) enum Action {
    Edit,
    Connect,
    Demo,
    Focus,
    Quality,
    Pause,
    Take,
    Pick(usize),
    TakeSlot(usize),
    Setup,
    CopySetup,
    Arm,
}

#[derive(Component, Clone, Copy)]
pub(super) enum Label {
    Input,
    Status,
    Selected,
    Cut,
    Fps,
    Mode,
    Quality,
    Focus,
    Pause,
    Hero(usize),
    Health(usize),
    FocusHero,
    Arm,
}

#[derive(Component)]
pub(super) struct Health(usize);

#[derive(Component)]
pub(super) struct Grid;

#[derive(Component)]
pub(super) struct Focus;

#[derive(Component)]
pub(super) struct Setup;

#[derive(Component)]
pub(super) struct PreviewImage(Option<usize>);

#[derive(Resource)]
pub(super) struct Typeface {
    regular: Handle<Font>,
    semibold: Handle<Font>,
}

#[derive(Resource)]
pub(super) struct Art {
    silhouette: Handle<Mesh>,
    blue: Handle<StandardMaterial>,
    amber: Handle<StandardMaterial>,
    tracer: Handle<Mesh>,
    ring: Handle<Mesh>,
    ground_ring: Handle<Mesh>,
    pillar: Handle<Mesh>,
    spark_sphere: Handle<Mesh>,
    bar_mesh: Handle<Mesh>,
    shot_amber: Handle<StandardMaterial>,
    shot_blue: Handle<StandardMaterial>,
    shot: Handle<StandardMaterial>,
    ability_amber: Handle<StandardMaterial>,
    ability_blue: Handle<StandardMaterial>,
    ability: Handle<StandardMaterial>,
    ult_amber: Handle<StandardMaterial>,
    ult_blue: Handle<StandardMaterial>,
    hit_mat: Handle<StandardMaterial>,
    kill_mat: Handle<StandardMaterial>,
    ring_amber: Handle<StandardMaterial>,
    ring_blue: Handle<StandardMaterial>,
    ring_hit: Handle<StandardMaterial>,
    ring_ult: Handle<StandardMaterial>,
    hp_bg: Handle<StandardMaterial>,
    obj_amber: Handle<StandardMaterial>,
    obj_blue: Handle<StandardMaterial>,
    obj_boss: Handle<StandardMaterial>,
    obj_urn: Handle<StandardMaterial>,
}

fn text(value: impl Into<String>, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        TextFont::from_font_size(size),
        TextColor(color),
        TextLayout::new_with_no_wrap(),
    )
}

fn action(
    parent: &mut ChildSpawnerCommands,
    id: Action,
    label: &'static str,
    dynamic: Option<Label>,
    primary: bool,
) {
    parent
        .spawn((
            Button,
            id,
            Node {
                height: px(34),
                padding: UiRect::horizontal(px(12)),
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            BackgroundColor(if primary { TEXT } else { PANEL }),
            BorderColor::all(if primary { TEXT } else { EDGE }),
        ))
        .with_children(|p| {
            let mut item = p.spawn(text(label, 14., if primary { INK } else { TEXT }));
            if let Some(dynamic) = dynamic {
                item.insert(dynamic);
            }
        });
}

fn camera_tile(bank: &mut ChildSpawnerCommands, slot: usize, image: Handle<Image>) {
    bank.spawn((
        Button,
        Action::Pick(slot),
        Node {
            width: percent(100),
            height: percent(100),
            min_width: px(0),
            min_height: px(0),
            border: UiRect::all(px(1)),
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(INK),
        BorderColor::all(EDGE),
    ))
    .with_children(|tile| {
        tile.spawn((
            PreviewImage(Some(slot)),
            ImageNode::new(image),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
        ));
        tile.spawn((
            Button,
            Action::TakeSlot(slot),
            Node {
                position_type: PositionType::Absolute,
                top: px(8),
                right: px(8),
                padding: UiRect::axes(px(9), px(6)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            Visibility::Hidden,
            BackgroundColor(INK),
            BorderColor::all(EDGE),
        ))
        .with_children(|tag| {
            tag.spawn(text("Cut here", 13., TEXT));
        });
        tile.spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: px(0),
                width: percent(100),
                height: px(35),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(INK.with_alpha(0.96)),
        ))
        .with_children(|caption| {
            caption
                .spawn(Node {
                    height: px(32),
                    padding: UiRect::horizontal(px(9)),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((text("Waiting for player", 17., TEXT), Label::Hero(slot)));
                    row.spawn((text("", 13., MUTED), Label::Health(slot)));
                });
            caption.spawn((
                Health(slot),
                Node {
                    height: px(3),
                    width: percent(0),
                    ..default()
                },
                BackgroundColor(BLUE),
            ));
        });
    });
}

fn create_preview(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    slot: Option<usize>,
    preview_distance: f32,
) -> Handle<Image> {
    let (width, height) = if slot.is_some() {
        (384, 240)
    } else {
        (1280, 720)
    };
    let image = images.add(Image::new_target_texture(
        width,
        height,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let distance = if slot.is_some() {
        preview_distance
    } else {
        68.
    };
    let fov_deg: f32 = if slot.is_some() { 72.0 } else { 63.0 };
    let mut entity = commands.spawn((
        Preview {
            pool_slot: slot,
            output_slot: slot,
        },
        Camera3d::default(),
        Camera {
            order: -1,
            is_active: false,
            clear_color: ClearColorConfig::Custom(Color::srgb(0.24, 0.31, 0.37)),
            ..default()
        },
        RenderTarget::Image(image.clone().into()),
        preview_layers(None),
        Projection::Perspective(PerspectiveProjection {
            fov: fov_deg.to_radians(),
            near: 0.1,
            far: distance,
            ..default()
        }),
        Msaa::Off,
        DistanceFog {
            color: Color::srgb(0.22, 0.29, 0.36),
            falloff: FogFalloff::Linear {
                start: distance * 0.68,
                end: distance * 0.98,
            },
            ..default()
        },
    ));
    if slot.is_some() {
        entity.insert((Tonemapping::None, DebandDither::Disabled, NoIndirectDrawing));
    }
    image
}

fn preview_layers(hidden_slot: Option<usize>) -> RenderLayers {
    let active = (0..=SLOT_COUNT).filter(|layer| hidden_slot.is_none_or(|slot| *layer != slot + 1));
    active.fold(RenderLayers::none(), |layers, layer| layers.with(layer))
}

pub(super) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((Camera2d, bevy::ui::IsDefaultUiCamera));
    let baked_lighting = !director.visual_audit && director.assets.join(MIDTOWN_LIGHTMAP).is_file();
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.80, 0.87, 0.98),
        brightness: 1100.,
        ..default()
    });
    // Main key light: preview_map.wgsl uses its own baked irradiance, so bright hero lighting makes silhouettes pop cleanly without double PBR directional cost.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.92, 0.80),
            illuminance: if baked_lighting { 4600. } else { 6800. },
            shadows_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.84, -0.57, 0.)),
    ));
    commands.insert_resource(CameraBudget::default());
    commands.insert_resource(CameraRigs::default());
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
        let scene = load_city(
            &assets,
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
    commands.insert_resource(map);
    crate::ziplines::spawn(&mut commands, &mut meshes, &mut materials, &director.assets);

    let art = Art {
        silhouette: meshes.add(Capsule3d::new(0.15, 0.48)),
        amber: materials.add(StandardMaterial {
            base_color: AMBER,
            perceptual_roughness: 0.7,
            ..default()
        }),
        blue: materials.add(StandardMaterial {
            base_color: BLUE,
            perceptual_roughness: 0.7,
            ..default()
        }),
        tracer: meshes.add(Cuboid::new(0.052, 0.052, 2.6)),
        ring: meshes.add(Torus::new(0.84, 1.0)),
        ground_ring: meshes.add(Torus::new(0.36, 0.44)),
        pillar: meshes.add(Cylinder::new(0.30, 3.6)),
        spark_sphere: meshes.add(Sphere::new(0.24)),
        bar_mesh: meshes.add(Cuboid::new(0.56, 0.055, 0.055)),
        shot_amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(3.6, 1.9, 0.35, 1.),
            unlit: true,
            ..default()
        }),
        shot_blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.45, 1.8, 3.8, 1.),
            unlit: true,
            ..default()
        }),
        shot: materials.add(StandardMaterial {
            base_color: Color::WHITE,
            emissive: LinearRgba::new(2.8, 2.2, 1.2, 1.),
            unlit: true,
            ..default()
        }),
        ability_amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(3.0, 1.4, 0.25, 1.),
            unlit: true,
            ..default()
        }),
        ability_blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.25, 1.35, 3.2, 1.),
            unlit: true,
            ..default()
        }),
        ability: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.2, 1.2, 3.0, 1.),
            unlit: true,
            ..default()
        }),
        ult_amber: materials.add(StandardMaterial {
            base_color: Color::srgba(1.0, 0.65, 0.15, 0.55),
            emissive: LinearRgba::new(4.2, 1.8, 0.2, 1.),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..default()
        }),
        ult_blue: materials.add(StandardMaterial {
            base_color: Color::srgba(0.25, 0.85, 1.0, 0.55),
            emissive: LinearRgba::new(0.3, 2.2, 4.4, 1.),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..default()
        }),
        hit_mat: materials.add(StandardMaterial {
            base_color: Color::WHITE,
            emissive: LinearRgba::new(4.5, 1.2, 0.4, 1.),
            unlit: true,
            ..default()
        }),
        kill_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.3, 0.25),
            emissive: LinearRgba::new(4.8, 0.9, 0.5, 1.),
            unlit: true,
            ..default()
        }),
        ring_amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(1.5, 0.78, 0.14, 1.),
            unlit: true,
            ..default()
        }),
        ring_blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.22, 0.72, 1.8, 1.),
            unlit: true,
            ..default()
        }),
        ring_hit: materials.add(StandardMaterial {
            base_color: Color::WHITE,
            emissive: LinearRgba::new(4.0, 0.8, 0.4, 1.),
            unlit: true,
            ..default()
        }),
        ring_ult: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.9, 0.35),
            emissive: LinearRgba::new(3.8, 3.0, 0.6, 1.),
            unlit: true,
            ..default()
        }),
        hp_bg: materials.add(StandardMaterial {
            base_color: Color::srgb_u8(20, 24, 30),
            unlit: true,
            ..default()
        }),
        obj_amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(1.8, 0.9, 0.15, 1.),
            unlit: true,
            ..default()
        }),
        obj_blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.25, 0.95, 2.1, 1.),
            unlit: true,
            ..default()
        }),
        obj_boss: materials.add(StandardMaterial {
            base_color: Color::srgb(0.85, 0.45, 1.0),
            emissive: LinearRgba::new(2.2, 0.6, 3.2, 1.),
            unlit: true,
            ..default()
        }),
        obj_urn: materials.add(StandardMaterial {
            base_color: Color::srgb(0.35, 1.0, 0.65),
            emissive: LinearRgba::new(0.4, 2.8, 1.2, 1.),
            unlit: true,
            ..default()
        }),
    };
    let bar_mesh = art.bar_mesh.clone();
    let hp_bg = art.hp_bg.clone();
    let obj_amber = art.obj_amber.clone();
    commands.insert_resource(art);

    let tiles: [_; SLOT_COUNT] = std::array::from_fn(|i| {
        create_preview(
            &mut commands,
            &mut images,
            Some(i),
            director.preview_distance,
        )
    });
    let focus = create_preview(&mut commands, &mut images, None, director.preview_distance);
    commands.insert_resource(PreviewTargets(tiles.clone()));
    commands.insert_resource(Typeface {
        regular: assets.load("fonts/Barlow-Regular.ttf"),
        semibold: assets.load("fonts/Barlow-SemiBold.ttf"),
    });
    for slot in 0..SLOT_COUNT {
        let hp_bg_ent = commands
            .spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(hp_bg.clone()),
                Transform::from_xyz(0., 0.92, 0.).with_scale(Vec3::new(1.06, 1.25, 1.06)),
                RenderLayers::layer(slot + 1),
            ))
            .id();
        let hp_fill_ent = commands
            .spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(if slot < 6 { obj_amber.clone() } else { obj_amber.clone() }),
                Transform::from_xyz(0., 0.92, 0.).with_scale(Vec3::new(1.0, 1.0, 1.12)),
                RenderLayers::layer(slot + 1),
            ))
            .id();
        commands
            .spawn((
                Actor {
                    slot,
                    hero: u32::MAX,
                    appearance: None,
                    ring: None,
                    hp_fill: Some(hp_fill_ent),
                    hp_root: Some(hp_bg_ent),
                    velocity: Vec3::ZERO,
                    aim_pitch: 0.,
                    aim_yaw: 0.,
                    body_yaw: 0.,
                    flags: PlayerFlags::default(),
                },
                Transform::default(),
                Visibility::Hidden,
            ))
            .add_children(&[hp_bg_ent, hp_fill_ent]);
    }
    for _ in 0..200 {
        commands.spawn((Spark::default(), Transform::default(), Visibility::Hidden));
    }
    for i in 0..24 {
        commands.spawn((
            ObjectiveMarker(i),
            Transform::default(),
            Visibility::Hidden,
        ));
    }

    commands.spawn((Node {
        width: percent(100), height: percent(100), flex_direction: FlexDirection::Column,
        padding: UiRect::all(px(14)), row_gap: px(8), ..default()
    }, BackgroundColor(INK))).with_children(|root| {
        root.spawn(Node { justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, min_height: px(40), column_gap: px(14), ..default() })
            .with_children(|header| {
                header.spawn(text("Deadlock Director", 25., TEXT));
                header.spawn(Node { align_items: AlignItems::Center, justify_content: JustifyContent::End, flex_wrap: FlexWrap::Wrap,
                    column_gap: px(4), row_gap: px(4), ..default() }).with_children(|controls| {
                    controls.spawn((Button, Action::Edit, Node { width: px(144), height: px(34), align_items: AlignItems::Center,
                        padding: UiRect::horizontal(px(9)), border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)), ..default() },
                        BackgroundColor(INK), BorderColor::all(EDGE))).with_children(|entry| { entry.spawn((text("Match ID", 15., MUTED), Label::Input)); });
                    action(controls, Action::Connect, "Connect", None, true);
                    action(controls, Action::Demo, "Rehearse", None, false);
                    action(controls, Action::Setup, "Game setup", None, false);
                });
            });
        root.spawn((Setup, Node { display: Display::None, flex_direction: FlexDirection::Column, row_gap: px(6),
            padding: UiRect::all(px(10)), border: UiRect::all(px(1)), ..default() }, BackgroundColor(PANEL), BorderColor::all(EDGE)))
            .with_children(|setup| {
                setup.spawn(text("1. Open the same match in Deadlock's Watch menu.", 15., TEXT));
                setup.spawn(text("2. Copy the bindings into the Deadlock console. Test F1 for Amber and F8 for Sapphire.", 15., TEXT));
                setup.spawn(text("3. Enable cuts. Director will switch the in-game camera when you click Cut.", 15., TEXT));
                setup.spawn(Node { column_gap: px(6), flex_wrap: FlexWrap::Wrap, ..default() }).with_children(|actions| {
                    action(actions, Action::CopySetup, "Copy camera bindings", None, false);
                    action(actions, Action::Arm, "Enable cuts", Some(Label::Arm), true);
                });
            });
        root.spawn(Node { min_height: px(26), justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, ..default() }).with_children(|signal| {
            signal.spawn(Node { align_items: AlignItems::Center, column_gap: px(11), ..default() }).with_children(|left| {
                left.spawn((text("Rehearsal", 14., AMBER), Label::Mode));
                left.spawn((text("Loading cameras", 14., MUTED), Label::Status));
            });
            signal.spawn((text("", 13., MUTED), Label::Fps));
        });
        root.spawn((Grid, Node { flex_grow: 1., width: percent(100), min_height: px(0), column_gap: px(12), ..default() }))
            .with_children(|grid| {
            for (team, sources) in tiles.chunks(6).enumerate() {
                grid.spawn(Node { flex_basis: px(0), flex_grow: 1., min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), ..default() })
                    .with_children(|bank| {
                        bank.spawn((Node { height: px(29), border: UiRect::top(px(2)), align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(8)), ..default() }, BackgroundColor(PANEL),
                            BorderColor::all(if team == 0 { AMBER } else { BLUE })))
                            .with_children(|name| { name.spawn(text(if team == 0 { "Amber" } else { "Sapphire" }, 16., TEXT)); });
                        bank.spawn(Node { flex_grow: 1., min_height: px(0), display: Display::Grid,
                            grid_template_columns: RepeatedGridTrack::flex(2, 1.), grid_template_rows: RepeatedGridTrack::flex(3, 1.),
                            row_gap: px(3), column_gap: px(3), ..default() }).with_children(|cells| {
                            for (i, image) in sources.iter().enumerate() { camera_tile(cells, team * 6 + i, image.clone()); }
                        });
                    });
            }
        });
        root.spawn((Focus, Node { display: Display::None, flex_grow: 1., width: percent(100), min_height: px(0),
            border: UiRect::all(px(1)), overflow: Overflow::clip(), ..default() },
            BorderColor::all(AMBER), BackgroundColor(PANEL))).with_children(|selected| {
                selected.spawn((PreviewImage(None), ImageNode::new(focus), Node { position_type: PositionType::Absolute, width: percent(100), height: percent(100), ..default() }));
                selected.spawn((Node { position_type: PositionType::Absolute, left: px(14), bottom: px(14), padding: UiRect::all(px(12)),
                    border_radius: BorderRadius::all(px(5)), ..default() }, BackgroundColor(INK.with_alpha(0.94)))).with_children(|caption| {
                    caption.spawn((text("", 21., TEXT), Label::FocusHero));
                });
            });
        root.spawn((Node { min_height: px(47), align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween,
            padding: UiRect::horizontal(px(10)), column_gap: px(10), ..default() }, BackgroundColor(PANEL))).with_children(|fader| {
            fader.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(1), ..default() }).with_children(|preview| {
                preview.spawn((text("Preview", 17., TEXT), Label::Selected));
                preview.spawn((text("Cuts disabled", 13., MUTED), Label::Cut));
            });
            fader.spawn(Node { column_gap: px(4), justify_content: JustifyContent::End, flex_wrap: FlexWrap::Wrap, ..default() }).with_children(|controls| {
                action(controls, Action::Quality, "Balanced", Some(Label::Quality), false);
                action(controls, Action::Focus, "Single view", Some(Label::Focus), false);
                action(controls, Action::Pause, "Pause", Some(Label::Pause), false);
                action(controls, Action::Take, "Cut to preview", None, true);
            });
        });
    });
}

pub(super) fn input(
    mut director: ResMut<Director>,
    interactions: Query<(&Interaction, &Action), Changed<Interaction>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
) {
    for (&interaction, &action) in &interactions {
        if interaction != Interaction::Pressed {
            continue;
        }
        if !matches!(action, Action::Edit) {
            director.editing = false;
        }
        match action {
            Action::Edit => {
                director.editing = true;
                if director.armed {
                    director.armed = false;
                    director.cut_status = "Match ID is being edited. Cuts disabled.".into();
                }
            }
            Action::Connect => director.connect(),
            Action::Demo => director.demo(),
            Action::Focus => director.focus = !director.focus,
            Action::Quality => director.view_rate = director.view_rate.next(),
            Action::Pause => director.toggle_pause(),
            Action::Take => {
                if !director.armed {
                    director.setup_open = true;
                } else {
                    director.take();
                }
            }
            Action::Pick(index) => director.selected = index,
            Action::TakeSlot(index) => {
                director.selected = index;
                director.take();
            }
            Action::Setup => director.setup_open = !director.setup_open,
            Action::CopySetup => {
                director.cut_status = match crate::hotkeys::copy_setup() {
                    Ok(()) => "Camera bindings copied. Paste into the Deadlock console.",
                    Err(error) => error,
                }
                .into();
            }
            Action::Arm => {
                if director.armed {
                    director.armed = false;
                    director.cut_status = "Camera cuts disabled".into();
                } else if director.cut_ready() {
                    director.arm_current_roster();
                    director.setup_open = false;
                    director.cut_status = "Cuts enabled. Enter cuts to preview.".into();
                } else {
                    director.cut_status =
                        "Connect the same live match and verify all 12 player slots".into();
                }
            }
        }
    }
    for message in keyboard.read() {
        if message.state != ButtonState::Pressed {
            continue;
        }
        if director.editing {
            if message.key_code == KeyCode::KeyV
                && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
            {
                if let Some(match_id) = crate::hotkeys::match_from_clipboard() {
                    director.match_text = match_id;
                } else {
                    director.cut_status = "Clipboard must contain a numeric Match ID".into();
                }
                continue;
            }
            match &message.logical_key {
                Key::Backspace => {
                    director.match_text.pop();
                }
                Key::Escape => director.editing = false,
                Key::Enter => director.connect(),
                Key::Character(c)
                    if c.bytes().all(|b| b.is_ascii_digit()) && director.match_text.len() < 15 =>
                {
                    director.match_text.push_str(c)
                }
                _ => {}
            }
        } else if !message.repeat {
            match message.key_code {
                KeyCode::Escape => {
                    director.setup_open = false;
                    director.focus = false;
                }
                KeyCode::Space => director.toggle_pause(),
                KeyCode::Tab => director.focus = !director.focus,
                KeyCode::KeyB => director.pick_best(),
                KeyCode::ArrowLeft => {
                    director.selected = (director.selected + SLOT_COUNT - 1) % SLOT_COUNT
                }
                KeyCode::ArrowRight => director.selected = (director.selected + 1) % SLOT_COUNT,
                KeyCode::Minus => {
                    director.damage_threshold = (director.damage_threshold - 25).max(25)
                }
                KeyCode::Equal => {
                    director.damage_threshold = (director.damage_threshold + 25).min(1000)
                }
                KeyCode::Enter if !director.setup_open => director.take(),
                other => {
                    let function_keys = [
                        KeyCode::F1,
                        KeyCode::F2,
                        KeyCode::F3,
                        KeyCode::F4,
                        KeyCode::F5,
                        KeyCode::F6,
                        KeyCode::F7,
                        KeyCode::F8,
                        KeyCode::F9,
                        KeyCode::F10,
                        KeyCode::F11,
                        KeyCode::F12,
                    ];
                    if let Some(slot) = function_keys.iter().position(|key| *key == other) {
                        director.selected = slot;
                    }
                }
            }
        }
    }
}

fn angle(start: f32, end: f32, blend: f32) -> f32 {
    start + ((end - start + 180.).rem_euclid(360.) - 180.) * blend
}

struct Pose {
    position: Vec3,
    pitch: f32,
    yaw: f32,
    body_yaw: f32,
    velocity: Vec3,
    flags: PlayerFlags,
}

fn pose(d: &Director, slot: usize) -> Option<Pose> {
    let p = d.shown[slot].as_ref()?;
    let start = world(p.position);
    let v0 = world(p.velocity);
    let Some((tick, next)) = d.next_frame().and_then(|frame| {
        frame
            .players
            .iter()
            .find(|f| f.slot == p.slot && f.hero == p.hero)
            .map(|player| (frame.tick, player))
    }) else {
        let extra = d.extrapolate_secs();
        let pos = if extra > 0. && v0.length_squared() > 0.01 {
            start + v0 * extra * 0.75
        } else {
            start
        };
        return Some(Pose {
            position: pos,
            pitch: p.pitch,
            yaw: p.yaw,
            body_yaw: p.body_yaw,
            velocity: v0,
            flags: p.flags,
        });
    };
    let end = world(next.position);
    let v1 = world(next.velocity);
    let movement = end - start;
    let continuous = movement.length_squared() <= 144.;
    let blend = if continuous { d.blend() } else { 0. };
    let ticks = d.last_tick.map_or(0, |previous| tick - previous);
    let dt = if ticks > 0 {
        ticks as f32 / super::TICKS_PER_SECOND as f32
    } else {
        0.
    };
    let position = if !continuous {
        start
    } else if v0.length_squared() > 0.01 || v1.length_squared() > 0.01 {
        // Cubic Hermite spline interpolation using 64Hz velocity vectors.
        let t = blend;
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2. * t3 - 3. * t2 + 1.;
        let h10 = t3 - 2. * t2 + t;
        let h01 = -2. * t3 + 3. * t2;
        let h11 = t3 - t2;
        start * h00 + (v0 * dt) * h10 + end * h01 + (v1 * dt) * h11
    } else {
        start.lerp(end, blend)
    };
    let velocity = if !continuous {
        Vec3::ZERO
    } else if v0.length_squared() > 0.01 || v1.length_squared() > 0.01 {
        v0.lerp(v1, blend)
    } else if dt > 0. {
        movement / dt
    } else {
        Vec3::ZERO
    };
    Some(Pose {
        position,
        pitch: angle(p.pitch, next.pitch, blend),
        yaw: angle(p.yaw, next.yaw, blend),
        body_yaw: angle(p.body_yaw, next.body_yaw, blend),
        velocity,
        flags: if blend >= 0.5 { next.flags } else { p.flags },
    })
}

pub(super) fn update_actors(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    art: Res<Art>,
    mut actors: Query<(Entity, &mut Actor, &mut Transform, &mut Visibility)>,
    mut child_transforms: Query<&mut Transform, Without<Actor>>,
    mut child_materials: Query<&mut MeshMaterial3d<StandardMaterial>>,
) {
    for (entity, mut actor, mut transform, mut visibility) in &mut actors {
        let Some(p) = &director.shown[actor.slot] else {
            *visibility = Visibility::Hidden;
            continue;
        };
        let alive = p.hp > 0 && p.flags.alive;
        *visibility = if alive {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if actor.hero != p.hero {
            if let Some(old) = actor.appearance.take() {
                commands.entity(old).despawn();
            }
            if let Some(old_ring) = actor.ring.take() {
                commands.entity(old_ring).despawn();
            }
            let lod_model = format!("heroes-lod/{}.glb", p.hero);
            let full_model = format!("heroes/{}.glb", p.hero);
            let model = if !director.focus && director.assets.join(&lod_model).is_file() {
                lod_model
            } else if director.assets.join(&lod_model).is_file() && director.preview_atlas {
                lod_model
            } else {
                full_model
            };
            let layer = RenderLayers::layer(actor.slot + 1);
            let base_scale = Vec3::splat(SCALE * crate::animation::SOURCE_INCHES_PER_METER);
            let appearance = if director.assets.join(&model).is_file() {
                commands
                    .spawn((
                        SceneRoot(assets.load(GltfAssetLabel::Scene(0).from_asset(model.clone()))),
                        Transform::from_scale(base_scale),
                        crate::animation::Motion::new(assets.load(model), p.hero, base_scale),
                    ))
                    .observe(
                        move |event: On<SceneInstanceReady>,
                              mut commands: Commands,
                              children: Query<&Children>,
                              parts: Query<(), With<Mesh3d>>| {
                            for entity in children.iter_descendants(event.entity) {
                                if parts.contains(entity) {
                                    commands.entity(entity).insert(layer.clone());
                                }
                            }
                        },
                    )
                    .id()
            } else {
                commands
                    .spawn((
                        Mesh3d(art.silhouette.clone()),
                        MeshMaterial3d(if p.team == 2 {
                            art.amber.clone()
                        } else {
                            art.blue.clone()
                        }),
                        Transform::from_xyz(0., 0.40, 0.),
                        layer,
                    ))
                    .id()
            };
            let ring_mat = if p.team == 2 {
                art.ring_amber.clone()
            } else {
                art.ring_blue.clone()
            };
            let ring_entity = commands
                .spawn((
                    Mesh3d(art.ground_ring.clone()),
                    MeshMaterial3d(ring_mat),
                    Transform::from_xyz(0., 0.03, 0.),
                    RenderLayers::layer(0),
                ))
                .id();
            if let Some(hp_fill) = actor.hp_fill {
                commands.entity(hp_fill).insert(MeshMaterial3d(if p.team == 2 {
                    art.obj_amber.clone()
                } else {
                    art.obj_blue.clone()
                }));
            }
            commands.entity(entity).add_children(&[appearance, ring_entity]);
            actor.appearance = Some(appearance);
            actor.ring = Some(ring_entity);
            actor.hero = p.hero;
        }
        if let Some(pose) = pose(&director, actor.slot) {
            let body_fwd = aim(0., pose.body_yaw);
            transform.translation = pose.position;
            transform.rotation = Quat::from_rotation_y(body_fwd.x.atan2(body_fwd.z));
            actor.velocity = pose.velocity;
            actor.aim_pitch = pose.pitch;
            actor.aim_yaw = pose.yaw;
            actor.body_yaw = pose.body_yaw;
            actor.flags = pose.flags;
        }
        let hp_frac = (p.hp as f32 / p.max_hp.max(1) as f32).clamp(0.02, 1.0);
        if let Some(hp_fill) = actor.hp_fill
            && let Ok(mut bar_tf) = child_transforms.get_mut(hp_fill)
        {
            bar_tf.scale.x = hp_frac;
            bar_tf.translation.x = -0.28 * (1.0 - hp_frac);
        }
        if let Some(ring_ent) = actor.ring {
            if let Ok(mut mat) = child_materials.get_mut(ring_ent) {
                let target_mat = if director.hit_flash[actor.slot] > 0. {
                    &art.ring_hit
                } else if director.ult_glow[actor.slot] > 0. || p.flags.ult_active {
                    &art.ring_ult
                } else if p.team == 2 {
                    &art.ring_amber
                } else {
                    &art.ring_blue
                };
                if mat.0 != *target_mat {
                    mat.0 = target_mat.clone();
                }
            }
            if let Ok(mut rtf) = child_transforms.get_mut(ring_ent) {
                let s = if director.ult_glow[actor.slot] > 0. || p.flags.ult_active {
                    1.35
                } else if director.threats[actor.slot] > 0. {
                    1.15
                } else {
                    1.0
                };
                rtf.scale = Vec3::new(s, 1.0, s);
            }
        }
    }
}

fn choose_dead_camera_target(d: &Director, slot: usize) -> usize {
    let killer = d.last_killer[slot]
        .filter(|&k| d.shown[k].as_ref().is_some_and(|p| p.hp > 0 && p.flags.alive));
    let team = d.shown[slot].as_ref().map_or(2, |p| p.team);
    let mut candidates: Vec<(usize, f32)> = d
        .shown
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            p.as_ref()
                .filter(|p| p.hp > 0 && p.flags.alive)
                .map(|p| {
                    let bonus = if Some(i) == killer {
                        4.0
                    } else if p.team == team {
                        0.4
                    } else {
                        0.0
                    };
                    (i, d.action_scores[i] + bonus)
                })
        })
        .collect();
    if candidates.is_empty() {
        return d.recommended.unwrap_or(slot);
    }
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    // Spread dead cameras across top active fights so eliminated tiles don't clone one identical view.
    let dead_rank = d.shown[..slot]
        .iter()
        .filter(|p| p.as_ref().is_some_and(|p| p.hp <= 0 || !p.flags.alive))
        .count();
    let pool = candidates.len().min(3);
    candidates[dead_rank % pool].0
}

pub(super) fn update_cameras(
    director: Res<Director>,
    map: Res<MidtownReady>,
    time: Res<Time<Real>>,
    clip: Res<crate::camera_clip::CameraClip>,
    mut budget: ResMut<CameraBudget>,
    mut rigs: ResMut<CameraRigs>,
    mut previews: Query<(&mut Preview, &mut Camera, &mut Transform, &mut RenderLayers)>,
) {
    if !map.ready() {
        for (_, mut camera, _, _) in &mut previews {
            camera.is_active = false;
        }
        return;
    }
    let dt = time.delta_secs().clamp(0.0001, 0.1);
    let maximum = SLOT_COUNT / director.view_rate.divisor();
    budget.measure(
        maximum,
        dt,
        map.ready() && !director.focus && maximum < SLOT_COUNT,
    );
    let next = budget.next;
    let count = budget.count;
    budget.next = (next + count) % SLOT_COUNT;
    for (preview, mut camera, mut transform, mut layers) in &mut previews {
        let (slot, rig_idx, is_grid) = match preview.pool_slot {
            Some(pool_slot) if !director.focus => {
                let offset = (pool_slot + SLOT_COUNT - next) % SLOT_COUNT;
                if offset >= count {
                    camera.is_active = false;
                    continue;
                }
                (pool_slot, pool_slot, true)
            }
            None if director.focus => (director.selected, SLOT_COUNT, false),
            _ => {
                camera.is_active = false;
                continue;
            }
        };
        let Some(own_player) = director.shown[slot].as_ref() else {
            camera.is_active = false;
            continue;
        };
        let target_slot = if !director.visual_audit && (own_player.hp <= 0 || !own_player.flags.alive) {
            choose_dead_camera_target(&director, slot)
        } else {
            slot
        };
        let Some(Pose {
            position,
            pitch,
            yaw,
            ..
        }) = pose(&director, target_slot)
        else {
            camera.is_active = false;
            continue;
        };
        camera.is_active = true;
        let raw_forward = aim(pitch, yaw);
        let rig = &mut rigs.0[rig_idx];
        if !rig.initialized {
            rig.aim_dir = raw_forward;
            rig.dist = if is_grid { 2.05 } else { 1.45 };
            rig.initialized = true;
        } else {
            rig.aim_dir = rig
                .aim_dir
                .lerp(raw_forward, 1. - (-26. * dt).exp())
                .normalize_or(raw_forward);
        }
        let forward = rig.aim_dir;
        let flat_forward = Vec3::new(forward.x, 0., forward.z).normalize_or(Vec3::Z);
        let right = flat_forward.cross(Vec3::Y);
        let eye = position + Vec3::Y * 0.72;
        if director.visual_audit {
            let orbit = if slot % 2 == 0 { 0.8 } else { -0.75 };
            let location = eye + flat_forward * orbit + right * 1.65 + Vec3::Y * 0.38;
            *transform =
                Transform::from_translation(location).looking_at(eye - Vec3::Y * 0.18, Vec3::Y);
            layers.set_if_neq(preview_layers(None));
            continue;
        }
        let (back_dist, up_offset, shoulder_offset, look_ahead) = if is_grid {
            // Tactical elevated follow camera for 384x240 tiles so flanking, slides, ziplines, and AoE rings stay visible.
            (2.15, 1.02, 0.14, 4.4)
        } else {
            (1.45, 0.38, 0.24, 6.0)
        };
        let primary = eye - forward * back_dist + Vec3::Y * up_offset + right * (shoulder_offset * rig.shoulder_sign);
        let alternate = eye - forward * back_dist + Vec3::Y * up_offset - right * (shoulder_offset * rig.shoulder_sign);
        let primary_pos = clip.camera_position(eye, primary);
        let alt_pos = clip.camera_position(eye, alternate);
        let primary_dist = primary_pos.distance(eye);
        let alt_dist = alt_pos.distance(eye);
        if alt_dist > primary_dist + 0.35 && primary_dist < 1.15 {
            rig.shoulder_timer += dt;
            if rig.shoulder_timer >= 0.35 {
                rig.shoulder_sign = -rig.shoulder_sign;
                rig.shoulder_timer = 0.;
            }
        } else {
            rig.shoulder_timer = (rig.shoulder_timer - dt * 2.0).max(0.);
        }
        let mut chosen = if alt_dist > primary_dist + 0.45 && primary_dist < 0.85 {
            alt_pos
        } else {
            primary_pos
        };
        let target_dist = chosen.distance(eye);
        if target_dist < rig.dist {
            // Pull in immediately on wall collision.
            rig.dist = target_dist;
        } else {
            // Ease back out smoothly so doorways/pillars don't snap.
            rig.dist += (target_dist - rig.dist) * (1. - (-7.5 * dt).exp());
        }
        let dir_to_cam = (chosen - eye).normalize_or(-forward);
        chosen = eye + dir_to_cam * rig.dist;
        let use_eye = rig.dist < 0.55;
        if use_eye {
            chosen = eye;
        }
        layers.set_if_neq(preview_layers(use_eye.then_some(target_slot)));
        let focus_point = if is_grid {
            eye + forward * look_ahead - Vec3::Y * 0.14
        } else {
            eye + forward * look_ahead
        };
        *transform = Transform::from_translation(chosen).looking_at(focus_point, Vec3::Y);
    }
}

pub(super) fn update_effects(
    mut commands: Commands,
    time: Res<Time>,
    mut director: ResMut<Director>,
    art: Res<Art>,
    mut sparks: Query<(Entity, &mut Spark, &mut Transform, &mut Visibility)>,
) {
    let dt = time.delta_secs();
    for (_entity, mut spark, mut transform, mut visibility) in &mut sparks {
        if spark.ttl > 0. {
            spark.ttl -= dt;
            if spark.ttl <= 0. {
                *visibility = Visibility::Hidden;
                transform.scale = Vec3::ONE;
            } else {
                let progress = (1.0 - spark.ttl / spark.duration.max(0.01)).clamp(0., 1.);
                match spark.kind {
                    EffectKind::Ability | EffectKind::Melee => {
                        let s = 0.7 + progress * 1.15;
                        transform.scale = Vec3::new(s, 1.0, s);
                    }
                    EffectKind::Ultimate => {
                        let s = 1.0 + progress * 1.65;
                        transform.scale = Vec3::new(s, 1.0 - progress * 0.4, s);
                    }
                    EffectKind::Hit | EffectKind::Kill => {
                        let s = 1.0 + progress * 1.4;
                        transform.scale = Vec3::splat(s);
                    }
                    EffectKind::Shot => {
                        transform.scale = spark.base_scale;
                    }
                }
            }
        }
    }
    for (effect, (entity, mut spark, mut transform, mut visibility)) in director
        .effects
        .drain(..)
        .zip(sparks.iter_mut().filter(|(_, spark, _, _)| spark.ttl <= 0.))
    {
        let at = world(effect.position);
        let (mesh, material, duration) = match effect.kind {
            EffectKind::Shot => {
                let direction = aim(effect.angles[0], effect.angles[1]);
                *transform = Transform::from_translation(at + direction * 1.35)
                    .looking_to(direction, Vec3::Y);
                spark.base_scale = Vec3::ONE;
                let mat = match effect.team {
                    2 => &art.shot_amber,
                    3 => &art.shot_blue,
                    _ => &art.shot,
                };
                (&art.tracer, mat, 0.16)
            }
            EffectKind::Ability => {
                *transform = Transform::from_translation(at + Vec3::Y * 0.14);
                spark.base_scale = Vec3::ONE;
                let mat = match effect.team {
                    2 => &art.ability_amber,
                    3 => &art.ability_blue,
                    _ => &art.ability,
                };
                (&art.ring, mat, 0.70)
            }
            EffectKind::Ultimate => {
                *transform = Transform::from_translation(at + Vec3::Y * 1.6)
                    .with_scale(Vec3::new(1.2, 1.0, 1.2));
                spark.base_scale = Vec3::new(1.2, 1.0, 1.2);
                let mat = match effect.team {
                    2 => &art.ult_amber,
                    _ => &art.ult_blue,
                };
                (&art.pillar, mat, 1.35)
            }
            EffectKind::Hit => {
                *transform = Transform::from_translation(at);
                spark.base_scale = Vec3::ONE;
                (&art.spark_sphere, &art.hit_mat, 0.18)
            }
            EffectKind::Kill => {
                *transform = Transform::from_translation(at + Vec3::Y * 0.6)
                    .with_scale(Vec3::splat(1.8));
                spark.base_scale = Vec3::splat(1.8);
                (&art.spark_sphere, &art.kill_mat, 0.85)
            }
            EffectKind::Melee => {
                *transform = Transform::from_translation(at + Vec3::Y * 0.35)
                    .with_scale(Vec3::splat(0.75));
                spark.base_scale = Vec3::splat(0.75);
                (&art.ring, &art.hit_mat, 0.32)
            }
        };
        spark.ttl = duration;
        spark.duration = duration;
        spark.kind = effect.kind;
        *visibility = Visibility::Visible;
        commands
            .entity(entity)
            .insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone())));
    }
}

pub(super) fn update_objectives(
    mut commands: Commands,
    director: Res<Director>,
    art: Res<Art>,
    mut markers: Query<(Entity, &ObjectiveMarker, &mut Transform, &mut Visibility)>,
) {
    for (entity, marker, mut transform, mut visibility) in &mut markers {
        let Some(obj) = director.objectives.get(marker.0) else {
            *visibility = Visibility::Hidden;
            continue;
        };
        let pos = world(obj.position);
        let (mesh, material, scale) = match obj.kind {
            ObjectiveKind::Guardian => (
                &art.pillar,
                if obj.team == 2 { &art.obj_amber } else { &art.obj_blue },
                Vec3::new(0.85, 0.55, 0.85),
            ),
            ObjectiveKind::Walker => (
                &art.pillar,
                if obj.team == 2 { &art.obj_amber } else { &art.obj_blue },
                Vec3::new(1.35, 0.85, 1.35),
            ),
            ObjectiveKind::Patron => (
                &art.pillar,
                if obj.team == 2 { &art.obj_amber } else { &art.obj_blue },
                Vec3::new(1.8, 1.15, 1.8),
            ),
            ObjectiveKind::MidBoss => (&art.pillar, &art.obj_boss, Vec3::new(1.5, 1.1, 1.5)),
            ObjectiveKind::Urn => (&art.spark_sphere, &art.obj_urn, Vec3::splat(1.3)),
        };
        let hp_scale = if obj.kind == ObjectiveKind::Urn {
            1.0
        } else {
            (obj.hp as f32 / obj.max_hp.max(1) as f32).clamp(0.15, 1.0)
        };
        *transform = Transform::from_translation(pos + Vec3::Y * (1.2 * scale.y * hp_scale))
            .with_scale(Vec3::new(scale.x, scale.y * hp_scale, scale.z));
        *visibility = Visibility::Visible;
        commands
            .entity(entity)
            .insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone())));
    }
}

pub(super) fn refresh_screen(
    d: Res<Director>,
    assets: Res<AssetServer>,
    map: Res<MidtownReady>,
    budget: Res<CameraBudget>,
    models: Query<&crate::animation::Motion>,
    diagnostics: Res<DiagnosticsStore>,
    mut texts: Query<(&Label, &mut Text, &mut TextColor)>,
    mut bars: Query<
        (&Health, &mut Node, &mut BackgroundColor),
        (Without<Grid>, Without<Focus>, Without<Setup>),
    >,
    mut layout: Query<
        (&mut Node, Option<&Focus>, Option<&Setup>),
        (Or<(With<Grid>, With<Focus>, With<Setup>)>, Without<Health>),
    >,
    mut outlines: Query<
        (
            &Action,
            &Interaction,
            &mut BorderColor,
            Option<&mut Visibility>,
            &mut BackgroundColor,
        ),
        Without<Health>,
    >,
    mut feeds: Query<(&PreviewImage, &mut Visibility), Without<Action>>,
) {
    for (mut node, focus, setup) in &mut layout {
        let visible = if setup.is_some() {
            d.setup_open
        } else if focus.is_some() {
            d.focus
        } else {
            !d.focus
        };
        let target = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != target {
            node.display = target;
        }
    }
    for (image, mut visible) in &mut feeds {
        let value = if d.shown[image.0.unwrap_or(d.selected)].is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visible != value {
            *visible = value;
        }
    }
    for (label, mut text, mut color) in &mut texts {
        let (value, tint) = match *label {
            Label::Input => (
                if d.match_text.is_empty() && !d.editing {
                    "Match ID".into()
                } else {
                    format!("{}{}", d.match_text, if d.editing { "_" } else { "" })
                },
                if d.editing { TEXT } else { MUTED },
            ),
            Label::Status => (
                if map.failed {
                    "Midtown assets could not be loaded".into()
                } else if !map.ready() {
                    "Loading Midtown assets…".into()
                } else if d.roster_valid && models.iter().any(|model| !model.ready(&assets)) {
                    "Loading hero models…".into()
                } else if let Some(match_id) = d.active_match {
                    let connected = d.shown.iter().filter(|player| player.is_some()).count();
                    format!("{match_id}   |   {connected}/12 players   |   {}", d.status)
                } else {
                    d.status.clone()
                },
                if map.failed || d.source == Source::Live && !d.signal_ok() && d.receiver.is_none()
                {
                    DANGER
                } else {
                    MUTED
                },
            ),
            Label::Mode => {
                if d.visual_audit {
                    ("Model review".into(), AMBER)
                } else if d.source == Source::Demo {
                    ("Rehearsal".into(), AMBER)
                } else if d.paused {
                    ("Preview paused".into(), AMBER)
                } else if d.signal_ok() && !d.roster_valid {
                    ("Checking roster".into(), AMBER)
                } else if d.signal_ok() {
                    ("Live signal".into(), READY)
                } else if d.last_tick.is_some() || d.receiver.is_none() {
                    ("Signal lost".into(), DANGER)
                } else {
                    ("Waiting for match".into(), MUTED)
                }
            }
            Label::Focus => (
                if d.focus { "Multiview" } else { "Single view" }.into(),
                TEXT,
            ),
            Label::Quality => (d.view_rate.label().into(), TEXT),
            Label::Pause => (if d.paused { "Resume" } else { "Pause" }.into(), TEXT),
            Label::Fps => {
                let fps = stat_line(&diagnostics).unwrap_or_default();
                let preview = if d.focus {
                    fps
                } else {
                    fps * budget.count as f64 / SLOT_COUNT as f64
                };
                (
                    format!(
                        "{} cameras at {:.0} Hz   |   UI {:.0} FPS",
                        if d.focus { 1 } else { 12 },
                        preview,
                        fps
                    ),
                    MUTED,
                )
            }
            Label::Selected => (
                format!(
                    "Preview {}   {}",
                    d.selected + 1,
                    d.shown[d.selected]
                        .as_ref()
                        .map_or("Waiting for player", |p| d.hero_name(p))
                ),
                TEXT,
            ),
            Label::Cut => (
                if d.cut_status.is_empty() {
                    if d.armed {
                        format!("Cuts enabled  |  HP alert {} (- / +)", d.damage_threshold)
                    } else {
                        format!("Cuts disabled  |  HP alert {} (- / +)", d.damage_threshold)
                    }
                } else {
                    d.cut_status.clone()
                },
                if d.armed { READY } else { MUTED },
            ),
            Label::Arm => (
                if d.armed {
                    "Disable cuts"
                } else {
                    "Enable cuts"
                }
                .into(),
                INK,
            ),
            Label::Hero(slot) => (
                format!(
                    "{}   {}",
                    slot + 1,
                    d.shown[slot]
                        .as_ref()
                        .map_or("Waiting for player", |p| d.hero_name(p))
                ),
                TEXT,
            ),
            Label::Health(slot) => (
                d.shown[slot]
                    .as_ref()
                    .map(|p| {
                        if p.hp <= 0 || !p.flags.alive {
                            "Eliminated (Spectating)".into()
                        } else if d.ult_glow[slot] > 0. || p.flags.ult_active {
                            format!("ULT  /  {} HP", p.hp)
                        } else if d.recommended == Some(slot) {
                            format!("HOT  /  {} HP", p.hp)
                        } else if d.threats[slot] > 0. {
                            format!("Fight  /  {} HP", p.hp)
                        } else if p.flags.sliding {
                            format!("Slide  /  {} HP", p.hp)
                        } else if p.flags.wall_sliding {
                            format!("Wall  /  {} HP", p.hp)
                        } else if p.flags.ziplining {
                            format!("Zip  /  {} HP", p.hp)
                        } else {
                            format!("{} HP", p.hp)
                        }
                    })
                    .unwrap_or_default(),
                if d.ult_glow[slot] > 0. || d.recommended == Some(slot) || d.threats[slot] > 0. {
                    DANGER
                } else {
                    MUTED
                },
            ),
            Label::FocusHero => (
                d.shown[d.selected]
                    .as_ref()
                    .map(|p| format!("{}   {} HP", d.hero_name(p), p.hp))
                    .unwrap_or_default(),
                TEXT,
            ),
        };
        if text.0 != value {
            text.0 = value;
        }
        if color.0 != tint {
            color.0 = tint;
        }
    }
    for (Health(slot), mut node, mut color) in &mut bars {
        let (mut width, mut tint) = (0., BLUE);
        if let Some(p) = &d.shown[*slot] {
            width = (p.hp as f32 / p.max_hp.max(1) as f32).clamp(0., 1.) * 100.;
            tint = if d.threats[*slot] > 0. {
                DANGER
            } else if p.team == 2 {
                AMBER
            } else {
                BLUE
            };
        }
        if node.width != percent(width) {
            node.width = percent(width);
        }
        if color.0 != tint {
            color.0 = tint;
        }
    }
    let hovered_slot = outlines.iter_mut().find_map(|(&action, &hover, ..)| {
        if hover == Interaction::Hovered {
            if let Action::Pick(slot) = action {
                return Some(slot);
            }
        }
        None
    });
    for (&action, &hover, mut outline, visible, mut background) in &mut outlines {
        if let (Action::TakeSlot(slot), Some(mut visible)) = (action, visible) {
            let value = if d.armed
                && d.cut_ready()
                && (d.selected == slot || hovered_slot == Some(slot) || hover != Interaction::None)
            {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            if *visible != value {
                *visible = value;
            }
        }
        let tint = match action {
            Action::Pick(slot) if d.ult_glow[slot] > 0. || d.recommended == Some(slot) || d.threats[slot] > 0. => DANGER,
            Action::Pick(slot) if slot == d.selected => TEXT,
            Action::Pick(slot) if d.taken == Some(slot) => READY,
            Action::Edit if d.editing => BLUE,
            Action::Take if d.armed => READY,
            Action::Connect | Action::Take | Action::Arm => TEXT,
            _ if hover != Interaction::None => MUTED,
            _ => EDGE,
        };
        if matches!(action, Action::Take) {
            let color = if d.armed {
                READY
            } else {
                Color::srgb_u8(206, 214, 224)
            };
            if background.0 != color {
                background.0 = color;
            }
        }
        let expected = BorderColor::all(tint);
        if *outline != expected {
            *outline = expected;
        }
    }
}

pub(super) fn style_fonts(
    typeface: Res<Typeface>,
    mut text: Query<&mut TextFont, Added<TextFont>>,
) {
    for mut font in &mut text {
        font.font = if font.font_size >= 16. {
            typeface.semibold.clone()
        } else {
            typeface.regular.clone()
        };
    }
}
