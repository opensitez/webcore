//! Geometry tiny-skia can rasterize. Its scan converter works in 16.16 and
//! 26.6 fixed point and has no edge clipper (Skia's `SkEdgeClipper`), so a
//! path whose device coordinates lie far outside the surface overflows
//! (`alpha_runs.rs` unwrap; WPT css/printing `huge-font-crash-print`: boxes
//! under nested `transform: scale(50)`, 50^5 device px per px; css-ui
//! `outline-with-001-crash`). Such a path is clipped here to the surface,
//! in device space and in f64, before it reaches tiny-skia: the pixels
//! inside the surface are the ones the whole path covers. Ordinary
//! geometry goes to tiny-skia unchanged.

use tiny_skia::{FillRule, Mask, Paint, Path, PathBuilder, PathSegment, Pixmap, Rect, Stroke, Transform};

/// Device coordinates beyond this (px) are clipped first. Well inside the
/// range tiny-skia handles (its supersampler needs |x| << 2 < 32767 only
/// for the clipped bounds; its edge setup overflows near 2^25).
const HUGE_DEVICE_COORD: f32 = 1.0e5;

/// The clip rectangle reaches this far past the surface (px), so
/// antialiased and stroked edges just outside it still contribute.
const CLIP_MARGIN: f64 = 64.0;

/// What to rasterize for a path drawn with `ts` on a `w`×`h` surface.
pub(crate) enum Guarded {
    /// Ordinary geometry: draw the path with its transform.
    Direct,
    /// The part of the path over the surface, in device space (draw with
    /// the identity transform).
    Clipped(Path),
    /// Nothing of it can show (or it is not finite).
    Nothing,
}

fn map(ts: &Transform, x: f32, y: f32) -> (f64, f64) {
    let (x, y) = (x as f64, y as f64);
    (ts.sx as f64 * x + ts.kx as f64 * y + ts.tx as f64, ts.ky as f64 * x + ts.sy as f64 * y + ts.ty as f64)
}

/// The inverse of `ts`, or None when it has none worth using: a matrix
/// that is not finite, singular, or so near singular that its inverse
/// would not be finite. tiny-skia's `Transform::invert` divides a zero
/// scale through to infinities instead of failing (WPT svg/pservers
/// `gradient-transform-01`: `scale(0)`), so callers use this.
pub(crate) fn checked_invert(ts: Transform) -> Option<Transform> {
    if !ts.is_finite() { return None; }
    let det = f64::from(ts.sx) * f64::from(ts.sy) - f64::from(ts.kx) * f64::from(ts.ky);
    // Skia's SkMatrix::invert threshold (SK_ScalarNearlyZero cubed).
    if !det.is_finite() || det.abs() <= f64::from(1.0f32 / 4096.0).powi(3) { return None; }
    let inverse = ts.invert()?;
    inverse.is_finite().then_some(inverse)
}

/// [`checked_invert`] as a method, so a call site reads `ts.checked_invert()`.
pub(crate) trait CheckedInvert {
    fn checked_invert(self) -> Option<Transform>;
}

impl CheckedInvert for Transform {
    fn checked_invert(self) -> Option<Transform> { checked_invert(self) }
}

/// Whether `bounds` drawn with `ts` lands in ordinary device coordinates.
fn ordinary(bounds: Rect, ts: &Transform) -> bool {
    #[cfg(test)]
    if tests::raw() { return true; }
    [(bounds.left(), bounds.top()), (bounds.right(), bounds.top()),
        (bounds.right(), bounds.bottom()), (bounds.left(), bounds.bottom())]
        .iter().all(|&(x, y)| {
            let (x, y) = map(ts, x, y);
            x.is_finite() && y.is_finite() && x.abs() <= HUGE_DEVICE_COORD as f64
                && y.abs() <= HUGE_DEVICE_COORD as f64
        })
}

