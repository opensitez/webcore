//! Marker vertices and directions (SVG 2 §11.6.3 "Rendering markers",
//! §9.5.5 "Path directionality").
//!
//! Every vertex of a path gets one marker: `marker-start` at the first,
//! `marker-end` at the last, `marker-mid` at every other one, including the
//! start of each later subpath and the end of every closing segment. The
//! direction at a vertex (`orient="auto"`) bisects the incoming and outgoing
//! path directions; a closed subpath's first and last vertices take the
//! closing segment and the first segment as their other direction.

/// Which `marker-*` property paints at a vertex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkerSlot {
    Start,
    Mid,
    End,
}

/// One vertex: its position, its slot and its `orient="auto"` angle in
/// degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MarkerVertex {
    pub slot: MarkerSlot,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
}

/// A drawn segment: its end points and the directions (degrees) at its
/// start and end; `None` for a zero-length segment until resolved.
#[derive(Clone, Copy, Debug)]
struct Segment {
    end: (f32, f32),
    start_dir: Option<f32>,
    end_dir: Option<f32>,
}

#[derive(Debug, Default)]
struct Subpath {
    start: (f32, f32),
    segments: Vec<Segment>,
    closed: bool,
}

fn direction(from: (f32, f32), to: (f32, f32)) -> Option<f32> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    (dx != 0.0 || dy != 0.0).then(|| dy.atan2(dx).to_degrees())
}

fn line(from: (f32, f32), to: (f32, f32)) -> Segment {
    let dir = direction(from, to);
    Segment { end: to, start_dir: dir, end_dir: dir }
}

/// A Bézier segment: the direction at each end is toward the nearest
/// distinct control point (§9.5.5).
fn curve(points: &[(f32, f32)]) -> Segment {
    let first = points[0];
    let last = *points.last().unwrap();
    let start_dir = points[1..].iter().find_map(|point| direction(first, *point));
    let end_dir = points[..points.len() - 1].iter().rev().find_map(|point| direction(*point, last));
    Segment { end: last, start_dir, end_dir }
}

/// An elliptical arc (SVG 2 §9.5.1 / implementation notes B.2.4): the
/// tangent directions at its ends, through the center parameterization.
fn arc(from: (f32, f32), radii: (f32, f32), rotation: f32, large: bool, sweep: bool, to: (f32, f32)) -> Segment {
    let (mut rx, mut ry) = (radii.0.abs() as f64, radii.1.abs() as f64);
    if from == to {
        return line(from, to);
    }
    if rx == 0.0 || ry == 0.0 {
        return line(from, to);
    }
    let phi = (rotation as f64).to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let (x1, y1, x2, y2) = (from.0 as f64, from.1 as f64, to.0 as f64, to.1 as f64);
    let dx = (x1 - x2) / 2.0;
    let dy = (y1 - y2) / 2.0;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let numerator = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coefficient = if denominator == 0.0 { 0.0 } else { (numerator / denominator).max(0.0).sqrt() };
    if large == sweep {
        coefficient = -coefficient;
    }
    let cxp = coefficient * rx * y1p / ry;
    let cyp = -coefficient * ry * x1p / rx;
    let angle = |ux: f64, uy: f64| uy.atan2(ux);
    let theta1 = angle((x1p - cxp) / rx, (y1p - cyp) / ry);
    let theta2 = angle((-x1p - cxp) / rx, (-y1p - cyp) / ry);
    let mut delta = theta2 - theta1;
    if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    } else if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    }
    let sign = if delta >= 0.0 { 1.0 } else { -1.0 };
    // d/dθ of (rx cos θ, ry sin θ) rotated by φ, in the sweep direction.
    let tangent = |theta: f64| {
        let (sin_t, cos_t) = theta.sin_cos();
        let (tx, ty) = (-rx * sin_t * sign, ry * cos_t * sign);
        let (x, y) = (cos_phi * tx - sin_phi * ty, sin_phi * tx + cos_phi * ty);
        (y.atan2(x).to_degrees()) as f32
    };
    Segment { end: to, start_dir: Some(tangent(theta1)), end_dir: Some(tangent(theta1 + delta)) }
}

/// The incoming/outgoing bisector (§11.6.3): `incoming` turned by half the
/// turn to `outgoing`, the turn taken in [-180°, 180°) so a reversal turns
/// counter-clockwise (WPT `markers-orient-002`).
pub(crate) fn bisect(incoming: f32, outgoing: f32) -> f32 {
    let turn = (outgoing - incoming + 180.0).rem_euclid(360.0) - 180.0;
    incoming + turn / 2.0
}

