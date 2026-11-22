//! View transition capture and the view transition layer
//! (css-view-transitions-1 §4, §7.4 "capture the image").
//!
//! Captures render an element's subtree (or, for the document element, the
//! viewport) through the ordinary display list into a bitmap. While a
//! transition animates, captured elements paint nowhere in the document
//! (`skips_paint`, read by the display list builder) and the pseudo-element
//! tree paints last: a synthetic box tree styled by
//! `css::view_transition::pseudo_tree`, laid out at the snapshot containing
//! block and replayed over the frame.

use super::*;
use super::display_list::{DisplayList, PaintCmd};
use crate::dom::view_transition::{CaptureSubject, CapturedElement, DiscoveredCapture, VtEnd, VtGeometry, VtImage, VtPhase};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

thread_local! {
    /// Elements "captured in a view transition" that the display list
    /// being recorded must not paint.
    static SKIPS: RefCell<Vec<CaptureSubject>> = const { RefCell::new(Vec::new()) };
    /// The element being captured, which paints although captured.
    static CAPTURE_ROOT: Cell<Option<CaptureSubject>> = const { Cell::new(None) };
    /// The last frame painted a view transition: the next one rebuilds.
    static PAINTED: Cell<bool> = const { Cell::new(false) };
    /// `SKIPS` is not empty: the one read every box pays otherwise.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SCOPED_HELD_IMAGES: RefCell<Vec<(u32, VtImage)>> = const { RefCell::new(Vec::new()) };
    static SCOPED_OVERLAYS: RefCell<Vec<(u32, Arc<ScopedOverlayCommands>)>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct ScopedHeldPaint(Vec<(u32, VtImage)>);

impl ScopedHeldPaint {
    fn enter(doc: &Document, capture_owner: Option<u32>) -> Option<Self> {
        let images: Vec<_> = doc.scoped_view_transition_held_images()
            .filter(|(owner, _, _)| Some(*owner) != capture_owner)
            .map(|(owner, _, image)| (owner, image.clone()))
            .collect();
        SCOPED_HELD_IMAGES.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_empty() && images.is_empty() {
                None
            } else {
                Some(Self(std::mem::replace(&mut *slot, images)))
            }
        })
    }
}

impl Drop for ScopedHeldPaint {
    fn drop(&mut self) {
        SCOPED_HELD_IMAGES.with(|slot| *slot.borrow_mut() = std::mem::take(&mut self.0));
    }
}

pub(super) fn scoped_held_image(owner: u32) -> Option<VtImage> {
    SCOPED_HELD_IMAGES.with(|slot|
        slot.borrow().iter().find(|(id, _)| *id == owner).map(|(_, image)| image.clone()))
}

#[derive(Debug)]
pub(crate) struct ScopedOverlayCommands {
    pub(super) display_list: DisplayList,
    pub(super) projection_bounds: Option<crate::types::Rect>,
}

pub(super) struct ScopedOverlayPaint(Vec<(u32, Arc<ScopedOverlayCommands>)>);

impl ScopedOverlayPaint {
    fn enter(doc: &Document, excluded: Option<u32>) -> Option<Self> {
        let layers: Vec<_> = doc.scoped_view_transition_layers()
            .filter(|(owner, _, _)| Some(*owner) != excluded)
            .map(|(owner, _, layer)| (owner, Arc::clone(layer)))
            .collect();
        SCOPED_OVERLAYS.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_empty() && layers.is_empty() {
                None
            } else {
                Some(Self(std::mem::replace(&mut *slot, layers)))
            }
        })
    }
}

impl Drop for ScopedOverlayPaint {
    fn drop(&mut self) {
        SCOPED_OVERLAYS.with(|slot| *slot.borrow_mut() = std::mem::take(&mut self.0));
    }
}

pub(super) fn scoped_overlay(owner: u32) -> Option<Arc<ScopedOverlayCommands>> {
    SCOPED_OVERLAYS.with(|slot|
        slot.borrow().iter().find(|(id, _)| *id == owner).map(|(_, layer)| Arc::clone(layer)))
}

#[derive(Clone, Copy)]
enum CaptureKind { Viewport, Element, ScopedHold, ScopedOwnerOld }

/// Whether box `id` skips painting: it is captured in the active view
/// transition, and not the element being captured.
#[inline]
pub(crate) fn skips_paint(id: u32) -> bool {
    ACTIVE.with(Cell::get) && id != 0
        && SKIPS.with(|skips| skips.borrow().binary_search(&CaptureSubject::Element(id)).is_ok())
}

pub(crate) fn skips_backdrop(owner: u32) -> bool {
    CAPTURE_ROOT.with(Cell::get) == Some(CaptureSubject::Element(owner))
        || (ACTIVE.with(Cell::get)
            && SKIPS.with(|skips| skips.borrow().binary_search(&CaptureSubject::Backdrop(owner)).is_ok()))
}

/// Sets the skipped boxes (and the capture root) for its lifetime.
pub(crate) struct SkipScope {
    skips: Vec<CaptureSubject>,
    root: Option<CaptureSubject>,
}

impl SkipScope {
    fn enter(mut skips: Vec<CaptureSubject>, root: Option<CaptureSubject>) -> Self {
        skips.sort_unstable();
        ACTIVE.with(|active| active.set(!skips.is_empty()));
        let skips = SKIPS.with(|current| std::mem::replace(&mut *current.borrow_mut(), skips));
        let root = CAPTURE_ROOT.with(|current| current.replace(root));
        Self { skips, root }
    }
}

impl Drop for SkipScope {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.set(!self.skips.is_empty()));
        SKIPS.with(|current| *current.borrow_mut() = std::mem::take(&mut self.skips));
        CAPTURE_ROOT.with(|current| current.set(self.root));
    }
}

fn scoped_frame_ids(doc: &Document) -> impl Iterator<Item = (u32, bool)> {
    doc.scoped_view_transition_held_images().map(|(_, id, _)| (id, false))
        .chain(doc.scoped_view_transition_layers().map(|(_, state, _)| (state.id, true)))
}

fn animating(doc: &Document) -> bool {
    doc.view_transition.as_deref().is_some_and(|vt| vt.phase == VtPhase::Animating)
}

fn device(length: f32, scale: f32) -> u32 {
    ((length * scale).ceil().max(1.0) as u32).min(16_384)
}

