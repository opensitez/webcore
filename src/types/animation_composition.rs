//! `animation-composition: add | accumulate` (CSS Animations 2 §5; Web
//! Animations "Effect composition"). A sampled effect value combines with the
//! underlying computed value by value type. Additive types are linear, so
//! combining after interpolation equals combining each keyframe first.

use super::animation_helpers::{
    canonical_transform, format_css_number, parse_css_alpha, transform_functions,
    TransformSampleContext,
};
use super::*;

/// The combined value, or `None` when the type is not additive (the effect
/// value then replaces the underlying value, as for discrete properties).
pub(crate) fn compose(
    prop: &str,
    base: &str,
    effect: &str,
    accumulate: bool,
    context: &TransformSampleContext,
) -> Option<String> {
    match prop {
        "transform" if accumulate => accumulate_transforms(base, effect, context),
        // CSS Transforms 2: addition concatenates the lists.
        "transform" => {
            crate::css::parse_css_transform_checked(base)?;
            crate::css::parse_css_transform_checked(effect)?;
            Some(concatenate(base, effect, " "))
        }
        "rotate" => super::animation_helpers::add_individual_rotation(base, effect),
        "translate" | "scale" => {
            use super::animation_helpers::individual_transform_sample;
            let (a, b) = (individual_transform_sample(prop, base)?, individual_transform_sample(prop, effect)?);
            if prop != "scale" { return add_numeric(prop, &a, &b); }
            // css-transforms-2 §6: scale components multiply.
            // Scales multiply, whether added or accumulated (WPT
            // scale-composition.html; Chrome 154 accumulates the same way).
            let factors = |value: &str| value.split_whitespace().map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>().ok();
            let (a, b) = (factors(&a)?, factors(&b)?);
            Some(a.iter().zip(&b).map(|(a, b)| format_css_number(a * b)).collect::<Vec<_>>().join(" "))
        }
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity" | "flood-opacity" => {
            let sum = parse_css_alpha(base)? + parse_css_alpha(effect)?;
            Some(format_css_number(sum.clamp(0.0, 1.0)))
        }
        "box-shadow" | "text-shadow" => {
            let box_shadow = prop == "box-shadow";
            if accumulate {
                return crate::css::shadow::accumulate_shadow_css(base, effect, box_shadow);
            }
            let parse = if box_shadow { crate::css::shadow::parse_box_shadows }
                else { crate::css::shadow::parse_text_shadows };
            parse(base)?;
            parse(effect)?;
            Some(concatenate(base, effect, ", "))
        }
        "filter" | "backdrop-filter" => {
            let parse = |value| crate::css::parse_css_filter_checked(value, Color::BLACK);
            let (from, to) = (parse(base)?, parse(effect)?);
            // Filter Effects 1 §15: addition concatenates, accumulation
            // combines matching functions.
            if accumulate { Some(from.accumulate(&to)?.to_css()) }
            else { Some(concatenate(base, effect, " ")) }
        }
        _ if is_color_property(prop) => {
            let base = crate::css::parse_color(base)?;
            let effect = crate::css::parse_color(effect)?;
            Some(color_to_rgba(add_srgb_colors(base, effect)))
        }
        _ if is_additive_numeric_property(prop) => {
            let sum = add_numeric(prop, base, effect)?;
            if prop == "font-weight" {
                let weight = sum.parse::<f32>().ok()?;
                return Some(format_css_number(weight.clamp(1.0, 1000.0)));
            }
            Some(sum)
        }
        _ => None,
    }
}

fn concatenate(base: &str, effect: &str, separator: &str) -> String {
    let empty = |value: &str| value.trim().is_empty() || value.trim().eq_ignore_ascii_case("none");
    match (empty(base), empty(effect)) {
        (true, _) => effect.trim().to_owned(),
        (_, true) => base.trim().to_owned(),
        _ => format!("{}{separator}{}", base.trim(), effect.trim()),
    }
}

fn is_color_property(prop: &str) -> bool {
    matches!(prop,
        "color" | "background-color" | "border-top-color" | "border-right-color"
        | "border-bottom-color" | "border-left-color" | "border-color" | "outline-color"
        | "text-decoration-color" | "caret-color" | "accent-color" | "column-rule-color"
        | "fill" | "stroke" | "flood-color" | "stop-color" | "lighting-color" | "-webkit-text-stroke-color"
        | "-webkit-text-fill-color")
}

