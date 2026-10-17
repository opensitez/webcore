use super::*;

#[test]
fn japanese_catalogue_resolves_additive_zero_sign_suffix_and_fallback() {
    let sheet = Stylesheet::default();
    for (value, informal, formal) in [
        (0, "\u{3007}", "\u{96f6}"),
        (1, "\u{4e00}", "\u{58f1}"),
        (2, "\u{4e8c}", "\u{5f10}"),
        (3, "\u{4e09}", "\u{53c2}"),
        (5, "\u{4e94}", "\u{4f0d}"),
        (10, "\u{5341}", "\u{58f1}\u{62fe}"),
        (11, "\u{5341}\u{4e00}", "\u{58f1}\u{62fe}\u{58f1}"),
        (100, "\u{767e}", "\u{58f1}\u{767e}"),
        (101, "\u{767e}\u{4e00}", "\u{58f1}\u{767e}\u{58f1}"),
        (1000, "\u{5343}", "\u{58f1}\u{9621}"),
        (1111, "\u{5343}\u{767e}\u{5341}\u{4e00}",
            "\u{58f1}\u{9621}\u{58f1}\u{767e}\u{58f1}\u{62fe}\u{58f1}"),
        (9999, "\u{4e5d}\u{5343}\u{4e5d}\u{767e}\u{4e5d}\u{5341}\u{4e5d}",
            "\u{4e5d}\u{9621}\u{4e5d}\u{767e}\u{4e5d}\u{62fe}\u{4e5d}"),
    ] {
        for (name, expected) in [("japanese-informal", informal), ("japanese-formal", formal)] {
            for index in [value, -value] {
                let body = if index < 0 { format!("\u{30de}\u{30a4}\u{30ca}\u{30b9}{expected}") }
                    else { expected.to_string() };
                assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                    Some(format!("{body}\u{3001}")), "{name} / {index}");
                let counters = HashMap::from([("n".to_string(), vec![index])]);
                let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
                assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
                    body, "{name} / {index}");
            }
        }
    }
    for (index, body) in [
        (10000, "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
        (-10000, "-10000"),
        (i32::MAX, "\u{4e8c}\u{4e00}\u{56db}\u{4e03}\u{56db}\u{516b}\u{4e09}\u{516d}\u{56db}\u{4e03}"),
        (i32::MIN, "-2147483648"),
    ] {
        for name in ["japanese-informal", "JAPANESE-FORMAL"] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                Some(format!("{body}\u{3001}")), "{name} / {index}");
        }
    }
}

#[test]
fn japanese_catalogue_extends_reuses_descriptors_and_fallback_representation() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(r#"
        @counter-style inherited { system:extends japanese-informal; prefix:'['; suffix:']'; }
        @counter-style padded { system:extends japanese-formal; pad:6 '0'; negative:'(' ')'; }
        @counter-style bounded { system:extends japanese-informal; range:1 10; fallback:upper-roman; }
    "#);
    for (name, value, marker, body) in [
        ("inherited", -10, "[\u{30de}\u{30a4}\u{30ca}\u{30b9}\u{5341}]",
            "\u{30de}\u{30a4}\u{30ca}\u{30b9}\u{5341}"),
        ("inherited", 10000, "[\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}]",
            "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
        ("inherited", -10000, "[-10000]", "-10000"),
        ("padded", -10, "(00\u{58f1}\u{62fe})\u{3001}", "(00\u{58f1}\u{62fe})"),
        ("bounded", 11, "XI\u{3001}", "XI"),
    ] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(), Some(marker));
        let counters = HashMap::from([("n".to_string(), vec![value])]);
        let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
    }
    sheet.parse_and_add("@counter-style cjk-decimal { system:cyclic; symbols:X; prefix:'{'; suffix:'}'; }");
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 10000).as_deref(), Some("[X]"));
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "japanese-formal", -10000).as_deref(), Some("X\u{3001}"));
}

#[test]
fn japanese_catalogue_streamed_override_replaces_retained_marker_and_generated_text() {
    let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>
        @counter-style inherited { system:extends japanese-informal; prefix:'['; suffix:']'; }
        ol {list-style:inherited inside}
        li::before {content:counter(list-item,inherited)}
        </style><ol start=10><li id=item>Entry</li>"#);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("item").unwrap();
    let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
        node.children.iter().find(|child| child.tag == "::before").unwrap());
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "[\u{5341}]");
    assert_eq!(generated(item), "\u{5341}");
    frame.feed_html_chunk(br#"<style>@counter-style JAPANESE-INFORMAL {
        system:cyclic; symbols:X; }</style>"#);
    frame.update_frame();
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "[X]");
    assert_eq!(generated(item), "X");
}

