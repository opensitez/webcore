//! Stack cost per nesting level of each recursive pass (cascade, layout,
//! intrinsic sizing, paint, hit-test, SVG paint), measured as the stack
//! high-water mark: the region below the stack pointer is filled with a
//! pattern before the pass and scanned for the deepest overwritten byte
//! after it. Two depths give the bytes per level and the fixed base.
//!
//! `probe_stack_cost_per_level` (ignored) prints the table; run it with
//! `--ignored --exact --nocapture tests::test_stack_depth::probe_stack_cost_per_level`.

/// The stack this probe's thread gets; the guard (if any) must not trip.
const PROBE_STACK: usize = 48 * 1024 * 1024;
/// Bytes below the probe's frame that are filled and scanned.
const PAINTED: usize = 44 * 1024 * 1024;
const PATTERN: u8 = 0xA5;

/// Stack bytes `f` used below the caller's frame.
#[inline(never)]
fn high_water(f: impl FnOnce()) -> usize {
    let marker = 0u8;
    let top = (std::hint::black_box(&marker) as *const u8 as usize - 16 * 1024) & !7;
    let low = top - PAINTED;
    // Writing below the stack pointer inside this thread's own mapped stack:
    // nothing else uses that memory until `f` runs.
    for addr in (low..top).step_by(8) {
        unsafe { std::ptr::write_volatile(addr as *mut u64, u64::from_ne_bytes([PATTERN; 8])) };
    }
    run(f);
    let word = u64::from_ne_bytes([PATTERN; 8]);
    let mut addr = low;
    while addr < top && unsafe { std::ptr::read_volatile(addr as *const u64) } == word { addr += 8; }
    top + 16 * 1024 - addr
}

#[inline(never)]
fn run(f: impl FnOnce()) { f(); std::hint::black_box(()); }

/// Each one-level wrapper of a nesting family, with its closing tag.
pub(crate) const FAMILIES: [(&str, &str, &str); 12] = [
    ("block", "<div>", "</div>"),
    ("inline", "<span>a ", "</span>"),
    ("flex", "<div style=display:flex>", "</div>"),
    ("grid", "<div style=display:grid>", "</div>"),
    ("table", "<table><tr><td>", "</td></tr></table>"),
    ("list", "<ul><li>", "</li></ul>"),
    ("relative", "<div style=position:relative>", "</div>"),
    ("absolute", "<div style=position:absolute>", "</div>"),
    ("inline-block", "<div style=display:inline-block>", "</div>"),
    ("float", "<div style=float:left>", "</div>"),
    ("shrink-block", "<div style=width:max-content>", "</div>"),
    ("bold", "<b>", "</b>"),
];

/// `depth` levels of `open`/`close` around a 20px blue inline-block `#leaf`.
pub(crate) fn nest(open: &str, close: &str, depth: usize) -> String {
    let mut html = String::from("<style>body{margin:0;font-size:4px;line-height:4px}\
        td,ul,li{margin:0;padding:0}ul{list-style:none}</style>");
    html.push_str(&open.repeat(depth));
    html.push_str("<i id=leaf style=\"display:inline-block;width:20px;height:20px;background:rgb(0,0,255)\"></i>");
    html.push_str(&close.repeat(depth));
    html
}

/// High-water marks of each pass over one document:
/// (load = parse + cascade + first layout, relayout, paint, hit-test, cascade).
fn passes(html: &str) -> [usize; 5] {
    let mut renderer = crate::Renderer::new();
    let mut doc = None;
    let load = high_water(|| doc = Some(renderer.load_html(html, 400.0)));
    let mut doc = doc.unwrap();
    let relayout = high_water(|| renderer.layout_engine().layout(&mut doc, 333.0));
    let mut pm = tiny_skia::Pixmap::new(400, 400).unwrap();
    let paint = high_water(|| renderer.render(&mut doc, &mut pm, 1.0));
    let hit = high_water(|| { let _ = std::hint::black_box(doc.pointer_hit((5.0, 5.0), 0)); });
    let sheet = doc.stylesheet.clone();
    let cascade = high_water(|| crate::css::cascade::apply_cascade(&mut doc.root, &sheet, None, 16.0));
    [load, relayout, paint, hit, cascade]
}

