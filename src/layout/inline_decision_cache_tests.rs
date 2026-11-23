use super::*;
use super::super::*;

struct Baseline(bool);

impl Baseline {
    fn enter(disabled: bool) -> Self {
        Self(DISABLED.with(|flag| flag.replace(disabled)))
    }
}

impl Drop for Baseline {
    fn drop(&mut self) { DISABLED.with(|flag| flag.set(self.0)); }
}

fn reset() {
    CACHE.with(|cache| cache.borrow_mut().clear());
    WORK.with(|work| work.set([0; 2]));
}

fn fixture() -> WebCore {
    let mut root = WebCore::new("div");
    let mut style = ComputedStyle::default();
    style.box_.display = Display::Block;
    style.font.font_family = "Rune Cache Fixture".into();
    style.font.font_size = CssLength::Px(16.0);
    root.style = std::sync::Arc::new(style.clone());
    let mut span = WebCore::new("span");
    style.box_.display = Display::Inline;
    style.spacing.padding_left = CssLength::Px(3.0);
    style.spacing.padding_right = CssLength::Px(5.0);
    span.style = std::sync::Arc::new(style);
    span.text = "office ffi a\u{301} words and labels abc \u{05d0}\u{05d1} ".repeat(20);
    root.children.push(span);
    root
}

fn layout(root: &WebCore, fonts: &mut cosmic_text::FontSystem, width: f32,
    scale: f32, disabled: bool) -> (WebCore, [usize; 2]) {
    let _baseline = Baseline::enter(disabled);
    WORK.with(|work| work.set([0; 2]));
    let mut doc = crate::parse_html("");
    doc.root = root.clone();
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(fonts as *mut _);
    engine.scale = scale;
    engine.viewport_h = 1000.0;
    engine.layout_geometry(&mut doc, width, 16.0);
    (doc.root, WORK.with(|work| work.get()))
}

fn signature(node: &WebCore) -> Vec<String> {
    fn visit(node: &WebCore, output: &mut Vec<String>) {
        let l = &node.layout;
        output.push(format!("{:?}", (l.content_rect, l.padding_rect, l.border_rect,
            l.margin_rect, l.baseline, l.scroll_width, l.scroll_height,
            &l.box_fragments, &l.client_rect_publication,
            l.abs_static_x, l.abs_static_y, l.abs_static_x_is_right_edge)));
        output.push(format!("{:?}", l.line_cache));
        output.push(format!("{:?}", l.inline_runs));
        for child in node.effective_children() { visit(child, output); }
    }
    let mut output = Vec::new();
    visit(node, &mut output);
    output
}

#[test]
fn retained_decisions_skip_all_warm_steps_but_publish_current_geometry() {
    let mut fonts = cache_test_font_system(false);
    for scale in [1.0, 2.0] {
        reset();
        let root = fixture();
        let (first, cold_work) = layout(&root, &mut fonts, 130.0, scale, false);
        assert!(first.layout.line_cache.len() > 10);
        assert!(cold_work[1] >= first.layout.line_cache.len());
        let mut moved = root.clone();
        let style = std::sync::Arc::make_mut(&mut moved.style);
        style.spacing.margin_left = CssLength::Px(17.0);
        style.spacing.margin_top = CssLength::Px(23.0);
        style.box_.width = CssLength::Px(130.0);
        // Explicit width keeps the physical band unchanged while both axes move.
        let (expected, _) = layout(&moved, &mut fonts, 200.0, scale, true);
        let (actual, work) = layout(&moved, &mut fonts, 200.0, scale, false);
        assert_eq!(signature(&actual), signature(&expected));
        assert_eq!(work, [actual.layout.line_cache.len(), 0]);
        assert_ne!(actual.layout.line_cache[0].x, first.layout.line_cache[0].x);
        assert_ne!(actual.layout.line_cache[0].y, first.layout.line_cache[0].y);
        assert!(!actual.children[0].layout.box_fragments.is_empty());
    }
}

