//! An element's attribute list.
//!
//! DOM §4.9 calls it a LIST, not a map, and the order is observable in three
//! places at once: `getAttributeNames()` returns the qualified names "in
//! order", `element.attributes.item(i)` indexes that same order, and the HTML
//! fragment serializing algorithm (HTML §13.3) writes attributes in it. A
//! `HashMap` answers all three differently on every run.
//!
//! The order is: **first set wins the position, last set wins the value.**
//! Verified against Chrome — `<div id=d zebra=1 alpha=2>` then
//! `setAttribute("aaa", …)` gives `id,zebra,alpha,aaa`, and a later
//! `setAttribute("zebra", …)` leaves zebra at index 1 rather than moving it to
//! the end. That is the one place this differs from `css::Declarations`, where
//! a redeclaration DOES move: a CSS declaration's position is its cascade
//! order, an attribute's position is its identity.
//!
//! Elements carry a handful of attributes, so a linear scan over a `Vec` beats
//! hashing: no allocation per key, and the whole list is one cache line's worth
//! of pointers.

/// An ordered attribute list, with the `HashMap` surface the crate already
/// uses so existing call sites read unchanged.
#[derive(Clone, Default)]
pub struct AttrMap {
    entries: Option<std::sync::Arc<Entries>>,
}

/// The shared attribute list and what is derived from it; every write goes
/// through `AttrMap::entries_mut`, which drops the derived part.
#[derive(Clone, Default)]
struct Entries {
    list: Vec<(String, String)>,
    class_atoms: std::sync::OnceLock<Box<[crate::css::atoms::Atom]>>,
    /// Present only in a synchronous SVG class cascade. Preserve absence
    /// separately from an authored empty class.
    svg_authored_class: Option<Box<Option<String>>>,
}

impl PartialEq for AttrMap {
    fn eq(&self, other: &Self) -> bool {
        match (&self.entries, &other.entries) {
            (Some(left), Some(right)) if std::sync::Arc::ptr_eq(left, right) => true,
            _ => self.entries() == other.entries(),
        }
    }
}

impl Eq for AttrMap {}

impl std::fmt::Debug for AttrMap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("AttrMap").field("entries", &self.entries()).finish()
    }
}

impl AttrMap {
    pub(crate) fn enter_svg_class(&mut self, sampled: &str) {
        if self.get("class").is_some_and(|authored| authored == sampled) { return; }
        let previous = self.insert("class", sampled);
        let entries = std::sync::Arc::make_mut(self.entries.as_mut().unwrap());
        debug_assert!(entries.svg_authored_class.is_none());
        entries.svg_authored_class = Some(Box::new(previous));
    }

    pub(crate) fn leave_svg_class(&mut self) {
        let Some(entries) = self.entries.as_mut().filter(|entries| entries.svg_authored_class.is_some()) else { return; };
        let previous = std::sync::Arc::make_mut(entries).svg_authored_class.take().unwrap();
        if let Some(previous) = *previous {
            self.insert("class", previous);
        } else {
            self.remove("class");
        }
    }

    pub(crate) fn clone_authored(&self) -> Self {
        let mut authored = self.clone();
        authored.leave_svg_class();
        authored
    }

    pub(crate) fn authored_attribute(&self, name: &str) -> Option<&String> {
        if name == "class" && let Some(before) = self.entries.as_deref().and_then(|entries| entries.svg_authored_class.as_ref()) {
            return before.as_ref().as_ref();
        }
        self.get(name)
    }

    pub fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> &[(String, String)] {
        self.entries.as_deref().map_or(&[], |entries| entries.list.as_slice())
    }

    fn entries_mut(&mut self) -> &mut Vec<(String, String)> {
        let entries = std::sync::Arc::make_mut(self.entries.get_or_insert_with(Default::default));
        entries.class_atoms = Default::default();
        &mut entries.list
    }

    /// The `class` attribute's tokens as atoms, derived once per attribute list.
    pub(crate) fn class_atoms(&self) -> &[crate::css::atoms::Atom] {
        let Some(entries) = self.entries.as_deref() else { return &[] };
        entries.class_atoms.get_or_init(|| entries.list.iter().find(|(name, _)| name == "class")
            .map(|(_, value)| value.split_ascii_whitespace().map(crate::css::atoms::intern).collect())
            .unwrap_or_default())
    }

    #[inline]
    fn position(&self, key: &str) -> Option<usize> {
        self.entries().iter().position(|(k, _)| k == key)
    }

    pub fn get(&self, key: impl AsRef<str>) -> Option<&String> {
        self.position(key.as_ref()).map(|i| &self.entries()[i].1)
    }

