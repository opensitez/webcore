//! CSSOM shorthand/longhand declaration-block behavior for inline styles.
//!
//! Oracles are copied from WPT `css/cssom/` (`shorthand-values.html`,
//! `overflow-serialization.html`, `flex-serialization.html`,
//! `cssstyledeclaration-all-shorthand.html`,
//! `cssstyledeclaration-csstext-all-shorthand.html`,
//! `cssstyledeclaration-removeProperty-all.html`,
//! `serialize-variable-reference.html`, `cssom-setProperty-shorthand.html`)
//! and from CSSOM-1 §6.7 "serialize a CSS declaration block" /
//! `getPropertyValue()` / `removeProperty()`.

use crate::parse_html;

fn element(style: &str) -> (crate::types::Document, u32) {
    let doc = parse_html(&format!("<div id=t style=\"{style}\"></div>"));
    let id = doc.get_element_by_id("t").unwrap();
    (doc, id)
}

fn value(doc: &crate::types::Document, id: u32, property: &str) -> String {
    doc.get_style_property(id, property).unwrap_or_default()
}

#[test]
fn cssom_shorthand_wpt_shorthand_values_canonical_css_text() {
    for (specified, expected) in [
        ("border: 1px; border-top: 1px;", "border: 1px;"),
        ("border: 1px solid red;", "border: 1px solid red;"),
        ("border: 1px red;", "border: 1px red;"),
        ("border: red;", "border: red;"),
        ("border-top: 1px; border-right: 1px; border-bottom: 1px; border-left: 1px; border-image: none;", "border: 1px;"),
        ("border-top: 1px; border-right: 1px; border-bottom: 1px; border-left: 1px;",
            "border-width: 1px; border-style: none; border-color: currentcolor;"),
        ("border-top: 1px; border-right: 2px; border-bottom: 3px; border-left: 4px;",
            "border-width: 1px 2px 3px 4px; border-style: none; border-color: currentcolor;"),
        ("border: 1px; border-top: 2px;",
            "border-width: 2px 1px 1px; border-style: none; border-color: currentcolor; border-image: none;"),
        ("border: 1px; border-top: 1px !important;",
            "border-right: 1px; border-bottom: 1px; border-left: 1px; border-image: none; border-top: 1px !important;"),
        ("border: 1px; border-top-color: red;",
            "border-width: 1px; border-style: none; border-color: red currentcolor currentcolor; border-image: none;"),
        ("border: solid; border-style: dotted", "border: dotted;"),
        ("border-width: 1px;", "border-width: 1px;"),
        ("overflow-x: scroll; overflow-y: hidden;", "overflow: scroll hidden;"),
        ("overflow-x: scroll; overflow-y: scroll;", "overflow: scroll;"),
        ("outline-width: 2px; outline-style: dotted; outline-color: blue;", "outline: blue dotted 2px;"),
        ("margin-top: 1px; margin-right: 2px; margin-bottom: 3px; margin-left: 4px;", "margin: 1px 2px 3px 4px;"),
        ("list-style-type: circle; list-style-position: inside; list-style-image: none;", "list-style: inside circle;"),
        ("list-style-type: lower-alpha;", "list-style-type: lower-alpha;"),
        ("font-family: sans-serif; line-height: 2em; font-size: 3em; font-style: italic; font-weight: bold;",
            "font-family: sans-serif; line-height: 2em; font-size: 3em; font-style: italic; font-weight: bold;"),
        ("padding-top: 1px; padding-right: 2px; padding-bottom: 3px; padding-left: 4px;", "padding: 1px 2px 3px 4px;"),
    ] {
        let (mut doc, id) = element("");
        doc.set_style_css_text(id, specified);
        assert_eq!(doc.style_css_text(id), expected, "{specified}");
    }
}

