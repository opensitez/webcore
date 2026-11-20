//! css-layout-api-1 §3.1 the `layout()` display value:
//! `<display-inside> = … | layout(<ident>)`.
//!
//! A `layout(name)` box is stored as `Display::FlowRoot` (or
//! `InlineBlock` with an `inline` outside keyword) plus the interned name in
//! `RareStyle::layout_name`, so every block-container path applies to it. A
//! box whose name has no registered layout definition — or whose layout
//! callback fails — is laid out as a flow root (§4 "fall back to flow
//! layout"; WPT `box-tree-unregistered`); a registered one is laid out by
//! its definition (`layout::custom`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

/// Names by id (index + 1) and ids by name. Ids are assigned in first-seen
/// order and stay stable for the process; nothing orders or hashes output
/// by them.
#[derive(Default)]
struct Names {
    by_id: Vec<Arc<str>>,
    by_name: HashMap<Arc<str>, u32>,
}

static NAMES: LazyLock<RwLock<Names>> = LazyLock::new(Default::default);

/// The id of a layout name (never 0; 0 means "no `layout()`").
pub(crate) fn intern(name: &str) -> u32 {
    if let Some(&id) = NAMES.read().unwrap_or_else(|poisoned| poisoned.into_inner()).by_name.get(name) {
        return id;
    }
    let mut names = NAMES.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(&id) = names.by_name.get(name) { return id; }
    let name: Arc<str> = Arc::from(name);
    names.by_id.push(name.clone());
    let id = names.by_id.len() as u32;
    names.by_name.insert(name, id);
    id
}

/// The name an id was interned from.
pub(crate) fn name(id: u32) -> Option<Arc<str>> {
    if id == 0 { return None; }
    NAMES.read().unwrap_or_else(|poisoned| poisoned.into_inner()).by_id.get(id as usize - 1).cloned()
}

/// Parse one `layout(<ident>)` component: the case-sensitive name. Any
/// other argument list (`layout()`, `layout(a, b)`, `layout(1)`) is invalid.
pub(crate) fn parse(component: &str) -> Option<std::borrow::Cow<'_, str>> {
    let component = component.trim();
    let (function, consumed, is_function) = super::syntax::name_token(component)?;
    if !is_function || !function.eq_ignore_ascii_case("layout") { return None; }
    let body = &component[consumed..];
    let inner = body.strip_suffix(')')?;
    if inner.contains(['(', ')']) { return None; }
    super::syntax::keyword_token(inner)
}

/// Split a `display` value holding a `layout()` function into the function
/// and the rest of the value (the outside keyword, if any). `None` when the
/// value has no `layout(`.
pub(crate) fn split(value: &str) -> Option<(&str, String)> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find("layout(")?;
    // The function must start a component.
    if start > 0 && !value[..start].ends_with(|c: char| c.is_ascii_whitespace()) { return None; }
    let end = start + value[start..].find(')')? + 1;
    let rest = format!("{} {}", &value[..start], &value[end..]);
    Some((&value[start..end], rest))
}

/// The serialization of `layout(name)` with its outside keyword.
pub(crate) fn serialize(id: u32, inline: bool) -> Option<String> {
    let name = name(id)?;
    let mut text = String::from(if inline { "inline layout(" } else { "layout(" });
    super::syntax::write_identifier(&mut text, &name);
    text.push(')');
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_function_parses_one_identifier() {
        assert_eq!(parse("layout(foo)").as_deref(), Some("foo"));
        assert_eq!(parse("LAYOUT( Foo )").as_deref(), Some("Foo"));
        assert_eq!(parse("layout()"), None);
        assert_eq!(parse("layout(a, b)"), None);
        assert_eq!(parse("layout(1)"), None);
        assert_eq!(parse("paint(a)"), None);
        let id = intern("layout-fn-test");
        assert_ne!(id, 0);
        assert_eq!(intern("layout-fn-test"), id);
        assert_eq!(name(id).as_deref(), Some("layout-fn-test"));
        assert_eq!(serialize(id, false).as_deref(), Some("layout(layout-fn-test)"));
        assert_eq!(serialize(id, true).as_deref(), Some("inline layout(layout-fn-test)"));
    }
}
