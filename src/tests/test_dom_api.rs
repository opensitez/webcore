//! Tests for the public DOM API (query, read, mutate, classList, style, query_selector).

use crate::dom::arena::NodeId;
use crate::html::parse_html;
use crate::types::{CssLength, Rect};

/// CSSOM `getPropertyValue(shorthand)` serializes the longhands it was set
/// to; setting that serialization back must declare the same longhands.
fn assert_shorthand_serialization_round_trips(doc: &crate::types::Document, div: u32, shorthand: &str, specified: &str) {
    let serialized = doc.get_style_property(div, shorthand).unwrap_or_default();
    assert!(!serialized.is_empty(), "{shorthand} serializes");
    let important = if specified.ends_with("!important") { " !important" } else { "" };
    let css_text = |value: &str| {
        let mut fresh = parse_html("<ul><li></li></ul>");
        let id = fresh.query_selector("li").unwrap();
        fresh.set_style_property(id, shorthand, value);
        fresh.style_css_text(id)
    };
    assert_eq!(css_text(&format!("{serialized}{important}")), css_text(specified), "{shorthand}: {serialized}");
}

#[test]
fn anchor_fragment_scroll_nested_start_alignment_and_viewport() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>html{scroll-padding-top:20px}body{margin:0}</style>\
         <div style='height:300px'></div>\
         <div id=outer style='height:100px;width:200px;overflow:auto;scroll-padding-top:7px'>\
           <div style='height:180px'></div>\
           <div id=inner style='height:80px;width:150px;overflow:auto;scroll-padding-top:10px'>\
             <div style='height:160px'></div>\
             <div id=target style='height:20px;scroll-margin-top:12px'></div>\
             <div style='height:200px'></div>\
           </div><div style='height:200px'></div>\
         </div><div style='height:500px'></div>",
        800.0,
        200.0,
    );
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let target_y = doc.get_bounding_client_rect(target).unwrap().y;
    let inner_y = doc.get_bounding_client_rect(inner).unwrap().y;
    let outer_y = doc.get_bounding_client_rect(outer).unwrap().y;
    doc.element_scroll_to(inner, 0.0, 50.0);
    doc.element_scroll_to(outer, 0.0, 30.0);
    doc.scroll_into_view(target);
    let expected_inner = target_y - inner_y - 12.0 - 10.0;
    let expected_outer = target_y - expected_inner - outer_y - 12.0 - 7.0;
    assert!((doc.element_scroll_top(inner) - expected_inner).abs() < 0.5);
    assert!((doc.element_scroll_top(outer) - expected_outer).abs() < 0.5);
    assert!(
        (doc.scroll_y - (target_y - expected_inner - expected_outer - 12.0 - 20.0)).abs() < 0.5
    );
    let offsets = (
        doc.element_scroll_top(inner),
        doc.element_scroll_top(outer),
        doc.scroll_y,
    );
    doc.scroll_into_view(target);
    assert_eq!(
        (
            doc.element_scroll_top(inner),
            doc.element_scroll_top(outer),
            doc.scroll_y
        ),
        offsets
    );
}

#[test]
fn anchor_fragment_scroll_start_uses_margin_padding_and_clamps() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0}</style>\
         <div id=scroller style='width:120px;height:80px;overflow:hidden;scroll-padding-top:10px;scroll-padding-bottom:15px'>\
           <div style='height:140px'></div>\
           <div id=target style='height:20px;scroll-margin-top:12px;scroll-margin-bottom:18px'></div>\
           <div style='height:100px'></div>\
         </div><div id=end style='height:20px'></div>",
        800.0, 200.0,
    );
    let scroller = doc.get_element_by_id("scroller").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    doc.scroll_into_view(target);
    assert!((doc.element_scroll_top(scroller) - 118.0).abs() < 0.5);
    assert_eq!(doc.scroll_y, 0.0, "viewport content fits and must clamp");
    doc.element_scroll_to(scroller, 0.0, 160.0);
    doc.scroll_into_view(target);
    assert!((doc.element_scroll_top(scroller) - 118.0).abs() < 0.5);
    doc.scroll_into_view(doc.get_element_by_id("end").unwrap());
    assert_eq!(doc.scroll_y, 0.0);
}

#[test]
fn anchor_fragment_scroll_inline_nearest_oversized_and_margin_padding() {
    let mut renderer = crate::Renderer::new();
    for (width, initial, expected) in [
        (20.0, 0.0, 83.0),
        (20.0, 160.0, 128.0),
        (200.0, 0.0, 128.0),
        (200.0, 200.0, 200.0),
    ] {
        let mut doc = renderer.load_html_vp(
            &format!("<style>body{{margin:0}}</style>\
             <div id=scroller style='width:120px;height:80px;overflow:auto;scroll-padding-left:10px;scroll-padding-right:15px'>\
               <div style='width:600px;height:60px'>\
                 <div id=target style='margin-left:150px;width:{width}px;height:20px;scroll-margin-left:12px;scroll-margin-right:18px'></div>\
               </div></div>"),
            800.0, 200.0,
        );
        let scroller = doc.get_element_by_id("scroller").unwrap();
        doc.element_scroll_to(scroller, initial, 0.0);
        doc.scroll_into_view(doc.get_element_by_id("target").unwrap());
        assert!(
            (doc.element_scroll_left(scroller) - expected).abs() < 0.5,
            "width={width}, initial={initial}, actual={}",
            doc.element_scroll_left(scroller)
        );
    }
}

#[test]
fn anchor_fragment_scroll_hidden_and_detached_are_noops() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>body{margin:0}</style><div style='height:400px'></div>\
         <div style='display:none'><div id=hidden style='height:20px'></div></div>\
         <div id=contents style='display:contents'><div style='height:20px'></div></div>\
         <div style='content-visibility:hidden'><div id=skipped style='height:20px'></div></div>\
         <div id=detached style='height:20px'></div><div style='height:400px'></div>",
        800.0,
        200.0,
    );
    doc.viewport_scroll_to(0.0, 100.0, 800.0, 200.0);
    let detached = doc.get_element_by_id("detached").unwrap();
    doc.remove_child(detached);
    for target in [
        doc.get_element_by_id("hidden").unwrap(),
        doc.get_element_by_id("contents").unwrap(),
        doc.get_element_by_id("skipped").unwrap(),
        detached,
        0,
    ] {
        doc.scroll_into_view(target);
        assert_eq!(doc.scroll_y, 100.0);
    }
}

#[test]
fn anchor_fragment_scroll_smooth_uses_inner_final_position() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>html{scroll-padding-top:20px;scroll-behavior:smooth}body{margin:0}</style>\
         <div style='height:300px'></div>\
         <div id=scroller style='width:120px;height:80px;overflow:auto;scroll-padding-top:10px;scroll-behavior:smooth'>\
           <div style='height:160px'></div>\
           <div id=target style='height:20px;scroll-margin-top:12px'></div>\
           <div style='height:200px'></div>\
         </div><div style='height:500px'></div>",
        800.0, 200.0,
    );
    let scroller = doc.get_element_by_id("scroller").unwrap();
    doc.scroll_into_view(doc.get_element_by_id("target").unwrap());
    assert_eq!(doc.element_scroll_top(scroller), 0.0);
    assert_eq!(doc.scroll_y, 0.0);
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert!((doc.element_scroll_top(scroller) - 138.0).abs() < 0.5);
    assert!((doc.scroll_y - 290.0).abs() < 0.5);
}

#[test]
fn anchor_fragment_scroll_aligned_target_cancels_pending_smooth_scroll() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<style>html{scroll-behavior:smooth}body{margin:0}</style>\
         <div id=scroller style='width:120px;height:80px;overflow:auto;scroll-behavior:smooth'>\
           <div id=target style='height:20px'></div><div style='height:400px'></div>\
         </div><div style='height:400px'></div>",
        800.0,
        200.0,
    );
    let scroller = doc.get_element_by_id("scroller").unwrap();
    doc.element_scroll_to(scroller, 0.0, 200.0);
    doc.viewport_scroll_to(0.0, 200.0, 800.0, 200.0);
    assert_eq!(doc.smooth_scrolls.len(), 2);
    doc.scroll_into_view(doc.get_element_by_id("target").unwrap());
    assert!(doc.smooth_scrolls.is_empty());
    doc.tick_smooth_scrolls(std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(doc.element_scroll_top(scroller), 0.0);
    assert_eq!(doc.scroll_y, 0.0);
}

// ── Query ──────────────────────────────────────────────────────────────────

#[test]
fn get_element_by_id_finds_element() {
    let doc = parse_html(r#"<div id="main"><span id="inner">text</span></div>"#);
    let inner = doc.get_element_by_id("inner");
    assert!(inner.is_some());
    assert_eq!(doc.tag_name(inner.unwrap()), Some("span"));
}

#[test]
fn responsive_preload_selects_one_candidate_with_sizes_media_and_dpr() {
    let mut attrs = crate::dom::attrs::AttrMap::default();
    for (name, value) in [
        ("rel", "preload"), ("as", "image"), ("href", "fallback.webp"),
        ("imagesrcset", "small.webp 320w, medium.webp 640w, large.webp 1280w"),
        ("imagesizes", "50vw"), ("media", "(min-width: 600px)"),
    ] {
        attrs.insert(name, value);
    }
    let select = |attrs: &crate::dom::attrs::AttrMap, width, dpr|
        crate::html::responsive_image_preload_source(attrs, "https://example.test/news/", width, 800.0, dpr);
    assert_eq!(select(&attrs, 1200.0, 1.0).as_deref(), Some("https://example.test/news/medium.webp"));
    assert_eq!(select(&attrs, 1200.0, 2.0).as_deref(), Some("https://example.test/news/large.webp"));
    assert_eq!(select(&attrs, 400.0, 1.0), None);
    attrs.insert("imagesrcset", "invalid.webp 0w");
    assert_eq!(select(&attrs, 1200.0, 1.0).as_deref(), Some("https://example.test/news/fallback.webp"));
    attrs.insert("type", "image/unsupported");
    assert_eq!(select(&attrs, 1200.0, 1.0), None);
}

#[test]
fn srcset_width_descriptors_select_candidate_for_source_size() {
    assert_eq!(
        crate::html::parse_srcset_url_for(
            "small.webp 320w, medium.webp 640w, large.webp 1280w",
            Some("50vw"),
            1200.0,
            800.0,
            1.0,
        )
        .as_deref(),
        Some("medium.webp")
    );
    assert_eq!(
        crate::html::parse_srcset_url_for(
            "small.webp 320w, medium.webp 640w, large.webp 1280w",
            Some("(max-width: 600px) 320px, 900px"),
            1200.0,
            800.0,
            1.0,
        )
        .as_deref(),
        Some("large.webp")
    );
}

#[test]
fn srcset_density_descriptors_select_for_device_pixel_ratio() {
    assert_eq!(
        crate::html::parse_srcset_url_for(
            "one.webp 1x, two.webp 2x, three.webp 3x",
            None,
            800.0,
            600.0,
            2.0
        )
        .as_deref(),
        Some("two.webp")
    );
}

#[test]
fn srcset_drops_invalid_descriptors_instead_of_treating_them_as_1x() {
    assert_eq!(
        crate::html::parse_srcset_url_for(
            "bad.webp 0w, good.webp 400w",
            Some("200px"),
            800.0,
            600.0,
            1.0
        )
        .as_deref(),
        Some("good.webp")
    );
    assert_eq!(
        crate::html::parse_srcset_url_for("bad.webp 2x 400w, one.webp 1x", None, 800.0, 600.0, 1.0)
            .as_deref(),
        Some("one.webp")
    );
}

#[test]
fn srcset_keeps_data_url_commas_inside_the_candidate_url() {
    let data = "data:image/gif;base64,R0lGODlhAQABAAAAACw=";
    assert_eq!(
        crate::html::parse_srcset_url_for(
            &format!("{data} 1x, high.webp 2x"),
            None,
            800.0,
            600.0,
            1.0,
        )
        .as_deref(),
        Some(data)
    );
}

#[test]
fn srcset_keeps_crop_query_commas_and_recovers_at_descriptor_boundaries() {
    let crop = "https://img.example.test/photo.jpg?precrop=483,483,x121,y0&width=375";
    assert_eq!(crate::html::parse_srcset_url_for(
        &format!("{crop} 375w, large.jpg 750w"), Some("375px"), 1200.0, 800.0, 1.0
    ).as_deref(), Some(crop));
    assert_eq!(crate::html::parse_srcset_url_for(
        "bad.jpg invalid(1,2), good.jpg 1x", None, 1200.0, 800.0, 1.0
    ).as_deref(), Some("good.jpg"));
    for source in [" , , first.jpg,, second.jpg 2x", "first.jpg, second.jpg 2x"] {
        assert_eq!(crate::html::parse_srcset_url_for(source, None, 1200.0, 800.0, 1.0)
            .as_deref(), Some("first.jpg"));
    }
    assert_eq!(crate::html::parse_srcset_url_for(
        "one,two.jpg 1x, high.jpg 2x", None, 1200.0, 800.0, 1.0
    ).as_deref(), Some("one,two.jpg"));
}

#[test]
fn img_srcset_current_source_is_resolved_with_viewport_without_mutating_src() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<img id="hero" src="fallback.jpg"
             srcset="small.webp 320w, medium.webp 640w, large.webp 1280w"
             sizes="50vw">"#,
        "https://example.test/news/index.html",
        1200.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        doc.get_attribute(img, "src").as_deref(),
        Some("fallback.jpg")
    );
    assert_eq!(
        doc.find_webcore(img).unwrap().resolved_src,
        "https://example.test/news/medium.webp"
    );
}

#[test]
fn img_srcset_resolution_can_be_resolved_for_host_device_pixel_ratio() {
    let mut node = crate::types::WebCore::new("img");
    node.attributes
        .insert("src".to_string(), "fallback.jpg".to_string());
    node.attributes.insert(
        "srcset".to_string(),
        "hero.png 1x, hero@2x.png 2x, hero@3x.png 3x".to_string(),
    );

    crate::html::resolve_img_source_for_device_pixel_ratio(
        &mut node,
        "https://example.test/news/index.html",
        800.0,
        600.0,
        2.0,
    );

    assert_eq!(node.resolved_src, "https://example.test/news/hero@2x.png");
}

#[test]
fn img_lazy_data_src_is_normalized_as_fallback_source() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<img id="post" loading="lazy" data-src="post.webp" width="320" height="180">"#,
        "https://example.test/news/index.html",
        1200.0,
        800.0,
    );
    let img = doc.get_element_by_id("post").unwrap();
    let img = doc.find_webcore(img).unwrap();
    assert_eq!(img.resolved_src, "https://example.test/news/post.webp");
    assert_eq!(img.layout.content_rect.w, 320.0);
    assert_eq!(img.layout.content_rect.h, 180.0);
}

#[test]
fn picture_accepts_webp_source_and_skips_unsupported_image_types() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<picture>
             <source type="image/unsupported" srcset="unsupported.bin">
             <source type="image/webp" srcset="hero-small.webp 320w, hero-large.webp 900w" sizes="700px">
             <img id="hero" src="fallback.jpg">
           </picture>"#,
        "https://example.test/",
        1000.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        doc.find_webcore(img).unwrap().resolved_src,
        "https://example.test/hero-large.webp"
    );
}

#[test]
fn picture_supported_raster_types_agree_with_responsive_preload() {
    for mime in ["image/avif", "IMAGE/AVIF; codecs=av01", "image/jxl", "image/apng",
        "image/x-icon", "image/vnd.microsoft.icon", "image/svg+xml"] {
        let doc = parse_html(&format!(r#"<picture><source type='{mime}' srcset='chosen.bin'>
            <img id=image src='missing.jpg'></picture>"#));
        let image = doc.find_webcore(doc.get_element_by_id("image").unwrap()).unwrap();
        assert!(image.resolved_src.ends_with("chosen.bin"), "{mime}: {}", image.resolved_src);
        let mut attrs = crate::dom::attrs::AttrMap::default();
        for (key, value) in [("rel", "preload"), ("as", "image"), ("type", mime),
            ("imagesrcset", "chosen.bin")] { attrs.insert(key, value); }
        assert_eq!(crate::html::responsive_image_preload_source(&attrs,
            "https://example.test/", 800.0, 600.0, 1.0).as_deref(),
            Some("https://example.test/chosen.bin"), "{mime}");
        let css = format!("image-set(url(chosen.bin) type('{mime}') 1x, url(fallback.png) 2x)");
        assert_eq!(crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(&css, 1.0)
            .as_deref(), Some("chosen.bin"), "{mime}");
    }
}

#[test]
fn picture_embedded_avif_is_selected_without_requesting_missing_jpeg() {
    use base64::Engine;
    let bytes = include_bytes!("../images/fixtures/avif-three-channel-alpha.avif");
    let source = format!("data:image/avif;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    let doc = parse_html(&format!(r#"<picture><source type='image/avif' srcset='{source} 1x'>
        <img id=image src='missing.jpg' width=100 height=100></picture>"#));
    let image = doc.find_webcore(doc.get_element_by_id("image").unwrap()).unwrap();
    assert_eq!(image.resolved_src, source);
    let decoded = crate::images::image_data_url_bytes(&image.resolved_src).unwrap();
    let raster = crate::images::decode_image_bytes_result(&decoded).unwrap();
    assert!(matches!(raster, crate::images::DecodedImage::Raster(_, width, height) if width > 0 && height > 0));
}

#[test]
fn picture_uses_fallback_img_srcset_when_no_source_matches() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<picture>
             <source type="image/unsupported" srcset="unsupported.bin">
             <img id="hero" src="fallback.jpg"
                  srcset="small.webp 320w, medium.webp 640w, large.webp 1280w"
                  sizes="50vw">
           </picture>"#,
        "https://example.test/news/",
        1200.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        doc.find_webcore(img).unwrap().resolved_src,
        "https://example.test/news/medium.webp"
    );
}

#[test]
fn picture_continues_past_matching_source_with_invalid_srcset() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<picture>
             <source type="image/webp" srcset="bad.webp 0w">
             <source type="image/webp" srcset="good.webp">
             <img id="hero" src="fallback.jpg">
           </picture>"#,
        "https://example.test/",
        1000.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        doc.find_webcore(img).unwrap().resolved_src,
        "https://example.test/good.webp"
    );
}

#[test]
fn picture_ignores_source_src_without_srcset() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<picture>
             <source type="image/webp" src="wrong.webp">
             <img id="hero" src="fallback.jpg">
           </picture>"#,
        "https://example.test/",
        1000.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        doc.find_webcore(img).unwrap().resolved_src,
        "https://example.test/fallback.jpg"
    );
}

#[test]
fn srcset_normalizes_widths_without_dropping_descriptorless_candidates() {
    for (srcset, sizes, dpr, expected) in [
        ("small.jpg 380w, large.jpg", "auto", 1.0, "large.jpg"),
        ("large.jpg, small.jpg 380w", "auto", 1.0, "large.jpg"),
        ("normal.jpg, large.jpg 1600w", "800px", 2.0, "large.jpg"),
        ("small.jpg 400w, retina.jpg 2x", "800px", 1.0, "retina.jpg"),
    ] {
        assert_eq!(crate::html::parse_srcset_url_for(srcset, Some(sizes), 1280.0, 820.0, dpr).as_deref(), Some(expected));
    }
}

#[test]
fn picture_dimension_source_supports_partial_invalid_and_percentage_hints() {
    for (attrs, width, height, ratio) in [
        ("width='84.5tail' height='29.5'", CssLength::Px(84.5), CssLength::Px(29.5), Some(84.5 / 29.5)),
        ("width='50%'", CssLength::Percent(50.0), CssLength::Auto, None),
        ("height='40'", CssLength::Auto, CssLength::Px(40.0), None),
        ("width='invalid'", CssLength::Auto, CssLength::Auto, None),
        ("width='0' height='40'", CssLength::Px(0.0), CssLength::Px(40.0), None),
        ("", CssLength::Px(25.0), CssLength::Px(25.0), Some(1.0)),
    ] {
        let doc = parse_html(&format!("<picture><source srcset='same.png' {attrs}><img id=target src='same.png' width=25 height=25></picture>"));
        let node = doc.find_webcore(doc.get_element_by_id("target").unwrap()).unwrap();
        assert_eq!(node.style.box_.width, width, "{attrs}");
        assert_eq!(node.style.box_.height, height, "{attrs}");
        assert_eq!(node.style.box_.aspect_ratio, ratio, "{attrs}");
        assert_eq!((node.image_width, node.image_height), (0, 0));
        assert_eq!(doc.get_attribute(node.node_id, "width").as_deref(), Some("25"));
    }
}

#[test]
fn picture_same_url_dimension_change_preserves_decoded_image_and_invalidates_style() {
    let mut doc = parse_html("<picture id=picture><source media='(min-width:500px)' srcset='same.png' width=240 height=120><source srcset='same.png' width=60 height=90><img id=target src='same.png'></picture>");
    let id = doc.get_element_by_id("target").unwrap();
    let pixels = std::sync::Arc::new(vec![255; 4]);
    let node = doc.find_webcore_mut(id).unwrap();
    node.image_data = Some(pixels.clone());
    node.image_width = 1;
    node.image_height = 1;
    crate::css::clear_cascade_dirty(&mut doc.root);
    let changed = crate::html::reselect_image_sources_for_device_pixel_ratio(
        &mut doc.root, "", 400.0, 300.0, 1.0);
    assert!(changed.is_empty(), "the URL is unchanged; do not restart decoding");
    assert!(doc.root.has_dirty_descendant);
    let node = doc.find_webcore(id).unwrap();
    assert!(node.cascade_dirty);
    assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
    assert_eq!((node.image_width, node.image_height), (1, 1));
    assert_eq!(node.selected_source_dimensions.as_ref().unwrap().width, Some(CssLength::Px(60.0)));
}

#[test]
fn picture_source_dimensions_are_css_hints_not_natural_metadata() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_with_base(
        r#"<picture>
             <source type="image/webp" srcset="hero.webp" width="640" height="360">
             <img id="hero" src="fallback.jpg" style="width:100%;height:auto">
           </picture>"#,
        "https://example.test/",
        1000.0,
        800.0,
    );
    let img = doc.get_element_by_id("hero").unwrap();
    let node = doc.find_webcore(img).unwrap();
    assert_eq!(node.resolved_src, "https://example.test/hero.webp");
    assert_eq!((node.image_width, node.image_height), (0, 0));
    assert_eq!(node.style.box_.width, crate::types::CssLength::Percent(100.0));
    assert_eq!(node.style.box_.height, crate::types::CssLength::Auto);
    assert_eq!(node.style.box_.aspect_ratio, Some(640.0 / 360.0));
    assert_eq!(
        doc.get_attribute(img, "style").as_deref(),
        Some("width:100%;height:auto")
    );
    assert_eq!(doc.get_attribute(img, "width"), None);
    assert_eq!(doc.get_attribute(img, "height"), None);
}

