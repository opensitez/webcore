//! CSS Painting API 1 — the document's paint worklet model.
//!
//! The state is the `paint` member of the document's worklet registries
//! (`Document::worklets`, `dom/worklets.rs`); nothing grows on a node or a
//! style. It holds the
//! document paint definitions (§3.3 `registerPaint()`) and the images
//! the definitions painted, keyed by box and image slot.
//!
//! Painting runs in two phases, so script never runs inside the display
//! list builder:
//! 1. **Build.** Where a `paint()` image reaches its concrete object size
//!    (`renderer::display_list_builder`), the builder asks
//!    [`PaintImages::lookup`] with a [`PaintImageRequest`]. Every request is
//!    recorded; a cached bitmap whose request matches is drawn, otherwise
//!    nothing is (an invalid image, §5).
//! 2. **Host step.** [`Document::collect_paint_work`] turns the latest
//!    build's requests into [`PaintWork`]: one per image whose definition,
//!    size, zoom, arguments or input-property values changed since it was
//!    painted. The script host runs the definition's `paint()` on the work's
//!    [`PaintCanvas`] and hands the result to
//!    [`Document::finish_paint_work`]; the next build draws it.
//!
//! webcore has no script engine: the only host today is the test replay
//! (`tests/script_replay.rs`). [`PaintHost`] with
//! [`Document::run_paint_worklets`] is the same loop for a host that does
//! not need the document while it paints.
//!
//! Invalidation is by key: a cached image is reused only while its request
//! and the hash of its definition generation, arguments and input values
//! are unchanged. Images no build asked for are evicted when the next
//! build's requests arrive, so the cache holds at most one image per
//! painted `paint()` slot.

use crate::css::{PropertyRegistration, ReifiedValue};
use crate::types::Document;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// Which `<image>` of a box a `paint()` fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaintSlot {
    /// A background layer: 0 is the first (top) layer, `n` is
    /// `additional_background_layers[n - 1]`.
    Background(u16),
    BorderImage,
    /// A mask layer (css-masking-1 §6.1 `mask-image`), numbered as
    /// background layers are: 0 is `mask_gradient`, `n` is
    /// `additional_mask_images[n - 1]`.
    Mask(u16),
}

/// What a build asks for: one `paint()` image of one box at its concrete
/// object size.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintImageRequest {
    pub node: u32,
    pub slot: PaintSlot,
    /// The canonical `paint()` text (`css::paint_function`).
    pub source: Box<str>,
    /// The concrete object size in CSS px, rounded to whole pixels as
    /// `PaintSize` reports it.
    pub width: u32,
    pub height: u32,
    /// Device pixels per CSS pixel the image is rastered at.
    pub device_pixel_ratio: f32,
}

/// A painted image: premultiplied RGBA, `width`×`height` device pixels.
#[derive(Clone, Debug)]
pub struct PaintBitmap {
    pub data: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

struct CacheEntry {
    request: PaintImageRequest,
    inputs: u64,
    /// `None`: an invalid image (no definition, bad arguments, or the
    /// callback threw).
    image: Option<PaintBitmap>,
}

/// The images the paint worklets produced, read by the display list
/// builder.
#[derive(Default)]
pub struct PaintImages {
    entries: HashMap<(u32, PaintSlot), CacheEntry>,
    /// The requests of the full build in progress; `None` until one starts.
    recorded: RefCell<Option<Vec<PaintImageRequest>>>,
    /// Misses of partial rebuilds (a hovered subtree whose box resized):
    /// added to the shown set without evicting anything.
    missed: RefCell<Vec<PaintImageRequest>>,
    /// Bumped whenever a shown image's pixels change, for caches of
    /// rastered content (a retained scroll texture) to key on.
    epoch: u64,
}

impl PaintImages {
    /// A full build starts: its requests replace the shown set when the
    /// host next collects work. Partial rebuilds (a hovered subtree, a
    /// capture) look images up without starting one, so they never evict.
    pub fn begin_recording(&self) {
        *self.recorded.borrow_mut() = Some(Vec::new());
    }

