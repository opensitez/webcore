use super::*;
use std::sync::Arc;

fn element(tag: &str, attrs: &[(&str, &str)]) -> WebCore {
    let mut node = WebCore::new(tag);
    for &(name, value) in attrs {
        node.attributes.insert(name.to_string(), value.to_string());
    }
    node
}

#[test]
fn empty_image_selection_is_terminal_idempotent_and_allocation_free() {
    for attrs in [vec![],vec![("src","")],vec![("src",""),("srcset","")],
        vec![("srcset","invalid.png 0x")]] {
        let mut image = element("img",&attrs);
        assert!(resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/page",800.0,600.0,1.0));
        assert!(image.image_load_failed);
        assert!(image.resolved_src.is_empty());
        assert!(!image.native_image_needs_request());
        assert!(image.native_image_complete());
        assert_eq!(image.native_image_current_state(),crate::types::ImageRequestAvailability::Broken);
        assert!(image.native_image_requests.is_none());
        image.layout.layout_dirty = false;
        image.layout.intrinsic_dirty = false;
        image.layout.paint_dirty = false;
        let style = image.style.clone();
        assert!(!resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/page",800.0,600.0,1.0));
        assert!(!image.layout.layout_dirty && !image.layout.intrinsic_dirty && !image.layout.paint_dirty);
        assert!(Arc::ptr_eq(&style,&image.style));
    }
}

#[test]
fn empty_image_selection_discards_current_request_and_recovers_for_a_new_source() {
    let mut image = element("img",&[("src","old.png")]);
    resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/",800.0,600.0,1.0);
    let pixels = Arc::new(vec![255;16]);
    crate::images::set_decoded_image_on_node(&mut image,
        DecodedImage::Raster(pixels.clone(),2,2));
    assert!(image.begin_native_image_request("https://example.test/pending.png"));
    image.attributes.insert("src","");
    assert!(resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/",800.0,600.0,1.0));
    assert!(image.image_load_failed && image.image_data.is_none());
    assert_eq!((image.image_width,image.image_height),(0,0));
    assert_eq!(Arc::strong_count(&pixels),1);
    assert!(image.native_image_requests.is_none());
    image.attributes.insert("src","new.png");
    assert!(resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/",800.0,600.0,1.0));
    assert!(!image.image_load_failed && image.native_image_needs_request());
    assert_eq!(image.resolved_src,"https://example.test/new.png");
}

#[test]
fn empty_image_fallback_does_not_override_srcset_or_picture_selection() {
    let mut image = element("img",&[("src",""),("srcset","selected.png 1x")]);
    assert!(resolve_img_source_for_device_pixel_ratio(&mut image,"https://example.test/",800.0,600.0,1.0));
    assert_eq!(image.resolved_src,"https://example.test/selected.png");
    assert!(!image.image_load_failed);
    let mut picture = element("picture",&[]);
    picture.children = vec![element("source",&[("srcset","picture.png 1x")]),
        element("img",&[("src","")])];
    reselect_image_sources_for_device_pixel_ratio(&mut picture,"https://example.test/",800.0,600.0,1.0);
    assert_eq!(picture.children[1].resolved_src,"https://example.test/picture.png");
    assert!(!picture.children[1].image_load_failed);
}

#[test]
fn empty_image_selection_rejects_late_dimensions_and_pixels_for_aborted_request() {
    let mut doc = crate::parse_html("<!doctype html><img id=image src=old.png alt=Alternative>");
    let id = doc.get_element_by_id("image").unwrap();
    let image = doc.find_webcore_mut(id).unwrap();
    resolve_img_source_for_device_pixel_ratio(image,"https://example.test/",800.0,600.0,1.0);
    image.attributes.insert("src","");
    resolve_img_source_for_device_pixel_ratio(image,"https://example.test/",800.0,600.0,1.0);
    let (tx,rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    tx.send(PendingImageResult::Dimensions {
        node_id:id,path:Vec::new(),target:PendingImageTarget::Element,
        url:"https://example.test/old.png".into(),width:2,height:2,
    }).unwrap();
    tx.send(PendingImageResult::Loaded {
        node_id:id,path:Vec::new(),target:PendingImageTarget::Element,
        url:"https://example.test/old.png".into(),
        decoded:DecodedImage::Raster(Arc::new(vec![255;16]),2,2),
    }).unwrap();
    drop(tx);
    assert!(!doc.poll_pending_images_detailed().loaded_any);
    let image = doc.find_webcore(id).unwrap();
    assert!(image.image_load_failed && image.image_data.is_none());
    assert_eq!((image.image_width,image.image_height),(0,0));
    assert!(image.resolved_src.is_empty() && image.native_image_complete());
}

#[test]
fn eof_post_processing_nonrendering_script_tail_keeps_committed_tree() {
    let mut frame = crate::frame::EngineFrame::empty(320.0, 240.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(b"<!doctype html><body><p>Visible</p><script>");
    frame.update_frame();
    assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
    let generation = frame.doc.layout_generation;
    let style = frame.doc.root.style.clone();
    frame.feed_html_chunk(b"const ignored = '<div>not visible</div>'; </script></body></html>");
    assert!(!finalize_streamed_tree(&mut frame.doc.root, "https://example.test/"));
    assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
    assert_eq!(frame.doc.layout_generation, generation);
    assert!(Arc::ptr_eq(&style, &frame.doc.root.style));
}

#[test]
fn eof_post_processing_list_numbering_reports_changes_without_unchanged_cow() {
    let mut list = element("ol", &[]);
    list.children = vec![element("li", &[]), element("div", &[]), element("li", &[])];
    let retained = list.children[0].style.clone();
    assert!(number_lists_with_changes(&mut list));
    assert_eq!(list.children[0].style.list_index, 1);
    assert_eq!(list.children[2].style.list_index, 2);
    assert_eq!(retained.list_index, 0);
    let styles: Vec<_> = list.children.iter().map(|node| node.style.clone()).collect();
    assert!(!number_lists_with_changes(&mut list));
    assert!(styles.iter().zip(&list.children).all(|(style, node)| Arc::ptr_eq(style, &node.style)));
    list.children.insert(0, element("li", &[]));
    assert!(number_lists_with_changes(&mut list));
    assert_eq!(list.children[1].style.list_index, 2);
    assert_eq!(list.children[3].style.list_index, 3);
}

#[test]
fn eof_post_processing_controls_are_idempotent_but_report_real_changes() {
    let mut root = element("div", &[]);
    let mut select = element("select", &[]);
    select.children = vec![element("option", &[]), element("option", &[])];
    root.children = vec![select, element("input", &[("type", "submit"), ("value", "Send")]),
        element("input", &[("type", "range"), ("min", "0"), ("max", "100"), ("step", "20"), ("value", "50")])];
    assert!(finalize_streamed_tree(&mut root, ""));
    assert!(root.children[0].children[0].selectedness);
    assert!(!root.children[0].children[1].selectedness);
    assert_eq!(root.children[0].children[0].style.box_.display, Display::None);
    assert_eq!(root.children[0].style.box_.overflow_x, Overflow::Hidden);
    assert_eq!(root.children[1].children[0].text, "Send");
    assert_eq!(crate::types::input_value(&root.children[2]), "60");
    let select_style = root.children[0].style.clone();
    let option_style = root.children[0].children[0].style.clone();
    let label_id = root.children[1].children[0].node_id;
    let label_style = root.children[1].children[0].style.clone();
    assert!(!finalize_streamed_tree(&mut root, ""));
    assert!(Arc::ptr_eq(&select_style, &root.children[0].style));
    assert!(Arc::ptr_eq(&option_style, &root.children[0].children[0].style));
    assert_eq!(label_id, root.children[1].children[0].node_id);
    assert!(Arc::ptr_eq(&label_style, &root.children[1].children[0].style));
    root.children[1].attributes.insert("value".to_string(), "Changed".to_string());
    assert!(finalize_streamed_tree(&mut root, ""));
    assert_eq!(root.children[1].children[0].text, "Changed");
    assert!(!finalize_streamed_tree(&mut root, ""));
}

#[test]
fn eof_post_processing_table_shadow_and_image_changes_are_not_lost() {
    let mut table = element("table", &[]);
    table.children.push(element("form", &[]));
    assert!(finalize_streamed_tree(&mut table, ""));
    assert_eq!(table.children[0].style.box_.display, Display::Contents);
    assert!(!finalize_streamed_tree(&mut table, ""));

    let mut host = element("div", &[]);
    let mut template = element("template", &[("shadowrootmode", "open")]);
    let mut style = element("style", &[]);
    style.text = "span{color:red}".to_string();
    template.children = vec![style, element("span", &[])];
    host.children.push(template);
    assert!(finalize_streamed_tree(&mut host, ""));
    assert!(host.children.is_empty());
    let shadow = host.shadow_root.as_ref().unwrap();
    // The `<style>` feeds the scoped sheet and stays a child (it is a
    // sibling for `:nth-child()`), before the span.
    assert_eq!(shadow.children.iter().map(|child| child.tag.as_str()).collect::<Vec<_>>(), ["style", "span"]);
    assert_eq!(shadow.document_stylesheets.len(), 1);
    let shadow_id = shadow.node_id;
    assert!(!finalize_streamed_tree(&mut host, ""));
    assert_eq!(host.shadow_root.as_ref().unwrap().node_id, shadow_id);

    let mut image = element("input", &[("type", "image"), ("src", "icon.png")]);
    assert!(finalize_streamed_tree(&mut image, "https://example.test/"));
    assert_eq!(image.resolved_src, "https://example.test/icon.png");
    assert!(!finalize_streamed_tree(&mut image, "https://example.test/"));
    assert!(finalize_streamed_tree(&mut image, "https://other.test/"));
    assert_eq!(image.resolved_src, "https://other.test/icon.png");
}
