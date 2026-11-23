//! Float-aware line planning, forced groups and clamp-first balancing.

use super::*;

fn atoms(prefix: &str, widths: &[usize], tall_first: bool) -> String {
    widths.iter().enumerate().map(|(index, width)| format!(
        "<span id='{prefix}{index}' class=atom style='width:{width}px;{}'>A</span>",
        if tall_first && index == 0 { "height:40px" } else { "" },
    )).collect()
}

fn layout(contents: &str, wrap: &str, direction: &str, white_space: &str,
    float: Option<(&str, usize)>) -> crate::Document {
    layout_with_css(contents, wrap, direction, white_space, float, "")
}

fn layout_with_css(contents: &str, wrap: &str, direction: &str, white_space: &str,
    float: Option<(&str, usize)>, extra: &str) -> crate::Document {
    let float = float.map_or_else(String::new, |(side, height)| format!(
        "<span id=obstacle style='float:{side};width:120px;height:{height}px'></span>"));
    let source = format!("<!doctype html><style>\
        body{{margin:0}}#host{{display:flow-root;width:300px;direction:{direction};\
        font:16px/20px 'Rune Cache Fixture';white-space:{white_space};text-wrap:{wrap}}}\
        .atom{{display:inline-block;height:20px;vertical-align:top;background:#357;\
        color:white;margin:0;padding:0;border:0}}{extra}\
        </style><div id=host>{float}{contents}</div>");
    let mut renderer = crate::Renderer::from_font_system(
        inline_layout::cache_test_font_system(false));
    renderer.load_html_vp(&source, 400.0, 800.0)
}

fn host(doc: &crate::Document) -> &crate::types::WebCore {
    crate::dom::query_selector(&doc.root, "#host").unwrap()
}

fn widths(doc: &crate::Document) -> Vec<f32> {
    let lines = &host(doc).layout.line_cache;
    assert!(!lines.is_empty(), "fixture must publish actual line boxes");
    assert!(lines.iter().all(|line| line.width > 0.0 && line.height > 0.0));
    lines.iter().map(|line| line.width).collect()
}

fn assert_widths(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len(), "actual widths: {actual:?}");
    for (actual, expected) in actual.iter().zip(expected) {
        assert!((actual - expected).abs() < 0.1,
            "actual width {actual} differs from expected {expected}");
    }
}

// CSS Text 4 #text-wrap-style: forced-break groups are balanced separately.
// Fixed atom advances avoid depending on installed fonts or heuristic text widths.
#[test]
fn balance_forced_groups_match_independent_balancing_ltr_and_rtl() {
    for direction in ["ltr", "rtl"] {
        for (separator, white_space) in [("<br>", "normal"), ("\n", "pre-line")] {
            for reverse in [false, true] {
                let (first_count, second_count) = if reverse { (6, 8) } else { (8, 6) };
                let first = atoms("a", &vec![60; first_count], false);
                let second = atoms("b", &vec![60; second_count], false);
                let first_reference = layout(&first, "balance", direction, white_space, None);
                let second_reference = layout(&second, "balance", direction, white_space, None);
                let expected_first = if first_count == 8 { [240.0; 2] } else { [180.0; 2] };
                let expected_second = if second_count == 8 { [240.0; 2] } else { [180.0; 2] };
                assert_widths(&widths(&first_reference), &expected_first);
                assert_widths(&widths(&second_reference), &expected_second);
                let contents = format!("{first}{separator}{second}");
                let auto = layout(&contents, "wrap", direction, white_space, None);
                let balanced = layout(&contents, "balance", direction, white_space, None);
                assert_eq!(host(&auto).layout.line_cache.len(), 4);
                assert_eq!(host(&balanced).layout.line_cache.len(), 4,
                    "balancing must retain the four auto lines");
                let expected: Vec<_> = expected_first.into_iter().chain(expected_second).collect();
                assert_widths(&widths(&balanced), &expected);
                assert_ne!(widths(&auto), widths(&balanced),
                    "the fixture must exercise real rebalancing");
            }
        }
    }
}

