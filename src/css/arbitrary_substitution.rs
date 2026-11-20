//! css-values-5 arbitrary substitution beyond plain `var()`: typed `attr()`
//! (§7.7) and `if()` (§8).
//!
//! Values holding either function go through one left-to-right walk
//! ([`Walker`]) that also replaces the `var()`s it meets, so an untaken
//! `if()` branch or an unused `attr()` fallback is never substituted (a
//! missing variable there does not make the declaration invalid at
//! computed-value time, and a cycle there is no cycle). Values with only
//! `var()` keep the existing fast paths in `apply.rs` and `cascade.rs`.
//!
//! The element whose attributes `attr()` reads, its parent's custom
//! properties (for `style(--x: inherit)`), the `@property` registrations and
//! the viewport (for `media()`) come from a per-thread [`ElementScope`] that
//! `cascade.rs::apply_cascade_node` installs; pseudo-elements are cascaded
//! inside it, so they read their originating element's attributes. Without
//! a scope every attribute is absent.
//!
//! attr() taint (§7.7.1) follows a value through custom properties: the
//! cascade records a tainted custom property in its `VarMap`
//! (`VarMap::insert_with_taint`), and a `var()` of it substitutes a wholly
//! tainted value here. An `if()` whose evaluated conditions read taint is
//! tainted as a whole. Not modelled: `if()`'s `style()` on standard
//! properties (false, as in Chrome).

use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;

use super::registered_properties::{PropertyRegistration, RegisteredValueContext};
use crate::types::var_map::VarMap;

/// What `attr()` and `if()` read from the element being styled.
#[derive(Clone)]
pub(crate) struct ElementScope {
    pub attrs: crate::dom::attrs::AttrMap,
    pub parent_vars: Option<Arc<VarMap>>,
    pub registrations: Option<Arc<super::PropertyRegistrations>>,
    pub viewport: (f32, f32),
    pub font_px: f32,
    /// The element's namespaced attributes, for a namespaced `attr()` name.
    pub namespaces: Option<Arc<crate::types::NamespaceMetadata>>,
    /// css-values-5 §9 tree-counting functions: the element's 1-based index
    /// among its element siblings and their count. `None` where the rule's
    /// tree cannot see the element's siblings (`::part()` from an outer
    /// tree), where the functions resolve to 0.
    pub tree_position: Option<(u32, u32)>,
    /// The element's inline style, or a custom property it inherits, names a
    /// tree-counting function, so its style may differ from an equal-input
    /// sibling's (read by the style cache).
    pub inline_tree_counting: bool,
    /// A tree-counting function may arrive through a `var()` (the sheet,
    /// inline style or an inherited custom property names one), so values
    /// with `var()` walk and resolve it for this element.
    pub tree_counting_vars: bool,
}

/// Interned `(namespace URI, prefix as written)` pairs named by
/// `attr(prefix|name)` (few per process).
static ATTR_NAMESPACES: std::sync::Mutex<Vec<(Arc<str>, Arc<str>)>> = std::sync::Mutex::new(Vec::new());

/// The escaped prefix the parser's namespace pass puts before a namespaced
/// `attr()` local name in the stored declaration: `\\1 <index>\\1 `,
/// which decodes to U+0001 `<index>` U+0001, a name no attribute can have
/// and no author string can produce (author-written U+0001 names are
/// neutralised by that pass and invalid elsewhere). CSSOM serialization
/// turns it back into `prefix|` ([`unmark_attr_namespaces`]).
pub(crate) fn namespace_marker(uri: &str, prefix: &str) -> String {
    let mut interned = ATTR_NAMESPACES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let index = interned.iter().position(|(known, written)| &**known == uri && &**written == prefix)
        .unwrap_or_else(|| {
            interned.push((Arc::from(uri), Arc::from(prefix)));
            interned.len() - 1
        });
    format!("\\1 {index}\\1 ")
}

