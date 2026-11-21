//! Layout work on deeply nested pages must grow linearly with depth.
//! Each nesting family (and the ten-family mixed cycle) is laid out at two
//! depths; the layout calls and uncached intrinsic-size computations per
//! added level must stay bounded, not double per level.
//!
//! `probe_deep_layout_growth` (ignored) prints calls/intrinsics/ms per depth:
//! `--ignored --exact --nocapture tests::test_deep_layout_perf::probe_deep_layout_growth`
//! (`WC_PERF_DEPTHS=10,20,40`, `WC_PERF_FAMILIES=mixed,flex`).

use super::test_stack_depth::{nest, FAMILIES};
use crate::layout::{perf, LayoutEngine};

struct RestorePerf(bool);
impl Drop for RestorePerf {
    fn drop(&mut self) { if !self.0 { perf::disable(); } }
}

fn page(family: &str, depth: usize) -> String {
    if family == "mixed" {
        let mut open = String::new();
        let mut close = String::new();
        for i in 0..depth {
            open.push_str(FAMILIES[i % 10].1);
            close.insert_str(0, FAMILIES[i % 10].2);
        }
        nest(&open, &close, 1)
    } else {
        let (_, open, close) = FAMILIES.iter().find(|f| f.0 == family).expect("family");
        nest(open, close, depth)
    }
}

/// Work of one first layout of a nested page.
pub(crate) struct Work {
    /// `layout_box` entries (cache hits included).
    pub calls: usize,
    /// Executed (not reused) box layouts, summed and per box at most.
    pub executes: usize,
    pub max_executes_per_box: usize,
    /// Uncached min-/max-content computations.
    pub intrinsic: u32,
    /// Descendant visits to find a clamped line for scrollable overflow.
    pub overflow_clamp_visits: usize,
    pub overflow_clamp_preflight: usize,
    pub translation_visits: usize,
    pub dirty_visits: usize,
    pub finalize_visits: usize,
    pub first_baseline_visits: usize,
    pub last_baseline_visits: usize,
    pub ms: f32,
}

pub(crate) fn work_for(html: &str) -> Work {
    let _restore = RestorePerf(perf::is_enabled());
    perf::enable();
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    perf::reset();
    let translation_before = crate::layout::shift_rect_visit_count();
    let started = std::time::Instant::now();
    let ((), recorded) = crate::frame::inset_animation_work_tests::measure(|| engine.layout(&mut doc, 400.0));
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    let executes = recorded.iter().filter(|((kind, _), _)| *kind == "execute");
    Work {
        calls: engine.layout_call_count(),
        executes: executes.clone().map(|(_, n)| n).sum(),
        max_executes_per_box: executes.map(|(_, n)| *n).max().unwrap_or(0),
        intrinsic: perf::counters().intrinsic_calls,
        overflow_clamp_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "overflow-clamp-visit").then_some(count)).sum(),
        overflow_clamp_preflight: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "overflow-clamp-preflight").then_some(count)).sum(),
        translation_visits: crate::layout::shift_rect_visit_count() - translation_before,
        dirty_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "dirty-visit").then_some(count)).sum(),
        finalize_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "finalize-visit").then_some(count)).sum(),
        first_baseline_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "first-baseline-visit").then_some(count)).sum(),
        last_baseline_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "last-baseline-visit").then_some(count)).sum(),
        ms,
    }
}

/// The same counts through `EngineFrame::update_frame` (the browser path).
pub(crate) fn frame_work_for(html: &str) -> Work {
    let _restore = RestorePerf(perf::is_enabled());
    perf::enable();
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 400.0, 400.0);
    frame.engine.reset_layout_call_count();
    perf::reset();
    let translation_before = crate::layout::shift_rect_visit_count();
    let started = std::time::Instant::now();
    let (_, recorded) = crate::frame::inset_animation_work_tests::measure(|| frame.update_frame());
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    let executes = recorded.iter().filter(|((kind, _), _)| *kind == "execute");
    Work {
        calls: frame.engine.layout_call_count(),
        executes: executes.clone().map(|(_, n)| n).sum(),
        max_executes_per_box: executes.map(|(_, n)| *n).max().unwrap_or(0),
        intrinsic: perf::counters().intrinsic_calls,
        overflow_clamp_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "overflow-clamp-visit").then_some(count)).sum(),
        overflow_clamp_preflight: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "overflow-clamp-preflight").then_some(count)).sum(),
        translation_visits: crate::layout::shift_rect_visit_count() - translation_before,
        dirty_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "dirty-visit").then_some(count)).sum(),
        finalize_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "finalize-visit").then_some(count)).sum(),
        first_baseline_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "first-baseline-visit").then_some(count)).sum(),
        last_baseline_visits: recorded.iter().filter_map(|((kind, _), count)|
            (*kind == "last-baseline-visit").then_some(count)).sum(),
        ms,
    }
}

