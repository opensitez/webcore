//! css-ui-4 §6.2 caret properties: `caret-color` keyword inheritance,
//! `caret-shape`, `caret-animation` and the `caret` shorthand.
//!
//! Oracles: Chrome 155 probes (getComputedStyle, CSS.supports and headless
//! screenshots, 2026-10-28) and WPT `css/css-ui/parsing/caret-*`. Chrome
//! rejects the `caret` shorthand; the shorthand cases follow the spec.

use super::harness::parse_and_layout;
use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn computed(html: &str, id: &str, property: &str) -> String {
    let mut doc = parse_and_layout(html, 400.0);
    let node = doc.get_element_by_id(id).unwrap();
    doc.computed_style_property(node, property)
}

#[test]
fn caret_color_currentcolor_inherits_as_the_keyword() {
    let html = "<style>#a{color:red;caret-color:currentcolor}#b{color:blue}#c{color:lime}</style>\
        <div id=a><span id=b></span></div><div id=c></div>";
    // Chrome: #b reads rgb(0, 0, 255), not the parent's resolved red.
    assert_eq!(computed(html, "a", "caret-color"), "rgb(255, 0, 0)");
    assert_eq!(computed(html, "b", "caret-color"), "rgb(0, 0, 255)");
    // `auto` resolves to the used colour (WPT caret-color-computed.html).
    assert_eq!(computed(html, "c", "caret-color"), "rgb(0, 255, 0)");
    let doc = parse_and_layout(&format!("<html><body>{html}</body></html>"), 400.0);
    let b = doc.get_element_by_id("b").unwrap();
    let b = doc.get_node(b).unwrap();
    assert_eq!(crate::css::caret::caret_paint(&b.style).color, crate::types::Color::rgb(0, 0, 255));
}

#[test]
fn caret_color_explicit_colour_after_currentcolor_is_not_rebound() {
    let html = "<style>#a{color:red;caret-color:currentcolor}#b{color:blue;caret-color:lime}\
        #c{color:blue;caret:underscore}#d{caret-color:bogus}</style>\
        <div id=a><span id=b></span><span id=c></span><span id=d></span></div>";
    assert_eq!(computed(html, "b", "caret-color"), "rgb(0, 255, 0)");
    // The shorthand resets caret-color to auto, which resolves to `color`.
    assert_eq!(computed(html, "c", "caret-color"), "rgb(0, 0, 255)");
    // An invalid value is dropped: the inherited keyword survives.
    assert_eq!(computed(html, "d", "caret-color"), "rgb(255, 0, 0)");
}

#[test]
fn caret_shape_and_animation_parse_inherit_and_serialize() {
    let html = "<style>#a{caret-shape:BLOCK;caret-animation:manual}#c{caret-shape:underscore;caret-shape:circle}\
        #d{caret-shape:bar;caret-animation:auto}#e{caret-shape:unset}</style>\
        <div id=a><span id=b></span><span id=d><i id=e></i></span></div><div id=c></div><div id=f></div>";
    assert_eq!(computed(html, "a", "caret-shape"), "block");
    assert_eq!(computed(html, "a", "caret-animation"), "manual");
    assert_eq!(computed(html, "b", "caret-shape"), "block", "inherited");
    assert_eq!(computed(html, "b", "caret-animation"), "manual", "inherited");
    assert_eq!(computed(html, "c", "caret-shape"), "underscore", "invalid later value is dropped");
    assert_eq!(computed(html, "d", "caret-shape"), "bar");
    assert_eq!(computed(html, "d", "caret-animation"), "auto");
    assert_eq!(computed(html, "e", "caret-shape"), "bar", "unset inherits");
    assert_eq!(computed(html, "f", "caret-shape"), "auto");
    assert_eq!(computed(html, "f", "caret-animation"), "auto");
}

