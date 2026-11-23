use super::*;
use std::time::{Duration, Instant};

thread_local! {
    static ORIGINAL: Cell<bool> = const { Cell::new(false) };
    static HITS: Cell<Option<[usize; 2]>> = const { Cell::new(None) };
}

pub(super) fn original_enabled() -> bool { ORIGINAL.with(Cell::get) }
pub(super) fn hit(index: usize) {
    HITS.with(|hits| {
        if let Some(mut counts) = hits.get() { counts[index] += 1; hits.set(Some(counts)); }
    });
}

struct Mode(bool, Option<[usize; 2]>);
impl Mode {
    fn enter(original: bool) -> Self {
        Self(ORIGINAL.with(|mode| mode.replace(original)), HITS.with(|hits| hits.replace(Some([0; 2]))))
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        ORIGINAL.with(|mode| mode.set(self.0));
        HITS.with(|hits| hits.set(self.1));
    }
}

/// Runs `run` with the current reuse rules and returns how many boxes each
/// reuse path kept: `[unchanged constraints, unchanged content width]`.
pub(super) fn counting<R>(run: impl FnOnce() -> R) -> (R, [usize; 2]) {
    let _mode = Mode::enter(false);
    let result = run();
    (result, HITS.with(Cell::get).unwrap_or_default())
}

const HTML: &str = "<style>html,body{margin:0;padding:0;background:white}\
    p{margin:0;padding:0;border:0;color:black;font:16px/22px 'Rune Cache Fixture';\
    white-space:normal}</style><p id=p>alpha beta gamma delta</p>";

fn request(width: f32) -> Constraints {
    Constraints::new(width, 0.0, 0.0, 16.0, 16.0)
}

fn cold(engine: &LayoutEngine, seed: &WebCore, width: f32) -> WebCore {
    let mut node = seed.clone();
    clear_layout_subtree(&mut node);
    crate::css::cascade::mark_layout_subtree_dirty(&mut node);
    engine.layout_box(&mut node, &request(width));
    node
}

// Locate the actual line-break decision, including its existing tolerance,
// rather than assuming the sum of glyph advances is that threshold.
fn threshold(engine: &LayoutEngine, seed: &WebCore) -> f32 {
    let mut low = 1.0_f32.to_bits();
    let mut high = 2048.0_f32.to_bits();
    assert!(cold(engine, seed, f32::from_bits(low)).layout.line_cache.len() > 1);
    assert_eq!(cold(engine, seed, f32::from_bits(high)).layout.line_cache.len(), 1);
    while low < high {
        let middle = low + (high - low) / 2;
        if cold(engine, seed, f32::from_bits(middle)).layout.line_cache.len() == 1 {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    f32::from_bits(high)
}

fn exact_paragraph(actual: &WebCore, expected: &WebCore) {
    let a = &actual.layout;
    let b = &expected.layout;
    assert_eq!(actual.style.as_ref(), expected.style.as_ref());
    assert_eq!(a.content_rect, b.content_rect);
    assert_eq!(a.padding_rect, b.padding_rect);
    assert_eq!(a.border_rect, b.border_rect);
    assert_eq!(a.margin_rect, b.margin_rect);
    assert_eq!([a.baseline, a.scroll_width, a.scroll_height].map(f32::to_bits),
        [b.baseline, b.scroll_width, b.scroll_height].map(f32::to_bits));
    assert_eq!(a.line_cache.len(), b.line_cache.len());
    for (a, b) in a.line_cache.iter().zip(&b.line_cache) {
        assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
        assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent, a.text_x_offset,
            a.extra_space_per_word].map(f32::to_bits),
            [b.x, b.y, b.width, b.height, b.ascent, b.descent, b.text_x_offset,
                b.extra_space_per_word].map(f32::to_bits));
        assert_eq!(a.char_x.iter().map(|value| value.to_bits()).collect::<Vec<_>>(),
            b.char_x.iter().map(|value| value.to_bits()).collect::<Vec<_>>());
    }
    assert!(!a.line_cache.is_empty());
    assert!(a.line_cache.iter().all(|line| line.char_x.len() == line.text_length + 1));
}

fn pixels(node: &WebCore, fonts: &mut cosmic_text::FontSystem, scale: f32) -> Vec<u8> {
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        node, 512.0, 192.0, 0.0, 0.0, 0, 0, &HashSet::new(), "", Some(fonts as *mut _));
    let mut image = tiny_skia::Pixmap::new((512.0 * scale) as u32, (192.0 * scale) as u32).unwrap();
    image.fill(tiny_skia::Color::WHITE);
    crate::renderer::display_list_replay::replay_with_text(&list, &mut image, scale,
        fonts, &mut cosmic_text::SwashCache::new());
    assert!(image.pixels().iter().any(|pixel| pixel.red() < 240));
    image.data().to_vec()
}