#[test]
fn retained_decisions_invalidate_exact_width_indent_clamp_fonts_and_source() {
    let mut fonts = cache_test_font_system(false);
    for mutation in 0..9 {
        reset();
        let root = fixture();
        layout(&root, &mut fonts, 140.0, 1.0, false);
        let mut changed = root.clone();
        let mut width = 140.0;
        match mutation {
            0 => width += 0.25,
            1 => std::sync::Arc::make_mut(&mut changed.style).text.text_indent = CssLength::Px(11.0),
            2 => {
                let style = std::sync::Arc::make_mut(&mut changed.style);
                style.box_.line_clamp = Some(2);
                style.rare_mut().overflow_continue = crate::types::OverflowContinue::Collapse;
            }
            3 => std::sync::Arc::make_mut(&mut changed.children[0].style).font.font_size = CssLength::Px(19.0),
            4 => changed.children[0].text.push_str(" new source"),
            5 => { fonts.db_mut().set_serif_family("Rune Cache Fixture"); clear_font_family_caches(); }
            6 => std::sync::Arc::make_mut(&mut changed.style).text.white_space = WhiteSpace::Nowrap,
            7 => std::sync::Arc::make_mut(&mut changed.children[0].style).text.hyphens = Hyphens::None,
            _ => std::sync::Arc::make_mut(&mut changed.children[0].style).text.word_break = WordBreak::KeepAll,
        }
        let (expected, _) = layout(&changed, &mut fonts, width, 1.0, true);
        let (actual, work) = layout(&changed, &mut fonts, width, 1.0, false);
        assert_eq!(signature(&actual), signature(&expected), "mutation {mutation}");
        assert_eq!(work[0], 0, "must reject stale decisions: mutation {mutation}");
        assert!(work[1] > 0);
        let (warm, work) = layout(&changed, &mut fonts, width, 1.0, false);
        assert_eq!(signature(&warm), signature(&expected));
        assert!(work[0] > 0);
        assert_eq!(work[1], 0);
    }
}

#[test]
fn retained_decisions_tabs_breaks_clone_edges_and_static_positions_match_full() {
    let mut fonts = cache_test_font_system(false);
    for rtl in [false, true] {
        reset();
        let mut root = fixture();
        let style = std::sync::Arc::make_mut(&mut root.style);
        style.text.direction = if rtl { Direction::RTL } else { Direction::LTR };
        style.text.text_indent = CssLength::Px(9.0);
        style.box_.height = CssLength::Px(400.0);
        style.layout.align_content = AlignContent::Center;
        let span = &mut root.children[0];
        let style = std::sync::Arc::make_mut(&mut span.style);
        style.text.direction = if rtl { Direction::RTL } else { Direction::LTR };
        style.text.white_space = WhiteSpace::PreWrap;
        style.rare_mut().box_decoration_break = BoxDecorationBreak::Clone;
        span.text = "a\tb c\n\nwords and labels\tend\n".repeat(3);
        let mut marker = WebCore::new("span");
        let mut style = ComputedStyle::default();
        style.box_.display = Display::InlineBlock;
        style.box_.position = Position::Absolute;
        style.box_.width = CssLength::Px(7.0);
        style.box_.height = CssLength::Px(9.0);
        marker.style = std::sync::Arc::new(style);
        root.children.insert(0, marker);
        let (expected, _) = layout(&root, &mut fonts, 190.0, 1.0, true);
        layout(&root, &mut fonts, 190.0, 1.0, false);
        let (actual, work) = layout(&root, &mut fonts, 190.0, 1.0, false);
        assert_eq!(signature(&actual), signature(&expected), "rtl={rtl}");
        assert!(work[0] > 0);
        assert_eq!(work[1], 0);
        assert!(actual.children[0].layout.abs_static_x.is_some());
    }
}

#[test]
fn retained_decisions_reject_floated_sources_and_atomic_children() {
    let mut fonts = cache_test_font_system(false);
    for floated in [false, true] {
        reset();
        let mut root = fixture();
        let mut child = WebCore::new("span");
        let mut style = ComputedStyle::default();
        style.box_.display = Display::InlineBlock;
        style.box_.width = CssLength::Px(30.0);
        style.box_.height = CssLength::Px(24.0);
        if floated { style.box_.float = Float::Left; }
        child.style = std::sync::Arc::new(style);
        root.children.insert(0, child);
        let (expected, _) = layout(&root, &mut fonts, 140.0, 1.0, true);
        layout(&root, &mut fonts, 140.0, 1.0, false);
        let (actual, work) = layout(&root, &mut fonts, 140.0, 1.0, false);
        assert_eq!(signature(&actual), signature(&expected));
        assert_eq!(work[0], 0);
        assert!(work[1] > 0);
    }
}

