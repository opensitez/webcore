use super::*;

fn clipped_glyph_rect(rect: SkRect, clip: SkRect) -> Option<SkRect> {
    // Match the binary rectangle mask's pixel-center coverage.
    let left = rect.left().max(clip.left().round());
    let top = rect.top().max(clip.top().round());
    let right = rect.right().min(clip.right().round());
    let bottom = rect.bottom().min(clip.bottom().round());
    SkRect::from_xywh(left, top, right - left, bottom - top)
}

fn popup_rect(anchor: Rect, viewport: (f32, f32), height: f32) -> Option<Rect> {
    let (vw, vh) = viewport;
    if !vw.is_finite() || !vh.is_finite() || vw <= 16.0 || vh <= 16.0
        || anchor.w <= 0.0 || anchor.h <= 0.0
        || anchor.right() <= 0.0 || anchor.bottom() <= 0.0
        || anchor.x >= vw || anchor.y >= vh
    {
        return None;
    }
    let w = 320.0_f32.min(vw - 16.0);
    let h = height.min(vh - 16.0);
    let y = if anchor.bottom() + 6.0 + h <= vh - 8.0 {
        anchor.bottom() + 6.0
    } else {
        anchor.y - h - 6.0
    };
    Some(Rect::new(anchor.x.clamp(8.0, vw - w - 8.0),
        y.clamp(8.0, vh - h - 8.0), w, h))
}

