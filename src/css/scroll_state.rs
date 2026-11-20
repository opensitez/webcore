//! css-conditional-5 §7 scroll-state container queries: `container-type:
//! scroll-state` and `@container scroll-state(scrollable|stuck|snapped|scrolled: …)`.
//!
//! Each scroll-state container carries a snapshot: the physical directions
//! it can still be user-scrolled toward, the edges its sticky offset holds
//! it inside, the axes it is the current snap target in, and the direction
//! of its scroller's most recent relative scroll per axis. `prepare` takes
//! the snapshot once per style settlement (the spec's "snapshot post-layout
//! state" step); scrolls and post-layout checks compare a fresh snapshot
//! with the one in use and request a restyle when it changed. A
//! scroll-state container that is not a scroll container answers
//! `scrollable: none` and `scrolled: none`, as Chrome 155 does.

use crate::types::logical::PhysicalSide;
use crate::types::{ContainerType, Document, WebCore};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(crate) const TOP: u8 = 1;
pub(crate) const RIGHT: u8 = 2;
pub(crate) const BOTTOM: u8 = 4;
pub(crate) const LEFT: u8 = 8;
/// `snapped` axes.
pub(crate) const SNAP_X: u8 = 1;
pub(crate) const SNAP_Y: u8 = 2;

/// The physical scroll state one scroll-state container answers with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollState {
    /// Directions the box can still be user-scrolled toward.
    pub scrollable: u8,
    /// Edges a sticky box is shifted to stay inside.
    pub stuck: u8,
    /// `SNAP_X`/`SNAP_Y`: axes it is its snap container's current target in.
    pub snapped: u8,
    /// Per axis, the direction of the most recent relative scroll.
    pub scrolled: u8,
    /// css-anchor-position-2: the `position-try-fallbacks` option an
    /// anchored container is placed with (`anchored_fallback_key`; 0 = none).
    pub fallback: u32,
}

/// A container's state plus its own block-start/inline-start sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub state: ScrollState,
    pub block_start: PhysicalSide,
    pub inline_start: PhysicalSide,
    /// The box is a `scroll-state` container: `scroll-state()` selects it.
    pub scroll: bool,
    /// The box is an `anchored` container: `anchored()` selects it.
    pub anchored: bool,
}

impl Snapshot {
    /// A compact query-cache key.
    pub(crate) fn key(&self) -> u32 {
        let s = self.state;
        s.scrollable as u32 | (s.stuck as u32) << 4 | (s.snapped as u32) << 8 | (s.scrolled as u32) << 10
            | (self.block_start as u32) << 14 | (self.inline_start as u32) << 16
            | (self.scroll as u32) << 18 | (self.anchored as u32) << 19
    }
}

/// Set in the key of a `<position-area>` option.
const AREA_KEY: u32 = 1 << 31;

/// The identity of the `position-try-fallbacks` option an anchored box is
/// placed with; never 0, which is `none`. A `<dashed-ident> || <try-tactic>`
/// option is a hash of its serialization (FNV-1a, top bit clear): it matches
/// only the same name and tactics in the same order. A `<position-area>`
/// option keeps the physical tracks it selects and the two writing modes a
/// query's logical keywords resolve against (`AREA_KEY` set).
pub(crate) fn anchored_fallback_key(option: &super::anchor::TryOption, own: super::anchor::AreaMode,
    containing: super::anchor::AreaMode) -> u32 {
    match option {
        super::anchor::TryOption::Rule(..) => rule_fallback_key(option),
        super::anchor::TryOption::Area(keywords) => {
            let [(x0, x1), (y0, y1)] = super::anchor::physical_area_tracks(keywords, own, containing);
            AREA_KEY | x0 as u32 | (x1 as u32) << 2 | (y0 as u32) << 4 | (y1 as u32) << 6
                | area_mode_bits(own) << 8 | area_mode_bits(containing) << 12
        }
    }
}

fn rule_fallback_key(option: &super::anchor::TryOption) -> u32 {
    let serialized = super::anchor::serialize_try_fallbacks(std::slice::from_ref(option));
    let hash = serialized.bytes().fold(0x811c_9dc5u32, |hash, byte| (hash ^ byte as u32).wrapping_mul(0x0100_0193));
    (hash & !AREA_KEY).max(1)
}

fn area_mode_bits((mode, direction): super::anchor::AreaMode) -> u32 {
    use crate::types::WritingMode::*;
    let mode = match mode { HorizontalTB => 0, VerticalRL => 1, VerticalLR => 2, SidewaysRL => 3, SidewaysLR => 4 };
    mode | ((direction == crate::types::Direction::RTL) as u32) << 3
}

