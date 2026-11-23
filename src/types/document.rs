//! The `Document` itself — the struct, its clone and default, and the
//! node-path lookup.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The root document: box tree + stylesheet + metadata.
/// Which popup an element opens on activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerKind {
    Color,
    Calendar,
    Month,
    Time,
}

impl PickerKind {
    pub(crate) const FRAME_INSET_PX: f32 = 4.0;
}

#[derive(Clone, Copy, Debug)]
pub enum ScrollMotionPhase {
    Animation,
    WheelGesture { origin_x: f32, origin_y: f32 },
}

#[derive(Clone, Debug)]
pub struct SmoothScrollState {
    pub element_id: u32,
    pub start_x: f32,
    pub start_y: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub start_time: std::time::Instant,
    pub duration: std::time::Duration,
    pub phase: ScrollMotionPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingImageTarget {
    ContentImage,
    Element,
    ElementFallback,
    SvgReference,
    Background,
    BackgroundLayer(usize),
    Mask,
    MaskLayer(usize),
    /// A float's `shape-outside: url(…)` image (css-shapes-1 §6); its pixels
    /// stay in the decoded-image cache, where float layout reads them.
    ShapeOutside,
    /// A `::first-line` background `url()` image (css-pseudo-4 §3.1). The
    /// pseudo-element has no box to hold pixels, so they stay in the
    /// decoded-image cache, where first-line paint reads them.
    FirstLine,
    /// An image paint reads by URL from the decoded-image cache, with no
    /// node holding its pixels: a `cross-fade()` input (css-images-4 §2.6)
    /// of a background or of a box's `content`. Remote, `data:` and local
    /// inputs all decode on the resource workers; paint and layout only
    /// look them up (`images::paint_image_ready`,
    /// `images::cross_fade_natural_size`).
    PaintInput,
    /// A `cursor` image (css-ui-4 §6.1); the pixels stay in the
    /// decoded-image cache, where `BrowserView::cursor_image_at` reads them.
    Cursor,
}

#[derive(Clone)]
pub enum PendingImageResult {
    SvgPaint {
        owner: u32,
        gradient: Box<crate::svg::paint_fetch::AuthorizedSvgPaint>,
    },
    Dimensions {
        node_id: u32,
        path: Vec<usize>,
        target: PendingImageTarget,
        url: String,
        width: u32,
        height: u32,
    },
    Loaded {
        node_id: u32,
        path: Vec<usize>,
        target: PendingImageTarget,
        url: String,
        decoded: crate::html::DecodedImage,
    },
    Preview {
        node_id: u32,
        path: Vec<usize>,
        target: PendingImageTarget,
        url: String,
        decoded: crate::html::DecodedImage,
    },
    Failed {
        node_id: u32,
        path: Vec<usize>,
        target: PendingImageTarget,
        url: String,
        error: String,
    },
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StylesheetUpdateKind {
    Fragment,
    Replace,
}

pub struct PendingStylesheetResult {
    pub slot: usize,
    pub url: String,
    pub sheet: crate::css::Stylesheet,
    pub media: String,
    pub kind: StylesheetUpdateKind,
    /// Worker-prepared author and slot copies; `sheet` remains the URL copy.
    #[doc(hidden)]
    pub prepared: Option<(crate::css::Stylesheet, crate::css::Stylesheet)>,
    /// Parsed inline source and its captured base; `sheet` is the owned author copy.
    #[doc(hidden)]
    pub inline_source: Option<(Arc<str>, String, Arc<crate::css::Stylesheet>)>,
}

impl PendingStylesheetResult {
    pub fn fragment(
        slot: usize,
        url: String,
        sheet: crate::css::Stylesheet,
        media: String,
    ) -> Self {
        Self {
            slot,
            url,
            sheet,
            media,
            kind: StylesheetUpdateKind::Fragment,
            prepared: None,
            inline_source: None,
        }
    }

    pub fn replace(slot: usize, url: String, sheet: crate::css::Stylesheet, media: String) -> Self {
        Self {
            slot,
            url,
            sheet,
            media,
            kind: StylesheetUpdateKind::Replace,
            prepared: None,
            inline_source: None,
        }
    }

