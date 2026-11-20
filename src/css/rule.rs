//! `CssRule`, `Declarations`, and the keyword value parsers.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// Copy-on-write storage for canonical preparation, not computed node values.
#[derive(Clone, Debug)]
pub struct SharedCssPreparation<T>(std::sync::Arc<T>);

impl<T: Default> Default for SharedCssPreparation<T> {
    fn default() -> Self { Self(std::sync::Arc::new(T::default())) }
}
impl<T> std::ops::Deref for SharedCssPreparation<T> {
    type Target = T;
    fn deref(&self) -> &T { &self.0 }
}
impl<T: Clone> std::ops::DerefMut for SharedCssPreparation<T> {
    fn deref_mut(&mut self) -> &mut T { std::sync::Arc::make_mut(&mut self.0) }
}
impl<T> From<T> for SharedCssPreparation<T> {
    fn from(value: T) -> Self { Self(std::sync::Arc::new(value)) }
}
impl<T> FromIterator<T> for SharedCssPreparation<Vec<T>> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}
impl<'a, T> IntoIterator for &'a SharedCssPreparation<T>
where &'a T: IntoIterator {
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter { (&**self).into_iter() }
}
impl<T: PartialEq> PartialEq for SharedCssPreparation<T> {
    fn eq(&self, other: &Self) -> bool { **self == **other }
}
impl<T> SharedCssPreparation<T> {
    pub(crate) fn shares_preparation(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn preparation_identity(&self) -> std::sync::Weak<T> {
        std::sync::Arc::downgrade(&self.0)
    }
    pub(crate) fn has_preparation_identity(&self, identity: &std::sync::Weak<T>) -> bool {
        std::sync::Weak::ptr_eq(identity, &std::sync::Arc::downgrade(&self.0))
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static DECLARATION_COMPILATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// ─── CSS Rule ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PseudoElement {
    None,      // regular rule
    Before,    // ::before
    After,     // ::after
    Selection, // ::selection
    Placeholder,
    Marker,   // ::marker
    Backdrop, // ::backdrop
    FileSelectorButton,
    DetailsContent,
    SpellingError,
    GrammarError,
    FirstLine,
    FirstLetter,
    /// `::highlight(name)`, by interned name (`cascade::highlight::intern`).
    Highlight(u32),
    /// A view transition pseudo-element (`css::view_transition`, packed).
    ViewTransition(u32),
    Ignored, // unknown vendor pseudo-elements and unsupported functional pseudos
}

/// The pseudo-element a `::details-content` rule styles on the slot box
/// (`::details-content::before`, css-pseudo-4 §11); one byte, so `CssRule`
/// keeps its size (it sits in the padding after `nested_marker`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DetailsContentPseudo {
    /// The rule styles the slot box itself.
    #[default]
    None,
    Before,
    After,
    FirstLetter,
    FirstLine,
}

impl Default for PseudoElement {
    fn default() -> Self {
        Self::None
    }
}

/// How far an AUTHOR rule outranks a UA rule.
///
/// CSS Cascade §6.1 orders NORMAL declarations UA < user < author, and origin
/// is checked before specificity — so author `* { padding: 0 }` (specificity 0)
/// beats UA `ul { padding-left: 40px }` (specificity 1). Origin is encoded by
/// adding this to every author rule's specificity, which keeps the whole
/// cascade a single sorted list. Real specificities are three digits per
/// component; nothing legitimate comes near 100 000.
///
/// For IMPORTANT declarations that order REVERSES (§6.3) — see
/// [`is_author_origin`], which the `!important` passes use to apply UA rules
/// LAST instead of first.
pub const AUTHOR_ORIGIN_BOOST: u32 = 100_000;

/// Was this matched rule's specificity boosted, i.e. does it come from an
/// author stylesheet rather than the UA sheet?
pub fn is_author_origin(specificity: u32) -> bool {
    specificity >= AUTHOR_ORIGIN_BOOST
}

/// One declaration block, **in source order**.
///
/// CSS Cascade §6.4.4 breaks a tie between two declarations of equal origin and
/// specificity by ORDER OF APPEARANCE — the later one wins. That is not a
/// nicety: `border: 5px solid; border-top: none` and `margin: 20px;
/// margin-top: 0` are ordinary CSS, and they only mean what they say if the
/// shorthand is applied before the longhand that follows it.
///
/// This was a `HashMap<String, String>`, so the block was applied in hash
/// order — and Rust's default hasher is seeded per PROCESS, so the order was
/// different on every run. The two blocks above each flipped a coin at startup:
/// `examples/html/subgrid.html` rendered 1978, 1979 or 1980 pixels tall
/// depending on whether `border-top: none` happened to be applied before or
/// after the `border` shorthand it was written to override.
///
/// A Vec keeps the order the parser saw, including fallback declarations whose
/// replacements may be invalid. Programmatic `insert` drops earlier entries for
/// the same property and appends, because a replaced property takes the
/// LATER position: in `border-top: dashed; border: 5px; border-top: none` the
/// winning `border-top` is the one after the shorthand.
#[derive(Clone, Debug, Default)]
pub struct Declarations {
    entries: Option<std::sync::Arc<Vec<(String, String)>>>,
}

impl PartialEq for Declarations {
    fn eq(&self, other: &Self) -> bool {
        match (&self.entries, &other.entries) {
            (None, None) => true,
            (Some(left), Some(right)) => std::sync::Arc::ptr_eq(left, right) || left == right,
            _ => false,
        }
    }
}

#[cfg(test)]
mod declaration_identity_tests {
    use super::*;

    #[test]
    fn declaration_identity_equality_preserves_cow_and_source_order() {
        let mut original = Declarations::new();
        original.append_source("border".into(), "5px solid".into());
        original.append_source("border-top".into(), "none".into());
        let mut changed = original.clone();
        assert!(std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), changed.entries.as_ref().unwrap()));
        assert_eq!(original, changed);
        changed.insert("border-top".into(), "dashed".into());
        assert_ne!(original, changed);
        assert_eq!(original.get("border-top").unwrap(), "none");
        changed.insert("border-top".into(), "none".into());
        assert!(!std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), changed.entries.as_ref().unwrap()));
        assert_eq!(original, changed);
        changed.entries_mut().swap(0, 1);
        assert_ne!(original, changed);
    }

    #[test]
    fn declaration_identity_equality_keeps_empty_storage_and_fallback_distinct() {
        let empty = Declarations::new();
        let mut allocated = Declarations::new();
        allocated.entries_mut();
        assert_ne!(empty, allocated);
        let mut first = Declarations::new();
        first.append_source("color".into(), "red".into());
        first.append_source("color".into(), "invalid(".into());
        let mut second = Declarations::new();
        second.append_source("color".into(), "red".into());
        second.append_source("color".into(), "invalid(".into());
        assert_eq!(first, second);
        second.entries_mut().remove(0);
        assert_ne!(first, second);
    }
}

/// The leaf longhands of `id` (itself when it has none).
fn leaf_longhands(id: properties::PropertyId, out: &mut Vec<properties::PropertyId>) {
    let longhands = property_defs::get(id).longhands;
    if longhands.is_empty() { out.push(id); return; }
    for &longhand in longhands { leaf_longhands(longhand, out); }
}

