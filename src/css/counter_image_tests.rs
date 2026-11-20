use super::*;
use crate::types::GeneratedContentPart::{CounterImage, Text};

#[test]
fn image_counter_symbols_preserve_algorithms_affixes_padding_and_fallback() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(r#"
        @counter-style additive {system:additive;additive-symbols:2 url(a.svg),1 url(b.svg);suffix:' '}
        @counter-style digits {system:numeric;symbols:url(a.svg) url(b.svg);suffix:' '}
        @counter-style decorated {system:extends digits;prefix:url(p.svg);suffix:url(s.svg);negative:url(n.svg);pad:5 url(z.svg)}
    "#);
    let mut resolver = CounterStyleResolver::default();
    for (style, value, expected) in [
        ("symbols(cyclic url(a.svg) url(b.svg))", 0, vec![CounterImage("b.svg".into()), Text(" ".into())]),
        ("symbols(url(a.svg) url(b.svg))", 3, vec![CounterImage("a.svg".into()), CounterImage("a.svg".into()), Text(" ".into())]),
        ("symbols(numeric url(a.svg) url(b.svg))", 3, vec![CounterImage("b.svg".into()), CounterImage("b.svg".into()), Text(" ".into())]),
        ("symbols(alphabetic url(a.svg) url(b.svg))", 3, vec![CounterImage("a.svg".into()), CounterImage("a.svg".into()), Text(" ".into())]),
        ("symbols(fixed url(a.svg))", 2, vec![Text("2 ".into())]),
        ("symbols(url(a.svg))", 61, vec![Text("61 ".into())]),
        ("additive", 3, vec![CounterImage("a.svg".into()), CounterImage("b.svg".into()), Text(" ".into())]),
    ] {
        let parts = resolve_counter_style_marker_parts(&sheet, style, value, &mut resolver, 0).unwrap();
        let mut merged = Vec::new();
        super::super::apply::append_generated_parts(&mut merged, parts.content_parts());
        assert_eq!(merged, expected, "{style} / {value}");
    }
    let decorated = resolve_counter_style_marker_parts(&sheet, "decorated", -3, &mut resolver, 0).unwrap();
    let urls: Vec<_> = decorated.0.iter().filter_map(|symbol| match symbol {
        CounterSymbol::Image(url) => Some(url.as_ref()), _ => None,
    }).collect();
    assert_eq!(urls, ["p.svg", "n.svg", "z.svg", "z.svg", "b.svg", "b.svg", "s.svg"]);
    let counters = HashMap::from([("n".into(), vec![1, 2])]);
    let template = crate::css::resolve_content_value("counters(n, '/', symbols(cyclic url(a.svg) 'B'))");
    assert_eq!(resolve_styled_counter_parts(&template, &counters, &sheet, &mut resolver),
        vec![CounterImage("a.svg".into()), Text("/B".into())]);
}

fn svg_url(width: u32, height: u32, color: &str) -> String {
    format!("data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='{width}'%20height='{height}'%3E%3Crect%20width='100%25'%20height='100%25'%20fill='{color}'/%3E%3C/svg%3E")
}

