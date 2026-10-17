use crate::css::{apply_property, parser::supports_declaration_matches, properties::{self, PropertyId}};
use crate::types::{ComputedStyle, SvgFilterColorInterpolation};
use crate::{Document, Renderer};
use tiny_skia::Pixmap;

const PROPERTY: &str = "color-interpolation-filters";
const VIEWPORT: f32 = 32.0;

fn sample(css: &str, filter: &str, primitive: &str) -> String {
    format!("<!doctype html><style>body{{margin:0;background:white}}{css}</style><main id='host'><svg width='16' height='16'><defs><filter id='f' {filter}><feComponentTransfer id='primitive' {primitive}><feFuncR type='linear' slope='.5'/><feFuncG type='linear' slope='.5'/><feFuncB type='linear' slope='.5'/></feComponentTransfer></filter></defs><rect id='shape' width='16' height='16' fill='white' filter='url(#f)'/></svg></main>")
}

fn render(html: &str) -> (Renderer, Document, Pixmap) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, VIEWPORT, VIEWPORT);
    let mut pixels = Pixmap::new(VIEWPORT as u32, VIEWPORT as u32).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc, pixels)
}

fn assert_pixel(pixels: &Pixmap, expected: u8) {
    let pixel = pixels.pixel(8, 8).unwrap();
    assert_eq!([pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()],
        [expected, expected, expected, u8::MAX]);
}

#[test]
fn filter_color_css_property_metadata_defaults_and_paint_only_geometry() {
    assert_eq!(properties::resolve(PROPERTY), PropertyId::ColorInterpolationFilters);
    assert!(properties::is_inherited(PropertyId::ColorInterpolationFilters));
    assert!(crate::css::property_defs::get(PropertyId::ColorInterpolationFilters).inherited);
    let defaults = ComputedStyle::default();
    assert_eq!(defaults.rare().svg_filter_color_interpolation, SvgFilterColorInterpolation::LinearRgb);
    assert_eq!(crate::types::RareStyle::default().svg_filter_color_interpolation,
        SvgFilterColorInterpolation::LinearRgb);
    for value in ["auto", "sRGB", "linearRGB", "initial"] {
        let mut style = defaults.clone();
        apply_property(&mut style, PROPERTY, value);
        assert!(style.reuses_geometry_from(&defaults), "{value}");
        assert!(defaults.reuses_geometry_from(&style), "{value}");
    }
    let mut parent = defaults.clone();
    apply_property(&mut parent, PROPERTY, "auto");
    let mut child = defaults.clone();
    child.inherit_from(&parent);
    assert_eq!(child.rare().svg_filter_color_interpolation, SvgFilterColorInterpolation::Auto);
}

#[test]
fn filter_color_css_checked_grammar_supports_and_canonical_serialization() {
    for (value, canonical) in [("auto", "auto"), ("sRGB", "srgb"), ("SRGB", "srgb"),
        ("linearRGB", "linearrgb"), (r"\73 RGB", "srgb"), ("/**/linearRGB/**/", "linearrgb")] {
        assert!(supports_declaration_matches(PROPERTY, value), "{value}");
        let (_, mut doc, pixels) = render(&sample(&format!("#primitive{{{PROPERTY}:{value}}}"), "", ""));
        let id = doc.get_element_by_id("primitive").unwrap();
        assert_eq!(doc.computed_style_property_current(id, PROPERTY), canonical);
        assert_pixel(&pixels, if canonical == "srgb" { 128 } else { 188 });
    }
    for value in ["", "rgb", "linear", "sRGB linearRGB", "s/**/RGB", "'sRGB'", "sRGB()", "1", "none"] {
        assert!(!supports_declaration_matches(PROPERTY, value), "{value}");
        let (_, mut doc, pixels) = render(&sample("#host{color-interpolation-filters:sRGB}", "",
            &format!("style=\"{PROPERTY}:{value}\"")));
        let id = doc.get_element_by_id("primitive").unwrap();
        assert_eq!(doc.computed_style_property_current(id, PROPERTY), "srgb", "{value}");
        assert_pixel(&pixels, 128);
    }
    for keyword in ["inherit", "initial", "unset", "revert", "revert-layer", "var(--space)"] {
        assert!(supports_declaration_matches(PROPERTY, keyword));
    }
}

#[test]
fn filter_color_css_outside_svg_inheritance_wide_keywords_and_reference_isolation() {
    for (css, expected, pixel) in [
        ("", "linearrgb", 188),
        ("#host{color-interpolation-filters:sRGB}", "srgb", 128),
        ("#host{color-interpolation-filters:auto}", "auto", 188),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:inherit}", "srgb", 128),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:unset}", "srgb", 128),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:linearRGB;color-interpolation-filters:inherit}", "srgb", 128),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:linearRGB;color-interpolation-filters:unset}", "srgb", 128),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:initial}", "linearrgb", 188),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:revert}", "srgb", 128),
        ("#shape{color-interpolation-filters:sRGB}", "linearrgb", 188),
        ("#host{--space:sRGB}#f{color-interpolation-filters:var(--space)}", "srgb", 128),
        ("#host{color-interpolation-filters:sRGB}#primitive{color-interpolation-filters:var(--absent)}", "srgb", 128),
    ] {
        let (_, mut doc, pixels) = render(&sample(css, "", ""));
        let id = doc.get_element_by_id("primitive").unwrap();
        assert_eq!(doc.computed_style_property_current(id, PROPERTY), expected, "{css}");
        assert_pixel(&pixels, pixel);
    }
}