/// css-cascade-6 §7.4 helper for `Declarations::drop_shadowed_by_revert_rule`:
/// an earlier shorthand of which `reverting` (later `revert-rule`
/// declarations of the block) covers some but not all leaf longhands becomes
/// its expansion (the CSSOM expander, `dom::expand_shorthand_pairs`) minus
/// the reverted longhands, so those roll back to the earlier rules while the
/// others keep the shorthand's values (Chrome 155: `margin: 1px;
/// margin-left: revert-rule`, `border: 1px solid red; border-left-color:
/// revert-rule`). `None` when nothing or everything is covered, the value
/// needs substitution or is a CSS-wide keyword, or the expansion does not
/// cover every leaf longhand the shorthand sets.
fn split_partly_reverted_shorthand(name: &str, value: &str, reverting: &[properties::PropertyId])
    -> Option<Vec<(String, String)>> {
    if reverting.is_empty() || name.starts_with("--") { return None; }
    let id = properties::resolve(name);
    if id == properties::PropertyId::Unknown || property_defs::get(id).longhands.is_empty() { return None; }
    let mut leaves = Vec::new();
    leaf_longhands(id, &mut leaves);
    let mut reverted = Vec::new();
    for &shorthand in reverting { leaf_longhands(shorthand, &mut reverted); }
    let count = leaves.iter().filter(|leaf| reverted.contains(leaf)).count();
    if count == 0 || count == leaves.len() { return None; }
    if css_wide_keyword(value).is_some() || super::apply::value_needs_substitution(value) || value.contains('!') {
        return None;
    }
    let expanded = crate::dom::expand_shorthand_pairs(name, value)?;
    let mut expanded_leaves = Vec::new();
    for (longhand, _) in &expanded {
        let longhand = properties::resolve(longhand);
        if longhand == properties::PropertyId::Unknown { return None; }
        leaf_longhands(longhand, &mut expanded_leaves);
    }
    if !leaves.iter().all(|leaf| expanded_leaves.contains(leaf)) { return None; }
    Some(expanded.into_iter().filter(|(longhand, _)| {
        let mut own = Vec::new();
        leaf_longhands(properties::resolve(longhand), &mut own);
        !own.iter().all(|leaf| reverted.contains(leaf))
    }).collect())
}

impl Declarations {
    pub fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> &[(String, String)] {
        self.entries.as_deref().map_or(&[], Vec::as_slice)
    }

    fn entries_mut(&mut self) -> &mut Vec<(String, String)> {
        std::sync::Arc::make_mut(self.entries.get_or_insert_with(||
            std::sync::Arc::new(Vec::new())))
    }

    /// Rewrite values in place, keeping declaration order; whether any changed.
    pub(crate) fn rewrite_values(&mut self, mut rewrite: impl FnMut(&str, &str) -> Option<String>) -> bool {
        let changes = self.iter().enumerate()
            .filter_map(|(index, (prop, value))| rewrite(prop, value).map(|value| (index, value)))
            .collect::<Vec<_>>();
        if changes.is_empty() { return false; }
        let entries = self.entries_mut();
        for (index, value) in changes { entries[index].1 = value; }
        true
    }

    /// Drop the declarations `keep` rejects, keeping the others' order.
    pub(crate) fn retain_declarations(&mut self, mut keep: impl FnMut(&str, &str) -> bool) {
        if self.iter().all(|(prop, value)| keep(prop, value)) { return; }
        self.entries_mut().retain(|(prop, value)| keep(prop, value));
    }

    /// Set `prop`, moving it to the end of the block.
    pub fn insert(&mut self, prop: String, value: String) {
        let entries = self.entries_mut();
        entries.retain(|(k, _)| k != &prop);
        entries.push((prop, value));
    }

    /// css-cascade-6 §7.4: `revert-rule` rolls the whole block back for its
    /// property. A later value that can resolve to it (literally, or as a
    /// `var()`/`env()`/`attr()`/`if()` branch, all valid at parse time) makes
    /// every earlier same-name declaration dead, so drop those parse
    /// fallbacks; otherwise the applier, which treats `revert-rule` as
    /// absent, would leave `color: red` from `color: red; color: revert-rule`.
    pub(crate) fn drop_shadowed_by_revert_rule(&mut self) {
        let mentions = |value: &str| super::syntax::contains_identifier(value, &["revert-rule"]);
        if !self.iter().any(|(_, value)| mentions(value)) { return; }
        // A reverting shorthand (`all`, `margin`) also reverts its longhands.
        let covered = |reverting: &[properties::PropertyId], name: &str| {
            let id = properties::resolve(name);
            if id == properties::PropertyId::Unknown { return false; }
            let longhands = property_defs::get(id).longhands;
            reverting.iter().any(|&shorthand| shorthand == id
                || property_defs::get(shorthand).longhands.contains(&id)
                || !longhands.is_empty() && longhands.iter()
                    .all(|longhand| property_defs::get(shorthand).longhands.contains(longhand)))
        };
        let mut reverting: Vec<properties::PropertyId> = Vec::new();
        let mut reverting_custom: Vec<&str> = Vec::new();
        let mut dead = vec![false; self.entries().len()];
        // An earlier shorthand that a later reverting longhand covers only in
        // part (`margin: 1px; margin-left: revert-rule`) keeps its other
        // longhands: it is split into them where its grammar allows.
        let mut split: Vec<(usize, Vec<(String, String)>)> = Vec::new();
        for (index, (name, value)) in self.entries().iter().enumerate().rev() {
            if reverting_custom.contains(&name.as_str()) || covered(&reverting, name) {
                dead[index] = true;
            } else if mentions(value) {
                if name.starts_with("--") { reverting_custom.push(name); }
                else { reverting.push(properties::resolve(name)); }
            } else if let Some(longhands) = split_partly_reverted_shorthand(name, value, &reverting) {
                dead[index] = true;
                split.push((index, longhands));
            }
        }
        if !dead.contains(&true) { return; }
        let entries = std::mem::take(self.entries_mut());
        let out = self.entries_mut();
        for (index, entry) in entries.into_iter().enumerate() {
            if let Some(position) = split.iter().position(|(at, _)| *at == index) {
                out.extend(split.swap_remove(position).1);
            } else if !dead[index] { out.push(entry); }
        }
    }

    /// Source parsing retains fallback declarations until property validation
    /// during application. A malformed later value must not erase its fallback.
    pub(crate) fn append_source(&mut self, prop: String, value: String) {
        self.entries_mut().push((prop, value));
    }

    pub fn get(&self, prop: &str) -> Option<&String> {
        self.entries()
            .iter()
            .rev()
            .find(|(k, _)| k == prop)
            .map(|(_, v)| v)
    }