/// The author's text of a stored declaration value: each namespace marker
/// becomes the `prefix|` it was written as (cssText, `getPropertyValue`).
pub(crate) fn unmark_attr_namespaces(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("\\1 ") { return std::borrow::Cow::Borrowed(text); }
    let interned = ATTR_NAMESPACES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\\1 ") {
        let after = &rest[at + 3..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let prefix = (digits > 0 && after[digits..].starts_with("\\1 "))
            .then(|| after[..digits].parse::<usize>().ok()).flatten()
            .and_then(|index| interned.get(index));
        match prefix {
            Some((_, prefix)) => {
                out.push_str(&rest[..at]);
                out.push_str(prefix);
                out.push('|');
                rest = &after[digits + 3..];
            }
            None => {
                out.push_str(&rest[..at + 3]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// `(namespace URI, local name)` of a decoded name carrying the marker.
fn namespaced_name(name: &str) -> Option<(Arc<str>, &str)> {
    let rest = name.strip_prefix('\u{1}')?;
    let (index, local) = rest.split_once('\u{1}')?;
    let uri = ATTR_NAMESPACES.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(index.parse::<usize>().ok()?)?.0.clone();
    Some((uri, local))
}

thread_local! {
    /// Innermost last; a stack so the guard itself is zero-sized (it lives
    /// in `apply_cascade_node`'s frame).
    static SCOPE: RefCell<Vec<ElementScope>> = const { RefCell::new(Vec::new()) };
}

/// Pops the scope [`enter`] pushed when dropped.
pub(crate) struct ScopeGuard(());

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        SCOPE.with(|slot| { slot.borrow_mut().pop(); });
    }
}

/// Make `scope` the element that substitutions on this thread read.
pub(crate) fn enter(scope: ElementScope) -> ScopeGuard {
    SCOPE.with(|slot| slot.borrow_mut().push(scope));
    ScopeGuard(())
}

/// The scope for `root`, only when its stylesheet or inline style holds
/// `attr()`/`if()`: other pages pay one flag test (and a byte scan of a
/// `style` attribute). Out of line to keep the cascade frame small; the
/// cascade worker thread that styles `root` installs it.
#[inline(never)]
pub(crate) fn enter_for_element(
    root: &crate::types::WebCore,
    stylesheet: &super::stylesheet::Stylesheet,
    parent: Option<&crate::types::ComputedStyle>,
    vw: f32,
    vh: f32,
) -> Option<ScopeGuard> {
    enter_for_element_at(root, stylesheet, parent, vw, vh, None)
}

/// [`enter_for_element`] for an element at 0-based `child_index` among
/// `sibling_count` element siblings, which `sibling-index()` and
/// `sibling-count()` read.
#[inline(never)]
pub(crate) fn enter_for_element_at(
    root: &crate::types::WebCore,
    stylesheet: &super::stylesheet::Stylesheet,
    parent: Option<&crate::types::ComputedStyle>,
    vw: f32,
    vh: f32,
    position: Option<(usize, usize)>,
) -> Option<ScopeGuard> {
    let inline_style = root.attributes.get("style");
    if !stylesheet.has_arbitrary_substitution && !stylesheet.has_tree_counting
        && !inline_style.is_some_and(|style| needs_element_scope("", style)) {
        return None;
    }
    // Tree-counting text can also arrive through an inherited custom
    // property (`--x: sibling-index()` on the parent), resolved where a
    // `var()` substitutes it; each `VarMap` layer caches the answer.
    let inline_tree_counting = inline_style.is_some_and(|style| contains_tree_counting(style))
        || stylesheet.has_tree_counting && parent.is_some_and(|parent| parent.custom_props.stored_value_fact(
            crate::types::var_map::StoredValueFact::MentionsTreeCounting, contains_tree_counting));
    let tree_position = position.map(|(index, count)|
        (u32::try_from(index + 1).unwrap_or(u32::MAX), u32::try_from(count.max(index + 1)).unwrap_or(u32::MAX)));
    Some(enter(ElementScope {
        tree_position,
        tree_counting_vars: stylesheet.has_tree_counting || inline_tree_counting,
        inline_tree_counting,
        // `AttrMap` and the two maps are reference-counted: no deep copies.
        attrs: root.attributes.clone_authored(),
        parent_vars: parent.map(|parent| parent.custom_props.clone()),
        registrations: Some(stylesheet.registered_properties.clone()),
        viewport: (vw, vh),
        namespaces: root.namespaces.has_namespaced_attributes().then(|| root.namespaces.clone()),
        font_px: parent.map_or(crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX,
            |parent| parent.font.font_size.resolve_vp(16.0, 16.0, 16.0, vw, vh)),
    }))
}

/// For paths that resolve one value at a time outside the element cascade
/// (`::part()`, `:host` and their pseudo-elements, keyframe values): `attr()`/`if()` read
/// from `attrs`, the element the rule styles, then `var()`, `env()` and
/// `light-dark()`. Invalid at computed-value time is `unset`. `None` when
/// `value` needs no walk, so the caller keeps its own resolver.
pub(crate) fn resolve_value_for_element(
    prop: &str,
    value: &str,
    vars: &VarMap,
    attrs: &crate::dom::attrs::AttrMap,
    color_scheme: &str,
) -> Option<String> {
    let content = prop.eq_ignore_ascii_case("content");
    if !declaration_needs_walk(value, content) && !needs_taint_walk(value, vars) { return None; }
    let _scope = (with_scope(|scope| scope.is_none_or(|scope| scope.attrs != *attrs))).then(|| {
        let (viewport, registrations) = with_scope(|scope| scope.map_or(((0.0, 0.0), None),
            |scope| (scope.viewport, scope.registrations.clone())));
        enter(ElementScope { attrs: attrs.clone(), parent_vars: None, registrations, viewport, tree_position: None,
            inline_tree_counting: false, tree_counting_vars: false,
            font_px: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX, namespaces: None })
    });
    Some(match substitute_declaration_value(value, vars, content) {
        Some(expanded) if !expanded.trim().is_empty() =>
            super::apply::resolve_var_references_for_color_scheme(&expanded, vars, color_scheme),
        _ => "unset".to_string(),
    })
}

/// css-conditional-5 §5.2 / css-values-5 §7.7: a `style()` query value's
/// `attr()` reads the query container, so its evaluation runs with the
/// container's attributes (viewport and registrations kept from the styled
/// element's scope).
pub(crate) fn enter_for_query_container(attrs: &crate::dom::attrs::AttrMap) -> ScopeGuard {
    let (viewport, registrations) = with_scope(|scope| scope.map_or(((0.0, 0.0), None),
        |scope| (scope.viewport, scope.registrations.clone())));
    enter(ElementScope { attrs: attrs.clone(), parent_vars: None, registrations, viewport, tree_position: None,
        inline_tree_counting: false, tree_counting_vars: false,
        font_px: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX, namespaces: None })
}

/// A `style()` query value with `attr()`/`if()` substituted against the
/// installed scope (the query container); `None` when it is invalid at
/// computed-value time. Values without either function are returned as is.
pub(crate) fn substitute_query_value<'a>(value: &'a str, vars: &VarMap) -> Option<std::borrow::Cow<'a, str>> {
    if !contains_attr_or_if(value) { return Some(std::borrow::Cow::Borrowed(value)); }
    substitute_declaration_value(value, vars, false).map(std::borrow::Cow::Owned)
}

/// Whether an element scope is installed: only when the stylesheet or the
/// element's inline style holds a function that reads the element.
fn scope_active() -> bool {
    SCOPE.with(|slot| !slot.borrow().is_empty())
}

/// Whether the element being styled reads its sibling position: a matched
/// rule (`stylesheet.has_tree_counting` first) or its inline style uses
/// `sibling-index()`/`sibling-count()`. The style cache's key has no
/// position, so such an element is neither stored nor looked up.
pub(crate) fn element_reads_tree_position(stylesheet: &super::stylesheet::Stylesheet,
    rules: impl IntoIterator<Item = usize>) -> bool {
    (stylesheet.has_tree_counting && rules.into_iter().any(|index| stylesheet.rule_uses_tree_counting(index)))
        || with_scope(|scope| scope.is_some_and(|scope| scope.inline_tree_counting))
}

fn with_scope<R>(f: impl FnOnce(Option<&ElementScope>) -> R) -> R {
    SCOPE.with(|slot| f(slot.borrow().last()))
}

fn attribute(name: &str) -> Option<String> {
    with_scope(|scope| {
        let scope = scope?;
        if let Some((uri, local)) = namespaced_name(name) {
            return scope.namespaces.as_ref()?.attribute_value(&scope.attrs, Some(&uri), local).map(str::to_string);
        }
        let attrs = &scope.attrs;
        // HTML lower-cases attribute names when parsing (as in content's attr()).
        attrs.get(name).or_else(|| name.bytes().any(|byte| byte.is_ascii_uppercase())
            .then(|| attrs.get(name.to_ascii_lowercase().as_str())).flatten()).cloned()
    })
}

fn mentions(value: &str, function: &[u8]) -> bool {
    value.as_bytes().windows(function.len())
        .any(|part| part[0] | 0x20 == function[0] && part.eq_ignore_ascii_case(function))
        || value.contains('\\')
}

pub(crate) fn contains_attr_function(value: &str) -> bool {
    mentions(value, b"attr(") && super::syntax::find_function(value, "attr").is_some()
}

pub(crate) fn contains_if_function(value: &str) -> bool {
    mentions(value, b"if(") && super::syntax::find_function(value, "if").is_some()
}

/// Whether `value` holds `attr()` or `if()`, so it substitutes at
/// computed-value time.
/// Viewport axes (width | height) an `if()` with a `media()` test reads:
/// the value must be recomputed when either viewport dimension changes.
/// Only the axes the value's text names count (`width`/`height`; `aspect-ratio`
/// and `orientation` read both); a query such as `prefers-color-scheme`
/// reads neither, so a resize leaves it alone. Over-marking on other text
/// that happens to say `width` is harmless.
pub(crate) fn if_media_axes(value: &str) -> u8 {
    if value.len() <= 9 || !mentions(value, b"media(") || !contains_if_function(value) { return 0; }
    let lower = value.to_ascii_lowercase();
    if lower.contains("aspect-ratio") || lower.contains("orientation") { return 3; }
    u8::from(lower.contains("width")) | (u8::from(lower.contains("height")) << 1)
}

pub(crate) fn contains_attr_or_if(value: &str) -> bool {
    contains_attr_function(value) || contains_if_function(value)
}

/// Whether an ordinary property's `value` needs [`Walker`]: any `if()`, or an
/// `attr()` outside `content` (where untyped `attr()` keeps its box-generation
/// path, which also serves pseudo-element style sharing) or a typed one there.
pub(crate) fn declaration_needs_walk(value: &str, content: bool) -> bool {
    if contains_if_function(value) || (scope_active() && (contains_tree_counting(value)
        || value.contains("var(") && with_scope(|scope| scope.is_some_and(|scope| scope.tree_counting_vars)))) {
        return true;
    }
    if !contains_attr_function(value) { return false; }
    !content || attr_functions(value).any(|body| !untyped_attr(body))
}

fn attr_functions(value: &str) -> impl Iterator<Item = &str> {
    let mut rest = value;
    std::iter::from_fn(move || {
        let (_, body_start) = super::syntax::find_function(rest, "attr")?;
        let (body, end) = super::syntax::function_body(rest, body_start)
            .unwrap_or((&rest[body_start..], rest.len()));
        rest = &rest[end..];
        Some(body)
    })
}

/// Whether a declaration reads [`ElementScope`]; `content`'s untyped
/// `attr()` resolves at box generation, so it does not.
pub(crate) fn needs_element_scope(prop: &str, value: &str) -> bool {
    (contains_attr_or_if(value) && !(prop == "content" && legacy_content_attr_only(value)))
        || contains_tree_counting(value)
}

/// css-values-5 §9: whether `value` names `sibling-index()` or
/// `sibling-count()` (outside strings). A byte test first, so other values
/// pay one scan for `sibling-`.
pub(crate) fn contains_tree_counting(value: &str) -> bool {
    value.len() >= 15 && mentions(value, b"sibling-")
        && tree_counting_functions(value).next().is_some()
}

/// Each tree-counting function in `value`: its byte range, whether it is
/// `sibling-count()`, and whether its argument list is empty (the grammar
/// takes none).
fn tree_counting_functions(value: &str) -> impl Iterator<Item = (Range<usize>, bool, bool)> + '_ {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let rest = value.get(offset..)?;
        let index = super::syntax::find_function(rest, "sibling-index");
        let count = super::syntax::find_function(rest, "sibling-count");
        let ((start, body_start), is_count) = match (index, count) {
            (Some(i), Some(c)) => if c.0 < i.0 { (c, true) } else { (i, false) },
            (Some(i), None) => (i, false),
            (None, Some(c)) => (c, true),
            (None, None) => return None,
        };
        let (body, end) = super::syntax::function_body(rest, body_start)
            .unwrap_or((&rest[body_start..], rest.len()));
        let range = offset + start..offset + end;
        offset += end;
        Some((range, is_count, body.trim().is_empty()))
    })
}

