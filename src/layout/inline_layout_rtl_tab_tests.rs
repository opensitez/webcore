use super::*;

fn measured(text: &str) -> f32 {
    measure_text_width_fs_attrs(&mut cache_test_font_system(false), text, 20.0,
        Weight::NORMAL, CTextStyle::Normal, 1.0, "Rune Cache Fixture", Stretch::Normal)
}

fn tab(advance: f32, interval: f32) -> InlineItem {
    InlineItem {
        kind: InlineItemKind::Text { text_start: 0, text_len: 1, path: Vec::new(),
            tab_stop: Some(TabStop { interval, minimum: measured("0") * 0.5 }) },
        advance, ascent: 0.0, descent: 0.0, height: 0.0,
        is_space: false, breakable: false, break_after: false,
        hang_at_line_end: false, inline_box_end: false,
        emergency_break: EmergencyBreak::None, edge_trim: Default::default(),
    }
}

#[test]
fn rtl_preserved_tab_alone_enters_canonical_placement_even_when_zero_sized() {
    for interval in [measured(" ") * 8.0, 0.0] {
        let items = [tab(interval, interval)];
        let mut line = LayoutLine { text_length: 1, width: interval, ..Default::default() };
        resolve_bidi_line("\t", &mut line, Direction::RTL, UnicodeBidi::Normal);
        assert!(line.visual_segments.iter().any(|segment| segment.level & 1 != 0),
            "the resolver retains the RTL base level even for a zero-size tab");
        let parts = bidi_inline_parts("\t", &mut line, &items,
            Direction::RTL, UnicodeBidi::Normal, &[]).expect("preserved tabs need canonical bidi placement");
        // A shaper may provide no tab glyph advance at all.
        line.char_x = vec![0.0, 0.0];
        place_bidi_inline_parts(&WebCore::new("div"), &mut line, &items, parts, 0.0, &[]).unwrap();
        assert_eq!(line.char_x, vec![interval, 0.0]);
        assert_eq!(line.visual_segments.len(), 1);
        assert_eq!(line.visual_segments[0].width, interval);
    }
}

#[test]
fn rtl_base_tab_eligibility_does_not_require_an_odd_source_segment() {
    for interval in [measured(" ") * 8.0, 0.0] {
        let items = [tab(interval, interval)];
        // Exercise eligibility independently of the resolver's current choice
        // of level for a neutral tab. Even geometry must not hide a real tab.
        let seed = LayoutLine { text_length: 1,
            visual_segments: vec![VisualSegment { logical_start: 0, length: 1,
                level: 2, x: 0.0, width: 0.0 }], ..Default::default() };
        let mut rtl = seed.clone();
        assert!(bidi_inline_parts("\t", &mut rtl, &items,
            Direction::RTL, UnicodeBidi::Normal, &[]).is_some());
        let mut ltr = seed.clone();
        assert!(bidi_inline_parts("\t", &mut ltr, &items,
            Direction::LTR, UnicodeBidi::Normal, &[]).is_none(), "plain LTR keeps its existing path");
        let mut plaintext = seed;
        assert!(bidi_inline_parts("\t", &mut plaintext, &items,
            Direction::RTL, UnicodeBidi::Plaintext, &[]).is_none(), "plaintext uses its detected base");
    }
}

#[test]
fn canonical_tab_endpoints_follow_embedding_direction_not_shaped_width() {
    let interval = measured(" ") * 8.0;
    let leading = measured("A");
    for level in [0, 1] {
        for raw_width in [0.0, measured(" ")] {
            for advance in [0.0, interval] {
                let items = [tab(advance, advance)];
                let mut line = LayoutLine { text_length: 1, width: advance,
                    char_x: vec![0.0, raw_width],
                    visual_segments: vec![VisualSegment { logical_start: 0, length: 1,
                        level, x: 0.0, width: raw_width }], ..Default::default() };
                let parts = vec![BidiInlinePart { item: 0, source: Some((0, 1)), level, group: 0 }];
                place_bidi_inline_parts(&WebCore::new("div"), &mut line, &items, parts, leading, &[]).unwrap();
                let expected = if level == 1 { vec![leading + advance, leading] }
                    else { vec![leading, leading + advance] };
                assert_eq!(line.char_x, expected);
                assert_eq!(line.visual_segments[0].width, advance);
            }
        }
    }
}

