//! Opt-in geometry preparation, including validated initial full-cascade staging.

use super::LayoutEngine;
use crate::types::{ComputedStyle, Display, Document, WebCore};
use std::sync::{mpsc, Arc};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreparationPoll {
    Pending,
    Applied,
    Stale,
    Unsupported,
}

/// Why a settled cascade result cannot continue into private geometry: the
/// same admission joint geometry applies, read on the prepared styles against
/// the live document's runtime history. `None` admits.
pub(crate) fn joint_cascade_rejection(candidate: &Document, history: &Document,
    engine: &LayoutEngine, width: f32, height: f32,
) -> Option<String> {
    GeometryPreparation::joint_eligibility_with_history(candidate, history, None, engine,
        width, height, has_container_rules(candidate))
        .err()
        .map(|rejection| format!("{:?}#{}", rejection.reason, rejection.node_id.unwrap_or(0)))
}

/// First failure in canonical initial admission order; no diagnostic tree scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InitialGeometryRejectionReason {
    InvalidViewport,
    InvalidScale,
    ViewportMismatch,
    DevicePixelRatioMismatch,
    ActiveAnimationState,
    FinishedAnimations,
    AnimationOverrides,
    SmoothScroll,
    ContainerFontUnits,
    ContainerStyleQueries,
    ContainerRules,
    ViewTransitionContainerSettlement,
    DepthLimit,
    ShadowRoot,
    ProjectedSlot,
    Component,
    AnimationDeclaration,
    TransitionTarget,
    SvgAnimation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InitialGeometryRejection {
    pub reason: InitialGeometryRejectionReason,
    pub node_id: Option<u32>,
    pub rule_index: Option<usize>,
}

#[cfg(test)]
thread_local! {
    static INITIAL_ELIGIBILITY_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AUTHORED_CHILD_BUFFERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AUTHORED_CURSOR_NODE_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AUTHORED_COMMIT_REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PREPARATION_TREE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RUN_STYLE_DEEP_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PRIVATE_INDEX_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PRIVATE_INDEX_BUILDS: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> = const { std::cell::RefCell::new(None) };
    // Scoped observer for the ignored resize work diagnostic only.
    static GEOMETRY_INLINE_WORK_OBSERVER: std::cell::RefCell<Option<mpsc::Sender<(std::thread::ThreadId, [usize; 4])>>> = const { std::cell::RefCell::new(None) };
    static VISIBLE_OBSERVER_MAP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) struct GeometryPreparation {
    cancellation: Arc<GeometryCancellation>,
    animation_restore: crate::css::AnimationStyleRestore,
    initial_stage_pending: bool,
    prepared_resize: Option<super::PreparedLayoutStyles<'static>>,
    inputs: Inputs,
    receiver: mpsc::Receiver<GeometryOutput>,
    visible_receiver: Option<mpsc::Receiver<VisibleGeometrySnapshot>>,
    finished: bool,
    visible_prefix_admitted: bool,
    running: Arc<AtomicBool>,
    installed_fonts: bool,
    #[cfg(test)]
    geometry_passes: Arc<std::sync::atomic::AtomicUsize>,
}

pub(crate) enum ResizePreparationStart {
    Ineligible,
    Pending(GeometryPreparation),
    Completed,
}

enum GeometryOutput {
    Geometry(Document),
    InitialSettlement(InitialSettlementOutput),
}

// Constructed only after canonical private geometry and container settlement.
struct InitialSettlementOutput {
    document: Document,
    generation_delta: u64,
}

/// The existing cancellation allocation identifies one job independently of
/// document generations. A weak token retains identity, never worker work.
#[derive(Clone)]
pub(crate) struct GeometryJobIdentity(std::sync::Weak<GeometryCancellation>);

/// Private snapshot work only. Publication and retirement share a short fence;
/// recursive work probes the atomic without taking that lock.
#[derive(Default)]
pub(super) struct GeometryCancellation {
    cancelled: AtomicBool,
    publication: std::sync::Mutex<()>,
    #[cfg(test)]
    checkpoints: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    cancel_at: std::sync::atomic::AtomicUsize,
}

struct GeometryCancelled;

impl GeometryCancellation {
    fn cancel(&self) {
        let _publication = self.publication.lock().unwrap();
        self.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn checkpoint(&self) {
        #[cfg(test)]
        {
            let count = self.checkpoints.fetch_add(1, Ordering::Relaxed) + 1;
            let limit = self.cancel_at.load(Ordering::Relaxed);
            if limit != 0 && count >= limit { self.cancel(); }
        }
        if self.cancelled.load(Ordering::Acquire) {
            // resume_unwind does not invoke the process panic hook. Never abort
            // an owner pass; only private worker engines carry this token.
            // Abort-profile builds still fence publication but cannot unwind.
            #[cfg(panic = "unwind")]
            std::panic::resume_unwind(Box::new(GeometryCancelled));
        }
    }

    fn publish(&self, send: impl FnOnce() -> bool) -> bool {
        let _publication = self.publication.lock().unwrap();
        !self.cancelled.load(Ordering::Acquire) && send()
    }
}

fn run_geometry_task(task: impl FnOnce()) -> bool {
    #[cfg(panic = "unwind")]
    {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)) {
            Ok(()) => true,
            Err(payload) if payload.is::<GeometryCancelled>() => false,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
    #[cfg(not(panic = "unwind"))]
    { task(); true }
}

impl Drop for GeometryPreparation {
    fn drop(&mut self) { self.cancellation.cancel(); }
}

/// Dormant proof of a completed prefix, not permission to publish the whole
/// candidate or its scroll extent. The suffix and full-result fence remain live.
#[allow(dead_code)]
#[derive(Debug, PartialEq)]
pub(crate) struct VisibleGeometryCheckpoint {
    pub prefix: std::ops::Range<usize>,
    pub visible_band: crate::types::Rect,
    pub input_generation: u64,
}

/// Ancestor placement is final, but its block extent is deliberately absent.
/// Consumers must not turn this into a synthetic laid-out ancestor box.
#[derive(Clone, Debug)]
pub(crate) struct VisibleAncestorScaffold {
    pub path: Vec<usize>,
    pub node_id: u32,
    pub style: Arc<ComputedStyle>,
    pub content_x: f32,
    pub content_y: f32,
    pub content_width: f32,
    pub completed_children: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct VisibleCompletedSubtree {
    pub path: Vec<usize>,
    pub node: WebCore,
}

/// Separate from a Document: no unresolved ancestor heights or tail geometry
/// can accidentally enter the ordinary renderer or full-result commit.
#[derive(Debug)]
pub(crate) struct VisibleGeometrySnapshot {
    pub scaffolds: Vec<VisibleAncestorScaffold>,
    pub completed: Vec<VisibleCompletedSubtree>,
    pub visible_band: crate::types::Rect,
    pub input_generation: u64,
    /// Root scroll extent the checkpoint paints its viewport scrollbar for.
    /// The worker publishes only the proven prefix bottom (the tail extent is
    /// unknown); admission raises it to the live committed extent, which is
    /// what scroll input keeps clamping against while the checkpoint shows.
    pub scroll_height: f32,
    /// Horizontal extent represented by the same admitted viewport snapshot.
    pub scroll_width: f32,
}

fn flow_length(length: &crate::types::CssLength) -> bool {
    length.is_auto() || fixed_extent(length).is_some()
}

// A closed initial paint/placement subset. Equality deliberately rejects every
// unlisted effect, including positioning, collapse-changing margins, columns,
// clipping, transforms, generated content and height-dependent decorations.
fn checkpoint_style(node: &WebCore) -> bool {
    checkpoint_style_of(node.style.as_ref(), node.attributes.get("href").is_some())
}

/// The style half of `checkpoint_style`, shared with the checkpoint builder,
/// which holds only a scaffold's style. `href_attribute` is the node's own link.
pub(crate) fn checkpoint_style_of(s: &ComputedStyle, href_attribute: bool) -> bool {
    if !matches!(s.box_.display, Display::Block | Display::Flex | Display::Inline)
        || !flow_length(&s.box_.width) || !flow_length(&s.box_.height)
        || !matches!(s.font.font_size, crate::types::CssLength::Px(v) if v.is_finite() && v > 0.0)
    { return false; }
    let mut plain = ComputedStyle::default();
    plain.local_inherited_properties = s.local_inherited_properties;
    plain.is_flex_or_grid_item = s.is_flex_or_grid_item;
    plain.box_.display = s.box_.display;
    plain.box_.width = s.box_.width.clone();
    plain.box_.height = s.box_.height.clone();
    plain.text.color = s.text.color;
    plain.background.background_color = s.background.background_color;
    plain.font.font_family = s.font.font_family.clone();
    plain.font.font_size = s.font.font_size.clone();
    plain.font.font_weight = s.font.font_weight;
    plain.font.font_style = s.font.font_style;
    if s == &plain { return true; }
    plain.relative_font_weight_base = s.relative_font_weight_base;
    if [s.border.border_top_style, s.border.border_right_style, s.border.border_bottom_style, s.border.border_left_style]
        .into_iter().any(|border| border != crate::types::BorderStyle::None)
    { return false; }
    plain.border.border_top_width = s.border.border_top_width.clone();
    plain.border.border_right_width = s.border.border_right_width.clone();
    plain.border.border_bottom_width = s.border.border_bottom_width.clone();
    plain.border.border_left_width = s.border.border_left_width.clone();
    plain.border.border_top_color = s.border.border_top_color;
    plain.border.border_right_color = s.border.border_right_color;
    plain.border.border_bottom_color = s.border.border_bottom_color;
    plain.border.border_left_color = s.border.border_left_color;
    // Paint selects the visited branch only through a link target, and the
    // universal UA `:visited` rule gives every element one; without a target
    // it cannot affect pixels.
    if s.href.is_empty() && !href_attribute
    { plain.visited_style = s.visited_style.clone(); }
    if s.rare.is_some() {
        let rare = s.rare();
        if rare.background_image_count > 1 { return false; }
        let expected = plain.rare_mut();
        expected.background_image_count = rare.background_image_count;
        expected.background_list_lengths = rare.background_list_lengths;
    }
    if ![&s.spacing.margin_top, &s.spacing.margin_right, &s.spacing.margin_bottom, &s.spacing.margin_left,
        &s.spacing.padding_top, &s.spacing.padding_right, &s.spacing.padding_bottom, &s.spacing.padding_left]
        .into_iter().all(zero_edge)
    { return false; }
    plain.spacing.margin_top = s.spacing.margin_top.clone();
    plain.spacing.margin_right = s.spacing.margin_right.clone();
    plain.spacing.margin_bottom = s.spacing.margin_bottom.clone();
    plain.spacing.margin_left = s.spacing.margin_left.clone();
    plain.spacing.padding_top = s.spacing.padding_top.clone();
    plain.spacing.padding_right = s.spacing.padding_right.clone();
    plain.spacing.padding_bottom = s.spacing.padding_bottom.clone();
    plain.spacing.padding_left = s.spacing.padding_left.clone();
    s == &plain
}

fn checkpoint_tree(node: &WebCore, depth: usize) -> bool {
    depth < 256 && node.node_id != 0 && node.shadow_root.is_none()
        && !node.cascade_dirty && checkpoint_style(node)
        && matches!(node.tag.as_str(), "html" | "body" | "main" | "section" | "div" | "span" | "#text" | "img")
        && node.children.iter().all(|child| checkpoint_tree(child, depth + 1))
}

fn checkpoint_structure(node: &WebCore, depth: usize, ids: &mut std::collections::HashSet<u32>) -> bool {
    depth < 256 && node.node_id != 0 && ids.insert(node.node_id)
        && node.shadow_root.is_none() && !node.cascade_dirty
        && !crate::types::is_projected_slot_subtree(node)
        && node.children.iter().all(|child| checkpoint_structure(child, depth + 1, ids))
}

// Completed islands retain canonical styles and internal layout. Their paint
// must not depend on another island or escape into its stacking order.
fn completed_paint_closed(node: &WebCore) -> bool {
    let s = node.style.as_ref();
    (node.node_id != 0 || anonymous(node)) && node.shadow_root.is_none()
        && !matches!(s.box_.position, crate::types::Position::Absolute
            | crate::types::Position::Fixed | crate::types::Position::Sticky)
        && s.box_.z_index_is_auto && s.effects.mix_blend_mode == crate::types::MixBlendMode::Normal
        && s.rare().backdrop_filter.is_empty()
        && node.svg_document.is_none() && node.mask_images.is_none()
        && s.rare().mask_image_url.is_empty() && s.rare().additional_mask_images.is_empty()
        && !matches!(node.tag.as_str(), "svg" | "use" | "canvas" | "video" | "iframe")
        && node.children.iter().all(completed_paint_closed)
}

pub(crate) fn completed_placement_closed(node: &WebCore) -> bool {
    node.style.box_.position == crate::types::Position::Static
        && node.style.box_.float == crate::types::Float::None
        && node.layout.resolved_margin_top == 0.0
        && node.layout.resolved_margin_bottom == 0.0
        && node.layout.collapsed_margin_groups_are_empty()
        && completed_paint_closed(node)
}

#[derive(Clone, Copy)]
struct TailPaintCertificate {
    top: f32,
    advance: f32,
}

fn zero_edge(value: &crate::types::CssLength) -> bool {
    matches!(value, crate::types::CssLength::Zero | crate::types::CssLength::Px(0.0))
}

fn clipped_descendants_closed(node: &WebCore) -> bool {
    let s = node.style.as_ref();
    !matches!(s.box_.position, crate::types::Position::Absolute
        | crate::types::Position::Fixed | crate::types::Position::Sticky)
        && !s.has_transform() && s.effects.transform.is_empty() && s.effects.css_filter.ops.is_empty()
        && s.effects.perspective == "none" && s.offset_path == "none"
        && s.rare().filter.is_empty()
        && s.rare().backdrop_filter.is_empty()
        && s.effects.mix_blend_mode == crate::types::MixBlendMode::Normal
        && node.shadow_root.is_none()
        && !matches!(node.tag.as_str(), "svg" | "use" | "iframe" | "video" | "canvas")
        && node.children.iter().all(clipped_descendants_closed)
}

fn tail_paint_certificate(node: &WebCore, width: f32, root_font_px: f32) -> Option<TailPaintCertificate> {
    // Preserve the original effect-free, nontextual suffix proof. Its extent
    // need not be measured: subsequent flow origins cannot move backwards.
    if checkpoint_tree(node, 0) && future_paint_closed(node) {
        return Some(TailPaintCertificate { top: 0.0, advance: 0.0 });
    }
    let s = node.style.as_ref();
    let height = fixed_extent(&s.box_.height)?;
    let content_width = if s.box_.width.is_auto() { width } else { fixed_extent(&s.box_.width)? };
    let font_px = match s.font.font_size {
        crate::types::CssLength::Px(px) if px.is_finite() && px > 0.0 => px,
        _ => return None,
    };
    let two_axes = node.has_paint_containment()
        || matches!(s.box_.overflow_x, crate::types::Overflow::Hidden | crate::types::Overflow::Clip)
            && matches!(s.box_.overflow_y, crate::types::Overflow::Hidden | crate::types::Overflow::Clip);
    if !two_axes || !super::block::node_establishes_bfc(node)
        || node.is_atomic_inline_replaced()
        || !matches!(s.box_.display, Display::Block | Display::FlowRoot)
        || s.box_.position != crate::types::Position::Static || s.box_.float != crate::types::Float::None
        || ![&s.spacing.margin_top, &s.spacing.margin_right, &s.spacing.margin_bottom, &s.spacing.margin_left,
            &s.spacing.padding_top, &s.spacing.padding_right, &s.spacing.padding_bottom, &s.spacing.padding_left].into_iter().all(zero_edge)
        || ![s.border.border_top_style, s.border.border_right_style, s.border.border_bottom_style, s.border.border_left_style]
            .into_iter().all(|edge| edge == crate::types::BorderStyle::None)
        || !s.box_.min_width.is_auto() || !s.box_.max_width.is_none()
        || !s.box_.min_height.is_auto() || !s.box_.max_height.is_none() || s.box_.aspect_ratio.is_some()
        || s.text.writing_mode != crate::types::WritingMode::HorizontalTB
        || s.before_style.is_some() || s.after_style.is_some()
        || !s.effects.box_shadow.is_empty() || s.rare().box_shadow_values.is_some()
        || s.border.outline_style != crate::types::BorderStyle::None
        || s.border.border_image_source != "none"
        || !clipped_descendants_closed(node)
        || !content_width.is_finite() || content_width <= 0.0
    { return None; }
    // Zero edges and a definite height prove this shell without laying out any
    // descendant. Use the renderer's canonical clip-margin resolution, not a
    // line-box/font-metric approximation of the unfinished glyph ink.
    let mut shell = WebCore::new(&node.tag);
    shell.style = node.style.clone();
    let rect = crate::types::Rect::new(0.0, 0.0, content_width, height);
    shell.layout.content_rect = rect;
    shell.layout.padding_rect = rect;
    shell.layout.border_rect = rect;
    shell.layout.margin_rect = rect;
    if s.rare().overflow_clip_margin_sides.is_some() { return None; }
    let (_, margin) = crate::css::parse_overflow_clip_margin(&s.overflow_clip_margin)?;
    // Context-dependent lengths require the worker's query/viewport context;
    // no source-only certificate may silently resolve them in a different one.
    if !matches!(margin, crate::types::CssLength::Zero | crate::types::CssLength::Px(_)) { return None; }
    shell.layout.resolved_overflow_clip_margin = margin.resolve(font_px, width, root_font_px);
    let clip = crate::css::overflow_clip_rect_for_node(&shell, 0.0, 0.0, font_px, root_font_px);
    if ![clip.x, clip.y, clip.w, clip.h].into_iter().all(f32::is_finite) { return None; }
    Some(TailPaintCertificate { top: clip.y.min(0.0), advance: height })
}

fn tail_certificates_closed(certificates: &[Option<TailPaintCertificate>], mut origin: f32, band_bottom: f32) -> bool {
    certificates.iter().all(|certificate| {
        let Some(certificate) = certificate else { return false; };
        if !origin.is_finite() || origin + certificate.top < band_bottom { return false; }
        origin += certificate.advance;
        origin.is_finite()
    })
}

fn scaffold_style(node: &WebCore) -> bool {
    checkpoint_style(node) && node.style.box_.display == Display::Block && node.text.is_empty()
        && (matches!(node.tag.as_str(), "html" | "body")
            || node.style.background.background_color == crate::types::Color::TRANSPARENT)
        && node.children.iter().all(|child| child.style.box_.display != Display::Inline)
}

// Unshaped glyph ink can escape line boxes. Until the worker supplies a font
// ink bound, do not certify an unfinished textual suffix as paint-inert above
// its flow origin. Completed text is a separate, already measured subtree.
fn future_paint_closed(node: &WebCore) -> bool {
    node.text.chars().all(char::is_whitespace)
        && node.style.box_.display != Display::Inline
        && node.children.iter().all(future_paint_closed)
}

pub(crate) fn checkpoint_complete(node: &WebCore) -> bool {
    checkpoint_complete_scratch::<false>(node)
}

fn checkpoint_complete_scratch<const COUNT: bool>(node: &WebCore) -> bool {
    fn complete<const COUNT: bool>(node: &WebCore, paragraph: Option<&WebCore>,
        path: &mut Vec<usize>, paragraph_start: usize) -> bool {
        #[cfg(test)]
        if COUNT { checkpoint_path_tests::record_visit(node, &path[paragraph_start..]); }
        // Hidden descendants need no box layout and cannot contribute paint.
        // Their source/style identity remains fenced by checkpoint validation.
        if node.used_display() == Display::None {
            return [node.layout.content_rect, node.layout.padding_rect,
                node.layout.border_rect, node.layout.margin_rect].into_iter().all(|rect|
                    rect.x.is_finite() && rect.y.is_finite() && rect.w == 0.0 && rect.h == 0.0);
        }
        // Fragment-only inline descendants are laid out by the paragraph, not
        // layout_box. Their independent box dirty flags are not a completion
        // signal; current paragraph runs and fragments prove their ownership.
        let fragment_owned = paragraph.is_some_and(|owner|
            node.used_display() == Display::Inline && node.layout.line_cache.is_empty()
                && node.layout.inline_input_key == 0
                && node.style.box_.position == crate::types::Position::Static
                && node.style.box_.float == crate::types::Float::None
                && !node.is_atomic_inline_replaced()
                && ((!node.layout.box_fragments.is_empty()
                    && owner.layout.inline_runs.iter().any(|run| run.path.starts_with(&path[paragraph_start..])))
                    || (node.is_text_node() && !node.layout.layout_dirty
                        && node.layout.content_rect.w == 0.0 && node.layout.content_rect.h == 0.0
                        && node.text.chars().all(char::is_whitespace))));
        if (!fragment_owned && (node.layout.layout_dirty || node.layout.intrinsic_dirty
            || node.has_dirty_layout_descendant))
            || ![node.layout.content_rect, node.layout.padding_rect,
                node.layout.border_rect, node.layout.margin_rect].into_iter().all(|r|
                    [r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite) && r.w >= 0.0 && r.h >= 0.0)
        { return false; }
        let owner = if node.layout.line_cache.is_empty() { paragraph } else { Some(node) };
        node.children.iter().enumerate().all(|(index, child)| {
            // A paragraph resets the logical path without discarding shared scratch.
            let child_start = if node.layout.line_cache.is_empty() { paragraph_start } else { path.len() };
            #[cfg(test)]
            let capacity = if COUNT { path.capacity() } else { 0 };
            path.push(index);
            #[cfg(test)]
            if COUNT { checkpoint_path_tests::record_edge(0, usize::from(path.capacity() != capacity)); }
            let complete = complete::<COUNT>(child, owner, path, child_start);
            path.pop();
            complete
        })
    }
    complete::<COUNT>(node, None, &mut Vec::new(), 0)
}

#[cfg(test)]
mod checkpoint_path_tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    #[derive(Default, Debug, PartialEq, Eq)]
    struct Work {
        visits: Vec<(u32, Vec<usize>)>,
        edges: usize,
        copied_indices: usize,
        capacity_growths: usize,
    }
    thread_local! {
        static WORK: RefCell<Work> = RefCell::new(Work::default());
    }
    pub(super) fn record_visit(node: &WebCore, path: &[usize]) {
        WORK.with(|work| work.borrow_mut().visits.push((node.node_id, path.to_vec())));
    }
    pub(super) fn record_edge(copied: usize, capacity_growths: usize) {
        WORK.with(|work| {
            let mut work = work.borrow_mut();
            work.edges += 1;
            work.copied_indices += copied;
            work.capacity_growths += capacity_growths;
        });
    }
    fn measured(run: impl FnOnce() -> bool) -> (bool, Work) {
        struct Restore(Option<Work>);
        impl Drop for Restore {
            fn drop(&mut self) { WORK.with(|work| { work.replace(self.0.take().unwrap()); }); }
        }
        let _restore = Restore(Some(WORK.with(|work| work.replace(Work::default()))));
        let result = run();
        (result, WORK.with(|work| work.replace(Work::default())))
    }

    // Frozen allocation-per-edge implementation; only COUNT instrumentation differs.
    fn original<const COUNT: bool>(node: &WebCore) -> bool {
        fn complete<const COUNT: bool>(node: &WebCore, paragraph: Option<&WebCore>, path: &[usize]) -> bool {
            if COUNT { record_visit(node, path); }
            // Hidden descendants need no box layout and cannot contribute paint.
            // Their source/style identity remains fenced by checkpoint validation.
            if node.used_display() == Display::None {
                return [node.layout.content_rect, node.layout.padding_rect,
                    node.layout.border_rect, node.layout.margin_rect].into_iter().all(|rect|
                        rect.x.is_finite() && rect.y.is_finite() && rect.w == 0.0 && rect.h == 0.0);
            }
            // Fragment-only inline descendants are laid out by the paragraph, not
            // layout_box. Their independent box dirty flags are not a completion
            // signal; current paragraph runs and fragments prove their ownership.
            let fragment_owned = paragraph.is_some_and(|owner|
                node.used_display() == Display::Inline && node.layout.line_cache.is_empty()
                    && node.layout.inline_input_key == 0
                    && node.style.box_.position == crate::types::Position::Static
                    && node.style.box_.float == crate::types::Float::None
                    && !node.is_atomic_inline_replaced()
                    && ((!node.layout.box_fragments.is_empty()
                        && owner.layout.inline_runs.iter().any(|run| run.path.starts_with(path)))
                        || (node.is_text_node() && !node.layout.layout_dirty
                            && node.layout.content_rect.w == 0.0 && node.layout.content_rect.h == 0.0
                            && node.text.chars().all(char::is_whitespace))));
            if (!fragment_owned && (node.layout.layout_dirty || node.layout.intrinsic_dirty
                || node.has_dirty_layout_descendant))
                || ![node.layout.content_rect, node.layout.padding_rect,
                    node.layout.border_rect, node.layout.margin_rect].into_iter().all(|r|
                        [r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite) && r.w >= 0.0 && r.h >= 0.0)
            { return false; }
            let owner = if node.layout.line_cache.is_empty() { paragraph } else { Some(node) };
            node.children.iter().enumerate().all(|(index, child)| {
                let mut child_path = if node.layout.line_cache.is_empty() { path.to_vec() } else { Vec::new() };
                let capacity = if COUNT { child_path.capacity() } else { 0 };
                let copied = if COUNT { child_path.len() } else { 0 };
                child_path.push(index);
                if COUNT { record_edge(copied, usize::from(capacity != 0) + usize::from(child_path.capacity() != capacity)); }
                complete::<COUNT>(child, owner, &child_path)
            })
        }
        complete::<COUNT>(node, None, &[])
    }

    fn clean(tag: &str, id: u32) -> WebCore {
        let mut node = WebCore::new(tag);
        node.node_id = id;
        Arc::make_mut(&mut node.style).box_.display = if tag == "span" || tag == "#text" {
            Display::Inline
        } else { Display::Block };
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.has_dirty_layout_descendant = false;
        node.layout.inline_input_key = 0;
        node
    }
    fn chain(edges: usize) -> WebCore {
        let mut root = clean("div", edges as u32 + 1);
        for id in (1..=edges as u32).rev() {
            let mut parent = clean("div", id);
            parent.children.push(root);
            root = parent;
        }
        root
    }
    fn flat(children: usize) -> WebCore {
        let mut root = clean("div", 1);
        root.children = (0..children).map(|index| clean("div", index as u32 + 2)).collect();
        root
    }
    fn run(owner: &mut WebCore, path: Vec<usize>) {
        owner.layout.line_cache.push(crate::types::LayoutLine::default());
        owner.layout.inline_runs.push(crate::types::InlineRun {
            text_offset: 0, length: 1, path, style: owner.style.as_ref().clone(), metrics: None,
        });
    }
    fn fragment(id: u32) -> WebCore {
        let mut node = clean("span", id);
        node.text = "x".into();
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.box_fragments.push(crate::types::Rect::new(0.0, 0.0, 1.0, 1.0));
        node
    }
    fn paragraphs() -> WebCore {
        let mut root = clean("div", 1);
        root.children.push(clean("div", 2));
        let mut owner = clean("div", 10);
        run(&mut owner, vec![0, 0]);
        let mut wrapper = fragment(20);
        wrapper.children.push(fragment(21));
        owner.children.push(wrapper);
        let mut nested = clean("div", 30);
        run(&mut nested, vec![0]);
        nested.children.push(fragment(31));
        owner.children.push(nested);
        root.children.push(owner);
        root.children.push(clean("div", 40));
        root
    }
    fn parity(node: &WebCore) -> Work {
        let (old, old_work) = measured(|| original::<true>(node));
        let (new, new_work) = measured(|| checkpoint_complete_scratch::<true>(node));
        assert_eq!(new, old);
        assert_eq!(checkpoint_complete(node), original::<false>(node));
        assert_eq!(new_work.visits, old_work.visits, "predicate order and paragraph-relative paths");
        assert_eq!(new_work.edges, old_work.edges, "short-circuit work must be unchanged");
        assert_eq!(new_work.copied_indices, 0);
        new_work
    }

    #[test]
    fn checkpoint_path_scratch_matches_original_paragraph_resets_and_short_circuits() {
        let source = paragraphs();
        assert!(original::<false>(&source));
        let work = parity(&source);
        assert_eq!(work.visits, vec![
            (1, vec![]), (2, vec![0]), (10, vec![1]), (20, vec![0]),
            (21, vec![0, 0]), (30, vec![1]), (31, vec![0]), (40, vec![2]),
        ]);
        for mutation in 0..12 {
            let mut root = source.clone();
            match mutation {
                0 => root.children[1].children[0].layout.box_fragments.clear(),
                1 => root.children[1].layout.inline_runs[0].path = vec![9],
                2 => root.children[1].children[1].layout.inline_runs[0].path = vec![1],
                3 => root.children[2].layout.content_rect.x = f32::NAN,
                4 => Arc::make_mut(&mut root.children[1].children[0].style).box_.position = crate::types::Position::Absolute,
                5 => Arc::make_mut(&mut root.children[1].children[0].style).box_.float = crate::types::Float::Left,
                6 => root.children[1].children[0].layout.inline_input_key = 1,
                7 => root.children[1].children[0].layout.padding_rect.w = -1.0,
                8 => {
                    let wrapper = &mut root.children[1].children[0];
                    Arc::make_mut(&mut wrapper.style).box_.display = Display::None;
                    wrapper.children[0].layout.content_rect.x = f32::NAN;
                }
                9 => {
                    let wrapper = &mut root.children[1].children[0];
                    Arc::make_mut(&mut wrapper.style).box_.display = Display::None;
                    wrapper.layout.border_rect.w = 1.0;
                }
                10 => root.children[0].has_dirty_layout_descendant = true,
                _ => {
                    let leaf = &mut root.children[1].children[1].children[0];
                    leaf.tag = "#text".into();
                    leaf.text = " \t\n".into();
                    leaf.layout.layout_dirty = false;
                    leaf.layout.box_fragments.clear();
                }
            }
            parity(&root);
        }
    }

    #[test]
    fn checkpoint_path_scratch_exact_deep_and_flat_work_without_predicate_elision() {
        let root = chain(128);
        let (old, old_work) = measured(|| original::<true>(&root));
        assert!(old);
        let new_work = parity(&root);
        assert_eq!(old_work.edges, 128);
        assert_eq!(old_work.copied_indices, 128 * 127 / 2);
        assert_eq!(new_work.edges, 128);
        assert_eq!(new_work.visits.len(), 129);
        assert!(new_work.capacity_growths < old_work.capacity_growths);

        let root = flat(64);
        let (_, old_work) = measured(|| original::<true>(&root));
        let new_work = parity(&root);
        assert_eq!(old_work.capacity_growths, 64, "one initial path buffer per old edge");
        assert_eq!(new_work.capacity_growths, 1, "one reusable scratch buffer");
        assert_eq!(new_work.edges, 64);
    }

    #[test]
    fn checkpoint_path_scratch_leaf_hidden_and_rejected_root_allocate_no_path() {
        let mut roots = vec![clean("div", 1), clean("span", 2)];
        let mut hidden = clean("div", 3);
        Arc::make_mut(&mut hidden.style).box_.display = Display::None;
        hidden.children.push(chain(16));
        roots.push(hidden);
        let mut rejected = clean("div", 4);
        rejected.layout.intrinsic_dirty = true;
        rejected.children.push(chain(16));
        roots.push(rejected);
        for root in roots {
            let work = parity(&root);
            assert_eq!(work.edges, 0);
            assert_eq!(work.capacity_growths, 0);
            assert_eq!(work.visits.len(), 1);
        }
    }

    #[test]
    #[ignore = "manual paired release benchmark of complete checkpoint validation, including scratch allocation/drop"]
    fn checkpoint_path_scratch_complete_operation_release_benchmark() {
        assert!(!cfg!(debug_assertions), "run this ignored benchmark with an optimized test binary");
        fn sample(check: fn(&WebCore) -> bool, root: &WebCore, rounds: usize) -> Duration {
            let started = Instant::now();
            for _ in 0..rounds {
                std::hint::black_box(check(std::hint::black_box(root)));
            }
            started.elapsed()
        }
        let mut late_failure = flat(64);
        late_failure.children[63].layout.intrinsic_dirty = true;
        for (name, root, rounds) in [
            ("leaf", clean("div", 1), 200_000),
            ("flat1", flat(1), 100_000),
            ("flat4", flat(4), 30_000),
            ("flat64", flat(64), 3_000),
            ("deep16", chain(16), 10_000),
            ("deep128", chain(128), 1_000),
            ("paragraph-resets", paragraphs(), 20_000),
            ("flat64-late-failure", late_failure, 3_000),
        ] {
            assert_eq!(checkpoint_complete(&root), original::<false>(&root));
            let mut old_times = Vec::new();
            let mut new_times = Vec::new();
            let mut ratios = Vec::new();
            for pair in 0..15 {
                let (old, new) = if pair % 2 == 0 {
                    (sample(original::<false>, &root, rounds), sample(checkpoint_complete, &root, rounds))
                } else {
                    let new = sample(checkpoint_complete, &root, rounds);
                    (sample(original::<false>, &root, rounds), new)
                };
                old_times.push(old.as_secs_f64() * 1e9 / rounds as f64);
                new_times.push(new.as_secs_f64() * 1e9 / rounds as f64);
                ratios.push(new.as_secs_f64() / old.as_secs_f64());
            }
            old_times.sort_by(f64::total_cmp);
            new_times.sort_by(f64::total_cmp);
            ratios.sort_by(f64::total_cmp);
            eprintln!("checkpoint_path_scratch case={name} rounds={rounds} pairs=15 original_ns={:.1} scratch_ns={:.1} paired_ratio={:.3}",
                old_times[7], new_times[7], ratios[7]);
        }
    }
}

pub(crate) fn checkpoint_subtree_ids(node: &WebCore, ids: &mut std::collections::HashSet<u32>) -> bool {
    let identity = if node.node_id == 0 {
        matches!((node.tag.as_str(), node.used_display()),
            ("anonymous-block", Display::Block) | ("anonymous-table", Display::Table)
                | ("anonymous-table-row", Display::TableRow) | ("anonymous-table-cell", Display::TableCell))
    } else { ids.insert(node.node_id) };
    identity && node.shadow_root.is_none()
        && node.children.iter().all(|child| checkpoint_subtree_ids(child, ids))
}

fn node_at<'a>(mut node: &'a WebCore, path: &[usize]) -> Option<&'a WebCore> {
    for &index in path { node = node.children.get(index)?; }
    Some(node)
}

fn content_image_input(node: &WebCore) -> Option<crate::types::ContentImageInput> {
    node.content_image.as_ref().map(|image| image.input_key())
}

fn checkpoint_node_pixels_match(live: &WebCore, prepared: &WebCore) -> bool {
    fn same(a: &Option<Arc<Vec<u8>>>, b: &Option<Arc<Vec<u8>>>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
    content_image_input(live) == content_image_input(prepared)
        && live.svg_background_sources.len() == prepared.svg_background_sources.len()
        && live.svg_background_sources.iter().zip(&prepared.svg_background_sources).all(|(a, b)|
            a.layer_index == b.layer_index && a.source_key == b.source_key
                && Arc::ptr_eq(&a.document, &b.document) && a.resolution == b.resolution
                && a.animation_eligible == b.animation_eligible
                && a.start_time == b.start_time && a.overrides == b.overrides)
        && same(&live.image_data, &prepared.image_data) && same(&live.bg_image_data, &prepared.bg_image_data)
        && live.additional_bg_images.len() == prepared.additional_bg_images.len()
        && live.additional_bg_images.iter().zip(&prepared.additional_bg_images).all(|(a, b)| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(&a.data, &b.data)
                && [a.width, a.height, u32::from(a.ratio_only), a.resolution.to_bits()]
                    == [b.width, b.height, u32::from(b.ratio_only), b.resolution.to_bits()],
            _ => false,
        })
}

fn checkpoint_pixels_match(live: &WebCore, prepared: &WebCore) -> bool {
    if !checkpoint_node_pixels_match(live, prepared) { return false; }
    if !live.children.iter().any(anonymous) && !prepared.children.iter().any(anonymous) {
        return live.children.len() == prepared.children.len()
            && live.children.iter().zip(&prepared.children).all(|(a, b)| checkpoint_pixels_match(a, b));
    }
    let source = authored_children(live);
    let candidate = authored_children(prepared);
    source.len() == candidate.len() && source.into_iter().zip(candidate)
        .all(|(a, b)| checkpoint_pixels_match(a, b))
}

#[cfg(test)]
#[path = "checkpoint_source_fusion_tests.rs"]
mod checkpoint_source_fusion_tests;

fn checkpoint_source_and_pixels(
    live: &WebCore, prepared: &WebCore, seen: &mut std::collections::HashSet<u32>,
) -> Result<(), VisiblePrefixRejection> {
    #[cfg(test)]
    if checkpoint_source_fusion_tests::original_enabled() {
        return checkpoint_source_fusion_tests::original_validation(live, prepared, seen);
    }
    let mut pixels_match = true;
    if !checkpoint_source_mapping(live, prepared, seen, &mut pixels_match) {
        return Err(VisiblePrefixRejection::Mapping);
    }
    if !pixels_match { return Err(VisiblePrefixRejection::Stale); }
    Ok(())
}

fn checkpoint_source_mapping(
    live: &WebCore, prepared: &WebCore, seen: &mut std::collections::HashSet<u32>,
    pixels_match: &mut bool,
) -> bool {
    if !mappable_node(live, prepared) || !seen.insert(prepared.node_id)
        || live.resolved_src != prepared.resolved_src
        || content_image_input(live) != content_image_input(prepared)
        || [live.image_width, live.image_height, live.image_data_width, live.image_data_height]
            != [prepared.image_width, prepared.image_height, prepared.image_data_width, prepared.image_data_height]
    { return false; }
    // Pixel checks are read-only. Retain their first failure, but finish the
    // canonical mapping walk so Mapping still takes precedence over Stale.
    if *pixels_match { *pixels_match = checkpoint_node_pixels_match(live, prepared); }
    if !live.children.iter().any(anonymous) && !prepared.children.iter().any(anonymous) {
        return live.children.len() == prepared.children.len()
            && live.children.iter().zip(&prepared.children)
                .all(|(a, b)| checkpoint_source_mapping(a, b, seen, pixels_match));
    }
    let source = authored_children(live);
    let candidate = authored_children(prepared);
    source.len() == candidate.len() && source.into_iter().zip(candidate)
        .all(|(a, b)| checkpoint_source_mapping(a, b, seen, pixels_match))
}

struct ObservedBlock {
    scaffold: VisibleAncestorScaffold,
    completed: Vec<VisibleCompletedSubtree>,
    bottom: f32,
    valid: bool,
    tail_closed: Vec<Option<TailPaintCertificate>>,
}

pub(super) struct VisibleGeometryObserver {
    cancellation: Option<Arc<GeometryCancellation>>,
    paths: std::collections::HashMap<u32, Vec<usize>>,
    addresses: std::collections::HashMap<u32, usize>,
    stack: Vec<ObservedBlock>,
    band: crate::types::Rect,
    generation: u64,
    emitted: bool,
    sender: mpsc::SyncSender<VisibleGeometrySnapshot>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    root_font_px: f32,
}

impl VisibleGeometryObserver {
    fn new(root: &WebCore, band: crate::types::Rect, generation: u64,
        sender: mpsc::SyncSender<VisibleGeometrySnapshot>,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        if !checkpoint_structure(root, 0, &mut std::collections::HashSet::new()) || ![band.x, band.y, band.w, band.h].into_iter().all(f32::is_finite)
            || band.x < 0.0 || band.y < 0.0 || band.w <= 0.0 || band.h <= 0.0
        { return None; }
        fn paths(node: &WebCore, path: &mut Vec<usize>, out: &mut std::collections::HashMap<u32, Vec<usize>>,
            addresses: &mut std::collections::HashMap<u32, usize>) -> bool {
            #[cfg(test)]
            VISIBLE_OBSERVER_MAP_VISITS.with(|count| count.set(count.get() + 1));
            if out.insert(node.node_id, path.clone()).is_some() { return false; }
            addresses.insert(node.node_id, node as *const WebCore as usize);
            for (index, child) in node.children.iter().enumerate() {
                path.push(index);
                if !paths(child, path, out, addresses) { return false; }
                path.pop();
            }
            true
        }
        let mut mapping = std::collections::HashMap::new();
        let mut addresses = std::collections::HashMap::new();
        if !paths(root, &mut Vec::new(), &mut mapping, &mut addresses) { return None; }
        let root_font_px = match root.style.font.font_size {
            crate::types::CssLength::Px(px) if px.is_finite() && px > 0.0 => px,
            _ => return None,
        };
        let wake = crate::profile::source_wake(wake, crate::profile::Phase::WakeGeometryVisible);
        Some(Self { cancellation: None, paths: mapping, addresses, stack: Vec::new(), band, generation, emitted: false, sender, wake, root_font_px })
    }

    pub(super) fn enter(&mut self, node: &WebCore, x: f32, y: f32, width: f32) {
        if self.emitted { return; }
        let path = self.paths.get(&node.node_id).cloned().unwrap_or_default();
        let placed = match self.stack.last() {
            None => path.is_empty() && x == 0.0 && y == 0.0,
            Some(parent) => {
                let mut expected = parent.scaffold.path.clone();
                expected.push(parent.scaffold.completed_children);
                parent.valid && path == expected && x == parent.scaffold.content_x
                    && y == parent.bottom && width <= parent.scaffold.content_width
            }
        };
        let extent_closed = path.is_empty() || node.style.box_.height.is_auto()
            || fixed_extent(&node.style.box_.height).is_some_and(|height| y + height >= self.band.bottom());
        self.stack.push(ObservedBlock {
            scaffold: VisibleAncestorScaffold { path, node_id: node.node_id, style: node.style.clone(),
                content_x: x, content_y: y, content_width: width, completed_children: 0 },
            completed: Vec::new(), bottom: y,
            tail_closed: node.children.iter().map(|child|
                tail_paint_certificate(child, width, self.root_font_px)).collect(),
            // Intrinsic/flex measurement may lay out clones bearing the same
            // IDs. Only this worker's original render-tree nodes qualify.
            valid: placed && self.addresses.get(&node.node_id) == Some(&(node as *const WebCore as usize))
                && scaffold_style(node) && width.is_finite() && width > 0.0
                // A short fixed-height ancestor can overflow the prefix while
                // its following sibling still starts inside the visible band.
                && extent_closed,
        });
    }

    pub(super) fn exit(&mut self) {
        if !self.emitted { self.stack.pop(); }
    }

    pub(super) fn completed_child(&mut self, parent: &WebCore, path: &[usize]) {
        if self.emitted { return; }
        let Some(frame) = self.stack.last_mut() else { return; };
        if !frame.valid || parent.node_id != frame.scaffold.node_id
            || path != [frame.scaffold.completed_children]
        { frame.valid = false; return; }
        let child = &parent.children[path[0]];
        let r = child.layout.margin_rect;
        if !checkpoint_complete(child) || !completed_placement_closed(child)
            || !checkpoint_subtree_ids(child, &mut std::collections::HashSet::new())
            || r.x != frame.scaffold.content_x || r.y != frame.bottom
            || r.right() > frame.scaffold.content_x + frame.scaffold.content_width
        { frame.valid = false; return; }
        let mut child_path = frame.scaffold.path.clone();
        child_path.push(path[0]);
        frame.completed.push(VisibleCompletedSubtree { path: child_path, node: child.clone() });
        frame.scaffold.completed_children += 1;
        frame.bottom = r.bottom();
        let prefix_bottom = frame.bottom;
        let has_pending_tail = self.stack.iter().enumerate().any(|(index, f)|
            f.scaffold.completed_children + usize::from(index + 1 < self.stack.len()) < f.tail_closed.len());
        if !has_pending_tail || self.band.bottom() > prefix_bottom || !self.stack.iter().enumerate().all(|(index, f)| f.valid
            && self.band.x >= f.scaffold.content_x
            && self.band.right() <= f.scaffold.content_x + f.scaffold.content_width
            && tail_certificates_closed(&f.tail_closed[f.scaffold.completed_children
                + usize::from(index + 1 < self.stack.len())..],
                if index + 1 < self.stack.len() { self.band.bottom() } else { f.bottom }, self.band.bottom()))
        { return; }
        let snapshot = VisibleGeometrySnapshot {
            scaffolds: self.stack.iter().map(|f| f.scaffold.clone()).collect(),
            completed: self.stack.iter_mut().flat_map(|f| std::mem::take(&mut f.completed)).collect(),
            visible_band: self.band, input_generation: self.generation,
            scroll_height: self.stack.iter().map(|f| f.bottom).fold(0.0, f32::max),
            scroll_width: self.stack.iter().map(|f| f.scaffold.content_x + f.scaffold.content_width)
                .fold(self.band.right(), f32::max),
        };
        // A bounded, one-shot side channel never suspends the layout callstack.
        self.emitted = true;
        let sent = if let Some(cancellation) = &self.cancellation {
            cancellation.publish(|| self.sender.try_send(snapshot).is_ok())
        } else { self.sender.try_send(snapshot).is_ok() };
        if sent {
            if let Some(wake) = &self.wake { wake(); }
        }
    }
}

pub(super) struct VisibleBlockScope<'a>(Option<&'a LayoutEngine>);

impl VisibleBlockScope<'_> {
    pub(super) fn completed_child(&self, node: &WebCore, path: &[usize]) {
        if let Some(engine) = self.0 {
            observe_visible_child(engine, node, path);
        }
    }
}

impl Drop for VisibleBlockScope<'_> {
    fn drop(&mut self) {
        if let Some(engine) = self.0 {
            if let Some(observer) = engine.visible_geometry_observer.borrow_mut().as_mut() { observer.exit(); }
        }
    }
}

pub(super) fn enter_visible_block<'a>(engine: &'a LayoutEngine, node: &WebCore, x: f32, y: f32, width: f32) -> VisibleBlockScope<'a> {
    engine.check_geometry_cancellation();
    let mut slot = engine.visible_geometry_observer.borrow_mut();
    let active = if let Some(observer) = slot.as_mut() {
        observer.enter(node, x, y, width);
        true
    } else { false };
    VisibleBlockScope((active || engine.geometry_cancellation.is_some()).then_some(engine))
}

pub(super) fn observe_visible_child(engine: &LayoutEngine, node: &WebCore, path: &[usize]) {
    engine.check_geometry_cancellation();
    if let Some(observer) = engine.visible_geometry_observer.borrow_mut().as_mut() { observer.completed_child(node, path); }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisiblePrefixRejection {
    Finished,
    NotAdmitted,
    AlreadyAdmitted,
    Stale,
    Dependencies,
    Mapping,
    Incomplete,
    TailChanged,
    Coverage,
}

fn fixed_extent(length: &crate::types::CssLength) -> Option<f32> {
    match length {
        crate::types::CssLength::Px(value) if value.is_finite() && *value > 0.0 => Some(*value),
        _ => None,
    }
}

// Start with a closed subset whose suffix cannot influence earlier siblings or
// parent dimensions. Expanding this whitelist requires a dependency proof.
fn prefix_dependencies_admitted(node: &WebCore, depth: usize) -> bool {
    let style = node.style.as_ref();
    if depth >= 256 || node.shadow_root.is_some() || node.node_id == 0
        || !matches!(node.tag.as_str(), "html" | "body" | "main" | "section" | "div" | "img")
        || !node.text.is_empty() || node.cascade_dirty
        || style.box_.display != Display::Block
        || fixed_extent(&style.box_.width).is_none() || fixed_extent(&style.box_.height).is_none()
    { return false; }
    let mut plain = ComputedStyle::default();
    plain.box_.display = Display::Block;
    plain.box_.width = style.box_.width.clone();
    plain.box_.height = style.box_.height.clone();
    plain.text.color = style.text.color;
    plain.background.background_color = style.background.background_color;
    style == &plain && node.children.iter().all(|child| prefix_dependencies_admitted(child, depth + 1))
}

fn finite_geometry(node: &WebCore) -> bool {
    [node.layout.content_rect, node.layout.padding_rect,
        node.layout.border_rect, node.layout.margin_rect].into_iter().all(|rect|
            [rect.x, rect.y, rect.w, rect.h].into_iter().all(f32::is_finite)
                && rect.w > 0.0 && rect.h > 0.0)
}

fn completed_prefix_subtree(node: &WebCore) -> bool {
    finite_geometry(node) && !node.layout.layout_dirty && !node.layout.intrinsic_dirty
        && !node.has_dirty_descendant && !node.has_dirty_layout_descendant
        && node.layout.content_rect.w == fixed_extent(&node.style.box_.width).unwrap_or(f32::NAN)
        && node.layout.content_rect.h == fixed_extent(&node.style.box_.height).unwrap_or(f32::NAN)
        && node.children.iter().all(completed_prefix_subtree)
}

fn prefix_source_mapping(live: &WebCore, candidate: &WebCore, seen: &mut std::collections::HashSet<u32>) -> bool {
    seen.insert(candidate.node_id) && live.node_id == candidate.node_id && live.tag == candidate.tag
        && live.text == candidate.text && live.attributes == candidate.attributes
        && live.namespaces == candidate.namespaces
        && live.style == candidate.style && live.children.len() == candidate.children.len()
        && live.resolved_src == candidate.resolved_src
        && content_image_input(live) == content_image_input(candidate)
        && [live.image_width, live.image_height, live.image_data_width, live.image_data_height]
            == [candidate.image_width, candidate.image_height, candidate.image_data_width, candidate.image_data_height]
        && live.children.iter().zip(&candidate.children).all(|(live, candidate)|
            prefix_source_mapping(live, candidate, seen))
}

fn untouched_suffix(live: &WebCore, candidate: &WebCore) -> bool {
    NodeInput::new(live).matches(candidate)
        && live.children.iter().zip(&candidate.children).all(|(live, candidate)| untouched_suffix(live, candidate))
}

struct Completion {
    running: Arc<AtomicBool>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(wake) = &self.wake { wake(); }
    }
}

struct Inputs {
    initial: bool,
    // A joint publication starts paint-only transitions after its geometry.
    joint_transition_starts: bool,
    settlement: Option<SettlementSource>,
    resize_source: Option<SettlementSource>,
    nodes: Vec<NodeInput>,
    width: f32,
    height: f32,
    viewport: [u32; 3],
    engine: [u32; 5],
    generation: u64,
    font_signature: Option<u64>,
    css_faces: Option<Arc<crate::fonts::CssFaceEnvironment>>,
    font_metrics: Arc<super::inline_layout::FontMetricEnvironment>,
}

struct SettlementSource {
    sheet: Arc<crate::css::Stylesheet>,
    environment: crate::css::cascade_preparation::CascadeDocumentEnvironment,
}

impl SettlementSource {
    fn capture(doc: &Document) -> Self {
        Self {
            sheet: Arc::new(doc.stylesheet.clone()),
            environment: crate::css::cascade_preparation::CascadeDocumentEnvironment::capture(doc),
        }
    }

    fn capture_resize(doc: &Document) -> Self {
        // Validation compares source; no worker will compile or query this copy.
        Self {
            sheet: Arc::new(doc.stylesheet.clone_for_cascade_source()),
            environment: crate::css::cascade_preparation::CascadeDocumentEnvironment::capture(doc),
        }
    }

    fn matches(&self, doc: &Document) -> bool {
        self.environment.matches(doc)
            && crate::css::cascade_preparation::same_sheet_source(&self.sheet, &doc.stylesheet)
    }
}

fn has_container_rules(doc: &Document) -> bool {
    crate::css::container_rules_can_match(doc)
}

#[derive(PartialEq)]
struct NodeInput {
    id: u32,
    tag: String,
    text: String,
    attrs: crate::dom::attrs::AttrMap,
    namespaces: Arc<crate::types::NamespaceMetadata>,
    style: Arc<ComputedStyle>,
    children: usize,
    source: String,
    content_image: Option<crate::types::ContentImageInput>,
    image: [u32; 2],
    source_size: Option<Arc<crate::types::ImageDimensionHints>>,
    background: [u32; 4],
    additional_backgrounds: Vec<Option<[u32; 4]>>,
    sizes: [u32; 4],
    flags: [bool; 11],
    value: Option<String>,
    data: std::collections::HashMap<String, String>,
    runs: Vec<RunInput>,
    reuse: [u32; 24],
    settlement_state: Option<SettlementNodeState>,
}

#[derive(PartialEq)]
struct SettlementNodeState {
    top_layer: Option<crate::types::TopLayerKind>,
    counter_symbol_image: bool,
    generated_content_image: bool,
    flags: [bool; 9],
}

impl SettlementNodeState {
    fn capture(node: &WebCore) -> Self {
        Self {
            top_layer: node.top_layer_kind,
            counter_symbol_image: node.counter_symbol_image,
            generated_content_image: node.generated_content_image,
            flags: [node.dirty_checked, node.dirty_selectedness, node.dirty_value,
                node.autofilled, node.media_paused, node.media_ended,
                node.media_seeking, node.media_muted, node.custom_element_upgraded],
        }
    }
}

#[derive(PartialEq)]
struct RunInput {
    offset: usize,
    length: usize,
    path: Vec<usize>,
    style: RunStyleInput,
    metrics: Option<[u32; 5]>,
}

enum RunStyleInput {
    Shared(Arc<ComputedStyle>),
    Owned(ComputedStyle),
}

impl PartialEq for RunStyleInput {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl AsRef<ComputedStyle> for RunStyleInput {
    fn as_ref(&self) -> &ComputedStyle {
        match self {
            Self::Shared(style) => style.as_ref(),
            Self::Owned(style) => style,
        }
    }
}

fn capture_run_style(style: &ComputedStyle, node_style: &Arc<ComputedStyle>) -> RunStyleInput {
    // Inline runs own mutable style values; sharing is safe only after exact
    // equality, and validation must still compare the live run's full value.
    if style.box_.display == node_style.box_.display
        && style.text.color == node_style.text.color
        && style.font.font_weight == node_style.font.font_weight
        && style.font.font_style == node_style.font.font_style
        && style.font.font_size == node_style.font.font_size
        && style.font.font_family == node_style.font.font_family
        && style == node_style.as_ref()
    {
        RunStyleInput::Shared(node_style.clone())
    } else {
        #[cfg(test)]
        RUN_STYLE_DEEP_CLONES.with(|count| count.set(count.get() + 1));
        RunStyleInput::Owned(style.clone())
    }
}

fn geometry_reuse_bits(node: &WebCore) -> [u32; 24] {
    let l = &node.layout;
    [
        l.content_rect.x.to_bits(), l.content_rect.y.to_bits(), l.content_rect.w.to_bits(), l.content_rect.h.to_bits(),
        l.padding_rect.x.to_bits(), l.padding_rect.y.to_bits(), l.padding_rect.w.to_bits(), l.padding_rect.h.to_bits(),
        l.border_rect.x.to_bits(), l.border_rect.y.to_bits(), l.border_rect.w.to_bits(), l.border_rect.h.to_bits(),
        l.margin_rect.x.to_bits(), l.margin_rect.y.to_bits(), l.margin_rect.w.to_bits(), l.margin_rect.h.to_bits(),
        l.baseline.to_bits(), l.last_containing_width.to_bits(), l.cached_intrinsic_w.get().to_bits(),
        l.inline_input_key as u32, (l.inline_input_key >> 32) as u32,
        l.last_containing_height.map(f32::to_bits).unwrap_or(u32::MAX),
        l.last_forced_width.map(f32::to_bits).unwrap_or(u32::MAX),
        l.last_forced_height.map(f32::to_bits).unwrap_or(u32::MAX),
    ]
}

impl NodeInput {
    fn new(node: &WebCore) -> Self {
        let l = &node.layout;
        Self {
            id: node.node_id,
            tag: node.tag.clone(),
            text: node.text.clone(),
            attrs: node.attributes.clone(),
            namespaces: node.namespaces.clone(),
            style: node.style.clone(),
            children: node.children.len(),
            source: node.resolved_src.clone(),
            content_image: content_image_input(node),
            image: [node.image_width, node.image_height],
            source_size: node.selected_source_dimensions.clone(),
            background: [node.bg_image_width, node.bg_image_height,
                u32::from(node.bg_image_ratio_only), node.bg_image_resolution.to_bits()],
            additional_backgrounds: node.additional_bg_images.iter().map(|image|
                image.as_ref().map(|image| [image.width, image.height,
                    u32::from(image.ratio_only), image.resolution.to_bits()])).collect(),
            sizes: [node.component_width, node.component_height,
                node.svg_viewbox_w, node.svg_viewbox_h].map(f32::to_bits),
            flags: [node.image_load_failed, node.generated_content_image,
                node.has_background_image(None), node.parser_suppressed,
                node.checkedness, node.selectedness, l.layout_dirty,
                l.intrinsic_dirty, node.has_dirty_descendant,
                node.has_dirty_layout_descendant, node.custom_element_upgraded],
            value: node.value_state.clone(),
            data: node.data.clone(),
            runs: l.inline_runs.iter().map(|run| RunInput {
                offset: run.text_offset, length: run.length, path: run.path.clone(),
                style: capture_run_style(&run.style, &node.style),
                metrics: run.metrics.map(|metrics|
                    [metrics.font_size, metrics.ascent, metrics.line_height,
                        metrics.letter_spacing, metrics.word_spacing].map(f32::to_bits)),
            }).collect(),
            reuse: geometry_reuse_bits(node),
            settlement_state: None,
        }
    }

    fn matches(&self, node: &WebCore) -> bool {
        let l = &node.layout;
        Arc::ptr_eq(&self.style, &node.style)
            && !crate::svg::animation::has_svg_class_timeline(node)
            && self.id == node.node_id && self.tag == node.tag && self.text == node.text
            && self.attrs == node.attributes && self.children == node.children.len()
            && self.namespaces == node.namespaces
            && self.source == node.resolved_src
            && self.content_image == content_image_input(node)
            && self.image == [node.image_width, node.image_height]
            && self.source_size == node.selected_source_dimensions
            && self.background == [node.bg_image_width, node.bg_image_height,
                u32::from(node.bg_image_ratio_only), node.bg_image_resolution.to_bits()]
            && self.additional_backgrounds.iter().copied().eq(
                node.additional_bg_images.iter().map(|image| image.as_ref().map(|image|
                    [image.width, image.height, u32::from(image.ratio_only), image.resolution.to_bits()])))
            && self.sizes == [node.component_width, node.component_height,
                node.svg_viewbox_w, node.svg_viewbox_h].map(f32::to_bits)
            && self.flags == [node.image_load_failed, node.generated_content_image,
                node.has_background_image(None), node.parser_suppressed,
                node.checkedness, node.selectedness, l.layout_dirty,
                l.intrinsic_dirty, node.has_dirty_descendant, node.has_dirty_layout_descendant,
                node.custom_element_upgraded]
            && self.value.as_deref() == node.value_state.as_deref()
            && self.data == node.data
            && self.runs.len() == l.inline_runs.len()
            && self.runs.iter().zip(&l.inline_runs).all(|(saved, run)|
                saved.offset == run.text_offset && saved.length == run.length
                    && saved.path == run.path && saved.style.as_ref() == &run.style
                    && saved.metrics == run.metrics.map(|metrics|
                        [metrics.font_size, metrics.ascent, metrics.line_height,
                            metrics.letter_spacing, metrics.word_spacing].map(f32::to_bits)))
            && self.reuse == geometry_reuse_bits(node)
            && self.settlement_state.as_ref().is_none_or(|state|
                state == &SettlementNodeState::capture(node))
    }
}

fn visit(node: &WebCore, f: &mut impl FnMut(&WebCore)) {
    #[cfg(test)]
    PREPARATION_TREE_VISITS.with(|count| count.set(count.get() + 1));
    f(node);
    for child in &node.children { visit(child, f); }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineVariantRejection {
    UnsupportedTree,
    InvalidConstraints,
    ContextChanged,
    ResourcesChanged,
    SourceChanged,
    MappingChanged,
    WrongSource,
    AlreadyCommitted,
    InvalidGeometry,
}

#[derive(PartialEq)]
struct InlineVariantContext {
    stage: JointStage,
    font_system: Option<usize>,
    query: [Option<u32>; 4],
    query_vertical: bool,
    containing: [[u32; 4]; 2],
    fixed_owner: Option<u32>,
    length_style: Option<Arc<ComputedStyle>>,
    root_length: Option<(Arc<ComputedStyle>, u32, Option<super::inline_layout::FontCacheScope>)>,
    borders: Option<(usize, [u32; 4])>,
    viewport_scroll_nodes: (Option<u32>, Option<u32>),
    quirks_fill_nodes: (Option<u32>, Option<u32>),
    line_height_quirks: bool,
    svg_quirks: bool,
    quirks_body_height: Option<u32>,
    quirks_body_spanner: bool,
    clip_margin_viewport: [u32; 2],
}

impl InlineVariantContext {
    fn capture(engine: &LayoutEngine) -> Self {
        let query = engine.query_container_sizes.get();
        let rect_bits = |r: crate::types::Rect| [r.x, r.y, r.w, r.h].map(f32::to_bits);
        Self {
            stage: JointStage::capture(engine),
            font_system: engine.font_system.map(|pointer| pointer as usize),
            query: [query.width, query.height, query.inline, query.block].map(|v| v.map(f32::to_bits)),
            query_vertical: query.fallback_vertical,
            containing: [rect_bits(engine.pos_cb.get()), rect_bits(engine.fixed_cb.get())],
            fixed_owner: engine.fixed_cb_owner.get(),
            length_style: engine.length_style.borrow().clone(),
            root_length: engine.root_length_basis.borrow().as_ref()
                .map(|root| (root.style.clone(), root.size.to_bits(), root.fonts)),
            borders: engine.used_border_widths.get().map(|(owner, widths)| (owner, widths.map(f32::to_bits))),
            viewport_scroll_nodes: engine.viewport_scroll_nodes.get(),
            quirks_fill_nodes: engine.quirks_fill_nodes.get(),
            line_height_quirks: engine.line_height_quirks.get(),
            svg_quirks: engine.svg_quirks.get(),
            quirks_body_height: engine.quirks_body_height_basis.get().map(f32::to_bits),
            quirks_body_spanner: engine.quirks_body_is_spanner.get(),
            clip_margin_viewport: {
                let (width, height) = engine.clip_margin_viewport.get();
                [width.to_bits(), height.to_bits()]
            },
        }
    }
}

#[derive(PartialEq)]
struct InlineVariantResources {
    signature: Option<u64>,
    fonts: Option<super::inline_layout::FontCacheScope>,
    css_revision: u64,
    metrics: super::inline_layout::FontMetricEnvironment,
}

impl InlineVariantResources {
    fn capture(engine: &LayoutEngine) -> Self {
        Self {
            signature: font_signature(engine),
            fonts: engine.font_system.map(|pointer| unsafe {
                super::inline_layout::font_cache_scope(&*pointer)
            }),
            css_revision: crate::fonts::css_face_revision(),
            metrics: super::inline_layout::capture_font_metric_environment(),
        }
    }
}

struct InlineVariantEntry {
    width: u32,
    geometry: Option<WebCore>,
    components: Vec<(usize, [f32; 2])>,
    metrics: [f32; 4],
}

/// Pass-local immutable source; every width starts from this same subtree.
pub(super) struct InlineVariantSource<'engine> {
    engine: &'engine LayoutEngine,
    source: WebCore,
    inputs: Vec<NodeInput>,
    context: InlineVariantContext,
    resources: InlineVariantResources,
    fonts: Option<[u32; 2]>,
    identity: Arc<()>,
    variants: std::cell::RefCell<Vec<InlineVariantEntry>>,
    failures: Vec<(u32, InlineVariantRejection)>,
}

/// A numeric handle, not another copy of the measured subtree.
#[derive(Clone, Debug)]
pub(super) struct MeasuredInlineVariant {
    source: Arc<()>,
    index: usize,
    metrics: [f32; 4],
}

impl MeasuredInlineVariant {
    pub(super) fn advance(&self) -> f32 { self.metrics[0] }
    pub(super) fn height(&self) -> f32 { self.metrics[1] }
    pub(super) fn ascent(&self) -> f32 { self.metrics[2] }
    pub(super) fn descent(&self) -> f32 { self.metrics[3] }
}

// Fresh memos cannot admit live node IDs/addresses. Pin the immutable source
// in an outer intrinsic scope so nested queries cannot admit mutable variants.
struct InlineVariantLayoutGuard<'a> {
    engine: &'a LayoutEngine,
    observer: Option<VisibleGeometryObserver>,
    pos: crate::types::Rect,
    fixed: crate::types::Rect,
    fixed_owner: Option<u32>,
    depth: usize,
    _intrinsic: super::intrinsic_measurement::IntrinsicMeasurementScope<'a>,
}

impl<'a> InlineVariantLayoutGuard<'a> {
    fn new(engine: &'a LayoutEngine, source: &'a WebCore) -> Self {
        Self {
            engine,
            observer: engine.visible_geometry_observer.borrow_mut().take(),
            pos: engine.pos_cb.get(), fixed: engine.fixed_cb.get(),
            fixed_owner: engine.fixed_cb_owner.get(), depth: engine.layout_depth.get(),
            _intrinsic: engine.intrinsic_measurement_memo.begin(engine, source),
        }
    }
}

impl Drop for InlineVariantLayoutGuard<'_> {
    fn drop(&mut self) {
        self.engine.pos_cb.set(self.pos);
        self.engine.fixed_cb.set(self.fixed);
        self.engine.fixed_cb_owner.set(self.fixed_owner);
        self.engine.layout_depth.set(self.depth);
        *self.engine.visible_geometry_observer.borrow_mut() = self.observer.take();
    }
}

impl<'engine> InlineVariantSource<'engine> {
    pub(super) fn capture(engine: &'engine LayoutEngine, live: &WebCore)
        -> Result<Self, InlineVariantRejection> {
        fn supported(node: &WebCore, depth: usize) -> bool {
            depth < 256 && node.shadow_root.is_none()
                && !crate::types::is_projected_slot_subtree(node)
                && node.children.iter().all(|child| supported(child, depth + 1))
        }
        engine.check_geometry_cancellation();
        if !supported(live, 0) { return Err(InlineVariantRejection::UnsupportedTree); }
        let mut inputs = Vec::new();
        visit(live, &mut |node| inputs.push(NodeInput::new(node)));
        Ok(Self {
            engine, source: live.clone(), inputs,
            context: InlineVariantContext::capture(engine),
            resources: InlineVariantResources::capture(engine), fonts: None,
            identity: Arc::new(()), variants: std::cell::RefCell::new(Vec::new()), failures: Vec::new(),
        })
    }

    fn validate_environment(&self, engine: &LayoutEngine) -> Result<(), InlineVariantRejection> {
        engine.check_geometry_cancellation();
        if !std::ptr::eq(engine, self.engine)
            || InlineVariantContext::capture(engine) != self.context {
            return Err(InlineVariantRejection::ContextChanged);
        }
        if InlineVariantResources::capture(engine) != self.resources {
            return Err(InlineVariantRejection::ResourcesChanged);
        }
        Ok(())
    }

    fn private_engine(&self) -> LayoutEngine {
        let owner = self.engine;
        let mut private = LayoutEngine::new();
        self.context.stage.install(&mut private);
        private.font_system = owner.font_system;
        private.component_registry = owner.component_registry.clone();
        private.geometry_cancellation = owner.geometry_cancellation.clone();
        private.query_container_sizes.set(owner.query_container_sizes.get());
        private.pos_cb.set(owner.pos_cb.get());
        private.fixed_cb.set(owner.fixed_cb.get());
        private.fixed_cb_owner.set(owner.fixed_cb_owner.get());
        private.length_style.replace(self.context.length_style.clone());
        private.root_length_basis.replace(self.context.root_length.as_ref().map(|(style, size, fonts)|
            super::RootFontLengthBasis { style: style.clone(), size: f32::from_bits(*size), fonts: *fonts }));
        private.document_base.replace(owner.document_base.borrow().clone());
        private.viewport_scroll_nodes.set(owner.viewport_scroll_nodes.get());
        private.quirks_fill_nodes.set(owner.quirks_fill_nodes.get());
        private.line_height_quirks.set(owner.line_height_quirks.get());
        private.svg_quirks.set(owner.svg_quirks.get());
        private.quirks_body_height_basis.set(owner.quirks_body_height_basis.get());
        private.quirks_body_is_spanner.set(owner.quirks_body_is_spanner.get());
        private.clip_margin_viewport.set(owner.clip_margin_viewport.get());
        // The containing owner's pointer-keyed border override is not a private
        // node override. Private descendants resolve their own widths normally.
        private.used_border_widths.set(None);
        private.progressive_cutoff.set(0.0);
        private.defer_geometry_node_index = true;
        private
    }

    pub(super) fn measure(&mut self, engine: &LayoutEngine, available: f32, font: f32, root: f32)
        -> Result<MeasuredInlineVariant, InlineVariantRejection> {
        use InlineVariantRejection as Reject;
        self.validate_environment(engine)?;
        if !available.is_finite() || available < 0.0
            || !font.is_finite() || font < 0.0 || !root.is_finite() || root < 0.0 {
            return Err(Reject::InvalidConstraints);
        }
        let fonts = [font.to_bits(), root.to_bits()];
        if self.fonts.is_some_and(|fixed| fixed != fonts) { return Err(Reject::ContextChanged); }
        self.fonts = Some(fonts);
        let width = if available == 0.0 { 0.0f32 } else { available }.to_bits();
        if let Some((_, error)) = self.failures.iter().find(|(failed, _)| *failed == width) {
            return Err(*error);
        }
        {
            let variants = self.variants.borrow();
            if let Some(index) = variants.iter().position(|entry| entry.width == width) {
                let entry = &variants[index];
                if entry.geometry.is_none() { return Err(Reject::AlreadyCommitted); }
                return Ok(MeasuredInlineVariant { source: self.identity.clone(), index, metrics: entry.metrics });
            }
        }
        let measured = self.measure_uncached(engine, available, font, root, width);
        let entry = match measured {
            Ok(entry) => entry,
            Err(error) => {
                self.failures.push((width, error));
                return Err(error);
            }
        };
        let mut variants = self.variants.borrow_mut();
        let index = variants.len();
        let metrics = entry.metrics;
        variants.push(entry);
        Ok(MeasuredInlineVariant { source: self.identity.clone(), index, metrics })
    }

    fn measure_uncached(&self, engine: &LayoutEngine, available: f32, font: f32, root: f32, width: u32)
        -> Result<InlineVariantEntry, InlineVariantRejection> {
        use InlineVariantRejection as Reject;
        let mut geometry = self.source.clone();
        let private = self.private_engine();
        {
            let _guard = InlineVariantLayoutGuard::new(&private, &self.source);
            private.layout_box(&mut geometry, &super::Constraints::new(available, 0.0, 0.0, font, root));
        }
        self.validate_environment(engine)?;
        if !authored_mappable(&self.source, &geometry) { return Err(Reject::MappingChanged); }
        let height = geometry.layout.margin_rect.h;
        let metrics = [geometry.layout.border_rect.w + geometry.layout.resolved_margin_left
            + geometry.layout.resolved_margin_right, height, height, 0.0];
        let mut components = Vec::new();
        let mut ordinal = 0;
        let mut valid = metrics.iter().all(|v| v.is_finite()) && height >= 0.0;
        visit(&geometry, &mut |node| {
            valid &= [node.layout.content_rect, node.layout.padding_rect,
                node.layout.border_rect, node.layout.margin_rect].iter().all(|rect|
                [rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.is_finite()));
            if !anonymous(node) {
                if engine.component_registry.map.contains_key(&node.tag)
                    || engine.component_registry.get_component(&node.tag).is_some() {
                    let sizes = [node.component_width, node.component_height];
                    valid &= sizes.iter().all(|v| v.is_finite() && *v >= 0.0);
                    components.push((ordinal, sizes));
                }
                ordinal += 1;
            }
        });
        if !valid { return Err(Reject::InvalidGeometry); }
        Ok(InlineVariantEntry { width, geometry: Some(geometry), components, metrics })
    }

    pub(super) fn validate(&self, live: &WebCore, variant: &MeasuredInlineVariant)
        -> Result<(), InlineVariantRejection> {
        use InlineVariantRejection as Reject;
        if !Arc::ptr_eq(&variant.source, &self.identity) { return Err(Reject::WrongSource); }
        self.validate_environment(self.engine)?;
        let variants = self.variants.borrow();
        let geometry = variants.get(variant.index).and_then(|entry| entry.geometry.as_ref())
            .ok_or(Reject::AlreadyCommitted)?;
        let mut index = 0;
        let mut unchanged = true;
        visit(live, &mut |node| {
            unchanged &= self.inputs.get(index).is_some_and(|input| input.matches(node));
            index += 1;
        });
        if !unchanged || index != self.inputs.len() { return Err(Reject::SourceChanged); }
        if !checkpoint_pixels_match(live, &self.source) { return Err(Reject::ResourcesChanged); }
        if !authored_mappable(live, geometry) { return Err(Reject::MappingChanged); }
        Ok(())
    }

    /// Validate all selected sources before calling this on any of them. The
    /// returned bool means authored topology was rebuilt, not commit success.
    pub(super) fn commit(&self, live: &mut WebCore, variant: &mut MeasuredInlineVariant)
        -> Result<bool, InlineVariantRejection> {
        self.validate(live, variant)?;
        let mut variants = self.variants.borrow_mut();
        let entry = &mut variants[variant.index];
        let mut geometry = entry.geometry.take().ok_or(InlineVariantRejection::AlreadyCommitted)?;
        fn components(node: &mut WebCore, ordinal: &mut usize, journal: &mut std::iter::Peekable<
            std::slice::Iter<'_, (usize, [f32; 2])>>) {
            if !anonymous(node) {
                if journal.peek().is_some_and(|entry| entry.0 == *ordinal) {
                    let (_, sizes) = journal.next().unwrap();
                    [node.component_width, node.component_height] = *sizes;
                }
                *ordinal += 1;
            }
            for child in &mut node.children { components(child, ordinal, journal); }
        }
        components(live, &mut 0, &mut entry.components.iter().peekable());
        Ok(commit_authored(live, &mut geometry))
    }
}

#[cfg(test)]
mod inline_variant_tests {
    use super::*;
    use crate::types::{CssLength, Rect};

    fn source() -> WebCore {
        let mut owner = WebCore::new("span");
        owner.node_id = 1;
        owner.cascade_dirty = false;
        Arc::make_mut(&mut owner.style).box_.display = Display::Inline;
        let mut child = WebCore::new("div");
        child.node_id = 2;
        child.cascade_dirty = false;
        let style = Arc::make_mut(&mut child.style);
        style.box_.display = Display::Block;
        style.box_.height = CssLength::Px(20.0);
        owner.children.push(child);
        owner
    }

    #[test]
    fn inline_variant_width_cache_measures_initial_component_once_and_moves_geometry() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = calls.clone();
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("variant-probe", Arc::new(move |_, width| {
            record.lock().unwrap().push(width);
            (width * 0.5, 17.0)
        }), Arc::new(|_, _, _, _, _, _, _| {}));
        let mut live = WebCore::new("variant-probe");
        live.node_id = 1;
        live.image_data = Some(Arc::new(vec![1, 2, 3, 4]));
        let pixels = live.image_data.clone().unwrap();
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        let first = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        let duplicate = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        let mut selected = source.measure(&engine, 160.0, 16.0, 16.0).unwrap();
        assert_eq!(*calls.lock().unwrap(), vec![80.0, 160.0]);
        assert_eq!((first.advance(), duplicate.advance()), (40.0, 40.0));
        assert_eq!((selected.advance(), selected.height(), selected.ascent(), selected.descent()),
            (80.0, 17.0, 17.0, 0.0));
        assert_eq!((live.component_width, live.component_height), (0.0, 0.0));
        assert_eq!(live.layout.border_rect.w, 0.0, "private measurements cannot publish geometry");

        // Runtime/paint/scroll state remains live-owned and is not a geometry
        // witness. A selected buffer must move rather than be deep-cloned.
        live.media_current_time = 42.0;
        live.layout.scroll_left = 3.0;
        live.layout.scroll_top = 5.0;
        live.layout.paint_dirty = true;
        let buffer = {
            let mut variants = source.variants.borrow_mut();
            let geometry = variants[selected.index].geometry.as_mut().unwrap();
            geometry.layout.box_fragments.push(Rect::new(0.0, 0.0, 80.0, 17.0));
            geometry.layout.box_fragments.as_ptr()
        };
        source.validate(&live, &selected).unwrap();
        assert!(!source.commit(&mut live, &mut selected).unwrap());
        assert_eq!((live.component_width, live.component_height), (80.0, 17.0));
        assert_eq!(live.layout.box_fragments.as_ptr(), buffer);
        assert_eq!((live.layout.scroll_left, live.layout.scroll_top), (3.0, 5.0));
        assert!(live.layout.paint_dirty);
        assert_eq!(live.media_current_time, 42.0);
        assert!(Arc::ptr_eq(live.image_data.as_ref().unwrap(), &pixels));
        assert!(source.variants.borrow()[selected.index].geometry.is_none());
        assert_eq!(source.commit(&mut live, &mut selected), Err(InlineVariantRejection::AlreadyCommitted));
    }

    #[test]
    fn inline_variant_rejects_changed_source_resources_and_wrong_handles_before_publication() {
        let engine = LayoutEngine::new();
        let mut live = source();
        live.image_data = Some(Arc::new(vec![1, 2, 3, 4]));
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        let mut selected = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        assert_eq!((selected.advance(), selected.height()), (80.0, 20.0));
        let before = format!("{:?}", live.layout);
        live.children[0].text = "changed".into();
        assert_eq!(source.commit(&mut live, &mut selected), Err(InlineVariantRejection::SourceChanged));
        assert_eq!(format!("{:?}", live.layout), before);
        assert!(source.variants.borrow()[selected.index].geometry.is_some());
        live.children[0].text.clear();
        live.image_data = Some(Arc::new(vec![5, 6, 7, 8]));
        assert_eq!(source.validate(&live, &selected), Err(InlineVariantRejection::ResourcesChanged));
        live.image_data = source.source.image_data.clone();
        source.validate(&live, &selected).unwrap();
        let other = InlineVariantSource::capture(&engine, &live).unwrap();
        assert_eq!(other.validate(&live, &selected), Err(InlineVariantRejection::WrongSource));
        let pos = engine.pos_cb.get();
        engine.pos_cb.set(Rect::new(5.0, 6.0, 90.0, 100.0));
        assert_eq!(source.validate(&live, &selected), Err(InlineVariantRejection::ContextChanged));
        engine.pos_cb.set(pos);
        source.validate(&live, &selected).unwrap();
    }

    #[test]
    fn inline_variant_fresh_widths_do_not_reuse_previous_geometry() {
        let engine = LayoutEngine::new();
        let mut live = source();
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        let first = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        let wide = source.measure(&engine, 160.0, 16.0, 16.0).unwrap();
        let mut repeated = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        assert_eq!((first.advance(), wide.advance(), repeated.advance()), (80.0, 160.0, 80.0));
        assert_eq!(source.variants.borrow().len(), 2);
        assert_eq!(source.measure(&engine, f32::NAN, 16.0, 16.0).unwrap_err(),
            InlineVariantRejection::InvalidConstraints);
        assert_eq!(source.measure(&engine, 40.0, 20.0, 16.0).unwrap_err(),
            InlineVariantRejection::ContextChanged);
        source.commit(&mut live, &mut repeated).unwrap();
        assert_eq!(live.layout.border_rect.w, 80.0);
        assert_eq!(live.children[0].layout.border_rect.w, 80.0);
    }

    #[test]
    fn inline_variant_preparation_does_not_publish_to_owner_observer() {
        let engine = LayoutEngine::new();
        let live = source();
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut observer = VisibleGeometryObserver::new(&live, Rect::new(0.0, 0.0, 200.0, 100.0),
            1, sender, None).unwrap();
        observer.enter(&live, 0.0, 0.0, 200.0);
        *engine.visible_geometry_observer.borrow_mut() = Some(observer);
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        let observer = engine.visible_geometry_observer.borrow();
        assert_eq!(observer.as_ref().unwrap().stack.len(), 1);
        assert!(!observer.as_ref().unwrap().emitted);
        assert!(matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(!engine.intrinsic_measurement_memo.is_active());
        assert_eq!(live.layout.border_rect.w, 0.0);
    }

    #[test]
    fn inline_variant_scope_excludes_mutable_clone_from_intrinsic_admission() {
        use super::super::intrinsic_measurement::{IntrinsicKey, IntrinsicKind};
        let engine = LayoutEngine::new();
        let original = source();
        let mut candidate = original.clone();
        let pos = Rect::new(3.0, 4.0, 200.0, 100.0);
        engine.pos_cb.set(pos);
        engine.fixed_cb.set(pos);
        engine.layout_depth.set(2);
        {
            let _scope = InlineVariantLayoutGuard::new(&engine, &original);
            let key = IntrinsicKey::new(&engine, &candidate, 16.0, 16.0, true, None,
                super::super::IntrinsicHeightBasis::default());
            engine.intrinsic_measurement_memo.insert_scalar(key, IntrinsicKind::Maximum, 777.0);
            assert!(engine.intrinsic_measurement_memo.get_scalar(key, IntrinsicKind::Maximum).is_none());
            engine.layout_box(&mut candidate, &super::super::Constraints::new(80.0, 0.0, 0.0, 16.0, 16.0));
            engine.pos_cb.set(Rect::default());
            engine.fixed_cb.set(Rect::default());
            engine.layout_depth.set(99);
        }
        assert_eq!(engine.pos_cb.get(), pos);
        assert_eq!(engine.fixed_cb.get(), pos);
        assert_eq!(engine.layout_depth.get(), 2);
        assert!(!engine.intrinsic_measurement_memo.is_active());
        assert_eq!(candidate.layout.border_rect.w, 80.0);
    }

    #[test]
    fn inline_variant_font_resource_change_invalidates_cached_measurement() {
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let live = source();
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        let selected = source.measure(&engine, 80.0, 16.0, 16.0).unwrap();
        let mut face = fonts.db().faces().next().unwrap().clone();
        face.id = cosmic_text::fontdb::ID::dummy();
        fonts.db_mut().push_face_info(face);
        assert_eq!(source.validate(&live, &selected), Err(InlineVariantRejection::ResourcesChanged));
        assert_eq!(source.measure(&engine, 80.0, 16.0, 16.0).unwrap_err(),
            InlineVariantRejection::ResourcesChanged);
    }

    #[test]
    fn inline_variant_invalid_component_result_is_cached_without_repeated_callbacks() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let record = calls.clone();
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("variant-probe", Arc::new(move |_, width| {
            record.fetch_add(1, Ordering::Relaxed);
            (width, f32::NAN)
        }), Arc::new(|_, _, _, _, _, _, _| {}));
        let live = WebCore::new("variant-probe");
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        for _ in 0..2 {
            assert_eq!(source.measure(&engine, 80.0, 16.0, 16.0).unwrap_err(),
                InlineVariantRejection::InvalidGeometry);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(source.variants.borrow().is_empty());
        assert_eq!(live.component_height, 0.0);
    }

    #[test]
    fn inline_variant_depth_rejection_is_explicit_and_does_not_change_live_source() {
        let engine = LayoutEngine::new();
        let mut live = WebCore::new("span");
        for _ in 0..256 {
            let mut parent = WebCore::new("span");
            parent.children.push(live);
            live = parent;
        }
        assert!(matches!(InlineVariantSource::capture(&engine, &live),
            Err(InlineVariantRejection::UnsupportedTree)));
        assert_eq!(live.children.len(), 1);
        assert_eq!(live.layout.border_rect.w, 0.0);
    }

    #[cfg(panic = "unwind")]
    #[test]
    fn inline_variant_callback_cancellation_never_caches_or_publishes_candidate() {
        let cancellation = Arc::new(GeometryCancellation::default());
        let cancel = cancellation.clone();
        let mut engine = LayoutEngine::new();
        engine.geometry_cancellation = Some(cancellation);
        engine.component_registry.register("variant-probe", Arc::new(move |_, width| {
            cancel.cancel();
            (width, 17.0)
        }), Arc::new(|_, _, _, _, _, _, _| {}));
        let live = WebCore::new("variant-probe");
        let before = engine.pos_cb.get();
        let mut source = InlineVariantSource::capture(&engine, &live).unwrap();
        assert!(!run_geometry_task(|| { let _ = source.measure(&engine, 80.0, 16.0, 16.0); }));
        assert!(source.variants.borrow().is_empty());
        assert_eq!(live.layout.border_rect.w, 0.0);
        assert_eq!(engine.pos_cb.get(), before);
    }
}

fn supported_tree(node: &WebCore, engine: &LayoutEngine, depth: usize,
    admitted: &mut impl FnMut(&WebCore)) -> bool {
    #[cfg(test)]
    PREPARATION_TREE_VISITS.with(|count| count.set(count.get() + 1));
    depth < 256 && node.shadow_root.is_none() && !node.cascade_dirty
        && !crate::svg::animation::has_svg_class_timeline(node)
        && !crate::types::is_projected_slot_subtree(node)
        && !engine.component_registry.map.contains_key(&node.tag)
        && engine.component_registry.get_component(&node.tag).is_none()
        && {
            admitted(node);
            node.children.iter().all(|child| supported_tree(child, engine, depth + 1, admitted))
        }
}

fn font_signature(engine: &LayoutEngine) -> Option<u64> {
    // The engine's font pointer is owner-thread-only; no pointer enters the job.
    engine.font_system.map(|pointer| unsafe {
        webcanvas::fonts::font_resource_signature(&*pointer)
    })
}

fn css_face_environment(engine: &LayoutEngine) -> Option<crate::fonts::CssFaceEnvironment> {
    engine.font_system.map(|pointer| unsafe {
        crate::fonts::capture_css_face_environment(&mut *pointer)
    })
}

fn font_setup_started(epoch: Option<u64>) -> Option<(u64, std::time::Instant)> {
    font_setup_started_with(epoch, std::time::Instant::now)
}

fn font_setup_started_with(epoch: Option<u64>, clock: impl FnOnce() -> std::time::Instant)
    -> Option<(u64, std::time::Instant)> {
    epoch.map(|epoch| (epoch, clock()))
}

fn record_font_setup(sample: Option<(u64, std::time::Instant)>, source: &'static str) {
    record_font_setup_with(sample, source, |started| started.elapsed(), |epoch, kind, label, source, bytes, duration| {
        crate::profile::record_for(epoch, font_setup_phase(source), duration);
        crate::profile::record_resource_for(epoch, kind, label, source, bytes, duration);
    });
}

fn font_setup_phase(source: &'static str) -> crate::profile::Phase {
    use crate::profile::Phase::*;
    match source {
        "owner-db-clone" => GeometryPrepareFontOwnerDbClone,
        "worker-construct" => GeometryPrepareFontWorkerConstruct,
        "environment-install" => GeometryPrepareFontEnvironmentInstall,
        _ => unreachable!("unknown geometry font setup stage"),
    }
}

fn record_font_setup_with(sample: Option<(u64, std::time::Instant)>, source: &'static str,
    elapsed: impl FnOnce(std::time::Instant) -> std::time::Duration,
    record: impl FnOnce(u64, &'static str, &'static str, &'static str, usize, std::time::Duration)) {
    let Some((epoch, started)) = sample else { return; };
    record(epoch, "geometry-font-setup", "", source, 0, elapsed(started));
}

impl GeometryPreparation {
    fn resize_runtime_eligible(doc: &Document, engine: &LayoutEngine,
        width: f32, height: f32,
    ) -> bool {
        if doc.needs_animation_frame || !doc.media_states.is_empty() || engine.has_pending_fonts()
            || Self::initial_eligibility_mode(doc, engine, width, height, false, &mut |_| {}).is_err()
        { return false; }
        let mut inert = true;
        visit(&doc.root, &mut |node| {
            inert &= !matches!(node.tag.as_str(), "video" | "audio")
                && !node.content_image.as_ref().and_then(|image| image.svg_document.as_deref())
                    .is_some_and(|svg| crate::svg::animation::document_has_svg_animations(svg));
        });
        inert
    }

    /// The caller proves this is a resize-only style request. Styles remain
    /// unchanged while the canonical owner phase runs once before private sizing.
    pub(crate) fn start_prepared_resize(
        doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> ResizePreparationStart {
        let axes = u8::from(engine.last_cascade_vw != width)
            | (u8::from(engine.last_cascade_vh != height) << 1);
        let mut dependent = false;
        let eligible = Self::eligible_with(doc, engine, width, height, &mut |node| {
            dependent |= node.style.rare().viewport_style_axes & axes != 0;
        });
        if !eligible || dependent || !Self::resize_runtime_eligible(doc, engine, width, height) {
            return ResizePreparationStart::Ineligible;
        }
        let Some(prepared) = engine.prepare_layout_styles(doc, width, false, None) else {
            return ResizePreparationStart::Completed;
        };
        // If canonical preparation discovers additional work, consume its token
        // synchronously rather than repeating cascade/font/runtime preparation.
        if prepared.fresh_base_cascade || prepared.hover_reuses_geometry
            || !prepared.animation_restore.is_empty()
            || !Self::resize_runtime_eligible(doc, engine, width, height)
        {
            engine.finish_prepared_layout(doc, prepared);
            return ResizePreparationStart::Completed;
        }
        let source = SettlementSource::capture_resize(doc);
        let Some(mut job) = Self::start_mode(doc, engine, width, height, wake, false, false, true) else {
            engine.finish_prepared_layout(doc, prepared);
            return ResizePreparationStart::Completed;
        };
        job.inputs.resize_source = Some(source);
        job.prepared_resize = Some(prepared);
        ResizePreparationStart::Pending(job)
    }

    pub(crate) fn identity(&self) -> GeometryJobIdentity {
        GeometryJobIdentity(Arc::downgrade(&self.cancellation))
    }

    pub(crate) fn is_prepared_resize(&self) -> bool {
        !self.finished && self.prepared_resize.is_some()
    }

    pub(crate) fn matches_identity(&self, identity: &GeometryJobIdentity) -> bool {
        !self.finished && !self.cancellation.cancelled.load(Ordering::Acquire)
            && identity.0.ptr_eq(&Arc::downgrade(&self.cancellation))
    }

    pub(crate) fn produces_visible_checkpoints(&self) -> bool {
        self.visible_receiver.is_some()
    }

    /// Fonts installed into the owner environment while this job was staged.
    pub(crate) fn installed_fonts(&self) -> bool { self.installed_fonts }

    /// Call only after the owner has validated and installed a full cascade.
    /// Admission precedes staging; rejection leaves the synchronous path intact.
    /// A successful start performs no owner geometry and does not invent a generation.
    pub(crate) fn start_initial_after_full_cascade(
        doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_initial_mode(doc, engine, width, height, wake, false)
    }

    /// Initial styled geometry with the separate, validated scaffold channel.
    /// The owner must route presentation/input through the admitted snapshot.
    pub(crate) fn start_initial_after_full_cascade_with_visible(
        doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_initial_mode(doc, engine, width, height, wake, true)
    }

    fn start_initial_mode(
        doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, visible: bool,
    ) -> Option<Self> {
        engine.last_initial_geometry_rejection = None;
        let settlement = has_container_rules(doc);
        if let Err(rejection) = Self::initial_eligibility_mode(doc, engine, width, height,
            settlement, &mut |_| {}) {
            engine.last_initial_geometry_rejection = crate::profile::is_enabled().then_some(rejection);
            return None;
        }
        let restore = engine.stage_initial_geometry(doc, width, height);
        let installed_fonts = engine.install_delivered_fonts_before_geometry(doc);
        let mut job = Self::start_mode(doc, engine, width, height, wake, visible, true, true)
            .expect("admitted geometry task retains its synchronous spawn fallback");
        job.animation_restore = restore;
        job.installed_fonts = installed_fonts;
        Some(job)
    }

    #[cfg(test)]
    fn eligible_initial(doc: &Document, engine: &LayoutEngine, width: f32, height: f32) -> bool {
        Self::initial_eligibility(doc, engine, width, height).is_ok()
    }

    fn initial_eligibility(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
    ) -> Result<(), InitialGeometryRejection> {
        Self::initial_eligibility_with(doc, engine, width, height, &mut |_| {})
    }

    fn initial_eligibility_with(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        admitted: &mut impl FnMut(&WebCore),
    ) -> Result<(), InitialGeometryRejection> {
        Self::initial_eligibility_mode(doc, engine, width, height, false, admitted)
    }

    fn initial_eligibility_mode(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        settlement: bool, admitted: &mut impl FnMut(&WebCore),
    ) -> Result<(), InitialGeometryRejection> {
        Self::initial_eligibility_with_history(doc, doc, None, engine, width, height, settlement, admitted)
    }

    fn initial_eligibility_with_history(
        doc: &Document, history: &Document, identities: Option<&std::collections::HashMap<u32, u32>>,
        engine: &LayoutEngine, width: f32, height: f32,
        settlement: bool, admitted: &mut impl FnMut(&WebCore),
    ) -> Result<(), InitialGeometryRejection> {
        Self::eligibility_with_history(doc, history, identities, engine, width, height,
            settlement, false, admitted)
    }

    /// Admission for a joint cascade+geometry publication, whose sync starts
    /// paint-only transitions after installing the geometry.
    fn joint_eligibility_with_history(
        doc: &Document, history: &Document, identities: Option<&std::collections::HashMap<u32, u32>>,
        engine: &LayoutEngine, width: f32, height: f32, settlement: bool,
    ) -> Result<(), InitialGeometryRejection> {
        Self::eligibility_with_history(doc, history, identities, engine, width, height,
            settlement, true, &mut |_| {})
    }

    fn eligibility_with_history(
        doc: &Document, history: &Document, identities: Option<&std::collections::HashMap<u32, u32>>,
        engine: &LayoutEngine, width: f32, height: f32,
        settlement: bool, joint_starts: bool, admitted: &mut impl FnMut(&WebCore),
    ) -> Result<(), InitialGeometryRejection> {
        use InitialGeometryRejectionReason as Reason;
        fn tree(node: &WebCore, doc: &Document, history: &Document,
            identities: Option<&std::collections::HashMap<u32, u32>>,
            engine: &LayoutEngine, depth: usize, ancestor_hidden: bool, joint_starts: bool,
            admitted: &mut impl FnMut(&WebCore))
            -> Result<(), InitialGeometryRejection>
        {
            #[cfg(test)]
            INITIAL_ELIGIBILITY_VISITS.with(|count| count.set(count.get() + 1));
            #[cfg(test)]
            PREPARATION_TREE_VISITS.with(|count| count.set(count.get() + 1));
            let animation_hidden = ancestor_hidden || node.style.box_.display == Display::None;
            let history_id = identities.and_then(|ids| ids.get(&node.node_id)).copied().unwrap_or(node.node_id);
            let reason = if depth >= 256 { Some(Reason::DepthLimit) }
                else if node.shadow_root.is_some() { Some(Reason::ShadowRoot) }
                else if crate::types::is_projected_slot_subtree(node) { Some(Reason::ProjectedSlot) }
                else if engine.component_registry.map.contains_key(&node.tag)
                    || engine.component_registry.get_component(&node.tag).is_some() { Some(Reason::Component) }
                // Canonical CSS animation collection prunes display:none
                // subtrees, but structural admission must still visit them.
                // The tree-scoped lookup every animation uses (css-scoping-1
                // §3.5); a host rejects above, so this only meets the document.
                else if !animation_hidden && node.style.rare().animations.iter().any(|animation|
                    !animation.name.is_empty() && crate::css::tree_scope::Keyframes::new(&doc.stylesheet.keyframes, &doc.root)
                        .get(crate::css::tree_scope::of(&node.style, crate::css::tree_scope::ANIMATION_NAME), &animation.name).is_some())
                    { Some(Reason::AnimationDeclaration) }
                // First-style sync records values but cannot start a transition.
                // Retained identical Arcs are skipped by canonical sync. Changed
                // historical targets require continuation unless every timing
                // is inert or no selected property would start a transition;
                // publication's sync then only refreshes the history. A joint
                // publication admits every start: its private document lays
                // out the starts' first sample, which publication's sync
                // reproduces. Transition collection also prunes hidden
                // nodes, dropping their history (so they are admitted next
                // time); a node hidden since the last sync still rejects here.
                else if !joint_starts && !(node.style.rare().transitions.is_empty()
                    || (!history.prev_styles.contains_key(&history_id)
                        && !history.transition_style_refs.contains_key(&history_id))
                    || history.transition_style_refs.get(&history_id)
                        .is_some_and(|style| Arc::ptr_eq(style, &node.style)
                            && !crate::types::animation_runtime::transition_style_reads_viewport(style))
                    || node.style.rare().transitions.iter().all(|transition|
                        transition.duration_ms.max(0.0) + transition.delay_ms <= 0.0)
                    || crate::types::animation_runtime::transition_target_starts_nothing(
                        node, doc, history, history_id)) { Some(Reason::TransitionTarget) }
                else if node.has_svg_background_animations()
                    || node.svg_document.as_deref().is_some_and(|svg|
                    crate::svg::animation::document_has_svg_animations(svg)) { Some(Reason::SvgAnimation) }
                else { None };
            if let Some(reason) = reason {
                return Err(InitialGeometryRejection { reason, node_id: Some(node.node_id), rule_index: None });
            }
            admitted(node);
            for child in &node.children {
                tree(child, doc, history, identities, engine, depth + 1, animation_hidden,
                    joint_starts, admitted)?;
            }
            Ok(())
        }
        let reason = if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0
                { Some(Reason::InvalidViewport) }
            else if !engine.scale.is_finite() || engine.scale <= 0.0 { Some(Reason::InvalidScale) }
            else if doc.viewport_w != width || doc.viewport_h != height { Some(Reason::ViewportMismatch) }
            else if doc.stylesheet.device_pixel_ratio() != doc.device_pixel_ratio { Some(Reason::DevicePixelRatioMismatch) }
            // Private geometry documents discard live transition state.
            // The owner settles container rules that consume the active root.
            else if settlement && history.active_view_transition_root_id() != 0
                { Some(Reason::ViewTransitionContainerSettlement) }
            else if history.has_active_animations() { Some(Reason::ActiveAnimationState) }
            else if !history.finished_animations.is_empty() { Some(Reason::FinishedAnimations) }
            else if !history.animation_overrides.is_empty() { Some(Reason::AnimationOverrides) }
            else if !history.smooth_scrolls.is_empty() { Some(Reason::SmoothScroll) }
            else if crate::css::has_container_font_units(&doc.root, &doc.stylesheet) { Some(Reason::ContainerFontUnits) }
            else if crate::css::has_container_style_queries(&doc.stylesheet) { Some(Reason::ContainerStyleQueries) }
            else { None };
        if let Some(reason) = reason {
            return Err(InitialGeometryRejection { reason, node_id: None, rule_index: None });
        }
        if !settlement && has_container_rules(doc) {
            return Err(InitialGeometryRejection { reason: Reason::ContainerRules, node_id: None,
                rule_index: doc.stylesheet.rules.iter().position(|rule|
                    !rule.container_condition.is_empty() || !rule.nested_container_conditions.is_empty()) });
        }
        tree(&doc.root, doc, history, identities, engine, 0, false, joint_starts, admitted)
    }

    /// Revalidate immediately before recording/replaying an admitted checkpoint.
    /// Worker completion alone is not a commit: validity lasts until the full
    /// result is consumed. The owner must additionally check its job serial and
    /// retirement state; input generations do not uniquely identify a job.
    pub(crate) fn validate_visible_checkpoint(
        &self, live: &Document, engine: &LayoutEngine,
        snapshot: &VisibleGeometrySnapshot, width: f32, height: f32,
    ) -> Result<(), VisiblePrefixRejection> {
        self.validate_visible_checkpoint_in_context(live, engine, snapshot, width, height,
            Inputs::engine_state(engine), crate::types::Rect::new(live.scroll_x, live.scroll_y, width, height))
    }

    fn validate_visible_checkpoint_in_context(
        &self, source: &Document, engine: &LayoutEngine, snapshot: &VisibleGeometrySnapshot,
        width: f32, height: f32, engine_state: [u32; 5], band: crate::types::Rect,
    ) -> Result<(), VisiblePrefixRejection> {
        use VisiblePrefixRejection as Reject;
        if self.finished { return Err(Reject::Finished); }
        if !self.visible_prefix_admitted { return Err(Reject::NotAdmitted); }
        self.validate_visible_inputs_in_context(source, engine, snapshot, width, height, engine_state, band)
    }

    fn validate_visible_inputs(
        &self, live: &Document, engine: &LayoutEngine,
        snapshot: &VisibleGeometrySnapshot, width: f32, height: f32,
    ) -> Result<(), VisiblePrefixRejection> {
        self.validate_visible_inputs_in_context(live, engine, snapshot, width, height,
            Inputs::engine_state(engine), crate::types::Rect::new(live.scroll_x, live.scroll_y, width, height))
    }

    fn validate_visible_inputs_in_context(
        &self, source: &Document, engine: &LayoutEngine, snapshot: &VisibleGeometrySnapshot,
        width: f32, height: f32, engine_state: [u32; 5], band: crate::types::Rect,
    ) -> Result<(), VisiblePrefixRejection> {
        if self.inputs.mismatch_with_engine_state(source, engine, width, height, engine_state).is_some()
            || snapshot.input_generation != self.inputs.generation
            || snapshot.visible_band != band
        { return Err(VisiblePrefixRejection::Stale); }
        validate_scaffold_snapshot(&source.root, snapshot)
    }

    fn take_visible_snapshot(&self) -> Result<Option<VisibleGeometrySnapshot>, VisiblePrefixRejection> {
        if self.finished { return Err(VisiblePrefixRejection::Finished); }
        if self.visible_prefix_admitted { return Ok(None); }
        let Some(receiver) = &self.visible_receiver else { return Ok(None); };
        match receiver.try_recv() {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => Ok(None),
        }
    }

    /// Drain the independent checkpoint channel without consuming the full
    /// result. Admission never changes live geometry, generation or scroll.
    pub(crate) fn poll_visible(
        &mut self, live: &Document, engine: &LayoutEngine, width: f32, height: f32,
    ) -> Result<Option<VisibleGeometrySnapshot>, VisiblePrefixRejection> {
        let Some(snapshot) = self.take_visible_snapshot()? else { return Ok(None); };
        self.validate_visible_inputs(live, engine, &snapshot, width, height)?;
        self.visible_prefix_admitted = true;
        Ok(Some(snapshot))
    }

    pub(crate) fn eligible(doc: &Document, engine: &LayoutEngine, width: f32, height: f32) -> bool {
        Self::eligible_with(doc, engine, width, height, &mut |_| {})
    }

    fn eligible_with(doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        admitted: &mut impl FnMut(&WebCore)) -> bool {
        width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0
            && engine.scale.is_finite() && engine.scale > 0.0
            && engine.last_cascade_vw.is_finite()
            && engine.last_geometry_viewport_h.is_finite()
            && doc.layout_generation > 0
            && !doc.style_dirty && !doc.hover_changed && !doc.native_state_dirty
            && doc.stylesheet.device_pixel_ratio() == doc.device_pixel_ratio
            && !crate::css::has_container_font_units(&doc.root, &doc.stylesheet)
            && !crate::css::has_container_style_queries(&doc.stylesheet)
            && !doc.stylesheet.media_outcomes_changed(
                (engine.last_cascade_vw, engine.last_cascade_vh), (width, height))
            && !crate::css::doc_has_container_rules(doc)
            && supported_tree(&doc.root, engine, 0, admitted)
    }

    pub(crate) fn start(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_internal(doc, engine, width, height, wake, false)
    }

    /// Opt in only when the owner will consume and validate visible snapshots.
    pub(crate) fn start_with_visible(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_internal(doc, engine, width, height, wake, true)
    }

    fn start_internal(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, visible: bool,
    ) -> Option<Self> {
        if !Self::eligible(doc, engine, width, height) { return None; }
        Self::start_mode(doc, engine, width, height, wake, visible, false, true)
    }

    fn start_mode(
        doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, visible: bool, initial: bool, owner_fallback: bool,
    ) -> Option<Self> {
        let snapshot_profile = crate::profile::span(crate::profile::Phase::GeometryPrepareSnapshot);
        let font_profile_epoch = crate::profile::is_enabled().then(crate::profile::epoch);
        let settlement = (initial && has_container_rules(doc)).then(|| SettlementSource::capture(doc));
        let mut nodes = Vec::new();
        visit(&doc.root, &mut |node| {
            let mut input = NodeInput::new(node);
            if settlement.is_some() { input.settlement_state = Some(SettlementNodeState::capture(node)); }
            nodes.push(input);
        });
        // Face capture resolves font handles through mutable FontSystem access.
        // Fingerprint the resulting resources, not the environment before resolution.
        let css_faces = css_face_environment(engine).map(Arc::new);
        let inputs = Inputs {
            initial, joint_transition_starts: false, settlement, resize_source: None, nodes, width, height,
            viewport: [doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio].map(f32::to_bits),
            engine: [engine.root_font_px, engine.scale, engine.last_cascade_vw, engine.last_cascade_vh,
                engine.last_geometry_viewport_h].map(f32::to_bits),
            generation: doc.layout_generation,
            font_signature: font_signature(engine),
            css_faces,
            font_metrics: Arc::new(crate::layout::inline_layout::capture_font_metric_environment()),
        };
        let (css_faces, font_metrics) = inputs.shared_font_environments();
        let fonts = engine.font_system.map(|pointer| unsafe {
            let started = font_setup_started(font_profile_epoch);
            let fonts = &*pointer;
            let captured = (fonts.locale().to_owned(), fonts.db().clone());
            record_font_setup(started, "owner-db-clone");
            captured
        });
        let rule_count = doc.stylesheet.rules.len();
        let mut working = doc.clone_for_geometry();
        let settlement = inputs.settlement.as_ref().map(|source| source.sheet.clone());
        if let Some(sheet) = &settlement { working.stylesheet = sheet.as_ref().clone(); }
        let root_font = match doc.root.style.font.font_size {
            crate::types::CssLength::Px(value) if value >= 0.0 => value,
            _ => engine.root_font_px,
        };
        let scale = engine.scale;
        let previous_height = engine.last_geometry_viewport_h;
        let initial_layout_done = engine.initial_layout_done;
        let visible_band = crate::types::Rect::new(doc.scroll_x, doc.scroll_y, width, height);
        let generation = doc.layout_generation;
        drop(snapshot_profile);
        let (sender, receiver) = mpsc::channel();
        let (visible_sender, visible_receiver) = if visible && settlement.is_none() {
            let (sender, receiver) = mpsc::sync_channel(1);
            (Some(sender), Some(receiver))
        } else { (None, None) };
        let running = Arc::new(AtomicBool::new(true));
        let cancellation = Arc::new(GeometryCancellation::default());
        let worker_cancellation = cancellation.clone();
        #[cfg(test)]
        let defer_index = !PRIVATE_INDEX_BASELINE.with(|flag| flag.get());
        #[cfg(test)]
        let index_builds = PRIVATE_INDEX_BUILDS.with(|builds| builds.borrow().clone());
        #[cfg(test)]
        let geometry_passes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        #[cfg(test)]
        let worker_passes = geometry_passes.clone();
        #[cfg(test)]
        let inline_work_observer = GEOMETRY_INLINE_WORK_OBSERVER.with(|slot| slot.borrow().clone());
        let completion = Completion { running: running.clone(),
            wake: crate::profile::source_wake(wake.clone(), crate::profile::Phase::WakeGeometryCompletion) };
        let task = Arc::new(std::sync::Mutex::new(Some(move || {
            let _completion = completion;
            // Close result channels before running becomes false on cancellation.
            // Captured senders otherwise outlive this local completion guard.
            let sender = sender;
            let visible_sender = visible_sender;
            let mut working = working;
            worker_cancellation.checkpoint();
            let profile = crate::profile::span(crate::profile::Phase::GeometryPrepareWorker);
            let mut fonts = fonts.map(|(locale, database)| {
                let started = font_setup_started(font_profile_epoch);
                let fonts = cosmic_text::FontSystem::new_with_locale_and_db(locale, database);
                record_font_setup(started, "worker-construct");
                fonts
            });
            let environment_started = font_setup_started(font_profile_epoch);
            let _css_faces: Option<crate::fonts::CssFaceEnvironmentScope> = match (&css_faces, &mut fonts) {
                (Some(environment), Some(fonts)) => match crate::fonts::install_css_face_environment(fonts, environment) {
                    Some(scope) => Some(scope),
                    None => {
                        record_font_setup(environment_started, "environment-install");
                        return;
                    },
                },
                (None, None) => None,
                _ => {
                    record_font_setup(environment_started, "environment-install");
                    return;
                },
            };
            let _font_metrics = font_metrics.install();
            record_font_setup(environment_started, "environment-install");
            worker_cancellation.checkpoint();
            let mut worker = LayoutEngine::new();
            worker.geometry_cancellation = Some(worker_cancellation.clone());
            // Admission excludes host components; this private engine never
            // samples animation/runtime state or publishes its document index.
            worker.defer_geometry_node_index = true;
            #[cfg(test)]
            {
                worker.defer_geometry_node_index = defer_index;
                worker.geometry_index_builds = index_builds;
            }
            worker.viewport_w = width;
            worker.viewport_h = height;
            worker.root_font_px = root_font;
            worker.scale = scale;
            worker.last_geometry_viewport_h = previous_height;
            worker.initial_layout_done = initial_layout_done;
            worker.cached_has_container_q = settlement.is_some();
            worker.progressive_cutoff.set(0.0);
            worker.font_system = fonts.as_mut().map(|fonts| fonts as *mut _);
            if let Some(visible_sender) = visible_sender {
                *worker.visible_geometry_observer.borrow_mut() = VisibleGeometryObserver::new(
                    &working.root, visible_band, generation, visible_sender, wake);
                if let Some(observer) = worker.visible_geometry_observer.borrow_mut().as_mut() {
                    observer.cancellation = Some(worker_cancellation.clone());
                }
            }
            // No cascade, resource scheduling, animation ticking or host callbacks.
            #[cfg(test)]
            worker_passes.fetch_add(1, Ordering::Relaxed);
            #[cfg(test)]
            if inline_work_observer.is_some() {
                let _ = super::inline_layout::take_inline_shape_work_for_test();
            }
            if settlement.is_some() { worker.arm_container_resolution(&mut working, root_font, initial, &mut Vec::new()); }
            worker.layout_geometry_with_rule_count(&mut working, width, root_font, rule_count);
            worker.settle_content_visibility(&mut working, width, root_font, rule_count);
            #[cfg(test)]
            if let Some(observer) = &inline_work_observer {
                let [shapes, hits, scans] = super::inline_layout::take_inline_shape_work_for_test();
                let _ = observer.send((std::thread::current().id(),
                    [shapes, hits, scans, worker.layout_call_count()]));
            }
            let output = if settlement.is_some() {
                worker_cancellation.checkpoint();
                let mut restore = Vec::new();
                worker.settle_container_geometry(&mut working, width, root_font, &mut restore, initial);
                // Admission excludes active runtime effects. Settlement itself
                // must never sample timelines or manufacture scoped overrides.
                if !restore.is_empty() { return; }
                worker_cancellation.checkpoint();
                GeometryOutput::InitialSettlement(InitialSettlementOutput {
                    generation_delta: working.layout_generation.wrapping_sub(generation),
                    document: working,
                })
            } else { GeometryOutput::Geometry(working) };
            drop(profile);
            worker_cancellation.publish(|| sender.send(output).is_ok());
        })));
        let worker_task = task.clone();
        let spawned = std::thread::Builder::new().name("webcore-geometry".into()).spawn(move || {
            crate::scheduling::mark_user_waiting_thread();
            let task = worker_task.lock().unwrap().take().expect("geometry task runs once");
            run_geometry_task(task);
        });
        if spawned.is_err() {
            if !owner_fallback { return None; }
            // Preserve the staged job and channel protocol on thread exhaustion;
            // returning None here would make the owner repeat font/runtime staging.
            let task = task.lock().unwrap().take().expect("unstarted geometry task");
            run_geometry_task(task);
        }
        Some(Self { cancellation, animation_restore: Vec::new(), initial_stage_pending: initial,
            prepared_resize: None,
            inputs, receiver, visible_receiver,
            finished: false, visible_prefix_admitted: false, running, installed_fonts: false,
            #[cfg(test)]
            geometry_passes })
    }

    /// Validate only; no worker sends checkpoints and no caller publishes them
    /// yet. At most one admitted prefix belongs to this job's original inputs.
    #[allow(dead_code)]
    pub(crate) fn validate_visible_prefix(
        &mut self, live: &Document, engine: &LayoutEngine, candidate: &Document, end_child: usize,
    ) -> Result<VisibleGeometryCheckpoint, VisiblePrefixRejection> {
        use VisiblePrefixRejection as Reject;
        if self.finished { return Err(Reject::Finished); }
        if self.visible_prefix_admitted { return Err(Reject::AlreadyAdmitted); }
        if !self.inputs.matches(live, engine, self.inputs.width, self.inputs.height) {
            return Err(Reject::Stale);
        }
        let root = &candidate.root;
        if end_child == 0 || end_child >= root.children.len()
            || !prefix_dependencies_admitted(&live.root, 0)
            || !prefix_dependencies_admitted(root, 0)
        { return Err(Reject::Dependencies); }
        if !prefix_source_mapping(&live.root, root, &mut std::collections::HashSet::new()) {
            return Err(Reject::Mapping);
        }
        if !finite_geometry(root) || root.layout.layout_dirty || root.layout.intrinsic_dirty
            || root.layout.content_rect.w != fixed_extent(&root.style.box_.width).unwrap()
            || root.layout.content_rect.h != fixed_extent(&root.style.box_.height).unwrap()
            || !root.children[..end_child].iter().all(completed_prefix_subtree)
        { return Err(Reject::Incomplete); }
        if !live.root.children[end_child..].iter().zip(&root.children[end_child..])
            .all(|(live, candidate)| untouched_suffix(live, candidate))
        { return Err(Reject::TailChanged); }
        let band = crate::types::Rect::new(live.scroll_x, live.scroll_y, self.inputs.width, self.inputs.height);
        let mut bottom = root.layout.content_rect.y;
        for child in &root.children[..end_child] {
            let rect = child.layout.margin_rect;
            if rect.x != root.layout.content_rect.x || rect.y != bottom
                || rect.right() > root.layout.content_rect.right()
            { return Err(Reject::Coverage); }
            bottom = rect.bottom();
        }
        if ![band.x, band.y, band.w, band.h].into_iter().all(f32::is_finite)
            || band.x < root.layout.content_rect.x || band.right() > root.layout.content_rect.right()
            || band.y < root.layout.content_rect.y || band.bottom() > bottom
            || band.bottom() > root.layout.content_rect.bottom()
        { return Err(Reject::Coverage); }
        self.visible_prefix_admitted = true;
        Ok(VisibleGeometryCheckpoint {
            prefix: 0..end_child, visible_band: band, input_generation: self.inputs.generation,
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub(crate) fn geometry_inputs_match(
        &self, doc: &Document, engine: &LayoutEngine, width: f32, height: f32,
    ) -> bool {
        !self.finished && self.inputs.matches(doc, engine, width, height)
    }

    #[cfg(test)]
    pub(crate) fn cancellation_probe(&self) -> impl Fn() -> bool + use<> {
        let cancellation = self.cancellation.clone();
        move || cancellation.cancelled.load(Ordering::Acquire)
    }

    /// Signal obsolete private work without joining or touching live geometry.
    /// running() remains true until worker environments and snapshots are dropped.
    pub(crate) fn retire(&mut self) {
        self.cancellation.cancel();
        self.finished = true;
        self.initial_stage_pending = false;
        self.prepared_resize = None;
        self.animation_restore.clear();
        self.visible_prefix_admitted = false;
    }

    pub(crate) fn cancel(&mut self) { self.retire(); }

    /// Recover a failed staged worker without repeating the already executed
    /// cascade/font/runtime stage. Stale inputs require a fresh owner pipeline.
    /// Consumes the stage once, even if the worker later sends its private result.
    pub(crate) fn finish_staged_synchronously(
        &mut self, doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
    ) -> PreparationPoll {
        if let Some(prepared) = self.prepared_resize.take() {
            self.cancellation.cancel();
            self.finished = true;
            if !self.inputs.matches(doc, engine, width, height) { return PreparationPoll::Stale; }
            engine.finish_prepared_layout(doc, prepared);
            return PreparationPoll::Applied;
        }
        if !self.initial_stage_pending { return PreparationPoll::Unsupported; }
        self.cancellation.cancel();
        self.initial_stage_pending = false;
        self.finished = true;
        if !self.inputs.matches(doc, engine, width, height) {
            self.animation_restore.clear();
            return PreparationPoll::Stale;
        }
        let scroll_anchor = super::scroll_anchor::ViewportAnchor::capture(doc, width, height);
        let element_anchors = super::scroll_anchor::ElementAnchors::capture(doc);
        if self.inputs.settlement.is_some() {
            engine.arm_container_resolution(doc, engine.root_font_px, self.inputs.initial,
                &mut self.animation_restore);
        }
        engine.layout_geometry(doc, width, engine.root_font_px);
        if self.inputs.settlement.is_some() {
            engine.settle_container_geometry(doc, width, engine.root_font_px, &mut self.animation_restore,
                self.inputs.initial);
        }
        crate::css::restore_animation_overrides(&mut doc.root,
            std::mem::take(&mut self.animation_restore));
        engine.complete_geometry(doc, scroll_anchor, element_anchors);
        PreparationPoll::Applied
    }

    pub(crate) fn poll(
        &mut self, doc: &mut Document, engine: &mut LayoutEngine, width: f32, height: f32,
    ) -> PreparationPoll {
        if self.finished { return PreparationPoll::Unsupported; }
        let (mut prepared, generation_delta, settlement) = match self.receiver.try_recv() {
            Ok(GeometryOutput::Geometry(prepared)) if self.inputs.settlement.is_none() => (prepared, 1, false),
            Ok(GeometryOutput::InitialSettlement(output)) if self.inputs.settlement.is_some()
                && (1..=5).contains(&output.generation_delta)
                && output.document.layout_generation == self.inputs.generation.wrapping_add(output.generation_delta) =>
                (output.document, output.generation_delta, true),
            Ok(GeometryOutput::InitialSettlement(_)) if self.inputs.settlement.is_some() => {
                report_geometry_unsupported(doc, "settlement_generation", None);
                self.finished = true;
                return PreparationPoll::Unsupported;
            }
            Ok(_) => {
                report_geometry_unsupported(doc, "unexpected_kind", None);
                self.finished = true;
                return PreparationPoll::Unsupported;
            }
            Err(mpsc::TryRecvError::Empty) => {
                crate::profile::record_count(crate::profile::Phase::IdleGeometryPendingPoll, 1);
                return PreparationPoll::Pending;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                report_geometry_unsupported(doc, "disconnected", None);
                self.finished = true;
                return PreparationPoll::Unsupported;
            }
        };
        let _profile = crate::profile::span(crate::profile::Phase::GeometryPrepareCommit);
        self.finished = true;
        if let Some(reason) = self.inputs.mismatch(doc, engine, width, height) {
            self.cancellation.cancel();
            self.initial_stage_pending = false;
            self.animation_restore.clear();
            crate::profile::record_count(crate::profile::Phase::GeometryPrepareStale, 1);
            if crate::profile::is_enabled() { crate::profile::record_count(reason, 1); }
            return PreparationPoll::Stale;
        }
        // Validate the complete mapping before touching even the root layout.
        let mut diagnostics = MappingDiagnostics { settlement, ..Default::default() };
        let mapped = if crate::profile::is_enabled() {
            let matches = if settlement { settlement_mappable_node } else { mappable_node };
            if self.inputs.initial {
                mapping_walk::<true, true>(&doc.root, &prepared.root, matches, None, &mut diagnostics)
            } else {
                mapping_walk::<false, true>(&doc.root, &prepared.root, matches, None, &mut diagnostics)
            }
        } else if settlement {
            authored_mappable_with(&doc.root, &prepared.root, settlement_mappable_node)
        } else if self.inputs.initial { authored_mappable(&doc.root, &prepared.root) }
        else { mappable(&doc.root, &prepared.root) };
        if !mapped {
            report_geometry_unsupported(doc, "mapping", diagnostics.failure.as_ref());
            return PreparationPoll::Unsupported;
        }
        let (scroll_anchor, element_anchors) = if let Some(prepared) = self.prepared_resize.take() {
            (prepared.scroll_anchor, prepared.element_anchors)
        } else {
            (super::scroll_anchor::ViewportAnchor::capture(doc, width, height),
                super::scroll_anchor::ElementAnchors::capture(doc))
        };
        if self.inputs.initial {
            let rebuilt = if settlement {
                commit_authored_mode(&mut doc.root, &mut prepared.root, true)
            } else { commit_authored(&mut doc.root, &mut prepared.root) };
            if rebuilt {
                doc.rebuild_node_index();
            }
        } else {
            commit(&mut doc.root, &mut prepared.root);
        }
        doc.viewport_w = width;
        doc.viewport_h = height;
        doc.layout_generation = doc.layout_generation.wrapping_add(generation_delta);
        engine.viewport_w = width;
        engine.viewport_h = height;
        engine.geometry_root_font(doc, engine.root_font_px);
        crate::css::restore_animation_overrides(&mut doc.root,
            std::mem::take(&mut self.animation_restore));
        self.initial_stage_pending = false;
        // The worker settled content-visibility on its copy; only the tree came
        // back, so register the live auto boxes and queue their events here.
        // A toggle (normally none) leaves dirty boxes for the next update.
        doc.determine_content_visibility_relevance();
        engine.complete_geometry(doc, scroll_anchor, element_anchors);
        // Topology and node addresses did not change: the live index stays valid.
        PreparationPoll::Applied
    }
}

// Only presentation bookkeeping is deferred. Font queues and face resolution
// remain owner-thread resources and their signatures are checked by Inputs.
#[derive(Clone, Copy, PartialEq)]
struct JointStage {
    floats: [u32; 8],
    flags: [bool; 3],
}

impl JointStage {
    fn capture(engine: &LayoutEngine) -> Self {
        Self {
            floats: [engine.viewport_w, engine.viewport_h, engine.root_font_px, engine.scale,
                engine.last_cascade_vw, engine.last_cascade_vh, engine.last_geometry_viewport_h,
                engine.progressive_cutoff.get()].map(f32::to_bits),
            flags: [engine.cached_has_container_q,
                engine.last_layout_was_hover_noop, engine.initial_layout_done],
        }
    }

    fn install(self, engine: &mut LayoutEngine) {
        let [width, height, root, scale, cascade, cascade_height, geometry, cutoff] = self.floats.map(f32::from_bits);
        engine.viewport_w = width;
        engine.viewport_h = height;
        engine.root_font_px = root;
        engine.scale = scale;
        engine.last_cascade_vw = cascade;
        engine.last_cascade_vh = cascade_height;
        engine.last_geometry_viewport_h = geometry;
        engine.progressive_cutoff.set(cutoff);
        [engine.cached_has_container_q,
            engine.last_layout_was_hover_noop, engine.initial_layout_done] = self.flags;
    }
}

/// Geometry runs against unpublished CSS. Subscribed owners may paint an
/// authenticated immutable checkpoint without committing CSS or live geometry.
pub(crate) struct JointGeometryPreparation {
    private: Document,
    history: JointTransitionHistory,
    sampled: Option<SampledTransitionStarts>,
    job: GeometryPreparation,
    live_nodes: Vec<NodeInput>,
    before: JointStage,
    staged: JointStage,
    ready: bool,
    source: SettlementSource,
    ready_generation: Option<u64>,
}

/// The live transition history the joint cascade was admitted and sampled
/// against. Admission accepts every start, so publication requires the live
/// history unchanged: its sync then starts exactly the sampled transitions.
struct JointTransitionHistory {
    values: std::collections::HashMap<u32, std::collections::HashMap<String, String>>,
    styles: std::collections::HashMap<u32, Arc<ComputedStyle>>,
}

impl JointTransitionHistory {
    fn capture(doc: &Document) -> Self {
        Self { values: doc.prev_styles.clone(), styles: doc.transition_style_refs.clone() }
    }

    fn matches(&self, doc: &Document) -> bool {
        doc.prev_styles == self.values && doc.transition_style_refs.len() == self.styles.len()
            && self.styles.iter().all(|(id, style)| doc.transition_style_refs.get(id)
                .is_some_and(|live| Arc::ptr_eq(live, style)))
    }
}

/// Transitions the joint cascade starts, laid out at their first sample. The
/// private document carries the sampled values until publication restores
/// its after-change styles.
struct SampledTransitionStarts {
    restore: crate::css::AnimationStyleRestore,
    layout: std::collections::HashMap<u32, Vec<(String, String)>>,
}

impl SampledTransitionStarts {
    /// Start `private`'s transitions against its own history and apply their
    /// first sample, as the owner's runtime sampling does before geometry. The
    /// private runtime and history are left as admission captured them.
    fn sample(private: &mut Document, engine: &LayoutEngine, width: f32, height: f32) -> Option<Self> {
        if !private.transition_states.is_empty() || !private.animation_overrides.is_empty() { return None; }
        let history = (private.prev_styles.clone(), private.transition_style_refs.clone(),
            private.animation_sample_time, std::mem::take(&mut private.animation_underlying_cache),
            private.needs_animation_frame);
        let now = std::time::Instant::now();
        private.sync_transitions(now);
        let sampled = (!private.transition_states.is_empty()).then(|| {
            private.tick_animations(now);
            let layout = crate::types::animation_runtime::layout_animation_values(
                &private.animation_overrides, private);
            let root_font_px = private.root_font_px();
            let restore = crate::css::apply_animation_overrides_scoped_with_context(&mut private.root,
                &private.animation_overrides, engine.font_system.map(|fonts| unsafe { &mut *fonts }),
                [width, height], root_font_px);
            Self { restore, layout }
        });
        private.transition_states.clear();
        private.animation_overrides.clear();
        (private.prev_styles, private.transition_style_refs, private.animation_sample_time,
            private.animation_underlying_cache, private.needs_animation_frame) = history;
        sampled
    }
}

pub(crate) struct JointScrollAnchors {
    viewport: Option<super::scroll_anchor::ViewportAnchor>,
    elements: super::scroll_anchor::ElementAnchors,
}

impl JointGeometryPreparation {
    pub(crate) fn start(live: &Document, private: Document, engine: &mut LayoutEngine,
        width: f32, height: f32, wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_mode(live, private, engine, width, height, wake, false)
    }

    pub(crate) fn start_with_visible(live: &Document, private: Document, engine: &mut LayoutEngine,
        width: f32, height: f32, wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_mode(live, private, engine, width, height, wake, true)
    }

    fn start_mode(live: &Document, mut private: Document, engine: &mut LayoutEngine,
        width: f32, height: f32, wake: Option<Arc<dyn Fn() + Send + Sync>>, visible: bool,
    ) -> Option<Self> {
        if let Err(rejection) = GeometryPreparation::joint_eligibility_with_history(&private, &private,
            None, engine, width, height, has_container_rules(&private))
        {
            if crate::profile::is_enabled() {
                crate::profile::record_rejection("joint-geometry",
                    format!("{:?}#{}", rejection.reason, rejection.node_id.unwrap_or(0)));
            }
            return None;
        }
        let before = JointStage::capture(engine);
        let hover_changed = engine.stage_full_cascade_inputs(&mut private, width, height);
        engine.prepare_geometry_fonts(&mut private, true, hover_changed, false);
        let staged = JointStage::capture(engine);
        let history = JointTransitionHistory::capture(&private);
        let sampled = SampledTransitionStarts::sample(&mut private, engine, width, height);
        let source = SettlementSource::capture(&private);
        let mut job = GeometryPreparation::start_mode(&private, engine, width, height, wake,
            visible, true, false);
        if let Some(job) = &mut job { job.inputs.joint_transition_starts = true; }
        before.install(engine);
        let mut live_nodes = Vec::new();
        visit(&live.root, &mut |node| live_nodes.push(NodeInput::new(node)));
        Some(Self { private, history, sampled, job: job?, live_nodes, before, staged, ready: false,
            source, ready_generation: None })
    }

    pub(crate) fn running(&self) -> bool { self.job.running() }

    pub(crate) fn identity(&self) -> GeometryJobIdentity { self.job.identity() }

    pub(crate) fn matches_identity(&self, identity: &GeometryJobIdentity) -> bool {
        self.job.matches_identity(identity)
    }

    pub(crate) fn produces_visible_checkpoints(&self) -> bool { self.job.produces_visible_checkpoints() }

    pub(crate) fn checkpoint_finished(&self) -> bool {
        self.job.finished || self.job.cancellation.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn take_visible_snapshot(&self) -> Result<Option<VisibleGeometrySnapshot>, VisiblePrefixRejection> {
        self.job.take_visible_snapshot()
    }

    fn visible_engine_state(&self) -> [u32; 5] {
        let values = self.staged.floats;
        [values[2], values[3], values[4], values[5], values[6]]
    }

    fn validate_visible_source(
        &self, live: &Document, engine: &LayoutEngine, width: f32, height: f32,
        identities: &std::collections::HashMap<u32, u32>,
    ) -> Result<(), VisiblePrefixRejection> {
        use VisiblePrefixRejection as Reject;
        if self.job.finished { return Err(Reject::Finished); }
        if self.job.inputs.settlement.is_some() { return Err(Reject::Dependencies); }
        // Only the captured presentation values are projected. Registry/font
        // reads remain current; never install staged state in the live engine.
        if !self.live_matches(live, engine) || !self.source.matches(&self.private)
            || self.staged.floats[3] != engine.scale.to_bits()
        { return Err(Reject::Stale); }
        if GeometryPreparation::initial_eligibility_with_history(&self.private, live,
            Some(identities), engine, width, height, false, &mut |_| {}).is_err()
        { return Err(Reject::Dependencies); }
        Ok(())
    }

    fn validate_visible_live_pixels(
        &self, live: &Document, snapshot: &VisibleGeometrySnapshot,
        identities: &std::collections::HashMap<u32, u32>,
    ) -> Result<(), VisiblePrefixRejection> {
        use VisiblePrefixRejection as Reject;
        let check = |node: &WebCore| -> Result<(), VisiblePrefixRejection> {
            let id = identities.get(&node.node_id).ok_or(Reject::Mapping)?;
            let current = live.get_node(*id).filter(|node| node.node_id == *id).ok_or(Reject::Mapping)?;
            if !checkpoint_node_pixels_match(current, node) { return Err(Reject::Stale); }
            Ok(())
        };
        fn completed(node: &WebCore, check: &impl Fn(&WebCore) -> Result<(), VisiblePrefixRejection>)
            -> Result<(), VisiblePrefixRejection> {
            if !anonymous(node) { check(node)?; }
            for child in &node.children { completed(child, check)?; }
            Ok(())
        }
        for scaffold in &snapshot.scaffolds {
            check(node_at(&self.private.root, &scaffold.path).ok_or(Reject::Mapping)?)?;
        }
        for subtree in &snapshot.completed { completed(&subtree.node, &check)?; }
        Ok(())
    }

    pub(crate) fn admit_visible_snapshot(
        &mut self, live: &Document, engine: &LayoutEngine, snapshot: VisibleGeometrySnapshot,
        width: f32, height: f32,
        identities: &std::collections::HashMap<u32, u32>,
    ) -> Result<VisibleGeometrySnapshot, VisiblePrefixRejection> {
        self.validate_visible_source(live, engine, width, height, identities)?;
        self.job.validate_visible_inputs_in_context(&self.private, engine, &snapshot, width, height,
            self.visible_engine_state(), crate::types::Rect::new(live.scroll_x, live.scroll_y, width, height))?;
        self.validate_visible_live_pixels(live, &snapshot, identities)?;
        self.job.visible_prefix_admitted = true;
        let mut snapshot = snapshot;
        snapshot.scroll_height = snapshot.scroll_height.max(live.cached_scroll_height());
        snapshot.scroll_width = snapshot.scroll_width.max(live.cached_scroll_width());
        Ok(snapshot)
    }

    pub(crate) fn validate_visible_checkpoint(
        &self, live: &Document, engine: &LayoutEngine, snapshot: &VisibleGeometrySnapshot,
        width: f32, height: f32, identities: &std::collections::HashMap<u32, u32>,
    ) -> Result<(), VisiblePrefixRejection> {
        self.validate_visible_source(live, engine, width, height, identities)?;
        self.job.validate_visible_checkpoint_in_context(&self.private, engine, snapshot, width, height,
            self.visible_engine_state(), crate::types::Rect::new(live.scroll_x, live.scroll_y, width, height))?;
        self.validate_visible_live_pixels(live, snapshot, identities)
    }

    pub(crate) fn retire(&mut self) { self.job.retire(); self.ready = false; }

    pub(crate) fn live_matches(&self, live: &Document, engine: &LayoutEngine) -> bool {
        if JointStage::capture(engine) != self.before { return false; }
        let mut index = 0;
        let mut matches = true;
        visit(&live.root, &mut |node| {
            matches &= self.live_nodes.get(index).is_some_and(|input| input.matches(node));
            index += 1;
        });
        matches && index == self.live_nodes.len()
            && self.job.inputs.font_signature == font_signature(engine)
            && css_face_environment(engine).as_ref() == self.job.inputs.css_faces.as_deref()
            && *self.job.inputs.font_metrics == super::inline_layout::capture_font_metric_environment()
    }

    pub(crate) fn poll(&mut self, live: &Document, engine: &mut LayoutEngine,
        width: f32, height: f32,
    ) -> PreparationPoll {
        if !self.live_matches(live, engine) { self.retire(); return PreparationPoll::Stale; }
        if self.ready { return PreparationPoll::Applied; }
        self.staged.install(engine);
        let result = self.job.poll(&mut self.private, engine, width, height);
        self.before.install(engine);
        self.ready = matches!(result, PreparationPoll::Applied);
        if self.ready { self.ready_generation = Some(self.private.layout_generation); }
        result
    }

    pub(crate) fn snapshot(&self) -> &Document { &self.private }

    #[cfg(test)]
    pub(crate) fn snapshot_mut(&mut self) -> &mut Document { &mut self.private }

    #[cfg(test)]
    pub(crate) fn geometry_passes(&self) -> usize {
        self.job.geometry_passes.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn hold_result(&mut self) -> impl FnOnce(&mut Self) + use<> {
        let (sender, receiver) = mpsc::channel();
        let original = std::mem::replace(&mut self.job.receiver, receiver);
        move |job| { job.job.receiver = original; drop(sender); }
    }

    /// CSS authenticated authored depth, pseudo roles/sources and the exact
    /// identities that owned reconciliation will retain. No candidate clone.
    pub(crate) fn validate_publication(&self, live: &Document, engine: &LayoutEngine,
        identities: &std::collections::HashMap<u32, u32>,
    ) -> bool {
        if !self.ready || self.ready_generation != Some(self.private.layout_generation)
            || !self.source.matches(&self.private) || !self.history.matches(live)
            || [self.private.viewport_w, self.private.viewport_h, self.private.device_pixel_ratio]
                .map(f32::to_bits) != self.job.inputs.viewport
            || GeometryPreparation::joint_eligibility_with_history(&self.private, live,
                Some(identities), engine, self.job.inputs.width, self.job.inputs.height,
                has_container_rules(&self.private)).is_err() { return false; }
        true
    }

    pub(crate) fn capture_scroll(live: &Document, width: f32, height: f32) -> JointScrollAnchors {
        JointScrollAnchors {
            viewport: super::scroll_anchor::ViewportAnchor::capture(live, width, height),
            elements: super::scroll_anchor::ElementAnchors::capture(live),
        }
    }

    pub(crate) fn publish(self, live: &mut Document, engine: &mut LayoutEngine,
        width: f32, height: f32, anchors: JointScrollAnchors,
        publish_fields: fn(&mut WebCore, WebCore),
    ) {
        let mut private = self.private;
        if let Some(sampled) = &self.sampled {
            crate::css::restore_animation_overrides(&mut private.root, sampled.restore.clone());
        }
        publish_fields(&mut live.root, private.root);
        live.stylesheet = private.stylesheet;
        live.layout_generation = private.layout_generation;
        live.viewport_w = width;
        live.viewport_h = height;
        self.staged.install(engine);
        engine.geometry_root_font(live, engine.root_font_px);
        engine.complete_full_cascade_bookkeeping(live, width);
        LayoutEngine::take_style_changes(live);
        // Final admission proved these synchronizations start no animation.
        // Transitions start here from the same history the private document
        // sampled; their first sample must equal the one the geometry used.
        let now = std::time::Instant::now();
        live.sync_animations(now);
        live.sync_transitions(now);
        if let Some(sampled) = self.sampled {
            live.tick_animations(now);
            if crate::types::animation_runtime::layout_animation_values(&live.animation_overrides, live)
                != sampled.layout
            {
                crate::profile::record_rejection("joint-transition-sample", "first sample differs");
                crate::css::cascade::mark_resize_layout_subtree_dirty(&mut live.root);
            }
        }
        engine.complete_geometry(live, anchors.viewport, anchors.elements);
        live.rebuild_node_index();
    }
}

fn validate_scaffold_snapshot(live: &WebCore, snapshot: &VisibleGeometrySnapshot) -> Result<(), VisiblePrefixRejection> {
    use VisiblePrefixRejection as Reject;
    if !checkpoint_structure(live, 0, &mut std::collections::HashSet::new())
        || snapshot.scaffolds.is_empty() || snapshot.completed.is_empty() {
        return Err(Reject::Dependencies);
    }
    let band = snapshot.visible_band;
    if ![band.x, band.y, band.w, band.h].into_iter().all(f32::is_finite)
        || band.w <= 0.0 || band.h <= 0.0 || band.x < 0.0 || band.y < 0.0
    { return Err(Reject::Coverage); }
    let mut expected_path = Vec::new();
    let mut x = 0.0;
    let mut bottom = 0.0;
    let mut parent_width = f32::INFINITY;
    let mut completed = snapshot.completed.iter();
    let mut seen = std::collections::HashSet::new();
    let mut has_pending_tail = false;
    for (level, scaffold) in snapshot.scaffolds.iter().enumerate() {
        let source = node_at(live, &scaffold.path).ok_or(Reject::Mapping)?;
        if scaffold.path != expected_path || scaffold.node_id != source.node_id
            || !Arc::ptr_eq(&scaffold.style, &source.style)
            || scaffold.completed_children > source.children.len()
        { return Err(Reject::Mapping); }
        if !scaffold_style(source) { return Err(Reject::Dependencies); }
        if level > 0 && !source.style.box_.height.is_auto()
            && !fixed_extent(&source.style.box_.height).is_some_and(|height|
                scaffold.content_y + height >= band.bottom())
        { return Err(Reject::Dependencies); }
        let tail_start = scaffold.completed_children + usize::from(level + 1 < snapshot.scaffolds.len());
        let certificates: Vec<_> = source.children[tail_start.min(source.children.len())..].iter()
            .map(|child| tail_paint_certificate(child, scaffold.content_width,
                snapshot.scaffolds[0].style.font_size_px(ComputedStyle::INITIAL_FONT_SIZE_PX,
                    ComputedStyle::INITIAL_FONT_SIZE_PX))).collect();
        if tail_start > source.children.len()
            || (level + 1 < snapshot.scaffolds.len()
                && !tail_certificates_closed(&certificates, band.bottom(), band.bottom()))
        { return Err(Reject::Dependencies); }
        has_pending_tail |= tail_start < source.children.len();
        if !seen.insert(scaffold.node_id) { return Err(Reject::Mapping); }
        if scaffold.content_x != x || scaffold.content_y != bottom
            || !scaffold.content_width.is_finite() || scaffold.content_width <= 0.0
            || scaffold.content_width > parent_width || band.x < x
            || band.right() > x + scaffold.content_width
        { return Err(Reject::Coverage); }
        parent_width = scaffold.content_width;
        for index in 0..scaffold.completed_children {
            let subtree = completed.next().ok_or(Reject::Mapping)?;
            let mut path = scaffold.path.clone();
            path.push(index);
            let source_child = &source.children[index];
            if subtree.path != path {
                return Err(Reject::Mapping);
            }
            checkpoint_source_and_pixels(source_child, &subtree.node, &mut seen)?;
            if !checkpoint_complete(&subtree.node) { return Err(Reject::Incomplete); }
            if !checkpoint_subtree_ids(&subtree.node, &mut std::collections::HashSet::new()) {
                return Err(Reject::Mapping);
            }
            if !completed_placement_closed(&subtree.node) { return Err(Reject::Dependencies); }
            let rect = subtree.node.layout.margin_rect;
            if rect.x != x || rect.y != bottom || rect.right() > x + parent_width {
                return Err(Reject::Coverage);
            }
            bottom = rect.bottom();
        }
        if level + 1 == snapshot.scaffolds.len()
            && !tail_certificates_closed(&certificates, bottom, band.bottom())
        { return Err(Reject::Dependencies); }
        expected_path = scaffold.path.clone();
        expected_path.push(scaffold.completed_children);
        x = scaffold.content_x;
    }
    if completed.next().is_some() { return Err(Reject::Mapping); }
    if !has_pending_tail || band.bottom() > bottom { return Err(Reject::Coverage); }
    Ok(())
}

impl Inputs {
    fn engine_state(engine: &LayoutEngine) -> [u32; 5] {
        [engine.root_font_px, engine.scale, engine.last_cascade_vw, engine.last_cascade_vh,
            engine.last_geometry_viewport_h].map(f32::to_bits)
    }

    fn shared_font_environments(&self) -> (
        Option<Arc<crate::fonts::CssFaceEnvironment>>,
        Arc<super::inline_layout::FontMetricEnvironment>,
    ) {
        (self.css_faces.clone(), self.font_metrics.clone())
    }

    fn matches(&self, doc: &Document, engine: &LayoutEngine, width: f32, height: f32) -> bool {
        self.mismatch(doc, engine, width, height).is_none()
    }

    fn mismatch(&self, doc: &Document, engine: &LayoutEngine, width: f32, height: f32) -> Option<crate::profile::Phase> {
        self.mismatch_with_engine_state(doc, engine, width, height, Self::engine_state(engine))
    }

    fn mismatch_with_engine_state(&self, doc: &Document, engine: &LayoutEngine,
        width: f32, height: f32, engine_state: [u32; 5],
    ) -> Option<crate::profile::Phase> {
        use crate::profile::Phase::*;
        let mut index = 0;
        let mut matches = true;
        // Admission and the ordered borrowed signature check share one walk.
        // Keep visiting after a mismatch so admission guards remain unchanged.
        let mut admitted = |node: &WebCore| {
            matches = matches && self.nodes.get(index).is_some_and(|input| input.matches(node));
            index += 1;
        };
        if width != self.width || height != self.height { return Some(GeometryPrepareStaleSize); }
        if doc.layout_generation != self.generation { return Some(GeometryPrepareStaleGeneration); }
        if [doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio].map(f32::to_bits) != self.viewport {
            return Some(GeometryPrepareStaleViewport);
        }
        if engine_state != self.engine {
            return Some(GeometryPrepareStaleEngine);
        }
        if self.settlement.as_ref().is_some_and(|source| !source.matches(doc)) {
            return Some(GeometryPrepareStaleSettlement);
        }
        if self.resize_source.as_ref().is_some_and(|source|
            !source.matches(doc) || !GeometryPreparation::resize_runtime_eligible(doc, engine, width, height)) {
            return Some(GeometryPrepareStaleEligibility);
        }
        if !(if self.initial {
                !doc.style_dirty && !doc.hover_changed && !doc.native_state_dirty
                    && GeometryPreparation::eligibility_with_history(doc, doc, None, engine, width, height,
                        self.settlement.is_some(), self.joint_transition_starts, &mut admitted).is_ok()
            } else { GeometryPreparation::eligible_with(doc, engine, width, height, &mut admitted) }) {
            return Some(GeometryPrepareStaleEligibility);
        }
        if font_signature(engine) != self.font_signature { return Some(GeometryPrepareStaleFontSignature); }
        if css_face_environment(engine).as_ref() != self.css_faces.as_deref() {
            return Some(GeometryPrepareStaleFontFaces);
        }
        if &super::inline_layout::capture_font_metric_environment() != self.font_metrics.as_ref() {
            return Some(GeometryPrepareStaleFontMetrics);
        }
        (!matches || index != self.nodes.len()).then_some(GeometryPrepareStaleNodes)
    }
}

#[derive(Debug, PartialEq)]
struct MappingFailure {
    field: &'static str,
    path: Vec<usize>,
    live_id: u32,
    prepared_id: u32,
}

struct MappingPath<'a> {
    parent: Option<&'a MappingPath<'a>>,
    index: usize,
}

impl MappingPath<'_> {
    fn append(&self, out: &mut Vec<usize>) {
        if let Some(parent) = self.parent { parent.append(out); }
        out.push(self.index);
    }
}

#[derive(Default)]
struct MappingDiagnostics {
    failure: Option<MappingFailure>,
    settlement: bool,
}

impl MappingDiagnostics {
    fn reject<const TRACE: bool>(&mut self, field: &'static str,
        path: Option<&MappingPath<'_>>, suffix: &[usize], live: &WebCore, prepared: &WebCore) {
        if !TRACE || self.failure.is_some() { return; }
        let mut indices = Vec::new();
        if let Some(path) = path { path.append(&mut indices); }
        indices.extend_from_slice(suffix);
        self.failure = Some(MappingFailure { field, path: indices,
            live_id: live.node_id, prepared_id: prepared.node_id });
    }
}

fn mapping_node_failure(live: &WebCore, prepared: &WebCore, settlement: bool) -> &'static str {
    if live.node_id != prepared.node_id { "node_id" }
    else if live.tag != prepared.tag { "tag" }
    else if live.text != prepared.text { "text" }
    else if live.attributes != prepared.attributes { "attributes" }
    else if live.namespaces != prepared.namespaces { "namespaces" }
    else if prepared.shadow_root.is_some() { "shadow_root" }
    else if settlement && crate::types::is_projected_slot_subtree(prepared) { "projected_slot" }
    else if settlement { "settlement_state" }
    else { "style" }
}

fn report_geometry_unsupported(doc: &Document, reason: &'static str, failure: Option<&MappingFailure>) {
    report_geometry_unsupported_with(crate::profile::is_enabled(), doc, reason, failure,
        |phase| crate::profile::record_count(phase, 1),
        |value| eprintln!("[profile] geometry-unsupported {value}"));
}

fn report_geometry_unsupported_with(enabled: bool, doc: &Document, reason: &'static str,
    failure: Option<&MappingFailure>, mut count: impl FnMut(crate::profile::Phase),
    emit: impl FnOnce(serde_json::Value)) {
    if !enabled { return; }
    use crate::profile::Phase::*;
    count(GeometryPrepareUnsupported);
    count(match reason {
        "disconnected" => GeometryPrepareUnsupportedDisconnected,
        "unexpected_kind" => GeometryPrepareUnsupportedKind,
        "settlement_generation" => GeometryPrepareUnsupportedSettlement,
        "mapping" => GeometryPrepareUnsupportedMapping,
        _ => unreachable!("geometry unsupported reason"),
    });
    emit(serde_json::json!({
        "url":doc.base_url, "generation":doc.layout_generation, "reason":reason,
        "mapping":failure.map(|failure| serde_json::json!({"field":failure.field,
            "logical_path":failure.path, "live_id":failure.live_id, "prepared_id":failure.prepared_id})),
    }));
}

fn mappable_node(live: &WebCore, prepared: &WebCore) -> bool {
    if live.node_id != prepared.node_id || live.tag != prepared.tag
        || live.text != prepared.text || live.attributes != prepared.attributes
        || live.namespaces != prepared.namespaces
        || prepared.shadow_root.is_some()
    { return false; }
    if !Arc::ptr_eq(&live.style, &prepared.style) && live.style != prepared.style {
        let mut style = prepared.style.as_ref().clone();
        style.box_.display = live.style.box_.display;
        if style != *live.style || !matches!(prepared.style.box_.display,
            Display::Block | Display::Flex | Display::Grid | Display::Table)
        { return false; }
    }
    true
}

fn mappable(live: &WebCore, prepared: &WebCore) -> bool {
    mapping_walk::<false, false>(live, prepared, mappable_node, None, &mut MappingDiagnostics::default())
}

pub(crate) fn anonymous(node: &WebCore) -> bool {
    node.node_id == 0 && matches!(node.tag.as_str(), "anonymous-block" | "anonymous-table"
        | "anonymous-table-row" | "anonymous-table-cell")
}

fn authored_children(node: &WebCore) -> Vec<&WebCore> {
    fn append<'a>(node: &'a WebCore, children: &mut Vec<&'a WebCore>) {
        if anonymous(node) {
            for child in &node.children { append(child, children); }
        } else { children.push(node); }
    }
    let mut children = Vec::new();
    for child in &node.children { append(child, &mut children); }
    #[cfg(test)]
    if !children.is_empty() { AUTHORED_CHILD_BUFFERS.with(|count| count.set(count.get() + 1)); }
    children
}

fn authored_mappable(live: &WebCore, prepared: &WebCore) -> bool {
    authored_mappable_with(live, prepared, mappable_node)
}

pub(crate) struct AuthoredCursor<'a, const SKIP_GENERATED: bool = false> {
    frames: [(&'a [WebCore], usize); 256],
    len: usize,
}

#[cfg(test)]
pub(crate) fn authored_cursor_node_steps(reset: bool) -> usize {
    AUTHORED_CURSOR_NODE_STEPS.with(|count| if reset { count.replace(0) } else { count.get() })
}

impl<'a, const SKIP_GENERATED: bool> AuthoredCursor<'a, SKIP_GENERATED> {
    pub(crate) fn new(node: &'a WebCore) -> Self {
        let mut cursor = Self { frames: [(&[], 0); 256], len: 1 };
        cursor.frames[0] = (&node.children, 0);
        cursor
    }

    pub(crate) fn next(&mut self) -> Result<Option<(&'a WebCore, usize)>, ()> {
        while self.len != 0 {
            let (siblings, depth) = self.frames[self.len - 1];
            let Some((node, remaining)) = siblings.split_first() else {
                self.len -= 1;
                continue;
            };
            #[cfg(test)]
            AUTHORED_CURSOR_NODE_STEPS.with(|count| count.set(count.get() + 1));
            self.frames[self.len - 1].0 = remaining;
            if SKIP_GENERATED && matches!(node.tag.as_str(), "::before" | "::after" | "::marker") {
                continue;
            }
            let wrapper = anonymous(node);
            if !node.children.is_empty() {
                if self.len == self.frames.len() { return Err(()); }
                self.frames[self.len] = (&node.children, depth + usize::from(!wrapper));
                self.len += 1;
            }
            if !wrapper { return Ok(Some((node, depth))); }
        }
        Ok(None)
    }

    /// Logical direct children through formatting wrappers, without scanning
    /// each child's descendants again when an owner ledger recurses separately.
    pub(crate) fn next_child(&mut self) -> Result<Option<&'a WebCore>, ()> {
        let Some((node, depth)) = self.next()? else { return Ok(None); };
        if depth != 0 { return Err(()); }
        if !node.children.is_empty() { self.len -= 1; }
        Ok(Some(node))
    }
}

pub(crate) fn flatten_authored_owned(node: WebCore, out: &mut std::collections::VecDeque<WebCore>) {
    if anonymous(&node) {
        for child in node.children { flatten_authored_owned(child, out); }
    } else { out.push_back(node); }
}

fn authored_mappable_with(live: &WebCore, prepared: &WebCore,
    node_matches: fn(&WebCore, &WebCore) -> bool,
) -> bool {
    mapping_walk::<true, false>(live, prepared, node_matches, None, &mut MappingDiagnostics::default())
}

fn mapping_walk<const AUTHORED: bool, const TRACE: bool>(live: &WebCore, prepared: &WebCore,
    node_matches: fn(&WebCore, &WebCore) -> bool, path: Option<&MappingPath<'_>>,
    diagnostics: &mut MappingDiagnostics) -> bool {
    if !node_matches(live, prepared) {
        if TRACE { diagnostics.reject::<true>(mapping_node_failure(live, prepared, diagnostics.settlement), path, &[], live, prepared); }
        return false;
    }
    if !AUTHORED || (!live.children.iter().any(anonymous) && !prepared.children.iter().any(anonymous)) {
        if live.children.len() != prepared.children.len() {
            diagnostics.reject::<TRACE>("child_count", path, &[], live, prepared);
            return false;
        }
        return live.children.iter().zip(&prepared.children).enumerate().all(|(index, (live, prepared))| {
            let child_path = MappingPath { parent: path, index };
            mapping_walk::<AUTHORED, TRACE>(live, prepared, node_matches,
                TRACE.then_some(&child_path), diagnostics)
        });
    }
    authored_mappable_wrapped_trace::<TRACE>(live, prepared, node_matches, path, diagnostics)
}

// Keep fixed cursor storage out of every no-wrapper recursive stack frame.
#[inline(never)]
fn authored_mappable_wrapped_trace<const TRACE: bool>(live: &WebCore, prepared: &WebCore,
    node_matches: fn(&WebCore, &WebCore) -> bool, path: Option<&MappingPath<'_>>,
    diagnostics: &mut MappingDiagnostics) -> bool {
    let mut live_cursor = AuthoredCursor::<false>::new(live);
    let mut prepared_cursor = AuthoredCursor::<false>::new(prepared);
    let mut indices = TRACE.then_some([0usize; 256]);
    let mut previous_depth = None;
    loop {
        match (live_cursor.next(), prepared_cursor.next()) {
            (Ok(Some((live, live_depth))), Ok(Some((prepared, prepared_depth)))) => {
                if let Some(indices) = indices.as_mut() {
                    if previous_depth.is_some_and(|previous| live_depth <= previous) { indices[live_depth] += 1; }
                    else { indices[live_depth] = 0; }
                    previous_depth = Some(live_depth);
                }
                // Ordered authored depth authenticates parent boundaries even
                // when the two snapshots have different formatting wrappers.
                if live_depth != prepared_depth || !node_matches(live, prepared) {
                    if TRACE {
                        let field = if live_depth != prepared_depth { "authored_depth" }
                            else { mapping_node_failure(live, prepared, diagnostics.settlement) };
                        diagnostics.reject::<true>(field, path, &indices.as_ref().unwrap()[..=live_depth], live, prepared);
                    }
                    return false;
                }
            }
            (Ok(None), Ok(None)) => return true,
            (Err(()), _) | (_, Err(())) => {
                // Worker output can exceed the admitted input's physical depth.
                // Preserve the old proof for oversized wrapper stacks.
                return authored_mappable_allocating_trace::<TRACE>(live, prepared, node_matches, path, diagnostics);
            }
            _ => {
                diagnostics.reject::<TRACE>("authored_child_count", path, &[], live, prepared);
                return false;
            }
        }
    }
}

#[cfg(test)]
fn authored_mappable_allocating(live: &WebCore, prepared: &WebCore,
    node_matches: fn(&WebCore, &WebCore) -> bool,
) -> bool {
    authored_mappable_allocating_trace::<false>(live, prepared, node_matches, None, &mut MappingDiagnostics::default())
}

fn authored_mappable_allocating_trace<const TRACE: bool>(live: &WebCore, prepared: &WebCore,
    node_matches: fn(&WebCore, &WebCore) -> bool, path: Option<&MappingPath<'_>>,
    diagnostics: &mut MappingDiagnostics) -> bool {
    if !node_matches(live, prepared) {
        if TRACE { diagnostics.reject::<true>(mapping_node_failure(live, prepared, diagnostics.settlement), path, &[], live, prepared); }
        return false;
    }
    let owner = (live, prepared);
    let live = authored_children(live);
    let prepared = authored_children(prepared);
    if live.len() != prepared.len() {
        diagnostics.reject::<TRACE>("authored_child_count", path, &[], owner.0, owner.1);
        return false;
    }
    live.into_iter().zip(prepared).enumerate().all(|(index, (live, prepared))| {
        let child_path = MappingPath { parent:path, index };
        authored_mappable_allocating_trace::<TRACE>(live, prepared, node_matches, TRACE.then_some(&child_path), diagnostics)
    })
}

fn settlement_mappable_node(live: &WebCore, prepared: &WebCore) -> bool {
    live.node_id == prepared.node_id && live.tag == prepared.tag
        && live.text == prepared.text && live.attributes == prepared.attributes
        && live.namespaces == prepared.namespaces
        && prepared.shadow_root.is_none()
        && !crate::types::is_projected_slot_subtree(prepared)
        && SettlementNodeState::capture(live) == SettlementNodeState::capture(prepared)
}

/// Move live authored nodes, not the cloned worker payload, into new fragments.
/// Flattening is local to each authored parent, so order and ancestry are proved
/// before any mutation and duplicate text/zero-ID nodes cannot cross parents.
fn commit_authored(live: &mut WebCore, prepared: &mut WebCore) -> bool {
    commit_authored_mode(live, prepared, false)
}

fn commit_authored_mode(live: &mut WebCore, prepared: &mut WebCore, settlement: bool) -> bool {
    if settlement { live.matched_rules = std::mem::take(&mut prepared.matched_rules); }
    // Unchanged topology keeps live node addresses and child storage intact.
    // Descendants can still introduce wrappers and take the reconstruction path.
    if !live.children.iter().any(anonymous) && !prepared.children.iter().any(anonymous) {
        debug_assert_eq!(live.children.len(), prepared.children.len());
        commit_node(live, prepared);
        let mut rebuilt = false;
        for (live, prepared) in live.children.iter_mut().zip(&mut prepared.children) {
            rebuilt |= commit_authored_mode(live, prepared, settlement);
        }
        return rebuilt;
    }
    #[cfg(test)]
    AUTHORED_COMMIT_REBUILDS.with(|count| count.set(count.get() + 1));
    fn rebuild(mut node: WebCore, live: &mut std::collections::VecDeque<WebCore>, settlement: bool) -> WebCore {
        if anonymous(&node) {
            node.children = std::mem::take(&mut node.children).into_iter()
                .map(|child| rebuild(child, live, settlement)).collect();
            node
        } else {
            let mut authored = live.pop_front().expect("validated authored mapping");
            commit_authored_mode(&mut authored, &mut node, settlement);
            authored
        }
    }
    let mut authored = std::collections::VecDeque::new();
    for child in std::mem::take(&mut live.children) { flatten_authored_owned(child, &mut authored); }
    let children = std::mem::take(&mut prepared.children).into_iter()
        .map(|child| rebuild(child, &mut authored, settlement)).collect();
    debug_assert!(authored.is_empty());
    commit(live, prepared);
    live.children = children;
    true
}

fn commit(live: &mut WebCore, prepared: &mut WebCore) {
    commit_node(live, prepared);
    for (live, prepared) in live.children.iter_mut().zip(&mut prepared.children) {
        commit(live, prepared);
    }
}

pub(crate) fn commit_node(live: &mut WebCore, prepared: &mut WebCore) {
    let scroll = (live.layout.scroll_left, live.layout.scroll_top);
    let paint_dirty = live.layout.paint_dirty;
    live.layout = std::mem::take(&mut prepared.layout);
    live.layout.scroll_left = scroll.0;
    live.layout.scroll_top = scroll.1;
    live.layout.paint_dirty |= paint_dirty;
    if !Arc::ptr_eq(&live.style, &prepared.style) && live.style != prepared.style {
        live.style = prepared.style.clone();
    }
    live.has_dirty_descendant = prepared.has_dirty_descendant;
    live.has_dirty_layout_descendant = prepared.has_dirty_layout_descendant;
}

#[cfg(test)]
mod content_image_lane_tests {
    use super::*;

    #[test]
    fn joint_stage_preserves_validated_style_viewport_height() {
        let mut engine = LayoutEngine::new();
        engine.last_cascade_vw = 800.0;
        engine.last_cascade_vh = 600.0;
        let stage = JointStage::capture(&engine);
        engine.last_cascade_vh = 400.0;
        assert!(JointStage::capture(&engine) != stage);
        stage.install(&mut engine);
        assert_eq!(engine.last_cascade_vh, 600.0);
        assert!(JointStage::capture(&engine) == stage);
    }

    #[test]
    fn content_image_lane_geometry_inputs_reject_resource_changes() {
        let mut node = WebCore::new("div");
        crate::css::apply_property(Arc::make_mut(&mut node.style), "content", "url(image.png)");
        crate::types::reconcile_content_image(&mut node, "https://example.test/");
        let input = NodeInput::new(&node);
        assert!(input.matches(&node));
        let mut changed = node.clone();
        changed.content_image.as_mut().unwrap().image_width = 20;
        assert!(!input.matches(&changed));
        assert!(!checkpoint_node_pixels_match(&node, &changed));
        let mut changed = node.clone();
        changed.content_image.as_mut().unwrap().set_decoded(crate::html::DecodedImage::Raster(Arc::new(vec![255; 4]), 1, 1));
        assert!(!input.matches(&changed));
        assert!(!checkpoint_node_pixels_match(&node, &changed));
    }

    #[test]
    fn content_image_lane_geometry_commit_preserves_newer_owner_payload() {
        let mut live = WebCore::new("div");
        crate::css::apply_property(Arc::make_mut(&mut live.style), "content", "url(image.png)");
        crate::types::reconcile_content_image(&mut live, "https://example.test/");
        let mut prepared = live.clone();
        let pixels = Arc::new(vec![255; 4]);
        live.content_image.as_mut().unwrap().set_decoded(crate::html::DecodedImage::Raster(pixels.clone(), 1, 1));
        commit_node(&mut live, &mut prepared);
        assert!(Arc::ptr_eq(live.content_image.as_ref().unwrap().image_data.as_ref().unwrap(), &pixels));
    }

    #[test]
    fn content_image_lane_same_natural_preview_and_animation_keep_geometry_admissible() {
        let mut live = WebCore::new("div");
        crate::css::apply_property(Arc::make_mut(&mut live.style), "content", "url(image.png)");
        crate::types::reconcile_content_image(&mut live, "https://example.test/");
        let image = live.content_image.as_mut().unwrap();
        image.image_width = 20; image.image_height = 10;
        let input = NodeInput::new(&live);
        let mut prepared = live.clone();
        let preview = Arc::new(vec![127; 800]);
        live.content_image.as_mut().unwrap().set_decoded(crate::html::DecodedImage::Raster(preview, 20, 10));
        assert!(input.matches(&live), "pending metadata -> same-natural preview");
        let current = Arc::new(vec![255; 800]);
        let image = live.content_image.as_mut().unwrap();
        image.image_data = Some(current.clone());
        image.image_data_width = 10; image.image_data_height = 5;
        image.animated_image_frame = 1; image.animated_image_last_tick = Some(std::time::Instant::now());
        assert!(input.matches(&live), "raster resolution/frame/tick do not change natural geometry");
        commit_node(&mut live, &mut prepared);
        assert!(Arc::ptr_eq(live.content_image.as_ref().unwrap().image_data.as_ref().unwrap(), &current));
        live.content_image.as_mut().unwrap().image_width = 21;
        assert!(!input.matches(&live), "new natural size invalidates geometry");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    fn unsupported_mapping_fixture() -> WebCore {
        let mut root = WebCore::new("main");
        root.node_id = 1;
        let mut owner = WebCore::new("section");
        owner.node_id = 2;
        for id in [3, 4] {
            let mut text = WebCore::new("#text");
            text.node_id = id;
            text.text = format!("text-{id}");
            owner.children.push(text);
        }
        root.children.push(owner);
        root
    }

    #[test]
    fn geometry_unsupported_mapping_first_field_logical_path_through_wrappers() {
        let live = unsupported_mapping_fixture();
        let mut prepared = live.clone();
        prepared.children[0].children[0].text = "first mismatch".into();
        prepared.children[0].children[1].node_id = 99;
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.node_id = 0;
        wrapper.children = std::mem::take(&mut prepared.children);
        prepared.children.push(wrapper);
        let mut diagnostic = MappingDiagnostics::default();
        assert!(!mapping_walk::<true, true>(&live, &prepared, mappable_node, None, &mut diagnostic));
        assert_eq!(diagnostic.failure, Some(MappingFailure { field:"text", path:vec![0, 0], live_id:3, prepared_id:3 }));
        assert!(!authored_mappable(&live, &prepared));
        let mut prepared = live.clone();
        prepared.children[0].children[0].node_id = 100;
        prepared.children[0].children[0].tag = "different".into();
        prepared.children[0].children[0].text.clear();
        let mut diagnostic = MappingDiagnostics::default();
        assert!(!mapping_walk::<true, true>(&live, &prepared, mappable_node, None, &mut diagnostic));
        assert_eq!(diagnostic.failure.unwrap(), MappingFailure { field:"node_id", path:vec![0, 0], live_id:3, prepared_id:100 });
    }

    #[test]
    fn geometry_unsupported_mapping_same_predicates_walk_counts_and_disabled_capture() {
        thread_local! { static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
        fn matches(live: &WebCore, prepared: &WebCore) -> bool {
            CHECKS.with(|checks| checks.set(checks.get() + 1));
            mappable_node(live, prepared)
        }
        let live = unsupported_mapping_fixture();
        for mutation in 0..6 {
            let mut prepared = live.clone();
            match mutation {
                0 => {},
                1 => prepared.children[0].children[0].text.clear(),
                2 => { prepared.children[0].children[0].attributes.insert("class", "changed"); },
                3 => { prepared.children[0].children.pop(); },
                4 => Arc::make_mut(&mut prepared.children[0].style).box_.width = crate::types::CssLength::Px(99.0),
                _ => {
                    let child = prepared.children[0].children.remove(0);
                    prepared.children.push(child);
                },
            }
            for wrapped in [false, true] {
                let mut candidate = prepared.clone();
                if wrapped {
                    let mut wrapper = WebCore::new("anonymous-block");
                    wrapper.node_id = 0;
                    wrapper.children = std::mem::take(&mut candidate.children);
                    candidate.children.push(wrapper);
                }
                CHECKS.with(|checks| checks.set(0));
                let mut disabled = MappingDiagnostics::default();
                let expected = mapping_walk::<true, false>(&live, &candidate, matches, None, &mut disabled);
                let visits = CHECKS.with(|checks| checks.get());
                assert!(disabled.failure.is_none(), "disabled mismatch must allocate/capture no diagnostic");
                CHECKS.with(|checks| checks.set(0));
                let mut enabled = MappingDiagnostics::default();
                let actual = mapping_walk::<true, true>(&live, &candidate, matches, None, &mut enabled);
                assert_eq!(actual, expected);
                assert_eq!(CHECKS.with(|checks| checks.get()), visits, "no second mapping walk");
                assert_eq!(enabled.failure.is_some(), !actual);
                assert_eq!(actual, authored_mappable_allocating(&live, &candidate, mappable_node));
            }
        }
    }

    #[test]
    fn geometry_unsupported_mapping_style_exception_and_settlement_reason_unchanged() {
        let mut live = unsupported_mapping_fixture();
        Arc::make_mut(&mut live.children[0].style).box_.display = Display::InlineBlock;
        let mut prepared = live.clone();
        Arc::make_mut(&mut prepared.children[0].style).box_.display = Display::Block;
        let mut diagnostic = MappingDiagnostics::default();
        assert!(mapping_walk::<true, true>(&live, &prepared, mappable_node, None, &mut diagnostic));
        assert!(diagnostic.failure.is_none());
        Arc::make_mut(&mut prepared.children[0].style).box_.width = crate::types::CssLength::Px(99.0);
        assert!(!mapping_walk::<true, true>(&live, &prepared, mappable_node, None, &mut diagnostic));
        assert_eq!(diagnostic.failure.unwrap().field, "style");
        let mut prepared = live.clone();
        prepared.children[0].autofilled = !prepared.children[0].autofilled;
        let mut diagnostic = MappingDiagnostics { settlement:true, ..Default::default() };
        let expected = authored_mappable_with(&live, &prepared, settlement_mappable_node);
        assert!(!expected, "settlement state fixture must actually be rejected");
        assert_eq!(mapping_walk::<true, true>(&live, &prepared, settlement_mappable_node, None, &mut diagnostic), expected);
        assert_eq!(diagnostic.failure.unwrap().field, "settlement_state");
    }

    #[test]
    fn geometry_unsupported_reporting_reasons_structured_and_disabled_quiet() {
        use crate::profile::Phase::*;
        let (doc, _) = initial_fixture("<div>Diagnostic owner</div>", 320.0);
        report_geometry_unsupported_with(false, &doc, "mapping", None,
            |_| panic!("disabled diagnostics must not count"),
            |_| panic!("disabled diagnostics must not format/emit"));
        let failure = MappingFailure { field:"text", path:vec![0, 1], live_id:7, prepared_id:7 };
        for (reason, phase) in [("disconnected", GeometryPrepareUnsupportedDisconnected),
            ("unexpected_kind", GeometryPrepareUnsupportedKind),
            ("settlement_generation", GeometryPrepareUnsupportedSettlement),
            ("mapping", GeometryPrepareUnsupportedMapping)] {
            let mut counts = Vec::new();
            let mut output = None;
            report_geometry_unsupported_with(true, &doc, reason, Some(&failure),
                |phase| counts.push(phase), |value| output = Some(value));
            assert_eq!(counts, [GeometryPrepareUnsupported, phase]);
            let value = output.unwrap();
            assert_eq!(value["reason"], reason);
            assert_eq!(value["mapping"]["field"], "text");
            assert_eq!(value["mapping"]["logical_path"], serde_json::json!([0, 1]));
            assert_eq!(value["mapping"]["live_id"], 7);
        }
    }

    #[test]
    fn initial_container_settlement_publication_moves_rule_buffers_without_cloning() {
        fn rule(selector: &str) -> crate::types::MatchedRule {
            crate::types::MatchedRule {
                selector: selector.into(),
                declarations: vec![("width".into(), "80px".into())],
                specificity: 10, source: "fixture.css".into(),
                layer: "theme".into(), layer_rank: 2,
            }
        }
        for wrapper in [false, true] {
            let mut live = WebCore::new("div");
            live.node_id = 6;
            let mut child = WebCore::new("span");
            child.node_id = 7;
            live.children.push(child);
            let mut prepared = live.clone();
            prepared.matched_rules = vec![rule(".panel")];
            prepared.children[0].matched_rules = vec![rule(".leaf")];
            let root_rules = prepared.matched_rules.as_ptr();
            let root_declarations = prepared.matched_rules[0].declarations.as_ptr();
            let child_rules = prepared.children[0].matched_rules.as_ptr();
            let child_declarations = prepared.children[0].matched_rules[0].declarations.as_ptr();
            if wrapper {
                let mut fragment = WebCore::new("anonymous-block");
                fragment.node_id = 0;
                fragment.children = std::mem::take(&mut prepared.children);
                prepared.children.push(fragment);
            }
            assert!(authored_mappable_with(&live, &prepared, settlement_mappable_node));
            assert_eq!(commit_authored_mode(&mut live, &mut prepared, true), wrapper);
            assert!(prepared.matched_rules.is_empty());
            assert_eq!(live.matched_rules.as_ptr(), root_rules);
            assert_eq!(live.matched_rules[0].declarations.as_ptr(), root_declarations);
            let child = if wrapper { &live.children[0].children[0] } else { &live.children[0] };
            assert_eq!(child.node_id, 7);
            assert_eq!(child.matched_rules.as_ptr(), child_rules);
            assert_eq!(child.matched_rules[0].declarations.as_ptr(), child_declarations);
            assert_eq!(child.matched_rules[0].selector, ".leaf");
        }
    }

    #[test]
    fn initial_container_settlement_mapping_keeps_geometry_only_style_proof_strict() {
        let (live, _) = fixture();
        let mut prepared = live.clone_for_geometry();
        Arc::make_mut(&mut prepared.root.style).box_.width = crate::types::CssLength::Px(37.0);
        assert!(!authored_mappable(&live.root, &prepared.root));
        assert!(authored_mappable_with(&live.root, &prepared.root, settlement_mappable_node));
        prepared.root.text.push_str("changed source");
        assert!(!authored_mappable_with(&live.root, &prepared.root, settlement_mappable_node));
    }

    #[test]
    fn initial_container_settlement_mapping_rejects_generated_and_native_source_changes() {
        let (live, _) = fixture();
        for mutation in 0..4 {
            let mut prepared = live.clone_for_geometry();
            match mutation {
                0 => { prepared.root.children.push(WebCore::new("::before")); }
                1 => { prepared.root.autofilled = !live.root.autofilled; }
                2 => { prepared.root.attributes.insert("data-new", "changed"); }
                _ => { prepared.root.node_id = live.root.node_id.wrapping_add(1); }
            }
            assert!(!authored_mappable_with(&live.root, &prepared.root, settlement_mappable_node),
                "mutation {mutation}");
        }
    }

    #[test]
    fn checkpoint_canvas_metadata_keeps_real_effects_and_link_targets_rejected() {
        let mut node = WebCore::new("html");
        let style = Arc::make_mut(&mut node.style);
        style.box_.display = Display::Block;
        style.font.font_size = crate::types::CssLength::Px(16.0);
        style.relative_font_weight_base = Some(crate::types::FontWeight::Normal);
        style.border.border_top_width = crate::types::CssLength::Px(3.0);
        style.visited_style = Some(Box::new(ComputedStyle::default()));
        style.rare_mut().background_image_count = 1;
        style.rare_mut().background_list_lengths = [1, 1, 1, 1, 1, 1, 1, 0];
        assert!(checkpoint_style(&node));
        Arc::make_mut(&mut node.style).href = "https://example.test/".into();
        assert!(!checkpoint_style(&node));
        Arc::make_mut(&mut node.style).href.clear();
        Arc::make_mut(&mut node.style).border.border_top_style = crate::types::BorderStyle::Solid;
        assert!(!checkpoint_style(&node));
        Arc::make_mut(&mut node.style).border.border_top_style = crate::types::BorderStyle::None;
        Arc::make_mut(&mut node.style).rare_mut().background_image_count = 2;
        assert!(!checkpoint_style(&node));
    }
    pub(crate) fn checkpoint_admission_trace(root: &WebCore) -> String {
        let mut trace = String::new();
        visit(root, &mut |node| {
            use std::fmt::Write;
            let _ = writeln!(trace, "{} id={} display={:?} scaffold={} complete={} placement={} rect={:?}",
                node.tag, node.node_id, node.used_display(), scaffold_style(node),
                checkpoint_complete(node), completed_placement_closed(node), node.layout.margin_rect);
            if matches!(node.tag.as_str(), "html" | "body") && !scaffold_style(node) {
                // Only the fields that differ from the initial style.
                let actual = format!("{:?}", node.style);
                let initial = format!("{:?}", crate::types::ComputedStyle::default());
                let fields = |text: &str| text.split(", ").map(str::to_owned).collect::<Vec<_>>();
                let initial = fields(&initial);
                let differing: Vec<String> = fields(&actual).into_iter()
                    .filter(|field| !initial.contains(field)).collect();
                let _ = writeln!(trace, "rejected style, non-initial fields: {differing:?}");
            }
        });
        trace
    }
    #[test]
    fn checkpoint_authored_zero_edges_are_admitted_but_nonzero_edges_are_not() {
        let mut node = WebCore::new("body");
        let style = Arc::make_mut(&mut node.style);
        style.box_.display = Display::Block;
        style.font.font_size = crate::types::CssLength::Px(16.0);
        crate::css::apply_property(style, "margin", "0");
        crate::css::apply_property(style, "padding", "0px");
        assert!(checkpoint_style(&node));
        Arc::make_mut(&mut node.style).spacing.margin_top = crate::types::CssLength::Px(1.0);
        assert!(!checkpoint_style(&node));
        Arc::make_mut(&mut node.style).spacing.margin_top = crate::types::CssLength::Zero;
        Arc::make_mut(&mut node.style).spacing.padding_left = crate::types::CssLength::Px(1.0);
        assert!(!checkpoint_style(&node));
    }
    #[test]
    fn checkpoint_hidden_subtree_requires_zero_finite_boxes_not_descendant_layout() {
        let mut hidden = WebCore::new("head");
        Arc::make_mut(&mut hidden.style).box_.display = Display::None;
        let mut child = WebCore::new("style");
        child.text = "body { color: red }".into();
        child.layout.layout_dirty = true;
        child.layout.intrinsic_dirty = true;
        hidden.children.push(child);
        hidden.has_dirty_layout_descendant = true;
        assert!(checkpoint_complete(&hidden));
        hidden.layout.border_rect.w = 1.0;
        assert!(!checkpoint_complete(&hidden));
        hidden.layout.border_rect.w = 0.0;
        hidden.layout.margin_rect.x = f32::NAN;
        assert!(!checkpoint_complete(&hidden));
        hidden.layout.margin_rect.x = 0.0;
        Arc::make_mut(&mut hidden.style).box_.display = Display::Block;
        assert!(!checkpoint_complete(&hidden), "visible descendants still need completion");
    }
    use super::*;
    use crate::types::{CssLength, ImageDimensionHints};
    use std::time::{Duration, Instant};

    #[test]
    fn geometry_font_setup_diagnostics_disabled_skips_clocks_and_allocating_sink() {
        let clocks = std::cell::Cell::new(0);
        let allocations = std::cell::Cell::new(0);
        for source in ["owner-db-clone", "worker-construct", "environment-install"] {
            let sample = font_setup_started_with(None, || {
                clocks.set(clocks.get() + 1);
                Instant::now()
            });
            assert!(sample.is_none());
            record_font_setup_with(sample, source, |started| {
                clocks.set(clocks.get() + 1);
                started.elapsed()
            }, |_, kind, label, source, _, _| {
                allocations.set(allocations.get() + 1);
                std::hint::black_box(format!("{kind}:{label}:{source}"));
            });
        }
        assert_eq!(clocks.get(), 0);
        assert_eq!(allocations.get(), 0);
        // Exercise the actual disabled wrapper as well; None must not reach
        // the global resource collector or initialize its storage.
        record_font_setup(None, "worker-construct");
    }

    #[test]
    fn geometry_font_setup_diagnostics_enabled_static_stages_preserve_source_epoch() {
        let started = Instant::now();
        let originating_epoch = 7;
        let mut events = Vec::new();
        for source in ["owner-db-clone", "worker-construct", "environment-install"] {
            let sample = font_setup_started_with(Some(originating_epoch), || started);
            // Completion may occur after a reset; no finish-time epoch lookup
            // may reattribute this old worker's samples to the newer request.
            let completion_epoch = 8;
            record_font_setup_with(sample, source, |captured| {
                assert_eq!(captured, started);
                Duration::from_millis(3)
            }, |epoch, kind, label, source, bytes, duration| {
                assert_ne!(epoch, completion_epoch);
                let expected = match source {
                    "owner-db-clone" => crate::profile::Phase::GeometryPrepareFontOwnerDbClone,
                    "worker-construct" => crate::profile::Phase::GeometryPrepareFontWorkerConstruct,
                    "environment-install" => crate::profile::Phase::GeometryPrepareFontEnvironmentInstall,
                    _ => unreachable!(),
                };
                assert_eq!(font_setup_phase(source) as usize, expected as usize);
                events.push((epoch, kind, label, source, bytes, duration));
            });
        }
        assert_eq!(events, vec![
            (7, "geometry-font-setup", "", "owner-db-clone", 0, Duration::from_millis(3)),
            (7, "geometry-font-setup", "", "worker-construct", 0, Duration::from_millis(3)),
            (7, "geometry-font-setup", "", "environment-install", 0, Duration::from_millis(3)),
        ]);
    }

    #[test]
    fn authored_mapping_borrowed_cursor_matches_allocating_oracle_without_buffers() {
        let mut live = WebCore::new("div");
        live.node_id = 1;
        for id in 2..=5 {
            let mut node = WebCore::new(if id == 5 { "#text" } else { "span" });
            node.node_id = id;
            node.text = format!("node{id}");
            live.children.push(node);
        }
        let mut prepared = live.clone();
        for tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            let mut wrapper = WebCore::new(tag);
            wrapper.node_id = 0;
            wrapper.children = std::mem::take(&mut prepared.children);
            prepared.children.push(wrapper);
        }
        let mut variants = vec![prepared.clone()];
        let mut changed = prepared.clone();
        let mut leaf = &mut changed;
        for _ in 0..4 { leaf = &mut leaf.children[0]; }
        leaf.children.swap(0, 1);
        variants.push(changed);
        let mut changed = prepared.clone();
        let mut leaf = &mut changed;
        for _ in 0..4 { leaf = &mut leaf.children[0]; }
        let last = leaf.children.pop().unwrap();
        leaf.children[0].children.push(last);
        variants.push(changed);
        let mut changed = prepared.clone();
        changed.children[0].node_id = 17;
        variants.push(changed);
        let mut changed = prepared.clone();
        changed.children[0].tag = "::before".into();
        variants.push(changed);
        for (case, prepared) in variants.iter().enumerate() {
            for matches in [mappable_node as fn(&WebCore, &WebCore) -> bool, settlement_mappable_node] {
                let expected = authored_mappable_allocating(&live, prepared, matches);
                AUTHORED_CHILD_BUFFERS.with(|count| count.set(0));
                assert_eq!(authored_mappable_with(&live, prepared, matches), expected, "case {case}");
                assert_eq!(AUTHORED_CHILD_BUFFERS.with(|count| count.get()), 0, "case {case}");
                assert_eq!(expected, case == 0, "strict topology case {case}");
            }
        }
    }

    #[test]
    fn authored_mapping_borrowed_cursor_preserves_oversized_output_fallback() {
        let mut live = WebCore::new("div");
        live.node_id = 1;
        let mut leaf = WebCore::new("span");
        leaf.node_id = 2;
        live.children.push(leaf);
        let mut prepared = live.clone();
        for _ in 0..257 {
            let mut wrapper = WebCore::new("anonymous-block");
            wrapper.node_id = 0;
            wrapper.children = std::mem::take(&mut prepared.children);
            prepared.children.push(wrapper);
        }
        assert!(authored_mappable_allocating(&live, &prepared, mappable_node));
        assert!(authored_mappable(&live, &prepared));
        assert!(authored_mappable_with(&live, &prepared, settlement_mappable_node));
    }

    #[test]
    fn authored_mapping_borrowed_cursor_deep_admitted_prefix_uses_normal_worker_stack() {
        std::thread::spawn(|| {
            let mut live = WebCore::new("span");
            live.node_id = 251;
            let mut prepared = WebCore::new("span");
            prepared.node_id = 251;
            prepared.style = live.style.clone();
            for id in (1..=248).rev() {
                let mut parent = WebCore::new("div");
                parent.node_id = id;
                let mut prepared_parent = WebCore::new("div");
                prepared_parent.node_id = id;
                prepared_parent.style = parent.style.clone();
                parent.children.push(live);
                prepared_parent.children.push(prepared);
                live = parent;
                prepared = prepared_parent;
            }
            let (mut doc, engine) = initial_fixture("<div></div>", 320.0);
            doc.root = live;
            eprintln!("deep authored mapping: admission (iteratively built, no recursive clones)");
            assert!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).is_ok());
            let mut parent = &mut prepared;
            for _ in 1..248 { parent = &mut parent.children[0]; }
            let mut wrapper = WebCore::new("anonymous-block");
            wrapper.node_id = 0;
            wrapper.children = std::mem::take(&mut parent.children);
            parent.children.push(wrapper);
            eprintln!("deep authored mapping: allocating oracle");
            assert!(authored_mappable_allocating(&doc.root, &prepared, mappable_node));
            AUTHORED_CHILD_BUFFERS.with(|count| count.set(0));
            eprintln!("deep authored mapping: borrowed geometry proof");
            assert!(authored_mappable(&doc.root, &prepared));
            eprintln!("deep authored mapping: borrowed settlement proof");
            assert!(authored_mappable_with(&doc.root, &prepared, settlement_mappable_node));
            assert_eq!(AUTHORED_CHILD_BUFFERS.with(|count| count.get()), 0);
            eprintln!("deep authored mapping: destruction");
        }).join().expect("deep mapping on normal worker stack");
    }

    #[test]
    fn fixed_geometry_reuse_bits_match_legacy_and_reject_every_bit_mutation() {
        fn legacy(node: &WebCore) -> Vec<u32> {
            let l = &node.layout;
            [l.content_rect, l.padding_rect, l.border_rect, l.margin_rect].into_iter()
                .flat_map(|rect| [rect.x, rect.y, rect.w, rect.h].map(f32::to_bits))
                .chain([
                    l.baseline.to_bits(), l.last_containing_width.to_bits(), l.cached_intrinsic_w.get().to_bits(),
                    l.inline_input_key as u32, (l.inline_input_key >> 32) as u32,
                    l.last_containing_height.map(f32::to_bits).unwrap_or(u32::MAX),
                    l.last_forced_width.map(f32::to_bits).unwrap_or(u32::MAX),
                    l.last_forced_height.map(f32::to_bits).unwrap_or(u32::MAX),
                ]).collect()
        }
        let mut node = WebCore::new("div");
        node.layout.content_rect = crate::types::Rect::new(-0.0, 3.0, 17.0, 29.0);
        node.layout.padding_rect = crate::types::Rect::new(1.0, 2.0, 23.0, 31.0);
        node.layout.border_rect = crate::types::Rect::new(4.0, 5.0, 37.0, 41.0);
        node.layout.margin_rect = crate::types::Rect::new(6.0, 7.0, 43.0, 47.0);
        node.layout.cached_intrinsic_w.set(f32::from_bits(0x7fc0_0042));
        node.layout.inline_input_key = 0x0123_4567_89ab_cdef;
        node.layout.last_containing_height = Some(-0.0);
        node.layout.last_forced_width = Some(13.0);
        node.layout.last_forced_height = None;
        let input = NodeInput::new(&node);
        assert_eq!(input.reuse.as_slice(), legacy(&node).as_slice());
        assert_eq!(std::mem::size_of_val(&input.reuse), 96);
        assert!(input.matches(&node));
        for index in 0..24 {
            let mut changed = node.clone();
            let bits = input.reuse[index] ^ 1;
            let value = f32::from_bits(bits);
            let l = &mut changed.layout;
            if index < 16 {
                let rect = match index / 4 {
                    0 => &mut l.content_rect, 1 => &mut l.padding_rect,
                    2 => &mut l.border_rect, _ => &mut l.margin_rect,
                };
                match index % 4 { 0 => rect.x = value, 1 => rect.y = value, 2 => rect.w = value, _ => rect.h = value }
            } else {
                match index {
                    16 => l.baseline = value, 17 => l.last_containing_width = value,
                    18 => l.cached_intrinsic_w.set(value),
                    19 => l.inline_input_key = (l.inline_input_key & 0xffff_ffff_0000_0000) | u64::from(bits),
                    20 => l.inline_input_key = (l.inline_input_key & 0x0000_0000_ffff_ffff) | (u64::from(bits) << 32),
                    21 => l.last_containing_height = Some(value),
                    22 => l.last_forced_width = Some(value),
                    _ => l.last_forced_height = Some(value),
                }
            }
            assert_eq!(geometry_reuse_bits(&changed).as_slice(), legacy(&changed).as_slice());
            assert!(!input.matches(&changed), "reuse bit {index}");
        }
        // Preserve the legacy None sentinel exactly, including its NaN payload.
        node.layout.last_forced_height = Some(f32::from_bits(u32::MAX));
        assert!(input.matches(&node));
    }

    #[test]
    fn fixed_geometry_reuse_bits_preserve_initial_admission_stale_rejection_and_retirement() {
        let (mut doc, mut engine) = initial_fixture("<div>Initial styled text</div>", 320.0);
        let generation = doc.layout_generation;
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        assert!(job.inputs.matches(&doc, &engine, 320.0, 200.0));
        assert_eq!(engine.layout_calls.get(), 0);
        doc.root.layout.baseline = f32::from_bits(doc.root.layout.baseline.to_bits() ^ 1);
        assert!(!job.inputs.matches(&doc, &engine, 320.0, 200.0));
        job.retire();
        assert!(job.cancellation.cancelled.load(Ordering::Acquire));
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(engine.layout_calls.get(), 0);
        assert!(engine.geometry_cancellation.is_none());
    }

    #[test]
    fn authored_mapping_fast_path_preserves_wrapper_parity_and_removes_plain_child_buffers() {
        fn legacy(live: &WebCore, prepared: &WebCore) -> bool {
            if !mappable_node(live, prepared) { return false; }
            let live = authored_children(live);
            let prepared = authored_children(prepared);
            live.len() == prepared.len()
                && live.into_iter().zip(prepared).all(|(live, prepared)| legacy(live, prepared))
        }
        let mut live = WebCore::new("div");
        live.node_id = 1;
        for parent in 0..8 {
            let mut child = WebCore::new("section");
            child.node_id = 2 + parent * 5;
            for leaf in 0..4 {
                let mut node = WebCore::new("span");
                node.node_id = child.node_id + leaf + 1;
                node.text = format!("authored {parent}/{leaf}");
                child.children.push(node);
            }
            live.children.push(child);
        }
        let mut prepared = live.clone();
        AUTHORED_CHILD_BUFFERS.with(|count| count.set(0));
        assert!(legacy(&live, &prepared));
        assert_eq!(AUTHORED_CHILD_BUFFERS.with(|count| count.replace(0)), 18);
        assert!(authored_mappable(&live, &prepared));
        assert_eq!(AUTHORED_CHILD_BUFFERS.with(|count| count.get()), 0);
        let child = prepared.children.remove(2);
        let mut inner = WebCore::new("anonymous-table-row");
        inner.node_id = 0;
        inner.children.push(child);
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.node_id = 0;
        wrapper.children.push(inner);
        prepared.children.insert(2, wrapper);
        assert_eq!(authored_mappable(&live, &prepared), legacy(&live, &prepared));
        AUTHORED_CHILD_BUFFERS.with(|count| count.set(0));
        assert!(authored_mappable(&live, &prepared));
        assert_eq!(AUTHORED_CHILD_BUFFERS.with(|count| count.get()), 0);
        prepared.children.swap(0, 1);
        assert!(!authored_mappable(&live, &prepared));
        assert_eq!(authored_mappable(&live, &prepared), legacy(&live, &prepared));
        prepared.children.swap(0, 1);
        prepared.children[2].children[0].children[0].children[0].text.push_str(" changed");
        assert!(!authored_mappable(&live, &prepared));
        assert_eq!(authored_mappable(&live, &prepared), legacy(&live, &prepared));
        // Authored nodes with wrapper-like tag names must never be flattened.
        let mut authored = WebCore::new("anonymous-block");
        authored.node_id = 999;
        prepared = live.clone();
        live.children.push(authored.clone());
        prepared.children.push(authored);
        assert!(authored_mappable(&live, &prepared));
        assert_eq!(authored_mappable(&live, &prepared), legacy(&live, &prepared));
        prepared.children.last_mut().unwrap().node_id = 0;
        assert!(!authored_mappable(&live, &prepared));
        assert_eq!(authored_mappable(&live, &prepared), legacy(&live, &prepared));
    }

    #[test]
    fn authored_commit_retains_plain_storage_and_rebuilds_only_wrapper_parent() {
        let mut live = WebCore::new("div");
        live.node_id = 1;
        let mut section = WebCore::new("section");
        section.node_id = 2;
        let mut input = WebCore::new("input");
        input.node_id = 3;
        input.value_state = Some("live value".into());
        input.layout.scroll_top = 17.0;
        input.layout.paint_dirty = true;
        section.children.push(input);
        live.children.push(section);
        let mut prepared = live.clone();
        prepared.children[0].children[0].layout.content_rect.h = 23.0;
        prepared.children[0].children[0].layout.scroll_top = 0.0;
        prepared.children[0].children[0].layout.paint_dirty = false;
        prepared.children[0].children[0].value_state = Some("private worker".into());
        let children = live.children.as_ptr();
        let nested = live.children[0].children.as_ptr();
        AUTHORED_COMMIT_REBUILDS.with(|count| count.set(0));
        assert!(authored_mappable(&live, &prepared));
        assert!(!commit_authored(&mut live, &mut prepared));
        assert_eq!(live.children.as_ptr(), children);
        assert_eq!(live.children[0].children.as_ptr(), nested);
        assert_eq!(AUTHORED_COMMIT_REBUILDS.with(|count| count.get()), 0);
        let input = &live.children[0].children[0];
        assert_eq!(input.layout.content_rect.h, 23.0);
        assert_eq!(input.layout.scroll_top, 17.0);
        assert!(input.layout.paint_dirty);
        assert_eq!(input.value_state.as_deref(), Some("live value"));

        prepared = live.clone();
        let input = prepared.children[0].children.remove(0);
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.node_id = 0;
        wrapper.children.push(input);
        prepared.children[0].children.push(wrapper);
        assert!(authored_mappable(&live, &prepared));
        assert!(commit_authored(&mut live, &mut prepared));
        assert_eq!(live.children.as_ptr(), children);
        assert_eq!(AUTHORED_COMMIT_REBUILDS.with(|count| count.get()), 1);
        let input = &live.children[0].children[0].children[0];
        assert_eq!(input.node_id, 3);
        assert_eq!(input.value_state.as_deref(), Some("live value"));
        assert_eq!(input.layout.scroll_top, 17.0);
        assert!(input.layout.paint_dirty);
    }

    fn visible_prefix_fixture() -> (Document, LayoutEngine, GeometryPreparation, Document, mpsc::Sender<GeometryOutput>) {
        fn fixed_box(id: u32, height: f32) -> WebCore {
            let mut node = WebCore::new("div");
            node.node_id = id;
            let mut style = ComputedStyle::default();
            style.box_.display = Display::Block;
            style.box_.width = crate::types::CssLength::Px(100.0);
            style.box_.height = crate::types::CssLength::Px(height);
            node.style = Arc::new(style);
            node.cascade_dirty = false;
            node
        }
        let mut live = crate::parse_html("");
        live.root = fixed_box(1, 360.0);
        live.root.children = vec![fixed_box(2, 120.0), fixed_box(3, 120.0), fixed_box(4, 120.0)];
        live.style_dirty = false;
        live.hover_changed = false;
        live.native_state_dirty = false;
        live.viewport_w = 100.0;
        live.viewport_h = 50.0;
        live.layout_generation = 1;
        let mut engine = LayoutEngine::new();
        engine.viewport_w = 100.0;
        engine.viewport_h = 50.0;
        engine.last_cascade_vw = 100.0;
        engine.last_geometry_viewport_h = 50.0;
        let mut nodes = Vec::new();
        visit(&live.root, &mut |node| nodes.push(NodeInput::new(node)));
        let inputs = Inputs {
            initial: false,
            joint_transition_starts: false,
            settlement: None,
            resize_source: None,
            nodes, width: 100.0, height: 50.0,
            viewport: [live.viewport_w, live.viewport_h, live.device_pixel_ratio].map(f32::to_bits),
            engine: [engine.root_font_px, engine.scale, engine.last_cascade_vw, engine.last_cascade_vh,
                engine.last_geometry_viewport_h].map(f32::to_bits),
            generation: live.layout_generation, font_signature: font_signature(&engine),
            css_faces: css_face_environment(&engine).map(Arc::new),
            font_metrics: Arc::new(crate::layout::inline_layout::capture_font_metric_environment()),
        };
        let (sender, receiver) = mpsc::channel();
        let job = GeometryPreparation {
            cancellation: Arc::new(GeometryCancellation::default()),
            prepared_resize: None,
            animation_restore: Vec::new(),
            initial_stage_pending: false,
            inputs, receiver, visible_receiver: Some(mpsc::channel().1), finished: false, visible_prefix_admitted: false,
            running: Arc::new(AtomicBool::new(false)),
            installed_fonts: false,
            geometry_passes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };
        let mut candidate = live.clone_for_geometry();
        engine.layout_geometry(&mut candidate, 100.0, engine.root_font_px);
        // Model a genuine completed first subtree, with the tail left exactly
        // as captured, not replaced by newly invented zero-height placeholders.
        candidate.root.children[1..].clone_from_slice(&live.root.children[1..]);
        candidate.root.has_dirty_layout_descendant = true;
        (live, engine, job, candidate, sender)
    }

    #[test]
    fn visible_prefix_admits_once_without_publishing_or_consuming_full_result() {
        let (mut live, mut engine, mut job, candidate, sender) = visible_prefix_fixture();
        let generation = live.layout_generation;
        let before = live.root.layout.content_rect;
        let checkpoint = job.validate_visible_prefix(&live, &engine, &candidate, 1).unwrap();
        assert_eq!(checkpoint.prefix, 0..1);
        assert_eq!(checkpoint.input_generation, generation);
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.content_rect, before);
        assert!(!job.finished);
        assert_eq!(job.validate_visible_prefix(&live, &engine, &candidate, 1),
            Err(VisiblePrefixRejection::AlreadyAdmitted));
        let mut full = live.clone_for_geometry();
        engine.layout_geometry(&mut full, 100.0, engine.root_font_px);
        assert!(sender.send(GeometryOutput::Geometry(full)).is_ok());
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Applied);
        assert_eq!(live.layout_generation, generation + 1);
    }

    #[test]
    fn visible_prefix_rejects_incomplete_mapping_and_tail_placeholders() {
        for change in 0..5 {
            let (live, engine, mut job, mut candidate, _) = visible_prefix_fixture();
            let expected = match change {
                0 => { candidate.root.children[0].layout.layout_dirty = true; VisiblePrefixRejection::Incomplete }
                1 => { candidate.root.children[0].node_id = 99; VisiblePrefixRejection::Mapping }
                2 => { candidate.root.children[1].layout.content_rect.y += 1.0; VisiblePrefixRejection::TailChanged }
                3 => { candidate.root.children[0].layout.content_rect.h = 0.0; VisiblePrefixRejection::Incomplete }
                _ => { candidate.root.children[0].layout.margin_rect.y += 1.0; VisiblePrefixRejection::Coverage }
            };
            assert_eq!(job.validate_visible_prefix(&live, &engine, &candidate, 1), Err(expected));
            assert!(!job.visible_prefix_admitted);
        }
    }

    #[test]
    fn visible_prefix_rejects_unclosed_dependencies_and_auto_height_scaffold() {
        for change in 0..4 {
            let (live, engine, mut job, mut candidate, _) = visible_prefix_fixture();
            let style = Arc::make_mut(&mut candidate.root.style);
            match change {
                0 => style.box_.height = crate::types::CssLength::Auto,
                1 => style.box_.display = Display::Flex,
                2 => style.spacing.margin_bottom = crate::types::CssLength::Px(-10.0),
                _ => style.effects.transform = "translateY(-100px)".into(),
            }
            assert_eq!(job.validate_visible_prefix(&live, &engine, &candidate, 1),
                Err(VisiblePrefixRejection::Dependencies));
        }
    }

    #[test]
    fn visible_prefix_preserves_stale_full_result_fence() {
        let (mut live, mut engine, mut job, candidate, sender) = visible_prefix_fixture();
        job.validate_visible_prefix(&live, &engine, &candidate, 1).unwrap();
        let mut full = live.clone_for_geometry();
        engine.layout_geometry(&mut full, 100.0, engine.root_font_px);
        live.root.children[2].text = "changed offscreen".into();
        assert!(sender.send(GeometryOutput::Geometry(full)).is_ok());
        let generation = live.layout_generation;
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Stale);
        assert_eq!(live.layout_generation, generation);
        let (mut live, engine, mut job, candidate, _) = visible_prefix_fixture();
        live.layout_generation += 1;
        assert_eq!(job.validate_visible_prefix(&live, &engine, &candidate, 1),
            Err(VisiblePrefixRejection::Stale));
    }

    fn auto_scaffold_fixture() -> (Document, LayoutEngine) {
        let (mut live, engine, _, _, _) = visible_prefix_fixture();
        live.root.tag = "html".into();
        Arc::make_mut(&mut live.root.style).box_.width = crate::types::CssLength::Auto;
        Arc::make_mut(&mut live.root.style).box_.height = crate::types::CssLength::Auto;
        let mut body = WebCore::new("body");
        body.node_id = 5;
        body.cascade_dirty = false;
        let mut style = ComputedStyle::default();
        style.box_.display = Display::Block;
        body.style = Arc::new(style);
        body.children = std::mem::take(&mut live.root.children);
        live.root.children.push(body);
        (live, engine)
    }

    fn observe_geometry(live: &Document, engine: &LayoutEngine) -> (Document, Option<VisibleGeometrySnapshot>) {
        observe_geometry_band(live, engine, crate::types::Rect::new(0.0, 0.0, 100.0, 50.0))
    }

    fn observe_geometry_band(live: &Document, engine: &LayoutEngine, band: crate::types::Rect) -> (Document, Option<VisibleGeometrySnapshot>) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut candidate = live.clone_for_geometry();
        *engine.visible_geometry_observer.borrow_mut() = VisibleGeometryObserver::new(
            &candidate.root, band, live.layout_generation, sender, None);
        engine.layout_geometry(&mut candidate, 100.0, engine.root_font_px);
        *engine.visible_geometry_observer.borrow_mut() = None;
        let snapshot = receiver.try_recv().ok();
        assert!(receiver.try_recv().is_err());
        (candidate, snapshot)
    }

    pub(crate) fn styled_checkpoint_fixture(display: Display, clip: usize) -> (Document, LayoutEngine) {
        let (mut live, engine) = auto_scaffold_fixture();
        let first = &mut live.root.children[0].children[0];
        first.tag = "p".into();
        let style = Arc::make_mut(&mut first.style);
        style.box_.display = display;
        style.box_.width = crate::types::CssLength::Auto;
        crate::css::apply_property(style, "padding", "4px");
        crate::css::apply_property(style, "border", "1px solid #237853");
        crate::css::apply_property(style, "background-color", "#e1f1e7");
        style.font.font_family = "Rune Cache Fixture".into();
        let mut text = WebCore::new(if display == Display::Block { "#text" } else { "div" });
        text.node_id = 6;
        text.cascade_dirty = false;
        text.text = "office ffi e\u{301} text".into();
        let style = Arc::make_mut(&mut text.style);
        style.box_.display = if display == Display::Block { Display::Inline } else { Display::Block };
        style.is_flex_or_grid_item = display != Display::Block;
        style.font.font_family = "Rune Cache Fixture".into();
        style.font.font_size = crate::types::CssLength::Px(13.0);
        let mut link = WebCore::new("a");
        link.node_id = 7;
        link.cascade_dirty = false;
        link.text = " linked text".into();
        let style = Arc::make_mut(&mut link.style);
        style.box_.display = if display == Display::Block { Display::Inline } else { Display::Block };
        style.is_flex_or_grid_item = display != Display::Block;
        style.font.font_family = "Rune Cache Fixture".into();
        style.font.font_size = crate::types::CssLength::Px(13.0);
        crate::css::apply_property(style, "color", "#204cb0");
        crate::css::apply_property(style, "text-decoration", "underline");
        first.children = vec![text, link];
        let tail = &mut live.root.children[0].children[1];
        tail.text = "Unfinished office e\u{301}\u{301}\u{301} suffix".repeat(32);
        let style = Arc::make_mut(&mut tail.style);
        style.font.font_family = "Rune Cache Fixture".into();
        style.font.font_size = crate::types::CssLength::Px(80.0);
        match clip {
            0 => { style.box_.overflow_x = crate::types::Overflow::Hidden; style.box_.overflow_y = crate::types::Overflow::Hidden; }
            1 => { style.box_.display = Display::FlowRoot; style.box_.overflow_x = crate::types::Overflow::Clip; style.box_.overflow_y = crate::types::Overflow::Clip; }
            _ => { style.box_.contain_paint = true; }
        }
        (live, engine)
    }

    #[test]
    fn dependency_closed_checkpoint_styled_islands_match_full_geometry_and_pixels() {
        use crate::renderer::{display_list_builder, display_list_replay};
        fn at_mut<'a>(mut node: &'a mut WebCore, path: &[usize]) -> &'a mut WebCore {
            for &index in path { node = &mut node.children[index]; }
            node
        }
        for display in [Display::Block, Display::Flex, Display::Grid] {
            for clip in 0..3 {
                for scale in [1.0, 2.0] {
                    for scroll_y in [0.0, 25.0] {
                        let (mut live, mut engine) = styled_checkpoint_fixture(display, clip);
                        live.scroll_y = scroll_y;
                        engine.scale = scale;
                        let mut fonts = Box::new(super::super::inline_layout::cache_test_font_system(false));
                        fonts.db_mut().set_serif_family("Rune Cache Fixture");
                        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                        engine.font_system = Some(&mut *fonts);
                        let band = crate::types::Rect::new(0.0, scroll_y, 100.0, 50.0);
                        let (full, snapshot) = observe_geometry_band(&live, &engine, band);
                        let snapshot = snapshot.expect("styled islands with certified tail clips must publish");
                        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
                        assert_eq!(snapshot.completed.len(), 1);
                        assert_eq!(snapshot.completed[0].path, vec![0, 0]);
                        assert_geometry_payload_equal(&snapshot.completed[0].node,
                            node_at(&full.root, &[0, 0]).unwrap());
                        assert!(!node_at(&full.root, &[0, 0]).unwrap().children.iter()
                            .all(|child| child.layout.line_cache.is_empty() && child.layout.box_fragments.is_empty()));
                        // Canonical projection oracle: only snapshot subtree
                        // geometry is retained. Full ancestor extents are test
                        // reference data, never part of the checkpoint protocol.
                        let mut projection = full.clone_for_geometry();
                        for (level, scaffold) in snapshot.scaffolds.iter().enumerate() {
                            at_mut(&mut projection.root, &scaffold.path).children.truncate(
                                scaffold.completed_children + usize::from(level + 1 < snapshot.scaffolds.len()));
                        }
                        for subtree in &snapshot.completed {
                            *at_mut(&mut projection.root, &subtree.path) = subtree.node.clone();
                        }
                        let visited = std::collections::HashSet::new();
                        let record = |root: &WebCore, fonts: &mut cosmic_text::FontSystem|
                            display_list_builder::build_display_list_viewport_with_font_system(root,
                                band.w, band.h, band.x, band.y, band.y, band.bottom(),
                                0, 0, &visited, "", Some(fonts));
                        let expected_list = record(&full.root, &mut fonts);
                        let actual_list = record(&projection.root, &mut fonts);
                        let mut expected = tiny_skia::Pixmap::new((100.0 * scale) as u32, (50.0 * scale) as u32).unwrap();
                        let mut actual = tiny_skia::Pixmap::new(expected.width(), expected.height()).unwrap();
                        expected.fill(tiny_skia::Color::WHITE);
                        actual.fill(tiny_skia::Color::WHITE);
                        let mut cache = cosmic_text::SwashCache::new();
                        display_list_replay::replay_with_scroll(&expected_list, &mut expected, scale,
                            &mut fonts, &mut cache, band.x, band.y);
                        display_list_replay::replay_with_scroll(&actual_list, &mut actual, scale,
                            &mut fonts, &mut cache, band.x, band.y);
                        assert_eq!(actual.data(), expected.data(), "{display:?} clip={clip} DPR={scale} scroll={scroll_y}");
                        assert!(actual.data().chunks_exact(4).any(|pixel| pixel != [255, 255, 255, 255]));
                    }
                }
            }
        }
    }

    #[test]
    fn dependency_closed_checkpoint_rejects_unproven_tail_and_ancestor_dependencies() {
        for change in 0..14 {
            let (mut live, engine) = styled_checkpoint_fixture(Display::Block, 0);
            let body = &mut live.root.children[0];
            // Otherwise the observer may correctly wait for the mutated tail
            // to finish and publish it as part of a larger completed prefix.
            body.children[2].text = "Uncontained unfinished final glyph ink".into();
            match change {
                0 => { let s = Arc::make_mut(&mut body.children[1].style); s.box_.overflow_x = crate::types::Overflow::Visible; s.box_.overflow_y = crate::types::Overflow::Visible; }
                1 => { let s = Arc::make_mut(&mut body.children[1].style); s.box_.overflow_x = crate::types::Overflow::Visible; s.box_.overflow_y = crate::types::Overflow::Clip; }
                2 => Arc::make_mut(&mut body.children[1].style).spacing.margin_top = crate::types::CssLength::Px(-100.0),
                3 => crate::css::apply_property(Arc::make_mut(&mut body.children[1].style), "box-shadow", "0 -200px 20px red"),
                4 => crate::css::apply_property(Arc::make_mut(&mut body.children[1].style), "outline", "200px solid red"),
                5 => crate::css::apply_property(Arc::make_mut(&mut body.children[1].style), "filter", "blur(100px)"),
                6 => {
                    let s = Arc::make_mut(&mut body.children[1].style);
                    s.box_.display = Display::FlowRoot;
                    s.box_.overflow_x = crate::types::Overflow::Clip;
                    s.box_.overflow_y = crate::types::Overflow::Clip;
                    s.overflow_clip_margin = "200px".into();
                }
                7 => Arc::make_mut(&mut body.children[1].style).effects.transform = "translateY(-200px)".into(),
                8 => {
                    let mut child = WebCore::new("div"); child.node_id = 8; child.cascade_dirty = false;
                    Arc::make_mut(&mut child.style).box_.position = crate::types::Position::Fixed;
                    body.children[1].children.push(child);
                }
                9 => Arc::make_mut(&mut body.style).spacing.margin_top = crate::types::CssLength::Px(8.0),
                10 => Arc::make_mut(&mut body.style).layout.align_content = crate::types::AlignContent::Center,
                11 => Arc::make_mut(&mut body.style).box_.overflow_y = crate::types::Overflow::Auto,
                12 => Arc::make_mut(&mut body.children[0].style).spacing.margin_bottom = crate::types::CssLength::Px(-20.0),
                _ => Arc::make_mut(&mut body.children[0].children[1].style).box_.position = crate::types::Position::Fixed,
            }
            let (full, snapshot) = observe_geometry(&live, &engine);
            let first = node_at(&full.root, &[0, 0]).unwrap();
            if change <= 8 {
                let certificate = tail_paint_certificate(&live.root.children[0].children[1], 100.0, 16.0);
                assert!(!tail_certificates_closed(&[certificate], first.layout.margin_rect.bottom(), 50.0),
                    "mutated tail must reject the first completed cut: {change}");
            } else if change <= 11 {
                assert!(!scaffold_style(&live.root.children[0]), "ancestor dependency {change}");
            } else {
                assert!(!completed_placement_closed(first), "completed placement dependency {change}");
            }
            assert!(snapshot.is_none(), "dependency mutation {change}");
        }
    }

    #[test]
    fn dependency_closed_checkpoint_styled_handoff_precedes_tail_and_preserves_fences() {
        let (mut live, mut engine) = styled_checkpoint_fixture(Display::Block, 0);
        let generation = live.layout_generation;
        let before = live.root.layout.border_rect;
        engine.layout_calls.set(0);
        let (announced, announcement) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let resumed = std::sync::Mutex::new(resumed);
        let once = AtomicBool::new(false);
        let wake = Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let _ = announced.send(());
                let _ = resumed.lock().unwrap().recv_timeout(Duration::from_secs(5));
            }
        });
        let mut job = GeometryPreparation::start_with_visible(&live, &engine, 100.0, 50.0, Some(wake)).unwrap();
        announcement.recv_timeout(Duration::from_secs(5)).unwrap();
        let snapshot = job.poll_visible(&live, &engine, 100.0, 50.0);
        let pending = job.poll(&mut live, &mut engine, 100.0, 50.0);
        let running = job.running();
        resume.send(()).unwrap();
        let snapshot = snapshot.unwrap().expect("styled checkpoint must precede its textual tail");
        assert_eq!(pending, PreparationPoll::Pending);
        assert!(running);
        assert_eq!(engine.layout_calls.get(), 0);
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.border_rect, before);
        job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0).unwrap();
        live.root.children[0].children[2].text.push_str("changed source");
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::Stale));
        job.retire();
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::Finished));
        let deadline = Instant::now() + Duration::from_secs(5);
        while job.running() && Instant::now() < deadline { std::thread::yield_now(); }
        assert!(!job.running());
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.border_rect, before);
    }

    #[test]
    fn checkpoint_shared_guards_record_and_replay_styled_and_anonymous_pixels_exactly() {
        use crate::renderer::{Renderer, display_list_builder, display_list_replay};
        let mut renderer = Box::new(Renderer::new());
        renderer.font_system = super::super::inline_layout::cache_test_font_system(false);
        renderer.font_system.db_mut().set_serif_family("Rune Cache Fixture");
        renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let visited = std::collections::HashSet::new();
        for display in [Display::Block, Display::Flex, Display::Grid] {
            for mixed in [false, true] {
                if mixed && display != Display::Block { continue; }
                for scale in [1.0, 2.0] {
                    for scroll_y in [0.0, 25.0] {
                        let (mut live, mut engine) = styled_checkpoint_fixture(display, 0);
                        if mixed {
                            let mut block = WebCore::new("div");
                            block.node_id = 8;
                            block.cascade_dirty = false;
                            block.text = "Canonical block after inline text".into();
                            Arc::make_mut(&mut block.style).box_.display = Display::Block;
                            live.root.children[0].children[0].children.push(block);
                        }
                        live.scroll_y = scroll_y;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        let band = crate::types::Rect::new(0.0, scroll_y, 100.0, 50.0);
                        let (full, snapshot) = observe_geometry_band(&live, &engine, band);
                        let snapshot = snapshot.expect("canonical styled checkpoint must be admitted");
                        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
                        if mixed {
                            assert!(snapshot.completed[0].node.children.iter().any(anonymous));
                        }
                        let canvas = display_list_builder::VisibleCheckpointCanvas {
                            root_is_html: true, body_node_id: Some(live.root.children[0].node_id),
                        };
                        let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas, scale,
                            0, 0, &visited, "").expect("builder must accept the preparation proof");
                        let full_list = display_list_builder::build_display_list_viewport_with_font_system(
                            &full.root, band.w, band.h, band.x, band.y, band.y, band.bottom(),
                            0, 0, &visited, "", Some(&mut renderer.font_system));
                        let mut expected = tiny_skia::Pixmap::new((band.w * scale) as u32, (band.h * scale) as u32).unwrap();
                        expected.fill(tiny_skia::Color::WHITE);
                        display_list_replay::replay_with_scroll(&full_list, &mut expected, scale,
                            &mut renderer.font_system, &mut renderer.swash_cache, band.x, band.y);
                        // Unadmitted, the checkpoint publishes only its proven
                        // prefix extent: a lower bound of the full extent.
                        assert!(snapshot.scroll_height >= band.bottom()
                            && snapshot.scroll_height <= full.cached_scroll_height());
                        crate::renderer::paint_root_viewport_scrollbar(&mut expected, scale,
                            band.w, band.h, band.h, snapshot.scroll_height, band.y, &full.root.style,
                            full.viewport_y_scroll_locked());
                        let mut actual = tiny_skia::Pixmap::new(expected.width(), expected.height()).unwrap();
                        for _ in 0..2 {
                            assert!(renderer.render_visible_checkpoint(&paint, &mut actual, scale));
                            assert_eq!(actual.data(), expected.data(), "{display:?} mixed={mixed} DPR={scale} scroll={scroll_y}");
                        }
                        assert_geometry_payload_equal(&snapshot.completed[0].node,
                            node_at(&full.root, &[0, 0]).unwrap());
                    }
                }
            }
        }
    }

    #[test]
    fn checkpoint_shared_guards_reject_unowned_dirty_and_invalid_anonymous_geometry() {
        use crate::renderer::{Renderer, display_list_builder};
        let (live, engine) = styled_checkpoint_fixture(Display::Block, 0);
        let (_, original) = observe_geometry(&live, &engine);
        let original = original.unwrap();
        let canvas = display_list_builder::VisibleCheckpointCanvas {
            root_is_html: true, body_node_id: Some(live.root.children[0].node_id),
        };
        let mut renderer = Box::new(Renderer::new());
        for change in 0..8 {
            let mut snapshot = VisibleGeometrySnapshot {
                scaffolds: original.scaffolds.clone(), completed: original.completed.clone(),
                visible_band: original.visible_band, input_generation: original.input_generation,
                scroll_height: original.scroll_height,
                scroll_width: original.scroll_width,
            };
            let root = &mut snapshot.completed[0].node;
            match change {
                0 => root.layout.layout_dirty = true,
                1 => { root.layout.inline_runs.clear(); root.children[0].layout.layout_dirty = true; }
                2 => root.children[0].node_id = root.node_id,
                3 => root.children[0].node_id = 0,
                4 => {
                    let mut child = WebCore::new("anonymous-block");
                    child.node_id = 0;
                    Arc::make_mut(&mut child.style).box_.display = Display::Block;
                    child.layout.layout_dirty = true;
                    root.children.push(child);
                }
                5 => root.children[0].layout.content_rect.x = f32::NAN,
                6 => root.children[0].layout.padding_rect.w = -1.0,
                _ => Arc::make_mut(&mut root.children[0].style).box_.position = crate::types::Position::Fixed,
            }
            assert!(renderer.prepare_visible_checkpoint(&snapshot, canvas, 1.0,
                0, 0, &std::collections::HashSet::new(), "").is_none(), "guard mutation {change}");
        }
    }

    #[test]
    fn auto_height_scaffold_emits_nested_prefix_with_final_geometry_parity() {
        let (live, engine) = auto_scaffold_fixture();
        let (full, snapshot) = observe_geometry(&live, &engine);
        let snapshot = snapshot.expect("auto-height ancestors must not require final extents");
        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
        assert_eq!(snapshot.scaffolds.len(), 2);
        assert_eq!(snapshot.scaffolds[0].path, Vec::<usize>::new());
        assert_eq!(snapshot.scaffolds[1].path, vec![0]);
        assert_eq!(snapshot.completed.len(), 1);
        assert_eq!(snapshot.completed[0].path, vec![0, 0]);
        let completed = &snapshot.completed[0];
        let final_node = node_at(&full.root, &completed.path).unwrap();
        assert_eq!(completed.node.layout.content_rect, final_node.layout.content_rect);
        assert_eq!(completed.node.layout.margin_rect, final_node.layout.margin_rect);
        assert!(full.root.children[0].children[2].layout.margin_rect.bottom() > snapshot.visible_band.bottom());
        assert_eq!(live.root.layout.content_rect.h, 0.0);
        assert_eq!(live.layout_generation, snapshot.input_generation);
    }

    #[test]
    fn auto_height_scaffold_accepts_completed_flex_without_observing_flex_passes() {
        let (mut live, engine) = auto_scaffold_fixture();
        let first = &mut live.root.children[0].children[0];
        Arc::make_mut(&mut first.style).box_.display = Display::Flex;
        let mut child = first.clone();
        child.node_id = 6;
        Arc::make_mut(&mut child.style).box_.display = Display::Block;
        Arc::make_mut(&mut child.style).box_.width = crate::types::CssLength::Px(40.0);
        Arc::make_mut(&mut child.style).box_.height = crate::types::CssLength::Px(20.0);
        first.children.push(child);
        let (full, snapshot) = observe_geometry(&live, &engine);
        let snapshot = snapshot.unwrap();
        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
        assert_eq!(snapshot.scaffolds.len(), 2);
        assert_eq!(snapshot.completed[0].node.style.box_.display, Display::Flex);
        assert_eq!(snapshot.completed[0].node.children[0].layout.border_rect,
            full.root.children[0].children[0].children[0].layout.border_rect);
    }

    #[test]
    fn auto_height_scaffold_accepts_completed_text_but_rejects_unbounded_tail_ink() {
        let (mut live, engine) = auto_scaffold_fixture();
        live.root.children[0].children[0].text = "Visible text".into();
        let (full, snapshot) = observe_geometry(&live, &engine);
        let snapshot = snapshot.unwrap();
        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
        assert_eq!(snapshot.completed[0].node.layout.content_rect,
            full.root.children[0].children[0].layout.content_rect);
        live.root.children[0].children[2].text = "Unmeasured suffix ink".into();
        assert!(observe_geometry(&live, &engine).1.is_none());
    }

    #[test]
    fn visible_observer_rejects_speculative_clones_with_identical_node_ids() {
        let (live, _) = auto_scaffold_fixture();
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut observer = VisibleGeometryObserver::new(&live.root,
            crate::types::Rect::new(0.0, 0.0, 100.0, 50.0), live.layout_generation, sender, None).unwrap();
        let clone = live.root.clone();
        observer.enter(&clone, 0.0, 0.0, 100.0);
        assert!(!observer.stack[0].valid);
        observer.completed_child(&clone, &[0]);
        observer.exit();
        assert!(receiver.try_recv().is_err());
        assert!(!observer.emitted);
    }

    #[test]
    fn visible_observer_maps_fused_exact_paths_addresses_and_linear_visits() {
        fn baseline_paths(node: &WebCore, path: &mut Vec<usize>,
            paths: &mut std::collections::HashMap<u32, Vec<usize>>, visits: &mut usize) {
            *visits += 1;
            assert!(paths.insert(node.node_id, path.clone()).is_none());
            for (index, child) in node.children.iter().enumerate() {
                path.push(index); baseline_paths(child, path, paths, visits); path.pop();
            }
        }
        let (mut live, _) = auto_scaffold_fixture();
        let mut id = 20;
        for branch in &mut live.root.children[0].children {
            for _ in 0..8 {
                let mut child = WebCore::new("div");
                child.node_id = id; id += 1; child.cascade_dirty = false;
                branch.children.push(child);
            }
        }
        let mut expected_paths = std::collections::HashMap::new();
        let mut baseline_visits = 0;
        baseline_paths(&live.root, &mut Vec::new(), &mut expected_paths, &mut baseline_visits);
        let count = baseline_visits;
        let mut expected_addresses = std::collections::HashMap::new();
        visit(&live.root, &mut |node| {
            baseline_visits += 1;
            expected_addresses.insert(node.node_id, node as *const WebCore as usize);
        });
        VISIBLE_OBSERVER_MAP_VISITS.with(|visits| visits.set(0));
        let (sender, _) = mpsc::sync_channel(1);
        let observer = VisibleGeometryObserver::new(&live.root,
            crate::types::Rect::new(0.0, 0.0, 100.0, 50.0), live.layout_generation, sender, None).unwrap();
        assert_eq!(observer.paths, expected_paths);
        assert_eq!(observer.addresses, expected_addresses);
        assert_eq!(baseline_visits, 2 * count);
        assert_eq!(VISIBLE_OBSERVER_MAP_VISITS.with(std::cell::Cell::get), count);
        for (&id, path) in &observer.paths {
            let node = node_at(&live.root, path).unwrap();
            assert_eq!(node.node_id, id);
            assert_eq!(observer.addresses[&id], node as *const WebCore as usize);
        }
    }

    #[test]
    fn visible_observer_maps_fused_preserves_duplicate_zero_and_dirty_admission() {
        for mutation in 0..3 {
            let (mut live, _) = auto_scaffold_fixture();
            match mutation {
                0 => live.root.children[0].children[1].node_id = live.root.children[0].children[0].node_id,
                1 => live.root.children[0].children[1].node_id = 0,
                _ => live.root.children[0].children[1].cascade_dirty = true,
            }
            VISIBLE_OBSERVER_MAP_VISITS.with(|visits| visits.set(0));
            let (sender, _) = mpsc::sync_channel(1);
            assert!(VisibleGeometryObserver::new(&live.root,
                crate::types::Rect::new(0.0, 0.0, 100.0, 50.0), live.layout_generation, sender, None).is_none());
            assert_eq!(VISIBLE_OBSERVER_MAP_VISITS.with(std::cell::Cell::get), 0,
                "eligibility must reject before allocating observer maps");
        }
    }

    #[test]
    fn auto_height_scaffold_rejects_late_shift_decoration_and_tail_intrusion() {
        for change in 0..5 {
            let (mut live, engine) = auto_scaffold_fixture();
            match change {
                0 => Arc::make_mut(&mut live.root.children[0].style).spacing.margin_top = crate::types::CssLength::Px(8.0),
                1 => Arc::make_mut(&mut live.root.children[0].style).layout.align_content = crate::types::AlignContent::Center,
                2 => Arc::make_mut(&mut live.root.children[0].style).effects.transform = "translateY(10px)".into(),
                3 => Arc::make_mut(&mut live.root.children[0].children[2].style).box_.position = crate::types::Position::Fixed,
                _ => Arc::make_mut(&mut live.root.children[0].style).box_.height = crate::types::CssLength::Px(20.0),
            }
            assert!(observe_geometry(&live, &engine).1.is_none());
        }
    }

    #[test]
    fn auto_height_scaffold_validates_paths_and_completed_geometry() {
        for change in 0..4 {
            let (live, engine) = auto_scaffold_fixture();
            let (_, snapshot) = observe_geometry(&live, &engine);
            let mut snapshot = snapshot.unwrap();
            let expected = match change {
                0 => { snapshot.completed[0].path = vec![0, 1]; VisiblePrefixRejection::Mapping }
                1 => { snapshot.scaffolds[1].content_y += 1.0; VisiblePrefixRejection::Coverage }
                2 => { snapshot.completed[0].node.layout.layout_dirty = true; VisiblePrefixRejection::Incomplete }
                _ => { snapshot.completed[0].node.node_id = 99; VisiblePrefixRejection::Mapping }
            };
            assert_eq!(validate_scaffold_snapshot(&live.root, &snapshot), Err(expected));
        }
    }

    #[test]
    fn visible_checkpoint_rejects_replaced_pixel_payloads() {
        let (mut live, engine) = auto_scaffold_fixture();
        live.root.children[0].children[0].image_data = Some(Arc::new(vec![0; 4]));
        let (_, snapshot) = observe_geometry(&live, &engine);
        let snapshot = snapshot.unwrap();
        validate_scaffold_snapshot(&live.root, &snapshot).unwrap();
        live.root.children[0].children[0].image_data = Some(Arc::new(vec![255; 4]));
        assert_eq!(validate_scaffold_snapshot(&live.root, &snapshot), Err(VisiblePrefixRejection::Stale));
    }

    #[test]
    fn geometry_preparation_default_start_does_not_produce_visible_checkpoints() {
        let (mut live, mut engine) = auto_scaffold_fixture();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        let wake = Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); });
        let mut job = GeometryPreparation::start(&live, &engine, 100.0, 50.0, Some(wake)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while job.running() && Instant::now() < deadline { std::thread::yield_now(); }
        assert!(!job.running());
        assert!(job.visible_receiver.is_none());
        assert!(!job.produces_visible_checkpoints());
        // No checkpoint notification; only the normal completion wake.
        // running is cleared before the wake, so wait for that final callback.
        while wakes.load(Ordering::Relaxed) == 0 && Instant::now() < deadline { std::thread::yield_now(); }
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert!(!job.visible_prefix_admitted);
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Applied);
    }

    #[test]
    fn preparation_channel_emits_auto_height_prefix_before_full_result_and_resumes() {
        let (mut live, mut engine) = auto_scaffold_fixture();
        let (announced, announcement) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let resumed = std::sync::Mutex::new(resumed);
        let once = AtomicBool::new(false);
        let wake = Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let _ = announced.send(());
                let _ = resumed.lock().unwrap().recv_timeout(Duration::from_secs(5));
            }
        });
        let mut job = GeometryPreparation::start_with_visible(&live, &engine, 100.0, 50.0, Some(wake)).unwrap();
        announcement.recv_timeout(Duration::from_secs(5)).unwrap();
        let prefix = job.poll_visible(&live, &engine, 100.0, 50.0);
        let pending = job.poll(&mut live, &mut engine, 100.0, 50.0);
        let still_running = job.running();
        // Release the worker before asserting, including on unexpected output.
        resume.send(()).unwrap();
        let prefix = prefix.unwrap().expect("the worker must send the checkpoint before full completion");
        assert_eq!(pending, PreparationPoll::Pending);
        assert!(still_running);
        assert_eq!(prefix.completed[0].path, vec![0, 0]);
        assert!(job.poll_visible(&live, &engine, 100.0, 50.0).unwrap().is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match job.poll(&mut live, &mut engine, 100.0, 50.0) {
                PreparationPoll::Pending if Instant::now() < deadline => std::thread::yield_now(),
                result => { assert_eq!(result, PreparationPoll::Applied); break; }
            }
        }
        assert_eq!(live.root.children[0].children[2].layout.content_rect.h, 120.0);
        assert_eq!(live.layout_generation, prefix.input_generation + 1);
    }

    #[test]
    fn preparation_visible_channel_preserves_stale_and_scroll_fences() {
        for scroll_only in [false, true] {
            let (mut live, mut engine) = auto_scaffold_fixture();
            let (_, snapshot) = observe_geometry(&live, &engine);
            let (_, _, mut job, _, full_sender) = visible_prefix_fixture();
            let mut nodes = Vec::new();
            visit(&live.root, &mut |node| nodes.push(NodeInput::new(node)));
            job.inputs.nodes = nodes;
            let (visible_sender, visible_receiver) = mpsc::channel();
            job.visible_receiver = Some(visible_receiver);
            visible_sender.send(snapshot.unwrap()).unwrap();
            let mut full = live.clone_for_geometry();
            engine.layout_geometry(&mut full, 100.0, engine.root_font_px);
            if scroll_only { live.scroll_y = 1.0; }
            else { live.root.children[0].children[2].text = "changed tail".into(); }
            assert!(matches!(job.poll_visible(&live, &engine, 100.0, 50.0), Err(VisiblePrefixRejection::Stale)));
            assert!(!job.visible_prefix_admitted);
            assert!(full_sender.send(GeometryOutput::Geometry(full)).is_ok());
            assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0),
                if scroll_only { PreparationPoll::Applied } else { PreparationPoll::Stale });
        }
    }

    fn admitted_visible_fixture() -> (Document, LayoutEngine, GeometryPreparation, VisibleGeometrySnapshot, mpsc::Sender<GeometryOutput>) {
        let (live, engine) = auto_scaffold_fixture();
        admit_visible_fixture(live, engine)
    }

    fn admit_visible_fixture(mut live: Document, engine: LayoutEngine) -> (Document, LayoutEngine, GeometryPreparation, VisibleGeometrySnapshot, mpsc::Sender<GeometryOutput>) {
        live.root.children[0].children[0].image_data = Some(Arc::new(vec![0; 4]));
        let (_, snapshot) = observe_geometry(&live, &engine);
        let mut nodes = Vec::new();
        visit(&live.root, &mut |node| nodes.push(NodeInput::new(node)));
        let inputs = Inputs {
            initial: false,
            joint_transition_starts: false,
            settlement: None,
            resize_source: None,
            nodes, width: 100.0, height: 50.0,
            viewport: [live.viewport_w, live.viewport_h, live.device_pixel_ratio].map(f32::to_bits),
            engine: [engine.root_font_px, engine.scale, engine.last_cascade_vw, engine.last_cascade_vh,
                engine.last_geometry_viewport_h].map(f32::to_bits),
            generation: live.layout_generation,
            font_signature: font_signature(&engine),
            css_faces: css_face_environment(&engine).map(Arc::new),
            font_metrics: Arc::new(super::super::inline_layout::capture_font_metric_environment()),
        };
        let (full_sender, receiver) = mpsc::channel();
        let (sender, visible_receiver) = mpsc::channel();
        let mut job = GeometryPreparation {
            cancellation: Arc::new(GeometryCancellation::default()),
            prepared_resize: None,
            animation_restore: Vec::new(),
            initial_stage_pending: false,
            inputs, receiver, visible_receiver: Some(visible_receiver), finished: false, visible_prefix_admitted: false,
            running: Arc::new(AtomicBool::new(false)),
            installed_fonts: false,
            geometry_passes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };
        sender.send(snapshot.unwrap()).unwrap();
        let admitted = job.poll_visible(&live, &engine, 100.0, 50.0).unwrap().unwrap();
        (live, engine, job, admitted, full_sender)
    }

    #[test]
    fn visible_checkpoint_revalidation_rejects_post_admission_mutations_and_sources() {
        for change in 0..6 {
            let (mut live, engine, job, snapshot, _) = admitted_visible_fixture();
            assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0), Ok(()));
            match change {
                0 => live.root.children[0].children[2].text = "changed offscreen".into(),
                1 => live.root.children[0].children[0].resolved_src = "replacement.png".into(),
                2 => Arc::make_mut(&mut live.root.children[0].children[0].style).text.color = crate::types::Color::TRANSPARENT,
                3 => live.layout_generation += 1,
                4 => {
                    let node = &mut live.root.children[0].children[2];
                    node.layout.layout_dirty = !node.layout.layout_dirty;
                }
                _ => live.style_dirty = true,
            }
            assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
                Err(VisiblePrefixRejection::Stale));
            assert!(job.visible_prefix_admitted);
            assert!(!job.finished);
        }
    }

    #[test]
    fn visible_checkpoint_revalidation_checks_pixel_identity_after_admission() {
        for change in 0..3 {
            let (mut live, engine, job, snapshot, _) = admitted_visible_fixture();
            let node = &mut live.root.children[0].children[0];
            let geometry = node.layout.content_rect;
            match change {
                0 => node.image_data = Some(Arc::new(vec![255; 4])),
                1 => node.image_data = None,
                _ => { node.image_data_width += 1; node.image_data_height += 1; }
            }
            assert!(job.geometry_inputs_match(&live, &engine, 100.0, 50.0));
            assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
                Err(if change == 2 { VisiblePrefixRejection::Mapping } else { VisiblePrefixRejection::Stale }));
            assert_eq!(live.root.children[0].children[0].layout.content_rect, geometry);
        }
    }

    #[test]
    fn visible_checkpoint_revalidation_checks_font_resources_after_admission() {
        let (live, mut engine) = auto_scaffold_fixture();
        let mut fonts = Box::new(super::super::inline_layout::cache_test_font_system(false));
        engine.font_system = Some(&mut *fonts);
        let (live, engine, job, snapshot, _) = admit_visible_fixture(live, engine);
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0), Ok(()));
        // Replace resources at the same FontSystem address, not just its pointer.
        *fonts = super::super::inline_layout::cache_test_font_system(true);
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::Stale));
    }

    #[test]
    fn visible_checkpoint_revalidation_checks_scroll_band_and_viewport_after_admission() {
        for change in 0..4 {
            let (mut live, engine, job, mut snapshot, _) = admitted_visible_fixture();
            let mut width = 100.0;
            match change {
                0 => live.scroll_y = 1.0,
                1 => live.scroll_x = 1.0,
                2 => snapshot.visible_band.h += 1.0,
                _ => width = 101.0,
            }
            assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, width, 50.0),
                Err(VisiblePrefixRejection::Stale));
        }
    }

    #[test]
    fn visible_checkpoint_revalidation_is_read_only_and_ends_at_full_result_consumption() {
        let (mut live, mut engine, mut job, snapshot, sender) = admitted_visible_fixture();
        let generation = live.layout_generation;
        assert!(!job.running());
        for _ in 0..2 {
            assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0), Ok(()));
        }
        assert_eq!(live.layout_generation, generation);
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Pending);
        let mut full = live.clone_for_geometry();
        engine.layout_geometry(&mut full, 100.0, engine.root_font_px);
        assert!(sender.send(GeometryOutput::Geometry(full)).is_ok());
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Applied);
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::Finished));
    }

    #[test]
    fn visible_checkpoint_revalidation_requires_prior_admission() {
        let (live, engine, mut job, snapshot, _) = admitted_visible_fixture();
        job.visible_prefix_admitted = false;
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::NotAdmitted));
    }

    #[test]
    fn geometry_validation_observes_generated_image_provenance() {
        let mut node = WebCore::new("img");
        let input = NodeInput::new(&node);
        assert!(input.matches(&node));
        node.generated_content_image = true;
        assert!(!input.matches(&node));
    }

    fn validation_node() -> WebCore {
        let mut node = WebCore::new("span");
        node.node_id = 7;
        node.text = "Example".into();
        node.image_data = Some(Arc::new(vec![0; 4]));
        node.bg_image_data = Some(Arc::new(vec![0; 4]));
        node.additional_bg_images = vec![None, Some(crate::types::DecodedBackgroundImage {
            data: Arc::new(vec![0; 4]), width: 1, height: 1, ratio_only: false, resolution: 1.0,
        })];
        node.layout.inline_runs.push(crate::types::InlineRun {
            text_offset: 0, length: 7, path: vec![0], style: node.style.as_ref().clone(),
            metrics: Some(crate::types::InlineRunMetrics {
                font_size: 16.0, ascent: 12.0, line_height: 20.0,
                letter_spacing: 0.0, word_spacing: 0.0,
            }),
        });
        node
    }

    #[test]
    fn geometry_run_capture_rejects_changed_retained_spacing() {
        let mut node = validation_node();
        let saved = NodeInput::new(&node);
        assert!(saved.matches(&node));
        node.layout.inline_runs[0].metrics.as_mut().unwrap().letter_spacing = 2.0;
        assert!(!saved.matches(&node));
        node.layout.inline_runs[0].metrics.as_mut().unwrap().letter_spacing = 0.0;
        assert!(saved.matches(&node));
        node.layout.inline_runs[0].metrics.as_mut().unwrap().word_spacing = 3.0;
        assert!(!saved.matches(&node));
    }

    #[test]
    fn geometry_run_style_capture_shares_exact_identity_and_omits_deep_clones() {
        let mut node = validation_node();
        crate::css::apply_property(Arc::make_mut(&mut node.style),
            "font-family", "Geometry Snapshot Shared Family");
        crate::css::apply_property(Arc::make_mut(&mut node.style),
            "box-shadow", "1px 2px 3px red");
        node.layout.inline_runs[0].style = node.style.as_ref().clone();
        node.layout.inline_runs = vec![node.layout.inline_runs[0].clone(); 64];
        RUN_STYLE_DEEP_CLONES.with(|count| count.set(0));
        let saved = NodeInput::new(&node);
        assert_eq!(RUN_STYLE_DEEP_CLONES.with(|count| count.get()), 0,
            "legacy capture deep-cloned all 64 run styles");
        assert!(saved.runs.iter().all(|run| match &run.style {
            RunStyleInput::Shared(style) => Arc::ptr_eq(style, &node.style),
            RunStyleInput::Owned(_) => false,
        }));
        assert!(saved.matches(&node));
        assert!(saved.runs.iter().zip(&node.layout.inline_runs)
            .all(|(saved, live)| saved.style.as_ref() == &live.style));

        // Replacing an owned run value with an equal value retains exact parity.
        node.layout.inline_runs[0].style = node.layout.inline_runs[0].style.clone();
        assert!(saved.matches(&node));
        node.layout.inline_runs[0].style.text.color = crate::types::Color::TRANSPARENT;
        assert!(!saved.matches(&node), "shared snapshot must not hide live run mutation");
        assert_eq!(saved.runs[0].style.as_ref().text.color, node.style.text.color);
    }

    #[test]
    fn geometry_run_style_capture_replaced_equal_unequal_and_owned_fallback_are_exact() {
        let mut node = validation_node();
        node.layout.inline_runs[0].style.box_.display = if node.style.box_.display == Display::Block {
            Display::Inline
        } else { Display::Block };
        RUN_STYLE_DEEP_CLONES.with(|count| count.set(0));
        let saved = NodeInput::new(&node);
        assert_eq!(RUN_STYLE_DEEP_CLONES.with(|count| count.get()), 1);
        assert!(matches!(&saved.runs[0].style, RunStyleInput::Owned(_)));
        assert!(saved.matches(&node));
        node.layout.inline_runs[0].style = node.layout.inline_runs[0].style.clone();
        assert!(saved.matches(&node));
        node.layout.inline_runs[0].style.text.color = crate::types::Color::TRANSPARENT;
        assert!(!saved.matches(&node));

        let node = validation_node();
        let saved = NodeInput::new(&node);
        for unequal in [false, true] {
            let mut changed = node.clone();
            changed.style = Arc::new(changed.style.as_ref().clone());
            if unequal {
                Arc::make_mut(&mut changed.style).box_.width = CssLength::Px(19.0);
            }
            assert!(!Arc::ptr_eq(&saved.style, &changed.style));
            assert!(!saved.matches(&changed), "node style identity guard remains strict: unequal={unequal}");
        }
        let mut changed = node.clone();
        changed.image_width += 1;
        assert!(!saved.matches(&changed), "natural dimensions remain guarded");
        let mut changed = node.clone();
        changed.resolved_src.push('x');
        assert!(!saved.matches(&changed), "source changes remain guarded");
    }

    #[test]
    fn geometry_run_style_capture_common_discriminants_keep_exact_owning_fallback() {
        let mut node = validation_node();
        crate::css::apply_property(Arc::make_mut(&mut node.style), "box-shadow", "1px 2px 3px red");
        let changes: &[(&str, fn(&mut ComputedStyle))] = &[
            ("display", |s| s.box_.display = if s.box_.display == Display::Block { Display::Inline } else { Display::Block }),
            ("color", |s| s.text.color = crate::types::Color::TRANSPARENT),
            ("weight", |s| { crate::css::apply_property(s, "font-weight", "900"); }),
            ("font style", |s| { crate::css::apply_property(s, "font-style", "italic"); }),
            ("size", |s| s.font.font_size = CssLength::Px(19.0)),
            ("family", |s| s.font.font_family.push('X')),
            ("full equality rare guard", |s| { crate::css::apply_property(s, "box-shadow", "1px 2px 3px blue"); }),
        ];
        for (label, change) in changes {
            let mut different = node.style.as_ref().clone();
            change(&mut different);
            assert!(different != *node.style, "fixture must differ: {label}");
            RUN_STYLE_DEEP_CLONES.with(|count| count.set(0));
            let captured = capture_run_style(&different, &node.style);
            assert!(matches!(&captured, RunStyleInput::Owned(_)), "{label}");
            assert!(captured.as_ref() == &different, "exact owning fallback: {label}");
            assert_eq!(RUN_STYLE_DEEP_CLONES.with(|count| count.get()), 1, "{label}");
        }
    }

    #[test]
    fn geometry_run_style_capture_storage_variants_preserve_value_equality() {
        let node = validation_node();
        let saved = NodeInput::new(&node);
        let mut alternate = NodeInput::new(&node);
        alternate.runs[0].style = RunStyleInput::Owned(node.layout.inline_runs[0].style.clone());
        assert!(saved == alternate, "NodeInput equality must not depend on shared/owned storage");
        assert_eq!(saved.matches(&node), alternate.matches(&node));
        alternate.runs[0].style = RunStyleInput::Shared(Arc::new(node.layout.inline_runs[0].style.clone()));
        assert!(saved == alternate, "equal replacement Arcs retain run value equality");
        let mut different = node.layout.inline_runs[0].style.clone();
        different.text.color = crate::types::Color::TRANSPARENT;
        alternate.runs[0].style = RunStyleInput::Owned(different);
        assert!(saved != alternate);
        assert!(!alternate.matches(&node));

        // Shared group storage is equal to itself; NaN keeps separately
        // stored values unequal whatever the storage variant.
        let mut nan = node.layout.inline_runs[0].style.clone();
        nan.box_.width = CssLength::Px(f32::NAN);
        let mut other_nan = nan.clone();
        other_nan.box_.width = CssLength::Px(f32::NAN);
        assert!(!nan.box_.ptr_eq(&other_nan.box_), "the second NaN has its own box group");
        let shared = RunStyleInput::Shared(Arc::new(nan));
        assert!(shared != RunStyleInput::Shared(Arc::new(other_nan.clone())),
            "NaN in separate storage stays unequal");
        assert!(shared != RunStyleInput::Owned(other_nan));
    }

    fn assert_validation_parity(saved: &NodeInput, node: &WebCore, expected: bool, label: &str) {
        let allocating = Arc::ptr_eq(&saved.style, &node.style) && *saved == NodeInput::new(node);
        assert_eq!(saved.matches(node), allocating, "borrowed/allocating parity: {label}");
        assert_eq!(allocating, expected, "signature expectation: {label}");
    }

    #[test]
    fn borrowed_node_validation_preserves_all_signature_fields() {
        let node = validation_node();
        let saved = NodeInput::new(&node);
        assert_validation_parity(&saved, &node, true, "unchanged");
        let changes: &[(&str, fn(&mut WebCore))] = &[
            ("id", |n| n.node_id += 1),
            ("tag", |n| n.tag.push('x')),
            ("text", |n| n.text.push('x')),
            ("attributes", |n| { n.attributes.insert("title", "new"); }),
            ("style identity", |n| n.style = Arc::new(n.style.as_ref().clone())),
            ("children", |n| n.children.push(WebCore::new("i"))),
            ("source", |n| n.resolved_src.push('x')),
            ("image width", |n| n.image_width += 1),
            ("image height", |n| n.image_height += 1),
            ("source width", |n| n.selected_source_dimensions = Some(Arc::new(ImageDimensionHints { width: Some(CssLength::Px(1.0)), height: None }))),
            ("source height", |n| n.selected_source_dimensions = Some(Arc::new(ImageDimensionHints { width: None, height: Some(CssLength::Px(1.0)) }))),
            ("background width", |n| n.bg_image_width += 1),
            ("background height", |n| n.bg_image_height += 1),
            ("background ratio", |n| n.bg_image_ratio_only = !n.bg_image_ratio_only),
            ("background resolution", |n| n.bg_image_resolution += 1.0),
            ("background count", |n| n.additional_bg_images.pop().map(|_| ()).unwrap()),
            ("background presence", |n| n.additional_bg_images[1] = None),
            ("layer width", |n| n.additional_bg_images[1].as_mut().unwrap().width += 1),
            ("layer height", |n| n.additional_bg_images[1].as_mut().unwrap().height += 1),
            ("layer ratio", |n| n.additional_bg_images[1].as_mut().unwrap().ratio_only = true),
            ("layer resolution", |n| n.additional_bg_images[1].as_mut().unwrap().resolution += 1.0),
            ("component width", |n| n.component_width += 1.0),
            ("component height", |n| n.component_height += 1.0),
            ("svg width", |n| n.svg_viewbox_w += 1.0),
            ("svg height", |n| n.svg_viewbox_h += 1.0),
            ("image failure", |n| n.image_load_failed = !n.image_load_failed),
            ("background pixels", |n| n.bg_image_data = None),
            ("parser suppression", |n| n.parser_suppressed = !n.parser_suppressed),
            ("checked", |n| n.checkedness = !n.checkedness),
            ("selected", |n| n.selectedness = !n.selectedness),
            ("layout dirty", |n| n.layout.layout_dirty = !n.layout.layout_dirty),
            ("intrinsic dirty", |n| n.layout.intrinsic_dirty = !n.layout.intrinsic_dirty),
            ("cascade descendants", |n| n.has_dirty_descendant = !n.has_dirty_descendant),
            ("layout descendants", |n| n.has_dirty_layout_descendant = !n.has_dirty_layout_descendant),
            ("value", |n| n.value_state = Some("new".into())),
            ("data", |n| { n.data.insert("key".into(), "new".into()); }),
            ("run count", |n| n.layout.inline_runs.clear()),
            ("run offset", |n| n.layout.inline_runs[0].text_offset += 1),
            ("run length", |n| n.layout.inline_runs[0].length += 1),
            ("run path", |n| n.layout.inline_runs[0].path.push(1)),
            ("run style", |n| n.layout.inline_runs[0].style.font.font_weight = crate::types::FontWeight::Bold),
            ("run metrics presence", |n| n.layout.inline_runs[0].metrics = None),
            ("run font", |n| n.layout.inline_runs[0].metrics.as_mut().unwrap().font_size += 1.0),
            ("run ascent", |n| n.layout.inline_runs[0].metrics.as_mut().unwrap().ascent += 1.0),
            ("run height", |n| n.layout.inline_runs[0].metrics.as_mut().unwrap().line_height += 1.0),
            ("baseline", |n| n.layout.baseline += 1.0),
            ("containing width", |n| n.layout.last_containing_width += 1.0),
            ("cached width", |n| n.layout.cached_intrinsic_w.set(42.0)),
            ("inline key low", |n| n.layout.inline_input_key ^= 1),
            ("inline key high", |n| n.layout.inline_input_key ^= 1 << 32),
            ("containing height", |n| n.layout.last_containing_height = Some(42.0)),
            ("forced width", |n| n.layout.last_forced_width = Some(42.0)),
            ("forced height", |n| n.layout.last_forced_height = Some(42.0)),
        ];
        for &(label, change) in changes {
            let mut changed = node.clone();
            change(&mut changed);
            assert_validation_parity(&saved, &changed, false, label);
        }
        for rect_index in 0..4 {
            for component in 0..4 {
                let mut changed = node.clone();
                let l = &mut changed.layout;
                let rect = [&mut l.content_rect, &mut l.padding_rect, &mut l.border_rect,
                    &mut l.margin_rect].into_iter().nth(rect_index).unwrap();
                match component { 0 => rect.x += 1.0, 1 => rect.y += 1.0,
                    2 => rect.w += 1.0, _ => rect.h += 1.0 }
                assert_validation_parity(&saved, &changed, false, "rectangle bits");
            }
        }
    }

    #[test]
    fn borrowed_node_validation_preserves_bitwise_float_and_live_paint_policy() {
        let mut node = validation_node();
        node.layout.cached_intrinsic_w.set(f32::from_bits(0x7fc00001));
        node.bg_image_resolution = 0.0;
        let saved = NodeInput::new(&node);
        node.layout.scroll_left = 12.0;
        node.layout.scroll_top = 34.0;
        node.image_data = Some(Arc::new(vec![255; 4]));
        node.bg_image_data = Some(Arc::new(vec![255; 4]));
        node.additional_bg_images[1].as_mut().unwrap().data = Arc::new(vec![255; 4]);
        assert_validation_parity(&saved, &node, true, "live scroll and pixel replacement");
        node.image_data = None;
        node.image_data_width += 1;
        node.image_data_height += 1;
        assert_validation_parity(&saved, &node, true, "raster publication does not change intrinsic size");
        node.layout.cached_intrinsic_w.set(f32::from_bits(0x7fc00002));
        assert_validation_parity(&saved, &node, false, "NaN payload");
        node.layout.cached_intrinsic_w.set(f32::from_bits(0x7fc00001));
        node.bg_image_resolution = -0.0;
        assert_validation_parity(&saved, &node, false, "signed zero");
    }

    mod prepared_resize_tests {
        use super::*;
        use crate::layout::resize_provenance_counts::measure;

        // Both geometry/anchor oracles have distinct FontSystem owners. Keep this
        // fixture text-free; parity must not depend on font-owner inline cache keys.
        const HTML: &str = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#top{height:20vh;background:#abc}#probe{width:25vw;height:25vh;background:#47a}#scroller{width:60%;height:90px;overflow:auto}#inside{height:120vh;background:#cde}#tail{height:900px}</style><div id=top></div><div id=probe></div><div id=scroller><div id=inside></div></div><div id=tail></div>";

        fn settled(html: &str, scale: f32) -> (Document, LayoutEngine, Box<crate::Renderer>) {
            let (mut doc, mut engine) = initial_fixture(html, 640.0);
            let mut renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            doc.device_pixel_ratio = scale;
            doc.reevaluate_stylesheet_media(640.0, 200.0);
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            assert!(!doc.style_dirty && !doc.has_dirty_layout());
            assert!(!engine.has_pending_fonts());
            visit(&doc.root, &mut |node| {
                assert!(node.layout.line_cache.is_empty(), "fixture unexpectedly shaped text");
                assert!(node.layout.inline_runs.is_empty(), "fixture unexpectedly made inline runs");
            });
            engine.reset_layout_call_count();
            (doc, engine, renderer)
        }

        // The same input updates as Frame::set_viewport for a settled clean owner;
        // this helper deliberately does NOT perform canonical style preparation.
        fn resize_inputs(doc: &mut Document, engine: &mut LayoutEngine, w: f32, h: f32) {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            engine.viewport_w = w;
            engine.viewport_h = h;
            doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                w, h, crate::css::color_scheme_preference(), true);
        }

        fn pending(start: ResizePreparationStart) -> GeometryPreparation {
            match start {
                ResizePreparationStart::Pending(job) => job,
                ResizePreparationStart::Ineligible => panic!("stable resize unexpectedly declined"),
                ResizePreparationStart::Completed => panic!("stable resize unexpectedly ran synchronously"),
            }
        }

        fn pixels(doc: &mut Document, renderer: &mut crate::Renderer, w: f32, h: f32, scale: f32) -> Vec<u8> {
            let mut pixmap = tiny_skia::Pixmap::new((w * scale) as u32, (h * scale) as u32).unwrap();
            renderer.invalidate_display_list();
            renderer.render_in_viewport(doc, &mut pixmap, scale, Some((w, h)));
            assert!(pixmap.pixels().iter().any(|p| p.red() < 240));
            pixmap.data().to_vec()
        }

        fn parity(a: &mut Document, ar: &mut crate::Renderer,
            b: &mut Document, br: &mut crate::Renderer, w: f32, h: f32, scale: f32) {
            assert_geometry_payload_equal(&a.root, &b.root);
            assert_eq!(a.layout_generation, b.layout_generation);
            assert_eq!([a.scroll_x, a.scroll_y].map(f32::to_bits),
                [b.scroll_x, b.scroll_y].map(f32::to_bits));
            let id = a.get_element_by_id("scroller").unwrap();
            let reference = b.get_element_by_id("scroller").unwrap();
            assert_eq!([a.get_node(id).unwrap().layout.scroll_left,
                a.get_node(id).unwrap().layout.scroll_top].map(f32::to_bits),
                [b.get_node(reference).unwrap().layout.scroll_left,
                b.get_node(reference).unwrap().layout.scroll_top].map(f32::to_bits));
            assert_eq!(pixels(a, ar, w, h, scale), pixels(b, br, w, h, scale));
        }

        #[test]
        fn prepared_resize_stable_vw_vh_exact_geometry_pixels_and_one_prepare() {
            let html = format!("{HTML}<style>#probe{{transition:opacity 1s}}</style>");
            for scale in [1.0, 2.0] {
                let (mut doc, mut engine, mut renderer) = settled(&html, scale);
                let (mut reference, mut sync, mut reference_renderer) = settled(&html, scale);
                for (w, h) in [(800.0, 200.0), (800.0, 400.0), (500.0, 240.0), (640.0, 200.0)] {
                    resize_inputs(&mut doc, &mut engine, w, h);
                    resize_inputs(&mut reference, &mut sync, w, h);
                    let generation = doc.layout_generation;
                    let probe = doc.get_element_by_id("probe").unwrap();
                    let style = doc.get_node(probe).unwrap().style.clone();
                    let old_rect = doc.get_node(probe).unwrap().layout.border_rect;
                    engine.reset_layout_call_count();
                    let (mut job, counts) = measure(|| pending(GeometryPreparation::start_prepared_resize(
                        &mut doc, &mut engine, w, h, None)));
                    assert_eq!(counts, [0, 0, 1], "canonical preparation once, no cascade");
                    assert_eq!(doc.layout_generation, generation);
                    assert_eq!(doc.get_node(probe).unwrap().layout.border_rect, old_rect);
                    assert_eq!(engine.layout_call_count(), 0);
                    assert!(job.inputs.resize_source.is_some() && job.inputs.settlement.is_none());
                    assert!(job.prepared_resize.is_some());
                    let history = RuntimeHistoryWitness::capture(&doc);
                    assert!(!history.values.is_empty());
                    let (result, counts) = measure(|| finish(&mut job, &mut doc, &mut engine, w, h));
                    assert_eq!(result, PreparationPoll::Applied);
                    assert_eq!(counts, [0, 0, 0], "commit must not prepare styles again");
                    assert_eq!(engine.layout_call_count(), 0);
                    assert_eq!(doc.layout_generation, generation + 1);
                    history.assert_unchanged(&doc);
                    assert!(Arc::ptr_eq(&style, &doc.get_node(probe).unwrap().style));
                    sync.layout(&mut reference, w);
                    parity(&mut doc, &mut renderer, &mut reference, &mut reference_renderer, w, h, scale);
                }
            }
        }

        #[test]
        fn prepared_resize_media_and_computed_viewport_dependencies_decline_before_prepare() {
            for extra in [
                "@media(min-width:700px){#probe{width:117px}}",
                "#probe{font-size:2vw}",
                "#probe{font-size:2vh}",
            ] {
                let html = format!("{HTML}<style>{extra}</style>");
                let (mut doc, mut engine, _renderer) = settled(&html, 1.0);
                resize_inputs(&mut doc, &mut engine, 800.0, 400.0);
                let generation = doc.layout_generation;
                let (start, counts) = measure(|| GeometryPreparation::start_prepared_resize(
                    &mut doc, &mut engine, 800.0, 400.0, None));
                assert!(matches!(start, ResizePreparationStart::Ineligible), "{extra}");
                assert_eq!(counts, [0, 0, 0], "decline must leave caller's canonical pass untouched");
                assert_eq!(doc.layout_generation, generation);
                assert_eq!(engine.layout_call_count(), 0);
                let (_, counts) = measure(|| engine.layout(&mut doc, 800.0));
                assert_eq!(counts.iter().sum::<usize>(), 1);
                assert!(engine.layout_call_count() > 0, "fallback must enter owner layout_box");
                assert_eq!(doc.layout_generation, generation + 1);
            }
        }

        #[test]
        fn prepared_resize_pending_raw_sheet_mutation_is_stale_and_cannot_use_old_token() {
            let (mut doc, mut engine, _renderer) = settled(HTML, 1.0);
            resize_inputs(&mut doc, &mut engine, 800.0, 400.0);
            let mut job = pending(GeometryPreparation::start_prepared_resize(
                &mut doc, &mut engine, 800.0, 400.0, None));
            let generation = doc.layout_generation;
            let rect = doc.root.layout.border_rect;
            doc.stylesheet.rules.iter_mut().find(|r| r.original_selector == "#probe").unwrap()
                .declarations.insert("width".into(), "117px".into());
            assert!(!doc.style_dirty);
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Stale);
            assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Stale);
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(doc.root.layout.border_rect, rect);
            assert_eq!(engine.layout_call_count(), 0);
            assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Unsupported);
            // Caller must invalidate/reprepare from new authored inputs, never replay this token.
        }

        #[test]
        fn prepared_resize_pending_font_signature_change_rejects_same_pointer() {
            let (mut doc, mut engine, mut renderer) = settled(HTML, 1.0);
            resize_inputs(&mut doc, &mut engine, 800.0, 400.0);
            let mut job = pending(GeometryPreparation::start_prepared_resize(
                &mut doc, &mut engine, 800.0, 400.0, None));
            let generation = doc.layout_generation;
            let pointer = engine.font_system;
            renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
            assert_eq!(engine.font_system, pointer);
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Stale);
            assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Stale);
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(engine.layout_call_count(), 0);
        }

        #[test]
        fn prepared_resize_pending_fonts_decline_without_consuming_ready_queue() {
            let (mut doc, mut engine, _renderer) = settled(HTML, 1.0);
            engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
                family: "Prepared Resize Font".into(), ..Default::default()
            }, include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec());
            assert!(engine.has_pending_fonts());
            resize_inputs(&mut doc, &mut engine, 800.0, 400.0);
            let (start, counts) = measure(|| GeometryPreparation::start_prepared_resize(
                &mut doc, &mut engine, 800.0, 400.0, None));
            assert!(matches!(start, ResizePreparationStart::Ineligible));
            assert_eq!(counts, [0, 0, 0]);
            assert!(engine.has_pending_fonts());
        }

        #[test]
        fn prepared_resize_token_fallback_once_retains_original_anchors_and_pixels() {
            let html = format!("{HTML}<style>#probe{{transition:opacity 1s}}</style>");
            for synchronous_fallback in [false, true] {
                for scale in [1.0, 2.0] {
                  for moved_scroll in [false, true] {
                    let (mut doc, mut engine, mut renderer) = settled(&html, scale);
                    let (mut reference, mut sync, mut reference_renderer) = settled(&html, scale);
                    for doc in [&mut doc, &mut reference] {
                        doc.scroll_y = 120.0;
                        let id = doc.get_element_by_id("scroller").unwrap();
                        doc.get_box_by_id_mut(id).unwrap().layout.scroll_top = 50.0;
                    }
                    resize_inputs(&mut doc, &mut engine, 800.0, 400.0);
                    resize_inputs(&mut reference, &mut sync, 800.0, 400.0);
                    let reference_prepared = sync.prepare_layout_styles(
                        &mut reference, 800.0, false, None).unwrap();
                    assert!(reference_prepared.scroll_anchor.is_some());
                    let generation = doc.layout_generation;
                    let ((mut job, result), counts) = measure(|| {
                        let mut job = pending(GeometryPreparation::start_prepared_resize(
                            &mut doc, &mut engine, 800.0, 400.0, None));
                        let history = RuntimeHistoryWitness::capture(&doc);
                        assert!(!history.values.is_empty());
                        assert!(job.prepared_resize.as_ref().unwrap().scroll_anchor.is_some());
                        // User scroll after preparation must suppress the original
                        // anchor as in the canonical token path, not capture a new one.
                        if moved_scroll {
                            for target in [&mut doc, &mut reference] {
                                target.scroll_y = 140.0;
                                let id = target.get_element_by_id("scroller").unwrap();
                                target.get_box_by_id_mut(id).unwrap().layout.scroll_top = 70.0;
                            }
                        }
                        let result = if synchronous_fallback {
                            job.finish_staged_synchronously(&mut doc, &mut engine, 800.0, 400.0)
                        } else { finish(&mut job, &mut doc, &mut engine, 800.0, 400.0) };
                        history.assert_unchanged(&doc);
                        (job, result)
                    });
                    assert_eq!(result, PreparationPoll::Applied);
                    assert_eq!(counts, [0, 0, 1], "fallback consumes original prepared token");
                    let geometry_work = engine.layout_call_count();
                    if synchronous_fallback {
                        assert!(geometry_work > 0, "retained-token fallback must size boxes");
                    } else {
                        assert_eq!(geometry_work, 0, "worker commit must not size owner boxes");
                    }
                    assert_eq!(doc.layout_generation, generation + 1);
                    let (_, repeated) = measure(|| {
                        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Unsupported);
                        assert_eq!(job.poll(&mut doc, &mut engine, 800.0, 400.0), PreparationPoll::Unsupported);
                    });
                    assert_eq!(repeated, [0, 0, 0]);
                    assert_eq!(engine.layout_call_count(), geometry_work,
                        "repeated consumption must not enter layout_box again");
                    assert_eq!(doc.layout_generation, generation + 1);
                    sync.finish_prepared_layout(&mut reference, reference_prepared);
                    parity(&mut doc, &mut renderer, &mut reference, &mut reference_renderer, 800.0, 400.0, scale);
                  }
                }
            }
        }
    }

    mod prepared_resize_raster_tests {
        use super::*;
        
        fn resize_raster_fixture(content: bool) -> (Document, LayoutEngine, u32, Instant, Arc<Vec<u8>>) {
            let html = if content {
                "<style>body{margin:0}#image{display:block;content:url(frame.gif);width:20px;height:10px}</style><div id=image></div>"
            } else {
                "<style>body{margin:0}#image{display:block;width:20px;height:10px}</style><img id=image>"
            };
            let mut doc = crate::parse_html(html);
            let id = doc.get_element_by_id("image").unwrap();
            let first = Arc::new(vec![0; 20 * 10 * 4]);
            let second = Arc::new(vec![255; 20 * 10 * 4]);
            let animation = crate::images::AnimatedImage {
                intrinsic_width: 20, intrinsic_height: 10, width: 20, height: 10,
                frames: vec![
                    crate::images::AnimatedImageFrame { pixels: first.clone(), duration_ms: 10 },
                    crate::images::AnimatedImageFrame { pixels: second.clone(), duration_ms: 10 },
                ],
                source_bytes: None, fully_decoded: true, pending_decode: None, _live: Default::default(),
            };
            let start = Instant::now();
            let base_url = doc.base_url.clone();
            let node = doc.find_webcore_mut(id).unwrap();
            if content {
                crate::types::reconcile_content_image(node, &base_url);
                let image = node.content_image.as_mut().expect("CSS replacement lane");
                image.set_decoded(crate::html::DecodedImage::Animated(animation));
                image.animated_image_last_tick = Some(start);
            } else {
                node.resolved_src = "https://example.test/frame.gif".into();
                node.image_width = 20;
                node.image_height = 10;
                node.image_data_width = 20;
                node.image_data_height = 10;
                node.image_data = Some(first);
                node.animated_image = Some(animation);
                node.animated_image_last_tick = Some(start);
            }
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 200.0;
            doc.reevaluate_stylesheet_media(320.0, 200.0);
            engine.layout(&mut doc, 320.0);
            assert!(!doc.style_dirty);
            assert!(!doc.needs_animation_frame);
            (doc, engine, id, start, second)
        }
        
        fn pending_raster_resize(doc: &mut Document, engine: &mut LayoutEngine) -> GeometryPreparation {
            let old_rect = doc.root.layout.border_rect;
            let old_generation = doc.layout_generation;
            // Match the viewport owner's settled-resize preparation without sizing:
            // document metadata moves to the new viewport while old geometry stays live.
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            engine.viewport_w = 480.0;
            engine.viewport_h = 200.0;
            doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                480.0, 200.0, crate::css::color_scheme_preference(), true);
            assert_eq!((doc.viewport_w, doc.viewport_h), (480.0, 200.0));
            assert!(!doc.style_dirty, "fixture must retain settled clean-style provenance");
            let job = match GeometryPreparation::start_prepared_resize(doc, engine, 480.0, 200.0, None) {
                ResizePreparationStart::Pending(job) => job,
                _ => panic!("static-style raster fixture must enter geometry worker"),
            };
            assert!(!job.inputs.initial);
            assert!(job.inputs.settlement.is_none());
            assert!(job.inputs.resize_source.is_some());
            assert!(job.prepared_resize.is_some());
            assert_eq!(doc.root.layout.border_rect, old_rect, "pending job must retain old geometry");
            assert_eq!(doc.layout_generation, old_generation);
            job
        }
        
        #[test]
        fn stable_resize_preserves_late_native_and_content_animated_raster_frames() {
            for content in [false, true] {
                for fallback in [false, true] {
                    let (mut doc, mut engine, id, start, second) = resize_raster_fixture(content);
                    let generation = doc.layout_generation;
                    let calls = engine.layout_call_count();
                    let mut job = pending_raster_resize(&mut doc, &mut engine);
                    assert_eq!(engine.layout_call_count(), calls, "owner must not size at staging");
                    // Exercise real pixel-only advancement AFTER the worker snapshot.
                    // Even if the worker finishes early, its publication is not polled yet.
                    let tick = doc.tick_animated_images_in_viewport_detailed(
                        start + Duration::from_millis(15), 0.0, 200.0);
                    assert!(tick.changed_any, "content={content}");
                    assert!(!doc.style_dirty);
                    assert!(!doc.needs_animation_frame);
                    let node = doc.find_webcore(id).unwrap();
                    let (frame, last_tick, pixels) = if content {
                        let image = node.content_image.as_ref().unwrap();
                        (image.animated_image_frame, image.animated_image_last_tick,
                            image.image_data.as_ref().unwrap().clone())
                    } else {
                        (node.animated_image_frame, node.animated_image_last_tick,
                            node.image_data.as_ref().unwrap().clone())
                    };
                    assert_eq!(frame, 1);
                    assert_eq!(last_tick, Some(start + Duration::from_millis(10)));
                    assert!(Arc::ptr_eq(&pixels, &second));
                    assert!(job.inputs.matches(&doc, &engine, 480.0, 200.0),
                        "pixel-only advancement must remain admissible");
                    doc.find_webcore_mut(id).unwrap().layout.paint_dirty = true;
                    let result = if fallback {
                        job.finish_staged_synchronously(&mut doc, &mut engine, 480.0, 200.0)
                    } else { finish(&mut job, &mut doc, &mut engine, 480.0, 200.0) };
                    assert_eq!(result, PreparationPoll::Applied, "content={content}, fallback={fallback}");
                    assert_eq!(doc.layout_generation, generation.wrapping_add(1));
                    if !fallback {
                        assert_eq!(engine.layout_call_count(), calls, "publication must not run owner geometry");
                    }
                    let node = doc.find_webcore(id).unwrap();
            if !fallback { assert!(node.layout.paint_dirty); }
                    let (current_frame, current_tick, current_pixels, dimensions) = if content {
                        let image = node.content_image.as_ref().unwrap();
                        assert!(Arc::ptr_eq(&image.animated_image.as_ref().unwrap().frames[1].pixels, &second));
                        (image.animated_image_frame, image.animated_image_last_tick,
                            image.image_data.as_ref().unwrap(), (image.image_width, image.image_height))
                    } else {
                        assert!(Arc::ptr_eq(&node.animated_image.as_ref().unwrap().frames[1].pixels, &second));
                        (node.animated_image_frame, node.animated_image_last_tick,
                            node.image_data.as_ref().unwrap(), (node.image_width, node.image_height))
                    };
                    assert_eq!((current_frame, current_tick), (frame, last_tick));
                    assert_eq!(dimensions, (20, 10));
                    assert!(Arc::ptr_eq(current_pixels, &pixels));
                    assert!(Arc::ptr_eq(current_pixels, &second));
                    let calls_after = engine.layout_call_count();
                    assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 480.0, 200.0),
                        PreparationPoll::Unsupported);
                    assert_eq!(doc.layout_generation, generation.wrapping_add(1));
                    assert_eq!(engine.layout_call_count(), calls_after);
                }
            }
        }
        
        #[test]
        fn stable_resize_normal_stylesheet_handoff_stales_without_consuming_dirtiness() {
            for fallback in [false, true] {
                let (mut doc, mut engine, _, _, _) = resize_raster_fixture(false);
                let slot = doc.document_stylesheets.len();
                let url = "https://example.test/late.css";
                doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                    href: url.into(), media: String::new(),
                });
                let mut job = pending_raster_resize(&mut doc, &mut engine);
                let generation = doc.layout_generation;
                let calls = engine.layout_call_count();
                let mut sheet = crate::css::Stylesheet::default();
                sheet.parse_and_add_author("#image{width:99px}");
                let (sender, receiver) = mpsc::channel();
                sender.send(crate::types::PendingStylesheetResult::fragment(
                    slot, url.into(), sheet, String::new())).unwrap();
                drop(sender);
                doc.pending_stylesheets = Some(receiver);
                assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, Duration::ZERO));
                assert!(doc.style_dirty, "real publication must request a new canonical phase");
                let result = if fallback {
                    job.finish_staged_synchronously(&mut doc, &mut engine, 480.0, 200.0)
                } else { finish(&mut job, &mut doc, &mut engine, 480.0, 200.0) };
                assert_eq!(result, PreparationPoll::Stale);
                assert!(doc.style_dirty);
                assert_eq!(doc.layout_generation, generation);
                assert_eq!(engine.layout_call_count(), calls);
            }
        }
        
        #[test]
        fn stable_resize_late_raster_natural_dimensions_or_source_are_stale() {
            for content in [false, true] {
                for source_change in [false, true] {
                    for fallback in [false, true] {
                        let (mut doc, mut engine, id, _, _) = resize_raster_fixture(content);
                        let mut job = pending_raster_resize(&mut doc, &mut engine);
                        let generation = doc.layout_generation;
                        let calls = engine.layout_call_count();
                        let node = doc.find_webcore_mut(id).unwrap();
                        let old_layout = geometry_reuse_bits(node);
                        if content {
                            let image = node.content_image.as_mut().unwrap();
                            if source_change { image.source = Arc::from("https://example.test/new.gif"); }
                            else { image.image_width = 21; }
                        } else if source_change { node.resolved_src.push_str("?new"); }
                        else { node.image_width = 21; }
                        assert!(!doc.style_dirty, "exercise input proof, not dirtiness");
                        assert!(!job.inputs.matches(&doc, &engine, 480.0, 200.0));
                        let result = if fallback {
                            job.finish_staged_synchronously(&mut doc, &mut engine, 480.0, 200.0)
                        } else { finish(&mut job, &mut doc, &mut engine, 480.0, 200.0) };
                        assert_eq!(result, PreparationPoll::Stale,
                            "content={content}, source={source_change}, fallback={fallback}");
                        assert_eq!(doc.layout_generation, generation);
                        assert_eq!(engine.layout_call_count(), calls);
                        assert_eq!(geometry_reuse_bits(doc.find_webcore(id).unwrap()), old_layout);
                    }
                }
            }
        }
        
        #[test]
        fn stable_resize_raw_source_registry_boundary_and_publication_dirtiness() {
            for fallback in [false, true] {
                let (mut doc, mut engine, _, _, _) = resize_raster_fixture(false);
                let mut job = pending_raster_resize(&mut doc, &mut engine);
                let generation = doc.layout_generation;
                let calls = engine.layout_call_count();
                // Deliberately unsupported raw registry edit: aggregate stays unchanged.
                doc.document_stylesheets.push(crate::types::DocumentStylesheet::Inline {
                    css: Arc::from("#image{width:99px}"), media: String::new(),
                });
                assert!(job.inputs.resize_source.as_ref().unwrap().matches(&doc));
                assert!(job.inputs.matches(&doc, &engine, 480.0, 200.0),
                    "aggregate guard does not promise raw registry authentication");
                // Normal sheet publication sets this bit. Isolate its rejection contract
                // even when the effective aggregate has not changed yet. This does not
                // invoke the stylesheet receiver or test its separate publication API.
                doc.style_dirty = true;
                assert!(!job.inputs.matches(&doc, &engine, 480.0, 200.0));
                let result = if fallback {
                    job.finish_staged_synchronously(&mut doc, &mut engine, 480.0, 200.0)
                } else { finish(&mut job, &mut doc, &mut engine, 480.0, 200.0) };
                assert_eq!(result, PreparationPoll::Stale);
                assert!(doc.style_dirty, "worker must not consume a newer style request");
                assert_eq!(doc.layout_generation, generation);
                assert_eq!(engine.layout_call_count(), calls);
            }
        }
        
    }

    mod prepared_resize_text_parity_tests {
        use super::*;
        use crate::layout::resize_provenance_counts::measure;

        const TEXT_HTML: &str = r#"<!doctype html><style>
            body{margin:0;background:white;color:#18231d;font:16px/22px 'Rune Cache Fixture'}
            p{margin:0}#grid{display:grid;grid-template-columns:1fr 1fr;gap:8px}
            #grid>div{min-width:0;background:#e3edf1;padding:4px}
            #flex{display:flex;flex-wrap:wrap;gap:6px;margin-top:8px}
            #flex>div{flex:1 1 120px;min-width:0;background:#e6f1e3;padding:4px}
            table{width:100%;table-layout:fixed;border-collapse:collapse;margin-top:8px}
            td{width:50%;padding:4px;border:1px solid #56615a;vertical-align:top}
            input,select,button{font:16px/22px 'Rune Cache Fixture';max-width:100%}
            input[type=text]{width:120px}select{width:110px}
        </style>
        <div id=grid><div><p id=wrap>Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda repeated wrapping words.</p></div>
        <div><p id=bidi dir=rtl>ABC 123 &#x05D0;&#x05D1;&#x05D2; xyz 456 &#x05D3;&#x05D4; more mixed text.</p></div></div>
        <div id=flex><div>Flexible <strong>inline emphasis</strong> and several wrapping words.</div>
        <div><input id=field type=text value='Typed value'><input id=check type=checkbox checked>
        <button id=button>Apply changes</button></div></div>
        <table><tbody><tr><td>Table cell wrapping words and numbers 12345 repeated.</td>
        <td><select id=choice><option>First choice</option><option selected>Second choice</option></select>
        More inline text after control.</td></tr></tbody></table>"#;

        fn settled_text(renderer: &mut crate::Renderer, scale: f32) -> (Document, LayoutEngine) {
            let mut doc = crate::parse_html(TEXT_HTML);
            doc.device_pixel_ratio = scale;
            doc.reevaluate_stylesheet_media(640.0, 600.0);
            let id = doc.get_element_by_id("field").unwrap();
            doc.find_webcore_mut(id).unwrap().value_state = Some("Live edited value".into());
            let mut engine = LayoutEngine::new();
            engine.viewport_w = 640.0;
            engine.viewport_h = 600.0;
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            assert!(!doc.style_dirty && !doc.has_dirty_layout());
            assert!(!engine.has_pending_fonts());
            engine.reset_layout_call_count();
            (doc, engine)
        }

        fn resize_text_inputs(doc: &mut Document, engine: &mut LayoutEngine, width: f32) {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            engine.viewport_w = width;
            engine.viewport_h = 600.0;
            doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                width, 600.0, crate::css::color_scheme_preference(), true);
            assert!(!doc.style_dirty);
        }

        fn text_geometry_evidence(doc: &Document) -> [usize; 4] {
            let mut counts = [0; 4];
            visit(&doc.root, &mut |node| {
                counts[0] += node.layout.line_cache.len();
                counts[2] += node.layout.inline_runs.len();
                for line in &node.layout.line_cache {
                    counts[1] += line.char_x.len();
                    counts[3] += line.visual_segments.iter().filter(|segment| segment.level & 1 != 0).count();
                    assert!(line.char_x.iter().all(|x| x.is_finite()));
                }
            });
            assert!(counts[0] > 4 && counts[1] > 20 && counts[2] > 0,
                "fixture must retain real line/run/caret geometry: {counts:?}");
            assert!(counts[3] > 0, "fixture must exercise odd-level BiDi segments");
            let wrap = doc.get_node(doc.get_element_by_id("wrap").unwrap()).unwrap();
            assert!(wrap.layout.line_cache.len() >= 2, "paragraph must actually wrap");
            counts
        }

        fn exact_text_payload(a: &WebCore, b: &WebCore) {
            // Existing oracle compares semantic line geometry/char_x/visual segments,
            // runs, boxes, styles and control state, but deliberately NOT inline_input_key.
            // That key incorporates font-owner cache identity, not geometry semantics.
            assert_geometry_payload_equal(a, b);
            fn extra(a: &WebCore, b: &WebCore) {
                for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                    assert_eq!(a.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        b.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
                }
                for (a, b) in a.layout.inline_runs.iter().zip(&b.layout.inline_runs) {
                    let bits = |metrics: &crate::types::InlineRunMetrics| {
                        [metrics.font_size, metrics.ascent, metrics.line_height,
                            metrics.letter_spacing, metrics.word_spacing].map(f32::to_bits)
                    };
                    assert_eq!(a.metrics.as_ref().map(bits), b.metrics.as_ref().map(bits));
                }
                for (a, b) in a.children.iter().zip(&b.children) { extra(a, b); }
            }
            extra(a, b);
        }

        fn text_pixels(doc: &mut Document, renderer: &mut crate::Renderer,
            width: f32, scale: f32) -> Vec<u8> {
            let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (600.0 * scale) as u32).unwrap();
            renderer.invalidate_display_list();
            renderer.render_in_viewport(doc, &mut pixmap, scale, Some((width, 600.0)));
            assert!(pixmap.pixels().iter().any(|pixel| pixel.red() < 80), "must paint foreground");
            pixmap.data().to_vec()
        }

        #[test]
        fn prepared_resize_text_grid_flex_table_bidi_controls_semantic_geometry_and_pixels() {
            for scale in [1.0, 2.0] {
                // One stable owner used sequentially by both engines and both renders.
                // Worker receives the existing cloned DB/face/metric environment.
                // No system-font discovery and no distinct owner resource mismatch.
                let mut renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let (mut doc, mut engine) = settled_text(&mut renderer, scale);
                let (mut reference, mut sync) = settled_text(&mut renderer, scale);
                assert_eq!(text_geometry_evidence(&doc), text_geometry_evidence(&reference));
                exact_text_payload(&doc.root, &reference.root);
                for width in [360.0, 800.0, 480.0, 640.0] {
                    resize_text_inputs(&mut doc, &mut engine, width);
                    resize_text_inputs(&mut reference, &mut sync, width);
                    let generation = doc.layout_generation;
                    let old_rect = doc.root.layout.border_rect;
                    engine.reset_layout_call_count();
                    let (start, counts) = measure(|| GeometryPreparation::start_prepared_resize(
                        &mut doc, &mut engine, width, 600.0, None));
                    let mut job = match start {
                        ResizePreparationStart::Pending(job) => job,
                        _ => panic!("text fixture declined stable resize: DPR={scale}, width={width}"),
                    };
                    assert_eq!(counts, [0, 0, 1]);
                    assert_eq!(doc.layout_generation, generation);
                    assert_eq!(doc.root.layout.border_rect, old_rect);
                    assert_eq!(engine.layout_call_count(), 0);
                    assert!(!job.inputs.initial && job.inputs.settlement.is_none());
                    assert!(job.inputs.resize_source.is_some() && job.prepared_resize.is_some());
                    let (result, counts) = measure(|| finish(&mut job, &mut doc, &mut engine, width, 600.0));
                    assert_eq!(result, PreparationPoll::Applied);
                    assert_eq!(counts, [0, 0, 0]);
                    assert_eq!(engine.layout_call_count(), 0);
                    assert_eq!(doc.layout_generation, generation.wrapping_add(1));
                    sync.layout(&mut reference, width);
                    assert_eq!(doc.layout_generation, reference.layout_generation);
                    assert_eq!(text_geometry_evidence(&doc), text_geometry_evidence(&reference));
                    exact_text_payload(&doc.root, &reference.root);
                    let actual = text_pixels(&mut doc, &mut renderer, width, scale);
                    let expected = text_pixels(&mut reference, &mut renderer, width, scale);
                    assert_eq!(actual.len(), expected.len());
                    assert!(actual == expected, "DPR={scale}, width={width}, first differing byte={:?}",
                        actual.iter().zip(&expected).position(|(a, b)| a != b));
                    // Rendering must not be what makes otherwise different geometry agree.
                    exact_text_payload(&doc.root, &reference.root);
                }
            }
        }
    }

    fn fixture() -> (Document, LayoutEngine) {
        let mut doc = crate::parse_html("<style>body{margin:0}#box{width:120px;height:80px;overflow:auto}p{margin:0;height:140px}</style><div id=box><p>Wrapped fallback text</p></div><div style='height:600px'>Tail</div>");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        doc.root.layout.layout_dirty = true;
        (doc, engine)
    }

    fn style_source_fixture(rule_count: usize) -> (Document, LayoutEngine) {
        let mut doc = crate::parse_html(r#"<style>
            :root{font-size:20px;--pad:12px;--prefix:'Item '}
            body{margin:0}#basis{width:75%;height:160px;padding:var(--pad)}
            #percent{width:50%;height:50%}img{width:50%;height:auto}
            ol{counter-reset:entry}li{counter-increment:entry}
            li::before{content:var(--prefix) counter(entry) ': ';color:red}
            li::after{content:' end'}input{width:40%}
        </style><div id=basis><div id=percent>Percentage basis</div>
        <img id=image><input id=field value=source><input id=check type=checkbox>
        <select><option id=choice>Selected choice</option></select>
        <ol><li id=item>Wrapped generated text with inherited variables</li></ol></div>"#);
        let id = doc.get_element_by_id("field").unwrap();
        doc.find_webcore_mut(id).unwrap().value_state = Some("Live typed value".into());
        let id = doc.get_element_by_id("check").unwrap();
        doc.find_webcore_mut(id).unwrap().checkedness = true;
        let id = doc.get_element_by_id("choice").unwrap();
        doc.find_webcore_mut(id).unwrap().selectedness = true;
        let id = doc.get_element_by_id("image").unwrap();
        let image = doc.find_webcore_mut(id).unwrap();
        image.image_width = 160;
        image.image_height = 80;
        image.image_data_width = 160;
        image.image_data_height = 80;
        image.selected_source_dimensions = Some(Arc::new(ImageDimensionHints {
            width: Some(CssLength::Px(160.0)), height: Some(CssLength::Px(80.0)),
        }));
        image.image_data = Some(Arc::new(vec![127; 160 * 80 * 4]));
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);

        let mut filler = crate::css::Stylesheet::default();
        filler.parse_and_add_author(".absent-geometry-fixture{width:13px}");
        assert!(doc.stylesheet.rules.len() < rule_count);
        doc.stylesheet.rules.resize(rule_count, filler.rules[0].clone());
        doc.stylesheet.rebuild_index();
        let url = "https://fixture.invalid/geometry.css".to_owned();
        doc.linked_stylesheets.push((url.clone(), String::new()));
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: String::new(),
        });
        doc.loaded_linked_stylesheets.insert(url, doc.stylesheet.clone());
        doc.loaded_stylesheet_slots.insert(0, doc.stylesheet.clone());
        doc.pending_stylesheet_base = Some(doc.stylesheet.clone());
        doc.inline_stylesheet_cache.insert(1, crate::types::CachedInlineStylesheet {
            source: Arc::from(".absent-geometry-fixture{width:13px}"),
            base_url: doc.base_url.clone(), sheet: Arc::new(filler),
        });
        doc.async_inline_stylesheet_slots.insert(2);
        doc.dynamic_style_slots.insert(7, Some(1));
        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
        (doc, engine)
    }

    fn assert_geometry_payload_equal(a: &WebCore, b: &WebCore) {
        assert_eq!((a.node_id, &a.tag, &a.text), (b.node_id, &b.tag, &b.text));
        assert_eq!(a.attributes, b.attributes);
        assert_eq!(a.style, b.style);
        assert_eq!(a.value_state, b.value_state);
        assert_eq!((a.checkedness, a.selectedness), (b.checkedness, b.selectedness));
        assert_eq!((a.image_width, a.image_height, a.image_data_width, a.image_data_height),
            (b.image_width, b.image_height, b.image_data_width, b.image_data_height));
        assert_eq!(a.selected_source_dimensions, b.selected_source_dimensions);
        match (&a.image_data, &b.image_data) {
            (Some(a), Some(b)) => assert!(Arc::ptr_eq(a, b)),
            (None, None) => {},
            _ => panic!("image presence changed"),
        }
        let (a_layout, b_layout) = (&a.layout, &b.layout);
        assert_eq!(a_layout.content_rect, b_layout.content_rect);
        assert_eq!(a_layout.padding_rect, b_layout.padding_rect);
        assert_eq!(a_layout.border_rect, b_layout.border_rect);
        assert_eq!(a_layout.margin_rect, b_layout.margin_rect);
        assert_eq!(a_layout.box_fragments, b_layout.box_fragments);
        assert_eq!(a_layout.baseline.to_bits(), b_layout.baseline.to_bits());
        assert_eq!((a_layout.scroll_width, a_layout.scroll_height),
            (b_layout.scroll_width, b_layout.scroll_height));
        assert_eq!(a_layout.line_cache.len(), b_layout.line_cache.len());
        for (a, b) in a_layout.line_cache.iter().zip(&b_layout.line_cache) {
            assert_eq!((a.text_start, a.text_length, a.has_clamped_continuation),
                (b.text_start, b.text_length, b.has_clamped_continuation));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset].map(f32::to_bits));
            assert_eq!(a.char_x, b.char_x);
            assert_eq!(format!("{:?}", a.visual_segments), format!("{:?}", b.visual_segments));
        }
        assert_eq!(a_layout.inline_runs.len(), b_layout.inline_runs.len());
        for (a, b) in a_layout.inline_runs.iter().zip(&b_layout.inline_runs) {
            assert_eq!((a.text_offset, a.length, &a.path), (b.text_offset, b.length, &b.path));
            assert_eq!(a.style, b.style);
            assert_eq!(a.metrics.map(|m| [m.font_size, m.ascent, m.line_height].map(f32::to_bits)),
                b.metrics.map(|m| [m.font_size, m.ascent, m.line_height].map(f32::to_bits)));
        }
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) {
            assert_geometry_payload_equal(a, b);
        }
    }

    fn assert_no_geometry_style_sources(doc: &Document) {
        assert!(doc.stylesheet.rules.is_empty());
        assert!(doc.stylesheet.variables.is_empty());
        assert!(doc.linked_stylesheets.is_empty());
        assert!(doc.document_stylesheets.is_empty());
        assert!(doc.loaded_linked_stylesheets.is_empty());
        assert!(doc.loaded_stylesheet_slots.is_empty());
        assert!(doc.inline_stylesheet_cache.is_empty());
        assert!(doc.async_inline_stylesheet_slots.is_empty());
        assert!(doc.dynamic_style_slots.is_empty());
        assert!(doc.pending_stylesheet_base.is_none());
    }

    #[test]
    fn geometry_clone_preserves_ordinary_clone_sources_and_live_payload() {
        let (doc, _) = style_source_fixture(1_024);
        let full = doc.clone();
        let lean = doc.clone_for_geometry();
        assert!(doc.get_node(doc.get_element_by_id("check").unwrap()).unwrap().checkedness);
        assert!(doc.get_node(doc.get_element_by_id("choice").unwrap()).unwrap().selectedness);
        assert_eq!(doc.get_node(doc.get_element_by_id("basis").unwrap()).unwrap()
            .layout.resolved_pad_left, 12.0);
        assert_no_geometry_style_sources(&lean);
        assert_geometry_payload_equal(&doc.root, &full.root);
        assert_geometry_payload_equal(&doc.root, &lean.root);
        assert_eq!(full.stylesheet.rules.len(), 1_024);
        assert_eq!(full.stylesheet.variables, doc.stylesheet.variables);
        assert_eq!(full.linked_stylesheets, doc.linked_stylesheets);
        assert_eq!(full.document_stylesheets, doc.document_stylesheets);
        assert_eq!(full.loaded_linked_stylesheets.values().next().unwrap().rules.len(), 1_024);
        assert_eq!(full.loaded_stylesheet_slots[&0].rules.len(), 1_024);
        assert_eq!(full.pending_stylesheet_base.as_ref().unwrap().rules.len(), 1_024);
        assert_eq!(full.async_inline_stylesheet_slots, doc.async_inline_stylesheet_slots);
        assert_eq!(full.dynamic_style_slots, doc.dynamic_style_slots);
        let cached = &full.inline_stylesheet_cache[&1];
        let original = &doc.inline_stylesheet_cache[&1];
        assert_eq!(cached.base_url, original.base_url);
        assert!(Arc::ptr_eq(&cached.source, &original.source));
        assert!(Arc::ptr_eq(&cached.sheet, &original.sheet));
        let mut isolated = full;
        isolated.stylesheet.rules.last_mut().unwrap().original_selector.push_str(" changed");
        isolated.loaded_stylesheet_slots.get_mut(&0).unwrap().rules.clear();
        assert_eq!(doc.stylesheet.rules.last().unwrap().original_selector,
            ".absent-geometry-fixture");
        assert_eq!(doc.loaded_stylesheet_slots[&0].rules.len(), 1_024);
    }

    #[test]
    fn geometry_lean_large_sources_match_full_geometry_and_diagnostic_counts() {
        struct RestorePerf(bool);
        impl Drop for RestorePerf {
            fn drop(&mut self) {
                if !self.0 { super::super::perf::disable(); }
            }
        }
        let _restore = RestorePerf(super::super::perf::is_enabled());
        super::super::perf::enable();
        let (doc, engine) = style_source_fixture(40_000);
        let item = doc.get_node(doc.get_element_by_id("item").unwrap()).unwrap();
        assert!(item.style.before_content.contains("Item"));
        assert!(item.style.before_content.contains('1'));
        assert!(!item.style.after_content.is_empty());
        assert!(!item.style.counter_increment.is_empty());
        assert_eq!(doc.get_node(doc.get_element_by_id("field").unwrap()).unwrap()
            .value_state.as_deref(), Some("Live typed value"));
        let mut first_width = None;
        for (width, height) in [(320.0, 240.0), (500.0, 280.0)] {
            let mut full = doc.clone();
            let mut lean = doc.clone_for_geometry();
            assert_no_geometry_style_sources(&lean);
            let mut reference = LayoutEngine::new();
            reference.viewport_w = width;
            reference.viewport_h = height;
            reference.root_font_px = engine.root_font_px;
            reference.scale = engine.scale;
            reference.last_geometry_viewport_h = engine.last_geometry_viewport_h;
            reference.initial_layout_done = engine.initial_layout_done;
            reference.layout_geometry(&mut full, width, engine.root_font_px);
            let full_counts = super::super::perf::counters();
            reference.layout_geometry_with_rule_count(&mut lean, width,
                engine.root_font_px, doc.stylesheet.rules.len());
            let lean_counts = super::super::perf::counters();
            assert_geometry_payload_equal(&full.root, &lean.root);
            assert_eq!(full.layout_generation, lean.layout_generation);
            assert_eq!((full_counts.node_count, full_counts.rule_count,
                full_counts.layout_calls, full_counts.layout_skipped,
                full_counts.intrinsic_calls, full_counts.max_depth),
                (lean_counts.node_count, lean_counts.rule_count,
                lean_counts.layout_calls, lean_counts.layout_skipped,
                lean_counts.intrinsic_calls, lean_counts.max_depth));
            assert_eq!(lean_counts.rule_count, 40_000);
            assert!(lean_counts.node_count > 0);
            let percent = lean.get_node(lean.get_element_by_id("percent").unwrap()).unwrap();
            assert!((percent.layout.content_rect.h - 80.0).abs() < 0.01);
            if let Some(previous) = first_width {
                assert!(percent.layout.content_rect.w > previous);
            } else {
                first_width = Some(percent.layout.content_rect.w);
            }
        }
    }

    #[test]
    fn geometry_worker_lean_snapshot_commits_resize_without_losing_source_maps() {
        let (mut doc, mut engine) = style_source_fixture(1_024);
        let mut full = doc.clone();
        let mut reference = LayoutEngine::new();
        reference.viewport_w = 500.0;
        reference.viewport_h = 280.0;
        reference.root_font_px = engine.root_font_px;
        reference.scale = engine.scale;
        reference.last_geometry_viewport_h = engine.last_geometry_viewport_h;
        reference.initial_layout_done = engine.initial_layout_done;
        reference.layout_geometry(&mut full, 500.0, engine.root_font_px);
        let mut job = GeometryPreparation::start(&doc, &engine, 500.0, 280.0, None).unwrap();
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 500.0, 280.0), PreparationPoll::Applied);
        assert_geometry_payload_equal(&doc.root, &full.root);
        assert_eq!(doc.stylesheet.rules.len(), 1_024);
        assert_eq!(doc.loaded_stylesheet_slots[&0].rules.len(), 1_024);
        assert_eq!(doc.loaded_linked_stylesheets.values().next().unwrap().rules.len(), 1_024);
        assert!(doc.pending_stylesheet_base.is_some());
        assert_eq!(doc.inline_stylesheet_cache.len(), 1);
    }

    #[test]
    #[ignore = "manual same-binary full versus lean Document capture benchmark"]
    fn benchmark_geometry_document_capture_full_vs_lean() {
        use std::hint::black_box;
        let (doc, _) = style_source_fixture(40_000);
        assert_geometry_payload_equal(&doc.root, &doc.clone_for_geometry().root);
        for iterations in [3, 10] {
            let mut capture = [Duration::ZERO; 2];
            let mut disposal = [Duration::ZERO; 2];
            for iteration in 0..iterations {
                // Alternate order; separately account for owner-thread destruction.
                for lean in if iteration % 2 == 0 { [false, true] } else { [true, false] } {
                    let started = Instant::now();
                    let snapshot = if lean { black_box(&doc).clone_for_geometry() }
                        else { black_box(&doc).clone() };
                    black_box(&snapshot);
                    capture[usize::from(lean)] += started.elapsed();
                    assert_eq!(snapshot.stylesheet.rules.len(), if lean { 0 } else { 40_000 });
                    let started = Instant::now();
                    drop(snapshot);
                    disposal[usize::from(lean)] += started.elapsed();
                }
            }
            eprintln!("Document capture only: rules=40000 loaded_url_maps=1 loaded_slot_maps=1 pending_base=1 iterations={iterations} full_capture={:?} lean_capture={:?} full_drop={:?} lean_drop={:?}",
                capture[0], capture[1], disposal[0], disposal[1]);
        }
    }

    #[test]
    #[ignore = "manual same-binary run-style clone versus sharing capture benchmark"]
    fn benchmark_geometry_run_style_capture_clone_vs_share() {
        use std::hint::black_box;
        let mut node = validation_node();
        crate::css::apply_property(Arc::make_mut(&mut node.style),
            "font-family", &"Geometry Capture Family ".repeat(32));
        crate::css::apply_property(Arc::make_mut(&mut node.style),
            "box-shadow", "1px 2px 3px red");
        assert!(node.style.rare.is_some());
        let node_style = node.style;
        let equal = node_style.as_ref().clone();
        let mut unequal_display = equal.clone();
        unequal_display.box_.display = if equal.box_.display == Display::Block {
            Display::Inline
        } else { Display::Block };
        let mut unequal_value = equal.clone();
        // Equal-length family mismatch exercises the new cheap field guard;
        // the rare mismatch below still requires the final full comparison.
        unequal_value.font.font_family.pop();
        unequal_value.font.font_family.push('X');
        let mut unequal_color = equal.clone();
        unequal_color.text.color = crate::types::Color::TRANSPARENT;
        let mut unequal_size = equal.clone();
        unequal_size.font.font_size = CssLength::Px(19.0);
        let mut unequal_rare = equal.clone();
        crate::css::apply_property(&mut unequal_rare, "box-shadow", "1px 2px 3px blue");
        for (scenario, style, expected_shared) in [
            ("equal", equal, true),
            ("unequal_display", unequal_display, false),
            ("unequal_same_display", unequal_value, false),
            ("unequal_color", unequal_color, false),
            ("unequal_font_size", unequal_size, false),
            ("unequal_rare_full_guard", unequal_rare, false),
        ] {
            let styles = vec![style; 64];
            for repetitions in [128usize, 1024] {
                let mut capture = [Duration::ZERO; 2];
                let mut disposal = [Duration::ZERO; 2];
                let mut shared_count = 0usize;
                RUN_STYLE_DEEP_CLONES.with(|count| count.set(0));
                for iteration in 0..repetitions {
                    for sharing in if iteration % 2 == 0 { [false, true] } else { [true, false] } {
                        if sharing {
                            let started = Instant::now();
                            let snapshot: Vec<_> = black_box(&styles).iter()
                                .map(|style| capture_run_style(black_box(style), black_box(&node_style)))
                                .collect();
                            black_box(&snapshot);
                            capture[1] += started.elapsed();
                            for (saved, live) in snapshot.iter().zip(&styles) {
                                assert!(saved.as_ref() == live);
                                if let RunStyleInput::Shared(saved) = saved {
                                    assert!(Arc::ptr_eq(saved, &node_style));
                                    shared_count += 1;
                                }
                            }
                            let started = Instant::now();
                            drop(snapshot);
                            disposal[1] += started.elapsed();
                        } else {
                            let started = Instant::now();
                            let snapshot: Vec<ComputedStyle> = black_box(&styles).iter()
                                .map(|style| ComputedStyle::clone(black_box(style))).collect();
                            black_box(&snapshot);
                            capture[0] += started.elapsed();
                            assert!(snapshot.iter().zip(&styles).all(|(saved, live)| saved == live));
                            let started = Instant::now();
                            drop(snapshot);
                            disposal[0] += started.elapsed();
                        }
                    }
                }
                let operations = repetitions * styles.len();
                let deep_clones = RUN_STYLE_DEEP_CLONES.with(|count| count.get());
                assert_eq!(shared_count, if expected_shared { operations } else { 0 });
                assert_eq!(deep_clones, if expected_shared { 0 } else { operations });
                // These are exact representation/payload counts, not allocator totals.
                eprintln!("run_style_capture scenario={scenario} repetitions={repetitions} operations={operations} baseline_capture={:?} sharing_capture={:?} baseline_drop={:?} sharing_drop={:?} baseline_deep_clones={operations} sharing_deep_clones={deep_clones} shared_arc_clones={shared_count} baseline_vector_bytes={} sharing_vector_bytes={} baseline_font_family_bytes_copied={} sharing_font_family_bytes_copied={} baseline_rare_boxes_cloned={operations} sharing_rare_boxes_cloned={deep_clones}",
                    capture[0], capture[1], disposal[0], disposal[1],
                    styles.len() * std::mem::size_of::<ComputedStyle>(),
                    styles.len() * std::mem::size_of::<RunStyleInput>(),
                    operations * styles[0].font.font_family.len(), deep_clones * styles[0].font.font_family.len());
            }
        }
    }

    #[test]
    #[ignore = "manual same-binary borrowed versus allocating validation benchmark"]
    fn benchmark_borrowed_node_validation_against_allocating() {
        use std::hint::black_box;
        let (doc, _engine) = fixture();
        let mut nodes = Vec::new();
        let mut pending = vec![&doc.root];
        while let Some(node) = pending.pop() {
            nodes.push(node);
            pending.extend(node.children.iter().rev());
        }
        let inputs: Vec<_> = nodes.iter().map(|node| NodeInput::new(node)).collect();
        for (input, node) in inputs.iter().zip(&nodes) {
            assert_validation_parity(input, node, true, "benchmark reference node");
        }
        for iterations in [100usize, 1000] {
            let start = Instant::now();
            let mut borrowed_matches = 0usize;
            for _ in 0..iterations {
                for (input, node) in inputs.iter().zip(&nodes) {
                    borrowed_matches += usize::from(black_box(
                        black_box(input).matches(black_box(*node))));
                }
            }
            let borrowed_elapsed = start.elapsed();
            let start = Instant::now();
            let mut allocating_matches = 0usize;
            for _ in 0..iterations {
                for (input, node) in inputs.iter().zip(&nodes) {
                    let input = black_box(input);
                    let node = black_box(*node);
                    allocating_matches += usize::from(black_box(
                        Arc::ptr_eq(&input.style, &node.style) && *input == NodeInput::new(node)));
                }
            }
            let allocating_elapsed = start.elapsed();
            assert_eq!(black_box(borrowed_matches), black_box(allocating_matches));
            assert_eq!(borrowed_matches, nodes.len() * iterations);
            eprintln!("validation benchmark: nodes={} iterations={} borrowed={:?} allocating={:?}",
                nodes.len(), iterations, borrowed_elapsed, allocating_elapsed);
        }
    }

    // Ignored next-batch work diagnostic: no timing or expected worker penalty.
    mod resize_shape_work_diagnostic {
        use super::*;
        use super::super::super::inline_layout::take_inline_shape_work_for_test;

        type Sample = (std::thread::ThreadId, [usize; 4]);

        struct Observer(Option<mpsc::Sender<Sample>>);
        impl Observer {
            fn enter(sender: mpsc::Sender<Sample>) -> Self {
                Self(GEOMETRY_INLINE_WORK_OBSERVER.with(|slot| slot.replace(Some(sender))))
            }
        }
        impl Drop for Observer {
            fn drop(&mut self) {
                GEOMETRY_INLINE_WORK_OBSERVER.with(|slot| *slot.borrow_mut() = self.0.take());
            }
        }

        struct Observation {
            width: f32,
            document: Document,
            pixels: Vec<u8>,
            executor: std::thread::ThreadId,
            // Buffer shapes, shape-cache hits, full resource scans, layout_box calls.
            work: [usize; 4],
        }

        fn run(source: &Document, worker: bool) -> Vec<Observation> {
            let mut doc = source.clone();
            let mut renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut renderer.font_system);
            engine.viewport_h = 200.0;
            doc.reevaluate_stylesheet_media(640.0, 200.0);
            engine.layout(&mut doc, 640.0);
            assert!(!doc.style_dirty && !doc.has_dirty_layout() && !engine.has_pending_fonts());
            assert!(doc.stylesheet.font_faces.is_empty(), "isolate fixed installed-font geometry");
            let (sender, receiver) = mpsc::channel();
            let _observer = worker.then(|| Observer::enter(sender));
            let mut observations = Vec::new();
            for width in [480.0, 640.0, 480.0, 640.0] {
                let generation = doc.layout_generation;
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.viewport_w = width;
                engine.viewport_h = 200.0;
                doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                    width, 200.0, crate::css::color_scheme_preference(), true);
                assert!(!doc.style_dirty, "fixture must retain authentic resize provenance");
                engine.reset_layout_call_count();
                let (sample, counts) = super::super::super::resize_provenance_counts::measure(|| {
                    if worker {
                        let mut job = match GeometryPreparation::start_prepared_resize(
                            &mut doc, &mut engine, width, 200.0, None) {
                            ResizePreparationStart::Pending(job) => job,
                            _ => panic!("diagnostic requires the actual resize worker path"),
                        };
                        assert_eq!(doc.layout_generation, generation);
                        assert_eq!(finish(&mut job, &mut doc, &mut engine, width, 200.0),
                            PreparationPoll::Applied);
                        let sample = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
                        assert_ne!(sample.0, std::thread::current().id(),
                            "synchronous spawn-failure fallback is not a worker sample");
                        assert_eq!(engine.layout_call_count(), 0);
                        sample
                    } else {
                        let prepared = engine.prepare_layout_styles(&mut doc, width, false, None).unwrap();
                        let _ = take_inline_shape_work_for_test(); // counts only; retain all caches
                        engine.finish_prepared_layout(&mut doc, prepared);
                        let [shapes, hits, scans] = take_inline_shape_work_for_test();
                        assert!(engine.layout_call_count() > 0);
                        (std::thread::current().id(), [shapes, hits, scans, engine.layout_call_count()])
                    }
                });
                assert_eq!(counts, [0, 0, 1], "one canonical prepare, no repeated cascade");
                assert_eq!(doc.layout_generation, generation + 1);
                assert!(sample.1[3] > 0, "count executing-thread geometry, not owner zero");
                observations.push(Observation {
                    width, document: doc.clone(), pixels: Vec::new(),
                    executor: sample.0, work: sample.1,
                });
            }
            // Record only after the whole geometry sequence. Painting another
            // FontSystem between steps must not evict the warm owner's TLS cache.
            for observation in &mut observations {
                let mut pixmap = tiny_skia::Pixmap::new(observation.width as u32, 200).unwrap();
                renderer.invalidate_display_list();
                renderer.render_in_viewport(&mut observation.document, &mut pixmap, 1.0,
                    Some((observation.width, 200.0)));
                assert!(pixmap.pixels().iter().any(|pixel| pixel.red() < 240));
                observation.pixels = pixmap.data().to_vec();
            }
            observations
        }

        #[test]
        #[ignore = "next-batch diagnostic: exact work counts and pixels; run alone with --nocapture"]
        fn stable_resize_owner_worker_text_and_textfree_work() {
            const STYLE: &str = "body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}.row{min-height:48px;background:#def}#fluid{width:75%}#fixed{width:180px;background:#bcd}";
            const TEXT: &str = "Repeated neutral wrapping words office 123 repeated neutral wrapping words";
            for text in [false, true] {
                let content = if text { TEXT } else { "" };
                let source = crate::parse_html(&format!(
                    "<!doctype html><style>{STYLE}</style><div id=fluid class=row>{content}</div><div id=fixed class=row>{content}</div>"));
                // Entire runs, not interleaved layouts using different font
                // owners on one TLS thread. Work counts, not a timing A/B.
                let owner = run(&source, false);
                let worker = run(&source, true);
                assert_eq!(owner.len(), worker.len());
                for (step, (a, b)) in owner.iter().zip(&worker).enumerate() {
                    assert_eq!(a.width, b.width);
                    assert_geometry_payload_equal(&a.document.root, &b.document.root);
                    assert_eq!(a.document.layout_generation, b.document.layout_generation);
                    assert_eq!([a.document.scroll_x, a.document.scroll_y].map(f32::to_bits),
                        [b.document.scroll_x, b.document.scroll_y].map(f32::to_bits));
                    assert_eq!(a.pixels, b.pixels, "text={text}, step={step}");
                    if !text {
                        assert_eq!(&a.work[..2], &[0, 0]);
                        assert_eq!(&b.work[..2], &[0, 0]);
                    }
                    eprintln!("resize_shape_work text={text} step={step} width={} owner_thread={:?} worker_thread={:?} owner={:?} worker={:?} columns=buffer_shapes,shape_hits,resource_scans,layout_box_calls",
                        a.width, a.executor, b.executor, a.work, b.work);
                }
                if text {
                    assert!(owner.iter().any(|sample| sample.work[0] + sample.work[1] > 0));
                    assert!(worker.iter().any(|sample| sample.work[0] + sample.work[1] > 0));
                }
            }
        }
    }

    fn finish(job: &mut GeometryPreparation, doc: &mut Document, engine: &mut LayoutEngine,
        width: f32, height: f32) -> PreparationPoll {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = job.poll(doc, engine, width, height);
            if result != PreparationPoll::Pending { return result; }
            assert!(Instant::now() < deadline, "geometry worker timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn initial_fixture(html: &str, width: f32) -> (Document, LayoutEngine) {
        // parse_html supplies the canonical cascade; no geometry has run.
        let mut doc = crate::parse_html(html);
        doc.viewport_w = width;
        doc.viewport_h = 200.0;
        doc.stylesheet.set_media_environment(width, 200.0, doc.device_pixel_ratio);
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        (doc, engine)
    }

    #[test]
    fn private_geometry_index_deferral_styles_geometry_pixels_dpr_1_2() {
        struct Probe(bool, Option<Arc<std::sync::atomic::AtomicUsize>>);
        impl Drop for Probe {
            fn drop(&mut self) {
                PRIVATE_INDEX_BASELINE.with(|flag| flag.set(self.0));
                PRIVATE_INDEX_BUILDS.with(|probe| *probe.borrow_mut() = self.1.take());
            }
        }
        let sources = [
            "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{width:200px}#leaf{background:blue}#leaf::before{content:'prefix '}</style><div id=panel>Inline<div id=leaf>Neutral text</div>tail</div>",
            "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:400px}.step{container-type:inline-size;width:80px}#leaf{width:40px;height:24px;background:blue}@container(min-width:200px){.step{width:300px}#leaf{width:180px;background:red}}</style><div id=panel><div class=step><div class=step><div class=step><div class=step><div id=leaf>Four steps</div></div></div></div></div></div>",
        ];
        for (case, html) in sources.iter().enumerate() {
            let (source, _) = initial_fixture(html, 640.0);
            let leaf = source.get_element_by_id("leaf").unwrap();
            for scale in [1.0, 2.0] {
                let run = |baseline: bool, synchronous: bool| {
                    let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                    let _probe = Probe(PRIVATE_INDEX_BASELINE.with(|flag| flag.replace(baseline)),
                        PRIVATE_INDEX_BUILDS.with(|probe| probe.replace(Some(builds.clone()))));
                    let mut doc = source.clone();
                    doc.device_pixel_ratio = scale;
                    doc.stylesheet.set_media_environment(640.0, 200.0, scale);
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    let mut engine = LayoutEngine::new();
                    engine.viewport_h = 200.0;
                    engine.scale = scale;
                    engine.font_system = Some(&mut renderer.font_system);
                    assert!(!engine.defer_geometry_node_index);
                    if synchronous {
                        engine.geometry_index_builds = Some(builds.clone());
                        engine.layout_after_full_cascade(&mut doc, 640.0);
                    } else {
                        let mut job = GeometryPreparation::start_initial_after_full_cascade(
                            &mut doc, &mut engine, 640.0, 200.0, None).unwrap();
                        assert_eq!(finish(&mut job, &mut doc, &mut engine, 640.0, 200.0), PreparationPoll::Applied);
                        assert_eq!(engine.layout_call_count(), 0, "publication must not redo geometry");
                        assert!(!engine.defer_geometry_node_index, "owner must retain synchronous index policy");
                    }
                    assert_eq!(doc.get_node(leaf).unwrap().attributes.get("id").map(String::as_str), Some("leaf"));
                    doc.find_webcore_mut(leaf).unwrap().data.insert("lookup-proof".into(), "live".into());
                    assert_eq!(doc.get_node(leaf).unwrap().data.get("lookup-proof").map(String::as_str), Some("live"));
                    let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    (doc, pixels, builds.load(Ordering::Relaxed))
                };
                let actual = run(false, false);
                let baseline = run(true, false);
                let synchronous = run(false, true);
                assert_eq!(actual.2, 0, "private index builds case={case} DPR={scale}");
                assert_eq!(baseline.2 as u64, baseline.0.layout_generation,
                    "forced baseline must actually rebuild once per geometry pass");
                assert!(baseline.2 > 0);
                assert_eq!(synchronous.2 as u64, synchronous.0.layout_generation);
                assert_eq!(actual.0.layout_generation, baseline.0.layout_generation);
                assert_eq!(actual.0.layout_generation, synchronous.0.layout_generation);
                if case == 1 { assert_eq!(actual.0.layout_generation, 1, "container chain resolves during one layout"); }
                for reference in [&baseline, &synchronous] {
                    assert_geometry_payload_equal(&actual.0.root, &reference.0.root);
                    assert_eq!(actual.0.prev_styles, reference.0.prev_styles);
                    assert_eq!(actual.0.transition_style_refs, reference.0.transition_style_refs);
                    assert_eq!(actual.1.data().len(), reference.1.data().len());
                    assert!(actual.1.data() == reference.1.data(),
                        "case={case} DPR={scale} pixel firstdiff={:?}",
                        actual.1.data().iter().zip(reference.1.data()).position(|(a, b)| a != b));
                }
            }
        }
    }

    #[test]
    fn private_geometry_index_deferral_stale_inputs_do_not_publish() {
        let html = "<style>body{margin:0}#panel{container-type:inline-size;width:240px}@container(min-width:100px){#leaf{width:80px}}</style><div id=panel><div id=leaf>Text</div></div>";
        for mutation in 0..3 {
            let (mut doc, mut engine) = initial_fixture(html, 320.0);
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let mut job = GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            let generation = doc.layout_generation;
            match mutation {
                0 => doc.find_webcore_mut(leaf).unwrap().text.push_str(" changed"),
                1 => doc.stylesheet.rules.reverse(),
                _ => doc.find_webcore_mut(leaf).unwrap().image_width = 99,
            }
            let before = doc.root.clone();
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
            assert_geometry_payload_equal(&doc.root, &before);
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(engine.layout_call_count(), 0);
            assert!(!engine.defer_geometry_node_index);
            assert_eq!(doc.get_node(leaf).unwrap().node_id, leaf);
        }
    }

    #[test]
    fn private_geometry_index_deferral_preserves_runtime_component_admission() {
        let (mut component_doc, mut component_engine) = initial_fixture("<x-probe>Component</x-probe>", 320.0);
        component_engine.component_registry.register("x-probe",
            Arc::new(|_, _| panic!("excluded component must not be measured")),
            Arc::new(|_, _, _, _, _, _, _| panic!("excluded component must not be painted")));
        assert!(GeometryPreparation::start_initial_after_full_cascade(
            &mut component_doc, &mut component_engine, 320.0, 200.0, None).is_none());
        assert!(!component_engine.defer_geometry_node_index);
        for html in [
            "<style>@keyframes spin{to{opacity:.5}}#leaf{animation:spin 1s infinite}</style><div id=leaf>Animated</div>",
            "<svg><rect width=10 height=10><animate attributeName=opacity from=0 to=1 dur=1s repeatCount=indefinite/></rect></svg>",
        ] {
            let (mut doc, mut engine) = initial_fixture(html, 320.0);
            assert!(GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).is_none());
            assert!(!engine.defer_geometry_node_index);
        }
        let (mut doc, mut engine) = initial_fixture("<div id=leaf>Runtime</div>", 320.0);
        let leaf = doc.get_element_by_id("leaf").unwrap();
        doc.animation_overrides.insert(leaf, vec![("opacity".into(), ".5".into())]);
        assert!(GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).is_none());
        assert!(!engine.defer_geometry_node_index);
    }

    #[test]
    fn initial_geometry_installs_delivered_fonts_before_capture_and_matches_canonical_geometry() {
        let html = "<style>body{margin:0}p{margin:0;font:20px/24px 'Initial Completed Font','Rune Cache Fixture'}</style><p id=probe>WWii 123 WWii wrapping words</p>";
        let face = || crate::css::FontFaceDecl { family: "Initial Completed Font".into(), ..Default::default() };
        let bytes = include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec();
        let layout = |install: bool| {
            let mut fonts = super::super::inline_layout::cache_test_font_system(true);
            let (mut doc, _) = initial_fixture(html, 320.0);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 200.0;
            engine.font_system = Some(&mut fonts);
            if install {
                engine.queue_ready_font_for_test(face(), bytes.clone());
                assert!(engine.poll_ready_fonts_budgeted(32, std::time::Duration::from_secs(1)));
            }
            engine.layout_after_full_cascade(&mut doc, 320.0);
            doc
        };
        let mut fonts = super::super::inline_layout::cache_test_font_system(true);
        let (mut doc, mut engine) = initial_fixture(html, 320.0);
        engine.font_system = Some(&mut fonts);
        engine.queue_ready_font_for_test(face(), bytes.clone());
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        assert!(job.installed_fonts());
        assert!(!engine.has_font_result_receivers());
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        let installed = layout(true);
        assert_geometry_payload_equal(&doc.root, &installed.root);
        let probe = |doc: &Document| doc.find_webcore(doc.get_element_by_id("probe").unwrap()).unwrap()
            .layout.line_cache.iter().map(|line| line.width.to_bits()).collect::<Vec<_>>();
        assert_ne!(probe(&doc), probe(&layout(false)), "the delivered face must change geometry");
    }

    #[test]
    fn initial_container_rules_without_size_containers_skip_settlement_and_match_canonical_geometry() {
        let inert = [
            "<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}.leaf{width:40px;height:24px}@container(min-width:100px){.leaf{width:180px}}</style><div class=leaf>Text</div>",
            "<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}.leaf{width:40px;height:24px}@container card (inline-size > 10px), (min-height:5px){.leaf{width:180px;container-type:size}}</style><div class=leaf>Text</div>",
        ];
        let live = [
            "<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:240px}.leaf{width:40px;height:24px}@container(min-width:100px){.leaf{width:180px}}</style><div id=panel><div class=leaf>Text</div></div>",
            "<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#panel{container-name:card}.leaf{width:40px;height:24px}@container card{.leaf{width:180px}}</style><div id=panel><div class=leaf>Text</div></div>",
        ];
        for (settles, source) in inert.iter().map(|s| (false, s)).chain(live.iter().map(|s| (true, s))) {
            let mut fonts = super::super::inline_layout::cache_test_font_system(false);
            let (mut doc, mut engine) = initial_fixture(source, 320.0);
            engine.font_system = Some(&mut fonts);
            let mut reference = doc.clone();
            let mut job = GeometryPreparation::start_initial_after_full_cascade_with_visible(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            assert_eq!(job.inputs.settlement.is_some(), settles, "{source}");
            assert_eq!(job.produces_visible_checkpoints(), !settles, "{source}");
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
            let mut reference_engine = LayoutEngine::new();
            reference_engine.viewport_h = 200.0;
            reference_engine.font_system = Some(&mut fonts);
            reference_engine.layout_after_full_cascade(&mut reference, 320.0);
            assert_geometry_payload_equal(&doc.root, &reference.root);
            assert_eq!(doc.layout_generation, reference.layout_generation, "{source}");
        }
    }

    #[test]
    fn initial_container_settlement_worker_matches_canonical_styles_geometry_pixels_and_generations() {
        let sources = [
            "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:80%}.leaf{width:40px;height:24px;background:blue}@container(min-width:400px){.leaf{width:180px;color:white;background:red}}</style><div id=panel><div class=leaf>Text</div></div>",
            "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;container-name:panel;width:80%}#inner{container-type:inline-size;container-name:inner;width:80px;--ink:blue}.leaf{width:40px;height:24px;background:var(--ink)}@container panel (min-width:400px){#inner{width:240px;--ink:red}}@container inner (min-width:150px){.leaf{width:180px;color:white}}</style><div id=panel><div id=inner><div class=leaf>Nested text</div></div></div>",
            "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:400px}.step{container-type:inline-size;width:80px}.leaf{width:40px;height:24px;background:blue}@container(min-width:200px){.step{width:300px}.leaf{width:180px;background:red}}</style><div id=panel><div class=step><div class=step><div class=step><div class=step><div class=leaf>Four steps</div></div></div></div></div></div>",
        ];
        for (case, source) in sources.iter().enumerate() {
            for width in [320.0, 640.0] {
              for scale in [1.0, 2.0] {
                let mut renderer = crate::Renderer::from_font_system(
                    super::super::inline_layout::cache_test_font_system(false));
                let source = format!("{source}<style>.leaf{{transition:opacity 1s}}</style>");
                let (mut doc, mut engine) = initial_fixture(&source, width);
                doc.device_pixel_ratio = scale;
                doc.stylesheet.set_media_environment(width, 200.0, scale);
                engine.scale = scale;
                doc.sync_transitions(Instant::now());
                assert!(!doc.prev_styles.is_empty());
                engine.font_system = Some(&mut renderer.font_system);
                let mut reference = doc.clone();
                let mut reference_engine = LayoutEngine::new();
                reference_engine.viewport_h = 200.0;
                reference_engine.scale = scale;
                reference_engine.font_system = Some(&mut renderer.font_system);
                let mut job = GeometryPreparation::start_initial_after_full_cascade_with_visible(
                    &mut doc, &mut engine, width, 200.0, None).unwrap();
                assert!(job.inputs.settlement.is_some());
                assert!(!job.produces_visible_checkpoints());
                assert!(job.poll_visible(&doc, &engine, width, 200.0).unwrap().is_none());
                assert_eq!(doc.layout_generation, 0);
                PREPARATION_TREE_VISITS.with(|count| count.set(0));
                assert!(job.inputs.matches(&doc, &engine, width, 200.0));
                assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.get()), job.inputs.nodes.len(),
                    "settlement validation shares the existing admission/source walk");
                let history = RuntimeHistoryWitness::capture(&doc);
                assert!(!history.values.is_empty());
                assert_eq!(finish(&mut job, &mut doc, &mut engine, width, 200.0), PreparationPoll::Applied);
                // The style change event of a document with `@container`
                // rules ends after settlement (`finish_style_change_event`):
                // the transition history then holds the container-applied
                // styles, exactly as the canonical layout's (asserted below).
                assert_eq!(engine.layout_call_count(), 0, "owner must not redo container geometry");
                reference_engine.layout_after_full_cascade(&mut reference, width);
                assert_geometry_payload_equal(&doc.root, &reference.root);
                assert_eq!(doc.layout_generation, reference.layout_generation);
                assert_eq!(doc.prev_styles, reference.prev_styles);
                assert_eq!(doc.transition_style_refs, reference.transition_style_refs);
                if case == 2 { assert_eq!(doc.layout_generation, 1); }
                let pixel_width = (width * scale) as u32;
                let pixel_height = (200.0 * scale) as u32;
                let mut actual = tiny_skia::Pixmap::new(pixel_width, pixel_height).unwrap();
                let mut expected = tiny_skia::Pixmap::new(pixel_width, pixel_height).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut actual, scale);
                renderer.invalidate_display_list();
                renderer.render(&mut reference, &mut expected, scale);
                if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                    .position(|(a, b)| a != b) {
                    let offset = index * 4;
                    panic!("container case {case} width {width} DPR {scale} pixel ({},{}): {:?} != {:?}",
                        index % pixel_width as usize, index / pixel_width as usize,
                        &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
                }
              }
            }
        }
    }

    #[test]
    fn initial_container_settlement_source_environment_and_node_changes_are_stale() {
        let source = "<style>body{margin:0}#panel{container-type:inline-size;width:240px}@container(min-width:100px){#leaf{width:80px}}</style><div id=panel><div id=leaf>Text</div></div>";
        for mutation in 0..8 {
            let (mut doc, mut engine) = initial_fixture(source, 320.0);
            let mut job = GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            let generation = doc.layout_generation;
            let id = doc.get_element_by_id("leaf").unwrap();
            match mutation {
                0 => doc.base_url.push_str("changed"),
                1 => { doc.visited_urls.insert("https://example.test/changed".into()); }
                2 => doc.stylesheet.rules.reverse(),
                3 => {
                    let index = doc.stylesheet.rules.iter().position(|rule| !rule.container_condition.is_empty()).unwrap();
                    doc.stylesheet.rules[index].declarations.insert("width".into(), "99px".into());
                }
                4 => doc.find_webcore_mut(id).unwrap().autofilled = true,
                5 => doc.find_webcore_mut(id).unwrap().text.push_str("new text"),
                6 => Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).box_.width = crate::types::CssLength::Px(99.0),
                _ => doc.find_webcore_mut(id).unwrap().image_width = 99,
            }
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale,
                "mutation {mutation}");
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(engine.layout_call_count(), 0);
        }
    }

    #[test]
    fn initial_container_settlement_bad_output_recovers_with_shared_canonical_loop_once() {
        let source = "<style>body{margin:0}#panel{container-type:inline-size;width:240px}@container(min-width:100px){#leaf{width:80px}}</style><div id=panel><div id=leaf>Text</div></div>";
        let (mut doc, mut engine) = initial_fixture(source, 320.0);
        let mut reference = doc.clone();
        let mut reference_engine = LayoutEngine::new();
        reference_engine.viewport_h = 200.0;
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let mut bad = doc.clone_for_geometry();
        bad.root.children.push(WebCore::new("::before"));
        bad.layout_generation = doc.layout_generation.wrapping_add(1);
        let (sender, receiver) = mpsc::channel();
        assert!(sender.send(GeometryOutput::InitialSettlement(InitialSettlementOutput {
            document: bad, generation_delta: 1,
        })).is_ok());
        job.receiver = receiver;
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(doc.layout_generation, 0);
        assert_eq!(engine.layout_call_count(), 0);
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        reference_engine.layout_after_full_cascade(&mut reference, 320.0);
        assert_geometry_payload_equal(&doc.root, &reference.root);
        assert_eq!(doc.layout_generation, reference.layout_generation);
        let generation = doc.layout_generation;
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(doc.layout_generation, generation);
    }

    #[test]
    fn fused_preparation_validation_halves_tree_visits_and_preserves_rejection() {
        fn legacy_matches(inputs: &Inputs, doc: &Document, engine: &LayoutEngine) -> bool {
            let (width, height) = (inputs.width, inputs.height);
            if !(if inputs.initial {
                !doc.style_dirty && !doc.hover_changed && !doc.native_state_dirty
                    && GeometryPreparation::eligible_initial(doc, engine, width, height)
            } else { GeometryPreparation::eligible(doc, engine, width, height) })
                || doc.layout_generation != inputs.generation
                || [doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio].map(f32::to_bits) != inputs.viewport
                || [engine.root_font_px, engine.scale, engine.last_cascade_vw, engine.last_cascade_vh,
                    engine.last_geometry_viewport_h].map(f32::to_bits) != inputs.engine
                || font_signature(engine) != inputs.font_signature
                || css_face_environment(engine).as_ref() != inputs.css_faces.as_deref()
                || &super::super::inline_layout::capture_font_metric_environment() != inputs.font_metrics.as_ref()
            { return false; }
            let mut index = 0;
            let mut matches = true;
            visit(&doc.root, &mut |node| {
                matches &= inputs.nodes.get(index).is_some_and(|input| input.matches(node));
                index += 1;
            });
            matches && index == inputs.nodes.len()
        }

        let (mut doc, mut engine, mut job, _, _) = visible_prefix_fixture();
        let leaf = doc.root.children[0].clone();
        doc.root.children = (0..128).map(|index| {
            let mut node = leaf.clone();
            node.node_id = 1000 + index;
            node
        }).collect();
        job.inputs.nodes.clear();
        visit(&doc.root, &mut |node| job.inputs.nodes.push(NodeInput::new(node)));
        let nodes = job.inputs.nodes.len();
        assert_eq!(nodes, 129);
        let original = doc.root.clone();
        let scale = engine.scale;
        for initial in [false, true] {
            job.inputs.initial = initial;
            PREPARATION_TREE_VISITS.with(|count| count.set(0));
            assert!(legacy_matches(&job.inputs, &doc, &engine));
            assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.replace(0)), 2 * nodes);
            assert!(job.inputs.matches(&doc, &engine, 100.0, 50.0));
            assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.replace(0)), nodes);
            assert!(!job.inputs.matches(&doc, &engine, 101.0, 50.0));
            assert_eq!(job.inputs.mismatch(&doc, &engine, 101.0, 50.0),
                Some(crate::profile::Phase::GeometryPrepareStaleSize));
            assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.replace(0)), 0);
            doc.layout_generation += 1;
            assert!(!job.inputs.matches(&doc, &engine, 100.0, 50.0));
            assert_eq!(job.inputs.mismatch(&doc, &engine, 100.0, 50.0),
                Some(crate::profile::Phase::GeometryPrepareStaleGeneration));
            assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.replace(0)), 0);
            doc.layout_generation = job.inputs.generation;
            engine.scale *= 2.0;
            assert!(!job.inputs.matches(&doc, &engine, 100.0, 50.0));
            assert_eq!(job.inputs.mismatch(&doc, &engine, 100.0, 50.0),
                Some(crate::profile::Phase::GeometryPrepareStaleEngine));
            assert_eq!(PREPARATION_TREE_VISITS.with(|count| count.replace(0)), 0);
            engine.scale = scale;

            for mutation in 0..10 {
                match mutation {
                    0 => doc.root.children[0].text.push_str("changed"),
                    1 => Arc::make_mut(&mut doc.root.children[0].style).box_.width = crate::types::CssLength::Px(13.0),
                    2 => doc.root.children.swap(0, 1),
                    3 => { doc.root.children.pop(); },
                    4 => doc.root.children.push(leaf.clone()),
                    5 => doc.root.children[0].image_width += 1,
                    6 => { doc.root.children[0].attach_shadow(crate::types::ShadowMode::Open, ""); },
                    7 => doc.layout_generation += 1,
                    8 => doc.style_dirty = true,
                    _ => engine.scale *= 2.0,
                }
                assert!(!legacy_matches(&job.inputs, &doc, &engine), "legacy initial={initial} mutation={mutation}");
                assert!(!job.inputs.matches(&doc, &engine, 100.0, 50.0), "fused initial={initial} mutation={mutation}");
                doc.root = original.clone();
                doc.layout_generation = job.inputs.generation;
                doc.style_dirty = false;
                engine.scale = scale;
            }
            assert!(job.inputs.matches(&doc, &engine, 100.0, 50.0));
        }
    }

    #[test]
    fn initial_rejection_diagnostic_preserves_first_failure_and_gate_visit_count() {
        use InitialGeometryRejectionReason as Reason;
        let (mut doc, mut engine) = initial_fixture(
            "<div id=first>One</div><div id=second>Two</div>", 320.0);
        INITIAL_ELIGIBILITY_VISITS.with(|count| count.set(0));
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0), Ok(()));
        let full_visits = INITIAL_ELIGIBILITY_VISITS.with(|count| count.replace(0));
        assert!(GeometryPreparation::eligible_initial(&doc, &engine, 320.0, 200.0));
        assert_eq!(INITIAL_ELIGIBILITY_VISITS.with(|count| count.replace(0)), full_visits);
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        doc.find_webcore_mut(first).unwrap().attach_shadow(crate::types::ShadowMode::Open, "");
        doc.find_webcore_mut(second).unwrap().attach_shadow(crate::types::ShadowMode::Open, "");
        let rejection = InitialGeometryRejection {
            reason: Reason::ShadowRoot, node_id: Some(first), rule_index: None,
        };
        INITIAL_ELIGIBILITY_VISITS.with(|count| count.set(0));
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0), Err(rejection));
        let visits = INITIAL_ELIGIBILITY_VISITS.with(|count| count.replace(0));
        assert!(!GeometryPreparation::eligible_initial(&doc, &engine, 320.0, 200.0));
        assert_eq!(INITIAL_ELIGIBILITY_VISITS.with(|count| count.replace(0)), visits);
        assert!(visits > 0);
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, f32::NAN, 200.0).unwrap_err().reason,
            Reason::InvalidViewport);
        assert_eq!(INITIAL_ELIGIBILITY_VISITS.with(|count| count.get()), 0);
        engine.scale = 0.0;
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            Reason::InvalidScale);
        engine.scale = 1.0;
        doc.needs_animation_frame = true;
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            Reason::ActiveAnimationState);
        doc.needs_animation_frame = false;
        engine.last_initial_geometry_rejection = Some(rejection);
        // Validation is pure even when a startup diagnostic is pending.
        assert!(!GeometryPreparation::eligible_initial(&doc, &engine, 320.0, 200.0));
        assert_eq!(engine.take_initial_geometry_rejection(), Some(rejection));
        assert_eq!(engine.take_initial_geometry_rejection(), None);
        INITIAL_ELIGIBILITY_VISITS.with(|count| count.set(0));
        let generation = doc.layout_generation;
        assert!(GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).is_none());
        assert_eq!(INITIAL_ELIGIBILITY_VISITS.with(|count| count.get()), visits);
        assert_eq!(engine.take_initial_geometry_rejection(), crate::profile::is_enabled().then_some(rejection));
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(engine.layout_calls.get(), 0);
        assert!(engine.last_cascade_vw.is_nan());
    }

    #[test]
    fn initial_rejection_diagnostic_reports_container_rule_without_node_scan() {
        let (doc, engine) = initial_fixture(
            "<style>section{container-type:inline-size}div{color:red}@container (min-width:1px){div{width:20px}}</style><section><div>Text</div></section>", 320.0);
        let index = doc.stylesheet.rules.iter().position(|rule|
            !rule.container_condition.is_empty() || !rule.nested_container_conditions.is_empty()).unwrap();
        INITIAL_ELIGIBILITY_VISITS.with(|count| count.set(0));
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0),
            Err(InitialGeometryRejection {
                reason: InitialGeometryRejectionReason::ContainerRules,
                node_id: None, rule_index: Some(index),
            }));
        assert_eq!(INITIAL_ELIGIBILITY_VISITS.with(|count| count.get()), 0);
    }

    #[test]
    fn initial_hidden_animation_participation_matches_canonical_geometry() {
        for own_none in [false, true] {
            let css = if own_none { ".loader{display:none}" } else { "#overlay{display:none;position:fixed}" };
            let (mut doc, mut engine) = initial_fixture(&format!(
                "<style>@keyframes pulse{{to{{opacity:.5}}}}.loader{{animation:pulse 1s}}{css}</style>\
                 <div>Visible text</div><div id=overlay><div id=loader class=loader>Loader</div></div>"), 320.0);
            let mut reference = doc.clone();
            let mut reference_engine = LayoutEngine::new();
            reference_engine.viewport_h = 200.0;
            let mut job = GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            assert!(doc.active_animations.is_empty());
            assert!(doc.animation_overrides.is_empty());
            assert!(!doc.needs_animation_frame);
            assert_eq!(engine.layout_calls.get(), 0);
            reference_engine.layout_after_full_cascade(&mut reference, 320.0);
            assert!(reference.active_animations.is_empty());
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
            assert_geometry_payload_equal(&doc.root, &reference.root);
            assert!(doc.active_animations.is_empty());
            assert_eq!(doc.prev_styles, reference.prev_styles);
        }
    }

    #[test]
    fn initial_hidden_animation_participation_preserves_structural_and_active_guards() {
        let html = "<style>@keyframes pulse{to{opacity:.5}}#overlay{display:none}\
                    #loader{animation:pulse 1s}</style><div id=overlay><div id=loader>Loader</div></div>";
        let (mut doc, engine) = initial_fixture(html, 320.0);
        let loader = doc.get_element_by_id("loader").unwrap();
        doc.find_webcore_mut(loader).unwrap().attach_shadow(crate::types::ShadowMode::Open, "");
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::ShadowRoot);
        doc.find_webcore_mut(loader).unwrap().shadow_root = None;
        let mut child = doc.find_webcore_mut(loader).unwrap();
        for _ in 0..256 {
            child.children.push(WebCore::new("div"));
            child = child.children.last_mut().unwrap();
        }
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::DepthLimit);
        let (mut doc, engine) = initial_fixture(html, 320.0);
        let overlay = doc.get_element_by_id("overlay").unwrap();
        let loader = doc.get_element_by_id("loader").unwrap();
        Arc::make_mut(&mut doc.find_webcore_mut(overlay).unwrap().style).box_.display = Display::Block;
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::AnimationDeclaration);
        Arc::make_mut(&mut doc.find_webcore_mut(loader).unwrap().style).text.visibility = false;
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::AnimationDeclaration);
        doc.sync_animations(Instant::now());
        assert!(!doc.active_animations.is_empty(), "visibility:hidden still participates");
        Arc::make_mut(&mut doc.find_webcore_mut(overlay).unwrap().style).box_.display = Display::None;
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::ActiveAnimationState);
    }

    #[test]
    fn initial_hidden_animation_participation_rejects_showing_loader_before_publication() {
        let (mut doc, mut engine) = initial_fixture(
            "<style>@keyframes pulse{to{opacity:.5}}#overlay{display:none}\
             #loader{animation:pulse 1s}</style><div>Visible</div><div id=overlay><div id=loader>Loader</div></div>", 320.0);
        let overlay = doc.get_element_by_id("overlay").unwrap();
        let generation = doc.layout_generation;
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        Arc::make_mut(&mut doc.find_webcore_mut(overlay).unwrap().style).box_.display = Display::Block;
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(engine.layout_calls.get(), 0);
        assert!(doc.active_animations.is_empty());
    }

    struct RuntimeHistoryWitness {
        values: std::collections::HashMap<u32, std::collections::HashMap<String, String>>,
        refs: std::collections::HashMap<u32, Arc<crate::types::ComputedStyle>>,
    }

    impl RuntimeHistoryWitness {
        fn capture(doc: &Document) -> Self {
            Self { values: doc.prev_styles.clone(), refs: doc.transition_style_refs.clone() }
        }

        fn assert_unchanged(&self, doc: &Document) {
            assert_eq!(doc.prev_styles, self.values);
            assert_eq!(doc.transition_style_refs.len(), self.refs.len());
            for (id, style) in &self.refs {
                assert!(Arc::ptr_eq(style, &doc.transition_style_refs[id]),
                    "owner transition style identity changed for {id}");
            }
        }
    }

    #[test]
    fn geometry_clone_omits_only_runtime_history_while_full_clone_owns_it() {
        fn work(doc: &Document) -> [usize; 4] {
            let properties = doc.prev_styles.values().map(|values| values.len()).sum();
            let bytes = doc.prev_styles.values().flat_map(|values| values.iter())
                .map(|(key, value)| key.len() + value.len()).sum();
            [doc.prev_styles.len(), properties, bytes, doc.transition_style_refs.len()]
        }
        for count in [0, 1, 24] {
            let html = format!(
                "<style>button{{width:120px;transition:width 1s}}</style>{}",
                "<button>Search</button>".repeat(count));
            let (mut doc, _) = initial_fixture(&html, 320.0);
            doc.sync_transitions(Instant::now());
            let history = RuntimeHistoryWitness::capture(&doc);
            let expected = work(&doc);
            assert_eq!(expected[0], count);
            // The sheet declares a transition, so every rendered element
            // keeps its before-change style (css-transitions-1 §3): the
            // buttons plus the `html` and `body` elements.
            assert!(expected[3] >= count && expected[3] <= count + 3, "{expected:?}");
            if count > 0 { assert!(expected[1] > 0 && expected[2] > 0); }
            let full = doc.clone();
            let lean = doc.clone_for_geometry();
            assert_eq!(work(&full), expected);
            assert_eq!(work(&lean), [0; 4]);
            history.assert_unchanged(&full);
            assert_geometry_payload_equal(&doc.root, &lean.root);
            assert_geometry_payload_equal(&doc.root, &full.root);
            history.assert_unchanged(&doc);
            let mut isolated = full;
            if let Some(id) = doc.prev_styles.keys().next().copied() {
                let original = doc.prev_styles[&id].clone();
                isolated.prev_styles.get_mut(&id).unwrap()
                    .insert("sentinel".into(), "independent full clone".into());
                assert_eq!(doc.prev_styles[&id], original);
            }
            // Logical clone work, not allocator bytes or native history sizes.
            eprintln!("runtime_history_clone_work count={count} old={expected:?} new={:?}",
                work(&lean));
        }
    }

    #[test]
    fn initial_declared_button_transitions_match_canonical_first_and_unchanged_style() {
        for retained in [false, true] {
            let (mut doc, mut engine) = initial_fixture(
                "<style>body{margin:0}button{width:120px;transition:all .2s}button:hover{width:160px}</style><button id=button>Search</button>", 320.0);
            let button = doc.get_element_by_id("button").unwrap();
            assert!(!doc.find_webcore(button).unwrap().style.rare().transitions.is_empty());
            if retained { doc.sync_transitions(Instant::now()); }
            assert!(doc.transition_states.is_empty());
            let mut reference = doc.clone();
            let mut reference_engine = LayoutEngine::new();
            reference_engine.viewport_h = 200.0;
            let mut job = GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            assert!(doc.transition_states.is_empty());
            assert!(doc.animation_overrides.is_empty());
            assert!(job.animation_restore.is_empty());
            assert!(doc.prev_styles.contains_key(&button));
            let history = RuntimeHistoryWitness::capture(&doc);
            assert_eq!(engine.layout_calls.get(), 0);
            reference_engine.layout_after_full_cascade(&mut reference, 320.0);
            assert!(reference.transition_states.is_empty());
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
            history.assert_unchanged(&doc);
            assert_geometry_payload_equal(&doc.root, &reference.root);
            assert_eq!(doc.prev_styles, reference.prev_styles);
            assert_eq!(engine.cached_has_container_q, reference_engine.cached_has_container_q);
        }
    }

    #[test]
    fn initial_equal_transition_targets_new_arcs_preserve_geometry_history_and_events() {
        for changed_definition in [false, true] {
            for fallback in [false, true] {
                let (mut doc, mut engine) = initial_fixture(
                    "<style>button{width:120px;transition:width 1s}</style><button id=button>Search</button>", 320.0);
                let button = doc.get_element_by_id("button").unwrap();
                doc.sync_transitions(Instant::now());
                let before_ref = doc.transition_style_refs[&button].clone();
                let node = doc.find_webcore_mut(button).unwrap();
                node.style = Arc::new((*node.style).clone());
                if changed_definition { Arc::make_mut(&mut node.style).rare_mut().transitions[0].duration_ms = 1500.0; }
                assert!(!Arc::ptr_eq(&before_ref, &node.style));
                let node = doc.find_webcore(button).unwrap();
                assert!(crate::types::animation_runtime::transition_target_matches_history(node, &doc, &doc, button));
                let mut reference = doc.clone();
                let counter = |doc: &mut Document| {
                    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                    for event in ["transitionrun", "transitionstart", "transitionend", "transitioncancel"] {
                        let count = count.clone();
                        doc.add_event_listener(button, event, Box::new(move |_, _| {
                            count.fetch_add(1, Ordering::Relaxed);
                        }), Default::default());
                    }
                    count
                };
                let events = counter(&mut doc); let reference_events = counter(&mut reference);
                let mut reference_engine = LayoutEngine::new(); reference_engine.viewport_h = 200.0;
                let mut job = GeometryPreparation::start_initial_after_full_cascade(
                    &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
                assert_eq!(engine.layout_calls.get(), 0);
                assert!(doc.transition_states.is_empty() && doc.animation_overrides.is_empty());
                assert!(job.animation_restore.is_empty());
                let history = RuntimeHistoryWitness::capture(&doc);
                reference_engine.layout_after_full_cascade(&mut reference, 320.0);
                let result = if fallback {
                    job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0)
                } else { finish(&mut job, &mut doc, &mut engine, 320.0, 200.0) };
                assert_eq!(result, PreparationPoll::Applied);
                history.assert_unchanged(&doc);
                assert_geometry_payload_equal(&doc.root, &reference.root);
                assert_eq!(doc.prev_styles, reference.prev_styles);
                assert_eq!(doc.transition_style_refs, reference.transition_style_refs);
                assert!(doc.transition_states.is_empty() && reference.transition_states.is_empty());
                assert_eq!(events.load(Ordering::Relaxed), 0);
                assert_eq!(reference_events.load(Ordering::Relaxed), 0);
                // Owner history still starts a real later change, with canonical events.
                for document in [&mut doc, &mut reference] {
                    Arc::make_mut(&mut document.find_webcore_mut(button).unwrap().style).box_.width = crate::types::CssLength::Px(160.0);
                }
                let now = Instant::now(); doc.sync_transitions(now); reference.sync_transitions(now);
                assert_eq!(format!("{:?}", doc.transition_states[&button]), format!("{:?}", reference.transition_states[&button]));
                assert_eq!(events.load(Ordering::Relaxed), 2);
                assert_eq!(reference_events.load(Ordering::Relaxed), 2);
            }
        }
    }

    #[test]
    fn initial_equal_transition_targets_respect_origin_context_and_history_identity() {
        let (mut doc, engine) = initial_fixture(
            "<style>button{font-size:16px;transform-origin:1em 0px;transition:transform-origin 1s}</style><button id=button>Search</button>", 320.0);
        let button = doc.get_element_by_id("button").unwrap();
        doc.find_webcore_mut(button).unwrap().layout.border_rect = crate::types::Rect::new(0.0, 0.0, 100.0, 40.0);
        doc.sync_transitions(Instant::now());
        assert_eq!(doc.prev_styles[&button]["transform-origin"], "16px 0px 0px");
        let mut private = doc.clone();
        let node = private.find_webcore_mut(button).unwrap();
        node.node_id = 80000; node.style = Arc::new((*node.style).clone());
        assert!(crate::types::animation_runtime::transition_target_matches_history(
            private.find_webcore(80000).unwrap(), &private, &doc, button));
        let identities = std::collections::HashMap::from([(80000, button)]);
        assert!(GeometryPreparation::initial_eligibility_with_history(&private, &doc,
            Some(&identities), &engine, 320.0, 200.0, false, &mut |_| {}).is_ok());
        private.find_webcore_mut(80000).unwrap().layout.border_rect.w = 200.0;
        // Canonical target capture preserves percentages, not used-box pixels;
        // font-relative origins instead change with their sampled font context.
        assert!(crate::types::animation_runtime::transition_target_matches_history(
            private.find_webcore(80000).unwrap(), &private, &doc, button));
        Arc::make_mut(&mut private.find_webcore_mut(80000).unwrap().style).font.font_size =
            crate::types::CssLength::Px(32.0);
        assert_eq!(GeometryPreparation::initial_eligibility_with_history(&private, &doc,
            Some(&identities), &engine, 320.0, 200.0, false, &mut |_| {}).unwrap_err().reason,
            InitialGeometryRejectionReason::TransitionTarget);
        let node = doc.find_webcore_mut(button).unwrap();
        node.style = Arc::new((*node.style).clone());
        node.layout.border_rect.w = 200.0;
        Arc::make_mut(&mut node.style).font.font_size = crate::types::CssLength::Px(32.0);
        assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
            InitialGeometryRejectionReason::TransitionTarget);
        doc.sync_transitions(Instant::now());
        assert_eq!(doc.prev_styles[&button]["transform-origin"], "32px 0px 0px");
        assert!(!doc.transition_states.is_empty(), "normalization difference is a real canonical transition");
    }

    #[test]
    fn initial_inert_transition_timing_matches_canonical_history_geometry_and_fallback() {
        fn event_counter(doc: &mut Document, id: u32) -> Arc<std::sync::atomic::AtomicUsize> {
            let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            for event in ["transitionrun", "transitionstart", "transitionend", "transitioncancel"] {
                let count = counter.clone();
                doc.add_event_listener(id, event, Box::new(move |_, _| {
                    count.fetch_add(1, Ordering::Relaxed);
                }), Default::default());
            }
            counter
        }
        for declarations in [
            "width 0s", "width .2s -.2s", "width .2s -.3s",
            "margin .2s -.2s, all .1s -.1s", "all 0s, width .1s -.2s",
        ] {
            for fallback in [false, true] {
                let (mut doc, mut engine) = initial_fixture(&format!(
                    "<style>button{{width:120px;transition:{declarations}}}</style><button id=button>Search</button>"), 320.0);
                let button = doc.get_element_by_id("button").unwrap();
                doc.sync_transitions(Instant::now());
                let history = doc.prev_styles.clone();
                let old_ref = doc.transition_style_refs[&button].clone();
                let style = Arc::make_mut(&mut doc.find_webcore_mut(button).unwrap().style);
                style.box_.width = crate::types::CssLength::Px(160.0);
                style.spacing.margin_left = crate::types::CssLength::Px(10.0);
                style.effects.opacity = 0.5;
                assert!(!Arc::ptr_eq(&old_ref, &doc.find_webcore(button).unwrap().style));
                let mut reference = doc.clone();
                let events = event_counter(&mut doc, button);
                let reference_events = event_counter(&mut reference, button);
                let mut reference_engine = LayoutEngine::new();
                reference_engine.viewport_h = 200.0;
                let mut job = GeometryPreparation::start_initial_after_full_cascade(
                    &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
                assert_eq!(engine.layout_calls.get(), 0);
                assert!(doc.transition_states.is_empty());
                assert!(doc.animation_overrides.is_empty());
                assert_ne!(doc.prev_styles, history);
                assert!(Arc::ptr_eq(&doc.transition_style_refs[&button], &doc.find_webcore(button).unwrap().style));
                reference_engine.layout_after_full_cascade(&mut reference, 320.0);
                if fallback {
                    assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
                    let generation = doc.layout_generation;
                    let calls = engine.layout_calls.get();
                    assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
                    assert_eq!(doc.layout_generation, generation);
                    assert_eq!(engine.layout_calls.get(), calls);
                } else {
                    assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
                }
                assert_geometry_payload_equal(&doc.root, &reference.root);
                assert_eq!(doc.prev_styles, reference.prev_styles);
                assert_eq!(doc.transition_style_refs, reference.transition_style_refs);
                assert!(reference.transition_states.is_empty());
                assert_eq!(events.load(Ordering::Relaxed), 0);
                assert_eq!(reference_events.load(Ordering::Relaxed), 0);
            }
        }
    }

    #[test]
    fn initial_inert_transition_timing_keeps_positive_delay_mixed_and_hidden_targets_rejected() {
        for declarations in ["width 0s .1s", "width .2s -.1s", "all 0s, width .2s", "margin 0s, margin-left .1s"] {
            let (mut doc, mut engine) = initial_fixture(&format!(
                "<style>button{{width:120px;transition:{declarations}}}</style><button id=button>Search</button>"), 320.0);
            let button = doc.get_element_by_id("button").unwrap();
            doc.sync_transitions(Instant::now());
            let style = Arc::make_mut(&mut doc.find_webcore_mut(button).unwrap().style);
            style.box_.width = crate::types::CssLength::Px(160.0);
            style.spacing.margin_left = crate::types::CssLength::Px(10.0);
            style.box_.display = Display::None;
            let history = doc.prev_styles.clone();
            assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err().reason,
                InitialGeometryRejectionReason::TransitionTarget);
            assert!(GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).is_none());
            assert_eq!(doc.prev_styles, history);
            assert_eq!(engine.layout_calls.get(), 0);
            let mut reference = doc.clone();
            reference.sync_transitions(Instant::now());
            // css-transitions-1 §3: a `display: none` element starts no
            // transition and keeps no before-change history.
            assert!(reference.transition_states.is_empty() && !reference.prev_styles.contains_key(&button),
                "hidden targets start nothing: {declarations}");
        }
    }

    #[test]
    fn initial_changed_historical_transition_target_and_actual_active_state_reject() {
        for active in [false, true] {
            let (mut doc, mut engine) = initial_fixture(
                "<style>button{width:120px;transition:width 1s}</style><button id=button>Search</button>", 320.0);
            doc.sync_transitions(Instant::now());
            let button = doc.get_element_by_id("button").unwrap();
            Arc::make_mut(&mut doc.find_webcore_mut(button).unwrap().style).box_.width =
                crate::types::CssLength::Px(160.0);
            if active {
                doc.sync_transitions(Instant::now());
                assert!(!doc.transition_states.is_empty());
            }
            assert_eq!(GeometryPreparation::initial_eligibility(&doc, &engine, 320.0, 200.0).unwrap_err(),
                InitialGeometryRejection {
                    reason: if active { InitialGeometryRejectionReason::ActiveAnimationState }
                        else { InitialGeometryRejectionReason::TransitionTarget },
                    node_id: (!active).then_some(button), rule_index: None,
                });
            let generation = doc.layout_generation;
            assert!(GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).is_none());
            assert_eq!(doc.layout_generation, generation);
            assert!(engine.last_cascade_vw.is_nan());
            assert_eq!(engine.layout_calls.get(), 0);
        }
    }

    #[test]
    fn initial_worker_failure_continues_staged_geometry_exactly_once() {
        let (mut doc, mut engine) = initial_fixture(
            "<style>button{transition:all .2s}</style><button id=button>Search</button>", 320.0);
        let mut reference = doc.clone();
        let mut reference_engine = LayoutEngine::new();
        reference_engine.viewport_h = 200.0;
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let generation = doc.layout_generation;
        let (sender, receiver) = mpsc::channel();
        drop(sender);
        job.receiver = receiver;
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(engine.layout_calls.get(), 0);
        reference_engine.layout_after_full_cascade(&mut reference, 320.0);
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0),
            PreparationPoll::Applied);
        assert_geometry_payload_equal(&doc.root, &reference.root);
        assert_eq!(doc.layout_generation, generation.wrapping_add(1));
        let calls = engine.layout_calls.get();
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0),
            PreparationPoll::Unsupported);
        assert_eq!(engine.layout_calls.get(), calls);
        assert_eq!(doc.layout_generation, generation.wrapping_add(1));
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
    }

    #[test]
    fn initial_staged_fallback_does_not_hide_new_style_inputs() {
        let (mut doc, mut engine) = initial_fixture("<div>Text</div>", 320.0);
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let generation = doc.layout_generation;
        doc.style_dirty = true;
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0),
            PreparationPoll::Stale);
        assert!(doc.style_dirty);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(engine.layout_calls.get(), 0);
        assert_eq!(job.finish_staged_synchronously(&mut doc, &mut engine, 320.0, 200.0),
            PreparationPoll::Unsupported);
    }

    #[test]
    fn initial_styled_worker_matches_canonical_continuation_without_owner_geometry() {
        for width in [240.0, 480.0] {
            for html in [
                "<style>html{overflow-y:scroll}body{margin:0}#box{width:100%;height:600px}</style><div id=box>Viewport root</div>",
                "<style>body{margin:0;overflow-y:scroll}#box{width:100%;height:600px}</style><div id=box>Viewport body</div>",
                "<style>html{font-size:20px}body{margin:0}#box{width:75%}p{height:3rem}</style><div id=box>Before<p>Block</p>After<input value=live></div>",
                "<style>body{margin:0}.row{display:table-row}.cell{display:table-cell;width:60px}</style><div class=row><span class=cell>A</span><span class=cell>B</span></div>",
                "<style>body{margin:0}#box{display:flex;width:80%}span{display:inline;width:50%}span::before{content:'prefix'}</style><div id=box><span>A</span><span>B</span></div>",
                "<style>body{margin:0}button{animation:undefined-name 1s;transition:all .2s}</style><button>Search</button>",
            ] {
                let (mut doc, mut engine) = initial_fixture(html, width);
                let mut reference = doc.clone();
                let mut reference_engine = LayoutEngine::new();
                reference_engine.viewport_h = 200.0;
                let generation = doc.layout_generation;
                let mut job = GeometryPreparation::start_initial_after_full_cascade(
                    &mut doc, &mut engine, width, 200.0, None).unwrap();
                assert!(job.inputs.initial);
                assert_eq!(engine.layout_calls.get(), 0, "owner must not enter layout_box");
                assert_eq!(doc.layout_generation, generation, "no fake laid-out generation");
                assert!(!engine.initial_layout_done);
                reference_engine.layout_after_full_cascade(&mut reference, width);
                assert!(reference_engine.layout_calls.get() > 0);
                assert_eq!(finish(&mut job, &mut doc, &mut engine, width, 200.0), PreparationPoll::Applied);
                assert_geometry_payload_equal(&doc.root, &reference.root);
                assert_eq!(doc.layout_generation, generation.wrapping_add(1));
                assert!(engine.initial_layout_done);
                assert_eq!(engine.last_cascade_vw, reference_engine.last_cascade_vw);
                assert_eq!(engine.last_geometry_viewport_h, reference_engine.last_geometry_viewport_h);
                assert_eq!(engine.root_font_px, reference_engine.root_font_px);
                assert_eq!(engine.layout_calls.get(), 0, "commit must not repeat worker geometry");
            }
        }
    }

    #[test]
    fn initial_authored_wrapper_commit_preserves_live_pixels_scroll_and_controls() {
        let (mut doc, mut engine) = initial_fixture(
            "<style>body{margin:0}#box{overflow:auto;height:60px}p{height:200px}</style><div id=box>Text<p>Block</p><input id=field value=typed><img id=image width=10 height=10></div>", 320.0);
        let field = doc.get_element_by_id("field").unwrap();
        doc.find_webcore_mut(field).unwrap().value_state = Some("Live typed value".into());
        let image = doc.get_element_by_id("image").unwrap();
        doc.find_webcore_mut(image).unwrap().image_data = Some(Arc::new(vec![0; 400]));
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let pixels = Arc::new(vec![255; 400]);
        doc.find_webcore_mut(image).unwrap().image_data = Some(pixels.clone());
        let box_id = doc.get_element_by_id("box").unwrap();
        doc.find_webcore_mut(box_id).unwrap().layout.scroll_top = 17.0;
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        assert!(Arc::ptr_eq(doc.find_webcore(image).unwrap().image_data.as_ref().unwrap(), &pixels));
        assert_eq!(doc.find_webcore(field).unwrap().value_state.as_deref(), Some("Live typed value"));
        assert_eq!(doc.find_webcore(box_id).unwrap().layout.scroll_top, 17.0);
        let mut wrappers = 0;
        visit(&doc.root, &mut |node| wrappers += usize::from(anonymous(node)));
        assert!(wrappers > 0, "mixed children must retain canonical wrappers");
    }

    #[test]
    fn initial_table_whitespace_mapping_tampered_retained_id_rejects_real_output() {
        let (mut doc, mut engine) = initial_fixture(
            "<style>body{margin:0}form{display:table;width:240px}.cell{display:table-cell}</style><form id=target>\n<div><input type=hidden></div>\n<input type=hidden><span class=cell>Search</span></form>", 320.0);
        let target = doc.get_element_by_id("target").unwrap();
        let form = doc.find_webcore_mut(target).unwrap();
        assert!(form.children[0].is_text_node());
        assert!(form.children[0].text.chars().all(|ch| ch.is_ascii_whitespace()));
        assert_eq!(form.children[1].tag, "div");
        form.children[0].node_id = 1917;
        form.children[1].node_id = 1918;
        doc.rebuild_node_index();
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).expect("neutral table admission");
        let mut output = job.receiver.recv_timeout(Duration::from_secs(5))
            .expect("actual geometry worker output");
        let GeometryOutput::Geometry(prepared) = &mut output else {
            panic!("neutral table must produce geometry-only output");
        };
        assert!(authored_mappable(&doc.root, &prepared.root), "untampered real output must map");
        let retained = prepared.find_webcore_mut(1917).expect("worker retains whitespace identity");
        assert!(retained.is_text_node());
        retained.node_id = 1918;
        let mut diagnostic = MappingDiagnostics::default();
        assert!(!mapping_walk::<true, true>(&doc.root, &prepared.root, mappable_node, None, &mut diagnostic));
        let failure = diagnostic.failure.expect("identity mismatch diagnostic");
        assert_eq!(failure.field, "node_id");
        assert_eq!((failure.live_id, failure.prepared_id), (1917, 1918));
        let before = doc.clone();
        let (sender, receiver) = mpsc::channel();
        assert!(sender.send(output).is_ok());
        job.receiver = receiver;
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(doc.layout_generation, before.layout_generation);
        assert_eq!(engine.layout_call_count(), 0);
        assert_geometry_payload_equal(&doc.root, &before.root);
        assert_eq!(doc.find_webcore(1917).unwrap().node_id, 1917);
        assert_eq!(doc.find_webcore(1918).unwrap().tag, "div");
    }

    #[test]
    fn geometry_commit_keeps_new_raster_without_repeating_layout() {
        for initial in [false, true] {
            let (mut doc, mut engine) = initial_fixture(
                "<style>body{margin:0}</style><img id=image width=80 height=40><p>Stable geometry</p>", 320.0);
            if !initial { engine.layout_after_full_cascade(&mut doc, 320.0); }
            let id = doc.get_element_by_id("image").unwrap();
            let image = doc.find_webcore_mut(id).unwrap();
            image.image_width = 160;
            image.image_height = 80;
            let mut job = if initial {
                GeometryPreparation::start_initial_after_full_cascade(
                    &mut doc, &mut engine, 320.0, 200.0, None)
            } else { GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None) }.unwrap();
            let pixels = Arc::new(vec![127; 160 * 80 * 4]);
            let image = doc.find_webcore_mut(id).unwrap();
            image.image_data = Some(pixels.clone());
            image.image_data_width = 160;
            image.image_data_height = 80;
            let mut reference = doc.clone_for_geometry();
            let mut reference_engine = LayoutEngine::new();
            reference_engine.viewport_h = 200.0;
            reference_engine.layout_after_full_cascade(&mut reference, 320.0);
            let generation = doc.layout_generation;
            engine.reset_layout_call_count();
            assert!(job.geometry_inputs_match(&doc, &engine, 320.0, 200.0));
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
            assert_eq!(doc.layout_generation, generation + 1);
            assert_eq!(engine.layout_call_count(), 0, "owner must not repeat worker geometry");
            assert_geometry_payload_equal(&doc.root, &reference.root);
            let image = doc.find_webcore(id).unwrap();
            assert!(Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
            assert_eq!((image.image_data_width, image.image_data_height), (160, 80));
        }
    }

    #[test]
    fn initial_styled_worker_rejects_new_inputs_without_publishing_geometry() {
        for change in 0..4 {
            let (mut doc, mut engine) = initial_fixture("<div id=box>Text</div>", 320.0);
            let mut job = GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
            let generation = doc.layout_generation;
            match change {
                0 => doc.style_dirty = true,
                1 => doc.root.text.push_str("new HTML"),
                2 => engine.scale = 2.0,
                _ => doc.hover_changed = true,
            }
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
            assert_eq!(doc.layout_generation, generation);
            assert!(!engine.initial_layout_done);
            assert_eq!(engine.layout_calls.get(), 0);
        }
    }

    #[test]
    fn initial_staging_rejects_container_css_and_svg_animation_before_mutation() {
        for html in [
            "<style>@container style(--theme:wide){div{width:20px}}</style><div>Text</div>",
            "<style>@keyframes move{to{width:20px}}div{animation:move 1s}</style><div>Text</div>",
            "<svg><rect><animate attributeName='x' from='0' to='10' dur='1s'/></rect></svg>",
        ] {
            let (mut doc, mut engine) = initial_fixture(html, 320.0);
            let dirty = doc.style_dirty;
            let generation = doc.layout_generation;
            assert!(GeometryPreparation::start_initial_after_full_cascade(
                &mut doc, &mut engine, 320.0, 200.0, None).is_none(), "{html}");
            assert_eq!(doc.style_dirty, dirty);
            assert_eq!(doc.layout_generation, generation);
            assert!(engine.last_cascade_vw.is_nan());
            assert_eq!(engine.layout_calls.get(), 0);
        }
        let (mut doc, mut engine) = initial_fixture("<div id=host></div>", 320.0);
        let host = doc.get_element_by_id("host").unwrap();
        doc.find_webcore_mut(host).unwrap().attach_shadow(crate::types::ShadowMode::Open, "");
        assert!(GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).is_none());
        assert!(engine.last_cascade_vw.is_nan());
    }

    #[test]
    fn initial_zero_generation_emits_styled_checkpoint_without_global_commit() {
        let (mut doc, _) = auto_scaffold_fixture();
        doc.layout_generation = 0;
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 50.0;
        let mut job = GeometryPreparation::start_initial_after_full_cascade_with_visible(
            &mut doc, &mut engine, 100.0, 50.0, None).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let snapshot = loop {
            if let Some(snapshot) = job.poll_visible(&doc, &engine, 100.0, 50.0).unwrap() {
                break snapshot;
            }
            assert!(Instant::now() < deadline, "initial checkpoint timed out");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(snapshot.input_generation, 0);
        assert_eq!(doc.layout_generation, 0);
        assert_eq!(engine.layout_calls.get(), 0);
        assert!(!engine.initial_layout_done);
        job.validate_visible_checkpoint(&doc, &engine, &snapshot, 100.0, 50.0).unwrap();
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 100.0, 50.0), PreparationPoll::Applied);
        assert_eq!(doc.layout_generation, 1);
        assert!(engine.initial_layout_done);
    }

    #[test]
    fn asynchronous_geometry_matches_reference_and_wakes() {
        let (mut doc, mut engine) = fixture();
        let mut reference = doc.clone();
        let mut reference_engine = LayoutEngine::new();
        reference_engine.viewport_w = 320.0;
        reference_engine.viewport_h = 200.0;
        reference_engine.root_font_px = engine.root_font_px;
        reference_engine.last_geometry_viewport_h = engine.last_geometry_viewport_h;
        let (wake, receiver) = mpsc::channel();
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0,
            Some(Arc::new(move || { let _ = wake.send(()); }))).unwrap();
        reference_engine.layout_geometry(&mut reference, 320.0, engine.root_font_px);
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        compare(&doc.root, &reference.root);
    }

    #[test]
    fn stale_text_style_dimensions_and_viewport_do_not_commit() {
        for change in 0..4 {
            let (mut doc, mut engine) = fixture();
            let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
            let id = doc.get_element_by_id("box").unwrap();
            let generation = doc.layout_generation;
            let node = doc.find_webcore_mut(id).unwrap();
            match change {
                0 => node.text.push_str("changed"),
                1 => { Arc::make_mut(&mut node.style).box_.width = crate::types::CssLength::Px(150.0); }
                2 => node.image_width = 99,
                _ => {}
            }
            assert_eq!(finish(&mut job, &mut doc, &mut engine,
                if change == 3 { 321.0 } else { 320.0 }, 200.0), PreparationPoll::Stale);
            assert_eq!(doc.layout_generation, generation);
        }
    }

    #[test]
    fn commit_preserves_current_scroll_and_pixels() {
        let (mut doc, mut engine) = fixture();
        let id = doc.get_element_by_id("box").unwrap();
        doc.find_webcore_mut(id).unwrap().image_data = Some(Arc::new(vec![0, 0, 0, 0]));
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
        let pixels = Arc::new(vec![1, 2, 3, 4]);
        let node = doc.find_webcore_mut(id).unwrap();
        node.layout.scroll_top = 37.0;
        node.layout.scroll_left = 2.0;
        node.image_data = Some(pixels.clone());
        doc.scroll_y = 17.0;
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        let node = doc.get_node(id).unwrap();
        assert_eq!((node.layout.scroll_left, node.layout.scroll_top), (2.0, 37.0));
        assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        assert_eq!(doc.scroll_y, 17.0);
    }

    #[test]
    fn morphology_rejection_is_atomic() {
        let (mut doc, engine) = fixture();
        let mut prepared = doc.clone();
        prepared.root.children.push(WebCore::new("anonymous-block"));
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
        let (sender, receiver) = mpsc::channel();
        assert!(sender.send(GeometryOutput::Geometry(prepared)).is_ok());
        job.receiver = receiver;
        let mut engine = engine;
        let generation = doc.layout_generation;
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Unsupported);
        assert_eq!(doc.layout_generation, generation);
    }

    #[test]
    fn empty_result_channel_is_nonblocking() {
        let (mut doc, mut engine) = fixture();
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
        let (_sender, receiver) = mpsc::channel();
        job.receiver = receiver;
        doc.root.text.push_str("changed while pending");
        assert_eq!(job.poll(&mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Pending);
    }

    #[test]
    fn completion_guard_releases_running_on_unwind() {
        let running = Arc::new(AtomicBool::new(true));
        let (sender, receiver) = mpsc::channel();
        let completion = Completion {
            running: running.clone(),
            wake: Some(Arc::new(move || { let _ = sender.send(()); })),
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _completion = completion;
            panic!("test worker unwind");
        }));
        assert!(result.is_err());
        receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!running.load(Ordering::Acquire));
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn geometry_cancellation_skips_dense_private_tail_without_owner_abort() {
        let (mut live, _) = auto_scaffold_fixture();
        let template = live.root.children[0].children[0].clone();
        live.root.children[0].children = (0..4096).map(|index| {
            let mut node = template.clone();
            node.node_id = 100 + index;
            node
        }).collect();
        let generation = live.layout_generation;
        let before = live.root.layout.border_rect;
        let cancellation = Arc::new(GeometryCancellation::default());
        cancellation.cancel_at.store(64, Ordering::Relaxed);
        let mut worker = LayoutEngine::new();
        worker.viewport_h = 50.0;
        worker.geometry_cancellation = Some(cancellation.clone());
        let mut private = live.clone_for_geometry();
        assert!(!run_geometry_task(|| worker.layout_geometry(&mut private, 100.0, 16.0)));
        let cancelled_calls = worker.layout_calls.get();
        assert!(cancelled_calls > 0);
        assert_eq!(cancellation.checkpoints.load(Ordering::Relaxed), 64);
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.border_rect, before);
        let mut owner = LayoutEngine::new();
        owner.viewport_h = 50.0;
        assert!(owner.geometry_cancellation.is_none());
        owner.layout_geometry(&mut live, 100.0, 16.0);
        assert!(owner.layout_calls.get() >= 4096);
        assert!(cancelled_calls * 100 < owner.layout_calls.get(),
            "cancellation must skip over 99% of this obsolete tail's box calls");
        assert_eq!(live.layout_generation, generation.wrapping_add(1));
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn geometry_cancellation_interrupts_recursive_intrinsic_queries() {
        for minimum in [false, true] {
            let (mut live, _) = auto_scaffold_fixture();
            let template = live.root.children[0].children[0].clone();
            live.root.children[0].children = (0..256).map(|index| {
                let mut node = template.clone();
                node.node_id = 100 + index;
                Arc::make_mut(&mut node.style).box_.width = crate::types::CssLength::Auto;
                node.text = "Private intrinsic measurement".into();
                node
            }).collect();
            let cancellation = Arc::new(GeometryCancellation::default());
            cancellation.cancel_at.store(8, Ordering::Relaxed);
            let mut worker = LayoutEngine::new();
            worker.geometry_cancellation = Some(cancellation.clone());
            assert!(!run_geometry_task(|| {
                if minimum { worker.min_content_width(&live.root, 16.0, 16.0); }
                else { worker.max_content_width(&live.root, 16.0, 16.0); }
            }));
            assert_eq!(cancellation.checkpoints.load(Ordering::Relaxed), 8);
            assert_eq!(worker.layout_calls.get(), 0);
        }
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn geometry_retirement_after_visible_handoff_stops_before_full_publication() {
        struct ReleaseWorker(Option<mpsc::Sender<()>>);
        impl ReleaseWorker {
            fn release(&mut self) {
                if let Some(sender) = self.0.take() { let _ = sender.send(()); }
            }
        }
        impl Drop for ReleaseWorker {
            fn drop(&mut self) { self.release(); }
        }
        let (mut live, mut engine) = auto_scaffold_fixture();
        let template = live.root.children[0].children[2].clone();
        live.root.children[0].children.extend((0..4096).map(|index| {
            let mut node = template.clone();
            node.node_id = 100 + index;
            node
        }));
        let generation = live.layout_generation;
        let before = live.root.layout.border_rect;
        let (announced, announcement) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let mut release = ReleaseWorker(Some(resume));
        let resumed = std::sync::Mutex::new(resumed);
        let once = AtomicBool::new(false);
        let wake = Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let _ = announced.send(());
                // No elapsed-time escape: the owner must retire this job while
                // it is still paused at the already-published visible prefix.
                let _ = resumed.lock().unwrap().recv();
            }
        });
        let mut job = GeometryPreparation::start_with_visible(
            &live, &engine, 100.0, 50.0, Some(wake)).unwrap();
        announcement.recv_timeout(Duration::from_secs(5)).unwrap();
        let snapshot = job.poll_visible(&live, &engine, 100.0, 50.0);
        assert!(job.running(), "worker must remain paused until explicit release");
        assert!(matches!(job.receiver.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "full result cannot exist while paused at the visible handoff");
        let checkpoints = job.cancellation.checkpoints.load(Ordering::Relaxed);
        job.retire();
        // Wake callbacks are outside the publication fence; retire cannot wait
        // for this callback or for the worker's remaining thousands of boxes.
        release.release();
        let snapshot = snapshot.unwrap().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while job.running() && Instant::now() < deadline { std::thread::yield_now(); }
        assert!(!job.running());
        assert!(job.cancellation.checkpoints.load(Ordering::Relaxed) <= checkpoints + 1);
        assert!(matches!(job.receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        assert_eq!(job.poll(&mut live, &mut engine, 100.0, 50.0), PreparationPoll::Unsupported);
        assert!(matches!(job.poll_visible(&live, &engine, 100.0, 50.0),
            Err(VisiblePrefixRejection::Finished)));
        assert_eq!(job.validate_visible_checkpoint(&live, &engine, &snapshot, 100.0, 50.0),
            Err(VisiblePrefixRejection::Finished));
        assert_eq!(job.finish_staged_synchronously(&mut live, &mut engine, 100.0, 50.0),
            PreparationPoll::Unsupported);
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.border_rect, before);
        job.cancel();
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn geometry_cancellation_restores_scoped_font_environments_and_completion() {
        use super::super::inline_layout::{cache_test_font_system, capture_font_metric_environment};
        let mut fonts = cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        let declaration = crate::css::FontFaceDecl {
            family: "Rune Cache Fixture".into(), ..Default::default()
        };
        crate::fonts::record_css_face(&mut fonts, id, &declaration);
        let faces = crate::fonts::capture_css_face_environment(&mut fonts);
        let metrics = capture_font_metric_environment();
        let cancellation = Arc::new(GeometryCancellation::default());
        let running = Arc::new(AtomicBool::new(true));
        let completion = Completion { running: running.clone(), wake: None };
        assert!(!run_geometry_task(|| {
            let _completion = completion;
            let mut worker_fonts = cosmic_text::FontSystem::new_with_locale_and_db(
                fonts.locale().to_owned(), fonts.db().clone());
            let _faces = crate::fonts::install_css_face_environment(&mut worker_fonts, &faces).unwrap();
            let _metrics = metrics.install();
            let _shaping = super::super::inline_layout::begin_inline_shaping_pass(&worker_fonts);
            cancellation.cancel();
            let mut worker = LayoutEngine::new();
            worker.geometry_cancellation = Some(cancellation.clone());
            worker.layout_box(&mut WebCore::new("div"),
                &super::super::Constraints::new(100.0, 0.0, 0.0, 16.0, 16.0));
        }));
        assert!(!running.load(Ordering::Acquire));
        assert!(crate::fonts::capture_css_face_environment(&mut fonts) == faces);
        assert!(capture_font_metric_environment() == metrics);
        let _next_shaping_pass = super::super::inline_layout::begin_inline_shaping_pass(&fonts);
    }

    #[test]
    fn geometry_retirement_fences_both_publication_channels() {
        let cancellation = GeometryCancellation::default();
        let (sender, receiver) = mpsc::channel();
        assert!(cancellation.publish(|| sender.send(1).is_ok()));
        cancellation.cancel();
        assert!(!cancellation.publish(|| sender.send(2).is_ok()));
        assert_eq!(receiver.try_recv().unwrap(), 1);
        assert!(receiver.try_recv().is_err());
        let (sender, receiver) = mpsc::sync_channel(1);
        assert!(!cancellation.publish(|| sender.try_send(3).is_ok()));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn dropping_geometry_preparation_signals_cancellation_without_live_mutation() {
        let (live, engine, job, _, _) = visible_prefix_fixture();
        let cancellation = job.cancellation.clone();
        let generation = live.layout_generation;
        let before = live.root.layout.border_rect;
        assert!(!cancellation.cancelled.load(Ordering::Acquire));
        drop(job);
        assert!(cancellation.cancelled.load(Ordering::Acquire));
        assert_eq!(live.layout_generation, generation);
        assert_eq!(live.root.layout.border_rect, before);
        assert!(engine.geometry_cancellation.is_none());
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn geometry_cancellation_boundary_does_not_swallow_unrelated_panics() {
        let result = std::panic::catch_unwind(|| run_geometry_task(||
            std::panic::resume_unwind(Box::new("unrelated layout failure"))));
        assert_eq!(*result.unwrap_err().downcast::<&str>().unwrap(), "unrelated layout failure");
    }

    #[test]
    fn registered_alias_overlap_and_metric_overrides_match_owner_geometry() {
        use super::super::inline_layout::{cache_test_font_system, capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        for (adjusted, initial) in [(false, false), (true, false), (false, true), (true, true)] {
            let metrics = if adjusted {
                FontMetricOverride { size_adjust: Some(1.25), ascent: Some(0.9),
                    descent: Some(0.2), line_gap: Some(0.1) }
            } else { FontMetricOverride::default() };
            let mut fonts = cache_test_font_system(false);
            let base = fonts.db().faces().next().unwrap().clone();
            let mut ids = Vec::new();
            // Both ranges include U+0020: css-fonts-4 §5.1 skips a family that
            // cannot render a space when picking the first available font, and
            // this test transfers that font's metric overrides.
            let declarations = ["U+20-5A", "U+20-7A"].map(|range| crate::css::FontFaceDecl {
                family: "Geometry Transfer".into(), unicode_range: Some(range.into()),
                weight: Some("400".into()),
                size_adjust: adjusted.then(|| "125%".into()),
                ascent_override: adjusted.then(|| "90%".into()),
                descent_override: adjusted.then(|| "20%".into()),
                line_gap_override: adjusted.then(|| "10%".into()),
                ..Default::default()
            });
            for declaration in &declarations {
                assert_eq!(super::super::font_face_metric_override(declaration), metrics);
            }
            for _ in 0..2 {
                let mut alias = base.clone();
                alias.id = fontdb::ID::dummy();
                alias.families = vec![("Geometry Transfer".into(), fontdb::Language::English_UnitedStates)];
                ids.push(fonts.db_mut().push_face_info(alias));
            }
            crate::fonts::record_css_face(&mut fonts, ids[1], &declarations[1]);
            crate::fonts::record_css_face(&mut fonts, ids[0], &declarations[0]);
            crate::fonts::sync_css_face_order(&mut fonts, &declarations);
            let mut doc = crate::parse_html("<style>body{margin:0}p{margin:0;width:100px;font-family:'Geometry Transfer';font-size:20px}</style><p id=probe>ABC abc wrapped words</p>");
            set_font_metric_override("Geometry Transfer", metrics);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            engine.viewport_h = 200.0;
            let (mut job, reference) = if initial {
                doc.viewport_w = 320.0;
                doc.viewport_h = 200.0;
                doc.stylesheet.set_media_environment(320.0, 200.0, doc.device_pixel_ratio);
                doc.stylesheet.font_faces = declarations.to_vec();
                let mut reference = doc.clone();
                let job = GeometryPreparation::start_initial_after_full_cascade(
                    &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
                assert_eq!(super::super::inline_layout::font_size_adjust_scale(
                    &fonts, "Geometry Transfer"), if adjusted { 1.25 } else { 1.0 },
                    "canonical initial staging must preserve the requested metric case");
                // A post-capture reference must not shape using the live owner
                // database or mutate its thread-local face/metric revisions.
                let mut reference_fonts = cosmic_text::FontSystem::new_with_locale_and_db(
                    fonts.locale().to_owned(), fonts.db().clone());
                {
                    let _faces = crate::fonts::install_css_face_environment(&mut reference_fonts,
                        job.inputs.css_faces.as_ref().unwrap()).unwrap();
                    let _metrics = job.inputs.font_metrics.install();
                    let mut reference_engine = LayoutEngine::new();
                    reference_engine.viewport_h = 200.0;
                    reference_engine.font_system = Some(&mut reference_fonts);
                    reference_engine.layout_after_full_cascade(&mut reference, 320.0);
                    assert_eq!(super::super::inline_layout::font_size_adjust_scale(
                        &reference_fonts, "Geometry Transfer"), if adjusted { 1.25 } else { 1.0 });
                    if adjusted {
                        let probe = reference.get_element_by_id("probe").unwrap();
                        assert_eq!(super::super::inline_layout::font_metrics_for_style(
                            Some(&mut reference_fonts), &reference.find_webcore(probe).unwrap().style, 20.0),
                            (23.0, 5.0, 31.0), "adjusted ascent/descent/gap must not become defaults");
                    }
                }
                assert_eq!(font_signature(&engine), job.inputs.font_signature,
                    "reference layout must not change owner font resources");
                assert!(css_face_environment(&engine).as_ref() == job.inputs.css_faces.as_deref(),
                    "reference layout must restore owner CSS face environment");
                assert!(&capture_font_metric_environment() == job.inputs.font_metrics.as_ref(),
                    "reference layout must restore owner metric environment");
                assert!(job.inputs.matches(&doc, &engine, 320.0, 200.0),
                    "isolated reference must leave the captured owner inputs valid");
                (job, reference)
            } else {
                engine.layout(&mut doc, 320.0);
                let id = doc.get_element_by_id("probe").unwrap();
                doc.find_webcore_mut(id).unwrap().text.push_str(" Additional words");
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                let mut reference = doc.clone();
                engine.layout_geometry(&mut reference, 320.0, engine.root_font_px);
                (GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap(), reference)
            };
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
            assert_eq!(super::super::inline_layout::font_size_adjust_scale(
                &fonts, "Geometry Transfer"), if adjusted { 1.25 } else { 1.0 });
            assert_geometry_payload_equal(&doc.root, &reference.root);
        }
    }

    #[test]
    fn geometry_font_environment_transfer_shares_payloads_without_weakening_invalidation() {
        use super::super::inline_layout::{cache_test_font_system, capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        let (live, mut engine, mut job, _, _) = visible_prefix_fixture();
        let mut fonts = cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        crate::fonts::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
            family: "Rune Cache Fixture".into(), ..Default::default()
        });
        engine.font_system = Some(&mut fonts);
        job.inputs.css_faces = css_face_environment(&engine).map(Arc::new);
        job.inputs.font_signature = font_signature(&engine);
        job.inputs.font_metrics = Arc::new(capture_font_metric_environment());
        let (worker_faces, worker_metrics) = job.inputs.shared_font_environments();
        let faces = job.inputs.css_faces.as_ref().unwrap();
        assert!(Arc::ptr_eq(faces, worker_faces.as_ref().unwrap()));
        assert!(Arc::ptr_eq(&job.inputs.font_metrics, &worker_metrics));
        assert_eq!(Arc::strong_count(faces), 2);
        assert_eq!(Arc::strong_count(&job.inputs.font_metrics), 2);
        assert!(job.inputs.matches(&live, &engine, 100.0, 50.0));
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        assert!(!job.inputs.matches(&live, &engine, 100.0, 50.0));
        assert!(Arc::ptr_eq(&job.inputs.font_metrics, &worker_metrics),
            "owner mutation must not replace the captured worker environment");
    }

    #[test]
    fn geometry_job_scoped_font_faces_unrelated_registration_preserves_commit() {
        let (mut fonts, declarations) = geometry_job_scoped_faces("Geometry Scoped Owner");
        let (mut doc, mut engine) = initial_fixture(
            "<style>body{margin:0}p{margin:0;width:100px;font:20px 'Geometry Scoped Owner'}</style><p>ABC abc wrapped words</p>", 320.0);
        engine.font_system = Some(&mut fonts);
        doc.stylesheet.font_faces = declarations.to_vec();
        let mut reference = doc.clone();
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let signature = job.inputs.font_signature;
        let generation = doc.layout_generation;
        let global = crate::fonts::css_face_revision();
        let (mut unrelated, unrelated_declarations) = geometry_job_scoped_faces("Geometry Scoped Other");
        assert!(crate::fonts::css_face_revision() > global);
        crate::fonts::sync_css_face_order(&mut unrelated,
            &[unrelated_declarations[1].clone(), unrelated_declarations[0].clone()]);
        crate::fonts::sync_css_face_order(&mut unrelated, &unrelated_declarations);
        assert_eq!(font_signature(&engine), signature);
        assert!(css_face_environment(&engine).as_ref() == job.inputs.css_faces.as_deref());
        assert!(super::super::inline_layout::capture_font_metric_environment() == *job.inputs.font_metrics);
        assert!(job.inputs.matches(&doc, &engine, 320.0, 200.0));
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Applied);
        assert_eq!(doc.layout_generation, generation + 1);
        assert_eq!(engine.layout_call_count(), 0, "accepted worker must not redo owner layout");
        let mut reference_engine = LayoutEngine::new();
        reference_engine.viewport_h = 200.0;
        reference_engine.font_system = Some(&mut fonts);
        reference_engine.layout_after_full_cascade(&mut reference, 320.0);
        assert_geometry_payload_equal(&doc.root, &reference.root);
        assert_eq!(doc.layout_generation, reference.layout_generation);
    }

    #[test]
    fn geometry_job_scoped_font_faces_own_reorder_return_rejects_atomically() {
        let (mut fonts, declarations) = geometry_job_scoped_faces("Geometry Scoped History");
        let (mut doc, mut engine) = initial_fixture(
            "<style>body{margin:0}p{margin:0;width:100px;font:20px 'Geometry Scoped History'}</style><p>ABC abc wrapped words</p>", 320.0);
        engine.font_system = Some(&mut fonts);
        doc.stylesheet.font_faces = declarations.to_vec();
        let mut job = GeometryPreparation::start_initial_after_full_cascade(
            &mut doc, &mut engine, 320.0, 200.0, None).unwrap();
        let generation = doc.layout_generation;
        let original = doc.root.layout.border_rect;
        let style = doc.root.style.clone();
        let signature = job.inputs.font_signature;
        crate::fonts::sync_css_face_order(&mut fonts,
            &[declarations[1].clone(), declarations[0].clone()]);
        assert_eq!(job.inputs.mismatch(&doc, &engine, 320.0, 200.0),
            Some(crate::profile::Phase::GeometryPrepareStaleFontFaces));
        crate::fonts::sync_css_face_order(&mut fonts, &declarations);
        assert_eq!(font_signature(&engine), signature);
        assert!(super::super::inline_layout::capture_font_metric_environment() == *job.inputs.font_metrics);
        assert_eq!(job.inputs.mismatch(&doc, &engine, 320.0, 200.0),
            Some(crate::profile::Phase::GeometryPrepareStaleFontFaces),
            "own order change-and-return retains the revision barrier");
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(doc.root.layout.border_rect, original);
        assert!(Arc::ptr_eq(&doc.root.style, &style));
        assert_eq!(engine.layout_call_count(), 0);
    }

    fn geometry_job_scoped_faces(name: &str) -> (cosmic_text::FontSystem, [crate::css::FontFaceDecl; 2]) {
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        let base = fonts.db().faces().next().unwrap().clone();
        let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
            family: name.into(), unicode_range: Some(range.into()), weight: Some("400".into()),
            ..Default::default()
        });
        for declaration in &declarations {
            let mut alias = base.clone();
            alias.id = fontdb::ID::dummy();
            alias.families = vec![(name.into(), fontdb::Language::English_UnitedStates)];
            let id = fonts.db_mut().push_face_info(alias);
            crate::fonts::record_css_face(&mut fonts, id, declaration);
        }
        crate::fonts::sync_css_face_order(&mut fonts, &declarations);
        (fonts, declarations)
    }

    #[test]
    fn font_environment_changes_during_job_reject_commit_atomically() {
        use super::super::inline_layout::{cache_test_font_system, capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        for change in 0..3 {
            set_font_metric_override("Rune Cache Fixture", FontMetricOverride::default());
            let (mut doc, mut engine) = fixture();
            let mut fonts = cache_test_font_system(false);
            let id = fonts.db().faces().next().unwrap().id;
            let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
                family: "Rune Cache Fixture".into(), unicode_range: Some(range.into()),
                ..Default::default()
            });
            crate::fonts::record_css_face(&mut fonts, id, &declarations[0]);
            crate::fonts::record_css_face(&mut fonts, id, &declarations[1]);
            crate::fonts::sync_css_face_order(&mut fonts, &declarations);
            engine.font_system = Some(&mut fonts);
            let signature = font_signature(&engine);
            let generation = doc.layout_generation;
            let original = doc.root.layout.border_rect;
            let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
            match change {
                0 => crate::fonts::sync_css_face_order(&mut fonts,
                    &[declarations[1].clone(), declarations[0].clone()]),
                1 => crate::fonts::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
                    family: "Rune Cache Fixture".into(), unicode_range: Some("U+61-7A".into()),
                    ..Default::default()
                }),
                _ => set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
                    ascent: Some(1.2), ..Default::default()
                }),
            }
            assert_eq!(font_signature(&engine), signature, "database signature must remain unchanged");
            assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(doc.root.layout.border_rect, original);
        }
    }

    #[test]
    fn owner_font_replacement_rejects_prepared_geometry() {
        let (mut doc, mut engine) = fixture();
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        engine.font_system = Some(&mut fonts);
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 200.0, None).unwrap();
        let mut replacement = super::super::inline_layout::cache_test_font_system(true);
        engine.font_system = Some(&mut replacement);
        assert_eq!(finish(&mut job, &mut doc, &mut engine, 320.0, 200.0), PreparationPoll::Stale);
    }

    #[test]
    fn eligibility_rejects_initial_style_shadow_and_media_changes() {
        let (mut doc, mut engine) = fixture();
        assert!(GeometryPreparation::eligible(&doc, &engine, 320.0, 200.0));
        engine.last_cascade_vw = f32::NAN;
        assert!(!GeometryPreparation::eligible(&doc, &engine, 320.0, 200.0));
        engine.last_cascade_vw = 320.0;
        doc.style_dirty = true;
        assert!(!GeometryPreparation::eligible(&doc, &engine, 320.0, 200.0));
        doc.style_dirty = false;
        doc.stylesheet.parse_and_add_author("@media(min-width:400px){div{width:200px}}");
        assert!(!GeometryPreparation::eligible(&doc, &engine, 500.0, 200.0));
        let id = doc.get_element_by_id("box").unwrap();
        doc.find_webcore_mut(id).unwrap().attach_shadow(crate::types::ShadowMode::Open, "");
        assert!(!GeometryPreparation::eligible(&doc, &engine, 320.0, 200.0));
    }
}
