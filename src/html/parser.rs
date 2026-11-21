//! The HTML tree-construction parser.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;

#[cfg(test)]
thread_local! {
    static BYPASS_TREE_INLINE_CACHE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Full-tree assembly adds author origin later and leaves URLs unresolved.
/// Cache raw source so warm parses skip both normalization and CSS parsing.
fn parsed_tree_inline_stylesheet(css: &str) -> std::sync::Arc<Stylesheet> {
    let parse = || {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(&normalize_css_text(css));
        std::sync::Arc::new(sheet)
    };
    let key = format!("\0html-tree-inline-v1\0{css}");
    let cacheable = key.len() <= crate::PARSED_CSS_CACHE_MAX_BYTES / 2;
    if cacheable {
        if let Some(sheet) = crate::cached_parsed_stylesheet_shared(&key) {
            return sheet;
        }
    }
    let sheet = parse();
    if cacheable {
        let bytes = crate::stylesheet_cache_bytes(&sheet).saturating_add(key.len());
        if let Ok(mut cache) = crate::PARSED_CSS_CACHE.try_lock() {
            cache.insert(key, sheet.clone(), bytes);
        }
    }
    sheet
}

// ─── Parser ─────────────────────────────────────────────────────────────────

#[derive(Default)]
pub(crate) struct DocumentAttributes {
    pub(crate) html: crate::dom::attrs::AttrMap,
    pub(crate) body: crate::dom::attrs::AttrMap,
}

pub(crate) struct HtmlParser {
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    pub(crate) stylesheet: Stylesheet,
    pub(crate) title: String,
    pub(crate) base_url: String,
    pub(crate) base_href_seen: bool,
    pub(crate) base_url_observer: Option<std::rc::Rc<std::cell::RefCell<String>>>,
    pub(crate) linked_stylesheets: Vec<(String, String)>, // (href, media)
    pub(crate) document_stylesheets: Vec<DocumentStylesheet>,
    /// Each parser-created `<style>`'s inline slot and element id
    /// (`Document::parser_style_slots`).
    pub(crate) inline_style_owners: Vec<(usize, u32)>,
    pub(crate) authored_open_details: Vec<u32>,
    pub(crate) meta_color_scheme: Option<String>,
    /// The last `<meta http-equiv=content-language>` pragma (HTML §4.2.5.3).
    pub(crate) pragma_default_language: Option<String>,
    /// Monotonically increasing counter for assigning stable node_ids.
    pub(crate) next_node_id: u32,
    /// Arena-based DOM being built in parallel with the WebCore tree.
    pub(crate) arena: crate::dom::arena::DomArena,
    /// Template contents built so far (HTML §4.12.3): one `#document-fragment`
    /// box per template, whose id is the fragment's arena node and which the
    /// arena maps the template to. They join the document's detached roots
    /// when the parse finishes (`public_api`).
    pub(crate) template_contents: Vec<WebCore>,
    /// Optional host-registered hook, fired for every open tag as it is parsed.
    /// Receives the tag name and its attribute map.
    pub(crate) on_open_tag: Option<Box<dyn FnMut(&str, &crate::dom::attrs::AttrMap) + 'static>>,
    /// Optional host callback for `<script>` and `<noscript>` tags.
    /// Receives (tag, attrs, raw_content) and returns true if the host handled it.
    /// If absent or false, `<noscript>` content is parsed as HTML fallback.
    /// A `<script>` element and its source stay in the tree either way.
    pub(crate) on_script:
        Option<Box<dyn FnMut(&str, &crate::dom::attrs::AttrMap, &str) -> bool + 'static>>,
    pub(crate) legacy_raw_noscript: bool,
    pub(crate) document_attributes: Option<DocumentAttributes>,
    /// Whether the head has been closed — the one bit of HTML §13.2.6's
    /// insertion-mode state this parser needs.
    ///
    /// The spec runs "before head" exactly ONCE. After the head closes, a
    /// `<head>` start tag is a parse error and the TOKEN is ignored; what
    /// follows keeps being parsed as body content. Without this the parser
    /// would happily re-enter head parsing halfway down a page and swallow
    /// markup that belongs in the body.
    pub(crate) head_closed: bool,
    /// The head's ELEMENT children, in source order.
    ///
    /// The head's contents were consumed and thrown away — the title lifted
    /// into `Document.title`, the stylesheets into the cascade — so `<head>`
    /// was an empty element and `querySelector("title")` answered nothing in a
    /// document that plainly had one. Consuming and keeping are not exclusive:
    /// the title still lands in `Document.title` and the CSS still reaches the
    /// cascade, and the nodes exist so the DOM can name them. Nothing here
    /// renders — `head` is `display: none` in the UA sheet, so its subtree
    /// never reaches layout.
    pub(crate) head_children: Vec<WebCore>,
    /// Formatting elements closed implicitly and waiting to be re-opened —
    /// HTML §13.2.4.3's "list of active formatting elements", reconstructed
    /// lazily when content arrives.
    ///
    /// On the PARSER rather than in `parse_children_into`, because a formatting
    /// element can be closed by an end tag that also ends the element that
    /// function was collecting children for. `<section><b>x</section>y` closes
    /// `<b>` and `<section>` together; the pending `<b>` has to survive the
    /// return so `y` is still bold at the level above.
    pub(crate) pending_format: Vec<WebCore>,
    /// The document's `<!DOCTYPE>`, if it had one. `None` is quirks mode —
    /// the commonest way a real page ends up there.
    pub(crate) doctype: Option<crate::html::doctype::Doctype>,
    /// Projecting a standalone SVG document (XML: every element is kept),
    /// not an `<svg>` met in HTML.
    pub(crate) projecting_standalone_svg: bool,
}

fn svg_dom_tag_name(node: &crate::svg::SvgNode) -> String {
    match &node.kind {
        crate::svg::SvgElementKind::Svg => "svg".to_string(),
        crate::svg::SvgElementKind::Group => "g".to_string(),
        crate::svg::SvgElementKind::Defs => "defs".to_string(),
        crate::svg::SvgElementKind::Symbol => "symbol".to_string(),
        crate::svg::SvgElementKind::Use => "use".to_string(),
        crate::svg::SvgElementKind::Path => "path".to_string(),
        crate::svg::SvgElementKind::Rect => "rect".to_string(),
        crate::svg::SvgElementKind::Circle => "circle".to_string(),
        crate::svg::SvgElementKind::Ellipse => "ellipse".to_string(),
        crate::svg::SvgElementKind::Line => "line".to_string(),
        crate::svg::SvgElementKind::Polyline => "polyline".to_string(),
        crate::svg::SvgElementKind::Polygon => "polygon".to_string(),
        crate::svg::SvgElementKind::Text => "text".to_string(),
        crate::svg::SvgElementKind::Tspan => "tspan".to_string(),
        crate::svg::SvgElementKind::TextPath => "textPath".to_string(),
        crate::svg::SvgElementKind::Title => "title".to_string(),
        crate::svg::SvgElementKind::Desc => "desc".to_string(),
        crate::svg::SvgElementKind::Metadata => "metadata".to_string(),
        crate::svg::SvgElementKind::Anchor => "a".to_string(),
        crate::svg::SvgElementKind::ForeignObject => "foreignObject".to_string(),
        crate::svg::SvgElementKind::Image => "image".to_string(),
        crate::svg::SvgElementKind::LinearGradient => "linearGradient".to_string(),
        crate::svg::SvgElementKind::RadialGradient => "radialGradient".to_string(),
        crate::svg::SvgElementKind::ClipPath => "clipPath".to_string(),
        crate::svg::SvgElementKind::Mask => "mask".to_string(),
        crate::svg::SvgElementKind::Filter => "filter".to_string(),
        crate::svg::SvgElementKind::FeGaussianBlur => "feGaussianBlur".to_string(),
        crate::svg::SvgElementKind::FeOffset => "feOffset".to_string(),
        crate::svg::SvgElementKind::FeDropShadow => "feDropShadow".to_string(),
        crate::svg::SvgElementKind::FeFlood => "feFlood".to_string(),
        crate::svg::SvgElementKind::FeComposite => "feComposite".to_string(),
        crate::svg::SvgElementKind::FeBlend => "feBlend".to_string(),
        crate::svg::SvgElementKind::FeColorMatrix => "feColorMatrix".to_string(),
        crate::svg::SvgElementKind::FeComponentTransfer => "feComponentTransfer".to_string(),
        crate::svg::SvgElementKind::FeFuncR => "feFuncR".to_string(),
        crate::svg::SvgElementKind::FeFuncG => "feFuncG".to_string(),
        crate::svg::SvgElementKind::FeFuncB => "feFuncB".to_string(),
        crate::svg::SvgElementKind::FeFuncA => "feFuncA".to_string(),
        crate::svg::SvgElementKind::FeMorphology => "feMorphology".to_string(),
        crate::svg::SvgElementKind::FeMerge => "feMerge".to_string(),
        crate::svg::SvgElementKind::FeMergeNode => "feMergeNode".to_string(),
        crate::svg::SvgElementKind::FeImage => "feImage".to_string(),
        crate::svg::SvgElementKind::FeTile => "feTile".to_string(),
        crate::svg::SvgElementKind::FeConvolveMatrix => "feConvolveMatrix".to_string(),
        crate::svg::SvgElementKind::FeDisplacementMap => "feDisplacementMap".to_string(),
        crate::svg::SvgElementKind::Pattern => "pattern".to_string(),
        crate::svg::SvgElementKind::Marker => "marker".to_string(),
        crate::svg::SvgElementKind::Stop => "stop".to_string(),
        crate::svg::SvgElementKind::Switch => "switch".to_string(),
        crate::svg::SvgElementKind::View => "view".to_string(),
        crate::svg::SvgElementKind::Cursor => "cursor".to_string(),
        crate::svg::SvgElementKind::Style => "style".to_string(),
        crate::svg::SvgElementKind::Script => "script".to_string(),
        crate::svg::SvgElementKind::Animate => "animate".to_string(),
        crate::svg::SvgElementKind::AnimateColor => "animateColor".to_string(),
        crate::svg::SvgElementKind::AnimateTransform => "animateTransform".to_string(),
        crate::svg::SvgElementKind::AnimateMotion => "animateMotion".to_string(),
        crate::svg::SvgElementKind::MPath => "mpath".to_string(),
        crate::svg::SvgElementKind::Set => "set".to_string(),
        crate::svg::SvgElementKind::Unknown(name) => name.clone(),
    }
}

fn svg_namespace_bindings(node: &crate::svg::SvgNode,
    inherited: &std::collections::HashMap<String, String>) -> std::collections::HashMap<String, String> {
    let mut bindings = inherited.clone();
    bindings.entry("xml".to_owned()).or_insert_with(|| "http://www.w3.org/XML/1998/namespace".to_owned());
    bindings.entry("xlink".to_owned()).or_insert_with(|| "http://www.w3.org/1999/xlink".to_owned());
    for attr in &node.attributes {
        if attr.namespace.as_deref() == Some("xmlns") {
            bindings.insert(attr.name.clone(), attr.value.clone());
        }
    }
    bindings
}

/// A projected SVG element's presentational hints, once its children are
/// projected; it is not a CSS box (`display: none`).
#[inline(never)]
fn finish_projected_svg_element(node: &mut WebCore) {
    apply_presentational_attrs(node);
    apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
}

fn project_svg_attribute(node: &mut WebCore, name: &str, value: &str,
    bindings: &std::collections::HashMap<String, String>) {
    use crate::types::Namespace;
    let name = if node.namespaces.namespace() == &Namespace::Svg {
        crate::svg::source::html_svg_attribute_name(name)
    } else { name };
    let namespace = if name == "xmlns" || name.starts_with("xmlns:") {
        Namespace::Xmlns
    } else {
        name.split_once(':').and_then(|(prefix, _)| bindings.get(prefix))
            .map_or(Namespace::None, |uri| Namespace::from_uri(uri))
    };
    if namespace == Namespace::None {
        node.attributes.insert(name, value);
    } else {
        // The flat map is a projection, not a second null-namespace attribute.
        std::sync::Arc::make_mut(&mut node.namespaces)
            .set_attribute(&mut node.attributes, namespace, name, value);
    }
}

impl HtmlParser {
    pub(crate) fn add_inline_stylesheet(&mut self, css: &str) {
        #[cfg(test)]
        if BYPASS_TREE_INLINE_CACHE.with(|bypass| bypass.get()) {
            self.stylesheet.parse_and_add(&normalize_css_text(css));
            return;
        }
        self.stylesheet
            .append_fragment((*parsed_tree_inline_stylesheet(css)).clone());
    }

    pub(crate) fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            stylesheet: Stylesheet::default(),
            title: String::new(),
            base_url: String::new(),
            base_href_seen: false,
            base_url_observer: None,
            linked_stylesheets: Vec::new(),
            document_stylesheets: Vec::new(),
            inline_style_owners: Vec::new(),
            authored_open_details: Vec::new(),
            meta_color_scheme: None,
            pragma_default_language: None,
            next_node_id: 1, // 0 = NodeId::NONE (reserved)
            arena: crate::dom::arena::DomArena::new(),
            template_contents: Vec::new(),
            on_open_tag: None,
            on_script: None,
            legacy_raw_noscript: false,
            document_attributes: None,
            head_closed: false,
            head_children: Vec::new(),
            pending_format: Vec::new(),
            doctype: None,
            projecting_standalone_svg: false,
        }
    }

    pub(crate) fn merge_document_attributes(&mut self, tag: &str, attrs: &crate::dom::attrs::AttrMap) -> bool {
        let Some(document) = self.document_attributes.as_mut() else { return false; };
        let target = match tag { "html" => &mut document.html, "body" => &mut document.body, _ => return false };
        for (name, value) in attrs {
            if !target.contains_key(name) { target.insert(name.clone(), value.clone()); }
        }
        true
    }

    fn parse_noscript_children(&mut self, content: &str, ol_counter: &mut i32) -> Vec<WebCore> {
        let policy = if self.legacy_raw_noscript { NoscriptTokenization::LegacyRawCallback }
            else { NoscriptTokenization::Markup };
        let outer_tokens = std::mem::replace(&mut self.tokens, tokenize_with_noscript_policy(content, policy));
        let outer_pos = std::mem::replace(&mut self.pos, 0);
        let outer_format = std::mem::take(&mut self.pending_format);
        let mut children = Vec::new();
        self.parse_children_into("", &mut children, ol_counter);
        self.tokens = outer_tokens;
        self.pos = outer_pos;
        self.pending_format = outer_format;
        children
    }

    /// Record a head element (`title`/`meta`/`link`/`style`/`base`) as a node.
    /// `text` is the element's text content, empty for the void ones.
    /// Wrap freshly-appended nodes in the formatting elements waiting to be
    /// reconstructed, outermost first.
    ///
    /// The element stack in `parse_children_into` re-opens a pending formatting
    /// element by pushing a FRAME; a document-level loop has no stack, so it
    /// wraps instead. Same rule, same result for the shape that reaches here:
    /// `<section><b>x</section>y` leaves `y` inside a fresh `<b>`.
    /// `had_pending` must be sampled BEFORE the token was processed: a token
    /// can CREATE the pending entry itself — `</section>` in
    /// `<section><b>x</section>` closes the `<b>` — and the element it closed
    /// must not then be wrapped in a copy of it.
    pub(crate) fn reconstruct_into(
        &mut self,
        children: &mut Vec<WebCore>,
        from: usize,
        had_pending: bool,
    ) {
        if !had_pending || self.pending_format.is_empty() || children.len() <= from {
            return;
        }
        let inner: Vec<WebCore> = children.drain(from..).collect();
        let mut wrapped = inner;
        for tpl in std::mem::take(&mut self.pending_format).into_iter().rev() {
            let mut node = tpl;
            node.children = wrapped;
            wrapped = vec![node];
        }
        children.extend(wrapped);
    }

    pub(crate) fn push_head_node(
        &mut self,
        tag: &str,
        attrs: crate::dom::attrs::AttrMap,
        text: String,
    ) {
        let mut node = self.new_box(tag);
        node.attributes = attrs;
        // A raw-text element's content is a TEXT CHILD in the DOM (HTML
        // §13.2.6.4.4 "generic raw text element parsing"), as the body path
        // builds it; with only `node.text`, `textContent`, `firstChild` and
        // `replaceData` of a head `<style>` saw nothing. The text node is the
        // only copy of the source: a large inline sheet is not kept twice.
        // The child shares the element's (display: none) style: it is never
        // rendered, so it needs no style of its own.
        apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
        node.text = text;
        super::tokenizer::raw_text_into_child(&mut node, || self.new_box("#text"));
        self.head_children.push(node);
    }

    fn note_authored_details(&mut self, node: &WebCore) {
        if node.tag == "details" && node.namespaces.namespace() == &crate::types::Namespace::Html
            && node.attributes.contains_key("open")
        {
            self.authored_open_details.push(node.node_id);
        }
    }

    /// Create an WebCore with a fresh sequential node_id.
    /// Also creates the corresponding node in the arena.
    #[inline]
    pub(crate) fn new_box(&mut self, tag: &str) -> WebCore {
        let mut b = WebCore::new(tag);
        // ⛔ `#comment` needs its own arm. Routing it through `create_element`
        // made every PARSED comment an Element in the arena: `nodeType`
        // answered 1 instead of 8 and `nodeName` came back `"#COMMENT"`,
        // uppercased by the element rule. `document.createComment()` was
        // always right — only the parser's comments were not.
        let arena_id = match tag {
            "#text" => self.arena.create_text(""),
            "#comment" => self.arena.create_comment(""),
            _ => self.arena.create_element(tag),
        };
        // The arena assigns NodeId sequentially starting from 1, matching our counter.
        b.node_id = arena_id.0;
        b.namespaces = self.arena.get(arena_id).namespaces.clone();
        if tag == "math" {
            b.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::MathMl);
            self.arena.get_mut(arena_id).namespaces = b.namespaces.clone();
        }
        // Keep next_node_id in sync (for non-parser code that may need to allocate)
        self.next_node_id = self.next_node_id.max(arena_id.0 + 1);
        b
    }

    /// An `<svg>` element met in HTML: its foreign-content source (the raw
    /// text up to the matching `</svg>`) parsed leniently, as HTML does.
    fn inline_svg_element(&mut self, attrs: crate::dom::attrs::AttrMap, body: &str) -> WebCore {
        let source = crate::svg::build_inline_svg_source(&attrs, body);
        let svg_document = crate::svg::parse_inline_svg_document(&source.markup).ok().map(Box::new);
        self.build_svg_element(attrs, &source, svg_document)
    }

    /// The document element of a standalone SVG document (`image/svg+xml`):
    /// the whole resource parsed in XML mode (`svg::parse_svg_document`:
    /// case-sensitive names, no HTML parsing rules — an `<svg><b>x</b></svg>`
    /// keeps `<b>` inside). XML well-formedness errors are NOT reported (no
    /// error page): a resource that fails to parse, or whose root is not
    /// `<svg>`, gives an empty root `<svg>`.
    pub(crate) fn standalone_svg_root(&mut self, markup: &str) -> WebCore {
        let svg_document = crate::svg::parse_svg_document(markup).ok()
            .filter(|doc| matches!(doc.root.kind, crate::svg::SvgElementKind::Svg));
        let mut attrs = crate::dom::attrs::AttrMap::new();
        for attr in svg_document.iter().flat_map(|doc| &doc.root.attributes) {
            let name = match attr.namespace.as_deref() {
                Some(ns) if !ns.is_empty() => format!("{}:{}", ns, attr.name),
                _ => attr.name.clone(),
            };
            attrs.insert(name, attr.value.clone());
        }
        let source = crate::svg::build_inline_svg_source(&attrs, "");
        let standalone = std::mem::replace(&mut self.projecting_standalone_svg, true);
        let mut node = self.build_svg_element(attrs, &source, svg_document.map(Box::new));
        self.projecting_standalone_svg = standalone;
        node.namespaces = crate::types::NamespaceMetadata::with_standalone_svg_root(&node.namespaces);
        self.arena.get_mut(crate::dom::arena::NodeId(node.node_id)).namespaces = node.namespaces.clone();
        self.register_xml_stylesheet_links(&node);
        node
    }

    /// An XML document's HTML `<link rel=stylesheet>` elements (`<h:link>`
    /// in an SVG document, WPT css-masking `mask-text-001.svg`) link sheets
    /// like the HTML parser's `<link>` path: the open-tag hook fetches them
    /// and the document lists them. (`<?xml-stylesheet?>` processing
    /// instructions are not supported: `data/wcdoc/cssgaps.md` row 57.)
    fn register_xml_stylesheet_links(&mut self, node: &WebCore) {
        let mut stack = vec![node];
        while let Some(node) = stack.pop() {
            stack.extend(node.children.iter().rev());
            if node.tag != "link" || node.namespaces.namespace() != &crate::types::Namespace::Html { continue; }
            let attrs = &node.attributes;
            let href = attrs.get("href").cloned().unwrap_or_default();
            if !attrs.get("rel").is_some_and(|rel| rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet")))
                || attrs.contains_key("disabled") || href.is_empty()
                || self.linked_stylesheets.iter().any(|(h, _)| *h == href)
            {
                continue;
            }
            let media = attrs.get("media").cloned().unwrap_or_default();
            self.fire_hook("link", attrs);
            self.linked_stylesheets.push((href.clone(), media.clone()));
            self.document_stylesheets.push(DocumentStylesheet::Linked { href, media });
        }
    }

    /// The one builder of an `<svg>` element over its parsed native tree,
    /// inline in HTML or the root of an SVG document: the native tree, its
    /// viewBox, the DOM children projected from it, and the definite
    /// `width`/`height` attributes baked into the style (the cascade
    /// overrides them; with none, layout uses the viewBox).
    fn build_svg_element(&mut self, attrs: crate::dom::attrs::AttrMap, source: &crate::svg::source::InlineSvgSource,
        svg_document: Option<Box<crate::svg::SvgDocument>>) -> WebCore {
        let mut node = self.new_box("svg");
        node.attributes = attrs;
        apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "inline-block");
        if let Some(ref doc) = svg_document {
            self.process_svg_script_hooks(&doc.root);
        }
        node.svg_document = svg_document;
        node.svg_viewbox_w = source.viewbox_w;
        node.svg_viewbox_h = source.viewbox_h;
        self.project_inline_svg_children(&mut node);
        if let Some(w) = source.explicit_w {
            apply_property(std::sync::Arc::make_mut(&mut node.style), "width", &format!("{}px", w));
        }
        if let Some(h) = source.explicit_h {
            apply_property(std::sync::Arc::make_mut(&mut node.style), "height", &format!("{}px", h));
        }
        apply_presentational_attrs(&mut node);
        node
    }

    fn project_inline_svg_children(&mut self, node: &mut WebCore) {
        node.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::Svg);
        let Some(doc) = node.svg_document.clone() else {
            return;
        };
        let bindings = svg_namespace_bindings(&doc.root, &std::collections::HashMap::new());
        let attributes = std::mem::take(&mut node.attributes);
        for (name, value) in &attributes {
            project_svg_attribute(node, name, value, &bindings);
        }
        node.svg_tree_path = Some(Vec::new());
        for content in doc.root.content() {
            match content {
                crate::svg::tree::SvgContent::Text(value) => self.push_projected_svg_text(&mut node.children, value),
                crate::svg::tree::SvgContent::Element(index, child) => self.project_svg_node_into(
                    &mut node.children, child, vec![index], crate::types::Namespace::Svg, &bindings),
            }
        }
    }

    /// The projected DOM node of `svg` and its subtree, appended to `out`.
    /// The recursion holds only the path and namespace bindings; each
    /// element's `WebCore` is built in place by out-of-line helpers, so a
    /// deep `<g>` nesting costs little stack per level.
    fn project_svg_node_into(&mut self, out: &mut Vec<WebCore>, svg: &crate::svg::SvgNode, path: Vec<usize>,
        inherited_namespace: crate::types::Namespace, inherited_bindings: &std::collections::HashMap<String, String>) {
        // HTML §13.2.6.5: in an HTML integration point (`foreignObject`)
        // tokens follow the "in body" rules, where an `html`, `head` or
        // `body` start tag is a parse error that creates no element; its
        // content joins the parent (WPT svg/extensibility/foreignObject
        // `foreign-object-with-position-under-clip-path` wraps its divs in
        // `<html><body>`, which must not add a UA body margin).
        if inherited_namespace == crate::types::Namespace::Html && !self.projecting_standalone_svg
            && let crate::svg::SvgElementKind::Unknown(name) = &svg.kind
            && ["html", "head", "body"].iter().any(|tag| name.eq_ignore_ascii_case(tag))
        {
            for content in svg.content() {
                match content {
                    crate::svg::tree::SvgContent::Text(value) => self.push_projected_svg_text(out, value),
                    crate::svg::tree::SvgContent::Element(index, child) => {
                        let mut child_path = path.clone();
                        child_path.push(index);
                        self.project_svg_node_into(out, child, child_path, inherited_namespace.clone(), inherited_bindings);
                    }
                }
            }
            return;
        }
        let (child_namespace, bindings) = self.push_projected_svg_element(out, svg, &path, inherited_namespace,
            inherited_bindings);
        let node = out.last_mut().expect("projected element pushed");
        for content in svg.content() {
            match content {
                crate::svg::tree::SvgContent::Text(value) => self.push_projected_svg_text(&mut node.children, value),
                crate::svg::tree::SvgContent::Element(index, child) => {
                    let mut child_path = path.clone();
                    child_path.push(index);
                    self.project_svg_node_into(&mut node.children, child, child_path, child_namespace.clone(), &bindings);
                }
            }
        }
        finish_projected_svg_element(node);
    }

    #[inline(never)]
    fn push_projected_svg_text(&mut self, out: &mut Vec<WebCore>, value: &str) {
        let mut text = self.new_box("#text");
        text.text = value.to_string();
        apply_property(std::sync::Arc::make_mut(&mut text.style), "display", "none");
        out.push(text);
    }

    /// Pushes `svg`'s projected element (no children yet) onto `out`;
    /// returns its children's namespace and namespace bindings.
    #[inline(never)]
    fn push_projected_svg_element(&mut self, out: &mut Vec<WebCore>, svg: &crate::svg::SvgNode, path: &[usize],
        inherited_namespace: crate::types::Namespace, inherited_bindings: &std::collections::HashMap<String, String>)
        -> (crate::types::Namespace, std::collections::HashMap<String, String>)
    {
        use crate::types::{Namespace, NamespaceMetadata};
        let canonical_name = svg_dom_tag_name(svg);
        let bindings = svg_namespace_bindings(svg, inherited_bindings);
        let namespace = match canonical_name.as_str() {
            "svg" => Namespace::Svg,
            "math" if inherited_namespace == Namespace::Html => Namespace::MathMl,
            _ => inherited_namespace,
        };
        let local_name = if namespace == Namespace::Html {
            let local = canonical_name.split_once(':').and_then(|(prefix, local)| {
                (bindings.get(prefix).is_some_and(|uri| uri == "http://www.w3.org/1999/xhtml"))
                    .then_some(local)
            }).unwrap_or(&canonical_name);
            local.to_ascii_lowercase()
        } else { canonical_name };
        let mut node = self.new_box(&local_name);
        node.namespaces = NamespaceMetadata::with_local_name(namespace.clone(), &local_name, &node.tag);
        node.svg_tree_path = Some(path.to_vec());
        for attr in &svg.attributes {
            let name = match attr.namespace.as_deref() {
                Some(ns) if !ns.is_empty() => format!("{}:{}", ns, attr.name),
                _ => attr.name.clone(),
            };
            project_svg_attribute(&mut node, &name, &attr.value, &bindings);
        }
        let child_namespace = if namespace == Namespace::Svg
            && matches!(local_name.as_str(), "foreignObject" | "desc" | "title") {
            Namespace::Html
        } else { namespace };
        out.push(node);
        (child_namespace, bindings)
    }

    fn process_svg_script_hooks(&mut self, node: &crate::svg::SvgNode) {
        if matches!(node.kind, crate::svg::SvgElementKind::Script) {
            let mut attrs = crate::dom::attrs::AttrMap::new();
            for attr in &node.attributes {
                let name = match attr.namespace.as_deref() {
                    Some(ns) if !ns.is_empty() => format!("{}:{}", ns, attr.name),
                    _ => attr.name.clone(),
                };
                attrs.insert(name, attr.value.clone());
            }
            if let Some(ref mut on_script) = self.on_script {
                on_script("script", &attrs, &node.text);
            }
        }
        for child in &node.children {
            self.process_svg_script_hooks(child);
        }
    }

    /// Fire the host hook (if any) for an open tag.
    #[inline]
    pub(crate) fn fire_hook(&mut self, tag: &str, attrs: &crate::dom::attrs::AttrMap) {
        if let Some(ref mut f) = self.on_open_tag {
            f(tag, attrs);
        }
    }

    /// Parse children until close tag matching `parent_tag` or EOF.
    /// If `parent_tag` is empty, parse until EOF.
    /// All resulting boxes are appended to the provided `children` vec.
    ///
    /// Iterative implementation using an explicit stack — handles arbitrarily
    /// deep nesting without risking a stack overflow.
    pub(crate) fn parse_children_into(
        &mut self,
        parent_tag: &str,
        children: &mut Vec<WebCore>,
        ol_counter: &mut i32,
    ) {
        // Each frame represents one nesting level.
        struct Frame {
            parent_tag: String,
            node: WebCore, // the element whose children we're collecting
            ol_counter: i32,
        }

        /// Re-open the formatting elements an end tag closed out from under.
        ///
        /// HTML §13.2.4.3's "reconstruct the active formatting elements", run
        /// LAZILY like the spec does: the templates sit in `pending` until real
        /// content arrives, so `<p><b>1<i>2</b></p>` does not gain a stray empty
        /// `<i>`. Outermost first, which is the order `pending` is built in.
        fn reconstruct(stack: &mut Vec<Frame>, pending: &mut Vec<WebCore>) {
            for tpl in pending.drain(..) {
                stack.push(Frame {
                    parent_tag: tpl.tag.clone(),
                    node: tpl,
                    ol_counter: 0,
                });
            }
        }

        // Bottom frame collects the top-level children that will be returned.
        let mut stack: Vec<Frame> = Vec::new();
        let mut root = WebCore::new("__root__");
        if parent_tag == "math" {
            root.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::MathMl);
        }
        // A late body token merges into the implicit body. Preserve content
        // already reprocessed out of head; fragment parsing keeps its contract.
        if parent_tag == "body" && self.document_attributes.is_some() {
            root.children = std::mem::take(children);
        }
        stack.push(Frame {
            parent_tag: parent_tag.to_string(),
            node: root, // temporary container, no arena node needed
            ol_counter: *ol_counter,
        });

        loop {
            let cur_tag = &stack.last().unwrap().parent_tag;
            let preserve_ws = matches!(
                cur_tag.as_str(),
                "pre" | "textarea" | "listing" | "xmp" | "plaintext"
            );

            match self.tokens.get(self.pos).cloned() {
                None => break, // EOF

                Some(Token::CloseTag { tag }) => {
                    if self.document_attributes.is_some()
                        && matches!(tag.as_str(), "body" | "html")
                        && stack.last().unwrap().node.namespaces.namespace()
                            == &crate::types::Namespace::Html
                    {
                        self.pos += 1;
                        continue;
                    }
                    // Find matching frame in the stack (like a browser's
                    // "adoption agency" — pop implicit close tags up to
                    // the matching ancestor, or ignore if truly stray).
                    let match_idx = stack.iter().rposition(|f| f.parent_tag == tag);

                    // The adoption agency's "furthest block" case: a BLOCK was
                    // opened inside a formatting element and is still open when
                    // the formatting element ends — `<b>1<p>2</b>3</p>`.
                    //
                    // Reconstruction is not enough here, because the block has
                    // to come OUT of the formatting element: the answer is
                    // `<b>1</b><p><b>2</b>3</p>`, where the block is now a
                    // SIBLING of `<b>` and carries a copy of it around the
                    // content it already had. Closing normally instead nested
                    // the block inside `<b>` and left `3` outside the `<p>`
                    // entirely.
                    let furthest_block = match_idx
                        .filter(|_| is_formatting_element(&tag))
                        .and_then(|idx| {
                            stack
                                .iter()
                                .enumerate()
                                .skip(idx + 1)
                                .find(|(_, f)| is_special_element(&f.parent_tag))
                                .map(|(i, _)| i)
                        });

                    if let (Some(idx), Some(fb_idx)) = (match_idx, furthest_block) {
                        // Everything above the block closes into it as usual.
                        while stack.len() > fb_idx + 1 {
                            let frame = stack.pop().unwrap();
                            if is_formatting_element(&frame.parent_tag) {
                                let mut fresh = self.new_box(&frame.parent_tag);
                                fresh.attributes = frame.node.attributes.clone();
                                fresh.style = frame.node.style.clone();
                                self.pending_format.insert(0, fresh);
                            }
                            let mut node = frame.node;
                            self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                            stack.last_mut().unwrap().node.children.push(node);
                        }
                        self.pos += 1;
                        let mut fb = stack.pop().unwrap();
                        // The block keeps its content, wrapped in a copy of the
                        // formatting element it used to be inside.
                        if !fb.node.children.is_empty() {
                            let fmt = &stack[idx].node;
                            let mut wrapper = self.new_box(&tag);
                            wrapper.attributes = fmt.attributes.clone();
                            wrapper.style = fmt.style.clone();
                            wrapper.children = std::mem::take(&mut fb.node.children);
                            fb.node.children = vec![wrapper];
                        }
                        // Anything between the formatting element and the block
                        // closes normally; then the formatting element itself.
                        while stack.len() > idx {
                            let frame = stack.pop().unwrap();
                            let mut node = frame.node;
                            self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                            if stack.is_empty() {
                                // The formatting element was the bottom frame —
                                // nothing to reparent into, so fall back to the
                                // ordinary close.
                                *children = node.children;
                                return;
                            }
                            stack.last_mut().unwrap().node.children.push(node);
                        }
                        // The block stays OPEN, now a sibling of what closed.
                        stack.push(fb);
                        continue;
                    }

                    if let Some(idx) = match_idx {
                        // Pop frames from top down to (and including) the match.
                        // Non-matching frames above the match are implicitly closed.
                        while stack.len() > idx + 1 {
                            let frame = stack.pop().unwrap();
                            // A FORMATTING element closed this way is not really
                            // over — it is re-opened after the end tag so the
                            // text that follows keeps its formatting. Popped
                            // innermost-first, so each goes at the FRONT to keep
                            // the original nesting order on the way back in.
                            if is_formatting_element(&frame.parent_tag) {
                                let mut fresh = self.new_box(&frame.parent_tag);
                                fresh.attributes = frame.node.attributes.clone();
                                fresh.style = frame.node.style.clone();
                                self.pending_format.insert(0, fresh);
                            }
                            let mut node = frame.node;
                            self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                            stack.last_mut().unwrap().node.children.push(node);
                        }
                        // Now pop the matching frame itself.
                        self.pos += 1;
                        let frame = stack.pop().unwrap();
                        if stack.is_empty() {
                            *children = frame.node.children;
                            *ol_counter = frame.ol_counter;
                            return;
                        }
                        let mut node = frame.node;
                        self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                        stack.last_mut().unwrap().node.children.push(node);
                    } else if tag == "p" {
                        // `</p>` with no open `<p>` is not ignored: the spec
                        // inserts an element for a `<p>` START tag and then
                        // closes it, so `<p><div>x</div></p>` ends with an
                        // EMPTY paragraph after the div. Every browser has it.
                        self.pos += 1;
                        let mut node = self.new_box("p");
                        apply_property(
                            std::sync::Arc::make_mut(&mut node.style),
                            "display",
                            default_display("p"),
                        );
                        stack.last_mut().unwrap().node.children.push(node);
                    } else {
                        // Stray close tag with no matching open — ignore it.
                        self.pos += 1;
                    }
                }

                Some(Token::Comment(data)) => {
                    // A comment is a NODE. It was dropped at the token, so
                    // `<div>a<!--x-->b</div>` reached the DOM as `ab` and no
                    // comment could ever be read back or serialised.
                    self.pos += 1;
                    let mut node = self.new_box("#comment");
                    node.text = data;
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
                    stack.last_mut().unwrap().node.children.push(node);
                }

                Some(Token::Doctype(_)) => {
                    // ⛔ A doctype reaching ELEMENT content is a parse error
                    // and is ignored outright — measured: `<body><!DOCTYPE
                    // foo>` leaves `document.doctype` null and the mode
                    // quirks. Recording it here would invent a doctype the
                    // page does not have.
                    self.pos += 1;
                }

                Some(Token::Text(t)) => {
                    self.pos += 1;
                    // HTML §13.2.6.4.7: a line feed is ignored only as the
                    // very next token after a `pre`, `listing` or `textarea`
                    // start tag; a later text token keeps its leading LF
                    // (`<pre>\n<span>a</span>\n<span>b</span>`: the second
                    // LF is a forced break, WPT css-text
                    // `white-space-zero-fontsize-001`).
                    let after_start_tag = self.pos >= 2 && matches!(self.tokens.get(self.pos - 2),
                        Some(Token::OpenTag { tag, .. }) if matches!(tag.as_str(), "pre" | "listing" | "textarea"));
                    // CR LF and lone CRs are already one LF (§13.2.3.5,
                    // `tokenizer::normalize_newlines`).
                    let text_val = if preserve_ws && after_start_tag {
                        match t.strip_prefix('\n') {
                            Some(rest) => rest.to_string(),
                            None => t,
                        }
                    } else {
                        t
                    };
                    let keep = !text_val.is_empty();
                    if keep {
                        // Content arriving is what makes a pending formatting
                        // element real — see `reconstruct`.
                        reconstruct(&mut stack, &mut self.pending_format);
                        let mut text_node = self.new_box("#text");
                        text_node.text = text_val;
                        stack.last_mut().unwrap().node.children.push(text_node);
                    }
                }

                Some(Token::OpenTag {
                    tag,
                    attrs,
                    self_closing,
                }) => {
                    // The BOTTOM frame is the element the CALLER already opened,
                    // so this call cannot pop it — closing it means returning and
                    // letting the caller finish the node and re-read this token at
                    // its own level. The auto-close loop further down only reaches
                    // frames this call pushed (`stack.len() > 1`), so without this
                    // the implicit close silently did not happen for the element a
                    // recursion started on: `<p>a<div>b` nested the div inside the
                    // p, and `<p>a<p>b` nested p in p. `<body><p>a<div>` was right
                    // only because the body arm gives the stack a second frame.
                    // That makes the bug fire on exactly the shape `set_inner_html`
                    // and every generated fragment produce — markup with no <body>.
                    if stack.len() == 1
                        && (should_auto_close(&stack[0].parent_tag, &tag)
                            || (stack[0].parent_tag == "select" && closes_select(&tag)))
                    {
                        break; // token NOT consumed; the caller sees it next
                    }
                    self.pos += 1;

                    if self.merge_document_attributes(&tag, &attrs) { continue; }
                    if self.document_attributes.is_some() && self.head_closed && tag == "head"
                        && stack.last().unwrap().node.namespaces.namespace()
                            == &crate::types::Namespace::Html
                    { continue; }

                    // Script/noscript: the host can execute script and can
                    // consume noscript instead of parsing its fallback HTML.
                    if tag == "script" || tag == "noscript" && self.legacy_raw_noscript {
                        let content = if !self_closing {
                            self.collect_raw_text_until(&tag)
                        } else {
                            String::new()
                        };
                        let host_handled = if let Some(ref mut f) = self.on_script {
                            f(&tag, &attrs, &content)
                        } else {
                            false
                        };
                        let mut node = self.new_box(&tag);
                        node.attributes = attrs;
                        if tag == "noscript" && !host_handled {
                            let mut ol_counter = stack.last().unwrap().ol_counter;
                            node.children = self.parse_noscript_children(&content, &mut ol_counter);
                            stack.last_mut().unwrap().ol_counter = ol_counter;
                        } else {
                            node.text = content;
                            node.parser_suppressed = tag == "noscript";
                            apply_property(
                                std::sync::Arc::make_mut(&mut node.style),
                                "display",
                                "none",
                            );
                            super::tokenizer::raw_text_into_child(&mut node, || self.new_box("#text"));
                        }
                        stack.last_mut().unwrap().node.children.push(node);
                        continue;
                    }

                    // SVG: collect the foreign-content source and parse it into
                    // the native SVG tree used by layout, inspection, and paint.
                    if tag == "svg" {
                        let svg_body = if !self_closing {
                            self.collect_raw_text_until("svg")
                        } else {
                            String::new()
                        };
                        // Don't rasterize here — deferred to render time at the correct display size.
                        let node = self.inline_svg_element(attrs, &svg_body);
                        stack.last_mut().unwrap().node.children.push(node);
                        continue;
                    }

                    self.fire_hook(&tag, &attrs);

                    // ⛔ Register a `<link rel=stylesheet>` wherever it appears.
                    // The hook fires above, so a loader driven by the hook did
                    // fetch these — but `linked_stylesheets` was only filled by
                    // the `<head>` path, and a loader that walks THAT list saw
                    // just the head sheets. usps.com serves two of its eight in
                    // the head and six in the body, the navigation's among them,
                    // so the page rendered with a fraction of its CSS.
                    if tag == "link" {
                        let rel = attrs.get("rel").map(|s| s.as_str()).unwrap_or("");
                        let href = attrs.get("href").cloned().unwrap_or_default();
                        if rel.eq_ignore_ascii_case("stylesheet")
                            && !attrs.contains_key("disabled")
                            && !href.is_empty()
                        {
                            let media = attrs.get("media").cloned().unwrap_or_default();
                            // Inside template contents (any open template, not only the
                            // direct parent): inert, so no document sheet.
                            let in_template = stack.iter().any(|f| f.parent_tag == "template");
                            if !in_template {
                                if !self.linked_stylesheets.iter().any(|(h, _)| *h == href) {
                                    self.linked_stylesheets.push((href.clone(), media.clone()));
                                    self.document_stylesheets
                                        .push(DocumentStylesheet::Linked { href, media });
                                }
                            }
                        }
                    }

                    // Skip non-visual tags entirely
                    if is_non_visual(&tag) {
                        // Inside template contents (any open template, not only the
                            // direct parent): inert, so no document sheet.
                            let in_template = stack.iter().any(|f| f.parent_tag == "template");
                        if tag == "link" && in_template {
                            let mut link_node = self.new_box("link");
                            link_node.attributes = attrs;
                            apply_property(
                                std::sync::Arc::make_mut(&mut link_node.style),
                                "display",
                                "none",
                            );
                            stack.last_mut().unwrap().node.children.push(link_node);
                            continue;
                        }
                        if !self_closing {
                            self.skip_until_close(&tag);
                        }
                        continue;
                    }
                    // Style block: the CSS goes to the cascade AND the element
                    // stays in the tree.
                    //
                    // Only a `<style>` inside `<template shadowrootmode>` used
                    // to become a node, so `querySelector("style")` answered
                    // something in a shadow template and nothing on an ordinary
                    // page — the same element, present or absent depending on
                    // where it was written. It is `display: none` in the UA
                    // sheet, so keeping it changes nothing that is drawn.
                    //
                    // The template case still skips the cascade: those rules
                    // are scoped to the shadow root and `post_process_node`
                    // lifts them into its stylesheet.
                    if tag == "style" {
                        // The NODE keeps the author's source; only the CASCADE
                        // sees the normalized copy. Storing the normalized text
                        // on the node meant `styleEl.textContent` came back
                        // rewritten — an author's `18pt` read as `24.0000px` —
                        // and a serialize/reparse round-trip rewrote the page's
                        // own stylesheet.
                        let css = self.collect_raw_text_until("style");
                        let media = attrs.get("media").cloned().unwrap_or_default();
                        // Inside template contents (any open template, not only the
                            // direct parent): inert, so no document sheet.
                            let in_template = stack.iter().any(|f| f.parent_tag == "template");
                        let slot = (!in_template).then_some(self.document_stylesheets.len());
                        if !in_template {
                            if crate::css::evaluate_media(&media, 0.0, 0.0) {
                                self.add_inline_stylesheet(&css);
                            }
                            self.document_stylesheets.push(DocumentStylesheet::Inline {
                                css: css.clone().into(),
                                media,
                            });
                        }
                        // The text child is the only copy of the CSS
                        // (serializing both wrote it twice), sharing the
                        // element's never-rendered style.
                        let mut style_node = self.new_box("style");
                        if let Some(slot) = slot {
                            self.inline_style_owners.push((slot, style_node.node_id));
                        }
                        style_node.attributes = attrs;
                        apply_property(
                            std::sync::Arc::make_mut(&mut style_node.style),
                            "display",
                            "none",
                        );
                        style_node.text = css;
                        super::tokenizer::raw_text_into_child(&mut style_node, || self.new_box("#text"));
                        stack.last_mut().unwrap().node.children.push(style_node);
                        continue;
                    }
                    // Title. A `<title>` met outside the head is a parse error
                    // that the spec processes "using the rules for the in head
                    // insertion mode" — so it belongs to the head element, not
                    // to wherever it was written.
                    if tag == "title" {
                        let text = self.collect_raw_text_until("title");
                        self.title = text.trim().to_string();
                        self.push_head_node("title", attrs, text);
                        continue;
                    }

                    // Build the node
                    let mut node = self.new_box(&tag);
                    node.attributes = attrs;
                    if tag != "math" {
                        let parent = &stack.last().unwrap().node;
                        if parent.namespaces.namespace() == &crate::types::Namespace::MathMl
                            && !matches!(stack.last().unwrap().parent_tag.as_str(), "mi" | "mo" | "mn" | "ms" | "mtext") {
                            node.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::MathMl);
                        }
                    }
                    self.note_authored_details(&node);
                    apply_property(
                        std::sync::Arc::make_mut(&mut node.style),
                        "display",
                        default_display(&tag),
                    );
                    apply_presentational_attrs(&mut node);

                    // <img> handling
                    if node.is_image_element() {
                        if let Some(src) = node.attributes.get("src").cloned() {
                            node.resolved_src = resolve_url(&src, &self.base_url);
                        }
                    }

                    // List counter (uses the CURRENT frame's counter)
                    {
                        let frame = stack.last_mut().unwrap();
                        if tag == "ol" {
                            frame.ol_counter = 0;
                        }
                        if tag == "li" {
                            frame.ol_counter += 1;
                            std::sync::Arc::make_mut(&mut node.style).list_index = frame.ol_counter;
                        }
                    }

                    // `<a>` and `<nobr>` close a still-open element of their own
                    // kind (HTML §13.2.6.4.7 runs the adoption agency for them
                    // on the start tag). `<a href=1>1<a href=2>2</a>` is two
                    // sibling links in every browser; nesting them made the
                    // whole rest of the document a child of the first one.
                    //
                    // Formatting elements between the two are reconstructed, so
                    // `<a>1<b>2<a>3` keeps `3` bold — the same rule as an end
                    // tag, because that is what this effectively is.
                    // "in select" (HTML §13.2.6.4.16): `<input>`, `<keygen>`,
                    // `<textarea>` and a nested `<select>` are parse errors
                    // handled as `</select>`, so the element lands AFTER the
                    // select rather than inside it. Only those four — a `<div>`
                    // in a select stays where it was written.
                    if stack
                        .last()
                        .map(|f| f.parent_tag == "select")
                        .unwrap_or(false)
                        && closes_select(&tag)
                    {
                        // The `stack.len() == 1` case was handled before the
                        // token was consumed, above.
                        let frame = stack.pop().unwrap();
                        let mut closed = frame.node;
                        self.finish_element(&mut closed, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                        stack.last_mut().unwrap().node.children.push(closed);
                    }

                    // `<html>` and `<body>` start tags met again are parse
                    // errors whose ATTRIBUTES merge onto the existing element;
                    // they never create a second one. Building an element made
                    // `<body class=a>…<body class=b>` give a document two
                    // bodies, one nested in the other.
                    if matches!(tag.as_str(), "html" | "body") {
                        continue;
                    }

                    // A `<form>` while a form is open is IGNORED — the form
                    // element pointer is already set, and the spec inserts
                    // nothing (HTML §13.2.6.4.7). Nesting them gave a document
                    // two form owners for the same controls.
                    if tag == "form" && stack.iter().any(|f| f.parent_tag == "form") {
                        continue;
                    }

                    // `<button>` joins `<a>`/`<nobr>`: a second `<button>` ends
                    // the first rather than nesting inside it.
                    //
                    // `<table>` belongs here too — the "in table" mode closes an
                    // open table on a nested `<table>` start tag — but only when
                    // the open table is not the element this call was started
                    // for. Handing that case back to the caller mid-stack needs
                    // the token to be re-dispatched by the same insertion mode
                    // that opened it, which this parser does not model yet; see
                    // KNOWN_GAPS in `test_tree_construction`.
                    if matches!(tag.as_str(), "a" | "nobr" | "button") {
                        if let Some(idx) = stack.iter().rposition(|f| f.parent_tag == tag) {
                            if idx > 0 {
                                while stack.len() > idx {
                                    let frame = stack.pop().unwrap();
                                    if stack.len() > idx && is_formatting_element(&frame.parent_tag)
                                    {
                                        let mut fresh = self.new_box(&frame.parent_tag);
                                        fresh.attributes = frame.node.attributes.clone();
                                        fresh.style = frame.node.style.clone();
                                        self.pending_format.insert(0, fresh);
                                    }
                                    let mut closed = frame.node;
                                    self.finish_element(&mut closed, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                                    stack.last_mut().unwrap().node.children.push(closed);
                                }
                            }
                        }
                    }

                    // Table structure closes every element up to the scope it
                    // belongs to (HTML §13.2.6.4.13-15), even through formatting
                    // elements left open inside a cell, as the streaming parser does.
                    if matches!(tag.as_str(), "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "caption" | "colgroup") {
                        if let Some(table) = stack.iter().rposition(|f| f.parent_tag == "table") {
                            let close_from = match tag.as_str() {
                                "td" | "th" => stack[table + 1..].iter()
                                    .position(|f| matches!(f.parent_tag.as_str(), "td" | "th")),
                                "tr" => stack[table + 1..].iter()
                                    .position(|f| matches!(f.parent_tag.as_str(), "tr" | "caption" | "colgroup")),
                                _ => (stack.len() > table + 1).then_some(0),
                            }.map(|index| table + 1 + index);
                            if let Some(index) = close_from {
                                while stack.len() > index {
                                    let frame = stack.pop().unwrap();
                                    let mut closed = frame.node;
                                    self.finish_element(&mut closed, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                                    stack.last_mut().unwrap().node.children.push(closed);
                                }
                            }
                            // `tbody > td` gets its implied row, `table > tr` its body.
                            while let Some(parent) = stack.last()
                                .and_then(|f| super::table_normalize::implied_table_parent(&f.parent_tag, &tag))
                            {
                                let node = self.new_box(parent);
                                stack.push(Frame { parent_tag: parent.to_string(), node, ol_counter: 0 });
                            }
                        }
                    }

                    // HTML implicit closing: certain tags auto-close the
                    // current open element before opening a new one.
                    // Without this, unclosed <li>/<p>/<td>/etc. nest inside
                    // each other, creating absurdly deep DOM trees that
                    // overflow the stack during cascade/layout.
                    while stack.len() > 1 {
                        let cur = stack.last().unwrap().parent_tag.as_str();
                        if should_auto_close(cur, &tag) {
                            let frame = stack.pop().unwrap();
                            let mut closed = frame.node;
                            self.finish_element(&mut closed, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                            stack.last_mut().unwrap().node.children.push(closed);
                        } else {
                            break;
                        }
                    }

                    // After the implicit closes, before the element goes in:
                    // an element start tag is content too, so it re-opens any
                    // formatting element still waiting.
                    reconstruct(&mut stack, &mut self.pending_format);

                    if self_closing {
                        // Void element — post-process then push to current frame.
                        self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                        stack.last_mut().unwrap().node.children.push(node);
                    } else {
                        // Non-void — push a new frame; children will be collected
                        // into node.children until the matching close tag.
                        stack.push(Frame {
                            parent_tag: tag,
                            node,
                            ol_counter: 0,
                        });
                    }
                }
            }
        }

        // EOF reached — collapse remaining frames.
        while let Some(frame) = stack.pop() {
            if stack.is_empty() {
                *children = frame.node.children;
                *ol_counter = frame.ol_counter;
            } else {
                let mut node = frame.node;
                self.finish_element(&mut node, stack.last().map(|f| (f.parent_tag.as_str(), f.node.namespaces.namespace(), f.node.children.as_slice())));
                stack.last_mut().unwrap().node.children.push(node);
            }
        }
    }

    /// Handle a single open tag: create its node, parse its children (iteratively),
    /// apply post-processing, and push the finished node to `children`.
    /// Called from the top-level html/head/body skeleton parser for stray tags.
    pub(crate) fn handle_tag(
        &mut self,
        tag: String,
        attrs: crate::dom::attrs::AttrMap,
        self_closing: bool,
        children: &mut Vec<WebCore>,
        ol_counter: &mut i32,
    ) {
        // Reaching here at all means the token was not `<html>`, `<head>` or
        // `<body>` — it is content, and content closes the head (§13.2.6:
        // "anything else" in "before head" / "in head" pops out to the body).
        // Both of this method's callers are the skeleton parser's fallback
        // arm, so this is the one place that has to say it.
        self.head_closed = true;

        if self.merge_document_attributes(&tag, &attrs) { return; }

        // Script/noscript: give host first chance, else show noscript as HTML.
        if tag == "script" || tag == "noscript" && self.legacy_raw_noscript {
            let content = if !self_closing {
                self.collect_raw_text_until(&tag)
            } else {
                String::new()
            };
            let host_handled = if let Some(ref mut f) = self.on_script {
                f(&tag, &attrs, &content)
            } else {
                false
            };
            if tag == "noscript" {
                let mut node = self.new_box("noscript");
                node.attributes = attrs;
                if host_handled {
                    node.text = content;
                    node.parser_suppressed = true;
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
                    super::tokenizer::raw_text_into_child(&mut node, || self.new_box("#text"));
                } else {
                    node.children = self.parse_noscript_children(&content, ol_counter);
                }
                children.push(node);
            } else {
                // A script is an element of the tree wherever it sits (HTML
                // §13.2.6.4.4): a body child kept as `parse_children_into`
                // keeps a nested one, so `document.scripts` and selectors
                // see it. The UA stylesheet supplies its default display.
                let mut node = self.new_box("script");
                node.attributes = attrs;
                node.text = content;
                apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
                super::tokenizer::raw_text_into_child(&mut node, || self.new_box("#text"));
                children.push(node);
            }
            return;
        }
        // ⛔ A `<link rel=stylesheet>` counts wherever it appears, not only in
        // `<head>`. Body-inserted stylesheets are ordinary on the web — usps.com
        // serves two of its eight in the head and SIX in the body, including the
        // one that styles the navigation. Skipping them as "non-visual" meant
        // those sheets were never registered and never fetched, and the page
        // rendered with a fraction of its CSS: unstyled nav, no layout, one
        // long column.
        if tag == "link" {
            let rel = attrs.get("rel").map(|s| s.as_str()).unwrap_or("");
            let media = attrs.get("media").map(|s| s.as_str()).unwrap_or("");
            let href = attrs.get("href").cloned().unwrap_or_default();
            if rel.eq_ignore_ascii_case("stylesheet")
                && !attrs.contains_key("disabled")
                && !href.is_empty()
            {
                let onload = attrs.get("onload").map(|s| s.as_str()).unwrap_or("");
                let is_async_screen = onload.contains("media")
                    && (onload.contains("all") || onload.contains("screen"));
                let is_print_only = media.eq_ignore_ascii_case("print") && !is_async_screen;
                let effective_media = if is_async_screen { "all" } else { media };
                // Print-only sheets are not fetched for screen rendering, the
                // same rule the head path applies.
                if !is_print_only {
                    self.fire_hook(&tag, &attrs);
                }
                self.linked_stylesheets
                    .push((href.clone(), effective_media.to_string()));
                self.document_stylesheets.push(DocumentStylesheet::Linked {
                    href,
                    media: effective_media.to_string(),
                });
            }
            if !self_closing {
                self.skip_until_close(&tag);
            }
            return;
        }
        if is_non_visual(&tag) {
            if !self_closing {
                self.skip_until_close(&tag);
            }
            return;
        }
        if tag == "style" {
            let css = self.collect_raw_text_until("style");
            let media = attrs.get("media").cloned().unwrap_or_default();
            if crate::css::evaluate_media(&media, 0.0, 0.0) {
                self.add_inline_stylesheet(&css);
            }
            let slot = self.document_stylesheets.len();
            self.document_stylesheets.push(DocumentStylesheet::Inline {
                css: css.clone().into(),
                media,
            });
            // The element stays in the tree — see the sibling arm in
            // `parse_children_into`.
            let mut style_node = self.new_box("style");
            self.inline_style_owners.push((slot, style_node.node_id));
            style_node.attributes = attrs;
            apply_property(
                std::sync::Arc::make_mut(&mut style_node.style),
                "display",
                "none",
            );
            style_node.text = css;
            super::tokenizer::raw_text_into_child(&mut style_node, || self.new_box("#text"));
            children.push(style_node);
            return;
        }
        if tag == "title" {
            let text = self.collect_raw_text_until("title");
            self.title = text.trim().to_string();
            self.push_head_node("title", attrs, text);
            return;
        }

        // SVG: collect the foreign-content source and parse it into the native
        // SVG tree for intrinsic sizing, DOM projection, and paint.
        if tag == "svg" {
            let svg_body = if !self_closing {
                self.collect_raw_text_until("svg")
            } else {
                String::new()
            };
            let node = self.inline_svg_element(attrs, &svg_body);
            children.push(node);
            return;
        }

        self.fire_hook(&tag, &attrs);
        let mut node = self.new_box(&tag);
        node.attributes = attrs;
        self.note_authored_details(&node);
        apply_property(
            std::sync::Arc::make_mut(&mut node.style),
            "display",
            default_display(&tag),
        );
        apply_presentational_attrs(&mut node);

        if node.is_image_element() {
            if let Some(src) = crate::html::image_fallback_source(&node).map(str::to_string) {
                node.resolved_src = resolve_url(&src, &self.base_url);
            }
        }
        if tag == "video" {
            if let Some(poster) = node.attributes.get("poster").cloned() {
                node.resolved_src = resolve_url(&poster, &self.base_url);
                if poster.trim_start().starts_with("data:")
                    && let Some(decoded) =
                        crate::html::load_decoded_image_from_src(&poster, &self.base_url)
                {
                    crate::html::set_decoded_image_on_node(&mut node, decoded);
                }
            }
        }
        // Canvas/video/audio: set default dimensions from width/height attributes
        if matches!(tag.as_str(), "canvas" | "video" | "audio") {
            let default_w: u32 = if tag == "canvas" { 300 } else { 300 };
            let default_h: u32 = if tag == "canvas" { 150 } else { 150 };
            let w = node
                .attributes
                .get("width")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(default_w);
            let h = node
                .attributes
                .get("height")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(default_h);
            if node.style.box_.width.is_auto() {
                std::sync::Arc::make_mut(&mut node.style).box_.width =
                    crate::types::CssLength::Px(w as f32);
            }
            if node.style.box_.height.is_auto() {
                std::sync::Arc::make_mut(&mut node.style).box_.height =
                    crate::types::CssLength::Px(h as f32);
            }
            if tag == "canvas" {
                node.image_width = w;
                node.image_height = h;
                node.image_data_width = w;
                node.image_data_height = h;
                // Transparent pixel buffer — ready for drawing
                node.image_data = Some(std::sync::Arc::new(vec![0u8; (w * h * 4) as usize]));
            }
        }
        if tag == "ol" {
            *ol_counter = 0;
        }
        if tag == "li" {
            *ol_counter += 1;
            std::sync::Arc::make_mut(&mut node.style).list_index = *ol_counter;
        }
        if !self_closing {
            let mut inner_ol = 0i32;
            self.parse_children_into(&tag, &mut node.children, &mut inner_ol);
        }
        // The parent is the body, whose box is never finished by
        // `post_process_node`, so nothing would turn a declarative shadow
        // root here into a shadow tree: a top-level template is ordinary.
        self.finish_element(&mut node, None);

        children.push(node);
    }

    pub(crate) fn collect_raw_text_until(&mut self, end_tag: &str) -> String {
        let mut out = String::new();
        loop {
            match self.tokens.get(self.pos).cloned() {
                None => break,
                Some(Token::CloseTag { tag }) if tag == end_tag => {
                    self.pos += 1;
                    break;
                }
                Some(Token::Text(t)) => {
                    out.push_str(&t);
                    self.pos += 1;
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        out
    }

    pub(crate) fn skip_until_close(&mut self, end_tag: &str) {
        let mut depth = 1usize;
        loop {
            match self.tokens.get(self.pos).cloned() {
                None => break,
                Some(Token::OpenTag { tag, .. }) => {
                    if tag == end_tag {
                        depth += 1;
                    }
                    self.pos += 1;
                }
                Some(Token::CloseTag { tag }) => {
                    if tag == end_tag {
                        depth -= 1;
                        self.pos += 1;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        self.pos += 1;
                    }
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod inline_cache_tests {
    use super::*;

    fn without_cache<T>(f: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                BYPASS_TREE_INLINE_CACHE.with(|bypass| bypass.set(self.0));
            }
        }
        let _restore = Restore(BYPASS_TREE_INLINE_CACHE.with(|bypass| bypass.replace(true)));
        f()
    }

    fn assert_sheet_parity(actual: &Stylesheet, expected: &Stylesheet) {
        assert_eq!(
            format!("{:?}", actual.rules),
            format!("{:?}", expected.rules)
        );
        assert_eq!(actual.variables, expected.variables);
        assert_eq!(actual.font_faces, expected.font_faces);
        assert_eq!(actual.page_rules, expected.page_rules);
        assert_eq!(actual.counter_styles, expected.counter_styles);
        assert_eq!(actual.layer_order, expected.layer_order);
        assert_eq!(actual.layer_declarations, expected.layer_declarations);
        assert_eq!(actual.source_count, expected.source_count);
        assert_eq!(
            format!("{:?}", actual.keyframe_rules),
            format!("{:?}", expected.keyframe_rules)
        );
        assert_eq!(actual.keyframes.len(), expected.keyframes.len());
        for (name, stops) in &expected.keyframes {
            assert_eq!(
                format!("{:?}", actual.keyframes.get(name).unwrap()),
                format!("{stops:?}")
            );
        }
    }

    #[test]
    fn inline_tree_cache_matches_legacy_metadata_origin_urls_and_order() {
        let sources = [
            "@layer base, theme; :root { --ink: red; } @layer base { .inbox { font-size: 18pt; color: var(--ink); background: url('../mail.png'); } } @font-face { font-family: Mail; src: url('mail.woff2'); } @page { margin: 12pt; } @counter-style mail { system: cyclic; symbols: 'x'; } @keyframes pulse { from { opacity: 0; } to { opacity: 1; } }",
            "@layer theme { .inbox { color: blue !important; } } :root { --ink: green; } @media (min-width: 700px) { @layer wide; @keyframes pulse { from { opacity: .5; } to { opacity: 1; } } }",
            "/* source-only sheets still count */",
            "@layer base { .inbox { color: black; } }",
        ];
        let mut legacy = Stylesheet::default();
        let mut cached = HtmlParser::new(Vec::new());
        cached.base_url = "https://different-base.test/mail/".into();
        for css in sources {
            legacy.parse_and_add(&normalize_css_text(css));
            cached.add_inline_stylesheet(css);
            assert_sheet_parity(&cached.stylesheet, &legacy);
        }
        for width in [400.0, 1000.0, 400.0] {
            legacy.resolve_variables_for_viewport(width, 800.0);
            cached
                .stylesheet
                .resolve_variables_for_viewport(width, 800.0);
            assert_sheet_parity(&cached.stylesheet, &legacy);
        }
        let pristine = parsed_tree_inline_stylesheet(sources[0]);
        assert!(
            pristine
                .rules
                .iter()
                .all(|rule| rule.specificity < AUTHOR_ORIGIN_BOOST)
        );
        assert!(pristine.font_faces[0].src.contains("mail.woff2"));
        assert!(!pristine.font_faces[0].src.contains("different-base"));
        assert!(!pristine.counter_styles[0].author_origin);
        assert!(!pristine.keyframe_rules[0].author_origin);
        let mut modified = (*pristine).clone();
        modified.variables.insert("--ink".into(), "changed".into());
        modified.rules.clear();
        let fresh = parsed_tree_inline_stylesheet(sources[0]);
        assert_eq!(
            fresh.variables.get("--ink").map(String::as_str),
            Some("red")
        );
        assert!(!fresh.rules.is_empty());
        let changed = parsed_tree_inline_stylesheet(&sources[0].replace("red", "purple"));
        assert_eq!(
            changed.variables.get("--ink").map(String::as_str),
            Some("purple")
        );
    }

    fn shadow_sheets(node: &WebCore, out: &mut Vec<Stylesheet>) {
        if let Some(shadow) = &node.shadow_root {
            out.push(shadow.stylesheet.clone());
            for child in &shadow.children {
                shadow_sheets(child, out);
            }
        }
        for child in &node.children {
            shadow_sheets(child, out);
        }
    }

    #[test]
    fn inline_tree_cache_full_document_matches_uncached_and_keeps_shadow_independent() {
        let html = "<!doctype html><html><head><style>@layer first, last; :root { --ink: red; } p { font-size: 18pt; background: url('../mail.png'); }</style><style media=print>p { color: magenta; }</style></head><body><style>@layer last { p { color: var(--ink); } }</style><div><style>:root { --ink: green; } p { color: blue !important; }</style></div><template><style>.unattached { color: orange; }</style></template><section><template shadowrootmode=open><style>p { font-size: 18pt; color: purple; }</style><p>Shadow</p></template></section><p>Inbox</p></body></html>";
        let parse = || {
            crate::html::parse_html_with_hooks_defer_cascade(
                html,
                "https://example.test/mail/",
                |_, _| {},
            )
        };
        let legacy = without_cache(parse);
        for _ in 0..2 {
            let cached = parse();
            assert_sheet_parity(&cached.stylesheet, &legacy.stylesheet);
            assert_eq!(
                crate::html::serialize_html(&cached),
                crate::html::serialize_html(&legacy)
            );
            assert_eq!(
                format!("{:?}", cached.document_stylesheets),
                format!("{:?}", legacy.document_stylesheets)
            );
            let mut expected_shadow = Vec::new();
            let mut actual_shadow = Vec::new();
            shadow_sheets(&legacy.root, &mut expected_shadow);
            shadow_sheets(&cached.root, &mut actual_shadow);
            assert_eq!(actual_shadow.len(), 1);
            assert_eq!(actual_shadow.len(), expected_shadow.len());
            assert_sheet_parity(&actual_shadow[0], &expected_shadow[0]);
            assert!(
                !cached
                    .stylesheet
                    .rules
                    .iter()
                    .any(|rule| rule.original_selector.contains("unattached"))
            );
        }
    }

    #[test]
    #[ignore = "local full-tree benchmark; set WEBCORE_HTML_BENCH_FIXTURE"]
    fn benchmark_local_gmail_full_tree_inline_cache() {
        use std::hint::black_box;
        use std::time::Instant;

        let path = std::env::var_os("WEBCORE_HTML_BENCH_FIXTURE")
            .expect("set WEBCORE_HTML_BENCH_FIXTURE to the existing local Gmail HTML page");
        let bytes = std::fs::read(path).expect("read local Gmail fixture");
        let html = String::from_utf8_lossy(&bytes);
        let parse =
            || crate::html::parse_html_with_hooks_defer_cascade(black_box(&html), "", |_, _| {});
        let expected = without_cache(parse);
        let started = Instant::now();
        let first = parse();
        let first_elapsed = started.elapsed();
        assert_sheet_parity(&first.stylesheet, &expected.stylesheet);
        assert_eq!(
            first.document_stylesheets.len(),
            expected.document_stylesheets.len()
        );
        drop(first);
        drop(expected);
        eprintln!(
            "full tree first cached parse: {} bytes, {:?}",
            bytes.len(),
            first_elapsed
        );
        for cached in [false, true, false, true] {
            let started = Instant::now();
            for _ in 0..5 {
                let doc = if cached {
                    parse()
                } else {
                    without_cache(parse)
                };
                black_box(doc);
            }
            eprintln!(
                "full tree: inline cache {cached}, 5 parses, {:?} (includes inline CSS; cascade deferred)",
                started.elapsed()
            );
        }
    }
}
