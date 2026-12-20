//! A deliberately local replay view. No game controls or global shortcuts.
use super::*;
use crate::{
    director::Director,
    dlns::{Desk, Mode, Phase},
};
use bevy::{a11y::AccessibilityNode, ui::FocusPolicy};

#[derive(Component)]
pub(super) struct Toolbar;
#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct Toggle(pub bool);
#[derive(Component, Clone, Copy)]
pub(super) enum Field {
    Now,
    Selected,
    State,
    Action,
    Aside,
    Alternative,
}

#[derive(Resource, Default)]
pub(super) struct View {
    pub open: bool,
    // Only the offer actually presented on the previous update can be accepted.
    shown: Option<(usize, usize, i32, u32)>,
}
pub(super) fn eligible(d: &Director, desk: &Desk) -> bool {
    rehearsal::active(d, desk)
        && d.active_match.is_none()
        && !desk.review_only()
        && desk.mode() != Mode::Alerts
}
fn identity(d: &Director, desk: &Desk) -> Option<(usize, usize, i32, u32)> {
    let own = desk.program()?;
    rehearsal::target(d, own)?;
    let q = rehearsal::suggestion(d, desk)?.slot;
    let p = rehearsal::target(d, q)?;
    Some((own, q, p.controller_index, p.hero))
}
impl View {
    pub(super) fn accept(&mut self, d: &Director, desk: &mut Desk) {
        let Some(last) = self.shown.take() else {
            return;
        };
        if !self.open || !eligible(d, desk) {
            return;
        }
        let tl = &d.timeline;
        let tick = tl
            .last_tick
            .filter(|&t| tl.roster_valid && desk.display_current(tl.clock, t));
        desk.sync_input(tick);
        if tick.is_some() && identity(d, desk) == Some(last) {
            desk.take(last.1)
        }
    }
}

