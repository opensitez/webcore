//! `-webkit-line-clamp` applicability (css-overflow-4 §5.5.1, Compat):
//! `continue: -webkit-legacy` clamps only a box whose specified `display` is
//! `-webkit-box`/`-webkit-inline-box` with `-webkit-box-orient: vertical`,
//! which then computes to `flow-root`/`inline-block`. Expected values come
//! from Chrome 155 and WPT `css-overflow/line-clamp/webkit-line-clamp-*`.

const TEXT: &str = "aaaa bbbb cccc dddd eeee ffff";

fn frame(body: &str) -> crate::frame::EngineFrame {
    let doc = crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'><style>div{{width:100px;font:16px/20px monospace}}</style>{body}</body></html>"));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    frame
}

fn height(frame: &crate::frame::EngineFrame, id: &str) -> f32 {
    frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.h
}

fn css(frame: &crate::frame::EngineFrame, id: &str, property: &str) -> String {
    frame.doc.computed_style_property_current(frame.doc.get_element_by_id(id).unwrap(), property)
}

#[test]
fn webkit_line_clamp_applies_only_to_a_vertical_webkit_box() {
    let frame = frame(&format!(r#"
<div id=a style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden">{TEXT}</div>
<div id=b style="display:block;-webkit-line-clamp:2;overflow:hidden">{TEXT}</div>
<div id=c style="display:-webkit-box;-webkit-line-clamp:2;overflow:hidden">{TEXT}</div>
<div id=d style="display:-webkit-box;-webkit-box-orient:block-axis;-webkit-line-clamp:2">{TEXT}</div>
<div id=e style="display:-webkit-inline-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden">{TEXT}</div>
<div id=f style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:5;overflow:hidden">aaaa bbbb</div>
<div id=g style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden"><div id=g1 style="-webkit-line-clamp:1">L1<br>L2<br>L3</div></div>
<div id=h style="display:-webkit-inline-box;-webkit-box-orient:vertical">x</div>
<div id=i>{TEXT}</div>
<div id=j style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;padding:5px">{TEXT}</div>
<div id=k style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;height:200px">{TEXT}</div>
"#));
    // Unclamped control, padding and a fixed height (Chrome 155: 60, 50, 200).
    assert_eq!(["i", "j", "k"].map(|id| height(&frame, id)), [60.0, 50.0, 200.0]);
    let clamp = |id: &str| {
        let style = &frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().style;
        (style.clamp_lines(), style.box_.webkit_box, style.box_.webkit_box_orient_vertical, style.rare().overflow_continue)
    };
    assert_eq!(["a", "b", "c", "d"].map(|id| clamp(id).0), [Some(2), None, None, Some(2)],
        "{:?}", ["a", "b", "c", "d"].map(clamp));
    // Chrome 155: a=40 b=60 c=60 d=40 e=40 f=20 g=40.
    assert_eq!(["a", "b", "c", "d", "e", "f", "g"].map(|id| height(&frame, id)),
        [40.0, 60.0, 60.0, 40.0, 40.0, 20.0, 40.0]);
    // The child's own `-webkit-line-clamp` is ignored (WPT -016); it holds
    // the clamp point, so it ends there (css-overflow-4 §5.4.1; Chrome 155: 40).
    assert_eq!(height(&frame, "g1"), 40.0);
    assert_eq!(["a", "b", "c", "d", "e", "h"].map(|id| css(&frame, id, "display")),
        ["flow-root", "block", "-webkit-box", "flow-root", "inline-block", "-webkit-inline-box"]);
    assert_eq!(["a", "b", "d"].map(|id| css(&frame, id, "-webkit-box-orient")), ["vertical", "horizontal", "vertical"]);
    // The clamped line takes the ellipsis.
    let a = frame.doc.find_webcore(frame.doc.get_element_by_id("a").unwrap()).unwrap();
    assert!(a.layout.line_cache.last().is_some_and(|line| line.has_clamped_continuation));
}

#[test]
fn webkit_box_orient_grammar_matches_chrome() {
    for (value, valid) in [("horizontal", true), ("vertical", true), ("inline-axis", true), ("block-axis", true),
        ("VERTICAL", true), ("bogus", false), ("vertical vertical", false), ("", false)] {
        assert_eq!(crate::css::supports_condition_matches(&format!("(-webkit-box-orient:{value})")), valid, "{value}");
    }
    let mut style = crate::ComputedStyle::default();
    crate::css::apply_property(&mut style, "-webkit-box-orient", "block-axis");
    assert!(style.box_.webkit_box_orient_vertical);
    crate::css::apply_property(&mut style, "-webkit-box-orient", "bogus");
    assert!(style.box_.webkit_box_orient_vertical, "an invalid value is dropped");
    crate::css::apply_property(&mut style, "-webkit-box-orient", "inline-axis");
    assert!(!style.box_.webkit_box_orient_vertical);
}

/// WPT `webkit-line-clamp-026` and `-048`: making the box horizontal or
/// replacing the specified `-webkit-box` removes the clamp.
#[test]
fn webkit_line_clamp_follows_dynamic_display_and_orient_changes() {
    let mut frame = frame(&format!(r#"<div id=a style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden">{TEXT}</div>"#));
    assert_eq!(height(&frame, "a"), 40.0);
    let a = frame.doc.get_element_by_id("a").unwrap();
    frame.doc.set_style_property(a, "-webkit-box-orient", "horizontal");
    frame.update_frame();
    assert_eq!(height(&frame, "a"), 60.0);
    assert_eq!(css(&frame, "a", "display"), "-webkit-box");
    frame.doc.set_style_property(a, "-webkit-box-orient", "vertical");
    frame.update_frame();
    assert_eq!(height(&frame, "a"), 40.0);
    frame.doc.set_style_property(a, "display", "block");
    frame.update_frame();
    assert_eq!((height(&frame, "a"), css(&frame, "a", "display")), (60.0, "block".to_owned()));
    frame.doc.set_style_property(a, "display", "-webkit-box");
    frame.update_frame();
    assert_eq!((height(&frame, "a"), css(&frame, "a", "display")), (40.0, "flow-root".to_owned()));
}

/// WPT `webkit-line-clamp-011`/`-012`: lines inside a descendant that
/// establishes an independent formatting context are not counted, but the
/// descendant stays inside the clamped box. Chrome 155: 140px and 100px.
#[test]
fn webkit_line_clamp_skips_independent_formatting_contexts() {
    let frame = frame(r#"
<div id=a style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:3;overflow:hidden"><div>L1<br>L2<div id=a1 style="overflow:auto;line-height:40px">L3<br>L4</div>L5<br>L6</div></div>
<div id=c style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:3;overflow:hidden">L1<br>L2<div id=c1 style="display:flow-root">L3<br>L4</div>L5<br>L6</div>
"#);
    assert_eq!([height(&frame, "a"), height(&frame, "c")], [140.0, 100.0]);
    for id in ["a1", "c1"] {
        let node = frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap();
        assert!(node.layout.line_cache.iter().all(|line| !line.has_clamped_continuation), "{id}");
    }
}
