//! css-position-3 / CSS 2.1 §9.3 and §10 positioning: relative offsets,
//! table-part offsets and absolutely positioned boxes.

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    r.load_html_with_base(html, "", 800.0, 600.0)
}

/// WPT `css-position/position-relative-006/007/008/010/011/013` (Chrome
/// 154): a percentage `top` resolves against the containing block's height
/// only when it is definite, otherwise it is `auto`; table rows and cells
/// use their row group's and row's specified height.
#[test]
fn relative_percentage_top_needs_a_definite_containing_height() {
    let html = "<!doctype html><style>body{margin:0}table{border-spacing:0}td{padding:0}\
        .sq{width:100px;height:100px}</style>\
        <div style='width:100px;min-height:100px'><div id=a class=sq style='position:relative;top:-10000%'></div></div>\
        <div style='width:100px;min-height:100px'><div id=b class=sq style='position:relative;top:calc(10px + 10%)'></div></div>\
        <div style='width:100px;height:100px'><div id=c class=sq style='position:relative;top:50%'></div></div>\
        <table id=t1><tbody><tr id=r1 style='position:relative;top:100%'><td><div class=sq></div></td></tr></tbody></table>\
        <table id=t2><tbody style='height:10px'><tr id=r2 style='position:relative;top:100%'><td><div class=sq></div></td></tr></tbody></table>\
        <table id=t3><tbody><tr style='height:10px'><td id=c3 style='position:relative;top:100%'><div class=sq></div></td></tr></tbody></table>";
    let doc = load(html);
    assert_eq!(rect(&doc, "a").y, 0.0);
    assert_eq!(rect(&doc, "b").y, 100.0);
    assert_eq!(rect(&doc, "c").y, 250.0);
    assert_eq!(rect(&doc, "r1").y, rect(&doc, "t1").y);
    assert_eq!(rect(&doc, "r2").y - rect(&doc, "t2").y, 10.0);
    assert_eq!(rect(&doc, "c3").y - rect(&doc, "t3").y, 10.0);
}

/// WPT `css-position/position-relative-table-{tbody,thead,tfoot}-{left,top}`:
/// a relatively positioned row group moves with its rows and cells.
#[test]
fn relative_row_groups_move_their_rows_and_cells() {
    let html = "<!doctype html><style>body{margin:0}table{border-collapse:collapse}td{padding:0}\
        td>div{width:50px;height:50px}</style>\
        <table><tbody style='position:relative;left:100px;top:20px'><tr><td id=cell><div></div></td></tr></tbody></table>";
    let doc = load(html);
    let cell = rect(&doc, "cell");
    assert_eq!((cell.x, cell.y), (100.0, 20.0), "{cell:?}");
}

/// CSS 2.1 §9.4.3: over-constrained `left`/`right` keep `right` in a
/// right-to-left block (WPT CSS2 `position-relative-010`, `relpos-calcs-006`).
#[test]
fn relative_right_wins_in_right_to_left() {
    let doc = load("<!doctype html><style>body{margin:0}</style><div style='direction:rtl;width:200px'>\
        <div id=a style='position:relative;left:50px;right:30px;width:100px;height:10px'></div></div>");
    assert_eq!(rect(&doc, "a").x, 70.0);
    // The containing block's direction decides, not the box's (Chrome 154;
    // WPT CSS2 `relpos-calcs-005`).
    let doc = load("<!doctype html><style>body{margin:0}div div{position:relative;left:50px;right:30px;width:100px;height:10px}</style>\
        <div style='direction:rtl;width:200px'><div id=a style='direction:ltr'></div></div>\
        <div style='width:200px'><div id=b style='direction:rtl'></div></div>");
    assert_eq!((rect(&doc, "a").x, rect(&doc, "b").x), (70.0, 50.0));
}

