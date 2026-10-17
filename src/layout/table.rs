use super::Constraints;
use crate::layout::block::apply_relative_offset;
use crate::layout::{LayoutEngine, ResolvedBox, layout_positioned, shift_rects};
use crate::types::*;

#[cfg(test)]
#[path = "../tests/test_table_span_conformance.rs"]
mod table_span_conformance;

#[cfg(test)]
#[path = "../tests/test_table_caption_mapping.rs"]
mod table_caption_mapping;

#[cfg(test)]
mod cellpadding_phase_tests {
    use super::*;

    fn padding(doc: &Document, selector: &str) -> [CssLength; 4] {
        let style = &crate::dom::query_selector(&doc.root, selector).unwrap().style;
        [style.padding_top.clone(), style.padding_right.clone(),
            style.padding_bottom.clone(), style.padding_left.clone()]
    }

    #[test]
    fn table_cellpadding_hint_author_priority_logical_layers_and_variables() {
        let mut doc = crate::parse_html(r#"<!doctype html><style>
            #one{padding:1px}#zero{padding:0}#sides{padding:1px 2px 3px 4px!important}
            #sides{padding:8px}#variable{--pad:0;padding:var(--pad)}
            #logical{direction:rtl;padding-inline-start:3px}
            @layer first{#layered{padding:1px}}
            @layer second{#layered{padding:5px;padding:revert-layer}}
            </style><table cellpadding=9><tr><td>Plain</td><td id=one>One</td>
            <td id=zero>Zero</td><td id=sides>Sides</td><td id=variable>Variable</td>
            <td id=logical>Logical</td><th id=layered>Layered</th></tr></table>"#);
        LayoutEngine::new().layout(&mut doc, 800.0);
        for (selector, expected) in [("td", [9.0; 4]), ("#one", [1.0; 4]),
            ("#zero", [0.0; 4]), ("#sides", [1.0, 2.0, 3.0, 4.0]),
            ("#variable", [0.0; 4]), ("#logical", [9.0, 3.0, 9.0, 9.0]),
            ("#layered", [1.0; 4])] {
            let actual = padding(&doc, selector);
            for (actual, expected) in actual.iter().zip(expected) {
                assert_eq!(actual.resolve(16.0, 800.0, 16.0), expected, "{selector}");
            }
        }
    }

    #[test]
    fn table_cellpadding_hint_nested_mutation_and_removal_match_cold() {
        let html = |attribute: &str| format!(r#"<!doctype html><style>
            body{{margin:0}}#authored{{padding:1px}}
            </style><table id=outer {attribute}><tr><td id=outercell>Outer</td>
            <td id=authored>Author</td><td><table><tr><td id=plain>Nested</td></tr></table>
            <table cellpadding=3><tr><th id=inner>Inner</th></tr></table></td></tr></table>"#);
        let mut warm = crate::parse_html(&html("cellpadding=6"));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut warm, 800.0);
        let outer = warm.get_element_by_id("outer").unwrap();
        for value in [Some("2"), Some("0"), Some("invalid"), None, Some("8")] {
            if let Some(value) = value { warm.set_attribute(outer, "cellpadding", value); }
            else { warm.remove_attribute(outer, "cellpadding"); }
            engine.layout(&mut warm, 800.0);
            let attribute = value.map(|value| format!("cellpadding={value}")).unwrap_or_default();
            let mut cold = crate::parse_html(&html(&attribute));
            LayoutEngine::new().layout(&mut cold, 800.0);
            for selector in ["#outercell", "#authored", "#plain", "#inner"] {
                assert_eq!(padding(&warm, selector), padding(&cold, selector), "{selector}: {value:?}");
                assert_eq!(crate::dom::query_selector(&warm.root, selector).unwrap().layout.border_rect,
                    crate::dom::query_selector(&cold.root, selector).unwrap().layout.border_rect,
                    "{selector}: {value:?}");
            }
            assert_eq!(padding(&warm, "#authored"), std::array::from_fn(|_| CssLength::Px(1.0)));
            assert_eq!(padding(&warm, "#plain"), std::array::from_fn(|_| CssLength::Px(1.0)));
            assert_eq!(padding(&warm, "#inner"), std::array::from_fn(|_| CssLength::Px(3.0)));
        }
    }

    #[test]
    fn table_cellpadding_hint_geometry_does_not_mutate_computed_cell_styles() {
        let mut doc = crate::parse_html("<!doctype html><table cellpadding=7><tr><td id=a>First</td><td id=b style='padding:1px'>Second</td></tr></table>");
        let mut engine = LayoutEngine::new();
        doc.stylesheet.rebuild_index();
        crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0,
            800.0, 600.0, 0, false);
        let a = crate::dom::query_selector(&doc.root, "#a").unwrap().style.clone();
        let b = crate::dom::query_selector(&doc.root, "#b").unwrap().style.clone();
        for width in [800.0, 640.0, 800.0] {
            crate::dom::mark_layout_dirty(&mut doc.root);
            engine.layout_no_cascade(&mut doc, width);
            assert!(std::sync::Arc::ptr_eq(&a, &crate::dom::query_selector(&doc.root, "#a").unwrap().style));
            assert!(std::sync::Arc::ptr_eq(&b, &crate::dom::query_selector(&doc.root, "#b").unwrap().style));
        }
        assert_eq!(padding(&doc, "#a"), std::array::from_fn(|_| CssLength::Px(7.0)));
        assert_eq!(padding(&doc, "#b"), std::array::from_fn(|_| CssLength::Px(1.0)));
    }
}

#[cfg(test)]
thread_local! {
    static TABLE_REPEAT_CELL_BOX_SETUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TABLE_CELL_BOX_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TABLE_SCAN_INELIGIBLE_HEIGHTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TABLE_PERCENTAGE_HEIGHT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TABLE_DROP_IGNORED_WHITESPACE_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TABLE_ORPHAN_CLASSIFICATION_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Plain unwrap visits, separate orphan visits, fused visits, orphan predicates.
    static TABLE_ORPHAN_CLASSIFICATION_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

fn resolve_cell_box(
    engine: &LayoutEngine, cell: &WebCore, font_px: f32, containing_w: f32, root_font_px: f32,
) -> ResolvedBox {
    #[cfg(test)]
    TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(count.get() + 1));
    engine.res_box_for_node(cell, font_px, containing_w, root_font_px)
}

fn retained_cell_box(rb: ResolvedBox, resolve: impl FnOnce() -> ResolvedBox) -> ResolvedBox {
    #[cfg(test)]
    if TABLE_REPEAT_CELL_BOX_SETUP.with(|flag| flag.get()) { return resolve(); }
    let _ = resolve;
    rb
}

// ─── Border conflict resolution for border-collapse ───────────────────────────
// CSS Tables 3 border specificity: hidden > wider > style priority.

fn border_style_priority(s: BorderStyle) -> i32 {
    match s {
        BorderStyle::Double => 9,
        BorderStyle::Solid => 8,
        BorderStyle::Dashed => 7,
        BorderStyle::Dotted => 6,
        BorderStyle::Ridge => 5,
        BorderStyle::Outset => 4,
        BorderStyle::Groove => 3,
        BorderStyle::Inset => 2,
        BorderStyle::Hidden => 10,
        BorderStyle::None => 0,
    }
}

/// Returns true if side `a` wins over side `b` in border-collapse conflict resolution.
fn border_wins(a_width: f32, a_style: BorderStyle, b_width: f32, b_style: BorderStyle) -> bool {
    if a_style == BorderStyle::Hidden || b_style == BorderStyle::Hidden {
        return a_style == BorderStyle::Hidden;
    }
    if a_style == BorderStyle::None && b_style == BorderStyle::None {
        return true;
    }
    if a_style == BorderStyle::None {
        return false;
    }
    if b_style == BorderStyle::None {
        return true;
    }
    if a_width != b_width {
        return a_width > b_width;
    }
    let pa = border_style_priority(a_style);
    let pb = border_style_priority(b_style);
    if pa != pb {
        return pa > pb;
    }
    true // tie: first cell wins
}

// ─── TableCellSlot: 2D grid for rowspan/colspan tracking ─────────────────────

#[derive(Default, Clone)]
struct TableCellSlot {
    /// Index into the owning row's children.
    box_path: Option<(usize /*row*/, usize /*cell_in_row*/)>,
    owner_col: usize,
    colspan: usize,
    rowspan: usize,
}

impl TableCellSlot {
    fn is_origin(&self, row: usize, col: usize) -> bool {
        self.owner_col == col && self.box_path.is_some_and(|(owner, _)| owner == row)
    }
}

enum TableOriginRows {
    Scan,
    Dense,
    Sparse { columns: Vec<usize>, offsets: Vec<usize> },
}

impl TableOriginRows {
    fn new(grid: &[Vec<TableCellSlot>], count: usize) -> Self {
        #[cfg(test)]
        if origin_walk_tests::legacy_enabled() { return Self::Scan; }
        // Grid construction counts each unique, unoccupied origin. A full
        // origin count proves dense rows without a second inspection or buffer.
        let width = grid.first().map_or(0, Vec::len);
        if count == grid.len() * width { return Self::Dense; }
        let mut columns = Vec::with_capacity(count);
        let mut offsets = Vec::with_capacity(grid.len() + 1);
        for (r, row) in grid.iter().enumerate() {
            offsets.push(columns.len());
            for (c, slot) in row.iter().enumerate() {
                #[cfg(test)]
                origin_walk_tests::record_slot();
                if slot.is_origin(r, c) { columns.push(c); }
            }
        }
        offsets.push(columns.len());
        #[cfg(test)]
        origin_walk_tests::record_storage(columns.capacity(), offsets.capacity());
        Self::Sparse { columns, offsets }
    }

    fn columns<'a>(&'a self, grid: &'a [Vec<TableCellSlot>], row: usize)
        -> impl Iterator<Item = usize> + 'a
    {
        let (range, columns): (_, &[usize]) = match self {
            Self::Scan | Self::Dense => (0..grid[row].len(), &[]),
            Self::Sparse { columns, offsets } =>
                (0..0, &columns[offsets[row]..offsets[row + 1]]),
        };
        #[cfg(test)]
        let (range, columns) = if origin_walk_tests::legacy_enabled() {
            (0..grid[row].len(), &[][..])
        } else { (range, columns) };
        range.chain(columns.iter().copied()).filter(move |&col| {
            #[cfg(test)]
            {
                origin_walk_tests::record_slot();
                if origin_walk_tests::legacy_enabled() {
                    return grid[row][col].is_origin(row, col);
                }
            }
            !matches!(self, Self::Scan) || grid[row][col].is_origin(row, col)
        })
    }
}

#[cfg(test)]
mod origin_walk_tests {
    use super::*;

    #[derive(Clone, Copy, Default, Debug)]
    struct Work { slots: usize, position_slots: usize, buffers: usize, index_bytes: usize }

    thread_local! {
        static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WORK: std::cell::Cell<Work> = std::cell::Cell::new(Work::default());
        static POSITION_SCAN_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static POSITION_SAMPLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn legacy_enabled() -> bool { LEGACY.with(|flag| flag.get()) }
    pub(super) fn legacy_positioning_enabled() -> bool { POSITION_SCAN_REFERENCE.with(|flag| flag.get()) }
    pub(super) struct PositionSample(bool);
    impl Drop for PositionSample {
        fn drop(&mut self) { POSITION_SAMPLE.with(|flag| flag.set(self.0)); }
    }
    pub(super) fn position_sample() -> PositionSample {
        PositionSample(POSITION_SAMPLE.with(|flag| flag.replace(true)))
    }
    pub(super) fn record_slot() {
        WORK.with(|work| {
            let mut value = work.get();
            value.slots += 1;
            value.position_slots += usize::from(POSITION_SAMPLE.with(|flag| flag.get()));
            work.set(value);
        });
    }
    pub(super) fn record_storage(columns: usize, offsets: usize) {
        WORK.with(|work| {
            let mut value = work.get();
            value.buffers += usize::from(columns > 0) + usize::from(offsets > 0);
            value.index_bytes += (columns + offsets) * std::mem::size_of::<usize>();
            work.set(value);
        });
    }

    fn reference<R>(legacy: bool, run: impl FnOnce() -> R) -> (R, Work) {
        struct Restore(bool, Work);
        impl Drop for Restore {
            fn drop(&mut self) {
                LEGACY.with(|flag| flag.set(self.0));
                WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(legacy)),
            WORK.with(|work| work.replace(Work::default())));
        let result = run();
        (result, WORK.with(|work| work.get()))
    }

    fn positioning_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> (R, Work) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { POSITION_SCAN_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(POSITION_SCAN_REFERENCE.with(|flag| flag.replace(legacy)));
        reference(false, run)
    }

    fn positioning_geometry(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (
            &node.tag, &node.text, node.layout.border_rect, node.layout.padding_rect,
            node.layout.content_rect, node.layout.margin_rect, node.layout.baseline,
            node.layout.scroll_width, node.layout.scroll_height,
            &node.layout.box_fragments, &node.layout.collapsed_border_segments,
            node.layout.line_cache.iter().map(|line| (
                line.x, line.y, line.width, line.height, line.text_start,
                line.text_length, &line.char_x,
            )).collect::<Vec<_>>(),
        )));
        for child in &node.children { positioning_geometry(child, out); }
    }

    #[test]
    fn table_final_origin_positioning_sparse_reduction_and_dense_no_allocation() {
        for dense in [false, true] {
            let cells = if dense { "<td>cell words</td>".repeat(64) }
                else { "<td colspan=64>cell words</td>".to_owned() };
            let source = format!("<style>body{{margin:0}}td{{padding:2px;border:1px solid}}</style><table>{}</table>",
                format!("<tr>{cells}</tr>").repeat(24));
            let run = |legacy| positioning_reference(legacy, || {
                let doc = crate::tests::harness::parse_and_layout(&source, 500.0);
                let mut snapshot = Vec::new();
                positioning_geometry(&doc.root, &mut snapshot);
                snapshot
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0, expected.0, "dense={dense}");
            assert!(actual.1.position_slots > 0);
            assert_eq!(actual.1.buffers, expected.1.buffers);
            assert_eq!(actual.1.index_bytes, expected.1.index_bytes);
            if dense {
                assert_eq!(actual.1.position_slots, expected.1.position_slots);
                assert_eq!(actual.1.buffers, 0);
                assert_eq!(actual.1.index_bytes, 0);
            } else {
                assert_eq!(actual.1.position_slots * 64, expected.1.position_slots,
                    "actual {:?}, reference {:?}", actual.1, expected.1);
            }
        }
    }

    #[test]
    fn table_final_origin_positioning_resize_spans_alignment_percentage_parity() {
        for collapse in ["separate", "collapse"] {
            for layout in ["auto", "fixed"] {
                for direction in ["ltr", "rtl"] {
                    let source = format!("<style>body{{margin:0}}table{{width:85%;height:240px;table-layout:{layout};border-collapse:{collapse};direction:{direction};border-spacing:3px}}td{{padding:2%;border:3px solid;vertical-align:middle}}td:last-child{{vertical-align:bottom}}caption{{caption-side:bottom}}</style><table><caption>caption words</caption><colgroup span=9></colgroup><tbody><tr><td id=cell rowspan=0 style='height:40%'><div style='height:50%'>mixed abc אבג words</div></td><td rowspan=3>B</td></tr><tr><td colspan=3 rowspan=2>C</td><td>D</td></tr><tr><td>E</td></tr></tbody><tbody><tr><td colspan=8>last group</td></tr></tbody></table>");
                    let run = |legacy| positioning_reference(legacy, || {
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                        let mut snapshots = Vec::new();
                        for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                            if pass > 0 {
                                let id = frame.doc.get_element_by_id("cell").unwrap();
                                frame.doc.set_attribute(id, "style", "width:30%;font-size:20px;padding:4%;height:35%;vertical-align:bottom");
                                frame.doc.set_attribute(id, "rowspan", if pass == 1 { "2" } else { "0" });
                                frame.doc.set_attribute(id, "colspan", if pass == 1 { "3" } else { "1" });
                                frame.resize(width, 400.0);
                                frame.mark_layout_dirty();
                            }
                            frame.update_frame();
                            let mut snapshot = Vec::new();
                            positioning_geometry(&frame.doc.root, &mut snapshot);
                            snapshots.push(snapshot);
                        }
                        snapshots
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert_eq!(actual.0, expected.0, "{collapse}/{layout}/{direction}");
                    assert!(actual.1.position_slots < expected.1.position_slots,
                        "{collapse}/{layout}/{direction}: {:?} vs {:?}", actual.1, expected.1);
                }
            }
        }
    }

    fn positions(origins: &TableOriginRows, grid: &[Vec<TableCellSlot>]) -> Vec<(usize, usize)> {
        (0..grid.len()).flat_map(|r| origins.columns(grid, r).map(move |c| (r, c))).collect()
    }

    #[test]
    fn table_origin_walk_sparse_work_and_dense_allocation_contract() {
        let sparse: Vec<_> = (0..128).map(|r| vec![TableCellSlot {
            box_path: Some((r, 0)), owner_col: 0, colspan: 128, rowspan: 1,
        }; 128]).collect();
        let run = |legacy| reference(legacy, || {
            let origins = TableOriginRows::new(&sparse, 128);
            (0..5).map(|_| positions(&origins, &sparse)).collect::<Vec<_>>()
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1.slots, 128 * 128 + 5 * 128);
        assert_eq!(expected.1.slots, 5 * 128 * 128);
        assert!(actual.1.slots * 4 < expected.1.slots);
        assert_eq!(actual.1.buffers, 2);
        assert_eq!(actual.1.index_bytes, 257 * std::mem::size_of::<usize>());
        let dense: Vec<_> = (0..8).map(|r| (0..8).map(|c| TableCellSlot {
            box_path: Some((r, c)), owner_col: c, colspan: 1, rowspan: 1,
        }).collect()).collect();
        let actual = reference(false, || {
            let origins = TableOriginRows::new(&dense, 64);
            assert!(matches!(origins, TableOriginRows::Dense));
            positions(&origins, &dense)
        });
        assert_eq!(actual.0, reference(true, || positions(&TableOriginRows::Scan, &dense)).0);
        assert_eq!(actual.1.buffers, 0);
        assert_eq!(actual.1.index_bytes, 0);
        assert_eq!(actual.1.slots, 64);
    }

    #[test]
    fn table_origin_walk_preserves_malformed_and_group_limited_ownership() {
        for body in [
            "<tr><td>A</td><td rowspan=3>B</td></tr><tr><td colspan=3 rowspan=2>C</td><td>D</td></tr><tr><td>E</td></tr>",
            "<tbody><tr><td rowspan=0>A</td><td>B</td></tr><tr><td>C</td></tr></tbody><tbody><tr><td>D</td></tr></tbody>",
            "<colgroup span=9></colgroup><tr><td colspan=3>A</td></tr><tr><td>B</td></tr>",
        ] {
            let doc = crate::tests::harness::parse_and_layout(&format!("<table id=t>{body}</table>"), 500.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let mut columns = Vec::new();
            let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut columns);
            let (grid, count) = build_cell_grid_counted(table, &rows, &columns);
            let actual = reference(false, || positions(&TableOriginRows::new(&grid, count), &grid)).0;
            let expected = reference(true, || positions(&TableOriginRows::Scan, &grid)).0;
            assert_eq!(actual, expected, "{body}");
            assert_eq!(actual.len(), count);
            let paths: std::collections::HashSet<_> = actual.iter()
                .map(|&(r, c)| grid[r][c].box_path.unwrap()).collect();
            assert_eq!(paths.len(), count);
        }
    }

    fn geometry(node: &WebCore, out: &mut Vec<(Rect, Rect, Rect, f32, f32, f32, Vec<(f32, f32, f32, f32)>)>) {
        out.push((node.layout.border_rect, node.layout.content_rect, node.layout.margin_rect,
            node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height,
            node.layout.line_cache.iter().map(|line| (line.x, line.y, line.width, line.height)).collect()));
        for child in &node.children { geometry(child, out); }
    }

    #[test]
    fn table_origin_walk_cold_spanning_geometry_reduces_slot_work() {
        let rows = "<tr><td colspan=64>spanning words</td></tr>".repeat(24);
        let source = format!("<style>body{{margin:0}}td{{padding:2px;border:1px solid}}</style><table>{rows}</table>");
        let run = |legacy| reference(legacy, || {
            let doc = crate::tests::harness::parse_and_layout(&source, 500.0);
            let mut out = Vec::new();
            geometry(&doc.root, &mut out);
            out
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert!(actual.1.slots < expected.1.slots,
            "actual work {:?}, reference work {:?}", actual.1, expected.1);
    }

    #[test]
    fn table_origin_walk_resize_mutation_geometry_matches_old_scans() {
        for collapse in ["separate", "collapse"] {
            for layout in ["auto", "fixed"] {
                for direction in ["ltr", "rtl"] {
                    let source = format!("<style>body{{margin:0}}table{{width:85%;table-layout:{layout};border-collapse:{collapse};direction:{direction};border-spacing:3px}}td{{padding:2%;border:3px solid}}caption{{caption-side:bottom}}</style><table><caption>caption words</caption><tr><td id=cell rowspan=2>wrapping words</td><td style='width:25%'>B</td></tr><tr><td colspan=3>C</td><td>D</td></tr><tr><td colspan=4>E</td></tr></table>");
                    let run = |legacy| reference(legacy, || {
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                        let mut snapshots = Vec::new();
                        for (pass, width) in [500.0, 180.0, 640.0].into_iter().enumerate() {
                            if pass > 0 {
                                let id = frame.doc.get_element_by_id("cell").unwrap();
                                frame.doc.set_attribute(id, "style", "width:30%;font-size:20px;padding:4%;height:70px");
                                frame.doc.set_attribute(id, "rowspan", if pass == 1 { "0" } else { "1" });
                                frame.doc.set_attribute(id, "colspan", if pass == 1 { "2" } else { "1" });
                                frame.resize(width, 400.0);
                                frame.mark_layout_dirty();
                            }
                            frame.update_frame();
                            let mut snapshot = Vec::new();
                            geometry(&frame.doc.root, &mut snapshot);
                            snapshots.push(snapshot);
                        }
                        snapshots
                    });
                    assert_eq!(run(false).0, run(true).0, "{collapse}/{layout}/{direction}");
                }
            }
        }
    }
}

// Tables 3 table-cell-baseline: a first in-flow line or table row, even in
// clipped/scrolling content. Generic block baselines deliberately use the last
// line and suppress overflow baselines, so they cannot supply this value.
fn first_table_cell_baseline(node: &WebCore) -> Option<f32> {
    if node.skips_contents() { return None; }
    if node.used_display() == Display::TableRow {
        return Some(node.layout.baseline);
    }
    if node.used_display() == Display::Table {
        // The exported first row follows header/footer reordering, not source
        // child order, and already includes caption/grid placement.
        let has_rows = node.effective_children().iter().any(|child|
            child.used_display() == Display::TableRow
                || matches!(child.used_display(), Display::TableRowGroup
                    | Display::TableHeaderGroup | Display::TableFooterGroup)
                    && child.effective_children().iter().any(|row|
                        row.used_display() == Display::TableRow));
        return has_rows.then_some(node.layout.baseline);
    }
    let own_line = node.layout.line_cache.first()
        .map(|line| line.y + line.ascent);
    match first_table_baseline_prefix(node) {
        Some(TableBaselinePrefix::Block(baseline)) => Some(baseline),
        Some(TableBaselinePrefix::Inline) | None => own_line,
    }
}

enum TableBaselinePrefix {
    Inline,
    Block(f32),
}

// Source order determines which line participates, not painted y: relative
// positioning can move a later block above an earlier inline paragraph.
fn first_table_baseline_prefix(node: &WebCore) -> Option<TableBaselinePrefix> {
    for child in node.effective_children() {
        if child.used_display() == Display::None
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || child.style.float != Float::None
            || child.used_display() == Display::TableCaption
        { continue; }
        if child.is_text_node() {
            let significant = match child.style.white_space {
                WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => !child.text.is_empty(),
                WhiteSpace::PreLine => child.text.chars().any(|ch| !matches!(ch, ' ' | '\t' | '\x0c')),
                WhiteSpace::Normal | WhiteSpace::Nowrap => child.text.chars()
                    .any(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')),
            };
            if significant { return Some(TableBaselinePrefix::Inline); }
            continue;
        }
        if child.tag == "br" || matches!(child.used_display(), Display::InlineBlock
            | Display::InlineFlex | Display::InlineGrid) || child.is_atomic_inline_replaced()
        {
            return Some(TableBaselinePrefix::Inline);
        }
        if matches!(child.used_display(), Display::Inline | Display::Contents) {
            if let Some(prefix) = first_table_baseline_prefix(child) { return Some(prefix); }
            // Empty decorated inlines can still generate the first line box.
            if child.used_display() == Display::Inline &&
                (child.layout.resolved_pad_top != 0.0 || child.layout.resolved_pad_right != 0.0
                    || child.layout.resolved_pad_bottom != 0.0 || child.layout.resolved_pad_left != 0.0
                    || child.layout.resolved_border_top != 0.0 || child.layout.resolved_border_right != 0.0
                    || child.layout.resolved_border_bottom != 0.0 || child.layout.resolved_border_left != 0.0)
            { return Some(TableBaselinePrefix::Inline); }
        } else if let Some(baseline) = first_table_cell_baseline(child) {
            return Some(TableBaselinePrefix::Block(baseline));
        }
    }
    None
}

fn table_cell_aligns_baseline(align: &VerticalAlign) -> bool {
    !matches!(align, VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom)
}

#[derive(Clone, Copy, Default)]
struct TableRowBaseline {
    ascent: Option<f32>,
    descent: Option<f32>,
}

// CSS Tables 3 base/reference interpolation, followed by extra-height allocation.
fn distribute_table_row_height(
    engine: &LayoutEngine,
    table: &WebCore,
    rows: &[RowRef],
    grid: &[Vec<TableCellSlot>],
    heights: &mut [f32],
    content_height: f32,
    spacing: f32,
    font_px: f32,
    root_font_px: f32,
) {
    if heights.is_empty() { return; }
    let base_sum: f32 = heights.iter().sum();
    let target = (content_height - spacing * (heights.len() + 1) as f32).max(base_sum);
    if target <= base_sum { return; }
    let mut references: Vec<(f32, bool)> = heights.iter().map(|height| (*height, true)).collect();
    for (r, rr) in rows.iter().enumerate() {
        let row = row_ref(table, rr);
        if !row.style.height.is_auto() {
            let row_font = row.style.font_size_px(font_px, root_font_px);
            references[r].0 = references[r].0.max(engine.res_len(
                &row.style.height, row_font, content_height, root_font_px));
            references[r].1 = false;
        }
    }
    for (r, row) in grid.iter().enumerate() {
        for (c, slot) in row.iter().enumerate() {
            if !slot.is_origin(r, c) { continue; }
            let Some((owner, ci)) = slot.box_path else { continue; };
            let cell = &row_ref(table, &rows[owner]).children[ci];
            if cell.style.height.is_auto() { continue; }
            let cell_font = cell.style.font_size_px(font_px, root_font_px);
            let edges = cell.layout.resolved_pad_top + cell.layout.resolved_pad_bottom
                + cell.layout.resolved_border_top + cell.layout.resolved_border_bottom;
            let specified = engine.res_len(&cell.style.height, cell_font, content_height, root_font_px);
            let outer = if cell.style.box_sizing == BoxSizing::BorderBox {
                specified.max(edges)
            } else { specified + edges };
            let span = &mut references[r..r + slot.rowspan];
            let current = span.iter().map(|item| item.0).sum::<f32>()
                + spacing * (slot.rowspan - 1) as f32;
            let increment = (outer - current).max(0.0) / slot.rowspan as f32;
            for item in span {
                item.0 += increment;
                item.1 = false;
            }
        }
    }
    let reference_sum: f32 = references.iter().map(|item| item.0).sum();
    if target <= reference_sum {
        let weight = (target - base_sum) / (reference_sum - base_sum);
        for (base, reference) in heights.iter_mut().zip(&references) {
            *base += (reference.0 - *base) * weight;
        }
    } else {
        let auto_count = references.iter().filter(|item| item.1).count();
        let recipients = if auto_count == 0 { heights.len() } else { auto_count };
        let increment = (target - reference_sum) / recipients as f32;
        for (height, reference) in heights.iter_mut().zip(references) {
            *height = reference.0 + if reference.1 || auto_count == 0 { increment } else { 0.0 };
        }
    }
}

#[cfg(test)]
mod table_height_tests {
    use super::*;

    fn by_id<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        crate::dom::query_selector(node, &format!("#{id}")).unwrap()
    }

    #[test]
    fn definite_table_grid_height_excludes_top_and_bottom_captions() {
        for side in ["top", "bottom"] {
            for sizing in ["border-box", "content-box"] {
                for cells in ["", "<tr><td id=cell></td></tr>"] {
                    let html = format!("<style>body{{margin:0}}table{{width:200px;height:100px;box-sizing:{sizing};border:2px solid black;padding:3px;border-spacing:2px}}caption{{height:24px;margin:6px 0 10px;caption-side:{side}}}td{{padding:0;height:20px}}</style><table id=t><caption id=caption>Caption</caption>{cells}</table><div id=after></div>");
                    let mut renderer = crate::Renderer::new();
                    let doc = renderer.load_html(&html, 500.0);
                    let table = by_id(&doc.root, "t");
                    let grid = table.layout.box_fragments[0];
                    let grid_height = if sizing == "border-box" { 100.0 } else { 110.0 };
                    assert_eq!(grid.h, grid_height, "{side}/{sizing}/{cells}");
                    assert_eq!(table.layout.border_rect.h, grid_height + 40.0);
                    assert_eq!(by_id(&doc.root, "after").layout.border_rect.y, grid_height + 40.0);
                    let caption = by_id(&doc.root, "caption");
                    if side == "top" {
                        assert_eq!(grid.y, caption.layout.border_rect.bottom() + 10.0);
                    } else {
                        assert_eq!(caption.layout.border_rect.y, grid.bottom() + 6.0);
                    }
                    if !cells.is_empty() {
                        assert_eq!(by_id(&doc.root, "cell").layout.border_rect.h, grid_height - 14.0);
                    }
                }
            }
        }
    }

    #[test]
    fn table_height_is_a_grid_minimum_not_a_clip_to_content_or_caption() {
        for (table_height, cell_height, expected) in [("height:20px", 80, 80.0),
            ("min-height:100px", 20, 100.0)] {
            let html = format!("<style>body{{margin:0}}table{{{table_height};border-spacing:0}}caption{{height:24px}}td{{height:{cell_height}px;padding:0}}</style><table id=t><caption>Caption</caption><tr><td></td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&html, 500.0);
            assert_eq!(by_id(&doc.root, "t").layout.box_fragments[0].h, expected);
            assert_eq!(by_id(&doc.root, "t").layout.border_rect.h, expected + 24.0);
        }
    }

    #[test]
    fn table_height_distribution_uses_base_reference_and_auto_rows() {
        for (first, second, expected) in [
            ("height:20px", "", [20.0,80.0]),
            ("height:20px", "height:30px", [45.0,55.0]),
            ("height:25%", "", [25.0,75.0]),
            ("height:75%", "height:75%", [50.0,50.0]),
            ("height:calc(25% + 5px)", "", [30.0,70.0]),
            ("font-size:20px;height:2em", "", [40.0,60.0]),
        ] {
            let html = format!("<style>body{{margin:0}}table{{height:100px;border-spacing:0}}td{{padding:0}}#a{{{first}}}#b{{{second}}}</style><table id=t><tr id=a><td></td></tr><tr id=b><td></td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&html, 500.0);
            assert_eq!([by_id(&doc.root,"a").layout.border_rect.h,
                by_id(&doc.root,"b").layout.border_rect.h], expected);
            assert_eq!(by_id(&doc.root,"t").layout.border_rect.h, 100.0);
        }
    }

    #[test]
    fn percentage_table_cells_contribute_to_row_reference_sizes() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html("<style>body{margin:0}table{height:100px;border-spacing:0}td{padding:0}#cell{height:25%}</style><table><tr id=a><td id=cell></td></tr><tr id=b><td></td></tr></table>", 500.0);
        assert_eq!(by_id(&doc.root,"a").layout.border_rect.h, 25.0);
        assert_eq!(by_id(&doc.root,"b").layout.border_rect.h, 75.0);
    }

    #[test]
    fn allocated_table_cell_height_resolves_percentage_children_without_drifting() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html("<style>body{margin:0}table{height:100px;border-spacing:0}caption{height:24px}td{padding:0;vertical-align:top}#child{height:50%;width:20px}</style><table id=t><caption>Caption</caption><tr><td><div id=child></div></td></tr></table>", 500.0);
        assert_eq!(by_id(&doc.root,"child").layout.border_rect.h, 50.0);
        let before = by_id(&doc.root,"child").layout.border_rect;
        let table_id = doc.get_element_by_id("t").unwrap();
        doc.get_box_by_id_mut(table_id).unwrap().layout.layout_dirty = true;
        doc.root.layout.layout_dirty = true;
        renderer.layout_engine().layout(&mut doc, 500.0);
        assert_eq!(by_id(&doc.root,"child").layout.border_rect, before);
    }

    #[test]
    fn percentage_cell_content_promoted_through_contents_uses_allocated_height() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(
            "<style>body{margin:0}table{height:100px;border-spacing:0}td{padding:0;vertical-align:top}.transparent{display:contents}#child{height:50%;width:20px}</style><table><tr><td><div id=wrapper class=transparent><div class=transparent><div id=child></div></div></div></td></tr></table>"), 500.0, 400.0);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"child").layout.border_rect.h, 50.0);
        let wrapper = frame.doc.get_element_by_id("wrapper").unwrap();
        frame.doc.set_attribute(wrapper, "style", "display:block");
        frame.mark_layout_dirty();
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"child").layout.border_rect.h, 0.0);
        frame.doc.set_attribute(wrapper, "style", "display:contents");
        frame.mark_layout_dirty();
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"child").layout.border_rect.h, 50.0);
    }

    #[test]
    fn percentage_cell_content_inside_inline_flow_uses_cell_height() {
        for (content, expected) in [
            ("<span><i id=child></i></span>", 50.0),
            ("<span><i id=child></i></span><div style='height:10px'></div>", 50.0),
            ("<div style='display:contents'><span><i id=child></i></span></div>", 50.0),
            ("<div><span><i id=child></i></span></div>", 0.0),
        ] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&format!(
                "<!doctype html><style>body{{margin:0}}table{{height:100px;border-spacing:0}}td{{padding:0;vertical-align:top}}#child{{display:inline-block;height:50%;width:20px}}</style><table><tr><td>{content}</td></tr></table>"), 500.0);
            for pass in 0..2 {
                if pass != 0 {
                    doc.root.layout.layout_dirty = true;
                    renderer.layout_engine().layout(&mut doc, 500.0);
                }
                assert_eq!(by_id(&doc.root,"child").layout.border_rect.h, expected,
                    "{content}, pass {pass}");
            }
        }
    }

    #[test]
    fn positioned_cell_children_use_final_allocated_padding_box() {
        for (position, expected) in [("relative", 50.0), ("static", 200.0)] {
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
                "<!doctype html><style>body{{margin:0}}table{{border-spacing:0}}td{{padding:0;vertical-align:top}}#cell{{position:{position}}}#absolute{{position:absolute;top:0;left:0;height:50%;width:20px}}#flow{{height:50%}}#tall{{height:100px}}</style><table><tr><td id=cell><div id=absolute></div><div id=flow></div></td><td id=tall></td></tr></table>")), 500.0, 400.0);
            for pass in 0..2 {
                if pass != 0 { frame.mark_layout_dirty(); }
                frame.update_frame();
                assert_eq!(by_id(&frame.doc.root,"absolute").layout.border_rect.h, expected,
                    "{position}, pass {pass}");
                assert_eq!(by_id(&frame.doc.root,"flow").layout.border_rect.h, 0.0);
                assert_eq!(by_id(&frame.doc.root,"cell").layout.border_rect.h, 100.0);
            }
        }
    }

    #[test]
    fn streamed_cell_growth_updates_positioned_content_without_resizing_flow_content() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>body{margin:0}table{border-spacing:0}td{padding:0;vertical-align:top}#cell{position:relative}#absolute{position:absolute;top:0;left:0;height:50%;width:20px}#flow{height:50%}</style><table><tr><td id=cell><div id=absolute></div><div id=flow></div></td>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"absolute").layout.border_rect.h, 0.0);
        frame.feed_html_chunk(br#"<td id=tall style="height:100px"></td></tr></table>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"absolute").layout.border_rect.h, 50.0);
        assert_eq!(by_id(&frame.doc.root,"flow").layout.border_rect.h, 0.0);
        let tall = frame.doc.get_element_by_id("tall").unwrap();
        frame.doc.set_attribute(tall, "style", "height:200px");
        frame.mark_layout_dirty();
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"absolute").layout.border_rect.h, 100.0);
        assert_eq!(by_id(&frame.doc.root,"flow").layout.border_rect.h, 0.0);
        let before = by_id(&frame.doc.root,"absolute").layout.border_rect;
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"absolute").layout.border_rect, before);
    }

    #[test]
    fn streaming_promoted_percentage_cell_child_is_sized_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>body{margin:0}table{height:100px;border-spacing:0}td{padding:0;vertical-align:top}.transparent{display:contents}</style><body><table id=t><tr><td><div id=wrapper class=transparent>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"t").layout.border_rect.h, 100.0);
        assert!(frame.doc.get_element_by_id("child").is_none());
        frame.feed_html_chunk(br#"<div id=child style="height:50%;width:20px"></div>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"child").layout.border_rect.h, 50.0);
        assert_eq!(by_id(&frame.doc.root,"wrapper").layout.border_rect.h, 0.0);
        frame.feed_html_chunk(b"</div></td></tr></table></body>");
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"child").layout.border_rect.h, 50.0);
    }

    #[test]
    fn streamed_definite_table_grid_grows_only_when_rows_exceed_its_minimum() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>body{margin:0}table{height:100px;border-spacing:0}caption{height:24px;margin:6px 0 10px}td{height:160px;padding:0}</style><body><table id=t><caption>Caption</caption>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"t").layout.box_fragments[0].h, 100.0);
        assert_eq!(by_id(&frame.doc.root,"t").layout.border_rect.h, 140.0);
        frame.feed_html_chunk(b"<tr><td id=cell></td></tr></table></body>");
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"t").layout.box_fragments[0].h, 160.0);
        assert_eq!(by_id(&frame.doc.root,"t").layout.border_rect.h, 200.0);
        let before = by_id(&frame.doc.root,"t").layout.border_rect;
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root,"t").layout.border_rect, before);
    }
}

