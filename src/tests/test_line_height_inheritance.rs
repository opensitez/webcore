//! CSS 2 §10.8.1 / css-inline-3: a `<length-percentage>` line-height computes
//! to an absolute length, so children inherit px; only numbers inherit as a
//! factor. Chrome 155 (`$S/values2/lh.html`): q 40px, qc 40px, p 20px,
//! p::before 20px, inh 20px, fs 15px, fsc 15px, `style.lineHeight` "1.5em"
//! with computed 15px.

const SOURCE: &str = "<!doctype html><style>body{margin:0;font-family:sans-serif}\
    #c{container-type:inline-size;width:400px}#q{font-size:5cqw;line-height:2em}\
    .pem{font-size:10px;line-height:2em}.pem::before{content:'x';font-size:30px}\
    #inh{font-size:30px;line-height:inherit}#fs{font:10px/1.5em serif}\
    #num{font-size:10px;line-height:2}</style>\
    <div id=c><div id=q><span id=qc style='font-size:10px'>x</span></div></div>\
    <div class=pem id=p><span id=inh>x</span></div>\
    <div id=fs><span id=fsc style='font-size:20px'>x</span></div>\
    <div id=num><span id=numc style='font-size:30px'>x</span></div>\
    <div id=st style='line-height:1.5em;font-size:10px'></div>";

fn px(value: &str) -> f32 {
    value.strip_suffix("px").and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("not px: {value:?}"))
}

#[test]
fn length_line_heights_inherit_as_absolute_lengths() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(SOURCE, 800.0);
    let mut line = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        px(&doc.computed_style_property(node, "line-height"))
    };
    for (id, expected) in [("q", 40.0), ("qc", 40.0), ("p", 20.0), ("inh", 20.0), ("fs", 15.0),
        ("fsc", 15.0), ("num", 20.0), ("numc", 60.0), ("st", 15.0)] {
        let actual = line(id);
        assert!((actual - expected).abs() < 0.01, "{id}: {actual} != {expected}");
    }
    let p = doc.get_element_by_id("p").unwrap();
    let before = px(&doc.computed_style_pseudo_property(p, "::before", "line-height"));
    assert!((before - 20.0).abs() < 0.01, "::before {before}");
    let st = doc.get_element_by_id("st").unwrap();
    assert_eq!(doc.get_style_property(st, "line-height").as_deref(), Some("1.5em"));
    let fs = doc.get_element_by_id("fs").unwrap();
    doc.set_style_property(fs, "font", "20px/1.5em serif");
    assert_eq!(doc.get_style_property(fs, "line-height").as_deref(), Some("1.5em"));
}

/// The pre-parsed and string paths agree on the distinct `em` length form,
/// and it still resolves against the element's own font size.
#[test]
fn em_line_height_is_distinct_from_a_number() {
    use crate::css::properties::PropertyId;
    use crate::types::{ComputedStyle, CssLength};
    let mut direct = ComputedStyle::default();
    crate::css::apply_property(&mut direct, "line-height", "2em");
    let mut compiled = ComputedStyle::default();
    crate::css::apply::apply_css_value(&mut compiled, PropertyId::LineHeight,
        &crate::css::rule::pre_parse_value(PropertyId::LineHeight, "2em"));
    assert_eq!(direct.font.line_height, compiled.font.line_height);
    assert_ne!(direct.font.line_height, CssLength::Em(2.0));
    assert_eq!(direct.font.line_height.resolve_vp(10.0, 10.0, 16.0, 800.0, 600.0), 20.0);
    assert_eq!(direct.font.line_height.inherited_line_height(10.0), Some(CssLength::Px(20.0)));
    assert_eq!(CssLength::Em(2.0).inherited_line_height(10.0), None);
    assert_eq!(CssLength::Percent(150.0).inherited_line_height(10.0), Some(CssLength::Px(15.0)));
}
