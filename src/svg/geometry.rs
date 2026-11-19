//! SVG geometry and intrinsic sizing helpers.

use super::{SvgDocument, parse_svg_document};

/// SVG geometry attributes that substitute a nonzero bare number through
/// var() are invalid outside the existing unitless quirks rule.
pub(crate) fn unitless_svg_var_coordinate(
    value: &str, properties: &crate::types::var_map::VarMap, quirks: bool,
) -> bool {
    !quirks && crate::css::apply::contains_var_function(value)
        && crate::css::apply::resolve_var_references(value, properties)
            .trim().parse::<f32>().is_ok_and(|number| number != 0.0)
}

/// Resolve a checked SVG length in user units. Percentages use the
/// SVG axis basis while viewport units use the caller's CSS viewport.
pub(crate) fn resolve_svg_user_length(
    value: &str,
    properties: &crate::types::var_map::VarMap,
    font_px: f32,
    root_font_px: f32,
    basis: f32,
    viewport: (f32, f32),
    font_metrics: impl FnOnce() -> crate::types::FontRelativeMetrics,
) -> Option<f32> {
    let substituted;
    let value = if crate::css::apply::contains_var_function(value) {
        substituted = crate::css::apply::resolve_var_references(value, properties);
        substituted.as_str()
    } else {
        value
    };
    let length = crate::css::svg_stroke::parse_distance(value, false)?;
    let (vw, vh) = viewport;
    let resolved = if length.has_font_relative()
        && !matches!(length, crate::types::CssLength::Em(_) | crate::types::CssLength::Rem(_))
    {
        length.resolve_font_query_vp_in(font_px, basis, root_font_px, vw, vh,
            Default::default(), &font_metrics(), crate::types::ViewportAxes::Horizontal)
    } else {
        length.resolve_vp(font_px, basis, root_font_px, vw, vh)
    };
    resolved.is_finite().then_some(resolved)
}