#[cfg(test)]
#[path = "table_natural_height_demand_tests.rs"]
mod natural_height_demand_tests;

fn cell_content_has_percentage_height(cell: &WebCore) -> bool {
    super::any_generated_box_child(cell, &mut |child| {
        #[cfg(test)]
        TABLE_PERCENTAGE_HEIGHT_VISITS.with(|visits| visits.set(visits.get() + 1));
        child.style.height.has_percentage()
            || child.style.min_height.has_percentage()
            || child.style.max_height.has_percentage()
            // Inline flow and anonymous blocks retain the cell's height base.
            || ((child.used_display() == Display::Inline || child.tag == "anonymous-block")
                && cell_content_has_percentage_height(child))
    })
}

fn cell_needs_allocated_height(table: &WebCore, cell: &WebCore) -> bool {
    let explicit_cell_height = !table.style.height.is_auto()
        || !cell.style.height.is_auto() && !cell.style.height.has_percentage();
    #[cfg(test)]
    if TABLE_SCAN_INELIGIBLE_HEIGHTS.with(|flag| flag.get()) {
        let percentage_children = cell_content_has_percentage_height(cell);
        return percentage_children && explicit_cell_height;
    }
    explicit_cell_height && cell_content_has_percentage_height(cell)
}

// ─── Helper: read colspan/rowspan from HTML attributes ────────────────────────

const MAX_COLUMN_SPAN: usize = 1000;
const MAX_ROW_SPAN: usize = 65534;

fn get_colspan(cell: &WebCore) -> usize {
    column_span_attribute(cell, "colspan")
}

fn column_span_attribute(node: &WebCore, name: &str) -> usize {
    node.attributes
        .get(name)
        .and_then(|s| crate::html::forms::parse_bounded_non_negative_integer(s, MAX_COLUMN_SPAN as u32))
        .unwrap_or(1)
        .clamp(1, MAX_COLUMN_SPAN as u32) as usize
}

fn get_rowspan(cell: &WebCore) -> usize {
    cell.attributes
        .get("rowspan")
        .and_then(|s| crate::html::forms::parse_bounded_non_negative_integer(s, MAX_ROW_SPAN as u32))
        .unwrap_or(1)
        .min(MAX_ROW_SPAN as u32) as usize
}

// ─── Collect rows: thead first, then tbody/bare, then tfoot ─────────────────
// Returns (row_box_path, is_group_child) where row_box_path is (child_idx, grandchild_idx_or_none)

#[derive(Clone)]
struct RowRef {
    child_idx: usize,              // index into table.children
    grandchild_idx: Option<usize>, // None = direct row, Some(j) = row inside row group
}

fn is_table_cell_display(display: Display) -> bool {
    matches!(display, Display::TableCell | Display::TableHeaderCell)
}

fn is_table_row_group_display(display: Display) -> bool {
    matches!(
        display,
        Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
    )
}

fn is_valid_table_child(display: Display) -> bool {
    matches!(
        display,
        Display::TableRow
            | Display::TableCaption
            | Display::TableColumn
            | Display::TableColumnGroup
            | Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
    )
}

fn is_orphan_table_internal_display(display: Display) -> bool {
    matches!(
        display,
        Display::TableRow
            | Display::TableCell
            | Display::TableHeaderCell
            | Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableColumnGroup
            | Display::TableColumn
            | Display::TableCaption
    )
}

fn is_ignorable_table_whitespace(node: &WebCore) -> bool {
    node.is_text_node() && node.text.chars().all(|ch| ch.is_ascii_whitespace())
}

fn retain_ignored_table_whitespace(mut child: WebCore) -> Option<WebCore> {
    #[cfg(test)]
    if TABLE_DROP_IGNORED_WHITESPACE_REFERENCE.with(|flag| flag.get()) { return None; }
    // Table repair suppresses this box, not its authored identity. Discard any
    // former text/caret geometry while retaining authored inline input.
    let authored_runs = child.layout.authored_inline_runs.take();
    child.layout = LayoutBox::default();
    child.layout.authored_inline_runs = authored_runs;
    child.layout.layout_dirty = false;
    child.layout.intrinsic_dirty = false;
    child.layout.paint_dirty = false;
    child.has_dirty_layout_descendant = false;
    Some(child)
}

#[cfg(test)]
mod table_whitespace_retention_tests {
    use super::*;
    use crate::layout::preparation::{GeometryPreparation, PreparationPoll};

