//! Forms and UI (css-ui-4): accent-color and caret cases whose WPT reftests
//! need script (`focus()`, a style change after load), checked at the Rust
//! level.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn red_pixels(pixels: &Pixmap) -> usize {
    pixels.pixels().iter().filter(|p| p.red() > 200 && p.green() < 40 && p.blue() < 40).count()
}

/// WPT css-ui/accent-color-invalidation-currentcolor: an inherited
/// `accent-color: currentColor` follows a `color` set on the control after
/// the first paint.
#[test]
fn inherited_current_color_accent_follows_a_later_color_change() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white}input{position:absolute;left:10px;top:10px;\
         width:40px;height:40px;margin:0}</style>\
         <div style=\"accent-color: currentColor\"><input id=c type=checkbox checked></div>",
        80.0, 70.0);
    let mut pixels = Pixmap::new(80, 70).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert!(red_pixels(&pixels) < 5, "black accent before the change");
    let id = doc.get_element_by_id("c").unwrap();
    doc.set_style_property(id, "color", "red");
    renderer.layout_engine().layout(&mut doc, 80.0);
    let mut pixels = Pixmap::new(80, 70).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert!(red_pixels(&pixels) > 50, "red accent after `color: red`: {}", red_pixels(&pixels));
}

/// WPT css-shadow/slotted-placeholder: `::slotted(*)::placeholder` in the
/// shadow tree styles the placeholder of a slotted control, and leaves the
/// control's own text colour alone.
#[test]
fn slotted_placeholder_rule_styles_the_slotted_controls_placeholder() {
    let doc = super::harness::parse_and_layout(
        "<div id=host><template shadowrootmode=open><style>::slotted(*)::placeholder { color: green }\
         </style><slot></slot></template><input id=i placeholder=p><textarea id=t placeholder=p></textarea></div>",
        400.0);
    let green = crate::types::Color::rgb(0, 128, 0);
    // The shadow tree's slot holds the projected copies that paint.
    fn composed<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").map(|s| s.as_str()) == Some(id) { return Some(node); }
        node.shadow_root.iter().flat_map(|root| root.children.iter()).chain(node.children.iter())
            .find_map(|child| composed(child, id))
    }
    for id in ["i", "t"] {
        let node = composed(&doc.root, id).unwrap();
        let placeholder = node.style.placeholder_style.as_ref().expect("placeholder style");
        assert_eq!(placeholder.text.color, green, "#{id} placeholder");
        assert_ne!(node.style.text.color, green, "#{id} own text");
    }
}

fn red_bounds(pixels: &Pixmap) -> Option<(u32, u32, u32, u32)> {
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..pixels.height() {
        for x in 0..pixels.width() {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            if p.red() > 200 && p.green() < 40 && p.blue() < 40 {
                bounds = Some(bounds.map_or((x, x, y, y), |(l, r, t, b)| (l.min(x), r.max(x), t.min(y), b.max(y))));
            }
        }
    }
    bounds
}

/// WPT css-ui/caret-shape-block-fallback-001 (its script collapses the
/// caret before an `<svg>`): with no character to cover, a block caret is
/// 1ch wide, and its edges sit on device pixels.
#[test]
fn block_caret_before_a_replaced_box_falls_back_to_one_ch() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0;background:white}#ed{font:40px/46px monospace;color:black;\
         caret-color:red;caret-shape:block;caret-animation:manual}svg{vertical-align:top}</style>\
         <div id=ed contenteditable>X<svg width=100 height=40></svg></div>",
        300.0,
    );
    let ed = doc.get_element_by_id("ed").unwrap();
    doc.editor.has_focus = true;
    doc.editor.caret_box = Some(ed);
    doc.editor.caret_local = 1;
    doc.editor.caret_visible = true;
    let mut pixels = Pixmap::new(300, 80).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let (l, r, t, b) = red_bounds(&pixels).expect("block caret paints");
    assert!((20..=28).contains(&l), "starts after 'X': {l}");
    assert!((18..=28).contains(&(r - l + 1)), "1ch wide, not the svg's 100px: {:?}", (l, r));
    assert!(b - t > 30);
    // Snapped edges: no partly covered column on either side.
    for y in t..=b {
        for x in [l - 1, r + 1] {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            assert!(!(p.red() > 200 && p.green() > 60 && p.green() < 200), "half-covered column at {x},{y}");
        }
    }
}