#[test]
fn caret_declarations_validate_like_chrome_and_the_spec() {
    use crate::css::parser::declaration_is_valid as valid;
    for (property, value, expected) in [
        ("caret-shape", "BLOCK", true), ("caret-shape", "underscore", true), ("caret-shape", "auto", true),
        ("caret-shape", "bar block", false), ("caret-shape", "circle", false),
        ("caret-animation", "manual", true), ("caret-animation", "auto", true),
        ("caret-animation", "none", false),
        ("caret-color", "auto", true), ("caret-color", "currentcolor", true), ("caret-color", "red", true),
        ("caret-color", "bogus", false),
        // Spec-only: Chrome 155 rejects the `caret` shorthand entirely.
        ("caret", "auto", true), ("caret", "red bar", true), ("caret", "currentcolor underscore manual", true),
        ("caret", "auto auto auto", true), ("caret", "auto auto manual", true),
        // Two-value `caret-color` (css-ui-4, WPT caret-color-valid.html;
        // Chrome 155 rejects it), also inside the shorthand.
        ("caret-color", "auto auto", true), ("caret-color", "red rgb(0, 255, 0)", true),
        ("caret-color", "red green blue", false), ("caret-color", "red, green", false),
        ("caret", "red red", true), ("caret", "auto auto auto auto", true),
        ("caret", "red bar red", false), ("caret", "bar block", false), ("caret", "auto auto auto auto auto", false),
    ] {
        assert_eq!(valid(property, value), expected, "{property}: {value}");
    }
}

#[test]
fn caret_shorthand_sets_and_resets_its_longhands() {
    let html = "<style>#a{caret:block manual red}#b{caret-color:red;caret-shape:block;caret:manual}\
        #c{caret:auto}</style><div id=a></div><div id=b></div><div id=c></div>";
    assert_eq!(computed(html, "a", "caret-color"), "rgb(255, 0, 0)");
    assert_eq!(computed(html, "a", "caret-shape"), "block");
    assert_eq!(computed(html, "a", "caret-animation"), "manual");
    assert_eq!(computed(html, "a", "caret"), "rgb(255, 0, 0) manual block");
    assert_eq!(computed(html, "b", "caret-color"), "rgb(0, 0, 0)", "omitted color resets to auto");
    assert_eq!(computed(html, "b", "caret-shape"), "auto");
    assert_eq!(computed(html, "b", "caret-animation"), "manual");
    assert_eq!(computed(html, "c", "caret-shape"), "auto");
}

#[test]
fn caret_shorthand_cssom_expands_and_serializes() {
    let mut doc = crate::parse_html("<div id=t style=\"caret: underscore red\"></div>");
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.get_style_property(id, "caret-color").unwrap_or_default(), "red");
    assert_eq!(doc.get_style_property(id, "caret-shape").unwrap_or_default(), "underscore");
    assert_eq!(doc.get_style_property(id, "caret-animation").unwrap_or_default(), "auto");
    assert_eq!(doc.get_style_property(id, "caret").unwrap_or_default(), "red underscore");
    doc.set_style_property(id, "caret", "auto");
    assert_eq!(doc.get_style_property(id, "caret").unwrap_or_default(), "auto");
    doc.set_style_property(id, "caret-animation", "manual");
    assert_eq!(doc.get_style_property(id, "caret").unwrap_or_default(), "manual");
    doc.set_style_property(id, "caret", "red red red");
    assert_eq!(doc.get_style_property(id, "caret").unwrap_or_default(), "manual", "invalid value is ignored");
}

