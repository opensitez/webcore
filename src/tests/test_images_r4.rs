//! Images r4 (2026-11-20): every image input paint needs goes through the one
//! resource scheduler and decoded-image cache; paint and layout only look
//! pixels up. `cross-fade()` as generated content takes its natural size
//! (css-images-4 §2.6.1) and relayouts when an input lands.

const A: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='400' height='400' style='background: black'><rect fill='red' width='150' height='150'/></svg>";
const B: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='300' height='200' style='background: black'><rect fill='blue' width='150' height='150'/></svg>";

const LIME: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='30' height='30'><rect width='30' height='30' fill='lime'/></svg>";

/// The probe's settle loop: poll image completions, relayout on change,
/// until nothing is in flight.
pub(crate) fn settle(renderer: &mut crate::Renderer, doc: &mut crate::Document, width: f32) {
    for _ in 0..1000 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(doc, width); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn find<'a>(node: &'a crate::types::WebCore, tag: &str) -> Option<&'a crate::types::WebCore> {
    if node.tag == tag { return Some(node); }
    node.children.iter().find_map(|child| find(child, tag))
}

fn decodes() -> usize {
    crate::images::THREAD_IMAGE_DECODES.with(|count| count.get())
}

/// WPT `css-images/cross-fade-natural-size`: `content: cross-fade(75% a,
/// 25% b)` over 400×400 and 300×200 images is a 375×350 replaced box once
/// both inputs decoded; a colour input does not count, so the weights
/// renormalise over the images (37.5%/12.5% gives the same size).
#[test]
fn cross_fade_content_takes_the_weighted_natural_size() {
    for content in [
        format!("cross-fade(75% url(\"{A}\"), 25% url(\"{B}\"))"),
        format!("cross-fade(37.5% url(\"{A}\"), 12.5% url(\"{B}\"), green)"),
    ] {
        let mut renderer = crate::Renderer::new();
        let html = format!("<style>body{{margin:0}} div::before{{content:{content}}}</style><div></div>");
        let mut doc = renderer.load_html_vp(&html, 800.0, 600.0);
        settle(&mut renderer, &mut doc, 800.0);
        let before = find(&doc.root, "::before").expect("::before box");
        let rect = before.layout.content_rect;
        assert_eq!((rect.w, rect.h), (375.0, 350.0), "{content}");
    }
}

/// Paint never reads a file or decodes a `data:` URL: before the inputs
/// land it paints without them, after they land it only looks them up.
/// The decodes run on the resource workers, never on the painting thread.
#[test]
fn paint_does_not_read_or_decode_image_inputs() {
    let dir = std::env::temp_dir().join(format!("wc_images_r4_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("lime.svg");
    std::fs::write(&file, "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'><rect width='20' height='20' fill='lime'/></svg>").unwrap();
    let local = file.to_string_lossy().to_string();
    let html = format!("<style>body{{margin:0;background:white}} #a{{width:100px;height:100px;background:cross-fade(50% url(\"{local}\"), 50% url(\"{A}\"))}}
        #b::before{{display:block;content:cross-fade(75% url(\"{A}\"), 25% url(\"{B}\"))}}
        #c{{width:40px;height:40px;border:10px solid red;border-image:url(\"{LIME}\") 10}}
        li{{list-style-image:url(\"{LIME}\")}}</style><div id=a></div><div id=b></div><div id=c></div><ul><li>x</ul>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&html, 800.0, 600.0);
    let mut pixmap = tiny_skia::Pixmap::new(800, 600).unwrap();
    let start = decodes();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(decodes(), start, "paint before the inputs landed decoded on the painting thread");
    settle(&mut renderer, &mut doc, 800.0);
    let start = decodes();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(decodes(), start, "paint after the inputs landed decoded on the painting thread");
    // The border image painted from the cache.
    let p = pixmap.pixel(5, 455).unwrap().demultiply();
    assert_eq!((p.red(), p.green(), p.blue()), (0, 255, 0));
    // The local file input painted: half lime over half the black SVG.
    let p = pixmap.pixel(5, 5).unwrap().demultiply();
    assert!(p.green() > 100 && p.red() < 140, "{:?}", (p.red(), p.green(), p.blue()));
    let _ = std::fs::remove_dir_all(&dir);
}