#[test]
#[ignore]
fn probe_stack_cost_per_level() {
    let (d1, d2) = std::env::var("WC_STACK_DEPTHS").ok()
        .and_then(|v| { let (a, b) = v.split_once(',')?; Some((a.parse().ok()?, b.parse().ok()?)) })
        .unwrap_or((20usize, 60usize));
    let rows = std::thread::Builder::new().stack_size(PROBE_STACK).spawn(move || {
        let mut rows = Vec::new();
        let mut families: Vec<(String, String)> = FAMILIES.iter()
            .map(|(name, open, close)| (name.to_string(), format!("{open}\u{0}{close}"))).collect();
        let mixed_open: String = FAMILIES[..10].iter().map(|f| f.1).collect();
        let mixed_close: String = FAMILIES[..10].iter().rev().map(|f| f.2).collect();
        families.push(("mixed/10".into(), format!("{mixed_open}\u{0}{mixed_close}")));
        let started = std::time::Instant::now();
        for (name, pair) in families {
            let (open, close) = pair.split_once('\u{0}').unwrap();
            let (n1, n2) = if name == "mixed/10" { (d1 / 10, d2 / 10) } else { (d1, d2) };
            let a = passes(&nest(open, close, n1));
            let b = passes(&nest(open, close, n2));
            let per: Vec<usize> = (0..5).map(|i| b[i].saturating_sub(a[i]) / (n2 - n1)).collect();
            let row = format!("{name:<13} {:>8} {:>8} {:>8} {:>8} {:>8}   base {:>8} {:>8} {:>8} {:>8} {:>8}  {:>7.2}s",
                per[0], per[1], per[2], per[3], per[4], a[0], a[1], a[2], a[3], a[4], started.elapsed().as_secs_f32());
            println!("STACK {row}");
            rows.push(row);
        }
        // SVG paint: nested groups.
        let svg = |n: usize| format!("<svg width=100 height=100>{}<rect width=10 height=10 fill=blue/>{}</svg>",
            "<g>".repeat(n), "</g>".repeat(n));
        let a = passes(&svg(d1));
        let b = passes(&svg(d2));
        let per = |a: [usize; 5], b: [usize; 5]| (0..5).map(|i| format!("{:>8}", b[i].saturating_sub(a[i]) / (d2 - d1)))
            .collect::<Vec<_>>().join(" ");
        rows.push(format!("svg-g         {}   base paint {:>8}", per(a, b), a[2]));
        // SVG paint: a `<g><use>` reference chain (each level one `<g>` and
        // one `<use>` instance).
        let svg_use = |n: usize| {
            let mut s = String::from("<svg width=100 height=100><defs>");
            for level in 0..n { s.push_str(&format!("<g id=g{level}><use href='#g{}'/></g>", level + 1)); }
            s.push_str(&format!("<g id=g{n}><rect width=10 height=10 fill=blue /></g></defs><use href='#g0'/></svg>"));
            s
        };
        let a = passes(&svg_use(d1));
        let b = passes(&svg_use(d2));
        rows.push(format!("svg-use       {}   base paint {:>8}", per(a, b), a[2]));
        rows
    }).unwrap().join().unwrap();
    println!("STACK bytes/level  load relayout paint hit cascade   (depths {d1},{d2}; mixed/10 is per 10-element cycle)");
    for row in rows { println!("STACK {row}"); }
}

/// Probe (ignored) for attributing frames: loads, paints and hit-tests
/// `WC_STACK_DEPTH` (default 200) levels of the family `WC_STACK_FAMILY`
/// (a name from `FAMILIES`, or `mixed`) on a `WC_STACK_KIB` (default 2048)
/// thread. Run it under lldb: an overflow stops at the deepest frame.
#[test]
#[ignore]
fn probe_stack_family_on_small_thread() {
    let env = |name: &str, default: usize| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let (depth, kib) = (env("WC_STACK_DEPTH", 200), env("WC_STACK_KIB", 2048));
    let family = std::env::var("WC_STACK_FAMILY").unwrap_or_else(|_| "block".into());
    let html = if family == "mixed" {
        let open: String = FAMILIES[..10].iter().map(|f| f.1).collect();
        let close: String = FAMILIES[..10].iter().rev().map(|f| f.2).collect();
        nest(&open, &close, depth / 10)
    } else {
        let (_, open, close) = FAMILIES.iter().find(|f| f.0 == family).expect("family");
        nest(open, close, depth)
    };
    let leaf = stack_leaf_probe(html, kib);
    println!("STACK family {family} depth {depth} on {kib} KiB: leaf {:?} ink {:?} load {:?} total {:?}", leaf.0, leaf.1, leaf.2, leaf.3);
}

