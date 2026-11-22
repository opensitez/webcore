//! Register as a test-only child of display_list_builder after coordination.

use super::*;

const ATOM: Color = Color::rgba(17, 153, 85, 255);

fn fixture(contents: &str, overflow: &str) -> crate::Document {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    renderer.load_html_vp(&format!(
        "<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}\
        #host{{width:100px;white-space:nowrap;overflow:hidden;text-overflow:{overflow}}}\
        .atom{{display:inline-block;width:20px;height:12px;background:rgb(17,153,85)}}\
        </style><div id=host>{contents}</div>"), 400.0, 300.0)
}

fn host(node: &mut WebCore) -> &mut WebCore {
    fn find(node: &mut WebCore) -> Option<&mut WebCore> {
        if node.attributes.get("id").is_some_and(|id| id == "host") { return Some(node); }
        node.children.iter_mut().find_map(find)
    }
    find(node).expect("host")
}

fn atom_clips(list: &DisplayList) -> Vec<Vec<Rect>> {
    let mut clips = Vec::new();
    let mut atoms = Vec::new();
    for command in &list.commands {
        match command {
            PaintCmd::PushClip { rect, .. } => clips.push(*rect),
            PaintCmd::PopClip => { clips.pop().expect("balanced clip"); }
            PaintCmd::FillRect { color, .. } if *color == ATOM => atoms.push(clips.clone()),
            _ => {}
        }
    }
    assert!(clips.is_empty());
    atoms
}

fn paint(doc: &crate::Document) -> DisplayList {
    build_display_list(&doc.root, 400.0, 300.0)
}

#[test]
fn atomic_single_value_overflow_hides_crossing_boxes_and_marks_atom_only_lines() {
    for marker in ["ellipsis", "'>>>>'"] {
        let fits = fixture("ab<span class=atom></span>abcdefghijklmnop", marker);
        let crossing = fixture("abcdefghi<span class=atom></span>abcdefghijklmnop", marker);
        assert_eq!(atom_clips(&paint(&fits)).len(), 1, "{marker}: fitting atom");
        assert!(atom_clips(&paint(&crossing)).is_empty(), "{marker}: crossing atom");
        let only = fixture("<span class=atom style='width:99px'></span><span class=atom></span>", marker);
        let list = paint(&only);
        let atoms = atom_clips(&list);
        assert_eq!(atoms.len(), 1, "{marker}: only the first atom may remain");
        assert!(atoms[0].iter().any(|clip| clip.w == 100.0),
            "{marker}: first atomic inline clips at the container, not the marker budget");
        let expected = if marker == "ellipsis" { "…" } else { ">>>>" };
        assert_eq!(list.commands.iter().filter(|command|
            matches!(command, PaintCmd::Text { text, .. } if text == expected)).count(), 1,
            "{marker}: atom-only line must emit exactly one marker");
        assert!(list.commands.iter().any(|command|
            matches!(command, PaintCmd::Text { text, x, .. } if text == expected && (*x - 99.0).abs() < 0.1)),
            "{marker}: the marker follows the first atom, even when the marker is clipped");
    }
}

#[test]
fn streamed_text_overflow_strut_updates_when_tall_inline_keeps_line_geometry() {
    const INITIAL: &str = "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        #host{width:100px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
        .tall{font-size:50px;line-height:60px}</style><div id=host>\
        ab<span class=tall>cdefghijklmnop</span><br>\
        ab<span class=tall>cdefghijklmnop</span><br>\
        ab<span class=tall>cdefghijklmnop</span></div>";
    const UPDATE: &str = "<style>#host{font-size:12px}</style>";
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut frame = crate::EngineFrame::empty(400.0, 300.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.start_streaming("https://example.test/strut");
    frame.feed_html_chunk(INITIAL.as_bytes());
    frame.update_frame();
    let id = frame.doc.get_element_by_id("host").unwrap();
    let before = host(&mut frame.doc.root).layout.line_cache.clone();
    assert_eq!(before.len(), 3);
    frame.feed_html_chunk(UPDATE.as_bytes());
    frame.update_frame();
    assert_eq!(frame.doc.get_element_by_id("host"), Some(id));
    let after = host(&mut frame.doc.root).layout.line_cache.clone();
    assert_eq!(after.len(), before.len());
    for (old, new) in before.iter().zip(&after) {
        assert_eq!((old.height, old.ascent, old.descent), (new.height, new.ascent, new.descent),
            "tall inlines must keep the shared line geometry unchanged");
        assert_ne!(old.strut, new.strut, "the block strut must still refresh");
    }
    let mut cold = renderer.load_html_vp(&format!("{INITIAL}{UPDATE}"), 400.0, 300.0);
    let cold_lines = &host(&mut cold.root).layout.line_cache;
    assert_eq!(after.iter().map(|l| (l.y, l.height, l.ascent, l.strut)).collect::<Vec<_>>(),
        cold_lines.iter().map(|l| (l.y, l.height, l.ascent, l.strut)).collect::<Vec<_>>());
    let marker_positions = |doc: &crate::Document| paint(doc).commands.into_iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, y, line_height, .. } if text == "…" => Some((y, line_height)),
        _ => None,
    }).collect::<Vec<_>>();
    let warm_markers = marker_positions(&frame.doc);
    assert_eq!(warm_markers.len(), 3);
    assert_eq!(warm_markers, marker_positions(&cold));
}

