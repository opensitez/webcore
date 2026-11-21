//! Generated content, list markers and text-decoration conformance:
//! css-lists-3 `counter()` grammar and css-text-decor-4 diagnostic
//! (`spelling-error` / `grammar-error`) decoration lines. Expectations are
//! Chrome 156 readbacks and screenshots unless noted against the spec.

use super::harness::parse_and_layout;
use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render_html(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

/// css-lists-3: the optional `<counter-style>` of `counter()`/`counters()` is
/// a `<counter-style-name>` (a `<custom-ident>` other than `none`) or
/// `symbols()`; a string, `none` or a CSS-wide keyword makes the declaration
/// invalid (WPT `content-invalid`; Chrome 155 still accepts `none`).
#[test]
fn counter_function_style_argument_grammar() {
    use crate::css::parser::supports_condition_matches;
    for (condition, expected) in [
        ("(content: counter(x, disc))", true), ("(content: counter(x, none))", false),
        ("(content: counter(x, Custom-Name))", true), ("(content: counters(x, \".\", upper-roman))", true),
        ("(content: counter(x, symbols(cyclic \"*\")))", true), ("(content: counter(x, \"*\"))", false),
        ("(content: counter(x, inherit))", false), ("(content: counter(x, default))", false),
        ("(content: counters(x, \".\", \"*\"))", false), ("(content: counters(x))", false),
        ("(content: counter(x, decimal, extra))", false),
    ] {
        assert_eq!(supports_condition_matches(condition), expected, "{condition}");
    }
    let mut doc = parse_and_layout("<style>#a::before{content:\"ok\"} #a::before{content:counter(x, \"*\")}</style>\
        <div id=a></div>", 400.0);
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.computed_style_pseudo_property(a, "::before", "content"), "\"ok\"",
        "an invalid counter() declaration leaves the earlier content");
}

/// css-text-decor-4 §2.1: `spelling-error` and `grammar-error` are
/// `text-decoration-line` values that stand alone.
#[test]
fn diagnostic_decoration_lines_parse_and_serialize() {
    use crate::css::parser::supports_condition_matches;
    for (condition, expected) in [
        ("(text-decoration-line: spelling-error)", true), ("(text-decoration-line: grammar-error)", true),
        ("(text-decoration-line: underline spelling-error)", false),
        ("(text-decoration-line: spelling-error grammar-error)", false),
        ("(text-decoration-line: none spelling-error)", false),
        ("(text-decoration: spelling-error blue wavy 5px)", true),
        ("(text-decoration: spelling-error underline)", false),
    ] {
        assert_eq!(supports_condition_matches(condition), expected, "{condition}");
    }
    let mut doc = parse_and_layout("<style>#a{text-decoration-line:spelling-error} #b{text-decoration:grammar-error}\
        #c{text-decoration:spelling-error blue wavy 5px} #d{text-decoration:underline;text-decoration-line:underline grammar-error}\
        </style><p id=a>a</p><p id=b>b</p><p id=c>c</p><p id=d>d</p>", 400.0);
    for (id, line, shorthand) in [("a", "spelling-error", "spelling-error"), ("b", "grammar-error", "grammar-error"),
        ("c", "spelling-error", "spelling-error 5px wavy rgb(0, 0, 255)"), ("d", "underline", "underline")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "text-decoration-line"), line, "#{id}");
        assert_eq!(doc.computed_style_property(node, "text-decoration"), shorthand, "#{id}");
    }
}

