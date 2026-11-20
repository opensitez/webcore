//! Typed CSS calculations. Relative units remain unresolved until layout.
use super::*;
use crate::types::*;

// length, angle, time, frequency, resolution, percentage exponents.
type Dimension = [i8; 6];
const NUMBER: Dimension = [0; 6];
const LENGTH: Dimension = [1, 0, 0, 0, 0, 0];
const ANGLE: Dimension = [0, 1, 0, 0, 0, 0];
const MAX_CALC_DEPTH: usize = 128;

fn matches_numeric_type(dimension: Dimension) -> bool {
    dimension == NUMBER
        || dimension.iter().filter(|&&exponent| exponent != 0).copied().eq([1])
}

fn lowercase_name(value: std::borrow::Cow<'_, str>) -> std::borrow::Cow<'_, str> {
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(value.to_ascii_lowercase())
    } else {
        value
    }
}

#[cfg(test)]
#[test]
fn lowercase_math_names_reuse_borrowed_and_decoded_storage() {
    use std::borrow::Cow;
    assert!(matches!(
        lowercase_name(Cow::Borrowed("calc")),
        Cow::Borrowed("calc")
    ));
    let decoded = "round".to_owned();
    let pointer = decoded.as_ptr();
    let normalized = lowercase_name(Cow::Owned(decoded));
    assert_eq!(normalized.as_ptr(), pointer);
    assert_eq!(lowercase_name(Cow::Borrowed("CaLC")), "calc");
}

pub(crate) fn serialize_math_literal(value: f32, unit: &str) -> String {
    let keyword = if value.is_nan() {
        Some("NaN")
    } else if value == f32::INFINITY {
        Some("infinity")
    } else if value == f32::NEG_INFINITY {
        Some("-infinity")
    } else {
        None
    };
    match keyword {
        Some(keyword) if unit.is_empty() => keyword.into(),
        Some(keyword) => format!("calc({keyword} * 1{unit})"),
        None => format!("{value}{unit}"),
    }
}

/// Compute absolute length components in place, retaining percentage-dependent
/// operations for the property's eventual used-value basis. Query-container
/// and measured font units retain their used-value context instead of freezing
/// fontless fallback metrics. Image presentation resolves its own viewport here.
pub(crate) fn compute_length_percentage(
    value: &mut CssLength,
    resolve: &impl Fn(&CssLength) -> f32,
) {
    compute_length_percentage_in(value, resolve, ComputedViewport::Resolved);
}

/// Bind computed lengths to the originating box's axes before inheritance.
/// Bit 2 is a cached source hint, so viewport-free styles avoid the field walk.
pub(crate) fn bind_computed_viewport_axes(style: &mut ComputedStyle) {
    if style.rare().viewport_style_axes & 4 == 0 { return; }
    let axes = ViewportAxes::from(style.text.writing_mode);
    super::fill_stroke::bind_viewport_axes(style, axes);
    fn bind_source(source: &mut String, axes: ViewportAxes) {
        if let std::borrow::Cow::Owned(bound) = super::syntax::rewrite_dimension_units(source,
            |unit| LogicalViewportUnit::from_css_str(unit).map(|unit| unit.physical_unit(axes))) {
            *source = bound;
        }
    }
    bind_source(&mut style.border.border_image_width, axes);
    bind_source(&mut style.border.border_image_outset, axes);
    if style.effects.css_transform.bind_viewport_axes(axes) {
        style.effects.transform = style.effects.css_transform.computed_source();
    }
    style.effects.css_translate.bind_viewport_axes(axes);
    style.effects.css_rotate.bind_viewport_axes(axes);
    style.effects.css_scale.bind_viewport_axes(axes);
    style.box_.width.bind_viewport_axes(axes);
    style.box_.height.bind_viewport_axes(axes);
    style.box_.min_width.bind_viewport_axes(axes);
    style.box_.max_width.bind_viewport_axes(axes);
    style.box_.min_height.bind_viewport_axes(axes);
    style.box_.max_height.bind_viewport_axes(axes);
    style.spacing.margin_top.bind_viewport_axes(axes);
    style.spacing.margin_right.bind_viewport_axes(axes);
    style.spacing.margin_bottom.bind_viewport_axes(axes);
    style.spacing.margin_left.bind_viewport_axes(axes);
    style.spacing.padding_top.bind_viewport_axes(axes);
    style.spacing.padding_right.bind_viewport_axes(axes);
    style.spacing.padding_bottom.bind_viewport_axes(axes);
    style.spacing.padding_left.bind_viewport_axes(axes);
    style.border.border_top_width.bind_viewport_axes(axes);
    style.border.border_right_width.bind_viewport_axes(axes);
    style.border.border_bottom_width.bind_viewport_axes(axes);
    style.border.border_left_width.bind_viewport_axes(axes);
    style.border.border_radius.bind_viewport_axes(axes);
    style.box_.top.bind_viewport_axes(axes);
    style.box_.right.bind_viewport_axes(axes);
    style.box_.bottom.bind_viewport_axes(axes);
    style.box_.left.bind_viewport_axes(axes);
    style.font.font_size.bind_viewport_axes(axes);
    style.font.line_height.bind_viewport_axes(axes);
    style.font.letter_spacing.bind_viewport_axes(axes);
    style.font.word_spacing.bind_viewport_axes(axes);
    style.text.text_indent.bind_viewport_axes(axes);
    style.layout.flex_basis.bind_viewport_axes(axes);
    style.layout.gap.bind_viewport_axes(axes);
    style.layout.row_gap.bind_viewport_axes(axes);
    style.layout.column_gap.bind_viewport_axes(axes);
    style.background.gradient_radial_radius_x.bind_viewport_axes(axes);
    style.background.gradient_radial_radius_y.bind_viewport_axes(axes);
    style.background.gradient_radial_position_x.bind_viewport_axes(axes);
    style.background.gradient_radial_position_y.bind_viewport_axes(axes);
    style.background.background_size_w.bind_viewport_axes(axes);
    style.background.background_size_h.bind_viewport_axes(axes);
    style.background.background_position_x.bind_viewport_axes(axes);
    style.background.background_position_y.bind_viewport_axes(axes);
    style.border.outline_width.bind_viewport_axes(axes);
    style.border.outline_offset.bind_viewport_axes(axes);
    style.border_spacing_h.bind_viewport_axes(axes);
    style.border_spacing_v.bind_viewport_axes(axes);
    style.cell_padding.bind_viewport_axes(axes);
    style.border.border_top_left_radius.bind_viewport_axes(axes);
    style.border.border_top_right_radius.bind_viewport_axes(axes);
    style.border.border_bottom_left_radius.bind_viewport_axes(axes);
    style.border.border_bottom_right_radius.bind_viewport_axes(axes);
    style.border.border_top_left_radius_y.bind_viewport_axes(axes);
    style.border.border_top_right_radius_y.bind_viewport_axes(axes);
    style.border.border_bottom_right_radius_y.bind_viewport_axes(axes);
    style.border.border_bottom_left_radius_y.bind_viewport_axes(axes);
    style.box_.object_position_x.bind_viewport_axes(axes);
    style.box_.object_position_y.bind_viewport_axes(axes);
    style.box_.text_decoration_thickness.bind_viewport_axes(axes);
    style.box_.contain_intrinsic_width.bind_viewport_axes(axes);
    style.box_.contain_intrinsic_height.bind_viewport_axes(axes);
    style.scroll_padding_top.bind_viewport_axes(axes);
    style.scroll_padding_right.bind_viewport_axes(axes);
    style.scroll_padding_bottom.bind_viewport_axes(axes);
    style.scroll_padding_left.bind_viewport_axes(axes);
    style.scroll_margin_top.bind_viewport_axes(axes);
    style.scroll_margin_right.bind_viewport_axes(axes);
    style.scroll_margin_bottom.bind_viewport_axes(axes);
    style.scroll_margin_left.bind_viewport_axes(axes);
    style.shape_margin.bind_viewport_axes(axes);
    style.layout.column_width.bind_viewport_axes(axes);
    style.layout.column_height.bind_viewport_axes(axes);
    style.layout.column_rule_width.bind_viewport_axes(axes);
    style.layout.row_rule_width.bind_viewport_axes(axes);
    style.text.text_underline_offset.bind_viewport_axes(axes);
    fn stops(values: &mut [GradientStop], axes: ViewportAxes) {
        for stop in values {
            if let Some(GradientStopPosition::LengthPercentage(value)) = &mut stop.authored_position {
                value.bind_viewport_axes(axes);
            }
        }
    }
    fn layer(value: &mut BackgroundLayer, axes: ViewportAxes) {
        for length in [&mut value.gradient_radial_radius_x, &mut value.gradient_radial_radius_y,
            &mut value.gradient_radial_position_x, &mut value.gradient_radial_position_y,
            &mut value.position_x, &mut value.position_y, &mut value.size_w, &mut value.size_h] {
            length.bind_viewport_axes(axes);
        }
        stops(&mut value.gradient_stops, axes);
    }
    fn tracks(values: &mut [GridTrackSize], axes: ViewportAxes) {
        for track in values {
            for value in [&mut track.calc_length, &mut track.min_calc_length, &mut track.max_calc_length]
                .into_iter().flatten() { value.bind_viewport_axes(axes); }
        }
    }
    tracks(std::slice::from_mut(&mut style.layout.grid_auto_columns), axes);
    tracks(std::slice::from_mut(&mut style.layout.grid_auto_rows), axes);
    if matches!(style.text.tab_size, TabSize::Length(_))
        && let TabSize::Length(value) = &mut style.text.tab_size { value.bind_viewport_axes(axes); }
    let rare = style.rare_mut();
    rare.text_stroke_width.bind_viewport_axes(axes);
    bind_source(&mut rare.mask_position, axes);
    bind_source(&mut rare.mask_size, axes);
    for value in [&mut rare.svg_stroke_width, &mut rare.svg_stroke_dashoffset].into_iter().flatten() {
        value.bind_viewport_axes(axes);
    }
    if let Some(values) = &mut rare.svg_stroke_dasharray {
        for value in std::sync::Arc::make_mut(values) { value.bind_viewport_axes(axes); }
    }
    if let Some((x, y)) = &mut rare.clip_path_inset_round {
        for value in x.iter_mut().chain(y.iter_mut()) { value.bind_viewport_axes(axes); }
    }
    if let Some(value) = &mut rare.transform_origin {
        let value = std::sync::Arc::make_mut(value);
        value.x.bind_viewport_axes(axes); value.y.bind_viewport_axes(axes); value.z.bind_viewport_axes(axes);
    }
    if let Some(values) = &mut rare.perspective_origin {
        for value in std::sync::Arc::make_mut(values) { value.bind_viewport_axes(axes); }
    }
    stops(&mut rare.gradient_stops, axes);
    for value in &mut rare.additional_background_layers { layer(value, axes); }
    for value in [&mut rare.mask_gradient, &mut rare.border_image_gradient].into_iter().flatten() {
        if let Some(image) = std::sync::Arc::make_mut(value).gradient_mut() { layer(image, axes); }
    }
    for value in &mut rare.additional_mask_images {
        if let Some(image) = value.gradient.as_mut().and_then(|value| std::sync::Arc::make_mut(value).gradient_mut()) {
            layer(image, axes);
        }
    }
    for values in [&mut rare.grid_auto_columns_tail, &mut rare.grid_auto_rows_tail,
        &mut rare.grid_template_columns, &mut rare.grid_template_rows, &mut rare.auto_repeat_columns,
        &mut rare.auto_repeat_rows] {
        tracks(values, axes);
    }
}

/// HTML text paint retains viewport factors across geometry-only resizes, while
/// inherited font factors still become computed lengths in the parent's context.
pub(crate) fn compute_length_percentage_live_viewport(value: &mut CssLength,
    resolve: &impl Fn(&CssLength) -> f32,
) {
    compute_length_percentage_in(value, resolve, ComputedViewport::Live);
}

