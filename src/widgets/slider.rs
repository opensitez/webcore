//! Range slider widget — standalone tiny-skia rendered slider.

use super::{WidgetColors, circle_path, rounded_rect_path};
use tiny_skia::*;

pub struct Slider {
    pub value: f32, // 0.0..1.0
    pub min: f32,
    pub max: f32,
    pub disabled: bool,
    pub focused: bool,
    pub dragging: bool,
    pub colors: WidgetColors,
    pub width: f32,
    pub height: f32,
    pub track_height: f32,
    pub thumb_radius: f32,
    /// Runs top-to-bottom instead of left-to-right — a VERTICAL writing mode.
    ///
    /// **This is the whole of what makes a range input vertical**, and it is
    /// CSS that says so (`writing-mode: vertical-rl`/`vertical-lr`), not a
    /// second element and not the non-standard `orient` attribute. A control is
    /// laid out along its inline axis; a vertical writing mode turns that axis.
    ///
    /// The value increases DOWNWARD, following that inline axis — the same
    /// direction the text would run — so the minimum is at the top.
    pub vertical: bool,
    /// The minimum is at the inline-axis end (`direction: rtl`).
    pub reversed: bool,
    /// The unfilled track's colour.
    pub track_color: (u8, u8, u8, u8),
    /// The unfilled track's 1px border.
    pub track_border: (u8, u8, u8, u8),
    /// The filled track's border; `None` mixes the accent 50% with #767676.
    pub fill_border: Option<(u8, u8, u8, u8)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_direction_keeps_pointer_and_paint_coordinates_inverse() {
        for vertical in [false, true] {
            for reversed in [false, true] {
                let mut slider = Slider::new(-20.0, 80.0, 30.0);
                slider.vertical = vertical;
                slider.reversed = reversed;
                slider.width = if vertical { 24.0 } else { 160.0 };
                slider.height = if vertical { 160.0 } else { 24.0 };
                let extent = if vertical { slider.height } else { slider.width };
                for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let visual = if reversed { 1.0 - fraction } else { fraction };
                    let along = slider.thumb_radius + visual * (extent - 2.0 * slider.thumb_radius);
                    let point = if vertical { (12.0, along) } else { (along, 12.0) };
                    slider.mouse_down(point.0, point.1);
                    assert!((slider.value - fraction).abs() < f32::EPSILON,
                        "vertical={vertical} reversed={reversed} fraction={fraction}");
                    assert!((slider.actual_value() - (-20.0 + fraction * 100.0)).abs() < 0.001);
                    slider.mouse_up();
                }
                slider.disabled = true;
                let before = slider.value;
                assert!(!slider.mouse_down(0.0, 0.0));
                assert_eq!(slider.value, before);
            }
        }
    }

    #[test]
    fn reversed_slider_paints_thumb_and_filled_track_from_the_same_end() {
        for vertical in [false, true] {
            for scale in [1.0, 2.0] {
                let mut slider = Slider::new(0.0, 100.0, 25.0);
                slider.vertical = vertical;
                slider.reversed = true;
                slider.width = if vertical { 24.0 } else { 160.0 };
                slider.height = if vertical { 160.0 } else { 24.0 };
                slider.colors.accent = (200, 0, 0, 255);
                slider.colors.background = (0, 0, 200, 255);
                let mut pixels = Pixmap::new(400, 400).unwrap();
                slider.paint(&mut pixels, 16.0, 16.0, scale);
                let sample = |along: f32| {
                    let (x, y) = if vertical { (28.0, 16.0 + along) } else { (16.0 + along, 28.0) };
                    pixels.pixel((x * scale) as u32, (y * scale) as u32).unwrap()
                };
                assert_eq!(sample(116.0).blue(), 200, "thumb, vertical={vertical} scale={scale}");
                assert_eq!(sample(144.0).red(), 200, "fill, vertical={vertical} scale={scale}");
                assert_eq!(sample(40.0).red(), 239);
                assert_eq!(sample(40.0).green(), 239, "unfilled, vertical={vertical} scale={scale}");
            }
        }
    }
}

impl Slider {
    pub fn new(min: f32, max: f32, value: f32) -> Self {
        let pct = if max > min {
            (value - min) / (max - min)
        } else {
            0.0
        };
        Self {
            value: pct.clamp(0.0, 1.0),
            min,
            max,
            disabled: false,
            focused: false,
            dragging: false,
            colors: WidgetColors::default(),
            width: 200.0,
            height: 20.0,
            track_height: 8.0,
            thumb_radius: 8.0,
            vertical: false,
            reversed: false,
            track_color: (239, 239, 239, 255),
            track_border: (178, 178, 178, 255),
            fill_border: None,
        }
    }

    /// Get the actual value (mapped from 0..1 to min..max).
    pub fn actual_value(&self) -> f32 {
        self.min + self.value * (self.max - self.min)
    }

