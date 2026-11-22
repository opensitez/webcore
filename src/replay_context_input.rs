use crate::{dom::HtmlEventType, types::Document};

use super::{flush_style, frames::{PointerChild, Window}};

fn input_viewport_point(
    document: &Document, previous: (f32, f32), mut x: f32, mut y: f32, origin: Option<u32>, relative: bool,
) -> Result<(f32, f32), &'static str> {
    let (width, height) = document.viewport();
    if let Some(origin) = origin {
        let rect = document
            .get_client_rects(origin)
            .into_iter()
            .next()
            .ok_or("The pointer origin has no client rectangle")?;
        let left = rect.x.max(0.0);
        let top = rect.y.max(0.0);
        let right = (rect.x + rect.w).min(width);
        let bottom = (rect.y + rect.h).min(height);
        if left > right || top > bottom {
            return Err("The pointer origin is outside the viewport");
        }
        x += ((left + right) / 2.0).floor();
        y += ((top + bottom) / 2.0).floor();
    } else if relative {
        x += previous.0;
        y += previous.1;
    }
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x > width || y > height {
        return Err("Move target out of bounds");
    }
    Ok((x, y))
}

#[derive(Default)]
pub(super) struct TouchInput {
    position: (f32, f32),
}

impl TouchInput {
    pub(super) fn move_to(
        &mut self, document: &mut Document, x: f32, y: f32, origin: Option<u32>, relative: bool,
    ) -> Result<(), &'static str> {
        use crate::types::input_touch::{TouchInputPhase, TouchSource};
        self.position = input_viewport_point(document, self.position, x, y, origin, relative)?;
        document.dispatch_touch_input(TouchSource::Replay, TouchInputPhase::Move, self.position, 0.0);
        Ok(())
    }

    pub(super) fn button(&self, document: &mut Document, pressed: bool) {
        use crate::types::input_touch::{TouchInputPhase, TouchSource};
        let phase = if pressed { TouchInputPhase::Start } else { TouchInputPhase::End };
        document.dispatch_touch_input(TouchSource::Replay, phase, self.position, 0.0);
    }
}

#[derive(Default)]
pub(super) struct Pointer {
    position: (f32, f32),
    hovered_child: Option<PointerChild>,
    motion_after_capture: Option<(f32, f32)>,
}

impl Pointer {
    pub(super) fn move_to(
        &mut self,
        window: &Window,
        document: &mut Document,
        x: f32,
        y: f32,
        origin: Option<u32>,
        relative: bool,
    ) -> Result<(), &'static str> {
        self.position = input_viewport_point(document, self.position, x, y, origin, relative)?;
        if let Some((child, local)) = window.pointer_child_at(document, self.position)
            && let Some(frame) = window.pointer_frame(document, child)
            && let Ok(mut frame) = frame.try_borrow_mut()
        {
            self.update_hovered_child(window, document, Some(child));
            let crate::script_replay::FrameDoc { doc, renderer, .. } = &mut *frame;
            flush_style(doc, Some(renderer));
            Self::move_in_document(doc, local);
        } else {
            self.update_hovered_child(window, document, None);
            if document.prepare_replay_capture_motion(self.position) {
                self.motion_after_capture = Some(self.position);
            } else {
                Self::move_in_document(document, self.position);
            }
        }
        Ok(())
    }

    pub(super) fn motion_waits_for_capture_events(&self) -> bool {
        self.motion_after_capture.is_some()
    }

    pub(super) fn resume_motion_after_capture(&mut self, document: &mut Document) {
        if let Some(point) = self.motion_after_capture {
            if !document.resume_replay_capture_motion(point) {
                self.motion_after_capture = None;
            }
        }
    }

    fn update_hovered_child(&mut self, window: &Window, document: &mut Document, next: Option<PointerChild>) {
        if self.hovered_child == next { return; }
        if let Some(previous) = self.hovered_child {
            if let Some(frame) = window.pointer_frame(document, previous)
                && let Ok(mut frame) = frame.try_borrow_mut()
            {
                frame.doc.leave_pointer();
            }
        } else {
            document.leave_pointer();
        }
        self.hovered_child = next;
    }

    fn move_in_document(document: &mut Document, (x, y): (f32, f32)) {
        let (width, height) = document.viewport();
        let (x, y) = (x.min(width), y.min(height));
        if !document.process_scrollbar_event(HtmlEventType::MouseMove, x, y, width, height) {
            document.process_pointer_motion((x + document.scroll_x, y + document.scroll_y));
        }
    }

    pub(super) fn button(&self, window: &Window, document: &mut Document, pressed: bool, button: u8) {
        if let Some((child, local)) = window.pointer_child_at(document, self.position)
            && let Some(frame) = window.pointer_frame(document, child)
            && let Ok(mut frame) = frame.try_borrow_mut()
        {
            let crate::script_replay::FrameDoc { doc, renderer, .. } = &mut *frame;
            flush_style(doc, Some(renderer));
            let (width, height) = doc.viewport();
            Self::button_in_document(doc, (local.0.min(width), local.1.min(height)), pressed, button);
        } else {
            Self::button_in_document(document, self.position, pressed, button);
        }
    }

    fn button_in_document(document: &mut Document, (x, y): (f32, f32), pressed: bool, button: u8) {
        let (width, height) = document.viewport();
        let (mouse, pointer) = if pressed {
            (HtmlEventType::MouseDown, HtmlEventType::PointerDown)
        } else {
            (HtmlEventType::MouseUp, HtmlEventType::PointerUp)
        };
        if button == 0 && document.process_scrollbar_event(mouse, x, y, width, height) {
            return;
        }
        let position = (x + document.scroll_x, y + document.scroll_y);
        let popup = document.open_select != 0 || document.open_picker != 0;
        if !pressed && !popup && document.begin_captured_pointer_up(
            position, button, false, false, false, false,
        ).is_some() {
            return;
        }
        document.process_mouse_event(mouse, position, button);
        if !popup {
            document.process_mouse_event(pointer, position, button);
        }
    }
}