fn wait_image(frame: &mut crate::frame::EngineFrame, id: u32, source: &str, size: (u32, u32)) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        frame.update_frame();
        let image = frame.doc.find_webcore(id).unwrap();
        if image.resolved_src == source && (image.image_width, image.image_height) == size
            && image.svg_document.is_some() && !frame.doc.has_dirty_layout() { return; }
        assert!(std::time::Instant::now() < deadline, "counter image failed to settle: {source}");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn authored_outside_image_markers_stream_and_reuse_the_element_resource() {
    let source = svg_url(32, 16, "red");
    for direction in ["ltr", "rtl"] {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}ul{{margin:40px;padding:0;direction:{direction}}}li::marker{{content:url("{source}")}}</style><ul><li id=item><span id=text>Item</span></li></ul>"#).as_bytes());
        frame.update_frame();
        let item_id = frame.doc.get_element_by_id("item").unwrap();
        let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
        assert_eq!(marker.tag, "::marker");
        let marker_id = marker.node_id;
        let image_id = marker.children[0].node_id;
        wait_image(&mut frame, image_id, &source, (32, 16));
        let item = frame.doc.find_webcore(item_id).unwrap();
        let marker = frame.doc.find_webcore(marker_id).unwrap();
        let image = frame.doc.find_webcore(image_id).unwrap();
        assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (32.0, 16.0));
        let anchor = if direction == "ltr" {
            marker.layout.margin_rect.right() - item.layout.border_rect.x
        } else {
            marker.layout.margin_rect.x - item.layout.border_rect.right()
        };
        assert!(anchor.abs() < 0.01, "{direction}: marker must stay outside its principal box");
        let text_id = frame.doc.get_element_by_id("text").unwrap();
        let text_rect = frame.doc.find_webcore(text_id).unwrap().layout.border_rect;
        frame.feed_html_chunk(b"<style>li::marker{color:blue}</style>");
        frame.update_frame();
        let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
        assert_eq!(marker.node_id, marker_id);
        assert_eq!(marker.children[0].node_id, image_id);
        assert!(marker.children[0].svg_document.is_some());
        assert_eq!(frame.doc.find_webcore(text_id).unwrap().layout.border_rect, text_rect);
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 500.0, 400.0);
        assert!(!list.commands.iter().any(|command| matches!(command,
            crate::renderer::display_list::PaintCmd::ListMarker { .. })));
        let replacement = svg_url(64, 8, "blue");
        frame.feed_html_chunk(format!(r#"<style>li::marker{{content:url("{replacement}")}}</style>"#).as_bytes());
        frame.update_frame();
        let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
        assert_eq!(marker.node_id, marker_id);
        let replacement_id = marker.children[0].node_id;
        assert_ne!(replacement_id, image_id);
        wait_image(&mut frame, replacement_id, &replacement, (64, 8));
    }
}

#[test]
fn outside_list_images_stream_without_advancing_text_and_retain_resource_identity() {
    let source = svg_url(32, 16, "green");
    for direction in ["ltr", "rtl"] {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}ol{{margin:40px;padding:0;direction:{direction};list-style:decimal outside url("{source}")}}li{{padding:12px;border:1px solid}}</style><ol><li id=item><span id=text>Item</span></li></ol>"#).as_bytes());
        frame.update_frame();
        let item_id = frame.doc.get_element_by_id("item").unwrap();
        let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
        assert_eq!(marker.tag, "::marker");
        let marker_id = marker.node_id;
        let image_id = marker.children[0].node_id;
        wait_image(&mut frame, image_id, &source, (32, 16));
        let item = frame.doc.find_webcore(item_id).unwrap();
        let marker = frame.doc.find_webcore(marker_id).unwrap();
        let image = frame.doc.find_webcore(image_id).unwrap();
        assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (32.0, 16.0));
        assert!(marker.layout.margin_rect.w > image.layout.border_rect.w,
            "preserved suffix space must contribute to outside marker width");
        if direction == "ltr" {
            assert!((marker.layout.margin_rect.right() - item.layout.border_rect.x).abs() < 0.01,
                "marker {:?}, principal {:?}, display {:?}", marker.layout.margin_rect, item.layout.border_rect, item.used_display());
        } else {
            assert!((marker.layout.margin_rect.x - item.layout.border_rect.right()).abs() < 0.01,
                "marker {:?}, principal {:?}, display {:?}", marker.layout.margin_rect, item.layout.border_rect, item.used_display());
        }
        let text_id = frame.doc.get_element_by_id("text").unwrap();
        let before = frame.doc.find_webcore(text_id).unwrap().layout.border_rect;
        frame.feed_html_chunk(b"<style>li::marker{color:blue}</style>");
        frame.update_frame();
        let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
        assert_eq!(marker.node_id, marker_id);
        assert_eq!(marker.children[0].node_id, image_id);
        assert!(marker.children[0].svg_document.is_some());
        assert_eq!(frame.doc.find_webcore(text_id).unwrap().layout.border_rect, before);
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 500.0, 400.0);
        assert!(!list.commands.iter().any(|command| matches!(command,
            crate::renderer::display_list::PaintCmd::ListMarker { .. })), "retained marker must replace legacy paint loader");
    }
}