fn is_additive_numeric_property(prop: &str) -> bool {
    matches!(prop,
        "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height"
        | "margin-top" | "margin-right" | "margin-bottom" | "margin-left"
        | "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
        | "top" | "right" | "bottom" | "left"
        | "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width"
        | "border-radius" | "border-top-left-radius" | "border-top-right-radius"
        | "border-bottom-right-radius" | "border-bottom-left-radius"
        | "outline-width" | "outline-offset" | "column-rule-width"
        | "letter-spacing" | "word-spacing" | "line-height" | "text-indent"
        | "gap" | "row-gap" | "column-gap" | "flex-basis" | "font-size" | "font-weight"
        | "background-position" | "background-position-x" | "background-position-y"
        | "-webkit-text-stroke-width" | "text-decoration-thickness"
        | "transform-origin" | "perspective-origin" | "border-spacing")
}

/// Colors add component-wise with premultiplied alpha; the sum clamps.
/// Chrome 154 matches except when both alphas are equal and below one, where
/// it keeps that alpha and adds the unpremultiplied channels
/// (`rgba(100,0,0,.5)` + `rgba(0,100,0,.5)` is `rgba(100,100,0,.5)` there,
/// `rgb(50,50,0)` here).
pub(crate) fn add_srgb_colors(a: Color, b: Color) -> Color {
    let (aa, ba) = (a.a as f32 / 255.0, b.a as f32 / 255.0);
    let alpha = (aa + ba).min(1.0);
    let channel = |x: u8, y: u8| if alpha <= 0.0 { 0 } else {
        ((x as f32 * aa + y as f32 * ba) / alpha).round().clamp(0.0, 255.0) as u8
    };
    Color::rgba(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b),
        (alpha * 255.0).round() as u8)
}

/// Adds two values with the same component structure, such as `10px 5px` and
/// `5px 5px`. Units that cannot be summed directly become `calc()`.
fn add_numeric(prop: &str, base: &str, effect: &str) -> Option<String> {
    let (base, effect) = (base.trim(), effect.trim());
    let count = |value: &str| crate::css::numeric_components(value).len();
    // A one-value corner radius stands for both of its radii.
    let doubled;
    let (base, effect) = match (count(base), count(effect)) {
        (1, 2) if prop.ends_with("-radius") => { doubled = format!("{base} {base}"); (doubled.as_str(), effect) }
        (2, 1) if prop.ends_with("-radius") => { doubled = format!("{effect} {effect}"); (base, doubled.as_str()) }
        _ => (base, effect),
    };
    let a = crate::css::numeric_components(base);
    let b = crate::css::numeric_components(effect);
    if a.is_empty() || a.len() != b.len() {
        // Math functions have their own structure; single lengths still sum.
        let length = |value: &str| !matches!(prop, "line-height" | "font-weight")
            && super::animation_helpers::is_length_percentage_sample(value)
            && crate::css::parse_length_checked(value).is_some();
        return (length(base) && length(effect)).then(|| format!("calc({base} + {effect})"));
    }
    let mut out = String::with_capacity(base.len() + effect.len());
    let mut cursor = (0, 0);
    for (x, y) in a.iter().zip(&b) {
        // Separators must agree; a keyword between components is not additive.
        if base[cursor.0..x.range.start].trim() != effect[cursor.1..y.range.start].trim() {
            return None;
        }
        out.push_str(&base[cursor.0..x.range.start]);
        cursor = (x.range.end, y.range.end);
        let (xu, yu) = (x.unit.as_ref(), y.unit.as_ref());
        if xu.eq_ignore_ascii_case(yu) {
            out.push_str(&format_css_number(x.value + y.value));
            out.push_str(xu);
        } else if xu.is_empty() && x.value == 0.0 && prop != "line-height" {
            out.push_str(&effect[y.range.clone()]);
        } else if yu.is_empty() && y.value == 0.0 && prop != "line-height" {
            out.push_str(&base[x.range.clone()]);
        } else if !xu.is_empty() && !yu.is_empty()
            && crate::css::parse_length_checked(&base[x.range.clone()]).is_some()
            && crate::css::parse_length_checked(&effect[y.range.clone()]).is_some()
        {
            out.push_str(&format!("calc({} + {})", &base[x.range.clone()], &effect[y.range.clone()]));
        } else {
            // A number line-height and a length one are different types.
            return None;
        }
    }
    if base[cursor.0..].trim() != effect[cursor.1..].trim() { return None; }
    out.push_str(&base[cursor.0..]);
    Some(out)
}

