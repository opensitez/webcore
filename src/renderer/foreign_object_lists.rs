//! Per-`<foreignObject>` display lists for the inline SVG raster.
//!
//! A projected foreignObject is a layout root (`layout::foreign_object`).
//! While the display-list builder rasters an inline `<svg>` that holds one,
//! it records each foreignObject subtree into its own list in CSS pixels
//! (document space, the subtree laid out at the svg's content origin) and
//! installs them here for the duration of the raster ([`Installed`]). The
//! SVG painter (`svg::paint::paint_foreign_object`) then replays the list
//! under the element's CTM through `display_list_replay` ([`paint`]), so the
//! list is independent of the raster scale.
//!
//! Lists are cached per thread by node id and a digest of the subtree
//! (style identities, text, image readiness, rects and scroll offsets):
//! a paint-only change (`:hover` colour) or a late image changes the
//! digest, and the same digest goes into the svg raster key
//! (`svg_raster_cache`), so neither the list nor the raster goes stale.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use tiny_skia::{Mask, Pixmap, PixmapPaint, Transform};

use super::display_list::{DisplayList, PaintCmd};
use crate::types::WebCore;

/// One foreignObject's recorded subtree.
#[derive(Clone)]
pub(crate) struct ForeignObjectList {
    pub(crate) list: Arc<DisplayList>,
    /// The foreignObject's border-box origin in document space: local
    /// (viewport) coordinates are document coordinates minus this.
    pub(crate) origin: (f32, f32),
    pub(crate) digest: u64,
}

const CACHE_LIMIT: usize = 128;

thread_local! {
    /// The foreignObject being recorded as a root: its own effects
    /// (transform, opacity, filter, clip-path, mask, blending) are applied
    /// by the SVG painter, so its box records without them.
    static RECORDING_ROOT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static CACHE: RefCell<HashMap<u32, ForeignObjectList>> = RefCell::new(HashMap::new());
    /// The native tree of the document-root `<svg>` whose foreignObjects
    /// are being recorded: an `<svg>` nested in their content projects a
    /// subtree of it (its `svg_tree_path` counts from that root).
    static OUTER_DOCUMENT: std::cell::Cell<*const crate::svg::SvgDocument> = const { std::cell::Cell::new(std::ptr::null()) };
    static INSTALLED: RefCell<Option<(HashMap<u32, ForeignObjectList>, u64)>> = const { RefCell::new(None) };
    /// Glyph cache for replaying the lists' text.
    static SWASH: RefCell<Option<cosmic_text::SwashCache>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many foreignObject lists were recorded (cache misses) and how
    /// many times the painter replayed one.
    pub(crate) static WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// The subtree digest a cached list is keyed by: style identities, text
/// (length plus content hash, text nodes only), image readiness, rects and
/// scroll offsets. Iterative.
pub(crate) fn subtree_digest(node: &WebCore) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        node.node_id.hash(&mut hash);
        (Arc::as_ptr(&node.style) as usize).hash(&mut hash);
        if node.is_text_node() {
            node.text.len().hash(&mut hash);
            node.text.hash(&mut hash);
        }
        node.image_data.as_ref().map(|data| Arc::as_ptr(data) as usize).hash(&mut hash);
        node.mask_images.is_some().hash(&mut hash);
        let layout = &node.layout;
        for rect in [layout.border_rect, layout.content_rect] {
            rect.x.to_bits().hash(&mut hash);
            rect.y.to_bits().hash(&mut hash);
            rect.w.to_bits().hash(&mut hash);
            rect.h.to_bits().hash(&mut hash);
        }
        layout.scroll_left.to_bits().hash(&mut hash);
        layout.scroll_top.to_bits().hash(&mut hash);
        hash.write_u8(0xfe);
        pending.extend(node.effective_children().iter());
    }
    hash.finish()
}

/// Holds `document` as the outer native tree while its foreignObjects
/// record (`nested_svg_document`); restores the previous one on drop.
pub(crate) struct OuterDocument(*const crate::svg::SvgDocument);

impl OuterDocument {
    /// The guard keeps the pointer only while `document`, borrowed for the
    /// guard's whole life by the caller, is alive.
    pub(crate) fn enter(document: &crate::svg::SvgDocument) -> Self {
        Self(OUTER_DOCUMENT.with(|outer| outer.replace(document as *const _)))
    }
}

impl Drop for OuterDocument {
    fn drop(&mut self) {
        OUTER_DOCUMENT.with(|outer| outer.set(self.0));
    }
}

/// The native tree of an `<svg>` nested in a foreignObject's content: the
/// subtree of the outer document at its `svg_tree_path`, with the outer
/// document's resources. `None` outside a foreignObject recording.
pub(crate) fn nested_svg_document(node: &WebCore) -> Option<Box<crate::svg::SvgDocument>> {
    if crate::layout::foreign_object::foreign_object_depth() == 0 { return None; }
    let path = node.svg_tree_path.as_deref()?;
    let outer = OUTER_DOCUMENT.with(|outer| outer.get());
    if outer.is_null() { return None; }
    // SAFETY: `OuterDocument` holds the pointer only while the caller
    // borrows the document (`install_foreign_object_lists`), and this
    // thread is inside that recording (depth > 0).
    let outer = unsafe { &*outer };
    let mut native = &outer.root;
    for index in path { native = native.children.get(*index)?; }
    if !matches!(native.kind, crate::svg::SvgElementKind::Svg) { return None; }
    Some(Box::new(crate::svg::SvgDocument {
        root: native.clone(),
        has_class_timeline: false,
        timing_sample: Default::default(),
        target_id: None,
        external_documents: outer.external_documents.clone(),
        cors_gradient_documents: outer.cors_gradient_documents.clone(),
        external_images: outer.external_images.clone(),
        resource_base: outer.resource_base.clone(),
        image_document: false,
        image_fonts: None,
        link_source: None,
        // The nested root's `<text>`s are the outer DOM's.
        text_lines: outer.text_lines.clone(),
        projected_text_geometry: None,
        current_view: None,
        quirks: outer.quirks,
    }))
}

