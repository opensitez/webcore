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
#[cfg(test)]
mod container_unknown_tests;
#[cfg(test)]
mod box_color_tests;
mod style_boolean;
pub(crate) mod gap_rule_colors;
pub(crate) mod publication;
pub use registered_properties::PropertyRegistration;
pub(crate) use registered_properties::PropertyRegistrations;
pub(crate) use registered_properties::argument_syntax;
pub(crate) use typed_om::{reify_unregistered, ReifiedValue};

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
    evaluate_container_result(condition, w, h, container_type, style,
        viewport_width, viewport_height, root_font_px) == Some(true)
}

fn evaluate_container_result(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>,
    viewport_width: f32,
    viewport_height: f32,
    root_font_px: Option<f32>,
) -> Option<bool> {
    match container_query(condition, w, h, container_type, style, viewport_width, viewport_height, root_font_px) {
        ContainerQuery::Unselectable => None,
        ContainerQuery::True => Some(true),
        ContainerQuery::False | ContainerQuery::Unknown => Some(false),
    }
}

/// Whether a container of `container_type` can answer `condition`, i.e. is
/// selected as its query container (every queried size feature is on an axis
/// it contains).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn container_query_selects(condition: &str, w: f32, h: f32, container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>, viewport_width: f32, viewport_height: f32, root_font_px: Option<f32>,
) -> bool {
    evaluate_container_result(condition, w, h, container_type, style, viewport_width, viewport_height, root_font_px)
        .is_some()
}

/// A container query's value (css-conditional-5 §6). `Unknown` comes from
/// `<general-enclosed>` and absorbs every operator, so a query holding one
/// never matches (WPT container-queries/query-evaluation.html:
/// `((width) or (unknown))` is false). `Unselectable`: a queried size feature
/// needs an axis this container does not contain, which skips it during
/// container selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ContainerQuery { True, False, Unknown, Unselectable }

impl ContainerQuery {
    fn from_bool(value: bool) -> Self { if value { Self::True } else { Self::False } }
    fn not(self) -> Self {
        match self { Self::True => Self::False, Self::False => Self::True, other => other }
    }
    fn combine(self, other: Self, value: fn(bool, bool) -> bool) -> Self {
        use ContainerQuery::*;
        match (self, other) {
            (Unselectable, _) | (_, Unselectable) => Unselectable,
            (Unknown, _) | (_, Unknown) => Unknown,
            (left, right) => Self::from_bool(value(left == True, right == True)),
        }
    }
    fn and(self, other: Self) -> Self { self.combine(other, |left, right| left && right) }
    fn or(self, other: Self) -> Self { self.combine(other, |left, right| left || right) }
}

/// `<query-in-parens>`: one balanced parenthesized group, or a function form
/// such as `style(...)` (a `<general-enclosed>` function evaluates unknown).
fn is_query_in_parens(source: &str) -> bool {
    let source = source.trim();
    if source.starts_with('(') {
        return syntax::function_body(source, 1).is_some_and(|(_, end)| end == source.len());
    }
    syntax::name_token(source).is_some_and(|(_, consumed, function)| function
        && syntax::function_body(source, consumed).is_some_and(|(_, end)| end == source.len()))
}

