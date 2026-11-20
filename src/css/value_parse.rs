//! CSS value parsers — lengths, colours, shorthands.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── Value Parsers ────────────────────────────────────────────────────────────

pub(super) fn parse_hyphens(value: &str) -> Option<Hyphens> {
    let keyword = super::syntax::keyword_token(value)?;
    if keyword.eq_ignore_ascii_case("none") { Some(Hyphens::None) }
    else if keyword.eq_ignore_ascii_case("manual") { Some(Hyphens::Manual) }
    else if keyword.eq_ignore_ascii_case("auto") { Some(Hyphens::Auto) }
    else { None }
}

pub(super) fn parse_word_break(value: &str) -> Option<WordBreak> {
    let keyword = super::syntax::keyword_token(value)?;
    if keyword.eq_ignore_ascii_case("normal") { Some(WordBreak::Normal) }
    else if keyword.eq_ignore_ascii_case("break-all") { Some(WordBreak::BreakAll) }
    else if keyword.eq_ignore_ascii_case("keep-all") { Some(WordBreak::KeepAll) }
    else if keyword.eq_ignore_ascii_case("break-word") { Some(WordBreak::BreakWord) }
    else if keyword.eq_ignore_ascii_case("manual") { Some(WordBreak::Manual) }
    else if keyword.eq_ignore_ascii_case("auto-phrase") { Some(WordBreak::AutoPhrase) }
    else { None }
}

pub(super) fn parse_overflow_wrap(value: &str) -> Option<OverflowWrap> {
    let keyword = super::syntax::keyword_token(value)?;
    if keyword.eq_ignore_ascii_case("normal") { Some(OverflowWrap::Normal) }
    else if keyword.eq_ignore_ascii_case("break-word") { Some(OverflowWrap::BreakWord) }
    else if keyword.eq_ignore_ascii_case("anywhere") { Some(OverflowWrap::Anywhere) }
    else { None }
}

pub(super) fn parse_quotes(value: &str) -> Option<CssQuotes> {
    let normalized = super::syntax::preprocess_input(value);
    let value = normalized.as_ref();
    if let Some(keyword) = super::syntax::keyword_token(value) {
        return if keyword.eq_ignore_ascii_case("auto") { Some(CssQuotes::Auto) }
            else if keyword.eq_ignore_ascii_case("none") { Some(CssQuotes::None) }
            else if keyword.eq_ignore_ascii_case("match-parent") { Some(CssQuotes::MatchParent) }
            else { None };
    }
    let mut rest = value;
    let mut pairs = Vec::new();
    loop {
        let (trivia, _) = super::syntax::trivia_prefix(rest);
        rest = &rest[trivia..];
        if rest.is_empty() { break; }
        let (string, consumed) = super::syntax::string_token(rest)?;
        pairs.push(string.into_owned());
        rest = &rest[consumed..];
    }
    (!pairs.is_empty() && pairs.len() % 2 == 0).then(|| CssQuotes::Pairs(pairs.into()))
}

pub(super) enum ParsedListStyleType<'a> {
    Identifier(std::borrow::Cow<'a, str>),
    String(String),
}

pub(super) fn parse_list_style_type(value: &str) -> Option<ParsedListStyleType<'_>> {
    if let Some(rule) = parse_symbols_counter_style(value) {
        let system = rule.declarations.get("system")?;
        let symbols = rule.symbols.as_ref()?.iter().map(|symbol| symbol.serialize())
            .collect::<Vec<_>>().join(" ");
        return Some(ParsedListStyleType::Identifier(std::borrow::Cow::Owned(
            format!("symbols({system} {symbols})"))));
    }
    let (leading, _) = super::syntax::trivia_prefix(value);
    let source = &value[leading..];
    if matches!(source.as_bytes().first(), Some(b'\'' | b'"')) {
        let (text, rest) = super::apply::consume_css_string(source)?;
        let (trailing, _) = super::syntax::trivia_prefix(rest);
        return (trailing == rest.len()).then_some(ParsedListStyleType::String(text));
    }
    let value = super::syntax::keyword_token(value)?;
    (!matches!(value.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"))
        .then_some(ParsedListStyleType::Identifier(value))
}

// Anonymous string symbols share the named counter algorithms and their bounds.
pub(super) fn parse_symbols_counter_style(value: &str) -> Option<CounterStyleRule> {
    let source = &value[super::syntax::trivia_prefix(value).0..];
    let (name, start, function) = super::syntax::name_token(source)?;
    if !function || !name.eq_ignore_ascii_case("symbols") { return None; }
    let (body, end) = super::syntax::function_body(source, start)?;
    if end + super::syntax::trivia_prefix(&source[end..]).0 != source.len() { return None; }
    let mut parts = super::syntax::split_component_tokens(body);
    let system = parts.first().and_then(|part| super::syntax::keyword_token(part));
    let system = if let Some(system) = system {
        let system = system.to_ascii_lowercase();
        if !matches!(system.as_str(), "cyclic" | "numeric" | "alphabetic" | "symbolic" | "fixed") {
            return None;
        }
        parts.remove(0);
        system
    } else { "symbolic".to_string() };
    if parts.is_empty() || (matches!(system.as_str(), "numeric" | "alphabetic") && parts.len() < 2) {
        return None;
    }
    let symbols: Option<Vec<std::sync::Arc<CounterSymbol>>> = parts.into_iter().map(|part| {
        let symbol = super::parser::parse_counter_style_symbol(part)?;
        // Anonymous symbols do not accept the named descriptor's identifiers.
        if super::syntax::keyword_token(part).is_some() { return None; }
        Some(symbol)
    }).collect();
    let mut rule = CounterStyleRule::default();
    rule.declarations.insert("system".into(), system);
    rule.symbols = Some(symbols?.into());
    rule.suffix = Some(std::sync::Arc::new(CounterSymbol::text(" ")));
    Some(rule)
}

pub(super) fn parse_list_style_position(value: &str) -> Option<ListStylePosition> {
    let value = super::syntax::keyword_token(value)?;
    match value.to_ascii_lowercase().as_str() {
        "inside" => Some(ListStylePosition::Inside),
        "outside" => Some(ListStylePosition::Outside),
        _ => None,
    }
}

pub(super) fn parse_list_style_image(value: &str) -> Option<String> {
    if super::syntax::keyword_eq(value, "none") { return Some(String::new()); }
    let (leading, _) = super::syntax::trivia_prefix(value);
    let value = &value[leading..];
    let Some((url, end)) = super::apply::parse_url_function(value) else {
        return list_style_image_gradient(value).or_else(|| list_style_image_set_url(value));
    };
    let tail = &value[end..];
    let (trailing, _) = super::syntax::trivia_prefix(tail);
    (trailing == tail.len()).then_some(url)
}

/// css-lists-3 `list-style-image: <image>`: a valid `image-set()` keeps its
/// source text as the computed value (Chrome 156 serializes it so too);
/// `list_style_image_source` resolves the 1x choice and its resolution.
fn list_style_image_set_url(value: &str) -> Option<String> {
    let value = value.trim_end_matches(|c: char| c.is_ascii_whitespace());
    match super::property_defs::content_image_set_part(value)? {
        crate::types::GeneratedContentPart::Image(_)
        | crate::types::GeneratedContentPart::Gradient(_) => Some(value.to_owned()),
        _ => None,
    }
}

/// Whether a stored `list-style-image` value is `image-set()` source text.
pub(crate) fn is_image_set_source(value: &str) -> bool {
    matches!(super::syntax::name_token(value), Some((name, _, true))
        if name.eq_ignore_ascii_case("image-set") || name.eq_ignore_ascii_case("-webkit-image-set"))
}

/// The image a stored `list-style-image` value names and its resolution:
/// the 1x choice of an `image-set()` (css-images-4 §5.1, a URL or a
/// gradient's source text), or the value itself at 1x.
pub(crate) fn list_style_image_source(value: &str) -> (std::borrow::Cow<'_, str>, f32) {
    use std::borrow::Cow;
    if !is_image_set_source(value) { return (Cow::Borrowed(value), 1.0); }
    match super::property_defs::content_image_set_choice(value) {
        Some((crate::types::GeneratedContentPart::Image(url), resolution))
        | Some((crate::types::GeneratedContentPart::Gradient(url), resolution)) => {
            let resolution = if resolution.is_finite() && resolution > 0.0 { resolution } else { 1.0 };
            (Cow::Owned(url), resolution)
        }
        _ => (Cow::Borrowed(""), 1.0),
    }
}

/// A `<gradient>` marker image, stored as its source text in the
/// `list-style-image` slot (`is_gradient_image_source` tells it from a URL).
fn list_style_image_gradient(value: &str) -> Option<String> {
    let value = value.trim_end_matches(|c: char| c.is_ascii_whitespace());
    is_gradient_image_source(value).then(|| value.to_owned())
}

/// Whether a `list-style-image` value is a whole, valid `<gradient>` source
/// rather than a resolved URL.
pub(crate) fn is_gradient_image_source(value: &str) -> bool {
    let Some((name, start, true)) = super::syntax::name_token(value) else { return false; };
    if !super::apply::gradient_function_name(&name) { return false; }
    let Some((_, end)) = super::syntax::function_body(value, start) else { return false; };
    end == value.len() && matches!(super::property_defs::parse_background_image_layer(value),
        Some(super::property_defs::ParsedBackgroundImage::Gradient(_)))
}

pub(super) fn parse_list_style(value: &str) -> Option<(std::borrow::Cow<'_, str>, ListStylePosition, String)> {
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 3 { return None; }
    let mut marker = None;
    let mut image = None;
    let mut position = None;
    let mut none_count = 0;
    for part in parts {
        if let Some((url, end)) = super::apply::parse_url_function(part) {
            if end != part.len() || image.replace(url).is_some() { return None; }
        } else if let Some(url) = list_style_image_gradient(part).or_else(|| list_style_image_set_url(part)) {
            if image.replace(url).is_some() { return None; }
        } else {
            let token = parse_list_style_type(part)?;
            let ParsedListStyleType::Identifier(token) = token else {
                if marker.replace(std::borrow::Cow::Borrowed(part)).is_some() { return None; }
                continue;
            };
            match token.to_ascii_lowercase().as_str() {
                "none" => none_count += 1,
                "inside" | "outside" => {
                    let value = parse_list_style_position(part)?;
                    if position.replace(value).is_some() { return None; }
                }
                _ => if marker.replace(std::borrow::Cow::Borrowed(part)).is_some() { return None; },
            }
        }
    }
    let unset = usize::from(marker.is_none()) + usize::from(image.is_none());
    if none_count > unset { return None; }
    let marker = marker.unwrap_or(std::borrow::Cow::Borrowed(
        if none_count > 0 { "none" } else { "disc" }));
    Some((marker, position.unwrap_or(ListStylePosition::Outside), image.unwrap_or_default()))
}

#[cfg(test)]
mod list_style_tests {
    use super::*;

    #[test]
    fn image_counter_symbols_are_accepted_for_anonymous_and_named_styles() {
        let source = "symbols(cyclic url('badge.svg') 'A')";
        assert!(super::super::supports::declaration_value(
            super::super::properties::PropertyId::ListStyleType, source));
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "list-style-type", source);
        assert_eq!(style.text.custom_list_style_type, r#"symbols(cyclic url("badge.svg") "A")"#);
        assert_eq!(crate::dom::computed_style::serialize_list_style_type(&style),
            r#"symbols(cyclic url("badge.svg") "A")"#);
        let rule = parse_symbols_counter_style(source).expect("anonymous image symbols must parse");
        assert_eq!(rule.symbols.as_ref().unwrap()[0].as_ref(),
            &CounterSymbol::Image(std::sync::Arc::from("badge.svg")));
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@counter-style badge{system:cyclic;symbols:url('badge.svg') 'A'}");
        assert!(sheet.counter_styles[0].symbols.is_some());
    }

    #[test]
    fn anonymous_symbols_list_style_is_accepted_and_inherited() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>ul{list-style:symbols(cyclic 'A' 'B') inside}</style><ul><li id=item>Text</li></ul>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        let style = &frame.doc.get_box_by_id(id).unwrap().style;
        assert_eq!(style.marker_content, "A ");
        assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
        let marker_id = frame.doc.get_box_by_id(id).unwrap().children.iter()
            .find(|child| child.tag == "::marker").unwrap().node_id;
        frame.feed_html_chunk(br#"<style>ul{list-style-type:symbols('X' 'Y')}</style>"#);
        frame.update_frame();
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.marker_content, "X ");
        assert_eq!(item.children.iter().find(|child| child.tag == "::marker").unwrap().node_id, marker_id);
    }

    #[test]
    fn anonymous_symbols_validate_and_serialize_without_mutating_invalid_values() {
        for (source, expected) in [
            (r#"symbols('A' 'B')"#, r#"symbols(symbolic "A" "B")"#),
            (r#" /*a*/ S\59 MBOLS(CYCLIC '\41 ' '') /*b*/ "#, r#"symbols(cyclic "A" "")"#),
            (r#"symbols(numeric '0' '1')"#, r#"symbols(numeric "0" "1")"#),
            (r#"symbols(fixed 'a,b)' '\22 ')"#, r#"symbols(fixed "a,b)" "\"")"#),
            (r#"symbols('a' url(x))"#, r#"symbols(symbolic "a" url("x"))"#),
            (r#"symbols(cyclic url('badge.svg') 'A')"#, r#"symbols(cyclic url("badge.svg") "A")"#),
        ] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", &format!("inside {source}"));
            assert_eq!(style.text.custom_list_style_type, expected, "{source}");
            assert_eq!(crate::dom::computed_style::serialize_list_style_type(&style), expected);
            assert!(super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyleType, source));
            assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
        }
        for source in ["symbols()", "symbols(numeric 'x')", "symbols(alphabetic 'x')",
            "symbols(additive 'x')", "symbols(fixed 2 'x')", "symbols(cyclic word)",
            "symbols('a', 'b')", "symbols('a') garbage", "symbols('unterminated)",
            "symbols('a' url(x y))", "symbols('a' url('x') garbage)", "symbols ('a')"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", "square inside");
            super::super::apply_property(&mut style, "list-style", source);
            assert_eq!(style.text.list_style_type, ListStyleType::Square, "{source}");
            assert!(!super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyleType, source), "{source}");
        }
    }

    #[test]
    fn quoted_list_markers_are_not_identifiers_or_shorthand_keywords() {
        for (value, expected) in [(r#""none""#, "none"), (r#""inside""#, "inside"),
            (r#""\41 \22 ""#, "A\""), (r#""""#, ""), ("\"\0\"", "\u{fffd}"),
            ("\"\\\0\"", "\u{fffd}")] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", &format!("{value} inside none"));
            assert_eq!(style.text.list_style_type, ListStyleType::String);
            assert_eq!(style.text.custom_list_style_type, expected);
            assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
            assert!(super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyleType, value));
        }
        for value in ["\"unterminated", "\"a\n\"", "\"a\" \"b\"", "\"a\" disc", "\"a\" garbage"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", "square inside");
            super::super::apply_property(&mut style, "list-style", value);
            assert_eq!(style.text.list_style_type, ListStyleType::Square, "{value:?}");
            assert!(!super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyle, value));
        }
    }

    #[test]
    fn streamed_literal_marker_preserves_exact_text_and_clears_for_empty_string() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>@counter-style label{system:cyclic;symbols:'X'}ul{list-style:"label" inside}</style><ul><li id=item>Text</li></ul>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        let item = frame.doc.get_box_by_id(id).unwrap();
        let marker = item.children.iter().find(|child| child.tag == "::marker").unwrap();
        assert_eq!(marker.text, "label");
        let marker_id = marker.node_id;
        frame.feed_html_chunk(br#"<style>ul{list-style-type:"A\22 "}</style>"#);
        frame.update_frame();
        let item = frame.doc.get_box_by_id(id).unwrap();
        let marker = item.children.iter().find(|child| child.tag == "::marker").unwrap();
        assert_eq!(marker.text, "A\"");
        assert_eq!(marker.node_id, marker_id);
        frame.feed_html_chunk(br#"<style>ul{list-style-type:""}</style>"#);
        frame.update_frame();
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.text.list_style_type, ListStyleType::String);
        assert!(item.style.marker_content.is_empty());
        assert!(!item.children.iter().any(|child| child.tag == "::marker"));
    }

    #[test]
    fn list_shorthand_none_is_order_independent_and_conflicts_do_not_mutate() {
        for value in ["none disc inside", "inside disc none"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", value);
            assert_eq!(style.text.list_style_type, ListStyleType::Disc, "{value}");
            assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
            assert!(style.text.list_style_image.is_empty());
        }
        for value in ["none url('bullet icon.png')", "url('bullet icon.png') none"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", value);
            assert_eq!(style.text.list_style_type, ListStyleType::None);
            assert_eq!(style.text.list_style_image, "bullet icon.png", "{value}");
        }
        for value in ["disc square", "inside outside", "none disc url(a.png)",
            "url(a.png) url(b.png)", "none none disc"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "list-style", "upper-alpha inside");
            super::super::apply_property(&mut style, "list-style", value);
            assert_eq!(style.text.list_style_type, ListStyleType::UpperAlpha, "{value}");
            assert_eq!(style.text.list_style_position, ListStylePosition::Inside, "{value}");
            assert!(!super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyle, value), "{value}");
        }
    }

    #[test]
    fn list_shorthand_uses_component_tokens_and_resets_omitted_values() {
        let mut style = ComputedStyle::default();
        for value in ["DISC INSIDE NONE", r"d\69 sc in\73 ide n\6f ne"] {
            super::super::apply_property(&mut style, "list-style", value);
            assert_eq!(style.text.list_style_type, ListStyleType::Disc);
            assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
        }
        super::super::apply_property(&mut style, "list-style", r"in\73 ide \31 counter");
        assert_eq!(style.text.custom_list_style_type, "1counter");
        super::super::apply_property(&mut style, "list-style", "circle");
        assert_eq!(style.text.list_style_type, ListStyleType::Circle);
        assert_eq!(style.text.list_style_position, ListStylePosition::Outside);
        assert!(style.text.custom_list_style_type.is_empty());
        assert!(style.text.list_style_image.is_empty());
        super::super::apply_property(&mut style, "list-style-position", r"in\73 ide");
        assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
        super::super::apply_property(&mut style, "list-style-position", "outside inside");
        assert_eq!(style.text.list_style_position, ListStylePosition::Inside);
        super::super::apply_property(&mut style, "list-style-image", " /*start*/ URL('bullet icon.png') /*end*/ ");
        assert_eq!(style.text.list_style_image, "bullet icon.png");
        super::super::apply_property(&mut style, "list-style-image", "url(bad.png) garbage");
        assert_eq!(style.text.list_style_image, "bullet icon.png");
        super::super::apply_property(&mut style, "list-style-image", r"n\6f ne");
        assert!(style.text.list_style_image.is_empty());
        for value in ["url(a.png)garbage", "default", "disc inherit", "inside inside"] {
            assert!(!super::super::supports::declaration_value(
                super::super::properties::PropertyId::ListStyle, value), "{value}");
        }
    }

    #[test]
    fn streamed_list_shorthand_updates_inherited_markers_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>#list{list-style:upper-alpha inside}</style><ul id=list><li id=item>Item</li></ul>"#);
        frame.update_frame();
        let item = frame.doc.get_element_by_id("item").unwrap();
        assert_eq!(frame.doc.get_box_by_id(item).unwrap().style.text.list_style_type, ListStyleType::UpperAlpha);
        frame.feed_html_chunk(b"<style>#list{list-style:inside disc none}</style>");
        frame.update_frame();
        assert_eq!(frame.doc.get_box_by_id(item).unwrap().style.text.list_style_type, ListStyleType::Disc);
        let marker = frame.doc.get_box_by_id(item).unwrap().children.iter()
            .find(|child| child.tag == "::marker").unwrap();
        assert_eq!(marker.text, "\u{2022} ");
        assert_eq!(frame.doc.get_box_by_id(item).unwrap().style.text.list_style_position, ListStylePosition::Inside);
        frame.feed_html_chunk(b"<style>#list{list-style:circle square}</style>");
        frame.update_frame();
        assert_eq!(frame.doc.get_box_by_id(item).unwrap().style.text.list_style_type, ListStyleType::Disc);
    }
}

/// Flexbox's factor pair is one grammar group; a basis cannot split it.
pub(super) fn parse_flex(value: &str) -> Option<(f32, f32, CssLength)> {
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 3 { return None; }
    if parts.len() == 1 && super::syntax::keyword_eq(parts[0], "none") {
        return Some((0.0, 0.0, CssLength::Auto));
    }
    let mut factors = [1.0, 1.0];
    let mut factor_count = 0;
    let mut factors_closed = false;
    let mut basis = None;
    for part in parts {
        if let Some(number) = super::calc::parse_nonnegative_number(part) {
            if factors_closed { return None; }
            if factor_count < 2 {
                factors[factor_count] = number;
                factor_count += 1;
            } else if basis.is_none() && super::syntax::number_and_unit(part)
                .is_some_and(|(number, unit)| number == 0.0 && unit.is_empty())
            {
                basis = Some(CssLength::Zero);
                factors_closed = true;
            } else { return None; }
        } else {
            if basis.is_some() { return None; }
            basis = Some(parse_flex_basis(part)?);
            factors_closed = factor_count > 0;
        }
    }
    // An omitted basis is `0%`, not `0px`: css-flexbox-1 §7.1 says `0`, but
    // WPT (flex-shorthand.html, flex-one-sets-flex-basis-to-zero-px.html)
    // and every engine use `0%`, which behaves as `content` in a container
    // whose main size is indefinite.
    Some((factors[0], factors[1], basis.unwrap_or(CssLength::Percent(0.0))))
}

pub(super) fn parse_flex_basis(value: &str) -> Option<CssLength> {
    let parts = super::syntax::split_component_values(value);
    let [part] = parts.as_slice() else { return None; };
    let part = *part;
    if let Some(keyword) = super::syntax::keyword_token(part) {
        return Some(match keyword.to_ascii_lowercase().as_str() {
            "auto" => CssLength::Auto,
            "content" => CssLength::Content,
            "min-content" => CssLength::MinContent,
            "max-content" => CssLength::MaxContent,
            "fit-content" => CssLength::FitContent,
            "stretch" | "-webkit-fill-available" | "-moz-available" => CssLength::Stretch,
            _ => return None,
        });
    }
    if super::syntax::name_token(part).is_some_and(|(name, _, function)|
        function && name.eq_ignore_ascii_case("calc-size")) {
        return parse_calc_size(part).map(|size| CssLength::CalcSize(Box::new(size)));
    }
    if super::syntax::name_token(part).is_some_and(|(name, _, function)|
        function && name.eq_ignore_ascii_case("fit-content")) {
        return match parse_length_checked(part)? {
            size @ CssLength::FitContentArg(_) => Some(size),
            _ => None,
        };
    }
    parse_box_length(part, BoxLengthGrammar::Padding)
}

/// css-values-5 §6.2 `calc-size(<calc-size-basis>, <calc-sum>)` in
/// canonical form (§6.2.1): a nested `calc-size()` or a `<calc-sum>` basis is
/// substituted for `size`, leaving a sizing keyword or `any` as the basis.
/// `size` may appear only when the basis is not `any`.
pub(crate) fn parse_calc_size(value: &str) -> Option<crate::types::CalcSize> {
    use crate::types::{CalcSize, CalcSizeBasis};
    let (name, consumed, true) = super::syntax::name_token(value)? else { return None; };
    if !name.eq_ignore_ascii_case("calc-size") { return None; }
    let (body, end) = super::syntax::function_body(value, consumed)?;
    if end != value.len() { return None; }
    let args = split_top_level_commas(body);
    let [basis, calculation] = args.as_slice() else { return None; };
    let (basis, calculation) = (basis.trim(), calculation.trim());
    let keyword = super::syntax::keyword_token(basis).and_then(|keyword| Some(match keyword.to_ascii_lowercase().as_str() {
        "any" => CalcSizeBasis::Any,
        "auto" => CalcSizeBasis::Auto,
        "min-content" => CalcSizeBasis::MinContent,
        "max-content" => CalcSizeBasis::MaxContent,
        "fit-content" => CalcSizeBasis::FitContent,
        "stretch" => CalcSizeBasis::Stretch,
        "content" => CalcSizeBasis::Content,
        _ => return None,
    }));
    if let Some(basis) = keyword {
        let calculation = super::calc::parse_calc_size_calculation(calculation, basis != CalcSizeBasis::Any)?;
        return Some(CalcSize { basis, calculation, specified: None });
    }
    if super::syntax::keyword_token(basis).is_some() { return None; }
    // A nested `calc-size()` basis keeps its basis; its calculation is the
    // outer one's `size`. A `<calc-sum>` basis is `any` with the sum as `size`.
    // The written form is kept for serialization (`CalcSize::specified`).
    use crate::types::{CalcSizeSpecified, CalcSizeSpecifiedBasis};
    let (inner, written) = if super::syntax::name_token(basis).is_some_and(|(name, _, function)|
        function && name.eq_ignore_ascii_case("calc-size")) {
        let inner = parse_calc_size(basis)?;
        let written = CalcSizeSpecifiedBasis::Nested(inner.clone());
        (inner, written)
    } else {
        let sum = super::calc::parse_calc_size_calculation(basis, false)?;
        let written = CalcSizeSpecifiedBasis::Length(sum.clone());
        (CalcSize { basis: CalcSizeBasis::Any, calculation: sum, specified: None }, written)
    };
    let outer = super::calc::parse_calc_size_calculation(calculation, true)?;
    Some(CalcSize { basis: inner.basis, calculation: outer.substitute_size(&inner.calculation),
        specified: Some(Box::new(CalcSizeSpecified { basis: written, calculation: outer })) })
}

