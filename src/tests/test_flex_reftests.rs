//! Flex layout fixes found by the WPT css-flexbox reftest probe
//! (2026-10-29). Offsets are Chrome 154's unless a test says otherwise.

fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "file:///", 800.0, 600.0);
    for _ in 0..200 {
        let changed = doc.poll_pending_images();
        if changed { r.layout_engine().layout(&mut doc, 800.0); }
        if doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0 && !changed { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    doc
}

/// Border box `(x, y, w, h)` of `#id`.
fn rect(doc: &crate::types::Document, id: &str) -> (f32, f32, f32, f32) {
    let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    (b.x, b.y, b.w, b.h)
}

/// WPT `flex-wrap-005`: a wrapping column's line is as wide as its items'
/// hypothetical cross sizes, which are clamped by `max-width`, so a
/// `max-width: 50%` item (max-content 250px) makes a 100px line and
/// `align-self: center` leaves it at the line start.
#[test]
fn wrapping_column_hypothetical_cross_size_honours_max_width() {
    let doc = load("<body style=margin:0><div style='display:flex;flex-direction:column;flex-wrap:wrap;\
        width:200px;height:100px;align-content:flex-start'>\
        <div id=a style='height:100px;max-width:50%;align-self:center'>\
        <div style='width:250px;display:inline-block'></div></div></div>");
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 100.0, 100.0));
}

/// WPT `flexbox-flex-wrap-flexing-002`: a wrapping column with an
/// indefinite height breaks its lines against `max-height`; the first line's
/// item then grows to the container's 100px.
#[test]
fn wrapping_column_breaks_lines_against_max_height() {
    let doc = load("<body style=margin:0><div style='display:flex;flex-direction:column;flex-wrap:wrap;\
        max-height:100px;width:100px'>\
        <div id=a style='width:50px;height:50px;flex-grow:1'></div>\
        <div id=b style='width:50px;height:100px'></div></div>");
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 50.0, 100.0));
    assert_eq!(rect(&doc, "b"), (50.0, 0.0, 50.0, 100.0));
}

/// WPT `aspect-ratio-intrinsic-size-001/003/008/010/013`: a stretched item
/// in a single-line row with a definite height has a definite height, so
/// its `aspect-ratio` (or a `height:100%` canvas inside it) transfers that
/// height into the container's max-content and min-content widths.
#[test]
fn stretched_row_items_transfer_definite_height_into_container_intrinsic_width() {
    let doc = load("<body style=margin:0>\
        <div id=a style='display:inline-flex;height:100px'><div><canvas width=10 height=10 style='height:100%'></canvas></div></div><br>\
        <div id=b style='display:inline-flex;height:100px'><div style='aspect-ratio:1/1'></div></div><br>\
        <div id=c style='display:inline-flex;height:100px'><div style='padding:3px;border:7px solid;margin:10px;aspect-ratio:1/1'></div></div><br>\
        <div id=d style='display:inline-flex;height:100px'><div style='box-sizing:border-box;padding:3px;border:7px solid;margin:10px;aspect-ratio:2/1'></div></div><br>\
        <div id=e style='height:100px;width:min-content'><div style='display:flex;height:100%'>\
        <div style='width:30px'></div><div style='aspect-ratio:1/1'></div></div></div>\
        <div id=f style='display:inline-flex;height:100px;align-items:center'><div style='aspect-ratio:1/1'></div></div>");
    assert_eq!(rect(&doc, "a").2, 100.0);
    assert_eq!(rect(&doc, "b").2, 100.0);
    assert_eq!(rect(&doc, "c").2, 100.0);
    // Border box 80px tall, ratio 2/1 on the border box: 160 + 20 margins.
    assert_eq!(rect(&doc, "d").2, 180.0);
    assert_eq!(rect(&doc, "e").2, 130.0);
    // Not stretched: the item's height is not definite and nothing transfers.
    assert_eq!(rect(&doc, "f").2, 0.0);
}