/// `value` with each tree-counting function replaced by `index`/`count`;
/// `None` when one takes arguments (invalid at parse time).
fn replace_tree_counting(value: &str, index: u32, count: u32) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut last = 0;
    for (range, is_count, empty) in tree_counting_functions(value) {
        if !empty { return None; }
        out.push_str(&value[last..range.start]);
        out.push_str(&if is_count { count } else { index }.to_string());
        last = range.end;
    }
    out.push_str(&value[last..]);
    Some(out)
}

/// The value the parse-time grammar checks for a declaration holding
/// tree-counting functions: each one is an `<integer>` (css-values-5 §9),
/// so the value is checked with `1` in its place. `None` when a function
/// has arguments, which makes the declaration invalid.
pub(crate) fn tree_counting_parse_placeholder(value: &str) -> Option<String> {
    replace_tree_counting(value, 1, 1)
}

/// `value` with its tree-counting functions resolved for the element in
/// scope: its 1-based sibling index and its parent's element-child count,
/// or 0 when the rule's tree cannot see its siblings (css-values-5 §9).
pub(crate) fn resolve_tree_counting(value: &str) -> std::borrow::Cow<'_, str> {
    if !contains_tree_counting(value) { return std::borrow::Cow::Borrowed(value); }
    let (index, count) = with_scope(|scope| scope.and_then(|scope| scope.tree_position)).unwrap_or((0, 0));
    match replace_tree_counting(value, index, count) {
        Some(text) => std::borrow::Cow::Owned(text),
        None => std::borrow::Cow::Borrowed(value),
    }
}

