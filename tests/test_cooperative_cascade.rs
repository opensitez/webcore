use std::sync::Arc;
use std::time::Duration;
use webcore::css::{CascadeCursor, apply_cascade_vp_hover_target_url_with_active, build_hover_chain};
use webcore::types::{ComputedStyle, Document, WebCore};

fn fixture() -> Document {
    let mut doc = webcore::parse_html(r#"<style>
        html{font-size:62.5%}main{--ink:#123456;color:var(--ink);counter-reset:item}
        .entry{color:var(--ink);font-size:2rem;counter-increment:item}
        .entry::before{content:counter(item)}main::after{content:counter(item)}
        .entry:has(b){background:red}.entry + .entry{padding-left:3px}
        </style><main><div class=entry><b>First</b></div>
        <div class=entry>Second</div><p id=tail>Tail</p></main>"#);
    doc.viewport_w = 640.0;
    doc.viewport_h = 480.0;
    doc
}

fn oracle(doc: &Document) -> WebCore {
    let mut root = doc.root.clone();
    let mut sheet = doc.stylesheet.clone();
    sheet.rebuild_index();
    let hover = build_hover_chain(&root, doc.hovered_box);
    apply_cascade_vp_hover_target_url_with_active(
        &mut root, &sheet, None, ComputedStyle::INITIAL_FONT_SIZE_PX,
        doc.viewport_w, doc.viewport_h, doc.focused_box, doc.keyboard_focus,
        &hover, doc.fragment_target_id(), &doc.base_url, doc.active_box,
    );
    root
}

fn assert_tree(actual: &WebCore, expected: &WebCore) {
    assert_eq!(actual.tag, expected.tag);
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.style, expected.style, "{} {:?}", actual.tag, actual.attributes);
    assert_eq!(actual.children.len(), expected.children.len());
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_tree(actual, expected);
    }
}

#[test]
fn bounded_steps_preserve_canonical_cascade_output() {
    for budget in [1, 2, 7, 128] {
        let doc = fixture();
        let expected = oracle(&doc);
        let mut cursor = CascadeCursor::new(doc);
        assert!(!cursor.uses_whole_pass_fallback());
        assert_eq!(cursor.step(0, Duration::ZERO).checkpoints, 0);
        let mut turns = 0;
        while !cursor.is_complete() {
            let progress = cursor.step(budget, Duration::ZERO);
            assert!(progress.checkpoints <= budget);
            turns += 1;
            assert!(turns < 1000, "cursor must make forward progress");
        }
        assert_tree(cursor.root(), &expected);
        assert_eq!(cursor.step(1, Duration::ZERO).checkpoints, 0);
        let completed = cursor.into_document().unwrap();
        assert_eq!((completed.viewport_w, completed.viewport_h), (640.0, 480.0));
        assert_tree(&completed.root, &expected);
    }
}

#[test]
fn completed_leaf_is_not_recomputed_on_resume() {
    let mut cursor = CascadeCursor::new(fixture());
    let mut retained = None;
    while !cursor.is_complete() {
        cursor.step(1, Duration::ZERO);
        let tail = webcore::dom::query_selector(cursor.root(), "#tail").unwrap();
        if tail.style.text.color == webcore::Color::rgb(0x12, 0x34, 0x56) {
            if let Some(previous) = &retained {
                assert!(Arc::ptr_eq(previous, &tail.style));
            } else {
                retained = Some(tail.style.clone());
            }
        }
    }
    assert!(retained.is_some());
}

#[test]
fn expired_deadline_still_advances_without_exceeding_checkpoint_limit() {
    let mut cursor = CascadeCursor::new(fixture());
    let mut turns = 0;
    while !cursor.is_complete() {
        let progress = cursor.step(1, Duration::from_nanos(1));
        assert_eq!(progress.checkpoints, 1);
        turns += 1;
        assert!(turns < 1000);
    }
}

#[test]
fn settled_pseudo_parents_match_reference_without_style_sharing() {
    let mut doc = webcore::parse_html(r#"<style>
        .red{color:red;--ink:red}.blue{color:blue;--ink:blue}
        section::before{content:'Label'}span{background:var(--ink)}
        </style><section class=red><span></span><span></span></section>
        <section class=blue><span></span><span></span></section>"#);
    doc.viewport_w = 640.0;
    doc.viewport_h = 480.0;
    doc.root = oracle(&doc);
    let mut unshared = doc.clone();
    Document::walk_all_mut(&mut unshared.root, &mut |node| {
        if node.is_element() && node.children.is_empty() && !node.tag.starts_with("::") {
            node.attributes.insert("id", format!("unshared-{}", node.node_id));
        }
    });
    let expected = oracle(&unshared);
    let mut cursor = CascadeCursor::new(doc);
    while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
    assert_tree(cursor.root(), &expected);
}
