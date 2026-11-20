//! CSS View Transitions 1/2 — the view transition pseudo-elements in
//! selectors (css-view-transitions-1 §3.2, css-view-transitions-2 §3).
//!
//! `::view-transition`, `::view-transition-group()`,
//! `::view-transition-image-pair()`, `::view-transition-old()` and
//! `::view-transition-new()` parse into one `PseudoElement::ViewTransition`
//! whose `u32` packs the kind, an `:only-child` flag and an interned
//! argument, so `CssRule` keeps its size and the enum stays `Copy`.
//!
//! The rules are never cascade candidates for elements
//! (`Stylesheet::rebuild_index` leaves them out of the index, as it does
//! `@starting-style`): they style the pseudo-element tree of an active view
//! transition only, so a page that ships them computes exactly as without.

/// The immutable selector state for a document-backed matching pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ViewTransitionSelectorState {
    root_id: u32,
    types: Option<std::sync::Arc<[String]>>,
    scoped: Option<std::sync::Arc<[(u32, Vec<String>)]>>,
}

impl ViewTransitionSelectorState {
    pub(crate) fn new(root_id: u32, types: &[String]) -> Self {
        let types = (root_id != 0 && !types.is_empty()).then(|| std::sync::Arc::from(types));
        Self { root_id, types, scoped: None }
    }

    pub(crate) fn with_scoped<'a>(mut self, owners: impl Iterator<Item = (u32, &'a [String])>) -> Self {
        let owners: Vec<_> = owners.map(|(owner, types)| (owner, types.to_vec())).collect();
        self.scoped = (!owners.is_empty()).then(|| std::sync::Arc::from(owners));
        self
    }

    pub(crate) fn active(&self) -> bool {
        self.root_id != 0 || self.scoped.is_some()
    }

    pub(crate) fn types_for(&self, id: u32) -> Option<&[String]> {
        if id != 0 && id == self.root_id {
            return Some(self.types.as_deref().unwrap_or_default());
        }
        self.scoped.as_deref()?
            .iter().find(|(owner, _)| *owner == id).map(|(_, types)| types.as_slice())
    }

    pub(crate) fn matches_owner(&self, id: u32) -> bool {
        self.types_for(id).is_some()
    }

    pub(crate) fn matches_document(&self, doc: &Document) -> bool {
        self.root_id == doc.active_view_transition_root_id()
            && (self.root_id == 0 || doc.active_view_transition().is_some_and(|transition|
                transition.types == self.types.as_deref().unwrap_or_default()))
            && self.scoped.as_deref().unwrap_or_default().iter()
                .map(|(owner, types)| (*owner, types.as_slice())).eq(doc.scoped_view_transition_types())
    }
}

pub(crate) static INACTIVE_SELECTOR_STATE: ViewTransitionSelectorState =
    ViewTransitionSelectorState { root_id: 0, types: None, scoped: None };

/// Which view transition pseudo-element a rule styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VtPseudo {
    /// `::view-transition`, the tree root.
    Root,
    /// `::view-transition-group()`.
    Group,
    /// `::view-transition-image-pair()`.
    ImagePair,
    /// `::view-transition-old()`.
    Old,
    /// `::view-transition-new()`.
    New,
    /// `::view-transition-group-children()`.
    GroupChildren,
}

const KIND_SHIFT: u32 = 29;
const ONLY_CHILD: u32 = 1 << 28;
const NOT_ONLY_CHILD: u32 = 1 << 27;
const ARG_MASK: u32 = NOT_ONLY_CHILD - 1;

impl VtPseudo {
    fn code(self) -> u32 {
        match self {
            Self::Root => 0, Self::Group => 1, Self::ImagePair => 2, Self::Old => 3, Self::New => 4,
            Self::GroupChildren => 5,
        }
    }

    fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Group, 2 => Self::ImagePair, 3 => Self::Old, 4 => Self::New,
            5 => Self::GroupChildren, _ => Self::Root,
        }
    }
}

/// The functional view transition pseudo-element `name` names (lowercase).
pub(crate) fn functional_kind(name: &str) -> Option<VtPseudo> {
    match name {
        "view-transition-group" => Some(VtPseudo::Group),
        "view-transition-image-pair" => Some(VtPseudo::ImagePair),
        "view-transition-old" => Some(VtPseudo::Old),
        "view-transition-new" => Some(VtPseudo::New),
        "view-transition-group-children" => Some(VtPseudo::GroupChildren),
        _ => None,
    }
}

/// A `view-transition-name` value as the name it stands for, escapes
/// decoded (`first\\!` is `first!`).
pub(crate) fn decode_ident(raw: &str) -> Option<String> {
    let raw = raw.trim();
    match super::syntax::name_token(raw) {
        Some((name, consumed, false)) if consumed == raw.len() => Some(name.into_owned()),
        _ => None,
    }
}

/// Parses a view-transition name, canonicalizing keywords and preserving
/// authored identifier spelling. CSS View Transitions 2 §11.3.
pub(crate) fn name_value(value: &str) -> Option<&str> {
    let value = value.trim();
    let name = decode_ident(value)?;
    if let Some(keyword) = ["none", "auto", "match-element"].into_iter()
        .find(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return Some(keyword);
    }
    (!["initial", "inherit", "unset", "revert", "revert-layer", "default"]
        .iter().any(|keyword| name.eq_ignore_ascii_case(keyword))).then_some(value)
}

pub(crate) fn valid_name_value(value: &str) -> bool {
    name_value(value).is_some()
}

/// A `view-transition-class` value (css-view-transitions-2 §3.3): `none`
/// (an empty list) or `<custom-ident>+`, each ident as written; `None` when
/// invalid (`none` is excluded from the idents).
pub(crate) fn parse_class_value(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") { return Some(Vec::new()); }
    let mut classes = Vec::new();
    let mut rest = value;
    while !rest.is_empty() {
        let (name, consumed, function) = super::syntax::name_token(rest)?;
        if function || ["none", "initial", "inherit", "unset", "revert", "revert-layer", "default"].iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword)) { return None; }
        classes.push(rest[..consumed].to_owned());
        let after = &rest[consumed..];
        let trimmed = after.trim_start();
        if !trimmed.is_empty() && trimmed.len() == after.len() { return None; }
        rest = trimmed;
    }
    (!classes.is_empty()).then_some(classes)
}

/// `view-transition-scope` (css-view-transitions-2 #view-transition-scope-prop).
pub(crate) fn parse_scope_value(value: &str) -> Option<bool> {
    let keyword = super::syntax::keyword_token(value)?;
    if keyword.eq_ignore_ascii_case("all") {
        Some(true)
    } else if keyword.eq_ignore_ascii_case("none") {
        Some(false)
    } else {
        None
    }
}

/// `view-transition-group` uses three keywords and a case-sensitive name
/// (css-view-transitions-2 #view-transition-group-prop).
pub(crate) fn parse_group_value(value: &str) -> Option<crate::types::ViewTransitionGroupValue> {
    use crate::types::ViewTransitionGroupValue;
    let name = super::syntax::keyword_token(value)?;
    for (keyword, group) in [("normal", ViewTransitionGroupValue::Normal),
        ("contain", ViewTransitionGroupValue::Contain), ("nearest", ViewTransitionGroupValue::Nearest)] {
        if name.eq_ignore_ascii_case(keyword) { return Some(group); }
    }
    if ["default", "inherit", "initial", "unset", "revert", "revert-layer"].iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(ViewTransitionGroupValue::Named(name.into_owned()))
}

/// Whether `style` names a view transition (computed value not `none`):
/// such an element forms a stacking context and a backdrop root and is
/// flattened in 3D, at any time (css-view-transitions-1
/// §named-and-transitioning).
pub(crate) fn has_name(style: &crate::types::ComputedStyle) -> bool {
    !matches!(style.view_transition_name.trim(), "" | "none")
}

/// A `<pt-name-and-class-selector>` (css-view-transitions-2 §3.2):
/// `*` or a `<custom-ident>`, then `.class`es, or `.class`es alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PtSelector {
    /// `None` for `*` or a class-only argument.
    pub name: Option<String>,
    pub classes: Vec<String>,
}

fn valid_pseudo_custom_ident(raw: &str, decoded: &str) -> bool {
    !decoded.eq_ignore_ascii_case("default") && super::rule::css_wide_keyword(raw).is_none()
}

