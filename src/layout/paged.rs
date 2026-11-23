//! Paged media (css-page-3 §3, css-break-3 §2): the root flow fragments
//! into pages through the multicol fragmentation machinery
//! (`block::layout_columns`, `SplitFlow`, `PlannedLineColumns`), a page
//! being one more kind of fragmentainer.
//!
//! The page flow is one column of the page area's width whose rows have the
//! page area's height, wrap, and sit on a pitch with no gap
//! (css-multicol-2 §4.2). Page `k` is then the band `[kH, (k+1)H)` of one
//! continuous flow, so absolutely positioned boxes, `vh` and fixed boxes keep
//! their ordinary document coordinates, and painting page `k` is replaying
//! the document's one display list scrolled to `kH`.
//!
//! Only the print path pays: with `LayoutEngine::paged` unset, nothing here
//! runs.

use super::{Constraints, LayoutEngine};
use crate::types::*;
use std::cell::Cell;

/// Print settings: the page box for `size: auto` and the page margins no
/// `@page` rule declares (top, right, bottom, left), in CSS px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSetup {
    pub size: (f32, f32),
    pub margin: [f32; 4],
    /// The printer's safe printable inset (top, right, bottom, left), which
    /// `page-margin-safety` applies (csswg-drafts PR 13190, tentative).
    pub inset: [f32; 4],
}

impl PageSetup {
    /// The WPT print-reftest settings: a 5in × 3in page with 0.5in margins
    /// (`docs/writing-tests/print-reftests.md`) and no safe inset unless a
    /// test's `safe-printable-inset` meta sets one.
    pub const WPT_PRINT: Self = Self { size: (480.0, 288.0), margin: [48.0; 4], inset: [0.0; 4] };
}

/// One page of a paged layout.
#[derive(Clone, Debug, PartialEq)]
pub struct PageBox {
    /// The used page name (css-page-3 §5.1).
    pub name: Option<String>,
    /// Page box size, px.
    pub size: (f32, f32),
    /// Page margins: top, right, bottom, left.
    pub margin: [f32; 4],
    /// The page box's border plus padding: top, right, bottom, left.
    pub edges: [f32; 4],
    /// The page context's property declarations (`page_box_style`).
    pub declarations: Vec<(String, String)>,
    /// The page-margin boxes' declarations (`ResolvedPage::margin_boxes`).
    pub margin_boxes: Vec<(String, Vec<(String, String)>)>,
    /// Top of this page's area in the page flow (document coordinates).
    pub flow_top: f32,
    /// The page context's counters (`page_counters`), `page` included.
    pub counters: Vec<(String, i32)>,
    /// Ordinary document counter stacks at the start of this page.
    document_counters: crate::css::cascade::PageCounterValues,
    /// The printer's safe printable inset (`PageSetup::inset`).
    pub inset: [f32; 4],
}

/// The pages a paged layout produced, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PagedLayout {
    /// The page area every page's content was laid out in (the viewport).
    pub area: (f32, f32),
    pub pages: Vec<PageBox>,
}

/// The page areas of the page flow's pages, when they are not all the
/// first page's (css-break-3 §4: fragmentainers of varying size; css-page-3
/// §3.4): page `k` is `areas[k]`, starting at `tops[k]` in the flow. Past the
/// table only `:left`/`:right` alternate (the table runs past the last
/// named-page start and the first page), so its last two pages repeat.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PageAreas {
    areas: Vec<(f32, f32)>,
    tops: Vec<f32>,
}

impl PageAreas {
    /// `areas` holds at least three pages (padded with its last).
    pub(crate) fn new(mut areas: Vec<(f32, f32)>) -> Self {
        while areas.len() < 3 { areas.push(areas.last().copied().unwrap_or_default()); }
        let mut tops = Vec::with_capacity(areas.len() + 1);
        let mut top = 0.0f32;
        for area in &areas {
            tops.push(top);
            top += area.1.max(0.0);
        }
        tops.push(top);
        Self { areas, tops }
    }
    /// The first page of the repeating pair, and the pair's height.
    fn cycle(&self) -> (usize, f32) {
        let base = self.areas.len() - 2;
        (base, self.areas[base].1.max(0.0) + self.areas[base + 1].1.max(0.0))
    }
    pub(crate) fn area(&self, page: usize) -> (f32, f32) {
        let (base, _) = self.cycle();
        if page < self.areas.len() { self.areas[page] } else { self.areas[base + (page - base) % 2] }
    }
    pub(crate) fn height(&self, page: usize) -> f32 { self.area(page).1.max(0.0) }
    /// Top of page `page` in the flow.
    pub(crate) fn top(&self, page: usize) -> f32 {
        if page < self.tops.len() { return self.tops[page]; }
        let (base, pair) = self.cycle();
        let rel = page - base;
        self.tops[base] + (rel / 2) as f32 * pair + if rel % 2 == 1 { self.areas[base].1.max(0.0) } else { 0.0 }
    }
    /// The page holding flow position `y` (a page end belongs to the next).
    pub(crate) fn page_at(&self, y: f32) -> usize {
        let y = y + 0.01;
        let n = self.areas.len();
        if y < self.tops[n] {
            return self.tops[1..=n].partition_point(|&top| top <= y).min(n - 1);
        }
        let (base, pair) = self.cycle();
        if pair <= 0.0 { return n; }
        let rel = y - self.tops[base];
        let cycles = (rel / pair).floor().max(0.0);
        let rest = rel - cycles * pair;
        base + 2 * cycles as usize + usize::from(rest >= self.areas[base].1.max(0.0))
    }
}

/// What `layout_page_flow` leaves for `paginate`: the page rows its flow
/// filled, the bottom of its scrollable overflow, and the pages where each
/// named-page break put its page name (css-page-3 §5.1).
#[derive(Clone, Debug, Default)]
pub(crate) struct PageFlow {
    pub rows: usize,
    pub extent: f32,
    pub starts: Vec<(usize, Option<String>)>,
    pub blank_pages: Vec<usize>,
    deferred_anchors: Vec<u32>,
    /// The pages' areas when they differ (`PageAreas`), else every page is
    /// the first one's.
    pub areas: Option<std::sync::Arc<PageAreas>>,
}

/// Page-context descriptors (css-page-3 §5–§7), which are not properties
/// of the page box.
fn is_page_descriptor(name: &str) -> bool {
    matches!(name, "size" | "page-orientation" | "page-margin-safety" | "marks" | "bleed" | "width" | "height"
        | "margin-top" | "margin-right" | "margin-bottom" | "margin-left")
}

/// The page box's style from its page context's declarations, those
/// `filter` keeps (css-page-3 §3.3: properties such as `background`,
/// `border`, `padding` and `color` apply to the page box). `color` applies
/// first, since `currentcolor` borders read it.
pub fn page_box_style(declarations: &[(String, String)], filter: &dyn Fn(&str) -> bool) -> ComputedStyle {
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "display", "block");
    let color = declarations.iter().filter(|(name, _)| name == "color");
    let rest = declarations.iter().filter(|(name, _)| name != "color" && !is_page_descriptor(name) && filter(name));
    for (name, value) in color.chain(rest) {
        crate::css::apply_property(&mut style, name, value);
    }
    style
}

fn is_page_edge(name: &str) -> bool { name.starts_with("border") || name.starts_with("padding") }

fn page_border_widths(border: &BorderGroup) -> [f32; 4] {
    let line = |width: &CssLength, line: BorderStyle| {
        if matches!(line, BorderStyle::None | BorderStyle::Hidden) { 0.0 }
        else { width.resolve(16.0, 0.0, 16.0).max(0.0) }
    };
    [
        line(&border.border_top_width, border.border_top_style),
        line(&border.border_right_width, border.border_right_style),
        line(&border.border_bottom_width, border.border_bottom_style),
        line(&border.border_left_width, border.border_left_style),
    ]
}

/// The page box's border plus padding (top, right, bottom, left).
/// Percentages refer to the page box's width for horizontal edges and its
/// height for vertical ones, as its margins do (css-page-3 §5.3).
fn page_box_edges(declarations: &[(String, String)], size: (f32, f32)) -> [f32; 4] {
    if !declarations.iter().any(|(name, _)| is_page_edge(name)) { return [0.0; 4]; }
    let style = page_box_style(declarations, &is_page_edge);
    let [top, right, bottom, left] = page_border_widths(&style.border);
    let spacing = &style.spacing;
    let pad = |length: &CssLength, basis: f32| length.resolve(16.0, basis, 16.0).max(0.0);
    [top + pad(&spacing.padding_top, size.1), right + pad(&spacing.padding_right, size.0),
        bottom + pad(&spacing.padding_bottom, size.1), left + pad(&spacing.padding_left, size.0)]
}

/// A page context's page box: its size, border plus padding, page area
/// and used margins (top, right, bottom, left). `width` and `height` in the
/// page context size the page area, and the page box grows around it
/// (css-page-3 §3.2 lets `width`/`height` apply to the page box's content;
/// Chrome sizes the page from them, WPT css-page `page-size-013`, `-014`),
/// unless a margin on that axis is `auto`: then the page box keeps its
/// `size` and the auto margins share what the area leaves, negative too,
/// as a block's auto margins do (WPT `page-margin-auto-print`,
/// `page-margin-auto-negative-print.tentative`, Chrome). Otherwise the
/// area is what `size` leaves.
fn page_geometry(page: &crate::css::page::ResolvedPage) -> ((f32, f32), [f32; 4], (f32, f32), [f32; 4]) {
    let edges = page_box_edges(&page.declarations, (page.width, page.height));
    let mut margin = page.margin;
    // Percentages refer to the page size along their axis (WPT
    // `page-size-014`), as the margins' do; viewport units to the default
    // page box (`ResolvedPage::viewport`).
    let (vw, vh) = page.viewport;
    let length = |name: &str, basis: f32| page.declarations.iter().find(|(key, _)| key == name)
        .and_then(|(_, value)| crate::css::value_parse::parse_length_checked(value))
        .filter(|length| !matches!(length, CssLength::Auto))
        .map(|length| length.resolve_vp(16.0, basis, 16.0, vw, vh)).filter(|px| px.is_finite() && *px >= 0.0);
    let mut axis = |declared: Option<f32>, size: f32, (start, end): (usize, usize)| -> (f32, f32) {
        let outer = |margin: &[f32; 4]| margin[start] + edges[start] + margin[end] + edges[end];
        let Some(area) = declared else { return (size, (size - outer(&margin)).max(0.0)) };
        let autos = [start, end].into_iter().filter(|&side| page.auto_margin[side]).count();
        if autos == 0 { return (area + outer(&margin), area); }
        let share = (size - area - outer(&margin)) / autos as f32;
        for side in [start, end] {
            if page.auto_margin[side] { margin[side] += share; }
        }
        (size, area)
    };
    let (width, area_w) = axis(length("width", page.width), page.width, (3, 1));
    let (height, area_h) = axis(length("height", page.height), page.height, (0, 2));
    ((width, height), edges, (area_w, area_h), margin)
}

