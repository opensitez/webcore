//! Native SVG tree model.
//!
//! This is intentionally small at first: it gives parser/style/paint code a
//! typed home without changing rendering behavior yet.

use super::animation::SvgAnimationElement;
use std::ops::Range;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

#[derive(Clone)]
pub(crate) struct SvgImageResource {
    pub decoded: Arc<crate::html::DecodedImage>,
    pub revision: u64,
    pixels: Arc<std::sync::OnceLock<Option<(Arc<Vec<u8>>, u32, u32)>>>,
}

impl std::fmt::Debug for SvgImageResource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SvgImageResource").field("revision", &self.revision).finish()
    }
}

impl PartialEq for SvgImageResource {
    fn eq(&self, other: &Self) -> bool { self.revision == other.revision }
}

impl SvgImageResource {
    pub(crate) fn cached_pixel_bytes(&self, seen: &mut std::collections::HashSet<usize>) -> usize {
        if !seen.insert(Arc::as_ptr(&self.pixels) as usize) { return 0; }
        let mut bytes = std::mem::size_of_val(&*self.pixels);
        // Accounting must never initialize the lazy decode/raster cache.
        if let Some(Some((pixels, _, _))) = self.pixels.get()
            && seen.insert(Arc::as_ptr(pixels) as usize) {
            bytes = bytes.saturating_add(pixels.len());
        }
        bytes
    }

    fn new(decoded: crate::html::DecodedImage) -> Self {
        static REVISION: AtomicU64 = AtomicU64::new(1);
        Self { decoded: Arc::new(decoded), revision: REVISION.fetch_add(1, Ordering::Relaxed), pixels: Default::default() }
    }

    pub(crate) fn pixels(&self) -> Option<(Arc<Vec<u8>>, u32, u32)> {
        self.pixels.get_or_init(|| crate::images::decoded_image_pixels_arc(self.decoded.as_ref().clone())).clone()
    }
}

#[cfg(test)]
mod resource_tests {
    use super::*;
    use crate::html::DecodedImage;

    #[test]
    fn svg_mask_retained_memory_accounting_does_not_materialize_pixels() {
        let document = Arc::new(super::super::parse_svg_document(
            "<svg width='20' height='10'><rect width='20' height='10'/></svg>").unwrap());
        let resource = SvgImageResource::new(DecodedImage::SvgDocument(document, 20.0, 10.0));
        assert!(resource.pixels.get().is_none());
        let mut seen = std::collections::HashSet::new();
        assert_eq!(resource.cached_pixel_bytes(&mut seen), std::mem::size_of_val(&*resource.pixels));
        assert_eq!(resource.cached_pixel_bytes(&mut seen), 0);
        assert!(resource.pixels.get().is_none());
    }

    #[test]
    fn svg_images_publish_shared_pixels_and_reject_stale_urls() {
        let mut doc = super::super::parse_svg_document("<svg><image href='photo.png'/><filter><feImage href='photo.png'/></filter></svg>").unwrap();
        let base = "https://example.test/assets/icon.svg";
        assert_eq!(doc.pending_external_resources(base), ["https://example.test/assets/photo.png"]);
        let pixels = Arc::new(vec![255, 0, 0, 255]);
        let decoded = DecodedImage::Raster(pixels.clone(), 1, 1);
        assert!(!doc.attach_external_resource("https://example.test/old.png", base, decoded.clone()));
        assert!(doc.attach_external_resource("https://example.test/assets/photo.png", base, decoded));
        assert!(doc.pending_external_resources(base).is_empty());
        let DecodedImage::Raster(retained, _, _) = doc.external_images["photo.png"].decoded.as_ref() else { panic!("raster slot"); };
        assert!(Arc::ptr_eq(&pixels, retained));
        let old = doc.clone();
        let revision = old.external_images["photo.png"].revision;
        assert!(doc.attach_external_resource("https://example.test/assets/photo.png", base,
            DecodedImage::Raster(Arc::new(vec![0, 0, 255, 255]), 1, 1)));
        assert_ne!(doc.external_images["photo.png"].revision, revision);
        assert_eq!(old.external_images["photo.png"].revision, revision);
    }