fn parse_argument(args: &str) -> Option<PtSelector> {
    let mut rest = args.trim();
    let mut name = None;
    let mut universal = false;
    if let Some(after) = rest.strip_prefix('*') {
        universal = true;
        rest = after;
    } else if let Some((ident, consumed, false)) = super::syntax::name_token(rest) {
        if ident.eq_ignore_ascii_case("none") || !valid_pseudo_custom_ident(&rest[..consumed], &ident) {
            return None;
        }
        name = Some(ident.into_owned());
        rest = &rest[consumed..];
    }
    let mut classes = Vec::new();
    while let Some(after) = rest.strip_prefix('.') {
        let (ident, consumed, false) = super::syntax::name_token(after)? else { return None };
        if !valid_pseudo_custom_ident(&after[..consumed], &ident) {
            return None;
        }
        classes.push(ident.into_owned());
        rest = &after[consumed..];
    }
    (rest.is_empty() && (universal || name.is_some() || !classes.is_empty()))
        .then_some(PtSelector { name, classes })
}

/// Whether `args` is a valid argument of a functional view transition
/// pseudo-element. Class arguments match `view-transition-class`
/// (css-view-transitions-2 §3.3), so `@supports selector()` (`_strict`)
/// accepts them too.
pub(crate) fn valid_argument(args: &str, _strict: bool) -> bool {
    parse_argument(args).is_some()
}

static ARGUMENTS: std::sync::Mutex<Vec<PtSelector>> = std::sync::Mutex::new(Vec::new());

fn intern(arg: PtSelector) -> u32 {
    let mut known = ARGUMENTS.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(index) = known.iter().position(|seen| *seen == arg) { return index as u32; }
    known.push(arg);
    (known.len() - 1) as u32
}

/// The packed `PseudoElement::ViewTransition` payload of `kind` with its
/// argument (`None` for `::view-transition`) and what follows the
/// pseudo-element in the selector. These structural constraints use
/// `:only-child` or its negation (CSS View Transitions 2 §5.1).
pub(crate) fn encode(kind: VtPseudo, args: Option<&str>, rest: &str) -> Option<u32> {
    let rest = rest.trim();
    let child_constraint = if rest.is_empty() {
        0
    } else if rest.eq_ignore_ascii_case(":only-child") {
        ONLY_CHILD
    } else if rest.len() >= 6 && rest.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case(":not("))
        && rest[5..].strip_suffix(')').is_some_and(|argument| argument.trim().eq_ignore_ascii_case(":only-child"))
    {
        NOT_ONLY_CHILD
    } else {
        return None;
    };
    let arg = match (kind, args) {
        (VtPseudo::Root, None) => 0,
        (VtPseudo::Root, Some(_)) | (_, None) => return None,
        (_, Some(args)) => intern(parse_argument(args)?),
    };
    if arg > ARG_MASK { return None; }
    Some((kind.code() << KIND_SHIFT) | child_constraint | arg)
}

/// A decoded `PseudoElement::ViewTransition` payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub kind: VtPseudo,
    /// `None` for `::view-transition`.
    pub arg: Option<PtSelector>,
    /// Which sibling predicate the selector requires, if one was authored.
    pub only_child: Option<bool>,
}

pub(crate) fn decode(code: u32) -> Decoded {
    let kind = VtPseudo::from_code(code >> KIND_SHIFT);
    let arg = (kind != VtPseudo::Root).then(|| {
        let known = ARGUMENTS.lock().unwrap_or_else(|poison| poison.into_inner());
        known.get((code & ARG_MASK) as usize).cloned().unwrap_or(PtSelector { name: None, classes: Vec::new() })
    });
    let only_child = match code & (ONLY_CHILD | NOT_ONLY_CHILD) {
        ONLY_CHILD => Some(true),
        NOT_ONLY_CHILD => Some(false),
        _ => None,
    };
    Decoded { kind, arg, only_child }
}

/// What the pseudo-element adds to its rule's specificity (digits are
/// ids, classes, elements): an argument with a name or classes counts as
/// one type selector, however many classes it lists, and `*` alone as
/// nothing (css-view-transitions-1 §3.2.1, -2 §3.2; WPT `class-specificity`:
/// `old(*.a)` after `old(*.a.b)` wins, and ties with `old(name)`);
/// `::view-transition` as a pseudo-element; `:only-child` as a
/// pseudo-class.
pub(crate) fn specificity(code: u32) -> u32 {
    let decoded = decode(code);
    let own = match &decoded.arg {
        None => 1,
        Some(arg) => u32::from(arg.name.is_some() || !arg.classes.is_empty()),
    };
    own + if decoded.only_child.is_some() { 10 } else { 0 }
}

impl Decoded {
    /// Whether this selector matches the `kind` pseudo-element of the
    /// captured element named `name` with `classes`. `only_child` tells
    /// whether the pseudo has a parent and no siblings in its generated tree.
    pub(crate) fn matches(&self, kind: VtPseudo, name: &str, classes: &[String], only_child: bool) -> bool {
        if self.kind != kind || self.only_child.is_some_and(|required| required != only_child) { return false; }
        let Some(arg) = &self.arg else { return true };
        arg.name.as_deref().is_none_or(|own| own == name)
            && arg.classes.iter().all(|class| classes.iter().any(|have| have == class))
    }
}

// ─── The pseudo-element tree's styles (css-view-transitions-1 §3, §6) ──────

use crate::dom::view_transition::{CaptureSubject, CapturedElement, ViewTransitionState, VtGeometry, VtPhase, VT_BORDER_RADII};
use crate::types::{AnimationComposition, ComputedStyle, CssLength, Display, Document, KeyframeStop,
    TransformCtx, ViewportAxes, animation_helpers::TransformSampleContext};
use std::sync::Arc;

/// The global view transition user agent style sheet (§6), less
/// `:root { view-transition-name: root }`, which styles an element and is
/// in the document's UA sheet.
const UA_PSEUDO_CSS: &str = "\
:root::view-transition { position: absolute; inset: 0; }
:root::view-transition-group(*) { position: absolute; top: 0; left: 0;
  animation-duration: 0.25s; animation-fill-mode: both; }
:root::view-transition-image-pair(*) { position: absolute; inset: 0; }
:root::view-transition-group-children(*) { position: absolute; inset: 0;
  border-style: solid; border-color: transparent; border-width: 0; }
:root::view-transition-old(*), :root::view-transition-new(*) { display: block; position: absolute;
  inset-block-start: 0; inline-size: 100%; block-size: auto; }
:root::view-transition-image-pair(*), :root::view-transition-old(*), :root::view-transition-new(*),
:root::view-transition-group-children(*) {
  animation-duration: inherit; animation-fill-mode: inherit; animation-delay: inherit;
  animation-timing-function: inherit; animation-iteration-count: inherit;
  animation-direction: inherit; animation-play-state: inherit; }
";

/// The static keyframes of the global UA stylesheet (CSS View Transitions 1
/// §6). Author styles can use these names in any document.
const UA_KEYFRAME_CSS: &str = "\
@keyframes -ua-view-transition-fade-out { to { opacity: 0; } }
@keyframes -ua-view-transition-fade-in { from { opacity: 0; } }
@keyframes -ua-mix-blend-mode-plus-lighter { from { mix-blend-mode: plus-lighter } to { mix-blend-mode: plus-lighter } }
";

/// Resolve a built-in animation after the authored name lookup.
pub(crate) fn global_ua_keyframes(name: &str) -> Option<&'static Arc<Vec<KeyframeStop>>> {
    if !name.starts_with("-ua-") { return None; }
    static KEYFRAMES: std::sync::LazyLock<super::tree_scope::KeyframeMap> =
        std::sync::LazyLock::new(|| {
            let mut sheet = super::Stylesheet::default();
            sheet.parse_and_add(UA_KEYFRAME_CSS);
            sheet.keyframes
        });
    KEYFRAMES.get(name)
}

/// The prefix of the group animation names; each group's keyframes are its
/// own captured element's (§7.3.3 "setup transition pseudo-elements").
const GROUP_ANIMATION: &str = "-ua-view-transition-group-anim-";
const GROUP_CHILDREN_ANIMATION: &str = "-ua-view-transition-group-children-anim-";