/// The page box's padding box on its sheet (x, y, width, height): inside
/// its margins and border.
pub(crate) fn page_padding_box(page: &PageBox) -> (f32, f32, f32, f32) {
    let style = page_box_style(&page.declarations, &|name| name.starts_with("border"));
    let [top, right, bottom, left] = page_border_widths(&style.border);
    let x = page.margin[3] + left;
    let y = page.margin[0] + top;
    ((x), (y), (page.size.0 - x - page.margin[1] - right).max(0.0), (page.size.1 - y - page.margin[2] - bottom).max(0.0))
}

/// The physical page sides of the principal fragmentation context.
#[derive(Clone, Copy)]
pub(super) struct PageParity {
    first_left: bool,
    right_to_left: bool,
}

impl PageParity {
    fn for_root(root: &WebCore) -> Self {
        let right_to_left = page_progresses_left(root.style.text.writing_mode, root.style.text.direction);
        let first_left = crate::css::page::leading_page_side(root, right_to_left).unwrap_or(right_to_left);
        Self { first_left, right_to_left }
    }
}

/// A forced break skips the next slot when it lands on the wrong side.
pub(super) fn skips_page_side(first_left: Option<bool>, next: usize, requested: Option<bool>) -> bool {
    first_left.zip(requested).is_some_and(|(first, target)| (first != (next % 2 != 0)) != target)
}

/// Whether the document's page progression is right to left (CSS Page 3 §3.3).
fn page_progresses_left(mode: WritingMode, direction: Direction) -> bool {
    match mode {
        WritingMode::HorizontalTB => direction == Direction::RTL,
        WritingMode::VerticalRL | WritingMode::SidewaysRL => true,
        WritingMode::VerticalLR | WritingMode::SidewaysLR => false,
    }
}

/// The first printed sheet starts on the requested side. The skipped
/// initial sheet is suppressed and `:first` still matches page index zero.
pub(super) fn first_page_is_left(root: &WebCore) -> bool {
    PageParity::for_root(root).first_left
}

/// Page `index`'s page context, named `name`, from `sheet`'s page rules.
fn resolve_page_in(sheet: &crate::css::Stylesheet, root_writing_mode: WritingMode,
    root_direction: Direction, index: usize, name: Option<&str>,
    first_left: bool, blank: bool, setup: PageSetup) -> crate::css::page::ResolvedPage {
    let info = crate::css::page::PageInfo { name, blank,
        ..crate::css::page::PageInfo::nth(index, first_left) };
    sheet.resolve_page_with_inset_and_writing_mode(&info, setup.size, setup.margin, setup.inset,
        root_writing_mode, root_direction)
}

/// The page area of page `index`, named `name` (`LayoutEngine::layout_page_flow`).
pub(super) fn page_area_in(sheet: &crate::css::Stylesheet, root_writing_mode: WritingMode,
    root_direction: Direction, index: usize, name: Option<&str>,
    first_left: bool, blank: bool, setup: PageSetup) -> (f32, f32) {
    page_area(&resolve_page_in(sheet, root_writing_mode, root_direction, index, name, first_left, blank, setup))
}

/// The page area of a resolved page context.
fn page_area(page: &crate::css::page::ResolvedPage) -> (f32, f32) { page_geometry(page).2 }

impl Document {
    /// Resolves page `index`'s page context, named `name`, under `setup`.
    pub fn resolve_page_context(&self, index: usize, name: Option<&str>, setup: PageSetup)
        -> crate::css::page::ResolvedPage {
        resolve_page_in(&self.stylesheet, self.root.style.text.writing_mode,
            self.root.style.text.direction, index, name, first_page_is_left(&self.root), false, setup)
    }

    /// The first page's page area under `setup`: the viewport a host lays
    /// the document out in for printing (css-page-3 §3: the page area is
    /// the initial containing block; `vw`/`vh` and media queries see it).
    pub fn first_page_area(&self, setup: PageSetup) -> (f32, f32) {
        let flow = self.named_page_flow();
        page_area(&self.resolve_page_context(0, flow.first.as_deref(), setup))
    }
}

#[cfg(test)]
thread_local! {
    /// Page-flow layouts run on this thread (tests count relayouts).
    pub(crate) static PAGE_FLOW_LAYOUTS: Cell<usize> = const { Cell::new(0) };
}

/// While alive, the engine's fragmentation kind is the one entered; the
/// previous kind is restored on drop (also on unwind or early return).
pub(crate) struct FragmentationScope<'a> {
    cell: &'a Cell<FragmentKind>,
    previous: FragmentKind,
}

impl Drop for FragmentationScope<'_> {
    fn drop(&mut self) { self.cell.set(self.previous); }
}

/// While alive, `LayoutEngine::page_flow` names the page-flow box; reset to
/// null on drop so a stale address can never match a later box.
struct PageFlowScope<'a> {
    engine: &'a LayoutEngine,
}

impl Drop for PageFlowScope<'_> {
    fn drop(&mut self) {
        self.engine.page_flow.set(std::ptr::null());
        self.engine.page_parity.set(None);
        self.engine.page_blanks.borrow_mut().clear();
        self.engine.page_deferred_anchors.borrow_mut().clear();
    }
}

/// While alive, the engine holds the page flow's named-page break boxes;
/// cleared on drop.
pub(super) struct NamedBreaksScope<'a> {
    cell: &'a std::cell::RefCell<Vec<u32>>,
    previous: Vec<u32>,
}

impl Drop for NamedBreaksScope<'_> {
    fn drop(&mut self) { self.cell.replace(std::mem::take(&mut self.previous)); }
}

/// The root element wrapped in the page-flow box for one layout call. The
/// box is a render-tree box only (no DOM node: `node_id` 0, as anonymous
/// boxes), exists only while layout holds the document mutably, and drop
/// puts the root element back in its slot, also on unwind.
struct WrappedRoot<'a> {
    slot: &'a mut WebCore,
}

impl<'a> WrappedRoot<'a> {
    fn wrap(slot: &'a mut WebCore, area: (f32, f32)) -> Self {
        let writing_mode = slot.style.text.writing_mode;
        let mut flow = WebCore::new("div");
        flow.node_id = 0;
        {
            let style = std::sync::Arc::make_mut(&mut flow.style);
            style.box_.display = Display::Block;
            style.box_.width = CssLength::Px(area.0);
            style.box_.height = CssLength::Px(area.1);
            style.layout.column_count = Some(1);
            style.text.writing_mode = writing_mode;
            style.layout.column_height = CssLength::Px(if writing_mode == WritingMode::HorizontalTB {
                area.1
            } else {
                area.0
            });
            style.layout.column_wrap = ColumnWrap::Wrap;
            style.layout.column_fill = ColumnFill::Auto;
            style.layout.column_gap = CssLength::Px(0.0);
            style.layout.row_gap = CssLength::Px(0.0);
        }
        let root = std::mem::replace(slot, flow);
        slot.children.push(root);
        Self { slot }
    }
}

impl Drop for WrappedRoot<'_> {
    fn drop(&mut self) {
        if let Some(root) = self.slot.children.pop() {
            *self.slot = root;
        }
    }
}

impl LayoutEngine {
    pub(super) fn page_side_at(&self, index: usize) -> Option<bool> {
        self.page_parity.get().map(|parity| parity.first_left != (index % 2 != 0))
    }

    pub(super) fn requested_page_side(&self, kind: FragmentKind, value: BreakValue) -> Option<bool> {
        if kind != FragmentKind::Page { return None; }
        self.page_parity.get().and_then(|parity| value.required_page_left(parity.right_to_left))
    }

    pub(super) fn record_blank_pages(&self, pages: impl IntoIterator<Item = usize>) {
        self.page_blanks.borrow_mut().extend(pages);
    }

    /// The kind of fragmentainer the innermost column flow being laid out
    /// breaks into.
    pub(crate) fn fragment_kind(&self) -> FragmentKind { self.fragment_kind.get() }

    /// The kind of fragmentation `node`'s column flow performs: pages for
    /// the page-flow box, columns for every multicol container.
    pub(crate) fn fragment_kind_of(&self, node: &WebCore) -> FragmentKind {
        if std::ptr::eq(node, self.page_flow.get()) { FragmentKind::Page } else { FragmentKind::Column }
    }

    /// Whether a break is forced before `node` in a flow of `kind`: its
    /// `break-before`, or in the page flow a change of page name between
    /// it and its previous sibling (css-page-3 §5.1).
    pub(crate) fn forced_break_before(&self, node: &WebCore, kind: FragmentKind) -> bool {
        // A break at an anonymous block is keyed by the node that opened
        // it, its first child (`css::page::named_page_flow`).
        let id = if node.tag == "anonymous-block" { node.children.first().map_or(0, |child| child.node_id) }
            else { node.node_id };
        node.style.break_before.forces(kind)
            || (kind == FragmentKind::Page && id != 0
                && self.named_page_breaks.borrow().binary_search(&id).is_ok())
    }