/// The page of `stack/r2/gen.py mixed`: its cycle order, with `#deep`.
pub(crate) fn gen_mixed(depth: usize) -> String {
    const L: [(&str, &str); 10] = [("<div>", "</div>"), ("<span>a ", "</span>"),
        ("<div style=display:flex>", "</div>"), ("<table><tr><td>", "</td></tr></table>"),
        ("<ul><li>", "</li></ul>"), ("<div style=display:grid>", "</div>"),
        ("<div style=position:relative>", "</div>"), ("<div style=position:absolute>", "</div>"),
        ("<div style=display:inline-block>", "</div>"), ("<div style=float:left>", "</div>")];
    let mut html = String::from("<!doctype html><style>body{margin:0;font-size:4px;line-height:4px}\
        td,ul,li{margin:0;padding:0}ul{list-style:none}.deep{color:rgb(0,128,0)}</style>");
    for i in 0..depth { html.push_str(L[i % 10].0); }
    html.push_str("<p class=deep id=deep>x</p><i id=leaf style=\"display:inline-block;width:20px;\
        height:20px;background:rgb(0,0,255)\"></i>");
    for i in (0..depth).rev() { html.push_str(L[i % 10].1); }
    html
}

/// A cycle of `FAMILIES` names joined by `+` (`table+grid`), `depth` levels.
fn cycle_page(cycle: &str, depth: usize) -> String {
    let parts: Vec<_> = cycle.split('+')
        .map(|name| FAMILIES.iter().find(|f| f.0 == name).expect("family")).collect();
    let mut open = String::new();
    let mut close = String::new();
    for i in 0..depth {
        open.push_str(parts[i % parts.len()].1);
        close.insert_str(0, parts[i % parts.len()].2);
    }
    nest(&open, &close, 1)
}

/// Executes per box with its tag and display, for `WC_PERF_DUMP=1`.
fn dump(html: &str) {
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    let ((), recorded) = crate::frame::inset_animation_work_tests::measure(|| engine.layout(&mut doc, 400.0));
    fn walk(node: &crate::types::WebCore, depth: usize, recorded: &crate::frame::inset_animation_work_tests::Work) {
        let n = recorded.get(&("execute", node.node_id)).copied().unwrap_or(0);
        if n > 0 {
            println!("DUMP {:>3} {:>6} {} {:?} {:?}", depth, n, node.tag, node.used_display(), node.style.box_.position);
        }
        for child in &node.children { walk(child, depth + 1, recorded); }
    }
    walk(&doc.root, 0, &recorded);
}

fn work(family: &str, depth: usize) -> Work {
    let html = if family == "gen" { gen_mixed(depth) }
        else if family.contains('+') { cycle_page(family, depth) } else { page(family, depth) };
    if std::env::var_os("WC_PERF_DUMP").is_some() { dump(&html); }
    if std::env::var_os("WC_PERF_FRAME").is_some() { frame_work_for(&html) } else { work_for(&html) }
}