#[test]
fn subpixel_width_reuse_each_threshold_matches_cold_ranges_carets_heights_pixels() {
    for scale in [1.0, 2.0] {
        let mut fonts = Box::new(inline_layout::cache_test_font_system(false));
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut *fonts);
        engine.scale = scale;
        engine.viewport_w = 2048.0;
        engine.viewport_h = 192.0;
        engine.last_geometry_viewport_h = 192.0;
        let doc = crate::parse_html(HTML);
        let seed = crate::dom::query_selector(&doc.root, "#p").unwrap();
        let w = threshold(&engine, seed);
        for (delta, old_guard) in [(0.125, 1), (0.0025, 0)] {
            let wide = w + delta;
            let narrow = w - delta;
            assert_eq!(cold(&engine, seed, wide).layout.line_cache.len(), 1);
            assert!(cold(&engine, seed, narrow).layout.line_cache.len() > 1);
            // Freeze the original epsilon guards and prove the intermediate
            // stale result before checking the corrected per-step sequence.
            {
                let _old = Mode::enter(true);
                let mut node = cold(&engine, seed, wide);
                engine.layout_box(&mut node, &request(narrow));
                assert_eq!(node.layout.line_cache.len(), 1, "old guard must reproduce stale wrapping");
                assert!(HITS.with(|hits| hits.get().unwrap()[old_guard]) > 0);
                engine.layout_box(&mut node, &request(w - 1.0));
                assert!(node.layout.line_cache.len() > 1, "larger resize previously repaired it");
            }
            let _new = Mode::enter(false);
            let mut node = cold(&engine, seed, wide);
            for width in [wide, narrow, wide, w - 1.0, narrow, wide] {
                engine.layout_box(&mut node, &request(width));
                let expected = cold(&engine, seed, width);
                exact_paragraph(&node, &expected);
                assert_eq!(pixels(&node, &mut fonts, scale), pixels(&expected, &mut fonts, scale),
                    "DPR={scale}, delta={delta}, width={width}");
            }
        }
    }
}

#[test]
fn subpixel_width_reuse_keeps_equal_and_fixed_content_width_hits() {
    let mut fonts = Box::new(inline_layout::cache_test_font_system(false));
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(&mut *fonts);
    engine.viewport_h = 192.0;
    engine.last_geometry_viewport_h = 192.0;
    let doc = crate::parse_html(HTML);
    let mut seed = crate::dom::query_selector(&doc.root, "#p").unwrap().clone();
    std::sync::Arc::make_mut(&mut seed.style).box_.width = CssLength::Px(120.0);
    let mut node = cold(&engine, &seed, 300.0);
    let _mode = Mode::enter(false);
    engine.layout_box(&mut node, &request(300.0));
    assert_eq!(HITS.with(|hits| hits.get()), Some([1, 0]));
    engine.layout_box(&mut node, &request(300.25));
    assert_eq!(HITS.with(|hits| hits.get()), Some([1, 1]));
    exact_paragraph(&node, &cold(&engine, &seed, 300.25));
}

#[test]
fn subpixel_width_reuse_prepared_resize_worker_matches_cold_at_every_step() {
    use super::preparation::{GeometryPreparation, PreparationPoll, ResizePreparationStart};
    for scale in [1.0, 2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            inline_layout::cache_test_font_system(false)));
        let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
            inline_layout::cache_test_font_system(false)));
        let source = crate::parse_html(HTML);
        let seed = crate::dom::query_selector(&source.root, "#p").unwrap();
        // Match prepared-resize fixtures: stable engines keep the requested
        // viewport/DPR, rather than Renderer::layout_engine resetting them.
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.scale = scale;
        engine.viewport_w = 2048.0;
        engine.viewport_h = 192.0;
        let w = threshold(&engine, seed);
        let mut doc = source.clone();
        doc.device_pixel_ratio = scale;
        doc.reevaluate_stylesheet_media(w + 0.125, 192.0);
        engine.viewport_w = w + 0.125;
        engine.layout(&mut doc, w + 0.125);
        assert!(!doc.style_dirty && !doc.has_dirty_layout());
        assert!(!engine.has_pending_fonts());
        let mut reference_engine = LayoutEngine::new();
        reference_engine.font_system = Some(&mut reference_renderer.font_system);
        reference_engine.viewport_h = 192.0;
        reference_engine.scale = scale;
        for width in [w - 0.125, w + 0.125, w - 0.0025, w + 0.0025] {
            doc.root.layout.layout_dirty = true;
            engine.viewport_w = width;
            engine.viewport_h = 192.0;
            doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                width, 192.0, crate::css::color_scheme_preference(), true);
            assert!(!doc.style_dirty);
            engine.reset_layout_call_count();
            let mut job = match GeometryPreparation::start_prepared_resize(
                &mut doc, &mut engine, width, 192.0, None) {
                ResizePreparationStart::Pending(job) => job,
                _ => panic!("fixture must exercise real prepared-resize publication"),
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match job.poll(&mut doc, &mut engine, width, 192.0) {
                    PreparationPoll::Pending => {
                        assert!(Instant::now() < deadline, "geometry worker timeout");
                        std::thread::yield_now();
                    }
                    PreparationPoll::Applied => break,
                    _ => panic!("prepared resize must apply without fallback"),
                }
            }
            assert_eq!(engine.layout_call_count(), 0, "publication must not run owner geometry");
            let mut reference = source.clone();
            reference.device_pixel_ratio = scale;
            reference.reevaluate_stylesheet_media(width, 192.0);
            reference_engine.viewport_w = width;
            reference_engine.layout(&mut reference, width);
            let actual = crate::dom::query_selector(&doc.root, "#p").unwrap();
            let expected = crate::dom::query_selector(&reference.root, "#p").unwrap();
            exact_paragraph(actual, expected);
            assert_eq!(pixels(actual, &mut renderer.font_system, scale),
                pixels(expected, &mut reference_renderer.font_system, scale),
                "prepared resize DPR={scale}, width={width}");
        }
    }
}