    pub(super) fn enter_named_page_breaks(&self, named: &crate::css::page::NamedPageFlow) -> NamedBreaksScope<'_> {
        let mut breaks: Vec<u32> = named.breaks.iter().map(|(id, _)| *id).collect();
        breaks.sort_unstable();
        NamedBreaksScope { cell: &self.named_page_breaks, previous: self.named_page_breaks.replace(breaks) }
    }

    pub(crate) fn enter_fragmentation(&self, kind: FragmentKind) -> FragmentationScope<'_> {
        FragmentationScope { cell: &self.fragment_kind, previous: self.fragment_kind.replace(kind) }
    }

    /// Lays the root element out as the content of the page flow, whose
    /// first page area is the constraints' width and height (the viewport).
    /// `area_of(k, name)` is page `k`'s page area under page name `name`:
    /// pages whose areas differ from the first get their own heights
    /// (`PageAreas`). Which page a named-page break lands on is known only
    /// once laid out, so the flow is laid out again while the pages' areas
    /// change (at most three layouts; a document whose pages are all alike
    /// is laid out once). Returns the page rows the flow filled, the bottom
    /// of its scrollable overflow (positioned boxes included) and the
    /// named-page starts.
    #[inline(never)]
    pub(super) fn layout_page_flow(&self, root: &mut WebCore, c: &Constraints,
        area_of: &dyn Fn(usize, Option<&str>, bool) -> (f32, f32)) -> PageFlow {
        let area = (c.available_width, c.available_height.unwrap_or(self.viewport_h));
        // An HTML frameset partitions a single page-area viewport into
        // child documents. Use its normal viewport layout on that page.
        if root.tag == "html" && root.children.iter().any(|child| child.tag == "frameset") {
            self.layout_box(root, c);
            return PageFlow { rows: 1, extent: area.1, ..PageFlow::default() };
        }
        let named = crate::css::page::named_page_flow(root);
        let _breaks_scope = self.enter_named_page_breaks(&named);
        let _areas_scope = PageAreasScope { cell: &self.page_areas, deltas: &self.page_width_deltas };
        let vertical = root.style.text.writing_mode != WritingMode::HorizontalTB;
        self.page_parity.set(Some(PageParity::for_root(root)));
        let mut wrapped = WrappedRoot::wrap(root, area);
        let flow: &mut WebCore = &mut *wrapped.slot;
        self.page_flow.set(flow as *const WebCore);
        let _flow_scope = PageFlowScope { engine: self };
        // The pages' areas under named-page starts: through the page after
        // the last start (`PageAreas` repeats the last two).
        let table = |starts: &[(usize, Option<String>)], blanks: &[usize]| -> Vec<(f32, f32)> {
            let last_named = starts.iter().map(|(page, _)| *page).max().unwrap_or(0);
            let count = last_named.max(blanks.last().copied().unwrap_or(0)) + 3;
            let mut name = named.first.clone();
            (0..count).map(|index| {
                for (page, next) in starts {
                    if *page == index { name.clone_from(next); }
                }
                area_of(index, name.as_deref(), blanks.binary_search(&index).is_ok())
            }).collect()
        };
        let mut starts: Vec<(usize, Option<String>)> = Vec::new();
        let mut blank_pages = Vec::new();
        let mut areas = table(&starts, &blank_pages);
        for pass in 0..4 {
            #[cfg(test)]
            PAGE_FLOW_LAYOUTS.with(|count| count.set(count.get() + 1));
            let uniform = areas.iter().all(|other| (other.0 - area.0).abs() < 0.01 && (other.1 - area.1).abs() < 0.01);
            let pages = (!uniform).then(|| std::sync::Arc::new(PageAreas::new(areas.clone())));
            *self.page_areas.borrow_mut() = pages.clone();
            if pass > 0 { crate::css::cascade::mark_layout_subtree_dirty(flow); }
            self.page_blanks.borrow_mut().clear();
            self.page_deferred_anchors.borrow_mut().clear();
            self.layout_box(flow, c);
            blank_pages = self.page_blanks.take();
            blank_pages.sort_unstable();
            blank_pages.dedup();
            // A parallel flow can have content on a sheet skipped by this
            // break. Page rows publish which horizontal slots hold content.
            if !blank_pages.is_empty() && !vertical && let Some(geometry) = &flow.layout.multicol {
                blank_pages.retain(|&index| geometry.rows.get(index)
                    .is_none_or(|row| row.occupied_columns.is_empty()));
            }
            // css-page-3 §5.1: a named-page break starts the page holding the
            // box after it; that page and the following ones carry its name.
            let page_at = |y: f32| match &pages {
                Some(pages) => pages.page_at(y + 0.5),
                None if area.1 > 0.0 => ((y + 0.5) / area.1).floor().max(0.0) as usize,
                None => 0,
            };
            let landed: Vec<(usize, Option<String>)> = named.breaks.iter().filter_map(|(id, name)|
                find_box(flow, *id).map(|node| (page_at(node.layout.border_rect.y), name.clone()))).collect();
            let next = table(&landed, &blank_pages);
            starts = landed;
            // Boxes starting on a page of another width lay out at that
            // width (`page_width_deltas`).
            let deltas = if vertical { Vec::new() } else {
                pages.as_deref().map(|pages| page_width_deltas(flow, pages)).unwrap_or_default()
            };
            let deltas_changed = *self.page_width_deltas.borrow() != deltas;
            if same_areas(&next, &areas) && !deltas_changed { break; }
            if pass == 3 { break; }
            *self.page_width_deltas.borrow_mut() = deltas;
            areas = next;
        }
        let pages = self.page_areas.borrow().clone();
        let rows = flow.layout.multicol.as_deref().map_or(1, |geometry| {
            if vertical {
                geometry.rows.first().map_or(1, |row| row.column_count.max(1))
            } else {
                geometry.rows.len().max(1)
            }
        });
        // The page count follows where boxes are laid out, not the
        // scrollable overflow: a transform moves painting only, so it adds
        // no pages (WPT css/printing `huge-font-crash-print`: nested
        // `scale(50)` boxes would otherwise reach thousands of pages).
        let rows_bottom = pages.as_ref().map_or(rows as f32 * area.1, |pages| pages.top(rows));
        // In vertical flow the stacked sheet coordinate is also the inline axis.
        // Inline overflow clips against its own sheet, without advancing pages.
        let mut deferred_anchors = self.page_deferred_anchors.take();
        deferred_anchors.sort_unstable();
        deferred_anchors.dedup();
        let extent = if vertical { rows_bottom } else {
            rows_bottom.max(flow_overflow_bottom(flow, &deferred_anchors))
        };
        // The document's scrollable overflow is the whole page sequence: the
        // canvas (and its background) extends over every page, and the
        // root's own box keeps only its first fragment.
        if let Some(root) = flow.children.first_mut() {
            let layout = &mut root.layout;
            layout.scroll_height = layout.scroll_height.max(extent - layout.content_rect.y);
        }
        PageFlow { rows, extent, starts, blank_pages, deferred_anchors, areas: pages }
    }
}

/// Whether two page-area tables (`layout_page_flow`) give every page the
/// same area, each read as `PageAreas` reads it past its end.
fn same_areas(a: &[(f32, f32)], b: &[(f32, f32)]) -> bool {
    let (a, b) = (PageAreas::new(a.to_vec()), PageAreas::new(b.to_vec()));
    (0..a.areas.len().max(b.areas.len()) + 2).all(|page| a.area(page) == b.area(page))
}

/// While alive, the engine holds the page flow's per-page areas; cleared on
/// drop.
struct PageAreasScope<'a> {
    cell: &'a std::cell::RefCell<Option<std::sync::Arc<PageAreas>>>,
    deltas: &'a std::cell::RefCell<Vec<(u32, f32)>>,
}

impl Drop for PageAreasScope<'_> {
    fn drop(&mut self) {
        self.cell.borrow_mut().take();
        self.deltas.borrow_mut().clear();
    }
}

/// The boxes of the page flow that start on a page whose area is wider or
/// narrower than the one their parent starts on, by DOM id (sorted), with
/// that difference: such a box lays out at its own page's width
/// (css-break-3 §4: a fragmentainer's inline size is its own; css-page-3
/// §3.4). Only where every ancestor up to the page flow is an auto-width
/// block, whose content box follows the page area; a box that itself
/// crosses a width change keeps its start page's width (the continuation in
/// the next page's width is not laid out again).
fn page_width_deltas(flow: &WebCore, pages: &PageAreas) -> Vec<(u32, f32)> {
    let mut deltas = Vec::new();
    let mut stack: Vec<(&WebCore, usize)> = flow.children.iter().map(|child| (child, 0)).collect();
    while let Some((node, parent_page)) = stack.pop() {
        if !matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
            || matches!(node.style.box_.position, Position::Absolute | Position::Fixed) { continue; }
        let page = pages.page_at(node.layout.border_rect.y + 0.5);
        let delta = pages.area(page).0 - pages.area(parent_page).0;
        if node.node_id != 0 && delta.abs() > 0.01 { deltas.push((node.node_id, delta)); }
        if node.style.box_.width.is_auto() && node.style.box_.float == Float::None {
            stack.extend(node.children.iter().map(|child| (child, page)));
        }
    }
    deltas.sort_unstable_by_key(|entry| entry.0);
    deltas.dedup_by_key(|entry| entry.0);
    deltas
}