/// Only use with the declaring owner's measured font and container context.
pub(crate) fn compute_owner_length_percentage(value: &mut CssLength,
    resolve: &impl Fn(&CssLength) -> f32,
) {
    compute_length_percentage_in(value, resolve, ComputedViewport::OwnerResolved);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComputedViewport { Resolved, Live, OwnerResolved }

fn compute_length_percentage_in(value: &mut CssLength, resolve: &impl Fn(&CssLength) -> f32,
    viewport: ComputedViewport,
) {
    let percentages = value.has_percentage();
    let deferred = percentages || super::length_needs_container_context(value)
        || value.has_font_relative() || viewport == ComputedViewport::Live && length_needs_viewport_context(value);
    match value {
        CssLength::Auto | CssLength::None | CssLength::Content | CssLength::MinContent
        | CssLength::MaxContent | CssLength::FitContent | CssLength::Stretch
        | CssLength::Px(_) | CssLength::Zero | CssLength::Percent(_) => {},
        CssLength::FontRelative(_, _) if viewport != ComputedViewport::OwnerResolved => {},
        CssLength::Vw(_) | CssLength::Vh(_) | CssLength::Vmin(_) | CssLength::Vmax(_) | CssLength::LogicalViewport(_, _)
            if viewport == ComputedViewport::Live => {},
        CssLength::Cqw(_) | CssLength::Cqh(_) | CssLength::Cqi(_) | CssLength::Cqb(_)
        | CssLength::Cqmin(_) | CssLength::Cqmax(_) if viewport != ComputedViewport::OwnerResolved => {},
        CssLength::Calc(terms) if percentages || viewport == ComputedViewport::Live &&
            (terms[4] != 0.0 || terms[5] != 0.0 || terms[4].is_sign_negative() || terms[5].is_sign_negative()) => {
            // Computed linear values can cross several inheritance/finalization
            // boundaries. Do not resolve their absolute component again.
            let end = if viewport == ComputedViewport::Live { 4 } else { 6 };
            if terms[2..end].iter().all(|term| *term == 0.0 && !term.is_sign_negative()) {
                return;
            }
            let percent = std::mem::replace(&mut terms[0], 0.0);
            let vw = if viewport == ComputedViewport::Live { std::mem::replace(&mut terms[4], 0.0) } else { 0.0 };
            let vh = if viewport == ComputedViewport::Live { std::mem::replace(&mut terms[5], 0.0) } else { 0.0 };
            let absolute = resolve(value);
            if let CssLength::Calc(terms) = value {
                **terms = [percent, absolute, 0.0, 0.0, vw, vh];
            }
        },
        CssLength::CalcExpr(node) if deferred => compute_calculation_lengths(node, resolve, viewport),
        CssLength::Min(args) | CssLength::Max(args) if deferred => {
            for arg in args.iter_mut() { compute_length_percentage_in(arg, resolve, viewport); }
        },
        CssLength::Clamp(args) if deferred => {
            for arg in args.iter_mut() { compute_length_percentage_in(arg, resolve, viewport); }
        },
        CssLength::FitContentArg(arg) => compute_length_percentage_in(arg, resolve, viewport),
        CssLength::CalcSize(size) => compute_calc_size_lengths(size, resolve, viewport),
        _ => *value = CssLength::Px(resolve(value)),
    }
}

/// The canonical calculation and the written form alike: the computed value
/// serializes as written with absolute lengths (Chrome 155:
/// `calc-size(30px, 25em)` computes to `calc-size(30px, 400px)`).
fn compute_calc_size_lengths(size: &mut crate::types::CalcSize, resolve: &impl Fn(&CssLength) -> f32,
    viewport: ComputedViewport) {
    compute_calculation_lengths(&mut size.calculation, resolve, viewport);
    if let Some(written) = size.specified.as_mut() {
        compute_calculation_lengths(&mut written.calculation, resolve, viewport);
        match &mut written.basis {
            crate::types::CalcSizeSpecifiedBasis::Length(sum) => compute_calculation_lengths(sum, resolve, viewport),
            crate::types::CalcSizeSpecifiedBasis::Nested(inner) => compute_calc_size_lengths(inner, resolve, viewport),
        }
    }
}

pub(crate) fn length_needs_viewport_context(value: &CssLength) -> bool {
    fn calculation(node: &CalcNode) -> bool {
        match node {
            CalcNode::Value(value) => length_needs_viewport_context(value),
            CalcNode::Scalar(_, _) => false,
            CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
            | CalcNode::Quotient(a, b) => calculation(a) || calculation(b),
            CalcNode::Mul(value, _) | CalcNode::Div(value, _) => calculation(value),
            CalcNode::Function(_, values) => values.iter().any(calculation),
        }
    }
    match value {
        CssLength::Vw(_) | CssLength::Vh(_) | CssLength::Vmin(_) | CssLength::Vmax(_) | CssLength::LogicalViewport(_, _) => true,
        CssLength::Calc(values) => values[4] != 0.0 || values[5] != 0.0
            || values[4].is_sign_negative() || values[5].is_sign_negative(),
        CssLength::CalcExpr(node) => calculation(node),
        CssLength::Min(values) | CssLength::Max(values) => values.iter().any(length_needs_viewport_context),
        CssLength::Clamp(values) => values.iter().any(length_needs_viewport_context),
        CssLength::FitContentArg(value) => length_needs_viewport_context(value),
        CssLength::CalcSize(value) => calculation(&value.calculation),
        _ => false,
    }
}

fn compute_calculation_lengths(node: &mut CalcNode, resolve: &impl Fn(&CssLength) -> f32, viewport: ComputedViewport) {
    match node {
        CalcNode::Value(value) => compute_length_percentage_in(value, resolve, viewport),
        CalcNode::Scalar(_, _) => {},
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => {
            compute_calculation_lengths(a, resolve, viewport);
            compute_calculation_lengths(b, resolve, viewport);
        },
        CalcNode::Mul(a, _) | CalcNode::Div(a, _) => compute_calculation_lengths(a, resolve, viewport),
        CalcNode::Function(_, args) => {
            for arg in args { compute_calculation_lengths(arg, resolve, viewport); }
        },
    }
}

#[cfg(test)]
#[test]
fn computed_lengths_retain_viewport_bases_but_freeze_inherited_font_components() {
    for (source, first, resized) in [
        ("calc(2em + 1vw)", 50.0, 48.0),
        ("calc(25% + 2em + 1vw)", 100.0, 123.0),
        ("min(calc(2em + 1vw), 100px)", 50.0, 48.0),
        ("clamp(1vh, calc(2em + 1vmax), 100px)", 50.0, 48.0),
    ] {
        let mut value = super::parse_length(source);
        compute_length_percentage_live_viewport(&mut value, &|length| length.resolve_vp(20.0, 0.0, 10.0, 1000.0, 600.0));
        assert!(length_needs_viewport_context(&value), "{source}");
        assert!((value.resolve_vp(20.0, 200.0, 10.0, 1000.0, 600.0) - first).abs() < 0.001, "{source}");
        assert!((value.resolve_vp(100.0, 300.0, 100.0, 800.0, 400.0) - resized).abs() < 0.001, "{source}");
    }
}

#[cfg(test)]
#[test]
fn computed_lengths_preserve_measured_font_units_without_freezing_fallbacks() {
    let fonts = crate::types::FontRelativeMetrics {
        current: crate::types::FontRelativeRatios { ch: Some(0.7), ..Default::default() },
        root: crate::types::FontRelativeRatios { ch: Some(0.6), ..Default::default() },
        ..Default::default()
    };
    for (source, expected) in [
        (".25rch", 3.0),
        ("calc(1ch + 10vw)", 101.0),
        ("min(2ch, 50px)", 42.0),
        ("clamp(1px, calc(1ch + 1rch), 100px)", 33.0),
    ] {
        let mut value = super::parse_length(source);
        compute_length_percentage(&mut value, &|length|
            length.resolve_vp(30.0, 0.0, 20.0, 800.0, 600.0));
        assert!(value.has_font_relative(), "lost font context: {source}");
        let used = value.resolve_font_query_vp(30.0, 0.0, 20.0,
            800.0, 600.0, Default::default(), &fonts);
        assert!((used - expected).abs() < 0.001, "{source}: {used}");
    }
}

#[cfg(test)]
#[test]
fn computed_length_components_reuse_trees_and_keep_deferred_units() {
    for (source, expected) in [
        ("calc(10% + .2em)", 8.0),
        ("min(20%, 1em)", 8.0),
        ("calc(10% + min(1em, 30px))", 24.0),
        ("calc(20% * sign(1em - 25px))", -8.0),
        ("hypot(20%, 1em)", 8.0_f32.hypot(20.0)),
    ] {
        let mut value = super::parse_length(source);
        let before = match &value {
            CssLength::CalcExpr(node) => Some(&**node as *const CalcNode),
            _ => None,
        };
        compute_length_percentage(&mut value, &|value| value.resolve(20.0, 0.0, 20.0));
        assert!((value.resolve(40.0, 40.0, 20.0) - expected).abs() < 0.001, "{source}: {value:?}");
        if let Some(before) = before {
            let CssLength::CalcExpr(node) = &value else { panic!("percentage tree lost") };
            assert_eq!(before, &**node as *const CalcNode);
        }
    }
    let mut value = super::parse_length("calc(1em + 2cqw)");
    compute_length_percentage(&mut value, &|value| value.resolve(20.0, 0.0, 20.0));
    assert!(super::length_needs_container_context(&value));
    assert!((value.resolve_query_vp(40.0, 0.0, 20.0, 800.0, 600.0,
        QueryContainerSizes { width: Some(100.0), ..Default::default() }) - 22.0).abs() < 0.001);
}

#[cfg(test)]
#[test]
fn owner_computed_lengths_freeze_measured_and_container_components_not_percentages() {
    let metrics = FontRelativeMetrics {
        current: FontRelativeRatios { ex: Some(0.45), ch: Some(0.7), ic: Some(0.95), cap: Some(0.65) },
        root: FontRelativeRatios { ex: Some(0.5), ch: Some(0.6), ic: Some(1.0), cap: Some(0.75) },
        ..Default::default()
    };
    let query = QueryContainerSizes { width: Some(300.0), height: Some(200.0),
        inline: Some(300.0), block: Some(200.0), fallback_vertical: false };
    for axes in [ViewportAxes::Horizontal, ViewportAxes::Vertical] {
        for source in [
            "1ex", "1ch", "1ic", "1cap", "1rex", "1rch", "1ric", "1rcap",
            "10cqw", "10cqh", "10cqi", "10cqb", "10cqmin", "10cqmax",
            "calc(10% + 1ch + 10cqi)",
            "calc(10% + 1rch + 10cqb)",
            "min(calc(10% + 1ch), 10cqi)",
            "clamp(1ex, calc(25% + 1rcap), 20cqmax)",
            "hypot(10%, 1ch, 10cqi)",
            "round(up, calc(10% + 1ch), 1rch)",
        ] {
            let specified = super::parse_length(source);
            let mut computed = specified.clone();
            let resolve_owner = |length: &CssLength, basis| length.resolve_font_query_vp_in(
                20.0, basis, 12.0, 800.0, 600.0, query, &metrics, axes);
            compute_owner_length_percentage(&mut computed, &|length| resolve_owner(length, 0.0));
            assert!(!computed.has_font_relative(), "{source}: {computed:?}");
            assert!(!super::length_needs_container_context(&computed), "{source}: {computed:?}");
            assert_eq!(computed.has_percentage(), specified.has_percentage(), "{source}");
            for basis in [0.0, 40.0, 120.0] {
                let expected = resolve_owner(&specified, basis);
                // The inheritor deliberately has different fonts, containers,
                // viewport and writing axes; only its percentage basis is live.
                let used = computed.resolve_font_query_vp_in(70.0, basis, 30.0,
                    400.0, 1000.0, QueryContainerSizes::default(),
                    &FontRelativeMetrics::default(), ViewportAxes::Horizontal);
                assert!((used - expected).abs() < 0.001,
                    "{source}, {axes:?}, basis={basis}: {used} != {expected}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn owner_computed_length_finalization_is_idempotent_for_retained_math() {
    for source in ["10%", "calc(10% + 2em)", "min(10%, 2em)",
        "clamp(1px, calc(25% + 1rem), 100px)", "hypot(10%, 2em)"] {
        let mut value = super::parse_length(source);
        compute_owner_length_percentage(&mut value, &|length| length.resolve(20.0, 0.0, 12.0));
        let first = value.clone();
        compute_owner_length_percentage(&mut value, &|length| length.resolve(70.0, 0.0, 30.0));
        assert_eq!(value, first, "already-computed source changed: {source}");
    }
}

#[cfg(test)]
#[test]
fn computed_linear_lengths_skip_resolver_without_losing_live_bases() {
    for source in ["calc(10% + 2px)", "calc(25% - 1px)", "calc(10% + 2em)"] {
        let mut value = super::parse_length(source);
        compute_owner_length_percentage(&mut value, &|length| length.resolve(20.0, 0.0, 12.0));
        let first = value.clone();
        compute_owner_length_percentage(&mut value, &|_| panic!("computed value resolved again: {source}"));
        assert_eq!(value, first);
    }
    for source in ["calc(10% + 2px + 1vw)", "calc(2em + 1vh)"] {
        let mut value = super::parse_length(source);
        compute_length_percentage_live_viewport(&mut value, &|length| length.resolve_vp(20.0, 0.0, 12.0, 800.0, 600.0));
        let first = value.clone();
        compute_length_percentage_live_viewport(&mut value, &|_| panic!("live bases must remain relative"));
        assert_eq!(value, first);
        assert!(length_needs_viewport_context(&value));
    }
    let calls = std::cell::Cell::new(0);
    let mut signed = CssLength::Calc(Box::new([10.0, 2.0, -0.0, 0.0, 0.0, 0.0]));
    compute_owner_length_percentage(&mut signed, &|length| {
        calls.set(calls.get() + 1);
        length.resolve(20.0, 0.0, 12.0)
    });
    assert_eq!(calls.get(), 1, "signed relative zero still requires its context");
}

/// Serialize the calculation tree without losing operation precedence or units.
/// The caller chooses specified-value or computed-value length serialization.
/// `calc-size(<basis>, <calculation>)`, the calculation without its outer
/// parentheses, leaves serialized by `length` (css-values-5 §6.2).
/// A length or nested `calc-size()` basis serializes as written.
pub(crate) fn serialize_calc_size(value: &crate::types::CalcSize, length: &impl Fn(&CssLength) -> String) -> String {
    fn bare(node: &CalcNode, length: &impl Fn(&CssLength) -> String) -> String {
        let calculation = serialize_calculation(node, length);
        calculation.strip_prefix('(').and_then(|rest| rest.strip_suffix(')'))
            .filter(|inner| { let mut depth = 0i32; inner.chars().all(|c| { depth += i32::from(c == '(') - i32::from(c == ')'); depth >= 0 }) })
            .map_or_else(|| calculation.clone(), str::to_owned)
    }
    let Some(written) = value.specified.as_deref() else {
        return format!("calc-size({}, {})", value.basis.as_css_str(), bare(&value.calculation, length));
    };
    let basis = match &written.basis {
        crate::types::CalcSizeSpecifiedBasis::Length(sum) => bare(sum, length),
        crate::types::CalcSizeSpecifiedBasis::Nested(inner) => serialize_calc_size(inner, length),
    };
    format!("calc-size({basis}, {})", bare(&written.calculation, length))
}

pub(crate) fn serialize_calculation(
    node: &CalcNode,
    length: &impl Fn(&CssLength) -> String,
) -> String {
    let child = |node: &CalcNode| serialize_calculation(node, length);
    match node {
        CalcNode::Value(value) => length(value),
        CalcNode::Scalar(value, CalcScalarUnit::Size) => if *value == 1.0 { "size".into() }
            else { format!("({} * size)", serialize_math_literal(*value, "")) },
        CalcNode::Scalar(value, unit) => serialize_math_literal(
            *value,
            match unit {
                CalcScalarUnit::Number => "",
                CalcScalarUnit::Radians => "rad",
                CalcScalarUnit::Seconds => "s",
                CalcScalarUnit::Hertz => "Hz",
                CalcScalarUnit::Dppx => "dppx",
                CalcScalarUnit::Percent => "%",
                CalcScalarUnit::Size => "",
            },
        ),
        CalcNode::Add(a, b) => format!("({} + {})", child(a), child(b)),
        CalcNode::Sub(a, b) => format!("({} - {})", child(a), child(b)),
        CalcNode::Product(a, b) => format!("({} * {})", child(a), child(b)),
        CalcNode::Quotient(a, b) => format!("({} / {})", child(a), child(b)),
        CalcNode::Mul(a, b) => format!("({} * {})", child(a), serialize_math_literal(*b, "")),
        CalcNode::Div(a, b) => format!("({} / {})", child(a), serialize_math_literal(*b, "")),
        CalcNode::Function(function, args) => {
            use CssMathFunction::*;
            let name = match function {
                Min => "min",
                Max => "max",
                Clamp => "clamp",
                Round(_) => "round",
                Mod => "mod",
                Rem => "rem",
                Abs => "abs",
                Sign => "sign",
                Sin => "sin",
                Cos => "cos",
                Tan => "tan",
                Asin => "asin",
                Acos => "acos",
                Atan => "atan",
                Atan2 => "atan2",
                Pow => "pow",
                Sqrt => "sqrt",
                Hypot => "hypot",
                Log => "log",
                Exp => "exp",
            };
            let mut serialized = Vec::with_capacity(args.len() + 1);
            if let Round(strategy) = function {
                serialized.push(
                    match strategy {
                        CssRoundingStrategy::Nearest => "nearest",
                        CssRoundingStrategy::Up => "up",
                        CssRoundingStrategy::Down => "down",
                        CssRoundingStrategy::ToZero => "to-zero",
                    }
                    .into(),
                );
            }
            serialized.extend(args.iter().enumerate().map(|(i, arg)| {
                let unbounded = matches!(arg, CalcNode::Scalar(v, _) | CalcNode::Value(CssLength::Px(v))
                    if (i == 0 && *v == f32::NEG_INFINITY) || (i == 2 && *v == f32::INFINITY));
                if *function == Clamp && unbounded { "none".into() } else { child(arg) }
            }));
            format!("{name}({})", serialized.join(", "))
        }
    }
}

struct Calculation {
    node: CalcNode,
    dimension: Dimension,
}

impl Calculation {
    fn number(value: f32) -> Self {
        Self {
            node: CalcNode::Scalar(value, CalcScalarUnit::Number),
            dimension: NUMBER,
        }
    }
}

pub(crate) fn is_math_function(value: &str) -> bool {
    let Some((name, _, true)) = super::syntax::name_token(value) else {
        return false;
    };
    matches!(
        lowercase_name(name).as_ref(),
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "round"
            | "mod"
            | "rem"
            | "abs"
            | "sign"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
    )
}

pub(crate) fn parse_math_length(value: &str) -> CssLength {
    let Some(result) = MathParser::parse(value, true) else {
        return CssLength::Auto;
    };
    if result.dimension != LENGTH {
        return CssLength::Auto;
    }
    clamped_absolute_length(result.node).unwrap_or_else(|node| compact_length(node))
}

/// The calculation argument of `calc-size()` (css-values-5 §6.2): a
/// `<calc-sum>` length-percentage, where `size` names the basis when
/// `size` is true. The tree is kept as written.
pub(crate) fn parse_calc_size_calculation(value: &str, size: bool) -> Option<CalcNode> {
    let mut parser = MathParser { input: value, pos: 0, percentage_hint: Some(LENGTH), depth: 0, size };
    let result = parser.sum()?;
    parser.whitespace();
    (parser.pos == value.len() && result.dimension == LENGTH).then_some(fold_size_factors(result.node))
}

/// `size * 2` and `size / 2` as one `size` term with its factor, which
/// serializes as `2 * size` / `0.5 * size` (WPT `calc-size-parsing`).
fn fold_size_factors(node: CalcNode) -> CalcNode {
    let fold = |node: Box<CalcNode>| Box::new(fold_size_factors(*node));
    match node {
        CalcNode::Mul(a, k) => match fold_size_factors(*a) {
            CalcNode::Scalar(v, CalcScalarUnit::Size) => CalcNode::Scalar(v * k, CalcScalarUnit::Size),
            a => CalcNode::Mul(Box::new(a), k),
        },
        CalcNode::Div(a, k) => match fold_size_factors(*a) {
            CalcNode::Scalar(v, CalcScalarUnit::Size) if k != 0.0 => CalcNode::Scalar(v / k, CalcScalarUnit::Size),
            a => CalcNode::Div(Box::new(a), k),
        },
        CalcNode::Add(a, b) => CalcNode::Add(fold(a), fold(b)),
        CalcNode::Sub(a, b) => CalcNode::Sub(fold(a), fold(b)),
        CalcNode::Product(a, b) => CalcNode::Product(fold(a), fold(b)),
        CalcNode::Quotient(a, b) => CalcNode::Quotient(fold(a), fold(b)),
        CalcNode::Function(function, args) => CalcNode::Function(function, args.into_iter().map(fold_size_factors).collect()),
        node => node,
    }
}

pub(crate) fn parse_math_length_without_percentage(value: &str) -> Option<CssLength> {
    let result = MathParser::parse(value, false)?;
    (result.dimension == LENGTH)
        .then(|| clamped_absolute_length(result.node).unwrap_or_else(|node| compact_length(node)))
}

/// css-values-4 §10.12: a completed absolute-length calculation beyond the
/// supported range (±∞ included) clamps into it; NaN censors to zero.
/// Relative calculations keep their tree and resolve in context.
fn clamped_absolute_length(node: CalcNode) -> Result<CssLength, CalcNode> {
    if !context_independent(&node) {
        return Err(node);
    }
    let value = node.resolve_context_free_wide();
    let limit = f64::from(crate::types::MAX_LENGTH_PX);
    if value.is_nan() || value.abs() <= limit {
        return Err(node);
    }
    Ok(CssLength::Px(value.clamp(-limit, limit) as f32))
}

pub(crate) fn parse_calc_number(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, NUMBER)
}

pub(crate) fn parse_math_length_px(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, LENGTH)
}

pub(crate) fn parse_math_percentage(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, [0, 0, 0, 0, 0, 1])
}

pub(crate) fn parse_math_frequency_hz(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, [0, 0, 0, 1, 0, 0])
}

pub(crate) fn parse_css_number(value: &str) -> Option<f32> {
    let value = value.trim();
    let number = if let Some((number, unit, end)) = super::syntax::numeric_token(value) {
        // CSS Syntax consumes a decimal point only when followed by a digit.
        // A numeric prefix must not admit trailing delimiters or a dimension.
        if !unit.is_empty() || end != value.len() {
            return None;
        }
        number
    } else {
        // css-values-4 §10.12: a completed calculation's infinite result
        // clamps to the largest finite number (Chrome 154: `flex-grow:
        // calc(infinity)` computes to 3.40282e+38); NaN already censored to 0.
        parse_calc_number(value)?.clamp(f32::MIN, f32::MAX)
    };
    number.is_finite().then_some(number)
}

pub(crate) fn parse_nonnegative_number(value: &str) -> Option<f32> {
    let number = parse_css_number(value)?;
    // Literal out-of-range values are invalid; calculations clamp at computed value time.
    if is_math_function(value.trim()) {
        Some(number.max(0.0))
    } else {
        (number >= 0.0).then_some(number)
    }
}

pub(crate) fn parse_css_integer(value: &str) -> Option<i32> {
    let value = value.trim();
    if let Ok(integer) = value.parse::<i32>() {
        return Some(integer);
    }
    // Validate the entire integer token before saturating: an overflowing
    // prefix must not turn a dimension, exponent or trailing junk into an integer.
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(if value.starts_with('-') { i32::MIN } else { i32::MAX });
    }
    if !is_math_function(value) {
        return None;
    }
    let number = resolve_numeric_dimension_wide(value, NUMBER)?;
    Some(calculated_integer(number))
}

/// An `<integer>` in an at-rule descriptor (`@counter-style` `range`, `pad`,
/// `system: fixed`, `additive-symbols` weights). There is no element, so
/// font-relative units resolve against the initial font, `medium` = 16px
/// (css-values-4 §6.1.1 "when specified in media queries and other contexts
/// without an element"); WPT css-counter-styles `descriptor-calc` uses
/// `sign(100em - 1px)`. Percentages have nothing to refer to.
pub(crate) fn parse_descriptor_integer(value: &str) -> Option<i32> {
    let value = value.trim();
    if !is_math_function(value) {
        return parse_css_integer(value);
    }
    let result = MathParser::parse(value, false)?;
    if result.dimension != NUMBER || result.node.has_percentage() {
        return None;
    }
    let number = result.node.resolve_font_query_vp_wide(16.0, 0.0, 16.0, 0.0, 0.0,
        QueryContainerSizes::default(), &FontRelativeMetrics::default());
    Some(calculated_integer(number))
}

