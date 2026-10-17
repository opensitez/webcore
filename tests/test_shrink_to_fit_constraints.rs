use webcore::layout::Constraints;
use webcore::{Document, Renderer};

const VALUE: &str = "alpha beta gamma delta epsilon zeta";

fn field<'a>(doc: &'a Document, id: &str) -> &'a webcore::types::WebCore {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn assert_near(actual: f32, expected: f32, context: &str) {
    assert!(
        (actual - expected).abs() < 0.1,
        "{context}: expected {expected}, got {actual}"
    );
}

#[test]
fn content_sized_textarea_shrink_to_fit_preserves_width_limits() {
    let mut renderer = Renderer::new();
    for context in ["direct", "nested", "floated", "nested-floated"] {
        for sizing in ["border-box", "content-box"] {
            for (limits, expected) in [
                ("max-width:95px", 95.0),
                ("max-width:25%", 100.0),
                ("max-width:4.75em", 95.0),
                ("min-width:130px;max-width:95px", 130.0),
            ] {
                let float = if context.contains("floated") {
                    "float:left;"
                } else {
                    ""
                };
                let textarea = format!(
                    "<textarea id=field style='field-sizing:content;box-sizing:{sizing};\
                     padding:2px;border:1px solid;{float}{limits};font:20px/30px sans-serif'>\
                     {VALUE}</textarea>"
                );
                let markup = if context.starts_with("nested") {
                    format!("<span><span>{textarea}</span></span>")
                } else {
                    textarea
                };
                let doc = renderer.load_html(
                    &format!("<div style='width:400px'>{markup}</div>"),
                    640.0,
                );
                let node = field(&doc, "field");
                let case = format!("{context}, {sizing}, {limits}");
                let actual = if sizing == "border-box" {
                    node.layout.border_rect.w
                } else {
                    node.layout.content_rect.w
                };
                assert_near(actual, expected, &case);
                assert!(node.layout.content_rect.h >= 60.0, "{case}: no wrapped rows");
            }
        }
    }
}

#[test]
fn content_sized_textarea_wraps_before_applying_height_limit() {
    let mut renderer = Renderer::new();
    for context in ["direct", "nested", "floated", "nested-floated"] {
        for sizing in ["border-box", "content-box"] {
            let float = if context.contains("floated") { "float:left;" } else { "" };
            let style = format!(
                "field-sizing:content;box-sizing:{sizing};padding:2px;border:1px solid;\
                 {float}max-width:95px;font:20px/30px sans-serif"
            );
            let fields = format!(
                "<textarea id=grow style='{style}'>{VALUE}</textarea>\
                 <textarea id=limit style='{style};max-height:60px'>{VALUE}</textarea>"
            );
            let markup = if context.starts_with("nested") {
                format!("<span><span>{fields}</span></span>")
            } else {
                fields
            };
            let doc = renderer.load_html(
                &format!("<div style='width:400px'>{markup}</div>"),
                640.0,
            );
            let case = format!("{context}, {sizing}");
            let grow = field(&doc, "grow");
            let content_width = if sizing == "border-box" { 89.0 } else { 95.0 };
            assert_near(grow.layout.content_rect.w, content_width, &case);
            assert!(grow.layout.content_rect.h >= 90.0, "{case}: no wrapped growth");
            let limit = field(&doc, "limit");
            assert_near(limit.layout.content_rect.w, content_width, &case);
            let border_height = if sizing == "border-box" { 60.0 } else { 66.0 };
            assert_near(limit.layout.border_rect.h, border_height, &case);
            assert!(
                limit.layout.scroll_height > limit.layout.content_rect.h,
                "{case}: capped rows must remain scrollable"
            );
        }
    }
}

#[test]
fn externally_forced_width_overrides_preferred_width_within_limits() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<div id=field style='width:40px;max-width:150px;height:20px;box-sizing:content-box'></div>",
        400.0,
    );
    let id = doc.get_element_by_id("field").unwrap();
    let node = doc.get_box_by_id_mut(id).unwrap();
    let mut constraints = Constraints::new(400.0, 0.0, 0.0, 16.0, 16.0);
    constraints.forced_width = Some(120.0);
    renderer.layout_engine().layout_box(node, &constraints);
    assert_near(node.layout.content_rect.w, 120.0, "external forced width");
}

#[test]
fn flex_resolved_width_overrides_preferred_width_but_respects_maximum() {
    let mut renderer = Renderer::new();
    for sizing in ["border-box", "content-box"] {
        let doc = renderer.load_html(
            &format!(
                "<div style='display:flex;width:300px'>\
                 <div id=bounded style='flex:1 1 40px;width:40px;min-width:0;\
                 max-width:120px;box-sizing:{sizing};padding:2px;border:1px solid'>A</div>\
                 <div id=remainder style='flex:1 1 40px;min-width:0'>B</div></div>"
            ),
            400.0,
        );
        let bounded = field(&doc, "bounded");
        let expected_content = if sizing == "border-box" { 114.0 } else { 120.0 };
        assert_near(bounded.layout.content_rect.w, expected_content, sizing);
        assert!(bounded.layout.content_rect.w > 40.0, "{sizing}: preferred width not overridden");
        let remainder = field(&doc, "remainder");
        assert_near(
            bounded.layout.border_rect.w + remainder.layout.border_rect.w,
            300.0,
            sizing,
        );
    }
}