#[test]
fn japanese_catalogue_unchanged_frames_retain_resolved_output() {
    let catalogue = predefined_counter_styles();
    let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
    frame.load_html(include_str!("../../examples/html/counter_japanese_catalogue.html"));
    frame.update_frame();
    let id = frame.doc.get_element_by_id("informal").unwrap();
    let item = frame.doc.get_box_by_id(id).unwrap();
    let previous = item.style.clone();
    assert_eq!(previous.marker_content, "\u{5343}\u{767e}\u{5341}\u{4e00}\u{3001}");
    let generated_id = frame.doc.get_element_by_id("generated").unwrap();
    let describe = |node: &WebCore| format!(
        "tag={:?} node_id={} before_style={:?} before_content={:?} children={:?}",
        node.tag, node.node_id,
        node.style.before_style.as_ref().map(|style|
            (style.display, &style.width, &style.rare().content)),
        node.style.before_content,
        node.children.iter().map(|child| (child.tag.as_str(), child.node_id)).collect::<Vec<_>>(),
    );
    let first = crate::tests::harness::find_box(&frame.doc.root, &|node|
        node.attributes.get("id").is_some_and(|id| id == "generated"));
    assert!(generated_id > 0, "get_element_by_id returned zero; first={:?}", first.map(&describe));
    assert!(first.is_some(), "generated ID {generated_id} has no matching render-tree attribute");
    let first = first.unwrap();
    assert_eq!(first.tag, "p", "first matching node: {}", describe(first));
    assert_eq!(first.node_id, generated_id, "first matching node: {}", describe(first));
    let generated_box = frame.doc.get_box_by_id(generated_id);
    assert!(generated_box.is_some(), "get_box_by_id({generated_id}) failed; first={}", describe(first));
    let generated = generated_box.unwrap().style.clone();
    assert_eq!(generated.before_content,
        "\u{30de}\u{30a4}\u{30ca}\u{30b9}\u{5341} / \u{30de}\u{30a4}\u{30ca}\u{30b9}\u{58f1}\u{62fe} ",
        "generated source: {}", describe(generated_box.unwrap()));
    let generation = frame.doc.layout_generation;
    for _ in 0..8 {
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(std::sync::Arc::ptr_eq(&previous, &frame.doc.get_box_by_id(id).unwrap().style));
        let current_box = frame.doc.get_box_by_id(generated_id);
        assert!(current_box.is_some(), "unchanged-frame lookup failed for {generated_id}; first={:?}",
            crate::tests::harness::find_box(&frame.doc.root, &|node|
                node.attributes.get("id").is_some_and(|id| id == "generated")).map(&describe));
        let current = &current_box.unwrap().style;
        assert!(std::sync::Arc::ptr_eq(&generated, current), "generated style changed: {}", describe(current_box.unwrap()));
        assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
    }
}

