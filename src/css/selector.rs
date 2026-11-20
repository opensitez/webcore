//! Selectors: parsing them into parts, and matching them against a node.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Rule & Selector ─────────────────────────────────────────────────────

#[path = "namespace.rs"]
pub(crate) mod namespace;
pub use namespace::NamespaceConstraint;

/// A class selector's name and its interned atom.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClassName {
    name: String,
    atom: super::atoms::Atom,
}

impl ClassName {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        let atom = super::atoms::intern(&name);
        Self { name, atom }
    }

    pub(crate) fn atom(&self) -> super::atoms::Atom {
        self.atom
    }
}

impl From<String> for ClassName {
    fn from(name: String) -> Self { Self::new(name) }
}

impl From<&str> for ClassName {
    fn from(name: &str) -> Self { Self::new(name) }
}

impl std::ops::Deref for ClassName {
    type Target = String;
    fn deref(&self) -> &String { &self.name }
}

impl PartialEq<str> for ClassName {
    fn eq(&self, other: &str) -> bool { self.name == other }
}

impl PartialEq<&str> for ClassName {
    fn eq(&self, other: &&str) -> bool { self.name == *other }
}

impl std::fmt::Display for ClassName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum SelectorPart {
    Tag(String),
    /// Namespace of the element represented by this compound; zero specificity.
    Namespace(NamespaceConstraint),
    Id(String),
    Class(ClassName),
    Universal,
    PseudoClass(String),
    /// Parsed An+B, evaluated without tokenizing during selector matching.
    Nth {
        a: i64,
        b: i64,
        from_end: bool,
        of_type: bool,
    },
    /// Filtered child positions retain the compiled selector list.
    NthFiltered {
        a: i64,
        b: i64,
        from_end: bool,
        selectors: Vec<CssSelector>,
    },
    PseudoElement(String),
    /// `[name]`, `[name=value]`, and the rest, with Selectors §6.3's optional
    /// case-sensitivity flag.
    ///
    /// `case_sensitive` is what the SELECTOR asked for, not what HTML defaults
    /// to: `None` means the author wrote no flag and the document's own rule
    /// applies, `Some(false)` is an explicit `i`, `Some(true)` an explicit `s`.
    /// The distinction matters because HTML makes a set of attribute VALUES
    /// case-insensitive on its own (`type`, `dir`, `align`, …) — the UA
    /// stylesheet spells those `[type=hidden i]`, and without the flag the
    /// parser folded the ` i` into the value and the rule matched nothing.
    Attribute {
        namespace: NamespaceConstraint,
        name: String,
        op: AttrOp,
        value: String,
        case_sensitive: Option<bool>,
    },
    Combinator(Combinator),
    /// :not(selector)
    Not(Box<CssSelector>),
    /// :is(selector-list)
    Is(Vec<CssSelector>),
    /// :where(selector-list)  — same as Is but zero specificity
    Where(Vec<CssSelector>),
    /// :has(selector) — matches if any descendant matches
    Has(Vec<CssSelector>),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum AttrOp {
    Exists,
    Eq,
    Contains,
    StartsWith,
    EndsWith,
    Includes,
    DashMatch,
}

/// Is `name` a pseudo-class this engine RECOGNISES? Functional forms arrive
/// spelled `nth-child(2n+1)`, so the name is taken up to the `(`.
///
/// Recognising is not the same as matching. `:valid` is on this list and always
/// answers false, because constraint validation is not built yet — that is a
/// missing FEATURE. `:bogus` is not on the list, which makes the selector
/// INVALID, and an invalid selector takes its whole rule down with it
/// (Selectors §3.1). The two have to be told apart before the matcher can stop
/// failing open, or `input:invalid { border: red }` would drop every border it
/// was meant to draw.
///
/// A vendor-prefixed name is treated as recognised-but-never-matching rather
/// than invalid: `:-webkit-autofill` is a real pseudo-class in the engine whose
/// User-Agent string we send, and dropping the author's rule outright is the
/// more damaging of the two wrong answers.
pub fn is_known_pseudo_class(name: &str) -> bool {
    let base = name.split('(').next().unwrap_or(name);
    if base == "active-view-transition" {
        return name == base;
    }
    if base.starts_with('-') {
        return true;
    }
    matches!(
        base,
        // Selectors §6 — structural
        "root" | "empty" | "scope"
        | "first-child" | "last-child" | "only-child"
        | "first-of-type" | "last-of-type" | "only-of-type"
        | "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type"
        | "nth-col" | "nth-last-col"
        // Selectors §4/§5 — logical and linguistic. `not`/`is`/`where`/`has`
        // become their own SelectorPart and never reach here; they are listed
        // so a bare `:is` without an argument list is still recognised.
        | "not" | "is" | "where" | "has" | "matches" | "any"
        | "dir" | "lang"
        // Selectors §7 — location
        | "any-link" | "link" | "visited" | "local-link" | "target" | "target-within"
        // Selectors §8 — user action
        | "hover" | "active" | "focus" | "focus-visible" | "focus-within"
        // Selectors §9/§10 — time-dimensional and resource state
        | "current" | "past" | "future"
        | "playing" | "paused" | "seeking" | "buffering" | "stalled"
        | "muted" | "volume-locked"
        // HTML §4.16.3 and CSS-UI §3 — input state
        | "enabled" | "disabled" | "read-only" | "read-write"
        | "placeholder-shown" | "default" | "checked" | "indeterminate" | "blank"
        | "valid" | "invalid" | "in-range" | "out-of-range"
        | "required" | "optional" | "user-valid" | "user-invalid" | "autofill"
        // HTML §4.16.3 — display state
        | "fullscreen" | "modal" | "picture-in-picture" | "popover-open"
        | "open" | "closed" | "heading"
        // Shadow tree
        | "host" | "host-context" | "defined" | "state" | "slotted" | "has-slotted"
    )
}

/// Recognition alone is not sufficient for a truthful selector() query.
/// Keep recognized-but-inert selectors valid in ordinary unforgiving lists.
/// `:buffering`, `:stalled` and `:volume-locked` are supported: they match
/// per HTML §4.16.3, and this UA's synchronous media runtime never stalls a
/// fetch or locks the volume, so their false answers are the right ones.
pub(super) fn pseudo_class_has_matching_support(name: &str) -> bool {
    is_known_pseudo_class(name) && !name.starts_with('-') && !matches!(name,
        "matches" | "any" | "current" | "past" | "future" | "heading"
        | "picture-in-picture")
}

#[cfg(test)]
mod conditional_selector_follow_up_tests {
    use super::*;