    pub fn get_mut(&mut self, key: impl AsRef<str>) -> Option<&mut String> {
        match self.position(key.as_ref()) {
            Some(i) => Some(&mut self.entries_mut()[i].1),
            None => None,
        }
    }

    pub fn contains_key(&self, key: impl AsRef<str>) -> bool {
        self.position(key.as_ref()).is_some()
    }

    /// Set an attribute. A name already present keeps its POSITION and takes
    /// the new value; a new name is appended. Returns the previous value.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> Option<String> {
        let key = key.into();
        let value = value.into();
        match self.position(&key) {
            Some(i) => Some(std::mem::replace(&mut self.entries_mut()[i].1, value)),
            None => {
                self.entries_mut().push((key, value));
                None
            }
        }
    }

    pub fn remove(&mut self, key: impl AsRef<str>) -> Option<String> {
        self.position(key.as_ref())
            .map(|i| self.entries_mut().remove(i).1)
    }

    /// The `entry(k).or_default()` shape, which several call sites use to
    /// append to an accumulating attribute (`class`, `style`) in place.
    pub fn entry_or_default(&mut self, key: impl Into<String>) -> &mut String {
        let key = key.into();
        let i = match self.position(&key) {
            Some(i) => i,
            None => {
                self.entries_mut().push((key, String::new()));
                self.len() - 1
            }
        };
        &mut self.entries_mut()[i].1
    }

    /// The tokenizer's duplicate-attribute rule: FIRST occurrence wins, so a
    /// name already present keeps BOTH its position and its value.
    pub fn or_insert(&mut self, key: impl Into<String>, value: impl Into<String>) -> &mut String {
        let key = key.into();
        let i = match self.position(&key) {
            Some(i) => i,
            None => {
                self.entries_mut().push((key, value.into()));
                self.len() - 1
            }
        };
        &mut self.entries_mut()[i].1
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.entries().iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &String> {
        self.entries().iter().map(|(_, v)| v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.entries().iter().map(|(k, v)| (k, v))
    }

    /// Positional access — what `NamedNodeMap.item(index)` is defined on.
    pub fn nth(&self, index: usize) -> Option<(&String, &String)> {
        self.entries().get(index).map(|(k, v)| (k, v))
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }
    pub fn clear(&mut self) {
        self.entries = None;
    }

    pub fn retain(&mut self, mut f: impl FnMut(&str, &str) -> bool) {
        if !self.is_empty() { self.entries_mut().retain(|(k, v)| f(k, v)); }
    }
}

impl<'a> IntoIterator for &'a AttrMap {
    type Item = (&'a String, &'a String);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (String, String)>,
        fn(&'a (String, String)) -> (&'a String, &'a String),
    >;
    fn into_iter(self) -> Self::IntoIter {
        fn split<'b>(p: &'b (String, String)) -> (&'b String, &'b String) {
            (&p.0, &p.1)
        }
        self.entries()
            .iter()
            .map(split as fn(&'a (String, String)) -> (&'a String, &'a String))
    }
}

impl FromIterator<(String, String)> for AttrMap {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(iter: T) -> Self {
        let mut m = AttrMap::new();
        for (k, v) in iter {
            m.insert(k, v);
        }
        m
    }
}

impl<const N: usize> From<[(String, String); N]> for AttrMap {
    fn from(pairs: [(String, String); N]) -> Self {
        pairs.into_iter().collect()
    }
}

impl From<std::collections::HashMap<String, String>> for AttrMap {
    fn from(m: std::collections::HashMap<String, String>) -> Self {
        // Only reachable from callers that never had an order to lose.
        let mut v: Vec<(String, String)> = m.into_iter().collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        AttrMap { entries: (!v.is_empty()).then(|| std::sync::Arc::new(Entries { list: v, ..Default::default() })) }
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn attribute_snapshots_share_storage_and_mutations_detach() {
        let original: AttrMap = [("id".into(), "box".into()),
            ("class".into(), "old".into()), ("title".into(), "Label".into())].into();
        let mut copy = original.clone();
        assert!(std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), copy.entries.as_ref().unwrap()));
        assert_eq!(copy.insert("class", "new"), Some("old".into()));
        assert!(!std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), copy.entries.as_ref().unwrap()));
        copy.get_mut("title").unwrap().push('!');
        copy.entry_or_default("role").push_str("button");
        copy.or_insert("id", "ignored").push_str("-copy");
        assert_eq!(original.get("class").unwrap(), "old");
        assert_eq!(original.get("title").unwrap(), "Label");
        assert_eq!(original.get("id").unwrap(), "box");
        assert_eq!(copy.keys().map(String::as_str).collect::<Vec<_>>(), ["id", "class", "title", "role"]);
        assert_eq!(copy.get("id").unwrap(), "box-copy");
        let retained = copy.clone();
        copy.retain(|key, _| key != "title");
        assert!(retained.contains_key("title"));
        assert_eq!(copy.remove("class"), Some("new".into()));
        assert_eq!(retained.get("class").unwrap(), "new");
        copy.clear();
        assert!(copy.is_empty());
        assert_eq!(retained.len(), 4);
    }

    #[test]
    fn empty_attribute_storage_needs_no_allocation_and_keeps_value_equality() {
        let empty = AttrMap::new();
        assert!(empty.entries.is_none());
        assert!(empty.clone().entries.is_none());
        let mut allocated = AttrMap::new();
        allocated.insert("id", "box");
        allocated.remove("id");
        assert_eq!(empty, allocated);
        assert_eq!(format!("{empty:?}"), "AttrMap { entries: [] }");
        let mut shared = allocated.clone();
        shared.retain(|_, _| false);
        assert_eq!(empty, shared);
    }

    #[test]
    fn copy_on_write_attributes_preserve_first_position_and_tokenizer_first_value() {
        let mut attrs = AttrMap::new();
        attrs.or_insert("first", "one");
        attrs.or_insert("second", "two");
        let snapshot = attrs.clone();
        attrs.or_insert("first", "ignored");
        attrs.insert("first", "updated");
        attrs.insert("third", "three");
        assert_eq!(attrs.nth(0).map(|(key, value)| (key.as_str(), value.as_str())), Some(("first", "updated")));
        assert_eq!(snapshot.get("first").unwrap(), "one");
        assert_eq!((&attrs).into_iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["first", "second", "third"]);
    }
}

