//! highlight r2 (2026-11-20): `::marker` text properties. A horizontal
//! item's outside text marker is a `::marker` box laid out by the inline
//! text path (`cascade::outside_text_marker`), so its own text properties
//! apply; symbol markers keep their painted shapes.

use crate::types::{Document, WebCore, WhiteSpace};

fn renderer() -> crate::Renderer {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    crate::Renderer::from_font_system(fonts)
}

fn load(html: &str) -> Document {
    renderer().load_html_vp(&format!("<!doctype html><style>body{{margin:0;font:20px/1 Ahem}}\
        ol,ul{{margin:0;padding-left:100px}}</style>{html}"), 800.0, 600.0)
}

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn marker(item: &WebCore) -> Option<&WebCore> {
    item.children.iter().find(|child| child.tag == "::marker")
}

/// css-pseudo-4 §3.1.1: an outside counter marker takes its own
/// `letter-spacing` and `word-spacing` (WPT css-pseudo `marker-letter-spacing`,
/// `marker-word-spacing`; Chrome 157 lays "1. " out as 3 × (20 + 10) = 90px
/// wide with 10px letter spacing), and still ends at the principal box's
/// inline-start edge.
#[test]
fn an_outside_counter_marker_takes_its_own_letter_and_word_spacing() {
    let doc = load("<style>#b::marker{letter-spacing:10px} #c::marker{word-spacing:15px}</style>\
        <ol><li id=a>x<li id=b>x<li id=c>x</ol>");
    for (id, width) in [("a", 60.0), ("b", 90.0), ("c", 75.0)] {
        let item = node(&doc, id);
        let marker = marker(item).unwrap_or_else(|| panic!("{id}: an outside counter marker is a box"));
        let rect = marker.layout.margin_rect;
        assert!((rect.w - width).abs() < 0.5, "{id}: width {}", rect.w);
        assert!((rect.right() - item.layout.border_rect.x).abs() < 0.5, "{id}: ends at {}", rect.right());
        assert!((rect.y - item.layout.border_rect.y).abs() < 0.5, "{id}: on the first line, y {}", rect.y);
    }
}

#[test]
fn outside_disc_uses_the_same_strut_with_or_without_block_children() {
    use crate::renderer::display_list::PaintCmd;
    use crate::types::Color;

    for line_height in ["normal", "0px", "16px", "27px"] {
        let mut renderer = renderer();
        let html = format!(r#"<!doctype html><style>
            body {{ margin: 40px; }}
            .item {{ display: list-item; font: 16px/{line_height} serif; }}
            #empty {{ color: red; }}
            #block {{ color: green; }}
            #columns {{ color: blue; columns: 2; column-gap: 20px; width: 320px; }}
            </style><div id="empty" class="item"></div>
            <div id="block" class="item"><div style="height:100px"></div></div>
            <div id="columns" class="item"><div style="height:100px"></div>
                <div style="column-span:all;height:50px"></div><div style="height:100px"></div></div>"#);
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
            &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &Default::default(), "",
            Some(&mut renderer.font_system));
        let marker_offset = |id, expected| list.commands.iter().find_map(|command| match command {
            PaintCmd::ListMarker { marker_type: 0, y, color, .. } if *color == expected =>
                Some(*y - node(&doc, id).layout.content_rect.y),
            _ => None,
        }).expect("the outside disc is recorded");
        let empty = marker_offset("empty", Color::rgb(255, 0, 0));
        assert_eq!(marker_offset("block", Color::rgb(0, 128, 0)), empty, "{line_height}");
        assert_eq!(marker_offset("columns", Color::rgb(0, 0, 255)), empty, "{line_height}");
    }
}

/// Symbol markers keep their painted shapes: no box.
#[test]
fn outside_symbol_markers_stay_painted_shapes() {
    let doc = load("<ul><li id=a>x<li id=b style='list-style-type:square'>x</ul>");
    assert!(marker(node(&doc, "a")).is_none());
    assert!(marker(node(&doc, "b")).is_none());
}

