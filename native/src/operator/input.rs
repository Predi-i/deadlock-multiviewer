use super::MatchField;
use crate::{director::Director, ingest::Relay};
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

pub(super) fn input(
    mut director: ResMut<Director>,
    mut search: ResMut<Search>,
    mut focus: ResMut<InputFocus>,
    field: Single<(Entity, &Interaction), With<MatchField>>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
) {
    let (entity, interaction) = *field;
    if mouse.just_pressed(MouseButton::Left) {
        focus.0 = (*interaction == Interaction::Pressed).then_some(entity);
        search.caret = search.value.len();
        search.select_all = false;
    }

    for message in keyboard.read() {
        if message.state != ButtonState::Pressed {
            continue;
        }
        if message.key_code == KeyCode::Tab && !message.repeat {
            focus.0 = (focus.0 != Some(entity)).then_some(entity);
            search.select_all = focus.0.is_some() && !search.value.is_empty();
            continue;
        }
        if focus.0 != Some(entity) {
            continue;
        }
        let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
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
                if let Ok(id @ 1..) = search.value.parse::<u64>() {
                    search.value = id.to_string();
                    search.caret = search.value.len();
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