#[test]
#[ignore]
fn probe_deep_layout_growth() {
    let depths: Vec<usize> = std::env::var("WC_PERF_DEPTHS").ok()
        .map(|v| v.split(',').filter_map(|d| d.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![10, 20, 30, 40]);
    let families: Vec<String> = std::env::var("WC_PERF_FAMILIES").ok()
        .map(|v| v.split(',').map(str::to_string).collect())
        .unwrap_or_else(|| std::iter::once("mixed".to_string())
            .chain(FAMILIES.iter().map(|f| f.0.to_string())).collect());
    for family in &families {
        for &depth in &depths {
            let w = work(family, depth);
            println!("PERF {family:<13} depth {depth:>5} calls {:>9} executes {:>9} max/box {:>7} intrinsic {:>9} {:>10.1}ms clamp visits {} preflight {}",
                w.calls, w.executes, w.max_executes_per_box, w.intrinsic, w.ms,
                w.overflow_clamp_visits, w.overflow_clamp_preflight);
            println!("WALKS {family:<12} depth {depth:>5} translate {:>6} dirty {:>6} finalize {:>6}",
                w.translation_visits, w.dirty_visits, w.finalize_visits);
            println!("BASELINES {family:<12} depth {depth:>5} first {:>6} last {:>6}",
                w.first_baseline_visits, w.last_baseline_visits);
        }
    }
}

#[test]
fn unclamped_nested_layout_looks_for_retained_clamp_lines_once() {
    let depth = 64;
    for family in ["block", "flex", "list", "inline"] {
        let work = work_for(&page(family, depth));
        assert_eq!(work.overflow_clamp_visits, 0, "{family}");
        assert!(work.overflow_clamp_preflight > 0 && work.overflow_clamp_preflight <= 3 * depth,
            "{family}: {} preflight visits", work.overflow_clamp_preflight);
    }
}

pub(crate) fn geometry(node: &crate::types::WebCore, out: &mut Vec<String>) {
    use crate::types::Display;
    let l = &node.layout;
    // `layout.baseline` of text, inline and table-section boxes is never
    // assigned, only moved by `shift_rects`, so it counts how often a box was
    // shifted (an incremental relayout and a fresh one differ there too).
    // Blocks and atomic inlines keep a real baseline and are compared.
    let history = node.is_text_node() || matches!(node.used_display(), Display::Inline
        | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup | Display::TableRow);
    let baseline = if history { None } else { Some(l.baseline) };
    out.push(format!("{} {:?} {:?} {:?} {:?} {:?}", node.tag, l.margin_rect, l.border_rect, l.content_rect,
        l.line_cache.iter().map(|line| (line.x, line.y, line.width, line.height)).collect::<Vec<_>>(), baseline));
    for child in &node.children { geometry(child, out); }
}

fn laid_out(html: &str, memo: bool) -> Vec<String> {
    let _memo = crate::layout::two_pass_memo::DisableTwoPassMemo::new(!memo);
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let mut out = Vec::new();
    geometry(&doc.root, &mut out);
    out
}

/// The stack lane's 10-family cycle (flex > table, relative > absolute,
/// inline-block, float) multiplied the work by 6 per cycle: 1296 layouts of
/// one box at depth 40. Each box is now laid out a bounded number of times.
#[test]
fn nested_two_pass_boxes_are_laid_out_a_bounded_number_of_times() {
    let hits = crate::layout::two_pass_memo::hits();
    let w20 = work_for(&gen_mixed(20));
    let w40 = work_for(&gen_mixed(40));
    assert!(crate::layout::two_pass_memo::hits() > hits, "the memo answers re-entered boxes");
    assert!(w40.max_executes_per_box <= 8, "max layouts of one box at depth 40: {}", w40.max_executes_per_box);
    assert!(w40.executes <= 3 * w20.executes, "executes 20 -> 40: {} -> {}", w20.executes, w40.executes);
    assert!(w40.calls <= 3 * w20.calls, "calls 20 -> 40: {} -> {}", w20.calls, w40.calls);
    // Every single family stays linear in layouts too.
    for (name, _, _) in FAMILIES.iter() {
        let (a, b) = (work(name, 15), work(name, 30));
        assert!(b.executes <= 3 * a.executes.max(1), "{name}: executes 15 -> 30: {} -> {}", a.executes, b.executes);
    }
}

/// The memo changes how often boxes are laid out, never where they end up.
#[test]
fn two_pass_memo_keeps_geometry_identical() {
    let mut pages: Vec<String> = FAMILIES.iter().map(|f| page(f.0, 12)).collect();
    pages.push(gen_mixed(24));
    pages.push(cycle_page("flex+table", 10));
    pages.push(cycle_page("relative+absolute+inline-block", 12));
    pages.push(cycle_page("float+inline-block+flex", 12));
    pages.push(cycle_page("absolute+float", 10));
    pages.push(cycle_page("inline+float", 10));
    pages.push(cycle_page("inline+inline-block", 10));
    pages.push(cycle_page("inline+inline-block+inline+float", 12));
    pages.push("<div style='display:flex;height:40px'><table><tr><td><div style='height:50%'>\
        <span style='display:inline-block'>a b c</span></div></td></tr></table><div>x</div></div>".into());
    pages.push("<div style='display:flex'><div style='display:table'>a</div><div style='height:30px'>b</div></div>".into());
    for html in &pages {
        assert_eq!(laid_out(html, true), laid_out(html, false), "{html}");
    }
}

/// A style change under a box whose two passes were memoized still lays it
/// out again, and the result is the same as a fresh layout of the new page.
#[test]
fn style_change_under_memoized_box_relays_out() {
    let page = |width: u32| gen_mixed(24).replace("width:20px", &format!("width:{width}px"));
    let geometry_of = |frame: &crate::frame::EngineFrame| { let mut out = Vec::new(); geometry(&frame.doc.root, &mut out); out };
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&page(20)), 400.0, 400.0);
    frame.update_frame();
    let leaf = frame.doc.get_element_by_id("leaf").unwrap();
    frame.doc.set_attribute(leaf, "style", "display:inline-block;width:60px;height:20px;background:rgb(0,0,255)");
    frame.update_frame();
    let mut fresh = crate::frame::EngineFrame::new(crate::parse_html(&page(60)), 400.0, 400.0);
    fresh.update_frame();
    assert_eq!(geometry_of(&frame), geometry_of(&fresh));
    let width = frame.doc.get_node(leaf).unwrap().layout.border_rect.w;
    assert_eq!(width, 60.0);
}