#[test]
fn cssom_shorthand_wpt_overflow_and_flex_serialization() {
    for (specified, expected) in [
        ("overflow: inherit", "overflow: inherit;"),
        ("overflow: hidden", "overflow: hidden;"),
        ("overflow-x: initial; overflow-y: initial", "overflow: initial;"),
        ("overflow-x: scroll; overflow-y: scroll", "overflow: scroll;"),
        ("overflow-x: scroll; overflow-y: hidden", "overflow: scroll hidden;"),
        ("flex: initial", "flex: initial;"),
        ("flex: initial; flex-basis: initial; flex-shrink: initial;", "flex: initial;"),
        ("flex: initial; flex-shrink: 0;", "flex-grow: initial; flex-basis: initial; flex-shrink: 0;"),
        ("flex: initial; flex-basis: 0; flex-shrink: 2;", "flex-grow: initial; flex-basis: 0px; flex-shrink: 2;"),
    ] {
        let (mut doc, id) = element("");
        doc.set_style_css_text(id, specified);
        assert_eq!(doc.style_css_text(id), expected, "{specified}");
    }
    let (mut doc, id) = element("");
    doc.set_style_css_text(id, "flex: 0");
    assert!(["flex: 0;", "flex: 0 1 0%;"].contains(&doc.style_css_text(id).as_str()), "{}", doc.style_css_text(id));
    // Element setters (overflow-serialization.html).
    doc.set_style_property(id, "overflow", "inherit");
    assert_eq!(value(&doc, id, "overflow"), "inherit");
    doc.set_style_property(id, "overflow", "hidden");
    assert_eq!(value(&doc, id, "overflow"), "hidden");
    doc.set_style_property(id, "overflow", "");
    doc.set_style_property(id, "overflow-x", "initial");
    doc.set_style_property(id, "overflow-y", "initial");
    assert_eq!(value(&doc, id, "overflow"), "initial");
    doc.set_style_property(id, "overflow-x", "scroll");
    doc.set_style_property(id, "overflow-y", "hidden");
    assert_eq!(value(&doc, id, "overflow"), "scroll hidden");
}

#[test]
fn cssom_shorthand_set_get_remove_common_shorthands() {
    let (mut doc, id) = element("");
    doc.set_style_property(id, "margin", "10px 20px");
    assert_eq!(value(&doc, id, "margin"), "10px 20px");
    assert_eq!(value(&doc, id, "margin-left"), "20px");
    doc.set_style_property(id, "margin-left", "5px");
    assert_eq!(value(&doc, id, "margin"), "10px 20px 10px 5px");
    doc.set_style_property(id, "margin-left", "5px !important");
    assert_eq!(value(&doc, id, "margin"), "", "mixed importance is not representable");
    assert_eq!(doc.get_style_property_priority(id, "margin").as_deref(), Some(""));
    assert_eq!(doc.remove_style_property(id, "margin").as_deref(), Some(""));
    for side in ["top", "right", "bottom", "left"] {
        assert_eq!(doc.get_style_property(id, &format!("margin-{side}")), None);
    }
    doc.set_style_property(id, "padding", "1px !important");
    assert_eq!(doc.get_style_property_priority(id, "padding").as_deref(), Some("important"));
    assert_eq!(doc.style_css_text(id), "padding: 1px !important;");
    doc.set_style_property(id, "inset", "1px 2px 3px");
    assert_eq!(value(&doc, id, "inset"), "1px 2px 3px");
    assert_eq!(value(&doc, id, "left"), "2px");
    doc.set_style_property(id, "overflow", "hidden auto");
    assert_eq!(value(&doc, id, "overflow-x"), "hidden");
    assert_eq!(value(&doc, id, "overflow-y"), "auto");
    doc.set_style_property(id, "flex", "1");
    assert_eq!(value(&doc, id, "flex-grow"), "1");
    assert_eq!(value(&doc, id, "flex-shrink"), "1");
    // An omitted basis is `0%` as in WPT flex-shorthand.html and Blink
    // (css-flexbox-1 §7.1's text says `0`); it matches the cascade's value.
    assert_eq!(value(&doc, id, "flex-basis"), "0%");
    assert_eq!(value(&doc, id, "flex"), "1 1 0%");
    doc.set_style_property(id, "flex", "none");
    assert_eq!(value(&doc, id, "flex"), "0 0 auto");
    doc.set_style_property(id, "border-width", "1px 2px");
    assert_eq!(value(&doc, id, "border-left-width"), "2px");
    assert_eq!(value(&doc, id, "border-width"), "1px 2px");
    doc.set_style_property(id, "border-radius", "4px");
    assert_eq!(value(&doc, id, "border-top-left-radius"), "4px");
    assert_eq!(value(&doc, id, "border-radius"), "4px");
    doc.set_style_property(id, "border-top", "2px dashed red");
    assert_eq!(value(&doc, id, "border-top"), "2px dashed red");
    doc.set_style_property(id, "list-style", "square inside");
    assert_eq!(value(&doc, id, "list-style"), "inside square");
    doc.set_style_property(id, "margin-block", "3px");
    assert_eq!(value(&doc, id, "margin-block-end"), "3px");
    assert_eq!(value(&doc, id, "margin-block"), "3px");
    doc.set_style_property(id, "flex-flow", "column wrap");
    assert_eq!(value(&doc, id, "flex-direction"), "column");
    assert_eq!(value(&doc, id, "flex-flow"), "column wrap");
}