#[test]
fn korean_catalogue_resolves_additive_zero_sign_space_suffix_and_fallback() {
    let sheet = Stylesheet::default();
    for (name, cases) in [
        ("korean-hangul-formal", [
            "\u{c601}", "\u{c77c}", "\u{c77c}\u{c2ed}", "\u{c77c}\u{bc31}\u{c77c}",
            "\u{c77c}\u{cc9c}\u{c77c}\u{bc31}\u{c77c}\u{c2ed}\u{c77c}",
            "\u{ad6c}\u{cc9c}\u{ad6c}\u{bc31}\u{ad6c}\u{c2ed}\u{ad6c}",
        ]),
        ("korean-hanja-informal", [
            "\u{96f6}", "\u{4e00}", "\u{5341}", "\u{767e}\u{4e00}",
            "\u{5343}\u{767e}\u{5341}\u{4e00}",
            "\u{4e5d}\u{5343}\u{4e5d}\u{767e}\u{4e5d}\u{5341}\u{4e5d}",
        ]),
        ("korean-hanja-formal", [
            "\u{96f6}", "\u{58f9}", "\u{58f9}\u{62fe}", "\u{58f9}\u{767e}\u{58f9}",
            "\u{58f9}\u{4edf}\u{58f9}\u{767e}\u{58f9}\u{62fe}\u{58f9}",
            "\u{4e5d}\u{4edf}\u{4e5d}\u{767e}\u{4e5d}\u{62fe}\u{4e5d}",
        ]),
    ] {
        let catalogue = predefined_counter_styles();
        let rule = &catalogue[name];
        assert_eq!(rule.additive_symbols.as_ref().unwrap().len(), 37);
        assert_eq!(rule.negative.as_ref().unwrap().before.as_text(), Some("\u{b9c8}\u{c774}\u{b108}\u{c2a4} "));
        assert_eq!(rule.suffix.as_ref().unwrap().as_text(), Some(", "));
        for (value, expected) in [0, 1, 10, 101, 1111, 9999].into_iter().zip(cases) {
            for index in [value, -value] {
                let body = if index < 0 { format!("\u{b9c8}\u{c774}\u{b108}\u{c2a4} {expected}") }
                    else { expected.to_string() };
                assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                    Some(format!("{body}, ")), "{name} / {index}");
                let counters = HashMap::from([("n".to_string(), vec![index])]);
                let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
                assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
                    body, "{name} / {index}");
                assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
            }
        }
        for (index, body) in [
            (10000, "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
            (-10000, "-10000"),
            (i32::MAX, "\u{4e8c}\u{4e00}\u{56db}\u{4e03}\u{56db}\u{516b}\u{4e09}\u{516d}\u{56db}\u{4e03}"),
            (i32::MIN, "-2147483648"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                Some(format!("{body}, ")), "{name} / {index}");
        }
    }
}

#[test]
fn korean_catalogue_extends_preserves_wrappers_padding_and_fallback_overrides() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(r#"
        @counter-style inherited { system:extends KOREAN-HANGUL-FORMAL; prefix:'['; suffix:']'; }
        @counter-style padded { system:extends korean-hangul-formal; pad:6 '0'; negative:'(' ')'; }
        @counter-style bounded { system:extends korean-hanja-informal; range:1 10; fallback:upper-roman; }
    "#);
    for (name, value, marker, body) in [
        ("inherited", -10, "[\u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{c77c}\u{c2ed}]",
            "\u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{c77c}\u{c2ed}"),
        ("inherited", 10000, "[\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}]",
            "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
        ("inherited", -10000, "[-10000]", "-10000"),
        ("padded", -10, "(00\u{c77c}\u{c2ed}), ", "(00\u{c77c}\u{c2ed})"),
        ("bounded", 11, "XI, ", "XI"),
    ] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(), Some(marker));
        let counters = HashMap::from([("n".to_string(), vec![value])]);
        let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
    }
    let counters = HashMap::from([("n".to_string(), vec![1, 10])]);
    let template = crate::css::resolve_content_value("counters(n,'.',korean-hanja-formal)");
    assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
        "\u{58f9}.\u{58f9}\u{62fe}");
    sheet.parse_and_add("@counter-style cjk-decimal { system:cyclic; symbols:X; prefix:'{'; suffix:'}'; }");
    for name in ["korean-hangul-formal", "korean-hanja-informal", "korean-hanja-formal"] {
        for value in [-10000, 10000] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(), Some("X, "));
        }
    }
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 10000).as_deref(), Some("[X]"));
}

#[test]
fn korean_catalogue_streamed_override_updates_retained_marker_and_generated_text() {
    let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>
        ol {list-style:korean-hangul-formal inside}
        li::before {content:counter(list-item,korean-hangul-formal)}
        </style><ol start=-10><li id=item>Entry</li>"#);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("item").unwrap();
    let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
        node.children.iter().find(|child| child.tag == "::before").unwrap());
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "\u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{c77c}\u{c2ed}, ");
    assert_eq!(generated(item), "\u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{c77c}\u{c2ed}");
    frame.feed_html_chunk(br#"<style>@counter-style KOREAN-HANGUL-FORMAL {
        system:cyclic; symbols:X; }</style>"#);
    frame.update_frame();
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "X. ");
    assert_eq!(generated(item), "X");
}