/// Probe (ignored): lays out each file in `WC_FLEX_DUMP` (`:`-separated) at
/// 800x600 like `probe_wpt_reftests` (Ahem loaded, images and fonts awaited)
/// and prints every box's border rect.
#[test]
#[ignore]
fn probe_flex_layout_dump() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for path in std::env::var("WC_FLEX_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let path = std::path::Path::new(path);
        let mut html = std::fs::read_to_string(path).unwrap().replace("<![CDATA[", "").replace("]]>", "");
        let root = format!("file://{}/", wpt.display());
        for (from, to) in [("href=\"/", "href=\""), ("src=\"/", "src=\"")] {
            html = html.replace(from, &format!("{to}{root}"));
        }
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        let mut renderer = crate::Renderer::from_font_system(fonts);
        let base = format!("file://{}/", path.parent().unwrap().display());
        let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
        for _ in 0..200 {
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
            let changed = doc.poll_pending_images() | fonts;
            if changed { renderer.layout_engine().layout(&mut doc, 800.0); }
            if !changed && idle && !renderer.layout_engine().has_pending_fonts() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // `WC_FLEX_DYN="id|property|value;..."`: style edits applied after
        // the first layout, then laid out incrementally (dynamic tests).
        for edit in std::env::var("WC_FLEX_DYN").unwrap_or_default().split(';').filter(|e| !e.is_empty()) {
            let mut parts = edit.splitn(3, '|');
            let (Some(id), Some(prop), Some(value)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if let Some(node) = doc.get_element_by_id(id) { doc.set_style_property(node, prop, value); }
            renderer.layout_engine().layout(&mut doc, 800.0);
        }
        eprintln!("FILE {}", path.display());
        fn dump(node: &crate::types::WebCore, depth: usize) {
            if node.is_text_node() && node.text.trim().is_empty() { return; }
            if matches!(node.tag.as_str(), "head" | "#comment" | "script" | "style") { return; }
            let id = node.attributes.get("id").map(|c| format!("#{c}")).unwrap_or_default();
            let class = node.attributes.get("class").map(|c| format!(".{c}")).unwrap_or_default();
            let r = node.layout.border_rect;
            eprintln!("{}{}{}{} {:?} b=({:.2},{:.2} {:.2}x{:.2}) {:?}", "  ".repeat(depth), node.tag,
                id, class, node.used_display(), r.x, r.y, r.w, r.h,
                node.text.trim().chars().take(20).collect::<String>());
            for child in &node.children { dump(child, depth + 1); }
        }
        dump(&doc.root, 0);
    }
}

/// WPT `flexbox-safe-overflow-position-002..005`: an overflowing `safe`
/// subject aligns to `start`, the writing-mode edge, so `row-reverse`,
/// `column-reverse` and `wrap-reverse` all overflow towards the right or
/// bottom (css-align-3 §4.4).
#[test]
fn safe_overflow_aligns_to_writing_mode_start() {
    let flex = |id: &str, extra: &str| format!("<div style='display:flex;width:90px;height:90px;\
        align-content:safe flex-start;justify-content:safe flex-start;{extra}'>\
        <div id={id} style='flex:0 0 100px;width:100px;height:100px'></div></div>");
    let doc = load(&format!("<body style=margin:0>{}{}{}{}{}",
        flex("a", "flex-wrap:wrap-reverse"), flex("b", "flex-flow:row-reverse"),
        flex("c", "flex-flow:column-reverse"),
        flex("d", "flex-flow:wrap-reverse;writing-mode:vertical-lr;inline-size:90px;block-size:90px"),
        flex("e", "align-items:safe flex-end")));
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "b"), (0.0, 90.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "c"), (0.0, 180.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "d"), (0.0, 270.0, 100.0, 100.0));
    assert_eq!(rect(&doc, "e"), (0.0, 360.0, 100.0, 100.0));
}