/// Resolve a text position list without losing whitespace inside CSS
/// math or moving later entries past an invalid position.
pub(crate) fn resolve_svg_text_position_list(
    value: &str, properties: &crate::types::var_map::VarMap,
    resolve_length: impl Fn(&str) -> Option<f32>,
) -> Vec<f32> {
    let substituted;
    let value = if crate::css::apply::contains_var_function(value) {
        substituted = crate::css::apply::resolve_var_references(value, properties);
        substituted.as_str()
    } else {
        value
    };
    let resolve = |token: &str| {
        token.trim().parse::<f32>().ok().filter(|value| value.is_finite())
            .or_else(|| resolve_length(token))
    };
    if let Some(length) = resolve(value) {
        return vec![length];
    }
    let mut list = Vec::new();
    for group in crate::css::split_top_level_commas(value) {
        let components = crate::css::syntax::split_component_values(group);
        if components.is_empty() { return Vec::new(); }
        for component in components {
            let Some(length) = resolve(component) else { return Vec::new(); };
            list.push(length);
        }
    }
    list
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SvgLength {
    Number(f32),
    Px(f32),
    Percent(f32),
    Em(f32),
    Rem(f32),
    FontRelative(f32, crate::types::FontRelativeUnit),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgViewBox {
    pub min_x: f32,
    pub min_y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreserveAspectRatio {
    None,
    Meet { align_x: AlignX, align_y: AlignY },
    Slice { align_x: AlignX, align_y: AlignY },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignX {
    Min,
    Mid,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignY {
    Min,
    Mid,
    Max,
}

impl Default for PreserveAspectRatio {
    fn default() -> Self {
        Self::Meet {
            align_x: AlignX::Mid,
            align_y: AlignY::Mid,
        }
    }
}

pub fn intrinsic_size_from_markup(svg: &str) -> (f32, f32) {
    parse_svg_document(svg)
        .ok()
        .and_then(|doc| intrinsic_size(&doc))
        .unwrap_or((0.0, 0.0))
}

/// SVG 2 §16.2 (linking into SVG content): when the image URL's fragment
/// names a `<view>` element, that view's `viewBox` and
/// `preserveAspectRatio` replace the root's, each only when the view sets
/// it. Returns the effective `(viewBox, preserveAspectRatio)` attributes.
///
/// An `svgView(...)` fragment (SVG 2 §16.2.4, "SVG fragment identifiers")
/// does the same with its `viewBox(...)` and `preserveAspectRatio(...)`
/// parts (WPT svg/linking `svgview-*`); its `transform(...)` is
/// [`root_view_transform`].
pub(crate) fn root_view_attributes(doc: &SvgDocument) -> (Option<&str>, Option<&str>) {
    let root = &doc.root;
    let mut view_box = root.attr_ascii_case_insensitive("viewBox");
    let mut aspect = root.attr_ascii_case_insensitive("preserveAspectRatio");
    if let Some(view) = doc.target_id.as_deref().and_then(svg_view_spec) {
        if view.view_box.is_some() { view_box = view.view_box; }
        if view.aspect.is_some() { aspect = view.aspect; }
    } else if let Some(view) = doc.target_id.as_deref().and_then(|id| find_view(root, id)) {
        if let Some(value) = view.attr_ascii_case_insensitive("viewBox") { view_box = Some(value); }
        if let Some(value) = view.attr_ascii_case_insensitive("preserveAspectRatio") { aspect = Some(value); }
    }
    (view_box, aspect)
}

/// The `transform(...)` of an `svgView(...)` fragment, applied to the root's
/// content inside its viewBox mapping (SVG 2 §16.2.4).
pub(crate) fn root_view_transform(doc: &SvgDocument) -> Option<tiny_skia::Transform> {
    super::path::parse_transform_list(svg_view_spec(doc.target_id.as_deref()?)?.transform?)
}

/// The parts of an `svgView(...)` fragment: `viewBox(...)`,
/// `preserveAspectRatio(...)` and `transform(...)` arguments, in any order,
/// separated by `;`, with spaces allowed around them (SVG 2 §16.2.4). A
/// trailing media fragment (`&t=...`) is ignored. `None` when the fragment
/// is not a well-formed view specification.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SvgViewSpec<'a> {
    pub view_box: Option<&'a str>,
    pub aspect: Option<&'a str>,
    pub transform: Option<&'a str>,
}

pub(crate) fn svg_view_spec(fragment: &str) -> Option<SvgViewSpec<'_>> {
    let rest = fragment.trim_start().strip_prefix("svgView")?.trim_start().strip_prefix('(')?;
    // The matching close parenthesis of `svgView(`.
    let mut depth = 1usize;
    let end = rest.char_indices().find_map(|(at, ch)| {
        match ch { '(' => depth += 1, ')' => { depth -= 1; if depth == 0 { return Some(at); } } _ => {} }
        None
    })?;
    let tail = rest[end + 1..].trim();
    if !(tail.is_empty() || tail.starts_with("&t=")) { return None; }
    let mut spec = SvgViewSpec::default();
    for part in rest[..end].split(';').map(str::trim).filter(|part| !part.is_empty()) {
        let (name, args) = part.split_once('(')?;
        let args = args.trim_end().strip_suffix(')')?.trim();
        match name.trim() {
            "viewBox" => spec.view_box = Some(args),
            "preserveAspectRatio" => spec.aspect = Some(args),
            "transform" => spec.transform = Some(args),
            "zoomAndPan" | "viewTarget" => {}
            _ => return None,
        }
    }
    Some(spec)
}

fn find_view<'a>(node: &'a super::SvgNode, id: &str) -> Option<&'a super::SvgNode> {
    if node.kind == super::SvgElementKind::View && node.attr("id") == Some(id) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_view(child, id))
}

/// The effective root `viewBox` (see [`root_view_attributes`]).
pub(crate) fn root_view_box(doc: &SvgDocument) -> Option<SvgViewBox> {
    parse_view_box(root_view_attributes(doc).0)
}