#[derive(Default)]
pub(super) struct Keyboard {
    pending: std::collections::VecDeque<(char, bool)>,
    pressed: std::collections::BTreeSet<char>,
}

impl Keyboard {
    pub(super) fn accepts_text(value: &str) -> bool {
        value.chars().all(|key| key == '\u{e000}' || normalized_key(key).is_some())
    }

    pub(super) fn queue(&mut self, value: &str, pressed: bool) -> Result<(), &'static str> {
        let mut characters = value.chars();
        let key = characters.next().filter(|_| characters.next().is_none())
            .ok_or("Expected one Unicode key value")?;
        if normalized_key(key).is_none() { return Err("Unsupported WebDriver key"); }
        self.pending.push_back((key, pressed));
        Ok(())
    }

    pub(super) fn next_event(&mut self) -> Option<crate::dom::events::DomEvent> {
        while let Some((key, pressed)) = self.pending.pop_front() {
            if !pressed && !self.pressed.remove(&key) { continue; }
            let (legacy, physical, character) = normalized_key(key)?;
            let repeat = pressed && !self.pressed.insert(key);
            let mut event = crate::dom::events::DomEvent::new(if pressed { "keydown" } else { "keyup" }, 0);
            event.key_code = legacy;
            event.char_code = character;
            event.key = character.map_or_else(|| crate::dom::events::key_name_for_code(legacy).to_owned(),
                |character| character.to_string());
            event.set_code(physical);
            event.set_repeat(repeat);
            event.shift_key = self.pressed.contains(&'\u{e008}');
            event.ctrl_key = self.pressed.contains(&'\u{e009}');
            event.alt_key = self.pressed.contains(&'\u{e00a}');
            event.meta_key = self.pressed.contains(&'\u{e03d}');
            return Some(event);
        }
        None
    }
}

fn normalized_key(key: char) -> Option<(u32, String, Option<char>)> {
    let (legacy, physical) = match key {
        '\u{0008}' | '\u{e003}' => (8, "Backspace"),
        '\t' | '\u{e004}' => (9, "Tab"),
        '\n' | '\r' | '\u{e006}' | '\u{e007}' => (13, "Enter"),
        '\u{e008}' => (16, "ShiftLeft"),
        '\u{e009}' => (17, "ControlLeft"),
        '\u{e00a}' => (18, "AltLeft"),
        '\u{e00b}' => (19, "Pause"),
        '\u{001b}' | '\u{e00c}' => (27, "Escape"),
        ' ' | '\u{e00d}' => return Some((32, "Space".into(), Some(' '))),
        '\u{e00e}' => (33, "PageUp"),
        '\u{e00f}' => (34, "PageDown"),
        '\u{e010}' => (35, "End"),
        '\u{e011}' => (36, "Home"),
        '\u{e012}' => (37, "ArrowLeft"),
        '\u{e013}' => (38, "ArrowUp"),
        '\u{e014}' => (39, "ArrowRight"),
        '\u{e015}' => (40, "ArrowDown"),
        '\u{e016}' => (45, "Insert"),
        '\u{e017}' => (46, "Delete"),
        '\u{e03d}' => (91, "MetaLeft"),
        '\u{e031}'..='\u{e03c}' => {
            let code = key as u32 - '\u{e031}' as u32;
            return Some((112 + code, format!("F{}", code + 1), None));
        }
        '\u{e000}'..='\u{e05d}' => return None,
        _ if key.is_ascii_alphabetic() => {
            let upper = key.to_ascii_uppercase();
            return Some((upper as u32, format!("Key{upper}"), Some(key)));
        }
        _ if key.is_ascii_digit() => return Some((key as u32, format!("Digit{key}"), Some(key))),
        _ if !key.is_control() => return Some((0, String::new(), Some(key))),
        _ => return None,
    };
    Some((legacy, physical.into(), None))
}