    fn reference<R>(drop_whitespace: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                TABLE_DROP_IGNORED_WHITESPACE_REFERENCE.with(|flag| flag.set(self.0));
            }
        }
        let _restore = Restore(TABLE_DROP_IGNORED_WHITESPACE_REFERENCE.with(|flag| flag.replace(drop_whitespace)));
        run()
    }

    fn authored(node: &WebCore, out: &mut Vec<(u32, String, String, u32, usize)>) {
        fn visit(node: &WebCore, parent: u32, depth: usize,
            out: &mut Vec<(u32, String, String, u32, usize)>) {
            let anonymous = crate::layout::preparation::anonymous(node);
            if !anonymous {
                out.push((node.node_id, node.tag.clone(), node.text.to_string(), parent, depth));
            }
            for child in &node.children {
                visit(child, if anonymous { parent } else { node.node_id },
                    depth + usize::from(!anonymous), out);
            }
        }
        visit(node, 0, 0, out);
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        if !is_ignorable_table_whitespace(node) {
            let l = &node.layout;
            out.push(format!("{:?}", (&node.tag, &node.text, &node.style,
                node.children.iter().filter(|child| !is_ignorable_table_whitespace(child)).count(),
                (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
                (l.baseline.to_bits(), l.scroll_width.to_bits(), l.scroll_height.to_bits()),
                &l.box_fragments, &l.collapsed_border_segments)));
            for line in &l.line_cache {
                out.push(format!("{:?}", (line.text_start, line.text_length,
                    [line.x, line.y, line.width, line.height, line.ascent, line.descent].map(f32::to_bits),
                    &line.char_x, &line.visual_segments)));
            }
        }
        for child in &node.children { geometry(child, out); }
    }

    fn source(case: usize) -> String {
        let body = match case {
            0 => "<form id=target style='display:table'> \n<div id=first>First words</div> \t<div>Second words</div> \n</form>",
            1 => "<div style='display:table'><section id=target style='display:table-row-group'> \n<div>First words</div> \t<div style='display:table-cell'>Second words</div> \n</section></div>",
            _ => "<section id=target><div style='display:table-cell'>First words</div> \n<div style='display:table-cell'>Second words</div> \t<div style='display:table-row'><div style='display:table-cell'>Third words</div></div> \n<p>After table</p></section>",
        };
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}form,section{{color:#26394c}}p{{margin:0}}</style>{body}")
    }

    #[test]
    fn table_whitespace_retention_preserves_authored_order_and_idempotent_box_counts() {
        for case in 0..3 {
            let seed = crate::parse_html(&source(case));
            let mut original = Vec::new();
            authored(&seed.root, &mut original);
            let mut current = seed.clone();
            let mut legacy = seed.clone();
            let mut engine = LayoutEngine::new();
            let mut old_engine = LayoutEngine::new();
            reference(true, || old_engine.layout(&mut legacy, 320.0));
            let mut old_ids = Vec::new();
            authored(&legacy.root, &mut old_ids);
            assert_ne!(old_ids, original, "old repair must actually lose authored whitespace case={case}");
            for width in [320.0, 180.0, 320.0] {
                crate::css::cascade::mark_layout_subtree_dirty(&mut current.root);
                engine.layout(&mut current, width);
                let mut ids = Vec::new();
                authored(&current.root, &mut ids);
                assert_eq!(ids, original, "case={case} width={width}");
                let mut roundtrip = current.root.clone();
                crate::layout::block::unwrap_all_anonymous_blocks(&mut roundtrip);
                let mut unwrapped = Vec::new();
                authored(&roundtrip, &mut unwrapped);
                assert_eq!(unwrapped, original, "transparent wrapper depth/order case={case}");
                let counts = |root: &WebCore| {
                    let mut counts = [0usize; 3];
                    Document::walk_all(root, &mut |node| match node.used_display() {
                        Display::Table => counts[0] += 1,
                        Display::TableRow => counts[1] += 1,
                        Display::TableCell => counts[2] += 1,
                        _ => {}
                    });
                    counts
                };
                assert_eq!(counts(&current.root), counts(&legacy.root), "no dummy boxes case={case}");
            }
        }
    }

    #[test]
    fn table_whitespace_retention_matches_old_pixels_geometry_callbacks_and_mutation() {
        for case in 0..3 {
            for scale in [1.0, 2.0] {
                let run = |old| reference(old, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.scale = scale;
                    engine.viewport_h = 180.0;
                    engine.font_system = Some(&mut renderer.font_system);
                    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                    let captured = calls.clone();
                    engine.component_registry.register("neutral-widget", std::sync::Arc::new(move |_, width| {
                        captured.lock().unwrap().push(width.to_bits()); (19.0, 11.0)
                    }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                    let html = source(case).replace("First words",
                        "First words<neutral-widget style='display:block'></neutral-widget>");
                    let mut doc = crate::parse_html(&html);
                    let mut results = Vec::new();
                    for (pass, width) in [320.0, 180.0, 410.0].into_iter().enumerate() {
                        if pass == 2 {
                            let target = doc.get_element_by_id("target").unwrap();
                            let display = match case { 0 => "table", 1 => "table-row-group", _ => "block" };
                            doc.set_attribute(target, "style", &format!("display:{display};font-size:19px;color:#b02543;white-space:pre"));
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        assert!(!doc.root.layout.layout_dirty);
                        assert!(!doc.root.has_dirty_layout_descendant);
                        let mut state = Vec::new();
                        geometry(&doc.root, &mut state);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (180.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((state, pixels.data().to_vec()));
                    }
                    let calls = calls.lock().unwrap().clone();
                    (results, calls)
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.1, expected.1, "callback case={case} DPR={scale}");
                assert!(!actual.1.is_empty());
                for (pass, ((state, pixels), (old_state, old_pixels))) in actual.0.iter().zip(&expected.0).enumerate() {
                    assert_eq!(state, old_state, "case={case} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "case={case} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn table_whitespace_retention_worker_publishes_form_whitespace_before_block_without_owner_layout() {
        let mut doc = crate::parse_html(&source(0));
        let target = doc.get_element_by_id("target").unwrap();
        let form = doc.find_webcore(target).unwrap();
        let whitespace = form.children[0].node_id;
        let next = form.children[1].node_id;
        assert!(is_ignorable_table_whitespace(&form.children[0]));
        assert_eq!(form.children[1].tag, "div");
        let mut original = Vec::new();
        authored(&doc.root, &mut original);
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        doc.viewport_w = 320.0;
        doc.viewport_h = 180.0;
        doc.stylesheet.set_media_environment(320.0, 180.0, doc.device_pixel_ratio);
        engine.viewport_w = 320.0;
        engine.viewport_h = 180.0;
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 180.0, None).expect("neutral form must be admitted");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match job.poll(&mut doc, &mut engine, 320.0, 180.0) {
                PreparationPoll::Pending if std::time::Instant::now() < deadline =>
                    std::thread::sleep(std::time::Duration::from_millis(1)),
                PreparationPoll::Applied => break,
                other => panic!("form whitespace/block mapping must publish: {other:?}"),
            }
        }
        assert_eq!(engine.layout_call_count(), 0);
        let mut published = Vec::new();
        authored(&doc.root, &mut published);
        assert_eq!(published, original);
        assert!(published.windows(2).any(|pair| pair[0].0 == whitespace && pair[1].0 == next));
        let white = doc.find_webcore(whitespace).unwrap();
        assert_eq!(white.layout.border_rect, Rect::default());
        assert!(!white.layout.layout_dirty && !white.layout.intrinsic_dirty && !white.layout.paint_dirty);
        assert!(!doc.root.has_dirty_layout_descendant);
    }

    #[test]
    fn table_whitespace_retention_row_boundaries_and_block_runs_keep_order_and_old_pixels() {
        for white_space in ["normal", "nowrap"] {
            for scale in [1.0, 2.0] {
                let html = format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}#row{{display:table-row;white-space:{white_space}}}.cell{{display:table-cell}}#a,#b{{display:block;margin:4px 0}}</style><div style='display:table'><div id=row> \n<span>Inline before cell</span> \t<div class=cell>Proper cell</div> \n<div id=a>Block A</div> \t \n<div id=b>Block B</div> \n</div></div>");
                let run = |old| reference(old, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.viewport_h = 180.0;
                    engine.scale = scale;
                    let mut doc = crate::parse_html(&html);
                    let mut original = Vec::new();
                    authored(&doc.root, &mut original);
                    let mut results = Vec::new();
                    for (pass, width) in [320.0, 180.0, 320.0].into_iter().enumerate() {
                        if pass == 2 {
                            let b = doc.get_element_by_id("b").unwrap();
                            doc.set_attribute(b, "style", "display:block;font-size:19px;color:#b02543;margin:7px 0");
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        let mut ids = Vec::new();
                        authored(&doc.root, &mut ids);
                        if !old { assert_eq!(ids, original, "authored boundary/block order pass={pass}"); }
                        else { assert_ne!(ids, original, "old oracle must actually drop whitespace"); }
                        let mut state = Vec::new();
                        geometry(&doc.root, &mut state);
                        assert!(!doc.root.has_dirty_layout_descendant);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (180.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((state, pixels.data().to_vec()));
                    }
                    results
                });
                let actual = run(false);
                let expected = run(true);
                for (pass, ((state, pixels), (old_state, old_pixels))) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(state, old_state, "white-space={white_space} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "white-space={white_space} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn table_whitespace_retention_row_ambiguous_inline_and_pre_keep_legacy_behavior() {
        for (white_space, display) in [("normal", "inline"), ("pre", "inline"),
            ("pre", "block"), ("pre-wrap", "block")] {
            for scale in [1.0, 2.0] {
                let seed = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}#row{{display:table-row;white-space:{white_space}}}.improper{{display:{display}}}.cell{{display:table-cell}}</style><div style='display:table'><div id=row><span class=improper>A</span> \n<span class=improper>B</span><div class=cell>C</div></div></div>"));
                let run = |old| reference(old, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 160.0;
                    let mut doc = seed.clone();
                    let mut results = Vec::new();
                    for width in [320.0, 180.0, 320.0] {
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        let mut ids = Vec::new();
                        authored(&doc.root, &mut ids);
                        let mut state = Vec::new();
                        geometry(&doc.root, &mut state);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (160.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((ids, state, pixels.data().to_vec()));
                    }
                    results
                });
                let actual = run(false);
                let expected = run(true);
                for (pass, ((ids, state, pixels), (old_ids, old_state, old_pixels))) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(ids, old_ids, "ambiguous authored behavior white-space={white_space} display={display} pass={pass}");
                    assert_eq!(state, old_state, "white-space={white_space} display={display} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "white-space={white_space} display={display} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    fn orphan_reference<R>(old: bool, run: impl FnOnce() -> R) -> (R, [usize; 4]) {
        struct Restore(bool, [usize; 4]);
        impl Drop for Restore {
            fn drop(&mut self) {
                TABLE_ORPHAN_CLASSIFICATION_REFERENCE.with(|flag| flag.set(self.0));
                TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(TABLE_ORPHAN_CLASSIFICATION_REFERENCE.with(|flag| flag.replace(old)),
            TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| work.replace([0; 4])));
        let result = run();
        (result, TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| work.get()))
    }

    fn normalization_state(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (node.node_id, &node.tag, &node.text, &node.attributes,
            &node.style, node.children.len(), node.layout.layout_dirty)));
        for child in &node.children { normalization_state(child, out); }
    }

    #[test]
    fn table_orphan_negative_classification_halves_plain_visits_and_keeps_table_early_exit() {
        for count in [0, 1, 128] {
            let mut parent = WebCore::new("section");
            for index in 0..count {
                let mut child = WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut child.style);
                match index % 4 {
                    0 => style.display = Display::Block,
                    1 => style.display = Display::None,
                    2 => { style.display = Display::TableCell; style.position = Position::Absolute; }
                    _ => { style.display = Display::TableRow; style.position = Position::Fixed; }
                }
                parent.children.push(child);
            }
            let run = |old, source: &WebCore| orphan_reference(old, || {
                let mut node = source.clone();
                wrap_orphan_table_boxes_in_anonymous_tables(&mut node);
                let mut state = Vec::new();
                normalization_state(&node, &mut state);
                state
            });
            let (actual, work) = run(false, &parent);
            let (expected, old_work) = run(true, &parent);
            assert_eq!(actual, expected);
            assert_eq!(work, [0, 0, count, count]);
            assert_eq!(old_work, [count, count, 0, count]);
            assert_eq!(work[0] + work[1] + work[2], count);
            assert_eq!(old_work[0] + old_work[1] + old_work[2], 2 * count);

            std::sync::Arc::make_mut(&mut parent.style).display = Display::Table;
            let (actual, work) = run(false, &parent);
            let (expected, old_work) = run(true, &parent);
            assert_eq!(actual, expected);
            assert_eq!(work, [count, 0, 0, 0], "Table must not classify orphan children");
            assert_eq!(old_work, work);
        }
    }

    #[test]
    fn table_orphan_negative_classification_keeps_nested_wrapper_unwind_and_regroup_order() {
        for depth in [1, 3] {
            for table_parent in [false, true] {
                let mut parent = WebCore::new("section");
                if table_parent { std::sync::Arc::make_mut(&mut parent.style).display = Display::Table; }
                let mut cell = WebCore::new("span");
                std::sync::Arc::make_mut(&mut cell.style).display = Display::TableCell;
                let mut inner = cell;
                for level in 0..depth {
                    let mut wrapper = if level % 2 == 0 { anonymous_table_row(&parent) }
                        else { anonymous_table(&parent) };
                    wrapper.children.push(inner);
                    inner = wrapper;
                }
                parent.children = vec![WebCore::new("p"), inner, WebCore::new("p")];
                let run = |old| orphan_reference(old, || {
                    let mut node = parent.clone();
                    let mut states = Vec::new();
                    for _ in 0..3 {
                        wrap_orphan_table_boxes_in_anonymous_tables(&mut node);
                        let mut state = Vec::new();
                        normalization_state(&node, &mut state);
                        states.push(state);
                    }
                    states
                });
                let (actual, work) = run(false);
                let (expected, _) = run(true);
                assert_eq!(actual, expected, "depth={depth} table_parent={table_parent}");
                if table_parent { assert_eq!(work[3], 0); }
            }
        }
    }

    #[test]
    fn table_orphan_negative_classification_resize_mutation_contents_callbacks_and_pixels_match_old() {
        for callbacks in [false, true] {
            for scale in [1.0, 2.0] {
                let run = |old| orphan_reference(old, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 180.0;
                    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                    if callbacks {
                        let captured = calls.clone();
                        engine.component_registry.register("neutral-widget", std::sync::Arc::new(move |_, width| {
                            captured.lock().unwrap().push(width.to_bits()); (19.0, 11.0)
                        }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                    }
                    let mut doc = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}main{{position:relative}}.cell{{display:table-cell;padding:3px}}.contents{{display:contents}}#hidden{{display:none}}#absolute{{position:absolute;left:4px;top:80px}}neutral-widget{{display:block}}</style><main><div class=cell>First words</div> \n<div id=changing class=cell>Second words</div><div class=contents><div class=cell>Contents words</div></div><div id=hidden class=cell>Hidden</div><div id=absolute class=cell>Positioned</div>{}<p>After table</p></main>",
                        if callbacks { "<neutral-widget></neutral-widget>" } else { "<div>Plain block</div>" }));
                    let mut results = Vec::new();
                    for (pass, width) in [320.0, 180.0, 410.0, 320.0].into_iter().enumerate() {
                        if pass > 0 {
                            let changing = doc.get_element_by_id("changing").unwrap();
                            doc.set_attribute(changing, "style", match pass {
                                1 => "display:block;color:#b02543", 2 => "display:table-cell;font-size:19px",
                                _ => "display:none",
                            });
                            let hidden = doc.get_element_by_id("hidden").unwrap();
                            doc.set_attribute(hidden, "style", if pass == 2 {
                                "display:table-cell" } else { "display:none" });
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        let mut state = Vec::new();
                        geometry(&doc.root, &mut state);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (180.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((state, pixels.data().to_vec()));
                    }
                    let calls = calls.lock().unwrap().clone();
                    (results, calls)
                }).0;
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.1, expected.1, "callbacks={callbacks} DPR={scale}");
                if callbacks { assert!(!actual.1.is_empty()); }
                for (pass, ((state, pixels), (old_state, old_pixels))) in actual.0.iter().zip(&expected.0).enumerate() {
                    assert_eq!(state, old_state, "callbacks={callbacks} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "callbacks={callbacks} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn table_whitespace_retention_clears_stale_text_geometry_and_keeps_later_text_mutation() {
        let mut doc = crate::parse_html(&source(0));
        let target = doc.get_element_by_id("target").unwrap();
        let white = doc.find_webcore(target).unwrap().children[0].node_id;
        let style = doc.find_webcore(white).unwrap().style.clone();
        {
            let node = doc.find_webcore_mut(white).unwrap();
            let stale = Rect::new(31.0, 27.0, 100.0, 25.0);
            node.layout.content_rect = stale;
            node.layout.padding_rect = stale;
            node.layout.border_rect = stale;
            node.layout.margin_rect = stale;
            node.layout.box_fragments.push(stale);
            node.layout.baseline = 48.0;
            node.layout.inline_input_key = 17;
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            node.layout.paint_dirty = true;
        }
        wrap_table_children_in_anonymous_rows(doc.find_webcore_mut(target).unwrap());
        doc.rebuild_node_index();
        let node = doc.find_webcore(white).unwrap();
        assert_eq!(node.style, style);
        assert_eq!(node.layout.border_rect, Rect::default());
        assert_eq!(node.layout.baseline, 0.0);
        assert!(node.layout.box_fragments.is_empty() && node.layout.line_cache.is_empty()
            && node.layout.inline_runs.is_empty());
        assert_eq!(node.layout.inline_input_key, 0);
        assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty && !node.layout.paint_dirty);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 320.0);
        assert_ne!(crate::layout::hit_test::hit_test_box_at_scrolled(&doc.root,
            (35.0, 30.0), (0.0, 0.0), 0), white);
        doc.set_text_data(white, "Now visible");
        engine.layout(&mut doc, 320.0);
        let node = doc.find_webcore(white).unwrap();
        assert_eq!(node.text.to_string(), "Now visible");
        assert!(node.layout.border_rect.h > 0.0 || !node.layout.box_fragments.is_empty(),
            "authored text mutation must cease being ignored");
        assert!(!doc.root.has_dirty_layout_descendant);
    }
}

fn display_contents_has_only_table_rows(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::Contents)
        && node.children.iter().all(|child| {
            is_ignorable_table_whitespace(child)
                || matches!(child.used_display(), Display::None)
                || matches!(child.style.position, Position::Absolute | Position::Fixed)
                || matches!(child.used_display(), Display::TableRow)
                || (is_table_row_group_display(child.used_display())
                    && child.children.iter().all(|row| {
                        is_ignorable_table_whitespace(row)
                            || matches!(row.used_display(), Display::None)
                            || matches!(row.style.position, Position::Absolute | Position::Fixed)
                            || matches!(row.used_display(), Display::TableRow)
                    }))
        })
}

fn display_contents_has_only_table_cells(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::Contents)
        && node.children.iter().all(|child| {
            is_ignorable_table_whitespace(child)
                || matches!(child.used_display(), Display::None)
                || matches!(child.style.position, Position::Absolute | Position::Fixed)
                || is_table_cell_display(child.used_display())
        })
}

fn anonymous_table_box(parent: &WebCore, tag: &str, display: Display) -> WebCore {
    let mut anon = WebCore::new(tag);
    let mut style = (*parent.style).clone();
    style.local_inherited_properties = 0;
    style.display = display;
    style.margin_top = CssLength::Px(0.0);
    style.margin_right = CssLength::Px(0.0);
    style.margin_bottom = CssLength::Px(0.0);
    style.margin_left = CssLength::Px(0.0);
    style.padding_top = CssLength::Px(0.0);
    style.padding_right = CssLength::Px(0.0);
    style.padding_bottom = CssLength::Px(0.0);
    style.padding_left = CssLength::Px(0.0);
    style.border_top_width = CssLength::Px(0.0);
    style.border_right_width = CssLength::Px(0.0);
    style.border_bottom_width = CssLength::Px(0.0);
    style.border_left_width = CssLength::Px(0.0);
    style.background_color = Color::TRANSPARENT;
    style.box_shadow = Vec::new();
    style.position = Position::Static;
    style.float = Float::None;
    style.clear = Clear::None;
    style.width = CssLength::Auto;
    style.height = CssLength::Auto;
    style.min_width = CssLength::Auto;
    style.min_height = CssLength::Auto;
    style.max_width = CssLength::None;
    style.max_height = CssLength::None;
    anon.style = std::sync::Arc::new(style);
    anon.node_id = 0;
    anon.layout.layout_dirty = true;
    anon
}

fn anonymous_table(parent: &WebCore) -> WebCore {
    anonymous_table_box(parent, "anonymous-table", Display::Table)
}

fn anonymous_table_row(parent: &WebCore) -> WebCore {
    anonymous_table_box(parent, "anonymous-table-row", Display::TableRow)
}

fn anonymous_table_cell(parent: &WebCore) -> WebCore {
    anonymous_table_box(parent, "anonymous-table-cell", Display::TableCell)
}

fn unwrap_anonymous_outer_tables(node: &mut WebCore, classify_orphans: bool) -> bool {
    // Only this parent's wrappers are being rebuilt. Descendant wrappers
    // must remain available to their ancestors' intrinsic measurement.
    loop {
        let mut has_orphans = false;
        let has_wrappers = node.children.iter().any(|child| {
            #[cfg(test)]
            TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| {
                let mut counts = work.get();
                counts[if classify_orphans { 2 } else { 0 }] += 1;
                work.set(counts);
            });
            if matches!(child.tag.as_str(), "anonymous-table" | "anonymous-table-row") {
                return true;
            }
            if classify_orphans && !has_orphans {
                #[cfg(test)]
                TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| {
                    let mut counts = work.get(); counts[3] += 1; work.set(counts);
                });
                has_orphans = !matches!(child.used_display(), Display::None)
                    && !matches!(child.style.position, Position::Absolute | Position::Fixed)
                    && is_orphan_table_internal_display(child.used_display());
            }
            false
        });
        if !has_wrappers { return has_orphans; }
        unwrap_anonymous_outer_table_children(node);
    }
}

// Keep owned WebCore temporaries out of the ordinary-node classifier's frame.
#[inline(never)]
fn unwrap_anonymous_outer_table_children(node: &mut WebCore) {
    let old_children = std::mem::take(&mut node.children);
    for child in old_children {
        if matches!(child.tag.as_str(), "anonymous-table" | "anonymous-table-row") {
            node.children.extend(child.children);
        } else {
            node.children.push(child);
        }
    }
}

fn unwrap_anonymous_table_row_cells(row: &mut WebCore) {
    let mut work = vec![row];
    while let Some(node) = work.pop() {
        while node
            .children
            .iter()
            .any(|child| child.tag == "anonymous-table-cell")
        {
            let old_children = std::mem::take(&mut node.children);
            for child in old_children {
                if child.tag == "anonymous-table-cell" {
                    node.children.extend(child.children);
                } else {
                    node.children.push(child);
                }
            }
        }
        work.extend(node.children.iter_mut());
    }
}

fn row_repair_boundary(child: &WebCore) -> bool {
    matches!(child.used_display(), Display::None)
        || matches!(child.style.position, Position::Absolute | Position::Fixed)
        || is_table_cell_display(child.used_display())
        || display_contents_has_only_table_cells(child)
}

fn row_repair_in_flow_block(child: &WebCore) -> bool {
    child.style.is_block_level()
        && child.style.position == Position::Static
        && child.style.float == Float::None
}

fn wrap_row_children_in_anonymous_cells(row: &mut WebCore) {
    unwrap_anonymous_table_row_cells(row);

    if row.children.iter().all(|child| {
        is_ignorable_table_whitespace(child)
            || row_repair_boundary(child)
    }) {
        return;
    }

    let old_children = std::mem::take(&mut row.children);
    let mut out = Vec::with_capacity(old_children.len());
    let mut current_cell: Option<WebCore> = None;
    let mut children = old_children.into_iter();
    // A whitespace run uses one lookahead, without allocating a pending buffer.
    #[derive(Clone, Copy)]
    enum WhitespacePlacement { Boundary, BetweenBlocks, Drop }
    let mut whitespace_placement = None;
    while let Some(child) = children.next() {
        if is_ignorable_table_whitespace(&child) {
            if !matches!(row.style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap)
                || !matches!(child.style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap)
                || child.used_display() != Display::Inline
                || child.style.position != Position::Static || child.style.float != Float::None
            { continue; }
            let placement = *whitespace_placement.get_or_insert_with(|| {
                let next = children.as_slice().iter()
                    .find(|child| !is_ignorable_table_whitespace(child));
                if current_cell.is_none() || next.is_none_or(row_repair_boundary) {
                    WhitespacePlacement::Boundary
                } else if current_cell.as_ref().and_then(|cell| cell.children.iter().rev()
                    .find(|child| !is_ignorable_table_whitespace(child)))
                    .is_some_and(row_repair_in_flow_block)
                    && next.is_some_and(row_repair_in_flow_block)
                {
                    WhitespacePlacement::BetweenBlocks
                } else { WhitespacePlacement::Drop }
            });
            match placement {
                WhitespacePlacement::Boundary => {
                    if let Some(child) = retain_ignored_table_whitespace(child) {
                        if let Some(cell) = current_cell.take() { out.push(cell); }
                        out.push(child);
                    }
                }
                WhitespacePlacement::BetweenBlocks => {
                    if let Some(child) = retain_ignored_table_whitespace(child) {
                        // Collapsible inter-block text produces no inline line;
                        // keep the same cell and the original authored order.
                        current_cell.as_mut().unwrap().children.push(child);
                    }
                }
                WhitespacePlacement::Drop => {}
            }
            continue;
        }
        whitespace_placement = None;
        if row_repair_boundary(&child) {
            if let Some(cell) = current_cell.take() {
                out.push(cell);
            }
            out.push(child);
        } else {
            let cell = current_cell.get_or_insert_with(|| anonymous_table_cell(row));
            cell.children.push(child);
        }
    }
    if let Some(cell) = current_cell {
        out.push(cell);
    }
    row.children = out;
}

fn wrap_children_in_anonymous_rows(container: &mut WebCore) {
    if container.children.iter().all(|child| {
        is_ignorable_table_whitespace(child)
            || matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || matches!(child.used_display(), Display::TableRow)
            || display_contents_has_only_table_rows(child)
    }) {
        return;
    }

    let old_children = std::mem::take(&mut container.children);
    let mut out = Vec::with_capacity(old_children.len());
    let mut current_row: Option<WebCore> = None;
    for child in old_children {
        if is_ignorable_table_whitespace(&child) {
            if let Some(child) = retain_ignored_table_whitespace(child) {
                if let Some(row) = current_row.as_mut() { row.children.push(child); }
                else { out.push(child); }
            }
            continue;
        }
        if matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || matches!(child.used_display(), Display::TableRow)
            || display_contents_has_only_table_rows(&child)
        {
            if let Some(row) = current_row.take() {
                out.push(row);
            }
            out.push(child);
        } else {
            let row = current_row.get_or_insert_with(|| anonymous_table_row(container));
            if is_table_cell_display(child.used_display()) {
                row.children.push(child);
            } else {
                let mut cell = anonymous_table_cell(row);
                cell.children.push(child);
                row.children.push(cell);
            }
        }
    }
    if let Some(row) = current_row {
        out.push(row);
    }
    container.children = out;
}

fn fixup_table_subtree(table: &mut WebCore) {
    for child in &mut table.children {
        if is_table_row_group_display(child.used_display()) {
            wrap_children_in_anonymous_rows(child);
            for row in &mut child.children {
                if matches!(row.used_display(), Display::TableRow) {
                    wrap_row_children_in_anonymous_cells(row);
                }
            }
        } else if matches!(child.used_display(), Display::TableRow) {
            wrap_row_children_in_anonymous_cells(child);
        }
    }
    wrap_table_children_in_anonymous_rows(table);
    for child in &mut table.children {
        if matches!(child.used_display(), Display::TableRow) {
            wrap_row_children_in_anonymous_cells(child);
        }
    }
}

fn wrap_table_children_in_anonymous_rows(table: &mut WebCore) {
    if table.children.iter().all(|child| {
        is_ignorable_table_whitespace(child)
            || matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || is_valid_table_child(child.used_display())
            || display_contents_has_only_table_rows(child)
    }) {
        return;
    }

    let old_children = std::mem::take(&mut table.children);
    let mut out: Vec<WebCore> = Vec::with_capacity(old_children.len());
    let mut row: Option<WebCore> = None;
    for child in old_children {
        if is_ignorable_table_whitespace(&child) {
            if let Some(child) = retain_ignored_table_whitespace(child) {
                if let Some(row) = row.as_mut() { row.children.push(child); }
                else { out.push(child); }
            }
            continue;
        }
        if matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || is_valid_table_child(child.used_display())
            || display_contents_has_only_table_rows(&child)
        {
            if let Some(row) = row.take() {
                out.push(row);
            }
            out.push(child);
        } else {
            let current_row = row.get_or_insert_with(|| anonymous_table_row(table));
            if is_table_cell_display(child.used_display()) {
                current_row.children.push(child);
            } else {
                let mut cell = anonymous_table_cell(current_row);
                cell.children.push(child);
                current_row.children.push(cell);
            }
        }
    }
    if let Some(row) = row {
        out.push(row);
    }
    table.children = out;
}

pub fn wrap_orphan_table_boxes_in_anonymous_tables(node: &mut WebCore) {
    if matches!(node.used_display(), Display::Table) {
        unwrap_anonymous_outer_tables(node, false);
        return;
    }
    let fused = true;
    #[cfg(test)]
    let fused = fused && !TABLE_ORPHAN_CLASSIFICATION_REFERENCE.with(|flag| flag.get());
    let needs_repair = if fused {
        unwrap_anonymous_outer_tables(node, true)
    } else {
        unwrap_anonymous_outer_tables(node, false);
        !node.children.iter().all(|child| {
            #[cfg(test)]
            TABLE_ORPHAN_CLASSIFICATION_WORK.with(|work| {
                let mut counts = work.get(); counts[1] += 1; counts[3] += 1; work.set(counts);
            });
            matches!(child.used_display(), Display::None)
                || matches!(child.style.position, Position::Absolute | Position::Fixed)
                || !is_orphan_table_internal_display(child.used_display())
        })
    };
    if !needs_repair { return; }
    repair_orphan_table_boxes(node);
}

// The negative path must not reserve this repair body's owned-node temporaries.
#[inline(never)]
fn repair_orphan_table_boxes(node: &mut WebCore) {
    let old_children = std::mem::take(&mut node.children);
    let mut out: Vec<WebCore> = Vec::with_capacity(old_children.len());
    let mut current_table: Option<WebCore> = None;
    let mut current_row: Option<WebCore> = None;
    for child in old_children {
        if current_table.is_some() && is_ignorable_table_whitespace(&child) {
            if let Some(child) = retain_ignored_table_whitespace(child) {
                if let Some(row) = current_row.as_mut() { row.children.push(child); }
                else if let Some(table) = current_table.as_mut() { table.children.push(child); }
            }
            continue;
        }
        if matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || !is_orphan_table_internal_display(child.used_display())
        {
            if let Some(row) = current_row.take() {
                if let Some(table) = &mut current_table {
                    table.children.push(row);
                }
            }
            if let Some(table) = current_table.take() {
                out.push(table);
            }
            out.push(child);
            continue;
        }

        let table = current_table.get_or_insert_with(|| anonymous_table(node));
        if is_table_cell_display(child.used_display()) {
            let row = current_row.get_or_insert_with(|| anonymous_table_row(table));
            row.children.push(child);
        } else {
            if let Some(row) = current_row.take() {
                table.children.push(row);
            }
            table.children.push(child);
        }
    }
    if let Some(row) = current_row {
        if let Some(table) = &mut current_table {
            table.children.push(row);
        }
    }
    if let Some(table) = current_table {
        out.push(table);
    }
    node.children = out;
}

pub(super) fn prepare_anonymous_tables(node: &mut WebCore) {
    for child in &mut node.children {
        prepare_anonymous_tables(child);
    }
    if !matches!(node.used_display(),
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::Table
            | Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup
            | Display::TableFooterGroup | Display::TableColumn | Display::TableColumnGroup
    ) {
        wrap_orphan_table_boxes_in_anonymous_tables(node);
    }
}

fn collect_rows(
    table: &WebCore,
    abs_children: &mut Vec<usize>,
    caption_indices: &mut Vec<usize>,
    col_indices: &mut Vec<(usize, Option<usize>)>,
) -> Vec<RowRef> {
    let mut thead: Vec<RowRef> = Vec::new();
    let mut tbody: Vec<RowRef> = Vec::new();
    let mut tfoot: Vec<RowRef> = Vec::new();

    for (i, child) in table.children.iter().enumerate() {
        if matches!(child.used_display(), Display::None) {
            continue;
        }
        if matches!(child.style.position, Position::Absolute | Position::Fixed) {
            abs_children.push(i);
            continue;
        }
        match child.used_display() {
            Display::TableRow => {
                tbody.push(RowRef {
                    child_idx: i,
                    grandchild_idx: None,
                });
            }
            Display::TableCaption => {
                caption_indices.push(i);
            }
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup => {
                let target = if child.tag == "thead"
                    || matches!(child.used_display(), Display::TableHeaderGroup)
                {
                    &mut thead
                } else if child.tag == "tfoot"
                    || matches!(child.used_display(), Display::TableFooterGroup)
                {
                    &mut tfoot
                } else {
                    &mut tbody
                };
                for (j, gc) in child.children.iter().enumerate() {
                    if matches!(gc.style.display, Display::TableRow) {
                        target.push(RowRef {
                            child_idx: i,
                            grandchild_idx: Some(j),
                        });
                    }
                }
            }
            Display::Contents => {
                // Transparent wrapper (e.g. <form> inside <table>): look through it
                for (j, gc) in child.children.iter().enumerate() {
                    if matches!(gc.used_display(), Display::None) {
                        continue;
                    }
                    match gc.style.display {
                        Display::TableRow => {
                            tbody.push(RowRef {
                                child_idx: i,
                                grandchild_idx: Some(j),
                            });
                        }
                        Display::TableHeaderGroup => {
                            for (_k, ggc) in gc.children.iter().enumerate() {
                                if matches!(ggc.style.display, Display::TableRow) {
                                    thead.push(RowRef {
                                        child_idx: i,
                                        grandchild_idx: Some(j),
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Display::TableColumn => {
                col_indices.push((i, None));
            }
            Display::TableColumnGroup => {
                // Collect col children, or treat group itself as implicit col
                let mut has_cols = false;
                for (j, gc) in child.children.iter().enumerate() {
                    if matches!(gc.style.display, Display::TableColumn) {
                        col_indices.push((i, Some(j)));
                        has_cols = true;
                    }
                }
                if !has_cols {
                    col_indices.push((i, None));
                }
            }
            _ => {}
        }
    }
    // Visual order: thead → tbody → tfoot
    #[cfg(test)]
    if collapsed_work_tests::legacy_enabled() {
        return collapsed_work_tests::legacy_order_rows(thead, tbody, tfoot);
    }
    if thead.is_empty() {
        if tbody.is_empty() { return tfoot; }
        #[cfg(test)]
        collapsed_work_tests::record_row_moves(tfoot.len());
        tbody.extend(tfoot);
        tbody
    } else {
        #[cfg(test)]
        collapsed_work_tests::record_row_moves(tbody.len() + tfoot.len());
        thead.reserve(tbody.len() + tfoot.len());
        thead.extend(tbody);
        thead.extend(tfoot);
        thead
    }
}

fn build_cell_grid(table: &WebCore, rows: &[RowRef], columns: &[(usize, Option<usize>)]) -> Vec<Vec<TableCellSlot>> {
    build_cell_grid_counted(table, rows, columns).0
}

fn build_cell_grid_counted(table: &WebCore, rows: &[RowRef], columns: &[(usize, Option<usize>)]) -> (Vec<Vec<TableCellSlot>>, usize) {
    let group = |rr: &RowRef| (rr.grandchild_idx.is_some()
        && is_table_row_group_display(table.children[rr.child_idx].style.display))
        .then_some(rr.child_idx);
    let mut group_ends = vec![0; rows.len()];
    let mut start = 0;
    while start < rows.len() {
        let key = group(&rows[start]);
        let mut end = start + 1;
        while end < rows.len() && group(&rows[end]) == key { end += 1; }
        group_ends[start..end].fill(end);
        start = end;
    }

    let mut grid = vec![Vec::<TableCellSlot>::new(); rows.len()];
    let mut origin_count = 0;
    for (r, rr) in rows.iter().enumerate() {
        let mut col = 0;
        for (ci, cell) in row_ref(table, rr).children.iter().enumerate() {
            if !is_table_cell_display(cell.style.display) { continue; }
            while grid[r].get(col).is_some_and(|slot| slot.box_path.is_some()) { col += 1; }
            origin_count += 1;
            let colspan = get_colspan(cell);
            let available_rows = group_ends[r] - r;
            let rowspan = match get_rowspan(cell) {
                0 => available_rows,
                span => span.min(available_rows),
            };
            let end = col + colspan;
            for row in &mut grid[r..r + rowspan] {
                if row.len() < end { row.resize(end, TableCellSlot::default()); }
                for slot in &mut row[col..end] {
                    // Keep earlier ownership when malformed spans overlap.
                    if slot.box_path.is_none() {
                        *slot = TableCellSlot { box_path: Some((r, ci)), owner_col: col, colspan, rowspan };
                    }
                }
            }
            col = end;
        }
    }
    let declared_columns: usize = columns.iter().map(|&(i, j)| {
        let group = &table.children[i];
        column_span_attribute(j.map(|j| &group.children[j]).unwrap_or(group), "span")
    }).sum();
    let num_cols = grid.iter().map(Vec::len).max().unwrap_or(0).max(declared_columns);
    for row in &mut grid { row.resize(num_cols, TableCellSlot::default()); }
    (grid, origin_count)
}

#[derive(Clone, Copy, Default)]
struct FixedColumnWidth {
    length: f32,
    percent: f32,
    specified: bool,
}

// Only affine expressions have virtual length/percentage tracks. In particular,
// sampling min()/max()/clamp() at two bases would invent an affine expression.
fn fixed_percentage_coefficient(value: &CssLength) -> Option<f32> {
    fn node(value: &CalcNode) -> Option<f32> {
        match value {
            CalcNode::Value(value) => fixed_percentage_coefficient(value),
            CalcNode::Add(a, b) => Some(node(a)? + node(b)?),
            CalcNode::Sub(a, b) => Some(node(a)? - node(b)?),
            CalcNode::Mul(a, factor) => Some(node(a)? * factor),
            CalcNode::Div(a, factor) if *factor != 0.0 => Some(node(a)? / factor),
            _ => None,
        }
    }
    match value {
        CssLength::Percent(percent) => Some(*percent),
        CssLength::Calc(terms) => Some(terms[0]),
        CssLength::CalcExpr(expression) => node(expression),
        _ if !value.has_percentage() => Some(0.0),
        _ => None,
    }
}

fn fixed_column_width(
    engine: &LayoutEngine, style: &ComputedStyle, font: f32, area: f32, root: f32,
) -> FixedColumnWidth {
    if style.width.is_auto() { return FixedColumnWidth::default(); }
    let (mut length, mut percent) = match fixed_percentage_coefficient(&style.width) {
        Some(percent) if percent >= 0.0 => (
            engine.res_len_for_style(style, &style.width, font, 0.0, root), percent),
        _ => (engine.res_len_for_style(style, &style.width, font, area, root), 0.0),
    };
    if matches!(style.width, CssLength::Percent(_)) {
        percent = percentage_contribution(style);
    } else if !style.width.has_percentage() {
        // A specified length is also the fixed track's min-content floor;
        // max-width cannot lower it. Percentage minima contribute zero.
        length = length.max(engine.res_len_for_style(
            style, &style.min_width, font, 0.0, root));
    }
    FixedColumnWidth { length: length.max(0.0), percent, specified: true }
}

fn distribute_fixed_column_widths(widths: &mut [f32], tracks: &[FixedColumnWidth], area: f32) {
    if widths.is_empty() { return; }
    let lengths: f32 = tracks.iter().map(|track| track.length).sum();
    let percentages: f32 = tracks.iter().map(|track| track.percent).sum();
    // Preserve the length virtual tracks; normalize the percentage tracks into
    // the remaining assignable width when their base assignment overflows.
    let percent_basis = if percentages > 0.0 {
        area.min((area - lengths).max(0.0) * 100.0 / percentages)
    } else { 0.0 };
    for (width, track) in widths.iter_mut().zip(tracks) {
        *width = track.length + track.percent * percent_basis / 100.0;
    }
    let excess = (area - widths.iter().sum::<f32>()).max(0.0);
    let unspecified = tracks.iter().filter(|track| !track.specified).count();
    for (width, track) in widths.iter_mut().zip(tracks) {
        let share = if unspecified > 0 {
            if track.specified { 0.0 } else { 1.0 / unspecified as f32 }
        } else if lengths > 0.0 { track.length / lengths }
        else if percentages > 0.0 { track.percent / percentages }
        else { 1.0 / tracks.len() as f32 };
        *width += excess * share;
    }
}

#[derive(Clone, Copy, Default)]
struct ColumnDistribution {
    constrained: bool,
    percent: f32,
    originating: bool,
}

fn percentage_contribution(style: &ComputedStyle) -> f32 {
    let width = match style.width {
        CssLength::Percent(percent) => percent.max(0.0),
        _ => 0.0,
    };
    let maximum = match style.max_width {
        CssLength::Percent(percent) => percent.max(0.0),
        _ => f32::INFINITY,
    };
    width.min(maximum)
}

fn column_distribution(
    table: &WebCore, rows: &[RowRef], grid: &[Vec<TableCellSlot>],
    columns: &[(usize, Option<usize>)], origins: &TableOriginRows,
) -> Vec<ColumnDistribution> {
    let mut tracks = vec![ColumnDistribution::default(); grid.first().map_or(0, Vec::len)];
    let mut c = 0;
    for &(i, j) in columns {
        let group = &table.children[i];
        let column = j.map_or(group, |j| &group.children[j]);
        for _ in 0..column_span_attribute(column, "span") {
            if c >= tracks.len() { break; }
            for source in [group, column] {
                tracks[c].constrained |= !source.style.width.is_auto()
                    && !source.style.width.has_percentage()
                    && source.style.width.intrinsic().is_none();
                tracks[c].percent = tracks[c].percent.max(percentage_contribution(&source.style));
            }
            c += 1;
        }
    }
    for r in 0..grid.len() {
        for c in origins.columns(grid, r) {
            let slot = &grid[r][c];
            tracks[c].originating = true;
            if slot.colspan != 1 { continue; }
            let (_, ci) = slot.box_path.unwrap();
            let cell = &row_ref(table, &rows[r]).children[ci];
            tracks[c].constrained |= !cell.style.width.is_auto()
                && !cell.style.width.has_percentage()
                && cell.style.width.intrinsic().is_none();
            tracks[c].percent = tracks[c].percent.max(percentage_contribution(&cell.style));
        }
    }
    tracks
}

fn seed_column_lengths(
    engine: &LayoutEngine, table: &WebCore, columns: &[(usize, Option<usize>)],
    widths: &mut [f32], font: f32, containing: f32, root_font: f32,
) {
    let mut c = 0;
    for &(i, j) in columns {
        let group = &table.children[i];
        let column = j.map_or(group, |j| &group.children[j]);
        for _ in 0..column_span_attribute(column, "span") {
            if c >= widths.len() { break; }
            for source in [group, column] {
                let source_font = source.style.font_size_px(font, root_font);
                // Minimum-size percentages resolve against zero for intrinsic
                // contributions; a calc() length term must not be discarded.
                if !source.style.min_width.is_auto() && !source.style.min_width.is_none()
                    && source.style.min_width.intrinsic().is_none() {
                    widths[c] = widths[c].max(engine.res_len_for_style(&source.style,
                        &source.style.min_width, source_font, 0.0, root_font));
                }
                if !source.style.width.is_auto() && !source.style.width.has_percentage()
                    && source.style.width.intrinsic().is_none() {
                    widths[c] = widths[c].max(engine.res_len_for_style(&source.style,
                        &source.style.width, source_font, containing, root_font));
                }
            }
            c += 1;
        }
    }
}

// CSS Tables 3 distributing-width-to-columns, shared by intrinsic spans and
// used-width excess. A colspan width does not constrain the tracks it crosses.
fn distribute_column_excess(
    widths: &mut [f32], max_content: &[f32], tracks: &[ColumnDistribution], excess: f32,
) {
    if excess <= 0.0 || widths.is_empty() { return; }
    let priority = |i: usize| {
        let t = tracks[i];
        if !t.constrained && t.originating && t.percent == 0.0 {
            if max_content[i] > 0.0 { 0 } else { 1 }
        } else if t.constrained && t.percent == 0.0 && max_content[i] > 0.0 { 2 }
        else if t.percent > 0.0 { 3 }
        else if t.originating { 4 }
        else { 5 }
    };
    let group = (0..widths.len()).map(priority).min().unwrap();
    let weight = |i: usize| if priority(i) != group { 0.0 }
        else if group == 0 || group == 2 { max_content[i] }
        else if group == 3 { tracks[i].percent }
        else { 1.0 };
    let total: f32 = (0..widths.len()).map(weight).sum();
    for (i, width) in widths.iter_mut().enumerate() {
        *width += excess * weight(i) / total;
    }
}

fn distribute_column_spans(
    widths: &mut [f32], max_content: &[f32], tracks: &[ColumnDistribution],
    spans: &mut [(usize, usize, f32)], spacing: f32,
) {
    spans.sort_by_key(|&(_, span, _)| span);
    if spans.is_empty() { return; }
    let mut baseline = vec![0.0; widths.len()];
    let mut planned = baseline.clone();
    let scratch_len = spans.last().unwrap().1.min(widths.len());
    let mut candidate = Vec::with_capacity(scratch_len);
    let mut weights = Vec::with_capacity(scratch_len);
    let mut first = 0;
    while first < spans.len() {
        let span = spans[first].1;
        let end = first + spans[first..].iter().take_while(|s| s.1 == span).count();
        baseline.copy_from_slice(widths);
        planned.copy_from_slice(widths);
        for &(c, span, required) in &spans[first..end] {
            let last = (c + span).min(widths.len());
            if c >= last { continue; }
            candidate.clear();
            candidate.extend_from_slice(&baseline[c..last]);
            let occupied = candidate.iter().sum::<f32>() + spacing * (last - c - 1) as f32;
            weights.clear();
            weights.extend(max_content[c..last].iter().zip(&baseline[c..last])
                .map(|(&maximum, &width)| maximum.max(width)));
            distribute_column_excess(&mut candidate, &weights, &tracks[c..last],
                required - occupied);
            for (target, &value) in planned[c..last].iter_mut().zip(&candidate) {
                *target = target.max(value);
            }
        }
        widths.copy_from_slice(&planned);
        first = end;
    }
}

// CSS Tables 3 width-distribution-algorithm: interpolate consecutive guesses,
// including constrained columns whose maxima grew through a colspan.
fn distribute_used_column_widths(
    widths: &mut [f32], minimum: &[f32], maximum: &[f32],
    tracks: &mut [ColumnDistribution], available: f32,
) {
    clamp_column_percentages(tracks);
    let guess = |i: usize, stage: usize| {
        if stage > 0 && tracks[i].percent > 0.0 {
            minimum[i].max(available * tracks[i].percent / 100.0)
        } else if stage == 3 || stage == 2 && tracks[i].constrained {
            maximum[i].max(minimum[i])
        } else { minimum[i] }
    };
    let mut lower_sum: f32 = minimum.iter().sum();
    widths.copy_from_slice(minimum);
    if available <= lower_sum { return; }
    for stage in 1..=3 {
        let upper_sum: f32 = (0..widths.len()).map(|i| guess(i, stage)).sum();
        if available <= upper_sum && upper_sum > lower_sum {
            let weight = (available - lower_sum) / (upper_sum - lower_sum);
            for (i, width) in widths.iter_mut().enumerate() {
                let lower = guess(i, stage - 1);
                *width = lower + weight * (guess(i, stage) - lower);
            }
            return;
        }
        lower_sum = upper_sum;
    }
    for (i, width) in widths.iter_mut().enumerate() { *width = guess(i, 3); }
    distribute_column_excess(widths, maximum, tracks, available - lower_sum);
}

fn clamp_column_percentages(tracks: &mut [ColumnDistribution]) {
    let mut assigned = 0.0_f32;
    for track in tracks.iter_mut() {
        track.percent = track.percent.min((100.0 - assigned).max(0.0));
        assigned += track.percent;
    }
}

fn distribute_spanned_percentages(
    tracks: &mut [ColumnDistribution], non_spanning_max: &[f32],
    spans: &mut [(usize, usize, f32)],
) {
    spans.sort_by_key(|&(_, span, _)| span);
    if spans.is_empty() { return; }
    let mut baseline = vec![0.0; tracks.len()];
    let mut planned = baseline.clone();
    let mut first = 0;
    while first < spans.len() {
        let span = spans[first].1;
        let end = first + spans[first..].iter().take_while(|s| s.1 == span).count();
        for (value, track) in baseline.iter_mut().zip(tracks.iter()) { *value = track.percent; }
        planned.copy_from_slice(&baseline);
        for &(c, span, percentage) in &spans[first..end] {
            let last = (c + span).min(tracks.len());
            if c >= last { continue; }
            let residual = (percentage - baseline[c..last].iter().sum::<f32>()).max(0.0);
            let eligible = (c..last).filter(|&i| baseline[i] == 0.0).count();
            if eligible == 0 || residual == 0.0 { continue; }
            let maximum: f32 = (c..last).filter(|&i| baseline[i] == 0.0)
                .map(|i| non_spanning_max[i]).sum();
            for i in c..last {
                if baseline[i] != 0.0 { continue; }
                let weight = if maximum > 0.0 { non_spanning_max[i] / maximum }
                    else { 1.0 / eligible as f32 };
                planned[i] = planned[i].max(residual * weight);
            }
        }
        for (track, &percentage) in tracks.iter_mut().zip(&planned) {
            track.percent = percentage;
        }
        first = end;
    }
}

#[cfg(test)]
mod span_width_distribution_tests {
    use super::*;

    #[test]
    fn empty_span_distributors_never_need_a_weight_snapshot() {
        for columns in [0, 1, 4, 128] {
            for fixed in [false, true] {
                let initial: Vec<f32> = (0..columns).map(|i|
                    [0.0, -0.0, 16_777_216.0, 0.125, f32::INFINITY,
                        f32::from_bits(0x7fc01234)][i % 6]).collect();
                let run = |weights: &[f32]| {
                    let mut minimum = initial.clone();
                    let mut maximum = initial.clone();
                    let mut tracks: Vec<_> = (0..columns).map(|i| ColumnDistribution {
                        constrained: i % 2 == 0,
                        percent: [0.0, 70.0, 60.0][i % 3],
                        originating: i % 3 != 0,
                    }).collect();
                    let mut percentage_spans = Vec::new();
                    let mut minimum_spans = Vec::new();
                    let mut maximum_spans = Vec::new();
                    if !fixed {
                        distribute_spanned_percentages(&mut tracks, weights, &mut percentage_spans);
                        clamp_column_percentages(&mut tracks);
                    }
                    distribute_column_spans(&mut minimum, weights, &tracks, &mut minimum_spans, 3.25);
                    distribute_column_spans(&mut maximum, weights, &tracks, &mut maximum_spans, 3.25);
                    (
                        minimum.into_iter().map(f32::to_bits).collect::<Vec<_>>(),
                        maximum.into_iter().map(f32::to_bits).collect::<Vec<_>>(),
                        tracks.into_iter().map(|track|
                            (track.constrained, track.percent.to_bits(), track.originating)).collect::<Vec<_>>(),
                    )
                };
                assert_eq!(run(&[]), run(&initial), "columns={columns}, fixed={fixed}");
            }
        }
    }

    fn assert_widths(actual: &[f32], expected: &[f32]) {
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual - expected).abs() < 0.02, "{actual} != {expected}");
        }
    }

    #[test]
    fn table_percentage_contribution_uses_width_and_maximum_not_minimum() {
        let mut style = ComputedStyle::default();
        style.min_width = CssLength::Percent(90.0);
        style.max_width = CssLength::Percent(40.0);
        assert_eq!(percentage_contribution(&style), 0.0);
        style.width = CssLength::Percent(80.0);
        assert_eq!(percentage_contribution(&style), 40.0);
        style.max_width = CssLength::Percent(0.0);
        assert_eq!(percentage_contribution(&style), 0.0);
        style.max_width = CssLength::Auto;
        assert_eq!(percentage_contribution(&style), 80.0);
    }

    #[test]
    fn table_internal_track_boxes_exclude_captions_and_outer_spacing() {
        for direction in ["ltr", "rtl"] {
            for collapse in ["separate", "collapse"] {
                for implicit in [false, true] {
                    let columns = if implicit {
                        "<colgroup id=g span=2 style='width:40px'></colgroup><colgroup id=last style='width:80px'></colgroup>"
                    } else {
                        "<colgroup id=g><col id=first span=2 style='width:40px'><col id=last style='width:80px'></colgroup>"
                    };
                    let html = format!("<!doctype html><style>body{{margin:0}}\
                        table{{border-collapse:{collapse};border-spacing:10px 7px;direction:{direction}}}\
                        td{{padding:0;height:20px}}caption{{height:24px}}#bottom{{caption-side:bottom;height:14px}}\
                        col,colgroup{{margin:100px;padding:100px;overflow:hidden}}</style>\
                        <table id=t><caption id=top></caption>{columns}<tbody id=rows>\
                        <tr id=row><td id=a></td><td id=b></td><td id=c></td></tr>\
                        <tr><td></td><td></td><td id=end></td></tr></tbody><caption id=bottom></caption></table>");
                    let mut renderer = crate::Renderer::new();
                    let mut doc = renderer.load_html(&html, 600.0);
                    for width in [600.0, 400.0, 600.0] {
                        renderer.layout_engine().layout_no_cascade(&mut doc, width);
                        let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                        let gap = if collapse == "separate" { 10.0 } else { 0.0 };
                        let vertical_gap = if collapse == "separate" { 7.0 } else { 0.0 };
                        let a = get("a").layout.border_rect;
                        let b = get("b").layout.border_rect;
                        let c = get("c").layout.border_rect;
                        let end = get("end").layout.border_rect;
                        let left = a.x.min(c.x);
                        for id in ["row", "rows"] {
                            let rect = get(id).layout.border_rect;
                            assert_widths(&[rect.x, rect.w], &[left, 160.0 + 2.0 * gap]);
                        }
                        let group = get("g").layout.border_rect;
                        let group_width = if implicit { 80.0 + gap } else { 160.0 + 2.0 * gap };
                        let group_x = if implicit { a.x.min(b.x) } else { left };
                        assert_widths(&[group.x, group.y, group.w, group.h],
                            &[group_x, a.y, group_width, 40.0 + vertical_gap]);
                        let last = get("last").layout.border_rect;
                        assert_widths(&[last.x, last.y, last.w, last.h],
                            &[c.x, a.y, 80.0, end.bottom() - a.y]);
                        if !implicit {
                            let first = get("first").layout.border_rect;
                            assert_widths(&[first.x, first.y, first.w, first.h],
                                &[a.x.min(b.x), a.y, 80.0 + gap, 40.0 + vertical_gap]);
                        }
                        let table = get("t");
                        let grid = table.layout.box_fragments[0];
                        assert_widths(&[grid.w, grid.h],
                            &[160.0 + 4.0 * gap, 40.0 + 3.0 * vertical_gap]);
                        assert!(group.y >= get("top").layout.border_rect.bottom());
                        assert!(group.bottom() <= get("bottom").layout.border_rect.y);
                    }
                }
            }
        }
    }

    #[test]
    fn table_spanning_percentages_use_non_spanning_maxima_and_batch_equal_spans() {
        let auto = ColumnDistribution { originating: true, ..Default::default() };
        let percent = ColumnDistribution { percent: 20.0, ..auto };
        for mut spans in [vec![(0, 2, 60.0), (1, 2, 80.0)],
            vec![(1, 2, 80.0), (0, 2, 60.0)]] {
            let mut tracks = [percent, auto, auto];
            distribute_spanned_percentages(&mut tracks, &[20.0, 20.0, 60.0], &mut spans);
            assert_widths(&tracks.map(|track| track.percent), &[20.0, 40.0, 60.0]);
        }
        let mut tracks = [auto; 3];
        distribute_spanned_percentages(&mut tracks, &[20.0, 60.0, 100.0], &mut [(0, 2, 60.0)]);
        assert_widths(&tracks.map(|track| track.percent), &[15.0, 45.0, 0.0]);
        let mut tracks = [percent, auto, auto];
        distribute_spanned_percentages(&mut tracks, &[0.0; 3],
            &mut [(0, 3, 80.0), (0, 2, 60.0)]);
        assert_widths(&tracks.map(|track| track.percent), &[20.0, 40.0, 20.0]);
    }

    #[test]
    fn table_span_excess_prioritizes_unconstrained_originating_columns() {
        let tracks = [
            ColumnDistribution { constrained: true, originating: true, ..Default::default() },
            ColumnDistribution { originating: true, ..Default::default() },
            ColumnDistribution { originating: true, ..Default::default() },
        ];
        let mut widths = [100.0, 20.0, 60.0];
        distribute_column_spans(&mut widths, &[100.0, 20.0, 60.0], &tracks,
            &mut [(0, 3, 300.0)], 0.0);
        assert_widths(&widths, &[100.0, 50.0, 150.0]);
    }

    #[test]
    fn table_span_excess_fallbacks_preserve_percent_and_empty_track_priorities() {
        let auto = ColumnDistribution { originating: true, ..Default::default() };
        let constrained = ColumnDistribution { constrained: true, ..auto };
        let percent = ColumnDistribution { percent: 25.0, ..auto };
        for (tracks, maximum, expected) in [
            ([constrained, auto], [100.0, 0.0], [0.0, 80.0]),
            ([constrained, constrained], [20.0, 60.0], [20.0, 60.0]),
            ([percent, ColumnDistribution { percent: 75.0, ..auto }], [0.0, 0.0], [20.0, 60.0]),
            ([ColumnDistribution::default(), auto], [0.0, 0.0], [0.0, 80.0]),
            ([ColumnDistribution::default(); 2], [0.0, 0.0], [40.0, 40.0]),
        ] {
            let mut widths = [0.0; 2];
            distribute_column_excess(&mut widths, &maximum, &tracks, 80.0);
            assert_widths(&widths, &expected);
        }
    }

    #[test]
    fn table_span_growth_batches_equal_spans_and_orders_shorter_spans_first() {
        let tracks = [ColumnDistribution { originating: true, ..Default::default() }; 3];
        for mut spans in [vec![(0, 3, 120.0), (0, 2, 60.0), (1, 2, 80.0)],
            vec![(1, 2, 80.0), (0, 2, 60.0), (0, 3, 120.0)]] {
            let mut widths = [10.0; 3];
            distribute_column_spans(&mut widths, &[10.0; 3], &tracks, &mut spans, 0.0);
            assert_widths(&widths, &[120.0 * 30.0 / 110.0,
                120.0 * 40.0 / 110.0, 120.0 * 40.0 / 110.0]);
        }
    }

    #[test]
    fn table_span_growth_counts_internal_spacing_once() {
        let tracks = [ColumnDistribution { originating: true, ..Default::default() }; 2];
        let mut widths = [20.0, 60.0];
        distribute_column_spans(&mut widths, &[20.0, 60.0], &tracks,
            &mut [(0, 2, 170.0)], 10.0);
        assert_widths(&widths, &[40.0, 120.0]);
    }

    #[test]
    fn table_mixed_explicit_colspan_uses_single_column_baselines_in_either_row_order() {
        for direction in ["ltr", "rtl"] {
            for source in ["cell", "column"] {
                for explicit_span in [false, true] {
                    for span_first in [false, true] {
                        let singles = format!("<tr><td id=a style='{}'><i style='width:20px'></i></td>\
                            <td id=b><i style='width:20px'></i></td></tr>",
                            if source == "cell" { "width:100px" } else { "" });
                        let spanning = format!("<tr><td id=s colspan=2 style='{}'><i style='width:300px'></i></td></tr>",
                            if explicit_span { "width:300px" } else { "" });
                        let rows = if span_first { format!("{spanning}{singles}") }
                            else { format!("{singles}{spanning}") };
                        let html = format!("<style>table{{border-spacing:0;direction:{direction}}}\
                            td{{padding:0}}i{{display:block;height:10px}}</style><table id=t>{}{rows}</table>",
                            if source == "column" { "<colgroup><col style='width:100px'><col></colgroup>" } else { "" });
                        let mut renderer = crate::Renderer::new();
                        let doc = renderer.load_html(&html, 600.0);
                        let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                        assert_widths(&[get("t").layout.border_rect.w, get("a").layout.border_rect.w,
                            get("b").layout.border_rect.w, get("s").layout.border_rect.w],
                            &[300.0, 100.0, 200.0, 300.0]);
                        assert_eq!(get("a").layout.border_rect.x < get("b").layout.border_rect.x,
                            direction == "ltr");
                        let table = get("t");
                        assert_widths(&[intrinsic_min_content_width(renderer.layout_engine(), table, 16.0, 16.0),
                            intrinsic_max_content_width(renderer.layout_engine(), table, 16.0, 16.0)], &[300.0, 300.0]);
                    }
                }
            }
        }
    }

    #[test]
    fn table_explicit_colspan_does_not_make_auto_columns_constrained() {
        let html = "<style>table{width:500px;border-spacing:0}td{padding:0}i{display:block;height:10px}</style>\
            <table id=t><tr><td colspan=2 style='width:300px'></td></tr>\
            <tr><td id=a style='width:100px'></td><td id=b><i style='width:20px'></i></td></tr></table>";
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(html, 600.0);
        let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        assert_widths(&[get("a").layout.border_rect.w, get("b").layout.border_rect.w], &[100.0, 400.0]);
    }

    #[test]
    fn table_percentage_colspan_assigns_only_the_residual_to_zero_percentage_tracks() {
        for direction in ["ltr", "rtl"] {
            for span_first in [false, true] {
                for baseline in ["residual", "zero", "weighted"] {
                    let spanning = "<tr><td colspan=2 style='width:60%'></td><td></td></tr>";
                    let singles = if baseline == "residual" {
                        "<tr><td id=a style='width:20%'><i style='width:20px'></i></td>\
                        <td id=b><i style='width:20px'></i></td><td id=c><i style='width:100px'></i></td></tr>"
                    } else if baseline == "zero" {
                        "<tr><td id=a></td><td id=b></td><td id=c><i style='width:100px'></i></td></tr>"
                    } else {
                        "<tr><td id=a><i style='width:20px'></i></td><td id=b><i style='width:60px'></i></td>\
                        <td id=c><i style='width:100px'></i></td></tr>"
                    };
                    let rows = if span_first { format!("{spanning}{singles}") }
                        else { format!("{singles}{spanning}") };
                    let html = format!("<style>table{{width:500px;border-spacing:0;direction:{direction}}}\
                        td{{padding:0}}i{{display:block;height:10px}}</style><table id=t><tbody>{rows}</tbody></table>");
                    let mut renderer = crate::Renderer::new();
                    let doc = renderer.load_html(&html, 600.0);
                    let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                    let expected = match baseline {
                        "residual" => [100.0, 200.0, 200.0],
                        "zero" => [150.0, 150.0, 200.0],
                        _ => [75.0, 225.0, 200.0],
                    };
                    assert_widths(&[get("a").layout.border_rect.w, get("b").layout.border_rect.w,
                        get("c").layout.border_rect.w], &expected);
                    assert_widths(&[get("t").layout.border_rect.w], &[500.0]);
                }
            }
        }
    }

    #[test]
    fn table_percentage_contributions_are_capped_by_percentage_max_width() {
        for direction in ["ltr", "rtl"] {
            for source in ["cell", "column", "group", "span"] {
                let declaration = "width:80%;max-width:40%";
                let (columns, rows) = match source {
                    "column" => (format!("<colgroup><col style='{declaration}'><col></colgroup>"),
                        "<tr><td id=a><i style='width:20px'></i></td><td id=b><i style='width:100px'></i></td></tr>".to_string()),
                    "group" => (format!("<colgroup span=1 style='{declaration}'></colgroup><colgroup span=1></colgroup>"),
                        "<tr><td id=a><i style='width:20px'></i></td><td id=b><i style='width:100px'></i></td></tr>".to_string()),
                    "span" => (String::new(), "<tr><td colspan=2 style='width:60%;max-width:40%'></td><td></td></tr>\
                        <tr><td id=a style='width:20%'><i style='width:20px'></i></td>\
                        <td id=b><i style='width:20px'></i></td><td id=c><i style='width:100px'></i></td></tr>".to_string()),
                    _ => (String::new(), format!("<tr><td id=a style='{declaration}'><i style='width:20px'></i></td>\
                        <td id=b><i style='width:100px'></i></td></tr>")),
                };
                let html = format!("<style>table{{width:500px;border-spacing:0;direction:{direction}}}\
                    td{{padding:0}}i{{display:block;height:10px}}</style><table id=t>{columns}<tbody>{rows}</tbody></table>");
                let mut renderer = crate::Renderer::new();
                let doc = renderer.load_html(&html, 600.0);
                let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                if source == "span" {
                    assert_widths(&[get("a").layout.border_rect.w, get("b").layout.border_rect.w,
                        get("c").layout.border_rect.w], &[100.0, 100.0, 300.0]);
                } else {
                    assert_widths(&[get("a").layout.border_rect.w, get("b").layout.border_rect.w], &[200.0, 300.0]);
                }
                assert_widths(&[get("t").layout.border_rect.w], &[500.0]);
            }
        }
    }

    #[test]
    fn table_span_distribution_preserves_caption_spacing_and_collapsed_half_borders() {
        for collapse in ["separate", "collapse"] {
            let html = format!("<style>table{{border-spacing:10px;border-collapse:{collapse}}}\
                td{{padding:0;border:4px solid black}}caption{{min-width:360px;height:10px}}\
                i{{display:block;height:10px}}</style><table id=t><caption id=c></caption>\
                <tr><td id=s colspan=2><i style='width:300px'></i></td></tr>\
                <tr><td id=a style='width:100px'></td><td id=b><i style='width:20px'></i></td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&html, 600.0);
            let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
            assert!(get("c").layout.border_rect.w >= 360.0);
            let gap = if collapse == "collapse" { 0.0 } else { 10.0 };
            assert_widths(&[get("s").layout.border_rect.w],
                &[get("a").layout.border_rect.w + get("b").layout.border_rect.w + gap]);
            if collapse == "collapse" {
                assert_widths(&[get("a").layout.border_rect.w], &[104.0]);
                assert_widths(&[get("a").layout.content_rect.w], &[100.0]);
            }
        }
    }

    #[test]
    fn table_rowspan_width_uses_winning_half_borders_without_recounting_the_cell() {
        let html = "<style>table{border-collapse:collapse}td{width:90px;padding:0;height:40px}\
            tr:first-child{border-left:4px solid red}tr:last-child{border-left:6px solid blue}</style>\
            <table id=t><tr><td id=a rowspan=2></td><td id=b></td></tr><tr><td id=c></td></tr></table>";
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(html, 600.0);
        let get = |id| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        assert_widths(&[get("t").layout.border_rect.w, get("a").layout.border_rect.w,
            get("b").layout.border_rect.w, get("c").layout.border_rect.w], &[186.0, 93.0, 90.0, 90.0]);
        assert_eq!(get("b").layout.border_rect.x, get("c").layout.border_rect.x);
        assert_eq!(get("a").layout.border_rect.h, 80.0);
    }

    #[test]
    fn table_collapsed_perimeter_intrinsics_do_not_depend_on_row_count_or_rowspan() {
        for direction in ["ltr", "rtl"] {
            for side in ["left", "right"] {
                for origin in ["table", "row", "group", "cell"] {
                    for (row_count, span) in [(1, 1), (2, 1), (2, 2), (3, 1), (3, 2)] {
                        let selector = match origin {
                            "table" => "table",
                            "row" => "tr",
                            "group" => "tbody",
                            _ => "td:first-child",
                        };
                        let mut body = format!("<tr><td rowspan={span}></td><td></td></tr>");
                        for r in 1..row_count {
                            body.push_str(if r < span { "<tr><td></td></tr>" }
                                else { "<tr><td></td><td></td></tr>" });
                        }
                        let html = format!("<style>table{{border-collapse:collapse;direction:{direction}}}\
                            td{{width:90px;padding:0;height:40px}}\
                            {selector}{{border-{side}:6px solid blue}}</style><table id=t><tbody>\
                            {body}</tbody></table>");
                        let mut renderer = crate::Renderer::new();
                        let doc = renderer.load_html(&html, 600.0);
                        let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                        let mut columns = Vec::new();
                        let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut columns);
                        let grid = build_cell_grid(table, &rows, &columns);
                        let model = CollapsedBorderModel::new(renderer.layout_engine(), table,
                            &rows, &grid, &columns, 16.0, 16.0, 600.0);
                        let offsets = model.used_table_borders[1] + model.used_table_borders[3];
                        let minimum = intrinsic_min_content_width(renderer.layout_engine(), table, 16.0, 16.0);
                        let maximum = intrinsic_max_content_width(renderer.layout_engine(), table, 16.0, 16.0);
                        let case = format!("{direction}/{side}/{origin}/rows={row_count}/span={span}");
                        // Per-cell and per-table offsets each count one half of
                        // the winning edge; repeating rows cannot add another edge.
                        assert!((minimum + offsets - table.layout.border_rect.w).abs() < 0.02, "{case}");
                        assert!((maximum - minimum).abs() < 0.02, "{case}");
                        if origin != "cell" {
                            assert_widths(&[table.layout.border_rect.w], &[186.0]);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn overlapping_table_spans_keep_one_origin_across_disjoint_owned_slots() {
    for collapse in ["separate", "collapse"] {
        for layout in ["auto", "fixed"] {
            let html = format!("<style>table{{width:300px;table-layout:{layout};border-collapse:{collapse}}}td{{border:3px solid black}}</style><table id=t><tr><td>A</td><td rowspan=3>B</td></tr><tr><td colspan=3 rowspan=2>C</td><td>D</td></tr><tr><td>E</td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&html, 500.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let mut columns = Vec::new();
            let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut columns);
            let grid = build_cell_grid(table, &rows, &columns);
            assert_eq!(grid[1][0].box_path, Some((1, 0)));
            assert_eq!(grid[1][1].box_path, Some((0, 1)));
            assert_eq!(grid[1][2].box_path, Some((1, 0)));
            assert!(grid[1][0].is_origin(1, 0));
            assert!(!grid[1][2].is_origin(1, 2));
            assert!(!grid[2][0].is_origin(2, 0));
            assert_eq!(collapsed_cell_origins(&grid).iter().filter(|(path, _)| *path == (1, 0)).count(), 1);
        }
    }
}

fn cell_intrinsic_outer_width(
    engine: &LayoutEngine,
    cell: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> (f32, f32) {
    let (minimum, rb) = cell_min_content_outer_width_and_box(
        engine, cell, font_px, containing_w, root_font_px);
    let maximum = engine.max_content_width(cell, font_px, root_font_px) + rb.h_space();
    (minimum, cell_max_content_bound(engine, cell, &rb, font_px,
        root_font_px, maximum, Some(minimum)))
}

fn cell_min_content_bound(
    engine: &LayoutEngine, cell: &WebCore, rb: &ResolvedBox,
    parent_font: f32, root_font: f32, content: f32,
) -> f32 {
    let min = &cell.style.min_width;
    let minimum = if !min.is_auto() && !min.is_none() && min.intrinsic().is_none() {
        let font = cell.style.font_size_px(parent_font, root_font);
        let edges = if cell.style.box_sizing == BoxSizing::BorderBox { rb.inner_h_space() } else { 0.0 };
        (engine.res_len_for_style(&cell.style, min, font, 0.0, root_font) - edges).max(0.0)
    } else { 0.0 };
    content.max(minimum) + rb.h_space()
}

fn cell_max_content_bound(
    engine: &LayoutEngine, cell: &WebCore, rb: &ResolvedBox,
    parent_font: f32, root_font: f32, maximum: f32, minimum: Option<f32>,
) -> f32 {
    let max = &cell.style.max_width;
    let font = cell.style.font_size_px(parent_font, root_font);
    let edges = if cell.style.box_sizing == BoxSizing::BorderBox { rb.inner_h_space() } else { 0.0 };
    let finite_max = !max.is_auto() && !max.is_none() && !max.has_percentage()
        && max.intrinsic().is_none();
    let mut width = maximum;
    if finite_max {
        let cap = (engine.res_len_for_style(&cell.style, max, font, 0.0, root_font) - edges).max(0.0)
            + rb.h_space();
        // Only a finite cap needs an otherwise-unused minimum-only query.
        let minimum = minimum.unwrap_or_else(|| cell_min_content_bound(engine, cell, rb,
            parent_font, root_font, engine.min_content_width_of_content(cell, parent_font, root_font)));
        width = width.min(cap).max(minimum);
    }
    width = width.max(minimum.unwrap_or_else(||
        cell_min_content_bound(engine, cell, rb, parent_font, root_font, 0.0)));
    if !cell.style.width.is_auto() && !cell.style.width.has_percentage()
        && cell.style.width.intrinsic().is_none() {
        let specified = (engine.res_len_for_style(&cell.style, &cell.style.width,
            font, 0.0, root_font) - edges).max(0.0) + rb.h_space();
        width = width.max(specified);
    }
    width
}

#[cfg(test)]
fn cell_max_content_outer_width(
    engine: &LayoutEngine,
    cell: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> f32 {
    cell_max_content_outer_width_with_minimum(engine, cell, font_px,
        containing_w, root_font_px, None)
}

fn cell_max_content_outer_width_with_minimum(
    engine: &LayoutEngine, cell: &WebCore, font_px: f32,
    containing_w: f32, root_font_px: f32, measured: Option<(f32, ResolvedBox)>,
) -> f32 {
    cell_max_content_outer_width_and_box(engine, cell, font_px,
        containing_w, root_font_px, measured).0
}

fn cell_max_content_outer_width_and_box(
    engine: &LayoutEngine, cell: &WebCore, font_px: f32,
    containing_w: f32, root_font_px: f32, measured: Option<(f32, ResolvedBox)>,
) -> (f32, Option<ResolvedBox>) {
    #[cfg(test)]
    no_colspan_minimum_tests::record(0, 1);
    #[cfg(test)]
    if intrinsic_max_query_tests::legacy_pair_enabled() {
        return (cell_intrinsic_outer_width(engine, cell, font_px, containing_w, root_font_px).1, None);
    }
    // Unbounded maximum-only walks skip unused minima. A finite cap needs the
    // min-content floor so max-width cannot shrink unbreakable cell content.
    let width = engine.max_content_width(cell, font_px, root_font_px);
    let cell_font = cell.style.font_size_px(font_px, root_font_px);
    let rb = measured.map(|(_, rb)| rb).unwrap_or_else(|| {
        #[cfg(test)]
        max_cell_box_retention_tests::record_resolution();
        engine.res_box_for_node(cell, cell_font, containing_w, root_font_px)
    });
    let maximum = cell_max_content_bound(engine, cell, &rb, font_px, root_font_px,
        width + rb.h_space(), measured.map(|(minimum, _)| minimum));
    (maximum, Some(rb))
}

fn cell_min_content_outer_width(
    engine: &LayoutEngine,
    cell: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> f32 {
    cell_min_content_outer_width_and_box(engine, cell, font_px, containing_w, root_font_px).0
}

fn cell_min_content_outer_width_and_box(
    engine: &LayoutEngine,
    cell: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> (f32, ResolvedBox) {
    let min_content = engine.min_content_width_of_content(cell, font_px, root_font_px);
    let cell_font = cell.style.font_size_px(font_px, root_font_px);
    let rb = resolve_cell_box(engine, cell, cell_font, containing_w, root_font_px);
    (cell_min_content_bound(engine, cell, &rb, font_px, root_font_px, min_content), rb)
}

// CSS Logical 1 #caption-side maps even top/bottom through the table
// wrapper's block axis. Caption text may have a different writing mode.
fn caption_physical_side(side: CaptionSide, wrapper: &ComputedStyle) -> PhysicalSide {
    match side {
        CaptionSide::Left => inline_start_side(wrapper.writing_mode, Direction::LTR),
        CaptionSide::Right => opposite(inline_start_side(wrapper.writing_mode, Direction::LTR)),
        CaptionSide::Top | CaptionSide::BlockStart => block_start_side(wrapper.writing_mode),
        CaptionSide::Bottom | CaptionSide::BlockEnd => opposite(block_start_side(wrapper.writing_mode)),
        CaptionSide::InlineStart => inline_start_side(wrapper.writing_mode, wrapper.direction),
        CaptionSide::InlineEnd => opposite(inline_start_side(wrapper.writing_mode, wrapper.direction)),
    }
}

fn align_caption_inline(caption: &mut WebCore, wrapper: &ComputedStyle, available: Rect) {
    let horizontal = inline_axis_is_horizontal(wrapper.writing_mode);
    let start = inline_start_side(wrapper.writing_mode, wrapper.direction);
    let border = caption.layout.border_rect;
    let (low, extent, size, mut before, mut after, auto_before, auto_after) = if horizontal {
        (available.x, available.w, border.w, caption.layout.resolved_margin_left,
            caption.layout.resolved_margin_right, caption.style.margin_left.is_auto(), caption.style.margin_right.is_auto())
    } else {
        (available.y, available.h, border.h, caption.layout.resolved_margin_top,
            caption.layout.resolved_margin_bottom, caption.style.margin_top.is_auto(), caption.style.margin_bottom.is_auto())
    };
    // Re-distribute only auto margins against the final grid, without changing
    // the caption's measured border size or its min/max constraints.
    if auto_before { before = 0.0; }
    if auto_after { after = 0.0; }
    let free = extent - size - before - after;
    let auto_count = usize::from(auto_before) + usize::from(auto_after);
    let position = if auto_count > 0 && free > 0.0 {
        let share = free / auto_count as f32;
        if auto_before { before = share; }
        if auto_after { after = share; }
        low + before
    } else if matches!(start, PhysicalSide::Left | PhysicalSide::Top) {
        low + before
    } else { low + extent - after - size };
    if horizontal {
        shift_rects(caption, position - border.x, 0.0);
        caption.layout.resolved_margin_left = before;
        caption.layout.resolved_margin_right = after;
        caption.layout.margin_rect.x = position - before;
        caption.layout.margin_rect.w = size + before + after;
    } else {
        shift_rects(caption, 0.0, position - border.y);
        caption.layout.resolved_margin_top = before;
        caption.layout.resolved_margin_bottom = after;
        caption.layout.margin_rect.y = position - before;
        caption.layout.margin_rect.h = size + before + after;
    }
}

fn caption_margin_adjustment(caption: &WebCore, previous_bottom: &mut Option<f32>) -> f32 {
    let top = caption.layout.resolved_margin_top;
    let adjustment = previous_bottom.map_or(0.0, |bottom|
        crate::layout::block::collapse_two(bottom, top) - bottom - top);
    *previous_bottom = Some(caption.layout.resolved_margin_bottom);
    adjustment
}

fn caption_margin_box_height(caption: &WebCore) -> f32 {
    caption.layout.border_rect.h
        + caption.layout.resolved_margin_top
        + caption.layout.resolved_margin_bottom
}

fn caption_margin_box_width(caption: &WebCore) -> f32 {
    caption.layout.border_rect.w
        + caption.layout.resolved_margin_left
        + caption.layout.resolved_margin_right
}

fn caption_x_margin_adjustment(caption: &WebCore, previous: &mut Option<f32>, start: PhysicalSide) -> f32 {
    let (before, after) = if start == PhysicalSide::Left {
        (caption.layout.resolved_margin_left, caption.layout.resolved_margin_right)
    } else { (caption.layout.resolved_margin_right, caption.layout.resolved_margin_left) };
    let adjustment = previous.map_or(0.0, |previous|
        crate::layout::block::collapse_two(previous, before) - previous - before);
    *previous = Some(after);
    adjustment
}

fn caption_min_content_contribution(
    engine: &LayoutEngine,
    caption: &WebCore,
    parent_font_px: f32,
    root_font_px: f32,
) -> f32 {
    let font_px = caption.style.font_size_px(parent_font_px, root_font_px);
    let rb = engine.res_box(&caption.style, font_px, 0.0, root_font_px);
    let edges = if caption.style.box_sizing == BoxSizing::BorderBox { rb.inner_h_space() } else { 0.0 };
    // Multiple keyword bounds share the same raw metric. Definite preferred
    // widths need neither content query; cyclic bounds never use a guessed CB.
    let minimum_cache = std::cell::OnceCell::new();
    let maximum_cache = std::cell::OnceCell::new();
    let minimum = || *minimum_cache.get_or_init(||
        engine.min_content_width_of_content(caption, parent_font_px, root_font_px));
    let maximum = || *maximum_cache.get_or_init(||
        engine.max_content_width_of_content(caption, parent_font_px, root_font_px));
    let resolve = |length: &CssLength, cyclic_as_initial: bool| -> Option<f32> {
        if cyclic_as_initial && length.has_percentage() { return None; }
        match length {
            CssLength::MinContent | CssLength::FitContent => Some(minimum()),
            CssLength::MaxContent => Some(maximum()),
            CssLength::FitContentArg(argument) => {
                let min = minimum();
                let limit = engine.res_len_for_style(&caption.style, argument, font_px, 0.0, root_font_px);
                Some(if limit <= min { min } else { maximum().min(limit).max(min) })
            }
            CssLength::Auto | CssLength::None | CssLength::Content | CssLength::Stretch => None,
            _ => Some((engine.res_len_for_style(&caption.style, length,
                font_px, 0.0, root_font_px) - edges).max(0.0)),
        }
    };
    let preferred = resolve(&caption.style.width, true).unwrap_or_else(minimum);
    let min = resolve(&caption.style.min_width, false).unwrap_or(0.0);
    let max = resolve(&caption.style.max_width, true).unwrap_or(f32::INFINITY);
    preferred.max(min).min(max.max(min)) + rb.h_space()
}

fn caption_grid_content_floor(caption_outer: f32, table_offsets: f32) -> f32 {
    // CAPMIN is an outer contribution; tracks and table_width exclude the
    // table's own border/padding. Spacing remains inside the grid content box.
    (caption_outer - table_offsets).max(0.0)
}

pub(super) fn intrinsic_min_content_width(
    engine: &LayoutEngine,
    table: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    #[cfg(test)]
    intrinsic_max_query_tests::record_min_query();
    intrinsic_content_width(engine, table, font_px, root_font_px, false)
}

pub(super) fn intrinsic_max_content_width(
    engine: &LayoutEngine,
    table: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    intrinsic_content_width(engine, table, font_px, root_font_px, true)
}

fn intrinsic_content_width(
    engine: &LayoutEngine,
    table: &WebCore,
    font_px: f32,
    root_font_px: f32,
    max_content: bool,
) -> f32 {
    #[cfg(test)]
    crate::frame::inset_animation_work_tests::table_trace("table-intrinsic-evaluation", table, None,
        || serde_json::json!({"max_content": max_content}));
    let mut abs_children = Vec::new();
    let mut caption_indices = Vec::new();
    let mut col_indices = Vec::new();
    let rows = collect_rows(table, &mut abs_children, &mut caption_indices, &mut col_indices);
    let grid = build_cell_grid(table, &rows, &col_indices);
    let num_cols = grid.first().map_or(0, Vec::len);

    let spacing = if table.style.border_collapse {
        0.0
    } else {
        crate::css::table_spacing::used_pair_for_layout(&table.style, engine, font_px, root_font_px)[0]
    };
    let collapsed = (table.style.border_collapse && num_cols > 0).then(|| CollapsedBorderModel::new(
        engine, table, &rows, &grid, &col_indices, font_px, root_font_px, 0.0,
    ));
    let mut columns = vec![0.0f32; num_cols];
    // Maximum widths only weight colspan distribution in this minimum-only
    // query. Prove absence from the constructed grid, not authored attributes.
    // Host measurements may have side effects: preserve their original order.
    let may_elide_span_weights = !max_content
        && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let may_elide_span_weights = may_elide_span_weights && !no_colspan_minimum_tests::baseline_enabled();
    let elide_span_weights = may_elide_span_weights && grid.iter().flatten().all(|slot| {
        #[cfg(test)]
        no_colspan_minimum_tests::record(3, 1);
        slot.box_path.is_none() || slot.colspan == 1
    });
    let tracks = if elide_span_weights { Vec::new() } else {
        #[cfg(test)]
        no_colspan_minimum_tests::record(1, num_cols);
        column_distribution(table, &rows, &grid, &col_indices, &TableOriginRows::Scan)
    };
    let mut weights = if elide_span_weights { Vec::new() } else {
        #[cfg(test)]
        no_colspan_minimum_tests::record(2, num_cols);
        vec![0.0f32; num_cols]
    };
    let mut spans = Vec::new();
    let mut percent_spans = Vec::new();
    seed_column_lengths(engine, table, &col_indices, &mut columns, font_px, 0.0, root_font_px);
    if !elide_span_weights { weights.copy_from_slice(&columns); }
    for (r, row) in grid.iter().enumerate() {
        for (col, slot) in row.iter().enumerate() {
            let Some((owner, ci)) = slot.box_path else { continue; };
            if owner != r || (col > 0 && row[col - 1].box_path == slot.box_path) { continue; }
            let cell = &row_ref(table, &rows[owner]).children[ci];
            let span = slot.colspan;
            if span > 1 && matches!(cell.style.width, CssLength::Percent(_)) {
                percent_spans.push((col, span, percentage_contribution(&cell.style)));
            }
            let _border_scope = collapsed.as_ref().map(|model|
                engine.enter_used_borders(cell, model.used_cell_borders[&(owner, ci)]));
            let cell_font = cell.style.font_size_px(font_px, root_font_px);
            let (mut contribution, measured_box) = if max_content {
                let (maximum, rb) = cell_max_content_outer_width_and_box(
                    engine, cell, font_px, 0.0, root_font_px, None);
                // Host callbacks in the maximum/minimum queries retain the
                // original later resolution and its observable environment.
                let retain = engine.component_registry.map.is_empty()
                    && engine.component_registry.components.is_empty();
                #[cfg(test)]
                let retain = retain && !max_cell_box_retention_tests::reference_enabled();
                (maximum, if retain { rb } else { None })
            } else {
                let (minimum, rb) = cell_min_content_outer_width_and_box(
                    engine, cell, font_px, 0.0, root_font_px);
                (minimum, Some(rb))
            };
            if (max_content || span == 1)
                && !cell.style.width.is_auto() && !cell.style.width.has_percentage()
                && cell.style.width.intrinsic().is_none() {
                let width = engine.res_len(&cell.style.width, cell_font, 0.0, root_font_px);
                let resolve = || {
                    #[cfg(test)]
                    if max_content { max_cell_box_retention_tests::record_resolution(); }
                    resolve_cell_box(engine, cell, cell_font, 0.0, root_font_px)
                };
                let rb = match measured_box {
                    Some(rb) => retained_cell_box(rb, resolve),
                    None => resolve(),
                };
                let width = if cell.style.box_sizing != BoxSizing::BorderBox {
                    width + rb.inner_h_space()
                } else { width };
                contribution = contribution.max(width);
            }
            if span == 1 {
                columns[col] = columns[col].max(contribution);
                if !elide_span_weights {
                    let maximum = if max_content { contribution } else {
                        cell_max_content_outer_width_with_minimum(engine, cell,
                            font_px, 0.0, root_font_px, measured_box.map(|rb| (contribution, rb)))
                            .max(contribution)
                    };
                    weights[col] = weights[col].max(maximum);
                }
            } else {
                spans.push((col, span, contribution));
            }
        }
    }
    debug_assert!(!elide_span_weights || spans.is_empty());
    let mut tracks = tracks;
    distribute_spanned_percentages(&mut tracks, &weights, &mut percent_spans);
    clamp_column_percentages(&mut tracks);
    distribute_column_spans(&mut columns, &weights, &tracks, &mut spans, spacing);
    let mut width = columns.iter().sum::<f32>()
        + if num_cols > 0 { spacing * (num_cols + 1) as f32 } else { 0.0 };
    let caption_offsets = if caption_indices.is_empty() { 0.0 }
        else if let Some(model) = &collapsed {
            model.used_table_borders[1] + model.used_table_borders[3]
        } else {
            let mut rb = engine.res_box(&table.style, font_px, 0.0, root_font_px);
            if table.style.border_collapse { rb.padding_left = 0.0; rb.padding_right = 0.0; }
            rb.inner_h_space()
        };
    for ci in caption_indices {
        let caption = &table.children[ci];
        let side_caption = matches!(caption_physical_side(caption.style.caption_side, &table.style),
            PhysicalSide::Left | PhysicalSide::Right);
        let contribution = if side_caption && max_content {
            engine.max_content_width(caption, font_px, root_font_px)
        } else if side_caption {
            engine.min_content_width(caption, font_px, root_font_px)
        } else {
            // CSS tables use CAPMIN, not the caption's unwrapped preferred
            // width, even when measuring the table's maximum intrinsic size.
            caption_grid_content_floor(
                caption_min_content_contribution(engine, caption, font_px, root_font_px), caption_offsets)
        };
        width = width.max(contribution);
    }
    width
}

#[cfg(test)]
mod max_cell_box_retention_tests {
    use super::*;
    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(|flag| flag.get()) }
    pub(super) fn record_resolution() { RESOLUTIONS.with(|n| n.set(n.get() + 1)); }
    fn reference<R>(old: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                RESOLUTIONS.with(|n| n.set(self.1));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(old)),
            RESOLUTIONS.with(|n| n.replace(0)));
        let result = run();
        (result, RESOLUTIONS.with(|n| n.get()))
    }
    fn snapshot(node: &WebCore, out: &mut Vec<String>) {
        let mut layout = node.layout.clone();
        // Independent font databases have distinct address/revision fingerprints.
        layout.inline_input_key = 0;
        out.push(format!("{}:{}:{:?}:{:?}", node.node_id, node.tag, node.style, layout));
        for child in &node.children { snapshot(child, out); }
    }

    #[test]
    fn table_max_cell_box_retention_halves_exact_resolutions() {
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                for width in ["80px", "30%", "auto", "min-content"] {
                    let source = format!("<style>table{{border-collapse:{collapse}}}td{{width:{width};\
                        box-sizing:{sizing};padding:4%;border:3px solid;max-width:90px}}</style>\
                        <table id=t><tr><td>first words</td><td>second words</td><td>third words</td></tr></table>");
                    // Setup is deliberately outside the measured interval.
                    let doc = crate::tests::harness::parse_and_layout(&source, 400.0);
                    let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                    let engine = LayoutEngine::new();
                    let run = |old| reference(old, || {
                        super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.set(0));
                        super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.set(0));
                        let result = intrinsic_max_content_width(&engine, table, 16.0, 16.0);
                        (result.to_bits(),
                            super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.get()),
                            super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.get()))
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert_eq!(actual.0, expected.0, "{collapse}/{sizing}/{width}");
                    assert_eq!(actual.1, 3);
                    assert_eq!(expected.1, if width == "80px" { 6 } else { 3 });
                }
            }
        }
    }

    fn fixed_mixed_snapshots(source: &str, viewports: &[f32], old: bool)
        -> (Vec<(u32, Vec<String>)>, usize)
    {
        reference(old, || {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(source, 800.0);
            let mut observations = Vec::new();
            for &viewport in viewports {
                renderer.layout_engine().layout_no_cascade(&mut doc, viewport);
                let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                let mut state = Vec::new();
                snapshot(&doc.root, &mut state);
                observations.push((table.layout.border_rect.w.to_bits(), state));
            }
            observations
        })
    }

    fn assert_fixed_mixed_reference(source: &str, viewports: &[f32], context: &str) {
        let (actual, actual_resolutions) = fixed_mixed_snapshots(source, viewports, false);
        let (expected, old_resolutions) = fixed_mixed_snapshots(source, viewports, true);
        assert_eq!(actual.len(), expected.len());
        for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            eprintln!("{context} pass={pass}: retained={} old={} resolutions={actual_resolutions}/{old_resolutions}",
                f32::from_bits(actual.0), f32::from_bits(expected.0));
            assert_eq!(actual.0, expected.0, "{context}/{pass}: table width bits");
            assert_eq!(actual.1.len(), expected.1.len(), "{context}/{pass}: node count");
            for (index, (a, b)) in actual.1.iter().zip(&expected.1).enumerate() {
                if a != b {
                    let common = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
                    let start = common.saturating_sub(80);
                    let a: String = a.chars().skip(start).take(240).collect();
                    let b: String = b.chars().skip(start).take(240).collect();
                    panic!("{context}/{pass}: first differing node={index} character={common}, actual={a:?}, old={b:?}");
                }
            }
        }
    }

    #[test]
    fn table_max_cell_box_retention_fixed_mixed_conformance_matches_old_geometry() {
        // Exact failing conformance fixtures. This oracle compares old/new
        // retention behavior, not the independent spec expectation of 300px.
        for origin in ["cell", "column"] {
            for direction in ["ltr", "rtl"] {
                for request in ["calc(40px + 50%)", "calc(40px + 0%)", "calc(40px + 150%)"] {
                    let columns = if origin == "column" {
                        format!("<col style='width:{request}'><col style='width:80px'>")
                    } else { String::new() };
                    let first = if origin == "cell" { request } else { "auto" };
                    let second = if origin == "cell" { "80px" } else { "auto" };
                    let source = format!("<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;border-spacing:0;direction:{direction}}}td{{padding:0;height:10px;min-width:0;max-width:1000px}}</style><table id=t>{columns}<tr><td id=a style='width:{first}'></td><td id=b style='width:{second}'></td></tr><tr><td colspan=2 style='width:900px'></td></tr></table>");
                    assert_fixed_mixed_reference(&source, &[800.0, 350.0, 900.0],
                        &format!("cells_columns/{origin}/{direction}/{request}"));
                }
            }
        }
        for direction in ["ltr", "rtl"] {
            for spacing in [0.0, 6.0] {
                let request = 40.0 + spacing;
                let table_width = 300.0 + 4.0 * spacing;
                let source = format!("<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:{table_width}px;border-spacing:{spacing}px;direction:{direction}}}td{{padding:0;height:10px}}</style><table id=t><col style='width:20px'><col><col style='width:80px'><tr><td id=s colspan=2 style='width:calc({request}px + 50%)'></td><td style='width:900px'></td></tr><tr><td id=a></td><td id=b></td><td id=c></td></tr></table>");
                assert_fixed_mixed_reference(&source, &[800.0],
                    &format!("spans_spacing/{direction}/{spacing}"));
            }
        }
    }

    struct Probe(std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>>);
    impl Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) {
            let mut calls = self.0.lock().unwrap();
            calls.push((node.node_id, width.to_bits()));
            (31.0 + calls.len() as f32, 17.0)
        }
    }
    impl Component for Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) { Probe::measure(self, node, width) }
        fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
            _: f32, _: f32, _: f32, _: f32, _: f32) {}
    }
    #[test]
    fn table_max_cell_box_retention_preserves_both_callback_registries() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>td{width:80px;max-width:10px}neutral-probe{display:block}</style>\
             <table id=t><tr><td><neutral-probe></neutral-probe></td></tr></table>", 400.0);
        let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
        for trait_callback in [false, true] {
            let run = |old| {
                let mut engine = LayoutEngine::new();
                let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                if trait_callback {
                    engine.component_registry.register_component("neutral-probe", Probe(calls.clone()));
                } else {
                    let probe = Probe(calls.clone());
                    engine.component_registry.register("neutral-probe",
                        std::sync::Arc::new(move |node, width| probe.measure(node, width)),
                        std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                }
                let result = reference(old, || intrinsic_max_content_width(&engine, table, 16.0, 16.0).to_bits());
                let calls = calls.lock().unwrap().clone();
                (result, calls)
            };
            let actual = run(false);
            let expected = run(true);
            assert!(!actual.1.is_empty(), "exercise actual intrinsic callbacks");
            assert_eq!(actual, expected, "trait={trait_callback}");
            assert_eq!(actual.0.1, 2, "callback engines keep both resolutions");
        }
    }

    #[test]
    fn table_max_cell_box_retention_resize_mutation_borders_spans_pixels_are_exact() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                for scale in [1.0, 2.0] {
                    let source = format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}\
                        table{{width:max-content;border-collapse:{collapse};border-spacing:3px}}\
                        td{{width:70px;min-width:1em;max-width:110px;padding:3%;border:3px solid #235;\
                        box-sizing:{sizing}}}</style><table id=t><caption>caption words</caption>\
                        <tr><td id=cell rowspan=2>wrapping words</td><td>second words</td></tr>\
                        <tr><td>tail words</td></tr><tr><td colspan=2>spanning words</td></tr></table>");
                    let run = |old| reference(old, || {
                        let mut renderer = crate::Renderer::from_font_system(
                            crate::layout::inline_layout::cache_test_font_system(false));
                        let mut doc = renderer.load_html_vp(&source, 400.0, 240.0);
                        let mut results = Vec::new();
                        for (pass, width) in [400.0, 180.0, 320.0].into_iter().enumerate() {
                            if pass > 0 {
                                let id = doc.get_element_by_id("cell").unwrap();
                                doc.set_text_content(id, if pass == 1 { "new longer cell words" } else { "short" });
                                doc.set_attribute(id, "style", if pass == 1 {
                                    "width:100px;min-width:2em;max-width:60px;font-size:21px;border:7px solid;padding:5%"
                                } else { "width:30%;font-size:13px;padding:2em;border:1px solid" });
                            }
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 240.0;
                            engine.scale = scale;
                            engine.layout(&mut doc, width);
                            // Exercise and observe the exact maximum intrinsic path
                            // in every resized/mutated border environment as well.
                            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                            let maximum = intrinsic_max_content_width(engine, table, 16.0, 16.0).to_bits();
                            let mut state = Vec::new();
                            snapshot(&doc.root, &mut state);
                            let mut pixels = tiny_skia::Pixmap::new(
                                (width * scale) as u32, (240.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut doc, &mut pixels, scale);
                            results.push((maximum, state, pixels.data().to_vec()));
                        }
                        results
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert!(actual.1 < expected.1, "strict resolver reduction {collapse}/{sizing}/{scale}");
                    for (pass, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                        assert_eq!(actual.0, expected.0);
                        assert_eq!(actual.1, expected.1);
                        assert!(actual.2 == expected.2, "{collapse}/{sizing}/DPR={scale}/pass={pass}, first pixel {:?}",
                            actual.2.chunks_exact(4).zip(expected.2.chunks_exact(4))
                                .enumerate().find(|(_, (a, b))| a != b));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod fixed_track_floor_tests {
    use super::*;

    fn width(doc: &Document, id: &str) -> f32 {
        crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect.w
    }
    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        let mut layout = node.layout.clone();
        layout.inline_input_key = 0;
        out.push(format!("{}:{}:{layout:?}", node.node_id, node.tag));
        for child in &node.children { geometry(child, out); }
    }

    #[test]
    fn table_fixed_track_floor_preserves_selected_lengths_caption_and_auto() {
        for (columns, caption, spacing, expected) in [
            ("<col style='width:240px'><col style='width:160px'>", "", 0, 400.0_f32),
            ("<col style='width:240px'><col style='width:160px'>", "", 6, 418.0),
            ("<col style='width:40px'><col style='width:60px'>",
                "<caption style='width:360px;height:10px'></caption>", 0, 360.0),
        ] {
            let source = format!("<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;border-spacing:{spacing}px}}td{{padding:0;height:10px}}</style><table id=t>{caption}{columns}<tr><td></td><td></td></tr><tr><td colspan=2 style='width:900px'></td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&source, 800.0);
            for viewport in [800.0, 350.0, 900.0] {
                renderer.layout_engine().layout_no_cascade(&mut doc, viewport);
                assert_eq!(width(&doc, "t").to_bits(), expected.to_bits());
            }
        }
        // This correction deliberately does not change the existing indefinite
        // fixed/auto-width mode or automatic table layout.
        for mode in ["fixed", "auto"] {
            let source = format!("<style>table{{table-layout:{mode};width:auto;border-spacing:0}}td{{padding:0}}</style><table id=t><tr><td> </td></tr><tr><td style='width:900px'></td></tr></table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&source, 800.0);
            assert!(width(&doc, "t") >= 900.0, "{mode}: preserve indefinite cell sizing");
        }
    }

    #[test]
    fn table_fixed_track_floor_ignores_overridden_and_later_requests_exact_pixels() {
        for collapse in ["separate", "collapse"] {
            for direction in ["ltr", "rtl"] {
                for scale in [1.0, 2.0] {
                    let run = |ignored_width: f32| {
                        let source = format!("<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;border-spacing:3px;border-collapse:{collapse};direction:{direction}}}td{{padding:0;height:20px;border:2px solid #235;background:#9cd}}</style><table id=t><col style='width:60px'><col style='width:80px'><tr><td id=a style='width:{ignored_width}px'></td><td id=b></td></tr><tr><td id=later colspan=2 style='width:{ignored_width}px'></td></tr></table>");
                        let mut renderer = crate::Renderer::from_font_system(
                            crate::layout::inline_layout::cache_test_font_system(false));
                        let mut doc = renderer.load_html_vp(&source, 400.0, 160.0);
                        let mut results = Vec::new();
                        for (pass, viewport) in [400.0, 180.0, 500.0].into_iter().enumerate() {
                            if pass > 0 {
                                for name in ["a", "later"] {
                                    let id = doc.get_element_by_id(name).unwrap();
                                    doc.set_attribute(id, "style", &format!("width:{}px", ignored_width * (pass + 1) as f32));
                                }
                            }
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 160.0;
                            engine.scale = scale;
                            engine.layout(&mut doc, viewport);
                            assert_eq!(width(&doc, "t").to_bits(), 300.0_f32.to_bits());
                            let mut state = Vec::new();
                            geometry(&doc.root, &mut state);
                            let mut pixels = tiny_skia::Pixmap::new(
                                (viewport * scale) as u32, (160.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut doc, &mut pixels, scale);
                            results.push((state, pixels.data().to_vec()));
                        }
                        results
                    };
                    let actual = run(900.0);
                    let control = run(0.0);
                    for (pass, (actual, control)) in actual.iter().zip(&control).enumerate() {
                        assert_eq!(actual.0.len(), control.0.len());
                        for (index, (a, b)) in actual.0.iter().zip(&control.0).enumerate() {
                            if a != b {
                                let common = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
                                let a: String = a.chars().skip(common.saturating_sub(80)).take(240).collect();
                                let b: String = b.chars().skip(common.saturating_sub(80)).take(240).collect();
                                panic!("{collapse}/{direction}/DPR={scale}/pass={pass}: node={index}, actual={a:?}, control={b:?}");
                            }
                        }
                        assert!(actual.1 == control.1, "{collapse}/{direction}/DPR={scale}/pass={pass}: first pixel {:?}",
                            actual.1.chunks_exact(4).zip(control.1.chunks_exact(4))
                                .enumerate().find(|(_, (a, b))| a != b));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod fixed_prepass_bypass_tests {
    use super::*;
    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // Distribution/min/max/weight/fixed-box entries, origin measurements.
        static WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(|flag| flag.get()) }
    pub(super) fn with_reference<R>(old: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(old)), WORK.with(|work| work.replace([0; 2])));
        let result = run();
        (result, WORK.with(|work| work.get()))
    }
    pub(super) fn record_buffers(cols: usize, fixed: bool) {
        WORK.with(|work| { let mut value = work.get(); value[0] += cols * (4 + usize::from(fixed)); work.set(value); });
    }
    pub(super) fn record_origin() {
        WORK.with(|work| { let mut value = work.get(); value[1] += 1; work.set(value); });
    }
    fn snapshot(node: &WebCore, out: &mut Vec<String>) {
        let mut layout = node.layout.clone();
        layout.inline_input_key = 0;
        out.push(format!("{}:{}:{:?}:{layout:?}", node.node_id, node.tag, node.style));
        for child in &node.children { snapshot(child, out); }
    }
    fn parity(actual: &[String], expected: &[String], context: &str) {
        assert_eq!(actual.len(), expected.len(), "{context}: node count");
        for (index, (a, b)) in actual.iter().zip(expected).enumerate() {
            if a != b {
                let common = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
                let a: String = a.chars().skip(common.saturating_sub(80)).take(240).collect();
                let b: String = b.chars().skip(common.saturating_sub(80)).take(240).collect();
                panic!("{context}: node={index} character={common}, actual={a:?}, old={b:?}");
            }
        }
    }
    struct Probe(std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>>);
    impl Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) {
            let mut calls = self.0.lock().unwrap();
            calls.push((node.node_id, width.to_bits()));
            (31.0 + calls.len() as f32, 17.0)
        }
    }
    impl Component for Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) { Probe::measure(self, node, width) }
        fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
            _: f32, _: f32, _: f32, _: f32, _: f32) {}
    }
    fn measure(source: &str, old: bool, callback: Option<bool>)
        -> ((Vec<String>, [usize; 2], Vec<(u32, u32)>), [usize; 2])
    {
        // Parsing/style preparation are outside the measured interval.
        let mut doc = crate::parse_html(source);
        let mut engine = LayoutEngine::new();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        if let Some(trait_callback) = callback {
            if trait_callback {
                engine.component_registry.register_component("neutral-probe", Probe(calls.clone()));
            } else {
                let probe = Probe(calls.clone());
                engine.component_registry.register("neutral-probe",
                    std::sync::Arc::new(move |node, width| probe.measure(node, width)),
                    std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            }
        }
        doc.update_computed_style(&mut engine);
        let id = doc.get_element_by_id("t").unwrap();
        let table = doc.get_box_by_id_mut(id).unwrap();
        let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
        with_reference(old, || {
            super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.set(0));
            super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.set(0));
            layout_table(&engine, table, &rb, &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0));
            let evaluations = [super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.get()),
                super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.get())];
            let mut state = Vec::new();
            snapshot(table, &mut state);
            let calls = calls.lock().unwrap().clone();
            (state, evaluations, calls)
        })
    }
    #[test]
    fn table_fixed_prepass_bypass_removes_buffers_and_descendant_measurements() {
        let rows = "<tr><td><div><span>first nested words</span></div></td><td><div><span>second nested words</span></div></td></tr>".repeat(32);
        let source = format!("<style>table{{table-layout:fixed;width:300px;border-spacing:0}}td{{padding:0}}</style><table id=t>{rows}</table>");
        let (actual, work) = measure(&source, false, None);
        let (expected, old_work) = measure(&source, true, None);
        parity(&actual.0, &expected.0, "definite fixed table");
        assert_eq!(work, [0, 0], "no generic track buffers or origin queries");
        assert_eq!(old_work, [10, 64]);
        assert!(actual.1[0] < expected.1[0], "real descendant minimum evaluations: {:?} vs {:?}", actual.1, expected.1);
        assert_eq!(actual.1[1], expected.1[1]);
    }
    #[test]
    fn table_fixed_prepass_bypass_keeps_callback_and_indefinite_fallbacks() {
        let source = "<style>table{table-layout:fixed;width:300px;border-spacing:0}td{padding:0}neutral-probe{display:block}</style><table id=t><tr><td><neutral-probe></neutral-probe></td></tr></table>";
        for callback in [false, true] {
            let (actual, work) = measure(source, false, Some(callback));
            let (expected, old_work) = measure(source, true, Some(callback));
            parity(&actual.0, &expected.0, "registered component");
            assert_eq!(actual.1, expected.1);
            assert_eq!(actual.2, expected.2);
            assert!(!actual.2.is_empty());
            assert_eq!(work, old_work);
            assert!(work[0] > 0 && work[1] > 0);
        }
        for style in ["table-layout:auto;width:300px", "table-layout:fixed;width:auto",
            "table-layout:fixed;width:max-content"] {
            let source = format!("<style>table{{{style};border-spacing:0}}td{{padding:0}}</style><table id=t><tr><td>neutral words</td></tr></table>");
            let (actual, work) = measure(&source, false, None);
            let (expected, old_work) = measure(&source, true, None);
            parity(&actual.0, &expected.0, style);
            assert_eq!(actual.1, expected.1);
            assert_eq!(work, old_work);
            assert!(work[1] > 0);
        }
        let source = "<style>table{table-layout:fixed;width:300px;min-width:min-content;max-width:max-content;border-spacing:0}td{padding:0}</style><table id=t><tr><td>unbreakablelongword and other words</td></tr></table>";
        // Intrinsic table bounds are resolved by layout_box's outer width
        // clamp, not layout_table's deliberately definite-only inner clamp.
        let full_layout = |old| with_reference(old, || {
            let mut doc = crate::parse_html(source);
            let mut engine = LayoutEngine::new();
            super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.set(0));
            super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.set(0));
            engine.layout(&mut doc, 800.0);
            let evaluations = [super::super::MIN_CONTENT_EVALUATIONS.with(|n| n.get()),
                super::super::MAX_CONTENT_EVALUATIONS.with(|n| n.get())];
            let mut state = Vec::new();
            snapshot(&doc.root, &mut state);
            (state, evaluations)
        });
        let (actual, work) = full_layout(false);
        let (expected, old_work) = full_layout(true);
        parity(&actual.0, &expected.0, "intrinsic table bounds remain canonical");
        assert_eq!(work, [0, 0]);
        assert!(old_work[1] > 0);
        assert!(actual.1[0] > 0 && actual.1[1] > 0,
            "the required table min/max intrinsic queries are not bypassed: actual={:?}, old={:?}", actual.1, expected.1);
        assert!(expected.1[0] > 0 && expected.1[1] > 0,
            "the reference must exercise both outer intrinsic constraints: {:?}", expected.1);
    }
    #[test]
    fn table_fixed_prepass_bypass_resize_mutation_caption_borders_pixels_match_old() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                for scale in [1.0, 2.0] {
                    let source = format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}table{{table-layout:fixed;width:75%;min-width:180px;max-width:420px;border-collapse:{collapse};border-spacing:3px}}td{{box-sizing:{sizing};padding:4%;border:3px solid #235;height:20px}}</style><table id=t><caption id=caption style='width:260px'>caption words</caption><col style='width:40px'><col><col style='width:80px'><tr><td id=cell colspan=2 style='width:70px'>first words</td><td>tail words</td></tr><tr><td rowspan=2>rowspan words</td><td>second words</td><td>other words</td></tr><tr><td colspan=2>last words</td></tr></table>");
                    let run = |old| with_reference(old, || {
                        let mut renderer = crate::Renderer::from_font_system(
                            crate::layout::inline_layout::cache_test_font_system(false));
                        let mut doc = renderer.load_html_vp(&source, 400.0, 240.0);
                        let mut results = Vec::new();
                        for (pass, viewport) in [400.0, 180.0, 640.0].into_iter().enumerate() {
                            if pass > 0 {
                                let id = doc.get_element_by_id("cell").unwrap();
                                doc.set_text_content(id, if pass == 1 { "longer replacement words" } else { "short" });
                                doc.set_attribute(id, "style", if pass == 1 {
                                    "width:90px;font-size:21px;padding:7%;border:7px solid"
                                } else { "width:calc(20px + 50%);padding:2em;border:1px solid" });
                                let id = doc.get_element_by_id("caption").unwrap();
                                doc.set_attribute(id, "style", if pass == 1 { "width:310px" } else { "width:100px" });
                            }
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 240.0;
                            engine.scale = scale;
                            engine.layout(&mut doc, viewport);
                            let mut state = Vec::new();
                            snapshot(&doc.root, &mut state);
                            let mut pixels = tiny_skia::Pixmap::new((viewport * scale) as u32,
                                (240.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut doc, &mut pixels, scale);
                            results.push((state, pixels.data().to_vec()));
                        }
                        results
                    });
                    let (actual, work) = run(false);
                    let (expected, old_work) = run(true);
                    assert!(work[0] < old_work[0] && work[1] < old_work[1]);
                    for (pass, (a, b)) in actual.iter().zip(&expected).enumerate() {
                        parity(&a.0, &b.0, &format!("{collapse}/{sizing}/DPR={scale}/pass={pass}"));
                        assert!(a.1 == b.1, "{collapse}/{sizing}/DPR={scale}/pass={pass}: first pixel {:?}",
                            a.1.chunks_exact(4).zip(b.1.chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b));
                    }
                }
            }
        }
    }
}

/// Get a reference to a row box given a RowRef.
fn row_ref<'a>(table: &'a WebCore, rr: &RowRef) -> &'a WebCore {
    match rr.grandchild_idx {
        None => &table.children[rr.child_idx],
        Some(j) => &table.children[rr.child_idx].children[j],
    }
}
fn row_ref_mut<'a>(table: &'a mut WebCore, rr: &RowRef) -> &'a mut WebCore {
    match rr.grandchild_idx {
        None => &mut table.children[rr.child_idx],
        Some(j) => &mut table.children[rr.child_idx].children[j],
    }
}

#[cfg(test)]
mod no_colspan_minimum_tests {
    use super::*;

    thread_local! {
        static BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // [maximum cell queries, track entries, weight entries, proof slots].
        static WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    }
    pub(super) fn baseline_enabled() -> bool { BASELINE.with(|flag| flag.get()) }
    pub(super) fn record(index: usize, amount: usize) {
        if ACTIVE.with(|flag| flag.get()) {
            WORK.with(|work| { let mut value = work.get(); value[index] += amount; work.set(value); });
        }
    }
    struct Scope(bool, bool);
    impl Scope {
        fn enter(old: bool) -> Self {
            WORK.with(|work| work.set([0; 4]));
            Self(BASELINE.with(|flag| flag.replace(old)), ACTIVE.with(|flag| flag.replace(true)))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0));
            ACTIVE.with(|flag| flag.set(self.1));
        }
    }

    fn query(engine: &LayoutEngine, table: &WebCore, old: bool, maximum: bool) -> (u32, [usize; 4]) {
        let _scope = Scope::enter(old);
        let width = intrinsic_content_width(engine, table, 18.0, 16.0, maximum);
        (width.to_bits(), WORK.with(|work| work.get()))
    }

    #[test]
    fn table_no_colspan_minimum_elides_unused_queries_and_arrays_with_exact_widths() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        let rows: String = (0..24).map(|i| format!(
            "<tr><td>cell{i} several words</td><td><b>other{i} nested words</b></td></tr>"
        )).collect();
        for collapse in ["separate", "collapse"] {
            let source = format!("<style>body{{font:18px/24px 'Rune Cache Fixture'}}\
                table{{border-collapse:{collapse};border-spacing:3px}}td{{padding:2px;border:2px solid black}}</style>\
                <table id=t><colgroup><col style='width:7px'><col></colgroup>{rows}</table>");
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let doc = renderer.load_html_vp(&source, 320.0, 200.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let engine = renderer.layout_engine();
            let expected = query(engine, table, true, false);
            let expected_fonts = crate::layout::inline_layout::font_paint_cache_scope(
                unsafe { &*engine.font_system.unwrap() });
            let actual = query(engine, table, false, false);
            assert_eq!(crate::layout::inline_layout::font_paint_cache_scope(
                unsafe { &*engine.font_system.unwrap() }), expected_fonts,
                "canonical font resources/environment preserved");
            assert_eq!(actual.0, expected.0, "minimum {collapse}");
            assert_eq!(expected.1[0], 48, "old minimum measures all unused maxima");
            assert_eq!(&actual.1[..3], &[0, 0, 0]);
            assert_eq!(actual.1[3], 48, "one bounded actual-grid proof");
            assert_eq!(&expected.1[1..], &[2, 2, 0]);
            let expected = query(engine, table, true, true);
            let actual = query(engine, table, false, true);
            assert_eq!(actual, expected, "maximum-only path unchanged");
            assert_eq!(actual.1[0], 48);
            assert_eq!(actual.1[3], 0);
        }
    }

    #[test]
    fn table_no_colspan_minimum_uses_actual_grid_and_fresh_span_mutations() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>td{padding:3%;border:1px solid black}</style><table id=t>\
            <caption>caption words</caption><tr><td id=cell rowspan=2>first words</td><td>second</td></tr>\
            <tr><td>third</td></tr></table>", 320.0);
        let source = crate::dom::query_selector(&doc.root, "#t").unwrap();
        let engine = LayoutEngine::new();
        for (span, hidden) in [("1", false), ("0", false), ("bad", false), ("2", false),
            ("3", false), ("2", true), ("1", false)] {
            let mut table = source.clone();
            let cell = crate::dom::query_selector_mut(&mut table, "#cell").unwrap();
            cell.attributes.insert("colspan", span);
            if hidden { std::sync::Arc::make_mut(&mut cell.style).display = Display::None; }
            let mut rows = Vec::new();
            let refs = collect_rows(&table, &mut Vec::new(), &mut Vec::new(), &mut rows);
            let grid = build_cell_grid(&table, &refs, &rows);
            let has_span = grid.iter().flatten().any(|slot| slot.box_path.is_some() && slot.colspan != 1);
            let expected = query(&engine, &table, true, false);
            let actual = query(&engine, &table, false, false);
            assert_eq!(actual.0, expected.0, "span={span} hidden={hidden}");
            if has_span {
                assert_eq!(&actual.1[..3], &expected.1[..3], "canonical span fallback");
            } else {
                assert_eq!(&actual.1[..3], &[0, 0, 0]);
                assert!(expected.1[0] > 0);
            }
            if hidden { assert!(!has_span, "hidden authored colspan is absent from the actual grid"); }
        }
    }

    struct Probe(std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>>);
    impl Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) {
            let mut calls = self.0.lock().unwrap();
            calls.push((node.node_id, width.to_bits()));
            (20.0 + calls.len() as f32, 18.0)
        }
    }
    impl crate::types::Component for Probe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) { Probe::measure(self, node, width) }
        fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
            _: f32, _: f32, _: f32, _: f32, _: f32) {}
    }

    #[test]
    fn table_no_colspan_minimum_preserves_both_callback_registries_and_query_order() {
        let mut table = WebCore::new("table");
        std::sync::Arc::make_mut(&mut table.style).display = Display::Table;
        let mut row = WebCore::new("tr");
        std::sync::Arc::make_mut(&mut row.style).display = Display::TableRow;
        let mut cell = WebCore::new("td");
        std::sync::Arc::make_mut(&mut cell.style).display = Display::TableCell;
        let mut probe = WebCore::new("neutral-probe");
        probe.node_id = 123;
        std::sync::Arc::make_mut(&mut probe.style).display = Display::Block;
        cell.children.push(probe);
        row.children.push(cell);
        table.children.push(row);
        for trait_callback in [false, true] {
            let run = |old| {
                let mut engine = LayoutEngine::new();
                let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                if trait_callback {
                    engine.component_registry.register_component("neutral-probe", Probe(calls.clone()));
                } else {
                    let probe = Probe(calls.clone());
                    engine.component_registry.register("neutral-probe",
                        std::sync::Arc::new(move |node, width| probe.measure(node, width)),
                        std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                }
                let measured = query(&engine, &table, old, false);
                let observations = calls.lock().unwrap().clone();
                (measured, observations)
            };
            let expected = run(true);
            let actual = run(false);
            assert!(!expected.1.is_empty(), "real component callbacks must execute");
            assert_eq!(actual, expected);
            assert_eq!(actual.0.1[0], 1, "retain the maximum query and its callback effects");
            assert_eq!(actual.0.1[3], 0, "callback fallback does not scan for elision");
        }
    }

    fn compare_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id),
            (&expected.tag, &expected.text, expected.node_id));
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "all retained layout fields for {} #{}", actual.tag, actual.node_id);
        assert_eq!((actual.cascade_dirty, actual.has_dirty_descendant, actual.has_dirty_layout_descendant),
            (expected.cascade_dirty, expected.has_dirty_descendant, expected.has_dirty_layout_descendant));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare_tree(actual, expected); }
    }

    #[test]
    fn table_no_colspan_minimum_matches_cold_layout_pixels_resize_nested_captions_and_borders() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        for collapse in ["separate", "collapse"] {
            for direction in ["ltr", "rtl"] {
                let source = format!("<style>body{{margin:0;font:18px/24px 'Rune Cache Fixture'}}\
                    table{{width:min-content;border-collapse:{collapse};border-spacing:3px;direction:{direction}}}\
                    td{{padding:2px;border:2px solid black}}caption{{font-size:16px}}\
                    </style><table><caption style='caption-side:top'>neutral caption</caption>\
                    <colgroup><col style='width:8px'><col></colgroup>\
                    <thead><tr><td>heading words</td><td>second heading</td></tr></thead>\
                    <tbody><tr><td rowspan=2 style='min-width:1em;padding:3%'>row span words</td>\
                    <td><table><caption style='caption-side:inline-start'>side words</caption>\
                    <tr><td>nested text</td><td>other words</td></tr></table></td></tr>\
                    <tr><td>tail אבג words</td></tr></tbody></table>");
                for scale in [1.0, 2.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    let seed = renderer.load_html_vp(&source, 320.0, 200.0);
                    let mut prime_doc = seed.clone();
                    let mut prime = tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.render(&mut prime_doc, &mut prime, scale);
                    let mut run = |old| {
                        let _scope = Scope::enter(old);
                        let mut snapshots = Vec::new();
                        for width in [320.0, 96.0, 180.0, 320.0] {
                            let mut doc = seed.clone();
                            fn cold(node: &mut WebCore) {
                                node.layout = LayoutBox::default();
                                node.layout.layout_dirty = true;
                                node.layout.intrinsic_dirty = true;
                                node.has_dirty_layout_descendant = true;
                                for child in &mut node.children { cold(child); }
                            }
                            cold(&mut doc.root);
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 200.0;
                            engine.scale = scale;
                            engine.layout_no_cascade(&mut doc, width);
                            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut doc, &mut pixels, scale);
                            snapshots.push((doc.root, pixels.data().to_vec()));
                        }
                        (snapshots, WORK.with(|work| work.get()))
                    };
                    let (expected, old_work) = run(true);
                    let (actual, work) = run(false);
                    assert!(old_work[0] > work[0], "real cold layouts must elide maximum queries: {work:?} vs {old_work:?}");
                    assert!(old_work[1] > work[1] && old_work[2] > work[2]);
                    assert!(work[3] > 0);
                    for (actual, expected) in actual.iter().zip(&expected) {
                        compare_tree(&actual.0, &expected.0);
                        assert_eq!(actual.1, expected.1, "DPR={scale}, direction={direction}, borders={collapse}");
                    }
                }
            }
        }
    }
}

