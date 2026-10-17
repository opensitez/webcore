//! CSS: selectors, the parser, the cascade and the UA stylesheet.
//!
//! ⛔ This file DECLARES and RE-EXPORTS. It used to hold 7,766 of the
//! folder's 10,718 lines — the folder existed and `mod.rs` absorbed
//! everything anyway, which is exactly the failure `dom/api.rs` had.
//! Every call site says `crate::css::X`, so the glob re-exports below
//! keep ONE path to each item rather than scattering module paths
//! through the crate.

mod registered_properties;
#[cfg(test)]
mod border_spacing_tests;
#[cfg(test)]
mod caption_side_tests;
pub(crate) mod publication;
pub use registered_properties::PropertyRegistration;

// ─── Container Query Evaluation ──────────────────────────────────────────────

/// Evaluate a `@container` condition string against known container dimensions.
///
/// Supports:
/// - Legacy syntax: `(min-width: Xpx)`, `(max-width: Xpx)`, `(min-height: Xpx)`, `(max-height: Xpx)`
/// - Modern range syntax: `(width > Xpx)`, `(width >= Xpx)`, `(width < Xpx)`, `(width <= Xpx)`
/// - Logical: `and`, `or`, `not`
pub fn evaluate_container(condition: &str, w: f32, h: f32) -> bool {
    evaluate_container_for_type(condition, w, h, crate::types::ContainerType::Size)
}

pub(crate) fn evaluate_container_for_type(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
) -> bool {
    evaluate_container_for_type_and_style(condition, w, h, container_type, None)
}

pub(crate) fn evaluate_container_for_type_and_style(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>,
) -> bool {
    evaluate_container_with_viewport(condition, w, h, container_type, style, w, h)
}

pub(crate) fn evaluate_container_with_viewport(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>,
    viewport_width: f32,
    viewport_height: f32,
) -> bool {
    evaluate_container_with_context(
        condition, w, h, container_type, style, viewport_width, viewport_height, None,
    )
}