/// A relatively positioned flex item resolves a percentage `top` against
/// the container's definite height and treats it as `auto` without one;
/// `right` wins over `left` in an rtl container (CSS 2.1 §9.3.2, §9.4.3).
#[test]
fn flex_item_relative_offsets_use_the_container_height() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;width:400px;height:200px'><div id=a style='position:relative;top:10%;width:10px;height:10px'></div></div>\
        <div style='display:flex;width:400px'><div id=b style='position:relative;top:10%;width:10px;height:10px'></div></div>\
        <div style='display:flex;width:400px;direction:rtl'><div id=c style='position:relative;left:10px;right:20px;width:10px;height:10px'></div></div>");
    assert_eq!(rect(&doc, "a").1, 20.0);
    assert_eq!(rect(&doc, "b").1, 200.0);
    assert_eq!(rect(&doc, "c").0, 370.0);
}

/// WPT `flexbox-min-width-auto-002a/c` and `flex-minimum-width-flex-items-013`:
/// an image's content size suggestion is its width at a definite height
/// (its own, or the stretched height of a definite single-line row) through
/// its natural ratio, even when `width` or `flex-basis` is set.
#[test]
fn image_automatic_minimum_uses_definite_height_whatever_its_width() {
    let support = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/css/css-flexbox/support");
    if !support.join("solidblue.png").exists() { return; }
    let src = |name: &str| format!("file://{}", support.join(name).display());
    // An image with both `width` and `height` does not relayout when it
    // loads (`element_image_intrinsic_size_controls_layout`), although its
    // automatic minimum depends on its ratio; lay the loaded page out again.
    let mut r = crate::Renderer::new();
    let mut doc = load(&format!("<body style=margin:0>\
        <div style='display:flex;width:0'><img id=a style='width:100px;height:30px' src='{blue}'></div>\
        <div style='display:flex;width:0'><img id=b style='flex-basis:100px;height:30px' src='{blue}'></div>\
        <div style='display:flex;width:0'><img id=c style='flex-basis:10px;height:30px' src='{blue}'></div>\
        <div style='display:flex;width:0;height:50px'><img id=d style='width:999px' src='{green}'></div>\
        <div style='display:flex;width:100px'><img id=e style='width:100%;flex:0 0 10px' src='{square}'></div>",
        blue = src("solidblue.png"), green = src("300x150-green.png"), square = src("100x100-green.png")));
    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "a").2, 30.0);
    assert_eq!(rect(&doc, "b").2, 30.0);
    assert_eq!(rect(&doc, "c").2, 30.0);
    assert_eq!(rect(&doc, "d"), (0.0, 90.0, 100.0, 50.0));
    // WPT `flex-aspect-ratio-img-row-017`: a percentage width keeps the
    // natural width as the content size suggestion.
    assert_eq!(rect(&doc, "e").2, 100.0);
}

/// WPT `gap-collapse` and `flexbox-collapsed-item-horiz-001`: a
/// `visibility: collapse` item takes no main space and no gaps, but holds
/// its line's cross size open as a strut (Flexbox §4.4).
#[test]
fn collapsed_items_are_cross_size_struts_without_main_space_or_gaps() {
    let doc = load("<body style=margin:0><style>.g>div{width:50px;height:50px}.c{visibility:collapse}</style>\
        <div class=g style='display:flex;gap:50px'><div id=a></div><div class=c></div><div id=b></div><div id=c></div></div>\
        <div id=w class=g style='display:flex;gap:50px;width:max-content'><div class=c></div><div></div><div></div></div>\
        <div id=s style='display:flex;float:left'><div class=c style='width:20px;height:40px'></div><div id=t style='width:20px;height:10px'></div></div>");
    assert_eq!(rect(&doc, "a").0, 0.0);
    assert_eq!(rect(&doc, "b").0, 100.0);
    assert_eq!(rect(&doc, "c").0, 200.0);
    assert_eq!(rect(&doc, "w").2, 150.0);
    assert_eq!(rect(&doc, "s").2, 20.0);
    assert_eq!(rect(&doc, "s").3, 40.0);
    assert_eq!(rect(&doc, "t").0, 0.0);
}