#[test]
fn text_overflow_marker_uses_retained_block_strut_baseline_with_tall_inlines() {
    let mut control = fixture("abcdefghijklmnopqrstuv", "ellipsis");
    let control = host(&mut control.root).layout.line_cache[0].clone();
    for contents in [
        "abcd<span style='font-size:40px'>efghijklmnop</span>",
        "<span style='font-size:40px'>abcdefghijklmnop</span>",
        "<span class=atom style='width:150px;height:60px'></span><span class=atom></span>",
        "ab<span class=atom style='height:60px'></span>abcdefghijklmnop",
    ] {
        let mut doc = fixture(contents, "ellipsis");
        let line = host(&mut doc.root).layout.line_cache[0].clone();
        assert!(line.ascent > control.ascent, "fixture must move the line baseline");
        let list = paint(&doc);
        let markers: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, y, line_height, .. } if text == "…" => Some((*y, *line_height)),
            _ => None,
        }).collect();
        assert_eq!(markers.len(), 1, "{contents}: paint exactly one marker");
        let (y, height) = markers[0];
        assert!((y - (line.y + line.ascent - control.ascent)).abs() < 0.01,
            "{contents}: marker y={y} must use the shared line baseline, not line top {}", line.y);
        assert_eq!(height, control.height, "marker keeps the block's own line height");
    }
}

#[test]
fn single_value_text_overflow_keeps_partially_visible_glyph_at_plain_clip_edge() {
    let mut doc = fixture("abcdefghijklmnopqrstuv", "ellipsis");
    host(&mut doc.root).layout.scroll_left = 5.0;
    let list = paint(&doc);
    assert!(list.commands.iter().any(|cmd|
        matches!(cmd, PaintCmd::Text { text, x, .. } if text.starts_with('a') && *x < 0.0)),
        "a plain clip edge may bisect a glyph; only the marker edge hides whole clusters");
}

#[test]
fn single_value_overflow_does_not_readd_marker_after_scrolling_to_line_end() {
    let mut doc = fixture("abcdefghijklmnopqrstuv", "ellipsis");
    let owner = host(&mut doc.root);
    let line = &owner.layout.line_cache[0];
    owner.layout.scroll_left = line.x + line.width - owner.layout.content_rect.right();
    let list = paint(&doc);
    assert!(!list.commands.iter().any(|cmd|
        matches!(cmd, PaintCmd::Text { text, .. } if text.contains('…'))),
        "the line's end is visible; the retired per-chunk path must not add a marker");
}

#[test]
fn single_value_overflow_marker_uses_block_paint_not_the_last_styled_run() {
    let doc = fixture("abcd<span style='color:red;font-weight:bold;font-size:24px'>efghijklmnop</span>", "ellipsis");
    let owner = doc.get_element_by_id("host").unwrap();
    let owner = doc.find_webcore(owner).unwrap();
    let list = paint(&doc);
    let markers: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, font_size, font_weight, color, .. } if text == "…" =>
            Some((*font_size, *font_weight, *color)),
        _ => None,
    }).collect();
    assert_eq!(markers, vec![(owner.style.font_size_px(16.0, 16.0),
        owner.style.used_font_weight().value(), owner.style.text.color)],
        "CSS Overflow styles the marker according to the block, not the elided inline");
}

#[test]
fn atomic_text_overflow_hides_crossing_atom_but_keeps_fitting_atom() {
    let fit = fixture("ab<span class=atom></span>abcdefghijklmnop", "clip '>>>>'");
    let crossing = fixture("abcdefg<span class=atom></span>abcdefghijklmnop", "clip '>>>>'");
    assert_eq!(atom_clips(&paint(&fit)).len(), 1);
    assert!(atom_clips(&paint(&crossing)).is_empty());
}

#[test]
fn atomic_text_overflow_first_atom_is_clipped_even_after_collapsible_source_space() {
    for leading in ["", " \n "] {
        let doc = fixture(&format!(
            "{leading}<span class=atom style='width:90px'>inside</span>abcdefghijklmnop"),
            "clip '>>>>'");
        let list = paint(&doc);
        let atoms = atom_clips(&list);
        assert_eq!(atoms.len(), 1, "leading={leading:?}");
        assert!(atoms[0].iter().any(|clip| clip.w == 100.0),
            "the first atom must keep its full advance, leaving marker clipping to the container");
    }
}

#[test]
fn atomic_text_overflow_nonrendered_boxes_do_not_claim_first_item_or_disable_clipping() {
    for hidden in [
        "<input type=hidden>",
        "<img style='display:none'>",
        "<span style='display:none;position:relative'><i class=atom></i></span>",
    ] {
        let doc = fixture(&format!(
            "{hidden}<span class=atom style='width:90px'></span>abcdefghijklmnop"),
            "clip '>>>>'");
        let list = paint(&doc);
        let atoms = atom_clips(&list);
        assert_eq!(atoms.len(), 1, "{hidden}");
        assert!(atoms[0].iter().any(|clip| clip.w == 100.0),
            "{hidden}: only participating boxes may claim the first-item exception");
    }
}

