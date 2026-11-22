//! css-ui-4 §6.2.3 `caret-shape: block | underscore` paint.
//!
//! Both overlay carets (text and native controls) are drawn after the page,
//! so a block caret painted naively would hide the character it covers.
//! Chrome paints the block beneath the glyph. Here the covered pixels are
//! recoloured instead: each pixel's text coverage is measured against the
//! page under it without text (the caller replays the display list over the
//! block with text runs dropped), and the pixel becomes the glyph over the
//! caret over that background, `mix(mix(bg, caret, α), text, coverage)`.
//! That is exact over images and gradients too. Without such a replay the
//! background is estimated as the block edge's most frequent colour, which
//! is exact only on a uniform background. A second `caret-color` value replaces the covered
//! glyph's colour (css-ui-4 §6.2.1). `caret-color: auto` paints the block at 50% alpha, as
//! Chrome does, so a caret in the text colour still shows its glyph.

use crate::css::caret::{CaretPaint, CaretShape};
use crate::types::Color;
use tiny_skia::{Paint, Pixmap, Rect as SkRect, Transform};

/// Bar ends and the vector to the next caret position, in CSS px relative to
/// the pixmap origin (before `scale`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaretGeometry {
    pub top: (f32, f32),
    pub bottom: (f32, f32),
    pub advance: (f32, f32),
}

fn bounds(points: &[(f32, f32)]) -> Option<SkRect> {
    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x);
        b = b.max(y);
    }
    SkRect::from_ltrb(l, t, r, b)
}

/// The rectangle a block or underscore caret covers, in CSS px.
pub(crate) fn caret_rect(shape: CaretShape, geometry: CaretGeometry, thickness: f32) -> Option<SkRect> {
    let CaretGeometry { top, bottom, advance } = geometry;
    let add = |a: (f32, f32), b: (f32, f32)| (a.0 + b.0, a.1 + b.1);
    match shape {
        CaretShape::Block => bounds(&[top, bottom, add(top, advance), add(bottom, advance)]),
        CaretShape::Underscore => {
            let (dx, dy) = (top.0 - bottom.0, top.1 - bottom.1);
            let length = (dx * dx + dy * dy).sqrt();
            if length <= f32::EPSILON {
                return None;
            }
            let inward = (dx / length * thickness, dy / length * thickness);
            bounds(&[bottom, add(bottom, advance), add(bottom, inward), add(add(bottom, advance), inward)])
        }
        CaretShape::Auto | CaretShape::Bar => None,
    }
}

/// Paint a block or underscore caret. Returns `false` for bar shapes, which
/// the caller paints with its own bar geometry.
pub(crate) fn paint_shaped_caret(
    pixmap: &mut Pixmap,
    paint: CaretPaint,
    text_color: Color,
    geometry: CaretGeometry,
    thickness: f32,
    scale: f32,
    background: &mut dyn FnMut([i32; 4]) -> Option<Pixmap>,
) -> bool {
    paint_shaped_caret_clipped(pixmap, paint, text_color, geometry, thickness, scale, None, background)
}

pub(super) fn paint_shaped_caret_clipped(
    pixmap: &mut Pixmap,
    paint: CaretPaint,
    text_color: Color,
    geometry: CaretGeometry,
    thickness: f32,
    scale: f32,
    clip: Option<SkRect>,
    background: &mut dyn FnMut([i32; 4]) -> Option<Pixmap>,
) -> bool {
    if !matches!(paint.shape, CaretShape::Block | CaretShape::Underscore) {
        return false;
    }
    let Some(mut rect) = caret_rect(paint.shape, geometry, thickness) else { return true; };
    if let Some(clip) = clip {
        let Some(intersection) = SkRect::from_ltrb(
            rect.left().max(clip.left()), rect.top().max(clip.top()),
            rect.right().min(clip.right()), rect.bottom().min(clip.bottom()),
        ) else { return true };
        rect = intersection;
    }
    if paint.shape == CaretShape::Underscore {
        let mut fill = Paint::default();
        fill.set_color(paint.color.to_tiny_skia());
        pixmap.fill_rect(rect, &fill, Transform::from_scale(scale, scale), None);
        return true;
    }
    // Snapped to device pixels like a background (Blink paints the block as
    // the covered character's background, so a fractional advance does not
    // leave a half-covered column; WPT css-ui/caret-shape-block-color-001).
    let device = [rect.left() * scale, rect.top() * scale, rect.right() * scale, rect.bottom() * scale]
        .map(f32::round);
    let (width, height) = (pixmap.width() as i32, pixmap.height() as i32);
    let region = [(device[0] as i32).clamp(0, width), (device[1] as i32).clamp(0, height),
        (device[2] as i32).clamp(0, width), (device[3] as i32).clamp(0, height)];
    let under = (region[0] < region[2] && region[1] < region[3]).then(|| background(region)).flatten()
        .filter(|under| under.width() as i32 == region[2] - region[0]
            && under.height() as i32 == region[3] - region[1]);
    recolor_block(pixmap, device, paint, text_color, under.as_ref());
    true
}

