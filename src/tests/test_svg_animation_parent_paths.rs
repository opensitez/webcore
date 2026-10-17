use super::*;
use std::cell::Cell;

thread_local! {
    // Visits, unconditional edge-parent copies, fallback-parent copies, copied indices.
    static WORK: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
}

pub(super) fn record(index: usize, amount: usize) {
    WORK.with(|slot| {
        let mut work = slot.get(); work[index] += amount; slot.set(work);
    });
}

fn run<T>(f: impl FnOnce() -> T) -> (T, [usize; 4]) {
    struct Restore([usize; 4]);
    impl Drop for Restore { fn drop(&mut self) { WORK.with(|slot| slot.set(self.0)); } }
    let _restore = Restore(WORK.with(|slot| slot.replace([0; 4])));
    let value = f();
    (value, WORK.with(Cell::get))
}

// Frozen original recursion, including both the per-edge copy and the extra
// fallback clone. No calls to the candidate collector or derived-parent helper.
fn legacy_collect(
    root: &SvgNode, node: &SvgNode, path: &mut Vec<usize>, parent_path: Option<Vec<usize>>,
    elapsed: f32, ids: &[(String, Vec<usize>, Option<String>)],
    defs: &HashMap<String, SvgAnimationElement>, paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl], running: &mut bool, out: &mut Vec<SvgAnimationOverride>,
    active: &mut HashMap<(Vec<usize>, String), String>, motion_only: bool,
) {
    record(0, 1);
    if let Some(anim) = &node.animation
        && (anim.kind == SvgAnimationKind::AnimateMotion) == motion_only
    {
        let target = anim.href.as_deref().and_then(|href| href.strip_prefix('#'))
            .and_then(|id| ids.iter().find(|(found, _, _)| found == id))
            .map(|(_, path, _)| path.clone())
            .or_else(|| parent_path.as_ref().map(|parent| {
                record(2, 1); record(3, parent.len()); parent.clone()
            }));
        let motion_path = resolve_animation_motion_path(anim, node, ids);
        let base = target.as_ref().and_then(|path| {
            let attr = animation_target_attr_name(anim)?;
            active.get(&(path.clone(), attr.clone())).cloned().or_else(|| {
                (!motion_only).then(|| node_at_path_ref(root, path)).flatten()
                    .and_then(|target| animation_base_attr(target, anim))
            })
        });
        if let (Some(target), Some((attr, sample))) = (target,
            sample_animation_override(anim, elapsed, motion_path.as_deref(), base.as_deref(),
                defs, paths, controls, path))
        {
            active.insert((target.clone(), attr.clone()), sample.clone());
            out.push((target, attr, sample));
        }
        if animation_still_running(anim, path, elapsed, defs, paths, controls) { *running = true; }
    }
    for (index, child) in node.children.iter().enumerate() {
        record(1, 1); record(3, path.len());
        let parent = path.clone();
        path.push(index);
        legacy_collect(root, child, path, Some(parent), elapsed, ids, defs, paths,
            controls, running, out, active, motion_only);
        path.pop();
    }
}

fn legacy_sample(doc: &SvgDocument, elapsed: f32, controls: &[SvgAnimationControl],
    running: &mut bool) -> Vec<SvgAnimationOverride>
{
    // Metadata is deliberately unchanged/shared: this oracle isolates sampler
    // recursion. Existing fused_metadata_tests keep their metadata-only switch.
    let SvgAnimationMetadata { id_paths, animation_defs, animation_paths, .. } =
        collect_animation_metadata::<true>(&doc.root);
    let mut out = Vec::new();
    let mut ordinary = HashMap::new();
    legacy_collect(&doc.root, &doc.root, &mut Vec::new(), None, elapsed,
        &id_paths, &animation_defs, &animation_paths, controls, running, &mut out, &mut ordinary, false);
    let mut motion = Vec::new();
    legacy_collect(&doc.root, &doc.root, &mut Vec::new(), None, elapsed,
        &id_paths, &animation_defs, &animation_paths, controls, running, &mut motion, &mut HashMap::new(), true);
    for (path, attr, value) in motion {
        let base = ordinary.get(&(path.clone(), attr.clone())).map(String::as_str)
            .or_else(|| node_at_path_ref(&doc.root, &path).and_then(|node| node.attr(&attr)));
        let value = match base.filter(|base| !base.trim().is_empty()) {
            Some(base) => format!("{base} {value}"), None => value,
        };
        out.push((path, attr, value));
    }
    out
}