fn area_mode_from_bits(bits: u32) -> super::anchor::AreaMode {
    use crate::types::WritingMode::*;
    let mode = match bits & 7 { 1 => VerticalRL, 2 => VerticalLR, 3 => SidewaysRL, 4 => SidewaysLR, _ => HorizontalTB };
    (mode, if bits & 8 != 0 { crate::types::Direction::RTL } else { crate::types::Direction::LTR })
}

/// Whether `value` is inside the `fallback` feature's grammar.
pub(crate) fn anchored_fallback_value_is_known(value: &str) -> bool {
    anchored_fallback_matches(value, 0).is_some()
}

/// `anchored(fallback: <value>)` against the applied option's key: `none`;
/// a name and/or tactics, matched exactly (not tree-scoped); or a
/// `<position-area-query>`, matched by the physical area it covers
/// (css-anchor-position-2 §2). `None` for a value outside the grammar.
fn anchored_fallback_matches(value: &str, applied: u32) -> Option<bool> {
    if super::syntax::keyword_eq(value, "none") { return Some(applied == 0); }
    if let Some(options) = super::anchor::parse_try_fallbacks(value)
        && let [option @ super::anchor::TryOption::Rule(..)] = options.as_slice() {
        return Some(applied & AREA_KEY == 0 && applied == rule_fallback_key(option));
    }
    let query = super::anchor::parse_position_area_query(value)?;
    if applied & AREA_KEY == 0 { return Some(false); }
    let tracks = [((applied & 3) as u8, (applied >> 2 & 3) as u8), ((applied >> 4 & 3) as u8, (applied >> 6 & 3) as u8)];
    Some(query.matches(tracks, area_mode_from_bits(applied >> 8), area_mode_from_bits(applied >> 12)))
}

/// Per-document scroll-state bookkeeping.
#[derive(Clone, Debug)]
pub(crate) struct DocumentScrollState {
    /// Which document the thread-local `PREPARED` map belongs to. Node ids
    /// are arena-local, so two documents cascaded on one thread would
    /// otherwise read each other's snapshot (a clone keeps the token: it
    /// also keeps the same `last` map).
    token: u64,
    /// Relative-scroll direction bits per scroller (the root element for the viewport).
    scrolled: HashMap<u32, u8>,
    /// The snapshot the current styles were computed from; `None` until the
    /// first settlement of a stylesheet with scroll-state queries.
    last: Option<HashMap<u32, ScrollState>>,
    /// A newer measurement, taken after a scroll or a layout, for the next
    /// settlement.
    pending: Option<HashMap<u32, ScrollState>>,
}

impl Default for DocumentScrollState {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            token: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            scrolled: HashMap::new(),
            last: None,
            pending: None,
        }
    }
}

thread_local! {
    /// The scroll-state container answering the query being evaluated.
    static CURRENT: Cell<Option<Snapshot>> = const { Cell::new(None) };
    /// The snapshot taken by the last `prepare` or `activate`, read while
    /// cascading, with the token of the document it belongs to.
    static PREPARED: RefCell<(u64, HashMap<u32, ScrollState>)> = RefCell::new((0, HashMap::new()));
}

/// Install `doc`'s current snapshot for a cascade outside a settlement
/// (`Document::recascade`, `LayoutEngine::layout`), so a document cascaded
/// after another one on the same thread answers from its own state. Free
/// when the thread already holds this document's map.
pub(crate) fn activate(doc: &Document) {
    PREPARED.with(|prepared| {
        let mut prepared = prepared.borrow_mut();
        if prepared.0 != doc.scroll_state.token {
            *prepared = (doc.scroll_state.token, doc.scroll_state.last.clone().unwrap_or_default());
        }
    });
}

/// Whether the thread's prepared map is `doc`'s own.
#[cfg(test)]
pub(crate) fn prepared_for(doc: &Document) -> bool {
    PREPARED.with(|prepared| prepared.borrow().0 == doc.scroll_state.token)
}

