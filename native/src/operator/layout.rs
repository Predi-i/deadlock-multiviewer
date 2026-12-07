use super::*;
use crate::{cameras, director::Director};
use bevy::{a11y::AccessibilityNode, render::render_resource::Extent3d, ui::FocusPolicy};

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    mut search: ResMut<input::Search>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    experiment: Res<cameras::GridExperiment>,
) {
    commands.spawn((
        Camera2d,
        bevy::ui::IsDefaultUiCamera,
        bevy::camera::visibility::RenderLayers::layer(31),
    ));
    let (tiles, focus) = cameras::spawn(
        &mut commands,
        &mut images,
        director.preview_distance,
        experiment.indirect,
    );
    let atlas_image = if !director.focus && director.preview_atlas && !director.visual_audit {
        let id = images.iter().find_map(|(id, img)| {
            (img.texture_descriptor.size.width == cameras::ATLAS_TILE_W * cameras::ATLAS_COLS
                && img.texture_descriptor.size.height == cameras::ATLAS_TILE_H * cameras::ATLAS_ROWS)
                .then_some(id)
        });
        id.and_then(|id| images.get_strong_handle(id))
    } else {
        None
    };
    let regular = TextFont::default().with_font(assets.load("fonts/Barlow-Regular.ttf"));
    let semibold = TextFont::default().with_font(assets.load("fonts/Barlow-SemiBold.ttf"));
    if let Some(id) = director.active_match {
        search.value = id.to_string();
        search.caret = search.value.len();
        search.relay = director.active_relay.clone();
    }

    commands
        .spawn((
            Node {
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(14)),
                row_gap: px(12),
                ..default()
            },
            BackgroundColor(BACKGROUND),
        ))
        .with_children(|root| {
            root.spawn(Node {
                align_items: AlignItems::FlexStart,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(16),
                ..default()
            })
            .with_children(|header| {
                let mut title = accesskit::Node::new(accesskit::Role::Heading);
                title.set_level(1);
                title.set_label(crate::APP_NAME);
                header.spawn((
                    text(crate::APP_NAME, &semibold, 26., TEXT),
                    AccessibilityNode(title),
                ));
                match_search(header, &regular);
            });

            if director.focus {
                root.spawn(Node {
                    width: percent(100),
                    align_items: AlignItems::Center,
                    flex_direction: FlexDirection::Column,
                    ..default()
                })
                .with_children(|audit| {
                    camera_tile(
                        audit,
                        director.selected,
                        focus,
                        None,
                        &semibold,
                        Node {
                            max_width: px(1152),
                            aspect_ratio: Some(16. / 9.),
                            ..default()
                        },
                    );
                });
                return;
            }

            root.spawn(Node {
                flex_grow: 1.,
                min_height: px(0),
                column_gap: px(16),
                ..default()
            })
            .with_children(|banks| {
                for (team, sources) in tiles.chunks(6).enumerate() {
                    banks
                        .spawn(Node {
                            flex_basis: px(0),
                            flex_grow: 1.,
                            min_width: px(0),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(8),
                            ..default()
                        })
                        .with_children(|bank| {
                            let name = ["Hidden King", "Archmother"][team];
                            let mut heading = accesskit::Node::new(accesskit::Role::Heading);
                            heading.set_level(2);
                            heading.set_label(name);
                            bank.spawn((
                                text(name, &semibold, 20., TEXT),
                                AccessibilityNode(heading),
                            ));
                            bank.spawn((
                                CameraGrid,
                                Node {
                                    display: Display::Grid,
                                    flex_grow: 1.,
                                    min_height: px(0),
                                    grid_template_columns: RepeatedGridTrack::flex(2, 1.),
                                    grid_template_rows: RepeatedGridTrack::flex(3, 1.),
                                    row_gap: px(6),
                                    column_gap: px(6),
                                    ..default()
                                },
                            ))
                            .with_children(|cells| {
                                for (i, image) in sources.iter().enumerate() {
                                    let slot = team * 6 + i;
                                    let (tile_img, tile_rect) = if let Some(atlas) = &atlas_image {
                                        let col = (slot as u32 % cameras::ATLAS_COLS) as f32
                                            * cameras::ATLAS_TILE_W as f32;
                                        let row = (slot as u32 / cameras::ATLAS_COLS) as f32
                                            * cameras::ATLAS_TILE_H as f32;
                                        (
                                            atlas.clone(),
                                            Some(Rect::from_corners(
                                                Vec2::new(col, row),
                                                Vec2::new(
                                                    col + cameras::ATLAS_TILE_W as f32,
                                                    row + cameras::ATLAS_TILE_H as f32,
                                                ),
                                            )),
                                        )
                                    } else {
                                        (image.clone(), None)
                                    };
                                    camera_tile(
                                        cells,
                                        slot,
                                        tile_img,
                                        tile_rect,
                                        &semibold,
                                        Node {
                                            height: percent(100),
                                            ..default()
                                        },
                                    );
                                }
                            });
                        });
                }
            });
        });
}

