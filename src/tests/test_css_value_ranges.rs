//! Multi-keyword `display`, `lh`/`rlh`, and range limits of context-free
//! number and angle calculations.

use crate::parse_html;
use crate::types::CssLength;

#[test]
fn two_value_display_computes_reads_back_shortest_and_drops_invalid_values() {
    let mut doc = parse_html(r#"<style>
        #a { display: inline flow-root } #b { display: BLOCK flex } #c { display: list-item block flow }
        #d { display: inline table } #e { display: grid; display: inline list-item }
        #f { display: flex; display: block inline } #g { display: flow }
        </style><div id=a></div><div id=b></div><span id=c></span><div id=d></div>
        <div id=e></div><span id=f></span><span id=g></span><div id=h style="display: flow-root inline"></div>"#);
    for (name, expected) in [("a", "inline-block"), ("b", "flex"), ("c", "list-item"),
        ("d", "inline-table"), ("e", "inline list-item"), ("f", "flex"), ("g", "block"), ("h", "inline-block")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "display"), expected, "{name}");
    }
    // A specified multi-keyword value reads back as its shortest keyword.
    let id = doc.get_element_by_id("h").unwrap();
    assert_eq!(doc.get_style_property(id, "display").as_deref(), Some("inline-block"));
    for (value, expected) in [("block flow-root", "flow-root"), ("flow", "block"),
        ("ruby inline", "ruby"), ("list-item flow", "list-item"), ("list-item inline", "inline list-item"),
        ("ruby block", "block ruby"), ("-webkit-box", "-webkit-box")] {
        doc.set_style_property(id, "display", value);
        assert_eq!(doc.get_style_property(id, "display").as_deref(), Some(expected), "{value}");
    }
    // Invalid (or here unsupported) values leave the previous declaration.
    for value in ["block block", "run-in", "none flow"] {
        doc.set_style_property(id, "display", value);
        assert_eq!(doc.get_style_property(id, "display").as_deref(), Some("-webkit-box"), "{value}");
    }
    for (value, supported) in [("inline flow-root", true), ("flex inline", true),
        ("block flow list-item", true), ("flow flow", false), ("inline list-item", true),
        ("block ruby", true), ("inline flow-root list-item", true), ("run-in", false)] {
        assert_eq!(crate::css::supports_condition_matches(&format!("(display: {value})")), supported, "{value}");
    }
}

#[test]
fn infinite_number_and_angle_calculations_clamp_instead_of_invalidating() {
    use crate::css::calc::{parse_css_angle_deg, parse_css_number, parse_nonnegative_number};
    assert_eq!(parse_css_number("calc(infinity)"), Some(f32::MAX));
    assert_eq!(parse_css_number("calc(-infinity)"), Some(f32::MIN));
    assert_eq!(parse_css_number("calc(1e38 * 10)"), Some(f32::MAX));
    assert_eq!(parse_css_number("calc(NaN)"), Some(0.0));
    assert_eq!(parse_nonnegative_number("calc(-infinity)"), Some(0.0));
    // Literal out-of-range numbers stay invalid tokens.
    assert_eq!(parse_css_number("1e999"), None);
    assert_eq!(parse_css_angle_deg("calc(infinity * 1deg)"), Some(f32::MAX));
    assert_eq!(parse_css_angle_deg("calc(-infinity * 1turn)"), Some(f32::MIN));
    assert_eq!(parse_css_angle_deg("calc(NaN * 1deg)"), Some(0.0));
    assert_eq!(parse_css_angle_deg("calc(90deg + 0.5turn)"), Some(270.0));
    for (property, value) in [("flex-grow", "calc(infinity)"), ("rotate", "calc(infinity * 1deg)"),
        ("opacity", "calc(infinity)"), ("animation-duration", "calc(infinity * 1s)")] {
        assert!(crate::css::supports_condition_matches(&format!("({property}: {value})")), "{property}");
    }
    let mut doc = parse_html("<style>#t { flex-grow: 2; flex-grow: calc(infinity); opacity: calc(infinity) }</style><div id=t></div>");
    let id = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.computed_style_property(id, "opacity"), "1");
    assert_ne!(doc.computed_style_property(id, "flex-grow"), "2");
}

