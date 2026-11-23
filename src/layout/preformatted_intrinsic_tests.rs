use super::*;

fn fixture(white_space: &str, separator: &str, width: &str, rows: usize) -> String {
    let row = "<span class=cell style='width:12px;color:#d00000;background:#ffe0e0'>A</span>\
        <span class=cell style='width:18px;color:#0030d0;background:#e0e0ff'>B</span>";
    let longest = "<span class=cell style='width:40px;color:#008000;background:#d0ffd0'>C</span>\
        <span class=cell style='width:10px;color:#800080;background:#ffe0ff'>D</span>";
    let mut lines = vec![row; rows];
    lines[rows / 2] = longest;
    format!("<style>body{{margin:0;background:white}}\
        #host{{position:relative;width:320px;height:160px;white-space:{white_space};\
        font:20px/20px 'Rune Cache Fixture'}}\
        #target{{position:absolute;left:16px;top:0;opacity:.15;{width}}}\
        .cell{{display:inline-block;vertical-align:top;height:20px}}\
        </style><div id=host><div id=target><div id=cells>{}</div></div></div>",
        lines.join(separator))
}

#[test]
fn preformatted_atomic_abspos_auto_width_is_longest_line_not_all_rows() {
    for rows in [3, 50] {
        for separator in ["\n", "\n\n"] {
            let mut fonts = inline_layout::cache_test_font_system(false);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            engine.viewport_h = 160.0;
            let mut doc = crate::parse_html(&fixture("pre", separator, "", rows));
            engine.layout(&mut doc, 320.0);
            let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
            let cells = crate::dom::query_selector(&doc.root, "#cells").unwrap();
            let sizes = engine.intrinsic_sizes(target, 20.0, 16.0);
            assert_eq!((sizes.min_content, sizes.max_content), (50.0, 50.0));
            assert_eq!(target.layout.content_rect.w, 50.0);
            assert_eq!(cells.layout.content_rect.w, 50.0);
            assert!(doc.root.layout.scroll_width <= 320.0);
            assert_eq!(cells.layout.line_cache.len(),
                if separator == "\n" { rows } else { rows * 2 - 1 });
            assert!(cells.layout.line_cache.iter().all(|line| line.width <= 50.0));
        }
    }
}

#[test]
fn collapsed_newlines_between_atomic_boxes_do_not_become_forced_breaks() {
    for white_space in ["normal", "nowrap"] {
        let mut fonts = inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 160.0;
        let mut doc = crate::parse_html(&fixture(white_space, "\n", "", 3));
        engine.layout(&mut doc, 320.0);
        let cells = crate::dom::query_selector(&doc.root, "#cells").unwrap();
        assert!(engine.max_content_width(cells, 20.0, 16.0) >= 110.0);
        assert_eq!(cells.layout.line_cache.len(), 1);
    }
}

#[test]
fn preformatted_atomic_abspos_auto_width_preserves_colored_pixels_dpr_1_2() {
    for scale in [1.0, 2.0] {
        for separator in ["\n", "\n\n"] {
            let render = |width| {
                let fonts = inline_layout::cache_test_font_system(false);
                let mut renderer = crate::Renderer::from_font_system(fonts);
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut renderer.font_system);
                engine.scale = scale;
                engine.viewport_h = 160.0;
                let mut doc = crate::parse_html(&fixture("pre", separator, width, 3));
                engine.layout(&mut doc, 320.0);
                let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
                assert_eq!(target.layout.content_rect.w, 50.0);
                let rects: Vec<_> = crate::dom::query_selector_all(&doc.root, "#target,#cells,.cell")
                    .iter().map(|node| node.layout.border_rect).collect();
                let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut pixels, scale);
                assert!(pixels.pixels().iter().any(|pixel|
                    pixel.red() != pixel.green() || pixel.green() != pixel.blue()),
                    "the opacity layer must actually paint colored cells");
                (rects, pixels.data().to_vec())
            };
            // An explicit longest-line width is an independent sizing oracle.
            assert_eq!(render(""), render("width:50px"), "DPR={scale}, separator={separator:?}");
        }
    }
}