/// CSS Transforms 2 §16 accumulation: matching function lists combine their
/// arguments (scales as `a + b - 1`); anything else accumulates the decomposed
/// matrices.
fn accumulate_transforms(base: &str, effect: &str, context: &TransformSampleContext) -> Option<String> {
    crate::css::parse_css_transform_checked(base)?;
    crate::css::parse_css_transform_checked(effect)?;
    if let Some(list) = accumulate_matching_lists(base, effect) {
        return Some(list);
    }
    let style = |value: &str| {
        let mut style = ComputedStyle::default();
        style.effects.css_transform = crate::css::parse_css_transform_checked(value)?;
        Some(style)
    };
    let (base_style, effect_style) = (style(base)?, style(effect)?);
    // A list with depth accumulates its decomposed 4x4 matrices.
    if crate::renderer::transform_3d::has_depth_ops(&base_style)
        || crate::renderer::transform_3d::has_depth_ops(&effect_style)
    {
        let matrix4 = |style: &ComputedStyle| crate::renderer::display_list_builder::transform_matrix4(
            style, context.reference_w, context.reference_h, &context.lengths);
        let m = accumulate_matrices4(&matrix4(&base_style), &matrix4(&effect_style))?;
        return Some(format!("matrix3d({})", m.map(format_css_number).join(", ")));
    }
    let matrix = |style: &ComputedStyle| crate::renderer::display_list_builder::compute_transform_matrix_raw(
        style, context.reference_w, context.reference_h, &context.lengths);
    let m = accumulate_matrices(matrix(&base_style), matrix(&effect_style))?;
    Some(format!("matrix({})", m.map(format_css_number).join(", ")))
}

fn accumulate_matching_lists(base: &str, effect: &str) -> Option<String> {
    let canonical = |value: &str| -> Option<Vec<(String, Vec<String>)>> {
        transform_functions(value)?.iter().map(|(name, args)| canonical_transform(name, args)).collect()
    };
    let (a, b) = (canonical(base)?, canonical(effect)?);
    // `none` is a list of identity functions matching the other list.
    if !a.is_empty() && !b.is_empty() && a.len() != b.len() { return None; }
    // The identity function of the other side's primitive (a `rotate3d`
    // keeps the other side's axis).
    let identity = |(name, args): &(String, Vec<String>)| -> Vec<String> {
        match name.as_str() {
            "scale" | "scale3d" => vec!["1".to_owned(); args.len()],
            "rotate3d" => vec![args[0].clone(), args[1].clone(), args[2].clone(), "0".to_owned()],
            _ => vec!["0".to_owned(); args.len()],
        }
    };
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    for index in 0..a.len().max(b.len()) {
        let (name, x) = a.get(index).cloned()
            .unwrap_or_else(|| (b[index].0.clone(), identity(&b[index])));
        let (other, y) = b.get(index).cloned().unwrap_or_else(|| (name.clone(), identity(&a[index])));
        if name != other || x.len() != y.len() || name == "perspective" { return None; }
        if name == "rotate3d" {
            // Equal axes add their angles; others go through the matrices.
            let axis = |args: &[String]| -> Option<[f64; 3]> {
                let n: Vec<f64> = args[..3].iter().map(|v| v.trim().parse::<f64>().ok()).collect::<Option<_>>()?;
                let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                (length > 0.0).then(|| [n[0] / length, n[1] / length, n[2] / length])
            };
            let degrees = |value: &str| if value.trim() == "0" { Some(0.0) }
                else { crate::css::calc::parse_css_angle_deg(value.trim()) };
            let (ax, ay) = (axis(&x)?, axis(&y)?);
            if ax.iter().zip(&ay).any(|(a, b)| (a - b).abs() > 1e-6) { return None; }
            out.push(format!("rotate3d({}, {}, {}, {}deg)", x[0].trim(), x[1].trim(), x[2].trim(),
                format_css_number(degrees(&x[3])? + degrees(&y[3])?)));
            continue;
        }
        let args = x.iter().zip(&y).map(|(x, y)| match name.as_str() {
            "scale" | "scale3d" => Some(format_css_number(x.trim().parse::<f32>().ok()? + y.trim().parse::<f32>().ok()? - 1.0)),
            "rotate" | "skew" | "skewx" | "skewy" => {
                let degrees = |value: &str| if value.trim() == "0" { Some(0.0) }
                    else { crate::css::calc::parse_css_angle_deg(value.trim()) };
                Some(format!("{}deg", format_css_number(degrees(x)? + degrees(y)?)))
            }
            _ => add_numeric("translate", x, y),
        }).collect::<Option<Vec<_>>>()?;
        out.push(format!("{name}({})", args.join(", ")));
    }
    Some(if out.is_empty() { "none".to_owned() } else { out.join(" ") })
}

