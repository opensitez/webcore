//! Standalone SVG documents (`image/svg+xml`): the resource's outermost
//! `<svg>` is the document element, parsed as XML (`svg::parse_svg_document`),
//! with no `<head>` or `<body>` (`Renderer::load_svg_document_with_base`).

use crate::{Document, Renderer};
use tiny_skia::Pixmap;

const W: u32 = 200;
const H: u32 = 100;
const SVG: &str = "http://www.w3.org/2000/svg";

fn load(markup: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_svg_document_with_base(markup, "", W as f32, H as f32);
    (renderer, doc)
}

fn paint(renderer: &mut Renderer, doc: &mut Document) -> Pixmap {
    renderer.layout_engine().layout(doc, W as f32);
    let mut pixels = Pixmap::new(W, H).unwrap();
    renderer.render(doc, &mut pixels, 1.0);
    pixels
}

fn rgb(pixels: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixels.pixel(x, y).unwrap();
    [p.red(), p.green(), p.blue()]
}

#[test]
fn svg_document_element_is_the_svg_and_it_has_no_body_or_head() {
    let (_renderer, doc) = load(&format!("<?xml version='1.0'?><svg xmlns='{SVG}'><rect id='r' width='10' height='10'/></svg>"));
    let root = doc.document_element().expect("a document element");
    assert_eq!(doc.tag_name(root), Some("svg"));
    assert_eq!(doc.body(), None);
    assert_eq!(doc.head(), None);
    assert!(matches!(doc.kind, crate::types::DocumentKind::Xml));
    assert_eq!(doc.doctype, 0);
    let rect = doc.get_element_by_id("r").unwrap();
    assert_eq!(doc.parent_node(rect), root);
}

#[test]
fn a_root_svg_without_a_size_fills_the_viewport() {
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}'><rect width='100%' height='100%' fill='lime'/></svg>"));
    let pixels = paint(&mut renderer, &mut doc);
    let rect = doc.root.layout.border_rect;
    assert_eq!((rect.w, rect.h), (W as f32, H as f32), "auto width/height compute to 100%");
    assert_eq!(rgb(&pixels, W - 5, H - 5), [0, 255, 0]);
}

#[test]
fn the_root_svg_background_paints_the_canvas() {
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}' width='50' height='50' style='background: blue'/>"));
    let pixels = paint(&mut renderer, &mut doc);
    // Outside the 50x50 root box: the root's background propagated to the
    // canvas (css-backgrounds-3 §2.11.1; no body in an SVG document).
    assert_eq!(rgb(&pixels, 150, 80), [0, 0, 255]);
}

#[test]
fn set_attribute_on_an_svg_document_rerenders() {
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}'><rect id='r' width='100%' height='100%' fill='red'/></svg>"));
    assert_eq!(rgb(&paint(&mut renderer, &mut doc), 20, 20), [255, 0, 0]);
    let rect = doc.get_element_by_id("r").unwrap();
    doc.set_attribute(rect, "fill", "lime");
    assert_eq!(rgb(&paint(&mut renderer, &mut doc), 20, 20), [0, 255, 0]);
}

#[test]
fn an_oversized_svg_document_scrolls() {
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}' width='200' height='1000'>\
        <rect width='200' height='500' fill='red'/><rect y='500' width='200' height='500' fill='lime'/></svg>"));
    paint(&mut renderer, &mut doc);
    // The root svg is `:root`, so the UA's `svg:not(:root) { overflow: hidden }`
    // does not reach it and nothing clips the viewport.
    assert!(Document::scroll_height(&doc.root) >= 1000.0, "scroll height {}", Document::scroll_height(&doc.root));
    doc.scroll_y = 700.0;
    let pixels = paint(&mut renderer, &mut doc);
    assert_eq!(rgb(&pixels, 20, 20), [0, 255, 0]);
}

#[test]
fn wide_svg_paints_the_horizontal_viewport_bar_at_its_positive_scroll_offset() {
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}' width='400' height='40' \
        style='direction:rtl;scrollbar-color: lime magenta'/>"));
    let initial = paint(&mut renderer, &mut doc);
    assert_eq!(doc.cached_scroll_width(), 400.0);
    assert_eq!(rgb(&initial, 20, H - 5), [0, 255, 0]);
    assert_eq!(rgb(&initial, W - 5, H - 5), [255, 0, 255]);
    doc.scroll_x = 100.0;
    let moved = paint(&mut renderer, &mut doc);
    assert_eq!(doc.scroll_x, 100.0);
    assert_eq!(rgb(&moved, 20, H - 5), [255, 0, 255]);
    assert_eq!(rgb(&moved, 90, H - 5), [0, 255, 0]);
    assert_eq!(rgb(&moved, 20, H - 12), [255, 255, 255]);
}

