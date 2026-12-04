use super::Action;
use crate::{SLOT_COUNT, director::Director};
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

pub(super) fn input(
    mut director: ResMut<Director>,
    interactions: Query<(&Interaction, &Action), Changed<Interaction>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
) {
    for (&interaction, &action) in &interactions {
        if interaction != Interaction::Pressed {
            continue;
        }
        if !matches!(action, Action::Edit) {
            director.editing = false;
        }
        match action {
            Action::Edit => {
                director.editing = true;
                if director.cut.armed {
                    director.cut.armed = false;
                    director.cut.cut_status = "Match ID is being edited. Cuts disabled.".into();
                }
            }
            Action::Connect => director.connect(),
            Action::Demo => director.demo(),
            Action::Focus => director.focus = !director.focus,
            Action::Quality => director.view_rate = director.view_rate.next(),
            Action::Pause => director.toggle_pause(),
            Action::Take => {
                if !director.cut.armed {
                    director.setup_open = true;
                } else {
                    director.take();
                }
            }
            Action::Pick(index) => director.selected = index,
            Action::TakeSlot(index) => {
                director.selected = index;
                director.take();
            }
            Action::Setup => director.setup_open = !director.setup_open,
            Action::CopySetup => {
                director.cut.cut_status = match crate::hotkeys::copy_setup() {
                    Ok(()) => "Camera bindings copied. Paste into the Deadlock console.",
                    Err(error) => error,
                }
                .into();
            }
            Action::Arm => {
                if director.cut.armed {
                    director.cut.armed = false;
                    director.cut.cut_status = "Camera cuts disabled".into();
                } else if director.cut_ready() {
                    director.arm_current_roster();
                    director.setup_open = false;
                    director.cut.cut_status = "Cuts enabled. Enter cuts to preview.".into();
                } else {
                    director.cut.cut_status =
                        "Connect the same live match and verify all 12 player slots".into();
                }
            }
        }
    }
    for message in keyboard.read() {
        if message.state != ButtonState::Pressed {
            continue;
        }
        if director.editing {
            if message.key_code == KeyCode::KeyV
                && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
            {
                if let Some(match_id) = crate::hotkeys::match_from_clipboard() {
                    director.match_text = match_id;
                } else {
                    director.cut.cut_status = "Clipboard must contain a numeric Match ID".into();
                }
                continue;
            }
            match &message.logical_key {
                Key::Backspace => {
                    director.match_text.pop();
                }
                Key::Escape => director.editing = false,
                Key::Enter => director.connect(),
                Key::Character(c)
                    if c.bytes().all(|b| b.is_ascii_digit()) && director.match_text.len() < 15 =>
                {
                    director.match_text.push_str(c)
                }
                _ => {}
            }
        } else if !message.repeat {
            match message.key_code {
                KeyCode::Escape => {
                    director.setup_open = false;
                    director.focus = false;
                }
                KeyCode::Space => director.toggle_pause(),
                KeyCode::Tab => director.focus = !director.focus,
                KeyCode::KeyB => director.pick_best(),
                KeyCode::ArrowLeft => {
                    director.selected = (director.selected + SLOT_COUNT - 1) % SLOT_COUNT
                }
                KeyCode::ArrowRight => director.selected = (director.selected + 1) % SLOT_COUNT,
                KeyCode::Minus => {
                    director.damage_threshold = (director.damage_threshold - 25).max(25)
                }
                KeyCode::Equal => {
                    director.damage_threshold = (director.damage_threshold + 25).min(1000)
                }
                KeyCode::Enter if !director.setup_open => director.take(),
                other => {
                    let function_keys = [
                        KeyCode::F1,
                        KeyCode::F2,
                        KeyCode::F3,
                        KeyCode::F4,
                        KeyCode::F5,
                        KeyCode::F6,
                        KeyCode::F7,
                        KeyCode::F8,
                        KeyCode::F9,
                        KeyCode::F10,
                        KeyCode::F11,
                        KeyCode::F12,
                    ];
                    if let Some(slot) = function_keys.iter().position(|key| *key == other) {
                        director.selected = slot;
                    }
                }
            }
        }
    }
}