/// Chrome 156 (macOS) paints `spelling-error` as 2×2px dots every 4px from
/// the line start, one pixel below the baseline, in rgba(255, 59, 48, 0.75)
/// whatever the decoration colour; `grammar-error` likewise in green. The
/// dots propagate to descendant inline text and ignore skip-ink. Like
/// Chrome, they lie beneath the glyphs (so the text here is transparent).
#[test]
fn diagnostic_decoration_lines_paint_platform_dots() {
    let pm = render_html("<style>*{margin:0;padding:0} body{background:white;font:20px/40px Arial}\
        p{padding-left:10px;color:transparent} #a{text-decoration:spelling-error blue 6px solid}\
        #b{text-decoration-line:grammar-error}</style><p id=a><span>gypgyp gyp</span></p><p id=b>gypgyp</p>", 200, 80);
    let row = |y0: u32, pred: &dyn Fn((u8, u8, u8)) -> bool| -> Option<(u32, Vec<u32>)> {
        (y0..y0 + 40).find_map(|y| {
            let xs: Vec<u32> = (0..200).filter(|&x| pred(rgb(&pm, x, y))).collect();
            (xs.len() > 4).then_some((y, xs))
        })
    };
    let spelling = |(r, g, b): (u8, u8, u8)| r > 240 && (90..130).contains(&g) && (80..120).contains(&b);
    let grammar = |(r, g, b): (u8, u8, u8)| (60..110).contains(&r) && g > 170 && (80..125).contains(&b);
    let blue = |(r, g, b): (u8, u8, u8)| b > 200 && r < 100 && g < 100;
    for (y0, pred, name) in [(0, &spelling as &dyn Fn(_) -> bool, "spelling"), (40, &grammar, "grammar")] {
        let (y, xs) = row(y0, pred).unwrap_or_else(|| panic!("{name}: no dots"));
        assert_eq!(&xs[..4], &[10, 11, 14, 15], "{name}: 2px dots every 4px from the line start");
        assert!((y as i32 - y0 as i32 - 28).abs() <= 1, "{name}: dots at y {y}, one pixel under the baseline");
        assert!(pred(rgb(&pm, 10, y + 1)) && !pred(rgb(&pm, 10, y + 2)), "{name}: 2px tall");
    }
    assert!(row(0, &blue).is_none(), "the decoration colour, style and thickness are ignored");
}

/// css-lists-3 `list-style-image: <image>`: `image-set()` selects its 1x URL
/// candidate in the longhand and the shorthand (Chrome 156 accepts both).
#[test]
fn list_style_image_accepts_image_set() {
    use crate::css::parser::supports_condition_matches;
    for (condition, expected) in [
        ("(list-style-image: image-set(\"a.png\" 1x))", true),
        ("(list-style-image: image-set(url(a.png) 1x, \"b.png\" 2x))", true),
        ("(list-style: inside image-set(\"a.png\" 1x) square)", true),
        ("(list-style: image-set(\"a.png\" 1x) url(b.png))", false),
        ("(list-style-image: image-set())", false),
    ] {
        assert_eq!(supports_condition_matches(condition), expected, "{condition}");
    }
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "list-style-image", "image-set(\"lo.png\" 1x, \"hi.png\" 2x)");
    // The computed value keeps the `image-set()` text (Chrome 156 does too);
    // the marker resolves the 1x choice and its resolution.
    assert_eq!(style.text.list_style_image, "image-set(\"lo.png\" 1x, \"hi.png\" 2x)");
    assert_eq!(crate::css::value_parse::list_style_image_source(&style.text.list_style_image),
        (std::borrow::Cow::Borrowed("lo.png"), 1.0));
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "list-style", "inside image-set(\"one.png\" 1x)");
    assert_eq!(style.text.list_style_image, "image-set(\"one.png\" 1x)");
    crate::css::apply_property(&mut style, "list-style-image", "image-set(url(half.png) 0.5x)");
    assert_eq!(crate::css::value_parse::list_style_image_source(&style.text.list_style_image),
        (std::borrow::Cow::Borrowed("half.png"), 0.5));
    assert_eq!(crate::css::value_parse::list_style_image_source("plain.png"),
        (std::borrow::Cow::Borrowed("plain.png"), 1.0));
}

/// css-lists-3 §3: a `::before`/`::after` with `display: list-item` and an
/// inside marker lays its marker out inline ahead of its content, exactly as
/// an `li` does (Chrome 156; WPT `css-lists/nested-marker-styling.html`
/// renders `div::before` list items this way). The marker used to paint at
/// the box origin over the generated text.
#[test]
fn list_item_pseudo_elements_lay_out_inside_markers_inline() {
    let ink = |body: &str| -> Vec<(u32, u32)> {
        let pm = render_html(&format!("<style>*{{margin:0;padding:0}} body{{background:white;font:20px/30px Arial}}\
            ul{{list-style-position:inside}} .p::before{{content:\"before\";display:list-item;list-style-position:inside}}\
            .p::after{{content:\"after\";display:list-item;list-style:inside square}}</style>{body}"), 300, 60);
        (0..60).flat_map(|y| (0..300).map(move |x| (x, y))).filter(|&(x, y)| rgb(&pm, x, y).0 < 128).collect()
    };
    let pseudo = ink("<div class=p></div>");
    let element = ink("<ul><li>before</li><li style=list-style-type:square>after</li></ul>");
    assert!(!pseudo.is_empty());
    assert_eq!(pseudo, element, "pseudo list items must render like li elements");
}

