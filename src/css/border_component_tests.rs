use crate::css::{apply_css_value, apply_property, finalize_current_color, finalize_logical,
    properties::resolve, rule::pre_parse_value, supports_condition_matches};
use crate::types::{BorderStyle, Color, ComputedStyle, CssLength};

#[test]
fn border_component_tokens_nonzero_adjacent_width_color_serial_compiled_supports() {
    for property in ["border", "border-top", "border-right", "border-bottom", "border-left",
        "border-block", "border-inline", "border-inline-start", "border-block-end"] {
        for (compact, spaced) in [("solid 8px#d33a2c", "solid 8px #d33a2c"),
            ("#d33a2c 8px solid", "#d33a2c 8px solid"),
            ("solid calc(4px + 4px)#d33a2c", "solid calc(4px + 4px) #d33a2c"),
            ("solid/**/8px/**/#d33a2c", "solid 8px #d33a2c"),
            (r"\73 olid 8\70 x#d33a2c", "solid 8px #d33a2c")]
        {
            assert!(supports_condition_matches(&format!("({property}:{compact})")), "{property}: {compact}");
            let mut reference = ComputedStyle::default();
            apply_property(&mut reference, "color", "blue");
            let mut serial = reference.clone();
            let mut compiled = reference.clone();
            apply_property(&mut reference, property, spaced);
            apply_property(&mut serial, property, compact);
            let id = resolve(property);
            apply_css_value(&mut compiled, id, &pre_parse_value(id, compact));
            for style in [&mut reference, &mut serial, &mut compiled] {
                finalize_logical(style);
                finalize_current_color(style);
            }
            assert_eq!(serial, reference, "serial {property}: {compact}");
            assert_eq!(compiled, reference, "compiled {property}: {compact}");
        }
    }
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "color", "blue");
    apply_property(&mut style, "border", "solid 8px#d33a2c");
    finalize_current_color(&mut style);
    assert_eq!(style.border.border_left_width, CssLength::Px(8.0));
    assert_eq!(style.border.border_left_style, BorderStyle::Solid);
    assert_eq!(style.border.border_left_color, Color::rgb(211, 58, 44));
}

#[test]
fn border_component_tokens_lists_longhands_and_current_color_ownership() {
    for (property, compact, spaced) in [
        ("border-color", "#123#456#789#abc", "#123 #456 #789 #abc"),
        ("border-color", "currentColor/**/#d33a2c", "currentColor #d33a2c"),
        ("border-color", "rgb(1 2 3)rgb(4 5 6)", "rgb(1 2 3) rgb(4 5 6)"),
        ("border-width", "calc(1px)calc(2px)", "calc(1px) calc(2px)"),
        ("border-inline-width", "calc(3px)calc(4px)", "calc(3px) calc(4px)"),
        ("border-block-color", "#123#456", "#123 #456"),
        ("border-top-color", "#d33a2c", "#d33a2c"),
        ("border-top-width", "8px", "8px"),
    ] {
        assert!(supports_condition_matches(&format!("({property}:{compact})")));
        let mut actual = ComputedStyle::default();
        apply_property(&mut actual, "color", "green");
        let mut expected = actual.clone();
        apply_property(&mut actual, property, compact);
        apply_property(&mut expected, property, spaced);
        finalize_logical(&mut actual);
        finalize_logical(&mut expected);
        finalize_current_color(&mut actual);
        finalize_current_color(&mut expected);
        assert_eq!(actual, expected, "{property}: {compact}");
    }
}

#[test]
fn border_component_tokens_reject_duplicates_and_merged_lexical_tokens_atomically() {
    for (property, value) in [("border", "solid 8px#123#456"),
        ("border", "solid 8px8px#123"), ("border", "solid8px#123"),
        ("border", "solid 8px#123 dashed"), ("border", "solid -8px#123"),
        ("border", "solid 8%#123"), ("border-top-color", "#123#456"),
        ("border-top-width", "calc(1px)calc(2px)"),
        ("border-inline-color", "#123#456#789")]
    {
        assert!(!supports_condition_matches(&format!("({property}:{value})")), "{property}: {value}");
        let mut actual = ComputedStyle::default();
        apply_property(&mut actual, "border", "5px dotted blue");
        let expected = actual.clone();
        apply_property(&mut actual, property, value);
        assert_eq!(actual, expected, "{property}: {value}");
        let id = resolve(property);
        apply_css_value(&mut actual, id, &pre_parse_value(id, value));
        assert_eq!(actual, expected, "compiled {property}: {value}");
    }
}

