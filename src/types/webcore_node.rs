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
                .unwrap_or(&style.background_image_url),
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

    pub fn set_svg_with_source(&mut self, index: usize, image: RetainedSvgMaskSource, source: String) {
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
    /// The current element image request ended in failure, not pending work.
    pub(crate) image_load_failed: bool,
    /// CSS counter symbols use a 1em default object size and transparent failure.
    pub(crate) counter_symbol_image: bool,
    /// Anonymous image box produced by CSS generated content, not HTML markup.
    pub(crate) generated_content_image: bool,
    pub image_data_width: u32,
    pub image_data_height: u32,
    pub image_width: u32,
    pub image_height: u32,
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
    pub svg_document: Option<crate::svg::SvgDocument>,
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
    /// The HTML parser has consumed this element as non-rendered raw content
    /// (a script, or a noscript handled by an active scripting host).
    pub parser_suppressed: bool,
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
    /// `shadowRoot.adoptedStyleSheets` — constructed sheets applied to the
    /// tree, kept as their source text.
    pub adopted_stylesheets: Vec<String>,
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
    pub(crate) fn has_css_replacement_image(&self) -> bool {
        crate::types::checked_content_image(self).is_some()
    }

    pub(crate) fn current_content_image(&self) -> Option<&ContentImageState> {
        let state = self.content_image.as_deref()?;
        (state.descriptor.source.as_ref() == self.style.rare().content.trim()
            && self.has_css_replacement_image()).then_some(state)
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
    }

    pub(crate) fn uses_html_image_alt_flow(&self) -> bool {
        self.layout.html_image_alt_flow && self.html_image_alternative_text().is_some()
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

    /// HTML image rendering: a terminal empty alternative represents nothing.
    /// Pending requests and usable preview pixels still represent image content.
    pub(crate) fn terminal_empty_image(&self) -> bool {
        self.tag == "img" && !self.has_css_replacement_image()
            && !self.counter_symbol_image && self.image_load_failed
            && self.image_data.is_none() && self.svg_document.is_none()
            && self.attributes.get("alt").is_some_and(|alt| alt.is_empty())
    }

    /// CSS Overflow 4: replaced media clips non-visible overflow without
    /// changing the author's computed value or becoming a scroll container.
    pub(crate) fn used_overflow_for_style(&self, style: &ComputedStyle) -> (Overflow, Overflow) {
        let replaced = self.has_css_replacement_image()
            || (self.is_image_element() && !self.uses_html_image_alt_flow())
            || matches!(self.tag.as_str(), "canvas" | "video" | "audio" | "iframe");
        let used = |value| {
            if replaced && value != Overflow::Visible { Overflow::Clip } else { value }
        };
        (used(style.overflow_x), used(style.overflow_y))
    }

    pub(crate) fn used_overflow(&self) -> (Overflow, Overflow) {
        self.used_overflow_for_style(&self.style)
    }

    pub(crate) fn is_viewport_fixed(&self) -> bool {
        self.style.position == Position::Fixed && !self.layout.fixed_captured
    }

    pub(crate) fn will_change_creates_stacking_context(&self, style: &ComputedStyle) -> bool {
        !matches!(style.display, Display::None | Display::Contents)
            && (style.rare().will_change_stacking
                || (self.transform_applies() && style.will_change_transform))
    }

    /// CSS Transforms applies to generated boxes, excluding non-replaced
    /// inlines and table columns. Floats and out-of-flow inlines blockify.
    pub(crate) fn transform_applies(&self) -> bool {
        match self.style.display {
            Display::None
            | Display::Contents
            | Display::TableColumn
            | Display::TableColumnGroup => false,
            Display::Inline => {
                self.is_atomic_inline_replaced()
                    || self.style.float != Float::None
                    || matches!(self.style.position, Position::Absolute | Position::Fixed)
            }
            _ => true,
        }
    }

    pub(crate) fn is_atomic_inline_replaced(&self) -> bool {
        self.has_css_replacement_image() || (self.is_image_element() && !self.uses_html_image_alt_flow())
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
        match self.style.display {
            Display::None
            | Display::Contents
            | Display::Table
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
                    || self.style.float != Float::None
                    || matches!(self.style.position, Position::Absolute | Position::Fixed)
            }
            _ => true,
        }
    }

    pub(crate) fn content_visibility_applies(&self) -> bool {
        self.size_containment_applies()
    }

    pub(crate) fn layout_containment_applies(&self) -> bool {
        matches!(
            self.style.display,
            Display::Table | Display::TableCell | Display::TableHeaderCell
        ) || self.size_containment_applies()
    }

    fn content_visibility_implies_containment(&self) -> bool {
        self.style.content_visibility != ContentVisibility::Visible
            && self.content_visibility_applies()
    }

    pub(crate) fn has_layout_containment(&self) -> bool {
        (self.style.contain_layout && self.layout_containment_applies())
            || self.content_visibility_implies_containment()
    }

    pub(crate) fn has_paint_containment(&self) -> bool {
        (self.style.contain_paint && self.layout_containment_applies())
            || self.content_visibility_implies_containment()
    }

    pub(crate) fn has_size_containment(&self) -> bool {
        self.size_containment_applies()
            && (self.style.contain_size || self.style.container_type == ContainerType::Size)
    }

    pub(crate) fn has_width_containment(&self) -> bool {
        self.skips_contents()
            || self.has_size_containment()
            || (self.has_inline_axis_containment()
                && self.style.writing_mode == WritingMode::HorizontalTB)
    }

    pub(crate) fn has_height_containment(&self) -> bool {
        self.skips_contents()
            || self.has_size_containment()
            || (self.has_inline_axis_containment()
                && self.style.writing_mode != WritingMode::HorizontalTB)
    }

    fn has_inline_axis_containment(&self) -> bool {
        self.size_containment_applies()
            && (self.style.contain_inline_size
                || self.style.container_type == ContainerType::InlineSize)
    }

    pub(crate) fn skips_contents(&self) -> bool {
        self.style.content_visibility == ContentVisibility::Hidden
            && self.content_visibility_applies()
    }

    pub(crate) fn scrollbar_gutter_widths(&self) -> (f32, f32) {
        let (_, overflow_y) = self.used_overflow();
        if overflow_y == Overflow::Clip { return (0.0, 0.0); }
        let show_vertical = overflow_y == Overflow::Scroll
            || (overflow_y == Overflow::Auto
                && self.layout.scroll_height > self.layout.content_rect.h);
        let (left, right) = self.style.scrollbar_gutter_edges(show_vertical);
        let width = self.style.scrollbar_width_px();
        (
            if left { width } else { 0.0 },
            if right { width } else { 0.0 },
        )
    }

    pub(crate) fn scrollport_content_width(&self) -> f32 {
        let (left, right) = self.scrollbar_gutter_widths();
        (self.layout.content_rect.w - left - right).max(0.0)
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