#[test]
fn style_queries_see_caret_longhands() {
    let doc = parse_and_layout(
        r#"<html><head><style>
          .outer { caret-shape: block; caret-color: currentcolor; }
          .target { color: red; }
          @container style(caret-shape: block) { .target { color: green; } }
          @container style(caret-animation: manual) { .target { color: blue; } }
          @container style(caret-color: currentcolor) { .target { outline-color: green; } }
        </style></head><body><div class="outer"><div id="target" class="target">x</div></div></body></html>"#,
        800.0,
    );
    let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
    assert_eq!(target.style.text.color, crate::types::Color::rgb(0, 128, 0));
    assert_eq!(target.style.border.outline_color, crate::types::Color::rgb(0, 128, 0));
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pixels.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

/// Columns (x range) and rows (y range) of pure-red caret pixels.
fn red_bounds(pixels: &Pixmap) -> Option<(u32, u32, u32, u32)> {
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..pixels.height() {
        for x in 0..pixels.width() {
            let (r, g, b) = rgb(pixels, x, y);
            if r > 240 && g < 20 && b < 20 {
                bounds = Some(bounds.map_or((x, x, y, y), |(l, r, t, b)| (l.min(x), r.max(x), t.min(y), b.max(y))));
            }
        }
    }
    bounds
}

fn textarea_caret(shape: &str, cursor: u32) -> (Pixmap, Option<(u32, u32, u32, u32)>) {
    textarea_caret_with(shape, cursor, "font:40px monospace;line-height:46px")
}

fn textarea_caret_with(shape: &str, cursor: u32, font: &str) -> (Pixmap, Option<(u32, u32, u32, u32)>) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&format!(
        "<style>body{{margin:0;background:white}}textarea{{display:block;width:200px;height:60px;padding:0;\
         border:0;{font};background:white;color:black;caret-color:red;\
         caret-shape:{shape};resize:none}}</style><textarea id=t>abc</textarea>"
    ), 240.0, 100.0);
    let id = doc.get_element_by_id("t").unwrap();
    doc.focused_box = id;
    assert!(doc.set_selection_range(id, cursor, cursor, None));
    let mut pixels = Pixmap::new(240, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let bounds = red_bounds(&pixels);
    (pixels, bounds)
}

#[test]
fn native_block_caret_covers_the_next_character_and_keeps_its_glyph() {
    let (_, bar) = textarea_caret("bar", 1);
    let (bar_l, bar_r, ..) = bar.expect("bar caret paints");
    assert!(bar_r - bar_l <= 1, "a bar is one pixel wide: {bar:?}");
    let (pixels, block) = textarea_caret("block", 1);
    let (l, r, t, b) = block.expect("block caret paints");
    // Chrome: x 34..57 for a 24px monospace advance, full line height.
    assert!((l as i32 - bar_l as i32).abs() <= 1, "block starts at the insertion point: {block:?} vs {bar:?}");
    let width = r - l + 1;
    assert!((18..=28).contains(&width), "block spans one monospace advance: {width}");
    assert!(b - t > 30, "block spans the line: {block:?}");
    let dark = (l..=r).flat_map(|x| (t..=b).map(move |y| (x, y)))
        .filter(|&(x, y)| { let (r, g, b) = rgb(&pixels, x, y); r < 60 && g < 60 && b < 60 }).count();
    assert!(dark > 20, "the covered glyph stays visible in the text colour: {dark} dark pixels");
}

#[test]
fn native_block_and_underscore_carets_at_the_end_use_the_zero_advance() {
    let (_, block) = textarea_caret("block", 3);
    let (l, r, ..) = block.expect("end-of-text block caret paints");
    assert!((18..=28).contains(&(r - l + 1)), "'0' advance: {block:?}");
    let (_, underscore) = textarea_caret("underscore", 1);
    let (l, r, t, b) = underscore.expect("underscore caret paints");
    assert!(b - t <= 1, "underscore is a thin line: {underscore:?}");
    assert!((18..=28).contains(&(r - l + 1)), "underscore spans the next character: {underscore:?}");
    assert!(t > 30, "underscore sits at the bottom of the line: {underscore:?}");
}

#[test]
fn contenteditable_block_caret_follows_the_text_caret() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0;background:white}#ed{font:40px/46px monospace;color:black;\
         caret-color:red;caret-shape:block}</style><div id=ed contenteditable>abc</div>",
        240.0,
    );
    let ed = doc.get_element_by_id("ed").unwrap();
    doc.editor.has_focus = true;
    doc.editor.caret_box = Some(ed);
    doc.editor.caret_local = 1;
    doc.editor.caret_visible = true;
    let mut pixels = Pixmap::new(240, 80).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let (l, r, t, b) = red_bounds(&pixels).expect("block caret paints");
    assert!((18..=28).contains(&(r - l + 1)), "one character wide: {:?}", (l, r, t, b));
    assert!((20..=28).contains(&l), "starts after 'a': {l}");
    assert!(b - t > 30);
}