/// css-lists-3 §3.1.1 lists `white-space: pre` for every marker; WPT
/// css-pseudo `marker-line-break` and Chrome 157 keep an inside marker's
/// white space inherited and force `pre` on outside markers, even over an
/// author `normal`.
#[test]
fn only_outside_markers_force_preserved_white_space() {
    let doc = load("<style>#b::marker{white-space:normal}</style>\
        <ol><li id=a style='list-style-position:inside'>x<li id=b>x</ol>");
    assert_eq!(marker(node(&doc, "a")).unwrap().style.text.white_space, WhiteSpace::Normal);
    assert_eq!(marker(node(&doc, "b")).unwrap().style.text.white_space, WhiteSpace::Pre);
}

/// An empty item keeps the line its outside marker sits on (css-lists-3 §3).
#[test]
fn an_empty_item_keeps_its_markers_line() {
    let doc = load("<ol><li id=a></li><li id=b>x</ol>");
    assert!((node(&doc, "a").layout.border_rect.h - 20.0).abs() < 0.5, "{}", node(&doc, "a").layout.border_rect.h);
    assert!((node(&doc, "b").layout.border_rect.y - 20.0).abs() < 0.5);
}

/// The marker box changes no behaviour outside paint: a point on the marker
/// hits the list item (as in Chrome), a select-all copies no marker text,
/// the accessibility tree reads the marker at most once, and the list's
/// scrollable overflow is what the painted marker gave.
#[test]
fn an_outside_marker_box_keeps_hit_testing_copy_accessibility_and_overflow() {
    let mut doc = load("<ol id=o><li id=a>apple<li id=b>pear</ol>");
    let item = doc.get_element_by_id("a").unwrap();
    let rect = marker(node(&doc, "a")).unwrap().layout.margin_rect;
    let hit = doc.element_from_point(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    assert_eq!(hit, Some(item), "the marker hits its list item");

    let list = doc.get_element_by_id("o").unwrap();
    assert!(doc.selection_select_all_children(list));
    let copied = doc.selected_text().unwrap_or_default();
    assert!(copied.contains("apple") && !copied.contains("1.") && !copied.contains("2."), "{copied:?}");
    let inner = doc.inner_text(list);
    assert!(inner.contains("apple") && !inner.contains("1."), "innerText reads no marker: {inner:?}");

    #[cfg(feature = "accessibility")]
    {
        let tree = crate::accessibility::build_tree(&doc, 1.0);
        let reads = tree.nodes.iter().filter(|(_, n)| n.label().is_some_and(|l| l.contains("1."))
            || n.value().is_some_and(|v| v.contains("1."))).count();
        assert!(reads <= 1, "the marker is read {reads} times");
    }

    let overflow = |kind: &str| {
        let doc = load(&format!("<ol id=o style='padding-left:0;overflow:auto;list-style-type:{kind}'><li>apple</ol>"));
        let list = node(&doc, "o");
        (list.layout.scroll_width, list.layout.scroll_height)
    };
    assert_eq!(overflow("decimal"), overflow("disc"), "a marker before the scrollport adds no scrollable overflow");
}

/// Layout cost of 2,000 decimal items (marker boxes) against 2,000 disc
/// items (painted markers). Timing, so ignored: run by hand.
#[test]
#[ignore]
fn time_a_long_decimal_list() {
    let items: String = (0..2000).map(|i| format!("<li>item {i}</li>")).collect();
    // disc: painted shapes, no marker box; decimal: outside marker boxes;
    // inside: the inline marker boxes that predate the outside ones.
    for kind in ["disc", "decimal", "decimal;list-style-position:inside", "disc", "decimal", "decimal;list-style-position:inside"] {
        let html = format!("<ol style='list-style-type:{kind}'>{items}</ol>");
        let mut renderer = renderer();
        let start = std::time::Instant::now();
        let doc = renderer.load_html_vp(&html, 800.0, 600.0);
        eprintln!("{kind}: {:?} ({} items)", start.elapsed(), doc.root.children.len());
    }
}

/// A painted list-marker run: a `ListMarker` command (symbol, image and
/// vertical markers keep that paint; a shape's `text` is empty), or a `Text`
/// run painted inside a `::marker` box (horizontal outside text markers and
/// inside markers, laid out by the inline path). Shared by the marker tests
/// that predate the marker box.
#[derive(Debug, Clone)]
pub(crate) struct MarkerRun {
    pub text: String,
    pub x: f32,
    pub color: crate::types::Color,
    pub font_size: f32,
    pub font_family: String,
    pub font_weight: u16,
    pub font_style: u8,
}

pub(crate) fn painted_marker_paint(root: &WebCore, list: &crate::renderer::display_list::DisplayList) -> Vec<MarkerRun> {
    use crate::renderer::display_list::PaintCmd;
    let mut boxes = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.tag == "::marker" { boxes.push(node.layout.margin_rect); }
        stack.extend(node.children.iter());
    }
    list.commands.iter().filter_map(|command| match command {
        PaintCmd::ListMarker { text, x, color, font_size, font_family, marker_type, font_weight, font_style, .. } => Some(MarkerRun {
            text: if *marker_type == 3 { text.clone() } else { String::new() }, x: *x, color: *color,
            font_size: *font_size, font_family: font_family.clone(), font_weight: *font_weight, font_style: *font_style }),
        PaintCmd::Text { text, x, y, color, font_size, font_family, font_weight, font_style, .. }
            if boxes.iter().any(|rect| *x >= rect.x - 0.5 && *x < rect.right() - 0.5
                && *y >= rect.y - rect.h && *y <= rect.bottom() + rect.h) =>
            Some(MarkerRun { text: text.clone(), x: *x, color: *color, font_size: *font_size, font_family: font_family.clone(),
                font_weight: *font_weight, font_style: *font_style }),
        _ => None,
    }).collect()
}