/// WPT `static-position/inline-level-absolute-in-block-level-context-*`: an
/// originally inline abspos box between blocks sits on a hypothetical line
/// past the floats, placed by `text-align`.
#[test]
fn inline_level_abspos_between_blocks_uses_a_hypothetical_line() {
    for (align, dir, expected) in [("left", "ltr", 50.0), ("center", "ltr", 75.0), ("right", "ltr", 100.0),
        ("left", "rtl", 0.0), ("right", "rtl", 50.0)] {
        let doc = load(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div style='position:relative;width:100px;direction:{dir};text-align:{align}'><div style='height:50px'></div>\
            <div style='float:left;width:50px;height:50px'></div>\
            <div id=a style='display:inline;position:absolute;width:50px;height:50px'></div></div>"));
        let a = rect(&doc, "a");
        assert_eq!((a.x, a.y), (expected, 50.0), "{align} {dir}");
    }
}

/// A block-level abspos box after text on a line has its static position
/// below that line (WPT `static-position/htb-*`).
#[test]
fn block_level_abspos_after_line_content_starts_below_the_line() {
    let doc = load("<!doctype html><style>body{margin:0;font:16px/20px monospace}</style>\
        <div style='width:400px'>XXX<span>XX<div id=a style='position:absolute'>Y</div><br>Z</span></div>");
    assert_eq!(rect(&doc, "a").y, 20.0);
}

/// An abspos child of a table starts at the table's content edge, and an
/// abspos table is not stretched between its insets: auto margins centre
/// its fit-content size (WPT CSS2 `*-applies-to-*`,
/// `position-absolute-center-006/007`).
#[test]
fn abspos_tables_and_abspos_table_children() {
    let doc = load("<!doctype html><style>body{margin:0}</style><div style='height:40px'></div>\
        <div style='display:table'><div id=a style='position:absolute;display:table-row-group;left:5px'>\
        <div style='display:table-row'><div style='display:table-cell;width:20px;height:20px'></div></div></div></div>\
        <div style='position:relative;width:200px;height:200px'>\
        <div id=t style='display:table;position:absolute;inset:0;margin:auto'><div style='width:100px;height:100px'></div></div></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.x, a.y), (5.0, 40.0));
    let t = rect(&doc, "t");
    assert_eq!((t.x, t.y, t.w, t.h), (50.0, 90.0, 100.0, 100.0));
}

/// Abspos children of rows and row groups are laid out, starting at their
/// parent's content edge (Chrome 154: a 30px abspos cell in a row at the
/// table's top-left; WPT CSS2 `*-applies-to-007`).
#[test]
fn abspos_children_of_table_rows_are_laid_out() {
    let doc = load("<!doctype html><style>body{margin:0}</style><div style='height:40px'></div>\
        <div style='display:table;border:3px solid;padding:7px'><div style='display:table-row'>\
        <div id=c style='display:table-cell;width:30px;height:30px;position:absolute'></div>\
        <div style='display:table-cell;width:10px;height:10px'></div></div></div>");
    let c = rect(&doc, "c");
    assert_eq!((c.x, c.y, c.w, c.h), (10.0, 50.0, 30.0, 30.0));
}

/// An abspos box's font-relative edges (`ex`) use its font's metrics, like
/// an in-flow box's (WPT CSS2 `top-091/092`, Ahem `6ex` margins).
#[test]
fn abspos_ex_margins_use_font_metrics() {
    let doc = load("<!doctype html><style>body{margin:0;font:20px/1 serif}div{margin-top:6ex;height:1px}</style>\
        <div id=a></div><div id=b style='position:absolute'></div>");
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    assert_eq!(b.y - (a.y + a.h), a.y, "in-flow {a:?} abspos {b:?}");
}

/// CSS 2.1 §10.1: a positioned root element is placed by its insets in the
/// initial containing block (WPT CSS2 `abspos-containing-block-initial-*`).
#[test]
fn positioned_root_element_uses_its_insets() {
    let doc = load("<!doctype html><html id=r style='position:absolute;left:100px;top:100px;width:100px;height:100px'><body></body></html>");
    let r = rect(&doc, "r");
    assert_eq!((r.x, r.y), (100.0, 100.0));
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base("<!doctype html><html id=r style='position:relative;left:30px;top:20px'>\
        <body style='margin:0'><div id=d style='height:10px'></div></body></html>", "", 800.0, 600.0);
    assert_eq!((rect(&doc, "r").x, rect(&doc, "r").y), (30.0, 20.0));
    // A later layout pass must not shift the root again.
    let d = doc.get_element_by_id("d").unwrap();
    doc.set_style_property(d, "height", "20px");
    doc.update_computed_style(renderer.layout_engine());
    renderer.layout_engine().layout(&mut doc, 800.0);
    renderer.layout_engine().layout(&mut doc, 800.0);
    let (r, d) = (rect(&doc, "r"), rect(&doc, "d"));
    assert_eq!((r.x, r.y, d.x, d.y, d.h), (30.0, 20.0, 30.0, 20.0, 20.0));
}

/// CSS 2.1 §10.1 item 4: a split relatively positioned inline gives its
/// abspos children the rectangle from its first fragment's start to its last
/// fragment's end (Chrome 154; WPT `position-absolute-in-inline-005/006`).
#[test]
fn split_inline_containing_block_runs_from_first_start_to_last_end() {
    for (dir, expected_x) in [("ltr", 40.0), ("rtl", 60.0)] {
        let doc = load(&format!("<!doctype html><style>body{{margin:0;font:20px/20px monospace}}</style>\
            <div style='width:160px;direction:{dir}'><span id=a style='display:inline-block;width:40px'></span>\
            <span style='position:relative'><span style='display:inline-block;width:80px'></span><br>\
            <span style='display:inline-block;width:100px'></span>\
            <div id=cb style='position:absolute;inset:0'></div></span></div>"));
        let cb = rect(&doc, "cb");
        // From the first fragment's content-area top to the last one's bottom.
        assert!(cb.y < 0.0 && cb.y + cb.h > 40.0, "{dir} {cb:?}");
        // ltr: the first fragment starts at 40 and the last ends at 100;
        // rtl: the last fragment's left is 60 and the first's right is 120.
        assert_eq!((cb.x, cb.w), (expected_x, 60.0), "{dir} {cb:?}");
    }
}

/// Probe (ignored): lays out each file in `WC_POS_DUMP` (`:`-separated) at
/// 800x600 like `probe_wpt_reftests` (Ahem loaded) and prints every box's
/// border rect and the root's scroll extents.
/// CSS 2.1 §9.3.2: an `em` inset computes to an absolute length, so
/// `inherit` takes the parent's pixels, not its `em` against the child's
/// font (WPT CSS2 `inherit-static-offset-003`).
#[test]
fn inherited_em_insets_use_the_parent_font() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div style='font-size:16px;left:3.125em;top:calc(1em + 2px);width:100px;height:100px'>\
        <div id=a style='font-size:100px;position:relative;left:inherit;top:inherit;width:50px;height:50px'></div></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.x, a.y), (50.0, 18.0), "{a:?}");
}

/// A relatively positioned cell of a vertical table: a percentage `top`
/// needs its row's definite height, and is `auto` without one.
#[test]
fn vertical_table_relative_percentage_top_needs_a_definite_row_height() {
    let html = "<!doctype html><style>body{margin:0}table{border-spacing:0;writing-mode:vertical-lr}td{padding:0}\
        td>div{width:20px;height:20px}</style>\
        <table id=t1><tr><td id=c1 style='position:relative;top:50%'><div></div></td></tr></table>";
    let doc = load(html);
    assert_eq!(rect(&doc, "c1").y, rect(&doc, "t1").y);
}