/// css-values-4 §6.1.1: `lh`/`rlh` resolve against the element's and the
/// root's computed `line-height`. Expected widths are Chrome 154's.
#[test]
fn lh_and_rlh_resolve_against_computed_line_heights() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>html{line-height:25px;font-size:16px}\
        body{margin:0;font-family:sans-serif}div{height:1px}\
        #a{line-height:30px;width:2lh}#b{font-size:20px;line-height:1.5;width:2lh}#c{width:2rlh}\
        #d{font-size:20px;line-height:normal;width:10lh}#e{line-height:20px;width:calc(1lh + 1rlh + 3px)}\
        #g{line-height:150%;font-size:10px;width:3lh}#h{line-height:2em;font-size:10px;padding-left:1lh;width:0}\
        #i{line-height:30px;width:max(1lh, 10px);margin-left:1lh}</style>\
        <div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div>\
        <div id=g></div><div id=h></div><div id=i></div>", 400.0);
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    for (id, expected) in [("a", 60.0), ("b", 60.0), ("c", 50.0), ("e", 48.0), ("g", 45.0), ("h", 20.0), ("i", 30.0)] {
        assert!((width(id) - expected).abs() < 0.01, "{id}: {} != {expected}", width(id));
    }
    let x = doc.get_bounding_client_rect(doc.get_element_by_id("i").unwrap()).unwrap().x;
    assert!((x - 30.0).abs() < 0.01, "margin-left 1lh: {x}");
    // `normal` is the font's natural line height (Chrome's Helvetica: 230px).
    let normal = width("d");
    assert!((200.0..=280.0).contains(&normal), "normal: {normal}");
    assert!(crate::css::supports_condition_matches("(width: calc(1lh + 1rlh))"));
    assert!(crate::css::supports_condition_matches("(margin-top: -2RLH)"));
}

/// css-values-4 §6.1.1: `lh` inside `font-size` and `line-height` uses the
/// parent's computed line height. Chrome 155: a 40, b 40, c 30/45, h 40,
/// i width 30, and d 20, e 15, f 15: `em`/`%`/calc line heights compute to
/// absolute lengths and inherit as px (CSS 2 §10.8.1). On the root these units use the
/// initial line height: Chrome's Times `normal` is 18px, so `2lh` is 36px
/// (measured through layout's font system, `Stylesheet::normal_line_heights`).
#[test]
fn lh_in_font_size_and_line_height_uses_the_parent_line_height() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>html{font-size:2lh;line-height:2lh}\
        body{margin:0;font-family:sans-serif;font-size:16px}\
        .p40{line-height:40px;font-size:16px}.p20{line-height:20px;font-size:16px}.p15{line-height:1.5;font-size:20px}\
        .pem{font-size:10px;line-height:2em}.ppc{font-size:10px;line-height:150%}.pc{font-size:10px;line-height:calc(1em + 5px)}\
        </style><body style='line-height:25px'>\
        <div class=p40><span id=a style='font-size:1lh'>x</span></div>\
        <div class=p20><span id=b style='line-height:2lh'>x</span></div>\
        <div class=p15><span id=c style='font-size:1lh'>x</span></div>\
        <div class=pem><span id=d style='font-size:30px'>x</span></div>\
        <div class=ppc><span id=e style='font-size:30px'>x</span></div>\
        <div class=pc><span id=f style='font-size:30px'>x</span></div>\
        <div class=p40 style='font-size:20px'><span id=h style='line-height:1lh;font-size:10px'>x</span></div>\
        <div class=p15><div id=i style='font-size:10px;width:2lh;height:1px'></div></div>", 400.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    let font = |id: &str| match &style(id).font.font_size { CssLength::Px(px) => *px, other => panic!("{id}: {other:?}") };
    let line = |id: &str| {
        let style = style(id);
        let basis = crate::types::LineHeightBasis::of_computed(&style.font.line_height)
            .unwrap_or_else(|| panic!("{id}: {:?}", style.font.line_height));
        basis.per_em * font(id) + basis.px
    };
    for (id, size, height) in [("a", 40.0, 40.0), ("b", 16.0, 40.0), ("c", 30.0, 45.0), ("h", 10.0, 40.0),
        ("d", 30.0, 20.0), ("e", 30.0, 15.0), ("f", 30.0, 15.0)] {
        assert!((font(id) - size).abs() < 0.01, "{id} font-size {} != {size}", font(id));
        assert!((line(id) - height).abs() < 0.01, "{id} line-height {} != {height}", line(id));
    }
    // A number stays a factor; an `lh` line height is absolute.
    assert_eq!(style("c").font.line_height, CssLength::Em(1.5));
    assert_eq!(style("b").font.line_height, CssLength::Px(40.0));
    let w = doc.get_bounding_client_rect(doc.get_element_by_id("i").unwrap()).unwrap().w;
    assert!((w - 30.0).abs() < 0.01, "width 2lh: {w}");
    let root = doc.root.children.iter().find(|child| child.tag.eq_ignore_ascii_case("html"))
        .map_or(&doc.root, |html| html);
    for length in [&root.style.font.font_size, &root.style.font.line_height] {
        assert!(matches!(length, CssLength::Px(px) if (px - 36.0).abs() < 0.01), "root: {length:?}");
    }
}