#[test]
fn atomic_text_overflow_atom_only_line_still_paints_marker() {
    let doc = fixture("<span class=atom style='width:90px'></span><span class=atom></span>",
        "clip '>>>>'");
    let list = paint(&doc);
    assert_eq!(atom_clips(&list).len(), 1);
    assert!(list.commands.iter().any(|command|
        matches!(command, PaintCmd::Text { text, .. } if text == ">>>>")));
}

#[test]
fn atomic_text_overflow_scroll_keeps_clip_edge_partial_atom() {
    let mut doc = fixture(
        "a<span class=atom></span>abcdefghijklmnopqrstuv", "clip '>>>>'");
    host(&mut doc.root).layout.scroll_left = 20.0;
    assert_eq!(atom_clips(&paint(&doc)).len(), 1,
        "left edge uses clip, so its partially visible atom must not be hidden");
}

#[test]
fn atomic_text_overflow_two_markers_hide_both_boundary_atoms_only() {
    let mut doc = fixture(&format!("{}abcdefghijklmnopqrstuv",
        "<span class=atom></span>".repeat(5)), "'<<<<' '>>>>'");
    host(&mut doc.root).layout.scroll_left = 20.0;
    let list = paint(&doc);
    let atoms = atom_clips(&list);
    // The first item is still emitted under a (fully occluding) clip. The
    // fourth atom occupies [40,60] and fits between the two markers.
    assert_eq!(atoms.len(), 2);
    assert!(list.commands.iter().any(|command|
        matches!(command, PaintCmd::Text { text, .. } if text == "<<<<")));
}

#[test]
fn atomic_text_overflow_nonoverflowing_leading_atom_keeps_full_content() {
    let doc = fixture("<span class=atom></span>abc", "clip '>>>>'");
    let list = paint(&doc);
    assert_eq!(atom_clips(&list).len(), 1);
    assert!(!list.commands.iter().any(|command|
        matches!(command, PaintCmd::Text { text, .. } if text == ">>>>")));
}

#[test]
fn atomic_text_overflow_relative_content_keeps_safety_fallback() {
    for source in [
        "abcdefg<span class=atom style='position:relative;left:2px'></span>abcdefghijklmnop",
        "abcdefg<span style='position:relative;left:2px'><span class=atom></span></span>abcdefghijklmnop",
    ] {
        let doc = fixture(source, "clip '>>>>'");
        assert_eq!(atom_clips(&paint(&doc)).len(), 1, "source={source}");
    }
}

#[test]
fn atomic_text_overflow_bidi_crossing_box_is_not_exempt_from_hiding() {
    let doc = fixture("&#x5d0;&#x5d1;&#x5d2;abcdefg<span class=atom></span>abcdefghijklmnop", "clip '>>>>'");
    assert!(atom_clips(&paint(&doc)).is_empty());
}

#[test]
fn rtl_atomic_text_overflow_preserves_fitting_boxes_and_first_atom_advance() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    let source = "<style>.atom{display:inline-block;width:20px;height:12px;background:rgb(17,153,85)}</style>\
        &#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;&#x5d5;&#x5d6;&#x5d7;&#x5d8;\
        <span id=atom class=atom></span>&#x5d9;&#x5db;&#x5dc;&#x5de;&#x5e0;";
    let control = renderer.load_html_vp(&bidi_source(source, "rtl", 160.0, "clip"), 400.0, 300.0);
    let control_x = control.get_bounding_client_rect(control.get_element_by_id("atom").unwrap()).unwrap().x;
    for (target_x, kept) in [(marker + 1.0, true), (marker * 0.5, false)] {
        let width = 160.0 + target_x - control_x;
        let doc = renderer.load_html_vp(&bidi_source(source, "rtl", width, "ellipsis"), 400.0, 300.0);
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id("atom").unwrap()).unwrap();
        assert!((rect.x - target_x).abs() < 0.05, "RTL anchoring must preserve the measured atom advance: {rect:?}");
        assert!(rect.x > 0.0 && rect.right() < width, "the atom must intersect the marker, not be wholly offscreen");
        assert_eq!(rect.x >= marker, kept, "the fixture must straddle the left marker budget: {rect:?}");
        let list = font_paint(&doc, &mut renderer);
        assert_eq!(!atom_clips(&list).is_empty(), kept);
    }
    let source = "<style>.atom{display:inline-block;height:12px;background:rgb(17,153,85)}</style>\
        <span class=atom style='width:99px'></span><span class=atom style='width:20px'></span>";
    let doc = renderer.load_html_vp(&bidi_source(source, "rtl", 100.0, "ellipsis"), 400.0, 300.0);
    let list = font_paint(&doc, &mut renderer);
    let atoms = atom_clips(&list);
    assert_eq!(atoms.len(), 1);
    assert!(atoms[0].iter().any(|clip| clip.w == 100.0));
    assert!(list.commands.iter().any(|cmd|
        matches!(cmd, PaintCmd::Text { text, x, .. } if text == "…" && (*x - (1.0 - marker)).abs() < 0.1)));
}