/// Marks `node_id` as the root being recorded until dropped.
pub(crate) struct RecordingRoot(u32);

impl RecordingRoot {
    pub(crate) fn enter(node_id: u32) -> Self {
        Self(RECORDING_ROOT.with(|root| root.replace(node_id)))
    }
}

impl Drop for RecordingRoot {
    fn drop(&mut self) {
        RECORDING_ROOT.with(|root| root.set(self.0));
    }
}

/// Whether `node_id` is the foreignObject being recorded as a root.
#[inline]
pub(crate) fn is_recording_root(node_id: u32) -> bool {
    node_id != 0 && RECORDING_ROOT.with(|root| root.get() == node_id)
}

/// The cached list of `node` with `digest`, else the one `record` makes.
pub(crate) fn cached_or_record(node: &WebCore, digest: u64, record: impl FnOnce() -> DisplayList) -> ForeignObjectList {
    if let Some(hit) = CACHE.with(|cache| cache.borrow().get(&node.node_id)
        .filter(|entry| entry.digest == digest).cloned())
    {
        return hit;
    }
    #[cfg(test)]
    WORK.with(|work| { let (records, replays) = work.get(); work.set((records + 1, replays)); });
    let entry = ForeignObjectList {
        list: Arc::new(record()),
        origin: (node.layout.border_rect.x, node.layout.border_rect.y),
        digest,
    };
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT && !cache.contains_key(&node.node_id) { cache.clear(); }
        cache.insert(node.node_id, entry.clone());
    });
    entry
}

/// The lists installed for one inline svg raster; uninstalls (restoring an
/// enclosing raster's lists) on drop.
pub(crate) struct Installed(Option<(HashMap<u32, ForeignObjectList>, u64)>);

impl Installed {
    pub(crate) fn new(lists: HashMap<u32, ForeignObjectList>) -> Self {
        let mut combined = std::collections::hash_map::DefaultHasher::new();
        let mut digests: Vec<(u32, u64)> = lists.iter().map(|(id, entry)| (*id, entry.digest)).collect();
        digests.sort_unstable();
        digests.hash(&mut combined);
        Self(INSTALLED.with(|installed| installed.replace(Some((lists, combined.finish())))))
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let previous = self.0.take();
        INSTALLED.with(|installed| *installed.borrow_mut() = previous);
    }
}

/// The combined digest of the installed lists (mixed into the svg raster
/// key), `None` outside a foreignObject raster.
pub(crate) fn installed_digest() -> Option<u64> {
    INSTALLED.with(|installed| installed.borrow().as_ref().map(|(_, digest)| *digest))
}

/// Whether lists are installed (a main-tree raster of an svg holding a
/// foreignObject).
pub(crate) fn installed() -> bool {
    INSTALLED.with(|installed| installed.borrow().is_some())
}

/// Replays foreignObject `node_id`'s list into `pixmap` under `transform`
/// (the element's CTM, raster scale included, translated to its `x`/`y`),
/// with the group `opacity` and the active svg clip; text draws with
/// `fonts` (none: the list's text is skipped). `false` when no list is
/// installed for it.
pub(crate) fn paint(node_id: u32, pixmap: &mut Pixmap, transform: Transform, opacity: f32,
    clip: Option<&Mask>, fonts: Option<&mut cosmic_text::FontSystem>) -> bool {
    let Some(entry) = INSTALLED.with(|installed| installed.borrow().as_ref()
        .and_then(|(lists, _)| lists.get(&node_id).cloned())) else { return false };
    #[cfg(test)]
    WORK.with(|work| { let (records, replays) = work.get(); work.set((records, replays + 1)); });
    let matrix = transform.pre_translate(-entry.origin.0, -entry.origin.1);
    if !(matrix.sx.is_finite() && matrix.sy.is_finite() && matrix.kx.is_finite() && matrix.ky.is_finite()
        && matrix.tx.is_finite() && matrix.ty.is_finite())
    {
        return true;
    }
    let mut wrapped = DisplayList::new();
    wrapped.commands.reserve(entry.list.commands.len() + entry.list.fixed_commands.len() + 2);
    wrapped.commands.push(PaintCmd::PushTransform {
        node_id,
        transform: [matrix.sx, matrix.ky, matrix.kx, matrix.sy, matrix.tx, matrix.ty],
    });
    wrapped.commands.extend(entry.list.commands.iter().cloned());
    wrapped.commands.extend(entry.list.fixed_commands.iter().cloned());
    wrapped.commands.push(PaintCmd::PopTransform);
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 { return true; }
    // The foreignObject is an isolated group (SVG 2 §12.4 establishes a
    // stacking context; compositing-1 §3.2): its content, blend modes
    // included, composites into a layer of its own first.
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else { return true };
    match fonts {
        Some(fonts) => SWASH.with(|swash| {
            let mut swash = swash.borrow_mut();
            let swash = swash.get_or_insert_with(cosmic_text::SwashCache::new);
            super::display_list_replay::replay_with_text(&wrapped, &mut layer, 1.0, fonts, swash);
        }),
        None => super::display_list_replay::replay(&wrapped, &mut layer, 1.0),
    }
    let paint = PixmapPaint { opacity, ..PixmapPaint::default() };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), clip);
    true
}