/// The bottom of the page flow's scrollable overflow after fragmentation:
/// every box's border box, not looking inside boxes that clip their
/// overflow. Out-of-flow boxes placed in later page rows
/// (`fragment_column_oofs`) move after their ancestors' scroll heights
/// were taken, so the boxes themselves are walked (an explicit stack).
fn flow_overflow_bottom(flow: &WebCore, deferred_anchors: &[u32]) -> f32 {
    let mut bottom = 0.0f32;
    let mut stack: Vec<&WebCore> = flow.children.iter().collect();
    while let Some(node) = stack.pop() {
        if node.used_display() == Display::None || deferred_anchors.binary_search(&node.node_id).is_ok() {
            continue;
        }
        // Collapsible white space between column-flow items is dropped by
        // the flow (`block::multicol_collapsed_whitespace`) and keeps no
        // position of its own (a relayout of the flow moved such stale
        // rects pages down: WPT css-page `page-background-005-print`).
        if node.is_text_node() && node.text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'))
            && !node.style.text.white_space.preserves_spaces() && !node.style.text.white_space.preserves_breaks()
        { continue; }
        let rect = node.layout.border_rect;
        if rect.bottom().is_finite() { bottom = bottom.max(rect.bottom()); }
        for fragment in &node.layout.box_fragments {
            if fragment.bottom().is_finite() { bottom = bottom.max(fragment.bottom()); }
        }
        let style = &node.style.box_;
        if matches!((style.overflow_x, style.overflow_y), (Overflow::Visible, Overflow::Visible)) {
            stack.extend(node.children.iter());
        }
    }
    bottom
}

impl PageFlow {
    /// Final anchor placement runs after the normal flow's fragments have
    /// settled. Cut those positioned boxes using their final page and reach.
    pub(super) fn fragment_final_anchors(&mut self, engine: &LayoutEngine, doc: &mut Document,
        default_area: (f32, f32), root_font: f32) {
        if self.deferred_anchors.is_empty() { return; }
        if default_area.1 <= 0.0 { return; }
        let _fragmentation = engine.enter_fragmentation(FragmentKind::Page);
        let page_at = |y: f32| self.areas.as_ref().map_or_else(
            || (y / default_area.1).floor().max(0.0) as usize, |areas| areas.page_at(y));
        let top = |index: usize| self.areas.as_ref().map_or(index as f32 * default_area.1, |areas| areas.top(index));
        let height = |index: usize| self.areas.as_ref().map_or(default_area.1, |areas| areas.height(index));
        for &id in &self.deferred_anchors {
            let Some(node) = doc.find_webcore_mut(id) else { continue };
            let border = node.layout.border_rect;
            let column = page_at(border.y + 0.01);
            super::block::fragment_final_page_anchor(engine, node, column, &top, &height, root_font);
            let bottom = node.layout.box_fragments.iter().fold(node.layout.border_rect.bottom(),
                |bottom, fragment| bottom.max(fragment.bottom()));
            self.extent = self.extent.max(bottom);
            if node.style.box_.overflow_x == Overflow::Visible && node.style.box_.overflow_y == Overflow::Visible {
                self.extent = self.extent.max(flow_overflow_bottom(node, &[]));
            }
        }
        let layout = &mut doc.root.layout;
        layout.scroll_height = layout.scroll_height.max(self.extent - layout.content_rect.y);
    }
}

/// The page boxes of a document laid out by `layout_page_flow`: as many as
/// the page rows its flow filled or its scrollable overflow reaches, each
/// with its used page name (from the named-page starts) and page context.
/// Page `k`'s area starts in the flow where page `k - 1`'s ends.
pub(crate) fn paginate(doc: &mut Document, setup: PageSetup, area: (f32, f32), flow: PageFlow) -> PagedLayout {
    let PageFlow { rows, extent, starts, blank_pages, areas, .. } = flow;
    let top_of = |index: usize| areas.as_ref().map_or(index as f32 * area.1, |areas| areas.top(index));
    let rows = rows.max(1);
    let mut count = rows;
    // Then as many pages as the overflow reaches (a page of no height
    // cannot reach further).
    while count < rows + 100_000 && top_of(count) < extent - 0.5 && top_of(count + 1) > top_of(count) {
        count += 1;
    }
    let mut name = doc.named_page_flow().first;
    let first_left = first_page_is_left(&doc.root);
    let mode = doc.root.style.text.writing_mode;
    let direction = doc.root.style.text.direction;
    let pages = (0..count).map(|index| {
        for (page, next) in &starts {
            if *page == index { name.clone_from(next); }
        }
        let blank = blank_pages.binary_search(&index).is_ok();
        let context = resolve_page_in(&doc.stylesheet, mode, direction, index, name.as_deref(), first_left, blank, setup);
        let (size, edges, _, margin) = page_geometry(&context);
        PageBox { name: name.clone(), size, margin,
            edges, declarations: context.declarations, margin_boxes: context.margin_boxes,
            flow_top: top_of(index), counters: Vec::new(),
            document_counters: Default::default(), inset: context.inset }
    }).collect();
    let mut paged = PagedLayout { area, pages };
    page_counters(doc, &mut paged.pages);
    let positions: Vec<_> = paged.pages.iter().map(|page| {
        page_has_document_margin_counter(page)
            .then(|| page_counter_sample_position(&doc.root, page.flow_top))
            .flatten()
    }).collect();
    if positions.iter().any(Option::is_some) {
        let values = crate::css::cascade::sample_page_counters(&mut doc.root, &doc.stylesheet, &positions);
        for (page, values) in paged.pages.iter_mut().zip(values) {
            page.document_counters = values;
        }
    }
    paged
}

fn page_has_document_margin_counter(page: &PageBox) -> bool {
    page.margin_boxes.iter().any(|(_, declarations)| {
        declarations.iter().any(|(name, content)|
            name == "content" && crate::css::page::margin_box_has_document_counter(content))
    })
}

/// Locate the counter insertion point inside the deepest in-flow element
/// crossing the break. A child beginning on the page is still after it.
fn page_counter_sample_position(root: &WebCore, top: f32) -> Option<(u32, bool)> {
    let mut owner = root;
    let mut fallback = None;
    loop {
        if owner.node_id != 0 {
            fallback = Some((owner.node_id, true));
        }
        let mut descendant = None;
        for child in owner.effective_children() {
            if child.used_display() == Display::None
                || matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                || child.style.box_.float != Float::None || child.tag.starts_with("::")
            {
                continue;
            }
            let first = child.layout.box_fragments.first().copied().unwrap_or(child.layout.border_rect);
            let last = child.layout.box_fragments.last().copied().unwrap_or(first);
            if first.y >= top - 0.01 {
                if child.node_id != 0 { return Some((child.node_id, false)); }
                if last.bottom() > top + 0.01 { descendant = Some(child); break; }
            } else if last.bottom() > top + 0.01 {
                descendant = Some(child);
                break;
            }
        }
        let Some(child) = descendant else { return fallback; };
        owner = child;
    }
}

/// A page context's or margin box's counter operations, in the order they
/// apply (css-lists-3 §4.5): resets, increments, sets. `inherit` takes the
/// page context's value for a margin box; the page context itself has no
/// parent, so there it is the initial `none`.
fn counter_operations(declarations: &[(String, String)], parent: &[(String, String)])
    -> (Vec<(String, i32)>, Vec<(String, i32)>, Vec<(String, i32)>) {
    let mut style = ComputedStyle::default();
    for property in ["counter-reset", "counter-increment", "counter-set"] {
        let Some((_, value)) = declarations.iter().find(|(name, _)| name == property) else { continue };
        let value = if value.trim().eq_ignore_ascii_case("inherit") {
            parent.iter().find(|(name, _)| name == property).map_or("none", |(_, value)| value.as_str())
        } else { value.as_str() };
        crate::css::apply_property(&mut style, property, value);
    }
    (style.counter_reset.iter().map(|reset| (reset.name.clone(), reset.value.unwrap_or(0))).collect(),
        style.counter_increment.clone(), style.counter_set.clone())
}

fn counter_slot<'a>(counters: &'a mut Vec<(String, i32)>, name: &str) -> &'a mut i32 {
    let at = counters.iter().position(|(existing, _)| existing == name).unwrap_or_else(|| {
        counters.push((name.to_string(), 0));
        counters.len() - 1
    });
    &mut counters[at].1
}

/// Applies counter operations to `counters`; returns the names reset.
fn apply_counter_operations(counters: &mut Vec<(String, i32)>,
    (resets, increments, sets): &(Vec<(String, i32)>, Vec<(String, i32)>, Vec<(String, i32)>)) -> Vec<String> {
    for (name, value) in resets { *counter_slot(counters, name) = *value; }
    for (name, by) in increments {
        let slot = counter_slot(counters, name);
        *slot = slot.saturating_add(*by);
    }
    for (name, value) in sets { *counter_slot(counters, name) = *value; }
    resets.iter().map(|(name, _)| name.clone()).collect()
}

/// The page contexts' counters (css-page-3 §4.6, css-lists-3): each page
/// starts from the counters the previous one carried, the document's root
/// counters at first; `page` counts up by one unless the page context's
/// `counter-increment` names it (WPT css-page `margin-boxes/content-008`,
/// `-009`). A counter a page context resets is that page's own: the
/// following pages go on from the value before it (Chrome; WPT
/// `margin-boxes/content-012`), while increments carry over (`-010`).
/// Ordinary document counters are sampled separately at each page start.
fn page_counters(doc: &Document, pages: &mut [PageBox]) {
    let mut carried: Vec<(String, i32)> = vec![("page".to_string(), 0)];
    let root = if doc.root.tag == "html" { Some(&doc.root) }
        else { doc.root.children.iter().find(|child| child.tag == "html") };
    if let Some(root) = root {
        let style = &root.style;
        let resets = style.counter_reset.iter().map(|reset| (reset.name.clone(), reset.value.unwrap_or(0))).collect();
        apply_counter_operations(&mut carried, &(resets, style.counter_increment.clone(), style.counter_set.clone()));
    }
    for page in pages {
        let mut operations = counter_operations(&page.declarations, &[]);
        if !operations.1.iter().any(|(name, _)| name == "page") {
            operations.1.insert(0, ("page".to_string(), 1));
        }
        let mut counters = carried.clone();
        let reset = apply_counter_operations(&mut counters, &operations);
        for (name, value) in &counters {
            // `page` keeps counting from a reset: it numbers the pages.
            if name == "page" || !reset.contains(name) { *counter_slot(&mut carried, name) = *value; }
        }
        page.counters = counters;
    }
}