/// WPT css-ui/caret-color-block-shape-text-color-004: `caret-color: auto
/// white` paints an opaque currentColor block (not the 50% `auto` block)
/// under a white character.
#[test]
fn auto_caret_with_a_second_colour_is_an_opaque_block() {
    let paint = |value: &str| {
        let doc = super::harness::parse_and_layout(
            &format!("<div id=d style='color:blue;caret-color:{value};caret-shape:block'>a</div>"), 400.0);
        crate::css::caret::caret_paint(&doc.get_node(doc.get_element_by_id("d").unwrap()).unwrap().style)
    };
    let two = paint("auto white");
    assert!(!two.auto_color);
    assert_eq!(two.color, crate::types::Color::rgb(0, 0, 255));
    assert_eq!(two.glyph_color, Some(crate::types::Color::WHITE));
    assert!(paint("auto").auto_color);
    assert!(paint("auto auto").auto_color);
}

/// Render `before`, apply `change` to `#target` (property, value), repaint,
/// and compare with a fresh render of `after`.
fn assert_repaint_matches_fresh(before: &str, change: (&str, &str), after: &str, size: (u32, u32)) {
    let (w, h) = size;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(before, w as f32, h as f32);
    let mut pixels = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let id = doc.get_element_by_id("target").unwrap();
    doc.set_style_property(id, change.0, change.1);
    renderer.layout_engine().layout(&mut doc, w as f32);
    renderer.render(&mut doc, &mut pixels, 1.0);
    let mut fresh_renderer = Renderer::new();
    let mut fresh = fresh_renderer.load_html_vp(after, w as f32, h as f32);
    let mut expected = Pixmap::new(w, h).unwrap();
    fresh_renderer.render(&mut fresh, &mut expected, 1.0);
    let differing = pixels.pixels().iter().zip(expected.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "repaint after {change:?} differs from a fresh render");
}

/// WPT css-scrollbars/scrollbar-color-dynamic-1/-2: a root `scrollbar-color`
/// (or the `color` its `currentColor` reads) changed after paint repaints the
/// inherited scroller colours.
#[test]
fn inherited_scrollbar_color_repaints_after_a_root_change() {
    let page = |root: &str| format!("<html id=target style='{root}'><style>body{{margin:0;background:white}}        .c{{scrollbar-gutter:stable;overflow:auto;width:150px;height:150px;background:deepskyblue}}        .k{{width:300px;height:300px;background:red}}</style><div class=c><div class=k></div></div></html>");
    assert_repaint_matches_fresh(&page("scrollbar-color:red yellow"), ("scrollbar-color", "blue green"),
        &page("scrollbar-color:blue green"), (200, 200));
    assert_repaint_matches_fresh(&page("scrollbar-color:currentcolor currentcolor;color:blue"), ("color", "green"),
        &page("scrollbar-color:currentcolor currentcolor;color:green"), (200, 200));
}

/// WPT css-ui/resize-change-margin: the resize grip follows its box when a
/// script moves the box after the first paint; the repaint must equal a
/// fresh render of the moved box.
#[test]
fn resize_grip_follows_a_margin_change_after_paint() {
    let page = |margin: &str| format!("<style>body{{margin:0;background:white}}</style><div id=target \
        style='width:100px;height:100px;resize:both;overflow:auto;border:1px solid blue{margin}'></div>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&page(""), 200.0, 200.0);
    let mut pixels = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let id = doc.get_element_by_id("target").unwrap();
    doc.set_style_property(id, "margin-top", "40px");
    renderer.layout_engine().layout(&mut doc, 200.0);
    renderer.render(&mut doc, &mut pixels, 1.0);

    let mut fresh_renderer = Renderer::new();
    let mut fresh = fresh_renderer.load_html_vp(&page(";margin-top:40px"), 200.0, 200.0);
    let mut expected = Pixmap::new(200, 200).unwrap();
    fresh_renderer.render(&mut fresh, &mut expected, 1.0);
    let differing = pixels.pixels().iter().zip(expected.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "repaint after the margin change differs from a fresh render");
}

fn element<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
    if node.attributes.get("id").map(|s| s.as_str()) == Some(id) { return Some(node); }
    node.children.iter().find_map(|child| element(child, id))
}

