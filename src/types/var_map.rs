//! Custom-property scopes with structural sharing.
//!
//! An element's scope is usually its parent's scope plus a few declarations.
//! `VarMap` clones in O(1) and records later writes in a delta layer over the
//! shared parent, so a page with thousands of design tokens does not copy them
//! into every element that declares a variable. Small scopes and deep chains
//! are flattened into one layer to keep lookups short.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Scopes at or below this size copy on write instead of layering.
const FLATTEN_LEN: usize = 32;
/// Longest parent chain a lookup walks before the scope is flattened.
const MAX_DEPTH: u8 = 6;

/// Entries one layer holds; `None` hides a parent entry.
type LocalEntries = HashMap<String, Option<String>, crate::layout::fast_hash::FastBuildHasher>;

#[derive(Default)]
struct Layer {
    parent: Option<Arc<Layer>>,
    local: LocalEntries,
    /// Visible entries in this layer and its parents.
    len: usize,
    depth: u8,
    /// `StoredValueFact`s over this layer's and its parents' stored values,
    /// cleared whenever the layer is written.
    facts: [std::sync::OnceLock<bool>; STORED_VALUE_FACTS],
    /// Names whose entry in this layer's `local` is attr()-tainted
    /// (css-values-5 §7.7.1): the value came from `attr()`, directly or
    /// through `var()`/`if()`. Empty, and allocation-free, on pages without
    /// such values.
    tainted: TaintedNames,
    /// This layer or a parent records a tainted entry (shadowed ones
    /// included), so `VarMap::has_taint` is O(1).
    any_tainted: bool,
}

type TaintedNames = HashSet<String, crate::layout::fast_hash::FastBuildHasher>;

/// A question about the values a scope stores, shadowed ones included, whose
/// answer each layer keeps once computed. Each fact names one fixed test.
#[derive(Clone, Copy)]
pub enum StoredValueFact {
    /// A value mentions a rollback keyword (`value_mentions_revert`).
    MentionsRevert,
    /// A value holds a function or string a pseudo-element scope key does not
    /// cover (`!pseudo_scope_functions_supported`).
    RefusesPseudoScope,
    /// A value names `sibling-index()`/`sibling-count()`
    /// (`arbitrary_substitution::contains_tree_counting`).
    MentionsTreeCounting,
}

const STORED_VALUE_FACTS: usize = 3;

impl Layer {
    fn fact(&self, fact: StoredValueFact, test: fn(&str) -> bool) -> bool {
        *self.facts[fact as usize].get_or_init(|| self.local.values().flatten().any(|value| test(value))
            || self.parent.as_ref().is_some_and(|parent| parent.fact(fact, test)))
    }

    fn get(&self, key: &str) -> Option<&String> {
        let mut layer = self;
        loop {
            if let Some(value) = layer.local.get(key) { return value.as_ref(); }
            layer = layer.parent.as_deref()?;
        }
    }

    fn flattened(&self) -> Layer {
        let mut local = LocalEntries::with_capacity_and_hasher(self.len, Default::default());
        let mut tainted = TaintedNames::default();
        let mut layer = Some(self);
        while let Some(current) = layer {
            for (key, value) in &current.local {
                if !local.contains_key(key) {
                    if value.is_some() && current.tainted.contains(key) { tainted.insert(key.clone()); }
                    local.insert(key.clone(), value.clone());
                }
            }
            layer = current.parent.as_deref();
        }
        local.retain(|_, value| value.is_some());
        Layer { parent: None, len: local.len(), local, depth: 0, facts: Default::default(),
            any_tainted: !tainted.is_empty(), tainted }
    }

    fn tainted(&self, key: &str) -> bool {
        let mut layer = self;
        loop {
            if layer.local.contains_key(key) { return layer.tainted.contains(key); }
            let Some(parent) = layer.parent.as_deref() else { return false };
            layer = parent;
        }
    }
}

#[derive(Clone, Default)]
pub struct VarMap {
    top: Arc<Layer>,
}

impl VarMap {
    pub fn new() -> Self { Self::default() }

    pub fn len(&self) -> usize { self.top.len }

    pub fn is_empty(&self) -> bool { self.top.len == 0 }