/// Whether `page` is the textless `under` plus text-coloured ink: each
/// pixel lies on the segment from its background to the text colour. A
/// replay that does not reproduce the page (animated or composited layers)
/// fails this, and the edge estimate is used instead.
fn explains_page(pixmap: &Pixmap, under: &Pixmap, [x0, y0]: [i32; 2], text: [f32; 3]) -> bool {
    let stride = pixmap.width() as usize;
    let mut misses = 0usize;
    for y in 0..under.height() as i32 {
        for x in 0..under.width() as i32 {
            let p = pixmap.pixels()[(y + y0) as usize * stride + (x + x0) as usize].demultiply();
            let b = under.pixels()[y as usize * under.width() as usize + x as usize].demultiply();
            let (p, b) = ([p.red(), p.green(), p.blue()].map(f32::from), [b.red(), b.green(), b.blue()].map(f32::from));
            let axis = [text[0] - b[0], text[1] - b[1], text[2] - b[2]];
            let len2 = axis.iter().map(|v| v * v).sum::<f32>();
            let d = [p[0] - b[0], p[1] - b[1], p[2] - b[2]];
            let t = if len2 < 1.0 { 0.0 } else { ((d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2]) / len2).clamp(0.0, 1.0) };
            let off = (0..3).map(|i| (d[i] - axis[i] * t).abs()).fold(0.0f32, f32::max);
            if off > 24.0 {
                misses += 1;
            }
        }
    }
    misses * 20 <= (under.width() * under.height()) as usize
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn rgb(color: Color) -> [f32; 3] {
    [color.r as f32, color.g as f32, color.b as f32]
}