pub(crate) fn evaluate_container_with_context(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>,
    viewport_width: f32,
    viewport_height: f32,
    root_font_px: Option<f32>,
) -> bool {
    let cond = condition.trim();
    if cond.is_empty() {
        return true;
    }

    // Comma = OR at top level
    {
        let mut depth = 0usize;
        let bytes = cond.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'(' => depth += 1,
                b')' => {
                    if depth > 0 {
                        depth -= 1;
                    }
                }
                b',' if depth == 0 => {
                    return evaluate_container_with_context(
                        &cond[..i],
                        w,
                        h,
                        container_type,
                        style,
                        viewport_width,
                        viewport_height,
                        root_font_px,
                    ) || evaluate_container_with_context(
                        &cond[i + 1..],
                        w,
                        h,
                        container_type,
                        style,
                        viewport_width,
                        viewport_height,
                        root_font_px,
                    );
                }
                _ => {}
            }
        }
    }

    if let Some(rest) = cond.strip_prefix("not ") {
        return !evaluate_container_with_context(
            rest.trim(),
            w,
            h,
            container_type,
            style,
            viewport_width,
            viewport_height,
            root_font_px,
        );
    }
    if let Some((start, end)) = find_keyword_outside_parens(cond, "and") {
        return evaluate_container_with_context(
            &cond[..start],
            w,
            h,
            container_type,
            style,
            viewport_width,
            viewport_height,
            root_font_px,
        ) && evaluate_container_with_context(
            &cond[end..],
            w,
            h,
            container_type,
            style,
            viewport_width,
            viewport_height,
            root_font_px,
        );
    }
    if let Some((start, end)) = find_keyword_outside_parens(cond, "or") {
        return evaluate_container_with_context(
            &cond[..start],
            w,
            h,
            container_type,
            style,
            viewport_width,
            viewport_height,
            root_font_px,
        ) || evaluate_container_with_context(
            &cond[end..],
            w,
            h,
            container_type,
            style,
            viewport_width,
            viewport_height,
            root_font_px,
        );
    }

    // Strip outer parens
    let inner = if cond.starts_with('(') && cond.ends_with(')') {
        &cond[1..cond.len() - 1]
    } else {
        cond
    };
    let lower = crate::css::media_query::normalize_feature_colon(inner);
    let lower = lower.trim();

    crate::css::media_query::set_media_viewport(viewport_width, viewport_height);

    if lower.starts_with("style(") {
        return style.is_some_and(|s| {
            let context = root_font_px.and_then(|root_font_px| {
                // Cascade stores the computed font size as pixels. Do not invent
                // a parent-font basis for an unresolved standalone style.
                let crate::types::CssLength::Px(font_px) = s.font_size else {
                    return None;
                };
                Some(StyleRangeContext {
                    font_px,
                    root_font_px,
                    viewport_width,
                    viewport_height,
                })
            });
            container_style_query_matches(inner.trim(), s, context)
        });
    }

    // Legacy min-/max- syntax
    if let Some(rest) = lower.strip_prefix("min-width:") {
        if container_type == crate::types::ContainerType::Normal {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| w >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-width:") {
        if container_type == crate::types::ContainerType::Normal {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| w <= value);
    }
    if let Some(rest) = lower.strip_prefix("min-height:") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| h >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-height:") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| h <= value);
    }
    if let Some(rest) = lower.strip_prefix("orientation:") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        return match rest.trim() {
            "portrait" => h >= w,
            "landscape" => w > h,
            _ => false,
        };
    }
    if lower.contains("aspect-ratio") {
        if container_type != crate::types::ContainerType::Size || w < 0.0 || h < 0.0 {
            return false;
        }
        let ratio = w / h;
        if let Some(rest) = lower.strip_prefix("min-aspect-ratio:") {
            return parse_container_ratio(rest).is_some_and(|value| ratio >= value);
        }
        if let Some(rest) = lower.strip_prefix("max-aspect-ratio:") {
            return parse_container_ratio(rest).is_some_and(|value| ratio <= value);
        }
        if let Some(rest) = lower.strip_prefix("aspect-ratio:") {
            return parse_container_ratio(rest)
                .is_some_and(|value| compare_container_ratio(ratio, value, "="));
        }
        if let Some(rest) = lower.strip_prefix("aspect-ratio") {
            return parse_container_ratio_comparison(ratio, rest);
        }
        let parts = lower.split_whitespace().collect::<Vec<_>>();
        if parts.len() == 5 && parts[2] == "aspect-ratio" {
            let Some(left) = parse_container_ratio(parts[0]) else {
                return false;
            };
            let Some(right) = parse_container_ratio(parts[4]) else {
                return false;
            };
            return compare_container_ratio(left, ratio, parts[1])
                && compare_container_ratio(ratio, right, parts[3]);
        }
        return false;
    }

    if let Some(range) = split_range_comparisons(lower) {
        if !range.valid {
            return false;
        }
        let operands = range.operands();
        let operators = range.operators();
        if operands.len() == 2 {
            if let Some(dim) = container_size_dimension(operands[1], w, h, container_type) {
                return parse_container_query_px(operands[0])
                    .is_some_and(|value| compare_container_size(value, dim, operators[0]));
            }
        } else if operands.len() == 3 {
            if let Some(dim) = container_size_dimension(operands[1], w, h, container_type) {
                let ordered = (operators[0].starts_with('<') && operators[1].starts_with('<'))
                    || (operators[0].starts_with('>') && operators[1].starts_with('>'));
                return ordered
                    && parse_container_query_px(operands[0])
                        .zip(parse_container_query_px(operands[2]))
                        .is_some_and(|(left, right)| {
                            compare_container_size(left, dim, operators[0])
                                && compare_container_size(dim, right, operators[1])
                        });
            }
        }
    }

    // Modern range syntax: `width >= 300px`, `width > 300px`, etc.
    fn parse_range(expr: &str, dim: f32) -> Option<bool> {
        let e = expr.trim();
        if let Some(rest) = e.strip_prefix(">=") {
            return Some(parse_container_query_px(rest.trim()).is_some_and(|value| dim >= value));
        }
        if let Some(rest) = e.strip_prefix("<=") {
            return Some(parse_container_query_px(rest.trim()).is_some_and(|value| dim <= value));
        }
        if let Some(rest) = e.strip_prefix('>') {
            return Some(parse_container_query_px(rest.trim()).is_some_and(|value| dim > value));
        }
        if let Some(rest) = e.strip_prefix('<') {
            return Some(parse_container_query_px(rest.trim()).is_some_and(|value| dim < value));
        }
        if let Some(rest) = e.strip_prefix(':') {
            return Some(
                parse_container_query_px(rest.trim())
                    .is_some_and(|value| compare_container_size(dim, value, "=")),
            );
        }
        if let Some(rest) = e.strip_prefix('=') {
            return Some(
                parse_container_query_px(rest.trim())
                    .is_some_and(|value| compare_container_size(dim, value, "=")),
            );
        }
        None
    }
    if let Some(rest) = lower.strip_prefix("width") {
        if container_type == crate::types::ContainerType::Normal {
            return false;
        }
        if let Some(v) = parse_range(rest, w) {
            return v;
        }
    }
    if let Some(rest) = lower.strip_prefix("height") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        if let Some(v) = parse_range(rest, h) {
            return v;
        }
    }
    if let Some(rest) = lower.strip_prefix("inline-size") {
        if container_type == crate::types::ContainerType::Normal {
            return false;
        }
        if let Some(v) = parse_range(rest, w) {
            return v;
        }
    }
    if let Some(rest) = lower.strip_prefix("block-size") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        if let Some(v) = parse_range(rest, h) {
            return v;
        }
    }

    // Unknown features do not match a container.
    false
}

fn container_size_dimension(
    feature: &str,
    width: f32,
    height: f32,
    container_type: crate::types::ContainerType,
) -> Option<f32> {
    use crate::types::ContainerType;
    match feature {
        "width" | "inline-size" if container_type != ContainerType::Normal => Some(width),
        "height" | "block-size" if container_type == ContainerType::Size => Some(height),
        _ => None,
    }
}

