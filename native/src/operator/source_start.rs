//! First-run source choice. No fake cameras, network requests or implied program output.
use super::{
    FEED, MUTED, TEXT,
    layout::{self, GridBanks},
    replay_picker::Picker,
};
use crate::{bridge::DeadlockBridge, director::Director, dlns::Desk, match_state::Source};
use bevy::prelude::*;

#[derive(Component)]
pub(super) struct StartCard;
#[derive(Component)]
pub(super) struct PathHint;

const IDLE_HINT: &str = "From a file: Open replay…, choose a .dem, then Play replay. Double-clicks stay in the replay. Deadlock must be installed, but can stay closed.\n\nFrom the game: join as a spectator with the camera bridge configured. Enter the Match ID or SourceTV link above. Press Enter; confirm match and hero. Double-click a tile to switch your game camera. Suggestions never switch it.";
const BRIDGE_HINT: &str = "A game bridge is connected, but no match is selected here. Enter the same Match ID or SourceTV link above and press Enter. Check the match and hero in Deadlock. Double-clicking a Live tile changes your game camera; suggestions never do.\n\nFor a local .dem instead, disconnect the game bridge first.";

pub(super) fn spawn(root: &mut ChildSpawnerCommands, font: &TextFont) {
    root.spawn((
        StartCard,
        Node {
            display: Display::None,
            width: percent(100.),
            max_width: px(920),
            flex_direction: FlexDirection::Column,
            row_gap: px(8),
            // The Barlow glyph bounds can extend past Bevy's auto height after wrapping.
            // Keep breathing room below the two source paths, only on the idle card.
            padding: UiRect {
                bottom: px(44),
                ..UiRect::all(px(16))
            },
            ..default()
        },
        BackgroundColor(FEED),
    ))
    .with_children(|card| {
        card.spawn(layout::text("NO SOURCE SELECTED", font, 19., TEXT));
        card.spawn((
            PathHint,
            Text::new(IDLE_HINT),
            font.clone().with_font_size(16.),
            TextColor(MUTED),
            TextLayout::new(Justify::Left, bevy::text::LineBreak::WordOrCharacter),
            Node {
                width: percent(100.),
                min_width: px(0),
                ..default()
            },
        ));
    });
}

pub(super) fn refresh(
    d: Res<Director>,
    bridge: Res<DeadlockBridge>,
    picker: Res<Picker>,
    search: Res<super::input::Search>,
    map: Option<Res<crate::scene::map::MidtownReady>>,
    desk: Option<Res<Desk>>,
    mut surfaces: Query<(&mut Node, Option<&StartCard>), Or<(With<StartCard>, With<GridBanks>)>>,
    mut hints: Query<&mut Text, With<PathHint>>,
) {
    let empty = !d.focus
        && d.active_match.is_none()
        && d.active_relay.is_none()
        && !d.receiving()
        && d.timeline.source == Source::Demo
        && d.timeline.rehearsal_frames().is_empty()
        && d.timeline.last_tick.is_none()
        && desk.is_none()
        && d.status.is_empty();
    let choose = empty
        && !picker.engaged()
        && search.error.is_none()
        && !map.as_deref().is_some_and(|m| m.failed());
    for (mut node, card) in &mut surfaces {
        // The picker owns the empty area while reading, choosing or describing an error.
        // On an existing source the original grid remains mounted and untouched by the picker.
        let visible = if card.is_some() { choose } else { !empty };
        let next = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != next {
            node.display = next;
        }
    }
    if choose {
        let copy = if bridge.connected || bridge.client_count > 0 {
            BRIDGE_HINT
        } else {
            IDLE_HINT
        };
        for mut text in &mut hints {
            if text.0 != copy {
                text.0 = copy.into();
            }
        }
    }
}