#[test]
fn preserved_whitespace_after_atomic_inline_contributes_to_intrinsic_width() {
    let mut engine = crate::layout::LayoutEngine::new();
    for direction in ["ltr", "rtl"] {
        // `pre-wrap` trailing spaces hang, which keeps them out of
        // min-content only: they count for max-content (WPT css-text
        // `pre-wrap-017`; Chrome 157 measures `<img>  ` at 32px + 2 spaces).
        for (white_space, preserves) in [("normal", false), ("nowrap", false), ("pre", true), ("pre-wrap", true), ("break-spaces", true)] {
            let mut doc = crate::parse_html(&format!("<style>#host{{font:16px/24px Arial;direction:{direction};white-space:{white_space}}}img{{width:32px;height:16px}}</style><div id=host><img>  </div>"));
            engine.layout(&mut doc, 500.0);
            let host = doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap();
            let sizes = engine.intrinsic_sizes(host, 16.0, 16.0);
            let space = engine.measure_text_for_style(" ", 16.0, &host.style);
            let expected = 32.0 + if preserves { 2.0 * space } else { 0.0 };
            assert!((sizes.max_content - expected).abs() < 0.01,
                "{direction} {white_space}: {} != {expected}", sizes.max_content);
            if white_space == "pre" {
                assert!((sizes.min_content - expected).abs() < 0.01);
            }
        }
        for content in ["<img>  <img>", "  <img>"] {
            let mut doc = crate::parse_html(&format!("<style>#host{{font:16px/24px Arial;direction:{direction};white-space:pre-wrap}}img{{width:32px;height:16px}}</style><div id=host>{content}</div>"));
            engine.layout(&mut doc, 500.0);
            let host = doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap();
            let sizes = engine.intrinsic_sizes(host, 16.0, 16.0);
            let space = engine.measure_text_for_style(" ", 16.0, &host.style);
            let expected = (if content.starts_with("<img>") { 64.0 } else { 32.0 }) + 2.0 * space;
            assert!((sizes.max_content - expected).abs() < 0.01,
                "{direction} pre-wrap {content}: {} != {expected}", sizes.max_content);
        }
    }
}

#[test]
fn outside_list_image_failure_restores_type_without_cascade_or_slot_replacement() {
    use crate::types::{PendingImageResult, PendingImageTarget};
    let source = "https://example.test/outside-marker.png";
    let mut doc = crate::parse_html(&format!("<style>li{{list-style:decimal outside url('{source}')}}</style><ol><li id=item>Item</li></ol>"));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    let item_id = doc.get_element_by_id("item").unwrap();
    let marker = &doc.find_webcore(item_id).unwrap().children[0];
    let marker_id = marker.node_id;
    let image_id = marker.children[0].node_id;
    assert_eq!(marker.children.len(), 1); assert_eq!(marker.style.spacing.margin_right, crate::types::CssLength::Px(7.0));
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    tx.send(PendingImageResult::Failed {node_id:image_id,path:vec![],target:PendingImageTarget::Element,
        url:source.into(),error:"invalid outside marker".into()}).unwrap();
    assert!(doc.poll_pending_images_detailed().needs_relayout);
    assert!(!doc.style_dirty);
    engine.layout_no_cascade(&mut doc, 500.0);
    let item = doc.find_webcore(item_id).unwrap();
    let marker = &item.children[0];
    assert_eq!(marker.node_id, marker_id);
    assert_eq!(marker.children[0].node_id, image_id);
    assert!(marker.children[0].image_load_failed);
    assert_eq!(marker.children[0].style.box_.display, Display::None);
    assert_eq!(marker.children[1].text, "1. ");
    assert!((marker.layout.margin_rect.right() - item.layout.border_rect.x).abs() < 0.01);
    assert!(!super::sync_inside_text_marker(doc.find_webcore_mut(item_id).unwrap()));
    doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn inside_list_style_image_streams_into_retained_inline_image_and_gap() {
    let source = svg_url(32, 16, "red");
    let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}ol{{list-style:decimal inside url("{source}")}}</style><ol><li id=item><span id=text>Item</span></li></ol>"#).as_bytes());
    frame.update_frame();
    let item_id = frame.doc.get_element_by_id("item").unwrap();
    assert_eq!(frame.doc.find_webcore(item_id).unwrap().style.text.list_style_image, source);
    assert_ne!(super::super::property_defs::inherited_property_mask(
        super::super::properties::PropertyId::ListStyleImage), 0);
    let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
    assert_eq!(marker.tag, "::marker");
    assert_eq!(marker.children.len(), 1); assert_eq!(marker.style.spacing.margin_right, crate::types::CssLength::Px(7.0));
    let marker_id = marker.node_id;
    let image_id = marker.children[0].node_id;
    wait_image(&mut frame, image_id, &source, (32, 16));
    let image = frame.doc.find_webcore(image_id).unwrap();
    assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (32.0, 16.0));
    let text = frame.doc.find_webcore(frame.doc.get_element_by_id("text").unwrap()).unwrap();
    assert!(text.layout.border_rect.x > image.layout.border_rect.right(), "image and 7px gap must reserve advance");
    frame.feed_html_chunk(b"<style>li::marker{color:blue}</style>");
    frame.update_frame();
    let marker = &frame.doc.find_webcore(item_id).unwrap().children[0];
    assert_eq!(marker.node_id, marker_id);
    assert_eq!(marker.children[0].node_id, image_id);
    assert!(marker.children[0].svg_document.is_some());
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 500.0, 400.0);
    assert!(!list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::ListMarker { .. })), "no second legacy marker paint");
}