/// A `bottom:0` box under a `<body>` that a child's top margin collapsed
/// through stays at the viewport bottom; the body moved, so its retained
/// extents (and the root's) must not count the box 8px lower (WPT CSS2
/// `positioning/bottom-applies-to-*`, which showed a scrollbar).
#[test]
fn stationary_abspos_does_not_leave_stale_ancestor_extents() {
    for wrapper in ["div", "div style='display:table'"] {
        let doc = load(&format!("<!doctype html><style>body{{margin:8px}}</style><p>x</p>\
            <{wrapper}><div id=a style='position:absolute;bottom:0;width:100px;height:100px'></div></div>"));
        assert_eq!(rect(&doc, "a").y, 500.0);
        assert_eq!(doc.root.layout.scroll_height, 600.0, "{wrapper}");
    }
}

/// CSS 2.1 §10.3.7: in a right-to-left block, an abspos box with both
/// horizontal insets `auto` sits at the parent's right content edge, not
/// the containing block's (WPT CSS2 `absolute-non-replaced-width-021`).
#[test]
fn rtl_block_static_position_is_the_parent_right_content_edge() {
    let doc = load("<!doctype html><style>body{margin:8px;direction:rtl}</style>\
        <div id=a style='position:absolute;width:100px;height:10px'></div>");
    assert_eq!(rect(&doc, "a").right(), 792.0);
}

/// A block-level abspos box that drops below the first line starts at the
/// line-start edge, without that line's `text-indent` (WPT
/// `static-position/htb-ltr-ltr`, `.indent` rows).
#[test]
fn block_level_abspos_below_first_line_ignores_text_indent() {
    let doc = load("<!doctype html><style>body{margin:0}#c{font:16px/1 monospace;width:400px;text-indent:20px}\
        *{text-indent:initial}</style><div id=c>XXX<span>XX<div id=a style='position:absolute'>X</div></span></div>");
    let a = rect(&doc, "a");
    assert_eq!((a.x, a.y), (0.0, 16.0), "{a:?}");
}

/// css-overflow-3: an abspos child whose containing block is outside a
/// scroll container adds nothing to its scrollable overflow (WPT CSS2
/// `positioning/abspos-overflow-001`); a positioned scroller keeps it.
#[test]
fn abspos_outside_the_scroller_containing_block_is_not_its_overflow() {
    for (position, expected) in [("static", 100.0), ("relative", 300.0)] {
        let doc = load(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div id=s style='position:{position};width:100px;height:100px;overflow:hidden'>\
            <div style='position:absolute;top:0;left:0;width:300px;height:10px'></div></div>"));
        let node = doc.get_node(doc.get_element_by_id("s").unwrap()).unwrap();
        assert_eq!(node.layout.scroll_width, expected, "{position}");
    }
}

/// css-images-3 §5.1 with CSS 2.1 §10.3.2/§10.6.2: an SVG image with one
/// natural length and a viewBox ratio derives the other from the ratio, and
/// a ratio-only one fills the line's width (WPT CSS2
/// `visudet/replaced-elements-all-auto`, Chrome 154).
#[test]
fn svg_images_with_a_viewbox_ratio_and_one_or_no_natural_length() {
    let svg = |attrs: &str| format!("data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/svg%22%20\
        viewBox=%220%200%201000%20500%22%20{attrs}/%3E");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}div{{width:200px}}img{{display:block}}</style><div>\
        <img id=h src='{}'><img id=w src='{}'><img id=r src='{}'><img id=m style='max-height:20px' src='{}'></div>",
        svg("height=%2225%22"), svg("width=%2250%22"), svg(""), svg("")), 800.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while ["h", "w", "r", "m"].iter().any(|id|
        doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().svg_document.is_none())
    {
        doc.poll_pending_images();
        assert!(std::time::Instant::now() < deadline, "SVG never decoded");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    renderer.layout_engine().layout(&mut doc, 800.0);
    let size = |id: &str| { let r = rect(&doc, id); (r.w, r.h) };
    assert_eq!(size("h"), (50.0, 25.0));
    assert_eq!(size("w"), (50.0, 25.0));
    assert_eq!(size("r"), (200.0, 100.0));
    assert_eq!(size("m"), (40.0, 20.0));
}

#[test]
#[ignore]
fn probe_position_layout_dump() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for path in std::env::var("WC_POS_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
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
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
            let changed = doc.poll_pending_images() | fonts;
            if changed { renderer.layout_engine().layout(&mut doc, 800.0); }
            if !changed && !renderer.layout_engine().has_pending_fonts() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        fn dump(node: &crate::types::WebCore, depth: usize) {
            if node.is_text_node() && node.text.trim().is_empty() { return; }
            if matches!(node.tag.as_str(), "head" | "#comment") { return; }
            let id = node.attributes.get("id").map(|c| format!("#{c}")).unwrap_or_default();
            let class = node.attributes.get("class").map(|c| format!(".{c}")).unwrap_or_default();
            let r = node.layout.border_rect;
            eprintln!("{}{}{}{} {:?} {:?} b=({:.2},{:.2} {:.2}x{:.2}) scroll={:.1}x{:.1} {:?} frags={:?}", "  ".repeat(depth), node.tag,
                id, class, node.used_display(), node.style.box_.position, r.x, r.y, r.w, r.h,
                node.layout.scroll_width, node.layout.scroll_height, node.text.trim().chars().take(20).collect::<String>(),
                node.layout.box_fragments.iter().map(|f| (f.x, f.y, f.w, f.h)).collect::<Vec<_>>());
            for child in &node.children { dump(child, depth + 1); }
        }
        eprintln!("FILE {}", path.display());
        dump(&doc.root, 0);
    }
}

