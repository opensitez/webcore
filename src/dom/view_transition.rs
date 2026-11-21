//! Same-document view transitions — css-view-transitions-1 §7 (algorithms).
//!
//! The state of the document's active view transition lives here, behind
//! one `Option<Box<_>>` on `Document`; nothing grows on a node or a style.
//! The renderer captures images (`renderer::view_transition`), and the
//! script host drives the steps: `start_view_transition`, then at the next
//! rendering opportunity the old-state capture, the update callback, then
//! `activate_view_transition` and, each frame, `view_transition_frame`.
//!
//! webcore has no script engine of its own: the only caller of these steps
//! today is the test replay (`tests/script_replay.rs`).

use crate::renderer::view_transition::ScopedOverlayCommands;
use crate::types::{ClientRectSource, Display, Document, Rect, WebCore};
use std::sync::Arc;

/// `ViewTransition`'s phase (css-view-transitions-1 §4.3), without "done":
/// a finished or skipped transition is no longer the active one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtPhase {
    PendingCapture,
    UpdateCallbackCalled,
    NewStateCaptured,
    Animating,
}

/// A captured image: premultiplied RGBA at `scale` device pixels per CSS
/// pixel, `width`×`height` device pixels.
#[derive(Clone, Debug)]
pub struct VtImage {
    pub pixels: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// Raster density by axis. Usually equal to `scale`; view-transition
    /// captures may use separate densities for axis-aligned non-uniform group
    /// transforms so their image can be sampled at the final device size.
    pub raster_scale_x: f32,
    pub raster_scale_y: f32,
    /// How far the capture reaches past the border box, in CSS px (top,
    /// right, bottom, left): its ink overflow plus the element's sub-pixel
    /// phase, so the image lands on the device pixels the element painted.
    /// The image's natural size stays the border box's
    /// (css-view-transitions-1 §7.4 "capture the image").
    pub ink_outset: [f32; 4],
}

/// The rendering characteristics captured with an element
/// (css-view-transitions-1 §7.3.1, "capture the old state").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VtGeometry {
    pub width: f32,
    pub height: f32,
    /// Maps the border box from the snapshot containing block origin to
    /// its visual position: `[a, b, c, d, e, f]` about the box's top left.
    pub transform: [f32; 6],
    /// The equivalent plane mapping when perspective cannot be represented
    /// by the affine transform.
    projection: Option<[f32; 9]>,
    pub writing_mode: String,
    pub direction: String,
    pub text_orientation: String,
    pub mix_blend_mode: String,
    pub backdrop_filter: String,
    pub color_scheme: String,
    pub(crate) border_widths: [f32; 4],
    pub(crate) border_shape: Option<Box<VtBorderShape>>,
}

pub(crate) const VT_BORDER_RADII: [&str; 4] = ["border-top-left-radius", "border-top-right-radius",
    "border-bottom-right-radius", "border-bottom-left-radius"];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VtBorderShape {
    pub radii: [String; 4],
    pub corners: [f32; 4],
}

impl VtGeometry {
    /// The `transform` value for the group, whose `transform-origin` is its
    /// centre: `translate(-o) · M · translate(o)` paints like `M` about the
    /// top left.
    pub fn transform_css(&self) -> String {
        self.transform_css_matrix(self.transform, self.projection)
    }

    pub(crate) fn nested_transform_css(&self, parent: &Self, border: [f32; 4]) -> String {
        use crate::renderer::transform_3d as t3d;
        let plane = |geometry: &Self| geometry.projection
            .unwrap_or_else(|| t3d::affine_homography(geometry.transform));
        let offset = t3d::affine_homography([1.0, 0.0, 0.0, 1.0, border[3], border[0]]);
        let parent_padding = t3d::multiply_3x3(&plane(parent), &offset);
        let Some(inverse) = t3d::invert_3x3(&parent_padding) else { return self.transform_css() };
        let relative = t3d::multiply_3x3(&inverse, &plane(self));
        if let Some(affine) = t3d::homography_affine(&relative) {
            self.transform_css_matrix(affine, None)
        } else {
            self.transform_css_matrix(self.transform, Some(relative))
        }
    }

    fn transform_css_matrix(&self, transform: [f32; 6], projection: Option<[f32; 9]>) -> String {
        let (ox, oy) = (self.width / 2.0, self.height / 2.0);
        if let Some(projection) = &projection {
            use crate::renderer::transform_3d::{affine_homography, multiply_3x3};
            let to_center = affine_homography([1.0, 0.0, 0.0, 1.0, ox, oy]);
            let from_center = affine_homography([1.0, 0.0, 0.0, 1.0, -ox, -oy]);
            let [a, b, c, d, e, f, g, h, i] =
                multiply_3x3(&from_center, &multiply_3x3(projection, &to_center));
            // Embed the plane map in a column-major CSS matrix3d.
            return format!("matrix3d({a}, {d}, 0, {g}, {b}, {e}, 0, {h}, 0, 0, 1, 0, {c}, {f}, 0, {i})");
        }
        let [a, b, c, d, e, f] = transform;
        // translate(-o) · M · translate(o): the linear part stays, the
        // translation becomes M·o + t − o.
        let tx = a * ox + c * oy + e - ox;
        let ty = b * ox + d * oy + f - oy;
        format!("matrix({a}, {b}, {c}, {d}, {tx}, {ty})")
    }
}

/// Independently captured top-layer boxes share their owner's DOM ID.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CaptureSubject {
    Element(u32),
    Backdrop(u32),
}

/// Used names pair snapshots independently of the CSS pseudo name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CaptureName {
    Authored(String),
    AutoId(String),
    Local { transition: u32, subject: CaptureSubject },
}

impl CaptureName {
    fn css_name(&self) -> String {
        match self {
            Self::Authored(name) => name.clone(),
            Self::AutoId(id) => {
                use std::fmt::Write;
                let mut name = String::from("-ua-id-");
                for byte in id.bytes() { let _ = write!(name, "{byte:02x}"); }
                name
            }
            Self::Local { transition, subject: CaptureSubject::Element(node) } => format!("-ua-element-{transition}-{node}"),
            Self::Local { transition, subject: CaptureSubject::Backdrop(owner) } => format!("-ua-backdrop-{transition}-{owner}"),
        }
    }

    pub(crate) fn into_capture(self) -> CapturedElement {
        match self {
            Self::Authored(name) => CapturedElement { name, ..Default::default() },
            generated => CapturedElement {
                name: generated.css_name(), generated_name: Some(generated), ..Default::default()
            },
        }
    }

    fn matches(&self, capture: &CapturedElement) -> bool {
        match self {
            Self::Authored(name) => capture.generated_name.is_none() && capture.name == *name,
            generated => capture.generated_name.as_ref() == Some(generated),
        }
    }
}

pub(crate) struct DiscoveredCapture {
    pub subject: CaptureSubject,
    pub name: CaptureName,
    pub parent: Option<CaptureName>,
}

/// A `captured element` struct (css-view-transitions-1 §7.1.3).
#[derive(Clone, Debug, Default)]
pub struct CapturedElement {
    pub name: String,
    pub(crate) generated_name: Option<CaptureName>,
    pub(crate) old_group_name: Option<CaptureName>,
    pub(crate) old_subject: Option<CaptureSubject>,
    /// The containing group in `ViewTransitionState::named`.
    pub(crate) group_parent: Option<usize>,
    pub classes: Vec<String>,
    pub old_image: Option<VtImage>,
    pub old: Option<VtGeometry>,
    pub new_element: Option<u32>,
    pub(crate) new_backdrop_owner: Option<u32>,
    pub new_image: Option<VtImage>,
    /// The new element's geometry, refreshed each frame ("update
    /// pseudo-element styles").
    pub new: Option<VtGeometry>,
}