pub(crate) fn calculated_integer(number: f64) -> i32 {
    let number = if number.is_nan() { 0.0 } else { number };
    // Saturate only the final integer conversion; nested infinities must
    // retain IEEE semantics, and finite integers must not round through f32.
    (number + 0.5).floor() as i32
}

/// Retain context-dependent number calculations for computed-value resolution.
pub(crate) fn parse_integer_value(value: &str) -> Option<CssValue> {
    parse_integer_value_in(value, false)
}

/// Grid-line integers also accept `ex`/`ch`/`ic`/`cap`/`lh` math: layout
/// redoes it with measured metrics (`grid_parse::refine_metric_grid_lines`)
/// before placement, so the cascade's fontless ratios are only provisional.
pub(crate) fn parse_grid_integer_value(value: &str) -> Option<CssValue> {
    parse_integer_value_in(value, true)
}

/// `z-index` and `order` accept the same metric math as grid lines; layout
/// redoes it with measured metrics (`apply::refine_metric_scalars`).
pub(crate) fn parse_layout_integer_value(value: &str) -> Option<CssValue> {
    parse_integer_value_in(value, true)
}

fn parse_integer_value_in(value: &str, font_metrics_in_layout: bool) -> Option<CssValue> {
    let value = value.trim();
    if !is_math_function(value) {
        return parse_css_integer(value).map(CssValue::Integer);
    }
    let result = MathParser::parse(value, false)?;
    // Font metrics are not available in the cascade yet. Do not substitute
    // fontless fallback ratios for a font that has not been measured, unless
    // layout measures it again (grid lines).
    if result.dimension != NUMBER || result.node.has_font_relative() && !font_metrics_in_layout {
        return None;
    }
    Some(if context_independent(&result.node) {
        CssValue::Integer(calculated_integer(result.node.resolve_context_free_wide()))
    } else {
        CssValue::IntegerCalculation(std::sync::Arc::new(result.node))
    })
}

pub(crate) fn parse_positive_integer(value: &str) -> Option<i32> {
    let integer = parse_css_integer(value)?;
    if is_math_function(value.trim()) {
        Some(integer.max(1))
    } else {
        (integer > 0).then_some(integer)
    }
}

fn parse_numeric_dimension(value: &str, dimension: Dimension) -> Option<f32> {
    if !is_math_function(value) {
        return None;
    }
    resolve_numeric_dimension(value, dimension)
}

fn censor_top_level_zero(value: f32) -> f32 {
    // Only a completed calculation censors NaN and signed zero. Infinities
    // still need the consuming property's own range limits.
    if value.is_nan() || value == 0.0 { 0.0 } else { value }
}

fn resolve_numeric_dimension(value: &str, dimension: Dimension) -> Option<f32> {
    resolve_numeric_dimension_wide(value, dimension)
        .map(|number| censor_top_level_zero(number as f32))
}

fn resolve_numeric_dimension_wide(value: &str, dimension: Dimension) -> Option<f64> {
    let result = MathParser::parse(value, false)?;
    if result.dimension != dimension || !context_independent(&result.node) {
        return None;
    }
    Some(result.node.resolve_context_free_wide())
}

/// A single typed numeric token or a CSS math function, never bare arithmetic.
fn parse_css_dimension(value: &str, dimension: Dimension) -> Option<f32> {
    let value = value.trim();
    if !is_math_function(value) {
        let (_, _, end) = super::syntax::numeric_token(value)?;
        if end != value.len() {
            return None;
        }
    }
    resolve_numeric_dimension(value, dimension).filter(|number| number.is_finite())
}

pub(crate) fn parse_css_percentage(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some((number, unit, end)) = super::syntax::numeric_token(value)
        && end == value.len() && unit == "%"
    {
        return number.is_finite().then_some(censor_top_level_zero(number));
    }
    parse_css_dimension(value, [0, 0, 0, 0, 0, 1])
}

pub(crate) fn parse_css_angle_deg(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some((number, unit, end)) = super::syntax::numeric_token(value) {
        if end == value.len() && unit.eq_ignore_ascii_case("deg") {
            return number.is_finite().then_some(number);
        }
    }
    // A completed infinite angle calculation clamps to the representable
    // range (css-values-4 §10.12): ±f32::MAX degrees. Chrome 154 clamps
    // `rotate: calc(infinity * 1deg)` to ±2.86708e+15deg instead; both are
    // implementation-defined limits.
    let value = value.trim();
    if is_math_function(value) {
        return resolve_numeric_dimension_wide(value, ANGLE).map(|radians| {
            let degrees = radians.to_degrees();
            if degrees.is_nan() || degrees == 0.0 { 0.0 }
            else { degrees.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32 }
        });
    }
    parse_css_dimension(value, ANGLE)
        .map(f32::to_degrees)
        .filter(|number| number.is_finite())
}

/// Properties whose grammar explicitly includes `<angle> | <zero>`.
pub(crate) fn parse_css_angle_or_zero_deg(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some((number, unit, end)) = super::syntax::numeric_token(value)
        && end == value.len() && unit.is_empty() && number == 0.0
    {
        return Some(0.0);
    }
    parse_css_angle_deg(value)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum AnglePercentage {
    Degrees(f32),
    Percent(f32),
}

impl AnglePercentage {
    pub(crate) fn turns(self) -> f32 {
        match self {
            Self::Degrees(value) => value / 360.0,
            Self::Percent(value) => value / 100.0,
        }
    }
}

/// Retain pure percentage types; mixed math has an angle hint (100% is one turn).
pub(crate) fn parse_css_angle_percentage(value: &str) -> Option<AnglePercentage> {
    let value = value.trim();
    if !is_math_function(value) {
        let (number, unit, end) = super::syntax::numeric_token(value)?;
        if end != value.len() { return None; }
        if unit.is_empty() && number == 0.0 { return Some(AnglePercentage::Degrees(0.0)); }
        if unit == "%" {
            return number.is_finite().then_some(AnglePercentage::Percent(censor_top_level_zero(number)));
        }
        return parse_css_angle_deg(value).map(|value| AnglePercentage::Degrees(censor_top_level_zero(value)));
    }
    if let Some(result) = MathParser::parse(value, false) {
        if !context_independent(&result.node) { return None; }
        // css-values-4 §10.12: a completed infinite calculation clamps to the
        // largest representable value (WPT conic-gradient-001,
        // `lime 0 calc(Infinity * 1%)`); NaN is already censored to 0.
        let number = censor_top_level_zero(result.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0));
        let finite = |value: f32| value.clamp(f32::MIN, f32::MAX);
        return match result.dimension {
            ANGLE => Some(AnglePercentage::Degrees(finite(number.to_degrees()))),
            [0, 0, 0, 0, 0, 1] => Some(AnglePercentage::Percent(finite(number))),
            _ => None,
        };
    }
    let result = MathParser::parse_hint(value, Some(ANGLE))?;
    if result.dimension != ANGLE || !context_independent(&result.node) { return None; }
    let radians = censor_top_level_zero(result.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0));
    Some(AnglePercentage::Degrees(radians.to_degrees().clamp(f32::MIN, f32::MAX)))
}

#[cfg(test)]
pub(crate) fn parse_css_angle_percentage_turns(value: &str) -> Option<f32> {
    parse_css_angle_percentage(value).map(AnglePercentage::turns)
}

pub(crate) fn parse_math_angle_deg(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, ANGLE).map(f32::to_degrees)
}

/// Whether a math function's type is `<angle>` or `<number>` (a `<hue>`),
/// whether or not it needs element context to resolve. `calc(1turn * 1turn)`
/// is neither (css-values-4 §10.9 type checking).
pub(crate) fn math_is_angle_or_number(value: &str) -> bool {
    is_math_function(value)
        && MathParser::parse(value, false).is_some_and(|result| matches!(result.dimension, NUMBER | ANGLE))
}

pub(crate) fn parse_math_time_ms(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, [0, 0, 1, 0, 0, 0]).map(|v| v * 1000.0)
}

pub(crate) fn parse_math_resolution_dppx(value: &str) -> Option<f32> {
    parse_numeric_dimension(value, [0, 0, 0, 0, 1, 0])
}

/// A `<resolution>` calculation that needs element context
/// (`calc(1dppx * sign(1em - 10px))`, css-values-4 §10.7: valid wherever a
/// resolution is). `image-set()` chooses its option outside any element, so
/// it resolves against the initial font size (16px) and no viewport.
pub(crate) fn parse_contextual_resolution_dppx(value: &str) -> Option<f32> {
    if !is_math_function(value) { return None; }
    let result = MathParser::parse(value, false)?;
    if result.dimension != [0, 0, 0, 0, 1, 0] { return None; }
    let number = result.node.resolve_font_query_vp_wide(16.0, 0.0, 16.0, 0.0, 0.0,
        QueryContainerSizes::default(), &FontRelativeMetrics::default());
    Some(censor_top_level_zero(number as f32))
}

pub(crate) fn parse_css_resolution_dppx(value: &str) -> Option<f32> {
    parse_css_dimension(value, [0, 0, 0, 0, 1, 0])
}

pub(crate) fn parse_math_alpha(value: &str) -> Option<f32> {
    if !is_math_function(value) {
        return None;
    }
    let (value, percentage) = parse_math_number_or_percentage(value)?;
    Some(if percentage { value / 100.0 } else { value })
}

/// Opacity retains a number/percentage calculation until its real length
/// context is known. Other alpha consumers keep their context-free API.
/// Font-metric math (`calc(1ex / 20px)`) is valid, as in Chrome 155: the
/// cascade finalizes it with fontless ratios and layout measures it again
/// (`apply::refine_metric_scalars`).
pub(crate) fn parse_opacity_value(value: &str) -> Option<CssValue> {
    parse_contextual_opacity(value, true)
}

/// Typed paint has a measured declaring-owner finalization boundary.
pub(crate) fn parse_paint_opacity_value(value: &str) -> Option<CssValue> {
    parse_contextual_opacity(value, true)
}

fn parse_contextual_opacity(value: &str, measured_owner: bool) -> Option<CssValue> {
    let value = value.trim();
    if !is_math_function(value) {
        let (number, unit) = super::syntax::number_and_unit(value)?;
        return match unit.as_ref() {
            "" => Some(CssValue::Number(number)),
            "%" => Some(CssValue::Number(number / 100.0)),
            _ => None,
        };
    }
    let result = MathParser::parse(value, false)?;
    let percentage = result.dimension == [0, 0, 0, 0, 0, 1];
    if (result.dimension != NUMBER && !percentage) || !measured_owner && result.node.has_font_relative() {
        return None;
    }
    Some(if context_independent(&result.node) {
        let number = result.node.resolve_context_free_wide();
        CssValue::Number((if percentage { number / 100.0 } else { number }) as f32)
    } else {
        CssValue::OpacityCalculation(std::sync::Arc::new(result.node), percentage)
    })
}

pub(crate) fn calculated_opacity(number: f64, percentage: bool) -> f32 {
    let number = if percentage { number / 100.0 } else { number };
    if number.is_nan() || number == 0.0 { 0.0 } else { number.clamp(0.0, 1.0) as f32 }
}

pub(crate) fn parse_alpha_value(value: &str) -> Option<f32> {
    let (value, percentage) = parse_math_number_or_percentage(value)?;
    Some((if percentage { value / 100.0 } else { value }).clamp(0.0, 1.0))
}

pub(crate) fn parse_math_number_or_percentage(value: &str) -> Option<(f32, bool)> {
    let result = MathParser::parse(value, false)?;
    let percentage = result.dimension == [0, 0, 0, 0, 0, 1];
    if (result.dimension != NUMBER && !percentage) || !context_independent(&result.node) {
        return None;
    }
    let value = censor_top_level_zero(result.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0));
    Some((value, percentage))
}

fn context_independent(node: &CalcNode) -> bool {
    match node {
        CalcNode::Scalar(_, unit) => *unit != CalcScalarUnit::Size,
        CalcNode::Value(CssLength::Px(_) | CssLength::Zero) => true,
        CalcNode::Value(_) => false,
        CalcNode::Add(a, b)
        | CalcNode::Sub(a, b)
        | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => context_independent(a) && context_independent(b),
        CalcNode::Mul(a, _) | CalcNode::Div(a, _) => context_independent(a),
        CalcNode::Function(_, args) => args.iter().all(context_independent),
    }
}

fn into_css_length(node: CalcNode) -> CssLength {
    match node {
        CalcNode::Value(value) => value,
        other => compact_length(other),
    }
}

// Preserve the compact linear representation and percentage-only results used
// by existing consumers; nonlinear and context-dependent products keep their AST.
fn compact_length(node: CalcNode) -> CssLength {
    let node = match node {
        CalcNode::Function(CssMathFunction::Min, args) => {
            return CssLength::Min(Box::new(args.into_iter().map(into_css_length).collect()));
        }
        CalcNode::Function(CssMathFunction::Max, args) => {
            return CssLength::Max(Box::new(args.into_iter().map(into_css_length).collect()));
        }
        CalcNode::Function(CssMathFunction::Clamp, args) => {
            let mut args = args.into_iter().map(compact_length);
            return CssLength::Clamp(Box::new([
                args.next().unwrap(),
                args.next().unwrap(),
                args.next().unwrap(),
            ]));
        }
        other => other,
    };
    linear_length(&node).unwrap_or_else(|| CssLength::CalcExpr(Box::new(node)))
}

// A failed fold leaves the original node untouched, including nested IEEE
// special values, without allocating a temporary fallback tree.
pub(crate) fn linear_length(node: &CalcNode) -> Option<CssLength> {
    fn coefficients(node: &CalcNode) -> Option<([f64; 6], u8)> {
        let mut out = [0.0; 6];
        let present;
        match node {
            CalcNode::Value(value) => {
                let (index, value) = match value {
                    CssLength::Percent(v) => (0, f64::from(*v)),
                    CssLength::Px(v) => (1, f64::from(*v)),
                    CssLength::Em(v) => (2, f64::from(*v)),
                    CssLength::Rem(v) => (3, f64::from(*v)),
                    CssLength::Vw(v) => (4, f64::from(*v)),
                    CssLength::Vh(v) => (5, f64::from(*v)),
                    CssLength::Zero => (1, 0.0),
                    _ => return None,
                };
                out[index] = value;
                present = 1 << index;
            },
            CalcNode::Add(a, b) | CalcNode::Sub(a, b) => {
                let (left, left_present) = coefficients(a)?;
                let (right, right_present) = coefficients(b)?;
                present = left_present | right_present;
                let sign = if matches!(node, CalcNode::Sub(..)) {
                    -1.0
                } else {
                    1.0
                };
                for i in 0..6 {
                    out[i] = left[i] + sign * right[i];
                }
            }
            CalcNode::Mul(a, scalar) | CalcNode::Div(a, scalar) => {
                if !scalar.is_finite() || *scalar == 0.0 && matches!(node, CalcNode::Div(..)) {
                    return None;
                }
                let (coefficients, units) = coefficients(a)?;
                out = coefficients;
                present = units;
                let factor = if matches!(node, CalcNode::Div(..)) {
                    1.0 / f64::from(*scalar)
                } else {
                    f64::from(*scalar)
                };
                for v in &mut out { *v *= factor; }
            }
            _ => return None,
        }
        out.iter().all(|v| v.is_finite()).then_some((out, present))
    }
    if let Some((c, present)) = coefficients(node) {
        let mut stored = c.map(|value| value as f32);
        // A nonrepresentable compact coefficient must keep its AST, not turn
        // into infinity/zero before its relative-unit basis is available.
        if c.iter().zip(&stored).any(|(wide, stored)|
            !stored.is_finite() || (*wide != 0.0 && *stored == 0.0))
        {
            return None;
        }
        // The public compact array has no presence mask. Mixed zero-valued
        // relative terms must retain their AST; they still depend on a basis.
        if present.count_ones() > 1 && c.iter().enumerate().any(|(i, value)|
            i != 1 && present & (1 << i) != 0 && *value == 0.0)
        {
            return None;
        }
        for (i, value) in stored.iter_mut().enumerate() {
            if present & (1 << i) == 0 { *value = 0.0; }
        }
        let c = stored;
        if c.iter().filter(|v| **v != 0.0).count() <= 1 {
            if c[0] != 0.0 || present == 1 << 0 {
                return Some(CssLength::Percent(c[0]));
            }
            if c[2] != 0.0 || present == 1 << 2 {
                return Some(CssLength::Em(c[2]));
            }
            if c[3] != 0.0 || present == 1 << 3 {
                return Some(CssLength::Rem(c[3]));
            }
            if c[4] != 0.0 || present == 1 << 4 {
                return Some(CssLength::Vw(c[4]));
            }
            if c[5] != 0.0 || present == 1 << 5 {
                return Some(CssLength::Vh(c[5]));
            }
            return Some(CssLength::Px(c[1]));
        }
        return Some(CssLength::Calc(Box::new(c)));
    }
    None
}

struct MathParser<'a> {
    input: &'a str,
    pos: usize,
    percentage_hint: Option<Dimension>,
    depth: usize,
    /// `size` names the basis of the enclosing `calc-size()` (css-values-5 §6.2).
    size: bool,
}

impl<'a> MathParser<'a> {
    fn parse(input: &'a str, length_percentage: bool) -> Option<Calculation> {
        Self::parse_hint(input, length_percentage.then_some(LENGTH))
    }