/// CSS 2.1 §10.3.7/§10.6.4: with both insets set, a width capped by
/// `max-width` (or a replaced box's own size) leaves room that auto margins
/// share; a percentage height against an empty positioned block is 0px
/// (WPT CSS2 `absolute-non-replaced-width-025`, `absolute-replaced-height-007/036`).
#[test]
fn abspos_auto_margins_absorb_capped_sizes_and_zero_containing_heights_are_definite() {
    let html = "<!doctype html><style>body{margin:0}</style>\
        <div style='position:relative;width:300px;height:200px'>\
        <div id=a style='position:absolute;left:0;right:0;max-width:100px;margin:0 auto;height:10px'></div>\
        <div id=b style='position:absolute;top:0;bottom:0;max-height:40px;margin:auto 0;width:10px'></div></div>\
        <div style='position:relative'><div id=c style='position:absolute;height:50%;width:10px'></div></div>";
    let doc = load(html);
    assert_eq!(rect(&doc, "a").x, 100.0);
    assert_eq!(rect(&doc, "b").y, 80.0);
    assert_eq!(rect(&doc, "c").h, 0.0);
}

/// css-text-3 §4.1.2: an inline box's start padding is not content, so a
/// collapsible space after it at the start of the paragraph is removed
/// (WPT CSS2 `abspos/hypothetical-inline-alone-on-second-line`).
#[test]
fn line_start_space_after_a_padded_inline_start_is_removed() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div><span style='padding-left:100px'>\n  <span id=t>X</span></span></div>");
    assert_eq!(rect(&doc, "t").x, 100.0);
}

/// An inline ratio-only SVG image with horizontal padding still fills the
/// line before its border-box `max-width` applies; the shrink-to-fit pass
/// used to collapse it to its padding (WPT css-ui `box-sizing-017`: 70×70).
#[test]
fn inline_ratio_only_svg_image_with_horizontal_padding_keeps_its_width() {
    let svg = "data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/svg%22%20\
        viewBox=%220%200%20100%20100%22/%3E";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}div{{width:200px}}\
        img{{box-sizing:border-box;padding-right:30px}}</style><div>\
        <img id=m style='max-width:100px' src='{svg}'><img id=f src='{svg}'></div>"), 800.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while ["m", "f"].iter().any(|id|
        doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().svg_document.is_none())
    {
        doc.poll_pending_images();
        assert!(std::time::Instant::now() < deadline, "SVG never decoded");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    renderer.layout_engine().layout(&mut doc, 800.0);
    let content = |id: &str| {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        (node.layout.content_rect.w, node.layout.content_rect.h)
    };
    assert_eq!(content("m"), (70.0, 70.0));
    assert!(content("f").0 > 0.0 && content("f").0 == content("f").1, "{:?}", content("f"));
}

/// CSS 2.1 §9.2.1.1 / §10.1 item 4: a relatively positioned inline split by
/// a block starts on the line before that block even when it holds nothing
/// there, so its out-of-flow descendants' containing block starts on that
/// line (WPT css-position `position-absolute-in-inline-003`).
#[test]
fn split_inline_containing_block_starts_with_its_empty_first_fragment() {
    let doc = load("<!doctype html><style>body{margin:0}#c{font:20px/20px monospace;width:100px}\
        .abs{position:absolute;top:0;width:10px;height:10px}</style>\
        <div id=c><div style='height:60px'></div>B <span style='position:relative'><div></div>AA<div id=a class=abs></div></span></div>");
    // The empty fragment's content area is on the "B" line (60..80), not
    // the "AA" line below it.
    let y = rect(&doc, "a").y;
    assert!((55.0..65.0).contains(&y), "{y}");
}

/// A relative offset moves a box without changing its table cell's content
/// height, so `vertical-align: middle` does not take half of it back (WPT
/// css-position `position-relative-011..013`).
#[test]
fn relative_offsets_do_not_change_a_cells_middle_alignment() {
    let doc = load("<!doctype html><style>body{margin:0}table{border-spacing:0}td{padding:0}</style>\
        <table><tr><td><div id=a style='position:relative;top:-10px;width:100px;height:100px'></div>\
        <div style='position:absolute;top:0;height:500px;width:1px'></div></td></tr></table>");
    assert_eq!(rect(&doc, "a").y, -10.0);
}

/// css-align-3 abspos sizing (csswg-drafts#4659): a box centred in its
/// static-position rectangle sizes against twice the distance from that
/// rectangle's centre to the nearer containing-block edge (WPT css-position
/// `position-absolute-center-001`).
#[test]
fn abspos_centred_in_a_flex_static_rectangle_sizes_against_the_nearer_edge() {
    let doc = load("<!doctype html><style>body{margin:0}span{display:inline-block;width:40px;height:10px}</style>\
        <div style='position:relative;width:100px;height:100px;display:flex'>\
        <div style='flex-grow:1;margin:10px;height:100px;display:flex;justify-content:center'>\
        <div id=a style='position:absolute;top:0;height:100px'><span id=s1></span> <span id=s2></span></div></div>\
        <div style='flex-grow:1;height:100px'></div></div>");
    // 60px of available space: the two 40px boxes wrap. (The final
    // containing-block pass still widens the box to 100px; see the tracker.)
    let (a, s1, s2) = (rect(&doc, "a"), rect(&doc, "s1"), rect(&doc, "s2"));
    assert_eq!(a.x, 0.0, "{a:?}");
    assert!(s2.y > s1.y, "{s1:?} {s2:?}");
}

/// css-position-3 §4.1: an inline-level abspos placeholder inside an LTR run
/// of a right-to-left line takes its visual position there, and its box
/// extends rightwards from it (WPT css-position `static-position/htb-rtl-*`).
#[test]
fn inline_static_position_inside_an_opposite_bidi_run_follows_the_run() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div style='direction:rtl;width:400px;position:relative;font:16px monospace'>XXX<span>XX<div id=a style='position:absolute;display:inline'>XXXXX</div><span id=r>XXXXX</span></span></div>");
    let (a, r) = (rect(&doc, "a"), rect(&doc, "r"));
    assert!((a.x - r.x).abs() < 0.5, "{a:?} {r:?}");
}

