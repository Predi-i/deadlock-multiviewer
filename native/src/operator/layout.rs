use super::*;
use crate::{cameras, director::Director};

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

pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
) {
    commands.spawn((Camera2d, bevy::ui::IsDefaultUiCamera));
    let (tiles, focus) = cameras::spawn(&mut commands, &mut images, director.preview_distance);
    commands.insert_resource(Typeface {
        regular: assets.load("fonts/Barlow-Regular.ttf"),
        semibold: assets.load("fonts/Barlow-SemiBold.ttf"),
    });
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
        root.spawn((WarmupPanel, Node { display: Display::None, flex_grow: 1., width: percent(100),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            ..default() }, BackgroundColor(PANEL))).with_children(|warmup| {
                warmup.spawn(text("Preparing camera previews…", 20., TEXT));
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
