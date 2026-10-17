//! `<progress>` and `<meter>` — HTML §4.10.13 and §4.10.14.
//!
//! Both draw a track with a filled portion, and both are elements CSS alone
//! cannot render: the fill is a FRACTION of two attributes, and no declaration
//! expresses "six tenths of this box". Without a painter they fell through to
//! the generic text arm and rendered their VALUE as a string — a gauge reading
//! `0.6` where a bar belongs.
//!
//! `<meter>` is not a second progress bar. Progress is "how much of a task is
//! done", so it has one colour; a meter is "where in a range this measurement
//! sits", so it is coloured by which range the value falls into — green in the
//! optimum band, yellow in the suboptimal one, red when it is out of bounds.
//! That colouring is the whole difference between the two elements, and
//! spelling them as one control would lose it.

use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, SpreadMode, Stroke, Transform};

use super::{WidgetColors, rounded_rect_path};

/// Which band a `<meter>`'s value falls into, which is what colours it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// `<progress>`, and a meter in its optimum range.
    Optimum,
    /// Between `low`/`high` and the optimum end.
    Suboptimal,
    /// Below `low` or above `high` when that is the wrong side of `optimum`.
    Bad,
}

/// A track with a filled portion — `<progress>` and `<meter>`.
pub struct Gauge {
    /// `value / max`, already resolved. Clamped when drawn, not when set: a
    /// fraction is a question about the RANGE, and attributes arrive in
    /// whatever order the markup wrote them.
    pub fraction: f32,
    /// `<progress>` with no `value` is INDETERMINATE — the task is running and
    /// its extent is unknown, which HTML distinguishes from `value="0"`. A
    /// browser animates a sliver; a still frame draws a track and a marker so
    /// it cannot be mistaken for "nothing done".
    pub indeterminate: bool,
    pub animation_sample: Option<crate::types::native_progress::ProgressAnimationSample>,
    pub band: Band,
    pub width: f32,
    pub height: f32,
    pub colors: WidgetColors,
    pub rtl: bool,
    pub vertical: bool,
}

impl Gauge {
    pub(crate) const BORDER_WIDTH: f32 = 1.0;

    pub fn new(fraction: f32) -> Self {
        Self {
            fraction,
            indeterminate: false,
            animation_sample: None,
            band: Band::Optimum,
            width: 160.0,
            height: 16.0,
            rtl: false,
            vertical: false,
            colors: WidgetColors {
                background: (240, 240, 240, 255),
                border: (171, 171, 171, 255),
                accent: (25, 118, 210, 255),
                ..WidgetColors::default()
            },
        }
    }

    /// The fill colour for the band. `<progress>` is always `Optimum` and so
    /// always takes the accent.
    fn fill_rgba(&self) -> (u8, u8, u8, u8) {
        match self.band {
            Band::Optimum => self.colors.accent,
            Band::Suboptimal => (230, 180, 20, 255),
            Band::Bad => (200, 60, 50, 255),
        }
    }

    pub fn paint(&self, pixmap: &mut Pixmap, x: f32, y: f32, scale: f32) {
        self.paint_with_clip(pixmap, x, y, scale, None);
    }

    pub fn paint_with_clip(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        scale: f32,
        clip: Option<&tiny_skia::Mask>,
    ) {
        self.paint_with_transform(pixmap, x, y, Transform::from_scale(scale, scale), clip);
    }