/// `container-type: normal | [ [ size | inline-size ] || scroll-state ]`.
/// `normal | [ [ size | inline-size ] || scroll-state || anchored ]`
/// (css-conditional-5, css-anchor-position-2): the size kind, whether
/// `scroll-state` and whether `anchored` are present.
pub(crate) fn parse_container_type(value: &str) -> Option<(ContainerType, bool, bool)> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    if tokens.len() == 1 && super::syntax::keyword_eq(tokens[0], "normal") {
        return Some((ContainerType::Normal, false, false));
    }
    if tokens.is_empty() || tokens.len() > 3 {
        return None;
    }
    let (mut size, mut scroll, mut anchored) = (None, false, false);
    for token in tokens {
        if super::syntax::keyword_eq(token, "scroll-state") {
            if std::mem::replace(&mut scroll, true) { return None; }
        } else if super::syntax::keyword_eq(token, "anchored") {
            if std::mem::replace(&mut anchored, true) { return None; }
        } else if super::syntax::keyword_eq(token, "size") {
            if size.replace(ContainerType::Size).is_some() { return None; }
        } else if super::syntax::keyword_eq(token, "inline-size") {
            if size.replace(ContainerType::InlineSize).is_some() { return None; }
        } else {
            return None;
        }
    }
    Some((size.unwrap_or(ContainerType::Normal), scroll, anchored))
}

/// Serializes in grammar order: size kind, `scroll-state`, `anchored`.
pub(crate) fn serialize_container_type(kind: ContainerType, scroll: bool, anchored: bool) -> String {
    let size = match kind {
        ContainerType::Normal => None,
        ContainerType::Size => Some("size"),
        ContainerType::InlineSize => Some("inline-size"),
    };
    let parts: Vec<&str> = size.into_iter()
        .chain(scroll.then_some("scroll-state"))
        .chain(anchored.then_some("anchored"))
        .collect();
    if parts.is_empty() { "normal".into() } else { parts.join(" ") }
}

fn is_scroll_container(node: &WebCore) -> bool {
    let (x, y) = node.used_overflow();
    use crate::types::Overflow::*;
    [x, y].iter().any(|overflow| matches!(overflow, Auto | Scroll | Hidden))
}

fn direction_bits(offset: (f32, f32), range_x: (f32, f32), range_y: (f32, f32), user_x: bool, user_y: bool) -> u8 {
    const EPSILON: f32 = 0.5;
    let (x, y) = offset;
    let mut bits = 0;
    if user_y && y > range_y.0 + EPSILON { bits |= TOP; }
    if user_y && y < range_y.1 - EPSILON { bits |= BOTTOM; }
    if user_x && x > range_x.0 + EPSILON { bits |= LEFT; }
    if user_x && x < range_x.1 - EPSILON { bits |= RIGHT; }
    bits
}

/// Physical directions `node` can still be user-scrolled toward (`TOP` = it
/// can scroll up). css-conditional-5 §7.4: content reachable only
/// programmatically does not count, so an `overflow: hidden` axis never
/// matches (Chrome 155 matches it; the spec text is followed). Zero for a
/// box that is not a scroll container.
pub(crate) fn scrollable_directions(node: &WebCore) -> u8 {
    if !is_scroll_container(node) {
        return 0;
    }
    use crate::types::Overflow::*;
    let (overflow_x, overflow_y) = node.used_overflow();
    direction_bits((node.layout.scroll_left, node.layout.scroll_top),
        node.scroll_range_x(node.scrollport_content_width()),
        node.scroll_range_y(node.scrollport_content_height()),
        matches!(overflow_x, Auto | Scroll), matches!(overflow_y, Auto | Scroll))
}

/// The snapshot a scroll-state container carries on the container stack.
/// State comes from the last `prepare`; a box that became a scroll-state
/// container since then answers with its live scrollable directions only.
pub(crate) fn snapshot(node: &WebCore) -> Option<Snapshot> {
    let rare = node.style.rare();
    if !rare.container_scroll_state && !rare.container_anchored {
        return None;
    }
    let state = PREPARED.with(|prepared| prepared.borrow().1.get(&node.node_id).copied())
        .unwrap_or_else(|| ScrollState {
            scrollable: if rare.container_scroll_state { scrollable_directions(node) } else { 0 },
            fallback: if rare.container_anchored { rare.anchored_fallback } else { 0 },
            ..ScrollState::default()
        });
    let mode = node.style.text.writing_mode;
    Some(Snapshot {
        state,
        block_start: crate::types::logical::block_start_side(mode),
        inline_start: crate::types::logical::inline_start_side(mode, node.style.text.direction),
        scroll: rare.container_scroll_state,
        anchored: rare.container_anchored,
    })
}

/// The document element: the scroll-state container for the viewport.
fn document_element(root: &WebCore) -> Option<&WebCore> {
    if root.tag == "html" { return Some(root); }
    root.effective_children().iter().find(|child| child.tag == "html")
}