/// WPT `flexbox-justify-content-vert-001a`: `justify-content: left | right`
/// behave as `start` when the main axis is not the inline axis, so a
/// horizontal-tb column packs both at the top, and a `column-reverse` one
/// too (start is the writing-mode edge, not flex-start) (css-align-3 §6.1).
#[test]
fn physical_justify_content_in_a_column_is_start() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;flex-direction:column;height:200px;justify-content:right'><div id=a style='height:10px'></div></div>\
        <div style='display:flex;flex-direction:column;height:200px;justify-content:left'><div id=b style='height:10px'></div></div>\
        <div style='display:flex;flex-direction:column-reverse;height:200px;justify-content:right'><div id=c style='height:10px'></div></div>\
        <div style='display:flex;width:200px;justify-content:right'><div id=d style='width:10px;height:10px'></div></div>\
        <div style='display:flex;flex-direction:column;width:200px;writing-mode:sideways-lr;justify-content:right'><div id=e style='width:10px;height:10px'></div></div>");
    assert_eq!(rect(&doc, "a").1, 0.0);
    // A `sideways-lr` column has a horizontal main axis, so `right` stays
    // physical (WPT `justify-content-sideways-001`).
    assert_eq!(rect(&doc, "e").0, 190.0);
    assert_eq!(rect(&doc, "b").1, 200.0);
    assert_eq!(rect(&doc, "c").1, 400.0);
    assert_eq!(rect(&doc, "d").0, 190.0);
}

/// WPT `flexbox-align-self-vert-001`: a baseline-aligned horizontal-tb item
/// in a horizontal column synthesizes its baseline from its start edge and
/// keeps its fit-content width instead of stretching.
#[test]
fn column_baseline_items_are_fit_content_at_the_start_edge() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;flex-direction:column;width:200px;align-items:center'>\
        <div id=a style='align-self:baseline'><div style='width:30px;height:10px'></div></div>\
        <div id=b style='align-self:baseline'><div style='width:60px;height:10px'></div></div></div>\
        <div style='display:flex;flex-direction:column;width:200px;direction:rtl;align-items:baseline'>\
        <div id=c><div style='width:30px;height:10px'></div></div></div>");
    assert_eq!(rect(&doc, "a"), (0.0, 0.0, 30.0, 10.0));
    assert_eq!(rect(&doc, "b"), (0.0, 10.0, 60.0, 10.0));
    assert_eq!(rect(&doc, "c"), (170.0, 20.0, 30.0, 10.0));
}

/// WPT `flexbox-align-self-baseline-horiz-002`: an item with an `auto`
/// cross margin leaves the baseline-sharing group and its margin takes the
/// free space (Flexbox §8.1, §8.3).
#[test]
fn auto_cross_margins_override_baseline_alignment() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;align-items:baseline;width:100px;height:40px'>\
        <div id=a style='margin-top:auto;height:20px;flex:1'>a</div><div id=b style='font-size:30px'>b</div></div>");
    assert_eq!(rect(&doc, "a").1, 20.0);
    assert_eq!(rect(&doc, "b").1, 0.0);
}

/// WPT `percentage-max-height-001`: a column item's percentage `max-height`
/// resolves against the container's definite height (it was resolved
/// against zero) and is `none` against an indefinite one.
#[test]
fn column_item_percentage_max_height_uses_the_container_height() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;flex-direction:column;height:100px;width:100px'>\
        <div id=a style='height:150px;max-height:50%;min-height:0'></div></div>\
        <div style='display:flex;flex-direction:column;width:100px'>\
        <div id=b style='height:150px;max-height:50%;min-height:0'></div></div>\
        <div style='display:flex;flex-direction:column;height:100px;width:100px'>\
        <div id=c style='height:10px;min-height:30%'></div></div>");
    assert_eq!(rect(&doc, "a").3, 50.0);
    assert_eq!(rect(&doc, "b").3, 150.0);
    assert!((rect(&doc, "c").3 - 30.0).abs() < 0.01);
}