/// The dynamic view transition style sheet (§7.3.3, §7.6) for `named`,
/// after the global UA rules: one UA-origin sheet.
fn dynamic_sheet_css(named: &[CapturedElement], children: &[Vec<usize>],
    clipped_owner: Option<CaptureSubject>) -> String
{
    use std::fmt::Write;
    let mut css = String::from(UA_PSEUDO_CSS);
    for (index, capture) in named.iter().enumerate() {
        let name = super::syntax::serialize_identifier(&capture.name);
        if !capture.old_image.is_some() {
            css.push_str(&format!(":root::view-transition-new({name}) {{ animation-name: -ua-view-transition-fade-in; }}\n"));
        }
        if !capture.has_new_capture() {
            css.push_str(&format!(":root::view-transition-old({name}) {{ animation-name: -ua-view-transition-fade-out; }}\n"));
        }
        if capture.both() {
            css.push_str(&format!(":root::view-transition-group({name}) {{ animation-name: {GROUP_ANIMATION}{name}; }}\n\
                :root::view-transition-image-pair({name}) {{ isolation: isolate; }}\n\
                :root::view-transition-old({name}) {{ animation-name: -ua-view-transition-fade-out, -ua-mix-blend-mode-plus-lighter; }}\n\
                :root::view-transition-new({name}) {{ animation-name: -ua-view-transition-fade-in, -ua-mix-blend-mode-plus-lighter; }}\n"));
        }
        if let Some(geometry) = capture.geometry() {
            let transform = group_transform_css(named, capture, geometry, capture.new.is_none());
            css.push_str(&format!(":root::view-transition-group({name}) {{ width: {}px; height: {}px; transform: {}; \
                writing-mode: {}; direction: {}; text-orientation: {}; mix-blend-mode: {}; backdrop-filter: {}; \
                color-scheme: {}; }}\n", geometry.width, geometry.height, transform,
                geometry.writing_mode, geometry.direction, geometry.text_orientation, geometry.mix_blend_mode,
                geometry.backdrop_filter, geometry.color_scheme));
        }
        if children[index + 1].is_empty() { continue; }
        let Some(geometry) = capture.geometry() else { continue };
        let animated = capture.both() && capture.old.as_ref().is_some_and(|old|
            old.border_widths != geometry.border_widths || old.border_shape != geometry.border_shape);
        let has_border = geometry.border_widths != [0.0; 4] || geometry.border_shape.is_some();
        let clips_scope_children = clipped_owner.is_some_and(|subject|
            capture.old_subject == Some(subject) || capture.new_subject() == Some(subject));
        if !has_border && !animated && !clips_scope_children { continue; }
        let _ = write!(css, ":root::view-transition-group-children({name}) {{");
        if clips_scope_children { css.push_str(" overflow: clip;"); }
        if has_border {
            for (property, value) in group_children_border_properties(geometry) {
                let _ = write!(css, " {property}: {value};");
            }
        }
        if animated {
            let _ = write!(css, " animation-name: {GROUP_CHILDREN_ANIMATION}{name};");
        }
        css.push_str(" }\n");
    }
    css
}

/// The group keyframes of a captured element in both states (§7.3.3).
fn group_keyframes(named: &[CapturedElement], capture: &CapturedElement) -> Vec<KeyframeStop> {
    let Some(old) = capture.old.as_ref() else { return Vec::new() };
    vec![KeyframeStop {
        offset: 0.0,
        properties: vec![("transform".into(), group_transform_css(named, capture, old, true)), ("width".into(), format!("{}px", old.width)),
            ("height".into(), format!("{}px", old.height)), ("backdrop-filter".into(), old.backdrop_filter.clone())],
        timing_fn: None,
        composition: None,
    }]
}

fn group_children_border_properties(geometry: &VtGeometry) -> impl Iterator<Item = (&'static str, String)> + '_ {
    let widths = ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"];
    let corners = ["corner-top-left-shape", "corner-top-right-shape", "corner-bottom-right-shape", "corner-bottom-left-shape"];
    let shape = geometry.border_shape.as_deref();
    let radii = VT_BORDER_RADII.into_iter().enumerate().map(move |(index, property)|
        (property, shape.map_or_else(|| "0px".to_owned(), |shape| shape.radii[index].clone())));
    let corners = corners.into_iter().enumerate().map(move |(index, property)| {
        let corner = shape.map_or(super::corner_shape::ROUND, |shape| shape.corners[index]);
        (property, super::corner_shape::serialize_shape(corner))
    });
    widths.into_iter().zip(geometry.border_widths).map(|(property, width)| (property, format!("{width}px")))
        .chain(radii).chain(corners)
}

fn group_transform_css(named: &[CapturedElement], capture: &CapturedElement,
    geometry: &VtGeometry, old: bool) -> String {
    let Some(parent) = capture.group_parent.and_then(|index| named.get(index)) else {
        return geometry.transform_css();
    };
    let parent_geometry = if old {
        parent.old.as_ref().or(parent.new.as_ref())
    } else {
        parent.geometry()
    };
    parent_geometry.map_or_else(|| geometry.transform_css(), |parent|
        geometry.nested_transform_css(parent, parent.border_widths))
}

/// One pseudo-element of the tree, styled and sampled.
#[derive(Clone)]
pub(crate) struct VtStyled {
    pub style: Arc<ComputedStyle>,
}

/// One `::view-transition-group()` and its subtree.
#[derive(Clone)]
pub(crate) struct VtGroup {
    /// Index in the transition's named elements.
    pub capture: usize,
    pub group: VtStyled,
    pub pair: VtStyled,
    pub old: Option<VtStyled>,
    pub new: Option<VtStyled>,
    pub children: Option<VtStyled>,
}

/// The styled pseudo-element tree of the active, animating transition.
#[derive(Clone)]
pub(crate) struct VtTree {
    pub root: VtStyled,
    pub groups: Vec<VtGroup>,
}

/// What a rule's pseudo-element originates from: the selector before it.
fn originating_selector(original: &str) -> &str {
    let lower = original.to_ascii_lowercase();
    lower.rfind("::view-transition").map_or("", |at| &original[..at])
}

struct Matcher<'a> {
    doc: &'a Document,
    root_id: u32,
    in_shadow_tree: bool,
    cache: std::collections::HashMap<String, bool>,
}

impl Matcher<'_> {
    fn originates_at_root(&mut self, original: &str) -> bool {
        let prefix = originating_selector(original);
        if prefix.trim().is_empty() { return true; }
        let selector = if prefix.ends_with(char::is_whitespace) || prefix.trim_end().ends_with(['>', '+', '~']) {
            format!("{prefix}*")
        } else { prefix.to_string() };
        if let Some(&known) = self.cache.get(&selector) { return known; }
        let hit = if self.in_shadow_tree {
            self.doc.matches_in_shadow_tree(self.root_id, &selector).unwrap_or(false)
        } else {
            self.doc.query_selector_all(&selector).contains(&self.root_id)
        };
        self.cache.insert(selector, hit);
        hit
    }
}

fn is_ua_rule(rule: &super::rule::CssRule) -> bool { !super::rule::is_author_origin(rule.specificity) }

/// The rules that can style view transition pseudo-elements: the dynamic UA
/// sheet's, then the originating tree's author rules, with the root-originating
/// test done once per rule. Rules keep their own specificity (origin
/// included), layer rank and relative source order.
fn candidate_rules(author: &super::Stylesheet, dynamic: &super::Stylesheet, matcher: &mut Matcher<'_>,
    scoped: bool) -> Vec<(Decoded, super::rule::CssRule)> {
    let mut out = Vec::new();
    // These generated rules are already local to the tree being cascaded.
    // The document transition retains its existing root selector check.
    for rule in &dynamic.rules {
        let super::rule::PseudoElement::ViewTransition(code) = rule.pseudo_element else { continue };
        if scoped || matcher.originates_at_root(&rule.original_selector) {
            out.push((decode(code), rule.clone()));
        }
    }
    for rule in &author.rules {
        let super::rule::PseudoElement::ViewTransition(code) = rule.pseudo_element else { continue };
        if matcher.originates_at_root(&rule.original_selector) {
            out.push((decode(code), rule.clone()));
        }
    }
    out
}

/// The style of one pseudo-element, inheriting from `parent`.
fn style_for(rules: &[(Decoded, super::rule::CssRule)], flat: &[super::rule::CssRule], doc: &Document,
    parent: &ComputedStyle, kind: VtPseudo, name: &str, classes: &[String], only_child: bool,
    tree_scope: u32) -> ComputedStyle {
    let mut matched: Vec<(u32, usize, Option<u32>)> = rules.iter().enumerate()
        .filter(|(_, (decoded, _))| decoded.matches(kind, name, classes, only_child))
        .map(|(index, (_, rule))| (rule.specificity, index, None)).collect();
    let root_font = doc.root.style.font_size_px(16.0, 16.0);
    let mut style = super::cascade::view_transition_pseudo_style(&mut matched, parent, flat, &doc.stylesheet, root_font,
        (doc.viewport_w, doc.viewport_h)).map(|style| *style).unwrap_or_else(|| {
        let mut style = ComputedStyle::default();
        style.inherit_from(parent);
        style
    });
    if tree_scope != 0 {
        super::tree_scope::settle_owned(&mut style, tree_scope);
    }
    style
}

