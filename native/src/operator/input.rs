use super::{CadencePreset, FpsField, MatchField, TileFrame, rehearsal};
use crate::{
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::Desk,
    ingest::Relay,
    perf::{PerformanceSettings, parse_fps_cap},
};
use std::time::Instant;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    input_focus::InputFocus,
    prelude::*,
};

#[derive(Resource, Default)]
pub(super) struct Search {
    pub(super) value: String,
    pub(super) caret: usize,
    pub(super) select_all: bool,
    pub(super) error: Option<&'static str>,
    pub(super) relay: Option<Relay>,
}

#[derive(Resource)]
pub(super) struct FpsInput {
    pub(super) value: String,
    pub(super) caret: usize,
    pub(super) select_all: bool,
    pub(super) error: Option<&'static str>,
    pub(super) dirty: bool,
}

impl Default for FpsInput {
    fn default() -> Self {
        Self {
            value: crate::perf::DEFAULT_FPS_CAP.to_string(),
            caret: 2,
            select_all: false,
            error: None,
            dirty: false,
        }
    }
}

impl FpsInput {
    pub(super) fn sync_from_cap(&mut self, cap: Option<u32>) {
        self.value = cap.map_or_else(|| "0".to_owned(), |c| c.to_string());
        self.caret = self.value.len();
        self.select_all = false;
        self.error = None;
        self.dirty = false;
    }

    fn clear_selection(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.value.clear();
            self.caret = 0;
        }
    }

    fn commit(&mut self, perf: &mut PerformanceSettings) -> bool {
        match parse_fps_cap(&self.value) {
            Ok(cap) => {
                perf.fps_cap = cap;
                self.sync_from_cap(cap);
                true
            }
            Err(err) => {
                self.error = Some(err);
                false
            }
        }
    }
}

/// Input is sampled before the next layout pass. Never join two clicks
/// through a panel transition, even if the slot number stays the same.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct TileSurface<'w, 's> {
    desk_view: Option<ResMut<'w, super::desk_view::View>>,
    toggles: Query<'w, 's, (&'static super::desk_view::Toggle, &'static Interaction)>,
    windows: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    tiles: Query<
        'w,
        's,
        (
            Entity,
            &'static TileFrame,
            &'static Interaction,
            Option<&'static ComputedNode>,
            Option<&'static UiGlobalTransform>,
        ),
        (Without<MatchField>, Without<FpsField>, Without<CadencePreset>),
    >,
    #[cfg(windows)]
    panels: Query<
        'w,
        's,
        (&'static Node, &'static ComputedNode),
        With<super::replay_picker::MixPanel>,
    >,
}

impl TileSurface<'_, '_> {
    fn stable_panel(&self) -> Option<bool> {
        #[cfg(not(windows))]
        return Some(false);
        #[cfg(windows)]
        {
            let mut visible = false;
            for (node, bounds) in &self.panels {
                let shown = node.display != Display::None;
                if shown != (bounds.size().y > 0.) {
                    return None;
                }
                visible |= shown;
            }
            Some(visible)
        }
    }