/// The page box decorations of `page` as a two-box render tree laid out
/// with `engine`: the page box itself, whose background covers it whole,
/// margins included (css-page-3 §3.3), holding a box at the page margins
/// with the page's border and padding around the page area.
pub(crate) fn page_box_tree(engine: &LayoutEngine, page: &PageBox, base_url: &str) -> WebCore {
    let (width, height) = page.size;
    let mut sheet = WebCore::new("div");
    sheet.node_id = 0;
    // The outline goes around the page box's border box (the frame), not
    // the sheet (css-page-3 §3.3; WPT css-page `page-box-010-print`).
    let is_outline = |name: &str| name.starts_with("outline");
    let mut style = page_box_style(&page.declarations, &|name| !is_page_edge(name) && !is_outline(name));
    style.box_.width = CssLength::Px(width);
    style.box_.height = CssLength::Px(height);
    sheet.style = std::sync::Arc::new(style);
    let mut frame = WebCore::new("div");
    frame.node_id = 0;
    // The frame is the page box's own border and padding: it inherits the
    // page context's inherited properties (`visibility`, `color`).
    let mut style = ComputedStyle::default();
    style.inherit_from(&sheet.style);
    crate::css::apply_property(&mut style, "display", "block");
    for (name, value) in page.declarations.iter().filter(|(name, _)| is_page_edge(name) || is_outline(name)) {
        crate::css::apply_property(&mut style, name, value);
    }
    // The page box style is assembled outside the normal cascade path:
    // resolve its deferred `currentcolor` border values against the page
    // context's inherited color before layout/paint (css-page-3 §3.3).
    crate::css::apply::finalize_current_color(&mut style);
    let [top, right, bottom, left] = page.margin;
    let area_w = (width - left - right - page.edges[1] - page.edges[3]).max(0.0);
    let area_h = (height - top - bottom - page.edges[0] - page.edges[2]).max(0.0);
    // Page padding percentages were resolved against the corresponding
    // sheet axis (css-page-3 §6). Use those lengths in the frame's block
    // layout, which would otherwise resolve every percentage against width.
    let borders = page_border_widths(&style.border);
    let padding = |side: usize| CssLength::Px((page.edges[side] - borders[side]).max(0.0));
    style.spacing.padding_top = padding(0);
    style.spacing.padding_right = padding(1);
    style.spacing.padding_bottom = padding(2);
    style.spacing.padding_left = padding(3);
    // The page box's background covers the whole sheet, margins included,
    // but its images are positioned against the page box itself, by
    // `background-origin` (css-page-3 §3.3; WPT css-page
    // `page-background-005`): the sheet is padded out to that box and
    // positions from its content box.
    let inset = if sheet.style.background.background_image_url.is_empty()
        && sheet.style.rare().additional_background_layers.is_empty() { [0.0; 4] } else {
        let origin = sheet.style.background.background_origin;
        [0, 1, 2, 3].map(|side| page.margin[side] + match origin {
            BackgroundClip::BorderBox => 0.0,
            BackgroundClip::ContentBox => page.edges[side],
            _ => borders[side],
        })
    };
    if inset != [0.0; 4] {
        let own = std::sync::Arc::make_mut(&mut sheet.style);
        own.box_.box_sizing = BoxSizing::BorderBox;
        own.spacing.padding_top = CssLength::Px(inset[0]);
        own.spacing.padding_right = CssLength::Px(inset[1]);
        own.spacing.padding_bottom = CssLength::Px(inset[2]);
        own.spacing.padding_left = CssLength::Px(inset[3]);
        own.background.background_origin = BackgroundClip::ContentBox;
    }
    style.spacing.margin_top = CssLength::Px(top - inset[0]);
    style.spacing.margin_left = CssLength::Px(left - inset[3]);
    style.box_.width = CssLength::Px(area_w);
    style.box_.height = CssLength::Px(area_h);
    style.box_.box_sizing = BoxSizing::ContentBox;
    // The page box establishes the frame's formatting context, so the
    // frame's top margin stays inside it.
    std::sync::Arc::make_mut(&mut sheet.style).box_.display = Display::FlowRoot;
    frame.style = std::sync::Arc::new(style);
    sheet.children.push(frame);
    load_page_tree_images(&mut sheet, base_url);
    engine.layout_box(&mut sheet, &Constraints::with_height(width, height, 0.0, 0.0, 16.0, 16.0));
    sheet
}

/// Whether the root element generates a box. Without one the document
/// prints as one blank sheet: no page box is decorated (WPT
/// `root-element-display-none-print`, with Chrome).
pub(crate) fn root_generates_box(doc: &Document) -> bool {
    let root = if doc.root.tag == "html" { Some(&doc.root) }
        else { doc.root.children.iter().find(|child| child.tag == "html") };
    root.is_none_or(|root| root.used_display() != Display::None)
}

/// One page-margin box's inputs for the sizing rules.
struct MarginBox {
    style: ComputedStyle,
    content: Vec<GeneratedContentPart>,
    /// The fixed outer size along the row (`width` of a top or bottom box,
    /// `height` of a side box), when not `auto`.
    fixed: Option<f32>,
    /// Outer max-content and min-content sizes along the row.
    max: f32,
    min: f32,
}

/// Default `text-align` and `vertical-align` of each page-margin box
/// (css-page-3 §4.2, the margin box table).
fn margin_box_alignment(name: &str) -> (&'static str, &'static str) {
    match name {
        "top-left-corner" | "bottom-left-corner" => ("right", "middle"),
        "top-right-corner" | "bottom-right-corner" => ("left", "middle"),
        "top-left" | "bottom-left" => ("left", "middle"),
        "top-center" | "bottom-center" => ("center", "middle"),
        "top-right" | "bottom-right" => ("right", "middle"),
        "left-top" | "right-top" => ("center", "top"),
        "left-bottom" | "right-bottom" => ("center", "bottom"),
        _ => ("center", "middle"),
    }
}

/// The style of a page-margin box: the page context's inherited text
/// properties, its default alignment, then its own declarations.
fn margin_box_style(page: &PageBox, name: &str, declarations: &[(String, String)],
    viewport: (f32, f32), root_axes: (WritingMode, Direction)) -> ComputedStyle {
    let mut style = ComputedStyle::default();
    (style.text.writing_mode, style.text.direction) = root_axes;
    // Resolve axes before applying logical declarations in either context.
    let apply_axes = |style: &mut ComputedStyle, declarations: &[(String, String)]| {
        for (property, value) in declarations {
            match property.as_str() {
                "writing-mode" if value.trim().eq_ignore_ascii_case("initial") => {
                    style.text.writing_mode = WritingMode::HorizontalTB;
                }
                "direction" if value.trim().eq_ignore_ascii_case("initial") => {
                    style.text.direction = Direction::LTR;
                }
                "writing-mode" | "direction" => crate::css::apply_property(style, property, value),
                _ => {}
            }
        }
    };
    apply_axes(&mut style, &page.declarations);
    for (property, value) in &page.declarations {
        if property == "color" || property.starts_with("font") || property == "line-height"
            || property == "white-space" || property == "quotes" {
            crate::css::apply_property(&mut style, property, value);
        }
    }
    // Relative font sizes resolve here, against the initial font size for
    // the page context and the page context's for the margin box: the
    // render boxes built from this style nest, and must not compound them.
    settle_font_size(&mut style, ComputedStyle::INITIAL_FONT_SIZE_PX, Some(1.0), viewport);
    let page_font = style.font.font_size.resolve(16.0, 16.0, 16.0);
    let page_keyword = style.font.font_size_keyword;
    apply_axes(&mut style, declarations);
    let (text_align, _) = margin_box_alignment(name);
    crate::css::apply_property(&mut style, "text-align", text_align);
    for (property, value) in declarations.iter().filter(|(property, _)| property == "color")
        .chain(declarations.iter().filter(|(property, _)| property != "color"))
    {
        if matches!(property.as_str(), "writing-mode" | "direction") || !applies_to_margin_box(property) { continue; }
        crate::css::apply_property(&mut style, property, value);
    }
    crate::css::finalize_logical(&mut style);
    settle_font_size(&mut style, page_font, page_keyword, viewport);
    style
}

/// Whether a property in a margin rule applies to its margin box. Its
/// `content` and `vertical-align` are read by the generator; positioning,
/// display, multi-column, transform and fragmentation properties do not
/// apply (css-page-3 §4.4: margin boxes are laid out by the page, not by
/// these; WPT css-page `margin-boxes/inapplicable-properties`, with Chrome).
fn applies_to_margin_box(property: &str) -> bool {
    !(matches!(property, "content" | "vertical-align" | "position" | "float" | "display" | "top" | "right"
        | "bottom" | "left" | "inset" | "orphans" | "widows" | "rotate" | "translate" | "scale"
        | "columns" | "clear")
        || property.starts_with("column-") || property.starts_with("transform")
        || property.starts_with("inset-") || property.starts_with("break-"))
}

/// Resolves a relative `font-size` against `parent` px.
///
/// As in the cascade, a size that is a multiple of `medium` (keywords, and
/// `em`/`%` of such a parent) follows the family's default size: 13px for
/// a bare `monospace` (WPT css-page `margin-boxes/alignment-001`, an @page
/// `font-family: monospace; font-size: 0.7em`). `parent_keyword` is the
/// parent's multiple of `medium`, if it has one.
fn settle_font_size(style: &mut ComputedStyle, parent: f32, parent_keyword: Option<f32>,
    (vw, vh): (f32, f32)) {
    let keyword = match (&style.font.font_size, style.font.font_size_keyword) {
        (CssLength::Em(factor), _) => parent_keyword.map(|keyword| keyword * factor),
        (CssLength::Percent(percent), _) => parent_keyword.map(|keyword| keyword * percent / 100.0),
        (CssLength::Px(_), keyword) => keyword,
        _ => None,
    };
    let px = match keyword {
        Some(keyword) => keyword * if crate::css::font::is_bare_monospace(&style.font.font_family) { 13.0 }
            else { ComputedStyle::INITIAL_FONT_SIZE_PX },
        None => style.font.font_size.resolve_vp(parent, parent, ComputedStyle::INITIAL_FONT_SIZE_PX, vw, vh),
    };
    style.font.font_size = CssLength::Px(px);
    style.font.font_size_keyword = keyword;
}