fn stack_leaf_probe(html: String, kib: usize) -> (
    crate::types::Rect, Option<(u8, u8, u8)>, std::time::Duration, std::time::Duration,
) {
    std::thread::Builder::new().stack_size(kib * 1024).spawn(move || {
        let started = std::time::Instant::now();
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 400.0);
        let loaded = started.elapsed();
        let mut pm = tiny_skia::Pixmap::new(400, 400).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let _ = doc.pointer_hit((5.0, 5.0), 0);
        let rect = doc.get_node(doc.get_element_by_id("leaf").unwrap()).unwrap().layout.border_rect;
        let ink = pm.pixel((rect.x + rect.w / 2.0) as u32, (rect.y + rect.h / 2.0) as u32)
            .map(|p| (p.red(), p.green(), p.blue()));
        (rect, ink, loaded, started.elapsed())
    }).unwrap().join().expect("overflowed or panicked")
}

#[test]
fn plain_inline_depth_240_paints_its_leaf_on_a_two_mebibyte_stack() {
    let (rect, ink, _, _) = stack_leaf_probe(nest("<span>a ", "</span>", 240), 2048);
    assert_eq!((rect.w, rect.h), (20.0, 20.0));
    assert_eq!(ink, Some((0, 0, 255)));
}

#[test]
fn nested_table_depth_80_paints_its_leaf_on_a_two_mebibyte_stack() {
    let html = nest("<table><tr><td>", "</td></tr></table>", 80);
    let (rect, ink, _, _) = stack_leaf_probe(html, 2048);
    assert_eq!(rect, crate::types::Rect::new(160.0, 160.0, 20.0, 20.0));
    assert_eq!(ink, Some((0, 0, 255)));
}

/// 1,000 nested divs, parsed: the parser caps the DOM like Blink (depth 513
/// counting `<html>` as 1), every div survives, and every one is laid out with
/// a non-zero box on this (default 2 MiB) test thread.
///
/// Ignored in debug builds: unoptimised layout takes about 9 KB per block
/// level (see `probe_stack_cost_per_level`), so 513 levels need about 4.6 MB.
/// That is more than a 2 MiB thread, and the stack guard stops descending
/// before it overflows.
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 513 block levels need ~4.6 MB of stack")]
fn thousand_parsed_nested_divs_are_capped_and_all_laid_out() {
    let html = format!("<style>div{{padding-left:1px;min-height:1px}}</style>{}x{}",
        "<div>".repeat(1000), "</div>".repeat(1000));
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&html, 2000.0);
    let mut divs = 0;
    let mut max_depth = 0;
    let mut stack = vec![(&doc.root, 1usize)];
    while let Some((node, depth)) = stack.pop() {
        if node.is_element() { max_depth = max_depth.max(depth); }
        if node.tag == "div" {
            divs += 1;
            let rect = node.layout.border_rect;
            assert!(rect.w > 0.0 && rect.h > 0.0, "div {divs} at depth {depth} laid out as {rect:?}");
        }
        stack.extend(node.children.iter().map(|child| (child, depth + 1)));
    }
    assert_eq!(divs, 1000);
    assert_eq!(max_depth, 513);
}