    pub fn get<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> Option<&String> {
        self.top.get(key.as_ref())
    }

    pub fn contains_key<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> bool {
        self.get(key).is_some()
    }

    /// Whether both maps are the same scope, not merely equal ones.
    pub fn ptr_eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.top, &other.top) }

    /// The scope's address. It names the scope only while a clone of the map
    /// is held: a freed address can be reused.
    pub(crate) fn identity(&self) -> usize { Arc::as_ptr(&self.top) as usize }

    fn writable(&mut self) -> &mut Layer {
        if Arc::get_mut(&mut self.top).is_none() {
            let shared = self.top.clone();
            self.top = Arc::new(if shared.len <= FLATTEN_LEN || shared.depth >= MAX_DEPTH {
                shared.flattened()
            } else {
                Layer { len: shared.len, depth: shared.depth + 1, any_tainted: shared.any_tainted, parent: Some(shared),
                    local: LocalEntries::default(), facts: Default::default(), tainted: TaintedNames::default() }
            });
        }
        let layer = Arc::get_mut(&mut self.top).expect("a fresh or unique layer");
        layer.facts = Default::default();
        layer
    }

    pub fn insert(&mut self, key: String, value: String) -> Option<String> {
        self.insert_with_taint(key, value, false)
    }

    /// `insert`, recording whether the value is attr()-tainted
    /// (css-values-5 §7.7.1).
    pub fn insert_with_taint(&mut self, key: String, value: String, tainted: bool) -> Option<String> {
        let layer = self.writable();
        if tainted {
            layer.tainted.insert(key.clone());
            layer.any_tainted = true;
        } else if !layer.tainted.is_empty() { layer.tainted.remove(&key); }
        let inherited = match layer.local.get(&key) {
            Some(_) => None,
            None => layer.parent.as_ref().and_then(|parent| parent.get(&key)).cloned(),
        };
        let previous = match layer.local.insert(key, Some(value)) {
            Some(local) => local,
            None => inherited,
        };
        if previous.is_none() { layer.len += 1; }
        previous
    }

    pub fn remove<Q: AsRef<str> + ?Sized>(&mut self, key: &Q) -> Option<String> {
        let key = key.as_ref();
        let previous = self.get(key).cloned()?;
        let layer = self.writable();
        if !layer.tainted.is_empty() { layer.tainted.remove(key); }
        if layer.parent.is_some() { layer.local.insert(key.to_string(), None); }
        else { layer.local.remove(key); }
        layer.len -= 1;
        Some(previous)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        let mut seen = HashSet::<_, crate::layout::fast_hash::FastBuildHasher>::default();
        let flat = self.top.parent.is_none();
        let mut layers = Vec::new();
        let mut layer = Some(self.top.as_ref());
        while let Some(current) = layer {
            layers.push(current);
            layer = current.parent.as_deref();
        }
        layers.into_iter().flat_map(|layer| layer.local.iter()).filter_map(move |(key, value)| {
            if !flat && !seen.insert(key.as_str()) { return None; }
            value.as_ref().map(|value| (key, value))
        })
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> { self.iter().map(|(key, _)| key) }

    pub fn values(&self) -> impl Iterator<Item = &String> { self.iter().map(|(_, value)| value) }

    /// Whether any value stored in the scope's layers, shadowed ones included,
    /// satisfies `test`. A `false` holds for the visible values as well, and
    /// takes no deduplication.
    pub fn any_stored_value(&self, test: impl Fn(&str) -> bool) -> bool {
        let mut layer = Some(self.top.as_ref());
        while let Some(current) = layer {
            if current.local.values().flatten().any(|value| test(value)) { return true; }
            layer = current.parent.as_deref();
        }
        false
    }

    /// `any_stored_value(test)` for one fixed `fact`, kept by each layer: a
    /// scope shares its parents' layers, so their values are tested once.
    /// `test` must be the test the fact names.
    pub fn stored_value_fact(&self, fact: StoredValueFact, test: fn(&str) -> bool) -> bool {
        self.top.fact(fact, test)
    }

    pub fn clear(&mut self) { self.top = Arc::default(); }

    /// Whether `key`'s value is attr()-tainted (css-values-5 §7.7.1).
    pub fn is_tainted(&self, key: &str) -> bool { self.has_taint() && self.top.tainted(key) }

    /// Whether any layer records a tainted entry (shadowed ones included):
    /// `false` lets substitution skip the taint checks.
    pub fn has_taint(&self) -> bool { self.top.any_tainted }

    /// Entries held; scopes share storage, so this is not an allocation size.
    pub fn capacity(&self) -> usize { self.top.len }

    pub fn to_hash_map(&self) -> HashMap<String, String> {
        self.iter().map(|(key, value)| (key.clone(), value.clone())).collect()
    }
}

