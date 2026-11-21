//! Substitution, value-range, feature-query and media-query conformance:
//! css-env-1, css-variables-1/2, css-values-4 range clamping, css-logical-1
//! `all`, css-conditional-5 `at-rule()`/`env()`, mediaqueries-5 features,
//! and the HTML `:buffering` media-state pseudo-class.

use super::harness::parse_and_layout;

/// css-env-1 §2: `env()` substitutes at computed-value time, also inside a
/// custom property, whose computed value CSSOM reads back case-sensitively.
#[test]
fn env_substitutes_into_custom_properties_and_cssom_reads_them() {
    let mut doc = parse_and_layout("<style>#t{--q:env(safe-area-inset-top);--r:env(nope);--s:env(nope, 4px);\
        --Mixed: a; --e:; width:calc(var(--q) + 10px)}</style><div id=t></div>", 800.0);
    let t = doc.get_element_by_id("t").unwrap();
    for (property, expected) in [("--q", "0px"), ("--r", ""), ("--s", "4px"), ("--Mixed", "a"), ("--mixed", ""),
        ("--e", ""), ("--absent", ""), ("width", "10px")] {
        assert_eq!(doc.computed_style_property(t, property), expected, "{property}");
    }
}

/// css-syntax-3 §4.3.7: an escaped identifier stored verbatim in a custom
/// property tokenizes as that identifier once substituted.
#[test]
fn escaped_keywords_resolve_after_var_substitution() {
    let mut doc = parse_and_layout(r"<style>#a{--x:\62 lock;display:var(--x)} #b{--z:r\65 d;color:var(--z)}
        #c{--y:\31 0px;width:var(--y)} #d{--w:\66 lex;display:var(--w, inline)} body{margin:0}</style>
        <span id=a></span><span id=b></span><div id=c></div><span id=d></span>", 1000.0);
    for (id, property, expected) in [("a", "display", "block"), ("b", "color", "rgb(255, 0, 0)"),
        // `\31 0px` is the identifier `10px`: invalid, so width is unset (auto).
        ("c", "width", "1000px"), ("d", "display", "flex")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, property), expected, "#{id}");
    }
}

/// css-logical-1 §4: `all: inherit` sets physical longhands last, so they
/// inherit from their physical counterparts; `margin-inline: inherit` alone
/// inherits from the parent's corresponding logical properties.
#[test]
fn all_inherit_sets_physical_longhands_after_logical_ones() {
    let mut doc = parse_and_layout("<style>body{margin:0}.p{direction:ltr;margin-left:11px;margin-right:22px;width:300px}\
        #i{direction:rtl;all:inherit} #j{direction:rtl;margin-inline:inherit}</style>\
        <div class=p><div id=i></div><div id=j></div></div>", 800.0);
    let i = doc.get_element_by_id("i").unwrap();
    let j = doc.get_element_by_id("j").unwrap();
    assert_eq!([doc.computed_style_property(i, "margin-left"), doc.computed_style_property(i, "margin-right")],
        ["11px", "22px"], "all: inherit");
    assert_eq!([doc.computed_style_property(j, "margin-left"), doc.computed_style_property(j, "margin-right")],
        ["22px", "11px"], "margin-inline: inherit");
}

/// css-values-4 §5.1, §10.12: literal and calculated lengths beyond the
/// supported range (±∞ included) clamp to it — Chrome's ±33554432px layout
/// limit — rather than serializing `infpx` or dropping the declaration.
/// Font-relative calculations (`calc(infinity * 1em)`) are not clamped yet.
#[test]
fn out_of_range_lengths_clamp_to_the_supported_range() {
    let mut doc = parse_and_layout("<style>body{margin:0} div{position:relative}\
        #a{margin-left:1e40px} #b{margin-left:calc(infinity * 1px)} #c{margin-left:calc(-infinity * 1px)}\
        #d{width:calc(infinity * 1px)} #e{text-indent:-1e39px} #f{letter-spacing:calc(infinity * 1px)}\
        #g{padding-left:1e40px} #h{left:calc(infinity * 1px)}\
        #l{margin-left:12px}</style><div id=a></div><div id=b></div><div id=c></div><div id=d></div>\
        <div id=e></div><div id=f></div><div id=g></div><div id=h></div><div id=l></div>", 1280.0);
    for (id, property, expected) in [("a", "margin-left", "33554432px"), ("b", "margin-left", "33554432px"),
        ("c", "margin-left", "-33554432px"), ("d", "width", "33554432px"), ("e", "text-indent", "-33554432px"),
        ("f", "letter-spacing", "33554432px"), ("g", "padding-left", "33554432px"), ("h", "left", "33554432px"),
        ("l", "margin-left", "12px")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, property), expected, "#{id} {property}");
    }
}