#[test]
fn cssom_shorthand_authored_shorthands_expose_longhands_and_later_duplicates_win() {
    let (doc, id) = element("margin: 1px 2px; color: red; color: blue; padding: 3px; padding-left: 4px");
    assert_eq!(value(&doc, id, "margin-top"), "1px");
    assert_eq!(value(&doc, id, "margin-right"), "2px");
    assert_eq!(value(&doc, id, "margin"), "1px 2px");
    assert_eq!(value(&doc, id, "color"), "blue");
    assert_eq!(value(&doc, id, "padding"), "3px 3px 3px 4px");
    assert_eq!(doc.style_css_text(id), "margin: 1px 2px; color: blue; padding: 3px 3px 3px 4px;");
    let (doc, id) = element("color: red !important; color: blue");
    assert_eq!(value(&doc, id, "color"), "red");
    let (doc, id) = element("overflow: hidden scroll");
    assert_eq!(value(&doc, id, "overflow-y"), "scroll");
    assert_eq!(doc.style_property_len(id), 2);
}

#[test]
fn cssom_shorthand_set_property_shorthand_wpt_initial_loop() {
    for property in ["font", "border-top", "border-right", "border-bottom", "border-left", "border",
        "border-color", "border-style", "border-width", "background-position", "background-repeat",
        "border-spacing", "list-style", "margin", "outline", "padding", "background", "overflow",
        "border-radius", "flex", "flex-flow", "inset", "gap", "grid-area", "text-decoration",
        "transition", "animation", "columns", "column-rule", "place-items", "margin-inline",
        "padding-block", "inset-block", "border-block", "border-inline-start", "overscroll-behavior"]
    {
        for priority in ["", " !important"] {
            let (mut doc, id) = element("");
            doc.set_style_property(id, property, &format!("initial{priority}"));
            assert_eq!(value(&doc, id, property), "initial", "{property}{priority}");
            assert_eq!(doc.get_style_property_priority(id, property).unwrap_or_default(),
                if priority.is_empty() { "" } else { "important" }, "{property}{priority}");
            assert_eq!(doc.style_css_text(id), format!("{property}: initial{priority};"));
            doc.remove_style_property(id, property);
            assert_ne!(value(&doc, id, property), "initial", "{property} removed");
            assert_eq!(doc.style_property_len(id), 0, "{property} removed all longhands");
        }
    }
}