/// The text marker runs only, as (text, x).
pub(crate) fn painted_marker_runs(root: &WebCore, list: &crate::renderer::display_list::DisplayList) -> Vec<(String, f32)> {
    painted_marker_paint(root, list).into_iter().filter(|run| !run.text.is_empty()).map(|run| (run.text, run.x)).collect()
}

/// Debug (ignored): marker boxes and painted runs of a page.
#[test]
#[ignore]
fn dump_marker_boxes() {
    let html = std::env::var("WC_DUMP_HTML").ok().and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| "<style>body{margin:80px}ol{margin:0;padding:0}li{width:200px;font:16px/26px Arial}li::marker{color:red}</style><ol start=123><li id=item>Item text</li></ol>".into());
    let mut renderer = renderer();
    let doc = renderer.load_html_vp(&html, 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root, 800.0, 600.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    let mut stack = vec![&doc.root];
    while let Some(node) = stack.pop() {
        if node.tag == "::marker" {
            eprintln!("MARKER text={:?} margin={:?} lines={:?} children={:?}", node.text, node.layout.margin_rect,
                node.layout.line_cache.iter().map(|l| (l.x, l.y, l.width)).collect::<Vec<_>>(),
                node.children.iter().map(|c| (c.tag.clone(), c.text.clone(), c.layout.margin_rect)).collect::<Vec<_>>());
        }
        stack.extend(node.children.iter());
    }
    for command in &list.commands {
        if let crate::renderer::display_list::PaintCmd::Text { text, x, y, font_family, font_size, .. } = command {
            eprintln!("TEXT {text:?} x={x} y={y} {font_family} {font_size}");
        }
    }
    eprintln!("RUNS {:?}", painted_marker_runs(&doc.root, &list));
}

/// The item's `text-indent` does not move its outside marker (Chrome 157: a
/// 100px indent leaves the marker where it was).
#[test]
fn an_outside_marker_ignores_its_items_text_indent() {
    let doc = load("<ol><li id=a style='text-indent:100px'>x</ol>");
    let item = node(&doc, "a");
    let rect = marker(item).unwrap().layout.margin_rect;
    assert!((rect.w - 60.0).abs() < 0.5 && (rect.right() - item.layout.border_rect.x).abs() < 0.5, "{rect:?}");
}