#[test]
fn filter_color_css_presentation_hints_layers_and_important_cascade_once() {
    for (css, filter, primitive, expected, pixel) in [
        ("", "color-interpolation-filters='sRGB'", "", "srgb", 128),
        ("#f{color-interpolation-filters:linearRGB}", "color-interpolation-filters='sRGB'", "", "linearrgb", 188),
        ("#primitive{color-interpolation-filters:sRGB!important}", "", "style='color-interpolation-filters:linearRGB'", "srgb", 128),
        ("#primitive{color-interpolation-filters:sRGB!important}", "", "style='color-interpolation-filters:linearRGB!important'", "linearrgb", 188),
        ("@layer a{#primitive{color-interpolation-filters:sRGB}}@layer b{#primitive{color-interpolation-filters:linearRGB;color-interpolation-filters:revert-layer}}", "", "", "srgb", 128),
        ("@layer a{#primitive{color-interpolation-filters:sRGB!important}}@layer b{#primitive{color-interpolation-filters:linearRGB!important}}", "", "", "srgb", 128),
    ] {
        let (_, mut doc, pixels) = render(&sample(css, filter, primitive));
        let id = doc.get_element_by_id("primitive").unwrap();
        assert_eq!(doc.computed_style_property_current(id, PROPERTY), expected, "{css}/{filter}/{primitive}");
        assert_pixel(&pixels, pixel);
    }
}

#[test]
fn filter_color_css_supports_rules_select_the_same_checked_property() {
    let css = "@supports (color-interpolation-filters:sRGB){#primitive{color-interpolation-filters:sRGB}}@supports (color-interpolation-filters:sRGB linearRGB){#primitive{color-interpolation-filters:linearRGB}}";
    let (_, mut doc, pixels) = render(&sample(css, "", ""));
    let id = doc.get_element_by_id("primitive").unwrap();
    assert_eq!(doc.computed_style_property_current(id, PROPERTY), "srgb");
    assert_pixel(&pixels, 128);
}

#[test]
fn filter_color_cssom_live_mutation_and_invalid_assignment_preserve_retained_pixels() {
    let (mut renderer, mut doc, mut pixels) = render(&sample("", "", ""));
    let id = doc.get_element_by_id("primitive").unwrap();
    assert_pixel(&pixels, 188);
    for (value, expected, pixel) in [("sRGB", "srgb", 128), ("sRGB linearRGB", "srgb", 128),
        ("auto", "auto", 188), ("linearRGB", "linearrgb", 188)] {
        doc.set_style_property(id, PROPERTY, value);
        renderer.layout_engine().layout(&mut doc, VIEWPORT);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(doc.computed_style_property_current(id, PROPERTY), expected);
        assert_pixel(&pixels, pixel);
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_pixel(&pixels, pixel);
    }
}

#[test]
fn cssom_checked_mutations_preserve_previous_source_priority_and_contextual_values() {
    let mut doc = crate::parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    for (property, valid, invalid) in [
        (PROPERTY, "sRGB", "sRGB linearRGB"),
        ("width", "24px", "24px blue"),
        ("color", "red", "red blue"),
        ("opacity", ".5", "1px"),
        ("font-weight", "bold", "bold light"),
        ("margin", "4px", "4px bogus"),
    ] {
        doc.set_style_property(id, property, &format!("{valid} !important"));
        let before = doc.get_attribute(id, "style").unwrap();
        doc.set_style_property(id, property, invalid);
        assert_eq!(doc.get_attribute(id, "style").as_deref(), Some(before.as_str()), "{property}");
        doc.set_style_property(id, property, &format!("{invalid} !important"));
        assert_eq!(doc.get_attribute(id, "style").as_deref(), Some(before.as_str()), "{property}");
        if property != "margin" {
            assert_eq!(doc.get_style_property_priority(id, property).as_deref(), Some("important"));
        }
        doc.set_style_property(id, property, "");
        assert_eq!(doc.get_style_property(id, property), None);
    }
    for (property, value) in [(PROPERTY, "var(--space, sRGB)"),
        (PROPERTY, "inherit"), ("width", "calc(12px + 12px)"),
        ("letter-spacing", "normal"), ("word-spacing", "normal"),
        ("--unparsed", "sRGB linearRGB")] {
        doc.set_style_property(id, property, value);
        assert_eq!(doc.get_style_property(id, property).as_deref(), Some(value));
    }
}

#[test]
fn filter_color_css_streamed_outer_rules_update_existing_primitive_and_inherited_value() {
    let mut frame = crate::frame::EngineFrame::empty(VIEWPORT, VIEWPORT);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(sample("", "", "").as_bytes());
    frame.update_frame();
    let id = frame.doc.get_element_by_id("primitive").unwrap();
    assert_eq!(frame.doc.computed_style_property_current(id, PROPERTY), "linearrgb");
    frame.feed_html_chunk(b"<style>#host{color-interpolation-filters:sRGB}</style>");
    frame.update_frame();
    assert_eq!(frame.doc.get_element_by_id("primitive"), Some(id));
    assert_eq!(frame.doc.computed_style_property_current(id, PROPERTY), "srgb");
    frame.feed_html_chunk(b"<style>#primitive{color-interpolation-filters:linearRGB}</style>");
    frame.finish_loading();
    frame.update_frame();
    assert_eq!(frame.doc.get_element_by_id("primitive"), Some(id));
    assert_eq!(frame.doc.computed_style_property_current(id, PROPERTY), "linearrgb");
}