#[test]
fn an_inline_svg_in_html_keeps_its_300_by_150_default() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}</style><svg id=s></svg>", W as f32, H as f32);
    renderer.layout_engine().layout(&mut doc, W as f32);
    let root = doc.document_element().unwrap();
    assert_eq!(doc.tag_name(root), Some("html"));
    assert!(doc.body().is_some());
    let svg = doc.get_element_by_id("s").unwrap();
    let rect = doc.get_node(svg).unwrap().layout.border_rect;
    assert_eq!((rect.w, rect.h), (300.0, 150.0));
    assert!(!doc.get_node(svg).unwrap().is_document_element());
}

#[test]
fn html_tags_stay_inside_an_svg_document() {
    let (_renderer, doc) = load(&format!("<svg xmlns='{SVG}'><b>x</b></svg>"));
    assert_eq!(doc.root.tag, "svg");
    let b = doc.root.children.iter().find(|child| child.is_element()).expect("<b> stays a child of the svg");
    assert_eq!(b.tag, "b");
    assert_eq!(doc.parent_node(b.node_id), doc.root.node_id);
}

#[test]
fn a_malformed_svg_document_gives_an_empty_root() {
    // XML well-formedness errors are not reported (no error page).
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}'><rect></svg>"));
    paint(&mut renderer, &mut doc);
    assert_eq!(doc.root.tag, "svg");
    assert!(doc.body().is_none());
}

#[test]
fn css_effects_on_the_root_svg_apply() {
    // The document element's own `filter` (and `opacity`): lime inverted is
    // magenta; half-opaque magenta over the white canvas is light magenta.
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}' width='100' height='100' style='filter: invert(1)'>\
        <rect width='100' height='100' fill='lime'/></svg>"));
    assert_eq!(rgb(&paint(&mut renderer, &mut doc), 50, 50), [255, 0, 255]);
    let (mut renderer, mut doc) = load(&format!("<svg xmlns='{SVG}' width='100' height='100' style='opacity: 0.5'>\
        <rect width='100' height='100' fill='black'/></svg>"));
    let [r, g, b] = rgb(&paint(&mut renderer, &mut doc), 50, 50);
    assert!((120..=136).contains(&r) && r == g && g == b, "half-opaque black over white: {r},{g},{b}");
}

// ─── Navigation: a response's MIME type (or a file's `.svg`) loads one ──────

mod navigation {
    use crate::BrowserView;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    const SVG_MARKUP: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='30'><rect id='r' width='40' height='30' fill='lime'/></svg>";