/// A block caret over a gradient paints like one over a flat colour: each
/// covered background pixel takes the caret colour and the glyph keeps the
/// text colour, because coverage is measured against the textless page
/// under the block rather than one estimated background colour.
#[test]
fn block_caret_over_a_gradient_matches_a_flat_background() {
    let caret_pixels = |background: &str, textarea: bool| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}#ed{{display:block;width:200px;height:60px;padding:0;border:0;\
             font:40px/46px monospace;color:black;background:{background};caret-color:red;caret-shape:block;\
             resize:none}}</style>{}",
            if textarea { "<textarea id=ed>abc</textarea>" } else { "<div id=ed contenteditable>abc</div>" }
        ), 240.0, 80.0);
        let ed = doc.get_element_by_id("ed").unwrap();
        if textarea {
            doc.focused_box = ed;
            assert!(doc.set_selection_range(ed, 1, 1, None));
        } else {
            doc.editor.has_focus = true;
            doc.editor.caret_box = Some(ed);
            doc.editor.caret_local = 1;
            doc.editor.caret_visible = true;
        }
        let mut pixels = Pixmap::new(240, 80).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let (l, r, t, b) = red_bounds(&pixels).expect("block caret paints");
        let region = (l..=r).flat_map(|x| (t..=b).map(move |y| (x, y)));
        let red = region.clone().filter(|&(x, y)| {
            let (r, g, b) = rgb(&pixels, x, y);
            r > 240 && g < 20 && b < 20
        }).count();
        let ink = region.filter(|&(x, y)| rgb(&pixels, x, y).0 < 128).count();
        ((l, r, t, b), red, ink)
    };
    for textarea in [false, true] {
        let flat = caret_pixels("white", textarea);
        let gradient = caret_pixels("linear-gradient(to right, white, #00f)", textarea);
        assert_eq!(gradient.0, flat.0, "textarea={textarea}: same block");
        assert!(gradient.1.abs_diff(flat.1) <= 2, "textarea={textarea}: caret pixels {} vs {}", gradient.1, flat.1);
        assert!(gradient.2.abs_diff(flat.2) <= 2, "textarea={textarea}: glyph pixels {} vs {}", gradient.2, flat.2);
        assert!(flat.2 > 20, "the covered glyph shows");
    }
}

/// WPT css-ui `caret-eol-001…004` (ported: they place the caret from
/// script): a block caret at the end of a line that fills its `5ch` box is
/// painted even though it overflows, also under `overflow: hidden`/`clip`
/// and when the text overflows the scrollport.
#[test]
fn end_of_line_block_caret_is_visible_when_it_overflows() {
    for (overflow, text) in [("visible", "abcde"), ("hidden", "abcde"), ("clip", "abcde"), ("hidden", "abcdefghijkl")] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}#ed{{font-size:40px;font-family:monospace;width:5ch;\
             caret-color:orange;caret-shape:block;caret-animation:manual;outline:none;overflow:{overflow};\
             white-space:pre}}</style><div id=ed contenteditable spellcheck=false>{text}</div>"), 400.0, 80.0);
        let ed = doc.get_element_by_id("ed").unwrap();
        doc.editor.has_focus = true;
        doc.editor.caret_box = Some(ed);
        doc.editor.caret_local = text.len();
        doc.editor.caret_visible = true;
        let mut pixels = Pixmap::new(400, 80).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let orange = (0..400).flat_map(|x| (0..80).map(move |y| (x, y))).filter(|&(x, y)| {
            let (r, g, b) = rgb(&pixels, x, y);
            r > 230 && (140..=190).contains(&g) && b < 40
        }).count();
        assert!(orange > 200, "overflow:{overflow} {text}: {orange} orange pixels");
    }
}

#[test]
fn manual_caret_animation_does_not_blink() {
    for (animation, blinks) in [("auto", true), ("manual", false)] {
        let mut doc = parse_and_layout(&format!(
            "<html><body><style>#ed{{caret-animation:{animation}}}</style><div id=ed contenteditable>abc</div></body></html>"
        ), 400.0);
        let ed = doc.get_element_by_id("ed").unwrap();
        doc.editor.has_focus = true;
        doc.editor.caret_box = Some(ed);
        doc.editor.caret_local = 1;
        doc.editor.caret_visible = true;
        assert_eq!(doc.caret_blinks(), blinks, "{animation}");
        doc.editor.last_blink = std::time::Instant::now() - std::time::Duration::from_secs(5);
        doc.caret_blink_update();
        assert_eq!(doc.editor.caret_visible, !blinks, "{animation}: caret after one blink period");
    }
}