/// A script-built chain of `levels` divs under `<body>` (the parser's cap does
/// not apply to DOM APIs), laid out and painted. Returns the element depth
/// (`<html>` = 1) of the deepest div with a non-zero box, the deepest one
/// that has painted ink, and how many divs there are.
fn script_built_chain(levels: usize) -> (usize, usize, usize) {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}div{padding-left:1px;min-height:1px}.a{background:rgb(0,0,255)}.b{background:rgb(255,0,0)}</style>", 800.0);
    let mut parent = doc.query_selector("body").unwrap();
    for level in 0..levels {
        let div = doc.create_element("div");
        doc.set_attribute(div, "class", if level % 2 == 0 { "a" } else { "b" });
        doc.append_child(parent, div);
        parent = div;
    }
    renderer.layout_engine().layout(&mut doc, 800.0);
    let mut pm = tiny_skia::Pixmap::new(800, 64).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let _ = std::hint::black_box(doc.pointer_hit((700.0, 0.5), 0));
    let (mut laid_out, mut painted, mut divs) = (0, 0, 0);
    let mut stack = vec![(&doc.root, 1usize)];
    while let Some((node, depth)) = stack.pop() {
        if node.tag == "div" {
            divs += 1;
            let rect = node.layout.border_rect;
            if rect.w > 0.0 && rect.h > 0.0 {
                laid_out = laid_out.max(depth);
                // Each div starts 1px right of its parent, so its own first
                // column shows its own color only if it was painted (its
                // parent's color is the other one).
                let blue = node.attributes.get("class").is_some_and(|c| c == "a");
                let own = pm.pixel(rect.x as u32, 0).is_some_and(|p| if blue { p.blue() > 200 } else { p.red() > 200 });
                if own { painted = painted.max(depth); }
            }
        }
        stack.extend(node.children.iter().map(|child| (child, depth + 1)));
    }
    (laid_out, painted, divs)
}

/// The shared depth limit cuts every pass at the same depth, with no crash,
/// on a tree deeper than the limit. In a debug build the limit is lowered so
/// the tree fits a 2 MiB test thread; the release test below uses the real one.
#[test]
fn script_built_tree_past_the_limit_stops_at_the_shared_depth() {
    let (laid_out, painted, divs) = crate::layout::stack_guard::with_test_depth_limit(60, || script_built_chain(70));
    assert_eq!(divs, 70);
    assert_eq!(laid_out, 60, "layout stops at the shared depth");
    assert_eq!(painted, 60, "paint stops at the same depth");
}

/// The real limit: 700 script-built levels lay out to depth 600 exactly and
/// do not crash on this (default 2 MiB) test thread. Release only: debug
/// frames are about 3x larger (see `stack_guard`).
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 600 levels need ~5 MB of stack")]
fn script_built_700_levels_lay_out_to_depth_600_in_release() {
    let (laid_out, painted, divs) = script_built_chain(700);
    assert_eq!(divs, 700);
    assert_eq!(laid_out, crate::layout::stack_guard::MAX_TREE_DEPTH);
    assert_eq!(painted, crate::layout::stack_guard::MAX_TREE_DEPTH);
}

/// Parsed pages at the parser's depth cap (513) of the heavy layout families
/// (flex row and column, grid, table) load through `PageSession::navigate`,
/// whose load thread has the default 2 MiB stack, and lay out their leaf.
/// Release only: debug frames are about 3x larger (see `stack_guard`).
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 513 levels need more than a 2 MiB thread")]
fn parsed_513_level_layout_families_load_through_a_page_session_in_release() {
    let families = [
        ("flex", "<div style=display:flex>", "</div>"),
        ("flex-column", "<div style=display:flex;flex-direction:column>", "</div>"),
        ("grid", "<div style=display:grid>", "</div>"),
        ("table", "<table><tr><td>", "</td></tr></table>"),
    ];
    for (name, open, close) in families {
        let path = std::env::temp_dir().join(format!("webcore-stack-{name}-{}.html", std::process::id()));
        std::fs::write(&path, nest(open, close, 513)).unwrap();
        let session = crate::loading::PageSession::new(crate::loading::PageLoadOptions {
            emit_preview: false,
            load_images: false,
            ..Default::default()
        });
        let (tx, rx) = std::sync::mpsc::channel();
        session.navigate(format!("file://{}", path.display()), 800.0, 600.0, move |event| {
            let crate::loading::PageSessionEvent::Page { preview, doc, .. } = event;
            if !preview {
                let leaf = doc.get_element_by_id("leaf")
                    .and_then(|id| doc.get_node(id)).map(|node| node.layout.border_rect);
                let _ = tx.send(leaf);
            }
        });
        let leaf = rx.recv_timeout(std::time::Duration::from_secs(120))
            .unwrap_or_else(|_| panic!("{name}: no final page"));
        let _ = std::fs::remove_file(&path);
        let rect = leaf.unwrap_or_else(|| panic!("{name}: no #leaf"));
        assert!(rect.w == 20.0 && rect.h == 20.0, "{name}: leaf laid out as {rect:?}");
    }
}

