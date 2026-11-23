//! `WebCore` — the render-tree node.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── HTML Box (DOM node) ─────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct ImageDimensionHints {
    pub width: Option<CssLength>,
    pub height: Option<CssLength>,
}

#[derive(Clone, Debug)]
pub struct DecodedBackgroundImage {
    pub data: std::sync::Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub ratio_only: bool,
    pub resolution: f32,
}

#[derive(Clone, Debug)]
pub struct SvgBackgroundSource {
    pub layer_index: Option<usize>,
    pub document: std::sync::Arc<crate::svg::SvgDocument>,
    pub source_key: String,
    pub resolution: f32,
    pub animation_eligible: bool,
    pub start_time: Option<std::time::Instant>,
    pub overrides: Vec<(Vec<usize>, String, String)>,
}

impl SvgBackgroundSource {
    pub fn style_source_key(style: &ComputedStyle, layer_index: Option<usize>) -> &str {
        match layer_index {
            None => style.rare().background_image_set_source.as_deref()
                .unwrap_or(&style.background.background_image_url),
            Some(index) => style.rare().additional_background_layers.get(index)
                .map(|layer| layer.image_set_source.as_deref().unwrap_or(&layer.image_url))
                .unwrap_or(""),
        }
    }

    pub fn matches_source(&self, style: &ComputedStyle) -> bool {
        self.source_key == Self::style_source_key(style, self.layer_index)
    }
}

impl WebCore {
    pub fn svg_background_source(&self, layer_index: Option<usize>, style: &ComputedStyle) -> Option<&SvgBackgroundSource> {
        self.svg_background_sources.iter().find(|source|
            source.layer_index == layer_index && source.matches_source(style))
    }

    pub fn has_svg_background_animations(&self) -> bool {
        self.svg_background_sources.iter().any(|source|
            source.animation_eligible && source.matches_source(&self.style))
    }