/// Resolves a margin box's percentage sizes: they refer to its margin
/// area (css-page-3 §4.3: the box's containing block is the page-margin
/// area it sits in), `basis` being that area's width and height. A top
/// box's `width: 20%` is a fifth of the page's width between the side
/// margins, its `height: 20%` a fifth of the top margin (WPT css-page
/// `margin-boxes/dimensions-001`).
fn resolve_margin_box_lengths(style: &mut ComputedStyle, (width, height): (f32, f32),
    (vw, vh): (f32, f32)) {
    let axes = ViewportAxes::from(style.text.writing_mode);
    let font = style.font.font_size.resolve(16.0, 0.0, 16.0);
    let resolve = |length: &mut CssLength, basis: f32| {
        if crate::css::calc::length_needs_viewport_context(length) {
            length.bind_viewport_axes(axes);
            crate::css::calc::compute_owner_length_percentage(length, &|value| {
                value.resolve_vp(font, basis, 16.0, vw, vh)
            });
        }
        if matches!(length, CssLength::Percent(_)) {
            *length = CssLength::Px(length.resolve(font, basis, 16.0));
        }
    };
    let sizes = &mut style.box_;
    resolve(&mut sizes.width, width);
    resolve(&mut sizes.min_width, width);
    resolve(&mut sizes.max_width, width);
    resolve(&mut sizes.height, height);
    resolve(&mut sizes.min_height, height);
    resolve(&mut sizes.max_height, height);
    // Margins and padding likewise, each axis against that axis of the
    // area (a side box's `margin: 25%` is a quarter of its height
    // vertically; WPT css-page `margin-boxes/dimensions-012`).
    let spacing = &mut style.spacing;
    resolve(&mut spacing.margin_left, width);
    resolve(&mut spacing.margin_right, width);
    resolve(&mut spacing.padding_left, width);
    resolve(&mut spacing.padding_right, width);
    resolve(&mut spacing.margin_top, height);
    resolve(&mut spacing.margin_bottom, height);
    resolve(&mut spacing.padding_top, height);
    resolve(&mut spacing.padding_bottom, height);
}

/// A margin box's render boxes: the box itself (a column flex container
/// placing its content per `vertical-align`) around an anonymous block
/// holding its generated content, one text run per text part and one
/// image per image part.
fn margin_box_node(style: &ComputedStyle, content: &[GeneratedContentPart], vertical: &str) -> WebCore {
    let mut node = WebCore::new("div");
    node.node_id = 0;
    let mut own = style.clone();
    crate::css::apply_property(&mut own, "display", "flex");
    crate::css::apply_property(&mut own, "flex-direction", "column");
    crate::css::apply_property(&mut own, "justify-content", match vertical {
        "top" | "text-top" => "flex-start",
        "bottom" | "text-bottom" => "flex-end",
        _ => "center",
    });
    node.style = std::sync::Arc::new(own);
    let mut inner = WebCore::new("div");
    inner.node_id = 0;
    let mut inner_style = style.clone();
    for (property, value) in [("display", "block"), ("background", "none"), ("border", "none"),
        ("padding", "0"), ("margin", "0"), ("width", "auto"), ("height", "auto"),
        ("min-width", "auto"), ("min-height", "auto"), ("max-width", "none"), ("max-height", "none")]
    {
        crate::css::apply_property(&mut inner_style, property, value);
    }
    inner.style = std::sync::Arc::new(inner_style.clone());
    crate::css::apply_property(&mut inner_style, "display", "inline");
    let run_style = std::sync::Arc::new(inner_style);
    for part in content {
        match part {
            GeneratedContentPart::Text(text) => {
                let mut run = WebCore::new("#text");
                run.node_id = 0;
                run.text = text.clone();
                run.style = run_style.clone();
                inner.children.push(run);
            }
            // A generated image is an inline replaced box, as in `::before`
            // content; `load_page_tree_images` gives it its pixels.
            GeneratedContentPart::Image(url) => {
                let mut image = WebCore::new("img");
                image.node_id = 0;
                image.attributes.insert("src", url.as_str());
                image.style = run_style.clone();
                inner.children.push(image);
            }
            _ => {}
        }
    }
    node.children.push(inner);
    node
}

/// The outer size of `node` along the row (`horizontal`: its margin-box
/// width), laid out with `size` (`max-content`/`min-content`) along it.
fn measure_margin_box(engine: &LayoutEngine, style: &ComputedStyle, content: &[GeneratedContentPart], horizontal: bool,
    cross: f32, size: Option<&str>) -> f32 {
    let mut probe = style.clone();
    let (main, other) = if horizontal { ("width", "height") } else { ("height", "width") };
    if let Some(size) = size { crate::css::apply_property(&mut probe, main, size); }
    if !horizontal { crate::css::apply_property(&mut probe, other, &format!("{cross}px")); }
    let mut node = margin_box_node(&probe, content, "middle");
    // For vertical inline intrinsic sizes, measure the generated inline
    // content directly. The inner block is used to align it during paint.
    if !horizontal && probe.text.writing_mode != WritingMode::HorizontalTB
        && matches!(size, Some("min-content" | "max-content"))
        && let Some(inner) = node.children.pop()
    {
        node.children = inner.children;
    }
    let mut holder = WebCore::new("div");
    holder.node_id = 0;
    let mut holder_style = ComputedStyle::default();
    crate::css::apply_property(&mut holder_style, "display", "flow-root");
    holder.style = std::sync::Arc::new(holder_style);
    // Auto margins count as zero in the outer size.
    let own = std::sync::Arc::make_mut(&mut node.style);
    for side in ["margin-top", "margin-right", "margin-bottom", "margin-left"] {
        let auto = match side {
            "margin-top" => own.spacing.margin_top.is_auto(),
            "margin-right" => own.spacing.margin_right.is_auto(),
            "margin-bottom" => own.spacing.margin_bottom.is_auto(),
            _ => own.spacing.margin_left.is_auto(),
        };
        if auto { crate::css::apply_property(own, side, "0"); }
    }
    crate::css::apply_property(own, "display", "flow-root");
    crate::css::apply_property(own, "float", "left");
    holder.children.push(node);
    let width = if horizontal { 1.0e6 } else { cross };
    engine.layout_box(&mut holder, &Constraints::new(width, 0.0, 0.0, 16.0, 16.0));
    let rect = holder.children[0].layout.margin_rect;
    if horizontal { rect.w } else { rect.h }
}

/// Shares `available` between two boxes by css-page-3 §4.3.2's flex rule:
/// growing in proportion to their max-content sizes when both fit, else
/// shrinking from max-content toward min-content, else below min-content
/// in proportion to it. Returns the first box's size.
fn distribute(available: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    distribute_counted(available, a, b, (1.0, 1.0))
}

/// `distribute` where each side stands for `count` boxes: with nothing to
/// weigh them by (all sizes zero), space goes to each box equally, so an
/// empty center box beside an empty doubled side box gets a third (WPT
/// css-page `margin-boxes/dimensions-010`, with Chrome).
fn distribute_counted(available: f32, (max_a, min_a): (f32, f32), (max_b, min_b): (f32, f32),
    (count_a, count_b): (f32, f32)) -> f32 {
    let share = |weight_a: f32, weight_b: f32, space: f32, base: f32| {
        let total = weight_a + weight_b;
        base + if total > 0.0 { space * weight_a / total } else { space * count_a / (count_a + count_b) }
    };
    let max_sum = max_a + max_b;
    if available >= max_sum {
        return share(max_a, max_b, available - max_sum, max_a);
    }
    let min_sum = min_a + min_b;
    if available >= min_sum {
        return share(max_a - min_a, max_b - min_b, available - min_sum, min_a);
    }
    share(min_a, min_b, available - min_sum, min_a)
}

/// `resolve_row` over boxes given as (fixed size, max-content, min-content).
#[cfg(test)]
pub(crate) fn resolve_row_for_test(available: f32, boxes: [Option<(Option<f32>, f32, f32)>; 3]) -> [f32; 3] {
    let boxes = boxes.map(|b| b.map(|(fixed, max, min)|
        MarginBox { style: ComputedStyle::default(), content: Vec::new(), fixed, max, min }));
    resolve_row(available, [boxes[0].as_ref(), boxes[1].as_ref(), boxes[2].as_ref()])
}

/// Outer sizes of the start, center and end boxes of one margin-box row
/// (css-page-3 §4.3.2) sharing `available`; `None` for an absent box.
fn resolve_row(available: f32, boxes: [Option<&MarginBox>; 3]) -> [f32; 3] {
    let measure = |b: Option<&MarginBox>| b.map_or((0.0, 0.0), |b| match b.fixed {
        Some(size) => (size, size),
        None => (b.max, b.min),
    });
    let [a, b, c] = boxes;
    let fixed = |b: Option<&MarginBox>| b.and_then(|b| b.fixed);
    match b {
        None => {
            let (size_a, size_c) = match (a.map(|a| a.fixed), c.map(|c| c.fixed)) {
                (Some(None), Some(None)) => {
                    let size_a = distribute(available, measure(a), measure(c));
                    (size_a, available - size_a)
                }
                (Some(None), _) => (available - fixed(c).unwrap_or(0.0), fixed(c).unwrap_or(0.0)),
                (_, Some(None)) => (fixed(a).unwrap_or(0.0), available - fixed(a).unwrap_or(0.0)),
                _ => (fixed(a).unwrap_or(0.0), fixed(c).unwrap_or(0.0)),
            };
            [size_a, 0.0, size_c]
        }
        Some(center) => {
            // B's width resolves against each side box doubled (an
            // imaginary AC box keeping B centred), one side at a time; the
            // side whose doubled box comes out wider decides (css-page-3
            // §4.3.2; WPT css-page `margin-boxes/dimensions-007`). A fixed
            // side is inflexible: B takes what twice it leaves
            // (`auto-margins-001`).
            let size_b = center.fixed.unwrap_or_else(|| [a, c].into_iter().flatten()
                .map(|side| match side.fixed {
                    Some(size) => available - 2.0 * size,
                    None => distribute_counted(available, (center.max, center.min),
                        (2.0 * side.max, 2.0 * side.min), (1.0, 2.0)),
                })
                .reduce(f32::min)
                .unwrap_or(available)
                .max(0.0));
            let side = ((available - size_b) / 2.0).max(0.0);
            [fixed(a).unwrap_or(side), size_b, fixed(c).unwrap_or(side)]
        }
    }
}