#[test]
fn cssom_shorthand_pending_substitution_longhands_and_css_text() {
    for (id_style, expected) in [
        ("font-size: var(--a);", "font-size: var(--a);"),
        ("font: var(--a);", "font: var(--a);"),
        ("font-size:var(--a);", "font-size: var(--a);"),
        ("font:var(--a);", "font: var(--a);"),
    ] {
        let (doc, id) = element(id_style);
        assert_eq!(doc.style_css_text(id), expected);
    }
    let (mut doc, id) = element("");
    doc.set_style_property(id, "margin", "var(--x) 2px");
    assert_eq!(value(&doc, id, "margin"), "var(--x) 2px");
    assert_eq!(doc.get_style_property(id, "margin-top").as_deref(), Some(""));
    assert_eq!(doc.get_style_property(id, "margin-left").as_deref(), Some(""));
    assert_eq!(doc.style_css_text(id), "margin: var(--x) 2px;");
    assert_eq!(doc.style_property_len(id), 4);
    assert_eq!(doc.style_property_item(id, 0).as_deref(), Some("margin-top"));
    // A longhand override leaves the other pending longhands empty (CSSOM
    // serializes them with an empty value) and breaks the shorthand.
    doc.set_style_property(id, "margin-top", "1px");
    assert_eq!(value(&doc, id, "margin"), "");
    assert_eq!(value(&doc, id, "margin-top"), "1px");
    assert_eq!(doc.style_css_text(id), "margin-top: 1px; margin-right: ; margin-bottom: ; margin-left: ;");
    assert_eq!(doc.remove_style_property(id, "margin").as_deref(), Some(""));
    assert_eq!(doc.style_property_len(id), 0);
    // The cascade still substitutes a pending shorthand.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<div id=t style='--x: 7px'></div>", 400.0);
    let id = doc.get_element_by_id("t").unwrap();
    doc.set_style_property(id, "padding", "var(--x)");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "padding-left"), "7px");
}

#[test]
fn cssom_shorthand_all_wpt_get_set_remove() {
    let (mut doc, id) = element("");
    doc.set_style_css_text(id, "width: 50px");
    assert_eq!(value(&doc, id, "all"), "");
    doc.set_style_css_text(id, "all: revert");
    assert_eq!(value(&doc, id, "all"), "revert");
    doc.set_style_css_text(id, "all: revert; width: 50px");
    assert_eq!(value(&doc, id, "all"), "");
    doc.set_style_css_text(id, "");
    doc.set_style_property(id, "all", "revert");
    assert_eq!(value(&doc, id, "width"), "revert");
    assert_eq!(value(&doc, id, "color"), "revert");
    doc.set_style_css_text(id, "width: 50px; color: green; direction: rtl");
    doc.remove_style_property(id, "all");
    assert_eq!(value(&doc, id, "width"), "");
    assert_eq!(value(&doc, id, "color"), "");
    assert_eq!(value(&doc, id, "direction"), "rtl");
    doc.set_style_css_text(id, "all: revert");
    doc.remove_style_property(id, "all");
    assert_eq!(value(&doc, id, "all"), "");
    doc.set_style_css_text(id, "width: 50px; all: revert");
    assert_eq!(value(&doc, id, "width"), "revert");
    assert_eq!(value(&doc, id, "all"), "revert");
    doc.set_style_css_text(id, "all: revert; width: 50px; all: unset");
    assert_eq!(value(&doc, id, "width"), "unset");
    assert_eq!(value(&doc, id, "all"), "unset");
    doc.set_style_css_text(id, "width: 50px; all: revert; width: 100px");
    assert_eq!(value(&doc, id, "width"), "100px");
    assert_eq!(value(&doc, id, "all"), "");
    // cssstyledeclaration-removeProperty-all.html
    let (mut doc, id) = element("");
    doc.set_style_property(id, "width", "40px");
    assert_eq!(doc.style_property_len(id), 1);
    doc.remove_style_property(id, "all");
    assert_eq!(doc.style_property_len(id), 0);
}

#[test]
fn cssom_shorthand_all_wpt_css_text() {
    for (specified, expected) in [
        ("all: inherit", "all: inherit;"),
        ("width: 100px; all: inherit; height: inherit", "all: inherit;"),
        ("direction: ltr; all: inherit; unicode-bidi: plaintext", "direction: ltr; all: inherit; unicode-bidi: plaintext;"),
        ("width: 100px; --a: a; all: inherit; --b: b; height: inherit", "--a: a; all: inherit; --b: b;"),
    ] {
        let (mut doc, id) = element("");
        doc.set_style_css_text(id, specified);
        assert_eq!(doc.style_css_text(id), expected, "{specified}");
    }
    let (mut doc, id) = element("");
    doc.set_style_css_text(id, "--foo: bar; all: initial");
    assert!(doc.style_css_text(id).contains("--foo: bar"));
}