    pub fn contains_key(&self, prop: &str) -> bool {
        self.entries().iter().any(|(k, _)| k == prop)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (String, String)> {
        self.entries().iter()
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.entries().iter().map(|(k, _)| k)
    }
    pub fn values(&self) -> impl Iterator<Item = &String> {
        self.entries().iter().map(|(_, v)| v)
    }
    pub fn len(&self) -> usize {
        self.entries().len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    /// Retained COW storage is an exact ordered-source identity, not a hash.
    pub(crate) fn shares_source(&self, other: &Self) -> bool {
        match (&self.entries, &other.entries) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl<'a> IntoIterator for &'a Declarations {
    type Item = &'a (String, String);
    type IntoIter = std::slice::Iter<'a, (String, String)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries().iter()
    }
}

impl FromIterator<(String, String)> for Declarations {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(iter: T) -> Self {
        let mut d = Declarations::new();
        for (k, v) in iter {
            d.insert(k, v);
        }
        d
    }
}

#[cfg(test)]
mod declaration_storage_tests {
    use super::*;

    #[test]
    fn declaration_clones_share_storage_and_isolate_ordered_mutations() {
        let mut original = Declarations::new();
        original.append_source("color".into(), "red".into());
        original.append_source("color".into(), "invalid-color".into());
        original.append_source("padding".into(), "2px".into());
        let mut cloned = original.clone();
        assert!(std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), cloned.entries.as_ref().unwrap()));
        cloned.insert("color".into(), "blue".into());
        assert_eq!(cloned.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect::<Vec<_>>(),
            [("padding", "2px"), ("color", "blue")]);
        assert_eq!(original.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect::<Vec<_>>(),
            [("color", "red"), ("color", "invalid-color"), ("padding", "2px")]);
        assert!(!std::sync::Arc::ptr_eq(original.entries.as_ref().unwrap(), cloned.entries.as_ref().unwrap()));
        let mut fallback = original.clone();
        fallback.append_source("color".into(), "green".into());
        assert_eq!(fallback.len(), 4);
        assert_eq!(fallback.get("color").map(String::as_str), Some("green"));
        assert_eq!(original.get("color").map(String::as_str), Some("invalid-color"));
    }

    #[test]
    fn empty_declaration_clones_do_not_allocate_storage() {
        let empty = Declarations::new();
        for _ in 0..100 {
            let clone = empty.clone();
            assert!(clone.entries.is_none());
            assert!(clone.is_empty());
            assert_eq!(clone.iter().count(), 0);
            assert_eq!(clone, empty);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageRule {
    /// Serialized `<page-selector-list>` (CSSOM `selectorText`).
    pub selector: String,
    /// Validated selectors; empty for `@page { }`, which matches every page.
    pub selectors: Vec<super::page::PageSelector>,
    pub declarations: Declarations,
    pub important_declarations: Declarations,
    pub margin_rules: Vec<PageMarginRule>,
    /// The `@layer` the rule was declared in, empty when unlayered: layers
    /// order page rules as they order style rules (css-cascade-5 §6.4.4;
    /// WPT css-page `layers-002`..`-004`).
    pub layer: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageMarginRule {
    pub name: String,
    pub declarations: Declarations,
    pub important_declarations: Declarations,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CounterStyleRule {
    pub name: String,
    pub declarations: Declarations,
    pub important_declarations: Declarations,
    /// Catalogue-only algorithm; author rules retain their parsed CSS system.
    pub predefined_algorithm: Option<PredefinedCounterAlgorithm>,
    /// Validated descriptor; missing ranges inherit, while explicit auto does not.
    pub range: Option<CounterStyleRange>,
    pub symbols: Option<std::sync::Arc<[std::sync::Arc<CounterSymbol>]>>,
    pub additive_symbols: Option<std::sync::Arc<[(i64, std::sync::Arc<CounterSymbol>)]>>,
    pub negative: Option<CounterStyleNegative>,
    pub pad: Option<CounterStylePad>,
    pub prefix: Option<std::sync::Arc<CounterSymbol>>,
    pub suffix: Option<std::sync::Arc<CounterSymbol>>,
    pub media_condition: MediaConditions,
    pub layer: String,
    pub author_origin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PredefinedCounterAlgorithm {
    ChineseInformal,
    ChineseFormal,
    JapaneseInformal,
    JapaneseFormal,
    KoreanInformal,
    KoreanFormal,
    EthiopicNumeric,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CounterStyleRange {
    Auto,
    Bounds(std::sync::Arc<[(i32, i32)]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CounterStyleNegative {
    pub before: std::sync::Arc<CounterSymbol>,
    pub after: std::sync::Arc<CounterSymbol>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CounterStylePad {
    pub width: usize,
    pub symbol: std::sync::Arc<CounterSymbol>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CounterSymbol {
    Text(std::sync::Arc<str>),
    Image(std::sync::Arc<str>),
}

impl CounterSymbol {
    pub(crate) fn text(value: impl AsRef<str>) -> Self {
        Self::Text(std::sync::Arc::from(value.as_ref()))
    }

    pub(crate) fn as_text(&self) -> Option<&str> {
        match self { Self::Text(text) => Some(text), Self::Image(_) => None }
    }

    pub(crate) fn serialize(&self) -> String {
        let (value, image) = match self {
            Self::Text(text) => (text.as_ref(), false),
            Self::Image(url) => (url.as_ref(), true),
        };
        let quoted = format!("\"{}\"", crate::dom::computed_style::serialize_css_string(value));
        if image { format!("url({quoted})") } else { quoted }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CounterRepresentation(pub Vec<CounterSymbol>);

impl CounterRepresentation {
    pub(crate) fn text(value: impl AsRef<str>) -> Self {
        Self(vec![CounterSymbol::text(value)])
    }

    pub(crate) fn text_content(&self) -> String {
        self.0.iter().filter_map(CounterSymbol::as_text).collect()
    }

    pub(crate) fn has_images(&self) -> bool {
        self.0.iter().any(|part| matches!(part, CounterSymbol::Image(_)))
    }

    pub(crate) fn content_parts(&self) -> Vec<crate::types::GeneratedContentPart> {
        self.0.iter().map(|part| match part {
            CounterSymbol::Text(text) => crate::types::GeneratedContentPart::Text(text.to_string()),
            CounterSymbol::Image(url) => crate::types::GeneratedContentPart::CounterImage(url.to_string()),
        }).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeFrame {
    pub root: Option<CssSelector>,
    pub limit: Option<CssSelector>,
    /// A prelude-less `@scope`'s scoping root (css-cascade-6 §2.2.1): the
    /// parent element of the owning `<style>`, or the shadow host for a
    /// `<style>` directly in a shadow root. Recorded on the owner's copy of
    /// the sheet when it is appended (`Stylesheet::scope_implicit_roots`);
    /// `None` with no `root` scopes to any ancestor (no owner known).
    pub implicit_root: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct CssRule {
    pub selectors: Vec<CssSelector>,
    pub declarations: Declarations,
    pub important_declarations: Declarations,
    /// Pre-resolved declarations: (PropertyId, value_string).
    /// Populated during `compile_declarations()`. Used by the cascade for
    /// fast enum dispatch instead of string matching.
    pub compiled_decls: SharedCssPreparation<Vec<(properties::PropertyId, crate::types::CssValue)>>,
    /// Pre-resolved important declarations.
    pub compiled_important: SharedCssPreparation<Vec<(properties::PropertyId, crate::types::CssValue)>>,
    pub specificity: u32, // max of all selectors
    /// The `@layer` this rule was declared in — empty when unlayered.
    ///
    /// ⛔ Layers sort ABOVE specificity (CSS Cascade 5 §6.4.4) and unlayered
    /// normal declarations beat every layered one, so this cannot be folded
    /// into `specificity`.
    pub layer: String,
    /// Where `layer` sorts, resolved once when the stylesheet index is built.
    ///
    /// `u32::MAX` for unlayered, which is what makes an unlayered normal
    /// declaration beat every layered one. Kept on the rule so the cascade's
    /// sort is a field read rather than a name lookup per comparison.
    pub layer_rank: u32,
    pub media_condition: super::media_query::MediaConditions,
    pub container_condition: String, // non-empty if inside @container
    /// Headers nested inside `container_condition`, from outermost to innermost.
    pub nested_container_conditions: Vec<String>,
    pub container_name: String, // optional container name (empty = unnamed)
    pub scope_selector: Option<CssSelector>, // @scope root selector, when present
    pub scope_limit_selector: Option<CssSelector>, // @scope limit selector from `to (...)`
    pub scopes: Vec<ScopeFrame>, // Nested scope frames, from outermost to innermost
    pub original_selector: String, // verbatim selector text for roundtrip
    pub is_hover: bool,
    /// True if any declaration value contains `var(` — needs slow-path resolution.
    pub has_var_refs: bool,
    /// True if either declaration tier defines a custom property.
    pub has_custom_properties: bool,
    /// A declaration may resolve to `revert` or `revert-layer`.
    pub has_revert_value: bool,
    /// Container-query font-unit dependencies of the declarations, derived
    /// with `compiled_decls`.
    pub(crate) container_font_units: super::container::ContainerFontUnits,
    pub pseudo_element: PseudoElement,
    /// True for `::slotted(...)` rules from a shadow stylesheet.
    ///
    /// Slotted rules are not ordinary descendant selectors: they apply to the
    /// projected light-DOM element itself while leaving its descendants under
    /// the document cascade. The cascade handles that as a narrow overlay when
    /// it sees a projected slot clone.
    pub is_slotted: bool,
    /// Optional selector before `::slotted(...)`, matched against the `<slot>`
    /// element that receives the projection. Example:
    /// `slot[name=menu]::slotted(.item)`.
    pub slotted_slot_selector: Option<CssSelector>,
    /// The names of a `::part(...)` rule (css-shadow-parts-1); `selectors`
    /// then hold the host-side selector it matches against the host.
    pub part_names: Option<Box<[String]>>,
    /// Pseudo-classes after `::part(...)` the part element must match.
    pub part_state: Option<CssSelector>,
    /// A pseudo-element after `::part(...)` (`::part(label)::before`).
    pub part_pseudo: PseudoElement,
    /// `::before::marker` / `::after::marker` (css-pseudo-4 §4): the rule is
    /// bucketed with its `::before`/`::after` (`pseudo_element`) and styles
    /// that pseudo-element's own `::marker`.
    pub nested_marker: bool,
    /// `::details-content::before` / `::after` / `::first-letter` /
    /// `::first-line` (css-pseudo-4 §11): the rule is bucketed with its
    /// `::details-content` (`pseudo_element`) and styles that pseudo of the
    /// slot box; `None` for a rule on the slot box itself.
    pub details_content_pseudo: DetailsContentPseudo,
    /// The selector list this rule came from: the rules of `a, b { … }`
    /// share a non-zero id and form one CSSOM `CSSStyleRule`; 0 for a rule
    /// with a lone selector.
    pub selector_list: SelectorListId,
    /// A rule inside `@starting-style` (css-transitions-2 §4): it takes no
    /// part in the normal cascade (the selector index skips it) and only
    /// contributes to an element's starting style, the before-change style
    /// of its first style update after being inserted or re-rendered.
    pub starting_style: bool,
}

/// A per-parse id shared by the rules of one selector list (0 = none). It is
/// CSSOM bookkeeping, not cascade payload, so it prints as a constant and
/// never makes two parses of the same sheet differ in `Debug` output.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SelectorListId(pub u32);

impl std::fmt::Debug for SelectorListId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("SelectorListId") }
}

impl Default for CssRule {
    fn default() -> Self {
        Self {
            layer: String::new(),
            layer_rank: u32::MAX,
            selectors: Vec::new(),
            declarations: Declarations::new(),
            important_declarations: Declarations::new(),
            compiled_decls: Default::default(),
            compiled_important: Default::default(),
            specificity: 0,
            media_condition: super::media_query::MediaConditions::default(),
            container_condition: String::new(),
            nested_container_conditions: Vec::new(),
            container_name: String::new(),
            scope_selector: None,
            scope_limit_selector: None,
            scopes: Vec::new(),
            original_selector: String::new(),
            is_hover: false,
            has_var_refs: false,
            has_custom_properties: false,
            has_revert_value: false,
            container_font_units: Default::default(),
            pseudo_element: PseudoElement::None,
            is_slotted: false,
            slotted_slot_selector: None,
            part_names: None,
            part_state: None,
            part_pseudo: PseudoElement::None,
            nested_marker: false,
            details_content_pseudo: DetailsContentPseudo::None,
            selector_list: SelectorListId(0),
            starting_style: false,
        }
    }
}

impl CssRule {
    /// Pre-compile declarations from HashMap<String,String> into Vec<(PropertyId, CssValue)>.
    /// Called during rebuild_index(); values stay raw only when typed parsing
    /// needs element context or shorthand expansion.
    /// Lengths, colors, and numbers are parsed once here instead of on every cascade.
    pub fn compile_declarations(&mut self) {
        #[cfg(test)]
        DECLARATION_COMPILATIONS.with(|count| count.set(count.get() + 1));
        self.compiled_decls = Default::default();
        for (prop, val) in &self.declarations {
            let id = properties::resolve(prop);
            if id == properties::PropertyId::Unknown {
                continue;
            }
            self.compiled_decls.push((id, pre_parse_value(id, val)));
        }
        self.compiled_important = Default::default();
        for (prop, val) in &self.important_declarations {
            let id = properties::resolve(prop);
            if id == properties::PropertyId::Unknown {
                continue;
            }
            self.compiled_important.push((id, pre_parse_value(id, val)));
        }
        self.has_var_refs = self
            .declarations
            .values()
            .any(|v| super::apply::contains_var_function(v))
            || self
                .important_declarations
                .values()
                .any(|v| super::apply::contains_var_function(v));
        self.has_custom_properties = self.declarations.keys().any(|p| p.starts_with("--"))
            || self
                .important_declarations
                .keys()
                .any(|p| p.starts_with("--"));
        self.has_revert_value = self
            .declarations
            .values()
            .chain(self.important_declarations.values())
            .any(|value| super::apply::value_mentions_revert(value));
        self.container_font_units = super::container::ContainerFontUnits::of(self);
    }
}

/// Recognize one CSS-wide identifier without rewriting declaration source.
pub(crate) fn css_wide_keyword(value: &str) -> Option<&'static str> {
    let value = value.trim();
    if value.len() < 5 || !matches!(value.as_bytes().first(),
        Some(b'i' | b'I' | b'u' | b'U' | b'r' | b'R' | b'\\' | b'/')) {
        return None;
    }
    let name = super::syntax::keyword_token(value)?;
    ["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule"].into_iter()
        .find(|keyword| name.eq_ignore_ascii_case(keyword))
}

/// Try to pre-parse a CSS value into a typed CssValue at stylesheet compilation time.
/// Falls back to CssValue::Raw for values that can't be pre-parsed (var(), complex shorthands, etc.)
pub(crate) fn pre_parse_value(id: properties::PropertyId, val: &str) -> crate::types::CssValue {
    use crate::types::CssValue;
    use properties::PropertyId::*;
    let v = css_wide_keyword(val).unwrap_or_else(|| val.trim());

    // These functions depend on custom properties or the element's used color
    // scheme, neither of which is known while compiling the stylesheet.
    // `content`'s untyped `attr()` resolves at box generation (`Content`).
    if super::apply::value_needs_substitution(v)
        && !(id == Content && super::arbitrary_substitution::legacy_content_attr_only(v))
        || super::value_parse::color_value_needs_context(id, v)
    {
        return CssValue::Raw(val.to_string());
    }
    // A typed fast path must not admit what the checked grammar rejects
    // (`column-gap: -1px`); the raw path then drops the declaration.
    if super::apply::grammar_gated(id) && css_wide_keyword(v).is_none()
        && !super::supports::declaration_grammar(id, v)
    {
        return CssValue::Raw(val.to_string());
    }

    if super::fill_stroke::is_property(id) && css_wide_keyword(v).is_none() {
        return super::fill_stroke::prepare(id, v).map(CssValue::PreparedPaint)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if super::box_alignment::is_property(id) && css_wide_keyword(v).is_none() {
        return super::box_alignment::parse(id, v).map(CssValue::BoxAlignment)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == TextDecoration && css_wide_keyword(v).is_none() {
        return super::value_parse::parse_text_decoration(v)
            .map(|value| CssValue::TextDecoration(std::sync::Arc::new(value)))
            .unwrap_or_else(|| CssValue::Raw(val.to_owned()));
    }
    if id == TextDecorationLine && css_wide_keyword(v).is_none() {
        return super::value_parse::parse_decoration_line(v).map(CssValue::TextDecorationLine)
            .unwrap_or_else(|| CssValue::Raw(val.to_owned()));
    }
    if id == TextDecorationStyle && css_wide_keyword(v).is_none() {
        return super::value_parse::parse_decoration_style(v).map(CssValue::TextDecorationStyle)
            .unwrap_or_else(|| CssValue::Raw(val.to_owned()));
    }
    if id == TextDecorationThickness && css_wide_keyword(v).is_none() {
        if super::syntax::keyword_eq(v, "from-font") { return CssValue::TextDecorationThicknessFromFont; }
        return super::value_parse::parse_decoration_thickness(v).map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_owned()));
    }
    if matches!(id, Grid | GridTemplate | GridTemplateAreas) && css_wide_keyword(v).is_none() {
        return CssValue::PreparedGridTemplate(super::grid_parse::prepare_grid_template(id, v));
    }
    if super::grid_parse::placement_indices(id).is_some() && css_wide_keyword(v).is_none() {
        return super::grid_parse::prepare_grid_placement(id, v).map(CssValue::PreparedGridPlacement)
            .unwrap_or_else(|| CssValue::Raw(val.to_owned()));
    }
    if id == Background {
        #[cfg(not(test))]
        let prepare = true;
        #[cfg(test)]
        let prepare = !super::value_parse::solid_background_probe::typed_disabled();
        if prepare {
            let tokens = super::syntax::split_component_tokens(v);
            if let [token] = tokens.as_slice() {
                if let Some(color) = try_parse_color(token) {
                    return CssValue::Color(color);
                }
            }
        }
    }
    // These keyword shorthands retain every owned component in typed values.
    if !matches!(id, WordWrap | WhiteSpace | TextWrap)
        && !property_defs::get(id).longhands.is_empty() {
        return CssValue::Raw(val.to_string());
    }

    // Global keywords
    if v.eq_ignore_ascii_case("inherit") {
        return CssValue::Inherit;
    }
    // `unset` inherits inherited properties and initializes the others.
    if v.eq_ignore_ascii_case("unset") {
        return CssValue::Unset;
    }
    if v.eq_ignore_ascii_case("initial") {
        return CssValue::Initial;
    }
    if v.eq_ignore_ascii_case("revert") {
        return CssValue::Revert;
    }
    if v.eq_ignore_ascii_case("revert-layer") {
        return CssValue::RevertLayer;
    }
    if v.eq_ignore_ascii_case("revert-rule") {
        return CssValue::RevertRule;
    }

    if id == FontSize {
        #[cfg(test)]
        if super::value_parse::font_size_probe::typed_disabled() {
            return CssValue::Raw(val.to_string());
        }
        // Absolute keywords stay raw: `apply_font_size` records their
        // `medium` multiple for the bare-monospace default size.
        if super::syntax::keyword_token(v).is_some_and(|keyword| !matches!(
            keyword.to_ascii_lowercase().as_str(), "smaller" | "larger"))
        {
            return CssValue::Raw(val.to_string());
        }
        return super::value_parse::parse_font_size_checked(v)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }

    if super::fill_stroke::is_property(id) { return CssValue::Raw(val.to_string()); }
    if id == PaintOrder {
        return super::paint_order::parse(v).map(CssValue::PaintOrder)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == Content {
        return super::content_value_for_source(v).map(CssValue::Content)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == TransformOrigin {
        return super::transform_parse::parse_transform_origin_checked(v)
            .map(|origin| CssValue::TransformOrigin(std::sync::Arc::new(origin)))
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == BorderSpacing {
        return super::value_parse::parse_border_spacing(v)
            .map(|pair| CssValue::LengthPair(std::sync::Arc::new(pair)))
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if matches!(id, PerspectiveOrigin | ObjectPosition) {
        return super::property_defs::parse_object_position_pair(v)
            .map(|(x, y)| CssValue::LengthPair(std::sync::Arc::new([x, y])))
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if super::value_parse::border_width_limit(id).is_some() || matches!(id, OutlineWidth | ColumnRuleWidth | RowRuleWidth) {
        return super::value_parse::parse_border_width(v)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == OutlineOffset {
        return super::value_parse::parse_outline_offset(v)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == StrokeDasharray {
        return super::svg_stroke::parse_dasharray(v)
            .map(CssValue::LengthList).unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == StrokeDashoffset {
        return super::svg_stroke::parse_distance(v, false)
            .map(CssValue::Length).unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == TextUnderlineOffset {
        return super::value_parse::parse_box_length(v, super::value_parse::BoxLengthGrammar::Offset)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == FlexBasis {
        return super::value_parse::parse_flex_basis(v)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if super::value_parse::is_sizing_property(id) {
        return super::value_parse::parse_sizing_length(id, v)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == BoxShadow {
        return super::shadow::parse_box_shadows(v)
            .map(|values| CssValue::Shadows(values.into()))
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if id == TextShadow {
        return super::shadow::parse_text_shadows(v)
            .map(|values| CssValue::Shadows(values.into()))
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }
    if super::value_parse::is_radius_property(id) {
        if let Some(length) =
            super::value_parse::parse_box_length(v, super::value_parse::BoxLengthGrammar::Padding)
        {
            return CssValue::Length(length);
        }
        // Keep elliptical pairs together; application validates the whole value.
        return CssValue::Raw(val.to_string());
    }
    if let Some(grammar) = super::value_parse::box_length_grammar(id) {
        return super::value_parse::parse_box_component(id, v, grammar)
            .map(CssValue::Length)
            .unwrap_or_else(|| CssValue::Raw(val.to_string()));
    }

    // Try to parse based on property type
    match id {
        // ── Length properties ──
        Width
        | Height
        | MinWidth
        | MinHeight
        | MaxWidth
        | MaxHeight
        | MarginTop
        | MarginRight
        | MarginBottom
        | MarginLeft
        | PaddingTop
        | PaddingRight
        | PaddingBottom
        | PaddingLeft
        | BorderTopWidth
        | BorderRightWidth
        | BorderBottomWidth
        | BorderLeftWidth
        | Top
        | Right
        | Bottom
        | Left
        | LetterSpacing
        | WordSpacing
        | TextIndent
        | Gap
        | RowGap
        | ColumnGap
        | TextDecorationThickness
        | InlineSize
        | BlockSize
        | BorderTopLeftRadius
        | BorderTopRightRadius
        | BorderBottomLeftRadius
        | BorderBottomRightRadius
        | InsetBlockStart
        | InsetBlockEnd
        | InsetInlineStart
        | InsetInlineEnd => {
            if let Some(l) = try_parse_length(v) {
                return CssValue::Length(l);
            }
        }

        // ⛔ `line-height` is NOT a plain length. A unitless number is a
        // MULTIPLE of the font size and `normal` is its own value (CSS 2.1
        // §10.8.1), so reading it as a length made `line-height: 1.375` mean
        // 1.375 PIXELS — and only on this path, which left the two value paths
        // disagreeing about the same declaration.
        LineHeight => {
            if let Some(l) = super::value_parse::parse_line_height_checked(v) {
                return CssValue::Length(l);
            }
        }

        // ── Color properties ──
        // Rule colors with modern syntax keep their precise CSSOM components.
        ColumnRuleColor if !super::value_parse::color_is_legacy(v) => {}
        Color | BackgroundColor | BorderTopColor | BorderRightColor | BorderBottomColor
        | BorderLeftColor | OutlineColor | CaretColor | Fill | Stroke | FloodColor | StopColor | LightingColor
        | BorderBlockStartColor | BorderBlockEndColor | BorderInlineStartColor
        | BorderInlineEndColor | TextDecorationColor | ColumnRuleColor | AccentColor => {
            if let Some(c) = try_parse_color(v) {
                return CssValue::Color(c);
            }
        }

        // ── Number properties ──
        Opacity => {
            if let Some(value) = super::calc::parse_opacity_value(v) {
                return value;
            }
        }
        FloodOpacity | StopOpacity => {
            if let Some(n) = super::calc::parse_alpha_value(v) { return CssValue::Number(n); }
        }
        FlexGrow | FlexShrink => {
            if let Some(n) = super::calc::parse_nonnegative_number(v) {
                return CssValue::Number(n);
            }
        }
        FontStretch => {
            if let Some(width) = super::font::parse_font_width(v) {
                return CssValue::Number(width);
            }
        }

        // ── Integer properties ──
        ZIndex | Order => {
            if let Some(value) = super::calc::parse_layout_integer_value(v) {
                return value;
            }
        }

        // ── Keyword properties ──
        Display => {
            if let Some(d) = parse_display_keyword(v) {
                return CssValue::Display(d);
            }
        }
        Position => {
            if let Some(p) = parse_position_keyword(v) {
                return CssValue::Position(p);
            }
        }
        Float => {
            if let Some(f) = parse_float_keyword(v) {
                return CssValue::Float(f);
            }
        }
        Clear => {
            if let Some(c) = parse_clear_keyword(v) {
                return CssValue::Clear(c);
            }
        }
        BoxSizing => {
            if let Some(b) = parse_box_sizing_keyword(v) {
                return CssValue::BoxSizing(b);
            }
        }
        OverflowX | OverflowY => {
            if let Some(o) = parse_overflow_keyword(v) {
                return CssValue::Overflow(o);
            }
        }
        Visibility => match v {
            "visible" => return CssValue::Visible(true),
            "hidden" => return CssValue::Visible(false),
            // `collapse` stays raw so the table-track flag is kept.
            _ => {}
        },
        TextAlign => {
            if let Some(a) = parse_text_align_keyword(v) {
                return CssValue::TextAlign(a);
            }
        }
        TextTransform => match v {
            "none" => return CssValue::TextTransform(crate::types::TextTransform::None),
            "uppercase" => return CssValue::TextTransform(crate::types::TextTransform::Uppercase),
            "lowercase" => return CssValue::TextTransform(crate::types::TextTransform::Lowercase),
            "capitalize" => {
                return CssValue::TextTransform(crate::types::TextTransform::Capitalize);
            }
            "full-width" => return CssValue::TextTransform(crate::types::TextTransform::FullWidth),
            "full-size-kana" => {
                return CssValue::TextTransform(crate::types::TextTransform::FullSizeKana);
            }
            "math-auto" => return CssValue::TextTransform(crate::types::TextTransform::MathAuto),
            _ => {}
        },
        WhiteSpace => {
            if let Some(w) = parse_white_space_keyword(v) {
                return CssValue::WhiteSpace(w);
            }
        }
        WhiteSpaceCollapse => {
            if let Some(value) = parse_white_space_collapse(v) {
                return CssValue::WhiteSpaceCollapse(value);
            }
        }
        TextWrapMode => {
            if let Some(value) = parse_text_wrap_mode(v) {
                return CssValue::TextWrapMode(value);
            }
        }
        TextWrapStyle => {
            if let Some(value) = parse_text_wrap_style(v) {
                return CssValue::TextWrapStyle(value);
            }
        }
        TextWrap => {
            if let Some((mode, style)) = parse_text_wrap(v) {
                return CssValue::TextWrap(mode, style);
            }
        }
        FontWeight => {
            if let Some(w) = parse_font_weight_keyword(v) {
                return CssValue::FontWeight(w);
            }
        }
        FontStyle => {
            // An oblique angle takes the string path, which stores it.
            if let Some((style, None)) = super::font_face::parse_font_style(v) {
                return CssValue::FontStyle(style);
            }
        }
        FlexDirection => match v {
            "row" => return CssValue::FlexDirection(crate::types::FlexDirection::Row),
            "row-reverse" => {
                return CssValue::FlexDirection(crate::types::FlexDirection::RowReverse);
            }
            "column" => return CssValue::FlexDirection(crate::types::FlexDirection::Column),
            "column-reverse" => {
                return CssValue::FlexDirection(crate::types::FlexDirection::ColumnReverse);
            }
            _ => {}
        },
        FlexWrap => {
            if let Some(wrap) = crate::types::FlexWrap::parse(v) {
                return CssValue::FlexWrap(wrap);
            }
        }
        AlignItems => {
            if let Some(a) = parse_align_items_keyword(v) {
                return CssValue::AlignItems(a);
            }
        }
        JustifyContent => {
            if let Some(j) = parse_justify_content_keyword(v) {
                return CssValue::JustifyContent(j);
            }
        }
        BorderTopStyle | BorderRightStyle | BorderBottomStyle | BorderLeftStyle => {
            if let Some(bs) = parse_border_style_value(v) {
                return CssValue::BorderStyle(bs);
            }
        }
        VerticalAlign => {
            if let Some(va) = super::value_parse::parse_vertical_align_checked(v) {
                return CssValue::VerticalAlign(va);
            }
        }
        CaptionSide => {
            if let Some(side) = value_parse::parse_caption_side_checked(v) {
                return CssValue::CaptionSide(side);
            }
        }
        WordBreak => {
            if let Some(value) = value_parse::parse_word_break(v) {
                return CssValue::WordBreak(value);
            }
        }
        OverflowWrap | WordWrap => {
            if let Some(value) = value_parse::parse_overflow_wrap(v) {
                return CssValue::OverflowWrap(value);
            }
        }
        Hyphens => {
            if let Some(value) = value_parse::parse_hyphens(v) {
                return CssValue::Hyphens(value);
            }
        }

        _ => {}
    }

    // Fallback: keep as raw string
    CssValue::Raw(val.to_string())
}

// ── Keyword parsers for pre_parse_value ──────────────────────────────────────

fn parse_display_keyword(v: &str) -> Option<crate::types::Display> {
    // The `-webkit-box` keywords also set `BoxGroup::webkit_box`, so they
    // take the raw applier.
    if super::display_value::is_webkit_box_keyword(v) { return None; }
    super::display_value::parse_display(v)
}

fn parse_position_keyword(v: &str) -> Option<crate::types::Position> {
    use crate::types::Position::*;
    Some(match v {
        "static" => Static,
        "relative" => Relative,
        "absolute" => Absolute,
        "fixed" => Fixed,
        "sticky" => Sticky,
        _ => return Option::None,
    })
}

fn parse_float_keyword(v: &str) -> Option<crate::types::Float> {
    use crate::types::Float::*;
    Some(match v {
        "none" => None,
        "left" => Left,
        "right" => Right,
        "inline-start" => InlineStart,
        "inline-end" => InlineEnd,
        _ => return Option::None,
    })
}

fn parse_clear_keyword(v: &str) -> Option<crate::types::Clear> {
    use crate::types::Clear::*;
    Some(match v {
        "none" => None,
        "left" => Left,
        "right" => Right,
        "both" => Both,
        "inline-start" => InlineStart,
        "inline-end" => InlineEnd,
        _ => return Option::None,
    })
}

fn parse_box_sizing_keyword(v: &str) -> Option<crate::types::BoxSizing> {
    Some(match v {
        "content-box" => crate::types::BoxSizing::ContentBox,
        "border-box" => crate::types::BoxSizing::BorderBox,
        _ => return None,
    })
}

fn parse_overflow_keyword(v: &str) -> Option<crate::types::Overflow> {
    use crate::types::Overflow::*;
    Some(match v {
        "visible" => Visible,
        "hidden" => Hidden,
        "clip" => Clip,
        "scroll" => Scroll,
        "auto" => Auto,
        _ => return Option::None,
    })
}

fn parse_text_align_keyword(v: &str) -> Option<crate::types::TextAlign> {
    use crate::types::TextAlign::*;
    Some(match v {
        "left" => Left,
        "right" => Right,
        "center" => Center,
        "justify" => Justify,
        "start" => Start,
        "end" => End,
        _ => return Option::None,
    })
}

pub(crate) fn parse_white_space_keyword(v: &str) -> Option<crate::types::WhiteSpace> {
    let mut legacy = None;
    let mut collapse = None;
    let mut wrap_mode = None;
    let count = visit_whitespace_keywords(v, |keyword| {
        if keyword.eq_ignore_ascii_case("normal") {
            legacy = Some(WhiteSpace::Normal);
        } else if keyword.eq_ignore_ascii_case("pre") {
            legacy = Some(WhiteSpace::Pre);
        } else if keyword.eq_ignore_ascii_case("pre-wrap") {
            legacy = Some(WhiteSpace::PreWrap);
        } else if keyword.eq_ignore_ascii_case("pre-line") {
            legacy = Some(WhiteSpace::PreLine);
        } else if let Some(value) = collapse_keyword(keyword) {
            if collapse.replace(value).is_some() { return None; }
        } else if let Some(value) = wrap_mode_keyword(keyword) {
            if wrap_mode.replace(value).is_some() { return None; }
        } else {
            return None;
        }
        Some(())
    })?;
    if let Some(value) = legacy {
        return (count == 1).then_some(value);
    }
    Some(WhiteSpace {
        collapse: collapse.unwrap_or_default(),
        wrap_mode: wrap_mode.unwrap_or_default(),
    })
}

// CSS Text 4's supported keyword grammars share CSS Syntax tokenization.
// Do not split on whitespace: a hex escape can consume its following space.
fn visit_whitespace_keywords(v: &str, mut visit: impl FnMut(&str) -> Option<()>) -> Option<usize> {
    let source = super::syntax::preprocess_input(v);
    let mut rest = source.as_ref();
    let mut count = 0;
    loop {
        rest = &rest[super::syntax::trivia_prefix(rest).0..];
        if rest.is_empty() { break; }
        if count == 2 { return None; }
        let (keyword, consumed, function) = super::syntax::name_token(rest)?;
        if function { return None; }
        visit(keyword.as_ref())?;
        count += 1;
        rest = &rest[consumed..];
    }
    (count != 0).then_some(count)
}

fn collapse_keyword(v: &str) -> Option<WhiteSpaceCollapse> {
    if v.eq_ignore_ascii_case("collapse") { Some(WhiteSpaceCollapse::Collapse) }
    else if v.eq_ignore_ascii_case("preserve") { Some(WhiteSpaceCollapse::Preserve) }
    else if v.eq_ignore_ascii_case("preserve-breaks") { Some(WhiteSpaceCollapse::PreserveBreaks) }
    else if v.eq_ignore_ascii_case("preserve-spaces") { Some(WhiteSpaceCollapse::PreserveSpaces) }
    else if v.eq_ignore_ascii_case("break-spaces") { Some(WhiteSpaceCollapse::BreakSpaces) }
    else { None }
}

fn wrap_mode_keyword(v: &str) -> Option<TextWrapMode> {
    if v.eq_ignore_ascii_case("wrap") { Some(TextWrapMode::Wrap) }
    else if v.eq_ignore_ascii_case("nowrap") { Some(TextWrapMode::Nowrap) }
    else { None }
}

fn wrap_style_keyword(v: &str) -> Option<TextWrapStyle> {
    if v.eq_ignore_ascii_case("auto") { Some(TextWrapStyle::Auto) }
    else if v.eq_ignore_ascii_case("balance") { Some(TextWrapStyle::Balance) }
    else if v.eq_ignore_ascii_case("stable") { Some(TextWrapStyle::Stable) }
    else if v.eq_ignore_ascii_case("pretty") { Some(TextWrapStyle::Pretty) }
    else { None }
}

fn parse_single_whitespace_keyword<T>(v: &str, parse: fn(&str) -> Option<T>) -> Option<T> {
    let mut value = None;
    let count = visit_whitespace_keywords(v, |keyword| {
        value = Some(parse(keyword)?);
        Some(())
    })?;
    if count != 1 { return None; }
    value
}

pub(crate) fn parse_white_space_collapse(v: &str) -> Option<WhiteSpaceCollapse> {
    parse_single_whitespace_keyword(v, collapse_keyword)
}

pub(crate) fn parse_text_wrap_mode(v: &str) -> Option<TextWrapMode> {
    parse_single_whitespace_keyword(v, wrap_mode_keyword)
}

pub(crate) fn parse_text_wrap_style(v: &str) -> Option<TextWrapStyle> {
    parse_single_whitespace_keyword(v, wrap_style_keyword)
}

pub(crate) fn parse_text_wrap(v: &str) -> Option<(TextWrapMode, TextWrapStyle)> {
    let mut mode = None;
    let mut style = None;
    visit_whitespace_keywords(v, |keyword| {
        if let Some(value) = wrap_mode_keyword(keyword) {
            if mode.replace(value).is_some() { return None; }
        } else if let Some(value) = wrap_style_keyword(keyword) {
            if style.replace(value).is_some() { return None; }
        } else {
            return None;
        }
        Some(())
    })?;
    Some((mode.unwrap_or_default(), style.unwrap_or_default()))
}

#[cfg(test)]
mod whitespace_parser_tests {
    use super::*;

    #[test]
    fn ordinary_whitespace_keywords_reuse_source_slices() {
        for (source, expected) in [
            ("nowrap", &["nowrap"][..]),
            ("\tNoWrAp /* comment */ BaLaNcE\n", &["NoWrAp", "BaLaNcE"][..]),
            ("PRESERVE/**/WRAP", &["PRESERVE", "WRAP"][..]),
            ("preserve-spaces", &["preserve-spaces"][..]),
            ("PrEsErVe-SpAcEs/**/NoWrAp", &["PrEsErVe-SpAcEs", "NoWrAp"][..]),
        ] {
            assert!(matches!(super::super::syntax::preprocess_input(source), std::borrow::Cow::Borrowed(_)));
            let mut index = 0;
            let count = visit_whitespace_keywords(source, |keyword| {
                assert_eq!(keyword, expected[index]);
                let offset = source.find(expected[index]).unwrap();
                assert_eq!(keyword.as_ptr(), source[offset..].as_ptr());
                index += 1;
                Some(())
            });
            assert_eq!(count, Some(expected.len()));
            assert_eq!(index, expected.len());
        }
    }

    #[test]
    fn whitespace_keyword_visitor_preserves_checked_grammar() {
        assert_eq!(parse_white_space_keyword("PRESERVE\r\nNOWRAP"), Some(WhiteSpace::Pre));
        assert_eq!(parse_white_space_keyword(r"pre\73 erve/**/NO\57 RAP"), Some(WhiteSpace::Pre));
        assert_eq!(parse_text_wrap(r"BaLaNcE/**/no\77 rap"), Some((TextWrapMode::Nowrap, TextWrapStyle::Balance)));
        assert_eq!(parse_text_wrap_mode("/* before */ NoWrAp /* after */"), Some(TextWrapMode::Nowrap));
        assert_eq!(parse_white_space_collapse("PrEsErVe-BrEaKs"), Some(WhiteSpaceCollapse::PreserveBreaks));
        assert_eq!(parse_white_space_collapse(r"pre\73 erve-spaces"), Some(WhiteSpaceCollapse::PreserveSpaces));
        for (value, wrap_mode) in [
            ("preserve-spaces", TextWrapMode::Wrap),
            ("PrEsErVe-SpAcEs/**/WRAP", TextWrapMode::Wrap),
            ("wrap preserve-spaces", TextWrapMode::Wrap),
            (r"pre\73 erve-spaces/**/NO\57 RAP", TextWrapMode::Nowrap),
            ("nowrap preserve-spaces", TextWrapMode::Nowrap),
        ] {
            assert_eq!(parse_white_space_keyword(value), Some(WhiteSpace {
                collapse: WhiteSpaceCollapse::PreserveSpaces, wrap_mode,
            }), "{value}");
        }
        assert_eq!(parse_text_wrap_style("PrEtTy"), Some(TextWrapStyle::Pretty));
        for value in ["", "pre wrap", "normal preserve", "wrap pre-line", "collapse preserve", "nowrap wrap", "discard", "trim", "avoid-short-last-line", "preserve nowrap collapse", "preserve-spaces preserve", "preserve-spaces preserve-spaces", "pre preserve-spaces", "preserve-spaces nowrap wrap", "preserve-spaces trim", "preserve-spaces()"] {
            assert_eq!(parse_white_space_keyword(value), None, "{value}");
        }
        for value in ["", "wrap nowrap", "auto balance", "nowrap balance pretty", "avoid-short-last-line", "wrap()"] {
            assert_eq!(parse_text_wrap(value), None, "{value}");
        }
        assert_eq!(parse_text_wrap_mode("wrap nowrap"), None);
        assert_eq!(parse_text_wrap_style("auto auto"), None);
        assert_eq!(parse_white_space_collapse("collapse collapse"), None);
        for value in ["discard", "trim", "avoid-short-last-line", "preserve-spaces nowrap", "preserve-spaces preserve-spaces"] {
            assert_eq!(parse_white_space_collapse(value), None, "{value}");
        }
    }
}

fn parse_font_weight_keyword(v: &str) -> Option<crate::types::FontWeight> {
    super::font::parse_absolute_font_weight(v)
}

fn parse_align_items_keyword(v: &str) -> Option<crate::types::AlignItems> {
    use crate::types::AlignItems::*;
    Some(match v {
        "stretch" => Stretch,
        "flex-start" | "start" => FlexStart,
        "flex-end" | "end" => FlexEnd,
        "center" => Center,
        "baseline" => Baseline,
        _ => return Option::None,
    })
}

fn parse_justify_content_keyword(v: &str) -> Option<crate::types::JustifyContent> {
    use crate::types::JustifyContent::*;
    Some(match v {
        "normal" => Normal,
        "flex-start" | "start" => FlexStart,
        "flex-end" | "end" => FlexEnd,
        "center" => Center,
        "space-between" => SpaceBetween,
        "space-around" => SpaceAround,
        "space-evenly" => SpaceEvenly,
        _ => return Option::None,
    })
}

fn parse_border_style_value(v: &str) -> Option<crate::types::BorderStyleValue> {
    use crate::types::BorderStyleValue as BSV;
    Some(match super::value_parse::try_parse_border_style(v)? {
        BorderStyle::None => BSV::None,
        BorderStyle::Hidden => BSV::Hidden,
        BorderStyle::Solid => BSV::Solid,
        BorderStyle::Dashed => BSV::Dashed,
        BorderStyle::Dotted => BSV::Dotted,
        BorderStyle::Double => BSV::Double,
        BorderStyle::Groove => BSV::Groove,
        BorderStyle::Ridge => BSV::Ridge,
        BorderStyle::Inset => BSV::Inset,
        BorderStyle::Outset => BSV::Outset,
    })
}

/// Try to parse a CSS length value. Returns None for values that aren't pure lengths.
fn try_parse_length(v: &str) -> Option<crate::types::CssLength> {
    if v.trim() == "none" {
        return Some(crate::types::CssLength::None);
    }
    super::value_parse::parse_length_checked(v)
}

/// Try to parse a CSS color value. Returns None for values that aren't colors.
fn try_parse_color(v: &str) -> Option<crate::types::Color> {
    parse_color(v)
}