#[test]
fn get_element_by_id_returns_none_for_missing() {
    let doc = parse_html("<div>hello</div>");
    assert!(doc.get_element_by_id("nope").is_none());
}

#[test]
fn query_selector_by_tag() {
    let doc = parse_html("<div><p>one</p><p>two</p><span>three</span></div>");
    let p = doc.query_selector("p");
    assert!(p.is_some());
    assert_eq!(doc.tag_name(p.unwrap()), Some("p"));
}

#[test]
fn query_selector_by_class() {
    let doc = parse_html(r#"<div><span class="a">x</span><span class="b">y</span></div>"#);
    let b = doc.query_selector(".b");
    assert!(b.is_some());
    assert_eq!(
        doc.get_attribute(b.unwrap(), "class"),
        Some("b".to_string())
    );
}

#[test]
fn query_selector_by_id() {
    let doc = parse_html(r#"<div><p id="target">hello</p></div>"#);
    let target = doc.query_selector("#target");
    assert!(target.is_some());
    assert_eq!(doc.tag_name(target.unwrap()), Some("p"));
}

#[test]
fn elements_from_point_preserves_negative_transformed_and_pseudo_order() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        body { margin: 0 }
        #stack { position: absolute; inset: 0 auto auto 0; width: 180px; height: 90px; z-index: 0 }
        #behind, #front { position: absolute; top: 12px; left: 12px; width: 60px; height: 45px }
        #behind { z-index: -1 }
        #flow { margin: 12px; width: 60px; height: 45px }
        #front { transform: translateX(20px); z-index: 2 }
        #owner, #middle { position: absolute; top: 105px; left: 12px; width: 60px; height: 32px }
        #owner::before { position: absolute; inset: 0; content: ""; z-index: 2 }
        #middle { z-index: 1 }
        </style><div id=stack><div id=behind></div><div id=flow></div><div id=front></div></div>
        <div id=owner></div><div id=middle></div>"#, 220.0, 180.0);
    let [stack, behind, flow, front, owner, middle] = ["stack", "behind", "flow", "front", "owner", "middle"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    let root = doc.document_element().unwrap();

    // All these positioned boxes are transparent and have no painted text.
    let overlap = doc.elements_from_point(45.0, 30.0);
    assert!(overlap.starts_with(&[front, flow, behind, stack]), "{overlap:?}");
    assert_eq!(overlap.last(), Some(&root));
    let before_transform = doc.elements_from_point(20.0, 30.0);
    assert!(before_transform.starts_with(&[flow, behind, stack]), "{before_transform:?}");
    assert!(!before_transform.contains(&front));

    let interleaved = doc.elements_from_point(25.0, 115.0);
    assert!(interleaved.starts_with(&[owner, middle, owner]), "{interleaved:?}");
    assert_eq!(interleaved.last(), Some(&root));
}

#[test]
fn elements_from_point_preserves_projected_depth_and_the_parent_plane() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        body { margin: 0 }
        #stage { position: relative; width: 120px; height: 120px;
                 transform: translateZ(0px); transform-style: preserve-3d; background: white }
        #front, #rear { position: absolute; inset: 10px; }
        #front { background: red; transform: translateZ(40px) }
        #rear { background: blue; transform: translateZ(-40px) }
        </style><div id=stage><div id=front></div><div id=rear></div></div>"#, 200.0, 160.0);
    let [front, stage, rear] = ["front", "stage", "rear"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    let at = doc.elements_from_point(40.0, 40.0);
    assert_eq!(doc.element_from_point(40.0, 40.0), Some(front));
    assert!(at.starts_with(&[front, stage, rear]), "{at:?}");
}

#[test]
fn elements_from_point_preserves_svg_shape_and_foreign_object_order() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        body { margin: 0 }
        #content { position: relative; width: 80px; height: 60px }
        #inner { position: absolute; inset: 5px }
        </style><svg id=svg width=180 height=120>
        <rect id=back x=5 y=5 width=65 height=60 fill=blue />
        <rect x=5 y=5 width=65 height=60 fill=green pointer-events=none />
        <rect id=top x=10 y=10 width=50 height=45 fill=red />
        <foreignObject id=foreign x=85 y=15 width=80 height=60>
            <div xmlns="http://www.w3.org/1999/xhtml" id=content><div id=inner></div></div>
        </foreignObject></svg>"#, 200.0, 160.0);
    let [svg, back, top, foreign, content, inner] = ["svg", "back", "top", "foreign", "content", "inner"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    let shapes = doc.elements_from_point(26.0, 26.0);
    assert!(shapes.starts_with(&[top, back, svg]), "{shapes:?}");
    let html_content = doc.elements_from_point(110.0, 36.0);
    assert!(html_content.starts_with(&[inner, content, foreign, svg]), "{html_content:?}");
}

#[test]
fn elements_from_point_combines_inline_aliases_and_honors_clips() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        html { overflow: scroll }
        body { margin: 0; min-height: 300px; min-width: 300px }
        #clip { position: absolute; top: 20px; left: 10px; width: 54px; height: 34px; overflow: hidden }
        #clipped { width: 90px; height: 24px; transform: translateX(4px) }
        #inline-layout { position: absolute; top: 100px; left: 10px; font: 20px / 7px monospace }
        </style><div id=clip><div id=clipped></div></div>
        <div id=inline-layout><span id=inline-owner>AAAA<br>BBBB</span></div>"#, 220.0, 180.0);
    let [clipped, inline_owner] = ["clipped", "inline-owner"].map(|name| doc.get_element_by_id(name).unwrap());
    let root = doc.document_element().unwrap();
    assert!(doc.elements_from_point(20.0, 30.0).contains(&clipped));
    assert!(!doc.elements_from_point(75.0, 30.0).contains(&clipped));
    assert!(doc.elements_from_point(-1.0, 30.0).is_empty());
    assert!(doc.elements_from_point(221.0, 30.0).is_empty());
    let scrollbar = doc.root.style.scrollbar_width_px();
    assert!(scrollbar > 0.0);
    assert!(doc.elements_from_point(220.0 - scrollbar / 2.0, 60.0).is_empty());
    assert!(doc.elements_from_point(60.0, 180.0 - scrollbar / 2.0).is_empty());

    let fragments = doc.get_client_rects(inline_owner);
    assert!(fragments.len() >= 2, "{fragments:?}");
    let (first, last) = (fragments[0], *fragments.last().unwrap());
    let (left, right) = (first.x.max(last.x), first.right().min(last.right()));
    let (top, bottom) = (first.y.max(last.y), first.bottom().min(last.bottom()));
    assert!(left < right && top < bottom, "{fragments:?}");
    let inline = doc.elements_from_point((left + right) / 2.0, (top + bottom) / 2.0);
    assert_eq!(inline.first(), Some(&inline_owner));
    assert_eq!(inline.iter().filter(|&&id| id == inline_owner).count(), 1);
    assert_eq!(inline.last(), Some(&root));
}

#[test]
fn elements_from_point_keeps_eligible_descendants_and_containing_block_clips() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        body { margin: 0 }
        #scroller, #containing-block { position: absolute; left: 10px; width: 40px; height: 40px; overflow: hidden }
        #scroller { top: 10px }
        #containing-block { top: 80px; transform: translateX(0px) }
        #escaping, #clipped { position: fixed; left: 65px; width: 20px; height: 20px }
        #escaping { top: 20px }
        #clipped { top: 10px }
        #hidden { position: absolute; left: 120px; width: 40px; height: 40px; visibility: hidden }
        #eligible { width: 25px; height: 25px; visibility: visible }
        #no-pointer { position: absolute; top: 65px; left: 120px; width: 40px; height: 40px; pointer-events: none }
        #contents { display: contents; position: fixed }
        #eligible-pointer { width: 25px; height: 25px; pointer-events: auto }
        </style><div id=scroller><div id=escaping></div></div>
        <div id=containing-block><div id=clipped></div></div>
        <div id=hidden><div id=eligible></div></div>
        <div id=no-pointer><div id=contents><div id=eligible-pointer></div></div></div>"#, 190.0, 150.0);
    let [escaping, clipped, eligible, hidden, no_pointer, contents, eligible_pointer] =
        ["escaping", "clipped", "eligible", "hidden", "no-pointer", "contents", "eligible-pointer"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    assert!(doc.elements_from_point(72.0, 24.0).contains(&escaping));
    assert!(!doc.elements_from_point(82.0, 94.0).contains(&clipped));
    let restored_visibility = doc.elements_from_point(132.0, 12.0);
    assert!(restored_visibility.contains(&eligible));
    assert!(!restored_visibility.contains(&hidden));
    let restored_pointer = doc.elements_from_point(132.0, 77.0);
    assert!(restored_pointer.contains(&eligible_pointer));
    assert!(!restored_pointer.contains(&no_pointer));
    assert!(!restored_pointer.contains(&contents));
}

#[test]
fn elements_from_point_uses_flex_order_and_counts_popover_once() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
        body { margin: 0 }
        #stack { display: flex }
        #first, #second { flex: none; width: 60px; height: 40px; margin-right: -60px }
        #first { order: 2 }
        #popover { position: absolute; inset: 0 auto auto 0; margin: 0; padding: 0;
                   border: 0; width: 60px; height: 40px }
        </style><div id=stack><div id=first></div><div id=second></div></div>
        <div popover id=popover></div>"#, 210.0, 120.0);
    let [first, second, popover] = ["first", "second", "popover"]
        .map(|name| doc.get_element_by_id(name).unwrap());
    let in_flow = doc.elements_from_point(20.0, 20.0);
    assert!(in_flow.starts_with(&[first, second]), "{in_flow:?}");
    assert!(!in_flow.contains(&popover));

    assert!(doc.show_popover(popover));
    doc.update_computed_style(renderer.layout_engine());
    let open = doc.elements_from_point(20.0, 20.0);
    assert!(open.starts_with(&[popover, first, second]), "{open:?}");
    assert_eq!(open.iter().filter(|&&id| id == popover).count(), 1);
}

#[test]
fn elements_from_point_retargets_a_held_document_and_its_active_snapshot() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #under { position: absolute; inset: 0; background: blue }
        #target { position: absolute; width: 40px; height: 40px; z-index: 1;
                  background: red; view-transition-name: target }
        html::view-transition { pointer-events: none }
        html::view-transition-group(target) { animation-play-state: paused; pointer-events: auto }
        </style><div id=under></div><div id=target></div>"#, 200.0, 100.0);
    let [under, target] = ["under", "target"].map(|name| doc.get_element_by_id(name).unwrap());
    let root = doc.document_element().unwrap();
    assert!(doc.elements_from_point(20.0, 20.0).starts_with(&[target, under]));

    doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_eq!(doc.elements_from_point(20.0, 20.0), [root]);
    assert!(doc.elements_from_point(-1.0, 20.0).is_empty());
    assert!(doc.elements_from_point(201.0, 20.0).is_empty());

    assert_eq!(doc.activate_view_transition(), None);
    assert_eq!(doc.element_from_point(20.0, 20.0), Some(root));
    let overlay = doc.elements_from_point(20.0, 20.0);
    assert!(overlay.starts_with(&[root, under]), "{overlay:?}");
    assert!(!overlay.contains(&target));
    assert_eq!(overlay.last(), Some(&root));
    assert_eq!(doc.elements_from_point(80.0, 20.0).first(), Some(&under));

    assert!(doc.skip_view_transition("AbortError").is_some());
    doc.update_computed_style(renderer.layout_engine());
    assert!(doc.elements_from_point(20.0, 20.0).starts_with(&[target, under]));
}

#[test]
fn element_from_point_excludes_outside_viewport_and_rendered_scrollbar_tracks() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(
        r#"<!doctype html><style>
            html { overflow: scroll; scrollbar-width: thin }
            body { margin: 0 }
            #ink { width: 160px; height: 140px; background: blue }
            </style><div id=ink></div>"#,
        100.0,
        80.0,
    );
    let root = doc.document_element().unwrap();
    let ink = doc.get_element_by_id("ink").unwrap();
    assert!(doc.cached_scroll_width() > 100.0 && doc.cached_scroll_height() > 80.0);
    assert!(doc.root.style.scrollbar_width_px() > 1.0);
    assert_eq!(doc.element_from_point(40.0, 30.0), Some(ink));
    assert_eq!(doc.element_from_point(101.0, 30.0), None);
    assert_eq!(doc.element_from_point(40.0, 81.0), None);
    assert_eq!(doc.element_from_point(99.0, 30.0), None);
    assert_eq!(doc.element_from_point(40.0, 79.0), None);

    doc.set_style_property(root, "scrollbar-width", "none");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.root.style.scrollbar_width_px(), 0.0);
    assert_eq!(doc.element_from_point(99.0, 30.0), Some(ink));
    assert_eq!(doc.element_from_point(40.0, 79.0), Some(ink));
    assert_eq!(doc.element_from_point(101.0, 30.0), None);
    assert_eq!(doc.element_from_point(40.0, 81.0), None);
}

#[test]
fn get_client_rects_reports_a_wrapped_blocks_border_box_not_its_text_lines() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<style>body{margin:0} #p{width:45px;font-size:16px;font-family:sans-serif}</style>\
         <p id=p>alpha beta gamma</p>",
        800.0,
    );
    let p = doc.get_element_by_id("p").expect("p");
    let rects = doc.get_client_rects(p);

    assert!(doc.get_node(p).unwrap().layout.line_cache.len() >= 2);
    assert_eq!(rects, vec![doc.get_node(p).unwrap().layout.border_rect]);
}

#[test]
fn table_client_rects_are_one_wrapper_box_with_caption_margins() {
    // Chrome: getClientRects() is [[0,0,100,70]], the caption's 8px/12px
    // margins included.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}table{width:100px;border-spacing:0}\
        caption{height:20px;margin:8px 0 12px;padding:0}td{height:30px;padding:0}\
        </style><table id=t><caption id=c></caption><tr><td></td></tr></table>", 800.0);
    let table = doc.get_element_by_id("t").unwrap();
    let caption = doc.get_element_by_id("c").unwrap();
    let rects = doc.get_client_rects(table);
    assert_eq!(rects, [Rect::new(0.0, 0.0, 100.0, 70.0)]);
    assert_eq!(doc.get_client_rects(caption), [Rect::new(0.0, 8.0, 100.0, 20.0)]);
    assert_eq!(doc.get_bounding_client_rect(table), Some(Rect::new(0.0, 0.0, 100.0, 70.0)));
    assert_eq!(doc.get_node(table).unwrap().layout.border_rect, Rect::new(0.0, 0.0, 100.0, 70.0));
}

#[test]
fn table_client_rects_wrap_zero_area_grids_and_multiple_captions() {
    let mut renderer = crate::Renderer::new();
    for with_cells in [false, true] {
        let row = if with_cells { "<div class=row><div class=cell></div></div>" } else { "" };
        let doc = renderer.load_html(&format!("<style>body{{margin:0}}#t{{display:table;border-spacing:0}}\
            .cap{{display:table-caption;width:100px;height:20px}}.bottom{{caption-side:bottom}}\
            .row{{display:table-row}}.cell{{display:table-cell;width:100px;height:30px;padding:0}}\
            </style><div id=t><div id=b class='cap bottom'></div><div id=a class=cap></div>{row}</div>"), 800.0);
        let table = doc.get_element_by_id("t").unwrap();
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        // Chrome: one wrapper rect, [0,0,100,40] or [0,0,100,70] with cells.
        let rects = doc.get_client_rects(table);
        let h = if with_cells {70.0} else {40.0};
        assert_eq!(rects, [Rect::new(0.0, 0.0, 100.0, h)]);
        let (a, b) = (doc.get_bounding_client_rect(a).unwrap(), doc.get_bounding_client_rect(b).unwrap());
        assert_eq!((a.y, b.y), (0.0, h - 20.0));
        assert_eq!(doc.get_bounding_client_rect(table).unwrap().h, h);
    }
}

#[test]
fn table_client_rects_follow_transforms_scrolling_and_display_changes() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#host{transform:translate(10px,7px);\
        width:200px;height:50px;overflow:auto}table{width:100px;border-spacing:0}\
        caption{height:20px;padding:0}td{height:30px;padding:0}</style>\
        <div id=host><table id=t><caption id=c></caption><tr><td></td></tr></table>\
        <div style='height:200px'></div></div>", 800.0);
    let table = doc.get_element_by_id("t").unwrap();
    let host = doc.get_element_by_id("host").unwrap();
    let before = doc.get_client_rects(table);
    // Chrome: [[10,7,100,50]], one wrapper rect including the caption.
    assert_eq!(before, [Rect::new(10.0, 7.0, 100.0, 50.0)]);
    doc.get_box_by_id_mut(host).unwrap().layout.scroll_top = 12.0;
    doc.scroll_y = 5.0;
    let after = doc.get_client_rects(table);
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(after.x, before.x);
        assert_eq!(after.y, before.y - 17.0);
        assert_eq!((after.w, after.h), (before.w, before.h));
    }
    doc.set_attribute(table, "style", "display:block");
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    assert!(doc.get_node(table).unwrap().layout.box_fragments.is_empty());
    assert_eq!(doc.get_client_rects(table).len(), 1);
}

#[test]
fn client_rects_expand_inline_fragment_borders_at_their_physical_edges() {
    let mut renderer = crate::Renderer::new();
    for (direction, expected) in [
        (
            "ltr",
            vec![
                Rect::new(5.0, 16.0, 35.0, 20.0),
                Rect::new(0.0, 36.0, 32.0, 20.0),
            ],
        ),
        (
            "rtl",
            vec![
                Rect::new(10.0, 16.0, 37.0, 20.0),
                Rect::new(-5.0, 36.0, 30.0, 20.0),
            ],
        ),
    ] {
        let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}#inline{{direction:{direction};padding:1px 4px 3px 2px;border:3px solid black}}</style><span id=inline>text</span>"), 800.0);
        let id = doc.get_element_by_id("inline").unwrap();
        doc.get_box_by_id_mut(id)
            .unwrap()
            .layout
            .box_fragments = vec![
            Rect::new(10.0, 20.0, 30.0, 10.0),
            Rect::new(0.0, 40.0, 25.0, 10.0),
        ];
        assert_eq!(doc.get_client_rects(id), expected, "{direction}");
    }
}

#[test]
fn client_rects_of_detached_elements_are_empty() {
    let mut doc = parse_html("<div id=existing>text</div>");
    let id = doc.create_element("div");
    assert_eq!(doc.get_bounding_client_rect(id), Some(Rect::default()));
    assert!(doc.get_client_rects(id).is_empty());
    assert_eq!(doc.get_bounding_client_rect(u32::MAX - 10), None);
}

#[test]
fn client_rects_follow_sampled_transform_components() {
    for (base, property, value, expected) in [
        ("", "transform", "translateX(60px)", Rect::new(80.0, 40.0, 80.0, 60.0)),
        ("", "translate", "60px 0", Rect::new(80.0, 40.0, 80.0, 60.0)),
        ("", "scale", "2", Rect::new(20.0, 40.0, 160.0, 120.0)),
        ("", "rotate", "90deg", Rect::new(-40.0, 40.0, 60.0, 80.0)),
        ("transform:scale(2)", "transform", "none", Rect::new(20.0, 40.0, 80.0, 60.0)),
    ] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!("<style>body{{margin:0}}#box{{position:absolute;left:20px;top:40px;width:80px;height:60px;transform-origin:0 0;{base}}}</style><div id=box></div>"), 400.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.animation_overrides.insert(id, vec![(property.to_string(), value.to_string())]);
        let actual = doc.get_bounding_client_rect(id).unwrap();
        for (a, b) in [(actual.x, expected.x), (actual.y, expected.y), (actual.w, expected.w), (actual.h, expected.h)] {
            assert!((a - b).abs() < 0.01, "{property}:{value}: {actual:?} != {expected:?}");
        }
    }
}

#[test]
fn sampled_transform_reference_box_agrees_for_input_and_cssom() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#box{position:absolute;left:20px;top:40px;width:80px;height:60px;padding:10px;border:1px solid;transform-box:content-box}</style><div id=box></div>", 400.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.animation_overrides.insert(id, vec![("transform".into(), "translateX(100%)".into())]);
    let matrix = crate::renderer::animation_transform_matrices(&doc.root, &doc.animation_overrides, 400.0, 300.0)[&id];
    assert_eq!(matrix[4], 80.0);
    assert_eq!(doc.get_bounding_client_rect(id).unwrap().x, 100.0);
}

#[test]
fn client_rects_ignore_non_replaced_inline_transforms() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}#plain,#transformed{font:16px Arial}#transformed{transform:translateX(100px)}#atomic{display:inline-block;width:40px;height:30px;translate:100px 0}</style><div><span id=plain>text</span></div><div><span id=transformed>text</span></div><div><span id=atomic></span></div>", 800.0);
    let plain = doc.get_element_by_id("plain").unwrap();
    let transformed = doc.get_element_by_id("transformed").unwrap();
    let atomic = doc.get_element_by_id("atomic").unwrap();
    assert_eq!(
        doc.get_bounding_client_rect(plain).unwrap().x,
        doc.get_bounding_client_rect(transformed).unwrap().x
    );
    assert_eq!(doc.get_bounding_client_rect(atomic).unwrap().x, 100.0);
}

#[test]
fn client_rects_ignore_boxless_ancestor_transforms() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#contents{display:contents;translate:300px 200px}#visible{width:30px;height:40px}#fixed{position:fixed;left:3px;top:7px;width:10px;height:10px}</style><div id=contents><div id=visible></div><div id=fixed></div></div>", 800.0);
    let visible = doc.get_element_by_id("visible").unwrap();
    let fixed = doc.get_element_by_id("fixed").unwrap();
    assert_eq!(
        doc.get_bounding_client_rect(visible),
        Some(Rect::new(0.0, 0.0, 30.0, 40.0))
    );
    doc.scroll_y = 100.0;
    assert_eq!(
        doc.get_bounding_client_rect(fixed),
        Some(Rect::new(3.0, 7.0, 10.0, 10.0))
    );
}

#[test]
fn client_rects_exclude_suppressed_boxes_but_not_zero_area_boxes() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}#hidden{display:none;translate:40px 50px}#contents{display:contents}#zero{width:0;height:20px}</style><div id=hidden><div id=child>hidden</div></div><div id=contents><div id=visible style='width:30px;height:40px'></div></div><div id=zero></div>", 800.0);
    for name in ["hidden", "child", "contents"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert!(doc.get_client_rects(id).is_empty(), "{name}");
        assert_eq!(
            doc.get_bounding_client_rect(id),
            Some(Rect::default()),
            "{name}"
        );
    }
    let visible = doc.get_element_by_id("visible").unwrap();
    assert_eq!(doc.get_client_rects(visible).len(), 1);
    let zero = doc.get_element_by_id("zero").unwrap();
    assert_eq!(
        doc.get_client_rects(zero),
        vec![Rect::new(0.0, 40.0, 0.0, 20.0)]
    );
    assert_eq!(
        doc.get_bounding_client_rect(zero),
        Some(Rect::new(0.0, 40.0, 0.0, 20.0))
    );
}

