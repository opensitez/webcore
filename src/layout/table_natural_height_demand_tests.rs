use super::*;
use std::cell::Cell;

thread_local! {
    static REFERENCE: Cell<bool> = const { Cell::new(false) };
    static WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
pub(super) fn record_scan() { WORK.with(|v| { let mut n = v.get(); n[0] += 1; v.set(n); }); }
pub(super) fn record_child() { WORK.with(|v| { let mut n = v.get(); n[1] += 1; v.set(n); }); }

struct Scope(bool, [usize; 2]);
impl Scope {
    fn enter(reference: bool) -> Self {
        Self(REFERENCE.with(|v| v.replace(reference)), WORK.with(|v| v.replace([0; 2])))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        REFERENCE.with(|v| v.set(self.0));
        WORK.with(|v| v.set(self.1));
    }
}

fn compare(actual: &WebCore, expected: &WebCore) {
    assert_eq!((actual.node_id, &actual.tag, &actual.text),
        (expected.node_id, &expected.tag, &expected.text));
    assert_eq!(format!("{:?}", actual.style), format!("{:?}", expected.style));
    // Includes all retained line/caret, fragment, dirty and constraint fields.
    assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout));
    assert_eq!(actual.children.len(), expected.children.len());
    for (a, b) in actual.children.iter().zip(&expected.children) { compare(a, b); }
    assert!(actual.shadow_root.is_none() && expected.shadow_root.is_none());
}

#[test]
fn table_natural_height_demand_exact_scans_and_children() {
    for align in ["top", "baseline", "middle", "bottom"] {
        let source = format!("<style>table{{border-spacing:0}}td{{padding:0;vertical-align:{align}}}\
            div{{width:20px;height:10px}}</style><table>{}</table>",
            "<tr><td><div></div></td></tr>".repeat(12));
        let run = |reference| {
            let _scope = Scope::enter(reference);
            let mut doc = crate::parse_html(&source);
            let mut engine = LayoutEngine::new();
            engine.layout(&mut doc, 320.0);
            (doc.root, WORK.with(Cell::get))
        };
        let (old, old_work) = run(true);
        let (new, new_work) = run(false);
        compare(&new, &old);
        assert_eq!(old_work, [12, 12], "{align}: oracle must execute the original scan");
        assert_eq!(new_work, if matches!(align, "middle" | "bottom") { [12, 12] } else { [0, 0] });
    }
}

#[test]
fn table_natural_height_demand_geometry_carets_and_pixels_match_original() {
    let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
    for scale in [1.0, 2.0] {
        for align in ["top", "baseline", "middle", "bottom"] {
            for collapse in ["collapse", "separate"] {
                let source = format!("<style>body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
                    table{{width:100%;height:180px;border-collapse:{collapse};border-spacing:3px}}\
                    td{{padding:3px;border:2px solid black;vertical-align:{align}}}\
                    #percent{{height:50%;min-height:10%;background:red}}\
                    td::before{{content:'prefix ';color:green}}</style>\
                    <table><caption>caption</caption><tr><td rowspan=2>ffi &#1488;&#1489;&#1490; words\
                    <span style='display:none'>hidden</span><div id=percent>percentage</div>\
                    <input value='label'></td><td>long wrapping cell words</td></tr>\
                    <tr><td><table style='height:auto'><tr><td>nested</td></tr></table></td></tr>\
                    <tr><td colspan=2 style='height:40px'><span>tail</span></td></tr></table>");
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let seed = renderer.load_html_vp(&source, 360.0, 280.0);
                let mut run = |reference| {
                    let _scope = Scope::enter(reference);
                    let mut doc = seed.clone();
                    let mut snapshots = Vec::new();
                    for width in [360.0, 160.0, 360.0] {
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 280.0;
                        engine.scale = scale;
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout_no_cascade(&mut doc, width);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (280.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        snapshots.push((doc.root.clone(), pixels.data().to_vec()));
                    }
                    (snapshots, WORK.with(Cell::get))
                };
                let (old, old_work) = run(true);
                let (new, new_work) = run(false);
                for (a, b) in new.iter().zip(&old) {
                    compare(&a.0, &b.0);
                    assert_eq!(a.1, b.1, "DPR={scale}, {align}, {collapse}");
                }
                assert!(old_work[0] > 0 && old_work[1] > 0);
                if matches!(align, "middle" | "bottom") { assert_eq!(new_work, old_work); }
                else { assert_eq!(new_work, [0, 0]); }
            }
        }
    }
}