/// The most pixels one view transition image may have (128 MiB of RGBA):
/// css-view-transitions-1 §7.4 lets the UA clip a captured image to an
/// implementation-defined area that keeps the part in the snapshot
/// containing block.
const MAX_CAPTURE_AREA: f32 = 32.0 * 1024.0 * 1024.0;

/// The pixels one capture pass (the old images, or one frame's new images)
/// may take in all: with the old and the new pass, 256 MiB per transition.
/// Past it each image is cut to its viewport-sized window (§7.4).
const CAPTURE_PASS_BUDGET: f32 = 32.0 * 1024.0 * 1024.0;

impl Renderer {
    pub(super) fn scoped_view_transition_frames_current(&self, doc: &Document) -> bool {
        !doc.scoped_view_transition_frames_pending()
            && self.cached_scoped_frame_ids.iter().copied().eq(scoped_frame_ids(doc))
    }

    /// The scope of one frame's document paint: a frame during or right
    /// after a transition rebuilds its display list, and captured elements
    /// other than the document element skip painting (the document element
    /// paints: that paint is its new image).
    pub(super) fn view_transition_frame_scope(&mut self, doc: &mut Document)
        -> (Option<SkipScope>, Option<ScopedHeldPaint>, Option<ScopedOverlayPaint>)
    {
        self.sample_scoped_view_transition_layers(doc);
        if !self.scoped_view_transition_frames_current(doc) {
            self.invalidate_display_list();
            self.cached_scoped_frame_ids.clear();
            self.cached_scoped_frame_ids.extend(scoped_frame_ids(doc));
        }
        let scoped = ScopedHeldPaint::enter(doc, None);
        let overlays = ScopedOverlayPaint::enter(doc, None);
        let active = animating(doc);
        if active || PAINTED.with(Cell::get) {
            self.invalidate_display_list();
        }
        PAINTED.with(|painted| painted.set(active));
        if !active && overlays.is_none() { return (None, scoped, overlays); }
        let root = doc.root_element_id().map(CaptureSubject::Element);
        let skips = doc.view_transition_painting_skips().into_iter().filter(|id| Some(*id) != root)
            .chain(doc.scoped_view_transition_layers().flat_map(|(_, state, _)|
                state.named.iter().filter(|capture| capture.new_image.is_some())
                    .filter_map(CapturedElement::new_subject)))
            .collect();
        (Some(SkipScope::enter(skips, None)), scoped, overlays)
    }

    /// "Capture the old state" (css-view-transitions-1 §7.3.1) of the
    /// pending transition, at its rendering opportunity. A duplicate name
    /// skips it.
    pub fn capture_view_transition_old(&mut self, doc: &mut Document) -> Option<VtEnd> {
        let vt = doc.view_transition.as_deref()?;
        if vt.phase != VtPhase::PendingCapture { return None; }
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (width, height) = (device(doc.viewport_w, scale), device(doc.viewport_h, scale));
        // Unlike a named image, the held viewport must cover the entire
        // snapshot containing block. Skip when its bitmap exceeds the image cap.
        if u64::from(width) * u64::from(height) > MAX_CAPTURE_AREA as u64 {
            return doc.skip_view_transition("InvalidStateError");
        }
        // The active root selector can change the names and geometry that
        // participate in old-state capture. Settle it before collecting them.
        doc.update_computed_style(self.layout_engine());
        let found = match doc.view_transition_named_elements() {
            Ok(found) => found,
            Err(_) => return doc.skip_view_transition("InvalidStateError"),
        };
        let root = doc.root_element_id().map(CaptureSubject::Element);
        let mut budget = CAPTURE_PASS_BUDGET;
        let named = self.capture_named_view_transition_old(doc, found, root, None, &mut budget);
        // The last frame, everything included, stays on screen until
        // activation.
        let suppressed_frame = root.and_then(|root| self.capture_view_transition_image(doc, root, &[], CaptureKind::Viewport, &mut budget));
        let size = (doc.viewport_w, doc.viewport_h);
        let vt = doc.view_transition.as_deref_mut()?;
        vt.suppressed_frame = suppressed_frame;
        vt.named = named;
        vt.initial_size = size;
        vt.phase = VtPhase::UpdateCallbackCalled;
        None
    }

    /// Captures the old state of the matching element-owned transition.
    pub fn capture_element_view_transition_old(&mut self, doc: &mut Document, owner: u32, id: u32) -> Option<VtEnd> {
        if !doc.active_element_view_transition(owner)
            .is_some_and(|state| state.id == id && state.phase == VtPhase::PendingCapture) {
            return None;
        }
        if doc.root_element_id() == Some(owner) {
            return self.capture_view_transition_old(doc);
        }

        doc.update_computed_style(self.layout_engine());
        let Some(root) = doc.scoped_view_transition_root(owner) else {
            return doc.skip_element_view_transition(owner, id, "InvalidStateError");
        };
        let size = (root.layout.border_rect.w, root.layout.border_rect.h);
        let content_size = root.size_containment_applies()
            .then_some((root.layout.content_rect.w, root.layout.content_rect.h));
        let found = match doc.discover_view_transition_captures(Some(owner), Some(id)) {
            Ok(found) if !doc.scoped_capture_conflicts(id, &found) => found,
            _ => return doc.skip_element_view_transition(owner, id, "InvalidStateError"),
        };
        let mut budget = CAPTURE_PASS_BUDGET;
        let named = self.capture_named_view_transition_old(doc, found, None, Some(owner), &mut budget);
        let suppressed_frame = self.capture_view_transition_image(doc, CaptureSubject::Element(owner), &[], CaptureKind::ScopedHold, &mut budget);
        let state = doc.active_scoped_view_transition_mut(owner, id)?;
        state.named = named;
        state.initial_size = size;
        state.suppressed_frame = suppressed_frame;
        state.phase = VtPhase::UpdateCallbackCalled;
        if content_size.is_some() {
            doc.update_element_view_transition_containment(owner, true, content_size);
        }
        None
    }

    /// Activate the matching element-owned transition after its update
    /// callback. The held frame stays until the new captures and the
    /// overlay can be installed together. A stale owner/ID leaves both
    /// transitions and retained paint alone.
    pub fn activate_element_view_transition(&mut self, doc: &mut Document, owner: u32, id: u32)
        -> Option<VtEnd>
    {
        let state = doc.active_element_view_transition(owner)?;
        if state.id != id { return None; }
        let phase = state.phase;
        if doc.root_element_id() == Some(owner) {
            if phase != VtPhase::UpdateCallbackCalled { return None; }
            let ended = doc.capture_element_view_transition_new(owner, id, self.layout_engine());
            self.invalidate_display_list();
            return ended;
        }
        match phase {
            VtPhase::UpdateCallbackCalled => doc.capture_element_view_transition_new(owner, id, self.layout_engine())
                .or_else(|| self.publish_element_view_transition_layer(doc, owner, id)),
            VtPhase::NewStateCaptured => self.publish_element_view_transition_layer(doc, owner, id),
            _ => None,
        }
    }

