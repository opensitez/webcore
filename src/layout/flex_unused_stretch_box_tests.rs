use super::*;
use std::cell::Cell;

thread_local! {
    static ORIGINAL: Cell<bool> = const { Cell::new(false) };
    // Final stretch candidates, automatic cross sizes, resolved font/box pairs.
    static WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
}

pub(super) fn original_enabled() -> bool { ORIGINAL.with(Cell::get) }

pub(super) fn candidate(automatic: bool) {
    WORK.with(|work| {
        let mut counts = work.get();
        counts[0] += 1;
        counts[1] += usize::from(automatic);
        work.set(counts);
    });
}

pub(super) fn resolved() {
    WORK.with(|work| {
        let mut counts = work.get();
        counts[2] += 1;
        work.set(counts);
    });
}

struct Mode(bool, [usize; 3]);
impl Mode {
    fn enter(original: bool) -> Self {
        Self(ORIGINAL.with(|mode| mode.replace(original)), WORK.with(|work| work.replace([0; 3])))
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        ORIGINAL.with(|mode| mode.set(self.0));
        WORK.with(|work| work.set(self.1));
    }
}

fn exact_tree(actual: &WebCore, expected: &WebCore) {
    assert_eq!((actual.node_id, &actual.tag, &actual.text),
        (expected.node_id, &expected.tag, &expected.text));
    assert_eq!(actual.style.as_ref(), expected.style.as_ref());
    let mut a = actual.layout.clone();
    let mut b = expected.layout.clone();
    // Font-owner/pass identity is not semantic geometry. All other retained
    // fields, including carets, bidi, forced constraints and baselines, remain.
    a.inline_input_key = 0;
    b.inline_input_key = 0;
    assert_eq!(format!("{a:?}"), format!("{b:?}"), "{}", actual.tag);
    assert_eq!((&actual.value_state, actual.checkedness, actual.selectedness),
        (&expected.value_state, expected.checkedness, expected.selectedness));
    assert_eq!(actual.children.len(), expected.children.len());
    for (a, b) in actual.children.iter().zip(&expected.children) { exact_tree(a, b); }
    assert!(actual.shadow_root.is_none() && expected.shadow_root.is_none());
}

#[test]
fn flex_unused_stretch_box_definite_cross_sizes_remove_exact_resolutions() {
    for direction in ["row", "column"] {
        let source = format!("<style>body{{margin:0}}#host{{display:flex;flex-direction:{direction};\
            width:300px;height:300px;align-items:stretch}}#host>div{{flex:none;width:10px;height:10px}}\
            </style><div id=host>{}</div>", "<div></div>".repeat(24));
        let seed = crate::parse_html(&source);
        let run = |original| {
            let _mode = Mode::enter(original);
            let mut doc = seed.clone();
            LayoutEngine::new().layout(&mut doc, 400.0);
            (doc, WORK.with(Cell::get))
        };
        let (old, old_work) = run(true);
        let (new, new_work) = run(false);
        exact_tree(&new.root, &old.root);
        assert_eq!(old_work, [24, 0, 24], "{direction}: oracle executes discarded resolutions");
        assert_eq!(new_work, [24, 0, 0], "{direction}: predicate skips both font and box setup");
    }
}