pub(super) fn is_sizing_property(id: properties::PropertyId) -> bool {
    use properties::PropertyId::*;
    matches!(id, Width | Height | MinWidth | MinHeight | MaxWidth | MaxHeight
        | InlineSize | BlockSize | MinInlineSize | MinBlockSize | MaxInlineSize | MaxBlockSize)
}

pub(crate) fn parse_sizing_length(id: properties::PropertyId, value: &str) -> Option<CssLength> {
    use properties::PropertyId::*;
    if !is_sizing_property(id) { return None; }
    if super::anchor::mentions_anchor(value) {
        return super::anchor::parse(value, super::anchor::AnchorContext::Size);
    }
    let maximum = matches!(id, MaxWidth | MaxHeight | MaxInlineSize | MaxBlockSize);
    if super::syntax::keyword_eq(value, "none") {
        return maximum.then_some(CssLength::None);
    }
    // Intrinsic sizes and nonnegative length-percentages share the flex-basis
    // grammar, but `content` is flex-only and maximum sizes do not accept auto.
    match parse_flex_basis(value)? {
        CssLength::Content => None,
        CssLength::Auto if maximum => None,
        // css-values-5 §6.2: `auto` is not a basis where `auto` is invalid.
        CssLength::CalcSize(size) if maximum && size.basis == crate::types::CalcSizeBasis::Auto => None,
        // `content` is a flex-basis keyword, so not a basis here either.
        CssLength::CalcSize(size) if size.basis == crate::types::CalcSizeBasis::Content => None,
        size => Some(size),
    }
}

pub(super) fn parse_line_clamp(value: &str) -> Option<Option<u32>> {
    let parts = super::syntax::split_component_values(value);
    let [part] = parts.as_slice() else { return None; };
    parse_max_lines(part)
}

/// `max-lines: none | <integer [1,∞]>`.
pub(super) fn parse_max_lines(value: &str) -> Option<Option<u32>> {
    let value = value.trim();
    if super::syntax::keyword_eq(value, "none") {
        Some(None)
    } else {
        super::calc::parse_positive_integer(value).map(|lines| Some(lines as u32))
    }
}

/// `block-ellipsis: no-ellipsis | ellipsis | <string>` (the current draft and
/// WPT `block-ellipsis-*`; the older `auto` spelling is invalid).
pub(super) fn parse_block_ellipsis(value: &str) -> Option<crate::types::BlockEllipsis> {
    parse_block_ellipsis_keyword(value, "ellipsis")
}

/// `default` names the default ellipsis keyword: `ellipsis` for the longhand,
/// `ellipsis` or `auto` inside `line-clamp`, whose WPT valid values keep both.
fn parse_block_ellipsis_keyword(value: &str, default: &str) -> Option<crate::types::BlockEllipsis> {
    use crate::types::BlockEllipsis;
    let value = value.trim();
    if value.starts_with(['\'', '"']) {
        let (text, rest) = super::apply::consume_css_string(value)?;
        return rest.trim().is_empty().then(|| BlockEllipsis::String(text.into()));
    }
    let keyword = super::syntax::keyword_token(value)?;
    if keyword.eq_ignore_ascii_case("ellipsis") || keyword.eq_ignore_ascii_case(default) { Some(BlockEllipsis::Auto) }
    else if keyword.eq_ignore_ascii_case("no-ellipsis") { Some(BlockEllipsis::NoEllipsis) }
    else { None }
}

/// The `line-clamp` shorthand (css-overflow-4 §5.5):
/// `none | [<integer [1,∞]> || <'block-ellipsis'>] -webkit-legacy?`, as
/// (`max-lines`, `block-ellipsis`, `continue`, height clamp too). A count
/// with `auto` also clamps at the box's height limit when that comes earlier
/// (WPT `line-clamp-041`, `-042`; a bare count does not, `line-clamp-011`).
pub(super) fn parse_line_clamp_shorthand(value: &str)
    -> Option<(Option<u32>, crate::types::BlockEllipsis, crate::types::OverflowContinue, bool)> {
    use crate::types::{BlockEllipsis, OverflowContinue};
    let parts = super::syntax::split_component_values(value);
    if let [part] = parts.as_slice() && super::syntax::keyword_eq(part, "none") {
        return Some((None, BlockEllipsis::NoEllipsis, OverflowContinue::Auto, false));
    }
    let mut parts = parts.as_slice();
    let mut legacy = false;
    if let [rest @ .., last] = parts && super::syntax::keyword_eq(last, "-webkit-legacy") {
        legacy = true;
        parts = rest;
    }
    // `auto` fills whichever slot is left: the ellipsis, or the line count,
    // where it means no count (WPT `line-clamp-valid` `8 auto`; WPT
    // `block-ellipsis-037` `auto no-ellipsis`, a height clamp).
    let (mut lines, mut ellipsis, mut autos, mut count_slot) = (None, None, 0, false);
    for part in parts {
        if super::syntax::keyword_eq(part, "auto") { autos += 1; }
        else if !count_slot && let Some(Some(count)) = parse_max_lines(part) { lines = Some(count); count_slot = true; }
        else if ellipsis.is_none() && let Some(value) = parse_block_ellipsis_keyword(part, "ellipsis") { ellipsis = Some(value); }
        else { return None; }
    }
    for _ in 0..autos {
        if ellipsis.is_none() { ellipsis = Some(BlockEllipsis::Auto); }
        else if !count_slot { count_slot = true; }
        else { return None; }
    }
    if !count_slot && ellipsis.is_none() { return None; }
    let continuation = if legacy { OverflowContinue::WebkitLegacy } else { OverflowContinue::Collapse };
    Some((lines, ellipsis.unwrap_or(BlockEllipsis::Auto), continuation, lines.is_some() && autos > 0))
}

pub(super) fn parse_scrollbar_width(value: &str) -> Option<&'static str> {
    let keyword = super::syntax::keyword_token(value)?;
    ["auto", "thin", "none"].into_iter()
        .find(|candidate| keyword.eq_ignore_ascii_case(candidate))
}

pub(super) fn parse_break_before_after(value: &str, legacy: bool) -> Option<crate::types::BreakValue> {
    use crate::types::BreakValue;
    let keyword = super::syntax::keyword_token(value)?;
    [BreakValue::Auto, BreakValue::Avoid, BreakValue::Left, BreakValue::Right,
        BreakValue::Always, BreakValue::All, BreakValue::Page, BreakValue::Column,
        BreakValue::Recto, BreakValue::Verso, BreakValue::AvoidPage,
        BreakValue::AvoidColumn, BreakValue::Region, BreakValue::AvoidRegion]
        .into_iter().find(|value| keyword.eq_ignore_ascii_case(
            if legacy { value.as_legacy_css_str() } else { value.as_css_str() }))
}

pub(super) fn parse_break_inside(value: &str, legacy: bool) -> Option<crate::types::BreakInside> {
    use crate::types::BreakInside;
    let keyword = super::syntax::keyword_token(value)?;
    [BreakInside::Auto, BreakInside::Avoid, BreakInside::AvoidPage,
        BreakInside::AvoidColumn, BreakInside::AvoidRegion].into_iter()
        .find(|value| keyword.eq_ignore_ascii_case(
            if legacy { value.as_legacy_css_str() } else { value.as_css_str() }))
}

pub(crate) fn break_property_longhand(property: &str) -> Option<&'static str> {
    use super::properties::PropertyId::*;
    let id = match property {
        "break-before" | "page-break-before" => BreakBefore,
        "break-after" | "page-break-after" => BreakAfter,
        "break-inside" | "page-break-inside" => BreakInside,
        _ => return None,
    };
    Some(super::property_defs::get(id).name)
}

/// Pending substitutions retain their shorthand source until cascade evaluation.
pub(crate) fn break_cssom_value(property: &str, value: &str, legacy_output: bool) -> Option<String> {
    if let Some(keyword) = super::rule::css_wide_keyword(value) {
        return Some(keyword.into());
    }
    let legacy_input = property.starts_with("page-break-");
    let longhand = break_property_longhand(property)?;
    if longhand == "break-inside" {
        let value = parse_break_inside(value, legacy_input)?;
        Some(if legacy_output { value.as_legacy_css_str() } else { value.as_css_str() }.into())
    } else {
        let value = parse_break_before_after(value, legacy_input)?;
        Some(if legacy_output { value.as_legacy_css_str() } else { value.as_css_str() }.into())
    }
}

pub(super) fn parse_scrollbar_gutter(value: &str) -> Option<&'static str> {
    let parts = super::syntax::split_component_values(value);
    match parts.as_slice() {
        [value] if super::syntax::keyword_eq(value, "auto") => Some("auto"),
        [value] if super::syntax::keyword_eq(value, "stable") => Some("stable"),
        [first, second] if
            (super::syntax::keyword_eq(first, "stable") && super::syntax::keyword_eq(second, "both-edges"))
            || (super::syntax::keyword_eq(first, "both-edges") && super::syntax::keyword_eq(second, "stable"))
            => Some("stable both-edges"),
        _ => None,
    }
}

pub(super) fn parse_column_count(value: &str) -> Option<Option<i32>> {
    let parts = super::syntax::split_component_values(value);
    let [part] = parts.as_slice() else { return None; };
    if super::syntax::keyword_eq(part, "auto") {
        Some(None)
    } else {
        super::calc::parse_positive_integer(part).map(Some)
    }
}

pub(super) fn parse_column_width(value: &str) -> Option<CssLength> {
    let parts = super::syntax::split_component_values(value);
    let [part] = parts.as_slice() else { return None; };
    if super::syntax::keyword_eq(part, "auto") {
        return Some(CssLength::Auto);
    }
    if super::calc::is_math_function(part) {
        return super::calc::parse_math_length_without_percentage(part);
    }
    let length = parse_box_length(part, BoxLengthGrammar::Padding)?;
    (!length.has_percentage()).then_some(length)
}

/// css-multicol-2 `column-height`: `auto | <length [0,∞]>`; like
/// `column-width`, percentages are not part of the grammar.
pub(super) fn parse_column_height(value: &str) -> Option<CssLength> {
    parse_column_width(value)
}

/// `columns: [ <'column-width'> || <'column-count'> ] [ / <'column-height'> ]?`
/// (css-multicol-2 §4.3). Omitted longhands take their initial values.
pub(super) fn parse_columns(value: &str) -> Option<(Option<i32>, CssLength, CssLength)> {
    let mut slashes = super::syntax::top_level_delimiters(value, b'/');
    let (head, height) = match slashes.next() {
        Some(slash) => {
            if slashes.next().is_some() { return None; }
            let tail = &value[slash + 1..];
            if super::syntax::split_component_values(tail).is_empty() { return None; }
            (&value[..slash], parse_column_height(tail)?)
        }
        None => (value, CssLength::Auto),
    };
    let (count, width) = parse_column_width_count(head)?;
    Some((count, width, height))
}

fn parse_column_width_count(value: &str) -> Option<(Option<i32>, CssLength)> {
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 2 { return None; }
    let mut count = None;
    let mut width = None;
    for part in parts {
        // An auto fills either omitted component; two autos reset both.
        if super::syntax::keyword_eq(part, "auto") { continue; }
        if let Some(Some(number)) = parse_column_count(part) {
            if count.replace(number).is_some() { return None; }
        } else {
            let length = parse_column_width(part)?;
            if width.replace(length).is_some() { return None; }
        }
    }
    Some((count, width.unwrap_or(CssLength::Auto)))
}

pub(super) fn parse_flex_flow(value: &str) -> Option<(FlexDirection, FlexWrap)> {
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 3 { return None; }
    let mut direction = None;
    let mut wrap = None;
    for part in parts {
        let keyword = super::syntax::keyword_token(part)?;
        match keyword.to_ascii_lowercase().as_str() {
            "row" | "row-reverse" | "column" | "column-reverse" if direction.is_none() => {
                direction = Some(match keyword.to_ascii_lowercase().as_str() {
                    "row-reverse" => FlexDirection::RowReverse,
                    "column" => FlexDirection::Column,
                    "column-reverse" => FlexDirection::ColumnReverse,
                    _ => FlexDirection::Row,
                });
            }
            "nowrap" | "wrap" | "wrap-reverse" | "balance" => {
                // `[ wrap | wrap-reverse ] || balance` may be split around
                // the direction; merge the halves through the one grammar.
                let merged = match wrap {
                    None => FlexWrap::parse(&keyword)?,
                    Some(FlexWrap::Wrap) => FlexWrap::parse(&format!("wrap {keyword}"))?,
                    Some(FlexWrap::WrapReverse) => FlexWrap::parse(&format!("wrap-reverse {keyword}"))?,
                    Some(FlexWrap::Balance) if keyword.eq_ignore_ascii_case("wrap")
                        || keyword.eq_ignore_ascii_case("wrap-reverse") =>
                        FlexWrap::parse(&format!("{keyword} balance"))?,
                    Some(_) => return None,
                };
                wrap = Some(merged);
            }
            _ => return None,
        }
    }
    Some((direction.unwrap_or(FlexDirection::Row), wrap.unwrap_or(FlexWrap::Nowrap)))
}

pub(super) fn parse_contain_intrinsic_size(value: &str) -> Option<[(CssLength, bool); 2]> {
    let parts = super::syntax::split_component_values(value);
    let mut index = 0;
    let width = parse_contain_intrinsic_component(&parts, &mut index)?;
    let height = if index == parts.len() {
        width.clone()
    } else {
        parse_contain_intrinsic_component(&parts, &mut index)?
    };
    (index == parts.len()).then_some([width, height])
}

fn parse_contain_intrinsic_component(
    parts: &[&str],
    index: &mut usize,
) -> Option<(CssLength, bool)> {
    let keyword = |token: &str, expected: &str| {
        token.eq_ignore_ascii_case(expected)
            || token.contains('\\')
                && super::syntax::name_token(token).is_some_and(|(name, consumed, function)| {
                    !function && consumed == token.len() && name.eq_ignore_ascii_case(expected)
                })
    };
    let token = *parts.get(*index)?;
    *index += 1;
    let auto = keyword(token, "auto");
    let token = if auto {
        let token = *parts.get(*index)?;
        *index += 1;
        token
    } else {
        token
    };
    let length = if keyword(token, "none") {
        CssLength::None
    } else if super::calc::is_math_function(token) {
        super::calc::parse_math_length_without_percentage(token)?
    } else {
        let length = parse_box_length(token, BoxLengthGrammar::Padding)?;
        if length.has_percentage() {
            return None;
        }
        length
    };
    Some((length, auto))
}

pub(super) fn parse_contain_intrinsic_axis(value: &str) -> Option<(CssLength, bool)> {
    let parts = super::syntax::split_component_values(value);
    let mut index = 0;
    let axis = parse_contain_intrinsic_component(&parts, &mut index)?;
    (index == parts.len()).then_some(axis)
}

pub(crate) fn parse_tab_size(value: &str) -> Option<TabSize> {
    if let Some(number) = super::calc::parse_nonnegative_number(value) {
        return Some(TabSize::Number(number));
    }
    let length = if super::calc::is_math_function(value.trim()) {
        super::calc::parse_math_length_without_percentage(value)?
    } else {
        parse_box_length(value, BoxLengthGrammar::Padding)?
    };
    (!length.has_percentage()).then_some(TabSize::Length(length))
}

/// Cache for parsed CSS length values — avoids re-parsing the same string
/// (e.g. "100%" or "calc(100% - 21.5rem)") thousands of times during cascade.
static LENGTH_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<String, CssLength>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

pub fn parse_length(v: &str) -> CssLength {
    let v = v.trim();
    if let Some(name) = super::syntax::keyword_token(v) {
        let keyword = if name.eq_ignore_ascii_case("auto") { Some(CssLength::Auto) }
            else if name.eq_ignore_ascii_case("min-content") { Some(CssLength::MinContent) }
            else if name.eq_ignore_ascii_case("max-content") { Some(CssLength::MaxContent) }
            else if name.eq_ignore_ascii_case("fit-content") { Some(CssLength::FitContent) }
            else if ["stretch", "-webkit-fill-available", "-moz-available"].iter()
                .any(|keyword| name.eq_ignore_ascii_case(keyword)) { Some(CssLength::Stretch) }
            else { None };
        if let Some(keyword) = keyword { return keyword; }
    }
    if v == "0" {
        return CssLength::Zero;
    }
    // Check cache for previously parsed values
    if let Ok(cache) = LENGTH_CACHE.lock() {
        if let Some(cached) = cache.get(v) {
            return cached.clone();
        }
    }
    let result = parse_length_inner(v);
    // Cache the result (only for non-trivial values)
    if v.len() > 4 {
        if let Ok(mut cache) = LENGTH_CACHE.lock() {
            if cache.len() < 50000 {
                cache.insert(v.to_string(), result.clone());
            }
        }
    }
    result
}

fn absolute_px(px: f32) -> CssLength {
    CssLength::Px(if px.is_finite() { px } else { px.clamp(-crate::types::MAX_LENGTH_PX, crate::types::MAX_LENGTH_PX) })
}

fn parse_length_inner(v: &str) -> CssLength {
    if let Some((name, consumed, true)) = super::syntax::name_token(v) {
        if name.eq_ignore_ascii_case("fit-content") {
            return super::syntax::function_body(v, consumed)
                .filter(|(_, end)| *end == v.len())
                .and_then(|(arg, _)| parse_box_length(arg, BoxLengthGrammar::Padding))
                .map(|length| CssLength::FitContentArg(Box::new(length)))
                .unwrap_or(CssLength::Auto);
        }
    }
    if let Some(result) = env_function_body(v) {
        return result.map(parse_env_length).unwrap_or(CssLength::Auto);
    }
    if super::calc::is_math_function(v) {
        return super::calc::parse_math_length(v);
    }
    // ⛔ Split the NUMBER from the UNIT, then match the unit exactly. A chain of
    // `ends_with` cannot do this safely, because unit names nest: `in` is a
    // suffix of `vmin`, so testing `in` before `vmin` parses `3vmin` as three
    // INCHES. The old chain got away with it only by not supporting `in`.
    //
    // Units are ASCII case-insensitive (CSS Values 4 §3.1), which the old
    // chain also did not honour — `10PX` fell through to `auto`.
    // `e` is exponent syntax only when a digit follows it — `3em` must not eat it.
    let (n, unit) = match super::syntax::number_and_unit(v) {
        Some(value) => value,
        None => return CssLength::Auto,
    };
    // css-values-4 §5.1: a literal that overflows f32 (`1e40px`) converts to
    // the closest supported value rather than invalidating the declaration.
    // Finite operands stay exact, since math functions clamp only their result.
    let n = if n.is_finite() { n } else { n.clamp(-crate::types::MAX_LENGTH_PX, crate::types::MAX_LENGTH_PX) };
    let unit = if unit.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(unit.to_ascii_lowercase())
    } else {
        unit
    };
    return match unit.as_ref() {
        "" => CssLength::Px(n), // unitless — treated as px, as before
        "%" => CssLength::Percent(n),
        "px" => CssLength::Px(n),
        "em" => CssLength::Em(n),
        "rem" => CssLength::Rem(n),
        "vw" => CssLength::Vw(n),
        "vh" => CssLength::Vh(n),
        // ── Absolute units, CSS Values 4 §6.2. Exact, not approximations:
        //    1in = 96px, 1cm = 96px/2.54, 1mm = cm/10, 1Q = cm/40,
        //    1pc = in/6, 1pt = in/72.
        //    A finite literal whose px conversion overflows (`1e37in`)
        //    saturates like an overflowing literal does.
        "in" => absolute_px(n * 96.0),
        "cm" => absolute_px(n * 96.0 / 2.54),
        "mm" => absolute_px(n * 96.0 / 25.4),
        "q" => absolute_px(n * 96.0 / 101.6),
        "pc" => absolute_px(n * 16.0),
        "pt" => absolute_px(n * 96.0 / 72.0),
        "vmin" => CssLength::Vmin(n),
        "vmax" => CssLength::Vmax(n),
        // ── Font-relative units, CSS Values 4 §6.1.1 ──
        //
        // Preserve metric identity until the consumer supplies the used font.
        // Fontless callers retain the shared resolver's CSS Values fallbacks.
        "ex" => CssLength::FontRelative(n, FontRelativeUnit::Ex),
        "ch" => CssLength::FontRelative(n, FontRelativeUnit::Ch),
        "ic" => CssLength::FontRelative(n, FontRelativeUnit::Ic),
        "cap" => CssLength::FontRelative(n, FontRelativeUnit::Cap),
        // Root-relative counterparts resolve against the ROOT font size.
        "rex" => CssLength::FontRelative(n, FontRelativeUnit::Rex),
        "rch" => CssLength::FontRelative(n, FontRelativeUnit::Rch),
        "ric" => CssLength::FontRelative(n, FontRelativeUnit::Ric),
        "rcap" => CssLength::FontRelative(n, FontRelativeUnit::Rcap),
        "lh" => CssLength::FontRelative(n, FontRelativeUnit::Lh),
        "rlh" => CssLength::FontRelative(n, FontRelativeUnit::Rlh),
        // ── Viewport variants, CSS Values 4 §6.1.2 ──
        //
        // The small, large and dynamic viewports coincide on a UA that shows
        // no dynamically-retracting toolbars, which is this one — so `svh`,
        // `lvh` and `dvh` are all `vh` here, and that is conforming rather
        // than an approximation.
        "svh" | "lvh" | "dvh" => CssLength::Vh(n),
        "svw" | "lvw" | "dvw" => CssLength::Vw(n),
        "svmin" | "lvmin" | "dvmin" => CssLength::Vmin(n),
        "svmax" | "lvmax" | "dvmax" => CssLength::Vmax(n),
        "vi" => CssLength::LogicalViewport(n, LogicalViewportUnit::Vi),
        "vb" => CssLength::LogicalViewport(n, LogicalViewportUnit::Vb),
        "svi" => CssLength::LogicalViewport(n, LogicalViewportUnit::Svi),
        "svb" => CssLength::LogicalViewport(n, LogicalViewportUnit::Svb),
        "lvi" => CssLength::LogicalViewport(n, LogicalViewportUnit::Lvi),
        "lvb" => CssLength::LogicalViewport(n, LogicalViewportUnit::Lvb),
        "dvi" => CssLength::LogicalViewport(n, LogicalViewportUnit::Dvi),
        "dvb" => CssLength::LogicalViewport(n, LogicalViewportUnit::Dvb),
        "cqw" => CssLength::Cqw(n),
        "cqh" => CssLength::Cqh(n),
        "cqi" => CssLength::Cqi(n),
        "cqb" => CssLength::Cqb(n),
        "cqmin" => CssLength::Cqmin(n),
        "cqmax" => CssLength::Cqmax(n),
        _ => CssLength::Auto,
    };
}

fn env_function_body(value: &str) -> Option<Option<&str>> {
    let (name, body_start, function) = super::syntax::name_token(value)?;
    if !function || !name.eq_ignore_ascii_case("env") {
        return None;
    }
    Some(
        super::syntax::function_body(value, body_start).and_then(|(body, end)| {
            let (trivia, _) = super::syntax::trivia_prefix(&value[end..]);
            (end + trivia == value.len()).then_some(body)
        }),
    )
}

fn env_arguments(inner: &str) -> Option<(std::borrow::Cow<'_, str>, bool, Option<&str>)> {
    let comma = super::syntax::top_level_delimiters(inner, b',').next();
    let (head, fallback) = match comma {
        Some(at) => (&inner[..at], Some(&inner[at + 1..])),
        None => (inner, None),
    };
    let (leading, _) = super::syntax::trivia_prefix(head);
    let (name, consumed, false) = super::syntax::name_token(&head[leading..])? else {
        return None;
    };
    if [
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "default",
    ]
    .iter()
    .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    let mut rest = &head[leading + consumed..];
    let mut indexed = false;
    loop {
        let (trivia, _) = super::syntax::trivia_prefix(rest);
        rest = &rest[trivia..];
        if rest.is_empty() {
            break;
        }
        let (number, unit, consumed) = super::syntax::numeric_token(rest)?;
        let text = &rest[..consumed];
        let digits = text.strip_prefix('+').unwrap_or(text);
        if !unit.is_empty() || number < 0.0 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        indexed = true;
        rest = &rest[consumed..];
    }
    Some((name, indexed, fallback))
}

fn parse_env_length(inner: &str) -> CssLength {
    let Some((name, indexed, fallback)) = env_arguments(inner) else {
        return CssLength::Auto;
    };
    if !indexed && is_zero_env_length(&name) {
        return CssLength::Zero;
    }
    fallback
        .map(|value| parse_length(value.trim()))
        .unwrap_or(CssLength::Auto)
}

fn parse_env_color(inner: &str) -> Option<Color> {
    let (name, indexed, fallback) = env_arguments(inner)?;
    if !indexed && is_zero_env_length(&name) {
        return None;
    }
    parse_color(fallback?.trim())
}

