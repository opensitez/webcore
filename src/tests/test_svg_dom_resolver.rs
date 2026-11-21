use super::*;
use std::sync::Arc;

thread_local! {
    static REFERENCE: Cell<bool> = const { Cell::new(false) };
    // Generic/frozen DFS visits, lazy DFS visits, generic fallback inspections,
    // lazy fallback inspections, generic/frozen target-path copies, cursor
    // root seeds/child-iterator pushes, cached projected/fallback result insertions,
    // initialized dense result slots.
    static WORK: Cell<[usize; 8]> = const { Cell::new([0; 8]) };
}

pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
pub(super) fn record(index: usize) {
    record_many(index, 1);
}
pub(super) fn record_many(index: usize, amount: usize) {
    WORK.with(|slot| { let mut work = slot.get(); work[index] += amount; slot.set(work); });
}

fn run<T>(reference: bool, f: impl FnOnce() -> T) -> (T, [usize; 8]) {
    struct Restore(bool, [usize; 8]);
    impl Drop for Restore {
        fn drop(&mut self) { REFERENCE.with(|v| v.set(self.0)); WORK.with(|v| v.set(self.1)); }
    }
    let _restore = Restore(REFERENCE.with(|v| v.replace(reference)), WORK.with(|v| v.replace([0; 8])));
    let value = f();
    (value, WORK.with(Cell::get))
}

// Frozen original search. Its identity/path and fallback rules are independent
// of the candidate; shadow roots were never searched here.
pub(super) fn legacy_child(parent: &WebCore, index: usize) -> Option<&WebCore> {
    fn find<'a>(node: &'a WebCore, target: &[usize]) -> Option<&'a WebCore> {
        record(0);
        if node.svg_tree_path.as_ref().is_some_and(|path| path.as_slice() == target) {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, target))
    }
    if let Some(path) = parent.svg_tree_path.as_ref() {
        record(4);
        let mut target = path.clone(); target.push(index);
        if let Some(found) = find(parent, &target) { return Some(found); }
    }
    parent.children.iter().filter(|child| { record(2); child.is_element() }).nth(index)
}

fn node(tag: &str, id: u32, path: Option<Vec<usize>>) -> WebCore {
    let mut node = WebCore::new(tag);
    node.node_id = id; node.svg_tree_path = path;
    node
}

fn assert_identity(a: Option<&WebCore>, b: Option<&WebCore>) {
    assert_eq!(a.is_some(), b.is_some());
    if let (Some(a), Some(b)) = (a, b) { assert!(std::ptr::eq(a, b), "exact node, not numeric ID equality"); }
}

