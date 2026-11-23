use super::*;
use std::sync::{Arc, Mutex};

fn block_owning_inline(tag: &str, id: u32) -> WebCore {
    let mut node = WebCore::new(tag);
    node.node_id = id;
    node.cascade_dirty = false;
    Arc::make_mut(&mut node.style).box_.display = Display::Inline;
    let mut block = WebCore::new("div");
    block.node_id = id + 1;
    block.cascade_dirty = false;
    Arc::make_mut(&mut block.style).box_.display = Display::Block;
    node.children.push(block);
    node.layout.content_rect = Rect::new(0.0, 0.0, 300.0, 30.0);
    node.layout.padding_rect = node.layout.content_rect;
    node.layout.border_rect = node.layout.content_rect;
    node.layout.margin_rect = node.layout.content_rect;
    node.layout.layout_dirty = true;
    node
}

#[test]
fn unchanged_overfull_atomic_reuses_its_existing_width_measurement() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let mut engine = LayoutEngine::new();
    engine.component_registry.register("existing-probe", Arc::new(move |_, width| {
        recorded.lock().unwrap().push(width);
        (width + 20.0, 24.0)
    }), Arc::new(|_, _, _, _, _, _, _| {}));
    let mut root = WebCore::new("div");
    let mut child = block_owning_inline("existing-probe", 2);
    engine.layout_box(&mut child, &Constraints::new(100.0, 0.0, 0.0, 16.0, 16.0));
    assert_eq!(child.layout.border_rect.w, 120.0);
    assert_eq!(child.layout.last_containing_width, 100.0);
    assert!(!child.layout.layout_dirty);
    assert_eq!(child.layout.baseline, child.layout.margin_rect.bottom());
    engine.layout_box(&mut child, &Constraints::new(100.0, 13.0, 40.0, 16.0, 16.0));
    assert_eq!((child.layout.margin_rect.x, child.layout.margin_rect.y), (13.0, 40.0));
    assert_eq!(child.layout.baseline - child.layout.margin_rect.y, 24.0);
    root.children.push(child);
    let items = [InlineItem {
        kind: InlineItemKind::Atomic { path: vec![0], display: Display::Inline },
        advance: 120.0, height: 24.0, ascent: 24.0, descent: 0.0,
        is_space: false, breakable: true, break_after: true,
        hang_at_line_end: false, inline_box_end: false, emergency_break: EmergencyBreak::None, edge_trim: Default::default(),
    }];
    let mut preparation = LinePreparation::new(&engine, &root, &items, 16.0, 16.0, 100.0, true);
    let config = LineConfig { continuations: None, source_end: items.len(),
        content_x: 0.0, content_width: 100.0, font_px: 16.0, root_font_px: 16.0,
        text_indent: 0.0, is_rtl: false, allows_wrap: true, strut: (16.0, 4.0), strut_content: (16.0, 4.0), text_fit: None };
    let mut state = StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true };
    let mut floats = FloatContext::default();
    let mut scratch = StepScratch::default();
    let StepOutcome::Line(line) = preparation.step(&engine, &root, &items, config,
        &mut state, Some(&mut floats), LineConstraint::Auto, &mut scratch,
        &mut InlineOwnerMetricsCache::new()).unwrap()
    else { panic!("an unbreakable atomic still forms a line"); };
    assert_eq!((line.content_width, line.align_width), (120.0, 100.0));
    assert_eq!(*calls.lock().unwrap(), vec![100.0]);
    assert!(preparation.sources.is_empty());
    assert!(preparation.variants.is_empty());
    assert!(preparation.prepare_private(&engine, &root, &items, 0, 60.0, config).is_some());
    assert_eq!(preparation.prepared[0].atomic.as_ref().unwrap().variants[0].metrics.advance, 80.0);
    assert_eq!(*calls.lock().unwrap(), vec![100.0, 60.0]);
    assert!(preparation.prepare_private(&engine, &root, &items, 0, 60.0, config).is_some());
    assert_eq!(*calls.lock().unwrap(), vec![100.0, 60.0], "the new width is also cached");
    preparation.release_consumed(line.start, line.end);
    assert!(preparation.sources.is_empty());
    assert!(preparation.variants.is_empty());
    assert!(preparation.prepared[0].atomic.as_ref().unwrap().variants.is_empty());
}

