//! Filled SVG path intersections in an SVG viewport's user coordinates.

use tiny_skia::{FillRule, Path, Rect, Transform};

type Interval = (f64, f64);

#[derive(Clone, Copy)]
struct Edge {
    x: f64,
    y: f64,
    end_y: f64,
    slope: f64,
    winding: i32,
}

impl Edge {
    fn x_at(self, y: f64) -> f64 {
        self.x + (y - self.y) * self.slope
    }
}

/// An SVG fill or a stroked outline, after its transform into the receiver
/// viewport. Separate outlines in a region form a union.
pub(crate) struct Outline {
    edges: Vec<Edge>,
    rule: FillRule,
}

impl Outline {
    pub(crate) fn new(path: Path, rule: FillRule, transform: Transform, query: Rect) -> Option<Self> {
        let path = path.transform(transform)?;
        let bounds = path.bounds();
        if bounds.left() >= query.right() || bounds.right() <= query.left()
            || bounds.top() >= query.bottom() || bounds.bottom() <= query.top()
        {
            return None;
        }
        let mut edges = Vec::new();
        super::path::for_each_path_edge(&path, true, |a, b| {
            let (from, to, winding) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
            if from.1 < to.1 {
                edges.push(Edge { x: from.0, y: from.1, end_y: to.1,
                    slope: (to.0 - from.0) / (to.1 - from.1), winding });
            }
        });
        (!edges.is_empty()).then_some(Self { edges, rule })
    }

    fn spans(&self, y: f64, limits: Interval, out: &mut Vec<Interval>) {
        let mut crossings: Vec<_> = self.edges.iter()
            .filter(|edge| y >= edge.y && y < edge.end_y)
            .map(|edge| (edge.x_at(y), edge.winding)).collect();
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        let mut previous = limits.0;
        for (x, change) in crossings {
            let filled = match self.rule {
                FillRule::Winding => winding != 0,
                FillRule::EvenOdd => winding & 1 != 0,
            };
            let span = (previous.max(limits.0), x.min(limits.1));
            if filled && span.0 < span.1 { out.push(span); }
            winding += change;
            previous = x;
        }
    }
}

fn union_spans(outlines: &[Outline], y: f64, limits: Interval) -> Vec<Interval> {
    let mut spans = Vec::new();
    for outline in outlines { outline.spans(y, limits, &mut spans); }
    spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut union: Vec<Interval> = Vec::new();
    for span in spans {
        if let Some(last) = union.last_mut() && span.0 <= last.1 {
            last.1 = last.1.max(span.1);
        } else {
            union.push(span);
        }
    }
    union
}

fn intersect_spans(a: &[Interval], b: &[Interval]) -> Vec<Interval> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(a), Some(b)) = (a.get(i), b.get(j)) {
        let overlap = (a.0.max(b.0), a.1.min(b.1));
        if overlap.0 < overlap.1 { out.push(overlap); }
        if a.1 <= b.1 { i += 1; } else { j += 1; }
    }
    out
}

/// Positive-area overlap with the query rect, restricted by every clip
/// layer. Each layer is the union of its clipPath's shapes.
pub(crate) fn overlaps(rect: Rect, outlines: &[Outline], clips: &[Vec<Outline>]) -> bool {
    if outlines.is_empty() || clips.iter().any(Vec::is_empty) { return false; }
    let limits = (f64::from(rect.left()), f64::from(rect.right()));
    let (top, bottom) = (f64::from(rect.top()), f64::from(rect.bottom()));
    let scan = |y| {
        let mut spans = union_spans(outlines, y, limits);
        for clip in clips {
            if spans.is_empty() { return false; }
            spans = intersect_spans(&spans, &union_spans(clip, y, limits));
        }
        !spans.is_empty()
    };
    let mut levels = vec![top, bottom];
    let mut edges: Vec<_> = outlines.iter().chain(clips.iter().flatten())
        .flat_map(|outline| &outline.edges)
        .filter(|edge| edge.y < bottom && edge.end_y > top).collect();
    for edge in &edges {
        levels.push(edge.y.max(top));
        levels.push(edge.end_y.min(bottom));
        if edge.slope != 0.0 {
            for x in [limits.0, limits.1] {
                let y = edge.y + (x - edge.x) / edge.slope;
                if y > top.max(edge.y) && y < bottom.min(edge.end_y) { levels.push(y); }
            }
        }
    }
    if sample_bands(&mut levels, &scan) { return true; }

    // An outline/clip edge crossing can open an overlap wholly inside a
    // band with no vertices. Retest those bands using the crossing levels.
    edges.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
    let existing = levels.len();
    for (i, a) in edges.iter().enumerate() {
        for b in &edges[i + 1..] {
            if b.y >= a.end_y { break; }
            let begin = a.y.max(b.y).max(top);
            let end = a.end_y.min(b.end_y).min(bottom);
            if begin >= end || a.slope == b.slope { continue; }
            let y = begin + (b.x_at(begin) - a.x_at(begin)) / (a.slope - b.slope);
            if y > begin && y < end && a.x_at(y) > limits.0 && a.x_at(y) < limits.1 {
                levels.push(y);
            }
        }
    }
    levels.len() > existing && sample_bands(&mut levels, &scan)
}

fn sample_bands(levels: &mut Vec<f64>, scan: &impl Fn(f64) -> bool) -> bool {
    levels.sort_unstable_by(f64::total_cmp);
    levels.dedup();
    levels.windows(2).any(|band| scan(f64::midpoint(band[0], band[1])))
}