impl PartialEq for VarMap {
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) { return true; }
        if self.len() != other.len() { return false; }
        // A key every aligned layer pair agrees on resolves alike in both.
        let resolves_alike = |key: &str| self.get(key) == other.get(key);
        let values_agree = chain_agrees(&self.top, &other.top, &resolves_alike)
            .unwrap_or_else(|| self.iter().all(|(key, value)| other.get(key) == Some(value)));
        // Taint is part of the value (a tainted URL is invalid).
        values_agree && (!self.has_taint() && !other.has_taint()
            || self.keys().all(|key| self.is_tainted(key) == other.is_tainted(key)))
    }
}

/// Recently compared pairs of large layers and the keys their chains disagree
/// on (`None`: unaligned). Holding both layers keeps their addresses unique.
type ChainDiff = (Arc<Layer>, Arc<Layer>, Option<Arc<[String]>>);

thread_local! {
    static CHAIN_DIFFS: std::cell::RefCell<Vec<ChainDiff>> = const { std::cell::RefCell::new(Vec::new()) };
}

const CACHED_CHAIN_DIFFS: usize = 4;

/// Whether every key that some aligned pair of layers from `a` and `b` (up to
/// their first shared layer) disagrees on resolves alike; `None` when the
/// chains have different shapes. A restyle under a replaced token layer
/// compares that same large pair for every element, so the keys of a large
/// pair's chains are diffed once per thread.
fn chain_agrees(mut a: &Arc<Layer>, mut b: &Arc<Layer>, resolves_alike: &dyn Fn(&str) -> bool) -> Option<bool> {
    loop {
        if Arc::ptr_eq(a, b) { return Some(true); }
        if a.depth != b.depth { return None; }
        if a.local.len() + b.local.len() > 2 * FLATTEN_LEN {
            let known = CHAIN_DIFFS.with(|diffs| diffs.borrow().iter()
                .find(|(x, y, _)| Arc::ptr_eq(x, a) && Arc::ptr_eq(y, b))
                .map(|(_, _, diff)| diff.clone()));
            let diff = known.unwrap_or_else(|| {
                let diff = chain_disagreement_keys(a, b).map(Arc::<[String]>::from);
                CHAIN_DIFFS.with(|diffs| {
                    let mut diffs = diffs.borrow_mut();
                    if diffs.len() == CACHED_CHAIN_DIFFS { diffs.remove(0); }
                    diffs.push((a.clone(), b.clone(), diff.clone()));
                });
                diff
            });
            return diff.map(|keys| keys.iter().all(|key| resolves_alike(key)));
        }
        // Keys only `b` holds exist exactly when `a`'s pass finds fewer than
        // all of `b`'s keys.
        let mut shared = 0;
        for (key, value) in &a.local {
            let theirs = b.local.get(key);
            shared += usize::from(theirs.is_some());
            if theirs != Some(value) && !resolves_alike(key) { return Some(false); }
        }
        if shared < b.local.len()
            && !b.local.keys().filter(|key| !a.local.contains_key(*key)).all(|key| resolves_alike(key))
        {
            return Some(false);
        }
        match (&a.parent, &b.parent) {
            (Some(x), Some(y)) => (a, b) = (x, y),
            (None, None) => return Some(true),
            _ => return None,
        }
    }
}

