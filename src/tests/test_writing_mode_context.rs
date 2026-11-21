use crate::{ComputedStyle, Document, WebCore};
use crate::layout::LayoutEngine;
use crate::types::{Display, Overflow, Position, WritingMode};

fn node<'a>(doc: &'a Document, selector: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, selector).unwrap()
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
}

fn margins(parent: &str, wrapper: &str) -> Document {
    super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0}}#outer{{width:320px;height:200px;writing-mode:{parent}}}
        #contents{{display:contents;writing-mode:{wrapper}}}
        #inner{{width:280px;writing-mode:horizontal-tb}}
        .row{{height:36px;margin:4px}}
        </style><div id=outer><div id=contents><div id=inner>
        <div id=first class=row></div><div class=row></div><div class=row></div>
        </div></div></div>"#), 1000.0)
}

#[test]
fn writing_mode_context_contains_child_margins_through_contents() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let doc = margins(mode, "horizontal-tb");
        let inner = node(&doc, "#inner");
        assert!(inner.style.establishes_bfc(), "{mode}");
        close(inner.layout.content_rect.h, 124.0);
        close(node(&doc, "#first").layout.border_rect.y - inner.layout.content_rect.y, 4.0);
    }
    let doc = margins("horizontal-tb", "vertical-rl");
    let inner = node(&doc, "#inner");
    assert!(!inner.style.establishes_bfc(), "display:contents has no parent box");
    close(inner.layout.content_rect.h, 116.0);
}

#[test]
fn writing_mode_context_recomputes_warm_layout_after_parent_changes() {
    let mut doc = margins("vertical-rl", "horizontal-tb");
    let outer = doc.get_element_by_id("outer").unwrap();
    let mut engine = LayoutEngine::new();
    for (mode, expected) in [("vertical-rl", 124.0), ("horizontal-tb", 116.0),
        ("vertical-lr", 124.0), ("horizontal-tb", 116.0)]
    {
        doc.set_style_property(outer, "writing-mode", mode);
        engine.layout(&mut doc, 1000.0);
        close(node(&doc, "#inner").layout.content_rect.h, expected);
        engine.layout(&mut doc, 1000.0);
        close(node(&doc, "#inner").layout.content_rect.h, expected);
    }
}

#[test]
fn writing_mode_context_contains_internal_floats() {
    for (parent, expected) in [("vertical-rl", 40.0), ("horizontal-tb", 0.0)] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
            #outer{{writing-mode:{parent};width:200px;height:100px}}
            #inner{{writing-mode:horizontal-tb;width:100px}}
            #float{{float:left;width:20px;height:40px}}
            </style><div id=outer><div id=inner><div id=float></div></div></div>"#), 800.0);
        close(node(&doc, "#inner").layout.content_rect.h, expected);
    }
}

#[test]
fn writing_mode_context_inline_display_uses_nearest_box_and_flow_status() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        #outer{writing-mode:vertical-rl;width:300px;height:200px}
        #contents{display:contents;writing-mode:horizontal-tb}
        span{writing-mode:horizontal-tb;width:20px;height:30px}
        #absolute{position:absolute}#float{float:left}
        </style><div id=outer><div id=contents><span id=inline>x</span>
        <span id=absolute>x</span><span id=float>x</span></div></div>"#, 800.0);
    assert_eq!(node(&doc, "#inline").style.box_.display, Display::InlineBlock);
    assert_eq!(node(&doc, "#absolute").style.box_.display, Display::Block);
    assert_eq!(node(&doc, "#float").style.box_.display, Display::Block);
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        #contents{display:contents;writing-mode:vertical-rl}
        span{writing-mode:horizontal-tb}</style>
        <div><div id=contents><span id=inline>x</span></div></div>"#, 800.0);
    assert_eq!(node(&doc, "#inline").style.box_.display, Display::Inline);
}