#[test]
fn korean_catalogue_unchanged_frames_retain_resolved_output() {
    let catalogue = predefined_counter_styles();
    let mut frame = crate::frame::EngineFrame::empty(1000.0, 900.0);
    frame.load_html(include_str!("../../examples/html/counter_korean_catalogue.html"));
    frame.update_frame();
    let id = frame.doc.get_element_by_id("hangul").unwrap();
    let previous = frame.doc.get_box_by_id(id).unwrap().style.clone();
    assert_eq!(previous.marker_content, "\u{c77c}\u{cc9c}\u{c77c}\u{bc31}\u{c77c}\u{c2ed}\u{c77c}, ");
    let generated_id = frame.doc.get_element_by_id("generated").unwrap();
    let generated = frame.doc.get_box_by_id(generated_id).unwrap().style.clone();
    assert_eq!(generated.before_content,
        "\u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{c77c}\u{c2ed} / \u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{5341} / \u{b9c8}\u{c774}\u{b108}\u{c2a4} \u{58f9}\u{62fe} ");
    let generation = frame.doc.layout_generation;
    for _ in 0..8 {
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(std::sync::Arc::ptr_eq(&previous, &frame.doc.get_box_by_id(id).unwrap().style));
        assert!(std::sync::Arc::ptr_eq(&generated, &frame.doc.get_box_by_id(generated_id).unwrap().style));
        assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
    }
}

#[test]
fn chinese_catalogue_required_examples_use_zero_elision_signs_and_fallback() {
    let sheet = Stylesheet::default();
    for (name, negative, cases) in [
        ("simp-chinese-informal", "\u{8d1f}", [
            "\u{96f6}", "\u{5341}", "\u{5341}\u{4e5d}", "\u{4e8c}\u{5341}",
            "\u{4e00}\u{767e}\u{96f6}\u{4e00}", "\u{4e00}\u{5343}\u{96f6}\u{4e00}",
            "\u{4e00}\u{5343}\u{96f6}\u{4e00}\u{5341}",
            "\u{4e00}\u{5343}\u{4e00}\u{767e}\u{4e00}\u{5341}\u{4e00}",
        ]),
        ("simp-chinese-formal", "\u{8d1f}", [
            "\u{96f6}", "\u{58f9}\u{62fe}", "\u{58f9}\u{62fe}\u{7396}", "\u{8d30}\u{62fe}",
            "\u{58f9}\u{4f70}\u{96f6}\u{58f9}", "\u{58f9}\u{4edf}\u{96f6}\u{58f9}",
            "\u{58f9}\u{4edf}\u{96f6}\u{58f9}\u{62fe}",
            "\u{58f9}\u{4edf}\u{58f9}\u{4f70}\u{58f9}\u{62fe}\u{58f9}",
        ]),
        ("trad-chinese-informal", "\u{8ca0}", [
            "\u{96f6}", "\u{5341}", "\u{5341}\u{4e5d}", "\u{4e8c}\u{5341}",
            "\u{4e00}\u{767e}\u{96f6}\u{4e00}", "\u{4e00}\u{5343}\u{96f6}\u{4e00}",
            "\u{4e00}\u{5343}\u{96f6}\u{4e00}\u{5341}",
            "\u{4e00}\u{5343}\u{4e00}\u{767e}\u{4e00}\u{5341}\u{4e00}",
        ]),
        ("trad-chinese-formal", "\u{8ca0}", [
            "\u{96f6}", "\u{58f9}\u{62fe}", "\u{58f9}\u{62fe}\u{7396}", "\u{8cb3}\u{62fe}",
            "\u{58f9}\u{4f70}\u{96f6}\u{58f9}", "\u{58f9}\u{4edf}\u{96f6}\u{58f9}",
            "\u{58f9}\u{4edf}\u{96f6}\u{58f9}\u{62fe}",
            "\u{58f9}\u{4edf}\u{58f9}\u{4f70}\u{58f9}\u{62fe}\u{58f9}",
        ]),
    ] {
        for (value, expected) in [0, 10, 19, 20, 101, 1001, 1010, 1111].into_iter().zip(cases) {
            for index in [value, -value] {
                let body = if index < 0 { format!("{negative}{expected}") } else { expected.to_string() };
                assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                    Some(format!("{body}\u{3001}")), "{name} / {index}");
                let counters = HashMap::from([("n".to_string(), vec![index])]);
                let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
                assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
            }
        }
        for (index, body) in [
            (10000, "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
            (-10000, "-10000"),
            (i32::MIN, "-2147483648"),
            (i32::MAX, "\u{4e8c}\u{4e00}\u{56db}\u{4e03}\u{56db}\u{516b}\u{4e09}\u{516d}\u{56db}\u{4e03}"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, index),
                Some(format!("{body}\u{3001}")), "{name} / {index}");
        }
    }
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "CJK-IDEOGRAPHIC", -19).as_deref(),
        Some("\u{8ca0}\u{5341}\u{4e5d}\u{3001}"));
}

