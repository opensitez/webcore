//! `line-break` (css-text-3 §5.3), `text-rendering` (SVG 2) and
//! `touch-action` (Pointer Events 3 §9): checked grammar, storage, computed
//! values, `@supports` and discrete `allow-discrete` transitions. Values
//! from Chrome 155 (`wm5/props.html`) and WPT `css-text/parsing/line-break-*`.

use crate::html::parse_html;

#[test]
fn line_break_text_rendering_and_touch_action_cascade_and_serialize() {
    let mut doc = parse_html(r#"<style>
        #p { line-break: STRICT; text-rendering: optimizeLegibility; touch-action: pan-y pan-x }
        #q { line-break: loose; line-break: auto loose; text-rendering: geometricPrecision; text-rendering: bogus;
             touch-action: pinch-zoom; touch-action: pan-left pan-x }
        #m { touch-action: pinch-zoom pan-down pan-right } #n { touch-action: manipulation }
        </style><div id=p><span id=c></span></div><div id=q></div><div id=r></div><div id=m></div><div id=n></div>"#);
    let mut computed = |id: &str, property: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, property)
    };
    assert_eq!(computed("r", "line-break"), "auto");
    assert_eq!(computed("r", "text-rendering"), "auto");
    assert_eq!(computed("r", "touch-action"), "auto");
    assert_eq!(computed("p", "line-break"), "strict");
    assert_eq!(computed("p", "text-rendering"), "optimizelegibility");
    assert_eq!(computed("p", "touch-action"), "pan-x pan-y", "canonical order");
    assert_eq!(computed("c", "line-break"), "strict", "inherited");
    assert_eq!(computed("c", "text-rendering"), "optimizelegibility", "inherited");
    assert_eq!(computed("c", "touch-action"), "auto", "not inherited");
    // Invalid declarations drop and leave the earlier winner.
    assert_eq!(computed("q", "line-break"), "loose");
    assert_eq!(computed("q", "text-rendering"), "geometricprecision");
    assert_eq!(computed("q", "touch-action"), "pinch-zoom");
    // As specified (Chrome 155 would report `manipulation` for the
    // `pan-x pan-y pinch-zoom` set; Pointer Events 3 says "same as specified").
    assert_eq!(computed("m", "touch-action"), "pan-right pan-down pinch-zoom");
    assert_eq!(computed("n", "touch-action"), "manipulation");
    for (condition, supported) in [
        ("(line-break: anywhere)", true), ("(line-break: none)", false), ("(line-break: strict normal)", false),
        ("(line-break: after-white-space)", false), ("(text-rendering: OPTIMIZESPEED)", true),
        ("(text-rendering: crisp-edges)", false), ("(touch-action: pan-x pinch-zoom)", true),
        ("(touch-action: pan-x pan-down)", true), ("(touch-action: pan-left pan-x)", false),
        ("(touch-action: none pan-x)", false), ("(touch-action: pan-up pan-y)", false),
        ("(touch-action: pinch-zoom pinch-zoom)", false),
    ] {
        assert_eq!(crate::css::supports_condition_matches(condition), supported, "{condition}");
    }
    let id = doc.get_element_by_id("r").unwrap();
    doc.set_style_property(id, "touch-action", "pan-down pan-left");
    assert_eq!(doc.computed_style_property(id, "touch-action"), "pan-left pan-down");
    doc.set_style_property(id, "line-break", "anywhere");
    assert_eq!(doc.computed_style_property(id, "line-break"), "anywhere");
}
// Discrete `allow-discrete` transitions are covered in
// `test_animation::discrete_keyword_longhands_flip_halfway_only_with_allow_discrete`.
