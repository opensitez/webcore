//! `min-height` / `max-height` intrinsic keywords (css-sizing-3 §3.1, §5).
//! In the block axis `min-content`, `max-content` and `fit-content` are the
//! box's automatic block size. Expected values are Chrome 154 border-box heights.

use super::harness::*;
use super::test_grid::find_by_id;

fn height(doc: &crate::types::Document, id: &str) -> f32 {
    find_by_id(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).layout.border_rect.h
}

#[test]
fn intrinsic_min_and_max_height_resolve_to_the_content_height() {
    let html = r#"<!doctype html><style>body{margin:0;font:20px/1 monospace}.c{border:2px solid}</style>
<div id=a class=c style="height:0;min-height:max-content"><div style="height:30px"></div>x</div>
<div id=b class=c style="height:0;min-height:min-content;box-sizing:border-box;padding:3px"><div style="height:30px"></div></div>
<div id=c class=c style="height:200px;max-height:fit-content"><div style="height:30px"></div></div>
<div id=d class=c style="display:flex;height:0;min-height:max-content"><div style="height:30px;width:10px"></div></div>
<div id=e class=c style="display:flex;flex-direction:column;height:0;min-height:max-content"><div style="height:30px;width:10px"></div><div style="height:30px;width:10px"></div></div>
<div id=f class=c style="display:grid;height:0;min-height:min-content"><div style="height:30px;width:10px"></div></div>
<div id=h class=c style="height:0;min-height:max-content;max-height:10px"><div style="height:30px"></div></div>
<div id=i class=c style="height:100px;max-height:min-content;min-height:50px"><div style="height:30px"></div></div>
<div style="display:flex;flex-direction:column;height:100px"><div id=j style="flex:0 0 0;min-height:min-content;overflow:hidden"><div style="height:30px"></div></div></div>
<div style="display:flex;flex-direction:column;height:10px"><div id=k style="flex:1 1 auto;height:100px;min-height:max-content;overflow:hidden"><div style="height:30px"></div></div></div>
<div style="display:flex;flex-direction:column;height:100px"><div id=l style="flex:1 1 auto;max-height:min-content"><div style="height:30px"></div></div></div>
<div id=m class=c style="height:5px;min-height:max-content"></div>
<div id=n class=c style="height:0;min-height:fit-content(5px)"><div style="height:30px"></div></div>"#;
    let doc = parse_and_layout(html, 800.0);
    for (id, want) in [("a", 54.0), ("b", 40.0), ("c", 34.0), ("d", 34.0), ("e", 64.0),
        ("f", 34.0), ("h", 34.0), ("i", 54.0), ("j", 30.0), ("k", 30.0), ("l", 30.0), ("m", 9.0),
        // Spec over Chrome: Chrome 154 has no `fit-content()` (4px there).
        ("n", 34.0)]
    {
        let got = height(&doc, id);
        assert!((got - want).abs() < 0.5, "#{id}: height {got}, Chrome {want}");
    }
}

/// Inline-blocks in a `font-size:0` paragraph (zero-height strut) shorten
/// their lines beside floats like any other line. Chrome 154 offsets.
#[test]
fn zero_font_size_lines_avoid_floats() {
    let html = r#"<!doctype html><style>body{margin:0} .ib{display:inline-block;width:50px;height:20px;background:green}</style>
<div style="width:300px"><div style="float:left;width:100px;height:50px;background:red"></div>
<p style="font-size:0;margin:0"><span id=a class=ib></span><span id=b class=ib></span><span id=c class=ib></span><span id=d class=ib></span><span id=e class=ib></span></p></div>
<div style="width:300px"><div style="float:right;width:100px;height:50px;background:red"></div>
<p style="font-size:0;margin:0"><span id=g class=ib></span> <span id=h class=ib></span></p></div>
<div style="width:300px"><div style="float:left;width:100px;height:50px;background:red"></div>
<p style="font-size:0;margin:0;text-align:center"><span id=i class=ib></span></p></div>
<div style="width:300px"><div style="float:left;width:100px;height:10px;background:red"></div>
<p style="font-size:0;margin:0"><span id=j class=ib style="width:250px"></span></p></div>"#;
    let doc = parse_and_layout(html, 800.0);
    for (id, x, y) in [("a", 100.0, 0.0), ("b", 150.0, 0.0), ("c", 200.0, 0.0), ("d", 250.0, 0.0),
        ("e", 100.0, 20.0), ("g", 100.0, 40.0), ("h", 150.0, 40.0), ("i", 125.0, 60.0), ("j", 0.0, 110.0)]
    {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((r.x - x).abs() < 0.5 && (r.y - y).abs() < 0.5,
            "#{id}: ({}, {}), Chrome ({x}, {y})", r.x, r.y);
    }
}