/// The geometry to rasterize for `path` with `ts` on a `w`×`h` surface.
pub(crate) fn guard(path: &Path, ts: Transform, (w, h): (u32, u32)) -> Guarded {
    #[cfg(test)]
    if tests::raw() { return Guarded::Direct; }
    if ordinary(path.bounds(), &ts) { return Guarded::Direct; }
    let clip = (-CLIP_MARGIN, -CLIP_MARGIN, w as f64 + CLIP_MARGIN, h as f64 + CLIP_MARGIN);
    match clip_to_rect(path, &ts, clip) {
        Some(path) => Guarded::Clipped(path),
        None => Guarded::Nothing,
    }
}

type Pt = (f64, f64);

/// Appends the polyline of a curve with control points `points` (device
/// space; 3 for a quad, 4 for a cubic), without its start point: halves
/// where its hull meets `clip` and is still large, and replaces any part
/// whose hull lies outside `clip` by its chord. A chord outside the clip
/// stays outside, so the clipped fill is the curve's.
fn flatten(points: &[Pt], clip: (f64, f64, f64, f64), depth: u32, out: &mut Vec<Pt>) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in points {
        x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
    }
    let end = points[points.len() - 1];
    let outside = x1 < clip.0 || x0 > clip.2 || y1 < clip.1 || y0 > clip.3;
    if outside || depth >= 24 || (x1 - x0).max(y1 - y0) <= 0.25 {
        out.push(end);
        return;
    }
    // de Casteljau at t = 1/2.
    let mid = |a: Pt, b: Pt| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    match *points {
        [p0, p1, p2] => {
            let (a, b) = (mid(p0, p1), mid(p1, p2));
            let m = mid(a, b);
            flatten(&[p0, a, m], clip, depth + 1, out);
            flatten(&[m, b, p2], clip, depth + 1, out);
        }
        [p0, p1, p2, p3] => {
            let (a, b, c) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
            let (d, e) = (mid(a, b), mid(b, c));
            let m = mid(d, e);
            flatten(&[p0, a, d, m], clip, depth + 1, out);
            flatten(&[m, e, c, p3], clip, depth + 1, out);
        }
        _ => out.push(end),
    }
}

/// Sutherland–Hodgman: `polygon` (closed) clipped to the convex `clip`. The
/// result covers, inside `clip`, what `polygon` covers there, under either
/// fill rule (the edges it adds run along the clip boundary).
fn clip_polygon(polygon: Vec<Pt>, clip: (f64, f64, f64, f64)) -> Vec<Pt> {
    let mut points = polygon;
    // (axis, bound, keep below?)
    for (axis, bound, below) in [(0, clip.0, false), (0, clip.2, true), (1, clip.1, false), (1, clip.3, true)] {
        if points.is_empty() { break; }
        let coord = |p: &Pt| if axis == 0 { p.0 } else { p.1 };
        let inside = |p: &Pt| if below { coord(p) <= bound } else { coord(p) >= bound };
        let mut out = Vec::with_capacity(points.len() + 4);
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            let (a_in, b_in) = (inside(&a), inside(&b));
            if a_in { out.push(a); }
            if a_in != b_in {
                let t = (bound - coord(&a)) / (coord(&b) - coord(&a));
                let cross = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                out.push(if axis == 0 { (bound, cross.1) } else { (cross.0, bound) });
            }
        }
        points = out;
    }
    points
}