/// css-env-1 §2: whether `value` holds `env()` functions, and if so whether
/// each has an environment-variable name. Like `var()`, a well-formed
/// `env()` makes a declaration valid at parse time.
pub(super) fn env_functions_well_formed(value: &str) -> Option<bool> {
    let mut offset = 0;
    let mut found = false;
    while let Some((_, body_start)) = super::syntax::find_function(&value[offset..], "env") {
        found = true;
        let source = &value[offset..];
        let Some((body, end)) = super::syntax::function_body(source, body_start) else { return Some(false) };
        if env_arguments(body).is_none() {
            return Some(false);
        }
        offset += end;
    }
    found.then_some(true)
}

const MAX_ENV_SUBSTITUTION_DEPTH: usize = 128;

pub(super) fn resolve_environment_functions(value: &str) -> Option<String> {
    fn resolve(value: &str, depth: usize) -> Option<String> {
        if depth >= MAX_ENV_SUBSTITUTION_DEPTH {
            return None;
        }
        let mut out = super::syntax::ComponentWriter::default();
        let mut offset = 0;
        while let Some((start, body_start)) = super::syntax::find_function(&value[offset..], "env")
        {
            let source = &value[offset..];
            let (body, end) = super::syntax::function_body(source, body_start)?;
            let (name, indexed, fallback) = env_arguments(body)?;
            out.push(&source[..start]);
            if let Some(value) = environment_value(&name, indexed) {
                out.push(value);
            } else {
                out.push(&resolve(fallback?, depth + 1)?);
            }
            offset += end;
        }
        out.push(&value[offset..]);
        Some(out.finish())
    }
    resolve(value, 0)
}

/// css-env-1 §2: the UA-defined value of an environment variable, as the
/// tokens `env()` substitutes. This UA has no display cutout or virtual
/// keyboard, so those insets are zero, and no user text-scale preference, so
/// `preferred-text-scale` is 1 (Chrome 155 agrees). `titlebar-area-*` exist
/// only while a Window Controls Overlay is visible, which this UA never shows,
/// and `viewport-segment-*` only on a multi-segment display, so they are
/// unknown and take the fallback, as in Chrome.
pub(crate) fn environment_value(name: &str, indexed: bool) -> Option<&'static str> {
    if indexed { return None; }
    if is_zero_env_length(name) { return Some("0px"); }
    (name == "preferred-text-scale").then_some("1")
}

/// Whether `name` is a supported environment variable.
pub(crate) fn is_known_environment_variable(name: &str) -> bool {
    environment_value(name, false).is_some()
}

pub(crate) fn is_zero_env_length(name: &str) -> bool {
    matches!(
        name,
        "safe-area-inset-top"
            | "safe-area-inset-right"
            | "safe-area-inset-bottom"
            | "safe-area-inset-left"
            | "safe-area-max-inset-top"
            | "safe-area-max-inset-right"
            | "safe-area-max-inset-bottom"
            | "safe-area-max-inset-left"
            | "keyboard-inset-top"
            | "keyboard-inset-right"
            | "keyboard-inset-bottom"
            | "keyboard-inset-left"
            | "keyboard-inset-width"
            | "keyboard-inset-height"
    )
}

/// Split borrowed components at commas outside tokenized blocks, strings and URLs.
pub(crate) fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for comma in super::syntax::top_level_delimiters(s, b',') {
        parts.push(&s[start..comma]);
        start = comma + 1;
    }
    parts.push(&s[start..]);
    parts
}

/// Split a CSS value on whitespace while keeping parenthesized expressions
/// (calc, var, min, max, clamp, rgb, etc.) intact as single tokens.
pub fn split_css_shorthand_values(s: &str) -> Vec<String> {
    split_css_values(s)
}
pub(crate) fn split_css_values(s: &str) -> Vec<String> {
    super::syntax::split_component_values(s)
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// A length that reports NOT PARSING, instead of falling back to `auto`.
///
/// `parse_length` answers `CssLength::Auto` for anything it cannot read, which
/// is indistinguishable from the author writing `auto` — so an invalid
/// declaration overwrote the cascade's winner with `auto` rather than being
/// dropped (css-syntax-3 §9: a declaration with an invalid value is ignored).
/// Only the literal keyword legitimately produces `Auto`.
pub fn parse_length_checked(v: &str) -> Option<CssLength> {
    let t = v.trim();
    let l = parse_length(t);
    if matches!(l, CssLength::Auto) && !super::syntax::keyword_eq(t, "auto") {
        None
    } else {
        Some(l)
    }
}

/// CSS 2's legacy vertical-align surface. The expanded Inline 3 shorthand
/// needs separate baseline properties and is intentionally not accepted here.
pub(crate) fn parse_caption_side_checked(value: &str) -> Option<CaptionSide> {
    let value = super::syntax::keyword_token(value)?;
    // CSS 2.1 / Tables 3 #caption-side: `top | bottom` only (WPT and Chrome
    // reject left/right and the CSS Logical draft keywords).
    [CaptionSide::Top, CaptionSide::Bottom]
        .into_iter().find(|side| value.eq_ignore_ascii_case(side.as_css_str()))
}

pub(crate) fn parse_vertical_align_checked(value: &str) -> Option<VerticalAlign> {
    let components = super::syntax::split_component_tokens(value);
    let [value] = components.as_slice() else { return None; };
    if let Some(keyword) = super::syntax::keyword_token(value) {
        return [
            ("baseline", VerticalAlign::Baseline), ("sub", VerticalAlign::Sub),
            ("super", VerticalAlign::Super), ("top", VerticalAlign::Top),
            ("text-top", VerticalAlign::TextTop), ("middle", VerticalAlign::Middle),
            ("bottom", VerticalAlign::Bottom), ("text-bottom", VerticalAlign::TextBottom),
        ].into_iter().find_map(|(name, value)| keyword.eq_ignore_ascii_case(name).then_some(value));
    }
    parse_box_length(value, BoxLengthGrammar::Offset).filter(|value| !value.is_auto())
        .map(VerticalAlign::Length)
}

/// Checked legacy decoration shorthand. Omitted components are initial values,
/// not values retained from an earlier declaration.
#[derive(Clone, Debug)]
pub struct PreparedTextDecoration {
    pub line: TextDecoration,
    pub style: TextDecorationStyle,
    pub color: Option<Color>,
    pub thickness: CssLength,
    pub from_font: bool,
}

pub(crate) const TEXT_DECORATION_LONGHANDS: &[&str] = &[
    "text-decoration-line", "text-decoration-style", "text-decoration-color", "text-decoration-thickness",
];

pub(crate) fn parse_decoration_style(value: &str) -> Option<TextDecorationStyle> {
    let keyword = super::syntax::keyword_token(value)?;
    [("solid", TextDecorationStyle::Solid), ("double", TextDecorationStyle::Double),
        ("dotted", TextDecorationStyle::Dotted), ("dashed", TextDecorationStyle::Dashed),
        ("wavy", TextDecorationStyle::Wavy)].into_iter()
        .find_map(|(name, style)| keyword.eq_ignore_ascii_case(name).then_some(style))
}

pub(crate) fn parse_decoration_thickness(value: &str) -> Option<CssLength> {
    parse_box_length(value, BoxLengthGrammar::Padding)
        .or_else(|| (super::syntax::keyword_eq(value, "auto")
            || super::syntax::keyword_eq(value, "from-font")).then_some(CssLength::Auto))
}

pub(crate) fn set_decoration_thickness(style: &mut ComputedStyle, value: CssLength, from_font: bool) {
    super::decoration_thickness::clear(style);
    crate::set_if_changed!(style.box_.text_decoration_thickness, value);
    if style.rare().text_decoration_from_font != from_font {
        style.rare_mut().text_decoration_from_font = from_font;
    }
}

pub(crate) fn parse_text_decoration(value: &str) -> Option<PreparedTextDecoration> {
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() { return None; }
    let mut result = PreparedTextDecoration { line: TextDecoration::default(),
        style: TextDecorationStyle::Solid, color: None, thickness: CssLength::Auto, from_font: false };
    let (mut line_seen, mut none_seen, mut style_seen, mut color_seen, mut thickness_seen) =
        (false, false, false, false, false);
    // `<'text-decoration-line'>` is one component of the `||` group, so its
    // keywords are contiguous (WPT `text-decoration-invalid`: `overline blue
    // underline`).
    let mut line_closed = false;
    for token in tokens {
        let keyword = super::syntax::keyword_token(token);
        let word = keyword.as_deref().unwrap_or("");
        let line_keyword = ["none", "spelling-error", "grammar-error", "underline", "overline", "line-through", "blink"]
            .iter().any(|v| word.eq_ignore_ascii_case(v));
        if line_keyword && line_closed { return None; }
        if !line_keyword && line_seen { line_closed = true; }
        if word.eq_ignore_ascii_case("none") {
            if line_seen { return None; }
            line_seen = true;
            none_seen = true;
        } else if word.eq_ignore_ascii_case("spelling-error") || word.eq_ignore_ascii_case("grammar-error") {
            // css-text-decor-4 §2.1: a diagnostic line stands alone.
            if line_seen { return None; }
            if word.eq_ignore_ascii_case("spelling-error") { result.line.spelling_error = true; }
            else { result.line.grammar_error = true; }
            line_seen = true;
            none_seen = true;
        } else if ["underline", "overline", "line-through", "blink"].iter().any(|v| word.eq_ignore_ascii_case(v)) {
            if none_seen { return None; }
            let flag = if word.eq_ignore_ascii_case("underline") { &mut result.line.underline }
                else if word.eq_ignore_ascii_case("overline") { &mut result.line.overline }
                else if word.eq_ignore_ascii_case("line-through") { &mut result.line.strikethrough }
                else { &mut result.line.blink };
            if *flag { return None; }
            *flag = true;
            line_seen = true;
        } else if let Some(style) = parse_decoration_style(token) {
            if style_seen { return None; }
            result.style = style;
            style_seen = true;
        } else if let Some(thickness) = parse_decoration_thickness(token) {
            if thickness_seen { return None; }
            result.thickness = thickness;
            result.from_font = super::syntax::keyword_eq(token, "from-font");
            thickness_seen = true;
        } else {
            if color_seen { return None; }
            result.color = if super::syntax::keyword_eq(token, "currentcolor") { None }
                else { Some(parse_color(token)?) };
            color_seen = true;
        }
    }
    Some(result)
}

pub(crate) fn parse_decoration_line(value: &str) -> Option<TextDecoration> {
    let tokens = super::syntax::split_component_tokens(value);
    if !tokens.iter().all(|token| DECORATION_LINE_KEYWORDS.iter()
        .any(|name| super::syntax::keyword_eq(token, name))) { return None; }
    Some(parse_text_decoration(value)?.line)
}

const DECORATION_LINE_KEYWORDS: [&str; 7] =
    ["none", "underline", "overline", "line-through", "blink", "spelling-error", "grammar-error"];

pub(crate) fn decoration_inline_expansion(value: &str) -> Option<Vec<(&'static str, String)>> {
    if let Some(keyword) = super::css_wide_keyword(value) {
        return Some(TEXT_DECORATION_LONGHANDS.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let parsed = parse_text_decoration(value)?;
    let tokens = super::syntax::split_component_tokens(value);
    let mut lines = Vec::new();
    if parsed.line.underline { lines.push("underline"); }
    if parsed.line.overline { lines.push("overline"); }
    if parsed.line.strikethrough { lines.push("line-through"); }
    if parsed.line.blink { lines.push("blink"); }
    if parsed.line.spelling_error { lines.push("spelling-error"); }
    if parsed.line.grammar_error { lines.push("grammar-error"); }
    let style = match parsed.style { TextDecorationStyle::Solid => "solid", TextDecorationStyle::Double => "double",
        TextDecorationStyle::Dotted => "dotted", TextDecorationStyle::Dashed => "dashed", TextDecorationStyle::Wavy => "wavy" };
    // Keep a contextual colour expression intact for per-element computation.
    let color = tokens.iter().copied().find(|token|
        super::syntax::keyword_eq(token, "currentcolor") || parse_color(token).is_some())
        .unwrap_or("initial").to_owned();
    let line_specified = tokens.iter().any(|token| DECORATION_LINE_KEYWORDS
        .iter().any(|name| super::syntax::keyword_eq(token, name)));
    let style_specified = tokens.iter().any(|token| parse_decoration_style(token).is_some());
    let thickness_specified = tokens.iter().any(|token| parse_decoration_thickness(token).is_some());
    Some(TEXT_DECORATION_LONGHANDS.iter().copied().zip([
        if !line_specified { "initial".into() } else if lines.is_empty() { "none".into() } else { lines.join(" ") },
        if style_specified { style.into() } else { "initial".into() }, color,
        if !thickness_specified { "initial".into() } else if parsed.from_font { "from-font".into() }
            else { crate::html::serializer::serialize_length(&parsed.thickness) },
    ]).collect())
}

pub(crate) fn decoration_shorthand_css(values: &[String]) -> String {
    if values.len() != 4 || values.iter().any(String::is_empty) { return String::new(); }
    if values.iter().all(|value| value == &values[0]) && super::css_wide_keyword(&values[0]).is_some() {
        return values[0].clone();
    }
    if values.iter().any(|value| super::css_wide_keyword(value).is_some_and(|keyword| keyword != "initial")) {
        return String::new();
    }
    let defaults = ["none", "solid", "currentcolor", "auto"];
    // CSS Text Decoration's canonical component order is line, thickness,
    // style, colour. Omitted shorthand components are specified `initial`.
    let components = [0, 3, 1, 2].into_iter().filter_map(|index| {
        let value = &values[index];
        (!super::syntax::keyword_eq(value, "initial") && !super::syntax::keyword_eq(value, defaults[index]))
            .then_some(value.as_str())
    }).collect::<Vec<_>>();
    if components.is_empty() { "none".into() } else { components.join(" ") }
}

#[cfg(test)]
#[path = "../tests/test_vertical_align_grammar.rs"]
mod vertical_align_grammar_tests;

#[cfg(test)]
#[path = "../tests/test_text_decoration_grammar.rs"]
mod text_decoration_grammar_tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BoxLengthGrammar {
    Offset,
    Padding,
}

pub(super) fn box_length_grammar(id: properties::PropertyId) -> Option<BoxLengthGrammar> {
    use properties::PropertyId::*;
    match id {
        Margin | MarginTop | MarginRight | MarginBottom | MarginLeft | MarginBlock
        | MarginBlockStart | MarginBlockEnd | MarginInline | MarginInlineStart
        | MarginInlineEnd | Inset | Top | Right | Bottom | Left | InsetBlock | InsetBlockStart
        | InsetBlockEnd | InsetInline | InsetInlineStart | InsetInlineEnd => {
            Some(BoxLengthGrammar::Offset)
        }
        Padding | PaddingTop | PaddingRight | PaddingBottom | PaddingLeft | PaddingBlock
        | PaddingBlockStart | PaddingBlockEnd | PaddingInline | PaddingInlineStart
        | PaddingInlineEnd => Some(BoxLengthGrammar::Padding),
        _ => None,
    }
}

/// css-text-decor-4 §2.9.1 `text-decoration-inset`:
/// `<length-percentage>{1,2} | auto`.
pub(crate) fn parse_text_decoration_inset(value: &str) -> Option<crate::types::TextDecorationInset> {
    use crate::types::TextDecorationInset;
    let value = value.trim();
    if super::syntax::keyword_eq(value, "auto") { return Some(TextDecorationInset::Auto); }
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 2 { return None; }
    let one = |part: &str| parse_box_length(part, BoxLengthGrammar::Offset)
        .filter(|length| !matches!(length, CssLength::Auto));
    let start = one(parts[0])?;
    let end = if parts.len() == 2 { one(parts[1])? } else { start.clone() };
    Some(TextDecorationInset::Lengths(start, end))
}

/// Margin/inset allow auto and negative lengths; padding allows neither.
/// Math expressions retain their range until used-value resolution clamps them.
pub(super) fn parse_box_length(v: &str, grammar: BoxLengthGrammar) -> Option<CssLength> {
    let v = v.trim();
    // Intrinsic sizing functions are not <length-percentage> arguments. Reject
    // before parsing their bodies, including arbitrarily nested fit-content().
    if super::syntax::name_token(v).is_some_and(|(name, _, function)|
        function && name.eq_ignore_ascii_case("fit-content")) {
        return None;
    }
    if super::syntax::keyword_eq(v, "auto") {
        return matches!(grammar, BoxLengthGrammar::Offset).then_some(CssLength::Auto);
    }
    if let Ok(number) = v.parse::<f64>() {
        return (number == 0.0
            && super::syntax::number_and_unit(v).is_some_and(|(_, unit)| unit.is_empty()))
        .then_some(CssLength::Zero);
    }
    let value = parse_length_checked(v)?;
    let numeric = match &value {
        CssLength::Px(n)
        | CssLength::Em(n)
        | CssLength::Rem(n)
        | CssLength::FontRelative(n, _)
        | CssLength::Percent(n)
        | CssLength::Vw(n)
        | CssLength::Vh(n)
        | CssLength::LogicalViewport(n, _)
        | CssLength::Vmin(n)
        | CssLength::Vmax(n)
        | CssLength::Cqw(n)
        | CssLength::Cqh(n)
        | CssLength::Cqi(n)
        | CssLength::Cqb(n)
        | CssLength::Cqmin(n)
        | CssLength::Cqmax(n) => Some(*n),
        CssLength::Zero
        | CssLength::Calc(_)
        | CssLength::CalcExpr(_)
        | CssLength::Min(_)
        | CssLength::Max(_)
        | CssLength::Clamp(_) => None,
        _ => return None,
    };
    if numeric.is_some_and(|n| {
        !n.is_finite()
            || (matches!(grammar, BoxLengthGrammar::Padding)
                && n < 0.0
                && !super::calc::is_math_function(v))
    }) {
        return None;
    }
    Some(value)
}

const MAX_BOX_DECLARATION_PREPARATIONS: usize = 128;
const MAX_BOX_DECLARATION_SOURCE_BYTES: usize = 512;

#[derive(Default)]
struct BoxDeclarationPreparations {
    by_property: HashMap<
        properties::PropertyId,
        HashMap<String, super::rule::SharedCssPreparation<Vec<CssLength>>>,
    >,
    count: usize,
}

thread_local! {
    static BOX_DECLARATION_PREPARATIONS: std::cell::RefCell<BoxDeclarationPreparations> =
        std::cell::RefCell::new(BoxDeclarationPreparations::default());
}

#[cfg(test)]
thread_local! {
    static BOX_DECLARATION_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BOX_DECLARATION_TOKEN_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn box_component_has_environment_independent_source(source: &str) -> bool {
    super::syntax::keyword_eq(source, "auto")
        || super::syntax::number_and_unit(source).is_some_and(|(_, unit)| {
            [
                "", "%", "px", "em", "rem", "vw", "vh", "vmin", "vmax", "cqw", "cqh",
                "cqi", "cqb", "cqmin", "cqmax", "in", "cm", "mm", "q", "pc", "pt",
            ]
            .iter().any(|expected| unit.eq_ignore_ascii_case(expected))
        })
}

/// One box-grammar component; insets also accept anchor functions.
pub(super) fn parse_box_component(id: properties::PropertyId, v: &str, grammar: BoxLengthGrammar) -> Option<CssLength> {
    use properties::PropertyId::*;
    let inset = matches!(id, Inset | Top | Right | Bottom | Left | InsetBlock | InsetBlockStart
        | InsetBlockEnd | InsetInline | InsetInlineStart | InsetInlineEnd);
    if super::anchor::mentions_anchor(v) {
        // Margins accept anchor-size() only (css-anchor-position-1 §4.1).
        let context = if inset { super::anchor::AnchorContext::Inset } else { super::anchor::AnchorContext::Margin };
        return (grammar == BoxLengthGrammar::Offset).then(|| super::anchor::parse(v, context)).flatten();
    }
    parse_box_length(v, grammar)
}

pub(super) fn parse_box_declaration(
    id: properties::PropertyId,
    v: &str,
) -> Option<super::rule::SharedCssPreparation<Vec<CssLength>>> {
    let grammar = box_length_grammar(id)?;
    let reuse = v.len() <= MAX_BOX_DECLARATION_SOURCE_BYTES;
    #[cfg(test)]
    let reuse = reuse && !BOX_DECLARATION_REUSE_DISABLED.with(|disabled| disabled.get());
    if reuse && let Some(prepared) = BOX_DECLARATION_PREPARATIONS.with_borrow(|cache|
        cache.by_property.get(&id).and_then(|entries| entries.get(v)).cloned())
    {
        return Some(prepared);
    }
    let limit = property_defs::get(id).longhands.len().max(1);
    // Box grammar consumes component tokens, not whitespace-separated groups:
    // adjacent functions remain distinct, while e.g. 1px2px is one dimension.
    let parts = super::syntax::split_component_tokens(v);
    if parts.is_empty() || parts.len() > limit {
        return None;
    }
    #[cfg(test)]
    BOX_DECLARATION_TOKEN_PARSES.with(|count| count.set(count.get() + parts.len()));
    let values: Vec<_> = parts.iter().copied()
        .map(|p| parse_box_component(id, p, grammar))
        .collect::<Option<_>>()?;
    let prepared = super::rule::SharedCssPreparation::from(values);
    // These lengths remain symbolic until used-value resolution. Functions
    // and substitutions can consume environment inputs and are never retained.
    if reuse && parts.iter().all(|part| box_component_has_environment_independent_source(part)) {
        BOX_DECLARATION_PREPARATIONS.with_borrow_mut(|cache| {
            if cache.count < MAX_BOX_DECLARATION_PREPARATIONS {
                cache.by_property.entry(id).or_default().insert(v.to_owned(), prepared.clone());
                cache.count += 1;
            }
        });
    }
    Some(prepared)
}

#[cfg(test)]
mod box_declaration_preparation_tests {
    use super::*;
    use crate::css::{apply_cascade_vp, Stylesheet};
    use crate::types::{CssLength, WebCore};

    fn reset() {
        BOX_DECLARATION_PREPARATIONS.with_borrow_mut(|cache| *cache = BoxDeclarationPreparations::default());
        BOX_DECLARATION_TOKEN_PARSES.with(|count| count.set(0));
    }

    #[test]
    fn box_shorthand_component_tokens_accept_adjacent_functions_one_to_four_values() {
        use properties::PropertyId::*;
        let components = ["calc(1px + 2px)", "min(4px, 5px)",
            "max(5px, 6px)", "clamp(0px, 7px, 8px)"];
        for count in 1..=4 {
            let adjacent = components[..count].concat();
            let spaced = components[..count].join(" ");
            for id in [Padding, Margin, Inset] {
                let actual = parse_box_declaration(id, &adjacent).unwrap();
                let expected = parse_box_declaration(id, &spaced).unwrap();
                assert_eq!(actual, expected, "{id:?}: {adjacent}");
                assert_eq!(actual.len(), count);
                for (value, expected) in actual.iter().zip([3.0, 4.0, 6.0, 7.0]) {
                    assert_eq!(value.resolve(16.0, 100.0, 16.0), expected);
                }
            }
            for id in [PaddingInline, PaddingBlock, MarginInline, MarginBlock] {
                assert_eq!(parse_box_declaration(id, &adjacent).is_some(), count <= 2,
                    "logical shorthand arity: {id:?}: {adjacent}");
            }
        }
        for source in ["calc(3px)4px", "3px calc(4px)", "calc(3px)/**/calc(4px)"] {
            let values = parse_box_declaration(Padding, source).unwrap();
            assert_eq!(values.iter().map(|v| v.resolve(16.0, 100.0, 16.0))
                .collect::<Vec<_>>(), [3.0, 4.0], "{source}");
        }
    }

    #[test]
    fn box_shorthand_component_tokens_preserve_plain_grammar_and_invalid_arity() {
        use properties::PropertyId::*;
        for (source, expected) in [
            ("0", vec![CssLength::Zero]),
            ("1px 2%", vec![CssLength::Px(1.0), CssLength::Percent(2.0)]),
            ("1em 2rem 3px", vec![CssLength::Em(1.0), CssLength::Rem(2.0), CssLength::Px(3.0)]),
            ("1px 2px 3px 4px", (1..=4).map(|n| CssLength::Px(n as f32)).collect()),
        ] {
            for id in [Padding, Margin] {
                assert_eq!(parse_box_declaration(id, source).unwrap().as_slice(), expected.as_slice(),
                    "{id:?}: {source}");
            }
        }
        assert_eq!(parse_box_declaration(Margin, "auto -2px").unwrap().as_slice(),
            &[CssLength::Auto, CssLength::Px(-2.0)]);
        assert!(parse_box_declaration(Padding, "auto -2px").is_none());
        for source in ["", "1px2px", "1em2rem", "calc(1px)2px3px", "1px,2px",
            "1px/2px", "1", "1px invalid", "calc(1px)calc(2px)calc(3px)calc(4px)calc(5px)"]
        {
            for id in [Padding, Margin] {
                assert!(parse_box_declaration(id, source).is_none(), "{id:?}: {source}");
            }
        }
    }

    #[test]
    fn box_shorthand_component_tokens_cascade_adjacent_variable_fallbacks() {
        let components = [
            "calc(var(--base,6px) + var(--half,3px))",
            "var(--inline,15px)",
            "min(var(--tail,21px),30px)",
            "clamp(0px,var(--end,27px),40px)",
        ];
        for (variables, values) in [
            ("", [9.0, 15.0, 21.0, 27.0]),
            ("--base:10px; --half:2px; --inline:18px; --tail:22px; --end:28px;",
                [12.0, 18.0, 22.0, 28.0]),
        ] {
            for count in 1..=4 {
                let source = components[..count].concat();
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&format!(
                    "main {{ {variables} }} .item {{ padding:{source}; margin:{source}; }}"));
                sheet.rebuild_index();
                let mut root = WebCore::new("main");
                root.node_id = 1;
                let mut item = WebCore::new("p");
                item.node_id = 2;
                item.attributes.insert("class", "item");
                root.children.push(item);
                apply_cascade_vp(&mut root, &sheet, None, 16.0, 320.0, 480.0, 0, false);
                let style = &root.children[0].style;
                let indices = match count {
                    1 => [0, 0, 0, 0],
                    2 => [0, 1, 0, 1],
                    3 => [0, 1, 2, 1],
                    _ => [0, 1, 2, 3],
                };
                for sides in [
                    [&style.spacing.padding_top, &style.spacing.padding_right, &style.spacing.padding_bottom, &style.spacing.padding_left],
                    [&style.spacing.margin_top, &style.spacing.margin_right, &style.spacing.margin_bottom, &style.spacing.margin_left],
                ] {
                    for (actual, index) in sides.into_iter().zip(indices) {
                        assert_eq!(actual.resolve(16.0, 100.0, 16.0), values[index],
                            "{variables}: {source}, side index {index}");
                    }
                }
            }
        }
    }

    #[test]
    fn box_shorthand_component_tokens_preserve_invalid_pending_substitution() {
        for source in ["var(--absent)", "var(--absent,1px2px)",
            "calc(1px)var(--absent,2px3px)",
            "var(--absent,calc(1px)calc(2px)calc(3px)calc(4px)calc(5px))"]
        {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(
                ".item {{ margin:77px; padding:88px; }} .item {{ margin:{source}; padding:{source}; }}"));
            sheet.rebuild_index();
            let mut item = WebCore::new("p");
            item.node_id = 1;
            item.attributes.insert("class", "item");
            apply_cascade_vp(&mut item, &sheet, None, 16.0, 320.0, 480.0, 0, false);
            let style = &item.style;
            for value in [&style.spacing.padding_top, &style.spacing.padding_right, &style.spacing.padding_bottom,
                &style.spacing.padding_left, &style.spacing.margin_top, &style.spacing.margin_right,
                &style.spacing.margin_bottom, &style.spacing.margin_left]
            {
                assert_eq!(value.resolve(16.0, 100.0, 16.0), 0.0,
                    "invalid substituted winner must not revive earlier spacing: {source}");
            }
        }
    }

    #[test]
    fn box_declaration_preparation_reuses_symbolic_values_without_token_parsing() {
        reset();
        let first = parse_box_declaration(properties::PropertyId::Margin, "1em 2% -3px auto").unwrap();
        for _ in 0..1024 {
            let next = parse_box_declaration(properties::PropertyId::Margin, "1em 2% -3px auto").unwrap();
            assert!(first.shares_preparation(&next));
            assert_eq!(first, next);
        }
        assert_eq!(BOX_DECLARATION_TOKEN_PARSES.with(|count| count.get()), 4);
        assert_eq!(first.as_slice(), &[CssLength::Em(1.0), CssLength::Percent(2.0), CssLength::Px(-3.0), CssLength::Auto]);
        let mut detached = first.clone();
        detached[0] = CssLength::Px(99.0);
        let retained = parse_box_declaration(properties::PropertyId::Margin, "1em 2% -3px auto").unwrap();
        assert!(first.shares_preparation(&retained));
        assert!(!detached.shares_preparation(&retained));
        assert_eq!(retained[0], CssLength::Em(1.0));
        assert!(parse_box_declaration(properties::PropertyId::Padding, "1em 2% -3px auto").is_none(),
            "property grammar must not reuse margin validity for padding");
        let changed = parse_box_declaration(properties::PropertyId::Margin, "1em 2% -4px auto").unwrap();
        assert!(!first.shares_preparation(&changed));
        assert_ne!(first, changed);
    }

    #[test]
    fn box_declaration_preparation_excludes_contextual_invalid_and_oversized_sources() {
        for value in ["calc(1px + 2px)", "env(safe-area-inset-top)", "var(--space)", "inherit", "1px broken"] {
            reset();
            let first = parse_box_declaration(properties::PropertyId::Margin, value);
            let next = parse_box_declaration(properties::PropertyId::Margin, value);
            assert_eq!(first, next, "{value}");
            BOX_DECLARATION_PREPARATIONS.with_borrow(|cache| assert_eq!(cache.count, 0, "{value}"));
            if value == "1px broken" {
                assert_eq!(BOX_DECLARATION_TOKEN_PARSES.with(|count| count.get()), 4,
                    "invalid declarations must still take the canonical parser on both calls");
            }
        }
        reset();
        let value = format!("{}1px", " ".repeat(MAX_BOX_DECLARATION_SOURCE_BYTES));
        assert!(parse_box_declaration(properties::PropertyId::Padding, &value).is_some());
        BOX_DECLARATION_PREPARATIONS.with_borrow(|cache| assert_eq!(cache.count, 0));
    }

    #[test]
    fn box_declaration_preparation_retention_is_bounded_and_overflow_still_parses() {
        reset();
        for index in 0..MAX_BOX_DECLARATION_PREPARATIONS + 32 {
            let value = format!("{index}px");
            let parsed = parse_box_declaration(properties::PropertyId::Padding, &value).unwrap();
            assert_eq!(parsed.as_slice(), &[CssLength::Px(index as f32)]);
        }
        BOX_DECLARATION_PREPARATIONS.with_borrow(|cache| {
            assert_eq!(cache.count, MAX_BOX_DECLARATION_PREPARATIONS);
            assert_eq!(cache.by_property.values().map(HashMap::len).sum::<usize>(), cache.count);
        });
    }

    fn cascade(input: &WebCore, sheet: &Stylesheet, width: f32, disabled: bool) -> (WebCore, usize) {
        struct Reset(bool);
        impl Drop for Reset {
            fn drop(&mut self) { BOX_DECLARATION_REUSE_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _reset = Reset(BOX_DECLARATION_REUSE_DISABLED.with(|flag| flag.replace(disabled)));
        BOX_DECLARATION_TOKEN_PARSES.with(|count| count.set(0));
        let mut output = input.clone();
        apply_cascade_vp(&mut output, sheet, None, 16.0, width, 480.0, 0, false);
        (output, BOX_DECLARATION_TOKEN_PARSES.with(|count| count.get()))
    }

    fn assert_styles_equal(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}", actual.tag, actual.attributes.get("id"));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles_equal(actual, expected);
        }
    }

    #[test]
    fn box_declaration_preparation_matches_uncached_cascade_order_variables_pseudos_and_environment() {
        reset();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            main { --space:3px; font-size:20px }
            .item:nth-child(n) {
                margin:1em 2% 3px 4px; margin-left:5px;
                padding:2px 1rem; padding:2px invalid;
                margin-block:1em 2%; padding-inline:3px 4px;
                margin-inline-start:7px; direction:rtl;
                padding:3px 2vw!important; padding-left:9px!important;
            }
            .item::before { content:'X'; display:inline-block; margin:1px 2em; padding:var(--space) }
            @media(min-width:600px) { .item { writing-mode:vertical-rl; margin:2rem 3vw } }
        "#);
        sheet.rebuild_index();
        let mut root = WebCore::new("main");
        root.node_id = 1;
        for index in 0..128 {
            let mut node = WebCore::new("p");
            node.node_id = index + 2;
            node.attributes.insert("id", format!("item-{index}"));
            node.attributes.insert("class", "item");
            root.children.push(node);
        }
        for width in [320.0, 900.0] {
            let (actual, cached) = cascade(&root, &sheet, width, false);
            let (expected, uncached) = cascade(&root, &sheet, width, true);
            assert_styles_equal(&actual, &expected);
            assert!(actual.children[0].style.before_style.is_some(), "pseudo path must participate");
            assert!(cached * 8 < uncached, "token parses cached={cached}, uncached={uncached}");
        }
        let index = sheet.rules.iter().position(|rule| rule.original_selector == ".item:nth-child(n)").unwrap();
        sheet.rules[index].declarations.insert("margin".into(), "9px 4%".into());
        let parent = sheet.rules.iter().position(|rule| rule.original_selector == "main").unwrap();
        sheet.rules[parent].declarations.insert("font-size".into(), "30px".into());
        sheet.rebuild_index();
        let (actual, _) = cascade(&root, &sheet, 900.0, false);
        let (expected, _) = cascade(&root, &sheet, 900.0, true);
        assert_styles_equal(&actual, &expected);
    }
}

pub(super) fn is_radius_property(id: properties::PropertyId) -> bool {
    use properties::PropertyId::*;
    matches!(
        id,
        BorderRadius
            | BorderTopLeftRadius
            | BorderTopRightRadius
            | BorderBottomLeftRadius
            | BorderBottomRightRadius
            | BorderStartStartRadius
            | BorderStartEndRadius
            | BorderEndStartRadius
            | BorderEndEndRadius
    )
}

pub(super) fn border_width_limit(id: properties::PropertyId) -> Option<usize> {
    use properties::PropertyId::*;
    match id {
        BorderWidth => Some(4),
        BorderBlockWidth | BorderInlineWidth => Some(2),
        BorderTopWidth
        | BorderRightWidth
        | BorderBottomWidth
        | BorderLeftWidth
        | BorderBlockStartWidth
        | BorderBlockEndWidth
        | BorderInlineStartWidth
        | BorderInlineEndWidth => Some(1),
        _ => None,
    }
}

pub(crate) fn parse_border_spacing(value: &str) -> Option<[CssLength; 2]> {
    let parts = super::syntax::split_component_tokens(value);
    if !(1..=2).contains(&parts.len()) { return None; }
    let parse = |part: &str| {
        if super::calc::is_math_function(part) {
            return super::calc::parse_math_length_without_percentage(part);
        }
        let length = parse_box_length(part, BoxLengthGrammar::Padding)?;
        (!matches!(length, CssLength::Percent(_))).then_some(length)
    };
    let horizontal = parse(parts[0])?;
    let vertical = if parts.len() == 2 { parse(parts[1])? } else { horizontal.clone() };
    Some([horizontal, vertical])
}

pub(super) fn parse_border_width(value: &str) -> Option<CssLength> {
    // CSS Backgrounds 3 defines thin/medium/thick as 1px/3px/5px.
    const THIN_BORDER_WIDTH_PX: f32 = 1.0;
    const THICK_BORDER_WIDTH_PX: f32 = 5.0;
    let value = value.trim();
    let keyword = super::syntax::keyword_token(value);
    if keyword.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("thin")) {
        return Some(CssLength::Px(THIN_BORDER_WIDTH_PX));
    }
    if keyword.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("medium")) {
        return Some(super::apply::initial_border_width());
    }
    if keyword.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("thick")) {
        return Some(CssLength::Px(THICK_BORDER_WIDTH_PX));
    }
    if super::calc::is_math_function(value) {
        return super::calc::parse_math_length_without_percentage(value);
    }
    let length = parse_box_length(value, BoxLengthGrammar::Padding)?;
    (!matches!(length, CssLength::Percent(_))).then_some(length)
}