/// css-lists-3 §3.1: an outside `::marker { content: url() }` image sits on
/// the first baseline and raises a line it outgrows, as a `list-style-image`
/// does (WPT css-pseudo `marker-content-012`; Chrome 157).
#[test]
fn an_outside_content_image_marker_raises_its_line() {
    let image = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='32' height='40'/%3E";
    let mut renderer = renderer();
    let mut doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{margin:0;font:20px/1 Ahem}}\
        ul{{margin:0;padding-left:100px}}#b::marker{{content:url(\"{image}\")}}</style><ul><li id=a>x<li id=b>x</ul>"), 800.0, 600.0);
    // Wait for the image decode, as the reftest harness does on `load`.
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, 800.0); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (a, b) = (node(&doc, "a").layout.border_rect.h, node(&doc, "b").layout.border_rect.h);
    assert!((a - 20.0).abs() < 0.5, "a plain item is one 20px line: {a}");
    assert!(b >= 40.0, "a 40px marker image raises its item's line: {b}");
}

/// `getComputedStyle(li, '::marker')` for the values the marker does not take
/// from the cascade (see `cascade::force_marker_computed_values`): `text-align`
/// and `text-indent` read `start` and `0px` (Chrome 157); an outside marker's
/// `white-space` reads `pre` unless a marker rule sets it (css-lists-3 UA
/// sheet; WPT css-pseudo `marker-supported-properties`), an inside marker's
/// inherits the item's. The outside marker box still lays out `pre` and
/// end-aligned whatever the computed value says.
#[test]
fn marker_computed_values_for_forced_properties() {
    let mut doc = load("<style>li{text-align:center;white-space:pre-line;text-indent:30px}\
        #b::marker{text-align:left;white-space:nowrap;text-indent:9px}</style>\
        <ol><li id=a>a</li><li id=b>b</li><li id=c style='list-style-position:inside'>c</li>\
        <li id=d style='display:inline list-item'>d</li></ol>");
    let mut read = |id: &str, property: &str| {
        let id = doc.get_element_by_id(id).unwrap();
        doc.computed_style_pseudo_property(id, "::marker", property)
    };
    for id in ["a", "b", "c", "d"] {
        // The marker box's absolute placement is layout's, not a computed
        // `position` (css-lists-3 §3.1: markers are not positioned).
        assert_eq!(read(id, "position"), "static", "#{id}");
        assert_eq!(read(id, "text-align"), "start", "#{id}");
        assert_eq!(read(id, "text-indent"), "0px", "#{id}");
    }
    assert_eq!(read("a", "white-space"), "pre");
    assert_eq!(read("b", "white-space"), "nowrap");
    assert_eq!(read("c", "white-space"), "pre-line");
    // An `inline list-item`'s marker is used inside (Chrome 157 reads the
    // inherited value) but still lays out `pre` (WPT css-lists
    // `inline-list-marker`: no break between the marker and the item).
    assert_eq!(read("d", "white-space"), "pre-line");
    let doc = doc;
    for id in ["a", "b", "d"] {
        let style = &marker(node(&doc, id)).expect("marker box").style;
        assert_eq!(style.text.white_space, crate::types::WhiteSpace::Pre, "#{id} lays out pre");
    }
    let style = &marker(node(&doc, "b")).unwrap().style;
    assert_eq!(style.text.text_align, crate::types::TextAlign::End, "an outside marker's lines align to its end");
}

/// The suffix's space ends a left-to-right marker's text and starts a
/// right-to-left marker's visual runs (bidi reordering of "1. " in an rtl
/// line: Chrome 157 and WPT css-pseudo `marker-content-023` paint ".1").
/// `test_css::build_display_markers` trims both ends; this pins which end.
#[test]
fn a_markers_suffix_space_is_at_its_logical_end() {
    for (dir, expected) in [("ltr", vec!["1. "]), ("rtl", vec![" .", "1"])] {
        let mut renderer = renderer();
        let doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{margin:0;font:20px/1 Ahem}}\
            ol{{margin:0;padding:0 100px}}</style><ol dir={dir}><li>x</ol>"), 800.0, 600.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root, 800.0, 600.0,
            0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
        let mut runs = painted_marker_runs(&doc.root, &list);
        runs.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(runs.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), expected, "{dir}: {runs:?}");
    }
}

