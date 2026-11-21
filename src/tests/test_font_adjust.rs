use super::*;
use crate::css::{apply_property, supports_condition_matches};
use crate::types::ComputedStyle;

fn adjust_css(style: &ComputedStyle) -> String {
    serialize_font_size_adjust(style.rare().font_size_adjust.as_ref())
}

// WPT css-fonts/parsing/font-size-adjust-{valid,invalid,computed}.html.
#[test]
fn font_size_adjust_checked_grammar_supports_and_computed_serialization() {
    let mut style = ComputedStyle::default();
    assert!(style.rare.is_none() && adjust_css(&style) == "none");
    for (value, expected) in [
        ("none", "none"), ("0.5", "0.5"), ("ex-height 0.5", "0.5"), ("cap-height 0.8", "cap-height 0.8"),
        ("ch-width 0.4", "ch-width 0.4"), ("ic-width 0.9", "ic-width 0.9"), ("ic-height 1.1", "ic-height 1.1"),
        ("from-font", "from-font"), ("ex-height from-font", "from-font"),
        ("cap-height from-font", "cap-height from-font"), ("IC-HEIGHT FROM-FONT", "ic-height from-font"),
        ("calc(0.5)", "0.5"), ("ex-height calc(0.5)", "0.5"), ("cap-height calc(0.5 + 1)", "cap-height 1.5"),
        ("cap-height calc(-0.5)", "cap-height 0"), ("/*a*/cap-height/*b*/2", "cap-height 2"), ("0", "0"),
    ] {
        assert!(supports_condition_matches(&format!("(font-size-adjust: {value})")), "{value}");
        apply_property(&mut style, "font-size-adjust", "ch-width 7");
        apply_property(&mut style, "font-size-adjust", value);
        assert_eq!(adjust_css(&style), expected, "{value}");
    }
    apply_property(&mut style, "font-size-adjust", "cap-height 0.75");
    for value in ["auto", "-10", "0.5 ex-height", "em 1.0", "ch 0.5", "ic 1.0", "ex-height", "cap-height",
        "ic-width", "ex-height none", "ch-width ch-width", "none none", "none 0.5", "none from-font",
        "from-font none", "from-font 0.5", "from-font ex-height", "from-font from-font",
        "ex-height from-font 0.5", "ex-height 0.5 from-font", "ch-width none from-font", "0.5px", "50%", ""] {
        assert!(!supports_condition_matches(&format!("(font-size-adjust: {value})")), "{value}");
        apply_property(&mut style, "font-size-adjust", value);
        assert_eq!(adjust_css(&style), "cap-height 0.75", "invalid {value} must not reset");
    }
}