#[allow(clippy::too_many_arguments)]
fn container_query(
    condition: &str,
    w: f32,
    h: f32,
    container_type: crate::types::ContainerType,
    style: Option<&crate::types::ComputedStyle>,
    viewport_width: f32,
    viewport_height: f32,
    root_font_px: Option<f32>,
) -> ContainerQuery {
    let evaluate = |condition| container_query(condition, w, h,
        container_type, style, viewport_width, viewport_height, root_font_px);
    let cond = condition.trim();
    if cond.is_empty() {
        return ContainerQuery::True;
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
                    // Each comma branch selects/evaluates independently.
                    let branch = |source| evaluate(source) == ContainerQuery::True;
                    return ContainerQuery::from_bool(branch(&cond[..i]) || branch(&cond[i + 1..]));
                }
                _ => {}
            }
        }
    }

    if cond.starts_with('(') {
        if let Some((body, end)) = syntax::function_body(cond, 1)
            && end == cond.len()
        {
            return evaluate(body);
        }
    }
    // `not`/`and`/`or` combine `<query-in-parens>` operands only; anything
    // else (`(width > 1px and height > 1px)`) is `<general-enclosed>`: unknown.
    if let Some((0, end)) = find_keyword_outside_parens(cond, "not") {
        let operand = cond[end..].trim();
        return if is_query_in_parens(operand) { evaluate(operand).not() } else { ContainerQuery::Unknown };
    }
    for (keyword, combine) in [("and", ContainerQuery::and as fn(_, _) -> _), ("or", ContainerQuery::or)] {
        if let Some((start, end)) = find_keyword_outside_parens(cond, keyword) {
            let (left, right) = (&cond[..start], &cond[end..]);
            if !is_query_in_parens(left) || !(is_query_in_parens(right)
                || find_keyword_outside_parens(right, keyword).is_some())
            {
                return ContainerQuery::Unknown;
            }
            return combine(evaluate(left), evaluate(right));
        }
    }

    let lower = crate::css::media_query::normalize_feature_colon(cond);
    let lower = lower.trim();

    crate::css::media_query::set_media_viewport(viewport_width, viewport_height);

    if lower.starts_with("scroll-state(") || lower.starts_with("anchored(") {
        let answer = if lower.starts_with("anchored(") { scroll_state::evaluate_anchored(lower) }
            else { scroll_state::evaluate(lower) };
        return match answer {
            None => ContainerQuery::Unselectable,
            Some(None) => ContainerQuery::Unknown,
            Some(Some(matches)) => ContainerQuery::from_bool(matches),
        };
    }
    // `unzoom` is 1/effective zoom: size features and style() values compare
    // unzoomed CSS pixels (css-viewport-1 §5), so the query's em basis is
    // the container's unzoomed font (`root_font_px` arrives unzoomed).
    let range_context = |s: &crate::types::ComputedStyle, unzoom: f32| root_font_px.and_then(|root_font_px| {
        // Cascade stores the computed font size as pixels. Do not invent
        // a parent-font basis for an unresolved standalone style.
        let crate::types::CssLength::Px(font_px) = s.font.font_size else {
            return None;
        };
        let font_px = font_px * unzoom;
        Some(StyleRangeContext {
            font_px,
            root_font_px,
            viewport_width,
            viewport_height,
            viewport_axes: s.text.writing_mode.into(),
            line_height_px: crate::types::LineHeightBasis::of_computed(&s.font.line_height)
                .map(|basis| basis.per_em * font_px + basis.px * unzoom),
            root_line_height_px: STYLE_QUERY_ROOT_LINE_HEIGHT.get()
                .map(|basis| basis.per_em * root_font_px + basis.px),
            // Measuring selects a font; only queries with font units need it.
            measured: style_query_has_font_units(cond).then(|| measured_style_query_metrics(s)).flatten(),
        })
    });
    if lower.starts_with("style(") {
        if cond.len() > "style()".len() && cond.ends_with(')')
            && !style_query_is_known(&cond["style(".len()..cond.len() - 1])
        {
            return ContainerQuery::Unknown;
        }
        return style.and_then(|s| {
            let context = range_context(s, 1.0 / zoom::effective(s));
            container_style_query_matches(cond, s, context)
        }).map_or(ContainerQuery::Unselectable, ContainerQuery::from_bool);
    }
    // css-conditional-5 §container-rule: relative lengths in a size feature
    // resolve against the query container's computed values (`1em` is its
    // font size; WPT `font-relative-units`), not the media-query initial
    // font.
    let unzoom = style.map_or(1.0, |s| 1.0 / zoom::effective(s));
    let (w, h) = (w * unzoom, h * unzoom);
    // css-conditional-5 §container-size-features: `inline-size` and
    // `block-size` follow the query container's writing mode (WPT
    // `zoom/container-queries-inline-size`, `-block-size`).
    let vertical = style.is_some_and(|s| s.text.writing_mode != crate::types::WritingMode::HorizontalTB);
    let (inline, block) = if vertical { (h, w) } else { (w, h) };
    let _size_context = SizeQueryContextScope::enter(style.and_then(|s| range_context(s, unzoom)));

    // `<mf-boolean>`: a size feature alone is true when it is not zero.
    let axis = match lower {
        "width" => Some((physical_axis_supported(container_type, vertical, false), w)),
        "inline-size" => Some((kind_supports_inline(container_type), inline)),
        "height" => Some((physical_axis_supported(container_type, vertical, true), h)),
        "block-size" => Some((container_type == crate::types::ContainerType::Size, block)),
        _ => None,
    };
    if let Some((supported, value)) = axis {
        return if !supported { ContainerQuery::Unselectable }
            else if value.is_nan() { ContainerQuery::Unknown }
            else { ContainerQuery::from_bool(value != 0.0) };
    }
    if container_size_query_supported(lower, container_type, vertical) {
        // NaN: a container that cannot be a size container
        // (`container::query_entry_size`) answers unknown.
        if w.is_nan() || h.is_nan() { return ContainerQuery::Unknown; }
        return ContainerQuery::from_bool(evaluate_container_size_feature(lower, (w, h), (inline, block),
            container_type, vertical));
    }
    if container_size_query_names_feature(lower) { ContainerQuery::Unselectable } else { ContainerQuery::Unknown }
}

fn kind_supports_inline(kind: crate::types::ContainerType) -> bool {
    kind != crate::types::ContainerType::Normal
}

/// css-conditional-5 §container-type: `inline-size` contains only the
/// container's inline axis, which is its physical height when its writing
/// mode is vertical (`container::QueryAxes`, which selects containers).
fn physical_axis_supported(kind: crate::types::ContainerType, vertical: bool, height: bool) -> bool {
    use crate::types::ContainerType;
    kind == ContainerType::Size || kind == ContainerType::InlineSize && vertical == height
}

/// Whether a leaf names a size feature at all (so an unsupporting container
/// is skipped), as opposed to `<general-enclosed>` content.
fn container_size_query_names_feature(condition: &str) -> bool {
    use crate::types::ContainerType;
    container_size_query_supported(condition, ContainerType::Size, false)
}

fn container_size_query_supported(condition: &str, kind: crate::types::ContainerType, vertical: bool) -> bool {
    use crate::types::ContainerType;
    let supports = |feature: &str| match feature {
        "inline-size" => kind != ContainerType::Normal,
        "width" | "min-width" | "max-width" => physical_axis_supported(kind, vertical, false),
        "height" | "min-height" | "max-height" => physical_axis_supported(kind, vertical, true),
        "block-size" | "orientation" | "aspect-ratio" | "min-aspect-ratio" | "max-aspect-ratio" => kind == ContainerType::Size,
        _ => false,
    };
    if let Some((feature, _)) = condition.split_once(':') {
        return supports(feature.trim());
    }
    split_range_comparisons(condition).is_some_and(|range|
        range.operands().iter().any(|feature| supports(feature.trim())))
}