fn fixture(direction: &str, wrap: &str) -> String {
    let row = direction.starts_with("row");
    let cross = if row { "height" } else { "width" };
    let items = ["auto", "24px", "50%", "min-content", "max-content", "calc(30% + 1em)"]
        .iter().enumerate().map(|(index, size)| format!(
            "<div class='item i{index}' style='{cross}:{size}'>\
             <span id=text{index}>office ffi words</span><div class=percent>child</div></div>"))
        .collect::<String>();
    format!("<style>body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
        #host{{display:flex;flex-direction:{direction};flex-wrap:{wrap};width:100%;height:180px;\
        align-items:stretch;align-content:stretch;gap:3px}}.item{{flex:0 1 60px;min-width:0;\
        padding:.25em 2%;border:1px solid black;background:#bde}}\
        .i0{{min-height:18px;max-height:75px;min-width:18px;max-width:150px}}\
        .i1{{box-sizing:border-box;margin:-1px 2px}}.i2{{margin-top:auto;margin-left:auto}}\
        .percent{{width:50%;height:50%;font-size:75%;background:#fda}}</style>\
        <div id=host>{items}</div>")
}

#[test]
fn flex_unused_stretch_box_geometry_carets_pixels_and_resize_match_original() {
    let _metrics = crate::layout::inline_layout::capture_font_metric_environment().install();
    for scale in [1.0, 2.0] {
        for direction in ["row", "row-reverse", "column", "column-reverse"] {
            for wrap in ["nowrap", "wrap", "wrap-reverse"] {
                let seed = crate::parse_html(&fixture(direction, wrap));
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut run = |original| {
                    let _mode = Mode::enter(original);
                    let mut doc = seed.clone();
                    doc.device_pixel_ratio = scale;
                    // Establish the viewport/DPR cascade before direct computed
                    // style mutations and the geometry-only resize sequence.
                    let engine = renderer.layout_engine();
                    engine.viewport_h = 260.0;
                    engine.scale = scale;
                    engine.layout(&mut doc, 360.0);
                    assert_eq!(crate::dom::query_selector(&doc.root, "#host").unwrap()
                        .used_display(), Display::Flex);
                    WORK.with(|work| work.set([0; 3]));
                    let mut snapshots = Vec::new();
                    for (width, font) in [(360.0, 16.0), (180.0, 19.0), (360.0, 16.0)] {
                        let text = doc.get_element_by_id("text0").unwrap();
                        Arc::make_mut(&mut doc.find_webcore_mut(text).unwrap().style).font.font_size = CssLength::Px(font);
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 260.0;
                        engine.scale = scale;
                        engine.layout_no_cascade(&mut doc, width);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (260.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240));
                        snapshots.push((doc.root.clone(), pixels.data().to_vec()));
                    }
                    (snapshots, WORK.with(Cell::get))
                };
                let (old, old_work) = run(true);
                let (new, new_work) = run(false);
                for (a, b) in new.iter().zip(&old) {
                    exact_tree(&a.0, &b.0);
                    assert_eq!(a.1, b.1, "DPR={scale}, {direction}, {wrap}");
                }
                assert_eq!(old_work[0], new_work[0]);
                assert_eq!(old_work[1], new_work[1]);
                assert_eq!(old_work[2], old_work[0]);
                assert_eq!(new_work[2], new_work[1]);
                assert!(new_work[2] < old_work[2], "exercise ineligible cross sizes");
            }
        }
    }
}

#[test]
fn flex_unused_stretch_box_wrap_reverse_keeps_definite_cross_end_position() {
    for direction in ["row", "column"] {
        let mut doc = crate::parse_html(&format!(
            "<style>body{{margin:0}}#host{{display:flex;flex-direction:{direction};\
             flex-wrap:wrap-reverse;align-items:stretch;width:120px;height:120px}}\
             #item{{flex:none;width:20px;height:20px}}</style><div id=host><div id=item></div></div>"));
        let _mode = Mode::enter(false);
        LayoutEngine::new().layout(&mut doc, 300.0);
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap().layout.content_rect;
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.content_rect;
        assert_eq!(item.w, 20.0);
        assert_eq!(item.h, 20.0);
        if direction == "row" { assert_eq!(item.bottom(), host.bottom()); }
        else { assert_eq!(item.right(), host.right()); }
        assert_eq!(WORK.with(Cell::get), [1, 0, 0]);
    }
}

#[test]
fn flex_unused_stretch_box_preserves_component_callback_order_and_query_lengths() {
    for direction in ["row", "column"] {
        let seed = crate::parse_html(&format!(
            "<style>body{{margin:0}}section{{container-type:inline-size;width:300px}}\
             #host{{display:flex;flex-direction:{direction};align-items:stretch;\
             width:100%;height:160px;font-size:125%}}widget{{display:block;flex:none;\
             padding:.5em 2cqw;border:1px solid}}#fixed{{width:70px;height:35px}}\
             #auto{{min-width:20px;max-width:120px;min-height:20px;max-height:100px}}\
             </style><section><div id=host><widget id=fixed></widget><widget id=auto></widget></div></section>"));
        let run = |original| {
            let _mode = Mode::enter(original);
            let mut doc = seed.clone();
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let capture = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("widget", Arc::new(move |node, width| {
                capture.lock().unwrap().push((node.node_id, width.to_bits()));
                (30.0, 20.0)
            }), Arc::new(|_, _, _, _, _, _, _| {}));
            for width in [360.0, 180.0, 360.0] {
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.layout(&mut doc, width);
            }
            let sequence = calls.lock().unwrap().clone();
            (doc, sequence, WORK.with(Cell::get))
        };
        let (old, old_calls, old_work) = run(true);
        let (new, new_calls, new_work) = run(false);
        exact_tree(&new.root, &old.root);
        assert!(!old_calls.is_empty());
        assert_eq!(new_calls, old_calls, "{direction}");
        assert_eq!(&new_work[..2], &old_work[..2]);
        assert_eq!(new_work[2], new_work[1]);
        assert!(new_work[2] < old_work[2]);
    }
}
