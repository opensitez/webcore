//! `template.content` as a real DocumentFragment (HTML §4.12.3, parsing
//! §13.2.6.1 "appropriate place for inserting a node"): the parsed children
//! of a `<template>` are its content, never its children.

use crate::types::Document;

fn doc(html: &str) -> Document {
    crate::parse_html(html)
}

fn id(doc: &Document, selector: &str) -> u32 {
    doc.query_selector(selector).unwrap_or_else(|| panic!("{selector} in the document"))
}

fn tags(doc: &Document, ids: &[u32]) -> Vec<String> {
    ids.iter().map(|id| doc.tag_name(*id).unwrap_or("#").to_string()).collect()
}

#[test]
fn document_queries_do_not_see_template_contents() {
    let mut doc = doc("<body><template id=t><p class=x>one</p><span class=x>two</span></template><p class=x>out</p>");
    let template = id(&doc, "#t");
    // Only the paragraph outside the template.
    assert_eq!(doc.query_selector_all(".x").len(), 1);
    assert!(doc.query_selector("span").is_none());
    assert!(doc.child_nodes(template).is_empty(), "a template has no children");
    assert_eq!(doc.text_content(template), "");
    let content = doc.template_content(template);
    assert_ne!(content, 0);
    assert_eq!(doc.node_type(content), 11, "content is a DocumentFragment");
    assert_eq!(doc.template_content(template), content, "the same fragment every time");
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["p", "span"]);
    assert_eq!(doc.query_selector_all_within(content, ".x").len(), 2);
    assert_eq!(doc.parent_node(doc.child_nodes(content)[0]), content);
    assert!(!doc.is_connected(doc.child_nodes(content)[0]));
}

#[test]
fn template_in_head_keeps_its_content_out_of_the_tree() {
    let mut doc = doc("<head><template id=t><style>p{color:red}</style><b>x</b></template></head><body><p>y</p>");
    let template = id(&doc, "#t");
    assert!(doc.query_selector("b").is_none());
    let content = doc.template_content(template);
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["style", "b"]);
}

#[test]
fn a_cloned_template_has_its_own_content() {
    let mut doc = doc("<template id=t><p>a</p></template>");
    let template = id(&doc, "#t");
    let deep = doc.clone_node(template, true);
    let shallow = doc.clone_node(template, false);
    let source = doc.template_content(template);
    let copy = doc.template_content(deep);
    assert_ne!(source, copy);
    assert_eq!(tags(&doc, &doc.child_nodes(copy)), ["p"]);
    assert_ne!(doc.child_nodes(copy)[0], doc.child_nodes(source)[0]);
    // A shallow clone copies no content (the cloning steps run only with
    // the clone-children flag).
    let empty = doc.template_content(shallow);
    assert!(doc.child_nodes(empty).is_empty());
    // Changing one content leaves the other alone.
    let p = doc.child_nodes(copy)[0];
    doc.remove_child(p);
    assert_eq!(doc.child_nodes(source).len(), 1);
}

#[test]
fn cloned_content_appended_to_the_document_is_live_and_rendered() {
    let mut doc = doc("<template id=t><p id=inner>a</p></template><div id=host></div>");
    let template = id(&doc, "#t");
    let host = id(&doc, "#host");
    let content = doc.template_content(template);
    let fragment = doc.clone_node(content, true);
    assert_eq!(doc.node_type(fragment), 11, "a fragment clones as a fragment");
    doc.append_child(host, fragment);
    let inner = doc.query_selector_all("#inner");
    assert_eq!(inner.len(), 1, "the clone's paragraph is in the document");
    assert_eq!(doc.parent_node(inner[0]), host);
    assert_eq!(doc.child_nodes(content).len(), 1, "the content itself is untouched");
}

#[test]
fn cloned_content_appended_to_a_shadow_root_renders() {
    let mut doc = doc("<template id=t><span id=s>shadow text</span></template><div id=host></div>");
    let template = id(&doc, "#t");
    let host = id(&doc, "#host");
    let root = doc.attach_shadow(host, crate::types::ShadowMode::Open).expect("a shadow root");
    let content = doc.template_content(template);
    let fragment = doc.clone_node(content, true);
    doc.append_child(root, fragment);
    assert_eq!(doc.shadow_children(host).len(), 1);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    assert!(list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::Text { text, .. } if text.contains("shadow"))));
}