// CSS Text 4 permits the bounded balancer to use auto above ten lines.
#[test]
fn balance_above_ten_auto_lines_preserves_baseline_with_rebalanceable_tail() {
    for direction in ["ltr", "rtl"] {
        let tail = atoms("b", &[60; 8], false);
        let short_auto = layout(&tail, "wrap", direction, "normal", None);
        let short_balanced = layout(&tail, "balance", direction, "normal", None);
        assert_widths(&widths(&short_auto), &[300.0, 180.0]);
        assert_widths(&widths(&short_balanced), &[240.0, 240.0]);

        let contents = format!("{}{tail}", atoms("a", &[55; 50], false));
        let auto = layout(&contents, "wrap", direction, "normal", None);
        let balanced = layout(&contents, "balance", direction, "normal", None);
        let mut expected = vec![275.0; 10];
        expected.extend([300.0, 180.0]);
        assert_widths(&widths(&auto), &expected);
        assert_widths(&widths(&balanced), &expected);
        let signature = |doc: &crate::Document| host(doc).layout.line_cache.iter()
            .map(|line| (line.x, line.y, line.width, line.height)).collect::<Vec<_>>();
        assert_eq!(signature(&balanced), signature(&auto),
            "the >10-line fallback must preserve placement, not merely line count");
    }
}

#[test]
fn balance_clamps_the_auto_source_prefix_before_choosing_breaks() {
    for direction in ["ltr", "rtl"] {
        let contents = format!("{}{}", atoms("a", &[60; 8], false), atoms("tail", &[300], false));
        let auto = layout_with_css(&contents, "wrap", direction, "normal", None,
            "#host{line-clamp:2}");
        let balanced = layout_with_css(&contents, "balance", direction, "normal", None,
            "#host{line-clamp:2}");
        assert_widths(&widths(&auto), &[300.0, 180.0]);
        assert_widths(&widths(&balanced), &[240.0, 240.0]);
        assert!(host(&auto).layout.line_cache[1].has_clamped_continuation);
        assert!(host(&balanced).layout.line_cache[1].has_clamped_continuation);
        for index in 0..8 {
            let atom = node(&balanced, &format!("a{index}")).layout.border_rect;
            assert_close(atom.y, if index < 4 { 0.0 } else { 20.0 });
        }
    }
}

fn assert_float_line_count(tall_first: bool) {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let contents = atoms("a", &[60; 8], tall_first);
            let float_height = if tall_first { 40 } else { 20 };
            let auto = layout(&contents, "wrap", direction, "normal", Some((side, float_height)));
            let balanced = layout(&contents, "balance", direction, "normal", Some((side, float_height)));
            assert_widths(&widths(&auto), &[180.0, 300.0]);
            let auto_lines = &host(&auto).layout.line_cache;
            assert!((auto_lines[0].height - float_height as f32).abs() < 0.1);
            assert!((auto_lines[1].height - 20.0).abs() < 0.1);
            assert_eq!(host(&balanced).layout.line_cache.len(), 2,
                "{direction}/{side}: balance must preserve the two float-aware auto lines");
            for doc in [&auto, &balanced] {
                let obstacle = crate::dom::query_selector(&doc.root, "#obstacle")
                    .unwrap().layout.border_rect;
                for index in 0..8 {
                    let selector = format!("#a{index}");
                    let atom = crate::dom::query_selector(&doc.root, &selector)
                        .unwrap().layout.border_rect;
                    assert!(atom.w > 0.0 && atom.h > 0.0);
                    if atom.y < obstacle.bottom() - 0.01 && atom.bottom() > obstacle.y + 0.01 {
                        assert!(atom.right() <= obstacle.x + 0.1 || atom.x >= obstacle.right() - 0.1,
                            "{direction}/{side}: atom {index} overlaps the float");
                    }
                }
            }
        }
    }
}

// Known open defect: a full-width prepass chooses 240px before the float is
// placed, producing 3+4+1 atoms instead of the float-aware auto result 3+5.
#[test]
fn balance_preserves_float_aware_auto_line_count_left_right_and_rtl() {
    assert_float_line_count(false);
}

#[test]
fn balance_float_bands_follow_variable_used_line_heights() {
    assert_float_line_count(true);
}

fn node<'a>(doc: &'a crate::Document, id: &str) -> &'a WebCore {
    doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.1, "actual={actual}, expected={expected}");
}

fn assert_atom_geometry(actual: &crate::Document, expected: &crate::Document,
    prefix: &str, count: usize) {
    for index in 0..count {
        let id = format!("{prefix}{index}");
        let a = node(actual, &id).layout.border_rect;
        let b = node(expected, &id).layout.border_rect;
        assert!(a.w > 0.0 && a.h > 0.0 && b.w > 0.0 && b.h > 0.0);
        for (a, b) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
            assert_close(a, b);
        }
    }
}