/// An outside marker paints with its item's in-flow content, under it, and
/// hit-testing follows the same order (`positioned_stacking_style`, shared by
/// paint and `hit_test`): content pulled over the marker by a negative
/// `text-indent` is what a click there reaches (WPT css-pseudo
/// `outside-marker-paint-order`); a bare marker hits its item.
#[test]
fn content_over_an_outside_marker_paints_and_hits_above_it() {
    let doc = load("<style>li{margin-left:100px;text-indent:-100px}x{color:grey}</style>\
        <ol><li id=a><x id=x>XXXXXXXX</x></ol><ol><li id=b>y</ol>");
    let rect = marker(node(&doc, "a")).unwrap().layout.margin_rect;
    let x = doc.get_element_by_id("x").unwrap();
    assert_eq!(doc.element_from_point(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), Some(x));
    let mut renderer = renderer();
    let doc2 = renderer.load_html_vp("<!doctype html><style>body{margin:0;font:20px/1 Ahem}ol{margin:0;padding-left:100px}\
        li{margin-left:100px;text-indent:-100px;color:red}x{color:grey}</style><ol><li><x>XXXXXXXX</x></ol>", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc2.root, 800.0, 600.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    let order: Vec<_> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.to_string()),
        _ => None,
    }).collect();
    let marker_at = order.iter().position(|text| text.trim() == "1.").expect("marker painted");
    let content_at = order.iter().position(|text| text.contains("XXXX")).expect("content painted");
    assert!(marker_at < content_at, "the marker paints under the content: {order:?}");
    let b = doc.get_element_by_id("b").unwrap();
    let rect = marker(node(&doc, "b")).unwrap().layout.margin_rect;
    assert_eq!(doc.element_from_point(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), Some(b));
}

/// css-lists-3 UA sheet: a `::before` list item's marker takes the UA
/// `::marker` rule (tabular digits) like an element's; an author
/// `::before::marker` rule still overrides it, and an author `li::marker`
/// rule does not reach it: its compound attaches to the originating `li`,
/// not to `li::before` (WPT css-pseudo `marker-font-variant-numeric-default`).
#[test]
fn pseudo_list_item_markers_take_the_ua_marker_rule() {
    let html = "<style>li{display:block;list-style-position:inside}li::marker{color:red}\
        li::before{content:'x';display:list-item;color:blue}\
        #b::before::marker{font-variant-numeric:proportional-nums}</style><ol><li id=a></li><li id=b></li></ol>";
    let mut r = renderer();
    let doc = r.load_html_vp(html, 800.0, 600.0);
    let boxes = |id: &str| {
        let li = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        let before = li.children.iter().find(|c| c.tag == "::before").expect("::before box");
        let marker = before.children.iter().find(|c| c.tag == "::marker").expect("::marker box");
        (before.style.clone(), marker.style.clone())
    };
    let (before, marker) = boxes("a");
    assert_eq!(marker.font.font_variant_numeric, "tabular-nums");
    assert_eq!(marker.text.color, before.text.color, "li::marker's red does not apply");
    assert_eq!(boxes("b").1.font.font_variant_numeric, "proportional-nums");
}