pub(super) fn border_declaration_valid(id: properties::PropertyId, value: &str) -> Option<bool> {
    use properties::PropertyId::*;
    match id {
        Outline => return Some(parse_outline_components(value).is_some()),
        OutlineWidth => return Some(parse_border_width(value).is_some()),
        OutlineOffset => return Some(parse_outline_offset(value).is_some()
            || super::syntax::keyword_eq(value.trim(), "inset")),
        OutlineStyle => return Some(parse_outline_style(value).is_some()),
        OutlineColor => return Some(super::syntax::keyword_eq(value.trim(), "auto") || is_color_component(value)),
        ColumnRule | RowRule => return Some(parse_line_rule_components(value).is_some()),
        ColumnRuleWidth | RowRuleWidth => return Some(parse_border_width(value).is_some()),
        ColumnRuleStyle | RowRuleStyle => return Some(try_parse_border_style(value).is_some()),
        ColumnRuleColor | RowRuleColor | RuleColor => return Some(super::gap_rule_colors::valid(value)),
        _ => {},
    }
    if let Some(limit) = border_width_limit(id) {
        let parts = super::syntax::split_component_tokens(value);
        return Some(
            (1..=limit).contains(&parts.len())
                && parts.iter().all(|part| parse_border_width(part).is_some()),
        );
    }
    let (limit, aspect) = match id {
        BorderStyle => (4, 1),
        BorderBlockStyle | BorderInlineStyle => (2, 1),
        BorderTopStyle
        | BorderRightStyle
        | BorderBottomStyle
        | BorderLeftStyle
        | BorderBlockStartStyle
        | BorderBlockEndStyle
        | BorderInlineStartStyle
        | BorderInlineEndStyle => (1, 1),
        BorderColor => (4, 2),
        BorderBlockColor | BorderInlineColor => (2, 2),
        BorderTopColor
        | BorderRightColor
        | BorderBottomColor
        | BorderLeftColor
        | BorderBlockStartColor
        | BorderBlockEndColor
        | BorderInlineStartColor
        | BorderInlineEndColor => (1, 2),
        Border | BorderTop | BorderRight | BorderBottom | BorderLeft | BorderBlock
        | BorderInline | BorderBlockStart | BorderBlockEnd | BorderInlineStart
        | BorderInlineEnd => (3, 0),
        _ => return None,
    };
    let parts = super::syntax::split_component_tokens(value);
    if !(1..=limit).contains(&parts.len()) {
        return Some(false);
    }
    let color = |part: &str| is_color_component(part);
    if aspect != 0 {
        return Some(parts.iter().all(|part| {
            if aspect == 1 {
                try_parse_border_style(part).is_some()
            } else {
                color(part)
            }
        }));
    }
    let mut seen = [false; 3];
    for part in parts {
        let aspect = if try_parse_border_style(part).is_some() {
            1
        } else if color(part) {
            2
        } else if parse_border_width(part).is_some() {
            0
        } else {
            return Some(false);
        };
        if seen[aspect] {
            return Some(false);
        }
        seen[aspect] = true;
    }
    Some(true)
}

/// `outline-style: auto | <outline-line-style>` (css-ui-4 §3.3): a border
/// style other than `hidden`, or `auto` (stored as `Solid` plus the flag).
pub(crate) fn parse_outline_style(value: &str) -> Option<(BorderStyle, bool)> {
    if super::syntax::keyword_token(value).is_some_and(|name| name.eq_ignore_ascii_case("auto")) {
        return Some((BorderStyle::Solid, true));
    }
    try_parse_border_style(value).filter(|style| *style != BorderStyle::Hidden).map(|style| (style, false))
}

/// The `outline` shorthand: `<'outline-width'> || <'outline-style'> ||
/// <'outline-color'>`, with `auto` among the styles and `hidden` excluded.
/// The flag is `outline-style: auto`.
pub(super) fn parse_outline_components(value: &str) -> Option<(CssLength, BorderStyle, Option<Color>, bool)> {
    let parts = super::syntax::split_component_values(value);
    fn is_auto(part: &str) -> bool {
        super::syntax::keyword_token(part).is_some_and(|name| name.eq_ignore_ascii_case("auto"))
    }
    let autos = parts.iter().filter(|part| is_auto(part)).count();
    if autos == 0 {
        if parts.iter().any(|part| try_parse_border_style(part) == Some(BorderStyle::Hidden)) { return None; }
        let (width, style, color) = parse_line_rule_components(value)?;
        return Some((width, style, color, false));
    }
    if autos > 1 || parts.len() > 3 { return None; }
    let rest: Vec<&str> = parts.into_iter().filter(|part| !is_auto(part)).collect();
    if rest.iter().any(|part| try_parse_border_style(part).is_some()) { return None; }
    if rest.is_empty() { return Some((super::apply::initial_border_width(), BorderStyle::Solid, None, true)); }
    let (width, _, color) = parse_line_rule_components(&rest.join(" "))?;
    Some((width, BorderStyle::Solid, color, true))
}

/// Shared unordered width/style/color grammar; omitted channels use CSS initials.
pub(super) fn parse_line_rule_components(value: &str) -> Option<(CssLength, BorderStyle, Option<Color>)> {
    let parts = super::syntax::split_component_values(value);
    if !(1..=3).contains(&parts.len()) { return None; }
    let mut width = None;
    let mut style = None;
    let mut color = None;
    let mut saw_color = false;
    for part in parts {
        if let Some(parsed) = try_parse_border_style(part) {
            if style.replace(parsed).is_some() { return None; }
        } else if is_color_component(part) {
            if saw_color { return None; }
            color = parse_color(part);
            saw_color = true;
        } else if let Some(parsed) = parse_border_width(part) {
            if width.replace(parsed).is_some() { return None; }
        } else { return None; }
    }
    Some((width.unwrap_or_else(super::apply::initial_border_width),
        style.unwrap_or(BorderStyle::None), color))
}

pub(super) fn parse_outline_offset(value: &str) -> Option<CssLength> {
    if super::calc::is_math_function(value) {
        return super::calc::parse_math_length_without_percentage(value);
    }
    let length = parse_box_length(value, BoxLengthGrammar::Offset)?;
    (!matches!(length, CssLength::Auto | CssLength::Percent(_))).then_some(length)
}

pub(super) fn radius_declaration_valid(id: properties::PropertyId, value: &str) -> bool {
    let shorthand = id == properties::PropertyId::BorderRadius;
    let valid_set = |input: &str| {
        let parts = super::syntax::split_component_values(input);
        (1..=if shorthand { 4 } else { 2 }).contains(&parts.len())
            && parts
                .into_iter()
                .all(|part| parse_box_length(part, BoxLengthGrammar::Padding).is_some())
    };
    let mut slashes = super::syntax::top_level_delimiters(value, b'/');
    if let Some(slash) = slashes.next() {
        shorthand
            && slashes.next().is_none()
            && valid_set(&value[..slash])
            && valid_set(&value[slash + 1..])
    } else {
        valid_set(value)
    }
}

pub fn parse_length_or_none(v: &str) -> CssLength {
    if v == "none" {
        CssLength::None
    } else {
        parse_length(v)
    }
}

#[cfg(test)]
pub(super) mod font_size_probe {
    thread_local! {
        static TYPED_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static PARSES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    pub(crate) struct Scope(bool, Option<usize>);
    impl Scope {
        pub(crate) fn enter(raw_oracle: bool) -> Self {
            Self(TYPED_DISABLED.with(|flag| flag.replace(raw_oracle)),
                PARSES.with(|count| count.replace(Some(0))))
        }
        pub(crate) fn reset(&self) { PARSES.with(|count| count.set(Some(0))); }
        pub(crate) fn count(&self) -> usize { PARSES.with(|count| count.get().unwrap()) }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            TYPED_DISABLED.with(|flag| flag.set(self.0));
            PARSES.with(|count| count.set(self.1));
        }
    }
    pub(crate) fn typed_disabled() -> bool { TYPED_DISABLED.with(|flag| flag.get()) }
    pub(super) fn record() {
        PARSES.with(|count| {
            if let Some(value) = count.get() { count.set(Some(value + 1)); }
        });
    }
}

#[cfg(test)]
#[path = "font_size_preparation_tests.rs"]
mod font_size_preparation_tests;

#[cfg(test)]
#[path = "border_component_tests.rs"]
mod border_component_tests;

pub fn parse_font_size_checked(v: &str) -> Option<CssLength> {
    #[cfg(test)]
    font_size_probe::record();
    let t = v.trim();
    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "xx-small" => CssLength::Px(9.0),
        "x-small" => CssLength::Px(10.0),
        "small" => CssLength::Px(13.0),
        "medium" => CssLength::Px(16.0),
        "large" => CssLength::Px(18.0),
        "x-large" => CssLength::Px(24.0),
        "xx-large" => CssLength::Px(32.0),
        "xxx-large" => CssLength::Px(48.0),
        "smaller" => CssLength::Em(0.83),
        "larger" => CssLength::Em(1.17),
        _ if t == "0" || t == "+0" || t == "-0" => CssLength::Zero,
        _ if t.parse::<f32>().is_ok() => return None,
        _ => parse_box_length(t, BoxLengthGrammar::Padding)?,
    }
    .into()
}

pub fn parse_font_size(v: &str) -> CssLength {
    parse_font_size_checked(v).unwrap_or(CssLength::Auto)
}

pub fn parse_line_height(v: &str) -> CssLength {
    parse_line_height_checked(v).unwrap_or(CssLength::Auto)
}

pub(crate) fn parse_line_height_checked(v: &str) -> Option<CssLength> {
    let v = v.trim();
    if super::font::font_keyword(v).as_deref() == Some("normal") {
        return Some(CssLength::Auto);
    }
    if let Some(n) = super::calc::parse_nonnegative_number(v) {
        return Some(CssLength::Em(n));
    }
    // `Em` is the number form, so an `em` length takes the one-term linear
    // calc form: lengths compute to absolute values and must not inherit as a
    // factor (CSS 2 §10.8.1; see `CssLength::inherited_line_height`).
    match parse_box_length(v, BoxLengthGrammar::Padding)? {
        CssLength::Em(n) if n != 0.0 => Some(CssLength::Calc(Box::new([0.0, 0.0, n, 0.0, 0.0, 0.0]))),
        other => Some(other),
    }
}

pub fn parse_overflow(v: &str) -> Overflow {
    match v {
        "hidden" => Overflow::Hidden,
        "clip" => Overflow::Clip,
        "scroll" => Overflow::Scroll,
        "auto" => Overflow::Auto,
        _ => Overflow::Visible,
    }
}

pub fn parse_overscroll(v: &str) -> OverscrollBehavior {
    match v.trim() {
        "none" => OverscrollBehavior::None,
        "contain" => OverscrollBehavior::Contain,
        _ => OverscrollBehavior::Auto,
    }
}

pub fn parse_border_style(v: &str) -> BorderStyle {
    try_parse_border_style(v).unwrap_or(BorderStyle::None)
}

pub(crate) fn try_parse_border_style(v: &str) -> Option<BorderStyle> {
    let name = super::syntax::keyword_token(v)?;
    [("none", BorderStyle::None), ("hidden", BorderStyle::Hidden),
        ("solid", BorderStyle::Solid), ("dashed", BorderStyle::Dashed),
        ("dotted", BorderStyle::Dotted), ("double", BorderStyle::Double),
        ("groove", BorderStyle::Groove), ("ridge", BorderStyle::Ridge),
        ("inset", BorderStyle::Inset), ("outset", BorderStyle::Outset)]
        .into_iter().find_map(|(keyword, style)| name.eq_ignore_ascii_case(keyword).then_some(style))
}

/// Parse a CSS color value into a `Color`.
pub(crate) fn light_dark_arguments(value: &str) -> Option<Option<(&str, &str)>> {
    let (name, body_start, function) = super::syntax::name_token(value)?;
    if !function || !name.eq_ignore_ascii_case("light-dark") {
        return None;
    }
    Some((|| {
        let (inner, end) = super::syntax::function_body(value, body_start)?;
        let (trailing, _) = super::syntax::trivia_prefix(&value[end..]);
        if end + trailing != value.len() {
            return None;
        }
        let mut commas = super::syntax::top_level_delimiters(inner, b',');
        let comma = commas.next()?;
        if commas.next().is_some() {
            return None;
        }
        Some((&inner[..comma], &inner[comma + 1..]))
    })())
}

/// A complete number or percentage, with literal precision retained for conversion.
fn color_number_component(value: &str, allow_none: bool) -> Option<(f64, bool)> {
    let value = value.trim();
    if allow_none && super::syntax::keyword_eq(value, "none") {
        return Some((0.0, false));
    }
    if super::is_math_function(value) {
        return super::calc::parse_math_number_or_percentage(value)
            .map(|(number, percentage)| (f64::from(number), percentage));
    }
    let (leading, _) = super::syntax::trivia_prefix(value);
    let (_, unit, consumed) = super::syntax::numeric_token(&value[leading..])?;
    let end = leading + consumed;
    let (trailing, _) = super::syntax::trivia_prefix(&value[end..]);
    if end + trailing != value.len() {
        return None;
    }
    let percentage = match unit.as_ref() {
        "" => false,
        "%" => true,
        _ => return None,
    };
    let number = value[leading..end - usize::from(percentage)].parse::<f64>().ok()?;
    number.is_finite().then_some((number, percentage))
}

/// Retain the legacy RGB helper's f32 contract and literal finite-range check.
fn rgb_component(value: &str, allow_none: bool) -> Option<(f32, bool)> {
    let (number, percentage) = color_number_component(value, allow_none)?;
    let number = number as f32;
    if !number.is_finite() && !super::is_math_function(value.trim()) {
        return None;
    }
    Some((number, percentage))
}