/// A `content` value whose only substitution functions are untyped `attr()`,
/// which content's own resolver handles (also for pseudo-element sharing).
pub(crate) fn legacy_content_attr_only(value: &str) -> bool {
    contains_attr_function(value) && !contains_if_function(value)
        && !super::apply::contains_var_function(value)
        && !super::apply::contains_env_function(value)
        && !super::apply::contains_light_dark_function(value)
        && attr_functions(value).all(untyped_attr)
}

/// `attr(name)` / `attr(name raw-string)`, which produce a string.
fn untyped_attr(body: &str) -> bool {
    let head = super::apply::split_top_level_comma(body).map_or(body, |(head, _)| head);
    let tokens = super::syntax::split_component_tokens(head);
    // A namespaced name needs the element's namespace metadata (the walk).
    if tokens.first().and_then(|name| super::syntax::keyword_token(name))
        .is_some_and(|name| name.starts_with('\u{1}')) { return false; }
    match tokens.as_slice() {
        [_] => true,
        [_, kind] => super::syntax::keyword_eq(kind, "raw-string"),
        _ => false,
    }
}

/// Parse-time validity (css-values-5 §7.1: a declaration holding an
/// arbitrary substitution function is valid unless its arguments are
/// malformed). `None` when `value` has neither function.
pub(crate) fn parse_time_validity(value: &str) -> Option<bool> {
    if !contains_attr_or_if(value) { return None; }
    // An `!` or `;` at top level breaks `<declaration-value>`.
    if super::syntax::top_level_delimiters(value, b';').next().is_some()
        || super::syntax::top_level_delimiters(value, b'!').next().is_some() {
        return Some(false);
    }
    for body in attr_functions(value) {
        let head = super::apply::split_top_level_comma(body).map_or(body, |(head, _)| head);
        // A `var()` may supply the name and type; it is checked once substituted.
        if super::apply::contains_var_function(head) { continue; }
        let tokens = super::syntax::split_component_tokens(head);
        let Some(name) = tokens.first() else { return Some(false) };
        // U+0001 starts the parser's namespace marker (`namespace_marker`),
        // added only after validation: an author-written one (`attr(\1 0\1 x)`)
        // is invalid, so no author string can name a namespaced attribute.
        // (No attribute name can hold U+0001 either: XML names exclude it and
        // `setAttribute` rejects it.)
        match super::syntax::keyword_token(name) {
            None => return Some(false),
            Some(name) if name.contains('\u{1}') => return Some(false),
            Some(_) => {}
        }
        match tokens.len() {
            1 => {}
            2 => if parse_attr_type(tokens[1]).is_none() { return Some(false); },
            _ => return Some(false),
        }
    }
    Some(true)
}

#[derive(Clone)]
enum AttrType {
    /// No type, or `raw-string`: a CSS string.
    String,
    /// `number`.
    Number,
    /// A dimension unit or `%`; unknown units fail at computed-value time.
    Unit(String),
    /// `type(<syntax>)`; `None` when the syntax is not valid for `attr()`.
    Syntax(Option<Box<PropertyRegistration>>),
}