#[test]
fn balance_mid_line_float_matches_equivalent_leading_float() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let all = atoms("a", &[60; 8], false);
            let first = atoms("a", &[60], false);
            let rest: String = (1..8).map(|index| format!(
                "<span id=a{index} class=atom style='width:60px'>A</span>")).collect();
            let middle = format!("{first}<span id=obstacle style='float:{side};width:120px;height:20px'></span>{rest}");
            for wrap in ["wrap", "balance"] {
                let reference = layout(&all, wrap, direction, "normal", Some((side, 20)));
                let actual = layout(&middle, wrap, direction, "normal", None);
                // Both bands are completely filled: 3 atoms beside the float,
                // 5 below it. This is an exact placement oracle, not just count.
                assert_widths(&widths(&reference), &[180.0, 300.0]);
                assert_widths(&widths(&actual), &[180.0, 300.0]);
                assert_atom_geometry(&actual, &reference, "a", 8);
                assert_eq!(node(&actual, "obstacle").layout.border_rect,
                    node(&reference, "obstacle").layout.border_rect);
            }
        }
    }
}

#[test]
fn balance_forced_groups_keep_float_band_then_rebalance_clear_group() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            for (separator, white_space) in [("<br>", "normal"), ("\n", "pre-line")] {
                let contents = format!("{}{separator}{}",
                    atoms("a", &[60; 8], false), atoms("b", &[60; 6], false));
                let auto = layout(&contents, "wrap", direction, white_space, Some((side, 20)));
                let balanced = layout(&contents, "balance", direction, white_space, Some((side, 20)));
                assert_widths(&widths(&auto), &[180.0, 300.0, 300.0, 60.0]);
                assert_widths(&widths(&balanced), &[180.0, 300.0, 180.0, 180.0]);
                assert_atom_geometry(&balanced, &auto, "a", 8);
                let reference = layout(&atoms("b", &[60; 6], false), "balance",
                    direction, white_space, None);
                for index in 0..6 {
                    let id = format!("b{index}");
                    let actual = node(&balanced, &id).layout.border_rect;
                    let expected = node(&reference, &id).layout.border_rect;
                    assert_close(actual.x, expected.x);
                    assert_close(actual.y, expected.y + 40.0);
                }
            }
        }
    }
}

#[test]
fn balance_float_groups_apply_positive_and_negative_indent_once() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            for indent in [-60, 60] {
                let contents = format!("{}<br>{}", atoms("a", &[60; 8], false),
                    atoms("b", &[60], false));
                let extra = format!("#host{{text-indent:{indent}px}}");
                let auto = layout_with_css(&contents, "wrap", direction, "normal",
                    Some((side, 20)), &extra);
                let expected_count = if indent > 0 { 4 } else { 3 };
                assert_eq!(widths(&auto).len(), expected_count);
                let balanced = layout_with_css(&contents, "balance", direction, "normal",
                    Some((side, 20)), &extra);
                assert_eq!(widths(&balanced).len(), expected_count,
                    "{direction}/{side}/{indent}: preserve the <=5 auto line count");
                for doc in [&auto, &balanced] {
                    let initial_exclusion = if (direction == "ltr" && side == "left")
                        || (direction == "rtl" && side == "right") { 120.0 } else { 0.0 };
                    let first = node(doc, "a0").layout.border_rect;
                    let after_break = node(doc, "b0").layout.border_rect;
                    if direction == "ltr" {
                        assert_close(first.x, initial_exclusion + indent as f32);
                        assert_close(after_break.x, 0.0);
                    } else {
                        assert_close(first.right(), 300.0 - initial_exclusion - indent as f32);
                        assert_close(after_break.right(), 300.0);
                    }
                }
            }
        }
    }
}

#[test]
fn balance_float_trials_use_tall_inline_line_height_not_font_size_estimate() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let calibration = layout("W", "wrap", direction, "normal", None);
            let letter_width = widths(&calibration)[0];
            assert!(letter_width > 0.0 && letter_width < 60.0);
            let contents = format!("<span id=tall style='line-height:60px'>W</span>{}",
                atoms("a", &[60; 7], false));
            for wrap in ["wrap", "balance"] {
                let doc = layout(&contents, wrap, direction, "normal", Some((side, 40)));
                assert_widths(&widths(&doc), &[letter_width + 120.0, 300.0]);
                let lines = &host(&doc).layout.line_cache;
                assert_close(lines[0].height, 60.0);
                assert_close(lines[1].height, 20.0);
                assert_close(lines[1].y - lines[0].y, 60.0);
                assert_close(node(&doc, "a2").layout.border_rect.y, lines[1].y);
            }
        }
    }
}

