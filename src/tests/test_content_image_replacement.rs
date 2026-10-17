use std::sync::Arc;
use crate::{Document, parse_html};
use crate::layout::LayoutEngine;
use crate::renderer::display_list::{DisplayList, PaintCmd};
use crate::renderer::display_list_builder::build_display_list;
use crate::types::{ContentImageStatus, Rect};

fn prepare(html: &str, decoded: bool) -> (Document, LayoutEngine) {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 500.0;
    engine.layout(&mut doc, 500.0);
    crate::types::reconcile_content_images(&mut doc.root, &doc.base_url);
    if decoded {
        let id = doc.get_element_by_id("owner").unwrap();
        doc.find_webcore_mut(id).unwrap().content_image.as_mut().unwrap()
            .set_decoded(crate::html::DecodedImage::Raster(Arc::new(vec![255; 80 * 36 * 4]), 80, 36));
    }
    engine.layout(&mut doc, 500.0);
    (doc, engine)
}

fn has_text(list: &DisplayList, needle: &str) -> bool {
    list.commands.iter().any(|command| matches!(command, PaintCmd::Text { text, .. } if text.contains(needle)))
}

#[test]
fn content_replacement_suppresses_boxes_paint_and_links_without_changing_dom() {
    for display in ["inline", "block", "flex", "grid", "table-cell", "table"] {
        for decoded in [false, true] {
            let html = format!("<!doctype html><style>body{{margin:0}}#owner{{content:url(https://replacement.test/image.png);display:{display};position:relative;width:80px;height:36px}}#owner:before{{content:'BEFORE'}}#owner:after{{content:'AFTER'}}#hidden{{position:absolute;left:0;top:0;width:200px;height:100px}}#fixed{{position:fixed;left:0;top:0;width:100px;height:50px}}</style><div id=owner>Authored<a id=hidden href='/hidden'>Hidden link</a><a id=fixed href='/fixed'>Fixed link</a></div>");
            let (doc, _) = prepare(&html, decoded);
            let owner = crate::dom::query_selector(&doc.root, "#owner").unwrap();
            assert_eq!(owner.tag, "div");
            assert_eq!((owner.layout.content_rect.w, owner.layout.content_rect.h), (80.0, 36.0), "{display}/{decoded}");
            assert!(doc.text_content(owner.node_id).contains("Authored"));
            assert!(doc.get_element_by_id("hidden").is_some());
            for id in ["hidden", "fixed"] {
                let hidden = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                assert_eq!(hidden.layout.border_rect, Rect::default(), "{display}/{decoded}/{id}");
            }
            let list = build_display_list(&doc.root, 500.0, 500.0);
            for text in ["Authored", "Hidden", "Fixed", "BEFORE", "AFTER"] {
                assert!(!has_text(&list, text), "{display}/{decoded}: {text} leaked into paint");
            }
            assert_eq!(list.commands.iter().filter(|command| matches!(command, PaintCmd::Image { .. })).count(), usize::from(decoded));
            assert!(crate::layout::hit_test::hit_test_link(&doc.root, (10.0, 10.0), 0).is_none(), "hidden descendant link hit");
        }
    }
}

#[test]
fn content_replacement_removal_restores_current_authored_content_and_link() {
    let (mut doc, mut engine) = prepare("<!doctype html><style>body{margin:0}#owner{content:url(https://replacement.test/image.png);width:80px;height:36px}</style><div id=owner><a id=link href='/current'>Original</a></div>", true);
    let owner = doc.get_element_by_id("owner").unwrap();
    let link = doc.get_element_by_id("link").unwrap();
    doc.set_text_content(link, "Current authored text");
    doc.set_attribute(owner, "style", "content:none;width:200px;height:auto");
    engine.layout(&mut doc, 500.0);
    crate::types::reconcile_content_images(&mut doc.root, &doc.base_url);
    engine.layout(&mut doc, 500.0);
    assert!(doc.find_webcore(owner).unwrap().content_image.is_none());
    let list = build_display_list(&doc.root, 500.0, 500.0);
    assert!(has_text(&list, "Current authored text"));
    assert!(!has_text(&list, "Original"));
    let rect = doc.find_webcore(link).unwrap().layout.border_rect;
    assert_eq!(crate::layout::hit_test::hit_test_link(&doc.root, (rect.x + 1.0, rect.y + 1.0), 0).as_deref(), Some("/current"));
}