// ─── Main table layout ────────────────────────────────────────────────────────

#[cfg(test)]
mod column_measurement_reuse_tests {
    use super::*;

    thread_local! {
        static REPEAT_COLUMN_MEASUREMENTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn column_measurement_reference<R>(repeat: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { REPEAT_COLUMN_MEASUREMENTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(REPEAT_COLUMN_MEASUREMENTS.with(|flag| flag.replace(repeat)));
        run()
    }

    pub(super) fn repeat_column_measurements() -> bool {
        REPEAT_COLUMN_MEASUREMENTS.with(|flag| flag.get())
    }

    fn height_scan_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { TABLE_SCAN_INELIGIBLE_HEIGHTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(TABLE_SCAN_INELIGIBLE_HEIGHTS.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn table_height_precondition_elides_cold_auto_cell_descendant_scans() {
        let rows = "<tr><td><span><i>cell text</i></span></td></tr>".repeat(24);
        let source = format!("<style>td{{padding:3px;border:1px solid}}</style><table>{rows}</table>");
        let run = |reference| height_scan_reference(reference, || {
            let mut doc = crate::parse_html(&source);
            let mut engine = LayoutEngine::new();
            TABLE_PERCENTAGE_HEIGHT_VISITS.with(|visits| visits.set(0));
            engine.layout(&mut doc, 500.0);
            let mut snapshot = Vec::new();
            geometry(&doc.root, &mut snapshot);
            (snapshot, TABLE_PERCENTAGE_HEIGHT_VISITS.with(|visits| visits.get()))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 0);
        assert_eq!(expected.1, 72);
    }

    #[test]
    fn table_height_precondition_preserves_exact_percentage_and_auto_eligibility() {
        for table_height in ["auto", "100px", "100%"] {
            for cell_height in ["auto", "40px", "25%"] {
                let source = format!("<style>table{{height:{table_height}}}td{{height:{cell_height}}}\
                    #child{{height:50%}}</style><table id=t><tr><td id=cell>\
                    <span style='display:contents'><span><i id=child></i></span></span></td></tr></table>");
                let doc = crate::parse_html(&source);
                let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                let cell = crate::dom::query_selector(&doc.root, "#cell").unwrap();
                let run = |reference| height_scan_reference(reference, || {
                    TABLE_PERCENTAGE_HEIGHT_VISITS.with(|visits| visits.set(0));
                    (cell_needs_allocated_height(table, cell),
                        TABLE_PERCENTAGE_HEIGHT_VISITS.with(|visits| visits.get()))
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0, "{table_height}/{cell_height}");
                if table_height == "auto" && cell_height != "40px" {
                    assert_eq!(actual.1, 0);
                    assert!(expected.1 > 0);
                } else { assert_eq!(actual.1, expected.1); }
            }
        }
    }

    #[test]
    fn table_height_precondition_preserves_resize_height_mutation_and_span_geometry() {
        for collapse in ["separate", "collapse"] {
            let source = format!("<style>body{{margin:0}}table{{border-collapse:{collapse};\
                border-spacing:3px}}td{{padding:4px;border:2px solid;vertical-align:middle}}\
                #child{{height:50%;min-height:20%;width:40px}}</style><table id=t>\
                <caption>caption text</caption><tr><td id=cell rowspan=2><span style='display:contents'>\
                <span><i id=child style='display:inline-block'></i></span></span></td>\
                <td>wrapping cell words</td></tr><tr><td>second row</td></tr>\
                <tr><td colspan=2>last spanning row</td></tr></table>");
            let run = |reference| height_scan_reference(reference, || {
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                let mut snapshots = Vec::new();
                for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                    if pass > 0 {
                        let table = frame.doc.get_element_by_id("t").unwrap();
                        let cell = frame.doc.get_element_by_id("cell").unwrap();
                        frame.doc.set_attribute(table, "style", match pass {
                            1 => "height:180px", 2 => "height:auto", _ => "height:100%",
                        });
                        frame.doc.set_attribute(cell, "style", match pass {
                            1 => "height:25%", 2 => "height:90px;font-size:23px", _ => "height:auto",
                        });
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    frame.update_frame();
                    let mut snapshot = Vec::new();
                    geometry(&frame.doc.root, &mut snapshot);
                    snapshots.push(snapshot);
                }
                snapshots
            });
            assert_eq!(run(false), run(true), "{collapse}");
        }
    }

    fn box_setup_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { TABLE_REPEAT_CELL_BOX_SETUP.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(TABLE_REPEAT_CELL_BOX_SETUP.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn table_intrinsic_minimum_reuses_specified_cell_setup_with_collapsed_border_parity() {
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                let source = format!("<style>table{{border-collapse:{collapse};border-spacing:3px}}\
                    td{{width:80px;min-width:2em;padding:5%;border:3px solid;box-sizing:{sizing}}}\
                    </style><table id=table><tr><td id=cell><img width=40 height=20></td>\
                    <td rowspan=2><img width=60 height=20></td></tr><tr>\
                    <td><img width=50 height=20></td></tr></table>");
                let mut doc = crate::parse_html(&source);
                let mut engine = LayoutEngine::new();
                for pass in 0..3 {
                    if pass > 0 {
                        let id = doc.get_element_by_id("cell").unwrap();
                        doc.set_attribute(id, "style", if pass == 1 {
                            "width:120px;font-size:24px;border:7px solid;padding:2em"
                        } else { "width:30%;padding:9%;border:1px solid" });
                        doc.update_computed_style(&mut engine);
                    }
                    let table = crate::dom::query_selector(&doc.root, "#table").unwrap();
                    let run = |legacy| box_setup_reference(legacy, || {
                        TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
                        let width = intrinsic_min_content_width(&engine, table, 16.0, 16.0);
                        (width, TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get()))
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert_eq!(actual.0.to_bits(), expected.0.to_bits(), "{collapse}/{sizing}/{pass}");
                    assert_eq!(actual.1, 3);
                    assert_eq!(expected.1, if pass == 2 { 5 } else { 6 });
                }
            }
        }
    }

    #[test]
    fn table_retained_cell_box_halves_identical_setup_without_reusing_width_inputs() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>td{width:80px;min-width:2em;padding:5%;border:2px solid black;box-sizing:border-box}</style>\
             <table><tr><td id=cell><img width=40 height=20></td></tr></table>", 400.0);
        let cell = crate::dom::query_selector(&doc.root, "#cell").unwrap();
        let engine = LayoutEngine::new();
        let run = |legacy| box_setup_reference(legacy, || {
            TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
            let mut results = Vec::new();
            for font in [12.0, 20.0] {
                for width in [160.0, 320.0, 640.0] {
                    let (minimum, rb) = cell_min_content_outer_width_and_box(
                        &engine, cell, font, width, 16.0);
                    let rb = retained_cell_box(rb, || resolve_cell_box(&engine, cell, font, width, 16.0));
                    results.push((minimum, rb.h_space(), rb.inner_h_space(), rb.content_width));
                }
            }
            (results, TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get()))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 6);
        assert_eq!(expected.1, 12);
        assert_ne!(actual.0[0].1, actual.0[1].1, "percentage edges must follow the width");
    }

    #[test]
    fn table_retained_cell_box_preserves_specified_cell_resize_mutation_geometry() {
        for collapse in ["separate", "collapse"] {
            let source = format!("<style>body{{margin:0}}table{{border-collapse:{collapse};border-spacing:3px}}\
                td{{width:70px;min-width:2em;padding:2%;border:3px solid black;box-sizing:border-box}}\
                </style><table><tr><td id=cell>wrapping cell words</td>\
                <td rowspan=2>row span words</td></tr><tr><td>second row</td></tr>\
                <tr><td colspan=2>spanning content</td></tr></table>");
            let run = |legacy| box_setup_reference(legacy, || {
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                let mut snapshots = Vec::new();
                let mut resolutions = 0;
                for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                    if pass > 0 {
                        let id = frame.doc.get_element_by_id("cell").unwrap();
                        frame.doc.set_attribute(id, "style", if pass == 1 {
                            "width:120px;min-width:4em;font-size:20px;padding:4%"
                        } else { "width:30%;box-sizing:content-box;padding:3%" });
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
                    frame.update_frame();
                    resolutions += TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get());
                    let mut snapshot = Vec::new();
                    geometry(&frame.doc.root, &mut snapshot);
                    snapshots.push(snapshot);
                }
                (snapshots, resolutions)
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0, expected.0, "{collapse}");
            assert!(actual.1 < expected.1, "{collapse}: {} vs {}", actual.1, expected.1);
        }
    }

    #[test]
    fn table_immutable_column_scope_reuses_queries_but_not_percentage_edges() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>td{padding:5%;border:2px solid black}</style>\
             <table><tr><td id=cell><img width=80 height=20></td></tr></table>", 400.0);
        let cell = crate::dom::query_selector(&doc.root, "#cell").unwrap();
        let engine = LayoutEngine::new();
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
        let actual;
        {
            let _scope = engine.intrinsic_measurement_memo.begin(&engine, cell);
            let first = cell_intrinsic_outer_width(&engine, cell, 16.0, 400.0, 16.0);
            let first_calls = super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get());
            assert!(first_calls > 0);
            actual = cell_intrinsic_outer_width(&engine, cell, 16.0, 200.0, 16.0);
            assert_eq!(super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()), first_calls);
            assert!(first.0 > actual.0, "percentage padding must use each walk's width");
        }
        assert!(!engine.intrinsic_measurement_memo.is_active());
        let expected = cell_intrinsic_outer_width(&engine, cell, 16.0, 200.0, 16.0);
        assert_eq!(actual, expected);
    }

    fn geometry(node: &WebCore, out: &mut Vec<(Rect, Rect, Rect, f32, Vec<(f32, f32, f32, f32)>)>) {
        out.push((node.layout.border_rect, node.layout.content_rect, node.layout.margin_rect,
            node.layout.baseline, node.layout.line_cache.iter().map(|line|
                (line.x, line.y, line.width, line.height)).collect()));
        for child in &node.children { geometry(child, out); }
    }

    #[test]
    fn table_column_reuse_preserves_cold_resize_mutation_and_collapsed_geometry() {
        for collapse in ["separate", "collapse"] {
            let source = format!("<style>body{{margin:0}}table{{border-collapse:{collapse};border-spacing:3px}}\
                td{{padding:2%;border:3px solid black}}caption{{caption-side:bottom}}\
                </style><table id=t><caption>caption words</caption><tr>\
                <td id=cell><img width=80 height=20><span>some wrapping words</span></td>\
                <td style='width:25%'><img width=40 height=20></td></tr>\
                <tr><td colspan=2>spanning words</td></tr></table>");
            let run = |disabled| column_measurement_reference(disabled, || {
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                frame.engine.intrinsic_measurement_memo.set_disabled(disabled);
                let mut snapshots = Vec::new();
                let mut maximum_calls = 0;
                for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                    if pass > 0 {
                        let id = frame.doc.get_element_by_id("cell").unwrap();
                        frame.doc.set_attribute(id, "style", if pass == 1 {
                            "min-width:120px;font-size:20px"
                        } else { "width:30%;padding:4%" });
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                    frame.update_frame();
                    maximum_calls += super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get());
                    assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                    let mut snapshot = Vec::new();
                    geometry(&frame.doc.root, &mut snapshot);
                    snapshots.push(snapshot);
                }
                (snapshots, maximum_calls)
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0, expected.0, "{collapse}");
            assert!(actual.1 < expected.1, "{collapse}: {} vs {}", actual.1, expected.1);
        }
    }
}

#[cfg(test)]
mod intrinsic_max_query_tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static LEGACY_PAIR: Cell<bool> = const { Cell::new(false) };
        static MIN_QUERIES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn legacy_pair_enabled() -> bool {
        LEGACY_PAIR.with(Cell::get)
    }

    pub(super) fn record_min_query() {
        MIN_QUERIES.with(|count| count.set(count.get() + 1));
    }

    fn with_legacy_pair<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                LEGACY_PAIR.with(|flag| flag.set(self.0));
            }
        }
        let _restore = Restore(LEGACY_PAIR.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn maximum_only_walk_skips_nested_minimum_queries_with_geometry_parity() {
        for collapse in ["separate", "collapse"] {
            for layout in ["auto", "fixed"] {
                for width in ["auto", "280px", "60%"] {
                    for writing_mode in ["horizontal-tb", "vertical-rl"] {
                        let html = format!(r#"<style>
                            body{{margin:0;writing-mode:{writing_mode}}}
                            table{{border-collapse:{collapse};border-spacing:3px;table-layout:{layout}}}
                            #t{{width:{width}}} td{{padding:2%;border:3px solid black}}
                            caption{{width:45px;height:12px;caption-side:bottom}}
                            #anonymous{{display:table}} #orphan{{display:table-cell;padding:2px}}
                            </style><table id=t><tr><td id=cell>
                            <table id=inner><caption id=caption></caption>
                            <colgroup><col style="width:25%"><col></colgroup>
                            <tbody><tr><td id=a colspan=2><img width=80 height=16></td></tr>
                            <tr><td id=b rowspan=2 style="width:30%"><img width=20 height=10></td>
                            <td><img width=40 height=12></td></tr><tr><td></td></tr></tbody>
                            </table></td></tr></table>
                            <div id=anonymous><div id=orphan><img width=32 height=8></div></div>"#);
                        let measure = |legacy| with_legacy_pair(legacy, || {
                            let mut renderer = crate::Renderer::new();
                            let doc = renderer.load_html(&html, 500.0);
                            let geometry: Vec<_> = ["t", "cell", "inner", "caption", "a", "b", "anonymous", "orphan"]
                                .into_iter().map(|id| {
                                    let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                                    (node.layout.border_rect, node.layout.content_rect)
                                }).collect();
                            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                            let font = ComputedStyle::INITIAL_FONT_SIZE_PX;
                            MIN_QUERIES.with(|count| count.set(0));
                            let maximum = intrinsic_max_content_width(renderer.layout_engine(), table, font, font);
                            let queries = MIN_QUERIES.with(Cell::get);
                            let minimum = intrinsic_min_content_width(renderer.layout_engine(), table, font, font);
                            (geometry, minimum, maximum, queries)
                        });
                        let legacy = measure(true);
                        let optimized = measure(false);
                        let case = format!("{collapse}/{layout}/{width}/{writing_mode}");
                        assert_eq!(optimized.0, legacy.0, "geometry: {case}");
                        assert_eq!(optimized.1, legacy.1, "minimum: {case}");
                        assert_eq!(optimized.2, legacy.2, "maximum: {case}");
                        assert!(legacy.3 > 0, "legacy must measure nested minima: {case}");
                        assert_eq!(optimized.3, 0, "maximum-only nested walk: {case}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod caption_intrinsic_width_tests {
    use super::{intrinsic_max_content_width, intrinsic_min_content_width};

    const CAPTION: &str = "An overhead picture of Talladega Superspeedway. The track was built using the remains of the defunct Anniston Air Force Base.";

    #[test]
    fn empty_table_keeps_caption_intrinsics_and_layout() {
        for collapse in ["separate", "collapse"] {
            for side in ["top", "bottom"] {
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html(&format!(
                    "<style>body{{margin:0}}table{{border-collapse:{collapse};border-spacing:20px}}\
                    caption{{width:80px;height:24px;caption-side:{side};padding:0}}\
                    </style><table id=t><caption id=c>Caption</caption></table>"), 500.0);
                for width in [500.0, 300.0, 500.0] {
                    renderer.layout_engine().layout(&mut doc, width);
                    let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                    let caption = crate::dom::query_selector(&doc.root, "#c").unwrap();
                    assert_eq!(table.layout.border_rect.w, 80.0, "{collapse}/{side}");
                    assert_eq!(table.layout.border_rect.h, 24.0, "{collapse}/{side}");
                    assert_eq!(caption.layout.border_rect.w, 80.0);
                    assert_eq!(caption.layout.border_rect.h, 24.0);
                    assert_eq!(caption.layout.border_rect.y, table.layout.border_rect.y);
                    let engine = renderer.layout_engine();
                    let initial_font = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
                    assert_eq!(intrinsic_min_content_width(engine, table, initial_font, initial_font), 80.0);
                    assert_eq!(intrinsic_max_content_width(engine, table, initial_font, initial_font), 80.0);
                }
            }
        }
    }

    #[test]
    fn streamed_caption_is_laid_out_before_cells_arrive() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>
            body {margin:0} table {border-spacing:0}
            caption {width:80px;height:24px;padding:0}
            td {width:120px;height:30px;padding:0}
            </style><table id=t><caption id=c>Caption</caption>"#);
        frame.update_frame();
        let table = crate::dom::query_selector(&frame.doc.root, "#t").unwrap();
        assert_eq!(table.layout.border_rect.w, 80.0);
        assert_eq!(table.layout.border_rect.h, 24.0);
        frame.feed_html_chunk(b"<tr><td>Cell</td></tr>");
        frame.update_frame();
        let table = crate::dom::query_selector(&frame.doc.root, "#t").unwrap();
        assert_eq!(table.layout.border_rect.w, 120.0);
        assert_eq!(table.layout.border_rect.h, 54.0);
        let caption = crate::dom::query_selector(&frame.doc.root, "#c").unwrap();
        assert_eq!(caption.layout.border_rect.w, 80.0);
        assert_eq!(caption.layout.border_rect.h, 24.0);
        frame.feed_html_chunk(b"<caption id=late style='width:200px;height:12px'>Later</caption></table>");
        frame.update_frame();
        let table = crate::dom::query_selector(&frame.doc.root, "#t").unwrap();
        assert_eq!(table.layout.border_rect.w, 200.0);
        assert_eq!(table.layout.border_rect.h, 66.0);
        let later = crate::dom::query_selector(&frame.doc.root, "#late").unwrap();
        assert_eq!(later.layout.border_rect.h, 12.0);
    }

    #[test]
    fn empty_table_keeps_definite_grid_sizes_without_inventing_spacing() {
        for collapse in ["separate", "collapse"] {
            let doc = crate::Renderer::new().load_html(&format!(
                "<style>table{{width:100px;height:40px;border-spacing:20px;\
                border-collapse:{collapse}}}</style><table id=t></table>"), 500.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            assert_eq!(table.layout.border_rect.w, 100.0, "{collapse}");
            assert_eq!(table.layout.border_rect.h, 40.0, "{collapse}");
        }
    }

    #[test]
    fn multiple_captions_contribute_width_and_stack_around_the_grid() {
        for cells in [false, true] {
            let row = if cells {
                "<div class=row><div id=cell class=cell>Cell</div></div>"
            } else { "" };
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&format!(
                "<style>body{{margin:0}}#t{{display:table;border-spacing:0}}\
                .cap{{display:table-caption}}#first{{width:80px;height:20px}}\
                #second{{width:160px;height:15px}}#bottom{{width:120px;height:10px;caption-side:bottom}}\
                .row{{display:table-row}}.cell{{display:table-cell;width:100px;height:30px;padding:0}}\
                </style><div id=t><div id=bottom class=cap>Bottom</div>\
                <div id=first class=cap>First</div>{row}<div id=second class=cap>Second</div></div>"), 500.0);
            for width in [500.0, 300.0, 500.0] {
                renderer.layout_engine().layout(&mut doc, width);
                let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                let first = crate::dom::query_selector(&doc.root, "#first").unwrap();
                let second = crate::dom::query_selector(&doc.root, "#second").unwrap();
                let bottom = crate::dom::query_selector(&doc.root, "#bottom").unwrap();
                let grid_height = if cells { 30.0 } else { 0.0 };
                assert_eq!(table.layout.border_rect.w, 160.0);
                assert_eq!(table.layout.border_rect.h, 45.0 + grid_height);
                assert_eq!(first.layout.border_rect.y, table.layout.border_rect.y);
                assert_eq!(second.layout.border_rect.y - first.layout.border_rect.y, 20.0);
                assert_eq!(bottom.layout.border_rect.y - first.layout.border_rect.y, 35.0 + grid_height);
            }
        }
    }

    #[test]
    fn adjoining_caption_margins_use_signed_block_margin_collapsing() {
        for side in ["top", "bottom"] {
            for (bottom_margin, top_margin, collapsed) in [
                (12, 8, 12.0), (-12, -8, -12.0), (12, -8, 4.0),
            ] {
                let doc = crate::Renderer::new().load_html(&format!(
                    "<style>body{{margin:0}}#t{{display:table;border-spacing:0}}\
                    .cap{{display:table-caption;caption-side:{side};width:100px;height:20px}}\
                    #first{{margin-bottom:{bottom_margin}px}}#second{{margin-top:{top_margin}px}}\
                    </style><div id=t><div id=first class=cap>First</div>\
                    <div id=second class=cap>Second</div></div>"), 500.0);
                let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
                let first = crate::dom::query_selector(&doc.root, "#first").unwrap();
                let second = crate::dom::query_selector(&doc.root, "#second").unwrap();
                assert_eq!(second.layout.border_rect.y - first.layout.border_rect.bottom(), collapsed,
                    "{side}/{bottom_margin}/{top_margin}");
                assert_eq!(table.layout.border_rect.h, 40.0 + collapsed);
            }
        }
    }

    #[test]
    fn floated_auto_table_figure_uses_caption_minimum_not_unwrapped_width() {
        for side in ["left", "right"] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&format!(
                "<style>body{{margin:0}}#host{{width:100%}}figure{{display:table;float:{side};\
                margin:0;border:1px solid;border-bottom:0;border-collapse:collapse;line-height:0}}\
                figure>a{{display:block}}img{{margin:3px;border:1px solid}}\
                figcaption{{display:table-caption;caption-side:bottom;padding:0 6px 6px;\
                border:1px solid;border-top:0;font-size:14px;line-height:1.4}}</style>\
                <div id=host><figure id=figure><a><img width=250 height=147></a>\
                <figcaption>{CAPTION}</figcaption></figure></div>"), 752.0);
            for (pass, width) in [752.0, 752.0, 400.0, 752.0].into_iter().enumerate() {
                if pass != 0 {
                    doc.root.layout.layout_dirty = true;
                    renderer.layout_engine().layout(&mut doc, width);
                }
                let figure = crate::dom::query_selector(&doc.root, "#figure").unwrap();
                let image = crate::dom::query_selector(&doc.root, "img").unwrap();
                assert_eq!(image.layout.content_rect.w, 250.0);
                // A collapsed 1px border contributes half on each side.
                assert_eq!(figure.layout.content_rect.w, 259.0, "float:{side} pass:{pass}");
                assert_eq!(figure.layout.border_rect.w, 260.0, "float:{side} pass:{pass}");
                let host = crate::dom::query_selector(&doc.root, "#host").unwrap().layout.content_rect;
                let edge = if side == "right" { figure.layout.border_rect.right() } else {
                    figure.layout.border_rect.x
                };
                assert_eq!(edge, if side == "right" { host.right() } else { host.x });
            }
        }
    }

    #[test]
    fn auto_table_caption_wraps_but_its_minimum_still_constrains_width() {
        for (caption_style, expected) in [("", 120.0), ("min-width:300px", 300.0)] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&format!(
                "<style>body{{margin:0}}table{{border-collapse:collapse}}td{{width:120px;padding:0}}\
                caption{{{caption_style}}}</style><table id=table><caption>{CAPTION}</caption>\
                <tr><td>Cell</td></tr></table>"), 900.0);
            for pass in 0..2 {
                if pass != 0 {
                    doc.root.layout.layout_dirty = true;
                    renderer.layout_engine().layout(&mut doc, 900.0);
                }
                let table = crate::dom::query_selector(&doc.root, "#table").unwrap();
                assert_eq!(table.layout.content_rect.w, expected, "{caption_style} pass:{pass}");
            }
        }
    }

    #[test]
    fn caption_contribution_honors_preferred_width_and_min_max_constraints() {
        for (style, expected) in [
            ("width:80px", 80.0),
            ("width:80px;min-width:120px", 120.0),
            ("width:180px;max-width:90px", 90.0),
            ("max-width:90px", 90.0),
            ("width:80px;min-width:120px;max-width:90px", 120.0),
        ] {
            let doc = crate::Renderer::new().load_html(&format!(
                "<style>body{{margin:0}}table{{border-spacing:0}}td{{width:20px;padding:0}}\
                caption{{{style}}}</style><table id=table><caption>\
                UnbreakableCaptionTextWhichMustNotForceTheTableWider\
                </caption><tr><td></td></tr></table>"), 900.0);
            let table = crate::dom::query_selector(&doc.root, "#table").unwrap();
            assert_eq!(table.layout.content_rect.w, expected, "{style}");
        }
    }
}

/// Whether the normalized table has cells that participate in border collapse.
pub(crate) fn has_table_grid_cells(table: &WebCore) -> bool {
    fn contains_cell(node: &WebCore) -> bool {
        match node.used_display() {
            Display::TableCell | Display::TableHeaderCell => true,
            Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup =>
                node.children.iter().any(contains_cell),
            _ => false,
        }
    }
    table.children.iter().any(contains_cell)
}

/// CSS table layout after anonymous-box normalization.
pub fn layout_table(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    node.layout.box_fragments.clear();
    node.layout.client_rect_publication = None;
    let containing_w = c.available_width;
    let x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let [spacing_h, spacing_v] = if node.style.border_collapse { [0.0; 2] } else {
        crate::css::table_spacing::used_pair_for_layout(&node.style, engine, font_px, root_font_px)
    };
    let collapse = node.style.border_collapse;

    let content_w = match rbox.content_width {
        Some(w) => w,
        None => (containing_w - rbox.h_space()).max(0.0),
    };
    // Apply max-width constraint
    let mut table_width = content_w;
    if !node.style.max_width.is_none() && !node.style.max_width.is_auto() {
        let max_w = engine.res_len(&node.style.max_width, font_px, containing_w, root_font_px);
        if max_w > 0.0 && table_width > max_w {
            table_width = max_w;
        }
    }
    let _query_container_scope = engine.enter_query_container(
        node,
        table_width,
        rbox.content_height,
        font_px,
        root_font_px,
    );

    // CSS table fixup: internal table boxes with invalid parents/children get
    // anonymous table/row/cell wrappers, matching the CSS table model.
    // Paragraph runs from a former formatting context do not belong to the grid.
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.inline_input_key = 0;
    fixup_table_subtree(node);

    // ── Collect rows ─────────────────────────────────────────────────────────
    let mut abs_children: Vec<usize> = Vec::new();
    let mut caption_indices = Vec::new();
    let mut col_indices: Vec<(usize, Option<usize>)> = Vec::new();
    let row_refs = collect_rows(node, &mut abs_children, &mut caption_indices, &mut col_indices);
    let num_rows = row_refs.len();

    let (grid, origin_count) = build_cell_grid_counted(node, &row_refs, &col_indices);
    let origins = TableOriginRows::new(&grid, origin_count);
    let num_cols = grid.first().map_or(0, Vec::len);
    let spacing_v = if num_cols > 0 { spacing_v } else { 0.0 };

    let collapsed_borders = (collapse && num_cols > 0).then(|| CollapsedBorderModel::new_with_origin_rows(
        engine, node, &row_refs, &grid, &col_indices, font_px, root_font_px, content_w, Some(&origins),
    ));
    let mut used_rbox = *rbox;
    if let Some(model) = &collapsed_borders {
        used_rbox.use_border_widths(model.used_table_borders, node.style.box_sizing == BoxSizing::BorderBox);
        used_rbox.padding_top = 0.0;
        used_rbox.padding_right = 0.0;
        used_rbox.padding_bottom = 0.0;
        used_rbox.padding_left = 0.0;
    }
    let rbox = &used_rbox;
    let content_w = rbox.content_width.unwrap_or((containing_w - rbox.h_space()).max(0.0));
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;
    if collapse && !node.style.width.is_auto() {
        table_width = rbox.content_width.unwrap_or(table_width);
    }

    // ── Measure the minimum table width before distributing columns ──────────
    // Keep descendant measurements memoized until the single origin sizing
    // walk has finished; caption/cell layout will then mutate geometry.
    let column_measurements = (num_cols > 0 && !node.style.table_layout_fixed)
        .then(|| engine.intrinsic_measurement_memo.begin(engine, node));
    let fixed_track_floor = node.style.table_layout_fixed
        && rbox.content_width.is_some()
        && !node.style.width.is_auto()
        && !matches!(node.style.width.intrinsic(), Some(CssLength::MaxContent));
    // Only selected fixed requests survive into width distribution. Keep host
    // measurements on the canonical path, including unrelated registrations.
    let bypass_fixed_prepass = fixed_track_floor
        && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let bypass_fixed_prepass = bypass_fixed_prepass && !fixed_prepass_bypass_tests::reference_enabled();
    let mut distribution = if bypass_fixed_prepass { Vec::new() } else {
        #[cfg(test)]
        fixed_prepass_bypass_tests::record_buffers(num_cols, node.style.table_layout_fixed);
        column_distribution(node, &row_refs, &grid, &col_indices, &origins)
    };
    let mut auto_columns = None;
    let mut fixed_cell_boxes = if node.style.table_layout_fixed && !bypass_fixed_prepass {
        vec![None; num_cols]
    } else { Vec::new() };
    let total_spacing = if num_cols > 0 { spacing_h * (num_cols + 1) as f32 } else { 0.0 };
    // Auto-width tables: measure intrinsic content width, then clamp to containing width.
    // This is the CSS shrink-to-fit algorithm (CSS 2.1 §10.3.5):
    // width = min(max(preferred minimum width, available width), preferred width)
    // For tables: preferred width = sum of column max-content widths.
    let (mut preferred_min_w, mut intrinsic_w) = if bypass_fixed_prepass {
        (total_spacing, total_spacing)
    } else {
        // Retain both measures for shrink-to-fit and all four used-width guesses.
        let auto_width = node.style.width.is_auto() && c.forced_width.is_none();
        // Cell padding depends on the width being computed, even when the
        // table has a definite width. Resolve cyclic percentages against zero
        // for intrinsic track contributions, then against cell_w at layout.
        let intrinsic_basis = if node.style.table_layout_fixed { content_w } else { 0.0 };
        let mut col_min_content: Vec<f32> = vec![0.0; num_cols];
        let mut col_max_content: Vec<f32> = vec![0.0; num_cols];
        let mut min_spans = Vec::new();
        let mut max_spans = Vec::new();
        let mut percent_spans = Vec::new();
        seed_column_lengths(engine, node, &col_indices, &mut col_min_content,
            font_px, intrinsic_basis, root_font_px);
        col_max_content.copy_from_slice(&col_min_content);
        for r in 0..num_rows {
            for c in origins.columns(&grid, r) {
                let slot = &grid[r][c];
                if let Some((row_idx, ci)) = slot.box_path {
                    #[cfg(test)]
                    fixed_prepass_bypass_tests::record_origin();
                    let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
                    let _border_scope = collapsed_borders.as_ref().map(|model|
                        engine.enter_used_borders(cell, model.used_cell_borders[&(row_idx, ci)]));
                    let cell_font = cell.style.font_size_px(font_px, root_font_px);
                    if slot.colspan > 1 && matches!(cell.style.width, CssLength::Percent(_)) {
                        percent_spans.push((c, slot.colspan, percentage_contribution(&cell.style)));
                    }
                    let (mn, cw) = if !cell.style.width.is_auto()
                        && !cell.style.width.has_percentage()
                        && cell.style.width.intrinsic().is_none()
                    {
                        let w =
                            engine.res_len(&cell.style.width, cell_font, containing_w, root_font_px);
                        let (min_outer, rb) = cell_min_content_outer_width_and_box(
                            engine,
                            cell,
                            font_px,
                            intrinsic_basis,
                            root_font_px,
                        );
                        let rb = retained_cell_box(rb, ||
                            resolve_cell_box(engine, cell, cell_font, intrinsic_basis, root_font_px));
                        if node.style.table_layout_fixed && r == 0 {
                            fixed_cell_boxes[c] = Some(rb);
                        }
                        let outer_w = if (collapse || !node.style.table_layout_fixed)
                            && cell.style.box_sizing != BoxSizing::BorderBox {
                            w + rb.inner_h_space()
                        } else { w };
                        let constrained = outer_w.max(min_outer);
                        (if slot.colspan == 1 || node.style.table_layout_fixed {
                            constrained
                        } else { min_outer }, constrained)
                    } else if auto_width || !node.style.table_layout_fixed {
                        cell_intrinsic_outer_width(engine, cell, font_px, intrinsic_basis, root_font_px)
                    } else {
                        let (minimum, rb) = cell_min_content_outer_width_and_box(
                            engine, cell, font_px, content_w, root_font_px);
                        if r == 0 { fixed_cell_boxes[c] = Some(rb); }
                        (minimum, 0.0)
                    };
                    if slot.colspan == 1 {
                        if mn > col_min_content[c] {
                            col_min_content[c] = mn;
                        }
                        if cw > col_max_content[c] {
                            col_max_content[c] = cw;
                        }
                    } else {
                        min_spans.push((c, slot.colspan, mn));
                        max_spans.push((c, slot.colspan, cw));
                    }
                }
            }
        }
        // Empty span requests return before reading weights.
        let weights = if min_spans.is_empty() && max_spans.is_empty() && percent_spans.is_empty() {
            Vec::new()
        } else {
            col_max_content.clone()
        };
        if !node.style.table_layout_fixed {
            distribute_spanned_percentages(&mut distribution, &weights, &mut percent_spans);
            clamp_column_percentages(&mut distribution);
        }
        distribute_column_spans(&mut col_min_content, &weights, &distribution, &mut min_spans, spacing_h);
        distribute_column_spans(&mut col_max_content, &weights, &distribution, &mut max_spans, spacing_h);
        // For a definite fixed table, only the selected column/first-row
        // requests may floor the used width. The general cell minima include
        // later rows and first-row cells overridden by explicit columns.
        // Apply that floor after fixed-column priority and span assignment.
        let preferred_min_w: f32 = if fixed_track_floor { total_spacing }
            else { col_min_content.iter().sum::<f32>() + total_spacing };
        let intrinsic_w: f32 = col_max_content.iter().sum::<f32>() + total_spacing;
        if !node.style.table_layout_fixed {
            auto_columns = Some((col_min_content, col_max_content));
        }
        (preferred_min_w, intrinsic_w)
    };
    {
        let auto_width = node.style.width.is_auto() && c.forced_width.is_none();
        for &ci in &caption_indices {
            let caption = &node.children[ci];
            if matches!(caption_physical_side(caption.style.caption_side, &node.style),
                PhysicalSide::Top | PhysicalSide::Bottom) {
                let cap_min = caption_min_content_contribution(
                    engine, caption, font_px, root_font_px);
                let cap_min = caption_grid_content_floor(cap_min, rbox.inner_h_space());
                preferred_min_w = preferred_min_w.max(cap_min);
                intrinsic_w = intrinsic_w.max(cap_min);
            }
        }
        if auto_width {
            let available_w = content_w.max(0.0);
            table_width = preferred_min_w.max(available_w).min(intrinsic_w).max(0.0);
        }
        table_width = engine.clamp_intrinsic_content_width(
            node, rbox, font_px, root_font_px, Some(containing_w), table_width,
        ).max(preferred_min_w);
    }

    // ── Determine column widths ───────────────────────────────────────────────
    let mut cell_area = (table_width - total_spacing).max(0.0);

    let mut col_widths: Vec<f32> = vec![0.0; num_cols];
    let mut fixed_columns = if node.style.table_layout_fixed {
        vec![FixedColumnWidth::default(); num_cols]
    } else { Vec::new() };

    // Fixed layout has a separate first-row assignment; auto layout uses the
    // retained column measures, including column-group lengths.
    if node.style.table_layout_fixed {
        let mut ci = 0usize;
        for &(col_idx, child_idx) in &col_indices {
            if ci >= num_cols {
                break;
            }
            let group_or_col = &node.children[col_idx];
            let col_box = child_idx
                .map(|j| &group_or_col.children[j])
                .unwrap_or(group_or_col);
            let span = column_span_attribute(col_box, "span");
            let col_font = col_box.style.font_size_px(font_px, root_font_px);
            let request = fixed_column_width(
                engine, &col_box.style, col_font, cell_area, root_font_px);
            for _ in 0..span {
                if ci >= num_cols {
                    break;
                }
                if !col_box.style.width.is_auto() {
                    fixed_columns[ci] = request;
                }
                ci += 1;
            }
        }
    }

    if num_cols > 0 && node.style.table_layout_fixed {
        // Fixed layout: first row / col element widths only
        for c in 0..num_cols {
            let slot = &grid[0][c];
            if slot.is_origin(0, c) {
                if let Some((_, ci)) = slot.box_path {
                    let end = (c + slot.colspan).min(num_cols);
                    let tracks = &mut fixed_columns[c..end];
                    let unspecified = tracks.iter().filter(|track| !track.specified).count();
                    // Explicit columns win over first-row cells, including
                    // their offsets. Do not resolve an unused cell request.
                    if unspecified == 0 { continue; }
                    let cell = &row_ref(node, &row_refs[0]).children[ci];
                    let _border_scope = collapsed_borders.as_ref().map(|model|
                        engine.enter_used_borders(cell, model.used_cell_borders[&(0, ci)]));
                    if !cell.style.width.is_auto() {
                        let cell_font = cell.style.font_size_px(font_px, root_font_px);
                        let mut request = fixed_column_width(
                            engine, &cell.style, cell_font, cell_area, root_font_px);
                        // Tables 3 cell intrinsic offsets apply in both border
                        // models; fixed percentage cells alone ignore them.
                        if !cell.style.width.has_percentage()
                            && cell.style.box_sizing != BoxSizing::BorderBox {
                            let rb = fixed_cell_boxes.get(c).copied().flatten().unwrap_or_else(|| {
                                // The omitted prepass resolved this box before
                                // captions/clamps changed the assignable area.
                                let basis = if bypass_fixed_prepass { content_w } else { cell_area };
                                engine.res_box_for_node(cell, cell_font, basis, root_font_px)
                            });
                            request.length += rb.inner_h_space();
                        }
                        if unspecified > 0 {
                            let length = (request.length
                                - spacing_h * tracks.len().saturating_sub(1) as f32
                                - tracks.iter().map(|track| track.length).sum::<f32>()).max(0.0)
                                / unspecified as f32;
                            let percent = (request.percent
                                - tracks.iter().map(|track| track.percent).sum::<f32>()).max(0.0)
                                / unspecified as f32;
                            for track in tracks.iter_mut().filter(|track| !track.specified) {
                                *track = FixedColumnWidth { length, percent, specified: true };
                            }
                        }
                    }
                }
            }
        }
        if rbox.content_width.is_some() && !node.style.width.is_auto()
            && !matches!(node.style.width.intrinsic(), Some(CssLength::MaxContent))
        {
            // Percentage virtual tracks normalize within the assignable area;
            // only selected length tracks impose an unconditional width floor.
            let length_floor: f32 = fixed_columns.iter().map(|track| track.length).sum();
            cell_area = cell_area.max(length_floor);
            table_width = table_width.max(cell_area + total_spacing);
        }
        distribute_fixed_column_widths(&mut col_widths, &fixed_columns, cell_area);
    } else if num_cols > 0 {
        // Auto layout uses intrinsic contributions: cyclic mixed preferred
        // widths behave as auto (CSS Sizing 3 cyclic-percentage-contribution).
        // Only plain percentage contributions enter the percentage guesses;
        // resolving mixed cell widths again would create a cell-only floor.
        let (col_min_widths, col_content_widths) = auto_columns.take().unwrap();
        cell_area = cell_area.max(col_min_widths.iter().sum());
        table_width = table_width.max(cell_area + total_spacing);
        distribute_used_column_widths(&mut col_widths, &col_min_widths,
            &col_content_widths, &mut distribution, cell_area);
    }
    #[cfg(test)]
    if column_measurement_reuse_tests::repeat_column_measurements()
        && num_cols > 0 && !node.style.table_layout_fixed {
        // Reference the former second measurement walk without feeding its
        // results into sizing. With the memo disabled these are real subtree
        // evaluations, measured by MAX_CONTENT_EVALUATIONS in the parity test.
        for r in 0..num_rows {
            for col in origins.columns(&grid, r) {
                let (row_idx, ci) = grid[r][col].box_path.unwrap();
                let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
                let _border_scope = collapsed_borders.as_ref().map(|model|
                    engine.enter_used_borders(cell, model.used_cell_borders[&(row_idx, ci)]));
                let _ = cell_intrinsic_outer_width(engine, cell, font_px, cell_area, root_font_px);
            }
        }
    }
    drop(column_measurements);
    // Column X positions
    let col_x: Vec<f32> = {
        let mut xs = Vec::with_capacity(num_cols);
        let mut cx = spacing_h;
        for c in 0..num_cols {
            xs.push(cx);
            cx += col_widths[c] + spacing_h;
        }
        xs
    };

    // ── Layout caption ────────────────────────────────────────────────────────
    let mut caption_top_h = 0.0f32;
    let mut side_caption_left_w = 0.0f32;
    let mut side_caption_right_w = 0.0f32;
    let mut previous_top_margin = None;
    let vertical_wrapper = !inline_axis_is_horizontal(node.style.writing_mode);
    let wrapper_block_start = block_start_side(node.style.writing_mode);
    let mut previous_side_margins = [None; 2];
    for &ci in &caption_indices {
        let physical_side = caption_physical_side(node.children[ci].style.caption_side, &node.style);
        let side_caption = matches!(physical_side, PhysicalSide::Left | PhysicalSide::Right);
        let (caption_width, caption_x, caption_y) = if side_caption {
            (table_width, content_x, content_y)
        } else {
            (table_width + rbox.inner_h_space(),
                content_x - rbox.padding_left - rbox.border_left,
                content_y - rbox.padding_top - rbox.border_top)
        };
        engine.layout_box(
            &mut node.children[ci],
            &Constraints::new(caption_width, caption_x, caption_y, font_px, root_font_px),
        );
        let caption = &mut node.children[ci];
        match physical_side {
            PhysicalSide::Bottom => {}
            PhysicalSide::Left => {
                if vertical_wrapper {
                    side_caption_left_w += caption_x_margin_adjustment(caption,
                        &mut previous_side_margins[0], wrapper_block_start) + caption_margin_box_width(caption);
                } else { side_caption_left_w = side_caption_left_w.max(caption.layout.margin_rect.w); }
            }
            PhysicalSide::Right => {
                if vertical_wrapper {
                    side_caption_right_w += caption_x_margin_adjustment(caption,
                        &mut previous_side_margins[1], wrapper_block_start) + caption_margin_box_width(caption);
                } else { side_caption_right_w = side_caption_right_w.max(caption.layout.margin_rect.w); }
            }
            PhysicalSide::Top => {
                caption_top_h += caption_margin_adjustment(caption, &mut previous_top_margin);
                let dx = caption_x - caption.layout.margin_rect.x;
                let dy = caption_y + caption_top_h - caption.layout.margin_rect.y;
                let height = caption_margin_box_height(caption);
                shift_rects(caption, dx, dy);
                caption_top_h += height;
            }
        }
    }

    // ── Layout cells, compute row heights ─────────────────────────────────────
    let mut row_heights: Vec<f32> = vec![0.0; num_rows];
    let mut row_baselines = vec![TableRowBaseline::default(); num_rows];
    let mut cell_baselines = Vec::with_capacity(origin_count);
    let mut rowspan_minimums = Vec::new();

    // First pass: layout cells at their owner row, compute heights
    for r in 0..num_rows {
        for c in origins.columns(&grid, r) {
            let slot = &grid[r][c];
            if let Some((row_idx, ci)) = slot.box_path {

                let cs = slot.colspan;
                let cell_w: f32 = (0..cs)
                    .map(|cc| col_widths[slot.owner_col + cc] + if cc > 0 { spacing_h } else { 0.0 })
                    .sum();

                // The column algorithm has resolved the cell's used border-box
                // width. Re-resolving a percentage width against cell_w would
                // apply the percentage twice and squeeze its descendants.
                let requested_content_height = {
                    let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
                    let _border_scope = collapsed_borders.as_ref().map(|model|
                        engine.enter_used_borders(cell, model.used_cell_borders[&(row_idx, ci)]));
                    let cell_font = cell.style.font_size_px(font_px, root_font_px);
                    let mut cell_box = super::resolve_box_vp_query(
                        &cell.style,
                        cell_font,
                        cell_w,
                        root_font_px,
                        engine.viewport_w,
                        engine.viewport_h,
                        None,
                        engine.query_container_sizes.get(),
                        engine.box_font_metrics(&cell.style),
                    );
                    engine.apply_used_borders(cell, &mut cell_box);
                    let content_w = (cell_w - cell_box.inner_h_space()).max(0.0);
                    // Cached cell geometry includes row expansion and vertical
                    // alignment. Recompute its natural box before allocating rows.
                    #[cfg(test)]
                    crate::frame::inset_animation_work_tests::table_trace("cell-before-rowmin-invalidation",
                        &row_ref(node, &row_refs[row_idx]).children[ci], None,
                        || serde_json::json!({"cell_width": cell_w, "content_width": content_w}));
                    row_ref_mut(node, &row_refs[row_idx]).children[ci].layout.layout_dirty = true;
                    let mut cell_constraints = Constraints::with_forced(
                        cell_w, content_x, content_y, font_px, root_font_px,
                        Some(content_w), None,
                    );
                    // ROWMIN measures content with auto cell height. Keep the
                    // resolved authored request separate from that measurement.
                    cell_constraints.table_cell_measurement = true;
                    engine.layout_box(
                        &mut row_ref_mut(node, &row_refs[row_idx]).children[ci],
                        &cell_constraints,
                    );
                    cell_box.content_height.unwrap_or(0.0).max(0.0)
                };
                let (content_h, pad_top, pad_bottom, border_top, border_bottom, baseline, aligns_baseline) = {
                    let row = row_ref(node, &row_refs[row_idx]);
                    let cell = &row.children[ci];
                    (
                        cell.layout.content_rect.h,
                        cell.layout.resolved_pad_top,
                        cell.layout.resolved_pad_bottom,
                        cell.layout.resolved_border_top,
                        cell.layout.resolved_border_bottom,
                        first_table_cell_baseline(cell).unwrap_or(cell.layout.content_rect.bottom())
                            - cell.layout.border_rect.y,
                        table_cell_aligns_baseline(&cell.style.vertical_align),
                    )
                };
                let total_h = content_h.max(requested_content_height)
                    + pad_top + pad_bottom + border_top + border_bottom;

                let rs = slot.rowspan;
                cell_baselines.push(baseline);
                if aligns_baseline {
                    let row = &mut row_baselines[r];
                    row.ascent = Some(row.ascent.map_or(baseline, |old| old.max(baseline)));
                    // A spanning cell has zero hypothetical height in ROWMIN,
                    // but retains its baseline. Descents may be negative when
                    // a baseline lies below the cell's bottom border.
                    let descent = if rs == 1 { total_h - baseline } else { -baseline };
                    row.descent = Some(row.descent.map_or(descent, |old| old.max(descent)));
                }
                if rs == 1 {
                    if total_h > row_heights[r] {
                        row_heights[r] = total_h;
                    }
                } else {
                    rowspan_minimums.push((r, rs, total_h, aligns_baseline.then_some(baseline)));
                }
            }
        }
    }

    for r in 0..num_rows {
        if let Some(ascent) = row_baselines[r].ascent {
            row_heights[r] = row_heights[r].max(ascent + row_baselines[r].descent.unwrap_or(0.0));
        }
        let row = row_ref(node, &row_refs[r]);
        if !row.style.height.is_auto() {
            let row_font = row.style.font_size_px(font_px, root_font_px);
            let row_h = engine.res_len(&row.style.height, row_font, 0.0, root_font_px);
            if row_h > row_heights[r] {
                row_heights[r] = row_h;
            }
        }
    }

    // Handle rowspan: distribute spanned cell heights
    for (r, rs, total_h, baseline) in rowspan_minimums {
        let total_h = total_h + baseline.map_or(0.0, |baseline|
            (row_baselines[r].ascent.unwrap_or(baseline) - baseline).max(0.0));
        let current_total: f32 = (r..r + rs)
            .map(|rr| row_heights[rr] + spacing_v)
            .sum::<f32>() - spacing_v;
        if total_h > current_total {
            let extra = total_h - current_total;
            let per_row = extra / rs as f32;
            for rr in r..r + rs {
                row_heights[rr] += per_row;
            }
        }
    }

    let natural_grid_height = row_heights.iter().sum::<f32>()
        + if num_rows > 0 { spacing_v * (num_rows + 1) as f32 } else { 0.0 };
    let (minimum_height, maximum_height) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px);
    let requested_grid_height = rbox.content_height.unwrap_or(0.0)
        .max(minimum_height).min(maximum_height);
    let grid_content_height = natural_grid_height.max(requested_grid_height);
    distribute_table_row_height(engine, node, &row_refs, &grid, &mut row_heights,
        grid_content_height, spacing_v, font_px, root_font_px);

    // ── Position cells ────────────────────────────────────────────────────────
    let grid_content_x = content_x + side_caption_left_w;
    let mut y_cursor = content_y + caption_top_h + spacing_v;
    let position_origins = &origins;
    let mut cell_baselines = cell_baselines.into_iter();
    #[cfg(test)]
    let position_origins = if origin_walk_tests::legacy_positioning_enabled() {
        &TableOriginRows::Scan
    } else { position_origins };
    #[cfg(test)]
    let _position_sample = origin_walk_tests::position_sample();

    for r in 0..num_rows {
        let row_h = row_heights[r];
        let mut fallback_baseline = y_cursor;

        for c in position_origins.columns(&grid, r) {
            let slot = grid[r][c].clone();
            let (row_idx, ci) = match slot.box_path {
                Some(p) => p,
                None => continue,
            };
            let cell_baseline = cell_baselines.next().expect("measured table origin");

            let cs = slot.colspan;
            let rs = slot.rowspan;

            let cell_w: f32 = (0..cs)
                .map(|cc| col_widths[slot.owner_col + cc] + if cc > 0 { spacing_h } else { 0.0 })
                .sum();
            let cell_h: f32 = (0..rs)
                .map(|rr| row_heights[r + rr] + if rr > 0 { spacing_v } else { 0.0 })
                .sum();

            let cell = &row_ref(node, &row_refs[row_idx]).children[ci];
            if cell_needs_allocated_height(node, cell) {
                let content_w = (cell_w - cell.layout.resolved_pad_left - cell.layout.resolved_pad_right
                    - cell.layout.resolved_border_left - cell.layout.resolved_border_right).max(0.0);
                let content_h = (cell_h - cell.layout.resolved_pad_top - cell.layout.resolved_pad_bottom
                    - cell.layout.resolved_border_top - cell.layout.resolved_border_bottom).max(0.0);
                let _border_scope = collapsed_borders.as_ref().map(|model|
                    engine.enter_used_borders(cell, model.used_cell_borders[&(row_idx, ci)]));
                let cell = &mut row_ref_mut(node, &row_refs[row_idx]).children[ci];
                cell.layout.layout_dirty = true;
                engine.layout_box(cell, &Constraints::with_forced(cell_w, content_x, content_y,
                    font_px, root_font_px, Some(content_w), Some(content_h)));
            }

            let (
                nat_h,
                v_align,
                empty_cells_hide,
                pos,
                old_bx,
                old_by,
                pad_top,
                pad_bottom,
                border_top,
                border_bottom,
            ) = {
                let row = row_ref(node, &row_refs[row_idx]);
                let cell = &row.children[ci];

                // Only middle/bottom alignment consumes natural content height.
                let cell_content_y = cell.layout.content_rect.y;
                let needs_natural_height = matches!(cell.style.vertical_align,
                    VerticalAlign::Middle | VerticalAlign::Bottom);
                #[cfg(test)]
                let needs_natural_height = needs_natural_height
                    || natural_height_demand_tests::reference_enabled();
                let nat = if needs_natural_height {
                    #[cfg(test)]
                    natural_height_demand_tests::record_scan();
                    let mut nh = 0.0f32;
                    if let Some(last) = cell.layout.line_cache.last() {
                        let bottom = last.y - cell_content_y + last.height;
                        if bottom > nh {
                            nh = bottom;
                        }
                    }
                    for ch in &cell.children {
                        #[cfg(test)]
                        natural_height_demand_tests::record_child();
                        if matches!(ch.used_display(), Display::None) {
                            continue;
                        }
                        // Collapsed text can retain an old position without
                        // generating a box. Real text height is in line_cache.
                        if ch.is_text_node() && ch.layout.margin_rect.w == 0.0
                            && ch.layout.margin_rect.h == 0.0
                        {
                            continue;
                        }
                        let cb = ch.layout.margin_rect.y + ch.layout.margin_rect.h - cell_content_y;
                        if cb > nh {
                            nh = cb;
                        }
                    }
                    if nh <= 0.0 {
                        nh = cell.layout.content_rect.h;
                    }
                    nh
                } else { 0.0 };

                let is_empty = cell.layout.inline_runs.is_empty() && cell.children.is_empty();

                (
                    nat,
                    cell.style.vertical_align.clone(),
                    cell.style.empty_cells_hide && is_empty,
                    cell.style.position,
                    cell.layout.border_rect.x,
                    cell.layout.border_rect.y,
                    cell.layout.resolved_pad_top,
                    cell.layout.resolved_pad_bottom,
                    cell.layout.resolved_border_top,
                    cell.layout.resolved_border_bottom,
                )
            };

            // Vertical alignment offset
            let avail_h = cell_h - pad_top - pad_bottom - border_top - border_bottom;
            let v_offset = match v_align {
                VerticalAlign::Middle => ((avail_h - nat_h) / 2.0).max(0.0),
                VerticalAlign::Bottom => (avail_h - nat_h).max(0.0),
                VerticalAlign::Top => 0.0,
                _ => (row_baselines[r].ascent.unwrap_or(cell_baseline) - cell_baseline).max(0.0),
            };

            let cell_x = grid_content_x
                + if node.style.direction == Direction::RTL {
                    table_width - col_x[c] - cell_w
                } else {
                    col_x[c]
                };

            // Position cell: shift entire subtree from layout position to final grid position
            {
                let row = row_ref_mut(node, &row_refs[row_idx]);
                let cell = &mut row.children[ci];

                let positioned_cb_resized = cell.layout.border_rect.w != cell_w
                    || cell.layout.border_rect.h != cell_h;
                let dx = cell_x - old_bx;
                let dy = y_cursor - old_by;
                if dx != 0.0 || dy != 0.0 {
                    shift_rects(cell, dx, dy);
                }

                // Expand border/margin/padding rects to the allocated cell size
                cell.layout.border_rect.w = cell_w;
                cell.layout.border_rect.h = cell_h;
                cell.layout.margin_rect = cell.layout.border_rect;
                cell.layout.padding_rect.w =
                    cell_w - cell.layout.resolved_border_left - cell.layout.resolved_border_right;
                cell.layout.padding_rect.h =
                    cell_h - cell.layout.resolved_border_top - cell.layout.resolved_border_bottom;
                cell.layout.content_rect.w = cell.layout.padding_rect.w
                    - cell.layout.resolved_pad_left
                    - cell.layout.resolved_pad_right;
                cell.layout.content_rect.h = cell.layout.padding_rect.h
                    - cell.layout.resolved_pad_top
                    - cell.layout.resolved_pad_bottom;
                fallback_baseline = fallback_baseline.max(cell.layout.content_rect.bottom());

                // Apply vertical alignment offset to content and children.
                // Use absolute positioning from the padding top to avoid
                // accumulating offsets across multiple layout passes.
                if v_offset > 0.0 {
                    let target_y = cell.layout.padding_rect.y + pad_top + v_offset;
                    let dy_align = target_y - cell.layout.content_rect.y;
                    if dy_align.abs() > 0.01 {
                        for ln in &mut cell.layout.line_cache {
                            ln.y += dy_align;
                        }
                        shift_children_y(&mut cell.children, dy_align);
                    }
                }
                cell.layout.baseline = y_cursor + cell_baseline + v_offset;

                // empty-cells: hide in separate border mode
                if !collapse && empty_cells_hide {
                    std::sync::Arc::make_mut(&mut cell.style).border_top_style = BorderStyle::None;
                    std::sync::Arc::make_mut(&mut cell.style).border_right_style =
                        BorderStyle::None;
                    std::sync::Arc::make_mut(&mut cell.style).border_bottom_style =
                        BorderStyle::None;
                    std::sync::Arc::make_mut(&mut cell.style).border_left_style = BorderStyle::None;
                    std::sync::Arc::make_mut(&mut cell.style).background_color = Color::TRANSPARENT;
                }

                if matches!(pos, Position::Relative | Position::Sticky) {
                    apply_relative_offset(
                        engine,
                        cell,
                        cell.style.font_size_px(font_px, root_font_px),
                        table_width,
                        root_font_px,
                    );
                }
                if positioned_cb_resized
                    && crate::layout::establishes_positioned_containing_block(cell)
                {
                    let containing_rect = cell.layout.padding_rect;
                    let cell_font = cell.style.font_size_px(font_px, root_font_px);
                    super::relayout_positioned_descendants_against_final_cb(
                        engine, cell, containing_rect, cell_font, root_font_px, true);
                }
            }
        }

        // Position row box
        {
            let row = row_ref_mut(node, &row_refs[r]);
            row.layout.content_rect = Rect::new(grid_content_x + spacing_h, y_cursor,
                (table_width - 2.0 * spacing_h).max(0.0), row_h);
            row.layout.padding_rect = row.layout.content_rect;
            row.layout.border_rect = row.layout.content_rect;
            row.layout.margin_rect = row.layout.content_rect;
            row.layout.baseline = row_baselines[r].ascent
                .map_or(fallback_baseline, |ascent| y_cursor + ascent);
            if matches!(row.style.position, Position::Relative | Position::Sticky) {
                apply_relative_offset(
                    engine,
                    row,
                    row.style.font_size_px(font_px, root_font_px),
                    table_width,
                    root_font_px,
                );
            }
            publish_table_scroll_extents(engine, row);
        }

        y_cursor += row_h + spacing_v;
    }

    #[cfg(test)]
    drop(_position_sample);

    y_cursor = y_cursor.max(content_y + caption_top_h + grid_content_height);

    // ── Position row groups ───────────────────────────────────────────────────
    for child in node.children.iter_mut() {
        if matches!(
            child.used_display(),
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
        ) {
            let mut min_y = f32::MAX;
            let mut max_bottom = 0.0f32;
            for gc in &child.children {
                if matches!(gc.style.display, Display::TableRow) {
                    if gc.layout.content_rect.y < min_y {
                        min_y = gc.layout.content_rect.y;
                    }
                    let b = gc.layout.content_rect.y + gc.layout.content_rect.h;
                    if b > max_bottom {
                        max_bottom = b;
                    }
                }
            }
            if min_y == f32::MAX {
                min_y = 0.0;
            }
            child.layout.content_rect = Rect::new(grid_content_x + spacing_h, min_y,
                (table_width - 2.0 * spacing_h).max(0.0), (max_bottom - min_y).max(0.0));
            child.layout.padding_rect = child.layout.content_rect;
            child.layout.border_rect = child.layout.content_rect;
            child.layout.margin_rect = child.layout.content_rect;
            publish_table_scroll_extents(engine, child);
        }
    }

    // Internal track boxes span only tracks and intervening spacing, not the
    // grid's outer spacing or its captions (CSS Tables 3 bounding-box-assignment).
    let column_top = content_y + caption_top_h + spacing_v;
    let column_height = row_heights.iter().sum::<f32>()
        + spacing_v * num_rows.saturating_sub(1) as f32;
    let mut c = 0;
    let mut active_group = None;
    let mut group_start = 0;
    let mut group_width = 0.0;
    for &(i, j) in &col_indices {
        if active_group != Some(i) {
            active_group = Some(i);
            group_start = c;
            group_width = 0.0;
        }
        let column = j.map_or(&node.children[i], |j| &node.children[i].children[j]);
        let end = (c + column_span_attribute(column, "span")).min(num_cols);
        let width = col_widths[c..end].iter().sum::<f32>()
            + spacing_h * (end - c).saturating_sub(1) as f32;
        let x = grid_content_x + if node.style.direction == Direction::RTL {
            table_width - col_x.get(c).copied().unwrap_or(spacing_h) - width
        } else {
            col_x.get(c).copied().unwrap_or(spacing_h)
        };
        let rect = Rect::new(x, column_top, width, column_height);
        if let Some(j) = j {
            assign_track_box(&mut node.children[i].children[j], rect);
            group_width += width + if c > group_start && end > c { spacing_h } else { 0.0 };
            let group_offset = col_x.get(group_start).copied().unwrap_or(spacing_h);
            let group_x = grid_content_x + if node.style.direction == Direction::RTL {
                table_width - group_offset - group_width
            } else { group_offset };
            assign_track_box(&mut node.children[i],
                Rect::new(group_x, column_top, group_width, column_height));
        } else {
            assign_track_box(&mut node.children[i], rect);
        }
        c = end;
    }

    // ── Border-collapse: resolve conflicts ────────────────────────────────────
    if let Some(model) = &collapsed_borders && num_rows > 0 && num_cols > 0 {
        resolve_collapsed_borders(node, &row_refs, &col_widths, &col_x, model);
    }

    // Save the actual grid before bottom/side captions enlarge the wrapper.
    let grid_border_rect = Rect::new(
        grid_content_x - rbox.padding_left - rbox.border_left,
        content_y + caption_top_h - rbox.padding_top - rbox.border_top,
        table_width + rbox.inner_h_space(),
        y_cursor - content_y - caption_top_h + rbox.inner_v_space(),
    );

    // ── Position caption ──────────────────────────────────────────────────────
    let mut previous_bottom_margin = None;
    let mut side_caption_left_h: f32 = 0.0;
    let mut side_caption_right_h: f32 = 0.0;
    let mut side_widths_used = [0.0; 2];
    let mut previous_side_margins = [None; 2];
    for &ci in &caption_indices {
        let physical_side = caption_physical_side(node.children[ci].style.caption_side, &node.style);
        let caption = &mut node.children[ci];
        let height = caption_margin_box_height(caption);
        match physical_side {
            PhysicalSide::Bottom => {
                y_cursor += caption_margin_adjustment(caption, &mut previous_bottom_margin);
                let dx = content_x - rbox.padding_left - rbox.border_left - caption.layout.margin_rect.x;
                let dy = y_cursor + rbox.padding_bottom + rbox.border_bottom - caption.layout.margin_rect.y;
                shift_rects(caption, dx, dy);
                if !vertical_wrapper { align_caption_inline(caption, &node.style, grid_border_rect); }
                y_cursor += height;
            }
            PhysicalSide::Left | PhysicalSide::Right => {
                let end = physical_side == PhysicalSide::Right;
                let side_h = if end { &mut side_caption_right_h } else { &mut side_caption_left_h };
                if vertical_wrapper {
                    let index = usize::from(end);
                    side_widths_used[index] += caption_x_margin_adjustment(caption,
                        &mut previous_side_margins[index], wrapper_block_start);
                    let width = caption_margin_box_width(caption);
                    let before = physical_side == wrapper_block_start;
                    let target_x = match (end, before) {
                        (false, true) => grid_border_rect.x - side_caption_left_w + side_widths_used[index],
                        (false, false) => grid_border_rect.x - side_widths_used[index] - width,
                        (true, true) => grid_border_rect.right() + side_caption_right_w - side_widths_used[index] - width,
                        (true, false) => grid_border_rect.right() + side_widths_used[index],
                    };
                    let dx = target_x + caption.layout.resolved_margin_left - caption.layout.border_rect.x;
                    shift_rects(caption, dx, 0.0);
                    side_widths_used[index] += width;
                    align_caption_inline(caption, &node.style, grid_border_rect);
                    *side_h = (*side_h).max(caption_margin_box_height(caption));
                } else {
                    // Inline-side captions keep their existing block-axis Y stack.
                    let target_x = if end { grid_border_rect.right() }
                        else { grid_border_rect.x - caption.layout.margin_rect.w };
                    let dx = target_x - caption.layout.margin_rect.x;
                    let dy = content_y + *side_h - caption.layout.margin_rect.y;
                    shift_rects(caption, dx, dy);
                    *side_h += height;
                }
            }
            PhysicalSide::Top => {
                if !vertical_wrapper { align_caption_inline(caption, &node.style, grid_border_rect); }
            }
        }
    }
    y_cursor = y_cursor.max(content_y + side_caption_left_h.max(side_caption_right_h));

    let table_height = y_cursor - content_y;
    let table_total_width = table_width + side_caption_left_w + side_caption_right_w;

    // ── Clear dirty flags on all descendants ─────────────────────────────────
    clear_dirty(node);

    // ── Finalize table box ────────────────────────────────────────────────────
    let result = finish_table(
        node,
        rbox,
        content_x,
        content_y,
        table_total_width,
        table_height,
    );
    if let Some(first) = row_refs.first() {
        node.layout.baseline = row_ref(node, first).layout.baseline;
    }
    if !caption_indices.is_empty() {
        node.layout.box_fragments.reserve_exact(1);
        node.layout.box_fragments.push(grid_border_rect);
    }

    // Absolute children
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        node.layout.padding_rect
    } else {
        engine.pos_cb.get()
    };
    for &i in &abs_children {
        layout_positioned(
            engine,
            &mut node.children[i],
            containing_rect,
            font_px,
            root_font_px,
        );
    }

    // Descendant margins do not escape a table, but the wrapper's own margins
    // still participate in its parent's normal-flow sibling spacing.
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    publish_table_scroll_extents(engine, node);
    node.layout.layout_dirty = false;

    result
}

// ─── Border-collapse conflict resolution ─────────────────────────────────────

#[cfg(test)]
mod final_scroll_extents_tests {
    use super::*;
    fn source(width: f32) -> String {
        format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:12px/16px 'Rune Cache Fixture'}}\
            #section{{margin-left:264px;width:752px}}figure{{display:table;float:right;width:{width}px;margin:0;border-spacing:0}}\
            #row{{display:table-row}}#cell{{display:table-cell;padding:0}}img{{display:block;width:100%;height:264px;background:#ddffee}}\
            figcaption{{display:table-caption;caption-side:bottom;height:53px;background:#ddeeff}}\
            </style><section id=section><figure id=figure><div id=row><div id=cell><img width=199 height=264></div></div>\
            <figcaption id=caption>Neutral caption words</figcaption></figure><div style='height:720px'></div></section>")
    }
    #[test]
    fn table_final_scroll_extents_float_caption_shrink_replaces_provisional_bounds() {
        let mut doc = crate::parse_html(&source(1184.0));
        let mut engine = LayoutEngine::new(); engine.viewport_h = 816.0;
        engine.layout(&mut doc, 1280.0);
        let figure = doc.get_element_by_id("figure").unwrap();
        for width in [199.0, 259.0, 199.0] {
            doc.set_style_property(figure, "width", &format!("{width}px"));
            // An earlier probe/display can leave both axes stale independently.
            let node = doc.get_box_by_id_mut(figure).unwrap();
            node.layout.scroll_width = 1184.0; node.layout.scroll_height = 264.0;
            engine.layout(&mut doc, 1280.0);
            let f = doc.get_node(figure).unwrap();
            assert_eq!(f.layout.content_rect.w, width);
            assert_eq!(f.layout.scroll_width, f.layout.content_rect.w, "stale probe width must be replaced");
            assert_eq!(f.layout.scroll_height, f.layout.content_rect.h, "caption participates in final height");
            assert!(f.layout.scroll_height >= 317.0);
            assert_eq!(doc.cached_scroll_width(), 1280.0);
            let x = doc.scroll_x; doc.process_wheel_event_xy((1100.0, 400.0), -30.0, -100.0);
            assert_eq!(doc.scroll_x, x, "fitting float must not manufacture root wheel range");
        }
        // A display change must not export former paragraph runs as table ink.
        doc.set_style_property(figure, "display", "block"); engine.layout(&mut doc, 1280.0);
        doc.set_style_property(figure, "display", "table"); engine.layout(&mut doc, 1280.0);
        let f = doc.get_node(figure).unwrap();
        assert!(f.layout.line_cache.is_empty() && f.layout.inline_runs.is_empty());
        assert_eq!(f.layout.scroll_width, f.layout.content_rect.w);
    }
    #[test]
    fn table_final_scroll_extents_preserve_cell_row_group_caption_and_clipped_overflow() {
        for collapse in ["separate", "collapse"] {
            for clip in [false, true] {
                let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0}}\
                    table{{width:200px;table-layout:fixed;border-collapse:{collapse};border-spacing:0}}\
                    td{{position:relative;padding:0;overflow:{}}}#ink{{position:absolute;left:140px;top:0;width:300px;height:24px}}\
                    caption{{caption-side:bottom;position:relative;height:40px}}#capink{{position:absolute;left:180px;top:0;width:40px;height:50px}}\
                    </style><table id=table><caption id=caption><div id=capink></div></caption><tbody id=group>\
                    <tr id=row><td id=cell><div id=ink></div><div style='height:30px'></div></td></tr></tbody></table>",
                    if clip { "hidden" } else { "visible" }));
                let mut engine = LayoutEngine::new(); engine.viewport_h = 300.0;
                engine.layout(&mut doc, 600.0);
                let table = doc.get_node(doc.get_element_by_id("table").unwrap()).unwrap();
                let row = doc.get_node(doc.get_element_by_id("row").unwrap()).unwrap();
                let group = doc.get_node(doc.get_element_by_id("group").unwrap()).unwrap();
                let cell = doc.get_node(doc.get_element_by_id("cell").unwrap()).unwrap();
                let ink = doc.get_node(doc.get_element_by_id("ink").unwrap()).unwrap();
                let caption = doc.get_node(doc.get_element_by_id("caption").unwrap()).unwrap();
                let capink = doc.get_node(doc.get_element_by_id("capink").unwrap()).unwrap();
                let expected_right = if clip { cell.layout.border_rect.right() } else { ink.layout.border_rect.right() };
                assert_eq!(row.layout.content_rect.x + row.layout.scroll_width,
                    row.layout.content_rect.right().max(expected_right), "row/{collapse}/clip{clip}");
                assert_eq!(group.layout.content_rect.x + group.layout.scroll_width,
                    group.layout.content_rect.right().max(expected_right), "group/{collapse}/clip{clip}");
                assert_eq!(table.layout.content_rect.x + table.layout.scroll_width,
                    table.layout.content_rect.right().max(expected_right).max(capink.layout.border_rect.right()),
                    "wrapper must preserve actual row and caption overflow");
                assert_eq!(caption.layout.content_rect.y + caption.layout.scroll_height,
                    caption.layout.content_rect.bottom().max(capink.layout.border_rect.bottom()));
                assert!(table.layout.content_rect.y + table.layout.scroll_height >= capink.layout.border_rect.bottom());
            }
        }
    }
    #[test]
    fn table_final_scroll_extents_cold_warm_resize_styles_geometry_and_exact_pixels() {
        for scale in [1.0, 2.0] { for tiles in [false, true] {
            let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            renderer.use_tiles = tiles;
            let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
            engine.viewport_h = 816.0; engine.scale = scale;
            let mut warm = crate::parse_html(&source(1184.0)); engine.layout(&mut warm, 1280.0);
            for (viewport, width) in [(1280.0, 199.0), (1100.0, 259.0), (1400.0, 199.0)] {
                let figure = warm.get_element_by_id("figure").unwrap();
                warm.set_style_property(figure, "width", &format!("{width}px"));
                engine.layout(&mut warm, viewport);
                let mut cold = crate::parse_html(&source(1184.0));
                let figure = cold.get_element_by_id("figure").unwrap();
                cold.set_style_property(figure, "width", &format!("{width}px"));
                engine.layout(&mut cold, viewport);
                for id in ["section", "figure", "row", "cell", "caption"] {
                    let a = warm.get_node(warm.get_element_by_id(id).unwrap()).unwrap();
                    let b = cold.get_node(cold.get_element_by_id(id).unwrap()).unwrap();
                    assert_eq!(&a.style, &b.style, "style/{id}");
                    assert_eq!((a.layout.content_rect, a.layout.padding_rect, a.layout.border_rect, a.layout.margin_rect,
                        a.layout.baseline.to_bits(), a.layout.scroll_width.to_bits(), a.layout.scroll_height.to_bits()),
                        (b.layout.content_rect, b.layout.padding_rect, b.layout.border_rect, b.layout.margin_rect,
                        b.layout.baseline.to_bits(), b.layout.scroll_width.to_bits(), b.layout.scroll_height.to_bits()),
                        "{id}/viewport{viewport}/width{width}/DPR{scale}/tiles{tiles}");
                }
                assert_eq!(warm.cached_scroll_width(), cold.cached_scroll_width());
                let mut a = tiny_skia::Pixmap::new((viewport * scale) as u32, (816.0 * scale) as u32).unwrap();
                let mut b = a.clone();
                renderer.invalidate_display_list(); renderer.render(&mut warm, &mut a, scale);
                renderer.invalidate_display_list(); renderer.render(&mut cold, &mut b, scale);
                assert!(a.data() == b.data(), "exact cold/warm pixels DPR{scale}/tiles{tiles}/viewport{viewport} first pixel {:?}",
                    a.data().chunks_exact(4).zip(b.data().chunks_exact(4)).position(|(a, b)| a != b));
            }
        } }
    }
}