#[test]
fn cssom_shorthand_attribute_round_trips_through_cascade() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<div id=t></div>", 400.0);
    let id = doc.get_element_by_id("t").unwrap();
    doc.set_style_property(id, "border", "3px solid rgb(255, 0, 0)");
    doc.set_style_property(id, "margin", "1px 2px 3px 4px");
    doc.set_style_property(id, "overflow", "hidden");
    assert_eq!(doc.get_attribute(id, "style").as_deref(),
        Some("border: 3px solid rgb(255, 0, 0); margin: 1px 2px 3px 4px; overflow: hidden;"));
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "border-left-width"), "3px");
    assert_eq!(doc.computed_style_property_current(id, "border-top-style"), "solid");
    assert_eq!(doc.computed_style_property_current(id, "margin-left"), "4px");
    assert_eq!(doc.computed_style_property_current(id, "overflow-y"), "hidden");
}

/// CSSOM "set a CSS declaration" updates a longhand in place, so a longhand
/// set over a pending-substitution shorthand keeps that longhand's slot
/// (Blink: `margin-top` first). The element keeps the CSSOM block it last
/// wrote; an author `setAttribute` re-parses, where a later declaration of
/// the authored text stays last, as Blink's parser keeps it.
#[test]
fn cssom_shorthand_longhand_set_over_pending_shorthand_keeps_its_slot() {
    let (mut doc, id) = element("");
    doc.set_style_property(id, "margin", "var(--x) 2px");
    doc.set_style_property(id, "margin-top", "1px");
    assert_eq!(doc.style_css_text(id), "margin-top: 1px; margin-right: ; margin-bottom: ; margin-left: ;");
    assert_eq!(doc.style_property_item(id, 0).as_deref(), Some("margin-top"));
    // The cascade still substitutes the shorthand for the other longhands.
    assert_eq!(value(&doc, id, "margin-top"), "1px");
    let stored = doc.get_attribute(id, "style").unwrap();
    doc.set_attribute(id, "style", &format!("{stored} "));
    assert_eq!(doc.style_css_text(id), "margin-right: ; margin-bottom: ; margin-left: ; margin-top: 1px;");
}

/// `flex` set through CSSOM is stored back as its canonical `flex: 1 1 0%`
/// text; that must lay out exactly like the authored `flex: 1`, including in
/// an indefinite-height column container.
#[test]
fn cssom_shorthand_flex_set_lays_out_like_authored_flex() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<div style='display:flex;flex-direction:column'>\
        <div id=a style='flex:1'><div style='height:30px'></div></div>\
        <div id=b><div style='height:30px'></div></div></div>", 400.0);
    let b = doc.get_element_by_id("b").unwrap();
    doc.set_style_property(b, "flex", "1");
    assert_eq!(doc.get_attribute(b, "style").as_deref(), Some("flex: 1 1 0%;"));
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let a = doc.get_element_by_id("a").unwrap();
    let height = |id| doc.find_webcore(id).unwrap().layout.border_rect.h;
    assert_eq!(height(b), height(a));
    assert_eq!(doc.computed_style_property_current(b, "flex-basis"), doc.computed_style_property_current(a, "flex-basis"));
}

/// Specified bare zeros: length-only longhands store the length `0px`
/// (Blink), properties that also take a number keep the number.
#[test]
fn cssom_shorthand_bare_zero_lengths_serialize_as_px() {
    for (specified, expected) in [
        ("margin-top: 0", "margin-top: 0px;"),
        ("margin: 0", "margin: 0px;"),
        ("padding: 0 1px", "padding: 0px 1px;"),
        ("width: 0", "width: 0px;"),
        ("line-height: 0", "line-height: 0;"),
        ("z-index: 0", "z-index: 0;"),
        ("opacity: 0", "opacity: 0;"),
        ("flex-grow: 0", "flex-grow: 0;"),
        ("--x: 0", "--x: 0;"),
    ] {
        let (mut doc, id) = element("");
        doc.set_style_css_text(id, specified);
        assert_eq!(doc.style_css_text(id), expected, "{specified}");
    }
    let (mut doc, id) = element("");
    doc.set_style_property(id, "top", "0");
    assert_eq!(value(&doc, id, "top"), "0px");
}