#[test]
fn content_replacement_failure_and_display_contents_do_not_reveal_descendants() {
    let (mut doc, mut engine) = prepare("<!doctype html><style>body{margin:0}#owner{content:url(https://replacement.test/image.png)}</style><span id=owner>Authored</span>", false);
    let id = doc.get_element_by_id("owner").unwrap();
    let node = doc.find_webcore_mut(id).unwrap();
    node.content_image.as_mut().unwrap().fail();
    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
    engine.layout(&mut doc, 500.0);
    let node = doc.find_webcore(id).unwrap();
    assert_eq!(node.content_image.as_ref().unwrap().status, ContentImageStatus::Failed);
    assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), (0.0, 0.0));
    assert!(!has_text(&build_display_list(&doc.root, 500.0, 500.0), "Authored"));
    doc.set_attribute(id, "style", "display:contents");
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property(id, "display"), "none");
    assert_eq!(doc.find_webcore(id).unwrap().layout.border_rect, Rect::default());
    assert!(doc.text_content(id).contains("Authored"));
    assert!(!has_text(&build_display_list(&doc.root, 500.0, 500.0), "Authored"));
}

#[test]
fn content_replacement_suppressed_descendants_do_not_change_counters_or_quote_depth() {
    let (doc, _) = prepare("<!doctype html><style>body{margin:0;counter-reset:n;quotes:'[' ']'}#owner{content:url(https://replacement.test/image.png);width:80px;height:36px}#hidden{counter-increment:n 9}#owner:before,#hidden:before{content:open-quote}#next{counter-increment:n}#next:before{content:close-quote counter(n) ' '}</style><div id=owner><div id=hidden>Hidden</div></div><div id=next>Next</div>", true);
    let list = build_display_list(&doc.root, 500.0, 500.0);
    assert!(has_text(&list, "Next"));
    assert!(!has_text(&list, "]"));
    assert!(!has_text(&list, "10"));
    assert!(list.commands.iter().any(|command| matches!(command,
        PaintCmd::Text { text, .. } if text == "1 " || text == "1 Next")));
}

#[test]
fn content_replacement_after_normal_layout_clears_rects_and_excludes_focus_targets() {
    let (mut doc, mut engine) = prepare("<!doctype html><style>body{margin:0}#owner{width:80px}</style><div id=owner><a id=hidden href='/hidden'>Several words wrap over multiple lines</a><input id=field></div><button id=visible>Visible</button>", false);
    let owner = doc.get_element_by_id("owner").unwrap();
    let hidden = doc.get_element_by_id("hidden").unwrap();
    let field = doc.get_element_by_id("field").unwrap();
    let visible = doc.get_element_by_id("visible").unwrap();
    assert!(!doc.get_client_rects(hidden).is_empty());
    doc.set_attribute(owner, "style", "content:url(https://replacement.test/image.png);width:80px;height:36px");
    engine.layout(&mut doc, 500.0);
    crate::types::reconcile_content_images(&mut doc.root, &doc.base_url);
    engine.layout(&mut doc, 500.0);
    assert!(doc.get_client_rects(hidden).is_empty());
    assert!(doc.get_client_rects(field).is_empty());
    doc.focus(field);
    assert_ne!(doc.focused_box, field);
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, visible);
    assert!(doc.text_content(owner).contains("Several words"));
}

#[test]
fn content_replacement_shadow_and_native_pixels_remain_available_for_restoration() {
    let (mut doc, mut engine) = prepare("<!doctype html><style>body{margin:0}#owner{content:url(https://replacement.test/image.png);width:80px;height:36px}</style><canvas id=owner width=7 height=9><template shadowrootmode=open><b>Shadow text</b></template>Native fallback</canvas>", true);
    let id = doc.get_element_by_id("owner").unwrap();
    let native = Arc::new(vec![128; 7 * 9 * 4]);
    let node = doc.find_webcore_mut(id).unwrap();
    node.image_data = Some(native.clone());
    node.image_width = 7; node.image_height = 9;
    node.image_data_width = 7; node.image_data_height = 9;
    let list = build_display_list(&doc.root, 500.0, 500.0);
    assert!(!has_text(&list, "Shadow text"));
    assert!(!has_text(&list, "Native fallback"));
    doc.set_attribute(id, "style", "content:normal");
    engine.layout(&mut doc, 500.0);
    crate::types::reconcile_content_images(&mut doc.root, &doc.base_url);
    engine.layout(&mut doc, 500.0);
    let node = doc.find_webcore(id).unwrap();
    assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &native));
    assert!(node.content_image.is_none());
    let list = build_display_list(&doc.root, 500.0, 500.0);
    assert!(list.commands.iter().any(|command| matches!(command,
        PaintCmd::Image { data, .. } if data.shared_parts().is_some_and(|(pixels, _, _)| Arc::ptr_eq(pixels, &native)))));
}