    /// The bitmap painted for `request`, if one was painted for exactly
    /// that box, slot, source, size and ratio. Records the request while a
    /// full build is recording.
    pub fn lookup(&self, request: PaintImageRequest) -> Option<PaintBitmap> {
        let image = self.entries.get(&(request.node, request.slot))
            .filter(|entry| entry.request == request)
            .and_then(|entry| entry.image.clone());
        let mut recorded = self.recorded.borrow_mut();
        match recorded.as_mut() {
            Some(recorded) if recorded.len() < MAX_IMAGES => recorded.push(request),
            Some(_) => {}
            None if image.is_none() && !self.entries.get(&(request.node, request.slot))
                .is_some_and(|entry| entry.request == request) => {
                let mut missed = self.missed.borrow_mut();
                if missed.len() < MAX_IMAGES { missed.push(request); }
            }
            None => {}
        }
        image
    }

    /// See [`PaintImages::epoch`](PaintImages).
    pub(crate) fn epoch(&self) -> u64 { self.epoch }

    fn take_recorded(&self) -> Option<Vec<PaintImageRequest>> {
        self.recorded.borrow_mut().take()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize { self.entries.len() }
}

/// Paint images one document keeps at most (a bound on requests per build).
const MAX_IMAGES: usize = 4096;
/// The largest bitmap a paint worklet draws on, in device pixels.
const MAX_PIXELS: u64 = 1 << 24;

/// A document paint definition (css-paint-api-1 §3.2).
#[derive(Clone, Debug)]
pub struct PaintDefinition {
    pub input_properties: Vec<String>,
    pub input_arguments: Vec<PropertyRegistration>,
    /// `contextOptions.alpha`.
    pub alpha: bool,
}

#[cfg(any(test, feature = "replay"))]
#[derive(Clone)]
pub(crate) struct ReplayPaintModule {
    pub url: String,
    pub inline_source: Option<String>,
    pub error: Option<String>,
}

#[cfg(any(test, feature = "replay"))]
#[derive(Clone)]
pub(crate) struct ReplayPaintModules {
    pub root: std::path::PathBuf,
    pub page_dir: std::path::PathBuf,
    pub entries: Vec<ReplayPaintModule>,
}

/// The document's paint worklet state.
#[derive(Default)]
pub struct PaintWorkletState {
    definitions: HashMap<String, PaintDefinition>,
    /// Bumped by every registration, so images painted before it repaint.
    generation: u64,
    pub images: PaintImages,
    #[cfg(any(test, feature = "replay"))]
    pub(crate) replay_modules: Option<ReplayPaintModules>,
    /// The requests of the latest build: the images the page shows now.
    wanted: Vec<PaintImageRequest>,
    /// Shown images whose pixels changed since the host last took them
    /// ([`Document::take_paint_damage`]).
    damaged: Vec<(u32, PaintSlot)>,
}

/// One paint callback to run (css-paint-api-1 §6.2 "invoke a paint
/// callback").
pub struct PaintWork {
    pub request: PaintImageRequest,
    pub name: String,
    /// `PaintSize` (CSS px).
    pub width: f32,
    pub height: f32,
    pub device_pixel_ratio: f32,
    /// The `StylePropertyMapReadOnly` of the definition's input properties:
    /// each name with its reified values, in `inputProperties` order.
    pub properties: Vec<(String, Vec<ReifiedValue>)>,
    /// The `paint()` arguments, reified by `inputArguments`.
    pub arguments: Vec<Vec<ReifiedValue>>,
    pub alpha: bool,
    inputs: u64,
}

impl PaintWork {
    /// A fresh `PaintRenderingContext2D` for this invocation: the bitmap at
    /// the concrete size times the device pixel ratio, its transform
    /// scaled by that ratio (§6.1), opaque black when `alpha` is false.
    pub fn canvas(&self) -> PaintCanvas {
        let ratio = self.device_pixel_ratio;
        let width = ((self.width * ratio).round() as u32).max(1);
        let height = ((self.height * ratio).round() as u32).max(1);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        if !self.alpha {
            pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
        }
        let mut canvas = PaintCanvas { surfaces: crate::canvas::CanvasSurfaces::default(), pixels, width, height,
            alpha: self.alpha };
        if ratio != 1.0 {
            canvas.with_context(|ctx| ctx.scale(ratio, ratio));
        }
        canvas
    }
}

/// The bitmap and 2D context state of one paint invocation.
pub struct PaintCanvas {
    surfaces: crate::canvas::CanvasSurfaces,
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    alpha: bool,
}

impl PaintCanvas {
    /// Draw through the WHATWG 2D context (the same implementation as a
    /// `<canvas>`'s).
    pub fn with_context<R>(&mut self, f: impl FnOnce(&mut dyn crate::canvas::Canvas) -> R) -> Option<R> {
        self.surfaces.with_context_syntax(0, &mut self.pixels, self.width, self.height,
            crate::canvas::browser_canvas_syntax(), f)
    }