/// css-values-4 §6.1.1: `lh` in `font-size`/`line-height` against a parent's
/// `line-height: normal` uses that parent's first available font's line
/// spacing (whole-pixel ascent + descent + line gap), as does `rlh` against a
/// `normal` root. Chrome 156: Arial 20px → `1lh` 23px, `2lh` 46px; serif 16px
/// 18px; Helvetica 33px 38px; Georgia 13.5px 15px and `calc(2lh + 1px)` 31px;
/// a same-element `width:1lh` at Arial 20px 23px; root Arial 20px → `1rlh`
/// 23px and `line-height:2rlh` 46px.
#[test]
fn lh_and_rlh_against_normal_line_heights_use_font_line_spacing() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>html{font:20px Arial}body{margin:0}</style>\
        <div style='font:20px Arial'><span id=a style='font-size:1lh'>x</span><span id=a2 style='line-height:2lh'>x</span></div>\
        <div style='font:16px serif'><span id=b style='font-size:1lh'>x</span></div>\
        <div style='font:33px Helvetica'><span id=c style='font-size:1lh'>x</span></div>\
        <div style='font:13.5px Georgia'><span id=e style='font-size:1lh'>x</span><i id=e2 style='font-size:calc(2lh + 1px)'>x</i></div>\
        <div id=w style='font:20px Arial;width:1lh;height:1px'></div>\
        <div id=r style='font-size:1rlh'>x</div><div id=r2 style='font-size:10px;line-height:2rlh'>x</div>", 400.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    let px = |length: &CssLength, id: &str| match length { CssLength::Px(px) => *px, other => panic!("{id}: {other:?}") };
    for (id, size) in [("a", 23.0), ("b", 18.0), ("c", 38.0), ("e", 15.0), ("e2", 31.0), ("r", 23.0)] {
        let font = px(&style(id).font.font_size, id);
        assert!((font - size).abs() < 0.01, "{id} font-size {font} != {size}");
    }
    for (id, height) in [("a2", 46.0), ("r2", 46.0)] {
        let line = px(&style(id).font.line_height, id);
        assert!((line - height).abs() < 0.01, "{id} line-height {line} != {height}");
    }
    let w = doc.get_bounding_client_rect(doc.get_element_by_id("w").unwrap()).unwrap().w;
    assert!((w - 23.0).abs() < 0.01, "width 1lh: {w}");
}

