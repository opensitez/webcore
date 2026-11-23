use super::*;
use std::cell::Cell;
use std::collections::HashSet;

thread_local! {
    static ORIGINAL: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn original_enabled() -> bool { ORIGINAL.with(Cell::get) }

struct Mode(bool);
impl Mode {
    fn enter(original: bool) -> Self { Self(ORIGINAL.with(|flag| flag.replace(original))) }
}
impl Drop for Mode {
    fn drop(&mut self) { ORIGINAL.with(|flag| flag.set(self.0)); }
}

// Independent frozen mapping walk from before fusion. The standalone pixel
// walk is still canonical production code used by the input-source fence.
fn original_mapping(live: &WebCore, prepared: &WebCore, seen: &mut HashSet<u32>) -> bool {
    if !mappable_node(live, prepared) || !seen.insert(prepared.node_id)
        || live.resolved_src != prepared.resolved_src
        || content_image_input(live) != content_image_input(prepared)
        || [live.image_width, live.image_height, live.image_data_width, live.image_data_height]
            != [prepared.image_width, prepared.image_height, prepared.image_data_width, prepared.image_data_height]
    { return false; }
    if !live.children.iter().any(anonymous) && !prepared.children.iter().any(anonymous) {
        return live.children.len() == prepared.children.len()
            && live.children.iter().zip(&prepared.children).all(|(a, b)| original_mapping(a, b, seen));
    }
    let source = authored_children(live);
    let candidate = authored_children(prepared);
    source.len() == candidate.len() && source.into_iter().zip(candidate)
        .all(|(a, b)| original_mapping(a, b, seen))
}

pub(super) fn original_validation(
    live: &WebCore, prepared: &WebCore, seen: &mut HashSet<u32>,
) -> Result<(), VisiblePrefixRejection> {
    if !original_mapping(live, prepared, seen) { return Err(VisiblePrefixRejection::Mapping); }
    if !checkpoint_pixels_match(live, prepared) { return Err(VisiblePrefixRejection::Stale); }
    Ok(())
}

fn fixture() -> WebCore {
    let mut root = WebCore::new("div");
    root.node_id = 1;
    for id in 2..=4 {
        let mut child = WebCore::new("span");
        child.node_id = id;
        child.text = format!("source {id}");
        child.image_data = Some(Arc::new(vec![id as u8; 4]));
        child.bg_image_data = Some(Arc::new(vec![id as u8; 4]));
        child.additional_bg_images.push(Some(crate::types::DecodedBackgroundImage {
            data: Arc::new(vec![id as u8; 4]), width: 1, height: 1,
            ratio_only: false, resolution: 1.0,
        }));
        root.children.push(child);
    }
    root
}

fn wrapped(mut root: WebCore) -> WebCore {
    let mut wrapper = WebCore::new("anonymous-block");
    wrapper.node_id = 0;
    wrapper.children = std::mem::take(&mut root.children);
    let mut outer = WebCore::new("anonymous-table-cell");
    outer.node_id = 0;
    outer.children.push(wrapper);
    root.children.push(outer);
    root
}

fn assert_parity(live: &WebCore, prepared: &WebCore, initial: &HashSet<u32>,
    expected: Result<(), VisiblePrefixRejection>) {
    let _mode = Mode::enter(false);
    let mut old_seen = initial.clone();
    let old = original_validation(live, prepared, &mut old_seen);
    let mut new_seen = initial.clone();
    let new = checkpoint_source_and_pixels(live, prepared, &mut new_seen);
    assert_eq!(old, expected);
    assert_eq!(new, old, "exact rejection priority");
    assert_eq!(new_seen, old_seen, "mapping short-circuit/ID authentication unchanged");
}

#[test]
fn checkpoint_source_fusion_exact_mapping_stale_priority_and_seen_parity() {
    let live = fixture();
    for wrappers in [false, true] {
        for change in 0..13 {
            let mut prepared = live.clone();
            match change {
                0 => {},
                1 => prepared.children[0].image_data = Some(Arc::new(vec![2; 4])),
                2 => prepared.children[0].bg_image_data = None,
                3 => prepared.children[0].additional_bg_images[0].as_mut().unwrap().resolution = 2.0,
                4 => prepared.children[0].additional_bg_images[0].as_mut().unwrap().data = Arc::new(vec![2; 4]),
                5 => prepared.children[2].text.push('!'),
                6 => prepared.children[2].resolved_src = "replacement.png".into(),
                7 => prepared.children[2].image_data_width += 1,
                8 => prepared.children[2].node_id = prepared.children[1].node_id,
                9 => { prepared.children.pop(); },
                10 => { prepared.children[2].attributes.insert("title", "changed"); },
                11 => Arc::make_mut(&mut prepared.children[2].style).text.color = crate::types::Color::TRANSPARENT,
                _ => prepared.children[2].tag = "different".into(),
            }
            let expected = if change == 0 { Ok(()) } else {
                Err(if change <= 4 { VisiblePrefixRejection::Stale } else { VisiblePrefixRejection::Mapping })
            };
            // An earlier pixel mismatch must never mask later mapping failure.
            if change >= 5 { prepared.children[0].image_data = None; }
            let prepared = if wrappers { wrapped(prepared) } else { prepared };
            assert_parity(&live, &prepared, &HashSet::new(), expected);
            assert_parity(&live, &prepared, &HashSet::from([4]), Err(VisiblePrefixRejection::Mapping));
        }
    }
}

#[test]
fn checkpoint_source_fusion_anonymous_projection_halves_authored_buffers() {
    let live = fixture();
    let prepared = wrapped(live.clone());
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) { AUTHORED_CHILD_BUFFERS.with(|count| count.set(self.0)); }
    }
    let _restore = Restore(AUTHORED_CHILD_BUFFERS.with(|count| count.replace(0)));
    let _mode = Mode::enter(false);
    assert_eq!(original_validation(&live, &prepared, &mut HashSet::new()), Ok(()));
    let old = AUTHORED_CHILD_BUFFERS.with(|count| count.replace(0));
    assert_eq!(checkpoint_source_and_pixels(&live, &prepared, &mut HashSet::new()), Ok(()));
    let new = AUTHORED_CHILD_BUFFERS.with(Cell::get);
    assert_eq!((old, new), (4, 2), "same authored projection collected once instead of twice");
}