#[test]
fn bounding_client_rect_unions_inline_fragments_and_preserves_empty_fragments() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>body{margin:0}</style><span id=inline>text</span>",
        800.0,
    );
    let id = doc.get_element_by_id("inline").unwrap();
    let fragments = vec![
        Rect::new(2.0, 3.0, 0.0, 8.0),
        Rect::new(10.0, 20.0, 30.0, 10.0),
        Rect::new(4.0, 40.0, 50.0, 15.0),
    ];
    doc.get_box_by_id_mut(id)
        .unwrap()
        .layout
        .box_fragments = fragments.clone();
    assert_eq!(doc.get_client_rects(id), fragments);
    assert_eq!(
        doc.get_bounding_client_rect(id),
        Some(Rect::new(4.0, 20.0, 50.0, 35.0))
    );
    let empty = vec![
        Rect::new(7.0, 9.0, 0.0, 12.0),
        Rect::new(20.0, 30.0, 10.0, 0.0),
    ];
    doc.get_box_by_id_mut(id)
        .unwrap()
        .layout
        .box_fragments = empty.clone();
    assert_eq!(doc.get_client_rects(id), empty);
    assert_eq!(doc.get_bounding_client_rect(id), Some(empty[0]));
}

#[test]
fn client_rects_follow_sticky_boxes_and_their_descendants_without_relayout() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}#wrapper{height:400px}#sticky{position:sticky;top:10px;height:30px}#child{height:20px;width:80px}#fixed{position:fixed;top:7px;left:3px;width:10px;height:10px}</style><div id=wrapper><div style='height:100px'></div><div id=sticky><div id=child></div><div id=fixed></div></div></div><div style='height:500px'></div>", 800.0, 300.0);
    let sticky = doc.get_element_by_id("sticky").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    let fixed = doc.get_element_by_id("fixed").unwrap();
    let generation = doc.layout_generation;
    let offset = doc.offset_top(child);
    for (scroll, expected_y) in [(0.0, 100.0), (150.0, 10.0), (390.0, -20.0)] {
        doc.scroll_y = scroll;
        assert_eq!(doc.get_bounding_client_rect(sticky).unwrap().y, expected_y);
        assert_eq!(doc.get_bounding_client_rect(child).unwrap().y, expected_y);
        assert_eq!(doc.get_client_rects(child)[0].y, expected_y);
        assert_eq!(doc.get_bounding_client_rect(fixed).unwrap().y, 7.0);
        assert_eq!(doc.offset_top(child), offset);
        assert_eq!(doc.layout_generation, generation);
    }
}

#[test]
fn client_rects_apply_sticky_shift_after_the_elements_own_rotation() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}#wrapper{height:400px}#sticky{position:sticky;top:10px;height:30px;width:80px;transform:rotate(180deg)}#child{height:20px;width:80px}</style><div id=wrapper><div style='height:100px'></div><div id=sticky><div id=child></div></div></div><div style='height:500px'></div>", 800.0, 300.0);
    let sticky = doc.get_element_by_id("sticky").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    doc.scroll_y = 150.0;
    for (id, expected) in [(sticky, 10.0), (child, 20.0)] {
        let rect = doc.get_bounding_client_rect(id).unwrap();
        assert!((rect.y - expected).abs() < 0.01, "{rect:?}");
        assert!((rect.x).abs() < 0.01, "{rect:?}");
        assert!((rect.w - 80.0).abs() < 0.01, "{rect:?}");
    }
}

#[test]
fn client_rects_combine_nested_sticky_scroll_and_descendant_transforms() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0}#port{height:100px;width:200px;overflow:auto;border:2px solid black}#sticky{position:sticky;top:8px;height:30px}#child{height:20px;width:80px;translate:3px 4px}</style><div style='height:50px'></div><div id=port><div style='height:100px'></div><div id=sticky><div id=child></div></div><div style='height:300px'></div></div><div style='height:500px'></div>", 800.0, 300.0);
    let port = doc.get_element_by_id("port").unwrap();
    let sticky = doc.get_element_by_id("sticky").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    doc.get_box_by_id_mut(port).unwrap().layout.scroll_top = 120.0;
    doc.scroll_y = 15.0;
    assert_eq!(doc.get_bounding_client_rect(sticky).unwrap().y, 45.0);
    assert_eq!(
        doc.get_bounding_client_rect(child),
        Some(Rect::new(5.0, 49.0, 80.0, 20.0))
    );
}

#[test]
fn client_rects_include_nested_scroll_and_ancestor_individual_transforms() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#port{height:100px;width:200px;overflow:auto;translate:10px 20px}#target{height:40px;width:80px;translate:0 30px}</style><div id=port><div style='height:100px'></div><div id=target></div><div style='height:200px'></div></div>", 800.0);
    let port = doc.get_element_by_id("port").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let offset = doc.offset_top(target);
    doc.get_box_by_id_mut(port).unwrap().layout.scroll_top = 60.0;
    doc.scroll_y = 25.0;
    let rect = doc.get_bounding_client_rect(target).unwrap();
    assert_eq!(rect, Rect::new(10.0, 65.0, 80.0, 40.0));
    assert_eq!(doc.get_client_rects(target), vec![rect]);
    assert_eq!(doc.offset_top(target), offset);
    let port_rect = doc.get_bounding_client_rect(port).unwrap();
    assert_eq!(port_rect.y, -5.0, "own scroll must not move the scrollport");
}

#[test]
fn client_rects_compose_rotations_before_bounding_and_keep_fixed_boxes_stationary() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}#parent{width:80px;height:40px;transform:rotate(45deg)}#target{width:80px;height:40px;transform:rotate(-45deg)}#fixed{position:fixed;left:15px;top:20px;width:30px;height:40px}</style><div id=parent><div id=target></div></div><div style='position:absolute;top:100px;left:50px'><div id=fixed></div></div>", 800.0);
    let target = doc.get_element_by_id("target").unwrap();
    let rect = doc.get_bounding_client_rect(target).unwrap();
    for (actual, expected) in [(rect.x, 0.0), (rect.y, 0.0), (rect.w, 80.0), (rect.h, 40.0)] {
        assert!((actual - expected).abs() < 0.01, "{rect:?}");
    }
    let fixed = doc.get_element_by_id("fixed").unwrap();
    let before = doc.get_bounding_client_rect(fixed).unwrap();
    doc.scroll_y = 120.0;
    assert_eq!(doc.get_bounding_client_rect(fixed), Some(before));
}

#[test]
fn individual_transforms_capture_fixed_client_rects_and_resolve_root_units() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>html{font-size:20px}body{margin:0}#port{height:100px;width:200px;overflow:auto;translate:10px 1rem}#target{position:fixed;left:5px;top:30px;width:10px;height:10px}</style><div id=port><div id=target></div><div style='height:300px'></div></div>", 800.0);
    let port = doc.get_element_by_id("port").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    doc.get_box_by_id_mut(port).unwrap().layout.scroll_top = 10.0;
    doc.scroll_y = 25.0;
    assert_eq!(
        doc.get_bounding_client_rect(target),
        Some(Rect::new(15.0, 15.0, 10.0, 10.0))
    );
}

#[test]
fn client_rect_percentage_transforms_use_the_paint_reference_box() {
    let mut renderer = crate::Renderer::new();
    for (reference, shift) in [
        ("content-box", 100.0),
        ("fill-box", 100.0),
        ("border-box", 130.0),
        ("stroke-box", 130.0),
        ("view-box", 130.0),
    ] {
        let doc = renderer.load_html(&format!("<style>body{{margin:0}}#target{{width:100px;height:30px;padding:10px;border:5px solid black;transform-box:{reference};translate:100% 0}}</style><div id=target></div>"), 800.0);
        let id = doc.get_element_by_id("target").unwrap();
        let rect = doc.get_bounding_client_rect(id).unwrap();
        assert_eq!(rect, Rect::new(shift, 0.0, 130.0, 60.0), "{reference}");
    }
}

#[test]
fn dom_line_break_exposes_a_zero_width_fragment_at_the_line_end() {
    for direction in ["ltr", "rtl"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<style>body{{margin:0}}#pane{{width:240px;font-size:16px;line-height:24px;direction:{direction}}}</style><div id=pane><span id=before>first</span><br id=break><span id=after>second</span></div>"), 800.0);
        let pane = doc.get_element_by_id("pane").unwrap();
        let br = doc.get_element_by_id("break").unwrap();
        let before = doc.get_element_by_id("before").unwrap();
        let lines = &doc.get_node(pane).unwrap().layout.line_cache;
        assert_eq!(lines.len(), 2);
        let rects = doc.get_client_rects(br);
        assert_eq!(rects.len(), 1, "{direction}: {rects:?}");
        assert_eq!(rects[0].w, 0.0);
        assert!(rects[0].h > 0.0);
        let expected_x = if direction == "rtl" { lines[0].x } else { lines[0].x + lines[0].width };
        assert!((rects[0].x - expected_x).abs() < 0.01, "{direction}: {rects:?}, {lines:?}");
        let before_rect = doc.get_client_rects(before)[0];
        assert_eq!(rects[0].y, before_rect.y);
        assert_eq!(rects[0].h, before_rect.h);
    }
}

#[test]
fn dom_break_owner_typography_updates_in_a_streamed_paragraph() {
    let mut frame = crate::EngineFrame::empty(320.0, 160.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>body{margin:0}#pane{width:240px;font-size:16px;line-height:24px}</style><body><div id=pane><span id=owner>first<br id=break>second</span></div>"#);
    frame.update_frame();
    let pane = frame.doc.get_element_by_id("pane").unwrap();
    let br = frame.doc.get_element_by_id("break").unwrap();
    let initial = frame.doc.get_client_rects(br)[0];
    frame.feed_html_chunk(br#"<style>#break{font-size:32px;line-height:40px;position:relative;left:20px;padding:10px;border:2px solid red}</style>"#);
    frame.update_frame();
    assert_eq!(frame.doc.get_client_rects(br)[0], initial);
    assert_eq!(frame.doc.get_node(pane).unwrap().layout.line_cache[0].height, 24.0);
    frame.feed_html_chunk(br#"<style>#owner{font-size:32px;line-height:40px}</style>"#);
    frame.update_frame();
    let updated = frame.doc.get_client_rects(br)[0];
    assert_eq!(frame.doc.get_element_by_id("break"), Some(br));
    assert!(updated.h > initial.h, "{initial:?} -> {updated:?}");
    let lines = &frame.doc.get_node(pane).unwrap().layout.line_cache;
    assert!(lines[0].height >= 40.0, "{lines:?}");
    assert!(lines[1].y >= lines[0].y + 40.0, "{lines:?}");
    assert_eq!(updated.w, 0.0);
}

#[test]
fn consecutive_dom_break_fragments_follow_lines_and_relative_ancestors() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0}#pane{width:240px;font-size:16px;line-height:24px}#owner{position:relative;left:7px;top:3px}</style><div id=pane><span id=owner><br id=first><br id=second></span>end</div>", 800.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let a = doc.get_client_rects(first)[0];
    let b = doc.get_client_rects(second)[0];
    assert_eq!((a.x, b.x), (7.0, 7.0));
    assert!((b.y - a.y - 24.0).abs() < 0.01, "{a:?}, {b:?}");
    assert!(a.h > 0.0 && b.h > 0.0);
}

#[test]
fn get_client_rects_returns_fragments_for_wrapped_inline_descendant() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(
        "<style>body{margin:0} #p{width:45px;font-size:16px;font-family:sans-serif}</style>\
         <p id=p><span id=s>alpha beta gamma</span></p>",
        800.0,
    );
    let span = doc.get_element_by_id("s").expect("span");
    let rects = doc.get_client_rects(span);

    assert!(
        rects.len() >= 2,
        "wrapped inline descendant should expose one client rect per line fragment, got {rects:?}"
    );
    assert!(
        rects.iter().all(|r| r.w > 0.0 && r.h > 0.0),
        "inline descendant fragments should be non-empty: {rects:?}"
    );
}

#[test]
fn query_selector_descendant() {
    let doc = parse_html(r#"<div><ul><li>item</li></ul></div>"#);
    let li = doc.query_selector("div li");
    assert!(li.is_some());
    assert_eq!(doc.tag_name(li.unwrap()), Some("li"));
}

#[test]
fn query_selector_all_returns_all_matches() {
    let doc = parse_html("<ul><li>a</li><li>b</li><li>c</li></ul>");
    let items = doc.query_selector_all("li");
    assert_eq!(items.len(), 3);
    for &id in &items {
        assert_eq!(doc.tag_name(id), Some("li"));
    }
}

#[test]
fn query_selector_returns_none_for_no_match() {
    let doc = parse_html("<div>hello</div>");
    assert!(doc.query_selector("span").is_none());
    assert!(doc.query_selector_all("span").is_empty());
}

// ── Read ───────────────────────────────────────────────────────────────────

#[test]
fn dom_tag_returns_tag_name() {
    let doc = parse_html("<div><p>hi</p></div>");
    let p = doc.query_selector("p").unwrap();
    assert_eq!(doc.tag_name(p), Some("p"));
}

#[test]
fn dom_get_attribute_returns_value() {
    let doc = parse_html(r#"<a href="/link" title="tip">click</a>"#);
    let a = doc.query_selector("a").unwrap();
    assert_eq!(doc.get_attribute(a, "href"), Some("/link".to_string()));
    assert_eq!(doc.get_attribute(a, "title"), Some("tip".to_string()));
    assert_eq!(doc.get_attribute(a, "missing"), None);
}

#[test]
fn dom_text_content_collects_all_text() {
    let doc = parse_html("<div>Hello <span>World</span>!</div>");
    let div = doc.query_selector("div").unwrap();
    let text = doc.text_content(div);
    assert!(text.contains("Hello"));
    assert!(text.contains("World"));
}

#[test]
fn dom_parent_and_children() {
    let doc = parse_html("<ul><li>a</li><li>b</li></ul>");
    let ul = doc.query_selector("ul").unwrap();
    let children = doc.child_nodes(ul);
    assert_eq!(children.len(), 2);

    for &child_id in &children {
        assert_eq!(doc.parent_node(child_id), ul);
    }
}

#[test]
fn dom_sibling_navigation() {
    let doc = parse_html("<div><span>a</span><p>b</p><em>c</em></div>");
    let span = doc.query_selector("span").unwrap();
    let p = doc.query_selector("p").unwrap();
    let em = doc.query_selector("em").unwrap();

    assert_eq!(doc.next_sibling(span), p);
    assert_eq!(doc.next_sibling(p), em);
    assert_eq!(doc.next_sibling(em), 0);

    assert_eq!(doc.previous_sibling(em), p);
    assert_eq!(doc.previous_sibling(p), span);
    assert_eq!(doc.previous_sibling(span), 0);
}

// ── Mutate ─────────────────────────────────────────────────────────────────

#[test]
fn create_and_append_element() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();

    let p = doc.create_element("p");
    assert!(p != 0);
    doc.append_child(div, p);

    // Verify in arena
    let children = doc.child_nodes(div);
    assert_eq!(children.len(), 1);
    assert_eq!(children[0], p);
    assert_eq!(doc.tag_name(p), Some("p"));

    // Verify in WebCore tree
    let div_box = doc.get_box_by_id(div).unwrap();
    assert_eq!(div_box.children.len(), 1);
    assert_eq!(div_box.children[0].tag, "p");
    assert_eq!(div_box.children[0].node_id, p);
}

#[test]
fn create_and_append_text() {
    let mut doc = parse_html("<p></p>");
    let p = doc.query_selector("p").unwrap();

    let text = doc.create_text_node("Hello World");
    doc.append_child(p, text);

    assert_eq!(doc.text_content(p), "Hello World");

    let p_box = doc.get_box_by_id(p).unwrap();
    assert_eq!(p_box.children.len(), 1);
    assert_eq!(p_box.children[0].text, "Hello World");
}

#[test]
fn insert_before_works() {
    let mut doc = parse_html("<ul><li>b</li></ul>");
    let ul = doc.query_selector("ul").unwrap();
    let li_b = doc.query_selector("li").unwrap();

    let li_a = doc.create_element("li");
    doc.insert_before(ul, li_a, li_b);

    let children = doc.child_nodes(ul);
    assert_eq!(children.len(), 2);
    assert_eq!(children[0], li_a);
    assert_eq!(children[1], li_b);

    // WebCore tree matches
    let ul_box = doc.get_box_by_id(ul).unwrap();
    assert_eq!(ul_box.children.len(), 2);
    assert_eq!(ul_box.children[0].node_id, li_a);
    assert_eq!(ul_box.children[1].node_id, li_b);
}

#[test]
fn remove_child_works() {
    let mut doc = parse_html("<ul><li>a</li><li>b</li><li>c</li></ul>");
    let ul = doc.query_selector("ul").unwrap();
    let items = doc.query_selector_all("li");
    assert_eq!(items.len(), 3);

    // Remove middle item
    doc.remove_child(items[1]);

    let remaining = doc.child_nodes(ul);
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0], items[0]);
    assert_eq!(remaining[1], items[2]);

    // WebCore tree matches
    let ul_box = doc.get_box_by_id(ul).unwrap();
    assert_eq!(ul_box.children.len(), 2);
}

