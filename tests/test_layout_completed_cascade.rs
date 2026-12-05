use std::sync::Arc;
use std::time::Duration;
use webcore::{css::CascadeCursor, layout::LayoutEngine, parse_html, Document};

fn prepare(doc: &mut Document) {
    let mut cursor = CascadeCursor::new(doc.clone());
    while !cursor.is_complete() {
        cursor.step(2, Duration::ZERO);
    }
    doc.root = cursor.into_root().unwrap();
    doc.rebuild_node_index();
}

fn assert_parity(actual: &webcore::types::WebCore, expected: &webcore::types::WebCore) {
    assert_eq!(actual.tag, expected.tag);
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}", actual.tag, actual.attributes);
    assert_eq!(actual.layout.content_rect, expected.layout.content_rect, "{}", actual.tag);
    assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{}", actual.tag);
    assert_eq!(actual.layout.scroll_width, expected.layout.scroll_width);
    assert_eq!(actual.layout.scroll_height, expected.layout.scroll_height);
    assert_eq!(actual.children.len(), expected.children.len(), "{}", actual.tag);
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_parity(actual, expected);
    }
}

#[test]
fn completed_cascade_layout_matches_normal_tail_with_rem_pseudos_and_containers() {
    let html = r#"<style>
        body{margin:0;font:16px/24px sans-serif}html{font-size:62.5%}
        main{width:300px;container-type:inline-size;counter-reset:n;--ink:#123456}
        .item{counter-increment:n;color:var(--ink);width:12rem}
        .item::before{content:counter(n)}main::after{content:counter(n);display:block}
        @container (min-width:200px){.item{padding-left:10px}}
        #flex{display:flex}#flex::before{content:'Prefix'}
        </style><main><div class=item>A</div><div class=item>B</div>
        <div id=flex><span>Tail</span></div></main>"#;
    let mut actual = parse_html(html);
    actual.viewport_w = 640.0;
    actual.viewport_h = 480.0;
    let mut expected = actual.clone();
    let mut normal = LayoutEngine::new();
    normal.viewport_h = 480.0;
    normal.layout(&mut expected, 640.0);
    prepare(&mut actual);
    let mut prepared = LayoutEngine::new();
    prepared.viewport_h = 480.0;
    prepared.layout_after_full_cascade(&mut actual, 640.0);
    assert_parity(&actual.root, &expected.root);
    assert_eq!(actual.layout_generation, expected.layout_generation);
    assert!(!actual.style_dirty && !actual.hover_changed);
    assert_eq!(actual.hover_sensitive_nodes, expected.hover_sensitive_nodes);
}

#[test]
fn completed_cascade_does_not_apply_styles_twice_or_take_hover_noop() {
    let mut doc = parse_html("<style>body{margin:0}#leaf{color:red;width:80px;height:24px}#leaf:hover{background:blue}</style><div id=leaf>Ready</div>");
    doc.viewport_w = 320.0;
    doc.viewport_h = 200.0;
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout(&mut doc, 320.0);
    let leaf = doc.get_element_by_id("leaf").unwrap();
    doc.hovered_box = leaf;
    doc.hover_changed = true;
    prepare(&mut doc);
    let style = doc.get_node(leaf).unwrap().style.clone();
    let generation = doc.layout_generation;
    engine.layout_after_full_cascade(&mut doc, 320.0);
    assert!(Arc::ptr_eq(&style, &doc.get_node(leaf).unwrap().style));
    assert!(doc.layout_generation > generation);
    assert_eq!(doc.prev_hovered_box, leaf);
    assert_eq!(doc.get_node(leaf).unwrap().style.background.background_color, webcore::Color::rgb(0, 0, 255));
    let generation = doc.layout_generation;
    engine.layout(&mut doc, 320.0);
    assert!(Arc::ptr_eq(&style, &doc.get_node(leaf).unwrap().style));
    assert!(doc.layout_generation > generation);
}

#[test]
fn completed_cascade_still_initializes_animation_runtime() {
    let mut doc = parse_html("<style>@keyframes pulse{from{opacity:0.5}to{opacity:1}}#leaf{width:80px;height:24px;animation:pulse 10s linear infinite}</style><div id=leaf>Ready</div>");
    doc.viewport_w = 320.0;
    doc.viewport_h = 200.0;
    prepare(&mut doc);
    assert!(doc.active_animations.is_empty());
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout_after_full_cascade(&mut doc, 320.0);
    assert!(!doc.active_animations.is_empty());
    assert!(doc.has_active_animations());
    let leaf = doc.get_element_by_id("leaf").unwrap();
    assert_eq!(doc.get_node(leaf).unwrap().layout.content_rect.h, 24.0);
}

#[test]
#[should_panic(expected = "prepared cascade viewport width changed")]
fn completed_cascade_rejects_changed_viewport() {
    let mut doc = parse_html("<p>Ready</p>");
    doc.viewport_w = 320.0;
    doc.viewport_h = 200.0;
    prepare(&mut doc);
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 200.0;
    engine.layout_after_full_cascade(&mut doc, 321.0);
}