#[test]
fn caret_shape_and_animation_transition_discretely_with_allow_discrete() {
    use std::time::{Duration, Instant};
    let cases = [("caret-shape", "bar", "block"), ("caret-animation", "auto", "manual")];
    let mut html = String::from("<style>.d{transition:all 1s linear allow-discrete}</style>");
    for (index, (property, from, _)) in cases.iter().enumerate() {
        html.push_str(&format!("<div id=d{index} class=d style=\"{property}:{from}\">x</div>"));
    }
    let mut doc = crate::parse_html(&html);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let read = |doc: &crate::types::Document, index: usize, property: &str| {
        let id = doc.get_element_by_id(&format!("d{index}")).unwrap();
        doc.animation_overrides.get(&id)
            .and_then(|values| values.iter().find(|(name, _)| name == property))
            .map(|(_, value)| value.clone())
            .or_else(|| crate::types::animation_helpers::transition_before_change_value(
                doc.get_computed_style(id)?, property))
            .unwrap_or_default()
    };
    for (index, (property, _, to)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("d{index}")).unwrap();
        crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), property, to);
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(300));
    for (index, (property, from, _)) in cases.iter().enumerate() {
        assert_eq!(read(&doc, index, property), *from, "{property} at 30%");
    }
    doc.tick_animations(start + Duration::from_millis(600));
    for (index, (property, _, to)) in cases.iter().enumerate() {
        assert_eq!(read(&doc, index, property), *to, "{property} at 60%");
    }
}

#[test]
fn underscore_caret_sits_at_the_font_content_bottom_not_the_line_box() {
    // Chrome 155: 20px monospace with line-height 50px puts the underscore
    // 36px below the line top (content-area bottom), not at 49px.
    let (_, underscore) = textarea_caret_with("underscore", 1, "font:20px monospace;line-height:50px");
    let (_, _, t, b) = underscore.expect("underscore caret paints");
    assert!(b - t <= 1 && (32..=40).contains(&t), "content-area bottom: {underscore:?}");
    let (_, block) = textarea_caret_with("block", 1, "font:20px monospace;line-height:50px");
    let (_, _, t, b) = block.expect("block caret paints");
    assert!(t >= 10 && b <= 40, "block spans the content area: {block:?}");
}

#[test]
fn two_value_caret_color_computes_like_wpt() {
    // WPT css-ui/parsing/caret-color-computed.html, with `color: blue`.
    for (value, expected) in [
        ("red rgb(0, 255, 0)", "rgb(255, 0, 0) rgb(0, 255, 0)"),
        ("auto rgb(0, 255, 0)", "rgb(0, 0, 255) rgb(0, 255, 0)"),
        ("currentcolor red", "rgb(0, 0, 255) rgb(255, 0, 0)"),
        ("auto auto", "rgb(0, 0, 255)"),
        ("rgb(0, 255, 0) auto", "rgb(0, 255, 0)"),
        ("currentcolor currentcolor", "rgb(0, 0, 255) rgb(0, 0, 255)"),
        ("auto currentcolor", "rgb(0, 0, 255) rgb(0, 0, 255)"),
        ("red transparent", "rgb(255, 0, 0) rgba(0, 0, 0, 0)"),
    ] {
        let html = format!("<style>#t{{color:blue;caret-color:{value}}}</style><div id=t></div>");
        assert_eq!(computed(&html, "t", "caret-color"), expected, "{value}");
    }
    // The second `currentcolor` inherits as the keyword; a later single
    // value resets the second component to `auto`.
    let html = "<style>#a{color:red;caret-color:auto currentcolor}#b{color:lime}#c{caret-color:red auto lime;caret-color:blue}</style>\
        <div id=a><span id=b></span><span id=c></span></div>";
    assert_eq!(computed(html, "b", "caret-color"), "rgb(0, 255, 0) rgb(0, 255, 0)");
    assert_eq!(computed(html, "c", "caret-color"), "rgb(0, 0, 255)");
    let html = "<style>#a{caret:block red lime}</style><div id=a></div>";
    assert_eq!(computed(html, "a", "caret-color"), "rgb(255, 0, 0) rgb(0, 255, 0)");
    let mut doc = crate::parse_html("<div id=t style=\"caret-color: red auto\"></div>");
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.get_style_property(id, "caret-color").unwrap_or_default(), "red auto", "specified keeps both");
    doc.set_style_property(id, "caret", "lime white underscore");
    assert_eq!(doc.get_style_property(id, "caret-color").unwrap_or_default(), "lime white");
    assert_eq!(doc.get_style_property(id, "caret").unwrap_or_default(), "lime white underscore");
}