pub(super) fn toggle(row: &mut ChildSpawnerCommands, font: &TextFont, inside: bool) {
    let title = if inside { "Setup   F2" } else { "Desk   F2" };
    let mut a = accesskit::Node::new(accesskit::Role::Button);
    a.set_label(title);
    row.spawn((
        Toggle(inside),
        AccessibilityNode(a),
        Interaction::None,
        FocusPolicy::Block,
        Node {
            display: if inside { Display::Flex } else { Display::None },
            height: px(if inside { 32. } else { 22. }),
            padding: UiRect::horizontal(px(9)),
            border_radius: BorderRadius::all(px(5)),
            flex_shrink: 0.,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(ACTIVE_CHIP),
    ))
    .with_children(|c| {
        c.spawn((FocusPolicy::Pass, layout::text(title, font, 13., TEXT)));
    });
}

pub(super) fn spawn(root: &mut ChildSpawnerCommands, font: &TextFont) {
    root.spawn((
        Panel,
        Node {
            display: Display::None,
            height: px(59),
            flex_shrink: 0.,
            align_items: AlignItems::Center,
            column_gap: px(10),
            padding: UiRect::right(px(10)),
            border_radius: BorderRadius::all(px(7)),
            ..default()
        },
        BackgroundColor(FEED),
    ))
    .with_children(|row| {
        for (label, line, weight, accent) in [
            (Field::Now, Field::Selected, 1., ON_AIR_BLUE),
            (Field::State, Field::Action, 1.34, EDGE),
            (Field::Aside, Field::Alternative, 1., EDGE),
        ] {
            row.spawn((
                Node {
                    flex_basis: px(0),
                    flex_grow: weight,
                    min_width: px(0),
                    height: px(43),
                    padding: UiRect::left(px(12)),
                    border: UiRect::left(px(3)),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BorderColor::all(accent),
            ))
            .with_children(|col| {
                col.spawn((label, layout::text("", font, 12., MUTED)));
                col.spawn((line, layout::text("", font, 19., TEXT)));
            });
        }
        toggle(row, font, true);
    });
}

fn camera(d: &Director, slot: usize, small: bool) -> String {
    let Some(p) = rehearsal::target(d, slot) else {
        return format!("#{} unavailable", slot + 1);
    };
    let name = d.hero_name(p);
    let limit = if small { 9 } else { 18 };
    format!(
        "#{}  {}",
        slot + 1,
        name.trim().chars().take(limit).collect::<String>()
    )
}

fn status(phase: Phase) -> (&'static str, &'static str) {
    match phase {
        Phase::Monitoring => ("CAMERA", "No switch suggested"),
        Phase::Warming => ("CHECKING", "Warming up"),
        Phase::Cooldown => ("CAMERA", "Suggestions paused"),
        Phase::ShortWindow => ("LIMITED DATA", "Short preview"),
        Phase::LostSync => ("NO SIGNAL", "Clock out of sync"),
        Phase::StaticClock => ("CLOCK STOPPED", "Try a later start"),
        Phase::Stalled => ("NO SIGNAL", "Playback stalled"),
        Phase::ShortLead => ("LIMITED DATA", "Waiting for replay"),
        Phase::ClipEnd => ("REPLAY", "End of clip"),
        Phase::TooLate => ("LIMITED DATA", "Update delayed"),
        Phase::NoTarget => ("CAMERA", "Target unavailable"),
        Phase::AwaitPov => ("SELECT CAMERA", "Double-click a view"),
        Phase::Alerts => ("REPLAY", "Alerts"),
    }
}

pub(super) fn refresh(
    d: Res<Director>,
    desk: Option<Res<Desk>>,
    mut view: ResMut<View>,
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut layout: Query<
        (&mut Node, Has<Toolbar>, Option<&Toggle>),
        Or<(With<Toolbar>, With<Panel>, With<Toggle>)>,
    >,
    mut fields: Query<(&Field, &mut Text, &mut TextColor, &mut TextFont)>,
) {
    let ready = desk.as_deref().filter(|desk| eligible(&d, desk));
    if ready.is_none() {
        view.open = false
    }
    let open = view.open;
    for (mut node, toolbar, toggle) in &mut layout {
        let visible = match toggle {
            Some(t) => ready.is_some() && t.0 == open,
            None => toolbar != open,
        };
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display
        }
    }
    view.shown = None;
    let Some(desk) = ready.filter(|_| open) else {
        return;
    };
    let small = window.single().is_ok_and(|w| w.width() < 1100.);
    let mode = desk.mode();
    let usable = d
        .timeline
        .last_tick
        .filter(|&t| d.timeline.roster_valid && desk.display_current(d.timeline.clock, t));
    let current = desk
        .program()
        .filter(|&i| rehearsal::target(&d, i).is_some());
    let phase = desk.indication().phase;
    let mut left = format!("REPLAY   /   {}   /   SELECTED", mode.label().to_uppercase());
    let selected = desk
        .program()
        .map(|s| camera(&d, s, small))
        .unwrap_or_else(|| "No camera".into());
    let (mut heading, copy) = status(phase);
    let mut action = copy.to_string();
    let mut aside = "MANUAL CAMERA";
    let mut other = String::new();
    let prep = rehearsal::preparation(&d, desk);
    let preview = rehearsal::preview(&d, desk);
    if usable.is_none() {
        heading = "NO SIGNAL";
        action = "Waiting for data".into();
    } else if current.is_none() {
        heading = "SELECT CAMERA";
        action = "Double-click a view".into();
    } else if let Some(c) = rehearsal::suggestion(&d, desk) {
        view.shown = identity(&d, desk);
        heading = "SPACE TO SWITCH";
        let time = if c.seconds < 0.1 {
            "<0.1s".into()
        } else {
            format!("{:.1}s", (10. * c.seconds).floor() / 10.)
        };
        action = format!("{}   /   {}", camera(&d, c.slot, small), time);
    } else if let Some((slot, seconds, push)) = prep {
        let candidate = format!("{}   /   in {seconds}s", camera(&d, slot, small));
        if push {
            heading = "HOLD REPLAY POV   /   T1";
            action = selected.clone();
            aside = "POSSIBLE NEXT POV";
            other = candidate;
        } else {
            heading = "STANDBY";
            action = candidate;
            aside = "HOLD REPLAY POV";
            other = "Wait for cue".into();
        }
    } else if let Some((slot, seconds)) = preview {
        heading = "POSSIBLE SWITCH";
        action = format!("{}   /   ~{}s", camera(&d, slot, small), seconds);
        aside = "HOLD CURRENT";
        other = "Wait for cue".into();
    }
    let ctx = desk.context();
    if let (Some(tick), Some(slot), Some(scene)) = (usable, current, ctx.current)
        && mode == Mode::Scenes
        && prep.is_none()
        && preview.is_none()
        && scene.slot == slot
        && matches!(
            phase,
            Phase::Monitoring
                | Phase::Cooldown
                | Phase::NoTarget
                | Phase::ShortWindow
                | Phase::ShortLead
                | Phase::ClipEnd
        )
    {
        let available = (0..crate::SLOT_COUNT)
            .filter(|&i| rehearsal::target(&d, i).is_some())
            .fold(0u16, |mask, i| mask | (1 << i));
        let occupied = if rehearsal::recent(&scene, tick, available) {
            left = "REPLAY   /   RECENT HITS".into();
            scene.participants
        } else {
            0
        };
        if let Some(alt) = ctx.alternatives.into_iter().flatten().find(|s| {
            s.slot != slot
                && Some(s.slot) != view.shown.map(|v| v.1)
                && s.participants & occupied == 0
                && rehearsal::recent(s, tick, available)
        }) {
            aside = "OTHER RECENT HITS";
            other = camera(&d, alt.slot, small);
        }
    }
    if other.is_empty() {
        other = if small {
            "Double-click".into()
        } else {
            "Double-click a view".into()
        };
    }
    for (field, mut line, mut ink, mut font) in &mut fields {
        let (value, shade, title) = match field {
            Field::Now => (left.as_str(), ON_AIR_BLUE, true),
            Field::Selected => (selected.as_str(), TEXT, false),
            Field::State => (
                heading,
                if view.shown.is_some() {
                    rehearsal::SIGNAL_GOLD
                } else if prep.is_some() || preview.is_some() {
                    ON_AIR_BLUE
                } else {
                    MUTED
                },
                true,
            ),
            Field::Action => (
                action.as_str(),
                if view.shown.is_some() {
                    rehearsal::SIGNAL_GOLD
                } else {
                    TEXT
                },
                false,
            ),
            Field::Aside => (aside, MUTED, true),
            Field::Alternative => (
                other.as_str(),
                if aside == "MANUAL CAMERA" {
                    MUTED
                } else {
                    TEXT
                },
                false,
            ),
        };
        let size = match (small, title) {
            (true, true) => 11.,
            (true, false) => 15.,
            (false, true) => 12.,
            _ => 19.,
        };
        if font.font_size != size {
            font.font_size = size
        }
        if line.0 != value {
            line.0.clear();
            line.0.push_str(value)
        }
        ink.set_if_neq(TextColor(shade));
    }
}