#[test]
fn balance_inset_shape_matches_independent_narrow_float_exclusion() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let inset = if side == "left" { "0 60px 0 0" } else { "0 0 0 60px" };
            let contents = atoms("a", &[60; 9], false);
            for wrap in ["wrap", "balance"] {
                let shaped = layout_with_css(&contents, wrap, direction, "normal", Some((side, 20)),
                    &format!("#obstacle{{shape-outside:inset({inset})}}"));
                let reference = layout_with_css(&contents, wrap, direction, "normal", Some((side, 20)),
                    "#obstacle{width:60px!important}");
                assert_close(node(&shaped, "obstacle").layout.border_rect.w, 120.0);
                assert_close(node(&reference, "obstacle").layout.border_rect.w, 60.0);
                assert_widths(&widths(&reference), &[240.0, 300.0]);
                assert_widths(&widths(&shaped), &[240.0, 300.0]);
                assert_atom_geometry(&shaped, &reference, "a", 9);
            }
        }
    }
}

#[test]
fn balance_float_continuations_reserve_both_cloned_padding_edges() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let contents = format!("<span id=owner style='box-decoration-break:clone;padding:0 10px'>{}</span>",
                atoms("a", &[60; 8], false));
            for wrap in ["wrap", "balance"] {
                let doc = layout(&contents, wrap, direction, "normal", Some((side, 20)));
                let line_widths = widths(&doc);
                assert_eq!(line_widths.len(), 3, "edges prevent the unpadded 3+5 two-line fit");
                let fragments = doc.get_client_rects(doc.get_element_by_id("owner").unwrap());
                assert_eq!(fragments.len(), 3, "one real cloned owner fragment per line");
                let mut seen = 0;
                for (line, fragment) in host(&doc).layout.line_cache.iter().zip(fragments) {
                    let row: Vec<_> = (0..8).map(|index| node(&doc, &format!("a{index}")).layout.border_rect)
                        .filter(|rect| (rect.y - line.y).abs() < 0.1).collect();
                    assert!(!row.is_empty());
                    seen += row.len();
                    let left = row.iter().map(|rect| rect.x).fold(f32::INFINITY, f32::min);
                    let right = row.iter().map(|rect| rect.right()).fold(f32::NEG_INFINITY, f32::max);
                    assert_close(line.width, row.len() as f32 * 60.0 + 20.0);
                    assert_close(fragment.x, left - 10.0);
                    assert_close(fragment.right(), right + 10.0);
                }
                assert_eq!(seen, 8, "each authored atom must occupy exactly one committed row");
            }
        }
    }
}

#[test]
fn balance_tabs_use_float_origin_then_reset_after_forced_break() {
    for direction in ["ltr", "rtl"] {
        for side in ["left", "right"] {
            let row = |suffix| format!("<span id=lead{suffix} class=atom style='width:10px'>A</span>\t\
                <span id=target{suffix} class=atom style='width:10px'>B</span>");
            let contents = format!("{}<br>{}", row(0), row(1));
            let inline_start_float = (direction == "ltr" && side == "left")
                || (direction == "rtl" && side == "right");
            for wrap in ["wrap", "balance"] {
                let doc = layout_with_css(&contents, wrap, direction, "pre-wrap", Some((side, 20)),
                    "#host{tab-size:40px}#obstacle{width:110px!important}");
                assert_widths(&widths(&doc), &[if inline_start_float { 60.0 } else { 50.0 }, 50.0]);
                for (suffix, distance) in [(0, if inline_start_float { 160.0 } else { 40.0 }), (1, 40.0)] {
                    let target = node(&doc, &format!("target{suffix}")).layout.border_rect;
                    assert_close(target.x, if direction == "ltr" { distance } else { 300.0 - distance - 10.0 });
                }
            }
        }
    }
}

/// css-text-4 §5.2: balancing picks among soft wrap opportunities; a
/// narrowed candidate must not take an `overflow-wrap: break-word` emergency
/// break inside a word that fits the real line (WPT
/// `text-wrap-balance-overflow-001`: "CONTROLLIN / G YOUR BU" evened the
/// lines, where "CONTROLLING / YOUR BU" is the only acceptable plan).
#[test]
fn balance_never_adds_emergency_breaks_inside_words_that_fit() {
    let css = "#host{width:15ch;font-family:monospace;overflow-wrap:break-word}";
    let lines = |wrap: &str| {
        let doc = layout_with_css("CONTROLLING YOUR BU", wrap, "ltr", "normal", None, css);
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        host.layout.line_cache.iter().map(|line| line.width).collect::<Vec<_>>()
    };
    let auto = lines("auto");
    assert_eq!(auto.len(), 2, "{auto:?}");
    assert!(auto[0] > auto[1], "the first line holds the long word: {auto:?}");
    assert_eq!(lines("balance"), auto);
}