    pub(crate) fn prepare_owned_copies(&mut self) {
        if self.prepared.is_none() {
            let _profile_prepare = crate::profile::span(crate::profile::Phase::CssHandoffPrepare);
            self.prepared = Some((self.sheet.clone(), self.sheet.clone()));
        }
    }
}

impl From<(usize, String, crate::css::Stylesheet, String)> for PendingStylesheetResult {
    fn from((slot, url, sheet, media): (usize, String, crate::css::Stylesheet, String)) -> Self {
        Self::fragment(slot, url, sheet, media)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingImagePoll {
    pub loaded_any: bool,
    pub needs_relayout: bool,
    pub paint_rects: Vec<Rect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimatedImageTick {
    pub changed_any: bool,
    pub paint_rects: Vec<Rect>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DocumentStylesheet {
    Inline { css: Arc<str>, media: String },
    Linked { href: String, media: String },
}

#[derive(Clone)]
pub(crate) struct CachedInlineStylesheet {
    pub source: Arc<str>,
    pub base_url: String,
    pub sheet: Arc<Stylesheet>,
}

pub struct Document {
    pub root: WebCore,
    pub custom_elements: super::CustomElementRegistry,
    pub stylesheet: Stylesheet,
    pub title: String,
    pub base_url: String,
    /// Current document URL when navigation differs from its resource base.
    pub(crate) navigation_url: Option<String>,
    pub(crate) document_hidden: bool,

    // ── Arena-based DOM (bridge period: mirrors WebCore tree) ────────────────
    /// Arena-based DOM tree with stable NodeId identity.
    /// During the bridge period, this mirrors the WebCore tree structure.
    pub arena: DomArena,
    /// Next node_id to assign (monotonically increasing counter).
    pub next_node_id: u32,
    /// Bridge lookup: set of known node_ids in the tree.
    /// O(1) node lookup index: node_id → raw pointer into the WebCore tree.
    /// A node's PATH from the root — the child index at each level.
    ///
    /// ⛔ This held `*const WebCore` and was UNSOUND. Its safety comment said
    /// the pointers were "valid because the tree hasn't been mutated since
    /// `rebuild_node_index()` was called" — an invariant nothing enforced.
    /// `append_child` pushes to `parent.children`, the `Vec` reallocates, and
    /// every cached pointer into it dangles; the next `get_box_by_id`
    /// dereferenced one. Demonstrated by comparing the cached address against
    /// a fresh walk, without dereferencing either.
    ///
    /// A path cannot dangle. A stale one leads to the wrong node or to none,
    /// and the id is re-checked on arrival, so the answer is `None` rather
    /// than undefined. `arenaplan.md` item 4 removes the need for it entirely:
    /// once the payload is in arena-indexed arrays, a `NodeId` IS the index.
    pub node_index: HashMap<u32, Vec<u32>>,
    /// Which grammar this document was built from — HTML or XML.
    ///
    /// The difference the DOM actually draws is CASE. An HTML document
    /// ASCII-lowercases tag and attribute names, so `createElement("DIV")`
    /// makes a `div` and `getAttribute("HREF")` finds `href`; an XML document
    /// is case-sensitive, where `<Rect>` and `<rect>` are two elements.
    ///
    /// Everything webcore parses is HTML, so this only becomes anything other
    /// than `Html` when a caller asks for an XML document explicitly.
    pub kind: DocumentKind,
    /// Separated layout data indexed by node_id (bridge: duplicates WebCore geometry).
    pub layout_store: crate::layout::layout_box::LayoutStore,
    /// Nodes created by dom_create_element/dom_create_text that haven't been
    /// inserted into the WebCore tree yet. Consumed by dom_append_child/dom_insert_before.
    pub pending_nodes: HashMap<u32, WebCore>,
    /// `<template>` contents (HTML §4.12.3), keyed by content fragment id
    /// (`DomArena::template_content_of` maps template → fragment). Kept apart
    /// from `pending_nodes` on purpose: a content fragment belongs to the
    /// template's inert contents owner document, so nothing that treats
    /// detached nodes as live (image fetches, custom element upgrades, style)
    /// may see it. DOM APIs reach it through `find_webcore`.
    pub(crate) template_contents: HashMap<u32, WebCore>,
    /// URLs from `<link rel="stylesheet" href="...">` tags in `<head>`.
    /// Populated by the parser so the host can fetch and merge external CSS.
    /// External stylesheets from `<link rel="stylesheet">` tags: (href, media).
    /// The `media` string (e.g. "print", "screen", "") is preserved so that
    /// print-only sheets can be skipped for screen rendering but kept for future
    /// print support.
    pub linked_stylesheets: Vec<(String, String)>,
    /// All author stylesheets in document order (both `<link>` and `<style>`).
    pub document_stylesheets: Vec<DocumentStylesheet>,
    pub(crate) inline_stylesheet_cache: HashMap<usize, CachedInlineStylesheet>,
    pub(crate) async_inline_stylesheet_slots: HashSet<usize>,
    pub(crate) async_inline_stylesheet_requests: HashMap<usize, (Arc<str>, String)>,
    /// Styles created through DOM APIs, mapped to their author-sheet slots.
    pub(crate) dynamic_style_slots: HashMap<u32, Option<usize>>,
    /// Parser-created `<style>` elements by their inline author-sheet slot
    /// (slot → owner element): a prelude-less `@scope` in one scopes to the
    /// owner's parent (`Document::scope_inline_slot_sheet`).
    pub(crate) parser_style_slots: HashMap<usize, u32>,
    /// A script-created `<style>` got a slot whose owner is not last in
    /// tree order, so the author slots no longer cascade in slot order
    /// (`author_slot_cascade_order`). False for parser-ordered slots.
    pub(crate) style_slots_out_of_order: bool,
    /// The CSSOM disabled flag (cssom-1 §6.1) of each author sheet, by its
    /// slot. Slots are never removed or renumbered, so a slot names one
    /// sheet; a `<style>` whose text changes gets a new sheet and its slot
    /// leaves this set. A disabled sheet stays in `document.styleSheets`
    /// but does not apply (`Document::author_slot_applies`).
    pub(crate) disabled_style_slots: HashSet<usize>,
    /// The document's ResizeObservers (Resize Observer §3.4.1); `None`
    /// until the first `new ResizeObserver`.
    pub(crate) resize_observers: Option<Box<crate::dom::resize_observer::ResizeObservers>>,
    /// The CSSOM disabled flag of shadow-tree sheets, by owner element:
    /// owner → (its shadow host, the owner's text when disabled). Shadow
    /// sheet lists are re-collected from the tree, so the owner names the
    /// sheet; new text is a new sheet (the text no longer matches), and an
    /// owner that left its tree drops out at its host's next resync.
    pub(crate) disabled_shadow_style_owners: HashMap<u32, (u32, Arc<str>)>,
    /// Constructed `CSSStyleSheet`s (CSSOM §6.1.2, constructed flag set),
    /// by id: the one engine object each `adoptedStyleSheets` entry names
    /// (`ShadowRoot::adopted_stylesheets`).
    pub(crate) constructed_sheets: crate::dom::cssom_sheets::ConstructedSheets,
    /// The CSSOM declaration block last written to each element's `style`,
    /// keyed by the exact attribute text it produced. CSSOM reuses it while
    /// the attribute still equals that text, keeping state the attribute
    /// cannot carry (a longhand set in place over a pending shorthand).
    pub(crate) inline_declaration_blocks: HashMap<u32, (String, crate::dom::InlineDeclarationBlock)>,
    /// Live `MediaQueryList`s from `matchMedia()`, in creation order.
    pub(crate) media_query_lists: Vec<crate::dom::api::MediaQueryListState>,
    /// Linked author stylesheet fragments that have arrived from background
    /// fetches, keyed by their resolved URL. Exact/document-order loading
    /// rebuilds the CSSOM from `document_stylesheets` so late sheets keep
    /// cascade semantics instead of fetch-completion order.
    pub loaded_linked_stylesheets: HashMap<String, crate::css::Stylesheet>,
    /// Linked author stylesheet fragments keyed by their document stylesheet
    /// slot. This is the browser-facing storage: fetches may finish in any
    /// order, but the cascade consumes slots in source order.
    pub loaded_stylesheet_slots: HashMap<usize, crate::css::Stylesheet>,
    /// Preserve author stylesheet order when linked sheets arrive out of order.
    /// The browser coalesces ready fragments per frame; parsed inline sheets
    /// are reused across document-order rebuilds.
    pub preserve_stylesheet_document_order: bool,
    pub editor: Editor,
    /// Drawing state for the document's `<canvas>` elements, keyed by node id.
    /// The pixels stay on the element in `WebCore::image_data`; this is what
    /// persists between two calls from a page. See `canvas::CanvasSurfaces`.
    pub canvas_surfaces: crate::canvas::CanvasSurfaces,
    /// Playback state for `<audio>` and `<video>` elements, keyed by node id.
    pub media_states: MediaStateMap,
    /// NodeId-based event system with capture/bubble phases.
    pub event_targets: crate::dom::events::EventTargetMap,
    /// Viewport scroll position in logical pixels (managed by Renderer::render).
    pub scroll_x: f32,
    pub scroll_y: f32,
    /// Per-scrollport explicit scroll generations, excluding layout corrections.
    pub(crate) scroll_action_serial: HashMap<u32, u64>,
    /// Scroll offsets anchored boxes were compensated for at the last layout
    /// (css-anchor-position-1 §2.5), keyed by query box.
    pub(crate) anchor_scroll_deps: Vec<(u32, crate::layout::anchor_position::ScrollDep)>,
    /// Showing popovers opened by a `popovertarget` button → that button,
    /// the popover's invoker (HTML §6.12.2) and implicit anchor
    /// (css-anchor-position-1 §2.1). Entries of hidden popovers are ignored.
    pub(crate) popover_invokers: HashMap<u32, u32>,
    /// Scroll offsets the last animation sample read for scroll-driven
    /// timelines; a change requests another sample.
    pub(crate) timeline_scrolls: Vec<crate::types::TimelineScroll>,
    /// Active scrollbar drag state (None when not dragging).
    pub scrollbar_drag: Option<ScrollbarDrag>,
    pub resize_drag: Option<ResizeDrag>,
    /// Currently hovered element (node_id, 0 if none).
    pub hovered_box: u32,
    /// Suppresses the next hover change after a hover-triggered relayout.
    /// Prevents feedback loops: hover opens dropdown → layout changes →
    /// re-hit-test finds different element → dropdown closes → repeat.
    pub hover_suppress_count: u8,
    /// Currently active (pressed) element (node_id, 0 if none).
    pub active_box: u32,
    /// Currently focused element (node_id, 0 if none).
    pub focused_box: u32,
    /// Element hit on last MouseDown — used to fire Click on MouseUp if same target.
    pub mousedown_target: u32,
    /// Accepted primary click awaiting the browser's navigation/submission default action.
    pub(crate) pointer_activation_target: Option<u32>,
    pub(crate) pointer_snapshot: Option<crate::types::input_mouse::PointerSnapshot>,
    pub(crate) pointer_buttons: u8,
    pub(crate) touch_contacts: Option<Box<crate::types::input_touch::TouchContacts>>,
    pub(crate) keyboard_activation_target: Option<u32>,
    pub(crate) keyboard_space_target: u32,
    /// Last click target + time for DblClick detection.
    pub last_click_target: u32,
    pub last_click_time: Option<std::time::Instant>,
    /// Drag state machine.
    pub drag_source: u32,
    pub drag_start_doc_pt: (f32, f32),
    pub drag_active: bool,
    /// Set of link hrefs the user has clicked (for :visited pseudo-class).
    pub visited_urls: std::collections::HashSet<String>,
    /// `setCustomValidity()` messages, keyed by element.
    ///
    /// Custom validity is STATE, not content — there is no attribute for it,
    /// and a page that sets one and reloads loses it. Keeping it beside the
    /// document rather than on the element is also what lets a control that
    /// was never touched cost nothing.
    pub custom_validity: HashMap<u32, String>,
    pub(crate) validation_report: Option<crate::dom::validation_api::ValidationReport>,
    pub(crate) validation_report_dirty: bool,
    pub(crate) validation_report_wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// The `DocumentType` node's id, or 0 when the document had no doctype.
    pub doctype: u32,
    /// The rendering mode the doctype selected (HTML §13.2.6.4.1).
    ///
    /// Stored as the full tri-state even though `compatMode` collapses two of
    /// them: limited-quirks is a real mode with its own line-box rule, and a
    /// field that only ever answers through the collapse could not tell it
    /// from no-quirks.
    pub quirks: crate::html::doctype::QuirksMode,
    /// `document.characterSet`. Always the encoding the bytes were DECODED
    /// with — `parse_html` takes a Rust `&str`, which is UTF-8 by
    /// construction, and `parse_html_bytes` records what it sniffed.
    pub character_set: String,
    /// Live `TreeWalker`s and `NodeIterator`s, keyed by handle.
    ///
    /// They live on the document because an iterator's pre-removing steps have
    /// to run from inside `remove_child` — a traversal the caller owned
    /// outright could not be told the tree had changed under it.
    pub traversals: crate::dom::traversal::TraversalStore,
    /// Live `Range`s. Unlike a traversal a range holds no callback, so this
    /// one DOES survive a document clone.
    pub ranges: crate::dom::range::RangeStore,
    /// `CSS.highlights`: the custom highlight registry.
    pub highlights: crate::dom::highlight_registry::HighlightRegistry,
    /// The **top layer**, bottom-first: modal dialogs and showing popovers, in
    /// the order they entered it. The ordering is what nested popovers and
    /// light dismiss need; `WebCore::top_layer_kind` is the per-node mirror
    /// the selector matcher reads, and both are written in one place.
    pub top_layer: Vec<u32>,
    /// The active view transition (css-view-transitions-1 §5.1).
    pub view_transition: Option<Box<crate::dom::view_transition::ViewTransitionState>>,
    /// Element-owned view transitions, allocated while a scope is active.
    pub(crate) scoped_view_transitions: Option<Box<crate::dom::view_transition::ScopedViewTransitions>>,
    /// The worklet registries (`dom/worklets.rs`): paint worklet
    /// definitions and images; `None` until a worklet registers something.
    pub worklets: Option<Box<crate::dom::worklets::Worklets>>,
    pub(crate) dialog_states: HashMap<u32, crate::dom::dialog::DialogState>,
    pub(crate) listbox_anchors: HashMap<u32, u32>,
    pub(crate) listbox_active_options: HashMap<u32, u32>,
    /// Set while `split_text` runs. The split has its OWN range rule, and the
    /// generic insert/replace-data hooks its internals would otherwise fire
    /// would apply a second, wrong adjustment on top of it.
    pub suppress_range_updates: bool,
    /// Last known logical viewport size — kept in sync by LayoutEngine::layout.
    pub viewport_w: f32,
    pub viewport_h: f32,
    /// CSS pixels to device pixels for density-dependent image resources.
    pub device_pixel_ratio: f32,
    /// True when focus was moved by keyboard (Tab/Shift+Tab) — drives :focus-visible.
    pub keyboard_focus: bool,
    /// Caret blink epoch — reset on each keystroke so caret stays visible while typing.
    pub caret_blink_epoch: std::time::Instant,
    /// Currently open select dropdown (node_id, 0 if none open).
    pub open_select: u32,
    /// The element whose PICKER is open — `<input type=color>` today.
    ///
    /// The same shape `open_select` has: one node, drawn as an overlay after
    /// the page and hit-tested before anything else while it is open. A picker
    /// is user-agent chrome that appears on activation, which is exactly what
    /// the dropdown already is; there is one popup surface here and this is a
    /// second thing on it, not a new mechanism.
    pub open_picker: u32,
    pub(crate) picker_calendar: Option<(i32, u32)>,
    pub(crate) picker_time: Option<crate::widgets::TimePicker>,
    /// The `<input type=range>` whose knob the pointer is holding (0 = none).
    ///
    /// A slider is the one control whose interaction is the pointer's whole
    /// PATH rather than where it landed. HTML says so in the words that
    /// distinguish its two events: "while the user is dragging the control's
    /// knob, input events would fire whenever the position changed, whereas
    /// the change event would only fire when the user let go of the knob,
    /// committing to a specific value."
    ///
    /// Held as the ELEMENT, not a flag, because a drag that has wandered off
    /// the control still belongs to it — a pointer released over the page must
    /// commit the slider it grabbed, not abandon it.
    pub dragging_range: u32,
    /// What the range held when the drag began.
    ///
    /// `change` fires on release "if the value is committed" — a press and
    /// release that moved nothing committed nothing, so this is what release
    /// compares against instead of firing unconditionally.
    pub range_drag_origin: String,
    /// Hovered option index in open dropdown (-1 = none).
    pub dropdown_hover_idx: i32,
    pub(crate) dropdown_scroll: f32,
    /// Form event callback — set by the host to handle form interactions.
    /// Called when users interact with form elements (click checkbox, type in input, etc.).
    pub on_form_event: Option<FormEventCallback>,

    // ── Engine callbacks ─────────────────────────────────────────────────────
    /// Called when a link is clicked (href). Return `true` to handle navigation,
    /// `false` to let the engine follow the link.
    pub on_navigate: Option<Box<dyn FnMut(&str) -> bool + Send>>,
    /// Called when the document title changes (e.g. via `<title>` or DOM mutation).
    pub on_title_change: Option<Box<dyn FnMut(&str) + Send>>,
    /// Called after any DOM mutation (node added/removed/attribute changed).
    /// The argument is the node_id of the mutated node.
    pub on_dom_mutation: Option<Box<dyn FnMut(u32) + Send>>,
    /// Called when a node becomes visible in the viewport (intersection observer pattern).
    pub on_visibility_change: Option<Box<dyn FnMut(u32, bool) + Send>>,

    // ── CSS animation / transition runtime ────────────────────────────────────
    /// All currently running CSS animations (one entry per animation per element).
    pub active_animations: Vec<AnimState>,
    pub(crate) animation_underlying_cache: super::animation_runtime::AnimationUnderlyingCache,
    /// SVG `<use>` instances of animated elements (`animation_runtime::UseInstanceCache`).
    pub(crate) use_instance_cache: super::animation_runtime::UseInstanceCache,
    /// This frame's per-instance animation samples, by `<use>` id then
    /// corresponding element id; the paint-scoped overrides hand them to the
    /// `<use>` (`RareStyle::use_instance_samples`).
    pub(crate) use_instance_samples: HashMap<u32, std::sync::Arc<Vec<(u32, Vec<(String, String)>)>>>,
    /// Timeline instant reused when finalized geometry changes an effect's reference box.
    pub(crate) animation_sample_time: Option<std::time::Instant>,
    /// A style change event whose animation and transition updates wait for
    /// container-query settlement (`LayoutEngine::finish_style_change_event`):
    /// whether its transitions still need a sync, and how many layouts in a
    /// row deferred it for a stale scroll-state/anchored snapshot.
    pub(crate) style_change_pending: (bool, u8),
    /// Finished CSS animations retain identity and fill effects, but do not request frames.
    pub(crate) finished_animations: Vec<AnimState>,
    /// Per-element active transitions, keyed by WebCore pointer (as usize).
    pub(crate) transition_states: HashMap<u32, Vec<TransitionState>>,
    /// Previous transitionable style values per element, for change detection.
    pub(crate) prev_styles: HashMap<u32, HashMap<String, String>>,
    /// Keeps the compared style alive so an in-place mutation changes its Arc identity.
    pub(crate) transition_style_refs: HashMap<u32, std::sync::Arc<ComputedStyle>>,
    /// Materialized `::before`/`::after` effect targets → (originating
    /// element, pseudo-element name). CSS animation and transition events on
    /// a pseudo-element fire at its originating element with `pseudoElement`
    /// set (css-animations-1 §4.2, css-transitions-1 §6.1), including after
    /// the pseudo-element stops being generated.
    pub(crate) pseudo_effect_owners: HashMap<u32, (u32, &'static str)>,
    /// Elements rendered at the last transition sync, tracked (`Some`) only
    /// while the sheet has `@starting-style` rules: an element missing from
    /// it had no before-change style, so its starting style applies
    /// (css-transitions-2 §4). `None` (untracked last sync) falls back to the
    /// transition history, so rules that appear later do not treat every
    /// rendered element as new.
    pub(crate) starting_style_rendered: Option<HashSet<u32>>,
    /// Interpolated CSS property overrides produced by `tick_animations`.
    /// Applied on top of the cascade result before geometry runs.
    pub(crate) animation_overrides: HashMap<u32, Vec<(String, String)>>,
    /// The custom-property entries of `animation_overrides` with their taint,
    /// which the cascade reads during a style flush (`css::animated_custom`).
    pub(crate) custom_property_samples: crate::css::animated_custom::AnimatedCustomSamples,
    /// Per sampled element, each sampled name's un-animated value as the
    /// cascade last computed it: the transitions' after-change value.
    pub(crate) custom_property_bases: crate::css::animated_custom::CustomBases,
    /// The samples each element's style was last cascaded with (an empty list
    /// once its samples ended), so a restyle request lost to a layout that
    /// clears dirty flags is made again on the next tick.
    pub(crate) custom_property_cascaded: HashMap<u32, std::sync::Arc<[crate::css::animated_custom::AnimatedCustomValue]>>,
    /// Shared owner paths only; each geometry query reads current paint coordinates.
    pub(crate) animation_geometry_cache: std::cell::RefCell<crate::renderer::AnimationGeometryCache>,
    /// Set by `tick_animations`; tells the host to request another render frame.
    pub needs_animation_frame: bool,
    /// Active `scroll-behavior:smooth` element scrolls.
    pub(crate) smooth_scrolls: Vec<SmoothScrollState>,
    pub(crate) pending_scroll_events: Vec<u32>,
    pub(crate) active_scroll_events: Vec<u32>,
    pub(crate) running_scroll_steps: bool,
    /// CSSOM View pending scrollend event targets (0 is the document).
    pub(crate) pending_scrollend_events: Vec<u32>,
    /// HTML §8.1.7 queued element tasks, run by `run_queued_tasks` at the
    /// start of the next event-loop turn (types/task_queue.rs).
    pub(crate) tasks: std::collections::VecDeque<crate::types::task_queue::QueuedTask>,
    /// User scrolls (wheel, trackpad) that complete after a quiet period.
    pub(crate) user_scroll_end_deadlines: Vec<(u32, std::time::Instant)>,
    /// css-conditional-5 scroll-state snapshot and relative-scroll directions.
    pub(crate) scroll_state: crate::css::scroll_state::DocumentScrollState,
    /// Whether the active scrollbar press/drag changed its scroll offset.
    pub(crate) scrollbar_drag_scrolled: bool,
    /// `content-visibility:auto` boxes registered by the last layout.
    pub(crate) content_visibility_auto_ids: Vec<u32>,
    /// Relevance inputs at the last check; `None` after layout.
    pub(crate) content_visibility_key: Option<super::content_visibility::ContentVisibilityRelevanceKey>,
    /// A `scrollIntoView()` target whose skipped `auto` ancestors are forced
    /// relevant while the scroll is computed (0 when none).
    pub(crate) content_visibility_forced: u32,
    /// The forced scroll comes from focus, which scrolls "if needed" to the
    /// nearest edge rather than to the block start.
    pub(crate) content_visibility_forced_nearest: bool,
    /// The target of a completed forced `scrollIntoView()` whose smooth
    /// scroll is still running: its ancestors stay relevant until the
    /// animation ends, or the box could be skipped again mid-scroll.
    pub(crate) content_visibility_smooth_target: u32,
    /// Pending `contentvisibilityautostatechange` targets, `skipped` values,
    /// and whether the entry reports a first observation.
    pub(crate) content_visibility_events: Vec<(u32, bool, bool)>,
    /// Set when `hovered_box` changes; cleared by `layout()` after running `sync_transitions`.
    pub hover_changed: bool,
    /// Node IDs of elements that have hover-dependent CSS rules.
    /// Only these need re-cascade on hover change. Populated during full cascade.
    pub hover_sensitive_nodes: HashSet<u32>,
    /// Set by DOM API mutations to force a full cascade on next layout.
    pub style_dirty: bool,
    pub(crate) native_state_dirty: bool,
    pub(crate) native_state_geometry_reusable: bool,
    /// Inline `<svg>` roots whose DOM subtree gained or lost nodes since
    /// their native SVG tree was built; rebuilt before the next cascade.
    pub(crate) svg_structure_dirty: Vec<u32>,
    /// Previous hover target — used to compute the diff for incremental cascade.
    pub prev_hovered_box: u32,

    // ── aria-live region machinery ─────────────────────────────────────────────
    /// Announcements queued since the last call to `take_announcements()`.
    pub pending_announcements: Vec<Announcement>,
    /// Text-content snapshots for each aria-live region, keyed by WebCore pointer.
    /// Updated every layout pass to detect content changes.
    pub(crate) live_region_snapshots: HashMap<u32, String>,
    /// `false` until the first `check_live_regions()` call.
    /// On the very first pass, only assertive regions announce their initial content;
    /// polite regions are silently initialised so they don't flood the user on load.
    pub(crate) live_regions_initialized: bool,

    /// Monotonically increasing counter bumped after every layout pass.
    /// Used by the Renderer to detect when the display list cache is stale.
    pub layout_generation: u64,
    /// Process-unique identity of this document (a clone gets its own). Two
    /// documents can reach the same `layout_generation`, so a renderer reused
    /// for another document must not trust its cached display list.
    pub(crate) document_serial: u64,
    /// Rendered text/value demand changes that do not necessarily need layout.
    pub(crate) font_usage_generation: u64,
    pub(crate) font_usage_wide_generation: u64,
    pub(crate) font_usage_changed_nodes: HashMap<u32, u64>,
    /// Scroll extent is stable between layout generations; scroll input must not
    /// walk the full DOM just to clamp a viewport offset.
    pub(crate) scroll_height_cache: std::cell::Cell<Option<(u64, f32)>>,
    pub(crate) scroll_width_cache: std::cell::Cell<Option<(u64, f32)>>,
    /// The pages of the last paged layout (`layout::paged`); `None` on screen.
    pub paged_layout: Option<Box<crate::layout::paged::PagedLayout>>,

    // ── Async image loading ─────────────────────────────────────────────────
    /// Receiver for images arriving from background fetch threads.
    /// Each message is (node_path, decoded_rgba, width, height).
    pub pending_images: Option<std::sync::mpsc::Receiver<PendingImageResult>>,
    pub image_load_errors: Vec<(Vec<usize>, PendingImageTarget, String, String)>,
    /// Number of image fetches still in flight.
    pub images_in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Receiver for linked stylesheets arriving from background fetch threads.
    pub pending_stylesheets: Option<std::sync::mpsc::Receiver<PendingStylesheetResult>>,
    pub(crate) stylesheet_publication: Option<std::sync::Weak<crate::css::publication::StylesheetPublication>>,
    /// Author styles present before pending fragments in documents without sheet slots.
    pub(crate) pending_stylesheet_base: Option<crate::css::Stylesheet>,
}

impl Document {
    // ── Node index (node_id → pointer for O(1) lookup) ───────────────────────

    /// High-level mouse event entry point.
    /// The palette geometry of an open picker — one place, so the hit test and
    /// the paint cannot disagree about where the swatches are.
    ///
    /// Returns the popup's origin and cell size. `None` when the element has no
    /// laid-out box, which is also when there is nothing to click.
    /// The `<details>` a click belongs to, when the click is on its `<summary>`.
    ///
    /// Walks UP from the hit node, because a click lands on whatever is
    /// innermost — the text inside the summary, or an element the author put
    /// there — and the summary itself is often not what was hit.
    pub(crate) fn summary_details(&self, hit: u32) -> Option<u32> {
        // ⛔ Walks the RENDER TREE, not the arena. A hit id comes from hit
        // testing over boxes, and `Document::parent_node` is the ARENA's
        // parent — it asserts on an id the arena does not hold, which took the
        // whole process down on the first click of a submit button. Every
        // other click-path walk here (`find_form_parent_id`) goes over boxes
        // for the same reason.
        fn walk<'a>(node: &'a WebCore, hit: u32, chain: &mut Vec<&'a WebCore>) -> bool {
            chain.push(node);
            if node.node_id == hit {
                return true;
            }
            for child in &node.children {
                if walk(child, hit, chain) {
                    return true;
                }
            }
            chain.pop();
            false
        }
        let mut chain = Vec::new();
        if !walk(&self.root, hit, &mut chain) {
            return None;
        }
        // Innermost first: the click lands on the text inside the summary, or
        // on whatever the author put there, rather than on the summary itself.
        for i in (0..chain.len()).rev() {
            if chain[i].tag == "summary" {
                let details = chain
                    .get(i.checked_sub(1)?)
                    .filter(|p| p.tag == "details")?;
                let mut children = Vec::new();
                crate::dom::query::logical_element_children(details, &mut children);
                return children.into_iter()
                    .find(|child| child.tag == "summary")
                    .filter(|summary| summary.node_id == chain[i].node_id)
                    .map(|_| details.node_id);
            }
            if super::form_runtime::is_interactive_click_descendant(chain[i]) {
                return None;
            }
        }
        None
    }

    pub(crate) fn picker_rect(&self, id: u32) -> Option<(f32, f32, f32, f32)> {
        let node = self.find_webcore(id)?;
        let br = node.layout.border_rect;
        // Below the control, as the dropdown opens below its select.
        let (w, h) = match self.picker_kind(id) {
            Some(PickerKind::Calendar) => (
                crate::widgets::Calendar::width(),
                crate::widgets::Calendar::height()
                    + if node
                        .attributes
                        .get("type")
                        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("datetime-local"))
                    {
                        crate::widgets::TimePicker::HEIGHT
                    } else {
                        0.0
                    },
            ),
            Some(PickerKind::Month) => (
                crate::widgets::Calendar::width(),
                crate::widgets::MonthGrid::height(),
            ),
            Some(PickerKind::Time) => (
                crate::widgets::Calendar::width(),
                crate::widgets::TimePicker::HEIGHT,
            ),
            _ => {
                let cols = crate::widgets::PALETTE_COLUMNS as f32;
                let rows = (crate::widgets::PALETTE.len() as f32 / cols).ceil();
                let cell = crate::widgets::PALETTE_CELL;
                (cols * cell, rows * cell)
            }
        };
        let inset = PickerKind::FRAME_INSET_PX;
        let x = if self.viewport_w.is_finite() && self.viewport_w > 0.0 {
            br.x.clamp(
                self.scroll_x + inset,
                (self.scroll_x + self.viewport_w - w - inset).max(self.scroll_x + inset),
            )
        } else {
            br.x
        };
        let below = br.bottom();
        let y = if self.viewport_h.is_finite() && self.viewport_h > 0.0 {
            let top = self.scroll_y + inset;
            let bottom = self.scroll_y + self.viewport_h - inset;
            if below + h <= bottom {
                below.max(top)
            } else if br.y - h >= top {
                br.y - h
            } else {
                below.clamp(top, (bottom - h).max(top))
            }
        } else {
            below
        };
        Some((x, y, w, h))
    }

    pub(crate) fn calendar_picker_height(&self, id: u32) -> Option<f32> {
        match self.picker_kind(id)? {
            PickerKind::Calendar => Some(crate::widgets::Calendar::height()),
            PickerKind::Month => Some(crate::widgets::MonthGrid::height()),
            _ => None,
        }
    }

    pub(crate) fn time_picker_rect(&self, id: u32) -> Option<(f32, f32, f32, f32)> {
        self.picker_time.as_ref()?;
        if self.open_picker != id {
            return None;
        }
        let (x, y, w, _) = self.picker_rect(id)?;
        Some((
            x,
            y + self.calendar_picker_height(id).unwrap_or(0.0),
            w,
            crate::widgets::TimePicker::HEIGHT,
        ))
    }

    pub(crate) fn time_picker_value(&self, id: u32) -> Option<String> {
        let time = self.picker_time.as_ref()?.value();
        let node = self.find_webcore(id)?;
        if node
            .attributes
            .get("type")
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("datetime-local"))
        {
            let old = input_value(node);
            let date = old
                .split_once('T')
                .map(|(date, _)| date.to_owned())
                .unwrap_or_else(|| {
                    let (year, month, day) = crate::html::temporal::current_utc_date();
                    crate::widgets::to_date_value(year, month, day)
                });
            Some(format!("{date}T{time}"))
        } else {
            Some(time)
        }
    }

    /// True if any CSS animation or transition is active or requesting animation frames.
    pub fn has_active_animations(&self) -> bool {
        self.needs_animation_frame
            || !self.active_animations.is_empty()
            || !self.transition_states.is_empty()
    }

    /// Which picker an element opens, if any — the one place that decides, so
    /// the geometry, the paint and the hit test cannot disagree.
    pub(crate) fn picker_kind(&self, id: u32) -> Option<PickerKind> {
        let node = self.find_webcore(id)?;
        if node.tag != "input" {
            return None;
        }
        match node
            .attributes
            .get("type")?
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "color" => Some(PickerKind::Color),
            "month" => Some(PickerKind::Month),
            "time" => Some(PickerKind::Time),
            "date" | "week" | "datetime-local" => Some(PickerKind::Calendar),
            _ => None,
        }
    }

    /// A click on a LIST BOX row, at document y `click_y`. Returns whether the
    /// selection moved.
    ///
    /// A list box draws its own rows and has no popup, so this is the whole
    /// interaction — the drop-down's `open_select` state machine is never
    /// involved. Which algorithm runs depends on the control:
    ///
    /// * `multiple` — replace on plain click, toggle with Ctrl/Command,
    ///   or extend a range from the last clicked option with Shift.
    /// * single-select — **pick an option**, the algorithm a drop-down runs.
    ///
    /// `unselect_request` is the third case, and it is the one HTML words as a
    /// request rather than a click: "if the multiple attribute is absent and
    /// the element's display size is greater than 1, then the user agent should
    /// also allow the user to request that the option whose selectedness is
    /// true, if any, be unselected."
    ///
    /// In a single-select listbox Ctrl/Command can clear the selected row.
    pub(crate) fn click_list_box_row(
        &mut self,
        select_id: u32,
        click_y: f32,
        unselect_request: bool,
        extend_range: bool,
    ) -> bool {
        if self.is_actually_disabled(select_id) {
            return false;
        }
        let Some(select) = self.find_webcore(select_id) else {
            return false;
        };
        if select.attributes.contains_key("disabled") {
            return false;
        }
        let content = select.layout.content_rect;
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font = self.root.style.font_size_px(initial, initial);
        let font_px = select.style.font_size_px(root_font, root_font).max(1.0);
        let options = crate::html::forms::option_ids(select);
        let Some(row) = crate::html::forms::list_box_row_at(
            content.y,
            content.h,
            font_px,
            options.len(),
            click_y,
            select.layout.scroll_top,
        ) else {
            return false;
        };
        let option_id = options[row];
        self.select_list_box_option(select_id, option_id, unselect_request, extend_range)
    }

    /// Shared pointer/keyboard selection gesture; reset attributes remain untouched.
    pub(crate) fn select_list_box_option(
        &mut self,
        select_id: u32,
        option_id: u32,
        unselect_request: bool,
        extend_range: bool,
    ) -> bool {
        if self.is_actually_disabled(select_id) || self.is_inert(select_id) {
            return false;
        }
        let Some(select) = self.find_webcore(select_id) else {
            return false;
        };
        let anchor = self
            .listbox_anchors
            .get(&select_id)
            .copied()
            .unwrap_or_else(|| {
                crate::html::forms::list_of_options(select)
                    .into_iter()
                    .find(|o| o.selectedness)
                    .map_or(option_id, |o| o.node_id)
            });
        let mut disabled = true;
        crate::html::forms::for_each_option(select, &mut |o, group_disabled| {
            if o.node_id == option_id {
                disabled = crate::html::forms::option_is_disabled(o, group_disabled);
            }
        });
        if disabled {
            return false;
        }

        let state_change = crate::css::capture_native_state_change(self,
            crate::css::NativeSelectorState::Checked);
        let Some(select_mut) = self.find_webcore_mut(select_id) else {
            return false;
        };
        let multiple = crate::html::forms::is_multiple(&*select_mut);
        // "Upon this request being conveyed to the user agent, and before the
        // relevant user interaction event is queued (e.g. before the click
        // event), the user agent must set the selectedness of that option
        // element to false, set its dirtiness to true, and then send select
        // update notifications." Only the option that IS selected can be
        // unselected, so a request on any other row is an ordinary pick.
        let already_selected = crate::html::forms::list_of_options(&*select_mut)
            .into_iter()
            .any(|o| o.node_id == option_id && o.selectedness);
        let changed = if unselect_request && !multiple && already_selected {
            crate::html::forms::unselect_option(select_mut, option_id)
        } else if multiple {
            if extend_range {
                crate::html::forms::select_option_range(
                    select_mut,
                    anchor,
                    option_id,
                    unselect_request,
                )
            } else if unselect_request {
                crate::html::forms::toggle_option(select_mut, option_id)
            } else {
                crate::html::forms::select_option_range(select_mut, option_id, option_id, false)
            }
        } else {
            crate::html::forms::pick_option(select_mut, option_id)
        };
        self.listbox_active_options.insert(select_id, option_id);
        if extend_range {
            self.listbox_anchors.entry(select_id).or_insert(anchor);
        } else {
            self.listbox_anchors.insert(select_id, option_id);
        }
        if changed {
            self.send_select_update_notifications(select_id);
            crate::css::finish_native_state_change(self, state_change);
            self.mark_font_usage_changed_for_node(select_id);
        }
        changed
    }

    /// A click along a RANGE control's track, at document point `doc_pt`.
    /// Returns whether the value moved.
    ///
    /// `widgets::Slider` already owned the inverse of its own paint geometry —
    /// the thumb-radius inset at each end, and the axis a vertical writing mode
    /// turns — in `set_from_pointer`. Nothing had ever called it, so every
    /// trackbar and scrollbar was decorative. Driving the widget rather than
    /// re-deriving the mapping is what keeps the thumb under the pointer.
    ///
    /// The number that comes back is then put through the control's own step
    /// and bounds, because HTML enforces them "even during user input" — a
    /// click three-fifths along a `step=20` control lands on a multiple of 20,
    /// not on 60.4.
    ///
    /// ⛔ A CLICK, not a drag: the track jumps to the point rather than paging
    /// toward it. Both are user-agent choices; this is the one browsers make.
    /// Dragging needs `mouse_move` wired to the same path.
    pub(crate) fn drag_range_to(&mut self, input_id: u32, doc_pt: (f32, f32)) -> bool {
        if self.is_actually_disabled(input_id) {
            return false;
        }
        let Some(input) = self.find_webcore(input_id) else {
            return false;
        };
        // Mutability (HTML §4.10.18.2). `readonly` does NOT apply to a range,
        // so `disabled` is the whole test.
        if input.attributes.contains_key("disabled") {
            return false;
        }
        let rect = input.layout.content_rect;
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return false;
        }
        let min = crate::html::forms::range_minimum(input);
        let max = crate::html::forms::range_maximum(input);
        let current = input_value(input);
        let current_num = crate::html::forms::parse_floating_point(&current).unwrap_or(min);

        let mut slider = crate::widgets::Slider::new(min as f32, max as f32, current_num as f32);
        slider.width = rect.w;
        slider.height = rect.h;
        (slider.vertical, slider.reversed) = input.style.rare().slider_orientation.axes(
            input.style.text.writing_mode != WritingMode::HorizontalTB, input.style.text.direction);
        slider.mouse_down(doc_pt.0 - rect.x, doc_pt.1 - rect.y);
        let picked = slider.actual_value() as f64;

        // "User agents must not allow the user to set the value to a string
        // that is not a valid floating-point number", and the range and step
        // constraints hold throughout — so the pointer's answer goes through
        // the same sanitization the markup's did.
        let mut value = picked;
        if value < min {
            value = min;
        }
        if value > max && max >= min {
            value = max;
        }
        let snapped = crate::html::forms::snap_to_step(input, value);
        let text = crate::html::forms::best_representation(snapped);
        if text == current {
            return false;
        }

        let id = input.attributes.get("id").cloned().unwrap_or_default();
        let name = input.attributes.get("name").cloned().unwrap_or_default();
        if let Some(input_mut) = self.find_webcore_for_layout_mut(input_id) {
            input_mut.value_state = Some(text.clone());
            input_mut.dirty_value = true;
            input_mut.layout.layout_dirty = true;
        }
        // `input` ALONE. Moving the knob is not committing to a value — that
        // is what release means, and `commit_range_drag` is where `change`
        // fires. Firing both here made every pixel of a drag look like a
        // finished decision.
        if let Some(ref mut cb) = self.on_form_event {
            cb(&FormEvent {
                tag: "input".into(),
                id,
                name,
                kind: FormEventKind::Input(text),
                element: input_id,
            });
        }
        true
    }