/// A zero-length segment takes the direction at the end of the segment
/// before it, else the start of the next one with a direction, else 0
/// (§9.5.5).
fn resolve_zero_length(segments: &mut [Segment]) {
    for index in 0..segments.len() {
        if segments[index].start_dir.is_some() {
            continue;
        }
        let previous = index.checked_sub(1).and_then(|before| segments[before].end_dir);
        let next = segments[index + 1..].iter().find_map(|segment| segment.start_dir);
        let dir = previous.or(next).unwrap_or(0.0);
        segments[index].start_dir = Some(dir);
        segments[index].end_dir = Some(dir);
    }
}

fn vertices_of(subpaths: Vec<Subpath>) -> Vec<MarkerVertex> {
    let mut vertices = Vec::new();
    for mut subpath in subpaths {
        resolve_zero_length(&mut subpath.segments);
        let segments = &subpath.segments;
        let first_out = segments.first().and_then(|segment| segment.start_dir);
        let closing_in = if subpath.closed { segments.last().and_then(|segment| segment.end_dir) } else { None };
        let angle = |incoming: Option<f32>, outgoing: Option<f32>| match (incoming, outgoing) {
            (Some(a), Some(b)) => bisect(a, b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => 0.0,
        };
        vertices.push(MarkerVertex { slot: MarkerSlot::Mid, x: subpath.start.0, y: subpath.start.1,
            angle: angle(closing_in, first_out) });
        for (index, segment) in segments.iter().enumerate() {
            let outgoing = match segments.get(index + 1) {
                Some(next) => next.start_dir,
                None if subpath.closed => first_out,
                None => None,
            };
            vertices.push(MarkerVertex { slot: MarkerSlot::Mid, x: segment.end.0, y: segment.end.1,
                angle: angle(segment.end_dir, outgoing) });
        }
    }
    if let Some(first) = vertices.first_mut() { first.slot = MarkerSlot::Start; }
    if vertices.len() > 1 && let Some(last) = vertices.last_mut() { last.slot = MarkerSlot::End; }
    vertices
}

/// The vertices of a `<polyline>` (`closed == false`) or `<polygon>`
/// (closed by a segment back to its first point) or `<line>`.
pub(crate) fn points_marker_vertices(points: &[(f32, f32)], closed: bool) -> Vec<MarkerVertex> {
    let Some(&start) = points.first() else { return Vec::new() };
    let mut subpath = Subpath { start, segments: Vec::new(), closed };
    let mut current = start;
    for &point in &points[1..] {
        subpath.segments.push(line(current, point));
        current = point;
    }
    if closed {
        subpath.segments.push(line(current, start));
    }
    vertices_of(vec![subpath])
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Scanner<'_> {
    fn skip(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',') {
            self.pos += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let byte = *self.bytes.get(self.pos)?;
        if byte.is_ascii_alphabetic() && !matches!(byte, b'e' | b'E') {
            self.pos += 1;
            Some(byte)
        } else {
            None
        }
    }

    fn at_number(&mut self) -> bool {
        self.skip();
        self.bytes.get(self.pos).is_some_and(|byte| matches!(byte, b'0'..=b'9' | b'.' | b'-' | b'+'))
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.pos;
        let bytes = self.bytes;
        let mut at = self.pos;
        if matches!(bytes.get(at), Some(b'+' | b'-')) { at += 1; }
        let digits = |at: &mut usize| { let begin = *at; while bytes.get(*at).is_some_and(u8::is_ascii_digit) { *at += 1; } *at > begin };
        let whole = digits(&mut at);
        let mut fraction = false;
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            fraction = digits(&mut at);
        }
        if !whole && !fraction { return None; }
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            let mut exponent = at + 1;
            if matches!(bytes.get(exponent), Some(b'+' | b'-')) { exponent += 1; }
            if digits(&mut exponent) { at = exponent; }
        }
        let value = std::str::from_utf8(&bytes[start..at]).ok()?.parse::<f32>().ok()?;
        self.pos = at;
        value.is_finite().then_some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let value = match self.bytes.get(self.pos)? { b'0' => false, b'1' => true, _ => return None };
        self.pos += 1;
        Some(value)
    }

    fn pair(&mut self) -> Option<(f32, f32)> {
        Some((self.number()?, self.number()?))
    }
}

