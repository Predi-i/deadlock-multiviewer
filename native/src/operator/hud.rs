use super::{input::Search, *};
use crate::{director::Director, scene::map::MidtownReady};
use bevy::{a11y::AccessibilityNode, input_focus::InputFocus};

pub(super) fn refresh(
    director: Res<Director>,
    map: Res<MidtownReady>,
    warmup: Res<warmup::SceneWarmup>,
    search: Res<Search>,
    focus: Res<InputFocus>,
    mut field: Single<(Entity, &mut BorderColor, &mut AccessibilityNode), With<MatchField>>,
    value: Single<(&mut Text, &mut TextColor, &mut BackgroundColor), With<MatchValue>>,
    status: Single<
        (&mut Text, &mut AccessibilityNode),
        (With<MatchStatus>, Without<MatchValue>, Without<MatchField>),
    >,
    mut feeds: Query<(&PreviewImage, &mut Visibility), Without<HeroName>>,
    mut captions: Query<(&HeroName, &Children, &mut Visibility), Without<PreviewImage>>,
    mut names: Query<&mut Text, (Without<MatchValue>, Without<MatchStatus>)>,
) {
    let (field_entity, edge, accessible) = &mut *field;
    let focused = focus.0 == Some(*field_entity);
    edge.set_if_neq(BorderColor::all(if focused { TEXT } else { INPUT_EDGE }));
    if search.is_changed() {
        accessible.0.set_value(search.value.as_str());
    }

    let (mut value, mut color, mut selection) = value.into_inner();
    if focused && !search.select_all {
        let mut with_caret = search.value.clone();
        with_caret.insert(search.caret, '|');
        value.set_if_neq(Text::new(with_caret));
    } else if value.0 != search.value {
        value.0.clone_from(&search.value);
    }
    let selected = focused && search.select_all;
    color.set_if_neq(TextColor(if selected { BACKGROUND } else { TEXT }));
    selection.set_if_neq(BackgroundColor(if selected { MUTED } else { Color::NONE }));

    let ready = map.ready() && warmup.show_preview(&director);
    let status_text = if let Some(error) = search.error {
        error
    } else if map.failed() {
        "Could not load Midtown."
    } else if director.active_match.is_some() && (!director.receiving() || !director.signal_ok()) {
        if director.receiving() && director.timeline.last_tick.is_some() {
            "Live signal lost. Press Enter to retry."
        } else {
            &director.status
        }
    } else if !ready {
        "Preparing cameras…"
    } else if director.active_match.is_some() {
        &director.status
    } else if director.timeline.last_tick.is_some() {
        "Recorded match"
    } else if director.status.is_empty() {
        if search.value.is_empty() {
            "Type a match ID or paste a SourceTV link"
        } else {
            "Press Enter to open"
        }
    } else {
        &director.status
    };
    let (mut text, mut announcement) = status.into_inner();
    if text.0 != status_text {
        text.0 = status_text.to_owned();
        announcement.0.set_label(status_text);
    }

    for (PreviewImage(slot), mut visibility) in &mut feeds {
        visibility.set_if_neq(if ready && director.timeline.shown[*slot].is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    for (HeroName(slot), children, mut visibility) in &mut captions {
        let hero = director.timeline.shown[*slot]
            .as_ref()
            .map(|player| director.hero_name(player));
        visibility.set_if_neq(if hero.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        if let Some(hero) = hero
            && let Ok(mut name) = names.get_mut(children[0])
            && name.0 != hero
        {
            name.0 = hero.to_owned();
        }
    }
}