/// css-conditional-5 §3.1 and css-variables-2: `at-rule()`, `env()` and
/// `named-feature()` support functions, empty custom properties, and
/// declarations holding `env()` (valid at parse time, like `var()`).
#[test]
fn supports_at_rule_env_and_empty_custom_property_conditions() {
    for (condition, expected) in [
        ("at-rule(@media)", true), ("at-rule(@MEDIA)", true), ("at-rule( @container )", true),
        ("at-rule(@font-feature-values)", true), ("at-rule(@swash)", true), ("at-rule(@top-left)", true),
        ("at-rule(@import)", true), ("at-rule(@charset)", false), ("at-rule(@bogus)", false),
        ("at-rule(media)", false), ("at-rule(@media screen)", false), ("not at-rule(@bogus)", true),
        ("env(safe-area-inset-top)", true), ("env(bogus-variable)", false), ("env(safe-area-inset-top, 1px)", false),
        ("named-feature(single-axis-scroll-container)", false),
        ("(--x:)", true), ("(--x: )", true), ("(--x: !important)", true), ("(--x: [)", false),
        ("(color: env(x))", true), ("(width: calc(env(safe-area-inset-left, 1px) + 2px))", true),
        ("(color: env())", false), ("(color: env(1))", false),
    ] {
        assert_eq!(crate::css::parser::supports_condition_matches(condition), expected, "{condition}");
    }
}

/// mediaqueries-5 §2.4: boolean context, min/max prefixes and range syntax
/// for every range feature, plus the discrete display-quality features.
/// Outcomes match Chrome 155 except where noted against the spec.
#[test]
fn media_features_cover_boolean_range_and_discrete_forms() {
    use crate::css::media_query::evaluate_media;
    for (query, expected) in [
        ("(width)", true), ("(height)", true), ("(color)", true), ("(color: 8)", true), ("(min-color: 8)", true),
        ("(max-color: 7)", false), ("(color > 0)", true), ("(color-index)", false), ("(color-index: 0)", true),
        ("(monochrome)", false), ("(monochrome: 0)", true), ("(grid)", false), ("(grid: 0)", true),
        ("(grid: 1)", false), ("not (grid: 2)", false), ("(hover)", true), ("(pointer)", true), ("(orientation)", true),
        ("(prefers-color-scheme)", true), ("(prefers-reduced-motion)", false), ("(prefers-contrast)", false),
        ("(forced-colors)", false), ("(update)", true), ("(scripting)", false),
        ("(min-aspect-ratio: 1/1)", true), ("(max-aspect-ratio: 1/1)", false), ("(aspect-ratio > 1)", true),
        ("(aspect-ratio: 64/41)", true), ("(aspect-ratio: 1280 / 820)", true), ("(aspect-ratio > 0/1)", true),
        ("(min-aspect-ratio: 1 / 0)", false), ("(aspect-ratio: 0/0)", false), ("not (aspect-ratio: -1/2)", false),
        ("(1 < aspect-ratio < 2)", true), ("(min-device-width: 100px)", true), ("(device-aspect-ratio: 64/41)", true),
        ("(-webkit-min-device-pixel-ratio: 1)", true), ("(-webkit-device-pixel-ratio: 1)", true),
        ("(-webkit-max-device-pixel-ratio: 0.5)", false), ("(-webkit-min-device-pixel-ratio: 1.5)", false),
        ("(min--moz-device-pixel-ratio: 1)", false), ("(min-hover: hover)", false), ("(min-width)", false),
        ("(overflow-block: scroll)", true), ("(overflow-inline: scroll)", true), ("(overflow-block: paged)", false),
        ("(dynamic-range: standard)", true), ("(dynamic-range: high)", false), ("(color-gamut: srgb)", true),
        ("(color-gamut: p3)", false), ("(display-mode: browser)", true), ("(display-mode: standalone)", false),
        ("(scan: progressive)", true), ("(horizontal-viewport-segments: 1)", true),
        ("(vertical-viewport-segments > 1)", false), ("(device-posture: continuous)", true),
        ("(width) or (bogus-feature)", true), ("screen and (width) and (height)", true),
        ("((width) and (height)) or (color)", true), ("not (not (color))", true), ("(width: 1280px)", true),
        ("(100px < width < 2000px)", true), ("(100px < width > 50px)", false), ("(resolution: 1dppx)", true),
        ("(min-resolution: 2dppx)", false), ("(color: -1)", false), ("(width: 100px 200px)", false),
    ] {
        assert_eq!(evaluate_media(query, 1280.0, 820.0), expected, "{query}");
    }
}

