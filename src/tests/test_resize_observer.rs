//! Resize Observer (`dom/resize_observer.rs`): the engine's observation
//! bookkeeping and the gather/broadcast steps of "update the rendering"
//! step 16, driven here as a script host would.

use crate::{Document, Renderer};
use crate::dom::resize_observer::ResizeObserverBox;

fn load(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html_vp(html, 400.0, 300.0);
    (renderer, doc)
}

fn relayout(renderer: &mut Renderer, doc: &mut Document) {
    renderer.layout_engine().layout(doc, 400.0);
}

/// One round at `depth`: the active observers' entries (observer, targets).
fn round(doc: &mut Document, depth: usize) -> Vec<(u32, Vec<u32>, usize)> {
    doc.gather_active_resize_observations(depth);
    doc.active_resize_observers().into_iter().filter_map(|observer| {
        let (entries, shallowest) = doc.broadcast_resize_observer(observer)?;
        Some((observer, entries.iter().map(|entry| entry.target).collect(), shallowest))
    }).collect()
}

/// observe → the first rendering update reports the size (last reported
/// starts at 0×0); without a change nothing is reported; a resize is.
#[test]
fn an_observation_reports_first_and_then_only_changes() {
    let (mut renderer, mut doc) = load("<div id=t style='width:50px;height:20px;padding:3px 5px;border:2px solid'></div>");
    relayout(&mut renderer, &mut doc);
    let t = doc.get_element_by_id("t").unwrap();
    assert!(doc.resize_observers.is_none(), "no observer, no state");
    let observer = doc.create_resize_observer();
    doc.resize_observer_observe(observer, t, ResizeObserverBox::ContentBox);
    doc.gather_active_resize_observations(0);
    assert!(doc.has_active_resize_observations());
    let (entries, _) = doc.broadcast_resize_observer(observer).unwrap();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.target, t);
    assert_eq!((entry.content_box_size.inline_size, entry.content_box_size.block_size), (50.0, 20.0));
    assert_eq!((entry.border_box_size.inline_size, entry.border_box_size.block_size), (64.0, 30.0));
    assert_eq!((entry.content_rect.x, entry.content_rect.y, entry.content_rect.w, entry.content_rect.h), (5.0, 3.0, 50.0, 20.0));
    assert!(round(&mut doc, 0).is_empty(), "no change, no broadcast");
    assert!(!doc.has_skipped_resize_observations());
    doc.set_attribute(t, "style", "width:70px;height:20px");
    relayout(&mut renderer, &mut doc);
    assert_eq!(round(&mut doc, 0).len(), 1, "a resize is reported");
    // A border-box observation of a box whose border box did not change.
    doc.resize_observer_observe(observer, t, ResizeObserverBox::BorderBox);
    assert_eq!(round(&mut doc, 0).len(), 1, "observe again: reported from 0x0");
    assert!(round(&mut doc, 0).is_empty());
}

/// Gathering at a depth makes only deeper targets active; shallower ones
/// are skipped (the loop error then reports them); broadcast returns the
/// shallowest depth it delivered.
#[test]
fn depth_orders_rounds_and_skips_shallower_targets() {
    let (mut renderer, mut doc) = load("<div id=a style='width:10px;height:10px'><div id=b style='width:5px;height:5px'></div></div>");
    relayout(&mut renderer, &mut doc);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    let outer = doc.create_resize_observer();
    let inner = doc.create_resize_observer();
    doc.resize_observer_observe(outer, a, ResizeObserverBox::ContentBox);
    doc.resize_observer_observe(inner, b, ResizeObserverBox::ContentBox);
    let first = round(&mut doc, 0);
    assert_eq!(first.iter().map(|(o, t, _)| (*o, t.clone())).collect::<Vec<_>>(), vec![(outer, vec![a]), (inner, vec![b])],
        "creation order");
    assert!(first[0].2 < first[1].2, "a is shallower than b");
    // Both change; gathering below a's depth delivers only b, a is skipped.
    doc.set_attribute(a, "style", "width:20px;height:10px");
    doc.set_attribute(b, "style", "width:6px;height:5px");
    relayout(&mut renderer, &mut doc);
    let depth_a = first[0].2;
    let deeper = round(&mut doc, depth_a);
    assert_eq!(deeper.iter().map(|(o, _, _)| *o).collect::<Vec<_>>(), vec![inner]);
    doc.gather_active_resize_observations(depth_a);
    assert!(!doc.has_active_resize_observations());
    assert!(doc.has_skipped_resize_observations(), "a's change is left undelivered");
}

/// unobserve and disconnect end the observations.
#[test]
fn unobserve_and_disconnect_stop_reports() {
    let (mut renderer, mut doc) = load("<div id=a style='width:10px;height:10px'></div><div id=b style='width:10px;height:10px'></div>");
    relayout(&mut renderer, &mut doc);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    let observer = doc.create_resize_observer();
    doc.resize_observer_observe(observer, a, ResizeObserverBox::ContentBox);
    doc.resize_observer_observe(observer, b, ResizeObserverBox::ContentBox);
    doc.resize_observer_unobserve(observer, a);
    assert_eq!(round(&mut doc, 0), vec![(observer, vec![b], round_depth(&doc, b))]);
    doc.resize_observer_observe(observer, a, ResizeObserverBox::ContentBox);
    doc.resize_observer_disconnect(observer);
    assert!(round(&mut doc, 0).is_empty());
    doc.gather_active_resize_observations(0);
    assert!(!doc.has_skipped_resize_observations());
}

fn round_depth(doc: &Document, target: u32) -> usize {
    let mut depth = 0;
    let mut current = target;
    while doc.parent_node(current) != 0 && !crate::dom::events::is_document_target(doc.parent_node(current)) {
        current = doc.parent_node(current);
        depth += 1;
    }
    depth
}