/// Recognize RGB aliases by their function token, then validate the whole body.
/// Comma syntax requires three channels of the same type; modern syntax allows
/// mixed types and missing components, with alpha only after a single slash.
fn rgb_function(source: &str) -> Option<Option<Color>> {
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let (name, start, function) = super::syntax::name_token(source)?;
    if !function || !(name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba")) {
        return None;
    }
    Some((|| {
        let (body, end) = super::syntax::function_body(source, start)?;
        let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
        if end + trailing != source.len() { return None; }
        let commas: Vec<_> = super::syntax::top_level_delimiters(body, b',').collect();
        let legacy = !commas.is_empty();
        let (channels, alpha) = if legacy {
            if super::syntax::top_level_delimiters(body, b'/').next().is_some()
                || !(commas.len() == 2 || commas.len() == 3) { return None; }
            let channels = [&body[..commas[0]], &body[commas[0]+1..commas[1]],
                &body[commas[1]+1..commas.get(2).copied().unwrap_or(body.len())]];
            (channels, commas.get(2).map(|&i| &body[i+1..]))
        } else {
            let mut slashes = super::syntax::top_level_delimiters(body, b'/');
            let slash = slashes.next();
            if slashes.next().is_some() { return None; }
            let parts = super::syntax::split_component_values(&body[..slash.unwrap_or(body.len())]);
            if parts.len() != 3 { return None; }
            ([parts[0], parts[1], parts[2]], slash.map(|i| &body[i+1..]))
        };
        let parsed = [rgb_component(channels[0], !legacy)?,
            rgb_component(channels[1], !legacy)?, rgb_component(channels[2], !legacy)?];
        if legacy && (parsed[0].1 != parsed[1].1 || parsed[0].1 != parsed[2].1) { return None; }
        let channels = parsed.map(|(n, percentage)| {
            (if percentage { n * 255.0 / 100.0 } else { n }).clamp(0.0, 255.0).round() as u8
        });
        let alpha = if let Some(alpha) = alpha {
            let (n, percentage) = rgb_component(alpha, !legacy)?;
            ((if percentage { n / 100.0 } else { n }).clamp(0.0, 1.0) * 255.0).round() as u8
        } else { 255 };
        Some(Color::rgba(channels[0], channels[1], channels[2], alpha))
    })())
}