/// Keys either layer holds that the other does not hold with the same entry.
fn layer_disagreements<'a>(a: &'a Layer, b: &'a Layer) -> impl Iterator<Item = &'a str> {
    a.local.iter().filter(|(key, value)| b.local.get(*key) != Some(*value)).map(|(key, _)| key.as_str())
        .chain(b.local.keys().filter(|key| !a.local.contains_key(*key)).map(String::as_str))
}

/// Every key some aligned pair of layers disagrees on, or `None` when the
/// chains have different shapes.
fn chain_disagreement_keys(mut a: &Arc<Layer>, mut b: &Arc<Layer>) -> Option<Vec<String>> {
    let mut keys = Vec::new();
    loop {
        if Arc::ptr_eq(a, b) { return Some(keys); }
        if a.depth != b.depth { return None; }
        keys.extend(layer_disagreements(a, b).map(str::to_string));
        match (&a.parent, &b.parent) {
            (Some(x), Some(y)) => (a, b) = (x, y),
            (None, None) => return Some(keys),
            _ => return None,
        }
    }
}

impl Eq for VarMap {}

impl std::fmt::Debug for VarMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl From<HashMap<String, String>> for VarMap {
    fn from(map: HashMap<String, String>) -> Self {
        let len = map.len();
        let local = map.into_iter().map(|(key, value)| (key, Some(value))).collect();
        Self { top: Arc::new(Layer { parent: None, local, len, depth: 0, facts: Default::default(),
            tainted: TaintedNames::default(), any_tainted: false }) }
    }
}

impl<const N: usize> From<[(String, String); N]> for VarMap {
    fn from(entries: [(String, String); N]) -> Self { entries.into_iter().collect() }
}

impl FromIterator<(String, String)> for VarMap {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<HashMap<_, _>>())
    }
}

impl Extend<(String, String)> for VarMap {
    fn extend<I: IntoIterator<Item = (String, String)>>(&mut self, iter: I) {
        for (key, value) in iter { self.insert(key, value); }
    }
}

impl std::ops::Index<&str> for VarMap {
    type Output = String;
    fn index(&self, key: &str) -> &String { self.get(key).expect("custom property present") }
}

impl IntoIterator for VarMap {
    type Item = (String, String);
    type IntoIter = std::vec::IntoIter<(String, String)>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter().map(|(key, value)| (key.clone(), value.clone())).collect::<Vec<_>>().into_iter()
    }
}