    /// Prepare the new images and local drawing commands before replacing
    /// the held frame for this scoped owner.
    pub(crate) fn publish_element_view_transition_layer(&mut self, doc: &mut Document, owner: u32, id: u32)
        -> Option<VtEnd>
    {
        let state = doc.active_element_view_transition(owner)?;
        if state.id != id || state.phase != VtPhase::NewStateCaptured { return None; }
        let Some(root) = doc.scoped_view_transition_root(owner) else {
            return doc.skip_element_view_transition(owner, id, "InvalidStateError");
        };
        let Some(tree) = crate::css::view_transition::scoped_pseudo_tree(doc, owner, id) else {
            return doc.skip_element_view_transition(owner, id, "InvalidStateError");
        };
        let mut captures = state.named.clone();
        if self.capture_scoped_view_transition_incoming(doc, owner, &mut captures).is_none() {
            return doc.skip_element_view_transition(owner, id, "InvalidStateError");
        }
        let size = scoped_layer_size(root);
        let layer = self.record_scoped_view_transition_layer(size, &tree, &captures);
        if !doc.install_element_view_transition_layer(owner, id, captures, layer, size) {
            return doc.skip_element_view_transition(owner, id, "InvalidStateError");
        }
        doc.sync_animations(crate::dom::view_transition::now());
        None
    }

    fn capture_scoped_view_transition_incoming(&mut self, doc: &Document, owner: u32,
        captures: &mut [CapturedElement]) -> Option<()> {
        let subjects: Vec<_> = captures.iter().filter_map(CapturedElement::new_subject).collect();
        let mut budget = CAPTURE_PASS_BUDGET;
        for capture in captures {
            let Some(subject) = capture.new_subject() else { continue };
            if let CaptureSubject::Element(element) = subject
                && !doc.capture_still_rendered(owner, element)
            {
                return None;
            }
            capture.new_image = Some(self.capture_view_transition_image(doc, subject, &subjects,
                CaptureKind::Element, &mut budget)?);
        }
        Some(())
    }

    fn sample_scoped_view_transition_layers(&mut self, doc: &mut Document) {
        let mut pending: Vec<_> = doc.scoped_view_transition_layers().filter_map(|(owner, state, _)| {
            let (has_effects, images_pending) = doc.scoped_view_transition_frame_sample(state.id)?;
            Some((owner, state.id, has_effects, images_pending))
        }).collect();
        if pending.is_empty() { return; }
        // A containing capture may paint another active scoped overlay. Give
        // each contained layer its new frame before capturing its ancestor.
        if pending.len() > 1 && pending.iter().any(|&(_, _, _, images_pending)| images_pending) {
            pending.sort_by_cached_key(|&(owner, ..)| {
                let mut depth = 0;
                let mut ancestor = doc.scroll_into_view_parent_id(owner);
                while ancestor != 0 {
                    depth += 1;
                    ancestor = doc.scroll_into_view_parent_id(ancestor);
                }
                std::cmp::Reverse(depth)
            });
        }
        let now = crate::dom::view_transition::now();
        let mut changed = false;
        for (owner, id, has_effects, images_pending) in pending {
            let Some(state) = doc.active_element_view_transition(owner).filter(|state| state.id == id) else { continue };
            let Some(root) = doc.scoped_view_transition_root(owner) else { continue };
            let Some(tree) = crate::css::view_transition::sampled_scoped_pseudo_tree(doc, owner, state, now) else { continue };
            let captures = if images_pending {
                let mut captures = state.named.clone();
                if self.capture_scoped_view_transition_incoming(doc, owner, &mut captures).is_none() {
                    // Keep the whole previous layer if this frame's capture fails.
                    continue;
                }
                Some(captures)
            } else {
                None
            };
            let commands = self.record_scoped_view_transition_layer(scoped_layer_size(root), &tree,
                captures.as_deref().unwrap_or(&state.named));
            doc.replace_scoped_view_transition_frame(owner, id, commands, has_effects, captures);
            changed = true;
        }
        if changed { self.invalidate_display_list(); }
    }