pub fn intrinsic_size(doc: &SvgDocument) -> Option<(f32, f32)> {
    let root = &doc.root;
    let width = root
        .attr_ascii_case_insensitive("width")
        .and_then(parse_svg_length)
        .and_then(definite_intrinsic_length);
    let height = root
        .attr_ascii_case_insensitive("height")
        .and_then(parse_svg_length)
        .and_then(definite_intrinsic_length);

    match (width, height) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
        _ => root_view_box(doc)
            .filter(|vb| vb.width > 0.0 && vb.height > 0.0)
            .map(|vb| (vb.width, vb.height)),
    }
}

/// css-images-3 §5.1 / SVG 2 §8.2: the natural width, height and aspect
/// ratio of an SVG image. Absolute `width`/`height` on the root give the
/// natural dimensions (percentages and omitted values give none); the ratio
/// comes from both of them, else from a positive `viewBox`.
pub(crate) fn natural_dimensions(doc: &SvgDocument) -> (Option<f32>, Option<f32>, Option<f32>) {
    let root = &doc.root;
    let length = |name: &str| root.attr_ascii_case_insensitive(name)
        .and_then(parse_svg_length).and_then(definite_intrinsic_length);
    let (width, height) = (length("width"), length("height"));
    let ratio = match (width, height) {
        (Some(w), Some(h)) => Some(w / h),
        _ => root_view_box(doc)
            .filter(|vb| vb.width > 0.0 && vb.height > 0.0)
            .map(|vb| vb.width / vb.height),
    };
    (width, height, ratio)
}

pub(crate) fn has_explicit_zero_dimension(doc: &SvgDocument) -> bool {
    ["width", "height"].into_iter().any(|name| {
        doc.root.attr_ascii_case_insensitive(name).and_then(parse_svg_length)
            .is_some_and(|length| match length {
                SvgLength::Number(v) | SvgLength::Px(v) | SvgLength::Percent(v) | SvgLength::Em(v)
                | SvgLength::Rem(v) | SvgLength::FontRelative(v, _) => v == 0.0,
            })
    })
}

/// The `viewBox` an SVG image without one synthesizes from its root's
/// `width`/`height` (WPT svg/coordinate-systems
/// `viewBox-synthesized-in-img-001.tentative`, Mozilla bug 1916030; no spec
/// text defines it). `None` when an axis is explicitly zero (`0`, `0%`,
/// `0em`): then nothing is synthesized and the content is not scaled. Else
/// each axis is `Some(natural length)` when it has one (it scales to the
/// viewport), or `None` when omitted, a percentage, negative or invalid
/// (it takes the viewport's size, so that axis is not scaled).
pub(crate) fn synthesized_view_box_size(doc: &SvgDocument) -> Option<(Option<f32>, Option<f32>)> {
    if has_explicit_zero_dimension(doc) { return None; }
    let (width, height, _) = natural_dimensions(doc);
    Some((width, height))
}

/// Whether an SVG image must be rasterized at its concrete size rather than
/// stretched from its natural-size raster: it lacks a natural width or
/// height, or its `viewBox` scales the content to any size. With both
/// natural dimensions and no `viewBox`, the content does not scale with the
/// viewport, so the natural-size raster is what stretches.
pub(crate) fn svg_image_needs_concrete_raster(doc: &SvgDocument) -> bool {
    let (width, height, _) = natural_dimensions(doc);
    width.is_none() || height.is_none()
        || root_view_box(doc).is_some()
}

/// An image's concrete object size in CSS pixels, independent of raster DPR.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SvgImageViewport {
    pub width: f32,
    pub height: f32,
}

