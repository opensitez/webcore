//! CSS Images 3 transition hints, after used-position fixup.

use crate::types::Color;

#[derive(Clone, Copy)]
pub(super) struct Stop {
    pub color: Color,
    /// Present when a component is `none` (css-color-4 §12.2).
    pub authored: Option<super::color_interpolation::AuthoredColor>,
    pub position: f32,
    pub hint: bool,
}

pub(super) fn expand_in_space(stops: impl IntoIterator<Item = Stop>,
    method: super::color_interpolation::ColorInterpolationMethod) -> Vec<(Color, f32)> {
    let _profile = crate::profile::span(crate::profile::Phase::GradientInterpolationPrepare);
    // The backend interpolates gamma-encoded sRGB. Subdivide the shared typed
    // curve once during display-list construction, never on each raster pass.
    fn segment(sample: &impl Fn(f32) -> (Color, [f64; 4]), position: &impl Fn(f32) -> f32,
        lo: f32, hi: f32, a: Color, b: Color, depth: u8, out: &mut Vec<(Color, f32)>) {
        const MAX_CHANNEL_ERROR: f64 = 1.0;
        let mut split = false;
        let samples = [0.25, 0.5, 0.75].map(|progress| sample(lo + (hi - lo) * progress));
        for (progress, (_, exact)) in [0.25, 0.5, 0.75].into_iter().zip(samples.iter()) {
            let premultiplied = |c: Color| [c.r as f64 * c.a as f64 / 255.0,
                c.g as f64 * c.a as f64 / 255.0, c.b as f64 * c.a as f64 / 255.0, c.a as f64];
            split |= exact.iter().copied().zip(premultiplied(a).into_iter().zip(premultiplied(b)))
                .any(|(exact,(a,b))| (exact - (a+(b-a)*progress as f64)).abs() > MAX_CHANNEL_ERROR);
        }
        let mid = (lo + hi) * 0.5;
        const MAX_SUBDIVISION_DEPTH: u8 = 16;
        if split && depth < MAX_SUBDIVISION_DEPTH && mid > lo && mid < hi
            && position(mid) != position(lo) && position(mid) != position(hi)
        {
            let color = samples[1].0;
            segment(sample, position, lo, mid, a, color, depth + 1, out);
            segment(sample, position, mid, hi, color, b, depth + 1, out);
        } else { out.push((b, position(hi))); }
    }
    let stops = stops.into_iter();
    let mut out = Vec::with_capacity(stops.size_hint().0);
    let mut previous: Option<Stop> = None;
    let mut hint = None;
    for stop in stops {
        if stop.hint { hint = Some(stop.position); continue; }
        if let Some(a) = previous {
            let span = stop.position - a.position;
            let ratio = hint.take().map(|at| (at - a.position) / span).unwrap_or(0.5);
            if span <= 0.0 { out.push((stop.color, stop.position)); }
            else if ratio <= 0.0 {
                out.push((stop.color, a.position)); out.push((stop.color, stop.position));
            } else if ratio >= 1.0 {
                out.push((a.color, stop.position)); out.push((stop.color, stop.position));
            } else {
                let prepared = method.prepare_authored([(a.color, a.authored), (stop.color, stop.authored)]);
                let exponent = 0.5_f32.ln() / ratio.ln();
                let sample = |p: f32| prepared.sample_with_premultiplied(if ratio == 0.5 { p as f64 }
                    else { p.powf(exponent) as f64 });
                let position = |p: f32| a.position + span * p;
                // Carried components make each pair's endpoints its own, so a
                // stop between two pairs may change color abruptly.
                let (start, end) = (sample(0.0).0, sample(1.0).0);
                if out.last() != Some(&(start, a.position)) { out.push((start, a.position)); }
                segment(&sample, &position, 0.0, 1.0, start, end, 0, &mut out);
            }
        } else { out.push((stop.color, stop.position)); }
        previous = Some(stop);
    }
    out
}