/// HTML §4.16.3: `:buffering` matches a media element that is not paused
/// while its network state is loading with at most current data.
#[test]
fn buffering_matches_unpaused_media_waiting_for_data() {
    let mut doc = crate::html::parse_html("<video id=v src=clip.mp4></video>");
    let video = doc.get_element_by_id("v").unwrap();
    assert!(doc.media_ready_state(video).is_some());
    {
        let state = doc.media_states.get_mut(&video).unwrap();
        state.metadata_loaded = true;
        state.network_state = crate::video::MEDIA_NETWORK_LOADING;
        state.ready_state = crate::video::MEDIA_HAVE_METADATA;
    }
    assert_eq!(doc.query_selector("video:buffering"), None, "paused");
    assert!(doc.media_play(video));
    assert_eq!(doc.query_selector("video:buffering"), Some(video));
    // The pseudo-class is matched, so `selector()` advertises it even though
    // no runtime path enters NETWORK_LOADING yet (it answers false for every
    // element; see `resource_state_pseudo_classes_are_advertised`).
    assert!(crate::css::parser::supports_condition_matches("selector(:buffering)"));
    assert!(doc.media_pause(video));
    assert_eq!(doc.query_selector("video:buffering"), None, "paused again");
}

/// Clamped extreme lengths reach layout, shaping and rasterization as finite
/// values: the frame completes without a giant allocation. (Chrome also caps
/// computed font-size at 10000px; this engine keeps the generic length limit.)
#[test]
fn clamped_extreme_lengths_render_without_unbounded_work() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}</style>\
        <div style='font-size:calc(infinity * 1px)'>x</div><div style='width:calc(infinity * 1px);height:4px;background:red'></div>\
        <div style='margin-left:1e40px;letter-spacing:calc(infinity * 1px)'>ab</div>\
        <div style='border-left:solid calc(infinity * 1px);height:2px'></div>", 200.0, 100.0);
    let mut pixels = tiny_skia::Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let x = doc.query_selector("div").unwrap();
    assert_eq!(doc.computed_style_property(x, "font-size"), "33554432px");
}

/// HTML §4.16.3: `:-webkit-autofill` is a legacy alias of `:autofill`, so a
/// rule list that names it is kept and matches autofilled controls.
#[test]
fn webkit_autofill_aliases_autofill() {
    let mut doc = crate::html::parse_html("<input id=a><input id=b>");
    let a = doc.get_element_by_id("a").unwrap();
    doc.set_autofilled(a, true);
    assert_eq!(doc.query_selector("input:-webkit-autofill"), Some(a));
    assert_eq!(doc.query_selector("input:-WEBKIT-AUTOFILL, b"), Some(a));
    assert!(crate::css::parser::supports_condition_matches("selector(:-webkit-autofill)"));
    assert!(!crate::css::parser::supports_condition_matches("selector(:-webkit-autofill(x))"));
}

/// Probe (ignored): evaluates every line of the file named by
/// `WC_SUPPORTS_PROBE` as an `@supports` condition and panics with the
/// results, for comparison with Chrome's `CSS.supports()`.
#[test]
#[ignore]
fn probe_supports_conditions_from_file() {
    let path = std::env::var("WC_SUPPORTS_PROBE").expect("set WC_SUPPORTS_PROBE");
    let text = std::fs::read_to_string(path).unwrap();
    let out: String = text.lines().filter(|line| !line.is_empty())
        .map(|line| format!("{line} => {}\n", crate::css::parser::supports_condition_matches(line))).collect();
    panic!("PROBE\n{out}");
}

/// Probe (ignored): lays out the HTML file named by `WC_STYLE_PROBE` at
/// 1280px and prints, for every element with an id, the computed values of
/// the comma-separated properties in `WC_STYLE_PROPS` and its border box.
#[test]
#[ignore]
fn probe_computed_styles_from_file() {
    let path = std::env::var("WC_STYLE_PROBE").expect("set WC_STYLE_PROBE");
    let props = std::env::var("WC_STYLE_PROPS").unwrap_or_default();
    let html = std::fs::read_to_string(path).unwrap();
    let mut doc = parse_and_layout(&html, 1280.0);
    let ids: Vec<String> = doc.query_selector_all("[id]").into_iter()
        .filter_map(|node| doc.get_attribute(node, "id").map(|id| id.to_string())).collect();
    let mut out = String::new();
    for id in ids {
        let node = doc.get_element_by_id(&id).unwrap();
        let rect = doc.get_bounding_client_rect(node);
        out += &format!("#{id} rect={rect:?}");
        for property in props.split(',').filter(|p| !p.is_empty()) {
            out += &format!(" {property}={:?}", doc.computed_style_property(node, property));
        }
        out += "\n";
    }
    panic!("PROBE\n{out}");
}