fn match_search(header: &mut ChildSpawnerCommands, regular: &TextFont) {
    let mut field = accesskit::Node::new(accesskit::Role::SearchInput);
    field.set_label("Match ID");
    field.set_description("Type a match ID or paste a Valve SourceTV link, then press Enter.");
    header
        .spawn(Node {
            width: px(300),
            flex_direction: FlexDirection::Column,
            row_gap: px(5),
            ..default()
        })
        .with_children(|search| {
            search
                .spawn((
                    MatchField,
                    Interaction::None,
                    AccessibilityNode(field),
                    Node {
                        height: px(36),
                        padding: UiRect::horizontal(px(10)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: px(8),
                        ..default()
                    },
                    BorderColor::all(INPUT_EDGE),
                    BackgroundColor(BACKGROUND),
                ))
                .with_children(|field| {
                    field.spawn((FocusPolicy::Pass, text("Match ID", regular, 15., MUTED)));
                    field.spawn((FocusPolicy::Pass, MatchValue, text("", regular, 16., TEXT)));
                });
            let mut status = accesskit::Node::new(accesskit::Role::Status);
            status.set_live(accesskit::Live::Polite);
            status.set_label("Type a match ID or paste a SourceTV link");
            search.spawn((
                MatchStatus,
                AccessibilityNode(status),
                Text::new("Type a match ID or paste a SourceTV link"),
                regular.clone().with_font_size(14.),
                TextColor(MUTED),
            ));
        });
}

fn camera_tile(
    bank: &mut ChildSpawnerCommands,
    slot: usize,
    image: Handle<Image>,
    rect: Option<Rect>,
    font: &TextFont,
    mut frame: Node,
) {
    frame.width = percent(100);
    frame.min_width = px(0);
    frame.min_height = px(0);
    frame.border = UiRect::all(px(1));
    frame.border_radius = BorderRadius::all(px(4));
    bank.spawn((frame, BackgroundColor(FEED), BorderColor::all(EDGE)))
        .with_children(|frame| {
            // The image has its own radius so it stays inside the independently colored frame.
            frame.spawn((
                PreviewImage(slot),
                ImageNode {
                    image,
                    rect,
                    ..default()
                },
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(1),
                    right: px(1),
                    top: px(1),
                    bottom: px(1),
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
            ));
            frame
                .spawn((
                    HeroName(slot),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(7),
                        bottom: px(7),
                        padding: UiRect::axes(px(7), px(3)),
                        border_radius: BorderRadius::all(px(2)),
                        ..default()
                    },
                    Visibility::Hidden,
                    BackgroundColor(FEED.with_alpha(0.58)),
                ))
                .with_children(|caption| {
                    caption.spawn((
                        text("", font, 16., TEXT),
                        TextShadow {
                            offset: Vec2::ONE,
                            color: Color::BLACK,
                        },
                    ));
                });
        });
}

pub(super) fn fit_grids(
    mut grids: Query<(&ComputedNode, &mut Node), (With<CameraGrid>, Changed<ComputedNode>)>,
) {
    for (layout, mut grid) in &mut grids {
        let size = layout.size();
        let columns = if size.x >= size.y * 1.125 && size.y > 0. {
            3
        } else {
            2
        };
        let tracks = RepeatedGridTrack::flex(columns, 1.);
        if grid.grid_template_columns != tracks {
            grid.grid_template_columns = tracks;
            grid.grid_template_rows = RepeatedGridTrack::flex(6 / columns, 1.);
        }
    }
}

pub(super) fn fit_targets(
    director: Res<Director>,
    previews: Query<
        (&ComputedNode, &PreviewImage, &ImageNode),
        (With<PreviewImage>, Changed<ComputedNode>),
    >,
    mut cameras: Query<(&cameras::Preview, &mut Projection)>,
    mut images: ResMut<Assets<Image>>,
) {
    if director.focus {
        return;
    }
    let mut tile_aspect: Option<f32> = None;
    for (layout, _, preview) in &previews {
        let size = layout.size();
        if size.min_element() <= 0. {
            continue;
        }
        if preview.rect.is_some() {
            tile_aspect = Some(size.x / size.y);
            continue;
        }
        // Keep the existing render pixel budget as the window changes shape.
        let scale = ((cameras::ATLAS_TILE_W as f32 * cameras::ATLAS_TILE_H as f32)
            / (size.x * size.y))
            .sqrt()
            .min(1.);
        let size = ((size * scale / 4.).round() * 4.).max(Vec2::splat(4.));
        let extent = Extent3d {
            width: size.x as u32,
            height: size.y as u32,
            depth_or_array_layers: 1,
        };
        if images
            .get(&preview.image)
            .is_some_and(|image| image.texture_descriptor.size != extent)
            && let Some(image) = images.get_mut(&preview.image)
        {
            image.resize(extent);
        }
    }
    if let Some(aspect) = tile_aspect {
        for (preview, mut projection) in &mut cameras {
            if preview.slot.is_some()
                && let Projection::Perspective(persp) = projection.as_mut()
                && (persp.aspect_ratio - aspect).abs() > 0.001
            {
                persp.aspect_ratio = aspect;
            }
        }
    }
}

fn text(value: &str, font: &TextFont, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        font.clone().with_font_size(size),
        TextColor(color),
        TextLayout::new_with_no_wrap(),
    )
}