    fn parse_hint(input: &'a str, percentage_hint: Option<Dimension>) -> Option<Calculation> {
        let _profile = crate::profile::span(crate::profile::Phase::CssMathParse);
        let mut parser = Self {
            input,
            pos: 0,
            percentage_hint,
            depth: 0,
            size: false,
        };
        let result = parser.sum()?;
        parser.whitespace();
        (parser.pos == input.len()).then_some(result)
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }
    fn whitespace(&mut self) -> bool {
        let (consumed, spaced) = super::syntax::trivia_prefix(&self.input[self.pos..]);
        self.pos += consumed;
        spaced
    }
    fn take(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn sum(&mut self) -> Option<Calculation> {
        let mut left = self.product()?;
        loop {
            let spaced = self.whitespace();
            let op = self.peek();
            if !matches!(op, Some(b'+' | b'-')) {
                break;
            }
            if !spaced {
                return None;
            }
            self.pos += 1;
            if !self.whitespace() {
                return None;
            }
            let right = self.product()?;
            if left.dimension != right.dimension {
                return None;
            }
            left.node = if op == Some(b'+') {
                CalcNode::Add(Box::new(left.node), Box::new(right.node))
            } else {
                CalcNode::Sub(Box::new(left.node), Box::new(right.node))
            };
        }
        Some(left)
    }

    fn product(&mut self) -> Option<Calculation> {
        let mut left = self.atom()?;
        loop {
            let before_space = self.pos;
            self.whitespace();
            let op = self.peek();
            if !matches!(op, Some(b'*' | b'/')) {
                self.pos = before_space;
                break;
            }
            self.pos += 1;
            let right = self.atom()?;
            let left_dimension = left.dimension;
            for i in 0..6 {
                left.dimension[i] = if op == Some(b'*') {
                    left.dimension[i].checked_add(right.dimension[i])?
                } else {
                    left.dimension[i].checked_sub(right.dimension[i])?
                };
            }
            left.node = if right.dimension == NUMBER {
                if let CalcNode::Scalar(n, CalcScalarUnit::Number) = right.node {
                    if op == Some(b'*') {
                        CalcNode::Mul(Box::new(left.node), n)
                    } else if n.is_finite() && n != 0.0 {
                        CalcNode::Div(Box::new(left.node), n)
                    } else {
                        CalcNode::Quotient(
                            Box::new(left.node),
                            Box::new(CalcNode::Scalar(n, CalcScalarUnit::Number)),
                        )
                    }
                } else if op == Some(b'*') {
                    CalcNode::Product(Box::new(left.node), Box::new(right.node))
                } else {
                    CalcNode::Quotient(Box::new(left.node), Box::new(right.node))
                }
            } else if op == Some(b'*') && left_dimension == NUMBER {
                if let CalcNode::Scalar(n, CalcScalarUnit::Number) = left.node {
                    CalcNode::Mul(Box::new(right.node), n)
                } else {
                    CalcNode::Product(Box::new(left.node), Box::new(right.node))
                }
            } else if op == Some(b'*') {
                CalcNode::Product(Box::new(left.node), Box::new(right.node))
            } else {
                CalcNode::Quotient(Box::new(left.node), Box::new(right.node))
            };
        }
        Some(left)
    }

    fn atom(&mut self) -> Option<Calculation> {
        self.whitespace();
        // Bound recursion for hostile stylesheets, rather than exhausting the stack.
        if self.depth >= MAX_CALC_DEPTH {
            return None;
        }
        self.depth += 1;
        let result = self.atom_inner();
        self.depth -= 1;
        result
    }

    fn atom_inner(&mut self) -> Option<Calculation> {
        if self.take(b'(') {
            let result = self.sum()?;
            self.whitespace();
            return self.take(b')').then_some(result);
        }
        let start = self.pos;
        if let Some((name, consumed, function)) = super::syntax::name_token(&self.input[start..]) {
            self.pos += consumed;
            let name = lowercase_name(name);
            if function {
                if name == "env" {
                    // css-env-1 §3: substitute the variable's value (or the
                    // fallback) and read it as a parenthesized operand, so a
                    // number variable such as `preferred-text-scale` stays a
                    // number.
                    let (_, end) = super::syntax::function_body(&self.input[start..], consumed)?;
                    self.pos = start + end;
                    if self.depth >= MAX_CALC_DEPTH { return None; }
                    let substituted = super::value_parse::resolve_environment_functions(
                        &self.input[start..self.pos])?;
                    let mut parser = MathParser {
                        input: &substituted, pos: 0, percentage_hint: self.percentage_hint, depth: self.depth + 1,
                        size: self.size,
                    };
                    let result = parser.sum()?;
                    parser.whitespace();
                    return (parser.pos == substituted.len()).then_some(result);
                }
                return self.function(&name);
            }
            if self.size && name.as_ref() == "size" {
                return Some(Calculation { node: CalcNode::Scalar(1.0, CalcScalarUnit::Size), dimension: LENGTH });
            }
            return Some(Calculation::number(match name.as_ref() {
                "pi" => std::f32::consts::PI,
                "e" => std::f32::consts::E,
                "infinity" => f32::INFINITY,
                "-infinity" => f32::NEG_INFINITY,
                "nan" => f32::NAN,
                _ => return None,
            }));
        }
        let (number, unit, consumed) = super::syntax::numeric_token(&self.input[start..])?;
        self.pos += consumed;
        // Authored -0 is positive zero; only operations create signed zero.
        let number = if number == 0.0 { 0.0 } else { number };
        let unit = lowercase_name(unit);
        if unit.is_empty() {
            return Some(Calculation::number(number));
        }
        let (dimension, scalar) = match unit.as_ref() {
            "rad" => (ANGLE, Some(number)),
            "deg" => (ANGLE, Some(number.to_radians())),
            "grad" => (ANGLE, Some((f64::from(number) * std::f64::consts::PI / 200.0) as f32)),
            "turn" => (ANGLE, Some(number * std::f32::consts::TAU)),
            "s" => ([0, 0, 1, 0, 0, 0], Some(number)),
            "ms" => ([0, 0, 1, 0, 0, 0], Some(number / 1000.0)),
            "hz" => ([0, 0, 0, 1, 0, 0], Some(number)),
            "khz" => ([0, 0, 0, 1, 0, 0], Some(number * 1000.0)),
            "%" if self.percentage_hint == Some(ANGLE) =>
                (ANGLE, Some((f64::from(number) * std::f64::consts::TAU / 100.0) as f32)),
            "dppx" | "x" => ([0, 0, 0, 0, 1, 0], Some(number)),
            "dpi" => ([0, 0, 0, 0, 1, 0], Some(number / 96.0)),
            "dpcm" => ([0, 0, 0, 0, 1, 0], Some((f64::from(number) * 2.54 / 96.0) as f32)),
            "%" if self.percentage_hint.is_none() => ([0, 0, 0, 0, 0, 1], Some(number)),
            _ => (LENGTH, None),
        };
        let node = if let Some(n) = scalar {
            let unit = match dimension {
                ANGLE => CalcScalarUnit::Radians,
                [0, 0, 1, 0, 0, 0] => CalcScalarUnit::Seconds,
                [0, 0, 0, 1, 0, 0] => CalcScalarUnit::Hertz,
                [0, 0, 0, 0, 1, 0] => CalcScalarUnit::Dppx,
                _ => CalcScalarUnit::Percent,
            };
            CalcNode::Scalar(n, unit)
        } else {
            let literal = &self.input[start..self.pos];
            let literal = if number == 0.0 {
                literal.strip_prefix('-').unwrap_or(literal)
            } else {
                literal
            };
            let value = parse_length(literal);
            if matches!(value, CssLength::Auto) {
                return None;
            }
            CalcNode::Value(value)
        };
        Some(Calculation { node, dimension })
    }

    fn function(&mut self, name: &str) -> Option<Calculation> {
        use CssMathFunction::*;
        let mut strategy = CssRoundingStrategy::Nearest;
        self.whitespace();
        if name == "calc" {
            let result = self.sum()?;
            self.whitespace();
            return self.take(b')').then_some(result);
        }
        if name == "round" {
            let start = self.pos;
            if let Some((word, consumed, false)) = super::syntax::name_token(&self.input[start..]) {
                let parsed = match lowercase_name(word).as_ref() {
                    "nearest" => Some(CssRoundingStrategy::Nearest),
                    "up" => Some(CssRoundingStrategy::Up),
                    "down" => Some(CssRoundingStrategy::Down),
                    "to-zero" => Some(CssRoundingStrategy::ToZero),
                    _ => None,
                };
                if let Some(parsed) = parsed {
                    strategy = parsed;
                    self.pos += consumed;
                }
            }
            if self.pos != start {
                self.whitespace();
                if !self.take(b',') {
                    return None;
                }
            }
        }
        let mut args: Vec<Calculation> = Vec::new();
        let mut unbounded = Vec::new();
        loop {
            self.whitespace();
            let none = if name == "clamp" {
                super::syntax::name_token(&self.input[self.pos..]).and_then(
                    |(word, consumed, function)| {
                        (!function && word.eq_ignore_ascii_case("none")).then_some(consumed)
                    },
                )
            } else {
                None
            };
            if let Some(consumed) = none {
                self.pos += consumed;
                if !matches!(args.len(), 0 | 2) {
                    return None;
                }
                unbounded.push(args.len());
                args.push(Calculation::number(if args.is_empty() {
                    f32::NEG_INFINITY
                } else {
                    f32::INFINITY
                }));
            } else {
                args.push(self.sum()?);
            }
            self.whitespace();
            if self.take(b')') {
                break;
            }
            if !self.take(b',') {
                return None;
            }
        }
        let function = match name {
            "min" => Min,
            "max" => Max,
            "clamp" => Clamp,
            "round" => Round(strategy),
            "mod" => Mod,
            "rem" => Rem,
            "abs" => Abs,
            "sign" => Sign,
            "sin" => Sin,
            "cos" => Cos,
            "tan" => Tan,
            "asin" => Asin,
            "acos" => Acos,
            "atan" => Atan,
            "atan2" => Atan2,
            "pow" => Pow,
            "sqrt" => Sqrt,
            "hypot" => Hypot,
            "log" => Log,
            "exp" => Exp,
            _ => return None,
        };
        let count = args.len();
        let valid_count = match function {
            Min | Max | Hypot => count > 0,
            Clamp => count == 3,
            Round(_) | Log => (1..=2).contains(&count),
            Mod | Rem | Atan2 | Pow => count == 2,
            _ => count == 1,
        };
        if !valid_count {
            return None;
        }
        for index in unbounded {
            args[index].dimension = args[1].dimension;
            if args[1].dimension == LENGTH {
                let value = if index == 0 {
                    f32::NEG_INFINITY
                } else {
                    f32::INFINITY
                };
                args[index].node = CalcNode::Value(CssLength::Px(value));
            }
        }
        let input_dimension = args[0].dimension;
        let all_same = args.iter().all(|a| a.dimension == input_dimension);
        let dimension = match function {
            Min | Max | Clamp | Round(_) | Mod | Rem | Hypot => {
                if !all_same
                    || matches!(function, Round(_)) && count == 1 && input_dimension != NUMBER
                {
                    return None;
                }
                input_dimension
            }
            Abs => input_dimension,
            Sign => NUMBER,
            Sin | Cos | Tan => {
                if input_dimension != NUMBER && input_dimension != ANGLE {
                    return None;
                }
                NUMBER
            }
            Asin | Acos | Atan => {
                if input_dimension != NUMBER {
                    return None;
                }
                ANGLE
            }
            Atan2 => {
                if !all_same {
                    return None;
                }
                ANGLE
            }
            Pow | Sqrt | Log | Exp => {
                if !args.iter().all(|a| a.dimension == NUMBER) {
                    return None;
                }
                NUMBER
            }
        };
        // Products may have arbitrary dimensions, but a function result must
        // match a CSS numeric type. Nested calc() above is only grouping.
        if !matches_numeric_type(dimension) {
            return None;
        }
        Some(Calculation {
            dimension,
            node: CalcNode::Function(function, args.into_iter().map(|a| {
                if dimension == LENGTH && matches!(function, Min | Max)
                    && !matches!(&a.node, CalcNode::Value(_))
                    && let Some(length) = linear_length(&a.node)
                {
                    CalcNode::Value(length)
                } else {
                    a.node
                }
            }).collect()),
        })
    }
}

#[cfg(test)]
mod nested_function_dimension_tests {
    use super::*;

    #[test]
    fn nested_math_functions_reject_non_numeric_result_dimensions() {
        for function in [
            "abs(1px * 1px)",
            "min(1px * 1px, 2px * 2px)",
            "max(1px * 1px, 2px * 2px)",
            "clamp(1px * 1px, 2px * 2px, 3px * 3px)",
            "hypot(3px * 1px, 4px * 1px)",
            "round(4px * 1px, 2px * 1px)",
            "mod(4px * 1px, 3px * 1px)",
            "rem(4px * 1px, 3px * 1px)",
        ] {
            let source = format!("calc({function} / 1px)");
            assert!(matches!(parse_math_length(&source), CssLength::Auto), "{source}");
        }
        for source in [
            "calc(abs(1 / 1px) * 1px)",
            "calc(min(1px * 1s, 2px * 1s) / (1px * 1s))",
        ] {
            assert_eq!(parse_calc_number(source), None, "{source}");
        }
    }

    #[test]
    fn typed_products_can_cancel_within_one_math_function() {
        for source in [
            "calc(6px * 2px / 3px)",
            "calc(calc(6px * 2px) / 3px)",
            "abs(6px * 2px / 3px)",
            "calc(abs(-6px) * 2px / 3px)",
            "min(6px * 2px / 3px, 5px)",
        ] {
            let value = parse_math_length(source);
            assert!(!matches!(value, CssLength::Auto), "{source}");
            assert_eq!(value.resolve(16.0, 100.0, 16.0), 4.0, "{source}");
        }
        assert_eq!(parse_calc_number("calc(6px * 2s / (3px * 1s))"), Some(4.0));
    }

    #[test]
    fn nested_result_dimensions_preserve_declarations_and_feature_queries() {
        use crate::css::properties::PropertyId;
        for source in [
            "calc(abs(20px * 5px) / 1px)",
            "calc(min(20px * 5px, 120px * 1px) / 1px)",
            "calc(abs(1 / 1px) * 100px * 1px)",
        ] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "width", "80px");
            crate::css::apply_property(&mut style, "width", source);
            assert_eq!(style.box_.width, CssLength::Px(80.0), "{source}");
            assert!(!crate::css::supports::declaration_value(PropertyId::Width, source), "{source}");
        }
        let source = "calc(calc(20px * 5px) / 1px)";
        assert!(crate::css::supports::declaration_value(PropertyId::Width, source));
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "width", source);
        assert_eq!(style.box_.width.resolve(16.0, 100.0, 16.0), 100.0);
    }
}

#[cfg(test)]
mod scalar_math_boundary_tests {
    use super::*;

    #[test]
    fn exponential_special_values_survive_nested_math_until_the_property_boundary() {
        for source in [
            "calc(pow(1, infinity) + 7)",
            "calc(pow(-1, -infinity) + 7)",
            "calc(log(2, 1) + 7)",
            "calc(log(0, -2) + 7)",
        ] {
            let tree = MathParser::parse(source, false).expect(source);
            assert!(tree.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0).is_nan(), "{source}");
            assert_eq!(parse_calc_number(source), Some(0.0), "{source}");
        }
        for (source, expected) in [
            ("clamp(-10, log(0, .5), 10)", -10.0),
            ("clamp(-10, log(infinity, .5), 10)", 10.0),
            ("calc(1 / log(1, .5))", f32::INFINITY),
            ("calc(log(8, .5) + 7)", 4.0),
        ] {
            assert_eq!(parse_calc_number(source), Some(expected), "{source}");
        }
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "opacity", ".75");
        crate::css::apply_property(&mut style, "opacity", "calc(pow(1, infinity) + .5)");
        assert_eq!(style.effects.opacity, 0.0);
    }

    #[test]
    fn scalar_math_censors_nan_only_after_evaluation() {
        for source in [
            "calc(NaN)", "calc(0 / 0)", "sqrt(-1)",
            "min(1, NaN)", "max(1, NaN)", "clamp(10, NaN, 20)",
            "calc(1 + calc(NaN))", "calc(pow(NaN, 0) + 5)",
        ] {
            assert_eq!(parse_calc_number(source), Some(0.0), "{source}");
            let tree = MathParser::parse(source, false).expect(source);
            assert!(tree.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0).is_nan(), "{source}");
        }
        assert_eq!(parse_math_percentage("calc(NaN * 1%)"), Some(0.0));
        assert_eq!(parse_math_alpha("calc(NaN * 1%)"), Some(0.0));
        assert_eq!(parse_css_angle_deg("calc(NaN * 1deg)"), Some(0.0));
        assert_eq!(parse_math_time_ms("calc(NaN * 1s)"), Some(0.0));
        assert_eq!(parse_css_resolution_dppx("calc(NaN * 1dppx)"), Some(0.0));
        assert_eq!(parse_math_frequency_hz("calc(NaN * 1Hz)"), Some(0.0));
        assert_eq!(parse_calc_number("calc(NaN * 1px)"), None);
        assert_eq!(parse_css_number("NaN"), None);
        assert_eq!(parse_calc_number("calc(NaN +)"), None);
    }

    #[test]
    fn scalar_math_censors_top_level_zero_but_keeps_nested_signs() {
        let source = "calc(-1 * 0)";
        let tree = MathParser::parse(source, false).unwrap();
        assert!(tree.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0).is_sign_negative());
        assert!(parse_calc_number(source).unwrap().is_sign_positive());
        for source in [
            "clamp(0, 1 / (-1 * 0), 1)",
            "clamp(0, 1 / calc(-1 * 0), 1)",
            "clamp(0, 1 / (1 / -infinity), 1)",
        ] {
            assert_eq!(parse_calc_number(source), Some(0.0), "{source}");
        }
        assert_eq!(parse_calc_number("calc(1 / calc(-1 * 0))"), Some(f32::NEG_INFINITY));
        assert_eq!(parse_calc_number("calc(1 / 0)"), Some(f32::INFINITY));
    }

    #[test]
    fn scalar_nan_calculations_replace_previous_property_values() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "opacity", ".75");
        crate::css::apply_property(&mut style, "opacity", "calc(0 / 0)");
        assert_eq!(style.effects.opacity, 0.0);
        crate::css::apply_property(&mut style, "order", "7");
        crate::css::apply_property(&mut style, "order", "sqrt(-1)");
        assert_eq!(style.layout.order, 0);
        crate::css::apply_property(&mut style, "flex-grow", "3");
        crate::css::apply_property(&mut style, "flex-grow", "calc(NaN)");
        assert_eq!(style.layout.flex_grow, 0.0);
    }
}