/// Script-built chains (the parser's cap does not apply to DOM APIs) of each
/// heavy paint family put a 20px blue leaf at element depth 600, the shared
/// limit (`<html>` = 1), and paint it on a thread with the default 2 MiB
/// stack: the paint chain must hold the limit in lean frames. Release only:
/// debug frames are about 3x larger (see `stack_guard`).
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 600 levels need more than a 2 MiB thread")]
fn script_built_600_level_families_paint_their_leaf_on_a_2_mib_thread_in_release() {
    let families: [(&str, &[(&str, &str)]); 4] = [
        ("block", &[("div", "")]),
        ("flex", &[("div", "display:flex")]),
        ("grid", &[("div", "display:grid")]),
        ("table", &[("table", "border-spacing:0"), ("tbody", ""), ("tr", ""), ("td", "padding:0")]),
    ];
    for (name, wrappers) in families {
        // A stack overflow aborts the process: the thread name tells the family.
        let (leaf_color, rect) = std::thread::Builder::new().name(format!("paint600-{name}"))
            .stack_size(2 * 1024 * 1024).spawn(move || {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html("<style>body{margin:0;font-size:4px;line-height:4px}</style>", 800.0);
            let mut parent = doc.query_selector("body").unwrap();
            // `<html>` and `<body>` are depths 1 and 2; the leaf is 600.
            let target = crate::layout::stack_guard::MAX_TREE_DEPTH - 3;
            for level in 0..target {
                let (tag, style) = wrappers[level % wrappers.len()];
                // A partial last cycle ends in plain blocks.
                let (tag, style) = if level / wrappers.len() == target / wrappers.len()
                    && target % wrappers.len() != 0 { ("div", "") } else { (tag, style) };
                let element = doc.create_element(tag);
                if !style.is_empty() { doc.set_attribute(element, "style", style); }
                doc.append_child(parent, element);
                parent = element;
            }
            let leaf = doc.create_element("i");
            doc.set_attribute(leaf, "style", "display:inline-block;width:20px;height:20px;background:rgb(0,0,255)");
            doc.append_child(parent, leaf);
            renderer.layout_engine().layout(&mut doc, 800.0);
            let mut stack = vec![(&doc.root, 1usize)];
            let mut found = None;
            while let Some((node, depth)) = stack.pop() {
                if node.tag == "i" { found = Some((depth, node.layout.border_rect)); }
                stack.extend(node.children.iter().map(|child| (child, depth + 1)));
            }
            let (depth, rect) = found.expect("leaf in the tree");
            assert_eq!(depth, crate::layout::stack_guard::MAX_TREE_DEPTH, "leaf depth");
            assert!(rect.w == 20.0 && rect.h == 20.0, "leaf laid out as {rect:?}");
            let mut pm = tiny_skia::Pixmap::new(800, (rect.bottom() + 1.0).ceil().max(64.0) as u32).unwrap();
            renderer.render(&mut doc, &mut pm, 1.0);
            (pm.pixel((rect.x + 10.0) as u32, (rect.y + 10.0) as u32)
                .map(|p| (p.red(), p.green(), p.blue())), rect)
        }).unwrap().join().unwrap_or_else(|_| panic!("{name}: the 2 MiB thread failed"));
        assert_eq!(leaf_color, Some((0, 0, 255)), "{name}: the leaf at depth 600 ({rect:?}) is painted");
    }
}