#[test]
fn svg_dom_resolver_exact_wide_deep_and_nonprojected_work() {
    for count in [1, 64, 600] {
        let mut parent = node("g", 0, Some(vec![7]));
        for index in 0..count {
            let mut group = node("g", 0, Some(vec![7, index]));
            group.children.push(node("rect", u32::MAX, Some(vec![7, index, 0])));
            parent.children.push(group);
        }
        let (_, work) = run(false, || {
            let mut resolver = SvgDomChildren::new(&parent, count);
            for index in 0..count { assert_identity(resolver.get(index), Some(&parent.children[index])); }
        });
        let (_, old) = run(true, || {
            for index in 0..count { assert_identity(legacy_child(&parent, index), Some(&parent.children[index])); }
        });
        assert_eq!(work, [0, 2 * count, 0, 0, 0, count + 2, count, count]);
        assert_eq!(old, [count * (count + 1), 0, 0, 0, count, 0, 0, 0]);
    }
    let mut parent = node("g", 0, None);
    for index in 0..64 {
        parent.children.push(node("#text", index as u32, None));
        parent.children.push(node("rect", 0, None));
    }
    let (_, work) = run(false, || {
        let mut resolver = SvgDomChildren::new(&parent, 64);
        for index in 0..64 { assert_identity(resolver.get(index), Some(&parent.children[index * 2 + 1])); }
    });
    let (_, old) = run(true, || {
        for index in 0..64 { assert_identity(legacy_child(&parent, index), Some(&parent.children[index * 2 + 1])); }
    });
    assert_eq!(work, [0, 0, 0, 128, 0, 0, 64, 64]);
    assert_eq!(old, [0, 0, 64 * 65, 0, 0, 0, 0, 0]);

    let mut doc = crate::svg::parse_svg_document("<svg><rect width='8' height='8' fill='red'/></svg>").unwrap();
    for _ in 0..64 {
        let mut wrapper = doc.root.clone();
        wrapper.children = vec![doc.root]; doc.root = wrapper;
    }
    let mut dom = node("svg", 1, Some(vec![]));
    fn project(svg: &SvgNode, dom: &mut WebCore, path: &mut Vec<usize>) {
        for (index, child) in svg.children.iter().enumerate() {
            path.push(index);
            let mut next = node("g", 1, Some(path.clone()));
            project(child, &mut next, path); dom.children.push(next); path.pop();
        }
    }
    project(&doc.root, &mut dom, &mut Vec::new());
    let raster = || crate::svg::rasterize_svg_document_to_rgba_with_fonts(&doc, 16, 16,
        (16.0, 16.0), Color::BLACK, None, None, &crate::types::var_map::VarMap::new(), Some(&dom), None, None, None).unwrap();
    let (actual, work) = run(false, raster);
    let (expected, old) = run(true, raster);
    assert_eq!(actual, expected);
    assert_eq!(work, old, "single-child chain retains generic early-match work, no eager subtree index");
    assert_eq!(work[1], 0);
}

#[test]
fn svg_dom_resolver_first_dfs_shadow_numeric_identity_and_fallback_parity() {
    let mut parent = node("g", 0, Some(vec![9]));
    parent.children.push(node("#text", u32::MAX, None));
    let mut wrapper = node("g", 7, Some(vec![99]));
    wrapper.children.push(node("rect", 7, Some(vec![9, 2])));
    wrapper.children.push(node("rect", 0, Some(vec![9, 0])));
    parent.children.push(wrapper);
    parent.children.push(node("rect", 7, Some(vec![9, 2])));
    parent.children.push(node("rect", u32::MAX, Some(vec![9, 1])));
    parent.attach_shadow(crate::types::ShadowMode::Open, "");
    parent.shadow_root.as_mut().unwrap().children.clear();
    parent.shadow_root.as_mut().unwrap().children.push(node("rect", 7, Some(vec![9, 3])));
    for variant in 0..7 {
        let mut current = parent.clone();
        match variant {
            1 => current.children.reverse(),
            2 => current.children[1].children.reverse(),
            3 => current.svg_tree_path = None,
            4 => current.svg_tree_path = Some(vec![99]),
            5 => {
                let earlier = current.children[1].children.remove(0);
                current.children.insert(0, earlier);
            }
            6 => current.children[2].svg_tree_path = Some(vec![9, 0]),
            _ => {}
        }
        let mut resolver = SvgDomChildren::new(&current, 8);
        for index in [2, 0, 1, 3, 7, 2, 0, usize::MAX] {
            assert_identity(resolver.get(index), legacy_child(&current, index));
        }
        if variant == 0 {
            assert_identity(resolver.get(2), Some(&current.children[1].children[0]));
            assert!(resolver.get(3).is_none(), "shadow match is excluded; only three direct elements");
            assert_identity(resolver.get(0), Some(&current.children[1].children[1]));
        }
    }
}