#[cfg(test)]
mod math_edge_conformance_tests {
    use super::*;

    #[test]
    fn math_authored_zero_is_unsigned_but_arithmetic_zero_keeps_its_sign() {
        for source in [
            "calc(1 / -0)", "calc(1px / -0px)",
            "calc(1s / -0s)", "calc(1rad / -0rad)", "calc(1% / -0%)",
            "calc(1Hz / -0Hz)", "calc(1dppx / -0dppx)",
        ] {
            assert_eq!(parse_calc_number(source), Some(f32::INFINITY), "{source}");
        }
        for source in [
            "calc(1 / (-1 * 0))", "calc(1px / (-1 * 0px))",
            "calc(1s / (-1 * 0s))", "calc(1% / (-1 * 0%))",
        ] {
            assert_eq!(parse_calc_number(source), Some(f32::NEG_INFINITY), "{source}");
        }
        for (source, expected) in [
            ("calc(1em / -0em)", f32::INFINITY),
            ("calc(1em / (-1 * 0em))", f32::NEG_INFINITY),
        ] {
            assert_eq!(parse_calc_number(source), None, "context-dependent: {source}");
            let parsed = MathParser::parse(source, false).expect(source);
            assert_eq!(parsed.dimension, NUMBER);
            for font in [16.0, 24.0, 16.0] {
                assert_eq!(parsed.node.resolve_vp(font, 200.0, 16.0, 800.0, 600.0), expected);
            }
            assert!(parsed.node.resolve_vp(0.0, 200.0, 16.0, 800.0, 600.0).is_nan());
        }
    }

    #[test]
    fn math_canonical_conversion_does_not_overflow_before_reducing_scale() {
        for (source, expected) in [
            ("calc(2e38grad / 1e38rad)", std::f32::consts::PI / 100.0),
            ("calc(-2e38grad / 1e38rad)", -std::f32::consts::PI / 100.0),
            ("calc(2e38dpcm / 1e38dppx)", 2.0 * 2.54 / 96.0),
            ("calc(-2e38dpcm / 1e38dppx)", -2.0 * 2.54 / 96.0),
        ] {
            let actual = parse_calc_number(source).expect(source);
            assert!((actual - expected).abs() < 1e-6, "{source}: {actual}");
        }
        let source = "calc(2e38% / 1e38rad)";
        let parsed = MathParser::parse_hint(source, Some(ANGLE)).expect(source);
        assert_eq!(parsed.dimension, NUMBER);
        let actual = parsed.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0);
        assert!((actual - std::f32::consts::TAU / 50.0).abs() < 1e-6);
        assert_eq!(parse_calc_number("calc(1grad + 1px)"), None);
        assert_eq!(parse_calc_number("calc(1dpcm / 1rad)"), None);
    }

    #[test]
    fn widened_math_recovers_finite_scalar_intermediates_and_function_arguments() {
        for (source, expected) in [
            ("calc(1e38 * 10 / 10)", 1e38),
            ("calc(-1e38 * 10 / 10)", -1e38),
            ("calc(1e38 * 1e38 / 1e38)", 1e38),
            ("calc(1e-38 * 1e-10 / 1e-10)", 1e-38),
            ("sqrt(1e38 * 1e38)", 1e38),
            ("calc(pow(1e20, 2) / 1e20)", 1e20),
            ("calc(min(1e38 * 10, 1e38 * 20) / 10)", 1e38),
            ("calc(max(1e38 * 10, 1e38 * 20) / 20)", 1e38),
            ("calc(clamp(1e38 * 5, 1e38 * 10, 1e38 * 20) / 10)", 1e38),
        ] {
            assert_eq!(parse_calc_number(source), Some(expected), "{source}");
        }
        let expected = (f64::from(1e38f32) * 10.0).ln() as f32;
        assert_eq!(parse_calc_number("log(1e38 * 10)"), Some(expected));
        let expected = (100.0f64.exp() / f64::from(1e38f32)) as f32;
        assert_eq!(parse_calc_number("calc(exp(100) / 1e38)"), Some(expected));
        assert_eq!(parse_calc_number("calc(1e38 * 10)"), Some(f32::INFINITY));
        assert_eq!(parse_calc_number("calc(1e38px * 10 / 10)"), None);
        assert_eq!(parse_calc_number("calc(1e38s * 10 / 10)"), None);
    }

    #[test]
    fn widened_math_keeps_explicit_special_values_until_the_top_level() {
        for source in [
            "calc(infinity / infinity)", "calc(0 * infinity)",
            "calc((1e38 * 10) * 0 + NaN)", "calc(pow(1, infinity) + 7)",
        ] {
            let parsed = MathParser::parse(source, false).expect(source);
            assert!(parsed.node.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0).is_nan());
            assert_eq!(parse_calc_number(source), Some(0.0), "{source}");
        }
        assert_eq!(parse_calc_number("calc((1e38 * 10) * 0)"), Some(0.0));
        assert_eq!(parse_calc_number("calc(1 / ((-1e-38 * 1e-10) * 0))"),
            Some(f32::NEG_INFINITY));
        assert_eq!(parse_calc_number("calc(1 / -infinity)"), Some(0.0));
        assert!(parse_calc_number("calc(1 / -infinity)").unwrap().is_sign_positive());
    }

    #[test]
    fn widened_math_relative_products_reuse_trees_across_changed_bases() {
        for source in [
            "calc((1e38em * 10) / (1e38px * 10) * 1px)",
            "calc((1e38% * 10) / (1e38px * 10) * 100px)",
            "calc(min(1e38em * 10, 1e38px * 10) / 1e38)",
            "calc(clamp(1e38px * 5, 1e38em * 10, 1e38px * 20) / 1e38)",
            "calc(hypot(1e38em * 10, 1e38% * 10) / 1e38)",
        ] {
            let value = parse_math_length(source);
            assert!(matches!(&value, CssLength::CalcExpr(_)), "{source}");
            let before = value.clone();
            for (font, basis) in [(0.5f32, 200.0f32), (1.5, 400.0), (16.0, 100.0), (0.5, 200.0)] {
                let expected = if source.contains("hypot") {
                    (f64::from(font * 10.0).hypot(f64::from(basis) / 10.0)) as f32
                } else if source.contains("clamp") {
                    (font * 10.0).clamp(5.0, 20.0)
                } else if source.contains("min") {
                    font.min(1.0) * 10.0
                } else if source.contains("%") {
                    basis
                } else {
                    font
                };
                let actual = value.resolve(font, basis, 16.0);
                assert!((actual - expected).abs() <= expected.abs() * 1e-6,
                    "{source}: {font}/{basis}: {actual} != {expected}");
                assert_eq!(actual, parse_math_length(source).resolve(font, basis, 16.0));
            }
            assert_eq!(value, before);
        }
    }

    #[test]
    fn widened_math_compact_coefficients_and_cancellation_keep_dynamic_units() {
        let value = parse_math_length("calc((1e38em + 1e38%) * 10 / 1e38)");
        assert!(matches!(&value, CssLength::Calc(_)));
        for (font, basis) in [(16.0, 200.0), (24.0, 400.0), (16.0, 200.0)] {
            assert_eq!(value.resolve(font, basis, 16.0), font * 10.0 + basis / 10.0);
        }
        let value = parse_math_length("calc(1e38em - 1e38rem + 20px)");
        assert!(matches!(&value, CssLength::Calc(_)));
        for (font, root, expected) in [(16.0, 16.0, 20.0), (2.0, 1.0, 1e38), (24.0, 24.0, 20.0)] {
            assert_eq!(value.resolve(font, 200.0, root), expected);
        }
        let value = parse_math_length("calc(1e38% - 1e38vw + 20px)");
        assert!(matches!(&value, CssLength::Calc(_)));
        for (basis, viewport, expected) in [(800.0, 800.0, 20.0), (500.0, 400.0, 1e38), (1200.0, 1200.0, 20.0)] {
            assert_eq!(value.resolve_vp(16.0, basis, 16.0, viewport, 600.0), expected);
        }
        // The widened intermediate does not overflow; the completed absolute
        // length then clamps to the supported range (css-values-4 §10.12).
        assert_eq!(parse_math_length("calc(1e38px * 10 / 10)"), CssLength::Px(crate::types::MAX_LENGTH_PX));
        assert_eq!(parse_math_length("calc(1e6px * 10 / 10)"), CssLength::Px(1e6));
        // Tiny final coefficients retain their AST until the basis can recover them.
        let value = parse_math_length("calc(1e-38em * 1e-10)");
        assert!(matches!(&value, CssLength::CalcExpr(_)));
        let expected = (f64::from(1e-38f32) * f64::from(1e-10f32) * f64::from(1e20f32)) as f32;
        assert_eq!(value.resolve(1e20, 0.0, 16.0), expected);
    }

    #[test]
    fn widened_math_font_and_container_metrics_do_not_narrow_inside_trees() {
        let fonts = FontRelativeMetrics {
            current: FontRelativeRatios { ch: Some(0.7), ..Default::default() },
            root: FontRelativeRatios { ch: Some(0.6), ..Default::default() },
            ..Default::default()
        };
        for (source, root_relative) in [
            ("calc((1e38ch * 10) / (1e38px * 10) * 1px)", false),
            ("calc((1e38rch * 10) / (1e38px * 10) * 1px)", true),
        ] {
            let value = parse_math_length(source);
            for (font, root) in [(16.0, 20.0), (24.0, 30.0), (16.0, 20.0)] {
                let expected = if root_relative { root * 0.6 } else { font * 0.7 };
                let actual = value.resolve_font_query_vp(font, 200.0, root, 800.0, 600.0,
                    QueryContainerSizes::default(), &fonts);
                assert!((actual - expected).abs() < 1e-5, "{source}: {actual}");
            }
        }
        let value = parse_math_length("calc((1e38cqw * 10) / (1e38px * 10) * 1px)");
        for width in [200.0, 400.0, 200.0] {
            assert_eq!(value.resolve_query_vp(16.0, 200.0, 16.0, 800.0, 600.0,
                QueryContainerSizes { width: Some(width), ..Default::default() }), width / 100.0);
        }
    }

    #[test]
    fn widened_math_absent_bases_do_not_infect_compact_font_lengths() {
        let value = parse_math_length("calc(1em + 2px)");
        assert!(matches!(&value, CssLength::Calc(_)));
        for font in [16.0, 24.0, 16.0] {
            assert_eq!(value.resolve_vp(font, f32::INFINITY, f32::INFINITY,
                f32::INFINITY, f32::INFINITY), font + 2.0);
        }
        for source in ["calc(1em + 0% + 2px)", "calc(1em + (-1 * 0%) + 2px)"] {
            let value = parse_math_length(source);
            assert!(matches!(&value, CssLength::CalcExpr(_)), "{source}");
            assert!(value.has_percentage(), "{source}");
            assert!(value.resolve(16.0, f32::INFINITY, 16.0).is_nan(), "{source}");
            assert_eq!(value.resolve(24.0, 200.0, 16.0), 26.0);
        }
        let value = parse_math_length("calc(1em - 1em + 2px)");
        assert!(value.resolve(f32::INFINITY, 200.0, 16.0).is_nan());
        assert_eq!(value.resolve(16.0, 200.0, 16.0), 2.0);
        let value = parse_math_length("calc(-1 * 0%)");
        assert!(matches!(&value, CssLength::Percent(v) if *v == 0.0 && v.is_sign_negative()));
        assert!(value.resolve(16.0, f32::INFINITY, 16.0).is_nan());
    }

    #[test]
    fn math_subnormal_division_stays_compact_and_warm_contexts_stay_live() {
        for (source, unit_count) in [
            ("calc((3e-40em + 3e-40px + 3e-40%) / 3e-40)", 3),
            ("calc((3e-40vw + 3e-40px) / 3e-40)", 2),
        ] {
            let value = parse_math_length(source);
            let CssLength::Calc(coefficients) = &value else { panic!("not compact: {value:?}") };
            assert_eq!(coefficients.iter().filter(|v| **v != 0.0).count(), unit_count);
            assert!(coefficients.iter().all(|v| *v == 0.0 || *v == 1.0));
            let pointer = &**coefficients as *const [f32; 6];
            for _ in 0..8 {
                for (font, basis, viewport) in [(16.0, 200.0, 800.0), (24.0, 400.0, 1200.0)] {
                    let expected = if unit_count == 3 { font + 1.0 + basis / 100.0 }
                        else { viewport / 100.0 + 1.0 };
                    assert_eq!(value.resolve_vp(font, basis, 16.0, viewport, 600.0), expected);
                    let cold = parse_math_length(source);
                    assert_eq!(cold.resolve_vp(font, basis, 16.0, viewport, 600.0), expected);
                    assert_eq!(pointer, &**coefficients as *const [f32; 6]);
                }
            }
        }
        assert_eq!(parse_math_length("calc(3e-40px / 3e-40)"), CssLength::Px(1.0));
    }

    #[test]
    fn math_length_comparisons_keep_infectious_nan_in_warm_contexts() {
        for source in [
            "min(10px, calc(infinity * 1px - infinity * 1px))",
            "max(10px, calc(infinity * 1px - infinity * 1px))",
            "min(10px, calc(0px / 0))", "max(10px, calc(0px / 0))",
            "min(10px, calc(NaN * 1px))", "max(10px, calc(NaN * 1px))",
        ] {
            let value = parse_math_length(source);
            assert!(matches!(&value, CssLength::Min(_) | CssLength::Max(_)), "{source}");
            assert!(value.resolve(16.0, 200.0, 16.0).is_nan(), "{source}");
        }
        let value = parse_math_length("min(10px, calc(infinity * 1em))");
        let before = value.clone();
        for _ in 0..8 {
            assert_eq!(value.resolve(16.0, 200.0, 16.0), 10.0);
            assert!(value.resolve(0.0, 200.0, 16.0).is_nan());
            assert_eq!(value.resolve(32.0, 400.0, 16.0), 10.0);
        }
        assert_eq!(value, before);
        assert!(matches!(parse_math_length("min(2em, 10vw)"), CssLength::Min(_)));
        assert!(matches!(parse_math_length("max(2em, 10vw)"), CssLength::Max(_)));
    }

    #[test]
    fn math_comparisons_compact_finite_operands_without_censoring_nested_specials() {
        for (source, expected) in [
            ("min(calc(1e38em - 1e38em + 20px), 10px)", 10.0),
            ("max(calc(1e38em - 1e38em + 20px), 10px)", 20.0),
            ("calc(min(calc(1e38em - 1e38em + 20px), 10px) + 1px)", 11.0),
            ("calc(max(calc(1e38em - 1e38em + 20px), 10px) + 1px)", 21.0),
        ] {
            let value = parse_math_length(source);
            for font in [16.0, 24.0, 16.0] {
                assert_eq!(value.resolve(font, 200.0, 16.0), expected, "{source}");
            }
        }
        for (source, expected) in [
            ("calc(1px / min(calc(-1 * 0px), 0px))", f32::NEG_INFINITY),
            ("calc(1px / max(calc(-1 * 0px), 0px))", f32::INFINITY),
        ] {
            assert_eq!(parse_calc_number(source), Some(expected), "{source}");
        }
        let source = "calc(min(10px, calc(NaN * 1px)) / 1px)";
        let parsed = MathParser::parse(source, false).expect(source);
        assert!(parsed.node.resolve_vp(16.0, 200.0, 16.0, 800.0, 600.0).is_nan());
        assert_eq!(parse_calc_number(source), Some(0.0));
    }

    #[test]
    fn math_comparison_root_serialization_keeps_the_function_name() {
        for (source, expected) in [
            ("min(calc(100% - 10px), 50px)", "min(calc(100% + -10px), 50px)"),
            ("max(calc(100% - 10px), 50px)", "max(calc(100% + -10px), 50px)"),
        ] {
            let value = parse_math_length(source);
            assert!(matches!(&value, CssLength::Min(_) | CssLength::Max(_)));
            assert_eq!(crate::html::serialize_length(&value), expected);
        }
    }

    #[test]
    fn math_calc_single_argument_path_preserves_grouping_and_rejection() {
        assert_eq!(parse_calc_number("calc(calc(2 + 3) * 4)"), Some(20.0));
        assert_eq!(parse_calc_number("calc(1 / calc(-1 * 0))"), Some(f32::NEG_INFINITY));
        for source in ["calc()", "calc(1, 2)", "calc(1,)", "calc(1) 2", "calc(1 +)"] {
            assert_eq!(parse_calc_number(source), None, "{source}");
        }
    }
}

#[cfg(test)]
mod integer_saturation_math_tests {
    use super::*;

    #[test]
    fn calculated_integers_saturate_infinite_final_results() {
        for source in ["calc(infinity)", "calc(1 / 0)", "round(infinity)", "calc(1e38 * 1e38)"] {
            assert_eq!(parse_css_integer(source), Some(i32::MAX), "{source}");
            assert_eq!(parse_positive_integer(source), Some(i32::MAX), "{source}");
        }
        for source in ["calc(-infinity)", "calc(-1 / 0)", "calc(-1e38 * 1e38)"] {
            assert_eq!(parse_css_integer(source), Some(i32::MIN), "{source}");
            assert_eq!(parse_positive_integer(source), Some(1), "{source}");
        }
        for (source, expected) in [
            ("min(infinity, 7.5)", 8),
            ("max(-infinity, -1.5)", -1),
            ("calc(infinity / infinity)", 0),
            ("calc(infinity - infinity)", 0),
            ("calc(1 / infinity)", 0),
        ] {
            assert_eq!(parse_css_integer(source), Some(expected), "{source}");
        }
        for source in ["infinity", "-infinity", "1.5", "calc(infinity * 1px)", "calc(infinity +)"] {
            assert_eq!(parse_css_integer(source), None, "{source}");
        }
    }