impl CapturedElement {
    pub fn both(&self) -> bool { self.old_image.is_some() && self.has_new_capture() }

    pub(crate) fn has_new_capture(&self) -> bool {
        self.new_element.is_some() || self.new_backdrop_owner.is_some()
    }

    pub(crate) fn new_subject(&self) -> Option<CaptureSubject> {
        self.new_element.map(CaptureSubject::Element)
            .or_else(|| self.new_backdrop_owner.map(CaptureSubject::Backdrop))
    }

    /// The group's styles: the new element's, else the old one's.
    pub fn geometry(&self) -> Option<&VtGeometry> { self.new.as_ref().or(self.old.as_ref()) }
}

/// The active view transition on a document or element.
#[derive(Clone, Debug)]
pub struct ViewTransitionState {
    /// Identifies the transition to the script host.
    pub id: u32,
    pub phase: VtPhase,
    /// Named elements in paint order (an ordered map by name).
    pub named: Vec<CapturedElement>,
    /// The snapshot containing block size at the old-state capture.
    pub initial_size: (f32, f32),
    /// When the pseudo-elements' animations started (activation).
    pub start: Option<std::time::Instant>,
    /// The root element was captured in the new state.
    pub root_new: bool,
    /// `ViewTransitionTypeSet`.
    pub types: Vec<String>,
    /// The frame at the old-state capture, shown while rendering is
    /// suppressed (§4.4, "document rendering suppression for view
    /// transitions": from the capture until activation).
    pub suppressed_frame: Option<VtImage>,
    /// The names the pseudo-elements' animation target ids stand for
    /// (`css::view_transition::pseudo_id`): a name keeps its slot for the
    /// whole transition, so an effect created by script before the
    /// pseudo-element exists targets it once it does.
    pub pseudo_names: Vec<String>,
    /// Unsettled promises passed to `waitUntil()` (css-view-transitions-2
    /// §5.2, "extended lifetime promises"): the transition does not finish
    /// while any is pending.
    pub lifetime_holds: u32,
    /// An outbound cross-document transition (css-view-transitions-2 §7.3):
    /// it only captures the old state, then hands it to the new document.
    pub outbound: bool,
    /// An inbound cross-document transition (§7.4): its old state came from
    /// the previous document, its update callback is done.
    pub inbound: bool,
}

/// Active element-owned transitions in creation order.
#[derive(Debug, Default)]
pub(crate) struct ScopedViewTransitions {
    active: Vec<(u32, ViewTransitionState)>,
    layers: Vec<ScopedViewTransitionLayer>,
}

#[derive(Debug)]
struct ScopedViewTransitionLayer {
    id: u32,
    commands: Arc<ScopedOverlayCommands>,
    targets: crate::css::view_transition::ScopedPseudoTargets,
    sampled_effects: bool,
    geometry_pending: bool,
    incoming_images_pending: bool,
    scope_size: (f32, f32),
}

impl ScopedViewTransitions {
    fn index_of(&self, owner: u32) -> Option<usize> {
        self.active.iter().position(|(id, _)| *id == owner)
    }

    fn remove(&mut self, index: usize) -> (ViewTransitionState, Option<crate::css::view_transition::ScopedPseudoTargets>) {
        let (_, state) = self.active.remove(index);
        let targets = self.layers.iter().position(|layer| layer.id == state.id)
            .map(|index| self.layers.remove(index).targets);
        (state, targets)
    }
}

/// `ViewTransitionParams` (css-view-transitions-2 §7.1): the old document's
/// captured state, handed to the new document across a navigation. Plain
/// owned data (the images are shared pixel buffers), so it outlives the old
/// `Document` and its renderer.
#[derive(Clone, Debug)]
pub struct ViewTransitionParams {
    pub named: Vec<CapturedElement>,
    pub initial_size: (f32, f32),
    pub suppressed_frame: Option<VtImage>,
}

impl ViewTransitionState {
    fn pending(id: u32, types: Vec<String>, initial_size: (f32, f32)) -> Self {
        Self {
            id, phase: VtPhase::PendingCapture, named: Vec::new(), initial_size,
            start: None, root_new: false, types, suppressed_frame: None, pseudo_names: Vec::new(),
            lifetime_holds: 0, outbound: false, inbound: false,
        }
    }

    /// The slot of `name` among the pseudo-element target names, if known.
    pub(crate) fn pseudo_slot(&self, name: &str) -> Option<usize> {
        self.pseudo_names.iter().position(|known| known == name)
    }

    /// Merge the new participants into this transition's old capture slots.
    fn record_new_view_transition_state(&mut self, found: Vec<DiscoveredCapture>,
        geometries: Vec<(Option<VtGeometry>, Vec<String>)>) {
        let mut parents: Vec<_> = self.named.iter_mut().map(|capture| capture.old_group_name.take()).collect();
        // css-view-transitions-2: the new element's class list replaces the
        // old one's.
        for (DiscoveredCapture { subject, name, parent }, (geometry, classes)) in found.into_iter().zip(geometries) {
            let index = match self.named.iter().position(|capture| name.matches(capture)) {
                Some(index) => index,
                None => {
                    self.named.push(name.into_capture());
                    parents.push(None);
                    self.named.len() - 1
                }
            };
            match subject {
                CaptureSubject::Element(id) => self.named[index].new_element = Some(id),
                CaptureSubject::Backdrop(owner) => self.named[index].new_backdrop_owner = Some(owner),
            }
            self.named[index].new = geometry;
            self.named[index].classes = classes;
            // Use the new ancestry for participants that survive the update,
            // and the old ancestry for exits (csswg-drafts #10631).
            parents[index] = parent;
        }
        for (index, parent) in parents.into_iter().enumerate() {
            self.named[index].group_parent = parent.and_then(|name| self.named.iter()
                .position(|capture| name.matches(capture)));
        }
        if self.named.iter().any(|capture| capture.generated_name.is_some()) {
            // A generated CSS name must stay distinct even when the author
            // chooses the same spelling as a generated key.
            let mut used: std::collections::HashSet<_> = self.named.iter()
                .filter(|capture| capture.generated_name.is_none())
                .map(|capture| capture.name.clone()).collect();
            for capture in self.named.iter_mut().filter(|capture| capture.generated_name.is_some()) {
                while !used.insert(capture.name.clone()) { capture.name.push('-'); }
            }
        }
        let names: Vec<String> = self.named.iter().map(|capture| capture.name.clone()).collect();
        for name in &names { self.pseudo_slot_for(name); }
    }

    /// The slot of `name`, registering it.
    pub(crate) fn pseudo_slot_for(&mut self, name: &str) -> usize {
        self.pseudo_slot(name).unwrap_or_else(|| { self.pseudo_names.push(name.to_string()); self.pseudo_names.len() - 1 })
    }
}

/// Why a transition ended, for the script host to settle its promises.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VtEnd {
    /// Its animations finished: `finished` resolves.
    Finished(u32),
    /// Skipped with a `DOMException` name: `ready` rejects, `finished`
    /// follows `updateCallbackDone`.
    Skipped(u32, &'static str),
}

static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// The clock the transition's animations run on: the frame clock the
/// tests drive, else the wall clock.
pub(crate) fn now() -> std::time::Instant {
    #[cfg(any(test, feature = "replay"))]
    if let Some(now) = crate::frame::inset_animation_work_tests::now() { return now; }
    std::time::Instant::now()
}