/// The `<attr-type>` grammar; `None` is a parse error.
fn parse_attr_type(token: &str) -> Option<AttrType> {
    let token = token.trim();
    if token == "%" { return Some(AttrType::Unit("%".into())); }
    if let Some(keyword) = super::syntax::keyword_token(token) {
        return Some(if keyword.eq_ignore_ascii_case("raw-string") { AttrType::String }
            else if keyword.eq_ignore_ascii_case("number") { AttrType::Number }
            else { AttrType::Unit(keyword.to_ascii_lowercase()) });
    }
    let (_, body_start) = super::syntax::find_function(token, "type").filter(|(start, _)| *start == 0)?;
    let (body, end) = super::syntax::function_body(token, body_start)
        .unwrap_or((&token[body_start..], token.len()));
    if end != token.len() { return None; }
    let syntax = body.trim();
    // `<url>` is not allowed in attr()'s type (css-values-5 §7.7 security).
    if syntax.contains("<url>") { return Some(AttrType::Syntax(None)); }
    super::registered_properties::attr_type_matcher(syntax).map(|matcher| AttrType::Syntax(Some(Box::new(matcher))))
}

const ATTR_UNITS: &[&str] = &[
    "px", "em", "ex", "cap", "ch", "ic", "rem", "rex", "rcap", "rch", "ric", "lh", "rlh", "vw", "vh", "vi",
    "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin",
    "lvmax", "dvw", "dvh", "dvi", "dvb", "dvmin", "dvmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax", "cm",
    "mm", "q", "in", "pt", "pc", "deg", "grad", "rad", "turn", "s", "ms", "hz", "khz", "dpi", "dpcm", "dppx",
    "x", "fr", "%",
];

/// The attribute is one `<number-token>`.
fn number_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let numbers = super::syntax::numeric_components(value);
    let [number] = numbers.as_slice() else { return None };
    (number.unit.is_empty() && number.range == (0..value.len())).then_some(value)
}