/// A `<hue>`: a number of degrees or an `<angle>`, literal or calculated.
fn hue_component(value: &str, allow_none: bool) -> Option<f32> {
    let value = value.trim();
    if allow_none && super::syntax::keyword_eq(value, "none") { return Some(0.0); }
    if super::is_math_function(value) {
        // Infinite and NaN hues normalize to 0deg (css-color-4 §4.3); a
        // calculation needing element context also falls back to 0deg. One
        // whose type is not `<angle>` or `<number>` is invalid.
        let lower = value.to_ascii_lowercase();
        if !super::calc::math_is_angle_or_number(&lower) { return None; }
        return Some(super::calc::parse_math_angle_deg(&lower).or_else(|| super::calc::parse_calc_number(&lower))
            .filter(|deg| deg.is_finite()).unwrap_or(0.0));
    }
    let (number, unit) = super::syntax::number_and_unit(value)?;
    let factor = [("", 1.0), ("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f32::consts::PI), ("turn", 360.0)]
        .into_iter().find(|(name, _)| unit.eq_ignore_ascii_case(name))?.1;
    Some(number * factor).filter(|deg| deg.is_finite())
}

/// css-color-4 §7: `hsl()`/`hsla()`. The legacy comma form takes a hue, two
/// percentages and an optional alpha; the modern form three components that
/// may be numbers, percentages or `none`, then `/ alpha`. Anything else is
/// invalid (WPT `css-color/parsing/color-invalid.html`: `hsla(1,2,3,4,5)`).
fn hsl_function(source: &str) -> Option<Option<Color>> {
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let (name, start, function) = super::syntax::name_token(source)?;
    if !function || !(name.eq_ignore_ascii_case("hsl") || name.eq_ignore_ascii_case("hsla")) {
        return None;
    }
    Some((|| {
        let (body, end) = super::syntax::function_body(source, start)?;
        let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
        if end + trailing != source.len() { return None; }
        let commas: Vec<_> = super::syntax::top_level_delimiters(body, b',').collect();
        let legacy = !commas.is_empty();
        let (channels, alpha) = if legacy {
            if super::syntax::top_level_delimiters(body, b'/').next().is_some()
                || !(commas.len() == 2 || commas.len() == 3) { return None; }
            let channels = [&body[..commas[0]], &body[commas[0]+1..commas[1]],
                &body[commas[1]+1..commas.get(2).copied().unwrap_or(body.len())]];
            (channels, commas.get(2).map(|&i| &body[i+1..]))
        } else {
            let mut slashes = super::syntax::top_level_delimiters(body, b'/');
            let slash = slashes.next();
            if slashes.next().is_some() { return None; }
            let parts = super::syntax::split_component_values(&body[..slash.unwrap_or(body.len())]);
            if parts.len() != 3 { return None; }
            ([parts[0], parts[1], parts[2]], slash.map(|i| &body[i+1..]))
        };
        let hue = hue_component(channels[0], !legacy)?;
        let percent = |channel: &str| {
            let (number, percentage) = rgb_component(channel, !legacy)?;
            // The legacy form requires percentages.
            (!legacy || percentage).then_some((number / 100.0).clamp(0.0, 1.0))
        };
        let (saturation, lightness) = (percent(channels[1])?, percent(channels[2])?);
        let alpha = if let Some(alpha) = alpha {
            let (n, percentage) = rgb_component(alpha, !legacy)?;
            ((if percentage { n / 100.0 } else { n }).clamp(0.0, 1.0) * 255.0).round() as u8
        } else { 255 };
        let (r, g, b) = hsl_to_rgb(hue.rem_euclid(360.0) / 360.0, saturation, lightness);
        // ⛔ ROUND, do not truncate: `hsl(120 50% 50%)` is `rgb(64, 191, 64)`.
        Some(Color::rgba((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8, alpha))
    })())
}

/// css-color-5 §4: relative color syntax. Nested origins recurse through
/// `parse_color`, so their function openings are bounded first.
const MAX_RELATIVE_ORIGIN_FUNCTIONS: usize = 32;

/// A relative color resolved to the equivalent absolute color function, plus
/// the origin itself when every channel is its own keyword (an exact identity).
struct RelativeColor {
    absolute: String,
    identity: Option<Color>,
}

/// `Some(None)` is an invalid relative color; `None` is not a relative color.
fn relative_color(source: &str) -> Option<Option<RelativeColor>> {
    use super::color_interpolation::ColorInterpolationSpace as Space;
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let (name, start, function) = super::syntax::name_token(source)?;
    if !function { return None; }
    let name = name.to_ascii_lowercase();
    let (space, keywords) = match name.as_str() {
        "rgb" | "rgba" => (Some(Space::Srgb), ["r", "g", "b"]),
        "hsl" | "hsla" => (Some(Space::Hsl), ["h", "s", "l"]),
        "hwb" => (Some(Space::Hwb), ["h", "w", "b"]),
        "lab" => (Some(Space::Lab), ["l", "a", "b"]),
        "lch" => (Some(Space::Lch), ["l", "c", "h"]),
        "oklab" => (Some(Space::Oklab), ["l", "a", "b"]),
        "oklch" => (Some(Space::Oklch), ["l", "c", "h"]),
        "color" => (None, ["r", "g", "b"]),
        _ => return None,
    };
    let (body, end) = super::syntax::function_body(source, start)?;
    if !super::syntax::split_component_values(body).first()
        .is_some_and(|part| super::syntax::keyword_eq(part, "from"))
    {
        return None;
    }
    Some((|| {
        let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
        if end + trailing != source.len() || super::syntax::top_level_delimiters(body, b',').next().is_some() {
            return None;
        }
        let mut slashes = super::syntax::top_level_delimiters(body, b'/');
        let slash = slashes.next();
        if slashes.next().is_some() { return None; }
        let parts = super::syntax::split_component_values(&body[..slash.unwrap_or(body.len())]);
        let origin_source = *parts.get(1)?;
        // Bound all function openings, not only consecutive relative calls:
        // mixed color-function origins also recurse. Ignore comment contents.
        if super::syntax::normalize_input(origin_source).bytes().filter(|&byte| byte == b'(')
            .take(MAX_RELATIVE_ORIGIN_FUNCTIONS + 1).count() > MAX_RELATIVE_ORIGIN_FUNCTIONS
        {
            return None;
        }
        // Resolve a relative origin once, so nesting recurses linearly.
        let (origin, origin_authored) = match relative_color(origin_source) {
            Some(inner) => {
                let inner = inner?;
                let color = inner.identity.or_else(|| parse_color(&inner.absolute))?;
                (color, authored_color(&inner.absolute))
            }
            None => (parse_color(origin_source)?, authored_color(origin_source)),
        };
        let mut channels = &parts[2..];
        let (space, keywords, prefix) = match space {
            Some(space) => (space, keywords, format!("{name}(")),
            None => {
                let name = super::syntax::keyword_token(channels.first()?)?.to_ascii_lowercase();
                channels = &channels[1..];
                let (space, keywords) = match name.as_str() {
                    "srgb" => (Space::Srgb, keywords),
                    "srgb-linear" => (Space::SrgbLinear, keywords),
                    "display-p3" => (Space::DisplayP3, keywords),
                    "display-p3-linear" => (Space::DisplayP3Linear, keywords),
                    "a98-rgb" => (Space::A98Rgb, keywords),
                    "prophoto-rgb" => (Space::ProPhotoRgb, keywords),
                    "rec2020" => (Space::Rec2020, keywords),
                    "xyz" | "xyz-d65" => (Space::XyzD65, ["x", "y", "z"]),
                    "xyz-d50" => (Space::XyzD50, ["x", "y", "z"]),
                    _ => return None,
                };
                (space, keywords, format!("color({name} "))
            }
        };
        if channels.len() != 3 { return None; }
        // Channel keywords are numbers in the function's own units (§4.2).
        let slots = space.origin_slots(origin, origin_authored);
        let values = match space {
            Space::Srgb if prefix.starts_with("color") => slots.map(|value| value / 255.0),
            Space::Hsl | Space::Hwb => [slots[2], slots[0] * 100.0, slots[1] * 100.0],
            _ => slots,
        };
        let alpha = match origin_authored {
            Some(authored) if authored.missing[3] => 0.0,
            Some(super::color_interpolation::AuthoredColor { alpha: Some(alpha), .. }) => alpha / 255.0,
            _ => origin.a as f64 / 255.0,
        };
        let bindings = [(keywords[0], values[0]), (keywords[1], values[1]), (keywords[2], values[2]),
            ("alpha", alpha)];
        let hue = match space {
            Space::Hsl | Space::Hwb => Some(0),
            Space::Lch | Space::Oklch => Some(2),
            _ => None,
        };
        let mut absolute = prefix;
        for (index, channel) in channels.iter().enumerate() {
            if index > 0 { absolute.push(' '); }
            absolute.push_str(&relative_component(channel, &bindings, hue == Some(index))?);
        }
        absolute.push_str(" / ");
        let alpha_source = slash.map(|slash| body[slash + 1..].trim());
        absolute.push_str(&match alpha_source {
            Some(source) => relative_component(source, &bindings, false)?,
            None => format!("{alpha}"),
        });
        absolute.push(')');
        let identity = channels.iter().zip(keywords).all(|(channel, keyword)| super::syntax::keyword_eq(channel, keyword))
            .then(|| parse_alpha_component(absolute.rsplit_once(" / ")?.1.trim_end_matches(')'))
                .map(|alpha| Color { a: alpha, ..origin }))
            .flatten();
        Some(RelativeColor { absolute, identity })
    })())
}

/// One relative color component with its channel keywords bound, as an
/// absolute literal: `none`, a number, a percentage, or a hue in degrees.
fn relative_component(component: &str, bindings: &[(&str, f64)], hue: bool) -> Option<String> {
    if super::syntax::keyword_eq(component, "none") { return Some("none".into()); }
    let mut substituted = String::with_capacity(component.len());
    let mut rest = component;
    while let Some(first) = rest.chars().next() {
        let numeric = first.is_ascii_digit() || first == '.'
            || (matches!(first, '+' | '-') && rest[1..].starts_with(|c: char| c.is_ascii_digit() || c == '.'));
        if numeric && let Some((_, _, consumed)) = super::syntax::numeric_token(rest) {
            substituted.push_str(&rest[..consumed]);
            rest = &rest[consumed..];
        } else if let Some((name, consumed, function)) = super::syntax::name_token(rest) {
            match bindings.iter().find(|(keyword, _)| !function && name.eq_ignore_ascii_case(keyword)) {
                Some((_, value)) => substituted.push_str(&format!("{value}")),
                None => substituted.push_str(&rest[..consumed]),
            }
            rest = &rest[consumed..];
        } else {
            substituted.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    if let Some((number, percentage)) = super::calc::parse_math_number_or_percentage(&substituted) {
        return Some(if percentage { format!("{number}%") } else { format!("{number}") });
    }
    hue.then(|| super::calc::parse_css_angle_deg(&substituted).map(|degrees| format!("{degrees}deg"))).flatten()
}

/// An absolute `<alpha-value>` literal, clamped, in 0..255.
fn parse_alpha_component(source: &str) -> Option<u8> {
    if super::syntax::keyword_eq(source, "none") { return Some(0); }
    let (number, percentage) = super::calc::parse_math_number_or_percentage(source)?;
    Some(((if percentage { number / 100.0 } else { number }).clamp(0.0, 1.0) * 255.0).round() as u8)
}

thread_local! {
    static COLOR_SCHEME_CONTEXT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[must_use]
pub(crate) struct ColorSchemeContext(Option<bool>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for ColorSchemeContext {
    fn drop(&mut self) {
        COLOR_SCHEME_CONTEXT.with(|context| context.set(self.0));
    }
}

pub(crate) fn used_dark_scheme(scheme: &str, preference: crate::css::ColorSchemePreference) -> bool {
    let dark = super::syntax::contains_identifier(scheme, &["dark"]);
    let light = super::syntax::contains_identifier(scheme, &["light"]);
    dark && (!light || preference == crate::css::ColorSchemePreference::Dark)
}

/// css-color-adjust-1 §2.2: an embedded document normally paints over a
/// transparent canvas, but when the embedding element's used color scheme
/// differs from the embedded root's, its canvas is the opaque `Canvas`
/// colour of the embedded root's scheme. `None` means transparent.
pub(crate) fn embedded_canvas_color(embedder_scheme: &str, root_scheme: &str) -> Option<Color> {
    let preference = crate::css::color_scheme_preference();
    let root_dark = used_dark_scheme(root_scheme, preference);
    if used_dark_scheme(embedder_scheme, preference) == root_dark { return None; }
    system_color("canvas", root_dark)
}

pub(crate) fn color_scheme_context() -> Option<bool> {
    COLOR_SCHEME_CONTEXT.with(|context| context.get())
}

// Cascade scopes use the winning scheme; direct property application supplies a
// scope only when there is no cascade scope. Recursive color grammars share it.
pub(crate) fn enter_color_scheme(scheme: &str, replace: bool) -> ColorSchemeContext {
    let previous = color_scheme_context();
    if replace || previous.is_none() {
        COLOR_SCHEME_CONTEXT.with(|context| {
            context.set(Some(used_dark_scheme(scheme, crate::css::color_scheme_preference())))
        });
    }
    ColorSchemeContext(previous, std::marker::PhantomData)
}

/// Like `enter_color_scheme`, from an already resolved used scheme (always replaces).
pub(crate) fn enter_used_color_scheme(dark: bool) -> ColorSchemeContext {
    let previous = color_scheme_context();
    COLOR_SCHEME_CONTEXT.with(|context| context.set(Some(dark)));
    ColorSchemeContext(previous, std::marker::PhantomData)
}

pub(crate) const SYSTEM_COLOR_NAMES: &[&str] = &[
    "canvas", "canvastext", "linktext", "visitedtext", "activetext", "buttonface",
    "buttontext", "buttonborder", "field", "fieldtext", "highlight", "selecteditem",
    "highlighttext", "selecteditemtext", "graytext", "mark", "marktext", "accentcolor",
    "accentcolortext", "activeborder", "inactiveborder", "threeddarkshadow",
    "threedhighlight", "threedlightshadow", "threedshadow", "windowframe",
    "activecaption", "appworkspace", "background", "inactivecaption", "infobackground",
    "menu", "scrollbar", "window", "buttonhighlight", "buttonshadow", "threedface",
    "captiontext", "infotext", "menutext", "windowtext", "inactivecaptiontext",
];

pub(crate) fn color_value_needs_context(id: super::properties::PropertyId, value: &str) -> bool {
    let name = super::property_defs::get(id).name;
    let color_grammar = name == "color" || name.ends_with("-color") || matches!(name,
        "background" | "background-image" | "mask" | "mask-image" | "border-image"
        | "border-image-source" | "border" | "border-top" | "border-right" | "border-bottom"
        | "border-left" | "border-block" | "border-inline" | "border-block-start"
        | "border-block-end" | "border-inline-start" | "border-inline-end" | "outline"
        | "column-rule" | "text-decoration" | "text-emphasis" | "box-shadow" | "text-shadow"
        | "filter" | "backdrop-filter" | "fill" | "stroke");
    color_grammar && super::syntax::contains_identifier(value, SYSTEM_COLOR_NAMES)
}

/// The index into `SYSTEM_COLOR_NAMES` of a bare system color keyword
/// (escapes decoded, ASCII case-insensitive).
pub(crate) fn system_color_index(token: &str) -> Option<usize> {
    if token.contains('(') { return None; }
    SYSTEM_COLOR_NAMES.iter().position(|name| super::syntax::keyword_eq(token, name))
}

/// Whether `value` mentions any system color keyword.
pub(crate) fn mentions_system_color(value: &str) -> bool {
    super::syntax::contains_identifier(value, SYSTEM_COLOR_NAMES)
}

/// A system color's light or dark palette value, for forced colors mode.
pub(crate) fn forced_system_color(name: &str, prefer_dark: bool) -> Color {
    system_color(name, prefer_dark).unwrap_or(Color::BLACK)
}

/// A system colour's UA value in the light or dark palette.
pub(crate) fn system_color_value(name: &str, prefer_dark: bool) -> Option<Color> {
    system_color(name, prefer_dark)
}

fn system_color(name: &str, prefer_dark: bool) -> Option<Color> {
    // UA fallback palettes, not a claim of platform/forced-colors matching.
    // Keep matching foreground/background pairs together in one table.
    let (light, dark) = match name {
        "canvas" | "activecaption" | "appworkspace" | "background" | "inactivecaption"
        | "infobackground" | "menu" | "scrollbar" | "window" => ((255,255,255), (18,18,18)),
        "canvastext" | "captiontext" | "infotext" | "menutext" | "windowtext"
        | "buttontext" | "fieldtext" => ((0,0,0), (255,255,255)),
        "buttonface" | "buttonhighlight" | "buttonshadow" | "threedface" => ((240,240,240), (107,107,107)),
        "buttonborder" | "activeborder" | "inactiveborder" | "threeddarkshadow"
        | "threedhighlight" | "threedlightshadow" | "threedshadow" | "windowframe" => ((118,118,118), (255,255,255)),
        "field" => ((255,255,255), (59,59,59)),
        "linktext" => ((0,0,238), (158,158,255)),
        "visitedtext" => ((85,26,139), (208,173,240)),
        "activetext" => ((238,0,0), (255,158,158)),
        "highlight" | "selecteditem" | "accentcolor" => ((0,120,215), (0,120,215)),
        "highlighttext" | "selecteditemtext" | "accentcolortext" => ((255,255,255), (255,255,255)),
        "graytext" | "inactivecaptiontext" => ((128,128,128), (160,160,160)),
        "mark" => ((255,255,0), (255,255,0)),
        "marktext" => ((0,0,0), (0,0,0)),
        _ => return None,
    };
    let (r,g,b) = if prefer_dark { dark } else { light };
    Some(Color::rgb(r,g,b))
}

#[cfg(test)]
mod system_color_context_tests {
    use super::*;

    #[test]
    fn embedded_canvas_color_is_opaque_only_for_mismatched_schemes() {
        let white = system_color("canvas", false);
        let dark = system_color("canvas", true);
        assert_ne!(white, dark);
        for (preference, cases) in [
            ("light", [("normal", "normal", None), ("dark", "normal", white), ("normal", "dark", dark),
                ("dark", "dark", None), ("light dark", "light", None), ("light dark", "dark", dark)]),
            ("dark", [("normal", "normal", None), ("dark", "normal", white), ("normal", "dark", dark),
                ("dark", "dark", None), ("light dark", "light", white), ("light dark", "dark", None)]),
        ] {
            // The thread-local embedder preference stands in for the OS one.
            let _scope = crate::css::media_query::enter_embedded_image_color_scheme(preference);
            for (embedder, root, expected) in cases {
                assert_eq!(embedded_canvas_color(embedder, root), expected, "{preference}: {embedder} / {root}");
            }
        }
    }

    #[test]
    fn system_colors_use_direct_property_scheme() {
        let mut style = crate::types::ComputedStyle::default();
        style.text.color_scheme = "dark".into();
        crate::css::apply::apply_property(&mut style, "color", "CanvasText");
        assert_eq!(style.text.color, Color::WHITE);
        crate::css::apply::apply_property(&mut style, "background-color", r"C\61nvas");
        assert!(style.background.background_color.r < 64);
    }

    #[test]
    fn system_colors_compile_deferred_only_in_color_grammars() {
        use crate::css::properties::PropertyId;
        use crate::types::CssValue;
        for (id, source) in [
            (PropertyId::Color, "CanvasText"),
            (PropertyId::BoxShadow, "0 0 2px CanvasText"),
            (PropertyId::TextShadow, r"0 0 C\61nvasText"),
        ] {
            assert!(matches!(crate::css::rule::pre_parse_value(id, source), CssValue::Raw(_)), "{source}");
        }
        assert!(!matches!(crate::css::rule::pre_parse_value(PropertyId::Color, "red"), CssValue::Raw(_)));
    }

    #[test]
    fn system_colors_use_final_scheme_and_inherit_computed_colors() {
        let mut doc = crate::parse_html("<style>
            .dark { color: CanvasText; background-color: Canvas; color-scheme: dark }
            #important { color-scheme: dark !important; color: CanvasText }
            #variable { --scheme: dark; --ink: CanvasText; color: var(--ink); color-scheme: var(--scheme) }
            #explicit { color: CanvasText }
            </style>
            <div id='compiled' class='dark'>
              <span id='inherit' style='color-scheme:light'></span>
              <span id='explicit' style='color-scheme:light'></span>
            </div>
            <div id='inline' style='color:CanvasText;color-scheme:dark'></div>
            <div id='important'></div><div id='variable'></div>
            <div id='override' class='dark' style='color-scheme:light'></div>");
        for id in ["compiled", "inline", "important", "variable", "inherit"] {
            let node_id = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.get_node(node_id).unwrap().style.text.color, Color::WHITE, "{id}");
            assert_eq!(doc.computed_style_property(node_id, "color"), "rgb(255, 255, 255)", "{id}");
        }
        for id in ["explicit", "override"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color, Color::BLACK, "{id}");
        }
    }

    #[test]
    fn system_colors_nested_grammars_share_scheme_without_rewriting_other_tokens() {
        let declarations = r"color:CanvasText; background:linear-gradient(Canvas, CanvasText);
            border:2px solid ButtonText; box-shadow:0 0 2px CanvasText;
            text-shadow:1px 1px CanvasText; filter:drop-shadow(0 0 2px CanvasText);
            outline:1px solid CanvasText; font-family:Canvas; --token:Canvas;
            color-scheme:dark";
        let doc = crate::parse_html(&format!(
            "<style>#compiled {{{declarations}}}
             @supports (color:CanvasText) {{ #supports {{color:CanvasText;color-scheme:dark}} }}
             #variable {{ --ink:CanvasText; color-scheme:dark;
               border-color:var(--ink); box-shadow:0 0 2px var(--ink) }}
             #pseudo::before {{content:'Canvas';color:CanvasText;color-scheme:dark;
               filter:drop-shadow(0 0 2px CanvasText)}}
             </style><div id='compiled'></div><div id='inline' style='{declarations}'></div>
             <div id='supports'></div><div id='variable'></div><div id='pseudo'></div>"
        ));
        for id in ["compiled", "inline"] {
            let style = &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style;
            assert_eq!(style.text.color, Color::WHITE, "{id}");
            assert_eq!(style.border.border_top_color, Color::WHITE, "{id}");
            assert_eq!(style.border.outline_color, Color::WHITE, "{id}");
            assert_eq!(style.effects.box_shadow[0].color, Color::WHITE, "{id}");
            assert_eq!(style.text_shadow[0].color, Color::WHITE, "{id}");
            assert_eq!(style.rare().gradient_stops[0].color, Color::rgb(18,18,18), "{id}");
            assert_eq!(style.rare().gradient_stops[1].color, Color::WHITE, "{id}");
            assert!(matches!(style.effects.css_filter.ops[0], crate::types::FilterOp::DropShadow { color: Color::WHITE, .. }), "{id}");
            assert_eq!(style.font.font_family, "Canvas", "{id}");
            assert_eq!(style.custom_props.get("--token").map(String::as_str), Some("Canvas"), "{id}");
        }
        let variable = &doc.get_node(doc.get_element_by_id("variable").unwrap()).unwrap().style;
        assert_eq!(variable.border.border_top_color, Color::WHITE);
        assert_eq!(variable.effects.box_shadow[0].color, Color::WHITE);
        let supported = &doc.get_node(doc.get_element_by_id("supports").unwrap()).unwrap().style;
        assert_eq!(supported.text.color, Color::WHITE);
        let pseudo = &doc.get_node(doc.get_element_by_id("pseudo").unwrap()).unwrap().style;
        assert_eq!(pseudo.before_style.as_ref().unwrap().text.color, Color::WHITE);
        assert!(matches!(pseudo.before_style.as_ref().unwrap().effects.css_filter.ops[0],
            crate::types::FilterOp::DropShadow { color: Color::WHITE, .. }));
        assert_eq!(pseudo.before_content, "Canvas");

        use crate::css::properties::PropertyId;
        for (id, source) in [
            (PropertyId::FontFamily, "Canvas"),
            (PropertyId::Content, "'Canvas'"),
            (PropertyId::BackgroundImage, "url('#Canvas')"),
            (PropertyId::BackgroundImage, "url(Canvas)"),
            (PropertyId::BackgroundImage, "url(#Canvas)"),
            (PropertyId::BackgroundImage, "image-set(url(Canvas) 1x type('Canvas'))"),
        ] {
            assert!(!color_value_needs_context(id, source), "{source}");
        }
        let mut style = crate::types::ComputedStyle::default();
        style.text.color_scheme = "dark".into();
        crate::css::apply::apply_property(&mut style, "background-image", "url(#Canvas)");
        assert_eq!(style.background.background_image_url, "#Canvas");
    }

    #[test]
    fn system_colors_cssom_and_scheme_rollback_are_contextual() {
        let mut doc = crate::parse_html("<style>
          @layer base, overrides;
          @layer base { .rollback {color-scheme:dark} }
          @layer overrides { .rollback {color-scheme:light;color-scheme:revert-layer} }
          .rollback {color:CanvasText}
          #reset {color-scheme:dark;color-scheme:initial;color:CanvasText}
          #fallback {color-scheme:dark;color-scheme:only;color:CanvasText}
          #inline-layer {color-scheme:dark !important;color:CanvasText}
          #invalid {color-scheme:dark; color-scheme:var(--missing);color:CanvasText}
          #invalid-token {color-scheme:dark;--bad:123px;color-scheme:var(--bad);color:CanvasText}
          #normal {color:light-dark(black, white); color-scheme:dark !important}
          #shadow {color-scheme:dark; box-shadow:0 0 2px CanvasText;
            text-shadow:0 0 2px CanvasText;background:linear-gradient(Canvas,CanvasText)}
          </style><div id='rollback' class='rollback'></div><div id='reset'></div>
          <div id='invalid'></div><div id='invalid-token'></div><div id='normal'></div><div id='shadow'></div><div id='fallback'></div>
          <div id='inline-fallback' style='color-scheme:dark;color-scheme:only;color:CanvasText'></div>
          <div id='inline-layer' style='color-scheme:revert-layer !important'></div>");
        for (id, color) in [("rollback", Color::WHITE), ("reset", Color::BLACK),
            ("invalid", Color::BLACK), ("invalid-token", Color::BLACK), ("normal", Color::WHITE), ("fallback", Color::WHITE),
            ("inline-fallback", Color::WHITE), ("inline-layer", Color::WHITE)] {
            let node_id = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.get_node(node_id).unwrap().style.text.color, color, "{id}");
            assert_eq!(doc.computed_style_property(node_id, "color-scheme"),
                if color == Color::WHITE { "dark" } else { "normal" }, "{id}");
        }
        let id = doc.get_element_by_id("shadow").unwrap();
        for property in ["box-shadow", "text-shadow", "background-image"] {
            let value = doc.computed_style_property(id, property);
            assert!(!value.contains("Canvas"), "{property}: {value}");
            assert!(value.contains("255"), "{property}: {value}");
        }
    }

    #[test]
    fn system_colors_state_scopes_do_not_leak_to_siblings() {
        let doc = crate::parse_html("<style>
            #first {color:CanvasText}
            #first:hover {color:CanvasText; color-scheme:dark !important}
            #second {color:CanvasText;color-scheme:dark}
            #second:hover {color:CanvasText;color-scheme:light}
            #third {color:CanvasText}
            </style><div id='first'></div><div id='second'></div><div id='third'></div>");
        let first = &doc.get_node(doc.get_element_by_id("first").unwrap()).unwrap().style;
        assert_eq!(first.text.color, Color::BLACK);
        assert_eq!(first.hover_style.as_ref().unwrap().text.color, Color::WHITE);
        let second = &doc.get_node(doc.get_element_by_id("second").unwrap()).unwrap().style;
        assert_eq!(second.text.color, Color::WHITE);
        assert_eq!(second.hover_style.as_ref().unwrap().text.color, Color::BLACK);
        let third = &doc.get_node(doc.get_element_by_id("third").unwrap()).unwrap().style;
        assert_eq!(third.text.color, Color::BLACK);
        assert_eq!(color_scheme_context(), None);
    }

    #[test]
    fn system_palette_scope_restores_and_light_dark_reuses_selection() {
        use crate::css::ColorSchemePreference::{Dark, Light};
        assert!(!used_dark_scheme("normal", Dark));
        assert!(!used_dark_scheme("only light", Dark));
        assert!(used_dark_scheme("dark", Light));
        assert!(used_dark_scheme("light dark", Dark));
        assert!(!used_dark_scheme("dark light", Light));
        assert_eq!(parse_color("CanvasText"), Some(Color::BLACK));
        {
            let _dark = enter_color_scheme("dark", true);
            assert_eq!(parse_color("CanvasText"), Some(Color::WHITE));
            assert_eq!(parse_color("light-dark(red, CanvasText)"), Some(Color::WHITE));
            assert_eq!(parse_color("color-mix(in srgb, CanvasText, CanvasText)"), Some(Color::WHITE));
            assert_eq!(parse_color("WindowText"), Some(Color::WHITE));
            for name in SYSTEM_COLOR_NAMES {
                assert!(parse_color(name).is_some(), "{name}");
            }
            {
                let _light = enter_color_scheme("light", true);
                assert_eq!(parse_color("CanvasText"), Some(Color::BLACK));
            }
            assert_eq!(parse_color("CanvasText"), Some(Color::WHITE));
        }
        assert_eq!(parse_color("CanvasText"), Some(Color::BLACK));
    }

    fn cascade_both(serial: &mut crate::types::WebCore, parallel: &mut crate::types::WebCore,
        sheet: &crate::css::Stylesheet) {
        let none = std::collections::HashSet::new();
        crate::css::cascade::apply_cascade_vp(serial, sheet, None, 16.0, 800.0, 600.0, 0, false);
        assert_eq!(color_scheme_context(), None);
        crate::css::cascade_parallel::apply_cascade_parallel(parallel, sheet, None,
            16.0, 800.0, 600.0, 0, false, &none, &none, 0, "");
        assert_eq!(color_scheme_context(), None);
        let styles = |root: &crate::types::WebCore| {
            let mut result = Vec::new();
            crate::Document::walk_all(root, &mut |node| {
                result.push((node.node_id, format!("{:?}", node.style)));
            });
            result
        };
        assert_eq!(styles(serial), styles(parallel));
    }

    fn assert_node_color(root: &crate::types::WebCore, id: &str, color: Color) {
        let mut found = false;
        crate::Document::walk_all(root, &mut |node| {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                assert_eq!(node.style.text.color, color, "{id}");
                found = true;
            }
        });
        assert!(found, "{id}");
    }

    #[test]
    fn system_colors_serial_parallel_and_nested_inheritance_agree() {
        let doc = crate::parse_html("<section id='dark'>
            <div id='light'><i id='inherited'></i><i id='explicit'></i>
              <b id='nested-dark'><i id='nested-inherit'></i></b>
            </div></section><p id='sibling'></p>");
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#dark {color-scheme:dark;color:CanvasText}
            #light {color-scheme:light} #explicit {color:CanvasText}
            #nested-dark {color-scheme:dark;color:CanvasText}
            #sibling {color:CanvasText}");
        sheet.rebuild_index();
        let mut serial = doc.root.clone();
        let mut parallel = doc.root.clone();
        for _ in 0..2 {
            cascade_both(&mut serial, &mut parallel, &sheet);
            for (id, color) in [("dark", Color::WHITE), ("light", Color::WHITE),
                ("inherited", Color::WHITE), ("explicit", Color::BLACK),
                ("nested-dark", Color::WHITE), ("nested-inherit", Color::WHITE),
                ("sibling", Color::BLACK)] {
                assert_node_color(&serial, id, color);
            }
        }
    }

    #[test]
    #[ignore = "mutates process-wide preference; run alone with --ignored --test-threads=1"]
    fn system_colors_preference_changes_recascade_both_paths() {
        use crate::css::ColorSchemePreference::{Dark, Light};
        struct RestorePreference(crate::css::ColorSchemePreference);
        impl Drop for RestorePreference {
            fn drop(&mut self) { crate::css::set_color_scheme_preference(self.0); }
        }
        let _restore = RestorePreference(crate::css::color_scheme_preference());
        let doc = crate::parse_html("<section id='adaptive'><b id='inherited'></b>
            <i id='explicit-light'></i><i id='explicit-dark'></i></section>");
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#adaptive {color:CanvasText;background:Canvas;
            color-scheme:light dark;box-shadow:0 0 2px CanvasText}
            #inherited {color-scheme:light}
            #explicit-light {color:CanvasText;color-scheme:only light}
            #explicit-dark {color:CanvasText;color-scheme:only dark}");
        sheet.rebuild_index();
        let mut serial = doc.root.clone();
        let mut parallel = doc.root.clone();
        for (preference, color) in [(Light, Color::BLACK), (Dark, Color::WHITE), (Light, Color::BLACK)] {
            crate::css::set_color_scheme_preference(preference);
            cascade_both(&mut serial, &mut parallel, &sheet);
            assert_node_color(&serial, "adaptive", color);
            assert_node_color(&serial, "inherited", color);
            assert_node_color(&serial, "explicit-light", Color::BLACK);
            assert_node_color(&serial, "explicit-dark", Color::WHITE);
        }
    }

    #[test]
    fn system_color_context_is_thread_local_and_unwind_safe() {
        assert_eq!(color_scheme_context(), None);
        {
            let _dark = enter_color_scheme("dark", true);
            assert_eq!(std::thread::spawn(|| parse_color("CanvasText")).join().unwrap(), Some(Color::BLACK));
            let result = std::panic::catch_unwind(|| {
                let _light = enter_color_scheme("light", true);
                panic!("exercise context restoration");
            });
            assert!(result.is_err());
            assert_eq!(parse_color("CanvasText"), Some(Color::WHITE));
        }
        assert_eq!(color_scheme_context(), None);
    }
}

#[cfg(test)]
pub(super) mod solid_background_probe {
    thread_local! {
        static TYPED_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WORK: std::cell::Cell<Option<[usize; 2]>> = const { std::cell::Cell::new(None) };
    }
    pub(crate) struct Scope(bool, Option<[usize; 2]>);
    impl Scope {
        pub(crate) fn enter(raw_oracle: bool) -> Self {
            Self(TYPED_DISABLED.with(|flag| flag.replace(raw_oracle)),
                WORK.with(|work| work.replace(Some([0; 2]))))
        }
        pub(crate) fn reset(&self) { WORK.with(|work| work.set(Some([0; 2]))); }
        pub(crate) fn work(&self) -> [usize; 2] { WORK.with(|work| work.get().unwrap()) }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            TYPED_DISABLED.with(|flag| flag.set(self.0));
            WORK.with(|work| work.set(self.1));
        }
    }
    pub(crate) fn typed_disabled() -> bool { TYPED_DISABLED.with(|flag| flag.get()) }
    fn record(index: usize) {
        WORK.with(|work| {
            if let Some(mut counts) = work.get() {
                counts[index] += 1;
                work.set(Some(counts));
            }
        });
    }
    pub(super) fn record_color() { record(0); }
    pub(crate) fn record_raw_background() { record(1); }
}

#[cfg(test)]
#[path = "solid_background_preparation_tests.rs"]
mod solid_background_preparation_tests;

/// A colour function that names `currentcolor` inside it (css-color-5
/// `color-mix(in hsl, transparent 0%, currentColor 100%)`, relative colours),
/// resolved with `current` as the element's `color`. The bare keyword and
/// plain colours are not one (`None`).
pub(crate) fn parse_color_with_current_color(part: &str, current: Color) -> Option<Color> {
    let lower = part.to_ascii_lowercase();
    if !part.is_ascii() || !lower.contains("currentcolor") || super::syntax::keyword_eq(part, "currentcolor") {
        return None;
    }
    let replacement = format!("rgb({} {} {} / {})", current.r, current.g, current.b,
        f32::from(current.a) / 255.0);
    let mut out = String::with_capacity(part.len() + 16);
    let mut rest = 0;
    while let Some(found) = lower[rest..].find("currentcolor") {
        out.push_str(&part[rest..rest + found]);
        out.push_str(&replacement);
        rest += found + "currentcolor".len();
    }
    out.push_str(&part[rest..]);
    parse_color(&out)
}

/// Whether `part` is a colour function holding `currentcolor` (see
/// `parse_color_with_current_color`); its computed value keeps the keyword,
/// so it is resolved per element in `apply::finalize_current_color`.
pub(crate) fn is_current_color_function(part: &str) -> bool {
    // A byte scan first, so ordinary colors allocate nothing.
    part.is_ascii() && part.len() > "currentcolor".len()
        && part.as_bytes().windows(12).any(|window| window.eq_ignore_ascii_case(b"currentcolor"))
        && !super::syntax::keyword_eq(part, "currentcolor") && parse_color(part).is_none()
        && parse_color_with_current_color(part, Color::BLACK).is_some()
}

/// `<color>` as a shorthand component: a colour, `currentcolor`, or a colour
/// function holding `currentcolor`.
pub(crate) fn is_color_component(part: &str) -> bool {
    super::syntax::keyword_eq(part, "currentcolor") || parse_color(part).is_some()
        || is_current_color_function(part)
}

pub fn parse_color(v: &str) -> Option<Color> {
    #[cfg(test)]
    solid_background_probe::record_color();
    if let Some(result) = light_dark_arguments(v.trim()) {
        let (light, dark) = result?;
        let light = parse_color(light.trim())?;
        let dark = parse_color(dark.trim())?;
        return Some(if color_scheme_context().unwrap_or(false) { dark } else { light });
    }
    if let Some(result) = env_function_body(v.trim()) {
        return parse_env_color(result?);
    }
    // ⛔ Keywords are ASCII case-insensitive (css-values-4 §3.1). Matching the
    // table byte-exactly dropped `bgcolor="White"` and `color="Red"`, which
    // legacy presentational HTML still ships, leaving the element at its default.
    let source = v.trim();
    let keyword = super::syntax::keyword_token(source);
    let value = keyword.as_deref().unwrap_or(source);
    let lowered = if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(value.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(value)
    };
    let v = lowered.as_ref();

    if let Some(color) = system_color(v, color_scheme_context().unwrap_or(false)) {
        return Some(color);
    }

    // Named colors
    let named = match v {
        "black" => Some(Color::rgb(0, 0, 0)),
        "white" => Some(Color::rgb(255, 255, 255)),
        "red" => Some(Color::rgb(255, 0, 0)),
        "green" => Some(Color::rgb(0, 128, 0)),
        "blue" => Some(Color::rgb(0, 0, 255)),
        "yellow" => Some(Color::rgb(255, 255, 0)),
        "orange" => Some(Color::rgb(255, 165, 0)),
        "purple" => Some(Color::rgb(128, 0, 128)),
        "pink" => Some(Color::rgb(255, 192, 203)),
        "gray" | "grey" => Some(Color::rgb(128, 128, 128)),
        "darkgray" | "darkgrey" => Some(Color::rgb(169, 169, 169)),
        "lightgray" | "lightgrey" => Some(Color::rgb(211, 211, 211)),
        "darkslategray" | "darkslategrey" => Some(Color::rgb(47, 79, 79)),
        "slategray" | "slategrey" => Some(Color::rgb(112, 128, 144)),
        "lightslategray" | "lightslategrey" => Some(Color::rgb(119, 136, 153)),
        "dimgray" | "dimgrey" => Some(Color::rgb(105, 105, 105)),
        "gainsboro" => Some(Color::rgb(220, 220, 220)),
        "whitesmoke" => Some(Color::rgb(245, 245, 245)),
        "silver" => Some(Color::rgb(192, 192, 192)),
        "navy" => Some(Color::rgb(0, 0, 128)),
        "teal" => Some(Color::rgb(0, 128, 128)),
        "aqua" | "cyan" => Some(Color::rgb(0, 255, 255)),
        "fuchsia" | "magenta" => Some(Color::rgb(255, 0, 255)),
        "maroon" => Some(Color::rgb(128, 0, 0)),
        "olive" => Some(Color::rgb(128, 128, 0)),
        "lime" => Some(Color::rgb(0, 255, 0)),
        "darkred" => Some(Color::rgb(139, 0, 0)),
        "darkgreen" => Some(Color::rgb(0, 100, 0)),
        "darkblue" => Some(Color::rgb(0, 0, 139)),
        "darkcyan" => Some(Color::rgb(0, 139, 139)),
        "darkmagenta" => Some(Color::rgb(139, 0, 139)),
        "darkorange" => Some(Color::rgb(255, 140, 0)),
        "darkviolet" => Some(Color::rgb(148, 0, 211)),
        "darkgoldenrod" => Some(Color::rgb(184, 134, 11)),
        "darkkhaki" => Some(Color::rgb(189, 183, 107)),
        "darkturquoise" => Some(Color::rgb(0, 206, 209)),
        "darkorchid" => Some(Color::rgb(153, 50, 204)),
        "darkseagreen" => Some(Color::rgb(143, 188, 143)),
        "darksalmon" => Some(Color::rgb(233, 150, 122)),
        "indigo" => Some(Color::rgb(75, 0, 130)),
        "violet" => Some(Color::rgb(238, 130, 238)),
        "orchid" => Some(Color::rgb(218, 112, 214)),
        "plum" => Some(Color::rgb(221, 160, 221)),
        "thistle" => Some(Color::rgb(216, 191, 216)),
        "lavender" => Some(Color::rgb(230, 230, 250)),
        "mediumpurple" => Some(Color::rgb(147, 112, 219)),
        "blueviolet" => Some(Color::rgb(138, 43, 226)),
        "rebeccapurple" => Some(Color::rgb(102, 51, 153)),
        "mediumblue" => Some(Color::rgb(0, 0, 205)),
        "royalblue" => Some(Color::rgb(65, 105, 225)),
        "cornflowerblue" => Some(Color::rgb(100, 149, 237)),
        "deepskyblue" => Some(Color::rgb(0, 191, 255)),
        "dodgerblue" => Some(Color::rgb(30, 144, 255)),
        "lightblue" => Some(Color::rgb(173, 216, 230)),
        "lightskyblue" => Some(Color::rgb(135, 206, 250)),
        "skyblue" => Some(Color::rgb(135, 206, 235)),
        "steelblue" => Some(Color::rgb(70, 130, 180)),
        "cadetblue" => Some(Color::rgb(95, 158, 160)),
        "powderblue" => Some(Color::rgb(176, 224, 230)),
        "lightcyan" => Some(Color::rgb(224, 255, 255)),
        "paleturquoise" => Some(Color::rgb(175, 238, 238)),
        "mediumturquoise" => Some(Color::rgb(72, 209, 204)),
        "turquoise" => Some(Color::rgb(64, 224, 208)),
        "aquamarine" => Some(Color::rgb(127, 255, 212)),
        "mediumaquamarine" => Some(Color::rgb(102, 205, 170)),
        "lightgreen" => Some(Color::rgb(144, 238, 144)),
        "limegreen" => Some(Color::rgb(50, 205, 50)),
        "mediumseagreen" => Some(Color::rgb(60, 179, 113)),
        "seagreen" => Some(Color::rgb(46, 139, 87)),
        "forestgreen" => Some(Color::rgb(34, 139, 34)),
        "olivedrab" => Some(Color::rgb(107, 142, 35)),
        "yellowgreen" => Some(Color::rgb(154, 205, 50)),
        "chartreuse" => Some(Color::rgb(127, 255, 0)),
        "lawngreen" => Some(Color::rgb(124, 252, 0)),
        "greenyellow" => Some(Color::rgb(173, 255, 47)),
        "palegreen" => Some(Color::rgb(152, 251, 152)),
        "springgreen" => Some(Color::rgb(0, 255, 127)),
        "mediumspringgreen" => Some(Color::rgb(0, 250, 154)),
        "mintcream" => Some(Color::rgb(245, 255, 250)),
        "honeydew" => Some(Color::rgb(240, 255, 240)),
        "lemonchiffon" => Some(Color::rgb(255, 250, 205)),
        "gold" => Some(Color::rgb(255, 215, 0)),
        "goldenrod" => Some(Color::rgb(218, 165, 32)),
        "palegoldenrod" => Some(Color::rgb(238, 232, 170)),
        "wheat" => Some(Color::rgb(245, 222, 179)),
        "moccasin" => Some(Color::rgb(255, 228, 181)),
        "navajowhite" => Some(Color::rgb(255, 222, 173)),
        "peachpuff" => Some(Color::rgb(255, 218, 185)),
        "bisque" => Some(Color::rgb(255, 228, 196)),
        "blanchedalmond" => Some(Color::rgb(255, 235, 205)),
        "papayawhip" => Some(Color::rgb(255, 239, 213)),
        "antiquewhite" => Some(Color::rgb(250, 235, 215)),
        "cornsilk" => Some(Color::rgb(255, 248, 220)),
        "oldlace" => Some(Color::rgb(253, 245, 230)),
        "floralwhite" => Some(Color::rgb(255, 250, 240)),
        "ivory" => Some(Color::rgb(255, 255, 240)),
        "beige" => Some(Color::rgb(245, 245, 220)),
        "khaki" => Some(Color::rgb(240, 230, 140)),
        "tan" => Some(Color::rgb(210, 180, 140)),
        "burlywood" => Some(Color::rgb(222, 184, 135)),
        "sandybrown" => Some(Color::rgb(244, 164, 96)),
        "peru" => Some(Color::rgb(205, 133, 63)),
        "chocolate" => Some(Color::rgb(210, 105, 30)),
        "sienna" => Some(Color::rgb(160, 82, 45)),
        "saddlebrown" => Some(Color::rgb(139, 69, 19)),
        "brown" => Some(Color::rgb(165, 42, 42)),
        "firebrick" => Some(Color::rgb(178, 34, 34)),
        "crimson" => Some(Color::rgb(220, 20, 60)),
        "tomato" => Some(Color::rgb(255, 99, 71)),
        "coral" => Some(Color::rgb(255, 127, 80)),
        "salmon" => Some(Color::rgb(250, 128, 114)),
        "lightsalmon" => Some(Color::rgb(255, 160, 122)),
        "lightcoral" => Some(Color::rgb(240, 128, 128)),
        "lightyellow" => Some(Color::rgb(255, 255, 224)),
        "lightgoldenrodyellow" => Some(Color::rgb(250, 250, 210)),
        "lightseagreen" => Some(Color::rgb(32, 178, 170)),
        "lightsteelblue" => Some(Color::rgb(176, 196, 222)),
        "orangered" => Some(Color::rgb(255, 69, 0)),
        "hotpink" => Some(Color::rgb(255, 105, 180)),
        "deeppink" => Some(Color::rgb(255, 20, 147)),
        "lightpink" => Some(Color::rgb(255, 182, 193)),
        "palevioletred" => Some(Color::rgb(219, 112, 147)),
        "mediumvioletred" => Some(Color::rgb(199, 21, 133)),
        "rosybrown" => Some(Color::rgb(188, 143, 143)),
        "mistyrose" => Some(Color::rgb(255, 228, 225)),
        "lavenderblush" => Some(Color::rgb(255, 240, 245)),
        "aliceblue" => Some(Color::rgb(240, 248, 255)),
        "ghostwhite" => Some(Color::rgb(248, 248, 255)),
        "azure" => Some(Color::rgb(240, 255, 255)),
        "snow" => Some(Color::rgb(255, 250, 250)),
        "seashell" => Some(Color::rgb(255, 245, 238)),
        "linen" => Some(Color::rgb(250, 240, 230)),
        "transparent" => Some(Color::TRANSPARENT),
        "currentcolor" => None, // can't resolve without context
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    // #rrggbb or #rgb
    if v.starts_with('#') {
        let hex = &v[1..];
        return match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Color::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Color::rgba(r, g, b, a))
            }
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Color::rgb(r, g, b))
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
                Some(Color::rgba(r, g, b, a))
            }
            _ => None,
        };
    }

    if let Some(relative) = relative_color(source) {
        let relative = relative?;
        return relative.identity.or_else(|| parse_color(&relative.absolute));
    }

    if let Some(result) = rgb_function(source) {
        return result;
    }


    if let Some(result) = hsl_function(source) {
        return result;
    }

    // ── CSS Color 4 §7-§10 and Color 5 §3 — the spaces beyond sRGB ──
    if let Some(c) = parse_modern_color(v) {
        return Some(c);
    }

    None
}

/// One component of a modern colour function: a number, a percentage scaled
/// against `pct_ref`, or the keyword `none` (css-color-4 §4.4 — `none` behaves
/// as zero anywhere it is not being carried through an interpolation).
fn color_component(s: &str, pct_ref: f64) -> f64 {
    let s = s.trim();
    if s.eq_ignore_ascii_case("none") {
        return 0.0;
    }
    if let Some(p) = s.strip_suffix('%') {
        return p.trim().parse::<f64>().unwrap_or(0.0) / 100.0 * pct_ref;
    }
    s.parse::<f64>().unwrap_or(0.0)
}