/// Nested absolutely positioned boxes take the one-pass (intrinsic-first)
/// shrink-to-fit path now that out-of-flow descendants no longer disqualify
/// it; the geometry equals the two-pass reference.
#[test]
fn nested_positioned_one_pass_matches_two_pass_reference() {
    let pages = [
        page("absolute", 12),
        cycle_page("relative+absolute", 12),
        cycle_page("absolute+block+inline", 12),
        // Auto insets: static positions inside the shrink-to-fit ancestor.
        "<div style='position:absolute'>first line<div>block</div>\
         <div style='position:absolute'>static one</div>tail text\
         <div style='position:absolute'><div style='position:absolute'>deep static</div>x y</div></div>".to_string(),
        // Percentage widths and insets against the shrink-to-fit ancestor.
        "<div style='position:absolute;left:10px'>some words here\
         <div style='position:absolute;width:50%;left:25%;top:10%'>half wide</div>\
         <div style='position:absolute;right:10%;bottom:0;width:30%'>right</div></div>".to_string(),
        // A fixed descendant.
        "<div style='position:absolute;top:5px'>outer text<div style='position:fixed;left:3px;top:4px'>fixed\
         <div style='position:absolute;width:40%'>in fixed</div></div><p>after</p></div>".to_string(),
        // An inline-level abspos inside text.
        "<div style='position:absolute'>before <span style='position:absolute'>inline abs</span> after \
         <i style='position:absolute;display:inline-block;width:20%'>ib</i> end</div>".to_string(),
        "<div style='position:relative'><div style='position:absolute'>a b<div style='position:absolute;left:5px'>\
         c d e<div style='position:fixed'>f</div></div><div>gh ij</div></div></div>".to_string(),
    ];
    for html in &pages {
        let actual = crate::layout::with_positioned_two_pass(false, || laid_out(html, true));
        let reference = crate::layout::with_positioned_two_pass(true, || laid_out(html, true));
        assert_eq!(actual, reference, "{html}");
    }
    let (a, b) = (work("absolute", 20), work("absolute", 40));
    assert!(b.executes <= 3 * a.executes, "absolute executes 20 -> 40: {} -> {}", a.executes, b.executes);
}

/// An atomic inline or float inside an inline wrapper (`<span>a <float>`) is
/// laid out by `prelayout_nested_inline_blocks` (natural pass, then
/// shrink-to-fit). Without the memo each level laid the next one out twice:
/// max layouts of one box 32/1024/32768 at depth 10/20/30.
#[test]
fn nested_atomics_in_inline_wrappers_are_laid_out_a_bounded_number_of_times() {
    for cycle in ["inline+float", "inline+inline-block", "inline+inline-block+inline+float"] {
        let (a, b) = (work(cycle, 12), work(cycle, 24));
        assert!(b.max_executes_per_box <= 8, "{cycle}: max layouts of one box at depth 24: {}",
            b.max_executes_per_box);
        assert!(b.executes <= 3 * a.executes.max(1), "{cycle}: executes 12 -> 24: {} -> {}",
            a.executes, b.executes);
    }
}

