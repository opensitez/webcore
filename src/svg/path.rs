//! SVG path, transform, and numeric-list parsing.

use tiny_skia::{Path, PathSegment, Transform};

type MetricPoint = (f64, f64);
// Bound each curve's length error by this fraction of its control polygon.
// Relative error preserves small SVG paths later magnified by a transform.
const PATH_LENGTH_RELATIVE_ERROR: f64 = 1.0e-5;
const MAX_CURVE_SUBDIVISION_DEPTH: usize = 16;

struct MeasuredSegment {
    from: MetricPoint,
    to: MetricPoint,
    end_distance: f64,
    length: f64,
    angle: f32,
}

pub(crate) struct PathMetrics {
    segments: Vec<MeasuredSegment>,
    length: f64,
    record_segments: bool,
}

impl PathMetrics {
    fn push(&mut self, from: MetricPoint, to: MetricPoint) {
        let length = segment_length(from, to);
        if !length.is_finite() || length <= 0.0 {
            return;
        }
        self.length += length;
        if self.record_segments {
            self.segments.push(MeasuredSegment {
                from,
                to,
                end_distance: self.length,
                length,
                angle: (to.1 - from.1).atan2(to.0 - from.0) as f32,
            });
        }
    }

    pub(crate) fn length(&self) -> f32 {
        self.length as f32
    }

    pub(crate) fn point_at_distance(&self, distance: f32) -> Option<(f32, f32, f32)> {
        if distance.is_nan() {
            return None;
        }
        let distance = if distance >= self.length() { self.length }
            else { f64::from(distance).clamp(0.0, self.length) };
        let index = self
            .segments
            .partition_point(|segment| segment.end_distance < distance);
        let segment = self.segments.get(index)?;
        let start_distance = if index == 0 {
            0.0
        } else {
            self.segments[index - 1].end_distance
        };
        let t = ((distance - start_distance) / segment.length).clamp(0.0, 1.0);
        Some((
            (segment.from.0 + (segment.to.0 - segment.from.0) * t) as f32,
            (segment.from.1 + (segment.to.1 - segment.from.1) * t) as f32,
            segment.angle,
        ))
    }
}

pub(crate) fn measure_path(path: &Path) -> PathMetrics {
    measure_path_with_index(path, true)
}

pub(crate) fn measured_path_length(path: &Path) -> f32 {
    measure_path_with_index(path, false).length()
}

/// SVG 2 §4.4.3: test the winding rule of a fill at a user-space point.
/// Open contours close for this query and boundary points are inside.
pub(crate) fn fill_contains_point(path: &Path, rule: tiny_skia::FillRule, (x, y): (f64, f64)) -> bool {
    let bounds = path.bounds();
    if !(x >= f64::from(bounds.left()) && x <= f64::from(bounds.right())
        && y >= f64::from(bounds.top()) && y <= f64::from(bounds.bottom()))
    {
        return false;
    }
    let mut boundary = false;
    let mut winding = 0;
    for_each_path_edge(path, true, |from, to| {
        if boundary { return; }
        let side = (to.0 - from.0) * (y - from.1) - (to.1 - from.1) * (x - from.0);
        if side == 0.0 && x >= from.0.min(to.0) && x <= from.0.max(to.0)
            && y >= from.1.min(to.1) && y <= from.1.max(to.1)
        {
            boundary = true;
        } else if from.1 <= y && y < to.1 && side > 0.0 {
            winding += 1;
        } else if to.1 <= y && y < from.1 && side < 0.0 {
            winding -= 1;
        }
    });
    boundary || match rule {
        tiny_skia::FillRule::Winding => winding != 0,
        tiny_skia::FillRule::EvenOdd => winding & 1 != 0,
    }
}

fn measure_path_with_index(path: &Path, record_segments: bool) -> PathMetrics {
    let mut metrics = PathMetrics {
        segments: Vec::new(),
        length: 0.0,
        record_segments,
    };
    for_each_path_edge(path, false, |from, to| metrics.push(from, to));
    metrics
}

/// Visit the line segments used to approximate a path. An SVG fill closes
/// open contours implicitly, while distance queries only follow the verbs.
pub(crate) fn for_each_path_edge(path: &Path, close_open_contours: bool,
    mut emit: impl FnMut(MetricPoint, MetricPoint)) {
    let mut start = (0.0f64, 0.0f64);
    let mut current = start;
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                if close_open_contours && current != start { emit(current, start); }
                start = (f64::from(p.x), f64::from(p.y));
                current = start;
            }
            PathSegment::LineTo(p) => {
                let end = (f64::from(p.x), f64::from(p.y));
                emit(current, end);
                current = end;
            }
            PathSegment::QuadTo(c, p) => {
                let end = (f64::from(p.x), f64::from(p.y));
                flatten_curve([current, (f64::from(c.x), f64::from(c.y)), end], &mut emit);
                current = end;
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let end = (f64::from(p.x), f64::from(p.y));
                flatten_curve([current, (f64::from(c1.x), f64::from(c1.y)),
                    (f64::from(c2.x), f64::from(c2.y)), end], &mut emit);
                current = end;
            }
            PathSegment::Close => {
                emit(current, start);
                current = start;
            }
        }
    }
    if close_open_contours && current != start { emit(current, start); }
}