/// CSS 2.1 §9.2.1.1 / Appendix E: the lines after a block that splits an
/// inline belong to the anonymous block box after it, so they paint after
/// that block (WPT CSS2 `block-in-inline-margins-003`: the text under the
/// block's outline).
#[test]
fn lines_after_a_split_block_paint_after_it() {
    use crate::renderer::display_list::PaintCmd;
    let doc = load("<!doctype html><style>body{margin:0}</style><div><span>before\
        <div style='height:10px;outline:4px solid purple'></div>after</span></div>");
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 800.0, 600.0);
    let outline = list.commands.iter().position(|c| matches!(c, PaintCmd::Outline { .. })).expect("outline");
    let at = |word: &str| list.commands.iter().position(|c|
        matches!(c, PaintCmd::Text { text, .. } if text.contains(word))).expect(word);
    assert!(at("before") < outline && outline < at("after"), "{outline}");
}

/// css-text-3 §4.1.3: a collapsible space ending the widest line of a
/// shrink-to-fit box hangs, so a `<br>` after it ends that line instead of
/// adding an empty one (WPT css-position
/// `position-absolute-root-element-flex`).
#[test]
fn a_br_after_a_trailing_space_stays_on_a_shrink_to_fit_line() {
    let doc = load("<!doctype html><style>body{margin:0;font:16px/20px monospace}</style>\
        <div id=f style='float:left'>\n  aaa bbb\n  <br>\n  cc\n</div>");
    assert_eq!(rect(&doc, "f").h, 40.0);
}

/// CSS 2.1 §9.4.3 / §10.1: an empty relatively positioned inline holding
/// only an abspos box still moves by its offset, and so does the containing
/// block it gives that box (WPT CSS2 `abspos-inline-008`).
#[test]
fn empty_relative_inline_offsets_its_abspos_containing_block() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div style='position:relative;left:100px;width:100px'><span style='position:relative;left:-100px'>\
        <div id=a style='position:absolute;display:inline-block;width:100px;height:100px'></div></span></div>");
    assert_eq!(rect(&doc, "a").x, 0.0);
}

/// WPT `css-position/sticky/*` with `ref-rectangle.js`: `offsetTop` and
/// `offsetLeft` include the sticky offsets of the box and its ancestors
/// (Chrome 154), both against a scroller and against the viewport.
#[test]
fn offset_top_and_left_include_sticky_offsets() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='overflow:scroll;width:200px;height:100px'>\
          <div style='width:600px;height:400px'><div style='width:100px;height:300px'></div>\
          <div id=t style='position:sticky;top:10px;left:20px;width:50px;height:50px'></div></div></div>\
        <div id=v style='position:sticky;top:200px;width:50px;height:50px'></div>\
        <div style='height:2000px'></div>", "", 800.0, 600.0);
    let (t, v, s) = (doc.get_element_by_id("t").unwrap(), doc.get_element_by_id("v").unwrap(),
        doc.get_element_by_id("s").unwrap());
    assert_eq!(doc.offset_top(t), 300.0);
    assert_eq!(doc.offset_top(v), 200.0, "pushed down to top:200px of the viewport");
    doc.element_scroll_to(s, 70.0, 280.0);
    r.layout_engine().layout(&mut doc, 800.0);
    // The scroller is not the offsetParent: the body is, at the origin.
    assert_eq!(doc.offset_top(t), 300.0, "in flow at 300, scrolled 280 needs 290: not yet stuck");
    doc.element_scroll_to(s, 70.0, 295.0);
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(doc.offset_top(t), 305.0);
    assert_eq!(doc.offset_left(t), 90.0);
}

/// WPT `css-position/sticky/position-sticky-escape-scroller-003/004`: an
/// abspos box whose containing block lies outside a scroller escapes the
/// scroller's clip and scroll offset, and so do the relatively positioned
/// and sticky boxes inside it.
#[test]
fn positioned_boxes_inside_an_escaping_abspos_box_ignore_the_scroller() {
    for inner in ["position:relative", "position:sticky;top:0"] {
        let mut r = crate::Renderer::new();
        let mut doc = r.load_html_with_base(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div id=s style='width:200px;height:100px;overflow:hidden'>\
              <div style='height:100px'></div>\
              <div style='position:absolute;height:400px'>\
                <div style='{inner};width:200px;height:100px;background:rgb(0,128,0)'></div></div>\
              <div style='height:1000px'></div></div>"), "", 800.0, 600.0);
        let s = doc.get_element_by_id("s").unwrap();
        doc.element_scroll_to(s, 0.0, 50.0);
        r.layout_engine().layout(&mut doc, 800.0);
        let mut pixmap = tiny_skia::Pixmap::new(300, 300).unwrap();
        r.render(&mut doc, &mut pixmap, 1.0);
        let px = pixmap.pixel(100, 150).unwrap();
        assert_eq!((px.red(), px.green(), px.blue()), (0, 128, 0), "{inner}: painted at its static position 100..200");
    }
}

/// WPT CSS2 `abspos/remove-block-between-inline-and-abspos`: collapsible
/// spaces that end a line are removed (css-text-3 §4.1.3), so an
/// inline-level abspos placeholder after them takes its static position
/// where they began; inside the line the space still precedes it.
#[test]
fn abspos_placeholder_after_line_end_spaces_sits_before_them() {
    let doc = load("<!doctype html><style>body{margin:0}.ib{display:inline-block;width:100px;height:20px}\
        .a{position:absolute;width:10px;height:10px}</style>\
        <div style='width:200px'><div style='height:50px'></div><div class=ib></div>\n  <span id=a class=a></span>\n</div>\
        <div style='width:400px'><div class=ib></div> <span id=b class=a></span><div class=ib></div></div>");
    assert_eq!(rect(&doc, "a").x, 100.0);
    assert!(rect(&doc, "b").x > 100.5, "a space that does not end the line still precedes the placeholder");
}

/// css-overflow-3 §2.2, WPT `css-position/sticky/position-sticky-padding-001`:
/// a scroll container's end padding follows its in-flow content only; an
/// abspos child at `top:600px` (10px tall) in a 200px box with 10px padding
/// scrolls at most 610 - 220 = 390px.
#[test]
fn abspos_scroll_extent_excludes_the_scrollers_end_padding() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='position:relative;width:300px;height:200px;padding:10px;overflow:auto;scrollbar-width:none'>\
          <div style='height:50px'></div>\
          <div style='position:absolute;top:600px;width:10px;height:10px'></div></div>\
        <div id=f style='width:300px;height:200px;padding:10px;overflow:auto;scrollbar-width:none'>\
          <div style='height:600px'></div></div>", "", 800.0, 600.0);
    let (s, f) = (doc.get_element_by_id("s").unwrap(), doc.get_element_by_id("f").unwrap());
    doc.element_scroll_to(s, 0.0, 100000.0);
    doc.element_scroll_to(f, 0.0, 100000.0);
    assert_eq!(doc.element_scroll_top(s), 390.0);
    assert_eq!(doc.element_scroll_top(f), 400.0, "in-flow content keeps the end padding");
}