#[test]
fn chinese_catalogue_required_range_matches_decimal_string_reference() {
    // Apply the spec's decimal-string steps independently of the place-value formatter.
    fn reference(value: i32, digits: &[char], markers: &[char], informal: bool) -> String {
        if value == 0 { return digits[0].to_string(); }
        let decimal = value.to_string();
        let bytes = decimal.as_bytes();
        let last = bytes.iter().rposition(|digit| *digit != b'0').unwrap();
        let mut out = String::new();
        let mut previous_zero = false;
        for (position, &byte) in bytes[..=last].iter().enumerate() {
            let digit = (byte - b'0') as usize;
            if digit == 0 {
                if !previous_zero { out.push(digits[0]); }
                previous_zero = true;
                continue;
            }
            previous_zero = false;
            if !(informal && (10..=19).contains(&value) && position == 0) {
                out.push(digits[digit]);
            }
            let power = bytes.len() - position - 1;
            if power != 0 { out.push(markers[power - 1]); }
        }
        out
    }
    let sheet = Stylesheet::default();
    let catalogue = predefined_counter_styles();
    let mut resolver = CounterStyleResolver::default();
    for (name, digits, markers, negative, algorithm) in [
        ("simp-chinese-informal", "\u{96f6}\u{4e00}\u{4e8c}\u{4e09}\u{56db}\u{4e94}\u{516d}\u{4e03}\u{516b}\u{4e5d}",
            "\u{5341}\u{767e}\u{5343}", "\u{8d1f}", PredefinedCounterAlgorithm::ChineseInformal),
        ("trad-chinese-informal", "\u{96f6}\u{4e00}\u{4e8c}\u{4e09}\u{56db}\u{4e94}\u{516d}\u{4e03}\u{516b}\u{4e5d}",
            "\u{5341}\u{767e}\u{5343}", "\u{8ca0}", PredefinedCounterAlgorithm::ChineseInformal),
        ("simp-chinese-formal", "\u{96f6}\u{58f9}\u{8d30}\u{53c1}\u{8086}\u{4f0d}\u{9646}\u{67d2}\u{634c}\u{7396}",
            "\u{62fe}\u{4f70}\u{4edf}", "\u{8d1f}", PredefinedCounterAlgorithm::ChineseFormal),
        ("trad-chinese-formal", "\u{96f6}\u{58f9}\u{8cb3}\u{53c3}\u{8086}\u{4f0d}\u{9678}\u{67d2}\u{634c}\u{7396}",
            "\u{62fe}\u{4f70}\u{4edf}", "\u{8ca0}", PredefinedCounterAlgorithm::ChineseFormal),
    ] {
        let rule = &catalogue[name];
        assert_eq!(rule.predefined_algorithm, Some(algorithm));
        let symbols = rule.symbols.as_ref().unwrap();
        assert_eq!(symbols.len(), 13);
        assert!(std::sync::Arc::ptr_eq(symbols, rule.clone().symbols.as_ref().unwrap()));
        let digits: Vec<char> = digits.chars().collect();
        let markers: Vec<char> = markers.chars().collect();
        for value in 0..=9999 {
            let expected = reference(value, &digits, &markers,
                algorithm == PredefinedCounterAlgorithm::ChineseInformal);
            for index in [value, -value] {
                let sign = if index < 0 { negative } else { "" };
                assert_eq!(resolve_counter_style_marker_with_resolver(&sheet, name, index, &mut resolver),
                    Some(format!("{sign}{expected}\u{3001}")), "{name} / {index}");
            }
        }
    }
    assert_eq!(resolver.parses, 4);
    assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
}