    fn record_scoped_view_transition_layer(&mut self, (width, height): (f32, f32),
        tree: &crate::css::view_transition::VtTree, captures: &[CapturedElement]) -> ScopedOverlayCommands {
        let local_tree = layout_pseudo_layer(self.layout_engine(), tree, captures, width, height);
        let projection_bounds = display_list_builder::projection_content_bounds(&local_tree);
        let mut layer = display_list_builder::build_display_list(&local_tree, width, height);
        // The scoped layer's fixed descendants stay in its own coordinates.
        for command in layer.commands.iter_mut().chain(&mut layer.fixed_commands) {
            match command {
                PaintCmd::BeginFixedPosition => *command = PaintCmd::PushTransform {
                    node_id: 0, transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
                PaintCmd::EndFixedPosition => *command = PaintCmd::PopTransform,
                _ => {}
            }
        }
        ScopedOverlayCommands { display_list: layer, projection_bounds }
    }

    fn capture_named_view_transition_old(&mut self, doc: &Document, found: Vec<DiscoveredCapture>,
        document_root: Option<CaptureSubject>, scope: Option<u32>, budget: &mut f32) -> Vec<CapturedElement> {
        let ids: Vec<CaptureSubject> = found.iter().map(|capture| capture.subject).collect();
        let tree_scope = doc.view_transition_tree_scope(scope);
        found.into_iter().map(|DiscoveredCapture { subject, name, parent }| {
            let kind = if document_root == Some(subject) {
                CaptureKind::Viewport
            } else if scope.map(CaptureSubject::Element) == Some(subject) {
                CaptureKind::ScopedOwnerOld
            } else {
                CaptureKind::Element
            };
            let old_image = self.capture_view_transition_image(doc, subject, &ids, kind, budget);
            let old = doc.view_transition_capture_geometry_in_scope(subject, scope);
            let classes = doc.view_transition_capture_classes(subject, tree_scope);
            CapturedElement { classes, old_image, old, old_group_name: parent,
                old_subject: Some(subject), ..name.into_capture() }
        }).collect()
    }

    /// "Capture the image" (§7.4) of element `id`: its subtree, without the
    /// other `captured` elements, from its border box origin; the document
    /// element's is the viewport.
    /// `budget` is what is left of the pass's [`CAPTURE_PASS_BUDGET`]; the
    /// image takes its pixels from it.
    fn capture_view_transition_image(&mut self, doc: &Document, id: CaptureSubject, captured: &[CaptureSubject],
        kind: CaptureKind, budget: &mut f32) -> Option<VtImage> {
        let root = matches!(kind, CaptureKind::Viewport);
        let keeps_transform = matches!(kind, CaptureKind::ScopedHold);
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let geometry = if root || keeps_transform { None } else { doc.view_transition_capture_geometry(id) };
        let excluded = match id { CaptureSubject::Element(owner) if !root => Some(owner), _ => None };
        let _held_paint = ScopedHeldPaint::enter(doc, excluded);
        let _overlays = ScopedOverlayPaint::enter(doc, excluded);
        // The captured element's own transform is moved to its group. Raster
        // the image at the group's effective scale so text and other sharp
        // edges do not get enlarged from a frame-resolution snapshot (CSS
        // View Transitions 1 §7.4). Rotations preserve resolution; for a
        // non-uniform transform, use the largest singular value because the
        // capture backing store has one pixel density for both axes.
        let [capture_scale_x, capture_scale_y] = if root { [scale, scale] } else {
            let [a, b, c, d, _, _] = geometry.as_ref()
                .map(|geometry| geometry.transform).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            let trace = a * a + b * b + c * c + d * d;
            let determinant = a * d - b * c;
            let discriminant = (trace * trace - 4.0 * determinant * determinant).max(0.0);
            let largest_scale = ((trace + discriminant.sqrt()) * 0.5).sqrt();
            let capture_scale = scale * largest_scale.max(1.0);
            if b.abs() < 1e-5 && c.abs() < 1e-5 {
                [scale * a.abs().max(1.0), scale * d.abs().max(1.0)]
            } else { [capture_scale, capture_scale] }
        };
        let capture_scale = capture_scale_x.max(capture_scale_y);
        let others = captured.iter().copied()
            .chain(doc.scoped_view_transition_layers().filter(|(owner, _, _)| Some(*owner) != excluded)
                .flat_map(|(_, state, _)| state.named.iter().filter(|capture| capture.new_image.is_some())
                    .filter_map(CapturedElement::new_subject)))
            .filter(|other| *other != id).collect();
        let _scope = SkipScope::enter(others, Some(id));
        let fonts = Some(&mut self.font_system as *mut _);
        let (vw, vh) = (doc.viewport_w, doc.viewport_h);
        let backdrop;
        let (node, border) = match id {
            CaptureSubject::Element(_) if root => (
                &doc.root, crate::types::Rect::new(doc.scroll_x, doc.scroll_y, vw, vh),
            ),
            CaptureSubject::Element(id) => (doc.layout_box_node(id)?, doc.view_transition_border_box(id)?),
            CaptureSubject::Backdrop(owner) => {
                backdrop = doc.view_transition_backdrop_box(owner)?;
                let mut border = backdrop.layout.border_rect;
                if backdrop.is_viewport_fixed() {
                    border.x += doc.scroll_x;
                    border.y += doc.scroll_y;
                }
                (&backdrop, border)
            }
        };
        let (mut list, rect) = if root {
            (display_list_builder::build_display_list_full_at_scale(&doc.root, (vw, vh),
                (doc.scroll_x, doc.scroll_y), doc.hovered_box, doc.active_box, &doc.visited_urls, &doc.base_url, fonts,
                capture_scale, doc.paint_images()),
                border)
        } else {
            // The element's own transform is not part of its image: the
            // group carries it (§7.3.1 "capture the old state", the
            // captured element's transform goes to the group).
            // The live owner supplies the scope's transform. Preserve the
            // old frame's singular culling before the live owner can recover.
            let transform_to_group = !keeps_transform && node.transform_applies() && node.style.has_transform();
            let preserve_singular_owner = transform_to_group
                && matches!(kind, CaptureKind::ScopedOwnerOld)
                && {
                    let root_font_px = doc.root_font_px();
                    let context = crate::types::TransformCtx {
                        font_px: node.style.font_size_px(root_font_px, root_font_px),
                        root_font_px, viewport_w: vw, viewport_h: vh,
                    };
                    display_list_builder::transform_is_singular_3d(&node.style, &context)
                };
            let untransformed;
            let node = if transform_to_group && !preserve_singular_owner {
                let mut copy = node.clone();
                let style = Arc::make_mut(&mut copy.style);
                for property in ["transform", "translate", "rotate", "scale"] {
                    crate::css::apply_property(style, property, "none");
                }
                untransformed = copy;
                &untransformed
            } else { node };
            let mut list = display_list_builder::build_display_list_capture_with_font_system(node, &doc.root, (vw, vh),
                (doc.scroll_x, doc.scroll_y), doc.hovered_box, doc.active_box, &doc.visited_urls, &doc.base_url, fonts,
                capture_scale, doc.paint_images());
            // A fixed-position descendant inside the element's stacking
            // context records in viewport coordinates, and replay draws a
            // fixed scope at the viewport origin, not at the capture's: it
            // is part of the element's image, so it moves into document
            // coordinates with the rest (WPT `named-element-with-fix-pos-child-*`).
            for command in &mut list.commands {
                match command {
                    super::display_list::PaintCmd::BeginFixedPosition => *command = super::display_list::PaintCmd::PushTransform {
                        node_id: 0, transform: [1.0, 0.0, 0.0, 1.0, doc.scroll_x, doc.scroll_y] },
                    super::display_list::PaintCmd::EndFixedPosition => *command = super::display_list::PaintCmd::PopTransform,
                    _ => {}
                }
            }
            if matches!(id, CaptureSubject::Backdrop(_)) && node.is_viewport_fixed()
                && (doc.scroll_x != 0.0 || doc.scroll_y != 0.0) {
                // The synthetic root recorded whole, outside a positioned
                // parent, so its viewport coordinates need the document offset.
                list.commands.insert(0, super::display_list::PaintCmd::PushTransform {
                    node_id: 0, transform: [1.0, 0.0, 0.0, 1.0, doc.scroll_x, doc.scroll_y],
                });
                list.commands.push(super::display_list::PaintCmd::PopTransform);
            }
            // The ink overflow (§7.4 "capture the image"): what the captured
            // subtree's commands actually paint, shadows, outlines and glyph
            // overflow included, through its transforms, clips and filter
            // halos. A command without bounds falls back to the box walk.
            // Bounded to a viewport around the border box (implementations
            // may clip it, §7.4).
            let scroll = (doc.scroll_x, doc.scroll_y);
            let ink = list_ink_bounds(&list.commands, scroll, false, &mut self.font_system, &mut self.swash_cache)
                .zip(list_ink_bounds(&list.fixed_commands, scroll, true, &mut self.font_system, &mut self.swash_cache))
                .map_or_else(|| ink_overflow(node, doc.root_font_px()), |(ink, fixed)| [ink, fixed].into_iter()
                    .filter(|rect| rect.w > 0.0 && rect.h > 0.0).fold(border, union));
            let left = ink.x.max(border.x - vw);
            let top = ink.y.max(border.y - vh);
            let right = ink.right().min(border.right() + vw);
            let bottom = ink.bottom().min(border.bottom() + vh);
            (list, crate::types::Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0)))
        };
        let (origin, size, ink_outset) = if root {
            ((rect.x, rect.y), (device(rect.w, capture_scale), device(rect.h, capture_scale)), [0.0; 4])
        } else {
            // The image keeps the device pixel phase the element paints at
            // (its visual origin, where the group puts it): the capture
            // starts on the device pixel at or before the ink's visual
            // edge and the content sits at its fractional offset, so the
            // image lands unresampled where the element painted.
            let visual = geometry.as_ref()
                .map(|geometry| geometry.transform)
                .filter(|m| (m[0], m[1], m[2], m[3]) == (1.0, 0.0, 0.0, 1.0))
                .map_or((border.x - doc.scroll_x, border.y - doc.scroll_y), |m| (m[4], m[5]));
            // §7.4: an image too large to keep may be clipped to an
            // implementation-defined area, which keeps the part in the
            // snapshot containing block. Each axis is at most `MAX_CAPTURE`
            // device px, and the whole image at most `MAX_CAPTURE_AREA`
            // pixels (128 MiB): past those the image is the window of that
            // length centred on the viewport's middle, clamped into the
            // element (an offscreen element keeps its edge nearest the
            // viewport: WPT `massive-element-*`). When the area is over, the
            // longer axis gives way first, never below its viewport length.
            // The area is also what is left of the pass's budget
            // ([`CAPTURE_PASS_BUDGET`]), so many massive names stay bounded
            // too; a capture past the budget keeps its viewport-sized window.
            const MAX_CAPTURE: f32 = 16_384.0;
            let max_area = MAX_CAPTURE_AREA.min(*budget);
            let span = |at: f32, before: f32, length: f32, after: f32, view: f32, max: f32| {
                let mut start = ((at - before.max(0.0)) * capture_scale).floor();
                let mut end = ((at + length + after.max(0.0)) * capture_scale).ceil();
                if end - start > max {
                    let centre = (view * capture_scale / 2.0).clamp(start, end);
                    start = (centre - max / 2.0).floor().clamp(start, end - max);
                    end = start + max;
                }
                let count = (end - start).max(1.0) as u32;
                (at - start / capture_scale, count, (start + count as f32) / capture_scale - at - length)
            };
            let horizontal = |max: f32| span(visual.0, border.x - rect.x, border.w, rect.right() - border.right(), vw, max);
            let vertical = |max: f32| span(visual.1, border.y - rect.y, border.h, rect.bottom() - border.bottom(), vh, max);
            let (mut x, mut y) = (horizontal(MAX_CAPTURE), vertical(MAX_CAPTURE));
            if x.1 as f32 * y.1 as f32 > max_area {
                if x.1 >= y.1 {
                    x = horizontal((max_area / y.1 as f32).floor().max((vw * capture_scale).ceil()));
                }
                if x.1 as f32 * y.1 as f32 > max_area {
                    y = vertical((max_area / x.1 as f32).floor().max((vh * capture_scale).ceil()));
                }
                if x.1 as f32 * y.1 as f32 > max_area {
                    x = horizontal((max_area / y.1 as f32).floor().max((vw * capture_scale).ceil()));
                }
            }
            let ((left, width, right), (top, height, bottom)) = (x, y);
            ((border.x - left, border.y - top), (width, height), [top, right, bottom, left])
        };
        *budget = (*budget - size.0 as f32 * size.1 as f32).max(0.0);
        let anisotropic = (capture_scale_x - capture_scale).abs() > 1e-4
            || (capture_scale_y - capture_scale).abs() > 1e-4;
        let [image_scale_x, image_scale_y] = if anisotropic {
            [capture_scale_x, capture_scale_y]
        } else {
            [capture_scale, capture_scale]
        };
        let (ratio_x, ratio_y) = (image_scale_x / capture_scale, image_scale_y / capture_scale);
        let size = if anisotropic {
            // Let the normal nonuniform text painter resample each run in
            // its own device phase instead of resampling a uniform capture.
            let transform = [ratio_x, 0.0, 0.0, ratio_y, 0.0, 0.0];
            for commands in [&mut list.commands, &mut list.fixed_commands] {
                if !commands.is_empty() {
                    commands.insert(0, super::display_list::PaintCmd::PushTransform { node_id: 0, transform });
                    commands.push(super::display_list::PaintCmd::PopTransform);
                }
            }
            ((size.0 as f32 * ratio_x).round().max(1.0) as u32,
             (size.1 as f32 * ratio_y).round().max(1.0) as u32)
        } else { size };
        let mut pixmap = Pixmap::new(size.0, size.1)?;
        if root {
            // The document canvas paints over the same host background as a
            // regular frame, including when no CSS background fills it.
            pixmap.fill(self.canvas_background);
        }
        display_list_replay::replay_with_scroll(&list, &mut pixmap, capture_scale, &mut self.font_system,
            &mut self.swash_cache, origin.0 * ratio_x, origin.1 * ratio_y);
        // Fixed boxes record in viewport coordinates.
        display_list_replay::replay_commands_with_scroll(&list.fixed_commands, &mut pixmap, capture_scale,
            &mut self.font_system, &mut self.swash_cache,
            (origin.0 - doc.scroll_x) * ratio_x, (origin.1 - doc.scroll_y) * ratio_y);
        let mut image = image_of(pixmap, capture_scale);
        image.raster_scale_x = image_scale_x;
        image.raster_scale_y = image_scale_y;
        image.ink_outset = ink_outset;
        Some(image)
    }

    /// The view transition layer (§4.2), over the frame in `pixmap`: new
    /// images are captured (the document element's is the frame itself),
    /// then the pseudo-element tree paints.
    pub(super) fn paint_view_transition(&mut self, doc: &mut Document, pixmap: &mut Pixmap, scale: f32) {
        if let Some(vt) = doc.view_transition.as_deref()
            && vt.phase == VtPhase::UpdateCallbackCalled
            && let Some(frame) = &vt.suppressed_frame
            && let Some(source) = tiny_skia::PixmapRef::from_bytes(&frame.pixels, frame.width, frame.height) {
            // Rendering is suppressed: the frame captured with the old
            // state stays (§4.4).
            let ratio = scale / frame.scale;
            pixmap.fill(tiny_skia::Color::TRANSPARENT);
            pixmap.draw_pixmap(0, 0, source, &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::from_scale(ratio, ratio), None);
            return;
        }
        if !animating(doc) { return; }
        let root = doc.root_element_id().map(CaptureSubject::Element);
        let Some(vt) = doc.view_transition.as_deref() else { return };
        let news: Vec<_> = vt.named.iter().map(CapturedElement::new_subject).collect();
        let captured: Vec<_> = news.iter().flatten().copied().collect();
        let mut images = Vec::new();
        let mut root_new = false;
        let mut budget = CAPTURE_PASS_BUDGET;
        for new in &news {
            images.push(match *new {
                Some(id) if Some(id) == root => {
                    root_new = true;
                    Some(image_of(pixmap.clone(), scale))
                }
                Some(id) => self.capture_view_transition_image(doc, id, &captured, CaptureKind::Element, &mut budget),
                None => None,
            });
        }
        if let Some(vt) = doc.view_transition.as_deref_mut() {
            for (capture, image) in vt.named.iter_mut().zip(images) { capture.new_image = image; }
        }
        // The document element paints only in its pseudo-elements.
        if root_new { pixmap.fill(self.canvas_background); }
        let Some(tree) = crate::css::view_transition::pseudo_tree(doc, crate::dom::view_transition::now()) else { return };
        let Some(vt) = doc.view_transition.as_deref() else { return };
        let (vw, vh) = (doc.viewport_w, doc.viewport_h);
        let layer = layout_pseudo_layer(self.layout_engine(), &tree, &vt.named, vw, vh);
        let list = display_list_builder::build_display_list(&layer, vw, vh);
        display_list_replay::replay_with_scroll(&list, pixmap, scale, &mut self.font_system,
            &mut self.swash_cache, 0.0, 0.0);
        display_list_replay::replay_commands_with_scroll(&list.fixed_commands, pixmap, scale,
            &mut self.font_system, &mut self.swash_cache, 0.0, 0.0);
    }
}