/// A page that never consumes `lh`/`rlh` in `font-size`/`line-height`
/// measures nothing and records no miss, so layout never cascades twice;
/// one that does measures its fonts once, on the layout thread.
#[test]
fn normal_line_height_table_only_fills_for_lh_consumers() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>body{font:20px Arial;line-height:normal}        p{font-size:1.5rem;line-height:normal}</style><p>x</p><div style='width:2lh'>x</div>", 400.0);
    assert!(!doc.stylesheet.normal_line_heights.has_misses());
    assert_eq!(doc.stylesheet.normal_line_heights.measured_len(), 1, "only the root's rlh basis");
    let doc = renderer.load_html("<!doctype html><style>body{font:20px Arial}</style>\
        <p style='font-size:1lh'>x</p><p style='font-size:2lh'>y</p>", 400.0);
    assert!(!doc.stylesheet.normal_line_heights.has_misses());
    assert_eq!(doc.stylesheet.normal_line_heights.measured_len(), 2, "root basis and Arial 20px");
}

/// css-values-4 §5.1: absolute-unit literals whose px conversion overflows
/// saturate like overflowing px literals (Chrome 155 serializes `1e40px` as
/// 3.40282e+38px and uses 3.35544e+07px).
#[test]
fn overflowing_absolute_unit_literals_saturate() {
    for value in ["1e37in", "1e38pt", "1e40px", "1e38pc"] {
        assert_eq!(crate::css::parse_length_checked(value), Some(CssLength::Px(crate::types::MAX_LENGTH_PX)), "{value}");
    }
    assert_eq!(crate::css::parse_length_checked("-1e37cm"), Some(CssLength::Px(-crate::types::MAX_LENGTH_PX)));
    assert_eq!(crate::css::parse_length_checked("1in"), Some(CssLength::Px(96.0)));
}

