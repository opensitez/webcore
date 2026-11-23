//! css-layout-api-1 native tests: a Rust layout host stands in for script.

use crate::dom::layout_worklet::*;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;
use std::rc::Rc;

type Callback = dyn Fn(&LayoutDefinition, &mut dyn LayoutCall) -> Result<FragmentResult, ()>;

struct Host(Box<Callback>);

impl LayoutWorkletHost for Host {
    fn layout(&self, definition: &LayoutDefinition, call: &mut dyn LayoutCall) -> Result<FragmentResult, ()> {
        (self.0)(definition, call)
    }
    fn intrinsic_sizes(&self, definition: &LayoutDefinition, call: &mut dyn LayoutCall)
        -> Result<IntrinsicSizesResult, ()> {
        match definition.name.as_str() {
            "sized" => Ok(IntrinsicSizesResult { min_content_size: 50.0, max_content_size: 100.0 }),
            "fails" => Err(()),
            _ => {
                // The widest child's max-content contribution.
                let mut result = IntrinsicSizesResult::default();
                for child in 0..call.child_count() {
                    let sizes = call.child_intrinsic_sizes(child)?;
                    result.min_content_size = result.min_content_size.max(sizes.min_content_size);
                    result.max_content_size = result.max_content_size.max(sizes.max_content_size);
                }
                assert!(call.layout_child(0, &ChildConstraints::default()).is_err(), "no layout in intrinsicSizes");
                Ok(result)
            }
        }
    }
}

fn definition(name: &str, inputs: &[&str], child_inputs: &[&str]) -> LayoutDefinition {
    LayoutDefinition {
        name: name.into(),
        input_properties: inputs.iter().map(|s| s.to_string()).collect(),
        child_input_properties: child_inputs.iter().map(|s| s.to_string()).collect(),
        child_display: ChildDisplay::Block,
        sizing: LayoutSizing::BlockLike,
    }
}

fn laid_out(html: &str, definitions: &[LayoutDefinition], host: Option<Box<Callback>>) -> (Document, LayoutEngine) {
    let mut doc = parse_html(html);
    for definition in definitions { doc.register_layout(definition.clone()).unwrap(); }
    if let Some(host) = host { doc.set_layout_worklet_host(Some(Rc::new(Host(host)))); }
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    (doc, engine)
}

