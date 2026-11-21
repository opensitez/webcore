//! rhythm r1 (2026-11-20): css-rhythm-1 §2 block step sizing
//! (`block-step-size`, `-insert`, `-align`, `-round`, the `block-step`
//! shorthand). WPT css/css-rhythm and css-viewport `zoom/block-step-size`.
use crate::tests::harness::parse_and_layout;

fn id(doc: &crate::Document, name: &str) -> u32 { doc.get_element_by_id(name).unwrap() }

fn border_box(doc: &crate::Document, name: &str) -> crate::types::Rect {
    doc.get_box_by_id(id(doc, name)).unwrap().layout.border_rect
}

fn margin_box(doc: &crate::Document, name: &str) -> crate::types::Rect {
    doc.get_box_by_id(id(doc, name)).unwrap().layout.margin_rect
}

/// WPT `parsing/block-step-size-{valid,invalid}` and the shorthand's
/// `parsing/block-step-{valid,invalid}`: declared values and their
/// serialization.
#[test]
fn block_step_parsing_and_specified_serialization() {
    use crate::css::parser::supports_declaration_matches as ok;
    for valid in ["1px", "2em", "0", "none", "calc(2em + 3ex)", "1.2em"] {
        assert!(ok("block-step-size", valid), "{valid}");
    }
    for invalid in ["auto", "-1px", "min-content", "10%", "20"] {
        assert!(!ok("block-step-size", invalid), "{invalid}");
    }
    for (property, valid, invalid) in [
        ("block-step-insert", &["margin-box", "padding-box", "content-box"][..],
            &["auto", "none", "border-box", "margin", "margin padding"][..]),
        ("block-step-align", &["auto", "center", "start", "end"], &["auto auto", "start end", "none", "10%"]),
        ("block-step-round", &["up", "down", "nearest"], &["up down", "none", "-1px"]),
    ] {
        for value in valid { assert!(ok(property, value), "{property}: {value}"); }
        for value in invalid { assert!(!ok(property, value), "{property}: {value}"); }
    }
    for invalid in ["auto auto", "start end", "center start", "none none", "300px none", "300px start none",
        "300px start border-box padding-box"] {
        assert!(!ok("block-step", invalid), "{invalid}");
    }
    let mut doc = parse_and_layout("<div id=t></div>", 800.0);
    let element = id(&doc, "t");
    for (value, expected) in [("none", "none"), ("auto", "none"), ("none auto up margin-box", "none"),
        ("padding-box", "padding-box"), ("none padding-box up", "padding-box"),
        ("content-box 100px up", "100px content-box"), ("100px center down padding-box", "100px padding-box center down"),
        ("end nearest 100px", "100px end nearest"), ("center content-box 100px", "100px content-box center")] {
        doc.set_style_property(element, "block-step", value);
        assert_eq!(doc.get_style_property(element, "block-step").as_deref(), Some(expected), "{value}");
    }
    for (value, expected) in [("1px", "1px"), ("0", "0px"), ("none", "none"), ("calc(2em + 3ex)", "calc(2em + 3ex)")] {
        doc.set_style_property(element, "block-step-size", value);
        assert_eq!(doc.get_style_property(element, "block-step-size").as_deref(), Some(expected), "{value}");
    }
}

/// WPT `parsing/block-step-size-computed`, `block-step-computed` and the
/// keyword longhands' `-computed` tests: absolute lengths, a negative
/// `calc()` clamped to 0, not inherited.
#[test]
fn block_step_computed_values() {
    let doc = parse_and_layout("<div style='font-size:40px; block-step-size: 7px'>\
        <div id=a style='block-step-size: 2em'></div>\
        <div id=b style='block-step-size: calc(10px + 0.5em)'></div>\
        <div id=c style='block-step-size: calc(10px - 0.5em)'></div>\
        <div id=d style='block-step: center content-box 100px'></div>\
        <div id=e style='block-step-insert: padding-box; block-step-align: end; block-step-round: nearest'></div>\
        <div id=f></div></div>", 800.0);
    let mut doc = doc;
    let mut get = |name: &str, property: &str| {
        let element = id(&doc, name);
        doc.computed_style_property(element, property)
    };
    assert_eq!(get("a", "block-step-size"), "80px");
    assert_eq!(get("b", "block-step-size"), "30px");
    assert_eq!(get("c", "block-step-size"), "0px");
    assert_eq!(get("d", "block-step"), "100px content-box center");
    assert_eq!(get("d", "block-step-insert"), "content-box");
    assert_eq!(get("e", "block-step-insert"), "padding-box");
    assert_eq!(get("e", "block-step-align"), "end");
    assert_eq!(get("e", "block-step-round"), "nearest");
    assert_eq!(get("e", "block-step"), "padding-box end nearest");
    // Not inherited.
    assert_eq!(get("f", "block-step-size"), "none");
    assert_eq!(get("f", "block-step"), "none");
}