fn image_of(pixmap: Pixmap, scale: f32) -> VtImage {
    let (width, height) = (pixmap.width(), pixmap.height());
    VtImage { pixels: Arc::new(pixmap.take()), width, height, scale,
        raster_scale_x: scale, raster_scale_y: scale, ink_outset: [0.0; 4] }
}

fn union(a: crate::types::Rect, b: crate::types::Rect) -> crate::types::Rect {
    let (left, top) = (a.x.min(b.x), a.y.min(b.y));
    crate::types::Rect::new(left, top, a.right().max(b.right()) - left, a.bottom().max(b.bottom()) - top)
}

fn intersect(a: crate::types::Rect, b: crate::types::Rect) -> crate::types::Rect {
    let (left, top) = (a.x.max(b.x), a.y.max(b.y));
    crate::types::Rect::new(left, top, (a.right().min(b.right()) - left).max(0.0), (a.bottom().min(b.bottom()) - top).max(0.0))
}

/// The document-space ink extent of `commands` (css-overflow-3 §2.2 ink
/// overflow), or `None` when a command has no known extent. Glyph runs use
/// their rasterized ink, box shadows their blur's reach (3 sigma, past
/// the spread and offset), outlines their outer edge; each extent goes
/// through the transforms and clips around it, and a filter group grows by
/// its sampling halo. Commands in fixed-position scopes (all of them when
/// `all_fixed`: `DisplayList::fixed_commands`) record in viewport
/// coordinates: `scroll` moves them into the document's.
pub(super) fn list_ink_bounds(commands: &[super::display_list::PaintCmd], scroll: (f32, f32), all_fixed: bool,
    fonts: &mut cosmic_text::FontSystem, glyphs: &mut cosmic_text::SwashCache) -> Option<crate::types::Rect> {
    use super::display_list::PaintCmd;
    use super::display_list_replay as replay;
    type Rect = crate::types::Rect;
    const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let compose = |o: &[f32; 6], i: &[f32; 6]| [
        o[0] * i[0] + o[2] * i[1], o[1] * i[0] + o[3] * i[1],
        o[0] * i[2] + o[2] * i[3], o[1] * i[2] + o[3] * i[3],
        o[0] * i[4] + o[2] * i[5] + o[4], o[1] * i[4] + o[3] * i[5] + o[5]];
    let grow = |extent: &mut Option<Rect>, rect: Rect| {
        if rect.w <= 0.0 || rect.h <= 0.0 { return; }
        *extent = Some(extent.map_or(rect, |old| union(old, rect)));
    };
    let mut frames = vec![IDENTITY];
    let mut clips: Vec<Option<Rect>> = vec![None];
    let mut filters: Vec<(Option<Rect>, (f32, f32))> = Vec::new();
    let mut extent: Option<Rect> = None;
    let mut fixed = 0usize;
    for command in commands {
        let mut frame = *frames.last().unwrap_or(&IDENTITY);
        if all_fixed || fixed > 0 { frame = compose(&[1.0, 0.0, 0.0, 1.0, scroll.0, scroll.1], &frame); }
        let clip = clips.last().copied().flatten();
        let clip_to = |bounds: Option<Rect>| -> Option<Option<Rect>> {
            let bounds = bounds.and_then(|bounds| replay::affine_bounds(&frame, bounds))?;
            Some(Some(clip.map_or(bounds, |clip| intersect(clip, bounds))))
        };
        match command {
            PaintCmd::BeginFixedPosition => { fixed += 1; continue; }
            PaintCmd::EndFixedPosition => { fixed = fixed.saturating_sub(1); continue; }
            PaintCmd::PushTransform { transform, .. } => {
                frames.push(compose(frames.last().unwrap_or(&IDENTITY), transform));
                continue;
            }
            PaintCmd::PopTransform => { if frames.len() > 1 { frames.pop(); } continue; }
            PaintCmd::PushClip { rect, .. } => { clips.push(clip_to(Some(*rect))?); continue; }
            PaintCmd::PushClipPath { points, .. } => {
                let (mut l, mut t, mut r, mut b) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
                for &(x, y) in points { (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y)); }
                clips.push(clip_to((l <= r && t <= b).then(|| Rect::new(l, t, r - l, b - t)))
                    .unwrap_or(Some(Rect::default())));
                continue;
            }
            PaintCmd::PushClipSvgPath { path, origin, .. } => {
                let bounds = path.bounds();
                clips.push(clip_to(Some(Rect::new(bounds.x() + origin.0, bounds.y() + origin.1,
                    bounds.width(), bounds.height())))?);
                continue;
            }
            PaintCmd::PopClip => { if clips.len() > 1 { clips.pop(); } continue; }
            PaintCmd::PushFilter { filters: list } => {
                let pad = replay::filter_sampling_padding(list, 1.0)?;
                filters.push((extent.take(), (pad.0 as f32, pad.1 as f32)));
                continue;
            }
            PaintCmd::PopFilter => {
                let inner = extent.take();
                let (outer, (px, py)) = filters.pop().unwrap_or((None, (0.0, 0.0)));
                extent = outer;
                if let Some(inner) = inner {
                    let haloed = Rect::new(inner.x - px, inner.y - py, inner.w + 2.0 * px, inner.h + 2.0 * py);
                    grow(&mut extent, clip.map_or(haloed, |clip| intersect(clip, haloed)));
                }
                continue;
            }
            _ if replay::draws_nothing(command) => continue,
            _ => {}
        }
        let local = match command {
            PaintCmd::Text { .. } | PaintCmd::ListMarker { .. } =>
                replay::text_command_ink_bounds(command, fonts, glyphs, 1.0, (0.0, 0.0))
                    .or_else(|| replay::cmd_bounds(command)),
            PaintCmd::BoxShadow { rect, inset: true, .. } => Some(*rect),
            PaintCmd::BoxShadow { rect, offset_x, offset_y, blur, spread, .. } => {
                let reach = spread + 3.0 * blur.max(0.0) + 1.0;
                Some(Rect::new(rect.x + offset_x - reach, rect.y + offset_y - reach,
                    rect.w + 2.0 * reach, rect.h + 2.0 * reach))
            }
            _ => replay::cmd_bounds(command),
        };
        // An unknown extent: the caller falls back.
        let Some(Some(bounds)) = clip_to(local) else { return None };
        grow(&mut extent, bounds);
    }
    Some(extent.unwrap_or_default())
}