#[test]
fn writing_mode_context_display_adjustments_are_reversible_without_allocations() {
    let mut parent = ComputedStyle::default();
    parent.text.writing_mode = WritingMode::VerticalRL;
    let mut inline = ComputedStyle::default();
    for _ in 0..3 {
        crate::css::cascade::finalize_box_display(&mut inline, Some(&parent));
        assert_eq!(inline.box_.display, Display::InlineBlock);
        assert!(inline.rare.is_none());
        parent.text.writing_mode = WritingMode::HorizontalTB;
        crate::css::cascade::finalize_box_display(&mut inline, Some(&parent));
        assert_eq!(inline.box_.display, Display::Inline);
        parent.text.writing_mode = WritingMode::VerticalRL;
    }
    inline.box_.position = Position::Absolute;
    crate::css::cascade::finalize_box_display(&mut inline, Some(&parent));
    assert_eq!(inline.box_.display, Display::Block);
    inline.box_.position = Position::Static;
    crate::css::cascade::finalize_box_display(&mut inline, Some(&parent));
    assert_eq!(inline.box_.display, Display::InlineBlock);
    let mut authored = ComputedStyle::default();
    authored.box_.display = Display::InlineBlock;
    crate::css::cascade::finalize_box_display(&mut authored, Some(&parent));
    parent.text.writing_mode = WritingMode::HorizontalTB;
    crate::css::cascade::finalize_box_display(&mut authored, Some(&parent));
    assert_eq!(authored.box_.display, Display::InlineBlock);
}

#[test]
fn writing_mode_context_compares_modes_not_just_axis_orientation() {
    let mut parent = ComputedStyle::default();
    parent.text.writing_mode = WritingMode::VerticalRL;
    let mut child = ComputedStyle::default();
    child.box_.display = Display::ListItem;
    child.text.writing_mode = WritingMode::VerticalLR;
    crate::css::cascade::finalize_box_display(&mut child, Some(&parent));
    assert!(child.establishes_bfc());
    assert_eq!(child.box_.display, Display::ListItem);
    child.text.writing_mode = WritingMode::VerticalRL;
    crate::css::cascade::finalize_box_display(&mut child, Some(&parent));
    assert!(!child.establishes_bfc());
}

#[test]
fn writing_mode_context_reaches_generated_pseudo_boxes_and_states() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        #owner{writing-mode:vertical-rl;width:200px;height:100px}
        #owner::before{content:'';display:block;writing-mode:horizontal-tb}
        #owner::after{content:'x';writing-mode:horizontal-tb}
        #hover:hover{writing-mode:vertical-rl}
        </style><div id=owner></div><span id=hover>x</span>"#, 800.0);
    let owner = node(&doc, "#owner");
    let before = owner.style.before_style.as_deref().unwrap();
    assert!(before.establishes_bfc());
    assert_eq!(owner.style.after_style.as_deref().unwrap().box_.display, Display::InlineBlock);
    assert!(owner.children.iter().any(|child| child.tag == "::before" && child.style.establishes_bfc()));
    let after = super::harness::find_box(owner, &|child| child.tag == "::after").unwrap();
    assert_eq!(after.style.box_.display, Display::InlineBlock);
    let hover = node(&doc, "#hover");
    assert_eq!(hover.style.box_.display, Display::Inline);
    assert_eq!(hover.style.hover_style.as_deref().unwrap().box_.display, Display::InlineBlock);
}

#[test]
fn writing_mode_context_hover_roundtrips_keep_descendant_boundaries_correct() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        body{margin:0}#outer{width:320px;height:200px}
        #outer:hover{writing-mode:vertical-rl}
        #contents{display:contents;writing-mode:horizontal-tb}
        #inner{width:280px;writing-mode:horizontal-tb}
        .row{height:36px;margin:4px}
        </style><div id=outer><div id=contents><div id=inner>
        <div class=row></div><div class=row></div><div class=row></div>
        </div></div></div>"#);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1000.0);
    let hovered = doc.get_element_by_id("outer").unwrap();
    for active in [true, false, true, false] {
        doc.hovered_box = if active { hovered } else { 0 };
        doc.hover_changed = true;
        engine.layout(&mut doc, 1000.0);
        let inner = node(&doc, "#inner");
        close(inner.layout.content_rect.h, if active { 124.0 } else { 116.0 });
        assert_eq!(inner.style.establishes_bfc(), active);
        assert_eq!(inner.style.text.writing_mode, WritingMode::HorizontalTB);
    }
}