#[test]
fn set_attribute_updates_both_trees() {
    let mut doc = parse_html(r#"<div id="target"></div>"#);
    let div = doc.get_element_by_id("target").unwrap();

    doc.set_attribute(div, "data-value", "42");

    // Arena updated
    assert_eq!(doc.get_attribute(div, "data-value"), Some("42".to_string()));

    // WebCore updated
    let div_box = doc.get_box_by_id(div).unwrap();
    assert_eq!(
        div_box.attributes.get("data-value").map(|s| s.as_str()),
        Some("42")
    );
}

#[test]
fn remove_attribute_updates_both_trees() {
    let mut doc = parse_html(r#"<div id="target" data-x="old"></div>"#);
    let div = doc.get_element_by_id("target").unwrap();

    doc.remove_attribute(div, "data-x");

    assert_eq!(doc.get_attribute(div, "data-x"), None);
    let div_box = doc.get_box_by_id(div).unwrap();
    assert!(!div_box.attributes.contains_key("data-x"));
}

#[test]
fn set_text_content_replaces_children() {
    let mut doc = parse_html("<div><p>old</p><span>stuff</span></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_text_content(div, "new text only");

    assert_eq!(doc.text_content(div), "new text only");
    // **DOM §4.4 "string replace all": the children are replaced by ONE Text
    // node** — not by a string parked on the element.
    //
    // This asserted `0` and `div_box.text`, which is what the implementation
    // did and not what the DOM says. It matters beyond tidiness: layout reads a
    // box's own `text` only for a text node and a pseudo-element, so text
    // written this way was in the DOM, in `textContent` and in `outerHTML` and
    // painted NOWHERE. Every caption of every .NET control arrives exactly this
    // way, and every one of them rendered as an empty rectangle.
    let children = doc.child_nodes(div);
    assert_eq!(children.len(), 1);
    assert_eq!(doc.node_type(children[0]), 3, "the child is a Text node");

    let div_box = doc.get_box_by_id(div).unwrap();
    assert_eq!(div_box.children.len(), 1);
    assert_eq!(div_box.children[0].text, "new text only");

    // Empty text is the spec's null case: children removed, nothing inserted.
    doc.style_dirty = false;
    doc.set_text_content(div, "");
    assert_eq!(doc.child_nodes(div).len(), 0);
    assert!(
        doc.style_dirty,
        "empty replacement must invalidate :empty styles"
    );
}

#[test]
fn detached_table_rows_remain_queryable_after_text_replacement() {
    let mut doc = parse_html("<html><body></body></html>");
    let grid = doc.create_element("div");
    let table = doc.create_element("table");
    let body = doc.create_element("tbody");
    doc.append_child(grid, table);
    doc.append_child(table, body);

    for value in ["old", "new"] {
        doc.set_text_content(body, "");
        let row = doc.create_element("tr");
        let cell = doc.create_element("td");
        doc.set_text_content(cell, value);
        doc.append_child(row, cell);
        doc.append_child(body, row);
        assert_eq!(doc.query_selector_all_within(grid, "tbody tr"), vec![row]);
        assert_eq!(doc.query_selector_all_within(row, "td"), vec![cell]);
        assert_eq!(doc.text_content(cell), value);
    }
}

#[test]
fn set_inner_html_parses_and_replaces() {
    let mut doc = parse_html(r#"<div id="container">old</div>"#);
    let div = doc.get_element_by_id("container").unwrap();

    doc.set_inner_html(div, "<p>new</p><span>content</span>");

    let children = doc.child_nodes(div);
    assert_eq!(children.len(), 2);
    assert_eq!(doc.tag_name(children[0]), Some("p"));
    assert_eq!(doc.tag_name(children[1]), Some("span"));

    let div_box = doc.get_box_by_id(div).unwrap();
    assert_eq!(div_box.children.len(), 2);
    assert_eq!(div_box.children[0].tag, "p");
    assert_eq!(div_box.children[1].tag, "span");
}

// ── classList ──────────────────────────────────────────────────────────────

#[test]
fn class_list_add_and_contains() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();

    assert!(!doc.class_list_contains(div, "active"));
    doc.class_list_add(div, "active");
    assert!(doc.class_list_contains(div, "active"));

    // Adding again doesn't duplicate
    doc.class_list_add(div, "active");
    assert_eq!(doc.get_attribute(div, "class"), Some("active".to_string()));
}

#[test]
fn class_token_boundaries_agree_with_dom_queries_and_token_list() {
    let mut doc = crate::parse_html("<div id=joined class='alpha&#160;beta'></div><div id=separate class='alpha beta'></div>");
    let joined = doc.get_element_by_id("joined").unwrap();
    let separate = doc.get_element_by_id("separate").unwrap();
    assert_eq!(doc.get_elements_by_class_name("alpha beta"), vec![separate]);
    assert_eq!(doc.get_elements_by_class_name("alpha\u{a0}beta"), vec![joined]);
    assert!(!doc.class_list_contains(joined, "alpha"));
    assert!(doc.class_list_contains(joined, "alpha\u{a0}beta"));
    assert!(doc.class_list(joined).contains("alpha\u{a0}beta"));
    doc.class_list_add(joined, "alpha");
    assert_eq!(doc.class_list(joined).length(), 2);
    doc.class_list_remove(joined, "alpha");
    assert_eq!(doc.get_attribute(joined, "class").as_deref(), Some("alpha\u{a0}beta"));
    assert_eq!(doc.query_selector_all(".alpha\\a0 beta"), vec![joined]);
}

#[test]
fn class_list_remove() {
    let mut doc = parse_html(r#"<div class="a b c"></div>"#);
    let div = doc.query_selector("div").unwrap();

    doc.class_list_remove(div, "b");
    assert!(!doc.class_list_contains(div, "b"));
    assert!(doc.class_list_contains(div, "a"));
    assert!(doc.class_list_contains(div, "c"));
}

#[test]
fn class_list_toggle() {
    let mut doc = parse_html(r#"<div class="on"></div>"#);
    let div = doc.query_selector("div").unwrap();

    let result = doc.class_list_toggle(div, "on");
    assert!(!result); // was present, now removed
    assert!(!doc.class_list_contains(div, "on"));

    let result = doc.class_list_toggle(div, "on");
    assert!(result); // was absent, now added
    assert!(doc.class_list_contains(div, "on"));
}

// ── Inline style ───────────────────────────────────────────────────────────

#[test]
fn set_and_get_style_property() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(div, "color", "red");
    assert_eq!(
        doc.get_style_property(div, "color"),
        Some("red".to_string())
    );

    doc.set_style_property(div, "font-size", "16px");
    assert_eq!(
        doc.get_style_property(div, "font-size"),
        Some("16px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "color"),
        Some("red".to_string())
    );
}

#[test]
fn changing_background_image_drops_stale_pixels() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();
    doc.set_style_property(div, "background-image", "url(first.png)");
    doc.find_webcore_mut(div).unwrap().bg_image_data = Some(std::sync::Arc::new(vec![0; 4]));

    doc.set_style_property(div, "color", "red");
    assert!(doc.find_webcore_mut(div).unwrap().bg_image_data.is_some());
    doc.set_style_property(div, "background-image", "url(first.png)");
    assert!(doc.find_webcore_mut(div).unwrap().bg_image_data.is_some());

    doc.set_style_property(div, "background-image", "url(second.png)");
    assert!(doc.find_webcore_mut(div).unwrap().bg_image_data.is_none());

    doc.find_webcore_mut(div).unwrap().bg_image_data = Some(std::sync::Arc::new(vec![0; 4]));
    doc.set_style_property(div, "background", "url(third.png)");
    assert!(doc.find_webcore_mut(div).unwrap().bg_image_data.is_none());
}

#[test]
fn set_style_property_overwrites() {
    let mut doc = parse_html(r#"<div style="color: blue"></div>"#);
    let div = doc.query_selector("div").unwrap();

    assert_eq!(
        doc.get_style_property(div, "color"),
        Some("blue".to_string())
    );
    doc.set_style_property(div, "color", "red");
    assert_eq!(
        doc.get_style_property(div, "color"),
        Some("red".to_string())
    );
}

#[test]
fn set_style_property_ignores_unknown_properties_but_keeps_custom_properties() {
    let mut doc = parse_html(r#"<div style="color: blue"></div>"#);
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(div, "colour", "red");
    assert_eq!(doc.get_style_property(div, "colour"), None);
    assert!(!doc.get_attribute(div, "style").unwrap().contains("colour"));

    doc.set_style_property(div, "--brand-color", "red");
    assert_eq!(
        doc.get_style_property(div, "--brand-color"),
        Some("red".to_string())
    );
}

#[test]
fn inline_style_property_value_strips_important_priority() {
    let doc = parse_html(r#"<div style="color: red !important; width: 10px"></div>"#);
    let div = doc.query_selector("div").unwrap();

    assert_eq!(
        doc.get_style_property(div, "color"),
        Some("red".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "color"),
        Some("important".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "width"),
        Some("10px".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "width"),
        Some(String::new())
    );
}

#[test]
fn set_style_property_serializes_trailing_semicolons() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(div, "color", "red");
    assert_eq!(
        doc.get_attribute(div, "style").as_deref(),
        Some("color: red;")
    );

    doc.set_style_property(div, "font-size", "16px");
    assert_eq!(
        doc.get_attribute(div, "style").as_deref(),
        Some("color: red; font-size: 16px;")
    );
}

#[test]
fn break_alias_cssom_shares_values_priority_and_removal() {
    for (legacy, modern, value, expected) in [
        ("page-break-before", "break-before", "always", "page"),
        ("page-break-after", "break-after", "left", "left"),
        ("page-break-inside", "break-inside", "avoid", "avoid"),
    ] {
        let mut doc = parse_html("<div id=target></div>");
        let target = doc.get_element_by_id("target").unwrap();
        doc.set_style_property(target, legacy, &format!("{value} !important"));
        assert_eq!(doc.get_style_property(target, modern).as_deref(), Some(expected));
        assert_eq!(doc.get_style_property(target, legacy).as_deref(), Some(value));
        assert_eq!(doc.get_style_property_priority(target, legacy).as_deref(), Some("important"));
        assert_eq!(doc.style_property_len(target), 1);
        assert_eq!(doc.style_property_item(target, 0).as_deref(), Some(modern));
        doc.set_style_property(target, modern, "auto");
        assert_eq!(doc.get_style_property(target, legacy).as_deref(), Some("auto"));
        assert_eq!(doc.get_style_property_priority(target, legacy).as_deref(), Some(""));
        assert_eq!(doc.remove_style_property(target, legacy).as_deref(), Some("auto"));
        assert_eq!(doc.get_style_property(target, modern), None);
        doc.set_style_property(target, legacy, value);
        assert_eq!(doc.remove_style_property(target, modern).as_deref(), Some(expected));
        doc.set_style_property(target, legacy, value);
        assert_eq!(doc.remove_style_property(target, legacy).as_deref(), Some(value));
        doc.set_style_property(target, legacy, value);
        doc.set_style_property(target, legacy, "");
        assert_eq!(doc.style_property_len(target), 0);
    }
}

#[test]
fn break_alias_cssom_parses_authored_order_and_rejects_invalid_writes() {
    let mut doc = parse_html("<div id=t style='color:red;page-break-before:always!important;break-before:column;page-break-before:unknown'></div>");
    let target = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.get_style_property(target, "break-before").as_deref(), Some("page"));
    assert_eq!(doc.style_property_len(target), 2);
    doc.set_style_property(target, "page-break-before", "column");
    doc.set_style_property(target, "break-before", "unknown");
    assert_eq!(doc.get_style_property(target, "break-before").as_deref(), Some("page"));
    doc.set_style_property(target, "break-before", "column");
    assert_eq!(doc.get_style_property(target, "page-break-before").as_deref(), Some(""));
    assert_eq!(doc.get_style_property(target, "color").as_deref(), Some("red"));
    doc.set_style_property(target, "page-break-before", r"/*a*/a\6c ways/*b*/");
    assert_eq!(doc.get_style_property(target, "break-before").as_deref(), Some("page"));
    doc.set_style_property(target, "page-break-before", "inherit");
    assert_eq!(doc.get_style_property(target, "break-before").as_deref(), Some("inherit"));
    assert_eq!(doc.get_style_property(target, "page-break-before").as_deref(), Some("inherit"));
}

#[test]
fn break_alias_cssom_preserves_source_order_across_all_resets() {
    for source in [
        "page-break-before:always;all:initial;break-before:column",
        "page-break-before:always;all:initial",
    ] {
        let mut doc = parse_html(&format!("<div id=t style='{source}'></div>"));
        let target = doc.get_element_by_id("t").unwrap();
        if source.ends_with("column") {
            doc.set_style_property(target, "color", "red");
        } else {
            doc.set_style_property(target, "break-before", "column");
        }
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        assert_eq!(doc.computed_style_property_current(target, "break-before"), "column");
    }
}

#[test]
fn break_alias_cssom_retains_pending_legacy_substitution() {
    let mut doc = parse_html("<div id=t style='--value:always'></div>");
    let target = doc.get_element_by_id("t").unwrap();
    doc.set_style_property(target, "page-break-before", "var(--value) !important");
    assert_eq!(doc.get_style_property(target, "page-break-before").as_deref(), Some("var(--value)"));
    assert_eq!(doc.get_style_property(target, "break-before").as_deref(), Some(""));
    assert_eq!(doc.style_property_item(target, 1).as_deref(), Some("break-before"));
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(doc.computed_style_property_current(target, "break-before"), "page");
    doc.set_style_property(target, "color", "red");
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(doc.computed_style_property_current(target, "break-before"), "page");
    assert_eq!(doc.remove_style_property(target, "break-before").as_deref(), Some(""));
    assert_eq!(doc.get_style_property(target, "page-break-before"), None);
}

#[test]
fn remove_style_property() {
    let mut doc = parse_html(r#"<div style="color: red; font-size: 14px"></div>"#);
    let div = doc.query_selector("div").unwrap();

    assert_eq!(
        doc.remove_style_property(div, "color"),
        Some("red".to_string())
    );
    assert_eq!(doc.get_style_property(div, "color"), None);
    assert_eq!(
        doc.get_style_property(div, "font-size"),
        Some("14px".to_string())
    );
}

#[test]
fn inline_style_enumerates_items_and_remove_returns_old_value() {
    let mut doc = parse_html(r#"<div style="color: red !important; margin-left: 2px"></div>"#);
    let div = doc.query_selector("div").unwrap();

    assert_eq!(doc.style_property_len(div), 2);
    assert_eq!(doc.style_property_item(div, 0), Some("color".to_string()));
    assert_eq!(
        doc.style_property_item(div, 1),
        Some("margin-left".to_string())
    );
    assert_eq!(doc.style_property_item(div, 2), None);

    assert_eq!(
        doc.remove_style_property(div, "color"),
        Some("red".to_string())
    );
    assert_eq!(doc.remove_style_property(div, "missing"), None);
    assert_eq!(
        doc.get_attribute(div, "style").as_deref(),
        Some("margin-left: 2px;")
    );
}

#[test]
fn document_stylesheet_rules_can_be_inserted_deleted_and_recascaded() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>p { color: red; }</style><p id=p>x</p>", 400.0);
    let p = doc.get_element_by_id("p").unwrap();

    assert_eq!(doc.style_sheet_len(), 1);
    let rule_count = doc.style_sheet_css_rules(0).unwrap().len();
    assert!(
        doc.style_sheet_css_rules(0)
            .unwrap()
            .contains(&"p { color: red; }".to_string()),
        "the aggregate document stylesheet should expose author rules"
    );
    assert_eq!(
        doc.insert_style_sheet_rule(0, "p { color: blue; }", rule_count),
        Ok(rule_count)
    );

    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 0, 255)");

    assert_eq!(doc.delete_style_sheet_rule(0, rule_count), Ok(()));
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(255, 0, 0)");

    assert_eq!(
        doc.insert_style_sheet_rule(1, "p { color: green; }", 0),
        Err("IndexSizeError".to_string())
    );
}

#[test]
fn inline_style_parser_keeps_semicolons_inside_url_and_strings() {
    let mut doc = parse_html(
        r#"<div style='background-image: url("data:image/svg+xml;base64,AAAA"); content: "a;b"; color: red'></div>"#,
    );
    let div = doc.query_selector("div").unwrap();

    assert_eq!(
        doc.get_style_property(div, "background-image").as_deref(),
        Some(r#"url("data:image/svg+xml;base64,AAAA")"#)
    );
    assert_eq!(
        doc.get_style_property(div, "content").as_deref(),
        Some(r#""a;b""#)
    );

    doc.set_style_property(div, "color", "blue");
    let style = doc.get_attribute(div, "style").unwrap();
    assert!(style.contains(r#"background-image: url("data:image/svg+xml;base64,AAAA");"#));
    assert!(style.contains(r#"content: "a;b";"#));
    assert!(style.contains("color: blue;"));
}

#[test]
fn set_style_property_expands_box_and_pair_shorthands() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(div, "margin", "10px 20px");
    assert_shorthand_serialization_round_trips(&doc, div, "margin", "10px 20px");
    assert_eq!(
        doc.get_style_property(div, "margin-top"),
        Some("10px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "margin-right"),
        Some("20px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "margin-bottom"),
        Some("10px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "margin-left"),
        Some("20px".to_string())
    );

    doc.set_style_property(div, "gap", "4px 8px !important");
    assert_shorthand_serialization_round_trips(&doc, div, "gap", "4px 8px !important");
    assert_eq!(
        doc.get_style_property(div, "row-gap"),
        Some("4px".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "row-gap"),
        Some("important".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "column-gap"),
        Some("8px".to_string())
    );

    doc.set_style_property(div, "border", "2px solid red !important");
    assert_shorthand_serialization_round_trips(&doc, div, "border", "2px solid red !important");
    assert_eq!(
        doc.get_style_property(div, "border-top-width"),
        Some("2px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-right-style"),
        Some("solid".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-bottom-color"),
        Some("red".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "border-left-width"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "border-left", "thick dashed blue");
    assert_eq!(
        doc.get_style_property(div, "border-left-width"),
        Some("thick".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-left-style"),
        Some("dashed".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-left-color"),
        Some("blue".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-right-style"),
        Some("solid".to_string())
    );

    doc.set_style_property(div, "outline", "3px dotted green");
    assert_shorthand_serialization_round_trips(&doc, div, "outline", "3px dotted green");
    assert_eq!(
        doc.get_style_property(div, "outline-width"),
        Some("3px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "outline-style"),
        Some("dotted".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "outline-color"),
        Some("green".to_string())
    );

    doc.set_style_property(div, "columns", "120px 3 !important");
    assert_shorthand_serialization_round_trips(&doc, div, "columns", "120px 3 !important");
    assert_eq!(
        doc.get_style_property(div, "column-width"),
        Some("120px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "column-count"),
        Some("3".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "column-count"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "column-rule", "4px dashed blue");
    assert_shorthand_serialization_round_trips(&doc, div, "column-rule", "4px dashed blue");
    assert_eq!(
        doc.get_style_property(div, "column-rule-width"),
        Some("4px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "column-rule-style"),
        Some("dashed".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "column-rule-color"),
        Some("rgb(0, 0, 255)".to_string())
    );

    for value in ["solid", "2px dotted currentcolor"] {
        doc.set_style_property(div, "column-rule", value);
        assert_eq!(doc.get_style_property(div, "column-rule-color").as_deref(), Some("currentcolor"));
    }
    doc.set_style_property(div, "column-rule", "solid");
    assert_eq!(doc.get_style_property(div, "column-rule-width").as_deref(), Some("3px"));

    doc.set_style_property(div, "margin", "");
    assert_eq!(doc.get_style_property(div, "margin-top"), None);
    assert_eq!(doc.get_style_property(div, "margin-left"), None);
    assert_eq!(
        doc.get_style_property(div, "row-gap"),
        Some("4px".to_string())
    );
}

#[test]
fn set_style_property_font_uses_checked_tokens_and_preserves_relative_values() {
    let mut doc = parse_html("<div id=parent style='font-weight:100'><p id=child style='font:italic 20px/2 serif'></p></div>");
    let id = doc.get_element_by_id("child").unwrap();
    let before = doc.get_attribute(id, "style");
    for invalid in ["italic italic 16px serif", "16px/invalid serif", "16px serif,"] {
        doc.set_style_property(id, "font", invalid);
        assert_eq!(doc.get_attribute(id, "style"), before, "{invalid}");
    }
    doc.set_style_property(id, "font", r#"bolder calc(12px + 8px)/calc(1 + .5) "serif", monospace"#);
    assert_eq!(doc.get_style_property(id, "font-weight").as_deref(), Some("bolder"));
    assert_eq!(doc.get_style_property(id, "line-height").as_deref(), Some("1.5"));
    assert_eq!(doc.get_style_property(id, "font-family").as_deref(), Some(r#""serif", monospace"#));
    assert_eq!(doc.computed_style_property(id, "font-weight"), "400");
    doc.set_style_property(id, "font", "20px/1.5em serif");
    assert_eq!(doc.get_style_property(id, "line-height").as_deref(), Some("1.5em"));
}

#[test]
fn set_style_property_expands_font_shorthand() {
    let mut doc = parse_html("<div style='font-variant-numeric: tabular-nums;'></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "font",
        r#"italic small-caps 700 condensed 16px/20px "A B" !important"#,
    );

    assert_shorthand_serialization_round_trips(&doc, div, "font", r#"italic small-caps 700 condensed 16px/20px "A B" !important"#);
    assert_eq!(
        doc.get_style_property(div, "font-style"),
        Some("italic".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-variant"),
        Some("small-caps".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-weight"),
        Some("700".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-stretch"),
        Some("condensed".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-size"),
        Some("16px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "line-height"),
        Some("20px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-family"),
        Some(r#""A B""#.to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "font-family"),
        Some("important".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "font-variant-numeric"),
        Some("normal".to_string())
    );

    doc.set_style_property(div, "font", "");
    assert_eq!(doc.get_style_property(div, "font-size"), None);
    assert_eq!(doc.get_style_property(div, "font-variant-numeric"), None);
}

#[test]
fn set_style_property_expands_background_shorthand() {
    let mut doc = parse_html(
        "<div style='background-position: 10px 20px; background-blend-mode: multiply;'></div>",
    );
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "background",
        r#"red url("hero.png") left top / cover no-repeat fixed content-box padding-box !important"#,
    );

    assert_shorthand_serialization_round_trips(&doc, div, "background", r#"red url("hero.png") left top / cover no-repeat fixed content-box padding-box !important"#);
    assert_eq!(
        doc.get_style_property(div, "background-color"),
        Some("rgb(255, 0, 0)".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-image"),
        Some(r#"url("hero.png")"#.to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-position"),
        Some("0% 0%".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-size"),
        Some("cover".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-repeat"),
        Some("no-repeat".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-attachment"),
        Some("fixed".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-origin"),
        Some("content-box".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-clip"),
        Some("padding-box".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "background-blend-mode"),
        Some("normal".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "background-image"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "background", "");
    assert_eq!(doc.get_style_property(div, "background-color"), None);
    assert_eq!(doc.get_style_property(div, "background-image"), None);
}

#[test]
fn set_style_property_expands_mask_shorthand() {
    let mut doc = parse_html("<div style='mask-position: left top; mask-repeat: repeat-x;'></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "mask",
        r#"url("mask.svg") no-repeat center / contain content-box border-box alpha exclude !important"#,
    );

    assert_shorthand_serialization_round_trips(&doc, div, "mask", r#"url("mask.svg") no-repeat center / contain content-box border-box alpha exclude !important"#);
    assert_eq!(
        doc.get_style_property(div, "mask-image"),
        Some(r#"url("mask.svg")"#.to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-repeat"),
        Some("no-repeat".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-position"),
        Some("center".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-size"),
        Some("contain".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-origin"),
        Some("content-box".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-clip"),
        Some("border-box".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-mode"),
        Some("alpha".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "mask-composite"),
        Some("exclude".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "mask-image"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "mask", "");
    assert_eq!(doc.get_style_property(div, "mask-image"), None);
    assert_eq!(doc.get_style_property(div, "mask-repeat"), None);
}

#[test]
fn set_style_property_keeps_all_mask_shorthand_layers() {
    let mut doc = parse_html("<div></div>");
    let div = doc.query_selector("div").unwrap();
    doc.set_style_property(
        div,
        "mask",
        "url(first.svg) no-repeat, none, url(last.svg) center",
    );
    assert_eq!(
        doc.get_style_property(div, "mask-image"),
        Some("url(\"first.svg\"), none, url(\"last.svg\")".to_string()),
    );
    assert_eq!(
        doc.get_style_property(div, "mask-repeat"),
        Some("no-repeat, repeat, repeat".to_string()),
    );
}

#[test]
fn set_style_property_expands_border_image_shorthand() {
    let mut doc = parse_html(
        "<div style='border-image-source: url(old.png); border-image-repeat: repeat;'></div>",
    );
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "border-image",
        "url(border.png) 30 fill / 10px / 2px round stretch !important",
    );

    assert_shorthand_serialization_round_trips(&doc, div, "border-image", "url(border.png) 30 fill / 10px / 2px round stretch !important");
    assert_eq!(
        doc.get_style_property(div, "border-image-source"),
        Some("url(border.png)".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-image-slice"),
        Some("30 fill".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-image-width"),
        Some("10px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-image-outset"),
        Some("2px".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "border-image-repeat"),
        Some("round stretch".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "border-image-source"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "border-image", "");
    assert_eq!(doc.get_style_property(div, "border-image-source"), None);
    assert_eq!(doc.get_style_property(div, "border-image-repeat"), None);
}

#[test]
fn set_style_property_expands_list_style_shorthand() {
    let mut doc = parse_html(
        "<ul><li style='list-style-position: outside; list-style-image: url(old.svg);'></li></ul>",
    );
    let li = doc.query_selector("li").unwrap();

    doc.set_style_property(
        li,
        "list-style",
        r#"inside square url("marker.svg") !important"#,
    );

    assert_shorthand_serialization_round_trips(&doc, li, "list-style", r#"inside square url("marker.svg") !important"#);
    assert_eq!(
        doc.get_style_property(li, "list-style-type"),
        Some("square".to_string())
    );
    assert_eq!(
        doc.get_style_property(li, "list-style-position"),
        Some("inside".to_string())
    );
    assert_eq!(
        doc.get_style_property(li, "list-style-image"),
        Some(r#"url("marker.svg")"#.to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(li, "list-style-image"),
        Some("important".to_string())
    );

    doc.set_style_property(li, "list-style", "");
    assert_eq!(doc.get_style_property(li, "list-style-type"), None);
    assert_eq!(doc.get_style_property(li, "list-style-image"), None);
}

#[test]
fn border_image_math_cssom_computes_types_and_retains_authored_values() {
    let mut doc = parse_html("<div id=box style='font-size:16px'></div>");
    let element = doc.get_element_by_id("box").unwrap();
    for (property, authored, computed) in [
        ("border-image-slice", "calc(2 + 1) fill", "3 fill"),
        ("border-image-slice", "calc(2 - 5)", "0"),
        ("border-image-slice", "calc(10% - 20%)", "0%"),
        ("border-image-width", "calc(2 + 1)", "3"),
        ("border-image-width", "calc(10px + 2px)", "12px"),
        ("border-image-width", "min(1em, 20px)", "16px"),
        ("border-image-width", "calc(5% + 5%)", "10%"),
        ("border-image-outset", "calc(3 - 1)", "2"),
        ("border-image-outset", "calc(10px - 20px)", "0px"),
        ("border-image-width", "2px 2px 2px 2px", "2px"),
    ] {
        doc.set_style_property(element, property, authored);
        assert_eq!(doc.get_style_property(element, property).as_deref(), Some(authored));
        assert_eq!(doc.computed_style_property(element, property), computed, "{property}: {authored}");
    }
}

#[test]
fn literal_list_style_strings_round_trip_through_inline_and_computed_cssom() {
    let mut doc = parse_html("<ul><li id=item>Text</li></ul>");
    let li = doc.get_element_by_id("item").unwrap();
    doc.set_style_property(li, "list-style", r#"inside "A\22 " none"#);
    assert_eq!(doc.get_style_property(li, "list-style-type"), Some(r#""A\"""#.to_string()));
    assert_eq!(doc.computed_style_property(li, "list-style-type"), r#""A\"""#);
    doc.set_style_property(li, "list-style", r#""none" outside"#);
    assert_eq!(doc.get_style_property(li, "list-style-type"), Some(r#""none""#.to_string()));
    assert_eq!(doc.computed_style_property(li, "list-style-type"), r#""none""#);
    doc.set_style_property(li, "list-style", r#""" inside"#);
    assert_eq!(doc.get_style_property(li, "list-style-type"), Some(r#""""#.to_string()));
    assert_eq!(doc.computed_style_property(li, "list-style-type"), r#""""#);
}

#[test]
fn set_style_property_expands_transition_shorthand() {
    let mut doc =
        parse_html("<div style='transition-duration: 4s; transition-property: width;'></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "transition",
        "opacity 200ms ease-in 50ms, display 1s step-end allow-discrete !important",
    );

    assert_shorthand_serialization_round_trips(&doc, div, "transition", "opacity 200ms ease-in 50ms, display 1s step-end allow-discrete !important");
    assert_eq!(
        doc.get_style_property(div, "transition-property"),
        Some("opacity, display".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "transition-duration"),
        Some("200ms, 1s".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "transition-timing-function"),
        Some("ease-in, step-end".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "transition-delay"),
        Some("50ms, 0s".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "transition-behavior"),
        Some("normal, allow-discrete".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "transition-property"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "transition", "none");
    assert_eq!(
        doc.get_style_property(div, "transition-property"),
        Some("none".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "transition-duration"),
        Some("0s".to_string())
    );
}

#[test]
fn set_style_property_expands_animation_shorthand() {
    let mut doc = parse_html("<div style='animation-duration: 4s; animation-name: old;'></div>");
    let div = doc.query_selector("div").unwrap();

    doc.set_style_property(
        div,
        "animation",
        "fade 200ms ease-in 50ms infinite alternate both paused, slide 1s step-end 2 reverse forwards running !important",
    );

    assert_shorthand_serialization_round_trips(&doc, div, "animation", "fade 200ms ease-in 50ms infinite alternate both paused, slide 1s step-end 2 reverse forwards running !important");
    assert_eq!(
        doc.get_style_property(div, "animation-name"),
        Some("fade, slide".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-duration"),
        Some("200ms, 1s".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-timing-function"),
        Some("ease-in, step-end".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-delay"),
        Some("50ms, 0s".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-iteration-count"),
        Some("infinite, 2".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-direction"),
        Some("alternate, reverse".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-fill-mode"),
        Some("both, forwards".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-play-state"),
        Some("paused, running".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-composition"),
        Some("replace".to_string())
    );
    assert_eq!(
        doc.get_style_property_priority(div, "animation-name"),
        Some("important".to_string())
    );

    doc.set_style_property(div, "animation", "none");
    assert_eq!(
        doc.get_style_property(div, "animation-name"),
        Some("none".to_string())
    );
    assert_eq!(
        doc.get_style_property(div, "animation-duration"),
        Some("0s".to_string())
    );
}

// ── Layout queries ─────────────────────────────────────────────────────────

#[test]
fn dom_offset_returns_zero_without_layout() {
    let doc = parse_html("<div>hi</div>");
    let div = doc.query_selector("div").unwrap();
    // Without layout pass, dimensions are 0
    assert_eq!(doc.offset_width(div), 0.0);
    assert_eq!(doc.offset_height(div), 0.0);
}

// ── Move existing node ─────────────────────────────────────────────────────

#[test]
fn append_child_moves_existing_node() {
    let mut doc = parse_html("<div><p>a</p></div><section></section>");
    let p = doc.query_selector("p").unwrap();
    let section = doc.query_selector("section").unwrap();
    let div = doc.query_selector("div").unwrap();

    // Move <p> from <div> to <section>
    doc.append_child(section, p);

    // div should have 0 children
    assert_eq!(doc.child_nodes(div).len(), 0);
    // section should have 1 child
    let sec_children = doc.child_nodes(section);
    assert_eq!(sec_children.len(), 1);
    assert_eq!(sec_children[0], p);
    assert_eq!(doc.parent_node(p), section);
}

// ── Dirty flags ────────────────────────────────────────────────────────────

#[test]
fn attribute_mutation_sets_dirty_flag() {
    let mut doc = parse_html(r#"<div id="target"></div>"#);
    let div = doc.get_element_by_id("target").unwrap();

    // Clear dirty flags
    doc.arena.get_mut(NodeId(div)).dirty = crate::dom::arena::DirtyFlags::NONE;

    doc.set_attribute(div, "class", "active");

    // Should be style-dirty now
    assert!(
        doc.arena
            .get(NodeId(div))
            .dirty
            .contains(crate::dom::arena::DirtyFlags::STYLE)
    );
}

// ─── WHATWG conformance ─────────────────────────────────────────────────────
//
// These pin the parts of the DOM this engine has to answer the same way any
// browser does, because the target is running the same programs under a real
// one. Written against the IDL, not against whatever we happened to implement.

#[test]
fn node_type_uses_the_dom_numbering() {
    let mut doc = parse_html("<div id='d'>text</div>");
    let div = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.node_type(div), 1, "an element is 1");

    let t = doc.create_text_node("plain");
    assert_eq!(doc.node_type(t), 3, "a text node is 3");

    let c = doc.create_cdata_section("raw");
    assert_eq!(doc.node_type(c), 4, "CDATA is 4");

    let pi = doc.create_processing_instruction("xml-stylesheet", "href='a.css'");
    assert_eq!(doc.node_type(pi), 7, "a processing instruction is 7");

    let comment = doc.create_comment("hi");
    assert_eq!(doc.node_type(comment), 8, "a comment is 8");
}

#[test]
fn node_value_is_null_for_an_element_and_data_for_the_rest() {
    let mut doc = parse_html("<div id='d'>text</div>");
    let div = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.node_value(div), None, "an element has no nodeValue");

    let comment = doc.create_comment("hi");
    assert_eq!(doc.node_value(comment).as_deref(), Some("hi"));
    assert_eq!(doc.node_name(comment), "#comment");

    let cdata = doc.create_cdata_section("a < b");
    assert_eq!(doc.node_value(cdata).as_deref(), Some("a < b"));
    assert_eq!(doc.node_name(cdata), "#cdata-section");

    // A processing instruction's nodeName is its TARGET, not a tag.
    let pi = doc.create_processing_instruction("xml-stylesheet", "href='a.css'");
    assert_eq!(doc.node_name(pi), "xml-stylesheet");
    assert_eq!(doc.node_value(pi).as_deref(), Some("href='a.css'"));
}

#[test]
fn text_content_is_text_only_and_skips_comments() {
    let mut doc = parse_html("<div id='d'></div>");
    let div = doc.get_element_by_id("d").unwrap();
    let visible = doc.create_text_node("visible");
    let hidden = doc.create_comment("hidden");
    doc.append_child(div, visible);
    doc.append_child(div, hidden);

    // DOM §4.4: textContent concatenates TEXT descendants. Comments carry data
    // but are not text, so they must not leak into it.
    assert_eq!(doc.text_content(div), "visible");
}

#[test]
fn a_namespaced_element_reports_its_parts() {
    const SVG: &str = "http://www.w3.org/2000/svg";
    let mut doc = parse_html("<div id='d'></div>");
    let rect = doc.create_element_ns(SVG, "svg:rect");

    assert_eq!(doc.namespace_uri(rect).as_deref(), Some(SVG));
    assert_eq!(doc.prefix(rect).as_deref(), Some("svg"));
    assert_eq!(doc.local_name(rect), "rect");
    // nodeName is the QUALIFIED name, prefix included.
    assert_eq!(doc.node_name(rect), "svg:rect");

    // An unprefixed HTML element has no prefix — null, not "".
    let div = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.prefix(div), None);
    assert_eq!(doc.local_name(div), "div");
}

#[test]
fn get_attribute_ns_tells_apart_two_attributes_sharing_a_local_name() {
    const XLINK: &str = "http://www.w3.org/1999/xlink";
    let mut doc = parse_html("<a id='a'></a>");
    let a = doc.get_element_by_id("a").unwrap();

    doc.set_attribute(a, "href", "plain");
    doc.set_attribute_ns(a, XLINK, "xlink:href", "linked");

    assert_eq!(
        doc.get_attribute_ns(a, XLINK, "href").as_deref(),
        Some("linked")
    );
    // The null namespace is a DIFFERENT attribute, not a fallback.
    assert_eq!(
        doc.get_attribute_ns(a, "", "href").as_deref(),
        Some("plain")
    );
    // A namespace nothing was written under matches nothing.
    assert_eq!(
        doc.get_attribute_ns(a, "http://example.invalid/ns", "href"),
        None
    );
}

#[test]
fn an_html_document_folds_names_but_an_xml_document_does_not() {
    let mut doc = parse_html("<div id='d'></div>");
    let upper = doc.create_element("DIV");
    assert_eq!(
        doc.tag_name(upper),
        Some("div"),
        "HTML lowercases tag names"
    );

    let d = doc.get_element_by_id("d").unwrap();
    doc.set_attribute(d, "DATA-X", "1");
    assert_eq!(doc.get_attribute(d, "data-x").as_deref(), Some("1"));
    assert_eq!(doc.get_attribute(d, "Data-X").as_deref(), Some("1"));

    // XML is case-SENSITIVE: <Rect> and <rect> are two different elements, and
    // folding one into the other would silently merge them.
    let mut xml = parse_html("<div></div>");
    xml.kind = crate::types::DocumentKind::Xml;
    let rect = xml.create_element("Rect");
    assert_eq!(xml.tag_name(rect), Some("Rect"));
    xml.set_attribute(rect, "viewBox", "0 0 1 1");
    assert_eq!(
        xml.get_attribute(rect, "viewBox").as_deref(),
        Some("0 0 1 1")
    );
    assert_eq!(xml.get_attribute(rect, "viewbox"), None);
}

#[test]
fn clone_node_is_detached_and_deep_only_when_asked() {
    let mut doc = parse_html("<div id='host'><span>child</span></div>");
    let host = doc.get_element_by_id("host").unwrap();
    doc.set_attribute(host, "data-k", "v");

    let shallow = doc.clone_node(host, false);
    assert_ne!(shallow, host, "a clone is a NEW node");
    assert!(
        !doc.is_connected(shallow),
        "a clone has no parent until inserted"
    );
    assert_eq!(
        doc.get_attribute(shallow, "data-k").as_deref(),
        Some("v"),
        "attributes are copied even by a shallow clone"
    );
    assert!(
        doc.child_nodes(shallow).is_empty(),
        "shallow copies no children"
    );

    let deep = doc.clone_node(host, true);
    assert!(
        !doc.child_nodes(deep).is_empty(),
        "a deep clone copies the subtree"
    );
}

#[test]
fn replace_child_swaps_in_place() {
    let mut doc = parse_html("<div id='host'></div>");
    let host = doc.get_element_by_id("host").unwrap();
    let first = doc.create_element("span");
    let second = doc.create_element("b");
    doc.append_child(host, first);
    doc.append_child(host, second);

    let fresh = doc.create_element("i");
    assert!(doc.replace_child(host, fresh, first));

    let kids = doc.child_nodes(host);
    assert_eq!(kids.len(), 2, "replace must not change the child count");
    assert_eq!(kids[0], fresh, "the replacement takes the old node's PLACE");
    assert_eq!(kids[1], second);
}

#[test]
fn select_value_is_the_selected_options_value_not_its_index() {
    let mut doc = parse_html("<select id='s'></select>");
    let s = doc.get_element_by_id("s").unwrap();
    doc.add_item(s, "one");
    doc.add_item(s, "two");

    assert_eq!(doc.item_text(s, 0), "one");
    assert_eq!(doc.item_text(s, 1), "two");

    // HTML §4.10.7: assigning to `value` selects the option WORTH that value.
    // The index is `selectedIndex`, its own IDL member.
    doc.set_value(s, "two");
    assert_eq!(doc.value(s), "two");
    assert_eq!(doc.selected_index(s), 1);
}

#[test]
fn a_dialog_is_closed_until_shown_and_only_a_modal_is_fixed() {
    // Through the RENDERER, because the assertion below is about the UA
    // stylesheet applying — `parse_html` alone never runs the cascade.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<dialog id='d'></dialog><dialog id='m'></dialog>", 400.0);
    let plain = doc.get_element_by_id("d").unwrap();
    let modal = doc.get_element_by_id("m").unwrap();
    assert!(!doc.dialog_open(plain), "a fresh dialog is not open");

    doc.show_dialog(plain, false);
    assert!(doc.dialog_open(plain), "show() sets the open attribute");

    doc.show_dialog(modal, true);
    // The UA stylesheet's own distinction: `dialog:modal` is position:fixed,
    // a non-modal stays in flow. If both looked alike, showModal() would be
    // show() under another name.
    //
    // ⛔ This asserted the INLINE style, which is what `show_dialog` used to
    // write — so it passed while the `dialog:modal` rule the comment describes
    // did not exist and `:modal` matched nothing. Modality is top-layer
    // membership now, and the COMPUTED value is what shows the rule applying.
    assert_eq!(
        doc.top_layer_nodes(),
        &[modal],
        "only the modal is in the top layer"
    );
    // The rule applies through the CASCADE, so it has to run.
    doc.recascade();
    // ⛔ Read from the CASCADED style, not `computed_style_property` — that
    // one answers a handful of properties and otherwise falls back to the
    // INLINE style, so it reports `""` for a `position` that came from a
    // stylesheet. Noted in `architecture.md`; asserting through it here would
    // have tested the fallback rather than the rule.
    let pos = |d: &crate::types::Document, id: u32| d.get_computed_style(id).map(|s| s.box_.position);
    assert_eq!(
        pos(&doc, modal),
        Some(crate::types::Position::Fixed),
        "through the UA sheet's `dialog:modal` rule"
    );
    assert_ne!(pos(&doc, plain), Some(crate::types::Position::Fixed));

    doc.close_dialog(plain);
    assert!(!doc.dialog_open(plain), "close() clears the open attribute");
}

// ─── Traversal, selectors and the ChildNode/ParentNode mixins ───────────────
//
// The DOM offers the same tree through several vocabularies and a browser must
// answer every one. The distinction these pin down is the one that bites:
// `childNodes` counts text and comments, `children` counts only elements — a
// page walking the wrong one sees whitespace as a node.

#[test]
fn children_counts_elements_and_child_nodes_counts_everything() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let span = doc.create_element("span");
    let text = doc.create_text_node("between");
    let comment = doc.create_comment("hidden");
    doc.append_child(d, span);
    doc.append_child(d, text);
    doc.append_child(d, comment);

    assert_eq!(doc.child_nodes(d).len(), 3, "childNodes counts every kind");
    assert_eq!(doc.children(d).len(), 1, "children counts only elements");
    assert_eq!(doc.child_element_count(d), 1);
    assert!(doc.has_child_nodes(d));

    assert_eq!(doc.first_child(d), Some(span));
    assert_eq!(doc.last_child(d), Some(comment), "lastChild is the comment");
    assert_eq!(doc.first_element_child(d), Some(span));
    assert_eq!(
        doc.last_element_child(d),
        Some(span),
        "lastElementChild skips the comment"
    );
}

#[test]
fn element_siblings_skip_text_and_comments() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let a = doc.create_element("a");
    let text = doc.create_text_node("x");
    let b = doc.create_element("b");
    for child in [a, text, b] {
        doc.append_child(d, child);
    }

    // The plain sibling walk sees the text node…
    assert_eq!(doc.next_sibling(a), text);
    assert_eq!(doc.previous_sibling(b), text);
    // …the element walk does not. That is the whole difference.
    assert_eq!(doc.next_element_sibling(a), Some(b));
    assert_eq!(doc.previous_element_sibling(b), Some(a));
    assert_eq!(doc.next_element_sibling(b), None, "none at the end");
    assert_eq!(doc.previous_element_sibling(a), None);
}

#[test]
fn parent_element_is_none_when_the_parent_is_not_an_element() {
    let mut doc = parse_html("<div id='d'><span id='s'>t</span></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.parent_element(s), Some(d));

    // A detached node has no parent at all.
    let loose = doc.create_element("i");
    assert_eq!(doc.parent_element(loose), None);
}

#[test]
fn contains_includes_the_node_itself() {
    let doc = parse_html("<div id='outer'><span id='inner'>t</span></div>");
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();

    assert!(
        doc.contains(outer, inner),
        "an ancestor contains a descendant"
    );
    // DOM §4.4: a node contains ITSELF. The part that surprises.
    assert!(doc.contains(outer, outer));
    assert!(!doc.contains(inner, outer), "not the other way round");
}

#[test]
fn matches_and_closest_start_at_the_element_itself() {
    let doc = parse_html(
        r#"<div id="outer" class="box"><p id="mid"><span id="inner">t</span></p></div>"#,
    );
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();

    assert!(doc.matches(inner, "span"));
    assert!(!doc.matches(inner, "div"));

    // `closest` is ancestor-OR-SELF, so a matching element answers itself.
    assert_eq!(doc.closest(inner, "span"), Some(inner));
    assert_eq!(doc.closest(inner, ".box"), Some(outer));
    assert_eq!(doc.closest(inner, "table"), None);
}

#[test]
fn get_elements_by_class_name_requires_every_named_class() {
    let doc = parse_html(
        r#"<div><i id="a" class="x"></i><i id="b" class="x y"></i><i id="c" class="y"></i></div>"#,
    );
    let b = doc.get_element_by_id("b").unwrap();

    assert_eq!(doc.get_elements_by_class_name("x").len(), 2);
    // ALL of them, not any — "x y" is an intersection.
    assert_eq!(doc.get_elements_by_class_name("x y"), vec![b]);
    assert!(doc.get_elements_by_class_name("").is_empty());
    assert!(doc.get_elements_by_class_name("nope").is_empty());
}

#[test]
fn toggle_attribute_reports_presence_afterwards() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    assert!(!doc.has_attributes(d) || !doc.has_attribute(d, "hidden"));

    assert!(doc.toggle_attribute(d, "hidden"), "returns the NEW state");
    assert!(doc.has_attribute(d, "hidden"));
    assert!(doc.has_attributes(d));

    assert!(!doc.toggle_attribute(d, "hidden"));
    assert!(!doc.has_attribute(d, "hidden"));
}

#[test]
fn class_name_and_id_are_the_attributes() {
    let mut doc = parse_html("<div id='d' class='a b'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    assert_eq!(doc.class_name(d), "a b");
    assert_eq!(doc.id(d), "d");

    doc.set_class_name(d, "c");
    assert_eq!(doc.get_attribute(d, "class").as_deref(), Some("c"));
    doc.set_id(d, "renamed");
    assert_eq!(doc.get_element_by_id("renamed"), Some(d));
}

#[test]
fn document_element_and_body_resolve() {
    let doc = parse_html("<html><head><title>t</title></head><body><p>x</p></body></html>");
    assert!(doc.document_element().is_some());
    assert!(doc.body().is_some(), "body resolves");
    assert_eq!(doc.title(), "t", "the title survives parsing");

    // `<head>` is optional in the MARKUP and mandatory in the TREE — HTML
    // §13.2.6 inserts one whether or not the source wrote it.
    assert!(doc.head().is_some(), "head resolves");
}

#[test]
fn head_is_synthesised_even_when_the_markup_omits_it() {
    // No `<html>`, no `<head>`, no `<body>` in the source. All three must
    // still be in the tree, which is what makes `document.head` a safe thing
    // for a page to reach for.
    let doc = parse_html("<div>bare fragment</div>");
    assert!(doc.document_element().is_some(), "html is implied");
    assert!(doc.head().is_some(), "head is implied");
    assert!(doc.body().is_some(), "body is implied");

    // …and the implied head renders nothing. Asked of the RESOLVED style, not
    // `get_style_property` — that one answers the declared (inline `style`)
    // value per CSSOM §6.4.2, and a UA default was never declared anywhere.
    let head_box = doc.root.children.iter().find(|c| c.tag == "head").unwrap();
    assert_eq!(
        head_box.style.box_.display,
        crate::types::Display::None,
        "head is in the tree but draws nothing"
    );
}

#[test]
fn a_misplaced_head_does_not_move_the_head_element() {
    // The parser never fails on bad markup, it NORMALISES it. HTML §13.2.6
    // runs one "before head" insertion mode: the head element is created the
    // moment content is seen, so it is html's first child no matter where —
    // or whether — the source wrote the tag. A later `<head>` is a parse error
    // and cannot relocate it.
    //
    // This is why `head` is the first child and `body` the second in EVERY
    // document, and why nothing downstream has to cope with a third order.
    for source in [
        "<div>x</div>",                              // no head at all
        "<head><title>t</title></head><div>x</div>", // head where it belongs
        "<div>x</div><head><title>t</title></head>", // head at the END
        "<body><div>x</div></body><head></head>",    // after an explicit body
    ] {
        let doc = parse_html(source);
        let tags: Vec<&str> = doc.root.children.iter().map(|c| c.tag.as_str()).collect();
        assert_eq!(
            tags,
            vec!["head", "body"],
            "html's children should normalise to head,body for {source:?}"
        );
    }
}

#[test]
fn a_late_head_token_is_ignored_and_its_contents_stay_in_the_body() {
    // The other half of §13.2.6's rule. Ignoring a misplaced `<head>` means
    // ignoring the TOKEN — the markup it wrapped is still content and is
    // still parsed. Before the insertion-mode flag existed, the parser
    // re-entered head parsing here and `parse_head_content` ate the `<p>`,
    // because head parsing discards everything it does not recognise.
    let doc = parse_html("<p>first</p><head><p>second</p></head><p>third</p>");
    let body = doc.root.children.iter().find(|c| c.tag == "body").unwrap();
    let paragraphs: Vec<&str> = body
        .children
        .iter()
        .filter(|c| c.tag == "p")
        .map(|c| c.children.first().map(|t| t.text.trim()).unwrap_or(""))
        .collect();
    assert_eq!(
        paragraphs,
        vec!["first", "second", "third"],
        "content wrapped in a stray <head> is body content, not head content"
    );
}

#[test]
fn focus_and_blur_move_active_element() {
    let mut doc = parse_html(r#"<input id="a"><input id="b">"#);
    let a = doc.get_element_by_id("a").unwrap();
    let b = doc.get_element_by_id("b").unwrap();

    doc.focus(a);
    assert_eq!(doc.active_element(), Some(a));
    doc.focus(b);
    assert_eq!(
        doc.active_element(),
        Some(b),
        "focus MOVES, it does not add"
    );
    doc.blur(b);
    assert_eq!(doc.active_element(), None);
}

#[test]
fn node_kind_predicates_agree_with_node_type() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let t = doc.create_text_node("x");
    let c = doc.create_comment("x");

    assert!(doc.is_element(d) && !doc.is_text_node(d) && !doc.is_character_data(d));
    assert!(doc.is_text_node(t) && doc.is_character_data(t) && !doc.is_element(t));
    assert!(doc.is_comment_node(c) && doc.is_character_data(c));
}

#[test]
fn text_data_is_the_nodes_own_data_not_its_subtree() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let t = doc.create_text_node("hello");
    doc.append_child(d, t);

    // `textContent` concatenates the subtree; `data` is the node's own.
    assert_eq!(doc.text_content(d), "hello");
    assert_eq!(doc.text_data(t), "hello");
    assert_eq!(doc.text_data(d), "", "an element has no data of its own");

    doc.set_text_data(t, "changed");
    assert_eq!(doc.text_content(d), "changed");
}

#[test]
fn select_items_can_be_read_replaced_removed_and_cleared() {
    let mut doc = parse_html("<select id='s'></select>");
    let s = doc.get_element_by_id("s").unwrap();
    doc.add_item(s, "one");
    doc.add_item(s, "two");
    doc.add_item(s, "three");
    assert_eq!(doc.item_count(s), 3);

    doc.set_item_text(s, 1, "TWO");
    assert_eq!(doc.item_text(s, 1), "TWO");

    doc.set_selected_index(s, 2);
    assert_eq!(doc.selected_index(s), 2);

    doc.remove_item(s, 0);
    assert_eq!(doc.item_count(s), 2);
    assert_eq!(doc.item_text(s, 0), "TWO");

    doc.clear_items(s);
    assert_eq!(doc.item_count(s), 0);
    assert_eq!(doc.selected_index(s), -1, "empty select selects nothing");
}

#[test]
fn setting_checked_changes_the_state_and_not_the_markup() {
    // HTML §4.10.5.3: `input.checked` is CHECKEDNESS; the `checked` content
    // attribute is `defaultChecked`, what a form reset restores to. Setting
    // the IDL member must not rewrite the document.
    //
    // This test asserted the opposite — that `set_checked(true)` adds the
    // attribute — because state and markup were one store. That is exactly the
    // conflation the dirty checkedness flag exists to prevent: with one store
    // the reset algorithm has nothing left to restore to, and
    // `getAttribute("checked")` reports the user's last click.
    let mut doc = parse_html(r#"<input id="c" type="checkbox">"#);
    let c = doc.get_element_by_id("c").unwrap();
    assert!(!doc.checked(c));
    assert!(!doc.has_attribute(c, "checked"));

    doc.set_checked(c, true);
    assert!(doc.checked(c), "checkedness follows the IDL setter");
    assert!(
        !doc.has_attribute(c, "checked"),
        "setting `checked` wrote into the markup"
    );

    doc.set_checked(c, false);
    assert!(!doc.checked(c));
    assert!(!doc.has_attribute(c, "checked"));

    // And the attribute is the DEFAULT: it no longer reaches a control whose
    // checkedness something has already claimed.
    doc.set_attribute(c, "checked", "");
    assert!(doc.has_attribute(c, "checked"));
    assert!(
        !doc.checked(c),
        "the attribute overwrote checkedness the caller had already set"
    );
}

#[test]
fn get_attribute_names_lists_what_was_set() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    doc.set_attribute(d, "data-a", "1");
    doc.set_attribute(d, "data-b", "2");

    let names = doc.get_attribute_names(d);
    assert!(names.iter().any(|n| n == "data-a"));
    assert!(names.iter().any(|n| n == "data-b"));
    assert!(names.iter().any(|n| n == "id"));
}

#[test]
fn set_title_writes_through_to_the_title_element() {
    let mut doc = parse_html("<html><head><title>old</title></head><body></body></html>");
    assert_eq!(doc.title(), "old");
    doc.set_title("new");
    assert_eq!(doc.title(), "new");
}

#[test]
fn inner_html_serialises_children_only() {
    let doc = parse_html(r#"<div id="d"><p>a</p><span>b</span></div>"#);
    let d = doc.get_element_by_id("d").unwrap();
    let html = doc.inner_html(d);
    assert!(
        html.contains("<p"),
        "innerHTML holds the children: {html:?}"
    );
    assert!(html.contains("span"));
    assert!(
        !html.starts_with("<div"),
        "and NOT the element itself: {html:?}"
    );
}

#[test]
fn document_kind_is_html_unless_asked_otherwise() {
    let doc = parse_html("<div></div>");
    assert_eq!(doc.kind(), crate::types::DocumentKind::Html);
}

#[test]
fn computed_style_property_resolves_geometry_after_layout() {
    let mut doc = parse_html(r#"<div id="d" style="width: 120px; height: 40px">x</div>"#);
    doc.set_viewport(800.0, 600.0);
    let d = doc.get_element_by_id("d").unwrap();

    // The DECLARED value is what was authored…
    assert_eq!(doc.get_style_property(d, "width").as_deref(), Some("120px"));
    // …and the COMPUTED value comes off the laid-out box.
    let w = doc.computed_style_property(d, "width");
    assert!(w.ends_with("px"), "computed width should be in px: {w:?}");
}

#[test]
fn get_elements_by_tag_name_is_case_insensitive_and_star_means_elements() {
    let doc = parse_html("<div><P>a</P><p>b</p><span>c</span></div>");

    // HTML tag matching is ASCII case-insensitive, so `<P>` and `<p>` are one
    // tag asked for either way.
    assert_eq!(doc.get_elements_by_tag_name("p").len(), 2);
    assert_eq!(doc.get_elements_by_tag_name("P").len(), 2);
    assert_eq!(doc.get_elements_by_tag_name("span").len(), 1);
    assert!(doc.get_elements_by_tag_name("table").is_empty());

    // `*` collects ELEMENTS — not the text nodes inside them.
    let all = doc.get_elements_by_tag_name("*");
    assert!(all.len() >= 4, "html/div/p/p/span at least: {}", all.len());
    assert!(
        all.iter().all(|id| doc.is_element(*id)),
        "`*` must not collect text or comment nodes"
    );
}

// ── The methods that arrived with the second engine ────────────────────────
//
// `vybe_widgets` carries the same tests under the same names, because the two
// engines are meant to be swappable and a shared SIGNATURE proves nothing
// about shared BEHAVIOUR. Anything asserted here should be asserted there.

#[test]
fn a_removed_node_survives_and_can_be_inserted_elsewhere() {
    // `removeChild` DETACHES; it does not destroy (DOM §4.2.3). Removing then
    // appending elsewhere is how every "move this node" is written, and it
    // read a freed arena slot until the node was kept.
    let mut doc = parse_html("<div id='from'><p id='moved'>text</p></div><div id='to'></div>");
    let from = doc.get_element_by_id("from").unwrap();
    let to = doc.get_element_by_id("to").unwrap();
    let moved = doc.get_element_by_id("moved").unwrap();

    doc.remove_child(moved);
    assert!(doc.child_nodes(from).is_empty(), "it left its old parent");
    assert_eq!(
        doc.local_name(moved),
        "p",
        "…and is still a <p>, not a dead slot"
    );

    doc.append_child(to, moved);
    let tags: Vec<String> = doc
        .child_nodes(to)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(tags, vec!["p"]);
    assert_eq!(doc.text_content(moved), "text", "the subtree came with it");
}

#[test]
fn appending_a_fragment_moves_its_children_and_not_itself() {
    let mut doc = parse_html("<div id='d'><i>keep</i></div>");
    let d = doc.get_element_by_id("d").unwrap();

    let fragment = doc.create_document_fragment();
    assert!(doc.is_document_fragment(fragment));
    assert_eq!(doc.node_type(fragment), 11);
    assert_eq!(doc.node_name(fragment), "#document-fragment");
    // A BLOCK and an inline — see the widgets twin of this test.
    for tag in ["div", "b"] {
        let child = doc.create_element(tag);
        doc.append_child(fragment, child);
    }

    doc.append_child(d, fragment);

    // The fragment is NOT in the tree — its children are, in order, and at the
    // level the caller asked for rather than one deeper.
    let tags: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(tags, vec!["i", "div", "b"]);
    assert!(
        !tags.iter().any(|t| t == "#document-fragment"),
        "the fragment itself must not land in the tree"
    );
    // …and it is empty afterwards, having handed its children over.
    assert!(doc.child_nodes(fragment).is_empty());
}

#[test]
fn inserting_a_fragment_splices_it_in_order() {
    let mut doc = parse_html("<div id='d'><i id='pivot'>z</i></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let pivot = doc.get_element_by_id("pivot").unwrap();

    let fragment = doc.create_document_fragment();
    // A BLOCK and an inline — see the widgets twin of this test.
    for tag in ["div", "b"] {
        let child = doc.create_element(tag);
        doc.append_child(fragment, child);
    }

    doc.insert_before(d, fragment, pivot);

    // Each child goes before the SAME reference, so they arrive in the order
    // they were in — not reversed.
    let tags: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(tags, vec!["div", "b", "i"]);
}

#[test]
fn normalize_merges_adjacent_text_and_drops_empties() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    for part in ["a", "", "b"] {
        let t = doc.create_text_node(part);
        doc.append_child(d, t);
    }
    let span = doc.create_element("span");
    doc.append_child(d, span);
    let tail = doc.create_text_node("c");
    doc.append_child(d, tail);

    doc.normalize(d);

    // "a" and "b" merge THROUGH the empty node between them — a zero-length
    // text node is removed, and removing it does not break adjacency. "c" is
    // separated by an element, so it stays its own node.
    let kinds: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| {
            if doc.is_text_node(c) {
                doc.text_data(c)
            } else {
                format!("<{}>", doc.local_name(c))
            }
        })
        .collect();
    assert_eq!(kinds, vec!["ab", "<span>", "c"]);
}

#[test]
fn is_equal_node_ignores_identity_and_attribute_order() {
    let doc = parse_html(
        "<div><p id='a' class='x'>hi</p><p class='x' id='a'>hi</p><p id='a'>bye</p></div>",
    );
    let ps = doc.get_elements_by_tag_name("p");
    assert_eq!(ps.len(), 3);

    // Two distinct nodes, written with their attributes in opposite orders.
    assert_ne!(ps[0], ps[1], "these must be different NODES");
    assert!(
        doc.is_equal_node(ps[0], ps[1]),
        "attribute order is not part of equality"
    );

    // Same attributes, different text.
    assert!(!doc.is_equal_node(ps[0], ps[2]));

    // A node always equals itself; nothing equals a node that is not there.
    assert!(doc.is_equal_node(ps[0], ps[0]));
    assert!(!doc.is_equal_node(ps[0], 0));
}

#[test]
fn compare_document_position_reports_containment_and_order() {
    let doc = parse_html("<div id='outer'><p id='first'>a</p><p id='second'>b</p></div>");
    let outer = doc.get_element_by_id("outer").unwrap();
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();

    assert_eq!(doc.compare_document_position(outer, outer), 0);
    // CONTAINED_BY | FOLLOWING — containment always carries a direction.
    assert_eq!(doc.compare_document_position(outer, first), 0x10 | 0x04);
    // CONTAINS | PRECEDING, the exact mirror.
    assert_eq!(doc.compare_document_position(first, outer), 0x08 | 0x02);
    assert_eq!(doc.compare_document_position(first, second), 0x04);
    assert_eq!(doc.compare_document_position(second, first), 0x02);
}

#[test]
fn prepend_keeps_the_given_order() {
    let mut doc = parse_html("<div id='d'><i>z</i></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let a = doc.create_element("a");
    let b = doc.create_element("b");

    doc.prepend(d, &[a, b]);

    // The naive implementation — insert each before the CURRENT first child —
    // yields b, a, z. The nodes must arrive in the order they were given.
    let tags: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(tags, vec!["a", "b", "i"]);
}

#[test]
fn before_after_and_replace_with_place_nodes_around_a_sibling() {
    let mut doc = parse_html("<div id='d'><i id='pivot'>z</i></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let pivot = doc.get_element_by_id("pivot").unwrap();

    let a = doc.create_element("a");
    let b = doc.create_element("b");
    doc.before(pivot, &[a]);
    doc.after(pivot, &[b]);
    let tags: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(tags, vec!["a", "i", "b"]);

    let u = doc.create_element("u");
    doc.replace_with(pivot, &[u]);
    let tags: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(
        tags,
        vec!["a", "u", "b"],
        "the pivot is gone and `u` sits where it was"
    );
}

#[test]
fn insert_adjacent_element_places_at_all_four_positions() {
    let mut doc = parse_html("<div id='d'><p id='p'>x</p></div>");
    let d = doc.get_element_by_id("d").unwrap();
    let p = doc.get_element_by_id("p").unwrap();

    for (position, tag) in [
        ("beforebegin", "a"),
        ("afterbegin", "b"),
        ("beforeend", "u"),
        ("afterend", "s"),
    ] {
        let node = doc.create_element(tag);
        assert_eq!(
            doc.insert_adjacent_element(p, position, node),
            Some(node),
            "{position} should return the inserted element"
        );
    }

    // `beforebegin`/`afterend` are p's SIBLINGS…
    let outer: Vec<String> = doc
        .child_nodes(d)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(outer, vec!["a", "p", "s"]);
    // …and `afterbegin`/`beforeend` are its children, around the text.
    let inner: Vec<String> = doc
        .child_nodes(p)
        .iter()
        .map(|&c| doc.local_name(c))
        .collect();
    assert_eq!(inner, vec!["b", "#text", "u"]);

    assert_eq!(doc.insert_adjacent_element(p, "sideways", d), None);
}

#[test]
fn dataset_maps_camel_case_to_data_attributes() {
    let mut doc = parse_html("<div id='d' data-user-name='ada' data-id='7' class='c'></div>");
    let d = doc.get_element_by_id("d").unwrap();

    // The attribute is `data-user-name`; the IDL name is `userName`.
    assert_eq!(doc.dataset_get(d, "userName").as_deref(), Some("ada"));
    assert_eq!(doc.dataset_get(d, "id").as_deref(), Some("7"));
    // `class` is not `data-*` and must not appear.
    assert_eq!(
        doc.dataset(d),
        vec![
            ("id".to_string(), "7".to_string()),
            ("userName".to_string(), "ada".to_string()),
        ]
    );

    doc.set_dataset(d, "roleName", "admin");
    assert_eq!(
        doc.get_attribute(d, "data-role-name").as_deref(),
        Some("admin")
    );
    doc.remove_dataset(d, "roleName");
    assert_eq!(doc.dataset_get(d, "roleName"), None);
}

#[test]
fn inner_text_skips_hidden_subtrees() {
    let doc = parse_html(
        "<div id='d'><p>shown</p><p style='display:none'>hidden</p><span>tail</span></div>",
    );
    let d = doc.get_element_by_id("d").unwrap();

    let text = doc.inner_text(d);
    assert!(text.contains("shown"), "got {text:?}");
    assert!(text.contains("tail"), "got {text:?}");
    assert!(
        !text.contains("hidden"),
        "innerText is the RENDERED text — this is the whole difference from textContent: {text:?}"
    );
    // …and textContent still reports everything, unchanged.
    assert!(doc.text_content(d).contains("hidden"));
}

#[test]
fn tab_index_defaults_by_element_kind() {
    let doc = parse_html(
        "<div id='d'></div><button id='b'></button><a id='bare'>x</a><a id='link' href='/'>y</a><i id='t' tabindex='3'></i>",
    );
    let by = |id: &str| doc.tab_index(doc.get_element_by_id(id).unwrap());

    assert_eq!(by("d"), -1, "a div is not in the tab sequence by default");
    assert_eq!(by("b"), 0, "a button is");
    assert_eq!(by("bare"), -1, "an anchor with nowhere to go is not");
    assert_eq!(by("link"), 0, "an anchor with an href is");
    assert_eq!(by("t"), 3, "an explicit tabindex wins over any default");
}

#[test]
fn outer_html_includes_the_element_itself() {
    let doc = parse_html("<div id='d'><p>x</p></div>");
    let d = doc.get_element_by_id("d").unwrap();

    let inner = doc.inner_html(d);
    let outer = doc.outer_html(d);
    assert!(inner.contains("<p>"), "got {inner:?}");
    assert!(
        !inner.contains("<div"),
        "innerHTML is the CHILDREN only: {inner:?}"
    );
    assert!(
        outer.contains("<div"),
        "outerHTML includes the element: {outer:?}"
    );
    assert!(outer.contains("<p>"), "…and its children: {outer:?}");
}

#[test]
fn has_and_remove_attribute_ns_match_by_local_name() {
    let mut doc = parse_html("<div id='d'></div>");
    let d = doc.get_element_by_id("d").unwrap();
    doc.set_attribute_ns(d, "http://www.w3.org/1999/xlink", "xlink:href", "/there");
    doc.set_attribute(d, "href", "/here");

    assert!(doc.has_attribute_ns(d, "http://www.w3.org/1999/xlink", "href"));
    assert!(!doc.has_attribute_ns(d, "urn:other", "href"));

    doc.remove_attribute_ns(d, "http://www.w3.org/1999/xlink", "href");
    assert!(!doc.has_attribute_ns(d, "http://www.w3.org/1999/xlink", "href"));
    assert_eq!(
        doc.get_attribute(d, "href").as_deref(),
        Some("/here"),
        "the un-namespaced attribute shares a local name and must survive"
    );
}

#[test]
fn window_device_pixel_ratio_defaults_and_can_be_set_by_host() {
    let w = crate::window::open("dpr-test", "width=320,height=200");
    assert_eq!(
        crate::window::device_pixel_ratio(w),
        1.0,
        "a headless/default browsing context reports a standard 1x ratio"
    );

    crate::window::set_device_pixel_ratio(w, 2.0);
    assert_eq!(crate::window::device_pixel_ratio(w), 2.0);

    crate::window::set_device_pixel_ratio(w, 0.0);
    assert_eq!(
        crate::window::device_pixel_ratio(w),
        2.0,
        "invalid host ratios are ignored"
    );
}

#[test]
fn window_visual_viewport_reports_layout_viewport_and_scroll() {
    let w = crate::window::open("vv-test", "width=320,height=200");
    let doc_id = crate::window::document(w).unwrap();
    crate::dom::registry::with_document(doc_id, |doc| {
        doc.scroll_x = 12.0;
        doc.scroll_y = 34.0;
    });

    let vv = crate::window::visual_viewport(w).expect("open window has a visual viewport");
    assert_eq!(vv.width, 320.0);
    assert_eq!(vv.height, 200.0);
    assert_eq!(vv.scale, 1.0);
    assert_eq!(vv.offset_left, 0.0);
    assert_eq!(vv.offset_top, 0.0);
    assert_eq!(vv.page_left, 12.0);
    assert_eq!(vv.page_top, 34.0);

    crate::window::resize_to(w, 480.0, 240.0);
    let vv = crate::window::visual_viewport(w).unwrap();
    assert_eq!(vv.width, 480.0);
    assert_eq!(vv.height, 240.0);

    crate::window::close(w);
    assert_eq!(crate::window::visual_viewport(w), None);
}

/// cssom-view-1 §12: a pinch zoom splits the visual viewport from the layout
/// viewport. Its size is the layout size over the scale, its offsets are
/// clamped inside, a scale change fires `resize` at it and an offset change
/// fires `scroll`.
#[test]
fn window_visual_viewport_follows_pinch_zoom_and_fires_its_events() {
    let w = crate::window::open("vv-zoom", "width=400,height=200");
    let doc_id = crate::window::document(w).unwrap();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::dom::registry::with_document(doc_id, |doc| {
        doc.scroll_y = 50.0;
        for kind in ["resize", "scroll"] {
            let events = events.clone();
            doc.add_event_listener(crate::dom::events::VISUAL_VIEWPORT_TARGET, kind, Box::new(move |event, _| {
                events.lock().unwrap().push(event.event_type.clone());
            }), crate::dom::events::ListenerOptions::default());
        }
    });
    crate::window::set_visual_viewport(w, 2.0, 50.0, 500.0);
    let vv = crate::window::visual_viewport(w).unwrap();
    assert_eq!((vv.width, vv.height, vv.scale), (200.0, 100.0, 2.0));
    assert_eq!((vv.offset_left, vv.offset_top), (50.0, 100.0), "offsets stay inside the layout viewport");
    assert_eq!((vv.page_left, vv.page_top), (50.0, 150.0));
    let scroll_steps = || crate::dom::registry::with_document(doc_id, |doc| { doc.run_scroll_steps(); });
    assert_eq!(*events.lock().unwrap(), ["resize"], "scroll waits for the scroll steps");
    scroll_steps();
    assert_eq!(*events.lock().unwrap(), ["resize", "scroll"]);
    crate::window::set_visual_viewport(w, 2.0, 30.0, 100.0);
    crate::window::set_visual_viewport(w, 2.0, 20.0, 100.0);
    scroll_steps();
    assert_eq!(*events.lock().unwrap(), ["resize", "scroll", "scroll"], "pans coalesce and only scroll");
    crate::window::set_visual_viewport(w, 2.0, 20.0, 100.0);
    crate::window::set_visual_viewport(w, 0.5, 0.0, 0.0);
    crate::window::set_visual_viewport(w, f64::NAN, 0.0, 0.0);
    scroll_steps();
    assert_eq!(events.lock().unwrap().len(), 3, "no change and invalid input fire nothing");
    // The pans complete once quiet: one scrollend at the visual viewport.
    crate::dom::registry::with_document(doc_id, |doc| {
        let events = events.clone();
        doc.add_event_listener(crate::dom::events::VISUAL_VIEWPORT_TARGET, "scrollend", Box::new(move |event, _| {
            events.lock().unwrap().push(event.event_type.clone());
        }), crate::dom::events::ListenerOptions::default());
        doc.tick_smooth_scrolls(std::time::Instant::now()
            + crate::types::input_scroll::USER_SCROLL_END_QUIET_PERIOD * 2);
        doc.run_scroll_steps();
    });
    assert_eq!(*events.lock().unwrap(), ["resize", "scroll", "scroll", "scrollend"]);
    crate::window::close(w);
}

#[test]
fn scoped_query_selector_matches_scope_root() {
    let doc = parse_html("<section id='scope'><p id='a'></p><div><p id='b'></p></div></section>");
    let scope_id = doc.get_element_by_id("scope").unwrap();
    let scope = doc.get_box_by_id(scope_id).unwrap();

    let scoped = crate::dom::query::matching_ids_from(scope, ":scope > p", false);
    assert_eq!(
        scoped,
        vec![doc.get_element_by_id("a").unwrap()],
        ":scope should name the subtree root, not every descendant"
    );

    let root_only = crate::dom::query::matching_ids_from(scope, ":scope", false);
    assert_eq!(root_only, vec![scope_id]);
}

#[test]
fn document_query_selector_has_url_state_pseudo_classes() {
    let doc = crate::html::parse_html_with_base(
        "<section id=outer><p id=hit>target</p></section>\
         <a id=local href=\"#hit\">local</a>\
         <a id=remote href=\"https://example.test/other.html#hit\">remote</a>",
        "https://example.test/page.html#hit",
    );

    assert_eq!(
        doc.query_selector(":target").unwrap(),
        doc.get_element_by_id("hit").unwrap()
    );
    assert_eq!(
        doc.query_selector("section:target-within").unwrap(),
        doc.get_element_by_id("outer").unwrap()
    );
    assert_eq!(
        doc.query_selector("a:local-link").unwrap(),
        doc.get_element_by_id("local").unwrap()
    );
    assert_eq!(
        doc.query_selector_all("a:local-link"),
        vec![doc.get_element_by_id("local").unwrap()]
    );
}

#[test]
fn document_query_selector_has_media_state_pseudo_classes() {
    let mut doc = parse_html(
        "<video id=movie src=clip.mp4></video>\
         <audio id=sound src=tone.ogg></audio>",
    );
    let video = doc.get_element_by_id("movie").unwrap();
    let audio = doc.get_element_by_id("sound").unwrap();

    assert_eq!(doc.query_selector("video:paused"), Some(video));
    assert_eq!(doc.query_selector("video:playing"), None);

    assert!(doc.media_play(video));
    assert_eq!(doc.query_selector("video:playing"), Some(video));
    assert_eq!(doc.query_selector("video:paused"), None);

    assert!(doc.media_pause(video));
    assert_eq!(doc.query_selector("video:paused"), Some(video));

    assert_eq!(doc.query_selector("audio:muted"), None);
    assert!(doc.media_set_muted(audio, true));
    assert_eq!(doc.query_selector("audio:muted"), Some(audio));
}

#[test]
fn media_state_pseudo_classes_recascade_after_state_changes() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(
        "<style>
           video:paused { color: rgb(1, 2, 3); }
           video:playing { color: rgb(4, 5, 6); }
           video:muted { background-color: rgb(7, 8, 9); }
         </style>
         <video id=movie src=clip.mp4></video>",
        400.0,
    );
    let video = doc.get_element_by_id("movie").unwrap();

    assert_eq!(doc.computed_style_property(video, "color"), "rgb(1, 2, 3)");

    assert!(doc.media_play(video));
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property(video, "color"), "rgb(4, 5, 6)");

    assert!(doc.media_set_muted(video, true));
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(
        doc.computed_style_property(video, "background-color"),
        "rgb(7, 8, 9)"
    );
}

#[test]
fn svg_animation_dom_controls_target_projected_animation_node() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="click" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let animate = doc.get_element_by_id("move").unwrap();
    assert!(doc.svg_begin_element(animate));
    assert!(doc.svg_end_element_at(animate, 1.0));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 2);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
    assert_eq!(root.svg_animation_controls[1].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[1].1, "end");
}

#[test]
fn svg_animation_element_read_api_exposes_target_and_timing() {
    let doc = parse_html(
        r##"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10"/>
             <animate id="move" href="#box" attributeName="x" values="0;10" begin="1.5s" dur="2s"/>
           </svg>"##,
    );
    let animation = doc.get_element_by_id("move").unwrap();
    let target = doc.get_element_by_id("box").unwrap();

    assert_eq!(doc.svg_animation_target_element(animation), Some(target));
    assert_eq!(doc.svg_animation_start_time(animation), Some(1.5));
    assert_eq!(doc.svg_animation_current_time(animation), Some(0.0));
    assert_eq!(doc.svg_animation_simple_duration(animation), Some(2.0));
}

#[test]
fn html_media_play_pause_tick_and_events_are_stateful() {
    use crate::dom::events::ListenerOptions;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let mut doc =
        parse_html(r#"<video id="movie" src="clip.mp4" data-duration="2" preload="none"></video>"#);
    let video = doc.get_element_by_id("movie").unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));

    for event_type in [
        "loadedmetadata",
        "durationchange",
        "play",
        "playing",
        "timeupdate",
        "ended",
    ] {
        let seen = seen.clone();
        doc.add_event_listener(
            video,
            event_type,
            Box::new(move |event, _doc: &mut crate::Document| {
                seen.lock().unwrap().push(event.event_type.clone());
            }),
            ListenerOptions::default(),
        );
    }

    assert_eq!(doc.media_current_src(video).as_deref(), Some("clip.mp4"));
    assert_eq!(doc.media_paused(video), Some(true));
    assert_eq!(doc.media_duration(video), Some(2.0));
    assert!(doc.media_play(video));
    assert_eq!(doc.media_paused(video), Some(false));

    // A video clock only advances while decoded frames are available (HTML:
    // no playback progress without data), so feed a synthetic 2 s stream.
    let frames = [0.0, 0.5, 1.0, 1.5, 2.0].map(|timestamp| crate::video::VideoFrame {
        presentation_size: None,
        width: 1,
        height: 1,
        rgba: Arc::new(vec![0, 0, 0, 255]),
        timestamp,
    });
    assert!(doc.media_queue_video_frames(video, frames.to_vec()));
    let start = Instant::now();
    doc.media_states.get_mut(&video).unwrap().last_tick = Some(start);
    assert!(doc.tick_media(start + Duration::from_millis(750)));
    assert!(doc.media_current_time(video).unwrap() >= 0.74);

    doc.tick_media(start + Duration::from_millis(2500));
    assert_eq!(doc.media_current_time(video), Some(2.0));
    assert_eq!(doc.media_ended(video), Some(true));
    assert_eq!(doc.media_paused(video), Some(true));

    // Media events are queued tasks (HTML §4.8.11); run the event loop turn.
    doc.run_queued_tasks();
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|e| e == "loadedmetadata"));
    assert!(seen.iter().any(|e| e == "play"));
    assert!(seen.iter().any(|e| e == "playing"));
    assert!(seen.iter().any(|e| e == "timeupdate"));
    assert!(seen.iter().any(|e| e == "ended"));
}

#[test]
fn pointer_gesture_dispatches_one_dom_click() {
    use crate::dom::events::ListenerOptions;
    use std::sync::{Arc, Mutex};

    let doc = parse_html(r#"<button id="target" style="width:100px;height:40px">Click</button>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let button = frame.doc.get_element_by_id("target").unwrap();
    let rect = frame.doc.find_webcore(button).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let clicks = Arc::new(Mutex::new(0usize));
    let seen = clicks.clone();
    frame.doc.add_event_listener(
        button,
        "click",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        ListenerOptions::default(),
    );

    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(*clicks.lock().unwrap(), 1);
}

#[test]
fn direct_mouse_click_dispatches_once_to_target_and_ancestor() {
    use crate::dom::events::ListenerOptions;
    use std::sync::{Arc, Mutex};

    let doc = parse_html(r#"<button id="target" style="width:100px;height:40px">Click</button>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let button = frame.doc.get_element_by_id("target").unwrap();
    let root = frame.doc.root.node_id;
    let rect = frame.doc.find_webcore(button).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let calls = Arc::new(Mutex::new((0usize, 0usize)));

    let target_calls = calls.clone();
    frame.doc.add_event_listener(
        button,
        "click",
        Box::new(move |_, _| {
            target_calls.lock().unwrap().0 += 1;
        }),
        ListenerOptions::default(),
    );
    let root_calls = calls.clone();
    frame.doc.add_event_listener(
        root,
        "click",
        Box::new(move |_, _| {
            root_calls.lock().unwrap().1 += 1;
        }),
        ListenerOptions::default(),
    );

    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::Click, point, 0);
    assert_eq!(*calls.lock().unwrap(), (1, 1));
}

#[test]
fn clicking_video_toggles_media_playback() {
    let doc = parse_html(
        r#"<video id="movie" controls width="320" height="180" src="clip.mp4"></video>"#,
    );
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();

    let video = frame.doc.get_element_by_id("movie").unwrap();
    let rect = frame.doc.find_webcore(video).unwrap().layout.border_rect;
    let point = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);

    assert_eq!(frame.doc.media_paused(video), Some(true));
    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(frame.doc.media_paused(video), Some(false));
    let list =
        crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    assert!(
        list.commands.iter().any(|cmd| matches!(
            cmd,
            crate::renderer::display_list::PaintCmd::Text { text, .. } if text == "Pause"
        )),
        "media display list should reflect playing state"
    );

    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(frame.doc.media_paused(video), Some(true));
}

#[test]
fn clicking_video_timeline_seeks_without_toggling_playback() {
    let doc = parse_html(
        r#"<video id="movie" controls width="320" height="180" data-duration="100" preload="none" src="clip.mp4"></video>"#,
    );
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();

    let video = frame.doc.get_element_by_id("movie").unwrap();
    assert_eq!(frame.doc.media_paused(video), Some(true));

    let layout =
        crate::video::controls::media_control_layout(frame.doc.find_webcore(video).unwrap()).unwrap();
    let point = (layout.timeline_x + layout.timeline_w * 0.5, layout.rail_y + layout.rail_h * 0.5);

    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    frame
        .doc
        .process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);

    let time = frame.doc.media_current_time(video).unwrap();
    assert!((49.0..=51.0).contains(&time));
    assert_eq!(frame.doc.media_paused(video), Some(true));
}

#[test]
fn controlled_media_is_focusable_and_keyboard_activates_playback() {
    let mut doc =
        parse_html(r#"<video id="movie" controls preload="none" src="clip.mp4"></video>"#);
    let video = doc.get_element_by_id("movie").unwrap();
    doc.focus(video);

    assert_eq!(doc.media_paused(video), Some(true));
    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        32,
        Some(' '),
        false,
        false,
        false,
        false
    ));
    assert_eq!(doc.media_paused(video), Some(false));
    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        13,
        None,
        false,
        false,
        false,
        false
    ));
    assert_eq!(doc.media_paused(video), Some(true));
}

#[test]
fn media_load_without_source_reports_no_source_instead_of_ready() {
    use crate::dom::events::ListenerOptions;
    use std::sync::{Arc, Mutex};

    let mut doc = parse_html(r#"<video id="movie" preload="none"></video>"#);
    let video = doc.get_element_by_id("movie").unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    for event_type in ["loadstart", "error", "loadedmetadata", "canplay"] {
        let seen = seen.clone();
        doc.add_event_listener(
            video,
            event_type,
            Box::new(move |event, _doc: &mut crate::Document| {
                seen.lock().unwrap().push(event.event_type.clone());
            }),
            ListenerOptions::default(),
        );
    }

    assert!(!doc.media_play(video));
    assert_eq!(
        doc.media_network_state(video),
        Some(crate::types::MEDIA_NETWORK_NO_SOURCE)
    );
    assert_eq!(
        doc.media_ready_state(video),
        Some(crate::types::MEDIA_HAVE_NOTHING)
    );
    assert_eq!(doc.media_paused(video), Some(true));
    doc.run_queued_tasks();
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        &["loadstart".to_string(), "error".to_string()]
    );
}

#[test]
fn html_media_load_selects_source_and_fires_ready_events() {
    use crate::dom::events::ListenerOptions;
    use std::sync::{Arc, Mutex};

    let mut doc =
        parse_html(r#"<audio id="sound" data-duration="3"><source src="tone.ogg"></audio>"#);
    // The parse-time resource selection's events are a turn of their own.
    doc.run_queued_tasks();
    let audio = doc.get_element_by_id("sound").unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));

    for event_type in [
        "loadstart",
        "loadedmetadata",
        "durationchange",
        "loadeddata",
        "canplay",
        "canplaythrough",
    ] {
        let seen = seen.clone();
        doc.add_event_listener(
            audio,
            event_type,
            Box::new(move |event, _doc: &mut crate::Document| {
                seen.lock().unwrap().push(event.event_type.clone());
            }),
            ListenerOptions::default(),
        );
    }

    assert_eq!(doc.media_current_src(audio).as_deref(), Some("tone.ogg"));
    assert!(doc.media_load(audio));
    assert_eq!(doc.media_duration(audio), Some(3.0));
    assert!(seen.lock().unwrap().is_empty(), "queued, not dispatched inside load()");
    doc.run_queued_tasks();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "loadstart",
            "loadedmetadata",
            "durationchange",
            "loadeddata",
            "canplay",
            "canplaythrough"
        ]
    );
}

#[test]
fn html_media_source_selection_uses_type_support() {
    let doc = parse_html(
        r#"<video id="movie">
            <source src="clip.mov" type="video/quicktime; codecs=&quot;hvc1&quot;">
            <source src="clip.mp4" type="video/mp4; codecs=&quot;avc1.42E01E&quot;">
        </video>"#,
    );
    let video = doc.get_element_by_id("movie").unwrap();

    // QuickTime/AVC is a supported MP4 alias; HEVC is not decodable here.
    assert_eq!(doc.media_can_play_type(video, "video/quicktime; codecs=\"hvc1\""), Some(""));
    assert_eq!(doc.media_can_play_type(video, "video/mp4"), Some("maybe"));
    assert_eq!(doc.media_current_src(video).as_deref(), Some("clip.mp4"));
}

#[test]
fn html_media_exposes_ready_network_and_reflected_attributes() {
    let mut doc =
        parse_html(r#"<video id="movie" controls loop preload="none" src="clip.mp4"></video>"#);
    let video = doc.get_element_by_id("movie").unwrap();

    assert_eq!(doc.media_controls(video), Some(true));
    assert_eq!(doc.media_autoplay(video), Some(false));
    assert_eq!(doc.media_loop(video), Some(true));
    assert_eq!(doc.media_preload(video).as_deref(), Some("none"));
    assert_eq!(
        doc.media_network_state(video),
        Some(crate::types::MEDIA_NETWORK_IDLE)
    );
    assert_eq!(
        doc.media_ready_state(video),
        Some(crate::types::MEDIA_HAVE_NOTHING)
    );

    assert!(doc.media_load(video));
    assert_eq!(
        doc.media_ready_state(video),
        Some(crate::types::MEDIA_HAVE_ENOUGH_DATA)
    );
}

#[test]
fn html_media_text_tracks_are_discovered_from_track_children() {
    let doc = parse_html(
        r#"<video id="movie">
             <track kind="captions" label="English CC" srclang="en" src="captions.vtt" default>
             <track kind="bogus" label="Fallback" src="fallback.vtt">
           </video>"#,
    );
    let video = doc.get_element_by_id("movie").unwrap();
    let tracks = doc.media_text_tracks(video).unwrap();

    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].kind, "captions");
    assert_eq!(tracks[0].label, "English CC");
    assert_eq!(tracks[0].language, "en");
    assert_eq!(tracks[0].src, "captions.vtt");
    assert!(tracks[0].default);
    assert_eq!(tracks[1].kind, "subtitles");
    assert_eq!(tracks[1].src, "fallback.vtt");
}

#[test]
fn html_media_autoplay_initializes_playback_state_after_parse() {
    let mut doc = parse_html(
        r#"<video id="movie" autoplay loop preload="none" src="clip.mp4" data-duration="8"></video>"#,
    );
    let video = doc.get_element_by_id("movie").unwrap();

    assert_eq!(doc.media_autoplay(video), Some(true));
    assert_eq!(doc.media_paused(video), Some(false));
    assert_eq!(
        doc.media_ready_state(video),
        Some(crate::types::MEDIA_HAVE_ENOUGH_DATA)
    );
    assert!(
        doc.media_states
            .get(&video)
            .is_some_and(|s| s.metadata_loaded)
    );
}

#[test]
fn html_media_playback_rate_and_loop_affect_time_progression() {
    use std::time::{Duration, Instant};

    let mut doc = parse_html(r#"<video id="movie" loop data-duration="1" src="clip.mp4"></video>"#);
    let video = doc.get_element_by_id("movie").unwrap();

    assert_eq!(doc.media_playback_rate(video), Some(1.0));
    assert!(doc.media_set_playback_rate(video, 2.0));
    assert_eq!(doc.media_playback_rate(video), Some(2.0));
    assert!(doc.media_play(video));

    let start = Instant::now();
    doc.media_states.get_mut(&video).unwrap().last_tick = Some(start);
    assert!(doc.tick_media(start + Duration::from_millis(750)));
    assert_eq!(doc.media_ended(video), Some(false));
    assert!(doc.media_current_time(video).unwrap() < 1.0);
}

#[test]
fn html_media_volume_muted_and_playback_rate_are_stateful() {
    let mut doc = parse_html(r#"<audio id="sound" src="tone.ogg"></audio>"#);
    let audio = doc.get_element_by_id("sound").unwrap();

    assert_eq!(doc.media_volume(audio), Some(1.0));
    assert!(doc.media_set_volume(audio, 0.25));
    assert_eq!(doc.media_volume(audio), Some(0.25));
    assert!(doc.media_set_volume(audio, 3.0));
    assert_eq!(doc.media_volume(audio), Some(1.0));

    assert_eq!(doc.media_muted(audio), Some(false));
    assert!(doc.media_set_muted(audio, true));
    assert_eq!(doc.media_muted(audio), Some(true));

    assert!(!doc.media_set_playback_rate(audio, 0.0));
    assert!(doc.media_set_playback_rate(audio, 1.5));
    assert_eq!(doc.media_playback_rate(audio), Some(1.5));
}

#[test]
fn html_media_eventbase_starts_svg_animation_by_dom_id() {
    let mut doc = parse_html(
        r##"
        <video id="movie" data-duration="5" src="clip.mp4"></video>
        <svg width="20" height="20">
          <rect id="box" x="0" y="0" width="10" height="10">
            <animate id="move" attributeName="x" from="0" to="10" begin="movie.play" dur="1s"/>
          </rect>
        </svg>
        "##,
    );
    let video = doc.get_element_by_id("movie").unwrap();
    assert!(doc.media_play(video));
    // `play` is a queued media element task (HTML §4.8.11).
    doc.run_queued_tasks();

    let svg_root = doc.query_selector("svg").unwrap();
    let root = doc.find_webcore(svg_root).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn non_svg_dispatch_eventbase_starts_svg_animation_by_dom_id() {
    let mut doc = parse_html(
        r##"
        <button id="go">go</button>
        <svg width="20" height="20">
          <rect id="box" x="0" y="0" width="10" height="10">
            <animate id="move" attributeName="x" from="0" to="10" begin="go.click" dur="1s"/>
          </rect>
        </svg>
        "##,
    );
    let button = doc.get_element_by_id("go").unwrap();
    let mut event = crate::dom::events::DomEvent::new("click", button);
    doc.dispatch_event(&mut event);

    let svg_root = doc.query_selector("svg").unwrap();
    let root = doc.find_webcore(svg_root).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_click_event_starts_matching_smil_animation() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="click" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let rect = doc.get_element_by_id("box").unwrap();
    doc.fire_element_click(rect);

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_mouseover_event_starts_matching_smil_animation() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="mouseover" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let rect = doc.get_element_by_id("box").unwrap();
    assert!(doc.svg_trigger_event(rect, "mouseover"));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_load_event_starts_matching_smil_animation_after_parse() {
    let doc = crate::load_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="load" dur="2s"/>
             </rect>
           </svg>"#,
        400.0,
    );

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_dom_content_loaded_event_starts_matching_smil_animation_after_parse() {
    let doc = crate::load_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="DOMContentLoaded" dur="2s"/>
             </rect>
           </svg>"#,
        400.0,
    );

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_unload_event_starts_matching_smil_animation() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="unload" dur="2s"/>
             </rect>
           </svg>"#,
    );

    assert!(doc.svg_trigger_projected_tree_event("unload"));
    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_dispatch_event_starts_matching_smil_animation() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="custom" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let rect = doc.get_element_by_id("box").unwrap();
    let mut event = crate::dom::events::DomEvent::new("custom", rect);
    assert!(doc.dispatch_event(&mut event));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_begin_element_at_preserves_negative_offset() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="indefinite" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let animate = doc.get_element_by_id("move").unwrap();
    assert!(doc.svg_begin_element_at(animate, -0.5));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert!(root.svg_animation_controls[0].2 < 0.0);
}

#[test]
fn svg_access_key_animation_starts_from_keydown() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="accessKey(m)" dur="2s"/>
             </rect>
           </svg>"#,
    );

    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'm' as u32,
        Some('m'),
        false,
        false,
        false,
        false,
    ));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_keyup_event_starts_matching_smil_animation_on_focused_svg_node() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" tabindex="0" x="0" width="10" height="10">
               <animate id="move" attributeName="x" values="0;10" begin="keyup" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let rect = doc.get_element_by_id("box").unwrap();
    doc.focused_box = rect;

    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyUp,
        'k' as u32,
        Some('k'),
        false,
        false,
        false,
        false,
    ));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 1);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[0].1, "begin");
}

#[test]
fn svg_pointer_and_mouse_edge_events_start_matching_smil_animation() {
    let mut doc = parse_html(
        r#"<svg id="icon" viewBox="0 0 10 10">
             <rect id="box" x="0" width="10" height="10">
               <animate id="enter" attributeName="x" values="0;10" begin="mouseenter" dur="2s"/>
               <animate id="pointer" attributeName="y" values="0;10" begin="pointerenter" dur="2s"/>
             </rect>
           </svg>"#,
    );
    let rect = doc.get_element_by_id("box").unwrap();
    assert!(doc.svg_trigger_event(rect, "mouseenter"));
    assert!(doc.svg_trigger_event(rect, "pointerenter"));

    let svg = doc.get_element_by_id("icon").unwrap();
    let root = doc.get_box_by_id(svg).unwrap();
    assert_eq!(root.svg_animation_controls.len(), 2);
    assert_eq!(root.svg_animation_controls[0].0, vec![0, 0]);
    assert_eq!(root.svg_animation_controls[1].0, vec![0, 1]);
}

fn tiny_animated_gif() -> Vec<u8> {
    tiny_animated_gif_with_delay(20)
}

fn tiny_animated_gif_with_delay(delay_ms: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        let red = image::RgbaImage::from_raw(1, 1, vec![255, 0, 0, 255]).unwrap();
        let blue = image::RgbaImage::from_raw(1, 1, vec![0, 0, 255, 255]).unwrap();
        encoder
            .encode_frame(image::Frame::from_parts(
                red,
                0,
                0,
                image::Delay::from_numer_denom_ms(delay_ms, 1),
            ))
            .unwrap();
        encoder
            .encode_frame(image::Frame::from_parts(
                blue,
                0,
                0,
                image::Delay::from_numer_denom_ms(delay_ms, 1),
            ))
            .unwrap();
    }
    bytes
}

#[test]
fn animated_image_expansion_keeps_preview_until_worker_completes() {
    let crate::html::DecodedImage::Animated(mut animated) =
        crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap()
    else {
        panic!("expected animated GIF")
    };
    let preview = animated.frames[0].pixels.clone();
    assert!(!crate::html::poll_animated_image_expansion(
        &mut animated,
        1,
        1
    ));
    assert!(std::sync::Arc::ptr_eq(&preview, &animated.frames[0].pixels));
    assert_eq!(animated.frames.len(), 1);
    assert!(animated.pending_decode.is_some());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !crate::html::poll_animated_image_expansion(&mut animated, 1, 1) {
        assert!(
            std::time::Instant::now() < deadline,
            "animation worker did not publish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(animated.pending_decode.is_none());
    assert!(animated.fully_decoded);
    assert_eq!(animated.frames.len(), 2);
    assert_eq!(&animated.frames[0].pixels[..4], &[255, 0, 0, 255]);
    assert_eq!(&animated.frames[1].pixels[..4], &[0, 0, 255, 255]);
}

#[test]
fn gif_decode_preserves_animation_frames() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap();
    let crate::html::DecodedImage::Animated(mut animated) = decoded else {
        panic!("animated GIF should decode as animated image");
    };
    assert_eq!(
        (animated.intrinsic_width, animated.intrinsic_height),
        (1, 1)
    );
    assert_eq!((animated.width, animated.height), (1, 1));
    assert!(animated.can_animate());
    assert_eq!(animated.frames.len(), 1);
    assert_eq!(&animated.frames[0].pixels[..4], &[255, 0, 0, 255]);

    assert!(crate::html::expand_animated_image_to_size(
        &mut animated,
        1,
        1
    ));
    assert_eq!(animated.frames.len(), 2);
    assert_eq!(&animated.frames[0].pixels[..4], &[255, 0, 0, 255]);
    assert_eq!(&animated.frames[1].pixels[..4], &[0, 0, 255, 255]);
}

#[test]
fn animated_gif_keeps_decode_resolution_when_early_layout_is_small() {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            let frame = image::RgbaImage::from_pixel(100, 20, image::Rgba(color));
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    let crate::html::DecodedImage::Animated(mut animated) =
        crate::html::decode_image_bytes_ex(&bytes).unwrap()
    else {
        panic!("expected animated GIF");
    };
    assert_eq!((animated.width, animated.height), (100, 20));
    assert!(crate::html::expand_animated_image_to_size(
        &mut animated,
        12,
        8
    ));
    assert_eq!((animated.width, animated.height), (100, 20));
    assert!(
        animated
            .frames
            .iter()
            .all(|frame| frame.pixels.len() == 100 * 20 * 4)
    );
}

#[test]
fn single_frame_data_gif_decodes_as_raster_image() {
    let decoded = crate::html::load_decoded_image_from_src(
        "data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==",
        "",
    )
    .expect("1x1 data GIF should decode");

    let crate::html::DecodedImage::Raster(_, w, h) = decoded else {
        panic!("single-frame GIF should become a raster image");
    };
    assert_eq!((w, h), (1, 1));
}

fn wait_for_animation_frames(doc: &mut crate::types::Document, now: std::time::Instant) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !doc.tick_animated_images(now) {
        assert!(
            std::time::Instant::now() < deadline,
            "animation worker did not publish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn animated_image_tick_advances_rendered_pixels_without_layout() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap();
    let mut node = crate::types::WebCore::new("img");
    crate::html::set_decoded_image_on_node(&mut node, decoded);
    node.animated_image_last_tick = Some(std::time::Instant::now());

    let mut doc = crate::types::Document::new();
    doc.root.children.push(node);
    let start = doc.root.children[0].animated_image_last_tick.unwrap();
    wait_for_animation_frames(&mut doc, start);
    let start_pixels = doc.root.children[0].image_data.clone().unwrap();
    let now = start + std::time::Duration::from_millis(25);

    assert!(doc.tick_animated_images(now));
    let next_pixels = doc.root.children[0].image_data.clone().unwrap();
    assert_ne!(&start_pixels[..4], &next_pixels[..4]);
    assert_eq!(&next_pixels[..4], &[0, 0, 255, 255]);
    assert!(doc.has_animated_images());
    assert!(!doc.needs_animation_frame);
}

#[test]
fn animated_image_tick_respects_declared_frame_delay() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif_with_delay(250)).unwrap();
    let mut node = crate::types::WebCore::new("img");
    crate::html::set_decoded_image_on_node(&mut node, decoded);
    node.animated_image_last_tick = Some(std::time::Instant::now());

    let mut doc = crate::types::Document::new();
    doc.root.children.push(node);
    let start = doc.root.children[0].animated_image_last_tick.unwrap();
    wait_for_animation_frames(&mut doc, start);
    let start_pixels = doc.root.children[0].image_data.clone().unwrap();

    assert!(!doc.tick_animated_images(start + std::time::Duration::from_millis(100)));
    assert_eq!(
        doc.root.children[0].image_data.clone().unwrap().as_slice(),
        start_pixels.as_slice()
    );

    assert!(doc.tick_animated_images(start + std::time::Duration::from_millis(250)));
    let next_pixels = doc.root.children[0].image_data.clone().unwrap();
    assert_eq!(&next_pixels[..4], &[0, 0, 255, 255]);
}

#[test]
fn animated_image_tick_catches_up_without_discarding_elapsed_time() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif_with_delay(20)).unwrap();
    let mut node = crate::types::WebCore::new("img");
    crate::html::set_decoded_image_on_node(&mut node, decoded);
    let start = std::time::Instant::now();
    node.animated_image_last_tick = Some(start);
    let mut doc = crate::types::Document::new();
    doc.root.children.push(node);
    wait_for_animation_frames(&mut doc, start);

    assert!(doc.tick_animated_images(start + std::time::Duration::from_millis(65)));
    assert_eq!(doc.root.children[0].animated_image_frame, 1);
    assert_eq!(
        doc.root.children[0].animated_image_last_tick,
        Some(start + std::time::Duration::from_millis(60))
    );
    assert!(!doc.tick_animated_images(start + std::time::Duration::from_millis(75)));
    assert!(doc.tick_animated_images(start + std::time::Duration::from_millis(80)));
    assert_eq!(doc.root.children[0].animated_image_frame, 0);
}

#[test]
fn animated_image_tick_reports_the_image_paint_rect() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap();
    let mut node = crate::types::WebCore::new("img");
    crate::html::set_decoded_image_on_node(&mut node, decoded);
    node.layout.border_rect = crate::types::Rect::new(12.0, 34.0, 56.0, 78.0);
    node.layout.margin_rect = node.layout.border_rect;
    node.animated_image_last_tick = Some(std::time::Instant::now());

    let mut doc = crate::types::Document::new();
    doc.root.children.push(node);
    let start = doc.root.children[0].animated_image_last_tick.unwrap();
    wait_for_animation_frames(&mut doc, start);
    let now = start + std::time::Duration::from_millis(25);

    let tick = doc.tick_animated_images_in_viewport_detailed(now, 0.0, 200.0);
    assert!(tick.changed_any);
    assert_eq!(
        tick.paint_rects,
        vec![crate::types::Rect::new(12.0, 34.0, 56.0, 78.0)]
    );
}

#[test]
fn async_animated_image_install_marks_intrinsic_layout_dirty() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap();
    let mut doc = crate::types::Document::new();
    doc.root.children.push(crate::types::WebCore::new("img"));
    doc.root.children[0].attributes.insert("src", "memory:animated-gif");
    doc.root.children[0].resolved_src = "memory:animated-gif".into();
    doc.root.layout.layout_dirty = false;
    doc.root.layout.intrinsic_dirty = false;
    doc.root.has_dirty_layout_descendant = false;
    doc.root.children[0].layout.layout_dirty = false;
    doc.root.children[0].layout.intrinsic_dirty = false;
    doc.root.children[0].has_dirty_layout_descendant = false;

    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: 0,
        path: vec![0],
        target: crate::types::PendingImageTarget::Element,
        url: "memory:animated-gif".to_string(),
        decoded,
    })
    .unwrap();
    doc.pending_images = Some(rx);

    assert!(doc.poll_pending_images());
    assert_eq!(
        (
            doc.root.children[0].image_width,
            doc.root.children[0].image_height
        ),
        (1, 1)
    );
    assert!(doc.root.children[0].layout.layout_dirty);
    assert!(doc.root.children[0].layout.intrinsic_dirty);
    assert!(doc.root.has_dirty_layout_descendant);
    assert!(doc.root.layout.intrinsic_dirty);
}

#[test]
fn svg_image_resource_arrival_repaints_owner_without_changing_layout() {
    use crate::types::{PendingImageResult, PendingImageTarget, Rect, WebCore};
    let mut doc = crate::types::Document::new();
    doc.base_url = "https://example.test/index.html".into();
    let mut svg = WebCore::new("svg");
    svg.svg_document = Some(Box::new(crate::svg::parse_svg_document("<svg><image href='photo.png'/></svg>").unwrap()));
    svg.layout.border_rect = Rect::new(10.0, 20.0, 100.0, 80.0);
    svg.layout.layout_dirty = false;
    svg.layout.intrinsic_dirty = false;
    doc.root.children.push(svg);
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(PendingImageResult::Loaded {
        node_id: 0, path: vec![0], target: PendingImageTarget::SvgReference,
        url: "https://example.test/photo.png".into(),
        decoded: crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255, 0, 0, 255]), 1, 1),
    }).unwrap();
    doc.pending_images = Some(rx);
    let poll = doc.poll_pending_images_detailed();
    assert!(poll.loaded_any);
    assert!(!poll.needs_relayout);
    assert_eq!(poll.paint_rects, [Rect::new(10.0, 20.0, 100.0, 80.0)]);
    assert!(!doc.root.children[0].layout.layout_dirty);
    assert!(doc.root.children[0].svg_document.as_deref().unwrap().pending_external_resources(&doc.base_url).is_empty());
}

#[test]
fn terminal_empty_alt_images_use_zero_natural_size_without_collapsing_css_boxes() {
    // Standards mode collapses a width-only empty alternative to its edges
    // (Chrome: 0×0 content); quirks mode keeps the sized fallback.
    // Chrome: in standards mode an image with neither src nor alt has a 0×0
    // natural size (`missing` is 96×0); quirks mode keeps the icon fallback.
    for (doctype, expected_auto, missing_h) in [("<!doctype html>", (0.0, 0.0), 0.0),
        ("", (96.0, crate::images::BROKEN_IMAGE_ICON_SIZE), crate::images::BROKEN_IMAGE_ICON_SIZE)] {
        let mut doc = parse_html(&format!("{doctype}<img id=auto alt='' style='width:96px'>
            <img id=fixed alt='' style='width:60px;height:40px'>
            <img id=zero alt=''>
            <img id=pending src='memory:pending-empty-alt' alt='' style='width:96px'>
            <img id=missing style='width:96px'>"));
        for name in ["auto", "fixed", "zero", "missing"] {
            let id = doc.get_element_by_id(name).unwrap();
            doc.find_webcore_mut(id).unwrap().image_load_failed = true;
        }
        crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        let node = |name| doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap();
        assert_eq!((node("auto").layout.content_rect.w, node("auto").layout.content_rect.h),
            expected_auto, "{doctype}");
        assert_eq!((node("fixed").layout.content_rect.w, node("fixed").layout.content_rect.h), (60.0, 40.0));
        assert_eq!((node("zero").layout.content_rect.w, node("zero").layout.content_rect.h), (0.0, 0.0));
        assert_eq!(node("missing").layout.content_rect.h, missing_h, "{doctype}");
        assert!(!node("pending").terminal_empty_image());
        assert_eq!((node("auto").image_width, node("auto").image_height), (0, 0));
    }
}

#[test]
fn async_empty_alt_failure_relayouts_metadata_then_recovers_on_decode() {
    let mut doc = parse_html("<!doctype html><img id=photo alt='' src='https://example.test/current.png' style='width:96px'>");
    let id = doc.get_element_by_id("photo").unwrap();
    let node = doc.find_webcore_mut(id).unwrap();
    node.image_width = 20;
    node.image_height = 10;
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 48.0);
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    tx.send(crate::types::PendingImageResult::Failed {
        node_id: id, path: vec![], target: crate::types::PendingImageTarget::Element,
        url: "https://example.test/current.png".into(), error: "terminal failure".into(),
    }).unwrap();
    let failed = doc.poll_pending_images_detailed();
    assert!(failed.needs_relayout);
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.find_webcore(id).unwrap().layout.content_rect.h, 0.0);
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: id, path: vec![], target: crate::types::PendingImageTarget::Element,
        url: "https://example.test/current.png".into(),
        decoded: crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap(),
    }).unwrap();
    let repaired = doc.poll_pending_images_detailed();
    assert!(repaired.needs_relayout);
    engine.layout(&mut doc, 400.0);
    let node = doc.find_webcore(id).unwrap();
    assert!(!node.image_load_failed);
    assert!(node.layout.content_rect.h > 0.0);
}

#[test]
fn failed_image_fallback_has_no_invented_ratio_or_natural_dimensions() {
    let mut doc = parse_html("<img id=wide style='width:96px'><img id=tall style='height:80px'>");
    for name in ["wide", "tall"] {
        let id = doc.get_element_by_id(name).unwrap();
        doc.find_webcore_mut(id).unwrap().image_load_failed = true;
    }
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let wide = doc.find_webcore(doc.get_element_by_id("wide").unwrap()).unwrap();
    let tall = doc.find_webcore(doc.get_element_by_id("tall").unwrap()).unwrap();
    assert_eq!((wide.layout.content_rect.w, wide.layout.content_rect.h), (96.0, crate::images::BROKEN_IMAGE_ICON_SIZE));
    assert_eq!((tall.layout.content_rect.w, tall.layout.content_rect.h), (crate::images::BROKEN_IMAGE_ICON_SIZE, 80.0));
    assert_eq!((wide.image_width, wide.image_height), (0, 0));
}

#[test]
fn failed_image_request_repaints_only_after_terminal_current_failure() {
    let mut doc = parse_html("<img id=photo src='https://example.test/current.png' width=80 height=40>");
    let id = doc.get_element_by_id("photo").unwrap();
    let rect = crate::types::Rect::new(20.0, 30.0, 80.0, 40.0);
    doc.find_webcore_mut(id).unwrap().layout.border_rect = rect;
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    assert!(!doc.find_webcore(id).unwrap().image_load_failed);
    assert!(!doc.poll_pending_images_detailed().loaded_any);
    let fail = |url: &str, target| crate::types::PendingImageResult::Failed {
        node_id: id, path: vec![], target, url: url.into(), error: "terminal failure".into(),
    };
    tx.send(fail("https://example.test/old.png", crate::types::PendingImageTarget::Element)).unwrap();
    assert!(!doc.poll_pending_images_detailed().loaded_any);
    assert!(!doc.find_webcore(id).unwrap().image_load_failed);
    tx.send(fail("https://example.test/old.png", crate::types::PendingImageTarget::ElementFallback)).unwrap();
    assert!(!doc.poll_pending_images_detailed().loaded_any);
    tx.send(fail("https://example.test/current.png", crate::types::PendingImageTarget::Element)).unwrap();
    let failed = doc.poll_pending_images_detailed();
    assert!(failed.loaded_any);
    assert!(doc.find_webcore(id).unwrap().image_load_failed);
    assert!(!failed.needs_relayout, "known image dimensions need paint damage only");
    assert!(failed.paint_rects.contains(&rect));
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: id, path: vec![], target: crate::types::PendingImageTarget::Element,
        url: "https://example.test/current.png".into(),
        decoded: crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap(),
    }).unwrap();
    assert!(doc.poll_pending_images_detailed().loaded_any);
    assert!(!doc.find_webcore(id).unwrap().image_load_failed);
}

#[test]
fn async_image_success_clears_stale_errors_for_same_target() {
    let decoded = crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap();
    let mut doc = crate::types::Document::new();
    doc.root.children.push(crate::types::WebCore::new("img"));
    doc.root.children[0].attributes.insert("src", "data:image/gif;base64,ok");
    doc.root.children[0].resolved_src = "data:image/gif;base64,ok".into();
    doc.image_load_errors.push((
        vec![0],
        crate::types::PendingImageTarget::ElementFallback,
        "data:image/gif;base64,bad".to_string(),
        "builder error".to_string(),
    ));
    doc.image_load_errors.push((
        vec![0],
        crate::types::PendingImageTarget::Background,
        "bad-bg.png".to_string(),
        "builder error".to_string(),
    ));

    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: 0,
        path: vec![0],
        target: crate::types::PendingImageTarget::ElementFallback,
        url: "data:image/gif;base64,ok".to_string(),
        decoded,
    })
    .unwrap();
    doc.pending_images = Some(rx);

    assert!(doc.poll_pending_images());
    assert_eq!(doc.image_load_errors.len(), 1);
    assert_eq!(
        doc.image_load_errors[0].1,
        crate::types::PendingImageTarget::Background
    );
}

#[test]
fn async_image_completion_without_matching_source_is_rejected() {
    use crate::types::{PendingImageResult, PendingImageTarget, WebCore};

    for target in [PendingImageTarget::Element, PendingImageTarget::ElementFallback] {
        for source in [None, Some("memory:current")] {
            let mut doc = crate::types::Document::new();
            let mut image = WebCore::new("img");
            if let Some(source) = source {
                image.attributes.insert("src", source);
                image.resolved_src = source.into();
            }
            doc.root.children.push(image);
            doc.image_load_errors.push((vec![0], target, "memory:unknown".into(), "existing error".into()));
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(PendingImageResult::Loaded {
                node_id: 0,
                path: vec![0],
                target,
                url: "memory:unknown".into(),
                decoded: crate::html::decode_image_bytes_ex(&tiny_animated_gif()).unwrap(),
            }).unwrap();
            doc.pending_images = Some(rx);
            assert!(!doc.poll_pending_images(), "target={target:?}, source={source:?}");
            let image = &doc.root.children[0];
            assert!(image.image_data.is_none());
            assert!(image.animated_image.is_none());
            assert_eq!((image.image_width, image.image_height), (0, 0));
            assert_eq!(doc.image_load_errors.len(), 1, "rejected completion must not clear errors");
            assert_eq!(doc.image_load_errors[0].2, "memory:unknown");
        }
    }
}

#[test]
fn stale_mask_image_set_response_does_not_replace_new_source() {
    let mut doc = parse_html(
        r#"<div id="masked" style="mask-image:image-set(url(https://example.test/old.png) 1x, url(https://example.test/old2.png) 2x)"></div>"#,
    );
    let id = doc.get_element_by_id("masked").unwrap();
    let node = doc.find_webcore_mut(id).unwrap();
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut node.style),
        "mask-image",
        "image-set(url(https://example.test/new.png) 1x, url(https://example.test/new2.png) 2x)",
    );

    let (tx, rx) = std::sync::mpsc::channel();
    let decoded = crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1);
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: id,
        path: Vec::new(),
        target: crate::types::PendingImageTarget::Mask,
        url: "https://example.test/old.png".to_string(),
        decoded: decoded.clone(),
    })
    .unwrap();
    doc.pending_images = Some(rx);
    doc.poll_pending_images();
    assert!(doc.find_webcore(id).unwrap().mask_images.is_none());

    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(crate::types::PendingImageResult::Loaded {
        node_id: id,
        path: Vec::new(),
        target: crate::types::PendingImageTarget::Mask,
        url: "https://example.test/new.png".to_string(),
        decoded,
    })
    .unwrap();
    doc.pending_images = Some(rx);
    doc.poll_pending_images();
    assert!(
        doc.find_webcore(id)
            .unwrap()
            .mask_images
            .as_ref()
            .unwrap()
            .first
            .is_some()
    );
}



/// HTML rendering: a failed `alt=""` image represents nothing (Chrome:
/// `width:96px; height:auto` leaves just its 1px borders, 2×2), unless both
/// dimensions are specified (96×48 stays sized).
#[test]
fn failed_empty_alt_image_without_both_dimensions_has_no_content_box() {
    let mut doc = parse_html("<!doctype html><style>img{border:1px solid}</style>\
        <img id=auto alt='' style='width:96px;height:auto'><img id=fixed alt='' style='width:96px;height:48px'>");
    for name in ["auto", "fixed"] {
        let id = doc.get_element_by_id(name).unwrap();
        doc.find_webcore_mut(id).unwrap().image_load_failed = true;
    }
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let rect = |name: &str| doc.get_bounding_client_rect(doc.get_element_by_id(name).unwrap()).unwrap();
    assert_eq!((rect("auto").w, rect("auto").h), (2.0, 2.0));
    assert_eq!((rect("fixed").w, rect("fixed").h), (98.0, 50.0));
}

/// CSSOM View §7: a table's client rect is its table wrapper box, which
/// holds the caption as well as the table box. Chrome 155 (16px Arial):
/// an inline-table with a top caption and a block table with a bottom
/// caption each report one 40px rect spanning caption and table.
#[test]
fn table_client_rects_are_the_wrapper_box_including_the_caption() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><style>body{margin:0;font:16px Arial}td{padding:0}table{border-spacing:0}</style>
        <div>ab <table id=t style="display:inline-table;border:2px solid"><caption id=c>cap</caption><tr><td id=x>x</td></tr></table> cd</div>
        <div><table id=t2 style="border:2px solid;margin:5px"><caption id=c2 style="caption-side:bottom">bottom</caption><tr><td id=y>y</td></tr></table></div>"#, 400.0);
    for (table, caption, cell) in [("t", "c", "x"), ("t2", "c2", "y")] {
        let id = |name: &str| doc.get_element_by_id(name).unwrap();
        let rects = doc.get_client_rects(id(table));
        assert_eq!(rects.len(), 1, "{table}: {rects:?}");
        let (r, c, x) = (rects[0], doc.get_bounding_client_rect(id(caption)).unwrap(),
            doc.get_bounding_client_rect(id(cell)).unwrap());
        let contains = |outer: crate::types::Rect, inner: crate::types::Rect| outer.x <= inner.x + 0.5
            && outer.y <= inner.y + 0.5 && outer.right() >= inner.right() - 0.5 && outer.bottom() >= inner.bottom() - 0.5;
        assert!(contains(r, c) && contains(r, x), "{table}: {r:?} holds caption {c:?} and cell {x:?}");
        assert!((r.h - 40.0).abs() < 3.0, "{table}: {r:?}");
        let bounds = doc.get_bounding_client_rect(id(table)).unwrap();
        assert_eq!(bounds, r);
        assert!((doc.offset_height(id(table)) - r.h).abs() < 1.0, "{table}: offsetHeight");
    }
}

/// css-break-3 §5.4: `box-decoration-break: clone` gives every fragment of
/// a wrapped inline its own borders and padding, which also take inline
/// space where the line breaks. Chrome 155 (16px/30px Arial, 120px block,
/// 3px border, 10px padding): slice gives 68.1 then 70.8 wide rects;
/// clone gives 112.3 then 52.7, each fragment starting at the line start.
#[test]
fn cloned_inline_fragments_each_take_their_borders_and_padding() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><style>body{margin:0;font:16px/30px Arial}div{width:120px}
        span{border:3px solid;padding:0 10px}</style>
        <div>aa <span id=a>bbb ccc ddd eee</span> ff</div>
        <div><span id=b style="box-decoration-break:clone">bbb ccc ddd eee</span> ff</div>"#, 400.0);
    let rects = |name: &str| doc.get_client_rects(doc.get_element_by_id(name).unwrap()).iter()
        .map(|r| [r.x, r.w]).collect::<Vec<_>>();
    let close = |actual: Vec<[f32; 2]>, expected: [[f32; 2]; 2]| actual.len() == 2
        && actual.iter().zip(expected).all(|(a, e)| (a[0] - e[0]).abs() < 3.0 && (a[1] - e[1]).abs() < 4.0);
    assert!(close(rects("a"), [[22.3, 68.1], [0.0, 70.8]]), "slice: {:?}", rects("a"));
    assert!(close(rects("b"), [[0.0, 112.3], [0.0, 52.7]]), "clone: {:?}", rects("b"));
}