// WPT css-fonts/parsing/font-{optical-sizing,language-override}-*.html.
#[test]
fn font_optical_sizing_and_language_override_checked_grammar() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "font-optical-sizing", "auto");
    apply_property(&mut style, "font-language-override", "normal");
    assert!(style.rare.is_none(), "initial values must not allocate rare style");
    for value in ["normal", "auto none", "0", "'auto'"] {
        assert!(!supports_condition_matches(&format!("(font-optical-sizing: {value})")), "{value}");
    }
    assert!(supports_condition_matches("(font-optical-sizing: NONE)"));
    apply_property(&mut style, "font-optical-sizing", "none");
    assert!(style.rare().font_optical_sizing_none);
    apply_property(&mut style, "font-optical-sizing", "normal");
    assert!(style.rare().font_optical_sizing_none);
    apply_property(&mut style, "font-optical-sizing", "auto");
    assert!(!style.rare().font_optical_sizing_none);
    let tag = |style: &ComputedStyle| serialize_font_language_override(style.rare().font_language_override.as_deref());
    for (value, expected) in [("normal", "normal"), (r#""KSW""#, r#""KSW""#), (r#""APPH""#, r#""APPH""#),
        (r#""ENG ""#, r#""ENG""#), (r#""ksw""#, r#""ksw""#), (r#""tr""#, r#""tr""#), (r#""en  ""#, r#""en""#),
        (r#"" en ""#, r#"" en""#), (r#""1 %""#, r#""1 %""#), ("'TRK'", r#""TRK""#)] {
        assert!(supports_condition_matches(&format!("(font-language-override: {value})")), "{value}");
        apply_property(&mut style, "font-language-override", r#""ZZZ""#);
        apply_property(&mut style, "font-language-override", value);
        assert_eq!(tag(&style), expected, "{value}");
    }
    for value in ["auto", r#"normal "ksw""#, r#""turkish""#, r#""xøx""#, r#""""#, r#""ENG  ""#, "ENG", ""] {
        assert!(!supports_condition_matches(&format!("(font-language-override: {value})")), "{value}");
        apply_property(&mut style, "font-language-override", value);
        assert_eq!(tag(&style), r#""TRK""#, "invalid {value} must not reset");
    }
}

#[test]
fn font_reset_only_longhands_inherit_readback_and_font_shorthand_reset() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>
        #host{font-size-adjust:cap-height 0.7;font-optical-sizing:none;font-language-override:"TRK"}
        #inherit{font-size-adjust:inherit;font-optical-sizing:inherit;font-language-override:inherit}
        #initial{font-size-adjust:initial;font-optical-sizing:initial;font-language-override:initial}
        #font{font-size-adjust:0.4;font-optical-sizing:none;font-language-override:"ENG";font:16px monospace}
        #fontInherit{font:inherit}#late{font:16px serif;font-size-adjust:ch-width 0.5}
        </style><div id=host><span id=child>C</span><span id=inherit>I</span><span id=initial>N</span>
        <span id=font>F</span><span id=fontInherit>H</span><span id=late>L</span></div>"#, 600.0);
    for (name, adjust, optical, language) in [
        ("host", "cap-height 0.7", "none", r#""TRK""#), ("child", "cap-height 0.7", "none", r#""TRK""#),
        ("inherit", "cap-height 0.7", "none", r#""TRK""#), ("initial", "none", "auto", "normal"),
        ("font", "none", "auto", "normal"), ("fontInherit", "cap-height 0.7", "none", r#""TRK""#),
        ("late", "ch-width 0.5", "auto", "normal"),
    ] {
        let id = doc.get_element_by_id(name).unwrap();
        for (property, expected) in [("font-size-adjust", adjust), ("font-optical-sizing", optical),
            ("font-language-override", language)] {
            assert_eq!(doc.computed_style_property(id, property), expected, "{name} {property}");
            assert_eq!(doc.computed_style_property_current(id, property), expected, "current {name} {property}");
        }
    }
    let host = doc.get_element_by_id("host").unwrap();
    doc.set_attribute(host, "style", "font-size-adjust:0.6;font-optical-sizing:auto");
    renderer.layout_engine().layout(&mut doc, 600.0);
    for name in ["host", "child", "inherit", "fontInherit"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "font-size-adjust"), "0.6", "{name}");
        assert_eq!(doc.computed_style_property_current(id, "font-optical-sizing"), "auto", "{name}");
    }
}

#[test]
fn font_reset_only_longhands_inline_cssom_font_expansion() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<span id=target>Adjust</span>", 400.0);
    let id = doc.get_element_by_id("target").unwrap();
    doc.set_style_property(id, "font-size-adjust", "cap-height 0.5");
    doc.set_style_property(id, "font-optical-sizing", "none");
    doc.set_style_property(id, "font-language-override", "'TRK'");
    assert_eq!(doc.get_style_property(id, "font-size-adjust").as_deref(), Some("cap-height 0.5"));
    doc.set_style_property(id, "font-size-adjust", "bogus");
    assert_eq!(doc.get_style_property(id, "font-size-adjust").as_deref(), Some("cap-height 0.5"));
    doc.set_style_property(id, "font", "16px monospace");
    for (property, expected) in [("font-size-adjust", "none"), ("font-optical-sizing", "auto"),
        ("font-language-override", "normal")] {
        assert_eq!(doc.get_style_property(id, property).as_deref(), Some(expected), "{property}");
    }
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "font-size-adjust"), "none");
    doc.set_style_property(id, "font", "initial");
    assert_eq!(doc.get_style_property(id, "font-language-override").as_deref(), Some("initial"));
}

const FIXTURE: &str = "Rune Cache Fixture";

fn single_font_renderer() -> crate::Renderer {
    crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false))
}

fn fixture_ratios(fonts: &mut cosmic_text::FontSystem) -> FontRelativeRatios {
    let mut style = ComputedStyle::default();
    style.font.font_family = FIXTURE.into();
    crate::layout::inline_layout::font_relative_ratios(fonts, &style)
}