#[test]
fn writing_mode_context_parent_swap_dirties_only_changed_boundary() {
    let doc = margins("horizontal-tb", "horizontal-tb");
    let old_parent = node(&doc, "#outer").style.clone();
    let mut new_parent = old_parent.as_ref().clone();
    new_parent.text.writing_mode = WritingMode::VerticalRL;
    let mut children = vec![node(&doc, "#inner").clone()];
    children[0].layout.layout_dirty = false;
    children[0].layout.intrinsic_dirty = false;
    crate::css::sync_inherited_descendants_after_parent_style_swap(
        &mut children, &old_parent, &new_parent);
    let inner = &children[0];
    assert!(inner.style.establishes_bfc());
    assert_eq!(inner.style.text.writing_mode, WritingMode::HorizontalTB);
    assert!(inner.layout.layout_dirty && inner.layout.intrinsic_dirty);
    for row in inner.children.iter().filter(|child|
        child.attributes.get("class").is_some_and(|class| class == "row"))
    {
        assert!(!row.layout.layout_dirty, "unchanged child formatting context must stay reusable");
    }
}

#[test]
fn writing_mode_context_anonymous_boxes_do_not_invent_new_boundaries() {
    let doc = super::harness::parse_and_layout(r#"<!doctype html><style>
        #outer{writing-mode:vertical-rl;width:300px;height:200px}
        </style><div id=outer>Before<div>Block</div>After</div>"#, 800.0);
    let outer = node(&doc, "#outer");
    let anonymous: Vec<_> = outer.children.iter().filter(|child| child.tag == "anonymous-block").collect();
    assert_eq!(anonymous.len(), 2);
    for child in anonymous {
        assert_eq!(child.style.text.writing_mode, WritingMode::VerticalRL);
        assert_eq!(child.style.box_parent_writing_mode, WritingMode::VerticalRL);
        assert!(!child.style.establishes_bfc());
    }
}

#[test]
fn writing_mode_context_public_bfc_query_uses_layout_policy() {
    for (position, overflow, display, expected) in [
        (Position::Relative, Overflow::Visible, Display::Block, false),
        (Position::Static, Overflow::Clip, Display::Block, false),
        (Position::Static, Overflow::Hidden, Display::Block, true),
        (Position::Static, Overflow::Visible, Display::FlowRoot, true),
        (Position::Absolute, Overflow::Visible, Display::Block, true),
    ] {
        let mut style = ComputedStyle::default();
        style.box_.position = position;
        style.box_.overflow_x = overflow;
        style.box_.overflow_y = overflow;
        style.box_.display = display;
        assert_eq!(style.establishes_bfc(), expected, "{position:?}/{overflow:?}/{display:?}");
        assert_eq!(style.establishes_bfc(), crate::layout::block::establishes_bfc(&style));
    }
}

#[test]
fn writing_mode_context_hover_text_pixels_match_fresh_geometry() {
    let html = r#"<!doctype html><style>
        body{margin:0;font:16px/24px 'Rune Cache Fixture'}
        #changing{width:320px;height:160px;padding:12px;border:1px solid}
        #changing:hover{writing-mode:vertical-rl}
        #contents{display:contents;writing-mode:horizontal-tb}
        #stack{width:280px;writing-mode:horizontal-tb}
        .row{height:36px;margin:4px;padding-inline:8px;color:white;background:green}
        </style><div id=changing><div id=contents><div id=stack>
        <div class=row>First</div><div class=row>Second</div><div class=row>Third</div>
        </div></div></div>"#;
    let make = || {
        let mut renderer = crate::Renderer::new();
        renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false);
        let doc = renderer.load_html_vp(html, 400.0, 300.0);
        (renderer, doc)
    };
    let (mut renderer, mut doc) = make();
    let (mut canonical, mut reference) = make();
    for active in [false, true, false, true] {
        for current in [&mut doc, &mut reference] {
            current.hovered_box = if active { current.get_element_by_id("changing").unwrap() } else { 0 };
            current.hover_changed = true;
        }
        renderer.layout_engine().layout(&mut doc, 400.0);
        canonical.layout_engine().invalidate_cascade();
        crate::css::cascade::mark_layout_subtree_dirty(&mut reference.root);
        canonical.layout_engine().layout(&mut reference, 400.0);
        let mut actual = tiny_skia::Pixmap::new(400, 300).unwrap();
        let mut expected = tiny_skia::Pixmap::new(400, 300).unwrap();
        renderer.render(&mut doc, &mut actual, 1.0);
        canonical.render(&mut reference, &mut expected, 1.0);
        assert!(actual.data() == expected.data(), "retained text pixels differ after hover={active}");
    }
}