fn control_polygon_length(points: &[MetricPoint]) -> f64 {
    points.windows(2).map(|pair| segment_length(pair[0], pair[1])).sum()
}

fn flatten_curve<const N: usize>(points: [MetricPoint; N], emit: &mut impl FnMut(MetricPoint, MetricPoint)) {
    let budget = control_polygon_length(&points) * PATH_LENGTH_RELATIVE_ERROR;
    subdivide_curve(points, budget, 0, emit);
}

fn subdivide_curve<const N: usize>(mut points: [MetricPoint; N], budget: f64,
    depth: usize, emit: &mut impl FnMut(MetricPoint, MetricPoint),
) {
    let polygon = control_polygon_length(&points);
    let chord = segment_length(points[0], points[N - 1]);
    if polygon - chord <= budget || depth == MAX_CURVE_SUBDIVISION_DEPTH {
        emit(points[0], points[N - 1]);
        return;
    }
    // De Casteljau subdivision keeps both the length-only and sampling paths
    // on one traversal. Splitting the budget bounds the combined leaf error.
    let mut left = points;
    let mut right = points;
    for level in 1..N {
        for index in 0..N - level {
            points[index] = ((points[index].0 + points[index + 1].0) * 0.5,
                (points[index].1 + points[index + 1].1) * 0.5);
        }
        left[level] = points[0];
        right[N - level - 1] = points[N - level - 1];
    }
    subdivide_curve(left, budget * 0.5, depth + 1, emit);
    subdivide_curve(right, budget * 0.5, depth + 1, emit);
}

fn segment_length(from: MetricPoint, to: MetricPoint) -> f64 {
    (to.0 - from.0).hypot(to.1 - from.1)
}


pub(crate) fn number(value: &str) -> Option<f32> {
    let token = value
        .trim()
        .split(|c: char| c == ';' || c.is_whitespace())
        .next()
        .unwrap_or("");
    let end = token
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | 'e' | 'E'))
        .last()
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0);
    if end == 0 {
        return None;
    }
    token[..end].parse::<f32>().ok().filter(|v| v.is_finite())
}

pub(crate) fn number_list(value: &str) -> Vec<f32> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(number)
        .collect()
}

/// SVG `transform` attribute (SVG 2 §transform attribute grammar, i.e. the
/// SVG 1.1 `transform-list`): functions separated by whitespace and at most
/// one comma, unitless numeric arguments with exact counts. Any error makes
/// the whole list invalid (`None`), so `translate(10px 10px)`,
/// `matrix(50% …)` or a two-argument `rotate` apply no transform at all.
pub(crate) fn parse_transform_list(value: &str) -> Option<Transform> {
    let mut transform = Transform::identity();
    visit_transform_list(value, |_, _, _, local| transform = transform.pre_concat(local))?;
    Some(transform)
}