/// css-env-1 §3: `env()` substitutes before any property grammar, so
/// fallbacks reach property-specific parsers (track lists, shadows, filters,
/// images, ratios, counters, transitions, grid placement, shorthands) whole.
/// Expected values are Chrome 155's (`$S/to/env.html`), including its
/// shortest `transition` readback (`$S/to/trs.html`); `viewport-segment-*`
/// is undefined without a multi-segment display and takes the fallback.
#[test]
fn env_fallbacks_reach_every_property_grammar() {
    let mut doc = parse_and_layout("<style>#d{display:grid;grid-template-columns:env(nope, 10px 20px);\
        font-family:env(nope, serif);text-shadow:env(nope, 1px 2px red);filter:env(nope, blur(2px));\
        margin:env(safe-area-inset-left) env(nope, 3px);mask-image:env(nope, linear-gradient(red, blue));\
        width:env(viewport-segment-width 0 0, 50px);aspect-ratio:env(nope, 2 / 1);counter-reset:env(nope, a 2);\
        transition:env(nope, opacity 1s);grid-area:env(nope, 1 / 2);font:env(nope, 12px Arial);\
        border:env(nope, 3px solid green)}</style><div id=d></div>", 800.0);
    let d = doc.get_element_by_id("d").unwrap();
    for (property, expected) in [("grid-template-columns", "10px 20px"), ("font-family", "Arial"),
        ("text-shadow", "rgb(255, 0, 0) 1px 2px 0px"), ("filter", "blur(2px)"), ("margin", "0px 3px"),
        ("mask-image", "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"), ("width", "50px"),
        ("aspect-ratio", "2 / 1"), ("counter-reset", "a 2"), ("transition", "opacity 1s"),
        ("grid-row-start", "1"), ("grid-column-start", "2"), ("font-size", "12px"),
        ("border-top-width", "3px"), ("border-top-color", "rgb(0, 128, 0)")] {
        assert_eq!(doc.computed_style_property(d, property), expected, "{property}");
    }
}

/// CSSOM shortest serialization of the computed `transition` shorthand,
/// as Chrome 155 reads it back (`$S/to/trs.html`).
#[test]
fn computed_transition_shorthand_drops_initial_components() {
    let cases = [("", "all"), ("opacity 1s", "opacity 1s"), ("opacity", "opacity"), ("all 0s", "all"),
        ("opacity 0s 1s", "opacity 0s 1s"), ("opacity 1s linear", "opacity 1s linear"),
        ("opacity 1s ease 0s allow-discrete", "opacity 1s allow-discrete"),
        ("opacity 1s, color 2s ease-in 1s", "opacity 1s, color 2s ease-in 1s"),
        ("width 0s linear", "width linear"), ("1s", "1s")];
    let html: String = cases.iter().enumerate()
        .map(|(index, (value, _))| format!("<div id=t{index} style='transition:{value}'></div>")).collect();
    let mut doc = parse_and_layout(&html, 800.0);
    for (index, (value, expected)) in cases.iter().enumerate() {
        let node = doc.get_element_by_id(&format!("t{index}")).unwrap();
        assert_eq!(doc.computed_style_property(node, "transition"), *expected, "{value:?}");
    }
}

/// Substituted identifier escapes decode outside ordinary declarations too:
/// in an SVG element's own paint properties and in a container style query
/// (css-syntax-3 §4.3.7; Chrome 155 paints the rect red and matches the
/// query).
#[test]
fn substituted_escapes_decode_in_svg_paint_and_style_queries() {
    let mut doc = parse_and_layout(r"<style>body{margin:0} #c{container-name:q;--d:\62 lock;display:block}
        @container q style(display: var(--d)) { #t { width: 37px } }</style>
        <div id=c><div id=t></div></div>", 800.0);
    let t = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.computed_style_property(t, "width"), "37px");

    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>body{margin:0}</style><svg width=20 height=10>
        <rect width=20 height=10 style="--c: r\65 d; fill: var(--c)"/></svg>"#, 40.0);
    let mut pixmap = tiny_skia::Pixmap::new(40, 20).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let px = pixmap.pixel(10, 5).unwrap().demultiply();
    assert_eq!((px.red(), px.green(), px.blue()), (255, 0, 0));
}