#[test]
fn svg_dom_resolver_exact_prefix_non_elements_and_huge_suffix_storage() {
    for prefix in [vec![], vec![4, 2], vec![usize::MAX, 3]] {
        for tag in ["#text", "#comment", "::before"] {
            let mut parent = node("g", 0, Some(prefix.clone()));
            let mut exact = prefix.clone(); exact.push(7);
            let mut longer = exact.clone(); longer.push(0);
            let mut wrong = exact.clone();
            if !prefix.is_empty() { wrong[0] = wrong[0].wrapping_add(1); }
            else { wrong.push(1); }
            for path in [prefix.clone(), longer, wrong] {
                parent.children.push(node("rect", 1, Some(path)));
            }
            let mut unrelated = node("svg", 1, Some(vec![99]));
            unrelated.children.push(node(tag, 0, Some(exact.clone())));
            parent.children.push(unrelated);
            parent.children.push(node("rect", 1, Some(exact)));
            let mut resolver = SvgDomChildren::new(&parent, 8);
            assert_identity(resolver.get(7), Some(&parent.children[3].children[0]));
            assert_identity(resolver.get(7), legacy_child(&parent, 7));
        }
        let mut parent = node("g", 0, Some(prefix.clone()));
        for suffix in [usize::MAX, usize::MAX - 1] {
            let mut path = prefix.clone(); path.push(suffix);
            let mut wrapper = node("g", 1, Some(path));
            let mut target = prefix.clone(); target.push(parent.children.len());
            wrapper.children.push(node("rect", 0, Some(target)));
            parent.children.push(wrapper);
        }
        let mut resolver = SvgDomChildren::new(&parent, 2);
        for index in 0..2 {
            assert_identity(resolver.get(index), Some(&parent.children[index].children[0]));
        }
        assert_eq!(resolver.found.len(), 2);
        assert_eq!(resolver.found.capacity(), 2, "suffix cannot size cache allocation");
        assert!(resolver.pending.capacity() <= 4);
        assert!(resolver.fallback.is_empty());
    }
    let mut parent = node("g", 0, None);
    for tag in ["#text", "#comment", "#cdata-section", "#document-fragment", "::before", "anonymous-block", "rect"] {
        parent.children.push(node(tag, 0, Some(vec![0])));
    }
    let mut resolver = SvgDomChildren::new(&parent, 3);
    assert_identity(resolver.get(0), Some(&parent.children[5]));
    assert_identity(resolver.get(1), Some(&parent.children[6]));
    assert!(resolver.get(2).is_none());
}

#[test]
fn svg_dom_resolver_mixed_fallback_ordinals_prefetch_and_cached_misses() {
    for projected_first in [false, true] {
        let mut parent = node("g", 0, Some(vec![4]));
        parent.children.push(node("rect", 0, Some(vec![4, usize::from(!projected_first)])));
        parent.children.push(node("rect", 0, None));
        let (_, work) = run(false, || {
            let mut resolver = SvgDomChildren::new(&parent, 2);
            assert_identity(resolver.get(0), Some(&parent.children[0]));
            assert_identity(resolver.get(1), Some(&parent.children[usize::from(projected_first)]));
        });
        assert_eq!(work[3], if projected_first { 2 } else { 1 },
            "fallback ordinal is absolute, not number of fallback requests");
        let mut resolver = SvgDomChildren::new(&parent, 2);
        for index in 0..2 { assert_identity(resolver.get(index), legacy_child(&parent, index)); }
    }
    let mut parent = node("g", 0, Some(vec![4]));
    let mut first = node("g", 0, None);
    first.children.push(node("rect", 0, Some(vec![4, 1])));
    parent.children.push(first);
    parent.children.push(node("rect", 0, Some(vec![4, 1])));
    parent.children.push(node("rect", 0, Some(vec![4, 0])));
    let mut resolver = SvgDomChildren::new(&parent, 2);
    assert_identity(resolver.get(0), Some(&parent.children[2]));
    assert_identity(resolver.get(1), Some(&parent.children[0].children[0]));

    let mut parent = node("g", 0, Some(vec![4]));
    parent.children.push(node("#comment", 0, Some(vec![4, 1])));
    parent.children.push(node("#text", 0, Some(vec![4, 1])));
    let (_, work) = run(false, || {
        let mut resolver = SvgDomChildren::new(&parent, 2);
        assert!(resolver.get(0).is_none());
        let exhausted = WORK.with(Cell::get);
        assert_identity(resolver.get(1), Some(&parent.children[0]));
        assert!(resolver.get(0).is_none());
        assert_eq!(WORK.with(Cell::get), exhausted, "cached result/miss does no new tree or fallback work");
    });
    assert_eq!(work, [0, 3, 0, 2, 0, 2, 1, 2]);
}