/// `<use>` expansion holds the shared depth in lean frames (SVG 2 §5.6:
/// only a reference cycle stops an instance; Chrome 155 renders a 400-deep
/// `<g><use>` chain). On a thread with the default 2 MiB stack:
/// (1) a chain of 598 `<g id=gN><use href=#gN+1>` levels puts the green
/// leaf at element depth 600 counting the outer `<svg>` as 1 (instance
/// nesting: `<svg>`, 598 `<g>`, the `<rect>`; the `<use>` element stands for
/// its instance), the shared limit; (2) 600 `<use>` elements that reference
/// each other directly reach the leaf through 600 references, the shared
/// reference depth. Release only: debug frames are several times larger.
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 600 use levels need more than a 2 MiB thread")]
fn svg_use_chains_600_deep_paint_their_leaf_on_a_2_mib_thread_in_release() {
    let depth = crate::layout::stack_guard::MAX_TREE_DEPTH;
    let mut grouped = String::from("<style>body{margin:0}svg{display:block}</style><svg width=100 height=100><defs>");
    for level in 1..depth - 2 {
        grouped.push_str(&format!("<g id=g{level}><use href='#g{}'/></g>", level + 1));
    }
    grouped.push_str(&format!("<g id=g{}><rect width=100 height=100 fill=rgb(0,128,0) /></g></defs><use href='#g1'/></svg>", depth - 2));
    let mut direct = String::from("<style>body{margin:0}svg{display:block}</style><svg width=100 height=100><defs><rect id=u0 width=100 height=100 fill=rgb(0,128,0) />");
    for level in 1..depth {
        direct.push_str(&format!("<use id=u{level} href='#u{}'/>", level - 1));
    }
    direct.push_str(&format!("</defs><use href='#u{}'/></svg>", depth - 1));
    // (3) Parsed `<g>` nesting as deep as the HTML parser keeps (513 with
    // `<html>` as 1: `<body>` 2, `<svg>` 3, 509 `<g>`, the `<rect>` 513).
    let nested = format!("<style>body{{margin:0}}svg{{display:block}}</style><svg width=100 height=100>{}<rect width=100 height=100 fill=rgb(0,128,0) />{}</svg>",
        "<g>".repeat(509), "</g>".repeat(509));
    for (name, html) in [("g-use", grouped), ("use-use", direct), ("nested-g", nested)] {
        let ink = std::thread::Builder::new().name(format!("svg-use600-{name}"))
            .stack_size(2 * 1024 * 1024).spawn(move || {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&html, 200.0);
            let mut pm = tiny_skia::Pixmap::new(200, 120).unwrap();
            renderer.render(&mut doc, &mut pm, 1.0);
            pm.pixel(50, 50).map(|p| (p.red(), p.green(), p.blue()))
        }).unwrap().join().unwrap_or_else(|_| panic!("{name}: the 2 MiB thread failed"));
        assert_eq!(ink, Some((0, 128, 0)), "{name}: the leaf of the 600-deep chain is painted");
    }
}

/// An inline `<svg>` at the bottom of a script-built chain of inline
/// `<span>`s (the parser's cap does not apply to DOM APIs) with its `<g>`
/// nesting ending at element depth 600, the shared limit: 590 spans
/// (depths 3..592), the `<svg>` at 593, six `<g>` and the `<rect>` at 600.
/// The line's inline-background walk recurses through the spans but not
/// into the SVG content (an atomic inline replaced element paints its own
/// children), and every level holds lean frames, so the rect paints on a
/// thread with the default 2 MiB stack. Release only: debug frames are
/// several times larger.
#[test]
#[cfg_attr(debug_assertions, ignore = "debug frames: 600 levels need more than a 2 MiB thread")]
fn inline_svg_under_590_inline_spans_paints_on_a_2_mib_thread_in_release() {
    let ink = std::thread::Builder::new().name("svg-under-spans".into())
        .stack_size(2 * 1024 * 1024).spawn(|| {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html("<style>body{margin:0;font-size:4px;line-height:4px}span{background:rgb(255,0,0)}</style>", 800.0);
        let mut parent = doc.query_selector("body").unwrap();
        for _ in 0..590 {
            let span = doc.create_element("span");
            doc.append_child(parent, span);
            parent = span;
        }
        doc.set_inner_html(parent, &format!("<svg width=40 height=40 style=vertical-align:top>{}<rect width=40 height=40 fill=rgb(0,128,0) />{}</svg>",
            "<g>".repeat(6), "</g>".repeat(6)));
        renderer.layout_engine().layout(&mut doc, 800.0);
        let mut stack = vec![(&doc.root, 1usize)];
        let mut found = None;
        while let Some((node, depth)) = stack.pop() {
            if node.tag == "rect" { found = Some(depth); }
            if node.tag == "svg" { assert_eq!(depth, 593, "svg depth"); }
            stack.extend(node.children.iter().map(|child| (child, depth + 1)));
        }
        assert_eq!(found, Some(crate::layout::stack_guard::MAX_TREE_DEPTH), "rect depth");
        let svg = doc.get_node(doc.query_selector("svg").unwrap()).unwrap().layout.border_rect;
        let mut pm = tiny_skia::Pixmap::new(800, 64).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        pm.pixel((svg.x + 20.0) as u32, (svg.y + 20.0) as u32).map(|p| (p.red(), p.green(), p.blue()))
    }).unwrap().join().unwrap_or_else(|_| panic!("the 2 MiB thread failed"));
    assert_eq!(ink, Some((0, 128, 0)), "the rect inside the inline svg is painted");
}