/// The marker vertices of path data `d`, up to its first error (SVG 2
/// §9.5.4: a path renders up to the error).
pub(crate) fn path_marker_vertices(data: &str) -> Vec<MarkerVertex> {
    let mut scanner = Scanner { bytes: data.as_bytes(), pos: 0 };
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut current = (0.0f32, 0.0f32);
    let mut start = (0.0f32, 0.0f32);
    // The previous segment's last control point, for `S` and `T`.
    let mut cubic_control: Option<(f32, f32)> = None;
    let mut quad_control: Option<(f32, f32)> = None;
    let Some(first) = scanner.command() else { return Vec::new() };
    if !matches!(first, b'M' | b'm') { return Vec::new(); }
    let mut command = first;
    let mut repeat = false;
    loop {
        let relative = command.is_ascii_lowercase();
        let offset = |point: (f32, f32), base: (f32, f32)| if relative { (point.0 + base.0, point.1 + base.1) } else { point };
        let (mut next_cubic, mut next_quad) = (None, None);
        match command.to_ascii_uppercase() {
            b'M' if !repeat => {
                let Some(point) = scanner.pair() else { break };
                current = offset(point, current);
                start = current;
                subpaths.push(Subpath { start, ..Subpath::default() });
            }
            // Later pairs after a moveto are implicit linetos.
            b'M' | b'L' => {
                let Some(point) = scanner.pair() else { break };
                let to = offset(point, current);
                push_segment(&mut subpaths, start, line(current, to));
                current = to;
            }
            b'H' => {
                let Some(x) = scanner.number() else { break };
                let to = (if relative { current.0 + x } else { x }, current.1);
                push_segment(&mut subpaths, start, line(current, to));
                current = to;
            }
            b'V' => {
                let Some(y) = scanner.number() else { break };
                let to = (current.0, if relative { current.1 + y } else { y });
                push_segment(&mut subpaths, start, line(current, to));
                current = to;
            }
            b'C' => {
                let (Some(c1), Some(c2), Some(to)) = (scanner.pair(), scanner.pair(), scanner.pair()) else { break };
                let (c1, c2, to) = (offset(c1, current), offset(c2, current), offset(to, current));
                push_segment(&mut subpaths, start, curve(&[current, c1, c2, to]));
                next_cubic = Some(c2);
                current = to;
            }
            b'S' => {
                let (Some(c2), Some(to)) = (scanner.pair(), scanner.pair()) else { break };
                let (c2, to) = (offset(c2, current), offset(to, current));
                let c1 = cubic_control.map_or(current, |c| (2.0 * current.0 - c.0, 2.0 * current.1 - c.1));
                push_segment(&mut subpaths, start, curve(&[current, c1, c2, to]));
                next_cubic = Some(c2);
                current = to;
            }
            b'Q' => {
                let (Some(c), Some(to)) = (scanner.pair(), scanner.pair()) else { break };
                let (c, to) = (offset(c, current), offset(to, current));
                push_segment(&mut subpaths, start, curve(&[current, c, to]));
                next_quad = Some(c);
                current = to;
            }
            b'T' => {
                let Some(to) = scanner.pair() else { break };
                let to = offset(to, current);
                let c = quad_control.map_or(current, |c| (2.0 * current.0 - c.0, 2.0 * current.1 - c.1));
                push_segment(&mut subpaths, start, curve(&[current, c, to]));
                next_quad = Some(c);
                current = to;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rotation), Some(large), Some(sweep), Some(to)) = (scanner.number(),
                    scanner.number(), scanner.number(), scanner.flag(), scanner.flag(), scanner.pair()) else { break };
                let to = offset(to, current);
                push_segment(&mut subpaths, start, arc(current, (rx, ry), rotation, large, sweep, to));
                current = to;
            }
            b'Z' => {
                // A closepath that is already at the start adds no vertex
                // of its own: the last segment closes the subpath (Blink;
                // WPT svg `marker-path-022`/`-023` draw one marker there).
                let open_segments = subpaths.last().is_some_and(|subpath| !subpath.closed
                    && subpath.start == start && !subpath.segments.is_empty());
                if current != start || !open_segments {
                    push_segment(&mut subpaths, start, line(current, start));
                }
                if let Some(subpath) = subpaths.last_mut() { subpath.closed = true; }
                current = start;
            }
            _ => break,
        }
        cubic_control = next_cubic;
        quad_control = next_quad;
        if let Some(next) = scanner.command() {
            command = next;
            repeat = false;
        } else if !command.eq_ignore_ascii_case(&b'Z') && scanner.at_number() {
            repeat = true;
        } else {
            break;
        }
    }
    vertices_of(subpaths)
}

