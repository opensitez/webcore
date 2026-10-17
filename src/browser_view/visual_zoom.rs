use tiny_skia::{BlendMode, FilterQuality, Paint, Pattern, Pixmap, Rect, SpreadMode, Transform};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct VisualZoom {
    pub(super) scale: f32,
    pub(super) offset: (f32, f32),
}

impl Default for VisualZoom {
    fn default() -> Self {
        Self {
            scale: 1.0,
            offset: (0.0, 0.0),
        }
    }
}

impl VisualZoom {
    pub(super) fn scale(&self) -> f32 {
        self.scale
    }

    pub(super) fn is_active(&self) -> bool {
        self.scale != 1.0
    }

    pub(super) fn set(&mut self, scale: f32, anchor: (f32, f32), viewport: (f32, f32)) -> bool {
        if !scale.is_finite() || !finite_point(anchor) || !valid_viewport(viewport) {
            return false;
        }
        let scale = scale.clamp(1.0, 8.0);
        let shift = 1.0 / self.scale as f64 - 1.0 / scale as f64;
        let offset = (
            clamp_offset(
                self.offset.0 as f64 + anchor.0 as f64 * shift,
                viewport.0,
                scale,
            ),
            clamp_offset(
                self.offset.1 as f64 + anchor.1 as f64 * shift,
                viewport.1,
                scale,
            ),
        );
        let changed = self.scale != scale || self.offset != offset;
        self.scale = scale;
        self.offset = offset;
        changed
    }

    /// Positive viewport-space scroll deltas advance the logical crop origin.
    pub(super) fn pan(&mut self, delta: (f32, f32), viewport: (f32, f32)) -> bool {
        if !finite_point(delta) || !valid_viewport(viewport) {
            return false;
        }
        let offset = (
            clamp_offset(
                self.offset.0 as f64 + delta.0 as f64 / self.scale as f64,
                viewport.0,
                self.scale,
            ),
            clamp_offset(
                self.offset.1 as f64 + delta.1 as f64 / self.scale as f64,
                viewport.1,
                self.scale,
            ),
        );
        let changed = self.offset != offset;
        self.offset = offset;
        changed
    }

    pub(super) fn point(&self, point: (f32, f32)) -> (f32, f32) {
        (
            point.0 / self.scale + self.offset.0,
            point.1 / self.scale + self.offset.1,
        )
    }