/// Probe (ignored): prints list-style-image marker geometry for comparison
/// with Chrome 154 (`a li=40,40,1200,37 text=40,56`, `b li=40,77,1200,37
/// text=57,93`, `c li=40,114,1200,24 text=55,117`, `d li=40,138,1200,24 text=40,141`).
#[test]
#[ignore]
fn probe_list_style_image_marker_geometry() {
    let svg = |w: u32, h: u32| format!("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'%3E%3Crect width='100%25' height='100%25' fill='red'/%3E%3C/svg%3E");
    let html = format!("<!doctype html><style>body{{margin:0;font:16px/24px Arial}}ul{{margin:40px;padding:0}}
        li.o{{list-style-image:url(\"{a}\")}} li.i{{list-style:inside url(\"{a}\")}}
        li.s{{list-style:inside url(\"{b}\")}} li.os{{list-style:url(\"{b}\")}}</style>
        <ul><li class=o id=a><span id=at>Item</span></li><li class=i id=b><span id=bt>Item</span></li>
        <li class=s id=c><span id=ct>Item</span></li><li class=os id=d><span id=dt>Item</span></li></ul>", a = svg(10, 30), b = svg(8, 8));
    let mut frame = crate::frame::EngineFrame::empty(1280.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(html.as_bytes());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        frame.update_frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let doc = &frame.doc;
    let mut out = String::new();
    for id in ["a", "b", "c", "d"] {
        let r = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let t = doc.get_bounding_client_rect(doc.get_element_by_id(&format!("{id}t")).unwrap()).unwrap();
        let li = doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
        let marker = li.children.iter().find(|child| child.tag == "::marker")
            .map(|marker| (marker.layout.border_rect, marker.children.first().map(|image| image.layout.border_rect)));
        out += &format!("{id} li={},{},{},{} text={},{},{},{} marker={marker:?}\n", r.x, r.y, r.w, r.h, t.x, t.y, t.w, t.h);
    }
    panic!("{out}");
}

/// css-lists-3 §3.1: an outside image marker sits on the first line's
/// baseline, so a 30px image raises a 24px line to 37px (Chrome 154:
/// `li=40,40,1200,37`, text at y 56); an 8px one leaves it at 24px.
#[test]
fn a_tall_outside_image_marker_raises_the_first_line() {
    let svg = |w: u32, h: u32| format!("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'%3E%3Crect width='100%25' height='100%25' fill='red'/%3E%3C/svg%3E");
    let html = format!("<!doctype html><style>body{{margin:0;font:16px/24px Arial}}ul{{margin:40px;padding:0}}
        li.o{{list-style-image:url(\"{a}\")}} li.os{{list-style:url(\"{b}\")}} li.s{{list-style:inside url(\"{b}\")}}</style>
        <ul><li class=o id=a><span id=at>Item</span></li><li class=os id=d><span id=dt>Item</span></li>
        <li class=s id=c><span id=ct>Item</span></li></ul>",
        a = svg(10, 30), b = svg(8, 8));
    let mut frame = crate::frame::EngineFrame::empty(1280.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(html.as_bytes());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        frame.update_frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let doc = &frame.doc;
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, at, d) = (rect("a"), rect("at"), rect("d"));
    assert!((a.h - 37.0).abs() <= 1.5 && (at.y - 56.0).abs() <= 1.5, "{a:?} {at:?}");
    assert!((d.h - 24.0).abs() <= 0.5, "{d:?}");
    // The image's bottom sits on the text baseline.
    let li = doc.find_webcore(doc.get_element_by_id("a").unwrap()).unwrap();
    let image = li.children.iter().find(|child| child.tag == "::marker")
        .and_then(|marker| marker.children.first()).map(|image| image.layout.border_rect).unwrap();
    assert!((image.y - a.y).abs() <= 1.0, "{image:?} {a:?}");
}

/// css-lists-3 §3.1 leaves the image-marker spacing UA-defined; Chrome 154
/// puts a fixed 7px (`kCMarkerPaddingPx`) between a `list-style-image`
/// marker and the content, inside and outside, LTR and RTL, at any font
/// size. Chrome: 8×8 inside LTR text at x 55; outside LTR image at x 25;
/// outside RTL image at x 1247 (li right 1240); inside RTL text ends at
/// 1225; 40px font outside image still at x 25.
#[test]
fn list_style_image_markers_keep_a_seven_pixel_gap() {
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='8' height='8'%3E%3Crect width='100%25' height='100%25' fill='red'/%3E%3C/svg%3E";
    let html = format!("<!doctype html><style>body{{margin:0;font:16px/24px Arial}}ul{{margin:40px;padding:0;list-style-image:url(\"{svg}\")}}</style>
        <ul><li id=a><span id=at>Text</span></ul>
        <ul style='list-style-position:inside'><li id=b><span id=bt>Text</span></ul>
        <ul dir=rtl><li id=c><span id=ct>Text</span></ul>
        <ul dir=rtl style='list-style-position:inside'><li id=d><span id=dt>Text</span></ul>
        <ul style='font-size:40px'><li id=e><span id=et>Text</span></ul>
");
    let mut frame = crate::frame::EngineFrame::empty(1280.0, 600.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(html.as_bytes());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        frame.update_frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let doc = &frame.doc;
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let image = |id: &str| {
        let li = doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
        let marker = li.children.iter().find(|child| child.tag == "::marker").unwrap();
        assert_eq!(marker.children.len(), 1, "{id}: image only, no trailing space");
        marker.children[0].layout.border_rect
    };
    let near = |a: f32, b: f32| (a - b).abs() <= 0.5;
    let (a, c, e) = (image("a"), image("c"), image("e"));
    assert!(near(a.x, 25.0) && near(a.w, 8.0), "outside ltr {a:?}");
    assert!(near(rect("bt").x, 55.0), "inside ltr {:?}", rect("bt"));
    assert!(near(c.x, 1247.0), "outside rtl {c:?}");
    let dt = rect("dt");
    assert!(near(dt.x + dt.w, 1225.0), "inside rtl {dt:?}");
    assert!(near(e.x, 25.0), "outside 40px {e:?}");
    assert!(near(rect("at").x, 40.0), "{:?}", rect("at"));
    // Paint follows layout: one image per item at the laid-out x, and no
    // legacy painter marker.
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 1280.0, 600.0);
    assert!(!list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::ListMarker { .. })), "no legacy marker paint");
    let mut xs: Vec<f32> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Image { rect, .. } if (rect.w - 8.0).abs() < 0.5 => Some(rect.x),
        _ => None,
    }).collect();
    xs.sort_by(f32::total_cmp);
    assert_eq!(xs.len(), 5, "{xs:?}");
    for expected in [25.0, 25.0, 40.0, 1232.0, 1247.0] {
        assert!(xs.iter().any(|x| near(*x, expected)), "painted image x {expected} in {xs:?}");
    }
}

/// css-counter-styles-3: an empty symbol still takes the style's suffix,
/// and empty markers reserve no advance. Chrome 158 at 16px Arial, inside:
/// a named symbolic `''` rule puts the text at 8.89px (the default `". "`
/// suffix), cyclic `''` with `suffix:''` and the string `''` at 0. An
/// anonymous `symbols()` style's suffix is a single space (§6.1), not
/// `". "`: `symbols(symbolic 'a')` advances by "a " (13.34px). A lone
/// suffix space collapses at the line start, because an inside marker
/// inherits `white-space` (see `ua_sheet.rs`), so `symbols(symbolic '')`
/// puts the text at 0 (Chrome 158; Chrome 154 kept 3.08px).
#[test]
fn empty_counter_symbols_keep_only_their_suffix_advance() {
    let html = "<!doctype html><style>body{font:16px/24px Arial;margin:0}ul{margin:0;padding:0}\
        @counter-style e{system:symbolic;symbols:''}@counter-style e2{system:cyclic;symbols:'';suffix:''}</style>\
        <ul><li style=\"list-style:e inside\"><span id=a>X</span></ul>\
        <ul><li style=\"list-style:e2 inside\"><span id=b>X</span></ul>\
        <ul><li style=\"list-style:'' inside\"><span id=c>X</span></ul>\
        <ul><li style=\"list-style:symbols(symbolic '') inside\"><span id=d>X</span></ul>\
        <ul><li style=\"list-style:symbols(symbolic 'a') inside\"><span id=e>X</span></ul>\
        <p style=\"white-space:pre\"><span id=p>. </span></p><p style=\"white-space:pre\"><span id=s>a </span></p>";
    let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(html), 800.0, 400.0);
    frame.update_frame();
    let doc = &frame.doc;
    let x = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().x;
    // The suffix advance is the engine's own ". " width (font fallback
    // makes it differ from Chrome's Arial 8.89px).
    let probe = doc.get_bounding_client_rect(doc.get_element_by_id("p").unwrap()).unwrap().w;
    let got: Vec<f32> = ["a", "b", "c", "d", "e"].iter().map(|id| x(id)).collect();
    let symbol = doc.get_bounding_client_rect(doc.get_element_by_id("s").unwrap()).unwrap().w;
    assert!(probe > 0.0 && symbol > probe);
    let expected = [probe, 0.0, 0.0, 0.0, symbol];
    assert!(got.iter().zip(expected).all(|(got, expected)| (got - expected).abs() < 0.6),
        "{got:?} != {expected:?}");
}

/// css-values-4 §6.1.1: `ex`/`ch`/`cap` in `line-height` take the element's
/// own first available font and compute to an absolute length, which
/// children inherit unchanged (CSS 2 §10.8.1), not re-resolved against their
/// own font (Chrome 156: Arial 20px `2ex` → 20.74px, `calc(1ch + 1cap)` → 25.45px).
#[test]
fn font_metric_line_heights_compute_to_absolute_lengths() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><body>\
        <div id=p style='font:20px Arial;line-height:2ex'><span id=c style='font-size:40px;font-family:Georgia'>x</span></div>\
        <div id=q style='font:20px Arial;line-height:calc(1ch + 1cap)'><span id=d style='font-size:40px;font-family:Georgia'>x</span></div>", 400.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    let ratios = crate::layout::inline_layout::font_relative_ratios(&mut renderer.font_system, &style("p"));
    for (parent, child, expected, chrome) in [("p", "c", 2.0 * ratios.ex.unwrap() * 20.0, 20.7422),
        ("q", "d", (ratios.ch.unwrap() + ratios.cap.unwrap()) * 20.0, 25.4492)] {
        assert!((expected - chrome).abs() < 0.05, "{parent}: {expected} vs Chrome {chrome}");
        for id in [parent, child] {
            let CssLength::Px(line) = style(id).font.line_height else { panic!("{id}: {:?}", style(id).font.line_height) };
            assert!((line - expected).abs() < 0.01, "{id}: {line} != {expected}");
        }
    }
}

/// A cascade without a font system (here `Document::recascade`, as a
/// prepared or worker cascade) takes the fontless 1.2 for a `normal` parent
/// and records the miss; the next layout measures it and cascades again, and
/// a further layout re-measures without asking for another cascade.
#[test]
fn unmeasured_normal_line_heights_are_measured_by_the_next_layout() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{font:20px Arial}</style><p id=p>x</p>", 400.0);
    let id = doc.get_element_by_id("p").unwrap();
    doc.set_style_property(id, "font-size", "1lh");
    doc.recascade();
    let font = |doc: &crate::Document| match doc.find_webcore(id).unwrap().style.font.font_size {
        CssLength::Px(px) => px, ref other => panic!("{other:?}") };
    assert!((font(&doc) - 24.0).abs() < 0.01, "fontless cascade: {}", font(&doc));
    assert!(doc.stylesheet.normal_line_heights.has_misses());
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert!((font(&doc) - 23.0).abs() < 0.01, "after layout: {}", font(&doc));
    assert!(!doc.stylesheet.normal_line_heights.has_misses());
    let fonts = &mut renderer.font_system;
    assert!(!doc.stylesheet.normal_line_heights.measure_pending(true, &mut |style, px|
        crate::layout::cascade_font_measurement(fonts, style, px)), "steady state needs no cascade");
}

/// WPT `lh-unit-004`: `lh` uses the computed line height before the select
/// fixup: `select{line-height:100px;width:5lh}` is 500px wide.
#[test]
fn lh_on_a_select_uses_its_computed_line_height() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>select{line-height:100px;width:5lh}</style><select id=s></select>", 800.0);
    let id = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(id, "width"), "500px");
}

/// Root font units in `line-height` take the root's measured font
/// (css-values-4 §6.1.1): `line-height:2rex` under an Arial 20px root is
/// 2 × Arial's x-height × 20px, inherited as that length.
#[test]
fn root_font_metric_line_heights_use_the_root_font() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>html{font:20px Arial}</style>\
        <div id=p style='font:10px Georgia;line-height:2rex'><span id=c style='font-size:30px'>x</span></div>", 400.0);
    let root = doc.root.children.iter().find(|child| child.tag.eq_ignore_ascii_case("html"))
        .map_or(&doc.root, |html| html).style.clone();
    let expected = 2.0 * crate::layout::inline_layout::font_relative_ratios(&mut renderer.font_system, &root).ex.unwrap() * 20.0;
    for id in ["p", "c"] {
        let style = doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
        let CssLength::Px(line) = style.font.line_height else { panic!("{id}: {:?}", style.font.line_height) };
        assert!((line - expected).abs() < 0.01, "{id}: {line} != {expected}");
    }
}
