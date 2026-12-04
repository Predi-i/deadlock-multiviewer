use super::{Director, SCALE, SLOT_COUNT, Source, aim, stat_line, world};
use crate::feed::EffectKind;
use crate::preview_map::{self, PreviewMaterial};
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState, RenderAssetUsages},
    camera::{RenderTarget, visibility::RenderLayers},
    diagnostic::DiagnosticsStore,
    gltf::{GltfExtras, GltfLoaderSettings, GltfMaterialExtras},
    image::{ImageLoaderSettings, ImageSampler},
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    pbr::Lightmap,
    prelude::*,
    render::render_resource::TextureFormat,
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
    pub(super) velocity: Vec3,
}

#[derive(Component)]
pub(super) struct Preview {
    pool_slot: Option<usize>,
    pub(super) output_slot: Option<usize>,
}

#[derive(Resource)]
pub(super) struct PreviewTargets([Handle<Image>; SLOT_COUNT]);

#[derive(Component)]
pub(super) struct Spark(f32);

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
    shot: Handle<StandardMaterial>,
    ability: Handle<StandardMaterial>,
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
    commands.spawn((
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
            fov: 63_f32.to_radians(),
            near: 0.1,
            far: distance,
            ..default()
        }),
        Msaa::Off,
        DistanceFog {
            color: Color::srgb(0.24, 0.31, 0.37),
            falloff: FogFalloff::Linear {
                start: distance * 0.49,
                end: distance - 2.,
            },
            ..default()
        },
    ));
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
        color: Color::srgb(0.68, 0.79, 0.92),
        brightness: 680.,
        ..default()
    });
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.89, 0.70),
            illuminance: if baked_lighting { 1400. } else { 6600. },
            shadows_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.84, -0.57, 0.)),
    ));
    commands.insert_resource(CameraBudget::default());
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
            perceptual_roughness: 0.8,
            ..default()
        }),
        blue: materials.add(StandardMaterial {
            base_color: BLUE,
            perceptual_roughness: 0.8,
            ..default()
        }),
        tracer: meshes.add(Cuboid::new(0.016, 0.017, 1.)),
        ring: meshes.add(Torus::new(0.92, 1.0)),
        shot: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(3.0, 1.65, 0.33, 1.),
            unlit: true,
            ..default()
        }),
        ability: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.15, 1.1, 2.8, 1.),
            unlit: true,
            ..default()
        }),
    };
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
        commands.spawn((
            Actor {
                slot,
                hero: u32::MAX,
                appearance: None,
                velocity: Vec3::ZERO,
            },
            Transform::default(),
            Visibility::Hidden,
        ));
    }
    for _ in 0..140 {
        commands.spawn((Spark(0.), Transform::default(), Visibility::Hidden));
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
    velocity: Vec3,
}

fn pose(d: &Director, slot: usize) -> Option<Pose> {
    let p = d.shown[slot].as_ref()?;
    let start = world(p.position);
    let Some((tick, next)) = d.next_frame().and_then(|frame| {
        frame
            .players
            .iter()
            .find(|f| f.slot == p.slot && f.hero == p.hero)
            .map(|player| (frame.tick, player))
    }) else {
        return Some(Pose {
            position: start,
            pitch: p.pitch,
            yaw: p.yaw,
            velocity: Vec3::ZERO,
        });
    };
    let end = world(next.position);
    let movement = end - start;
    let continuous = movement.length_squared() <= 144.;
    let blend = if continuous { d.blend() } else { 0. };
    let ticks = d.last_tick.map_or(0, |previous| tick - previous);
    let velocity = if continuous && ticks > 0 {
        movement * (super::TICKS_PER_SECOND as f32 / ticks as f32)
    } else {
        Vec3::ZERO
    };
    Some(Pose {
        position: start.lerp(end, blend),
        pitch: angle(p.pitch, next.pitch, blend),
        yaw: angle(p.yaw, next.yaw, blend),
        velocity,
    })
}

