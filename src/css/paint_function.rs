//! css-paint-api-1 §5 the `paint()` <image>:
//! `paint( <ident>, <declaration-value>? )`.
//!
//! The value is stored as its canonical text (`paint(name)` or
//! `paint(name, args)`) in a background layer's `image_source`, so it
//! computes and serializes as specified. It paints only through a paint
//! worklet registered on the document (`dom/paint_worklet.rs`); with no
//! registered definition it is an invalid image and paints nothing.

/// A parsed `paint()`: the worklet name and the argument text, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaintFunction<'a> {
    pub name: std::borrow::Cow<'a, str>,
    /// Everything after the first top-level comma, trimmed.
    pub args: Option<&'a str>,
}

/// Parse a whole value as one `paint()` function. An unclosed final
/// parenthesis closes at the end of input, as the tokenizer does.
pub(crate) fn parse(value: &str) -> Option<PaintFunction<'_>> {
    let value = value.trim();
    let (name, consumed, function) = super::syntax::name_token(value)?;
    if !function || !name.eq_ignore_ascii_case("paint") { return None; }
    let body = &value[consumed..];
    let close = matching_close(body)?;
    let inner = match close {
        Some(end) if end + 1 == body.len() => &body[..end],
        Some(_) => return None,
        None => body,
    };
    let (first, args) = match top_level_comma(inner) {
        Some(comma) => (&inner[..comma], Some(inner[comma + 1..].trim())),
        None => (inner, None),
    };
    let name = super::syntax::keyword_token(first)?;
    if args.is_some_and(str::is_empty) { return None; }
    Some(PaintFunction { name, args })
}

/// The canonical text of a valid `paint()` value.
pub(crate) fn canonical(value: &str) -> Option<String> {
    let parsed = parse(value)?;
    let mut text = String::from("paint(");
    super::syntax::write_identifier(&mut text, &parsed.name);
    if let Some(args) = parsed.args {
        text.push_str(", ");
        text.push_str(args);
    }
    text.push(')');
    Some(text)
}

/// Whether a stored image source is a `paint()` image.
pub(crate) fn is_paint_source(source: Option<&str>) -> bool {
    source.is_some_and(|source| source.len() > 6 && source[..6].eq_ignore_ascii_case("paint("))
}

/// The byte index of the `)` that closes a block opened just before
/// `body`: `Some(None)` when the input ends first (an unclosed block),
/// `None` when the brackets do not nest.
fn matching_close(body: &str) -> Option<Option<usize>> {
    let mut stack: Vec<u8> = vec![b')'];
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' { i += 1; }
                    i += 1;
                }
            }
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            b'{' => stack.push(b'}'),
            close @ (b')' | b']' | b'}') => {
                if stack.pop()? != close { return None; }
                if stack.is_empty() { return Some(Some(i)); }
            }
            _ => {}
        }
        i += 1;
    }
    Some(None)
}

fn top_level_comma(inner: &str) -> Option<usize> {
    let bytes = inner.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' { i += 1; }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_function_parses_name_and_arguments() {
        assert_eq!(canonical("paint(mypaint)").as_deref(), Some("paint(mypaint)"));
        assert_eq!(canonical("paint( mypaint )").as_deref(), Some("paint(mypaint)"));
        assert_eq!(canonical("paint(mypaint ").as_deref(), Some("paint(mypaint)"));
        assert_eq!(canonical("PAINT(mypaint, blue)").as_deref(), Some("paint(mypaint, blue)"));
        for args in ["{}", "[]", "()"] {
            assert_eq!(canonical(&format!("paint(mypaint, {args})")), Some(format!("paint(mypaint, {args})")));
        }
        let parsed = parse("paint(box, 10px, rgb(1, 2, 3))").unwrap();
        assert_eq!(parsed.name, "box");
        assert_eq!(parsed.args, Some("10px, rgb(1, 2, 3)"));
    }

    #[test]
    fn paint_function_rejects_bad_names_and_trailers() {
        for bad in ["paint()", "paint(1px)", "paint(a b)", "paint(a,)", "paint(a) x", "paint(a, (])",
            "paint(\"a\")", "paint", "paints(a)"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(is_paint_source(Some("paint(a)")));
        assert!(!is_paint_source(Some("image(red)")));
    }
}