// ─── Animation targets: the pseudo-elements on the engine's model ─────────
//
// The animations of the pseudo-elements are ordinary engine animation states
// (`Document::active_animations`): CSS animations from their cascaded
// `animation-*` (`pseudo_animations`, matched by `Document::sync_animations`)
// and script effects (`animate({pseudoElement})`). Each pseudo-element is
// their target through an id from the reserved range
// `dom::events::VIEW_TRANSITION_PSEUDO_FIRST..=LAST`; `pseudo_tree` samples
// the states at their own current time on the pseudo-element's style.

/// The target id of the `kind` pseudo-element of the captured element in
/// name slot `slot` (`ViewTransitionState::pseudo_slot`); `::view-transition`
/// takes no slot. `None` past the range.
pub(crate) fn pseudo_id(slot: Option<usize>, kind: VtPseudo) -> Option<u32> {
    use crate::dom::events::{VIEW_TRANSITION_PSEUDO_FIRST as FIRST, VIEW_TRANSITION_PSEUDO_LAST as LAST};
    let index = match (kind, slot) {
        (VtPseudo::Root, _) => 0,
        (_, Some(slot)) => (slot as u64 + 1) * 8 + u64::from(kind.code()),
        (_, None) => return None,
    };
    (index <= u64::from(FIRST - LAST)).then(|| FIRST - index as u32)
}

/// The pseudo-element a target id stands for: its name slot and kind.
pub(crate) fn pseudo_of_id(id: u32) -> Option<(Option<usize>, VtPseudo)> {
    if !crate::dom::events::is_document_view_transition_pseudo(id) { return None; }
    let index = crate::dom::events::VIEW_TRANSITION_PSEUDO_FIRST - id;
    if index == 0 { return Some((None, VtPseudo::Root)); }
    let (slot, kind) = (index / 8, index % 8);
    if slot == 0 || kind == 0 || kind > VtPseudo::GroupChildren.code() { return None; }
    Some((Some(slot as usize - 1), VtPseudo::from_code(kind)))
}

/// One scoped transition's nonreused interval of pseudo target IDs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScopedPseudoTargets {
    first: u32,
    last: u32,
}

impl ScopedPseudoTargets {
    pub(crate) fn reserve(names: usize) -> Option<Self> {
        use crate::dom::events::{SCOPED_VIEW_TRANSITION_PSEUDO_FIRST as FIRST, SCOPED_VIEW_TRANSITION_PSEUDO_LAST as LAST};
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        static NEXT: AtomicU32 = AtomicU32::new(FIRST);
        let count = u32::try_from(names).ok()?.checked_mul(VtPseudo::GroupChildren.code())?.checked_add(1)?;
        let first = NEXT.fetch_update(Relaxed, Relaxed, |next|
            next.checked_sub(count).filter(|remaining| *remaining >= LAST - 1)).ok()?;
        Some(Self { first, last: first - (count - 1) })
    }

    pub(crate) fn contains(self, id: u32) -> bool {
        (self.last..=self.first).contains(&id)
    }

    pub(crate) fn target(self, slot: Option<usize>, kind: VtPseudo) -> Option<u32> {
        let offset = if kind == VtPseudo::Root {
            0
        } else {
            u32::try_from(slot?).ok()?.checked_mul(VtPseudo::GroupChildren.code())?.checked_add(kind.code())?
        };
        self.first.checked_sub(offset).filter(|id| self.contains(*id))
    }

    pub(crate) fn decode(self, id: u32) -> Option<(Option<usize>, VtPseudo)> {
        if !self.contains(id) { return None; }
        let offset = self.first - id;
        if offset == 0 { return Some((None, VtPseudo::Root)); }
        let kinds = VtPseudo::GroupChildren.code();
        Some((Some(((offset - 1) / kinds) as usize), VtPseudo::from_code((offset - 1) % kinds + 1)))
    }
}

pub(crate) fn pseudo_target_owner(doc: &Document, id: u32) -> Option<u32> {
    if crate::dom::events::is_document_view_transition_pseudo(id) {
        return doc.root_element_id();
    }
    doc.scoped_view_transition_pseudo_target(id).map(|(owner, _, _, _)| owner)
}

/// The pseudo-element selector of a target id in `doc`'s active transition
/// (`::view-transition-group(name)`), as `pseudoElement` serializes it on
/// events and effects (Web Animations 1 §6.4.3).
pub(crate) fn pseudo_selector(doc: &Document, id: u32) -> Option<String> {
    if crate::dom::events::is_scoped_view_transition_pseudo(id) {
        let (_, state, slot, kind) = doc.scoped_view_transition_pseudo_target(id)?;
        return scoped_pseudo_selector(state, slot, kind);
    }
    let (slot, kind) = pseudo_of_id(id)?;
    pseudo_selector_for_state(doc.view_transition.as_deref(), slot, kind, false)
}

pub(crate) fn scoped_pseudo_selector(state: &ViewTransitionState, slot: Option<usize>, kind: VtPseudo)
    -> Option<String>
{
    pseudo_selector_for_state(Some(state), slot, kind, true)
}

fn pseudo_selector_for_state(state: Option<&ViewTransitionState>, slot: Option<usize>,
    kind: VtPseudo, scoped: bool) -> Option<String>
{
    if kind == VtPseudo::Root { return Some(serialize_view_transition_pseudo(kind, None)); }
    let state = state?;
    let name = state.pseudo_names.get(slot?)?;
    let name = if scoped && state.named.iter().any(|capture| capture.generated_name.is_some() && &capture.name == name) {
        "match-element"
    } else {
        name.as_str()
    };
    Some(serialize_view_transition_pseudo(kind, Some(name)))
}

fn serialize_view_transition_pseudo(kind: VtPseudo, name: Option<&str>) -> String {
    let prefix = match kind {
        VtPseudo::Root => return "::view-transition".into(),
        VtPseudo::Group => "::view-transition-group",
        VtPseudo::ImagePair => "::view-transition-image-pair",
        VtPseudo::Old => "::view-transition-old",
        VtPseudo::New => "::view-transition-new",
        VtPseudo::GroupChildren => "::view-transition-group-children",
    };
    let name = super::syntax::serialize_identifier(name.expect("functional pseudo name"));
    format!("{prefix}({name})")
}

/// Parses a `pseudoElement` argument naming a view transition
/// pseudo-element (Web Animations 1 §6.4.3, css-view-transitions-1 §3.2):
/// `::view-transition` or a functional one with a `<custom-ident>`
/// (whitespace inside the parentheses allowed, a missing `)` closed at the
/// end as CSS parsing does). `None` when it names none; `Some(Err(()))`
/// when it is a view transition pseudo-element with an invalid argument.
pub(crate) fn parse_pseudo_element_argument(text: &str) -> Option<Result<(VtPseudo, Option<String>), ()>> {
    let text = text.trim();
    let rest = text.strip_prefix("::")?;
    if rest.eq_ignore_ascii_case("view-transition") { return Some(Ok((VtPseudo::Root, None))); }
    let open = rest.find('(')?;
    let kind = functional_kind(&rest[..open].to_ascii_lowercase())?;
    let inner = rest[open + 1..].strip_suffix(')').unwrap_or(&rest[open + 1..]);
    let ident = inner.trim();
    match decode_ident(ident) {
        Some(name) if !name.eq_ignore_ascii_case("none") && !ident.contains(char::is_whitespace)
            && valid_pseudo_custom_ident(ident, &name) =>
            Some(Ok((kind, Some(name)))),
        _ => Some(Err(())),
    }
}

#[derive(Clone)]
pub(crate) struct ScriptViewTransitionPseudo {
    kind: VtPseudo,
    name: Option<String>,
}

impl ScriptViewTransitionPseudo {
    pub(crate) fn parse(text: &str) -> Option<Result<Self, ()>> {
        parse_pseudo_element_argument(text).map(|parsed| parsed.map(|(kind, name)| Self { kind, name }))
    }

    pub(crate) fn selector(&self) -> String {
        serialize_view_transition_pseudo(self.kind, self.name.as_deref())
    }