fn compare_container_size(left: f32, right: f32, operator: &str) -> bool {
    match operator {
        "<" => left < right,
        "<=" => left <= right,
        ">" => left > right,
        ">=" => left >= right,
        "=" => (left - right).abs() <= 0.0001,
        _ => false,
    }
}

fn parse_container_query_px(value: &str) -> Option<f32> {
    use crate::types::CssLength;

    let value = value.trim();
    if value.parse::<f32>().is_ok_and(|number| number != 0.0) {
        return None;
    }
    let length = if calc::is_math_function(value) {
        calc::parse_math_length_without_percentage(value)?
    } else {
        crate::css::parse_length_checked(value)?
    };
    match length {
        CssLength::Auto
        | CssLength::None
        | CssLength::Content
        | CssLength::MinContent
        | CssLength::MaxContent
        | CssLength::FitContent
        | CssLength::FitContentArg(_)
        | CssLength::Stretch
        | CssLength::Percent(_) => return None,
        _ => {}
    }
    let resolved = parse_media_px(value);
    (resolved.is_finite() && resolved >= 0.0).then_some(resolved)
}

fn parse_container_ratio(raw: &str) -> Option<f32> {
    let raw = raw.trim();
    let (numerator, denominator) = raw.split_once('/').unwrap_or((raw, "1"));
    let numerator = numerator.trim().parse::<f32>().ok()?;
    let denominator = denominator.trim().parse::<f32>().ok()?;
    (numerator >= 0.0 && denominator >= 0.0 && numerator.is_finite() && denominator.is_finite())
        .then_some(numerator / denominator)
}

fn compare_container_ratio(left: f32, right: f32, operator: &str) -> bool {
    match operator {
        "<" => left < right,
        "<=" => left <= right,
        ">" => left > right,
        ">=" => left >= right,
        "=" | ":" => left == right || (left - right).abs() < 0.0001,
        _ => false,
    }
}

fn parse_container_ratio_comparison(ratio: f32, comparison: &str) -> bool {
    for operator in [">=", "<=", ">", "<", "=", ":"] {
        if let Some(value) = comparison.trim().strip_prefix(operator) {
            return parse_container_ratio(value)
                .is_some_and(|value| compare_container_ratio(ratio, value, operator));
        }
    }
    false
}

#[derive(Clone, Copy)]
struct StyleRangeContext {
    font_px: f32,
    root_font_px: f32,
    viewport_width: f32,
    viewport_height: f32,
}

pub(crate) fn length_needs_container_context(length: &crate::types::CssLength) -> bool {
    container::length_has_container_units(length)
}

fn container_style_query_matches(
    query: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> bool {
    if !query.to_ascii_lowercase().starts_with("style(") || !query.ends_with(')') {
        return false;
    }
    let body = query["style(".len()..query.len() - 1].trim();
    evaluate_style_query(body, style, context)
}

fn evaluate_style_query(
    query: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return false;
    }
    if query
        .as_bytes()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"not "))
    {
        return !evaluate_style_query(&query[4..], style, context);
    }
    for (keyword, all) in [("and", true), ("or", false)] {
        if let Some((start, end)) = find_keyword_outside_parens(query, keyword) {
            let left = query[..start].trim();
            let right = query[end..].trim();
            if left.starts_with('(') && right.starts_with('(') {
                return if all {
                    evaluate_style_query(left, style, context)
                        && evaluate_style_query(right, style, context)
                } else {
                    evaluate_style_query(left, style, context)
                        || evaluate_style_query(right, style, context)
                };
            }
        }
    }
    if query.starts_with('(') && query.ends_with(')') {
        let mut depth = 0usize;
        let wraps_all = query.bytes().enumerate().all(|(index, byte)| {
            match byte {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth > 0 || index == query.len() - 1
        });
        if wraps_all && depth == 0 {
            return evaluate_style_query(&query[1..query.len() - 1], style, context);
        }
    }
    evaluate_style_feature(query, style, context)
}