fn recolor_block(pixmap: &mut Pixmap, [l, t, r, b]: [f32; 4], paint: CaretPaint, text_color: Color,
    under: Option<&Pixmap>) {
    let (width, height) = (pixmap.width() as i32, pixmap.height() as i32);
    let x0 = (l.floor() as i32).clamp(0, width);
    let x1 = (r.ceil() as i32).clamp(0, width);
    let y0 = (t.floor() as i32).clamp(0, height);
    let y1 = (b.ceil() as i32).clamp(0, height);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = width as usize;
    let text = rgb(text_color);
    let under = under.filter(|under| explains_page(pixmap, under, [x0, y0], text));
    let pixels = pixmap.pixels_mut();
    let read = |pixels: &[tiny_skia::PremultipliedColorU8], x: i32, y: i32| {
        let c = pixels[y as usize * stride + x as usize].demultiply();
        [c.red() as f32, c.green() as f32, c.blue() as f32]
    };
    // The local background: the most frequent colour on the block's edge.
    let mut counts: Vec<([u8; 3], usize)> = Vec::new();
    let mut sample = |p: [f32; 3]| {
        let key = [p[0] as u8, p[1] as u8, p[2] as u8];
        match counts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += 1,
            None => counts.push((key, 1)),
        }
    };
    for x in x0..x1 {
        sample(read(pixels, x, y0));
        sample(read(pixels, x, y1 - 1));
    }
    for y in y0..y1 {
        sample(read(pixels, x0, y));
        sample(read(pixels, x1 - 1, y));
    }
    let estimated = counts.iter().max_by_key(|(_, n)| *n).map_or([255.0; 3], |(k, _)| (*k).map(f32::from));
    let alpha = if paint.auto_color { 0.5 } else { 1.0 } * paint.color.a as f32 / 255.0;
    for y in y0..y1 {
        let cover_y = ((y + 1) as f32).min(b) - (y as f32).max(t);
        for x in x0..x1 {
            let cover = cover_y * (((x + 1) as f32).min(r) - (x as f32).max(l));
            if cover <= 0.0 {
                continue;
            }
            // The page under this pixel without text, measured or estimated.
            let background = under.map_or(estimated, |under| {
                let c = under.pixels()[(y - y0) as usize * under.width() as usize + (x - x0) as usize].demultiply();
                [c.red(), c.green(), c.blue()].map(f32::from)
            });
            let caret = mix(background, rgb(paint.color), alpha);
            // css-ui-4 §6.2.1: a second `caret-color` value paints the covered
            // character; the ink measure still uses the text colour it was drawn in.
            let glyph = paint.glyph_color.map_or(text, |glyph| mix(caret, rgb(glyph), glyph.a as f32 / 255.0));
            let axis = [text[0] - background[0], text[1] - background[1], text[2] - background[2]];
            let axis_len2 = axis.iter().map(|v| v * v).sum::<f32>();
            let p = read(pixels, x, y);
            let ink = if axis_len2 < 1.0 {
                0.0
            } else {
                let d = [p[0] - background[0], p[1] - background[1], p[2] - background[2]];
                ((d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2]) / axis_len2).clamp(0.0, 1.0)
            };
            let out = mix(p, mix(caret, glyph, ink), cover.min(1.0));
            let index = y as usize * stride + x as usize;
            let pixel_alpha = pixels[index].alpha();
            let to_u8 = |v: f32| v.round().clamp(0.0, 255.0) as u8;
            pixels[index] = tiny_skia::ColorU8::from_rgba(to_u8(out[0]), to_u8(out[1]), to_u8(out[2]), pixel_alpha)
                .premultiply();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(shape: CaretShape, color: Color, auto_color: bool) -> CaretPaint {
        CaretPaint { color, shape, auto_color, glyph_color: None }
    }

    #[test]
    fn block_caret_keeps_the_covered_glyph_in_the_text_colour() {
        let mut pixmap = Pixmap::new(20, 10).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        // A one-pixel "glyph" stroke inside the caret cell.
        let mut ink = Paint::default();
        ink.set_color(tiny_skia::Color::BLACK);
        pixmap.fill_rect(SkRect::from_xywh(6.0, 2.0, 1.0, 6.0).unwrap(), &ink, Transform::identity(), None);
        let geometry = CaretGeometry { top: (4.0, 0.0), bottom: (4.0, 10.0), advance: (5.0, 0.0) };
        assert!(paint_shaped_caret(&mut pixmap, paint(CaretShape::Block, Color::rgb(255, 0, 0), false),
            Color::BLACK, geometry, 1.0, 1.0, &mut |_| None));
        let at = |x: u32, y: u32| {
            let c = pixmap.pixel(x, y).unwrap().demultiply();
            (c.red(), c.green(), c.blue())
        };
        assert_eq!(at(5, 5), (255, 0, 0), "caret cell");
        assert_eq!(at(6, 5), (0, 0, 0), "glyph stays visible");
        assert_eq!(at(3, 5), (255, 255, 255), "outside the cell");
        assert_eq!(at(9, 5), (255, 255, 255), "outside the cell");
    }

    #[test]
    fn second_caret_color_paints_the_covered_glyph() {
        let mut pixmap = Pixmap::new(20, 10).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        let mut ink = Paint::default();
        ink.set_color(tiny_skia::Color::BLACK);
        pixmap.fill_rect(SkRect::from_xywh(6.0, 2.0, 1.0, 6.0).unwrap(), &ink, Transform::identity(), None);
        let geometry = CaretGeometry { top: (4.0, 0.0), bottom: (4.0, 10.0), advance: (5.0, 0.0) };
        let caret = CaretPaint { glyph_color: Some(Color::WHITE), ..paint(CaretShape::Block, Color::BLACK, false) };
        paint_shaped_caret(&mut pixmap, caret, Color::BLACK, geometry, 1.0, 1.0, &mut |_| None);
        let at = |x: u32, y: u32| {
            let c = pixmap.pixel(x, y).unwrap().demultiply();
            (c.red(), c.green(), c.blue())
        };
        // WPT css-ui/caret-color-block-shape-text-color-001: `black white`.
        assert_eq!(at(5, 5), (0, 0, 0), "caret cell");
        assert_eq!(at(6, 5), (255, 255, 255), "glyph in the second colour");
    }

    /// A block caret over a gradient: with the textless page under it
    /// measured, each covered background pixel becomes the caret over that
    /// pixel's own background, and the glyph keeps the text colour.
    #[test]
    fn block_caret_over_a_gradient_uses_the_measured_background() {
        let column = |x: u32| Color::rgb((x * 12) as u8, 200, 255 - (x * 12) as u8);
        let gradient = || {
            let mut pixmap = Pixmap::new(20, 10).unwrap();
            for x in 0..20 {
                let mut fill = Paint::default();
                fill.set_color(column(x).to_tiny_skia());
                pixmap.fill_rect(SkRect::from_xywh(x as f32, 0.0, 1.0, 10.0).unwrap(), &fill, Transform::identity(), None);
            }
            pixmap
        };
        let geometry = CaretGeometry { top: (4.0, 0.0), bottom: (4.0, 10.0), advance: (8.0, 0.0) };
        for auto_color in [false, true] {
            let mut pixmap = gradient();
            let mut ink = Paint::default();
            ink.set_color(tiny_skia::Color::BLACK);
            pixmap.fill_rect(SkRect::from_xywh(7.0, 2.0, 1.0, 6.0).unwrap(), &ink, Transform::identity(), None);
            let mut regions = Vec::new();
            paint_shaped_caret(&mut pixmap, paint(CaretShape::Block, Color::rgb(255, 0, 0), auto_color),
                Color::BLACK, geometry, 1.0, 1.0, &mut |region| {
                    regions.push(region);
                    let [x0, y0, x1, y1] = region;
                    let page = gradient();
                    let mut under = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32).unwrap();
                    under.draw_pixmap(-x0, -y0, page.as_ref(), &tiny_skia::PixmapPaint::default(),
                        Transform::identity(), None);
                    Some(under)
                });
            assert_eq!(regions, [[4, 0, 12, 10]]);
            let at = |x: u32, y: u32| {
                let c = pixmap.pixel(x, y).unwrap().demultiply();
                [c.red(), c.green(), c.blue()]
            };
            for x in [4, 5, 9, 11] {
                let bg = column(x);
                let want = if auto_color {
                    [(bg.r as f32 + 255.0) / 2.0, bg.g as f32 / 2.0, bg.b as f32 / 2.0].map(|v| v.round() as u8)
                } else {
                    [255, 0, 0]
                };
                for (got, want) in at(x, 5).iter().zip(want) {
                    assert!(got.abs_diff(want) <= 1, "x={x} auto={auto_color}: {:?} vs {want:?}", at(x, 5));
                }
            }
            assert_eq!(at(7, 5), [0, 0, 0], "the glyph keeps the text colour");
            assert_eq!(at(3, 5), [36, 200, 219], "outside the block");
        }
        // A replay that does not match the page falls back to the edge estimate.
        let mut pixmap = Pixmap::new(20, 10).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        paint_shaped_caret(&mut pixmap, paint(CaretShape::Block, Color::rgb(255, 0, 0), false),
            Color::BLACK, geometry, 1.0, 1.0, &mut |[x0, y0, x1, y1]| {
                let mut under = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32).unwrap();
                under.fill(tiny_skia::Color::from_rgba8(0, 255, 0, 255));
                Some(under)
            });
        let c = pixmap.pixel(6, 5).unwrap().demultiply();
        assert_eq!([c.red(), c.green(), c.blue()], [255, 0, 0]);
    }

    #[test]
    fn auto_block_caret_is_translucent_and_underscore_is_a_bottom_line() {
        let mut pixmap = Pixmap::new(20, 10).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        let geometry = CaretGeometry { top: (4.0, 0.0), bottom: (4.0, 10.0), advance: (5.0, 0.0) };
        paint_shaped_caret(&mut pixmap, paint(CaretShape::Block, Color::BLACK, true), Color::BLACK, geometry, 1.0, 1.0, &mut |_| None);
        let c = pixmap.pixel(5, 5).unwrap().demultiply();
        assert!((126..=129).contains(&c.red()), "50% caret over white: {}", c.red());

        let mut pixmap = Pixmap::new(20, 10).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);
        paint_shaped_caret(&mut pixmap, paint(CaretShape::Underscore, Color::rgb(0, 0, 255), false),
            Color::BLACK, geometry, 1.0, 1.0, &mut |_| None);
        assert_eq!(pixmap.pixel(6, 9).unwrap().demultiply().blue(), 255);
        assert_eq!(pixmap.pixel(6, 9).unwrap().demultiply().red(), 0);
        assert_eq!(pixmap.pixel(6, 7).unwrap().demultiply().red(), 255, "only the bottom line");
        assert!(!paint_shaped_caret(&mut pixmap, paint(CaretShape::Bar, Color::BLACK, false),
            Color::BLACK, geometry, 1.0, 1.0, &mut |_| None));
    }
}