/// marker-paint r7: Chrome 158 draws inside symbol markers as images, so
/// neither `letter-spacing` nor `word-spacing` widens them (WPT css-pseudo
/// `marker-letter-spacing`, `marker-word-spacing`): the content starts where
/// it does without spacing.
#[test]
fn inside_symbol_markers_take_no_letter_or_word_spacing() {
    let doc = load("<ul style='list-style-position:inside'><li><span id=a>x</span></ul>\
        <ul style='list-style-position:inside;letter-spacing:20px;word-spacing:20px'><li><span id=b>x</span></ul>\
        <ul style='list-style-position:inside'><li style='list-style-type:square'><span id=c>x</span></ul>\
        <ul style='list-style-position:inside;letter-spacing:20px'><li style='list-style-type:square'><span id=c2>x</span></ul>\
        <ol style='list-style-position:inside;letter-spacing:20px'><li><span id=d>x</span></ol>");
    let x = |id: &str| node(&doc, id).layout.border_rect.x;
    assert!(x("a") > 100.0, "the disc takes an advance: {}", x("a"));
    assert!((x("b") - x("a")).abs() < 0.5, "spacing does not widen the disc: {} vs {}", x("b"), x("a"));
    assert!((x("c2") - x("c")).abs() < 0.5, "square: {} vs {}", x("c2"), x("c"));
    // A counter marker is text and keeps its spacing: "1. " is 3 × (20 + 20).
    assert!((x("d") - 220.0).abs() < 0.5, "decimal: {}", x("d"));
}

/// marker-paint r7: an outside text marker keeps the letter-spacing after
/// its last character although its line ends there (Chrome 158, WPT
/// css-pseudo `marker-letter-spacing-ref-002`): "Xp" with 10px spacing is
/// 2 × (20 + 10) = 60px up to the principal box, the trailing 10px as its
/// inline-end margin.
#[test]
fn an_outside_text_marker_keeps_its_trailing_letter_spacing() {
    let doc = load("<style>#a::marker{letter-spacing:10px}#b::marker{letter-spacing:10px}</style>\
        <ol><li id=a style='list-style-type:\"Xp\"'>x<li id=b style='list-style-type:\"Xp \"'>x</ol>");
    for (id, width) in [("a", 60.0), ("b", 90.0)] {
        let item = node(&doc, id);
        let rect = marker(item).unwrap().layout.margin_rect;
        assert!((rect.w - width).abs() < 0.5, "{id}: width {}", rect.w);
        assert!((rect.right() - item.layout.border_rect.x).abs() < 0.5, "{id}: ends at {}", rect.right());
    }
}

/// marker-paint r7: keyword font sizes on pseudo-elements follow a bare
/// `monospace` family's 13px base, as elements' do (WPT css-pseudo
/// `marker-content-010`; Chrome 158: `xx-large` is 26px).
#[test]
fn pseudo_keyword_font_sizes_follow_the_monospace_base() {
    let doc = load("<style>#d,#l{font:16px monospace}#d::before{content:'x';font-size:xx-large}\
        #l::marker{font-size:xx-large}#e{font-size:xx-large;font-family:monospace}</style>\
        <div id=d>y</div><ol><li id=l>y</ol><span id=e>z</span>");
    use crate::types::CssLength;
    let before = node(&doc, "d").style.before_style.clone().unwrap();
    assert_eq!(before.font.font_size, CssLength::Px(26.0));
    assert_eq!(node(&doc, "e").style.font.font_size, CssLength::Px(26.0));
    let marker_style = node(&doc, "l").style.marker_style.clone().unwrap();
    assert_eq!(marker_style.font.font_size, CssLength::Px(26.0));
}

/// marker-paint r7: an inside disc ahead of a block child sits on its own
/// line in an anonymous block and centres in that line, not in the item's
/// own line height (WPT css-pseudo `marker-line-height`: `::marker
/// { line-height: 3 }` makes the 20px marker's line 60px).
#[test]
fn an_inside_disc_before_a_block_centres_in_its_own_line() {
    let doc = load("<style>li::marker{line-height:3}</style>\
        <ul style='list-style-position:inside'><li id=a><div>x</div></ul>");
    let item = node(&doc, "a");
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let ys: Vec<f32> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::ListMarker { marker_type: 0, y, .. } => Some(*y),
        _ => None,
    }).collect();
    assert_eq!(ys.len(), 1, "{ys:?}");
    assert!((ys[0] - (item.layout.border_rect.y + 30.0)).abs() < 1.0, "disc centre {} in a 60px line at {}",
        ys[0], item.layout.border_rect.y);
}
