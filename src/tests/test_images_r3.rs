//! Images r3 (2026-11-19): degenerate repeating gradients back to the
//! css-images-3 average, far radial gradients, cross-fade() of images,
//! image() fallbacks, tree-counting functions, image natural sizes.

fn render(body_css: &str, html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut renderer = crate::Renderer::new();
    let source = format!("<style>html,body{{margin:0;background:white}}{body_css}</style>{html}");
    let mut doc = renderer.load_html_vp(&source, w as f32, h as f32);
    // Paint only looks image inputs up: let the resource workers decode them.
    crate::tests::test_images_r4::settle(&mut renderer, &mut doc, w as f32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pixmap: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixmap.pixel(x, y).unwrap().demultiply();
    [p.red(), p.green(), p.blue()]
}

fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

/// A repeating gradient whose first and last stops coincide paints its last
/// stop (WPT `normalization-*-degenerate`, Chrome, Firefox and Safari). The
/// css-images-3 ED §3.3 text says the evenly spread average; WPT and all
/// engines agree against it, so WPT is followed (documented in cssgaps).
#[test]
fn zero_period_repeating_gradients_paint_the_last_stop() {
    for (image, expected) in [
        ("repeating-linear-gradient(orange 50%, blue 50%)", [0, 0, 255]),
        ("repeating-radial-gradient(red 20px, blue 20px)", [0, 0, 255]),
        ("repeating-conic-gradient(red 25%, lime 25%)", [0, 255, 0]),
    ] {
        let pixmap = render(&format!("div{{width:100px;height:100px;background:{image}}}"), "<div></div>", 100, 100);
        for (x, y) in [(5, 5), (50, 50), (94, 90)] {
            assert!(near(rgb(&pixmap, x, y), expected, 2), "{image} at ({x},{y}): {:?}", rgb(&pixmap, x, y));
        }
    }
}

/// css-values-4 §10.12: an infinite percentage calc() clamps when it is
/// used, like an infinite absolute length clamps when parsed.
#[test]
fn infinite_percentage_calc_clamps_to_the_largest_length_when_used() {
    let length = crate::css::calc::parse_math_length("calc(infinity * 1%)");
    assert_eq!(length.resolve(16.0, 100.0, 16.0), crate::types::MAX_LENGTH_PX);
    let length = crate::css::calc::parse_math_length("calc(-infinity * 1% + 3px)");
    assert_eq!(length.resolve(16.0, 100.0, 16.0), -crate::types::MAX_LENGTH_PX);
    let finite = crate::css::calc::parse_math_length("calc(50% + 3px)");
    assert_eq!(finite.resolve(16.0, 100.0, 16.0), 53.0);
}

/// WPT `gradient-infinity-003`: a circle centred 2^25 px below the box with
/// a hard stop at that radius covers the whole box. f32 shader maths at
/// that scale rounds the top row onto the stop; the far-gradient tangent
/// keeps every row lime, and the stop still lands where it belongs.
#[test]
fn far_radial_gradients_keep_hard_stops_in_place() {
    let css = ".t1{--s:calc(Infinity * 1px)} .t2{--s:calc(Infinity * 1%)} .t3{--s:calc(16777200px * 150)}
        div{width:100px;height:100px;background:radial-gradient(circle at 0% var(--s), lime var(--s), red 0)}";
    let pixmap = render(css, "<div class=t1></div><div class=t2></div><div class=t3></div>", 100, 300);
    let red = (0..300).flat_map(|y| (0..100).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(&pixmap, x, y) != [0, 255, 0]).count();
    assert_eq!(red, 0, "non-lime pixels; first row {:?}", rgb(&pixmap, 50, 0));
    // A hard stop 70px from the box top along the far ray still lands near
    // y=70 (stop fractions are f32, so a few px of slack): red above, lime below.
    let css = "div{width:100px;height:100px;background:radial-gradient(circle 33554332px at 50px 33554432px, red 33554362px, lime 0)}";
    let pixmap = render(css, "<div></div>", 100, 100);
    assert_eq!(rgb(&pixmap, 50, 85), [255, 0, 0]);
    assert_eq!(rgb(&pixmap, 50, 55), [0, 255, 0]);
}

fn computed(doc: &mut crate::types::Document, id: &str, property: &str) -> String {
    let node = doc.get_element_by_id(id).unwrap();
    doc.computed_style_property(node, property)
}

/// css-values-5 §9: `sibling-index()` is the element's 1-based index among
/// its element siblings and `sibling-count()` their number, per element even
/// when siblings match the same rules (no style sharing between them).
#[test]
fn tree_counting_functions_resolve_per_element() {
    let mut doc = crate::html::parse_html("<style>.x{position:relative;z-index:sibling-index();order:sibling-count();\
        width:calc(sibling-index() * 10px)}</style><div>text<span></span><span id=a class=x></span>\
        <!-- c --><span></span><span id=b class=x></span></div>");
    assert_eq!(computed(&mut doc, "a", "z-index"), "2");
    assert_eq!(computed(&mut doc, "b", "z-index"), "4");
    assert_eq!(computed(&mut doc, "a", "order"), "4");
    assert_eq!(computed(&mut doc, "b", "order"), "4");
    assert_eq!(computed(&mut doc, "b", "width"), "40px");
}

/// The functions are `<integer>`s at parse time: valid where an integer
/// is, invalid with arguments or where a length is needed.
#[test]
fn tree_counting_functions_are_integers_at_parse_time() {
    use crate::css::parser::declaration_is_valid;
    assert!(declaration_is_valid("z-index", "sibling-index()"));
    assert!(declaration_is_valid("order", "calc(sibling-count() - 1)"));
    assert!(declaration_is_valid("width", "calc(10px * sibling-index())"));
    assert!(declaration_is_valid("background-image", "linear-gradient(blue calc(10px * sibling-index()), yellow)"));
    assert!(!declaration_is_valid("width", "sibling-index()"));
    assert!(!declaration_is_valid("z-index", "sibling-index(1)"));
    assert!(!declaration_is_valid("z-index", "sibling-count(a)"));
    // An invalid declaration keeps the earlier one.
    let mut doc = crate::html::parse_html("<style>#a{width:5px;width:sibling-index()}</style><div><p></p><p id=a></p></div>");
    assert_eq!(computed(&mut doc, "a", "width"), "5px");
    // A string is not a function.
    assert!(!crate::css::arbitrary_substitution::contains_tree_counting("\"sibling-index()\""));
}

/// Inserting or removing a sibling restyles the siblings whose rules use
/// tree-counting functions.
#[test]
fn tree_counting_functions_follow_sibling_insertion_and_removal() {
    let mut doc = crate::html::parse_html("<style>p{position:relative;z-index:sibling-index();order:sibling-count()}</style>\
        <div id=parent><p id=a></p><p id=b></p></div>");
    assert_eq!(computed(&mut doc, "b", "z-index"), "2");
    let parent = doc.get_element_by_id("parent").unwrap();
    let a = doc.get_element_by_id("a").unwrap();
    let fresh = doc.create_element("p");
    doc.insert_before(parent, fresh, a);
    assert_eq!(computed(&mut doc, "a", "z-index"), "2");
    assert_eq!(computed(&mut doc, "b", "z-index"), "3");
    assert_eq!(computed(&mut doc, "a", "order"), "3");
    doc.remove_child(fresh);
    doc.remove_child(a);
    assert_eq!(computed(&mut doc, "b", "z-index"), "1");
    assert_eq!(computed(&mut doc, "b", "order"), "1");
}

/// WPT `linear-gradient-sibling-index`: the stop position follows each
/// element's index.
#[test]
fn tree_counting_functions_place_gradient_stops() {
    let css = ".g{width:100px;height:100px;background:linear-gradient(blue calc(10px * sibling-index()), yellow)}";
    let pixmap = render(css, "<div><div class=g></div><div class=g></div><div class=g></div></div>", 100, 300);
    // Stops at 10px, 20px and 30px: blue just above, blending to yellow below.
    for (index, top) in [(1u32, 0u32), (2, 100), (3, 200)] {
        let blue_until = top + index * 10;
        assert_eq!(rgb(&pixmap, 50, blue_until - 2), [0, 0, 255], "child {index}");
        assert!(rgb(&pixmap, 50, blue_until + 30)[0] > 40, "child {index} blends below its stop");
    }
}

/// css-images-5 §2.1.1: `image(<src>, <color>)` paints the colour while the
/// image is invalid or loading, and only the image once it is there (the
/// colour does not show through its transparent parts). A source list is not
/// in the grammar (WPT `css-image-fallbacks-and-annotations003/004`).
#[test]
fn image_function_fallback_colour_paints_only_without_its_image() {
    let missing = render("div{width:40px;height:40px;background:red;background:image(\"missing-r3.png\", rgb(0, 128, 0))}",
        "<div></div>", 40, 40);
    assert_eq!(rgb(&missing, 20, 20), [0, 128, 0]);
    let svg = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'><rect width='20' height='40' fill='blue'/></svg>";
    let loaded = render(&format!("div{{width:40px;height:40px;background-image:image(\"{svg}\", red)}}"), "<div></div>", 40, 40);
    assert_eq!(rgb(&loaded, 5, 20), [0, 0, 255]);
    assert_eq!(rgb(&loaded, 35, 20), [255, 255, 255], "the fallback colour stays hidden");
    // An additional layer behaves the same.
    let layered = render(&format!("div{{width:40px;height:40px;background-image:image(\"{svg}\", red), image(\"missing-r3.png\", lime)}}"),
        "<div></div>", 40, 40);
    assert_eq!(rgb(&layered, 35, 20), [0, 255, 0]);
    assert_eq!(rgb(&layered, 5, 20), [0, 0, 255]);
    let mut doc = crate::html::parse_html("<style>#a{background-image:image('missing-r3.png', green)}\
        #b{background-image:linear-gradient(red,red);background-image:image('a.png', 'b.png')}</style><p id=a></p><p id=b></p>");
    let value = computed(&mut doc, "a", "background-image");
    assert!(value.starts_with("image(url(\"") && value.contains("missing-r3.png") && value.ends_with(", rgb(0, 128, 0))"), "{value}");
    assert!(computed(&mut doc, "b", "background-image").starts_with("linear-gradient"));
}

/// HTML §4.8.4.4 `naturalWidth`/`naturalHeight`: density-corrected natural
/// size of the available image, 0 when broken, pending or not an `<img>`.
#[test]
fn image_natural_size_is_density_corrected() {
    let svg = "data:image/svg+xml,<svg%20xmlns='http://www.w3.org/2000/svg'%20width='40'%20height='20'/>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&format!("<img id=a src=\"{svg}\"><img id=b srcset=\"{svg} 2x\">\
        <img id=c src=\"missing-r3.png\"><div id=d></div>"), 200.0, 200.0);
    // Image decoding settles asynchronously, data URLs included.
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        if !doc.poll_pending_images() && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let size = |id: &str| doc.image_natural_size(doc.get_element_by_id(id).unwrap());
    assert_eq!(size("a"), (40, 20));
    assert_eq!(size("b"), (20, 10));
    assert_eq!(size("c"), (0, 0));
    assert_eq!(size("d"), (0, 0));
}