    pub fn size(&self) -> (u32, u32) { (self.width, self.height) }

    fn into_bitmap(mut self) -> PaintBitmap {
        if !self.alpha {
            // An opaque context's bitmap has no transparent pixels: what a
            // clear left is black (HTML §4.12.5.1.1).
            self.pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
        }
        PaintBitmap { data: Arc::new(self.pixels), width: self.width, height: self.height }
    }
}

/// A script host that paints without the document.
pub trait PaintHost {
    /// Run `work`'s paint callback on `canvas`. `false` when it threw (or
    /// the host has no instance of the class), which makes the image
    /// invalid.
    fn paint(&mut self, work: &PaintWork, canvas: &mut PaintCanvas) -> bool;
}

/// Why `registerPaint()` throws (css-paint-api-1 §3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterPaintError {
    /// An empty name or an input argument syntax that does not parse.
    TypeError,
    /// The name is already registered.
    InvalidModificationError,
}

impl RegisterPaintError {
    pub fn name(self) -> &'static str {
        match self { Self::TypeError => "TypeError", Self::InvalidModificationError => "InvalidModificationError" }
    }
}

impl Document {
    /// css-paint-api-1 §3.3 `registerPaint(name, paintCtor)`, after the
    /// host read the class's static `inputProperties`, `inputArguments` and
    /// `contextOptions`. Input properties that name no CSS property are
    /// dropped.
    pub fn register_paint(&mut self, name: &str, input_properties: &[String], input_arguments: &[String],
        alpha: bool) -> Result<(), RegisterPaintError> {
        if name.is_empty() { return Err(RegisterPaintError::TypeError); }
        if self.paint_definition(name).is_some() {
            return Err(RegisterPaintError::InvalidModificationError);
        }
        let input_arguments = input_arguments.iter()
            .map(|syntax| crate::css::argument_syntax(syntax).ok_or(RegisterPaintError::TypeError))
            .collect::<Result<Vec<_>, _>>()?;
        let input_properties = input_properties.iter()
            .filter(|property| property.starts_with("--")
                || crate::css::properties::resolve(&property.to_ascii_lowercase()) != crate::css::properties::PropertyId::Unknown)
            .cloned().collect();
        // The boxes already showing `paint(name)` (an invalid image until
        // now) are damaged, so the host's next frame rebuilds and requests
        // them (§3.2: the definition now exists for their images).
        let mut using = Vec::new();
        let uses = |source: Option<&str>| source.and_then(crate::css::paint_function::parse)
            .is_some_and(|function| function.name == name);
        crate::types::Document::walk_all(&self.root, &mut |node| {
            let style = &node.style;
            if uses(style.rare().background_image_source.as_deref()) {
                using.push((node.node_id, PaintSlot::Background(0)));
            }
            for (index, layer) in style.rare().additional_background_layers.iter().enumerate() {
                if uses(layer.image_source.as_deref()) {
                    using.push((node.node_id, PaintSlot::Background(u16::try_from(index + 1).unwrap_or(u16::MAX))));
                }
            }
            if uses(Some(style.border.border_image_source.trim())) {
                using.push((node.node_id, PaintSlot::BorderImage));
            }
            let rare = style.rare();
            for (index, image) in std::iter::once(rare.mask_gradient.as_deref())
                .chain(rare.additional_mask_images.iter().map(|layer| layer.gradient.as_deref())).enumerate()
            {
                if image.is_some_and(|image| image.is_paint() && uses(Some(image.source.as_str()))) {
                    using.push((node.node_id, PaintSlot::Mask(u16::try_from(index).unwrap_or(u16::MAX))));
                }
            }
        });
        let state = &mut self.worklets.get_or_insert_with(Default::default).paint;
        state.definitions.insert(name.to_string(), PaintDefinition { input_properties, input_arguments, alpha });
        state.generation += 1;
        for key in using {
            if !state.damaged.contains(&key) { state.damaged.push(key); }
        }
        Ok(())
    }

    pub fn paint_definition(&self, name: &str) -> Option<&PaintDefinition> {
        self.worklets.as_ref()?.paint.definitions.get(name)
    }