/// Measure every scroll-state container's state from the current layout.
fn compute(doc: &Document) -> HashMap<u32, ScrollState> {
    use crate::renderer::display_list_builder::StickyGeometryContext;
    use crate::types::{Display, Position, ScrollSnapContext};
    let mut out = HashMap::new();
    let context = ScrollSnapContext {
        viewport_w: doc.viewport_w, viewport_h: doc.viewport_h, root_font_px: doc.root_font_px(),
    };
    let viewport_body = Document::viewport_overflow_body(&doc.root);
    let html = document_element(&doc.root).map(|html| html.node_id);
    // Snap targets per snap container (0 = the viewport), measured on demand.
    let mut targets: HashMap<u32, HashMap<u32, u8>> = HashMap::new();
    let doc_h = doc.cached_scroll_height();
    let viewport_range = (doc.viewport_scroll_x_range(doc.viewport_w), (0.0, (doc_h - doc.viewport_h).max(0.0)));
    struct Walk<'a> {
        doc: &'a Document,
        context: ScrollSnapContext,
        viewport_body: Option<u32>,
        html: Option<u32>,
        viewport_range: ((f32, f32), (f32, f32)),
        targets: &'a mut HashMap<u32, HashMap<u32, u8>>,
        out: &'a mut HashMap<u32, ScrollState>,
    }
    impl Walk<'_> {
        fn snapped(&mut self, node: &WebCore, owner: Option<&WebCore>) -> u8 {
            if node.style.scroll_snap_align == crate::types::ScrollSnapAlign::None { return 0; }
            let doc = self.doc;
            let key = owner.map_or(0, |owner| owner.node_id);
            let (context, (range_x, range_y)) = (self.context, self.viewport_range);
            let targets = self.targets.entry(key).or_insert_with(|| {
                let mut found = HashMap::new();
                match owner {
                    Some(owner) => crate::types::current_snap_targets(owner, owner.scrollport_rect(),
                        (owner.layout.scroll_left, owner.layout.scroll_top),
                        owner.scroll_range_x(owner.scrollport_content_width()),
                        owner.scroll_range_y(owner.scrollport_content_height()), context, &mut found),
                    None => crate::types::current_snap_targets(&doc.root,
                        crate::types::Rect::new(0.0, 0.0, doc.viewport_w, doc.viewport_h),
                        (doc.scroll_x, doc.scroll_y), range_x, range_y, context, &mut found),
                }
                found
            });
            targets.get(&node.node_id).copied().unwrap_or(0)
        }

        fn visit<'n>(&mut self, node: &'n WebCore, mut sticky: StickyGeometryContext, owner: Option<&'n WebCore>) {
            if node.used_display() == Display::None { return; }
            let offset = sticky.enter(node);
            if node.style.rare().container_anchored && !node.style.rare().container_scroll_state {
                // Placement records the chosen fallback on the box's style.
                let state = ScrollState { fallback: node.style.rare().anchored_fallback, ..ScrollState::default() };
                self.out.insert(node.node_id, state);
            }
            if node.style.rare().container_scroll_state {
                let mut state = ScrollState {
                    fallback: if node.style.rare().container_anchored { node.style.rare().anchored_fallback } else { 0 },
                    ..ScrollState::default()
                };
                if node.style.box_.position == Position::Sticky {
                    let b = &node.style.box_;
                    const EPSILON: f32 = 0.01;
                    if offset.1 > EPSILON && !b.top.is_auto() { state.stuck |= TOP; }
                    if offset.1 < -EPSILON && !b.bottom.is_auto() { state.stuck |= BOTTOM; }
                    if offset.0 > EPSILON && !b.left.is_auto() { state.stuck |= LEFT; }
                    if offset.0 < -EPSILON && !b.right.is_auto() { state.stuck |= RIGHT; }
                }
                state.snapped = self.snapped(node, owner);
                if Some(node.node_id) == self.html {
                    // The viewport is the root element's scroller.
                    let doc = self.doc;
                    let (range_x, range_y) = self.viewport_range;
                    state.scrollable = direction_bits((doc.scroll_x, doc.scroll_y), range_x, range_y,
                        !doc.viewport_x_scroll_locked(), !doc.viewport_y_scroll_locked());
                    state.scrolled = doc.scroll_state.scrolled.get(&node.node_id).copied().unwrap_or(0);
                } else if self.viewport_body != Some(node.node_id) && is_scroll_container(node) {
                    state.scrollable = scrollable_directions(node);
                    state.scrolled = self.doc.scroll_state.scrolled.get(&node.node_id).copied().unwrap_or(0);
                }
                self.out.insert(node.node_id, state);
            }
            let owner = if Some(node.node_id) != self.html && crate::types::owns_snap_scrollport(node) {
                Some(node)
            } else { owner };
            for child in node.rendered_children() {
                self.visit(child, sticky, owner);
            }
        }
    }
    let mut walk = Walk { doc, context, viewport_body, html, viewport_range, targets: &mut targets, out: &mut out };
    walk.visit(&doc.root, StickyGeometryContext::new(doc), None);
    out
}