/// The ink overflow rectangle of `node` in document coordinates,
/// approximated by the border boxes of the boxes it paints, cut by each
/// overflow clip on the way (css-overflow-3 §2.2).
fn ink_overflow(node: &WebCore, root_font_px: f32) -> crate::types::Rect {
    let mut ink = node.layout.border_rect;
    for child in node.rendered_children() {
        if child.is_element() && child.used_display() == crate::types::Display::None { continue; }
        let inner = ink_overflow(child, root_font_px);
        if inner.w <= 0.0 && inner.h <= 0.0 { continue; }
        let (left, top) = (ink.x.min(inner.x), ink.y.min(inner.y));
        let (right, bottom) = (ink.right().max(inner.right()), ink.bottom().max(inner.bottom()));
        ink = crate::types::Rect::new(left, top, right - left, bottom - top);
    }
    let overflow = node.used_overflow();
    let clip_x = overflow.0 != crate::types::Overflow::Visible || node.has_paint_containment();
    let clip_y = overflow.1 != crate::types::Overflow::Visible || node.has_paint_containment();
    if clip_x || clip_y {
        let font_px = node.style.font_size_px(root_font_px, root_font_px);
        let clip = crate::css::overflow_clip_rect_for_node(node, 0.0, 0.0, font_px, root_font_px);
        let border = node.layout.border_rect;
        let (mut left, mut top, mut right, mut bottom) = (ink.x, ink.y, ink.right(), ink.bottom());
        if clip_x { left = left.max(clip.x.min(border.x)); right = right.min(clip.right().max(border.right())); }
        if clip_y { top = top.max(clip.y.min(border.y)); bottom = bottom.min(clip.bottom().max(border.bottom())); }
        ink = crate::types::Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    }
    ink
}

