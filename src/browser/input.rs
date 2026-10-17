//! Publish native content input to the browser bridge's UI event queue.

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::ModifiersState;

use crate::ui_events::{self, UiEvent};

pub(super) const WHEEL_LINE_SCROLL_PIXELS: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DownloadShortcut {
    SaveAs,
    Manager,
}

pub(super) fn download_shortcut(
    key: &winit::keyboard::Key,
    modifiers: ModifiersState,
) -> Option<DownloadShortcut> {
    if !(modifiers.control_key() || modifiers.super_key())
        || modifiers.alt_key()
        || modifiers.shift_key()
    {
        return None;
    }
    let winit::keyboard::Key::Character(key) = key else {
        return None;
    };
    if key.eq_ignore_ascii_case("s") {
        Some(DownloadShortcut::SaveAs)
    } else if key.eq_ignore_ascii_case("j") {
        Some(DownloadShortcut::Manager)
    } else {
        None
    }
}

pub(super) fn publish(
    event: &WindowEvent,
    position: (f32, f32),
    scale: f32,
    modifiers: ModifiersState,
) {
    let mut input = UiEvent {
        client_x: position.0 as i32,
        client_y: position.1 as i32,
        buttons: ui_events::pointer_state().buttons,
        ctrl_key: modifiers.control_key(),
        shift_key: modifiers.shift_key(),
        alt_key: modifiers.alt_key(),
        meta_key: modifiers.super_key(),
        ..Default::default()
    };
    match event {
        WindowEvent::CursorMoved { .. } => input.kind = "mousemove".into(),
        WindowEvent::CursorLeft { .. } => {
            input.kind = "mousemove".into();
            input.client_x = -1;
            input.client_y = -1;
        }
        WindowEvent::MouseInput { state, button, .. } => {
            let (button, mask) = match button {
                MouseButton::Left => (0, 1),
                MouseButton::Middle => (1, 4),
                MouseButton::Right => (2, 2),
                _ => return,
            };
            input.button = button;
            if *state == ElementState::Pressed {
                input.kind = "mousedown".into();
                input.buttons |= mask;
            } else {
                input.kind = "mouseup".into();
                input.buttons &= !mask;
            }
        }
        WindowEvent::MouseWheel { delta, .. } => {
            input.kind = "wheel".into();
            input.delta_y = match delta {
                MouseScrollDelta::LineDelta(_, y) => -f64::from(*y * WHEEL_LINE_SCROLL_PIXELS),
                MouseScrollDelta::PixelDelta(point) => -point.y / f64::from(scale),
            };
        }
        WindowEvent::KeyboardInput { event, .. } => {
            input = crate::embedded_window::native_keyboard_input(event, modifiers);
        }
        _ => return,
    }
    ui_events::push(input);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_shortcuts_require_an_unmodified_command_chord() {
        let s = winit::keyboard::Key::Character("S".into());
        assert_eq!(
            download_shortcut(&s, ModifiersState::CONTROL),
            Some(DownloadShortcut::SaveAs)
        );
        assert_eq!(
            download_shortcut(&s, ModifiersState::SUPER),
            Some(DownloadShortcut::SaveAs)
        );
        assert_eq!(download_shortcut(&s, ModifiersState::empty()), None);
        assert_eq!(
            download_shortcut(&s, ModifiersState::CONTROL | ModifiersState::SHIFT),
            None
        );
        let j = winit::keyboard::Key::Character("j".into());
        assert_eq!(
            download_shortcut(&j, ModifiersState::SUPER),
            Some(DownloadShortcut::Manager)
        );
    }
}