    pub(crate) fn target(&self, document: &Document, owner: u32) -> Option<u32> {
        let scoped = document.root_element_id() != Some(owner);
        let state = if scoped { document.active_element_view_transition(owner)? }
            else { document.active_view_transition()? };
        if state.phase != VtPhase::Animating {
            return None;
        }
        let slot = if let Some(name) = self.name.as_deref() {
            let (position, capture) = state.named.iter().enumerate().find(|(_, capture)| capture.name == name)?;
            let present = match self.kind {
                VtPseudo::Old => capture.old_image.is_some(),
                VtPseudo::New => capture.has_new_capture(),
                VtPseudo::GroupChildren => state.named.iter().any(|child| child.group_parent == Some(position)),
                VtPseudo::Root | VtPseudo::Group | VtPseudo::ImagePair => true,
            };
            if !present { return None; }
            Some(state.pseudo_slot(name)?)
        } else {
            None
        };
        if scoped {
            document.scoped_view_transition_pseudo_id(owner, state.id, slot, self.kind)
        } else {
            pseudo_id(slot, self.kind)
        }
    }
}

/// The current state of an animation targeting a pseudo-element is
/// running or paused (Web Animations 1 §4.4.17 play states), not finished.
fn running_or_paused(state: &crate::types::AnimState, now: std::time::Instant) -> bool {
    if state.is_idle() { return false; }
    if state.animation.play_state_paused { return true; }
    let anim = &state.animation;
    let end = f64::from((anim.delay_ms + anim.duration_ms.max(0.0) * anim.iteration_count.max(0.0)).max(0.0));
    let time = state.current_time(now);
    if state.playback_rate > 0.0 { time < end } else if state.playback_rate < 0.0 { time > 0.0 } else { true }
}

/// "Handle transition frame" (css-view-transitions-1 §7.5): whether any
/// animation whose effect targets one of the transition's pseudo-elements
/// is running or paused.
pub(crate) fn has_running_or_paused_animation(doc: &Document, now: std::time::Instant) -> bool {
    doc.active_animations.iter().chain(&doc.finished_animations)
        .any(|state| crate::dom::events::is_document_view_transition_pseudo(state.element_id) && running_or_paused(state, now))
}

pub(crate) fn has_running_or_paused_scoped_animation(doc: &Document, owner: u32, id: u32,
    now: std::time::Instant) -> bool {
    doc.scoped_view_transition_targets(owner, id).is_some_and(|targets|
        doc.active_animations.iter().chain(&doc.finished_animations)
            .any(|state| targets.contains(state.element_id) && running_or_paused(state, now)))
}

/// An effect's iteration progress at local time `time_ms` (its current
/// time), or `None` outside its active interval without fill (Web
/// Animations 1 §4.8).
fn animation_progress(anim: &crate::types::ParsedAnimation, time_ms: f32) -> Option<f32> {
    use crate::types::{AnimDirection, FillMode};
    let local = time_ms - anim.delay_ms;
    let duration = anim.duration_ms.max(0.0);
    let iterations = anim.iteration_count.max(0.0);
    let active = duration * iterations;
    let directed = |iteration: f32, progress: f32| {
        let reverse = match anim.direction {
            AnimDirection::Normal => false,
            AnimDirection::Reverse => true,
            AnimDirection::Alternate => iteration as i64 % 2 == 1,
            AnimDirection::AlternateReverse => iteration as i64 % 2 == 0,
        };
        if reverse { 1.0 - progress } else { progress }
    };
    let backwards = matches!(anim.fill_mode, FillMode::Backwards | FillMode::Both);
    let forwards = matches!(anim.fill_mode, FillMode::Forwards | FillMode::Both);
    if local < 0.0 {
        return backwards.then(|| directed(0.0, 0.0));
    }
    if local >= active {
        if !forwards { return None; }
        // The end of the last iteration.
        let last = if iterations == 0.0 { 0.0 } else { (iterations - 1.0).max(0.0).floor() };
        let fraction = if iterations == 0.0 { 0.0 } else if iterations.fract() == 0.0 { 1.0 } else { iterations.fract() };
        return Some(directed(last, fraction));
    }
    if duration == 0.0 { return Some(directed(0.0, 1.0)); }
    let iteration = (local / duration).floor();
    Some(directed(iteration, (local - iteration * duration) / duration))
}

/// Resolve a pseudo animation from its capture or its declaration tree's keyframes.
fn keyframes_for(name: &str, name_scope: u32, doc: &Document, transition: &ViewTransitionState,
    capture: Option<&CapturedElement>)
    -> Option<Vec<KeyframeStop>> {
    if name.starts_with(GROUP_ANIMATION) {
        return capture.map(|capture| group_keyframes(&transition.named, capture)).filter(|stops| !stops.is_empty());
    }
    if name.starts_with(GROUP_CHILDREN_ANIMATION) {
        let old = capture?.old.as_ref()?;
        let properties = group_children_border_properties(old)
            .map(|(property, value)| (property.to_owned(), value)).collect();
        return Some(vec![KeyframeStop { offset: 0.0, properties, timing_fn: None, composition: None }]);
    }
    super::tree_scope::Keyframes::new(&doc.stylesheet.keyframes, &doc.root)
        .get(name_scope, name)
        .map(|stops| stops.as_ref().clone())
}

fn complete_pseudo_keyframes(stops: &mut Vec<KeyframeStop>, style: &ComputedStyle,
    context: crate::dom::computed_style::ComputedPropertyContext<'_>,
    composition: Option<(&AnimationComposition, &TransformSampleContext)>)
{
    // Substitution uses the sampled pseudo's cascade, which can change
    // independently of the captured geometry and animation time.
    for stop in stops.iter_mut() {
        for (_, value) in &mut stop.properties {
            if let Some(first) = super::apply::first_var_function(value) {
                *value = super::apply::resolve_substitutions_for_color_scheme(
                    value, Some(first), &style.custom_props, &style.text.color_scheme,
                );
            }
        }
    }
    // Implicit `from`/`to` keyframes take the underlying value.
    let mut names: Vec<String> = Vec::new();
    for stop in stops.iter() {
        for (property, _) in &stop.properties {
            if !names.contains(property) { names.push(property.clone()); }
        }
    }
    if let Some((composition, transform)) = composition {
        let underlying = names.iter().filter_map(|property| {
            crate::dom::computed_style::computed_property_value(style, property, context)
                .map(|value| (property.clone(), value))
        }).collect();
        crate::types::animation_runtime::compose_keyframe_stops(stops, &underlying, composition, transform);
    }
    // Neutral endpoints use the preceding style directly. Only compose the
    // authored endpoints above, since filling first would count that base twice.
    for offset in [0.0, 1.0] {
        let missing: Vec<(String, String)> = names.iter().filter(|property| !stops.iter()
            .any(|stop| stop.offset == offset && stop.properties.iter().any(|(own, _)| own == *property)))
            .filter_map(|property| crate::dom::computed_style::computed_property_value(style, property,
                crate::dom::computed_style::ComputedPropertyContext { ..context })
                .map(|value| (property.clone(), value)))
            .collect();
        if !missing.is_empty() {
            stops.push(KeyframeStop { offset, properties: missing, timing_fn: None, composition: None });
        }
    }
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
}

/// The computed keyframes of one animation on an exact document or scoped
/// transition pseudo target, including its implicit underlying endpoints.
pub(crate) fn pseudo_effect_keyframes(doc: &Document, id: u32, name: &str, name_scope: u32)
    -> Option<Vec<KeyframeStop>>
{
    let (owner, transition, scoped) = if crate::dom::events::is_scoped_view_transition_pseudo(id) {
        let (owner, transition, _, _) = doc.scoped_view_transition_pseudo_target(id)?;
        (owner, transition, true)
    } else {
        pseudo_of_id(id)?;
        (doc.root_element_id()?, doc.active_view_transition()?, false)
    };
    let mut frames = None;
    styled_tree_for_origin(doc, owner, transition, scoped, |style, _, target, capture| {
        if target == Some(id) && let Some(mut stops) = keyframes_for(name, name_scope, doc, transition, capture) {
            let context = crate::dom::computed_style::ComputedPropertyContext {
                font_px: style.font_size_px(16.0, 16.0), root_font_px: doc.root.style.font_size_px(16.0, 16.0),
                viewport_w: doc.viewport_w, viewport_h: doc.viewport_h, base_url: None,
            };
            complete_pseudo_keyframes(&mut stops, style, context, None);
            frames = Some(stops);
        }
    })?;
    frames
}

