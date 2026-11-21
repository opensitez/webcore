use super::*;

const SOURCE: &str = "memory:positioned-replaced-fixture";

fn path_to(node: &WebCore, id: u32) -> Option<Vec<usize>> {
    if node.node_id == id { return Some(Vec::new()); }
    for (index, child) in node.children.iter().enumerate() {
        if let Some(mut path) = path_to(child, id) {
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

fn complete(doc: &mut Document, id: u32) {
    let path = path_to(&doc.root, id).unwrap();
    let node = doc.find_webcore_mut(id).unwrap();
    node.resolved_src = SOURCE.into();
    let (tx, rx) = std::sync::mpsc::channel();
    doc.pending_images = Some(rx);
    tx.send(PendingImageResult::Loaded {
        node_id: id, path, target: PendingImageTarget::Element, url: SOURCE.into(),
        decoded: crate::html::DecodedImage::Raster(
            std::sync::Arc::new(vec![20, 120, 200, 255].repeat(800 * 450)), 800, 450),
    }).unwrap();
    drop(tx);
    let poll = doc.poll_pending_images_detailed();
    assert!(poll.loaded_any, "must exercise production completion installation");
    let node = doc.find_webcore(id).unwrap();
    assert_eq!((node.image_width, node.image_height), (800, 450));
    assert!(node.image_data.is_some());
}

fn bits(rect: Rect) -> [u32; 4] { [rect.x, rect.y, rect.w, rect.h].map(f32::to_bits) }

fn assert_hero(doc: &Document, id: u32) {
    let node = doc.find_webcore(id).unwrap();
    assert_eq!(bits(node.layout.content_rect), [860.0_f32, 701.75, 792.0, 445.5].map(f32::to_bits));
    assert_eq!(node.layout.last_containing_width.to_bits(), 792.0_f32.to_bits());
    assert_eq!(node.layout.last_containing_height.map(f32::to_bits), Some(445.5_f32.to_bits()));
    assert_eq!(node.layout.last_forced_width, None, "no remaining-half-width retry");
    assert_eq!(node.layout.last_forced_height, None);
}

#[test]
fn positioned_percent_height_image_is_full_width_before_and_after_production_completion() {
    for right in ["auto", "0"] {
        for scale in [1.0, 2.0] {
            let mut reference_pixels: Option<Vec<u8>> = None;
            for complete_before_layout in [true, false] {
                let mut renderer = Box::new(crate::Renderer::new());
                renderer.use_tiles = false;
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut renderer.font_system);
                engine.viewport_h = 1000.0;
                engine.scale = scale;
                let mut doc = crate::parse_html(&format!(r#"<!doctype html><style>
                    body{{margin:0;background:white;padding-left:464px;padding-top:479px}}
                    #host{{position:relative;width:792px;height:445.5px}}
                    img{{display:inline-block;position:absolute;width:auto;height:100%;max-width:100%;
                      left:50%;right:{right};top:50%;transform:translate(-50%,-50%)}}
                    </style><div id=host><img id=target src='{SOURCE}' width=800 height=450></div>"#));
                doc.device_pixel_ratio = scale;
                let id = doc.get_element_by_id("target").unwrap();
                if complete_before_layout { complete(&mut doc, id); }
                engine.layout(&mut doc, 1280.0);
                assert_hero(&doc, id);
                if !complete_before_layout {
                    complete(&mut doc, id);
                    engine.layout(&mut doc, 1280.0);
                    assert_hero(&doc, id);
                }
                // Re-enter the real parent/positioned path with dirty geometry,
                // then repeat clean. No direct call to a sizing formula.
                for dirty in [true, false, true] {
                    if dirty { doc.find_webcore_mut(id).unwrap().layout.layout_dirty = true; }
                    engine.layout(&mut doc, 1280.0);
                    assert_hero(&doc, id);
                }
                renderer.invalidate_display_list();
                let mut pixels = tiny_skia::Pixmap::new((1280.0 * scale) as u32,
                    (1000.0 * scale) as u32).unwrap();
                renderer.render_in_viewport(&mut doc, &mut pixels, scale, Some((1280.0, 1000.0)));
                let pixel = |x: f32, y: f32| {
                    let offset = (((y * scale) as usize) * pixels.width() as usize
                        + (x * scale) as usize) * 4;
                    &pixels.data()[offset..offset + 4]
                };
                assert_eq!(pixel(470.0, 500.0), &[20, 120, 200, 255]);
                assert_eq!(pixel(1250.0, 500.0), &[20, 120, 200, 255]);
                assert_eq!(pixel(460.0, 500.0), &[255, 255, 255, 255]);
                assert_eq!(pixel(1260.0, 500.0), &[255, 255, 255, 255]);
                if let Some(expected) = &reference_pixels { assert_eq!(pixels.data(), expected.as_slice()); }
                else { reference_pixels = Some(pixels.data().to_vec()); }
                let observed = doc.find_webcore(id).unwrap();
                let rect = observed.layout.content_rect;
                eprintln!("positioned_replaced_fixture {}", serde_json::json!({
                    "right": right, "scale": scale, "complete_before_layout": complete_before_layout,
                    "rect": [rect.x, rect.y, rect.w, rect.h],
                    "natural": [observed.image_width, observed.image_height],
                    "forced_width": observed.layout.last_forced_width,
                }));
            }
        }
    }
}

fn replaced(tag: &str) -> WebCore {
    let mut node = WebCore::new(tag);
    node.attributes.insert("width", "800");
    node.attributes.insert("height", "450");
    node.image_width = if matches!(tag, "video" | "audio") { 800 } else { 0 };
    node.image_height = if matches!(tag, "video" | "audio") { 450 } else { 0 };
    if tag == "svg" { node.svg_viewbox_w = 800.0; node.svg_viewbox_h = 450.0; }
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.box_.display = Display::InlineBlock;
    style.box_.position = Position::Absolute;
    style.box_.width = CssLength::Auto;
    style.box_.height = CssLength::Percent(100.0);
    style.box_.max_width = CssLength::Percent(100.0);
    style.box_.left = CssLength::Percent(50.0);
    style.box_.right = CssLength::Px(0.0);
    style.box_.top = CssLength::Percent(50.0);
    if tag == "input" { node.attributes.insert("type", "image"); }
    if matches!(tag, "div" | "button") {
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "content", "url(memory:css-replacement)");
        crate::types::reconcile_content_image(&mut node, "");
        assert!(node.has_css_replacement_image());
        node.content_image.as_mut().unwrap().set_decoded(crate::html::DecodedImage::Raster(
            std::sync::Arc::new(vec![20, 120, 200, 255].repeat(800 * 450)), 800, 450));
    }
    node
}

#[test]
fn positioned_replaced_families_share_width_guard_cold_and_warm() {
    for tag in ["img", "canvas", "video", "audio", "svg", "input", "div", "button"] {
        for position in [Position::Absolute, Position::Fixed] {
            let mut node = replaced(tag);
            std::sync::Arc::make_mut(&mut node.style).box_.position = position;
            let engine = LayoutEngine::new();
            let parent = Rect::new(464.0, 479.0, 792.0, 445.5);
            engine.fixed_cb.set(parent);
            engine.fixed_cb_owner.set(Some(1));
            for warm in [false, true] {
                engine.reset_layout_call_count();
                layout_positioned(&engine, &mut node, parent, 16.0, 16.0);
                assert_eq!(bits(node.layout.content_rect),
                    [860.0_f32, 701.75, 792.0, 445.5].map(f32::to_bits), "{tag} {position:?} warm={warm}");
                assert_eq!(node.layout.last_forced_width, None, "{tag}");
                assert_eq!(node.layout.last_forced_height, None, "{tag}");
                assert_eq!(engine.layout_call_count(), 1, "no shrink retry: {tag}");
            }
        }
    }
}

#[test]
fn positioned_replaced_families_keep_auto_height_ratio_with_opposing_insets() {
    for tag in ["img", "canvas", "video", "audio", "svg", "input", "div", "button"] {
        let mut node = replaced(tag);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.width = CssLength::Px(171.0);
        style.box_.height = CssLength::Auto;
        style.box_.bottom = CssLength::Percent(50.0);
        let engine = LayoutEngine::new();
        layout_positioned(&engine, &mut node, Rect::new(0.0, 0.0, 792.0, 445.5), 16.0, 16.0);
        assert_eq!(node.layout.content_rect.w.to_bits(), 171.0_f32.to_bits(), "{tag}");
        assert_eq!(node.layout.content_rect.h.to_bits(), 96.1875_f32.to_bits(), "{tag}");
        assert_eq!(node.layout.last_forced_height, None, "{tag}");
    }
}

#[test]
fn positioned_nonreplaced_div_and_button_still_stretch_opposing_insets() {
    for tag in ["div", "button"] {
        let mut node = WebCore::new(tag);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.position = Position::Absolute;
        style.box_.width = CssLength::Auto;
        style.box_.height = CssLength::Auto;
        style.box_.left = CssLength::Px(10.0);
        style.box_.right = CssLength::Px(20.0);
        style.box_.top = CssLength::Px(5.0);
        style.box_.bottom = CssLength::Px(15.0);
        let engine = LayoutEngine::new();
        layout_positioned(&engine, &mut node, Rect::new(0.0, 0.0, 792.0, 445.5), 16.0, 16.0);
        assert_eq!(bits(node.layout.content_rect), [10.0_f32, 5.0, 762.0, 425.5].map(f32::to_bits));
    }
}

#[test]
fn positioned_nonreplaced_div_and_button_still_shrink_to_remaining_width() {
    for tag in ["div", "button"] {
        let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0}}\
            #host{{position:relative;width:792px;height:445.5px}}\
            #target{{position:absolute;left:50%;top:0;width:auto;height:auto;\
            border:0;padding:0;margin:0;font:16px/20px sans-serif}}</style>\
            <div id=host><{tag} id=target>{}</{tag}></div>", "word ".repeat(100)));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 1280.0);
        let id = doc.get_element_by_id("target").unwrap();
        let node = doc.find_webcore(id).unwrap();
        assert!(!node.has_css_replacement_image());
        assert!(engine.intrinsic_dimensions(node).is_none());
        assert!(!is_native_replaced_control(node));
        assert_eq!(node.layout.content_rect.w.to_bits(), 396.0_f32.to_bits(), "{tag}");
        assert_eq!(node.layout.last_forced_width, Some(396.0), "{tag}");
    }
}