/// Work counters for real pages (`WC_PERF_PAGES` = file of absolute paths):
/// load (cascade + layout), a full relayout with every box dirty, and one
/// paint. Prints node count, layout entries/executes, the box laid out most
/// often, uncached intrinsic computations and the most measured box.
/// `--ignored --exact --nocapture tests::test_deep_layout_perf::probe_page_work`
#[test]
#[ignore]
fn probe_page_work() {
    let list = std::fs::read_to_string(std::env::var("WC_PERF_PAGES").expect("set WC_PERF_PAGES")).unwrap();
    let fonts = webcanvas::fonts::new_font_system();
    let (locale, db) = (fonts.locale().to_string(), fonts.db().clone());
    let _restore = RestorePerf(perf::is_enabled());
    perf::enable();
    for path in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let Ok(html) = std::fs::read_to_string(path) else { println!("PAGE-MISSING {path}"); continue };
        let dir = std::path::Path::new(path).parent().unwrap().display().to_string();
        let base = format!("file://{dir}/");
        let mut renderer = crate::Renderer::from_font_system(
            cosmic_text::FontSystem::new_with_locale_and_db(locale.clone(), db.clone()));
        let report = |phase: &str, ms: f32, recorded: &crate::frame::inset_animation_work_tests::Work,
            doc: &crate::types::Document| {
            let count = |kind: &str| recorded.iter().filter(|((k, _), _)| *k == kind).map(|(_, n)| *n).sum::<usize>();
            let top = |kinds: &[&str]| {
                let mut per: std::collections::HashMap<u32, usize> = Default::default();
                for ((k, id), n) in recorded { if kinds.contains(k) { *per.entry(*id).or_default() += n; } }
                per.into_iter().max_by_key(|(_, n)| *n).map(|(id, n)| {
                    let tag = doc.get_node(id).map(|node| node.tag.clone()).unwrap_or_default();
                    format!("{n}x#{id}<{tag}>")
                }).unwrap_or_default()
            };
            let mut nodes = 0usize;
            crate::tests::harness::walk_boxes(&doc.root, &mut |_| nodes += 1);
            let c = perf::counters();
            let p = crate::layout::intrinsic_measurement::pass_stats();
            println!("PAGE {phase:<8} nodes {nodes:>6} entries {:>7} executes {:>7} top-exec {:<22} \
                min+max-req {:>8} uncached {:>8} top-uncached {:<22} text {:>7} {ms:>9.1}ms {}",
                count("entry"), count("execute"), top(&["execute"]),
                count("min-request") + count("max-request"), c.intrinsic_calls, top(&["min-uncached", "max-uncached"]),
                c.text_measure_calls, path.rsplit('/').next().unwrap_or(path));
            println!("PASSMEMO {phase:<8} hits {} stale {} peak-entries {} peak-arcs {} (~{} KiB) newly-shared {}",
                p.hits, p.stale, p.peak_entries, p.peak_arcs,
                p.peak_bytes() / 1024, p.newly_shared);
        };
        perf::reset();
        crate::layout::intrinsic_measurement::reset_pass_stats();
        let started = std::time::Instant::now();
        let (mut doc, recorded) = crate::frame::inset_animation_work_tests::measure(||
            renderer.load_html_with_base(&html, &base, 800.0, 600.0));
        report("load", started.elapsed().as_secs_f32() * 1000.0, &recorded, &doc);
        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
        perf::reset();
        crate::layout::intrinsic_measurement::reset_pass_stats();
        let started = std::time::Instant::now();
        let ((), recorded) = crate::frame::inset_animation_work_tests::measure(||
            renderer.layout_engine().layout(&mut doc, 800.0));
        report("relayout", started.elapsed().as_secs_f32() * 1000.0, &recorded, &doc);
        let mut pixmap = tiny_skia::Pixmap::new(800, 600).unwrap();
        let started = std::time::Instant::now();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        println!("PAGE paint    {:>9.1}ms {}", started.elapsed().as_secs_f32() * 1000.0,
            path.rsplit('/').next().unwrap_or(path));
    }
}

/// Uncached min-/max-content computations of the box measured most often.
fn max_uncached_per_box(html: &str) -> (usize, usize) {
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    let ((), recorded) = crate::frame::inset_animation_work_tests::measure(|| engine.layout(&mut doc, 400.0));
    let mut per: std::collections::HashMap<u32, usize> = Default::default();
    for ((kind, id), n) in &recorded {
        if matches!(*kind, "min-uncached" | "max-uncached") { *per.entry(*id).or_default() += n; }
    }
    (per.values().copied().max().unwrap_or(0), per.values().sum())
}