    /// Paint local geometry at `(x, y)` through a local-to-device transform.
    /// Include DPR in `transform`; the optional clip is already in device pixels.
    /// Paths, gradient coordinates, and the local border width transform together.
    pub fn paint_with_transform(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        transform: Transform,
        clip: Option<&tiny_skia::Mask>,
    ) {
        if self.width <= 0.0 || self.height <= 0.0 {
            return;
        }
        let ts = transform;
        let mut paint = Paint::default();
        paint.anti_alias = true;
        // A pill, as browsers draw both elements: the radius is half the bar
        // rather than a fixed 4px, so a tall bar does not come out a rectangle
        // with nicked corners.
        let radius = (self.height / 2.0).min(self.width / 2.0);

        let (r, g, b, a) = self.colors.background;
        paint.set_color_rgba8(r, g, b, a);
        if let Some(path) = rounded_rect_path(x, y, self.width, self.height, radius) {
            pixmap.fill_path(&path, &paint, FillRule::Winding, ts, clip);
        }

        let (fr, fg, fb, fa) = self.fill_rgba();
        let fill = Color::from_rgba8(fr, fg, fb, fa);
        let empty = Color::TRANSPARENT;
        let fraction = self.fraction.clamp(0.0, 1.0);
        // Hard color stops restrict the fill inside the same rounded path as
        // the track, without allocating a separate raster clip mask.
        let stops = if self.indeterminate {
            let length = 1.0 / 3.0;
            let start = self.animation_sample.map_or(length, |sample| sample.marker_start(length));
            let end = start + length;
            vec![GradientStop::new(0.0, empty), GradientStop::new(start, empty),
                GradientStop::new(start, fill), GradientStop::new(end, fill),
                GradientStop::new(end, empty), GradientStop::new(1.0, empty)]
        } else {
            vec![GradientStop::new(0.0, fill), GradientStop::new(fraction, fill),
                GradientStop::new(fraction, empty), GradientStop::new(1.0, empty)]
        };
        let (mut start, mut end) = if self.vertical {
            (Point::from_xy(x, y), Point::from_xy(x, y + self.height))
        } else {
            (Point::from_xy(x, y), Point::from_xy(x + self.width, y))
        };
        if self.rtl { std::mem::swap(&mut start, &mut end); }
        if let Some(shader) = LinearGradient::new(start, end, stops, SpreadMode::Pad, Transform::identity())
            && let Some(path) = rounded_rect_path(x, y, self.width, self.height, radius)
        {
            paint.shader = shader;
            pixmap.fill_path(&path, &paint, FillRule::Winding, ts, clip);
        }

        let (br, bg, bb, ba) = self.colors.border;
        paint.set_color_rgba8(br, bg, bb, ba);
        let mut stroke = Stroke::default();
        stroke.width = Self::BORDER_WIDTH;
        if let Some(path) = rounded_rect_path(x, y, self.width, self.height, radius) {
            pixmap.stroke_path(&path, &paint, &stroke, ts, clip);
        }
    }
}

/// Which band a `<meter>`'s value sits in — HTML §4.10.14's own rules.
///
/// `low`/`high` split the range into three, and `optimum` says which of them is
/// the GOOD one. That last part is why a meter cannot be coloured by magnitude:
/// for disk space used, low is good; for battery charge, high is.
pub fn meter_band(value: f32, min: f32, max: f32, low: f32, high: f32, optimum: f32) -> Band {
    meter_band_f64(
        value.into(),
        min.into(),
        max.into(),
        low.into(),
        high.into(),
        optimum.into(),
    )
}