fn node<'a>(doc: &'a crate::Document, id: &str) -> &'a WebCore {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn source(direction: &str, size: &str, indent: f32, text: &str) -> String {
    format!("<style>html{{scrollbar-width:none}}body{{margin:0;font:20px/28px 'Rune Cache Fixture'}}\
        #host{{width:100%;direction:{direction};white-space:pre-wrap;tab-size:{size};text-indent:{indent}px}}\
        </style><div id=host>{text}</div>")
}

fn layout(renderer: &mut crate::Renderer, doc: &mut crate::Document, width: f32, scale: f32) {
    doc.device_pixel_ratio = scale;
    let engine = renderer.layout_engine();
    engine.scale = scale;
    engine.viewport_h = 300.0;
    engine.layout(doc, width);
    doc.rebuild_node_index();
}

fn signature(doc: &crate::Document) -> Vec<String> {
    node(doc, "host").layout.line_cache.iter().map(|line| format!("{:?}",
        (line.text_start, line.text_length, line.x, line.y, line.width,
            line.text_x_offset, &line.char_x, &line.visual_segments))).collect()
}

#[test]
fn rtl_tab_carets_use_stop_advances_and_preserve_ltr_geometry() {
    let prefix = "&#1488;&#1489;";
    let suffix = "&#1490;&#1491;";
    for direction in ["ltr", "rtl"] {
        for (size, interval) in [("8", measured(" ") * 8.0), ("73px", 73.0), ("0", 0.0)] {
            for indent in [0.0, 9.0] {
                for scale in [1.0, 2.0] {
                    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                    // The same fixture face supplies all advances, including any
                    // missing-script glyphs. No platform font metrics are assumed.
                    let before = if direction == "rtl" { prefix } else { "AB" };
                    let after = if direction == "rtl" { suffix } else { "CD" };
                    let mut control = crate::parse_html(&source(direction, size, 0.0, before));
                    layout(&mut renderer, &mut control, 420.0, scale);
                    let prefix_width = node(&control, "host").layout.line_cache[0].width;
                    let mut doc = crate::parse_html(&source(direction, size, indent,
                        &format!("{before}\t{after}")));
                    layout(&mut renderer, &mut doc, 420.0, scale);
                    let line = &node(&doc, "host").layout.line_cache[0];
                    let tab_offset = if direction == "rtl" { 4 } else { 2 };
                    let mut expected = if interval == 0.0 { 0.0 }
                        else { interval - (indent + prefix_width).rem_euclid(interval) };
                    if interval > 0.0 && expected < measured("0") * 0.5 { expected += interval; }
                    let actual = (line.char_x[tab_offset + 1] - line.char_x[tab_offset]).abs();
                    assert!((actual - expected).abs() < 0.05,
                        "{direction}/{size}/indent={indent}/scale={scale}: {actual} != {expected}");
                    let visual_width: f32 = line.visual_segments.iter().map(|segment| segment.width).sum();
                    if direction == "rtl" {
                        assert!((visual_width - line.width).abs() < 0.05);
                    }
                }
            }
        }
    }
}

#[test]
fn rtl_base_latin_and_mixed_tab_neighbors_use_canonical_visual_widths() {
    let hebrew = "&#1488;&#1489;";
    for (before, after) in [("AB", "CD"), ("AB", hebrew), (hebrew, "CD")] {
        for size in ["8", "0"] {
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut doc = crate::parse_html(&source("rtl", size, 0.0,
                &format!("{before}\t{after}")));
            layout(&mut renderer, &mut doc, 420.0, 1.0);
            let line = &node(&doc, "host").layout.line_cache[0];
            let width: f32 = line.visual_segments.iter().map(|segment| segment.width).sum();
            assert!((width - line.width).abs() < 0.05,
                "RTL-base {before}/{after}/tab-size={size}: visual width {width} != {}", line.width);
            for (text, start) in [(before, 0), (after, if before == hebrew { 5 } else { 3 })] {
                if text == hebrew { continue; }
                let end = start + text.len();
                let segment = line.visual_segments.iter().find(|segment|
                    segment.logical_start <= start && end <= segment.logical_start + segment.length
                        && segment.level & 1 == 0).expect("Latin neighbor remains inside an even visual run");
                // Same-level neighbors may merge. At a bidi boundary use this
                // even run's caret affinity rather than the other run's caret.
                let left = if start == segment.logical_start { segment.x }
                    else { line.char_x[start - line.text_start] };
                let right = if end == segment.logical_start + segment.length { segment.x + segment.width }
                    else { line.char_x[end - line.text_start] };
                assert!((right - left - measured(text)).abs() < 0.05,
                    "{before}/{after}/tab-size={size}: tab must preserve the Latin caret span and LTR direction");
            }
        }
    }
}