#[test]
fn positioned_semi_replaced_controls_stretch_and_iframe_keeps_fallback_size() {
    for tag in ["input", "select", "textarea", "progress", "meter", "iframe"] {
        let mut node = WebCore::new(tag);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.position = Position::Absolute;
        style.box_.left = CssLength::Px(10.0);
        style.box_.right = CssLength::Px(20.0);
        style.box_.top = CssLength::Px(5.0);
        style.box_.bottom = CssLength::Px(15.0);
        assert!(is_native_replaced_control(&node));
        let mut reference = node.clone();
        let engine = LayoutEngine::new();
        engine.layout_box(&mut reference, &Constraints::with_height(792.0, 445.5, 0.0, 0.0, 16.0, 16.0));
        let expected = [reference.layout.content_rect.w, reference.layout.content_rect.h].map(f32::to_bits);
        layout_positioned(&engine, &mut node, Rect::new(0.0, 0.0, 792.0, 445.5), 16.0, 16.0);
        if tag == "iframe" {
            // Replaced: auto sizes keep the fallback size.
            assert_eq!([node.layout.content_rect.w, node.layout.content_rect.h].map(f32::to_bits), expected, "{tag}");
            assert_eq!(node.layout.last_forced_width, None, "{tag}");
            assert_eq!(node.layout.last_forced_height, None, "{tag}");
        } else {
            // Semi-replaced controls stretch between opposing insets
            // (csswg-drafts#6789, WPT position-absolute-semi-replaced-stretch-*).
            assert_eq!([node.layout.content_rect.w, node.layout.content_rect.h].map(f32::to_bits),
                [762.0_f32, 425.5].map(f32::to_bits), "{tag}");
        }
    }
}
