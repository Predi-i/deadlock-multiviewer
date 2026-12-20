//! Local camera desk for an explicitly requested replay. Never sends a bridge command.
use super::{layout::text, *};
use crate::{
    director::{Director, Source},
    dlns::{Desk, Indication, Mode, Phase},
    match_state::Player,
};
use bevy::{a11y::AccessibilityNode, ui::FocusPolicy};

mod scene_strip;
pub(super) use scene_strip::recent;

#[cfg(test)]
mod tests;

#[derive(Component, Clone, Copy)]
pub(super) enum Control {
    Title,
    Panel,
    ReviewHint,
    ScenePanel,
    OtherPanel,
    StatsMessage,
    Stats,
    Mode(Mode),
    Emphasis,
    Number(usize),
    Skip,
}

#[derive(Component)]
pub(super) enum Label {
    Program,
    Status,
    Current,
    Other(usize),
    Reply,
    Number { slot: usize, plain: String },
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

pub(super) fn preparation(d: &Director, desk: &Desk) -> Option<(usize, u32, bool)> {
    let tick = d.timeline.last_tick?;
    if !active(d, desk) || !d.timeline.roster_valid || (d.timeline.clock - f64::from(tick)).abs() > 2. {
        return None;
    }
    let plan = desk.preparation()?;
    target(d, desk.program()?)?;
    target(d, plan.0)?;
    Some(plan)
}

pub(super) fn preview(d: &Director, desk: &Desk) -> Option<(usize, u32)> {
    let (slot, seconds) = desk.preview()?;
    let t = d.timeline.last_tick?;
    if !active(d, desk) || !d.timeline.roster_valid
        || !(0.0..=2.0).contains(&(d.timeline.clock - f64::from(t)).abs())
    {
        return None;
    }
    target(d, desk.program()?)?;
    target(d, slot)?;
    Some((slot, seconds))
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
    if desk.review_only()
        || desk.indication().phase == Phase::StaticClock
        || desk.mode() == Mode::Alerts
        || slot == program
        || !seconds.is_finite()
        || seconds <= 0.
    {
        return None;
    }
    Some(Suggestion {
        slot,
        seconds,
        name: director.hero_name(target(director, slot)?),
    })
}

fn stats_coverage(indication: Indication) -> bool {
    matches!(
        indication.phase,
        Phase::Monitoring | Phase::Cooldown | Phase::ShortWindow
    ) && indication
        .usable_lead_s
        .is_some_and(|s| s.is_finite() && s >= 7.)
}

// An offer, a clock discontinuity or a mode change invalidates both a new
// request and an existing assessment.
fn stats_eligible(director: &Director, desk: &Desk) -> bool {
    let timeline = &director.timeline;
    active(director, desk)
        && !desk.review_only()
        && desk.mode() == Mode::Scenes
        && desk.cue().is_none()
        && desk.preparation().is_none()
        && desk.preview().is_none()
        && timeline.roster_valid
        && timeline
            .last_tick
            .is_some_and(|t| (timeline.clock - t as f64).abs() <= 2.)
        && stats_coverage(desk.indication())
        && desk
            .program()
            .is_some_and(|slot| target(director, slot).is_some())
}

// A fresh request needs enough visible history and remaining clip. Moving
// past that boundary does not by itself revoke an unexpired prior reply.
pub(super) fn stats_enabled(director: &Director, desk: &Desk) -> bool {
    let timeline = &director.timeline;
    stats_eligible(director, desk)
        && desk.stats_reply().is_none()
        && timeline
            .last_tick
            .is_some_and(|t| desk.stats_window_available(timeline.rehearsal_frames(), t))
}

pub(super) fn context_strip(bank: &mut ChildSpawnerCommands, font: &TextFont, first: bool) {
    scene_strip::spawn(bank, font, first);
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
                    height: px(32),
                    column_gap: px(1),
                    ..default()
                })
                .with_children(|row| {
                    for mode in [
                        Mode::Alerts,
                        Mode::Window,
                        Mode::Mix,
                        Mode::Muted,
                        Mode::Scenes,
                    ] {
                        button(row, Control::Mode(mode), mode.label(), font);
                    }
                    button(row, Control::Emphasis, "Cue+", font);
                    button(row, Control::Skip, "Skip", font);
                    row.spawn((
                        Control::ReviewHint,
                        FocusPolicy::Pass,
                        Node {
                            display: Display::None,
                            align_self: AlignSelf::Center,
                            ..default()
                        },
                        text("View only | Double-click a POV", font, 15., TEXT),
                    ));
                });
            panel
                .spawn(Node {
                    height: px(22),
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|row| {
                    desk_view::toggle(row, font, false);
                    row.spawn((Label::Status, text("", font, 15., TEXT)));
                });
        });
}