#[test]
fn declarative_shadow_dom_still_attaches_and_a_second_template_is_ordinary() {
    let mut doc = doc("<div id=host><template shadowrootmode=open><b>first</b></template>\
        <template id=second shadowrootmode=open><i>second</i></template></div>\
        <ol id=bad><template id=third shadowrootmode=open><u>x</u></template></ol>");
    let host = id(&doc, "#host");
    assert!(doc.has_shadow_root(host));
    assert_eq!(tags(&doc, &doc.shadow_children(host)), ["b"]);
    // The second template is not a declarative shadow root: an ordinary
    // template, kept in the light tree with its content.
    let second = id(&doc, "#second");
    assert_eq!(doc.parent_node(second), host);
    let content = doc.template_content(second);
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["i"]);
    // `<ol>` cannot host a shadow root.
    let bad = id(&doc, "#bad");
    assert!(!doc.has_shadow_root(bad));
    let third = id(&doc, "#third");
    let content = doc.template_content(third);
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["u"]);
}

#[test]
fn nested_templates_each_hold_their_own_content() {
    let mut doc = doc("<template id=outer><div><template id=inner><p>deep</p></template></div></template>");
    let outer = id(&doc, "#outer");
    let outer_content = doc.template_content(outer);
    assert!(doc.query_selector_within(outer_content, "p").is_none(), "the inner content is not in the outer one");
    let inner = doc.query_selector_within(outer_content, "#inner").expect("the inner template");
    let inner_content = doc.template_content(inner);
    assert_eq!(tags(&doc, &doc.child_nodes(inner_content)), ["p"]);
    // A deep clone of the outer template copies the inner content too.
    let copy = doc.clone_node(outer, true);
    let copy_content = doc.template_content(copy);
    let inner_copy = doc.query_selector_within(copy_content, "#inner").expect("the copied inner template");
    assert_ne!(inner_copy, inner);
    let inner_copy_content = doc.template_content(inner_copy);
    assert_eq!(tags(&doc, &doc.child_nodes(inner_copy_content)), ["p"]);
}

#[test]
fn template_inside_a_table_stays_there_and_its_rows_are_not_grouped() {
    let mut doc = doc("<table id=t><template id=tpl><tr><td>cell</td></tr></template><tr><td>live</td></tr></table>");
    let template = id(&doc, "#tpl");
    let table = id(&doc, "#t");
    // Not foster-parented out of the table.
    assert_eq!(doc.parent_node(template), table);
    let content = doc.template_content(template);
    // The content starts with the row: table normalization never reaches it.
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["tr"]);
    assert_eq!(doc.query_selector_all("td").len(), 1, "only the live cell is in the document");
}

#[test]
fn template_inner_html_round_trips_through_its_content() {
    let mut doc = doc("<div id=wrap><template id=t><p>a</p><!--c--></template></div>");
    let template = id(&doc, "#t");
    let wrap = id(&doc, "#wrap");
    assert_eq!(doc.inner_html(template), "<p>a</p><!--c-->");
    assert_eq!(doc.inner_html(wrap), "<template id=\"t\"><p>a</p><!--c--></template>");
    doc.set_inner_html(template, "<b>new</b><template id=nested><i>n</i></template>");
    assert!(doc.child_nodes(template).is_empty(), "innerHTML on a template fills its content");
    assert!(doc.query_selector("b").is_none());
    assert_eq!(doc.inner_html(template), "<b>new</b><template id=\"nested\"><i>n</i></template>");
    // Markup with a template, set on an ordinary element, keeps that
    // template's content.
    doc.set_inner_html(wrap, "<template id=fresh><em>e</em></template>");
    let fresh = id(&doc, "#fresh");
    assert!(doc.query_selector("em").is_none());
    let content = doc.template_content(fresh);
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["em"]);
    assert_eq!(doc.outer_html(fresh), "<template id=\"fresh\"><em>e</em></template>");
}

#[test]
fn shadow_inner_html_keeps_template_contents() {
    let mut doc = doc("<div id=host></div>");
    let host = id(&doc, "#host");
    doc.attach_shadow(host, crate::types::ShadowMode::Open).expect("a shadow root");
    assert!(doc.set_shadow_inner_html(host, "<template id=t><p>p</p></template><span>s</span>"));
    let template = doc.shadow_children(host)[0];
    assert_eq!(doc.tag_name(template), Some("template"));
    let content = doc.template_content(template);
    assert_eq!(tags(&doc, &doc.child_nodes(content)), ["p"]);
}