fn rect(doc: &Document, id: &str) -> Rect {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn number(call: &dyn LayoutCall, child: Option<usize>, property: &str) -> Option<f32> {
    call.style_map(child).into_iter().find(|(name, _)| name == property)
        .and_then(|(_, values)| values.first().and_then(|value| value.text.trim().parse().ok()))
}

/// Lays every child out with the options its `--fixed-inline-size` /
/// `--fixed-block-size` give, at `--inline-offset`/`--block-offset`, and
/// returns `--auto` (or 100) as the auto block size.
fn place_children() -> Box<Callback> {
    Box::new(|_, call| {
        let mut fragments = Vec::new();
        for child in 0..call.child_count() {
            let options = ChildConstraints {
                fixed_inline_size: number(call, Some(child), "--fixed-inline-size"),
                fixed_block_size: number(call, Some(child), "--fixed-block-size"),
                available_inline_size: number(call, Some(child), "--available-inline-size"),
                ..Default::default()
            };
            let fragment = call.layout_child(child, &options)?;
            fragments.push(PlacedFragment {
                id: fragment.id,
                inline_offset: number(call, Some(child), "--inline-offset").unwrap_or(0.0),
                block_offset: number(call, Some(child), "--block-offset").unwrap_or(0.0),
            });
        }
        Ok(FragmentResult {
            auto_block_size: number(call, None, "--auto").unwrap_or(100.0),
            block_size: None, baseline: None,
            child_fragments: fragments,
        })
    })
}

const CHILD_PROPS: &[&str] = &["--fixed-inline-size", "--fixed-block-size", "--available-inline-size",
    "--inline-offset", "--block-offset"];

#[test]
fn layout_api_display_parses_serializes_and_supports() {
    let doc = parse_html(r#"<style>
        #a { display: layout(test1) } #b { display: layout() } #c { display: layout(t, x) }
        #d { --d: layout(test4); display: var(--d) } #e { display: inline layout(foo) }
        #f { display: layout(foo) block } #g { display: grid layout(foo) }
        @supports (display: layout(foo)) { #s { color: rgb(0, 128, 0) } }
        </style><div id=a></div><div id=b></div><div id=c></div><div id=d></div><span id=e></span>
        <div id=f></div><div id=g></div><div id=s></div>"#);
    let display = |id: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), "display");
    assert_eq!(display("a"), "layout(test1)");
    assert_eq!(display("b"), "block");
    assert_eq!(display("c"), "block");
    assert_eq!(display("d"), "layout(test4)");
    assert_eq!(display("e"), "inline layout(foo)");
    assert_eq!(display("f"), "layout(foo)");
    assert_eq!(display("g"), "block");
    assert_eq!(doc.computed_style_property_current(doc.get_element_by_id("s").unwrap(), "color"), "rgb(0, 128, 0)");
}

/// §4: a `layout()` box with no registered definition is a flow root: its
/// margins do not collapse with its children's and it contains floats
/// (WPT `box-tree-unregistered`).
#[test]
fn layout_api_unregistered_box_is_a_flow_root() {
    let (doc, _) = laid_out(r#"<div style="width:100px">
        <div id=t style="display:layout(none-here);margin:20px 0"><div id=c style="height:40px;margin:20px 0"></div></div>
        <div id=f style="display:layout(none-here)"><div style="float:left;width:10px;height:40px"></div></div>
        </div>"#, &[], None);
    assert_eq!(rect(&doc, "c").y - rect(&doc, "t").y, 20.0, "child margin stays inside");
    assert_eq!(rect(&doc, "t").h, 80.0);
    assert_eq!(rect(&doc, "f").h, 40.0, "float contained");
}

/// §4.1 block-like sizing: `autoBlockSize` is the auto block size, then
/// min/max apply; a vertical box's block size is its width (WPT
/// `auto-block-size/inflow`).
#[test]
fn layout_api_auto_block_size_respects_min_and_max() {
    let (doc, _) = laid_out(r#"<style>.t{display:layout(fixed)} .h{width:100px} .v{height:100px;writing-mode:vertical-rl}</style>
        <div id=a class="t h"></div><div id=b class="t h" style="min-height:150px"></div>
        <div id=c class="t h" style="max-height:50px"></div><div id=d class="t v"></div>
        <div id=e class="t v" style="min-width:150px"></div><div id=f class="t v" style="max-width:50px"></div>
        <div id=g class="t h" style="height:30px;padding:5px;border:2px solid"></div>"#,
        &[definition("fixed", &[], &[])],
        Some(Box::new(|_, _| Ok(FragmentResult { auto_block_size: 100.0, ..Default::default() }))));
    let size = |id| { let r = rect(&doc, id); (r.w, r.h) };
    assert_eq!(size("a"), (100.0, 100.0));
    assert_eq!(size("b"), (100.0, 150.0));
    assert_eq!(size("c"), (100.0, 50.0));
    assert_eq!(size("d"), (100.0, 100.0));
    assert_eq!(size("e"), (150.0, 100.0));
    assert_eq!(size("f"), (50.0, 100.0));
    assert_eq!(size("g"), (114.0, 44.0), "a definite height wins");
}

/// `autoBlockSize` is a border-box size and the constraints and edges are
/// the border-box sizes and border + padding of the box (§6.3, §6.4).
#[test]
fn layout_api_constraints_and_edges_are_border_box() {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = seen.clone();
    let (doc, _) = laid_out(r#"<div id=t style="display:layout(probe);width:100px;height:60px;
        border:solid;border-width:1px 2px 3px 4px;padding:0 4px 8px 12px"></div>
        <div id=r style="display:layout(probe);width:100px;direction:rtl;padding-left:7px"></div>
        <div id=v style="display:layout(probe);height:50px;writing-mode:vertical-rl;padding-top:3px;padding-right:9px"></div>"#,
        &[definition("probe", &[], &[])],
        Some(Box::new(move |_, call| {
            record.borrow_mut().push((call.constraints(), call.edges()));
            Ok(FragmentResult { auto_block_size: 40.0, ..Default::default() })
        })));
    let seen = seen.borrow();
    let (constraints, edges) = seen.iter().find(|(c, _)| c.fixed_block_size.is_some() && c.fixed_inline_size == Some(122.0))
        .copied().expect("the bordered box was laid out");
    assert_eq!(constraints.fixed_block_size, Some(72.0));
    assert_eq!(edges, LayoutEdges { inline_start: 16.0, inline_end: 6.0, block_start: 1.0, block_end: 11.0 });
    assert!(seen.iter().any(|(_, e)| *e == LayoutEdges { inline_start: 0.0, inline_end: 7.0, block_start: 0.0, block_end: 0.0 }),
        "rtl: inline-start is the right edge");
    assert!(seen.iter().any(|(_, e)| *e == LayoutEdges { inline_start: 3.0, inline_end: 0.0, block_start: 9.0, block_end: 0.0 }),
        "vertical-rl: block-start is the right edge");
    assert_eq!(rect(&doc, "t").h, 72.0);
    assert_eq!(rect(&doc, "r").h, 40.0);
    assert_eq!(rect(&doc, "v").w, 40.0, "the auto block size includes the padding");
}

/// `layoutNextFragment` lays children out at the fixed sizes (border box,
/// in the parent's writing mode) and the callback's offsets place them
/// from the parent's border-box start corner (WPT `child-constraints`,
/// `position-fragment`).
#[test]
fn layout_api_places_children_by_logical_offsets() {
    let html = |mode: &str, dir: &str| format!(r#"<style>.c{{--fixed-inline-size:10;--fixed-block-size:6}}</style>
        <div id=p style="display:layout(place);width:100px;height:100px;border:1px solid;writing-mode:{mode};direction:{dir};--auto:100">
        <div id=a class=c style="--inline-offset:5;--block-offset:20;padding:1px"></div>
        <div id=b class=c style="writing-mode:vertical-rl;--inline-offset:30;--block-offset:0"></div></div>"#);
    let check = |mode: &str, dir: &str, a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| {
        let (doc, _) = laid_out(&html(mode, dir), &[definition("place", &[], CHILD_PROPS)], Some(place_children()));
        let p = rect(&doc, "p");
        let rel = |id| { let r = rect(&doc, id); (r.x - p.x, r.y - p.y, r.w, r.h) };
        assert_eq!(rel("a"), a, "{mode} {dir} a");
        assert_eq!(rel("b"), b, "{mode} {dir} b");
    };
    // Sizes are (inline, block) = (10, 6) in the parent's mode.
    check("horizontal-tb", "ltr", (5.0, 20.0, 10.0, 6.0), (30.0, 0.0, 10.0, 6.0));
    check("horizontal-tb", "rtl", (102.0 - 5.0 - 10.0, 20.0, 10.0, 6.0), (102.0 - 30.0 - 10.0, 0.0, 10.0, 6.0));
    check("vertical-rl", "ltr", (102.0 - 20.0 - 6.0, 5.0, 6.0, 10.0), (102.0 - 6.0, 30.0, 6.0, 10.0));
    check("vertical-lr", "rtl", (20.0, 102.0 - 5.0 - 10.0, 6.0, 10.0), (0.0, 102.0 - 30.0 - 10.0, 6.0, 10.0));
}

/// §6.2.2: a callback that fails leaves the box to flow layout; children
/// the callback did not return are not shown.
#[test]
fn layout_api_failure_falls_back_and_unreturned_children_hide() {
    let (doc, _) = laid_out(r#"<div id=f style="display:layout(fails);width:100px"><div style="height:30px"></div><div style="height:30px"></div></div>
        <div id=h style="display:layout(first);width:100px"><div id=h1 style="height:30px"></div><div id=h2 style="height:30px"></div></div>"#,
        &[definition("fails", &[], &[]), definition("first", &[], &[])],
        Some(Box::new(|definition, call| {
            if definition.name == "fails" { return Err(()); }
            let fragment = call.layout_child(0, &ChildConstraints { available_inline_size: Some(100.0), ..Default::default() })?;
            Ok(FragmentResult { auto_block_size: 50.0, block_size: None, baseline: None,
                child_fragments: vec![PlacedFragment { id: fragment.id, inline_offset: 0.0, block_offset: 0.0 }] })
        })));
    assert_eq!(rect(&doc, "f").h, 60.0, "flow layout");
    assert_eq!(rect(&doc, "h").h, 50.0);
    // An empty auto-width child shrinks to fit: 0 wide.
    assert_eq!((rect(&doc, "h1").w, rect(&doc, "h1").h), (0.0, 30.0));
    assert_eq!((rect(&doc, "h2").w, rect(&doc, "h2").h), (0.0, 0.0), "not returned");
}

/// §6.2.1: an auto inline size shrinks to fit the available inline size,
/// clamped by min/max-width; a fixed size is used as is, whatever min/max
/// say (WPT `child-constraints/available-inline-size-htb-htb`,
/// `child-constraints/fixed-inline-size`).
#[test]
fn layout_api_children_fit_content_and_fixed_sizes_ignore_limits() {
    let (doc, _) = laid_out(r#"<div style="display:layout(sizes);width:100px">
        <div id=fit><span style="display:inline-block;width:10px;height:8px"></span></div>
        <div id=wrap><span style="display:inline-block;width:10px;height:8px"></span><span style="display:inline-block;width:30px;height:8px"></span></div>
        <div id=max style="max-width:25px"><span style="display:inline-block;width:30px;height:8px"></span></div>
        <div id=fixed style="max-width:5px;min-height:50px;height:2px"></div></div>"#,
        &[definition("sizes", &[], &[])],
        Some(Box::new(|_, call| {
            let mut fragments = Vec::new();
            for child in 0..call.child_count() {
                let options = if child == 3 {
                    ChildConstraints { fixed_inline_size: Some(10.0), fixed_block_size: Some(4.0), ..Default::default() }
                } else { ChildConstraints { available_inline_size: Some(20.0), ..Default::default() } };
                let fragment = call.layout_child(child, &options)?;
                fragments.push(PlacedFragment { id: fragment.id, inline_offset: 0.0, block_offset: 0.0 });
            }
            Ok(FragmentResult { auto_block_size: 0.0, block_size: None, baseline: None, child_fragments: fragments })
        })));
    let size = |id: &str| (rect(&doc, id).w, rect(&doc, id).h);
    assert_eq!(size("fit").0, 10.0, "shrinks to its content");
    assert_eq!(size("wrap").0, 30.0, "min-content when the content does not fit");
    assert_eq!(size("max").0, 25.0, "max-width clamps the fit");
    assert_eq!(size("fixed"), (10.0, 4.0), "fixed sizes ignore min/max");
}

/// A fragment from another layout call is invalid (§6.2.2; WPT
/// `fallback-layout/invalid-fragment`).
#[test]
fn layout_api_unknown_fragment_falls_back() {
    let (doc, _) = laid_out(r#"<div id=t style="display:layout(bad);width:100px"><div style="height:100px"></div></div>"#,
        &[definition("bad", &[], &[])],
        Some(Box::new(|_, _| Ok(FragmentResult { auto_block_size: 0.0, block_size: None, baseline: None,
            child_fragments: vec![PlacedFragment { id: 7, inline_offset: 0.0, block_offset: 0.0 }] }))));
    assert_eq!(rect(&doc, "t").h, 100.0);
}

/// Laying the page out again moves a text-holding child to the same place
/// (the subtree shift must not accumulate into line positions).
#[test]
fn layout_api_relayout_keeps_text_children_in_place() {
    let html = r#"<div id=p style="display:layout(place);width:200px;font:10px/10px monospace">
        <div id=a style="--fixed-inline-size:100;--inline-offset:40;--block-offset:30">text here</div></div>"#;
    let (mut doc, mut engine) = laid_out(html, &[definition("place", &[], CHILD_PROPS)], Some(place_children()));
    let first = rect(&doc, "a");
    let line = |doc: &Document| {
        let a = doc.get_box_by_id(doc.get_element_by_id("a").unwrap()).unwrap();
        (a.layout.baseline, a.layout.line_cache.first().map(|line| (line.x, line.y)))
    };
    let first_line = line(&doc);
    for _ in 0..2 {
        fn dirty(node: &mut WebCore) { node.layout.layout_dirty = true; for c in node.children.iter_mut() { dirty(c); } }
        dirty(&mut doc.root);
        engine.layout(&mut doc, 800.0);
    }
    assert_eq!(rect(&doc, "a"), first);
    assert_eq!(line(&doc), first_line);
    let p = rect(&doc, "p");
    assert_eq!((first.x - p.x, first.y - p.y, first.w), (40.0, 30.0, 100.0));
}

/// A `layout()` box inside another one's child is laid out by the host
/// re-entered from the outer callback.
#[test]
fn layout_api_nested_boxes_reenter_the_host() {
    let (doc, _) = laid_out(r#"<div id=o style="display:layout(place);width:300px"><div id=i style="display:layout(place);--fixed-inline-size:200;--auto:40;--block-offset:10">
        <div id=c style="--fixed-inline-size:50;--fixed-block-size:20;--inline-offset:7;--block-offset:0"></div></div></div>"#,
        &[definition("place", &["--auto"], CHILD_PROPS)], Some(place_children()));
    let (o, i, c) = (rect(&doc, "o"), rect(&doc, "i"), rect(&doc, "c"));
    assert_eq!((i.y - o.y, i.w, i.h), (10.0, 200.0, 40.0));
    assert_eq!((c.x - i.x, c.y - i.y, c.w, c.h), (7.0, 0.0, 50.0, 20.0));
}

/// §4.2: `intrinsicSizes()` gives the border-box min/max-content sizes
/// (WPT `intrinsic-sizes/content-size`); a failing callback leaves the
/// flow's sizes.
#[test]
fn layout_api_intrinsic_sizes_size_shrink_to_fit_boxes() {
    let (doc, _) = laid_out(r#"<style>.t{border:2px solid;height:10px}</style>
        <div id=a class=t style="display:layout(sized);width:max-content"></div>
        <div id=b class=t style="display:layout(sized);width:min-content"></div>
        <div id=c class=t style="display:layout(sized);float:left"></div>
        <div id=d class=t style="display:layout(fails);width:max-content"><div id=d1 style="width:30px;height:4px"></div></div>"#,
        &[definition("sized", &[], &[]), definition("fails", &[], &[])],
        Some(Box::new(|_, _| Ok(FragmentResult { auto_block_size: 0.0, ..Default::default() }))));
    assert_eq!(rect(&doc, "a").w, 100.0);
    assert_eq!(rect(&doc, "b").w, 50.0);
    assert_eq!(rect(&doc, "c").w, 100.0);
    assert_eq!(rect(&doc, "d").w, 34.0);
    // A failed intrinsic-sizes callback makes the whole box fall back to
    // flow layout (WPT `fallback-intrinsic-sizes/error`): its child shows.
    assert_eq!((rect(&doc, "d1").w, rect(&doc, "d1").h), (30.0, 4.0));
}

/// css-layout-api-1 §3.1: the children are blockified (also those of an
/// unregistered box: the cascade keys on the display, as Chrome does),
/// `::before`/`::after` are children, and each text sequence is one
/// anonymous child inheriting the box's custom properties (WPT
/// `layout-child/before-after`, `inlines`, `text-01`, `text-02`).
#[test]
fn layout_api_children_are_blockified_and_text_is_a_child() {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = seen.clone();
    let (doc, _) = laid_out(r#"<style>#t::before{content:'b';--child:1} #t::after{content:'a';--child:6}</style>
        <div id=t style="display:layout(kids);width:100px;--child:d"><span id=s style="--child:2">x</span> more text
        <div style="--child:3"></div> <span style="--child:4">Text<div>block</div></span>
        <span style="--child:5">x</span></div>
        <div id=u style="display:layout(unregistered)"><span id=us>x</span></div>"#,
        &[definition("kids", &[], &["--child"])],
        Some(Box::new(move |_, call| {
            let names: Vec<String> = (0..call.child_count()).map(|child| call.style_map(Some(child)).into_iter()
                .find(|(name, _)| name == "--child")
                .and_then(|(_, values)| values.first().map(|value| value.text.trim().to_string()))
                .unwrap_or_default()).collect();
            let mut fragments = Vec::new();
            for child in 0..call.child_count() {
                let fragment = call.layout_child(child, &ChildConstraints::default())?;
                fragments.push(PlacedFragment { id: fragment.id, inline_offset: 0.0, block_offset: 0.0 });
            }
            record.borrow_mut().push(names);
            Ok(FragmentResult { auto_block_size: 10.0, block_size: None, baseline: None, child_fragments: fragments })
        })));
    let display = |id: &str| doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), "display");
    assert_eq!(display("s"), "block");
    assert_eq!(display("us"), "block");
    assert_eq!(seen.borrow().last().unwrap(), &["1", "2", "d", "3", "4", "5", "6"]);
    assert_eq!(rect(&doc, "t").h, 10.0);
}

/// §6.3 `fixedBlockSize`: a size that is fixed but not definite is null:
/// a flex item stretched in a row whose height is indefinite, or flexed in
/// a column whose height is indefinite (css-flexbox-1 §9.8; WPT
/// `constraints/fixed-block-size-flex-none`, `-flex-column-none`). A
/// vertical box's block size is its width (`-fixed-vrl`). A vertical
/// abspos box's `top`/`bottom` insets fix its inline size, which its
/// shrink-to-fit width is measured at (`fixed-inline-size-absolute-top-bottom-vrl`).
#[test]
fn layout_api_fixed_block_size_is_definite_sizes_only() {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = seen.clone();
    let (_doc, engine) = laid_out(r#"<style>.p{display:layout(probe)}</style>
        <div style="display:flex"><div class=p style="width:100px;--id:1"></div></div>
        <div style="display:flex;height:50px"><div class=p style="width:100px;margin-bottom:10px;--id:2"></div></div>
        <div style="display:flex;flex-direction:column;width:100px"><div class=p style="--id:3"></div></div>
        <div style="display:flex;flex-direction:column;width:100px;height:60px"><div class=p style="flex-grow:1;margin-bottom:10px;--id:4"></div></div>
        <div class=p style="writing-mode:vertical-rl;width:100px;--id:5"></div>
        <div class=p style="writing-mode:vertical-lr;--id:6"></div>
        <div style="width:200px"><div class=p style="writing-mode:vertical-rl;width:50%;--id:7"></div></div>
        <div style="display:grid"><div class=p style="width:100px;--id:9"></div></div>
        <div style="display:grid;grid:50px/auto-flow"><div class=p style="width:100px;margin-bottom:10px;--id:10"></div></div>
        <div style="position:relative;height:120px"><div class=p style="position:absolute;top:0;bottom:20px;--id:11"></div></div>
        <div style="display:flex;flex-direction:column;width:100px"><div class=p style="flex-basis:60px;--id:12"></div></div>
        <div style="display:flex"><div class=p style="width:100px;--id:13"></div><div style="width:10px;height:50px"></div></div>
        <div style="display:flex"><div style="display:flex;width:200px"><div class=p style="width:100px;--id:14"></div></div><div style="width:10px;height:50px"></div></div>
        <div style="display:flex"><div style="display:flex;width:200px"><div class=p style="width:100px;--id:15"></div></div></div>
        <div style="position:relative;height:120px"><div class=p style="position:absolute;left:0;top:0;bottom:20px;writing-mode:vertical-rl;--id:8"></div></div>"#,
        &[definition("probe", &["--id"], &[])],
        Some(Box::new(move |_, call| {
            let constraints = call.constraints();
            record.borrow_mut().push((number(call, None, "--id").unwrap_or(0.0) as u32, constraints.fixed_block_size,
                constraints.fixed_inline_size));
            Ok(FragmentResult { auto_block_size: 0.0, ..Default::default() })
        })));
    let seen = seen.borrow();
    let last = |id: u32| seen.iter().rev().find(|(seen, ..)| *seen == id).map(|(_, fixed, _)| *fixed);
    // A row item stretched late, to the line of a row whose height is
    // indefinite, and an item stretched in an auto grid row: null in every
    // pass (WPT `-flex-none`, `-grid-none`).
    for id in [1, 3, 6, 9] {
        assert!(seen.iter().any(|(seen, ..)| *seen == id), "{id} laid out");
        assert!(seen.iter().filter(|(seen, ..)| *seen == id).all(|(_, fixed, _)| fixed.is_none()), "{id}: {seen:?}");
    }
    assert_eq!(seen.iter().rev().find(|(seen, ..)| *seen == 8).map(|(.., inline)| *inline), Some(Some(100.0)),
        "{seen:?}");
    assert_eq!(last(2), Some(Some(40.0)));
    assert_eq!(last(4), Some(Some(50.0)));
    assert_eq!(last(5), Some(Some(100.0)));
    assert_eq!(last(7), Some(Some(100.0)));
    assert_eq!(last(10), Some(Some(40.0)), "a definite grid row");
    // The stretch scope ends with its relayout (`indefinite_stretch_scope`).
    assert_eq!(engine.indefinite_stretch_item.get(), None);
    assert_eq!(last(11), Some(Some(100.0)), "abspos insets fix the height");
    assert_eq!(last(12), Some(Some(60.0)), "a definite flex basis in an indefinite column");
    // §9.4 step 11: a stretch that changes the size is definite in an
    // indefinite row, nested or not (Chrome 157: 50).
    assert_eq!(last(13), Some(Some(50.0)), "stretched beside a taller sibling");
    assert_eq!(last(14), Some(Some(50.0)), "nested in a stretched flex item");
    // Known difference: the lone middle item is re-laid at its forced
    // (unchanged) height, whose single-line row then stretches id 15 as
    // definite; Chrome skips that relayout and reports null.
    assert_eq!(last(15), Some(Some(0.0)));
}


/// §4.1: the auto block size sizes a box in every context: an abspos box
/// (unless its insets fix the size), a float (a vertical float's width
/// is its block size, so it drops below a float it no longer fits beside)
/// and a vertical flex item, whose block size is its flex base size (WPT
/// `auto-block-size/absolute`, `floats`, `flex`).
#[test]
fn layout_api_auto_block_size_in_abspos_float_and_flex_contexts() {
    let (doc, _) = laid_out(r#"<style>.t{display:layout(fixed)} .c{position:relative;width:200px;height:200px;border:2px solid}
        .a{position:absolute} .w{width:100px} .h{height:100px;writing-mode:vertical-rl}</style>
        <div class=c id=c1><div id=a1 class="t a w" style="bottom:0"></div></div>
        <div class=c><div id=a2 class="t a w" style="top:0;bottom:0"></div></div>
        <div class=c><div id=a3 class="t a h" style="left:0"></div></div>
        <div class=c><div id=a4 class="t a h" style="left:0;right:0"></div></div>
        <div id=fc style="width:150px;border:2px solid"><div id=f1 class="t w" style="float:left"></div>
        <div id=f2 class="t h" style="float:right"></div></div>
        <div id=x style="display:flex;width:300px;border:2px solid"><div id=x1 class="t h" style="box-sizing:border-box;border:2px solid"></div>
        <div id=x2 class="t h" style="display:layout(half);box-sizing:border-box;border:2px solid;flex:1"></div></div>"#,
        &[definition("fixed", &[], &[]), definition("half", &[], &[])],
        Some(Box::new(|definition, _| Ok(FragmentResult {
            auto_block_size: if definition.name == "half" { 50.0 } else { 100.0 }, ..Default::default() }))));
    let size = |id| { let r = rect(&doc, id); (r.w, r.h) };
    assert_eq!(size("a1"), (100.0, 100.0));
    assert_eq!(rect(&doc, "a1").y - rect(&doc, "c1").y, 102.0, "bottom: 0");
    assert_eq!(size("a2"), (100.0, 200.0));
    assert_eq!(size("a3"), (100.0, 100.0));
    assert_eq!(size("a4"), (200.0, 100.0));
    assert_eq!(size("f1"), (100.0, 100.0));
    assert_eq!(size("f2"), (100.0, 100.0));
    assert_eq!(rect(&doc, "f2").y - rect(&doc, "f1").y, 100.0, "drops below");
    assert_eq!(size("x1"), (100.0, 100.0));
    assert_eq!(size("x2"), (200.0, 100.0));
}

/// A failed intrinsic-sizes callback keeps the box on flow layout in later
/// passes that reuse its intrinsic sizes (the failure is kept while they
/// are valid), and is dropped once they are invalidated and the callback
/// succeeds.
#[test]
fn layout_api_intrinsic_failure_is_stable_across_passes() {
    let fail = Rc::new(std::cell::Cell::new(true));
    struct Flaky(Rc<std::cell::Cell<bool>>);
    impl LayoutWorkletHost for Flaky {
        fn layout(&self, _: &LayoutDefinition, _: &mut dyn LayoutCall) -> Result<FragmentResult, ()> {
            Ok(FragmentResult { auto_block_size: 77.0, ..Default::default() })
        }
        fn intrinsic_sizes(&self, _: &LayoutDefinition, _: &mut dyn LayoutCall) -> Result<IntrinsicSizesResult, ()> {
            if self.0.get() { Err(()) } else { Ok(IntrinsicSizesResult { min_content_size: 40.0, max_content_size: 40.0 }) }
        }
    }
    let mut doc = parse_html(r#"<div id=d style="display:layout(flaky);width:max-content"><div style="width:30px;height:4px"></div></div>"#);
    doc.register_layout(definition("flaky", &[], &[])).unwrap();
    doc.set_layout_worklet_host(Some(Rc::new(Flaky(fail.clone()))));
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "d").h, 4.0, "flow layout");
    // Only the box's layout is dirty: its intrinsic sizes stay valid, and
    // the failure holds in the next pass.
    let id = doc.get_element_by_id("d").unwrap();
    doc.get_box_by_id_mut(id).unwrap().layout.layout_dirty = true;
    engine.layout(&mut doc, 800.0);
    assert_eq!(rect(&doc, "d").h, 4.0, "still flow");
    // Invalidating the intrinsic sizes asks again; the callback now
    // succeeds.
    fail.set(false);
    fn dirty(node: &mut WebCore) {
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        for child in node.children.iter_mut() { dirty(child); }
    }
    dirty(&mut doc.root);
    engine.layout(&mut doc, 800.0);
    assert_eq!((rect(&doc, "d").w, rect(&doc, "d").h), (40.0, 77.0));
}