impl Renderer {
    pub(super) fn draw_validation_overlay(&mut self, doc: &Document, pixmap: &mut Pixmap,
        viewport: (f32, f32)) -> Option<Rect> {
        let report = doc.validation_report()?;
        let anchor = doc.get_bounding_client_rect(report.node_id)?;
        let bounds = popup_rect(anchor, viewport, 42.0)?;
        let scale = self.scale;
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(14.0 * scale, 18.0 * scale));
        buffer.set_size(&mut self.font_system, Some((bounds.w - 24.0) * scale), None);
        buffer.set_wrap(&mut self.font_system, cosmic_text::Wrap::WordOrGlyph);
        buffer.set_text(&mut self.font_system, &report.message,
            &Attrs::new().family(cosmic_text::Family::SansSerif), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        let text_height = buffer.layout_runs().map(|run| run.line_top + run.line_height)
            .fold(0.0_f32, f32::max) / scale;
        let bounds = popup_rect(anchor, viewport, text_height + 24.0)?;
        let ts = Transform::from_scale(scale, scale);
        let path = rounded_rect_path(bounds.x, bounds.y, bounds.w, bounds.h, 4.0)?;
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color_rgba8(255, 255, 255, 255);
        pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
        paint.set_color_rgba8(110, 110, 110, 255);
        pixmap.stroke_path(&path, &paint, &Stroke { width: 1.0, ..Default::default() }, ts, None);
        let painted_bounds = inflate_rect(bounds, 1.0);
        let Some(text_rect) = SkRect::from_xywh((bounds.x + 12.0) * scale,
            (bounds.y + 12.0) * scale, (bounds.w - 24.0) * scale,
            (bounds.h - 24.0).max(0.0) * scale) else { return Some(painted_bounds); };
        buffer.draw(&mut self.font_system, &mut self.swash_cache, CTextColor::rgb(25, 25, 25),
            |x, y, w, h, color| {
                if let Some(rect) = SkRect::from_xywh(text_rect.x() + x as f32,
                    text_rect.y() + y as f32, w as f32, h as f32) {
                    if let Some(rect) = clipped_glyph_rect(rect, text_rect) {
                        let mut paint = Paint::default();
                        paint.set_color_rgba8(color.r(), color.g(), color.b(), color.a());
                        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                    }
                }
            });
        Some(painted_bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_glyph_clip_matches_binary_mask_pixels() {
        for offset in [0.0, 0.25, 0.5, 0.75] {
            let clip = SkRect::from_xywh(8.0 + offset, 6.0 + offset, 19.0, 13.0).unwrap();
            let mut mask = Mask::new(40, 32).unwrap();
            mask.fill_path(&PathBuilder::from_rect(clip), FillRule::Winding, false,
                Transform::identity());
            for (x, y, w, h) in [(0.0, 0.0, 40.0, 32.0), (7.0, 5.0, 3.0, 3.0),
                (25.0, 17.0, 5.0, 5.0), (35.0, 25.0, 3.0, 3.0)] {
                let rect = SkRect::from_xywh(x + offset, y + offset, w, h).unwrap();
                let mut expected = Pixmap::new(40, 32).unwrap();
                let mut actual = expected.clone();
                let mut paint = Paint::default();
                paint.set_color_rgba8(25, 25, 25, 127);
                expected.fill_rect(rect, &paint, Transform::identity(), Some(&mask));
                if let Some(rect) = clipped_glyph_rect(rect, clip) {
                    actual.fill_rect(rect, &paint, Transform::identity(), None);
                }
                let difference = actual.data().chunks_exact(4)
                    .zip(expected.data().chunks_exact(4)).enumerate()
                    .find(|(_, (a, b))| a != b);
                assert!(difference.is_none(), "offset={offset}, x={x}, y={y}: {difference:?}");
            }
        }
    }

    #[test]
    fn validation_overlay_paints_and_dismisses_without_layout_at_each_dpr() {
        for scale in [1.0, 2.0] {
            let mut renderer = Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = renderer.load_html_vp(
                "<style>body{margin:0;background:black}input{position:absolute;left:20px;top:20px;width:180px;height:24px}</style><input id=email type=email required>",
                400.0, 180.0);
            let id = doc.get_element_by_id("email").unwrap();
            let anchor = doc.get_bounding_client_rect(id).unwrap();
            let bounds = popup_rect(anchor, (400.0, 180.0), 42.0).unwrap();
            let mut pixels = Pixmap::new((400.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let at = (((bounds.y + 5.0) * scale) as usize * pixels.width() as usize
                + ((bounds.x + 5.0) * scale) as usize) * 4;
            let before = pixels.data()[at..at + 4].to_vec();
            let generation = doc.layout_generation;
            assert!(!doc.report_validity(id));
            renderer.render(&mut doc, &mut pixels, scale);
            assert_eq!(&pixels.data()[at..at + 4], &[255, 255, 255, 255], "scale={scale}");
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(doc.get_bounding_client_rect(id).unwrap(), anchor);
            assert!(doc.dismiss_validation_report());
            renderer.render(&mut doc, &mut pixels, scale);
            assert_eq!(&pixels.data()[at..at + 4], before.as_slice(), "dismiss scale={scale}");
            assert_eq!(doc.layout_generation, generation);
        }
    }

    #[test]
    fn validation_overlay_damage_matches_full_pixels_with_fixed_content_and_scroll() {
        fn assert_full_pixels(renderer: &mut Renderer, doc: &mut Document,
            pixels: &Pixmap, scale: f32, stage: &str) {
            let mut full = pixels.clone();
            renderer.invalidate_display_list();
            renderer.render(doc, &mut full, scale);
            let difference = pixels.data().chunks_exact(4)
                .zip(full.data().chunks_exact(4)).enumerate()
                .find(|(_, (actual, expected))| actual != expected);
            assert!(difference.is_none(), "{stage}, DPR={scale}: {difference:?}");
        }

        for scale in [1.0, 2.0] {
            for mode in 0..3 {
                let mut renderer = Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                if mode == 1 { renderer.use_tiles = false; }
                if mode == 2 { renderer.set_retained_pictures_software(true); }
                let mut doc = renderer.load_html_vp(
                    "<style>body{margin:0;height:3600px;background:#123456}
                     #email{position:absolute;left:20px;top:1640px;width:180px;height:24px}
                     #band{position:absolute;left:0;top:1700px;width:400px;height:180px;background:#317263}
                     #fixed{position:fixed;left:12px;top:72px;width:350px;height:72px;background:rgba(220,60,90,0.6)}
                     #corner{position:fixed;right:20px;bottom:20px;width:20px;height:20px;background:#e8cf32}</style>
                     <div id=band></div><input id=email type=email required><div id=fixed></div><div id=corner></div>",
                    400.0, 240.0);
                let email = doc.get_element_by_id("email").unwrap();
                doc.focus(email);
                doc.set_custom_validity(email, "Enter an email address.");
                doc.scroll_y = 1600.0;
                let generation = doc.layout_generation;
                let mut pixels = Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                assert_eq!(doc.scroll_y, 1600.0);
                let list = renderer.cached_display_list.as_ref().unwrap();
                assert!(!list.fixed_commands.is_empty() || list.commands.iter().any(|command|
                    matches!(command, display_list::PaintCmd::BeginFixedPosition)));
                let baseline = pixels.clone();
                assert!(!doc.report_validity(email));
                renderer.render(&mut doc, &mut pixels, scale);
                assert!(renderer.painted_validation_overlay.is_some());
                assert!(pixels.data() != baseline.data(), "show DPR={scale}, mode={mode}");
                assert_full_pixels(&mut renderer, &mut doc, &pixels, scale, "show");
                let shown = pixels.clone();
                for _ in 0..3 {
                    renderer.render(&mut doc, &mut pixels, scale);
                    let difference = pixels.data().chunks_exact(4)
                        .zip(shown.data().chunks_exact(4)).enumerate()
                        .find(|(_, (actual, expected))| actual != expected);
                    assert!(difference.is_none(), "repeated DPR={scale}, mode={mode}: {difference:?}");
                }
                assert_full_pixels(&mut renderer, &mut doc, &pixels, scale, "repeated");
                renderer.invalidate_paint_rects([Rect::new(12.0, doc.scroll_y + 72.0, 350.0, 72.0)]);
                renderer.render(&mut doc, &mut pixels, scale);
                assert!(pixels.data() == shown.data(), "mixed fixed damage DPR={scale}, mode={mode}");
                assert_full_pixels(&mut renderer, &mut doc, &pixels, scale, "mixed fixed damage");

                for scroll in [1620.0, 1900.0, 1600.0] {
                    doc.scroll_y = scroll;
                    renderer.render(&mut doc, &mut pixels, scale);
                    assert_eq!(doc.scroll_y, scroll);
                    assert_eq!(renderer.painted_validation_overlay.is_some(), scroll != 1900.0);
                    assert_full_pixels(&mut renderer, &mut doc, &pixels, scale, "scroll");
                    let scrolled = pixels.clone();
                    renderer.render(&mut doc, &mut pixels, scale);
                    assert!(pixels.data() == scrolled.data(), "repeat scroll={scroll}, DPR={scale}, mode={mode}");
                }

                assert!(doc.dismiss_validation_report());
                renderer.render(&mut doc, &mut pixels, scale);
                assert!(renderer.painted_validation_overlay.is_none());
                assert!(pixels.data() == baseline.data(), "dismiss DPR={scale}, mode={mode}");
                assert_full_pixels(&mut renderer, &mut doc, &pixels, scale, "dismiss");
                renderer.render(&mut doc, &mut pixels, scale);
                assert!(pixels.data() == baseline.data(), "repeat dismiss DPR={scale}, mode={mode}");
                assert_eq!(doc.layout_generation, generation);
            }
        }
    }

    #[test]
    fn validation_overlay_clamps_scroll_client_anchor_and_small_viewport() {
        for viewport in [(800.0, 600.0), (180.0, 120.0)] {
            for anchor in [Rect::new(150.0, 90.0, 20.0, 20.0), Rect::new(-5.0, -5.0, 20.0, 20.0)] {
                let r = popup_rect(anchor, viewport, 500.0).unwrap();
                assert!(r.x >= 8.0 && r.y >= 8.0);
                assert!(r.right() <= viewport.0 - 8.0 && r.bottom() <= viewport.1 - 8.0);
            }
        }
        assert!(popup_rect(Rect::new(0.0, -50.0, 20.0, 20.0), (800.0, 600.0), 42.0).is_none());
    }
}
