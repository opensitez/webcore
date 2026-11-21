//! css-text-4 `text-autospace` and `text-spacing-trim`: cascade, inheritance,
//! computed values and `@supports` (WPT `css-text/parsing/*-computed.html`).
//! Chrome 155 accepts only `normal | no-autospace` and computes the initial
//! `text-autospace` as `no-autospace`; this follows the spec and WPT
//! (initial `normal`, full grammar).

use crate::html::parse_html;

#[test]
fn text_autospace_and_spacing_trim_cascade_inherit_and_serialize() {
    let mut doc = parse_html(r#"<style>
        #p { text-autospace: insert punctuation ideograph-alpha; text-spacing-trim: Trim-All }
        #q { text-autospace: no-autospace; text-autospace: normal insert; text-spacing-trim: allow-end }
        </style><div id=p><span id=c></span></div><div id=q></div><div id=r></div>"#);
    let mut computed = |id: &str, property: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, property)
    };
    assert_eq!(computed("r", "text-autospace"), "normal");
    assert_eq!(computed("r", "text-spacing-trim"), "normal");
    assert_eq!(computed("p", "text-autospace"), "ideograph-alpha punctuation insert");
    assert_eq!(computed("p", "text-spacing-trim"), "trim-all");
    assert_eq!(computed("c", "text-autospace"), "ideograph-alpha punctuation insert", "inherited");
    assert_eq!(computed("c", "text-spacing-trim"), "trim-all", "inherited");
    // Invalid values drop: `normal insert` keeps `no-autospace`.
    assert_eq!(computed("q", "text-autospace"), "no-autospace");
    assert_eq!(computed("q", "text-spacing-trim"), "normal");
    for (condition, supported) in [("(text-autospace: normal)", true), ("(text-autospace: replace punctuation)", true),
        ("(text-autospace: auto insert)", false), ("(text-spacing-trim: space-first)", true),
        ("(text-spacing-trim: none)", false)] {
        assert_eq!(crate::css::supports_condition_matches(condition), supported, "{condition}");
    }
    let id = doc.get_element_by_id("r").unwrap();
    doc.set_style_property(id, "text-autospace", "ideograph-numeric");
    assert_eq!(doc.get_style_property(id, "text-autospace").as_deref(), Some("ideograph-numeric"));
    assert_eq!(doc.computed_style_property(id, "text-autospace"), "ideograph-numeric");
}