/// An element's `view-transition-class` list, decoded
/// (css-view-transitions-2 §3.3). Like the name, the class list must
/// come from the originating transition's tree scope.
fn capture_style_classes(style: &crate::types::ComputedStyle, tree_scope: u32) -> Vec<String> {
    if crate::css::tree_scope::of(style, crate::css::tree_scope::VIEW_TRANSITION_CLASS) != tree_scope {
        return Vec::new();
    }
    style.rare().view_transition_class().map_or_else(Vec::new, |classes|
        classes.0.iter().filter_map(|class| crate::css::view_transition::decode_ident(class)).collect())
}

fn visible_backdrop_style(node: &WebCore) -> Option<&crate::types::ComputedStyle> {
    node.style.backdrop_style.as_deref().filter(|style| {
        node.rendered_in_top_layer() && style.box_.display != Display::None
    })
}

/// Normal inline fragments are laid out in one document coordinate space.
/// A publication that also includes separately transformed descendant boxes
/// still uses the existing CSSOM bounds for its snapshot.
fn uses_inline_snapshot_fragments(node: &WebCore) -> bool {
    node.used_display() == Display::Inline && !node.transform_applies()
        && !node.layout.box_fragments.is_empty()
        && !node.layout.client_rect_publication.as_deref()
            .and_then(|publication| publication.sources.as_deref())
            .is_some_and(|sources| sources.iter().any(|source| matches!(source, ClientRectSource::DescendantBox { .. })))
}

/// Line boxes of an inline do not count as fragmentation for capture
/// eligibility (css-view-transitions-1 §7.3.1).
fn has_fragmented_snapshot_box(node: &WebCore) -> bool {
    crate::layout::block::fragmentable_display(node) && node.layout.box_fragments.len() > 1
}

impl Document {
    /// `document.startViewTransition()` (css-view-transitions-1 §5.1): the
    /// new transition's id, and the skipped transition, if any.
    pub fn start_view_transition(&mut self, types: Vec<String>) -> (u32, Option<VtEnd>) {
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.document_hidden() { return (id, Some(VtEnd::Skipped(id, "InvalidStateError"))); }
        let skipped = self.view_transition.as_ref().map(|old| VtEnd::Skipped(old.id, "AbortError"));
        if skipped.is_some() { self.clear_view_transition(); }
        self.view_transition = Some(Box::new(ViewTransitionState::pending(id, types, (self.viewport_w, self.viewport_h))));
        // css-view-transitions-2 #the-active-view-transition-pseudo: the root matches once the document
        // owns a transition, including before old-state capture.
        self.style_dirty = true;
        (id, skipped)
    }

    /// "Resolve @view-transition rule" (css-view-transitions-2 §7.1) for
    /// this document: `Some(types)` when it opts in (`navigation: auto`).
    pub fn resolve_view_transition_rule(&self) -> Option<Vec<String>> {
        if self.document_hidden() { return None; }
        self.stylesheet.resolve_view_transition(self.viewport_w, self.viewport_h)
    }

    /// "Setup cross-document view-transition" (css-view-transitions-2 §7.3)
    /// on the old document, as a navigation commits: nothing for a reload
    /// or when the document does not opt in; else an outbound transition,
    /// pending capture, with the rule's types (the `viewTransition` of
    /// `pageswap`). Returns its id, its types and the same-document
    /// transition it skipped, if any.
    pub fn start_outbound_view_transition(&mut self, reload: bool) -> Option<(u32, Vec<String>, Option<VtEnd>)> {
        if reload { return None; }
        let types = self.resolve_view_transition_rule()?;
        let (id, skipped) = self.start_view_transition(types.clone());
        if let Some(vt) = self.view_transition.as_deref_mut() { vt.outbound = true; }
        Some((id, types, skipped))
    }

    /// The outbound transition's captured old state, after
    /// `Renderer::capture_view_transition_old`; the transition ends here
    /// (its document is going away). `None` when it was skipped (in
    /// `pageswap`, or by a duplicate name) or not captured.
    pub fn take_outbound_view_transition_params(&mut self) -> Option<ViewTransitionParams> {
        let vt = self.view_transition.as_deref()?;
        if !vt.outbound { return None; }
        if vt.phase != VtPhase::UpdateCallbackCalled {
            self.clear_view_transition();
            return None;
        }
        let vt = self.view_transition.take()?;
        self.style_dirty = true;
        let ViewTransitionState { mut named, initial_size, suppressed_frame, .. } = *vt;
        // A captured node ID only identifies a participant in this document.
        for capture in &mut named {
            capture.old_subject = None;
        }
        Some(ViewTransitionParams { named, initial_size, suppressed_frame })
    }

    /// "Resolve inbound cross-document view-transition"
    /// (css-view-transitions-2 §7.4) as the new document is revealed: no
    /// transition unless this document opts in too; else the active
    /// transition, its old state from `params`, its update callback done
    /// and its types this document's rule's. The host activates it next
    /// (`activate_view_transition`) and passes it in `pagereveal`.
    pub fn start_inbound_view_transition(&mut self, params: ViewTransitionParams) -> Option<(u32, Vec<String>)> {
        let types = self.resolve_view_transition_rule()?;
        if self.view_transition.is_some() { self.clear_view_transition(); }
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ViewTransitionParams { named, initial_size, suppressed_frame } = params;
        self.view_transition = Some(Box::new(ViewTransitionState {
            id, phase: VtPhase::UpdateCallbackCalled, named, initial_size, start: None, root_new: false,
            types: types.clone(), suppressed_frame, pseudo_names: Vec::new(), lifetime_holds: 0,
            outbound: false, inbound: true,
        }));
        self.style_dirty = true;
        Some((id, types))
    }

    /// The active transition, if any.
    pub fn active_view_transition(&self) -> Option<&ViewTransitionState> { self.view_transition.as_deref() }

    /// Reserve a state for an element-owned transition, settling layout first.
    /// If a transition is skipped, its ID identifies the old replacement or
    /// the newly rejected transition.
    pub fn start_element_view_transition(&mut self, owner: u32, types: Vec<String>) -> (u32, Option<VtEnd>) {
        let outbound = self.active_view_transition().is_some_and(|state| state.outbound);
        let root = if outbound {
            None
        } else {
            self.flush_standalone_computed_style();
            self.scoped_view_transition_root(owner)
        };
        let Some(root) = root else {
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return (id, Some(VtEnd::Skipped(id, "InvalidStateError")));
        };
        if self.root_element_id() == Some(owner) {
            return self.start_view_transition(types);
        }
        let size = (root.layout.border_rect.w, root.layout.border_rect.h);
        let had_intrinsic_hold = root.has_scoped_view_transition_intrinsic_hold();
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let registry = self.scoped_view_transitions.get_or_insert_with(Box::default);
        let previous = registry.index_of(owner).map(|index| registry.remove(index));
        registry.active.push((owner, ViewTransitionState::pending(id, types, size)));
        self.style_dirty = true;
        if previous.is_none() || had_intrinsic_hold {
            self.update_element_view_transition_containment(owner, true, None);
        }
        let skipped = previous.map(|(state, targets)| {
            if let Some(targets) = targets { self.clear_scoped_view_transition_animations(owner, &state, targets, true); }
            VtEnd::Skipped(state.id, "AbortError")
        });
        (id, skipped)
    }

    pub(crate) fn update_element_view_transition_containment(&mut self, owner: u32,
        enabled: bool, held_size: Option<(f32, f32)>) {
        if self.root.update_scoped_layout_containment(Some(owner), enabled, held_size) {
            self.style_dirty = true;
        }
        // A callback can detach the original while a projected copy is still
        // present. The detached subtree must also lose its used containment.
        if !enabled && let Some(node) = self.find_webcore_mut(owner) {
            node.set_own_scoped_layout_containment(false, None);
        }
    }

