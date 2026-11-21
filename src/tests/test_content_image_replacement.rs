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

#[test]
fn gradient_content_replaces_the_element_and_fills_its_content_box() {
    // WPT css-content/element-replacement-gradient.html, plus Chrome 154's
    // 60x30 replacement whose authored text no longer paints.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        #w{width:100px;height:100px;content:linear-gradient(purple, yellow)}
        #c{position:absolute;left:150px;top:0;width:60px;height:30px;font:30px sans-serif;
           content:linear-gradient(to right, rgb(0, 128, 0), rgb(0, 128, 0))}</style>
        <div id=w></div><div id=c>CCC</div>", 300.0);
    let mut pm = tiny_skia::Pixmap::new(300, 120).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let at = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    let (top, bottom) = (at(50, 1), at(50, 98));
    assert!(top.0 > 110 && top.1 < 20 && top.2 > 110, "{top:?}");
    assert!(bottom.0 > 240 && bottom.1 > 240 && bottom.2 < 20, "{bottom:?}");
    assert_eq!(at(150, 0), (0, 128, 0));
    assert_eq!(at(209, 29), (0, 128, 0));
    assert_eq!(at(212, 10), (255, 255, 255), "authored text must not paint past the box");
    let c = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
    assert_eq!((c.w, c.h), (60.0, 30.0));
    let w = doc.get_element_by_id("w").unwrap();
    assert_eq!(doc.computed_style_property(w, "content"), "linear-gradient(rgb(128, 0, 128), rgb(255, 255, 0))");
}

#[test]
fn gradient_pseudo_content_fills_the_pseudo_box() {
    // Chrome 154: a `::before`/`::after` whose content is one gradient is
    // replaced by it: 50×20 block, 40×10 inline-block, and 30×30 inside the
    // 5px padding of a yellow 40×40 box. The text after it still paints.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:16px sans-serif}
        div{position:absolute;left:10px}
        #a::before{content:linear-gradient(red,red);display:block;width:50px;height:20px}
        #c::before{content:linear-gradient(lime,lime);display:inline-block;width:40px;height:10px}
        #e::after{content:linear-gradient(blue,blue);display:block;width:30px;height:30px;padding:5px;background:yellow}
        </style><div id=a style='top:10px'>A</div><div id=c style='top:110px'>C</div>
        <div id=e style='top:210px'>E</div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 280).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let at = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!((at(10, 10), at(59, 29), at(61, 20)), ((255, 0, 0), (255, 0, 0), (255, 255, 255)));
    let c = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
    let lime = (0..200).flat_map(|x| (110..150).map(move |y| (x, y))).filter(|&(x, y)| at(x, y) == (0, 255, 0)).count();
    assert!(lime == 400, "{lime} lime pixels in {c:?}");
    let e = doc.get_bounding_client_rect(doc.get_element_by_id("e").unwrap()).unwrap();
    let top = (e.y + e.h) as u32 - 40;
    assert_eq!((at(11, top + 1), at(15, top + 5), at(44, top + 34)), ((255, 255, 0), (0, 0, 255), (0, 0, 255)), "{e:?}");
}