/// css-ui-4 §7.2 widget fallback (WPT css-ui `kind-of-widget-fallback-*`):
/// author CSS setting an appearance-disabling property, even to the UA's own
/// value, makes a meter, progress bar, button or text field primitive. UA
/// rules, `revert`, and properties outside the list do not. Checkboxes,
/// radios and range sliders never fall back. Computed `appearance` stays
/// `auto`.
#[test]
fn author_background_or_border_devolves_native_widgets() {
    let doc = super::harness::parse_and_layout(
        "<style>#rb{border-top-style:solid} #m2{border-start-end-radius:0}\
         #rv{background-color:red;border-color:red;all:revert} #imp{background:red!important}</style>\
         <input id=rv><input id=imp style=\"background:revert\">\
         <meter id=m value=0.5 style=\"background-color:rgba(0,0,0,0)\"></meter>\
         <meter id=m2 value=0.5></meter>\
         <progress id=p value=0.5 style=\"background-image:none\"></progress>\
         <progress id=pr value=0.5 style=\"background-color:revert\"></progress>\
         <progress id=pc value=0.5 style=\"color:red;background-repeat:no-repeat\"></progress>\
         <meter id=plain value=0.5></meter>\
         <button id=b style=\"border-block-start-width:2px\">b</button>\
         <input id=t style=\"background:white\">\
         <select id=l multiple style=\"border-color:gray\"><option>o</option></select>\
         <select id=d style=\"border-color:gray\"><option>o</option></select>\
         <input id=c type=checkbox style=\"background-color:red\">\
         <input id=rb type=radio><input id=r type=range style=\"border-left-width:3px\">",
        600.0);
    for (id, devolved) in [("m", true), ("m2", true), ("p", true), ("pr", false), ("pc", false),
        ("plain", false), ("b", true), ("t", true), ("l", true), ("d", false), ("c", false),
        ("rb", false), ("r", false), ("rv", false), ("imp", true)]
    {
        let style = &element(&doc.root, id).unwrap().style;
        assert_eq!(style.primitive_appearance(), devolved, "#{id}");
        assert_eq!(style.appearance, "auto", "#{id} computed appearance");
    }
}

/// A native push button's 3px rounded corners are theme paint
/// (`display_list_builder::theme_corner_radius`): its computed radius is
/// 0px, as Chrome reports, native or devolved; only an author radius
/// computes (WPT css-grid `subgrid/subgrid-button`).
#[test]
fn native_button_radius_drops_when_devolved() {
    let doc = super::harness::parse_and_layout(
        "<button id=n>n</button><input id=s type=submit>\
         <button id=d style=\"border:2px solid\">d</button>\
         <button id=a style=\"appearance:none\">a</button>\
         <button id=r style=\"border-radius:5px\">r</button>",
        600.0);
    for (id, radius) in [("n", 0.0), ("s", 0.0), ("d", 0.0), ("a", 0.0), ("r", 5.0)] {
        let style = &element(&doc.root, id).unwrap().style;
        let px = match &style.border.border_top_left_radius {
            crate::types::CssLength::Px(px) => *px,
            crate::types::CssLength::Zero => 0.0,
            other => panic!("#{id}: {other:?}"),
        };
        assert_eq!(px, radius, "#{id}");
    }
}

/// A devolved progress bar paints as `appearance: none` does, not natively.
#[test]
fn devolved_progress_paints_like_appearance_none() {
    let paint = |style: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}</style><progress value=0.5 style=\"{style}\"></progress>"),
            200.0, 40.0);
        let mut pixels = Pixmap::new(200, 40).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let devolved = paint("background-color:rgba(0,0,0,0)");
    assert!(paint("appearance:none").data() == devolved.data(), "devolved progress paints as appearance:none");
    assert!(paint("").data() != devolved.data(), "native progress differs");
}

/// css-ui-4 §3.4 `outline-color: auto` (the initial value): an `auto`-style
/// outline takes `accent-color` when that is set, otherwise currentcolor; any
/// other style uses currentcolor. `inherit` hands down the keyword, which
/// resolves against the child's own colour and accent (WPT css-ui
/// `outline-color-002`…`004`, `outline-019`).
#[test]
fn outline_color_auto_and_currentcolor_inherit_as_keywords() {
    let doc = super::harness::parse_and_layout(
        "<div id=a style=\"outline:auto;accent-color:purple;color:red\"></div>\
         <div id=b style=\"outline:green auto;accent-color:purple\"></div>\
         <div id=c style=\"outline:solid;accent-color:purple;color:red\"></div>\
         <div id=d style=\"outline-style:solid;color:blue\"></div>\
         <div style=\"outline:auto;accent-color:purple\"><div id=e style=\"outline:inherit;accent-color:green\"></div></div>\
         <div style=\"outline-style:solid;outline-color:auto;accent-color:red;color:purple\">\
           <div id=f style=\"outline-style:auto;outline-color:inherit;accent-color:green;color:red\"></div></div>\
         <div style=\"color:red;outline-color:currentcolor\">\
           <div id=g style=\"color:green;outline-color:inherit;outline-style:solid\"></div></div>\
         <div id=h style=\"outline:currentcolor auto;accent-color:purple;color:red\"></div>",
        400.0);
    let color = |id: &str| element(&doc.root, id).unwrap().style.border.outline_color;
    let rgb = crate::types::Color::rgb;
    assert_eq!(color("a"), rgb(128, 0, 128), "auto outline takes the accent");
    assert_eq!(color("b"), rgb(0, 128, 0), "explicit colour wins");
    assert_eq!(color("c"), rgb(255, 0, 0), "solid outline: auto is currentcolor");
    assert_eq!(color("d"), rgb(0, 0, 255), "initial outline colour is currentcolor");
    assert_eq!(color("e"), rgb(0, 128, 0), "inherited auto resolves with the child's accent");
    assert_eq!(color("f"), rgb(0, 128, 0), "inherited outline-color:auto");
    assert_eq!(color("g"), rgb(0, 128, 0), "inherited currentcolor resolves with the child's color");
    assert_eq!(color("h"), rgb(255, 0, 0), "explicit currentcolor ignores the accent");
}