    #[test]
    fn infinite_integer_math_compiles_once_to_typed_values() {
        use crate::css::properties::PropertyId;
        for (source, expected) in [("calc(infinity)", i32::MAX), ("calc(-infinity)", i32::MIN)] {
            for (id, name) in [(PropertyId::Order, "order"), (PropertyId::ZIndex, "z-index")] {
                let compiled = crate::css::rule::pre_parse_value(id, source);
                assert!(matches!(compiled, CssValue::Integer(value) if value == expected), "{name}: {compiled:?}");
                let mut style = ComputedStyle::default();
                crate::css::apply_property(&mut style, name, "7");
                crate::css::apply::apply_css_value(&mut style, id, &compiled);
                let actual = if id == PropertyId::Order { style.layout.order } else { style.box_.z_index };
                assert_eq!(actual, expected, "{name}: {source}");
                if id == PropertyId::ZIndex { assert!(!style.box_.z_index_is_auto); }
            }
        }
        assert!(crate::css::supports::declaration_value(PropertyId::Widows, "calc(infinity)"));
        assert!(crate::css::supports::declaration_value(PropertyId::Widows, "calc(-infinity)"));
    }
}

#[cfg(test)]
mod integer_precision_boundary_tests {
    use super::*;

    #[test]
    fn calculated_integer_rounding_does_not_narrow_through_f32() {
        for (source, expected) in [
            ("calc(16777216 + 1)", 16777217),
            ("calc(-16777216 - 1)", -16777217),
            ("calc(16777216 + .5)", 16777217),
            ("calc(16777216 + .25)", 16777216),
            ("calc(-16777216 - .75)", -16777217),
            ("calc(-16777216 - 1.5)", -16777217),
            ("calc(2147483520 + 126)", i32::MAX - 1),
            ("calc(2147483520 + 126.5)", i32::MAX),
            ("calc(2147483520 + 129)", i32::MAX),
            ("calc(-2147483520 - 127)", i32::MIN + 1),
            ("calc(-2147483520 - 127.5)", i32::MIN + 1),
            ("calc(-2147483520 - 128)", i32::MIN),
            ("calc(-2147483520 - 129)", i32::MIN),
        ] {
            assert_eq!(parse_css_integer(source), Some(expected), "{source}");
            assert_eq!(parse_positive_integer(source), Some(expected.max(1)), "{source}");
        }
        // The public number API still has its documented f32 output boundary.
        assert_eq!(parse_calc_number("calc(16777216 + 1)"), Some(16777216.0));
        for source in ["16777217.0", "16777216 + 1", "calc(16777216 + 1px)",
            "calc(16777216 +)", "calc(16777216 + 1) junk"]
        {
            assert_eq!(parse_css_integer(source), None, "{source}");
        }
    }

    #[test]
    fn precise_integer_math_compiles_once_and_reapplies_typed_values() {
        use crate::css::properties::PropertyId;
        for (id, name) in [(PropertyId::Order, "order"), (PropertyId::ZIndex, "z-index")] {
            let values = [
                ("calc(16777216 + 1)", 16777217),
                ("calc(-16777216 - 1.5)", -16777217),
                ("calc(2147483520 + 126)", i32::MAX - 1),
            ].map(|(source, expected)| {
                let compiled = crate::css::rule::pre_parse_value(id, source);
                assert!(matches!(&compiled, CssValue::Integer(value) if *value == expected),
                    "{name}: {source}: {compiled:?}");
                (compiled, expected)
            });
            let mut style = ComputedStyle::default();
            for _ in 0..3 {
                for (compiled, expected) in &values {
                    crate::css::apply::apply_css_value(&mut style, id, compiled);
                    let actual = if id == PropertyId::Order { style.layout.order } else { style.box_.z_index };
                    assert_eq!(actual, *expected, "{name}");
                    if id == PropertyId::ZIndex { assert!(!style.box_.z_index_is_auto); }
                }
            }
            crate::css::apply_property(&mut style, name, "calc(1px)");
            let actual = if id == PropertyId::Order { style.layout.order } else { style.box_.z_index };
            assert_eq!(actual, i32::MAX - 1, "invalid dimension replaced {name}");
        }
    }

    #[test]
    fn context_free_integer_conversion_does_not_manufacture_a_relative_basis() {
        for (source, negative) in [("calc((1em + 10vw) / 1px)", false),
            ("calc((0px - 1em - 10vw) / 1px)", true)]
        {
            assert_eq!(parse_css_integer(source), None, "{source}");
            let parsed = MathParser::parse(source, false).expect(source);
            assert_eq!(parsed.dimension, NUMBER);
            assert!(!context_independent(&parsed.node));
            for (font, viewport) in [(16.0, 800.0), (24.0, 1200.0), (16.0, 800.0)] {
                let expected = font + viewport / 10.0;
                let expected = if negative { -expected } else { expected };
                assert_eq!(parsed.node.resolve_vp(font, 200.0, 20.0, viewport, 600.0), expected);
                assert_eq!(parse_css_integer(source), None, "stale context escaped: {source}");
            }
        }
    }
}

#[cfg(test)]
mod literal_integer_range_tests {
    use super::*;

    #[test]
    fn oversized_literal_integers_saturate_without_float_rounding() {
        for (source, expected) in [
            ("2147483647", i32::MAX), ("2147483646", i32::MAX - 1),
            ("2147483648", i32::MAX), ("+2147483648", i32::MAX),
            ("-2147483648", i32::MIN), ("-2147483649", i32::MIN),
            ("999999999999999999999999999999999999999999999999999", i32::MAX),
            ("-999999999999999999999999999999999999999999999999999", i32::MIN),
        ] {
            assert_eq!(parse_css_integer(source), Some(expected), "{source}");
        }
        assert_eq!(parse_positive_integer("2147483648"), Some(i32::MAX));
        assert_eq!(parse_positive_integer("-2147483649"), None);
        assert_eq!(parse_css_integer(&"9".repeat(4096)), Some(i32::MAX));
        assert_eq!(parse_css_integer(&format!("-{}", "9".repeat(4096))), Some(i32::MIN));
    }

    #[test]
    fn overflowing_prefixes_cannot_bypass_integer_token_validation() {
        for source in [
            "2147483648.0", "2147483648e0", "2147483648E0", "2147483648%",
            "2147483648px", r"2147483648\70 x", "2147483648junk", "2147483648 1",
            "2147483648/**/px", "-2147483649junk", "9999999999999999999999999+1",
            "9999999999999999999999999.5", "9999999999999999999999999e+", "+", "-",
        ] {
            assert_eq!(parse_css_integer(source), None, "{source}");
        }
    }

    #[test]
    fn oversized_literals_keep_compiled_integer_values_and_invalid_fallbacks() {
        use crate::css::properties::PropertyId;
        for (id, name) in [(PropertyId::Order, "order"), (PropertyId::ZIndex, "z-index")] {
            let compiled = crate::css::rule::pre_parse_value(id, "2147483648");
            assert!(matches!(compiled, CssValue::Integer(i32::MAX)), "{name}: {compiled:?}");
            let mut style = ComputedStyle::default();
            crate::css::apply::apply_css_value(&mut style, id, &compiled);
            assert_eq!(if id == PropertyId::Order { style.layout.order } else { style.box_.z_index }, i32::MAX);
            crate::css::apply_property(&mut style, name, "7");
            crate::css::apply_property(&mut style, name, "2147483648junk");
            assert_eq!(if id == PropertyId::Order { style.layout.order } else { style.box_.z_index }, 7);
        }
    }
}

#[cfg(test)]
mod logical_viewport_tests {
    use super::*;

    fn find<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        fn search<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
            node.children.iter().find_map(|child| search(child, id))
        }
        search(node, id).expect(id)
    }

    fn cascade(doc: &mut Document, width: f32, height: f32) {
        doc.stylesheet.rebuild_index();
        crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
            ComputedStyle::INITIAL_FONT_SIZE_PX, width, height, 0, false);
    }

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.00001, "{actual} != {expected}");
    }

    #[test]
    fn logical_viewport_units_retain_identity_and_do_not_borrow_container_axes() {
        for (unit, inline) in [("vi", true), ("vb", false), ("svi", true), ("svb", false),
            ("lvi", true), ("lvb", false), ("dvi", true), ("dvb", false)] {
            let literal = parse_length_checked(&format!("10{unit}")).unwrap();
            let CssLength::LogicalViewport(_, typed) = &literal else { panic!("{unit}"); };
            assert_eq!(typed.as_css_str(), unit);
            let expression = parse_length_checked(&format!("calc(10{unit} + 1px)")).unwrap();
            for axes in [ViewportAxes::Horizontal, ViewportAxes::Vertical] {
                for fallback_vertical in [false, true] {
                    let query = QueryContainerSizes { inline: Some(999.0), block: Some(777.0),
                        fallback_vertical, ..Default::default() };
                    let expected = if inline != (axes == ViewportAxes::Vertical) { 80.0 } else { 60.0 };
                    close(literal.resolve_query_vp_in(20.0, 0.0, 16.0, 800.0, 600.0, query, axes), expected);
                    close(expression.resolve_query_vp_in(20.0, 0.0, 16.0, 800.0, 600.0, query, axes), expected + 1.0);
                }
            }
            close(literal.resolve_vp(20.0, 0.0, 16.0, 800.0, 600.0), if inline {80.0} else {60.0});
        }
    }

    #[test]
    fn logical_viewport_cascade_freezes_inherited_axes_but_not_custom_tokens() {
        let html = "<style>#parent{writing-mode:horizontal-tb;padding-left:10vi;font-size:2vi;--size:10vi}#child{writing-mode:vertical-rl;padding-left:inherit;font-size:inherit;width:var(--size);opacity:calc(1vi / 100px)}#child::before{content:'x';writing-mode:horizontal-tb;width:10vi;font-size:2vi}#vertical{writing-mode:vertical-rl;font-size:2vi;width:calc(10svi + 10lvb + 1dvi)}</style><div id=parent><div id=child></div></div><div id=vertical></div>";
        let mut doc = crate::parse_html(html);
        for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
            cascade(&mut doc, width, height);
            let mut cold = crate::parse_html(html);
            cascade(&mut cold, width, height);
            for id in ["parent", "child", "vertical"] {
                assert_eq!(find(&doc.root, id).style.as_ref(), find(&cold.root, id).style.as_ref());
            }
            let child = &find(&doc.root, "child").style;
            close(child.spacing.padding_left.resolve_vp(20.0, width, 16.0, width, height), width / 10.0);
            close(child.box_.width.resolve_vp(20.0, width, 16.0, width, height), height / 10.0);
            close(child.font_size_px(20.0, 16.0), width / 50.0);
            close(child.effects.opacity, height / 10000.0);
            let pseudo = child.before_style.as_ref().unwrap();
            close(pseudo.box_.width.resolve_vp(20.0, width, 16.0, width, height), width / 10.0);
            close(pseudo.font_size_px(20.0, 16.0), width / 50.0);
            let vertical = &find(&doc.root, "vertical").style;
            close(vertical.font_size_px(20.0, 16.0), height / 50.0);
            close(vertical.box_.width.resolve_vp(20.0, width, 16.0, width, height), height * 0.11 + width * 0.1);
        }
    }

    #[test]
    fn logical_viewport_registered_values_use_box_axes_and_independent_initials() {
        let mut doc = crate::parse_html("<style>@property --size{syntax:'<length>';inherits:false;initial-value:1vw}@property --dependent{syntax:'<length>';inherits:false;initial-value:1vi}#value{writing-mode:vertical-rl;--size:10vi;width:var(--size)}#reset{writing-mode:vertical-rl;--size:initial;width:var(--size)}</style><div id=value></div><div id=reset></div>");
        assert!(!doc.stylesheet.registered_properties.contains_key("--dependent"),
            "logical viewport units depend on the CSS writing-mode property");
        for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
            cascade(&mut doc, width, height);
            assert_eq!(find(&doc.root, "value").style.box_.width, CssLength::Px(height / 10.0));
            assert_eq!(find(&doc.root, "reset").style.box_.width, CssLength::Px(width / 100.0));
        }
    }

    #[test]
    fn logical_viewport_raw_unit_binding_preserves_tokens_and_numeric_spelling() {
        fn bind(source: &str) -> std::borrow::Cow<'_, str> {
            super::super::syntax::rewrite_dimension_units(source, |unit|
                LogicalViewportUnit::from_css_str(unit).map(|unit| unit.physical_unit(ViewportAxes::Vertical)))
        }
        let unchanged = "auto calc(1vw + 2px) url(1vi.png) '2vb'";
        assert!(matches!(bind(unchanged), std::borrow::Cow::Borrowed(value) if value == unchanged));
        let source = "url(1vi.png) '2vb' calc(1e-2vi + 2SVB) /* 3vi */ -0dvi 1e999lvi";
        assert_eq!(bind(source), "url(1vi.png) '2vb' calc(1e-2vh + 2vw) /* 3vi */ -0vh 1e999vh");
        assert_eq!(bind("3v\\69"), "3vh");
        assert_eq!(bind("calc(2dvb + 1%)"), "calc(2vw + 1%)");
    }

    #[test]
    fn logical_viewport_mask_and_border_image_sources_freeze_inherited_axes() {
        let html = "<style>#parent{writing-mode:horizontal-tb;border-image-width:calc(1vi + 5%);border-image-outset:1vb;mask-size:10vi 10vb;mask-position:1vi 1vb;--size:10vi 10vb;--position:1vi 1vb}#child{writing-mode:vertical-rl;border-image-width:inherit;border-image-outset:inherit;mask-size:inherit;mask-position:inherit}#own{writing-mode:vertical-rl;border-image-width:calc(1vi + 5%);border-image-outset:1vb;mask-size:var(--size);mask-position:var(--position)}</style><div id=parent><div id=child></div><div id=own></div></div>";
        let mut doc = crate::parse_html(html);
        for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
            cascade(&mut doc, width, height);
            let mut cold = crate::parse_html(html);
            cascade(&mut cold, width, height);
            for id in ["parent", "child", "own"] {
                assert_eq!(find(&doc.root, id).style.as_ref(), find(&cold.root, id).style.as_ref());
            }
            let inherited = &find(&doc.root, "child").style;
            let own = &find(&doc.root, "own").style;
            assert_eq!(inherited.border.border_image_width, "calc(1vw + 5%)");
            assert_eq!(inherited.border.border_image_outset, "1vh");
            assert_eq!(inherited.rare().mask_size, "10vw 10vh");
            assert_eq!(inherited.rare().mask_position, "1vw 1vh");
            assert_eq!(own.border.border_image_width, "calc(1vh + 5%)");
            assert_eq!(own.border.border_image_outset, "1vw");
            assert_eq!(own.rare().mask_size, "10vh 10vw");
            assert_eq!(own.rare().mask_position, "1vh 1vw");
        }
        let mutation = "#parent{writing-mode:vertical-rl}#own{mask-size:initial;mask-position:unset;border-image-width:initial;border-image-outset:unset}";
        doc.stylesheet.parse_and_add_author(mutation);
        cascade(&mut doc, 800.0, 600.0);
        let inherited = &find(&doc.root, "child").style;
        assert_eq!(inherited.rare().mask_size, "10vh 10vw");
        assert_eq!(inherited.border.border_image_outset, "1vw");
        let own = &find(&doc.root, "own").style;
        let initial = ComputedStyle::default();
        assert_eq!(own.rare().mask_size, initial.rare().mask_size);
        assert_eq!(own.rare().mask_position, initial.rare().mask_position);
        assert_eq!(own.border.border_image_width, initial.border.border_image_width);
        assert_eq!(own.border.border_image_outset, initial.border.border_image_outset);
    }

    #[test]
    fn logical_viewport_transform_matrices_follow_mutated_axes_without_mutating_ast() {
        let parsed = crate::css::parse_css_transform_checked("translate(calc(10vi + 1px),10vb)").unwrap();
        let mut style = ComputedStyle::default();
        style.effects.css_transform = parsed.clone();
        let context = TransformCtx { font_px:20.0, root_font_px:16.0, viewport_w:800.0, viewport_h:600.0 };
        for (mode, x, y) in [(WritingMode::HorizontalTB, 81.0, 60.0),
            (WritingMode::VerticalRL, 61.0, 80.0), (WritingMode::SidewaysLR, 61.0, 80.0),
            (WritingMode::HorizontalTB, 81.0, 60.0)] {
            style.text.writing_mode = mode;
            let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(&style, 200.0, 100.0, &context);
            close(matrix[4], x); close(matrix[5], y);
            assert_eq!(style.effects.css_transform, parsed);
        }
        style.effects.css_transform = crate::css::parse_css_transform_checked("scale(2)").unwrap();
        style.rare_mut().transform_origin = Some(std::sync::Arc::new(
            crate::css::transform_parse::parse_transform_origin_checked("10vi 10vb").unwrap()));
        for (mode, x, y) in [(WritingMode::HorizontalTB, -80.0, -60.0),
            (WritingMode::VerticalLR, -60.0, -80.0), (WritingMode::HorizontalTB, -80.0, -60.0)] {
            style.text.writing_mode = mode;
            let matrix = crate::renderer::display_list_builder::compute_transform_matrix(
                &style, &Rect::new(0.0, 0.0, 200.0, 100.0), &context);
            close(matrix[4], x); close(matrix[5], y);
        }
    }

    #[test]
    fn logical_viewport_transform_inheritance_and_snapshots_keep_originating_axes() {
        let html = "<style>#parent{writing-mode:horizontal-tb;transform:translate(10vi,2vb);transform-origin:10vi 2vb;--move:translate(10vi,2vb)}#child{writing-mode:vertical-rl;transform:inherit;transform-origin:inherit}#own{writing-mode:vertical-rl;transform:var(--move);transform-origin:10vi 2vb}</style><div id=parent><div id=child></div><div id=own></div></div>";
        let mut doc = crate::parse_html(html);
        for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
            cascade(&mut doc, width, height);
            let mut cold = crate::parse_html(html);
            cascade(&mut cold, width, height);
            for (id, x, y) in [("parent", width / 10.0, height / 50.0),
                ("child", width / 10.0, height / 50.0), ("own", height / 10.0, width / 50.0)] {
                let style = &find(&doc.root, id).style;
                assert_eq!(style.as_ref(), find(&cold.root, id).style.as_ref());
                let context = TransformCtx { font_px:20.0, root_font_px:16.0,
                    viewport_w:width, viewport_h:height };
                let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(style, 200.0, 100.0, &context);
                close(matrix[4], x); close(matrix[5], y);
                let origin = style.rare().transform_origin.as_ref().unwrap();
                close(origin.x.resolve_vp(20.0, 200.0, 16.0, width, height), x);
                close(origin.y.resolve_vp(20.0, 100.0, 16.0, width, height), y);
                let snapshot = crate::types::animation_helpers::extract_animation_style_for(style, |name| name == "transform");
                let mut restored = ComputedStyle::default();
                restored.text.writing_mode = style.text.writing_mode;
                crate::css::apply_property(&mut restored, "transform", &snapshot["transform"]);
                let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(&restored, 200.0, 100.0, &context);
                close(matrix[4], x); close(matrix[5], y);
            }
        }
        assert!(doc.stylesheet.rules.iter().any(|rule| rule.declarations.get("transform")
            .is_some_and(|value| value == "translate(10vi,2vb)")));
        let mutation = "#parent{writing-mode:vertical-rl}#own{writing-mode:horizontal-tb}";
        doc.stylesheet.parse_and_add_author(mutation);
        cascade(&mut doc, 800.0, 600.0);
        let mut cold = crate::parse_html(html);
        cold.stylesheet.parse_and_add_author(mutation);
        cascade(&mut cold, 800.0, 600.0);
        let context = TransformCtx { font_px:20.0, root_font_px:16.0, viewport_w:800.0, viewport_h:600.0 };
        for (id, x) in [("parent", 60.0), ("child", 60.0), ("own", 80.0)] {
            let style = &find(&doc.root, id).style;
            assert_eq!(style.as_ref(), find(&cold.root, id).style.as_ref());
            let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(style, 200.0, 100.0, &context);
            close(matrix[4], x);
        }
    }
}