/// `path` with `ts`, in device space, clipped to `clip` (left, top,
/// right, bottom). Every contour is closed (fills close open contours).
fn clip_to_rect(path: &Path, ts: &Transform, clip: (f64, f64, f64, f64)) -> Option<Path> {
    let mut contours: Vec<Vec<Pt>> = Vec::new();
    let mut current: Vec<Pt> = Vec::new();
    let mut finite = true;
    let mut point = |x: f32, y: f32| {
        let p = map(ts, x, y);
        finite &= p.0.is_finite() && p.1.is_finite();
        p
    };
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                if current.len() > 2 { contours.push(std::mem::take(&mut current)); }
                current.clear();
                current.push(point(p.x, p.y));
            }
            PathSegment::LineTo(p) => current.push(point(p.x, p.y)),
            PathSegment::QuadTo(c, p) => {
                let start = *current.last()?;
                let points = [start, point(c.x, c.y), point(p.x, p.y)];
                flatten(&points, clip, 0, &mut current);
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let start = *current.last()?;
                let points = [start, point(c1.x, c1.y), point(c2.x, c2.y), point(p.x, p.y)];
                flatten(&points, clip, 0, &mut current);
            }
            PathSegment::Close => {
                let start = current.first().copied();
                if current.len() > 2 { contours.push(std::mem::take(&mut current)); }
                current.clear();
                // A segment after a close starts at the contour's start.
                if let Some(start) = start { current.push(start); }
            }
        }
    }
    if current.len() > 2 { contours.push(current); }
    if !finite { return None; }
    let mut builder = PathBuilder::new();
    for contour in contours {
        let clipped = clip_polygon(contour, clip);
        let Some((&(x, y), rest)) = clipped.split_first() else { continue };
        if clipped.len() < 3 { continue; }
        builder.move_to(x as f32, y as f32);
        for &(x, y) in rest { builder.line_to(x as f32, y as f32); }
        builder.close();
    }
    builder.finish()
}

/// A surface tiny-skia draws on (`Pixmap`, `PixmapMut`).
pub(crate) trait Surface {
    fn size(&self) -> (u32, u32);
    fn raw_fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform, mask: Option<&Mask>);
    fn raw_fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform, mask: Option<&Mask>);
    fn raw_stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform, mask: Option<&Mask>);
}

impl Surface for Pixmap {
    fn size(&self) -> (u32, u32) { (self.width(), self.height()) }
    fn raw_fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform, mask: Option<&Mask>) {
        self.fill_path(path, paint, rule, ts, mask)
    }
    fn raw_fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform, mask: Option<&Mask>) {
        self.fill_rect(rect, paint, ts, mask)
    }
    fn raw_stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform, mask: Option<&Mask>) {
        self.stroke_path(path, paint, stroke, ts, mask)
    }
}

impl Surface for tiny_skia::PixmapMut<'_> {
    fn size(&self) -> (u32, u32) { (self.width(), self.height()) }
    fn raw_fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform, mask: Option<&Mask>) {
        self.fill_path(path, paint, rule, ts, mask)
    }
    fn raw_fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform, mask: Option<&Mask>) {
        self.fill_rect(rect, paint, ts, mask)
    }
    fn raw_stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform, mask: Option<&Mask>) {
        self.stroke_path(path, paint, stroke, ts, mask)
    }
}

/// The guarded drawing calls of a surface: the only way the replay and
/// paint code draws (`raw_draw_calls_go_through_the_guard`).
pub(crate) trait GuardedDraw {
    fn guarded_fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform, mask: Option<&Mask>);
    fn guarded_fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform, mask: Option<&Mask>);
    fn guarded_stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform,
        mask: Option<&Mask>);
}

impl<S: Surface> GuardedDraw for S {
    fn guarded_fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, ts: Transform, mask: Option<&Mask>) {
        match guard(path, ts, self.size()) {
            Guarded::Direct => self.raw_fill_path(path, paint, rule, ts, mask),
            Guarded::Clipped(path) => self.raw_fill_path(&path, paint, rule, Transform::identity(), mask),
            Guarded::Nothing => {}
        }
    }

    fn guarded_fill_rect(&mut self, rect: Rect, paint: &Paint, ts: Transform, mask: Option<&Mask>) {
        if ordinary(rect, &ts) {
            self.raw_fill_rect(rect, paint, ts, mask);
        } else {
            self.guarded_fill_path(&PathBuilder::from_rect(rect), paint, FillRule::Winding, ts, mask);
        }
    }

    /// A huge stroke is outlined at its device resolution and filled
    /// through the clip.
    fn guarded_stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, ts: Transform,
        mask: Option<&Mask>) {
        let reach = stroke.width.max(1.0) * stroke.miter_limit.max(1.0);
        let bounds = path.bounds();
        let outset = Rect::from_ltrb(bounds.left() - reach, bounds.top() - reach,
            bounds.right() + reach, bounds.bottom() + reach);
        if outset.is_some_and(|outset| ordinary(outset, &ts)) {
            self.raw_stroke_path(path, paint, stroke, ts, mask);
            return;
        }
        let scale = (ts.sx.hypot(ts.ky)).max(ts.kx.hypot(ts.sy));
        if !scale.is_finite() { return; }
        let path = match &stroke.dash {
            Some(dash) => match path.dash(dash, scale) { Some(path) => path, None => return },
            None => path.clone(),
        };
        let Some(outline) = path.stroke(&Stroke { dash: None, ..stroke.clone() }, scale) else { return };
        self.guarded_fill_path(&outline, paint, FillRule::Winding, ts, mask);
    }
}