fn shadow_block_owning_inline(id: u32) -> WebCore {
    let mut node = block_owning_inline("span", id);
    Arc::make_mut(&mut node.children[0].style).box_.height = crate::types::CssLength::Px(24.0);
    node.shadow_root = Some(Box::new(crate::types::ShadowRoot {
        children: std::mem::take(&mut node.children),
        stylesheet: crate::css::Stylesheet::default(),
        document_stylesheets: Vec::new(),
        style_scope_roots: Vec::new(),
        mode: crate::types::ShadowMode::Open,
        node_id: id + 2,
        delegates_focus: false,
        slot_assignment: crate::types::SlotAssignment::Named,
        clonable: false,
        serializable: false,
        adopted_stylesheets: Vec::new(),
        slot_own_children: Vec::new(),
        manual_slots: Vec::new(),
    }));
    node
}

#[test]
fn rejected_later_shadow_source_retains_earlier_private_geometry_for_live_step() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let mut engine = LayoutEngine::new();
    engine.component_registry.register("reuse-probe", Arc::new(move |_, width| {
        recorded.lock().unwrap().push(width);
        (width * 0.5, 17.0)
    }), Arc::new(|_, _, _, _, _, _, _| {}));

    let mut root = WebCore::new("div");
    root.node_id = 1;
    root.children.push(block_owning_inline("reuse-probe", 2));
    root.children.push(shadow_block_owning_inline(4));
    assert!(has_in_flow_block_children(&root.children[1]));

    let items: Vec<_> = (0..2).map(|index| InlineItem {
        kind: InlineItemKind::Atomic { path: vec![index], display: Display::Inline },
        advance: 300.0, height: 30.0, ascent: 30.0, descent: 0.0,
        is_space: false, breakable: true, break_after: true,
        hang_at_line_end: false, inline_box_end: false,
        emergency_break: EmergencyBreak::None, edge_trim: Default::default(),
    }).collect();
    let config = LineConfig { continuations: None, source_end: items.len(),
        content_x: 0.0, content_width: 180.0, font_px: 16.0, root_font_px: 16.0,
        text_indent: 0.0, is_rtl: false, allows_wrap: true, strut: (16.0, 4.0), strut_content: (16.0, 4.0), text_fit: None };
    let mut preparation = LinePreparation::new(&engine, &root, &items,
        16.0, 16.0, 180.0, true);

    assert!(preparation.prepare_private(&engine, &root, &items, 0, 180.0, config).is_some());
    assert_eq!(*calls.lock().unwrap(), vec![180.0], "a real private callback must run");
    assert_eq!(root.children[0].layout.border_rect.w, 300.0);
    assert_eq!(root.children[0].component_width, 0.0);
    assert!(matches!(InlineVariantSource::capture(&engine, &root.children[1]),
        Err(crate::layout::preparation::InlineVariantRejection::UnsupportedTree)));
    assert!(preparation.prepare_private(&engine, &root, &items, 1, 180.0, config).is_none());

    preparation.prune_private(&root, &items);
    assert!(preparation.sources.contains_key(&0));
    assert!(preparation.variants.contains_key(&(0, 180.0f32.to_bits())));
    let mut floats = FloatContext { floats: Vec::new(), origin_x: 0.0, origin_y: 0.0 };
    let mut state = StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true };
    let mut scratch = StepScratch::default();
    let outcome = preparation.step(&engine, &root, &items, config, &mut state,
        Some(&mut floats), LineConstraint::Auto, &mut scratch,
        &mut InlineOwnerMetricsCache::new()).expect("cached measurement must satisfy the live step");
    let StepOutcome::Line(line) = outcome else { panic!("expected a nonempty line"); };
    assert_eq!((line.start, line.end, state.item_index), (0, 1, 1));
    assert_eq!(line.content_width, 90.0);
    assert_eq!(scratch.atomic_uses, vec![(0, 180.0)]);
    assert_eq!(root.children[0].layout.border_rect.w, 300.0,
        "stepping must not publish the cached subtree");

    assert!(preparation.publish_line(&mut root, &items, &scratch));
    let accepted = &root.children[0];
    assert_eq!((accepted.layout.border_rect.w, accepted.layout.border_rect.h), (90.0, 17.0));
    assert_eq!((accepted.layout.margin_rect.w, accepted.layout.margin_rect.h), (90.0, 17.0));
    assert_eq!((accepted.component_width, accepted.component_height), (90.0, 17.0));
    assert_eq!(accepted.children[0].node_id, 3);
    assert_eq!(root.children[1].layout.border_rect.w, 300.0);
    assert!(root.children[1].shadow_root.is_some());
    assert_eq!(items[0].advance, 300.0, "the original item metrics remain immutable");
    assert_eq!(*calls.lock().unwrap(), vec![180.0],
        "fallback must publish retained geometry without repeating host measurement");
}