/// css-conditional-5 "run snapshot post-layout state steps": install the
/// state every scroll-state container answers with during this settlement.
/// That is the newest measurement of a *finished* layout (taken by
/// `refresh` after a scroll or a layout), so a query that changes geometry
/// sees its result one frame later instead of cycling within a frame. Only
/// the first settlement measures the base geometry itself.
pub(crate) fn prepare(doc: &mut Document) {
    if !stylesheet_has_queries(&doc.stylesheet) {
        if doc.scroll_state.last.take().is_some() {
            doc.scroll_state.pending = None;
        }
        PREPARED.with(|prepared| {
            let mut prepared = prepared.borrow_mut();
            if prepared.0 != doc.scroll_state.token || !prepared.1.is_empty() {
                *prepared = (doc.scroll_state.token, HashMap::new());
            }
        });
        return;
    }
    let states = match (doc.scroll_state.pending.take(), &doc.scroll_state.last) {
        (Some(pending), _) => pending,
        (None, Some(last)) => last.clone(),
        (None, None) => compute(doc),
    };
    PREPARED.with(|prepared| *prepared.borrow_mut() = (doc.scroll_state.token, states.clone()));
    doc.scroll_state.last = Some(states);
}

/// Measure the scroll state after a scroll or a layout. When it differs
/// from the snapshot the current styles use, keep it for the next
/// settlement and report that a restyle is needed. Free for documents
/// without scroll-state queries.
pub(crate) fn refresh(doc: &mut Document) -> bool {
    let Some(last) = &doc.scroll_state.last else { return false; };
    let fresh = compute(doc);
    let stale = &fresh != last;
    doc.scroll_state.pending = stale.then_some(fresh);
    stale
}

/// Whether a finished layout left the scroll-state snapshot stale, so a
/// restyle (the same style change event) follows; `refresh` without
/// recording it.
pub(crate) fn is_stale(doc: &Document) -> bool {
    doc.scroll_state.last.as_ref().is_some_and(|last| &compute(doc) != last)
}

/// Record a relative scroll of `id` (a box, or the document element for
/// the viewport) that moved it by `(dx, dy)`. Each axis keeps its last
/// direction until a relative scroll moves along that axis again.
pub(crate) fn note_relative_scroll(doc: &mut Document, id: u32, dx: f32, dy: f32) {
    const EPSILON: f32 = 0.01;
    if dx.abs() <= EPSILON && dy.abs() <= EPSILON { return; }
    let bits = doc.scroll_state.scrolled.entry(id).or_insert(0);
    if dx.abs() > EPSILON { *bits = *bits & !(LEFT | RIGHT) | if dx > 0.0 { RIGHT } else { LEFT }; }
    if dy.abs() > EPSILON { *bits = *bits & !(TOP | BOTTOM) | if dy > 0.0 { BOTTOM } else { TOP }; }
}

/// Drop the per-node scroll bookkeeping of a subtree leaving the document.
/// Its scroll offsets are not kept either, so an element inserted again
/// starts with no relative-scroll direction, no snapshot, no pending
/// smooth motion or scroll-end deadline and no scroll-anchoring serial,
/// rather than inheriting the state of its earlier life.
pub(crate) fn forget_nodes(doc: &mut Document, subtree: &crate::types::WebCore) {
    fn collect(node: &crate::types::WebCore, ids: &mut std::collections::HashSet<u32>) {
        if node.node_id != 0 {
            ids.insert(node.node_id);
        }
        for child in &node.children {
            collect(child, ids);
        }
    }
    let mut ids = std::collections::HashSet::new();
    collect(subtree, &mut ids);
    if ids.is_empty() {
        return;
    }
    let state = &mut doc.scroll_state;
    state.scrolled.retain(|id, _| !ids.contains(id));
    for snapshot in [&mut state.last, &mut state.pending].into_iter().flatten() {
        snapshot.retain(|id, _| !ids.contains(id));
    }
    doc.scroll_action_serial.retain(|id, _| !ids.contains(id));
    doc.smooth_scrolls.retain(|scroll| !ids.contains(&scroll.element_id));
    doc.user_scroll_end_deadlines.retain(|(id, _)| !ids.contains(id));
}