    fn location(&self, id: Entity, panel: Option<bool>) -> Option<TileLocation> {
        let (_, _, _, bounds, transform) = self.tiles.get(id).ok()?;
        Some(TileLocation {
            id,
            size: bounds.map(ComputedNode::size),
            transform: transform.copied(),
            panel: panel?,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
struct TileLocation {
    id: Entity,
    size: Option<Vec2>,
    transform: Option<UiGlobalTransform>,
    panel: bool,
}

/// The two halves of a manual take must refer to the same source,
/// session and player, even if a reconnect was drained in one update.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct TilePress {
    location: TileLocation,
    source: Source,
    slot: usize,
    session: Option<(Option<u64>, Option<Instant>, Option<u64>)>,
    player: Option<(i32, u32, u8)>,
}

impl TilePress {
    fn at(
        director: &Director,
        bridge: Option<&DeadlockBridge>,
        slot: usize,
        location: TileLocation,
    ) -> Self {
        let source = director.timeline.source;
        Self {
            location,
            source,
            slot,
            session: (source == Source::Live).then(|| (
                director.active_match,
                director.opened_at,
                bridge.map(DeadlockBridge::gesture_generation),
            )),
            player: director.timeline.shown[slot]
                .as_ref()
                .map(|p| (p.controller_index, p.hero, p.team)),
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn input(
    mut director: ResMut<Director>,
    mut perf: Option<ResMut<PerformanceSettings>>,
    mut bridge: Option<ResMut<DeadlockBridge>>,
    mut search: ResMut<Search>,
    mut fps_input: Option<ResMut<FpsInput>>,
    mut focus: ResMut<InputFocus>,
    match_field: Single<(Entity, &Interaction), With<MatchField>>,
    fps_field: Query<(Entity, &Interaction), (With<FpsField>, Without<MatchField>)>,
    presets: Query<
        (&CadencePreset, &Interaction),
        (Without<MatchField>, Without<FpsField>, Without<TileFrame>),
    >,
    mut surface: TileSurface,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
    mut last_tile_click: Local<Option<(TilePress, Instant)>>,
    mut desk: Option<ResMut<Desk>>,
    controls: Query<(&rehearsal::Control, &Interaction)>,
) {
    let panel = surface.stable_panel();
    // Invalidate on an intermediate movement as well as a changed endpoint.
    // The operator may keep selecting while a stable setup panel is open.
    if let Some((old, at)) = *last_tile_click {
        let current = surface.location(old.location.id, panel).and_then(|location| {
            let (_, tile, ..) = surface.tiles.get(location.id).ok()?;
            Some(TilePress::at(&director, bridge.as_deref(), tile.0, location))
        });
        if at.elapsed().as_millis() > 380 || current != Some(old) {
            *last_tile_click = None;
        }
    }
    let (match_entity, match_interaction) = *match_field;
    let fps_entry = fps_field.iter().next();
    let fps_entity = fps_entry.map(|(e, _)| e);

    if mouse.just_pressed(MouseButton::Left) {
        let was_fps = fps_entity.is_some() && focus.0 == fps_entity;
        let mut clicked_preset = false;
        let mut rehearsal_tick = None;
        if let Some(desk) = desk
            .as_deref_mut()
            .filter(|d| rehearsal::active(&director, d))
        {
            // read_feed has already advanced; expire stale cues before recording any input.
            let timeline = &director.timeline;
            rehearsal_tick = timeline
                .last_tick
                .filter(|&t| timeline.roster_valid && desk.display_current(timeline.clock, t));
            desk.sync_input(rehearsal_tick);
            for (control, interaction) in &controls {
                if *interaction != Interaction::Pressed {
                    continue;
                }
                match *control {
                    rehearsal::Control::Mode(mode) if mode != desk.mode() => desk.set_mode(mode),
                    rehearsal::Control::Stats if rehearsal::stats_enabled(&director, desk) => {
                        if let Some(tick) = rehearsal_tick.filter(|_| desk.stats_reply().is_none()) {
                            desk.check_stats(timeline.rehearsal_frames(), tick);
                        }
                    }
                    rehearsal::Control::Skip
                        if rehearsal_tick.is_some() && rehearsal::suggestion(&director, desk).is_some() =>
                    {
                        desk.dismiss()
                    }
                    _ => {}
                }
                clicked_preset = true;
                break;
            }
        }
        if let Some(perf) = perf.as_deref_mut() {
            for (preset, interaction) in &presets {
                if *interaction == Interaction::Pressed {
                    perf.set_cadence(preset.0);
                    clicked_preset = true;
                }
            }
        }

        let mut clicked_tile = false;
        if !clicked_preset {
            for (entity, TileFrame(slot), interaction, ..) in &surface.tiles {
                if *interaction == Interaction::Pressed {
                    clicked_tile = true;
                    let Some(location) = surface.location(entity, panel) else {
                        *last_tile_click = None;
                        break;
                    };
                    let now = Instant::now();
                    let press = TilePress::at(&director, bridge.as_deref(), *slot, location);
                    let is_double = last_tile_click.is_some_and(|(previous, prev_at)| {
                        previous == press
                            && now.saturating_duration_since(prev_at).as_millis() <= 380
                    });
                    if is_double {
                        *last_tile_click = None;
                        if press.source == Source::Demo {
                            // Never send a recording click to a game, not even
                            // while the rehearsal desk is absent or detaching.
                            if let Some(desk) = desk.as_deref_mut()
                                && rehearsal_tick.is_some()
                                && rehearsal::target(&director, *slot).is_some()
                            {
                                desk.take(*slot);
                            }
                        } else if let (Some(player), Some(bridge)) = (
                            director.timeline.shown[*slot].as_ref(),
                            bridge.as_deref_mut(),
                        ) {
                            let target = director
                                .timeline
                                .newest_live_player(*slot)
                                .filter(|newest| player.same_player(newest))
                                .unwrap_or(player);
                            bridge.spectate_player(*slot, target, director.hero_name(target));
                        }
                    } else {
                        *last_tile_click = Some((press, now));
                    }
                    break;
                }
            }
        }

        if !clicked_tile || (desk.is_some() && director.timeline.source == Source::Demo && rehearsal_tick.is_none()) {
            *last_tile_click = None;
        }
        if clicked_preset || clicked_tile {
            focus.0 = None;
        } else if *match_interaction == Interaction::Pressed {
            focus.0 = Some(match_entity);
            search.caret = search.value.len();
            search.select_all = false;
        } else if let Some((entity, interaction)) = fps_entry
            && *interaction == Interaction::Pressed
        {
            focus.0 = Some(entity);
            if let Some(fps) = fps_input.as_deref_mut() {
                fps.caret = fps.value.len();
                fps.select_all = !fps.value.is_empty();
            }
        } else {
            focus.0 = None;
            search.select_all = false;
        }

        if was_fps
            && focus.0 != fps_entity
            && let (Some(fps), Some(perf)) = (fps_input.as_deref_mut(), perf.as_deref_mut())
        {
            if fps.dirty {
                if !fps.commit(perf) {
                    fps.sync_from_cap(perf.fps_cap);
                }
            } else {
                fps.select_all = false;
            }
        }
    }

    let can_use_desk = panel == Some(false)
        && surface.windows.single().is_ok_and(|w| w.focused)
        && desk.as_deref().is_some_and(|d| super::desk_view::eligible(&director, d));
    let mouse_down = mouse.just_pressed(MouseButton::Left);
    if let Some(view) = surface.desk_view.as_deref_mut() {
        if panel != Some(false) {
            view.open = false;
        } else if can_use_desk && mouse_down && surface.toggles.iter().any(|(t, i)| {
            t.0 == view.open && *i == Interaction::Pressed
        }) {
            view.open = !view.open;
            *last_tile_click = None;
        }
    }
    let mut handled = mouse_down;
    for message in keyboard.read() {
        if message.state != ButtonState::Pressed {
            continue;
        }
        if let Some(view) = surface.desk_view.as_deref_mut() {
            if view.open && message.key_code == KeyCode::Tab {
                continue; // Hidden setup fields must never take keyboard focus.
            }
            if can_use_desk && !handled && !message.repeat && focus.0.is_none()
                && matches!(message.key_code, KeyCode::F2 | KeyCode::Space | KeyCode::Escape)
                && !keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight,
                    KeyCode::AltLeft, KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight])
            {
                match message.key_code {
                    KeyCode::F2 => view.open = !view.open,
                    KeyCode::Escape if view.open => view.open = false,
                    KeyCode::Space if view.open => {
                        if let Some(desk) = desk.as_deref_mut() {
                            view.accept(&director, desk);
                        }
                    }
                    _ => continue,
                }
                *last_tile_click = None;
                handled = true;
                continue;
            }
        }
        if message.key_code == KeyCode::Tab && !message.repeat {
            if let Some(fps_e) = fps_entity {
                if focus.0 == Some(fps_e)
                    && let (Some(fps), Some(perf)) =
                        (fps_input.as_deref_mut(), perf.as_deref_mut())
                    && fps.dirty
                    && !fps.commit(perf)
                {
                    fps.sync_from_cap(perf.fps_cap);
                }
                focus.0 = match focus.0 {
                    None => Some(match_entity),
                    Some(e) if e == match_entity => Some(fps_e),
                    _ => None,
                };
            } else {
                focus.0 = (focus.0 != Some(match_entity)).then_some(match_entity);
            }
            search.select_all = focus.0 == Some(match_entity) && !search.value.is_empty();
            if let Some(fps) = fps_input.as_deref_mut() {
                fps.select_all = focus.0 == fps_entity && !fps.value.is_empty();
            }
            continue;
        }

        let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);

        if fps_entity.is_some() && focus.0 == fps_entity {
            let Some(fps) = fps_input.as_deref_mut() else {
                continue;
            };
            if ctrl && message.key_code == KeyCode::KeyA {
                fps.select_all = !fps.value.is_empty();
                continue;
            }
            match &message.logical_key {
                Key::Enter if !message.repeat => {
                    if let Some(perf) = perf.as_deref_mut()
                        && fps.commit(perf)
                    {
                        focus.0 = None;
                    }
                }
                Key::Escape => {
                    if let Some(perf) = perf.as_deref() {
                        fps.sync_from_cap(perf.fps_cap);
                    }
                    focus.0 = None;
                }
                Key::ArrowLeft | Key::Home => {
                    fps.caret = if fps.select_all || message.logical_key == Key::Home {
                        0
                    } else {
                        fps.caret.saturating_sub(1)
                    };
                    fps.select_all = false;
                }
                Key::ArrowRight | Key::End => {
                    fps.caret = if fps.select_all || message.logical_key == Key::End {
                        fps.value.len()
                    } else {
                        (fps.caret + 1).min(fps.value.len())
                    };
                    fps.select_all = false;
                }
                Key::Backspace | Key::Delete => {
                    if fps.select_all {
                        fps.clear_selection();
                    } else if message.logical_key == Key::Backspace && fps.caret > 0 {
                        fps.caret -= 1;
                        let caret = fps.caret;
                        fps.value.remove(caret);
                    } else if message.logical_key == Key::Delete && fps.caret < fps.value.len() {
                        let caret = fps.caret;
                        fps.value.remove(caret);
                    }
                    fps.dirty = true;
                    fps.error = None;
                }
                Key::Character(c) if !ctrl && c.bytes().all(|b| b.is_ascii_digit()) => {
                    fps.clear_selection();
                    if fps.value.len() + c.len() <= 4 {
                        let caret = fps.caret;
                        fps.value.insert_str(caret, c);
                        fps.caret += c.len();
                        fps.dirty = true;
                        fps.error = None;
                    }
                }
                _ => {}
            }
            continue;
        }

        if focus.0 != Some(match_entity) {
            continue;
        }
        if ctrl && message.key_code == KeyCode::KeyA {
            search.select_all = !search.value.is_empty();
            continue;
        }
        if ctrl && message.key_code == KeyCode::KeyV {
            search.paste(crate::platform::clipboard_text().as_deref());
            continue;
        }
        match &message.logical_key {
            Key::Enter if !message.repeat => {
                if let Ok(id) = search.value.parse::<u64>()
                    && id > 0
                {
                    focus.0 = None;
                    search.select_all = false;
                    search.error = None;
                    if let Some(relay) = search.relay.clone() {
                        director.open_relay(relay);
                    } else {
                        director.open_match(id);
                    }
                } else {
                    search.error = Some("Enter a valid match ID.");
                }
            }
            Key::Escape => {
                focus.0 = None;
                search.select_all = false;
                search.error = None;
            }
            Key::ArrowLeft | Key::Home => {
                search.caret = if search.select_all || message.logical_key == Key::Home {
                    0
                } else {
                    search.caret.saturating_sub(1)
                };
                search.select_all = false;
            }
            Key::ArrowRight | Key::End => {
                search.caret = if search.select_all || message.logical_key == Key::End {
                    search.value.len()
                } else {
                    (search.caret + 1).min(search.value.len())
                };
                search.select_all = false;
            }
            Key::Backspace | Key::Delete => {
                if search.select_all {
                    search.clear_selection();
                } else if message.logical_key == Key::Backspace && search.caret > 0 {
                    search.caret -= 1;
                    let caret = search.caret;
                    search.value.remove(caret);
                    search.relay = None;
                } else if message.logical_key == Key::Delete && search.caret < search.value.len() {
                    let caret = search.caret;
                    search.value.remove(caret);
                    search.relay = None;
                }
                search.error = None;
            }
            Key::Character(c) if !ctrl && c.bytes().all(|b| b.is_ascii_digit()) => {
                search.clear_selection();
                if search.value.len() + c.len() <= 20 {
                    let caret = search.caret;
                    search.value.insert_str(caret, c);
                    search.caret += c.len();
                    search.error = None;
                    search.relay = None;
                }
            }
            _ => {}
        }
    }
}

impl Search {
    fn paste(&mut self, clipboard: Option<&str>) {
        let Some(value) = clipboard.filter(|value| !value.is_empty()) else {
            self.error = Some("Paste a match ID or Valve SourceTV link.");
            return;
        };
        if value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit()) {
            self.value = value.to_owned();
            self.relay = None;
        } else if let Ok(relay) = value.parse::<Relay>() {
            self.value = relay.match_id.to_string();
            self.relay = Some(relay);
        } else {
            self.error = Some("Paste a match ID or Valve SourceTV link.");
            return;
        }
        self.caret = self.value.len();
        self.select_all = false;
        self.error = None;
    }

    fn clear_selection(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.value.clear();
            self.caret = 0;
            self.relay = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn key(app: &mut App, key_code: KeyCode, logical_key: Key) {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    #[test]
    fn match_search_only_edits_when_focused_and_rejects_zero() {
        let mut app = App::new();
        app.init_resource::<Search>()
            .init_resource::<InputFocus>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .insert_resource(Director::new(PathBuf::new(), Vec::new(), None))
            .add_message::<KeyboardInput>()
            .add_systems(Update, input);
        let field = app.world_mut().spawn((MatchField, Interaction::None)).id();

        key(&mut app, KeyCode::Digit1, Key::Character("1".into()));
        assert!(app.world().resource::<Search>().value.is_empty());
        key(&mut app, KeyCode::Tab, Key::Tab);
        assert_eq!(app.world().resource::<InputFocus>().0, Some(field));
        key(&mut app, KeyCode::Digit0, Key::Character("0".into()));
        key(&mut app, KeyCode::Enter, Key::Enter);
        assert_eq!(
            app.world().resource::<Search>().error,
            Some("Enter a valid match ID.")
        );
        assert!(app.world().resource::<Director>().active_match.is_none());
        key(&mut app, KeyCode::Escape, Key::Escape);
        assert!(app.world().resource::<InputFocus>().0.is_none());
    }

    #[test]
    fn pasted_valve_link_shows_only_the_match_id() {
        let mut search = Search::default();
        search.paste(Some("https://dist1-ord1.steamcontent.com/tv/42_123"));
        assert_eq!(search.value, "42");
        assert_eq!(search.relay.as_ref().map(|relay| relay.match_id), Some(42));
        search.paste(Some("43"));
        assert_eq!(search.value, "43");
        assert!(search.relay.is_none());
    }
}