#[test]
fn inside_list_style_image_terminal_failure_falls_back_without_discarding_resource_slot() {
    use crate::types::{PendingImageResult, PendingImageTarget};
    let source = "https://example.test/marker.png";
    let mut doc = crate::parse_html(&format!("<style>li{{list-style:decimal inside url('{source}')}}</style><ol><li id=item>Item</li></ol>"));
    doc.base_url = "https://example.test/".into();
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    let item_id = doc.get_element_by_id("item").unwrap();
    let marker = &doc.find_webcore(item_id).unwrap().children[0];
    let marker_id = marker.node_id;
    let image_id = marker.children[0].node_id;
    assert_eq!(marker.children.len(), 1); assert_eq!(marker.style.spacing.margin_right, crate::types::CssLength::Px(7.0), "pending is not failure");
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    tx.send(PendingImageResult::Failed {node_id:image_id,path:vec![],target:PendingImageTarget::Element,
        url:source.into(),error:"invalid marker".into()}).unwrap();
    assert!(doc.poll_pending_images_detailed().needs_relayout);
    assert!(!doc.style_dirty, "resource failure must not force a full cascade");
    engine.layout_no_cascade(&mut doc, 500.0);
    let marker = &doc.find_webcore(item_id).unwrap().children[0];
    assert_eq!(marker.node_id, marker_id);
    assert_eq!(marker.children[0].node_id, image_id);
    assert!(marker.children[0].image_load_failed);
    assert_eq!(marker.children[0].style.box_.display, Display::None);
    assert_eq!(marker.children[1].text, "1. ");
    assert!(!super::sync_inside_text_marker(doc.find_webcore_mut(item_id).unwrap()));
    doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn image_counter_symbols_stream_load_retain_and_replace_generated_image_slots() {
    let source = svg_url(32, 16, "red");
    let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}@counter-style badge{{system:cyclic;symbols:url("{source}") 'B';suffix:' '}}li{{list-style:badge inside}}#generated{{counter-reset:n 1}}#generated::before{{content:'[' counter(n,badge) '] '}}</style><ul><li id=item><span id=text>Item</span></li></ul><p id=generated>Generated</p>"#).as_bytes());
    frame.update_frame();
    let item_id = frame.doc.get_element_by_id("item").unwrap();
    let item = frame.doc.find_webcore(item_id).unwrap();
    let marker = item.children.iter().find(|node| node.tag == "::marker").unwrap();
    let marker_id = marker.node_id;
    let image_id = marker.children.iter().find(|node| node.tag == "img").unwrap().node_id;
    assert!(frame.doc.pending_images.is_some() || frame.doc.find_webcore(image_id).unwrap().svg_document.is_some());
    wait_image(&mut frame, image_id, &source, (32, 16));
    let image = frame.doc.find_webcore(image_id).unwrap();
    assert!(image.counter_symbol_image);
    assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (32.0, 16.0));
    let image_right = image.layout.border_rect.right();
    let text = frame.doc.find_webcore(frame.doc.get_element_by_id("text").unwrap()).unwrap();
    assert!(text.layout.border_rect.x >= image_right);
    let generated_id = frame.doc.get_element_by_id("generated").unwrap();
    let generated = frame.doc.find_webcore(generated_id).unwrap();
    let pseudo = generated.children.iter().find(|node| node.tag == "::before").unwrap();
    assert_eq!(pseudo.children.iter().map(|node| node.tag.as_str()).collect::<Vec<_>>(), ["#text", "img", "#text"]);
    let generated_image_id = pseudo.children[1].node_id;
    wait_image(&mut frame, generated_image_id, &source, (32, 16));
    frame.feed_html_chunk(b"<style>li::marker{color:blue}</style>");
    frame.update_frame();
    let marker = frame.doc.find_webcore(item_id).unwrap().children.iter().find(|node| node.tag == "::marker").unwrap();
    assert_eq!(marker.node_id, marker_id);
    assert_eq!(marker.children[0].node_id, image_id);
    assert!(marker.children[0].svg_document.is_some());
    let replacement = svg_url(64, 8, "blue");
    frame.feed_html_chunk(format!(r#"<style>@counter-style badge{{system:cyclic;symbols:url("{replacement}") 'B';suffix:' '}}</style>"#).as_bytes());
    frame.update_frame();
    let marker = frame.doc.find_webcore(item_id).unwrap().children.iter().find(|node| node.tag == "::marker").unwrap();
    assert_eq!(marker.node_id, marker_id);
    let replacement_id = marker.children[0].node_id;
    assert_ne!(replacement_id, image_id);
    wait_image(&mut frame, replacement_id, &replacement, (64, 8));
    frame.feed_html_chunk(b"<style>#generated{counter-reset:n 2}</style>");
    frame.update_frame();
    let generated = frame.doc.find_webcore(generated_id).unwrap();
    assert!(generated.children.iter().all(|node| node.tag != "::before"));
    assert_eq!(generated.style.before_content, "[B] ");
}

#[test]
fn image_counter_symbols_default_size_and_failed_metadata_are_transparent() {
    use crate::types::{Document, PendingImageResult, PendingImageTarget};
    let mut parent_style = ComputedStyle::default();
    crate::css::apply_property(&mut parent_style, "font-size", "32px");
    let mut image = generated_content_image("https://example.test/counter.png", &parent_style, None);
    image.attributes.insert("style", "font-size:32px");
    image.counter_symbol_image = true;
    let id = image.node_id;
    let mut doc = Document::new();
    doc.base_url = "https://example.test/".into();
    doc.root.children.push(image);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    assert_eq!(engine.intrinsic_dimensions(&doc.root.children[0]), Some((32.0, 32.0)));
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    tx.send(PendingImageResult::Dimensions { node_id:id, path:vec![0], target:PendingImageTarget::Element,
        url:"https://example.test/counter.png".into(), width:40, height:20 }).unwrap();
    assert!(doc.poll_pending_images_detailed().needs_relayout);
    engine.layout(&mut doc, 400.0);
    assert_eq!(engine.intrinsic_dimensions(&doc.root.children[0]), Some((40.0, 20.0)));
    tx.send(PendingImageResult::Failed { node_id:id, path:vec![0], target:PendingImageTarget::Element,
        url:"https://example.test/counter.png".into(), error:"invalid image".into() }).unwrap();
    assert!(doc.poll_pending_images_detailed().needs_relayout);
    engine.layout(&mut doc, 400.0);
    assert_eq!(engine.intrinsic_dimensions(&doc.root.children[0]), Some((32.0, 32.0)));
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 240.0);
    assert!(!list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::Image { .. }
            | crate::renderer::display_list::PaintCmd::ListMarker { .. }
            | crate::renderer::display_list::PaintCmd::Border { .. }
            | crate::renderer::display_list::PaintCmd::PushClipPath { .. })));
    doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn image_counter_symbols_svg_default_object_size_uses_natural_axes_and_ratio() {
    let mut parent = ComputedStyle::default();
    crate::css::apply_property(&mut parent, "font-size", "32px");
    let engine = crate::layout::LayoutEngine::new();
    for (attributes, expected) in [
        ("", (32.0, 32.0)),
        ("viewBox='0 0 80 40'", (32.0, 16.0)),
        ("viewBox='0 0 40 80'", (16.0, 32.0)),
        ("width='20' viewBox='0 0 80 40'", (20.0, 10.0)),
        ("height='12' viewBox='0 0 80 40'", (24.0, 12.0)),
        ("width='20'", (20.0, 32.0)),
        ("width='20' height='12'", (20.0, 12.0)),
    ] {
        let mut image = generated_content_image("size.svg", &parent, None);
        image.counter_symbol_image = true;
        image.svg_document = Some(Box::new(crate::svg::parse_svg_document(&format!("<svg xmlns='http://www.w3.org/2000/svg' {attributes}/>" )).unwrap()));
        image.image_width = 80;
        image.image_height = 40;
        assert_eq!(engine.intrinsic_dimensions(&image), Some(expected), "{attributes}");
    }
}