#[test]
fn font_size_adjust_factor_normalizes_first_available_font_metric() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let ratios = fixture_ratios(&mut fonts);
    let mut style = ComputedStyle::default();
    style.font.font_family = FIXTURE.into();
    assert_eq!(font_size_adjust_factor(Some(&mut fonts), &style), 1.0);
    for (value, metric) in [("0.6", ratios.ex), ("cap-height 0.6", ratios.cap), ("ch-width 0.6", ratios.ch)] {
        apply_property(&mut style, "font-size-adjust", value);
        let expected = 0.6 / metric.unwrap();
        assert!((font_size_adjust_factor(Some(&mut fonts), &style) - expected).abs() < 1e-6, "{value}");
        assert_eq!(font_size_adjust_factor(None, &style), 1.0, "no font system: unadjusted");
    }
    apply_property(&mut style, "font-size-adjust", "0");
    assert_eq!(font_size_adjust_factor(Some(&mut fonts), &style), 0.0);
    apply_property(&mut style, "font-size-adjust", "from-font");
    assert_eq!(font_size_adjust_factor(Some(&mut fonts), &style), 1.0, "own first available font");
    // Inherited from-font keeps the declaring face's aspect: an equal face is unadjusted.
    let mut child = ComputedStyle::default();
    child.inherit_from(&style);
    assert!(matches!(child.rare().font_size_adjust.as_ref().unwrap().value,
        FontSizeAdjustValue::FromFont(crate::css::font_adjust::FromFontSource(Some(_)))));
    assert!((font_size_adjust_factor(Some(&mut fonts), &child) - 1.0).abs() < 1e-6);
    assert_eq!(adjust_css(&child), "from-font");
}

fn render(renderer: &mut crate::Renderer, html: &str) -> (tiny_skia::Pixmap, Vec<(String, f32)>, Vec<f32>) {
    let mut doc = renderer.load_html(html, 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let mut pixels = tiny_skia::Pixmap::new(300, 120).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 300.0, 120.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _));
    let texts = list.commands.into_iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, font_size, .. } => Some((text, font_size)),
        _ => None,
    }).collect();
    let widths = ["a", "b"].iter().filter_map(|name| doc.get_element_by_id(name))
        .map(|id| doc.get_node(id).unwrap().layout.border_rect.w).collect();
    (pixels, texts, widths)
}

#[test]
fn font_size_adjust_scales_layout_measurement_and_paint_like_the_equivalent_font_size() {
    let mut renderer = single_font_renderer();
    let ex = fixture_ratios(&mut renderer.font_system).ex.unwrap();
    let used = 20.0 * (0.75 / ex);
    let page = |rule: &str| format!("<!doctype html><style>html,body{{margin:0;scrollbar-width:none}}\
        div{{display:inline-block;font-family:'{FIXTURE}';color:black}}#a,#b{{{rule}}}</style>\
        <div id=a>Haxe</div><br><div id=b>xH <span>ox</span></div>");
    let (adjusted, adjusted_text, adjusted_widths) = render(&mut renderer, &page("font-size:20px;font-size-adjust:0.75"));
    let (reference, reference_text, reference_widths) = render(&mut renderer, &page(&format!("font-size:{used}px")));
    assert!((used - 20.0).abs() > 3.0, "fixture must make the adjustment visible: {used}");
    assert_eq!(adjusted_text, reference_text, "painted glyph size follows the used size");
    assert!(adjusted_text.iter().all(|(_, size)| (size - used).abs() < 1e-4), "{adjusted_text:?}");
    assert_eq!(adjusted_widths, reference_widths, "layout measures the used size");
    assert!(adjusted.data() == reference.data(), "pixels match the equivalent font-size");
    // em units still resolve against the computed (unadjusted) size.
    let mut doc = renderer.load_html(&format!("<div id=e style=\"font:20px '{FIXTURE}';font-size-adjust:0.75;\
        width:2em\">x</div>"), 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let id = doc.get_element_by_id("e").unwrap();
    assert_eq!(doc.get_node(id).unwrap().layout.border_rect.w, 40.0);
    assert_eq!(doc.computed_style_property(id, "font-size"), "20px");
}

#[test]
fn font_system_keywords_resolve_platform_fonts_and_reset_every_subproperty() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>
        .prior{font:italic small-caps bold condensed 30px/2 serif;font-size-adjust:0.5;
            font-optical-sizing:none;font-language-override:"TRK";font-kerning:none;
            font-feature-settings:"liga" 0;font-variation-settings:"wght" 700}
        #caption{font:caption}#icon{font:icon}#menu{font:menu}#message{font:message-box}
        #small{font:small-caption}#status{font:status-bar}#later{font:menu;font-weight:700}
        #family{font:30px menu}
        </style><div class=prior id=caption>a</div><div class=prior id=icon>b</div>
        <div class=prior id=menu>c</div><div class=prior id=message>d</div>
        <div class=prior id=small>e</div><div class=prior id=status>f</div>
        <div class=prior id=later>g</div><div id=family>h</div>"#, 600.0);
    for (name, size) in [("caption", "13px"), ("icon", "13px"), ("menu", "13px"), ("message", "13px"),
        ("small", "11px"), ("status", "10px")] {
        let id = doc.get_element_by_id(name).unwrap();
        for (property, expected) in [("font-family", "system-ui"), ("font-size", size), ("font-weight", "400"),
            ("font-style", "normal"), ("font-variant-caps", "normal"), ("font-stretch", "100%"),
            ("line-height", "normal"), ("font-size-adjust", "none"), ("font-optical-sizing", "auto"),
            ("font-language-override", "normal"), ("font-kerning", "auto"), ("font-feature-settings", "normal"),
            ("font-variation-settings", "normal")] {
            assert_eq!(doc.computed_style_property(id, property), expected, "{name} {property}");
        }
    }
    let later = doc.get_element_by_id("later").unwrap();
    assert_eq!(doc.computed_style_property(later, "font-weight"), "700", "longhands still vary independently");
    assert_eq!(doc.computed_style_property(later, "font-size"), "13px");
    let family = doc.get_element_by_id("family").unwrap();
    assert_eq!(doc.computed_style_property(family, "font-family"), "menu", "non-initial keyword is a family");
    assert!(supports_condition_matches("(font: status-bar)") && !supports_condition_matches("(font: menu 12px)"));
}