/// CSS 2.1 §9.4.1: a table cell establishes a block formatting context, so
/// its first child's block-start margin does not collapse through the cell
/// (WPT css-ui `outline-011`/`-019` use a `display: table-cell` BFC; Chrome
/// 155 puts the child 50px below the cell top and the cell is 110px tall).
#[test]
fn table_cell_contains_first_child_top_margin() {
    let doc = super::harness::parse_and_layout(
        "<style>body{margin:0} .c{display:table-cell;width:100px;height:100px}\
         .c>div{width:10px;height:10px;margin:50px}</style>\
         <p style=\"margin:0;height:20px\"></p><div class=c id=cell><div id=kid></div></div>\
         <table cellspacing=0 style=\"border-collapse:collapse\"><tr><td id=td style=\"padding:0;height:100px\">\
         <div style=\"width:10px;height:10px;margin:50px\" id=tdkid></div></td></tr></table>",
        400.0);
    let rect = |id: &str| element(&doc.root, id).unwrap().layout.border_rect;
    assert_eq!(rect("kid").y - rect("cell").y, 50.0);
    assert_eq!(rect("cell").h, 110.0);
    assert_eq!(rect("tdkid").y - rect("td").y, 50.0);
    assert_eq!(rect("td").h, 110.0);
}

/// css-ui-4 §3.5 `outline-offset: inset`: the outline is drawn inside the
/// border edge, as an offset of minus the used outline width (WPT css-ui
/// `outline-offset-inset-001`…`005`). Computed value serializes `inset`.
#[test]
fn outline_offset_inset_paints_like_negative_width() {
    let paint = |css: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}} div{{margin:20px;width:80px;height:80px;\
             background:lightblue;border-radius:10px;{css}}}</style><div id=d></div>"), 140.0, 140.0);
        let mut pixels = Pixmap::new(140, 140).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        (pixels, doc)
    };
    for style in ["solid", "dashed", "double"] {
        let (inset, mut doc) = paint(&format!("outline:8px {style} blue;outline-offset:inset"));
        let (negative, _) = paint(&format!("outline:8px {style} blue;outline-offset:-8px"));
        assert!(inset.data() == negative.data(), "{style}");
        let id = doc.get_element_by_id("d").unwrap();
        assert_eq!(doc.computed_style_property(id, "outline-offset"), "inset");
    }
    // An auto ring sits wholly inside the border edge.
    let (auto, _) = paint("outline:auto blue;outline-offset:inset");
    let blue = |x: u32, y: u32| { let p = auto.pixel(x, y).unwrap(); p.blue() > 200 && p.red() < 100 };
    assert!(!(0..140).any(|x| blue(x, 19)), "nothing outside the top edge");
    assert!((20..100).any(|x| blue(x, 20) || blue(x, 21)), "ring inside the top edge");
}

/// `outline-offset` computes to an absolute length, so `inherit` takes the
/// parent's pixels, not its `em`s (WPT css-ui `outline-010`).
#[test]
fn inherited_em_outline_offset_uses_the_parents_font_size() {
    let doc = super::harness::parse_and_layout(
        "<div style=\"font-size:10px;outline-offset:1em\"><div id=k style=\"font-size:5px;outline-offset:inherit\"></div></div>",
        400.0);
    assert_eq!(element(&doc.root, "k").unwrap().style.border.outline_offset, crate::types::CssLength::Px(10.0));
}