/// Each nested shrink-to-fit level (float, inline-block, table cell, grid
/// item) measured its whole subtree during its own layout, so a box deep in
/// the page was measured once per ancestor: O(depth^2) computations, 59k at
/// 140 nested floats. The per-pass intrinsic memo measures each box a
/// bounded number of times, whatever the depth.
#[test]
fn nested_intrinsic_sizing_is_bounded_per_box() {
    // Grid and table stop at 70 levels: deeper, a debug test thread's 2 MiB
    // stack (or the shared depth limit, a table being four boxes deep per
    // level) cuts the page, and a cut computation is never reused.
    for (family, deep_depth) in [("float", 140), ("inline-block", 140), ("table", 70), ("grid", 70)] {
        let (shallow, total_shallow) = max_uncached_per_box(&page(family, deep_depth / 4));
        let (deep, total_deep) = max_uncached_per_box(&page(family, deep_depth));
        assert!(deep <= 8, "{family}: uncached computations of one box at depth {deep_depth}: {deep} \
            (at {}: {shallow})", deep_depth / 4);
        assert!(total_deep <= 6 * total_shallow.max(1),
            "{family}: total uncached {} -> {deep_depth}: {total_shallow} -> {total_deep}", deep_depth / 4);
    }
}

fn laid_out_intrinsic(html: &str, memo: bool) -> Vec<String> {
    let _memo = crate::layout::intrinsic_measurement::DisableIntrinsicPassMemo::new(!memo);
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let mut out = Vec::new();
    geometry(&doc.root, &mut out);
    out
}

/// The pass memo changes how often widths are computed, never the result:
/// nested families, percentage bases, ratios, multicol, grid repeats inside
/// a float, flex stretch, empty cells and container queries.
#[test]
fn intrinsic_pass_memo_keeps_geometry_identical() {
    let mut pages: Vec<String> = FAMILIES.iter().map(|f| page(f.0, 12)).collect();
    pages.push(gen_mixed(24));
    pages.push(cycle_page("float+table", 10));
    pages.push(cycle_page("grid+float+inline-block", 12));
    pages.push(cycle_page("flex+float", 10));
    pages.push(cycle_page("inline+float", 10));
    pages.push("<div style='float:left'><div style='width:50%;padding:5%'>a b c d</div>\
        <div style='float:left;max-width:60%;display:grid;grid-template-columns:repeat(auto-fill,40px)'>\
        <i>x</i><i>y</i><i>z</i></div><img style='aspect-ratio:2/1;height:20px'></div>".into());
    pages.push("<div style='display:flex;height:40px'><div style='aspect-ratio:1/1'>a</div>\
        <div style='float:left'><span style='display:inline-block'>a b c</span></div></div>".into());
    pages.push("<div style='float:left'><div style='columns:2;column-gap:4px'>aaa bbb\
        <div style='column-span:all'>spanner wide text</div>ccc</div></div>".into());
    pages.push("<div style='float:left'><table style='empty-cells:hide;border-spacing:2px'><tr>\
        <td style='border:3px solid'></td><td style='border:1px solid'>a b</td></tr></table></div>".into());
    pages.push("<style>.c{container-type:inline-size;width:200px}@container (min-width:150px){.q{padding-left:30px}}</style>\
        <div class=c><div style='float:left'><span class=q style='display:inline-block'>a b c</span></div></div>".into());
    pages.push("<div style='display:grid;grid-template-columns:min-content auto'><div style='float:left'>\
        <span style='display:inline-block;width:max-content'>a b</span></div><div style='display:flex'>\
        <div style='margin:auto'>c d</div></div></div>".into());
    pages.push("<section style='writing-mode:vertical-rl;height:100px'><span>vertical</span>\
        <div style='writing-mode:horizontal-tb;display:inline-block'>orthogonal</div></section>\
        <section style='float:left'><div style='display:grid;grid-template-columns:min-content auto'>\
        <div>horizontal sibling</div><div>wide words</div></div></section>".into());
    for html in &pages {
        assert_eq!(laid_out_intrinsic(html, true), laid_out_intrinsic(html, false), "{html}");
    }
}

/// Spaces at the edges of an inline-block's own lines do not reach the line
/// around it (css-text-3 §4.1.1; Chrome 154 widths: `a<ib> b</ib>` equals
/// `a<ib>b</ib>`, `a<ib>b </ib>c` equals three letters), so the max-content
/// walk treats atomic inlines as opaque instead of descending into them.
#[test]
fn inline_block_edge_spaces_stay_inside_for_max_content() {
    let html = "<style>div{float:left;clear:left;font:16px monospace}</style>\
        <div id=a>a<span style=display:inline-block>b</span></div>\
        <div id=b>a<span style=display:inline-block> b</span></div>\
        <div id=c>a<span style=display:inline-block>b </span>c</div>\
        <div id=abc>abc</div>\
        <div id=e>a<span><span style=display:inline-block> b</span></span></div>\
        <div id=f>a<span style=display:inline-block></span> c</div><div id=sp>a c</div>";
    let doc = crate::tests::harness::parse_and_layout(html, 400.0);
    let w = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w;
    assert_eq!(w("b"), w("a"));
    assert_eq!(w("e"), w("a"));
    assert_eq!(w("c"), w("abc"));
    assert_eq!(w("f"), w("sp"));
}