/// Samples the animations targeting pseudo-element `id` at `now` onto
/// `style`: CSS animations, then script effects, each in its composite
/// order, at its own current time.
fn animate(style: &mut ComputedStyle, id: Option<u32>, now: std::time::Instant, doc: &Document,
    transition: &ViewTransitionState, capture: Option<&CapturedElement>) {
    let Some(id) = id else { return };
    let mut states: Vec<&crate::types::AnimState> = doc.active_animations.iter().chain(&doc.finished_animations)
        .filter(|state| state.element_id == id && !state.is_idle()).collect();
    if states.is_empty() { return; }
    states.sort_by_key(|state| (state.web_animation, state.list_order));
    let context = crate::dom::computed_style::ComputedPropertyContext {
        font_px: style.font_size_px(16.0, 16.0), root_font_px: doc.root.style.font_size_px(16.0, 16.0),
        viewport_w: doc.viewport_w, viewport_h: doc.viewport_h, base_url: None,
    };
    let (width, height) = capture.and_then(CapturedElement::geometry)
        .map_or(transition.initial_size, |geometry| (geometry.width, geometry.height));
    for state in states {
        let anim = &state.animation;
        if anim.name.is_empty() || anim.name == "none" { continue; }
        let mut stops = match &state.effect_override {
            crate::types::EffectOverride::Detached => continue,
            crate::types::EffectOverride::Keyframes(stops) => stops.as_ref().clone(),
            crate::types::EffectOverride::Authored => {
                let Some(stops) = keyframes_for(&anim.name, anim.name_scope, doc, transition, capture)
                    else { continue; };
                stops
            }
        };
        let Some(progress) = animation_progress(anim, state.current_time_ms(now)) else { continue };
        let (progress, keyframe_easing) = crate::types::animation_runtime::web_effect_easing(state, progress);
        let additive = anim.composition != AnimationComposition::Replace || stops.iter().any(|stop| {
            matches!(stop.composition, Some(AnimationComposition::Add | AnimationComposition::Accumulate))
        });
        let transform = if additive {
            TransformSampleContext {
                current_color: Some(style.text.color),
                reference_w: match style.box_.width { CssLength::Px(px) => px, _ => width },
                reference_h: match style.box_.height { CssLength::Px(px) => px, _ => height },
                viewport_axes: ViewportAxes::from(style.text.writing_mode),
                lengths: TransformCtx {
                    font_px: context.font_px,
                    root_font_px: context.root_font_px,
                    viewport_w: context.viewport_w,
                    viewport_h: context.viewport_h,
                },
            }
        } else {
            TransformSampleContext::default()
        };
        complete_pseudo_keyframes(&mut stops, style, context,
            additive.then_some((&anim.composition, &transform)));
        let samples = crate::types::animation_helpers::interpolate_keyframe_stops_with_context(
            &stops, progress, keyframe_easing, &transform);
        for (property, value) in samples {
            super::apply_property(style, &property, &value);
        }
    }
}

/// Styles the pseudo-element tree of `doc`'s animating transition, calling
/// `each` on every pseudo-element's style (with its target id and capture)
/// before its children inherit from it.
fn styled_tree(doc: &Document,
    each: impl FnMut(&mut ComputedStyle, bool, Option<u32>, Option<&CapturedElement>))
    -> Option<VtTree> {
    let vt = doc.view_transition.as_deref()?;
    if vt.phase != VtPhase::Animating { return None; }
    styled_tree_for_origin(doc, doc.root_element_id()?, vt, false, each)
}

/// Prepare styles for a scoped tree after it has captured the new state.
pub(crate) fn scoped_pseudo_tree(doc: &Document, owner: u32, id: u32) -> Option<VtTree> {
    let state = doc.active_element_view_transition(owner)?;
    if state.id != id || state.phase != VtPhase::NewStateCaptured { return None; }
    styled_tree_for_origin(doc, owner, state, true, |_, _, _, _| {})
}

fn styled_tree_for_origin(doc: &Document, root_id: u32, vt: &ViewTransitionState, scoped: bool,
    mut each: impl FnMut(&mut ComputedStyle, bool, Option<u32>, Option<&CapturedElement>))
    -> Option<VtTree> {
    let root = if scoped { doc.layout_box_node(root_id) } else { doc.find_webcore(root_id) }?;
    let root_style = root.style.clone();
    let scoped_targets = scoped.then(|| doc.scoped_view_transition_targets(root_id, vt.id)).flatten();
    let target_id = |slot, kind| {
        if scoped { scoped_targets?.target(slot, kind) } else { pseudo_id(slot, kind) }
    };
    // Slot zero contains the overlay's direct children. Each capture's
    // slot contains the children of its group-children pseudo-element.
    let mut children = vec![Vec::new(); vt.named.len() + 1];
    for (index, capture) in vt.named.iter().enumerate() {
        children[capture.group_parent.map_or(0, |index| index + 1)].push(index);
    }
    let clipped_owner = if scoped {
        let (overflow_x, overflow_y) = root.used_overflow();
        (overflow_x != crate::types::Overflow::Visible || overflow_y != crate::types::Overflow::Visible)
            .then_some(CaptureSubject::Element(root_id))
    } else { None };
    let mut dynamic = super::Stylesheet::default();
    dynamic.parse_and_add(&dynamic_sheet_css(&vt.named, &children, clipped_owner));
    let shadow = if scoped {
        doc.shadow_root_host(doc.arena_root_of(root_id))
            .and_then(|host| doc.find_webcore(host)?.shadow_root.as_deref())
    } else { None };
    let author = shadow.map_or(&doc.stylesheet, |shadow| &shadow.stylesheet);
    let tree_scope = author.tree_scope;
    let mut matcher = Matcher { doc, root_id, in_shadow_tree: shadow.is_some(), cache: Default::default() };
    let rules = candidate_rules(author, &dynamic, &mut matcher, scoped);
    let flat: Vec<super::rule::CssRule> = rules.iter().map(|(_, rule)| rule.clone()).collect();
    let mut root = style_for(&rules, &flat, doc, &root_style, VtPseudo::Root, "", &[], false, tree_scope);
    let root_displayed = root_style.box_.display != Display::None && root.box_.display != Display::None;
    each(&mut root, root_displayed, target_id(None, VtPseudo::Root), None);
    let root = Arc::new(root);
    let mut pending = Vec::with_capacity(vt.named.len());
    pending.extend(children[0].iter().rev().map(|&index| (index, Arc::clone(&root), root_displayed)));
    let mut groups = Vec::with_capacity(vt.named.len());
    while let Some((index, parent, parent_displayed)) = pending.pop() {
        let capture = &vt.named[index];
        let (name, classes) = (capture.name.as_str(), capture.classes.as_slice());
        let slot = vt.pseudo_slot(name);
        let id = |kind| slot.and_then(|slot| target_id(Some(slot), kind));
        let siblings = &children[capture.group_parent.map_or(0, |index| index + 1)];
        let descendants = &children[index + 1];
        let mut group = style_for(&rules, &flat, doc, &parent, VtPseudo::Group, name, classes, siblings.len() == 1, tree_scope);
        let group_displayed = parent_displayed && group.box_.display != Display::None;
        each(&mut group, group_displayed, id(VtPseudo::Group), Some(capture));
        let mut pair = style_for(&rules, &flat, doc, &group, VtPseudo::ImagePair, name, classes, descendants.is_empty(), tree_scope);
        let pair_displayed = group_displayed && pair.box_.display != Display::None;
        each(&mut pair, pair_displayed, id(VtPseudo::ImagePair), Some(capture));
        let only = !capture.both();
        let mut image = |present: bool, kind| present.then(|| {
            let mut style = style_for(&rules, &flat, doc, &pair, kind, name, classes, only, tree_scope);
            let displayed = pair_displayed && style.box_.display != Display::None;
            each(&mut style, displayed, id(kind), Some(capture));
            VtStyled { style: Arc::new(style) }
        });
        let old = image(capture.old_image.is_some(), VtPseudo::Old);
        let new = image(capture.has_new_capture(), VtPseudo::New);
        let children = (!descendants.is_empty()).then(|| {
            let kind = VtPseudo::GroupChildren;
            let mut style = style_for(&rules, &flat, doc, &group, kind, name, classes, false, tree_scope);
            let displayed = group_displayed && style.box_.display != Display::None;
            each(&mut style, displayed, id(kind), Some(capture));
            let style = Arc::new(style);
            pending.extend(descendants.iter().rev().map(|&index| (index, Arc::clone(&style), displayed)));
            VtStyled { style }
        });
        groups.push(VtGroup { capture: index, group: VtStyled { style: Arc::new(group) },
            pair: VtStyled { style: Arc::new(pair) }, old, new, children });
    }
    Some(VtTree { root: VtStyled { style: root }, groups })
}

