use crate::types::{Display, Document, Rect};

#[test]
fn ua_gauge_defaults_use_native_appearance_and_font_relative_logical_sizes() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    for font in [12.0f32, 24.0] {
        for mode in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
            for (tag, inline_em) in [("progress", 10.0), ("meter", 5.0)] {
                let mut document = renderer.load_html_vp(&format!(
                    "<!doctype html><style>body{{margin:0}}#gauge{{font-size:{font}px;writing-mode:{mode}}}</style><{tag} id=gauge value='.5' max='1'></{tag}>"
                ), 600.0, 600.0);
                let id = document.get_element_by_id("gauge").unwrap();
                assert_eq!(document.computed_style_property(id, "appearance"), "auto");
                let actual = rect(&document, "gauge");
                let expected = if mode == "horizontal-tb" {
                    (inline_em * font, font)
                } else { (font, inline_em * font) };
                assert_eq!((actual.w, actual.h), expected, "{tag}, {mode}, font={font}");

                document.set_style_property(id, "width", "73px");
                document.set_style_property(id, "height", "19px");
                document.set_style_property(id, "appearance", "none");
                renderer.layout_engine().layout(&mut document, 600.0);
                assert_eq!(document.computed_style_property(id, "appearance"), "none");
                let actual = rect(&document, "gauge");
                assert_eq!((actual.w, actual.h), (73.0, 19.0),
                    "author dimensions override UA logical defaults: {tag}, {mode}");
            }
        }
    }
}

fn decoded_fixture(display: &str, width: f32) -> (Document, Vec<u8>) {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    renderer.use_tiles = false;
    let mut document = renderer.load_html_vp(&format!(
        "<!doctype html><style>html,body{{margin:0}}#host{{width:{width}px;font-family:'Rune Cache Fixture';font-size:20px;line-height:normal}}img,svg{{{display}}}</style><div id=host><img id=image src='data:,'><svg id=svg width=24 height=18 viewBox='0 0 24 18'><rect width=24 height=18 fill='#28a070'/></svg></div>"
    ), 160.0, 160.0);
    let image = document.get_element_by_id("image").unwrap();
    let host = document.get_element_by_id("host").unwrap();
    crate::images::set_image_on_node(document.find_webcore_mut(image).unwrap(),
        (0..24 * 18).flat_map(|_| [220, 30, 50, 255]).collect(), 24, 18);
    {
        let host = document.find_webcore_mut(host).unwrap();
        host.layout.layout_dirty = true;
        host.layout.intrinsic_dirty = true;
        host.has_dirty_layout_descendant = true;
    }
    document.root.layout.layout_dirty = true;
    document.root.has_dirty_layout_descendant = true;
    renderer.layout_engine().layout_no_cascade(&mut document, 160.0);
    let mut pixels = tiny_skia::Pixmap::new(160, 160).unwrap();
    renderer.render(&mut document, &mut pixels, 1.0);
    (document, pixels.data().to_vec())
}

fn rect(document: &Document, id: &str) -> Rect {
    document.get_box_by_id(document.get_element_by_id(id).unwrap()).unwrap().layout.content_rect
}

#[test]
fn ua_inline_replaced_img_and_embedded_svg_compute_inline_in_both_document_modes() {
    for doctype in ["<!doctype html>", ""] {
        let mut document = crate::parse_html(&format!(
            "{doctype}<img id=image><svg id=svg width=24 height=18></svg>"
        ));
        for name in ["image", "svg"] {
            let id = document.get_element_by_id(name).unwrap();
            let node = document.get_box_by_id(id).unwrap();
            assert_eq!(node.style.box_.display, Display::Inline, "{doctype:?}/{name}");
            assert_eq!(document.computed_style_property(id, "display"), "inline");
        }
    }
}

#[test]
fn ua_inline_replaced_decoded_dimensions_and_intrinsic_width_remain_atomic() {
    let (document, pixels) = decoded_fixture("", 80.0);
    let engine = crate::layout::LayoutEngine::new();
    for (name, color) in [("image", [220, 30, 50, 255]), ("svg", [40, 160, 112, 255])] {
        let node = document.get_box_by_id(document.get_element_by_id(name).unwrap()).unwrap();
        assert_eq!(node.style.box_.display, Display::Inline);
        assert!(node.is_atomic_inline_replaced());
        assert_eq!(engine.intrinsic_dimensions(node), Some((24.0, 18.0)));
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), (24.0, 18.0));
        assert_eq!(engine.min_content_width(node, 20.0, 16.0), 24.0);
        assert_eq!(engine.max_content_width(node, 20.0, 16.0), 24.0);
        let x = (node.layout.content_rect.x + 12.0) as usize;
        let y = (node.layout.content_rect.y + 9.0) as usize;
        assert_eq!(&pixels[(y * 160 + x) * 4..][..4], color.as_slice(), "{name} paint");
    }
    let image = rect(&document, "image");
    let svg = rect(&document, "svg");
    assert_eq!(image.y, svg.y);
    assert_eq!(svg.x - image.x, 24.0);
}

#[test]
fn ua_inline_replaced_wraps_whole_boxes_and_aligns_bottom_edges_to_line_baselines() {
    let (document, _) = decoded_fixture("", 40.0);
    let host = document.get_box_by_id(document.get_element_by_id("host").unwrap()).unwrap();
    assert_eq!(host.layout.line_cache.len(), 2);
    for (index, name) in ["image", "svg"].into_iter().enumerate() {
        let node = document.get_box_by_id(document.get_element_by_id(name).unwrap()).unwrap();
        let line = &host.layout.line_cache[index];
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), (24.0, 18.0));
        assert!((node.layout.margin_rect.bottom() - (line.y + line.ascent)).abs() < 0.01,
            "{name} must align as an atomic replaced inline");
    }
    assert!(rect(&document, "svg").y >= rect(&document, "image").bottom());
}

#[test]
fn ua_inline_replaced_default_matches_explicit_inline_and_preserves_author_display() {
    for width in [40.0, 80.0] {
        let (automatic, pixels) = decoded_fixture("", width);
        let (explicit, reference) = decoded_fixture("display:inline", width);
        assert_eq!(pixels, reference);
        for name in ["image", "svg"] {
            assert_eq!(rect(&automatic, name), rect(&explicit, name));
        }
        let (mut blocks, _) = decoded_fixture("display:inline-block", width);
        for name in ["image", "svg"] {
            let id = blocks.get_element_by_id(name).unwrap();
            assert_eq!(blocks.get_box_by_id(id).unwrap().style.box_.display, Display::InlineBlock);
            assert_eq!(blocks.computed_style_property(id, "display"), "inline-block");
            assert_eq!((rect(&blocks, name).w, rect(&blocks, name).h), (24.0, 18.0));
        }
    }
}