    /// The active transition for `owner`, including the document-root alias.
    pub fn active_element_view_transition(&self, owner: u32) -> Option<&ViewTransitionState> {
        if self.root_element_id() == Some(owner) && let Some(state) = self.active_view_transition() {
            return Some(state);
        }
        let registry = self.scoped_view_transitions.as_deref()?;
        Some(&registry.active[registry.index_of(owner)?].1)
    }

    pub(crate) fn active_scoped_view_transition_mut(&mut self, owner: u32, id: u32) -> Option<&mut ViewTransitionState> {
        let registry = self.scoped_view_transitions.as_deref_mut()?;
        let index = registry.index_of(owner)?;
        let state = &mut registry.active[index].1;
        (state.id == id).then_some(state)
    }

    /// Skip only the transition with the given owner and ID. An older
    /// callback can settle after a new transition has replaced its state.
    pub fn skip_element_view_transition(&mut self, owner: u32, id: u32, reason: &'static str) -> Option<VtEnd> {
        if self.clear_element_view_transition(owner, id, true).is_some() {
            return Some(VtEnd::Skipped(id, reason));
        }
        if self.root_element_id() == Some(owner) && self.active_view_transition()?.id == id {
            return self.skip_view_transition(reason);
        }
        None
    }

    fn clear_element_view_transition(&mut self, owner: u32, id: u32, cancel_effects: bool) -> Option<()> {
        let registry = self.scoped_view_transitions.as_deref_mut()?;
        let index = registry.index_of(owner)?;
        if registry.active[index].1.id != id { return None; }
        let (state, targets) = registry.remove(index);
        if registry.active.is_empty() { self.scoped_view_transitions = None; }
        self.update_element_view_transition_containment(owner, false, None);
        if let Some(targets) = targets { self.clear_scoped_view_transition_animations(owner, &state, targets, cancel_effects); }
        Some(())
    }

    /// Recheck the scoped principal box after the update callback settled.
    pub fn revalidate_element_view_transition(&mut self, owner: u32, id: u32) -> Option<VtEnd> {
        let registry = self.scoped_view_transitions.as_deref()?;
        let (_, state) = &registry.active[registry.index_of(owner)?];
        if state.id != id { return None; }
        self.flush_standalone_computed_style();
        if self.root_element_id() != Some(owner)
            && let Some(root) = self.scoped_view_transition_root(owner)
        {
            if root.has_scoped_view_transition_intrinsic_hold() {
                self.update_element_view_transition_containment(owner, true, None);
            }
            return None;
        }
        self.skip_element_view_transition(owner, id, "InvalidStateError")
    }

    /// The document element that matches `:active-view-transition`.
    pub(crate) fn active_view_transition_root_id(&self) -> u32 {
        self.active_view_transition()
            .and_then(|_| self.root_element_id())
            .unwrap_or(0)
    }

    pub(crate) fn active_view_transition_selector_state(&self) -> crate::css::view_transition::ViewTransitionSelectorState {
        let types = self.active_view_transition().map_or(&[][..], |transition| transition.types.as_slice());
        crate::css::view_transition::ViewTransitionSelectorState::new(
            self.active_view_transition_root_id(), types).with_scoped(self.scoped_view_transition_types())
    }

    pub(crate) fn scoped_view_transition_types(&self) -> impl Iterator<Item = (u32, &[String])> {
        self.scoped_view_transitions.iter().flat_map(|registry| &registry.active)
            .map(|(owner, state)| (*owner, state.types.as_slice()))
    }

    /// Pending scoped owners whose update callback is holding their old paint.
    pub(crate) fn scoped_view_transition_held_images(&self) -> impl Iterator<Item = (u32, u32, &VtImage)> {
        self.scoped_view_transitions.iter().flat_map(|registry| &registry.active)
            .filter_map(|(owner, state)| {
                if matches!(state.phase, VtPhase::UpdateCallbackCalled | VtPhase::NewStateCaptured) {
                    state.suppressed_frame.as_ref().map(|image| (*owner, state.id, image))
                } else {
                    None
                }
            })
    }

    /// Publish a completed layer for the exact prepared owner. The old
    /// held image stays visible until the layer and its new images exist.
    pub(crate) fn install_element_view_transition_layer(&mut self, owner: u32, id: u32,
        captures: Vec<CapturedElement>, layer: ScopedOverlayCommands, scope_size: (f32, f32)) -> bool {
        let Some(registry) = self.scoped_view_transitions.as_deref_mut() else { return false };
        let Some(index) = registry.index_of(owner) else { return false };
        let state = &mut registry.active[index].1;
        if state.id != id || state.phase != VtPhase::NewStateCaptured { return false; }
        let Some(targets) = crate::css::view_transition::ScopedPseudoTargets::reserve(state.pseudo_names.len())
            else { return false };
        state.named = captures;
        state.phase = VtPhase::Animating;
        state.start = Some(now());
        state.suppressed_frame = None;
        registry.layers.push(ScopedViewTransitionLayer {
            id, commands: Arc::new(layer), targets, sampled_effects: false, geometry_pending: false,
            incoming_images_pending: false, scope_size,
        });
        true
    }

    pub(crate) fn scoped_view_transition_targets(&self, owner: u32, id: u32)
        -> Option<crate::css::view_transition::ScopedPseudoTargets>
    {
        let registry = self.scoped_view_transitions.as_deref()?;
        let (_, state) = &registry.active[registry.index_of(owner)?];
        if state.id != id { return None; }
        registry.layers.iter().find(|layer| layer.id == id).map(|layer| layer.targets)
    }

    pub(crate) fn scoped_view_transition_pseudo_id(&self, owner: u32, id: u32, slot: Option<usize>,
        kind: crate::css::view_transition::VtPseudo) -> Option<u32> {
        let target = self.scoped_view_transition_targets(owner, id)?.target(slot, kind)?;
        self.scoped_view_transition_pseudo_target(target).map(|_| target)
    }

    pub(crate) fn scoped_view_transition_pseudo_target(&self, id: u32) -> Option<
        (u32, &ViewTransitionState, Option<usize>, crate::css::view_transition::VtPseudo)> {
        use crate::css::view_transition::VtPseudo;
        let registry = self.scoped_view_transitions.as_deref()?;
        let layer = registry.layers.iter().find(|layer| layer.targets.contains(id))?;
        let (slot, kind) = layer.targets.decode(id)?;
        let (owner, state) = registry.active.iter().find(|(_, state)| state.id == layer.id)?;
        if let Some(slot) = slot {
            let name = state.pseudo_names.get(slot)?;
            let (index, capture) = state.named.iter().enumerate().find(|(_, capture)| &capture.name == name)?;
            let exists = match kind {
                VtPseudo::Root | VtPseudo::Group | VtPseudo::ImagePair => true,
                VtPseudo::Old => capture.old_image.is_some(),
                VtPseudo::New => capture.new_image.is_some(),
                VtPseudo::GroupChildren => state.named.iter().any(|child| child.group_parent == Some(index)),
            };
            if !exists { return None; }
        }
        Some((*owner, state, slot, kind))
    }

    pub(crate) fn scoped_view_transition_layers(&self) -> impl Iterator<Item =
        (u32, &ViewTransitionState, &Arc<ScopedOverlayCommands>)> {
        self.scoped_view_transitions.iter().flat_map(|registry| {
            registry.active.iter().filter_map(|(owner, state)| {
                registry.layers.iter().find(|layer| layer.id == state.id)
                    .map(|layer| (*owner, state, &layer.commands))
            })
        })
    }