pub(super) fn expand(stops: impl IntoIterator<Item = Stop>) -> Vec<(Color, f32)> {
    const MAX_WEIGHT_ERROR: f32 = 0.5 / 255.0;
    fn segment(a: &Stop, b: &Stop, exponent: f32, lo: f32, hi: f32, out: &mut Vec<(Color, f32)>) {
        let from = lo.powf(exponent);
        let to = hi.powf(exponent);
        let slope = (to - from) / (hi - lo);
        // The maximum chord error is where the power curve's derivative equals
        // the chord slope. Convexity/concavity makes this the sole extremum.
        let extreme = (slope / exponent).powf(1.0 / (exponent - 1.0));
        let error = if extreme.is_finite() && extreme > lo && extreme < hi {
            (extreme.powf(exponent) - (from + slope * (extreme - lo))).abs()
        } else {
            0.0
        };
        let mid = (lo + hi) * 0.5;
        let position = |p| a.position + (b.position - a.position) * p;
        if error <= MAX_WEIGHT_ERROR
            || mid == lo
            || mid == hi
            || position(mid) == position(lo)
            || position(mid) == position(hi)
        {
            out.push((
                crate::types::interpolate_srgb_color(a.color, b.color, to),
                position(hi),
            ));
        } else {
            segment(a, b, exponent, lo, mid, out);
            segment(a, b, exponent, mid, hi, out);
        }
    }
    let stops = stops.into_iter();
    let mut out = Vec::with_capacity(stops.size_hint().0);
    let mut previous: Option<Stop> = None;
    let mut hint = None;
    for stop in stops {
        if stop.hint {
            hint = Some(stop.position);
            continue;
        }
        if let (Some(a), Some(at)) = (previous, hint.take()) {
            let span = stop.position - a.position;
            let ratio = (at - a.position) / span;
            if span <= 0.0 || a.color == stop.color || (ratio - 0.5).abs() <= f32::EPSILON {
                out.push((stop.color, stop.position));
            } else if ratio <= 0.0 {
                out.push((stop.color, a.position));
                out.push((stop.color, stop.position));
            } else if ratio >= 1.0 {
                out.push((a.color, stop.position));
                out.push((stop.color, stop.position));
            } else {
                let exponent = 0.5_f32.ln() / ratio.ln();
                segment(&a, &stop, exponent, 0.0, 1.0, &mut out);
            }
        } else {
            out.push((stop.color, stop.position));
        }
        previous = Some(stop);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_hints_place_the_reference_halfway_color_at_the_hint() {
        use crate::css::color_interpolation::{ColorInterpolationMethod, ColorInterpolationSpace, HueInterpolation};
        let method = ColorInterpolationMethod {
            space: ColorInterpolationSpace::Oklab,
            hue: HueInterpolation::Shorter,
        };
        // CSS Images 4's P^log_H(.5) must give a 50% blend at P=H.
        // Red/blue's Oklab midpoint is rgb(140, 83, 162), independently of H.
        for hint in [0.02, 0.2, 0.8, 0.98] {
            let stops = expand_in_space([
                Stop { color: Color::rgb(255, 0, 0), authored: None, position: 0.0, hint: false },
                Stop { color: Color::TRANSPARENT, authored: None, position: hint, hint: true },
                Stop { color: Color::rgb(0, 0, 255), authored: None, position: 1.0, hint: false },
            ], method);
            let pair = stops.windows(2).find(|pair| pair[0].1 <= hint && hint <= pair[1].1).unwrap();
            let actual = crate::types::interpolate_srgb_color(pair[0].0, pair[1].0,
                (hint - pair[0].1) / (pair[1].1 - pair[0].1));
            for (actual, expected) in [actual.r, actual.g, actual.b, actual.a].into_iter().zip([140, 83, 162, 255]) {
                assert!(actual.abs_diff(expected) <= 2, "hint={hint}");
            }
        }
    }

    #[test]
    fn explicit_gradient_spaces_and_hints_track_the_shared_color_curve() {
        use crate::css::color_interpolation::ColorInterpolationMethod;
        for method in ["srgb", "srgb-linear", "xyz", "xyz-d50", "xyz-d65", "display-p3", "display-p3-linear", "a98-rgb", "prophoto-rgb", "rec2020", "lab", "oklab", "hsl longer hue", "hwb", "lch increasing hue", "oklch decreasing hue"] {
            let header = format!("in {method}");
            let method = ColorInterpolationMethod::parse_tokens(&crate::css::syntax::split_component_tokens(&header)).unwrap();
            for (first, last) in [(Color::BLACK, Color::WHITE), (Color::rgb(255,0,0), Color::rgb(0,0,255)),
                (Color::rgba(255,0,0,51), Color::rgba(0,0,255,204))] {
                for hint in [0.2_f32, 0.5, 0.8] {
                    let expanded = expand_in_space([
                        Stop { color:first, authored: None, position:0.0, hint:false },
                        Stop { color:Color::TRANSPARENT, authored: None, position:hint, hint:true },
                        Stop { color:last, authored: None, position:1.0, hint:false }], method);
                    let prepared = method.prepare(first,last);
                    for step in 1..1000 {
                        let p = step as f32 / 1000.0;
                        let pair = expanded.windows(2).find(|pair| pair[0].1 <= p && p <= pair[1].1).unwrap();
                        let actual = crate::types::interpolate_srgb_color(pair[0].0,pair[1].0,
                            (p-pair[0].1)/(pair[1].1-pair[0].1));
                        let expected = prepared.sample(p.powf(0.5_f32.ln()/hint.ln()) as f64, 1.0);
                        let pm = |c: Color| [c.r as f32*c.a as f32/255.0,c.g as f32*c.a as f32/255.0,
                            c.b as f32*c.a as f32/255.0,c.a as f32];
                        for (a,b) in pm(actual).into_iter().zip(pm(expected)) {
                            assert!((a-b).abs() <= 2.0, "{header} hint={hint} p={p}: {actual:?} != {expected:?}");
                        }
                    }
                    assert!(expanded.len() < 1024, "{header}: {} stops",expanded.len());
                }
            }
        }
    }

    #[test]
    fn hints_interpolate_partial_alpha_in_premultiplied_space() {
        let first = Color::rgba(255, 0, 0, 64);
        let last = Color::rgba(0, 0, 255, 192);
        for hint in [0.02_f32, 0.2, 0.8, 0.98] {
            let expanded = expand([
                Stop {
                    color: first,
                    authored: None,
                    position: 0.0,
                    hint: false,
                },
                Stop {
                    color: Color::TRANSPARENT,
                    authored: None,
                    position: hint,
                    hint: true,
                },
                Stop {
                    color: last,
                    authored: None,
                    position: 1.0,
                    hint: false,
                },
            ]);
            for index in 1..1000 {
                let p = index as f32 / 1000.0;
                let pair = expanded
                    .windows(2)
                    .find(|pair| pair[0].1 <= p && p <= pair[1].1)
                    .unwrap();
                let actual = crate::types::interpolate_srgb_color(
                    pair[0].0,
                    pair[1].0,
                    (p - pair[0].1) / (pair[1].1 - pair[0].1),
                );
                let expected = crate::types::interpolate_srgb_color(
                    first,
                    last,
                    p.powf(0.5_f32.ln() / hint.ln()),
                );
                let premultiplied = |color: Color| {
                    [
                        color.r as f32 * color.a as f32 / 255.0,
                        color.g as f32 * color.a as f32 / 255.0,
                        color.b as f32 * color.a as f32 / 255.0,
                        color.a as f32,
                    ]
                };
                for (a, b) in premultiplied(actual)
                    .into_iter()
                    .zip(premultiplied(expected))
                {
                    assert!(
                        (a - b).abs() <= 2.0,
                        "hint={hint}, p={p}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn steep_hint_curves_match_dense_reference_samples() {
        for hint in [0.001_f32, 0.02, 0.2, 0.5, 0.8, 0.98, 0.999] {
            let stops = [
                Stop {
                    color: Color::rgba(255, 0, 0, 255),
                    authored: None,
                    position: 0.0,
                    hint: false,
                },
                Stop {
                    color: Color::TRANSPARENT,
                    authored: None,
                    position: hint,
                    hint: true,
                },
                Stop {
                    color: Color::rgba(0, 0, 255, 255),
                    authored: None,
                    position: 1.0,
                    hint: false,
                },
            ];
            let expanded = expand(stops);
            let exponent = 0.5_f32.ln() / hint.ln();
            for index in 1..1000 {
                let position = index as f32 / 1000.0;
                let pair = expanded
                    .windows(2)
                    .find(|pair| pair[0].1 <= position && pair[1].1 >= position)
                    .unwrap();
                let t = (position - pair[0].1) / (pair[1].1 - pair[0].1);
                let actual = crate::types::interpolate_srgb_color(pair[0].0, pair[1].0, t);
                let expected = position.powf(exponent) * 255.0;
                assert!(
                    (actual.b as f32 - expected).abs() <= 2.0,
                    "hint={hint}, position={position}: actual={}, expected={expected}",
                    actual.b
                );
            }
        }
    }

    #[test]
    fn hints_put_halfway_color_at_the_hint_and_preserve_endpoint_steps() {
        for hint in [0.0, 0.2, 0.5, 0.8, 1.0] {
            let stops = [
                Stop {
                    color: Color::rgba(255, 0, 0, 255),
                    authored: None,
                    position: 0.0,
                    hint: false,
                },
                Stop {
                    color: Color::TRANSPARENT,
                    authored: None,
                    position: hint,
                    hint: true,
                },
                Stop {
                    color: Color::rgba(0, 0, 255, 255),
                    authored: None,
                    position: 1.0,
                    hint: false,
                },
            ];
            let expanded = expand(stops);
            assert_eq!(expanded.first().unwrap(), &(stops[0].color, 0.0));
            assert_eq!(expanded.last().unwrap(), &(stops[2].color, 1.0));
            assert!(expanded.windows(2).all(|pair| pair[0].1 <= pair[1].1));
            if hint == 0.5 {
                assert_eq!(expanded.len(), 2);
            }
            if hint == 0.0 {
                assert_eq!(expanded[1], (stops[2].color, 0.0));
            }
            if hint == 1.0 {
                assert_eq!(expanded[1], (stops[0].color, 1.0));
            }
            if hint > 0.0 && hint < 1.0 {
                let pair = expanded
                    .windows(2)
                    .find(|pair| pair[0].1 <= hint && pair[1].1 >= hint)
                    .unwrap();
                let t = (hint - pair[0].1) / (pair[1].1 - pair[0].1);
                let color = crate::types::interpolate_srgb_color(pair[0].0, pair[1].0, t);
                assert!((color.r as i32 - 128).abs() <= 2, "hint={hint}: {color:?}");
                assert!((color.b as i32 - 128).abs() <= 2, "hint={hint}: {color:?}");
            }
        }
    }
}