    /// The images the display list builder draws `paint()` with; `None`
    /// on a page that never registered a paint worklet.
    pub fn paint_images(&self) -> Option<&PaintImages> {
        self.worklets.as_deref().map(|worklets| &worklets.paint.images)
    }

    /// The paint callbacks to run for the latest build: one per shown
    /// `paint()` image whose cached bitmap is missing or stale. Images
    /// with no definition or arguments that do not match it become invalid
    /// here, without a callback.
    pub fn collect_paint_work(&mut self) -> Vec<PaintWork> {
        let Some(mut worklets) = self.worklets.take() else { return Vec::new() };
        let state = &mut worklets.paint;
        if let Some(recorded) = state.images.take_recorded() {
            let mut wanted: Vec<PaintImageRequest> = Vec::with_capacity(recorded.len());
            for request in recorded {
                // A box built twice (fragments) keeps its last request.
                wanted.retain(|other| (other.node, other.slot) != (request.node, request.slot));
                wanted.push(request);
            }
            state.images.entries.retain(|key, _| wanted.iter().any(|request| (request.node, request.slot) == *key));
            state.wanted = wanted;
        }
        for request in state.images.missed.take() {
            state.wanted.retain(|other| (other.node, other.slot) != (request.node, request.slot));
            state.wanted.push(request);
        }
        let mut work = Vec::new();
        for request in state.wanted.clone() {
            let Some(function) = crate::css::paint_function::parse(&request.source) else { continue };
            let name = function.name.into_owned();
            let definition = state.definitions.get(&name);
            let properties = definition.map(|definition| self.paint_input_properties(request.node, definition))
                .unwrap_or_default();
            let arguments = definition.and_then(|definition| paint_arguments(function.args, definition));
            let inputs = {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                state.generation.hash(&mut hasher);
                for (property, values) in &properties {
                    property.hash(&mut hasher);
                    for value in values {
                        value.class.hash(&mut hasher);
                        value.text.hash(&mut hasher);
                        // A `CSSImageValue` the callback may `drawImage`:
                        // its arrival in the decoded-image cache re-runs it.
                        if value.class == "CSSImageValue" {
                            crate::css::extract_url(&value.text).is_some_and(|url|
                                crate::cached_decoded_image_ready(&crate::html::resolve_url(&url, &self.base_url)).is_some())
                                .hash(&mut hasher);
                        }
                    }
                }
                hasher.finish()
            };
            let key = (request.node, request.slot);
            if state.images.entries.get(&key).is_some_and(|entry| entry.request == request && entry.inputs == inputs) {
                continue;
            }
            let pixels = (request.width as f64 * request.device_pixel_ratio as f64).round()
                * (request.height as f64 * request.device_pixel_ratio as f64).round();
            let (Some(definition), Some(arguments)) = (definition, arguments) else {
                if state.images.entries.insert(key, CacheEntry { request, inputs, image: None })
                    .is_some_and(|old| old.image.is_some()) { state.damaged.push(key); state.images.epoch += 1; }
                continue;
            };
            if request.width == 0 || request.height == 0 || pixels > MAX_PIXELS as f64 {
                if state.images.entries.insert(key, CacheEntry { request, inputs, image: None })
                    .is_some_and(|old| old.image.is_some()) { state.damaged.push(key); state.images.epoch += 1; }
                continue;
            }
            work.push(PaintWork {
                width: request.width as f32,
                height: request.height as f32,
                device_pixel_ratio: request.device_pixel_ratio,
                name,
                properties,
                arguments,
                alpha: definition.alpha,
                inputs,
                request,
            });
        }
        self.worklets = Some(worklets);
        work
    }

    /// Store what a paint callback drew (`None`: it threw, so the image is
    /// invalid). Returns whether the shown images changed.
    pub fn finish_paint_work(&mut self, work: PaintWork, canvas: Option<PaintCanvas>) -> bool {
        let Some(state) = self.worklets.as_deref_mut().map(|worklets| &mut worklets.paint) else { return false };
        let key = (work.request.node, work.request.slot);
        let image = canvas.map(PaintCanvas::into_bitmap);
        let changed = image.is_some() || state.images.entries.get(&key).is_some_and(|entry| entry.image.is_some());
        state.images.entries.insert(key, CacheEntry { request: work.request, inputs: work.inputs, image });
        if changed {
            state.images.epoch += 1;
            if !state.damaged.contains(&key) { state.damaged.push(key); }
        }
        changed
    }