#[cfg(test)]
mod deferred_opacity_tests {
    use super::*;
    use crate::css::properties::PropertyId;

    fn find<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        fn search<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
            node.children.iter().find_map(|child| search(child, id))
        }
        search(node, id).expect(id)
    }

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.000001, "{actual} != {expected}");
    }

    fn full(doc: &mut Document, width: f32, height: f32) {
        doc.stylesheet.rebuild_index();
        crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
            ComputedStyle::INITIAL_FONT_SIZE_PX, width, height, 0, false);
        crate::css::clear_cascade_dirty(&mut doc.root);
        crate::css::clear_descendant_dirty(&mut doc.root);
    }

    #[test]
    fn opacity_compiled_ast_reuses_font_root_viewport_and_percentage_contexts() {
        for (source, expected) in [
            ("calc(1em / 100px)", [0.2, 0.4, 0.2]),
            ("calc(1rem / 100px)", [0.1, 0.2, 0.1]),
            ("calc(1vw / 100px)", [0.08, 0.12, 0.08]),
            ("calc((1em / 1px) * 1%)", [0.2, 0.4, 0.2]),
        ] {
            let value = crate::css::rule::pre_parse_value(PropertyId::Opacity, source);
            let CssValue::OpacityCalculation(original, _) = &value else { panic!("{source}: {value:?}"); };
            assert!(crate::css::supports::declaration_value(PropertyId::Opacity, source));
            for (index, (font, root, width)) in [(20.0, 10.0, 800.0),
                (40.0, 20.0, 1200.0), (20.0, 10.0, 800.0)].into_iter().enumerate() {
                let mut style = ComputedStyle::default();
                crate::css::apply::apply_css_value(&mut style, PropertyId::Opacity, &value);
                assert!(std::sync::Arc::ptr_eq(original,
                    &style.rare().calculated_opacity.as_ref().unwrap().0));
                crate::css::apply::finalize_calculated_scalars(&mut style,
                    font, root, width, 600.0, QueryContainerSizes::default());
                close(style.effects.opacity, expected[index]);
                assert!(style.rare().calculated_opacity.is_none());
            }
        }
    }

    #[test]
    fn opacity_math_clamps_once_and_censors_only_the_completed_value() {
        for (source, expected) in [
            ("calc(1em / 0px)", 1.0), ("calc(-1em / 0px)", 0.0),
            ("calc(0em / 0px)", 0.0),
            ("calc((1em / 0px) - (1em / 0px))", 0.0),
            ("calc((2 * 1em / 1px) - 39.5)", 0.5),
            ("calc(1 / (0px / -1em))", 0.0),
            ("calc((1e38 * 10 / 10) / 1e38 - .5)", 0.5),
            ("calc(infinity * 1%)", 1.0), ("calc(NaN)", 0.0),
            ("200%", 1.0), ("-50%", 0.0),
        ] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "opacity", source);
            crate::css::apply::finalize_calculated_scalars(&mut style,
                20.0, 16.0, 800.0, 600.0, QueryContainerSizes::default());
            close(style.effects.opacity, expected);
            if expected == 0.0 { assert!(!style.effects.opacity.is_sign_negative(), "{source}"); }
        }
        let value = crate::css::rule::pre_parse_value(PropertyId::Opacity, "calc(1em / 1em)");
        for (font, expected) in [(0.0, 0.0), (20.0, 1.0), (0.0, 0.0)] {
            let mut style = ComputedStyle::default();
            crate::css::apply::apply_css_value(&mut style, PropertyId::Opacity, &value);
            crate::css::apply::finalize_calculated_scalars(&mut style,
                font, 16.0, 800.0, 600.0, QueryContainerSizes::default());
            close(style.effects.opacity, expected);
        }
    }

    #[test]
    fn opacity_invalid_types_preserve_pending_winner_and_valid_overrides_clear_it() {
        for invalid in ["calc(1em)", "calc(.25 + 25%)", "calc(1em + 1)",
            "calc(1em / 100px) junk", "NaN", "1px"] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "opacity", "calc(1em / 100px)");
            crate::css::apply_property(&mut style, "opacity", invalid);
            assert!(style.rare().calculated_opacity.is_some(), "{invalid}");
            assert!(!crate::css::supports::declaration_value(PropertyId::Opacity, invalid), "{invalid}");
            crate::css::apply::finalize_calculated_scalars(&mut style,
                20.0, 16.0, 800.0, 600.0, QueryContainerSizes::default());
            close(style.effects.opacity, 0.2);
        }
        for (source, expected) in [(".7", 0.7), ("25%", 0.25), ("initial", 1.0), ("unset", 1.0)] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "opacity", "calc(1em / 100px)");
            crate::css::apply_property(&mut style, "opacity", source);
            assert!(style.rare().calculated_opacity.is_none(), "{source}");
            close(style.effects.opacity, expected);
        }
    }

    #[test]
    fn opacity_cascade_final_fonts_variables_inheritance_and_pseudos_match_cold() {
        let html = "<html><style>html{font-size:20px}#source{opacity:calc((1em / 100px) + (1rem / 200px) + (1vw / 100px));font-size:20px}#child{font-size:3px;opacity:inherit}#variable{--alpha:calc(1em / 100px);opacity:var(--alpha);font-size:30px}#source::before{content:'x';opacity:calc(1em / 100px);font-size:10px}#hover:hover{opacity:calc(1em / 100px)}</style><body><div id=source><div id=child></div></div><div id=variable></div><div id=hover style='font-size:40px'></div></body></html>";
        let mut doc = crate::parse_html(html);
        for width in [800.0, 1200.0, 800.0] {
            full(&mut doc, width, 600.0);
            let mut cold = crate::parse_html(html);
            full(&mut cold, width, 600.0);
            for id in ["source", "child", "variable", "hover"] {
                assert_eq!(find(&doc.root, id).style.as_ref(), find(&cold.root, id).style.as_ref(), "{id}");
            }
            close(find(&doc.root, "source").style.effects.opacity, 0.3 + width / 10000.0);
            close(find(&doc.root, "child").style.effects.opacity, 0.3 + width / 10000.0);
            close(find(&doc.root, "variable").style.effects.opacity, 0.3);
            close(find(&doc.root, "source").style.before_style.as_ref().unwrap().effects.opacity, 0.1);
            close(find(&doc.root, "hover").style.hover_style.as_ref().unwrap().effects.opacity, 0.4);
        }
    }

    #[test]
    fn opacity_rollback_copy_restores_pending_ast_and_clears_replaced_ast() {
        let mut snapshot = ComputedStyle::default();
        crate::css::apply_property(&mut snapshot, "opacity", "calc(1em / 100px)");
        let original = snapshot.rare().calculated_opacity.as_ref().unwrap().0.clone();
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "opacity", ".9");
        crate::css::inherit::copy_property_from_style(&mut style, &snapshot, "opacity");
        assert!(std::sync::Arc::ptr_eq(&original,
            &style.rare().calculated_opacity.as_ref().unwrap().0));
        crate::css::apply::finalize_calculated_scalars(&mut style,
            30.0, 16.0, 800.0, 600.0, QueryContainerSizes::default());
        close(style.effects.opacity, 0.3);

        crate::css::apply_property(&mut snapshot, "opacity", ".6");
        crate::css::apply_property(&mut style, "opacity", "calc(1em / 100px)");
        crate::css::inherit::copy_property_from_style(&mut style, &snapshot, "opacity");
        assert!(style.rare().calculated_opacity.is_none());
        crate::css::apply::finalize_calculated_scalars(&mut style,
            90.0, 16.0, 800.0, 600.0, QueryContainerSizes::default());
        close(style.effects.opacity, 0.6);
    }

    #[test]
    fn opacity_layer_rollback_and_important_reset_preserve_computed_inheritance() {
        let doc = crate::parse_html("<style>@layer base,override;@layer base{#a{opacity:calc(1em / 100px)}}@layer override{#a{opacity:.9;opacity:revert-layer}}#a{font-size:30px}#b{opacity:inherit;font-size:2px}#initial{opacity:calc(1em / 100px);opacity:initial}#unset{opacity:calc(1em / 100px);opacity:unset}#revert{opacity:calc(1em / 100px);opacity:revert}#invalid{--bad:1px;opacity:.4;opacity:var(--bad)}#important{opacity:calc(1em / 100px)!important;font-size:25px}</style><div id=a><div id=b></div></div><div id=initial></div><div id=unset></div><div id=revert></div><div id=invalid></div><div id=important style='opacity:.8'></div>");
        close(find(&doc.root, "a").style.effects.opacity, 0.3);
        close(find(&doc.root, "b").style.effects.opacity, 0.3);
        close(find(&doc.root, "initial").style.effects.opacity, 1.0);
        close(find(&doc.root, "unset").style.effects.opacity, 1.0);
        close(find(&doc.root, "revert").style.effects.opacity, 1.0);
        close(find(&doc.root, "invalid").style.effects.opacity, 1.0);
        close(find(&doc.root, "important").style.effects.opacity, 0.25);
        for id in ["a", "b", "initial", "unset", "revert", "invalid", "important"] {
            assert!(find(&doc.root, id).style.rare().calculated_opacity.is_none());
        }
    }

    #[test]
    fn opacity_viewport_metadata_marks_only_dependent_subtrees() {
        let html = "<style>#value{opacity:calc(1vw / 100px)}#value::after{content:'x';opacity:calc(1vw / 50px)}</style><div id=value></div><div id=stable></div>";
        let mut doc = crate::parse_html(html);
        let mut previous = (800.0, 600.0);
        full(&mut doc, previous.0, previous.1);
        for current in [(1200.0, 600.0), (800.0, 600.0)] {
            let stable = find(&doc.root, "stable").style.clone();
            assert!(!crate::css::mark_viewport_style_subjects(&mut doc.root, previous, previous));
            assert!(crate::css::mark_viewport_style_subjects(&mut doc.root, previous, current));
            let root_font = doc.root_font_px();
            crate::css::apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
                None, root_font, current.0, current.1, 0, false,
                &std::collections::HashSet::new(), 0, 0, "",
                &crate::css::view_transition::INACTIVE_SELECTOR_STATE);
            crate::css::clear_cascade_dirty(&mut doc.root);
            crate::css::clear_descendant_dirty(&mut doc.root);
            let mut cold = crate::parse_html(html);
            full(&mut cold, current.0, current.1);
            assert_eq!(find(&doc.root, "value").style.as_ref(), find(&cold.root, "value").style.as_ref());
            close(find(&doc.root, "value").style.effects.opacity, current.0 / 10000.0);
            assert!(std::sync::Arc::ptr_eq(&stable, &find(&doc.root, "stable").style));
            previous = current;
        }
    }

    #[test]
    fn opacity_container_settlement_updates_value_inheritance_pseudo_and_hover() {
        let doc = crate::parse_html("<style>#container{container-type:size}#a{opacity:calc(10cqw / 100px)}#a:hover{opacity:calc(5cqw / 100px)}#a::before{content:'x';opacity:calc(1cqh / 100px)}#b{opacity:inherit;font-size:2px}</style><div id=container><div id=a><div id=b></div></div></div>");
        let parent = find(&doc.root, "container");
        for width in [200.0, 400.0, 200.0] {
            let mut node = find(&doc.root, "a").clone();
            let entry = crate::css::container::ContainerEntry { scroll_state: None,
                width, height:300.0, container_type:parent.style.container_type,
                name:String::new(), style:parent.style.clone(), attrs: parent.attributes.clone(),
            };
            crate::css::container::apply_container_cascade_tree(&mut node, &doc.stylesheet,
                &[entry], &[], 0, 1, 0, 1, ComputedStyle::INITIAL_FONT_SIZE_PX,
                800.0, 600.0, 0, false);
            close(node.style.effects.opacity, width / 1000.0);
            close(find(&node, "b").style.effects.opacity, width / 1000.0);
            close(node.style.before_style.as_ref().unwrap().effects.opacity, 0.03);
            close(node.style.hover_style.as_ref().unwrap().effects.opacity, width / 2000.0);
        }
    }
}

#[cfg(test)]
mod deferred_integer_tests {
    use super::*;
    use crate::css::properties::PropertyId;