impl<'a> IntoIterator for &'a VarMap {
    type Item = (&'a String, &'a String);
    type IntoIter = Box<dyn Iterator<Item = (&'a String, &'a String)> + 'a>;
    fn into_iter(self) -> Self::IntoIter { Box::new(self.iter()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(count: usize) -> VarMap {
        (0..count).map(|index| (format!("--t{index}"), format!("{index}px"))).collect()
    }

    #[test]
    fn a_child_scope_shares_its_parent_and_reads_like_a_flat_map() {
        let parent = tokens(1000);
        let mut child = parent.clone();
        assert!(child.ptr_eq(&parent));
        assert_eq!(child.insert("--t5".into(), "override".into()), Some("5px".into()));
        assert_eq!(child.insert("--new".into(), "1".into()), None);
        assert_eq!(child.remove("--t7"), Some("7px".into()));
        assert!(Arc::ptr_eq(child.top.parent.as_ref().unwrap(), &parent.top), "delta layer over the shared parent");
        assert_eq!(child.top.local.len(), 3);
        assert_eq!(child.len(), 1000);
        assert_eq!(child.get("--t5").map(String::as_str), Some("override"));
        assert_eq!(child.get("--t7"), None);
        assert_eq!(parent.get("--t5").map(String::as_str), Some("5px"));
        let mut expected = parent.to_hash_map();
        expected.insert("--t5".into(), "override".into());
        expected.insert("--new".into(), "1".into());
        expected.remove("--t7");
        assert_eq!(child.to_hash_map(), expected);
        assert_eq!(child.iter().count(), expected.len());
        assert_eq!(child, VarMap::from(expected));
        assert_ne!(child, parent);
    }

    #[test]
    fn small_scopes_copy_and_deep_chains_flatten() {
        let small = tokens(4);
        let mut copy = small.clone();
        copy.insert("--x".into(), "1".into());
        assert!(copy.top.parent.is_none());
        let mut scope = tokens(100);
        for depth in 0..20 {
            let mut child = scope.clone();
            child.insert(format!("--d{depth}"), depth.to_string());
            assert!(child.top.depth <= MAX_DEPTH);
            scope = child;
        }
        assert_eq!(scope.len(), 120);
        assert_eq!(scope.get("--d0").map(String::as_str), Some("0"));
        assert_eq!(scope.get("--t99").map(String::as_str), Some("99px"));
    }

    #[test]
    fn sibling_deltas_compare_by_content() {
        let parent = tokens(100);
        let (mut a, mut b, mut c) = (parent.clone(), parent.clone(), parent.clone());
        for scope in [&mut a, &mut b] { scope.insert("--t1".into(), "x".into()); scope.remove("--t2"); }
        c.insert("--t1".into(), "y".into());
        c.remove("--t2");
        assert_eq!(a, b);
        assert_ne!(a, c);
        let flat = VarMap::from(a.to_hash_map());
        assert_eq!(a, flat);
        assert_eq!(flat, a);
    }

    #[test]
    fn replaced_token_layers_compare_by_the_keys_they_change() {
        // Scopes over two different large token layers, as after a media flip
        // replaces `:root`'s tokens.
        let old_root = tokens(200);
        let mut new_root = old_root.clone();
        new_root.insert("--t3".into(), "changed".into());
        let new_root = VarMap::from(new_root.to_hash_map());
        let mut same_root = VarMap::from(old_root.to_hash_map());
        same_root.insert("--t0".into(), "0px".into());
        let scope = |root: &VarMap, local: &[(&str, &str)]| {
            let mut scope = root.clone();
            scope.insert("--pad".into(), "x".into());
            let mut child = scope.clone();
            for (key, value) in local { child.insert((*key).into(), (*value).into()); }
            child
        };
        for _ in 0..2 {
            assert_ne!(scope(&old_root, &[("--a", "1")]), scope(&new_root, &[("--a", "1")]));
            assert_eq!(scope(&old_root, &[("--t3", "s")]), scope(&new_root, &[("--t3", "s")]),
                "a child that shadows the changed token is equal");
            assert_eq!(scope(&old_root, &[("--a", "1")]), scope(&same_root, &[("--a", "1")]));
            assert_ne!(scope(&old_root, &[("--a", "1")]), scope(&same_root, &[("--b", "1")]));
            let mut removed = scope(&same_root, &[("--a", "1")]);
            removed.remove("--t9");
            removed.insert("--t9".into(), "elsewhere".into());
            assert_ne!(scope(&old_root, &[("--a", "1")]), removed);
        }
    }

    #[test]
    fn removing_and_reinserting_keeps_the_count() {
        let parent = tokens(64);
        let mut child = parent.clone();
        child.remove("--t1");
        child.remove("--t1");
        assert_eq!(child.len(), 63);
        child.insert("--t1".into(), "again".into());
        assert_eq!(child.len(), 64);
        assert_eq!(child.get("--t1").map(String::as_str), Some("again"));
    }

    #[test]
    fn stored_value_facts_follow_writes_and_parents() {
        let fact = StoredValueFact::MentionsRevert;
        let test: fn(&str) -> bool = |value| value == "revert";
        let mut parent = tokens(64);
        assert!(!parent.stored_value_fact(fact, test));
        // A unique layer keeps its answer only until it is written.
        parent.insert("--t2".into(), "revert".into());
        assert!(parent.stored_value_fact(fact, test));
        let mut child = parent.clone();
        child.insert("--t2".into(), "plain".into());
        assert!(child.stored_value_fact(fact, test), "a shadowed parent value still counts");
        let mut clean = tokens(64);
        assert!(!clean.stored_value_fact(fact, test));
        let mut grandchild = clean.clone();
        grandchild.insert("--own".into(), "1".into());
        assert!(!grandchild.stored_value_fact(fact, test));
        grandchild.insert("--own".into(), "revert".into());
        assert!(grandchild.stored_value_fact(fact, test));
        clean.remove("--t3");
        assert!(!clean.stored_value_fact(fact, test));
    }
}
