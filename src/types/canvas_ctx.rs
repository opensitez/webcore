//! The canvas 2D context state.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Canvas 2D Context ──────────────────────────────────────────────────────

/// A 2D drawing context for `<canvas>` elements.
/// Provides a subset of the HTML Canvas2D API for drawing shapes, text, and images.
pub struct CanvasContext {
    pub width: u32,
    pub height: u32,
    /// RGBA pixel buffer (premultiplied alpha, row-major).
    pub pixels: Vec<u8>,
    fill_r: u8,
    fill_g: u8,
    fill_b: u8,
    fill_a: u8,
    stroke_r: u8,
    stroke_g: u8,
    stroke_b: u8,
    stroke_a: u8,
    line_width: f32,
    font_size: f32,
}

impl CanvasContext {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
            fill_r: 0,
            fill_g: 0,
            fill_b: 0,
            fill_a: 255,
            stroke_r: 0,
            stroke_g: 0,
            stroke_b: 0,
            stroke_a: 255,
            line_width: 1.0,
            font_size: 16.0,
        }
    }

    /// Set fill color from CSS-style string: "#rgb", "#rrggbb", "rgb(r,g,b)", or named colors.
    pub fn set_fill_style(&mut self, color: &str) {
        if let Some(c) = crate::css::parse_color(color) {
            self.fill_r = c.r;
            self.fill_g = c.g;
            self.fill_b = c.b;
            self.fill_a = c.a;
        }
    }

    /// Set stroke color.
    pub fn set_stroke_style(&mut self, color: &str) {
        if let Some(c) = crate::css::parse_color(color) {
            self.stroke_r = c.r;
            self.stroke_g = c.g;
            self.stroke_b = c.b;
            self.stroke_a = c.a;
        }
    }

    pub fn set_line_width(&mut self, w: f32) {
        self.line_width = w;
    }
    pub fn set_font_size(&mut self, px: f32) {
        self.font_size = px;
    }

    /// Fill a rectangle.
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let x0 = x.max(0.0) as u32;
        let y0 = y.max(0.0) as u32;
        let x1 = ((x + w) as u32).min(self.width);
        let y1 = ((y + h) as u32).min(self.height);
        let (r, g, b, a) = (self.fill_r, self.fill_g, self.fill_b, self.fill_a);
        // Premultiply
        let pr = (r as u16 * a as u16 / 255) as u8;
        let pg = (g as u16 * a as u16 / 255) as u8;
        let pb = (b as u16 * a as u16 / 255) as u8;
        let stride = self.width as usize * 4;
        for py in y0..y1 {
            for px in x0..x1 {
                let i = py as usize * stride + px as usize * 4;
                if i + 3 < self.pixels.len() {
                    if a == 255 {
                        self.pixels[i] = r;
                        self.pixels[i + 1] = g;
                        self.pixels[i + 2] = b;
                        self.pixels[i + 3] = 255;
                    } else {
                        // Alpha blend (premultiplied)
                        let da = self.pixels[i + 3] as u16;
                        let ia = 255 - a as u16;
                        self.pixels[i] = (pr as u16 + self.pixels[i] as u16 * ia / 255) as u8;
                        self.pixels[i + 1] =
                            (pg as u16 + self.pixels[i + 1] as u16 * ia / 255) as u8;
                        self.pixels[i + 2] =
                            (pb as u16 + self.pixels[i + 2] as u16 * ia / 255) as u8;
                        self.pixels[i + 3] = (a as u16 + da * ia / 255) as u8;
                    }
                }
            }
        }
    }

    /// Clear a rectangle to transparent.
    pub fn clear_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let x0 = x.max(0.0) as u32;
        let y0 = y.max(0.0) as u32;
        let x1 = ((x + w) as u32).min(self.width);
        let y1 = ((y + h) as u32).min(self.height);
        let stride = self.width as usize * 4;
        for py in y0..y1 {
            let row = py as usize * stride;
            for px in x0..x1 {
                let i = row + px as usize * 4;
                if i + 3 < self.pixels.len() {
                    self.pixels[i] = 0;
                    self.pixels[i + 1] = 0;
                    self.pixels[i + 2] = 0;
                    self.pixels[i + 3] = 0;
                }
            }
        }
    }

    /// Stroke a rectangle outline.
    pub fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let lw = self.line_width;
        let saved = (self.fill_r, self.fill_g, self.fill_b, self.fill_a);
        self.fill_r = self.stroke_r;
        self.fill_g = self.stroke_g;
        self.fill_b = self.stroke_b;
        self.fill_a = self.stroke_a;
        self.fill_rect(x, y, w, lw); // top
        self.fill_rect(x, y + h - lw, w, lw); // bottom
        self.fill_rect(x, y, lw, h); // left
        self.fill_rect(x + w - lw, y, lw, h); // right
        self.fill_r = saved.0;
        self.fill_g = saved.1;
        self.fill_b = saved.2;
        self.fill_a = saved.3;
    }

    /// Fill a circle.
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32) {
        let r2 = radius * radius;
        let x0 = (cx - radius).max(0.0) as i32;
        let y0 = (cy - radius).max(0.0) as i32;
        let x1 = ((cx + radius) as i32 + 1).min(self.width as i32);
        let y1 = ((cy + radius) as i32 + 1).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                if dx * dx + dy * dy <= r2 {
                    let i = (py as usize * self.width as usize + px as usize) * 4;
                    if i + 3 < self.pixels.len() {
                        self.pixels[i] = self.fill_r;
                        self.pixels[i + 1] = self.fill_g;
                        self.pixels[i + 2] = self.fill_b;
                        self.pixels[i + 3] = self.fill_a;
                    }
                }
            }
        }
    }

    /// Draw a line from (x1,y1) to (x2,y2) using Bresenham.
    pub fn stroke_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32) {
        let (mut x, mut y) = (x1 as i32, y1 as i32);
        let (ex, ey) = (x2 as i32, y2 as i32);
        let dx = (ex - x).abs();
        let dy = -(ey - y).abs();
        let sx = if x < ex { 1 } else { -1 };
        let sy = if y < ey { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            if x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height {
                let i = (y as usize * self.width as usize + x as usize) * 4;
                if i + 3 < self.pixels.len() {
                    self.pixels[i] = self.stroke_r;
                    self.pixels[i + 1] = self.stroke_g;
                    self.pixels[i + 2] = self.stroke_b;
                    self.pixels[i + 3] = self.stroke_a;
                }
            }
            if x == ex && y == ey {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Copy pixel buffer to an WebCore's image_data for rendering.
    pub fn apply_to_node(&self, node: &mut WebCore) {
        node.image_data = Some(std::sync::Arc::new(self.pixels.clone()));
        node.image_data_width = self.width;
        node.image_data_height = self.height;
        node.image_width = self.width;
        node.image_height = self.height;
    }
}

/// Form interaction event — fired by the engine, handled by the host.
#[derive(Debug, Clone)]
pub struct FormEvent {
    /// Element tag (e.g. "input", "select", "textarea")
    pub tag: String,
    /// Element id attribute (empty if none)
    pub id: String,
    /// Element name attribute (empty if none)
    pub name: String,
    /// Event kind
    pub kind: FormEventKind,
    /// Stable node_id of the element.
    pub element: u32,
}

// FormEvent is now Send-safe (uses node_id instead of raw pointers)

#[derive(Debug, Clone)]
pub enum FormEventKind {
    /// Text input value changed (new value)
    Input(String),
    /// Value committed (e.g. Enter in text field, option selected)
    Change(String),
    /// Checkbox/radio toggled (new checked state)
    Toggle(bool),
    /// Button clicked (value attribute)
    Click(String),
    /// Form submitted (form element's action URL)
    Submit(String),
    /// Focus gained
    Focus,
    /// Focus lost
    Blur,
}

/// Callback type for form events. The host sets this to handle form interactions.
pub type FormEventCallback = Box<dyn FnMut(&FormEvent) + Send>;

/// A CSS rule that matched an element, stored for inspector display.
#[derive(Clone, Debug)]
pub struct MatchedRule {
    /// The original CSS selector text (e.g. ".container-fluid")
    pub selector: String,
    /// Property → value pairs from this rule
    pub declarations: Vec<(String, String)>,
    /// Specificity of the selector
    pub specificity: u32,
    /// Source: "ua" for user-agent, or the stylesheet URL/index
    pub source: String,
    /// Cascade layer name, empty for unlayered rules.
    pub layer: String,
    /// Resolved cascade layer rank; u32::MAX means unlayered.
    pub layer_rank: u32,
}

impl WebCore {
    /// Does this element DISPLAY an image — `<img>`, or `<input type=image>`?
    ///
    /// HTML §4.10.5.1.19: the Image Button state "represents an image and a
    /// submit button", and it takes `src`, `alt` and its dimensions exactly as
    /// `<img>` does. So every path that renders an image has to accept both,
    /// and gating on the TAG alone left an image input rendering as a text
    /// field — the parser even resolved its `src` and nothing read it.
    ///
    /// `type` is an ENUMERATED attribute, so its value is ASCII
    /// case-insensitive: `type="IMAGE"` is the same state.
    pub fn is_image_element(&self) -> bool {
        if self.tag == "img" {
            return true;
        }
        // An `<object>` whose image fails to load represents its fallback
        // children instead (HTML §4.8.7 "fallback content"); `<embed>` has none.
        if matches!(self.tag.as_str(), "object" | "embed") {
            return self.embedded_image_source().is_some()
                && !(self.tag == "object" && self.image_load_failed);
        }
        self.tag == "input"
            && self
                .attributes
                .get("type")
                .map(|t| crate::html::forms::normalized_input_type(t) == "image")
                .unwrap_or(false)
    }

    /// `<object data>` / `<embed src>` naming an image (HTML §4.8.7–8: the
    /// element then represents that image, like `<img>`). Without a fetch's
    /// Content-Type, an explicit `type` decides, else the URL's `data:` MIME
    /// type or file extension. Anything else stays a plugin/fallback box.
    pub(crate) fn embedded_image_source(&self) -> Option<&str> {
        if self.typed_svg_object_source().is_some() { return None; }
        let url = self.attributes.get(if self.tag == "object" { "data" } else { "src" })?.trim();
        if url.is_empty() { return None; }
        if let Some(kind) = self.attributes.get("type").map(|t| t.trim()).filter(|t| !t.is_empty()) {
            return kind.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("image/")).then_some(url);
        }
        if url.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("data:image/")) {
            return Some(url);
        }
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let ext = path.rsplit_once('.').map(|(_, ext)| ext).filter(|ext| !ext.contains('/'))?;
        ["png", "apng", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico", "svg"].iter()
            .any(|known| ext.eq_ignore_ascii_case(known)).then_some(url)
    }

    /// An explicitly typed SVG object that can navigate via the document
    /// loader. SVG Integration §2 gives an embedded SVG document its own
    /// document environment, including its stylesheet resource loads.
    pub(crate) fn typed_svg_object_source(&self) -> Option<&str> {
        if self.tag != "object" { return None; }
        let essence = self.attributes.get("type")?.split(';').next()?.trim();
        if !essence.eq_ignore_ascii_case("image/svg+xml") { return None; }
        let url = self.attributes.get("data")?.trim();
        if url.is_empty()
            || url.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
            || reqwest::Url::parse(url).is_ok_and(|url| !matches!(url.scheme(), "http" | "https" | "file"))
        {
            return None;
        }
        Some(url)
    }

    /// `<object data>` / `<embed src>` naming a document (HTML
    /// §4.8.7, §4.8.6: the element then gets a content navigable, like an
    /// iframe). Without a fetch's Content-Type, an explicit `type` decides,
    /// else a `data:text/html` URL or an `.html`/`.htm`/`.xhtml` path. `None`
    /// for images (see `embedded_image_source`) and everything else.
    pub(crate) fn nested_document_source(&self) -> Option<&str> {
        if let Some(svg) = self.typed_svg_object_source() { return Some(svg); }
        let attr = match self.tag.as_str() { "object" => "data", "embed" => "src", _ => return None };
        let url = self.attributes.get(attr)?.trim();
        if url.is_empty() { return None; }
        if let Some(kind) = self.attributes.get("type").map(|t| t.trim()).filter(|t| !t.is_empty()) {
            let essence = kind.split(';').next().unwrap_or(kind).trim();
            return (essence.eq_ignore_ascii_case("text/html")
                || essence.eq_ignore_ascii_case("application/xhtml+xml")).then_some(url);
        }
        if url.get(..14).is_some_and(|p| p.eq_ignore_ascii_case("data:text/html")) {
            return Some(url);
        }
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let ext = path.rsplit_once('.').map(|(_, ext)| ext).filter(|ext| !ext.contains('/'))?;
        ["html", "htm", "xhtml"].iter().any(|known| ext.eq_ignore_ascii_case(known)).then_some(url)
    }

    /// The element's resource (an image, or an object's document) failed to
    /// load; an `<object>` then shows its fallback content (HTML §4.8.7).
    pub(crate) fn resource_load_failed(&self) -> bool {
        self.image_load_failed
    }

    /// An `<object>` showing a nested document (not its fallback).
    pub(crate) fn object_shows_document(&self) -> bool {
        self.tag == "object" && self.nested_document_source().is_some() && !self.resource_load_failed()
    }

    /// An `<object>` or `<embed>` whose box shows a nested document. An
    /// embed never falls back (it has no fallback content, §4.8.6).
    pub(crate) fn shows_nested_document(&self) -> bool {
        self.object_shows_document() || (self.tag == "embed" && self.nested_document_source().is_some())
    }

    pub fn new(tag: impl Into<String>) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT_ID: AtomicU32 = AtomicU32::new(500_000);
        let tag = tag.into();
        let mut style = ComputedStyle::default();
        if tag == "#text" {
            style.box_.display = crate::types::Display::Inline;
        }
        Self {
            namespaces: crate::types::NamespaceMetadata::shared(if tag.starts_with('#') {
                crate::types::Namespace::None
            } else { crate::types::Namespace::Html }),
            tag,
            node_id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            custom_element_upgraded: false,
            style: std::sync::Arc::new(style),
            attributes: crate::dom::attrs::AttrMap::new(),
            text: String::new(),
            children: Vec::new(),
            layout: LayoutBox::default(),

            component_width: 0.0,
            component_height: 0.0,

            resolved_src: String::new(),
            native_image_requests: None,
            content_image: None,
            image_data: None,
            image_load_failed: false,
            counter_symbol_image: false,
            generated_content_image: false,
            image_is_fallback: false,
            image_data_width: 0,
            image_data_height: 0,
            image_width: 0,
            image_height: 0,
            image_source_density: 1.0,
            selected_source_dimensions: None,
            animated_image: None,
            animated_image_frame: 0,
            animated_image_last_tick: None,
            media_current_time: 0.0,
            media_duration: None,
            media_paused: true,
            media_ended: false,
            media_seeking: false,
            media_muted: false,
            media_buffering: false,
            external_video_overlay: false,

            bg_image_data: None,
            mask_images: None,
            bg_image_width: 0,
            bg_image_height: 0,
            bg_image_ratio_only: false,
            bg_image_resolution: 1.0,
            additional_bg_images: Vec::new(),
            svg_background_sources: Vec::new(),

            svg_document: None,
            svg_tree_path: None,
            svg_animation_overrides: Vec::new(),
            svg_animation_controls: Vec::new(),
            svg_animation_start_time: None,
            svg_viewbox_w: 0.0,
            svg_viewbox_h: 0.0,

            checkedness: false,
            dirty_checked: false,
            selectedness: false,
            dirty_selectedness: false,
            value_state: None,
            dirty_value: false,
            autofilled: false,
            input_cursor: 0,
            input_sel_anchor: 0,
            input_sel_direction: SelectionDirection::None,
            top_layer_kind: None,

            data: HashMap::new(),
            matched_rules: Vec::new(),
            shadow_root: None,
            hover_applied: false,
            cascade_dirty: false,
            has_dirty_descendant: false,
            has_dirty_layout_descendant: false,
            parser_suppressed: false,
            paint_state_flags: 0,
        }
    }

    /// Attach a shadow root to this element. Parses `html` as the shadow tree
    /// and extracts `<style>` blocks into a scoped stylesheet.
    pub fn attach_shadow(&mut self, mode: ShadowMode, html: &str) {
        // A render-tree shadow root has no document to hold template
        // contents; `Document::attach_shadow` builds none from markup.
        let (children, stylesheet, _template_contents) = Self::build_shadow_content(html);
        self.layout.layout_dirty = true;
        self.layout.intrinsic_dirty = true;
        self.layout.line_cache.clear();
        // The shadow root takes the next node id, so it can be named like any
        // other node.
        let node_id = crate::dom::arena::next_shadow_node_id();
        self.shadow_root = Some(Box::new(ShadowRoot {
            children,
            stylesheet,
            document_stylesheets: Vec::new(),
            style_scope_roots: Vec::new(),
            mode,
            node_id,
            delegates_focus: false,
            slot_assignment: SlotAssignment::Named,
            clonable: false,
            serializable: false,
            adopted_stylesheets: Vec::new(),
            slot_own_children: Vec::new(),
            manual_slots: Vec::new(),
        }));
    }

    /// `shadowRoot.innerHTML = html` — replace the CONTENT of an existing
    /// shadow root.
    ///
    /// ⛔ Not `attach_shadow` again. A `ShadowRoot` is a node with an identity
    /// that survives its content being rewritten: in a browser the object a
    /// page holds from `attachShadow()` is the same object after
    /// `root.innerHTML = …`. Re-attaching minted a NEW root id, so the id the
    /// caller was handed stopped naming anything — `node_type` on it answered
    /// 0 instead of 11. Everything else the root carries — the mode,
    /// `delegatesFocus`, `slotAssignment`, the adopted stylesheets — survives
    /// for the same reason.
    ///
    /// Returns the parsed templates' contents for the document to install
    /// (`Document::set_shadow_inner_html`), or `None` without a shadow root.
    pub(crate) fn set_shadow_content(&mut self, html: &str)
        -> Option<Vec<crate::dom::template::TemplateContent>>
    {
        let (children, stylesheet, template_contents) = Self::build_shadow_content(html);
        match self.shadow_root.as_mut() {
            Some(root) => {
                root.children = children;
                root.stylesheet = stylesheet;
                root.stylesheet.tree_scope = self.node_id;
                root.slot_own_children.clear();
                self.layout.layout_dirty = true;
                self.layout.intrinsic_dirty = true;
                self.layout.line_cache.clear();
                Some(template_contents)
            }
            None => None,
        }
    }

    /// Parse a shadow tree's markup into its children, its scoped sheet and
    /// its templates' contents (in tree order, `dom::template`).
    fn build_shadow_content(html: &str)
        -> (Vec<WebCore>, crate::css::Stylesheet, Vec<crate::dom::template::TemplateContent>)
    {
        let mut doc = crate::html::parse_html(html);
        let stylesheet = std::mem::take(&mut doc.stylesheet);
        let mut children = std::mem::take(&mut doc.root.children);
        // Move <body> children up: the parser wraps a fragment in
        // `<html><head></head><body>…`, and a shadow tree wants the CONTENT.
        //
        // Found by TAG, not by index. This asked whether body was the only
        // child, which stopped being true the moment the parser started
        // synthesising `<head>` as HTML §13.2.6 requires.
        //
        // A leading `<style>`/`<link>`/`<template>` was hoisted into the
        // synthesised `<head>`; as in fragment parsing it stays in place before the body
        // content (it is a sibling for `:nth-child()`), while `stylesheet`
        // already holds its rules.
        if let Some(at) = children.iter().position(|c| c.tag == "body") {
            let hoisted: Vec<WebCore> = children.iter_mut().find(|c| c.tag == "head")
                .map(|head| std::mem::take(&mut head.children).into_iter()
                    .filter(|c| matches!(c.tag.as_str(), "style" | "link" | "template")).collect())
                .unwrap_or_default();
            let body = std::mem::take(&mut children[at].children);
            children = hoisted;
            children.extend(body);
        }
        // ⛔ Renumber the whole shadow subtree.
        //
        // `parse_html` builds a FRESH document, whose node ids start at 1 —
        // the same numbers the host document has already handed out. Left
        // alone, a shadow child collides with a light-DOM node: asking a
        // shadow `<p>` for its rect answered the HOST's rect, because
        // `find_webcore` reached the light node with that id first. Every
        // node-keyed API — layout, hit-testing, event dispatch, the arena
        // bridge — was reading the wrong node.
        //
        // The shadow id space counts DOWN from just below the reserved
        // Window/Document ids while the arena counts up, so a number drawn
        // from it can never be an arena node's.
        fn renumber(node: &mut WebCore) {
            node.node_id = crate::dom::arena::next_shadow_node_id();
            for child in &mut node.children {
                renumber(child);
            }
        }
        // Before renumbering: the contents are found by the parsed ids.
        let template_contents = doc.export_template_contents(&children);
        for child in &mut children {
            renumber(child);
        }
        (children, stylesheet, template_contents)
    }

    pub fn get_attr(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(|s| s.as_str())
    }

    pub fn is_text_node(&self) -> bool {
        self.tag == "#text"
    }

    /// Whether this node is an ELEMENT.
    ///
    /// Everything that counts elements — `:nth-child`, `firstElementChild`,
    /// `children`, "does this box have any content" — used to spell the test
    /// `tag != "#text"`, which was exact only while text was the one non-element
    /// node that could appear. It is not: the DOM's non-element nodes all carry
    /// a `#`-prefixed name (`#text`, `#comment`, `#cdata-section`,
    /// `#document-fragment`), and a comment counted as an element would shift
    /// every `:nth-child` index after it and make an empty box non-empty.
    ///
    /// Asking the question once, by the naming rule the DOM already uses, is
    /// what keeps the next node kind from having to be added in fifty places.
    pub fn is_element(&self) -> bool {
        !self.tag.starts_with('#') && !self.is_pseudo_element()
    }

    /// Is this box the document element: the `<html>` of an HTML document,
    /// or the outermost `<svg>` of a standalone SVG document (never an
    /// `<svg>` inline in HTML)? The one definition `:root` and the other
    /// root-identity sites read (`data/wcdoc/cssgaps.md` row 57 phase B lists
    /// the `tag == "html"` sites still to move onto it).
    pub fn is_document_element(&self) -> bool {
        self.namespaces.is_document_element(&self.tag)
    }

    /// Is this a generated `::before` / `::after` box rather than a DOM node?
    ///
    /// The cascade materialises `content` as a real child box so layout and
    /// paint can treat it like anything else. It is NOT a node: a
    /// pseudo-element has no place in `childNodes`, is not counted by
    /// `:nth-child`, and cannot be serialized — `<::after>!</::after>` is not
    /// markup, and it was reaching the output of `serialize_html`.
    pub fn is_pseudo_element(&self) -> bool {
        self.tag.starts_with("::")
    }

    /// Number of direct children.
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// Whether this node has any children.
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    pub fn is_void(&self) -> bool {
        matches!(
            self.tag.as_str(),
            "br" | "hr"
                | "img"
                | "input"
                | "meta"
                | "link"
                | "col"
                | "area"
                | "base"
                | "embed"
                | "param"
                | "source"
                | "track"
                | "wbr"
        )
    }

    /// Returns the effective children for layout/render: shadow children if a
    /// shadow root is present, otherwise the normal children.
    pub fn effective_children(&self) -> &[WebCore] {
        if let Some(ref sr) = self.shadow_root {
            &sr.children
        } else {
            &self.children
        }
    }

    /// Box participation after native disclosure visibility, preserving the
    /// authored/computed display value for selectors and CSSOM.
    pub(crate) fn used_display(&self) -> Display {
        if self.layout.disclosure_content_skipped {
            Display::None
        } else if self.has_css_replacement_image() {
            match self.style.box_.display {
                Display::Contents => Display::None,
                Display::TableRow | Display::TableCell | Display::TableHeaderCell
                    | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
                    | Display::TableColumn | Display::TableColumnGroup => Display::Inline,
                display => display,
            }
        } else if self.style.box_.display == Display::Ruby {
            // A ruby container lays out as a plain inline box around its pairs.
            Display::Inline
        } else if self.style.box_.display == Display::RubyText || self.is_spanning_ruby_text_container() {
            // An annotation is an atomic box the inline formatter stacks over
            // its base (`push_ruby_annotation`); so is an annotation
            // container holding only an anonymous annotation.
            Display::InlineBlock
        } else {
            self.style.box_.display
        }
    }

    /// css-ruby-1 §2.3.2: an annotation container (`rtc`) with no `ruby-text`
    /// child holds a single anonymous annotation, which spans every base of
    /// its segment; it lays out as that annotation.
    pub(crate) fn is_spanning_ruby_text_container(&self) -> bool {
        !self.is_text_node() && self.style.ruby_part() == crate::types::RubyPart::TextContainer
            && !self.effective_children().iter()
                .any(|child| !child.is_text_node() && child.style.box_.display == Display::RubyText)
    }

    /// Whether this box lays out as a ruby annotation: a `ruby-text` box or
    /// a spanning annotation container.
    pub(crate) fn lays_out_as_ruby_annotation(&self) -> bool {
        !self.is_text_node() && self.style.box_.display == Display::RubyText || self.is_spanning_ruby_text_container()
    }

    /// Whether the box lays out as a list item: `used_display()` is
    /// `list-item`, or a box carrying the `list-item` keyword
    /// (`inline list-item`, `flow-root list-item`, ...).
    pub(crate) fn used_list_item(&self) -> bool {
        let display = self.used_display();
        display == Display::ListItem
            || (self.style.box_.list_item
                && matches!(display, Display::Inline | Display::InlineBlock | Display::FlowRoot | Display::Block))
    }

    pub(crate) fn prepare_disclosure_content(&mut self, skipped: bool) -> bool {
        let mut changed = self.layout.disclosure_content_skipped != skipped;
        self.layout.disclosure_content_skipped = skipped;
        if changed && skipped {
            crate::layout::clear_layout_box(self);
        }
        let details = self.tag == "details";
        if details {
            changed |= self.prepare_details_content_box();
        }
        // css-transforms-2 §4.1.2: the children of a used `preserve-3d` box
        // participate in its 3D rendering context; `display: contents`
        // passes its own participation through to its children.
        let children_in_3d = if crate::renderer::transform_3d::passes_3d_context_through(self) {
            self.layout.participates_in_3d_context
        } else {
            crate::renderer::transform_3d::used_preserve_3d(self)
        };
        for child in self.children.iter_mut()
            .chain(self.shadow_root.iter_mut().flat_map(|shadow| shadow.children.iter_mut()))
        {
            if child.layout.participates_in_3d_context != children_in_3d {
                child.layout.participates_in_3d_context = children_in_3d;
                child.layout.layout_dirty = true;
                child.layout.paint_dirty = true;
                changed = true;
            }
        }
        let closed = details && !self.attributes.contains_key("open");
        let mut found_summary = false;
        for child in &mut self.children {
            if child.layout.details_content_box {
                // The `::details-content` box keeps its own box while the
                // details is closed (`content-visibility: hidden`, from the
                // UA sheet), so its border and padding still show; only
                // `display: none` on it removes it, open or not. An author
                // `content-visibility: visible` overrides the UA rule and
                // shows the content of a closed details (HTML §15.3.8; WPT
                // details-pseudo-elements-002).
                let gone = skipped || child.style.box_.display == Display::None;
                let hidden = gone
                    || child.style.box_.content_visibility == crate::types::ContentVisibility::Hidden;
                changed |= child.layout.disclosure_content_skipped != gone;
                if gone && !child.layout.disclosure_content_skipped {
                    crate::layout::clear_layout_box(child);
                }
                child.layout.disclosure_content_skipped = gone;
                let mut inner = false;
                for grandchild in &mut child.children {
                    inner |= grandchild.prepare_disclosure_content(hidden);
                }
                if inner {
                    child.layout.layout_dirty = true;
                    child.layout.intrinsic_dirty = true;
                    child.layout.paint_dirty = true;
                }
                changed |= inner;
                continue;
            }
            let first_summary = details && !found_summary && child.tag == "summary";
            found_summary |= first_summary;
            // The details' own `::before`/`::after` are boxes of the details,
            // outside both slots of its shadow tree, so a closed details still
            // shows them (WPT details-before, details-after).
            let own_pseudo = details && matches!(child.tag.as_str(), "::before" | "::after");
            changed |= child.prepare_disclosure_content(skipped || (closed && !first_summary && !own_pseudo));
        }
        if let Some(shadow) = self.shadow_root.as_mut() {
            for child in &mut shadow.children {
                changed |= child.prepare_disclosure_content(skipped);
            }
        }
        if changed {
            self.layout.layout_dirty = true;
            self.layout.intrinsic_dirty = true;
            self.layout.paint_dirty = true;
        }
        changed
    }

    /// Build, refresh or remove the `::details-content` slot box of a
    /// `details` element (css-pseudo-4 §6, HTML §15.3.8).
    ///
    /// The box is an `anonymous-block` (node id 0) holding every child after
    /// the first `summary`, so selector matching, hit testing, client rects
    /// and flat text see through it like any other formatting wrapper, and
    /// the cascade unwraps it before restyling. Its style is the element's
    /// cascaded `::details-content` style, which the UA sheet always gives
    /// (`details::details-content { display: block }`), so every details has
    /// the box: inline and inline-block details lay their content out as one
    /// block (WPT details-summary-display-inline-002), and a flex or grid
    /// details has the slot as one item. The details' own `::before` and
    /// `::after` boxes stay outside it, first and last.
    ///
    /// Content before the first `summary` stays before it, outside the box:
    /// the box tree is the DOM here, and the wrapper is unwrapped in place,
    /// so moving that content after the summary would reorder the DOM.
    /// Returns whether the box tree changed.
    fn prepare_details_content_box(&mut self) -> bool {
        fn anonymous(node: &WebCore) -> bool {
            node.node_id == 0 && node.tag == "anonymous-block"
        }
        fn flatten(nodes: Vec<WebCore>, out: &mut Vec<WebCore>) {
            for node in nodes {
                if anonymous(&node) {
                    flatten(node.children, out);
                } else {
                    out.push(node);
                }
            }
        }
        fn own_pseudo(node: &WebCore) -> bool {
            matches!(node.tag.as_str(), "::before" | "::after")
        }
        fn summaries(nodes: &[WebCore], count: &mut usize, last_is_summary: &mut bool) {
            for node in nodes {
                if anonymous(node) {
                    summaries(&node.children, count, last_is_summary);
                } else if !own_pseudo(node) {
                    *count += usize::from(node.tag == "summary");
                    *last_is_summary = node.tag == "summary";
                }
            }
        }
        let slot_style = self.style.details_content_style.clone();
        let wrappers = self.children.iter().filter(|child| child.layout.details_content_box).count();
        let Some(slot_style) = slot_style else {
            if wrappers == 0 {
                return false;
            }
            let old = std::mem::take(&mut self.children);
            for child in old {
                if child.layout.details_content_box {
                    self.children.extend(child.children);
                } else {
                    self.children.push(child);
                }
            }
            self.mark_details_box_tree_changed();
            return true;
        };
        // Intact: one box, followed only by an `::after`, after a prefix
        // whose only summary ends it (or with no summary at all, an empty
        // prefix apart from a `::before`), and no own pseudo inside it.
        let after = usize::from(self.children.last().is_some_and(|last| last.tag == "::after"));
        let slot_index = self.children.len().checked_sub(1 + after);
        let intact = wrappers == 1 && slot_index.is_some_and(|index| self.children[index].layout.details_content_box) && {
            let index = slot_index.unwrap();
            let slot = &self.children[index];
            let prefix: Vec<&WebCore> = self.children[..index].iter().filter(|node| node.tag != "::before").collect();
            let (mut inside, mut inside_last) = (0, false);
            summaries(&slot.children, &mut inside, &mut inside_last);
            !slot.children.iter().any(own_pseudo)
                && if prefix.is_empty() {
                    inside == 0
                } else {
                    let (mut count, mut last_is_summary) = (0, false);
                    for node in &prefix {
                        summaries(std::slice::from_ref(*node), &mut count, &mut last_is_summary);
                    }
                    count == 1 && last_is_summary
                }
        };
        if intact {
            let slot = &mut self.children[slot_index.unwrap()];
            if std::sync::Arc::ptr_eq(&slot.style, &slot_style) {
                return false;
            }
            slot.style = slot_style;
            slot.layout.layout_dirty = true;
            slot.layout.intrinsic_dirty = true;
            slot.layout.paint_dirty = true;
            self.mark_details_box_tree_changed();
            return true;
        }
        let mut flat = Vec::with_capacity(self.children.len());
        flatten(std::mem::take(&mut self.children), &mut flat);
        let (pseudo_after, mut flat): (Vec<WebCore>, Vec<WebCore>) =
            flat.into_iter().partition(|child| child.tag == "::after");
        let split = flat.iter().position(|child| child.tag == "summary")
            .map_or_else(|| flat.iter().take_while(|child| child.tag == "::before").count(), |index| index + 1);
        let content = flat.split_off(split);
        self.children = flat;
        let mut slot = WebCore::new("anonymous-block");
        slot.node_id = 0;
        slot.style = slot_style;
        slot.layout.details_content_box = true;
        slot.layout.layout_dirty = true;
        slot.layout.intrinsic_dirty = true;
        slot.children = content;
        self.children.push(slot);
        self.children.extend(pseudo_after);
        self.mark_details_box_tree_changed();
        true
    }

    /// Whether this is a formatting wrapper (an anonymous block) that layout
    /// looks through to its children. The `::details-content` slot box is an
    /// anonymous block to the DOM, selector matching, the cascade and client
    /// rects, which see through it to the details' children, but to layout it
    /// is a block box of its own (HTML §15.3.8): a block in a block-in-inline
    /// split, a sticky containing block, a box hit testing stops at.
    pub(crate) fn is_layout_wrapper(&self) -> bool {
        self.tag == "anonymous-block" && !self.layout.details_content_box
    }

    fn mark_details_box_tree_changed(&mut self) {
        self.layout.line_cache.clear();
        self.layout.inline_runs.clear();
        self.layout.layout_dirty = true;
        self.layout.intrinsic_dirty = true;
        self.layout.paint_dirty = true;
        self.has_dirty_layout_descendant = true;
    }

    /// Mutable version of `effective_children`.
    pub fn effective_children_mut(&mut self) -> &mut Vec<WebCore> {
        if let Some(ref mut sr) = self.shadow_root {
            &mut sr.children
        } else {
            &mut self.children
        }
    }

    /// Resolve `<slot>` elements in the shadow tree by projecting light DOM children.
    /// Must be called before layout when a shadow root is present.
    pub fn resolve_slots(&mut self, viewport_w: f32, viewport_h: f32) {
        self.resolve_slots_in(viewport_w, viewport_h, &[]);
    }

    /// `resolve_slots` for a host whose light children sit inside shadow
    /// trees with the `enclosing` stylesheets, innermost first.
    pub(crate) fn resolve_slots_in(&mut self, viewport_w: f32, viewport_h: f32,
        enclosing: &[&crate::css::Stylesheet]) {
        if self.shadow_root.is_none() {
            return;
        }
        let host_for_selector = crate::css::cascade::projected_ancestor_info(self);
        let sr = self.shadow_root.as_mut().unwrap();
        // css-scoping-1 §3.2 / css-pseudo-4 §2: a shadow host's `::before`
        // and `::after` are the first and last children of its flat tree,
        // around the shadow root's contents. The cascade materializes them
        // among the light children (which a host does not lay out), so their
        // boxes are copied to the ends of the shadow children here, replacing
        // the copies of the previous pass (WPT css-shadow
        // `shadow-host-with-before-after`, `host-is-005`). The cascade
        // skips `::before`/`::after` children, and slots never project them.
        // A copy whose light box is unchanged (same node and style) keeps
        // its layout; a new or changed one is laid out afresh.
        let mut previous: Vec<WebCore> = Vec::new();
        sr.children.retain_mut(|child| {
            if !matches!(child.tag.as_str(), "::before" | "::after") { return true; }
            previous.push(std::mem::replace(child, WebCore::new("#removed")));
            false
        });
        let mut changed = false;
        let mut copy_of = |light: &WebCore| -> WebCore {
            match previous.iter().position(|old| old.tag == light.tag && old.node_id == light.node_id
                && std::sync::Arc::ptr_eq(&old.style, &light.style) && old.children.len() == light.children.len()
                && old.text == light.text)
            {
                Some(index) => previous.swap_remove(index),
                None => {
                    changed = true;
                    let mut copy = light.clone();
                    copy.layout.layout_dirty = true;
                    copy.layout.intrinsic_dirty = true;
                    copy.layout.paint_dirty = true;
                    copy.has_dirty_layout_descendant = true;
                    copy
                }
            }
        };
        if let Some(before) = self.children.iter().find(|child| child.tag == "::before") {
            sr.children.insert(0, copy_of(before));
        }
        if let Some(after) = self.children.iter().find(|child| child.tag == "::after") {
            sr.children.push(copy_of(after));
        }
        if changed || !previous.is_empty() {
            self.layout.layout_dirty = true;
            self.layout.intrinsic_dirty = true;
            self.layout.paint_dirty = true;
            self.has_dirty_layout_descendant = true;
            self.layout.cached_intrinsic_w.set(f32::NAN);
        }
        let sr = self.shadow_root.as_mut().unwrap();
        let manual = sr.manual_assignments().map(<[_]>::to_vec);
        let ShadowRoot { children, stylesheet, slot_own_children, .. } = &mut **sr;
        resolve_slots_inner(
            Some(&host_for_selector),
            children,
            &self.children,
            Some(stylesheet),
            enclosing,
            viewport_w,
            viewport_h,
            &mut vec![crate::css::matching::AncestorInfo { shadow_host: true, ..host_for_selector.clone() }],
            slot_own_children,
            manual.as_deref(),
        );
    }

    /// Collect all text content recursively.
    pub fn text_content(&self) -> String {
        if self.is_text_node() {
            return self.text.clone();
        }
        let mut out = self.text.clone();
        for child in &self.children {
            out.push_str(&child.text_content());
        }
        out
    }

    /// Find boxes matching a simple CSS selector (tag, .class, #id).
    pub fn query_selector_all<'a>(&'a self, selector: &str) -> Vec<&'a WebCore> {
        let mut results = Vec::new();
        self.collect_matching(selector, &mut results);
        results
    }

    fn collect_matching<'a>(&'a self, selector: &str, out: &mut Vec<&'a WebCore>) {
        if self.matches_simple_selector(selector) {
            out.push(self);
        }
        for child in &self.children {
            child.collect_matching(selector, out);
        }
    }

    fn matches_simple_selector(&self, selector: &str) -> bool {
        if selector.starts_with('#') {
            self.attributes.get("id").map(|s| s.as_str()) == Some(&selector[1..])
        } else if selector.starts_with('.') {
            let cls = &selector[1..];
            self.attributes
                .get("class")
                .map(|s| s.split_whitespace().any(|c| c == cls))
                .unwrap_or(false)
        } else {
            self.tag == selector
        }
    }
}