fn evaluate_style_feature(
    body: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> bool {
    if let Some(matches) = evaluate_style_range(body, style, context) {
        return matches;
    }
    let Some((property, value)) = body.split_once(':') else {
        return body.starts_with("--") && style.custom_props.contains_key(body);
    };
    let property = property.trim();
    let value = value.trim();
    let resolved = crate::css::resolve_var_references(value, &style.custom_props);
    let value = resolved.trim();
    if property.starts_with("--") {
        return style
            .custom_props
            .get(property)
            .is_some_and(|actual| actual.trim() == value);
    }
    if let Some(context) = context {
        return computed_style_declaration_matches(property, value, style, context);
    }
    match property.to_ascii_lowercase().as_str() {
        "color" => crate::css::parse_color(value).is_some_and(|c| c == style.color),
        "background-color" => {
            crate::css::parse_color(value).is_some_and(|c| c == style.background_color)
        }
        "display" => {
            let wanted = value.replace('-', "").to_ascii_lowercase();
            let actual = format!("{:?}", style.display).to_ascii_lowercase();
            actual == wanted
        }
        "font-weight" => {
            let wanted = match value.to_ascii_lowercase().as_str() {
                "normal" => Some(400),
                "bold" => Some(700),
                _ => value.parse::<u16>().ok(),
            };
            wanted.is_some_and(|wanted| style.font_weight.value() == wanted)
        }
        _ => false,
    }
}

fn computed_style_declaration_matches(
    property: &str,
    value: &str,
    style: &crate::types::ComputedStyle,
    context: StyleRangeContext,
) -> bool {
    use crate::dom::computed_style::{ComputedPropertyContext, computed_property_value};
    use properties::PropertyId;
    let Some(property) = syntax::keyword_token(property) else { return false; };
    let id = properties::resolve(&property.to_ascii_lowercase());
    // These shared shorthand validators do not yet reject conflicting
    // components. Font additionally has incomplete reset metadata.
    if matches!(id, PropertyId::Unknown | PropertyId::Font
        | PropertyId::PlaceItems | PropertyId::PlaceSelf | PropertyId::PlaceContent
        | PropertyId::TextEmphasis | PropertyId::AlignItems | PropertyId::AlignSelf
        | PropertyId::AlignContent | PropertyId::JustifyItems | PropertyId::JustifySelf
        | PropertyId::JustifyContent)
    {
        return false;
    }
    let value = apply::resolve_var_references_for_color_scheme(value, &style.custom_props, &style.color_scheme);
    let value = value.trim();
    if id == PropertyId::FontSize && syntax::keyword_token(value)
        .is_some_and(|keyword| keyword.eq_ignore_ascii_case("larger") || keyword.eq_ignore_ascii_case("smaller"))
    {
        return false;
    }
    // Fractional weights are valid CSS, but ComputedStyle stores u16 and loses
    // their precision. Do not falsely equate them with the rounded weight.
    if id == PropertyId::FontWeight && calc::parse_css_number(value).is_some_and(|number| number.fract() != 0.0) {
        return false;
    }
    if syntax::find_image_reference(value).is_some() || !style_length_units_supported(value) {
        // URL-bearing declarations need the query stylesheet's base URL.
        return false;
    }
    match rule::css_wide_keyword(value) {
        Some("inherit" | "revert" | "revert-layer") => return false,
        Some("unset") if properties::is_inherited(id) => return false,
        Some("initial" | "unset") => {},
        _ if !supports::declaration_value(id, value) => return false,
        _ => {},
    }
    let computed_context = ComputedPropertyContext {
        font_px: context.font_px,
        root_font_px: context.root_font_px,
        viewport_w: context.viewport_width,
        viewport_h: context.viewport_height,
        base_url: None,
    };
    fn longhands_match(
        id: PropertyId,
        actual: &crate::types::ComputedStyle,
        wanted: &crate::types::ComputedStyle,
        context: ComputedPropertyContext<'_>,
    ) -> bool {
        let longhands = property_defs::get(id).longhands;
        if longhands.is_empty() {
            let name = property_defs::get(id).name;
            let Some(actual) = computed_property_value(actual, name, context) else {
                return false;
            };
            computed_property_value(wanted, name, context)
                .is_some_and(|wanted| actual == wanted)
        } else {
            longhands.iter().all(|&longhand| longhands_match(longhand, actual, wanted, context))
        }
    }
    let mut wanted = style.clone();
    if !property_defs::get(id).longhands.is_empty() {
        apply::reset_to_initial(&mut wanted, id);
    }
    // Reuse the typed declaration path, including its existing length/math caches.
    let mut parsed = pre_parse_value(id, value);
    if let crate::types::CssValue::Length(length) = &mut parsed
        && matches!(length, crate::types::CssLength::Px(_) | crate::types::CssLength::Em(_)
            | crate::types::CssLength::Rem(_) | crate::types::CssLength::Vw(_)
            | crate::types::CssLength::Vh(_) | crate::types::CssLength::Vmin(_)
            | crate::types::CssLength::Vmax(_) | crate::types::CssLength::Calc(_)
            | crate::types::CssLength::CalcExpr(_) | crate::types::CssLength::Min(_)
            | crate::types::CssLength::Max(_) | crate::types::CssLength::Clamp(_)
            | crate::types::CssLength::Zero)
        && !length.has_percentage()
    {
        let px = length.resolve_vp(context.font_px, 0.0, context.root_font_px,
            context.viewport_width, context.viewport_height);
        if !px.is_finite() { return false; }
        *length = crate::types::CssLength::Px(px);
    }
    apply_css_value(&mut wanted, id, &parsed);
    finalize_current_color(&mut wanted);
    finalize_logical(&mut wanted);
    finalize_overflow_axes(&mut wanted);
    let resolve_length = |length: &crate::types::CssLength| length.resolve_vp(
        context.font_px, 0.0, context.root_font_px, context.viewport_width, context.viewport_height);
    apply::finalize_filter_values(&mut wanted, &resolve_length);
    shadow::finalize_box_shadows(&mut wanted, &resolve_length);
    shadow::finalize_text_shadows(&mut wanted, &resolve_length);
    longhands_match(id, style, &wanted, computed_context)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleRangeKind {
    Number,
    Percentage,
    Length,
    Angle,
    Time,
    Frequency,
    Resolution,
}

#[derive(Clone, Copy)]
struct StyleRangeValue {
    kind: StyleRangeKind,
    value: f32,
}

struct RangeComparisons<'a> {
    operands: [&'a str; 3],
    operators: [&'a str; 2],
    operator_count: usize,
    valid: bool,
}

impl<'a> RangeComparisons<'a> {
    fn operands(&self) -> &[&'a str] {
        &self.operands[..self.operator_count + 1]
    }

    fn operators(&self) -> &[&'a str] {
        &self.operators[..self.operator_count]
    }
}

fn split_range_comparisons(body: &str) -> Option<RangeComparisons<'_>> {
    let mut range = RangeComparisons {
        operands: [""; 3],
        operators: [""; 2],
        operator_count: 0,
        valid: true,
    };
    let mut start = 0;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut chars = body.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '<' | '>' | '=' if depth == 0 => {
                if range.operator_count == range.operators.len() {
                    range.valid = false;
                    return Some(range);
                }
                range.operands[range.operator_count] = body[start..index].trim();
                let end = if chars.peek().is_some_and(|(_, next)| *next == '=') {
                    chars.next().unwrap().0 + 1
                } else {
                    index + 1
                };
                range.operators[range.operator_count] = &body[index..end];
                range.operator_count += 1;
                start = end;
            }
            _ => {}
        }
    }
    if range.operator_count == 0 {
        return None;
    }
    range.operands[range.operator_count] = body[start..].trim();
    Some(range)
}

