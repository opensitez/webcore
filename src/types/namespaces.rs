//! Expanded names shared by DOM, selector matching and SVG projection.

use crate::dom::attrs::AttrMap;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Namespace {
    None,
    Html,
    Svg,
    MathMl,
    Xml,
    Xmlns,
    XLink,
    Other(Arc<str>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_names_ignore_prefixes_but_not_uri_or_xml_case() {
        let first = NamespaceMetadata::for_qualified_name(Namespace::Other(Arc::from("urn:a")), "p:Item");
        let second = NamespaceMetadata::for_qualified_name(Namespace::Other(Arc::from("urn:a")), "q:Item");
        assert!(first.same_expanded_name("p:Item", &second, "q:Item"));
        assert!(!first.same_expanded_name("p:Item", &NamespaceMetadata::new(Namespace::None), "Item"));
        assert!(!first.same_expanded_name("p:Item", &NamespaceMetadata::new(Namespace::Other(Arc::from("urn:a"))), "item"));
        let html = NamespaceMetadata::shared(Namespace::Html);
        assert!(html.same_expanded_name("DIV", &html, "div"));
        let null = NamespaceMetadata::for_qualified_name(Namespace::None, "literal:colon");
        assert_eq!(null.local_name("literal:colon"), "literal:colon");
    }

    #[test]
    fn canonical_local_name_can_differ_from_normalized_tag() {
        let metadata = NamespaceMetadata::with_local_name(Namespace::Svg, "foreignObject", "foreignobject");
        assert_eq!(metadata.local_name("foreignobject"), "foreignObject");
        assert_eq!(metadata.namespace_uri(), Namespace::Svg.uri());
    }

    #[test]
    fn one_qualified_name_can_project_several_expanded_attributes() {
        let mut metadata = NamespaceMetadata::new(Namespace::Svg);
        let mut attrs = AttrMap::new();
        metadata.set_attribute(&mut attrs, Namespace::XLink, "p:href", "link");
        metadata.set_attribute(&mut attrs, Namespace::Xml, "p:href", "xml");
        metadata.set_attribute(&mut attrs, Namespace::None, "p:href", "plain");
        assert_eq!(metadata.attributes_expanded(&attrs).count(), 3);
        metadata.remove_attribute(&mut attrs, None, "p:href");
        assert_eq!(attrs.get("p:href").map(String::as_str), Some("link"));
        metadata.remove_attribute(&mut attrs, Namespace::XLink.uri(), "href");
        assert_eq!(attrs.get("p:href").map(String::as_str), Some("xml"));
        assert_eq!(metadata.attribute_value(&attrs, None, "href"), None);
        assert_eq!(metadata.attribute_value(&attrs, Namespace::Xml.uri(), "href"), Some("xml"));
    }
}

impl Namespace {
    pub fn from_uri(uri: &str) -> Self {
        match uri {
            "" => Self::None,
            "http://www.w3.org/1999/xhtml" => Self::Html,
            "http://www.w3.org/2000/svg" => Self::Svg,
            "http://www.w3.org/1998/Math/MathML" => Self::MathMl,
            "http://www.w3.org/XML/1998/namespace" => Self::Xml,
            "http://www.w3.org/2000/xmlns/" => Self::Xmlns,
            "http://www.w3.org/1999/xlink" => Self::XLink,
            other => Self::Other(Arc::from(other)),
        }
    }

    pub fn uri(&self) -> Option<&str> {
        Some(match self {
            Self::None => return None,
            Self::Html => "http://www.w3.org/1999/xhtml",
            Self::Svg => "http://www.w3.org/2000/svg",
            Self::MathMl => "http://www.w3.org/1998/Math/MathML",
            Self::Xml => "http://www.w3.org/XML/1998/namespace",
            Self::Xmlns => "http://www.w3.org/2000/xmlns/",
            Self::XLink => "http://www.w3.org/1999/xlink",
            Self::Other(uri) => uri,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NamespacedAttribute {
    namespace: Namespace,
    qualified_name: String,
    local_name: Arc<str>,
    value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespaceMetadata {
    namespace: Namespace,
    local_name: Option<Arc<str>>,
    attributes: Vec<NamespacedAttribute>,
    // Only qualified-name collisions need a null-namespace ownership marker.
    null_collisions: HashSet<String>,
    /// On the document element only: the HTML pragma-set default language
    /// (`<meta http-equiv=content-language>`), the language of elements with
    /// no `lang` on themselves or any ancestor (HTML §3.2.6.2).
    document_language: Option<Arc<str>>,
    /// On the document element only: the page's supported color schemes from
    /// the first valid `<meta name=color-scheme>` (HTML §4.2.5.5), applied
    /// as a presentational hint so author CSS still overrides it.
    page_color_scheme: Option<Arc<str>>,
    /// On a child document's document element only: its container frame's
    /// `marginwidth` and `marginheight` (rules for parsing non-negative
    /// integers), the body's last margin hint source (HTML §15.3.3).
    container_frame_margins: Option<[Option<u32>; 2]>,
    /// On the document element of a standalone SVG document only (an
    /// `image/svg+xml` resource): the outermost `<svg>` that IS the document
    /// element (`WebCore::is_document_element`), not one inline in HTML.
    standalone_svg_root: bool,
}

impl Default for NamespaceMetadata {
    fn default() -> Self { Self::new(Namespace::Html) }
}

impl NamespaceMetadata {
    pub fn new(namespace: Namespace) -> Self {
        Self { namespace, local_name: None, attributes: Vec::new(), null_collisions: HashSet::new(),
            document_language: None, page_color_scheme: None,
            container_frame_margins: None, standalone_svg_root: false }
    }

    /// Whether this is the root `<svg>` of a standalone SVG document.
    pub(crate) fn is_standalone_svg_root(&self) -> bool { self.standalone_svg_root }

    /// Whether the element named `tag` with this metadata is the document
    /// element: an `<html>`, or the outermost `<svg>` of a standalone SVG
    /// document (never an `<svg>` inline in HTML). The one definition
    /// behind `WebCore::is_document_element` and the `:root` matcher.
    pub(crate) fn is_document_element(&self, tag: &str) -> bool {
        tag.eq_ignore_ascii_case("html") || self.standalone_svg_root
    }

    /// A copy marking the root `<svg>` of a standalone SVG document.
    pub(crate) fn with_standalone_svg_root(this: &Arc<Self>) -> Arc<Self> {
        let mut metadata = (**this).clone();
        metadata.standalone_svg_root = true;
        Arc::new(metadata)
    }

    /// A copy without that mark (a `<use>` instance of the root `<svg>`,
    /// which is not the document element; `svg::instance`).
    pub(crate) fn without_standalone_svg_root(this: &Arc<Self>) -> Arc<Self> {
        let mut metadata = (**this).clone();
        metadata.standalone_svg_root = false;
        Arc::new(metadata)
    }

    pub(crate) fn document_language(&self) -> Option<&str> { self.document_language.as_deref() }

    pub(crate) fn page_color_scheme(&self) -> Option<&str> { self.page_color_scheme.as_deref() }

    /// The container frame's `[marginwidth, marginheight]` (child documents).
    pub(crate) fn container_frame_margins(&self) -> Option<[Option<u32>; 2]> { self.container_frame_margins }

    pub(crate) fn with_container_frame_margins(this: &Arc<Self>, margins: Option<[Option<u32>; 2]>) -> Arc<Self> {
        let mut metadata = (**this).clone();
        metadata.container_frame_margins = margins;
        Arc::new(metadata)
    }

    pub(crate) fn with_page_color_scheme(this: &Arc<Self>, scheme: &str) -> Arc<Self> {
        let mut metadata = (**this).clone();
        metadata.page_color_scheme = Some(Arc::from(scheme));
        Arc::new(metadata)
    }

    /// A copy carrying `language` as the document's default language; never
    /// mutates the shared per-namespace instances.
    pub(crate) fn with_document_language(this: &Arc<Self>, language: &str) -> Arc<Self> {
        let mut metadata = (**this).clone();
        metadata.document_language = Some(Arc::from(language));
        Arc::new(metadata)
    }

    pub fn shared(namespace: Namespace) -> Arc<Self> {
        static HTML: LazyLock<Arc<NamespaceMetadata>> = LazyLock::new(|| Arc::new(NamespaceMetadata::default()));
        static NULL: LazyLock<Arc<NamespaceMetadata>> = LazyLock::new(|| Arc::new(NamespaceMetadata::new(Namespace::None)));
        static SVG: LazyLock<Arc<NamespaceMetadata>> = LazyLock::new(|| Arc::new(NamespaceMetadata::new(Namespace::Svg)));
        static MATH: LazyLock<Arc<NamespaceMetadata>> = LazyLock::new(|| Arc::new(NamespaceMetadata::new(Namespace::MathMl)));
        match namespace {
            Namespace::Html => HTML.clone(), Namespace::None => NULL.clone(),
            Namespace::Svg => SVG.clone(), Namespace::MathMl => MATH.clone(),
            other => Arc::new(Self::new(other)),
        }
    }

    pub fn for_qualified_name(namespace: Namespace, name: &str) -> Arc<Self> {
        if namespace != Namespace::None && let Some((_, local)) = name.split_once(':') {
            let mut metadata = Self::new(namespace);
            metadata.local_name = Some(Arc::from(local));
            Arc::new(metadata)
        } else { Self::shared(namespace) }
    }

    pub fn namespace_uri(&self) -> Option<&str> { self.namespace.uri() }
    pub fn namespace(&self) -> &Namespace { &self.namespace }

    pub(crate) fn with_local_name(namespace: Namespace, local: &str, tag: &str) -> Arc<Self> {
        if local == tag { return Self::shared(namespace); }
        let mut metadata = Self::new(namespace);
        metadata.local_name = Some(Arc::from(local));
        Arc::new(metadata)
    }

    pub(crate) fn has_namespaced_attributes(&self) -> bool { !self.attributes.is_empty() }

    pub(crate) fn qualified_attribute<'a>(&'a self, attributes: &'a AttrMap,
        namespace: Option<&str>, local: &'a str) -> Option<&'a str> {
        if namespace.is_none() {
            return self.attribute_value(attributes, None, local).map(|_| local);
        }
        self.attributes.iter().find(|attr| attr.namespace.uri() == namespace
            && attr.local_name.as_ref() == local).map(|attr| attr.qualified_name.as_str())
    }

    pub(crate) fn attribute_namespaces(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attributes.iter().filter_map(|attr|
            attr.namespace.uri().map(|uri| (attr.qualified_name.as_str(), uri)))
    }

    pub fn local_name<'a>(&'a self, qualified_name: &'a str) -> &'a str {
        self.local_name.as_deref().unwrap_or(qualified_name)
    }

    pub fn same_expanded_name(&self, name: &str, other: &Self, other_name: &str) -> bool {
        self.namespace == other.namespace && if self.namespace == Namespace::Html {
            self.local_name(name).eq_ignore_ascii_case(other.local_name(other_name))
        } else { self.local_name(name) == other.local_name(other_name) }
    }

    pub fn attributes_expanded<'a>(&'a self, attributes: &'a AttrMap)
        -> impl Iterator<Item = (Option<&'a str>, &'a str, &'a str)> {
        attributes.iter().filter(move |(name, _)| !self.attributes.iter().any(|attr| attr.qualified_name == name.as_str())
            || self.null_collisions.contains(name.as_str()))
            .map(|(name, value)| (None, name.as_str(), value.as_str()))
            .chain(self.attributes.iter().map(|attr|
                (attr.namespace.uri(), attr.local_name.as_ref(), attr.value.as_str())))
    }

    pub fn attribute_value<'a>(&'a self, attributes: &'a AttrMap, namespace: Option<&str>, local: &str)
        -> Option<&'a str> {
        // Without namespaced attributes every entry is a null-namespace one.
        if self.attributes.is_empty() {
            return if namespace.is_none() { attributes.get(local).map(String::as_str) } else { None };
        }
        self.attributes_expanded(attributes).find(|(ns, name, _)| *ns == namespace && *name == local)
            .map(|(_, _, value)| value)
    }

    fn project(&self, attributes: &mut AttrMap, qualified: &str) {
        if self.null_collisions.contains(qualified) { return; }
        if let Some(attr) = self.attributes.iter().find(|attr| attr.qualified_name == qualified) {
            attributes.insert(qualified, attr.value.clone());
        } else { attributes.remove(qualified); }
    }

    pub(crate) fn set_attribute(&mut self, attributes: &mut AttrMap, namespace: Namespace,
        qualified: &str, value: &str) {
        if namespace == Namespace::None {
            if self.attributes.iter().any(|attr| attr.qualified_name == qualified) {
                self.null_collisions.insert(qualified.to_owned());
            }
            attributes.insert(qualified, value);
            return;
        }
        let local = qualified.split_once(':').map_or(qualified, |(_, local)| local);
        // DOM §4.9 "set an attribute value": an attribute with this
        // namespace and local name only takes the new value; its prefix
        // (qualified name) stays (`setAttributeNS(xlink, 'href', v)` keeps
        // `xlink:href`; Chrome 158 agrees).
        if let Some(attr) = self.attributes.iter_mut()
            .find(|attr| attr.namespace == namespace && attr.local_name.as_ref() == local) {
            attr.value = value.to_owned();
            let existing = attr.qualified_name.clone();
            self.project(attributes, &existing);
            return;
        }
        if attributes.contains_key(qualified) && !self.attributes.iter().any(|attr| attr.qualified_name == qualified) {
            self.null_collisions.insert(qualified.to_owned());
        }
        self.attributes.push(NamespacedAttribute { namespace, qualified_name: qualified.to_owned(),
            local_name: Arc::from(local), value: value.to_owned() });
        self.project(attributes, qualified);
    }

    pub(crate) fn remove_attribute(&mut self, attributes: &mut AttrMap, namespace: Option<&str>, local: &str) {
        if namespace.is_none() {
            let present = self.attributes_expanded(attributes).any(|(ns, name, _)| ns.is_none() && name == local);
            if present {
                attributes.remove(local);
                self.null_collisions.remove(local);
                self.project(attributes, local);
            }
        } else if let Some(index) = self.attributes.iter().position(|attr|
            attr.namespace.uri() == namespace && attr.local_name.as_ref() == local) {
            let removed = self.attributes.remove(index);
            self.project(attributes, &removed.qualified_name);
        }
    }

    pub(crate) fn set_qualified_attribute(&mut self, qualified: &str, value: &str) {
        if !self.null_collisions.contains(qualified)
            && let Some(attr) = self.attributes.iter_mut().find(|attr| attr.qualified_name == qualified) {
            attr.value = value.to_owned();
        }
    }

    pub(crate) fn remove_qualified_attribute(&mut self, attributes: &mut AttrMap, qualified: &str) {
        if self.null_collisions.remove(qualified) {
            attributes.remove(qualified);
        } else if let Some(index) = self.attributes.iter().position(|attr| attr.qualified_name == qualified) {
            self.attributes.remove(index);
        } else { attributes.remove(qualified); }
        self.project(attributes, qualified);
    }
}