#[test]
fn rtl_tab_l1_resolver_retains_visual_order_levels_and_source_offsets() {
    let mut line = LayoutLine { text_start: 2, text_length: 5, ..Default::default() };
    resolve_bidi_line("zzAB\tCDzz", &mut line, Direction::RTL, UnicodeBidi::Normal);
    let runs: Vec<_> = line.visual_segments.iter().map(|segment|
        (segment.logical_start, segment.length, segment.level)).collect();
    assert_eq!(runs, vec![(5, 2, 2), (4, 1, 1), (2, 2, 2)],
        "L1 resets TAB to the RTL paragraph level; L2 orders CD, TAB, AB without reversing Latin");

    let mut ltr = LayoutLine { text_length: 5, ..Default::default() };
    resolve_bidi_line("AB\tCD", &mut ltr, Direction::LTR, UnicodeBidi::Normal);
    assert!(ltr.visual_segments.is_empty(), "plain LTR retains its existing path");
    resolve_bidi_line("AB\tCD", &mut ltr, Direction::RTL, UnicodeBidi::Plaintext);
    assert!(ltr.visual_segments.is_empty(), "plaintext detects the Latin paragraph base");
}

#[test]
fn rtl_latin_tabs_keep_exact_visual_order_owner_positions_and_primary_carets() {
    let ab = measured("AB");
    let cd = measured("CD");
    for (size, interval) in [("8", measured(" ") * 8.0), ("73px", 73.0), ("0", 0.0)] {
        let mut shift = if interval == 0.0 { 0.0 } else { interval - ab.rem_euclid(interval) };
        if interval > 0.0 && shift < measured("0") * 0.5 { shift += interval; }
        for scale in [1.0, 2.0] {
            for owners in [false, true] {
                let contents = if owners {
                    "<span id=before>AB</span>\t<span id=after>CD</span>"
                } else { "AB\tCD" };
                let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                let mut doc = crate::parse_html(&source("rtl", size, 0.0, contents));
                layout(&mut renderer, &mut doc, 420.0, scale);
                let line = &node(&doc, "host").layout.line_cache[0];
                let expected = [(3, 2, 2, 0.0, cd), (2, 1, 1, cd, shift), (0, 2, 2, cd + shift, ab)];
                assert_eq!(line.visual_segments.len(), expected.len());
                for (segment, &(start, length, level, x, width)) in line.visual_segments.iter().zip(&expected) {
                    assert_eq!((segment.logical_start, segment.length, segment.level), (start, length, level));
                    assert!((segment.x - x).abs() < 0.05 && (segment.width - width).abs() < 0.05,
                        "{size}/{scale}/owners={owners}: wrong visual geometry {segment:?}");
                }
                assert!((line.width - (cd + shift + ab)).abs() < 0.05);
                assert_eq!(line.text_x_offset, 0.0);
                // At offsets 2 and 3 the level-1 tab supplies the primary
                // caret. The Latin runs retain their separate edge affinities.
                let carets = [cd + shift, cd + shift + measured("A"), cd + shift, cd, measured("C"), cd];
                assert_eq!(line.char_x.len(), carets.len());
                for (actual, expected) in line.char_x.iter().zip(carets) {
                    assert!((*actual - expected).abs() < 0.05,
                        "{size}/{scale}/owners={owners}: primary carets {:?} != {carets:?}", line.char_x);
                }
                for (offset, x) in [(0, cd + shift), (2, cd + shift), (3, cd), (5, cd)] {
                    let caret = inline_visual_source_boundary(line, offset).unwrap();
                    assert!((caret.x - x).abs() < 0.05);
                }
                if owners {
                    let before = node(&doc, "before").layout.border_rect;
                    let after = node(&doc, "after").layout.border_rect;
                    assert!((before.x - (line.x + cd + shift)).abs() < 0.05,
                        "AB must be on the right of the tab, not the left");
                    assert!((after.x - line.x).abs() < 0.05, "CD must be on the left");
                    assert!((before.w - ab).abs() < 0.05 && (after.w - cd).abs() < 0.05);
                }
            }
        }
    }
}