/// WPT CSS2 `box-display/insert-inline-in-blocks-n-inlines-begin-001`:
/// after layout wraps a block container's inline children in anonymous
/// blocks, `insertBefore` still puts the new inline before its reference,
/// on the reference's line, not at the end of the container.
#[test]
fn insert_before_a_wrapped_inline_lands_before_it() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}</style>\
        <div id=c><span id=first>First</span> <span>Second</span><div>Block</div><span>Tail</span></div>",
        "", 800.0, 600.0);
    let (c, first) = (doc.get_element_by_id("c").unwrap(), doc.get_element_by_id("first").unwrap());
    let span = doc.create_element("span");
    doc.set_attribute(span, "id", "new");
    let text = doc.create_text_node("New");
    doc.append_child(span, text);
    doc.insert_before(c, span, first);
    r.layout_engine().layout(&mut doc, 800.0);
    let (new, first) = (rect(&doc, "new"), rect(&doc, "first"));
    assert_eq!(new.y, first.y, "same line");
    assert!(new.x < first.x);
    assert_eq!(doc.child_nodes(c).first().copied(), Some(span));
}

/// WPT `css-position/sticky/position-sticky-table-td-top`: a sticky cell is
/// constrained by its table, not by its row (Chrome 154, Firefox).
#[test]
fn sticky_table_cell_is_constrained_by_its_table() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}table{border-collapse:collapse}\
        td{padding:0}td>div{height:50px;width:50px}</style>\
        <div id=s style='position:relative;width:100px;height:150px;overflow:auto'>\
          <div style='height:100px'></div><table>\
          <tr><td><div></div></td></tr><tr><td><div></div></td></tr>\
          <tr><td id=t style='position:sticky;top:25px'><div></div></td></tr><tr><td><div></div></td></tr>\
          </table><div style='height:250px'></div></div>", "", 800.0, 600.0);
    let s = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(s, 0.0, 225.0);
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "t").y, 25.0, "stuck at top:25px, past its row's end");
    doc.element_scroll_to(s, 0.0, 260.0);
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "t").y, -10.0, "held inside the table: 250..300 scrolled by 260");
}

/// WPT `css-position/sticky/position-sticky-column-reverse-flex`: in a
/// `column-reverse` scroller the scrollable overflow grows upward, so a
/// `bottom:0` sticky scrolled to the far (top) end stays at the scrollport
/// bottom instead of being held at the box's own bottom.
#[test]
fn sticky_in_a_reversed_scroller_is_contained_by_the_upward_overflow() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='position:relative;display:flex;flex-direction:column-reverse;overflow-y:scroll;\
          width:100px;height:100px;scrollbar-width:none'>\
          <div style='position:sticky;bottom:0;width:50px;min-height:50px;background:rgb(0,128,0)'></div>\
          <div style='min-height:400px'></div></div>", "", 300.0, 300.0);
    let s = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(s, 0.0, -400.0);
    r.layout_engine().layout(&mut doc, 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 300).unwrap();
    r.render(&mut doc, &mut pixmap, 1.0);
    let p = pixmap.pixel(20, 80).unwrap();
    assert!(p.green() > 100 && p.red() < 60, "stuck at the scrollport bottom: {p:?}");
    let p = pixmap.pixel(20, 30).unwrap();
    assert!(p.red() > 200, "the spacer above stays clear: {p:?}");
}

/// WPT `css-position/sticky/position-sticky-table-thead-top`: a row group's
/// background is clipped to its cells, and those cell areas snap like the
/// background itself, so a table at a fractional x has no seam column.
#[test]
fn row_group_background_cells_snap_at_a_fractional_offset() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}\
        table{border-collapse:collapse}td{padding:0}td>div{width:50px;height:50px}</style>\
        <div style='margin-left:10.5px'><table><thead style='background:rgb(0,128,0)'>\
        <tr><td><div></div></td></tr></thead></table></div>", "", 200.0, 200.0);
    r.layout_engine().layout(&mut doc, 200.0);
    let mut pixmap = tiny_skia::Pixmap::new(200, 200).unwrap();
    r.render(&mut doc, &mut pixmap, 1.0);
    for x in [11, 60] {
        let p = pixmap.pixel(x, 25).unwrap();
        assert!(p.red() < 10 && p.green() > 120, "x={x} fully green: {p:?}");
    }
    let p = pixmap.pixel(10, 25).unwrap();
    assert!(p.red() > 245, "x=10 stays clear: {p:?}");
}