#[test]
fn svg_dom_resolver_budget_break_and_absent_dom_do_no_setup() {
    let doc = crate::svg::parse_svg_document("<svg><rect/><rect/></svg>").unwrap();
    let dom = node("svg", 0, Some(vec![]));
    for (budget, projected) in [(0, true), (2, false)] {
        let mut pixels = Pixmap::new(16, 16).unwrap();
        let state = PaintState::default();
        state.remaining_nodes.set(budget);
        let (_, work) = run(false, || paint_children(&doc.root, &mut pixels, &state,
            Transform::identity(), &HashMap::new(), &[], &mut Vec::new(), &mut Vec::new(),
            None, true, projected.then_some(&dom)));
        assert_eq!(work, [0; 8]);
    }
}

#[test]
fn svg_dom_resolver_positive_early_budget_avoids_width_setup_and_matches_pixels() {
    for width in [129, 4096] {
        for first_group in [false, true] {
            let rect = "<rect width='8' height='8' fill='red'/>";
            let source = if first_group {
                format!("<svg><g>{}</g>{}</svg>", rect.repeat(width), rect.repeat(width - 1))
            } else { format!("<svg>{}</svg>", rect.repeat(width)) };
            let doc = crate::svg::parse_svg_document(&source).unwrap();
            let mut dom = node("svg", 0, Some(vec![]));
            for index in 0..width {
                let mut child = node(if first_group && index == 0 { "g" } else { "rect" },
                    0, Some(vec![index]));
                if first_group && index == 0 {
                    for nested in 0..width {
                        child.children.push(node("rect", 0, Some(vec![index, nested])));
                    }
                }
                dom.children.push(child);
            }
            for budget in [1, 2] {
                let paint = || {
                    let mut pixels = Pixmap::new(16, 16).unwrap();
                    let state = PaintState::default();
                    state.remaining_nodes.set(budget);
                    paint_children(&doc.root, &mut pixels, &state, Transform::identity(),
                        &HashMap::new(), &[], &mut Vec::new(), &mut Vec::new(),
                        None, true, Some(&dom));
                    pixels.data().to_vec()
                };
                let (actual, work) = run(false, paint);
                let (expected, old) = run(true, paint);
                assert_eq!(actual, expected);
                assert_eq!(actual.chunks_exact(4).any(|pixel| pixel[3] != 0),
                    !first_group || budget >= 2, "budget must reach a painted rect");
                assert_eq!(work, old, "same helper work at width={width}, budget={budget}, group={first_group}");
                let visits = if budget == 1 { 2 } else if first_group { 4 } else { 5 };
                let copies = if budget == 1 { 1 } else { 2 };
                assert_eq!(work, [visits, 0, 0, 0, copies, 0, 0, 0],
                    "no lazy visits, cursor seeds/child pushes, cache writes or initialized slots");
            }
        }
        // A sampled/DOM width mismatch must not enqueue the DOM fanout either.
        for first_group in [false, true] {
            let mut parent = node("g", 0, Some(vec![]));
            for index in 0..width {
                let mut child = node("g", 0, Some(vec![index]));
                if first_group && index == 0 {
                    for nested in 0..width {
                        child.children.push(node("rect", 0, Some(vec![0, nested])));
                    }
                }
                parent.children.push(child);
            }
            let (_, work) = run(false, || {
                let mut resolver = SvgDomChildren::new(&parent, 2);
                assert_identity(resolver.get(0), Some(&parent.children[0]));
                assert_eq!(resolver.pending.len(), if first_group { 2 } else { 1 });
                assert!(resolver.pending.capacity() <= 4);
                assert_eq!(resolver.found.len(), 2);
            });
            assert_eq!(work, [0, 2, 0, 0, 0, if first_group { 3 } else { 2 }, 1, 2],
                "iterator setup is independent of DOM and matched-child widths");
        }
    }
}