#[test]
fn atomic_text_overflow_ambiguous_line_bands_keep_safety_fallback() {
    let mut doc = fixture("abcdefg<span class=atom></span>abcdefghijklmnop", "clip '>>>>'");
    let owner = host(&mut doc.root);
    assert_eq!(owner.layout.line_cache.len(), 1);
    owner.layout.line_cache.push(owner.layout.line_cache[0].clone());
    assert_eq!(atom_clips(&paint(&doc)).len(), 1);
}

// Keep shaping deterministic. Hebrew exercises bidi source placement using this
// font's missing-glyph advances; the HTML fixture also permits real-script QA.
fn bidi_source(contents: &str, direction: &str, width: f32, overflow: &str) -> String {
    format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture';color:#123456}}\
        #host{{direction:{direction};width:{width}px;white-space:nowrap;\
        overflow:hidden;text-overflow:{overflow}}}</style><div id=host>{contents}</div>")
}

fn font_paint(doc: &crate::Document, renderer: &mut crate::Renderer) -> DisplayList {
    build_display_list_full_with_font_system(&doc.root, 400.0, 300.0, 0.0, 0.0,
        0, 0, &Default::default(), "https://example.test/",
        Some(&mut renderer.font_system as *mut _))
}

fn bidi_owner(doc: &crate::Document) -> &WebCore {
    doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap()
}

fn retained_bidi_signature(doc: &crate::Document) -> String {
    let node = bidi_owner(doc);
    format!("{:?}", node.layout.line_cache.iter().map(|line|
        (line.text_start, line.text_length, line.x, line.y, line.width, line.height,
            line.ascent, line.descent, line.strut, line.text_x_offset,
            &line.char_x, &line.visual_segments)).collect::<Vec<_>>())
}

// Read range endpoints from the canonical visual-run helper: the shared caret
// table alone cannot represent both affinities at an LTR/RTL boundary.
fn retained_range(node: &WebCore, start: usize, end: usize) -> (f32, f32) {
    let line = &node.layout.line_cache[0];
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    for segment in &line.visual_segments {
        let s = start.max(segment.logical_start);
        let e = end.min(segment.logical_start + segment.length);
        if s >= e { continue; }
        let (x, width) = bidi_paint_range(line, segment, s, e).expect("retained range");
        left = left.min(x);
        right = right.max(x + width);
    }
    assert!(left.is_finite() && right.is_finite());
    let origin = line.x + line.text_x_offset - node.layout.scroll_left;
    (origin + left, origin + right)
}

fn ellipsis_advance(renderer: &mut crate::Renderer) -> f32 {
    let doc = renderer.load_html_vp(&bidi_source("…", "ltr", 300.0, "clip"), 400.0, 300.0);
    bidi_owner(&doc).layout.line_cache[0].width
}

// Compare emitted UTF-8 source coverage, not just clipped ink or marker count.
// An incorrect logical prefix can be fully inside a clip yet lose the wrong
// Hebrew letters. Every command must also keep its retained visual origin.
fn assert_bidi_projection(doc: &crate::Document, list: &DisplayList,
    marker_width: f32, marker_left: bool, marker_right: bool) {
    use unicode_segmentation::UnicodeSegmentation;
    let node = bidi_owner(doc);
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    assert_eq!(node.layout.line_cache.len(), 1);
    assert_eq!(line.text_length, flat.len());
    assert!(line.char_x.len() > flat.len(), "must use shaped byte carets");
    assert!(line.visual_segments.iter().any(|s| s.level & 1 != 0));
    assert!(line.visual_segments.iter().any(|s| s.level & 1 == 0));
    let left = node.layout.content_rect.x;
    let right = node.layout.content_rect.right();
    let budget_left = left + if marker_left { marker_width } else { 0.0 };
    let budget_right = right - if marker_right { marker_width } else { 0.0 };
    let clusters: Vec<_> = flat.grapheme_indices(true).map(|(s, text)| {
        let e = s + text.len();
        let (a, b) = retained_range(node, s, e);
        (s, e, a, b)
    }).collect();
    let modes = crate::layout::inline_layout::inline_text_modes(
        &flat, &node.layout.inline_runs, line.text_start, line.text_start + line.text_length,
        node.layout.collapse_barriers());
    let first = clusters.iter().filter(|(s, e, a, b)|
        b > a && flat[*s..*e].char_indices().any(|(offset, _)|
            !matches!(modes[*s + offset - line.text_start],
                crate::layout::inline_layout::InlineTextMode::Omit)))
        .min_by(|a, b| if node.style.text.direction == Direction::RTL {
            b.3.total_cmp(&a.3)
        } else { a.2.total_cmp(&b.2) }).expect("visual inline-start").0;
    let mut expected = vec![0u8; flat.len()];
    for &(s, e, a, b) in &clusters {
        let fits = (if marker_left { a >= budget_left - 0.01 } else { b > left })
            && (if marker_right { b <= budget_right + 0.01 } else { a < right });
        let first_clipped = s == first && b > left && a < right;
        if fits || first_clipped { expected[s..e].fill(1); }
    }
    let mut actual = vec![0u8; flat.len()];
    let mut markers = Vec::new();
    let mut visibility = Vec::new();
    for command in &list.commands {
        match command {
            PaintCmd::PushGlyphPaint { paint } => visibility.push(paint.text_visibility.as_deref()),
            PaintCmd::PopGlyphPaint => { visibility.pop().expect("balanced glyph scope"); },
            _ => {},
        }
        if let PaintCmd::Text { text, x, font_size, font_weight, color, .. } = command {
            if text == "…" {
                markers.push(*x);
                assert_eq!((*font_size, *font_weight, *color),
                    (node.style.font_size_px(16.0, 16.0),
                        node.style.used_font_weight().value(), node.style.text.color),
                    "marker must use block paint, not the last visual style run");
                continue;
            }
            if text.chars().all(char::is_whitespace) { continue; }
            let matches: Vec<_> = flat.match_indices(text.as_str()).collect();
            assert_eq!(matches.len(), 1, "fixture needs unique source for {text:?}");
            let start = matches[0].0;
            let end = start + text.len();
            assert!(line.visual_segments.iter().any(|segment|
                start >= segment.logical_start && end <= segment.logical_start + segment.length),
                "one paint command must not reshape across opposite-direction runs: {text:?}");
            let (retained_x, _) = retained_range(node, start, end);
            assert!((*x - retained_x).abs() < 0.05,
                "{text:?}: emitted x={x}, retained x={retained_x}");
            let policy = visibility.iter().rev().find_map(|policy| *policy);
            for (offset, ch) in text.char_indices() {
                if policy.is_none_or(|policy| policy.includes(offset, offset + ch.len_utf8())) {
                    for byte in &mut actual[start + offset..start + offset + ch.len_utf8()] { *byte += 1; }
                }
            }
        }
    }
    assert!(visibility.is_empty());
    // Whitespace can be trimmed from commands, but must not move their origin.
    for (s, text) in flat.char_indices() {
        if text.is_whitespace() { continue; }
        let e = s + text.len_utf8();
        assert_eq!(&actual[s..e], &expected[s..e],
            "source {s}..{e} {text:?}: incorrect visual survivor, clusters={clusters:?}");
    }
    assert_eq!(markers.len(), usize::from(marker_left) + usize::from(marker_right),
        "one marker per overflowing edge, not per styled/visual run");
    for x in markers {
        assert!(x.is_finite());
        let (_, _, first_left, first_right) = clusters.iter().find(|c| c.0 == first).unwrap();
        assert!(x >= left.min(*first_left - marker_width) - 0.05
            && x <= right.max(*first_right) + 0.05,
            "only the first clipped item may push a marker beyond the container: x={x}");
    }
}