/// css-images-4 §2.6 over images (WPT `cross-fade-basic` div4): every pixel
/// is the premultiplied weighted sum of the inputs' pixels.
#[test]
fn cross_fade_of_images_sums_weighted_pixels() {
    let a = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='200' height='200' style='background: black'><rect fill='red' width='150' height='150'/></svg>";
    let b = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='200' height='200' style='background: black'><rect fill='blue' x='50' y='50' width='150' height='150'/></svg>";
    for property in ["background", "background-image"] {
        let css = format!("div{{width:200px;height:200px;{property}:cross-fade(75% url(\"{a}\"), 25% url(\"{b}\"))}}");
        let pixmap = render(&css, "<div></div>", 200, 200);
        for ((x, y), expected) in [((25, 25), [191, 0, 0]), ((100, 100), [191, 0, 64]), ((175, 175), [0, 0, 64])] {
            assert!(near(rgb(&pixmap, x, y), expected, 2), "{property} ({x},{y}): {:?}", rgb(&pixmap, x, y));
        }
    }
    // A second layer works the same, over the first.
    let css = format!("div{{width:200px;height:200px;background-image:linear-gradient(transparent,transparent), cross-fade(50% url(\"{a}\"), 50% url(\"{b}\"))}}");
    let pixmap = render(&css, "<div></div>", 200, 200);
    assert!(near(rgb(&pixmap, 100, 100), [128, 0, 128], 2), "{:?}", rgb(&pixmap, 100, 100));
}

