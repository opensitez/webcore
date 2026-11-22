//! Test-only child of display_list_builder; parent coordinates registration.

use super::*;

const LABELS: [(&str, &str); 4] = [
    ("\u{05d0}\u{05d1}", "\u{05d2}\u{05d3}"),
    ("AB", "CD"),
    ("AB", "\u{05d0}\u{05d1}"),
    ("\u{05d0}\u{05d1}", "CD"),
];

fn fixture(direction: &str, whitespace: &str, size: &str, before: &str,
    separator: &str, after: &str, scale: f32) -> (crate::Renderer, crate::Document) {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let html = format!("<!doctype html><style>html{{scrollbar-width:none}}\
        body{{margin:24px;font:16px/24px 'Rune Cache Fixture'}}\
        #host{{width:240px;direction:{direction};white-space:{whitespace};tab-size:{size}}}\
        </style><div id=host><span id=before>{before}</span>{separator}<span id=after>{after}</span></div>");
    let mut doc = renderer.load_html_vp(&html, 420.0, 300.0);
    doc.device_pixel_ratio = scale;
    let engine = renderer.layout_engine();
    engine.scale = scale;
    engine.viewport_h = 300.0;
    engine.layout(&mut doc, 420.0);
    doc.rebuild_node_index();
    (renderer, doc)
}

fn paint(renderer: &mut crate::Renderer, doc: &crate::Document) -> DisplayList {
    build_display_list_full_with_font_system(&doc.root, 420.0, 300.0,
        0.0, 0.0, 0, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _))
}

fn assert_no_literal_tabs(list: &DisplayList, context: &str) {
    for command in &list.commands {
        if let PaintCmd::Text { text, .. } = command {
            assert!(!text.contains('\t'), "{context}: paint must not reshape a literal TAB: {text:?}");
        }
    }
}

fn assert_owner_paint(fonts: &mut cosmic_text::FontSystem, doc: &crate::Document,
    list: &DisplayList, id: &str, expected: &str, scale: f32, context: &str) {
    let rects = doc.get_client_rects(doc.get_element_by_id(id).unwrap());
    assert_eq!(rects.len(), 1, "{context}/{id}: a single unwrapped word has one CSSOM box");
    let owner = rects[0];
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut total_width = 0.0;
    let mut painted = Vec::new();
    let mut commands = 0;
    for command in &list.commands {
        let PaintCmd::Text { text, x, font_size, font_family,
            font_weight, font_style, font_stretch, font_features, letter_spacing, word_spacing, .. } = command
            else { continue; };
        // Fixture words use disjoint characters, so glyph text identifies the
        // owner without introducing style differences that split shaping runs.
        if text.is_empty() || !expected.contains(text.as_str()) { continue; }
        assert_eq!((*letter_spacing, *word_spacing), (0.0, 0.0));
        let style = match *font_style {
            1 => cosmic_text::Style::Italic,
            2 => cosmic_text::Style::Oblique,
            _ => cosmic_text::Style::Normal,
        };
        let width = crate::layout::inline_layout::measure_text_width_fs_attrs_features(
            fonts, text, *font_size, cosmic_text::Weight(*font_weight), style, scale, font_family,
            crate::layout::inline_layout::stretch_from_percent(*font_stretch), font_features.as_deref(), None);
        assert!(*x >= owner.x - 0.05 && *x + width <= owner.right() + 0.05,
            "{context}/{id}: painted {text:?} at {x}..{} escapes CSSOM {owner:?}", *x + width);
        min_x = min_x.min(*x);
        max_x = max_x.max(*x + width);
        total_width += width;
        painted.extend(text.chars());
        commands += 1;
    }
    assert!(commands > 0, "{context}/{id}: owner glyphs must actually be painted");
    painted.sort_unstable();
    let mut expected_chars: Vec<_> = expected.chars().collect();
    expected_chars.sort_unstable();
    assert_eq!(painted, expected_chars, "{context}/{id}: paint every source glyph exactly once");
    assert!((min_x - owner.x).abs() < 0.05 && (max_x - owner.right()).abs() < 0.05,
        "{context}/{id}: painted extent {min_x}..{max_x} must match CSSOM {owner:?}");
    assert!((total_width - owner.w).abs() < 0.05,
        "{context}/{id}: measured glyph advance {total_width} must match owner width {}", owner.w);
}

fn text_signature(list: &DisplayList) -> Vec<String> {
    list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, x, y, color, font_size, font_family, font_weight,
            font_style, font_stretch, letter_spacing, word_spacing, .. } => Some(format!("{:?}",
                (text, x, y, color, font_size, font_family, font_weight, font_style,
                    font_stretch, letter_spacing, word_spacing))),
        _ => None,
    }).collect()
}

#[test]
fn preserved_tab_glyph_origins_and_measured_extents_match_cssom_owners() {
    for direction in ["rtl", "ltr"] {
        for (before, after) in LABELS {
            for size in ["4", "40px", "0"] {
                for scale in [1.0, 2.0] {
                    let context = format!("{direction}/{before:?}/{after:?}/tab-size={size}/scale={scale}");
                    let (mut renderer, doc) = fixture(direction, "pre", size, before, "&#9;", after, scale);
                    let list = paint(&mut renderer, &doc);
                    assert_no_literal_tabs(&list, &context);
                    assert_owner_paint(&mut renderer.font_system, &doc, &list, "before", before, scale, &context);
                    assert_owner_paint(&mut renderer.font_system, &doc, &list, "after", after, scale, &context);
                }
            }
        }
    }
}

#[test]
fn collapsed_tab_paint_matches_space_in_normal_and_nowrap() {
    for direction in ["rtl", "ltr"] {
        for whitespace in ["normal", "nowrap"] {
            for (before, after) in LABELS {
                for size in ["4", "40px", "0"] {
                    let context = format!("{direction}/{whitespace}/{before:?}/{after:?}/tab-size={size}");
                    let (mut renderer, actual) = fixture(direction, whitespace, size, before, "&#9;", after, 1.0);
                    let (mut control_renderer, control) = fixture(direction, whitespace, size, before, " ", after, 1.0);
                    let list = paint(&mut renderer, &actual);
                    let control_list = paint(&mut control_renderer, &control);
                    assert_no_literal_tabs(&list, &context);
                    assert_no_literal_tabs(&control_list, &context);
                    let actual_text = text_signature(&list);
                    assert!(!actual_text.is_empty(), "{context}: control must actually paint text");
                    assert_eq!(actual_text, text_signature(&control_list),
                        "{context}: collapsed TAB and SPACE must paint identically");
                    // Collapsed text may legitimately share one paint command
                    // across owners; do not require an artificial chunk split.
                    for id in ["before", "after"] {
                        assert_eq!(actual.get_client_rects(actual.get_element_by_id(id).unwrap()),
                            control.get_client_rects(control.get_element_by_id(id).unwrap()), "{context}/{id}");
                    }
                }
            }
        }
    }
}