#[test]
fn image_counter_symbols_async_failure_keeps_default_advance_without_type_fallback() {
    let mut frame = crate::frame::EngineFrame::empty(500.0, 240.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>body{margin:0;font:32px/40px Arial}li{list-style:symbols(cyclic url('data:image/png;base64,broken')) inside}</style><ul><li id=item><span id=text>Text</span></li></ul>"#);
    frame.update_frame();
    let item_id = frame.doc.get_element_by_id("item").unwrap();
    let image_id = frame.doc.find_webcore(item_id).unwrap().children.iter()
        .find(|node| node.tag == "::marker").unwrap().children[0].node_id;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        frame.update_frame();
        let image = frame.doc.find_webcore(image_id).unwrap();
        if image.image_load_failed && !frame.doc.has_dirty_layout() {
            assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (32.0, 32.0));
            let text = frame.doc.find_webcore(frame.doc.get_element_by_id("text").unwrap()).unwrap();
            assert!(text.layout.border_rect.x >= image.layout.border_rect.right());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "failed counter image never settled");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 500.0, 240.0);
    assert!(!list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::Image { .. }
            | crate::renderer::display_list::PaintCmd::ListMarker { .. }
            | crate::renderer::display_list::PaintCmd::Border { .. }
            | crate::renderer::display_list::PaintCmd::PushClipPath { .. })));
}