fn shape(node: &SvgNode, depth: usize) -> (usize, usize) {
    let mut result = (1, 0);
    for child in &node.children {
        let (nodes, indices) = shape(child, depth + 1);
        result.0 += nodes;
        result.1 += depth + indices;
    }
    result
}

fn pair(doc: &SvgDocument, time: f32, controls: &[SvgAnimationControl], initially_running: bool)
    -> (Vec<SvgAnimationOverride>, bool, [usize; 4], [usize; 4])
{
    let (actual, work) = run(|| {
        let mut running = initially_running;
        let values = sample_svg_animation_overrides_with_controls(doc, time, controls, &mut running);
        (values, running)
    });
    let (expected, old) = run(|| {
        let mut running = initially_running;
        let values = legacy_sample(doc, time, controls, &mut running);
        (values, running)
    });
    assert_eq!(actual, expected, "ordered targets, composition, samples, running");
    let (nodes, edge_indices) = shape(&doc.root, 0);
    fn has_motion(node: &SvgNode) -> bool {
        node.animation.as_ref().is_some_and(|animation| animation.kind == SvgAnimationKind::AnimateMotion)
            || node.children.iter().any(has_motion)
    }
    assert_eq!(work[0], nodes * if has_motion(&doc.root) { 2 } else { 1 });
    assert_eq!(old[0], nodes * 2);
    assert_eq!(work[1], 0); assert_eq!(old[1], (nodes - 1) * 2);
    assert_eq!(work[2], old[2], "same fallback target copies");
    assert_eq!(old[3] - work[3], edge_indices * 2);
    (actual.0, actual.1, work, old)
}