#[test]
fn collapsed_tab_bidi_source_preserves_bytes_and_item_provenance() {
    let raw = "zz\u{05d0}AB\tCD\tEF";
    let first = raw.find('\t').unwrap();
    let second = raw.rfind('\t').unwrap();
    let mut collapsed = tab(0.0, 0.0);
    collapsed.kind = InlineItemKind::Text { text_start: first, text_len: 1,
        path: Vec::new(), tab_stop: None };
    let mut preserved = tab(0.0, 0.0);
    if let InlineItemKind::Text { text_start, .. } = &mut preserved.kind { *text_start = second; }
    assert!(inline_bidi_source("AB CD", &[], &[]).is_none());
    assert!(inline_bidi_source(raw, &[preserved.clone()], &[]).is_none(),
        "preserved-only input borrows raw source, including tab-size:0");
    let normalized = inline_bidi_source(raw, &[collapsed, preserved], &[]).unwrap();
    assert_eq!(normalized, raw.replacen('\t', " ", 1));
    assert_eq!(normalized.len(), raw.len());
    assert_eq!(&normalized[..first], &raw[..first]);
    assert_eq!(normalized.as_bytes()[second], b'\t');
}

fn whitespace_source(mode: &str, contents: &str) -> String {
    source("rtl", "8", 0.0, contents).replace("white-space:pre-wrap", &format!("white-space:{mode}"))
}

#[test]
fn rtl_normal_and_nowrap_collapsed_tabs_match_spaces_with_and_without_atomic_items() {
    for mode in ["normal", "nowrap"] {
        for atomic in ["", "<i style='display:inline-block;width:11px;height:12px'></i>"] {
            let contents = |separator| format!("<span id=before>AB</span>{separator}{atomic}<span id=after>CD</span>");
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut actual = crate::parse_html(&whitespace_source(mode, &contents("\t")));
            let mut control = crate::parse_html(&whitespace_source(mode, &contents(" ")));
            layout(&mut renderer, &mut actual, 420.0, 1.0);
            layout(&mut renderer, &mut control, 420.0, 1.0);
            assert_eq!(signature(&actual), signature(&control), "{mode}/{atomic}: TAB collapses to SPACE before bidi");
            for id in ["before", "after"] {
                assert_eq!(node(&actual, id).layout.border_rect, node(&control, id).layout.border_rect);
            }
        }
    }
}

#[test]
fn nested_normal_and_pre_tabs_use_each_items_whitespace_provenance() {
    for mode in ["normal", "nowrap", "pre"] {
        let contents = |collapsed| format!("<span style='white-space:normal'><span id=before>AB</span>{collapsed}<span id=middle>CD</span></span><span style='white-space:pre'>\t</span><span id=after>EF</span>");
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut actual = crate::parse_html(&whitespace_source(mode, &contents("\t")));
        let mut control = crate::parse_html(&whitespace_source(mode, &contents(" ")));
        layout(&mut renderer, &mut actual, 420.0, 1.0);
        layout(&mut renderer, &mut control, 420.0, 1.0);
        assert_eq!(signature(&actual), signature(&control), "nested whitespace in host {mode}");
        let line = &node(&actual, "host").layout.line_cache[0];
        let ranges: Vec<_> = line.visual_segments.iter().map(|segment|
            (segment.logical_start, segment.length, segment.level)).collect();
        assert_eq!(ranges, vec![(6, 2, 2), (5, 1, 1), (0, 5, 2)],
            "only the preserved second tab separates the even Latin runs");
        for id in ["before", "middle", "after"] {
            assert_eq!(node(&actual, id).layout.border_rect, node(&control, id).layout.border_rect);
        }
        assert!(node(&actual, "after").layout.border_rect.x < node(&actual, "before").layout.border_rect.x);
        assert!(node(&actual, "before").layout.border_rect.x < node(&actual, "middle").layout.border_rect.x,
            "collapsed tab must not reverse AB and CD inside their LTR run");
    }
}