#[test]
fn chinese_catalogue_extends_auto_range_padding_fallback_and_author_overrides() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(r#"
        @counter-style inherited { system:extends SIMP-CHINESE-FORMAL; prefix:'['; suffix:']'; }
        @counter-style padded { system:extends trad-chinese-formal; pad:6 '0'; negative:'(' ')'; }
        @counter-style auto-range { system:extends simp-chinese-informal; range:auto; }
        @counter-style wider { system:extends trad-chinese-formal; range:infinite infinite; fallback:upper-roman; }
        @counter-style bounded { system:extends trad-chinese-formal; range:1 10; fallback:upper-roman; }
    "#);
    assert!(sheet.counter_styles.iter().all(|rule| rule.predefined_algorithm.is_none()));
    for (name, value, marker, body) in [
        ("inherited", 2, "[\u{8d30}]", "\u{8d30}"),
        ("padded", -10, "(00\u{58f9}\u{62fe})\u{3001}", "(00\u{58f9}\u{62fe})"),
        ("auto-range", 0, "\u{96f6}\u{3001}", "\u{96f6}"),
        ("auto-range", 10000, "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}\u{3001}",
            "\u{4e00}\u{3007}\u{3007}\u{3007}\u{3007}"),
        ("wider", 10000, "10000\u{3001}", "10000"),
        ("bounded", 11, "XI\u{3001}", "XI"),
    ] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(), Some(marker));
        let counters = HashMap::from([("n".to_string(), vec![value])]);
        let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
    }
    let counters = HashMap::from([("n".to_string(), vec![10, 101])]);
    let template = crate::css::resolve_content_value("counters(n,'.',simp-chinese-informal)");
    assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
        "\u{5341}.\u{4e00}\u{767e}\u{96f6}\u{4e00}");
    sheet.parse_and_add("@counter-style cjk-decimal { system:cyclic; symbols:X; prefix:'{'; suffix:'}'; }");
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 10000).as_deref(), Some("[X]"));
    sheet.parse_and_add("@media(max-width:500px) { @counter-style TRAD-CHINESE-INFORMAL { system:cyclic; symbols:Y; suffix:'!' } }");
    for width in [900.0, 300.0, 900.0] {
        sheet.counter_style_viewport = (width, 500.0);
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "cjk-ideographic", 101).as_deref(),
            Some(if width > 500.0 { "\u{4e00}\u{767e}\u{96f6}\u{4e00}\u{3001}" } else { "Y!" }));
    }
    sheet.parse_and_add("@counter-style simp-chinese-formal { system:numeric; symbols:'0' '1'; }");
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 5).as_deref(), Some("[101]"));
}

#[test]
fn chinese_catalogue_streamed_override_updates_retained_marker_and_generated_text() {
    let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>
        ol {list-style:trad-chinese-formal inside}
        li::before {content:counter(list-item,trad-chinese-formal)}
        </style><ol start=1001><li id=item>Entry</li>"#);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("item").unwrap();
    let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
        node.children.iter().find(|child| child.tag == "::before").unwrap());
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "\u{58f9}\u{4edf}\u{96f6}\u{58f9}\u{3001}");
    assert_eq!(generated(item), "\u{58f9}\u{4edf}\u{96f6}\u{58f9}");
    frame.feed_html_chunk(br#"<style>@counter-style TRAD-CHINESE-FORMAL {
        system:cyclic; symbols:X; prefix:'['; suffix:']'; }</style>"#);
    frame.update_frame();
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "[X]");
    assert_eq!(generated(item), "X");
}

#[test]
fn chinese_catalogue_unchanged_frames_retain_resolved_output() {
    let catalogue = predefined_counter_styles();
    let mut frame = crate::frame::EngineFrame::empty(1000.0, 900.0);
    frame.load_html(include_str!("../../examples/html/counter_chinese_catalogue.html"));
    frame.update_frame();
    let id = frame.doc.get_element_by_id("informal").unwrap();
    let previous = frame.doc.get_box_by_id(id).unwrap().style.clone();
    assert_eq!(previous.marker_content, "\u{4e00}\u{5343}\u{96f6}\u{4e00}\u{3001}");
    let generated_id = frame.doc.get_element_by_id("generated").unwrap();
    let generated = frame.doc.get_box_by_id(generated_id).unwrap().style.clone();
    assert_eq!(generated.before_content,
        "\u{8d1f}\u{8d30}\u{4edf}\u{53c1}\u{4f70}\u{8086}\u{62fe}\u{9646} / \u{8ca0}\u{8cb3}\u{4edf}\u{53c3}\u{4f70}\u{8086}\u{62fe}\u{9678} ");
    let generation = frame.doc.layout_generation;
    for _ in 0..8 {
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(std::sync::Arc::ptr_eq(&previous, &frame.doc.get_box_by_id(id).unwrap().style));
        assert!(std::sync::Arc::ptr_eq(&generated, &frame.doc.get_box_by_id(generated_id).unwrap().style));
        assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
    }
}

