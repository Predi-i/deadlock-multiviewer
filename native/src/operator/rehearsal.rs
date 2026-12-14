//! Local camera desk for an explicitly requested replay. Never sends a bridge command.
use super::{layout::text, *};
use crate::{
    director::{Director, Source},
    dlns::{Desk, Mode},
    match_state::Player,
};
use bevy::{a11y::AccessibilityNode, ui::FocusPolicy};

#[cfg(test)]
mod tests;

#[derive(Component, Clone, Copy)]
pub(super) enum Control {
    Title,
    Panel,
    Mode(Mode),
    Skip,
}

#[derive(Component)]
pub(super) enum Label {
    Program,
    Status,
}

pub(super) fn active(director: &Director, desk: &Desk) -> bool {
    director.timeline.source == Source::Demo && !director.focus && desk.enabled()
}

pub(super) fn target(director: &Director, slot: usize) -> Option<&Player> {
    director
        .timeline
        .shown
        .get(slot)?
        .as_ref()
        .filter(|player| player.alive() && !player.hidden && usize::from(player.slot) == slot + 1)
}

// Header, skip button and tile must all refer to the same actionable suggestion.
#[derive(Clone, Copy)]
pub(super) struct Suggestion<'a> {
    pub slot: usize,
    pub seconds: f32,
    name: &'a str,
}

pub(super) fn suggestion<'a>(director: &'a Director, desk: &Desk) -> Option<Suggestion<'a>> {
    let program = desk.program()?;
    let (slot, seconds) = desk.cue()?;
    if desk.mode() == Mode::Alerts || slot == program || !seconds.is_finite() || seconds <= 0. {
        return None;
    }
    Some(Suggestion {
        slot,
        seconds,
        name: &target(director, slot)?.name,
    })
}

pub(super) fn controls(header: &mut ChildSpawnerCommands, font: &TextFont) {
    header
        .spawn((
            Control::Panel,
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                row_gap: px(5),
                ..default()
            },
        ))
        .with_children(|panel| {
            panel
                .spawn(Node {
                    height: px(36),
                    column_gap: px(2),
                    ..default()
                })
                .with_children(|row| {
                    for mode in [Mode::Alerts, Mode::Window, Mode::Mix, Mode::Muted] {
                        button(row, Control::Mode(mode), mode.label(), font);
                    }
                });
            panel
                .spawn(Node {
                    height: px(18),
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|row| {
                    button(row, Control::Skip, "Skip", font);
                    row.spawn((Label::Status, text("", font, 14., TEXT)));
                });
        });
}

fn button(row: &mut ChildSpawnerCommands, control: Control, name: &str, font: &TextFont) {
    let mut button = accesskit::Node::new(accesskit::Role::Button);
    button.set_label(name);
    row.spawn((
        control,
        Interaction::None,
        AccessibilityNode(button),
        Node {
            height: percent(100),
            padding: UiRect::horizontal(px(4)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(INPUT_EDGE),
        BackgroundColor(FEED),
    ))
    .with_children(|btn| {
        btn.spawn((FocusPolicy::Pass, text(name, font, 12., TEXT)));
    });
}

// A single peripheral cue, drawn *over* the picture. Changing the real border
// of a tile would resize the atlas target and move the image at offer time.
pub(super) const SIGNAL_GOLD: Color = Color::srgb_u8(255, 213, 29);
const KEYLINE: Color = Color::srgb_u8(13, 16, 20);

#[derive(Component)]
pub(super) struct Signal(pub usize);

#[derive(Component)]
pub(super) struct ResponseBar(pub usize);

// One soft decay, no repeated flashing. Use the existing response deadline,
// never the time or outcome of the event that caused the recommendation.
fn wash(seconds: f32) -> f32 {
    let t = ((seconds - 1.56) / 0.44).clamp(0., 1.);
    0.24 * t * t * (3. - 2. * t)
}

pub(super) fn signal(tile: &mut ChildSpawnerCommands, slot: usize) {
    tile.spawn((
        Signal(slot),
        FocusPolicy::Pass,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            top: px(0),
            bottom: px(0),
            border: UiRect::all(px(7)),
            border_radius: BorderRadius::all(px(4)),
            ..default()
        },
        BorderColor::all(SIGNAL_GOLD),
        BackgroundColor(Color::NONE),
    ))
    .with_children(|rim| {
        // Dark inset makes the signal legible even against a bright sky.
        rim.spawn((
            FocusPolicy::Pass,
            Node {
                width: percent(100),
                height: percent(100),
                border: UiRect::all(px(2)),
                ..default()
            },
            BorderColor::all(KEYLINE),
        ))
        .with_children(|inside| {
            inside
                .spawn((
                    FocusPolicy::Pass,
                    Node {
                        width: percent(100),
                        height: px(9),
                        padding: UiRect::bottom(px(2)),
                        ..default()
                    },
                    BackgroundColor(KEYLINE),
                ))
                .with_children(|track| {
                    track.spawn((
                        ResponseBar(slot),
                        FocusPolicy::Pass,
                        Node {
                            width: percent(0),
                            height: percent(100),
                            ..default()
                        },
                        BackgroundColor(SIGNAL_GOLD),
                    ));
                });
        });
    });
}

pub(super) fn refresh(
    director: Res<Director>,
    desk: Option<Res<Desk>>,
    mut controls: Query<(&Control, &mut Node, Option<&mut BackgroundColor>)>,
    mut labels: Query<(&Label, &mut Text)>,
    mut signals: Query<(&Signal, &mut Visibility, &mut BackgroundColor), Without<Control>>,
    mut bars: Query<(&ResponseBar, &mut Node), Without<Control>>,
) {
    let Some(desk) = desk.as_deref() else { return };
    let enabled = active(&director, desk);
    let cue = suggestion(&director, desk).filter(|_| enabled);
    for (signal, mut visibility, mut bg) in &mut signals {
        if let Some(c) = cue.filter(|c| c.slot == signal.0) {
            visibility.set_if_neq(Visibility::Inherited);
            bg.set_if_neq(BackgroundColor(SIGNAL_GOLD.with_alpha(wash(c.seconds))));
        } else {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }
    if let Some(c) = cue {
        for (bar, mut node) in &mut bars {
            if bar.0 == c.slot {
                let width = percent((c.seconds * 50.).clamp(0., 100.));
                if node.width != width {
                    node.width = width;
                }
            }
        }
    }
    for (control, mut node, background) in &mut controls {
        let show = match *control {
            Control::Title => !enabled,
            Control::Panel => enabled,
            Control::Skip => cue.is_some(),
            Control::Mode(mode) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if mode == desk.mode() {
                        ACTIVE_CHIP
                    } else {
                        FEED
                    }));
                }
                continue;
            }
        };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }

    for (label, mut text) in &mut labels {
        let line;
        let value = match label {
            Label::Program if enabled => "SIM",
            Label::Program => "LIVE",
            Label::Status if !enabled => "",
            Label::Status if desk.program().is_none() => "Double-click a POV",
            Label::Status => {
                if let Some(Suggestion {
                    slot,
                    name,
                    seconds,
                }) = cue
                {
                    let name: String = name.chars().filter(|c| !c.is_control()).take(10).collect();
                    let left = (seconds * 10.).ceil() / 10.;
                    line = format!("#{} {name} {left:.1}s", slot + 1);
                    &line
                } else {
                    desk.status()
                }
            }
        };
        if text.0 != value {
            text.0.clear();
            text.0.push_str(value);
        }
    }
}