/// css-lists-3 §4.4: list-item pseudo-elements increment `list-item` and
/// number their markers. Chrome 156: two `div::before` list items each read
/// `1.`; in `<ol><li>a</li><div>b</div></ol>` with `div::before`/`::after`
/// list items the markers read 1, 2, 3.
#[test]
fn list_item_pseudo_elements_number_their_markers() {
    let ink = |body: &str| -> Vec<(u32, u32)> {
        let pm = render_html(&format!("<style>*{{margin:0;padding:0}} body{{background:white;font:20px/30px Arial}}\
            ol{{list-style-position:inside}} .p::before{{content:\"x\";display:list-item;list-style:inside decimal}}\
            .p::after{{content:\"y\";display:list-item;list-style:inside decimal}}</style>{body}"), 300, 120);
        (0..120).flat_map(|y| (0..300).map(move |x| (x, y))).filter(|&(x, y)| rgb(&pm, x, y).0 < 128).collect()
    };
    assert_eq!(ink("<ol><li>a</li><div class=p>b</div></ol>"),
        ink("<ol><li>a</li><li>x</li><div>b</div><li>y</li></ol>"));
}

/// css-writing-modes-4 §2.4.2: a `::before` with `unicode-bidi: isolate`
/// brackets its text like an isolating `<span>` (WPT
/// css-lists/list-style-type-string-006 reference; Chrome 156 renders both
/// lines alike). Owner-level generated text used to reorder with the
/// owner's text, putting the trailing `b` left of `item 3`.
#[test]
fn isolating_before_pseudo_reorders_like_an_isolating_span() {
    let page = |line: &str| format!("<!doctype html><style>body{{margin:0;font:20px Arial}}\
        div{{direction:rtl;width:300px}}span,.p::before{{unicode-bidi:isolate}}\
        .p::before{{content:\"\\627 \\644 \\62 \"}}</style>{line}");
    let span = render_html(&page("<div>&#x627;&#x644;b</span>item 3</div>").replace("<div>&#x627;", "<div><span>&#x627;"), 300, 30);
    let before = render_html(&page("<div class=p>item 3</div>"), 300, 30);
    assert!(span.data().iter().any(|&b| b != 0 && b != 255), "the span line paints text");
    assert_eq!(span.data(), before.data(), "an isolating ::before matches an isolating span");
}

/// css-lists-3 §3.1: `list-style-image` takes any `<image>`, gradients
/// included. A gradient has no natural size, so as a counter-symbol image it
/// is 1em × 1em (WPT css-lists/list-style-image-gradients, whose reference
/// is a sizeless SVG marker), followed by the 7px image-marker gap. Chrome
/// 156 paints an ascent/2 square instead.
#[test]
fn gradient_list_style_images_paint_one_em_square_markers() {
    let mut doc = crate::parse_html("<style>body{margin:0;font:20px/30px Arial}ul{margin:0;padding:0 0 0 40px}\
        li{list-style-image:linear-gradient(rgb(0,0,255),rgb(0,0,255))}.in{list-style-position:inside}</style>\
        <ul><li id=out>text</li><li id=in class=in>text</li></ul>");
    let id = doc.get_element_by_id("out").unwrap();
    assert_eq!(doc.computed_style_property(id, "list-style-image"), "linear-gradient(rgb(0,0,255),rgb(0,0,255))");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 300.0);
    for (name, inside) in [("out", false), ("in", true)] {
        let li = doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap();
        let marker = li.children.iter().find(|child| child.tag == "::marker").expect(name);
        let image = &marker.children[0];
        assert!(image.has_css_replacement_image(), "{name}: the gradient replaces its child");
        let rect = image.layout.border_rect;
        assert_eq!((rect.w, rect.h), (20.0, 20.0), "{name}");
        let text = li.children.iter().find(|child| child.tag != "::marker");
        if inside { assert!(text.is_none_or(|text| text.layout.border_rect.x >= rect.right() + 7.0 - 0.5), "{name}"); }
        else { assert!((rect.right() + 7.0 - li.layout.border_rect.x).abs() < 0.5, "{name}: {rect:?} {:?}", li.layout.border_rect); }
    }
    let pixels = render_html("<style>body{margin:0;font:20px/30px Arial}ul{margin:0;padding:0 0 0 40px}\
        li{list-style-image:linear-gradient(rgb(0,0,255),rgb(0,0,255));color:white}</style><ul><li>text</li></ul>", 200, 40);
    let blue = (0..40).flat_map(|y| (0..40).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(&pixels, x, y) == (0, 0, 255)).count();
    assert_eq!(blue, 400, "one 20×20 blue marker");
}