#[test]
fn retained_decisions_bound_storage_and_reject_unusable_keys() {
    reset();
    assert!(Key::new(0, 1, 100.0, 0.0, (8.0, 2.0), None).is_none());
    assert!(Key::new(1, MAX_ITEMS + 1, 100.0, 0.0, (8.0, 2.0), None).is_none());
    assert!(Key::new(1, 1, f32::NAN, 0.0, (8.0, 2.0), None).is_none());
    for source in 1..=MAX_PARAGRAPHS + 3 {
        let mut pass = Pass::new(Key::new(source as u64, 1, 100.0, 0.0, (8.0, 2.0), None));
        let before = StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true };
        let after = StepState { item_index: 1, ..before };
        pass.record(before, after, 0.0, &StepOutcome::End, &StepScratch::default());
        pass.finish();
    }
    assert_eq!(CACHE.with(|cache| cache.borrow().len()), MAX_PARAGRAPHS);
    assert!(Pass::new(Key::new(1, 1, 100.0, 0.0, (8.0, 2.0), None)).retained.is_none());
}

#[test]
fn retained_decisions_admit_empty_parent_context_but_reject_initial_exclusions() {
    let mut fonts = cache_test_font_system(false);
    for occupied in [false, true] {
        reset();
        let root = fixture();
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        let run = |disabled| {
            let _baseline = Baseline::enter(disabled);
            WORK.with(|work| work.set([0; 2]));
            let mut node = root.clone();
            let mut floats = FloatContext::default();
            if occupied {
                let prepared = crate::layout::PreparedFloat::new(&engine, 16.0,
                    40.0, 60.0, FloatSide::Left, "none", 0.0, None);
                floats.place_prepared_float_in(0.0, 0.0, 140.0, prepared);
            }
            engine.layout_box_with_fc(&mut node,
                &Constraints::new(140.0, 0.0, 0.0, 16.0, 16.0), Some(&mut floats));
            (signature(&node), WORK.with(|work| work.get()), floats.floats.len())
        };
        let expected = run(true);
        run(false);
        let actual = run(false);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.2, usize::from(occupied));
        if occupied {
            assert_eq!(actual.1[0], 0);
            assert!(actual.1[1] > 0);
        } else {
            assert!(actual.1[0] > 0);
            assert_eq!(actual.1[1], 0);
        }
    }
}

#[test]
fn retained_decisions_keep_positioned_host_measurement_callbacks() {
    let mut fonts = cache_test_font_system(false);
    reset();
    let mut root = fixture();
    let mut probe = WebCore::new("decision-probe");
    let mut style = ComputedStyle::default();
    style.box_.display = Display::InlineBlock;
    style.box_.position = Position::Absolute;
    probe.style = std::sync::Arc::new(style);
    root.children.push(probe);
    let mut run = |disabled| {
        let _baseline = Baseline::enter(disabled);
        WORK.with(|work| work.set([0; 2]));
        let mut doc = crate::parse_html("");
        doc.root = root.clone();
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        engine.viewport_h = 1000.0;
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = calls.clone();
        engine.component_registry.register("decision-probe",
            std::sync::Arc::new(move |node, width| {
                observed.lock().unwrap().push((node.tag.clone(), width.to_bits()));
                (18.0, 12.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        engine.layout_geometry(&mut doc, 150.0, 16.0);
        let sequence = calls.lock().unwrap().clone();
        (signature(&doc.root), sequence, WORK.with(|work| work.get()))
    };
    let expected = run(true);
    run(false);
    let actual = run(false);
    assert!(!actual.1.is_empty(), "must observe real host measurements");
    assert_eq!(actual.0, expected.0);
    assert_eq!(actual.1, expected.1);
    // Callback-bearing passes may deliberately have non-reusable font scopes.
    // Whether admitted or not, the measurement sequence must remain identical.
}