/// The scroll-state container id of the viewport (the document element).
pub(crate) fn viewport_container(doc: &Document) -> Option<u32> {
    document_element(&doc.root).map(|html| html.node_id)
}

/// Whether any `@container` rule queries `scroll-state()`. Scroll extents
/// exist only after a box's children are laid out, so these queries are
/// answered by the post-layout settlement loop, not during geometry.
pub(crate) fn stylesheet_has_queries(stylesheet: &super::Stylesheet) -> bool {
    stylesheet.rules.iter().any(|rule| {
        std::iter::once(&rule.container_condition)
            .chain(&rule.nested_container_conditions)
            .any(|condition| super::syntax::find_function(condition, "scroll-state").is_some()
                || super::syntax::find_function(condition, "anchored").is_some())
    })
}

/// Run `f` with `state` as the container answering scroll-state queries.
pub(crate) fn with_container<R>(state: Option<Snapshot>, f: impl FnOnce() -> R) -> R {
    let previous = CURRENT.with(|current| current.replace(state));
    let result = f();
    CURRENT.with(|current| current.set(previous));
    result
}

/// The answer of one `scroll-state(…)` function: `None` when the nearest
/// container is not a scroll-state container (it is skipped in selection),
/// `Some(None)` for an unknown feature.
pub(crate) fn evaluate(function: &str) -> Option<Option<bool>> {
    let state = CURRENT.with(Cell::get).filter(|state| state.scroll)?;
    let body = function.trim();
    let body = body.strip_prefix("scroll-state(")?.strip_suffix(')')?;
    Some(query(body.trim(), state, feature))
}

/// css-anchor-position-2 `anchored(…)`: `None` when the nearest container
/// is not an anchored container, `Some(None)` for an unknown feature.
/// `fallback` alone is true while any fallback option is in use;
/// `fallback: none` while none is; `fallback: <option>` while that one is.
pub(crate) fn evaluate_anchored(function: &str) -> Option<Option<bool>> {
    let state = CURRENT.with(Cell::get).filter(|state| state.anchored)?;
    let body = function.trim();
    let body = body.strip_prefix("anchored(")?.strip_suffix(')')?;
    Some(query(body.trim(), state, anchored_feature))
}

fn anchored_feature(source: &str, snapshot: Snapshot) -> Option<bool> {
    let (name, value) = match source.split_once(':') {
        Some((name, value)) => (name.trim(), Some(value.trim())),
        None => (source.trim(), None),
    };
    if !name.eq_ignore_ascii_case("fallback") { return None; }
    match value {
        None => Some(snapshot.state.fallback != 0),
        Some(value) => anchored_fallback_matches(value, snapshot.state.fallback),
    }
}

fn side_bit(side: PhysicalSide) -> u8 {
    match side {
        PhysicalSide::Top => TOP,
        PhysicalSide::Right => RIGHT,
        PhysicalSide::Bottom => BOTTOM,
        PhysicalSide::Left => LEFT,
    }
}

fn opposite(side: PhysicalSide) -> PhysicalSide {
    match side {
        PhysicalSide::Top => PhysicalSide::Bottom,
        PhysicalSide::Bottom => PhysicalSide::Top,
        PhysicalSide::Left => PhysicalSide::Right,
        PhysicalSide::Right => PhysicalSide::Left,
    }
}

/// `<scroll-state-query>`: a feature, `not`, or `and`/`or` chains of
/// parenthesized queries.
fn query(source: &str, state: Snapshot, feature: fn(&str, Snapshot) -> Option<bool>) -> Option<bool> {
    let source = source.trim();
    if let Some((0, end)) = super::find_keyword_outside_parens(source, "not") {
        return query(strip_parens(&source[end..])?, state, feature).map(|value| !value);
    }
    for keyword in ["and", "or"] {
        if super::find_keyword_outside_parens(source, keyword).is_some() {
            let mut result: Option<bool> = Some(keyword == "and");
            let mut rest = source;
            loop {
                let (operand, next) = match super::find_keyword_outside_parens(rest, keyword) {
                    Some((start, end)) => (&rest[..start], Some(&rest[end..])),
                    None => (rest, None),
                };
                let value = query(strip_parens(operand)?, state, feature);
                result = match (result, value) {
                    (Some(a), Some(b)) => Some(if keyword == "and" { a && b } else { a || b }),
                    _ => None,
                };
                match next { Some(next) => rest = next, None => break }
            }
            return result;
        }
    }
    if let Some(inner) = strip_parens(source).filter(|_| source.starts_with('(')) {
        return query(inner, state, feature);
    }
    feature(source, state)
}