    /// Let go of the knob: fire `change` if the drag actually moved the value,
    /// and stop holding the control.
    ///
    /// Guarded on the value rather than on the drag having happened, because
    /// "the change event fires when the value is committed" — a press and
    /// release that moved nothing committed nothing, and a slider that
    /// announced a change every time it was merely touched would be lying to
    /// every handler counting them.
    pub(crate) fn commit_range_drag(&mut self) -> bool {
        let input_id = std::mem::replace(&mut self.dragging_range, 0);
        let origin = std::mem::take(&mut self.range_drag_origin);
        if input_id == 0 {
            return false;
        }
        let Some(input) = self.find_webcore(input_id) else {
            return false;
        };
        let text = input_value(input);
        if text == origin {
            return false;
        }
        let id = input.attributes.get("id").cloned().unwrap_or_default();
        let name = input.attributes.get("name").cloned().unwrap_or_default();
        if let Some(ref mut cb) = self.on_form_event {
            cb(&FormEvent {
                tag: "input".into(),
                id,
                name,
                kind: FormEventKind::Change(text),
                element: input_id,
            });
        }
        true
    }

    /// Whether a node is an `<input type=range>`.
    pub(crate) fn is_range_input(&self, id: u32) -> bool {
        self.find_webcore(id)
            .map(|n| {
                n.tag == "input"
                    && n.attributes
                        .get("type")
                        .map(|t| t.trim().eq_ignore_ascii_case("range"))
                        .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    /// **Send select update notifications** (HTML §4.10.7): fire `input`, then
    /// `change`.
    ///
    /// ⛔ Both, in that order. The drop-down path fired `change` alone, so a
    /// program listening for `input` — which is what a live-updating handler
    /// listens for — never heard a `<select>` at all.
    pub(crate) fn send_select_update_notifications(&mut self, select_id: u32) {
        let Some(select) = self.find_webcore(select_id) else {
            return;
        };
        let value = crate::html::forms::select_value(select);
        let id = select.attributes.get("id").cloned().unwrap_or_default();
        let name = select.attributes.get("name").cloned().unwrap_or_default();
        for event_type in ["input", "change"] {
            let mut event = crate::dom::events::DomEvent::new(event_type, select_id);
            event.composed = event_type == "input";
            self.dispatch_dom_event(&mut event);
            if let Some(ref mut cb) = self.on_form_event {
                cb(&FormEvent {
                    tag: "select".into(),
                    id: id.clone(),
                    name: name.clone(),
                    kind: if event_type == "input" {
                        FormEventKind::Input(value.clone())
                    } else {
                        FormEventKind::Change(value.clone())
                    },
                    element: select_id,
                });
            }
        }
    }

    /// A click on an element that is not a form control.
    ///
    /// UI Events puts `click` on whatever the pointer pressed and released
    /// over. `handle_form_click` only knows the controls, so everything else —
    /// a `<td>`, a `<div>`, an `<li>` — had a listener that could be registered
    /// and never fired. A control composed out of ordinary elements, which is
    /// what a calendar's day grid is, could be built and could not be used.
    ///
    /// The event carries the element's `id` and `name` like any other, and its
    /// text as the value, so a handler reads the same shape whatever it is on.
    pub(crate) fn fire_element_click(&mut self, node_id: u32) {
        // A text box is not an event target. The click belongs to the ELEMENT
        // that owns the text — which is what hitting a word means, and what a
        // browser reports. Returning early instead made a click that landed on
        // a cell's digits fire nothing, so the control worked in the middle of
        // a cell and not on its text.
        let mut node_id = node_id;
        for _ in 0..4 {
            match self.find_webcore(node_id) {
                Some(n) if n.tag.starts_with('#') => node_id = self.parent_node(node_id),
                _ => break,
            }
        }
        let Some(node) = self.find_webcore(node_id) else {
            return;
        };
        if node.tag.starts_with('#') {
            return;
        }
        let tag = node.tag.clone();
        let id = node.attributes.get("id").cloned().unwrap_or_default();
        let name = node.attributes.get("name").cloned().unwrap_or_default();
        let text = node.text.clone();
        self.svg_trigger_event(node_id, "click");
        if let Some(ref mut cb) = self.on_form_event {
            cb(&FormEvent {
                tag,
                id,
                name,
                kind: FormEventKind::Click(text),
                element: node_id,
            });
        }
    }

    /// The month a date picker is showing: the element's own value, or the
    /// current month when it has none — which is what a browser opens on.
    pub(crate) fn picker_month(&self, id: u32) -> (i32, u32, Option<u32>) {
        let value = self.find_webcore(id).map(input_value).unwrap_or_default();
        let parsed = crate::widgets::parse_date(value.split('T').next().unwrap_or(&value))
            .or_else(|| {
                crate::html::temporal::month_parts(&value)
                    .and_then(|(y, m)| Some((y.parse().ok()?, m, 1)))
            })
            .or_else(|| crate::html::temporal::week_date(&value));
        let (year, month, selected) = parsed.map_or_else(
            || {
                let (y, m, _) = crate::html::temporal::current_utc_date();
                (y, m, None)
            },
            |(y, m, d)| (y, m, Some(d)),
        );
        if self.open_picker == id {
            if let Some((y, m)) = self.picker_calendar {
                return (
                    y,
                    m,
                    ((y, m) == (year, month)).then_some(selected).flatten(),
                );
            }
        }
        (year, month, selected)
    }

    pub(crate) fn navigate_picker(&mut self, id: u32, point: (f32, f32)) -> bool {
        if !matches!(
            self.picker_kind(id),
            Some(PickerKind::Calendar | PickerKind::Month)
        ) {
            return false;
        }
        let Some((x, y, _, _)) = self.picker_rect(id) else {
            return false;
        };
        let Some(delta) = crate::widgets::Calendar::navigation_at((point.0 - x, point.1 - y))
        else {
            return false;
        };
        let (year, month, _) = self.picker_month(id);
        let next = if self.picker_kind(id) == Some(PickerKind::Month) {
            year.checked_add(delta)
                .filter(|y| *y > 0)
                .map(|y| (y, month))
        } else {
            let index = i64::from(year) * 12 + i64::from(month) - 1 + i64::from(delta);
            i32::try_from(index.div_euclid(12))
                .ok()
                .filter(|y| *y > 0)
                .map(|y| (y, (index.rem_euclid(12) + 1) as u32))
        };
        if let Some(next) = next {
            self.picker_calendar = Some(next);
        }
        true
    }

    pub(crate) fn month_hit(&self, id: u32, point: (f32, f32)) -> Option<String> {
        let (x, y, _, _) = self.picker_rect(id)?;
        let month = crate::widgets::MonthGrid::month_at((point.0 - x, point.1 - y))?;
        let (year, _, _) = self.picker_month(id);
        Some(format!("{year:04}-{month:02}"))
    }

    pub(crate) fn calendar_value(
        &self,
        id: u32,
        year: i32,
        month: u32,
        day: u32,
    ) -> Option<String> {
        let node = self.find_webcore(id)?;
        let kind = crate::html::forms::normalized_input_type(node.attributes.get("type")?);
        if kind == "week" {
            return crate::html::temporal::week_from_date(year, month, day);
        }
        let date = crate::widgets::to_date_value(year, month, day);
        Some(if kind == "datetime-local" {
            let old = input_value(node);
            let time = self
                .picker_time
                .as_ref()
                .map(|draft| draft.value())
                .unwrap_or_else(|| {
                    old.split_once('T')
                        .map(|(_, time)| time.to_owned())
                        .unwrap_or_else(|| "00:00".to_owned())
                });
            format!("{date}T{}", time)
        } else {
            date
        })
    }

    pub(crate) fn picker_value_allowed(&self, id: u32, value: &str) -> bool {
        if self.is_actually_disabled(id) || self.is_inert(id) {
            return false;
        }
        let Some(node) = self.find_webcore(id) else {
            return false;
        };
        if node.attributes.contains_key("readonly") {
            return false;
        }
        if value.is_empty() {
            return true;
        }
        let kind = crate::html::forms::normalized_input_type(
            node.attributes.get("type").map(String::as_str).unwrap_or(""));
        if crate::html::temporal::sanitize(&kind, value).is_some_and(|valid| valid.is_empty()) {
            return false;
        }
        crate::html::temporal::constraints(
            &kind,
            value,
            node.attributes.get("min").map(String::as_str),
            node.attributes.get("max").map(String::as_str),
            node.attributes.get("step").map(String::as_str),
            node.attributes.get("value").map(String::as_str),
        )
        .is_none_or(|valid| !valid.underflow && !valid.overflow && !valid.step_mismatch)
    }

    pub(crate) fn commit_picker_value(&mut self, target: u32, value: &str) {
        if !self.picker_value_allowed(target, value) || self.value(target) == value {
            return;
        }
        self.set_value(target, value);
        let (id, name) = self
            .find_webcore(target)
            .map(|node| {
                (
                    node.attributes.get("id").cloned().unwrap_or_default(),
                    node.attributes.get("name").cloned().unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        for event_type in ["input", "change"] {
            let mut event = crate::dom::events::DomEvent::new(event_type, target);
            self.dispatch_dom_event(&mut event);
            if let Some(callback) = self.on_form_event.as_mut() {
                callback(&FormEvent {
                    tag: "input".into(),
                    id: id.clone(),
                    name: name.clone(),
                    element: target,
                    kind: if event_type == "input" {
                        FormEventKind::Input(value.into())
                    } else {
                        FormEventKind::Change(value.into())
                    },
                });
            }
        }
    }

    pub(crate) fn picker_clear_hit(&self, id: u32, point: (f32, f32)) -> bool {
        if !matches!(
            self.picker_kind(id),
            Some(PickerKind::Calendar | PickerKind::Month)
        ) {
            return false;
        }
        self.picker_rect(id).is_some_and(|(x, y, w, _)| {
            let h = self.calendar_picker_height(id).unwrap_or(0.0);
            point.0 >= x
                && point.0 < x + w
                && point.1 >= y + h - crate::widgets::Calendar::CELL
                && point.1 < y + h
        })
    }

    /// Which palette colour a point lands on, if any.
    /// Which day an open calendar's point lands on, and the month it belongs to.
    pub(crate) fn calendar_hit(&self, id: u32, doc_pt: (f32, f32)) -> Option<(i32, u32, u32)> {
        let (x, y, w, h) = self.picker_rect(id)?;
        if doc_pt.0 < x || doc_pt.0 >= x + w || doc_pt.1 < y || doc_pt.1 >= y + h {
            return None;
        }
        let (year, month, _) = self.picker_month(id);
        let day = crate::widgets::Calendar::day_at(
            (doc_pt.0 - x, doc_pt.1 - y),
            crate::widgets::first_weekday(year, month),
            crate::widgets::days_in_month(year, month),
        )?;
        Some((year, month, day))
    }

    pub(crate) fn picker_hit(&self, id: u32, doc_pt: (f32, f32)) -> Option<(u8, u8, u8)> {
        let (x, y, w, h) = self.picker_rect(id)?;
        if doc_pt.0 < x || doc_pt.0 >= x + w || doc_pt.1 < y || doc_pt.1 >= y + h {
            return None;
        }
        let cell = crate::widgets::PALETTE_CELL;
        let col = ((doc_pt.0 - x) / cell) as usize;
        let row = ((doc_pt.1 - y) / cell) as usize;
        crate::widgets::PALETTE
            .get(row * crate::widgets::PALETTE_COLUMNS + col)
            .copied()
    }

    // ── aria-live ──────────────────────────────────────────────────────────────

    // ── CSS Animation / Transition runtime ────────────────────────────────────
}

impl Clone for Document {
    fn clone(&self) -> Self {
        self.clone_with_style_sources(true)
    }
}

impl Document {
    /// A worker input without style sources or transition history; never
    /// substitute it for a live document or sample its runtime.
    pub(crate) fn clone_for_geometry(&self) -> Self {
        self.clone_with_style_sources(false)
    }

    fn clone_with_style_sources(&self, include_style_sources: bool) -> Self {
        if !include_style_sources && crate::profile::is_enabled()
            && std::env::var_os("WEBCORE_TRACE_SNAPSHOTS").is_some_and(|value| value == "1")
        {
            let properties: usize = self.prev_styles.values().map(|values| values.len()).sum();
            let bytes: usize = self.prev_styles.values().flat_map(|values| values.iter())
                .map(|(key, value)| key.len() + value.len()).sum();
            eprintln!("WEBCORE_SNAPSHOT_HISTORY generation={} H={} P={} B={} R={} history_capacity={} refs_capacity={}",
                self.layout_generation, self.prev_styles.len(), properties, bytes,
                self.transition_style_refs.len(), self.prev_styles.capacity(),
                self.transition_style_refs.capacity());
        }
        let mut root = self.root.clone();
        let reset_scoped_transition_style = include_style_sources && self.scoped_view_transitions.is_some();
        if reset_scoped_transition_style {
            root.update_scoped_layout_containment(None, false, None);
        }
        Self {
            root,
            custom_elements: self.custom_elements.clone(),
            stylesheet: if include_style_sources { self.stylesheet.clone() } else { Stylesheet::default() },
            title: self.title.clone(),
            base_url: self.base_url.clone(),
            navigation_url: self.navigation_url.clone(),
            document_hidden: self.document_hidden,
            arena: DomArena::new(), // cloned docs get fresh arena (rebuilt on demand)
            next_node_id: self.next_node_id,
            node_index: HashMap::new(), // rebuilt on demand
            // A copy of an XML document is still an XML document — carried
            // over rather than reset, or the copy would start folding names
            // the original does not.
            kind: self.kind,
            layout_store: crate::layout::layout_box::LayoutStore::new(),
            pending_nodes: HashMap::new(),
            template_contents: HashMap::new(),
            linked_stylesheets: if include_style_sources { self.linked_stylesheets.clone() } else { Default::default() },
            document_stylesheets: if include_style_sources { self.document_stylesheets.clone() } else { Default::default() },
            inline_stylesheet_cache: if include_style_sources { self.inline_stylesheet_cache.clone() } else { Default::default() },
            async_inline_stylesheet_slots: if include_style_sources { self.async_inline_stylesheet_slots.clone() } else { Default::default() },
            async_inline_stylesheet_requests: HashMap::new(),
            dynamic_style_slots: if include_style_sources { self.dynamic_style_slots.clone() } else { Default::default() },
            parser_style_slots: if include_style_sources { self.parser_style_slots.clone() } else { Default::default() },
            style_slots_out_of_order: include_style_sources && self.style_slots_out_of_order,
            disabled_style_slots: if include_style_sources { self.disabled_style_slots.clone() } else { Default::default() },
            resize_observers: None,
            disabled_shadow_style_owners: if include_style_sources { self.disabled_shadow_style_owners.clone() } else { Default::default() },
            constructed_sheets: if include_style_sources { self.constructed_sheets.clone() } else { Default::default() },
            inline_declaration_blocks: self.inline_declaration_blocks.clone(),
            media_query_lists: self.media_query_lists.clone(),
            loaded_linked_stylesheets: if include_style_sources { self.loaded_linked_stylesheets.clone() } else { Default::default() },
            loaded_stylesheet_slots: if include_style_sources { self.loaded_stylesheet_slots.clone() } else { Default::default() },
            preserve_stylesheet_document_order: self.preserve_stylesheet_document_order,
            editor: self.editor.clone(),
            // The canvas BITMAPS come along inside `root.clone()`, because
            // they live on the elements. The drawing STATE does not: a copy of
            // a document starts from the default context, the same way it
            // starts with no event listeners.
            canvas_surfaces: crate::canvas::CanvasSurfaces::default(),
            media_states: self.media_states.clone(),
            event_targets: crate::dom::events::EventTargetMap::new(), // listeners not cloned
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            scroll_action_serial: self.scroll_action_serial.clone(),
            anchor_scroll_deps: self.anchor_scroll_deps.clone(),
            popover_invokers: self.popover_invokers.clone(),
            timeline_scrolls: self.timeline_scrolls.clone(),
            scrollbar_drag: self.scrollbar_drag.clone(),
            resize_drag: self.resize_drag.clone(),
            hovered_box: self.hovered_box,
            hover_suppress_count: self.hover_suppress_count,
            active_box: self.active_box,
            focused_box: self.focused_box,
            mousedown_target: self.mousedown_target,
            pointer_activation_target: None,
            pointer_snapshot: self.pointer_snapshot,
            pointer_buttons: self.pointer_buttons,
            touch_contacts: None,
            keyboard_activation_target: None,
            keyboard_space_target: 0,
            last_click_target: self.last_click_target,
            last_click_time: self.last_click_time,
            drag_source: self.drag_source,
            drag_start_doc_pt: self.drag_start_doc_pt,
            drag_active: self.drag_active,
            visited_urls: self.visited_urls.clone(),
            custom_validity: self.custom_validity.clone(),
            validation_report: None,
            validation_report_dirty: false,
            validation_report_wake: None,
            doctype: self.doctype,
            quirks: self.quirks,
            character_set: self.character_set.clone(),
            // Filters are `Box<dyn FnMut>` and do not clone, the same reason
            // `event_targets` starts empty above.
            traversals: crate::dom::traversal::TraversalStore::new(),
            ranges: self.ranges.clone(),
            highlights: self.highlights.clone(),
            top_layer: self.top_layer.clone(),
            view_transition: None,
            scoped_view_transitions: None,
            worklets: None,
            dialog_states: self.dialog_states.clone(),
            listbox_anchors: self.listbox_anchors.clone(),
            listbox_active_options: self.listbox_active_options.clone(),
            suppress_range_updates: false,
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            device_pixel_ratio: self.device_pixel_ratio,
            keyboard_focus: self.keyboard_focus,
            caret_blink_epoch: std::time::Instant::now(),
            open_select: 0,
            open_picker: 0,
            picker_calendar: None,
            picker_time: None,
            dropdown_hover_idx: -1,
            dropdown_scroll: 0.0,
            // Transient interaction state, like the two popups beside it: a
            // fresh document is holding nothing.
            dragging_range: 0,
            range_drag_origin: String::new(),
            active_animations: self.active_animations.clone(),
            animation_underlying_cache: Default::default(),
            use_instance_cache: Default::default(),
            // The frame's samples travel with the overrides they belong to.
            use_instance_samples: self.use_instance_samples.clone(),
            animation_sample_time: self.animation_sample_time,
            style_change_pending: self.style_change_pending,
            finished_animations: self.finished_animations.clone(),
            transition_states: self.transition_states.clone(),
            prev_styles: if include_style_sources { self.prev_styles.clone() } else { HashMap::new() },
            transition_style_refs: if include_style_sources { self.transition_style_refs.clone() } else { HashMap::new() },
            pseudo_effect_owners: self.pseudo_effect_owners.clone(),
            starting_style_rendered: self.starting_style_rendered.clone(),
            animation_overrides: self.animation_overrides.clone(),
            custom_property_samples: self.custom_property_samples.clone(),
            custom_property_bases: self.custom_property_bases.clone(),
            custom_property_cascaded: self.custom_property_cascaded.clone(),
            animation_geometry_cache: Default::default(),
            needs_animation_frame: self.needs_animation_frame,
            smooth_scrolls: self.smooth_scrolls.clone(),
            pending_scroll_events: self.pending_scroll_events.clone(),
            active_scroll_events: Vec::new(),
            running_scroll_steps: false,
            pending_scrollend_events: self.pending_scrollend_events.clone(),
            // A snapshot does not replay the original's queued events.
            tasks: std::collections::VecDeque::new(),
            user_scroll_end_deadlines: self.user_scroll_end_deadlines.clone(),
            scroll_state: self.scroll_state.clone(),
            scrollbar_drag_scrolled: self.scrollbar_drag_scrolled,
            content_visibility_auto_ids: self.content_visibility_auto_ids.clone(),
            content_visibility_key: self.content_visibility_key,
            content_visibility_forced: self.content_visibility_forced,
            content_visibility_forced_nearest: self.content_visibility_forced_nearest,
            content_visibility_smooth_target: self.content_visibility_smooth_target,
            content_visibility_events: self.content_visibility_events.clone(),
            hover_changed: self.hover_changed,
            hover_sensitive_nodes: self.hover_sensitive_nodes.clone(),
            style_dirty: self.style_dirty || reset_scoped_transition_style,
            native_state_dirty: self.native_state_dirty,
            native_state_geometry_reusable: self.native_state_geometry_reusable,
            svg_structure_dirty: self.svg_structure_dirty.clone(),
            prev_hovered_box: self.prev_hovered_box,
            pending_announcements: self.pending_announcements.clone(),
            live_region_snapshots: self.live_region_snapshots.clone(),
            live_regions_initialized: self.live_regions_initialized,
            layout_generation: self.layout_generation,
            // A clone is mutated and rendered on its own (`loading` hands
            // page clones to hosts; tests render clones in cold renderers), so
            // it is another document to a renderer: it could reach its
            // source's layout generation with different content.
            document_serial: next_document_serial(),
            font_usage_generation: self.font_usage_generation,
            font_usage_wide_generation: self.font_usage_wide_generation,
            font_usage_changed_nodes: self.font_usage_changed_nodes.clone(),
            scroll_height_cache: std::cell::Cell::new(self.scroll_height_cache.get()),
            scroll_width_cache: std::cell::Cell::new(self.scroll_width_cache.get()),
            paged_layout: self.paged_layout.clone(),
            // Async image state is not cloned — cloned docs start with no pending fetches.
            pending_images: None,
            image_load_errors: self.image_load_errors.clone(),
            images_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pending_stylesheets: None,
            stylesheet_publication: None,
            pending_stylesheet_base: if include_style_sources { self.pending_stylesheet_base.clone() } else { None },
            on_form_event: None,
            on_navigate: None,
            on_title_change: None,
            on_dom_mutation: None,
            on_visibility_change: None, // callbacks not cloned
        }
    }
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("title", &self.title)
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: Document contains raw pointers (hovered_box, active_box, etc.) that are
// only used on the main thread. When sent across threads (e.g. background loading),
// these pointers are always null. The receiver must not dereference them until
// re-established on the owning thread.
unsafe impl Send for Document {}

pub(crate) fn find_node_by_path_mut<'a>(
    root: &'a mut WebCore,
    path: &[usize],
) -> Option<&'a mut WebCore> {
    let mut node = root;
    for &idx in path {
        if idx >= node.children.len() {
            return None;
        }
        node = &mut node.children[idx];
    }
    Some(node)
}

/// A fresh [`Document::document_serial`].
pub(crate) fn next_document_serial() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