/// Grid-line integer math in `ex`/`ch` resolves with the measured font
/// (Arial 20px: ex 10.37px, ch 11.12px), not default ratios: Chrome 154 puts
/// `calc(10ex / 9px)` = 11.5 on line 12 where 0.5em ratios give 11.
#[test]
fn grid_line_math_uses_measured_font_metrics() {
    let html = r#"<!doctype html><style>body{margin:0;font:20px Arial}.g{display:grid;grid-template-columns:repeat(12,10px);grid-auto-rows:10px;width:120px}</style>
<div class=g><div id=a style="grid-column:calc(10ex / 9px) / span 1"></div></div>
<div class=g><div id=b style="grid-column:calc(10ex / 10px) / span 1"></div></div>
<div class=g><div id=c style="grid-column:calc(10ch / 11px) / span 1"></div></div>
<div class=g><div id=d style="grid-column:1 / span calc(10ex / 18px)"></div></div>"#;
    // A renderer, for its font system: the bare harness has no measured metrics.
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for (id, x, w) in [("a", 110.0, 10.0), ("b", 90.0, 10.0), ("c", 90.0, 10.0), ("d", 0.0, 60.0)] {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((r.x - x).abs() < 0.5 && (r.w - w).abs() < 0.5, "#{id}: x {} w {}, Chrome x {x} w {w}", r.x, r.w);
    }
}

/// `lh` placement math uses the measured `normal` line height (Arial 20px:
/// 23px, not the cascade's 1.2), and shrink-to-fit grids size their implicit
/// tracks from the refined placements before their first layout.
/// Subgrid items are refined too. Chrome 154: #a at 220, #b at 290, #c 120
/// wide, #d 60, #e 230, #f at 220, #g at 110.
#[test]
fn grid_line_lh_math_and_intrinsic_sizing_use_measured_metrics() {
    let html = r#"<!doctype html><style>body{margin:0;font:20px Arial}.g{display:grid;grid-template-columns:repeat(30,10px);grid-auto-rows:10px;width:300px}
.ig{display:inline-grid;grid-auto-columns:10px;grid-auto-rows:10px}.fl{float:left;display:grid;grid-auto-columns:10px;grid-auto-rows:10px}</style>
<div class=g><div id=a style="grid-column:calc(1lh / 1px) / span 1"></div></div>
<div class=g style="line-height:1.5"><div id=b style="grid-column:calc(1lh / 1px) / span 1"></div></div>
<div><div class=ig id=c><div style="grid-column:calc(10ex / 9px) / span 1"></div></div></div>
<div><div class=fl id=d><div style="grid-column:span calc(10ex / 18px)"></div></div></div>
<div style="clear:both"><div class=ig id=e><div style="grid-column:calc(1lh / 1px) / span 1"></div></div></div>
<div class=g><div style="display:grid;grid-template-columns:subgrid;grid-column:1/-1"><div id=f style="grid-column:calc(1lh / 1px) / span 1"></div></div></div>
<div class=g><div style="display:grid;grid-template-columns:subgrid;grid-column:1/-1"><div id=g style="grid-column:calc(10ex / 9px) / span 1"></div></div></div>"#;
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for (id, x, w) in [("a", 220.0, 10.0), ("b", 290.0, 10.0), ("c", 0.0, 120.0), ("d", 0.0, 60.0), ("e", 0.0, 230.0),
        ("f", 220.0, 10.0), ("g", 110.0, 10.0)] {
        let r = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((r.x - x).abs() < 0.5 && (r.w - w).abs() < 0.5, "#{id}: x {} w {}, Chrome x {x} w {w}", r.x, r.w);
    }
}

/// `width: min-content` on shrink-to-fit boxes (inline-block, inline-flex,
/// float). The keyword reads as `auto` to the shrink-to-fit relayout, which
/// forced the max-content candidate over it. Chrome 154: 59.8px, two lines.
#[test]
fn min_content_width_survives_shrink_to_fit_relayout() {
    let html = r#"<!doctype html><body style="font:25px Arial;margin:0">
<div><span id=a style="display:inline-block;width:min-content">hello world</span></div>
<div><div id=d style="display:inline-flex;width:min-content"><div>hello world</div></div></div>
<div><div id=e style="float:left;width:min-content">hello world</div></div>
<div style="clear:both"><span id=f style="display:inline-block;width:fit-content">hello world</span></div>"#;
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for (id, w, lines) in [("a", 59.8, 2.0), ("d", 59.8, 2.0), ("e", 59.8, 2.0), ("f", 119.5, 1.0)] {
        let rect = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((rect.w - w).abs() < 0.6 && (rect.h / 29.0 - lines).abs() < 0.2,
            "#{id}: {}x{}, Chrome {w} wide, {lines} lines of 29px", rect.w, rect.h);
    }
}