/// css-lists-3 §3.1 with css-writing-modes-4: an inside marker is an inline
/// box ahead of the item's text, so in `vertical-rl` it stands above the
/// text in the item's first column (Chrome 156 at 20px Arial: "1. " is
/// 22.25px tall, the square marker plus space 27px). The item used to lay
/// out horizontally, marker and text side by side.
#[test]
fn inside_markers_flow_in_vertical_list_items() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;font:20px/30px Arial}\
        ol,ul{writing-mode:vertical-rl;list-style-position:inside;margin:0;padding:0;height:300px}\
        ul{list-style-type:square}</style>\
        <ol><li id=a><span id=ta>abc</span></li><li id=b><span id=tb>def</span></li></ol>\
        <ul><li id=c><span id=tc>ghi</span></li></ul>", 400.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    for (li, text) in [("a", "ta"), ("b", "tb"), ("c", "tc")] {
        let (li, text) = (rect(li), rect(text));
        assert!(text.x >= li.x - 0.5 && text.x + text.w <= li.x + li.w + 0.5, "{text:?} in column {li:?}");
        assert!(text.h > text.w, "vertical text runs down: {text:?}");
        assert!(text.y - li.y > 10.0 && text.y - li.y < 40.0, "the marker stands above the text: {text:?} {li:?}");
    }
    assert!(rect("a").x > rect("b").x, "vertical-rl items stack right to left");
}

/// css-lists-3 §3.1 in vertical list items: the outside marker stands on
/// the inline-start side of the item (above it in vertical-rl, below it in
/// an rtl item) on the first line's column, turned with the lines, and the
/// item keeps the vertical flow instead of falling back to horizontal
/// layout. The marker paints in the line frame (`build_list_marker`): local
/// x runs down the column, local y leftwards from the column's right edge.
#[test]
fn outside_markers_stand_before_the_first_line_of_vertical_list_items() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;font:20px/30px Arial}\
        ol{writing-mode:vertical-rl;margin:0;padding:60px;height:200px}</style>\
        <ol><li id=a><span id=ta>abc</span> def ghi jkl mno pqr stu</li><li id=b dir=rtl><span id=tb>abc</span></li>\
        <li id=c><p id=tc style='margin:0'>abc</p></li></ol>", 400.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, ta, b, tb, c, tc) = (rect("a"), rect("ta"), rect("b"), rect("tb"), rect("c"), rect("tc"));
    assert!(ta.h > ta.w, "the item keeps vertical text: {ta:?}");
    assert!(a.w > 50.0, "the item wraps into several columns: {a:?}");
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 400.0);
    let markers: Vec<(crate::types::TextAlign, f32, f32)> = list.commands.windows(2).filter_map(|pair| match pair {
        [PaintCmd::PushTransform { transform, .. }, PaintCmd::ListMarker { text_align, x, y, .. }]
            if transform[..4] == [0.0, 1.0, -1.0, 0.0] => Some((*text_align, *x, *y)),
        _ => None,
    }).collect();
    assert_eq!(markers.len(), 3, "{markers:?}");
    use crate::types::TextAlign;
    // Ends a space (the suffix) before the item's top edge, on its first
    // (rightmost) column.
    let gap = |edge: f32, end: f32| (0.0..8.0).contains(&(edge - end));
    assert_eq!(markers[0].0, TextAlign::Right);
    assert!(gap(a.y, markers[0].1) && (markers[0].2 + ta.right()).abs() < 5.0, "{markers:?} {a:?} {ta:?}");
    // rtl: starts at the item's bottom edge.
    assert_eq!(markers[1].0, TextAlign::Left);
    assert!(gap(markers[1].1, b.bottom()) && (markers[1].2 + tb.right()).abs() < 5.0, "{markers:?} {b:?}");
    // The first line is in a block child.
    assert!(gap(c.y, markers[2].1) && (markers[2].2 + tc.right()).abs() < 5.0, "{markers:?} {c:?} {tc:?}");
}