/// The body of `name(...)`, if `v` is a call to `name`.
fn fn_body<'a>(v: &'a str, name: &str) -> Option<&'a str> {
    let rest = v.strip_prefix(name)?.strip_prefix('(')?;
    rest.strip_suffix(')')
}

/// Modern absolute, mixed and layered color functions.
fn parse_modern_color(v: &str) -> Option<Color> {
    use crate::css::color_spaces as cs;

    // `color-mix()` first: its arguments are themselves colours.
    if let Some(body) = fn_body(v, "color-mix") {
        return parse_color_mix(body);
    }
    if let Some(body) = fn_body(v, "contrast-color") {
        return parse_contrast_color(body);
    }

    if let Some((name, start, function)) = super::syntax::name_token(v)
        && function && (name.eq_ignore_ascii_case("color") || name.eq_ignore_ascii_case("color-layers"))
    {
        let (body, end) = super::syntax::function_body(v, start)?;
        let (trailing, _) = super::syntax::trivia_prefix(&v[end..]);
        if end + trailing != v.len() { return None; }
        if name.eq_ignore_ascii_case("color-layers") {
            return super::color_layers::resolve(body);
        }
        if super::syntax::top_level_delimiters(body, b',').next().is_some() { return None; }
        let mut slashes = super::syntax::top_level_delimiters(body, b'/');
        let slash = slashes.next();
        if slashes.next().is_some() { return None; }
        let parts = super::syntax::split_component_values(&body[..slash.unwrap_or(body.len())]);
        if parts.len() != 4 { return None; }
        let space = super::syntax::keyword_token(parts[0])?.to_ascii_lowercase();
        let parsed = [color_number_component(parts[1], true)?,
            color_number_component(parts[2], true)?, color_number_component(parts[3], true)?];
        let c = parsed.map(|(number, percentage)| if percentage { number / 100.0 } else { number });
        let a = if let Some(slash) = slash {
            let (number, percentage) = color_number_component(&body[slash + 1..], true)?;
            ((if percentage { number / 100.0 } else { number }).clamp(0.0, 1.0) * 255.0).round() as u8
        } else { 255 };
        let (r, g, b) = cs::predefined_space_to_bytes(&space, c)?;
        return Some(Color::rgba(r, g, b, a));
    }

    // `oklch` before `oklab` is not needed — the names differ at the fourth
    // character — but `lab`/`lch` must not swallow `oklab`/`oklch`, so the
    // ok-prefixed forms are tested first.
    let polar = |body: &str, pct_l: f64, pct_c: f64| -> Option<(f64, f64, f64, u8)> {
        let parts = split_color_components(body);
        if parts.len() < 3 {
            return None;
        }
        let l = color_component(&parts[0], pct_l);
        let c = color_component(&parts[1], pct_c);
        let h = parse_hue_deg(&parts[2]) as f64;
        let a = if parts.len() >= 4 {
            parse_alpha(&parts[3])
        } else {
            255
        };
        Some((l, c, h, a))
    };
    let rect = |body: &str, pct_l: f64, pct_ab: f64| -> Option<(f64, f64, f64, u8)> {
        let parts = split_color_components(body);
        if parts.len() < 3 {
            return None;
        }
        let l = color_component(&parts[0], pct_l);
        let x = color_component(&parts[1], pct_ab);
        let y = color_component(&parts[2], pct_ab);
        let a = if parts.len() >= 4 {
            parse_alpha(&parts[3])
        } else {
            255
        };
        Some((l, x, y, a))
    };

    if let Some(body) = fn_body(v, "oklch") {
        let (l, c, h, alpha) = polar(body, 1.0, 0.4)?;
        let (a, b) = cs::polar_to_rect(c, h);
        let (r, g, bl) = cs::oklab_to_bytes(l, a, b);
        return Some(Color::rgba(r, g, bl, alpha));
    }
    if let Some(body) = fn_body(v, "oklab") {
        let (l, a, b, alpha) = rect(body, 1.0, 0.4)?;
        let (r, g, bl) = cs::oklab_to_bytes(l, a, b);
        return Some(Color::rgba(r, g, bl, alpha));
    }
    if let Some(body) = fn_body(v, "lch") {
        let (l, c, h, alpha) = polar(body, 100.0, 150.0)?;
        let (a, b) = cs::polar_to_rect(c, h);
        let (r, g, bl) = cs::lab_to_bytes(l, a, b);
        return Some(Color::rgba(r, g, bl, alpha));
    }
    if let Some(body) = fn_body(v, "lab") {
        let (l, a, b, alpha) = rect(body, 100.0, 125.0)?;
        let (r, g, bl) = cs::lab_to_bytes(l, a, b);
        return Some(Color::rgba(r, g, bl, alpha));
    }
    if let Some(body) = fn_body(v, "hwb") {
        // css-color-4 §7.2: whiteness and blackness that sum past 100% give a
        // grey at their ratio; otherwise the pure hue is scaled between them.
        let parts = split_color_components(body);
        if parts.len() < 3 {
            return None;
        }
        let h = parse_hue_deg(&parts[0]) / 360.0;
        let w = color_component(&parts[1], 100.0) / 100.0;
        let bk = color_component(&parts[2], 100.0) / 100.0;
        let alpha = if parts.len() >= 4 {
            parse_alpha(&parts[3])
        } else {
            255
        };
        let to_byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        if w + bk >= 1.0 {
            let grey = to_byte(w as f32 / (w + bk) as f32);
            return Some(Color::rgba(grey, grey, grey, alpha));
        }
        let (r, g, b) = hsl_to_rgb(h, 1.0, 0.5);
        let scale = |c: f32| c * (1.0 - w as f32 - bk as f32) + w as f32;
        return Some(Color::rgba(
            to_byte(scale(r)),
            to_byte(scale(g)),
            to_byte(scale(b)),
            alpha,
        ));
    }

    None
}

#[cfg(test)]
mod color_mix_alpha_tests {
    use super::*;