/// The CSS animations of the animating transition's pseudo-elements
/// (§7.3.3 "setup transition pseudo-elements", §6), as (target id,
/// animation) in tree order, for `Document::sync_animations`: only those
/// whose keyframes resolve in the capture or the shared CSS keyframe lookup.
pub(crate) fn pseudo_animations(doc: &Document) -> Vec<(u32, crate::types::ParsedAnimation)> {
    let document = doc.view_transition.as_deref().filter(|state| state.phase == VtPhase::Animating)
        .and_then(|state| Some((doc.root_element_id()?, state, false)));
    let scopes = doc.scoped_view_transition_layers().map(|(owner, state, _)| (owner, state, true));
    let mut out = Vec::new();
    for (owner, transition, scoped) in document.into_iter().chain(scopes) {
        styled_tree_for_origin(doc, owner, transition, scoped, |style, displayed, id, capture| {
            // CSS Animations 1 §2. A display:none box and its descendants
            // have no CSS animations.
            if !displayed { return; }
            let Some(id) = id else { return };
            let name_scope = super::tree_scope::of(style, super::tree_scope::ANIMATION_NAME);
            for anim in style.rare().animations.iter() {
                if anim.name.is_empty() || anim.name == "none" { continue; }
                if keyframes_for(&anim.name, name_scope, doc, transition, capture).is_none() { continue; }
                let mut anim = anim.clone();
                anim.name_scope = name_scope;
                out.push((id, anim));
            }
        });
    }
    out
}

/// Styles the pseudo-element tree of `doc`'s animating transition at
/// `now`, its animations sampled.
pub(crate) fn pseudo_tree(doc: &Document, now: std::time::Instant) -> Option<VtTree> {
    let transition = doc.view_transition.as_deref()?;
    styled_tree(doc, |style, _, id, capture| animate(style, id, now, doc, transition, capture))
}

pub(crate) fn sampled_scoped_pseudo_tree(doc: &Document, owner: u32, transition: &ViewTransitionState,
    now: std::time::Instant) -> Option<VtTree> {
    styled_tree_for_origin(doc, owner, transition, true,
        |style, _, id, capture| animate(style, id, now, doc, transition, capture))
}

/// The style of view transition pseudo-element `pseudo` (`::view-transition-new(x)`,
/// leading colons optional) of `doc`'s animating transition, for
/// `getComputedStyle(documentElement, pseudo)` (cssom-1 §9: a pseudo-element
/// that does not exist has no style).
pub(crate) fn pseudo_style(doc: &Document, pseudo: &str) -> Option<Arc<ComputedStyle>> {
    let text = format!("::{}", pseudo.trim().trim_start_matches(':'));
    let (kind, name) = parse_pseudo_element_argument(&text)?.ok()?;
    let tree = pseudo_tree(doc, crate::dom::view_transition::now())?;
    pseudo_style_in_tree(tree, doc.view_transition.as_deref()?, kind, name.as_deref())
}

pub(crate) fn pseudo_style_for_origin(doc: &Document, owner: u32, pseudo: &str) -> Option<Arc<ComputedStyle>> {
    if doc.root_element_id() == Some(owner) { return pseudo_style(doc, pseudo); }
    let transition = doc.active_element_view_transition(owner)?;
    if transition.phase != VtPhase::Animating { return None; }
    let text = format!("::{}", pseudo.trim().trim_start_matches(':'));
    let (kind, name) = parse_pseudo_element_argument(&text)?.ok()?;
    let tree = sampled_scoped_pseudo_tree(doc, owner, transition, crate::dom::view_transition::now())?;
    pseudo_style_in_tree(tree, transition, kind, name.as_deref())
}

fn pseudo_style_in_tree(tree: VtTree, vt: &ViewTransitionState, kind: VtPseudo, name: Option<&str>)
    -> Option<Arc<ComputedStyle>>
{
    if kind == VtPseudo::Root { return Some(tree.root.style); }
    let group = tree.groups.into_iter().find(|group| vt.named.get(group.capture).is_some_and(|capture|
        Some(capture.name.as_str()) == name))?;
    Some(match kind {
        VtPseudo::Group => group.group.style,
        VtPseudo::ImagePair => group.pair.style,
        VtPseudo::Old => group.old?.style,
        VtPseudo::New => group.new?.style,
        VtPseudo::GroupChildren => group.children?.style,
        VtPseudo::Root => return None,
    })
}

// ─── @view-transition (css-view-transitions-2 §3.1, §5.4) ───────────────────

/// An `@view-transition` rule: the cross-document opt-in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewTransitionRule {
    /// `navigation`: `Some(true)` for `auto`, `Some(false)` for `none`,
    /// `None` when not declared (its initial value, `none`).
    pub navigation: Option<bool>,
    /// `types`: the idents as written (escapes kept, for `cssText`), `Some`
    /// of an empty list for `none`, `None` when not declared.
    pub types: Option<Vec<String>>,
    /// The cascade layer the rule sits in (`""` when unlayered).
    pub layer: String,
    /// The `@media` blocks and link media around the rule.
    pub media_condition: super::media_query::MediaConditions,
}

/// The reserved-type selector tests cover ASCII variants of `none`
/// and `-ua-*`. See CSSWG #13141 for parse-time rejection.
fn valid_type_selector_name(name: &str) -> bool {
    !["none", "initial", "inherit", "unset", "revert", "revert-layer", "default"]
        .iter().any(|keyword| name.eq_ignore_ascii_case(keyword))
        && !name.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("-ua-"))
}

/// A comma-separated list of one or more case-sensitive type names.
pub(crate) fn type_selector_arguments(source: &str) -> Option<Vec<std::borrow::Cow<'_, str>>> {
    super::value_parse::split_top_level_commas(source).into_iter().map(|argument| {
        super::syntax::keyword_token(argument).filter(|name| valid_type_selector_name(name))
    }).collect()
}

/// A `types` value: `none` (no types) or `<custom-ident>+`, each as written.
/// `none`, `default` and the CSS-wide keywords are not types, and idents
/// starting with `-ua-` are reserved (§3.1.1; WPT `at-rule-with-types-parsing`).
fn parse_types_value(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") { return Some(Vec::new()); }
    let types = parse_class_value(value)?;
    let reserved = |raw: &String| decode_ident(raw).is_none_or(|name| name.starts_with("-ua-"));
    (!types.iter().any(reserved)).then_some(types)
}

/// Parses an `@view-transition` rule from its prelude and block. A prelude
/// drops the rule; an invalid declaration drops alone (`!important`
/// included: descriptors take none); the last valid one of each wins.
pub(crate) fn parse_view_transition_rule(prelude: &str, body: &str) -> Option<ViewTransitionRule> {
    if !prelude.trim().is_empty() { return None; }
    let mut rule = ViewTransitionRule::default();
    for declaration in super::parser::split_declarations(body) {
        let Some((descriptor, value)) = declaration.split_once(':') else { continue };
        let value = value.trim();
        match descriptor.trim().to_ascii_lowercase().as_str() {
            "navigation" => match value.to_ascii_lowercase().as_str() {
                "auto" => rule.navigation = Some(true),
                "none" => rule.navigation = Some(false),
                _ => {}
            },
            "types" => if let Some(types) = parse_types_value(value) { rule.types = Some(types) },
            _ => {}
        }
    }
    Some(rule)
}

impl ViewTransitionRule {
    /// `CSSViewTransitionRule.navigation`: `""` when not declared.
    pub fn navigation_text(&self) -> &'static str {
        match self.navigation { Some(true) => "auto", Some(false) => "none", None => "" }
    }

    /// `CSSViewTransitionRule.types`: the types, decoded.
    pub fn types_list(&self) -> Vec<String> {
        self.types.iter().flatten().filter_map(|raw| decode_ident(raw)).collect()
    }

    /// The types a resolved rule activates.
    pub(crate) fn active_types(&self) -> Vec<String> { self.types_list() }

    pub fn css_text(&self) -> String {
        let mut text = String::from("@view-transition { ");
        if self.navigation.is_some() { text += &format!("navigation: {}; ", self.navigation_text()); }
        if let Some(types) = &self.types {
            let written = if types.is_empty() { "none".to_string() } else {
                types.iter().filter_map(|raw| decode_ident(raw))
                    .map(|name| super::syntax::serialize_identifier(&name)).collect::<Vec<_>>().join(" ")
            };
            text += &format!("types: {written}; ");
        }
        text + "}"
    }
}