/// A drawing command after a closepath starts a new subpath at the same
/// point (SVG 2 §9.5.3).
fn push_segment(subpaths: &mut Vec<Subpath>, start: (f32, f32), segment: Segment) {
    if subpaths.last().is_none_or(|subpath| subpath.closed) {
        subpaths.push(Subpath { start, ..Subpath::default() });
    }
    subpaths.last_mut().unwrap().segments.push(segment);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(vertices: &[MarkerVertex]) -> Vec<(MarkerSlot, i32, i32, i32)> {
        vertices.iter().map(|v| (v.slot, v.x.round() as i32, v.y.round() as i32, v.angle.round() as i32)).collect()
    }

    #[test]
    fn every_vertex_of_every_subpath_gets_one_marker() {
        // WPT svg `painting/marker-009`.
        let vertices = path_marker_vertices("M50,50 h100 v100 z m150,0 h100 v100 z m150,0 h100 v100 z");
        let slots: Vec<_> = vertices.iter().map(|v| (v.slot, v.x as i32, v.y as i32)).collect();
        use MarkerSlot::*;
        assert_eq!(slots, vec![(Start, 50, 50), (Mid, 150, 50), (Mid, 150, 150), (Mid, 50, 50),
            (Mid, 200, 50), (Mid, 300, 50), (Mid, 300, 150), (Mid, 200, 50),
            (Mid, 350, 50), (Mid, 450, 50), (Mid, 450, 150), (End, 350, 50)]);
    }

    #[test]
    fn closed_subpath_ends_bisect_the_closing_and_first_segments() {
        // WPT svg `painting/marker-orient-001`, the closed square.
        let vertices = path_marker_vertices("M 340,100 h50 v50 h-50 z");
        assert_eq!(summary(&vertices).first(), Some(&(MarkerSlot::Start, 340, 100, -45)));
        assert_eq!(summary(&vertices).last(), Some(&(MarkerSlot::End, 340, 100, -45)));
    }

    #[test]
    fn a_closepath_already_at_the_start_adds_no_vertex() {
        // WPT svg `painting/reftests/marker-path-022`: one marker where the
        // last curve meets the start, at the curve's end tangent.
        let vertices = summary(&path_marker_vertices(
            "m 120,100 c -40,0 -40,0 -40,40 c 0,40 0,40 40,40 c 40,0 40,0 40,-40 c 0,-40 0,-40 -40,-40 z"));
        assert_eq!(vertices.len(), 5, "{vertices:?}");
        assert_eq!((vertices[4].0, vertices[4].1, vertices[4].2, vertices[4].3.rem_euclid(360)),
            (MarkerSlot::End, 120, 100, 180));
        assert_eq!(vertices[0].3.rem_euclid(360), 180);
    }

    #[test]
    fn curve_and_arc_ends_follow_their_tangents() {
        let cubic = summary(&path_marker_vertices("M 160,40 c40,0 40,0 40,40"));
        assert_eq!((cubic[0].3, cubic[1].3), (0, 90));
        let arc = summary(&path_marker_vertices("M 260,140 a 100,100 0 1 1 100,100"));
        assert_eq!((arc[0].3, arc[1].3), (-90, 180));
    }

    #[test]
    fn reversals_turn_counter_clockwise() {
        // WPT svg `painting/reftests/markers-orient-002`.
        for (data, angle) in [("M50,0v50z", 180i32), ("M100,50h-50z", -90), ("M50,100v-50z", 0), ("M0,50h50z", 90)] {
            assert_eq!(summary(&path_marker_vertices(data))[0].3.rem_euclid(360), angle.rem_euclid(360), "{data}");
        }
    }

    #[test]
    fn zero_length_segments_take_a_neighbouring_direction() {
        let vertices = summary(&path_marker_vertices("M 10 10 L 10 10 L 20 10"));
        assert!(vertices.iter().all(|vertex| vertex.3 == 0), "{vertices:?}");
        let implicit = summary(&path_marker_vertices("m 120,120 120,0 120,0"));
        assert_eq!(implicit.iter().map(|v| (v.1, v.3)).collect::<Vec<_>>(), vec![(120, 0), (240, 0), (360, 0)]);
    }
}