#[test]
fn image_set_content_selects_its_one_x_url() {
    let (doc, _) = prepare("<!doctype html><style>#owner{content:image-set(url(https://replacement.test/a.png) 1x,
        url(https://replacement.test/b.png) 2x);width:80px;height:36px}</style><div id=owner>x</div>", false);
    let owner = crate::dom::query_selector(&doc.root, "#owner").unwrap();
    assert_eq!(owner.content_image.as_ref().unwrap().source.as_ref(), "https://replacement.test/a.png");
    // Gradients have nothing to fetch.
    let (doc, _) = prepare("<!doctype html><style>#owner{content:radial-gradient(red, blue)}</style>
        <div id=owner>x</div>", false);
    let owner = crate::dom::query_selector(&doc.root, "#owner").unwrap();
    assert!(owner.content_image.is_none() && owner.has_css_replacement_image());
}

/// css-images-4 §5.1: the chosen `image-set()` option's resolution divides
/// the replacement image's natural size (WPT `image-set-resolution-001`:
/// an 80×36 bitmap at 0.5x lays out at 160×72, at 2x at 40×18).
#[test]
fn image_set_content_resolution_scales_natural_size() {
    for (set, expected) in [("0.5x", (160.0, 72.0)), ("2x", (40.0, 18.0)), ("1x", (80.0, 36.0))] {
        let (doc, _) = prepare(&format!("<!doctype html><style>body{{margin:0}}
            #owner{{content:image-set(url(https://replacement.test/a.png) {set});display:inline-block}}</style>
            <div id=owner>x</div>"), true);
        let owner = crate::dom::query_selector(&doc.root, "#owner").unwrap();
        let image = owner.content_image.as_ref().unwrap();
        assert_eq!(image.natural_dimensions(), expected, "{set}");
        assert_eq!((owner.layout.content_rect.w, owner.layout.content_rect.h), expected, "{set}");
    }
}

#[test]
fn gradient_replacement_on_the_root_and_details_does_not_crash() {
    // WPT css-content/element-replacement-gradient-{scale-root,details}-crash.html.
    for html in [
        "<!DOCTYPE html><style>html{scale:1;content:linear-gradient(blue);scale:0}div{display:flow-root}</style>
            <div><img id=img></div>",
        "<!DOCTYPE html><style>html{content:linear-gradient(blue)}</style><div>x</div>",
        "<!DOCTYPE html><style>details{content:linear-gradient(blue, red)}summary{display:inline-table}</style>
            <details open><summary>",
    ] {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(html, 300.0);
        let mut pm = tiny_skia::Pixmap::new(300, 200).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        crate::types::reconcile_content_images(&mut doc.root, &doc.base_url.clone());
        renderer.render(&mut doc, &mut pm, 1.0);
        if let Some(id) = doc.get_element_by_id("img") {
            let _ = doc.get_bounding_client_rect(id);
        }
    }
}

#[test]
fn gradient_replacement_is_clipped_by_rounded_corners() {
    // css-backgrounds-3 §5.3: rounded corners clip replaced content; Chrome
    // 154 leaves the corners of a 60×60 `border-radius:30px` gradient
    // replacement white. `object-fit` has nothing to fit (no natural size).
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        #r{width:60px;height:60px;border-radius:30px;object-fit:none;content:linear-gradient(red,red)}</style>
        <div id=r></div>", 100.0);
    let mut pm = tiny_skia::Pixmap::new(100, 80).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let at = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(at(30, 30), (255, 0, 0));
    assert_eq!(at(30, 1), (255, 0, 0));
    for (x, y) in [(2, 2), (57, 2), (2, 57), (57, 57)] {
        assert_eq!(at(x, y), (255, 255, 255), "corner {x},{y}");
    }
}

#[test]
fn image_set_content_selects_gradient_candidates() {
    use crate::types::GeneratedContentPart::{Gradient, Image};
    use crate::css::property_defs::content_image_set_part;
    assert_eq!(content_image_set_part("image-set(linear-gradient(red, red) 1x, url(b.png) 2x)"),
        Some(Gradient("linear-gradient(red, red)".into())));
    assert_eq!(content_image_set_part("image-set(url(a.png) 1x, radial-gradient(red, blue) 2x)"),
        Some(Image("a.png".into())));
    assert_eq!(content_image_set_part("-webkit-image-set(url(a.png) 0.5x, linear-gradient(lime, lime))"),
        Some(Gradient("linear-gradient(lime, lime)".into())));
    assert_eq!(content_image_set_part("image-set(linear-gradient(nonsense) 1x)"), None);
    assert_eq!(content_image_set_part("image-set(linear-gradient(red, red) 1x 2x)"), None);
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        #g{width:40px;height:20px;content:image-set(linear-gradient(red, red) 1x, url(https://replacement.test/b.png) 2x)}</style>
        <div id=g>text</div>", 100.0);
    let mut pm = tiny_skia::Pixmap::new(100, 40).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let p = pm.pixel(20, 10).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (255, 0, 0));
    let p = pm.pixel(45, 10).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (255, 255, 255));
}

#[test]
fn gradient_parts_among_other_content_are_inline_replaced_boxes() {
    // css-content-3: each <image> of a content list is an inline anonymous
    // replaced element; an unsized gradient takes the 300×150 default object
    // size, as a lone unsized inline gradient pseudo does. Chrome 154 paints
    // nothing there (a zero-width box): a recorded difference.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white;font:16px/20px sans-serif}
        #a::before{content:linear-gradient(red,red) \"x\"}
        #b::after{content:\"y\" linear-gradient(blue,blue) \"z\"}
        #u::before{content:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='30' height='40'%3E%3C/svg%3E\") \"x\"}
        </style><div id=u style='position:absolute;top:300px'>U</div><div id=a>A</div><div id=b style='position:absolute;top:200px'>B</div>", 800.0);
    let mut pm = tiny_skia::Pixmap::new(800, 400).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let at = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    fn dump(node: &crate::types::WebCore, depth: usize, out: &mut String) {
        out.push_str(&format!("{}{} id={} text={:?} content={:?} template={:?} replaced={} rect={:?}\n",
            "  ".repeat(depth), node.tag, node.node_id, node.text, node.style.rare().content,
            node.style.rare().content_template, node.has_css_replacement_image(), node.layout.content_rect));
        for child in &node.children { dump(child, depth + 1, out); }
    }
    let mut tree = String::new();
    dump(crate::dom::query_selector(&doc.root, "#a").unwrap(), 0, &mut tree);
    dump(crate::dom::query_selector(&doc.root, "#u").unwrap(), 0, &mut tree);
    let red = (0..800).flat_map(|x| (0..200).map(move |y| (x, y))).filter(|&(x, y)| at(x, y) == (255, 0, 0)).count();
    assert_eq!(red, 300 * 150, "red gradient box\n{tree}");
    assert_eq!((at(0, 0), at(299, 149), at(301, 10)), ((255, 0, 0), (255, 0, 0), (255, 255, 255)));
    let blue = (0..800).flat_map(|x| (200..400).map(move |y| (x, y))).filter(|&(x, y)| at(x, y) == (0, 0, 255)).count();
    // It starts at a fractional x after the text, so one column is blended.
    assert!((299 * 150..=300 * 150).contains(&blue), "blue gradient box after text: {blue}");
    let pseudo = crate::dom::query_selector(&doc.root, "#a").unwrap().children.iter()
        .find(|child| child.tag == "::before").unwrap();
    assert!(pseudo.children.iter().any(|child| child.has_css_replacement_image()), "{:?}",
        pseudo.children.iter().map(|child| &child.tag).collect::<Vec<_>>());
    // A URL image among text parts is laid out too (the pseudo keeps no
    // text of its own, which would hide its children from inline layout).
    let u = crate::dom::query_selector(&doc.root, "#u").unwrap().children.iter()
        .find(|child| child.tag == "::before").unwrap();
    assert!(u.text.is_empty(), "{tree}");
    assert!(u.children.iter().any(|child| child.tag == "img")
        && u.children.iter().any(|child| child.tag == "#text" && child.text == "x"), "{tree}");
    // The text parts still paint beside it, on its line.
    let a = doc.get_bounding_client_rect(doc.get_element_by_id("a").unwrap()).unwrap();
    assert!(a.h >= 150.0, "{a:?}");
}

/// HTML "current pixel density": an `<img srcset>` candidate's density divides
/// the decoded bitmap's natural size (the WPT `image-set-resolution-*`
/// references draw `<img srcset="green.png 0.5x">` at 200×100). A fallback
/// `src` image keeps its bitmap size.
#[test]
fn img_srcset_density_scales_natural_size_but_not_the_fallback() {
    for (fallback, expected) in [(false, (160.0, 72.0)), (true, (80.0, 36.0))] {
        let mut doc = parse_html("<!doctype html><style>body{margin:0}</style>\
            <img id=i src='https://x.test/b.png' srcset='https://x.test/a.png 0.5x'>");
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 500.0);
        let id = doc.get_element_by_id("i").unwrap();
        let node = doc.find_webcore_mut(id).unwrap();
        assert_eq!(node.image_source_density, 0.5);
        crate::html::set_decoded_image_on_node(node,
            crate::html::DecodedImage::Raster(Arc::new(vec![255; 80 * 36 * 4]), 80, 36));
        node.image_is_fallback = fallback;
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        engine.layout(&mut doc, 500.0);
        let node = doc.find_webcore(id).unwrap();
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), expected, "fallback {fallback}");
    }
}