#[test]
fn font_size_adjust_interpolates_same_metric_numbers_and_steps_otherwise() {
    let sample = |from, to, t| crate::types::interpolate_property_value("font-size-adjust", from, to, t);
    assert_eq!(sample("0.5", "1", 0.5), "0.75");
    assert_eq!(sample("cap-height 0.2", "cap-height 0.6", 0.25), "cap-height 0.3");
    assert_eq!(sample("0.5", "1", -2.0), "0", "clamped to the nonnegative range");
    assert_eq!(sample("0.5", "cap-height 1", 0.4), "0.5");
    assert_eq!(sample("0.5", "cap-height 1", 0.6), "cap-height 1");
    assert_eq!(sample("none", "0.5", 0.6), "0.5");
    assert_eq!(sample("from-font", "0.5", 0.4), "from-font");
}

/// A shrink-to-fit box measures its text at the used (adjusted) glyph size,
/// as the lines are laid out: the max-content width used to take the
/// computed size, so with atomic inline siblings the box came out too narrow
/// and the last sibling wrapped (WPT css-fonts
/// `font-size-adjust-metrics-override`, inline-blocks around an adjusted `X`).
#[test]
fn font_size_adjust_intrinsic_widths_use_the_used_glyph_size() {
    let mut renderer = crate::Renderer::new();
    let ex = fixture_ratios(&mut renderer.font_system).ex.unwrap();
    let used = 20.0 * (0.75 / ex);
    assert!((used - 20.0).abs() > 3.0, "fixture must make the adjustment visible: {used}");
    let page = |rule: &str| format!("<!doctype html><style>html,body{{margin:0}}\
        i{{display:inline-block;width:10px;height:10px}}\
        #box{{position:absolute;top:0;left:0;font-family:'{FIXTURE}';{rule}}}</style>\
        <div id=box><i></i>Haxe<i id=last></i></div>");
    let measure = |renderer: &mut crate::Renderer, html: &str| {
        let mut doc = renderer.load_html(html, 400.0);
        renderer.layout_engine().layout(&mut doc, 400.0);
        let box_rect = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap().layout.border_rect;
        let last = doc.get_node(doc.get_element_by_id("last").unwrap()).unwrap().layout.border_rect;
        (box_rect.w, last.x, last.y)
    };
    let adjusted = measure(&mut renderer, &page("font-size:20px;font-size-adjust:0.75"));
    let reference = measure(&mut renderer, &page(&format!("font-size:{used}px")));
    assert!((adjusted.0 - reference.0).abs() < 0.01, "box width {adjusted:?} vs {reference:?}");
    assert!((adjusted.1 - reference.1).abs() < 0.01 && adjusted.2 == reference.2,
        "the trailing inline-block stays on the first line: {adjusted:?} vs {reference:?}");
}