// ─── Attr ───────────────────────────────────────────────────────────────────

/// One attribute, as DOM §4.9.2 defines it.
///
/// The spec makes `Attr` a `Node`, and in a browser it is addressable in the
/// node tree. Here it is a value: attributes live in the owning element's
/// `AttrMap`, not in the arena, so an `Attr` carries a snapshot plus the
/// identity of the element it came from. Everything the interface actually
/// answers — `name`, `value`, `localName`, `prefix`, `namespaceURI`,
/// `ownerElement`, `nodeType`, `nodeName`, `specified` — is answerable from
/// that, and `setAttributeNode` puts one back.
///
/// The one thing this cannot do is give an `Attr` its own `NodeId` so it could
/// be passed to `appendChild`. Nothing in the DOM asks for that: an `Attr`'s
/// parent is always null and its children are always empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    /// The element this attribute is on, or `0` once it has been removed —
    /// `ownerElement` answers null for a detached attribute, which Chrome
    /// demonstrates on the value returned by `removeAttributeNode`.
    pub owner_element: u32,
    /// The namespace URI, or `None` for the null namespace. HTML attributes
    /// are always in the null namespace.
    pub namespace: Option<String>,
    /// The QUALIFIED name — `xlink:href`, not `href`. This is what `name` and
    /// `nodeName` answer.
    pub name: String,
    pub value: String,
}

impl Attr {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Attr {
            owner_element: 0,
            namespace: None,
            name: name.into(),
            value: value.into(),
        }
    }

    /// `Node.nodeType` — `ATTRIBUTE_NODE`.
    pub fn node_type(&self) -> u16 {
        2
    }

    /// `Node.nodeName` is the qualified name, same as `name`.
    pub fn node_name(&self) -> &str {
        &self.name
    }

    /// `Node.nodeValue` is the value, same as `value`.
    pub fn node_value(&self) -> &str {
        &self.value
    }

    /// The part before the colon, or `None` when there is no colon.
    pub fn prefix(&self) -> Option<&str> {
        self.name.split_once(':').map(|(p, _)| p)
    }

    /// The part after the colon, or the whole name when there is no colon.
    pub fn local_name(&self) -> &str {
        self.name
            .split_once(':')
            .map(|(_, l)| l)
            .unwrap_or(&self.name)
    }

    pub fn namespace_uri(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    pub fn owner_element(&self) -> Option<u32> {
        if self.owner_element == 0 {
            None
        } else {
            Some(self.owner_element)
        }
    }

    /// Always true. The spec keeps it "for historical reasons" and requires
    /// exactly this answer.
    pub fn specified(&self) -> bool {
        true
    }
}