    fn find<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        if node.attributes.get("id").is_some_and(|value| value == id) { return node; }
        fn search<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
            node.children.iter().find_map(|child| search(child, id))
        }
        search(node, id).expect(id)
    }

    #[test]
    fn compiled_integer_ast_reuses_changed_length_context_without_f32_roundtrip() {
        for source in ["calc(16777216 + (1em / 1px))",
            "calc(16777216 + (1rem / 1px))",
            "calc(16777216 + (1vw / 1px))",
            "calc(16777216 + (1cqi / 1px))"]
        {
            let value = crate::css::rule::pre_parse_value(PropertyId::Order, source);
            let CssValue::IntegerCalculation(original) = &value else { panic!("{source}: {value:?}"); };
            for basis in [1.0, 3.0, 1.0] {
                let mut style = ComputedStyle::default();
                crate::css::apply::apply_css_value(&mut style, PropertyId::Order, &value);
                assert!(std::sync::Arc::ptr_eq(original, style.rare().calculated_order.as_ref().unwrap()));
                crate::css::apply::finalize_calculated_integers(&mut style,
                    basis, basis, basis * 100.0, 600.0,
                    QueryContainerSizes { inline: Some(basis * 100.0), ..Default::default() });
                assert_eq!(style.layout.order, 16777216 + basis as i32, "{source}");
                assert!(style.rare().calculated_order.is_none());
            }
        }
    }

    #[test]
    fn deferred_integer_type_checks_overrides_and_top_level_special_values() {
        for source in ["calc(1em)", "calc(1em + 1)", "calc(1em / 1px) junk"] {
            assert!(matches!(crate::css::rule::pre_parse_value(PropertyId::Order, source), CssValue::Raw(_)), "{source}");
        }
        // Font-metric math is valid, as in Chrome 155; layout measures it.
        for source in ["calc(1ch / 1px)", "calc(1cap / 1px)", "calc(1lh / 1px)"] {
            assert!(matches!(crate::css::rule::pre_parse_value(PropertyId::Order, source), CssValue::IntegerCalculation(_)), "{source}");
        }
        for (source, expected) in [("calc(1em / 0px)", i32::MAX),
            ("calc(-1em / 0px)", i32::MIN), ("calc(0em / 0px)", 0),
            ("calc((0px - 1em) / 2px)", 0)] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "order", source);
            crate::css::apply_property(&mut style, "order", "calc(1px)");
            assert!(style.rare().calculated_order.is_some(), "invalid override: {source}");
            crate::css::apply::finalize_calculated_integers(&mut style,
                1.0, 20.0, 800.0, 600.0, QueryContainerSizes::default());
            assert_eq!(style.layout.order, expected, "{source}");
        }
        for (name, replacement) in [("order", "7"), ("order", "initial"),
            ("order", "unset"), ("z-index", "auto"), ("z-index", "initial")] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, name, "calc(1em / 1px)");
            crate::css::apply_property(&mut style, name, replacement);
            assert!(style.rare().calculated_order.is_none());
            assert!(style.rare().calculated_z_index.is_none());
        }
    }

    #[test]
    fn deferred_integer_all_resolvable_axes_and_zero_font_use_real_context() {
        let query = QueryContainerSizes { width:Some(300.0), height:Some(500.0),
            inline:Some(500.0), block:Some(300.0), fallback_vertical:true };
        for (unit, expected) in [("em", 23), ("rem", 19), ("vw", 8), ("vh", 6),
            ("vmin", 6), ("vmax", 8), ("cqw", 3), ("cqh", 5),
            ("cqi", 5), ("cqb", 3), ("cqmin", 3), ("cqmax", 5)] {
            let source = format!("calc(1{unit} / 1px)");
            let value = crate::css::rule::pre_parse_value(PropertyId::Order, &source);
            assert!(matches!(value, CssValue::IntegerCalculation(_)), "{source}: {value:?}");
            let mut style = ComputedStyle::default();
            crate::css::apply::apply_css_value(&mut style, PropertyId::Order, &value);
            crate::css::apply::finalize_calculated_integers(&mut style,
                23.0, 19.0, 800.0, 600.0, query);
            assert_eq!(style.layout.order, expected, "{source}");
        }
        for (source, expected) in [("calc(1em / 1px)", 0),
            ("calc(1em / 0em)", 0), ("calc((1em / 1px) + .5)", 1),
            ("calc((1em / 1px) - .5)", 0)] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "order", source);
            crate::css::apply::finalize_calculated_integers(&mut style,
                0.0, 19.0, 800.0, 600.0, query);
            assert_eq!(style.layout.order, expected, "{source}");
        }
    }

    #[test]
    fn cascade_integer_uses_final_font_root_viewport_and_computed_inheritance() {
        let mut doc = crate::parse_html(r#"<html><style>
            html { font-size:20px }
            #parent { order:calc(1em / 1px); z-index:calc(1rem / 1px); font-size:30px }
            #child { font-size:7px; order:inherit; z-index:inherit }
            #viewport { order:calc((1em + 1rem + 10vw) / 1px); font-size:3px }
            #viewport::before { content:'x'; order:calc(1em / 1px); font-size:9px }
            </style><body><div id='parent'><div id='child'></div></div>
            <div id='viewport'></div></body></html>"#);
        for width in [800.0, 1200.0, 800.0] {
            crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                16.0, width, 600.0, 0, false);
            let parent = find(&doc.root, "parent");
            assert_eq!((parent.style.layout.order, parent.style.box_.z_index), (30, 20));
            let child = find(&doc.root, "child");
            assert_eq!((child.style.layout.order, child.style.box_.z_index), (30, 20));
            let viewport = find(&doc.root, "viewport");
            assert_eq!(viewport.style.layout.order, 23 + (width / 10.0) as i32);
            assert_eq!(viewport.style.before_style.as_ref().unwrap().layout.order, 9);
        }
    }

    #[test]
    fn cascade_integer_layer_rollback_preserves_pending_winner() {
        let doc = crate::parse_html(r#"<style>
            @layer base, override;
            @layer base { #a { order:calc(1em / 1px); z-index:calc(-1em / 1px) } }
            @layer override { #a { order:8; order:revert-layer; z-index:revert-layer } }
            #a { font-size:27px }
            </style><div id='a'></div>"#);
        let node = find(&doc.root, "a");
        assert_eq!((node.style.layout.order, node.style.box_.z_index), (27, -27));
        assert!(node.style.rare().calculated_order.is_none());
        assert!(node.style.rare().calculated_z_index.is_none());
    }

    #[test]
    fn container_integer_context_and_explicit_inheritance_follow_basis_changes() {
        let mut doc = crate::parse_html(r#"<style>
            #container { container-type:size; font-size:11px }
            #a { order:calc((10cqw + 1em) / 1px); z-index:calc(10cqh / 1px) }
            #b { order:inherit; z-index:inherit; font-size:3px }
            </style><div id='container'><div id='a'><div id='b'></div></div></div>"#);
        for width in [200.0, 400.0, 200.0] {
            // Use the established contextual cascade without a layout/build dependency.
            let mut node = find(&doc.root, "a").clone();
            let parent = find(&doc.root, "container");
            let entry = crate::css::container::ContainerEntry { scroll_state: None,
                width, height:300.0, container_type:parent.style.container_type,
                name:String::new(), style:parent.style.clone(), attrs: parent.attributes.clone(),
            };
            crate::css::container::apply_container_cascade_tree(&mut node, &doc.stylesheet,
                &[entry], &[], 0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false);
            assert_eq!((node.style.layout.order, node.style.box_.z_index), (11 + (width / 10.0) as i32, 30));
            let child = find(&node, "b");
            assert_eq!((child.style.layout.order, child.style.box_.z_index), (node.style.layout.order, 30));
            // Repeat the public cascade against the same compiled stylesheet.
            crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                16.0, 800.0, 600.0, 0, false);
        }
    }
}

#[cfg(test)]
mod css_number_grammar_tests {
    use super::*;
    use crate::css::properties::PropertyId;

    #[test]
    fn css_number_grammar_requires_a_complete_number_token() {
        for (source, expected) in [
            ("0", 0.0), ("-0", -0.0), ("+0", 0.0),
            (".5", 0.5), ("-.5", -0.5), ("+.5", 0.5),
            ("+1.25", 1.25), ("1e2", 100.0), ("-1E+2", -100.0),
            ("1E-2", 0.01), (".5e+2", 50.0), ("  2.5  ", 2.5),
        ] {
            assert_eq!(parse_css_number(source), Some(expected), "{source}");
        }
        for source in [
            "", ".", "1.", "+1.", "-1.", "1.e2", "1.e+2", "1.e-2",
            "1e", "1e+", "1e-", "1px", "1%", "1 2", "1/**/2",
            r"1\65 2", "--1", "+ 1", "NaN", "inf", "Infinity", "1e999",
        ] {
            assert_eq!(parse_css_number(source), None, "{source}");
        }
    }

    #[test]
    fn css_number_grammar_preserves_typed_math_and_range_handling() {
        for (source, expected) in [
            ("calc(+1e2 / -2e1)", -5.0),
            ("calc(-.5e+2 + +6E1)", 10.0),
            ("min(+2e0, 3E+0)", 2.0),
            ("max(-2e0, -.5)", -0.5),
            ("clamp(-1e1, +2.5e0, 3e0)", 2.5),
            (r"\63 alc(1e0 /**/ + 2e0)", 3.0),
        ] {
            assert_eq!(parse_css_number(source), Some(expected), "{source}");
        }
        for source in ["calc(1.)", "calc(1.e2)", "min(1., 2)", "calc(1px)"] {
            assert_eq!(parse_css_number(source), None, "{source}");
        }
        assert_eq!(parse_nonnegative_number("-1e0"), None);
        assert_eq!(parse_nonnegative_number("calc(-1e0)"), Some(0.0));
        assert_eq!(parse_css_number("calc(NaN)"), Some(0.0));
    }

    #[test]
    fn css_number_grammar_invalid_declarations_preserve_previous_style_atomically() {
        for source in ["1.", "+1.", "-1.", "1.e2", "1.e+2", "1e+", "1px"] {
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                crate::css::apply_property(&mut style, "flex", "3 4 40px");
                for (name, id, value) in [
                    ("flex-grow", PropertyId::FlexGrow, source.to_owned()),
                    ("flex-shrink", PropertyId::FlexShrink, source.to_owned()),
                    ("flex", PropertyId::Flex, format!("{source} 2 80px")),
                ] {
                    if compiled {
                        let value = crate::css::rule::pre_parse_value(id, &value);
                        crate::css::apply::apply_css_value(&mut style, id, &value);
                    } else {
                        crate::css::apply_property(&mut style, name, &value);
                    }
                    assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (3.0, 4.0),
                        "{name}: {source}, compiled={compiled}");
                    assert!(matches!(style.layout.flex_basis, CssLength::Px(40.0)),
                        "{name}: {source}, compiled={compiled}");
                }
            }
        }
    }

    #[test]
    fn css_number_grammar_fixture_cascade_comments_escapes_and_supports() {
        fn find<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            node.children.iter().find_map(|child| find(child, id))
        }
        let doc = crate::parse_html(include_str!("../../examples/html/css_number_grammar.html"));
        for id in ["reference", "literal", "exponent-dot", "inline", "shorthand",
            "scientific", "math", "comments", "escaped", "query-invalid", "query-valid"] {
            let style = &find(&doc.root, id).expect(id).style;
            assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (3.0, 4.0), "{id}");
            assert!(matches!(style.layout.flex_basis, CssLength::Px(40.0)), "{id}");
        }
    }

    #[test]
    fn css_number_grammar_line_height_and_opacity_reject_invalid_overrides() {
        let cases: &[(&str, PropertyId, &[&str])] = &[
            ("line-height", PropertyId::LineHeight, &[
                "1.", "1.e2", "1.e-1", "150.%", "1.px", "1.e2px",
                "-1", "-1px", "-1%", "1px junk", "NaN", "infinity",
            ]),
            ("opacity", PropertyId::Opacity, &[
                "1.", ".5.", "1.e-1", "10.%", "1.e1%", "10 %",
                "1px", "1 2", r"10\25", "NaN", "infinity",
                "calc(.5 + 25%)",
            ]),
        ];
        for &(name, id, invalid) in cases {
            for source in invalid {
                assert!(!crate::css::parser::supports_declaration_matches(name, source),
                    "{name}: {source}");
                let value = crate::css::rule::pre_parse_value(id, source);
                assert!(matches!(value, CssValue::Raw(_)), "{name}: {source}: {value:?}");
                for compiled in [false, true] {
                    let mut style = ComputedStyle::default();
                    crate::css::apply_property(&mut style, "line-height", "1.5");
                    crate::css::apply_property(&mut style, "opacity", ".625");
                    if compiled {
                        crate::css::apply::apply_css_value(&mut style, id, &value);
                    } else {
                        crate::css::apply_property(&mut style, name, source);
                    }
                    assert_eq!(style.font.line_height, CssLength::Em(1.5),
                        "{name}: {source}, compiled={compiled}");
                    assert_eq!(style.effects.opacity, 0.625, "{name}: {source}, compiled={compiled}");
                }
            }
        }
        for source in ["1.", "1.e-1", "10.%"] {
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                crate::css::apply_property(&mut style, "opacity", "calc(1em / 32px)");
                let pending = style.rare().calculated_opacity.as_ref().unwrap().0.clone();
                if compiled {
                    let value = crate::css::rule::pre_parse_value(PropertyId::Opacity, source);
                    crate::css::apply::apply_css_value(&mut style, PropertyId::Opacity, &value);
                } else {
                    crate::css::apply_property(&mut style, "opacity", source);
                }
                assert!(std::sync::Arc::ptr_eq(&pending,
                    &style.rare().calculated_opacity.as_ref().unwrap().0), "{source}");
            }
        }
    }

    #[test]
    fn css_number_grammar_line_height_valid_numbers_percentages_lengths_and_math() {
        for (source, expected) in [
            ("+1.5e0", 30.0), (".15E1", 30.0), ("150%", 30.0),
            ("+1.5e2%", 30.0), ("24px", 24.0), ("1.2em", 24.0),
            ("1.5rem", 24.0), ("calc(1 + .5)", 30.0),
            ("calc(10px + 50%)", 20.0), ("min(24px, 150%)", 24.0),
            (r"\63 alc(1 /**/ + .5)", 30.0), ("0", 0.0),
        ] {
            assert!(crate::css::parser::supports_declaration_matches("line-height", source), "{source}");
            let mut direct = ComputedStyle::default();
            crate::css::apply_property(&mut direct, "line-height", source);
            let value = crate::css::rule::pre_parse_value(PropertyId::LineHeight, source);
            assert!(matches!(value, CssValue::Length(_)), "{source}: {value:?}");
            let mut compiled = ComputedStyle::default();
            crate::css::apply::apply_css_value(&mut compiled, PropertyId::LineHeight, &value);
            assert_eq!(direct.font.line_height, compiled.font.line_height, "{source}");
            let actual = compiled.font.line_height.resolve_vp(20.0, 20.0, 16.0, 800.0, 600.0);
            assert!((actual - expected).abs() < 0.00001, "{source}: {actual} != {expected}");
        }
        let value = crate::css::rule::pre_parse_value(PropertyId::LineHeight, "normal");
        assert!(matches!(value, CssValue::Length(CssLength::Auto)));
        assert!(crate::css::parser::supports_declaration_matches("line-height", "normal"));
    }

    #[test]
    fn css_number_grammar_opacity_valid_numbers_percentages_and_math() {
        for (source, expected) in [
            (".625", 0.625), ("+6.25e-1", 0.625), ("62.5%", 0.625),
            ("+6.25E1%", 0.625), ("calc(.5 + .125)", 0.625),
            ("calc(50% + 12.5%)", 0.625), ("clamp(0, .625, 1)", 0.625),
            ("calc(1em / 32px)", 0.625), ("-.5", 0.0), ("150%", 1.0),
            ("calc(NaN)", 0.0), ("calc(infinity)", 1.0),
        ] {
            assert!(crate::css::parser::supports_declaration_matches("opacity", source), "{source}");
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                if compiled {
                    let value = crate::css::rule::pre_parse_value(PropertyId::Opacity, source);
                    crate::css::apply::apply_css_value(&mut style, PropertyId::Opacity, &value);
                } else {
                    crate::css::apply_property(&mut style, "opacity", source);
                }
                crate::css::apply::finalize_calculated_scalars(&mut style,
                    20.0, 16.0, 800.0, 600.0, QueryContainerSizes::default());
                assert!((style.effects.opacity - expected).abs() < 0.000001,
                    "{source}, compiled={compiled}: {}", style.effects.opacity);
            }
        }
    }

    #[test]
    fn css_number_grammar_scalar_cssom_preserves_invalid_assignments() {
        let mut doc = crate::parse_html("<div id=target style='font-size:20px'></div>");
        let id = doc.get_element_by_id("target").unwrap();
        for (name, valid, invalid) in [
            ("line-height", "+1.5e0", "1."),
            ("line-height", "150%", "150.%"),
            ("line-height", "24px", "1.e2px"),
            ("line-height", "calc(10px + 50%)", "1.e-1"),
            ("opacity", "+6.25e-1", "1."),
            ("opacity", "62.5%", "10.%"),
            ("opacity", "calc(50% + 12.5%)", "1.e-1"),
        ] {
            doc.set_style_property(id, name, valid);
            let previous = doc.get_style_property(id, name).expect(valid);
            let computed = doc.computed_style_property(id, name);
            let attribute = doc.get_attribute(id, "style");
            doc.set_style_property(id, name, invalid);
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some(previous.as_str()),
                "{name}: {valid} -> {invalid}");
            assert_eq!(doc.get_attribute(id, "style"), attribute, "{name}: {invalid}");
            assert_eq!(doc.computed_style_property(id, name), computed, "{name}: {invalid}");
        }
    }

    #[test]
    fn css_number_grammar_scalar_fixture_preserves_cascade_and_inline_values() {
        let doc = crate::parse_html(include_str!("../../examples/html/css_number_grammar.html"));
        for id in ["line-reference", "line-invalid", "line-inline", "line-percent",
            "line-math", "line-unit", "line-query-invalid", "line-query-valid"] {
            let node = doc.get_box_by_id(doc.get_element_by_id(id).expect(id)).expect(id);
            let actual = node.style.font.line_height.resolve_vp(20.0, 20.0, 16.0, 800.0, 600.0);
            assert!((actual - 30.0).abs() < 0.00001, "{id}: {actual}");
        }
        for id in ["opacity-reference", "opacity-invalid", "opacity-inline", "opacity-percent",
            "opacity-math", "opacity-query-invalid", "opacity-query-valid"] {
            let node = doc.get_box_by_id(doc.get_element_by_id(id).expect(id)).expect(id);
            assert_eq!(node.style.effects.opacity, 0.625, "{id}");
        }
    }
}

#[cfg(test)]
mod escaped_dimension_tests {
    use super::*;

    #[test]
    fn escaped_math_units_preserve_length_context() {
        for (source, expected) in [
            (r"calc(1e1\000070\000078  + 2px)", 12.0),
            (r"min(20px, 10\P\X)", 10.0),
            (r"max(10\70 x, 2\65 m)", 32.0),
            (r"clamp(1\72 em, 3\65 m, 40p\78)", 40.0),
            (r"calc(25% + 2\65 m)", 57.0),
            ("calc(10\\70\r\nx + 2px)", 12.0),
            ("calc(10p\\78\r\n + 2px)", 12.0),
            (r"calc(10p\78/**/ + 2px)", 12.0),
        ] {
            let value = parse_math_length(source);
            assert!(!matches!(value, CssLength::Auto), "{source:?}");
            let actual = value.resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0);
            assert!((actual - expected).abs() < 0.001, "{source:?}: {actual}");
            assert_eq!(parse_calc_number(source), None, "{source:?}");
            assert_eq!(parse_math_angle_deg(source), None, "{source:?}");
        }
    }

    #[test]
    fn escaped_math_units_preserve_angle_context() {
        for (source, expected) in [
            (r"calc(45\64 eg + .125\74 urn)", 90.0),
            (r"min(100\67 rad, 180d\65 g)", 90.0),
            (r"max(1\72 ad, 90\44\45\47)", 90.0),
            (r"clamp(0d\65 g, .5\74 urn, 90deg)", 90.0),
        ] {
            let actual = parse_math_angle_deg(source).expect(source);
            assert!((actual - expected).abs() < 0.001, "{source:?}: {actual}");
            assert_eq!(parse_calc_number(source), None, "{source:?}");
            assert!(
                matches!(parse_math_length(source), CssLength::Auto),
                "{source:?}"
            );
        }
    }

    #[test]
    fn escaped_math_units_cancel_to_numbers() {
        for (source, expected) in [
            (r"calc(20p\78 / 10\70 x)", 2.0),
            (r"min(4, 180d\65 g / .25\74 urn)", 2.0),
            (r"max(1, 2\69 n / 96p\78)", 2.0),
            (r"clamp(1, 6\70 x / 2p\78, 4)", 3.0),
        ] {
            let actual = parse_calc_number(source).expect(source);
            assert!((actual - expected).abs() < 0.001, "{source:?}: {actual}");
            assert!(
                matches!(parse_math_length(source), CssLength::Auto),
                "{source:?}"
            );
            assert_eq!(parse_math_angle_deg(source), None, "{source:?}");
        }
    }

    #[test]
    fn escaped_math_units_reject_split_malformed_and_incompatible_operands() {
        for operand in [
            r"10 \70 x",
            r"10/**/\70 x",
            r"10p/**/\78",
            r"10\70  x",
            r"10\70 /**/x",
            r"1.\70 x",
            r"1e+\70 x",
            r"10\25",
            r"10p\0",
            r"10p\d800",
            r"10p\110000",
            r"10p\78 junk",
            "10p\\",
            "10p\\\nx",
            "10p\\\r\nx",
            "10p\\\x0cx",
        ] {
            for source in [
                format!("calc({operand})"),
                format!("min({operand}, 20px)"),
                format!("max(20px, {operand})"),
                format!("clamp(0px, {operand}, 20px)"),
            ] {
                assert!(MathParser::parse(&source, true).is_none(), "{source:?}");
                assert!(MathParser::parse(&source, false).is_none(), "{source:?}");
            }
        }
        for source in [
            r"calc(10p\78 + 2px)",
            "calc(10p\\78\r\n+ 2px)",
            r"calc(10p\78/**/+ 2px)",
            r"calc(1\70 x + 1\64 eg)",
            r"min(1\70 x, 1)",
            r"max(1\64 eg, 1\70 x)",
            r"clamp(0, 1\70 x, 2\70 x)",
        ] {
            assert!(MathParser::parse(source, true).is_none(), "{source:?}");
            assert!(MathParser::parse(source, false).is_none(), "{source:?}");
        }
    }
}
