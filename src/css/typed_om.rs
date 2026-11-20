//! CSS Typed OM 1 reification (css-typed-om-1 §5), shared by the worklets
//! (css-paint-api-1 `StylePropertyMapReadOnly` and `paint()` arguments;
//! css-layout-api-1 style maps).
//!
//! webcore has no script engine, so a reified value is plain data: the
//! class it reifies as (what `constructor.name` reads) and its
//! serialization (what `toString()` returns). A script host builds its
//! objects from it. Registered custom properties reify by their syntax
//! (`PropertyRegistration::reify`, which matches the syntax and calls
//! [`reify`] per list item); other properties by [`reify_unregistered`].

/// A reified value: its Typed OM class and its serialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReifiedValue {
    pub class: &'static str,
    pub text: String,
}

impl ReifiedValue {
    pub(crate) fn new(class: &'static str, text: &str) -> Self { Self { class, text: text.trim().to_string() } }
}

/// The kind of a computed value, which picks its Typed OM class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypedKind {
    /// `<length>`, `<percentage>`, `<number>`, `<integer>`, `<angle>`,
    /// `<time>`, `<resolution>` and `<length-percentage>`.
    Numeric,
    Color,
    Keyword,
    Image,
    Transform,
    /// A universal-syntax (or unmatched) value.
    Unparsed,
    /// Anything without a typed form (`<string>`, `<url>`).
    Other,
}

/// css-typed-om-1 §5.5 "reify a value" for one computed component value.
pub(crate) fn reify(kind: TypedKind, value: &str) -> ReifiedValue {
    let value = value.trim();
    match kind {
        TypedKind::Numeric => {
            let math = super::syntax::name_token(value).is_some_and(|(_, _, function)| function);
            if !math { return ReifiedValue::new("CSSUnitValue", value); }
            // §5.5.2: a math function reifies as its top-level operation; a
            // `calc()` of a sum is a `CSSMathSum`.
            let inner = value.find('(').map_or(value, |open| &value[open + 1..]);
            let class = if top_level_operator(inner, &[" * ", " / "]) && !top_level_operator(inner, &[" + ", " - "]) {
                "CSSMathProduct"
            } else { "CSSMathSum" };
            ReifiedValue::new(class, value)
        }
        // Colors have no typed form in level 1.
        TypedKind::Color => ReifiedValue { class: "CSSStyleValue", text: legacy_rgb(value) },
        TypedKind::Keyword => ReifiedValue::new("CSSKeywordValue", value),
        TypedKind::Image if super::apply::parse_url_function(value).is_some_and(|(_, end)| end == value.len()) =>
            ReifiedValue::new("CSSImageValue", value),
        TypedKind::Transform => ReifiedValue::new("CSSTransformValue", value),
        TypedKind::Unparsed => ReifiedValue::new("CSSUnparsedValue", value),
        TypedKind::Image | TypedKind::Other => ReifiedValue::new("CSSStyleValue", value),
    }
}

/// §5.4/§5.5 for a property without a registration: a custom property is a
/// `CSSUnparsedValue`; a native one reifies by its form (a keyword, a single
/// numeric value, or else a `CSSStyleValue`).
pub(crate) fn reify_unregistered(property: &str, value: &str) -> Vec<ReifiedValue> {
    let value = value.trim();
    if property.starts_with("--") { return vec![reify(TypedKind::Unparsed, value)]; }
    let kind = if super::syntax::keyword_token(value).is_some() { TypedKind::Keyword }
        else if !value.contains('(') && !value.contains(char::is_whitespace)
            && (super::syntax::number_and_unit(value).is_some() || super::calc::parse_css_number(value).is_some()) {
            TypedKind::Numeric
        } else if super::property_defs::accepts_image(super::properties::resolve(property)) {
            // §5.5: an `<image>` component reifies as a `CSSImageValue` when
            // it is a `url()` (`TypedKind::Image` falls back to
            // `CSSStyleValue` otherwise).
            TypedKind::Image
        } else { TypedKind::Other };
    vec![reify(kind, value)]
}

fn top_level_operator(source: &str, operators: &[&str]) -> bool {
    let mut depth = 0usize;
    for (index, byte) in source.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b' ' if depth == 0 && operators.iter().any(|op| source[index..].starts_with(op)) => return true,
            _ => {}
        }
    }
    false
}

/// A computed `rgba(r, g, b, 1)` reads back as `rgb(r, g, b)` (css-color-4
/// §15.2 serialization of sRGB colors).
fn legacy_rgb(value: &str) -> String {
    match value.strip_prefix("rgba(").and_then(|rest| rest.strip_suffix(", 1)")) {
        Some(channels) => format!("rgb({channels})"),
        None => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_om_reifies_unregistered_properties_by_form() {
        assert_eq!(reify_unregistered("--foo", " 100 ")[0], ReifiedValue::new("CSSUnparsedValue", "100"));
        assert_eq!(reify_unregistered("display", "block")[0].class, "CSSKeywordValue");
        assert_eq!(reify_unregistered("width", "10px")[0].class, "CSSUnitValue");
        assert_eq!(reify_unregistered("color", "rgb(1, 2, 3)")[0].class, "CSSStyleValue");
        assert_eq!(reify_unregistered("border-image-source", "url(\"a.png\")")[0].class, "CSSImageValue");
        assert_eq!(reify_unregistered("background-image", "url(\"a.png\"), url(\"b.png\")")[0].class, "CSSStyleValue");
        assert_eq!(reify(TypedKind::Numeric, "calc(2 * 3px)").class, "CSSMathProduct");
        assert_eq!(reify(TypedKind::Color, "rgba(1, 2, 3, 0.5)").text, "rgba(1, 2, 3, 0.5)");
    }
}