pub(crate) fn meter_band_f64(
    value: f64,
    min: f64,
    max: f64,
    low: f64,
    high: f64,
    optimum: f64,
) -> Band {
    let _ = (min, max);
    if optimum < low {
        if value <= low {
            Band::Optimum
        } else if value <= high {
            Band::Suboptimal
        } else {
            Band::Bad
        }
    } else if optimum > high {
        if value >= high {
            Band::Optimum
        } else if value >= low {
            Band::Suboptimal
        } else {
            Band::Bad
        }
    } else if value < low || value > high {
        Band::Suboptimal
    } else {
        Band::Optimum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gauge_uniform_transform_matches_existing_api_with_clip() {
        for scale in [1.0, 2.0] {
            for indeterminate in [false, true] {
                let mut gauge = Gauge::new(0.375);
                gauge.width = 80.0;
                gauge.height = 20.0;
                gauge.indeterminate = indeterminate;
                gauge.rtl = true;
                gauge.colors.accent = (200, 30, 60, 160);
                let mut uniform = Pixmap::new(240, 100).unwrap();
                uniform.fill(Color::WHITE);
                let mut transformed = uniform.clone();
                let mut mask = tiny_skia::Mask::new(240, 100).unwrap();
                for row in mask.data_mut().chunks_exact_mut(240) {
                    row[..(55.0 * scale) as usize].fill(255);
                }
                gauge.paint_with_clip(&mut uniform, 10.25, 10.5, scale, Some(&mask));
                gauge.paint_with_transform(
                    &mut transformed, 10.25, 10.5,
                    Transform::from_scale(scale, scale), Some(&mask),
                );
                assert_eq!(uniform.data(), transformed.data());
            }
        }
    }

    #[test]
    fn gauge_affine_pixels_match_local_capsule_and_gradient_at_both_dprs() {
        // Exact quarter turn, unequal scales, and reflection, with translation.
        let cases = [
            ("quarter turn", [0.0, 1.0, -1.0, 0.0, 100.0, 8.0]),
            ("nonuniform", [4.0, 0.0, 0.0, 3.0, 8.0, 8.0]),
            ("mirror", [-1.0, 0.0, 0.0, 1.0, 120.0, 8.0]),
        ];
        for dpr in [1.0, 2.0] {
            for (name, [a, b, c, d, tx, ty]) in cases {
                for vertical in [false, true] {
                    for rtl in [false, true] {
                        for indeterminate in [false, true] {
                            let mut gauge = Gauge::new(0.25);
                            gauge.width = 80.0;
                            gauge.height = 20.0;
                            gauge.vertical = vertical;
                            gauge.rtl = rtl;
                            gauge.indeterminate = indeterminate;
                            gauge.colors.accent = (220, 30, 40, 255);
                            gauge.colors.background = (230, 240, 210, 255);
                            gauge.colors.border = (0, 0, 0, 255);
                            let mut pixels = Pixmap::new(
                                (400.0 * dpr) as u32, (160.0 * dpr) as u32,
                            ).unwrap();
                            gauge.paint_with_transform(
                                &mut pixels, 10.0, 10.0,
                                Transform::from_row(a * dpr, b * dpr, c * dpr,
                                    d * dpr, tx * dpr, ty * dpr), None,
                            );
                            let mut filled = 0;
                            let mut empty = 0;
                            let mut outside = 0;
                            let mut border = 0;
                            for py in 0..pixels.height() {
                                for px in 0..pixels.width() {
                                    // Independent inverse of the affine matrix at pixel centers.
                                    let dx = (px as f32 + 0.5) / dpr - tx;
                                    let dy = (py as f32 + 0.5) / dpr - ty;
                                    let det = a * d - b * c;
                                    let x = (d * dx - c * dy) / det;
                                    let y = (a * dy - b * dx) / det;
                                    // Circular capsule oracle; the 2px exclusion band allows for
                                    // the painter's quadratic corners, centered stroke, and AA.
                                    let distance = ((x - x.clamp(20.0, 80.0)).powi(2)
                                        + (y - 20.0).powi(2)).sqrt() - 10.0;
                                    let pixel = pixels.pixel(px, py).unwrap();
                                    let context = (name, dpr, vertical, rtl, indeterminate, px, py);
                                    if distance > 2.0 {
                                        assert_eq!(pixel.alpha(), 0, "outside: {context:?}");
                                        outside += 1;
                                    } else if distance < -2.0 {
                                        let length = if vertical { 20.0 } else { 80.0 };
                                        let mut along = if vertical { y - 10.0 } else { x - 10.0 };
                                        if rtl { along = length - along; }
                                        let (start, end) = if indeterminate {
                                            (length / 3.0, length * 2.0 / 3.0)
                                        } else {
                                            (0.0, length * 0.25)
                                        };
                                        // Exclude hard-stop AA pixels from the solid-color oracle.
                                        if (along - start).abs() < 1.0 || (along - end).abs() < 1.0 {
                                            continue;
                                        }
                                        let expected = if along > start && along < end {
                                            filled += 1;
                                            (220, 30, 40, 255)
                                        } else {
                                            empty += 1;
                                            (230, 240, 210, 255)
                                        };
                                        assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()),
                                            expected, "interior: {context:?}");
                                    } else if distance.abs() < 0.75 && pixel.alpha() > 100
                                        && pixel.red() < 180 && pixel.green() < 180 && pixel.blue() < 180
                                    {
                                        border += 1;
                                    }
                                }
                            }
                            assert!(filled > 10 && empty > 10 && outside > 100 && border > 10,
                                "missing regions: {name}, DPR={dpr}, vertical={vertical}, rtl={rtl}, indeterminate={indeterminate}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn gauge_nonuniform_transform_scales_stroke_and_keeps_clip_in_device_space() {
        for dpr in [1.0, 2.0] {
            let mut gauge = Gauge::new(0.5);
            gauge.width = 80.0;
            gauge.height = 20.0;
            gauge.colors.border = (0, 0, 0, 255);
            let mut pixels = Pixmap::new((400.0 * dpr) as u32, (160.0 * dpr) as u32).unwrap();
            let transform = Transform::from_row(4.0 * dpr, 0.0, 0.0, 3.0 * dpr, 8.0 * dpr, 8.0 * dpr);
            gauge.paint_with_transform(&mut pixels, 10.0, 10.0, transform, None);
            // The local 1px stroke becomes 4px wide at the left and 3px tall at the top.
            for (x, y) in [(47.0, 68.0), (49.0, 68.0), (168.0, 37.0), (168.0, 38.0)] {
                let pixel = pixels.pixel((x * dpr) as u32, (y * dpr) as u32).unwrap();
                assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (0, 0, 0, 255),
                    "stroke at ({x}, {y}), DPR={dpr}");
            }
            let mut mask = tiny_skia::Mask::new(pixels.width(), pixels.height()).unwrap();
            let cutoff = (64.0 * dpr) as usize * pixels.width() as usize;
            mask.data_mut()[..cutoff].fill(255);
            let mut clipped = Pixmap::new(pixels.width(), pixels.height()).unwrap();
            gauge.paint_with_transform(&mut clipped, 10.0, 10.0, transform, Some(&mask));
            assert_eq!(&clipped.data()[..cutoff * 4], &pixels.data()[..cutoff * 4]);
            assert!(clipped.data()[cutoff * 4..].iter().all(|byte| *byte == 0));
            assert!(pixels.data()[cutoff * 4..].iter().any(|byte| *byte != 0));
        }
    }

    #[test]
    fn native_progress_supplied_samples_move_and_repeat_without_clock_reads() {
        use crate::types::native_progress::{ProgressAnimationSample, PROGRESS_ANIMATION_PERIOD};
        use std::time::Duration;
        for scale in [1.0, 2.0] {
            for vertical in [false, true] {
                for rtl in [false, true] {
                    let mut gauge = Gauge::new(-1.0);
                    gauge.indeterminate = true;
                    gauge.colors.accent = (255, 0, 0, 255);
                    gauge.vertical = vertical;
                    gauge.rtl = rtl;
                    gauge.width = if vertical { 20.0 } else { 120.0 };
                    gauge.height = if vertical { 120.0 } else { 20.0 };
                    let mut frames = Vec::new();
                    for elapsed in [Duration::ZERO, PROGRESS_ANIMATION_PERIOD / 4,
                        PROGRESS_ANIMATION_PERIOD / 4, PROGRESS_ANIMATION_PERIOD]
                    {
                        gauge.animation_sample = Some(ProgressAnimationSample::at_elapsed(elapsed));
                        let mut pixels = Pixmap::new((160.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                        gauge.paint(&mut pixels, 10.0, 10.0, scale);
                        assert!(pixels.pixels().iter().any(|p| p.red() > 200 && p.green() < 30));
                        frames.push(pixels);
                    }
                    assert!(frames[0].data() != frames[1].data());
                    assert_eq!(frames[1].data(), frames[2].data(), "same supplied sample is deterministic");
                    assert_eq!(frames[0].data(), frames[3].data(), "cycle wraps without paint-time state");
                }
            }
        }
    }

    #[test]
    fn gauge_progress_state_accent_default_max_and_clip_pixels() {
        for maximum in [None, Some("1"), Some("0"), Some("invalid")] {
            let state = crate::html::forms::progress_state(|name| match name {
                "value" => Some(".5"), "max" => maximum, "min" => Some("100"), _ => None,
            });
            assert_eq!(state.max, 1.0);
            assert_eq!(state.position(), 0.5);
            for scale in [1.0, 2.0] {
                for reversed in [false, true] {
                    let mut gauge = Gauge::new(state.position() as f32);
                    gauge.width = 100.0;
                    gauge.height = 20.0;
                    gauge.rtl = reversed;
                    gauge.colors.accent = (255, 0, 0, 255);
                    let mut pixels = Pixmap::new((160.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
                    pixels.fill(Color::WHITE);
                    gauge.paint(&mut pixels, 10.0, 10.0, scale);
                    let sample = |x: f32| pixels.pixel((x * scale) as u32, (20.0 * scale) as u32).unwrap();
                    let (filled, empty) = if reversed { (sample(90.0), sample(30.0)) }
                        else { (sample(30.0), sample(90.0)) };
                    assert_eq!((filled.red(), filled.green(), filled.blue()), (255, 0, 0),
                        "max={maximum:?}, reversed={reversed}, scale={scale}");
                    assert_eq!((empty.red(), empty.green(), empty.blue()), (240, 240, 240));

                    let mut mask = tiny_skia::Mask::new(pixels.width(), pixels.height()).unwrap();
                    let stride = pixels.width() as usize;
                    for row in mask.data_mut().chunks_exact_mut(stride) {
                        row[..(60.0 * scale) as usize].fill(u8::MAX);
                    }
                    pixels.fill(Color::WHITE);
                    gauge.fraction = 1.0;
                    gauge.paint_with_clip(&mut pixels, 10.0, 10.0, scale, Some(&mask));
                    let inside = pixels.pixel((30.0 * scale) as u32, (20.0 * scale) as u32).unwrap();
                    let outside = pixels.pixel((90.0 * scale) as u32, (20.0 * scale) as u32).unwrap();
                    assert_eq!((inside.red(), inside.green(), inside.blue()), (255, 0, 0));
                    assert_eq!((outside.red(), outside.green(), outside.blue()), (255, 255, 255));
                }
            }
        }
    }

    #[test]
    fn gauge_orientation_paints_fill_on_the_selected_axis_and_end() {
        for vertical in [false, true] {
            for reversed in [false, true] {
                for scale in [1.0, 2.0] {
                    let mut gauge = Gauge::new(0.25);
                    gauge.width = if vertical { 20.0 } else { 120.0 };
                    gauge.height = if vertical { 120.0 } else { 20.0 };
                    gauge.vertical = vertical;
                    gauge.rtl = reversed;
                    gauge.colors.accent = (200, 0, 0, 255);
                    let mut pixels = Pixmap::new(320, 320).unwrap();
                    gauge.paint(&mut pixels, 10.0, 10.0, scale);
                    let sample = |along: f32| {
                        let (x, y) = if vertical { (20.0, 10.0 + along) } else { (10.0 + along, 20.0) };
                        pixels.pixel((x * scale) as u32, (y * scale) as u32).unwrap()
                    };
                    let filled = sample(if reversed { 105.0 } else { 15.0 });
                    assert_eq!(filled.green(), 0, "vertical={vertical} reversed={reversed} scale={scale}");
                    assert_eq!(filled.red(), 200);
                    assert_eq!(sample(60.0).green(), 240);
                }
            }
        }
    }

    #[test]
    fn gauge_fill_stays_inside_rounded_track_for_large_and_indeterminate_controls() {
        for vertical in [false, true] {
            for reversed in [false, true] {
                for indeterminate in [false, true] {
                    for scale in [1.0, 2.0] {
                        let mut gauge = Gauge::new(0.25);
                        gauge.width = 120.0;
                        gauge.height = 120.0;
                        gauge.vertical = vertical;
                        gauge.rtl = reversed;
                        gauge.indeterminate = indeterminate;
                        let mut pixels = Pixmap::new(280, 280).unwrap();
                        gauge.paint(&mut pixels, 10.0, 10.0, scale);
                        for (x, y) in [(15.0, 30.0), (125.0, 30.0), (15.0, 110.0), (125.0, 110.0)] {
                            assert_eq!(pixels.pixel((x * scale) as u32, (y * scale) as u32).unwrap().alpha(), 0,
                                "vertical={vertical} reversed={reversed} indeterminate={indeterminate} scale={scale}");
                        }
                    }
                }
            }
        }
    }
}