#[test]
fn bidi_ellipsis_projects_visual_graphemes_without_changing_retained_layout() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    for direction in ["ltr", "rtl"] {
        for contents in [
            // CSS Overflow 4 bidi example: survivors need not be a logical prefix.
            "&#x5e9;&#x5dc;&#x5d5;&#x5dd; 123456",
            "abc&#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;&#x5d5;123456789",
            "a&#x301;bc<span style='color:red'>&#x5d0;&#x5b7;&#x5d1;</span>\
                <span style='color:green'>&#x5d2;&#x5d3;&#x5d4;</span>123456789",
            // A grapheme crosses an inline paint-style boundary.
            "ab<span style='color:red'>c</span><span style='color:green'>&#x301;d</span>\
                &#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;123456789",
            "ab<span style='color:red;font-size:24px;font-weight:bold'>\
                &#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;123456789</span>",
        ] {
            for width in [45.0, 67.0, 89.0] {
                let doc = renderer.load_html_vp(&bidi_source(contents, direction, width, "ellipsis"), 400.0, 300.0);
                let before = retained_bidi_signature(&doc);
                let list = font_paint(&doc, &mut renderer);
                assert_eq!(before, retained_bidi_signature(&doc), "paint cannot mutate layout");
                let control = renderer.load_html_vp(&bidi_source(contents, direction, width, "clip"), 400.0, 300.0);
                assert_eq!(before, retained_bidi_signature(&control), "ellipsis must not reflow");
                let overflows = bidi_owner(&doc).layout.line_cache[0].width > width;
                assert_bidi_projection(&doc, &list, marker,
                    overflows && direction == "rtl", overflows && direction == "ltr");
            }
        }
    }
}

#[test]
fn bidi_plain_edge_keeps_partial_cluster_but_two_markers_hide_boundary_clusters() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    let contents = "abc&#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;&#x5d5;123456789";
    for overflow in ["ellipsis", "ellipsis ellipsis"] {
        let mut doc = renderer.load_html_vp(&bidi_source(contents, "ltr", 78.0, overflow), 400.0, 300.0);
        let (a, b) = retained_range(bidi_owner(&doc), 1, 2);
        host(&mut doc.root).layout.scroll_left = (a + b) * 0.5;
        let list = font_paint(&doc, &mut renderer);
        assert_bidi_projection(&doc, &list, marker, overflow != "ellipsis", true);
        if overflow == "ellipsis" {
            assert!(list.commands.iter().any(|cmd|
                matches!(cmd, PaintCmd::Text { text, x, .. } if text.contains('b') && *x < 0.0)),
                "plain edge must emit the partially clipped source glyph");
        }
    }
}