/// WPT `cross-fade-target-alpha`: weights summing under 100% leave the rest
/// transparent, so the backdrop shows through; gradients take part.
#[test]
fn cross_fade_weights_under_full_leave_transparency() {
    let css = "div{width:100px;height:100px;background:cross-fade(10% linear-gradient(red, red), 10% linear-gradient(red, red))}";
    let pixmap = render(css, "<div></div>", 100, 100);
    assert!(near(rgb(&pixmap, 50, 50), [255, 204, 204], 3), "{:?}", rgb(&pixmap, 50, 50));
    // The computed value keeps its own form.
    let mut doc = crate::html::parse_html("<style>#a{background-image:cross-fade(25% linear-gradient(red, blue), url(x.png))}</style><p id=a></p>");
    let value = computed(&mut doc, "a", "background-image");
    assert!(value.starts_with("cross-fade(linear-gradient(red, blue) 25%, url("), "{value}");
}

/// css-ui-4 §6.1: `cursor` keeps its image list (inherited with the
/// keyword); candidates come in order, `image-set()` picks by device pixel
/// ratio, `light-dark()` takes its light image, and the hotspot scales into
/// the chosen bitmap's pixels.
#[test]
fn cursor_image_candidates_follow_density_and_hotspot() {
    use crate::css::property_defs::{cursor_image_candidates, CursorImageCandidate};
    let list = "url(a.cur) 4 5, image-set(url(b1.png) 1x, url(b2.png) 2x) 3 2, light-dark(url(l.png), url(d.png))";
    let at = |dpr| cursor_image_candidates(list, dpr);
    assert_eq!(at(1.0), vec![
        CursorImageCandidate { url: "a.cur".into(), resolution: 1.0, hotspot: Some((4.0, 5.0)) },
        CursorImageCandidate { url: "b1.png".into(), resolution: 1.0, hotspot: Some((3.0, 2.0)) },
        CursorImageCandidate { url: "l.png".into(), resolution: 1.0, hotspot: None },
    ]);
    let hi = at(2.0);
    assert_eq!((hi[1].url.as_str(), hi[1].resolution), ("b2.png", 2.0));
    assert_eq!(hi[1].hotspot_in_pixels(64, 64), (6, 4));
    assert_eq!(hi[1].hotspot_in_pixels(5, 3), (4, 2), "clamped into the bitmap");

    let doc = crate::html::parse_html("<style>#a{cursor:url(x.png) 1 2, pointer}#c{cursor:text}</style>\
        <div id=a><span id=b></span></div><p id=c></p>");
    let mut renderer = crate::Renderer::new();
    let mut doc = doc;
    renderer.layout_engine().layout(&mut doc, 200.0);
    let images = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap()
        .style.rare().cursor_images.as_deref().map(str::to_owned);
    assert_eq!(images("a").as_deref(), Some("url(x.png) 1 2"));
    assert_eq!(images("b").as_deref(), Some("url(x.png) 1 2"), "inherited");
    assert_eq!(images("c"), None);
}

