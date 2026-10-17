use super::*;
use std::cell::Cell;

thread_local! {
    static REFERENCE: Cell<bool> = const { Cell::new(false) };
    // [node visits, ID-reference copies, definition clones, definition-path copies].
    static WORK: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
    // Actual sampler entry visits: [ordinary, motion].
    static SAMPLE_VISITS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
pub(super) fn record(index: usize) {
    WORK.with(|slot| { let mut work = slot.get(); work[index] += 1; slot.set(work); });
}

pub(super) fn record_sample_visit(motion_only: bool) {
    SAMPLE_VISITS.with(|slot| {
        let mut visits = slot.get();
        visits[usize::from(motion_only)] += 1;
        slot.set(visits);
    });
}

fn with_sample_visits<T>(f: impl FnOnce() -> T) -> (T, [usize; 2]) {
    struct Restore([usize; 2]);
    impl Drop for Restore {
        fn drop(&mut self) { SAMPLE_VISITS.with(|slot| slot.set(self.0)); }
    }
    let _restore = Restore(SAMPLE_VISITS.with(|slot| slot.replace([0; 2])));
    let result = f();
    (result, SAMPLE_VISITS.with(Cell::get))
}

fn run<T>(reference: bool, f: impl FnOnce() -> T) -> (T, [usize; 4]) {
    struct Restore(bool, [usize; 4]);
    impl Drop for Restore {
        fn drop(&mut self) { REFERENCE.with(|v| v.set(self.0)); WORK.with(|v| v.set(self.1)); }
    }
    let _restore = Restore(REFERENCE.with(|v| v.replace(reference)), WORK.with(|v| v.replace([0; 4])));
    let value = f();
    (value, WORK.with(Cell::get))
}

// Independent copies of the three original collectors, not the fused traversal.
pub(super) fn legacy_metadata<const ID_REFS: bool>(root: &SvgNode) -> SvgAnimationMetadata {
    fn ids(node: &SvgNode, path: &mut Vec<usize>, out: &mut Vec<(String, Vec<usize>, Option<String>)>) {
        record(0);
        if let Some(id) = node.attr("id") {
            record(1);
            out.push((id.to_string(), path.clone(), node.attr("d").map(str::to_string)));
        }
        for (idx, child) in node.children.iter().enumerate() {
            path.push(idx); ids(child, path, out); path.pop();
        }
    }
    fn defs(node: &SvgNode, out: &mut HashMap<String, SvgAnimationElement>, has_motion: &mut bool) {
        record(0);
        if let Some(animation) = &node.animation {
            if animation.kind == SvgAnimationKind::AnimateMotion { *has_motion = true; }
        }
        if let (Some(id), Some(anim)) = (node.attr("id"), &node.animation) {
            record(2); out.insert(id.to_string(), anim.clone());
        }
        for child in &node.children { defs(child, out, has_motion); }
    }
    fn paths(node: &SvgNode, path: &mut Vec<usize>, out: &mut HashMap<String, Vec<usize>>) {
        record(0);
        if let (Some(id), Some(_)) = (node.attr("id"), &node.animation) {
            record(3); out.insert(id.to_string(), path.clone());
        }
        for (idx, child) in node.children.iter().enumerate() {
            path.push(idx); paths(child, path, out); path.pop();
        }
    }
    let mut out = SvgAnimationMetadata::default();
    if ID_REFS { ids(root, &mut Vec::new(), &mut out.id_paths); }
    defs(root, &mut out.animation_defs, &mut out.has_motion);
    paths(root, &mut Vec::new(), &mut out.animation_paths);
    out
}

fn nodes(root: &SvgNode) -> usize { 1 + root.children.iter().map(nodes).sum::<usize>() }
fn animation_paths(node: &SvgNode, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    if node.animation.is_some() { out.push(path.clone()); }
    for (index, child) in node.children.iter().enumerate() {
        path.push(index); animation_paths(child, path, out); path.pop();
    }
}

#[test]
fn svg_animation_fused_metadata_preserves_duplicates_order_and_exact_work() {
    for count in [0, 1, 4, 129] {
        let children: String = (0..count).map(|i| format!(
            "<g id='dup' d='M {i} 0 L 10 0'><rect id='target'/><animate id='clock' attributeName='x' to='{i}' dur='2s'/></g>"
        )).collect();
        let unnamed = if count == 0 { "" } else { "<animate attributeName='opacity' to='1' dur='1s'/>" };
        let doc = crate::svg::parse_svg_document(&format!(
            "<svg id='root'>{children}{unnamed}</svg>"
        )).unwrap();
        let n = nodes(&doc.root);
        for include_ids in [false, true] {
            let collect = || if include_ids { collect_animation_metadata::<true>(&doc.root) }
                else { collect_animation_metadata::<false>(&doc.root) };
            let (actual, work) = run(false, collect);
            let (expected, old) = run(true, collect);
            assert_eq!(actual.id_paths, expected.id_paths);
            assert_eq!(actual.animation_defs, expected.animation_defs);
            assert_eq!(actual.animation_paths, expected.animation_paths);
            assert_eq!(actual.has_motion, expected.has_motion);
            assert_eq!(actual.id_paths.capacity(), expected.id_paths.capacity());
            assert_eq!(actual.animation_defs.capacity(), expected.animation_defs.capacity());
            assert_eq!(actual.animation_paths.capacity(), expected.animation_paths.capacity());
            assert_eq!(work[0], n);
            assert_eq!(old[0], n * if include_ids { 3 } else { 2 });
            assert_eq!(&work[1..], &old[1..], "same copies/clones, fewer traversals");
            assert_eq!(work[1], if include_ids { 1 + 3 * count } else { 0 });
            assert_eq!(work[2], count);
            assert_eq!(work[3], count);
            if count > 0 {
                assert_eq!(actual.animation_paths["clock"], vec![count - 1, 1]);
                assert_eq!(actual.animation_defs["clock"].values.to.as_deref(), Some((count - 1).to_string().as_str()));
                if include_ids {
                    assert_eq!(actual.id_paths[0], ("root".into(), vec![], None));
                    let first = actual.id_paths.iter().find(|(id, _, _)| id == "dup").unwrap();
                    assert_eq!(first.1, vec![0]);
                    assert_eq!(first.2.as_deref(), Some("M 0 0 L 10 0"));
                }
            }
        }
    }
}

#[test]
fn svg_animation_fused_metadata_sample_start_and_pixels_match_legacy() {
    let fixtures = [
        r##"<svg width="64" height="32"><rect id="r" width="16" height="16" fill="red"><animate id="a" attributeName="fill" values="red;blue" dur="2s" repeatCount="2" fill="freeze"/><animate attributeName="x" from="0" to="30" dur="2s" additive="sum" accumulate="sum"/></rect></svg>"##,
        r##"<svg width="64" height="32"><rect id="r" width="12" height="12" fill="red"/><rect id="r" x="32" width="10" height="10" fill="blue"/><animate id="clock" href="#r" attributeName="x" from="0" to="20" dur="1s"/><animate id="clock" href="#r" attributeName="x" from="0" to="10" dur="2s"/><animate href="#r" attributeName="opacity" from="1" to="0" begin="clock.end;click" dur="1s" fill="freeze"/></svg>"##,
        r##"<svg width="64" height="32"><path id="route" d="M 0 0 L 20 0"/><path id="route" d="M 0 0 L 0 20"/><rect id="r" y="8" width="8" height="8" fill="red" transform="translate(2 0)"/><animateTransform href="#r" attributeName="transform" type="translate" from="0 0" to="8 0" dur="4s"/><animateMotion href="#r" path="M 0 0 L 8 0" dur="4s" rotate="auto" accumulate="sum" repeatCount="2"><mpath href="#route"/><mpath href="#absent"/></animateMotion></svg>"##,
        r##"<svg width="64" height="32"><rect width="8" height="8" fill="red"/><animate href="#absent" attributeName="x" to="4" begin="missing.end" dur="2s"/><animateMotion path="invalid" dur="2s"><mpath href="#absent"/></animateMotion></svg>"##,
    ];
    let mut nonempty = false;
    let mut running_seen = false;
    for source in fixtures {
        let doc = crate::svg::parse_svg_document(source).unwrap();
        let n = nodes(&doc.root);
        let mut paths = Vec::new();
        animation_paths(&doc.root, &mut Vec::new(), &mut paths);
        assert!(!paths.is_empty());
        let controls = vec![(paths[0].clone(), "begin".into(), 0.25),
            (paths[0].clone(), "end".into(), 3.5)];
        for controls in [&[][..], controls.as_slice()] {
            for time in [0.0, 0.5, 1.5, 3.25, 8.0] {
                for initial_running in [false, true] {
                    let sample = || {
                        let mut running = initial_running;
                        let values = sample_svg_animation_overrides_with_controls(&doc, time, controls, &mut running);
                        (values, running)
                    };
                    let ((actual, work), visits) = with_sample_visits(|| run(false, sample));
                    let ((expected, old), old_visits) = with_sample_visits(|| run(true, sample));
                    assert_eq!(actual, expected);
                    assert_eq!(visits, [n, if has_typed_motion(&doc.root) { n } else { 0 }]);
                    assert_eq!(old_visits, [n, n], "reference must retain unconditional dispatch");
                    assert_eq!(work[0], n);
                    assert_eq!(old[0], 3 * n);
                    assert_eq!(&work[1..], &old[1..]);
                    nonempty |= !actual.0.is_empty();
                    running_seen |= actual.1 && !initial_running;
                    for path in &paths {
                        let start = || animation_start_seconds_for_path(&doc, path, time, controls).map(f32::to_bits);
                        let (actual, work) = run(false, start);
                        let (expected, old) = run(true, start);
                        assert_eq!(actual, expected);
                        assert_eq!(work[0], n);
                        assert_eq!(old[0], 2 * n);
                        assert_eq!(work[1], 0, "start caller must not collect ID refs");
                        assert_eq!(&work[1..], &old[1..]);
                    }
                    // Selected samples exercise the real SVG painter without text/font setup.
                    if time == 0.5 && !initial_running {
                        let raster = |values: &[SvgAnimationOverride]| {
                            let sampled = svg_document_with_animation_overrides(&doc, values);
                            crate::svg::rasterize_svg_document_to_rgba(&sampled, 64, 32,
                                (64.0, 32.0), crate::types::Color::BLACK, None, None).unwrap()
                        };
                        let pixels = raster(&actual.0);
                        assert_eq!(pixels, raster(&expected.0));
                        assert!(pixels.chunks_exact(4).any(|p| p[3] != 0));
                    }
                }
            }
        }
    }
    assert!(nonempty && running_seen, "sampling oracle must exercise active animations");
}

#[test]
fn svg_animation_fused_metadata_rebuilds_after_raw_mutation_and_clone_override() {
    let seed = crate::svg::parse_svg_document(r##"<svg><path id="p" d="M 0 0 L 10 0"/><rect id="r" width="8" height="8"/><animate id="a" href="#r" attributeName="x" to="10" dur="2s"/><animateMotion href="#r" dur="2s"><mpath href="#p"/></animateMotion></svg>"##).unwrap();
    for variant in 0..7 {
        let mut doc = seed.clone();
        let _ = run(false, || collect_animation_metadata::<true>(&doc.root));
        match variant {
            0 => doc.root.children[0].set_attribute("d", Some("M 0 0 L 0 20")),
            1 => doc.root.children[1].set_attribute("id", Some("other")),
            2 => doc.root.children[2].animation.as_mut().unwrap().values.to = Some("30".into()),
            3 => doc.root.children.reverse(),
            4 => { doc.root.children.remove(0); },
            5 => doc.root.children.push(seed.root.children[2].clone()),
            _ => doc = svg_document_with_animation_overrides(&doc,
                &[(vec![0], "d".into(), "M 0 0 L 30 0".into())]),
        }
        let sample = || {
            let mut running = false;
            (sample_svg_animation_overrides_with_controls(&doc, 1.0, &[], &mut running), running)
        };
        assert_eq!(run(false, sample).0, run(true, sample).0);
        let (actual, _) = run(false, || collect_animation_metadata::<true>(&doc.root));
        let (old, _) = run(true, || collect_animation_metadata::<true>(&doc.root));
        assert_eq!(actual.id_paths, old.id_paths);
        assert_eq!(actual.animation_defs, old.animation_defs);
        assert_eq!(actual.animation_paths, old.animation_paths);
        assert_eq!(actual.has_motion, old.has_motion);
        assert_eq!(seed.root.children[0].attr("d"), Some("M 0 0 L 10 0"));
    }
}

fn has_typed_motion(node: &SvgNode) -> bool {
    matches!(node.animation.as_ref(), Some(animation) if animation.kind == SvgAnimationKind::AnimateMotion)
        || node.children.iter().any(has_typed_motion)
}

fn assert_motion_dispatch(doc: &SvgDocument, expected_motion: bool, time: f32, initial_running: bool) {
    let n = nodes(&doc.root);
    assert_eq!(has_typed_motion(&doc.root), expected_motion);
    let (metadata, _) = run(false, || collect_animation_metadata::<true>(&doc.root));
    assert_eq!(metadata.has_motion, expected_motion);
    let sample = || {
        let mut running = initial_running;
        (sample_svg_animation_overrides_with_controls(doc, time, &[], &mut running), running)
    };
    let ((actual, work), visits) = with_sample_visits(|| run(false, sample));
    let ((expected, old_work), old_visits) = with_sample_visits(|| run(true, sample));
    assert_eq!(actual, expected, "time={time}, initially running={initial_running}");
    assert_eq!(visits, [n, if expected_motion { n } else { 0 }]);
    assert_eq!(old_visits, [n, n], "legacy dispatch must not consult metadata flag");
    assert_eq!(work[0], n);
    assert_eq!(old_work[0], 3 * n);
    assert_eq!(&work[1..], &old_work[1..]);
    let raster = |values: &[SvgAnimationOverride]| {
        let sampled = svg_document_with_animation_overrides(doc, values);
        crate::svg::rasterize_svg_document_to_rgba(&sampled, 64, 32,
            (64.0, 32.0), crate::types::Color::BLACK, None, None).unwrap()
    };
    let pixels = raster(&actual.0);
    assert_eq!(pixels, raster(&expected.0));
    assert!(pixels.chunks_exact(4).any(|p| p[3] != 0));
}

#[test]
fn svg_animation_motion_dispatch_exact_visits_and_pixels() {
    let cases = [
        ("", false),
        ("<animate href='#r' attributeName='x' from='0' to='12' dur='2s'/>", false),
        ("<animateMotion href='#r' path='M 0 0 L 12 0' dur='2s'/>", true),
        ("<animateMotion id='motion' href='#r' path='M 0 0 L 12 0' begin='20s' dur='2s'/>", true),
        ("<animateMotion href='#absent' path='invalid' dur='2s'/>", true),
        ("<animateMotion href='#r' path='M 0 0' dur='0s'/>", true),
        ("<animateMotion href='#r' path='' dur='2s' fill='freeze'/>", true),
        ("<animateMotion href='#r' path='M 0 0 L 12 0' dur='1s' fill='freeze'/>", true),
        ("<animateMotion href='#r' path='M 0 0 L 12 0' dur='1s' fill='remove'/>", true),
        ("<animateMotion path='M 0 0 L 12 0' begin='click' dur='2s'/>", true),
        ("<animateTransform href='#r' attributeName='transform' type='translate' from='0 0' to='4 0' dur='2s'/><path id='p' d='M 0 0 L 8 0'/><path id='p' d='M 0 0 L 0 8'/><animateMotion href='#r' dur='2s'><mpath href='#p'/><mpath href='#absent'/></animateMotion>", true),
    ];
    for siblings in [0, 1, 24, 129] {
        let padding = "<g><g><rect width='1' height='1'/></g></g>".repeat(siblings);
        for (animation, expected_motion) in cases {
            let doc = crate::svg::parse_svg_document(&format!(
                "<svg width='64' height='32'><rect id='r' width='8' height='8' fill='red'/>{padding}<g>{animation}</g></svg>"
            )).unwrap();
            for time in [0.0, 0.5, 3.0, 21.0] {
                for initially_running in [false, true] {
                    assert_motion_dispatch(&doc, expected_motion, time, initially_running);
                }
            }
        }
    }
}

#[test]
fn svg_animation_motion_dispatch_rechecks_public_typed_mutations() {
    let mut doc = crate::svg::parse_svg_document(
        "<svg width='64' height='32'><rect id='r' width='8' height='8' fill='red'/><animate href='#r' attributeName='x' to='8' dur='2s'/></svg>"
    ).unwrap();
    let motion_doc = crate::svg::parse_svg_document(
        "<svg><animateMotion href='#r' path='M 0 0 L 8 0' dur='2s'/></svg>"
    ).unwrap();
    let motion = motion_doc.root.children[0].clone();
    assert!(motion.attr("id").is_none());
    assert_motion_dispatch(&doc, false, 0.5, false);
    doc.root.children.push(motion);
    assert_motion_dispatch(&doc, true, 0.5, false);
    // Raw attributes and element kind do not replace the sampler's typed dispatch.
    doc.root.children[2].set_attribute("id", Some("changed"));
    doc.root.children[2].set_attribute("path", Some("invalid"));
    assert_motion_dispatch(&doc, true, 0.5, false);
    let mut clone = doc.clone();
    clone.root.children[2].animation.as_mut().unwrap().kind = SvgAnimationKind::Animate;
    assert_motion_dispatch(&clone, false, 0.5, false);
    assert_motion_dispatch(&doc, true, 0.5, false);
    doc.root.children.reverse();
    assert_motion_dispatch(&doc, true, 0.5, false);
    doc.root.children[0].animation = None;
    assert_motion_dispatch(&doc, false, 0.5, false);
    doc.root.children.remove(0);
    assert_motion_dispatch(&doc, false, 0.5, false);
}