/// WPT `css-position/sticky/position-sticky-inline`: the text of a sticky
/// inline inside a scroller moves with its sticky offset.
#[test]
fn sticky_inline_text_inside_a_scroller_moves_with_its_offset() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>body{margin:0}</style>\
        <div id=s style='position:relative;width:200px;height:200px;overflow:hidden;font:40px/1 sans-serif'>\
          <div style='height:500px'><div style='height:100px'></div><div style='height:200px'>\
          <span style='position:sticky;top:50px;color:rgb(0,128,0)'>XXXX</span></div></div></div>",
        "", 300.0, 300.0);
    let s = doc.get_element_by_id("s").unwrap();
    doc.element_scroll_to(s, 0.0, 125.0);
    r.layout_engine().layout(&mut doc, 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 300).unwrap();
    r.render(&mut doc, &mut pixmap, 1.0);
    let green_in = |y0: u32, y1: u32| (y0..y1).any(|y| (0..200).any(|x| {
        let p = pixmap.pixel(x, y).unwrap();
        p.green() > 100 && p.red() < 60 && p.blue() < 60
    }));
    assert!(green_in(50, 90), "stuck 50px below the scrollport top");
    assert!(!green_in(0, 20), "not at its in-flow position");
}

/// WPT `css-position/sticky/position-sticky-top-002`: a scroller's overflow
/// clip snaps to whole pixels like its background, so at a fractional
/// offset a child covering the scroller hides the scroller's background
/// completely, with no antialiased seam.
#[test]
fn overflow_clip_snaps_like_the_background_it_clips_over() {
    for left in [10.3f32, 10.45, 10.6] {
        let mut r = crate::Renderer::new();
        let mut doc = r.load_html_with_base(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <div style='margin-left:{left}px;width:100px;height:100px;overflow:hidden;background:rgb(255,0,0)'>\
              <div style='height:100px;background:rgb(0,128,0)'></div></div>"), "", 200.0, 200.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 200).unwrap();
        r.render(&mut doc, &mut pixmap, 1.0);
        for x in 9..13 {
            let p = pixmap.pixel(x, 50).unwrap();
            assert!(!(p.red() > 20 && p.green() > 20 && p.blue() < 20) && !(p.red() > 20 && p.green() < 20),
                "left {left}: x={x} shows the red background: {p:?}");
        }
    }
}

/// WPT `css-position/sticky/position-sticky-on-minimum-scale-ref`: content
/// right of the initial viewport paints once the viewport scrolls there.
#[test]
fn content_right_of_the_initial_viewport_paints_after_a_horizontal_scroll() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base("<!doctype html><style>html{scrollbar-width:none}\
        body{width:800px;margin:0}div{width:100px;height:50px;display:inline-block;background:rgb(0,0,255)}\
        .last{background:rgb(255,0,0)}</style><div></div><div></div><div></div><div class=last></div>",
        "", 200.0, 100.0);
    doc.viewport_scroll_to(200.0, 0.0, 200.0, 100.0);
    let mut pixmap = tiny_skia::Pixmap::new(200, 100).unwrap();
    r.render(&mut doc, &mut pixmap, 1.0);
    let p = pixmap.pixel(150, 25).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (255, 0, 0), "the fourth box at 300..400 shows at 100..200");
}

/// WPT `css-position/sticky/position-sticky-large-top-2.tentative`: a
/// scroller's sticky view rectangle is its scrollport deflated by its
/// padding (Chrome 154, Firefox).
#[test]
fn sticky_view_rectangle_excludes_the_scrollers_padding() {
    let doc = load("<!doctype html><style>body{margin:0}</style>\
        <div style='padding:5px 3px 0 8px;overflow:auto;height:200px;width:200px'>\
          <div id=s style='position:sticky;top:200px;width:50px;height:50px'></div>\
          <div style='height:400px'></div></div>");
    assert_eq!(rect(&doc, "s").y, 205.0);
}

/// css-text-3 §4.1.3: collapsible spaces at a line end are removed even
/// when an out-of-flow placeholder follows them, so a shrink-to-fit box
/// holding `Hello world. <abspos>` is as wide as the text (Chrome 156; WPT
/// css-text-decor `text-decoration-subelements-002`, whose reference clips
/// an underline to that width). A float after the spaces removes them too.
#[test]
fn trailing_spaces_before_an_out_of_flow_box_take_no_shrink_to_fit_width() {
    let doc = load("<!doctype html><style>body{margin:0;font:32px monospace}\
        .t{position:absolute;overflow:hidden;white-space:nowrap}\
        .f{float:left;width:10px;height:10px}</style>\
        <div style='position:relative;height:60px'><div class=t id=a>Hello world.</div></div>\
        <div style='position:relative;height:60px'><div class=t id=b>Hello world.\n  <div style='position:absolute;top:0'>x</div></div></div>\
        <div style='position:relative;height:60px'><div class=t id=c>Hello world. <span style='position:absolute'>x</span></div></div>\
        <div style='position:relative;height:60px'><div class=t id=d>Hello world. <div class=f></div></div></div>\
        <div style='position:relative;height:60px'><div class=t id=e>Hello <span style='position:absolute'>x</span> world.</div></div>");
    let plain = rect(&doc, "a").w;
    for id in ["b", "c", "e"] {
        assert!((rect(&doc, id).w - plain).abs() < 0.01, "#{id}: {} vs {plain}", rect(&doc, id).w);
    }
    assert!((rect(&doc, "d").w - plain - 10.0).abs() < 0.01, "#d: the float, not the space: {} vs {plain}", rect(&doc, "d").w);
}