    /// The document rects whose `paint()` images changed since the last
    /// call, for the host to invalidate the way a decoded background image
    /// does (`Renderer::invalidate_resource_paint_rects`): the box's border
    /// box, and for a border image the area its `border-image-outset`
    /// extends to. Retained tiles outside them stay valid.
    pub fn take_paint_damage(&mut self) -> Vec<crate::types::Rect> {
        let Some(state) = self.worklets.as_deref_mut().map(|worklets| &mut worklets.paint) else { return Vec::new() };
        let damaged = std::mem::take(&mut state.damaged);
        damaged.into_iter().filter_map(|(node, slot)| {
            // A generated box (`::before`, `::first-letter`) has a shadow id
            // `find_webcore` does not reach: it is found in the box tree
            // under its originating element, whose border box stands in
            // when the generated box has none of its own. Only a box that
            // is gone entirely damages the whole document.
            let Some(webcore) = self.find_webcore(node) else {
                let rect = generated_box_damage(&self.root, node).unwrap_or_else(|| {
                    WHOLE_DOCUMENT_PAINT_DAMAGE.with(|count| count.set(count.get() + 1));
                    crate::types::Rect::new(0.0, 0.0, 1.0e7, 1.0e7)
                });
                return Some(rect);
            };
            // The root's and body's backgrounds paint the canvas.
            if matches!(webcore.tag.as_str(), "html" | "body") && matches!(slot, PaintSlot::Background(_)) {
                return Some(crate::types::Rect::new(0.0, 0.0, 1.0e7, 1.0e7));
            }
            let rect = webcore.layout.border_rect;
            Some(match slot {
                PaintSlot::Background(_) | PaintSlot::Mask(_) => rect,
                PaintSlot::BorderImage => self.border_image_outset_rect(node, rect),
            })
        }).filter(|rect| rect.w > 0.0 && rect.h > 0.0).collect()
    }

    /// `rect` (a border box) grown by the computed `border-image-outset`
    /// (absolute lengths, or numbers times the border widths).
    fn border_image_outset_rect(&self, node: u32, rect: crate::types::Rect) -> crate::types::Rect {
        let value = self.computed_style_property_current(node, "border-image-outset");
        let parts: Vec<&str> = value.split_whitespace().collect();
        let width = |side: &str| self.computed_style_property_current(node, &format!("border-{side}-width"))
            .trim_end_matches("px").parse::<f32>().unwrap_or(0.0);
        let side = |index: usize, name: &str| -> f32 {
            let token = match parts.len() { 1 => parts[0], 2 => parts[index % 2], 3 => parts[if index == 3 { 1 } else { index }],
                _ => parts.get(index).copied().unwrap_or("0") };
            match token.strip_suffix("px") {
                Some(px) => px.parse().unwrap_or(0.0),
                None => token.parse::<f32>().map_or(0.0, |n| n * width(name)),
            }.max(0.0)
        };
        let [top, right, bottom, left] = [side(0, "top"), side(1, "right"), side(2, "bottom"), side(3, "left")];
        crate::types::Rect::new(rect.x - left, rect.y - top, rect.w + left + right, rect.h + top + bottom)
    }

    /// [`collect_paint_work`](Self::collect_paint_work), each callback run
    /// by `host`, then [`finish_paint_work`](Self::finish_paint_work).
    /// Whether any shown image changed (the display list must be rebuilt).
    pub fn run_paint_worklets(&mut self, host: &mut dyn PaintHost) -> bool {
        let mut changed = false;
        for work in self.collect_paint_work() {
            let mut canvas = work.canvas();
            let painted = host.paint(&work, &mut canvas);
            changed |= self.finish_paint_work(work, painted.then_some(canvas));
        }
        changed
    }