#[test]
fn a_style_in_template_content_is_not_a_document_sheet() {
    let doc = doc("<template><div><style>p{color:rgb(255,0,0)}</style></div></template><p id=p>x</p>");
    assert!(doc.document_stylesheets.is_empty());
}

#[test]
fn an_image_in_template_content_is_not_fetched_until_cloned_into_the_document() {
    use std::sync::{Arc, Mutex};
    let mut doc = crate::html::parse_html_with_base(
        "<template id=t><img src='pic.png'></template><div id=host></div>", "https://example.test/");
    let requested = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = requested.clone();
    let loader: Arc<dyn Fn(&str) -> Option<crate::html::DecodedImage> + Send + Sync> =
        Arc::new(move |url: &str| { seen.lock().unwrap().push(url.to_string()); None });
    let wait = |doc: &mut Document| {
        for _ in 0..1000 {
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            if !doc.poll_pending_images() && idle { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    crate::restart_async_image_fetches_with_loader(&mut doc, loader.clone());
    wait(&mut doc);
    assert!(requested.lock().unwrap().is_empty(), "inert content loads nothing");
    let template = id(&doc, "#t");
    let host = id(&doc, "#host");
    let content = doc.template_content(template);
    let fragment = doc.clone_node(content, true);
    doc.append_child(host, fragment);
    crate::restart_async_image_fetches_with_loader(&mut doc, loader);
    wait(&mut doc);
    assert!(requested.lock().unwrap().iter().any(|url| url.ends_with("pic.png")),
        "the clone in the document is fetched: {:?}", requested.lock().unwrap());
}

#[test]
fn streamed_template_children_go_to_its_content() {
    let mut frame = crate::EngineFrame::empty(320.0, 240.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(b"<html><body><div id=host><template shadowrootmode=open><b>shadow</b></template></div>\
        <template id=t><p class=x>in</p><div><style>p{color:red}</style><img src=pic.png></div></template>\
        <p class=x>out</p></body></html>");
    frame.finish_loading();
    let doc = &mut frame.doc;
    assert_eq!(doc.query_selector_all(".x").len(), 1, "content is not in the document");
    assert!(doc.query_selector("img").is_none());
    let template = id(doc, "#t");
    assert!(doc.child_nodes(template).is_empty());
    let content = doc.template_content(template);
    assert_eq!(tags(doc, &doc.child_nodes(content)), ["p", "div"]);
    assert!(doc.document_stylesheets.is_empty(), "a style in template content is inert");
    let host = id(doc, "#host");
    assert!(doc.has_shadow_root(host), "a streamed declarative shadow root still attaches");
}

/// The row's invariant: after any tree builder, no HTML `<template>` in the
/// document (or a shadow tree) holds children; they are all content.
#[test]
fn no_builder_leaves_children_on_a_template() {
    fn assert_empty_templates(node: &crate::types::WebCore, source: &str) {
        if crate::dom::template::is_html_template(node) {
            assert!(node.children.is_empty(), "a template kept children for {source}");
        }
        if let Some(sr) = node.shadow_root.as_deref() {
            sr.children.iter().for_each(|child| assert_empty_templates(child, source));
        }
        node.children.iter().for_each(|child| assert_empty_templates(child, source));
    }
    let markups = [
        "<p>a</p><template shadowrootmode=open><b id=x></b></template>",
        "<template shadowrootmode=open><b id=x></b></template>",
        "<div><template shadowrootmode=open><b id=x></b></template><template shadowrootmode=open><b id=x></b></template></div>",
        "<ol><template shadowrootmode=open><b id=x></b></template></ol>",
        "<table><template><tr><td id=x></td></tr></template></table>",
        "<head><template><b id=x></b></template></head>",
        "<template><template shadowrootmode=open><b id=x></b></template></template>",
    ];
    for markup in markups {
        let mut doc = crate::parse_html(markup);
        assert_empty_templates(&doc.root, markup);
        let shadow_dsd = markup.starts_with("<div>");
        if !shadow_dsd {
            assert!(doc.query_selector("#x").is_none(), "{markup}: content is not in the document");
        }
        let host = doc.query_selector("body").unwrap();
        let div = doc.create_element("div");
        doc.append_child(host, div);
        doc.set_inner_html(div, markup);
        assert_empty_templates(&doc.root, markup);
        let shadow_host = doc.create_element("div");
        doc.append_child(host, shadow_host);
        doc.attach_shadow(shadow_host, crate::types::ShadowMode::Open).unwrap();
        doc.set_shadow_inner_html(shadow_host, markup);
        assert_empty_templates(&doc.root, markup);
    }
}