#[test]
fn second_caret_color_paints_the_character_under_a_native_block_caret() {
    // WPT css-ui/caret-color-block-shape-text-color-001/-002: the covered
    // character takes the second value; `auto` keeps the text colour.
    let count = |second: &str, want: fn((u8, u8, u8)) -> bool| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}textarea{{display:block;width:200px;height:60px;padding:0;\
             border:0;font:40px monospace;line-height:46px;background:white;color:black;caret-color:red {second};\
             caret-shape:block;resize:none}}</style><textarea id=t>abc</textarea>"
        ), 240.0, 100.0);
        let id = doc.get_element_by_id("t").unwrap();
        doc.focused_box = id;
        assert!(doc.set_selection_range(id, 1, 1, None));
        let mut pixels = Pixmap::new(240, 100).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let (l, r, t, b) = red_bounds(&pixels).expect("block caret paints");
        (l..=r).flat_map(|x| (t..=b).map(move |y| (x, y))).filter(|&(x, y)| want(rgb(&pixels, x, y))).count()
    };
    let lime = |(r, g, b): (u8, u8, u8)| r < 60 && g > 200 && b < 60;
    let dark = |(r, g, b): (u8, u8, u8)| r < 60 && g < 60 && b < 60;
    assert!(count("lime", lime) > 20, "glyph painted in the second colour");
    assert_eq!(count("lime", dark), 0, "no glyph pixel keeps the text colour");
    assert!(count("auto", dark) > 20, "auto keeps the text colour");
    assert_eq!(count("auto", lime), 0);
}

/// css-ui-4 §6.2.1: a two-value `caret-color` animates by computed value,
/// component-wise; an omitted second component is `auto`, and `auto`
/// against a colour (WPT `caret-color-interpolation`: no interpolation from
/// `auto`) makes the whole value discrete.
#[test]
fn two_value_caret_color_interpolates_component_wise() {
    use crate::types::animation_helpers::{interpolate_property_value, transition_values_are_discrete};
    let single = |a: &str, b: &str| interpolate_property_value("caret-color", a, b, 0.25);
    let pair = interpolate_property_value("caret-color", "rgb(0, 0, 0) rgb(0, 0, 200)",
        "rgb(200, 0, 0) rgb(0, 0, 0)", 0.25);
    assert_eq!(pair, format!("{} {}", single("rgb(0, 0, 0)", "rgb(200, 0, 0)"), single("rgb(0, 0, 200)", "rgb(0, 0, 0)")));
    assert!(!transition_values_are_discrete("caret-color", "rgb(0, 0, 0) rgb(0, 0, 200)", "rgb(200, 0, 0) rgb(0, 0, 0)"));
    // `auto` first components stay `auto`; the second interpolates.
    let auto_first = interpolate_property_value("caret-color", "auto rgb(0, 0, 0)", "auto rgb(0, 200, 0)", 0.5);
    let half = interpolate_property_value("caret-color", "rgb(0, 0, 0)", "rgb(0, 200, 0)", 0.5);
    assert_eq!(auto_first, format!("auto {half}"));
    assert!(auto_first.starts_with("auto "));
    // One value against two: the omitted second is `auto`, which cannot meet a colour.
    assert!(transition_values_are_discrete("caret-color", "rgb(0, 0, 0)", "rgb(200, 0, 0) rgb(0, 0, 0)"));
    assert_eq!(interpolate_property_value("caret-color", "rgb(0, 0, 0)", "rgb(200, 0, 0) rgb(0, 0, 0)", 0.25),
        "rgb(0, 0, 0)");
    // Single values keep the ordinary colour path.
    assert!(!transition_values_are_discrete("caret-color", "rgb(0, 0, 0)", "rgb(200, 0, 0)"));
}