#[cfg(test)]
mod view_transition_rule_tests {
    use super::*;

    #[test]
    fn view_transition_rule_descriptors_parse_and_serialize() {
        let rule = parse_view_transition_rule("", "navigation: auto; types: a  b\\ c").unwrap();
        assert_eq!(rule.navigation, Some(true));
        assert_eq!(rule.types_list(), ["a", "b c"]);
        assert_eq!(rule.css_text(), "@view-transition { navigation: auto; types: a b\\ c; }");
        assert!(parse_view_transition_rule("foo", "").is_none());
        for bad in ["foo", "auto gunk", "none !important"] {
            let rule = parse_view_transition_rule("", &format!("navigation: {bad}")).unwrap();
            assert_eq!(rule.css_text(), "@view-transition { }", "{bad}");
        }
        for (types, expected) in [("nOnE", Some(vec![])), ("abc none", None), ("abc, def", None), ("dEfAuLt", None),
            ("abc -ua-x", None), ("abc -uA-x", Some(vec!["abc", "-uA-x"])), ("123", None), ("*", None)] {
            let rule = parse_view_transition_rule("", &format!("types: {types}")).unwrap();
            assert_eq!(rule.types.as_ref().map(|_| rule.types_list()),
                expected.map(|list: Vec<&str>| list.into_iter().map(String::from).collect()), "{types}");
        }
    }

    /// §7.1 "resolve @view-transition rule": the last rule in cascade order
    /// with matching media decides alone (WPT `at-rule-in-layer-cascade`,
    /// `at-rule-in-non-matching-media`, `with-types/*`).
    #[test]
    fn the_last_rule_in_cascade_order_resolves_the_opt_in() {
        let resolve = |css: &str| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.resolve_view_transition(800.0, 600.0)
        };
        assert_eq!(resolve(""), None);
        assert_eq!(resolve("@view-transition { navigation: auto; types: a b }"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(resolve("@view-transition { navigation: auto } @view-transition { navigation: none }"), None);
        assert_eq!(resolve("@view-transition { navigation: auto; types: x } @view-transition { types: y }"), None);
        assert_eq!(resolve("@view-transition { types: x } @view-transition { navigation: auto }"), Some(vec![]));
        assert_eq!(resolve("@layer a, b, c; @layer a { @view-transition { navigation: none } } \
            @layer c { @view-transition { navigation: auto } } @layer b { @view-transition { navigation: none } }"),
            Some(vec![]));
        assert_eq!(resolve("@view-transition { navigation: auto } @layer x { @view-transition { navigation: none } }"),
            Some(vec![]));
        assert_eq!(resolve("@media print { @view-transition { navigation: auto } }"), None);
        assert_eq!(resolve("@media screen { @view-transition { navigation: auto } }"), Some(vec![]));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn document_pseudo_cssom_requires_initialized_target() {
        let mut doc = crate::html::parse_html(
            "<style>:root::view-transition-group(hero) { position: fixed }</style>
            <div style='view-transition-name:hero'></div>");
        let root = doc.document_element().unwrap();
        for pseudo in ["::view-transition", "::view-transition-group(hero)", "::view-transition-old(hero)"] {
            assert_eq!(doc.computed_style_pseudo_property(root, pseudo, "position"), "");
        }
        assert!(doc.active_view_transition().is_none());
    }

    use super::*;
    use crate::css::rule::PseudoElement;

    fn rules(css: &str) -> Vec<crate::css::rule::CssRule> {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(css);
        sheet.rules
    }

    #[test]
    fn view_transition_pseudo_elements_parse_with_their_argument() {
        let sources = ["html::view-transition-group(target)", "::view-transition-old(*)", ":root::view-transition",
            "::view-transition-new(a.b.c):only-child"];
        for source in sources {
            assert_eq!(rules(&format!("{source} {{ color: red }}")).len(), 1, "{source}");
        }
        let parsed: Vec<_> = sources.iter().flat_map(|source| rules(&format!("{source} {{ color: red }}"))).collect();
        let decoded: Vec<_> = parsed.iter().map(|rule| match rule.pseudo_element {
            PseudoElement::ViewTransition(code) => decode(code),
            other => panic!("not a view transition pseudo: {other:?}"),
        }).collect();
        assert_eq!(decoded[0].kind, VtPseudo::Group);
        assert_eq!(decoded[0].arg.as_ref().unwrap().name.as_deref(), Some("target"));
        assert_eq!(decoded[1].kind, VtPseudo::Old);
        assert_eq!(decoded[1].arg.as_ref().unwrap().name, None);
        assert_eq!(decoded[2].kind, VtPseudo::Root);
        assert_eq!(decoded[3].only_child, Some(true));
        assert_eq!(decoded[3].arg.as_ref().unwrap().classes, vec!["b".to_string(), "c".to_string()]);
        // The originating element is what the rule's selector matches.
        assert_eq!(parsed[0].original_selector, "html::view-transition-group(target)");
        // A named argument outranks `*`.
        assert!(parsed[0].specificity > parsed[1].specificity);
    }

    #[test]
    fn negated_only_child_matches_only_a_pseudo_with_siblings() {
        let kind = VtPseudo::Group;
        let parsed = rules("::view-transition-group(foo):not( :only-child ) { color: red }");
        assert_eq!(parsed.len(), 1);
        let PseudoElement::ViewTransition(negated) = parsed[0].pseudo_element else { panic!() };
        let positive = encode(kind, Some("foo"), ":only-child").unwrap();
        let neutral = encode(kind, Some("foo"), "").unwrap();
        assert!(decode(negated).matches(kind, "foo", &[], false));
        assert!(!decode(negated).matches(kind, "foo", &[], true));
        assert!(decode(positive).matches(kind, "foo", &[], true));
        assert!(!decode(positive).matches(kind, "foo", &[], false));
        assert_eq!(specificity(negated), specificity(neutral) + 10);
        assert_eq!(specificity(negated), specificity(positive));
        assert_eq!(encode(kind, Some("foo"), ":not(:first-child)"), None);
    }

    #[test]
    fn invalid_view_transition_selectors_drop_the_rule() {
        for css in ["::view-transition(x) { color: red }", "::view-transition-group { color: red }",
            "::view-transition-group() { color: red }", "::view-transition-old(a b) { color: red }",
            "::view-transition-new(a):hover { color: red }", "::view-transition-group(none) { color: red }"] {
            assert!(rules(css).is_empty(), "{css}");
        }
    }

    #[test]
    fn transition_pseudo_custom_idents_reject_reserved_keywords() {
        for keyword in ["default", "initial", "inherit", "unset", "revert", "revert-layer",
            "revert-rule", "UnSeT", r"d\65 fault"]
        {
            let named = format!("::view-transition-new({keyword})");
            let class = format!("::view-transition-new(*.{keyword})");
            for selector in [&named, &class] {
                assert!(!crate::css::parse_selector(selector).valid, "{selector}");
                assert!(rules(&format!("{selector} {{ color: red }}")).is_empty(), "{selector}");
            }
            assert_eq!(parse_pseudo_element_argument(&named), Some(Err(())), "{named}");
        }

        let selector = "::view-transition-group(DefaultName.InheritClass):only-child";
        assert!(crate::css::parse_selector(selector).valid);
        assert_eq!(rules(&format!("{selector} {{ color: red }}")).len(), 1);
    }

    /// A name or any number of classes count as one type selector; `*` as
    /// nothing (WPT `class-specificity`).
    #[test]
    fn class_arguments_count_as_one_type_selector() {
        let spec = |css: &str| rules(&format!("{css} {{ color: red }}"))[0].specificity;
        let named = spec("::view-transition-old(shared)");
        assert_eq!(spec("::view-transition-old(*.a.b)"), named);
        assert_eq!(spec("::view-transition-old(*.a)"), named);
        assert!(spec("::view-transition-old(*)") < named);
    }

    #[test]
    fn escaped_names_compare_decoded() {
        let parsed = rules("::view-transition-group(first\\!) { color: red }");
        let PseudoElement::ViewTransition(code) = parsed[0].pseudo_element else { panic!() };
        assert!(decode(code).matches(VtPseudo::Group, "first!", &[], false));
        assert!(!decode(code).matches(VtPseudo::Old, "first!", &[], false));
    }
}