impl SvgImageViewport {
    pub fn new(width: f32, height: f32) -> Option<Self> {
        (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
            .then_some(Self { width, height })
    }
}

/// Returns true if the SVG has a viewBox (an intrinsic aspect ratio) but no explicit
/// width and height attributes.
pub fn has_ratio_only(doc: &SvgDocument) -> bool {
    let root = &doc.root;
    let width = root
        .attr_ascii_case_insensitive("width")
        .and_then(parse_svg_length)
        .and_then(definite_intrinsic_length);
    let height = root
        .attr_ascii_case_insensitive("height")
        .and_then(parse_svg_length)
        .and_then(definite_intrinsic_length);
    let has_explicit_dims = width.is_some() && height.is_some();
    let has_viewbox = root_view_box(doc)
        .map(|vb| vb.width > 0.0 && vb.height > 0.0)
        .unwrap_or(false);
    !has_explicit_dims && has_viewbox
}

pub fn has_ratio_only_from_markup(svg: &str) -> bool {
    parse_svg_document(svg)
        .ok()
        .map(|doc| has_ratio_only(&doc))
        .unwrap_or(false)
}

pub fn parse_svg_length(input: &str) -> Option<SvgLength> {
    let token = input
        .trim()
        .split(|c: char| c == ';' || c.is_whitespace())
        .next()
        .unwrap_or("");
    if token.is_empty() {
        return None;
    }

    if let Ok(value) = token.parse::<f32>() {
        return value.is_finite().then_some(SvgLength::Number(value));
    }
    // CSS clamps an overflowing literal (`1e99px`) to the supported range;
    // an SVG attribute that overflows f32 stays an error.
    let number = token.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    if number.parse::<f32>().is_ok_and(|value| !value.is_finite()) {
        return None;
    }
    use crate::types::CssLength;
    match crate::css::parse_length_checked(token)? {
        CssLength::Zero => Some(SvgLength::Number(0.0)),
        CssLength::Px(value) if value.is_finite() => Some(SvgLength::Px(value)),
        CssLength::Percent(value) if value.is_finite() => Some(SvgLength::Percent(value)),
        CssLength::Em(value) if value.is_finite() => Some(SvgLength::Em(value)),
        CssLength::Rem(value) if value.is_finite() => Some(SvgLength::Rem(value)),
        CssLength::FontRelative(value, unit) if value.is_finite() =>
            Some(SvgLength::FontRelative(value, unit)),
        _ => None,
    }
}

pub fn definite_intrinsic_length(length: SvgLength) -> Option<f32> {
    match length {
        SvgLength::Number(v) | SvgLength::Px(v) if v > 0.0 => Some(v),
        _ => None,
    }
}

/// The `viewBox` attribute (SVG 2 §8.6). A negative width or height is an
/// error that makes the attribute ignored (`None`, as if absent); a zero
/// one parses and disables rendering where it is used.
pub fn parse_view_box(value: Option<&str>) -> Option<SvgViewBox> {
    let value = value?;
    let parts: Vec<f32> = value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    if parts.len() == 4 && parts[2] >= 0.0 && parts[3] >= 0.0 {
        Some(SvgViewBox {
            min_x: parts[0],
            min_y: parts[1],
            width: parts[2],
            height: parts[3],
        })
    } else {
        None
    }
}

pub fn parse_preserve_aspect_ratio(value: Option<&str>) -> PreserveAspectRatio {
    let Some(value) = value else {
        return PreserveAspectRatio::default();
    };
    let mut parts = value.split_whitespace();
    let Some(align) = parts.next() else {
        return PreserveAspectRatio::default();
    };
    if align.eq_ignore_ascii_case("none") {
        return PreserveAspectRatio::None;
    }

    let (align_x, align_y) = match align {
        "xMinYMin" => (AlignX::Min, AlignY::Min),
        "xMidYMin" => (AlignX::Mid, AlignY::Min),
        "xMaxYMin" => (AlignX::Max, AlignY::Min),
        "xMinYMid" => (AlignX::Min, AlignY::Mid),
        "xMidYMid" => (AlignX::Mid, AlignY::Mid),
        "xMaxYMid" => (AlignX::Max, AlignY::Mid),
        "xMinYMax" => (AlignX::Min, AlignY::Max),
        "xMidYMax" => (AlignX::Mid, AlignY::Max),
        "xMaxYMax" => (AlignX::Max, AlignY::Max),
        _ => return PreserveAspectRatio::default(),
    };

    match parts.next() {
        Some(mode) if mode.eq_ignore_ascii_case("slice") => {
            PreserveAspectRatio::Slice { align_x, align_y }
        }
        _ => PreserveAspectRatio::Meet { align_x, align_y },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_reuse_css_scientific_notation_and_absolute_units() {
        assert_eq!(parse_svg_length("1e2"), Some(SvgLength::Number(100.0)));
        for token in [
            "1in", "2.54cm", "25.4mm", "101.6Q", "72pt", "6pc", "9.6e1PX",
        ] {
            let SvgLength::Px(value) = parse_svg_length(token).unwrap() else {
                panic!("{token}")
            };
            assert!((value - 96.0).abs() < 0.0001, "{token}: {value}");
            assert!(
                (super::super::source::parse_svg_length_px(token).unwrap() - 96.0).abs() < 0.0001
            );
        }
        assert_eq!(parse_svg_length("1e1%"), Some(SvgLength::Percent(10.0)));
        assert_eq!(parse_svg_length("1e-1em"), Some(SvgLength::Em(0.1)));
        for unit in [crate::types::FontRelativeUnit::Ch, crate::types::FontRelativeUnit::Ex,
            crate::types::FontRelativeUnit::Cap, crate::types::FontRelativeUnit::Ic,
            crate::types::FontRelativeUnit::Rch, crate::types::FontRelativeUnit::Rex,
            crate::types::FontRelativeUnit::Rcap, crate::types::FontRelativeUnit::Ric] {
            assert_eq!(parse_svg_length(&format!("2{}", unit.as_css_str())),
                Some(SvgLength::FontRelative(2.0, unit)));
        }
        for token in ["NaN", "inf", "1e99", "1e99px", "1garbage", "1e+px"] {
            assert_eq!(parse_svg_length(token), None, "{token}");
        }
        assert_eq!(super::super::source::parse_svg_length_px("100%"), None);
        assert_eq!(super::super::source::parse_svg_length_px("2em"), None);
        assert_eq!(
            intrinsic_size_from_markup("<svg width='1in' height='1e1px'/>"),
            (96.0, 10.0)
        );
    }

    #[test]
    fn intrinsic_size_uses_definite_width_and_height() {
        assert_eq!(
            intrinsic_size_from_markup(r#"<svg width="24px" height="16"></svg>"#),
            (24.0, 16.0)
        );
    }

    #[test]
    fn intrinsic_size_ignores_contextual_lengths_and_uses_viewbox() {
        assert_eq!(
            intrinsic_size_from_markup(
                r#"<svg width="100%" height="2em" viewBox="0 0 30 20"></svg>"#
            ),
            (30.0, 20.0)
        );
    }

    #[test]
    fn preserve_aspect_ratio_defaults_to_xmidymid_meet() {
        assert_eq!(
            parse_preserve_aspect_ratio(None),
            PreserveAspectRatio::Meet {
                align_x: AlignX::Mid,
                align_y: AlignY::Mid
            }
        );
        assert_eq!(
            parse_preserve_aspect_ratio(Some("xMaxYMin slice")),
            PreserveAspectRatio::Slice {
                align_x: AlignX::Max,
                align_y: AlignY::Min
            }
        );
    }
}

/// Media Fragments URI 1.0 §4.2.2: the last valid `xywh=` dimension of a
/// fragment (`&`-separated), as (percent, x, y, w, h). Pixel values are
/// unsigned integers, percent values unsigned decimals; a zero width or
/// height is invalid (WPT svg/linking `media-fragment-spatial-invalid-*`,
/// `-decimal-values`).
pub(crate) fn spatial_media_fragment(fragment: &str) -> Option<(bool, [f64; 4])> {
    // A media fragment is `name=value` pairs; anything else (an
    // `svgView(...)` followed by `&xywh=`) makes the whole fragment
    // malformed (WPT svg/linking `svgview-and-xywh`).
    let pair = |part: &str| part.split_once('=').is_some_and(|(name, _)|
        !name.is_empty() && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'));
    if !fragment.split('&').all(pair) { return None; }
    fragment.split('&').filter_map(|part| {
        let value = part.trim().strip_prefix("xywh=")?;
        let (percent, value) = if let Some(rest) = value.strip_prefix("percent:") { (true, rest) }
            else { (false, value.strip_prefix("pixel:").unwrap_or(value)) };
        let mut numbers = [0f64; 4];
        let mut parts = value.split(',');
        for slot in &mut numbers {
            let text = parts.next()?.trim();
            let valid = !text.is_empty() && if percent {
                text.chars().all(|ch| ch.is_ascii_digit() || ch == '.') && text.matches('.').count() <= 1
                    && !text.starts_with('.') && !text.ends_with('.')
            } else { text.chars().all(|ch| ch.is_ascii_digit()) };
            if !valid { return None; }
            *slot = text.parse().ok()?;
        }
        if parts.next().is_some() || numbers[2] <= 0.0 || numbers[3] <= 0.0 { return None; }
        Some((percent, numbers))
    }).last()
}

/// Applies a spatial media fragment (`#xywh=...`) to an SVG image: the image
/// becomes the selected region of its natural-size rendering, with that
/// region's size as its natural size (Media Fragments URI 1.0 §5.1.3; WPT
/// svg/linking `media-fragment-spatial-*`). Coordinates are in the image's
/// natural size, or its viewBox size, else the 300x150 default; the region
/// is clamped to it. The root gets the equivalent `width`, `height`,
/// `viewBox` and `preserveAspectRatio="none"`. A valid percentage region
/// on an explicitly zero-sized resource is empty. An out-of-range region
/// on a nonempty resource is left unchanged.
pub(crate) fn apply_spatial_media_fragment(doc: &mut SvgDocument, fragment: &str) -> bool {
    let Some((percent, [x, y, w, h])) = spatial_media_fragment(fragment) else { return false };
    if percent && has_explicit_zero_dimension(doc) {
        let root = &mut doc.root;
        root.attributes.retain(|attr| attr.namespace.is_some() || !attr.name.eq_ignore_ascii_case("viewBox"));
        root.set_attribute("viewBox", Some("0 0 0 0"));
        return true;
    }
    let empty = ["width", "height"].into_iter().any(|name| doc.root.attr_ascii_case_insensitive(name)
        .and_then(parse_svg_length)
        .is_some_and(|length| matches!(length, SvgLength::Number(v) | SvgLength::Px(v) if v <= 0.0)));
    if empty { return false; }
    let (natural_w, natural_h, ratio) = natural_dimensions(doc);
    let view_box = root_view_box(doc).filter(|vb| vb.width > 0.0 && vb.height > 0.0);
    let (frame_w, frame_h) = match (natural_w, natural_h) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, ratio.map_or(150.0, |ratio| w / ratio)),
        (None, Some(h)) => (ratio.map_or(300.0, |ratio| h * ratio), h),
        (None, None) => view_box.map_or((300.0, 150.0), |vb| (vb.width, vb.height)),
    };
    if !(frame_w > 0.0 && frame_h > 0.0 && frame_w.is_finite() && frame_h.is_finite()) { return false; }
    let (frame_w, frame_h) = (f64::from(frame_w), f64::from(frame_h));
    let (x, y, w, h) = if percent { (x * frame_w / 100.0, y * frame_h / 100.0, w * frame_w / 100.0, h * frame_h / 100.0) }
        else { (x, y, w, h) };
    if x >= frame_w || y >= frame_h { return false; }
    let (w, h) = (w.min(frame_w - x), h.min(frame_h - y));
    if !(w > 0.0 && h > 0.0) { return false; }
    // The region in user units: back through the root's viewBox mapping.
    let to_frame = view_box.map(|vb| super::paint::view_box_transform(vb, frame_w as f32, frame_h as f32,
        parse_preserve_aspect_ratio(doc.root.attr_ascii_case_insensitive("preserveAspectRatio"))));
    let (ux, uy, uw, uh) = match to_frame {
        Some(map) if map.sx != 0.0 && map.sy != 0.0 => {
            let (sx, sy) = (f64::from(map.sx), f64::from(map.sy));
            ((x - f64::from(map.tx)) / sx, (y - f64::from(map.ty)) / sy, w / sx, h / sy)
        }
        Some(_) => return false,
        None => (x, y, w, h),
    };
    let root = &mut doc.root;
    root.set_attribute("width", Some(&w.to_string()));
    root.set_attribute("height", Some(&h.to_string()));
    root.attributes.retain(|attr| attr.namespace.is_some()
        || !(attr.name.eq_ignore_ascii_case("viewBox") || attr.name.eq_ignore_ascii_case("preserveAspectRatio")));
    root.set_attribute("viewBox", Some(&format!("{ux} {uy} {uw} {uh}")));
    root.set_attribute("preserveAspectRatio", Some("none"));
    true
}

#[cfg(test)]
mod svg_view_spec_tests {
    use super::*;

    #[test]
    fn svg_view_fragments_parse_in_any_order_with_spaces() {
        let spec = svg_view_spec("svgView( preserveAspectRatio(none) ; viewBox(100,0,100,100) )").unwrap();
        assert_eq!(spec.view_box, Some("100,0,100,100"));
        assert_eq!(spec.aspect, Some("none"));
        assert_eq!(svg_view_spec("svgView(transform(scale(2)))").unwrap().transform, Some("scale(2)"));
        assert_eq!(svg_view_spec("svgView(viewBox(0,0,1,1))&t=0").unwrap().view_box, Some("0,0,1,1"));
        assert!(svg_view_spec("svgView(viewBox(0,0,1,1))x").is_none());
        assert!(svg_view_spec("svgView(bogus(1))").is_none());
        assert!(svg_view_spec("myview").is_none());
    }

    #[test]
    fn spatial_media_fragments_take_the_last_valid_dimension() {
        assert_eq!(spatial_media_fragment("xywh=0,0,1,1&xywh=pixel:100,100,100,100"),
            Some((false, [100.0, 100.0, 100.0, 100.0])));
        assert_eq!(spatial_media_fragment("xywh=percent:50,0,50.5,100"), Some((true, [50.0, 0.0, 50.5, 100.0])));
        for invalid in ["xywh=100.0,100.0,100.0,100.0", "xywh=100,100,-100,100", "xywh=1,1,0,1", "xywh=1,1,1", "t=0",
            "svgView(viewBox(0,0,100,100))&xywh=100,0,100,100"] {
            assert_eq!(spatial_media_fragment(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn spatial_media_fragment_selects_a_region_in_user_units() {
        let mut doc = parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 200 200'/>").unwrap();
        assert!(apply_spatial_media_fragment(&mut doc, "xywh=100,100,150,100"));
        assert_eq!(doc.root.attr("width"), Some("100"));
        assert_eq!(doc.root.attr("viewBox"), Some("100 100 100 100"));
        let mut empty = parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='0' height='0'/>").unwrap();
        assert!(!apply_spatial_media_fragment(&mut empty, "xywh=50,50,50,50"));
        assert!(!apply_spatial_media_fragment(&mut empty, "xywh=percent:50,50,0,50"));
        assert_eq!(empty.root.attr("viewBox"), None);
        assert!(apply_spatial_media_fragment(&mut empty, "xywh=percent:50,50,50,50"));
        assert_eq!(empty.root.attr("viewBox"), Some("0 0 0 0"));
        assert_eq!(intrinsic_size(&empty), None);
    }
}