#[test]
fn bidi_narrow_line_clips_first_visual_item_not_first_logical_character() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    for direction in ["ltr", "rtl"] {
        let doc = renderer.load_html_vp(&bidi_source(
            "&#x5e9;&#x5dc;&#x5d5;&#x5dd; 123456", direction, 2.0, "ellipsis"), 400.0, 300.0);
        let list = font_paint(&doc, &mut renderer);
        assert_bidi_projection(&doc, &list, marker, direction == "rtl", direction == "ltr");
        let expected = if direction == "ltr" { "1" } else { "\u{05e9}" };
        let mut clips = Vec::new();
        let mut visibility = Vec::new();
        let mut painted_first = false;
        for command in &list.commands {
            match command {
                PaintCmd::PushGlyphPaint { paint } => visibility.push(paint.text_visibility.as_deref()),
                PaintCmd::PopGlyphPaint => { visibility.pop().expect("balanced glyph scope"); }
                PaintCmd::PushClip { rect, .. } => clips.push(*rect),
                PaintCmd::PopClip => { clips.pop().expect("balanced clip"); }
                PaintCmd::Text { text, .. } => {
                    let policy = visibility.iter().rev().find_map(|policy| *policy);
                    if let Some(offset) = text.find(expected)
                        && policy.is_none_or(|policy| policy.includes(offset, offset + expected.len())) {
                        painted_first = true;
                        assert!(clips.iter().any(|clip| (clip.w - 2.0).abs() < 0.01),
                            "first item must be clipped by the container, not dropped or exposed");
                    }
                }
                _ => {}
            }
        }
        assert!(painted_first, "the inline-start item must still paint under the container clip");
        assert!(clips.is_empty());
        assert!(visibility.is_empty());
    }
}

#[test]
fn bidi_leading_whitespace_owns_first_character_exception_only_when_retained() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    for direction in ["ltr", "rtl"] {
        let letter = if direction == "ltr" { 'A' } else { '\u{05d0}' };
        let tail = if direction == "ltr" { "ABC&#x5d0;&#x5d1;123456" }
            else { "&#x5d0;&#x5d1;&#x5d2;ABC123456" };
        for (prefix, white_space, retained) in [
            (" ", "pre", true), ("  ", "pre", true),
            ("&#9;", "pre", true), (" ", "pre-wrap", true),
            ("&#9;", "break-spaces", true), ("&nbsp;", "nowrap", true),
            (" ", "nowrap", false), (" &#9;  ", "nowrap", false),
        ] {
            // Keep preserved-wrap controls on one line without changing collapse.
            let contents = format!("<span style='white-space:{white_space};text-wrap-mode:nowrap'>{prefix}{tail}</span>");
            let wide = renderer.load_html_vp(&bidi_source(&contents, direction, 300.0, "clip"), 400.0, 300.0);
            let owner = bidi_owner(&wide);
            if retained {
                assert_eq!(owner.layout.line_cache[0].text_x_offset, 0.0,
                    "{direction} {white_space} {prefix:?}: retained whitespace is already in shaped carets");
            }
            let flat = crate::layout::inline_layout::collect_flat_text(owner);
            let start = flat.find(letter).unwrap();
            let (a, b) = retained_range(owner, start, start + letter.len_utf8());
            let edge = if direction == "ltr" { a - owner.layout.content_rect.x }
                else { owner.layout.content_rect.right() - b };
            assert!(b > a, "target must have positive retained advance");
            if retained { assert!(edge > 0.0, "preserved prefix must precede the letter"); }
            else { assert!(edge.abs() < 0.05, "collapsed prefix must not consume advance"); }
            let width = edge + ((b - a) * 0.5).min(marker * 0.5);
            let doc = renderer.load_html_vp(&bidi_source(&contents, direction, width, "ellipsis"), 400.0, 300.0);
            let control = renderer.load_html_vp(&bidi_source(&contents, direction, width, "clip"), 400.0, 300.0);
            let before = retained_bidi_signature(&doc);
            assert_eq!(before, retained_bidi_signature(&control));
            let owner = bidi_owner(&doc);
            let (a, b) = retained_range(owner, start, start + letter.len_utf8());
            let left = owner.layout.content_rect.x;
            let right = owner.layout.content_rect.right();
            assert!(a < right && b > left, "target must actually intersect the narrow container");
            assert!(if direction == "ltr" { b > right - marker } else { a < left + marker },
                "target must not fit the marker budget");
            let list = font_paint(&doc, &mut renderer);
            assert_eq!(before, retained_bidi_signature(&doc));
            let mut visibility = Vec::new();
            let mut checked = 0;
            let mut visible = 0;
            for command in &list.commands {
                match command {
                    PaintCmd::PushGlyphPaint { paint } => visibility.push(paint.text_visibility.as_deref()),
                    PaintCmd::PopGlyphPaint => { visibility.pop().expect("balanced glyph scope"); }
                    PaintCmd::Text { text, .. } => {
                        for (offset, ch) in text.char_indices().filter(|(_, ch)| *ch == letter) {
                            checked += 1;
                            let policy = visibility.iter().rev().find_map(|policy| *policy);
                            visible += usize::from(policy.is_none_or(|policy|
                                policy.includes(offset, offset + ch.len_utf8())));
                        }
                    }
                    _ => {}
                }
            }
            assert_eq!(checked, 1, "target must retain its original shaping context");
            assert_eq!(visible, usize::from(!retained),
                "{direction} {white_space} {prefix:?}: only the first visual character gets clipped");
            assert!(visibility.is_empty());
            assert_eq!(list.commands.iter().filter(|command|
                matches!(command, PaintCmd::Text { text, .. } if text == "…")).count(), 1);
        }
    }
}