    pub fn has_background_image(&self, layer_index: Option<usize>) -> bool {
        self.svg_background_source(layer_index, &self.style).is_some() || match layer_index {
            None => self.bg_image_data.is_some(),
            Some(index) => self.additional_bg_images.get(index).is_some_and(Option::is_some),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DecodedMaskImage {
    pub data: std::sync::Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub resolution: f32,
}

#[derive(Clone, Debug, Default)]
pub struct DecodedMaskImages {
    pub first: Option<DecodedMaskImage>,
    pub additional: Vec<Option<DecodedMaskImage>>,
    source_keys: Vec<Option<String>>,
    svg_sources: Vec<Option<RetainedSvgMaskSource>>,
    /// Whole-document SVG images (a `url(x.svg)` mask without a fragment),
    /// kept as vectors beside the intrinsic raster in the same slot so paint
    /// can size them by css-images-3 §5.3 and rasterize at the concrete size.
    svg_images: Vec<Option<std::sync::Arc<crate::svg::SvgDocument>>>,
}

#[derive(Clone, Debug)]
pub struct RetainedSvgMaskSource {
    pub document: std::sync::Arc<crate::svg::SvgDocument>,
    pub fragment: String,
}

impl DecodedMaskImages {
    pub(crate) fn svg_sources(&self) -> impl Iterator<Item = &RetainedSvgMaskSource> {
        self.svg_sources.iter().flatten()
    }

    pub(crate) fn heap_storage_bytes(&self) -> usize {
        self.additional.capacity().saturating_mul(std::mem::size_of::<Option<DecodedMaskImage>>())
            .saturating_add(self.source_keys.capacity().saturating_mul(std::mem::size_of::<Option<String>>()))
            .saturating_add(self.svg_sources.capacity().saturating_mul(std::mem::size_of::<Option<RetainedSvgMaskSource>>()))
            .saturating_add(self.source_keys.iter().flatten().map(String::capacity).sum::<usize>())
            .saturating_add(self.svg_sources().map(|source| source.fragment.capacity()).sum::<usize>())
    }

    pub fn svg_for_source(&self, index: usize, source: &str) -> Option<&RetainedSvgMaskSource> {
        (self.source_keys.get(index).and_then(Option::as_deref) == Some(source))
            .then(|| self.svg_sources.get(index).and_then(Option::as_ref)).flatten()
    }

    pub fn has_for_source(&self, index: usize, source: &str) -> bool {
        self.get_for_source(index, source).is_some() || self.svg_for_source(index, source).is_some()
    }

    pub fn svg_image(&self, index: usize) -> Option<&std::sync::Arc<crate::svg::SvgDocument>> {
        self.svg_images.get(index).and_then(Option::as_ref)
    }

    /// Attach the vector document of the raster just stored at `index`.
    pub fn set_svg_image(&mut self, index: usize, document: std::sync::Arc<crate::svg::SvgDocument>) {
        if self.svg_images.len() <= index { self.svg_images.resize_with(index + 1, || None); }
        self.svg_images[index] = Some(document);
    }

    pub fn set_svg_with_source(&mut self, index: usize, image: RetainedSvgMaskSource, source: String) {
        if let Some(slot) = self.svg_images.get_mut(index) { *slot = None; }
        if self.source_keys.len() <= index { self.source_keys.resize_with(index + 1, || None); }
        if self.svg_sources.len() <= index { self.svg_sources.resize_with(index + 1, || None); }
        self.source_keys[index] = Some(source);
        self.svg_sources[index] = Some(image);
        if index == 0 { self.first = None; }
        else if let Some(slot) = self.additional.get_mut(index - 1) { *slot = None; }
    }

    pub fn get(&self, index: usize) -> Option<&DecodedMaskImage> {
        if index == 0 {
            self.first.as_ref()
        } else {
            self.additional.get(index - 1).and_then(Option::as_ref)
        }
    }

    pub fn set(&mut self, index: usize, image: DecodedMaskImage) {
        self.store(index, image, None);
    }

    pub fn get_for_source(&self, index: usize, source: &str) -> Option<&DecodedMaskImage> {
        let stored = self.source_keys.get(index).and_then(Option::as_deref);
        (stored.is_none() || stored == Some(source))
            .then(|| self.get(index))
            .flatten()
    }

    pub fn set_with_source(&mut self, index: usize, image: DecodedMaskImage, source: String) {
        self.store(index, image, Some(source));
    }

    fn store(&mut self, index: usize, image: DecodedMaskImage, source: Option<String>) {
        if let Some(slot) = self.svg_sources.get_mut(index) { *slot = None; }
        if let Some(slot) = self.svg_images.get_mut(index) { *slot = None; }
        if self.source_keys.len() <= index {
            self.source_keys.resize_with(index + 1, || None);
        }
        self.source_keys[index] = source;
        if index == 0 {
            self.first = Some(image);
        } else {
            if self.additional.len() < index {
                self.additional.resize_with(index, || None);
            }
            self.additional[index - 1] = Some(image);
        }
    }
}

#[cfg(test)]
mod mask_resource_memory_tests {
    use super::*;

    #[test]
    fn svg_mask_retained_memory_replacement_releases_old_document() {
        let document = std::sync::Arc::new(crate::svg::parse_svg_document("<svg><mask id='m'/></svg>").unwrap());
        let old = std::sync::Arc::downgrade(&document);
        let mut slots = DecodedMaskImages::default();
        slots.set_svg_with_source(0, RetainedSvgMaskSource { document, fragment: "m".into() }, "old.svg#m".into());
        assert!(old.upgrade().is_some());
        slots.set_with_source(0, DecodedMaskImage { data: std::sync::Arc::new(vec![255; 4]),
            width: 1, height: 1, resolution: 1.0 }, "new.png".into());
        assert!(old.upgrade().is_none());
        assert_eq!(slots.svg_sources().count(), 0);
        assert!(!slots.has_for_source(0, "old.svg#m"));
        assert!(slots.has_for_source(0, "new.png"));
        let document = std::sync::Arc::new(crate::svg::parse_svg_document("<svg><mask id='n'/></svg>").unwrap());
        slots.set_svg_with_source(0, RetainedSvgMaskSource { document, fragment: "n".into() }, "new.svg#n".into());
        assert!(slots.first.is_none());
        assert_eq!(slots.svg_sources().count(), 1);
        assert!(!slots.has_for_source(0, "new.png"));
    }
}

/// A box/node in the box tree.  Mirrors the C++ `Box` struct.
#[derive(Clone, Debug)]
pub struct WebCore {
    pub tag: String,
    pub namespaces: std::sync::Arc<crate::types::NamespaceMetadata>,
    pub node_id: u32, // Stable identity — this node's `DomArena` id
    pub(crate) custom_element_upgraded: bool,
    /// The cascaded style, SHARED — `arenaplan.md` item 1.
    ///
    /// Elements do not need their own style, they need *a* style: real pages
    /// compute 5-12x fewer distinct styles than they have elements. A mutation
    /// takes `make_mut`, which copies only when the value is actually shared.
    ///
    /// ⛔ `Arc`, not `Rc` as the plan wrote: the parallel cascade hands parts
    /// of the tree to rayon, and `Rc` is neither `Send` nor `Sync`.
    pub style: std::sync::Arc<ComputedStyle>,
    pub attributes: crate::dom::attrs::AttrMap,
    pub text: String, // Own text content

    /// This box's children, in render order.
    ///
    /// ⛔ The RENDER tree, which is not the DOM. It holds boxes the DOM must
    /// never contain — `::before`/`::after`, anonymous table boxes — so it is
    /// a different tree, not a copy of one. DOM structure is `Document::arena`,
    /// which every WHATWG accessor reads; `node_id` is the link between them,
    /// and is 0 for a box with no DOM node behind it.
    pub children: Vec<WebCore>,

    /// Layout geometry — all layout-computed fields live here.
    pub layout: LayoutBox,

    // Custom component cached dimensions (set once by measure(), stable across relayouts).
    // Like replaced elements, components control their own size — the engine only
    // re-measures when the component is explicitly marked dirty.
    pub component_width: f32,
    pub component_height: f32,

    // Image pixel data for <img> and replaced elements (RGBA8, row-major)
    /// Absolute URL this element's image was resolved to.
    ///
    /// A FIELD and not an attribute. It used to be stored as `_resolved_src` in
    /// `attributes`, which put an invented attribute on the WHATWG surface:
    /// `img.attributes` listed it, `getAttributeNames()` returned it, and it
    /// was serialized into the markup. Internal state may look however it
    /// likes, but not by pretending to be a content attribute.
    pub resolved_src: String,
    pub(crate) native_image_requests: Option<Box<NativeImageRequests>>,
    pub(crate) content_image: Option<Box<ContentImageState>>,
    pub image_data: Option<std::sync::Arc<Vec<u8>>>,
    /// Provenance of the currently painted image, including partial previews.
    pub(crate) image_is_fallback: bool,
    /// The element's resource request ended in failure, not pending work:
    /// an image (any image element), or an `<object>`'s document, after
    /// which the object shows its fallback content (HTML §4.8.7). Read it
    /// through `resource_load_failed()` in new code; the field keeps its old
    /// name until a quiet window allows the rename.
    pub(crate) image_load_failed: bool,
    /// CSS counter symbols use a 1em default object size and transparent failure.
    pub(crate) counter_symbol_image: bool,
    /// Anonymous image box produced by CSS generated content, not HTML markup.
    pub(crate) generated_content_image: bool,
    pub image_data_width: u32,
    pub image_data_height: u32,
    pub image_width: u32,
    pub image_height: u32,
    /// The pixel density of the `<img srcset>` candidate in `resolved_src`
    /// (1.0 otherwise); the natural size is the bitmap size divided by it.
    pub image_source_density: f32,
    /// Parsed dimensions from a selected `<picture><source>` with at least one
    /// dimension attribute. Present even when both attributes fail to parse.
    /// These CSS hints are independent of the decoded image's natural size.
    pub selected_source_dimensions: Option<std::sync::Arc<ImageDimensionHints>>,
    pub animated_image: Option<crate::html::AnimatedImage>,
    pub animated_image_frame: usize,
    pub animated_image_last_tick: Option<std::time::Instant>,

    // Render-facing HTML media state mirrored from Document.media_states.
    pub media_current_time: f32,
    pub media_duration: Option<f32>,
    pub media_paused: bool,
    pub media_ended: bool,
    pub media_seeking: bool,
    pub media_muted: bool,
    /// HTML §4.16.3 `:buffering`: not paused, `networkState` is
    /// NETWORK_LOADING and the ready state is HAVE_CURRENT_DATA or less.
    pub media_buffering: bool,
    /// The host presents this video's pixels in a separate compositor layer.
    pub external_video_overlay: bool,

    // Background image pixel data (RGBA8, row-major)
    pub bg_image_data: Option<std::sync::Arc<Vec<u8>>>,
    pub bg_image_width: u32,
    pub bg_image_height: u32,
    pub bg_image_ratio_only: bool,
    pub bg_image_resolution: f32,
    pub additional_bg_images: Vec<Option<DecodedBackgroundImage>>,
    pub svg_background_sources: Vec<SvgBackgroundSource>,

    pub mask_images: Option<std::sync::Arc<DecodedMaskImages>>,

    /// Parsed native SVG tree used by the browser paint path.
    ///
    /// Boxed: `Option<SvgDocument>` is 720 bytes inline, 42% of `WebCore`,
    /// for a tree only `<svg>` roots and SVG images hold
    /// (`test_memory::the_data_model_sizes_are_what_the_plan_says`).
    pub svg_document: Option<Box<crate::svg::SvgDocument>>,
    /// Path from an inline SVG root to the corresponding native SVG node.
    /// Empty path means the `<svg>` root itself; child indexes are SVG-tree
    /// indexes, excluding projected text boxes.
    pub svg_tree_path: Option<Vec<usize>>,
    /// Sampled SVG animation attribute overrides for this inline SVG root.
    /// Each entry is `(native_svg_path, attribute_name, sampled_value)`.
    pub svg_animation_overrides: Vec<(Vec<usize>, String, String)>,
    /// Script/DOM SVG animation control instance times.
    /// Each entry is `(native_svg_animation_path, "begin"|"end", time_seconds)`.
    pub svg_animation_controls: Vec<(Vec<usize>, String, f32)>,
    /// Start time for declarative SVG animation timelines rooted at this node.
    pub svg_animation_start_time: Option<std::time::Instant>,
    /// SVG viewBox intrinsic dimensions (width, height). Used for aspect ratio
    /// sizing in layout and on-demand rasterization at the correct display size.
    pub svg_viewbox_w: f32,
    pub svg_viewbox_h: f32,

    // ── Form input editing state ─────────────────────────────────────────
    /// **Checkedness** — whether the box is ticked RIGHT NOW.
    ///
    /// HTML §4.10.5.3 keeps this apart from the `checked` CONTENT ATTRIBUTE,
    /// which is `defaultChecked` — the value a form reset restores to. They
    /// start equal and diverge the moment anything ticks the box: a user
    /// clicking a checkbox must NOT rewrite the document, and
    /// `getAttribute("checked")` must keep answering what the markup says.
    ///
    /// This used to BE the attribute (`attributes.contains_key("checked")`), so
    /// clicking a box edited the page's own markup and a program reading the
    /// attribute back got the user's last click instead of its own default.
    /// One store cannot answer both questions, which is also why the reset
    /// algorithm was impossible to write.
    pub checkedness: bool,
    /// The **dirty checkedness flag** (HTML §4.10.5.3). Raised by a user
    /// interaction or by setting the `checked` IDL member; while it is false
    /// the content attribute still drives checkedness.
    pub dirty_checked: bool,
    /// **Selectedness** of an `<option>` (HTML §4.10.10) — the same separation
    /// `checkedness` draws, for the same reason. The `selected` CONTENT
    /// ATTRIBUTE is `defaultSelected`, the state a form reset restores to; this
    /// is what is selected right now.
    ///
    /// Selection lived in the parent `<select>`'s `data["_selected_idx"]`, a
    /// single index, so two things were inexpressible: a `multiple` list box
    /// with several rows picked, and a list box with NOTHING picked — which is
    /// not an edge case but the state HTML says a fresh list box is in, since
    /// the selectedness setting algorithm auto-selects only at display size 1.
    pub selectedness: bool,
    /// The **dirtiness** flag of an `<option>` (HTML §4.10.10). Raised by a
    /// user picking or toggling the option, and by the `selected` IDL setter;
    /// while it is false the content attribute still drives selectedness.
    pub dirty_selectedness: bool,
    /// The form control's **value** (HTML §4.10.18.1) when it has diverged from
    /// the `value` content attribute — `None` while they still agree.
    ///
    /// Third instance of the same shape. The `value` attribute is
    /// `defaultValue`; this is the value the control holds. Everything used to
    /// write the attribute, so typing into a field edited the document and a
    /// reset had nowhere to restore FROM — which is why a fictional
    /// `defaultValue` "content attribute" had been invented to hold the
    /// original. There is no such attribute in HTML.
    pub value_state: Option<String>,
    /// The **dirty value flag** (HTML §4.10.18.1). Once raised, the `value`
    /// content attribute no longer drives the value.
    pub dirty_value: bool,
    /// Whether the user agent has autofilled this control. This is browser
    /// state, not a content attribute, and is what `:autofill` matches.
    pub autofilled: bool,
    /// Cursor position (char index) within the input's value string.
    pub input_cursor: usize,
    /// Selection anchor (char index). When equal to input_cursor, no selection.
    pub input_sel_anchor: usize,
    /// `selectionDirection` (HTML §4.10.19.3).
    ///
    /// ⛔ Not derivable from `input_cursor` vs `input_sel_anchor`. A selection
    /// of (2,5) is reachable in THREE states — none, forward and backward —
    /// and Chrome reports all three: `setSelectionRange(2,5)` answers `"none"`
    /// while `setSelectionRange(2,5,"forward")` answers `"forward"`, with the
    /// same two offsets. The ordering of the pair can only carry two.
    pub input_sel_direction: SelectionDirection,
    /// Top-layer membership, or `None` when the element is not in it.
    pub top_layer_kind: Option<TopLayerKind>,

    // Custom data store (arbitrary key/value pairs set by application code)
    pub data: HashMap<String, String>,

    /// Matched CSS rules (populated only when inspect mode is enabled).
    /// Each entry records the selector, declarations, and source of a rule
    /// that matched this element during the cascade.
    pub matched_rules: Vec<MatchedRule>,

    /// Shadow DOM root. When present, layout/render use the shadow tree instead
    /// of `children` (which become "light DOM" — slottable content).
    pub shadow_root: Option<Box<ShadowRoot>>,

    /// True when hover_style has been swapped into the active `style` slot.
    /// Used by the fast hover-swap path to avoid full re-cascade on hover changes.
    pub hover_applied: bool,

    /// Set by `mark_hover_dirty()` before incremental cascade.
    /// True means this node's :hover match changed — must re-cascade.
    pub cascade_dirty: bool,
    /// True means a descendant has `cascade_dirty` — must traverse children.
    pub has_dirty_descendant: bool,
    /// True means a descendant has `layout_dirty` — must traverse into children during layout.
    /// Allows skipping entire clean subtrees.
    pub has_dirty_layout_descendant: bool,
    /// The HTML parser has consumed this element as non-rendered raw content,
    /// such as a noscript handled by an active scripting host.
    pub parser_suppressed: bool,
    /// View-transition state and published embedded bitmap provenance share this byte.
    pub(crate) paint_state_flags: u8,
}

/// Shadow DOM root — holds a scoped tree and stylesheet.
#[derive(Clone, Debug)]
pub struct ShadowRoot {
    /// The shadow tree nodes (laid out/painted instead of light DOM children).
    pub children: Vec<WebCore>,
    /// Scoped stylesheet — only applies inside this shadow tree.
    pub stylesheet: crate::css::Stylesheet,
    /// Author stylesheets owned by this shadow tree, in source order.
    ///
    /// Declarative shadow DOM can contain both `<style>` and
    /// `<link rel=stylesheet>`. These are scoped to the shadow root, not the
    /// document, so the shadow cascade needs the same source-order sheet list
    /// that `Document` keeps for the light DOM.
    pub document_stylesheets: Vec<crate::types::DocumentStylesheet>,
    /// For each `document_stylesheets` source, the scoping root of a
    /// prelude-less `@scope` in it (css-cascade-6 §2.2.1): the owning
    /// `<style>`'s parent element, or the host for one directly in the
    /// root. A missing entry leaves those rules unscoped.
    pub style_scope_roots: Vec<u32>,
    /// Open (inspectable) or closed (opaque).
    pub mode: ShadowMode,
    /// The shadow root's own node id.
    ///
    /// A `ShadowRoot` IS a node in the spec — a `DocumentFragment` — and
    /// `attachShadow` returns it. Without an id it could only be named through
    /// its host, so `delegatesFocus`, `activeElement`, `adoptedStyleSheets` and
    /// the rest had nothing to hang on.
    pub node_id: u32,
    /// `shadowRoot.delegatesFocus`.
    pub delegates_focus: bool,
    /// `shadowRoot.slotAssignment` — "named" (default) or "manual".
    pub slot_assignment: SlotAssignment,
    /// `shadowRoot.clonable`.
    pub clonable: bool,
    /// `shadowRoot.serializable`.
    pub serializable: bool,
    /// `shadowRoot.adoptedStyleSheets` — the constructed sheets applied to
    /// the tree, as ids into `Document::constructed_sheets`, so a change to
    /// one sheet reaches every tree that adopted it.
    pub adopted_stylesheets: Vec<u32>,
    /// The own children (fallback content, DOM §4.2.2.1) of each slot that
    /// shows assigned nodes, by slot id, kept off the render tree while the
    /// slot's box holds the projected copies (`types/slots.rs`). DOM
    /// mutations that can change an assignment put them back first
    /// (`Document::unproject_shadow_host`), so the cascade restyles them.
    pub slot_own_children: Vec<(u32, Vec<WebCore>)>,
    /// `slot.assign()` (HTML §4.12.4): each slot's manually assigned nodes,
    /// by slot id, in assignment order. Read only when `slot_assignment` is
    /// `Manual` (`ShadowRoot::manual_assignments`).
    pub manual_slots: Vec<(u32, Vec<u32>)>,
}

impl ShadowRoot {
    /// The manually assigned nodes `types/slots.rs` projects, or `None` when
    /// slottables are assigned by name.
    pub(crate) fn manual_assignments(&self) -> Option<&[(u32, Vec<u32>)]> {
        (self.slot_assignment == SlotAssignment::Manual).then_some(self.manual_slots.as_slice())
    }
}

/// `ShadowRootInit.slotAssignment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlotAssignment {
    /// Slots are matched by the `slot` attribute.
    #[default]
    Named,
    /// Slots are assigned explicitly through `slot.assign()`.
    Manual,
}

/// Which grammar a document was built from.
///
/// The DOM's own distinction, and the only thing it changes here is whether
/// names FOLD: HTML is ASCII-case-insensitive for tag and attribute names, XML
/// is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Html,
    Xml,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShadowMode {
    Open,
    Closed,
}

impl WebCore {
    /// The computed `overlay` (css-position-4 §3.4): a transition's sample
    /// when one runs, else the UA value — `auto` while the element is in the
    /// top layer and not pending removal (`* { overlay: none !important }`
    /// plus the top-layer `overlay: auto !important`; author declarations
    /// never win).
    pub fn overlay_auto(&self) -> bool {
        self.style.effects.overlay_sample
            .unwrap_or_else(|| self.top_layer_kind.is_some_and(|kind| !kind.is_closing()))
    }

    /// css-position-4 §3.1 "rendered in the top layer": in the top layer
    /// (pending removal included) with `overlay: auto`.
    pub fn rendered_in_top_layer(&self) -> bool {
        self.top_layer_kind.is_some() && self.overlay_auto()
    }

    pub(crate) fn has_css_replacement_image(&self) -> bool {
        crate::types::checked_content_image(self).is_some()
    }

    pub(crate) fn current_content_image(&self) -> Option<&ContentImageState> {
        let state = self.content_image.as_deref()?;
        // Against the current replacement, not `rare().content`: a
        // `::before`/`::after` keeps its `content` in its template.
        let current = crate::types::checked_content_image(self)?;
        (std::sync::Arc::ptr_eq(&state.descriptor, &current) || state.descriptor.source == current.source).then_some(state)
    }

    /// Rendering excludes replaced contents; DOM/style traversal still uses
    /// effective_children so authored and shadow descendants remain intact.
    pub(crate) fn rendered_children(&self) -> &[WebCore] {
        if self.suppresses_rendered_children() { &[] } else { self.effective_children() }
    }

    /// Replaced images have no generated child boxes. Keep computed pseudo
    /// styles intact: a terminal HTML alternative can subsequently use them.
    pub(crate) fn suppresses_rendered_children(&self) -> bool {
        self.has_css_replacement_image()
            || (self.is_image_element() && !self.uses_html_image_alt_flow())
            || self.object_shows_document()
            // An iframe's content is RAWTEXT for user agents without frames
            // (HTML §4.8.5); it never renders.
            || self.tag == "iframe"
    }

    pub(crate) fn uses_html_image_alt_flow(&self) -> bool {
        self.layout.html_image_alt_flow() && self.html_image_alternative_text().is_some()
    }

    /// Alternative text is rendering input, never an authored DOM text child.
    pub(crate) fn inline_text_source(&self) -> &str {
        if self.uses_html_image_alt_flow() {
            self.html_image_alternative_text().unwrap_or(&self.text)
        } else { &self.text }
    }

    pub(crate) fn html_image_alternative_text(&self) -> Option<&str> {
        if self.tag != "img" || !self.image_load_failed || self.generated_content_image
            || self.counter_symbol_image || self.image_data.is_some() || self.svg_document.is_some()
            || self.has_css_replacement_image()
        {
            return None;
        }
        self.attributes.get("alt").map(String::as_str).filter(|text| !text.is_empty())
    }

    /// CSS replacement failures are transparent, not HTML broken-image content.
    pub(crate) fn terminal_invalid_content_image(&self) -> bool {
        if self.has_css_replacement_image() {
            return crate::types::checked_content_image(self).is_some_and(|value|
                value.image.as_ref().is_some_and(|image| image.url.is_empty()))
                || self.current_content_image().is_some_and(|image|
                    image.status == ContentImageStatus::Failed);
        }
        if self.tag != "img" || self.counter_symbol_image
            || self.image_data.is_some() || self.svg_document.is_some() {
            return false;
        }
        if self.generated_content_image {
            return self.image_load_failed
                || self.attributes.get("src").is_some_and(|source| source.trim().is_empty());
        }
        crate::html::css_content_image_source(self)
            .is_some_and(|source| source.trim().is_empty() || self.image_load_failed)
    }

    /// HTML image rendering: a terminal empty alternative, or an image with
    /// an empty source and no alt, represents nothing. Pending requests and usable preview pixels still represent image content.
    pub(crate) fn terminal_empty_image(&self) -> bool {
        self.tag == "img" && !self.has_css_replacement_image()
            && !self.counter_symbol_image
            && self.image_data.is_none() && self.svg_document.is_none()
            && match self.attributes.get("alt") {
                Some(alt) => alt.is_empty() && self.image_load_failed,
                // Chrome: without alt, an empty `src` represents nothing even
                // if srcset or a picture source made a request that failed.
                None => !self.generated_content_image
                    && self.attributes.get("src").is_some_and(|src| src.trim().is_empty()),
            }
    }

    /// Chrome: an `<img>` with neither alt nor a `src` attribute is a replaced
    /// box with a 0×0 natural size and no ratio until an image decodes, and
    /// never shows a broken-image icon.
    /// Quirks mode keeps the dimension attributes as a replaced size.
    pub(crate) fn sourceless_image(&self) -> bool {
        self.tag == "img" && self.layout.image_in_standards_mode && !self.has_css_replacement_image()
            && !self.counter_symbol_image && !self.generated_content_image
            && self.image_data.is_none() && self.svg_document.is_none()
            && !self.attributes.contains_key("src") && !self.attributes.contains_key("alt")
    }

    /// CSS Overflow 4: replaced media clips non-visible overflow without
    /// changing the author's computed value or becoming a scroll container.
    pub(crate) fn used_overflow_for_style(&self, style: &ComputedStyle) -> (Overflow, Overflow) {
        // CSS 2.1 §11.1.1 / css-overflow-3 §3.3: a body whose overflow
        // propagated to the viewport uses `visible`; the viewport reads the
        // computed value through `Document::viewport_overflow_body`.
        if self.layout.overflow_to_viewport { return (Overflow::Visible, Overflow::Visible); }
        let replaced = self.has_css_replacement_image()
            || (self.is_image_element() && !self.uses_html_image_alt_flow())
            // An inline `<svg>` is replaced content too: `overflow: hidden`
            // (its UA value), `auto` or `scroll` clip it without making it
            // a scroll container (Chrome 155; css-overflow-3 `overflow-clip-margin-svg`).
            || (self.tag == "svg" && self.svg_document.is_some())
            || matches!(self.tag.as_str(), "canvas" | "video" | "audio" | "iframe" | "embed" | "object")
                && !(self.tag == "object" && !self.is_image_element() && !self.object_shows_document())
            // A native single-line control scrolls its value itself; author
            // `overflow` never makes it a scroll container (Chrome 155 forces
            // `overflow: clip` on these inputs; checkbox, radio and range
            // keep `visible`).
            || (self.tag == "input" && !matches!(crate::html::forms::normalized_input_type(
                self.attributes.get("type").map_or("", String::as_str)), "checkbox" | "radio" | "range" | "hidden"));
        // css-tables-3 §global-style-overrides: on a table root or wrapper
        // box, `overflow` other than `visible`, `clip` or `hidden` is
        // ignored and treated as `visible`; a table is never a scroll
        // container and takes no scrollbars (Chrome 154 also reports the
        // computed value as `visible`).
        let table = matches!(style.box_.display, Display::Table | Display::InlineTable);
        let used = |value| {
            if replaced && value != Overflow::Visible { Overflow::Clip }
            else if table && matches!(value, Overflow::Scroll | Overflow::Auto) { Overflow::Visible }
            else { value }
        };
        (used(style.box_.overflow_x), used(style.box_.overflow_y))
    }

    pub(crate) fn used_overflow(&self) -> (Overflow, Overflow) {
        self.used_overflow_for_style(&self.style)
    }

    pub(crate) fn is_viewport_fixed(&self) -> bool {
        self.style.box_.position == Position::Fixed && !self.layout.fixed_captured
    }

    pub(crate) fn will_change_creates_stacking_context(&self, style: &ComputedStyle) -> bool {
        !matches!(style.box_.display, Display::None | Display::Contents)
            && (style.rare().will_change_stacking
                || (self.transform_applies() && style.effects.will_change_transform))
    }

    /// CSS Transforms applies to generated boxes, excluding non-replaced
    /// inlines and table columns. Floats and out-of-flow inlines blockify.
    /// Ruby containers and annotations are inline-level, not atomic (an
    /// `rt` is laid out as an atomic slot here, but is not one), so they
    /// take no transform (WPT `css-ruby/ruby-no-transform`).
    pub(crate) fn transform_applies(&self) -> bool {
        match self.style.box_.display {
            Display::None
            | Display::Contents
            | Display::TableColumn
            | Display::TableColumnGroup
            | Display::Ruby
            | Display::RubyText => false,
            Display::Inline => {
                self.is_atomic_inline_replaced()
                    || self.style.box_.float != Float::None
                    || matches!(self.style.box_.position, Position::Absolute | Position::Fixed)
            }
            _ => true,
        }
    }

    /// A replaced box sized like an iframe: no natural size or ratio, so the
    /// CSS 2 §10.3.2/§10.6.2 defaults (300x150) apply unless width/height
    /// (attribute hints, HTML §15.4.3) are given. HTML §15.4.1: `embed` is
    /// always a replaced element, except one with neither `src` nor `type`,
    /// which represents nothing (§4.8.6) and gets no box (WPT
    /// `embed-represent-nothing-01`; Chrome agrees). An embed naming an image
    /// takes the image path instead.
    pub(crate) fn is_frame_like_replaced(&self) -> bool {
        match self.tag.as_str() {
            "iframe" => true,
            "embed" => (self.attributes.contains_key("src") || self.attributes.contains_key("type"))
                && !self.is_image_element(),
            // HTML §15.4.1: an object representing its content navigable.
            "object" => self.object_shows_document(),
            _ => false,
        }
    }

    pub(crate) fn is_atomic_inline_replaced(&self) -> bool {
        self.has_css_replacement_image() || (self.is_image_element() && !self.uses_html_image_alt_flow())
            || self.is_frame_like_replaced()
            || matches!(
                self.tag.as_str(),
                "svg"
                    | "canvas"
                    | "video"
                    | "audio"
                    | "iframe"
                    | "input"
                    | "select"
                    | "textarea"
                    | "button"
                    | "progress"
                    | "meter"
            )
    }

    pub(crate) fn size_containment_applies(&self) -> bool {
        match self.style.box_.display {
            Display::None
            | Display::Contents
            | Display::Table
            | Display::InlineTable
            | Display::TableRow
            | Display::TableCell
            | Display::TableHeaderCell
            | Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableColumn
            | Display::TableColumnGroup
            | Display::Ruby
            | Display::RubyText => false,
            Display::Inline => {
                self.is_atomic_inline_replaced()
                    || self.style.box_.float != Float::None
                    || matches!(self.style.box_.position, Position::Absolute | Position::Fixed)
            }
            _ => true,
        }
    }

    pub(crate) fn content_visibility_applies(&self) -> bool {
        self.size_containment_applies()
    }

    pub(crate) fn layout_containment_applies(&self) -> bool {
        matches!(
            self.style.box_.display,
            Display::Table | Display::InlineTable | Display::TableCell | Display::TableHeaderCell
        ) || self.size_containment_applies()
    }

    /// css-contain-2 §4: `hidden` and `auto` also turn on layout and paint
    /// containment wherever THOSE apply, which includes tables and table
    /// cells, though size containment (and so the skipping) does not. A
    /// hidden table keeps its contents but contains its positioned
    /// descendants, as `contain: content` does (WPT css-contain
    /// `content-visibility-095`; Chrome 155).
    fn content_visibility_implies_containment(&self) -> bool {
        self.style.box_.content_visibility != ContentVisibility::Visible
            && self.layout_containment_applies()
    }

    const CAPTURED_IN_VIEW_TRANSITION: u8 = 1;
    const SCOPED_VIEW_TRANSITION_OWNER: u8 = 2;
    pub(crate) const SCOPED_VIEW_TRANSITION_INTRINSIC_HOLD: u8 = 4;
    pub(crate) const EMBEDDED_SVG_REFERENCE_FILTER_ALLOWED: u8 = 8;

    pub(crate) fn publish_embedded_bitmap(&mut self, pixels: std::sync::Arc<Vec<u8>>, width: u32, height: u32,
        allows_svg_reference_filter: bool,
    ) {
        self.image_data = Some(pixels);
        self.image_data_width = width;
        self.image_data_height = height;
        self.image_width = width;
        self.image_height = height;
        self.set_paint_state_flag(Self::EMBEDDED_SVG_REFERENCE_FILTER_ALLOWED, allows_svg_reference_filter);
    }

    pub(crate) fn embedded_svg_reference_filter_allowed(&self) -> bool {
        self.image_data.is_some() && self.paint_state_flags & Self::EMBEDDED_SVG_REFERENCE_FILTER_ALLOWED != 0
    }

    pub(crate) fn clear_embedded_svg_reference_filter_proof(&mut self) {
        self.set_paint_state_flag(Self::EMBEDDED_SVG_REFERENCE_FILTER_ALLOWED, false);
    }

    /// A captured element remains a stacking context and backdrop root
    /// until teardown, even when its authored name changes.
    pub(crate) fn captured_in_view_transition(&self) -> bool {
        self.paint_state_flags & Self::CAPTURED_IN_VIEW_TRANSITION != 0
    }

    pub(crate) fn set_captured_in_view_transition(&mut self, captured: bool) {
        self.set_paint_state_flag(Self::CAPTURED_IN_VIEW_TRANSITION, captured);
    }

    fn set_paint_state_flag(&mut self, flag: u8, enabled: bool) -> bool {
        let before = self.paint_state_flags;
        if enabled {
            self.paint_state_flags |= flag;
        } else {
            self.paint_state_flags &= !flag;
        }
        self.paint_state_flags != before
    }

    pub(crate) fn set_own_scoped_layout_containment(&mut self, enabled: bool, held_size: Option<(f32, f32)>) -> bool {
        let before = self.scoped_view_transition_intrinsic_size();
        let owner_changed = self.set_paint_state_flag(Self::SCOPED_VIEW_TRANSITION_OWNER, enabled);
        let size_changed = before != held_size;
        if size_changed {
            self.layout.rare_geometry.get_or_insert_with(Default::default).scoped_view_transition_intrinsic_size = held_size;
            self.set_paint_state_flag(Self::SCOPED_VIEW_TRANSITION_INTRINSIC_HOLD, held_size.is_some());
        }
        let changed = owner_changed || size_changed;
        if changed {
            self.layout.layout_dirty = true;
            self.layout.intrinsic_dirty = true;
            self.layout.paint_dirty = true;
        }
        changed
    }

    /// Publish used containment to the light tree and its rendered shadow
    /// projections. A plain Document clone clears all owners.
    pub(crate) fn update_scoped_layout_containment(&mut self, owner: Option<u32>, enabled: bool,
        held_size: Option<(f32, f32)>) -> bool {
        let changed = owner.is_none_or(|id| id == self.node_id)
            && self.set_own_scoped_layout_containment(enabled, held_size);
        let mut descendant_changed = false;
        for child in &mut self.children {
            descendant_changed |= child.update_scoped_layout_containment(owner, enabled, held_size);
        }
        if let Some(shadow) = &mut self.shadow_root {
            for child in &mut shadow.children {
                descendant_changed |= child.update_scoped_layout_containment(owner, enabled, held_size);
            }
            for (_, parked) in &mut shadow.slot_own_children {
                for child in parked {
                    descendant_changed |= child.update_scoped_layout_containment(owner, enabled, held_size);
                }
            }
        }
        self.has_dirty_layout_descendant |= descendant_changed;
        changed || descendant_changed
    }

    #[inline]
    pub(crate) fn has_scoped_view_transition_intrinsic_hold(&self) -> bool {
        self.paint_state_flags & Self::SCOPED_VIEW_TRANSITION_INTRINSIC_HOLD != 0
    }

    #[inline]
    pub(crate) fn scoped_view_transition_intrinsic_size(&self) -> Option<(f32, f32)> {
        if !self.has_scoped_view_transition_intrinsic_hold() { return None; }
        self.layout.rare_geometry.as_ref()?.scoped_view_transition_intrinsic_size
    }

    pub(crate) fn has_scoped_layout_containment(&self) -> bool {
        self.paint_state_flags & Self::SCOPED_VIEW_TRANSITION_OWNER != 0
            && self.layout_containment_applies()
    }

    pub(crate) fn has_containment(&self) -> bool {
        self.style.has_containment() || self.has_scoped_layout_containment()
    }

    pub(crate) fn has_layout_containment(&self) -> bool {
        self.has_scoped_layout_containment()
            || (self.style.box_.contain_layout && self.layout_containment_applies())
            || self.content_visibility_implies_containment()
    }

    pub(crate) fn has_paint_containment(&self) -> bool {
        (self.style.box_.contain_paint && self.layout_containment_applies())
            || self.content_visibility_implies_containment()
    }

    pub(crate) fn has_size_containment(&self) -> bool {
        self.size_containment_applies()
            && (self.style.box_.contain_size || self.style.container_type == ContainerType::Size
                || self.has_scoped_view_transition_intrinsic_hold())
    }

    pub(crate) fn has_width_containment(&self) -> bool {
        self.skips_contents()
            || self.has_size_containment()
            || (self.has_inline_axis_containment() && !self.inline_axis_is_vertical())
    }

    pub(crate) fn has_height_containment(&self) -> bool {
        self.skips_contents()
            || self.has_size_containment()
            || (self.has_inline_axis_containment() && self.inline_axis_is_vertical())
    }

    /// Whether the box's inline axis is the physical vertical one: a
    /// vertical writing mode, or a vertical grid laid out transposed
    /// (`BoxGroup::transposed_grid`), whose style reads `horizontal-tb`.
    pub(crate) fn inline_axis_is_vertical(&self) -> bool {
        self.style.text.writing_mode != WritingMode::HorizontalTB || self.style.box_.transposed_grid
    }

    pub(crate) fn has_inline_axis_containment(&self) -> bool {
        self.size_containment_applies()
            && (self.style.box_.contain_inline_size
                || self.style.container_type == ContainerType::InlineSize)
    }

    /// css-contain-2 §4: `hidden` always skips its contents; `auto` skips
    /// them while the box is not relevant to the user.
    pub(crate) fn skips_contents(&self) -> bool {
        match self.style.box_.content_visibility {
            ContentVisibility::Visible => false,
            ContentVisibility::Hidden => self.content_visibility_applies(),
            ContentVisibility::Auto => {
                !self.layout.content_visibility_relevant && self.content_visibility_applies()
            }
        }
    }

    /// The height an `overflow-y: auto` box's content must exceed to show
    /// a vertical scrollbar: the content box less the horizontal bar when
    /// that bar shows without the vertical one (`overflow-x: scroll`, or an
    /// `auto` bar whose content overflows even the full width less any
    /// stable gutter). Two `auto` bars thus settle as Chrome's relayout
    /// loop settles them (css-overflow-3 §3): a horizontal bar that appears
    /// first shortens the port and can bring in the vertical one, and a
    /// vertical bar that appears first narrows the port the horizontal one
    /// is judged against (`horizontal_scrollbar_height`), so at most one
    /// extra relayout (`block::layout_block_with_fc`) reaches the fixpoint.
    pub(crate) fn vertical_overflow_threshold(&self) -> f32 {
        let sbw = self.style.scrollbar_width_px();
        let vertical = self.style.text.writing_mode != WritingMode::HorizontalTB;
        let shown = sbw > 0.0 && self.reserves_horizontal_scrollbar() && match self.used_overflow().0 {
            Overflow::Scroll => true,
            Overflow::Auto if !vertical => {
                let (left, right) = self.style.scrollbar_gutter_edges(false);
                let gutters = (left as u8 + right as u8) as f32 * sbw;
                self.layout.scroll_width > self.layout.content_rect.w - gutters
            }
            _ => false,
        };
        // A vertical box's stable inline-axis gutters are not counted: its
        // inline content does not lay out between them yet, so they must
        // not turn content that fits into vertical overflow (WPT
        // css-overflow `overflow-auto-scrollbar-gutter-intrinsic-002`).
        self.layout.content_rect.h - if shown { sbw } else { 0.0 }
    }

    /// The physical top and bottom space a vertical box's layout reserves
    /// on its inline axis: an always-present (`overflow-x: scroll`) bar or
    /// a stable bottom gutter, and a `both-edges` top gutter
    /// (`ComputedStyle::inline_axis_stable_gutters`). An `auto` bar only
    /// shortens the scrollport (`horizontal_scrollbar_height`). Zero in
    /// horizontal-tb, whose bar `block::layout_block` handles as block-axis
    /// space.
    pub(crate) fn vertical_mode_inline_gutters(&self) -> (f32, f32) {
        self.vertical_mode_inline_gutters_with(false)
    }

    /// Whether a vertical box's `overflow-x: auto` bar is shown: its laid-out
    /// in-flow content overflows the scrollport along the block axis
    /// (physical x). Read after layout; the block pass decides it from its
    /// first pass (`block::layout_block_with_fc`) and hands the answer to
    /// `vertical_mode_inline_gutters_with`.
    pub(crate) fn auto_inline_bar_shown(&self) -> bool {
        self.style.text.writing_mode != WritingMode::HorizontalTB
            && self.used_overflow().0 == Overflow::Auto
            && self.style.scrollbar_width_px() > 0.0
            && self.reserves_horizontal_scrollbar()
            && self.layout.scroll_width > self.scrollport_content_width() + 0.5
    }

    /// The inline-axis gutters with the `overflow-x: auto` bar's presence
    /// given (`auto_bar`): the bar crosses the inline axis at the bottom
    /// and takes its space from the children's inline size, as an
    /// always-present one does (CSS 2.1 §11.1.1).
    pub(crate) fn vertical_mode_inline_gutters_with(&self, auto_bar: bool) -> (f32, f32) {
        let sbw = self.style.scrollbar_width_px();
        if self.style.text.writing_mode == WritingMode::HorizontalTB || sbw <= 0.0
            || !self.reserves_horizontal_scrollbar()
            || matches!(self.used_overflow().0, Overflow::Visible | Overflow::Clip)
        {
            return (0.0, 0.0);
        }
        let (top, bottom) = self.style.inline_axis_stable_gutters();
        let bottom = bottom || self.used_overflow().0 == Overflow::Scroll
            || (auto_bar && self.used_overflow().0 == Overflow::Auto);
        (if top { sbw } else { 0.0 }, if bottom { sbw } else { 0.0 })
    }

    pub(crate) fn scrollbar_gutter_widths(&self) -> (f32, f32) {
        let (_, overflow_y) = self.used_overflow();
        if overflow_y == Overflow::Clip { return (0.0, 0.0); }
        let show_vertical = overflow_y == Overflow::Scroll
            || (overflow_y == Overflow::Auto
                && self.layout.scroll_height > self.vertical_overflow_threshold());
        let (left, right) = self.style.scrollbar_gutter_edges(show_vertical);
        let width = self.style.scrollbar_width_px();
        (
            if left { width } else { 0.0 },
            if right { width } else { 0.0 },
        )
    }

    /// Block-axis space the horizontal scrollbar takes from the bottom of
    /// the padding box (CSS 2.1 §11.1.1: between the inner border edge and
    /// the outer padding edge). Shown for `overflow-x: scroll`, and for
    /// `auto` once the content overflows the scrollport's width. Matches the
    /// `show_horizontal` test that paints the bar.
    pub(crate) fn horizontal_scrollbar_height(&self) -> f32 {
        let sbw = self.style.scrollbar_width_px();
        if sbw <= 0.0 || !self.reserves_horizontal_scrollbar() {
            return 0.0;
        }
        let shown = match self.used_overflow().0 {
            Overflow::Scroll => true,
            // A vertical box's `auto` bar shows for block-axis overflow; its
            // block children are laid out again above it
            // (`block::layout_block_with_fc`), so it shortens the scrollport.
            Overflow::Auto if self.style.text.writing_mode != WritingMode::HorizontalTB =>
                self.auto_inline_bar_shown(),
            // Flex and grid containers narrow their items for the vertical
            // bar (`layout::flex::flex_scrollbar_space`,
            // `layout::grid::layout_grid`), so they measure against the
            // scrollport like blocks.
            Overflow::Auto => self.layout.scroll_width > if self.lays_out_items_without_gutter()
                && !(matches!(self.used_display(), Display::Flex | Display::InlineFlex
                    | Display::Grid | Display::InlineGrid)
                    && self.style.text.writing_mode == WritingMode::HorizontalTB) {
                self.layout.content_rect.w
            } else {
                self.scrollport_content_width()
            },
            _ => false,
        };
        if shown { sbw } else { self.vertical_mode_inline_gutters().1 }
    }

    /// Whether the horizontal scrollbar's block-axis space is reserved at
    /// all: for horizontal-tb block containers, whose auto heights grow to
    /// make room for it; for flex containers with an `overflow-x: scroll`
    /// or `auto` bar, which grow an auto height for it the same way
    /// (`flex::flex_scrollbar_space`); and for grid containers with an
    /// `overflow-x: scroll` bar or a fixed `height`, whose scrollport only
    /// shortens. Elsewhere the bar overlays the content as before, rather
    /// than shortening a scrollport whose box never grew. In a vertical
    /// writing mode the bar crosses the inline axis instead: a vertical
    /// block container lays its children out in the inline size above an
    /// `overflow-x: scroll` bar and grows an auto height for it
    /// (`block::finish_block_pass`, `layout::auto_block_size_scrollbar`).
    pub(crate) fn reserves_horizontal_scrollbar(&self) -> bool {
        if self.style.text.writing_mode != WritingMode::HorizontalTB {
            return self.used_display() != Display::Inline && !self.layout.is_document_element
                && (!self.lays_out_items_without_gutter()
                    // A flex container lays its items out above the bar in
                    // any writing mode (`flex::flex_scrollbar_space`), under
                    // the horizontal-tb rule below.
                    || (matches!(self.used_display(), Display::Flex | Display::InlineFlex)
                        && (matches!(self.used_overflow().0, Overflow::Scroll | Overflow::Auto)
                            || (!self.style.box_.height.is_auto()
                                && !matches!(self.style.box_.height, crate::types::CssLength::Percent(_))))));
        }
        self.used_display() != Display::Inline && !self.layout.is_document_element
            && (!self.lays_out_items_without_gutter()
                // A flex container lays its items out above an
                // `overflow-x: scroll` bar, or a shown `auto` one
                // (`flex::settle_flex_auto_bars`), and grows an auto height
                // for it (`flex::flex_scrollbar_space`; Chrome 157: a 100px
                // `overflow: auto` row holding 120px of 40px items is 54px
                // tall, WPT css-flexbox `scrollbars-auto`).
                || (matches!(self.used_display(), Display::Flex | Display::InlineFlex)
                    && matches!(self.used_overflow().0, Overflow::Scroll | Overflow::Auto))
                // So does a grid container (`grid::scrollbar_gutters`).
                || (matches!(self.used_display(), Display::Grid | Display::InlineGrid)
                    && self.used_overflow().0 == Overflow::Scroll)
                || (!matches!(self.used_display(), Display::Table | Display::InlineTable)
                    && !self.style.box_.height.is_auto()
                    && !matches!(self.style.box_.height, crate::types::CssLength::Percent(_))))
    }

    /// Flex, grid and table containers do not yet narrow their items for a
    /// vertical scrollbar gutter, so their horizontal overflow is measured
    /// against the whole content box, gutter included.
    pub(crate) fn lays_out_items_without_gutter(&self) -> bool {
        matches!(self.used_display(), Display::Flex | Display::InlineFlex | Display::Grid
            | Display::InlineGrid | Display::Table | Display::InlineTable)
    }

    /// The scrollport: the padding box less the scrollbars and gutters
    /// (css-overflow-3 §2), which scroll snapping aligns against.
    pub(crate) fn scrollport_rect(&self) -> Rect {
        let (left, right) = self.scrollbar_gutter_widths();
        let pr = self.layout.padding_rect;
        let top = self.vertical_mode_inline_gutters().0;
        Rect::new(pr.x + left, pr.y + top, (pr.w - left - right).max(0.0),
            (pr.h - top - self.horizontal_scrollbar_height()).max(0.0))
    }

    /// The scrollport's content-box height: the content box less the
    /// horizontal scrollbar (`horizontal_scrollbar_height`).
    pub(crate) fn scrollport_content_height(&self) -> f32 {
        (self.layout.content_rect.h - self.vertical_mode_inline_gutters().0 - self.horizontal_scrollbar_height()).max(0.0)
    }

    pub(crate) fn scrollport_content_width(&self) -> f32 {
        let (left, right) = self.scrollbar_gutter_widths();
        (self.layout.content_rect.w - left - right).max(0.0)
    }

    /// Physical axes whose scroll origin is the right or bottom edge.
    ///
    /// css-overflow-3 §2.2 and cssom-view-1 §6: the scroll origin is the
    /// block-start/inline-start corner, so a `vertical-rl` scroller overflows
    /// to the left and an inline-start-bottom one upward, and their offsets
    /// run negative. Chrome 154 agrees (`scrollLeft` ∈ [-overflow, 0]).
    /// Horizontal `rtl` has its inline start on the right, so it overflows to
    /// the left the same way (Chrome 154: a 500px child of a 200px rtl
    /// scroller sits at x=-300 and `scrollLeft` runs over [-300, 0]).
    ///
    /// Single-line inputs still use a left origin in horizontal `rtl`.
    /// A textarea uses the same scroll origin as its laid-out paragraphs.
    pub(crate) fn scroll_origin_reversed(&self) -> (bool, bool) {
        let mode = self.style.text.writing_mode;
        let inline_start = crate::types::logical::inline_start_side(mode, self.style.text.direction);
        let rtl_inline = inline_start == PhysicalSide::Right && self.tag != "input";
        let (mut x, mut y) = (
            crate::types::logical::block_start_side(mode) == PhysicalSide::Right || rtl_inline,
            inline_start == PhysicalSide::Bottom,
        );
        // A reversed flex direction moves the scroll origin to the main-end
        // edge (Chrome 154; WPT css-backgrounds `local-attachment-flex-row-
        // reverse-scroll`: `scrollLeft` runs negative, and `rtl` with
        // `row-reverse` cancels out to a left origin).
        if matches!(self.used_display(), Display::Flex | Display::InlineFlex) {
            let horizontal = mode == crate::types::WritingMode::HorizontalTB;
            match self.style.layout.flex_direction {
                crate::types::FlexDirection::RowReverse => if horizontal { x = !x } else { y = !y },
                crate::types::FlexDirection::ColumnReverse => if horizontal { y = !y } else { x = !x },
                _ => {}
            }
        }
        // css-grid-3 §4.1: `fill-reverse` stacks items from the stacking
        // axis's end, so they overflow towards its start and the scroll
        // origin moves to the end edge (Chrome 155; WPT css-grid
        // `grid-lanes/overflow/grid-lanes-overflow-reverse-001`, first four
        // boxes). `track-reverse` does the same in the grid axis: overflowing
        // lanes end at the end edge (`grid_lanes` shifts them there), and
        // lanes that fit stay put, so an item overflowing their end is
        // clipped (WPT `grid-lanes-overflow-reverse-002`, `column-track-
        // reverse-one-item`).
        if self.style.box_.grid_lanes && matches!(self.used_display(), Display::Grid | Display::InlineGrid) {
            let direction = self.style.rare().grid_lanes_direction;
            let columns = crate::layout::grid::grid_lanes::lane_columns(&self.style);
            // Column lanes of a horizontal box stack along y.
            let stack_y = columns == (mode == crate::types::WritingMode::HorizontalTB);
            if direction.fill_reverse { if stack_y { y = !y } else { x = !x } }
            if direction.track_reverse { if stack_y { x = !x } else { y = !y } }
        }
        (x, y)
    }

    /// Signed `scrollLeft` range for a scroller of this scrollport width.
    pub(crate) fn scroll_range_x(&self, scrollport_w: f32) -> (f32, f32) {
        let span = (self.layout.scroll_width - scrollport_w).max(0.0);
        if self.scroll_origin_reversed().0 { (0.0 - span, 0.0) } else { (0.0, span) }
    }

    /// Signed `scrollTop` range for a scroller of this scrollport height.
    pub(crate) fn scroll_range_y(&self, scrollport_h: f32) -> (f32, f32) {
        let span = (self.layout.scroll_height - scrollport_h).max(0.0);
        if self.scroll_origin_reversed().1 { (0.0 - span, 0.0) } else { (0.0, span) }
    }

    /// Everything a SELECTOR can match on that is not an attribute.
    ///
    /// ⛔ The style-sharing key used to be `(parent, tag, attributes)`, on the
    /// stated premise that *"the attributes ARE the element as far as a
    /// selector is concerned"*. They are not. `:modal`, `:popover-open`,
    /// `:checked`, `:indeterminate`, `:focus` and `:in-range` all read the BOX,
    /// and two elements identical in tag and attributes can differ in every one
    /// of them — so the second was handed the first one's style and the rule
    /// vanished. Two `<dialog open>`s, one `show()`n and one `showModal()`ed,
    /// computed the same `position`.
    ///
    /// ⛔ Keep this in step with the `ctx.html_box` reads in `css/matching.rs`.
    /// A state the matcher reads and this does not is a silently dropped rule,
    /// which is exactly how the three holes before it looked. `:empty` is
    /// deliberately absent — sharing already requires a leaf.
    pub fn selector_state_key(&self, focused_box: u32) -> String {
        format!(
            "{:?}|{}|{}|{}|{}|{}|{}",
            self.top_layer_kind,
            self.checkedness,
            self.selectedness,
            self.value_state.as_deref().unwrap_or(""),
            self.data
                .get("indeterminate")
                .map(String::as_str)
                .unwrap_or(""),
            self.autofilled,
            self.node_id != 0 && self.node_id == focused_box,
        )
    }
}