/// A box for a pseudo-element: absolutely positioned boxes are blockified.
fn pseudo_box(tag: &str, style: &Arc<ComputedStyle>) -> WebCore {
    let mut node = WebCore::new(tag);
    node.node_id = 0;
    let mut style = style.clone();
    if style.box_.display == crate::types::Display::Inline {
        crate::css::apply_property(Arc::make_mut(&mut style), "display", "block");
    }
    node.style = style;
    node
}

/// A `::view-transition-old()`/`-new()` box: a replaced element showing
/// `image` at its natural size (the captured border box).
fn image_box(style: &Arc<ComputedStyle>, image: Option<&VtImage>, geometry: Option<&VtGeometry>) -> WebCore {
    let mut node = pseudo_box("img", style);
    // The view-transition image is a replaced snapshot, but an expanded
    // overflow clip on its pseudo-element owns the rounded edge for both the
    // snapshot and its ink overflow. Keep this marker on the ephemeral box so
    // the generic replaced-image path can avoid adding a second content clip.
    node.attributes.insert("__webcore_view_transition_snapshot", "");
    if let Some(image) = image {
        node.image_data = Some(image.pixels.clone());
        node.image_data_width = image.width;
        node.image_data_height = image.height;
        // The bitmap stays at its capture resolution, but replaced-object
        // paint geometry reads image_width/image_height as CSS pixels (unlike
        // layout, which applies image_source_density). Store the VT image's
        // natural CSS dimensions here so `object-view-box` crops the same
        // area after a high-resolution capture.
        node.image_width = (image.width as f32 / image.raster_scale_x).round().max(0.0) as u32;
        node.image_height = (image.height as f32 / image.raster_scale_y).round().max(0.0) as u32;
        node.image_source_density = 1.0;
        // The natural size is the border box's; the ink overflow paints
        // around it (`object-view-box` over the whole capture).
        // An author `object-view-box` on the pseudo-element is over that
        // natural size (the border box, css-view-transitions-1 §3.2.5): it
        // composes with the capture's outsets (WPT `object-view-box-*`).
        let [mut top, mut right, mut bottom, mut left] = image.ink_outset;
        let (capture_w, capture_h) = (image.width as f32 / image.raster_scale_x,
            image.height as f32 / image.raster_scale_y);
        let (natural_w, natural_h) = (capture_w - left - right, capture_h - top - bottom);
        let font = node.style.font_size_px(16.0, 16.0);
        if let Some((x, y, w, h)) = node.style.rare().object_view_box.as_deref()
            .and_then(|view_box| view_box.rect(natural_w, natural_h, font, 16.0)) {
            (top, left) = (top + y, left + x);
            (right, bottom) = (capture_w - left - w, capture_h - top - h);
        }
        if [top, right, bottom, left].iter().any(|side| side.abs() > 1e-4) {
            crate::css::apply_property(Arc::make_mut(&mut node.style), "object-view-box",
                &format!("inset({top}px {right}px {bottom}px {left}px)"));
        }
    } else if let Some(geometry) = geometry {
        // Before a snapshot has pixels its source border box still supplies
        // a natural size for hit-testing the pseudo-element's layout.
        node.layout.image_in_standards_mode = true;
        node.image_width = geometry.width.round().max(0.0) as u32;
        node.image_height = geometry.height.round().max(0.0) as u32;
    }
    node
}