/// Marker images through the document load path (`Renderer::load_html` plus
/// `poll_pending_images`, the WPT probe's pipeline, not `EngineFrame`): the
/// generated `img` has only a `src`, so without a resolved source the
/// collector requested it as a fallback only, which counter symbols reject,
/// and no `list-style-image` marker ever painted there. An `image-set()`
/// marker also takes its option's resolution (WPT css-images
/// `image-set-resolution-003`: a 0.5x 4×2 image lays out at 8×4).
#[test]
fn list_style_image_markers_load_and_scale_through_the_document_image_path() {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 128, 0, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let data = format!("data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()));
    for (image, expected) in [
        (format!("url('{data}')"), (4.0, 2.0)),
        (format!("image-set(url('{data}') 0.5x)"), (8.0, 4.0)),
        (format!("image-set(url('{data}') 2x)"), (2.0, 1.0)),
    ] {
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0}}ul,li{{margin:0;padding:0}}li{{list-style-position:inside;list-style-image:{image}}}</style><ul><li id=item></li></ul>"),
            100.0, 50.0);
        {
            // The marker exists after the load's own layout, so the load's
            // image scheduling saw it.
            let item = doc.find_webcore(doc.get_element_by_id("item").unwrap()).unwrap();
            let marker = item.children.iter().find(|node| node.tag == "::marker").expect("marker after load");
            let picture = &marker.children[0];
            eprintln!("after load: src={:?} resolved_src={:?} counter_symbol={} generated={} failed={} pending={} in_flight={}",
                picture.attributes.get("src").map(|s| s.len()), picture.resolved_src.len(), picture.counter_symbol_image,
                picture.generated_content_image, picture.image_load_failed, doc.pending_images.is_some(),
                doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let changed = doc.poll_pending_images();
            if changed { renderer.layout_engine().layout(&mut doc, 100.0); }
            if !changed && idle { break; }
            assert!(std::time::Instant::now() < deadline, "marker image never settled: {image}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let item = doc.find_webcore(doc.get_element_by_id("item").unwrap()).unwrap();
        let marker = item.children.iter().find(|node| node.tag == "::marker").expect("marker child");
        let picture = &marker.children[0];
        assert!(picture.image_data.is_some(), "marker image must decode: {image}");
        assert_eq!((picture.layout.border_rect.w, picture.layout.border_rect.h), expected, "{image}");
        let mut pixmap = tiny_skia::Pixmap::new(100, 50).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let green = pixmap.data().chunks_exact(4)
            .filter(|px| px[0] < 40 && px[1] > 100 && px[2] < 40).count();
        assert_eq!(green, (expected.0 * expected.1) as usize, "painted marker pixels: {image}");
    }
}

/// css-images-4 §5.1 for generated content: a `::before` image from
/// `image-set()` lays out at its bitmap size divided by the chosen option's
/// resolution, like an element replaced by `content` (WPT
/// `image-set-resolution-001` pattern; a plain `url()` stays 1x).
#[test]
fn image_set_before_content_images_scale_by_their_option_resolution() {
    for (image, expected) in [
        ("url(https://x.test/a.png)", (80.0, 36.0)),
        ("image-set(url(https://x.test/a.png) 0.5x)", (160.0, 72.0)),
        ("image-set(url(https://x.test/a.png) 2x)", (40.0, 18.0)),
        ("image-set(url(https://x.test/a.png) 1x, url(https://x.test/b.png) 2x)", (80.0, 36.0)),
    ] {
        let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0}}\
            #p::before{{content:{image}}}</style><div id=p></div>"));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 500.0);
        let id = doc.get_element_by_id("p").unwrap();
        let owner = doc.find_webcore_mut(id).unwrap();
        let before = owner.children.iter_mut().find(|child| child.tag == "::before").expect("::before box");
        let picture = before.children.iter_mut().find(|child| child.tag == "img").expect("generated image");
        assert!(picture.generated_content_image, "{image}");
        crate::html::set_decoded_image_on_node(picture,
            crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 80 * 36 * 4]), 80, 36));
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        engine.layout(&mut doc, 500.0);
        let owner = doc.find_webcore(id).unwrap();
        let before = owner.children.iter().find(|child| child.tag == "::before").unwrap();
        let picture = before.children.iter().find(|child| child.tag == "img").unwrap();
        assert_eq!((picture.layout.content_rect.w, picture.layout.content_rect.h), expected, "{image}");
    }
}

