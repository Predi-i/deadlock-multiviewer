use super::{
    input::{FpsInput, Search},
    *,
};
use crate::{
    alerts::{AlertDirector, TakeCueState, TakePhase, takeable_pov},
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::{Desk, Mode},
    perf::PerformanceSettings,
    scene::map::MidtownReady,
};
use bevy::{a11y::AccessibilityNode, ecs::system::SystemParam, input_focus::InputFocus};

#[derive(SystemParam)]
pub(super) struct PerfHudQueries<'w, 's> {
    fps_field: Query<
        'w,
        's,
        (
            Entity,
            &'static mut BorderColor,
            &'static mut AccessibilityNode,
        ),
        (With<FpsField>, Without<MatchField>, Without<MatchStatus>),
    >,
    fps_value: Query<
        'w,
        's,
        (
            &'static mut Text,
            &'static mut TextColor,
            &'static mut BackgroundColor,
        ),
        (
            With<FpsValue>,
            Without<MatchValue>,
            Without<MatchStatus>,
            Without<FpsStatus>,
            Without<CadenceStatus>,
        ),
    >,
    fps_status: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<FpsStatus>,
            Without<MatchValue>,
            Without<MatchStatus>,
            Without<FpsValue>,
            Without<CadenceStatus>,
        ),
    >,
    cadence_buttons: Query<
        'w,
        's,
        (
            &'static CadencePreset,
            &'static Children,
            &'static mut BackgroundColor,
        ),
        (Without<MatchValue>, Without<FpsValue>),
    >,
    cadence_status: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<CadenceStatus>,
            Without<MatchValue>,
            Without<MatchStatus>,
            Without<FpsValue>,
            Without<FpsStatus>,
        ),
    >,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn refresh(
    (director, bridge): (Res<Director>, Option<Res<DeadlockBridge>>),
    perf: Res<PerformanceSettings>,
    map: Res<MidtownReady>,
    warmup: Res<warmup::SceneWarmup>,
    search: Res<Search>,
    fps_input: Res<FpsInput>,
    focus: Res<InputFocus>,
    mut field: Single<(Entity, &mut BorderColor, &mut AccessibilityNode), With<MatchField>>,
    value: Single<(&mut Text, &mut TextColor, &mut BackgroundColor), With<MatchValue>>,
    status: Single<
        (&mut Text, &mut AccessibilityNode),
        (With<MatchStatus>, Without<MatchValue>, Without<MatchField>),
    >,
    perf_hud: PerfHudQueries,
    mut feeds: Query<(&PreviewImage, &mut Visibility), Without<HeroName>>,
    mut captions: Query<(&HeroName, &Children, &mut Visibility), Without<PreviewImage>>,
    mut plain_texts: Query<
        (&mut Text, &mut TextColor),
        (
            Without<MatchValue>,
            Without<MatchStatus>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<CadenceStatus>,
        ),
    >,
    mut last_fps_paint: Local<Option<std::time::Instant>>,
    mut last_perf_state: Local<Option<(crate::perf::TileCadence, Option<u32>)>>,
) {
    let PerfHudQueries {
        mut fps_field,
        mut fps_value,
        mut fps_status,
        mut cadence_buttons,
        mut cadence_status,
    } = perf_hud;

    let now = std::time::Instant::now();
    let fps_due =
        last_fps_paint.is_none_or(|prev| now.saturating_duration_since(prev).as_millis() >= 250);
    let perf_ui_changed = *last_perf_state != Some((perf.cadence, perf.fps_cap));
    let any_ui_dirty = perf_ui_changed
        || director.is_changed()
        || map.is_changed()
        || warmup.is_changed()
        || search.is_changed()
        || fps_input.is_changed()
        || focus.is_changed();

    if !any_ui_dirty && !fps_due {
        return;
    }

    if fps_input.error.is_some() || fps_due {
        *last_fps_paint = Some(now);
        if let Ok(mut fstat) = fps_status.single_mut() {
            let status_str = if let Some(err) = fps_input.error {
                err.to_owned()
            } else if perf.live_fps >= 1.0 {
                format!("{} fps · 0=max", perf.live_fps.round() as u32)
            } else {
                "0 = uncapped".to_owned()
            };
            if fstat.0 != status_str {
                fstat.0 = status_str;
            }
        }
    }

    if !any_ui_dirty {
        return;
    }
    *last_perf_state = Some((perf.cadence, perf.fps_cap));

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

    // FPS limiter field
    if let Ok((fps_entity, mut fps_edge, mut fps_a11y)) = fps_field.single_mut() {
        let fps_focused = focus.0 == Some(fps_entity);
        fps_edge.set_if_neq(BorderColor::all(if fps_focused {
            TEXT
        } else {
            INPUT_EDGE
        }));
        if fps_input.is_changed() {
            fps_a11y.0.set_value(fps_input.value.as_str());
        }
        if let Ok((mut fval, mut fcol, mut fsel)) = fps_value.single_mut() {
            if fps_focused && !fps_input.select_all {
                let mut with_caret = fps_input.value.clone();
                with_caret.insert(fps_input.caret.min(with_caret.len()), '|');
                fval.set_if_neq(Text::new(with_caret));
            } else {
                let display = if !fps_focused && perf.fps_cap.is_none() && !fps_input.dirty {
                    "Max"
                } else {
                    fps_input.value.as_str()
                };
                if fval.0 != display {
                    fval.0.clear();
                    fval.0.push_str(display);
                }
            }
            let fps_sel = fps_focused && fps_input.select_all;
            fcol.set_if_neq(TextColor(if fps_sel { BACKGROUND } else { TEXT }));
            fsel.set_if_neq(BackgroundColor(if fps_sel { MUTED } else { Color::NONE }));
        }
    }

    // Tile cadence presets (Full / Balanced / Low)
    for (preset, children, mut bg) in &mut cadence_buttons {
        let active = preset.0 == perf.cadence;
        bg.set_if_neq(BackgroundColor(if active {
            ACTIVE_CHIP
        } else {
            Color::NONE
        }));
        if let Some(&child) = children.first()
            && let Ok((_, mut label_color)) = plain_texts.get_mut(child)
        {
            label_color.set_if_neq(TextColor(if active { TEXT } else { MUTED }));
        }
    }
    if let Ok(mut cstat) = cadence_status.single_mut() {
        let target = match perf.cadence {
            crate::perf::TileCadence::Full => "Tiles · 12/frame",
            crate::perf::TileCadence::Balanced => "Tiles · 6/frame",
            crate::perf::TileCadence::Low => "Tiles · 4/frame",
        };
        if cstat.0 != target {
            cstat.0.clear();
            cstat.0.push_str(target);
        }
    }

    let ready = map.ready() && warmup.show_preview(&director);
    let sync_status;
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
    } else if let Some(notice) = bridge.as_deref().and_then(DeadlockBridge::switch_notice) {
        notice
    } else if director.active_match.is_some() {
        let bridge = bridge.as_deref();
        if bridge.is_some_and(|b| b.client_count > 1) {
            "Multiple clients: POV uncertain"
        } else if let Some(bridge) = bridge.filter(|b| b.client_count > 0 && b.connected) {
            sync_status = feed_summary(&director, bridge, now);
            &sync_status
        } else if bridge.is_some_and(|bridge| bridge.client_count > 0) {
            "Deadlock bridge connected · waiting for match clock"
        } else {
            "Waiting for Deadlock Panorama bridge"
        }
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
        // A live region must not repeat a 10 Hz countdown. Report the
        // state transition, not every change in the fractional lead.
        if spoken_status(&text.0) != spoken_status(status_text) {
            announcement.0.set_label(spoken_status(status_text));
        }
        text.0 = status_text.to_owned();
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
            && let Ok((mut name, _)) = plain_texts.get_mut(children[0])
            && name.0 != hero
        {
            name.0 = hero.to_owned();
        }
    }
}