pub(super) fn update_actors(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    art: Res<Art>,
    mut actors: Query<(Entity, &mut Actor, &mut Transform, &mut Visibility)>,
) {
    for (entity, mut actor, mut transform, mut visibility) in &mut actors {
        let Some(p) = &director.shown[actor.slot] else {
            *visibility = Visibility::Hidden;
            continue;
        };
        *visibility = if p.hp > 0 {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if actor.hero != p.hero {
            if let Some(old) = actor.appearance.take() {
                commands.entity(old).despawn();
            }
            let model = format!("heroes/{}.glb", p.hero);
            let layer = RenderLayers::layer(actor.slot + 1);
            let appearance = if director.assets.join(&model).is_file() {
                commands
                    .spawn((
                        SceneRoot(assets.load(GltfAssetLabel::Scene(0).from_asset(model.clone()))),
                        Transform::from_scale(Vec3::splat(
                            SCALE * crate::animation::SOURCE_INCHES_PER_METER,
                        )),
                        crate::animation::Motion::new(assets.load(model)),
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
            commands.entity(entity).add_child(appearance);
            actor.appearance = Some(appearance);
            actor.hero = p.hero;
        }
        if let Some(pose) = pose(&director, actor.slot) {
            let forward = aim(0., pose.yaw);
            transform.translation = pose.position;
            transform.rotation = Quat::from_rotation_y(forward.x.atan2(forward.z));
            actor.velocity = pose.velocity;
        }
    }
}

pub(super) fn update_cameras(
    director: Res<Director>,
    map: Res<MidtownReady>,
    time: Res<Time<Real>>,
    clip: Res<crate::camera_clip::CameraClip>,
    targets: Res<PreviewTargets>,
    mut budget: ResMut<CameraBudget>,
    mut previews: Query<(
        &mut Preview,
        &mut Camera,
        &mut Transform,
        &mut RenderTarget,
        &mut RenderLayers,
    )>,
) {
    if !map.ready() {
        for (_, mut camera, _, _, _) in &mut previews {
            camera.is_active = false;
        }
        return;
    }
    let maximum = SLOT_COUNT / director.view_rate.divisor();
    budget.measure(
        maximum,
        time.delta_secs(),
        map.ready() && !director.focus && maximum < SLOT_COUNT,
    );
    let next = budget.next;
    let count = budget.count;
    budget.next = (next + count) % SLOT_COUNT;
    for (mut preview, mut camera, mut transform, mut target, mut layers) in &mut previews {
        let slot = match preview.pool_slot {
            Some(pool_slot) if !director.focus && pool_slot < count => {
                (next + pool_slot) % SLOT_COUNT
            }
            None if director.focus => director.selected,
            _ => {
                camera.is_active = false;
                continue;
            }
        };
        let Some(Pose {
            position,
            pitch,
            yaw,
            ..
        }) = pose(&director, slot)
        else {
            camera.is_active = false;
            continue;
        };
        if preview.pool_slot.is_some() && preview.output_slot != Some(slot) {
            *target = RenderTarget::Image(targets.0[slot].clone().into());
            preview.output_slot = Some(slot);
        }
        camera.is_active = true;
        let forward = aim(pitch, yaw);
        let shoulder = aim(0., yaw).cross(Vec3::Y) * 0.24;
        let eye = position + Vec3::Y * 0.72;
        if director.visual_audit {
            let forward = aim(0., yaw);
            let side = forward.cross(Vec3::Y);
            let orbit = if slot % 2 == 0 { 0.8 } else { -0.75 };
            let location = eye + forward * orbit + side * 1.65 + Vec3::Y * 0.38;
            *transform =
                Transform::from_translation(location).looking_at(eye - Vec3::Y * 0.18, Vec3::Y);
            layers.set_if_neq(preview_layers(None));
            continue;
        }
        let desired = eye - forward * 1.34 + Vec3::Y * 0.34 + shoulder;
        let mut origin = clip.camera_position(eye, desired);
        if origin.distance_squared(eye) < 0.75 * 0.75 {
            let back = -aim(0., yaw);
            for offset in [
                back * 1.25 - shoulder + Vec3::Y * 0.45,
                back * 0.80 + Vec3::Y * 0.85,
            ] {
                let alternate = clip.camera_position(eye, eye + offset);
                if alternate.distance_squared(eye) > origin.distance_squared(eye) {
                    origin = alternate;
                }
            }
        }
        let use_eye = origin.distance_squared(eye) < 0.57 * 0.57;
        if use_eye {
            origin = eye;
        }
        layers.set_if_neq(preview_layers(use_eye.then_some(slot)));
        *transform = Transform::from_translation(origin).looking_at(eye + forward * 6., Vec3::Y);
    }
}

pub(super) fn update_effects(
    mut commands: Commands,
    time: Res<Time>,
    mut director: ResMut<Director>,
    art: Res<Art>,
    mut sparks: Query<(Entity, &mut Spark, &mut Transform, &mut Visibility)>,
) {
    for (_entity, mut spark, mut transform, mut visibility) in &mut sparks {
        if spark.0 > 0. {
            spark.0 -= time.delta_secs();
            if spark.0 <= 0. {
                *visibility = Visibility::Hidden;
            }
        } else {
            transform.scale = Vec3::ONE;
        }
    }
    for (effect, (entity, mut spark, mut transform, mut visibility)) in director
        .effects
        .drain(..)
        .zip(sparks.iter_mut().filter(|(_, spark, _, _)| spark.0 <= 0.))
    {
        let at = world(effect.position);
        let (mesh, material) = match effect.kind {
            EffectKind::Shot => {
                let direction = aim(effect.angles[0], effect.angles[1]);
                *transform = Transform::from_translation(at + direction * 0.58)
                    .looking_to(direction, Vec3::Y);
                spark.0 = 0.14;
                (&art.tracer, &art.shot)
            }
            EffectKind::Ability => {
                *transform = Transform::from_translation(at + Vec3::Y * 0.12);
                spark.0 = 0.8;
                (&art.ring, &art.ability)
            }
        };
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
                        if p.hp <= 0 {
                            "Eliminated".into()
                        } else if d.threats[slot] > 0. {
                            format!("Fight  /  {} HP", p.hp)
                        } else {
                            format!("{} HP", p.hp)
                        }
                    })
                    .unwrap_or_default(),
                if d.threats[slot] > 0. { DANGER } else { MUTED },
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
            Action::Pick(slot) if d.threats[slot] > 0. => DANGER,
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