/// Load (parse + cascade + layout) stack bytes per level of a family,
/// measured between 20 and 60 levels on a probe-sized thread.
fn load_bytes_per_level(open: &'static str, close: &'static str) -> usize {
    std::thread::Builder::new().stack_size(PROBE_STACK).spawn(move || {
        let a = passes(&nest(open, close, 20))[0];
        let b = passes(&nest(open, close, 60))[0];
        b.saturating_sub(a) / 40
    }).unwrap().join().unwrap()
}

/// Nested absolutely positioned boxes are laid out from the end of their
/// parent's block pass. That phase's locals (content height, vertical flow,
/// clamps, margins) stayed on the stack under every nested positioned box:
/// 16.9 KB a level in debug against 9.2 KB for plain blocks (row 55). They
/// are now popped first (`finish_block_pass_in_flow`), so an absolute level
/// costs a block level plus the positioned-box frames.
#[test]
fn nested_absolute_boxes_cost_about_a_block_level_of_stack() {
    let block = load_bytes_per_level("<div>", "</div>");
    let absolute = load_bytes_per_level("<div style=position:absolute>", "</div>");
    assert!(absolute <= block + 5000, "bytes per level: absolute {absolute}, block {block}");
}

/// Nested grids with auto columns: each grid's column sizing measures its
/// items' intrinsic sizes, so the deepest stack is the intrinsic chain
/// (`intrinsic_column_sizes_physical` at every level), not the layout one.
/// Its placement, contribution and span phases now run in frames of their
/// own (row 55: 17.5 KB a level in debug before, 11.7 KB after). Fixed
/// columns skip intrinsic sizing and bound the layout chain
/// (`layout_grid_tracks`); tables bound `layout_table` (21.1 KB before,
/// 19.3 KB after its row-height phase moved out). Debug-build bounds; release
/// frames are smaller.
#[test]
fn nested_grid_and_table_levels_keep_lean_frames() {
    let grid_intrinsic = load_bytes_per_level("<div style=display:grid>", "</div>");
    let grid_layout = load_bytes_per_level("<div style='display:grid;grid-template-columns:300px'>", "</div>");
    let table = load_bytes_per_level("<table><tr><td>", "</td></tr></table>");
    println!("bytes per level: grid intrinsic {grid_intrinsic}, grid layout {grid_layout}, table {table}");
    if cfg!(debug_assertions) {
        assert!(grid_intrinsic <= 12_500, "nested auto-column grid: {grid_intrinsic} bytes a level");
        assert!(grid_layout <= 12_500, "nested fixed-column grid: {grid_layout} bytes a level");
        assert!(table <= 20_000, "nested table: {table} bytes a level");
    }
}

/// A Rust layout host (css-layout-api-1) that stacks each child at the
/// box's inline size and returns the stacked height.
struct StackingLayoutHost;

impl crate::dom::layout_worklet::LayoutWorkletHost for StackingLayoutHost {
    fn layout(&self, _: &crate::dom::layout_worklet::LayoutDefinition,
        call: &mut dyn crate::dom::layout_worklet::LayoutCall)
        -> Result<crate::dom::layout_worklet::FragmentResult, ()> {
        use crate::dom::layout_worklet::*;
        let inline = call.constraints().fixed_inline_size.unwrap_or(0.0);
        let mut offset = 0.0;
        let mut fragments = Vec::new();
        for child in 0..call.child_count() {
            let fragment = call.layout_child(child, &ChildConstraints {
                available_inline_size: Some(inline), ..Default::default() })?;
            fragments.push(PlacedFragment { id: fragment.id, inline_offset: 0.0, block_offset: offset });
            offset += fragment.block_size;
        }
        Ok(FragmentResult { auto_block_size: offset, block_size: None, baseline: None, child_fragments: fragments })
    }
    fn intrinsic_sizes(&self, _: &crate::dom::layout_worklet::LayoutDefinition,
        _: &mut dyn crate::dom::layout_worklet::LayoutCall)
        -> Result<crate::dom::layout_worklet::IntrinsicSizesResult, ()> { Err(()) }
}