fn evaluate_style_range(
    body: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> Option<bool> {
    let range = split_range_comparisons(body)?;
    if !range.valid {
        return Some(false);
    }
    let operands = range.operands();
    let operators = range.operators();
    if operands.len() < 2 || operands.len() > 3 || operands.iter().any(|part| part.is_empty()) {
        return Some(false);
    }
    if operators.len() == 2
        && !((operators[0].starts_with('<') && operators[1].starts_with('<'))
            || (operators[0].starts_with('>') && operators[1].starts_with('>')))
    {
        return Some(false);
    }
    let mut values = [None; 3];
    for (index, operand) in operands.iter().enumerate() {
        values[index] = parse_style_range_value(operand, style, context);
        if values[index].is_none() {
            return Some(false);
        }
    }
    Some(operators.iter().enumerate().all(|(index, operator)| {
        compare_style_range_values(values[index].unwrap(), values[index + 1].unwrap(), operator)
    }))
}

fn parse_style_range_value(
    raw: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> Option<StyleRangeValue> {
    let raw = raw.trim();
    let resolved = if raw.starts_with("--") && !raw.contains([' ', '(', ')', ':']) {
        style.custom_props.get(raw)?.as_str().to_string()
    } else {
        raw.to_string()
    };
    let resolved = crate::css::resolve_var_references(&resolved, &style.custom_props);
    let value = resolved.trim().to_ascii_lowercase();
    let typed = if calc::is_math_function(&value) {
        [
            (StyleRangeKind::Number, calc::parse_calc_number(&value)),
            (
                StyleRangeKind::Percentage,
                calc::parse_math_percentage(&value),
            ),
            (StyleRangeKind::Length, parse_style_range_length(&value, context)),
            (StyleRangeKind::Angle, calc::parse_math_angle_deg(&value)),
            (StyleRangeKind::Time, calc::parse_math_time_ms(&value)),
            (
                StyleRangeKind::Frequency,
                calc::parse_math_frequency_hz(&value),
            ),
            (
                StyleRangeKind::Resolution,
                calc::parse_math_resolution_dppx(&value),
            ),
        ]
        .into_iter()
        .find_map(|(kind, value)| value.map(|value| StyleRangeValue { kind, value }))?
    } else if let Ok(number) = value.parse::<f32>() {
        StyleRangeValue {
            kind: StyleRangeKind::Number,
            value: number,
        }
    } else if let Some(number) = value.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
        StyleRangeValue {
            kind: StyleRangeKind::Percentage,
            value: number,
        }
    } else {
        let units = [
            ("dppx", StyleRangeKind::Resolution, 1.0),
            ("dpcm", StyleRangeKind::Resolution, 2.54 / 96.0),
            ("dpi", StyleRangeKind::Resolution, 1.0 / 96.0),
            ("khz", StyleRangeKind::Frequency, 1000.0),
            ("hz", StyleRangeKind::Frequency, 1.0),
            ("grad", StyleRangeKind::Angle, 0.9),
            ("turn", StyleRangeKind::Angle, 360.0),
            ("deg", StyleRangeKind::Angle, 1.0),
            ("rad", StyleRangeKind::Angle, 180.0 / std::f32::consts::PI),
            ("ms", StyleRangeKind::Time, 1.0),
            ("s", StyleRangeKind::Time, 1000.0),
        ];
        if let Some((number, kind, factor)) = units.iter().find_map(|(unit, kind, factor)| {
            value
                .strip_suffix(unit)
                .and_then(|v| v.parse::<f32>().ok())
                .map(|number| (number, *kind, *factor))
        }) {
            StyleRangeValue {
                kind,
                value: number * factor,
            }
        } else if let Some(px) = parse_style_range_length(&value, context) {
            StyleRangeValue {
                kind: StyleRangeKind::Length,
                value: px,
            }
        } else {
            return None;
        }
    };
    typed.value.is_finite().then_some(typed)
}

fn parse_style_range_length(value: &str, context: Option<StyleRangeContext>) -> Option<f32> {
    let Some(context) = context else {
        return if calc::is_math_function(value) {
            calc::parse_math_length_px(value)
        } else {
            let crate::types::CssLength::Px(px) = crate::css::parse_length_checked(value)? else {
                return None;
            };
            Some(px)
        };
    };
    if !calc::is_math_function(value) {
        let (_, _, end) = syntax::numeric_token(value)?;
        if end != value.len() {
            return None;
        }
    }
    // The shared parser lowers metric units to font-size approximations and
    // logical viewport units to physical axes. Neither is enough context here.
    if !style_length_units_supported(value) {
        return None;
    }
    let length = calc::parse_math_length_without_percentage(value)?;
    // A style range must stay a length, not a length-percentage. Query units
    // also need ancestor axis selection, which this context does not provide.
    if container::length_has_container_units(&length) {
        return None;
    }
    Some(length.resolve_vp(
        context.font_px,
        0.0,
        context.root_font_px,
        context.viewport_width,
        context.viewport_height,
    ))
}

fn style_length_units_supported(value: &str) -> bool {
    !syntax::numeric_components(value).iter().any(|token| {
        matches!(token.unit.to_ascii_lowercase().as_str(),
            "ex" | "ch" | "ic" | "cap" | "rex" | "rch" | "ric" | "rcap"
            | "lh" | "rlh" | "vi" | "vb" | "svi" | "svb" | "lvi" | "lvb" | "dvi" | "dvb"
            | "cqw" | "cqh" | "cqi" | "cqb" | "cqmin" | "cqmax")
    })
}

fn compare_style_range_values(
    left: StyleRangeValue,
    right: StyleRangeValue,
    operator: &str,
) -> bool {
    let same_kind = left.kind == right.kind
        || (left.kind == StyleRangeKind::Number
            && left.value == 0.0
            && right.kind == StyleRangeKind::Length)
        || (right.kind == StyleRangeKind::Number
            && right.value == 0.0
            && left.kind == StyleRangeKind::Length);
    if !same_kind {
        return false;
    }
    match operator {
        "<" => left.value < right.value,
        "<=" => left.value <= right.value,
        ">" => left.value > right.value,
        ">=" => left.value >= right.value,
        "=" => (left.value - right.value).abs() < f32::EPSILON,
        _ => false,
    }
}

pub mod animation;
pub(crate) mod box_alignment;
pub mod apply;
pub mod calc;
pub mod cascade;
pub mod cascade_incremental;
pub mod cascade_parallel;
pub(crate) mod cascade_preparation;
pub mod color_spaces;
pub mod color_interpolation;
pub mod container;
pub mod font;
pub mod font_face;
mod gradient_hints;
pub(crate) mod svg_stroke;
pub(crate) mod fill_stroke;
pub(crate) mod table_spacing;
pub(crate) mod html_text_paint;
pub(crate) mod paint_order;
pub use fill_stroke::PreparedPaint;
pub(crate) mod text_stroke;
pub mod grid_parse;
pub mod inherit;
pub mod keyframes;
mod language;
pub mod matching;
pub mod media_query;
mod overflow_clip;
pub mod parser;
pub mod properties;
pub mod property_defs;
mod quote_locale;
mod content_value;
pub(crate) use content_value::{content_image_value_for_style, content_value_for_source};
pub mod rule;
pub mod selector;
pub(crate) mod shadow;
pub use shadow::ShadowValue;
pub(crate) mod shape;
pub mod stylesheet;
mod supports;
pub(crate) mod scroll_spacing;
pub(crate) mod syntax;
pub(crate) use syntax::{CssInputFilter, RuleBoundaryEvent, RuleBoundaryScanner, numeric_components};
pub mod transform_parse;
pub mod ua_sheet;
pub mod value_parse;

pub use animation::*;
pub use apply::*;
pub(crate) use calc::*;
pub use cascade::*;
pub use cascade_incremental::*;
pub use cascade_parallel::*;
pub use container::*;
pub use font::*;
pub use font_face::*;
pub use grid_parse::*;
pub use inherit::*;
pub use keyframes::*;
pub use matching::*;
pub use media_query::*;
pub(crate) use overflow_clip::*;
pub use parser::*;
pub use rule::*;
pub use selector::*;
pub use stylesheet::*;
pub use transform_parse::*;
pub use ua_sheet::*;
pub use value_parse::*;

#[cfg(test)]
mod computed_container_style_tests {
    use super::*;
    use crate::types::*;

    fn matches(style: &ComputedStyle, condition: &str) -> bool {
        evaluate_container_with_context(condition, 100.0, 80.0, ContainerType::Normal,
            Some(style), 800.0, 400.0, Some(20.0))
    }

    #[test]
    fn container_columns_checked_grammar_validates_component_types() {
        use properties::PropertyId;
        for value in ["auto", r"a\75 to", "2", "calc(2.5)", "calc(-2)"] {
            assert!(supports::declaration_value(PropertyId::ColumnCount, value), "count {value}");
        }
        for value in ["0", "-1", "2.5", "2px", "none", "auto auto"] {
            assert!(!supports::declaration_value(PropertyId::ColumnCount, value), "count {value}");
        }
        for value in ["auto", r"a\75 to", "0", "2rem", "calc(-1px)", "min(2em, 30px)"] {
            assert!(supports::declaration_value(PropertyId::ColumnWidth, value), "width {value}");
        }
        for value in ["-1px", "2", "10%", "calc(0% + 1px)", "min(10%, 1px)",
            "min-content", "fit-content(20px)", "none"] {
            assert!(!supports::declaration_value(PropertyId::ColumnWidth, value), "width {value}");
        }
        for value in ["auto", "auto auto", "2", "0", "2em 3", "3 2em", "auto 2em",
            "2 auto", "calc(2.5) min(2em, 40px)", r"a\75 to 2em"] {
            assert!(supports::declaration_value(PropertyId::Columns, value), "columns {value}");
        }
        for value in ["2 3", "20px 30px", "2em 3 4", "-1px", "10%", "calc(1px + 0%)", "banana"] {
            assert!(!supports::declaration_value(PropertyId::Columns, value), "columns {value}");
        }
    }

    #[test]
    fn container_columns_application_checks_before_mutation_and_resets_omissions() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "columns", "40px 3");
        for (property, value) in [
            ("columns", "20px 30px"), ("columns", "2 3"), ("columns", "-1px"),
            ("columns", "calc(1px + 0%)"), ("column-width", "-1px"),
            ("column-width", "10%"), ("column-width", "none"),
            ("column-count", "0"), ("column-count", "2.5"),
        ] {
            apply_property(&mut style, property, value);
            assert_eq!(style.column_count, Some(3), "{property}: {value}");
            assert_eq!(style.column_width, CssLength::Px(40.0), "{property}: {value}");
        }
        apply_property(&mut style, "columns", "2");
        assert_eq!(style.column_count, Some(2));
        assert_eq!(style.column_width, CssLength::Auto);
        apply_property(&mut style, "columns", "2rem");
        assert_eq!(style.column_count, None);
        assert_eq!(style.column_width, CssLength::Rem(2.0));
        apply_property(&mut style, "columns", "auto auto");
        assert_eq!(style.column_count, None);
        assert_eq!(style.column_width, CssLength::Auto);
        apply_property(&mut style, "columns", "0");
        assert_eq!(style.column_count, None);
        assert_eq!(style.column_width, CssLength::Zero);
        apply_property(&mut style, "columns", "calc(-3)");
        assert_eq!(style.column_count, Some(1));
        assert_eq!(style.column_width, CssLength::Auto);
    }

    #[test]
    fn container_columns_computed_comparison_applies_through_cascade_and_cssom() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            html { font-size: 20px; }
            .panel { font-size: 24px; columns: 40px 3; width: 180px; }
            .panel { column-width: 10% !important; }
            .other { columns: 41px 3; }
            #zero { columns: calc(-1em) calc(-2); }
            .target { color: red; }
            @container style((columns: calc(2.5) 2rem) and (column-width: 5vw)) {
                .target { color: green; }
            }
            @container style(columns: 0px 1) { #zero-target { color: green; } }
            @container style(columns: 2) { .target { color: blue; } }
            @container style(columns: 20px 20px) { .target { color: blue; } }
            @container style(column-width: -1px) { .target { color: blue; } }
            </style><div id=panel class=panel><div id=target class=target>x</div></div>
            <div class="panel other"><div id=other class=target>x</div></div>
            <div id=zero><div id=zero-target class=target>x</div></div>"#, 800.0);
        for (id, expected) in [("#target", Color::rgb(0, 128, 0)),
            ("#other", Color::rgb(255, 0, 0)), ("#zero-target", Color::rgb(0, 128, 0))] {
            assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.color, expected, "{id}");
        }
        let panel = doc.get_element_by_id("panel").unwrap();
        assert_eq!(doc.computed_style_property_current(panel, "column-width"), "40px");
        assert_eq!(doc.computed_style_property_current(panel, "column-count"), "3");
        let zero = doc.get_element_by_id("zero").unwrap();
        assert_eq!(doc.computed_style_property_current(zero, "column-width"), "0px");
        let mut style = ComputedStyle::default();
        style.font_size = CssLength::Px(24.0);
        assert!(matches(&style, "style(columns: initial)"));
        assert!(matches(&style, "style(columns: auto auto)"));
        apply_property(&mut style, "columns", "2rem calc(2.5)");
        assert!(matches(&style, "style(columns: 3 40px)"));
        assert!(!matches(&style, "style(columns: 3)"));
        assert!(!matches(&style, "style(columns: 40px)"));
    }

    #[test]
    fn container_style_shorthands_compare_each_computed_longhand() {
        let mut style = ComputedStyle::default();
        style.font_size = CssLength::Px(24.0);
        for (property, value) in [
            ("color", "red"), ("background-color", "blue"),
            ("margin", "24px 40px"), ("padding", "10% 2px 3px 4px"),
            ("border", "2px solid red"), ("border-radius", "12px 24px / 4px 8px"),
            ("gap", "24px 40px"), ("flex", "1 2 40px"),
            ("flex-flow", "column wrap"), ("overflow", "hidden visible"),
            ("place-items", "center start"), ("columns", "20px 2"),
            ("inset", "1px 2px 3px 4px"), ("list-style", "square inside none"),
            ("font-weight", "bold"),
        ] {
            apply_property(&mut style, property, value);
        }
        finalize_current_color(&mut style);
        finalize_logical(&mut style);
        finalize_overflow_axes(&mut style);
        for condition in [
            "style(margin: 1em 2rem)", "style(padding: 10% 2px 3px 4px)",
            "style(border: calc(1px + 1px) solid currentColor)",
            "style(border-radius: .5em 1em / 4px 8px)",
            "style(gap: 1em 2rem)", "style(flex-basis: 2rem)",
            "style(overflow: hidden auto)", "style(overflow: hidden visible)",
            "style(inset: 1px 2px 3px 4px)", "style(font-size: 1em)",
            "style(font-weight: 700)", "style(color: rgb(255, 0, 0))",
            "style(not (margin: 24px))",
            "style((margin: 1em 2rem) and (border-color: red))",
        ] {
            assert!(matches(&style, condition), "{condition}");
        }
        for condition in [
            "style(margin: 24px)", "style(padding: 0)",
            "style(border: solid red)", "style(border: 2px dashed red)",
            "style(flex-flow: column)", "style(place-items: center)",
            "style(margin: 1px 2px 3px 4px 5px)", "style(margin: -1%)",
            "style(padding: -1px)", "style(overflow: hidden banana)",
            "style(margin: revert)", "style(margin: revert-layer)",
            "style(unknown-property: red)", "style(font: 24px serif)",
            "style(flex-flow: column column)", "style(columns: 20px 20px)",
            "style(list-style: inside outside)", "style(place-items: center center center)",
            "style(line-height: 1.5)", "style(min-width: 0px)",
            "style(font-size: 100%)", "style(font-size: larger)",
            "style(font-weight: 700.5)", "style(flex-grow: 1.0000005)",
        ] {
            assert!(!matches(&style, condition), "{condition}");
        }
        apply_property(&mut style, "margin", "initial");
        assert!(matches(&style, "style(margin: initial)"));
        assert!(matches(&style, "style(margin: unset)"));
        // The border shorthand also resets all border-image longhands.
        apply_property(&mut style, "border-image-source", "url(image.png)");
        assert!(!matches(&style, "style(border: 2px solid red)"));
    }

    #[test]
    fn container_style_shorthand_comparison_applies_through_document_cascade() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html>
            <style>
                html { font-size: 20px; }
                .outer { font-size: 24px; width: 100px; color: blue;
                    margin: 24px 40px; padding: 10%; border: 2px solid blue;
                    --spacing: 1em 2rem; }
                .other { margin-bottom: 25px; }
                .target { font-size: 7px; color: red; background: red; }
                @container style((margin: var(--spacing)) and (padding: 10%)) {
                    .target { color: green; }
                }
                @container style(border: 2px solid currentColor) {
                    .target { background: green; }
                }
                @container style(padding: 0px) { .target { color: blue; } }
            </style>
            <div class=outer><div id=target class=target>x</div></div>
            <div class="outer other"><div id=other class=target>x</div></div>"#, 800.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let other = crate::dom::query_selector(&doc.root, "#other").unwrap();
        assert_eq!(target.style.color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.background_color, Color::rgb(0, 128, 0));
        assert_eq!(other.style.color, Color::rgb(255, 0, 0));
        assert_eq!(other.style.background_color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn container_size_thresholds_reject_mixed_percent_math() {
        for condition in [
            "(min-width: calc(1px + 50%))", "(width > calc(1px + 50%))",
            "(calc(1px + 50%) < width)", "(0px < width < calc(1000px + 50%))",
            "(width > calc(0% + 1px))", "(width > min(1px, 10%))",
        ] {
            assert!(!evaluate_container(condition, 100.0, 80.0), "{condition}");
        }
        assert!(evaluate_container("(width > calc(1px + 50px))", 100.0, 80.0));
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            #panel { container-type: inline-size; width: 100px; }
            #target { color: red; }
            @container (width > calc(1px + 50%)) { #target { color: green; } }
            </style><div id=panel><div id=target>x</div></div>"#, 800.0);
        assert_eq!(crate::dom::query_selector(&doc.root, "#target").unwrap().style.color,
            Color::rgb(255, 0, 0));
    }
}