    pub fn paint(&self, pixmap: &mut Pixmap, x: f32, y: f32, scale: f32) {
        let ts = Transform::from_scale(scale, scale);
        let mut paint = Paint::default();
        paint.anti_alias = true;

        // The track runs along the INLINE axis and is centred on the other one;
        // the thumb travels the track's length, inset by its own radius at each
        // end so it stops flush rather than half off the control. Both axes are
        // the same geometry with the roles of width and height exchanged.
        // Chrome 155: an 8px track with a 1px border and round ends, inset
        // 1px at each end, under a 16px accent thumb.
        let (track_x, track_y, track_w, track_h) = if self.vertical {
            (
                x + (self.width - self.track_height) / 2.0,
                y + 1.0,
                self.track_height,
                (self.height - 2.0).max(0.0),
            )
        } else {
            (
                x + 1.0,
                y + (self.height - self.track_height) / 2.0,
                (self.width - 2.0).max(0.0),
                self.track_height,
            )
        };
        let radius = self.track_height / 2.0;
        let mut stroke = Stroke::default();
        stroke.width = 1.0;
        let travel = if self.vertical {
            self.height
        } else {
            self.width
        } - self.thumb_radius * 2.0;
        let visual_value = if self.reversed { 1.0 - self.value } else { self.value };
        let along = self.thumb_radius + visual_value * travel.max(0.0);
        let (thumb_x, thumb_y) = if self.vertical {
            (x + self.width / 2.0, y + along)
        } else {
            (x + along, y + self.height / 2.0)
        };

        // Track background
        let (r, g, b, a) = self.track_color;
        paint.set_color_rgba8(r, g, b, a);
        if let Some(path) = rounded_rect_path(track_x, track_y, track_w, track_h, radius) {
            pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
        }
        let (r, g, b, a) = self.track_border;
        paint.set_color_rgba8(r, g, b, a);
        if let Some(path) = rounded_rect_path(track_x + 0.5, track_y + 0.5, track_w - 1.0, track_h - 1.0, radius - 0.5) {
            pixmap.stroke_path(&path, &paint, &stroke, ts, None);
        }

        // Filled portion — from the track's start up to the thumb.
        let (r, g, b, a) = self.colors.accent;
        paint.set_color_rgba8(r, g, b, a);
        let position = if self.vertical {
            thumb_y - y
        } else {
            thumb_x - x
        };
        let extent = if self.vertical { self.height } else { self.width };
        let filled = (if self.reversed { extent - position } else { position }) - 1.0;
        if filled > 0.0 {
            let (fw, fh) = if self.vertical {
                (track_w, filled)
            } else {
                (filled, track_h)
            };
            let fill_x = if self.reversed && !self.vertical { thumb_x } else { track_x };
            let fill_y = if self.reversed && self.vertical { thumb_y } else { track_y };
            if let Some(path) = rounded_rect_path(fill_x, fill_y, fw, fh, radius) {
                pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
            }
            let mix = |c: u8| ((c as u16 + 118) / 2) as u8;
            let (r, g, b, a) = self.fill_border.unwrap_or((mix(r), mix(g), mix(b), a));
            paint.set_color_rgba8(r, g, b, a);
            if let Some(path) = rounded_rect_path(fill_x + 0.5, fill_y + 0.5, fw - 1.0, fh - 1.0, radius - 0.5) {
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }
        }

        // Thumb
        let (r, g, b, a) = self.colors.background;
        paint.set_color_rgba8(r, g, b, a);
        if let Some(path) = circle_path(thumb_x, thumb_y, self.thumb_radius) {
            pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
        }
        if self.focused {
            let (r, g, b, a) = self.colors.focus_ring;
            paint.set_color_rgba8(r, g, b, a);
            if let Some(path) = circle_path(thumb_x, thumb_y, self.thumb_radius) {
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }
        }
    }

    pub fn measure(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// Handle mouse down — start dragging if on thumb.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> bool {
        if self.disabled {
            return false;
        }
        self.dragging = true;
        self.set_from_pointer(x, y);
        true
    }

    /// Handle mouse move during drag.
    pub fn mouse_move(&mut self, x: f32, y: f32) {
        if self.dragging {
            self.set_from_pointer(x, y);
        }
    }

    /// Handle mouse up — stop dragging.
    pub fn mouse_up(&mut self) {
        self.dragging = false;
    }

    /// Where along the track the pointer landed. Reads the axis the control
    /// actually runs on — a vertical slider that measured `x` would answer with
    /// whatever the pointer's horizontal position happened to be.
    fn set_from_pointer(&mut self, x: f32, y: f32) {
        let (along, extent) = if self.vertical {
            (y, self.height)
        } else {
            (x, self.width)
        };
        let usable = extent - self.thumb_radius * 2.0;
        if usable <= 0.0 {
            return;
        }
        let visual_value = ((along - self.thumb_radius) / usable).clamp(0.0, 1.0);
        self.value = if self.reversed { 1.0 - visual_value } else { visual_value };
    }
}