fn quote_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push('\u{fffd}'),
            ch if ch.is_control() => out.push_str(&format!("\\{:x} ", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The attribute value is a well-formed `<declaration-value>`: balanced, no
/// bad strings, no top-level `;` or `!`.
fn well_formed(value: &str) -> bool {
    let wrapped = format!("x({value})");
    super::syntax::function_body(&wrapped, 2).is_some_and(|(_, end)| end == wrapped.len())
        && super::syntax::top_level_delimiters(value, b';').next().is_none()
        && super::syntax::top_level_delimiters(value, b'!').next().is_none()
}

/// A substitution result and the byte ranges that came from attributes.
#[derive(Default)]
pub(super) struct Substituted {
    pub(super) text: String,
    taint: Vec<Range<usize>>,
}

impl Substituted {
    fn plain(text: String) -> Self { Self { text, taint: Vec::new() } }
    fn tainted(text: String) -> Self {
        let taint = if text.is_empty() { Vec::new() } else { vec![0..text.len()] };
        Self { text, taint }
    }
}

#[derive(Default)]
struct Writer {
    out: super::syntax::ComponentWriter,
    taint: Vec<Range<usize>>,
}

impl Writer {
    fn source(&mut self, text: &str) { self.out.push(text); }
    fn substituted(&mut self, value: Substituted) {
        let before = self.out.len();
        self.out.push(&value.text);
        // A `/**/` separator may precede the pushed text.
        let offset = self.out.len() - value.text.len();
        debug_assert!(offset >= before);
        self.taint.extend(value.taint.into_iter().map(|range| range.start + offset..range.end + offset));
    }
    fn finish(self) -> Substituted { Substituted { text: self.out.finish(), taint: self.taint } }
}

const MAX_DEPTH: usize = 64;

/// One arbitrary-substitution walk. `var` answers a custom property's
/// computed value (`None` is the guaranteed-invalid value, including a
/// cycle), `parent` the parent element's.
pub(super) struct Walker<'a> {
    pub(super) var: &'a mut dyn FnMut(&str) -> Option<String>,
    pub(super) parent: &'a dyn Fn(&str) -> Option<String>,
    pub(super) registrations: Option<&'a super::PropertyRegistrations>,
    pub(super) context: RegisteredValueContext,
    /// Whether a variable `var` answers is attr()-tainted. `None` when the
    /// caller tracks variable taint itself (the custom-property cascade).
    pub(super) var_tainted: Option<&'a dyn Fn(&str) -> bool>,
    /// An evaluated `if()` condition read a tainted value.
    condition_tainted: bool,
    /// Leave untyped `attr()` for `content`'s own resolver.
    pub(super) keep_untyped_attr: bool,
    attr_stack: Vec<String>,
    /// An `attr()` whose attribute re-entered itself: every `attr()` between
    /// the two fails without its fallback; the outer one takes its fallback
    /// (WPT attr-cycle "cycle within attributes").
    attr_cycle: Option<String>,
    depth: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Function { Var, Attr, If }

impl<'a> Walker<'a> {
    pub(super) fn new(
        var: &'a mut dyn FnMut(&str) -> Option<String>,
        parent: &'a dyn Fn(&str) -> Option<String>,
        registrations: Option<&'a super::PropertyRegistrations>,
        context: RegisteredValueContext,
    ) -> Self {
        Self { var, parent, registrations, context, var_tainted: None, condition_tainted: false,
            keep_untyped_attr: false, attr_stack: Vec::new(), attr_cycle: None, depth: 0 }
    }

    fn next_function(value: &str) -> Option<(Function, usize, usize)> {
        let mut best: Option<(Function, usize, usize)> = None;
        for (function, name, bytes) in [(Function::Var, "var", &b"var("[..]), (Function::Attr, "attr", &b"attr("[..]),
            (Function::If, "if", &b"if("[..])] {
            if !mentions(value, bytes) { continue; }
            if let Some((start, body_start)) = super::syntax::find_function(value, name)
                && best.is_none_or(|(_, best_start, _)| start < best_start) {
                best = Some((function, start, body_start));
            }
        }
        best
    }

    /// Substitute every `var()`, `attr()` and `if()` in `value`; `None` when
    /// the value is invalid at computed-value time.
    pub(super) fn substitute(&mut self, value: &str) -> Option<Substituted> {
        if self.depth >= MAX_DEPTH { return None; }
        self.depth += 1;
        let result = self.substitute_inner(value);
        self.depth -= 1;
        result
    }

    fn substitute_inner(&mut self, value: &str) -> Option<Substituted> {
        let mut out = Writer::default();
        let mut rest = value;
        while let Some((function, start, body_start)) = Self::next_function(rest) {
            let (body, end) = super::syntax::function_body(rest, body_start)
                .unwrap_or((&rest[body_start..], rest.len()));
            out.source(&rest[..start]);
            match function {
                Function::Var => out.substituted(self.var_function(body)?),
                Function::Attr if self.keep_untyped_attr && untyped_attr(body) => out.source(&rest[start..end]),
                Function::Attr => out.substituted(self.attr_function(body)?),
                Function::If => out.substituted(self.if_function(body)?),
            }
            rest = &rest[end..];
        }
        out.source(rest);
        Some(out.finish())
    }

    fn var_function(&mut self, body: &str) -> Option<Substituted> {
        let (name, fallback) = super::apply::split_top_level_comma(body)
            .map_or((body, None), |(name, fallback)| (name, Some(fallback)));
        let name = self.substitute(name)?;
        if let Some(name) = super::apply::variable_name(&name.text)
            && let Some(value) = (self.var)(name.as_ref()) {
            let tainted = self.var_tainted.is_some_and(|tainted| tainted(name.as_ref()));
            return Some(if tainted { Substituted::tainted(value) } else { Substituted::plain(value) });
        }
        self.substitute(fallback?)
    }

    fn attr_function(&mut self, body: &str) -> Option<Substituted> {
        let (head, fallback) = super::apply::split_top_level_comma(body)
            .map_or((body, None), |(head, fallback)| (head, Some(fallback)));
        let head = self.substitute(head)?.text;
        let tokens = super::syntax::split_component_tokens(&head);
        let name = super::syntax::keyword_token(tokens.first()?)?.into_owned();
        let kind = match tokens.len() {
            1 => AttrType::String,
            2 => parse_attr_type(tokens[1])?,
            _ => return None,
        };
        let raw = attribute(&name);
        if let Some(value) = self.typed_attribute(&name, &kind, raw) {
            return Some(value);
        }
        if self.attr_cycle.is_some() { return None; }
        match fallback {
            Some(fallback) => self.substitute(fallback),
            // An absent untyped attribute is the empty string.
            None if matches!(kind, AttrType::String) => Some(Substituted::plain("\"\"".into())),
            None => None,
        }
    }

    fn typed_attribute(&mut self, name: &str, kind: &AttrType, raw: Option<String>) -> Option<Substituted> {
        let raw = raw?;
        match kind {
            AttrType::String => Some(Substituted::tainted(quote_string(&raw))),
            AttrType::Number => Some(Substituted::tainted(number_token(&raw)?.to_string())),
            AttrType::Unit(unit) => {
                if !ATTR_UNITS.contains(&unit.as_str()) { return None; }
                Some(Substituted::tainted(format!("{}{unit}", number_token(&raw)?)))
            }
            AttrType::Syntax(matcher) => {
                let matcher = matcher.as_deref()?;
                if !well_formed(&raw) { return None; }
                if self.attr_stack.iter().any(|open| open == name) {
                    self.attr_cycle = Some(name.to_string());
                    return None;
                }
                self.attr_stack.push(name.to_string());
                let substituted = self.substitute(&raw);
                self.attr_stack.pop();
                if self.attr_cycle.as_deref() == Some(name) { self.attr_cycle = None; }
                let substituted = substituted?;
                let value = substituted.text.trim();
                if value.is_empty() && matcher.syntax != "*" { return None; }
                if matcher.syntax != "*" {
                    if super::rule::css_wide_keyword(value).is_some() { return None; }
                    matcher.compute(value, self.context)?;
                }
                Some(Substituted::tainted(value.to_string()))
            }
        }
    }

    fn if_function(&mut self, body: &str) -> Option<Substituted> {
        let mut start = 0;
        let mut ends: Vec<usize> = super::syntax::top_level_delimiters(body, b';').collect();
        ends.push(body.len());
        let mut branches = Vec::new();
        for end in ends {
            let branch = &body[start..end];
            start = (end + 1).min(body.len());
            if branch.trim().is_empty() { continue; }
            let colon = super::syntax::top_level_delimiters(branch, b':').next()?;
            branches.push((&branch[..colon], &branch[colon + 1..]));
        }
        // §7.7.1: a branch chosen by a condition that read attr()-tainted
        // values is tainted as a whole (WPT attr-security-if).
        let outer_tainted = std::mem::replace(&mut self.condition_tainted, false);
        for (condition, value) in branches {
            let matched = if super::syntax::keyword_eq(condition.trim(), "else") { true }
                else { self.condition(condition).unwrap_or(false) };
            if matched {
                let tainted = std::mem::replace(&mut self.condition_tainted, outer_tainted);
                let mut result = self.substitute(value)?;
                if tainted && !result.text.is_empty() { result.taint = vec![0..result.text.len()]; }
                // Whitespace after the `:` separates grammar tokens; trailing
                // whitespace belongs to the `<declaration-value>` (WPT
                // if-conditionals: `if( style( --x : 3 ) : true_value )`
                // gives `true_value `).
                let trimmed = result.text.trim_start();
                if trimmed.len() != result.text.len() {
                    let lead = result.text.len() - trimmed.len();
                    result.text = trimmed.to_string();
                    let len = result.text.len();
                    result.taint = result.taint.into_iter()
                        .map(|range| range.start.saturating_sub(lead).min(len)..range.end.saturating_sub(lead).min(len))
                        .filter(|range| !range.is_empty()).collect();
                }
                return Some(result);
            }
        }
        self.condition_tainted = outer_tainted;
        Some(Substituted::default())
    }

    /// `<if-condition>`; `None` for an invalid one (which is false).
    fn condition(&mut self, source: &str) -> Option<bool> {
        let tokens = super::syntax::split_component_tokens(source);
        match tokens.as_slice() {
            [] => None,
            [single] => self.test(single),
            [not, test] if super::syntax::keyword_eq(not, "not") => self.test(test).map(|value| !value),
            [first, rest @ ..] => {
                let op = rest.first()?;
                let all = if super::syntax::keyword_eq(op, "and") { true }
                    else if super::syntax::keyword_eq(op, "or") { false } else { return None };
                if rest.len() % 2 != 0 { return None; }
                let mut result = self.test(first)?;
                for pair in rest.chunks(2) {
                    if !super::syntax::keyword_eq(pair[0], if all { "and" } else { "or" }) { return None; }
                    if result != all { break; }
                    let next = self.test(pair[1])?;
                    result = if all { result && next } else { result || next };
                }
                Some(result)
            }
        }
    }

    fn test(&mut self, component: &str) -> Option<bool> {
        let component = component.trim();
        if component.starts_with('(') {
            let inner = component.strip_prefix('(')?.strip_suffix(')')?;
            return self.condition(inner);
        }
        let (name, body_start, function) = super::syntax::name_token(component)?;
        if !function { return None; }
        let (body, end) = super::syntax::function_body(component, body_start)
            .unwrap_or((&component[body_start..], component.len()));
        if end != component.len() { return None; }
        if name.eq_ignore_ascii_case("style") {
            Some(self.style_query(body))
        } else if name.eq_ignore_ascii_case("media") {
            let (width, height) = with_scope(|scope| scope.map_or((0.0, 0.0), |scope| scope.viewport));
            // `media(<media-feature>)` names a bare feature (`width > 1px`).
            let body = body.trim();
            let bare_feature = !body.starts_with('(') && [b':', b'<', b'>', b'=']
                .iter().any(|&delimiter| super::syntax::top_level_delimiters(body, delimiter).next().is_some());
            let condition = if bare_feature { format!("({body})") } else { body.to_string() };
            Some(super::media_query::evaluate_media(&condition, width, height))
        } else if name.eq_ignore_ascii_case("supports") {
            let body = body.trim();
            let condition = if !body.starts_with('(')
                && super::syntax::top_level_delimiters(body, b':').next().is_some() {
                format!("({body})")
            } else { body.to_string() };
            Some(super::parser::supports_condition_matches(&condition))
        } else {
            Some(false)
        }
    }

    /// `style()`'s `<style-query>` against this element's custom properties.
    fn style_query(&mut self, source: &str) -> bool {
        let source = source.trim();
        let tokens = super::syntax::split_component_tokens(source);
        fn block(token: &str) -> Option<&str> {
            token.strip_prefix('(')?.strip_suffix(')')
        }
        match tokens.as_slice() {
            [single] if single.starts_with('(') => block(single).is_some_and(|inner| self.style_query(inner)),
            [not, test] if super::syntax::keyword_eq(not, "not") =>
                block(test).is_some_and(|inner| !self.style_query(inner)),
            [first, op, ..] if super::syntax::keyword_eq(op, "and") || super::syntax::keyword_eq(op, "or") => {
                let all = super::syntax::keyword_eq(op, "and");
                if tokens.len() % 2 == 0 { return false; }
                let mut result = block(first).is_some_and(|inner| self.style_query(inner));
                for pair in tokens[1..].chunks(2) {
                    if !super::syntax::keyword_eq(pair[0], if all { "and" } else { "or" }) { return false; }
                    if result != all { break; }
                    let next = block(pair[1]).is_some_and(|inner| self.style_query(inner));
                    result = if all { result && next } else { result || next };
                }
                result
            }
            _ => self.style_feature(source),
        }
    }

    fn style_feature(&mut self, source: &str) -> bool {
        let (name, wanted) = match super::syntax::top_level_delimiters(source, b':').next() {
            Some(colon) => (&source[..colon], Some(source[colon + 1..].trim())),
            None => (source, None),
        };
        let Some(name) = super::syntax::keyword_token(name).filter(|name| name.starts_with("--") && name.len() > 2)
        else { return false };
        let name = name.into_owned();
        let registration = self.registrations.and_then(|registrations| registrations.get(&name))
            .filter(|registration| registration.syntax != "*");
        let initial = registration.and_then(|registration| registration.computed_initial(self.context));
        let actual = (self.var)(&name).map(|value| value.trim().to_string());
        if actual.is_some() && self.var_tainted.is_some_and(|tainted| tainted(&name)) { self.condition_tainted = true; }
        let Some(wanted) = wanted else {
            return actual.is_some() && actual != initial;
        };
        let wanted = wanted.len().checked_sub("!important".len())
            .filter(|&at| wanted.is_char_boundary(at) && wanted[at..].eq_ignore_ascii_case("!important"))
            .map_or(wanted, |at| wanted[..at].trim_end());
        let parent = || (self.parent)(&name).map(|value| value.trim().to_string())
            .or_else(|| initial.clone());
        match super::rule::css_wide_keyword(wanted) {
            Some("initial") => return actual == initial,
            Some("inherit") => return actual == parent(),
            Some("unset") => return if registration.is_none_or(|registration| registration.inherits) {
                actual == parent()
            } else { actual == initial },
            Some(_) => return false,
            None => {}
        }
        let Some(wanted) = self.substitute(wanted) else { return false };
        if !wanted.taint.is_empty() { self.condition_tainted = true; }
        let wanted = wanted.text.trim();
        match registration {
            Some(registration) => registration.compute(wanted, self.context)
                .is_some_and(|wanted| actual.as_deref() == Some(wanted.trim())),
            None => actual.as_deref() == Some(wanted),
        }
    }
}

/// URL-bearing constructs whose text overlaps attribute-derived ranges make
/// the value invalid (css-values-5 §7.7.1 security).
fn taints_url(value: &Substituted) -> bool {
    if value.taint.is_empty() { return false; }
    let text = value.text.as_str();
    let overlaps = |range: Range<usize>| value.taint.iter().any(|taint| taint.start < range.end && range.start < taint.end);
    for name in ["url", "src", "image", "image-set", "-webkit-image-set", "cross-fade"] {
        let mut offset = 0;
        while let Some((start, body_start)) = super::syntax::find_function(&text[offset..], name) {
            let end = super::syntax::function_body(&text[offset..], body_start)
                .map_or(text.len(), |(_, end)| offset + end);
            if overlaps(offset + start..end) { return true; }
            offset += body_start;
        }
    }
    // Unquoted `url(...)` tokens are not function tokens.
    let lower = text.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(found) = lower[offset..].find("url(") {
        let start = offset + found;
        let end = lower[start..].find(')').map_or(text.len(), |end| start + end + 1);
        if overlaps(start..end) { return true; }
        offset = start + 4;
    }
    false
}

/// Substitute an ordinary property's declaration value (`content`: untyped
/// `attr()` stays for its own resolver) with the element's variables `vars`.
/// `None` when it is invalid at computed-value time.
pub(super) fn substitute_declaration_value(value: &str, vars: &VarMap, content: bool) -> Option<String> {
    let (parent_vars, registrations, font_px) = with_scope(|scope| scope.map_or((None, None, None), |scope|
        (scope.parent_vars.clone(), scope.registrations.clone(), Some(scope.font_px))));
    let mut context = RegisteredValueContext::default();
    if let Some(font_px) = font_px { context.font = font_px; }
    if let Some((width, height)) = with_scope(|scope| scope.map(|scope| scope.viewport)) {
        context.width = width;
        context.height = height;
    }
    let mut var = |name: &str| vars.get(name).cloned();
    let parent = |name: &str| parent_vars.as_ref().and_then(|vars| vars.get(name).cloned());
    let tainted = |name: &str| vars.is_tainted(name);
    let mut walker = Walker::new(&mut var, &parent, registrations.as_deref(), context);
    walker.keep_untyped_attr = content;
    if vars.has_taint() { walker.var_tainted = Some(&tainted); }
    let result = walker.substitute(value)?;
    if taints_url(&result) { return None; }
    // css-values-5 §9: tree-counting functions, written here or brought in
    // by a `var()` the walk replaced, are the element's integers.
    Some(match resolve_tree_counting(&result.text) {
        std::borrow::Cow::Owned(text) => text,
        std::borrow::Cow::Borrowed(_) => result.text,
    })
}

/// Substitute a custom property's value. `var` resolves other custom
/// properties (reporting cycles), `parent` reads the inherited ones. The
/// flag says whether `attr()` (or an `if()` condition reading it) put
/// attr()-tainted text in the value; the taint of the variables `var`
/// answers is the caller's to track.
pub(super) fn substitute_custom_value_tainted(
    value: &str,
    var: &mut dyn FnMut(&str) -> Option<String>,
    parent: &dyn Fn(&str) -> Option<String>,
    registrations: Option<&super::PropertyRegistrations>,
    context: RegisteredValueContext,
) -> Option<(String, bool)> {
    Walker::new(var, parent, registrations, context).substitute(value)
        .map(|result| (result.text, !result.taint.is_empty()))
}

/// A value that reads custom properties of a scope holding attr()-tainted
/// ones takes the arbitrary-substitution walk, which carries the taint into
/// the URL check (`var()`-only values otherwise skip it).
pub(super) fn needs_taint_walk(value: &str, vars: &VarMap) -> bool {
    vars.has_taint() && super::apply::contains_var_function(value)
}

#[cfg(test)]
#[path = "../tests/test_arbitrary_substitution.rs"]
mod tests;