/// CSS Transforms 1 §"Decomposing a 2D matrix": translate, scale, skew factor
/// and angle, recomposed as T·R·K·S.
fn decompose(m: [f32; 6]) -> Option<[f32; 6]> {
    let mut sx = m[0].hypot(m[1]);
    if !sx.is_finite() || sx == 0.0 { return None; }
    let mut u = [m[0] / sx, m[1] / sx];
    if m[0] * m[3] - m[1] * m[2] < 0.0 {
        sx = -sx;
        u = [-u[0], -u[1]];
    }
    let shear = u[0] * m[2] + u[1] * m[3];
    let sy = (m[2] - u[0] * shear).hypot(m[3] - u[1] * shear);
    if !sy.is_finite() || sy == 0.0 { return None; }
    Some([m[4], m[5], sx, sy, shear / sy, u[1].atan2(u[0])])
}

fn recompose([tx, ty, sx, sy, skew, angle]: [f32; 6]) -> [f32; 6] {
    let (s, c) = angle.sin_cos();
    [c * sx, s * sx, (c * skew - s) * sy, (s * skew + c) * sy, tx, ty]
}

/// css-transforms-2 §combining-transform-lists over decomposed 4x4
/// matrices: translations, skews and perspective components add, scales and
/// the perspective w accumulate one-based (`a + b - 1`), and the rotations
/// compose (quaternion product, as Chrome 154 does).
fn accumulate_matrices4(a: &crate::types::Matrix4, b: &crate::types::Matrix4) -> Option<crate::types::Matrix4> {
    use super::animation_helpers::{decompose_matrix4, recompose_matrix4, Decomposed4};
    let (a, b) = (decompose_matrix4(a)?, decompose_matrix4(b)?);
    let (p, q) = (a.quaternion, b.quaternion);
    let quaternion = [
        p[3] * q[0] + p[0] * q[3] + p[1] * q[2] - p[2] * q[1],
        p[3] * q[1] - p[0] * q[2] + p[1] * q[3] + p[2] * q[0],
        p[3] * q[2] + p[0] * q[1] - p[1] * q[0] + p[2] * q[3],
        p[3] * q[3] - p[0] * q[0] - p[1] * q[1] - p[2] * q[2],
    ];
    let mut perspective: [f64; 4] = std::array::from_fn(|i| a.perspective[i] + b.perspective[i]);
    perspective[3] -= 1.0;
    recompose_matrix4(&Decomposed4 {
        translate: std::array::from_fn(|i| a.translate[i] + b.translate[i]),
        scale: std::array::from_fn(|i| a.scale[i] + b.scale[i] - 1.0),
        skew: std::array::from_fn(|i| a.skew[i] + b.skew[i]),
        perspective,
        quaternion,
    })
}

fn accumulate_matrices(a: [f32; 6], b: [f32; 6]) -> Option<[f32; 6]> {
    let (a, b) = (decompose(a)?, decompose(b)?);
    let m = recompose([a[0] + b[0], a[1] + b[1], a[2] + b[2] - 1.0, a[3] + b[3] - 1.0,
        a[4] + b[4], a[5] + b[5]]);
    m.iter().all(|v| v.is_finite()).then_some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decomposition_round_trips_rotation_scale_skew_and_reflection() {
        for m in [[2.0, 0.0, 0.0, 3.0, 5.0, 6.0], [0.866, 0.5, -0.5, 0.866, 0.0, 0.0],
            [1.0, 0.0, 0.5, 1.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]]
        {
            let r = recompose(decompose(m).unwrap());
            assert!(r.iter().zip(m).all(|(a, b)| (a - b).abs() < 1e-4), "{m:?} -> {r:?}");
        }
    }
}