/// Under `line-height: normal` an inside marker string's fallback faces
/// raise its line as a text child's do (WPT
/// css-lists/list-marker-rtl-string-width: an Arabic marker's line matches
/// the reference's isolated span, 21px rather than the primary font's 18px).
#[test]
fn inside_marker_strings_grow_their_line_for_fallback_faces() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}ol{list-style:inside \"\\627 \\644 \";margin:0;padding:0}\
        span{unicode-bidi:isolate;white-space:pre}</style>\
        <ol><li id=li>a</li></ol><div id=div><span>&#x627;&#x644;</span>a</div>", 400.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!(rect("li").h, rect("div").h);
}

/// The decoration of the painted text command whose text is `text`.
/// css-text-decor-3 §2.1 (WPT `text-decoration-subelements-002`): the space
/// after an inline that ends inside a decorating box is underlined too, so a
/// decorated run keeps it as drawn text; an undecorated one still trims it.
#[test]
fn a_decorated_run_draws_its_leading_separator() {
    let html = |deco: &str| format!("<style>body{{font:20px/30px sans-serif}}</style>\
        <div style='text-decoration:{deco}'>Is <i>a<sup>n</sup> + b</i></div>");
    assert!(painted_text_decoration(&html("underline"), " + b").underline);
    assert!(!painted_text_decoration(&html("none"), "+ b").has_lines());
}

fn painted_text_decoration(html: &str, text: &str) -> crate::renderer::display_list::TextDecoration {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(html, 400.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root,
        400.0, 200.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _));
    list.commands.into_iter().find_map(|command| match command {
        PaintCmd::Text { text: painted, decoration, .. } if painted == text => Some(decoration),
        _ => None,
    }).unwrap_or_else(|| panic!("no text command for {text:?}"))
}

/// css-text-decor-3 §2.1: text inside several decorating boxes is decorated
/// by each of them, every box's lines in its own colour, style and thickness
/// (WPT `text-decoration-style-multiple`). Before, an inner decorating inline
/// replaced its ancestors' lines, and a decorated block's lines took the
/// colour of the nearest box.
#[test]
fn nested_decorating_boxes_each_paint_their_own_lines() {
    use crate::types::Color;
    let html = "<style>body{font:20px/30px sans-serif}</style><div>\
        <span style='text-decoration:underline solid rgb(255,0,0) 1px'>a\
        <span style='text-decoration:overline dashed rgb(0,0,255) 2px'>b\
        <span style='text-decoration:line-through wavy rgb(0,128,0) 3px'>c</span></span></span></div>";
    let a = painted_text_decoration(html, "a");
    assert!(a.layers.is_none() && a.underline && !a.overline);
    let b = painted_text_decoration(html, "b");
    let layers = b.layers.as_deref().expect("two decorating boxes");
    assert_eq!(layers.len(), 2);
    assert!(layers[0].underline && !layers[0].overline && layers[0].color == Color::rgb(255, 0, 0));
    assert!(layers[1].overline && !layers[1].underline && layers[1].color == Color::rgb(0, 0, 255));
    assert_eq!((layers[0].style, layers[1].style), (0, 3));
    assert_eq!((layers[0].thickness, layers[1].thickness), (1.0, 2.0));
    let c = painted_text_decoration(html, "c");
    let layers = c.layers.as_deref().expect("three decorating boxes");
    assert_eq!(layers.iter().map(|layer| (layer.underline, layer.overline, layer.strikethrough, layer.style))
        .collect::<Vec<_>>(), vec![(true, false, false, 0), (false, true, false, 3), (false, false, true, 4)]);
    assert_eq!(layers[2].color, Color::rgb(0, 128, 0));
    // A decorated block keeps its colour under a decorated descendant block.
    let html = "<style>body{font:20px/30px sans-serif}</style>\
        <div style='text-decoration:underline rgb(255,0,0)'><p style='text-decoration:overline rgb(0,0,255)'>x</p></div>";
    let x = painted_text_decoration(html, "x");
    let layers = x.layers.as_deref().expect("block and paragraph both decorate");
    assert_eq!(layers.len(), 2);
    assert!(layers[0].underline && layers[0].color == Color::rgb(255, 0, 0));
    assert!(layers[1].overline && !layers[1].underline && layers[1].color == Color::rgb(0, 0, 255));
}