/// Auto repetitions in a grid's own intrinsic width: a percentage
/// `max-width` bounds them against the containing block, and spans over
/// `minmax(<length>, auto)` keep its fixed base at min-content while growing
/// its `auto` limit at max-content (WPT `grid-definition/grid-auto-repeat-
/// max-size-002`, `grid-auto-repeat-intrinsic-001`). Chrome 154 geometry.
#[test]
fn grid_auto_repeat_intrinsic_widths_use_percentage_limits_and_fixed_bases() {
    let html = r#"<!doctype html><style>body{margin:0}.w{width:600px;height:250px}
.g{display:grid;grid:repeat(auto-fill,50px)/repeat(auto-fill,100px);max-width:50%;max-height:80%}
.i{grid-column:-2;grid-row:-2}
.a{display:grid;grid-template-columns:repeat(auto-fill,10px) minmax(60px,auto);border:2px solid}
</style>
<div class=w><div class=g id=a style="width:min-content;height:min-content"><div class=i id=ai></div></div></div>
<div class=w><div class=g id=b style="width:max-content"><div class=i id=bi></div></div></div>
<div class=a id=c style="width:min-content"><div style="grid-column:1/-1;width:100px;height:20px"></div><div id=ci style="grid-column:2/3;height:5px"></div></div>
<div class=a id=d style="width:max-content"><div style="grid-column:1/-1;width:100px;height:20px"></div><div id=di style="grid-column:4/5;height:5px"></div></div>"#;
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for (id, x, y, w, h) in [("a", 0.0, 0.0, 300.0, 200.0), ("ai", 200.0, 150.0, 100.0, 50.0),
        ("b", 0.0, 250.0, 300.0, 200.0), ("bi", 200.0, 400.0, 100.0, 50.0),
        ("c", 0.0, 500.0, 74.0, 29.0), ("ci", 12.0, 522.0, 60.0, 5.0),
        ("d", 0.0, 529.0, 104.0, 29.0), ("di", 32.0, 551.0, 10.0, 5.0)]
    {
        let b = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((b.x - x).abs() < 0.5 && (b.y - y).abs() < 0.5 && (b.w - w).abs() < 0.5 && (b.h - h).abs() < 0.5,
            "#{id}: {:?}, Chrome {x},{y} {w}x{h}", b);
    }
}

/// Auto-placement inside a subgrid with integer-math spans, and an item on a
/// negative line that adds an implicit prefix row on the subgrid's own
/// (independent) row axis: the cursor starts in that prefix row
/// (css-grid-1 §8.5; css-grid-2 §9). Chrome 154 geometry.
#[test]
fn subgrid_auto_placement_with_line_math_and_implicit_prefix_rows() {
    let html = r#"<!doctype html><style>body{margin:0;font:20px Arial}.g{display:grid;grid-template-columns:repeat(6,10px);grid-auto-rows:10px;width:60px}
.s{display:grid;grid-template-columns:subgrid;grid-column:1/-1;grid-template-rows:10px;grid-auto-rows:10px}
.s>div{min-height:10px}</style>
<div class=g><div class=s>
<div id=a style="grid-column:span calc(2 * 1)"></div><div id=b style="grid-column:span calc(3 * 1)"></div><div id=c style="grid-column:span calc(10ex / 18px)"></div>
<div id=d style="grid-row:calc(-3 * 1);grid-column:2"></div></div></div>"#;
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for (id, x, y, w) in [("a", 20.0, 0.0, 20.0), ("b", 0.0, 10.0, 30.0), ("c", 0.0, 20.0, 60.0), ("d", 10.0, 0.0, 10.0)] {
        let b = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((b.x - x).abs() < 0.5 && (b.y - y).abs() < 0.5 && (b.w - w).abs() < 0.5,
            "#{id}: {},{} {}, Chrome {x},{y} {w}", b.x, b.y, b.w);
    }
}

/// A column subgrid spanning flexible tracks contributes its items, not its
/// own (ignored) `width`, to the parent's intrinsic size: a 10x25 item in
/// `repeat(10, minmax(0, 1fr))` / `repeat(4, minmax(0, 1fr))` makes the
/// inline grid 100x100 (WPT `subgrid/contribution-size-flex-tracks-001`).
#[test]
fn column_subgrid_items_size_flexible_parent_tracks() {
    let html = r#"<!doctype html><style>body{margin:0}
.grid{display:inline-grid;grid-template:repeat(4,minmax(0,1fr))/repeat(10,minmax(0,1fr))}
.subgrid{width:50px;height:50px;display:grid;grid-row:1/-1;grid-column:1/-1;grid-template:subgrid/subgrid}
.item{width:10px;height:25px}</style>
<div class=grid id=g><div class=subgrid id=s><div class=item></div></div></div>"#;
    let mut r = crate::Renderer::new();
    let doc = r.load_html(html, 800.0);
    for id in ["g", "s"] {
        let b = find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((b.w - 100.0).abs() < 0.5 && (b.h - 100.0).abs() < 0.5, "#{id}: {b:?}, expected 100x100");
    }
}
