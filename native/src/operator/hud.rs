use super::*;
use crate::{
    SLOT_COUNT,
    cameras::CameraBudget,
    diagnostics::stat_line,
    director::{Director, Source},
    scene::{actors::Actor, map::MidtownReady, warmup::SceneWarmup},
};
use bevy::diagnostic::DiagnosticsStore;

fn death_status(d: &Director, slot: usize) -> &'static str {
    if d.timeline.corpse(slot).is_some() {
        "Eliminated"
    } else {
        "Awaiting respawn"
    }
}

pub(super) fn refresh_screen(
    d: Res<Director>,
    assets: Res<AssetServer>,
    map: Res<MidtownReady>,
    warmup: Res<SceneWarmup>,
    actors: Query<&Actor>,
    budget: Res<CameraBudget>,
    models: Query<&crate::animation::Motion>,
    diagnostics: Res<DiagnosticsStore>,
    mut texts: Query<(&Label, &mut Text, &mut TextColor)>,
    mut bars: Query<
        (&Health, &mut Node, &mut BackgroundColor),
        (
            Without<Grid>,
            Without<Focus>,
            Without<Setup>,
            Without<WarmupPanel>,
        ),
    >,
    mut layout: Query<
        (&mut Node, Has<Focus>, Has<Setup>, Has<WarmupPanel>),
        (
            Or<(With<Grid>, With<Focus>, With<Setup>, With<WarmupPanel>)>,
            Without<Health>,
        ),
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
    let mut riding = [false; SLOT_COUNT];
    for actor in &actors {
        riding[actor.slot] = actor.flags.ziplining;
    }
    let preview_ready = warmup.show_preview(&d);
    for (mut node, focus, setup, pending) in &mut layout {
        let visible = if setup {
            d.setup_open
        } else if pending {
            !preview_ready
        } else {
            preview_ready && focus == d.focus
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
        let value = if d.timeline.shown[image.0.unwrap_or(d.selected)].is_some() {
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
                if map.failed() {
                    "Midtown assets could not be loaded".into()
                } else if !map.ready() {
                    "Loading Midtown assets…".into()
                } else if d.timeline.roster_valid
                    && models.iter().any(|model| !model.ready(&assets))
                {
                    "Loading hero models…".into()
                } else if !preview_ready {
                    "Preparing preview lighting…".into()
                } else if let Some(match_id) = d.active_match {
                    let connected = d
                        .timeline
                        .shown
                        .iter()
                        .filter(|player| player.is_some())
                        .count();
                    format!("{match_id}   |   {connected}/12 players   |   {}", d.status)
                } else {
                    d.status.clone()
                },
                if map.failed()
                    || d.timeline.source == Source::Live && !d.signal_ok() && !d.receiving()
                {
                    DANGER
                } else {
                    MUTED
                },
            ),
            Label::Mode => {
                if d.visual_audit {
                    ("Model review".into(), AMBER)
                } else if d.timeline.source == Source::Demo {
                    ("Rehearsal".into(), AMBER)
                } else if d.paused {
                    ("Preview paused".into(), AMBER)
                } else if d.signal_ok() && !d.timeline.roster_valid {
                    ("Checking roster".into(), AMBER)
                } else if d.signal_ok() {
                    ("Live signal".into(), READY)
                } else if d.timeline.last_tick.is_some() || !d.receiving() {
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
                    d.timeline.shown[d.selected]
                        .as_ref()
                        .map_or("Waiting for player", |p| d.hero_name(p))
                ),
                TEXT,
            ),
            Label::Cut => (
                if d.cut.cut_status.is_empty() {
                    if d.cut.armed {
                        format!("Cuts enabled  |  HP alert {} (- / +)", d.damage_threshold)
                    } else {
                        format!("Cuts disabled  |  HP alert {} (- / +)", d.damage_threshold)
                    }
                } else {
                    d.cut.cut_status.clone()
                },
                if d.cut.armed { READY } else { MUTED },
            ),
            Label::Arm => (
                if d.cut.armed {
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
                    d.timeline.shown[slot]
                        .as_ref()
                        .map_or("Waiting for player", |p| d.hero_name(p))
                ),
                TEXT,
            ),
            Label::Health(slot) => (
                d.timeline.shown[slot]
                    .as_ref()
                    .map(|p| {
                        if !p.alive() {
                            death_status(&d, slot).into()
                        } else if let Some(ability) = d.ability_label(slot) {
                            format!("{ability}  /  {} HP", p.hp)
                        } else if d.timeline.shooting(slot) {
                            format!("Firing  /  {} HP", p.hp)
                        } else if d.timeline.ult_glow[slot] > 0. || p.flags.ult_active {
                            format!("ULT  /  {} HP", p.hp)
                        } else if d.timeline.recommended == Some(slot) {
                            format!("HOT  /  {} HP", p.hp)
                        } else if d.timeline.threats[slot] > 0. {
                            format!("Fight  /  {} HP", p.hp)
                        } else if p.flags.sliding {
                            format!("Slide  /  {} HP", p.hp)
                        } else if p.flags.wall_sliding {
                            format!("Wall  /  {} HP", p.hp)
                        } else if riding[slot] {
                            format!("Zip  /  {} HP", p.hp)
                        } else {
                            format!("{} HP", p.hp)
                        }
                    })
                    .unwrap_or_default(),
                if d.timeline.ult_glow[slot] > 0.
                    || d.timeline.recommended == Some(slot)
                    || d.timeline.threats[slot] > 0.
                {
                    DANGER
                } else {
                    MUTED
                },
            ),
            Label::FocusHero => (
                d.timeline.shown[d.selected]
                    .as_ref()
                    .map(|p| {
                        let status = if p.alive() {
                            if let Some(ability) = d.ability_label(d.selected) {
                                format!("{ability}  /  {} HP", p.hp)
                            } else if d.timeline.shooting(d.selected) {
                                format!("Firing  /  {} HP", p.hp)
                            } else {
                                format!("{} HP", p.hp)
                            }
                        } else {
                            death_status(&d, d.selected).into()
                        };
                        format!("{}   {}", d.hero_name(p), status)
                    })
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
        if let Some(p) = &d.timeline.shown[*slot] {
            width = (p.hp as f32 / p.max_hp.max(1) as f32).clamp(0., 1.) * 100.;
            tint = if d.timeline.threats[*slot] > 0. {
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
            let value = if d.cut.armed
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
            Action::Pick(slot)
                if d.timeline.ult_glow[slot] > 0.
                    || d.timeline.recommended == Some(slot)
                    || d.timeline.threats[slot] > 0. =>
            {
                DANGER
            }
            Action::Pick(slot) if slot == d.selected => TEXT,
            Action::Pick(slot) if d.cut.taken == Some(slot) => READY,
            Action::Edit if d.editing => BLUE,
            Action::Take if d.cut.armed => READY,
            Action::Connect | Action::Take | Action::Arm => TEXT,
            _ if hover != Interaction::None => MUTED,
            _ => EDGE,
        };
        if matches!(action, Action::Take) {
            let color = if d.cut.armed {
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