fn evaluate_container_size_feature(
    lower: &str, (w, h): (f32, f32), (inline, block): (f32, f32), container_type: crate::types::ContainerType,
    vertical: bool,
) -> bool {

    // Legacy min-/max- syntax
    if let Some(rest) = lower.strip_prefix("min-width:") {
        if !physical_axis_supported(container_type, vertical, false) {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| w >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-width:") {
        if !physical_axis_supported(container_type, vertical, false) {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| w <= value);
    }
    if let Some(rest) = lower.strip_prefix("min-height:") {
        if !physical_axis_supported(container_type, vertical, true) {
            return false;
        }
        return parse_container_query_px(rest.trim()).is_some_and(|value| h >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-height:") {
        if !physical_axis_supported(container_type, vertical, true) {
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
        let parts = syntax::split_component_values(&lower[..]).into_iter().collect::<Vec<_>>();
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
            if let Some(dim) = container_size_dimension(operands[1], (w, h), (inline, block), container_type, vertical) {
                return parse_container_query_px(operands[0])
                    .is_some_and(|value| compare_container_size(value, dim, operators[0]));
            }
        } else if operands.len() == 3 {
            if let Some(dim) = container_size_dimension(operands[1], (w, h), (inline, block), container_type, vertical) {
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
        if !physical_axis_supported(container_type, vertical, false) {
            return false;
        }
        if let Some(v) = parse_range(rest, w) {
            return v;
        }
    }
    if let Some(rest) = lower.strip_prefix("height") {
        if !physical_axis_supported(container_type, vertical, true) {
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
        if let Some(v) = parse_range(rest, inline) {
            return v;
        }
    }
    if let Some(rest) = lower.strip_prefix("block-size") {
        if container_type != crate::types::ContainerType::Size {
            return false;
        }
        if let Some(v) = parse_range(rest, block) {
            return v;
        }
    }

    // Unknown features do not match a container.
    false
}

fn container_size_dimension(
    feature: &str,
    (width, height): (f32, f32),
    (inline, block): (f32, f32),
    container_type: crate::types::ContainerType,
    vertical: bool,
) -> Option<f32> {
    use crate::types::ContainerType;
    match feature {
        "width" if physical_axis_supported(container_type, vertical, false) => Some(width),
        "inline-size" if container_type != ContainerType::Normal => Some(inline),
        "height" if physical_axis_supported(container_type, vertical, true) => Some(height),
        "block-size" if container_type == ContainerType::Size => Some(block),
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
        | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
        | CssLength::Stretch
        | CssLength::Percent(_) => return None,
        _ => {}
    }
    let resolved = SIZE_QUERY_CONTEXT.get().map_or_else(|| parse_media_px(value), |context| context.resolve(&length));
    (resolved.is_finite() && resolved >= 0.0).then_some(resolved)
}

thread_local! {
    /// The query container's context while one of its size features is
    /// evaluated (`SizeQueryContextScope`).
    static SIZE_QUERY_CONTEXT: std::cell::Cell<Option<StyleRangeContext>> = const { std::cell::Cell::new(None) };
}

struct SizeQueryContextScope(Option<StyleRangeContext>);

impl SizeQueryContextScope {
    fn enter(context: Option<StyleRangeContext>) -> Self {
        Self(SIZE_QUERY_CONTEXT.replace(context))
    }
}

impl Drop for SizeQueryContextScope {
    fn drop(&mut self) { SIZE_QUERY_CONTEXT.set(self.0); }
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
    viewport_axes: crate::types::ViewportAxes,
    /// The container's computed line height in px for `lh`; `None` for
    /// `line-height: normal`, which needs measured font metrics.
    line_height_px: Option<f32>,
    /// The root's computed line height in px for `rlh`, as the cascade
    /// resolves it (`Stylesheet::root_line_height`); `None` outside a cascade.
    root_line_height_px: Option<f32>,
    /// The container's measured font metrics (`ex`/`ch`/`ic`/`cap` and a
    /// `normal` line height) when layout supplies them
    /// (`StyleQueryFontMetrics`); `None` leaves those units unknown.
    measured: Option<crate::types::FontRelativeMetrics>,
}

type StyleQueryMeasure = std::rc::Rc<dyn Fn(&crate::types::ComputedStyle) -> crate::types::FontRelativeMetrics>;

thread_local! {
    /// Layout's font measurement while it resolves container queries.
    static STYLE_QUERY_FONT_METRICS: std::cell::RefCell<Option<StyleQueryMeasure>> =
        const { std::cell::RefCell::new(None) };
}

/// Installs layout's font measurement for `style()` range queries on this
/// thread until dropped, so `ex`/`ch`/`ic`/`cap` and `lh` with a `normal`
/// line height compare with the container's measured metrics, as Chrome's
/// do. Queries evaluated without one (no font system) keep those units
/// unknown rather than comparing fontless guesses.
pub(crate) struct StyleQueryFontMetrics(Option<StyleQueryMeasure>);

impl StyleQueryFontMetrics {
    pub(crate) fn install(measure: StyleQueryMeasure) -> Self {
        Self(STYLE_QUERY_FONT_METRICS.with(|slot| slot.replace(Some(measure))))
    }
}

impl Drop for StyleQueryFontMetrics {
    fn drop(&mut self) {
        let previous = self.0.take();
        STYLE_QUERY_FONT_METRICS.with(|slot| *slot.borrow_mut() = previous);
    }
}

type CascadeNormalLineMeasure = std::rc::Rc<dyn Fn(&crate::types::ComputedStyle, f32) -> stylesheet::MeasuredFont>;

thread_local! {
    /// Layout's `line-height: normal` measurement while it cascades.
    static CASCADE_FONT_MEASURE: std::cell::RefCell<Option<CascadeNormalLineMeasure>> =
        const { std::cell::RefCell::new(None) };
}

/// Installs layout's font measurement for the cascade on this thread until
/// dropped: `lh`/`rlh` in `font-size` and `line-height` then resolve a
/// parent's or root's `line-height: normal` against its first available
/// font's line spacing, and `ex`/`ch`/`ic`/`cap` in `line-height` against the
/// element's font (`Stylesheet::normal_line_heights`), as Chrome does.
pub(crate) struct CascadeFontMeasure(Option<CascadeNormalLineMeasure>);

impl CascadeFontMeasure {
    pub(crate) fn install(measure: CascadeNormalLineMeasure) -> Self {
        Self(CASCADE_FONT_MEASURE.with(|slot| slot.replace(Some(measure))))
    }
}

impl Drop for CascadeFontMeasure {
    fn drop(&mut self) {
        let previous = self.0.take();
        CASCADE_FONT_MEASURE.with(|slot| *slot.borrow_mut() = previous);
    }
}

pub(crate) fn measure_cascade_font(style: &crate::types::ComputedStyle, font_px: f32) -> Option<stylesheet::MeasuredFont> {
    let measure = CASCADE_FONT_MEASURE.with(|slot| slot.borrow().clone())?;
    Some(measure(style, font_px))
}

fn style_query_has_font_units(query: &str) -> bool {
    syntax::numeric_components(query).iter().any(|token| {
        ["ex", "ch", "ic", "cap", "rex", "rch", "ric", "rcap", "lh", "rlh"]
            .iter().any(|unit| token.unit.eq_ignore_ascii_case(unit))
    })
}

fn measured_style_query_metrics(style: &crate::types::ComputedStyle) -> Option<crate::types::FontRelativeMetrics> {
    let measure = STYLE_QUERY_FONT_METRICS.with(|slot| slot.borrow().clone())?;
    Some(measure(style))
}

thread_local! {
    /// The cascade's root line-height basis while it evaluates container
    /// queries (`with_style_query_root_line_height`).
    static STYLE_QUERY_ROOT_LINE_HEIGHT: std::cell::Cell<Option<crate::types::LineHeightBasis>> =
        const { std::cell::Cell::new(None) };
}

/// Run `f` with `basis` as the root line height `rlh` resolves against in
/// `style()` queries, restoring the previous one afterwards.
pub(crate) fn with_style_query_root_line_height<R>(
    basis: Option<crate::types::LineHeightBasis>, f: impl FnOnce() -> R,
) -> R {
    let previous = STYLE_QUERY_ROOT_LINE_HEIGHT.replace(basis);
    let result = f();
    STYLE_QUERY_ROOT_LINE_HEIGHT.set(previous);
    result
}

thread_local! {
    /// The stylesheet's `@property` registrations while container queries
    /// run (`with_style_query_registrations`): `style(--x: v)` compares
    /// registered properties by computed value.
    static STYLE_QUERY_REGISTRATIONS: std::cell::RefCell<Option<std::sync::Arc<PropertyRegistrations>>>
        = const { std::cell::RefCell::new(None) };
    /// The query container's own cascade scope while a `style()` query runs
    /// (`with_style_query_scope`): its parent's style, for `inherit`/`unset`
    /// query values, and the container units its ancestors give a value
    /// declared on it (css-conditional-5 §6.1: the query value is computed
    /// as if declared on the container).
    static STYLE_QUERY_SCOPE: std::cell::RefCell<Option<StyleQueryScope>>
        = const { std::cell::RefCell::new(None) };
}

#[derive(Clone)]
pub(crate) struct StyleQueryScope {
    pub parent: Option<std::sync::Arc<crate::types::ComputedStyle>>,
    pub query: crate::types::QueryContainerSizes,
}

/// Whether `condition` reads the query container's scope (`inherit`/`unset`
/// values or container units), so it must be evaluated with
/// `with_style_query_scope` and not cached by container style alone.
pub(crate) fn style_query_needs_scope(condition: &str) -> bool {
    let lower = condition.to_ascii_lowercase();
    lower.contains("--") && (lower.contains("inherit") || lower.contains("unset") || lower.contains("cq"))
}

pub(crate) fn with_style_query_scope<R>(scope: Option<StyleQueryScope>, f: impl FnOnce() -> R) -> R {
    let previous = STYLE_QUERY_SCOPE.with(|slot| slot.replace(scope));
    let result = f();
    STYLE_QUERY_SCOPE.with(|slot| *slot.borrow_mut() = previous);
    result
}

fn style_query_scope() -> Option<StyleQueryScope> {
    STYLE_QUERY_SCOPE.with(|slot| slot.borrow().clone())
}

/// Run `f` with `registrations` visible to `style()` queries, restoring the
/// previous ones afterwards.
pub(crate) fn with_style_query_registrations<R>(
    registrations: Option<std::sync::Arc<PropertyRegistrations>>,
    f: impl FnOnce() -> R,
) -> R {
    let previous = STYLE_QUERY_REGISTRATIONS.with(|slot| slot.replace(registrations));
    let result = f();
    STYLE_QUERY_REGISTRATIONS.with(|slot| *slot.borrow_mut() = previous);
    result
}

/// A registered (typed) custom property's value in `style()`, computed per
/// its registration in the query container's context (css-conditional-5
/// §6.1: the query value is computed as if declared on the container). Its
/// boolean form compares the actual value against the computed initial.
/// `None` when `name` has no typed registration.
fn registered_style_query(
    name: &str,
    wanted: Option<&str>,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> Option<bool> {
    STYLE_QUERY_REGISTRATIONS.with(|slot| {
        let registrations = slot.borrow();
        let registration = registrations.as_ref()?.get(name)?;
        if registration.syntax == "*" { return None; }
        let mut value_context = registered_properties::RegisteredValueContext {
            color: style.text.color,
            ..Default::default()
        };
        if let Some(context) = context {
            value_context.font = context.font_px;
            value_context.root_font = context.root_font_px;
            value_context.width = context.viewport_width;
            value_context.height = context.viewport_height;
            value_context.axes = context.viewport_axes;
        }
        let scope = style_query_scope();
        if let Some(scope) = &scope {
            value_context.query = scope.query;
        }
        let initial = registration.computed_initial(value_context);
        let actual = style.custom_props.get(name).map(|value| value.trim().to_string()).or(initial.clone());
        Some(match wanted {
            None => actual.is_some() && actual != initial,
            Some(wanted) if syntax::keyword_eq(wanted, "initial") => actual == initial,
            // css-cascade-4 defaulting keywords name the container's parent's
            // computed value (`unset` only for an inherited registration;
            // WPT `custom-property-style-queries`).
            Some(wanted) if syntax::keyword_eq(wanted, "inherit")
                || syntax::keyword_eq(wanted, "unset") && registration.inherits => {
                let parent = scope.as_ref().and_then(|scope| scope.parent.as_ref())
                    .and_then(|parent| parent.custom_props.get(name).map(|value| value.trim().to_string()))
                    .or(initial);
                actual == parent
            }
            Some(wanted) if syntax::keyword_eq(wanted, "unset") => actual == initial,
            // `lh`/`rlh` in the wanted value resolve against the container's
            // and the root's line heights (WPT
            // style-query-registered-custom-root-relative-units-change).
            Some(wanted) => registered_properties::with_query_metrics(context.map(|context| context.metrics()),
                || registration.compute(wanted, value_context))
                .is_some_and(|wanted| actual.as_deref() == Some(wanted.trim())),
        })
    })
}

impl StyleRangeContext {
    fn metrics(&self) -> crate::types::FontRelativeMetrics {
        let mut metrics = self.measured.unwrap_or_default();
        if let Some(px) = self.line_height_px {
            metrics.line_height = Some(crate::types::LineHeightBasis { per_em: 0.0, px });
        }
        if let Some(px) = self.root_line_height_px {
            metrics.root_line_height = Some(crate::types::LineHeightBasis { per_em: 0.0, px });
        }
        metrics
    }

    fn resolve(&self, length: &crate::types::CssLength) -> f32 {
        length.resolve_font_query_vp_in(self.font_px, 0.0, self.root_font_px, self.viewport_width,
            self.viewport_height, Default::default(), &self.metrics(), self.viewport_axes)
    }
}

pub(crate) fn length_needs_container_context(length: &crate::types::CssLength) -> bool {
    container::length_has_container_units(length)
}

fn container_style_query_matches(
    query: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> Option<bool> {
    if !query.to_ascii_lowercase().starts_with("style(") || !query.ends_with(')') {
        return None;
    }
    let body = query["style(".len()..query.len() - 1].trim();
    evaluate_style_query(body, style, context)
}

/// css-conditional-5 §5.2: whether a `style()` body matches `<style-query>`.
/// One that does not is `<general-enclosed>`, which is valid but evaluates
/// unknown (WPT at-container-style-parsing: `style(--foo: bar;)`,
/// `style(style(--foo: bar))`, `style(10px < 10em > 10)`, `style( < 10em)`,
/// `style(10px < 10em !)`).
fn style_query_is_known(query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return false;
    }
    if query.len() > 3 && query.as_bytes()[..3].eq_ignore_ascii_case(b"not")
        && query.as_bytes()[3].is_ascii_whitespace()
    {
        return style_in_parens_is_known(&query[3..]);
    }
    if let Some(inner) = style_parens_body(query) {
        return style_query_is_known(inner);
    }
    // `<style-in-parens> [ and <style-in-parens> ]*` (or `or`). A split whose
    // operands are not all parenthesized falls through (mixed `and`/`or`
    // leaves one operand holding the other keyword; `--x: a and b` is a
    // feature value).
    for keyword in ["and", "or"] {
        let Some((start, end)) = find_keyword_outside_parens(query, keyword) else { continue };
        let mut operands = vec![&query[..start]];
        let mut rest = &query[end..];
        while let Some((start, end)) = find_keyword_outside_parens(rest, keyword) {
            operands.push(&rest[..start]);
            rest = &rest[end..];
        }
        operands.push(rest);
        if operands.iter().all(|operand| style_parens_body(operand).is_some()) {
            return operands.iter().all(|operand| style_in_parens_is_known(operand));
        }
    }
    style_feature_is_known(query)
}

/// The inside of a `( … )` group that spans all of `source`.
fn style_parens_body(source: &str) -> Option<&str> {
    let source = source.trim();
    if !source.starts_with('(') {
        return None;
    }
    syntax::function_body(source, 1).and_then(|(body, end)| (end == source.len()).then_some(body))
}

/// `<style-in-parens> = ( <style-query> ) | ( <style-feature> ) | <general-enclosed>`.
fn style_in_parens_is_known(source: &str) -> bool {
    style_parens_body(source).is_some_and(style_query_is_known)
}

/// `<style-feature> = <style-feature-plain> | <style-feature-boolean> | <style-range>`.
fn style_feature_is_known(feature: &str) -> bool {
    if let Some(colon) = syntax::top_level_colon(feature) {
        return syntax::keyword_token(&feature[..colon]).is_some()
            && syntax::is_declaration_value(&feature[colon + 1..], true);
    }
    let Some(range) = split_range_comparisons(feature) else {
        return syntax::keyword_token(feature).is_some();
    };
    let operators = range.operators();
    let operands = range.operands();
    let same_direction = operators.len() == 1 && matches!(operators[0], "<" | "<=" | ">" | ">=" | "=")
        || operators.iter().all(|operator| matches!(*operator, "<" | "<="))
        || operators.iter().all(|operator| matches!(*operator, ">" | ">="));
    range.valid && same_direction
        && operands.iter().all(|operand| !operand.trim().is_empty() && syntax::is_declaration_value(operand, false))
}

fn evaluate_style_query(
    query: &str,
    style: &crate::types::ComputedStyle,
    context: Option<StyleRangeContext>,
) -> Option<bool> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if query
        .as_bytes()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"not "))
    {
        return evaluate_style_query(&query[4..], style, context).map(|value| !value);
    }
    for (keyword, all) in [("and", true), ("or", false)] {
        if let Some((start, end)) = find_keyword_outside_parens(query, keyword) {
            let left = query[..start].trim();
            let right = query[end..].trim();
            if left.starts_with('(') && right.starts_with('(') {
                return evaluate_style_query(left, style, context)
                    .zip(evaluate_style_query(right, style, context))
                    .map(|(left, right)| if all { left && right } else { left || right });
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
) -> Option<bool> {
    if let Some(matches) = evaluate_style_range(body, style, context) {
        return Some(matches);
    }
    let Some((property, value)) = body.split_once(':') else {
        let property = syntax::keyword_token(body)?;
        return if property.starts_with("--") {
            registered_style_query(property.as_ref(), None, style, context)
                .or_else(|| Some(style.custom_props.contains_key(property.as_ref())))
        } else {
            let context = context?;
            style_boolean::feature_is_noninitial(property.as_ref(), style,
                crate::dom::computed_style::ComputedPropertyContext {
                    font_px:context.font_px, root_font_px:context.root_font_px,
                    viewport_w:context.viewport_width, viewport_h:context.viewport_height,
                    base_url:None,
                })
        };
    };
    let property = property.trim();
    let value = value.trim();
    // `!important` belongs to the declaration syntax, not the value (WPT
    // `custom-property-style-queries`: `style(--foo: bar !important)`).
    let value = value.len().checked_sub("!important".len())
        .filter(|&at| value.is_char_boundary(at) && value[at..].eq_ignore_ascii_case("!important"))
        .map_or(value, |at| value[..at].trim_end());
    // `attr()`/`if()` in the value read the query container
    // (`ContainerQueryMatches::matches` installs its attributes); a value
    // invalid at computed-value time is the guaranteed-invalid value.
    let Some(value) = arbitrary_substitution::substitute_query_value(value, &style.custom_props) else {
        return Some(property.starts_with("--") && !style.custom_props.contains_key(property));
    };
    let value = value.trim();
    if property.starts_with("--") && registered_style_query(property, None, style, context).is_none() {
        // An unregistered custom property's initial value is the
        // guaranteed-invalid value: `initial`, and a value whose `var()`
        // cannot be substituted, match exactly when it is not set.
        let unset = !style.custom_props.contains_key(property);
        if syntax::keyword_eq(value, "initial") { return Some(unset); }
        // `inherit` and `unset` (custom properties inherit) name the
        // container's parent's value, which the container's own value
        // equals unless it declares another one (WPT
        // `custom-property-style-queries`).
        if syntax::keyword_eq(value, "inherit") || syntax::keyword_eq(value, "unset") {
            let parent = style_query_scope().and_then(|scope| scope.parent)
                .and_then(|parent| parent.custom_props.get(property).map(|value| value.trim().to_string()));
            let actual = style.custom_props.get(property).map(|value| value.trim().to_string());
            return Some(actual == parent);
        }
        if apply::contains_var_function(value)
            && apply::contains_var_function(&crate::css::resolve_var_references(value, &style.custom_props))
        {
            return Some(unset);
        }
    }
    let resolved = if property.starts_with("--") {
        crate::css::resolve_var_references(value, &style.custom_props)
    } else {
        apply::resolve_var_references_decoding_escapes(value, &style.custom_props)
    };
    let value = resolved.trim();
    if property.starts_with("--") {
        if let Some(matches) = registered_style_query(property, Some(value), style, context) {
            return Some(matches);
        }
        return Some(style
            .custom_props
            .get(property)
            .is_some_and(|actual| actual.trim() == value));
    }
    if let Some(context) = context {
        return computed_style_declaration_matches(property, value, style, context);
    }
    Some(match property.to_ascii_lowercase().as_str() {
        "color" => crate::css::parse_color(value).is_some_and(|c| c == style.text.color),
        "background-color" => {
            crate::css::parse_color(value).is_some_and(|c| c == style.background.background_color)
        }
        "display" => display_value::parse_display_value(value).is_some_and(|value|
            value.display == style.box_.display && value.list_item == style.box_.list_item
                && value.block_ruby == style.box_.block_ruby
                && value.grid_lanes == style.box_.grid_lanes
                && value.ruby_part == style.box_.ruby_part
                && value.layout_name == style.rare.as_deref().map_or(0, |rare| rare.layout_name)),
        "font-weight" => {
            let wanted = match value.to_ascii_lowercase().as_str() {
                "normal" => Some(400),
                "bold" => Some(700),
                _ => value.parse::<u16>().ok(),
            };
            wanted.is_some_and(|wanted| style.font.font_weight.value() == wanted)
        }
        _ => return None,
    })
}

fn computed_style_declaration_matches(
    property: &str,
    value: &str,
    style: &crate::types::ComputedStyle,
    context: StyleRangeContext,
) -> Option<bool> {
    use crate::dom::computed_style::{ComputedPropertyContext, computed_property_value};
    use properties::PropertyId;
    let property = syntax::keyword_token(property)?;
    let id = properties::resolve(&property.to_ascii_lowercase());
    // These shared shorthand validators do not yet reject conflicting
    // components. Font additionally has incomplete reset metadata.
    if matches!(id, PropertyId::Unknown | PropertyId::Font
        | PropertyId::PlaceItems | PropertyId::PlaceSelf | PropertyId::PlaceContent
        | PropertyId::TextEmphasis | PropertyId::AlignItems | PropertyId::AlignSelf
        | PropertyId::AlignContent | PropertyId::JustifyItems | PropertyId::JustifySelf
        | PropertyId::JustifyContent)
    {
        return None;
    }
    let value = apply::resolve_var_references_for_color_scheme(value, &style.custom_props, &style.text.color_scheme);
    let value = value.trim();
    if id == PropertyId::FontSize && syntax::keyword_token(value)
        .is_some_and(|keyword| keyword.eq_ignore_ascii_case("larger") || keyword.eq_ignore_ascii_case("smaller"))
    {
        return None;
    }
    // Fractional weights are valid CSS, but ComputedStyle stores u16 and loses
    // their precision. Do not falsely equate them with the rounded weight.
    if id == PropertyId::FontWeight && calc::parse_css_number(value).is_some_and(|number| number.fract() != 0.0) {
        return None;
    }
    if syntax::find_image_reference(value).is_some()
        || !style_length_units_supported(value,
            // `lh` in these refers to the parent's line height, not the container's.
            context.line_height_px.is_some() && !matches!(id, PropertyId::FontSize | PropertyId::LineHeight),
            context.root_line_height_px.is_some(), false)
    {
        // URL-bearing declarations need the query stylesheet's base URL.
        return None;
    }
    match rule::css_wide_keyword(value) {
        Some("inherit" | "revert" | "revert-layer" | "revert-rule") => return None,
        Some("unset") if properties::is_inherited(id) => return None,
        Some("initial" | "unset") => {},
        _ if !supports::declaration_value(id, value) => return None,
        _ => {},
    }
    // Bind dimension tokens before typed parsing so logical and physical forms
    // share canonical math and parsed-value caches. Percentages stay symbolic;
    // quoted/custom-property tokens are not rewritten by this syntax helper.
    let bound_value = syntax::rewrite_dimension_units(value, |unit|
        crate::types::LogicalViewportUnit::from_css_str(unit)
            .map(|unit| unit.physical_unit(context.viewport_axes)));
    let value = bound_value.as_ref();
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
    ) -> Option<bool> {
        let longhands = property_defs::get(id).longhands;
        if longhands.is_empty() {
            let name = property_defs::get(id).name;
            // The container's stored lengths carry its zoom; `wanted` was
            // computed from the query in unzoomed pixels (`css::zoom`).
            let actual = zoom::unzoom_serialized(name, computed_property_value(actual, name, context)?,
                zoom::effective(actual));
            computed_property_value(wanted, name, context).map(|wanted| actual == wanted)
        } else {
            let mut matches = true;
            for &longhand in longhands {
                matches &= longhands_match(longhand, actual, wanted, context)?;
            }
            Some(matches)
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
            | crate::types::CssLength::Vmax(_) | crate::types::CssLength::LogicalViewport(_, _)
            | crate::types::CssLength::Calc(_)
            | crate::types::CssLength::CalcExpr(_) | crate::types::CssLength::Min(_)
            | crate::types::CssLength::Max(_) | crate::types::CssLength::Clamp(_)
            | crate::types::CssLength::FontRelative(_, crate::types::FontRelativeUnit::Lh)
            | crate::types::CssLength::FontRelative(_, crate::types::FontRelativeUnit::Rlh)
            | crate::types::CssLength::Zero)
        && !length.has_percentage()
    {
        let px = context.resolve(length);
        if !px.is_finite() { return None; }
        *length = crate::types::CssLength::Px(px);
    }
    apply_css_value(&mut wanted, id, &parsed);
    finalize_current_color(&mut wanted);
    finalize_logical(&mut wanted);
    finalize_overflow_axes(&mut wanted);
    let resolve_length = |length: &crate::types::CssLength| context.resolve(length);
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
        arbitrary_substitution::substitute_query_value(raw, &style.custom_props)?.into_owned()
    };
    let resolved = crate::css::resolve_var_references(&resolved, &style.custom_props);
    // css-env-1 §3: `env()` substitutes like `var()` (WPT query-evaluation-style
    // `style(0px <= env(safe-area-inset-top))`).
    let resolved = if apply::contains_env_function(&resolved) {
        value_parse::resolve_environment_functions(&resolved)?
    } else { resolved };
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
    // Measured font units still need actual metrics. Logical viewport units
    // use the query container's axes, not the queried descendant's axes.
    if !style_length_units_supported(value, context.line_height_px.is_some() || context.measured.is_some(),
        context.root_line_height_px.is_some() || context.measured.is_some_and(|metrics| metrics.root_line_height.is_some()),
        context.measured.is_some()) {
        return None;
    }
    let length = calc::parse_math_length_without_percentage(value)?;
    // A style range must stay a length, not a length-percentage. Query units
    // also need ancestor axis selection, which this context does not provide.
    if container::length_has_container_units(&length) {
        return None;
    }
    Some(context.resolve(&length))
}

/// Units a style query can resolve. Measured font units need layout's
/// measurement (`measured`); without it `lh` only resolves when the
/// container's line height is a computed length or number, and `rlh` when a
/// cascade supplies the root's line height.
fn style_length_units_supported(value: &str, lh: bool, rlh: bool, measured: bool) -> bool {
    !syntax::numeric_components(value).iter().any(|token| {
        let unit = token.unit.to_ascii_lowercase();
        (!measured && matches!(unit.as_str(), "ex" | "ch" | "ic" | "cap" | "rex" | "rch" | "ric" | "rcap"))
            || matches!(unit.as_str(), "cqw" | "cqh" | "cqi" | "cqb" | "cqmin" | "cqmax")
            || (!lh && unit == "lh")
            || (!rlh && unit == "rlh")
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
pub(crate) mod animated_custom;
pub(crate) mod atoms;
pub(crate) mod box_alignment;
pub mod apply;
pub(crate) mod arbitrary_substitution;
pub mod calc;
pub(crate) mod caret;
pub(crate) mod scroll_state;
mod container_text;
pub(crate) mod pseudo_on_demand;
pub mod cascade;
pub mod cascade_incremental;
pub mod cascade_parallel;
pub(crate) mod cascade_preparation;
pub mod color_spaces;
pub mod color_interpolation;
pub(crate) mod color_layers;
pub mod container;
pub mod font;
pub(crate) mod font_adjust;
pub mod font_face;
pub mod font_feature_values;
pub mod font_palette;
pub mod forced_colors;
pub mod cssom_rules;
pub(crate) mod anchor;
mod gradient_hints;
pub(crate) mod svg_stroke;
pub(crate) mod fill_stroke;
pub(crate) mod corner_shape;
pub(crate) mod border_shape;
pub(crate) mod table_spacing;
pub(crate) mod html_text_paint;
pub(crate) mod paint_order;
pub(crate) mod svg_props;
pub(crate) mod zoom;
pub use fill_stroke::PreparedPaint;
pub(crate) mod text_stroke;
pub mod grid_parse;
pub mod inherit;
pub mod keyframes;
pub(crate) mod case_mapping;
pub(crate) mod language;
pub mod matching;
pub mod media_query;
mod overflow_clip;
pub mod page;
pub mod parser;
pub mod properties;
pub mod property_defs;
pub(crate) mod decoration_thickness;
pub(crate) mod display_value;
pub(crate) mod text_spacing;
pub(crate) mod text_box;
pub(crate) mod rhythm;
mod quote_locale;
mod content_value;
pub(crate) mod details_slot;
pub(crate) use content_value::{content_image_value_for_style, content_value_for_source};
pub mod rule;
pub mod selector;
pub(crate) mod shadow;
pub(crate) mod shadow_parts;
pub(crate) mod quirks;
pub(crate) mod root_writing;

/// The decoded value of a CSS string token spanning all of `token`.
pub(crate) fn content_string_token(token: &str) -> Option<String> {
    let (value, end) = syntax::string_token(token)?;
    (end == token.len()).then(|| value.into_owned())
}
pub use shadow::ShadowValue;
pub(crate) mod shape;
pub(crate) mod clip_path_value;
pub(crate) mod gradient_specified;
pub(crate) mod paint_function;
pub(crate) mod layout_function;
pub(crate) mod typed_om;
pub mod stylesheet;
mod supports;
pub(crate) mod scroll_spacing;
pub(crate) mod syntax;
pub(crate) mod tree_scope;
pub(crate) use syntax::{CssInputFilter, RuleBoundaryEvent, RuleBoundaryScanner, numeric_components};
pub mod transform_parse;
pub mod ua_sheet;
pub mod value_parse;
pub(crate) mod view_transition;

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
pub use forced_colors::{forced_colors, set_forced_colors};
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

    /// css-values-4 §6.1.1 with css-conditional-5 §6: `lh` in a style query
    /// resolves against the container's computed line height. `rlh` and a
    /// `normal` line height (measured font metrics) stay unknown here, and
    /// `lh` in `font-size`/`line-height` (the parent's line height) too.
    #[test]
    fn container_style_queries_resolve_lh_against_the_container_line_height() {
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(20.0);
        apply_property(&mut style, "padding-left", "40px");
        apply_property(&mut style, "line-height", "20px");
        assert!(matches(&style, "style(padding-left: 2lh)"));
        assert!(matches(&style, "style(padding-left: 2LH)"));
        assert!(!matches(&style, "style(padding-left: 1lh)"));
        assert!(matches(&style, "style(padding-left: calc(1lh + 20px))"));
        assert!(!matches(&style, "style(padding-left: 2rlh)"));
        assert!(!matches(&style, "style(line-height: 1lh)"));
        // A number line height scales with the container's font size.
        style.font.line_height = CssLength::Em(1.5);
        assert!(matches(&style, "style(padding-left: calc(1lh + 10px))"));
        style.font.line_height = CssLength::Auto;
        assert!(!matches(&style, "style(padding-left: 2lh)"));
    }

    /// `rlh` in a style query resolves against the root's computed line
    /// height that the cascade publishes (`Stylesheet::root_line_height`).
    #[test]
    fn container_style_queries_resolve_rlh_against_the_cascade_root_line_height() {
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(20.0);
        apply_property(&mut style, "padding-left", "50px");
        let root = Some(LineHeightBasis { per_em: 0.0, px: 25.0 });
        with_style_query_root_line_height(root, || {
            assert!(matches(&style, "style(padding-left: 2rlh)"));
            assert!(!matches(&style, "style(padding-left: 1rlh)"));
            assert!(matches(&style, "style(padding-left: calc(1rlh + 25px))"));
        });
        // A number root line height scales with the root font size (20px here).
        with_style_query_root_line_height(Some(LineHeightBasis { per_em: 1.25, px: 0.0 }), || {
            assert!(matches(&style, "style(padding-left: 2rlh)"));
        });
        assert!(!matches(&style, "style(padding-left: 2rlh)"), "unknown outside a cascade");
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
            assert_eq!(style.layout.column_count, Some(3), "{property}: {value}");
            assert_eq!(style.layout.column_width, CssLength::Px(40.0), "{property}: {value}");
        }
        apply_property(&mut style, "columns", "2");
        assert_eq!(style.layout.column_count, Some(2));
        assert_eq!(style.layout.column_width, CssLength::Auto);
        apply_property(&mut style, "columns", "2rem");
        assert_eq!(style.layout.column_count, None);
        assert_eq!(style.layout.column_width, CssLength::Rem(2.0));
        apply_property(&mut style, "columns", "auto auto");
        assert_eq!(style.layout.column_count, None);
        assert_eq!(style.layout.column_width, CssLength::Auto);
        apply_property(&mut style, "columns", "0");
        assert_eq!(style.layout.column_count, None);
        assert_eq!(style.layout.column_width, CssLength::Zero);
        apply_property(&mut style, "columns", "calc(-3)");
        assert_eq!(style.layout.column_count, Some(1));
        assert_eq!(style.layout.column_width, CssLength::Auto);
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
            assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.text.color, expected, "{id}");
        }
        let panel = doc.get_element_by_id("panel").unwrap();
        assert_eq!(doc.computed_style_property_current(panel, "column-width"), "40px");
        assert_eq!(doc.computed_style_property_current(panel, "column-count"), "3");
        let zero = doc.get_element_by_id("zero").unwrap();
        assert_eq!(doc.computed_style_property_current(zero, "column-width"), "0px");
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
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
        style.font.font_size = CssLength::Px(24.0);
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
            "style(border: calc(1px + 1px) solid rgb(255, 0, 0))",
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
            "style(border: calc(1px + 1px) solid currentColor)",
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
                    margin: 24px 40px; padding: 10%; border: 2px solid currentColor;
                    --spacing: 1em 2rem; }
                .other { margin-bottom: 25px; }
                .target { font-size: 7px; color: red; background: red; }
                @container style((margin: var(--spacing)) and (padding: 10%)) {
                    .target { color: green; }
                }
                @container style(border: 2px solid currentColor) {
                    .target { background: green; }
                }
                @container style(border: 2px solid blue) {
                    .target { background: blue; }
                }
                @container style(padding: 0px) { .target { color: blue; } }
            </style>
            <div class=outer><div id=target class=target>x</div></div>
            <div class="outer other"><div id=other class=target>x</div></div>"#, 800.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let other = crate::dom::query_selector(&doc.root, "#other").unwrap();
        assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.background.background_color, Color::rgb(0, 128, 0));
        assert_eq!(other.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(other.style.background.background_color, Color::rgb(0, 128, 0));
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
        assert_eq!(crate::dom::query_selector(&doc.root, "#target").unwrap().style.text.color,
            Color::rgb(255, 0, 0));
    }
}