    /// Whether to record another layer, and whether it needs fresh incoming pixels.
    pub(crate) fn scoped_view_transition_frame_sample(&self, id: u32) -> Option<(bool, bool)> {
        let layer = self.scoped_view_transitions.as_deref()?.layers.iter().find(|layer| layer.id == id)?;
        let has_effects = self.active_animations.iter().chain(&self.finished_animations)
            .any(|effect| layer.targets.contains(effect.element_id) && !effect.is_idle());
        (has_effects || layer.sampled_effects || layer.geometry_pending || layer.incoming_images_pending)
            .then_some((has_effects, layer.incoming_images_pending))
    }

    pub(crate) fn scoped_view_transition_frames_pending(&self) -> bool {
        self.scoped_view_transitions.as_deref().is_some_and(|registry|
            registry.layers.iter().any(|layer| layer.geometry_pending || layer.incoming_images_pending))
    }

    pub(crate) fn replace_scoped_view_transition_frame(&mut self, owner: u32, id: u32,
        commands: ScopedOverlayCommands, sampled_effects: bool,
        captures: Option<Vec<CapturedElement>>) {
        let Some(registry) = self.scoped_view_transitions.as_deref_mut() else { return };
        let Some(index) = registry.index_of(owner) else { return };
        let state = &mut registry.active[index].1;
        if state.id != id { return; }
        if let Some(layer) = registry.layers.iter_mut().find(|layer| layer.id == id) {
            if let Some(captures) = captures { state.named = captures; }
            layer.commands = Arc::new(commands);
            layer.sampled_effects = sampled_effects;
            layer.geometry_pending = false;
            layer.incoming_images_pending = false;
        }
    }

    /// The ids that are "captured in a view transition", which paint
    /// nowhere but in their pseudo-elements while it animates.
    pub(crate) fn view_transition_painting_skips(&self) -> Vec<CaptureSubject> {
        let Some(vt) = self.view_transition.as_deref() else { return Vec::new() };
        if vt.phase != VtPhase::Animating { return Vec::new(); }
        vt.named.iter().filter_map(CapturedElement::new_subject).collect()
    }

    pub(crate) fn view_transition_tree_scope(&self, owner: Option<u32>) -> u32 {
        owner.and_then(|id| self.shadow_root_host(self.arena_root_of(id))).unwrap_or(0)
    }

    /// Resolves a name declared in the transition owner's CSS tree scope.
    /// Auto uses an ID when the element also belongs to that DOM tree.
    fn view_transition_capture_name(&self, subject: CaptureSubject, node: &WebCore,
        style: &crate::types::ComputedStyle, transition_id: Option<u32>, tree_scope: u32) -> Option<CaptureName> {
        if crate::css::tree_scope::of(style, crate::css::tree_scope::VIEW_TRANSITION_NAME) != tree_scope {
            return None;
        }
        let name = style.view_transition_name.trim();
        match name {
            "" | "none" => None,
            "auto" | "match-element" => {
                if name == "auto" && matches!(subject, CaptureSubject::Element(_))
                    && let Some(id) = node.attributes.get("id").filter(|id| !id.is_empty())
                {
                    let root = self.arena_root_of(node.node_id);
                    let same_tree = if tree_scope == 0 {
                        root == self.root.node_id
                    } else {
                        self.shadow_root_host(root) == Some(tree_scope)
                    };
                    if same_tree { return Some(CaptureName::AutoId(id.clone())); }
                }
                Some(CaptureName::Local { transition: transition_id?, subject })
            }
            _ => crate::css::view_transition::decode_ident(name).map(CaptureName::Authored),
        }
    }

    /// Elements with a view transition name in paint order, with their
    /// names, or the duplicated name (css-view-transitions-1 §7.3.1/2).
    pub(crate) fn view_transition_named_elements(&self) -> Result<Vec<DiscoveredCapture>, String> {
        self.discover_view_transition_captures(None, self.active_view_transition().map(|transition| transition.id))
    }

    /// An existing transition retains a participant already claimed during
    /// its old-state hold or its active incoming capture.
    pub(crate) fn scoped_capture_conflicts(&self, id: u32, found: &[DiscoveredCapture]) -> bool {
        let scoped = self.scoped_view_transitions.iter().flat_map(|registry|
            registry.active.iter().map(|(_, state)| state));
        self.active_view_transition().into_iter().chain(scoped)
            .filter(|state| state.id != id)
            .any(|state| state.named.iter().any(|capture| {
                let subject = match state.phase {
                    VtPhase::UpdateCallbackCalled => capture.old_subject,
                    VtPhase::NewStateCaptured | VtPhase::Animating => capture.new_subject(),
                    VtPhase::PendingCapture => None,
                };
                subject.is_some_and(|subject| found.iter().any(|candidate| candidate.subject == subject))
            }))
    }

    /// Collect the names independently for one transition's flat-tree subtree.
    pub(crate) fn discover_view_transition_captures(&self, scope: Option<u32>,
        transition_id: Option<u32>) -> Result<Vec<DiscoveredCapture>, String> {
        use crate::types::ViewTransitionGroupValue;
        fn walk(doc: &Document, node: &WebCore, transition_root: u32, transition_id: Option<u32>,
            tree_scope: u32, ancestors: &mut Vec<(usize, bool)>, out: &mut Vec<DiscoveredCapture>) {
            if node.is_element() && node.used_display() == crate::types::Display::None { return; }
            // A transition starting outside an authored or active boundary
            // discovers neither its name nor its flat-tree descendants.
            // The transition's own originating root remains visible.
            if node.is_element() && node.node_id != 0 && node.node_id != transition_root
                && (node.style.rare().view_transition_scope_all()
                    || doc.scoped_view_transitions.as_deref().is_some_and(|registry|
                        registry.index_of(node.node_id).is_some()))
            {
                return;
            }
            // Names use the transition root's declaration scope. A document
            // transition may still discover a part named by its own sheet.
            let mut participating = false;
            if node.is_element() && node.node_id != 0 {
                let backdrop = CaptureSubject::Backdrop(node.node_id);
                if let Some(style) = visible_backdrop_style(node)
                    && let Some(name) = doc.view_transition_capture_name(backdrop, node, style, transition_id, tree_scope) {
                    out.push(DiscoveredCapture { subject: backdrop, name, parent: None });
                }
                let element = CaptureSubject::Element(node.node_id);
                if !has_fragmented_snapshot_box(node)
                    && let Some(name) = doc.view_transition_capture_name(element, node, &node.style, transition_id, tree_scope) {
                    let group = node.style.rare().view_transition_values.as_deref()
                        .filter(|values| crate::css::tree_scope::decode(values.group_raw_scope) == tree_scope)
                        .map_or(&ViewTransitionGroupValue::Normal, |values| &values.group);
                    let nearest_container = || ancestors.iter().rfind(|(_, contains)| *contains);
                    let parent = match group {
                        ViewTransitionGroupValue::Normal | ViewTransitionGroupValue::Contain => nearest_container(),
                        ViewTransitionGroupValue::Nearest => ancestors.last(),
                        // The sizing reftests use `none` to leave the ancestor group.
                        ViewTransitionGroupValue::Named(name) if name.eq_ignore_ascii_case("none") => None,
                        ViewTransitionGroupValue::Named(name) => ancestors.iter().rfind(|(index, _)|
                            matches!(&out[*index].name, CaptureName::Authored(ancestor) if ancestor == name))
                            .or_else(nearest_container),
                    }.map(|(index, _)| out[*index].name.clone());
                    ancestors.push((out.len(), !matches!(group, ViewTransitionGroupValue::Normal)));
                    out.push(DiscoveredCapture { subject: element, name, parent });
                    participating = true;
                }
            }
            // Capture the box itself, but exclude any named descendants
            // whose flat-tree ancestor skips its contents (§7.3.1/7.3.2).
            if !node.skips_contents() {
                // The flat tree: shadow trees and slotted children paint where
                // they are rendered (`::part()` names, WPT `shadow-part-with-name`).
                for child in node.rendered_children() {
                    walk(doc, child, transition_root, transition_id, tree_scope, ancestors, out);
                }
            }
            if participating { ancestors.pop(); }
        }
        let (subtree, transition_root) = match scope {
            Some(id) => (self.scoped_view_transition_root(id).ok_or_else(|| "InvalidStateError".to_owned())?, id),
            None => (&self.root, self.root_element_id().unwrap_or(0)),
        };
        let mut found = Vec::new();
        let tree_scope = self.view_transition_tree_scope(scope);
        walk(self, subtree, transition_root, transition_id, tree_scope, &mut Vec::new(), &mut found);
        // css-view-transitions-1 §7.3.1: paint order. Tree order stands in
        // for it, except that a later stacking context with a higher
        // `z-index` paints later.
        found.sort_by_key(|capture| {
            let id = match capture.subject { CaptureSubject::Element(id) | CaptureSubject::Backdrop(id) => id };
            self.find_webcore(id).map_or((false, 0), |node| {
                if node.rendered_in_top_layer() {
                    (true, i32::from(node.style.effects.top_layer_order))
                } else {
                    (false, if node.style.box_.z_index_is_auto { 0 } else { node.style.box_.z_index })
                }
            })
        });
        let mut seen = std::collections::HashSet::new();
        for capture in &found {
            if !seen.insert(&capture.name) { return Err(capture.name.css_name()); }
        }
        Ok(found)
    }