    /// A loopback server answering each path with its (content type, body),
    /// until the test ends.
    fn serve(routes: &'static [(&'static str, &'static str, &'static str)]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    match stream.read(&mut buffer) { Ok(0) | Err(_) => break, Ok(n) => request.extend_from_slice(&buffer[..n]) }
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (status, content_type, body) = routes.iter().find(|(route, ..)| *route == path)
                    .map_or(("404 Not Found", "text/plain", ""), |(_, content_type, body)| ("200 OK", *content_type, *body));
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = stream.flush();
            }
        });
        base
    }

    fn load(url: String) -> BrowserView {
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.navigate(url);
        let deadline = Instant::now() + Duration::from_secs(10);
        while view.is_loading() && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!view.is_loading(), "navigation did not finish");
        view
    }

    fn root_tag(view: &BrowserView) -> String {
        view.document().unwrap().root.tag.clone()
    }

    #[test]
    fn a_file_with_the_svg_extension_navigates_to_an_svg_document() {
        let dir = std::env::temp_dir().join(format!("wc-svg-document-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("picture.svg");
        std::fs::write(&path, SVG_MARKUP).unwrap();
        let view = load(format!("file://{}", path.display()));
        assert_eq!(root_tag(&view), "svg");
        let doc = view.document().unwrap();
        assert!(matches!(doc.kind, crate::types::DocumentKind::Xml));
        assert!(doc.body().is_none());
        assert!(doc.get_element_by_id("r").is_some());
    }

    #[test]
    fn the_response_mime_type_decides_an_svg_document_not_the_extension() {
        static ROUTES: [(&str, &str, &str); 2] = [
            ("/drawing", "image/svg+xml", SVG_MARKUP),
            ("/page.svg", "text/html; charset=utf-8", "<p id=p>html</p>"),
        ];
        let base = serve(&ROUTES);
        let svg = load(format!("{base}/drawing"));
        assert_eq!(root_tag(&svg), "svg", "image/svg+xml with no extension is an SVG document");
        let html = load(format!("{base}/page.svg"));
        assert_eq!(root_tag(&html), "html", "text/html at a .svg URL stays HTML");
        assert!(html.document().unwrap().get_element_by_id("p").is_some());
    }

    #[test]
    fn an_iframe_loads_an_svg_document_and_an_img_keeps_the_image_path() {
        static ROUTES: [(&str, &str, &str); 2] = [
            ("/", "text/html", "<iframe id=f src='/a.svg'></iframe><img id=i src='/a.svg'>"),
            ("/a.svg", "image/svg+xml", SVG_MARKUP),
        ];
        let base = serve(&ROUTES);
        let mut view = load(format!("{base}/"));
        let (frame, img) = {
            let doc = view.document().unwrap();
            (doc.get_element_by_id("f").unwrap(), doc.get_element_by_id("i").unwrap())
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut child_root = None;
        let mut img_decoded = false;
        while Instant::now() < deadline && (child_root.as_deref() != Some("svg") || !img_decoded) {
            view.poll();
            // Frame updates schedule and apply the page's image loads.
            view.drive_headless_idle();
            child_root = view.embedded_document(frame).map(|doc| doc.root.tag.clone());
            img_decoded = view.document().unwrap().get_node(img)
                .is_some_and(|node| node.svg_document.is_some() || node.image_data.is_some());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(child_root.as_deref(), Some("svg"), "the iframe's document is the SVG document");
        let doc = view.document().unwrap();
        let node = doc.get_node(img).unwrap();
        assert_eq!(node.tag, "img");
        assert!(img_decoded, "<img src=x.svg> still decodes the SVG as an image");
        assert!(node.children.is_empty());
    }
}

/// HTML §4.8.7: an `<object>` shows its SVG document as its image; after the
/// document changes (script on `object.contentDocument`), its current tree
/// replaces the image, natural size included, and the object relayouts and
/// paints the new tree (`crate::present_embedded_svg_document`; WPT
/// css-images `object-fit-dyn-aspect-ratio-001/002`).
#[test]
fn an_object_presents_its_changed_svg_document() {
    let dir = std::env::temp_dir().join(format!("wc_object_present_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let markup = format!("<svg xmlns='{SVG}' width='16' height='8' viewBox='0 0 16 8'>\
        <rect width='8' height='8' fill='red'/><rect x='8' width='8' height='8' fill='lime'/></svg>");
    std::fs::write(dir.join("a.svg"), &markup).unwrap();
    let mut renderer = Renderer::new();
    let mut page = renderer.load_html_with_base("<body style='margin:0'><object id=o data='a.svg' style='width:40px;height:20px'></object></body>",
        &format!("file://{}/", dir.display()), W as f32, H as f32);
    let object = page.get_element_by_id("o").unwrap();
    let mut inner = Renderer::new();
    let mut content = crate::load_embedded_svg_document(&page, object, &mut inner).expect("its document");
    let root = content.document_element().unwrap();
    content.set_attribute(root, "viewBox", "8 0 8 8");
    content.set_attribute(root, "width", "8");
    page.root.has_dirty_layout_descendant = false;
    assert!(crate::present_embedded_svg_document(&mut page, object, &content));
    let node = page.get_node(object).unwrap();
    assert!(node.svg_document.is_some(), "the object shows an SVG image");
    assert_eq!((node.image_width, node.image_height), (8, 8), "the new natural size");
    assert!(node.layout.layout_dirty && page.root.has_dirty_layout_descendant, "the object relayouts");
    let pixels = paint(&mut renderer, &mut page);
    // The 8x8 viewBox fits (xMidYMid meet) the 40x20 box at x 10..30. The
    // viewport (the whole box), not the viewBox, clips: the red rect, now
    // left of the viewBox, still shows at x 0..10.
    assert_eq!(rgb(&pixels, 20, 10), [0, 255, 0], "the lime half fills the new viewBox");
    assert_eq!(rgb(&pixels, 5, 10), [255, 0, 0], "the viewport shows content left of the viewBox");
    // A document without an `<svg>` element presents nothing.
    let html = renderer.load_html_vp("<p>x</p>", 10.0, 10.0);
    assert!(!crate::present_embedded_svg_document(&mut page, object, &html));
    let _ = std::fs::remove_dir_all(&dir);
}

/// HTML §4.8.7: an `<object data=x.svg>`'s document is the resource loaded
/// as a standalone SVG document (`crate::load_embedded_svg_document`),
/// resolved like the object's image fetch; a non-SVG object has none.
#[test]
fn an_object_loads_its_svg_resource_as_a_document() {
    let dir = std::env::temp_dir().join(format!("wc_object_svg_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("support")).unwrap();
    std::fs::write(dir.join("support/a.svg"), format!("<svg xmlns='{SVG}' width='16' height='8'><rect id='r' width='4' height='4'/></svg>")).unwrap();
    let mut renderer = Renderer::new();
    let page = renderer.load_html_with_base("<object id=o data='support/a.svg'></object><object id=p data='x.png'></object>",
        &format!("file://{}/", dir.display()), W as f32, H as f32);
    let mut inner = Renderer::new();
    let content = crate::load_embedded_svg_document(&page, page.get_element_by_id("o").unwrap(), &mut inner).expect("a document");
    let root = content.document_element().unwrap();
    assert_eq!(content.tag_name(root), Some("svg"));
    assert!(content.get_element_by_id("r").is_some());
    assert!(crate::load_embedded_svg_document(&page, page.get_element_by_id("p").unwrap(), &mut inner).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