/// `depth` levels of `open`/`close` around a block `<p id=deep>` and the
/// 20px inline-block `#leaf` (the stack lane's `gen.py` page for one family).
fn around_a_block(open: &str, close: &str, depth: usize) -> String {
    format!("<style>body{{margin:0;font-size:4px;line-height:4px}}</style>{}<p id=deep>x</p>\
        <i id=leaf style=\"display:inline-block;width:20px;height:20px\"></i>{}",
        open.repeat(depth), close.repeat(depth))
}

/// Executed layouts of elements with `tag`, and the laid-out document.
fn executes_of(html: &str, tag: &str) -> (usize, crate::types::Document) {
    let mut doc = crate::tests::harness::parse(html);
    let mut engine = LayoutEngine::new();
    let ((), recorded) = crate::frame::inset_animation_work_tests::measure(|| engine.layout(&mut doc, 400.0));
    let mut count = 0;
    crate::tests::harness::walk_boxes(&doc.root, &mut |node| {
        if node.tag == tag { count += recorded.get(&("execute", node.node_id)).copied().unwrap_or(0); }
    });
    (count, doc)
}

/// Inline wrappers around a block split around it (block-in-inline). Each
/// wrapper was laid out as a block container ("unit") by its parent's split
/// pass, and its own split pass flattened the whole rest of the chain again:
/// cubic in depth (release: 11.7 s at 300 `<span>a ` levels, 80 s at 512).
/// A wrapper inside a unit is now only flattened, so only the outermost one
/// is laid out on its own, whatever the depth; the block and the atomic
/// inside are still laid out.
#[test]
fn nested_inline_wrappers_around_a_block_are_flattened_not_laid_out_per_level() {
    for (open, close, tag) in [("<span>a ", "</span>", "span"), ("<b>", "</b>", "b")] {
        for depth in [10, 40] {
            let (wrappers, doc) = executes_of(&around_a_block(open, close, depth), tag);
            assert!(wrappers <= 2, "{tag} x{depth}: wrapper layouts {wrappers}");
            let rect = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
            assert_eq!((rect("leaf").w, rect("leaf").h), (20.0, 20.0), "{tag} x{depth}");
            assert_eq!(rect("deep").w, 400.0, "{tag} x{depth}");
            assert!(rect("leaf").y >= rect("deep").y + rect("deep").h, "{tag} x{depth}: leaf after the block");
        }
    }
}

/// A percentage width of an atomic inside nested split wrappers resolves
/// against the block container (CSS 2.1 §10.1), not a wrapper's padded box:
/// the old per-wrapper unit layout gave 30% of the `em` minus its 5% padding
/// (114 px). Chrome 154: 120 px.
#[test]
fn atomic_percentage_inside_nested_split_wrappers_uses_the_block_width() {
    let html = "<style>body{margin:0;font:10px/12px monospace}</style><span>a <em style='padding-left:5%'>b \
        <span>c<div>block</div><i id=i style='display:inline-block;width:30%'>w</i> d</span> e</em> f</span>";
    let doc = crate::tests::harness::parse_and_layout(html, 400.0);
    let i = doc.get_node(doc.get_element_by_id("i").unwrap()).unwrap();
    let w = i.layout.border_rect.w;
    assert!((w - 120.0).abs() < 0.01, "inline-block width {w}, Chrome 120");
}