pub(crate) fn visit_transform_list(
    value: &str,
    mut visit: impl FnMut(&str, &[f32], &str, Transform),
) -> Option<()> {
    let bytes = value.as_bytes();
    let mut at = 0;
    let wsp = |at: &mut usize| while *at < bytes.len() && matches!(bytes[*at], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') { *at += 1; };
    // comma-wsp: whitespace with at most one comma; true when anything was consumed.
    let comma_wsp = |at: &mut usize| {
        let start = *at;
        wsp(at);
        if *at < bytes.len() && bytes[*at] == b',' { *at += 1; wsp(at); }
        *at > start
    };
    let number = |at: &mut usize| -> Option<f32> {
        let start = *at;
        if *at < bytes.len() && matches!(bytes[*at], b'+' | b'-') { *at += 1; }
        let digits = |at: &mut usize| { let s = *at; while *at < bytes.len() && bytes[*at].is_ascii_digit() { *at += 1; } *at > s };
        let int = digits(at);
        let frac = if *at < bytes.len() && bytes[*at] == b'.' { *at += 1; digits(at) } else { false };
        if !int && !frac { *at = start; return None; }
        if *at < bytes.len() && matches!(bytes[*at], b'e' | b'E') {
            let mark = *at;
            *at += 1;
            if *at < bytes.len() && matches!(bytes[*at], b'+' | b'-') { *at += 1; }
            if !digits(at) { *at = mark; }
        }
        value[start..*at].parse::<f32>().ok().filter(|v| v.is_finite())
    };
    wsp(&mut at);
    let mut first = true;
    while at < bytes.len() {
        if !first {
            // Functions may abut (`translate(1)scale(2)`) or take comma-wsp;
            // a trailing comma is invalid, trailing whitespace is fine.
            let before = at;
            comma_wsp(&mut at);
            if at >= bytes.len() {
                return (!value[before..].contains(',')).then_some(());
            }
        }
        first = false;
        let name_start = at;
        while at < bytes.len() && bytes[at].is_ascii_alphabetic() { at += 1; }
        let name = &value[name_start..at];
        wsp(&mut at);
        if at >= bytes.len() || bytes[at] != b'(' { return None; }
        at += 1;
        wsp(&mut at);
        let mut args: Vec<f32> = Vec::new();
        loop {
            args.push(number(&mut at)?);
            if args.len() > 6 { return None; }
            let before = at;
            wsp(&mut at);
            if at < bytes.len() && bytes[at] == b')' { break; }
            at = before;
            // Arguments are separated by comma-wsp, or by nothing before a sign.
            if !comma_wsp(&mut at) && !(at < bytes.len() && matches!(bytes[at], b'+' | b'-' | b'.')) {
                return None;
            }
        }
        at += 1;
        let local = match (name, args.as_slice()) {
            ("matrix", &[a, b, c, d, e, f]) => Transform::from_row(a, b, c, d, e, f),
            ("translate", &[x]) => Transform::from_translate(x, 0.0),
            ("translate", &[x, y]) => Transform::from_translate(x, y),
            ("scale", &[x]) => Transform::from_scale(x, x),
            ("scale", &[x, y]) => Transform::from_scale(x, y),
            // Whole turns are the identity exactly (no ~1e-7 shear at 360°).
            ("rotate", &[angle]) if angle.rem_euclid(360.0) == 0.0 => Transform::identity(),
            ("rotate", &[angle, _, _]) if angle.rem_euclid(360.0) == 0.0 => Transform::identity(),
            ("rotate", &[angle]) => Transform::from_rotate(angle),
            ("rotate", &[angle, x, y]) => Transform::from_rotate_at(angle, x, y),
            ("skewX", &[angle]) => Transform::from_skew(angle.to_radians().tan(), 0.0),
            ("skewY", &[angle]) => Transform::from_skew(0.0, angle.to_radians().tan()),
            _ => return None,
        };
        visit(name, &args, &value[name_start..at], local);
    }
    Some(())
}

pub(crate) use webcanvas::canvas::svg_path::parse_path_data;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_path_metrics_match_analytic_quadratics_at_different_scales() {
        let reference = 100.0 * (5.0f64.sqrt() * 0.5 + 2.0f64.asinh() * 0.25);
        for scale in [1.0e-9f32, 1.0, 1.0e9] {
            let data = format!("M0 0Q{} {} {} 0", 50.0 * scale, 100.0 * scale, 100.0 * scale);
            let metrics = measure_path(&parse_path_data(&data).unwrap());
            let expected = reference * f64::from(scale);
            assert!((f64::from(metrics.length()) - expected).abs() / expected < 3.0e-5,
                "{scale}: {} versus {expected}", metrics.length());
            let (x,y,_) = metrics.point_at_distance(metrics.length() * 0.5).unwrap();
            assert!((x / scale - 50.0).abs() < 0.01);
            assert!((y / scale - 50.0).abs() < 0.01);
        }
    }

    #[test]
    fn adaptive_path_metrics_preserve_backtracking_and_avoid_straight_curve_work() {
        for (data, expected) in [
            ("M0 0Q200 0 100 0", 500.0 / 3.0),
            ("M0 0C300 0 -300 0 0 0", 200.0 * 3.0f64.sqrt()),
        ] {
            let metrics = measure_path(&parse_path_data(data).unwrap());
            assert!((f64::from(metrics.length()) - expected).abs() < 0.02,
                "{data}: {} versus {expected}", metrics.length());
        }
        let path = parse_path_data("M0 0C20 0 80 0 100 0").unwrap();
        let metrics = measure_path(&path);
        assert_eq!(metrics.length(), 100.0);
        assert_eq!(metrics.segments.len(), 1);
        assert_eq!(metrics.point_at_distance(50.0), Some((50.0,0.0,0.0)));
    }

    #[test]
    fn adaptive_path_metrics_match_independent_loop_speed_integral() {
        let steps = 10_000;
        let speed = |t: f64| (300.0 * (1.0 - 6.0*t + 6.0*t*t)).hypot(300.0 * (1.0 - 2.0*t));
        let integral = (0..=steps).map(|step| {
            let weight = if step == 0 || step == steps { 1.0 }
                else if step % 2 == 0 { 2.0 } else { 4.0 };
            weight * speed(step as f64 / steps as f64)
        }).sum::<f64>() / (3.0 * steps as f64);
        let path = parse_path_data("M0 0C100 100 -100 100 0 0").unwrap();
        let metrics = measure_path(&path);
        assert!((f64::from(metrics.length()) - integral).abs() < 0.01);
        let (x,y,_) = metrics.point_at_distance(metrics.length() * 0.5).unwrap();
        assert!(x.abs() < 0.01 && (y - 75.0).abs() < 0.01);
    }

    #[test]
    fn tiny_segments_and_long_path_accumulation_keep_their_distances() {
        let path = parse_path_data("M0 0H1e-9").unwrap();
        let metrics = measure_path(&path);
        assert_eq!(metrics.length(), 1.0e-9);
        assert_eq!(metrics.point_at_distance(5.0e-10), Some((5.0e-10,0.0,0.0)));
        let path = parse_path_data(&"M0 0H.1".repeat(10_000)).unwrap();
        assert_eq!(measured_path_length(&path), 1000.0);
        assert_eq!(measure_path(&path).length(), 1000.0);
    }

    #[test]
    fn length_only_measurement_matches_index_without_allocating_segments() {
        for data in ["M0 0H100", "M0 0H10ZM20 0V10",
            "M0 0Q20 40 60 0C80 40 100 -40 120 0",
            "M20 0A20 20 0 1 1 -20 0A20 20 0 1 1 20 0Z"] {
            let path = parse_path_data(data).unwrap();
            let length_only = measure_path_with_index(&path, false);
            assert_eq!(length_only.length(), measure_path(&path).length());
            assert!(length_only.segments.is_empty());
            assert_eq!(length_only.segments.capacity(), 0);
            assert_eq!(measured_path_length(&path), length_only.length());
        }
    }

    #[test]
    fn relative_arc_circle_path_has_expected_length() {
        let data = "M337.5,337.5 m-320,0 a320,320 0 1,1 640,0 a320,320 0 1,1 -640,0";
        let path = parse_path_data(data).expect("circle path parses");
        let length = measure_path(&path).length();
        let expected = std::f32::consts::TAU * 320.0;
        assert!(
            (length - expected).abs() < 0.5,
            "length {length} should be close to circumference {expected}"
        );
    }

    #[test]
    fn measured_paths_do_not_connect_moveto_subpaths() {
        let path = parse_path_data("M0 0 L10 0 M100 100 L100 110 M500 500").unwrap();
        let metrics = measure_path(&path);
        assert_eq!(metrics.length(), 20.0);
        assert_eq!(metrics.point_at_distance(5.0), Some((5.0, 0.0, 0.0)));
        assert_eq!(metrics.point_at_distance(10.0), Some((10.0, 0.0, 0.0)));
        assert_eq!(
            metrics.point_at_distance(15.0),
            Some((100.0, 105.0, std::f32::consts::FRAC_PI_2))
        );
        assert_eq!(
            metrics.point_at_distance(100.0),
            Some((100.0, 110.0, std::f32::consts::FRAC_PI_2))
        );
        assert_eq!(
            metrics.point_at_distance(-1.0),
            metrics.point_at_distance(0.0)
        );
        assert_eq!(metrics.point_at_distance(f32::NAN), None);
    }

    #[test]
    fn measured_paths_preserve_close_and_ignore_zero_length_segments() {
        // `Z` then a non-command ends the data (webcanvas used to loop).
        for data in ["M0 0 L3 0 L3 4 Z # x", "M0 0 L3 0 L3 4 z 5 5", "M0 0 L3 4 Z,  @"] {
            let path = parse_path_data(data).expect("renders up to the error");
            assert_eq!(path.bounds().width(), 3.0, "{data}");
        }
        let path = parse_path_data("M0 0 L3 0 L3 4 Z M50 50 L50 50").unwrap();
        let metrics = measure_path(&path);
        assert_eq!(metrics.length(), 12.0);
        let (x, y, _) = metrics.point_at_distance(9.5).unwrap();
        assert!((x - 1.5).abs() < 0.001 && (y - 2.0).abs() < 0.001);
        assert_eq!(metrics.point_at_distance(12.0).unwrap().0, 0.0);
    }
}