/// CSS 2 Appendix E (css-text-decor-3 §2): underlines and overlines are
/// painted below the text, line-throughs over it. A thick red line pulled
/// into the glyphs shows blue glyph ink through it when it is an underline,
/// none when it is a line-through.
#[test]
fn underlines_paint_below_the_glyphs_and_line_throughs_above() {
    let band = |decoration: &str| {
        let html = format!("<style>body{{margin:0;font:40px/60px sans-serif;color:rgb(0,0,255)}}\
            div{{padding:10px;text-decoration:{decoration} rgb(255,0,0) 6px;\
            text-decoration-skip-ink:none;text-underline-offset:-14px}}</style><div>HHHH</div>");
        let pixmap = render_html(&html, 300, 100);
        let red = |x: u32, y: u32| { let (r, g, b) = rgb(&pixmap, x, y); r > 200 && g < 60 && b < 60 };
        let blue = |x: u32, y: u32| { let (r, g, b) = rgb(&pixmap, x, y); b > 200 && r < 60 && g < 60 };
        let rows: Vec<u32> = (0..100).filter(|&y| (0..300).filter(|&x| red(x, y)).count() > 40).collect();
        assert!(!rows.is_empty(), "{decoration}: no line drawn");
        rows.iter().any(|&y| (0..300).any(|x| blue(x, y)))
    };
    assert!(band("underline"), "an underline lies under the glyph ink");
    assert!(!band("line-through"), "a line-through covers the glyph ink");
}

/// css-text-decor-3 §2.1: a decorating box's lines keep its position across
/// the line, so a superscript inside it does not lift the underline (WPT
/// `text-decoration-subelements-002`); a superscript that decorates itself
/// keeps its own line on its raised baseline.
#[test]
fn propagated_lines_stay_on_the_decorating_boxs_baseline() {
    let html = "<style>body{font:20px/30px sans-serif}</style>\
        <div style='text-decoration:underline'>e = mc<sup>2</sup><sub>i</sub></div>\
        <div>x<sup style='text-decoration:underline'>3</sup></div>";
    let sup = painted_text_decoration(html, "2");
    let layers = sup.layers.as_deref().expect("the line comes from outside the shift");
    assert!(layers[0].underline && layers[0].baseline_offset > 4.0, "{layers:?}");
    let sub = painted_text_decoration(html, "i");
    assert!(sub.layers.as_deref().is_some_and(|layers| layers[0].baseline_offset < -1.0), "{sub:?}");
    let own = painted_text_decoration(html, "3");
    assert!(own.underline && own.layers.is_none(), "{own:?}");
    // WPT `text-decoration-decorating-box-001`: a length shift, transparent text.
    let html = "<div>abc <u><span style='vertical-align:-10px;color:transparent'>x</span> def</u></div>";
    let x = painted_text_decoration(html, "x");
    let layers = x.layers.as_deref().expect("the underline comes from the u");
    assert!(layers[0].underline && (layers[0].baseline_offset + 10.0).abs() < 0.5, "{x:?}");
}

/// css-text-decor-3 §2.1: decorations propagate through boxes, so an
/// element with `display: contents` decorates neither its text nor its
/// children's (WPT `text-decoration-propagation-display-contents`); the
/// paragraph's overline still reaches them.
#[test]
fn a_display_contents_element_decorates_nothing() {
    let html = "<p style='text-decoration:overline'><span style='text-decoration:underline;display:contents'>\
        <span>Should have</span> only overline.</span></p>\
        <div><span style='text-decoration:underline;display:contents'>bare</span></div>";
    let painted_text_decoration = |html: &str, text: &str| {
        use crate::renderer::display_list::PaintCmd;
        let mut renderer = Renderer::new();
        let doc = renderer.load_html(html, 400.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root,
            400.0, 200.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
            Some(&mut renderer.font_system as *mut _));
        list.commands.into_iter().find_map(|command| match command {
            PaintCmd::Text { text: painted, decoration, .. } if painted.trim() == text => Some(decoration),
            _ => None,
        }).unwrap_or_else(|| panic!("no text command for {text:?}"))
    };
    for text in ["Should have", "only overline."] {
        let decoration = painted_text_decoration(html, text);
        let layers = decoration.layers.as_deref().unwrap_or(&[]);
        assert!(!decoration.underline && layers.iter().all(|layer| !layer.underline), "{text}: {decoration:?}");
        assert!(decoration.overline || layers.iter().any(|layer| layer.overline), "{text}: {decoration:?}");
    }
    let bare = painted_text_decoration(html, "bare");
    assert!(!bare.has_lines(), "{bare:?}");
}