/// Outlines paint after the box's own content and scrollbars (CSS 2.1
/// Appendix E step 10): a negative offset covers a child's background and the
/// scroller's bars (WPT css-ui `outline-negative-offset-composited-scroll`).
#[test]
fn outline_paints_over_own_content_and_scrollbars() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white} #c{width:100px;height:100px;overflow:scroll;\
         outline:solid 50px rgb(0,128,0);outline-offset:-50px}\
         #k{height:1000px;background:red}</style><div id=c><div id=k></div></div>",
        200.0, 200.0);
    let mut pixels = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let green = (0..100).flat_map(|y| (0..100).map(move |x| (x, y)))
        .filter(|&(x, y)| { let p = pixels.pixel(x, y).unwrap(); p.green() > 100 && p.red() < 40 }).count();
    assert_eq!(red_pixels(&pixels), 0, "child background and scrollbars covered");
    assert!(green > 9_900, "green square: {green}");
}

/// A zero-size left float sits to the right of an earlier left float whose
/// vertical extent includes its top (CSS 2.1 §9.5.1 rules 2–3), as in WPT
/// css-ui `outline-003`, where its outline must land beside the first float.
#[test]
fn zero_height_float_is_placed_beside_earlier_floats() {
    let doc = super::harness::parse_and_layout(
        "<style>body{margin:0} span{float:left}</style>\
         <div><span id=a style=\"width:30px;height:30px\"></span><span id=b style=\"width:0;height:0\"></span></div>",
        400.0);
    assert_eq!(element(&doc.root, "b").unwrap().layout.border_rect.x, 30.0);
}

/// An inline box's outline paints over its own text, not under it with the
/// prepainted inline backgrounds (WPT css-ui `outline-016`).
#[test]
fn inline_outline_paints_over_its_text() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0;background:white;font-size:20px} span{color:red;background:white;\
         outline:solid 30px rgb(0,128,0);outline-offset:-30px}</style><div style=\"padding:40px\"><span>xxx</span></div>",
        200.0, 120.0);
    let mut pixels = Pixmap::new(200, 120).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(red_pixels(&pixels), 0);
}

/// Chrome's focus ring (`outline-style: auto`) encloses descendants that
/// overflow the border box; a solid outline does not (WPT css-ui
/// `outline-with-padding-001`, `outline-028`).
#[test]
fn auto_outline_encloses_overflowing_descendants() {
    let ring_right = |style: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0;background:white}}</style><div style=\"margin:20px;width:50px;height:30px;\
             outline:{style} red\"><div style=\"width:150px;height:10px\"></div></div>"), 300.0, 80.0);
        let mut pixels = Pixmap::new(300, 80).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        red_bounds(&pixels).map(|(_, right, _, _)| right)
    };
    assert!(ring_right("auto").unwrap() >= 170, "auto ring reaches the child's right edge");
    assert!(ring_right("2px solid").unwrap() < 80, "solid outline follows the border box");
}

/// css-ui-4 §2: the grip sits in the corner beside the block-axis
/// scrollbar. Chrome 155 (`$S/tfa/rz.html` screenshot) puts it bottom-left
/// only for a horizontal `rtl` box; every vertical writing mode, `rtl` or
/// not, keeps it bottom-right. The drag grabs it from that corner.
#[test]
fn resize_grip_corner_follows_the_scrollbar_side() {
    let html = "<style>body{margin:0} div{width:100px;height:100px;overflow:hidden;resize:both;float:left;margin:10px}</style>\
        <div id=ltr></div><div id=rtl style='direction:rtl'></div>\
        <div id=vrl style='writing-mode:vertical-rl'></div><div id=vrlrtl style='writing-mode:vertical-rl;direction:rtl'></div>\
        <div id=vlr style='writing-mode:vertical-lr;direction:rtl'></div>";
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 800.0, 200.0);
    for (name, left) in [("ltr", false), ("rtl", true), ("vrl", false), ("vrlrtl", false), ("vlr", false)] {
        let id = doc.get_element_by_id(name).unwrap();
        let rect = doc.get_node(id).unwrap().layout.border_rect;
        let (x, y) = (if left { rect.x + 3.0 } else { rect.right() - 3.0 }, rect.bottom() - 3.0);
        let drag = doc.resize_grip_for_target(id, x, y).unwrap_or_else(|| panic!("{name}: grip at ({x}, {y})"));
        assert_eq!(drag.from_left, left, "{name}");
        let (other_x, _) = (if left { rect.right() - 3.0 } else { rect.x + 3.0 }, 0);
        assert!(doc.resize_grip_for_target(id, other_x, y).is_none(), "{name}: no grip in the other corner");
    }
}