    /// The input properties of `node` for `definition`, reified.
    fn paint_input_properties(&self, node: u32, definition: &PaintDefinition) -> Vec<(String, Vec<ReifiedValue>)> {
        // A `::before`/`::after`/`::first-letter` box is no element: its
        // own computed style holds the values.
        // Generated boxes have shadow ids, found in the box tree.
        let pseudo_style = match self.find_webcore(node) {
            Some(found) => found.is_pseudo_element().then(|| found.style.clone()),
            None => generated_box(&self.root, node).map(|(_, generated)| generated.style.clone()),
        };
        definition.input_properties.iter().map(|property| {
            let value = match &pseudo_style {
                Some(style) => self.computed_style_property_with_style(node, property, style),
                None => self.computed_style_property_current(node, property),
            };
            let values = match self.stylesheet.registered_properties.get(property.as_str()) {
                Some(registration) => registration.reify(&value),
                None => crate::css::reify_unregistered(property, &value),
            };
            (property.clone(), values)
        }).collect()
    }
}

thread_local! {
    /// Paint damage that fell back to the whole document (a damaged box
    /// that is in neither the DOM nor the box tree). Debug counter.
    pub(crate) static WHOLE_DOCUMENT_PAINT_DAMAGE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Box `id` in the box tree with its parent: generated boxes (`::before`,
/// `::first-letter`) have shadow ids `find_webcore` does not reach. An
/// iterative walk, so DOM depth costs heap, not stack.
fn generated_box(root: &crate::types::WebCore, id: u32)
    -> Option<(&crate::types::WebCore, &crate::types::WebCore)> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let shadow = node.shadow_root.as_ref().map(|shadow| shadow.children.as_slice()).unwrap_or_default();
        for child in shadow.iter().chain(&node.children) {
            if child.node_id == id { return Some((node, child)); }
            pending.push(child);
        }
    }
    None
}

/// The damage rect of generated box `id`: its own border box, or its
/// originating element's when the generated box has an empty one.
fn generated_box_damage(root: &crate::types::WebCore, id: u32) -> Option<crate::types::Rect> {
    let (owner, generated) = generated_box(root, id)?;
    let own = generated.layout.border_rect;
    Some(if own.w > 0.0 && own.h > 0.0 { own } else { owner.layout.border_rect })
}