fn button(row: &mut ChildSpawnerCommands, control: Control, name: &str, font: &TextFont) {
    let mut button = accesskit::Node::new(accesskit::Role::Button);
    button.set_label(name);
    if matches!(control, Control::Emphasis) {
        button.set_description("Show the response deadline on the suggested camera.");
    } else if matches!(control, Control::Mode(Mode::Scenes)) {
        button.set_description("Show current contacts separately from a possible camera change.");
    }
    row.spawn((
        control,
        Interaction::None,
        AccessibilityNode(button),
        Node {
            height: percent(100),
            padding: UiRect::horizontal(px(2)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(INPUT_EDGE),
        BackgroundColor(FEED),
    ))
    .with_children(|btn| {
        btn.spawn((FocusPolicy::Pass, text(name, font, 12.5, TEXT)));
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

pub(super) fn signal(tile: &mut ChildSpawnerCommands, slot: usize, font: &TextFont) {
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
    // Pin the number at the right edge, out of the way of the SIM tally.
    // The optional deadline grows toward the left, never resizing the camera.
    let plain = format!("#{}", slot + 1);
    tile.spawn((
        Control::Number(slot),
        FocusPolicy::Pass,
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            right: px(10),
            top: px(21),
            padding: UiRect::axes(px(5), px(2)),
            border_radius: BorderRadius::all(px(2)),
            ..default()
        },
        BackgroundColor(KEYLINE),
    ))
    .with_children(|badge| {
        badge.spawn((
            FocusPolicy::Pass,
            text(&plain, font, 14., TEXT),
            Label::Number { slot, plain },
        ));
    });
}

fn deadline(out: &mut String, seconds: f32) {
    use std::fmt::Write;
    if seconds < 0.1 {
        out.push_str("Decide: <0.1s");
    } else {
        // Never round up a decision interval the operator no longer has.
        let left = (seconds * 10.).floor() / 10.;
        let _ = write!(out, "Decide: {left:.1}s");
    }
}

// The same compact strip serves a short second-monitor glance and a first
// launch. Report only display-time player flags, not future events or an OBS
// tally. A missing confirmed slot differs from a *known* unavailable POV.
fn write_status(
    out: &mut String,
    indication: Indication,
    program: Option<usize>,
    player: Option<&Player>,
    cue: Option<Suggestion<'_>>,
) -> Color {
    use std::fmt::Write;

    out.clear();
    let Some(program) = program else {
        out.push_str("Double-click a POV");
        return TEXT;
    };
    if let Some(Suggestion {
        slot,
        name,
        seconds,
    }) = cue.filter(|_| indication.phase != Phase::StaticClock)
    {
        let _ = write!(out, "#{} ", slot + 1);
        if player.is_none() {
            let _ = write!(out, "| #{} out", program + 1);
        } else {
            // Hero name matches the tile. The slot is authoritative if only
            // an unsupported, empty or very long player alias is available.
            let start = out.len();
            out.extend(
                name.trim()
                    .chars()
                    .take(11)
                    .filter(|c| c.is_ascii_graphic() || *c == ' '),
            );
            if out[start..].trim().is_empty() {
                out.truncate(start);
                out.push_str("POV");
            }
        }
        out.push_str(" | ");
        deadline(out, seconds);
        return SIGNAL_GOLD;
    }
    let _ = write!(out, "SIM #{} | ", program + 1);
    let status = match indication.phase {
        Phase::Warming => "Warming up",
        Phase::AwaitPov => "Double-click a POV",
        Phase::LostSync => "Clock out of sync",
        Phase::StaticClock => "Game clock still | Try later start",
        Phase::Stalled => "Playback stalled",
        Phase::ShortLead => "Lead too short",
        Phase::ClipEnd => "Clip ending",
        Phase::TooLate => "Late decision",
        Phase::Alerts => "Alerts",
        _ if player.is_none() => "Out: choose another POV",
        Phase::Monitoring | Phase::ShortWindow | Phase::Cooldown | Phase::NoTarget => {
            if let Some(lead) = indication
                .usable_lead_s
                .filter(|s| s.is_finite() && *s >= 0.)
            {
                // Truncate rather than round up an unconfirmed horizon.
                let _ = write!(out, "Lead {:.2}s | ", (lead * 100.).floor() / 100.);
            }
            match indication.phase {
                Phase::ShortWindow => "Short window",
                Phase::Cooldown => "Cooldown",
                Phase::NoTarget => "Target out",
                _ if player.is_some_and(|p| p.flags.ult_active) => "Ult active",
                _ if player.is_some_and(|p| p.flags.in_combat) => "In combat",
                _ if player.is_some_and(|p| p.flags.ziplining) => "On zipline",
                _ => "Monitoring",
            }
        }
    };
    out.push_str(status);
    if matches!(
        indication.phase,
        Phase::LostSync | Phase::StaticClock | Phase::Stalled | Phase::ShortLead | Phase::TooLate
    ) {
        Color::srgb_u8(220, 192, 255)
    } else {
        TEXT
    }
}

fn write_review_status(out: &mut String, program: Option<usize>, available: bool) {
    use std::fmt::Write;

    out.clear();
    out.push_str("Legacy replay");
    if let Some(slot) = program {
        let _ = write!(out, " | SIM #{}", slot + 1);
        if !available {
            out.push_str(" out");
        }
    }
}

// Presentation only. Never change strategy, slots, the replay, or preferences.
#[derive(Default)]
pub(super) struct Strip {
    compact: bool,
    status: String,
    badge: String,
    lines: scene_strip::Lines,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh(
    view: Option<Res<desk_view::View>>,
    director: Res<Director>,
    desk: Option<Res<Desk>>,
    mut controls: Query<(&Control, &mut Node, Option<&mut BackgroundColor>)>,
    mut labels: Query<(&Label, &mut Text, Option<&mut TextColor>)>,
    mut strip: Local<Strip>,
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
    presses: Query<(&Control, &Interaction), Changed<Interaction>>,
    mut signals: Query<(&Signal, &mut Visibility, &mut BackgroundColor), Without<Control>>,
    mut bars: Query<(&ResponseBar, &mut Node), Without<Control>>,
) {
    let Some(desk) = desk.as_deref() else { return };
    let enabled = active(&director, desk);
    let review = enabled && desk.review_only();
    let scenes = enabled
        && !review
        && desk.mode() == Mode::Scenes
        && desk.indication().phase != Phase::StaticClock;
    let cue = suggestion(&director, desk).filter(|_| enabled);
    let ask_stats = stats_enabled(&director, desk);
    let reply = desk
        .stats_reply()
        .filter(|_| stats_eligible(&director, desk));
    if enabled
        && !review
        && presses.iter().any(|(control, interaction)| {
            matches!(control, Control::Emphasis) && *interaction == Interaction::Pressed
        })
    {
        strip.compact = !strip.compact;
    }
    let emphasized = cue.filter(|_| !strip.compact).map(|c| c.slot);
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
            Control::ReviewHint => review,
            Control::ScenePanel => scenes && !view.as_deref().is_some_and(|v| v.open),
            Control::OtherPanel => scenes && reply.is_none(),
            Control::StatsMessage => reply.is_some(),
            Control::Stats => ask_stats && reply.is_none(),
            Control::Skip => cue.is_some(),
            Control::Number(slot) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if emphasized == Some(slot) {
                        SIGNAL_GOLD
                    } else {
                        KEYLINE
                    }));
                }
                enabled
            }
            Control::Mode(_) | Control::Emphasis if review => false,
            Control::Mode(_) | Control::Emphasis => {
                let active_button = match *control {
                    Control::Mode(mode) => mode == desk.mode(),
                    _ => !strip.compact,
                };
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if active_button {
                        ACTIVE_CHIP
                    } else {
                        FEED
                    }));
                }
                true
            }
        };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }

    let Strip {
        status,
        badge,
        lines,
        ..
    } = &mut *strip;
    if scenes {
        // Compact only the wording. The two view addresses, queue and
        // controls stay in fixed positions and never depend on the mask.
        lines.narrow = window.single().is_ok_and(|w| w.width() < 1000.);
        lines.update(&director, desk);
    } else {
        lines.clear();
    }
    badge.clear();
    if let Some(c) = cue.filter(|c| emphasized == Some(c.slot)) {
        use std::fmt::Write;
        deadline(badge, c.seconds);
        let _ = write!(badge, "  #{}", c.slot + 1);
    }
    let color = if review {
        let program = desk.program();
        write_review_status(
            status,
            program,
            program.is_some_and(|slot| target(&director, slot).is_some()),
        );
        TEXT
    } else if let Some((slot, seconds, push)) = preparation(&director, desk) {
        use std::fmt::Write;
        status.clear();
        if let (Some(current), Some(player)) = (desk.program(), target(&director, slot)) {
            let (hold, next) = if push { ("hold T1", "Possible") } else { ("hold", "Standby") };
            let name = director.hero_name(player);
            let _ = write!(status, "SIM #{}: {hold} | {next} #{} {:.10} in {seconds}s", current + 1, slot + 1, name);
        }
        ON_AIR_BLUE
    } else if let Some((slot, seconds)) = preview(&director, desk) {
        use std::fmt::Write;
        status.clear();
        let name = director.hero_name(target(&director, slot).unwrap());
        let _ = write!(status, "Possible #{} {:.10} ~{seconds}s | Hold", slot + 1, name);
        ON_AIR_BLUE
    } else if enabled {
        write_status(
            status,
            desk.indication(),
            desk.program(),
            desk.program().and_then(|i| target(&director, i)),
            cue,
        )
    } else {
        status.clear();
        TEXT
    };
    for (label, mut text, ink) in &mut labels {
        let value = match label {
            Label::Program if enabled => "SIM",
            Label::Program => "GAME",
            Label::Current => lines.current.as_str(),
            Label::Other(index) => lines.other[*index].as_str(),
            Label::Reply => scene_strip::estimate(reply),
            Label::Number { slot, plain } => {
                let bright = emphasized == Some(*slot);
                if let Some(mut ink) = ink {
                    let shade = if bright {
                        KEYLINE
                    } else if target(&director, *slot).is_some() {
                        TEXT
                    } else {
                        MUTED
                    };
                    ink.set_if_neq(TextColor(shade));
                }
                if bright {
                    badge.as_str()
                } else {
                    plain.as_str()
                }
            }
            Label::Status => {
                if let Some(mut ink) = ink {
                    ink.set_if_neq(TextColor(color));
                }
                status.as_str()
            }
        };
        if text.0 != value {
            text.0.clear();
            text.0.push_str(value);
        }
    }
}
