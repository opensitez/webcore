//! Vibe Widgets — standalone tiny-skia GUI widgets.
//!
//! These widgets render form elements using only tiny-skia. They have zero
//! dependency on the HTML/CSS/DOM engine and can be used standalone:
//!
//! ```ignore
//! use vibe_widgets::{Checkbox, TextInput, Widget};
//!
//! let mut checkbox = Checkbox::new("Accept terms");
//! checkbox.paint(&mut pixmap, 10.0, 10.0, 1.0);
//! if checkbox.click(mouse_x, mouse_y) { /* toggled */ }
//! ```
//!
//! Inside the browser engine, these same widgets are used to render HTML form
//! elements (`<input>`, `<select>`, `<textarea>`, etc.).

pub mod button;
pub mod checkbox;
pub mod color_swatch;
pub mod date_field;
pub mod file_button;
pub mod progress;
pub mod radio;
pub mod select;
pub mod slider;
pub mod stepper;
pub mod textfield;
mod time_picker;
pub(crate) use time_picker::{TimeAction, TimePicker};

pub use button::Button;
pub use checkbox::Checkbox;
pub use color_swatch::{ColorSwatch, PALETTE, PALETTE_CELL, PALETTE_COLUMNS, to_simple_colour};
pub use date_field::{
    Calendar, DateField, Kind as DateKind, MonthGrid, days_in_month, first_weekday, parse_date,
    to_date_value,
};
pub use file_button::{CHOOSE, FileButton, NOTHING_CHOSEN};
pub use progress::{Band, Gauge, meter_band};
pub use radio::Radio;
pub use select::Select;
pub use slider::Slider;
pub use stepper::Stepper;
pub use textfield::TextInput;

use tiny_skia::PathBuilder;

/// Colors used by widgets.
#[derive(Clone, Copy, Debug)]
pub struct WidgetColors {
    pub foreground: (u8, u8, u8, u8),
    pub background: (u8, u8, u8, u8),
    pub border: (u8, u8, u8, u8),
    pub accent: (u8, u8, u8, u8),
    pub placeholder: (u8, u8, u8, u8),
    pub focus_ring: (u8, u8, u8, u8),
}

impl Default for WidgetColors {
    fn default() -> Self {
        Self {
            foreground: (51, 51, 51, 255),
            background: (255, 255, 255, 255),
            border: (118, 118, 118, 255),
            accent: (0, 102, 204, 255),
            placeholder: (128, 128, 128, 128),
            focus_ring: (0, 102, 204, 128),
        }
    }
}

/// An `accent-color` composited over white. Chrome 155 paints accents
/// opaque this way whatever the page behind: a `transparent` accent gives a
/// white checkbox and a 50% red one (255,127,127), on a black page too.
pub(crate) fn accent_over_white(color: crate::types::Color) -> crate::types::Color {
    let a = color.a as u32;
    let over = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
    crate::types::Color::rgb(over(color.r), over(color.g), over(color.b))
}