/// WPT `flex-aspect-ratio-img-row-007`: an image's flex base size is its
/// natural width; its own `min-width` clamps only the hypothetical size, so
/// free space is shared from the 1px base and the image ends 100px wide.
#[test]
fn image_flex_base_size_ignores_its_own_width_limits() {
    let support = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/css/css-flexbox/support");
    if !support.join("1x1-green.png").exists() { return; }
    let src = |name: &str| format!("file://{}", support.join(name).display());
    let doc = load(&format!("<body style=margin:0>\
        <div style='display:flex;width:200px'><img id=a style='min-width:100px;flex:1 0 auto' src='{one}'><div style='flex:1 0 1px'></div></div>\
        <div style='display:flex;width:200px'><img id=b style='max-width:50px;flex:1 0 auto' src='{hundred}'><div style='flex:1 0 1px'></div></div>",
        one = src("1x1-green.png"), hundred = src("100x100-green.png")));
    assert_eq!((rect(&doc, "a").2, rect(&doc, "a").3), (100.0, 100.0));
    assert_eq!((rect(&doc, "b").2, rect(&doc, "b").3), (50.0, 50.0));
}

/// WPT `flexbox-flex-basis-content-002a/b`: with `flex-basis: content` a
/// stretched replaced item in a single-line column takes its base size from
/// its stretched width through its ratio (Flexbox §9.2 step 3B), even with
/// a specified `height` (Chrome 154: 60x4 for a 300x20 canvas).
#[test]
fn content_basis_replaced_item_in_column_transfers_its_stretched_width() {
    let doc = load("<body style=margin:0>\
        <div style='display:flex;flex-direction:column;width:60px;height:200px'>\
        <canvas id=a height=20 style='flex-basis:content;flex-shrink:0;min-height:0'></canvas>\
        <canvas id=b height=20 style='flex-basis:content;flex-shrink:0;min-height:0;height:50px'></canvas></div>");
    assert_eq!(rect(&doc, "a").3, 4.0);
    assert_eq!(rect(&doc, "b").3, 4.0);
}

/// WPT `flex-minimum-height-flex-items-023`: `min-height: min-content` on an
/// image stretched to a single-line column's 100px width is the content
/// height through its 2:1 ratio, 50px, not its natural 150px.
#[test]
fn stretched_column_image_min_content_height_uses_its_stretched_width() {
    let support = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/css/css-flexbox/support");
    if !support.join("300x150-green.png").exists() { return; }
    let doc = load(&format!("<body style=margin:0><div style='display:flex;flex-direction:column;width:100px;height:0'>\
        <img id=i src='file://{}' style='min-height:min-content;height:100px'></div>",
        support.join("300x150-green.png").display()));
    assert_eq!(rect(&doc, "i"), (0.0, 0.0, 100.0, 50.0));
}

/// WPT `image-nested-within-definite-column-flexbox`: a 1x1 image under
/// `min-height: 100%` of a 100px block is 100px wide, and so is the
/// `width: min-content` column container around it; likewise in plain blocks.
#[test]
fn percentage_min_height_images_size_min_content_containers() {
    let img = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='1px' height='1px'></svg>";
    let doc = load(&format!("<body style=margin:0>\
        <div id=a style='height:100px;width:min-content;display:flex;flex-direction:column'>\
        <div style='height:100%'><img style='min-height:100%' src=\"{img}\"></div></div>\
        <div id=b style='height:100px;width:min-content'><img style='min-height:100%' src=\"{img}\"></div>"));
    assert_eq!(rect(&doc, "a").2, 100.0);
    assert_eq!(rect(&doc, "b").2, 100.0);
}