    #[test]
    fn conditional_selector_follow_up_namespace_matching_and_specificity() {
        let doc = crate::parse_html("<p id=sample class=sample title=ok>Text</p>");
        let id = doc.get_element_by_id("sample").unwrap();
        let node = doc.find_webcore(id).unwrap();
        for source in ["*|p", "*|*[|title]", "*|p[|title=ok]"] {
            let selector = super::super::parser::parse_selector(source);
            assert!(selector.valid, "{source}");
            assert!(selector.matches_box(node), "{source}");
        }
        for source in ["|p", "* |p"] {
            let selector = super::super::parser::parse_selector(source);
            assert!(selector.valid && !selector.matches_box(node), "{source}: HTML p has a namespace");
        }
        for (source, specificity) in [
            ("*|p", 1), ("*|*", 0), ("[|title]", 10),
            (".sample:not(.missing,#missing)", 110),
            (".sample:not(:where(#missing),.missing)", 20),
            (":where(*|p,#missing)", 0),
        ] {
            let selector = super::super::parser::parse_selector(source);
            assert!(selector.valid, "{source}");
            assert_eq!(selector.specificity(), specificity, "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_shadow_function_specificity() {
        for (source, specificity) in [
            (":host", 10), (":host(.active)", 20), (":host(#host)", 110),
            (":host(:where(#host))", 10), (":host-context(:is(.active,#host))", 110),
            ("slot::slotted(.active)", 12), ("#primary::slotted(.active)", 111),
            ("::slotted(:where(#assigned))", 1), ("::slotted(:is(.active,#assigned))", 101),
        ] {
            let selector = super::super::parser::parse_selector(source);
            assert!(selector.valid, "{source}");
            assert_eq!(selector.specificity(), specificity, "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_escaped_type_is_not_universal() {
        let node = WebCore::new("p");
        let literal = super::super::parser::parse_selector(r"\2a");
        assert_eq!(literal.parts.as_slice(), &[SelectorPart::Tag("*".into())]);
        assert!(literal.valid);
        assert!(!literal.matches_box(&node));
        let universal = super::super::parser::parse_selector("*");
        assert_eq!(universal.parts.as_slice(), &[SelectorPart::Universal]);
        assert!(universal.matches_box(&node));
        for (source, specificity) in [
            (r"\2a", 1), (r"*|\2a", 1), (r":is(\2a, *)", 1),
            (r":not(\2a)", 1), (r":has(\2a)", 1),
            (r":where(\2a, *)", 0), (r":is(:where(\2a), *)", 0), ("*", 0),
        ] {
            let selector = super::super::parser::parse_selector(source);
            assert!(selector.valid, "{source}");
            assert_eq!(selector.specificity(), specificity, "{source}");
            assert!(super::super::parser::supports_condition_matches(
                &format!("selector({source})")), "{source}");
        }
        assert!(super::super::parser::parse_selector(r":is(\2a, *)").matches_box(&node));
        assert!(super::super::parser::parse_selector(r":not(\2a)").matches_box(&node));
        assert!(!super::super::parser::parse_selector(":not(*)").matches_box(&node));
    }
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
    Column,
}

/// Copy-on-write selector storage. Clones share the vector until a mutable
/// vector operation detaches it; equality and hashing compare ordered contents.
///
/// `CssSelector::new` still accepts a `Vec`. For direct field assignment or
/// struct literals, convert a vector with `.into()`; use `.to_vec()` when an
/// owned vector is required. Reads, indexing and mutations use the Vec API.
#[derive(Clone, Debug, Hash)]
pub struct SelectorParts(std::sync::Arc<Vec<SelectorPart>>);

#[cfg(test)]
thread_local! {
    static SELECTOR_PARTS_EQUALITY_FALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl PartialEq for SelectorParts {
    fn eq(&self, other: &Self) -> bool {
        if std::sync::Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        #[cfg(test)]
        SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.set(count.get() + 1));
        self.0.as_ref() == other.0.as_ref()
    }
}

impl Default for SelectorParts {
    fn default() -> Self {
        static EMPTY: std::sync::LazyLock<std::sync::Arc<Vec<SelectorPart>>> =
            std::sync::LazyLock::new(|| std::sync::Arc::new(Vec::new()));
        Self(std::sync::Arc::clone(&EMPTY))
    }
}

impl From<Vec<SelectorPart>> for SelectorParts {
    fn from(parts: Vec<SelectorPart>) -> Self {
        if parts.is_empty() && parts.capacity() == 0 {
            return Self::default();
        }
        Self(std::sync::Arc::new(parts))
    }
}

impl std::ops::Deref for SelectorParts {
    type Target = Vec<SelectorPart>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SelectorParts {
    fn deref_mut(&mut self) -> &mut Self::Target {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

impl<'a> IntoIterator for &'a SelectorParts {
    type Item = &'a SelectorPart;
    type IntoIter = std::slice::Iter<'a, SelectorPart>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut SelectorParts {
    type Item = &'a mut SelectorPart;
    type IntoIter = std::slice::IterMut<'a, SelectorPart>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct CssSelector {
    pub parts: SelectorParts,
    pub(crate) required_ancestors: super::matching::AncestorBloom,
    /// Pre-computed state pseudo-class flags (set during parse, avoids per-match scan).
    pub has_hover: bool,
    pub has_negated_hover: bool,
    pub has_active: bool,
    pub has_visited: bool,
    /// Mentions `:link`, whose answer for a subject link differs between its
    /// normal style and its visited variant (selectors-4 §9.1).
    pub has_link: bool,
    /// Parts with :hover/:active/:visited stripped. Cached to avoid per-match allocation.
    pub base_parts: SelectorParts,
    /// True when selector is a single simple selector (`.class`, `tag`, `#id`) with
    /// no combinators. The candidate_rules index already matched it → skip full matching.
    pub is_simple: bool,
    /// False when the selector contains something this engine does not
    /// recognise — today, an unknown pseudo-class. Selectors §3.1 makes such a
    /// selector invalid, and a rule whose selector list contains an invalid
    /// selector is dropped entirely, so this is checked by the STYLESHEET
    /// parser and not by the matcher.
    pub valid: bool,
}

impl CssSelector {
    /// Create a selector with pre-computed state pseudo-class flags.
    pub fn new(parts: Vec<SelectorPart>) -> Self {
        let required_ancestors = super::matching::AncestorBloom::required_ancestor_keys(&parts);
        let has_hover = selector_parts_have_state_impl(&parts, "hover", false);
        let has_negated_hover = parts.iter().any(selector_part_has_negated_hover);
        let has_active = selector_parts_have_state_impl(&parts, "active", false);
        let has_visited = selector_parts_have_state_impl(&parts, "visited", false);
        let has_link = selector_parts_have_state_impl(&parts, "link", false);
        let base_parts = if has_hover || has_active || has_visited {
            strip_state_pseudos_from_parts(&parts)
        } else {
            Vec::new()
        };
        // Simple selector: no combinators, no pseudo-classes, just class/tag/id parts
        let is_simple = !parts.is_empty()
            && !parts.iter().any(|p| {
                matches!(
                    p,
                    SelectorPart::Combinator(_)
                        | SelectorPart::PseudoClass(_)
                        | SelectorPart::Nth { .. }
                        | SelectorPart::NthFiltered { .. }
                        | SelectorPart::PseudoElement(_)
                        | SelectorPart::Attribute { .. }
                )
            })
            && !has_hover
            && !has_active
            && !has_visited;
        Self {
            parts: parts.into(),
            required_ancestors,
            has_hover,
            has_negated_hover,
            has_active,
            has_visited,
            has_link,
            base_parts: base_parts.into(),
            is_simple,
            valid: true,
        }
    }

    /// `new`, but carrying a validity verdict the parser worked out.
    pub fn new_checked(parts: Vec<SelectorPart>, valid: bool) -> Self {
        let mut s = Self::new(parts);
        s.valid = valid;
        s
    }

    pub fn specificity(&self) -> u32 {
        let mut ids = 0u32;
        let mut classes = 0u32;
        let mut elements = 0u32;
        for part in &self.parts {
            match part {
                SelectorPart::Id(_) => ids += 1,
                SelectorPart::Class(_) | SelectorPart::Attribute { .. }
                    | SelectorPart::Nth { .. } => classes += 1,
                SelectorPart::PseudoClass(name) => {
                    classes += 1;
                    let filter = name.strip_prefix("nth-child(")
                        .or_else(|| name.strip_prefix("nth-last-child("))
                        .and_then(|body| body.strip_suffix(')'))
                        .and_then(super::matching::split_nth_of);
                    let argument = name.strip_prefix("host(")
                        .or_else(|| name.strip_prefix("host-context("))
                        .and_then(|body| body.strip_suffix(')'))
                        .or_else(|| filter.map(|(_, selectors)| selectors));
                    if let Some(selectors) = argument {
                        let s = super::parser::split_selectors(selectors).iter()
                            .map(|source| super::parser::parse_selector(source))
                            .filter(|selector| selector.valid)
                            .map(|selector| selector.specificity())
                            .max().unwrap_or(0);
                        ids += s / 100;
                        classes += (s % 100) / 10;
                        elements += s % 10;
                    }
                }
                SelectorPart::NthFiltered { selectors, .. } => {
                    let specificity = selectors.iter().map(CssSelector::specificity).max().unwrap_or(0);
                    ids += specificity / 100;
                    classes += 1 + (specificity % 100) / 10;
                    elements += specificity % 10;
                }
                SelectorPart::Tag(_) => elements += 1,
                SelectorPart::PseudoElement(name) => {
                    elements += 1;
                    if let Some(argument) = name.strip_prefix("slotted(")
                        .and_then(|body| body.strip_suffix(')'))
                    {
                        let selector = super::parser::parse_selector(argument);
                        if selector.valid {
                            let s = selector.specificity();
                            ids += s / 100;
                            classes += (s % 100) / 10;
                            elements += s % 10;
                        }
                    }
                }
                // :not() contributes the inner selector's specificity
                SelectorPart::Not(inner) => {
                    let s = inner.specificity();
                    ids += s / 100;
                    classes += (s % 100) / 10;
                    elements += s % 10;
                }
                // :is() contributes the most-specific inner selector
                SelectorPart::Is(list) => {
                    let max_sp = list.iter().map(|s| s.specificity()).max().unwrap_or(0);
                    ids += max_sp / 100;
                    classes += (max_sp % 100) / 10;
                    elements += max_sp % 10;
                }
                // :where() contributes zero specificity
                SelectorPart::Where(_) => {}
                // :has() contributes the inner selector's specificity
                SelectorPart::Has(inner) => {
                    // Most specific branch, like :is() (selectors-4 §16).
                    let s = inner.iter().map(|x| x.specificity()).max().unwrap_or(0);
                    ids += s / 100;
                    classes += (s % 100) / 10;
                    elements += s % 10;
                }
                _ => {}
            }
        }
        ids * 100 + classes * 10 + elements
    }

    /// Match against `b` without ancestor context (for tests / simple selectors).
    pub fn matches_box(&self, b: &WebCore) -> bool {
        let empty_hover = std::collections::HashSet::new();
        let empty_focus = std::collections::HashSet::new();
        let ctx = MatchContext {
            focused_box: 0,
            keyboard_focus: false,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(b),
            namespaces: Some(&b.namespaces),
            ancestor_nodes: &[],
            hover_chain: &empty_hover,
            focus_within_chain: &empty_focus,
            active_chain: &empty_focus,
            element_id: b.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: 0,
            document_url: "",
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        matches_selector_with_ancestors(&self.parts, &b.tag, &b.attributes, 0, 1, &[], &ctx)
    }

    /// Match against `b` with full ancestor chain for combinator resolution.
    pub fn matches_with_ancestors(
        &self,
        b: &WebCore,
        child_index: usize,
        sibling_count: usize,
        ancestors: &[AncestorInfo],
    ) -> bool {
        let empty_hover = std::collections::HashSet::new();
        let empty_focus = std::collections::HashSet::new();
        let ctx = MatchContext {
            focused_box: 0,
            keyboard_focus: false,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(b),
            namespaces: Some(&b.namespaces),
            ancestor_nodes: &[],
            hover_chain: &empty_hover,
            focus_within_chain: &empty_focus,
            active_chain: &empty_focus,
            element_id: b.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: 0,
            document_url: "",
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        matches_selector_with_ancestors(
            &self.parts,
            &b.tag,
            &b.attributes,
            child_index,
            sibling_count,
            ancestors,
            &ctx,
        )
    }

    /// Match against `b` with full ancestor chain and extra context.
    pub fn matches_with_ancestors_ctx(
        &self,
        b: &WebCore,
        child_index: usize,
        sibling_count: usize,
        ancestors: &[AncestorInfo],
        ctx: &MatchContext<'_>,
    ) -> bool {
        let ctx = MatchContext { namespaces: Some(&b.namespaces), ..*ctx };
        matches_selector_with_ancestors(
            &self.parts,
            &b.tag,
            &b.attributes,
            child_index,
            sibling_count,
            ancestors,
            &ctx,
        )
    }

}

pub(crate) fn selector_has_state(sel: &CssSelector, state: &str) -> bool {
    selector_parts_have_state(&sel.parts, state)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NativeSelectorState {
    Value,
    Focus,
    Checked,
    Active,
}

impl NativeSelectorState {
    pub(crate) const ALL: [Self; 4] = [Self::Value, Self::Focus, Self::Checked, Self::Active];

    pub(crate) fn index(self) -> usize {
        match self { Self::Value => 0, Self::Focus => 1, Self::Checked => 2, Self::Active => 3 }
    }

    pub(crate) fn affects(self, selector: &CssSelector) -> bool {
        const VALUE: &[&str] = &["placeholder-shown", "blank", "valid", "invalid",
            "in-range", "out-of-range", "user-valid", "user-invalid"];
        match self {
            // `:dir()` reads a dir=auto text control's value (HTML §3.2.6.4).
            Self::Value => VALUE.iter().any(|state| selector_has_state(selector, state))
                || selector_parts_have_dir(&selector.parts),
            Self::Focus => ["focus", "focus-visible", "focus-within"].iter()
                .any(|state| selector_has_state(selector, state)),
            Self::Checked => ["checked", "indeterminate", "default"].iter()
                .chain(VALUE.iter()).any(|state| selector_has_state(selector, state)),
            Self::Active => selector_has_state(selector, "active"),
        }
    }

    pub(crate) fn affects_rule(self, rule: &CssRule) -> bool {
        rule.selectors.iter().any(|selector| self.affects(selector))
            || rule.scope_selector.iter().chain(rule.scope_limit_selector.iter())
                .any(|selector| self.affects(selector))
            || rule.scopes.iter().any(|scope| scope.root.iter().chain(scope.limit.iter())
                .any(|selector| self.affects(selector)))
    }
}

fn selector_parts_have_dir(parts: &[SelectorPart]) -> bool {
    parts.iter().any(|part| match part {
        SelectorPart::PseudoClass(name) => name.get(..4).is_some_and(|head| head.eq_ignore_ascii_case("dir(")),
        SelectorPart::Not(inner) => selector_parts_have_dir(&inner.parts),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list)
            | SelectorPart::NthFiltered { selectors: list, .. } =>
            list.iter().any(|selector| selector_parts_have_dir(&selector.parts)),
        _ => false,
    })
}

fn selector_part_has_negated_hover(part: &SelectorPart) -> bool {
    match part {
        SelectorPart::NthFiltered { selectors, .. } => selectors.iter().any(|selector| selector.has_negated_hover),
        SelectorPart::Not(inner) => inner.has_hover,
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) => {
            list.iter().any(|selector| selector.has_negated_hover)
        }
        _ => false,
    }
}

pub(crate) fn selector_parts_have_state(parts: &[SelectorPart], state: &str) -> bool {
    selector_parts_have_state_impl(parts, state, true)
}

pub(crate) fn selector_part_has_state(part: &SelectorPart, state: &str) -> bool {
    selector_part_has_state_impl(part, state, true)
}

fn selector_parts_have_state_impl(parts: &[SelectorPart], state: &str, functional: bool) -> bool {
    parts.iter().any(|part| selector_part_has_state_impl(part, state, functional))
}

fn selector_part_has_state_impl(part: &SelectorPart, state: &str, functional: bool) -> bool {
    match part {
        SelectorPart::NthFiltered { selectors, .. } => selectors.iter().any(|selector|
            selector_parts_have_state_impl(&selector.parts, state, functional)),
        SelectorPart::PseudoClass(name) => {
            if name == state { return true; }
            // Parsing an `of S` argument constructs selector metadata too.
            // Keep construction non-reentrant and preserve existing cached
            // hover/active/visited flags; dependency analysis handles `S`.
            if !functional { return false; }
            let inner = name.strip_prefix("nth-child(")
                .or_else(|| name.strip_prefix("nth-last-child("))
                .and_then(|inner| inner.strip_suffix(')'));
            inner.and_then(super::matching::split_nth_of).is_some_and(|(_, selectors)| {
                super::parser::split_selectors(&selectors).iter().any(|source| {
                    let selector = super::parser::parse_selector(source);
                    !selector.valid || selector_parts_have_state_impl(&selector.parts, state, functional)
                })
            })
        }
        SelectorPart::Not(inner) => selector_parts_have_state_impl(&inner.parts, state, functional),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) => {
            list.iter().any(|sel| selector_parts_have_state_impl(&sel.parts, state, functional))
        }
        _ => false,
    }
}

#[test]
fn functional_nth_state_dependencies_use_shared_selector_parser() {
    for (source, state) in [
        ("input:nth-child(2 of :valid)", "valid"),
        ("label:nth-last-child(1 of :is(.ordinary,:focus-within))", "focus-within"),
        (".host:has(:not(:nth-child(2 of :where(:checked,:invalid))))", "checked"),
        (".host:where(:nth-last-child(2 of :not(:blank)))", "blank"),
        (".host:nth-child(2 of .ordinary,:focus)", "focus"),
    ] {
        let selector = super::parser::parse_selector(source);
        assert!(selector.valid, "fixture must parse: {source}");
        assert!(selector_has_state(&selector, state), "must retain nested dependency: {source} :{state}");
    }
    for source in ["input:nth-child(2)", "label:nth-last-child(1 of .ordinary)"] {
        let selector = super::parser::parse_selector(source);
        for state in ["checked", "focus", "valid", "hover"] {
            assert!(!selector_has_state(&selector, state), "unrelated positional selectors have no state dependency");
        }
    }
}

pub(crate) fn strip_state_pseudos_from_parts(parts: &[SelectorPart]) -> Vec<SelectorPart> {
    parts
        .iter()
        .filter_map(strip_state_pseudos_from_part)
        .collect()
}

fn strip_state_pseudos_from_part(part: &SelectorPart) -> Option<SelectorPart> {
    match part {
        SelectorPart::NthFiltered { selectors, .. } if selectors.iter().any(|selector|
            ["hover", "active", "visited"].iter().any(|state| selector_has_state(selector, state))) => None,
        SelectorPart::PseudoClass(name)
            if matches!(name.as_str(), "hover" | "active" | "visited") =>
        {
            None
        }
        SelectorPart::Not(inner)
            if selector_has_state(inner, "hover")
                || selector_has_state(inner, "active")
                || selector_has_state(inner, "visited") =>
        {
            None
        }
        SelectorPart::Is(list) => {
            strip_state_pseudos_from_selector_list(list).map(SelectorPart::Is)
        }
        SelectorPart::Where(list) => {
            strip_state_pseudos_from_selector_list(list).map(SelectorPart::Where)
        }
        SelectorPart::Has(list)
            if list.iter().any(|sel| {
                selector_has_state(sel, "hover")
                    || selector_has_state(sel, "active")
                    || selector_has_state(sel, "visited")
            }) =>
        {
            None
        }
        SelectorPart::Has(list) => {
            strip_state_pseudos_from_selector_list(list).map(SelectorPart::Has)
        }
        _ => Some(part.clone()),
    }
}

fn strip_state_pseudos_from_selector_list(list: &[CssSelector]) -> Option<Vec<CssSelector>> {
    let mut stripped = Vec::with_capacity(list.len());
    for sel in list {
        let parts = strip_state_pseudos_from_parts(&sel.parts);
        if parts.is_empty() {
            return None;
        }
        let mut next = CssSelector::new(parts);
        next.valid = sel.valid;
        stripped.push(next);
    }
    if stripped.is_empty() {
        None
    } else {
        Some(stripped)
    }
}

#[cfg(test)]
mod selector_storage_tests {
    use super::*;
    use std::hash::{Hash, Hasher};
    use std::sync::Arc;

    fn hash(value: &impl Hash) -> u64 {
        let mut state = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut state);
        state.finish()
    }

    #[test]
    fn selector_clones_share_parts_and_base_parts() {
        let selector = super::super::parser::parse_selector("article:hover > .item:active");
        let cloned = selector.clone();
        assert!(!selector.base_parts.is_empty());
        assert!(Arc::ptr_eq(&selector.parts.0, &cloned.parts.0));
        assert!(Arc::ptr_eq(&selector.base_parts.0, &cloned.base_parts.0));
        assert_eq!(selector, cloned);
        assert_eq!(hash(&selector), hash(&cloned));
        assert_eq!(hash(&selector.parts), hash(&selector.parts.to_vec()));
        assert_eq!(selector.parts.iter().collect::<Vec<_>>(),
            (&cloned.parts).into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn selector_parts_identity_equality_skips_contents_but_distinct_storage_compares() {
        let selector = super::super::parser::parse_selector("article:is(.card, :not(.muted:hover)) > .item:active");
        assert!(selector.valid);
        let cloned = selector.clone();
        SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.set(0));
        for _ in 0..1024 {
            assert_eq!(selector, cloned);
        }
        assert_eq!(SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.get()), 0);

        let distinct = SelectorParts::from(selector.parts.to_vec());
        assert!(!Arc::ptr_eq(&selector.parts.0, &distinct.0));
        assert_eq!(selector.parts, distinct);
        assert_eq!(SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.get()), 1);
        assert_eq!(hash(&selector.parts), hash(&distinct));

        let reparsed = super::super::parser::parse_selector("article:is(.card, :not(.muted:hover)) > .item:active");
        SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.set(0));
        assert_eq!(selector, reparsed);
        assert!(SELECTOR_PARTS_EQUALITY_FALLBACKS.with(|count| count.get()) > 1,
            "independently allocated nested selectors must compare contents");
        assert_eq!(hash(&selector), hash(&reparsed));
    }

    #[test]
    fn selector_parts_identity_equality_observes_same_count_cow_edits_and_order() {
        let original = SelectorParts::from(vec![
            SelectorPart::Tag("article".into()), SelectorPart::Class("item".into()),
        ]);
        let mut changed = original.clone();
        changed[1] = SelectorPart::Class("other".into());
        assert_eq!(original.len(), changed.len());
        assert!(!Arc::ptr_eq(&original.0, &changed.0));
        assert_ne!(original, changed);
        assert_eq!(original[1], SelectorPart::Class("item".into()));
        changed[1] = SelectorPart::Class("item".into());
        assert_eq!(original, changed, "equal content remains equal after detachment");
        changed.swap(0, 1);
        assert_eq!(original.len(), changed.len());
        assert_ne!(original, changed, "ordered contents remain authoritative");
    }

    #[test]
    fn selector_parts_identity_equality_preserves_other_selector_fields() {
        let original = super::super::parser::parse_selector("article.required-one:hover > .item:active");
        assert_ne!(original.required_ancestors, super::super::matching::AncestorBloom::new());
        let edits: [fn(&mut CssSelector); 6] = [
            |selector| selector.has_hover = !selector.has_hover,
            |selector| selector.has_negated_hover = !selector.has_negated_hover,
            |selector| selector.has_active = !selector.has_active,
            |selector| selector.has_visited = !selector.has_visited,
            |selector| selector.is_simple = !selector.is_simple,
            |selector| selector.valid = !selector.valid,
        ];
        for edit in edits {
            let mut changed = original.clone();
            edit(&mut changed);
            assert!(Arc::ptr_eq(&original.parts.0, &changed.parts.0));
            assert_ne!(original, changed);
        }
        let mut changed = original.clone();
        changed.base_parts[0] = SelectorPart::Universal;
        assert!(Arc::ptr_eq(&original.parts.0, &changed.parts.0));
        assert_ne!(original, changed);
        let mut changed = original.clone();
        changed.required_ancestors = super::super::parser::parse_selector("section.required-two > .item").required_ancestors;
        assert_ne!(changed.required_ancestors, super::super::matching::AncestorBloom::new());
        assert_ne!(original.required_ancestors, changed.required_ancestors);
        assert!(Arc::ptr_eq(&original.parts.0, &changed.parts.0));
        assert_ne!(original, changed);
    }

    #[test]
    fn vector_mutations_detach_only_the_mutated_storage() {
        let selector = CssSelector::new(vec![
            SelectorPart::Tag("article".into()),
            SelectorPart::PseudoClass("hover".into()),
        ]);
        let mut cloned = selector.clone();
        cloned.parts.push(SelectorPart::Class("item".into()));
        assert!(!Arc::ptr_eq(&selector.parts.0, &cloned.parts.0));
        assert!(Arc::ptr_eq(&selector.base_parts.0, &cloned.base_parts.0));
        cloned.parts[0] = SelectorPart::Tag("section".into());
        cloned.parts.retain(|part| !matches!(part, SelectorPart::PseudoClass(_)));
        assert_eq!(cloned.parts.as_slice(), &[
            SelectorPart::Tag("section".into()), SelectorPart::Class("item".into()),
        ]);
        for part in &mut cloned.base_parts {
            *part = SelectorPart::Universal;
        }
        assert!(!Arc::ptr_eq(&selector.base_parts.0, &cloned.base_parts.0));
        assert_eq!(selector.parts.as_slice(), &[
            SelectorPart::Tag("article".into()), SelectorPart::PseudoClass("hover".into()),
        ]);
        assert_eq!(selector.base_parts.as_slice(), &[SelectorPart::Tag("article".into())]);
        assert_ne!(selector, cloned);
        let empty = SelectorParts::default();
        let mut changed_empty = SelectorParts::from(Vec::new());
        assert!(Arc::ptr_eq(&empty.0, &changed_empty.0));
        changed_empty.push(SelectorPart::Universal);
        assert!(empty.is_empty());
        assert!(!Arc::ptr_eq(&empty.0, &changed_empty.0));
    }

    #[test]
    fn nested_selector_mutation_isolated_after_outer_detachment() {
        let selector = CssSelector::new(vec![SelectorPart::Is(vec![
            CssSelector::new(vec![SelectorPart::Class("item".into())]),
        ])]);
        let mut cloned = selector.clone();
        let SelectorPart::Is(original) = &selector.parts[0] else { panic!("expected is"); };
        let SelectorPart::Is(changed) = &mut cloned.parts[0] else { panic!("expected is"); };
        assert!(Arc::ptr_eq(&original[0].parts.0, &changed[0].parts.0));
        changed[0].parts[0] = SelectorPart::Class("changed".into());
        assert!(!Arc::ptr_eq(&original[0].parts.0, &changed[0].parts.0));
        assert_eq!(original[0].parts.as_slice(), &[SelectorPart::Class("item".into())]);
        assert_eq!(changed[0].parts.as_slice(), &[SelectorPart::Class("changed".into())]);
        assert_ne!(selector.parts, cloned.parts);
        assert_ne!(selector, cloned);
    }

    #[test]
    fn nested_state_parts_preserve_flags_stripping_specificity_and_matching() {
        let node = WebCore::new("article");
        for source in [
            "article:not(.muted:hover)",
            "article:is(.card:active, article)",
            "article:where(.badge:visited, article)",
            "article:has(> .child:hover)",
            "article:nth-child(2n of .row:active)",
            "article:is(:not(.muted:hover), .card:visited):active",
        ] {
            let selector = super::super::parser::parse_selector(source);
            let cloned = selector.clone();
            let rebuilt = CssSelector::new_checked(selector.parts.to_vec(), selector.valid);
            assert!(selector.has_hover || selector.has_active || selector.has_visited, "{source}");
            assert!(Arc::ptr_eq(&selector.parts.0, &cloned.parts.0), "{source}");
            assert!(Arc::ptr_eq(&selector.base_parts.0, &cloned.base_parts.0), "{source}");
            assert_eq!(selector, rebuilt, "{source}");
            assert_eq!(hash(&selector), hash(&rebuilt), "{source}");
            assert_eq!(selector.specificity(), cloned.specificity(), "{source}");
            assert_eq!(selector.base_parts.as_slice(),
                strip_state_pseudos_from_parts(&selector.parts).as_slice(), "{source}");
            assert_eq!(selector.matches_box(&node), cloned.matches_box(&node), "{source}");
            assert_eq!(selector.matches_box(&node), rebuilt.matches_box(&node), "{source}");
        }
    }
}