#[test]
fn bidi_marker_cut_through_styled_grapheme_hides_all_source_pieces() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    let contents = "ab<span style='color:red'>c</span><span style='color:green'>&#x301;d</span>\
        &#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;123456789";
    let control = renderer.load_html_vp(&bidi_source(contents, "ltr", 300.0, "clip"), 400.0, 300.0);
    let flat = crate::layout::inline_layout::collect_flat_text(bidi_owner(&control));
    let start = flat.find("c\u{301}").unwrap();
    let (a, b) = retained_range(bidi_owner(&control), start, start + "c\u{301}".len());
    assert!(b > a, "combining grapheme must have a real retained advance");
    let width = (a + b) * 0.5 + marker;
    let doc = renderer.load_html_vp(&bidi_source(contents, "ltr", width, "ellipsis"), 400.0, 300.0);
    let list = font_paint(&doc, &mut renderer);
    assert_bidi_projection(&doc, &list, marker, false, true);
    let mut visibility = Vec::new();
    let mut checked = 0;
    for command in &list.commands {
        match command {
            PaintCmd::PushGlyphPaint { paint } => visibility.push(paint.text_visibility.as_deref()),
            PaintCmd::PopGlyphPaint => { visibility.pop().expect("balanced glyph scope"); }
            PaintCmd::Text { text, .. } => {
                for (offset, ch) in text.char_indices().filter(|(_, ch)| matches!(*ch, 'c' | '\u{301}')) {
                    checked += 1;
                    let policy = visibility.iter().rev().find_map(|policy| *policy)
                        .expect("elided text must retain its shaping context with a visibility mask");
                    assert!(!policy.includes(offset, offset + ch.len_utf8()),
                        "a marker cut inside c+acute must hide both style-run pieces");
                }
            }
            _ => {}
        }
    }
    assert_eq!(checked, 2, "both original style-run pieces must retain shaping context");
    assert!(visibility.is_empty());
}

#[test]
fn streamed_bidi_ellipsis_resize_and_style_update_match_cold_visual_projection() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let marker = ellipsis_advance(&mut renderer);
    let initial = "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture';color:#123456}\
        #host{width:50%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}</style>\
        <div id=host>abc<span id=run>&#x5d0;&#x5d1;&#x5d2;&#x5d3;&#x5d4;</span>123456789</div>";
    let update = "<style>#run{color:red;letter-spacing:1px}</style>";
    let mut frame = crate::EngineFrame::empty(180.0, 300.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.start_streaming("https://example.test/bidi-overflow");
    frame.feed_html_chunk(initial.as_bytes());
    frame.update_frame();
    let id = frame.doc.get_element_by_id("host").unwrap();
    for (step, width) in [180.0, 130.0, 240.0, 180.0].into_iter().enumerate() {
        if step == 1 { frame.feed_html_chunk(update.as_bytes()); }
        frame.set_viewport(width, 300.0);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("host"), Some(id));
        let source = format!("{initial}{}", if step == 0 { "" } else { update });
        let cold = renderer.load_html_vp(&source, width, 300.0);
        assert_eq!(retained_bidi_signature(&frame.doc), retained_bidi_signature(&cold),
            "retained carets and visual runs must match cold layout at step {step}");
        let warm_list = font_paint(&frame.doc, &mut renderer);
        let cold_list = font_paint(&cold, &mut renderer);
        assert_bidi_projection(&frame.doc, &warm_list, marker, false, true);
        assert_bidi_projection(&cold, &cold_list, marker, false, true);
        let texts = |list: &DisplayList| list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, x, y, color, .. } => Some((text.clone(), *x, *y, *color)),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(texts(&warm_list), texts(&cold_list), "paint step {step}");
    }
}