#[test]
fn border_component_tokens_cssom_expands_nonzero_hex_without_losing_color() {
    for property in ["border", "border-top", "border-left"] {
        let mut doc = crate::parse_html("<div id=s></div>");
        let id = doc.get_element_by_id("s").unwrap();
        doc.set_style_property(id, property, "solid 8px#d33a2c");
        let side = if property == "border-top" { "top" } else { "left" };
        assert_eq!(doc.get_style_property(id, &format!("border-{side}-width")).as_deref(), Some("8px"));
        assert_eq!(doc.get_style_property(id, &format!("border-{side}-style")).as_deref(), Some("solid"));
        assert_eq!(doc.get_style_property(id, &format!("border-{side}-color")).as_deref(), Some("#d33a2c"));
        let before = doc.get_attribute(id, "style").unwrap().to_owned();
        doc.set_style_property(id, property, "solid 8px#123#456");
        assert_eq!(doc.get_attribute(id, "style").unwrap(), before);
    }
}

#[test]
fn border_component_tokens_streamed_variable_updates_match_cold_content_geometry() {
    let rule = ".wrapper{box-sizing:border-box;width:192px;min-height:40px;color:blue;\
        border:solid var(--edge,8px)var(--ink,#d33a2c)}.wrapper picture{display:block}\
        .wrapper img{display:block;width:100%;height:20px}";
    fn document(rule: &str, update: &str) -> crate::Document {
        crate::parse_html(&format!("<style>{rule}{update}</style>\
            <div id=wrapper class=wrapper><picture><img id=image width=1 height=1></picture></div>"))
    }
    fn assert_geometry(doc: &crate::Document, edge: f32, color: Color) {
        let wrapper = doc.find_webcore(doc.get_element_by_id("wrapper").unwrap()).unwrap();
        let image = doc.find_webcore(doc.get_element_by_id("image").unwrap()).unwrap();
        assert_eq!(wrapper.style.border.border_left_width, CssLength::Px(edge));
        assert_eq!(wrapper.style.border.border_left_style, BorderStyle::Solid);
        assert_eq!(wrapper.style.border.border_left_color, color);
        assert!((wrapper.layout.border_rect.w - 192.0).abs() < 0.01);
        assert!((image.layout.border_rect.w - (192.0 - 2.0 * edge)).abs() < 0.01);
    }
    let mut warm = document(rule, "");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut warm, 800.0);
    assert_geometry(&warm, 8.0, Color::rgb(211, 58, 44));
    let update = ".wrapper{--edge:12px;--ink:#226644}";
    assert!(warm.add_streamed_inline_stylesheet(update.into(), String::new()));
    // As in the frame's streamed stylesheet caller, admission invalidates style.
    warm.style_dirty = true;
    engine.invalidate_cascade();
    engine.layout(&mut warm, 800.0);
    assert_geometry(&warm, 12.0, Color::rgb(34, 102, 68));
    let mut cold = document(rule, update);
    crate::layout::LayoutEngine::new().layout(&mut cold, 800.0);
    for id in ["wrapper", "image"] {
        let a = warm.find_webcore(warm.get_element_by_id(id).unwrap()).unwrap();
        let b = cold.find_webcore(cold.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(a.style, b.style, "{id}");
        assert_eq!(a.layout.border_rect, b.layout.border_rect, "{id}");
    }
    let id = warm.get_element_by_id("wrapper").unwrap();
    warm.set_style_property(id, "--edge", "6px");
    warm.set_style_property(id, "--ink", "#884422");
    engine.layout(&mut warm, 800.0);
    assert_geometry(&warm, 6.0, Color::rgb(136, 68, 34));
}