fn compare_pixels(source: &str, mutate: impl Fn(&mut WebCore)) -> ([usize; 8], [usize; 8]) {
    let document = crate::parse_html(source);
    let id = document.get_element_by_id("root").unwrap();
    let mut dom = document.get_box_by_id(id).unwrap().clone();
    mutate(&mut dom);
    let base = dom.svg_document.as_deref().unwrap();
    let mut animated = false;
    let overrides = crate::svg::animation::sample_svg_animation_overrides(base, 0.5, &mut animated);
    let sampled = crate::svg::animation::svg_document_with_animation_overrides(base, &overrides);
    let raster = || crate::svg::rasterize_svg_document_to_rgba_with_fonts(&sampled, 64, 32,
        (64.0, 32.0), dom.style.text.color, dom.style.svg_fill, None, &dom.style.custom_props,
        Some(&dom), None, None, None).expect("raster oracle");
    let (actual, work) = run(false, raster);
    let (expected, old) = run(true, raster);
    assert_eq!(actual, expected, "frozen helper through actual painter");
    assert!(actual.chunks_exact(4).any(|pixel| pixel[3] != 0), "nonblank oracle");
    (work, old)
}

#[test]
fn svg_dom_resolver_pixels_raw_projection_source_use_foreignobject_and_shadow_parity() {
    let sources = [
        r##"<svg id="root" width="64" height="32"><g><rect width="12" height="12" fill="red"><animate attributeName="x" from="0" to="8" dur="2s"/></rect><rect x="16" width="12" height="12" fill="blue"/></g><rect x="32" width="8" height="8" fill="green"/></svg>"##,
        r##"<svg id="root" width="64" height="32"><defs><g id="shape"><rect width="8" height="8" fill="red"/></g><g id="shape"><rect width="4" height="4" fill="blue"/></g></defs><use href="#shape"/><use x="16" href="#shape"/><rect x="32" width="8" height="8" fill="green"/></svg>"##,
        r##"<svg id="root" width="64" height="32"><foreignObject x="0" y="0" width="16" height="16"><div xmlns="http://www.w3.org/1999/xhtml" style="width:16px;height:16px;background:red"></div></foreignObject><g><rect x="20" width="12" height="12" fill="blue"/></g></svg>"##,
    ];
    for source in sources {
        for variant in 0..8 {
            compare_pixels(source, |root| {
                match variant {
                    1 => root.children.reverse(),
                    2 => root.children.insert(0, node("#text", 0, None)),
                    3 => {
                        let mut duplicate = root.children.last().unwrap().clone();
                        Arc::make_mut(&mut duplicate.style).text.color = Color::rgb(231, 29, 41);
                        duplicate.node_id = 0;
                        let mut wrapper = node("g", u32::MAX, Some(vec![999]));
                        wrapper.children.push(duplicate); root.children.insert(0, wrapper);
                    }
                    4 => root.svg_tree_path = None,
                    5 => {
                        root.attach_shadow(crate::types::ShadowMode::Open, "");
                        root.shadow_root.as_mut().unwrap().children.clear();
                        root.shadow_root.as_mut().unwrap().children.push(root.children[0].clone());
                    }
                    6 => {
                        let child = root.children.pop().unwrap();
                        root.children[0].children.push(child);
                    }
                    7 => {
                        root.svg_document.as_deref_mut().unwrap().root.children.reverse();
                        Arc::make_mut(&mut root.children[0].style).text.color = Color::rgb(11, 193, 71);
                    }
                    _ => {}
                }
            });
        }
    }
    let groups: String = (0..64).map(|i| format!(
        "<g><rect x='{}' width='1' height='8' fill='red'/></g>", i)).collect();
    let source = format!("<svg id='root' width='64' height='32'><g>{groups}</g></svg>");
    let (work, old) = compare_pixels(&source, |_| {});
    assert!(work[0] + work[1] < old[0], "actual painter removes repeated projected DFS");
    assert!(work[4] < old[4], "fewer target-path copies in actual painter");
}