/// css-values-5 §9 inside `image-set()` resolutions (WPT
/// `image-set-parsing`): `calc(1dppx * sibling-index())` is a valid
/// `<resolution>` and keeps its specified form; it resolves per element.
#[test]
fn tree_counting_in_image_set_resolution_is_valid() {
    let mut doc = crate::html::parse_html("<p id=a></p>");
    let id = doc.get_element_by_id("a").unwrap();
    for value in ["image-set(url(\"example.png\") calc(1dppx * sibling-index()))",
        "image-set(url(\"example.png\") calc(1dppx * sign(1em - 10px)))"] {
        doc.set_style_property(id, "background-image", value);
        assert_eq!(doc.get_style_property(id, "background-image").as_deref(), Some(value));
    }
}

/// css-values-5 §9 through an inherited custom property: an unregistered
/// `--x: sibling-index()` is a token sequence, so each child that substitutes
/// it resolves its own index (identical siblings must not share one style).
#[test]
fn tree_counting_in_inherited_custom_properties_resolves_per_child() {
    let mut doc = crate::html::parse_html("<style>#p{--x:sibling-index()}#p>span{display:block;width:calc(var(--x) * 10px)}</style>\
        <div id=p><span id=a></span><span id=b></span><span id=c></span></div>");
    assert_eq!(computed(&mut doc, "a", "width"), "10px");
    assert_eq!(computed(&mut doc, "b", "width"), "20px");
    assert_eq!(computed(&mut doc, "c", "width"), "30px");
}