#[cfg(test)]
mod collapsed_origin_tests {
    use super::*;

    fn by_id<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        fn find<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
            node.children.iter().find_map(|child| find(child, id))
        }
        find(node, id).unwrap()
    }

    #[test]
    fn table_grid_rowspan_does_not_drop_later_cells_or_intrinsic_columns() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            table {border-collapse:collapse} td {width:40px;height:20px;padding:0}</style>
            <table id=t><tr><td rowspan=2>A</td><td>B</td></tr>
            <tr><td>C</td><td>D</td><td id=last>E</td></tr></table>"#), 500.0, 400.0);
        frame.update_frame();
        let table = by_id(&frame.doc.root, "t");
        let last = by_id(&frame.doc.root, "last");
        assert_eq!(table.layout.border_rect.w, 160.0);
        assert_eq!(last.layout.content_rect.w, 40.0);
        assert_eq!(last.layout.border_rect.x - table.layout.content_rect.x, 120.0);
        let initial_font = ComputedStyle::INITIAL_FONT_SIZE_PX;
        assert_eq!(intrinsic_min_content_width(&frame.engine, table, initial_font, initial_font), 160.0);
        assert_eq!(intrinsic_max_content_width(&frame.engine, table, initial_font, initial_font), 160.0);
    }

    #[test]
    fn table_grid_zero_and_oversized_rowspans_stop_at_row_group_boundary() {
        for span in ["0", "65534"] {
            let html = format!(r#"<style>table{{border-collapse:collapse}}td{{width:40px;height:20px;padding:0}}</style>
                <table id=t><tbody><tr><td id=span rowspan={span}>A</td><td>B</td></tr>
                <tr><td>C</td></tr><tr><td>D</td></tr></tbody>
                <tbody><tr><td id=next>E</td><td>F</td></tr></tbody></table>"#);
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 500.0, 400.0);
            frame.update_frame();
            let table = by_id(&frame.doc.root, "t");
            let spanning = by_id(&frame.doc.root, "span");
            let next = by_id(&frame.doc.root, "next");
            assert_eq!(spanning.layout.border_rect.h, 60.0, "rowspan={span}");
            assert_eq!(next.layout.border_rect.x, table.layout.content_rect.x);
            assert_eq!(next.layout.border_rect.y - spanning.layout.border_rect.y, 60.0);
        }
    }

    #[test]
    fn table_grid_span_parsing_is_bounded_and_keeps_declared_columns() {
        let doc = crate::parse_html("<table id=t><colgroup span=' 3 columns'><tr><td id=c colspan=' 2 columns' rowspan='0'>A</td></tr></table>");
        let table = by_id(&doc.root, "t");
        let mut columns = Vec::new();
        let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut columns);
        let grid = build_cell_grid(table, &rows, &columns);
        assert_eq!(grid[0].len(), 3);
        assert_eq!(grid[0][0].colspan, 2);
        assert!(grid[0][2].box_path.is_none());
        let mut cell = WebCore::new("td");
        cell.attributes.insert("colspan", "9999999999999999999999999999999999999999999999999999999999999999");
        cell.attributes.insert("rowspan", "9999999999999999999999999999999999999999999999999999999999999999");
        assert_eq!(get_colspan(&cell), MAX_COLUMN_SPAN);
        assert_eq!(get_rowspan(&cell), MAX_ROW_SPAN);
    }

    #[test]
    fn table_grid_streaming_zero_span_grows_when_later_rows_arrive() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>table{border-collapse:collapse}
            td{width:40px;height:20px;padding:0}</style><body><table id=t><tbody>
            <tr><td id=span rowspan=0>A</td><td>B</td></tr>"#);
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root, "span").layout.border_rect.h, 20.0);
        frame.feed_html_chunk(br#"<tr><td>C</td><td>D</td><td id=last>E</td></tr>
            </tbody></table></body>"#);
        frame.update_frame();
        let table = by_id(&frame.doc.root, "t");
        let last = by_id(&frame.doc.root, "last");
        assert_eq!(table.layout.border_rect.w, 160.0);
        assert_eq!(by_id(&frame.doc.root, "span").layout.border_rect.h, 40.0);
        assert_eq!(last.layout.border_rect.x - table.layout.content_rect.x, 120.0);
        assert_eq!(last.layout.content_rect.w, 40.0);
    }

    #[test]
    fn collapsed_group_half_borders_contribute_to_table_and_cell_sizes() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            table {border-collapse:collapse} tbody {border:5px solid green}
            td {width:90px;height:40px;padding:0}</style>
            <table id=t><tbody><tr><td id=a>x</td><td>y</td></tr>
            <tr><td>z</td><td>w</td></tr></tbody></table>"#), 500.0, 400.0);
        frame.update_frame();
        let table = by_id(&frame.doc.root, "t");
        let cell = by_id(&frame.doc.root, "a");
        assert_eq!(table.layout.border_rect.w, 190.0);
        assert_eq!(table.layout.border_rect.h, 90.0);
        assert_eq!(cell.layout.content_rect.w, 90.0);
        assert_eq!(cell.layout.content_rect.h, 40.0);
        assert_eq!(cell.layout.resolved_border_left, 2.5);
        assert_eq!(cell.layout.resolved_border_top, 2.5);
        assert_eq!(cell.style.border_left_style, BorderStyle::None);
        let before = (table.layout.border_rect, cell.layout.content_rect);
        let table_id = frame.doc.get_element_by_id("t").unwrap();
        frame.doc.get_box_by_id_mut(table_id).unwrap().layout.layout_dirty = true;
        frame.doc.root.layout.layout_dirty = true;
        frame.mark_layout_dirty();
        frame.update_frame();
        assert_eq!(by_id(&frame.doc.root, "t").layout.border_rect, before.0);
        assert_eq!(by_id(&frame.doc.root, "a").layout.content_rect, before.1);
    }

    #[test]
    fn collapsed_shared_half_borders_respect_cell_box_sizing_and_hidden() {
        for (sizing, hidden, expected) in [("content-box", false, 100.0),
            ("border-box", false, 80.0), ("content-box", true, 80.0)] {
            let html = format!(r#"<style>table{{border-collapse:collapse}}
                td{{width:40px;height:30px;padding:0;box-sizing:{sizing}}}
                #a{{border-right:20px solid red}} #b{{border-left:5px {} blue}}</style>
                <table id=t><tr><td id=a>x</td><td id=b>y</td></tr></table>"#,
                if hidden { "hidden" } else { "solid" });
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 500.0, 400.0);
            frame.update_frame();
            assert_eq!(by_id(&frame.doc.root, "t").layout.border_rect.w, expected, "{sizing}, hidden={hidden}");
            assert_eq!(by_id(&frame.doc.root, "a").layout.resolved_border_right, if hidden { 0.0 } else { 10.0 });
            assert_eq!(by_id(&frame.doc.root, "b").layout.resolved_border_left, if hidden { 0.0 } else { 10.0 });
        }
    }

    fn segments(html: &str) -> Vec<CollapsedBorderSegment> {
        let doc = crate::parse_html(html);
        let mut frame = crate::frame::EngineFrame::new(doc, 500.0, 400.0);
        frame.update_frame();
        fn collect(node: &WebCore, out: &mut Vec<CollapsedBorderSegment>) {
            out.extend(node.layout.collapsed_border_segments.iter().cloned());
            for child in &node.children { collect(child, out); }
        }
        let mut out = Vec::new();
        collect(&frame.doc.root, &mut out);
        out
    }

    #[test]
    fn collapsed_border_origin_precedence_includes_all_table_boxes() {
        let origins = ["td", "tr", "tbody", "col", "colgroup", "table"];
        for pair in origins.windows(2) {
            let html = format!(r#"<style>
                table {{ border-collapse:collapse }} td {{ width:80px; height:30px; padding:0 }}
                {} {{ border-top:3px solid blue }} {} {{ border-top:3px solid red }}
                </style><table><colgroup><col></colgroup><tbody><tr><td>x</td></tr></tbody></table>"#,
                pair[0], pair[1]);
            let edges = segments(&html);
            assert!(!edges.is_empty(), "{pair:?}");
            assert!(edges.iter().all(|edge| edge.axis == 0 && edge.color == Color::rgb(0,0,255)),
                "{pair:?}: {edges:?}");
        }
    }

    #[test]
    fn collapsed_column_borders_split_spanning_cell_edges_without_duplication() {
        let edges = segments(r#"<style>table {border-collapse:collapse}
            td {width:120px;height:30px;padding:0} col:first-child {border-top:3px solid red}
            col:last-child {border-top:5px solid blue}</style>
            <table><colgroup><col><col></colgroup><tr><td colspan=2>x</td></tr>
            <tr><td>Red column</td><td>Blue column</td></tr></table>"#);
        assert_eq!(edges.len(), 2, "{edges:?}");
        let red = edges.iter().find(|edge| edge.color == Color::rgb(255,0,0)).unwrap();
        let blue = edges.iter().find(|edge| edge.color == Color::rgb(0,0,255)).unwrap();
        assert!((red.rect.x + red.rect.w - blue.rect.x).abs() < 0.01);
        assert_eq!(red.width, 3.0);
        assert_eq!(blue.width, 5.0);
    }

    #[test]
    fn collapsed_col_span_styles_each_column_but_group_span_has_only_outer_edges() {
        for (element, expected) in [("col", 2), ("colgroup", 1)] {
            let html = format!("<style>table{{border-collapse:collapse}}td{{width:40px;height:30px;padding:0}}{element}{{border-right:5px solid red}}</style><table><{element} span=2><tr><td>x</td><td>y</td></tr></table>");
            let edges = segments(&html);
            assert_eq!(edges.len(), expected, "{element}: {edges:?}");
            assert!(edges.iter().all(|edge| edge.axis == 1 && edge.width == 5.0));
        }
    }

    #[test]
    fn collapsed_same_origin_ties_and_geometry_follow_table_direction() {
        for (direction, first_side, second_side) in [("ltr", "right", "left"), ("rtl", "left", "right")] {
            let edges = segments(&format!(r#"<style>table {{border-collapse:collapse;direction:{direction}}}
                td {{width:40px;height:30px;padding:0}}
                #first {{border-{first_side}:3px solid red}} #second {{border-{second_side}:3px solid blue}}
                </style><table><tr><td id=first>x</td><td id=second>y</td></tr></table>"#));
            assert_eq!(edges.len(), 1, "{direction}: {edges:?}");
            assert_eq!(edges[0].color, Color::rgb(255,0,0));
            assert_eq!(edges[0].axis, 1);
            assert!(edges[0].rect.x > 30.0 && edges[0].rect.x < 70.0, "{edges:?}");
        }
    }

    #[test]
    fn collapsed_hidden_group_border_suppresses_cell_and_row_candidates() {
        let edges = segments(r#"<style>table {border-collapse:collapse}
            tbody {border-top:1px hidden} tr {border-top:8px solid red}
            td {border-top:12px solid blue}</style><table><tbody><tr><td>x</td></tr></tbody></table>"#);
        assert!(edges.is_empty(), "{edges:?}");
    }

    #[test]
    fn collapsed_inset_outset_use_their_table_paint_styles() {
        for (source, expected) in [("inset", BorderStyle::Ridge), ("outset", BorderStyle::Groove)] {
            let edges = segments(&format!("<table style='border-collapse:collapse'><tr><td style='border-top:4px {source} red'>x</td></tr></table>"));
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].style, expected);
        }
    }

    #[test]
    fn collapsed_ragged_rows_keep_row_and_table_edges_over_missing_cells() {
        let edges = segments(r#"<style>table {border-collapse:collapse;border-bottom:5px solid blue}
            tr:first-child {border-bottom:3px solid red}
            td {width:40px;height:30px;padding:0}</style>
            <table><tr><td>x</td><td>y</td></tr><tr><td>z</td></tr></table>"#);
        for (color, width) in [(Color::rgb(255,0,0), 3.0), (Color::rgb(0,0,255), 5.0)] {
            let matching: Vec<_> = edges.iter().filter(|edge| edge.color == color).collect();
            assert_eq!(matching.len(), 2, "{edges:?}");
            assert!(matching.iter().all(|edge| edge.axis == 0 && edge.width == width));
            assert!((matching[0].rect.x + matching[0].rect.w - matching[1].rect.x).abs() < 0.01);
        }
    }
}

#[cfg(test)]
mod collapsed_work_tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static LEGACY: Cell<bool> = const { Cell::new(false) };
        static ORIGIN_HASHES: Cell<usize> = const { Cell::new(0) };
        static USED_ENTRIES: Cell<usize> = const { Cell::new(0) };
        static ROW_MOVES: Cell<usize> = const { Cell::new(0) };
        static ORIGIN_SLOTS: Cell<usize> = const { Cell::new(0) };
        static ORIGIN_ROWS_REFERENCE: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn legacy_enabled() -> bool { LEGACY.with(Cell::get) }

    pub(super) fn record_origin_slot() {
        ORIGIN_SLOTS.with(|count| count.set(count.get() + 1));
    }

    pub(super) fn origin_rows_reference() -> bool { ORIGIN_ROWS_REFERENCE.with(Cell::get) }

    fn with_origin_rows_reference<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { ORIGIN_ROWS_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(ORIGIN_ROWS_REFERENCE.with(|flag| flag.replace(enabled)));
        run()
    }

    pub(super) fn record_used_entry() {
        USED_ENTRIES.with(|count| count.set(count.get() + 1));
    }

    pub(super) fn record_row_moves(rows: usize) {
        ROW_MOVES.with(|count| count.set(count.get() + rows));
    }

    pub(super) fn legacy_order_rows(thead: Vec<RowRef>, tbody: Vec<RowRef>, tfoot: Vec<RowRef>) -> Vec<RowRef> {
        record_row_moves(thead.len() + tbody.len() + tfoot.len());
        let mut all = Vec::new();
        all.extend(thead);
        all.extend(tbody);
        all.extend(tfoot);
        all
    }

    fn with_legacy<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { LEGACY.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(enabled)));
        run()
    }

    pub(super) fn legacy_origins(grid: &[Vec<TableCellSlot>])
        -> Vec<((usize, usize), (usize, usize))> {
        let mut positions = std::collections::HashMap::new();
        let mut origins = Vec::new();
        for (r, row) in grid.iter().enumerate() {
            for (c, slot) in row.iter().enumerate() {
                if let Some(path) = slot.box_path {
                    ORIGIN_HASHES.with(|count| count.set(count.get() + 1));
                    if let std::collections::hash_map::Entry::Vacant(entry) = positions.entry(path) {
                        entry.insert((r, c));
                        origins.push((path, (r, c)));
                    }
                }
            }
        }
        origins
    }

    pub(super) fn legacy_used_borders(model: &CollapsedBorderModel, grid: &[Vec<TableCellSlot>])
        -> std::collections::HashMap<(usize, usize), [f32; 4]> {
        let mut borders = std::collections::HashMap::new();
        for (r, row) in grid.iter().enumerate() {
            for (c, slot) in row.iter().enumerate() {
                if let Some(path) = slot.box_path {
                    let widths: [f32; 4] = std::array::from_fn(|side|
                        model.edge_candidate(r, c, side).map_or(0.0, |border|
                            if matches!(border.style, BorderStyle::None | BorderStyle::Hidden) { 0.0 }
                            else { border.width / 2.0 }));
                    record_used_entry();
                    let used = borders.entry(path).or_insert([0.0f32; 4]);
                    for side in 0..4 { used[side] = used[side].max(widths[side]); }
                }
            }
        }
        borders
    }

    type Geometry = (String, Rect, Rect, Rect, [f32; 4], String);

    fn geometry(node: &WebCore, out: &mut Vec<Geometry>) {
        out.push((node.tag.clone(), node.layout.border_rect, node.layout.content_rect,
            node.layout.margin_rect, [node.layout.resolved_border_top,
                node.layout.resolved_border_right, node.layout.resolved_border_bottom,
                node.layout.resolved_border_left], format!("{:?}", node.layout.collapsed_border_segments)));
        for child in &node.children { geometry(child, out); }
    }

    #[test]
    fn collapsed_origin_rows_reuse_exact_order_with_fewer_slot_inspections() {
        for body in [
            "<tr><td colspan=64 rowspan=8></td></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr>",
            "<tr><td></td><td rowspan=3></td></tr><tr><td colspan=3 rowspan=2></td><td></td></tr><tr><td></td></tr>",
        ] {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&format!("<table id=t>{body}</table>"), 900.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut Vec::new());
            let (grid, count) = build_cell_grid_counted(table, &rows, &[]);
            let index = TableOriginRows::new(&grid, count);
            let measure = |indexed: bool| {
                ORIGIN_SLOTS.with(|visits| visits.set(0));
                let result = collapsed_cell_origins_with_rows(&grid, indexed.then_some(&index));
                (result, ORIGIN_SLOTS.with(Cell::get))
            };
            let (expected, scanned) = measure(false);
            let (actual, visited) = measure(true);
            assert_eq!(actual, expected);
            assert_eq!(visited, count);
            assert_eq!(scanned, grid.iter().map(Vec::len).sum::<usize>());
            assert!(visited < scanned);
        }
    }

    #[test]
    fn collapsed_origin_rows_reuse_preserves_cold_geometry_and_pixels() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        for direction in ["ltr", "rtl"] {
            for scale in [1.0, 2.0] {
                let source = format!("<style>body{{margin:0}}table{{width:80%;border:5px solid blue;border-collapse:collapse;direction:{direction}}}\
                    td{{border:3px solid red;padding:2px}}tr{{border:4px dashed blue}}\
                    colgroup{{border:6px double green}} i{{display:block;width:20px;height:12px;background:purple}}\
                    </style><table id=t><colgroup span=4></colgroup><tbody>\
                    <tr><td><i></i></td><td rowspan=3></td></tr>\
                    <tr><td id=span colspan=3 rowspan=2><i></i></td><td style='border-left:8px hidden'></td></tr>\
                    <tr><td><i></i></td></tr></tbody></table>");
                let run = |reference| with_origin_rows_reference(reference, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    let mut doc = renderer.load_html_vp(&source, 480.0, 240.0);
                    let mut snapshots = Vec::new();
                    for (width, mutate) in [(480.0, false), (260.0, false), (480.0, true)] {
                        if mutate {
                            let table = crate::dom::query_selector_mut(&mut doc.root, "#t").unwrap();
                            std::sync::Arc::make_mut(&mut table.style).border_top_width = CssLength::Px(11.0);
                            let span = doc.get_element_by_id("span").unwrap();
                            doc.set_attribute(span, "colspan", "2");
                        }
                        doc.root.layout.layout_dirty = true;
                        renderer.layout_engine().layout_no_cascade(&mut doc, width);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        let mut layout = Vec::new();
                        geometry(&doc.root, &mut layout);
                        snapshots.push((layout, pixels.data().to_vec()));
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "direction={direction} DPR={scale}");
            }
        }
    }

    #[test]
    fn ordered_row_collection_reuses_bucket_without_reordering() {
        for (body, expected_moves) in [
            ("<tbody><tr><td></td></tr><tr><td></td></tr><tr><td></td></tr></tbody>", 0),
            ("<tfoot><tr><td></td></tr></tfoot>", 0),
            ("<tfoot><tr><td></td></tr></tfoot><tbody><tr><td></td></tr></tbody><thead><tr><th></th></tr></thead>", 2),
            ("<tfoot><tr><td></td></tr></tfoot><tbody><tr><td></td></tr><tr><td></td></tr></tbody>", 1),
        ] {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&format!("<table id=t>{body}</table>"), 500.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let collect = |legacy| with_legacy(legacy, || {
                ROW_MOVES.with(|count| count.set(0));
                let mut absolute = Vec::new();
                let mut captions = Vec::new();
                let mut columns = Vec::new();
                let rows = collect_rows(table, &mut absolute, &mut captions, &mut columns);
                let paths: Vec<_> = rows.iter().map(|row| (row.child_idx, row.grandchild_idx)).collect();
                (paths, absolute, captions, columns, ROW_MOVES.with(Cell::get))
            });
            let legacy = collect(true);
            let optimized = collect(false);
            assert_eq!(optimized.0, legacy.0);
            assert_eq!(optimized.1, legacy.1);
            assert_eq!(optimized.2, legacy.2);
            assert_eq!(optimized.3, legacy.3);
            assert_eq!(legacy.4, legacy.0.len());
            assert_eq!(optimized.4, expected_moves);
        }
    }

    #[test]
    fn collapsed_span_ownership_matches_legacy_and_hashes_once_per_run() {
        for body in [
            "<tr><td colspan=64 rowspan=8></td></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr><tr></tr>",
            "<tr><td></td><td rowspan=3></td></tr><tr><td colspan=3 rowspan=2></td><td></td></tr><tr><td></td></tr>",
            "<thead><tr><th colspan=3></th></tr></thead><tbody><tr><td rowspan=0></td><td colspan=2></td></tr><tr><td></td></tr></tbody><tfoot><tr><td colspan=3></td></tr></tfoot>",
        ] {
            let html = format!("<style>table{{border-collapse:collapse}}td,th{{border:3px solid black}}</style><table id=t>{body}</table>");
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&html, 900.0);
            let table = crate::dom::query_selector(&doc.root, "#t").unwrap();
            let mut columns = Vec::new();
            let rows = collect_rows(table, &mut Vec::new(), &mut Vec::new(), &mut columns);
            let grid = build_cell_grid(table, &rows, &columns);
            let origins = with_legacy(false, || collapsed_cell_origins(&grid));
            assert_eq!(origins, legacy_origins(&grid));
            let mut seen = std::collections::HashSet::new();
            for &(path, (r, c)) in &origins {
                let slot = &grid[r][c];
                assert!(seen.insert(path), "split spans must have exactly one origin");
                assert_eq!(slot.owner_col, c);
                assert!(slot.is_origin(r, c));
                assert!(slot.owner_col + slot.colspan <= grid[r].len());
                assert!(r + slot.rowspan <= grid.len());
            }
            let occupied = grid.iter().flatten().filter(|slot| slot.box_path.is_some()).count();
            let runs: usize = grid.iter().map(|row| row.iter().enumerate().filter(|&(c, slot)|
                slot.box_path.is_some() && (c == 0 || row[c - 1].box_path != slot.box_path)).count()).sum();
            let mut measure = |legacy| with_legacy(legacy, || {
                ORIGIN_HASHES.with(|count| count.set(0));
                USED_ENTRIES.with(|count| count.set(0));
                let font = ComputedStyle::INITIAL_FONT_SIZE_PX;
                let model = CollapsedBorderModel::new(renderer.layout_engine(), table,
                    &rows, &grid, &columns, font, font, 900.0);
                (model.used_cell_borders, model.used_table_borders,
                    ORIGIN_HASHES.with(Cell::get), USED_ENTRIES.with(Cell::get))
            });
            let legacy = measure(true);
            let optimized = measure(false);
            assert_eq!(optimized.0, legacy.0);
            assert_eq!(optimized.1, legacy.1);
            assert_eq!(legacy.2, occupied);
            assert_eq!(optimized.2, 0);
            assert_eq!(legacy.3, occupied);
            assert_eq!(optimized.3, runs);
        }
    }

    #[test]
    fn collapsed_owner_border_work_has_exact_layout_and_segment_parity() {
        for direction in ["ltr", "rtl"] {
            for mode in ["horizontal-tb", "vertical-rl"] {
                for layout in ["auto", "fixed"] {
                    for width in ["auto", "420px", "65%"] {
                        let html = format!(r#"<style>body{{margin:0;writing-mode:{mode}}}
                            table{{border-collapse:collapse;direction:{direction};table-layout:{layout}}}
                            #t{{width:{width}}} td,th{{padding:2%;border:3px solid red}}
                            tbody{{border:5px dashed blue}} colgroup{{border:7px double green}}
                            caption{{width:100px;height:14px}} #hidden{{border-left:9px hidden}}
                            #anonymous{{display:table}} #orphan{{display:table-cell}}
                            </style><table id=t><caption>Caption</caption><colgroup span=4></colgroup>
                            <thead><tr><th colspan=4><img width=70 height=10></th></tr></thead>
                            <tbody><tr><td><img width=20 height=10></td><td rowspan=3></td></tr>
                            <tr><td colspan=3 rowspan=2><table><tr><td style="width:30%"><img width=40 height=18></td>
                            <td><img width=30 height=12></td></tr></table></td><td id=hidden></td></tr>
                            <tr><td></td></tr></tbody><tfoot><tr><td colspan=4></td></tr></tfoot></table>
                            <div id=anonymous><form style="display:contents"><div id=orphan><img width=32 height=8></div></form></div>"#);
                        let measure = |legacy| with_legacy(legacy, || {
                            let mut renderer = crate::Renderer::new();
                            let mut doc = renderer.load_html(&html, 900.0);
                            let mut snapshots = Vec::new();
                            for viewport in [900.0, 600.0, 900.0] {
                                doc.root.layout.layout_dirty = true;
                                renderer.layout_engine().layout(&mut doc, viewport);
                                geometry(&doc.root, &mut snapshots);
                            }
                            snapshots
                        });
                        assert_eq!(measure(false), measure(true), "{direction}/{mode}/{layout}/{width}");
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BorderOrigin { Table, ColumnGroup, Column, RowGroup, Row, Cell }
#[derive(Clone, Copy)]
struct BorderCandidate {
    path: Option<(usize, usize)>,
    width: f32,
    style: BorderStyle,
    color: Color,
    origin: BorderOrigin,
    position: (usize, usize),
}

fn border_candidates(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32,
    root_font_px: f32, containing_w: f32, path: Option<(usize, usize)>,
    origin: BorderOrigin, position: (usize, usize),
) -> [BorderCandidate; 4] {
    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let rb = engine.res_box(&node.style, font_px, containing_w, root_font_px);
    let widths = [rb.border_top, rb.border_right, rb.border_bottom, rb.border_left];
    let styles = [node.style.border_top_style, node.style.border_right_style,
        node.style.border_bottom_style, node.style.border_left_style];
    let colors = [node.style.border_top_color, node.style.border_right_color,
        node.style.border_bottom_color, node.style.border_left_color];
    std::array::from_fn(|side| BorderCandidate {
        path, width: widths[side], style: styles[side], color: colors[side], origin, position,
    })
}

fn winning_border(a: BorderCandidate, b: BorderCandidate) -> BorderCandidate {
    let a_wins = border_wins(a.width, a.style, b.width, b.style);
    let b_wins = border_wins(b.width, b.style, a.width, a.style);
    if if a_wins && b_wins {
        a.origin > b.origin || (a.origin == b.origin && a.position <= b.position)
    } else { a_wins } {
        a
    } else {
        b
    }
}


struct CollapsedBorderModel {
    paths: Vec<(usize, usize)>,
    candidates: std::collections::HashMap<(usize, usize), [BorderCandidate; 4]>,
    table_candidates: [BorderCandidate; 4],
    rows: Vec<[BorderCandidate; 4]>,
    groups: Vec<Option<(usize, usize, [BorderCandidate; 4])>>,
    columns: Vec<Option<(usize, usize, [BorderCandidate; 4])>>,
    column_groups: Vec<Option<(usize, usize, [BorderCandidate; 4])>>,
    num_rows: usize,
    num_cols: usize,
    rtl: bool,
    horizontal_edges: Vec<Vec<Option<BorderCandidate>>>,
    vertical_edges: Vec<Vec<Option<BorderCandidate>>>,
    used_cell_borders: std::collections::HashMap<(usize, usize), [f32; 4]>,
    used_table_borders: [f32; 4],
}

#[cfg(test)]
fn collapsed_cell_origins(grid: &[Vec<TableCellSlot>]) -> Vec<((usize, usize), (usize, usize))> {
    collapsed_cell_origins_with_rows(grid, None)
}

fn collapsed_cell_origins_with_rows(grid: &[Vec<TableCellSlot>], rows: Option<&TableOriginRows>)
    -> Vec<((usize, usize), (usize, usize))> {
    #[cfg(test)]
    if collapsed_work_tests::legacy_enabled() {
        return collapsed_work_tests::legacy_origins(grid);
    }
    let capacity = match rows {
        Some(TableOriginRows::Sparse { columns, .. }) => columns.len(),
        Some(TableOriginRows::Dense) => grid.len() * grid.first().map_or(0, Vec::len),
        _ => 0,
    };
    let mut origins = Vec::with_capacity(capacity);
    if let Some(rows) = rows {
        for r in 0..grid.len() {
            for c in rows.columns(grid, r) {
                #[cfg(test)]
                collapsed_work_tests::record_origin_slot();
                if let Some(path) = grid[r][c].box_path { origins.push((path, (r, c))); }
            }
        }
        return origins;
    }
    for (r, row) in grid.iter().enumerate() {
        for (c, slot) in row.iter().enumerate() {
            #[cfg(test)]
            collapsed_work_tests::record_origin_slot();
            if !slot.is_origin(r, c) { continue; }
            let Some(path) = slot.box_path else { continue; };
            origins.push((path, (r, c)));
        }
    }
    origins
}

impl CollapsedBorderModel {
    fn new(engine: &LayoutEngine, node: &WebCore, row_refs: &[RowRef],
        grid: &[Vec<TableCellSlot>], col_indices: &[(usize, Option<usize>)],
        font_px: f32, root_font_px: f32, containing_w: f32) -> Self {
        Self::new_with_origin_rows(engine, node, row_refs, grid, col_indices,
            font_px, root_font_px, containing_w, None)
    }

    fn new_with_origin_rows(engine: &LayoutEngine, node: &WebCore, row_refs: &[RowRef],
        grid: &[Vec<TableCellSlot>], col_indices: &[(usize, Option<usize>)],
        font_px: f32, root_font_px: f32, containing_w: f32, rows: Option<&TableOriginRows>) -> Self {
        #[cfg(test)]
        let rows = if collapsed_work_tests::origin_rows_reference() { None } else { rows };
        let num_rows = grid.len();
        let num_cols = grid.first().map_or(0, Vec::len);
        let origins = collapsed_cell_origins_with_rows(grid, rows);
        let paths = origins.iter().map(|&(path, _)| path).collect();
        let candidates: std::collections::HashMap<_, _> = origins.iter().map(|&(path, position)| {
            let row = row_ref(node, &row_refs[path.0]);
            let row_font_px = row.style.font_size_px(font_px, root_font_px);
            (path, border_candidates(engine, &row.children[path.1], row_font_px,
                root_font_px, containing_w, Some(path), BorderOrigin::Cell,
                position))
        }).collect();
        let table_candidates = border_candidates(engine, node, font_px,
            root_font_px, containing_w, None, BorderOrigin::Table, (0, 0));
        let rows: Vec<_> = row_refs.iter().enumerate().map(|(r, rr)| {
            let row = row_ref(node, rr);
            border_candidates(engine, row, font_px, root_font_px, containing_w,
                None, BorderOrigin::Row, (r, 0))
        }).collect();
        let mut group_bounds = std::collections::HashMap::new();
        for (r, rr) in row_refs.iter().enumerate() {
            group_bounds.entry(rr.child_idx).or_insert((r, r)).1 = r;
        }
        let mut group_cache = std::collections::HashMap::new();
        let groups: Vec<_> = row_refs.iter().map(|rr| {
            let group = &node.children[rr.child_idx];
            (rr.grandchild_idx.is_some() && is_table_row_group_display(group.style.display)).then(|| {
                *group_cache.entry(rr.child_idx).or_insert_with(|| {
                    let (start, end) = group_bounds[&rr.child_idx];
                    (start, end, border_candidates(engine, group, font_px, root_font_px,
                        containing_w, None, BorderOrigin::RowGroup, (start, 0)))
                })
            })
        }).collect();
        let mut columns = vec![None; num_cols];
        let mut column_groups = vec![None; num_cols];
        let mut column_group_ranges = std::collections::HashMap::new();
        let mut c = 0;
        for &(i, j) in col_indices {
            if c >= num_cols { break; }
            let group = &node.children[i];
            let column = j.map(|j| &group.children[j]).unwrap_or(group);
            let span = column_span_attribute(column, "span").min(num_cols - c);
            let end = c + span - 1;
            if column.style.display == Display::TableColumn {
                let borders = border_candidates(engine, column, font_px, root_font_px,
                    containing_w, None, BorderOrigin::Column, (0, c));
                for (track, entry) in columns.iter_mut().enumerate().take(end + 1).skip(c) {
                    let mut borders = borders;
                    for border in &mut borders { border.position.1 = track; }
                    *entry = Some((track, track, borders));
                }
            }
            if group.style.display == Display::TableColumnGroup {
                let range = column_group_ranges.entry(i).or_insert_with(|| (c, end,
                    border_candidates(engine, group, font_px, root_font_px,
                        containing_w, None, BorderOrigin::ColumnGroup, (0, c))));
                range.1 = end;
                column_groups[c..=end].fill(Some(i));
            }
            c += span;
        }
        let column_groups: Vec<_> = column_groups.into_iter()
            .map(|group| group.map(|i| column_group_ranges[&i])).collect();
        let rtl = node.style.direction == Direction::RTL;

        let mut model = Self { paths, candidates, table_candidates, rows, groups, columns, column_groups,
            num_rows, num_cols, rtl, horizontal_edges: Vec::new(), vertical_edges: Vec::new(),
            used_cell_borders: std::collections::HashMap::new(), used_table_borders: [0.0; 4] };
        if num_rows == 0 || num_cols == 0 { return model; }
        model.horizontal_edges = (0..=num_rows).map(|r| (0..num_cols).map(|c| {
            if r == num_rows { model.resolve_edge_candidate(grid, r - 1, c, 2) }
            else { model.resolve_edge_candidate(grid, r, c, 0) }
        }).collect()).collect();
        let inline_start = if rtl { 1 } else { 3 };
        let inline_end = if rtl { 3 } else { 1 };
        model.vertical_edges = (0..num_rows).map(|r| (0..=num_cols).map(|c| {
            if c == num_cols { model.resolve_edge_candidate(grid, r, c - 1, inline_end) }
            else { model.resolve_edge_candidate(grid, r, c, inline_start) }
        }).collect()).collect();
        let half_width = |border: Option<BorderCandidate>| border.map_or(0.0, |border|
            if matches!(border.style, BorderStyle::None | BorderStyle::Hidden) { 0.0 }
            else { border.width / 2.0 });
        model.used_cell_borders = model.collect_used_cell_borders(grid, &origins);
        for r in 0..num_rows {
            model.used_table_borders[inline_start] = model.used_table_borders[inline_start]
                .max(half_width(model.edge_candidate(r, 0, inline_start)));
            model.used_table_borders[inline_end] = model.used_table_borders[inline_end]
                .max(half_width(model.edge_candidate(r, num_cols - 1, inline_end)));
        }
        for c in 0..num_cols {
            model.used_table_borders[0] = model.used_table_borders[0].max(half_width(model.edge_candidate(0, c, 0)));
            model.used_table_borders[2] = model.used_table_borders[2].max(half_width(model.edge_candidate(num_rows - 1, c, 2)));
        }
        model
    }

    fn collect_used_cell_borders(&self, grid: &[Vec<TableCellSlot>],
        origins: &[((usize, usize), (usize, usize))])
        -> std::collections::HashMap<(usize, usize), [f32; 4]> {
        #[cfg(test)]
        if collapsed_work_tests::legacy_enabled() {
            return collapsed_work_tests::legacy_used_borders(self, grid);
        }
        let mut borders = std::collections::HashMap::with_capacity(origins.len());
        for (r, row) in grid.iter().enumerate() {
            let mut c = 0;
            while c < row.len() {
                let Some(path) = row[c].box_path else { c += 1; continue; };
                let start = c;
                c += 1;
                while c < row.len() && row[c].box_path == Some(path) { c += 1; }
                // Merge one contiguous ownership run, not one hash lookup per
                // column. Scanning the grid keeps malformed overlaps linear.
                #[cfg(test)]
                collapsed_work_tests::record_used_entry();
                let used = borders.entry(path).or_insert([0.0f32; 4]);
                for cc in start..c {
                    for (side, width) in used.iter_mut().enumerate() {
                        let half = self.edge_candidate(r, cc, side).map_or(0.0, |border|
                            if matches!(border.style, BorderStyle::None | BorderStyle::Hidden) { 0.0 }
                            else { border.width / 2.0 });
                        *width = width.max(half);
                    }
                }
            }
        }
        borders
    }

    fn internal_candidate(&self, r: usize, c: usize, side: usize, mut winner: BorderCandidate) -> BorderCandidate {
        let (num_rows, num_cols) = (self.num_rows, self.num_cols);
        let inline_start = if self.rtl { 1 } else { 3 };
        let inline_end = if self.rtl { 3 } else { 1 };
        let (rows, groups, columns, column_groups, table_candidates) =
            (&self.rows, &self.groups, &self.columns, &self.column_groups, &self.table_candidates);

        let edge = |start: usize, end: usize, index: usize| match side {
            0 => index == start,
            2 => index == end,
            _ => false,
        };
        let row_edge = side == 0 || side == 2
            || (side == inline_start && c == 0) || (side == inline_end && c + 1 == num_cols);
        if row_edge { winner = winning_border(winner, rows[r][side]); }
        if let Some((start, end, borders)) = groups[r]
            && (edge(start, end, r) || (side == inline_start && c == 0)
                || (side == inline_end && c + 1 == num_cols)) {
            winner = winning_border(winner, borders[side]);
        }
        let column_edge = |start, end| (side == 0 && r == 0) || (side == 2 && r + 1 == num_rows)
            || (side == inline_start && c == start) || (side == inline_end && c == end);
        if let Some((start, end, borders)) = columns[c] && column_edge(start, end) {
            winner = winning_border(winner, borders[side]);
        }
        if let Some((start, end, borders)) = column_groups[c] && column_edge(start, end) {
            winner = winning_border(winner, borders[side]);
        }
        if (side == 0 && r == 0) || (side == 2 && r + 1 == num_rows)
            || (side == inline_start && c == 0) || (side == inline_end && c + 1 == num_cols) {
            winner = winning_border(winner, table_candidates[side]);
        }
        winner
    }

    fn edge_candidate(&self, r: usize, c: usize, side: usize) -> Option<BorderCandidate> {
        match side {
            0 => self.horizontal_edges[r][c],
            2 => self.horizontal_edges[r + 1][c],
            side => self.vertical_edges[r][c + usize::from(side == if self.rtl { 3 } else { 1 })],
        }
    }

    fn resolve_edge_candidate(&self, grid: &[Vec<TableCellSlot>], r: usize, c: usize, side: usize) -> Option<BorderCandidate> {
        let path = grid[r][c].box_path;
        let candidate = |r: usize, c: usize, side: usize| {
            let mut border = self.table_candidates[side];
            border.width = 0.0;
            border.style = BorderStyle::None;
            if let Some(path) = grid[r][c].box_path {
                border = self.candidates[&path][side];
            }
            self.internal_candidate(r, c, side, border)
        };
        let inline_end = if self.rtl { 3 } else { 1 };
        let neighbor = match side {
            0 if r > 0 => Some((r - 1, c, 2)),
            2 if r + 1 < self.num_rows => Some((r + 1, c, 0)),
            side if side == inline_end && c + 1 < self.num_cols => Some((r, c + 1, 4 - side)),
            side if side != inline_end && (side == 1 || side == 3) && c > 0 => Some((r, c - 1, 4 - side)),
            _ => None,
        };
        let border = candidate(r, c, side);
        if let Some((nr, nc, opposite)) = neighbor {
            if path.is_some() && path == grid[nr][nc].box_path {
                return None;
            }
            Some(winning_border(border, candidate(nr, nc, opposite)))
        } else {
            Some(border)
        }
    }

}

fn resolve_collapsed_borders(
    node: &mut WebCore,
    row_refs: &[RowRef],
    col_widths: &[f32],
    col_x: &[f32],
    model: &CollapsedBorderModel,
) {
    let (num_rows, num_cols) = (model.num_rows, model.num_cols);
    let rtl = model.rtl;
    let inline_start = if rtl { 1 } else { 3 };
    let inline_end = if rtl { 3 } else { 1 };

    fn add_segment(
        node: &mut WebCore,
        row_refs: &[RowRef],
        winner: BorderCandidate,
        rect: Rect,
        axis: u8,
    ) {
        if winner.width <= 0.0 || matches!(winner.style, BorderStyle::None | BorderStyle::Hidden) {
            return;
        }
        let segment = CollapsedBorderSegment {
            rect,
            width: winner.width,
            color: winner.color,
            style: match winner.style {
                BorderStyle::Inset => BorderStyle::Ridge,
                BorderStyle::Outset => BorderStyle::Groove,
                style => style,
            },
            axis,
        };
        if let Some((ri, ci)) = winner.path {
            row_ref_mut(node, &row_refs[ri]).children[ci]
                .layout
                .collapsed_border_segments
                .push(segment);
        } else {
            node.layout.collapsed_border_segments.push(segment);
        }
    }

    let paths = &model.paths;
    let row_rects: Vec<_> = row_refs.iter().map(|rr| row_ref(node, rr).layout.border_rect).collect();
    let track_rect = |r: usize, c: usize| {
        let row = row_rects[r];
        Rect::new(row.x + if rtl { row.w - col_x[c] - col_widths[c] } else { col_x[c] },
            row.y, col_widths[c], row.h)
    };
    node.layout.collapsed_border_segments.clear();
    for &(ri, ci) in paths {
        row_ref_mut(node, &row_refs[ri]).children[ci]
            .layout
            .collapsed_border_segments
            .clear();
    }

    // Horizontal edges: between row r bottom and row r+1 top
    for r in 0..num_rows.saturating_sub(1) {
        for c in 0..num_cols {
            let Some(winner) = model.edge_candidate(r, c, 2) else { continue; };
            let top_rect = track_rect(r, c);
            let bot_rect = track_rect(r + 1, c);
            let x1 = top_rect.x.max(bot_rect.x);
            let x2 = (top_rect.x + top_rect.w).min(bot_rect.x + bot_rect.w);
            if x2 <= x1 {
                continue;
            }
            let y = top_rect.y + top_rect.h - winner.width / 2.0;
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(x1, y, x2 - x1, winner.width),
                0,
            );
        }
    }

    // Vertical edges: between col c right and col c+1 left
    for r in 0..num_rows {
        for c in 0..num_cols.saturating_sub(1) {
            let Some(winner) = model.edge_candidate(r, c, inline_end) else { continue; };
            let left_rect = track_rect(r, c);
            let right_rect = track_rect(r, c + 1);
            let y1 = left_rect.y.max(right_rect.y);
            let y2 = (left_rect.y + left_rect.h).min(right_rect.y + right_rect.h);
            if y2 <= y1 {
                continue;
            }
            let x = if rtl { left_rect.x } else { left_rect.x + left_rect.w } - winner.width / 2.0;
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(x, y1, winner.width, y2 - y1),
                1,
            );
        }
    }

    // Top row
    for c in 0..num_cols {
        if let Some(winner) = model.edge_candidate(0, c, 0) {
            let rect = track_rect(0, c);
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(rect.x, rect.y - winner.width / 2.0, rect.w, winner.width),
                0,
            );
        }
    }
    // Bottom row
    for c in 0..num_cols {
        if let Some(winner) = model.edge_candidate(num_rows - 1, c, 2) {
            let rect = track_rect(num_rows - 1, c);
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(
                    rect.x,
                    rect.y + rect.h - winner.width / 2.0,
                    rect.w,
                    winner.width,
                ),
                0,
            );
        }
    }
    // Left column
    for r in 0..num_rows {
        if let Some(winner) = model.edge_candidate(r, 0, inline_start) {
            let rect = track_rect(r, 0);
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(if rtl { rect.x + rect.w } else { rect.x } - winner.width / 2.0,
                    rect.y, winner.width, rect.h),
                1,
            );
        }
    }
    // Right column
    for r in 0..num_rows {
        if let Some(winner) = model.edge_candidate(r, num_cols - 1, inline_end) {
            let rect = track_rect(r, num_cols - 1);
            add_segment(
                node,
                row_refs,
                winner,
                Rect::new(
                    if rtl { rect.x } else { rect.x + rect.w } - winner.width / 2.0,
                    rect.y,
                    winner.width,
                    rect.h,
                ),
                1,
            );
        }
    }

}

// ─── Helpers ─────────────────────────────────────────────────────────────────

fn shift_children_y(children: &mut Vec<WebCore>, dy: f32) {
    for child in children.iter_mut() {
        shift_rects(child, 0.0, dy);
    }
}

fn clear_dirty(node: &mut WebCore) {
    node.layout.layout_dirty = false;
    for child in &mut node.children {
        clear_dirty(child);
    }
}

fn publish_table_scroll_extents(engine: &LayoutEngine, node: &mut WebCore) {
    // Internal table boxes own tracks/cells, not stale paragraph fragments.
    // Rebuild from final children: neither an old measurement nor the wrapper
    // width alone is an authoritative overflow bound (captions may extend it).
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.inline_input_key = 0;
    let rect = node.layout.content_rect;
    let (width, height) = super::scroll_extents_from_children(
        engine, node, rect.x, rect.y, rect.w, rect.h,
    );
    node.layout.scroll_width = width;
    node.layout.scroll_height = height;
    let scrollport_width = node.scrollport_content_width();
    super::clamp_scroll_offsets(node, scrollport_width, rect.h);
}

fn assign_track_box(node: &mut WebCore, rect: Rect) {
    node.layout.content_rect = rect;
    node.layout.padding_rect = rect;
    node.layout.border_rect = rect;
    node.layout.margin_rect = rect;
    node.layout.resolved_content_width = rect.w;
    node.layout.scroll_width = rect.w;
    node.layout.scroll_height = rect.h;
}

fn finish_table(
    node: &mut WebCore,
    rbox: &ResolvedBox,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
) -> f32 {
    let ch = content_h.max(0.0);
    crate::layout::block::build_box_rects(
        node, rbox, content_x, content_y, content_w, ch,
        rbox.margin_left, rbox.margin_right,
    );
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    node.layout.baseline = content_y + ch;
    node.layout.margin_rect.h
}