    /// The bitmap source border box: an ordinary inline's fragment bounds or
    /// the laid-out border box. The group applies the transform separately
    /// (css-view-transitions-1 §7.3.1, §7.4).
    pub(crate) fn view_transition_border_box(&self, id: u32) -> Option<Rect> {
        let node = self.layout_box_node(id)?;
        if uses_inline_snapshot_fragments(node) {
            return node.layout.box_fragments.iter().copied().enumerate()
                .map(|(index, rect)| Self::inline_client_fragment_border_rect(node, rect, index, None))
                .reduce(|a, b| {
                    let (left, top) = (a.x.min(b.x), a.y.min(b.y));
                    Rect::new(left, top, a.right().max(b.right()) - left, a.bottom().max(b.bottom()) - top)
                });
        }
        if node.used_display() == Display::Inline
            && let Some(rect) = self.get_bounding_client_rect(id).filter(|rect| rect.w > 0.0 || rect.h > 0.0) {
            return Some(Rect::new(rect.x + self.scroll_x, rect.y + self.scroll_y, rect.w, rect.h));
        }
        Some(node.layout.border_rect)
    }

    /// The captured geometry and characteristics of element `id`, or of the
    /// snapshot containing block for the root element.
    fn view_transition_geometry(&self, id: u32, scope: Option<u32>) -> Option<VtGeometry> {
        let node = self.layout_box_node(id)?;
        let value = |property: &str| self.computed_style_property_current(id, property);
        let (width, height, transform, projection) = if id == self.root.node_id || self.root_element_id() == Some(id) {
            (self.viewport_w, self.viewport_h, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], None)
        } else if let Some(owner) = scope {
            use crate::renderer::transform_3d::{affine_homography, homography_affine, multiply_3x3};
            let rect = if node.used_display() == Display::Inline && !uses_inline_snapshot_fragments(node) {
                node.layout.border_rect
            } else {
                self.view_transition_border_box(id).unwrap_or(node.layout.border_rect)
            };
            let local = self.scoped_view_transition_projection(id, owner)?;
            let projection = multiply_3x3(&local, &affine_homography([1.0, 0.0, 0.0, 1.0, rect.x, rect.y]));
            if !projection.iter().all(|value| value.is_finite()) { return None; }
            let affine = homography_affine(&projection);
            (rect.w, rect.h, affine.unwrap_or([1.0, 0.0, 0.0, 1.0, projection[2], projection[5]]),
                affine.is_none().then_some(projection))
        } else {
            use crate::renderer::transform_3d::{affine_homography, homography_affine, multiply_3x3};
            let rect = self.view_transition_border_box(id).unwrap_or(node.layout.border_rect);
            // A normal inline does not apply its own transform, but its
            // ancestor transform still maps the source bounds to the group.
            // Only the legacy CSSOM fallback already includes that mapping.
            let client_space = node.used_display() == Display::Inline && !uses_inline_snapshot_fragments(node);
            let to_client = if client_space {
                tiny_skia::Transform::from_translate(-self.scroll_x, -self.scroll_y)
            } else {
                self.client_rect_transform(id)
                    .unwrap_or_else(|| tiny_skia::Transform::from_translate(-self.scroll_x, -self.scroll_y))
            };
            let local = to_client.pre_translate(rect.x, rect.y);
            let projection = if client_space { None } else { self.client_rect_projection(id) }
                .map(|plane| multiply_3x3(&plane, &affine_homography([1.0, 0.0, 0.0, 1.0, rect.x, rect.y])))
                .filter(|plane| plane.iter().all(|value| value.is_finite()));
            let projected_affine = projection.as_ref().and_then(homography_affine);
            let transform = projected_affine.unwrap_or([local.sx, local.ky, local.kx, local.sy, local.tx, local.ty]);
            (rect.w, rect.h, transform, projection.filter(|_| projected_affine.is_none()))
        };
        Some(VtGeometry {
            width, height, transform, projection,
            writing_mode: value("writing-mode"), direction: value("direction"),
            text_orientation: value("text-orientation"), mix_blend_mode: value("mix-blend-mode"),
            backdrop_filter: value("backdrop-filter"), color_scheme: value("color-scheme"),
            border_widths: [node.layout.resolved_border_top, node.layout.resolved_border_right,
                node.layout.resolved_border_bottom, node.layout.resolved_border_left],
            border_shape: {
                use crate::types::CssLength;
                let border = &node.style.border;
                let radii = [&border.border_top_left_radius, &border.border_top_right_radius,
                    &border.border_bottom_right_radius, &border.border_bottom_left_radius,
                    &border.border_top_left_radius_y, &border.border_top_right_radius_y,
                    &border.border_bottom_right_radius_y, &border.border_bottom_left_radius_y];
                let corners = node.style.corner_shapes();
                (corners.is_some() || radii.iter().any(|radius| **radius != CssLength::Px(0.0)))
                    .then(|| Box::new(VtBorderShape { radii: VT_BORDER_RADII.map(value),
                        corners: corners.unwrap_or([crate::css::corner_shape::ROUND; 4]) }))
            },
        })
    }

    pub(crate) fn view_transition_backdrop_box(&self, owner: u32) -> Option<WebCore> {
        let node = self.find_webcore(owner)?;
        visible_backdrop_style(node)?;
        crate::renderer::display_list_builder::backdrop_box(
            node, (self.viewport_w, self.viewport_h), self.root_font_px())
    }

    pub(crate) fn view_transition_capture_classes(&self, subject: CaptureSubject, tree_scope: u32) -> Vec<String> {
        let style = match subject {
            CaptureSubject::Element(id) => self.find_webcore(id).map(|node| node.style.as_ref()),
            CaptureSubject::Backdrop(owner) => self.find_webcore(owner).and_then(visible_backdrop_style),
        };
        style.map_or_else(Vec::new, |style| capture_style_classes(style, tree_scope))
    }

    pub(crate) fn view_transition_capture_geometry(&self, subject: CaptureSubject) -> Option<VtGeometry> {
        self.view_transition_capture_geometry_in_scope(subject, None)
    }

    pub(crate) fn view_transition_capture_geometry_in_scope(&self, subject: CaptureSubject, scope: Option<u32>) -> Option<VtGeometry> {
        let owner = match subject {
            CaptureSubject::Element(id) => return self.view_transition_geometry(id, scope),
            CaptureSubject::Backdrop(owner) => owner,
        };
        use crate::renderer::transform_3d as t3d;
        let backdrop = self.view_transition_backdrop_box(owner)?;
        let style = backdrop.style.as_ref();
        let root_font_px = self.root_font_px();
        let ctx = crate::types::TransformCtx {
            font_px: style.font_size_px(root_font_px, root_font_px),
            root_font_px, viewport_w: self.viewport_w, viewport_h: self.viewport_h,
        };
        let rect = backdrop.layout.border_rect;
        let local = t3d::local_matrix4(&backdrop, style, &rect, &ctx);
        let plane = t3d::plane_homography(&local);
        let (sx, sy) = if backdrop.is_viewport_fixed() { (0.0, 0.0) } else { (self.scroll_x, self.scroll_y) };
        let projection = t3d::multiply_3x3(
            &t3d::affine_homography([1.0, 0.0, 0.0, 1.0, -sx, -sy]),
            &t3d::multiply_3x3(&plane, &t3d::affine_homography([1.0, 0.0, 0.0, 1.0, rect.x, rect.y])),
        );
        let projection = if let Some(scope) = scope {
            t3d::multiply_3x3(&self.viewport_to_view_transition_scope(scope)?, &projection)
        } else {
            projection
        };
        let affine = t3d::homography_affine(&projection);
        let value = |name| self.computed_style_property_with_style(owner, name, style);
        Some(VtGeometry {
            width: rect.w, height: rect.h,
            transform: affine.unwrap_or([1.0, 0.0, 0.0, 1.0, rect.x - sx, rect.y - sy]),
            projection: affine.is_none().then_some(projection),
            writing_mode: value("writing-mode"), direction: value("direction"),
            text_orientation: value("text-orientation"), mix_blend_mode: value("mix-blend-mode"),
            backdrop_filter: value("backdrop-filter"), color_scheme: value("color-scheme"),
            border_widths: [0.0; 4],
            border_shape: None,
        })
    }

    /// The document element's node id.
    pub(crate) fn root_element_id(&self) -> Option<u32> {
        if self.root.is_element() && self.root.node_id != 0 { return Some(self.root.node_id); }
        self.root.children.iter().find(|child| child.is_element()).map(|child| child.node_id)
    }

    /// Locate an eligible Element transition owner in the rendered flat tree.
    pub(crate) fn scoped_view_transition_root(&self, id: u32) -> Option<&WebCore> {
        if id == 0 { return None; }
        let mut pending = vec![&self.root];
        while let Some(node) = pending.pop() {
            if node.used_display() == Display::None { continue; }
            if node.node_id == id {
                return (node.is_element() && node.layout_containment_applies()).then_some(node);
            }
            if !node.skips_contents() {
                pending.extend(node.rendered_children().iter().rev());
            }
        }
        None
    }

    /// "Activate view transition" (css-view-transitions-1 §7.2) after the
    /// update callback settled: capture the new state, then animate.
    pub fn activate_view_transition(&mut self) -> Option<VtEnd> {
        let vt = self.view_transition.as_deref()?;
        if vt.phase != VtPhase::UpdateCallbackCalled { return None; }
        let id = vt.id;
        if vt.initial_size != (self.viewport_w, self.viewport_h) {
            return self.skip_view_transition("InvalidStateError");
        }
        let found = match self.view_transition_named_elements() {
            Ok(found) => found,
            Err(_) => return self.skip_view_transition("InvalidStateError"),
        };
        let root = self.root_element_id();
        let geometries: Vec<_> = found.iter().map(|capture| (self.view_transition_capture_geometry(capture.subject),
            self.view_transition_capture_classes(capture.subject, 0))).collect();
        let vt = self.view_transition.as_deref_mut()?;
        vt.record_new_view_transition_state(found, geometries);
        vt.root_new = vt.named.iter().any(|capture| capture.new_element.is_some() && capture.new_element == root);
        vt.phase = VtPhase::Animating;
        vt.start = Some(now());
        let captured: Vec<u32> = vt.named.iter().filter_map(|capture| capture.new_element).collect();
        for element in captured {
            if let Some(node) = self.find_webcore_mut(element) { node.set_captured_in_view_transition(true); }
        }
        let vt = self.view_transition.as_deref_mut()?;
        debug_assert_eq!(vt.id, id);
        // §7.3.3 "setup transition pseudo-elements": their CSS animations
        // start now, as engine animations (`css::view_transition::pseudo_animations`).
        self.sync_animations(now());
        None
    }

    /// Records the matching scoped transition's new participants after the
    /// update callback and after releasing its held intrinsic measurement.
    pub fn capture_element_view_transition_new(&mut self, owner: u32, id: u32,
        engine: &mut crate::layout::LayoutEngine) -> Option<VtEnd> {
        if !self.active_element_view_transition(owner)
            .is_some_and(|state| state.id == id && state.phase == VtPhase::UpdateCallbackCalled) {
            return None;
        }
        self.update_computed_style(engine);
        if self.root_element_id() == Some(owner) {
            return self.activate_view_transition();
        }
        if let Some(ended) = self.revalidate_element_view_transition(owner, id) {
            return Some(ended);
        }
        self.update_computed_style(engine);
        let found = match self.discover_view_transition_captures(Some(owner), Some(id)) {
            Ok(found) if !self.scoped_capture_conflicts(id, &found) => found,
            _ => return self.skip_element_view_transition(owner, id, "InvalidStateError"),
        };
        let tree_scope = self.view_transition_tree_scope(Some(owner));
        let geometries = found.iter().map(|capture| (self.view_transition_capture_geometry_in_scope(capture.subject, Some(owner)),
            self.view_transition_capture_classes(capture.subject, tree_scope))).collect();
        let state = self.active_scoped_view_transition_mut(owner, id)?;
        state.record_new_view_transition_state(found, geometries);
        state.phase = VtPhase::NewStateCaptured;
        None
    }

    /// "Handle transition frame" (css-view-transitions-1 §7.5), at each
    /// rendering opportunity while the transition animates: it finishes
    /// once no animation on its pseudo-elements runs or is paused.
    pub fn view_transition_frame(&mut self) -> Option<VtEnd> {
        let vt = self.view_transition.as_deref()?;
        if vt.phase != VtPhase::Animating { return None; }
        let id = vt.id;
        let active = vt.lifetime_holds > 0
            || crate::css::view_transition::has_running_or_paused_animation(self, now());
        if !active {
            self.clear_view_transition();
            return Some(VtEnd::Finished(id));
        }
        self.update_view_transition_geometry()
    }

    /// Progress the scoped owner's lifetime using the current layout and
    /// animation clock. Other owners' effects and holds are independent.
    pub fn element_view_transition_frame(&mut self, owner: u32, id: u32) -> Option<VtEnd> {
        let state = self.active_element_view_transition(owner)?;
        if state.id != id || state.phase != VtPhase::Animating { return None; }
        if self.root_element_id() == Some(owner) { return self.view_transition_frame(); }
        let Some(root) = self.scoped_view_transition_root(owner) else {
            return self.skip_element_view_transition(owner, id, "InvalidStateError");
        };
        if state.lifetime_holds > 0
            || crate::css::view_transition::has_running_or_paused_scoped_animation(self, owner, id, now())
        {
            let size = crate::renderer::view_transition::scoped_layer_size(root);
            return self.update_element_view_transition_geometry(owner, id, size);
        }
        self.clear_element_view_transition(owner, id, false)?;
        Some(VtEnd::Finished(id))
    }

    fn update_element_view_transition_geometry(&mut self, owner: u32, id: u32, size: (f32, f32)) -> Option<VtEnd> {
        let state = self.active_element_view_transition(owner)?;
        let mut updates = Vec::new();
        let mut has_incoming = false;
        for (index, capture) in state.named.iter().enumerate() {
            let Some(subject) = capture.new_subject() else { continue };
            has_incoming = true;
            if let CaptureSubject::Element(element) = subject
                && !self.capture_still_rendered(owner, element)
            {
                return self.skip_element_view_transition(owner, id, "InvalidStateError");
            }
            let Some(geometry) = self.view_transition_capture_geometry_in_scope(subject, Some(owner)) else {
                return self.skip_element_view_transition(owner, id, "InvalidStateError");
            };
            if capture.new.as_ref() != Some(&geometry) {
                updates.push((index, geometry));
            }
        }
        let registry = self.scoped_view_transitions.as_deref_mut()?;
        let layer = registry.layers.iter_mut().find(|layer| layer.id == id)?;
        layer.geometry_pending |= layer.scope_size != size || !updates.is_empty();
        layer.incoming_images_pending |= has_incoming;
        layer.scope_size = size;
        let state = self.active_scoped_view_transition_mut(owner, id)?;
        for (index, geometry) in updates {
            state.named[index].new = Some(geometry);
        }
        None
    }

    pub(crate) fn capture_still_rendered(&self, owner: u32, element: u32) -> bool {
        let Some(node) = self.layout_box_node(element) else { return false };
        if !self.is_connected(element) || matches!(node.used_display(), Display::None | Display::Contents)
            || has_fragmented_snapshot_box(node)
        {
            return false;
        }
        if element == owner { return true; }
        let mut ancestor = self.scroll_into_view_parent_id(element);
        while ancestor != 0 {
            let Some(node) = self.layout_box_node(ancestor) else { return false };
            if node.used_display() == Display::None || node.skips_contents() || node.has_css_replacement_image() {
                return false;
            }
            if ancestor == owner { return true; }
            ancestor = self.scroll_into_view_parent_id(ancestor);
        }
        false
    }

    /// Document rendering is suppressed between old-state capture and
    /// activation or skip. A scoped transition only suppresses its subtree.
    pub(crate) fn rendering_suppressed_for_view_transition(&self) -> bool {
        self.active_view_transition().is_some_and(|transition| {
            transition.phase == VtPhase::UpdateCallbackCalled
        })
    }

    /// Pointer hits target the document element during rendering suppression
    /// (css-view-transitions-1 §7.1.1).
    pub(crate) fn render_suppressed_pointer_target(&self) -> Option<u32> {
        if self.rendering_suppressed_for_view_transition() {
            self.root_element_id()
        } else {
            None
        }
    }

    /// Retarget pointer hits during rendering suppression and hits on the
    /// animating pseudo-element tree (css-view-transitions-1 §4.2 and §7.1.1).
    pub(crate) fn view_transition_hit(&self, point: (f32, f32), button: u8) -> Option<u32> {
        let vt = self.view_transition.as_deref()?;
        let (x, y) = (point.0 - self.scroll_x, point.1 - self.scroll_y);
        if !(0.0..self.viewport_w).contains(&x) || !(0.0..self.viewport_h).contains(&y) {
            return None;
        }
        if let Some(root) = self.render_suppressed_pointer_target() { return Some(root); }
        if vt.phase != VtPhase::Animating { return None; }
        let tree = crate::css::view_transition::pseudo_tree(self, now())?;
        if crate::renderer::view_transition::hits_pseudo_layer(self, &tree, &vt.named, (x, y), button) {
            self.root_element_id()
        } else {
            None
        }
    }

    /// Apply the queued page-visibility steps after visibilitychange delivery.
    pub fn process_view_transition_visibility_change(&mut self) -> Option<VtEnd> {
        if self.document_hidden() { self.skip_view_transition("InvalidStateError") } else { None }
    }

    /// "Skip the view transition" of the active transition with `reason`.
    pub fn skip_view_transition(&mut self, reason: &'static str) -> Option<VtEnd> {
        let id = self.view_transition.as_ref()?.id;
        self.clear_view_transition();
        Some(VtEnd::Skipped(id, reason))
    }

    /// "Clear view transition": the pseudo tree goes, captured elements
    /// paint in place again.
    pub fn clear_view_transition(&mut self) {
        // The renderer rebuilds its display list on any frame that follows
        // an active transition (`Renderer::view_transition_painted`).
        let captured: Vec<u32> = self.view_transition.as_deref()
            .map(|vt| vt.named.iter().filter_map(|capture| capture.new_element).collect()).unwrap_or_default();
        for element in captured {
            if let Some(node) = self.find_webcore_mut(element) { node.set_captured_in_view_transition(false); }
        }
        #[cfg(debug_assertions)]
        {
            fn any_captured(node: &WebCore) -> bool {
                node.captured_in_view_transition() || node.children.iter().any(any_captured)
                    || node.shadow_root.as_ref().is_some_and(|shadow| shadow.children.iter().any(any_captured))
            }
            debug_assert!(!any_captured(&self.root), "a node remains captured after the transition");
        }
        if self.view_transition.take().is_some() { self.style_dirty = true; }
        // The old numeric slots are gone. Persisted scripted effects keep
        // their playback state but release that instance of the pseudo.
        let retain = |state: &mut crate::types::AnimState| {
            !crate::dom::events::is_document_view_transition_pseudo(state.element_id)
                || state.release_transition_target()
        };
        self.active_animations.retain_mut(retain);
        self.finished_animations.retain_mut(retain);
    }

    /// The new elements' geometry, refreshed each frame ("update
    /// pseudo-element styles"); a new element that stopped rendering skips
    /// the transition.
    pub(crate) fn update_view_transition_geometry(&mut self) -> Option<VtEnd> {
        let vt = self.view_transition.as_deref()?;
        if vt.phase != VtPhase::Animating { return None; }
        if vt.initial_size != (self.viewport_w, self.viewport_h) {
            return self.skip_view_transition("InvalidStateError");
        }
        let root = self.root_element_id().unwrap_or(self.root.node_id);
        let mut geometries = Vec::with_capacity(vt.named.len());
        for capture in &vt.named {
            let Some(subject) = capture.new_subject() else {
                geometries.push(None);
                continue;
            };
            if let CaptureSubject::Element(element) = subject
                && !self.capture_still_rendered(root, element)
            {
                return self.skip_view_transition("InvalidStateError");
            }
            let Some(geometry) = self.view_transition_capture_geometry(subject) else {
                return self.skip_view_transition("InvalidStateError");
            };
            geometries.push(Some(geometry));
        }
        let vt = self.view_transition.as_deref_mut()?;
        for (capture, geometry) in vt.named.iter_mut().zip(geometries) {
            if geometry.is_some() { capture.new = geometry; }
        }
        None
    }
}
