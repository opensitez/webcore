//! Native shell for an embedded Webcore document.
//!
//! The browser owns the OS window, input translation and presentation. An
//! embedding runtime supplies only document painting and guest callbacks.

use std::sync::Arc;
use std::sync::{Mutex, OnceLock};

use tiny_skia::Pixmap;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::platform::Platform;
use crate::ui_events::{self, UiEvent};

pub trait EmbeddedPage {
    fn title(&self) -> String;
    fn resize(&mut self, width: f32, height: f32);
    fn paint(&mut self, pixmap: &mut Pixmap, scale: f32);
    fn input(&mut self, event: &UiEvent);
    /// Return whether guest work changed the frame.
    fn tick(&mut self) -> bool;
}

struct Shell<P> {
    page: P,
    width: u32,
    height: u32,
    window: Option<Arc<Window>>,
    platform: Option<Platform>,
    pointer: PhysicalPosition<f64>,
    buttons: i32,
    modifiers: ModifiersState,
    pressed_modifiers: u8,
}

fn active_slot() -> &'static Mutex<Option<Arc<Window>>> {
    static ACTIVE: OnceLock<Mutex<Option<Arc<Window>>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

pub fn with_active_window<T>(f: impl FnOnce(&Window) -> T) -> Option<T> {
    active_slot().lock().ok()?.as_ref().map(|window| f(window))
}

pub(crate) fn set_active_window(window: Option<Arc<Window>>) {
    *active_slot().lock().expect("active window lock poisoned") = window;
}

pub fn focus() {
    with_active_window(Window::focus_window);
}

pub fn screen_size() -> Option<(f64, f64)> {
    with_active_window(|window| {
        let monitor = window.current_monitor()?;
        let size = monitor.size();
        let scale = monitor.scale_factor();
        Some((size.width as f64 / scale, size.height as f64 / scale))
    })
    .flatten()
}

pub fn resize_to(width: f64, height: f64) {
    with_active_window(|window| {
        let _ = window.request_inner_size(LogicalSize::new(width, height));
    });
}

pub fn move_to(x: f64, y: f64) {
    with_active_window(|window| {
        window.set_outer_position(winit::dpi::LogicalPosition::new(x, y));
    });
}

pub fn screen_position() -> Option<(f64, f64)> {
    with_active_window(|window| {
        let position = window.outer_position().ok()?;
        let scale = window.scale_factor();
        Some((position.x as f64 / scale, position.y as f64 / scale))
    })
    .flatten()
}