fn relative_luminance(color: crate::types::Color) -> f32 {
    let linear = |channel: u8| {
        let s = channel as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// WCAG contrast ratio between the accent (composited over white) and an
/// opaque colour.
pub(crate) fn accent_contrast_with(color: crate::types::Color, against: crate::types::Color) -> f32 {
    let (a, b) = (relative_luminance(accent_over_white(color)), relative_luminance(against));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The dark ink Chrome 155 uses on a light accent (#3B3B3B).
pub(crate) const LIGHT_ACCENT_INK: (u8, u8, u8, u8) = (59, 59, 59, 255);

/// Whether an accent, composited over white, has less than 3:1 contrast with
/// white (WCAG non-text contrast). Chrome 155 then draws a checkbox's check
/// and a radio's ring and dot in #3B3B3B: grey 150 (2.96:1) is dark-inked,
/// grey 140 (3.36:1) and red (4:1) are not.
pub(crate) fn accent_needs_dark_outline(color: crate::types::Color) -> bool {
    accent_contrast_with(color, crate::types::Color::WHITE) < 3.0
}

/// A checked checkbox's check colour: white, or #3B3B3B on a light accent
/// (Chrome 155; a mid grey such as 140 keeps a white check although black
/// would contrast more).
pub(crate) fn accent_contrast(color: crate::types::Color) -> (u8, u8, u8, u8) {
    if accent_needs_dark_outline(color) { LIGHT_ACCENT_INK } else { (255, 255, 255, 255) }
}

/// Whether a range input's unfilled track turns dark: Chrome 155 does so
/// when the accent has under 3:1 contrast with the light track (#EFEFEF),
/// e.g. grey 140 (2.9:1) but not grey 130 (3.3:1) or red (3.5:1).
pub(crate) fn accent_needs_dark_track(color: crate::types::Color) -> bool {
    accent_contrast_with(color, crate::types::Color::rgb(239, 239, 239)) < 3.0
}

/// Shared helper: draw a rounded rectangle path.
pub fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Shared helper: draw a circle path using 4 quadratic bezier arcs.
pub fn circle_path(cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    let k = r * 0.5522848; // magic number for circular arc approximation
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r);
    pb.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
    pb.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
    pb.cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy);
    pb.cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r);
    pb.close();
    pb.finish()
}

// Binary damage must preserve canonical AA, including pixels beyond a centered stroke.
fn paint_binary_widget_mask(
    pixels: &mut tiny_skia::Pixmap, x: f32, y: f32, size: f32, scale: f32,
    mask: &tiny_skia::Mask, paint: impl FnOnce(&mut tiny_skia::Pixmap),
) -> bool {
    if ![x, y, size, scale].iter().all(|value| value.is_finite())
        || size < 0.0 || scale <= 0.0
        || (mask.width(), mask.height()) != (pixels.width(), pixels.height()) {
        return false;
    }
    let padding = 2.0 * scale + 1.0;
    let left = (x * scale - padding).floor().clamp(0.0, pixels.width() as f32) as i32;
    let top = (y * scale - padding).floor().clamp(0.0, pixels.height() as f32) as i32;
    let right = ((x + size) * scale + padding).ceil().clamp(0.0, pixels.width() as f32) as i32;
    let bottom = ((y + size) * scale + padding).ceil().clamp(0.0, pixels.height() as f32) as i32;
    let Some(region) = tiny_skia::IntRect::from_ltrb(left, top, right, bottom) else {
        return true;
    };
    let stride = pixels.width() as usize;
    let (left, right, top, bottom) = (left as usize, right as usize, top as usize, bottom as usize);
    let mut admitted = false;
    let mut excluded = false;
    for row in top..bottom {
        for value in &mask.data()[row * stride + left..row * stride + right] {
            match *value {
                0 => excluded = true,
                255 => admitted = true,
                _ => return false,
            }
        }
    }
    if !admitted { return true; }
    if !excluded { paint(pixels); return true; }
    let Some(before) = pixels.clone_rect(region) else { return false; };
    paint(pixels);
    for row in top..bottom {
        let coverage = &mask.data()[row * stride + left..row * stride + right];
        let mut column = 0;
        while column < coverage.len() {
            if coverage[column] != 0 { column += 1; continue; }
            let start = column;
            while column < coverage.len() && coverage[column] == 0 { column += 1; }
            let target = (row * stride + left + start) * 4;
            let source = ((row - top) * region.width() as usize + start) * 4;
            let bytes = (column - start) * 4;
            pixels.data_mut()[target..target + bytes].copy_from_slice(&before.data()[source..source + bytes]);
        }
    }
    true
}

#[cfg(test)]
mod native_mask_tests {
    use super::*;
    use tiny_skia::{Mask, Pixmap};

    fn backdrop(scale: u32) -> Pixmap {
        let mut pixels = Pixmap::new(64 * scale, 56 * scale).unwrap();
        for (i, pixel) in pixels.data_mut().chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[31 + (i % 67) as u8, 119, 173, 255]);
        }
        pixels
    }

    fn colors() -> WidgetColors {
        WidgetColors {
            background: (237, 219, 41, 255), border: (37, 53, 71, 255),
            foreground: (191, 29, 83, 255), focus_ring: (13, 157, 101, 255),
            ..WidgetColors::default()
        }
    }

    fn paint(pixels: &mut Pixmap, radio: bool, checked: bool, focused: bool,
        origin: (f32, f32), scale: f32, mask: Option<&Mask>, standalone: bool) {
        paint_configured(pixels, radio, checked, focused, origin, scale, mask,
            standalone, 24.0, colors());
    }

    fn paint_configured(pixels: &mut Pixmap, radio: bool, checked: bool, focused: bool,
        origin: (f32, f32), scale: f32, mask: Option<&Mask>, standalone: bool,
        size: f32, colors: WidgetColors) {
        if radio {
            let mut widget = Radio::new("");
            widget.selected = checked;
            widget.focused = focused;
            widget.size = size;
            widget.colors = colors;
            if standalone { widget.paint(pixels, origin.0, origin.1, scale); }
            else { widget.paint_with_mask(pixels, origin.0, origin.1, scale, mask); }
        } else {
            let mut widget = Checkbox::new("");
            widget.checked = checked;
            widget.focused = focused;
            widget.size = size;
            widget.colors = colors;
            if standalone { widget.paint(pixels, origin.0, origin.1, scale); }
            else { widget.paint_with_mask(pixels, origin.0, origin.1, scale, mask); }
        }
    }

    #[test]
    fn native_widget_binary_mask_preserves_exact_ink_and_outside_pixels() {
        for scale in [1, 2] {
            for origin in [(12.0, 10.0), (12.25, 10.75)] {
                for radio in [false, true] {
                    for checked in [false, true] {
                        for focused in [false, true] {
                            let before = backdrop(scale);
                            let mut full = before.clone();
                            paint(&mut full, radio, checked, focused, origin, scale as f32, None, true);
                            for pattern in 0..5 {
                                let mut mask = Mask::new(before.width(), before.height()).unwrap();
                                for (i, value) in mask.data_mut().iter_mut().enumerate() {
                                    let x = i as u32 % before.width();
                                    let y = i as u32 / before.width();
                                    let inside = match pattern {
                                        0 => false,
                                        1 => true,
                                        2 => x < 24 * scale,
                                        3 => y < 22 * scale,
                                        _ => ((x / (3 * scale)) + (y / (3 * scale))) % 2 == 0,
                                    };
                                    *value = if inside { 255 } else { 0 };
                                }
                                let mut expected = before.clone();
                                let mut admitted_ink = 0;
                                let mut excluded_ink = 0;
                                for (i, pixel) in expected.data_mut().chunks_exact_mut(4).enumerate() {
                                    let painted = &full.data()[i * 4..i * 4 + 4];
                                    let changed = painted != &before.data()[i * 4..i * 4 + 4];
                                    if mask.data()[i] == 255 {
                                        pixel.copy_from_slice(painted);
                                        admitted_ink += usize::from(changed);
                                    } else { excluded_ink += usize::from(changed); }
                                }
                                if pattern >= 2 {
                                    assert!(admitted_ink > 0 && excluded_ink > 0);
                                }
                                let mut actual = before.clone();
                                paint(&mut actual, radio, checked, focused, origin, scale as f32, Some(&mask), false);
                                assert!(actual.data() == expected.data(),
                                    "DPR={scale} origin={origin:?} radio={radio} checked={checked} focused={focused} mask={pattern}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn native_widget_binary_mask_tiny_clipped_and_translucent_exact_parity() {
        let mut visible_cases = 0usize;
        let mut in_viewport_visible_cases = 0usize;
        for scale in [1, 2] {
            for size in [0.25, 1.0, 2.0, 4.0, 24.0] {
                for origin in [(12.25, 10.75), (-0.25, -0.75),
                    (64.0 - size / 2.0, 56.0 - size / 2.0)] {
                    for translucent in [false, true] {
                        let mut before = backdrop(scale);
                        let mut palette = colors();
                        if translucent {
                            // Keep raw backdrop channels premultiplied and valid.
                            for pixel in before.data_mut().chunks_exact_mut(4) { pixel[3] = 191; }
                            palette.background.3 = 97;
                            palette.border.3 = 151;
                            palette.foreground.3 = 193;
                            palette.focus_ring.3 = 113;
                        }
                        for radio in [false, true] {
                            for checked in [false, true] {
                                for focused in [false, true] {
                                    let mut full = before.clone();
                                    paint_configured(&mut full, radio, checked, focused, origin,
                                        scale as f32, None, true, size, palette);
                                    let has_ink = full.data() != before.data();
                                    visible_cases += usize::from(has_ink);
                                    let in_viewport = origin == (12.25, 10.75);
                                    in_viewport_visible_cases += usize::from(in_viewport && has_ink);
                                    if in_viewport && size == 24.0 {
                                        assert!(has_ink,
                                            "ordinary fixture must have visible ink: DPR={scale} size={size} origin={origin:?} translucent={translucent} radio={radio} checked={checked} focused={focused}");
                                    }
                                    let mut none = before.clone();
                                    paint_configured(&mut none, radio, checked, focused, origin,
                                        scale as f32, None, false, size, palette);
                                    assert!(none.data() == full.data(), "None must preserve standalone paint");
                                    for pattern in 0..4 {
                                        let mut mask = Mask::new(before.width(), before.height()).unwrap();
                                        for (i, value) in mask.data_mut().iter_mut().enumerate() {
                                            let x = i as u32 % before.width();
                                            let y = i as u32 / before.width();
                                            let inside = match pattern {
                                                0 => false,
                                                1 => true,
                                                2 => x % 2 == 0,
                                                _ => y % 2 == 0,
                                            };
                                            *value = if inside { 255 } else { 0 };
                                        }
                                        let mut expected = before.clone();
                                        for (i, pixel) in expected.data_mut().chunks_exact_mut(4).enumerate() {
                                            if mask.data()[i] == 255 {
                                                pixel.copy_from_slice(&full.data()[i * 4..i * 4 + 4]);
                                            }
                                        }
                                        let mut actual = before.clone();
                                        paint_configured(&mut actual, radio, checked, focused, origin,
                                            scale as f32, Some(&mask), false, size, palette);
                                        assert!(actual.data() == expected.data(),
                                            "DPR={scale} size={size} origin={origin:?} translucent={translucent} radio={radio} checked={checked} focused={focused} mask={pattern}");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(visible_cases > 0, "matrix must exercise visible widget ink");
        assert!(in_viewport_visible_cases > 0, "in-viewport cases must exercise visible widget ink");
    }

    #[test]
    fn native_widget_fractional_mask_rejection_is_nonmutating() {
        for scale in [1, 2] {
            for coverage in [1, 64, 128, 254] {
                let mut actual = backdrop(scale);
                let before = actual.clone();
                let mut mask = Mask::new(actual.width(), actual.height()).unwrap();
                mask.data_mut().fill(255);
                let x = 24 * scale;
                let y = 22 * scale;
                mask.data_mut()[(y * actual.width() + x) as usize] = coverage;
                let invoked = std::cell::Cell::new(false);
                let handled = paint_binary_widget_mask(&mut actual, 12.25, 10.75, 24.0,
                    scale as f32, &mask, |pixels| {
                        invoked.set(true);
                        pixels.fill(tiny_skia::Color::TRANSPARENT);
                    });
                assert!(!handled);
                assert!(!invoked.get());
                assert!(actual.data() == before.data());
            }
        }
    }

    #[test]
    fn native_widget_none_mask_matches_standalone_exactly() {
        for scale in [1, 2] {
            for origin in [(12.0, 10.0), (12.25, 10.75)] {
                for radio in [false, true] {
                    for checked in [false, true] {
                        for focused in [false, true] {
                            let mut standalone = backdrop(scale);
                            let mut masked = standalone.clone();
                            paint(&mut standalone, radio, checked, focused, origin, scale as f32, None, true);
                            paint(&mut masked, radio, checked, focused, origin, scale as f32, None, false);
                            assert!(standalone.data() == masked.data());
                        }
                    }
                }
            }
        }
    }
}