#[test]
fn ethiopic_catalogue_required_examples_preserve_group_rules_suffix_and_fallback() {
    let sheet = Stylesheet::default();
    let rule = &predefined_counter_styles()["ethiopic-numeric"];
    assert_eq!(rule.predefined_algorithm, Some(PredefinedCounterAlgorithm::EthiopicNumeric));
    assert_eq!(rule.symbols.as_ref().unwrap().len(), 20);
    assert_eq!(rule.suffix.as_ref().unwrap().as_text(), Some("/ "));
    for (value, body) in [
        (1, "\u{1369}"), (2, "\u{136a}"), (9, "\u{1371}"), (10, "\u{1372}"),
        (11, "\u{1372}\u{1369}"), (43, "\u{1375}\u{136b}"),
        (77, "\u{1378}\u{136f}"), (99, "\u{137a}\u{1371}"),
        (100, "\u{137b}"), (101, "\u{137b}\u{1369}"),
        (222, "\u{136a}\u{137b}\u{1373}\u{136a}"),
        (999, "\u{1371}\u{137b}\u{137a}\u{1371}"), (1000, "\u{1372}\u{137b}"),
        (10000, "\u{137c}"), (10001, "\u{137c}\u{1369}"), (10100, "\u{137c}\u{137b}"),
        (1000001, "\u{137b}\u{137c}\u{1369}"), (100000000, "\u{137c}\u{137c}"),
        (78010092, "\u{1378}\u{1370}\u{137b}\u{1369}\u{137c}\u{137a}\u{136a}"),
    ] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "ETHIOPIC-NUMERIC", value),
            Some(format!("{body}/ ")), "{value}");
        let counters = HashMap::from([("n".to_string(), vec![value])]);
        let template = crate::css::resolve_content_value("counter(n,ethiopic-numeric)");
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
    }
    for value in [0, -1, i32::MIN] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "ethiopic-numeric", value),
            Some(format!("{value}/ ")));
    }
    // The spec's larger example exercises the formatter, not the i32 counter-state API.
    assert_eq!(predefined_counter_algorithms::format(PredefinedCounterAlgorithm::EthiopicNumeric,
        780100000092, rule.symbols.as_ref().unwrap()).unwrap().text_content(),
        "\u{1378}\u{1370}\u{137b}\u{1369}\u{137c}\u{137c}\u{137a}\u{136a}");
}

#[test]
fn ethiopic_catalogue_matches_independent_four_digit_group_reference() {
    fn pair(value: u64) -> String {
        let mut out = String::new();
        if value / 10 != 0 { out.push(char::from_u32(0x1371 + (value / 10) as u32).unwrap()); }
        if value % 10 != 0 { out.push(char::from_u32(0x1368 + (value % 10) as u32).unwrap()); }
        out
    }
    fn group(value: u64, leading: bool) -> String {
        if value >= 10000 {
            return format!("{}\u{137c}{}", group(value / 10000, leading), group(value % 10000, false));
        }
        let mut out = String::new();
        if value / 100 != 0 {
            if value / 100 != 1 { out.push_str(&pair(value / 100)); }
            out.push('\u{137b}');
        }
        let tail = value % 100;
        if tail != 0 && !(leading && value == 1) { out.push_str(&pair(tail)); }
        out
    }
    let reference = |value: u64| if value == 1 { "\u{1369}".to_string() } else { group(value, true) };
    let sheet = Stylesheet::default();
    let catalogue = predefined_counter_styles();
    let rule = &catalogue["ethiopic-numeric"];
    let symbols = rule.symbols.as_ref().unwrap();
    assert!(std::sync::Arc::ptr_eq(symbols, rule.clone().symbols.as_ref().unwrap()));
    let mut resolver = CounterStyleResolver::default();
    for value in (1..=100000).chain([78010092, 100000000, 1000000000, i32::MAX]) {
        assert_eq!(resolve_counter_style_marker_with_resolver(&sheet, "ethiopic-numeric", value, &mut resolver),
            Some(format!("{}/ ", reference(value as u64))), "{value}");
    }
    assert_eq!(resolver.parses, 1);
    assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
    assert_eq!(predefined_counter_algorithms::format(PredefinedCounterAlgorithm::EthiopicNumeric,
        i64::MAX, symbols).unwrap().text_content(), reference(i64::MAX as u64));
}