/// Nested `relative > absolute` boxes: a relative box below an absolutely
/// positioned one sent it back to two passes (natural, then shrink-to-fit),
/// so each box was laid out once per absolute ancestor (max 22 layouts of
/// one box at depth 40, 1687 executes at 80). Relative offsets never feed
/// min/max-content, so the one-pass path applies; geometry equals the
/// two-pass reference.
#[test]
fn nested_relative_absolute_boxes_are_laid_out_a_bounded_number_of_times() {
    let (a, b) = (work("relative+absolute", 20), work("relative+absolute", 40));
    assert!(b.max_executes_per_box <= 8, "max layouts of one box at depth 40: {}", b.max_executes_per_box);
    assert!(b.executes <= 3 * a.executes, "executes 20 -> 40: {} -> {}", a.executes, b.executes);
    let pages = [
        cycle_page("relative+absolute", 12),
        cycle_page("absolute+relative+inline", 12),
        "<div style='position:absolute'>words <div style='position:relative;left:10%;top:-5%'>rel \
         <div style='position:absolute;right:0'>inner abs</div></div> tail \
         <span style='position:relative;left:3px'>rel span</span></div>".to_string(),
        "<div style='position:absolute'><div style='position:sticky;top:0'>sticky</div>\
         <div style='position:relative'>x</div></div>".to_string(),
    ];
    for html in &pages {
        let actual = crate::layout::with_positioned_two_pass(false, || laid_out(html, true));
        let reference = crate::layout::with_positioned_two_pass(true, || laid_out(html, true));
        assert_eq!(actual, reference, "{html}");
    }
}

/// Block-in-inline pages for comparing two binaries' (or two env settings')
/// layout and paint: prints every box's geometry and a pixel checksum.
/// `WC_PERF_SPLIT_PAGES` = optional file of absolute paths added to the set.
/// `--ignored --exact --nocapture tests::test_deep_layout_perf::probe_split_flow_dump`
#[test]
#[ignore]
fn probe_split_flow_dump() {
    let mut pages: Vec<(String, String)> = vec![
        ("span4".into(), around_a_block("<span>a ", "</span>", 4)),
        ("b4".into(), around_a_block("<b>", "</b>", 4)),
        ("padded".into(), around_a_block("<span style='padding:3px 7px;border:2px solid red;background:yellow'>ab ",
            "</span>", 3)),
        ("pct".into(), "<style>body{margin:0;font:10px/12px monospace}</style><span>a <em style='padding-left:5%'>b \
            <span>c<div>block</div><i style='display:inline-block;width:30%'>w</i> d</span> e</em> f</span>".into()),
        ("float".into(), "<span>a <b>b<span style='float:left'>fl</span><div>blk</div>c</b> d</span>".into()),
        ("links".into(), "<style>a{display:inline}div{margin:4px 0}</style><a href=#>card <span>title<div>body \
            text</div> after<div>second</div></span> tail</a><p>next</p>".into()),
        ("rel".into(), "<span style='position:relative;left:4px'>a <span style='position:relative;top:2px'>b\
            <div>blk</div>c</span>d</span>".into()),
        ("deep".into(), gen_mixed(30)),
    ];
    if let Ok(list) = std::env::var("WC_PERF_SPLIT_PAGES") {
        for path in std::fs::read_to_string(list).unwrap().lines().filter(|l| !l.trim().is_empty()) {
            pages.push((path.to_string(), std::fs::read_to_string(path.trim()).unwrap_or_default()));
        }
    }
    for (name, html) in pages {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 400.0);
        let mut out = Vec::new();
        geometry(&doc.root, &mut out);
        let mut pm = tiny_skia::Pixmap::new(400, 300).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let sum = pm.data().iter().enumerate().fold(0u64, |acc, (i, b)| acc.wrapping_mul(31).wrapping_add(*b as u64 ^ i as u64));
        for line in &out { println!("SPLIT {name} {line}"); }
        println!("SPLIT {name} PIXELS {sum:x}");
    }
}

/// Positioned children still count toward their container's scrollable
/// overflow, which is computed after they are laid out (the block pass's
/// finish is split around them): a nested chain of absolute boxes
/// overflowing a scroller, and a relative box holding one.
#[test]
fn positioned_overflow_reaches_the_scroll_extents_after_the_split_finish() {
    let html = "<style>body{margin:0}#s{overflow:auto;width:100px;height:100px;position:relative}\
        .a{position:absolute;left:10px;top:30px;width:50px;height:20px}</style>\
        <div id=s><div class=a><div class=a><div class=a style='left:150px'>x</div></div></div>\
        <div style='position:relative;height:10px'><div class=a style='top:200px'></div></div></div>";
    let doc = crate::tests::harness::parse_and_layout(html, 400.0);
    let s = doc.get_node(doc.get_element_by_id("s").unwrap()).unwrap();
    // Deepest chain: x 10+10+150 = 170, + 50 wide = 220; y 30*3 = 90 + 20.
    // The relative block's child: 200 + 20 = 220 below the scroller's top.
    assert_eq!((s.layout.scroll_width, s.layout.scroll_height), (220.0, 220.0));
}
