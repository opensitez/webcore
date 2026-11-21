//! `order`, `z-index` and `opacity` math with `ex`/`ch`/`ic`/`cap`/`lh`
//! (css-values-4 §10.9 integer/number calculations): valid at parse time as
//! in Chrome 155, finalized by the fontless cascade with default ratios, then
//! measured again in layout. Expected values: Chrome 155, Arial 20px,
//! `line-height: normal`.

use super::test_grid::find_by_id;

#[test]
fn metric_scalar_math_uses_measured_font_metrics() {
    let html = r#"<!doctype html><style>body{margin:0}div{font:20px Arial;line-height:normal;position:relative}</style>
<div id=a style="z-index:calc(10ex / 9px)"></div>
<div id=b style="order:calc(10ch / 11px)"></div>
<div id=c style="opacity:calc(1ex / 20px)"></div>
<div id=d style="z-index:calc(1lh / 1px)"></div>
<div id=e style="z-index:calc(1cap / 1px)"></div>
<div id=f style="z-index:calc(1ic / 1px)"></div>
<div id=h style="opacity:calc(1lh / 40px)"></div>
<div id=g style="z-index:calc(1em / 1px)"></div>"#;
    // A renderer, for its font system: the bare harness has no measured metrics.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 800.0);
    let value = |id: &str, property: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), property);
    // 10ex = 103.7px: 11.5 rounds to 12, where a 0.5em ex gives 11.
    assert_eq!(value("a", "z-index"), "12");
    assert_eq!(value("b", "order"), "10");
    let opacity: f32 = value("c", "opacity").parse().unwrap();
    assert!((opacity - 0.518555).abs() < 0.003, "opacity {opacity}, Chrome 0.518555");
    // `normal` is Arial's 23px line, not the cascade's 1.2 (24px).
    assert_eq!(value("d", "z-index"), "23");
    assert_eq!(value("e", "z-index"), "14");
    assert_eq!(value("f", "z-index"), "20");
    let opacity: f32 = value("h", "opacity").parse().unwrap();
    assert!((opacity - 0.575).abs() < 0.003, "opacity {opacity}, Chrome 0.575");
    assert_eq!(value("g", "z-index"), "20");
}

#[test]
fn metric_order_reorders_flex_items() {
    // `calc(10ex / 9px)` is 12 with Arial's ex, so #first follows #second
    // (order 11); fontless ratios give 11 and would keep source order.
    let html = r#"<!doctype html><style>body{margin:0;font:20px Arial}.f{display:flex}.f>div{width:50px;height:10px}</style>
<div class=f><div id=first style="order:calc(10ex / 9px)"></div><div id=second style="order:11"></div></div>"#;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 800.0);
    let x = |id: &str| find_by_id(&doc.root, id).unwrap().layout.border_rect.x;
    assert_eq!((x("second"), x("first")), (0.0, 50.0));
}

#[test]
fn metric_scalar_math_is_valid_in_supports_and_declarations() {
    for condition in ["(z-index: calc(1ex / 1px))", "(order: calc(10ch / 11px))", "(opacity: calc(1ex / 20px))",
        "(z-index: calc(1lh / 1px))", "(order: round(1cap / 3px))"] {
        assert!(crate::css::parser::supports_condition_matches(condition), "{condition}");
    }
    // Still not a length or a dimension.
    for condition in ["(z-index: calc(1ex))", "(opacity: 1ex)", "(order: calc(1ch + 1))"] {
        assert!(!crate::css::parser::supports_condition_matches(condition), "{condition}");
    }
}

#[test]
fn metric_scalars_leave_values_set_after_finalization() {
    // A container rule's plain `z-index` wins over the base metric math; the
    // refinement only replaces the fontless value it computed itself.
    let html = r#"<!doctype html><style>body{margin:0;font:20px Arial}
.box{container-type:inline-size;width:300px}
#q{position:relative;z-index:calc(10ex / 9px);opacity:calc(1ex / 20px)}
@container (min-width: 100px){ #q{ z-index: 3; opacity: .25 } }
</style><div class=box><div id=q></div></div><div id=r style="position:relative;z-index:calc(10ex / 9px)"></div>"#;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 800.0);
    let value = |id: &str, property: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), property);
    assert_eq!(value("q", "z-index"), "3");
    assert_eq!(value("q", "opacity"), "0.25");
    assert_eq!(value("r", "z-index"), "12");
}