    /// Source and destination origins are physical pixels; offsets are logical.
    pub(super) fn paint(
        &self,
        source: &Pixmap,
        target: &mut Pixmap,
        x: i32,
        y: i32,
        device_scale: f32,
    ) {
        if !device_scale.is_finite() || device_scale <= 0.0 {
            return;
        }
        let tx = x as f64 - self.offset.0 as f64 * device_scale as f64 * self.scale as f64;
        let ty = y as f64 - self.offset.1 as f64 * device_scale as f64 * self.scale as f64;
        if tx.abs() > f32::MAX as f64 || ty.abs() > f32::MAX as f64 {
            return;
        }
        let Some(rect) = Rect::from_xywh(
            x as f32,
            y as f32,
            source.width() as f32,
            source.height() as f32,
        ) else {
            return;
        };
        // Rasterize only the viewport rectangle, not the magnified image bounds.
        // The shader transform maps source pixels without a window-sized mask.
        let paint = Paint {
            shader: Pattern::new(
                source.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bilinear,
                1.0,
                Transform::from_row(self.scale, 0.0, 0.0, self.scale, tx as f32, ty as f32),
            ),
            blend_mode: BlendMode::Source,
            anti_alias: false,
            ..Default::default()
        };
        target.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

fn finite_point(point: (f32, f32)) -> bool {
    point.0.is_finite() && point.1.is_finite()
}

fn valid_viewport(viewport: (f32, f32)) -> bool {
    finite_point(viewport) && viewport.0 >= 0.0 && viewport.1 >= 0.0
}

fn clamp_offset(value: f64, extent: f32, scale: f32) -> f32 {
    value.clamp(0.0, extent as f64 * (1.0 - 1.0 / scale as f64)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_zoom_preserves_anchor_and_inverse_mapping() {
        let mut zoom = VisualZoom::default();
        assert_eq!(zoom.scale(), 1.0);
        assert!(!zoom.is_active());
        assert_eq!(zoom.point((50.0, 20.0)), (50.0, 20.0));
        let anchor = (160.0, 90.0);
        assert!(zoom.set(2.0, anchor, (320.0, 180.0)));
        assert_eq!(zoom.offset, (80.0, 45.0));
        assert_eq!(zoom.point(anchor), anchor);
        assert!(zoom.is_active());
        assert!(zoom.pan((20.0, 10.0), (320.0, 180.0)));
        assert_eq!(zoom.offset, (90.0, 50.0));
        let logical = zoom.point(anchor);
        assert!(zoom.set(4.0, anchor, (320.0, 180.0)));
        assert_eq!(zoom.point(anchor), logical);
        assert!(!zoom.set(4.0, anchor, (320.0, 180.0)));
        assert!(zoom.set(1.0, anchor, (320.0, 180.0)));
        assert_eq!(zoom, VisualZoom::default());
    }

    #[test]
    fn visual_zoom_clamps_bounds_and_rejects_nonfinite_inputs_atomically() {
        let viewport = (320.0, 180.0);
        let mut zoom = VisualZoom::default();
        assert!(zoom.set(99.0, viewport, viewport));
        assert_eq!(zoom.scale(), 8.0);
        assert_eq!(zoom.offset, (280.0, 157.5));
        assert!(!zoom.pan((f32::MAX, f32::MAX), viewport));
        assert!(zoom.pan((-f32::MAX, -f32::MAX), viewport));
        assert_eq!(zoom.offset, (0.0, 0.0));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let before = zoom;
            assert!(!zoom.set(bad, (0.0, 0.0), viewport));
            assert!(!zoom.set(2.0, (bad, 0.0), viewport));
            assert!(!zoom.set(2.0, (0.0, bad), viewport));
            assert!(!zoom.set(2.0, (0.0, 0.0), (bad, 180.0)));
            assert!(!zoom.pan((0.0, bad), viewport));
            assert!(!zoom.pan((1.0, 1.0), (320.0, bad)));
            assert_eq!(zoom, before);
        }
        assert!(!zoom.set(2.0, (0.0, 0.0), (-1.0, 180.0)));
        assert!(zoom.set(2.0, (f32::MAX, f32::MAX), (f32::MAX, f32::MAX)));
        assert!(finite_point(zoom.offset));
        assert!(!zoom.set(2.0, (0.0, 0.0), (0.0, 0.0)));
        assert_eq!(zoom.offset, (0.0, 0.0));
        assert!(zoom.set(-5.0, (0.0, 0.0), viewport));
        assert_eq!(zoom, VisualZoom::default());
    }

    fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> &[u8] {
        let offset = (y as usize * pixmap.width() as usize + x as usize) * 4;
        &pixmap.data()[offset..offset + 4]
    }

    fn bilinear_pixel(source: &Pixmap, point: (f32, f32)) -> [u8; 4] {
        let x = point.0 - 0.5;
        let y = point.1 - 0.5;
        let left = x.floor();
        let top = y.floor();
        let fx = x - left;
        let fy = y - top;
        let mut color = [0.0; 4];
        for (sx, wx) in [(left, 1.0 - fx), (left + 1.0, fx)] {
            for (sy, wy) in [(top, 1.0 - fy), (top + 1.0, fy)] {
                let rgba = pixel(
                    source,
                    sx.clamp(0.0, source.width() as f32 - 1.0) as u32,
                    sy.clamp(0.0, source.height() as f32 - 1.0) as u32,
                );
                for channel in 0..4 {
                    color[channel] += rgba[channel] as f32 * wx * wy;
                }
            }
        }
        color.map(|channel| channel.round() as u8)
    }

    #[test]
    fn visual_zoom_dpr_pixels_and_destination_mask_match_inverse_mapping() {
        for dpr in [1, 2] {
            let mut source = Pixmap::new(8 * dpr, 6 * dpr).unwrap();
            for y in 0..source.height() {
                for x in 0..source.width() {
                    let offset = (y * source.width() + x) as usize * 4;
                    source.data_mut()[offset..offset + 4].copy_from_slice(&[
                        (x * 7) as u8,
                        (y * 11) as u8,
                        90,
                        255,
                    ]);
                    if x == 0 {
                        source.data_mut()[offset..offset + 4].fill(0);
                    }
                }
            }
            for scale in [1.0, 1.5, 2.0, 8.0] {
                for anchor in [(0.0, 0.0), (4.0, 3.0), (8.0, 6.0)] {
                    let mut zoom = VisualZoom::default();
                    zoom.set(scale, anchor, (8.0, 6.0));
                    if anchor == (4.0, 3.0) {
                        zoom.pan((2.0, 1.0), (8.0, 6.0));
                    }
                    for (dx, dy) in [(3, 4), (-2, -1)] {
                        let mut target = Pixmap::new(24 * dpr, 18 * dpr).unwrap();
                        target.fill(tiny_skia::Color::from_rgba8(201, 202, 203, 255));
                        zoom.paint(&source, &mut target, dx, dy, dpr as f32);
                        for y in 0..target.height() {
                            for x in 0..target.width() {
                                let local_x = x as i32 - dx;
                                let local_y = y as i32 - dy;
                                if local_x >= 0
                                    && local_y >= 0
                                    && local_x < source.width() as i32
                                    && local_y < source.height() as i32
                                {
                                    let logical = zoom.point((
                                        (local_x as f32 + 0.5) / dpr as f32,
                                        (local_y as f32 + 0.5) / dpr as f32,
                                    ));
                                    let expected = bilinear_pixel(
                                        &source,
                                        (logical.0 * dpr as f32, logical.1 * dpr as f32),
                                    );
                                    for (actual, expected) in
                                        pixel(&target, x, y).iter().zip(expected)
                                    {
                                        // Float shader rounding may differ by one byte; clipping is exact.
                                        assert!(
                                            actual.abs_diff(expected) <= 1,
                                            "DPR {dpr}, scale {scale}, anchor {anchor:?}, ({x},{y}): {actual} != {expected}"
                                        );
                                    }
                                } else {
                                    assert_eq!(
                                        pixel(&target, x, y),
                                        &[201, 202, 203, 255],
                                        "chrome/masked pixels must stay untouched"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn visual_zoom_identity_transparency_and_invalid_dpr_preserve_mask() {
        let source = Pixmap::new(4, 3).unwrap();
        let mut target = Pixmap::new(8, 8).unwrap();
        target.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        let before = target.data().to_vec();
        for dpr in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            VisualZoom::default().paint(&source, &mut target, 2, 1, dpr);
            assert_eq!(target.data(), before);
        }
        VisualZoom::default().paint(&source, &mut target, 2, 1, 1.0);
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(
                    pixel(&target, x, y),
                    if (2..6).contains(&x) && (1..4).contains(&y) {
                        &[0, 0, 0, 0][..]
                    } else {
                        &[10, 20, 30, 255][..]
                    }
                );
            }
        }
    }
}