/// A `<picture>` whose `<source srcset>` wins gives its `<img>` that
/// candidate's density (HTML "current pixel density"): a 0.5x source lays
/// the 80×36 bitmap out at 160×72; a source without a descriptor is 1x.
#[test]
fn picture_source_srcset_density_scales_the_natural_size() {
    for (srcset, expected) in [("https://x.test/a.png 0.5x", (160.0, 72.0)), ("https://x.test/a.png", (80.0, 36.0))] {
        let mut doc = parse_html(&format!("<!doctype html><style>body{{margin:0}}</style>\
            <picture><source srcset='{srcset}'><img id=i src='https://x.test/b.png'></picture>"));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 500.0);
        let id = doc.get_element_by_id("i").unwrap();
        let node = doc.find_webcore_mut(id).unwrap();
        assert_eq!(node.resolved_src, "https://x.test/a.png", "{srcset}");
        crate::html::set_decoded_image_on_node(node,
            crate::html::DecodedImage::Raster(Arc::new(vec![255; 80 * 36 * 4]), 80, 36));
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        engine.layout(&mut doc, 500.0);
        let node = doc.find_webcore(id).unwrap();
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), expected, "{srcset}");
    }
}

/// css-images-4 §4.2 with css-backgrounds-3 §6.2: a `border-image-source`
/// `image-set()` takes the option for the paint density, whose resolution
/// scales the raster's natural size; slice numbers are image pixels, so a
/// 2x 4×4 image sliced at 2 gives 1px `auto` border image widths.
#[test]
fn border_image_image_set_density_scales_slices_and_auto_widths() {
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAEUlEQVR4nGNgaGD4j4JJFwAAGmkX8QJJHLYAAAAASUVORK5CYII=";
    let html = format!("<div id=owner style='width:50px;height:50px;border:4px solid transparent;\
        border-image-source:image-set(url(\"{png}\") 2x);border-image-slice:2;border-image-width:auto'></div>");
    let (mut doc, _engine) = prepare(&html, false);
    // Paint only looks the border image up (`images::paint_image_ready`): the
    // document's image requests (`lib::push_paint_inputs`) decode it first.
    crate::restart_async_image_fetches(&mut doc);
    for _ in 0..1000 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        if !doc.poll_pending_images() && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let list = build_display_list(&doc.root, 500.0, 500.0);
    let border = list.commands.iter().find_map(|command| match command {
        PaintCmd::BorderImage { widths, slices, .. } => Some((*widths, *slices)),
        _ => None,
    }).expect("a border image paints");
    assert_eq!(border.0, [1.0; 4], "auto widths are the slices in CSS px");
    assert_eq!(border.1, [2.0; 4], "slices stay raster pixels");
}
