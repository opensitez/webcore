//! Quirks Mode §3.3 "The unitless length quirk": in a quirks-mode document,
//! a bare number in these properties' values means that many CSS pixels.
//! It applies at the declaration's top level only — never inside functions
//! such as `calc()` — and not through `@supports` or CSSOM `setProperty()`.

use super::rule::Declarations;

/// The quirk's properties (Quirks Mode §3.3).
const UNITLESS_LENGTH_PROPERTIES: &[&str] = &[
    "background-position", "border-spacing", "border-bottom-width", "border-left-width",
    "border-right-width", "border-top-width", "border-width", "bottom", "clip", "font-size",
    "height", "left", "letter-spacing", "margin", "margin-bottom", "margin-left", "margin-right",
    "margin-top", "max-height", "max-width", "min-height", "min-width", "padding", "padding-bottom",
    "padding-left", "padding-right", "padding-top", "right", "text-indent", "top", "vertical-align",
    "width", "word-spacing",
];

/// A non-zero number token; a bare zero is already a valid length.
fn is_number(token: &str) -> bool {
    let digits = token.strip_prefix(['+', '-']).unwrap_or(token);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.' || byte == b'e' || byte == b'E')
        && digits.bytes().next().is_some_and(|byte| byte.is_ascii_digit() || byte == b'.')
        && token.parse::<f64>().is_ok_and(|number| number.is_finite() && number != 0.0)
}

/// `value` with each top-level number token of `property` given the `px`
/// unit, or `None` when the quirk does not change it.
pub(crate) fn unitless_length_value(property: &str, value: &str) -> Option<String> {
    if !UNITLESS_LENGTH_PROPERTIES.iter().any(|name| property.eq_ignore_ascii_case(name)) { return None; }
    let mut out = String::with_capacity(value.len() + 4);
    let mut changed = false;
    let mut last = 0;
    for token in super::syntax::split_component_tokens(value) {
        let start = token.as_ptr() as usize - value.as_ptr() as usize;
        let end = start + token.len();
        out.push_str(&value[last..end]);
        if is_number(token) {
            out.push_str("px");
            changed = true;
        }
        last = end;
    }
    out.push_str(&value[last..]);
    changed.then_some(out)
}

/// Apply the quirk to every declaration of a block, in place; whether
/// anything changed.
pub(crate) fn apply_unitless_lengths(declarations: &mut Declarations) -> bool {
    declarations.rewrite_values(unitless_length_value)
}

#[cfg(test)]
mod tests {
    use super::unitless_length_value;

    #[test]
    fn unitless_length_quirk_gives_top_level_numbers_px_only() {
        assert_eq!(unitless_length_value("width", "100").as_deref(), Some("100px"));
        assert_eq!(unitless_length_value("margin", "1 2.5 0 -3").as_deref(), Some("1px 2.5px 0 -3px"));
        assert_eq!(unitless_length_value("margin-left", "0"), None, "a bare zero is already a length");
        assert_eq!(unitless_length_value("background-position", "10 center").as_deref(), Some("10px center"));
        assert_eq!(unitless_length_value("width", "calc(10 + 5px)"), None, "not inside functions");
        assert_eq!(unitless_length_value("width", "100px"), None);
        assert_eq!(unitless_length_value("line-height", "2"), None, "not a quirk property");
        assert_eq!(unitless_length_value("WIDTH", "7").as_deref(), Some("7px"));
    }
}
