//! Stylesheet-local namespace declarations and compiled expanded-name filters.

use std::collections::HashMap;
use super::super::syntax;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NamespaceConstraint {
    Any,
    None,
    Uri(String),
}

impl NamespaceConstraint {
    pub(crate) fn uri(uri: String) -> Self {
        if uri.is_empty() { Self::None } else { Self::Uri(uri) }
    }
}

/// Stylesheet-local definitions that condition and selector parsing read:
/// `@namespace` prefixes and, since they follow the same per-sheet scoping,
/// the `@supports-condition` named conditions (css-conditional-5 §8).
#[derive(Clone, Debug, Default)]
pub(crate) struct NamespaceBindings {
    pub(crate) default: Option<NamespaceConstraint>,
    prefixes: HashMap<String, NamespaceConstraint>,
    /// Named supports conditions defined so far, with their evaluated result.
    supports_conditions: HashMap<String, bool>,
}

impl NamespaceBindings {
    pub(crate) fn resolve(&self, prefix: &str) -> Option<NamespaceConstraint> {
        self.prefixes.get(prefix).cloned()
    }

    /// Whether `<supports-condition-name>` `name` is defined and supported;
    /// an undefined name is not supported (css-conditional-5 §2).
    pub(crate) fn supports_condition(&self, name: &str) -> bool {
        self.supports_conditions.get(name).copied().unwrap_or(false)
    }

    /// Record `@supports-condition` `name`; a later definition replaces an
    /// earlier one (css-conditional-5 §8: the last in document order wins).
    pub(crate) fn define_supports_condition(&mut self, name: String, supported: bool) {
        self.supports_conditions.insert(name, supported);
    }
}

fn rule_start(mut source: &str) -> &str {
    loop {
        source = &source[syntax::trivia_prefix(source).0..];
        if let Some(rest) = source.strip_prefix("<!--").or_else(|| source.strip_prefix("-->")) {
            source = rest;
        } else { return source; }
    }
}

/// One instance per source stylesheet, not per aggregate cascade or import.
#[derive(Clone, Debug)]
pub(crate) struct NamespaceState {
    pub(crate) bindings: NamespaceBindings,
    declarations_open: bool,
    /// Original declarations, without any URL/base rewriting.
    pub(crate) declarations: Vec<String>,
}

impl Default for NamespaceState {
    fn default() -> Self {
        Self { bindings: NamespaceBindings::default(), declarations_open: true,
            declarations: Vec::new() }
    }
}

impl NamespaceState {
    pub(crate) fn close(&mut self) { self.declarations_open = false; }

    pub(crate) fn nested(&self) -> Self {
        let mut nested = self.clone();
        nested.close();
        nested
    }

    pub(crate) fn statement(&mut self, name: &str, prelude: &str, original: &str) {
        if name.eq_ignore_ascii_case("namespace") {
            if self.declarations_open {
                if let Some((prefix, uri)) = declaration(prelude) {
                    let constraint = NamespaceConstraint::uri(uri);
                    if let Some(prefix) = prefix { self.bindings.prefixes.insert(prefix, constraint); }
                    else { self.bindings.default = Some(constraint); }
                    self.declarations.push(original.to_owned());
                }
            }
        } else if name.eq_ignore_ascii_case("layer") {
            self.close();
        }
    }
}

/// Namespace declarations precede every block; this preflight is for global
/// definition walkers, which intentionally skip statement at-rules.
/// `@supports-condition` names are not collected here: the walker defines
/// them as it meets them, so a `(--name)` test sees only earlier
/// definitions, as the sequential parse does.
pub(crate) fn bindings_for_source(css: &str, initial: &NamespaceState) -> NamespaceBindings {
    let mut state = initial.clone();
    let mut scanner = syntax::RuleBoundaryScanner::default();
    let mut start = 0;
    scanner.scan(css, true, |end| {
        let unit = rule_start(&css[start..end]);
        start = end;
        if unit.is_empty() { return; }
        if let Some((name, name_end)) = syntax::at_keyword(unit) {
            if let Some((end, delimiter)) = syntax::rule_prelude_end(unit) {
                if delimiter == b';' { state.statement(&name, unit[name_end..end].trim(), unit); }
                else if block_closes_declarations(&name) { state.close(); }
            }
        } else { state.close(); }
    });
    state.bindings
}

pub(crate) fn block_closes_declarations(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "media" | "supports" | "container"
        | "scope" | "layer" | "font-face" | "page" | "property" | "keyframes"
        | "-webkit-keyframes" | "counter-style")
}

/// Namespace names are identifiers, not URLs to resolve against the sheet URL.
pub(crate) fn resolve_urls(css: &str, base: &str) -> String {
    let mut scanner = syntax::RuleBoundaryScanner::default();
    let mut output = String::with_capacity(css.len());
    let mut start = 0;
    let mut emitted = 0;
    scanner.scan(css, true, |end| {
        let unit = &css[start..end];
        let without_trivia = rule_start(unit);
        if syntax::at_keyword(without_trivia)
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("namespace"))
        {
            if emitted < start { output.push_str(&super::super::apply::resolve_css_urls(&css[emitted..start], base)); }
            output.push_str(unit);
            emitted = end;
        }
        start = end;
    });
    if emitted < css.len() { output.push_str(&super::super::apply::resolve_css_urls(&css[emitted..], base)); }
    output
}

pub(crate) fn declaration(source: &str) -> Option<(Option<String>, String)> {
    let source = source.trim();
    // `url(` is a url token when unquoted (`url(http://x)`), not a
    // function token, so it is tested by its spelling too.
    let (prefix, uri) = if source.starts_with(['\'', '"'])
        || source.get(..4).is_some_and(|head| head.eq_ignore_ascii_case("url("))
        || syntax::name_token(source).is_some_and(|(name, _, function)| function && name.eq_ignore_ascii_case("url"))
    {
        (None, source)
    } else {
        let (prefix, end, function) = syntax::name_token(source)?;
        if function { return None; }
        (Some(prefix.into_owned()), source[end..].trim())
    };
    let value = if uri.starts_with(['\'', '"']) {
        let (value, end) = syntax::string_token(uri)?;
        if end != uri.len() { return None; }
        value.into_owned()
    } else {
        let (body, end, quoted) = syntax::url_body(uri)?;
        if end != uri.len() { return None; }
        if quoted {
            let body = body.trim();
            let (value, end) = syntax::string_token(body)?;
            if end != body.len() { return None; }
            value.into_owned()
        } else {
            // CSS escapes in unquoted URL tokens use the same code-point decoder.
            super::super::apply::unescape_css_string(body)
        }
    };
    Some((prefix, value))
}