#[test]
fn canonical_bidi_l1_trailing_whitespace_and_non_tab_separators_match_library() {
    for text in ["AB  ", "\u{05d0}AB  ", "AB\u{000b}CD", "AB\u{001f}CD", "AB  \u{001f}CD"] {
        // These are not TAB controls: S and trailing WS must receive the same
        // canonical L1/L2 treatment rather than a tab-specific algorithm.
        let bidi = unicode_bidi::BidiInfo::new(text, Some(unicode_bidi::Level::rtl()));
        let mut expected = Vec::new();
        for paragraph in &bidi.paragraphs {
            let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
            expected.extend(runs.into_iter().map(|run| (2 + run.start, run.end - run.start, levels[run.start].number())));
        }
        let flat = format!("zz{text}zz");
        let mut line = LayoutLine { text_start: 2, text_length: text.len(), ..Default::default() };
        resolve_bidi_line(&flat, &mut line, Direction::RTL, UnicodeBidi::Normal);
        let actual: Vec<_> = line.visual_segments.iter().map(|segment|
            (segment.logical_start, segment.length, segment.level)).collect();
        assert_eq!(actual, expected, "{text:?}");
        assert_eq!(actual.iter().map(|(_, length, _)| length).sum::<usize>(), text.len());
    }
}

#[test]
fn rtl_tabs_retained_resize_and_streaming_match_cold_layout() {
    let contents = "&#1488;&#1489;\t&#1490;&#1491;<br>AB\tCD<br>&#1488;\t\t&#1489;";
    let html = source("rtl", "8", 9.0, contents);
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut warm = crate::parse_html(&html);
    for width in [420.0, 160.0, 420.0, 420.0] {
        layout(&mut renderer, &mut warm, width, 1.0);
        let mut cold_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut cold = crate::parse_html(&html);
        layout(&mut cold_renderer, &mut cold, width, 1.0);
        assert_eq!(signature(&warm), signature(&cold), "retained width={width}");
    }

    let mut stream_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut frame = crate::frame::EngineFrame::empty(420.0, 300.0);
    frame.engine.font_system = Some(&mut stream_renderer.font_system);
    frame.start_streaming("https://example.test/");
    let split = html.find("<br>").unwrap();
    frame.feed_html_chunk(html[..split].as_bytes());
    frame.update_frame();
    assert!(!node(&frame.doc, "host").layout.line_cache.is_empty());
    frame.feed_html_chunk(html[split..].as_bytes());
    frame.update_frame();
    let mut cold_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut cold = crate::parse_html(&html);
    layout(&mut cold_renderer, &mut cold, 420.0, 1.0);
    assert_eq!(signature(&frame.doc), signature(&cold), "streamed tab geometry");
}

/// UAX #9 resolves neutrals over the paragraph: no-break spaces that end a
/// wrapped line between Latin words stay with the Latin run in a
/// right-to-left paragraph instead of moving to the line's left end (WPT
/// css-writing-modes `block-flow-direction-002-ref`).
#[test]
fn line_end_neutrals_resolve_against_the_next_line() {
    let text = "AB\u{a0}\u{a0}CD";
    let mut line = LayoutLine { text_start: 0, text_length: 6, ..Default::default() };
    resolve_bidi_line(text, &mut line, Direction::RTL, UnicodeBidi::Normal);
    let runs: Vec<_> = line.visual_segments.iter().map(|segment|
        (segment.logical_start, segment.length, segment.level)).collect();
    assert_eq!(runs, vec![(0, 6, 2)]);
    // Before a right-to-left word they take the paragraph direction.
    let text = "AB\u{a0}\u{a0}\u{05d0}";
    let mut line = LayoutLine { text_start: 0, text_length: 6, ..Default::default() };
    resolve_bidi_line(text, &mut line, Direction::RTL, UnicodeBidi::Normal);
    let runs: Vec<_> = line.visual_segments.iter().map(|segment|
        (segment.logical_start, segment.length, segment.level)).collect();
    assert_eq!(runs, vec![(2, 4, 1), (0, 2, 2)]);
}