#[test]
fn svg_animation_parent_paths_exact_edge_and_fallback_copy_work() {
    for count in [0, 1, 64, 10_000] {
        let leaves = "<rect/>".repeat(count);
        let doc = crate::svg::parse_svg_document(&format!("<svg><g><g>{leaves}</g></g></svg>")).unwrap();
        let (values, running, work, old) = pair(&doc, 0.5, &[], false);
        assert!(values.is_empty() && !running);
        assert_eq!(work[2..], [0, 0]);
        assert_eq!(old[1], 2 * (count + 2));
        assert_eq!(old[3], 2 * (1 + 2 * count));
    }
    let doc = crate::svg::parse_svg_document(r##"<svg><g><g><rect id="r" transform="translate(1 0)">
        <animate attributeName="x" from="0" to="8" dur="2s"/>
        <animateMotion path="M 0 0 L 8 0" dur="2s"/>
        </rect><animate href="#r" attributeName="y" from="0" to="8" dur="2s"/>
        </g></g></svg>"##).unwrap();
    let (values, running, work, _) = pair(&doc, 0.5, &[], false);
    assert!(running && !values.is_empty());
    assert_eq!(work[2], 2, "ordinary and motion implicit targets only");
    assert_eq!(work[3], 6, "two parent paths of length three");
}

#[test]
fn svg_animation_parent_paths_href_duplicate_nested_control_and_pixel_parity() {
    let fixtures = [
        r##"<svg width="64" height="32"><g><rect width="8" height="8" fill="red" transform="translate(1 0)"><animate attributeName="x" values="0;8" dur="2s" repeatCount="2" fill="freeze"/><animateMotion path="M 0 0 L 8 0" dur="2s" additive="sum"/></rect></g></svg>"##,
        r##"<svg width="64" height="32"><rect id="r" width="8" height="8" fill="red"/><rect id="r" x="32" width="8" height="8" fill="blue"/><animate id="clock" href="#r" attributeName="x" to="8" dur="1s"/><animate id="clock" href="#r" attributeName="x" to="16" dur="2s" additive="sum"/><animate href="#r" attributeName="opacity" from="1" to="0" begin="clock.end;click" dur="1s" fill="freeze"/></svg>"##,
        r##"<svg width="64" height="32"><rect width="8" height="8" fill="red"><animate href="#absent" attributeName="x" to="8" dur="2s"/><animate href="other.svg#r" attributeName="y" to="8" dur="2s"/><animate href="" attributeName="opacity" from="1" to=".5" dur="2s"/></rect></svg>"##,
        r##"<svg width="64" height="32"><rect id="r" width="8" height="8" fill="red"/><path id="route" d="M 0 0 L 8 0"/><path id="route" d="M 0 0 L 0 8"/><animateTransform href="#r" attributeName="transform" type="translate" from="0 0" to="8 0" dur="4s"/><animateMotion href="#r" dur="4s"><mpath href="#route"/></animateMotion><animateMotion href="#missing" path="invalid" dur="1s"/></svg>"##,
    ];
    let mut nonempty = false;
    for source in fixtures {
        let doc = crate::svg::parse_svg_document(source).unwrap();
        let controls = [(vec![0, 0, 0], "begin".into(), 0.25),
            (vec![2], "end".into(), 0.75)];
        for controls in [&[][..], controls.as_slice()] {
            for time in [0.0, 0.5, 1.5, 3.25, 8.0] {
                for initial in [false, true] {
                    let (values, _, _, _) = pair(&doc, time, controls, initial);
                    nonempty |= !values.is_empty();
                    if time == 0.5 && !initial {
                        let mut running = false;
                        let old = legacy_sample(&doc, time, controls, &mut running);
                        let raster = |values: &[SvgAnimationOverride]| {
                            let sample = svg_document_with_animation_overrides(&doc, values);
                            crate::svg::rasterize_svg_document_to_rgba(&sample, 64, 32,
                                (64.0, 32.0), crate::types::Color::BLACK, None, None).unwrap()
                        };
                        let pixels = raster(&values);
                        assert_eq!(pixels, raster(&old));
                        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
                    }
                }
            }
        }
    }
    assert!(nonempty);
    let doc = crate::svg::parse_svg_document(r##"<svg><rect id="dup"/><rect id="dup"/><animate href="#dup" attributeName="x" to="8" dur="2s"/></svg>"##).unwrap();
    let (values, _, work, _) = pair(&doc, 0.5, &[], false);
    assert_eq!(values.len(), 1); assert_eq!(values[0].0, vec![0]);
    assert_eq!(work[2], 0, "resolved duplicate ID uses first preorder target, no parent copy");
}

#[test]
fn svg_animation_parent_paths_root_none_empty_parent_and_raw_reparent_parity() {
    let seed = crate::svg::parse_svg_document(
        r#"<svg><animate attributeName="x" from="0" to="8" dur="2s"/></svg>"#).unwrap();
    let (values, running, work, _) = pair(&seed, 0.5, &[], false);
    assert!(running); assert_eq!(values[0].0, Vec::<usize>::new());
    assert_eq!(work[2], 1, "child of root has Some(empty), not None");
    assert_eq!(work[3], 0, "empty path copy has no copied indices");
    let mut root_animation = seed.clone();
    root_animation.root.animation = root_animation.root.children[0].animation.clone();
    root_animation.root.children.clear();
    let (values, running, work, old) = pair(&root_animation, 0.5, &[], false);
    assert!(values.is_empty() && running, "root missing href has no fallback target but still ticks");
    assert_eq!(work, [1, 0, 0, 0]); assert_eq!(old, [2, 0, 0, 0]);
    root_animation.root.set_attribute("id", Some("root"));
    root_animation.root.animation.as_mut().unwrap().href = Some("#root".into());
    let (values, _, work, _) = pair(&root_animation, 0.5, &[], false);
    assert_eq!(values.len(), 1); assert!(values[0].0.is_empty()); assert_eq!(work[2], 0);

    let source = r##"<svg><g><rect id="r"/><animate attributeName="x" to="8" dur="2s"/></g><g/><animate href="#r" attributeName="y" to="8" dur="2s"/></svg>"##;
    let original = crate::svg::parse_svg_document(source).unwrap();
    for variant in 0..5 {
        let mut doc = original.clone();
        match variant {
            0 => doc.root.children.reverse(),
            1 => {
                let animation = doc.root.children[0].children.pop().unwrap();
                doc.root.children[1].children.push(animation);
            }
            2 => doc.root.children[0].children[0].set_attribute("id", Some("other")),
            3 => {
                let animation = doc.root.children[0].children.pop().unwrap();
                doc.root.children[2].children.push(animation);
            }
            _ => doc.root.children.push(doc.root.children[0].clone()),
        }
        let (values, running, _, _) = pair(&doc, 0.5, &[], false);
        assert!(running && !values.is_empty());
    }
}