fn spoken_status(status: &str) -> &str {
    if let Some((_, reason)) = status.strip_prefix("Feed +").and_then(|s|s.split_once(" | ")) {
        if reason.starts_with('#') && reason.ends_with("checked | ID?") {
            "Camera and feed checked. Match ID not verified by game."
        } else {
            reason
        }
    } else {
        status
    }
}

#[test]
fn live_announcements_follow_status_changes_not_the_relay_sawtooth() {
    assert_eq!(spoken_status("Feed +20.0s | #2 19.7s checked | ID?"),
        spoken_status("Feed +17.1s | #10 16.7s checked | ID?"));
    assert_eq!(spoken_status("Feed +16.2s | Short lead"), "Short lead");
    assert_eq!(spoken_status("POV unconfirmed"), "POV unconfirmed");
}

/// Read-only status: only one bridge may supply a camera identity. Its
/// playhead is a game clock estimate, not the output of an OBS scene.
fn feed_summary(director: &Director, bridge: &DeadlockBridge, now: std::time::Instant) -> String {
    if !bridge.is_spectator {
        return "Waiting for spectator mode".into();
    }
    if !bridge.has_single_source(director) {
        return "Waiting for camera confirmation".into();
    }
    let Some(seconds) = bridge.take_client_match_time(director.active_match, now) else {
        return "Waiting for a moving client clock".into();
    };
    let timeline = &director.timeline;
    let Some(cursor) = timeline.live_cue_tick_at(seconds) else {
        return "Clock received: buffering match".into();
    };
    let camera = bridge.camera_epoch(director);
    let pov = camera.map(|key| key.slot);
    let Some(head) = timeline.live_head_time() else {
        return "Waiting for a SourceTV clock".into();
    };
    let raw = head - seconds;
    match director.observations.verify(cursor, pov, now) {
        Ok(proof) if !camera.is_some_and(|key| key.agrees_with(&proof)) => {
            "POV mismatch: check game camera".into()
        }
        Ok(proof) => format!("Feed +{raw:.1}s | #{} {:.1}s checked | ID?", proof.slot()+1, proof.verified_secs()),
        Err(reason) => format!("Feed +{raw:.1}s | {}", reason.description()),
    }
}