    #[test]
    fn color_mix_header_rejects_ignored_tokens_and_extra_arguments() {
        for source in [
            "color-mix(in srgb nonsense, red, blue)",
            "color-mix(in srgb shorter hue, red, blue)",
            "color-mix(in srgb-linear longer hue, red, blue)",
            "color-mix(in oklab increasing hue, red, blue)",
            "color-mix(in oklch nonsense, red, blue)",
            "color-mix(in oklch longer hue junk, red, blue)",
            "color-mix(in srgb, red, blue, green)",
            "color-mix(in srgb, red, blue,)",
            "color-mix(in 'srgb', red, blue)",
            "color-mix(in srgb(), red, blue)",
            "color-mix(in bogus, transparent, transparent)",
        ] {
            assert_eq!(parse_color(source), None, "{source}");
            assert!(!crate::css::supports_condition_matches(&format!("(color:{source})")), "{source}");
            let doc = crate::parse_html(&format!(
                "<style>#compiled{{color:green;color:{source}}}</style>
                 <div id='compiled'></div><div id='inline' style='color:green;color:{source}'></div>"
            ));
            for id in ["compiled", "inline"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color,
                    Color::rgb(0, 128, 0), "{source}: {id}");
            }
        }
    }

    #[test]
    fn color_mix_header_decodes_tokens_and_preserves_comment_boundaries() {
        for source in [
            r"color-mix(\69n s\72gb, red, blue)",
            "color-mix(in/**/srgb, red, blue)",
            "color-mix(in/*,*/srgb, red, blue)",
            "color-mix(IN SRGB, red, blue)",
        ] {
            assert_eq!(parse_color(source), Some(Color::rgb(128, 0, 128)), "{source}");
            assert!(crate::css::supports_condition_matches(&format!("(color:{source})")), "{source}");
        }
        assert_eq!(parse_color("color-mix(i/**/n srgb, red, blue)"), None);
        assert_eq!(parse_color("color-mix(in s/**/rgb, red, blue)"), None);
    }

    #[test]
    fn color_mix_transparent_inputs_do_not_darken_visible_channels() {
        for space in ["srgb", "srgb-linear", "oklab"] {
            for transparent in ["transparent", "#0000ff00"] {
                let source = format!("color-mix(in {space}, red, {transparent})");
                assert_eq!(parse_color(&source), Some(Color::rgba(255, 0, 0, 128)), "{source}");
            }
            let source = format!("color-mix(in {space}, #ff000000, #0000ff00)");
            assert_eq!(parse_color(&source), Some(Color::TRANSPARENT), "{source}");
        }
        assert_eq!(parse_color("color-mix(in srgb, rgb(255 0 0 / 20%), rgb(0 0 255 / 80%))"),
            Some(Color::rgba(51, 0, 204, 128)));
    }

    #[test]
    fn color_mix_percentage_normalization_keeps_leftover_alpha() {
        for source in ["color-mix(in srgb, red 20%, blue 20%)",
            "color-mix(in srgb, 20% red, 20% blue)"] {
            assert_eq!(parse_color(source), Some(Color::rgba(128, 0, 128, 102)), "{source}");
        }
        assert_eq!(parse_color("color-mix(in srgb, red 80%, blue 80%)"), Some(Color::rgb(128, 0, 128)));
        assert_eq!(parse_color("color-mix(in srgb, red 20%, transparent)"), Some(Color::rgba(255, 0, 0, 51)));
        assert_eq!(parse_color("color-mix(in srgb, red 0%, blue 0%)"), None);
    }

    #[test]
    fn color_mix_alpha_weights_apply_in_rectangular_interpolation_spaces() {
        use crate::css::color_spaces as cs;
        let linear = cs::predefined_space_to_bytes("srgb-linear", [0.2, 0.0, 0.8]).unwrap();
        let red = cs::linear_srgb_to_oklab([1.0, 0.0, 0.0]);
        let blue = cs::linear_srgb_to_oklab([0.0, 0.0, 1.0]);
        let lab = cs::oklab_to_bytes(red[0] * 0.2 + blue[0] * 0.8,
            red[1] * 0.2 + blue[1] * 0.8, red[2] * 0.2 + blue[2] * 0.8);
        for (space, rgb) in [("srgb-linear", linear), ("oklab", lab)] {
            let source = format!("color-mix(in {space}, rgb(255 0 0 / 20%), rgb(0 0 255 / 80%))");
            assert_eq!(parse_color(&source), Some(Color::rgba(rgb.0, rgb.1, rgb.2, 128)), "{source}");
        }
        for space in ["srgb", "srgb-linear", "oklab"] {
            let source = format!("color-mix(in {space}, red 20%, red 20%)");
            assert_eq!(parse_color(&source), Some(Color::rgba(255, 0, 0, 102)), "{source}");
        }
        assert_eq!(parse_color("color-mix(in srgb, color-mix(in srgb, red 20%, blue 20%), transparent)"),
            Some(Color::rgba(128, 0, 128, 51)));
        assert_eq!(parse_color("color-mix(in srgb, rgb(255 0 0 / 20%) 20%, rgb(0 0 255 / 80%) 20%)"),
            Some(Color::rgba(51, 0, 204, 51)));
    }

    #[test]
    fn color_mix_ranges_reject_literals_and_clamp_numeric_functions() {
        for weight in ["-10%", "110%", "1px", "NaN%"] {
            let source = format!("color-mix(in srgb, red {weight}, blue)");
            assert_eq!(parse_color(&source), None, "{source}");
            assert!(!crate::css::supports_condition_matches(&format!("(color:{source})")), "{source}");
            let doc = crate::parse_html(&format!(
                "<style>#compiled{{color:green;color:{source}}}</style>
                 <div id='compiled'></div><div id='inline' style='color:green;color:{source}'></div>"
            ));
            for id in ["compiled", "inline"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color,
                    Color::rgb(0, 128, 0), "{source}: {id}");
            }
        }
        assert_eq!(parse_color("color-mix(in srgb, red calc(110%), blue)"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(parse_color("color-mix(in srgb, red calc(-10%), blue)"), Some(Color::rgb(0, 0, 255)));
        assert_eq!(parse_color(r"color-mix(in srgb, red c\61lc(20%), blue 20%)"),
            Some(Color::rgba(128, 0, 128, 102)));
    }

    #[test]
    fn color_mix_alpha_reaches_compiled_inline_vars_gradients_and_shadows() {
        let mix = "color-mix(in srgb, red 25%, transparent)";
        let expected = Color::rgba(255, 0, 0, 64);
        assert!(matches!(crate::css::rule::pre_parse_value(crate::css::properties::PropertyId::Color, mix),
            crate::types::CssValue::Color(color) if color == expected));
        assert!(crate::css::supports_condition_matches(&format!("(color:{mix})")));
        let doc = crate::parse_html(&format!("<style>
            #compiled {{color:{mix};background:linear-gradient({mix},transparent);
                border:2px solid {mix};box-shadow:0 0 2px {mix};text-shadow:0 0 {mix}}}
            #variable {{--ink:{mix};color:var(--ink)}}
            #system {{color-scheme:dark;color:color-mix(in srgb,CanvasText,transparent)}}
            @supports (color:{mix}) {{#supports {{color:{mix}}}}}
            </style><div id='compiled'></div><div id='variable'></div>
            <div id='inline' style='color:{mix}'></div><div id='system'></div><div id='supports'></div>"));
        for id in ["compiled", "inline", "variable", "supports"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color, expected, "{id}");
        }
        let style = &doc.get_node(doc.get_element_by_id("compiled").unwrap()).unwrap().style;
        assert_eq!(style.rare().gradient_stops[0].color, expected);
        assert_eq!(style.border.border_top_color, expected);
        assert_eq!(style.effects.box_shadow[0].color, expected);
        assert_eq!(style.text_shadow[0].color, expected);
        let system = &doc.get_node(doc.get_element_by_id("system").unwrap()).unwrap().style;
        assert_eq!(system.text.color, Color::rgba(255, 255, 255, 128));
    }
}

#[cfg(test)]
mod polar_color_mix_tests {
    use super::*;

    #[test]
    fn polar_color_mix_hsl_hwb_follow_four_hue_arcs() {
        for space in ["hsl", "hwb"] {
            for (method, expected) in [("shorter", Color::rgb(255, 0, 255)),
                ("longer", Color::rgb(0, 255, 0)),
                ("increasing", Color::rgb(0, 255, 0)),
                ("decreasing", Color::rgb(255, 0, 255))] {
                let source = format!("color-mix(in {space} {method} hue, red, blue)");
                assert_eq!(parse_color(&source), Some(expected), "{source}");
            }
            let source = format!("color-mix(in {space}, red, blue)");
            assert_eq!(parse_color(&source), Some(Color::rgb(255, 0, 255)), "{source}");
        }
    }

    #[test]
    fn polar_color_mix_hue_is_not_alpha_weighted() {
        assert_eq!(parse_color("color-mix(in hsl, rgb(255 0 0 / 20%), rgb(0 0 255 / 80%))"),
            Some(Color::rgba(255, 0, 255, 128)));
        assert_eq!(parse_color("color-mix(in hsl, red, rgb(0 0 255 / 0))"),
            Some(Color::rgba(255, 0, 255, 128)));
        assert_eq!(parse_color("color-mix(in hsl, red 20%, blue 20%)"),
            Some(Color::rgba(255, 0, 255, 102)));
        assert_eq!(parse_color("color-mix(in hsl, rgb(255 0 0 / 20%), rgb(255 255 255 / 80%))"),
            Some(Color::rgba(235, 224, 224, 128)));
        assert_eq!(parse_color("color-mix(in hwb, rgb(255 0 0 / 20%), rgb(255 255 255 / 80%))"),
            Some(Color::rgba(255, 204, 204, 128)));
        // Local conversions.js plus binary-search/local-MINDE output mapping.
        for (space, expected) in [("lch", Color::rgba(176,0,107,128)),
            ("oklch", Color::rgba(160,0,166,128))] {
            let source = format!("color-mix(in {space}, rgb(255 0 0 / 20%), rgb(0 0 255 / 80%))");
            assert_eq!(parse_color(&source), Some(expected), "{source}");
        }
    }

    /// css-color-4 §12.2. Expected bytes are Chrome 154's, except the two
    /// analogous-set cases: Chrome carries only individual components and
    /// gives lch(60 20 120) and oklch(0.4 0.1 200 / 0.75), against the spec
    /// examples' carried sets.
    #[test]
    fn color_mix_carries_missing_components_into_the_interpolation_space() {
        for (source, expected) in [
            // Same space: authored values are not clipped to sRGB first.
            ("color-mix(in oklch, oklch(0.783 0.108 326.5), oklch(0.392 0.4 none))", Color::rgb(195, 34, 201)),
            // A specified powerless hue still interpolates.
            ("color-mix(in oklch, oklch(0.5 0 30), oklch(0.7 0.2 120))", Color::rgb(163, 119, 52)),
            ("color-mix(in srgb, rgb(none 100 200), rgb(50 none 0))", Color::rgb(50, 100, 100)),
            ("color-mix(in srgb, rgb(255 0 0 / none), rgb(0 0 255 / 0.5))", Color::rgba(128, 0, 128, 128)),
            ("color-mix(in oklab, oklab(0.5 none 0.1), oklab(0.7 0.1 none))", Color::rgb(195, 96, 46)),
            ("color-mix(in hsl, hsl(none 50% 50%), hsl(120 100% 25%))", Color::rgb(24, 167, 24)),
            ("color-mix(in hwb, hwb(none 20% 30%), hwb(200 none 10%))", Color::rgb(51, 153, 204)),
            ("color-mix(in xyz, color(xyz 0.2 none 0.3), color(xyz 0.5 0.4 0.1))", Color::rgb(173, 173, 108)),
            // Analogous components across spaces.
            // Chrome: 178 blue; the endpoint here is rounded through sRGB bytes.
            ("color-mix(in oklab, lab(50% none none), lab(70% 40 -20))", Color::rgb(196, 114, 179)),
            ("color-mix(in lch, hsl(120 50% none), lch(60 30 40))", Color::rgb(169, 137, 128)),
            ("color-mix(in srgb, color(srgb 1 none 0), color(srgb-linear 0 0.5 1))", Color::rgb(128, 188, 128)),
            // Analogous sets.
            ("color-mix(in lch, lab(50% none none), lch(70% 40 120))", Color::rgb(125, 154, 81)),
        ] {
            assert_eq!(parse_color(source), Some(expected), "{source}");
        }
        // Chrome clips these out-of-gamut results; CSS Color 4 §13 maps them.
        let oklch = |l: f64, c: f64, h: f64, alpha: u8| {
            let (a, b) = crate::css::color_spaces::polar_to_rect(c, h);
            let [r, g, b] = crate::css::color_spaces::linear_srgb_to_srgb(
                crate::css::color_spaces::oklab_to_linear_srgb(l, a, b)).map(|c| (c * 255.0).round() as u8);
            Color::rgba(r, g, b, alpha)
        };
        for (source, expected) in [
            ("color-mix(in oklch, oklch(none 0.1 30), oklch(0.5 0.2 120))", oklch(0.5, 0.15, 75.0, 255)),
            ("color-mix(in oklch, oklch(0.5 none 30), oklch(0.7 0.2 120))", oklch(0.6, 0.2, 75.0, 255)),
            ("color-mix(in oklch, oklch(1.2 0.5 30), oklch(0.2 0.1 30))", oklch(0.6, 0.3, 30.0, 255)),
            ("color-mix(in oklch, rgb(none none none / 50%), oklch(0.6 0.15 200))", oklch(0.6, 0.15, 200.0, 191)),
        ] {
            assert_eq!(parse_color(source), Some(expected), "{source}");
        }
        let hsl_hue = parse_color("color-mix(in oklch, hsl(none 100% 50%), oklch(0.7 0.15 200))").unwrap();
        let red = crate::css::color_spaces::PolarSpace::Oklch.from_bytes(255, 0, 0).coordinates;
        assert_eq!(hsl_hue, oklch((red[0] + 0.7) / 2.0, (red[1] + 0.15) / 2.0, 200.0, 255));
        // Outside interpolation a missing alpha is zero.
        assert_eq!(parse_color("hsl(120 50% 50% / none)").map(|color| color.a), Some(0));
        assert_eq!(parse_color("oklch(0.5 0.1 30 / none)").map(|color| color.a), Some(0));
    }

    #[test]
    fn polar_color_mix_powerless_hue_borrows_the_chromatic_endpoint() {
        assert_eq!(parse_color("color-mix(in hsl, white, blue)"), Some(Color::rgb(159,159,223)));
        assert_eq!(parse_color("color-mix(in hwb, white, blue)"), Some(Color::rgb(128,128,255)));
        for space in ["hsl", "hwb", "lch", "oklch"] {
            let source = format!("color-mix(in {space}, red, transparent)");
            assert_eq!(parse_color(&source), Some(Color::rgba(255,0,0,128)), "{source}");
        }
    }

    #[test]
    fn polar_color_mix_oklch_does_not_mix_cartesian_ab_channels() {
        use crate::css::color_spaces as cs;
        let red = cs::linear_srgb_to_oklab([1.0,0.0,0.0]);
        let blue = cs::linear_srgb_to_oklab([0.0,0.0,1.0]);
        let chroma = (red[1].hypot(red[2]) + blue[1].hypot(blue[2])) * 0.5;
        let hue = (red[2].atan2(red[1]).to_degrees() + 360.0
            + blue[2].atan2(blue[1]).to_degrees().rem_euclid(360.0)) * 0.5;
        let (a,b) = cs::polar_to_rect(chroma, hue);
        let [r,g,b] = cs::linear_srgb_to_srgb(cs::oklab_to_linear_srgb(
            (red[0]+blue[0])*0.5, a,b)).map(|c| (c*255.0).round() as u8);
        let expected = Color::rgb(r,g,b);
        assert_eq!(expected, Color::rgb(183,0,190));
        assert_eq!(parse_color("color-mix(in oklch, red, blue)"), Some(expected));
        assert_ne!(parse_color("color-mix(in oklab, red, blue)"), Some(expected));
    }

    #[test]
    fn polar_color_mix_lch_matches_local_spec_conversion_reference() {
        // D50 Lab/Lch conversion, hue fix-up and local-MINDE output mapping
        // evaluated independently with the local specification's sample code.
        for (method, expected) in [("shorter", Color::rgb(205,0,126)),
            ("decreasing", Color::rgb(205,0,126)),
            ("longer", Color::rgb(0,110,80)), ("increasing", Color::rgb(0,110,80))] {
            let source = format!("color-mix(in lch {method} hue, red, blue)");
            assert_eq!(parse_color(&source), Some(expected), "{source}");
        }
    }

    #[test]
    fn polar_color_mix_hue_fixup_handles_wrap_ties_equal_hues_and_endpoints() {
        use HueInterpolation::{Shorter, Longer, Increasing, Decreasing};
        for (first, second, expected) in [(350.0,10.0,[0.0,180.0,0.0,180.0]),
            (10.0,350.0,[0.0,180.0,180.0,0.0]),
            (0.0,180.0,[90.0,90.0,90.0,270.0]),
            (180.0,0.0,[90.0,90.0,270.0,90.0]),
            (30.0,30.0,[30.0,210.0,30.0,30.0])] {
            for (method, expected) in [Shorter,Longer,Increasing,Decreasing].into_iter().zip(expected) {
                assert_eq!(method.interpolate(first, second, 0.5), expected);
                assert_eq!(method.interpolate(first, second, 0.0), first);
                assert_eq!(method.interpolate(first, second, 1.0), second);
            }
        }
        assert_eq!(Shorter.interpolate(350.0,10.0,0.25), 355.0);
        assert_eq!(Increasing.interpolate(-10.0,370.0,0.5), 0.0);
        assert_eq!(parse_color("color-mix(in hsl longer hue, red, red)"), Some(Color::rgb(0,255,255)));
    }

    #[test]
    fn polar_color_mix_headers_are_token_aware_and_reject_invalid_modifiers() {
        for source in [r"color-mix(\69n h\73l sh\6frter h\75 e, red, blue)",
            "color-mix(in/**/hsl/**/shorter/**/hue, red, blue)",
            "color-mix(IN HSL SHORTER HUE, red, blue)"] {
            assert_eq!(parse_color(source), Some(Color::rgb(255,0,255)), "{source}");
            assert!(crate::css::supports_condition_matches(&format!("(color:{source})")), "{source}");
        }
        for space in ["hsl", "hwb", "lch", "oklch"] {
            for modifier in ["shorter", "shorter junk", "sideways hue", "shorter hue junk", "hue shorter", "'shorter' hue"] {
                let source = format!("color-mix(in {space} {modifier}, red, blue)");
                assert_eq!(parse_color(&source), None, "{source}");
                assert!(!crate::css::supports_condition_matches(&format!("(color:{source})")), "{source}");
            }
        }
    }

    #[test]
    fn polar_color_mix_reaches_compiled_inline_vars_gradients_shadows_and_supports() {
        for space in ["hsl", "hwb", "lch", "oklch"] {
            for method in ["shorter", "longer", "increasing", "decreasing"] {
                let source = format!("color-mix(in {space} {method} hue, red, blue)");
                let expected = parse_color(&source).unwrap();
                assert!(matches!(crate::css::rule::pre_parse_value(crate::css::properties::PropertyId::Color, &source),
                    crate::types::CssValue::Color(color) if color == expected));
                let doc = crate::parse_html(&format!("<style>
                    #compiled {{color:{source};border:2px solid {source};box-shadow:0 0 2px {source};
                      background:linear-gradient({source},transparent)}}
                    #variable {{--ink:{source};color:var(--ink)}}
                    @supports (color:{source}) {{#supports {{color:{source}}}}}
                    </style><div id='compiled'></div><div id='variable'></div>
                    <div id='inline' style='color:{source}'></div><div id='supports'></div>"));
                for id in ["compiled", "variable", "inline", "supports"] {
                    assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color,
                        expected, "{source}: {id}");
                }
                let style = &doc.get_node(doc.get_element_by_id("compiled").unwrap()).unwrap().style;
                assert_eq!(style.border.border_top_color, expected);
                assert_eq!(style.effects.box_shadow[0].color, expected);
                assert_eq!(style.rare().gradient_stops[0].color, expected);
            }
        }
    }
}

#[cfg(test)]
use super::color_interpolation::HueInterpolation;

/// css-color-4 §12.1 legacy colors: keywords, hex, and `rgb()`/`hsl()`/`hwb()`
/// without `none` or relative `from`. A gradient interpolates in Oklab by
/// default as soon as one stop is not legacy (css-images-4 §3.1).
pub(crate) fn color_is_legacy(source: &str) -> bool {
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let Some((name, start, true)) = super::syntax::name_token(source) else { return true };
    if !matches!(name.to_ascii_lowercase().as_str(), "rgb" | "rgba" | "hsl" | "hsla" | "hwb") {
        return false;
    }
    let relative = super::syntax::function_body(source, start).is_some_and(|(body, _)|
        super::syntax::split_component_values(body).first()
            .is_some_and(|first| super::syntax::keyword_eq(first, "from")));
    !relative && authored_color(source).is_none_or(|color| !color.missing.contains(&true))
}

/// `color-mix(in <space>, <color> <pct>?, <color> <pct>?)` — css-color-5 §3.
/// The authored components of a modern color function, for carrying
/// missing components through `color-mix()` (css-color-4 §12.2). Legacy
/// comma syntax cannot hold `none`; a relative color reads as its resolved
/// absolute function, and unparsed math returns `None` and interpolates from
/// its sRGB value.
pub(crate) fn authored_color(source: &str) -> Option<super::color_interpolation::AuthoredColor> {
    if let Some(relative) = relative_color(source) {
        return authored_color(&relative?.absolute);
    }
    authored_absolute_color(source, true)
}

/// Modern CSSOM uses the computed channels and their space, before the
/// conversion to the renderer's byte color. Relative RGB keeps its range.
pub(super) fn computed_modern_color_components(source: &str)
    -> Option<(super::color_interpolation::AuthoredColor, bool)>
{
    if let Some(relative) = relative_color(source) {
        return Some((authored_absolute_color(&relative?.absolute, false)?, true));
    }
    if color_is_legacy(source) { return None; }
    Some((authored_absolute_color(source, true)?, false))
}

fn authored_absolute_color(source: &str, clamp_legacy_rgb: bool)
    -> Option<super::color_interpolation::AuthoredColor>
{
    use super::color_interpolation::ColorInterpolationSpace as Space;
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let (name, start, function) = super::syntax::name_token(source)?;
    if !function { return None; }
    let (body, end) = super::syntax::function_body(source, start)?;
    let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
    if end + trailing != source.len() { return None; }
    // css-color-5 §3: `color-mix()` computes to a color in its interpolation
    // space, exact and unclipped, so a consumer interpolating in that space
    // (a gradient through a mixed midpoint) sees the same values.
    if name.eq_ignore_ascii_case("color-mix") {
        let (prepared, w1, w2, alpha_multiplier) = prepare_color_mix(body)?;
        return Some(prepared.mixed_authored(w1, w2, alpha_multiplier));
    }
    if super::syntax::top_level_delimiters(body, b',').next().is_some() {
        return None;
    }
    let mut slashes = super::syntax::top_level_delimiters(body, b'/');
    let slash = slashes.next();
    if slashes.next().is_some() { return None; }
    let mut parts = super::syntax::split_component_values(&body[..slash.unwrap_or(body.len())]);
    let name = name.to_ascii_lowercase();
    let space = match name.as_str() {
        "rgb" | "rgba" => Space::Srgb,
        "hsl" | "hsla" => Space::Hsl,
        "hwb" => Space::Hwb,
        "lab" => Space::Lab,
        "lch" => Space::Lch,
        "oklab" => Space::Oklab,
        "oklch" => Space::Oklch,
        "color" => {
            let space = super::syntax::keyword_token(parts.first()?)?.to_ascii_lowercase();
            parts.remove(0);
            match space.as_str() {
                "srgb" => Space::Srgb,
                "srgb-linear" => Space::SrgbLinear,
                "display-p3" => Space::DisplayP3,
                "display-p3-linear" => Space::DisplayP3Linear,
                "a98-rgb" => Space::A98Rgb,
                "prophoto-rgb" => Space::ProPhotoRgb,
                "rec2020" => Space::Rec2020,
                "xyz" | "xyz-d65" => Space::XyzD65,
                "xyz-d50" => Space::XyzD50,
                _ => return None,
            }
        }
        _ => return None,
    };
    if parts.len() != 3 { return None; }
    let mut missing = [false; 4];
    let mut alpha = Some(255.0);
    if let Some(slash) = slash {
        let source = &body[slash + 1..];
        missing[3] = super::syntax::keyword_eq(source, "none");
        alpha = color_number_component(source, true)
            .map(|(number, percentage)| (if percentage { number / 100.0 } else { number }).clamp(0.0, 1.0) * 255.0);
    }
    let mut slots = [0.0; 3];
    for (index, part) in parts.iter().enumerate() {
        if super::syntax::keyword_eq(part, "none") {
            missing[index] = true;
            continue;
        }
        let hue_slot = match space {
            Space::Hsl | Space::Hwb => Some(0),
            Space::Lch | Space::Oklch => Some(2),
            _ => None,
        };
        if hue_slot == Some(index) {
            slots[index] = f64::from(parse_hue_deg(part));
            continue;
        }
        let (number, percentage) = color_number_component(part, false)?;
        // Percentage references and parse-time clamps, css-color-4 §5-§10.
        slots[index] = match (space, index) {
            (Space::Srgb, _) if name != "color" => {
                let channel = if percentage { number * 2.55 } else { number };
                if clamp_legacy_rgb { channel.clamp(0.0, 255.0) } else { channel }
            }
            (Space::Srgb, _) => if percentage { number * 2.55 } else { number * 255.0 },
            (Space::Hsl | Space::Hwb, _) => (number / 100.0).max(0.0),
            (Space::Lab | Space::Lch, 0) => number.clamp(0.0, 100.0),
            (Space::Lab, _) => if percentage { number * 1.25 } else { number },
            (Space::Lch, _) => (if percentage { number * 1.5 } else { number }).max(0.0),
            (Space::Oklab | Space::Oklch, 0) => (if percentage { number / 100.0 } else { number }).clamp(0.0, 1.0),
            (Space::Oklab, _) => if percentage { number * 0.004 } else { number },
            (Space::Oklch, _) => (if percentage { number * 0.004 } else { number }).max(0.0),
            _ => if percentage { number / 100.0 } else { number },
        };
    }
    // Polar spaces keep the hue last in slot order.
    if matches!(space, Space::Hsl | Space::Hwb) {
        slots.rotate_left(1);
        missing[..3].rotate_left(1);
    }
    Some(super::color_interpolation::AuthoredColor { space, slots, missing, alpha })
}

/// `contrast-color(<color>)`, css-color-5 §6: white or black, whichever has
/// the higher WCAG 2.1 contrast with the color (white on a tie). Alpha is
/// ignored, as Chrome 156 does.
fn parse_contrast_color(body: &str) -> Option<Color> {
    let color = parse_color(body.trim())?;
    let [r, g, b] = super::color_spaces::bytes_to_linear_srgb(color.r, color.g, color.b);
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let against_white = 1.05 / (luminance + 0.05);
    let against_black = (luminance + 0.05) / 0.05;
    Some(if against_white >= against_black { Color::WHITE } else { Color::BLACK })
}

fn parse_color_mix(body: &str) -> Option<Color> {
    let (prepared, w1, w2, alpha_multiplier) = prepare_color_mix(body)?;
    Some(prepared.sample_weights(w1, w2, alpha_multiplier))
}

/// The interpolation and normalized weights of a `color-mix()` body.
fn prepare_color_mix(body: &str)
    -> Option<(super::color_interpolation::PreparedColorInterpolation, f64, f64, f64)> {
    use super::color_interpolation::{ColorInterpolationMethod, ColorInterpolationSpace, HueInterpolation};
    let args = split_top_level_commas(body);
    // css-color-5 §3: the interpolation method is optional and defaults to
    // Oklab (`color-mix(currentColor, pink 0%)`, WPT css-images
    // color-stop-color-mix-currentcolor-invalidation).
    let header = super::syntax::split_component_tokens(args.first()?);
    let (method, args) = if header.first().is_some_and(|token| super::syntax::keyword_eq(token, "in")) {
        (ColorInterpolationMethod::parse_tokens(&header)?, &args[1..])
    } else {
        (ColorInterpolationMethod { space: ColorInterpolationSpace::Oklab, hue: HueInterpolation::Shorter }, &args[..])
    };
    if args.len() != 2 {
        return None;
    }

    // `<color> <percentage>` in either order.
    let split_arg = |arg: &str| -> Option<((Color, Option<super::color_interpolation::AuthoredColor>), Option<f64>)> {
        let mut colour = None;
        let mut pct = None;
        // Escape terminators belong to the identifier, not argument whitespace.
        for token in super::syntax::split_component_tokens(arg.trim()) {
            if let Some(value) = super::calc::parse_css_percentage(token) {
                let value = if super::is_math_function(token) {
                    value.clamp(0.0, 100.0)
                } else if (0.0..=100.0).contains(&value) {
                    value
                } else {
                    return None;
                };
                if pct.replace(f64::from(value)).is_some() {
                    return None;
                }
            } else if colour.replace((parse_color(token)?, authored_color(token))).is_some() {
                return None;
            }
        }
        Some((colour?, pct))
    };
    let (c1, p1) = split_arg(args[0])?;
    let (c2, p2) = split_arg(args[1])?;

    // Omitted percentages split the remainder evenly; given ones are
    // normalised so the pair sums to 100%.
    let (w1, w2, alpha_multiplier) = match (p1, p2) {
        (None, None) => (0.5, 0.5, 1.0),
        (Some(a), None) => (a / 100.0, 1.0 - a / 100.0, 1.0),
        (None, Some(b)) => (1.0 - b / 100.0, b / 100.0, 1.0),
        (Some(a), Some(b)) => {
            let sum = a + b;
            if sum <= 0.0 {
                return None;
            }
            (a / sum, b / sum, (sum / 100.0).min(1.0))
        }
    };

    // Premultiply in the interpolation space, then unpremultiply using the
    // unrounded mixed alpha. The leftover-percentage multiplier affects only
    // the final alpha, not the unpremultiplied color channels.
    Some((method.prepare_authored([c1, c2]), w1, w2, alpha_multiplier))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let r = hue_to_rgb(p, q, h + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h);
    let b = hue_to_rgb(p, q, h - 1.0 / 3.0);
    (r, g, b)
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

/// Split the inside of `rgb()`/`hsl()` into components.
///
/// ⛔ Handles BOTH the legacy comma form and the modern space-separated one
/// with a `/` before the alpha — CSS Color 4 §4. Only the comma form was
/// understood, so `rgb(1 2 3)` and `hsl(120 50% 50%)` — what every current
/// design system emits — produced ONE component, failed the `len() >= 3`
/// check, and silently became black.
fn split_color_components(inner: &str) -> Vec<String> {
    let inner = inner.trim();
    if inner.contains(',') {
        return inner.split(',').map(|s| s.trim().to_string()).collect();
    }
    // Modern: `R G B` or `R G B / A`.
    let (rgb_part, alpha_part) = match inner.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (inner, None),
    };
    let mut out: Vec<String> = super::syntax::split_component_values(rgb_part).into_iter().map(|s| s.to_string()).collect();
    if let Some(a) = alpha_part {
        let a = a.trim();
        if !a.is_empty() {
            out.push(a.to_string());
        }
    }
    out
}

/// An alpha component: a number, or a percentage.
fn parse_alpha(s: &str) -> u8 {
    let s = s.trim();
    // css-color-4 §4.4: a missing alpha is zero outside interpolation.
    let v = if super::syntax::keyword_eq(s, "none") {
        0.0
    } else if let Some(value) = super::calc::parse_math_alpha(s) {
        value
    } else if let Some(p) = s.strip_suffix('%') {
        p.parse::<f32>().unwrap_or(100.0) / 100.0
    } else {
        s.parse::<f32>().unwrap_or(1.0)
    };
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A hue in degrees, accepting the angle units CSS Values 4 §7.1 defines.
fn parse_hue_deg(s: &str) -> f32 {
    let s = s.trim().to_ascii_lowercase();
    if let Some(value) =
        super::calc::parse_math_angle_deg(&s).or_else(|| super::calc::parse_calc_number(&s))
    {
        return value;
    }
    if let Some(v) = s.strip_suffix("turn") {
        return v.parse::<f32>().unwrap_or(0.0) * 360.0;
    }
    if let Some(v) = s.strip_suffix("grad") {
        return v.parse::<f32>().unwrap_or(0.0) * 0.9;
    }
    if let Some(v) = s.strip_suffix("rad") {
        return v.parse::<f32>().unwrap_or(0.0) * 180.0 / std::f32::consts::PI;
    }
    if let Some(v) = s.strip_suffix("deg") {
        return v.parse::<f32>().unwrap_or(0.0);
    }
    s.parse::<f32>().unwrap_or(0.0)
}

#[cfg(test)]
mod math_function_color_mix_tests {
    use super::*;

    #[test]
    fn color_mix_weights_accept_escaped_math_function_identifiers() {
        for weight in [
            "calc(20% + 5%)",
            "CALC(20% + 5%)",
            "MiN(25%, 50%)",
            "mAx(25%, 10%)",
            "ClAmP(10%, 25%, 50%)",
            r"c\61lc(20% + 5%)",
            r"C\41 LC(20% + 5%)",
            r"m\69n(25%, 50%)",
            r"M\41 X(25%, 10%)",
            r"cl\61mp(10%, 25%, 50%)",
            r"r\6f und(25%, 5%)",
            "c\\61\r\nlc(20% + 5%)",
        ] {
            for argument in [format!("red {weight}"), format!("{weight}/**/red")] {
                let source = format!("color-mix(in srgb, {argument}, blue)");
                assert_eq!(
                    parse_color(&source),
                    Some(Color::rgb(64, 0, 191)),
                    "{source:?}"
                );
            }
        }
        assert_eq!(
            parse_color(r"color-mix(in srgb, red c\61lc(0%), blue)"),
            Some(Color::rgb(0, 0, 255))
        );
    }

    #[test]
    fn color_mix_escaped_math_reaches_compiled_inline_and_supports_paths() {
        use crate::css::properties::PropertyId;
        let expected = Color::rgb(64, 0, 191);
        for weight in [
            r"c\61lc(20% + 5%)",
            r"C\41 LC(20% + 5%)",
            r"m\69n(25%, 50%)",
            r"M\41 X(25%, 10%)",
            r"cl\61mp(10%, 25%, 50%)",
        ] {
            let source = format!("color-mix(in srgb, red {weight}, blue)");
            let compiled = super::super::rule::pre_parse_value(PropertyId::Color, &source);
            assert!(
                matches!(compiled, CssValue::Color(color) if color == expected),
                "{source}"
            );
            assert!(crate::css::supports_condition_matches(&format!(
                "(color: {source})"
            )));
            let doc = crate::parse_html(&format!(
                "<style>#compiled {{ color: {source} }}\n\
                 @supports (color: {source}) {{ #supports {{ color: {source} }} }}</style>\n\
                 <div id='compiled'></div><div id='inline' style='color:{source}'></div>\n\
                 <div id='supports'></div>"
            ));
            for id in ["compiled", "inline", "supports"] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                assert_eq!(node.style.text.color, expected, "{source}: {id}");
            }
        }
    }

    #[test]
    fn color_mix_malformed_math_weights_fail_closed() {
        for weight in [
            r"c\61lc (25%)",
            r"c\61/**/lc(25%)",
            r"c\0lc(25%)",
            r"c\61lcx(25%)",
            "c\\\nlc(25%)",
            r"c\61lc(1)",
            r"m\69n(1px, 25%)",
            r"c\61lc(25% + 1px)",
            r"c\61lc(25%) trailing",
            r"c\61lc(25%) 10%",
        ] {
            let source = format!("color-mix(in srgb, red {weight}, blue)");
            assert_eq!(parse_color(&source), None, "{source:?}");
            assert!(
                !crate::css::supports_condition_matches(&format!("(color: {source})")),
                "{source:?}"
            );
            let doc = crate::parse_html(&format!(
                "<style>#compiled {{ color: green; color: {source} }}</style>\n\
                 <div id='compiled'></div>\n\
                 <div id='inline' style='color:green;color:{source}'></div>"
            ));
            for id in ["compiled", "inline"] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                assert_eq!(node.style.text.color, Color::rgb(0, 128, 0), "{source:?}: {id}");
            }
        }
    }
}

#[cfg(test)]
mod relative_hsl_tests {
    use super::*;

    #[test]
    fn relative_hsl_academy_stylesheet_hover_overlay_keeps_card_visible() {
        fn find<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
            crate::tests::harness::find_box(node, &|node: &WebCore| {
                node.attributes.get("id").is_some_and(|value| value == id)
            }).expect("fixture element")
        }

        let html = r##"<style>
            body { margin:0 }
            .cds-root {
                --cds-gray-900:#0b0b0b;
                --cds-neutral-900:var(--cds-gray-900);
                --cds-fill-ghost-hover:hsl(from var(--cds-neutral-900) h s l / 7.5%);
            }
            #card { display:block; position:relative; isolation:isolate;
                overflow:hidden; width:128px; height:96px; background:#50a0dc }
            #foreground { position:absolute; left:16px; top:16px;
                width:32px; height:32px; background:white }
            #overlay { position:absolute; inset:0; pointer-events:none; z-index:10 }
            .bg-fill-ghost-hover { background-color:var(--cds-fill-ghost-hover) }
            .opacity-0 { opacity:0 }
            .group-hover\:opacity-100:is(:where(.group):hover *) { opacity:1 }
            </style><div class="cds-root"><a id="card" class="group" href="#">
            <div id="foreground"></div>
            <span id="overlay" class="bg-fill-ghost-hover opacity-0 group-hover:opacity-100"></span>
            </a></div>"##;

        for (percentage, alpha) in [("7.5%", 19u8), ("5%", 13u8)] {
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&html.replace("7.5%", percentage), 160.0);
            let mut pixels = tiny_skia::Pixmap::new(160, 120).unwrap();
            renderer.render(&mut doc, &mut pixels, 1.0);
            let base = pixels.pixel(8, 8).unwrap();
            let foreground = pixels.pixel(24, 24).unwrap();
            assert_eq!((base.red(), base.green(), base.blue(), base.alpha()), (80, 160, 220, 255));
            assert_eq!((foreground.red(), foreground.green(), foreground.blue()), (255, 255, 255));
            let bounds = doc.get_bounding_client_rect(doc.get_element_by_id("card").unwrap()).unwrap();

            for hovered in [true, false, true, false] {
                let point = if hovered { (bounds.x + 8.0, bounds.y + 8.0) } else { (150.0, 110.0) };
                assert!(doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0));
                renderer.layout_engine().layout(&mut doc, 160.0);
                let overlay = find(&doc.root, "overlay");
                assert_eq!(overlay.style.background.background_color, Color::rgba(11, 11, 11, alpha),
                    "real variable/cascade path must preserve {percentage} alpha, hover={hovered}");
                assert_eq!(overlay.style.effects.opacity, if hovered { 1.0 } else { 0.0 });
                let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 160.0, 120.0);
                let overlay_fills = list.commands.iter().filter(|command| matches!(command,
                    crate::renderer::display_list::PaintCmd::FillRect { rect, color, .. }
                        if rect.w == 128.0 && rect.h == 96.0
                            && *color == Color::rgba(11, 11, 11, alpha)
                )).count();
                assert_eq!(overlay_fills, usize::from(hovered),
                    "paint command must carry the translucent fill RGBA, not just a serialized RGB color");
                renderer.render(&mut doc, &mut pixels, 1.0);
                for (point, reference) in [((8, 8), base), ((24, 24), foreground)] {
                    let actual = pixels.pixel(point.0, point.1).unwrap();
                    let expected = |channel: u8| if hovered {
                        ((11u32 * u32::from(alpha) + u32::from(channel) * (255 - u32::from(alpha)) + 127) / 255) as u8
                    } else { channel };
                    assert_eq!(actual.alpha(), 255);
                    for (actual, original) in [(actual.red(), reference.red()),
                        (actual.green(), reference.green()), (actual.blue(), reference.blue())]
                    {
                        assert!(actual.abs_diff(expected(original)) <= 1,
                            "overlay must tint, not blank the card: {percentage}, hover={hovered}, point={point:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn relative_hsl_academy_hover_fill_preserves_resolved_color_and_alpha() {
        let variables = crate::types::var_map::VarMap::from([
            ("--cds-gray-900".into(), "#0b0b0b".into()),
            ("--cds-neutral-900".into(), "var(--cds-gray-900)".into()),
            ("--cds-fill-ghost-hover".into(),
                "hsl(from var(--cds-neutral-900) h s l / 7.5%)".into()),
        ]);
        let resolved = crate::css::resolve_var_references(
            "var(--cds-fill-ghost-hover)", &variables);
        assert_eq!(parse_color(&resolved), Some(Color::rgba(11, 11, 11, 19)));
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-color", &resolved);
        assert_eq!(style.background.background_color, Color::rgba(11, 11, 11, 19));
        assert_eq!(parse_color("hsl(from #0b0b0b h s l / 5%)"),
            Some(Color::rgba(11, 11, 11, 13)));
    }

    #[test]
    fn relative_hsl_identity_handles_nested_origins_and_inherited_alpha() {
        for (input, expected) in [
            ("hsl(from #1234 h s l)", Color::rgba(17, 34, 51, 68)),
            ("HSLA(FROM #1234 H S L / ALPHA)", Color::rgba(17, 34, 51, 68)),
            ("hsl(from rgb(17, 34, 51) h s l / 7.5%)", Color::rgba(17, 34, 51, 19)),
            ("hsl(from rgb(17 34 51 / 50%) h s l / .075)", Color::rgba(17, 34, 51, 19)),
            ("hsl(from hsl(from #123 h s l / .5) h s l)", Color::rgba(17, 34, 51, 128)),
            ("hsl(from #123 h s l / calc(15% / 2))", Color::rgba(17, 34, 51, 19)),
            ("hsl(from #123 h s l / none)", Color::rgba(17, 34, 51, 0)),
            ("hsl(from #123 h s l / 120%)", Color::rgba(17, 34, 51, 255)),
            ("hsl(from #123 h s l / -1)", Color::rgba(17, 34, 51, 0)),
        ] {
            assert_eq!(parse_color(input), Some(expected), "{input}");
        }
        assert_eq!(parse_color("hsl(120 50% 50% / 7.5%)"),
            Some(Color::rgba(64, 191, 64, 19)));
    }

    #[test]
    fn relative_hsl_deep_origins_are_rejected_before_recursive_color_parsing() {
        let nested = |depth| format!("{}#0b0b0b{}",
            "hsl(from ".repeat(depth), " h s l / 7.5%)".repeat(depth));
        assert_eq!(parse_color(&nested(2)), Some(Color::rgba(11, 11, 11, 19)));
        assert_eq!(parse_color(&nested(MAX_RELATIVE_ORIGIN_FUNCTIONS + 1)),
            Some(Color::rgba(11, 11, 11, 19)));
        assert_eq!(parse_color(&nested(MAX_RELATIVE_ORIGIN_FUNCTIONS + 2)), None);
        assert_eq!(parse_color(&nested(4096)), None);

        let origin = format!("{}#0b0b0b{}", "color-mix(in srgb, ".repeat(4096),
            ", white 0%)".repeat(4096));
        assert_eq!(parse_color(&format!("hsl(from {origin} h s l / 7.5%)")), None);
        let comment = "(".repeat(4096);
        assert_eq!(parse_color(&format!("hsl(from rgb(/*{comment}*/11 11 11) h s l / 7.5%)")),
            Some(Color::rgba(11, 11, 11, 19)), "comments must not consume the origin budget");
    }

    #[test]
    fn relative_hsl_malformed_forms_do_not_become_opaque_black() {
        for input in [
            "hsl(from #123 h s)", "hsl(from #123 h s l extra)",
            "hsl(from #123 h s l /)", "hsl(from #123 h s l / bogus)",
            "hsl(from #123 h s l / 10% / 20%)", "hsl(from #123, h, s, l)",
            "hsl(from bogus h s l / 7.5%)", "hsl(from #123 h s l / 7.5%) trailing",
        ] {
            assert_eq!(parse_color(input), None, "{input}");
        }
    }
}