/// WPT `definite-height-rounds-up-to-next-multiple-of-step-unit`,
/// `definite-height-rounds-up-to-step-unit`, `definite-height-same-as-step-
/// unit`, `zero-outer-size-rounded-up-to-block-step-size` and
/// `content-based-height-rounds-up-to-step-unit`: the outer height of a
/// block-level box rounds up to a multiple of the step, the extra space
/// split between its margins (`margin-box`, `auto` = center).
#[test]
fn block_step_rounds_outer_height_up_into_margins() {
    for (child, text, step, expected) in [("height:51px", "", 50.0, 100.0), ("height:33px", "", 100.0, 100.0),
        ("height:100px", "", 100.0, 100.0), ("", "", 100.0, 100.0), ("width:min-content", "x x x", 100.0, 100.0),
        ("height:10px;margin:5px 0 7px", "", 25.0, 25.0)] {
        let doc = parse_and_layout(&format!("<body style='margin:0'><div id=c style='display:flow-root;width:100px'>\
            <div id=t style='block-step-size:{step}px;{child}'>{text}</div></div>"), 800.0);
        assert_eq!(border_box(&doc, "c").h, expected, "{child}");
        let t = margin_box(&doc, "t");
        assert_eq!((t.y, t.h), (0.0, expected), "{child}");
    }
    // The 51px box sits centred in its 100px outer size.
    let mut doc = parse_and_layout("<body style='margin:0'><div style='display:flow-root'>\
        <div id=t style='block-step-size:50px;height:51px'></div><div id=n style='height:5px'></div></div>", 800.0);
    assert_eq!(border_box(&doc, "t").y, 24.5);
    assert_eq!(border_box(&doc, "n").y, 100.0);
    let element = id(&doc, "t");
    assert_eq!(doc.computed_style_property(element, "margin-top"), "24.5px");
    assert_eq!(doc.computed_style_property(element, "margin-bottom"), "24.5px");
    assert_eq!(doc.computed_style_property(element, "height"), "51px");
}

/// WPT `block-step-size-establishes-{block,independent}-formatting-context`
/// (and `-list-item`): a non-`none` step makes the box a formatting context
/// that stands beside a float instead of overlapping it.
#[test]
fn block_step_establishes_independent_formatting_context() {
    for display in ["block", "list-item"] {
        let doc = parse_and_layout(&format!("<body style='margin:0'><div style='float:left;width:50px;height:100px'></div>\
            <div id=t style='display:{display};list-style:none;width:50px;height:100px;block-step-size:1px'></div>"), 800.0);
        assert_eq!(border_box(&doc, "t").x, 50.0, "{display}");
        let doc = parse_and_layout(&format!("<body style='margin:0'><div style='float:left;width:50px;height:100px'></div>\
            <div id=t style='display:{display};width:50px;height:100px;block-step-size:none'></div>"), 800.0);
        assert_eq!(border_box(&doc, "t").x, 0.0, "{display} none");
    }
}

/// WPT `computedstyle/block-level-replaced-elements-affected-by-block-step-
/// size` and `inline-level-replaced-elements-not-affected-by-block-step-size`.
#[test]
fn block_step_applies_to_block_level_replaced_elements_only() {
    let mut doc = parse_and_layout("<body style='margin:0'>\
        <div id=c1 style='display:inline flow-root;width:100px'>\
        <canvas id=b width=20 height=20 style='display:block;block-step-size:100px'></canvas></div>\
        <div id=c2 style='display:inline flow-root;width:100px;font-size:0'>\
        <canvas id=i width=20 height=20 style='block-step-size:100px'></canvas></div>", 800.0);
    assert_eq!(border_box(&doc, "c1").h, 100.0);
    assert_eq!(border_box(&doc, "c2").h, 20.0);
    let (block, inline) = (id(&doc, "b"), id(&doc, "i"));
    assert_eq!(doc.computed_style_property(block, "margin-top"), "40px");
    assert_eq!(doc.computed_style_property(block, "margin-bottom"), "40px");
    assert_eq!(doc.computed_style_property(inline, "margin-top"), "0px");
}