fn confirmed_live_pov(director: &Director, bridge: &DeadlockBridge) -> Option<usize> {
    let camera=bridge.camera_epoch(director)?;
    let timeline = &director.timeline;
    unique_live_slot(
        timeline.source,
        director.active_match,
        director.signal_ok(),
        timeline
            .shown
            .iter()
            .enumerate()
            .filter_map(|(slot, player)| {
                let player = player.as_ref()?;
                bridge
                    .is_spectating(player, director.hero_name(player))
                    .then_some(slot)
            }),
    ).filter(|&slot| slot == camera.slot)
}

fn unique_live_slot(
    source: Source,
    active_match: Option<u64>,
    signal_ok: bool,
    mut slots: impl Iterator<Item = usize>,
) -> Option<usize> {
    if source != Source::Live || active_match.is_none() || !signal_ok {
        return None;
    }
    let first = slots.next()?;
    slots.next().is_none().then_some(first)
}

#[allow(clippy::type_complexity)]
pub(super) fn refresh_tiles(
    time: Res<Time>,
    director: Res<Director>,
    alerts: Option<Res<AlertDirector>>,
    bridge: Option<Res<DeadlockBridge>>,
    desk: Option<Res<Desk>>,
    live_trial: Option<Res<live_scenes::Trial>>,
    mut cue_state: Local<TakeCueState>,
    mut tiles: Query<
        (&TileFrame, &mut Node, &mut BorderColor),
        (Without<TileTimerBar>, Without<TileOnAir>),
    >,
    mut timer_bars: Query<
        (&TileTimerBar, &mut Visibility, &mut Node),
        (Without<TileFrame>, Without<TileOnAir>),
    >,
    mut on_air_tags: Query<
        (&TileOnAir, &mut Visibility),
        (Without<TileFrame>, Without<TileTimerBar>),
    >,
) {
    let timeline = &director.timeline;
    let confirmed_pov = bridge
        .as_deref()
        .and_then(|bridge| confirmed_live_pov(&director, bridge));
    let client_tick = bridge.as_deref().and_then(|bridge| {
        let reports_target = bridge.spectating_name.is_some()
            || bridge.spectating_hero_id.is_some()
            || bridge.spectating_hero.is_some();
        if timeline.source != Source::Live
            || director.active_match.is_none()
            || !director.signal_ok()
            || !bridge.has_single_source(&director)
            || (reports_target && confirmed_pov.is_none())
        {
            return None;
        }
        let seconds =
            bridge.take_client_match_time(director.active_match, std::time::Instant::now())?;
        timeline.live_cue_tick_at(seconds)
    });
    let available = std::array::from_fn(|slot| {
        (!director.focus || director.selected == slot)
            && takeable_pov(
                timeline.shown[slot].as_ref(),
                timeline.newest_live_player(slot),
            )
    });
    let desk = desk.as_deref().filter(|d| rehearsal::active(&director, d));
    let (cues, on_air) = if let Some(desk) = desk {
        let cues = if desk.mode() == Mode::Alerts {
            desk.legacy()
        } else {
            [None; crate::SLOT_COUNT]
        };
        (cues, desk.program())
    } else if let Some(trial) = live_trial.as_deref().filter(|_| timeline.source == Source::Live) {
        ([None; crate::SLOT_COUNT], trial.current)
    } else {
        let cues = alerts
            .as_deref()
            .map_or([None; crate::SLOT_COUNT], |alerts| {
                cue_state.update_for_display(
                    alerts,
                    director.active_match,
                    (client_tick, timeline.clock),
                    confirmed_pov,
                    &available,
                    time.elapsed_secs_f64(),
                )
            });
        let live = cue_state.live_label(
            confirmed_pov,
            director.active_match,
            client_tick,
            timeline.clock,
        );
        (cues, live)
    };
    for (TileFrame(slot), mut node, mut border) in &mut tiles {
        let (width, color) = match cues.get(*slot).copied().flatten() {
            _ if on_air == Some(*slot) => (2.0, ON_AIR_BLUE),
            Some(TakePhase::Now { flash: true }) => (4.0, TAKE_FLASH),
            Some(TakePhase::Now { flash: false }) => (4.0, TAKE_RED),
            _ => (1.0, EDGE),
        };
        let (width,color) = match live_trial.as_deref()
            .filter(|_| timeline.source == Source::Live).map(|trial| trial.notice) {
            Some(crate::dlns::Notice::Switch(q,_)) if q == *slot => (4., TAKE_AMBER),
            _ => (width,color),
        };
        let desired = UiRect::all(px(width));
        if node.border != desired {
            node.border = desired;
        }
        border.set_if_neq(BorderColor::all(color));
    }

    for (TileTimerBar(slot), mut visibility, mut node) in &mut timer_bars {
        if let Some(TakePhase::Countdown(progress)) = cues.get(*slot).copied().flatten() {
            visibility.set_if_neq(Visibility::Inherited);
            let width = percent(100.0 * progress.max(0.03));
            if node.width != width {
                node.width = width;
            }
        } else {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }

    for (TileOnAir(slot), mut visibility) in &mut on_air_tags {
        visibility.set_if_neq(if on_air == Some(*slot) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Source, unique_live_slot};

    #[test]
    fn live_mark_requires_one_unambiguous_confirmed_slot() {
        assert_eq!(
            unique_live_slot(Source::Live, Some(1), true, [].into_iter()),
            None
        );
        assert_eq!(
            unique_live_slot(Source::Live, Some(1), true, [6].into_iter()),
            Some(6)
        );
        assert_eq!(
            unique_live_slot(Source::Live, Some(1), true, [6, 8].into_iter()),
            None
        );
    }

    #[test]
    fn live_mark_requires_an_active_live_feed() {
        assert_eq!(
            unique_live_slot(Source::Demo, Some(1), true, [6].into_iter()),
            None
        );
        assert_eq!(
            unique_live_slot(Source::Live, None, true, [6].into_iter()),
            None
        );
        assert_eq!(
            unique_live_slot(Source::Live, Some(1), false, [6].into_iter()),
            None
        );
    }
}
