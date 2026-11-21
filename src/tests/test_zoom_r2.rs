//! zoom r2 (2026-11-20): CSS `zoom` leftovers of row 100 (css-viewport-1
//! §5): transform functions, animated values.
use crate::tests::harness::parse_and_layout;
use crate::types::{CssLength, TransformOp};

fn id(doc: &crate::Document, name: &str) -> u32 { doc.get_element_by_id(name).unwrap() }

/// WPT `zoom/transform-perspective`: a `perspective()` depth is a length,
/// multiplied by the effective zoom; it parses to matrix3d's m34 = -1/d,
/// which the zoom divides. getComputedStyle reads the declared depth back.
#[test]
fn perspective_function_depth_is_zoomed() {
    let mut doc = parse_and_layout("<div id=a style='transform: perspective(50px) rotateY(60deg); zoom: 2'></div>\
        <div style='transform: perspective(50px) rotateY(60deg)'><div id=b style='transform: inherit; zoom: 2'></div></div>\
        <div id=c style='transform: perspective(50px); zoom: 2'></div>",
        800.0);
    for name in ["a", "b"] {
        let style = doc.get_computed_style(id(&doc, name)).unwrap();
        let depth = style.effects.css_transform.ops.iter().find_map(|op| match op {
            TransformOp::Perspective(depth) => Some(-1.0 / match depth { CssLength::Px(v) => *v, _ => f32::NAN }),
            TransformOp::Matrix3d(m) if m[11] != 0.0 => Some(m[11]),
            _ => None });
        assert_eq!(depth, Some(-0.01), "{name}: {:?}", style.effects.css_transform.ops);
    }
    let unzoomed = doc.computed_style_property(id(&doc, "c"), "transform");
    assert!(unzoomed.contains("-0.02"), "{unzoomed}");
}

fn animated(html: &str, name: &str, property: &str) -> String {
    use std::time::Duration;
    let mut doc = crate::html::parse_html(html);
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    let element = id(&doc, name);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    doc.animation_overrides[&element].iter().find(|(prop, _)| prop == property)
        .map(|(_, value)| value.clone()).unwrap_or_default()
}

/// WPT `zoom/matrix-zoom-anim`: declared keyframe lengths, a matrix's
/// translation among them, are zoomed like the computed values they
/// interpolate with.
#[test]
fn keyframe_lengths_and_matrix_translation_are_zoomed() {
    let html = "<!doctype html><style>@keyframes kf { from { transform: matrix(1, 0, 0, 1, 50, 50); width: 50px }\
        to { transform: matrix(1, 0, 0, 1, 0, 0); width: 100px; height: var(--h) } }\
        #foo { animation: kf 1s linear both; height: 0px; --h: 80px }</style><div style='zoom: 2'><div id=foo></div></div>";
    let transform = animated(html, "foo", "transform");
    let parsed = crate::css::parse_css_transform_checked(&transform).expect(&transform);
    let translation = parsed.ops.iter().find_map(|op| match op {
        TransformOp::Matrix(_, _, _, _, e, f) => Some((*e, *f)), _ => None });
    assert_eq!(translation, Some((50.0, 50.0)), "{transform}");
    assert_eq!(animated(html, "foo", "width"), "150px");
    // `var()` substitutes before the zoom: 80px declared, 160px zoomed.
    assert_eq!(animated(html, "foo", "height"), "80px");
    let plain = html.replace("zoom: 2", "zoom: 1");
    assert_eq!(animated(&plain, "foo", "width"), "75px");
}

/// WPT `zoom/container-queries-inline-size`, `-block-size`: the logical
/// size features follow the query container's writing mode, and compare
/// unzoomed CSS pixels.
#[test]
fn logical_container_features_follow_the_containers_writing_mode() {
    let mut doc = parse_and_layout("<style>.i{container-type:inline-size;width:200px;height:100px;writing-mode:vertical-lr}\
        .b{container-type:size;width:100px;height:200px;writing-mode:vertical-lr}\
        .c{color:green}@container (inline-size > 120px){.i .c{color:red}}\
        @container (block-size > 120px){.b .c{color:red}}</style>\
        <div class=i><div class=c id=i1></div></div><div class=i style='zoom:2'><div class=c id=i2></div></div>\
        <div class=b><div class=c id=b1></div></div><div class=b style='zoom:2'><div class=c id=b2></div></div>", 800.0);
    for name in ["i1", "i2", "b1", "b2"] {
        assert_eq!(doc.computed_style_property(id(&doc, name), "color"), "rgb(0, 128, 0)", "{name}");
    }
}

/// css-viewport-1 §5: getComputedStyle on a pseudo-element reads back
/// unzoomed values, as on the element.
#[test]
fn pseudo_element_computed_values_are_unzoomed() {
    let doc = parse_and_layout("<style>#x::first-letter{font-size:20px;margin-left:7px}\
        #x::before{content:'a';width:30px;display:inline-block}</style><div style='zoom:2'><p id=x>Text</p></div>", 800.0);
    let element = id(&doc, "x");
    assert_eq!(doc.computed_style_pseudo_property_current(element, "::first-letter", "font-size"), "20px");
    assert_eq!(doc.computed_style_pseudo_property_current(element, "::first-letter", "margin-left"), "7px");
    assert_eq!(doc.computed_style_pseudo_property_current(element, "::before", "width"), "30px");
}

/// A `fit-content(<length>)` track's limit is a length: zoomed with the
/// other fixed track sizes.
#[test]
fn fit_content_track_limit_is_zoomed() {
    let doc = parse_and_layout("<style>body{margin:0}#g{display:grid;grid-template-columns:fit-content(50px) 1fr;width:400px}\
        </style><div id=g style='zoom:2'><div id=a>wide wide wide wide wide wide</div><div></div></div>", 1000.0);
    let rect = doc.get_bounding_client_rect(id(&doc, "a")).unwrap();
    assert_eq!(rect.w, 100.0);
}

/// css-viewport-1 §5: a `::highlight(name)` style built for a zoomed element
/// holds zoomed lengths (paint) and reads back unzoomed; a child that takes
/// its parent's highlight is not zoomed again.
#[test]
fn custom_highlight_lengths_are_zoomed_once() {
    let doc = parse_and_layout("<style>#a::highlight(h){text-decoration:underline 3px;text-shadow:2px 4px red}</style>\
        <div style='zoom:2'><div id=a><p id=p>text</p></div></div>", 800.0);
    for name in ["a", "p"] {
        let element = id(&doc, name);
        let style = doc.get_computed_style(element).unwrap();
        let lookup = crate::css::cascade::highlight::lookup("h").unwrap();
        let highlight = style.rare().highlight_styles.as_ref().and_then(|list|
            list.iter().find(|(known, _)| *known == lookup).map(|(_, style)| style.clone())).expect(name);
        assert_eq!(highlight.box_.text_decoration_thickness, CssLength::Px(6.0), "{name}");
        assert_eq!(highlight.text_shadow[0].offset_y, 8.0, "{name}");
        assert_eq!(doc.computed_style_pseudo_property_current(element, "::highlight(h)", "text-decoration-thickness"),
            "3px", "{name}");
    }
}