/// css-scoping-1 §3.5 and css-counter-styles-3 §3: a `@counter-style` name
/// resolves in the tree scope of the declaration naming it, then outward, so
/// a shadow tree's `foo` overrides the document's for its own lists, a
/// document rule's `fallback: foo` means the document's `foo` even from a
/// shadow list, and a `::part()` rule from the document resolves there (WPT
/// `override-in-shadow-dom`, `fallbacks-in-shadow-dom`, `shadow-dom-part`).
#[test]
fn counter_style_names_resolve_in_the_declaring_tree_scope() {
    let mut renderer = crate::renderer::Renderer::new();
    let doc = renderer.load_html(
        "<style>\
         @counter-style foo { system: fixed; symbols: A B C; }\
         @counter-style bar { system: fixed 4; symbols: D E F; fallback: foo; }\
         #host::part(list) { list-style-type: foo; }\
         </style>\
         <ol id=light style='list-style-type: foo'><li></li></ol>\
         <div id=host><template shadowrootmode=open>\
         <style>\
         @counter-style foo { system: fixed; symbols: X Y Z; }\
         @counter-style baz { system: fixed 4; symbols: G H I; fallback: foo; }\
         </style>\
         <ol id=own style='list-style-type: foo'><li></li></ol>\
         <ol id=outer-fallback style='list-style-type: bar'><li></li></ol>\
         <ol id=inner-fallback style='list-style-type: baz'><li></li></ol>\
         <ol id=part part=list><li></li></ol>\
         </template></div>",
        800.0,
    );
    fn marker<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a str> {
        if node.attributes.get("id").is_some_and(|value| value == id) {
            return node.children.iter().find(|child| child.tag == "li").map(|li| li.style.marker_content.as_str());
        }
        node.children.iter().chain(node.shadow_root.iter().flat_map(|shadow| shadow.children.iter()))
            .find_map(|child| marker(child, id))
    }
    assert_eq!(marker(&doc.root, "light"), Some("A. "), "the document's own foo");
    assert_eq!(marker(&doc.root, "own"), Some("X. "), "the shadow tree's foo overrides for its own list");
    assert_eq!(marker(&doc.root, "outer-fallback"), Some("A. "), "a document rule's fallback resolves in the document");
    assert_eq!(marker(&doc.root, "inner-fallback"), Some("X. "), "a shadow rule's fallback resolves in the shadow tree");
    assert_eq!(marker(&doc.root, "part"), Some("A. "), "a ::part() rule's name resolves in the rule's tree");
}