/// css-position-3 §2.1 with css-overflow-3 §2: a scroll container's
/// absolutely positioned children are placed in its scrollport, the padding
/// box less every scrollbar and gutter, in each writing mode and direction
/// (Chrome 157 with classic bars; WPT css-layout-api `edges/scrollbar-ref`).
/// A 50px box with 3px borders has a 44px padding box; bars are 10px.
#[test]
fn abspos_containing_block_of_a_scroll_container_excludes_its_scrollbars() {
    let mut html = String::from("<!doctype html><style>body{margin:0}.p{box-sizing:border-box;width:50px;height:50px;\
        border:3px solid;position:relative;margin:4px}.c{position:absolute;width:10px;height:10px}</style>");
    let cases = [
        ("hx", "horizontal-tb;direction:ltr;overflow-x:scroll"),
        ("hy", "horizontal-tb;direction:ltr;overflow-y:scroll"),
        ("rx", "horizontal-tb;direction:rtl;overflow-x:scroll"),
        ("ry", "horizontal-tb;direction:rtl;overflow-y:scroll"),
        ("vx", "vertical-rl;direction:ltr;overflow-x:scroll"),
        ("wx", "vertical-rl;direction:rtl;overflow-x:scroll"),
        ("vy", "vertical-rl;direction:rtl;overflow-y:scroll"),
        ("wy", "vertical-rl;direction:ltr;overflow-y:scroll"),
        ("lx", "vertical-lr;direction:rtl;overflow-x:scroll"),
        ("mx", "vertical-lr;direction:ltr;overflow-x:scroll"),
        ("ly", "vertical-lr;direction:ltr;overflow-y:scroll"),
        ("my", "vertical-lr;direction:rtl;overflow-y:scroll"),
        ("gs", "horizontal-tb;overflow:auto;scrollbar-gutter:stable"),
    ];
    for (id, style) in cases {
        html += &format!("<div class=p id={id} style='writing-mode:{style}'><div class=c id={id}tl style='top:0;left:0'></div>\
            <div class=c id={id}br style='bottom:0;right:0'></div></div>");
    }
    let doc = load(&html);
    let at = |id: &str| {
        let (b, c) = (rect(&doc, id), rect(&doc, &format!("{id}tl")));
        let d = rect(&doc, &format!("{id}br"));
        ((c.x - b.x, c.y - b.y), (d.x - b.x, d.y - b.y))
    };
    // The horizontal bar: `bottom: 0` sits on top of it, and the box no
    // longer overflows the port, so `overflow-y: auto` shows no bar.
    for id in ["hx", "rx", "vx", "wx", "lx", "mx"] {
        assert_eq!(at(id), ((3.0, 3.0), (37.0, 27.0)), "{id}");
        // No spurious vertical bar: the scrollport keeps its full width.
        let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(node.scrollport_rect().w, 44.0, "{id}: no overflow-y bar");
        assert_eq!(node.scrollport_rect().h, 34.0, "{id}");
    }
    // The vertical bar: right, except in horizontal-tb rtl.
    assert_eq!(at("hy"), ((3.0, 3.0), (27.0, 37.0)));
    assert_eq!(at("ry"), ((13.0, 3.0), (37.0, 37.0)));
    for id in ["vy", "wy", "ly", "my"] {
        assert_eq!(at(id), ((3.0, 3.0), (27.0, 37.0)), "{id}");
    }
    // A stable gutter with no bar shown.
    assert_eq!(at("gs"), ((3.0, 3.0), (27.0, 37.0)));
}

/// The same for an abspos box inside a static child of the scroller (the
/// final containing-block pass, `relayout_positioned_descendants_against_final_cb`),
/// and its used `bottom`/`right` read from the scrollport (cssom
/// `getComputedStyle` resolved insets).
#[test]
fn nested_abspos_in_a_scroll_container_uses_the_scrollport() {
    let html = "<!doctype html><style>body{margin:0}.p{box-sizing:border-box;width:50px;height:50px;\
        border:3px solid;position:relative}.c{position:absolute;width:10px;height:10px;bottom:0;right:0}</style>\
        <div class=p id=h style='overflow-x:scroll'><div><div class=c id=hc></div></div></div>\
        <div class=p id=v style='writing-mode:vertical-rl;overflow-x:scroll'><div><div class=c id=vc></div></div></div>\
        <div class=p id=d style='overflow-x:scroll'><div class=c id=dc></div></div>";
    let mut doc = load(html);
    for (b, c) in [("h", "hc"), ("v", "vc")] {
        let (b, c) = (rect(&doc, b), rect(&doc, c));
        assert_eq!((c.x - b.x, c.y - b.y), (37.0, 27.0), "{c:?}");
    }
    let dc = doc.get_element_by_id("dc").unwrap();
    assert_eq!(doc.computed_style_property(dc, "bottom"), "0px");
    assert_eq!(doc.computed_style_property(dc, "right"), "0px");
}

/// An `overflow-x: auto` bar shown by a wide in-flow child: `bottom: 0`
/// sits on top of it on the first layout and on a relayout alike.
#[test]
fn abspos_in_an_auto_scroller_sits_above_its_shown_bar_on_every_pass() {
    let html = "<!doctype html><style>body{margin:0}</style><div id=s style='position:relative;width:100px;\
        height:100px;overflow:auto'><div style='width:300px;height:20px'></div>\
        <div id=a style='position:absolute;bottom:0;left:0;width:10px;height:10px'></div></div>";
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 800.0, 600.0);
    assert_eq!(rect(&doc, "a").y, 80.0, "above the 10px bar");
    fn dirty(node: &mut crate::types::WebCore) {
        node.layout.layout_dirty = true;
        for child in node.children.iter_mut() { dirty(child); }
    }
    dirty(&mut doc.root);
    r.layout_engine().layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "a").y, 80.0, "relayout");
}
