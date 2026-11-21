//! SVG 2 §5.6.2 use-element shadow trees (`svg::instance`): an instance is
//! styled as its own tree under its `<use>`. Selectors see only the
//! instance's ancestors and siblings, and the instance root inherits from
//! the `<use>`.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(body: &str) -> (Renderer, crate::Document, Pixmap) {
    let html = format!("<!doctype html><style>body{{margin:0}} svg{{display:block}}</style>\
        <svg width='100' height='100'>{body}</svg>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&html, 100.0, 100.0);
    let mut pixmap = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    (renderer, doc, pixmap)
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

const GREEN: (u8, u8, u8) = (0, 128, 0);

/// A rule keyed on the `<use>` (`use rect`) or on the referenced element's
/// own ancestors (`.container rect`) does not reach the instance; the
/// instance inherits `fill` from the `<use>` (WPT svg/struct
/// `use-inheritance-001`).
#[test]
fn use_instance_ignores_rules_on_the_use_and_the_original_ancestors() {
    let (_, _, pm) = render("<style>use rect { fill: red } .container rect { fill: red; stroke: red }</style>\
        <defs><g class='container'><rect id='r' width='100' height='100'/></g></defs>\
        <use href='#r' style='fill: green'/>");
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

/// Only `use rect { fill: red }` and nothing that would mask it: the
/// native SVG-sheet matching must not see the `<use>` as an ancestor either.
#[test]
fn use_descendant_rule_alone_does_not_paint_the_instance() {
    let (_, _, pm) = render("<style>use rect { fill: red }</style>\
        <defs><rect id='r' width='100' height='100'/></defs><use href='#r' fill='green'/>");
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

/// Tree-structural pseudo-classes count siblings in the instance tree: the
/// instance root is the only child of its shadow root.
#[test]
fn instance_root_is_the_first_and_only_child_of_its_tree() {
    let (_, _, pm) = render("<style>rect { fill: red } rect:only-child { fill: green }</style>\
        <defs><circle r='1'/><rect id='r' width='100' height='100'/></defs><use href='#r'/>");
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

/// The instance root is not the document element, and its own declarations
/// beat what it inherits from the `<use>`.
#[test]
fn instance_root_is_not_root_and_own_values_win() {
    let (_, _, pm) = render("<style>rect:root { opacity: 0 } rect { fill: green }</style>\
        <defs><rect id='r' width='100' height='100'/></defs><use href='#r' style='fill: red'/>");
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

/// Hit testing reads the instance styles the painter painted: a
/// `pointer-events: none` keyed on the `<use>` does not reach the instance.
#[test]
fn use_rule_does_not_change_instance_hits() {
    let (_, doc, _) = render("<style>use rect { pointer-events: none }</style>\
        <defs><rect id='r' width='100' height='100' fill='green'/></defs><use id='u' href='#r'/>");
    assert_eq!(doc.element_from_point(50.0, 50.0), doc.get_element_by_id("u"));
}

#[test]
fn svg_bounding_box_hit_uses_local_coordinates_and_orders_children_first() {
    let (_, doc, _) = render(concat!(
        "<g id='group' transform='rotate(15)' style='pointer-events:Bounding-Box'>",
        "<circle id='near' cx='12' cy='16' r='4'/><circle cx='60' cy='54' r='6'/></g>",
        "<circle id='hidden' cx='75' cy='25' r='10' fill='none' visibility='hidden'",
        " style='pointer-events:bounding-box'/>",
    ));
    let group = doc.get_element_by_id("group").unwrap();
    assert_eq!(doc.get_style_property(group, "pointer-events").as_deref(), Some("bounding-box"));
    assert_eq!(doc.computed_style_property_current(group, "pointer-events"), "bounding-box");
    let leaf = doc.get_element_by_id("near").unwrap();
    let hidden = doc.get_element_by_id("hidden").unwrap();
    assert_eq!(doc.element_from_point(25.0, 43.0), Some(group));
    assert_ne!(doc.element_from_point(35.0, 16.0), Some(group));
    assert_eq!(doc.elements_from_point(8.0, 19.0).get(..2), Some(&[leaf, group][..]));
    assert_eq!(doc.element_from_point(85.0, 35.0), Some(hidden));
    assert_ne!(doc.element_from_point(86.0, 35.0), Some(hidden));
}

#[test]
fn svg_use_bounding_box_uses_css_geometry_and_retains_nested_viewport_clip() {
    let (_, doc, _) = render(concat!(
        "<style>rect{width:12px;height:10px}</style>",
        "<defs><g id='source'><rect/><rect x='45'/></g></defs>",
        "<svg x='10' y='65' width='30' height='30' viewBox='0 0 30 30' style='overflow:hidden'>",
        "<use id='instance' href='#source' style='pointer-events:bounding-box'/></svg>",
    ));
    let host = doc.get_element_by_id("instance").unwrap();
    assert_eq!(doc.element_from_point(16.0, 70.0), Some(host));
    assert_eq!(doc.element_from_point(32.0, 70.0), Some(host));
    assert_ne!(doc.element_from_point(45.0, 70.0), Some(host));
    assert_ne!(doc.element_from_point(16.0, 76.0), Some(host));
}

#[test]
fn svg_text_bounding_box_targets_positioned_span_and_parent_gap() {
    let mut fonts = webcanvas::fonts::new_font_system();
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf");
    fonts.db_mut().load_font_file(ahem).expect("WPT Ahem");
    let mut renderer = Renderer::from_font_system(fonts);
    let html = concat!(
        "<!doctype html><style>body{margin:0} svg{display:block}",
        "text{font:10px/1 Ahem;pointer-events:bounding-box}</style>",
        "<svg width='100' height='100'><text id='text' x='10' y='20'>XX",
        "<tspan id='span' x='10' y='50'>XXX</tspan>",
        "<tspan x='80' y='80' display='none'>XX</tspan></text></svg>",
    );
    let mut doc = renderer.load_html_vp(html, 100.0, 100.0);
    let mut pixmap = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let text = doc.get_element_by_id("text").unwrap();
    let span = doc.get_element_by_id("span").unwrap();
    assert_eq!(doc.element_from_point(14.0, 16.0), Some(text));
    assert_eq!(doc.element_from_point(18.0, 47.0), Some(span));
    assert_eq!(doc.element_from_point(25.0, 32.0), Some(text));
    assert_ne!(doc.element_from_point(41.0, 34.0), Some(text));
    assert_ne!(doc.element_from_point(81.0, 77.0), Some(text));
}

#[test]
fn svg_use_hover_styles_only_the_current_instance_and_leaf() {
    let (mut renderer, mut doc, mut pixels) = render(concat!(
        "<style>rect { fill: red } rect:hover { fill: green }</style>",
        "<defs><g id='shape'><rect width='20' height='20'/>",
        "<rect x='22' width='20' height='20'/></g></defs>",
        "<use id='left' href='#shape'/><use id='right' href='#shape' x='48'/>",
    ));
    const RED: (u8, u8, u8) = (255, 0, 0);
    let ink = |pixels: &Pixmap| [10, 32, 58, 80].map(|x| rgb(pixels, x, 10));
    assert_eq!(ink(&pixels), [RED; 4]);
    for (point, expected) in [
        ((10.0, 10.0), [GREEN, RED, RED, RED]),
        ((32.0, 10.0), [RED, GREEN, RED, RED]),
        ((58.0, 10.0), [RED, RED, GREEN, RED]),
        ((96.0, 80.0), [RED; 4]),
    ] {
        doc.process_pointer_motion(point);
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(ink(&pixels), expected, "pointer at {point:?}");
    }
}

#[test]
fn svg_use_hover_hits_rect_dimensions_from_its_instance_css() {
    let (mut renderer, mut doc, mut pixels) = render(concat!(
        "<style>rect { fill: red; width: 12px; height: 12px } ",
        "rect:only-child { width: 50%; height: 30px } rect:hover { fill: green }</style>",
        "<defs><rect id='shape' width='5' height='5'/><circle r='1'/></defs>",
        "<use id='left' href='#shape'/><use id='right' href='#shape' x='55'/>",
        "<rect id='ordinary' y='60'/>",
    ));
    let left = doc.get_element_by_id("left").unwrap();
    let right = doc.get_element_by_id("right").unwrap();
    let source = doc.get_element_by_id("shape").unwrap();
    let ordinary = doc.get_element_by_id("ordinary").unwrap();
    assert_eq!(doc.element_from_point(35.0, 20.0), Some(left));
    assert_eq!(doc.element_from_point(90.0, 20.0), Some(right));
    assert_eq!(doc.element_from_point(8.0, 68.0), Some(ordinary));
    assert_ne!(doc.element_from_point(52.0, 20.0), Some(left));
    assert_ne!(doc.element_from_point(35.0, 32.0), Some(left));
    let hit = doc.pointer_hit_with_instance((35.0, 20.0), 0).unwrap();
    assert_eq!(hit.target, left);
    assert_eq!(hit.svg_use.unwrap().leaf, source);
    doc.process_pointer_motion((35.0, 20.0));
    renderer.render(&mut doc, &mut pixels, 1.0);
    assert_eq!(rgb(&pixels, 35, 20), GREEN);
    assert_eq!(rgb(&pixels, 90, 20), (255, 0, 0));
}

#[test]
fn projected_rect_uses_page_winner_over_svg_local_size() {
    let html = concat!(
        "<!doctype html><style>body{margin:0} svg{display:block}",
        "#rect{width:40px;height:30px}</style>",
        "<svg width='100' height='70'><style>rect{width:12px;height:12px}</style>",
        "<rect id='rect' width='5' height='5' fill='green'/></svg>",
    );
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 100.0, 70.0);
    let mut pixels = Pixmap::new(100, 70).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let rect = doc.get_element_by_id("rect");
    assert_eq!(rgb(&pixels, 30, 20), GREEN);
    assert_eq!(doc.element_from_point(30.0, 20.0), rect);
    assert_ne!(doc.element_from_point(41.0, 20.0), rect);
}

#[test]
fn svg_rect_css_rem_matches_paint_and_hits_under_root_zoom() {
    let html = concat!(
        "<!doctype html><style>html{zoom:2;font-size:20px} body{margin:0} svg{display:block}",
        "#source{width:1rem;height:0.5rem;fill:green}</style>",
        "<svg width='80' height='50' viewBox='0 0 80 50'>",
        "<defs><rect id='source'/></defs><use id='instance' href='#source'/></svg>",
    );
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    let mut pixels = Pixmap::new(160, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let instance = doc.get_element_by_id("instance");
    assert_eq!(rgb(&pixels, 35, 17), GREEN);
    assert_eq!(doc.element_from_point(35.0, 17.0), instance);
    assert_ne!(doc.element_from_point(45.0, 17.0), instance);
    assert_ne!(doc.element_from_point(35.0, 22.0), instance);
}

#[test]
fn svg_zero_sized_rect_has_no_ink_or_stroke_hit() {
    let (_, doc, pixels) = render(concat!(
        "<rect id='empty' x='40' width='20' height='20' fill='none' stroke='red'",
        " stroke-width='6' style='width:0;pointer-events:stroke'/>",
    ));
    assert_eq!(rgb(&pixels, 40, 15), (255, 255, 255));
    assert_ne!(doc.element_from_point(40.0, 15.0), doc.get_element_by_id("empty"));
}

#[test]
fn use_event_identity_follows_each_painted_instance_path() {
    let (_, mut doc, _) = render("<defs><rect id='leaf' width='12' height='12' fill='green'/>\
        <g id='source'><use id='nested' href='#leaf' x='3' y='4'/></g>\
        <use id='direct' href='#leaf' x='3' y='4'/></defs>\
        <use id='left' href='#source'/><use id='right' href='#source' x='30'/>\
        <use id='single' href='#direct' x='60'/>");
    let leaf = doc.get_element_by_id("leaf").unwrap();
    let source = doc.get_element_by_id("source").unwrap();
    let nested = doc.get_element_by_id("nested").unwrap();
    let mut peer_targets = Vec::new();
    for (name, x) in [("left", 8.0), ("right", 38.0), ("single", 68.0)] {
        let host = doc.get_element_by_id(name).unwrap();
        let hit = doc.pointer_hit_with_instance((x, 9.0), 0).unwrap();
        assert_eq!(hit.target, host);
        assert_eq!(doc.element_from_point(x, 9.0), Some(host));
        let hit = hit.svg_use.unwrap();
        assert_eq!(hit.leaf, leaf);
        assert_eq!(hit.steps.len(), 2);
        let route = doc.resolve_svg_use_event_path(&hit).unwrap();
        assert_eq!(doc.resolve_svg_use_event_path(&hit).unwrap(), route);
        let expected = if name == "single" {
            vec![None, doc.get_element_by_id("direct"), None, Some(leaf)]
        } else {
            vec![None, Some(source), Some(nested), None, Some(leaf)]
        };
        assert_eq!(route.iter().map(|entry| entry.corresponding).collect::<Vec<_>>(), expected);
        assert_eq!(route[0].scope_host, host);
        assert_eq!(route[0].root, route[0].id);
        assert_eq!(route[0].parent, None);
        let inner_host = route[route.len() - 3];
        let inner_root = route[route.len() - 2];
        let target = *route.last().unwrap();
        assert_eq!(inner_root.scope_host, inner_host.id);
        assert_eq!(target.root, inner_root.id);
        assert_eq!(target.parent, Some(inner_root.id));
        assert_eq!(target.outer_host, host);
        assert_ne!(target.id, leaf);
        assert_eq!(doc.svg_use_event_handle(target.id), Some(target));
        assert_eq!(doc.get_attribute(target.id, "id").as_deref(), Some("leaf"));
        assert_eq!(doc.local_name(target.id), "rect");
        assert_eq!(doc.node_name(target.id), "rect");
        assert_eq!(doc.namespace_uri(target.id).as_deref(), Some("http://www.w3.org/2000/svg"));
        assert_eq!(doc.node_type(target.id), 1);
        assert_eq!(doc.node_type(inner_root.id), 11);
        assert_eq!(doc.node_name(inner_root.id), "#document-fragment");
        assert_eq!(doc.parent_node(target.id), inner_root.id);
        assert_eq!(doc.parent_node(inner_root.id), 0);
        assert_eq!(doc.shadow_root_host(inner_root.id), Some(inner_host.id));
        assert_eq!(doc.shadow_root_mode(inner_root.id), Some(crate::types::ShadowMode::Closed));
        assert!(doc.is_connected(target.id));
        assert!(doc.is_connected(inner_root.id));
        assert_eq!(doc.get_root_node(target.id, false), inner_root.id);
        assert_eq!(doc.get_root_node(target.id, true), doc.get_root_node(host, true));
        assert!(!peer_targets.contains(&target.id));
        peer_targets.push(target.id);
    }
}

#[test]
fn use_event_identity_does_not_revive_a_replaced_reference() {
    let html = "<!doctype html><style>body{margin:0}</style><svg width='100' height='100'>\
        <defs><rect id='first' width='20' height='20'/><rect id='other' width='20' height='20'/></defs>\
        <use id='host' href='#first'/></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 100.0, 100.0);
    let host = doc.get_element_by_id("host").unwrap();
    let hit = doc.pointer_hit_with_instance((10.0, 10.0), 0).unwrap().svg_use.unwrap();
    let path = doc.resolve_svg_use_event_path(&hit).unwrap();
    let target = *path.last().unwrap();
    doc.set_attribute(host, "opacity", "0.75");
    assert_eq!(doc.resolve_svg_use_event_path(&hit).unwrap(), path);
    doc.set_attribute(host, "href", "#other");
    assert!(doc.svg_use_event_handle(target.id).is_none());
    assert!(!doc.is_connected(target.id));
    assert!(doc.resolve_svg_use_event_path(&hit).is_none());
    doc.set_attribute(host, "href", "#first");
    let replacement = *doc.resolve_svg_use_event_path(&hit).unwrap().last().unwrap();
    assert_eq!(replacement.corresponding, target.corresponding);
    assert_ne!(replacement.id, target.id);
    assert!(doc.svg_use_event_handle(target.id).is_none());
}

/// WPT `use-event-handler-no-loss-of-events` supplies an element origin for
/// the pointer. Verify the SVG client CSSOM independently of event handling.
#[test]
fn use_rect_instance_has_client_geometry_before_and_after_paint() {
    let markup = "<!doctype html><html class='reftest-wait'></html><meta charset='utf-8'>\
        <svg id='svg' xmlns='http://www.w3.org/2000/svg'>\
        <defs><rect id='target' width='100' height='100' onclick='click()' onmouseover='handleMouseOver()'/></defs>\
        <use id='use' href='#target'/></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(markup, 800.0, 600.0);
    let root = doc.get_element_by_id("svg").unwrap();
    let use_id = doc.get_element_by_id("use").unwrap();
    for painted in [false, true] {
        if painted { renderer.render(&mut doc, &mut Pixmap::new(800, 600).unwrap(), 1.0); }
        let viewport = doc.get_bounding_client_rect(root).unwrap();
        let expected = crate::types::Rect::new(viewport.x, viewport.y, 100.0, 100.0);
        assert_eq!(doc.svg_get_bbox(use_id), crate::types::Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(doc.get_client_rects(use_id), [expected]);
        for (name, offset) in [
            ("interior", 20.0), ("legacy zero-size origin", 50.0), ("lower-right boundary", 100.0),
        ] {
            let (x, y) = (expected.x + offset, expected.y + offset);
            assert_eq!(doc.element_from_point(x, y), Some(use_id), "painted={painted} {name} at ({x},{y})");
        }
        assert_ne!(doc.element_from_point(expected.x + 100.25, expected.y + 100.25), Some(use_id),
            "painted={painted} outside the instance");
    }
}

#[test]
fn use_client_bounds_compose_transforms_and_reject_missing_or_cyclic_targets() {
    use crate::types::Rect;
    let markup = "<!doctype html><body style='margin:0'>\
        <svg style='display:block' width='200' height='180' viewBox='0 0 100 90'>\
        <defs><rect id='target' x='2' y='3' width='10' height='12' transform='translate(4 5)'/></defs>\
        <g id='group' transform='translate(7 9)'>\
        <use id='instance' href='#target' x='5' y='7' width='92' height='80' transform='scale(2)'/></g>\
        <use id='missing' href='#unknown' width='50' height='50'/>\
        <use id='cycle' href='#cycle' x='10' y='10' width='50' height='50'/></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(markup, 200.0, 180.0);
    for painted in [false, true] {
        if painted { renderer.render(&mut doc, &mut Pixmap::new(200, 180).unwrap(), 1.0); }
        let id = |name| doc.get_element_by_id(name).unwrap();
        let instance = id("instance");
        assert_eq!(doc.svg_get_bbox(instance), Rect::new(11.0, 15.0, 10.0, 12.0));
        let expected = Rect::new(58.0, 78.0, 40.0, 48.0);
        assert_eq!(doc.get_client_rects(instance), [expected]);
        assert_eq!(doc.get_bounding_client_rect(id("group")), Some(expected));
        for name in ["missing", "cycle"] {
            let empty = doc.get_bounding_client_rect(id(name)).unwrap();
            assert_eq!((empty.w, empty.h), (0.0, 0.0), "{name}");
        }
    }
}

/// A `<use>` inside an instance gets its own shadow tree, inheriting from
/// its instance style, not from the original nested `<use>`: `defs g use`
/// matches the original (under `<defs>`) but not the instance, whose tree
/// is just `g > use`. (A plain `g use` would match the instance too, since
/// the cloned `g` is its ancestor in the instance tree; Chrome paints red
/// for that, as SVG 2 §5.6.2 says.)
#[test]
fn nested_use_instance_inherits_from_its_instance_use() {
    let (_, _, pm) = render("<style>defs g use { fill: red }</style>\
        <defs><rect id='r' width='100' height='100'/><g id='g'><use href='#r'/></g></defs>\
        <use href='#g' fill='green'/>");
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

fn many_uses(count: usize, symbols: usize) -> String {
    // `defs .s rect` reaches only the originals: the cloned symbol keeps its
    // class, so a bare `.s rect` would match every instance rect as well.
    let mut body = String::from("<style>defs .s rect { fill: red } rect { fill: inherit }</style><defs>");
    for s in 0..symbols {
        body += &format!("<symbol id='s{s}' class='s'><rect width='4' height='4'/><circle cx='2' cy='2' r='1'/></symbol>");
    }
    body += "</defs>";
    for i in 0..count {
        body += &format!("<use href='#s{}' x='{}' y='{}' width='4' height='4' fill='{}'/>", i % symbols,
            (i % 25) * 4, (i / 25) * 4, if i % 2 == 0 { "green" } else { "blue" });
    }
    body
}

/// Instances share one styled tree per referenced subtree and inherited
/// style: 500 `<use>`s of 20 symbols in two fill colours cascade at most 40
/// trees, and a repaint reuses them all.
#[test]
fn use_instance_trees_are_shared_and_reused() {
    let (mut renderer, mut doc, mut pm) = render(&many_uses(500, 20));
    let first = doc.use_instance_cache.trees.cascades;
    assert!(first > 0 && first <= 40, "{first} cascades");
    assert_eq!(rgb(&pm, 1, 1), GREEN);
    doc.layout_generation += 1;
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(doc.use_instance_cache.trees.cascades, first, "a repaint reuses every tree");
}

/// Measurement for the cssgaps row (run with --ignored --nocapture).
#[test]
#[ignore]
fn measure_use_instance_trees_500_uses_of_20_symbols() {
    let started = std::time::Instant::now();
    let (_, doc, _) = render(&many_uses(500, 20));
    eprintln!("500 uses of 20 symbols: {:?}, {} instance cascades", started.elapsed(),
        doc.use_instance_cache.trees.cascades);
}

/// A CSSOM rule that matches only the instance (the original `<rect>` has
/// a sibling, its instance root has none) repaints the instance: the
/// style sheet generation keys the instance trees.
#[test]
fn inserted_rule_matching_only_the_instance_repaints_it() {
    let (mut renderer, mut doc, mut pm) = render("<style>rect { fill: red }</style>\
        <defs><circle r='1'/><rect id='r' width='100' height='100'/></defs><use href='#r'/>");
    assert_eq!(rgb(&pm, 50, 50), (255, 0, 0));
    // Sheet 1 is the SVG `<style>` (sheet 0 is the page's). The CSSOM path
    // marks style dirty the way a script does; a raw `recascade()` would
    // leave the dirty-layout summary stale.
    doc.sheet_insert_rule(1, "rect:only-child { fill: green }", 0).expect("rule inserts");
    doc.update_computed_style(renderer.layout_engine());
    renderer.invalidate_display_list();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(rgb(&pm, 50, 50), GREEN);
}

/// Two `<use>`s that differ only in a non-inherited property do not share
/// a tree whose root takes that property through an explicit `inherit`:
/// the second instance's rect inherits the `<use>`'s `opacity: 0.5`, on top
/// of the `<use>`'s own group opacity (0.25 in all).
#[test]
fn explicit_inherit_of_a_reset_property_keeps_instances_apart() {
    let (_, _, pm) = render("<style>rect { opacity: inherit }</style>\
        <defs><rect id='r' width='50' height='100' fill='green'/></defs>\
        <use href='#r'/><use href='#r' x='50' style='opacity: 0.5'/>");
    assert_eq!(rgb(&pm, 25, 50), GREEN);
    let (r, g, b) = rgb(&pm, 75, 50);
    assert!(r.abs_diff(191) <= 2 && g.abs_diff(223) <= 2 && b.abs_diff(191) <= 2, "{:?}", (r, g, b));
}

/// `<use>`s that differ only in an inherited value the key's fingerprint
/// does not serialize (`paint-order`, WPT svg/painting `paint-order-001`)
/// get trees of their own: sharing compares every inherited value.
#[test]
fn uses_differing_in_paint_order_do_not_share_a_tree() {
    let (_, _, pm) = render("<defs><rect id='r' x='10' y='10' width='30' height='30' fill='green' stroke='blue' \
        stroke-width='10'/></defs><use href='#r'/><use href='#r' x='50' style='paint-order: stroke'/>");
    assert_eq!(rgb(&pm, 12, 25), (0, 0, 255));
    assert_eq!(rgb(&pm, 62, 25), GREEN);
}

/// Hit testing transforms an instance by its instance style (a rule that
/// matches only the instance moves it) and by the referenced element's own
/// `transform` attribute, as the painter does.
#[test]
fn instance_hits_follow_instance_transforms() {
    let (_, doc, pm) = render("<style>rect:only-child { transform: translate(50px, 0) }</style>\
        <defs><circle r='1'/><rect id='r' width='50' height='100' fill='green'/></defs><use id='u' href='#r'/>");
    assert_eq!(rgb(&pm, 75, 50), GREEN);
    assert_eq!(doc.element_from_point(75.0, 50.0), doc.get_element_by_id("u"));
    assert_ne!(doc.element_from_point(25.0, 50.0), doc.get_element_by_id("u"));
    let (_, doc, _) = render("<defs><rect id='r' width='50' height='100' fill='green' transform='translate(50 0)'/></defs>\
        <use id='u' href='#r'/>");
    assert_eq!(doc.element_from_point(75.0, 50.0), doc.get_element_by_id("u"));
    assert_ne!(doc.element_from_point(25.0, 50.0), doc.get_element_by_id("u"));
}

/// A `<text>` instance has an object bounding box (from its own shaping in
/// the instance style; the clone is not laid out), so `transform-box:
/// fill-box` resolves against it: `translateX(100%)` moves the glyph by its
/// own width, clear of the left edge it would otherwise touch.
#[test]
fn instance_text_has_an_object_bounding_box() {
    let (_, _, pm) = render("<style>text { transform-box: fill-box; transform: translateX(100%) }</style>\
        <defs><text id='t' x='0' y='40' font-size='40' fill='black'>H</text></defs><use href='#t'/>");
    let dark = |x: u32, y: u32| { let (r, g, b) = rgb(&pm, x, y); r < 128 && g < 128 && b < 128 };
    let left = (0..10).flat_map(|x| (12..40).map(move |y| (x, y))).filter(|&(x, y)| dark(x, y)).count();
    let all = (0..100).flat_map(|x| (0..60).map(move |y| (x, y))).filter(|&(x, y)| dark(x, y)).count();
    assert!(all > 50, "{all} glyph pixels");
    assert_eq!(left, 0, "the glyph moved by its own width");
}

/// Measurement for the cssgaps row (run with --ignored --nocapture): the
/// per-display-list-build cost of the shadow-tree pass
/// (`InstanceTrees::trees`, one whole-tree walk) against a whole rebuild
/// and paint, on real snapshots and the 500-`<use>` page.
#[test]
#[ignore]
fn measure_use_instance_tree_walk_per_build() {
    let sites = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wcdoc/agent-tools/sites/");
    let pages: Vec<(String, String)> = ["enwiki", "github", "bbc"].iter()
        .filter_map(|site| std::fs::read_to_string(format!("{sites}{site}/index.html")).ok().map(|html| (site.to_string(), html)))
        .chain([("500 uses".to_string(), format!("<!doctype html><svg width='100' height='100'>{}</svg>", many_uses(500, 20)))])
        .collect();
    for (name, html) in pages {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(&html, 1280.0, 900.0);
        let mut pm = Pixmap::new(1280, 900).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let root_font_px = doc.root_font_px();
        let started = std::time::Instant::now();
        for _ in 0..50 {
            let env = crate::svg::instance::InstanceEnv { stylesheet: &doc.stylesheet,
                viewport: [doc.viewport_w, doc.viewport_h], root_font_px, base_url: &doc.base_url };
            std::hint::black_box(doc.use_instance_cache.trees.trees(&doc.root, &env, &[]).len());
        }
        let walk = started.elapsed() / 50;
        let started = std::time::Instant::now();
        for _ in 0..5 {
            doc.layout_generation += 1;
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut pm, 1.0);
        }
        let rebuild = started.elapsed() / 5;
        eprintln!("{name}: trees() {walk:?} per build, rebuild+paint {rebuild:?} ({:.2}%)",
            walk.as_secs_f64() / rebuild.as_secs_f64() * 100.0);
    }
}

/// SVG 2 §13.3: a gradient fills `<text>` (objectBoundingBox and
/// userSpaceOnUse), in a `<use>` instance too, and strokes it alone (both
/// units; the stroke paints its own outline's coverage, mapped to the fill
/// box); the glyph painter itself draws flat colours only
/// (`paint_text_with_servers`).
#[test]
fn gradient_paint_servers_fill_and_stroke_text() {
    let grad = "<linearGradient id='g'><stop offset='0' stop-color='green'/><stop offset='1' stop-color='green'/></linearGradient>\
        <linearGradient id='u' gradientUnits='userSpaceOnUse' x2='100'><stop offset='0' stop-color='green'/>\
        <stop offset='1' stop-color='green'/></linearGradient>";
    let count = |pm: &Pixmap| (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| rgb(pm, x, y) == GREEN).count();
    for body in [
        format!("<defs>{grad}</defs><text x='0' y='60' font-size='50' fill='url(#g)'>HHHH</text>"),
        format!("<defs>{grad}</defs><text x='0' y='60' font-size='50' fill='url(#u)'>HHHH</text>"),
        format!("<defs>{grad}<text id='t' x='0' y='60' font-size='50' fill='url(#g)'>HHHH</text></defs><use href='#t'/>"),
        format!("<defs>{grad}</defs><text x='0' y='60' font-size='50' fill='none' stroke='url(#g)' stroke-width='6'>HHHH</text>"),
        format!("<defs>{grad}</defs><text x='0' y='60' font-size='50' fill='none' stroke='url(#u)' stroke-width='6'>HHHH</text>"),
    ] {
        let (_, _, pm) = render(&body);
        assert!(count(&pm) > 50, "{body}: {} green pixels", count(&pm));
    }
}