impl<P: EmbeddedPage> ApplicationHandler for Shell<P> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title(self.page.title())
                        .with_inner_size(LogicalSize::new(self.width, self.height)),
                )
                .expect("Failed to create Webcore window"),
        );
        let platform = Platform::new_windowed(window.clone());
        self.page
            .resize(platform.logical_width(), platform.logical_height());
        window.request_redraw();
        *active_slot().lock().unwrap() = Some(window.clone());
        self.window = Some(window);
        self.platform = Some(platform);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                *active_slot().lock().unwrap() = None;
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(platform) = self.platform.as_mut() {
                    platform.resize(size.width, size.height);
                    self.page
                        .resize(platform.logical_width(), platform.logical_height());
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(platform) = self.platform.as_mut() {
                    platform.render(|scale, pixmap| self.page.paint(pixmap, scale));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = position;
                let scale = self
                    .platform
                    .as_ref()
                    .map(Platform::scale_factor)
                    .unwrap_or(1.0);
                self.dispatch(UiEvent {
                    kind: "mousemove".into(),
                    client_x: (position.x / f64::from(scale)) as i32,
                    client_y: (position.y / f64::from(scale)) as i32,
                    buttons: self.buttons,
                    ctrl_key: self.modifiers.control_key(),
                    shift_key: self.modifiers.shift_key(),
                    alt_key: self.modifiers.alt_key(),
                    meta_key: self.modifiers.super_key(),
                    ..UiEvent::default()
                });
            }
            WindowEvent::CursorLeft { .. } => {
                self.dispatch(UiEvent {
                    kind: "mousemove".into(),
                    client_x: -1,
                    client_y: -1,
                    buttons: self.buttons,
                    ..UiEvent::default()
                });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (button, mask) = match button {
                    MouseButton::Left => (0, 1),
                    MouseButton::Middle => (1, 4),
                    MouseButton::Right => (2, 2),
                    _ => (0, 0),
                };
                if state == ElementState::Pressed {
                    self.buttons |= mask;
                } else {
                    self.buttons &= !mask;
                }
                let scale = self
                    .platform
                    .as_ref()
                    .map(Platform::scale_factor)
                    .unwrap_or(1.0);
                self.dispatch(UiEvent {
                    kind: if state == ElementState::Pressed {
                        "mousedown"
                    } else {
                        "mouseup"
                    }
                    .into(),
                    client_x: (self.pointer.x / f64::from(scale)) as i32,
                    client_y: (self.pointer.y / f64::from(scale)) as i32,
                    button,
                    buttons: self.buttons,
                    ctrl_key: self.modifiers.control_key(),
                    shift_key: self.modifiers.shift_key(),
                    alt_key: self.modifiers.alt_key(),
                    meta_key: self.modifiers.super_key(),
                    ..UiEvent::default()
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self
                    .platform
                    .as_ref()
                    .map(Platform::scale_factor)
                    .unwrap_or(1.0);
                let delta_y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -(y as f64) * 100.0,
                    MouseScrollDelta::PixelDelta(p) => -p.y / f64::from(scale),
                };
                self.dispatch(UiEvent {
                    kind: "wheel".into(),
                    delta_y,
                    client_x: (self.pointer.x / f64::from(scale)) as i32,
                    client_y: (self.pointer.y / f64::from(scale)) as i32,
                    buttons: self.buttons,
                    ctrl_key: self.modifiers.control_key(),
                    shift_key: self.modifiers.shift_key(),
                    alt_key: self.modifiers.alt_key(),
                    meta_key: self.modifiers.super_key(),
                    ..UiEvent::default()
                });
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.modifiers = update_native_modifiers(event.physical_key, event.state,
                    self.modifiers, &mut self.pressed_modifiers);
                self.dispatch(native_keyboard_input(&event, self.modifiers));
            }
            WindowEvent::Focused(false) => {
                self.modifiers = ModifiersState::empty();
                self.pressed_modifiers = 0;
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let changed = self.page.tick();
        if let Some(window) = self.window.as_ref() {
            let title = self.page.title();
            if window.title() != title {
                window.set_title(&title);
            }
            if changed {
                window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            std::time::Instant::now() + std::time::Duration::from_millis(16),
        ));
    }
}

impl<P: EmbeddedPage> Shell<P> {
    fn dispatch(&mut self, event: UiEvent) {
        ui_events::push(event.clone());
        self.page.input(&event);
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

pub fn run<P: EmbeddedPage>(width: u32, height: u32, page: P) {
    let event_loop = EventLoop::new().expect("Failed to create Webcore event loop");
    let mut shell = Shell {
        page,
        width,
        height,
        window: None,
        platform: None,
        pointer: PhysicalPosition::new(0.0, 0.0),
        buttons: 0,
        modifiers: ModifiersState::empty(),
        pressed_modifiers: 0,
    };
    event_loop
        .run_app(&mut shell)
        .expect("Webcore event loop failed");
}

pub(crate) fn key_fields(key: &Key) -> (String, String, i32) {
    match key {
        Key::Character(text) => {
            let Some(c) = text.chars().next() else {
                return Default::default();
            };
            let lower = c.to_ascii_lowercase();
            let code = match lower {
                'a'..='z' => format!("Key{}", lower.to_ascii_uppercase()),
                '0'..='9' => format!("Digit{lower}"),
                ' ' => "Space".into(),
                _ => String::new(),
            };
            let key_code = if lower.is_ascii_alphabetic() {
                lower.to_ascii_uppercase() as i32
            } else {
                lower as i32
            };
            (c.to_string(), code, key_code)
        }
        Key::Named(named) => {
            let (name, code) = match named {
                NamedKey::Enter => ("Enter", 13),
                NamedKey::Escape => ("Escape", 27),
                NamedKey::Backspace => ("Backspace", 8),
                NamedKey::Tab => ("Tab", 9),
                NamedKey::Control => ("Control", 17),
                NamedKey::Shift => ("Shift", 16),
                NamedKey::Alt => ("Alt", 18),
                NamedKey::Super | NamedKey::Meta => ("Meta", 91),
                NamedKey::CapsLock => ("CapsLock", 20),
                NamedKey::Space => (" ", 32),
                NamedKey::ArrowLeft => ("ArrowLeft", 37),
                NamedKey::ArrowUp => ("ArrowUp", 38),
                NamedKey::ArrowRight => ("ArrowRight", 39),
                NamedKey::ArrowDown => ("ArrowDown", 40),
                NamedKey::Delete => ("Delete", 46),
                NamedKey::Home => ("Home", 36),
                NamedKey::End => ("End", 35),
                NamedKey::PageUp => ("PageUp", 33),
                NamedKey::PageDown => ("PageDown", 34),
                NamedKey::Insert => ("Insert", 45),
                _ => ("", 0),
            };
            (name.into(), name.into(), code)
        }
        _ => Default::default(),
    }
}

pub(crate) fn physical_key_fields(key: &Key, physical: PhysicalKey) -> (String, String, i32) {
    let (key, _, mut key_code) = key_fields(key);
    let code = match physical {
        PhysicalKey::Code(KeyCode::SuperLeft) => "MetaLeft".into(),
        PhysicalKey::Code(KeyCode::SuperRight) => "MetaRight".into(),
        PhysicalKey::Code(code) => format!("{code:?}"),
        PhysicalKey::Unidentified(_) => String::new(),
    };
    // Legacy keyCode follows the physical letter even for control characters
    // or a non-US logical layout; KeyboardEvent.key retains the logical value.
    if let Some(letter) = code.strip_prefix("Key").filter(|s| s.len() == 1) {
        key_code = i32::from(letter.as_bytes()[0]);
    } else if let Some(digit) = code.strip_prefix("Digit").filter(|s| s.len() == 1) {
        key_code = i32::from(digit.as_bytes()[0]);
    }
    (key, code, key_code)
}

pub(crate) fn native_keyboard_input(event: &KeyEvent, modifiers: ModifiersState) -> UiEvent {
    native_keyboard_input_fields(&event.logical_key, event.physical_key, event.state, event.repeat, modifiers)
}

fn native_keyboard_input_fields(logical: &Key, physical: PhysicalKey, state: ElementState,
    repeat: bool, modifiers: ModifiersState) -> UiEvent {
    let (key, code, key_code) = physical_key_fields(logical, physical);
    UiEvent {
        kind: if state == ElementState::Pressed { "keydown" } else { "keyup" }.into(),
        key, code, key_code,
        repeat,
        ctrl_key: modifiers.control_key(),
        shift_key: modifiers.shift_key(),
        alt_key: modifiers.alt_key(),
        meta_key: modifiers.super_key(),
        ..UiEvent::default()
    }
}

pub(crate) fn update_native_modifiers(physical: PhysicalKey, state: ElementState,
    mut modifiers: ModifiersState, pressed: &mut u8) -> ModifiersState {
    let (bit, mask, modifier) = match physical {
        PhysicalKey::Code(KeyCode::ControlLeft) => (1, 3, ModifiersState::CONTROL),
        PhysicalKey::Code(KeyCode::ControlRight) => (2, 3, ModifiersState::CONTROL),
        PhysicalKey::Code(KeyCode::ShiftLeft) => (4, 12, ModifiersState::SHIFT),
        PhysicalKey::Code(KeyCode::ShiftRight) => (8, 12, ModifiersState::SHIFT),
        PhysicalKey::Code(KeyCode::AltLeft) => (16, 48, ModifiersState::ALT),
        PhysicalKey::Code(KeyCode::AltRight) => (32, 48, ModifiersState::ALT),
        PhysicalKey::Code(KeyCode::SuperLeft) => (64, 192, ModifiersState::SUPER),
        PhysicalKey::Code(KeyCode::SuperRight) => (128, 192, ModifiersState::SUPER),
        _ => return modifiers,
    };
    if state == ElementState::Pressed { *pressed |= bit; } else { *pressed &= !bit; }
    modifiers.set(modifier, *pressed & mask != 0);
    modifiers
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    #[test]
    fn native_key_event_payload_keeps_control_sides_repeat_and_modifiers() {
        for (physical, location, code) in [
            (KeyCode::ControlLeft, winit::keyboard::KeyLocation::Left, "ControlLeft"),
            (KeyCode::ControlRight, winit::keyboard::KeyLocation::Right, "ControlRight"),
        ] {
            for (state, repeat, ctrl) in [(ElementState::Pressed, true, true),
                (ElementState::Released, false, false)] {
                let mut modifiers = ModifiersState::SHIFT | ModifiersState::ALT | ModifiersState::SUPER;
                modifiers.set(ModifiersState::CONTROL, ctrl);
                let input = native_keyboard_input_fields(&Key::Named(NamedKey::Control),
                    physical.into(), state, repeat, modifiers);
                assert_eq!(input.key_code, 17);
                assert_eq!(input.code, code);
                let dom = keyboard_dom_event(input, location);
                assert_eq!(dom.event_type, if state == ElementState::Pressed { "keydown" } else { "keyup" });
                assert_eq!(dom.key(), "Control");
                assert_eq!(dom.code(), code);
                assert_eq!(dom.location(), if location == winit::keyboard::KeyLocation::Left { 1 } else { 2 });
                assert_eq!(dom.repeat(), repeat);
                assert_eq!(dom.char_code, None);
                assert_eq!(dom.ctrl_key, ctrl);
                assert!(dom.shift_key && dom.alt_key && dom.meta_key);
            }
        }
    }

    #[test]
    fn native_control_keeps_physical_side_and_legacy_code() {
        for (physical, code) in [(KeyCode::ControlLeft, "ControlLeft"),
            (KeyCode::ControlRight, "ControlRight")] {
            assert_eq!(physical_key_fields(&Key::Named(NamedKey::Control), physical.into()),
                ("Control".into(), code.into(), 17));
        }
        assert_eq!(physical_key_fields(&Key::Character("q".into()), KeyCode::KeyA.into()),
            ("q".into(), "KeyA".into(), 65));
    }

    #[test]
    fn modifier_events_precede_flags_and_keep_other_side_pressed() {
        let mut pressed = 0;
        let mut flags = ModifiersState::empty();
        for (key, state, expected) in [
            (KeyCode::ControlLeft, ElementState::Pressed, true),
            (KeyCode::ControlRight, ElementState::Pressed, true),
            (KeyCode::ControlLeft, ElementState::Released, true),
            (KeyCode::ControlRight, ElementState::Released, false),
        ] {
            flags = update_native_modifiers(key.into(), state, flags, &mut pressed);
            assert_eq!(flags.control_key(), expected);
        }
    }
}

pub(crate) fn native_keyboard_dom_event(event: &KeyEvent, modifiers: ModifiersState) -> crate::dom::events::DomEvent {
    let input = native_keyboard_input(event, modifiers);
    keyboard_dom_event(input, event.location)
}

fn keyboard_dom_event(input: UiEvent, location: winit::keyboard::KeyLocation) -> crate::dom::events::DomEvent {
    let mut dom = crate::dom::events::DomEvent::new(input.kind, 0);
    dom.key_code = input.key_code as u32;
    let mut characters = input.key.chars();
    let first = characters.next();
    dom.char_code = if characters.next().is_none() { first } else { None };
    dom.key = input.key;
    dom.set_code(input.code);
    dom.set_repeat(input.repeat);
    dom.set_location(match location {
        winit::keyboard::KeyLocation::Standard => 0,
        winit::keyboard::KeyLocation::Left => 1,
        winit::keyboard::KeyLocation::Right => 2,
        winit::keyboard::KeyLocation::Numpad => 3,
    });
    dom.ctrl_key = input.ctrl_key;
    dom.shift_key = input.shift_key;
    dom.alt_key = input.alt_key;
    dom.meta_key = input.meta_key;
    dom
}