/// §6.2.2: the callback's `baseline` is the box's baseline for every
/// baseline consumer: an inline-level `layout()` box in a line, a flex
/// item aligned by `align-items: baseline`, a table cell's baseline
/// (`vertical-align: baseline`) and a grid item. Each is compared with a
/// plain inline-block whose baseline (its bottom margin edge) is 30px
/// below its top, as the callback's is.
#[test]
fn layout_api_callback_baseline_serves_every_consumer() {
    let (doc, _) = laid_out(r#"<style>.b{display:inline layout(base);width:20px}
        .r{display:inline-block;width:10px;height:30px}</style>
        <div style="font-size:10px;line-height:10px">x<span id=i1 class=b></span><span id=r1 class=r></span></div>
        <div style="display:flex;align-items:baseline"><div id=i2 class=b style="display:layout(base)"></div><div><span id=r2 class=r></span></div></div>
        <table><tr><td style="vertical-align:baseline"><div id=i3 class=b style="display:layout(base)"></div></td>
        <td style="vertical-align:baseline"><span id=r3 class=r></span></td></tr></table>
        <div style="display:grid;grid-template-columns:auto auto;align-items:baseline"><div id=i4 class=b style="display:layout(base)"></div><div><span id=r4 class=r></span></div></div>"#,
        &[definition("base", &[], &[])],
        Some(Box::new(|_, _| Ok(FragmentResult { auto_block_size: 40.0, baseline: Some(30.0), ..Default::default() }))));
    for n in 1..=4 {
        let (laid, reference) = (rect(&doc, &format!("i{n}")), rect(&doc, &format!("r{n}")));
        assert_eq!(laid.h, 40.0, "{n}");
        assert_eq!(laid.y, reference.y, "context {n}: tops align when the baselines do");
    }
}