/// The `paint()` arguments matched against `inputArguments` (§5: a count
/// or syntax mismatch makes the image invalid), reified.
fn paint_arguments(args: Option<&str>, definition: &PaintDefinition) -> Option<Vec<Vec<ReifiedValue>>> {
    let parts = args.map(crate::css::value_parse::split_top_level_commas).unwrap_or_default();
    if parts.len() != definition.input_arguments.len() { return None; }
    parts.iter().zip(&definition.input_arguments).map(|(part, syntax)| {
        let computed = syntax.compute_context_free(part.trim())?;
        Some(syntax.reify(&computed))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fill;
    impl PaintHost for Fill {
        fn paint(&mut self, work: &PaintWork, canvas: &mut PaintCanvas) -> bool {
            if work.name == "throws" { return false; }
            let color = work.arguments.first().map_or("green".to_string(), |argument| argument[0].text.clone());
            canvas.with_context(|ctx| {
                ctx.set_fill_style_css(&color);
                ctx.fill_rect(0.0, 0.0, work.width, work.height);
            });
            true
        }
    }

    fn request(node: u32, source: &str, width: u32) -> PaintImageRequest {
        PaintImageRequest { node, slot: PaintSlot::Background(0), source: source.into(), width, height: 10,
            device_pixel_ratio: 1.0 }
    }

    fn doc() -> Document { crate::html::parse_html("<div id=a></div>") }

    #[test]
    fn paint_worklet_paints_requested_images_and_reuses_them_by_key() {
        let mut doc = doc();
        doc.register_paint("box", &[], &["<color>".into()], true).unwrap();
        assert_eq!(doc.register_paint("box", &[], &[], true), Err(RegisterPaintError::InvalidModificationError));
        assert_eq!(doc.register_paint("", &[], &[], true), Err(RegisterPaintError::TypeError));
        assert_eq!(doc.register_paint("bad", &[], &["<nope>".into()], true), Err(RegisterPaintError::TypeError));
        let images = doc.paint_images().unwrap();
        images.begin_recording();
        assert!(images.lookup(request(1, "paint(box, red)", 20)).is_none(), "nothing painted yet");
        assert!(doc.run_paint_worklets(&mut Fill));
        let image = doc.paint_images().unwrap().lookup(request(1, "paint(box, red)", 20)).unwrap();
        assert_eq!((image.width, image.height), (20, 10));
        assert_eq!(&image.data[..4], &[255, 0, 0, 255]);
        // The same request needs no new callback; a new size does.
        assert!(doc.collect_paint_work().is_empty());
        doc.paint_images().unwrap().begin_recording();
        assert!(doc.paint_images().unwrap().lookup(request(1, "paint(box, red)", 30)).is_none());
        let work = doc.collect_paint_work();
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].arguments[0][0].class, "CSSStyleValue");
    }

    #[test]
    fn paint_worklet_invalid_images_paint_nothing() {
        let mut doc = doc();
        doc.register_paint("box", &[], &["<color>".into()], true).unwrap();
        doc.register_paint("throws", &[], &[], true).unwrap();
        let images = doc.paint_images().unwrap();
        images.begin_recording();
        images.lookup(request(1, "paint(missing)", 10));
        images.lookup(request(2, "paint(box)", 10));
        images.lookup(request(3, "paint(box, 10px)", 10));
        images.lookup(request(4, "paint(throws)", 10));
        assert!(!doc.run_paint_worklets(&mut Fill));
        let images = doc.paint_images().unwrap();
        for (node, source) in [(1, "paint(missing)"), (2, "paint(box)"), (3, "paint(box, 10px)"), (4, "paint(throws)")] {
            assert!(images.lookup(request(node, source, 10)).is_none(), "{source}");
        }
        // A registration after the fact repaints the image that lacked it.
        doc.collect_paint_work();
        doc.register_paint("missing", &[], &[], false).unwrap();
        doc.paint_images().unwrap().begin_recording();
        doc.paint_images().unwrap().lookup(request(1, "paint(missing)", 10));
        assert!(doc.run_paint_worklets(&mut Fill));
        let image = doc.paint_images().unwrap().lookup(request(1, "paint(missing)", 10)).unwrap();
        assert_eq!(&image.data[..4], &[0, 128, 0, 255]);
    }

    #[test]
    fn paint_worklet_cache_keeps_only_what_the_last_build_showed() {
        let mut doc = doc();
        doc.register_paint("box", &[], &[], true).unwrap();
        // A box whose size animates: every frame asks for a new size.
        for width in 1..50 {
            doc.paint_images().unwrap().begin_recording();
            doc.paint_images().unwrap().lookup(request(1, "paint(box)", width));
            doc.paint_images().unwrap().lookup(request(2, "paint(box)", 5));
            doc.run_paint_worklets(&mut Fill);
            assert!(doc.paint_images().unwrap().len() <= 2);
        }
        // A partial rebuild (no recording) evicts nothing.
        doc.paint_images().unwrap().lookup(request(1, "paint(box)", 49));
        doc.run_paint_worklets(&mut Fill);
        assert_eq!(doc.paint_images().unwrap().len(), 2);
        // A partial rebuild that misses (box 1 resized) asks for the new size.
        doc.paint_images().unwrap().lookup(request(1, "paint(box)", 60));
        assert_eq!(doc.collect_paint_work().len(), 1);
        // A full build without box 2 evicts it.
        doc.paint_images().unwrap().begin_recording();
        doc.paint_images().unwrap().lookup(request(1, "paint(box)", 49));
        doc.run_paint_worklets(&mut Fill);
        assert_eq!(doc.paint_images().unwrap().len(), 1);
    }

    #[test]
    fn paint_worklet_reads_input_properties_and_opaque_contexts() {
        let mut doc = crate::html::parse_html("<div id=a style='--size: 7; width: 10px'></div>");
        let id = doc.get_element_by_id("a").unwrap();
        doc.register_paint("p", &["--size".into(), "width".into(), "not-a-property".into()], &[], false).unwrap();
        doc.paint_images().unwrap().begin_recording();
        doc.paint_images().unwrap().lookup(PaintImageRequest { node: id, slot: PaintSlot::BorderImage,
            source: "paint(p)".into(), width: 4, height: 2, device_pixel_ratio: 2.0 });
        let work = doc.collect_paint_work();
        assert_eq!(work.len(), 1);
        let names: Vec<_> = work[0].properties.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["--size", "width"]);
        assert_eq!(work[0].properties[0].1[0].class, "CSSUnparsedValue");
        assert_eq!(work[0].properties[0].1[0].text, "7");
        let canvas = work[0].canvas();
        assert_eq!(canvas.size(), (8, 4), "the bitmap is at the device pixel ratio");
        assert_eq!(&canvas.pixels[..4], &[0, 0, 0, 255], "an opaque context starts black");
    }
}