#[test]
fn unsupported_shadow_live_geometry_is_restored_when_available_width_changes() {
    let engine = LayoutEngine::new();
    let mut root = WebCore::new("div");
    root.node_id = 1;
    root.children.push(shadow_block_owning_inline(2));
    assert!(root.children[0].children.is_empty());
    assert!(has_in_flow_block_children(&root.children[0]));
    let items = vec![InlineItem {
        kind: InlineItemKind::Atomic { path: vec![0], display: Display::Inline },
        advance: 300.0, height: 24.0, ascent: 24.0, descent: 0.0,
        is_space: false, breakable: true, break_after: true,
        hang_at_line_end: false, inline_box_end: false,
        emergency_break: EmergencyBreak::None, edge_trim: Default::default(),
    }];
    let narrow = LineConfig { continuations: None, source_end: items.len(),
        content_x: 0.0, content_width: 180.0, font_px: 16.0, root_font_px: 16.0,
        text_indent: 0.0, is_rtl: false, allows_wrap: true, strut: (16.0, 4.0), strut_content: (16.0, 4.0), text_fit: None };
    let mut preparation = LinePreparation::new(&engine, &root, &items,
        16.0, 16.0, 300.0, true);
    assert!(preparation.prepared[0].atomic.is_some());
    preparation.prepare_live(&engine, &mut root, &items, 0, 180.0, narrow);
    assert!(preparation.sources.is_empty(), "shadow layout must take the live fallback");
    assert_eq!(root.children[0].layout.border_rect.w, 180.0);
    let shadow = root.children[0].shadow_root.as_ref().unwrap();
    assert_eq!((shadow.children[0].layout.border_rect.w,
        shadow.children[0].layout.border_rect.h), (180.0, 24.0));

    let wide = LineConfig { content_width: 300.0, ..narrow };
    let mut floats = FloatContext { floats: Vec::new(), origin_x: 0.0, origin_y: 0.0 };
    let mut state = StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true };
    let mut scratch = StepScratch::default();
    let mut owners = InlineOwnerMetricsCache::new();
    assert_eq!(preparation.step(&engine, &root, &items, wide, &mut state,
        Some(&mut floats), LineConstraint::Auto, &mut scratch, &mut owners).unwrap_err(),
        StepError::NeedsAtomicMeasurement { index: 0, available: 300.0 });
    assert_eq!((state.item_index, state.cursor_y, state.is_first_line), (0, 0.0, true));
    assert!(scratch.atomic_uses.is_empty());
    assert_eq!(root.children[0].layout.border_rect.w, 180.0);

    preparation.prepare_live(&engine, &mut root, &items, 0, 300.0, wide);
    let outcome = preparation.step(&engine, &root, &items, wide, &mut state,
        Some(&mut floats), LineConstraint::Auto, &mut scratch, &mut owners).unwrap();
    let StepOutcome::Line(line) = outcome else { panic!("expected restored atomic line"); };
    assert_eq!((line.start, line.end, state.item_index), (0, 1, 1));
    assert_eq!(scratch.atomic_uses, vec![(0, 300.0)]);
    assert!(preparation.publish_line(&mut root, &items, &scratch));
    let live = &root.children[0];
    assert_eq!((live.layout.border_rect.w, live.layout.margin_rect.h), (300.0, 24.0));
    assert_eq!(line.content_width, live.layout.margin_rect.w);
    // The atomic baseline is its 24px bottom; the container strut still
    // contributes 4px descent beneath that baseline (CSS 2.1 10.8).
    assert_eq!((line.metrics.ascent, line.metrics.descent, line.metrics.height), (24.0, 4.0, 28.0));
    let block = &live.shadow_root.as_ref().unwrap().children[0];
    assert_eq!((block.layout.border_rect.w, block.layout.border_rect.h), (300.0, 24.0));
    assert_eq!(block.node_id, 3);
    assert_eq!(items[0].advance, 300.0, "base advance already fit the wider band");
}