/// The sixteen page-margin boxes in painting order (css-page-3 §4.4):
/// clockwise from the top-left corner.
const MARGIN_BOX_PAINT_ORDER: [&str; 16] = ["top-left-corner", "top-left", "top-center", "top-right",
    "top-right-corner", "right-top", "right-middle", "right-bottom", "bottom-right-corner", "bottom-right",
    "bottom-center", "bottom-left", "bottom-left-corner", "left-bottom", "left-middle", "left-top"];

/// The page-margin boxes of `page` (page `number` of `count`, 1-based) as
/// a render tree laid out with `engine`, positioned in the page box
/// (css-page-3 §4.3); `None` when no margin box is generated.
///
/// `below` picks the boxes with a negative `z-index`, which paint under
/// the page area's content; the others paint over it (css-page-3 §4.4;
/// WPT css-page `margin-boxes/paint-order-003`).
pub(crate) fn margin_box_tree(engine: &LayoutEngine, page: &PageBox, count: usize,
    stylesheet: &crate::css::Stylesheet, base_url: &str,
    root_axes: (WritingMode, Direction), below: bool) -> Option<WebCore> {
    let (width, height) = page.size;
    let [mt, mr, mb, ml] = page.margin;
    // The printer's default page box is the viewport-unit basis in page
    // and margin contexts (css-page-3 #5437; WPT dimensions-015).
    let viewport = engine.paged.map_or(page.size, |setup| setup.size);
    let generated = |name: &str| -> Option<(Vec<GeneratedContentPart>, ComputedStyle, &str)> {
        let (_, declarations) = page.margin_boxes.iter().find(|(box_name, _)| box_name == name)?;
        let content = declarations.iter().find(|(property, _)| property == "content")?;
        let style = margin_box_style(page, name, declarations, viewport, root_axes);
        // Quotes come from the margin box's own (or inherited) `quotes`.
        // The box's counters: the page context's, then its own operations,
        // which stay in the box.
        let mut counters = page.counters.clone();
        let margin_operations = counter_operations(declarations, &page.declarations);
        if !page.document_counters.is_empty() {
            let page_operations = counter_operations(&page.declarations, &[]);
            let page_owns = |name: &str| matches!(name, "page" | "pages")
                || [&page_operations.0, &page_operations.1, &page_operations.2].into_iter()
                    .flatten().any(|(counter, _)| counter == name);
            for (name, values) in &page.document_counters {
                if !page_owns(name) && let Some(&value) = values.last() {
                    *counter_slot(&mut counters, name) = value;
                }
            }
        }
        apply_counter_operations(&mut counters, &margin_operations);
        *counter_slot(&mut counters, "pages") = count.min(i32::MAX as usize) as i32;
        let text = if page.document_counters.is_empty() {
            crate::css::page::margin_box_content_with(&content.1, &counters,
                style.rare().quotes.pairs(), stylesheet)
        } else {
            let page_operations = counter_operations(&page.declarations, &[]);
            let mut stacks = page.document_counters.clone();
            for (name, value) in counters {
                let shadowed = matches!(name.as_str(), "page" | "pages")
                    || [&page_operations.0, &page_operations.1, &page_operations.2,
                        &margin_operations.0, &margin_operations.1, &margin_operations.2]
                        .into_iter().flatten().any(|(counter, _)| *counter == name);
                if shadowed || !stacks.contains_key(&name) { stacks.insert(name, vec![value]); }
            }
            crate::css::page::margin_box_content_with_stacks(&content.1, &stacks,
                style.rare().quotes.pairs(), stylesheet)
        }?;
        let vertical = declarations.iter().find(|(property, _)| property == "vertical-align")
            .map(|(_, value)| value.trim())
            .unwrap_or(margin_box_alignment(name).1);
        Some((text, style, vertical))
    };
    let mut sheet = WebCore::new("div");
    sheet.node_id = 0;
    let mut sheet_style = ComputedStyle::default();
    crate::css::apply_property(&mut sheet_style, "display", "block");
    crate::css::apply_property(&mut sheet_style, "position", "relative");
    crate::css::apply_property(&mut sheet_style, "width", &format!("{width}px"));
    crate::css::apply_property(&mut sheet_style, "height", &format!("{height}px"));
    sheet.style = std::sync::Arc::new(sheet_style);
    // Each generated box sits in a slot: a flex container the size of its
    // area, which stretches it across and honours its auto margins.
    // css-page-3 §4.4: margin boxes paint clockwise from the top-left
    // corner, whatever order the rules declare them in (`z-index` then
    // reorders them as for any positioned boxes).
    let mut placed: Vec<(usize, WebCore)> = Vec::new();
    // A box narrower than its slot sits against the page area: its outer
    // margin (the one away from the page area) is the one ignored when
    // over-constrained (css-page-3 §4.3.1, §4.3.2), unless auto margins
    // centre it. `inward` is (main, cross) toward the page area.
    let mut place = |name: &str, text: &[GeneratedContentPart], style: &ComputedStyle, vertical: &str,
        slot: (f32, f32, f32, f32), horizontal: bool, fixed: bool, inward: (&str, &str)| {
        // Over-constrained in an axis where the box has a definite size: its
        // auto margins become 0 and its outer margin (away from the page
        // area) gives way, so it stays against the page area (css-page-3
        // §4.3.1, §4.3.2; WPT css-page `margin-boxes/auto-margins-003`: a
        // 25px box with `margin-top: 90px` in a 100px top margin). A row
        // box's main size is resolved by its row, so only its cross axis
        // is checked; a corner checks both.
        let mut adjusted = style.clone();
        let corner = name.ends_with("-corner");
        for x_axis in [true, false] {
            let size = if x_axis { &adjusted.box_.width } else { &adjusted.box_.height };
            let variable_axis = !corner && x_axis == horizontal;
            // CSS Page 3 §5.3.2.1 and §5.3.3 resolve auto margins
            // before the holder distributes space for an auto-size box.
            // Explicit printer insets have already been applied above.
            if variable_axis || matches!(size, CssLength::Auto) {
                let zero_auto = |margin: &mut CssLength| {
                    if margin.is_auto() { *margin = CssLength::Px(0.0); }
                };
                if x_axis {
                    zero_auto(&mut adjusted.spacing.margin_left);
                    zero_auto(&mut adjusted.spacing.margin_right);
                } else {
                    zero_auto(&mut adjusted.spacing.margin_top);
                    zero_auto(&mut adjusted.spacing.margin_bottom);
                }
            }
            if variable_axis || size.is_auto() { continue; }
            let room = if x_axis { slot.2 } else { slot.3 };
            let cross = if x_axis { slot.3 } else { slot.2 };
            if measure_margin_box(engine, &adjusted, text, x_axis, cross, None) <= room + 0.01 { continue; }
            let (start, end) = if x_axis { ("margin-left", "margin-right") } else { ("margin-top", "margin-bottom") };
            for side in [start, end] {
                let auto = match side {
                    "margin-left" => adjusted.spacing.margin_left.is_auto(),
                    "margin-right" => adjusted.spacing.margin_right.is_auto(),
                    "margin-top" => adjusted.spacing.margin_top.is_auto(),
                    _ => adjusted.spacing.margin_bottom.is_auto(),
                };
                if auto { crate::css::apply_property(&mut adjusted, side, "0"); }
            }
            let excess = measure_margin_box(engine, &adjusted, text, x_axis, cross, None) - room;
            if excess <= 0.01 { continue; }
            let toward_end = if x_axis == horizontal { inward.0 } else { inward.1 } == "flex-end";
            let font = adjusted.font.font_size.resolve(16.0, 16.0, 16.0);
            let outward = match (x_axis, toward_end) {
                (true, true) => &mut adjusted.spacing.margin_left,
                (true, false) => &mut adjusted.spacing.margin_right,
                (false, true) => &mut adjusted.spacing.margin_top,
                (false, false) => &mut adjusted.spacing.margin_bottom,
            };
            let current = outward.resolve(font, 0.0, 16.0);
            *outward = CssLength::Px(current - excess);
        }
        let style = &adjusted;
        let mut holder = WebCore::new("div");
        holder.node_id = 0;
        let mut holder_style = ComputedStyle::default();
        let cross_auto = if horizontal { style.box_.height.is_auto() } else { style.box_.width.is_auto() };
        for (property, value) in [("display", "flex".to_string()), ("position", "absolute".into()),
            ("flex-direction", if horizontal { "row" } else { "column" }.into()),
            ("left", format!("{}px", slot.0)), ("top", format!("{}px", slot.1)),
            ("width", format!("{}px", slot.2.max(0.0))), ("height", format!("{}px", slot.3.max(0.0))),
            ("justify-content", inward.0.into()),
            ("align-items", if cross_auto { "stretch" } else { inward.1 }.into())]
        {
            crate::css::apply_property(&mut holder_style, property, &value);
        }
        // The holder is the positioned box: it carries the margin box's
        // `z-index`, which orders it among the other margin boxes.
        if !style.box_.z_index_is_auto {
            crate::css::apply_property(&mut holder_style, "z-index", &style.box_.z_index.to_string());
        }
        let negative = !style.box_.z_index_is_auto && style.box_.z_index < 0;
        holder.style = std::sync::Arc::new(holder_style);
        let mut node = margin_box_node(style, text, vertical);
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "z-index", "auto");
        if !fixed {
            let own = std::sync::Arc::make_mut(&mut node.style);
            crate::css::apply_property(own, "flex", "1 1 0");
            // The box takes the size the row resolved for it, also below
            // its min-content size; its content overflows it (WPT css-page
            // `margin-boxes/dimensions-008`), so no automatic minimum.
            let main_min = if horizontal { &mut own.box_.min_width } else { &mut own.box_.min_height };
            if main_min.is_auto() { *main_min = CssLength::Px(0.0); }
        } else {
            crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "flex", "none");
        }
        holder.children.push(node);
        let order = MARGIN_BOX_PAINT_ORDER.iter().position(|slot_name| *slot_name == name).unwrap_or(usize::MAX);
        if negative == below { placed.push((order, holder)); }
    };
    let mut any = false;
    for (name, x, y, w, h, inward) in [
        ("top-left-corner", 0.0, 0.0, ml, mt, ("flex-end", "flex-end")),
        ("top-right-corner", width - mr, 0.0, mr, mt, ("flex-start", "flex-end")),
        ("bottom-left-corner", 0.0, height - mb, ml, mb, ("flex-end", "flex-start")),
        ("bottom-right-corner", width - mr, height - mb, mr, mb, ("flex-start", "flex-start"))]
    {
        if let Some((text, mut style, vertical)) = generated(name) {
            any = true;
            resolve_margin_box_lengths(&mut style, (w, h), viewport);
            let outer = match name { "top-left-corner" => [0, 3], "top-right-corner" => [0, 1],
                "bottom-left-corner" => [2, 3], _ => [2, 1] };
            apply_margin_safety(engine, page, name, &mut style, &text, &outer, (w, h));
            // An intrinsic width keyword resolves against the corner here,
            // by the margin box's own measure: the corner's flex slot
            // would stretch it (WPT css-page `margin-boxes/dimensions-012`,
            // `width: fit-content; margin: auto`).
            if matches!(style.box_.width, CssLength::FitContent | CssLength::MinContent | CssLength::MaxContent) {
                let outer = |size: &str| measure_margin_box(engine, &style, &text, true, h, Some(size));
                let (max, min, extra) = (outer("max-content"), outer("min-content"), outer("0px"));
                let target = match style.box_.width {
                    CssLength::MinContent => min,
                    CssLength::MaxContent => max,
                    _ => max.min(w).max(min),
                };
                let own = &mut style;
                crate::css::apply_property(own, "box-sizing", "content-box");
                own.box_.width = CssLength::Px((target - extra).max(0.0));
            }
            let fixed = !style.box_.width.is_auto();
            place(name, &text, &style, vertical, (x, y, w, h), true, fixed, inward);
        }
    }
    // Rows: top and bottom (along x), left and right (along y).
    for (names, horizontal, origin, available, cross_at, cross, inward) in [
        (["top-left", "top-center", "top-right"], true, ml, width - ml - mr, 0.0, mt, "flex-end"),
        (["bottom-left", "bottom-center", "bottom-right"], true, ml, width - ml - mr, height - mb, mb, "flex-start"),
        (["left-top", "left-middle", "left-bottom"], false, mt, height - mt - mb, 0.0, ml, "flex-end"),
        (["right-top", "right-middle", "right-bottom"], false, mt, height - mt - mb, width - mr, mr, "flex-start"),
    ] {
        let boxes: Vec<Option<(MarginBox, &str)>> = names.iter().map(|name| generated(name).map(|(text, mut style, vertical)| {
            let basis = if horizontal { (available.max(0.0), cross) } else { (cross, available.max(0.0)) };
            resolve_margin_box_lengths(&mut style, basis, viewport);
            // The side away from the page area.
            let outer = match names[0] { "top-left" => 0, "bottom-left" => 2, "left-top" => 3, _ => 1 };
            apply_margin_safety(engine, page, name, &mut style, &text, &[outer], basis);
            let main = if horizontal { &style.box_.width } else { &style.box_.height };
            let fixed = (!main.is_auto()).then(|| measure_margin_box(engine, &style, &text, horizontal, cross, None));
            let max = measure_margin_box(engine, &style, &text, horizontal, cross, Some("max-content"));
            let min = measure_margin_box(engine, &style, &text, horizontal, cross, Some("min-content"));
            (MarginBox { style, content: text, fixed, max, min }, vertical)
        })).collect();
        if boxes.iter().all(Option::is_none) { continue; }
        any = true;
        let sizes = resolve_row(available.max(0.0), [boxes[0].as_ref().map(|b| &b.0),
            boxes[1].as_ref().map(|b| &b.0), boxes[2].as_ref().map(|b| &b.0)]);
        let starts = [origin, origin + (available - sizes[1]) / 2.0, origin + available - sizes[2]];
        for (index, entry) in boxes.iter().enumerate() {
            let Some((b, vertical)) = entry else { continue; };
            let slot = if horizontal { (starts[index], cross_at, sizes[index], cross) }
                else { (cross_at, starts[index], cross, sizes[index]) };
            place(names[index], &b.content, &b.style, vertical, slot, horizontal, b.fixed.is_some(),
                ("flex-start", inward));
        }
    }
    if !any || placed.is_empty() { return None; }
    placed.sort_by_key(|(order, _)| *order);
    sheet.children.extend(placed.into_iter().map(|(_, holder)| holder));
    load_page_tree_images(&mut sheet, base_url);
    engine.layout_box(&mut sheet, &Constraints::with_height(width, height, 0.0, 0.0, 16.0, 16.0));
    Some(sheet)
}