fn strip_parens(source: &str) -> Option<&str> {
    let source = source.trim();
    if let Some(inner) = source.strip_prefix('(') {
        let (body, end) = super::syntax::function_body(source, 1)?;
        let _ = inner;
        return (end == source.len()).then_some(body);
    }
    Some(source)
}

fn feature(source: &str, snapshot: Snapshot) -> Option<bool> {
    let (name, value) = match source.split_once(':') {
        Some((name, value)) => (name.trim(), Some(value.trim())),
        None => (source.trim(), None),
    };
    let Snapshot { state, block_start, inline_start, .. } = snapshot;
    let side = |value: &str| -> Option<u8> {
        Some(match value {
            "top" => TOP,
            "bottom" => BOTTOM,
            "left" => LEFT,
            "right" => RIGHT,
            "block-start" => side_bit(block_start),
            "block-end" => side_bit(opposite(block_start)),
            "inline-start" => side_bit(inline_start),
            "inline-end" => side_bit(opposite(inline_start)),
            _ => return None,
        })
    };
    let axis = |value: &str| -> Option<u8> {
        Some(match value {
            "x" => LEFT | RIGHT,
            "y" => TOP | BOTTOM,
            "block" => side_bit(block_start) | side_bit(opposite(block_start)),
            "inline" => side_bit(inline_start) | side_bit(opposite(inline_start)),
            _ => return None,
        })
    };
    let directional = |bits: u8, axes: bool| -> Option<bool> {
        let Some(value) = value else { return Some(bits != 0); };
        if value == "none" { return Some(bits == 0); }
        let mask = side(value).or_else(|| axes.then(|| axis(value)).flatten())?;
        Some(bits & mask != 0)
    };
    match name {
        "scrollable" => directional(state.scrollable, true),
        "scrolled" => directional(state.scrolled, true),
        // Opposite edges of one axis never match together; there are no axis values.
        "stuck" => directional(state.stuck, false),
        "snapped" => {
            let bits = state.snapped;
            let Some(value) = value else { return Some(bits != 0); };
            // `block`/`inline` follow the query container's own writing mode.
            let block_x = matches!(block_start, PhysicalSide::Left | PhysicalSide::Right);
            let (block, inline) = if block_x { (SNAP_X, SNAP_Y) } else { (SNAP_Y, SNAP_X) };
            Some(match value {
                "none" => bits == 0,
                "x" => bits & SNAP_X != 0,
                "y" => bits & SNAP_Y != 0,
                "block" => bits & block != 0,
                "inline" => bits & inline != 0,
                "both" => bits == SNAP_X | SNAP_Y,
                _ => return None,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_type_grammar_combines_size_and_scroll_state() {
        assert_eq!(parse_container_type("scroll-state"), Some((ContainerType::Normal, true, false)));
        assert_eq!(parse_container_type("size scroll-state"), Some((ContainerType::Size, true, false)));
        assert_eq!(parse_container_type("scroll-state inline-size"), Some((ContainerType::InlineSize, true, false)));
        assert_eq!(parse_container_type("normal"), Some((ContainerType::Normal, false, false)));
        // Chrome 155 rejects these too.
        assert_eq!(parse_container_type("scroll-state scroll-state"), None);
        assert_eq!(parse_container_type("normal scroll-state"), None);
        assert_eq!(parse_container_type("size inline-size"), None);
        assert_eq!(serialize_container_type(ContainerType::Size, true, false), "size scroll-state");
    }

    /// css-anchor-position-2 `anchored` (WPT css-anchor-position
    /// `container-queries/container-type-anchored-{parsing,computed}`).
    #[test]
    fn container_type_grammar_accepts_anchored() {
        assert_eq!(parse_container_type("anchored"), Some((ContainerType::Normal, false, true)));
        assert_eq!(parse_container_type("anchored inline-size"), Some((ContainerType::InlineSize, false, true)));
        assert_eq!(parse_container_type("anchored scroll-state size"), Some((ContainerType::Size, true, true)));
        assert_eq!(parse_container_type("anchored anchored"), None);
        assert_eq!(parse_container_type("normal anchored"), None);
        assert_eq!(serialize_container_type(ContainerType::Normal, false, true), "anchored");
        assert_eq!(serialize_container_type(ContainerType::InlineSize, false, true), "inline-size anchored");
        assert_eq!(serialize_container_type(ContainerType::Size, true, true), "size scroll-state anchored");
        assert_eq!(serialize_container_type(ContainerType::Normal, false, false), "normal");
    }

    fn snap(state: ScrollState, block_start: PhysicalSide, inline_start: PhysicalSide) -> Snapshot {
        Snapshot { state, block_start, inline_start, scroll: true, anchored: false }
    }

    #[test]
    fn scrollable_features_map_logical_directions() {
        let horizontal = snap(ScrollState { scrollable: TOP | RIGHT, ..Default::default() },
            PhysicalSide::Top, PhysicalSide::Left);
        let eval = |q: &str, state| with_container(Some(state), || evaluate(q));
        assert_eq!(eval("scroll-state(scrollable: top)", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrollable: bottom)", horizontal), Some(Some(false)));
        assert_eq!(eval("scroll-state(scrollable: x)", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrollable: inline-end)", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrollable: block-end)", horizontal), Some(Some(false)));
        assert_eq!(eval("scroll-state(scrollable)", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrollable: none)", horizontal), Some(Some(false)));
        assert_eq!(eval("scroll-state((scrollable: top) and (scrollable: bottom))", horizontal), Some(Some(false)));
        assert_eq!(eval("scroll-state((scrollable: top) or (scrollable: bottom))", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(not (scrollable: bottom))", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(stuck: top)", horizontal), Some(Some(false)));
        assert_eq!(eval("scroll-state(stuck: none)", horizontal), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrollable: sideways)", horizontal), Some(None));
        assert_eq!(eval("scroll-state(bogus: top)", horizontal), Some(None));
        // vertical-rl: block-start is the right side.
        let vertical = snap(ScrollState { scrollable: LEFT, ..Default::default() },
            PhysicalSide::Right, PhysicalSide::Top);
        assert_eq!(eval("scroll-state(scrollable: block-end)", vertical), Some(Some(true)));
        assert_eq!(with_container(None, || evaluate("scroll-state(scrollable)")), None);
    }

    #[test]
    fn stuck_snapped_and_scrolled_features() {
        let eval = |q: &str, state| with_container(Some(state), || evaluate(q));
        let stuck = snap(ScrollState { stuck: BOTTOM, ..Default::default() }, PhysicalSide::Top, PhysicalSide::Left);
        assert_eq!(eval("scroll-state(stuck: bottom)", stuck), Some(Some(true)));
        assert_eq!(eval("scroll-state(stuck: block-end)", stuck), Some(Some(true)));
        assert_eq!(eval("scroll-state(stuck)", stuck), Some(Some(true)));
        assert_eq!(eval("scroll-state(stuck: none)", stuck), Some(Some(false)));
        assert_eq!(eval("scroll-state(stuck: top)", stuck), Some(Some(false)));
        // `stuck` has no axis values.
        assert_eq!(eval("scroll-state(stuck: y)", stuck), Some(None));
        // vertical-lr/rtl: the bottom edge is inline-start (WPT stuck-writing-direction).
        let vlr_rtl = snap(stuck.state, PhysicalSide::Left, PhysicalSide::Bottom);
        assert_eq!(eval("scroll-state(stuck: inline-start)", vlr_rtl), Some(Some(true)));
        // vertical-lr snapped element in a y-snapping scroller: `inline`, `y` (WPT snapped-wm).
        let snapped = snap(ScrollState { snapped: SNAP_Y, ..Default::default() }, PhysicalSide::Left, PhysicalSide::Top);
        assert_eq!(eval("scroll-state(snapped: inline)", snapped), Some(Some(true)));
        assert_eq!(eval("scroll-state(snapped: block)", snapped), Some(Some(false)));
        assert_eq!(eval("scroll-state(snapped: y)", snapped), Some(Some(true)));
        assert_eq!(eval("scroll-state(snapped: both)", snapped), Some(Some(false)));
        assert_eq!(eval("scroll-state(snapped: none)", snapped), Some(Some(false)));
        let both = snap(ScrollState { snapped: SNAP_X | SNAP_Y, ..Default::default() }, PhysicalSide::Top, PhysicalSide::Left);
        assert_eq!(eval("scroll-state(snapped: both)", both), Some(Some(true)));
        assert_eq!(eval("scroll-state(snapped: top)", both), Some(None));
        let scrolled = snap(ScrollState { scrolled: RIGHT | TOP, ..Default::default() }, PhysicalSide::Top, PhysicalSide::Left);
        assert_eq!(eval("scroll-state(scrolled: right)", scrolled), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrolled: inline-end)", scrolled), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrolled: block-start)", scrolled), Some(Some(true)));
        assert_eq!(eval("scroll-state(scrolled: bottom)", scrolled), Some(Some(false)));
        assert_eq!(eval("scroll-state(scrolled: none)", scrolled), Some(Some(false)));
    }
}