/// `Mask::fill_path`, guarded.
pub(crate) trait GuardedMaskDraw {
    fn guarded_fill_path(&mut self, path: &Path, rule: FillRule, aa: bool, ts: Transform);
}

impl GuardedMaskDraw for Mask {
    fn guarded_fill_path(&mut self, path: &Path, rule: FillRule, aa: bool, ts: Transform) {
        match guard(path, ts, (self.width(), self.height())) {
            Guarded::Direct => self.fill_path(path, rule, aa, ts),
            Guarded::Clipped(path) => self.fill_path(&path, rule, aa, Transform::identity()),
            Guarded::Nothing => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// Every draw goes to tiny-skia as given (the unguarded baseline).
        pub(crate) static RAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether draws bypass the guard on this thread (`RAW`).
    pub(crate) fn raw() -> bool {
        RAW.with(|raw| raw.get())
    }

    /// The source with `#[test]` functions and `#[cfg(test)]` items removed.
    fn non_test(source: &str) -> String {
        let mut out = String::new();
        let mut rest = source;
        loop {
            let next = [rest.find("#[cfg(test)]"), rest.find("#[test]")].into_iter().flatten().min();
            let Some(start) = next else { out.push_str(rest); return out; };
            out.push_str(&rest[..start]);
            // Skip the item: a block item (fn, mod, impl…) to its closing
            // brace, a statement or declaration to its `;`.
            let after = &rest[start..];
            let body = after.trim_start_matches(|c: char| c != ']').get(1..).unwrap_or("");
            let mut head = body.trim_start();
            while head.starts_with("#[") {
                head = head.split_once(']').map_or("", |(_, tail)| tail).trim_start();
            }
            let head = head.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ")
                .trim_start_matches("pub ");
            let block_item = ["fn ", "mod ", "impl", "struct ", "enum ", "trait ", "const fn ", "unsafe fn "]
                .iter().any(|keyword| head.starts_with(keyword));
            let mut depth = 0usize;
            let mut end = after.len();
            for (i, c) in after.char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 && block_item { end = i + 1; break; }
                    }
                    ';' if depth == 0 && !block_item => { end = i + 1; break; }
                    _ => {}
                }
            }
            rest = &after[end..];
        }
    }

    #[test]
    fn raw_draw_calls_go_through_the_guard() {
        for (name, source) in [("display_list_replay.rs", include_str!("display_list_replay.rs")),
            ("renderer/mod.rs", include_str!("mod.rs")), ("svg/paint.rs", include_str!("../svg/paint.rs")),
            ("foreign_object_lists.rs", include_str!("foreign_object_lists.rs"))]
        {
            let code = non_test(source);
            for call in [".fill_path(", ".stroke_path(", ".fill_rect("] {
                if let Some(at) = code.find(call) {
                    let line = &code[code[..at].rfind('\n').map_or(0, |i| i + 1)..];
                    panic!("{name}: raw `{call}` outside raster_guard.rs: {}", line.lines().next().unwrap_or(""));
                }
            }
        }
    }

    /// A/B over the files listed in `WC_RASTER_AB` (one path per line):
    /// each is rendered with every draw going to tiny-skia as given, then
    /// through the guard, in this one process, and any file whose pixels
    /// differ by a byte is reported (`RASTERAB DIFF`).
    #[test]
    #[ignore]
    fn raster_guard_ab_over_a_file_list() {
        let Some(list) = std::env::var_os("WC_RASTER_AB") else { return };
        let list = std::fs::read_to_string(list).expect("list");
        let (mut same, mut differ) = (0, 0);
        for path in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
            let Ok(html) = std::fs::read_to_string(path) else { continue };
            let base = format!("file://{path}");
            let render = |raw: bool| {
                RAW.with(|cell| cell.set(raw));
                let mut renderer = crate::renderer::Renderer::new();
                let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
                let mut pixmap = Pixmap::new(800, 600).unwrap();
                renderer.render(&mut doc, &mut pixmap, 1.0);
                RAW.with(|cell| cell.set(false));
                pixmap.data().to_vec()
            };
            // A first render warms the shared caches (decoded images), so
            // both measured renders start from the same state.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(false)));
            let raw = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(true)));
            let guarded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(false)));
            match (raw, guarded) {
                (Ok(raw), Ok(guarded)) if raw == guarded => same += 1,
                (Ok(_), Ok(_)) => { differ += 1; eprintln!("RASTERAB DIFF {path}"); }
                (Err(_), Ok(_)) => eprintln!("RASTERAB RAWPANIC {path}"),
                (Ok(_), Err(_)) => { differ += 1; eprintln!("RASTERAB GUARDPANIC {path}"); }
                (Err(_), Err(_)) => eprintln!("RASTERAB BOTHPANIC {path}"),
            }
        }
        eprintln!("RASTERAB same {same} differ {differ}");
        assert_eq!(differ, 0);
    }

    /// Renders the file in `WC_RENDER_TWICE` twice through fresh renderers
    /// in this process (both guarded) and reports where the pixels differ.
    #[test]
    #[ignore]
    fn render_twice_reports_first_render_differences() {
        let Some(path) = std::env::var_os("WC_RENDER_TWICE") else { return };
        let path = path.to_string_lossy().to_string();
        let html = std::fs::read_to_string(&path).expect("file");
        let base = format!("file://{path}");
        let render = || {
            let mut renderer = crate::renderer::Renderer::new();
            let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
            settle_resources(&mut renderer, &mut doc);
            let mut pixmap = Pixmap::new(800, 600).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
            let second_frame = { let mut again = Pixmap::new(800, 600).unwrap();
                renderer.render(&mut doc, &mut again, 1.0); again.data().to_vec() };
            (pixmap.data().to_vec(), second_frame)
        };
        let (first, first_again) = render();
        let (second, _) = render();
        // WC_RENDER_TWICE_OUT=<dir>: write both renders, to compare with a
        // reference.
        if let Some(dir) = std::env::var_os("WC_RENDER_TWICE_OUT") {
            for (name, data) in [("cold.png", &first), ("warm.png", &second)] {
                let mut pixmap = Pixmap::new(800, 600).unwrap();
                pixmap.data_mut().copy_from_slice(data);
                pixmap.save_png(std::path::Path::new(&dir).join(name)).unwrap();
            }
        }
        for (label, a, b) in [("renderer1 frame1 vs frame2", &first, &first_again), ("renderer1 vs renderer2", &first, &second)] {
            let (mut count, mut bounds) = (0usize, (u32::MAX, u32::MAX, 0u32, 0u32));
            for (index, (pa, pb)) in a.chunks(4).zip(b.chunks(4)).enumerate() {
                if pa != pb {
                    count += 1;
                    let (x, y) = ((index % 800) as u32, (index / 800) as u32);
                    bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
                }
            }
            eprintln!("TWICE {label}: {count} px differ, bounds {bounds:?}");
        }
    }

    /// Let a loaded page's images and web fonts arrive, as a frame loop
    /// (or the WPT probe's settle) does: `Renderer::render` paints what has
    /// arrived and never drives loads itself, so without this the first
    /// load in a process paints images still in flight (a border image's
    /// fallback border) while a later load finds them already decoded in
    /// the process-wide cache.
    fn settle_resources(renderer: &mut crate::renderer::Renderer, doc: &mut crate::types::Document) {
        for _ in 0..400 {
            // Read the in-flight count before polling: a decode result sent
            // between the poll and the read would otherwise be missed.
            let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
            let changed = doc.poll_pending_images() | fonts;
            if changed { renderer.layout_engine().layout(doc, 800.0); }
            if !changed && idle && !renderer.layout_engine().has_pending_fonts() { return; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A page whose images have arrived paints the same pixels in a cold
    /// process (first load of each image) as in a warm one (decoded-image
    /// cache hit at load): css-backgrounds `border-image-002`,
    /// `background-image-first-line` and `border-image-width-001`.
    #[test]
    fn settled_cold_and_warm_loads_paint_identical_images() {
        let wpt = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/css/css-backgrounds/");
        for name in ["border-image-002.html", "background-image-first-line.html", "border-image-width-001.htm"] {
            let path = format!("{wpt}{name}");
            // The WPT checkout lives outside the crate; without it there is
            // nothing to compare.
            let Ok(html) = std::fs::read_to_string(&path) else { continue };
            let base = format!("file://{path}");
            let render = || {
                let mut renderer = crate::renderer::Renderer::new();
                let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
                settle_resources(&mut renderer, &mut doc);
                let mut pixmap = Pixmap::new(800, 600).unwrap();
                renderer.render(&mut doc, &mut pixmap, 1.0);
                pixmap.data().to_vec()
            };
            let (cold, warm) = (render(), render());
            let differ = cold.chunks(4).zip(warm.chunks(4)).filter(|(a, b)| a != b).count();
            assert_eq!(differ, 0, "{name}: cold and warm loads differ in {differ} px");
        }
    }

    #[test]
    fn a_normal_page_paints_the_same_pixels_through_the_guard() {
        let html = r#"<!doctype html><style>body{margin:4px;font:14px sans-serif}
            div{margin:6px;padding:4px;border:3px dashed rgb(200,0,0);border-radius:7px;
                box-shadow:3px 3px 5px rgba(0,0,0,.5);background:linear-gradient(45deg,#fc0,#09f);
                outline:2px dotted green;text-decoration:underline wavy;text-shadow:1px 1px 1px red}
            svg circle{stroke:blue;stroke-width:3;stroke-dasharray:4 2}</style>
            <div>Text with decorations</div><div style="transform:rotate(7deg) scale(1.3)">Rotated</div>
            <svg width=60 height=40><circle cx=30 cy=20 r=15 fill=orange /></svg>"#;
        let render = |raw: bool| {
            RAW.with(|cell| cell.set(raw));
            let mut renderer = crate::renderer::Renderer::new();
            let mut doc = renderer.load_html_vp(html, 220.0, 160.0);
            let mut pixmap = Pixmap::new(220, 160).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
            RAW.with(|cell| cell.set(false));
            pixmap.data().to_vec()
        };
        let raw = render(true);
        assert!(raw.iter().any(|&byte| byte != 0 && byte != 255));
        assert!(raw == render(false), "the guard changed a normal page's pixels");
    }

    fn pixels(pixmap: &Pixmap) -> Vec<u8> { pixmap.data().to_vec() }

    fn paint() -> Paint<'static> {
        let mut paint = Paint::default();
        paint.set_color_rgba8(0, 0, 255, 255);
        paint.anti_alias = true;
        paint
    }

    #[test]
    fn ordinary_geometry_is_drawn_unchanged() {
        let mut path = PathBuilder::new();
        path.push_circle(30.0, 20.0, 12.5);
        let path = path.finish().unwrap();
        let ts = Transform::from_row(1.5, 0.2, -0.3, 1.1, 3.25, 1.5);
        let (mut a, mut b) = (Pixmap::new(80, 60).unwrap(), Pixmap::new(80, 60).unwrap());
        a.fill_path(&path, &paint(), FillRule::Winding, ts, None);
        b.guarded_fill_path(&path, &paint(), FillRule::Winding, ts, None);
        assert_eq!(pixels(&a), pixels(&b));
        assert!(matches!(guard(&path, ts, (80, 60)), Guarded::Direct));
    }

    #[test]
    fn a_huge_scaled_rect_paints_its_visible_part_exactly() {
        // A 1x1 rect at (0.5, 0.5) scaled by 5^12 about the surface: it
        // covers every pixel, as the surface-sized rect does.
        let scale = 5f32.powi(12);
        let ts = Transform::from_row(scale, 0.0, 0.0, scale, -0.5 * scale + 20.0, -0.5 * scale + 10.0);
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap();
        let mut huge = Pixmap::new(40, 30).unwrap();
        huge.guarded_fill_rect(rect, &paint(), ts, None);
        let mut plain = Pixmap::new(40, 30).unwrap();
        plain.fill_rect(Rect::from_xywh(0.0, 0.0, 40.0, 30.0).unwrap(), &paint(), Transform::identity(), None);
        assert_eq!(pixels(&huge), pixels(&plain));
    }

    #[test]
    fn a_huge_circle_edge_matches_the_same_edge_at_normal_scale() {
        // A circle of radius 1 at the origin, scaled by 1e7: on a 40x30
        // surface at its top edge it is a half-plane below y = 10 (its
        // curvature over 40px is below 1e-4 px). The same half-plane as a
        // rect, at normal scale, paints the same pixels.
        let scale = 1.0e7f32;
        let ts = Transform::from_row(scale, 0.0, 0.0, scale, 20.0, 10.0 + scale);
        let mut circle = PathBuilder::new();
        circle.push_circle(0.0, 0.0, 1.0);
        let circle = circle.finish().unwrap();
        let mut huge = Pixmap::new(40, 30).unwrap();
        huge.guarded_fill_path(&circle, &paint(), FillRule::Winding, ts, None);
        let mut plain = Pixmap::new(40, 30).unwrap();
        plain.fill_rect(Rect::from_xywh(-10.0, 10.0, 60.0, 40.0).unwrap(), &paint(), Transform::identity(), None);
        assert_eq!(pixels(&huge), pixels(&plain));
    }

    #[test]
    fn huge_strokes_and_masks_do_not_panic_and_cover_the_surface() {
        let scale = 50f32.powi(5);
        let ts = Transform::from_row(scale, 0.0, 0.0, scale, -scale, -scale);
        let mut ring = PathBuilder::new();
        ring.push_circle(1.0, 1.0, 1.0);
        let ring = ring.finish().unwrap();
        let mut target = Pixmap::new(40, 30).unwrap();
        let mut stroke = Stroke { width: 0.5, ..Stroke::default() };
        stroke.dash = tiny_skia::StrokeDash::new(vec![0.1, 0.1], 0.0);
        target.guarded_stroke_path(&ring, &paint(), &stroke, ts, None);
        let mut mask = Mask::new(40, 30).unwrap();
        mask.guarded_fill_path(&ring, FillRule::Winding, true, ts);
        assert!(mask.data().iter().all(|&a| a == 255), "the surface lies inside the circle");
        let nan = Transform::from_row(f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0);
        target.guarded_fill_path(&ring, &paint(), FillRule::Winding, nan, None);
    }

    #[test]
    fn checked_invert_rejects_singular_and_non_finite() {
        use super::checked_invert;
        assert!(checked_invert(Transform::from_scale(0.0, 1.0)).is_none(), "scale(0)");
        assert!(checked_invert(Transform::from_scale(0.0, 0.0)).is_none());
        // Near singular: tiny-skia's inverse would hold inf/NaN entries.
        assert!(checked_invert(Transform::from_row(1e-30, 0.0, 0.0, 1e-30, 0.0, 0.0)).is_none());
        assert!(checked_invert(Transform::from_row(f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0)).is_none());
        let inverse = checked_invert(Transform::from_row(2.0, 0.0, 0.0, 4.0, 10.0, 20.0)).unwrap();
        assert!((inverse.sx - 0.5).abs() < 1e-6 && (inverse.ty + 5.0).abs() < 1e-5);
    }
}
