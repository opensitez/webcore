//! The document `Selection` (Selection API). Expected values are Chrome 155
//! on the same markup.
use crate::Renderer;
use crate::dom::HtmlEventType;
use crate::types::*;

fn load(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(html, 400.0);
    (renderer, doc)
}

fn text_of(doc: &Document, id: &str) -> u32 {
    let element = doc.get_element_by_id(id).unwrap();
    doc.child_nodes(element)[0]
}

#[test]
fn an_empty_selection_reports_none() {
    let (_, mut doc) = load("<div id=t>hello world</div>");
    assert_eq!(doc.selection_range_count(), 0);
    assert_eq!(doc.selection_type(), "None");
    assert_eq!(doc.selection_api_direction(), "none");
    assert!(doc.selection_is_collapsed());
    assert_eq!(doc.selection_anchor(), None);
}

#[test]
fn collapse_extend_and_set_base_and_extent_keep_anchor_focus_and_direction() {
    let (_, mut doc) = load("<!doctype html><div id=t>hello world</div>");
    let t = text_of(&doc, "t");
    assert!(doc.selection_collapse(t, 2));
    assert_eq!((doc.selection_type(), doc.selection_api_direction()), ("Caret", "none"));
    assert_eq!(doc.selection_anchor(), Some((t, 2)));
    assert!(doc.selection_extend(t, 0));
    assert_eq!((doc.selection_type(), doc.selection_api_direction()), ("Range", "backward"));
    assert_eq!((doc.selection_anchor(), doc.selection_focus()), (Some((t, 2)), Some((t, 0))));
    assert_eq!(doc.selection_to_string(), "he");

    assert!(doc.selection_set_base_and_extent(t, 5, t, 0));
    assert_eq!(doc.selection_api_direction(), "backward");
    assert_eq!((doc.selection_anchor(), doc.selection_focus()), (Some((t, 5)), Some((t, 0))));
    let range = doc.selection_get_range_at(0).unwrap();
    assert_eq!(doc.range_start_offset(range), Some(0));
    assert_eq!(doc.selection_get_range_at(1), None, "IndexSizeError");
    // The editor paints the same text.
    let owner = doc.get_element_by_id("t").unwrap();
    assert_eq!(doc.editor.caret_box, Some(owner));
    assert_eq!(doc.editor.sel_args(), (Some(0), Some(5)));
}

#[test]
fn invalid_arguments_report_their_exceptions() {
    let (_, mut doc) = load("<!doctype html><div id=t>hello</div>");
    let t = text_of(&doc, "t");
    assert!(!doc.selection_collapse(t, 99), "IndexSizeError");
    let doctype = doc.child_nodes(doc.document_node())[0];
    assert_eq!(doc.node_type(doctype), 10);
    assert!(!doc.selection_collapse(doctype, 0), "InvalidNodeTypeError");
    assert!(!doc.selection_extend(t, 1), "InvalidStateError with no range");
    assert!(!doc.selection_collapse_to_start(), "InvalidStateError");
    let other = doc.create_range();
    assert!(!doc.selection_remove_range(other), "NotFoundError");
    assert!(doc.selection_collapse(t, 1));
    assert!(doc.selection_collapse(0, 0));
    assert_eq!(doc.selection_range_count(), 0, "collapse(null) empties");
}

#[test]
fn add_range_shares_the_live_range_and_ignores_a_second_one() {
    let (_, mut doc) = load("<div id=t>hello world</div>");
    let t = text_of(&doc, "t");
    let range = doc.create_range();
    assert!(doc.range_set_start(range, t, 1));
    assert!(doc.range_set_end(range, t, 3));
    doc.selection_add_range(range);
    assert_eq!(doc.selection_range_count(), 1);
    assert_eq!(doc.selection_get_range_at(0), Some(range));
    assert_eq!(doc.selection_api_direction(), "none");
    assert_eq!(doc.selection_to_string(), "el");
    // The selection is that range: changing it changes the selection.
    assert!(doc.range_set_end(range, t, 4));
    assert_eq!(doc.selection_to_string(), "ell");

    let second = doc.create_range();
    assert!(doc.range_set_start(second, t, 0));
    doc.selection_add_range(second);
    assert_eq!(doc.selection_get_range_at(0), Some(range), "a second addRange is ignored");
    assert!(doc.selection_remove_range(range));
    assert_eq!(doc.selection_range_count(), 0);
}