/// `page-margin-safety` on a margin box (csswg-drafts PR 13190, tentative;
/// Chrome; WPT css-page `tentative/safe-printable-inset-003-print`): each
/// of its `outer` sides (0 top, 1 right, 2 bottom, 3 left: those on the
/// page's edge) takes the printer's safe inset, added to its margin (`add`)
/// or as its minimum (`clamp`). An auto margin there first takes its share
/// of the free space, as auto margins do, and a clamped one stays within
/// what the box leaves of its `slot` (width, height); the inner auto margin
/// still takes the rest.
fn apply_margin_safety(engine: &LayoutEngine, page: &PageBox, name: &str, style: &mut ComputedStyle,
    content: &[GeneratedContentPart], outer: &[usize], slot: (f32, f32)) {
    let Some((_, declarations)) = page.margin_boxes.iter().find(|(box_name, _)| box_name == name) else { return };
    let Some(add) = declarations.iter().find(|(property, _)| property == "page-margin-safety")
        .and_then(|(_, value)| match value.trim().to_ascii_lowercase().as_str() {
            "add" => Some(true), "clamp" => Some(false), _ => None }) else { return };
    let font = style.font.font_size.resolve(16.0, 16.0, 16.0);
    for &side in outer {
        let inset = page.inset[side];
        let x_axis = side % 2 == 1;
        let (room, cross) = if x_axis { slot } else { (slot.1, slot.0) };
        let (margin, other) = match side {
            0 => (&style.spacing.margin_top, &style.spacing.margin_bottom),
            1 => (&style.spacing.margin_right, &style.spacing.margin_left),
            2 => (&style.spacing.margin_bottom, &style.spacing.margin_top),
            _ => (&style.spacing.margin_left, &style.spacing.margin_right),
        };
        let used = if margin.is_auto() {
            let sized = !if x_axis { style.box_.width.is_auto() } else { style.box_.height.is_auto() };
            // Auto margins count as 0 in the measured outer size.
            let free = if sized { room - measure_margin_box(engine, style, content, x_axis, cross, None) } else { 0.0 };
            let share = if other.is_auto() { free / 2.0 } else { free }.max(0.0);
            let value = if add { share + inset } else { share.max(inset) };
            if sized { value.min(free.max(share)) } else { value }
        } else {
            let current = margin.resolve(font, 0.0, 16.0);
            if add { current + inset } else { current.max(inset) }
        };
        let px = CssLength::Px(used);
        match side {
            0 => style.spacing.margin_top = px,
            1 => style.spacing.margin_right = px,
            2 => style.spacing.margin_bottom = px,
            _ => style.spacing.margin_left = px,
        }
    }
}

/// One image of a page's own boxes: data and local URLs decode here, a
/// remote one only once the resource loader has it decoded (no network on
/// the paint path).
fn page_tree_image(src: &str, base_url: &str) -> Option<crate::images::DecodedImage> {
    let path = crate::images::resolve_url(src, base_url);
    if path.starts_with("http://") || path.starts_with("https://") {
        return crate::cached_decoded_image_ready(&path);
    }
    crate::images::load_decoded_image_from_src(src, base_url)
}

/// Gives the page box's and margin boxes' render trees their images: their
/// background images and generated content images (css-page-3 §3.3, §4.1;
/// WPT css-page `margin-boxes/background-001`, `content-003`,
/// `page-background-image`). These boxes are not in the document, so its
/// image loading never sees them. Call before layout: an image's
/// intrinsic size sizes its box.
pub(crate) fn load_page_tree_images(root: &mut WebCore, base_url: &str) {
    let mut stack: Vec<&mut WebCore> = vec![root];
    while let Some(node) = stack.pop() {
        let url = node.style.background.background_image_url.clone();
        if !url.is_empty() && node.bg_image_data.is_none()
            && let Some(decoded) = page_tree_image(&url, base_url) {
            crate::images::set_decoded_bg_image_for_url_on_node(node, decoded, &url, base_url);
        }
        if node.tag == "img" && node.image_data.is_none() && node.svg_document.is_none()
            && let Some(src) = node.attributes.get("src").cloned()
            && let Some(decoded) = page_tree_image(&src, base_url) {
            node.resolved_src = crate::images::resolve_url(&src, base_url);
            crate::images::set_decoded_image_payload_on_node(node, decoded);
        }
        stack.extend(node.children.iter_mut());
    }
}

/// The render-tree box of DOM node `id`, by an explicit-stack walk.
fn find_box(root: &WebCore, id: u32) -> Option<&WebCore> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.node_id == id { return Some(node); }
        stack.extend(node.children.iter().rev());
    }
    None
}