/// css-overflow-4 `<string>` markers sit on one line: each run of forced
/// line breaks becomes one space, or nothing between two East Asian wide
/// characters (WPT `text-overflow-string-016`..`-026`).
#[test]
fn text_overflow_string_forced_breaks_become_one_space() {
    use crate::types::computed_style::marker_text;
    assert_eq!(marker_text("Hi\n\n\n\n\nHi"), "Hi Hi");
    for separator in ["\n", "\u{b}", "\u{c}", "\r", "\u{85}", "\u{2028}", "\u{2029}", "\n\u{2028}\u{2029}"] {
        assert_eq!(marker_text(&format!("Hi{separator}Hi")), "Hi Hi", "{separator:?}");
    }
    assert_eq!(marker_text("Hi \n Hi"), "Hi Hi");
    assert_eq!(marker_text("안녕\n안녕"), "안녕 안녕");
    assert_eq!(marker_text("こん\nにちは"), "こんにちは");
    assert_eq!(marker_text("你好\n🟢"), "你好 🟢");
    assert_eq!(marker_text("a  b"), "a  b");
    assert!(matches!(marker_text("plain"), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn text_overflow_string_marker_paints_its_line_breaks_as_a_space() {
    let doc = fixture("abcdefghijklmnopqrstuvwxyz", r#""Hi\A\A Hi""#);
    let list = paint(&doc);
    assert!(list.commands.iter().any(|command|
        matches!(command, PaintCmd::Text { text, .. } if text == "Hi Hi")),
        "the marker is drawn with one space");
}

/// Vertical lines are painted in logical coordinates, where the inline-axis
/// scroll offset is `scroll_top`: the marker stays at the visible end edge
/// (WPT `text-overflow-scroll-vertical-lr-001`).
#[test]
fn vertical_text_overflow_marker_follows_the_block_scroll_offset() {
    let marker_x = |scroll_top: f32| {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
            #host{writing-mode:vertical-lr;height:100px;width:30px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
            </style><div id=host>abcdefghijklmnopqrstuvwxyzabcdefghijklmnop</div>", 400.0, 300.0);
        host(&mut doc.root).layout.scroll_top = scroll_top;
        let list = paint(&doc);
        list.commands.iter().find_map(|cmd| match cmd {
            PaintCmd::Text { text, x, .. } if text == "…" => Some(*x),
            _ => None,
        }).expect("marker")
    };
    // A scrolled box anchors the marker at the edge, so two scroll offsets
    // move it by their difference.
    let (near, far) = (marker_x(10.0), marker_x(40.0));
    assert!((far - near - 30.0).abs() < 0.5, "{near} -> {far}");
}

/// The marker is an independent bidi paragraph in the block's direction: in
/// an RTL block, "A ום" shows the Hebrew word left of the A (WPT
/// `text-overflow-string-007`).
#[test]
fn text_overflow_string_marker_is_reordered_in_the_block_direction() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        #host{direction:rtl;width:100px;white-space:nowrap;overflow:hidden;text-overflow:'A \u{5D5}\u{5DD}'}\
        </style><div id=host>abcdefghijklmnopqrstuvwxyz</div>", 400.0, 300.0);
    let list = paint(&doc);
    let piece = |wanted: &str| list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text.trim() == wanted => Some(*x),
        _ => None,
    }).unwrap_or_else(|| panic!("{wanted} piece"));
    assert!(piece("\u{5D5}\u{5DD}") < piece("A"));
}

/// `text-indent` can push a line narrower than the box past its end edge;
/// the line's end decides, so the marker appears (WPT
/// `text-overflow-ellipsis-indent-001`).
#[test]
fn text_overflow_uses_the_indented_line_end() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        div{width:100px;padding-left:50px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
        </style><div id=host style='text-indent:80px'>abcd</div>", 400.0, 300.0);
    let node = bidi_owner(&doc);
    let line = &node.layout.line_cache[0];
    assert!(line.width < node.layout.content_rect.w
        && line.x + line.width > node.layout.content_rect.right(), "{line:?}");
    let list = paint(&doc);
    assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Text { text, .. } if text == "…")));
}

/// The first line's marker takes `::first-line`'s colour (WPT
/// `text-overflow-ellipsis-multiline-001`).
#[test]
fn first_line_marker_takes_the_first_line_colour() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        #host{width:40px;overflow:hidden;text-overflow:ellipsis;color:rgb(0,0,0)}\
        #host::first-line{color:rgb(255,165,0)}\
        </style><div id=host>abcdefghij<br>abcdefghij</div>", 400.0, 300.0);
    let list = paint(&doc);
    let colors: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, color, .. } if text == "…" => Some((color.r, color.g, color.b)),
        _ => None,
    }).collect();
    assert_eq!(colors, vec![(255, 165, 0), (0, 0, 0)]);
}

/// Under `unicode-bidi: plaintext` the paragraph's own direction places the
/// single-value marker: LTR text in a `direction: rtl` box ends on the right
/// (WPT `text-overflow-string-008`).
#[test]
fn plaintext_paragraph_direction_places_the_marker() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        #host{direction:rtl;unicode-bidi:plaintext;width:100px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}\
        </style><div id=host>abcdefghijklmnopqrstuvwxyz</div>", 400.0, 300.0);
    let list = paint(&doc);
    let x = list.commands.iter().find_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } if text == "…" => Some(*x),
        _ => None,
    }).expect("marker");
    assert!(x > 50.0, "{x}");
}

/// A vertical line scrolled to its end shows its last letters, not a
/// marker; the inline start padding is counted once (WPT
/// `text-overflow-scroll-vertical-lr-001`, fourth box).
#[test]
fn vertical_line_scrolled_to_its_end_has_no_marker() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
        #host{writing-mode:vertical-lr;height:100px;width:30px;white-space:pre;overflow:hidden;text-overflow:ellipsis}\
        </style><div id=host><span style='padding-inline-start:150px'>abcdefghij</span></div>", 400.0, 300.0);
    let owner = host(&mut doc.root);
    let span = &owner.children[0];
    // The span's physical bottom is the end of the scrollable inline extent.
    let end = span.layout.border_rect.bottom() - owner.layout.content_rect.bottom();
    assert!(end > 0.0, "{end}");
    owner.layout.scroll_top = end;
    let list = paint(&doc);
    assert!(!list.commands.iter().any(|cmd|
        matches!(cmd, PaintCmd::Text { text, .. } if text.contains('…'))));
}