#[test]
fn ethiopic_catalogue_extends_auto_range_padding_and_author_overrides() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(r#"
        @counter-style inherited { system:extends ETHIOPIC-NUMERIC; prefix:'['; suffix:']'; }
        @counter-style padded { system:extends ethiopic-numeric; pad:4 '0'; }
        @counter-style signed { system:extends ethiopic-numeric; range:infinite infinite; negative:'(' ')'; pad:4 '0'; }
        @counter-style auto-range { system:extends ethiopic-numeric; range:auto; }
        @counter-style bounded { system:extends ethiopic-numeric; range:1 9; fallback:lower-roman; }
        @counter-style cjk-fallback { system:extends ethiopic-numeric; fallback:cjk-decimal; }
    "#);
    for (name, value, marker, body) in [
        ("inherited", 100, "[\u{137b}]", "\u{137b}"),
        ("inherited", 0, "[0]", "0"),
        ("padded", 100, "000\u{137b}/ ", "000\u{137b}"),
        ("signed", -100, "(0\u{137b})/ ", "(0\u{137b})"),
        ("auto-range", -1, "-1/ ", "-1"),
        ("bounded", 10, "x/ ", "x"),
        ("cjk-fallback", 0, "\u{3007}/ ", "\u{3007}"),
    ] {
        assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(), Some(marker));
        let counters = HashMap::from([("n".to_string(), vec![value])]);
        let template = crate::css::resolve_content_value(&format!("counter(n,{name})"));
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), body);
    }
    let counters = HashMap::from([("n".to_string(), vec![1, 100, 10000])]);
    let template = crate::css::resolve_content_value("counters(n,'.',ethiopic-numeric)");
    assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
        "\u{1369}.\u{137b}.\u{137c}");
    sheet.parse_and_add("@counter-style ethiopic-numeric { system:cyclic; symbols:X; }");
    assert!(sheet.counter_styles.last().unwrap().predefined_algorithm.is_none());
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 100).as_deref(), Some("[X]"));
    assert_eq!(resolve_custom_counter_style_marker(&sheet, "ethiopic-numeric", -1).as_deref(), Some("X. "));
}

#[test]
fn ethiopic_catalogue_streamed_override_updates_retained_marker_and_generated_text() {
    let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>
        ol {list-style:ethiopic-numeric inside}
        li::before {content:counter(list-item,ethiopic-numeric)}
        </style><ol start=100><li id=item>Entry</li>"#);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("item").unwrap();
    let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
        node.children.iter().find(|child| child.tag == "::before").unwrap());
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "\u{137b}/ ");
    assert_eq!(generated(item), "\u{137b}");
    frame.feed_html_chunk(br#"<style>@counter-style ETHIOPIC-NUMERIC {
        system:cyclic; symbols:X; }</style>"#);
    frame.update_frame();
    let item = frame.doc.get_box_by_id(id).unwrap();
    assert_eq!(item.style.marker_content, "X. ");
    assert_eq!(generated(item), "X");
}

#[test]
fn ethiopic_catalogue_unchanged_frames_retain_resolved_output() {
    let catalogue = predefined_counter_styles();
    let mut frame = crate::frame::EngineFrame::empty(1000.0, 900.0);
    frame.load_html(include_str!("../../examples/html/counter_ethiopic_catalogue.html"));
    frame.update_frame();
    let id = frame.doc.get_element_by_id("example").unwrap();
    let previous = frame.doc.get_box_by_id(id).unwrap().style.clone();
    assert_eq!(previous.marker_content, "\u{1378}\u{1370}\u{137b}\u{1369}\u{137c}\u{137a}\u{136a}/ ");
    let generated_id = frame.doc.get_element_by_id("generated").unwrap();
    let generated = frame.doc.get_box_by_id(generated_id).unwrap().style.clone();
    assert_eq!(generated.before_content, "\u{1378}\u{1370}\u{137b}\u{1369}\u{137c}\u{137a}\u{136a} ");
    let generation = frame.doc.layout_generation;
    for _ in 0..8 {
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(std::sync::Arc::ptr_eq(&previous, &frame.doc.get_box_by_id(id).unwrap().style));
        assert!(std::sync::Arc::ptr_eq(&generated, &frame.doc.get_box_by_id(generated_id).unwrap().style));
        assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
    }
}