    #[test]
    fn nested_svg_resources_resolve_against_their_own_document() {
        let mut doc = super::super::parse_svg_document("<svg><use href='icons/child.svg#shape'/></svg>").unwrap();
        let child = super::super::parse_svg_document("<svg><image id='shape' href='photo.png'/><use href='child.svg#shape'/></svg>").unwrap();
        let base = "https://example.test/root.svg";
        let child_url = "https://example.test/icons/child.svg";
        assert!(doc.attach_external_resource(child_url, base, DecodedImage::SvgDocument(Arc::new(child), 1.0, 1.0)));
        assert_eq!(doc.pending_external_resources(base), ["https://example.test/icons/photo.png"]);
        assert!(doc.attach_external_resource("https://example.test/icons/photo.png", base,
            DecodedImage::Raster(Arc::new(vec![0, 128, 0, 255]), 1, 1)));
        assert!(doc.pending_external_resources(base).is_empty());
    }

    #[test]
    fn svg_image_documents_disable_external_file_references() {
        let mut doc = super::super::parse_svg_document("<svg><image href='https://example.test/photo.png'/><image href='data:image/png;base64,AA=='/></svg>").unwrap();
        doc.image_document = true;
        assert_eq!(doc.pending_external_resources("https://example.test/"), ["data:image/png;base64,AA=="]);
        assert!(!doc.attach_external_resource("https://example.test/photo.png", "https://example.test/",
            DecodedImage::Raster(Arc::new(vec![255, 0, 0, 255]), 1, 1)));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SvgDocument {
    pub root: SvgNode,
    /// Fragment target of this SVG image document, isolated from its embedder.
    pub(crate) target_id: Option<std::sync::Arc<str>>,
    /// Decoded external reference documents, shared by every consumer of a sprite.
    pub external_documents: std::sync::Arc<std::collections::HashMap<String, std::sync::Arc<SvgDocument>>>,
    pub(crate) external_images: Arc<std::collections::HashMap<String, SvgImageResource>>,
    pub(crate) resource_base: Option<String>,
    pub(crate) image_document: bool,
}

impl SvgDocument {
    fn external_image_sources(&self) -> Vec<&str> {
        fn collect<'a>(node: &'a SvgNode, sources: &mut Vec<&'a str>) {
            if matches!(node.kind, SvgElementKind::Image | SvgElementKind::FeImage)
                && let Some(href) = node.reference_href()
                && !href.is_empty() && !href.starts_with('#')
                && !sources.contains(&href)
            { sources.push(href); }
            for child in &node.children { collect(child, sources); }
        }
        let mut sources = Vec::new();
        collect(&self.root, &mut sources);
        sources
    }

    pub(crate) fn pending_external_resources(&self, base: &str) -> Vec<String> {
        fn collect(doc: &SvgDocument, base: &str, ancestors: &mut Vec<String>, pending: &mut Vec<String>) {
            let base = doc.resource_base.as_deref().unwrap_or(base);
            if ancestors.iter().any(|ancestor| ancestor == base) { return; }
            ancestors.push(base.to_owned());
            for url in doc.pending_external_uses(base).into_iter().chain(
                doc.external_image_sources().into_iter()
                    .filter(|source| !doc.external_images.contains_key(*source))
                    .map(|source| crate::html::resolve_url(source, base))
            ) {
                if (!doc.image_document || url.starts_with("data:"))
                    && !ancestors.contains(&url) && !pending.contains(&url)
                { pending.push(url); }
            }
            for (source, child) in doc.external_documents.iter() {
                collect(child, &crate::html::resolve_url(source, base), ancestors, pending);
            }
            for (source, resource) in doc.external_images.iter() {
                if let crate::html::DecodedImage::SvgDocument(child, _, _) = resource.decoded.as_ref() {
                    collect(child, &crate::html::resolve_url(source, base), ancestors, pending);
                }
            }
            ancestors.pop();
        }
        let mut pending = Vec::new();
        collect(self, base, &mut Vec::new(), &mut pending);
        pending
    }

    pub(crate) fn attach_external_resource(
        &mut self, url: &str, base: &str, decoded: crate::html::DecodedImage,
    ) -> bool {
        if self.image_document && !url.starts_with("data:") { return false; }
        let base = self.resource_base.clone().unwrap_or_else(|| base.to_owned());
        let base = base.as_str();
        let decoded = crate::images::svg_image_fragment(decoded, url);
        let mut changed = false;
        if let crate::html::DecodedImage::SvgDocument(document, _, _) = &decoded {
            changed = self.attach_external_use(url, base, document.clone());
        }
        let sources: Vec<_> = self.external_image_sources().into_iter()
            .filter(|source| crate::html::resolve_url(source, base) == url)
            .map(str::to_owned).collect();
        if !sources.is_empty() {
            let mut image = decoded.clone();
            if let crate::html::DecodedImage::SvgDocument(doc, _, _) = &mut image {
                Arc::make_mut(doc).image_document = true;
            }
            let resource = SvgImageResource::new(image);
            let images = Arc::make_mut(&mut self.external_images);
            for source in sources { images.insert(source, resource.clone()); }
            changed = true;
        }
        for (source, child) in Arc::make_mut(&mut self.external_documents).iter_mut() {
            let child_base = crate::html::resolve_url(source, base);
            if child.pending_external_resources(&child_base).iter().any(|pending| pending == url) {
                changed |= Arc::make_mut(child).attach_external_resource(url, &child_base, decoded.clone());
            }
        }
        for (source, resource) in Arc::make_mut(&mut self.external_images).iter_mut() {
            if let crate::html::DecodedImage::SvgDocument(child, _, _) = resource.decoded.as_ref() {
                let child_base = crate::html::resolve_url(source, base);
                if child.pending_external_resources(&child_base).iter().any(|pending| pending == url) {
                    let mut nested = resource.decoded.as_ref().clone();
                    if let crate::html::DecodedImage::SvgDocument(child, _, _) = &mut nested
                        && Arc::make_mut(child).attach_external_resource(url, &child_base, decoded.clone())
                    {
                        *resource = SvgImageResource::new(nested);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub(crate) fn external_use_sources(&self) -> Vec<&str> {
        fn collect<'a>(node: &'a SvgNode, sources: &mut Vec<&'a str>) {
            if node.kind == SvgElementKind::Use
                && let Some(href) = node.reference_href()
                && let Some((source, fragment)) = href.rsplit_once('#')
                && !source.is_empty() && !fragment.is_empty()
                && !sources.contains(&source)
            {
                sources.push(source);
            }
            for child in &node.children { collect(child, sources); }
        }
        let mut sources = Vec::new();
        collect(&self.root, &mut sources);
        sources
    }

    pub(crate) fn pending_external_uses(&self, base: &str) -> Vec<String> {
        let Ok(page) = reqwest::Url::parse(base) else { return Vec::new(); };
        self.external_use_sources().into_iter()
            .filter(|source| !self.external_documents.contains_key(*source))
            .map(|source| crate::html::resolve_url(source, base))
            .filter(|url| reqwest::Url::parse(url).is_ok_and(|resource| resource.origin() == page.origin()))
            .collect()
    }

    pub(crate) fn attach_external_use(
        &mut self, url: &str, base: &str, document: std::sync::Arc<SvgDocument>,
    ) -> bool {
        let sources: Vec<String> = self.external_use_sources().into_iter()
            .filter(|source| crate::html::resolve_url(source, base) == url)
            .map(str::to_owned).collect();
        for source in &sources {
            std::sync::Arc::make_mut(&mut self.external_documents).insert(source.clone(), document.clone());
        }
        !sources.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SvgNode {
    pub kind: SvgElementKind,
    pub attributes: Vec<SvgAttribute>,
    pub children: Vec<SvgNode>,
    /// Aggregate direct text, excluding descendant text.
    pub text: String,
    /// Direct text in source order, indexed into `text` and `children`.
    /// Direct edits to `text` (including append/replacement) require clearing
    /// or rebasing these byte ranges. Child insertion/removal/reordering requires
    /// clearing or rebasing child positions. Such mutations are not detected
    /// automatically; empty metadata uses text-before-children legacy ordering.
    pub text_runs: Vec<SvgTextRun>,
    pub animation: Option<SvgAnimationElement>,
}

/// A UTF-8 byte range in a node's aggregate text, preceding an element child.
/// `before_child == children.len()` denotes trailing text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgTextRun {
    pub range: Range<usize>,
    pub before_child: usize,
}

/// Borrowed direct content; element indices remain indices into `children`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SvgContent<'a> {
    Text(&'a str),
    Element(usize, &'a SvgNode),
}

/// Allocation-free source-order traversal of a node's direct content.
pub struct SvgContentIter<'a> {
    node: &'a SvgNode,
    child: usize,
    run: usize,
    legacy_text: bool,
}

impl<'a> Iterator for SvgContentIter<'a> {
    type Item = SvgContent<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.legacy_text {
            self.legacy_text = false;
            return Some(SvgContent::Text(&self.node.text));
        }
        loop {
            if let Some(run) = self.node.text_runs.get(self.run) {
                if run.before_child <= self.child || self.child == self.node.children.len() {
                    self.run += 1;
                    if let Some(text) = self.node.text.get(run.range.clone()) {
                        if !text.is_empty() {
                            return Some(SvgContent::Text(text));
                        }
                    }
                    continue;
                }
            }
            let child = self.node.children.get(self.child)?;
            let index = self.child;
            self.child += 1;
            return Some(SvgContent::Element(index, child));
        }
    }
}

impl std::iter::FusedIterator for SvgContentIter<'_> {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgAttribute {
    pub namespace: Option<String>,
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgElementKind {
    Svg,
    Group,
    Defs,
    Symbol,
    Use,
    Path,
    Rect,
    Circle,
    Ellipse,
    Line,
    Polyline,
    Polygon,
    Text,
    Tspan,
    TextPath,
    Title,
    Desc,
    Metadata,
    Anchor,
    ForeignObject,
    Image,
    LinearGradient,
    RadialGradient,
    ClipPath,
    Mask,
    Filter,
    FeGaussianBlur,
    FeOffset,
    FeDropShadow,
    FeFlood,
    FeComposite,
    FeBlend,
    FeColorMatrix,
    FeComponentTransfer,
    FeFuncR,
    FeFuncG,
    FeFuncB,
    FeFuncA,
    FeMorphology,
    FeMerge,
    FeMergeNode,
    FeImage,
    FeTile,
    FeConvolveMatrix,
    FeDisplacementMap,
    Pattern,
    Marker,
    Stop,
    Switch,
    View,
    Cursor,
    Style,
    Script,
    Animate,
    AnimateColor,
    AnimateTransform,
    AnimateMotion,
    MPath,
    Set,
    Unknown(String),
}

impl SvgElementKind {
    pub fn from_name(name: &str) -> Self {
        match name {
            "svg" => Self::Svg,
            "g" => Self::Group,
            "defs" => Self::Defs,
            "symbol" => Self::Symbol,
            "use" => Self::Use,
            "path" => Self::Path,
            "rect" => Self::Rect,
            "circle" => Self::Circle,
            "ellipse" => Self::Ellipse,
            "line" => Self::Line,
            "polyline" => Self::Polyline,
            "polygon" => Self::Polygon,
            "text" => Self::Text,
            "tspan" => Self::Tspan,
            "textPath" | "textpath" => Self::TextPath,
            "title" => Self::Title,
            "desc" => Self::Desc,
            "metadata" => Self::Metadata,
            "a" => Self::Anchor,
            "foreignObject" | "foreignobject" => Self::ForeignObject,
            "image" => Self::Image,
            "linearGradient" | "lineargradient" => Self::LinearGradient,
            "radialGradient" | "radialgradient" => Self::RadialGradient,
            "clipPath" | "clippath" => Self::ClipPath,
            "mask" => Self::Mask,
            "filter" => Self::Filter,
            "feGaussianBlur" | "fegaussianblur" => Self::FeGaussianBlur,
            "feOffset" | "feoffset" => Self::FeOffset,
            "feDropShadow" | "fedropshadow" => Self::FeDropShadow,
            "feFlood" | "feflood" => Self::FeFlood,
            "feComposite" | "fecomposite" => Self::FeComposite,
            "feBlend" | "feblend" => Self::FeBlend,
            "feColorMatrix" | "fecolormatrix" => Self::FeColorMatrix,
            "feComponentTransfer" | "fecomponenttransfer" => Self::FeComponentTransfer,
            "feFuncR" | "fefuncr" => Self::FeFuncR,
            "feFuncG" | "fefuncg" => Self::FeFuncG,
            "feFuncB" | "fefuncb" => Self::FeFuncB,
            "feFuncA" | "fefunca" => Self::FeFuncA,
            "feMorphology" | "femorphology" => Self::FeMorphology,
            "feMerge" | "femerge" => Self::FeMerge,
            "feMergeNode" | "femergenode" => Self::FeMergeNode,
            "feImage" | "feimage" => Self::FeImage,
            "feTile" | "fetile" => Self::FeTile,
            "feConvolveMatrix" | "feconvolvematrix" => Self::FeConvolveMatrix,
            "feDisplacementMap" | "fedisplacementmap" => Self::FeDisplacementMap,
            "pattern" => Self::Pattern,
            "marker" => Self::Marker,
            "stop" => Self::Stop,
            "switch" => Self::Switch,
            "view" => Self::View,
            "cursor" => Self::Cursor,
            "style" => Self::Style,
            "script" => Self::Script,
            "animate" => Self::Animate,
            "animateColor" | "animatecolor" => Self::AnimateColor,
            "animateTransform" | "animatetransform" => Self::AnimateTransform,
            "animateMotion" | "animatemotion" => Self::AnimateMotion,
            "mpath" => Self::MPath,
            "set" => Self::Set,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl SvgNode {
    pub(crate) fn reference_href(&self) -> Option<&str> {
        self.attr("href").or_else(|| self.attr("xlink:href")).or_else(|| {
            self.attributes.iter().find(|attr| attr.namespace.as_deref() == Some("xlink")
                && attr.name == "href").map(|attr| attr.value.as_str())
        })
    }
    pub fn new(name: &str) -> Self {
        Self {
            kind: SvgElementKind::from_name(name),
            attributes: Vec::new(),
            children: Vec::new(),
            text: String::new(),
            text_runs: Vec::new(),
            animation: None,
        }
    }

    /// Append direct text at the current element-child position, merging
    /// adjacent runs. Preexisting legacy text retains its before-child ordering.
    pub fn append_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        if self.text_runs.is_empty() && start != 0 {
            self.text_runs.push(SvgTextRun {
                range: 0..start,
                before_child: 0,
            });
        }
        self.text.push_str(text);
        let before_child = self.children.len();
        if let Some(last) = self.text_runs.last_mut() {
            if last.before_child == before_child && last.range.end == start {
                last.range.end = self.text.len();
                return;
            }
        }
        self.text_runs.push(SvgTextRun {
            range: start..self.text.len(),
            before_child,
        });
    }

    /// Replace aggregate direct text and discard its previous interleaving.
    /// The replacement is yielded before all existing element children; children
    /// and their indices remain unchanged. Later `append_text` calls record text
    /// after the current children while retaining this replacement before them.
    pub fn replace_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.text_runs.clear();
    }

    /// Iterate direct text and elements in source order without changing child
    /// indices. Legacy text with empty run metadata is yielded before children.
    /// Invalid manually supplied text ranges are skipped rather than panicking.
    pub fn content(&self) -> SvgContentIter<'_> {
        SvgContentIter {
            node: self,
            child: 0,
            run: 0,
            legacy_text: self.text_runs.is_empty() && !self.text.is_empty(),
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.name == name)
            .map(|attr| attr.value.as_str())
    }

    pub(crate) fn at_path_mut(&mut self, path: &[usize]) -> Option<&mut Self> {
        let mut current = self;
        for &index in path {
            current = current.children.get_mut(index)?;
        }
        Some(current)
    }

    pub(crate) fn set_attribute(&mut self, name: &str, value: Option<&str>) {
        if let Some(attribute) = self.attributes.iter_mut()
            .find(|attr| attr.namespace.is_none() && attr.name == name)
        {
            if let Some(value) = value {
                if attribute.value != value { attribute.value = value.to_owned(); }
            } else {
                self.attributes.retain(|attr| attr.namespace.is_some() || attr.name != name);
            }
        } else if let Some(value) = value {
            self.attributes.push(SvgAttribute {
                namespace: None, name: name.to_owned(), value: value.to_owned(),
            });
        }
    }

    pub fn attr_ascii_case_insensitive(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.name.eq_ignore_ascii_case(name))
            .map(|attr| attr.value.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_text_merges_only_at_the_same_child_position() {
        let mut node = SvgNode::new("text");
        node.append_text("");
        assert!(node.text_runs.is_empty());
        node.append_text("a");
        node.append_text("\u{e9}");
        node.children.push(SvgNode::new("tspan"));
        node.append_text("z");
        assert_eq!(node.text, "a\u{e9}z");
        assert_eq!(
            node.text_runs,
            vec![
                SvgTextRun {
                    range: 0..3,
                    before_child: 0
                },
                SvgTextRun {
                    range: 3..4,
                    before_child: 1
                },
            ]
        );
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("a\u{e9}"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("z"),
            ]
        );
    }

    #[test]
    fn legacy_text_precedes_children_and_survives_appending() {
        let mut node = SvgNode::new("text");
        node.text = "legacy".into();
        node.children.push(SvgNode::new("tspan"));
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("legacy"),
                SvgContent::Element(0, &node.children[0]),
            ]
        );
        node.append_text("tail");
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("legacy"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("tail"),
            ]
        );
        let clone = node.clone();
        assert_eq!(node, clone);
    }

    #[test]
    fn unicode_replacement_clears_old_ranges_and_new_append_keeps_order() {
        let mut node = SvgNode::new("text");
        node.append_text("before");
        node.children.push(SvgNode::new("tspan"));
        node.append_text("after");
        node.replace_text("\u{e9}\u{1f642}");
        assert!(node.text_runs.is_empty());
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("\u{e9}\u{1f642}"),
                SvgContent::Element(0, &node.children[0]),
            ]
        );
        node.append_text("\u{3bb}");
        assert_eq!(node.text, "\u{e9}\u{1f642}\u{3bb}");
        assert_eq!(
            node.text_runs,
            vec![
                SvgTextRun {
                    range: 0..6,
                    before_child: 0
                },
                SvgTextRun {
                    range: 6..8,
                    before_child: 1
                },
            ]
        );
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("\u{e9}\u{1f642}"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("\u{3bb}"),
            ]
        );
        node.replace_text("");
        assert!(node.text_runs.is_empty());
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![SvgContent::Element(0, &node.children[0])]
        );
        node.append_text("new");
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("new"),
            ]
        );
    }

    #[test]
    fn empty_nodes_and_invalid_manual_ranges_are_bounded() {
        let mut node = SvgNode::new("text");
        let mut empty = node.content();
        assert!(empty.next().is_none());
        assert!(empty.next().is_none());
        node.text = "\u{e9}".into();
        node.text_runs.push(SvgTextRun {
            range: 1..2,
            before_child: 0,
        });
        node.children.push(SvgNode::new("tspan"));
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![SvgContent::Element(0, &node.children[0])]
        );
    }
}