/// `levels` nested `layout(stack)` boxes around the leaf, laid out with the
/// Rust host; the relayout's stack high-water mark (when `measure`: it
/// paints a `PROBE_STACK`-sized region) and the leaf's box.
fn custom_layout_pass(levels: usize, measure: bool) -> (usize, crate::types::Rect) {
    let mut doc = crate::html::parse_html(&nest("<div style=display:layout(stack)>", "</div>", levels));
    doc.register_layout(crate::dom::layout_worklet::LayoutDefinition {
        name: "stack".into(), input_properties: Vec::new(), child_input_properties: Vec::new(),
        child_display: Default::default(), sizing: Default::default(),
    }).unwrap();
    doc.set_layout_worklet_host(Some(std::rc::Rc::new(StackingLayoutHost)));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    fn dirty(node: &mut crate::types::WebCore) {
        node.layout.layout_dirty = true;
        for child in node.children.iter_mut() { dirty(child); }
    }
    dirty(&mut doc.root);
    let bytes = if measure { high_water(|| engine.layout(&mut doc, 400.0)) } else { engine.layout(&mut doc, 400.0); 0 };
    let leaf = doc.get_box_by_id(doc.get_element_by_id("leaf").unwrap()).unwrap().layout.border_rect;
    (bytes, leaf)
}

/// Nested `layout()` boxes re-enter the engine from the host for every
/// child (`layout::custom`): a level costs about a block level plus the
/// out-of-line custom frames, and 64 levels lay out on a default 2 MiB
/// thread. Pages without `layout()` pay nothing (the existing family
/// bounds above are unchanged).
#[test]
fn nested_layout_api_boxes_keep_lean_frames() {
    let (custom, block) = std::thread::Builder::new().stack_size(PROBE_STACK).spawn(|| {
        let custom = custom_layout_pass(60, true).0.saturating_sub(custom_layout_pass(20, true).0) / 40;
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&nest("<div>", "</div>", 20), 400.0);
        let a = high_water(|| renderer.layout_engine().layout(&mut doc, 401.0));
        let mut doc = renderer.load_html(&nest("<div>", "</div>", 60), 400.0);
        let b = high_water(|| renderer.layout_engine().layout(&mut doc, 401.0));
        (custom, b.saturating_sub(a) / 40)
    }).unwrap().join().unwrap();
    println!("bytes per level: layout() {custom}, block {block}");
    assert!(custom <= block + 6000, "bytes per level: layout() {custom}, block {block}");
    let leaf = std::thread::Builder::new().stack_size(2 * 1024 * 1024)
        .spawn(|| custom_layout_pass(64, false).1).unwrap().join().unwrap();
    assert_eq!((leaf.w, leaf.h), (20.0, 20.0), "the leaf under 64 layout() levels is laid out");
}

/// A block level's frames (row 55): `layout_block_pass` keeps its static
/// position, clamp, legend and pre-scan work in frames of its own, so a
/// plain block level is 8.4 KB in debug (9.2 KB before). Nesting through a
/// rendered legend recurses from its own frame (`own_frame` around the
/// legend's layout); two block levels a step, bounded like them.
#[test]
fn nested_blocks_and_legends_keep_lean_frames() {
    let block = load_bytes_per_level("<div>", "</div>");
    let legend = load_bytes_per_level("<fieldset><legend>", "</legend></fieldset>");
    println!("bytes per level: block {block}, fieldset+legend {legend}");
    if cfg!(debug_assertions) {
        assert!(block <= 8_800, "nested blocks: {block} bytes a level");
    }
    assert!(legend <= 2 * block + 4_000, "fieldset+legend {legend} against block {block}");
}