#[test]
fn contains_node_and_select_all_children() {
    let (_, mut doc) = load("<div id=t>hello world</div><p id=a>one</p><p id=b>two</p>");
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    let (ta, tb, t) = (text_of(&doc, "a"), text_of(&doc, "b"), text_of(&doc, "t"));
    assert!(doc.selection_set_base_and_extent(ta, 1, tb, 2));
    assert!(!doc.selection_contains_node(a, false));
    assert!(doc.selection_contains_node(a, true));
    assert!(!doc.selection_contains_node(t, true));
    // A selection across boxes paints in each box.
    let segments = doc.editor.selection_segments(&doc.root);
    assert_eq!(segments, vec![(a, 1, 3), (b, 0, 2)]);

    assert!(doc.selection_select_all_children(a));
    assert_eq!(doc.selection_api_direction(), "forward");
    assert_eq!(doc.selection_to_string(), "one");
    assert!(doc.selection_contains_node(ta, false));
}

#[test]
fn boundaries_map_through_white_space_runs() {
    // The editor's offsets index the owner's flat text, which keeps the
    // source white space ("a   bold   c"): the point before `c` in the last
    // text node is offset 11, and before `<b>` is offset 4.
    let (_, mut doc) = load("<div id=w>a   <b>bold</b>   c</div>");
    let w = doc.get_element_by_id("w").unwrap();
    let flat = crate::layout::inline_layout::collect_flat_text(doc.get_node(w).unwrap());
    let last = *doc.child_nodes(w).last().unwrap();
    assert!(doc.selection_collapse(last, 3));
    assert_eq!((doc.editor.caret_box, doc.editor.caret_local), (Some(w), flat.rfind('c').unwrap()));
    assert!(doc.selection_collapse(w, 1));
    assert_eq!(doc.editor.caret_local, flat.find('b').unwrap());
    // And back: the editor offset reads as the text node boundary.
    doc.editor.caret_local = flat.rfind('c').unwrap();
    doc.editor.sel_anchor = doc.editor.caret_local;
    doc.editor.sel_start = doc.editor.caret_local;
    doc.editor.sel_end = doc.editor.caret_local;
    assert_eq!(doc.selection_anchor(), Some((last, 3)));
}

#[test]
fn a_mouse_selection_reads_back_as_dom_boundary_points() {
    let (_, mut doc) = load("<style>body{margin:0;font:16px/20px sans-serif}</style>\
        <div id=p>alpha beta gamma</div>");
    let p = doc.get_element_by_id("p").unwrap();
    let t = doc.child_nodes(p)[0];
    let line = doc.get_node(p).unwrap().layout.line_cache[0].clone();
    let flat = crate::layout::inline_layout::collect_flat_text(doc.get_node(p).unwrap());
    let runs = doc.get_node(p).unwrap().layout.inline_runs.clone();
    let beta = flat.find("beta").unwrap();
    let x = crate::layout::hit_test::get_caret_x(&flat, &runs, &line, beta + 1) + line.text_x_offset;
    let point = (x + 0.5, line.y + line.height / 2.0);
    for _ in 0..2 {
        doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseDown, point, 0);
        doc.editor.handle_mouse_event(&doc.root, HtmlEventType::MouseUp, point, 0);
    }
    assert_eq!(doc.selection_to_string(), "beta");
    assert_eq!((doc.selection_anchor(), doc.selection_focus()), (Some((t, 6)), Some((t, 10))));
    assert_eq!(doc.selection_type(), "Range");
}

#[test]
fn script_selection_paints_with_the_selection_style() {
    let (mut renderer, mut doc) = load(r#"<style>
           body { margin: 0; background: white; }
           #text { font: 20px/24px sans-serif; color: black; }
           #text::selection { background-color: rgb(255, 0, 0); color: white; }
           </style>
           <div id="text">hello world</div>"#);
    let text = doc.get_element_by_id("text").unwrap();
    let t = doc.child_nodes(text)[0];
    assert!(doc.selection_set_base_and_extent(t, 0, t, 5));
    doc.editor.caret_visible = false;
    let line = doc.get_box_by_id(text).unwrap().layout.line_cache.first().unwrap().clone();
    let x = (line.x + line.char_x.get(2).copied().unwrap_or(20.0)).round() as u32;
    let y = (line.y + line.height / 2.0).round() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(240, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let pixel = pixmap.pixel(x, y).unwrap();
    assert!(pixel.alpha() > 0 && pixel.red() > 200 && pixel.green() < 80 && pixel.blue() < 80,
        "{pixel:?}");
}

#[test]
fn delete_from_document_removes_the_selected_text() {
    let (_, mut doc) = load("<div id=t>hello world</div>");
    let t = text_of(&doc, "t");
    assert!(doc.selection_set_base_and_extent(t, 0, t, 6));
    doc.selection_delete_from_document();
    assert_eq!(doc.text_content(doc.get_element_by_id("t").unwrap()), "world");
    assert!(doc.selection_is_collapsed());
}