/// §4.2: `intrinsicSizes()` sizes shrink-to-fit abspos boxes and floats on
/// their inline axis, also vertical ones, whose inline size is a height
/// fit to the containing block's height (css-writing-modes-4 §7.3; WPT
/// `intrinsic-sizes/absolute`, `floats`); insets fix an abspos box's
/// height (`constraints/fixed-inline-size-absolute-top-bottom-vrl`).
#[test]
fn layout_api_intrinsic_sizes_fit_abspos_and_floats() {
    let (doc, _) = laid_out(r#"<style>.t{display:layout(sized)} .a{position:absolute} .v{writing-mode:vertical-rl}
        .c{position:relative;border:2px solid}</style>
        <div class=c style="width:300px;height:200px"><div id=a1 class="t a" style="height:100px;bottom:0"></div>
        <div id=a2 class="t a v" style="width:100px;right:0"></div></div>
        <div class=c style="width:25px;height:25px"><div id=a3 class="t a" style="height:25px;bottom:0"></div></div>
        <div class=c style="width:25px;height:25px"><div id=a4 class="t a v" style="width:25px;right:0"></div></div>
        <div class=c style="height:120px"><div id=a5 class="t a v" style="left:0;top:0;bottom:20px"></div></div>
        <div style="width:300px;height:100px"><div id=f1 class=t style="float:left;height:100px"></div>
        <div id=f2 class="t v" style="float:right;width:100px"></div></div>
        <div style="width:50px;height:50px"><div id=f3 class=t style="float:left;height:25px"></div>
        <div id=f4 class="t v" style="float:right;width:25px"></div></div>
        <div style="width:80px;height:80px"><div id=f5 class=t style="float:left;height:25px"></div>
        <div id=f6 class="t v" style="float:right;width:25px"></div></div>"#,
        &[definition("sized", &[], &[])],
        Some(Box::new(|_, _| Ok(FragmentResult { auto_block_size: 0.0, ..Default::default() }))));
    let size = |id| { let r = rect(&doc, id); (r.w, r.h) };
    assert_eq!(size("a1"), (100.0, 100.0));
    assert_eq!(size("a2"), (100.0, 100.0));
    assert_eq!(size("a3"), (50.0, 25.0));
    assert_eq!(size("a4"), (25.0, 50.0));
    assert_eq!(size("a5").1, 100.0);
    assert_eq!(size("f1"), (100.0, 100.0));
    assert_eq!(size("f2"), (100.0, 100.0));
    assert_eq!(size("f3"), (50.0, 25.0));
    assert_eq!(size("f4"), (25.0, 50.0));
    assert_eq!(size("f5"), (80.0, 25.0));
    assert_eq!(size("f6"), (25.0, 80.0));
}