/// WPT `css-viewport/zoom/block-step-size`: the step is a zoomed length
/// (`inherit` takes the parent's, rescaled), and the inline-block `.outer`
/// with its own step is not rounded (block-level boxes only).
#[test]
fn block_step_is_zoomed_and_skips_inline_blocks() {
    for (zoom, expected) in [(1.0, 100.0), (2.0, 200.0)] {
        for size in ["50px", "inherit"] {
            let doc = parse_and_layout(&format!("<body style='margin:0'>\
                <div id=o style='display:inline-block;width:100px;border:1px solid;block-step-size:50px'>\
                <div id=t style='block-step-size:{size};zoom:{zoom};height:51px'></div></div>"), 800.0);
            assert_eq!(margin_box(&doc, "t").h, expected, "{size} zoom {zoom}");
            assert_eq!(border_box(&doc, "o").h, expected + 2.0, "{size} zoom {zoom}");
        }
    }
}

/// §2.2-2.4: `padding-box` and `content-box` put the space inside the
/// border; `start`/`end` put it after/before; `down`/`nearest` round.
#[test]
fn block_step_insert_align_and_round() {
    let layout = |style: &str| parse_and_layout(&format!("<body style='margin:0'><div id=c style='display:flow-root'>\
        <div id=t style='height:30px;{style}'><div id=k style='height:1px'></div></div></div>"), 800.0);
    let doc = layout("block-step: 50px start");
    assert_eq!((border_box(&doc, "t").y, margin_box(&doc, "t").h), (0.0, 50.0));
    let doc = layout("block-step: 50px end");
    assert_eq!(border_box(&doc, "t").y, 20.0);
    let doc = layout("block-step: 50px padding-box");
    assert_eq!((border_box(&doc, "t").y, border_box(&doc, "t").h, border_box(&doc, "k").y), (0.0, 50.0, 10.0));
    let doc = layout("block-step: 50px content-box");
    let content = doc.get_box_by_id(id(&doc, "t")).unwrap().layout.content_rect;
    assert_eq!((content.h, border_box(&doc, "k").y), (50.0, 0.0));
    // Rounding down inserts negative margin: the outer size, not the
    // border box, shrinks to 20px.
    let doc = layout("block-step: 20px down");
    assert_eq!((border_box(&doc, "c").h, border_box(&doc, "t").h), (20.0, 30.0));
    let doc = layout("block-step: 20px nearest");
    assert_eq!(margin_box(&doc, "t").h, 40.0);
    let doc = layout("block-step: 40px nearest");
    assert_eq!(margin_box(&doc, "t").h, 40.0);
}

/// Flex items are flex-level, not block-level: their own step does not
/// apply, while a block-level box inside one is rounded and the item's
/// content-based height includes that (the measurement lays it out too).
#[test]
fn block_step_skips_flex_items_but_counts_inside_them() {
    let doc = parse_and_layout("<body style='margin:0'><div style='display:flex;align-items:flex-start'>\
        <div id=item style='height:30px;block-step-size:50px'></div>\
        <div id=host><div id=inner style='height:30px;block-step-size:50px'></div></div></div>", 800.0);
    assert_eq!(margin_box(&doc, "item").h, 30.0);
    assert_eq!(border_box(&doc, "inner").y, 10.0);
    assert_eq!(border_box(&doc, "host").h, 50.0);
    let doc = parse_and_layout("<body style='margin:0'><div style='display:grid;align-items:start'>\
        <div id=item style='height:30px;block-step-size:50px'></div></div>", 800.0);
    assert_eq!(margin_box(&doc, "item").h, 30.0);
}

/// The block-pass flag must not grow `Constraints`: 84 bytes of fields
/// (8-aligned by `PendingMargin`'s usize) plus the bools came to 87 → 88
/// with three bools, and the fourth fills that padding byte.
#[test]
fn block_flow_flag_does_not_grow_constraints() {
    assert_eq!(std::mem::size_of::<crate::layout::Constraints>(), 88);
}