#[test]
fn checkpoint_source_fusion_full_scaffold_oracle_keeps_remaining_fences() {
    for mixed in [false, true] {
        let (live, engine) = tests::styled_checkpoint_fixture(Display::Block, 0);
        let mut live = live;
        if mixed {
            let mut block = WebCore::new("div");
            block.node_id = 8;
            block.cascade_dirty = false;
            block.text = "Block after inline text".into();
            Arc::make_mut(&mut block.style).box_.display = Display::Block;
            live.root.children[0].children[0].children.push(block);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut candidate = live.clone_for_geometry();
        *engine.visible_geometry_observer.borrow_mut() = VisibleGeometryObserver::new(
            &candidate.root, crate::types::Rect::new(0.0, 0.0, 100.0, 50.0),
            live.layout_generation, sender, None);
        engine.layout_geometry(&mut candidate, 100.0, engine.root_font_px);
        *engine.visible_geometry_observer.borrow_mut() = None;
        let mut snapshot = receiver.try_recv().expect("existing dependency-closed fixture");
        if mixed { assert!(snapshot.completed[0].node.children.iter().any(anonymous)); }
        for change in 0..5 {
            let saved_path = snapshot.completed[0].path.clone();
            let saved_layout = snapshot.completed[0].node.layout.clone();
            let saved_scaffold = snapshot.scaffolds[0].content_width;
            match change {
                0 => {},
                1 => snapshot.completed[0].path.push(999),
                2 => snapshot.completed[0].node.layout.layout_dirty = true,
                3 => snapshot.completed[0].node.layout.margin_rect.y += 1.0,
                _ => snapshot.scaffolds[0].content_width = f32::NAN,
            }
            let expected = {
                let _mode = Mode::enter(true);
                validate_scaffold_snapshot(&live.root, &snapshot)
            };
            let actual = {
                let _mode = Mode::enter(false);
                validate_scaffold_snapshot(&live.root, &snapshot)
            };
            assert_eq!(actual, expected, "mixed={mixed} change={change}");
            if change == 0 { assert_eq!(actual, Ok(())); }
            else { assert!(actual.is_err(), "remaining admission fence must reject"); }
            snapshot.completed[0].path = saved_path;
            snapshot.completed[0].node.layout = saved_layout;
            snapshot.scaffolds[0].content_width = saved_scaffold;
        }
    }
}