/// The box tree of the view transition layer: a viewport-sized holder (the
/// snapshot containing block) around `::view-transition`.
fn pseudo_layer(tree: &crate::css::view_transition::VtTree, named: &[CapturedElement], vw: f32, vh: f32) -> WebCore {
    let mut holder = WebCore::new("div");
    holder.node_id = 0;
    let mut style = ComputedStyle::default();
    for (property, value) in [("display", "block".to_string()), ("position", "relative".into()),
        ("width", format!("{vw}px")), ("height", format!("{vh}px"))] {
        crate::css::apply_property(&mut style, property, &value);
    }
    style.text.pointer_events = PointerEvents::None;
    holder.style = Arc::new(style);
    let mut root = pseudo_box("div", &tree.root.style);
    let mut children: Vec<Vec<WebCore>> = (0..named.len()).map(|_| Vec::new()).collect();
    // Styles are in preorder. Assemble the descendants before their group
    // so their boxes already exist when its children pseudo is created.
    for group in tree.groups.iter().rev() {
        let capture = &named[group.capture];
        let mut group_box = pseudo_box("div", &group.group.style);
        let mut pair = pseudo_box("div", &group.pair.style);
        if let Some(old) = &group.old {
            pair.children.push(image_box(&old.style, capture.old_image.as_ref(), capture.old.as_ref()));
        }
        if let Some(new) = &group.new {
            pair.children.push(image_box(&new.style, capture.new_image.as_ref(), capture.new.as_ref()));
        }
        group_box.children.push(pair);
        if let Some(style) = &group.children {
            let mut container = pseudo_box("div", &style.style);
            let mut descendants = std::mem::take(&mut children[group.capture]);
            descendants.reverse();
            container.children = descendants;
            group_box.children.push(container);
        }
        if let Some(index) = capture.group_parent {
            children[index].push(group_box);
        } else {
            root.children.push(group_box);
        }
    }
    root.children.reverse();
    holder.children.push(root);
    holder
}

fn layout_pseudo_layer(
    engine: &crate::layout::LayoutEngine,
    tree: &crate::css::view_transition::VtTree,
    named: &[CapturedElement],
    viewport_w: f32,
    viewport_h: f32,
) -> WebCore {
    let mut layer = pseudo_layer(tree, named, viewport_w, viewport_h);
    let constraints = crate::layout::Constraints::with_height(viewport_w, viewport_h, 0.0, 0.0, 16.0, 16.0);
    engine.layout_box(&mut layer, &constraints);
    layer
}

pub(crate) fn scoped_layer_size(root: &WebCore) -> (f32, f32) {
    let (left, right) = root.scrollbar_gutter_widths();
    let (top, bottom) = root.vertical_mode_inline_gutters_with(root.horizontal_scrollbar_height() > 0.0);
    ((root.layout.padding_rect.w - left - right).max(0.0),
        (root.layout.padding_rect.h - top - bottom).max(0.0))
}

/// Sample the same laid-out pseudo boxes as paint, including between
/// activation and the layer's first painted frame.
#[inline(never)]
pub(crate) fn hits_pseudo_layer(
    doc: &Document,
    tree: &crate::css::view_transition::VtTree,
    named: &[CapturedElement],
    point: (f32, f32),
    button: u8,
) -> bool {
    hits_pseudo_layer_inside(doc, tree, named, (doc.viewport_w, doc.viewport_h), point, button)
}

#[inline(never)]
pub(crate) fn hits_scoped_pseudo_layer(doc: &Document, owner: u32, point: (f32, f32), button: u8) -> bool {
    let Some(state) = doc.active_element_view_transition(owner) else { return false };
    if state.phase != VtPhase::Animating { return false; }
    let Some(root) = doc.scoped_view_transition_root(owner) else { return false };
    let Some(plane) = doc.viewport_to_view_transition_scope(owner) else { return false };
    let Some(point) = super::transform_3d::map_point(&plane, point) else { return false };
    let Some(tree) = crate::css::view_transition::sampled_scoped_pseudo_tree(doc, owner, state,
        crate::dom::view_transition::now()) else { return false };
    hits_pseudo_layer_inside(doc, &tree, &state.named, scoped_layer_size(root), point, button)
}

#[inline(never)]
fn hits_pseudo_layer_inside(doc: &Document, tree: &crate::css::view_transition::VtTree,
    named: &[CapturedElement], size: (f32, f32), point: (f32, f32), button: u8) -> bool {
    let mut engine = crate::layout::LayoutEngine::new();
    engine.root_font_px = doc.root_font_px();
    engine.viewport_w = doc.viewport_w;
    engine.viewport_h = doc.viewport_h;
    engine.scale = doc.device_pixel_ratio;
    let layer = layout_pseudo_layer(&engine, tree, named, size.0, size.1);
    let context = crate::layout::hit_test::HitTestContext::for_transition_layer(doc, &layer);
    crate::layout::hit_test::pointer_target_scrolled_with_context(&layer, point, (0.0, 0.0), button, Some(&context)).is_some()
}
